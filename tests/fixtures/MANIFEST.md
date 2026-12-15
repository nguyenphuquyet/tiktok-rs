# Test fixtures

These files are **immutable research evidence**, copied byte-for-byte from
`../../research/fixtures/` on 2026-12-14. They are read-only inputs; no test may
edit, normalise, re-encode or regenerate them.

`SHA256SUMS` lists every copy as `<sha256>  <path relative to this directory>`.
The `fixture_integrity` test verifies each copy, and — when the research tree is
present — verifies that the copy still matches the original. A fixture change
therefore requires a deliberate change to `SHA256SUMS` and a review.

## What is here

| Group | Files | Used by |
|---|---|---|
| For You SSR | `web/foryou.body.txt`, `web/foryou_island.json`, `web/foryou_items.json`, `web/foryou_repeat_ids.json`, `web/foryou_structure.txt` | parser island spike, web/client tests, app service tests |
| WAF challenge | `web/root_browser.body.txt`, `web/root_default.body.txt`, `web/profile_query.body.txt`, `web/profile_nonexist.body.txt`, `web/video_detail*.body.txt` | WAF classifier and mock server |
| Other SSR pages | `web/{explore,discover,search_cat,tag_cat,music_page,player_v1,profile_tiktok,robots,oembed}.body.txt` | future Phase 2 route coverage |
| Route JSON | `web/api/comment_list_1.json`, `comment_list_2.json`, `comment_list_p2.json`, `comment_reply.json`, `suggest_cat.json`, `suggest_travel.json`, `web/profile_user-detail.json` | parser/comment tests, mock server |

## What is deliberately excluded

The minified JavaScript bundles under `research/fixtures/web/bundles/`,
`bundle_webapp-desktop.js` and `webmssdk.js` are **not** copied. They are
third-party executable code, they are not needed by any Phase 0 test, and
shipping them inside the client's test tree would blur the evidence/product
boundary. They remain in the research tree where they were captured and are
excluded from the public repository by the root `.gitignore`.

Two raw captures — `web/foryou_headers.json` and `web/observations.json` — carry
anonymous session material (`Set-Cookie` values for `ttwid`, `msToken`,
`tt_csrf_token`). No test reads them; they are provenance only, they are kept
out of the public tree by the root `.gitignore` in both `research/fixtures/` and
this directory, and the integrity manifest no longer lists them. Recapture them
locally from a fresh anonymous session if the header/CSP record is needed; the
hash of a recapture will differ, so do not re-add the entry as load-bearing.

## Privacy and expiry

* The comment and profile fixtures contain real public text and names. Tests
  assert field shapes and ids, not quoted content. Do not copy a nickname or
  comment into a document, issue or commit message.
* Media URLs in the fixtures expire (roughly two days). Tests never fetch them.
* No fixture contains a credential, a signed-in cookie, or a private account.
  Anonymous session captures (header dumps with `ttwid`/`msToken`) are
  deliberately excluded from the public tree; see above.

## Adding a fixture

1. Capture it into `research/fixtures/` first, with the observation date and
   method recorded in `research/`.
2. Copy it here without modification.
3. Add the new hash to `SHA256SUMS`.
4. Extend this table and the integrity test's required-file list if the fixture
   is load-bearing.
