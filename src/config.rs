//! Command line and environment configuration for Diascope.
//!
//! Everything is resolved in a single pure function ([`parse_args`]) so that
//! argument handling can be unit tested without touching the environment.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::share::ShareKey;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

/// Binary name, used in help and version output.
pub const APP_NAME: &str = "diascope";
/// Package version, baked in at compile time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Default bind address (loopback only - Diascope is a personal tool).
pub const DEFAULT_HOST: &str = "127.0.0.1";
/// Default HTTP port.
pub const DEFAULT_PORT: u16 = 8420;
/// Default port for the LAN / Tailscale share listener.
pub const DEFAULT_SHARE_PORT: u16 = DEFAULT_PORT;
/// How many extra ports are tried before giving up on a busy one.
pub const PORT_FALLBACK_SPAN: u16 = 20;

/// Resolved runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Library root. Diascope never writes inside this directory.
    pub root_dir: PathBuf,
    /// Private cache directory holding the SQLite database and thumbnails.
    pub cache_dir: PathBuf,
    /// Explicit cache base directory from `--cache-dir` or `DIASCOPE_CACHE_DIR`,
    /// kept so switching libraries in the app continues to store caches under it.
    pub cache_base: Option<PathBuf>,
    /// Address to bind the HTTP server to.
    pub host: String,
    /// Port to bind the HTTP server to.
    pub port: u16,
    /// Whether to watch `root_dir` for changes.
    pub watch: bool,
    /// Whether to open the default browser once the server is up.
    pub open_browser: bool,
    /// Run without a desktop window (`--serve` / `DIASCOPE_SERVE=1`).
    ///
    /// Always `true` in a build without the `desktop` feature, and on systems
    /// Diascope has no window for.
    pub serve_only: bool,
    /// Whether the port was forced, in which case it must not fall back.
    pub explicit_port: bool,
    /// Share the library on the LAN as soon as Diascope starts.
    pub share_lan: bool,
    /// Preferred port for the LAN / Tailscale share listener.
    pub share_port: u16,
    /// Key and certificate of the share, kept until sharing is switched off.
    pub share_key: Option<ShareKey>,
}

/// What the command line asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliOutcome {
    /// Run the server with this configuration.
    Run(Config),
    /// Print the given help text and exit successfully.
    PrintHelp(String),
    /// Print the given version string and exit successfully.
    PrintVersion(String),
}

/// Settings remembered between runs (desktop app preferences).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Library folder last selected by the user.
    pub root_dir: Option<PathBuf>,
    /// Whether LAN / Tailscale sharing is switched on.
    pub share_lan: bool,
    /// Preferred port for the LAN share listener.
    pub share_port: u16,
    /// Key and certificate of the share, kept until sharing is switched off.
    #[serde(deserialize_with = "key_or_none")]
    pub share_key: Option<ShareKey>,
    /// Colours of the desktop window.
    pub theme: Option<ThemeChoice>,
    /// How large the grid tiles are drawn.
    pub grid_density: GridDensity,
    /// How much memory the caches may hold.
    pub memory_mode: MemoryMode,
    /// Whether videos start playing on their own once they are opened.
    pub autoplay_videos: bool,
    /// Whether videos start without sound.
    pub start_videos_muted: bool,
    /// Whether videos are decoded on the GPU when one is available.
    pub hardware_accel: bool,
    /// Whether the library folder is watched for changes.
    pub watch_folder: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            root_dir: None,
            share_lan: false,
            share_port: DEFAULT_SHARE_PORT,
            share_key: None,
            theme: None,
            grid_density: GridDensity::Normal,
            memory_mode: MemoryMode::Balanced,
            autoplay_videos: false,
            start_videos_muted: false,
            hardware_accel: true,
            watch_folder: true,
        }
    }
}

/// How large the grid tiles are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GridDensity {
    /// Smaller tiles, more photos at once.
    Compact,
    /// The default sizing.
    #[default]
    Normal,
    /// Larger tiles, fewer photos at once.
    Large,
}

impl GridDensity {
    /// Factor applied to the tile sizing of the timeline.
    pub const fn scale(self) -> f32 {
        match self {
            Self::Compact => 0.75,
            Self::Normal => 1.0,
            Self::Large => 1.35,
        }
    }
}

