//! QuickJS-backed request attestation for the anonymous For You pagination API.
//!
//! TikTok's public web page loads `webmssdk.js`, which wraps `fetch`/XHR and
//! appends the request attestation parameters. Instead of reimplementing that
//! algorithm, this module runs the same script inside the QuickJS engine with a
//! small in-memory browser environment (`browser_env.js`). A first context
//! performs the SDK's anonymous token bootstrap over a synchronous XHR bridge;
//! a second context, seeded with the resulting token, signs one pagination URL.
//! The actual POST is then performed by the async `reqwest` client.

use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rquickjs::{Context, Function, Runtime};
use serde_json::{Value, json};

use crate::{
    ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, COOKIE, DEFAULT_USER_AGENT, Fetch, HostPolicy, Url,
    WebClient, WebError, classify, foryou_url, network_message,
};

const BROWSER_ENV: &str = include_str!("browser_env.js");
const MAX_SIGNING_SCRIPT_BYTES: usize = 4 * 1024 * 1024;
const MAX_BRIDGE_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SIGNED_URL_BYTES: usize = 32 * 1024;
const MAX_COOKIE_BYTES: usize = 12 * 1024;
const QUICKJS_MEMORY_LIMIT: usize = 256 * 1024 * 1024;
const QUICKJS_STACK_LIMIT: usize = 4 * 1024 * 1024;
const QUICKJS_EVAL_TIMEOUT: Duration = Duration::from_secs(20);
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(15);

/// Metadata extracted from the public `/foryou` page needed to initialize the
/// page SDK and shape a recommendation request.
#[derive(Clone, Debug)]
pub struct FeedBootstrap {
    pub mssdk_url: Url,
    pub region: String,
    pub report_domain: String,
    pub wid: String,
    pub odin_id: String,
    pub web_id_created_time: String,
    pub client_ab_versions: String,
    pub language: String,
    pub app_region: String,
}

/// Cached anonymous signing session. It is held in memory only and never
/// persisted to the SQLite store.
#[derive(Clone)]
pub(crate) struct FeedSession {
    bootstrap: FeedBootstrap,
    sdk_js: String,
    cookie_header: String,
    ms_token: String,
    ttwid: String,
}

enum SessionLookup {
    Ready(Box<FeedSession>),
    Fetch(Fetch),
}

fn json_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn script_json<'a>(html: &'a str, id: &str) -> Result<&'a str, WebError> {
    let marker = format!("id=\"{id}\"");
    let marker_pos = html
        .find(&marker)
        .ok_or(WebError::Signing("feed page metadata is missing"))?;
    let after = &html[marker_pos..];
    let open = after
        .find('>')
        .ok_or(WebError::Signing("feed page metadata is malformed"))?;
    if after[..open].contains('<') {
        return Err(WebError::Signing("feed page metadata is malformed"));
    }
    let start = marker_pos + open + 1;
    let rest = &html[start..];
    let end = rest
        .find("</script>")
        .ok_or(WebError::Signing("feed page metadata is malformed"))?;
    Ok(&rest[..end])
}

/// Extract the SDK location, region, and web application context from `/foryou`.
pub fn parse_feed_bootstrap(html: &str) -> Result<FeedBootstrap, WebError> {
    let environment: Value = serde_json::from_str(script_json(html, "tiktok-environment")?)
        .map_err(|_| WebError::Signing("tiktok-environment JSON is invalid"))?;
    let mssdk = environment
        .get("mssdk")
        .ok_or(WebError::Signing("tiktok-environment has no mssdk block"))?;
    let sdk_text = mssdk
        .get("js")
        .and_then(Value::as_str)
        .ok_or(WebError::Signing("tiktok-environment has no mssdk script"))?;
    let mssdk_url = Url::parse(sdk_text)
        .map_err(|_| WebError::Signing("tiktok-environment mssdk URL is invalid"))?;
    let region = mssdk
        .get("region")
        .and_then(Value::as_str)
        .unwrap_or("sg-tiktok")
        .to_owned();
    let report_domain = mssdk
        .get("reportDomain")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();

    let island: Value =
        serde_json::from_str(script_json(html, "__UNIVERSAL_DATA_FOR_REHYDRATION__")?)
            .map_err(|_| WebError::Signing("hydration island JSON is invalid"))?;
    let app = island
        .get("__DEFAULT_SCOPE__")
        .and_then(|scope| scope.get("webapp.app-context"))
        .ok_or(WebError::Signing("webapp.app-context is missing"))?;
    let wid = json_text(app.get("wid"))
        .filter(|value| !value.is_empty())
        .ok_or(WebError::Signing("webapp.app-context has no wid"))?;
    let odin_id = json_text(app.get("odinId")).unwrap_or_default();
    let web_id_created_time =
        json_text(app.get("webIdCreatedTime")).unwrap_or_else(|| "0".to_owned());
    let client_ab_versions = app
        .get("abTestVersion")
        .and_then(|version| version.get("versionName"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let language = app
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("en")
        .to_owned();
    let app_region = app
        .get("region")
        .and_then(Value::as_str)
        .unwrap_or("US")
        .to_owned();

    Ok(FeedBootstrap {
        mssdk_url,
        region,
        report_domain,
        wid,
        odin_id,
        web_id_created_time,
        client_ab_versions,
        language,
        app_region,
    })
}

fn cookie_value(cookie_header: &str, name: &str) -> Option<String> {
    for part in cookie_header.split(';') {
        let Some((key, value)) = part.trim().split_once('=') else {
            continue;
        };
        if key.trim() == name {
            return Some(value.trim().to_owned());
        }
    }
    None
}

pub(crate) fn valid_cookie_header(cookie_header: &str) -> bool {
    !cookie_header.is_empty()
        && cookie_header.len() <= MAX_COOKIE_BYTES
        && cookie_header
            .bytes()
            .all(|byte| byte == b' ' || (0x21..=0x7e).contains(&byte))
        && !cookie_header.contains('\r')
        && !cookie_header.contains('\n')
}

/// Read one cookie value out of a `name=value; ...` header.
pub(crate) fn cookie_header_value(cookie_header: &str, name: &str) -> Option<String> {
    cookie_value(cookie_header, name)
}

fn valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn valid_cookie_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && value
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte) && byte != b';' && byte != b',')
}

