//! Mock-server integration: the three Phase 0 response shapes are served by a
//! local `wiremock` instance, never by TikTok.
//!
//! This is the "mock server" deliverable. It lives in test code on purpose: the
//! production crate has no server and no listener.

use std::path::{Path, PathBuf};

use tiktok_app::{AppError, page_body};
use tiktok_app::{FeedService, FixtureFeed};
use tiktok_core::{Barrier, DefaultCapabilityMap};
use tiktok_web::WebClient;
use wiremock::matchers::{header_regex, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/web")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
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
        .and(header_regex("accept", "text/html"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_bytes(fixture("api/comment_list_1.json")),
        )
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path("/challenge"))
        .and(header_regex("accept", "text/html"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(fixture("root_browser.body.txt")),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn the_mock_server_serves_feed_comments_and_a_challenge() {
    let server = MockServer::start().await;
    mount(&server).await;
    let client = WebClient::for_tests().expect("client");

    // 1. Feed HTML → classified page → two parsed items.
    let feed_url = format!("{}/foryou", server.uri()).parse().expect("url");
    let feed_fetch = client.get(feed_url).await.expect("feed fetch");
    assert!(matches!(feed_fetch, tiktok_web::Fetch::Page { .. }));
    let feed_html = page_body(feed_fetch).expect("feed body");
    let page = tiktok_parser::parse_foryou_html(&feed_html).expect("feed parse");
    assert_eq!(page.items.len(), 2);

    // 2. Comment JSON → comment page.
    let comments_url = format!(
        "{}/api/comment/list/?aweme_id=7697248772358769938",
        server.uri()
    )
    .parse()
    .expect("url");
    let comments_fetch = client.get(comments_url).await.expect("comments fetch");
    let comments_json = page_body(comments_fetch).expect("comments body");
    let comments = tiktok_parser::parse_comments(&comments_json).expect("comments parse");
    assert_eq!(comments.comments.len(), 5);
    assert_eq!(comments.total, 2_424);

    // 3. The 1,462-byte stub is a challenge, and maps to a documented block.
    let challenge_url = format!("{}/challenge", server.uri()).parse().expect("url");
    let challenge_fetch = client.get(challenge_url).await.expect("challenge fetch");
    match page_body(challenge_fetch) {
        Err(AppError::Blocked { barrier, .. }) => assert_eq!(barrier, Barrier::WafChallenge),
        other => panic!("expected a documented block, got {other:?}"),
    }
}

#[tokio::test]
async fn the_service_reads_the_same_fixture_without_a_socket() {
    let path: PathBuf =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/web/foryou.body.txt");
    let service = FeedService::new(
        Box::new(FixtureFeed::new(path)),
        Box::new(DefaultCapabilityMap),
    );
    let page = service.load().expect("feed");
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].video.bitrate_info.len(), 4);
}
