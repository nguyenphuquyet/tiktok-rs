# ADR-0008 — Workspace Structure

**Status:** Accepted
**Date:** 2026-12-14
**Related:** `YTM_RS_ARCHITECTURE_AUDIT.md`, `PROPOSED_ARCHITECTURE.md` §2,
`CRATE_DEPENDENCY_GRAPH.md`, `INTERFACE_CONTRACTS.md`

---

## Context

The reference project, ytm-rs, is a **single crate**: 133 `.rs` files, ~50 modules, 1,254
`#[test]` functions, one binary. It works, and the audit found several patterns worth copying
(typed commands, a clear backend boundary, disciplined tests). It also found the costs of that
shape:

* **No enforced layering.** `ui` code can import the network client; nothing stops it. The only
  boundary is reviewer attention.
* **A mega-enum.** `backend.rs` defines `Req` with **116 variants** and a matching `Resp`; adding a
  feature touches one enormous type and every match on it.
* **Vendored forks to stay on one dependency graph.** ytm-rs patches `epaint`, `souvlaki`, and
  `winit` in-tree. That is a maintenance liability: upstream changes must be re-applied by hand.
* **`unsafe` and FFI live next to UI code**, because there is nowhere else to put them.
* **Test times couple.** Anything that needs the media stack links it, even for a JSON parser test.

None of that is incompetence; it is what a single crate optimises for (simplicity of *finding*
code). The question is whether a product that must survive platform ports, a licensed-media
future, and a security review should optimise for the same thing.

Constraints on the answer:

* The team is small. Nine crates is already the practical ceiling.
* Build times matter on a 4-core laptop; a workspace with many tiny crates rebuilds more.
* CI must be able to test the API client **without** linking libmpv, and the UI **without** a
  network.
* The research prototypes must not contaminate the production graph.

## Decision

**A virtual workspace of nine layer crates, with compiler- and CI-enforced dependency direction.**

```
tiktok-rs/                  # virtual manifest, no root crate
├── crates/
│   ├── tiktok-rs/         # binary: wiring, CLI, single-instance, updater
│   ├── app/               # services/orchestration
│   ├── ui/                # Slint + view models (no I/O)
│   ├── core/              # domain types, traits, errors (no internal deps)
│   ├── api/               # official API client, auth, rate limits
│   ├── media/             # libmpv wrapper, render thread (the only FFI)
│   ├── store/             # SQLite repositories, migrations, asset cache
│   ├── platform/          # OS integration
│   └── telemetry/         # tracing, redaction, local metrics
├── migrations/            # numbered .sql, owned by store
├── third_party/           # libmpv build manifest + licences
└── tests/                 # cross-crate integration (live-api gated)
```

**Rules:**

1. **One crate per layer, not per type.** A `types` crate for every struct would multiply build
   overhead for no architectural gain.
2. **`core` has no internal dependencies.** Every other crate may depend on it; it depends on none.
3. **Forbidden edges fail CI**, not review:
   `core → api|media|store|ui`, `ui → api|store|media`, `api → store`, `media → api`,
   `platform → core`, anything → the binary.
4. **The binary is a leaf.** It wires and parses argv; logic lives below it.
5. **`media` is the only crate allowed `unsafe` FFI**; `platform` is the only other crate allowed
   platform-specific `unsafe`. Everything else is `#![forbid(unsafe_code)]`.
6. **`research/prototypes/` is a separate workspace.** It is not a member of the product workspace
   and must never be published with it. Research crates may be throwaway; product crates may not.
7. **Shared pins live in `[workspace.dependencies]`.** A dependency version is declared once.
8. **One release profile**: `lto = "thin"`, `codegen-units = 1`, `panic = "abort"` (required for
   FFI), `strip = "symbols"`.

## Alternatives considered

