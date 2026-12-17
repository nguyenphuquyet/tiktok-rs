//! Mock-server integration: every Phase 2 service is exercised against a local
//! `wiremock` instance, never against TikTok.
//!
//! This is the "mock server" deliverable. It lives in test code on purpose: the
//! production crate has no server and no listener. The fixtures are the saved
//! public samples, and the tests assert the same shapes the binary renders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use tiktok_app::{
    ANONYMOUS_IDENTITY_META, AnonymousClient, AppError, AssetRecord, CommentService, FeedService,
    FixtureFeed, LiveFeedService, OEmbedService, ProfileService, SuggestService, ThumbnailService,
    load_anonymous_identity, open_memory_store, open_store, page_body, save_anonymous_identity,
    sha256_hex,
};
use tiktok_core::{Availability, Barrier, Capability, CapabilityMap, DefaultCapabilityMap};
use tiktok_web::{IDENTITY_COOKIE, Url, WebClient};
use wiremock::matchers::{header_regex, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/web")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/web")
        .join(name)
}

fn url(input: &str) -> Url {
    input.parse().expect("url")
}

struct ClosedMap;

impl CapabilityMap for ClosedMap {
    fn availability(&self, _capability: Capability) -> Availability {
        Availability::Unavailable("offline test")
    }
}

async fn mount(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .and(header_regex("accept", "text/html"))
        .and(header_regex("user-agent", "Mozilla/5\\.0"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("foryou.body.txt")),
        )
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/comment/list/"))
        .and(query_param("aweme_id", "7697248772358769938"))
        .and(query_param("cursor", "0"))
        .and(header_regex("accept", "text/html"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_bytes(fixture("api/comment_list_1.json")),
        )
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/comment/list/reply/"))
        .and(query_param("item_id", "7697248772358769938"))
        .and(query_param("comment_id", "7697540261115052806"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_bytes(fixture("api/comment_reply.json")),
        )
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path("/@tiktok"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("profile_tiktok.body.txt")),
        )
        .mount(server)
        .await;

    let target = url("https://www.tiktok.com/@tiktok/video/6718335390845095173");
    Mock::given(method("GET"))
        .and(path("/oembed"))
        .and(query_param("url", target.as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_bytes(fixture("oembed.body.txt")),
        )
        .mount(server)
        .await;

    for (keyword, name) in [
        ("cat", "api/suggest_cat.json"),
        ("travel", "api/suggest_travel.json"),
    ] {
        Mock::given(method("GET"))
            .and(path("/api/search/suggest/guide/"))
            .and(query_param("keyword", keyword))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/json")
                    .set_body_bytes(fixture(name)),
            )
            .mount(server)
            .await;
    }

    Mock::given(method("GET"))
        .and(path("/challenge"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("root_browser.body.txt")),
        )
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path("/cover.png"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(fixture("thumb_sample.png")),
        )
        .mount(server)
        .await;
}

fn test_client(server: &MockServer) -> AnonymousClient {
    AnonymousClient::for_tests(url(&server.uri()), None).expect("client")
}

fn signed_feed_html(base: &str) -> String {
    format!(
        "<html><head>\
         <script id=\"tiktok-environment\" type=\"application/json\">\
         {{\"mssdk\":{{\"js\":\"{base}/sdk/webmssdk.js\",\"region\":\"sg-tiktok\",\"reportDomain\":\"mssdk.test\"}}}}\
         </script>\
         <script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">\
         {{\"__DEFAULT_SCOPE__\":{{\"webapp.app-context\":{{\"wid\":\"7719122153441953287\",\
         \"region\":\"VN\",\"language\":\"en\",\"webIdCreatedTime\":\"1797248185\",\
         \"odinId\":\"odin-test\",\"abTestVersion\":{{\"versionName\":\"1,2,3\"}}}}}}}}\
         </script></head><body></body></html>"
    )
}

fn fake_sdk_js(base: &str) -> String {
    format!(
        r#"(function () {{
  var base = "{base}";
  var originalFetch = window.fetch;
  var byted_acrawler = window.byted_acrawler = {{
    init: function () {{
      try {{
        var xhr = new XMLHttpRequest();
        xhr.open('GET', base + '/mssdk/web/resource?aid=1988', true);
        xhr.onreadystatechange = function () {{
          if (xhr.readyState === 4) {{
            document.cookie = 'msToken=fake-ms-token; path=/';
          }}
        }};
        xhr.send();
      }} catch (e) {{}}
    }}
  }};
  window.fetch = function (url, opts) {{
    var sep = url.indexOf('?') >= 0 ? '&' : '?';
    var signed = url + sep + 'X-Bogus=fake-bogus&X-Gnarly=fake-gnarly&X-Dynosaur=fake-dynosaur&msToken=fake-ms-token';
    return originalFetch(signed, opts);
  }};
}})();"#
    )
}

