//! OS glue: app-data paths and directory creation.
//!
//! Phase 0 only needs deterministic paths. Keyring, single-instance and DPI are
//! Phase 1+ (`ADR-0014`). The path rules are explicit so a later change is a
//! review, not an accident.

#![forbid(unsafe_code)]

use std::fs::{OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A stale lock is ignored after this long. Kept for [`InstanceLock::acquire`]
/// API compatibility and legacy lock files; the OS lock is authoritative and
/// is released automatically when the owning process crashes.
const STALE_AFTER: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("cannot determine a home directory")]
    NoHome,
    #[error("cannot create {path}: {source}")]
    CreateDir {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("i/o failed for {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("another instance is already running (pid {pid:?})")]
    AlreadyRunning { pid: Option<u32> },
    #[error("refusing to open a non-TikTok or non-https URL")]
    UnsafeUrl,
}

/// The directories this application owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// Database, caches that must survive, logs. User-private.
    pub data_dir: PathBuf,
    /// Regenerable data (media cache, thumbnails).
    pub cache_dir: PathBuf,
    /// Settings file.
    pub config_dir: PathBuf,
    /// Disposable per-login WebView profiles (Phase 8 only).
    pub profile_root: PathBuf,
}

impl AppPaths {
    /// Resolve platform paths for an application name (e.g. `tiktok-rs`).
    ///
    /// Windows: `%LOCALAPPDATA%\<app>`, `%LOCALAPPDATA%\<app>\cache`,
    /// `%APPDATA%\<app>`.
    /// macOS: `~/Library/Application Support/<app>`, `~/Library/Caches/<app>`,
    /// `~/Library/Application Support/<app>`.
    /// Other Unix: `$XDG_DATA_HOME`/`~/.local/share`, `$XDG_CACHE_HOME`/`~/.cache`,
    /// `$XDG_CONFIG_HOME`/`~/.config`.
    pub fn for_app(app: &str) -> Result<Self, PlatformError> {
        let data_dir;
        let cache_dir;
        let config_dir;

        if cfg!(windows) {
            let local = env_path("LOCALAPPDATA").ok_or(PlatformError::NoHome)?;
            let roaming = env_path("APPDATA").unwrap_or_else(|| local.clone());
            data_dir = local.join(app);
            cache_dir = data_dir.join("cache");
            config_dir = roaming.join(app);
        } else if cfg!(target_os = "macos") {
            let home = env_path("HOME").ok_or(PlatformError::NoHome)?;
            data_dir = home.join("Library/Application Support").join(app);
            cache_dir = home.join("Library/Caches").join(app);
            config_dir = data_dir.clone();
        } else {
            let home = env_path("HOME").ok_or(PlatformError::NoHome)?;
            data_dir = env_path("XDG_DATA_HOME")
                .unwrap_or_else(|| home.join(".local/share"))
                .join(app);
            cache_dir = env_path("XDG_CACHE_HOME")
                .unwrap_or_else(|| home.join(".cache"))
                .join(app);
            config_dir = env_path("XDG_CONFIG_HOME")
                .unwrap_or_else(|| home.join(".config"))
                .join(app);
        }

        let profile_root = data_dir.join("profiles");
        Ok(Self {
            data_dir,
            cache_dir,
            config_dir,
            profile_root,
        })
    }

    /// A fixed root. Tests use this so they never touch the real profile.
    pub fn under(root: impl Into<PathBuf>) -> Self {
        let data_dir = root.into();
        Self {
            cache_dir: data_dir.join("cache"),
            config_dir: data_dir.join("config"),
            profile_root: data_dir.join("profiles"),
            data_dir,
        }
    }

    /// Create every directory. Idempotent.
    pub fn ensure_dirs(&self) -> Result<(), PlatformError> {
        for path in [
            &self.data_dir,
            &self.cache_dir,
            &self.config_dir,
            &self.profile_root,
        ] {
            std::fs::create_dir_all(path).map_err(|source| PlatformError::CreateDir {
                path: path.clone(),
                source,
            })?;
        }
        Ok(())
    }

    pub fn database(&self) -> PathBuf {
        self.data_dir.join("tiktok-rs.sqlite3")
    }