fn upsert_cookie(entries: &mut Vec<(String, String)>, name: &str, value: &str) {
    if !valid_cookie_name(name) || !valid_cookie_value(value) {
        return;
    }
    if let Some(slot) = entries.iter_mut().find(|(existing, _)| existing == name) {
        slot.1 = value.to_owned();
    } else if entries.len() < 96 {
        entries.push((name.to_owned(), value.to_owned()));
    }
}

/// Merge the page-issued cookies from `/foryou` response `Set-Cookie` headers
/// with the cookies already held (anonymous identity or authenticated
/// session), preserving every valid cookie and dropping expired ones.
pub(crate) fn merge_session_cookies(
    existing: &str,
    headers: &reqwest::header::HeaderMap,
) -> String {
    let mut entries: Vec<(String, String)> = Vec::new();
    for part in existing.split(';') {
        if let Some((name, value)) = part.trim().split_once('=') {
            upsert_cookie(&mut entries, name.trim(), value.trim());
        }
    }
    for raw in headers.get_all(reqwest::header::SET_COOKIE) {
        let Ok(text) = raw.to_str() else {
            continue;
        };
        let first = text.split(';').next().unwrap_or_default().trim();
        let Some((name, value)) = first.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        let attributes = text.to_ascii_lowercase();
        let expired = attributes.contains("max-age=0")
            || attributes.contains("max-age=-")
            || (attributes.contains("expires=")
                && ["1970", "1999", "2000", "2010"]
                    .iter()
                    .any(|year| attributes.contains(year)));
        if expired {
            entries.retain(|(held, _)| held != name);
            continue;
        }
        upsert_cookie(&mut entries, name, value);
    }
    let joined = entries
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    if valid_cookie_header(&joined) {
        joined
    } else {
        existing.to_owned()
    }
}

fn init_script(bootstrap: &FeedBootstrap, ttwid: &str) -> String {
    let region =
        serde_json::to_string(&bootstrap.region).unwrap_or_else(|_| "\"sg-tiktok\"".to_owned());
    let ttwid = serde_json::to_string(ttwid).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "byted_acrawler.init({{aid:1988,dfp:false,boe:false,intercept:true,\
         enablePathList:['/api/recommend/item_list/','/api/prefetch/recommend/item_list/',\
         '/api/prefetch/explore/item_list/','/api/post/item_list/','/api/comment/list/',\
         '/api/comment/list/reply/','/api/item/detail/','/api/search/general/full/',\
         '/api/following/item_list/','/api/user/detail/','/api/commit/item/digg/',\
         '/api/commit/follow/user/','/api/comment/publish/','/api/item/collect/',\
         '/api/repost/item/',\
         '/api/v1/web/project/create/','/api/v1/web/project/post/',\
         '/tiktok/web/project/post/v1/'],\
         region:{region},apiHost:'',mode:516,isSDK:false,\
         custom:{{ttwid:{ttwid}}}}});"
    )
}

fn browser_config_json(cookie: &str, ms_token: Option<&str>, page_url: &str) -> String {
    let mut config = json!({
        "userAgent": DEFAULT_USER_AGENT,
        "url": page_url,
        "cookie": cookie,
    });
    if let Some(token) = ms_token {
        config["msToken"] = Value::String(token.to_owned());
    }
    if let Some(csrf) = cookie_value(cookie, "tt_csrf_token") {
        config["csrfToken"] = Value::String(csrf);
    }
    if let Some(ttwid) = cookie_value(cookie, "ttwid") {
        config["ttwid"] = Value::String(ttwid);
    }
    config.to_string()
}

fn configure_signing_runtime() -> Result<Runtime, WebError> {
    let runtime = Runtime::new().map_err(|_| WebError::Signing("signing runtime unavailable"))?;
    runtime.set_memory_limit(QUICKJS_MEMORY_LIMIT);
    runtime.set_max_stack_size(QUICKJS_STACK_LIMIT);
    let started = Instant::now();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        started.elapsed() > QUICKJS_EVAL_TIMEOUT
    })));
    Ok(runtime)
}

fn eval_checked(
    ctx: &rquickjs::Ctx<'_>,
    source: &str,
    category: &'static str,
) -> Result<(), WebError> {
    ctx.eval::<(), _>(source)
        .map_err(|_| WebError::Signing(category))
}

fn pump_jobs(ctx: &rquickjs::Ctx<'_>) {
    ctx.drain_jobs().ok();
}