fn feed_page_json(ids: &[&str], has_more: bool) -> String {
    let items = ids
        .iter()
        .map(|id| format!("{{\"id\":\"{id}\",\"desc\":\"item {id}\"}}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("{{\"statusCode\":0,\"hasMore\":{has_more},\"itemList\":[{items}]}}")
}

#[tokio::test]
async fn the_mock_server_serves_feed_comments_and_a_challenge() {
    let server = MockServer::start().await;
    mount(&server).await;
    let client = WebClient::for_tests().expect("client");

    // 1. Feed HTML → classified page → two parsed items.
    let feed_fetch = client
        .get(url(&format!("{}/foryou", server.uri())))
        .await
        .expect("feed fetch");
    assert!(matches!(feed_fetch, tiktok_web::Fetch::Ok { .. }));
    let feed_html = page_body(feed_fetch).expect("feed body");
    let page = tiktok_parser::parse_foryou_html(&feed_html).expect("feed parse");
    assert_eq!(page.items.len(), 2);

    // 2. Comment JSON → comment page.
    let comments_fetch = client
        .get(url(&format!(
            "{}/api/comment/list/?aweme_id=7697248772358769938&cursor=0",
            server.uri()
        )))
        .await
        .expect("comments fetch");
    let comments_json = page_body(comments_fetch).expect("comments body");
    let comments = tiktok_parser::parse_comments(&comments_json).expect("comments parse");
    assert_eq!(comments.comments.len(), 5);
    assert_eq!(comments.total, 2_424);

    // 3. The 1,462-byte stub is a challenge, and maps to a documented block.
    let challenge_fetch = client
        .get(url(&format!("{}/challenge", server.uri())))
        .await
        .expect("challenge fetch");
    match page_body(challenge_fetch) {
        Err(AppError::Blocked { barrier, .. }) => assert_eq!(barrier, Barrier::WafChallenge),
        other => panic!("expected a documented block, got {other:?}"),
    }
}

#[tokio::test]
async fn every_phase_two_service_parses_its_fixture_through_the_transport() {
    let server = MockServer::start().await;
    mount(&server).await;
    let client = test_client(&server);

    let feed = LiveFeedService::new(client.clone(), Box::new(DefaultCapabilityMap))
        .load()
        .await
        .expect("feed");
    assert_eq!(feed.items.len(), 2);
    assert_eq!(feed.items[0].id, "7697248772358769938");

    let comments = CommentService::new(client.clone(), Box::new(DefaultCapabilityMap))
        .load_page("7697248772358769938", None)
        .await
        .expect("comments");
    assert_eq!(comments.comments.len(), 5);
    assert_eq!(comments.total, 2_424);
    assert_eq!(comments.comments[0].reply_comment_total, 39);

    let replies = CommentService::new(client.clone(), Box::new(DefaultCapabilityMap))
        .load_replies("7697248772358769938", "7697540261115052806", None)
        .await
        .expect("replies");
    assert_eq!(replies.comments.len(), 5);
    assert_eq!(replies.total, 39);
    assert!(replies.has_more);

    let header = ProfileService::new(client.clone())
        .load_header("@tiktok")
        .await
        .expect("profile");
    assert_eq!(header.author.unique_id, "tiktok");
    assert_eq!(header.follower_count, 97_886_491);
    assert_eq!(header.likes_count, 472_410_748);
    assert_eq!(header.video_count, 1_526);
    assert!(header.author.verified);

    let target = url("https://www.tiktok.com/@tiktok/video/6718335390845095173");
    let embed = OEmbedService::new(client.clone(), Box::new(DefaultCapabilityMap))
        .load(&target)
        .await
        .expect("oembed");
    assert_eq!(embed.width, Some(325));
    assert_eq!(embed.height, Some(578));
    assert_eq!(embed.provider_name, "TikTok");

    let cat = SuggestService::new(client.clone(), Box::new(DefaultCapabilityMap))
        .load("cat")
        .await
        .expect("suggest cat");
    assert_eq!(cat.suggestions.len(), 10);
    assert_eq!(cat.suggestions[0].word, "đan thy tự chọn ảnh thờ gây sốt");

    let travel = SuggestService::new(client, Box::new(DefaultCapabilityMap))
        .load("travel")
        .await
        .expect("suggest travel");
    assert_eq!(travel.suggestions.len(), 10);
    assert_eq!(travel.suggestions[0].word, "Trend Lặng Nhìn Lá Rơi Remix");
}

#[tokio::test]
async fn the_service_reads_the_same_fixture_without_a_socket() {
    let service = FeedService::new(
        Box::new(FixtureFeed::new(fixture_path("foryou.body.txt"))),
        Box::new(DefaultCapabilityMap),
    );
    let page = service.load().expect("feed");
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].video.bitrate_info.len(), 4);
}

#[tokio::test]
async fn thumbnails_decode_cache_in_memory_and_persist_to_sqlite() {
    let server = MockServer::start().await;
    mount(&server).await;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "tiktok-app-thumb-{}-{unique}.sqlite",
        std::process::id()
    ));
    let cover = format!("{}/cover.png", server.uri());

    {
        let store = open_store(&path).expect("store");
        let client = AnonymousClient::for_tests(url(&server.uri()), Some(store)).expect("client");
        let thumbs = ThumbnailService::new(client);
        let first = thumbs.fetch_cover(&cover, 100).await.expect("cover");
        assert_eq!(first.width, 4);
        assert_eq!(first.height, 4);
        assert_eq!(first.rgba.len(), 64);
        assert!(first.rgba[0] > 200 && first.rgba[1] < 140);
        assert_eq!(thumbs.memory_len(), 1);

        // Second call is a memory hit: no additional network request.
        let second = thumbs.fetch_cover(&cover, 101).await.expect("cover cached");
        assert_eq!(second, first);
        let requests = server.received_requests().await.expect("requests");
        let cover_hits = requests
            .iter()
            .filter(|request| request.url.path() == "/cover.png")
            .count();
        assert_eq!(cover_hits, 1);
    }

    let reopened = open_store(&path).expect("reopen store");
    assert_eq!(reopened.count_assets().expect("assets"), 1);
    let record = reopened
        .get_asset(&sha256_hex(&cover))
        .expect("get asset")
        .expect("asset row");
    assert_eq!(record.kind, "cover");
    assert_eq!(record.content_type.as_deref(), Some("image/png"));
    assert_eq!(record.fetched_at, 100);
    drop(reopened);

    // A fresh service with the same SQLite file serves the poster without
    // touching the server again.
    let store = open_store(&path).expect("reopen for service");
    let client = AnonymousClient::for_tests(url(&server.uri()), Some(store)).expect("client");
    let thumbs = ThumbnailService::new(client);
    let cached = thumbs.fetch_cover(&cover, 200).await.expect("disk cache");
    assert_eq!(cached.width, 4);
    assert_eq!(cached.height, 4);
    let requests = server.received_requests().await.expect("requests");
    let cover_hits = requests
        .iter()
        .filter(|request| request.url.path() == "/cover.png")
        .count();
    assert_eq!(cover_hits, 1);

    drop(thumbs);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
    let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
}