/// How much memory the caches may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryMode {
    /// Keep the caches small, for machines with little memory.
    Low,
    /// The default sizing.
    #[default]
    Balanced,
    /// Keep more thumbnails and previews around.
    High,
}

impl MemoryMode {
    /// Bytes of decoded grid thumbnails kept in memory.
    pub const fn grid_cache_bytes(self) -> usize {
        match self {
            Self::Low => 16 << 20,
            Self::Balanced => 64 << 20,
            Self::High => 192 << 20,
        }
    }

    /// How many decoded previews the viewer keeps around.
    pub const fn preview_entries(self) -> usize {
        match self {
            Self::Low => 4,
            Self::Balanced => 12,
            Self::High => 32,
        }
    }

    /// Bytes of decoded previews the viewer keeps around.
    pub const fn preview_bytes(self) -> usize {
        match self {
            Self::Low => 24 << 20,
            Self::Balanced => 64 << 20,
            Self::High => 192 << 20,
        }
    }
}

/// The colours picked in the window. Without a choice it follows the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    Dark,
    Light,
}

/// Version banner printed for `-V` / `--version`.
pub fn version_text() -> String {
    format!("{APP_NAME} {VERSION}")
}

/// Usage text printed for `-h` / `--help`.
pub fn help_text() -> String {
    format!(
        "\
{APP_NAME} {VERSION} - single-binary, folder-native photo and video gallery

USAGE:
    {APP_NAME} [OPTIONS] [DIR]

ARGS:
    [DIR]                 Library folder to serve (read-only)

OPTIONS:
        --dir <DIR>       Library folder to serve (same as positional DIR)
        --host <HOST>     Address to bind [env: DIASCOPE_HOST] [default: {DEFAULT_HOST}]
        --port <PORT>     Port to bind [env: DIASCOPE_PORT] [default: {DEFAULT_PORT}]
        --cache-dir <DIR> Where to keep the database and thumbnails
                          [env: DIASCOPE_CACHE_DIR]
        --no-watch        Do not watch the library for filesystem changes
        --open            Open the gallery in the default browser
        --serve           Run headless, without a desktop window
                          [env: DIASCOPE_SERVE]
        --share           Also serve the library on the local network
        --share-port <P>  Port for the LAN share listener
                          [default: {DEFAULT_SHARE_PORT}]
    -h, --help            Print this help
    -V, --version         Print version information

ENVIRONMENT:
    DIASCOPE_DIR         Default library folder [default: your Pictures folder]
    DIASCOPE_HOST        Default bind address
    DIASCOPE_PORT        Default bind port
    DIASCOPE_CACHE_DIR   Default cache directory
    DIASCOPE_SERVE       Run headless when set to 1/true
    DIASCOPE_SHARE_PORT  Default LAN share port

The library folder is treated as strictly read-only: Diascope never writes,
renames or deletes anything inside it.
"
    )
}

/// Parse a list of command line arguments.
///
/// `args` looks like `std::env::args()`, program name first.
pub fn parse_args<I, S>(args: I) -> Result<CliOutcome, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let argv: Vec<String> = args
        .into_iter()
        .skip(1)
        .map(|arg| arg.as_ref().to_owned())
        .collect();

    if argv.iter().any(|arg| arg == "-h" || arg == "--help") {
        return Ok(CliOutcome::PrintHelp(help_text()));
    }
    if argv.iter().any(|arg| arg == "-V" || arg == "--version") {
        return Ok(CliOutcome::PrintVersion(version_text()));
    }

    resolve(parse_flags(&argv)?, load_settings()).map(CliOutcome::Run)
}

#[derive(Default)]
struct CliArgs {
    dir: Option<PathBuf>,
    host: Option<String>,
    port: Option<u16>,
    cache_dir: Option<PathBuf>,
    share_port: Option<u16>,
    no_watch: bool,
    open_browser: bool,
    serve: bool,
    share: bool,
}

