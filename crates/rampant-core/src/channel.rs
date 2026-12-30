//! Channels keep separate rampant installations apart on one machine.
//!
//! A process takes the first of:
//!
//! 1. `RAMPANT_CHANNEL`, which rampantd also sets for the processes it starts;
//! 2. the `.rampant-channel` of the installed tree the executable runs
//!    from, symlinks resolved (what `install.sh`, `scripts/install-linux`
//!    and `scripts/install` write), so every binary of an installation
//!    agrees on its channel;
//! 3. the build default: `stable` for release builds, `dev-<checkout>` for
//!    debug builds, where `<checkout>` is the basename of the directory
//!    holding the `target` directory the executable runs from, so each
//!    worktree gets its own data, runtime directory and sockets. The name
//!    comes from the executable's path rather than being compiled in, so
//!    the crates of every checkout compile alike and share build caches.
//!
//! A shim instead takes the channel from its run's `intent.json`, so it
//! stays on the channel the run started on.
//!
//! Linux uses XDG data and runtime directories. macOS uses Application
//! Support and a short private directory under /tmp. See dev/compatibility.md.

#[cfg(target_os = "linux")]
mod xdg;

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

/// Environment variable that overrides the build's default channel.
pub const CHANNEL_ENV: &str = "RAMPANT_CHANNEL";

/// Set by nextest for every test, and so for the processes tests start.
const TEST_RUN_ENV: &str = "NEXTEST";

/// Keep shims and nested clients on the daemon's channel roots even when
/// a child profile changes LOCALAPPDATA.
#[cfg(windows)]
pub const LOCAL_APP_DATA_ENV: &str = "RAMPANT_LOCALAPPDATA";

/// Size of `sockaddr_un.sun_path`, including the trailing NUL, so a
/// socket path must be shorter than this many bytes.
pub const SOCKET_PATH_MAX: usize = if cfg!(target_os = "linux") { 108 } else { 104 };

const MAX_CHANNEL_LEN: usize = 48;
#[cfg(unix)]
const RUNTIME_ROOT: &str = "/tmp";
const SHIM_SOCKET_DIR: &str = "s";

/// A validated channel name: 1 to 48 characters of `[a-z0-9_-]`, starting
/// with a letter or digit. The grammar keeps it safe as a path component and
/// free of case-only aliases on case-insensitive volumes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel(String);

impl Channel {
    pub fn parse(name: &str) -> Result<Self, ChannelError> {
        let valid = !name.is_empty()
            && name.len() <= MAX_CHANNEL_LEN
            && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if valid {
            Ok(Self(name.to_owned()))
        } else {
            Err(ChannelError::InvalidName(name.to_owned()))
        }
    }

    /// Resolves the channel for this process from `RAMPANT_CHANNEL`, the
    /// installed channel and the build profile.
    pub fn current() -> Result<Self, ChannelError> {
        // Capture the path even for rampantd, which inherits RAMPANT_CHANNEL.
        let exe = crate::executable().ok();
        let env = std::env::var_os(CHANNEL_ENV);
        let invoked = cfg!(debug_assertions)
            .then(|| exe.as_deref().map(invoked_path))
            .flatten();
        #[cfg(unix)]
        if let Some(exe) = &exe {
            // The exchange can win even before main. Never use a displaced
            // tree or fall through to stable after its marker disappears.
            #[cfg(target_os = "linux")]
            if exe
                .parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
                .is_some_and(|s| {
                    s.starts_with(".rampant-stage-") || s.starts_with(".rampant-save-")
                })
            {
                return Err(ChannelError::InstallChannel(
                    exe.clone(),
                    "installation changed during startup, retry".into(),
                ));
            }
            if env.is_some() {
                return resolve(env, build_default(invoked.as_deref()));
            }
            if let Some(channel) = tree_channel(exe)? {
                return Ok(channel);
            }
        }
        resolve(env, build_default(invoked.as_deref()))
    }