fn run_token_bootstrap(
    policy: HostPolicy,
    sdk_js: &str,
    initial_cookie: &str,
    bootstrap: &FeedBootstrap,
    ttwid: &str,
) -> Result<(String, String), WebError> {
    if sdk_js.len() > MAX_SIGNING_SCRIPT_BYTES {
        return Err(WebError::Signing("signing script is too large"));
    }
    let runtime = configure_signing_runtime()?;
    let context =
        Context::full(&runtime).map_err(|_| WebError::Signing("signing context unavailable"))?;
    let blocking = reqwest::blocking::Client::builder()
        .user_agent(DEFAULT_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(BRIDGE_TIMEOUT)
        .build()
        .map_err(|_| WebError::Signing("signing HTTP bridge unavailable"))?;
    let blocking = Arc::new(blocking);

    context.with(|ctx| -> Result<(), WebError> {
        let config = browser_config_json(initial_cookie, None, "https://www.tiktok.com/foryou");
        ctx.globals()
            .set("__BROWSER_CONFIG", config)
            .map_err(|_| WebError::Signing("browser environment setup failed"))?;
        let xhr_client = blocking.clone();
        let xhr = Function::new(
            ctx.clone(),
            move |method: String, url: String, headers_json: String, body: String| -> String {
                blocking_xhr(&xhr_client, policy, &method, &url, &headers_json, &body)
            },
        )
        .map_err(|_| WebError::Signing("browser XHR bridge unavailable"))?;
        ctx.globals()
            .set("__native_xhr", xhr)
            .map_err(|_| WebError::Signing("browser XHR bridge unavailable"))?;
        let fetch = Function::new(
            ctx.clone(),
            move |_url: String, _method: String, _headers: String, _body: String| -> String {
                canonical_fetch_response()
            },
        )
        .map_err(|_| WebError::Signing("browser fetch bridge unavailable"))?;
        ctx.globals()
            .set("__native_fetch", fetch)
            .map_err(|_| WebError::Signing("browser fetch bridge unavailable"))?;
        eval_checked(&ctx, BROWSER_ENV, "browser environment failed")?;
        eval_checked(&ctx, sdk_js, "token bootstrap script failed")?;
        let init = init_script(bootstrap, ttwid);
        eval_checked(&ctx, &init, "token bootstrap init failed")?;
        Ok(())
    })?;

    let mut cookie_header = String::new();
    let mut ms_token = String::new();
    for _ in 0..48 {
        let observed = context.with(|ctx| {
            pump_jobs(&ctx);
            ctx.eval::<String, _>("document.cookie").unwrap_or_default()
        });
        if let Some(token) = cookie_value(&observed, "msToken").filter(|value| !value.is_empty()) {
            cookie_header = observed;
            ms_token = token;
            break;
        }
        let ran_timer = context.with(|ctx| {
            pump_jobs(&ctx);
            ctx.eval::<bool, _>("__run_next_timer()").unwrap_or(false)
        });
        if !ran_timer {
            break;
        }
    }
    if ms_token.is_empty() {
        return Err(WebError::Signing("token bootstrap produced no token"));
    }
    if !valid_cookie_header(&cookie_header) || ms_token.len() > 4096 {
        return Err(WebError::Signing(
            "token bootstrap returned an invalid session",
        ));
    }
    Ok((cookie_header, ms_token))
}

fn canonical_fetch_response() -> String {
    r#"{"status":200,"body":"{\"status_code\":0}","headers":{"content-type":"application/json"}}"#
        .to_owned()
}

fn blocking_xhr(
    client: &reqwest::blocking::Client,
    policy: HostPolicy,
    method: &str,
    url: &str,
    headers_json: &str,
    body: &str,
) -> String {
    let error = |category: &'static str| json!({ "error": category }).to_string();
    let Ok(parsed_url) = Url::parse(url) else {
        return error("invalid request URL");
    };
    if policy.check(&parsed_url).is_err() {
        return error("host not allowed");
    }
    let method = match method.to_ascii_uppercase().as_str() {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        "HEAD" => reqwest::Method::HEAD,
        "PUT" => reqwest::Method::PUT,
        "DELETE" => reqwest::Method::DELETE,
        _ => return error("request method not allowed"),
    };
    let header_value: Value = serde_json::from_str(headers_json).unwrap_or(Value::Null);
    let mut request = client.request(method.clone(), parsed_url.clone());
    if let Value::Object(map) = header_value {
        for (name, value) in map {
            let Some(value) = value.as_str() else {
                continue;
            };
            let Ok(header_name) = name.parse::<reqwest::header::HeaderName>() else {
                continue;
            };
            let Ok(header_value) = reqwest::header::HeaderValue::from_str(value) else {
                continue;
            };
            request = request.header(header_name, header_value);
        }
    }
    if method != reqwest::Method::GET && method != reqwest::Method::HEAD {
        request = request.body(body.to_owned());
    }
    let response = match request.send() {
        Ok(response) => response,
        Err(_) => return error("request failed"),
    };
    let status = response.status().as_u16();
    let status_text = response.status().canonical_reason().unwrap_or("");
    let mut response_headers = serde_json::Map::new();
    let mut set_cookies = Vec::new();
    for (name, value) in response.headers().iter() {
        let Ok(text) = value.to_str() else {
            continue;
        };
        if name == reqwest::header::SET_COOKIE {
            set_cookies.push(text.to_owned());
        }
        let key = name.as_str().to_ascii_lowercase();
        match response_headers.get_mut(&key) {
            Some(Value::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(text);
            }
            _ => {
                response_headers.insert(key, Value::String(text.to_owned()));
            }
        }
    }
    let mut reader = response.take(MAX_BRIDGE_RESPONSE_BYTES as u64);
    let mut bytes = Vec::new();
    if reader.read_to_end(&mut bytes).is_err() {
        return error("response body failed");
    }
    json!({
        "status": status,
        "statusText": status_text,
        "text": String::from_utf8_lossy(&bytes),
        "headers": Value::Object(response_headers),
        "setCookies": set_cookies,
    })
    .to_string()
}

fn sign_request_url(
    sdk_js: &str,
    session: &FeedSession,
    target_url: &str,
    method: &str,
    content_type: Option<&str>,
    body: &str,
) -> Result<String, WebError> {
    if sdk_js.len() > MAX_SIGNING_SCRIPT_BYTES {
        return Err(WebError::Signing("signing script is too large"));
    }
    let runtime = configure_signing_runtime()?;
    let context =
        Context::full(&runtime).map_err(|_| WebError::Signing("signing context unavailable"))?;
    let captures: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let page_cookie = session.cookie_header.clone();
    let ms_token = session.ms_token.clone();
    let ttwid = session.ttwid.clone();
    let bootstrap = session.bootstrap.clone();

    context.with(|ctx| -> Result<(), WebError> {
        let config = browser_config_json(
            &page_cookie,
            Some(&ms_token),
            "https://www.tiktok.com/foryou",
        );
        ctx.globals()
            .set("__BROWSER_CONFIG", config)
            .map_err(|_| WebError::Signing("browser environment setup failed"))?;
        let xhr = Function::new(
            ctx.clone(),
            move |_method: String, _url: String, _headers: String, _body: String| -> String {
                r#"{"error":"network disabled during signing"}"#.to_owned()
            },
        )
        .map_err(|_| WebError::Signing("browser XHR bridge unavailable"))?;
        ctx.globals()
            .set("__native_xhr", xhr)
            .map_err(|_| WebError::Signing("browser XHR bridge unavailable"))?;
        let capture_slot = captures.clone();
        let fetch = Function::new(
            ctx.clone(),
            move |url: String, _method: String, _headers: String, _body: String| -> String {
                if url.len() <= MAX_SIGNED_URL_BYTES
                    && let Ok(mut list) = capture_slot.lock()
                    && list.len() < 8
                {
                    list.push(url);
                }
                canonical_fetch_response()
            },
        )
        .map_err(|_| WebError::Signing("browser fetch bridge unavailable"))?;
        ctx.globals()
            .set("__native_fetch", fetch)
            .map_err(|_| WebError::Signing("browser fetch bridge unavailable"))?;
        eval_checked(&ctx, BROWSER_ENV, "browser environment failed")?;
        eval_checked(&ctx, sdk_js, "signing script failed")?;
        let init = init_script(&bootstrap, &ttwid);
        eval_checked(&ctx, &init, "signing init failed")?;
        let target = serde_json::to_string(target_url)
            .map_err(|_| WebError::Signing("signing request URL invalid"))?;
        let method_json = serde_json::to_string(method)
            .map_err(|_| WebError::Signing("signing request method invalid"))?;
        let headers_js = match content_type {
            Some(content_type) => {
                let encoded = serde_json::to_string(content_type)
                    .map_err(|_| WebError::Signing("signing request content type invalid"))?;
                format!(",headers:{{'Content-Type':{encoded}}}")
            }
            None => String::new(),
        };
        let body_js = if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
            String::new()
        } else {
            let encoded = serde_json::to_string(body)
                .map_err(|_| WebError::Signing("signing request body invalid"))?;
            format!(",body:{encoded}")
        };
        let call = format!(
            "(function(){{var p=window.fetch({target},{{method:{method_json}{headers_js}{body_js}}});\
             if(p&&typeof p.then==='function'){{p.then(function(){{}},function(){{}});}}\
             return true;}})()"
        );
        eval_checked(&ctx, &call, "signing request failed")?;
        Ok(())
    })?;

    for _ in 0..16 {
        context.with(|ctx| pump_jobs(&ctx));
        let captured = captures
            .lock()
            .map(|list| !list.is_empty())
            .unwrap_or(false);
        if captured {
            break;
        }
        let ran_timer =
            context.with(|ctx| ctx.eval::<bool, _>("__run_next_timer()").unwrap_or(false));
        if !ran_timer {
            break;
        }
    }
    let urls = captures
        .lock()
        .map(|list| list.clone())
        .map_err(|_| WebError::Signing("signature capture failed"))?;
    let signed = urls
        .into_iter()
        .rev()
        .find(|candidate| candidate.as_str() != target_url)
        .ok_or(WebError::Signing("signature was not applied"))?;
    if signed.len() > MAX_SIGNED_URL_BYTES {
        return Err(WebError::Signing("signed URL is too large"));
    }
    Ok(signed)
}