#[tokio::test]
async fn a_corrupt_cached_asset_falls_through_to_a_fresh_decode() {
    let server = MockServer::start().await;
    mount(&server).await;
    let cover = format!("{}/cover.png", server.uri());
    let store = open_memory_store().expect("store");
    store
        .put_asset(&AssetRecord {
            url_hash: sha256_hex(&cover),
            url: cover.clone(),
            kind: "cover".to_owned(),
            content_type: Some("image/png".to_owned()),
            bytes: b"not an image".to_vec(),
            fetched_at: 1,
            expires_at: None,
        })
        .expect("poison cache");
    let client = AnonymousClient::for_tests(url(&server.uri()), Some(store)).expect("client");
    let thumbs = ThumbnailService::new(client);
    let poster = thumbs.fetch_cover(&cover, 5).await.expect("fresh decode");
    assert_eq!(poster.width, 4);
    let requests = server.received_requests().await.expect("requests");
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.url.path() == "/cover.png")
            .count(),
        1
    );
}

#[tokio::test]
async fn thumbnails_reject_wrong_content_type_and_http_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/text.txt"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/plain")
                .set_body_string("hello"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/missing.png"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/broken.png"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(b"not png".to_vec()),
        )
        .mount(&server)
        .await;

    let client = test_client(&server);
    let thumbs = ThumbnailService::new(client);
    let wrong_type = thumbs
        .fetch_cover(&format!("{}/text.txt", server.uri()), 1)
        .await;
    assert!(matches!(wrong_type, Err(AppError::Image(_))));
    let missing = thumbs
        .fetch_cover(&format!("{}/missing.png", server.uri()), 1)
        .await;
    assert!(matches!(missing, Err(AppError::Transport { status: 404 })));
    let broken = thumbs
        .fetch_cover(&format!("{}/broken.png", server.uri()), 1)
        .await;
    assert!(matches!(broken, Err(AppError::Image(_))));
}