    /// The channel the executable `exe` was installed for, whatever
    /// `RAMPANT_CHANNEL` says: `None` outside an installation, as a bare
    /// build is, and on Windows, whose installations don't record one.
    pub fn installed_at(exe: &Path) -> Result<Option<Self>, ChannelError> {
        #[cfg(unix)]
        return tree_channel(exe);
        #[cfg(not(unix))]
        {
            let _ = exe;
            Ok(None)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The channel's desktop identity on Linux: the name of its desktop
    /// entry and icon, its Wayland app ID and X11 WM_CLASS, and the
    /// notification `desktop-entry` hint. Stable's is [`APP_ID`]; another
    /// channel's adds its name, so channels' windows never group together.
    /// `scripts/install-linux` names the files the same way.
    pub fn desktop_id(&self) -> String {
        if self.0 == "stable" {
            APP_ID.to_owned()
        } else {
            format!("{APP_ID}.{}", self.0)
        }
    }
}

/// Stable's desktop identity; see [`Channel::desktop_id`].
pub const APP_ID: &str = "com.sentzel.rampant";

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BuildDefault<'a> {
    Stable,
    /// Debug build; holds the path of the running executable, if known.
    Dev(Option<&'a Path>),
}

fn build_default(exe: Option<&Path>) -> BuildDefault<'_> {
    if cfg!(debug_assertions) {
        BuildDefault::Dev(exe)
    } else {
        BuildDefault::Stable
    }
}

/// The path this process's executable was started by, unresolved, when
/// it still names `exe` and lies under a `target` directory; otherwise
/// `exe`. Linux's `current_exe` resolves symlinks, which would hide the
/// checkout when a build cache links the `target` directory into it, so
/// this takes the path given to `execve` (`AT_EXECFN`). It is checked
/// against `exe` so a replaced file or a changed working directory cannot
/// misname the checkout, and a link to the binary itself from outside any
/// `target` directory still resolves to where the binary was built. Other
/// systems' `current_exe` already keeps the invoked path.
fn invoked_path(exe: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(path) = exec_fn() {
        return same_file_or(&path, exe);
    }
    exe.to_owned()
}

#[cfg(target_os = "linux")]
fn exec_fn() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: getauxval only reads the process's auxiliary vector.
    let ptr = unsafe { libc::getauxval(libc::AT_EXECFN) } as *const libc::c_char;
    if ptr.is_null() {
        return None;
    }
    // SAFETY: AT_EXECFN points at the NUL-terminated path the kernel copied
    // onto the initial stack, which lives as long as the process.
    let bytes = unsafe { std::ffi::CStr::from_ptr(ptr) }.to_bytes();
    std::path::absolute(std::ffi::OsStr::from_bytes(bytes)).ok()
}

/// `candidate` if it lies under a `target` directory and names the same
/// file as `exe`, else `exe`.
#[cfg(all(unix, any(target_os = "linux", test)))]
fn same_file_or(candidate: &Path, exe: &Path) -> PathBuf {
    let id = |path: &Path| fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
    if checkout_above(candidate).is_some() && id(candidate).is_some_and(|a| id(exe) == Some(a)) {
        candidate.to_owned()
    } else {
        exe.to_owned()
    }
}

/// The checkout a debug executable belongs to: the basename of the parent
/// of the nearest `target` directory above it. Cargo builds into
/// `<checkout>/target` and the scripts that copy debug binaries keep them
/// there. Symlinks are not resolved, since a build cache may keep the target
/// directory elsewhere and link it into the checkout. Outside any `target`
/// directory, the executable's directory is named and hashed, so binaries in
/// other directories never share a channel.
fn checkout_of(exe: &Path) -> String {
    if let Some(checkout) = checkout_above(exe) {
        return checkout;
    }
    let exe = logical_absolute(exe);
    let Some(dir) = exe.parent() else {
        return String::new();
    };
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let hash = fnv1a32(dir.as_os_str().as_encoded_bytes());
    format!("{name}-{hash:08x}")
}

/// The basename of the parent of the nearest `target` directory above
/// `exe`, from the path alone.
fn checkout_above(exe: &Path) -> Option<String> {
    let exe = logical_absolute(exe);
    exe.parent()?
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "target"))
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .map(|checkout| checkout.to_string_lossy().into_owned())
}

