# Phase 0 spikes

Throwaway measurements, per `research/IMPLEMENTATION_ROADMAP.md` §2. They are
workspace members but **not** default members, so `cargo test` and
`cargo clippy` at the root never compile them. Build one explicitly:

```sh
cargo run -p spike-island
cargo run -p spike-decode -- --selftest
cargo run -p spike-frost
cargo run -p spike-pager
cargo run -p spike-egui -- --headless
```

Each spike prints one `spike=... verdict=PASS|FAIL|PARTIAL|BLOCKED` line and
exits non-zero on a failed assertion. Numbers are from the machine named in the
output; they are not portable and they are not a product claim.

The host used for Phase 0 has an NVIDIA GeForce GT 420 (Fermi), no MSVC linker,
and a MinGW-w64 GNU toolchain. Frame-presentation numbers are therefore **not
representative**; CPU-side numbers are still useful.
