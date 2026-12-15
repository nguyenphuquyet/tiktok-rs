# Rust Auth Implementation

**Status:** design only. No crate, module, type, or function in this document exists in the
workspace. It is the implementation plan that follows acceptance of `ADR-0015`/`ADR-0016` and the
legal gate.

**Audience:** the engineer who will implement the opt-in authenticated mode. The default anonymous
build does not compile any of it.

---

## 1. Crate layout

```
crates/
├── core/            AccountId, AuthState, Barrier, AuthError (no secrets, no I/O)
├── session/         SessionSnapshot, CookiePolicy, SessionStore, SessionRegistry, jars
├── auth/            AuthService, LoginSurface trait, state machine, LoginRequest/Outcome
├── auth-webview/    wry + tao implementation, child entry point  (feature: auth-webview)
├── platform/        keyring (chunked), paths, process/job control
├── web/             reqwest clients, WAF classifier, cookie injection *from* SessionHandle
├── app/             wires auth + session + web; no secrets cross this boundary
├── ui/              account switcher, consent sheet, status chips (no credential widgets)
└── tiktok-rs/       binary; `auth-login` hidden subcommand behind the feature
```

Dependency edges (new edges in **bold**):

```
tiktok-rs → app, ui, **auth-webview**
app       → **auth**, **session**, web, media, store, platform
**auth**  → core, **session**
**session** → core, **platform**
**auth-webview** → **auth**, **session**, platform
ui        → core, **session (types only)**
web       → core, **session (SessionHandle)**
platform  → (external only)
core      → (none)
```

Forbidden:

* `core → session/auth/web` (domain must stay I/O-free and secret-free);
* `session → auth` (the store must not depend on the login flow);
* `ui → auth-webview/platform` (UI never spawns a browser);
* `web → auth` (transport never starts a login);
* any crate except `auth-webview` → `wry`/`tao`.

`[A]` The last rule is what keeps the default binary free of a browser engine and keeps the CI
boundary grep honest.

---

## 2. Core types (no secrets)

```rust
// core/src/auth.rs
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct AccountId(Uuid);                  // generated locally, never TikTok's id
pub const ANONYMOUS: AccountId = AccountId::NIL;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuthState {
    Anonymous,
    AuthPending,
    AwaitingUser,
    Handoff,
    Probing,
    Authenticated,
    Limited,
    ChallengeRequired,
    Expired,
    SignedOut,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Barrier { B1, B2, B3, B4, B5, B6, B7 }   // ACCESS_CONTROL_AND_LIMITATIONS.md

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("webview runtime unavailable: {0}")]
    WebViewUnavailable(&'static str),
    #[error("login cancelled")]
    Cancelled,
    #[error("login timed out")]
    Timeout,
    #[error("no strong session cookie after landing")]
    NoSessionCookie,
    #[error("verification was not completed in the TikTok window")]
    ChallengeUnresolved,
    #[error("OS keyring unavailable")]
    KeyringUnavailable,
    #[error("session profile is in use")]
    ProfileInUse,
    #[error("session probe failed: {0}")]
    Probe(&'static str),
    #[error("account mismatch")]
    AccountMismatch,
    #[error("cross-account session bleed detected")]
    SessionBleed,
    #[error("login child failed: {0}")]
    Child(&'static str),
}
```

`[A]` `AuthError` carries **classes and static strings only**. No page text, no cookie name plus
value, no URL with a query string. An error that cannot be written without a secret is an error
that must be re-classified.

---

## 3. Session types and traits