fn parse_flags(argv: &[String]) -> Result<CliArgs, String> {
    let mut args = CliArgs::default();

    let mut index = 0;
    while index < argv.len() {
        let raw = argv[index].clone();
        index += 1;

        let (flag, inline) = match raw.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (raw, None),
        };

        match flag.as_str() {
            "--dir" => {
                let value = next_value(argv, &mut index, "--dir", inline.as_deref())?;
                args.dir = Some(PathBuf::from(value));
            }
            "--host" => {
                let value = next_value(argv, &mut index, "--host", inline.as_deref())?;
                args.host = Some(value.trim().to_owned());
            }
            "--port" => {
                let value = next_value(argv, &mut index, "--port", inline.as_deref())?;
                args.port = Some(port_value("--port", &value)?);
            }
            "--cache-dir" => {
                let value = next_value(argv, &mut index, "--cache-dir", inline.as_deref())?;
                args.cache_dir = Some(PathBuf::from(value));
            }
            "--share-port" => {
                let value = next_value(argv, &mut index, "--share-port", inline.as_deref())?;
                args.share_port = Some(port_value("--share-port", &value)?);
            }
            "--no-watch" => args.no_watch = true,
            "--open" => args.open_browser = true,
            "--serve" => args.serve = true,
            "--share" => args.share = true,
            other if other.starts_with('-') && other != "-" => {
                return Err(format!("unknown option: {other}"));
            }
            positional => {
                if args.dir.is_some() {
                    return Err(format!("unexpected argument: {positional}"));
                }
                args.dir = Some(PathBuf::from(positional));
            }
        }
    }

    Ok(args)
}

fn port_value(name: &str, value: &str) -> Result<u16, String> {
    value
        .trim()
        .parse::<u16>()
        .map_err(|_| format!("invalid value for {name}: {value}"))
}

fn resolve(args: CliArgs, settings: AppSettings) -> Result<Config, String> {
    let (root_dir, root_fell_back) = match args.dir.or_else(|| env_path("DIASCOPE_DIR")) {
        Some(path) => (path, false),
        None => default_root_dir(&settings)?,
    };

    let host = args
        .host
        .or_else(|| env_string("DIASCOPE_HOST"))
        .unwrap_or_else(|| DEFAULT_HOST.to_owned());

    let env_port = env_string("DIASCOPE_PORT");
    let explicit_port = args.port.is_some() || env_port.is_some();
    let port = match args.port {
        Some(port) => port,
        None => match env_port {
            Some(raw) => raw
                .parse::<u16>()
                .map_err(|_| format!("invalid value for DIASCOPE_PORT: {raw}"))?,
            None => DEFAULT_PORT,
        },
    };

    let cache_base = args.cache_dir.or_else(|| env_path("DIASCOPE_CACHE_DIR"));
    let cache_dir = cache_dir_for_root_in(cache_base.as_deref(), &root_dir, true);

    let has_window = cfg!(all(
        feature = "desktop",
        any(target_os = "linux", target_os = "windows")
    ));
    let serve_only = args.serve || env_flag("DIASCOPE_SERVE") || !has_window;

    // Never auto-start a remembered share when the saved library folder was
    // missing and we silently fell back to Pictures or the working directory.
    let share_lan = args.share || (settings.share_lan && !serve_only && !root_fell_back);
    let preferred_share_port = args
        .share_port
        .or_else(|| env_port_number("DIASCOPE_SHARE_PORT"))
        .unwrap_or(settings.share_port);
    let share_port = if preferred_share_port == 0 {
        DEFAULT_SHARE_PORT
    } else {
        preferred_share_port
    };

    Ok(Config {
        root_dir,
        cache_dir,
        cache_base,
        host,
        port,
        watch: !args.no_watch && settings.watch_folder,
        open_browser: args.open_browser,
        serve_only,
        explicit_port,
        share_lan,
        share_port,
        share_key: settings.share_key,
    })
}

/// Create `path` (and its parents) and restrict it to the current user.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)) {
            Err(err) if err.kind() != io::ErrorKind::PermissionDenied => return Err(err),
            _ => {}
        }
    }
    Ok(())
}

