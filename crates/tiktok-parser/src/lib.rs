//! Pure parsing for TikTok Web HTML and JSON.
//!
//! There is no network, no clock, no filesystem access and no global state in
//! this crate. Every shape here was observed in a saved fixture; the citation
//! next to a type is the document that explains why the field exists.
//!
//! Two rules matter more than the field list:
//!
//! 1. **Tolerance is explicit.** TikTok mixes numbers and numeric strings
//!    (`statsV2`), and nested URL holders use PascalCase (`bitrateInfo[].PlayAddr`).
//!    A parser that guesses one shape will drop real items.
//! 2. **A challenge is not HTML.** The caller must classify the response before
//!    calling [`extract_island`]; this crate deliberately has no WAF logic.

#![forbid(unsafe_code)]

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// The script id that carries the server-rendered state (E08).
pub const ISLAND_MARKER: &str = "__UNIVERSAL_DATA_FOR_REHYDRATION__";

/// The top-level key inside the island (E08).
pub const SCOPE_KEY: &str = "__DEFAULT_SCOPE__";

/// The scope key holding the For You items (E02).
pub const FORYOU_SCOPE: &str = "webapp.foryou.video";

/// The scope key holding the public profile header (R2).
pub const PROFILE_SCOPE: &str = "webapp.user-detail";