#[tokio::test]
async fn the_edge_identity_is_captured_persisted_and_reused_but_not_sent_to_cdn() {
    let server = MockServer::start().await;
    let issued = "edge-issued-identity-123";
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "set-cookie",
                    format!("{IDENTITY_COOKIE}={issued}; Path=/; HttpOnly"),
                )
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("foryou.body.txt")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/comment/list/"))
        .and(header_regex("cookie", issued))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_bytes(fixture("api/comment_list_1.json")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cover.png"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(fixture("thumb_sample.png")),
        )
        .mount(&server)
        .await;

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "tiktok-app-identity-{}-{unique}.sqlite",
        std::process::id()
    ));
    {
        let store = open_store(&path).expect("store");
        let client = AnonymousClient::for_tests(url(&server.uri()), Some(store)).expect("client");
        assert_eq!(client.identity(), None);

        let feed = LiveFeedService::new(client.clone(), Box::new(DefaultCapabilityMap))
            .load()
            .await
            .expect("feed");
        assert_eq!(feed.items.len(), 2);
        assert_eq!(client.identity().as_deref(), Some(issued));

        let comments = CommentService::new(client.clone(), Box::new(DefaultCapabilityMap))
            .load_page("7697248772358769938", None)
            .await
            .expect("comment request carried the identity");
        assert_eq!(comments.comments.len(), 5);

        let thumbs = ThumbnailService::new(client);
        thumbs
            .fetch_cover(&format!("{}/cover.png", server.uri()), 1)
            .await
            .expect("cover");
        let requests = server.received_requests().await.expect("requests");
        let cover_request = requests
            .iter()
            .find(|request| request.url.path() == "/cover.png")
            .expect("cover request");
        assert!(!cover_request.headers.contains_key("cookie"));
    }

    let reopened = open_store(&path).expect("reopen");
    assert_eq!(
        load_anonymous_identity(&reopened).as_deref(),
        Some(issued),
        "identity was not persisted under {ANONYMOUS_IDENTITY_META}"
    );
    assert_eq!(
        reopened.get_meta(ANONYMOUS_IDENTITY_META).expect("meta"),
        Some(issued.to_owned())
    );
    drop(reopened);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
    let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
}

#[tokio::test]
async fn a_saved_identity_is_loaded_from_the_store_and_attached() {
    let server = MockServer::start().await;
    let saved = "persisted-identity-xyz";
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .and(header_regex("cookie", saved))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("foryou.body.txt")),
        )
        .mount(&server)
        .await;

    let store = open_memory_store().expect("store");
    save_anonymous_identity(&store, saved).expect("save");
    assert_eq!(load_anonymous_identity(&store).as_deref(), Some(saved));
    let client = AnonymousClient::for_tests(url(&server.uri()), Some(store)).expect("client");
    assert_eq!(client.identity().as_deref(), Some(saved));
    let page = LiveFeedService::new(client, Box::new(DefaultCapabilityMap))
        .load()
        .await
        .expect("feed with saved identity");
    assert_eq!(page.items.len(), 2);
}

