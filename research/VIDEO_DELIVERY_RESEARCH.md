# Video Delivery Research

Investigated: 2026-12-14. Sources: item JSON in the `/foryou` hydration island (E02/E20), byte-range
probes against the CDN (E19), bundle/player configuration (E09/E11).

This document describes **what the bytes are**, not how to circumvent anything. The URLs studied
were handed to an anonymous visitor inside a normal page response.

---

## 1. Delivery model

**[F]** TikTok Web delivers video as **progressive MP4 over HTTPS**, fetched with HTTP `Range`.
There is no HLS manifest, no DASH MPD, and no segment protocol in the observed path.

Evidence:

* Every variant in `video.bitrateInfo[]` has `"Format": "mp4"` (E20).
* A `Range: bytes=0-2047` request returned
  `206 Partial Content`, `Content-Type: video/mp4`,
  `Content-Range: bytes 0-2047/2388703`, `Accept-Ranges: bytes` (E19).
* The first bytes are `ftyp isom … isomiso2avc1mp41 … moov … lmvhd`, i.e. `moov` is near the
  front of the file ("fast start"), so a client can begin decoding after a small prefix fetch
  instead of downloading the whole file.
* No `.m3u8`, `.mpd`, `SegmentTemplate`, or `dash`/`hls` string occurs in any captured body or in
  the 9 scanned bundles.