/// Everything that can go wrong while parsing a saved page.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("hydration island not found in HTML")]
    IslandMissing,
    #[error("scope `{0}` missing from the hydration island")]
    ScopeMissing(&'static str),
    #[error("island is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

// ---------------------------------------------------------------------------
// Island extraction
// ---------------------------------------------------------------------------

/// Return the JSON text between the hydration `<script>` tag and `</script>`.
///
/// The marker is searched for first, then the first `>` after it. The slice is
/// rejected if a `<` appears before that `>`, which would mean the marker was
/// inside body text rather than the script's opening tag.
pub fn extract_island(html: &str) -> Result<&str, ParseError> {
    let marker = html.find(ISLAND_MARKER).ok_or(ParseError::IslandMissing)?;
    let after_marker = &html[marker..];
    let open = after_marker.find('>').ok_or(ParseError::IslandMissing)?;
    if after_marker[..open].contains('<') {
        return Err(ParseError::IslandMissing);
    }
    let start = marker + open + 1;
    let rest = &html[start..];
    let end = rest.find("</script>").ok_or(ParseError::IslandMissing)?;
    Ok(&rest[..end])
}

/// Parse the island into the `__DEFAULT_SCOPE__` object.
pub fn parse_scope(island_json: &str) -> Result<Value, ParseError> {
    let value: Value = serde_json::from_str(island_json)?;
    value
        .get(SCOPE_KEY)
        .cloned()
        .ok_or(ParseError::ScopeMissing(SCOPE_KEY))
}

/// Parse a saved `/foryou` page into its items.
pub fn parse_foryou_html(html: &str) -> Result<FeedPage, ParseError> {
    let island = extract_island(html)?;
    let scope = parse_scope(island)?;
    let raw = scope
        .get(FORYOU_SCOPE)
        .ok_or(ParseError::ScopeMissing(FORYOU_SCOPE))?;
    let feed: RawFeed = serde_json::from_value(raw.clone())?;
    Ok(FeedPage {
        items: feed.item_list,
        status_code: feed.status_code,
        has_more: feed.has_more,
        cursor: feed.cursor,
    })
}

/// Parse the JSON body of `/api/recommend/item_list/`.
///
/// The pagination API returns the same `itemList` item shape as the SSR
/// hydration scope, wrapped in a response object with `statusCode`/`hasMore`.
pub fn parse_feed_json(json: &str) -> Result<FeedPage, ParseError> {
    let feed: RawFeed = serde_json::from_str(json)?;
    Ok(FeedPage {
        items: feed.item_list,
        status_code: feed.status_code,
        has_more: feed.has_more,
        cursor: feed.cursor,
    })
}

/// Parse a saved `/@handle` page into its public profile header.
pub fn parse_profile_html(html: &str) -> Result<ProfileHeader, ParseError> {
    let island = extract_island(html)?;
    let scope = parse_scope(island)?;
    let raw = scope
        .get(PROFILE_SCOPE)
        .ok_or(ParseError::ScopeMissing(PROFILE_SCOPE))?;
    profile_from_value(raw)
}

/// Parse the JSON body of the profile `user-detail` scope.
///
/// The same shape appears inside the SSR hydration island and in saved JSON
/// fixtures, so both entry points share one tolerant deserializer.
pub fn parse_profile_json(json: &str) -> Result<ProfileHeader, ParseError> {
    let value: Value = serde_json::from_str(json)?;
    profile_from_value(&value)
}

fn profile_from_value(value: &Value) -> Result<ProfileHeader, ParseError> {
    let raw: RawProfile = serde_json::from_value(value.clone())?;
    let info = raw.user_info;
    let v2 = info.stats_v2;
    let v1 = info.stats;
    let prefer_v2 = v2.follower_count > 0
        || v2.following_count > 0
        || v2.heart_count > 0
        || v2.heart > 0
        || v2.video_count > 0;
    let counts = if prefer_v2 { v2 } else { v1 };
    let likes_count = if counts.heart_count > 0 {
        counts.heart_count
    } else {
        counts.heart
    };
    Ok(ProfileHeader {
        author: info.user,
        follower_count: counts.follower_count,
        following_count: counts.following_count,
        likes_count,
        video_count: counts.video_count,
        status_code: raw.status_code,
    })
}

/// Parse the JSON body of `/oembed`.
pub fn parse_oembed(json: &str) -> Result<OEmbed, ParseError> {
    let value: Value = serde_json::from_str(json)?;
    Ok(serde_json::from_value(value)?)
}

/// Parse the JSON body of `/api/comment/list/` (E15).
pub fn parse_comments(json: &str) -> Result<CommentPage, ParseError> {
    let raw: RawCommentPage = serde_json::from_str(json)?;
    Ok(CommentPage {
        comments: raw.comments,
        total: raw.total,
        has_more: raw.has_more,
        cursor: raw.cursor,
        status_code: raw.status_code,
    })
}

/// Parse the JSON body of `/api/search/general/full/`.
pub fn parse_search(json: &str) -> Result<SearchPage, ParseError> {
    let root: Value = serde_json::from_str(json)?;
    let status_code = root
        .get("status_code")
        .or_else(|| root.get("statusCode"))
        .and_then(value_to_i64)
        .unwrap_or(0);
    let has_more = root
        .get("has_more")
        .or_else(|| root.get("hasMore"))
        .and_then(value_to_bool);
    let cursor = root.get("cursor").and_then(value_to_u64);
    let mut items = Vec::new();
    let mut users = Vec::new();
    if let Some(entries) = root.get("data").and_then(Value::as_array) {
        for entry in entries {
            collect_search_entry(entry, &mut items, &mut users);
        }
    }
    Ok(SearchPage {
        items,
        users,
        has_more,
        cursor,
        status_code,
    })
}

fn collect_search_entry(entry: &Value, items: &mut Vec<Item>, users: &mut Vec<SearchUser>) {
    let Value::Object(map) = entry else {
        return;
    };
    if let Some(item) = map.get("item")
        && let Some(parsed) = item_from_search_value(item)
    {
        items.push(parsed);
    }
    if let Some(list) = map
        .get("item_list")
        .or_else(|| map.get("itemList"))
        .and_then(Value::as_array)
    {
        for item in list {
            if let Some(parsed) = item_from_search_value(item) {
                items.push(parsed);
            }
        }
    }
    if let Some(list) = map
        .get("user_list")
        .or_else(|| map.get("userList"))
        .and_then(Value::as_array)
    {
        for user in list {
            if let Some(parsed) = user_from_search_value(user) {
                users.push(parsed);
            }
        }
    }
    let has_nested_user = ["user_info", "userInfo", "user"]
        .iter()
        .any(|key| map.contains_key(*key));
    for key in ["user_info", "userInfo", "user"] {
        if let Some(user) = map.get(key)
            && let Some(parsed) = user_from_search_value(user)
        {
            users.push(parsed);
        }
    }
    if let Some(parsed) = item_from_search_value(entry) {
        items.push(parsed);
    } else if !has_nested_user && let Some(parsed) = user_from_search_value(entry) {
        users.push(parsed);
    }
}

fn item_from_search_value(value: &Value) -> Option<Item> {
    let Value::Object(map) = value else {
        return None;
    };
    let looks_like_item =
        map.contains_key("video") || map.contains_key("author") || map.contains_key("desc");
    if !looks_like_item {
        return None;
    }
    let item: Item = serde_json::from_value(value.clone()).ok()?;
    if item.id.trim().is_empty() {
        return None;
    }
    Some(item)
}

fn search_string(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(found) = map.get(*key).and_then(value_to_string) {
            let trimmed = found.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn search_url_field(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(found) = map.get(*key).and_then(first_url) {
            return Some(found);
        }
    }
    None
}

fn user_from_search_value(value: &Value) -> Option<SearchUser> {
    let Value::Object(map) = value else {
        return None;
    };
    for key in ["user", "userInfo", "user_info"] {
        if let Some(nested) = map.get(key)
            && let Some(parsed) = user_from_search_value(nested)
        {
            return Some(parsed);
        }
    }
    let unique_id = search_string(map, &["uniqueId", "unique_id"]);
    let nickname = search_string(map, &["nickname"]);
    let id = search_string(map, &["id", "uid"]);
    if unique_id.is_none() && (nickname.is_none() || id.is_none()) {
        return None;
    }
    if unique_id.is_none() && id.is_none() {
        return None;
    }
    Some(SearchUser {
        id: id.unwrap_or_default(),
        unique_id: unique_id.unwrap_or_default(),
        nickname: nickname.unwrap_or_default(),
        avatar: search_url_field(
            map,
            &[
                "avatarThumb",
                "avatarMedium",
                "avatarLarger",
                "avatar_thumb",
                "avatar_medium",
                "avatar_larger",
            ],
        ),
        signature: search_string(map, &["signature"]).unwrap_or_default(),
        verified: map.get("verified").and_then(value_to_bool).unwrap_or(false),
        sec_uid: search_string(map, &["secUid", "sec_uid"]),
    })
}

/// Parse the JSON body of the public suggest route (`/api/search/suggest/guide/`).
pub fn parse_suggestions(json: &str) -> Result<SuggestionPage, ParseError> {
    let raw: RawSuggestionPage = serde_json::from_str(json)?;
    Ok(SuggestionPage {
        suggestions: raw.data,
        status_code: raw.status_code,
    })
}

// ---------------------------------------------------------------------------
// Feed types
// ---------------------------------------------------------------------------

/// One page of For You items. The endpoint has no cursor in the SSR sample, so
/// both pagination fields are optional rather than invented.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedPage {
    pub items: Vec<Item>,
    pub status_code: i64,
    pub has_more: Option<bool>,
    pub cursor: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFeed {
    #[serde(default)]
    item_list: Vec<Item>,
    #[serde(default)]
    status_code: i64,
    #[serde(default)]
    has_more: Option<bool>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    cursor: Option<u64>,
}

/// A single video item. Only fields the client renders or stores are typed;
/// everything else stays in the raw JSON retained by the store.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    #[serde(default, deserialize_with = "de_string_default")]
    pub id: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default, deserialize_with = "de_opt_u64")]
    pub create_time: Option<u64>,
    #[serde(default)]
    pub video: Video,
    #[serde(default)]
    pub author: Author,
    #[serde(default)]
    pub music: Option<Music>,
    #[serde(default)]
    pub stats: Stats,
    #[serde(default, rename = "statsV2")]
    pub stats_v2: StatsV2,
    #[serde(default)]
    pub text_extra: Vec<TextExtra>,
    #[serde(default)]
    pub challenges: Vec<Challenge>,
    #[serde(default, rename = "isAd")]
    pub is_ad: bool,
}