#[tokio::test]
async fn a_waf_challenge_becomes_a_gated_state_not_a_crash() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("root_browser.body.txt")),
        )
        .mount(&server)
        .await;
    let client = test_client(&server);
    match LiveFeedService::new(client, Box::new(DefaultCapabilityMap))
        .load()
        .await
    {
        Err(AppError::Blocked { barrier, .. }) => assert_eq!(barrier, Barrier::WafChallenge),
        other => panic!("expected Blocked, got {other:?}"),
    }
}

#[tokio::test]
async fn a_rate_limit_surfaces_its_retry_after_hint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "120")
                .set_body_string("slow down"),
        )
        .mount(&server)
        .await;
    let client = test_client(&server);
    match LiveFeedService::new(client, Box::new(DefaultCapabilityMap))
        .load()
        .await
    {
        Err(AppError::RateLimited { retry_after }) => assert_eq!(retry_after, Some(120)),
        other => panic!("expected RateLimited, got {other:?}"),
    }
}

#[tokio::test]
async fn a_transport_failure_is_a_redacted_network_state() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    drop(listener);
    let client =
        AnonymousClient::for_tests(url(&format!("http://{address}")), None).expect("client");
    match LiveFeedService::new(client, Box::new(DefaultCapabilityMap))
        .load()
        .await
    {
        Err(AppError::Network { message }) => {
            assert!(!message.contains("127.0.0.1"));
            assert!(!message.contains("foryou"));
        }
        other => panic!("expected Network, got {other:?}"),
    }
}

#[tokio::test]
async fn load_falls_back_to_the_signed_feed_when_the_ssr_scope_is_missing() {
    let server = MockServer::start().await;
    let base = server.uri();
    // The island carries `webapp.app-context` (enough to bootstrap signing)
    // but no `webapp.foryou.video` scope, so the SSR parse returns a parse
    // error and the initial load must use the signed recommend endpoint.
    let html = signed_feed_html(&base);
    let sdk = fake_sdk_js(&base);
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .insert_header("set-cookie", "ttwid=test-ttwid; Path=/; HttpOnly")
                .set_body_string(html),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sdk/webmssdk.js"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/javascript")
                .set_body_string(sdk),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/mssdk/web/resource"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .insert_header("set-cookie", "msToken=fake-ms-token; Path=/; HttpOnly")
                .set_body_string("{}"),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/recommend/item_list/"))
        .and(query_param("cursor", "0"))
        .and(query_param("count", "12"))
        .and(query_param("X-Bogus", "fake-bogus"))
        .and(query_param("X-Gnarly", "fake-gnarly"))
        .and(query_param("X-Dynosaur", "fake-dynosaur"))
        .and(header_regex("cookie", "ttwid=test-ttwid"))
        .and(header_regex("cookie", "msToken=fake-ms-token"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_string(feed_page_json(&["900", "901", "902"], true)),
        )
        .mount(&server)
        .await;

    let client = test_client(&server);
    let service = LiveFeedService::new(client.clone(), Box::new(DefaultCapabilityMap));
    let page = service.load().await.expect("signed fallback");
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["900", "901", "902"]
    );
    assert_eq!(client.feed_cursor(), Some(3));
}