/// Short, stable hash of a library root, used to keep per-library caches apart.
pub fn root_hash_prefix(root_dir: &Path) -> String {
    let canonical = std::fs::canonicalize(root_dir).unwrap_or_else(|_| root_dir.to_path_buf());
    let key = canonical.to_string_lossy().replace('\\', "/");

    short_hash(key.as_bytes())
}

pub(crate) fn short_hash(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(12);
    for byte in Sha256::digest(bytes).iter().take(6) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Cache directory for one library folder.
///
/// Every folder gets its own database and thumbnail directory, so switching
/// folders hot never mixes two libraries' indexes.
pub fn cache_dir_for_root(root: &Path) -> PathBuf {
    let base = dirs::cache_dir().unwrap_or_else(std::env::temp_dir);
    base.join(APP_NAME).join(root_hash_prefix(root))
}

/// Cache directory for one library folder, honouring an optional override from
/// `--cache-dir` / `DIASCOPE_CACHE_DIR`.
///
/// When `allow_flat` is true and an existing flat cache (`library.sqlite` directly
/// inside `base`) is present with no per-root folder yet, keep using that flat
/// folder so existing setups keep their index.
pub fn cache_dir_for_root_in(base: Option<&Path>, root: &Path, allow_flat: bool) -> PathBuf {
    match base {
        Some(override_dir) => {
            let per_root = override_dir.join(root_hash_prefix(root));
            if allow_flat && !per_root.exists() && override_dir.join("library.sqlite").exists() {
                override_dir.to_path_buf()
            } else {
                per_root
            }
        }
        None => cache_dir_for_root(root),
    }
}

/// Location of the persisted user favorites database.
///
/// Kept under the user data directory rather than the cache directory so
/// deleting the cache never erases favorites.
pub fn favorites_db_path() -> PathBuf {
    let base = dirs::data_dir()
        .or_else(dirs::config_dir)
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir);
    base.join(APP_NAME).join("favorites.sqlite")
}

/// Location of the persisted user settings file.
pub fn settings_path() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir);
    base.join(APP_NAME).join("config.json")
}

/// A damaged key must not cost the other settings.
fn key_or_none<'de, D: Deserializer<'de>>(saved: D) -> Result<Option<ShareKey>, D::Error> {
    let saved = serde_json::Value::deserialize(saved)?;
    Ok(serde_json::from_value(saved).unwrap_or_default())
}

enum SettingsRead {
    Ok(AppSettings),
    Missing,
    Damaged {
        recovered: AppSettings,
        reason: String,
    },
    Unreadable(io::Error),
}

fn read_settings_from(path: &Path) -> SettingsRead {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return SettingsRead::Missing,
        Err(err) => return SettingsRead::Unreadable(err),
    };
    match serde_json::from_slice::<AppSettings>(&bytes) {
        Ok(settings) => SettingsRead::Ok(settings),
        Err(err) => SettingsRead::Damaged {
            recovered: recover_settings(&bytes),
            reason: err.to_string(),
        },
    }
}

/// Recover every valid field from a JSON object when one field has an unknown
/// enum value or wrong type. Returns defaults if the file is not a JSON object.
fn recover_settings(bytes: &[u8]) -> AppSettings {
    fn take<T: serde::de::DeserializeOwned>(
        map: &serde_json::Map<String, serde_json::Value>,
        key: &str,
        slot: &mut T,
    ) {
        if let Some(value) = map.get(key)
            && let Ok(parsed) = serde_json::from_value(value.clone())
        {
            *slot = parsed;
        }
    }

    let mut settings = AppSettings::default();
    let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(bytes) else {
        return settings;
    };
    take(&map, "root_dir", &mut settings.root_dir);
    take(&map, "share_lan", &mut settings.share_lan);
    take(&map, "share_port", &mut settings.share_port);
    take(&map, "share_key", &mut settings.share_key);
    take(&map, "theme", &mut settings.theme);
    take(&map, "grid_density", &mut settings.grid_density);
    take(&map, "memory_mode", &mut settings.memory_mode);
    take(&map, "autoplay_videos", &mut settings.autoplay_videos);
    take(&map, "start_videos_muted", &mut settings.start_videos_muted);
    take(&map, "hardware_accel", &mut settings.hardware_accel);
    take(&map, "watch_folder", &mut settings.watch_folder);
    settings
}