impl Item {
    /// The progressive URL the item's `<video>` tag used, if present.
    pub fn primary_play_url(&self) -> Option<&str> {
        self.video.play_addr.as_deref()
    }

    /// The authored text with hashtags left inline (the UI builds the spans).
    pub fn caption(&self) -> &str {
        &self.desc
    }
}

/// The item's video block (E19/E20).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    #[serde(default)]
    pub id: String,
    #[serde(default, deserialize_with = "de_u32_zero")]
    pub width: u32,
    #[serde(default, deserialize_with = "de_u32_zero")]
    pub height: u32,
    /// Seconds in the SSR sample; the player multiplies by 1000 once.
    #[serde(default, deserialize_with = "de_u32_zero")]
    pub duration: u32,
    #[serde(default)]
    pub ratio: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub cover: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub origin_cover: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub dynamic_cover: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub play_addr: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub download_addr: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub share_cover: Option<String>,
    #[serde(default)]
    pub codec_type: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub definition: Option<String>,
    #[serde(default, rename = "bitrateInfo")]
    pub bitrate_info: Vec<BitrateInfo>,
}

/// One adaptive variant. The keys are PascalCase because this is a different
/// producer from the camelCase item object (`TIKTOK_DATA_MODELS.md` §5).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct BitrateInfo {
    #[serde(rename = "Bitrate", default, deserialize_with = "de_u64_zero")]
    pub bitrate: u64,
    #[serde(rename = "QualityType", default, deserialize_with = "de_i64_zero")]
    pub quality_type: i64,
    #[serde(rename = "BitrateFPS", default, deserialize_with = "de_u32_zero")]
    pub fps: u32,
    #[serde(rename = "GearName", default)]
    pub gear_name: String,
    #[serde(rename = "PlayAddr", default)]
    pub play_addr: Option<PlayAddr>,
    #[serde(rename = "CodecType", default)]
    pub codec_type: Option<String>,
    #[serde(rename = "Format", default)]
    pub format: Option<String>,
    #[serde(rename = "MVMAF", default, deserialize_with = "de_opt_f64")]
    pub mvmaf: Option<f64>,
}