    pub fn settings(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    /// The single-instance lock file. It lives beside the data, not in the
    /// config, so an uninstall of settings cannot leave a stale lock behind.
    pub fn lock_file(&self) -> PathBuf {
        self.data_dir.join("instance.lock")
    }

    /// The disposable profile for one login. The caller must delete it.
    pub fn login_profile(&self, account_id: &str) -> PathBuf {
        self.profile_root.join(account_id)
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// True when `path` is a direct child of `root` and not a traversal.
pub fn is_direct_child(root: &Path, path: &Path) -> bool {
    path.parent() == Some(root)
}

/// A single-instance lock held for the lifetime of the window.
///
/// The lock is an OS advisory lock on an exclusively-opened file handle, so
/// the operating system releases it automatically when the process exits,
/// crashes, or is terminated. A leftover `instance.lock` file from a crashed
/// process is therefore reclaimed immediately instead of blocking the next
/// launch for hours. A second live process gets
/// [`PlatformError::AlreadyRunning`] and exits cleanly. The pid is kept in a
/// sibling `instance.pid` file because locking the lock file can make its
/// bytes unreadable on Windows.
#[derive(Debug)]
pub struct InstanceLock {
    path: PathBuf,
    pid_path: PathBuf,
    _file: std::fs::File,
}

impl InstanceLock {
    pub fn acquire(root: &Path) -> Result<Self, PlatformError> {
        Self::acquire_with(root, STALE_AFTER)
    }

    pub fn acquire_with(root: &Path, _stale_after: Duration) -> Result<Self, PlatformError> {
        std::fs::create_dir_all(root).map_err(|source| PlatformError::CreateDir {
            path: root.to_owned(),
            source,
        })?;
        let path = root.join("instance.lock");
        let pid_path = root.join("instance.pid");

        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| PlatformError::Io {
                path: path.clone(),
                source,
            })?;

        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(PlatformError::AlreadyRunning {
                    pid: read_pid(&pid_path).or_else(|| read_pid(&path)),
                });
            }
            Err(TryLockError::Error(source)) => {
                return Err(PlatformError::Io { path, source });
            }
        }

        let pid = std::process::id();
        let _ = file.set_len(0);
        let _ = writeln!(file, "pid={pid}");
        let _ = std::fs::write(&pid_path, format!("pid={pid}\n"));
        Ok(Self {
            path,
            pid_path,
            _file: file,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // Remove the informational pid file while the lock handle is still
        // held, then let `_file` drop to release the OS lock. The lock file
        // itself is left in place: unlinking a lock file opens a race where a
        // new process creates a second inode while another holds the old one.
        let _ = std::fs::remove_file(&self.pid_path);
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("pid="))
        .and_then(|value| value.trim().parse().ok())
}

/// A validated way to open a TikTok page in the user's browser.
///
/// The URL is passed as one argv element, never through a shell. Only
/// `https://tiktok.com` and `https://*.tiktok.com` are accepted so a crafted
/// route cannot launch an arbitrary protocol handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl BrowserCommand {
    pub fn spawn(&self) -> Result<(), PlatformError> {
        std::process::Command::new(&self.program)
            .args(&self.args)
            .spawn()
            .map(|_| ())
            .map_err(|source| PlatformError::Io {
                path: PathBuf::from(&self.program),
                source,
            })
    }
}

pub fn browser_command(url: &str) -> Result<BrowserCommand, PlatformError> {
    validate_tiktok_url(url)?;

    let (program, args) = if cfg!(windows) {
        (
            "rundll32.exe".to_owned(),
            vec!["url.dll,FileProtocolHandler".to_owned(), url.to_owned()],
        )
    } else if cfg!(target_os = "macos") {
        ("open".to_owned(), vec![url.to_owned()])
    } else {
        ("xdg-open".to_owned(), vec![url.to_owned()])
    };
    Ok(BrowserCommand { program, args })
}

fn validate_tiktok_url(url: &str) -> Result<(), PlatformError> {
    if url.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '|' | '\\')
    }) {
        return Err(PlatformError::UnsafeUrl);
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or(PlatformError::UnsafeUrl)?;
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .ok_or(PlatformError::UnsafeUrl)?;
    if host.is_empty()
        || host.contains('@')
        || host.contains(':')
        || !host.is_ascii()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err(PlatformError::UnsafeUrl);
    }
    let host = host.to_ascii_lowercase();
    if host == "tiktok.com" || host.ends_with(".tiktok.com") {
        Ok(())
    } else {
        Err(PlatformError::UnsafeUrl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_builds_a_closed_directory_set() {
        let paths = AppPaths::under("C:/tmp/tiktok-rs-test");
        assert!(paths.data_dir.ends_with("tiktok-rs-test"));
        assert!(paths.cache_dir.ends_with("cache"));
        assert!(paths.profile_root.ends_with("profiles"));
        assert!(paths.database().ends_with("tiktok-rs.sqlite3"));
        assert!(paths.settings().ends_with("settings.json"));
    }

    #[test]
    fn login_profiles_are_direct_children() {
        let paths = AppPaths::under("C:/tmp/tiktok-rs-test");
        let profile = paths.login_profile("00000000-0000-0000-0000-000000000000");
        assert!(is_direct_child(&paths.profile_root, &profile));
        assert!(!is_direct_child(
            &paths.profile_root,
            &paths.profile_root.join("a/b")
        ));
    }

    #[test]
    fn ensure_dirs_is_idempotent_and_private_to_the_root() {
        let root = std::env::temp_dir().join(format!(
            "tiktok-rs-paths-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let paths = AppPaths::under(&root);
        paths.ensure_dirs().expect("first create");
        paths.ensure_dirs().expect("second create");
        assert!(paths.data_dir.is_dir());
        assert!(paths.cache_dir.is_dir());
        assert!(paths.config_dir.is_dir());
        assert!(paths.profile_root.is_dir());
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tiktok-rs-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn instance_lock_is_exclusive_and_released_on_drop() {
        let root = temp_root("instance");
        let first = InstanceLock::acquire(&root).expect("first lock");
        assert!(first.path().ends_with("instance.lock"));
        match InstanceLock::acquire(&root) {
            Err(PlatformError::AlreadyRunning { pid }) => {
                assert_eq!(pid, Some(std::process::id()));
            }
            other => panic!("expected AlreadyRunning, got {other:?}"),
        }
        drop(first);
        let second = InstanceLock::acquire(&root).expect("lock after drop");
        drop(second);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_stale_lock_is_replaced() {
        let root = temp_root("stale");
        std::fs::create_dir_all(&root).expect("root");
        std::fs::write(root.join("instance.lock"), "pid=999999\n").expect("old lock");
        let lock = InstanceLock::acquire_with(&root, Duration::ZERO).expect("stale lock replaced");
        assert!(
            std::fs::read_to_string(root.join("instance.pid"))
                .expect("pid text")
                .contains(&format!("pid={}", std::process::id()))
        );
        drop(lock);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_fresh_leftover_lock_from_a_crash_is_reclaimed_immediately() {
        let root = temp_root("fresh-leftover");
        std::fs::create_dir_all(&root).expect("root");
        // Simulates a process that crashed a moment ago: the file is fresh
        // and names a dead pid, but no OS lock is held.
        std::fs::write(root.join("instance.lock"), "pid=999999\n").expect("old lock");
        std::fs::write(root.join("instance.pid"), "pid=999999\n").expect("old pid");
        let lock = InstanceLock::acquire(&root).expect("leftover lock must not block launch");
        assert!(
            std::fs::read_to_string(root.join("instance.pid"))
                .expect("pid text")
                .contains(&format!("pid={}", std::process::id()))
        );
        drop(lock);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn browser_accepts_only_tiktok_https() {
        for url in [
            "https://www.tiktok.com/foryou",
            "https://tiktok.com/@handle/video/1?is_copy_url=1",
            "https://m.tiktok.com/explore",
        ] {
            assert!(browser_command(url).is_ok(), "{url} should be accepted");
        }
        for url in [
            "http://www.tiktok.com/foryou",
            "https://evil.example/foryou",
            "https://tiktok.com.evil.example/foryou",
            "https://user@tiktok.com/foryou",
            "https://www.tiktok.com:8443/foryou",
            "file:///C:/Windows/System32/cmd.exe",
            "https://www.tiktok.com/for you",
            "https://www.tiktok.com/\\..\\cmd",
        ] {
            assert!(
                matches!(browser_command(url), Err(PlatformError::UnsafeUrl)),
                "{url} must be rejected"
            );
        }
    }

    #[test]
    fn browser_passes_the_url_as_one_argument() {
        let command = browser_command("https://www.tiktok.com/@a/video/1?a=1&b=2").expect("url");
        assert!(command.args.iter().any(|arg| arg.contains("?a=1&b=2")));
        assert!(
            command.program.ends_with("rundll32.exe")
                || command.program == "open"
                || command.program == "xdg-open"
        );
    }
}