fn load_settings_from(path: &Path) -> AppSettings {
    match read_settings_from(path) {
        SettingsRead::Ok(settings) => settings,
        SettingsRead::Missing => AppSettings::default(),
        SettingsRead::Damaged { recovered, reason } => {
            eprintln!("diascope: cannot parse {}: {reason}", path.display());
            recovered
        }
        SettingsRead::Unreadable(err) => {
            eprintln!("diascope: cannot read {}: {err}", path.display());
            AppSettings::default()
        }
    }
}

/// Load the persisted settings, falling back to defaults.
pub fn load_settings() -> AppSettings {
    load_settings_from(&settings_path())
}

fn save_settings_to(path: &Path, settings: &AppSettings) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }

    let json = serde_json::to_vec_pretty(settings).map_err(io::Error::other)?;
    let tmp = path.with_extension("json.tmp");

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(&tmp)?;
    io::Write::write_all(&mut file, &json)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Persist the settings atomically, readable only by the current user.
pub fn save_settings(settings: &AppSettings) -> io::Result<()> {
    save_settings_to(&settings_path(), settings)
}

fn update_settings_at(path: &Path, change: impl FnOnce(&mut AppSettings)) -> io::Result<()> {
    let mut settings = match read_settings_from(path) {
        SettingsRead::Ok(settings) => settings,
        SettingsRead::Missing => AppSettings::default(),
        SettingsRead::Damaged { recovered, reason } => {
            let backup = path.with_extension("json.bad");
            eprintln!(
                "diascope: cannot parse {}, moving aside to {}: {reason}",
                path.display(),
                backup.display()
            );
            std::fs::rename(path, &backup)?;
            recovered
        }
        SettingsRead::Unreadable(err) => return Err(err),
    };
    change(&mut settings);
    save_settings_to(path, &settings)
}

/// Whether the change could be saved.
pub async fn update_settings(change: impl FnOnce(&mut AppSettings) + Send + 'static) -> bool {
    static SAVING: Mutex<()> = Mutex::new(());
    let saved = tokio::task::spawn_blocking(move || {
        let _saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
        update_settings_at(&settings_path(), change)
    })
    .await;
    let saved = saved.unwrap_or_else(|err| Err(io::Error::other(err)));
    if let Err(err) = &saved {
        eprintln!("diascope: cannot save settings: {err}");
    }
    saved.is_ok()
}

fn next_value(
    argv: &[String],
    index: &mut usize,
    name: &str,
    inline: Option<&str>,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value.to_owned());
    }
    if *index < argv.len() {
        let value = argv[*index].clone();
        *index += 1;
        return Ok(value);
    }
    Err(format!("missing value for {name}"))
}