**[A]** The player is `xgplayer` (ByteDance's own), configured through `player.init` and
`bitrateConfig`; it selects a variant and plays it as a normal `<video>` source. Its ABR
(`mode: "buffer-info"`, sliding window, `weighted_median`, 200 kbps–2 Mbps) is a client policy
over pre-supplied variants, not a manifest negotiation.

---

## 2. The per-item media descriptor

From `item.video` (E20). Field names are verbatim.

| Field | Sample value | Use |
|---|---|---|
| `id` | `7697248772358769938` | item id |
| `videoID` | `v1c044g50000db91rb7og65jm2nqvdpg` | media object id |
| `width`, `height` | `576`, `1024` | intrinsic size (9:16) |
| `duration` | `6` (s) | |
| `ratio`, `definition` | `540p`, `540p` | selected rendition |
| `format` | `mp4` | container |
| `codecType` | `h264` | selected codec |
| `bitrate` | `3149764` | selected bitrate (bps) |
| `size` | `"2388703"` (string) | bytes |
| `VQScore` | `"69.74"` | quality score |
| `playAddr` | `https://v16-webapp.tiktok.com/…` | primary progressive URL |
| `downloadAddr` | `https://v16-webapp.tiktok.com/…` or `""` | alternate (often empty) |
| `cover`, `originCover`, `dynamicCover`, `reflowCover`, `shareCover[]` | CDN JPEGs / animated | poster art |
| `zoomCover{240,480,720,960}` | CDN JPEGs with `x-expires`/`x-signature` | progressive zoom stills |
| `bitrateInfo[]` | 3–4 renditions | quality ladder |
| `PlayAddrStruct` | same shape as one `bitrateInfo` entry | mirror of the selected variant |
| `claInfo` | `{hasOriginalAudio, enableAutoCaption, captionInfos[], noCaptionReason}` | captions |
| `subtitleInfos[]` | `{Url, Format: webvtt, Version, Source, LanguageCodeName, UrlExpire}` | subtitles |
| `volumeInfo` | `{Loudness: -36.7, Peak: 0.04624}` | normalisation hints |
| `subtitleInfos` may be empty | — | handle both |

### 2.1 `bitrateInfo[]` — the quality ladder

Observed for one item (codec, resolution, bitrate, bytes):

| `GearName` | `QualityType` | Codec | Size | Bitrate | Bytes |
|---|---|---|---|---|---|
| `normal_540_0` | 20 | **h264** | 576×1024 | 3,149,764 | 2,388,703 |
| `adapt_lowest_1080_1` | 2 | h265 (`hvc1`) | 1080×1920 | 1,927,838 | 1,455,518 |
| `adapt_lower_720_1` | 14 | h265 | 720×1280 | 950,730 | 721,010 |
| `adapt_540_1` | 28 | h265 | 576×1024 | 672,420 | 509,947 |

A second item had three variants (h264 540p + h265 720p/540p).

**[A]** Consequences:

1. **An H.264 variant always exists** in the sampled items → a client with only an H.264 decoder
   is viable.
2. HEVC variants are **smaller at higher resolution** (1.9 Mbps 1080p vs 3.1 Mbps 540p H.264),
   so HEVC support is a quality win, not a necessity.
3. `QualityType` is TikTok's own ordinal; it is not obviously monotonic in quality
   (`normal_540_0` has the highest bitrate). **[A]** Rank by (codec preference, height, bitrate),
   not by `QualityType`.

### 2.2 Each rendition's `PlayAddr`

```
{ DataSize, Width, Height, Uri, UrlKey, FileHash, FileCs, UrlList[3] }
```

* `UrlList[0]`, `UrlList[1]` — the same CDN URL twice (primary/duplicate).
* `UrlList[2]` — `https://www.tiktok.com/aweme/v1/play/?faid=1988&file_id=…&is_play_url=1&
  item_id=…&line=0&pt=…&signaturev3=…&video_id=…` — a redirector. **Returned 403 to a plain
  client** (E19).
* `UrlKey` encodes the rendition: `…_h264_540p_3149764`, `…_bytevc1_1080p_1927838`.
* `FileHash` = 32-hex MD5-looking value; `FileCs` = `c:0-6643-3cda` (chunk/checksum hint). **[U]**
  semantics; not needed for playback.

### 2.3 CDN URL anatomy (observed)

```
https://v16-webapp.tiktok.com/<32 hex>/<8 hex>/video/tos/alisg/tos-alisg-pve-0037c001/<id>/
  ?a=1988
  &bti=ODszNWYuMDE6      (base64 token)
  &bt=3075               (variant bitrate hint, kbps)
  &ft=<opaque>
  &mime_type=video_mp4
  &rc=<opaque base64>
  &vvpl=1
  &l=202612141849597B4467CD0479CF3A5BA1     (request id, time-embedded)
  &btag=e000b0000
```

**[F]** No cookie, referer, or signature computation was required: a bare `Range` GET returned
`206` (E19). **[A]** The path segments and `l`/`rc` tokens are the URL's own authorisation; they
are minted by TikTok per response.

**Expiry.** Cover URLs carry `x-expires=1797415200`; the anonymous identity issued in the same
window used epoch `1797248348`, i.e. **~2 days** later. **[A]** Media URLs should be treated as
short-lived (≤2 days) and re-derived from a fresh page, not cached long-term.

---

## 3. Thumbnails, posters, audio, captions

| Asset | URL shape | Verified |
|---|---|---|
| Cover / origin cover | `p19-common-sign.tiktokcdn.com/tos-alisg-p-0037/<id>~tplv-tiktokx-origin.image?…&x-expires=…&x-signature=…` | **206**, `image/jpeg`, `Accept-Ranges: bytes` (E19) |
| Dynamic cover (animated) | same host, `~tplv-…` | present in JSON |
| Zoom covers | `~tplv-photomode-zoomcover:{240,480,720,960}:{n}.jpeg` | present |
| Avatar | `p16/p19-common-sign…~tplv-tiktokx-cropcenter:100:100.jpeg` | present |
| Sound/music audio | `music.playUrl` → `v16m.tiktokcdn.com/…?a=1180` | present; not fetched |
| Captions | `claInfo.captionInfos[].url` / `subtitleInfos[].Url`, `Format: webvtt` | present; not fetched |
| Audio track of the video | muxed in the MP4 (`mp41`/`mp42` brand) | **[A]** from `ftyp` brand |

**[F]** `ftyp` brand `isom/iso2/avc1/mp41` indicates a standard MP4 with muxed AAC audio; no
separate audio track URL is needed for playback.

---

## 4. Playback state the client must model

| Concern | Observed basis | Native approach |
|---|---|---|
| Start-up latency | `moov` at front | fetch first ~256 KB, parse, begin |
| Seeking | `Range` supported | byte-offset seek from sample tables |
| Buffering | no manifest | maintain a byte window ahead of the clock |
| Quality switching | all variants up front | switch by re-opening a variant URL at the clock offset |
| URL expiry | `x-expires` ≈ 2 days | refresh from page/API before expiry |
| Looping | feed behaviour | restart without re-download if the file is cached |
| Preload next | feed scroll | prefetch next item's first ~256 KB + poster |
| Error recovery | 403 on redirector | fall back to `UrlList[0]`; if all variants fail, show poster |

---

## 5. What is *not* used (and why it matters)

| Not observed | Implication |
|---|---|
| HLS / DASH | no manifest parser, no segment scheduler needed |
| Separate audio stream | no A/V demux pairing, no audio-only mode from manifest |
| DRM on sampled content | plain text bytes; no licence exchange |
| `play_auth` / signed CDN headers | URL-only authorisation |
| Byte-range restriction | full range support (`Accept-Ranges: bytes`) |

**[A]** This is the single biggest reason the media problem is *easier* than V1 assumed: it is a
download-and-decode problem, not a streaming-protocol problem.

---

## 6. Confidence table

| Claim | Conf |
|---|---|
| Progressive MP4 over HTTPS with Range | **F** |
| `moov` near the front (fast start) | **F** (bytes inspected) |
| h264 + h265 variants, 3–4 per item | **F** |
| URL-only authorisation for CDN | **F** (anonymous 206) |
| `aweme/v1/play` requires browser context | **F** (403) |
| ~2-day URL TTL | **A** (from `x-expires`) |
| No HLS/DASH anywhere | **A** (absence across 9 bundles + all captures) |
| No DRM on public feed content | **A** (sampled items only) |
| Captions are WebVTT and fetchable | **U** (URLs present, not fetched) |

## 7. Open questions

1. **[U]** Are there items with **only** HEVC variants?
2. **[U]** What exactly does `FileCs` (`c:0-6643-3cda`) describe?
3. **[U]** Does any CDN path require a `Referer` at scale or after N requests?
4. **[U]** Are `downloadAddr` and `playAddr` byte-identical when both are present?
5. **[U]** Do longer videos (minutes) use fragmented MP4 (`moof`/`sidx`) instead of a single
   `moov`? ytm-rs already parses both.
