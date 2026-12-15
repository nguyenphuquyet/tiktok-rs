# ADR-0009 — Platform Abstraction

**Status:** Accepted
**Date:** 2026-12-14
**Related:** `YTM_RS_ARCHITECTURE_AUDIT.md` §7, `PROPOSED_ARCHITECTURE.md` §3,
`INTERFACE_CONTRACTS.md` §5, `SECURITY_REVIEW.md` S4/S9/S13

---

## Context

Three platforms, three sets of OS behaviour: opening a URL, storing a secret, keeping the display
awake, enforcing one instance, choosing data directories, reporting DPI/theme, revealing a file.

ytm-rs handles this by **vendoring three crates in-tree** — `epaint`, `souvlaki`, and `winit` —
patched to its needs. That is a pragmatic choice for a solo project, and it produced a working app.
It also means:

* upstream fixes must be re-applied by hand, forever;
* the vendored crates' code is in the audit surface but not in the dependency graph;
* a licence/security review must read three forks;
* a platform fix is entangled with a UI/audio crate, so it cannot be tested in isolation.

The alternative failure mode is worse: `#[cfg(target_os = ...)]` scattered through `app` and `ui`,
so every platform detail is a branch in business logic and no test can run on another OS.

## Decision

**Own `platform` crate with a small synchronous `Platform` trait. No vendored forks of upstream
crates.**

Surface (from `INTERFACE_CONTRACTS.md` §5):

```rust
pub trait Platform: Send + Sync {
    fn open_external(&self, url: &Url) -> Result<(), PlatformError>;
    fn data_dir(&self) -> &Path;
    fn cache_dir(&self) -> &Path;
    fn set_keep_awake(&self, on: bool) -> Result<(), PlatformError>;
    fn single_instance(&self) -> Result<InstanceGuard, PlatformError>;
    fn reveal_in_folder(&self, path: &Path) -> Result<(), PlatformError>;
}
```

Implementation: one `platform` module per OS, selected by `#[cfg]` at the crate root only — the
rest of the workspace sees one type. Target-specific dependencies are gated in the crate's
`Cargo.toml`:

```toml
[target.'cfg(windows)'.dependencies]
windows = { version = "0.62", features = ["Win32_System_Threading", "Win32_UI_Shell"] }

[target.'cfg(target_os = "macos")'.dependencies]
objc2 = "0.3"
objc2-app-kit = "0.3"

[target.'cfg(target_os = "linux")'.dependencies]
zbus = { version = "5", optional = true }   # secret-service / portal, if needed
```

**Rules:**

1. **No fork of `winit`, `epaint`, `souvlaki`, or any UI/audio crate.** If upstream behaviour is
   wrong, wrap it, pin a version, or upstream a patch. A fork is a last resort requiring its own
   ADR.
2. **No OS type crosses the crate boundary.** `platform` returns `Path`, `Url`, and its own error
   enum — never `HWND`, `NSWindow`, or an `xfce` handle.
3. **Synchronous only.** Every method is fast and OS-bound; making them `async` would put `tokio`
   in the dependency graph for nothing.
4. **Keyring access is here, secret *policy* is in `api/auth`.** `platform` stores and retrieves
   opaque bytes; it never decides what a token is (`ADR-0004`).
5. **`open_external` is gesture-only and scheme-limited** to `https` and `mailto`
   (`SECURITY_REVIEW.md` S13).
6. **`single_instance` is RAII**: the guard releases the lock on drop, including on panic.

## Alternatives considered

| Option | Verdict |
|---|---|
| **Own `platform` crate (chosen)** | One place to audit; testable with a fake; no forks. |
| **Vendor/patched crates (ytm-rs)** | Rejected. Upstream drift and audit cost; acceptable for a reference project, not for a product with a security review. |
| **`#[cfg]` everywhere** | Rejected. Platform branches in business logic; untestable cross-platform. |
| **One third-party "desktop integration" crate** | Rejected as a single dependency: no crate covers keyring + opener + single-instance + keep-awake with the licence and maintenance profile we need, and composing four small crates is clearer than one large one. |
| **`tao`/`wry` for windowing** | Rejected. Pulls a webview runtime, which the brief forbids for playback and which we do not need elsewhere. |

Third-party crates used *inside* `platform` (not instead of it): `keyring`, `open`, `directories`,
`windows`, `objc2-*`, `zbus` (optional). Each is a leaf with a permissive licence; if one is
abandoned, it is replaced inside one crate.

## Consequences

**Positive**

* Every OS-specific line is in one crate with one test double.
* The UI and `app` are platform-agnostic and can be tested on CI without a display server.
* Upgrading `winit` is a version bump, not a patch rebase.
* A new platform (e.g. BSD) adds one module; it does not touch business logic.

**Negative / risks**

* **We own code upstream already ships** — single-instance and keep-awake are non-trivial on
  Windows (`CreateMutexW`, `SetThreadExecutionState`) and macOS (`NSProcessInfo` activity,
  `NSWorkspace`). Mitigation: thin wrappers over documented APIs, with platform tests behind
  `#[cfg]`.
* **Linux keyring fragmentation** (Secret Service vs. KWallet vs. none). Policy: if no backend is
  available, **refuse to persist** and require re-login — never a plaintext fallback
  (`SECURITY_REVIEW.md` S4).
* **Wayland vs. X11** differences for `reveal_in_folder` and activation; use the XDG desktop portal
  where possible and degrade to "open the folder" otherwise.
* **A `Platform` trait with six methods will grow.** That is fine; it must not grow into a
  god-object. Anything OS-specific that is not user-facing belongs in the crate's private modules.

## Invariants

1. `platform` has **no internal dependencies** and no domain knowledge (`CRATE_DEPENDENCY_GRAPH.md`).
2. `open_external` is called only from an explicit user gesture; no automatic pop-ups.
3. `data_dir` is stable across versions; `cache_dir` may be deleted at any time.
4. `set_keep_awake` is idempotent and released on drop, including on panic.
5. `single_instance` returns a guard; dropping it releases the lock. A second instance forwards
   argv and exits 0.
6. No secret is logged, formatted, or returned as `String`; keyring values are `SecretString`.
7. No `unsafe` outside `platform` and `media`; each block has a safety comment.
8. No vendored patch to an upstream crate without an ADR that names the patch and its exit plan.

## Evidence

* `[F]` ytm-rs vendors `epaint`, `souvlaki`, `winit` (three forks) — `YTM_RS_ARCHITECTURE_AUDIT.md`.
* `[F]` ytm-rs implements keep-awake in `src/awake.rs` (screensaver inhibitor); the same behaviour
  maps to `SetThreadExecutionState` on Windows and `NSProcessInfo` on macOS.
* `[F]` Security review requires keyring-only storage with no plaintext fallback (S4) and a scheme
  allow-list for external opens (S13).
* `[A]` (M) Six methods cover the v1 product; more (tray icon, notifications, file dialogs) will be
  added deliberately, not ad hoc.

## Revisit triggers

* A fork becomes unavoidable (e.g. a `winit` bug blocks the product) → write an ADR naming the
  patch, the upstream issue, and the removal plan.
* A platform requires a service we cannot wrap (e.g. macOS sandboxing for the App Store) → revisit
  distribution and this crate together.
* Notifications/tray become a requirement → add methods, keep them behind the trait so tests can
  fake them.
* Linux keyring remains unavailable on a target distro → ship a documented "no persistence" mode
  rather than a fallback store.