impl BitrateInfo {
    /// First URL of this variant, if the producer supplied one.
    pub fn first_url(&self) -> Option<&str> {
        self.play_addr
            .as_ref()
            .and_then(|p| p.url_list.first())
            .map(String::as_str)
    }
}

/// The nested address holder inside `bitrateInfo`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct PlayAddr {
    #[serde(rename = "DataSize", default, deserialize_with = "de_opt_u64")]
    pub data_size: Option<u64>,
    #[serde(rename = "Width", default, deserialize_with = "de_u32_zero")]
    pub width: u32,
    #[serde(rename = "Height", default, deserialize_with = "de_u32_zero")]
    pub height: u32,
    #[serde(rename = "Uri", default)]
    pub uri: Option<String>,
    #[serde(rename = "UrlList", default)]
    pub url_list: Vec<String>,
}

/// The item's author block.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Author {
    #[serde(default, deserialize_with = "de_string_default")]
    pub id: String,
    #[serde(default)]
    pub unique_id: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub avatar_thumb: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub avatar_medium: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub avatar_larger: Option<String>,
    #[serde(default)]
    pub signature: String,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub verified: bool,
    #[serde(default)]
    pub sec_uid: Option<String>,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub private_account: bool,
}

impl Author {
    pub fn avatar(&self) -> Option<&str> {
        self.avatar_medium
            .as_deref()
            .or(self.avatar_thumb.as_deref())
            .or(self.avatar_larger.as_deref())
    }
}

/// Sound metadata attached to an item.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Music {
    #[serde(default, deserialize_with = "de_string_default")]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author_name: String,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub original: bool,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub duration: u64,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub play_url: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub cover_medium: Option<String>,
}

/// Integer counters. The same values appear as strings in [`StatsV2`].
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub digg_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub share_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub comment_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub play_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub collect_count: u64,
}

/// The string-encoded counter block. Kept separate so a producer can switch one
/// without breaking the other (`TIKTOK_DATA_MODELS.md` §5.1).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StatsV2 {
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub digg_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub share_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub comment_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub play_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub collect_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub repost_count: u64,
}

/// A hashtag / mention span inside the caption.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TextExtra {
    #[serde(default)]
    pub hashtag_name: Option<String>,
    #[serde(default, deserialize_with = "de_opt_string")]
    pub hashtag_id: Option<String>,
    #[serde(default, deserialize_with = "de_u32_zero")]
    pub start: u32,
    #[serde(default, deserialize_with = "de_u32_zero")]
    pub end: u32,
    #[serde(default, rename = "type")]
    pub kind: i64,
    #[serde(default, deserialize_with = "de_opt_string")]
    pub user_id: Option<String>,
    #[serde(default)]
    pub user_unique_id: Option<String>,
}

/// A hashtag challenge attached to an item.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    #[serde(default, deserialize_with = "de_string_default")]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub desc: Option<String>,
}

// ---------------------------------------------------------------------------
// Comments
// ---------------------------------------------------------------------------

/// One page of comments from `/api/comment/list/` (E15).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommentPage {
    pub comments: Vec<Comment>,
    pub total: u64,
    pub has_more: bool,
    pub cursor: u64,
    pub status_code: i64,
}

#[derive(Debug, Deserialize)]
struct RawCommentPage {
    #[serde(default)]
    comments: Vec<Comment>,
    #[serde(default, deserialize_with = "de_u64_zero")]
    total: u64,
    #[serde(default, deserialize_with = "de_bool_default")]
    has_more: bool,
    #[serde(default, deserialize_with = "de_u64_zero")]
    cursor: u64,
    #[serde(default, deserialize_with = "de_i64_zero")]
    status_code: i64,
}