```rust
// session/src/lib.rs
pub struct SessionCookie {
    pub name: String,
    pub value: SecretString,
    pub domain: String,
    pub path: String,
    pub expires_at: Option<OffsetDateTime>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
}

pub struct SessionSnapshot {
    pub schema: u16,
    pub policy: u16,
    pub account: AccountId,
    pub captured_at: OffsetDateTime,
    pub source: CaptureSource,
    pub cookies: Vec<SessionCookie>,
}

#[async_trait]
pub trait SessionStore: Send + Sync {
    /// `None` = absent. Never returns a partially validated snapshot.
    async fn load(&self, id: AccountId) -> Result<Option<SessionSnapshot>, StoreError>;
    /// Replace-only, atomic; commits by writing the meta entry last.
    async fn store(&self, snap: &SessionSnapshot) -> Result<(), StoreError>;
    /// Idempotent: deleting an absent session succeeds.
    async fn delete(&self, id: AccountId) -> Result<(), StoreError>;
    /// Removes orphan chunks left by a crash.
    async fn sweep(&self) -> Result<u32, StoreError>;
}

pub trait CookiePolicy: Send + Sync {
    fn permits(&self, raw: &RawCookie) -> Verdict;   // Allow | Defer | Deny(reason)
    fn version(&self) -> u16;
}
```

Invariants:

1. `load` validates schema, policy version, sha256, domain, expiry, and the allow-list. A snapshot
   that fails any check is `Err(Corrupt)`, not a partial session.
2. `store` never merges. There is no `update_cookie`.
3. `delete` removes `meta` first (visibility) and then chunks.
4. `CookiePolicy` is pure and unit-testable; it never reads the network or the clock.

---

## 4. Login orchestration

```rust
// auth/src/service.rs
pub struct LoginRequest {
    pub account: AccountId,
    pub profile_dir: PathBuf,
    pub session_only: bool,
    pub policy_version: u16,
}

pub enum LoginOutcome {
    Captured { account: AccountId, cookies: usize },
    Cancelled,
    TimedOut,
    ChallengeUnresolved,
    Failed(AuthError),
}

#[async_trait]
pub trait LoginSurface: Send + Sync {
    async fn run(&self, req: LoginRequest) -> LoginOutcome;
}

pub struct AuthService<S: SessionStore, L: LoginSurface, P: SessionProbe> {
    store: S,
    surface: L,
    probe: P,
}

impl<S, L, P> AuthService<S, L, P> {
    pub async fn sign_in(&self, req: LoginRequest) -> Result<AuthState, AuthError> {
        match self.surface.run(req.clone()).await {
            LoginOutcome::Captured { .. } => {
                let snap = self.store.load(req.account).await
                    .map_err(|_| AuthError::Probe("snapshot unreadable"))?
                    .ok_or(AuthError::NoSessionCookie)?;
                let handle = SessionHandle::from_snapshot(snap)?;
                match self.probe.probe(&handle).await {
                    Probe::Authenticated => Ok(AuthState::Authenticated),
                    Probe::Limited      => Ok(AuthState::Limited),
                    Probe::Challenge    => Ok(AuthState::ChallengeRequired),
                    Probe::Expired      => Ok(AuthState::Expired),
                }
            }
            LoginOutcome::Cancelled => Err(AuthError::Cancelled),
            LoginOutcome::TimedOut  => Err(AuthError::Timeout),
            LoginOutcome::ChallengeUnresolved => Err(AuthError::ChallengeUnresolved),
            LoginOutcome::Failed(e) => Err(e),
        }
    }
}
```

`[A]` The service never touches the cookie store directly in the success path; it asks the store for
what the child committed. That is what allows the keyring-direct handoff and keeps cookie values out
of the IPC channel.

---

## 5. Child process contract

### 5.1 Invocation

```
tiktok-rs auth-login \
  --account <uuid> \
  --profile <app-data>/profiles/<uuid> \
  --policy 1 \
  [--session-only]
```

* Hidden subcommand; present only with `--features auth-webview`.
* The parent generates the account id and profile path; the child never chooses them.
* The parent creates the profile directory with user-only permissions before spawn.

### 5.2 Exit codes

| Code | Meaning | Keyring side effect |
|---|---|---|
| 0 | captured | snapshot committed |
| 10 | cancelled | none |
| 11 | timed out | none |
| 12 | challenge unresolved | none |
| 13 | WebView unavailable | none |
| 14 | keyring unavailable | none (unless `--session-only`) |
| 15 | failed (typed class on stdout) | none |

### 5.3 Status frame

One length-prefixed JSON frame on **stdout** (4-byte little-endian length, max 64 KiB):