fn recommend_url(
    base: &Url,
    cursor: Option<u64>,
    count: u32,
    bootstrap: &FeedBootstrap,
) -> Result<Url, WebError> {
    let mut url = base
        .join("/api/recommend/item_list/")
        .map_err(|_| WebError::InvalidRoute)?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let day_of_week = ((seconds / 86_400 + 4) % 7).to_string();
    let time_of_day = ((seconds / 3_600) % 24).to_string();
    let language = if bootstrap.language.is_empty() {
        "en"
    } else {
        bootstrap.language.as_str()
    };
    let region = if bootstrap.app_region.is_empty() {
        "US"
    } else {
        bootstrap.app_region.as_str()
    };
    let cursor = cursor.unwrap_or(0).to_string();
    let count = count.max(1).to_string();
    let browser_version = DEFAULT_USER_AGENT
        .strip_prefix("Mozilla/")
        .unwrap_or(DEFAULT_USER_AGENT);
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("WebIdLastTime", &bootstrap.web_id_created_time)
            .append_pair("aid", "1988")
            .append_pair("app_language", language)
            .append_pair("app_name", "tiktok_web")
            .append_pair("browser_language", "en-US")
            .append_pair("browser_name", "Mozilla")
            .append_pair("browser_online", "true")
            .append_pair("browser_platform", "Win32")
            .append_pair("browser_version", browser_version)
            .append_pair("channel", "tiktok_web")
            .append_pair("clientABVersions", &bootstrap.client_ab_versions)
            .append_pair("cookie_enabled", "true")
            .append_pair("count", &count)
            .append_pair("coverFormat", "2")
            .append_pair("cpu_core_number", "8")
            .append_pair("cursor", &cursor)
            .append_pair("dark_mode", "false")
            .append_pair("data_collection_enabled", "true")
            .append_pair("day_of_week", &day_of_week)
            .append_pair("device_id", &bootstrap.wid)
            .append_pair("device_platform", "web_pc")
            .append_pair("device_score", "6.19")
            .append_pair("device_type", "web_h264")
            .append_pair("enable_cache", "false")
            .append_pair("focus_state", "true")
            .append_pair("from_page", "fyp")
            .append_pair("history_len", "2")
            .append_pair("isNonPersonalized", "false")
            .append_pair("is_fullscreen", "false")
            .append_pair("is_new_user", "true")
            .append_pair("is_page_visible", "true")
            .append_pair("itemID", "")
            .append_pair("language", language)
            .append_pair("launch_mode", "direct")
            .append_pair("network", "1.55")
            .append_pair("odinId", &bootstrap.odin_id)
            .append_pair("os", "windows")
            .append_pair("priority_region", "")
            .append_pair("pullType", "2")
            .append_pair("referer", "")
            .append_pair("region", region)
            .append_pair("root_referer", "")
            .append_pair("screen_height", "1080")
            .append_pair("screen_width", "1920")
            .append_pair("showAboutThisAd", "true")
            .append_pair("showAds", "false")
            .append_pair("store_region", region)
            .append_pair("time_of_day", &time_of_day)
            .append_pair("tz_name", "Asia/Ho_Chi_Minh")
            .append_pair("video_encoding", "dash_2")
            .append_pair("vv_count", "0")
            .append_pair("vv_count_fyp", "0")
            .append_pair("watchLiveLastTime", "")
            .append_pair("webcast_language", "en")
            .append_pair("window_height", "1080")
            .append_pair("window_width", "1920");
    }
    Ok(url)
}