#[tokio::test]
async fn load_more_filters_seen_ids_and_in_page_duplicates() {
    let server = MockServer::start().await;
    let base = server.uri();
    let html = signed_feed_html(&base);
    let sdk = fake_sdk_js(&base);
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .insert_header("set-cookie", "ttwid=test-ttwid; Path=/; HttpOnly")
                .set_body_string(html),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sdk/webmssdk.js"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/javascript")
                .set_body_string(sdk),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/mssdk/web/resource"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .insert_header("set-cookie", "msToken=fake-ms-token; Path=/; HttpOnly")
                .set_body_string("{}"),
        )
        .mount(&server)
        .await;
    for (cursor, ids, has_more) in [
        ("0", vec!["100", "100", "200"], true),
        ("3", vec!["200", "200", "300"], true),
        ("6", vec!["300"], false),
    ] {
        Mock::given(method("POST"))
            .and(path("/api/recommend/item_list/"))
            .and(query_param("aid", "1988"))
            .and(query_param("cursor", cursor))
            .and(query_param("X-Bogus", "fake-bogus"))
            .and(query_param("X-Gnarly", "fake-gnarly"))
            .and(query_param("X-Dynosaur", "fake-dynosaur"))
            .and(query_param("msToken", "fake-ms-token"))
            .and(header_regex("cookie", "ttwid=test-ttwid"))
            .and(header_regex("cookie", "msToken=fake-ms-token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/json")
                    .set_body_string(feed_page_json(&ids, has_more)),
            )
            .mount(&server)
            .await;
    }
    let client = test_client(&server);
    let service = LiveFeedService::new(client.clone(), Box::new(DefaultCapabilityMap));

    let mut seen = HashSet::new();
    seen.insert("100".to_owned());
    let more = service.load_more(&seen).await.expect("load more");
    assert_eq!(
        more.items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["200"]
    );
    assert!(more.has_more);
    assert_eq!(client.feed_cursor(), Some(3));

    seen.insert("200".to_owned());
    let second = service.load_more(&seen).await.expect("second load more");
    assert_eq!(
        second
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["300"]
    );
    assert!(second.has_more);
    assert_eq!(client.feed_cursor(), Some(6));

    seen.insert("300".to_owned());
    let none = service.load_more(&seen).await.expect("no fresh items");
    assert!(none.items.is_empty());
    assert!(!none.has_more);

    let requests = server.received_requests().await.expect("requests");
    let api_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.url.path() == "/api/recommend/item_list/")
        .collect();
    assert_eq!(api_requests.len(), 3);
    for request in api_requests {
        assert_eq!(request.method, "POST");
        assert!(request.body.is_empty());
        assert_eq!(
            request
                .url
                .query_pairs()
                .find(|(key, _)| key == "count")
                .map(|(_, value)| value.into_owned()),
            Some("12".to_owned())
        );
    }

    match LiveFeedService::new(client, Box::new(ClosedMap))
        .load_more(&seen)
        .await
    {
        Err(AppError::Gated {
            capability: Capability::FeedPagination,
            ..
        }) => {}
        other => panic!("expected Gated FeedPagination, got {other:?}"),
    }

    let challenge_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/foryou"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("root_browser.body.txt")),
        )
        .mount(&challenge_server)
        .await;
    let challenge_client = test_client(&challenge_server);
    match LiveFeedService::new(challenge_client, Box::new(DefaultCapabilityMap))
        .load_more(&seen)
        .await
    {
        Err(AppError::Blocked { barrier, .. }) => assert_eq!(barrier, Barrier::WafChallenge),
        other => panic!("expected Blocked WafChallenge, got {other:?}"),
    }
}

#[tokio::test]
async fn an_http_error_is_reported_with_its_status() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/@tiktok"))
        .respond_with(ResponseTemplate::new(500).set_body_string("oops"))
        .mount(&server)
        .await;
    let client = test_client(&server);
    match ProfileService::new(client).load_header("tiktok").await {
        Err(AppError::Transport { status }) => assert_eq!(status, 500),
        other => panic!("expected Transport, got {other:?}"),
    }
}

#[tokio::test]
async fn closed_capabilities_never_open_a_socket() {
    let server = MockServer::start().await;
    mount(&server).await;
    let client = test_client(&server);

    assert!(matches!(
        LiveFeedService::new(client.clone(), Box::new(ClosedMap))
            .load()
            .await,
        Err(AppError::Gated {
            capability: Capability::FeedSample,
            ..
        })
    ));
    assert!(matches!(
        CommentService::new(client.clone(), Box::new(ClosedMap))
            .load_page("7697248772358769938", None)
            .await,
        Err(AppError::Gated {
            capability: Capability::Comments,
            ..
        })
    ));
    assert!(matches!(
        CommentService::new(client.clone(), Box::new(ClosedMap))
            .load_replies("7697248772358769938", "7697540261115052806", None)
            .await,
        Err(AppError::Gated {
            capability: Capability::Replies,
            ..
        })
    ));
    assert!(matches!(
        SuggestService::new(client.clone(), Box::new(ClosedMap))
            .load("cat")
            .await,
        Err(AppError::Gated {
            capability: Capability::SearchSuggestions,
            ..
        })
    ));
    let target = url("https://www.tiktok.com/@tiktok/video/6718335390845095173");
    assert!(matches!(
        OEmbedService::new(client, Box::new(ClosedMap))
            .load(&target)
            .await,
        Err(AppError::Gated {
            capability: Capability::OEmbed,
            ..
        })
    ));
    let requests = server.received_requests().await.expect("requests");
    assert!(requests.is_empty(), "a gated service made a request");
}