/// A comment. Snake_case keys are the route's own wire shape, not the item's.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Comment {
    #[serde(default, deserialize_with = "de_string_default")]
    pub cid: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, deserialize_with = "de_string_default")]
    pub aweme_id: String,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub create_time: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub digg_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    pub reply_comment_total: u64,
    #[serde(default)]
    pub user: CommentUser,
    #[serde(default)]
    pub text_extra: Vec<TextExtra>,
}

/// The comment author. Avatar holders are objects with a `url_list`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct CommentUser {
    #[serde(default, deserialize_with = "de_string_default")]
    pub uid: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub unique_id: String,
    #[serde(default)]
    pub sec_uid: Option<String>,
    #[serde(default, deserialize_with = "de_opt_url")]
    pub avatar_thumb: Option<String>,
    #[serde(default, deserialize_with = "de_bool_default")]
    pub verified: bool,
}

// ---------------------------------------------------------------------------
// Profile, oEmbed and suggestions
// ---------------------------------------------------------------------------

/// The public profile header from `webapp.user-detail` (R2).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProfileHeader {
    pub author: Author,
    pub follower_count: u64,
    pub following_count: u64,
    pub likes_count: u64,
    pub video_count: u64,
    pub status_code: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProfile {
    #[serde(default)]
    user_info: RawProfileInfo,
    #[serde(default, deserialize_with = "de_i64_zero")]
    status_code: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProfileInfo {
    #[serde(default)]
    user: Author,
    #[serde(default)]
    stats: RawProfileStats,
    #[serde(default)]
    stats_v2: RawProfileStats,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProfileStats {
    #[serde(default, deserialize_with = "de_u64_zero")]
    follower_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    following_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    heart_count: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    heart: u64,
    #[serde(default, deserialize_with = "de_u64_zero")]
    video_count: u64,
}

/// The oEmbed response body. Numeric dimensions arrive as strings in the
/// observed sample, so they are parsed tolerantly.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct OEmbed {
    #[serde(default)]
    pub version: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default, deserialize_with = "de_opt_u32")]
    pub width: Option<u32>,
    #[serde(default, deserialize_with = "de_opt_u32")]
    pub height: Option<u32>,
    #[serde(default)]
    pub html: String,
    #[serde(default)]
    pub provider_url: String,
    #[serde(default)]
    pub provider_name: String,
    #[serde(default, deserialize_with = "de_opt_string")]
    pub embed_product_id: Option<String>,
    #[serde(default)]
    pub embed_type: String,
}

/// One trending search suggestion. The public route ignores the query.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Suggestion {
    #[serde(default)]
    pub word: String,
    #[serde(default, deserialize_with = "de_opt_string")]
    pub group_id: Option<String>,
}

/// One user result from `/api/search/general/full/`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchUser {
    pub id: String,
    pub unique_id: String,
    pub nickname: String,
    pub avatar: Option<String>,
    pub signature: String,
    pub verified: bool,
    pub sec_uid: Option<String>,
}

/// One page of mixed search results from `/api/search/general/full/`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchPage {
    pub items: Vec<Item>,
    pub users: Vec<SearchUser>,
    pub has_more: Option<bool>,
    pub cursor: Option<u64>,
    pub status_code: i64,
}

/// One page of suggestions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SuggestionPage {
    pub suggestions: Vec<Suggestion>,
    pub status_code: i64,
}

#[derive(Debug, Deserialize)]
struct RawSuggestionPage {
    #[serde(default)]
    data: Vec<Suggestion>,
    #[serde(default, deserialize_with = "de_i64_zero")]
    status_code: i64,
}

// ---------------------------------------------------------------------------
// Tolerant deserializers
// ---------------------------------------------------------------------------

fn value_to_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|i| u64::try_from(i).ok()))
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|f| f.is_finite() && *f >= 0.0)
                    .map(|f| f as u64)
            }),
        Value::String(text) => text.trim().parse::<u64>().ok().or_else(|| {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f as u64)
        }),
        Value::Bool(true) => Some(1),
        Value::Bool(false) => Some(0),
        _ => None,
    }
}

fn value_to_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|u| i64::try_from(u).ok()))
            .or_else(|| number.as_f64().map(|f| f as i64)),
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| text.trim().parse::<f64>().ok().map(|f| f as i64)),
        Value::Bool(true) => Some(1),
        Value::Bool(false) => Some(0),
        _ => None,
    }
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn value_to_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => number.as_i64().map(|i| i != 0),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" | "" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Extract the first URL from a string, `{"url_list": [...]}` or `{"UrlList": [...]}`.
fn first_url(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Array(items) => items.iter().find_map(first_url),
        Value::Object(map) => {
            for key in ["UrlList", "url_list", "urlList", "url"] {
                if let Some(found) = map.get(key).and_then(first_url) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn de_u64_zero<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value_to_u64(&value).unwrap_or(0))
}

fn de_i64_zero<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value_to_i64(&value).unwrap_or(0))
}

