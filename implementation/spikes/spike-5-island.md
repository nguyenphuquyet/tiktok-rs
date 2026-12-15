# Spike 5 — Island parse of `foryou.body.txt`

**Roadmap item:** parse `foryou.body.txt` → 2 items with correct fields.
**Crate:** `spikes/spike-island`
**Date:** 2026-12-14/15
**Host:** Windows, `x86_64-pc-windows-gnu`, rustc 1.100.1.

## Verdict

```
spike=island verdict=PASS
exit=0
```

## Command

```sh
cargo run --release -p spike-island
# optional explicit fixture:
cargo run --release -p spike-island -- path/to/page.html
```

## Results (release, 100 runs)

```
spike=island fixture=...\tests\fixtures\web\foryou.body.txt bytes=457452 items=2 runs=100
  best_us=5426 mean_us=6523.1 p95_us=7814.0
  id=7697248772358769938 author_id=6877164705438450690 576x1024 6s variants=4 digg=332800
  id=7693113599358864647 author_id=7293461211411547144 576x1024 10s variants=3 digg=1700000
```

- Extracts both items from the 457,452-byte SSR page.
- Best **5.4 ms**, mean **6.5 ms**, p95 **7.8 ms** per full parse — fast enough to repeat on a
  navigation but not free; Phase 2 should parse off the UI thread or cache the parsed page.
- Fields match the fixture: two ids, 576×1024 geometry, 6 s / 10 s durations, 4 / 3 variant
  entries, digg counts 332,800 and 1,700,000. `stats` and `statsV2` agree.

## Malformed-input matrix (200 runs each)

Every case must return a typed error, never panic and never fabricate an empty feed.

| Case | Bytes | Observed | Best |
|---|---:|---|---:|
| empty | 0 | `IslandMissing` | 0 µs |
| WAF stub | 1,462 | `IslandMissing` | 0 µs |
| truncated JSON | 78 | `Json` | 0 µs |
| wrong scope | 68 | `ScopeMissing(__DEFAULT_SCOPE__)` | 0 µs |
| empty scope | 81 | `ScopeMissing(webapp.foryou.video)` | 0 µs |
| marker in text | 64 | `IslandMissing` | 0 µs |
| no close tag | 72 | `IslandMissing` | 0 µs |
| 1 MiB junk | 1,048,576 | `IslandMissing` | 32 µs |

```
malformed_all_typed_errors=true
```

The 1 MiB junk case scans in 32 µs best / 34.2 µs mean and still returns a typed error, so a hostile
or truncated response cannot hang the parser or be mistaken for content.

## Notes

- The WAF stub is classified as `IslandMissing`, which is correct: it is not a feed. The transport
  layer (not the parser) is responsible for turning a 1,462-byte `SlardarWAF` body into
  `Fetch::Challenge`.
- The fixture's first author `uniqueId` is a real handle. It is used as data, never quoted in logs or
  reports; this report shows ids and counters only.

## Limitations

- Only the `/foryou` hydration island is exercised. Comment/profile/search islands are parsed by the
  same crate's unit tests against their fixtures but not by this spike.
- The timing is single-process wall time on an idle machine; it is not a p99 under load.

## Conclusion

Island parsing meets the Phase 0 bar: correct fields, ~6.5 ms mean, and clean typed failures on eight
malformed inputs. The HTML-first data plane (ADR-0012) is **confirmed**.