```json
{ "v": 1, "status": "captured", "account": "b1f0…", "cookies": 9, "at": 1797248348 }
```

In `--session-only` mode the frame also carries `"snapshot": "<base64>"`; the parent decodes it
once, zeroizes the frame buffer, and never logs it. Default mode never puts a cookie value on a
pipe. `[A]`

### 5.4 Child sequence

```rust
fn main_login(args: LoginArgs) -> ExitCode {
    let profile = ProfileGuard::create(&args.profile)?;         // deletes on drop
    let event_loop = tao::event_loop::EventLoopBuilder::new().build();
    let window = tao::window::WindowBuilder::new()
        .with_title("Sign in to TikTok")
        .with_inner_size(LogicalSize::new(520.0, 760.0))
        .build(&event_loop)?;

    let webview = wry::WebViewBuilder::new()
        .with_url(ENTRY_URL)                                   // one TikTok URL
        .with_navigation_handler(|url| nav_allowed(&url))       // allow-list
        .with_new_window_req_handler(|_url| false)              // deny popups by default
        .with_download_started_handler(|_| false)               // deny downloads
        .with_web_context(&mut WebContext::new(Some(profile.path())))
        .with_on_page_load_handler(|event, url| {
            if event == PageLoadEvent::Finished && is_landing(&url) {
                LANDING.store(true, Ordering::SeqCst);
            }
        })
        .build(&window)?;

    // Poll the cookie store; do not inject scripts.
    let outcome = run_event_loop_until(event_loop, &webview, Duration::from_secs(600));
    let raw = webview.cookies()?;                               // platform-backed
    let filtered = POLICY.filter(raw);                           // Allow/Defer/Deny
    if !has_strong_identity(&filtered) { return ExitCode::NO_SESSION; }

    if !args.session_only {
        STORE.store(&filtered)?;                                 // meta written last
        emit_status(Status::Captured { .. });
    } else {
        emit_status_with_snapshot(Status::Captured { .. }, &filtered);
    }
    ExitCode::OK                                                // ProfileGuard deletes dir
}
```

`[A]` Notes that matter:

* `with_navigation_handler` returning `false` cancels the navigation; the child may additionally
  open a user-gesture external link in the system browser, never automatically.
* `with_new_window_req_handler` returning `false` is the default popup policy. If a provider
  *requires* a same-site popup, the handler can allow only that origin, and the decision is
  documented per provider.
* Cookie polling is a timer, not a DOM read. The child never calls `evaluate_script`.
* The 600-second cap is the total-login timeout; the parent also enforces it.

### 5.5 Landing predicate

```
is_landing(url):
  host == "www.tiktok.com"
  && !path.starts_with("/login")
  && !path.starts_with("/passport")
  && !path.contains("challenge")
  && landing_event_seen
```

`[A]` This is a **necessary, not sufficient** condition. Success still requires a strong cookie and
a successful native probe.

---

## 6. Platform implementation notes

### 6.1 Windows

* WebView2 runtime: query the Evergreen runtime version before spawn; if absent,
  `AuthError::WebViewUnavailable("webview2 runtime")` with a link to Microsoft's installer.