impl WebClient {
    /// Attach the in-memory signing session cookie and a web referer to media
    /// requests whose host is `tiktok.com` or a subdomain. Signed playback URLs
    /// issued by the recommend API answer 403 without the session cookie and
    /// referer; CDN and loopback hosts never receive either header.
    pub(crate) async fn attach_media_session(
        &self,
        request: reqwest::RequestBuilder,
        url: &Url,
    ) -> reqwest::RequestBuilder {
        if !crate::is_tiktok_host(url.host_str().unwrap_or_default()) {
            return request;
        }
        let cookie = self
            .feed_session
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .map(|session| session.cookie_header)
            .filter(|cookie| valid_cookie_header(cookie))
            .or_else(|| self.auth_cookie());
        let Some(cookie) = cookie else {
            return request;
        };
        let Ok(value) = reqwest::header::HeaderValue::from_str(&cookie) else {
            return request;
        };
        request
            .header(COOKIE, value)
            .header(reqwest::header::REFERER, "https://www.tiktok.com/")
    }

    async fn ensure_feed_session(&self, base: &Url) -> Result<SessionLookup, WebError> {
        if let Some(session) = self.feed_session.lock().ok().and_then(|slot| slot.clone()) {
            return Ok(SessionLookup::Ready(Box::new(session)));
        }
        let foryou = foryou_url(base)?;
        let (fetch, page_headers) = self.get_with_headers(foryou).await?;
        let html = match fetch {
            Fetch::Ok { body, .. } => body,
            other => return Ok(SessionLookup::Fetch(other)),
        };
        let bootstrap = parse_feed_bootstrap(&html)?;
        let sdk_fetch = self.get(bootstrap.mssdk_url.clone()).await?;
        let sdk_js = match sdk_fetch {
            Fetch::Ok { body, .. } => body,
            other => return Ok(SessionLookup::Fetch(other)),
        };
        if sdk_js.len() > MAX_SIGNING_SCRIPT_BYTES {
            return Err(WebError::Signing("signing script is too large"));
        }
        let ttwid = self.identity().unwrap_or_default();
        let mut existing_cookie = self.auth_cookie().unwrap_or_default();
        if !ttwid.is_empty() && cookie_value(&existing_cookie, "ttwid").is_none() {
            if !existing_cookie.is_empty() {
                existing_cookie.push_str("; ");
            }
            existing_cookie.push_str(&format!("ttwid={ttwid}"));
        }
        if existing_cookie.is_empty() && !ttwid.is_empty() {
            existing_cookie = format!("ttwid={ttwid}");
        }
        let initial_cookie = merge_session_cookies(&existing_cookie, &page_headers);
        let policy = self.policy;
        let script = sdk_js.clone();
        let boot = bootstrap.clone();
        let ttwid_for_task = ttwid.clone();
        let (cookie_header, ms_token) = tokio::task::spawn_blocking(move || {
            run_token_bootstrap(policy, &script, &initial_cookie, &boot, &ttwid_for_task)
        })
        .await
        .map_err(|_| WebError::Signing("token bootstrap task failed"))??;
        let session = FeedSession {
            bootstrap,
            sdk_js,
            cookie_header,
            ms_token,
            ttwid,
        };
        if let Ok(mut slot) = self.feed_session.lock() {
            if let Some(existing) = slot.clone() {
                return Ok(SessionLookup::Ready(Box::new(existing)));
            }
            *slot = Some(session.clone());
        }
        Ok(SessionLookup::Ready(Box::new(session)))
    }

