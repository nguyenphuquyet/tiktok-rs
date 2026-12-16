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
| Derived media | `media/testh264_3s.mp4` (3.0667 s, 92 video frames, AAC stereo 44.1 kHz), `media/testh264_seek.mp4` (14.8 s, 444 video frames, 0.5 s GOP for the seek bench), `media/testh264_gop.h264` (250 video frames, Annex-B) | Phase 3 demux/decode integration tests, spike 1, media bench |

### Derived media fixtures

The three files under `media/` are **derived** from the user-supplied, locally authorised
`testh264.mp4` (1080×1920, 14.8 s, H.264 High@L4.0 + AAC-LC, 4,304,192 bytes) that lives outside
this repository. They are not captures from `research/fixtures/`; no original exists under
`research/` and the second integrity test deliberately does not require one for `media/` entries.
All are small enough to keep in git (~7.9 MB total) and contain no cookies, URLs or account data:

* `media/testh264_gop.h264` — the full first video GOP (decode-order samples 0–250, 250 video
  frames + SPS/PPS, 2,081,878 bytes) converted to Annex-B with length-prefixed NALs rewritten to
  4-byte start codes. Used by Spike 1 (`spike-decode --probe`) and the decoder tests.
* `media/testh264_3s.mp4` — a 3.0667 s progressive MP4 (749,986 bytes) with 92 H.264 video samples
  and 131 AAC audio samples, rebuilt with the original sample tables and offsets. Used by the media
  parser/player integration tests and as the local playback/fixture fallback.
* `media/testh264_seek.mp4` — the full clip re-encoded with an IDR every 15 samples (0.5 s,
  5,092,916 bytes, 30 keyframes, 444 video frames); the AAC track is copied unchanged. The source
  clip has only one mid-stream keyframe (at 8.33 s), so any earlier seek must decode from sample 0
  and cannot exercise a short keyframe-to-target seek. This fixture is the default `--media-bench`
  clip; the authorised source remains the deliberate long-GOP stress case
  (`--media-bench --media <source>`). The video was re-encoded locally with the Windows
  MediaFoundation H.264 encoder; no live capture or remote fetch is involved.

The provenance extractor and the original clip are kept outside the test tree; only these derived
fixtures are hashed in `SHA256SUMS` and checked byte-for-byte.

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