fn resolve(
    env_override: Option<OsString>,
    default: BuildDefault<'_>,
) -> Result<Channel, ChannelError> {
    if let Some(value) = env_override {
        let value = value
            .into_string()
            .map_err(|value| ChannelError::InvalidName(value.to_string_lossy().into_owned()))?;
        return Channel::parse(&value);
    }
    match default {
        BuildDefault::Stable => Ok(Channel("stable".to_owned())),
        BuildDefault::Dev(exe) => Ok(dev_channel(&exe.map(checkout_of).unwrap_or_default())),
    }
}

/// The channel an installed tree records beside `exe`, symlinks
/// resolved, `None` if `exe` is in no such tree. A `rampant` linked onto
/// `PATH` finds its tree; a Homebrew installation has none and runs on the
/// build's default channel.
#[cfg(unix)]
fn tree_channel(exe: &Path) -> Result<Option<Channel>, ChannelError> {
    let resolved = crate::os::canonicalize(exe);
    let exe = resolved.as_deref().unwrap_or(exe);
    let path = exe.with_file_name(".rampant-channel");
    match fs::read_to_string(&path) {
        Ok(name) => Channel::parse(name.trim_end_matches('\n')).map(Some),
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && exe.is_file()
                && !exe.with_file_name(".rampant-links").exists() =>
        {
            Ok(None)
        }
        Err(e) => Err(ChannelError::InstallChannel(path, e.to_string())),
    }
}

/// The `.app` bundle whose `Contents/MacOS` holds `exe`, from the path
/// alone.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app")
        .then(|| bundle.to_owned())
}

/// Maps a checkout directory name to a valid `dev-` channel. A name that
/// is not already a valid channel suffix is sanitized and gets a hash of the
/// original appended, so distinct checkouts such as `a.b` and `a-b` never
/// share a channel.
fn dev_channel(checkout: &str) -> Channel {
    const PREFIX: &str = "dev-";
    if !checkout.is_empty()
        && let Ok(channel) = Channel::parse(&format!("{PREFIX}{checkout}"))
    {
        return channel;
    }
    let hash = format!("{:08x}", fnv1a32(checkout.as_bytes()));
    let sanitized: String = checkout
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(MAX_CHANNEL_LEN - PREFIX.len() - hash.len() - 1)
        .collect();
    let base = if sanitized.is_empty() {
        "local"
    } else {
        &sanitized
    };
    Channel(format!("{PREFIX}{base}-{hash}"))
}