    async fn send_signed_request(
        &self,
        method: reqwest::Method,
        signed_url: &str,
        cookie_header: &str,
        content_type: Option<&str>,
        body: Option<&str>,
        referer: &str,
    ) -> Result<Fetch, WebError> {
        let url = Url::parse(signed_url)
            .map_err(|_| WebError::Signing("signed request URL is invalid"))?;
        self.policy.check(&url)?;
        if !valid_cookie_header(cookie_header) {
            return Err(WebError::Signing("signing session cookie is invalid"));
        }
        let cookie = reqwest::header::HeaderValue::from_str(cookie_header)
            .map_err(|_| WebError::Signing("signing session cookie is invalid"))?;
        let mut request = self
            .client
            .request(method, url.clone())
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .header(reqwest::header::ORIGIN, "https://www.tiktok.com")
            .header(reqwest::header::REFERER, referer)
            .header(COOKIE, cookie);
        if let Some(content_type) = content_type {
            request = request.header(CONTENT_TYPE, content_type);
        }
        if let Some(csrf) = cookie_value(cookie_header, "tt_csrf_token") {
            request = request.header("x-csrf-token", csrf);
        }
        if let Some(body) = body {
            request = request.body(body.to_owned());
        }
        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                let message = if error.is_timeout() {
                    "request timed out"
                } else if error.is_connect() {
                    "connection failed"
                } else if error.is_body() || error.is_decode() {
                    "body stream failed"
                } else {
                    "request failed"
                };
                return Ok(Fetch::NetworkError { url, message });
            }
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let _ = self.absorb_identity(&headers);
        let mut body = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len() + chunk.len() > crate::MAX_BODY_BYTES {
                        return Ok(Fetch::TooLarge {
                            url,
                            limit: crate::MAX_BODY_BYTES,
                            observed: body.len() + chunk.len(),
                        });
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    let message = if error.is_timeout() {
                        "request timed out"
                    } else if error.is_connect() {
                        "connection failed"
                    } else {
                        "body stream failed"
                    };
                    return Ok(Fetch::NetworkError { url, message });
                }
            }
        }
        Ok(classify(&url, status, &headers, &body))
    }

    async fn ready_feed_session(&self, base: &Url) -> Result<Result<FeedSession, Fetch>, WebError> {
        match self.ensure_feed_session(base).await? {
            SessionLookup::Ready(session) => Ok(Ok(*session)),
            SessionLookup::Fetch(fetch) => Ok(Err(fetch)),
        }
    }

    /// Sign and send a GET request whose query parameters determine the body.
    pub async fn signed_get(
        &self,
        base: &Url,
        target: Url,
        referer: &str,
    ) -> Result<Fetch, WebError> {
        let session = match self.ready_feed_session(base).await? {
            Ok(session) => session,
            Err(fetch) => return Ok(fetch),
        };
        let script = session.sdk_js.clone();
        let session_for_task = session.clone();
        let target_text = target.to_string();
        let signed_url = tokio::task::spawn_blocking(move || {
            sign_request_url(&script, &session_for_task, &target_text, "GET", None, "")
        })
        .await
        .map_err(|_| WebError::Signing("signing task failed"))??;
        self.send_signed_request(
            reqwest::Method::GET,
            &signed_url,
            &session.cookie_header,
            None,
            None,
            referer,
        )
        .await
    }

    /// Sign and POST a form-encoded mutation with the authenticated session.
    pub async fn signed_post_form(
        &self,
        base: &Url,
        target: Url,
        body: &str,
        referer: &str,
    ) -> Result<Fetch, WebError> {
        let session = match self.ready_feed_session(base).await? {
            Ok(session) => session,
            Err(fetch) => return Ok(fetch),
        };
        let script = session.sdk_js.clone();
        let session_for_task = session.clone();
        let target_text = target.to_string();
        let body_owned = body.to_owned();
        let signed_url = tokio::task::spawn_blocking(move || {
            sign_request_url(
                &script,
                &session_for_task,
                &target_text,
                "POST",
                Some("application/x-www-form-urlencoded"),
                &body_owned,
            )
        })
        .await
        .map_err(|_| WebError::Signing("signing task failed"))??;
        self.send_signed_request(
            reqwest::Method::POST,
            &signed_url,
            &session.cookie_header,
            Some("application/x-www-form-urlencoded"),
            Some(body),
            referer,
        )
        .await
    }

    /// Send an authenticated POST/GET without request attestation (used by
    /// upload project endpoints that do not pass through the page SDK).
    pub async fn post_with_session(
        &self,
        target: Url,
        body: &str,
        content_type: &str,
        referer: &str,
    ) -> Result<Fetch, WebError> {
        let Some(cookie) = self.tiktok_cookie_header() else {
            return Err(WebError::Signing("no authenticated session cookie"));
        };
        self.policy.check(&target)?;
        self.send_signed_request(
            reqwest::Method::POST,
            target.as_str(),
            &cookie,
            Some(content_type),
            Some(body),
            referer,
        )
        .await
    }

    /// GET with the authenticated session cookie (no attestation).
    pub async fn get_with_session(&self, target: Url, referer: &str) -> Result<Fetch, WebError> {
        let Some(cookie) = self.tiktok_cookie_header() else {
            return Err(WebError::Signing("no authenticated session cookie"));
        };
        self.policy.check(&target)?;
        self.send_signed_request(
            reqwest::Method::GET,
            target.as_str(),
            &cookie,
            None,
            None,
            referer,
        )
        .await
    }

    /// Sign and POST a JSON body (upload project post).
    pub async fn signed_post_json(
        &self,
        base: &Url,
        target: Url,
        body: &str,
        referer: &str,
    ) -> Result<Fetch, WebError> {
        let session = match self.ready_feed_session(base).await? {
            Ok(session) => session,
            Err(fetch) => return Ok(fetch),
        };
        let script = session.sdk_js.clone();
        let session_for_task = session.clone();
        let target_text = target.to_string();
        let body_owned = body.to_owned();
        let signed_url = tokio::task::spawn_blocking(move || {
            sign_request_url(
                &script,
                &session_for_task,
                &target_text,
                "POST",
                Some("application/json"),
                &body_owned,
            )
        })
        .await
        .map_err(|_| WebError::Signing("signing task failed"))??;
        self.send_signed_request(
            reqwest::Method::POST,
            &signed_url,
            &session.cookie_header,
            Some("application/json"),
            Some(body),
            referer,
        )
        .await
    }

    /// Send an authenticated GET with additional service headers (for example
    /// the AWS SigV4 headers used by TikTok's VOD upload endpoints).
    pub async fn get_with_session_extra(
        &self,
        target: Url,
        referer: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Fetch, WebError> {
        let Some(cookie) = self.tiktok_cookie_header() else {
            return Err(WebError::Signing("no authenticated session cookie"));
        };
        self.policy.check(&target)?;
        self.send_service_request(
            reqwest::Method::GET,
            &target,
            &cookie,
            None,
            None,
            referer,
            extra_headers,
        )
        .await
    }

    /// Send an authenticated POST with additional service headers.
    pub async fn post_with_session_extra(
        &self,
        target: Url,
        body: &str,
        content_type: &str,
        referer: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Fetch, WebError> {
        let Some(cookie) = self.tiktok_cookie_header() else {
            return Err(WebError::Signing("no authenticated session cookie"));
        };
        self.policy.check(&target)?;
        self.send_service_request(
            reqwest::Method::POST,
            &target,
            &cookie,
            Some(content_type),
            Some(body),
            referer,
            extra_headers,
        )
        .await
    }

    /// POST raw bytes to an allow-listed host without attaching page cookies.
    /// The upload node authorizes each request with its own token header.
    pub async fn post_raw(
        &self,
        target: Url,
        body: Vec<u8>,
        headers: &[(&str, &str)],
    ) -> Result<Fetch, WebError> {
        self.policy.check(&target)?;
        let mut request = self.client.post(target.clone());
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut response = match request.body(body).send().await {
            Ok(response) => response,
            Err(error) => {
                return Ok(Fetch::NetworkError {
                    url: target,
                    message: network_message(&error),
                });
            }
        };
        let status = response.status().as_u16();
        let response_headers = response.headers().clone();
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > crate::MAX_BODY_BYTES {
                        return Ok(Fetch::TooLarge {
                            url: target,
                            limit: crate::MAX_BODY_BYTES,
                            observed: bytes.len() + chunk.len(),
                        });
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    return Ok(Fetch::NetworkError {
                        url: target,
                        message: network_message(&error),
                    });
                }
            }
        }
        Ok(classify(&target, status, &response_headers, &bytes))
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_service_request(
        &self,
        method: reqwest::Method,
        target: &Url,
        cookie_header: &str,
        content_type: Option<&str>,
        body: Option<&str>,
        referer: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Fetch, WebError> {
        if !valid_cookie_header(cookie_header) {
            return Err(WebError::Signing("session cookie header is invalid"));
        }
        let cookie = reqwest::header::HeaderValue::from_str(cookie_header)
            .map_err(|_| WebError::Signing("session cookie header is invalid"))?;
        let mut request = self
            .client
            .request(method, target.clone())
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .header(reqwest::header::ORIGIN, "https://www.tiktok.com")
            .header(reqwest::header::REFERER, referer)
            .header(COOKIE, cookie);
        if let Some(content_type) = content_type {
            request = request.header(CONTENT_TYPE, content_type);
        }
        if let Some(csrf) = cookie_value(cookie_header, "tt_csrf_token") {
            request = request.header("x-csrf-token", csrf);
        }
        for (name, value) in extra_headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request.body(body.to_owned());
        }
        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                return Ok(Fetch::NetworkError {
                    url: target.clone(),
                    message: network_message(&error),
                });
            }
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > crate::MAX_BODY_BYTES {
                        return Ok(Fetch::TooLarge {
                            url: target.clone(),
                            limit: crate::MAX_BODY_BYTES,
                            observed: bytes.len() + chunk.len(),
                        });
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    return Ok(Fetch::NetworkError {
                        url: target.clone(),
                        message: network_message(&error),
                    });
                }
            }
        }
        Ok(classify(target, status, &headers, &bytes))
    }

    /// Request one page of the anonymous For You feed through the public
    /// `/api/recommend/item_list/` POST route with webmssdk request attestation.
    pub async fn signed_feed_page(
        &self,
        base: &Url,
        cursor: Option<u64>,
        count: u32,
    ) -> Result<Fetch, WebError> {
        let session = match self.ready_feed_session(base).await? {
            Ok(session) => session,
            Err(fetch) => return Ok(fetch),
        };
        let target = recommend_url(base, cursor, count, &session.bootstrap)?;
        let script = session.sdk_js.clone();
        let session_for_task = session.clone();
        let target_text = target.to_string();
        let signed_url = tokio::task::spawn_blocking(move || {
            sign_request_url(
                &script,
                &session_for_task,
                &target_text,
                "POST",
                Some("application/json"),
                "",
            )
        })
        .await
        .map_err(|_| WebError::Signing("signing task failed"))??;
        self.send_signed_request(
            reqwest::Method::POST,
            &signed_url,
            &session.cookie_header,
            Some("application/json"),
            Some(""),
            "https://www.tiktok.com/foryou",
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_metadata_is_read_from_the_saved_page() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/web/foryou.body.txt");
        let html = std::fs::read_to_string(path).expect("fixture");
        let bootstrap = parse_feed_bootstrap(&html).expect("bootstrap");
        assert!(
            bootstrap
                .mssdk_url
                .as_str()
                .contains("/webmssdk/1.0.0.422/webmssdk.js")
        );
        assert_eq!(bootstrap.region, "sg-tiktok");
        assert_eq!(bootstrap.wid, "7719122153441953287");
        assert_eq!(bootstrap.language, "en");
        assert!(!bootstrap.client_ab_versions.is_empty());
    }

    #[test]
    fn recommend_url_contains_the_expected_public_parameters() {
        let bootstrap = FeedBootstrap {
            mssdk_url: Url::parse("https://example.test/webmssdk.js").expect("url"),
            region: "sg-tiktok".to_owned(),
            report_domain: "mssdk-sg.tiktok.com".to_owned(),
            wid: "123".to_owned(),
            odin_id: "456".to_owned(),
            web_id_created_time: "789".to_owned(),
            client_ab_versions: "1,2,3".to_owned(),
            language: "en".to_owned(),
            app_region: "VN".to_owned(),
        };
        let base = Url::parse("https://www.tiktok.com").expect("base");
        let url = recommend_url(&base, Some(7), 12, &bootstrap).expect("url");
        assert_eq!(url.path(), "/api/recommend/item_list/");
        let query: std::collections::HashMap<String, String> =
            url.query_pairs().into_owned().collect();
        assert_eq!(query.get("aid").map(String::as_str), Some("1988"));
        assert_eq!(query.get("cursor").map(String::as_str), Some("7"));
        assert_eq!(query.get("device_id").map(String::as_str), Some("123"));
        assert_eq!(query.get("odinId").map(String::as_str), Some("456"));
        assert_eq!(query.get("count").map(String::as_str), Some("12"));
        assert_eq!(query.get("from_page").map(String::as_str), Some("fyp"));
    }

    #[test]
    fn session_cookie_merge_keeps_page_issued_and_authenticated_cookies() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.append(
            reqwest::header::SET_COOKIE,
            "ttwid=abc%7C1; Path=/; HttpOnly".parse().expect("cookie"),
        );
        headers.append(
            reqwest::header::SET_COOKIE,
            "tt_csrf_token=csrf; path=/; domain=.tiktok.com"
                .parse()
                .expect("cookie"),
        );
        headers.append(
            reqwest::header::SET_COOKIE,
            "tt_chain_token=chain==; path=/; expires=Tue, 15 Jun 2027 00:00:00 GMT"
                .parse()
                .expect("cookie"),
        );
        let merged = merge_session_cookies(
            "sessionid=secret-session; sid_tt=secret-sid; tt_csrf_token=old",
            &headers,
        );
        assert_eq!(
            merged,
            "sessionid=secret-session; sid_tt=secret-sid; tt_csrf_token=csrf; \
             ttwid=abc%7C1; tt_chain_token=chain=="
        );
        assert_eq!(
            merge_session_cookies("ttwid=kept", &reqwest::header::HeaderMap::new()),
            "ttwid=kept"
        );
    }

    #[test]
    fn cookie_parsing_preserves_base64_padding() {
        let header = "ttwid=abc; msToken=abc_def-123=; other=x";
        assert_eq!(
            cookie_value(header, "msToken").as_deref(),
            Some("abc_def-123=")
        );
    }

    #[tokio::test]
    async fn media_session_headers_are_attached_only_to_tiktok_hosts() {
        let client = WebClient::for_tests().expect("client");
        {
            let mut slot = client.feed_session.lock().expect("session lock");
            *slot = Some(FeedSession {
                bootstrap: FeedBootstrap {
                    mssdk_url: Url::parse("https://example.test/webmssdk.js").expect("url"),
                    region: "sg-tiktok".to_owned(),
                    report_domain: "mssdk-sg.tiktok.com".to_owned(),
                    wid: "123".to_owned(),
                    odin_id: "456".to_owned(),
                    web_id_created_time: "789".to_owned(),
                    client_ab_versions: "1,2,3".to_owned(),
                    language: "en".to_owned(),
                    app_region: "VN".to_owned(),
                },
                sdk_js: String::new(),
                cookie_header: "ttwid=abc; msToken=def".to_owned(),
                ms_token: "def".to_owned(),
                ttwid: "abc".to_owned(),
            });
        }

        let tiktok =
            Url::parse("https://v16-webapp-prime.tiktok.com/video/tos/x.mp4").expect("tiktok url");
        let built = client
            .attach_media_session(client.client.get(tiktok.clone()), &tiktok)
            .await
            .build()
            .expect("request");
        assert_eq!(
            built
                .headers()
                .get(COOKIE)
                .and_then(|value| value.to_str().ok()),
            Some("ttwid=abc; msToken=def")
        );
        assert_eq!(
            built
                .headers()
                .get(reqwest::header::REFERER)
                .and_then(|value| value.to_str().ok()),
            Some("https://www.tiktok.com/")
        );

        for host in [
            "https://v16m.tiktokv.com/video/x.mp4",
            "https://p16-common-sign.tiktokcdn.com/x.jpeg",
            "http://127.0.0.1:9/v.mp4",
        ] {
            let url = Url::parse(host).expect("url");
            let built = client
                .attach_media_session(client.client.get(url.clone()), &url)
                .await
                .build()
                .expect("request");
            assert!(
                built.headers().get(COOKIE).is_none(),
                "{host} received the session cookie"
            );
            assert!(
                built.headers().get(reqwest::header::REFERER).is_none(),
                "{host} received the web referer"
            );
        }
    }
}