fn de_opt_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(value_to_u64))
}

fn de_opt_u32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value
        .as_ref()
        .and_then(value_to_u64)
        .and_then(|n| u32::try_from(n).ok()))
}

fn de_opt_f64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    })
}

fn de_u32_zero<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value_to_u64(&value)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0))
}

fn de_string_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value_to_string(&value).unwrap_or_default())
}

fn de_opt_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(value_to_string))
}

fn de_bool_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value_to_bool(&value).unwrap_or(false))
}

fn de_opt_url<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(first_url))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/web")
            .join(name);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
    }

    #[test]
    fn island_is_extracted_without_the_script_tag() {
        let html = fixture("foryou.body.txt");
        let island = extract_island(&html).expect("island");
        assert!(island.starts_with("{\"__DEFAULT_SCOPE__\""));
        assert!(!island.contains("</script>"));
        assert!(island.len() > 300_000);
    }

    #[test]
    fn a_waf_stub_is_not_an_island() {
        let html = fixture("root_browser.body.txt");
        assert!(matches!(
            extract_island(&html),
            Err(ParseError::IslandMissing)
        ));
    }

    #[test]
    fn foryou_parses_to_two_items_with_the_observed_fields() {
        let page = parse_foryou_html(&fixture("foryou.body.txt")).expect("feed");
        assert_eq!(page.status_code, 0);
        assert_eq!(page.items.len(), 2);
        let ids: Vec<&str> = page.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            ["7697248772358769938", "7693113599358864647"],
            "the sample must not silently rotate"
        );

        let first = &page.items[0];
        assert!(first.desc.contains("#aodaitet"));
        assert_eq!(first.caption(), first.desc);
        assert_eq!(first.create_time, Some(1_792_155_392));
        assert!(!first.author.unique_id.is_empty());
        assert!(first.author.id.chars().all(|c| c.is_ascii_digit()));
        assert!(!first.author.verified);
        assert!(!first.author.private_account);

        assert_eq!(first.video.width, 576);
        assert_eq!(first.video.height, 1024);
        assert_eq!(first.video.duration, 6);
        assert_eq!(first.video.ratio.as_deref(), Some("540p"));
        assert!(
            first
                .video
                .cover
                .as_deref()
                .unwrap_or_default()
                .starts_with("https://")
        );
        assert_eq!(first.stats.digg_count, 332_800);
        assert_eq!(first.stats.play_count, first.stats_v2.play_count);
        assert_eq!(first.stats_v2.digg_count, 332_800);
        assert_eq!(first.text_extra.len(), 4);
        assert!(first.text_extra.iter().any(|t| t.hashtag_name.is_some()));

        assert_eq!(first.video.bitrate_info.len(), 4);
        let variant = &first.video.bitrate_info[0];
        assert_eq!(variant.bitrate, 3_149_764);
        assert_eq!(variant.fps, 30);
        assert_eq!(variant.gear_name, "normal_540_0");
        let addr = variant.play_addr.as_ref().expect("PlayAddr");
        assert_eq!(addr.width, 576);
        assert_eq!(addr.height, 1024);
        assert_eq!(addr.data_size, Some(2_388_703));
        assert_eq!(addr.url_list.len(), 3);
        assert!(variant.first_url().unwrap().starts_with("https://"));
    }

    #[test]
    fn feed_json_parses_the_recommend_response_shape() {
        let json = r#"{
            "statusCode": 0,
            "hasMore": true,
            "cursor": "12",
            "itemList": [
                {
                    "id": "7697248772358769938",
                    "desc": "api item",
                    "author": {"id": "7", "uniqueId": "api_user"},
                    "video": {"duration": 9, "playAddr": "https://v.example/x.mp4"}
                }
            ]
        }"#;
        let page = parse_feed_json(json).expect("feed json");
        assert_eq!(page.status_code, 0);
        assert_eq!(page.has_more, Some(true));
        assert_eq!(page.cursor, Some(12));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "7697248772358769938");
        assert_eq!(page.items[0].author.unique_id, "api_user");
        assert_eq!(page.items[0].video.duration, 9);
        assert_eq!(
            page.items[0].video.play_addr.as_deref(),
            Some("https://v.example/x.mp4")
        );
    }

    #[test]
    fn numeric_strings_and_numbers_are_both_accepted() {
        let raw = r#"{
            "id": 12345,
            "desc": "x",
            "createTime": "99",
            "author": {"id": 7, "uniqueId": "u", "verified": "true"},
            "stats": {"diggCount": "42"},
            "statsV2": {"diggCount": 43},
            "video": {"duration": "6", "bitrateInfo": [
                {"Bitrate": "1000", "PlayAddr": {"DataSize": 5, "UrlList": ["https://x/1"]}}
            ]}
        }"#;
        let item: Item = serde_json::from_str(raw).expect("item");
        assert_eq!(item.id, "12345");
        assert_eq!(item.create_time, Some(99));
        assert_eq!(item.author.id, "7");
        assert!(item.author.verified);
        assert_eq!(item.stats.digg_count, 42);
        assert_eq!(item.stats_v2.digg_count, 43);
        assert_eq!(item.video.duration, 6);
        assert_eq!(item.video.bitrate_info[0].bitrate, 1000);
        assert_eq!(item.video.bitrate_info[0].first_url(), Some("https://x/1"));
    }

    #[test]
    fn missing_fields_fall_back_to_defaults_instead_of_failing() {
        let item: Item = serde_json::from_str(r#"{"id":"1"}"#).expect("minimal item");
        assert_eq!(item.id, "1");
        assert_eq!(item.author.unique_id, "");
        assert_eq!(item.video.duration, 0);
        assert!(item.video.bitrate_info.is_empty());
    }

    #[test]
    fn comments_parse_with_counts_and_authors() {
        let page = parse_comments(&fixture("api/comment_list_1.json")).expect("comments");
        assert_eq!(page.status_code, 0);
        assert_eq!(page.comments.len(), 5);
        assert_eq!(page.total, 2_424);
        assert!(page.has_more);
        assert_eq!(page.cursor, 5);

        let first = &page.comments[0];
        assert_eq!(first.cid, "7697540261115052806");
        assert_eq!(first.aweme_id, "7697248772358769938");
        assert_eq!(first.create_time, 1_792_223_263);
        assert_eq!(first.digg_count, 36_927);
        assert_eq!(first.reply_comment_total, 39);
        assert!(!first.text.is_empty());
        assert!(!first.user.unique_id.is_empty());
        assert!(!first.user.nickname.is_empty());
        assert!(
            first
                .user
                .avatar_thumb
                .as_deref()
                .unwrap_or_default()
                .starts_with("https://")
        );
    }

    #[test]
    fn profile_html_and_json_parse_the_public_header() {
        let header = parse_profile_html(&fixture("profile_tiktok.body.txt")).expect("profile html");
        assert_eq!(header.status_code, 0);
        assert_eq!(header.author.id, "107955");
        assert_eq!(header.author.unique_id, "tiktok");
        assert_eq!(header.author.nickname, "TikTok");
        assert!(header.author.verified);
        assert_eq!(
            header.author.signature,
            "Your next discovery is waiting on TikTok."
        );
        assert!(
            header
                .author
                .avatar_medium
                .as_deref()
                .unwrap_or_default()
                .starts_with("https://")
        );
        assert_eq!(header.follower_count, 97_886_491);
        assert_eq!(header.following_count, 2);
        assert_eq!(header.likes_count, 472_410_748);
        assert_eq!(header.video_count, 1_526);

        let json = parse_profile_json(&fixture("profile_user-detail.json")).expect("profile json");
        assert_eq!(json.author.unique_id, header.author.unique_id);
        assert_eq!(json.follower_count, header.follower_count);
        assert_eq!(json.likes_count, header.likes_count);
    }

    #[test]
    fn profile_tolerates_numbers_strings_and_falls_back_to_v1_stats() {
        let raw = r#"{
            "statusCode": "0",
            "userInfo": {
                "user": {"id": 7, "uniqueId": "u", "nickname": "U", "verified": "true"},
                "stats": {"followerCount": "12", "followingCount": 3, "heart": 99, "videoCount": "4"}
            }
        }"#;
        let header = parse_profile_json(raw).expect("profile");
        assert_eq!(header.author.id, "7");
        assert!(header.author.verified);
        assert_eq!(header.follower_count, 12);
        assert_eq!(header.following_count, 3);
        assert_eq!(header.likes_count, 99);
        assert_eq!(header.video_count, 4);
    }

    #[test]
    fn oembed_parses_string_dimensions_and_provider_fields() {
        let embed = parse_oembed(&fixture("oembed.body.txt")).expect("oembed");
        assert_eq!(embed.version, "1.0");
        assert_eq!(embed.kind, "video");
        assert_eq!(embed.width, Some(325));
        assert_eq!(embed.height, Some(578));
        assert_eq!(embed.provider_name, "TikTok");
        assert_eq!(embed.provider_url, "https://www.tiktok.com");
        assert_eq!(
            embed.embed_product_id.as_deref(),
            Some("6718335390845095173")
        );
        assert_eq!(embed.embed_type, "video");
        assert!(embed.html.contains("/player/v1/6718335390845095173"));
    }

    #[test]
    fn suggestions_parse_both_fixtures_with_group_ids() {
        for (name, expected) in [
            ("api/suggest_cat.json", "đan thy tự chọn ảnh thờ gây sốt"),
            ("api/suggest_travel.json", "Trend Lặng Nhìn Lá Rơi Remix"),
        ] {
            let page = parse_suggestions(&fixture(name)).expect("suggestions");
            assert_eq!(page.status_code, 0);
            assert_eq!(page.suggestions.len(), 10);
            assert_eq!(page.suggestions[0].word, expected);
            assert!(
                page.suggestions[0]
                    .group_id
                    .as_deref()
                    .unwrap_or_default()
                    .chars()
                    .all(|c| c.is_ascii_digit())
            );
            assert!(page.suggestions.iter().all(|s| !s.word.is_empty()));
        }
    }

    #[test]
    fn replies_page_parses_with_the_same_shape_as_comments() {
        let page = parse_comments(&fixture("api/comment_reply.json")).expect("replies");
        assert_eq!(page.status_code, 0);
        assert_eq!(page.comments.len(), 5);
        assert_eq!(page.total, 39);
        assert!(page.has_more);
        assert_eq!(page.cursor, 5);
        assert_eq!(page.comments[0].aweme_id, "7697248772358769938");
    }

    #[test]
    fn search_parses_mixed_entries_and_skips_malformed_ones() {
        let json = r#"{
            "status_code": 0,
            "has_more": true,
            "cursor": 12,
            "data": [
                {"type": 1, "item": {"id": "100", "desc": "first", "author": {"uniqueId": "alice", "nickname": "Alice"}}},
                {"type": 1, "item_list": [{"id": 101, "desc": "second"}]},
                {"type": 4, "user_list": [{"user_info": {"user": {"id": "u1", "uniqueId": "bob", "nickname": "Bob", "verified": 1, "avatarThumb": {"url_list": ["https://cdn/a.jpg"]}}}}]},
                {"type": 4, "user_info": {"uid": "u2", "unique_id": "carol", "nickname": "Carol"}},
                {"type": 4, "user": {"id": "u3", "uniqueId": "dave", "nickname": "Dave"}},
                {"id": "102", "desc": "direct item"},
                {"id": "u4", "uniqueId": "erin", "nickname": "Erin"},
                {"type": 99, "bogus": true},
                null,
                {"type": 1, "item": {"desc": "no id"}}
            ]
        }"#;
        let page = parse_search(json).expect("search");
        assert_eq!(page.status_code, 0);
        assert_eq!(page.has_more, Some(true));
        assert_eq!(page.cursor, Some(12));
        let item_ids: Vec<&str> = page.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(item_ids, vec!["100", "101", "102"]);
        assert_eq!(page.items[1].desc, "second");
        let users: Vec<&str> = page
            .users
            .iter()
            .map(|user| user.unique_id.as_str())
            .collect();
        assert_eq!(users, vec!["bob", "carol", "dave", "erin"]);
        assert_eq!(page.users[0].id, "u1");
        assert_eq!(page.users[0].nickname, "Bob");
        assert!(page.users[0].verified);
        assert_eq!(page.users[0].avatar.as_deref(), Some("https://cdn/a.jpg"));
        assert_eq!(page.users[1].id, "u2");
    }

    #[test]
    fn search_tolerates_missing_or_empty_data() {
        let page = parse_search("{\"statusCode\":0,\"data\":[]}").expect("empty search");
        assert_eq!(page.status_code, 0);
        assert!(page.items.is_empty());
        assert!(page.users.is_empty());
        assert_eq!(page.has_more, None);
        assert_eq!(page.cursor, None);
        let missing = parse_search("{}").expect("missing data");
        assert_eq!(missing.status_code, 0);
        assert!(missing.items.is_empty());
        assert!(parse_search("not json").is_err());
    }
}