* User data folder: `profiles/<uuid>/` passed to `WebContext`; WebView2 writes its own tree there.
* Kill the process tree with a **Job Object** (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so
  `msedgewebview2.exe` children cannot outlive a crashed parent.
* Do not hide the child's window with `CREATE_NO_WINDOW`; it needs a GUI.

### 6.2 macOS

* `WKWebsiteDataStore` with a per-profile identifier on macOS 14+ (E34 reference note).
* On macOS < 14, either refuse multi-account or run logins serially with an explicit warning; the
  default data store is shared process-wide. `[F]` reference implementation notes this limitation.
* Keychain access may prompt; treat a denial as `KeyringUnavailable`.
* The child must set an activation policy so the window can take focus.

### 6.3 Linux

* Require `libwebkit2gtk-4.1`; detect at startup and report a package hint.
* `WebKitWebsiteDataManager` with a base data directory (E33); ephemeral is the fallback.
* Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` when the GPU path is broken (NVIDIA); the reference
  implementation does this (E23).
* Secret Service may be absent on headless systems; fail closed or offer session-only.

`[A]` All three platforms run the child as a separate process; the main process never initialises
GTK, winit, or a WebView.

---

## 7. Keyring implementation

```rust
pub struct KeyringSessionStore { service: &'static str }   // "tiktok-rs"

const CHUNK: usize = 1_800;                                 // base64 bytes per entry
const MAX_CHUNKS: usize = 12;

impl KeyringSessionStore {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
        let entry = keyring::Entry::new(self.service, key)?;
        entry.set_secret(bytes)?;                           // OS-encrypted
        Ok(())
    }

    fn commit(&self, snap: &SessionSnapshot) -> Result<(), StoreError> {
        let blob = serde_json::to_vec(&Wire::from(snap))?;
        let rev  = Revision::new();                         // random, monotonic per account
        let sum  = Sha256::digest(&blob);
        for (i, chunk) in blob.chunks(CHUNK).enumerate() {
            self.put(&format!("session/{}/c/{}/{}", snap.account, rev, i), chunk)?;
        }
        let meta = Meta { rev, chunks: blob.chunks(CHUNK).count(), sha256: sum, bytes: blob.len() };
        self.put(&format!("session/{}/meta", snap.account), &serde_json::to_vec(&meta)?)?;
        Ok(())                                              // commit point
    }
}
```

Rules:

* `commit` writes chunks first, `meta` last; readers ignore unreferenced chunks.
* `load` refuses a meta whose `chunks > MAX_CHUNKS` or whose sha256 does not match.
* `delete` removes `meta` first.
* `sweep` lists `session/<id>/c/*` and deletes revisions not referenced by `meta`.
* No filesystem fallback, ever.
* Tests use an in-memory `SessionStore`; keyring tests are `#[ignore]` in CI (no keyring).

`[U]` The 1,800-byte chunk size is a conservative choice, not a documented backend limit. It is
configurable behind a constant and validated by a platform test on each OS.

---

## 8. Web integration

`web` must consume a session without knowing how it was obtained.

```rust
// web/src/client.rs
pub struct AccountClient {
    account: AccountId,
    epoch: u64,
    http: reqwest::Client,          // own pool
    jar: Arc<reqwest::cookie::Jar>, // own jar, populated from the snapshot
}

impl AccountClient {
    pub fn from_snapshot(snap: &SessionSnapshot) -> Result<Self, SessionError> {
        let jar = Jar::default();
        for c in &snap.cookies {
            jar.add_cookie_str(&c.to_set_cookie(), &c.url());
        }
        let http = reqwest::Client::builder()
            .cookie_provider(jar.clone())
            .redirect(Policy::limited(5))
            .build()?;
        Ok(Self { account: snap.account, epoch: 0, http, jar })
    }
}
```

Rules:

1. No global client, no global jar, no manually assembled `Cookie` header.
2. Requests are tagged with `(account, epoch)`; the UI drops mismatched responses.
3. The WAF classifier runs on every response before parsing.
4. Media/CDN requests use the same client (cookies are harmless there) or a cookie-less client;
   either is acceptable, but it must be a deliberate choice, not a default.
5. `web` never calls `auth` and never starts a login.

---

## 9. UI integration

| Element | Rule |
|---|---|
| "Sign in" button | visible only when `feature = "auth-webview"` and consent accepted |
| Consent sheet | plain-language: isolated window, app never sees password, session stored in keychain, features may stay limited |
| Account switcher | label, avatar (hash), state chip, switch, re-auth, remove |
| Status chips | `Signed in`, `Limited verification`, `Verification needed`, `Session expired` |
| Challenge state | "Open the secure window to finish verification" — never an inline challenge |
| Credential widgets | **none**: no password, phone, code, cookie-paste, or QR input |

`[A]` A CI test asserts that the UI's auth module contains no text-input widget and no identifiers
matching `password|passcode|otp|verification_code|cookie_paste`.

---

## 10. Feature flags and build shapes

| Build | Features | Contains |
|---|---|---|
| `default` (shipping) | none | anonymous only; no `wry`, no `tao`, no keyring session code |
| `auth-webview` | `auth-webview` | login child + account UI; desktop only |
| `auth-webview,devtools` | + devtools | local debugging of the login window only |
| CI/headless | none | cannot accidentally spawn a browser |

`[A]` The default binary must not link a browser engine. That is both a security property and the
literal reading of "no WebView as the primary UI".

---

## 11. CI invariants (scoped exceptions)

Replace the blanket grep with path-scoped rules:

| Rule | Scope |
|---|---|
| `wry|tao|webview|webkit|webview2|chromium` denied | all crates **except** `crates/auth-webview/**` |
| `SessionCookie|expose_secret|SecretString` denied | all crates **except** `session/**`, `auth-webview/**` |
| `password|passcode|otp|verification_code` denied | `ui/**` (strings in consent copy are allow-listed) |
| `msToken|X-Bogus|X-Gnarly|_abck|bm_sz|bm_sv|ak_bmsc|s_v_web_id` denied | all code; allowed only in docs/tests that assert the deny-list |
| `cargo tree -p tiktok-rs --no-default-features` must not list `wry`/`tao` | workspace |
| a unit test asserts every deny-listed name is rejected by `CookiePolicy` | `session` |
| a unit test asserts the default capability map still marks gated rows `AccessControlled` | `core` |

`[A]` The exception is narrow, named, and itself tested. "Allow webview" as a global exemption
would undo the boundary.

---

## 12. Test strategy

| Layer | Technique |
|---|---|
| Cookie policy | table tests: every allow-listed name passes, every deny-listed name fails, malformed domain/path/expiry fails |
| Snapshot | round-trip through a fake store; schema/policy/sha mismatch rejects |
| Keyring | in-memory fake in CI; `#[ignore]` real-keyring test per OS |
| Child protocol | spawn a stub binary that emits each status; parent maps to the right state |
| Login surface | local HTTPS/HTTP test page that sets synthetic cookies (httptest/wiremock); asserts capture and policy |
| Handoff | test page sets an HttpOnly cookie; assert the child can read it and the parent never sees a value |
| State machine | exhaustively enumerate transitions; no state reachable by two paths with different meaning |
| Zero-bleed | two jars, marker cookies, switch, assert headers and UI epochs |
| Cleanup | marker-cookie disk scan after cancel/sign-out |
| Probe | fixture HTML: authenticated-like, anonymous, WAF stub, redirect-to-login |
| Platform | manual matrix: Windows 10/11, macOS 13/14/15, Ubuntu 22.04/24.04 |

`[A]` The local test page is the only way to prove the mechanism without a TikTok account, and it is
part of the planned p05 prototype.

---

## 13. Implementation stages

| Stage | Work | Exit criterion |
|---|---|---|
| A0 | `session` crate: types, policy, fake store, tests | policy tests green; no network |
| A1 | `auth` crate: state machine, `LoginSurface` trait, fake surface | all transitions tested |
| A2 | `auth-webview`: child, window, local test page, cookie read | p05 passes on Windows |
| A3 | keyring store: chunking, atomic commit, sweep | round-trip + marker cleanup |
| A4 | `AccountRegistry` + per-account clients | zero-bleed tests green |
| A5 | probe + capability integration | states render correctly from fixtures |
| A6 | TikTok end-to-end (authorized account, private) | test plan §5 rows pass |
| A7 | security review + legal sign-off | `AUTHENTICATION_SECURITY_REVIEW.md` gates closed |

`[A]` A6 is the only stage that needs a real account, and it is the only stage that can invalidate
the design. Everything before it is testable offline.

---

## 14. What this implementation deliberately does not do

* No password/phone/code/QR widget.
* No DOM injection, script evaluation, or click automation.
* No CAPTCHA detection, solving, or relay.
* No WAF clearance or attestation cookie capture.
* No request signing.
* No cookie import/export UI.
* No silent token refresh.
* No remote logout by cookie injection.
* No browser kept alive after handoff.

Each omission is a design decision with a documented cost; none is an oversight.