/// `path` made absolute with `.` and `..` removed lexically, without
/// resolving symlinks.
fn logical_absolute(path: &Path) -> PathBuf {
    let joined = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// FNV-1a, chosen because its output never changes across toolchains, so a
/// checkout keeps its channel.
fn fnv1a32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// 64-bit FNV-1a, stable for the same reason as [`fnv1a32`].
fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Filesystem locations for one channel. Constructing it has no side effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelPaths {
    pub channel: Channel,
    /// Persistent databases, logs and run records.
    pub data_dir: PathBuf,
    /// Sockets and other disposable state.
    pub runtime_dir: PathBuf,
    uid: u32,
}

impl ChannelPaths {
    /// Platform defaults without environment overrides or filesystem lookups.
    pub fn new(channel: Channel, home: &Path, uid: u32) -> Self {
        #[cfg(windows)]
        let (data_dir, runtime_dir) =
            crate::os::channel_dirs(&home.join("AppData/Local"), channel.as_str());
        #[cfg(unix)]
        let data_dir = home
            .join(if cfg!(target_os = "linux") {
                ".local/share/rampant"
            } else {
                "Library/Application Support/rampant"
            })
            .join(channel.as_str());
        #[cfg(unix)]
        let runtime_dir = Path::new(RUNTIME_ROOT)
            .join(format!("rampant-{uid}"))
            .join(channel.as_str());
        Self {
            channel,
            data_dir,
            runtime_dir,
            uid,
        }
    }

    /// Persistent channel state lives alongside the database.
    pub fn state_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Panic reports of the channel's binaries: `<data>/crashes`.
    pub fn crashes_dir(&self) -> PathBuf {
        self.state_dir().join("crashes")
    }

    /// The uid the paths belong to.
    pub fn uid(&self) -> u32 {
        self.uid
    }

    /// Paths for this process's channel, home directory and effective uid.
    pub fn current() -> Result<Self, ChannelError> {
        Self::for_channel(Channel::current()?)
    }

    /// Resolve process paths for an explicit channel, e.g. a shim's intent.
    /// A debug build that a test started refuses the user's own channel.
    pub fn for_channel(channel: Channel) -> Result<Self, ChannelError> {
        if cfg!(debug_assertions)
            && channel.as_str() == "stable"
            && std::env::var_os(TEST_RUN_ENV).is_some()
        {
            return Err(ChannelError::StableInTest);
        }
        #[cfg(windows)]
        if let Some(base) = [LOCAL_APP_DATA_ENV, "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
            .find(|p| Path::new(p).is_absolute())
        {
            let (data_dir, runtime_dir) =
                crate::os::channel_dirs(Path::new(&base), channel.as_str());
            return Ok(Self {
                channel,
                data_dir,
                runtime_dir,
                uid: 0,
            });
        }
        #[cfg(windows)]
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(std::env::home_dir);
        #[cfg(unix)]
        let home = std::env::home_dir();
        let home = home.ok_or(ChannelError::NoHome)?;
        let paths = Self::new(channel, &home, current_uid());
        #[cfg(target_os = "linux")]
        let paths = paths.process_paths()?;
        Ok(paths)
    }

    /// Another launcher may have won the data lock and published its socket
    /// since the client started. Check again on each connection attempt.
    pub fn connection_paths(&self) -> io::Result<std::borrow::Cow<'_, Self>> {
        #[cfg(target_os = "linux")]
        if let Some(runtime_dir) = self.active_runtime() {
            return Ok(std::borrow::Cow::Owned(Self {
                runtime_dir,
                ..self.clone()
            }));
        }
        #[cfg(target_os = "linux")]
        self.check_connection()?;
        Ok(std::borrow::Cow::Borrowed(self))
    }

    /// Creates the runtime directory and its rampant parent with mode
    /// 0700 if missing, and fails if either exists but is not a directory
    /// owned by the paths' uid with mode 0700.
    pub fn ensure_runtime_dir(&self) -> io::Result<&Path> {
        #[cfg(target_os = "linux")]
        self.check_runtime_base()?;
        if let Some(parent) = self.runtime_dir.parent() {
            ensure_private_dir(parent, self.uid)?;
        }
        ensure_private_dir(&self.runtime_dir, self.uid)?;
        Ok(&self.runtime_dir)
    }

    /// Creates the runtime directory and its `s/` subdirectory for shim
    /// sockets, with the same checks as [`Self::ensure_runtime_dir`].
    pub fn ensure_shim_socket_dir(&self) -> io::Result<PathBuf> {
        self.ensure_runtime_dir()?;
        let dir = self.runtime_dir.join(SHIM_SOCKET_DIR);
        ensure_private_dir(&dir, self.uid)?;
        Ok(dir)
    }

    /// Socket of the shim running run `run_id` of session `session_id`:
    /// `<runtime>/s/<id16>.sock`, where `id16` is a 64-bit hash of both IDs
    /// in hex, so any IDs give a short, path-safe name. Only the holder of
    /// the run's lock binds it.
    pub fn shim_socket_path(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<PathBuf, ChannelError> {
        let key = [session_id.as_bytes(), &[0], run_id.as_bytes()].concat();
        let id16 = format!("{:016x}", fnv1a64(&key));
        self.socket_path(&format!("{SHIM_SOCKET_DIR}/{id16}.sock"))
    }

    /// Path of socket `name`, a relative path inside the runtime directory,
    /// checked against [`SOCKET_PATH_MAX`].
    pub fn socket_path(&self, name: &str) -> Result<PathBuf, ChannelError> {
        let relative = Path::new(name);
        if name.is_empty()
            || !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(ChannelError::InvalidSocketName(name.to_owned()));
        }
        let path = self.runtime_dir.join(relative);
        check_socket_path(&path)?;
        Ok(path)
    }
}

/// Fails if `path` does not fit in `sockaddr_un.sun_path`.
pub fn check_socket_path(path: &Path) -> Result<(), ChannelError> {
    let len = path.as_os_str().as_encoded_bytes().len();
    if cfg!(windows) || len < SOCKET_PATH_MAX {
        Ok(())
    } else {
        Err(ChannelError::SocketPathTooLong {
            path: path.to_owned(),
            len,
        })
    }
}

#[cfg(windows)]
fn current_uid() -> u32 {
    0
}
#[cfg(windows)]
fn ensure_private_dir(path: &Path, _uid: u32) -> io::Result<()> {
    fs::create_dir_all(path)
}
#[cfg(unix)]
fn current_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// `/tmp` is sticky, so once `lstat` shows a real directory we own, other
/// users can't swap it out; ownership and mode are checked rather than
/// repaired so a squatted or loosened directory is reported.
#[cfg(unix)]
fn ensure_private_dir(path: &Path, uid: u32) -> io::Result<()> {
    match crate::os::private_dir().create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    check_private_dir(path, uid)
}

#[cfg(unix)]
fn check_private_dir(path: &Path, uid: u32) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    let problem = if !meta.file_type().is_dir() {
        Some("is not a directory".to_owned())
    } else if meta.uid() != uid {
        Some(format!("is owned by uid {}, expected {uid}", meta.uid()))
    } else if meta.permissions().mode() & 0o7777 != 0o700 {
        Some(format!(
            "has mode {:o}, expected 700",
            meta.permissions().mode() & 0o7777
        ))
    } else {
        None
    };
    match problem {
        Some(problem) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("runtime directory {} {problem}", path.display()),
        )),
        None => Ok(()),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ChannelError {
    UnsafePath(String),
    InstallChannel(PathBuf, String),
    InvalidName(String),
    NoHome,
    /// A test's process is on the user's channel; see
    /// [`ChannelPaths::for_channel`].
    StableInTest,
    InvalidSocketName(String),
    SocketPathTooLong {
        path: PathBuf,
        len: usize,
    },
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsafePath(reason) => write!(f, "unsafe channel path: {reason}"),
            Self::InvalidName(name) => write!(
                f,
                "invalid channel {name:?}: use 1-{MAX_CHANNEL_LEN} characters of a-z, 0-9, \
                 '_' or '-', starting with a letter or digit"
            ),
            Self::InstallChannel(path, reason) => {
                write!(f, "cannot read {}: {reason}", path.display())
            }
            Self::NoHome => f.write_str("cannot determine the home directory"),
            Self::StableInTest => write!(
                f,
                "a test must not use the stable channel: set {CHANNEL_ENV} to one of its own"
            ),
            Self::InvalidSocketName(name) => write!(
                f,
                "invalid socket name {name:?}: must be a relative path inside the runtime \
                 directory"
            ),
            Self::SocketPathTooLong { path, len } => write!(
                f,
                "socket path {} is {len} bytes, must be under {SOCKET_PATH_MAX}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ChannelError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(name: &str) -> Channel {
        Channel::parse(name).unwrap()
    }

    #[test]
    fn parse_accepts_and_rejects() {
        for ok in ["stable", "dev-scaffold", "a", "x_1-2", &"a".repeat(48)] {
            assert!(Channel::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-x",
            "_x",
            "Dev",
            "a/b",
            "..",
            "a.b",
            "a b",
            &"a".repeat(49),
        ] {
            assert!(Channel::parse(bad).is_err(), "{bad}");
        }
    }

    /// Runs only this test in a child whose environment is a test run's.
    #[test]
    fn a_test_run_is_refused_the_stable_channel() {
        const PROBE: &str = "RAMPANT_TEST_REFUSED_CHANNEL";
        if std::env::var_os(PROBE).is_some() {
            println!(
                "refused={}",
                ChannelPaths::current() == Err(ChannelError::StableInTest)
            );
            return;
        }
        for (name, refused) in [("stable", cfg!(debug_assertions)), ("test-refused", false)] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "channel::tests::a_test_run_is_refused_the_stable_channel",
                    "--nocapture",
                ])
                .env(PROBE, "1")
                .env(TEST_RUN_ENV, "1")
                .env(CHANNEL_ENV, name)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.contains(&format!("refused={refused}")),
                "{name}: {stdout}"
            );
        }
    }

    #[test]
    fn desktop_id_names_only_other_channels() {
        assert_eq!(channel("stable").desktop_id(), "com.sentzel.rampant");
        assert_eq!(
            channel("dev-x_1").desktop_id(),
            "com.sentzel.rampant.dev-x_1"
        );
    }

    #[test]
    fn debug_default_names_the_checkout_holding_target() {
        let dev = |exe: &str| resolve(None, BuildDefault::Dev(Some(Path::new(exe))));
        for exe in [
            "/src/rampant__worktrees/scaffold/target/debug/rampant",
            "/src/rampant__worktrees/scaffold/target/test/debug/deps/rampant_core-0123abcd",
            "/src/rampant__worktrees/scaffold/target/fixtures/bin/rampantd-1-2",
            "/src/rampant__worktrees/scaffold/target/dev-bundle/Rampant.app/Contents/MacOS/rampant-app",
        ] {
            assert_eq!(dev(exe), Ok(channel("dev-scaffold")), "{exe}");
        }
        // The nearest `target` counts, even in a checkout named `target`.
        assert_eq!(
            dev("/src/target/target/debug/rampant"),
            Ok(channel("dev-target"))
        );
        assert_eq!(
            dev("/src/scaffold/crates/../target/./debug/rampant"),
            Ok(channel("dev-scaffold"))
        );
        // Elsewhere, distinct directories of the same name stay apart.
        let (a, b) = (
            dev("/a/debug/rampant").unwrap(),
            dev("/b/debug/rampant").unwrap(),
        );
        assert!(a.as_str().starts_with("dev-debug-"), "{a}");
        assert_ne!(a, b);
        assert_eq!(dev("/a/debug/rampantd"), Ok(a));
        assert!(
            resolve(None, BuildDefault::Dev(None))
                .unwrap()
                .as_str()
                .starts_with("dev-local-")
        );
    }

    /// The process's own channel, as the test binary under
    /// `<checkout>/target` resolves it.
    #[test]
    fn current_names_this_checkout_in_debug_builds() {
        // Read at run time: compiling the path in would differ per checkout.
        let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR") else {
            return;
        };
        if !cfg!(debug_assertions) || std::env::var_os(CHANNEL_ENV).is_some() {
            return;
        }
        let checkout = Path::new(&manifest_dir)
            .ancestors()
            .nth(2)
            .and_then(Path::file_name)
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(Channel::current(), Ok(dev_channel(checkout)));
    }

    /// A build cache may keep the target directory elsewhere and link it
    /// into the checkout; the linked path still names the checkout.
    #[cfg(unix)]
    #[test]
    fn symlinked_target_dir_still_names_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        fs::create_dir_all(store.join("debug")).unwrap();
        let checkout = tmp.path().join("scaffold");
        fs::create_dir(&checkout).unwrap();
        std::os::unix::fs::symlink(&store, checkout.join("target")).unwrap();
        fs::write(store.join("debug/rampant"), "").unwrap();
        fs::write(store.join("debug/other"), "").unwrap();
        let resolved = fs::canonicalize(store.join("debug/rampant")).unwrap();
        let linked = checkout.join("target/debug/rampant");

        let picked = same_file_or(&linked, &resolved);
        assert_eq!(picked, linked);
        assert_eq!(checkout_of(&picked), "scaffold");
        // A path naming another file, or none, is not trusted.
        for other in ["target/debug/other", "target/debug/missing"] {
            assert_eq!(same_file_or(&checkout.join(other), &resolved), resolved);
        }
        // Nor is a link to the binary from outside any `target` directory.
        let bin = tmp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(&linked, bin.join("rampant")).unwrap();
        assert_eq!(same_file_or(&bin.join("rampant"), &resolved), resolved);
    }

    /// End to end: run this test binary through a symlinked target
    /// directory and check the channel it resolves.
    #[cfg(unix)]
    #[test]
    fn current_names_the_checkout_through_a_symlinked_target_dir() {
        const PROBE: &str = "RAMPANT_TEST_PRINT_CHANNEL";
        if std::env::var_os(PROBE).is_some() {
            println!("channel={}", Channel::current().unwrap());
            return;
        }
        if !cfg!(debug_assertions) || std::env::var_os(CHANNEL_ENV).is_some() {
            return;
        }
        let exe = fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        fs::create_dir_all(store.join("debug")).unwrap();
        let checkout = tmp.path().join("scaffold");
        fs::create_dir(&checkout).unwrap();
        std::os::unix::fs::symlink(&store, checkout.join("target")).unwrap();
        // A link to the binary keeps the store on the resolved path.
        std::os::unix::fs::symlink(&exe, store.join("debug/probe")).unwrap();
        let output = std::process::Command::new(checkout.join("target/debug/probe"))
            .args([
                "--exact",
                "channel::tests::current_names_the_checkout_through_a_symlinked_target_dir",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(PROBE, "1")
            .env_remove(CHANNEL_ENV)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}");
        assert!(stdout.contains("channel=dev-scaffold\n"), "{stdout}");
    }

    #[test]
    fn dev_channel_keeps_valid_names_and_disambiguates_others() {
        assert_eq!(dev_channel("scaffold"), channel("dev-scaffold"));
        assert_eq!(dev_channel("feature-v2"), channel("dev-feature-v2"));
        let dotted = dev_channel("feature.v2");
        assert!(dotted.as_str().starts_with("dev-feature-v2-"), "{dotted}");
        assert_ne!(dotted, dev_channel("Feature.v2"));
        assert!(dev_channel("").as_str().starts_with("dev-local-"));
        let long_a = dev_channel(&format!("{}a", "x".repeat(60)));
        let long_b = dev_channel(&format!("{}b", "x".repeat(60)));
        assert_ne!(long_a, long_b);
        assert_eq!(long_a.as_str().len(), MAX_CHANNEL_LEN);
        assert_eq!(dev_channel(&"x".repeat(44)).as_str().len(), MAX_CHANNEL_LEN);
    }

    #[test]
    fn override_wins_and_is_validated() {
        let default = BuildDefault::Dev(Some(Path::new("/src/rampant/target/debug/rampant")));
        assert_eq!(
            resolve(Some("test-1".into()), default),
            Ok(channel("test-1"))
        );
        assert_eq!(
            resolve(Some("".into()), BuildDefault::Stable),
            Err(ChannelError::InvalidName(String::new()))
        );
        assert!(resolve(Some("../x".into()), BuildDefault::Stable).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn an_installation_names_its_channel() {
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path().join("tree");
        fs::create_dir(&tree).unwrap();
        let exe = tree.join("rampant");
        fs::write(&exe, "").unwrap();
        assert_eq!(Channel::installed_at(&exe), Ok(None));
        let marker = tree.join(".rampant-channel");
        fs::write(&marker, "tree-1\n").unwrap();
        assert_eq!(Channel::installed_at(&exe), Ok(Some(channel("tree-1"))));
        // Through a symlink, as a `rampant` linked onto PATH runs.
        let link = tmp.path().join("rampant");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        assert_eq!(Channel::installed_at(&link), Ok(Some(channel("tree-1"))));
        fs::write(&marker, "Tree 1\n").unwrap();
        assert!(Channel::installed_at(&exe).is_err());
        // A tree that lost its marker is no bare build.
        fs::remove_file(&marker).unwrap();
        fs::write(tree.join(".rampant-links"), "[]").unwrap();
        assert!(Channel::installed_at(&exe).is_err());
    }

    #[test]
    fn a_bundle_is_found_only_around_its_executable() {
        assert_eq!(
            bundle_of(Path::new(
                "/Apps/Rampant (x).app/Contents/MacOS/rampant-app"
            )),
            Some(PathBuf::from("/Apps/Rampant (x).app"))
        );
        assert_eq!(bundle_of(Path::new("/repo/target/debug/rampant-app")), None);
        assert_eq!(
            bundle_of(Path::new("/x.app/Contents/Resources/rampant-app")),
            None
        );
    }

    #[test]
    #[cfg(windows)]
    fn paths_follow_local_app_data() {
        let home = Path::new("C:/Users/u");
        let paths = ChannelPaths::new(channel("dev-a"), home, 0);
        let data = home.join("AppData/Local/rampant/dev-a");
        assert_eq!(paths.state_dir(), data);
        assert_eq!(paths.runtime_dir, data.join("runtime"));
        assert_eq!(crate::os::binary("rampantd"), "rampantd.exe");
    }

    #[test]
    #[cfg(unix)]
    fn paths_follow_layout() {
        let paths = ChannelPaths::new(channel("dev-a"), Path::new("/Users/u"), 501);
        assert_eq!(
            paths.data_dir,
            Path::new(if cfg!(target_os = "linux") {
                "/Users/u/.local/share/rampant/dev-a"
            } else {
                "/Users/u/Library/Application Support/rampant/dev-a"
            })
        );
        assert_eq!(paths.runtime_dir, Path::new("/tmp/rampant-501/dev-a"));
        assert_eq!(
            paths.socket_path("rampantd.sock").unwrap(),
            Path::new("/tmp/rampant-501/dev-a/rampantd.sock")
        );
        for bad in [
            "",
            "/tmp/x.sock",
            "../stable/rampantd.sock",
            "s/../../x.sock",
        ] {
            assert_eq!(
                paths.socket_path(bad),
                Err(ChannelError::InvalidSocketName(bad.to_owned()))
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn shim_socket_path_is_stable_and_short() {
        let paths = ChannelPaths::new(channel(&"a".repeat(48)), Path::new("/h"), u32::MAX);
        let path = |session, run| paths.shim_socket_path(session, run).unwrap();
        let a = path("01JEXAMPLE0SESSION0ID00000", "r1");
        assert_eq!(a, path("01JEXAMPLE0SESSION0ID00000", "r1"));
        assert_ne!(a, path("01JEXAMPLE0SESSION0ID00001", "r1"));
        assert_ne!(a, path("01JEXAMPLE0SESSION0ID00000", "r2"));
        // The IDs are separated, not concatenated.
        assert_ne!(path("ab", "c"), path("a", "bc"));
        assert_eq!(a.parent().unwrap(), paths.runtime_dir.join("s"));
        assert_eq!(a.file_name().unwrap().len(), "0123456789abcdef.sock".len());
        // Pinned: rampantd, the UI and shims from other builds must agree.
        let short = ChannelPaths::new(channel("stable"), Path::new("/h"), 501);
        assert_eq!(
            short.shim_socket_path("", "").unwrap(),
            Path::new("/tmp/rampant-501/stable/s/af63bd4c8601b7df.sock")
        );
    }

    #[test]
    #[cfg(unix)]
    fn socket_path_limit_is_exclusive() {
        let path = |len: usize| PathBuf::from(format!("/{}", "a".repeat(len - 1)));
        assert!(check_socket_path(&path(SOCKET_PATH_MAX - 1)).is_ok());
        assert_eq!(
            check_socket_path(&path(SOCKET_PATH_MAX)),
            Err(ChannelError::SocketPathTooLong {
                path: path(SOCKET_PATH_MAX),
                len: SOCKET_PATH_MAX
            })
        );
    }

    #[test]
    #[cfg(unix)]
    fn private_dir_is_created_and_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("run");
        ensure_private_dir(&dir, current_uid()).unwrap();
        ensure_private_dir(&dir, current_uid()).unwrap();
        let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    #[cfg(unix)]
    fn private_dir_rejects_loose_mode_symlink_and_wrong_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let loose = tmp.path().join("loose");
        fs::create_dir(&loose).unwrap();
        fs::set_permissions(&loose, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_private_dir(&loose, current_uid()).is_err());

        let target = tmp.path().join("target");
        ensure_private_dir(&target, current_uid()).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(ensure_private_dir(&link, current_uid()).is_err());

        assert!(ensure_private_dir(&target, current_uid().wrapping_add(1)).is_err());
    }
}