| Option | Verdict |
|---|---|
| **Single crate (ytm-rs shape)** | Rejected for the product. Fastest to start; loses enforced layering, isolates nothing, and one crate cannot be tested without its heaviest dependency. Its 116-variant enum is the symptom. |
| **Two crates (`app` + `ui`)** | Rejected. Solves UI isolation but leaves `api`/`store`/`media` entangled, which is where the security and test benefits are. |
| **Nine layer crates (chosen)** | Best trade of build time and enforceable structure for a small team. |
| **Per-feature crates (`feed`, `player`, `settings`)** | Rejected. Cross-cutting services (`Session`, `PlayerService`) would need a shared crate anyway; the graph becomes a web. |
| **Per-type crates (`models`, `errors`)** | Rejected. Build overhead, no boundary benefit; `core` already is that crate. |
| **Workspace with a root library crate** | Rejected. A root lib invites "just put it there" and quietly becomes the second mega-module. |

## Consequences

**Positive**

* `cargo test -p api` runs without a GPU, libmpv, or a keyring.
* `cargo tree -p ui` proves the UI cannot open a socket or a database.
* `unsafe` is auditable in one directory, with one safety comment per block.
* A licensed media source later is an addition to `api`/`app`, not a redesign
  (`PROPOSED_ARCHITECTURE.md` §10).
* The capability matrix becomes structural: `PolicyError::UnsupportedSurface` lives in `core`, and
  no crate can bypass it without an explicit import that review can see.

**Negative / risks**

* **More manifests to keep in sync**; mitigated by `workspace.dependencies` and a single
  `rust-toolchain.toml`.
* **Slightly slower incremental builds** than one crate, because more crates recompile
  independently. Measured cost is small at this size; `codegen-units = 1` dominates release builds.
* **Trait boundaries add ceremony.** Justified only where a fake is needed (network, GPU, keyring)
  or a direction must be enforced. Not every function gets a trait.
* **Risk of premature abstraction**: a crate with one type and no tests is a warning sign in review.
* **Two workspaces** (product + research) means two `Cargo.lock`s; intentional isolation.

## Invariants

1. `cargo tree -p core --edges normal` lists **no** internal crate.
2. `cargo tree -p ui` lists **no** `reqwest`, `rusqlite`, or libmpv binding.
3. `cargo tree -p platform` lists no internal crate.
4. The binary crate contains no business logic beyond construction and CLI parsing.
5. No crate other than `media`/`platform` contains `unsafe` (CI grep + `forbid`).
6. `research/prototypes` is absent from the product workspace's `members`.
7. `cargo deny` and `cargo audit` run on every PR; licence allow-list includes LGPL-2.1 **only**
   for the libmpv artefact, not for Rust crates.
8. A new crate requires an ADR amendment and a row in `CRATE_DEPENDENCY_GRAPH.md`.

## Migration note (if a single crate is ever preferred)

This decision is reversible at a cost: collapsing nine crates into one is mechanical (move modules,
delete manifests) but loses the CI checks. The reverse — splitting a mature single crate — is what
ytm-rs would face and has avoided. Choosing the split at the start is cheaper than doing it later,
which is the actual argument for this ADR.

## Evidence

* `[F]` ytm-rs: one crate, 133 `.rs`, 1,254 tests, GPL-3.0-only, edition 2024, commit `8dca0ba`
  (v0.4.2) — `YTM_RS_ARCHITECTURE_AUDIT.md`.
* `[F]` `backend.rs` `Req` has 116 variants; `Resp` mirrors it.
* `[F]` ytm-rs vendors `epaint`, `souvlaki`, and `winit` (three forks) to hold its dependency graph.
* `[F]` The prototype workspace (4 crates) builds and runs independently of the product workspace,
  demonstrating the isolation this ADR requires.
* `[A]` (M) Nine crates is within a small team's maintenance budget; more is not.

## Revisit triggers

* Build times become painful (e.g. > 3 min incremental) → merge `telemetry` into `app`, or
  `store` into `app`.
* The team grows beyond ~5 engineers → consider per-feature crates for parallel ownership.
* A second binary appears (CLI, daemon) → the binary crate splits, the layers do not change.
* TikTok grants a media/feed programme → add a crate only if a *new layer* appears (e.g. `ingest`),
  not for a new endpoint.