fn env_string(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn env_path(key: &str) -> Option<PathBuf> {
    env_string(key).map(PathBuf::from)
}

/// Parse an environment variable as a port number, ignoring invalid values.
fn env_port_number(key: &str) -> Option<u16> {
    env_string(key).and_then(|raw| raw.parse::<u16>().ok())
}

/// Whether a boolean environment variable is switched on.
fn env_flag(key: &str) -> bool {
    env_string(key).is_some_and(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Library folder used when nothing was named explicitly.
///
/// The folder chosen in the desktop app wins, then the user's Pictures folder,
/// then the current directory. The second tuple element is `true` when a saved
/// `root_dir` could not be used and a fallback was picked instead.
fn default_root_dir(settings: &AppSettings) -> Result<(PathBuf, bool), String> {
    if let Some(dir) = settings.root_dir.as_ref()
        && dir.is_dir()
    {
        return Ok((dir.clone(), false));
    }
    let fell_back = settings.root_dir.is_some();
    if let Some(dir) = dirs::picture_dir()
        && dir.is_dir()
    {
        return Ok((dir, fell_back));
    }
    std::env::current_dir()
        .map(|dir| (dir, fell_back))
        .map_err(|err| format!("cannot determine a library folder: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_positional_dir_and_flags() {
        let outcome = parse_args(["diascope", "/tmp/lib", "--port", "9001", "--no-watch"])
            .expect("args should parse");
        let CliOutcome::Run(config) = outcome else {
            panic!("expected a run outcome");
        };
        assert_eq!(config.root_dir, PathBuf::from("/tmp/lib"));
        assert_eq!(config.port, 9001);
        assert!(config.explicit_port);
        assert!(!config.watch);
        assert_eq!(config.host, DEFAULT_HOST);
    }

    #[test]
    fn parses_inline_values() {
        let outcome = parse_args(["diascope", "--dir=/tmp/lib", "--host=0.0.0.0", "--open"])
            .expect("args should parse");
        let CliOutcome::Run(config) = outcome else {
            panic!("expected a run outcome");
        };
        assert_eq!(config.root_dir, PathBuf::from("/tmp/lib"));
        assert_eq!(config.host, "0.0.0.0");
        assert!(config.open_browser);
    }

    #[test]
    fn rejects_unknown_flags() {
        assert!(parse_args(["diascope", "--nope"]).is_err());
        assert!(parse_args(["diascope", "--port"]).is_err());
        assert!(parse_args(["diascope", "--port", "abc"]).is_err());
    }

    #[test]
    fn help_and_version_win_over_other_arguments() {
        assert!(matches!(
            parse_args(["diascope", "--port", "abc", "--help"]),
            Ok(CliOutcome::PrintHelp(_))
        ));
        assert!(matches!(
            parse_args(["diascope", "--version"]),
            Ok(CliOutcome::PrintVersion(text)) if text == version_text()
        ));
    }

    #[test]
    fn root_hash_is_stable_and_short() {
        let hash = root_hash_prefix(Path::new("/tmp/library"));
        assert_eq!(hash.len(), 12);
        assert_eq!(hash, root_hash_prefix(Path::new("/tmp/library")));
    }

    #[test]
    fn default_port_is_the_expected_one() {
        assert_eq!(DEFAULT_PORT, 8420);
        assert_eq!(DEFAULT_SHARE_PORT, 8420);
    }

    #[test]
    fn per_root_cache_dirs_are_kept_apart() {
        let library = cache_dir_for_root(Path::new("/tmp/library"));
        let other = cache_dir_for_root(Path::new("/tmp/other"));
        assert_ne!(library, other);
        assert!(library.ends_with(root_hash_prefix(Path::new("/tmp/library"))));
    }

    #[test]
    fn serve_flag_implies_headless_mode() {
        let outcome =
            parse_args(["diascope", "--dir", "/tmp/lib", "--serve"]).expect("args should parse");
        let CliOutcome::Run(config) = outcome else {
            panic!("expected a run outcome");
        };
        assert!(config.serve_only);
        assert!(!config.explicit_port);
    }

    #[test]
    fn share_flags_are_parsed() {
        let args = [
            "diascope",
            "--dir",
            "/tmp/lib",
            "--share",
            "--share-port=8500",
        ];
        let outcome = parse_args(args).expect("args should parse");
        let CliOutcome::Run(config) = outcome else {
            panic!("expected a run outcome");
        };
        assert!(config.share_lan);
        assert_eq!(config.share_port, 8500);
    }

    #[test]
    fn the_program_name_is_never_taken_for_the_library() {
        let current_dir = std::env::current_dir().expect("current folder");
        let program = current_dir.display().to_string();
        let outcome = parse_args([program.as_str(), "/tmp/lib"]).expect("args should parse");
        let CliOutcome::Run(config) = outcome else {
            panic!("expected a run outcome");
        };
        assert_eq!(config.root_dir, PathBuf::from("/tmp/lib"));
    }

    #[test]
    fn the_share_switch_of_the_app_does_not_open_a_headless_server() {
        let settings = AppSettings {
            root_dir: Some(std::env::temp_dir()),
            share_lan: true,
            ..AppSettings::default()
        };
        let headless = CliArgs {
            serve: true,
            ..CliArgs::default()
        };
        let config = resolve(headless, settings).expect("config");
        assert!(!config.share_lan);
    }

    #[test]
    fn a_damaged_share_key_does_not_cost_the_other_settings() {
        for key in ["{}", "\"abc\"", "null", "{\"token\": 1}"] {
            let saved = format!("{{\"share_port\": 9000, \"share_key\": {key}}}");
            let settings: AppSettings = serde_json::from_str(&saved).expect(key);
            assert_eq!((settings.share_port, settings.share_key), (9000, None));
        }
    }

    #[test]
    fn an_older_settings_file_keeps_the_new_defaults() {
        let settings: AppSettings =
            serde_json::from_str("{\"share_port\": 8420}").expect("older settings should load");
        assert_eq!(settings.share_port, 8420);
        assert_eq!(settings.grid_density, GridDensity::Normal);
        assert_eq!(settings.memory_mode, MemoryMode::Balanced);
        assert!(settings.hardware_accel);
        assert!(settings.watch_folder);
        assert!(!settings.autoplay_videos);
        assert!(!settings.start_videos_muted);
    }

    #[test]
    fn missing_saved_folder_does_not_auto_start_saved_share() {
        let missing = std::env::temp_dir().join("diascope-missing-saved-folder-xyz");
        let settings = AppSettings {
            root_dir: Some(missing.clone()),
            share_lan: true,
            ..AppSettings::default()
        };
        let config = resolve(CliArgs::default(), settings.clone()).expect("config");
        assert_ne!(config.root_dir, missing);
        assert!(
            !config.share_lan,
            "fallback folder must not inherit saved share_lan"
        );

        let explicit = CliArgs {
            share: true,
            ..CliArgs::default()
        };
        let config = resolve(explicit, settings).expect("config");
        assert!(config.share_lan, "explicit --share still starts sharing");
    }

    #[test]
    fn cache_override_uses_per_root_dirs_and_recognises_flat_cache() {
        let base = std::env::temp_dir().join(format!("diascope-cache-base-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("create base");

        let a = Path::new("/tmp/library-a");
        let b = Path::new("/tmp/library-b");
        let dir_a = cache_dir_for_root_in(Some(&base), a, true);
        let dir_b = cache_dir_for_root_in(Some(&base), b, false);
        assert_eq!(dir_a, base.join(root_hash_prefix(a)));
        assert_eq!(dir_b, base.join(root_hash_prefix(b)));
        assert_ne!(dir_a, dir_b);

        // Existing flat cache is honoured on startup when no per-root dir exists yet.
        std::fs::write(base.join("library.sqlite"), b"").expect("flat marker");
        assert_eq!(cache_dir_for_root_in(Some(&base), a, true), base);
        assert_eq!(
            cache_dir_for_root_in(Some(&base), b, false),
            base.join(root_hash_prefix(b))
        );
        std::fs::create_dir_all(&dir_b).expect("create per-root dir for b");
        assert_eq!(cache_dir_for_root_in(Some(&base), b, true), dir_b);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn damaged_settings_are_backed_up_and_valid_fields_recovered() {
        let dir = std::env::temp_dir().join(format!("diascope-cfg-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");

        // Syntax error: moved aside to config.json.bad before saving.
        let path = dir.join("config.json");
        let bad_syntax = b"{ \"share_port\": 9001, ";
        std::fs::write(&path, bad_syntax).expect("write broken json");
        update_settings_at(&path, |s| s.share_port = 9100).expect("update");
        assert_eq!(
            std::fs::read(dir.join("config.json.bad")).expect("backup"),
            bad_syntax
        );
        assert_eq!(load_settings_from(&path).share_port, 9100);

        // Valid JSON with one bad enum value: valid fields survive.
        let bad_field = br#"{"share_port": 9200, "theme": "neon", "hardware_accel": false}"#;
        std::fs::write(&path, bad_field).expect("write bad field json");
        let loaded = load_settings_from(&path);
        assert_eq!(loaded.share_port, 9200);
        assert_eq!(loaded.theme, None);
        assert!(!loaded.hardware_accel);

        update_settings_at(&path, |s| s.autoplay_videos = true).expect("update");
        assert_eq!(
            std::fs::read(dir.join("config.json.bad")).expect("backup"),
            bad_field
        );
        let saved = load_settings_from(&path);
        assert_eq!(saved.share_port, 9200);
        assert!(!saved.hardware_accel);
        assert!(saved.autoplay_videos);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
