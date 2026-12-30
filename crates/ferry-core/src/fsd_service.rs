//! fsd as a service, for Settings > Search: finding the fsd program, the settings Ferry gives
//! it, and fsd's own `install-service` and `uninstall-service`, which register it with launchd
//! (a LaunchAgent), systemd (a user unit) or Windows' service manager (for the whole PC).
//!
//! Ferry only changes a service it installed, one started with its own config file. An fsd the
//! user set up themselves is left as it is, and searched when it's running.

use crate::platform::{app_path, fsd_dir};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug)]
pub struct FsdStatus {
    /// The fsd program found, an app path.
    pub exe: Option<String>,
    /// Where fsd is registered as a service, when it is.
    pub service: Option<String>,
    /// Whether that service is Ferry's: started with `config`.
    pub ours: bool,
    /// Ferry's settings for fsd, an app path.
    pub config: String,
    /// "off" (not answering), "indexing", "ready", "asking" (from `status_here`, before fsd is
    /// asked), or "unknown" in a build without fsd searches.
    pub state: &'static str,
    /// The folders fsd indexes (app paths), and how many files and folders it has.
    pub roots: Vec<String>,
    pub entries: u64,
    /// Why fsd's answer couldn't be read.
    pub problem: Option<String>,
    /// The fsd answering, when it says.
    pub daemon: Option<FsdDaemon>,
    /// What looks wrong with Ferry's service, in plain words: another fsd answering in its
    /// place, or the service manager running another registration under its name.
    pub warnings: Vec<String>,
    /// fsd's log folder, an app path: the running fsd's, else the one its settings name.
    pub logs: Option<String>,
}

/// The fsd answering, as it says (`fs info`).
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct FsdDaemon {
    pub pid: u32,
    pub version: String,
    /// The settings file it started with, an app path.
    pub config: String,
    /// When it started, Unix seconds.
    pub started_secs: u64,
    /// Started for every user of the computer, not only this one.
    pub system_service: bool,
    pub extensions: Vec<String>,
    /// Extensions it found and didn't load, and why.
    pub extension_problems: Vec<String>,
    /// macOS: whether it has Full Disk Access now; None elsewhere or when it can't tell.
    pub full_disk_access: Option<bool>,
    /// Folders it leaves out until it's restarted, as it had no access when it started (app
    /// paths).
    pub kept_out: Vec<String>,
}

/// Where the fsd answering keeps its memory, as it says (`fs memory`).
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct FsdMemory {
    /// What the system counts against the process now, and the most since it started, in
    /// bytes; 0 when the system doesn't tell.
    pub process_bytes: u64,
    pub peak_bytes: u64,
    /// The store that answers: "memory".
    pub store: String,
    /// Files and folders indexed, and removed ones still holding room until it's compacted.
    pub entries: u64,
    pub dead_entries: u64,
    /// The memory store's parts: name, bytes in use and bytes held.
    pub parts: Vec<(String, u64, u64)>,
    /// Files whose words it has read, for finding text in them.
    pub fulltext_docs: u64,
}

/// Where the fsd answering keeps its memory. None when it isn't running (or in a build without
/// fsd searches).
pub fn memory() -> Result<Option<FsdMemory>, String> {
    #[cfg(feature = "fsd")]
    {
        Ok(crate::fsd::memory()?.map(|m| FsdMemory {
            process_bytes: m.process_bytes,
            peak_bytes: m.peak_bytes,
            store: m.store,
            entries: m.entries,
            dead_entries: m.dead_entries,
            parts: m
                .parts
                .into_iter()
                .map(|p| (p.name, p.used_bytes, p.held_bytes))
                .collect(),
            fulltext_docs: m.fulltext_docs,
        }))
    }
    #[cfg(not(feature = "fsd"))]
    Ok(None)
}

/// How long fsd has run, as "3h 2m".
pub fn running_for(started_secs: u64, now_secs: u64) -> String {
    let s = now_secs.saturating_sub(started_secs);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d {}h", s / 86400, s % 86400 / 3600),
    }
}

/// What fsd is called on this system.
fn exe_name() -> String {
    format!("fsd{}", std::env::consts::EXE_SUFFIX)
}

/// What the fsd the app carries is called. `scripts/ferry.sh build` builds it into libs/fsd and
/// puts it next to the app's program as ferry-fsd (in Contents/MacOS on macOS).
fn bundled_name() -> String {
    format!("ferry-fsd{}", std::env::consts::EXE_SUFFIX)
}

/// The fsd the app carries first, then one installed on the computer. Apps started from the
/// Finder (or a desktop menu) don't get the shell's PATH, so look where cargo and package
/// managers put programs too.
fn fsd_exe() -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let here = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    let mut found = Vec::new();
    if let Some(d) = &here {
        found.push(d.join(bundled_name()));
        found.push(d.join("ferry-fsd").join(exe_name()));
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    // target/<profile> when run from the workspace. A development build run from a bundle in
    // target/<profile> (<name>.app/Contents/MacOS) looks beside that .app too (an installed
    // app's folder is Applications).
    let dev = here
        .as_deref()
        .filter(|d| cfg!(debug_assertions) && d.ends_with("Contents/MacOS"))
        .and_then(|d| d.ancestors().nth(3))
        .map(Path::to_path_buf);
    dirs.extend(here);
    dirs.extend(dev);
    // For a debug build run from the source tree: the workspace's own debug fsd (cargo build -p
    // fs-daemon, or scripts/ferry.sh run --rebuild-fsd), the newest when someone works on fsd,
    // then the one scripts/ferry.sh build builds.
    #[cfg(debug_assertions)]
    {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().unwrap_or(root);
        dirs.push(root.join("target/debug"));
        dirs.push(root.join("libs/fsd/bin"));
    }
    dirs.push(home.join(".cargo").join("bin"));
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    } else if !cfg!(windows) {
        dirs.push(home.join(".local").join("bin"));
        dirs.extend(["/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    let exe = exe_name();
    found.extend(dirs.into_iter().map(|d| d.join(&exe)));
    // Last, the copy the service runs (`lasting_exe`): installing again copies a newer build
    // over it, so one found anywhere else comes first.
    found.push(fsd_dir().join(bundled_name()));
    found.into_iter().find(|p| p.is_file())
}

fn config_path() -> PathBuf {
    fsd_dir().join("config.toml")
}

/// fsd as the service manager has it: the text of its registration, and where that is.
struct Registered {
    text: String,
    place: String,
    /// For this user only (a LaunchAgent or a user unit), the kind Ferry installs. On Windows
    /// every service is the whole PC's, and Ferry installs that kind.
    user: bool,
}

/// Where fsd's registration can be: for this user first, then for the whole computer
/// (`--system`). `install-service` names it fs.daemon now; the other names are its own from
/// before and `ferry.sh install fs`'s, which installing again replaces.
#[cfg(not(windows))]
fn service_files() -> Vec<(PathBuf, bool)> {
    let home = dirs::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        named(
            &["fs.daemon.plist", "fs.fsd.plist", "com.fs.daemon.plist"],
            &home.join("Library/LaunchAgents"),
            Path::new("/Library/LaunchDaemons"),
        )
    } else {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        named(
            &["fs.daemon.service", "fsd.service", "fs.service"],
            &config.join("systemd/user"),
            Path::new("/etc/systemd/system"),
        )
    }
}

/// Each of `names` in the user's folder, then in the computer's.
#[cfg(not(windows))]
fn named(names: &[&str], user: &Path, system: &Path) -> Vec<(PathBuf, bool)> {
    [(user, true), (system, false)]
        .iter()
        .flat_map(|(dir, user)| names.iter().map(|n| (dir.join(n), *user)))
        .collect()
}

#[cfg(not(windows))]
fn registered() -> Option<Registered> {
    service_files().into_iter().find_map(|(file, user)| {
        let text = std::fs::read_to_string(&file).ok()?;
        // Another program's could have a name as plain as fs.service.
        if !text.contains("fsd") {
            return None;
        }
        Some(Registered {
            text,
            place: app_path(&file),
            user,
        })
    })
}

#[cfg(windows)]
fn registered() -> Option<Registered> {
    let out = crate::platform::command("sc.exe")
        .args(["qc", "FsDaemon"])
        .output()
        .ok()?;
    out.status.success().then(|| Registered {
        text: String::from_utf8_lossy(&out.stdout).into_owned(),
        place: "Ferry Service (FsDaemon)".into(),
        user: true,
    })
}

/// Whether the service is Ferry's: started with Ferry's config file, in the way Ferry installs.
fn ours(r: &Registered) -> bool {
    let config = config_path();
    // fsd registers the config's full path, so compare with that.
    let config = config.canonicalize().unwrap_or(config);
    let config = config.to_string_lossy();
    let config = config.strip_prefix(r"\\?\").unwrap_or(&config);
    let found = if cfg!(windows) {
        r.text.to_lowercase().contains(&config.to_lowercase())
    } else {
        r.text.contains(config)
    };
    r.user && found
}

/// A TOML string: in quotes, with what TOML escapes escaped.
fn toml_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What fsd leaves out unless told otherwise: version control, the system's caches and the
/// Trash, and what builds and package managers of common languages make, which is many files
/// nobody looks for by name.
const USUAL_SKIP: &[&str] = &[
    "**/.git/**",
    "**/.hg/**",
    "**/.svn/**",
    "**/.DS_Store",
    "**/.Trash/**",
    "**/Library/Caches/**",
    "**/AppData/Local/Temp/**",
    // Rust, Maven, sbt
    "**/target/**",
    // JavaScript and TypeScript
    "**/node_modules/**",
    "**/.next/**",
    "**/.nuxt/**",
    "**/.svelte-kit/**",
    "**/.parcel-cache/**",
    "**/.turbo/**",
    // Python
    "**/__pycache__/**",
    "**/.venv/**",
    "**/.tox/**",
    "**/.mypy_cache/**",
    "**/.pytest_cache/**",
    "**/.ruff_cache/**",
    // Gradle, Android, Flutter, CMake and others
    "**/build/**",
    "**/.gradle/**",
    "**/.dart_tool/**",
    "**/CMakeFiles/**",
    // .NET
    "**/obj/**",
    // Swift and Xcode
    "**/.build/**",
    "**/DerivedData/**",
    // Elixir, Haskell, Zig
    "**/_build/**",
    "**/.stack-work/**",
    "**/dist-newstyle/**",
    "**/.zig-cache/**",
    "**/zig-out/**",
    // Terraform
    "**/.terraform/**",
    // Toolchains and package stores: thousands of files each, kept by tools, changed by updates.
    "**/.rustup/toolchains/**",
    "**/.cargo/registry/**",
    "**/.pub-cache/**",
    "**/.dartServer/**",
    "**/.bun/install/**",
    "**/.pnpm-store/**",
    "**/.vscode/extensions/**",
    "**/Library/pnpm/**",
    "**/AppData/Local/pnpm/**",
    "**/Library/Android/sdk/**",
    "**/AppData/Local/Android/Sdk/**",
];

/// On a Mac, also the system's own files and developer tools, which a watch path of `/` reaches:
/// half of a whole disk's 3.7 million entries, kept in memory by fsd, and the temporary files
/// and system databases whose churn kept it busy.
#[cfg(target_os = "macos")]
const MAC_SKIP: &[&str] = &[
    "/System/Library/**",
    "/System/iOSSupport/**",
    "/System/Volumes/Preboot/**",
    // A copy of the system volume that software updates mount and unmount: 450,000
    // entries walked, held and dropped again each time.
    "/System/Volumes/Update/**",
    "/System/Volumes/VM/**",
    "/Library/Developer/**",
    "/Applications/Xcode*.app/**",
    "/opt/homebrew/**",
    "/usr/local/**",
    "/private/var/folders/**",
    // The system's own databases, which change all day and night: Spotlight's index, Biome,
    // Siri's and Apple Intelligence's stores, and /private/var/db. Each change made fsd save its
    // whole index again.
    "**/Library/Metadata/CoreSpotlight/**",
    "**/Library/Biome/**",
    "**/Library/DuetExpertCenter/**",
    "**/Library/IntelligencePlatform/**",
    "/private/var/db/**",
];

/// What fsd leaves out unless told otherwise, on this system (`USUAL_SKIP`, and `MAC_SKIP` on a
/// Mac).
fn usual_skip() -> Vec<&'static str> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut skip = USUAL_SKIP.to_vec();
    #[cfg(target_os = "macos")]
    skip.extend_from_slice(MAC_SKIP);
    skip
}

/// Ferry's settings for fsd: `roots` (`usual_roots`), by name only (no file contents until Settings >
/// Search turns on reading text, nothing inside zips), over the local socket or pipe and fsd's HTTP API
/// (on this computer only, `127.0.0.1:7700`), without gRPC.
fn config_text(roots: &[PathBuf], dir: &Path) -> String {
    let path = |p: &Path| toml_str(&p.to_string_lossy());
    format!(
        "# fsd's settings, written by Ferry for its fsd service (Settings > Search).\n\
         # After changing them, install the service again there to restart fsd with them.\n\
         \n\
         watch_paths = [{roots}]\n\
         data_dir = {data}\n\
         log_dir = {logs}\n\
         # Ferry's script rules run in fsd as its extension (ferry-rules).\n\
         extensions_dir = {extensions}\n\
         \n\
         [exclusions]\n\
         path_patterns = [\n{skip}]\n\
         \n\
         # Ferry searches by name, so fsd doesn't look inside zips.\n\
         [archive_index]\n\
         enabled = false\n\
         \n\
         # Every disk is indexed, this computer's own and each one connected.\n\
         [disks]\n\
         watch_new = true\n\
         index_all = true\n\
         \n\
         # A disk's own change log follows it whole where there is one (Windows' USN\n\
         # journal, macOS' FSEvents, Linux's fanotify); elsewhere these folders are\n\
         # followed as they change and the rest is checked every 15 minutes.\n\
         [watcher]\n\
         live_folders = [{live}]\n\
         \n\
         # Ferry asks over the local socket (a named pipe on Windows); the HTTP API is\n\
         # for other programs on this computer.\n\
         [api]\n\
         rest_enabled = true\n\
         grpc_enabled = false\n\
         {rules}",
        roots = roots.iter().map(|r| path(r)).collect::<Vec<_>>().join(", "),
        skip = usual_skip()
            .iter()
            .map(|p| format!("    {},\n", toml_str(p)))
            .collect::<String>(),
        live = dirs::home_dir().map(|h| path(&h)).unwrap_or_default(),
        data = path(&dir.join("index")),
        logs = path(&dir.join("logs")),
        extensions = path(&extensions_dir(dir)),
        rules = RULES_SECTION,
    )
}

/// fsd's `[extensions.rules]`, for Ferry's script rules.
const RULES_SECTION: &str = "\n\
    # Ferry's script rules: the user's (Settings > Scripts) where fsd runs as\n\
    # them; run for the whole computer, the scripts in these folders instead, each\n\
    # only while nobody but an administrator may change it.\n\
    [extensions.rules]\n\
    scripts = []\n";

/// Where Ferry's fsd finds its extensions. fsd runs only what an administrator or its own user
/// put there: on Windows, beside the installed fsd in Program Files (the build lays the rules'
/// out there); elsewhere a folder with its data, as the app's folder may be changed by others
/// (/Applications is the admin group's), into which installing copies them.
fn extensions_dir(dir: &Path) -> PathBuf {
    if cfg!(windows)
        && let Some(d) = fsd_exe()
            .and_then(|e| e.parent().map(|p| p.join("extensions")))
            .filter(|d| d.is_dir())
    {
        return d;
    }
    dir.join("extensions")
}

/// Puts the rules' extension (`ferry-rules`, beside the app) where fsd looks: a copy in
/// `extensions_dir` with its manifest, unless it's the same already. On Windows the build put it
/// there. Without `ferry-rules` (a plain `cargo build` of ferry-core), fsd runs no rules.
fn put_rules_extension(extensions: &Path) -> Result<(), String> {
    if cfg!(windows) {
        return Ok(());
    }
    let Some(program) = crate::scripts::rules::helper() else {
        return Ok(());
    };
    let dir = extensions.join(crate::scripts::service::NAME);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    let name = program
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let to = dir.join(&name);
    let cant = |e: std::io::Error| format!("Can't copy ferry-rules to {}: {e}", dir.display());
    if !(to.is_file() && crate::transfer::same_files(&program, &to).map_err(cant)?) {
        // Into a new file and then over the old one, which fsd may be running.
        let new = to.with_extension("new");
        std::fs::copy(&program, &new)
            .and_then(|_| std::fs::rename(&new, &to))
            .map_err(cant)?;
    }
    let manifest = format!(
        "# Written by Ferry when it installs Ferry Service.\n\
         name = {}\nversion = {}\nprotocol = {}\nexecutable = {}\n",
        toml_str(crate::scripts::service::NAME),
        toml_str(env!("CARGO_PKG_VERSION")),
        fs_protocol::extension::EXTENSION_PROTOCOL_VERSION,
        toml_str(&name),
    );
    let file = dir.join("extension.toml");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(manifest.as_str()) {
        std::fs::write(&file, manifest)
            .map_err(|e| format!("Can't write {}: {e}", file.display()))?;
    }
    Ok(())
}

/// Ferry's settings for fsd from before the rules ran in it get its extensions: the folder and
/// `[extensions.rules]`, kept as they are otherwise.
fn add_extensions(config: &Path) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(config) else {
        return Ok(());
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("Can't read {}: {e}", config.display()))?;
    let mut changed = false;
    if !doc.contains_key("extensions_dir") {
        let at = extensions_dir(&fsd_dir());
        doc["extensions_dir"] = toml_edit::value(at.to_string_lossy().into_owned());
        changed = true;
    }
    let has_rules = doc
        .get("extensions")
        .and_then(|e| e.get(crate::scripts::service::NAME))
        .is_some();
    let mut out = doc.to_string();
    if !has_rules {
        out.push_str(RULES_SECTION);
        changed = true;
    }
    if !changed {
        return Ok(());
    }
    std::fs::write(config, out).map_err(|e| format!("Can't write {}: {e}", config.display()))
}

/// What fsd indexes until the user picks: on Windows every drive of the PC's own
/// (`fixed_drives`; the service runs for the whole PC), elsewhere the home folder.
fn usual_roots() -> Result<Vec<PathBuf>, String> {
    let drives = crate::platform::fixed_drives();
    if !drives.is_empty() {
        return Ok(drives);
    }
    let home = dirs::home_dir().ok_or("Can't tell where your home folder is.")?;
    Ok(vec![home])
}

/// Writes Ferry's settings for fsd, unless they're there already: the user may have changed
/// them.
fn write_config(config: &Path) -> Result<(), String> {
    if config.exists() {
        return Ok(());
    }
    let roots = usual_roots()?;
    let dir = fsd_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    std::fs::write(config, config_text(&roots, &dir))
        .map_err(|e| format!("Can't write {}: {e}", config.display()))
}

/// `plain`, as a sentence of its own: with a full stop at its end.
fn said(e: String) -> String {
    let p = plain(e);
    if p.ends_with(['.', '!', '?']) {
        p
    } else {
        format!("{p}.")
    }
}

/// The last thing fsd said, without the name of its command in front.
fn plain(said: String) -> String {
    let last = said.lines().last().unwrap_or_default().trim();
    last.split_once(": ")
        .filter(|(cmd, _)| cmd.ends_with("-service"))
        .map_or(last, |(_, rest)| rest)
        .to_string()
}

/// The settings of fsd's that Settings > Search changes. The rest of the file stays as it is.
#[derive(Serialize, serde::Deserialize, Debug, PartialEq, Clone)]
pub struct FsdSettings {
    /// The folders it indexes (`watch_paths`), app paths.
    pub folders: Vec<String>,
    /// Patterns of paths it leaves out (`exclusions.path_patterns`).
    pub skip: Vec<String>,
    /// Whether it leaves out hidden files and folders (`exclusions.exclude_hidden`).
    pub hidden: bool,
    /// Whether it reads the text of text files, for finding the words in them
    /// (`content.extension_limits` not empty).
    #[serde(default)]
    pub text: bool,
    /// Everything file lists (.efu) whose files it finds too, though they aren't here:
    /// catalogues of other drives and computers (`file_lists.paths`), app paths.
    #[serde(default)]
    pub lists: Vec<String>,
    /// Whether it tidies its index by itself, once a day (`store.tidy_interval_hours`).
    #[serde(default)]
    pub tidy: bool,
    /// Whether it indexes the whole startup disk (`disks.index_all`).
    #[serde(default)]
    pub disks: bool,
    /// Whether it indexes each other disk the first time it's connected (`disks.watch_new`,
    /// which goes by `index_all` in a file that doesn't say).
    #[serde(default)]
    pub new_disks: bool,
    /// Whether the files of an external disk inside one of `folders` stay in the index while
    /// it's unplugged (`disks.keep_unplugged`, on unless the file says otherwise).
    #[serde(default = "yes")]
    pub keep_unplugged: bool,
    /// A folder of web pages its HTTP API serves (`api.web_dir`), an app path.
    #[serde(default)]
    pub web_dir: Option<String>,
    /// Where the pages are, `http://127.0.0.1:7700/`, from the API's address and port. Read
    /// only: saving doesn't change it.
    #[serde(default)]
    pub web_address: String,
    /// Its HTTP API: whether it runs, its port, who may reach it, how they sign in.
    #[serde(default)]
    pub http: FsdHttp,
    /// The name of fsd's own user (`api.http_user`), when it has one with a password. Read
    /// only: `set_account` and `remove_account` change it.
    #[serde(default)]
    pub http_user: Option<String>,
}

/// fsd's HTTP API, as Settings > Search shows it.
#[derive(Serialize, serde::Deserialize, Debug, PartialEq, Eq, Clone, Copy)]
pub struct FsdHttp {
    /// `api.rest_enabled`.
    pub on: bool,
    /// `api.rest_port`.
    pub port: u16,
    /// Listening on every network the computer is on (`api.rest_bind` other than loopback),
    /// not this computer alone.
    pub network: bool,
    /// Every call needs signing in, reading files too (`api.auth_mode = "all"`, fsd's default),
    /// not only those that change them.
    pub sign_in_for_all: bool,
    /// This computer's user names and passwords are taken, from this computer alone
    /// (`api.os_login`).
    #[serde(default)]
    pub os_login: bool,
    /// A token is set (`api.auth_token_hash`). Read only: `new_token` and `remove_token` change
    /// it.
    #[serde(default)]
    pub token: bool,
    /// Files' contents are handed out (`api.downloads`), not only their names and thumbnails.
    #[serde(default = "yes")]
    pub downloads: bool,
}

fn yes() -> bool {
    true
}

impl Default for FsdHttp {
    fn default() -> Self {
        FsdHttp {
            on: true,
            port: 7700,
            network: false,
            sign_in_for_all: true,
            os_login: false,
            token: false,
            downloads: true,
        }
    }
}

/// The HTTP API's settings in `api`, fsd's defaults where they aren't given.
fn http_in(api: Option<&toml_edit::Item>) -> FsdHttp {
    let get = |k: &str| api.and_then(|a| a.get(k));
    let usual = FsdHttp::default();
    FsdHttp {
        on: get("rest_enabled")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(usual.on),
        port: get("rest_port")
            .and_then(toml_edit::Item::as_integer)
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(usual.port),
        network: get("rest_bind")
            .and_then(toml_edit::Item::as_str)
            .and_then(|a| a.parse::<std::net::IpAddr>().ok())
            .is_some_and(|a| !a.is_loopback()),
        sign_in_for_all: get("auth_mode").and_then(toml_edit::Item::as_str) != Some("writes"),
        os_login: get("os_login")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(usual.os_login),
        token: get("auth_token_hash")
            .and_then(toml_edit::Item::as_str)
            .is_some_and(|h| !h.is_empty()),
        downloads: get("downloads")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(usual.downloads),
    }
}

/// Hours between the tidies fsd makes by itself when Ferry turns them on.
const TIDY_HOURS: i64 = 24;

/// The files whose text fsd reads when told to (Find the words inside text files), and how much
/// of each: text and code people write, by extension. Others aren't read, so a home folder of
/// photos and builds costs little.
const TEXT_LIMITS: &[(&str, i64)] = &[
    ("txt", 131072),
    ("md", 131072),
    ("markdown", 131072),
    ("org", 131072),
    ("rst", 131072),
    ("tex", 131072),
    ("csv", 65536),
    ("log", 65536),
    ("rs", 524288),
    ("py", 524288),
    ("go", 524288),
    ("swift", 524288),
    ("c", 524288),
    ("h", 524288),
    ("cpp", 524288),
    ("hpp", 524288),
    ("java", 524288),
    ("kt", 524288),
    ("cs", 524288),
    ("rb", 262144),
    ("php", 262144),
    ("lua", 262144),
    ("sh", 65536),
    ("js", 262144),
    ("ts", 262144),
    ("tsx", 262144),
    ("jsx", 262144),
    ("css", 131072),
    ("html", 131072),
    ("xml", 65536),
    ("json", 65536),
    ("toml", 65536),
    ("yaml", 65536),
    ("yml", 65536),
    ("sql", 131072),
];

#[derive(Serialize, Debug)]
pub struct FsdShown {
    pub settings: FsdSettings,
    /// The patterns fsd's settings start with, for putting back ones taken out.
    pub usual: Vec<&'static str>,
}

#[derive(Serialize, Debug)]
pub struct FsdSaved {
    pub settings: FsdSettings,
    /// What happened to them: whether fsd follows them now.
    pub note: String,
}

/// Ferry's settings file for fsd as it is, or as Install would write it.
fn config_now() -> Result<String, String> {
    let config = config_path();
    match std::fs::read_to_string(&config) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(config_text(&usual_roots()?, &fsd_dir()))
        }
        Err(e) => Err(format!("Can't read {}: {e}", config.display())),
    }
}

fn parse(text: &str) -> Result<toml_edit::DocumentMut, String> {
    text.parse()
        .map_err(|e| format!("Ferry Service's settings file has a mistake: {e}"))
}

fn settings_in(text: &str) -> Result<FsdSettings, String> {
    use toml_edit::Item;
    let doc = parse(text)?;
    let strings = |item: Option<&Item>| -> Vec<String> {
        item.and_then(Item::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let ex = doc.get("exclusions");
    let api = doc.get("api");
    let disk_key = |k: &str| {
        doc.get("disks")
            .and_then(|d| d.get(k))
            .and_then(Item::as_bool)
    };
    Ok(FsdSettings {
        folders: strings(doc.get("watch_paths"))
            .iter()
            .map(|p| app_path(Path::new(p)))
            .collect(),
        skip: strings(ex.and_then(|e| e.get("path_patterns"))),
        hidden: ex
            .and_then(|e| e.get("exclude_hidden"))
            .and_then(Item::as_bool)
            .unwrap_or(false),
        text: doc
            .get("content")
            .and_then(|c| c.get("extension_limits"))
            .and_then(Item::as_table_like)
            .is_some_and(|t| t.iter().any(|(_, v)| v.as_integer().is_some_and(|n| n > 0))),
        lists: strings(doc.get("file_lists").and_then(|l| l.get("paths")))
            .iter()
            .map(|p| app_path(Path::new(p)))
            .collect(),
        tidy: doc
            .get("store")
            .and_then(|s| s.get("tidy_interval_hours"))
            .and_then(Item::as_integer)
            .is_some_and(|h| h > 0),
        disks: disk_key("index_all").unwrap_or(false),
        new_disks: disk_key("watch_new")
            .or_else(|| disk_key("index_all"))
            .unwrap_or(false),
        keep_unplugged: doc
            .get("disks")
            .and_then(|d| d.get("keep_unplugged"))
            .and_then(Item::as_bool)
            .unwrap_or(true),
        web_dir: api
            .and_then(|a| a.get("web_dir"))
            .and_then(Item::as_str)
            .map(|p| app_path(Path::new(p))),
        web_address: web_address(api),
        http: http_in(api),
        http_user: account_in(api),
    })
}

/// Where fsd's HTTP API answers, as a browser is given it: its address (`api.rest_bind`; a
/// wildcard one means this computer too) and port (`api.rest_port`), else fsd's own defaults.
fn web_address(api: Option<&toml_edit::Item>) -> String {
    let get = |k: &str| api.and_then(|a| a.get(k));
    let host = get("rest_bind")
        .and_then(toml_edit::Item::as_str)
        .unwrap_or("127.0.0.1");
    let host = match host {
        "0.0.0.0" | "::" => "127.0.0.1",
        h if h.contains(':') => return format!("http://[{h}]:{}/", port(get("rest_port"))),
        h => h,
    };
    format!("http://{host}:{}/", port(get("rest_port")))
}

fn port(item: Option<&toml_edit::Item>) -> i64 {
    item.and_then(toml_edit::Item::as_integer).unwrap_or(7700)
}

/// A TOML list with one item a line, as people write them.
fn listed(items: &[String]) -> toml_edit::Array {
    let mut a: toml_edit::Array = items.iter().map(String::as_str).collect();
    if !a.is_empty() {
        a.iter_mut()
            .for_each(|v| v.decor_mut().set_prefix("\n    "));
        a.set_trailing_comma(true);
        a.set_trailing("\n");
    }
    a
}

/// The file lists of `s` as the computer's paths, without repeats.
fn tidy_lists(s: &FsdSettings) -> Result<Vec<String>, String> {
    let mut lists: Vec<String> = Vec::new();
    for l in &s.lists {
        let native = crate::platform::native(l);
        if !native.is_absolute() {
            return Err(format!(
                "{l} isn't a full path. Pick the file with Add a file list."
            ));
        }
        let native = native.to_string_lossy().into_owned();
        if !lists.contains(&native) {
            lists.push(native);
        }
    }
    Ok(lists)
}

/// Checks `s` and gives it tidied: folders as the computer's paths, no blank or repeated lines.
fn tidy(s: &FsdSettings) -> Result<(Vec<String>, Vec<String>), String> {
    let mut folders: Vec<String> = Vec::new();
    for f in &s.folders {
        let native = crate::platform::native(f);
        if !native.is_absolute() {
            return Err(format!(
                "{f} isn't a full path. Pick the folder with Add a folder."
            ));
        }
        let native = native.to_string_lossy().into_owned();
        if !folders.contains(&native) {
            folders.push(native);
        }
    }
    if folders.is_empty() {
        return Err("Add a folder for Ferry Service to index.".into());
    }
    let mut skip: Vec<String> = Vec::new();
    for p in s.skip.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        if !skip.iter().any(|q| q == p) {
            skip.push(p.to_string());
        }
    }
    Ok((folders, skip))
}

/// The file's `[api]`, made when it has none.
fn api_table(doc: &mut toml_edit::DocumentMut) -> Result<&mut toml_edit::Item, String> {
    let api = &mut doc["api"];
    if api.is_none() {
        *api = toml_edit::Item::Table(toml_edit::Table::new());
    }
    if !api.is_table_like() {
        return Err("Ferry Service's settings file has api as something other than a table. Fix it in the file.".into());
    }
    Ok(api)
}

/// `text` with the token whose digest is `hash`, or with none.
fn with_token(text: &str, hash: Option<&str>) -> Result<String, String> {
    let mut doc = parse(text)?;
    match hash {
        Some(h) => api_table(&mut doc)?["auth_token_hash"] = toml_edit::value(h),
        None => {
            if let Some(api) = doc.get_mut("api").and_then(|a| a.as_table_like_mut()) {
                api.remove("auth_token_hash");
            }
        }
    }
    Ok(doc.to_string())
}

/// Makes a token for fsd's HTTP API, in place of the one there was, and has fsd take it. The
/// token itself is only given here: the file keeps its digest, as `fsd generate-token` has it.
pub fn new_token() -> Result<(String, FsdSaved), String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("Can't make a token: {e}"))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let hash = blake3::hash(token.as_bytes()).to_hex();
    Ok((token, save_token(Some(&hash))?))
}

/// Takes the token away: what uses it can't sign in any more.
pub fn remove_token() -> Result<FsdSaved, String> {
    save_token(None)
}

fn save_token(hash: Option<&str>) -> Result<FsdSaved, String> {
    let text = with_token(&config_now()?, hash)?;
    store(&text)?;
    Ok(FsdSaved {
        settings: settings_in(&text)?,
        note: apply(),
    })
}

/// The name of fsd's own user in `api`, when both it and its password's hash are there.
fn account_in(api: Option<&toml_edit::Item>) -> Option<String> {
    let get = |k: &str| {
        api.and_then(|a| a.get(k))
            .and_then(toml_edit::Item::as_str)
            .filter(|v| !v.is_empty())
    };
    get("http_password_hash")?;
    get("http_user").map(str::to_owned)
}

/// `text` with fsd's own user `account` (a name and its password's hash), or with none.
fn with_account(text: &str, account: Option<(&str, &str)>) -> Result<String, String> {
    let mut doc = parse(text)?;
    match account {
        Some((user, hash)) => {
            let api = api_table(&mut doc)?;
            api["http_user"] = toml_edit::value(user);
            api["http_password_hash"] = toml_edit::value(hash);
        }
        None => {
            if let Some(api) = doc.get_mut("api").and_then(|a| a.as_table_like_mut()) {
                api.remove("http_user");
                api.remove("http_password_hash");
            }
        }
    }
    Ok(doc.to_string())
}

/// The hash fsd keeps for a password: argon2, salted, as `fs_protocol::password` checks it. The
/// hash names its own parameters, so fsd reads it whatever its defaults are.
fn password_hash(password: &str) -> Result<String, String> {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| format!("Can't make a salt: {e}"))?;
    let salt = SaltString::encode_b64(&salt).map_err(|e| e.to_string())?;
    argon2::Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("Can't keep the password: {e}"))
}

/// The user name and password fsd takes over HTTP and gRPC besides the token, in place of the
/// ones there were. The file keeps the password's hash alone.
pub fn set_account(user: &str, password: &str) -> Result<FsdSaved, String> {
    let user = user.trim();
    if user.is_empty() {
        return Err("Type a user name.".into());
    }
    if user.contains(':') {
        return Err("A user name can't have a colon in it.".into());
    }
    if password.is_empty() {
        return Err("Type a password.".into());
    }
    let hash = password_hash(password)?;
    save_account(Some((user, &hash)))
}

/// Takes fsd's own user away: its name and password don't sign in any more.
pub fn remove_account() -> Result<FsdSaved, String> {
    save_account(None)
}

fn save_account(account: Option<(&str, &str)>) -> Result<FsdSaved, String> {
    let text = with_account(&config_now()?, account)?;
    store(&text)?;
    Ok(FsdSaved {
        settings: settings_in(&text)?,
        note: apply(),
    })
}

/// Changes fsd's code folders (and its watch paths, with `watch`) in Ferry's settings file and
/// restarts Ferry's service on it, which asks for an administrator: for a service of the whole
/// computer's, which takes the change over IPC from an administrator alone. False, with nothing
/// changed, when the service isn't Ferry's.
#[cfg(feature = "fsd")]
pub(crate) fn code_folder_in_file(path: &str, add: bool, watch: bool) -> Result<bool, String> {
    if !registered().is_some_and(|r| ours(&r)) {
        return Ok(false);
    }
    let before = config_now()?;
    store(&with_code_folder(&before, path, add, watch)?)?;
    if let Err(e) = restart() {
        // Refused: the file doesn't keep what wasn't allowed.
        store(&before)?;
        return Err(e);
    }
    Ok(true)
}

/// `text` with the folder `path` (the computer's) in `[code] folders` or out of it, and in
/// `watch_paths` with `watch`, keeping the rest of the file.
#[cfg(any(feature = "fsd", test))]
fn with_code_folder(text: &str, path: &str, add: bool, watch: bool) -> Result<String, String> {
    let wrong = |what: &str| {
        format!("Ferry Service's settings file has {what} as something else. Fix it in the file.")
    };
    let mut doc = parse(text)?;
    let code = &mut doc["code"];
    if code.is_none() {
        *code = toml_edit::Item::Table(toml_edit::Table::new());
    }
    if !code.is_table_like() {
        return Err(wrong("code"));
    }
    let change = |item: &mut toml_edit::Item, add: bool, what: &str| {
        if item.is_none() {
            *item = toml_edit::value(toml_edit::Array::new());
        }
        let list = item.as_array_mut().ok_or_else(|| wrong(what))?;
        list.retain(|v| v.as_str() != Some(path));
        if add {
            list.push(path);
        }
        Ok::<_, String>(())
    };
    change(&mut code["folders"], add, "code.folders")?;
    if watch {
        change(&mut doc["watch_paths"], true, "watch_paths")?;
    }
    Ok(doc.to_string())
}

/// `text` with `s` in it, keeping the rest of the file, its comments and layout.
fn with_settings(text: &str, s: &FsdSettings) -> Result<String, String> {
    use toml_edit::value;
    let (folders, skip) = tidy(s)?;
    let mut doc = parse(text)?;
    doc["watch_paths"] = value(listed(&folders));
    let ex = &mut doc["exclusions"];
    if ex.is_none() {
        *ex = toml_edit::Item::Table(toml_edit::Table::new());
    }
    if !ex.is_table_like() {
        return Err("Ferry Service's settings file has exclusions as something other than a table. Fix it in the file.".into());
    }
    ex["path_patterns"] = value(listed(&skip));
    ex["exclude_hidden"] = value(s.hidden);
    // Written only when there are lists or were, so a file without the table keeps none.
    let lists = tidy_lists(s)?;
    let fl = &mut doc["file_lists"];
    if !lists.is_empty() || !fl.is_none() {
        if fl.is_none() {
            *fl = toml_edit::Item::Table(toml_edit::Table::new());
        }
        if !fl.is_table_like() {
            return Err("Ferry Service's settings file has file_lists as something other than a table. Fix it in the file.".into());
        }
        fl["paths"] = value(listed(&lists));
    }
    // The pages' folder: written when there is one, taken out when there isn't.
    match &s.web_dir {
        Some(dir) => {
            let native = crate::platform::native(dir);
            if !native.is_absolute() {
                return Err(format!(
                    "{dir} isn't a full path. Pick the folder with Serve a folder."
                ));
            }
            if !native.is_dir() {
                return Err(format!("{dir} isn't a folder on this computer."));
            }
            let api = api_table(&mut doc)?;
            api["web_dir"] = value(native.to_string_lossy().into_owned());
        }
        None => {
            if let Some(api) = doc.get_mut("api").and_then(|a| a.as_table_like_mut()) {
                api.remove("web_dir");
            }
        }
    }
    // The HTTP API: only what changed is written, so an address of the user's own stays until
    // they pick the other kind.
    let was = http_in(doc.get("api"));
    let h = s.http;
    if h != was {
        if h.port == 0 {
            return Err("The HTTP port can't be 0. Pick one from 1 to 65535.".into());
        }
        let api = api_table(&mut doc)?;
        if h.on != was.on {
            api["rest_enabled"] = value(h.on);
        }
        if h.port != was.port {
            api["rest_port"] = value(i64::from(h.port));
        }
        if h.network != was.network {
            api["rest_bind"] = value(if h.network { "0.0.0.0" } else { "127.0.0.1" });
        }
        if h.sign_in_for_all != was.sign_in_for_all {
            api["auth_mode"] = value(if h.sign_in_for_all { "all" } else { "writes" });
        }
        if h.os_login != was.os_login {
            api["os_login"] = value(h.os_login);
        }
        if h.downloads != was.downloads {
            api["downloads"] = value(h.downloads);
        }
    }
    // Tidying: once a day when on; turned off, written only where it was on.
    let was_tidy = settings_in(&doc.to_string())?.tidy;
    if s.tidy != was_tidy {
        let store = &mut doc["store"];
        if store.is_none() {
            *store = toml_edit::Item::Table(toml_edit::Table::new());
        }
        if !store.is_table_like() {
            return Err("Ferry Service's settings file has store as something other than a table. Fix it in the file.".into());
        }
        store["tidy_interval_hours"] = value(if s.tidy { TIDY_HOURS } else { 0 });
    }
    // The text setting: the usual limits when turned on (a table of the user's own stays), none
    // when turned off.
    let was = settings_in(&doc.to_string())?.text;
    if s.text != was {
        let content = &mut doc["content"];
        if content.is_none() {
            *content = toml_edit::Item::Table(toml_edit::Table::new());
        }
        if !content.is_table_like() {
            return Err("Ferry Service's settings file has content as something other than a table. Fix it in the file.".into());
        }
        let mut limits = toml_edit::Table::new();
        if s.text {
            for (ext, n) in TEXT_LIMITS {
                limits[*ext] = value(*n);
            }
        }
        content["extension_limits"] = toml_edit::Item::Table(limits);
    }
    let was = settings_in(&doc.to_string())?;
    let which = s.disks != was.disks || s.new_disks != was.new_disks;
    if which || s.keep_unplugged != was.keep_unplugged {
        let disks = &mut doc["disks"];
        if disks.is_none() {
            *disks = toml_edit::Item::Table(toml_edit::Table::new());
        }
        if !disks.is_table_like() {
            return Err("Ferry Service's settings file has disks as something other than a table. Fix it in the file.".into());
        }
        if which {
            disks["watch_new"] = value(s.new_disks);
            disks["index_all"] = value(s.disks);
        }
        if s.keep_unplugged != was.keep_unplugged {
            disks["keep_unplugged"] = value(s.keep_unplugged);
        }
    }
    Ok(doc.to_string())
}

/// What fsd says is wrong with the settings in `file`, when it finds something.
fn fsd_check(exe: &Path, file: &Path) -> Result<(), String> {
    let out = crate::platform::command(exe)
        .arg("--config")
        .arg(file)
        .arg("validate-config")
        .output()
        .map_err(|e| format!("Can't run Ferry Service to check the settings: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "Ferry Service won't take these settings: {}",
        objection(&String::from_utf8_lossy(&out.stderr))
    ))
}

/// What `validate-config` said is wrong, in a line. A file it can't read gets the place first,
/// then a picture of the line, then the reason; a file it reads gets an ERROR line for each
/// mistake.
fn objection(said: &str) -> String {
    if let Some((_, rest)) = said.split_once("Failed to load config: ") {
        let mut lines = rest.lines().map(str::trim).filter(|l| !l.is_empty());
        let place = lines.next().unwrap_or_default();
        let place = place.strip_prefix("Config error: ").unwrap_or(place);
        return match lines.rfind(|l| !l.starts_with(['|', '^'])) {
            Some(why) if !why.contains('|') => format!("{why} ({place})"),
            _ => place.to_string(),
        };
    }
    let errors: Vec<&str> = said
        .lines()
        .filter_map(|l| l.strip_prefix("ERROR: "))
        .collect();
    if errors.is_empty() {
        said.trim().to_string()
    } else {
        errors.join("; ")
    }
}

/// Writes the settings file, after fsd has checked it when it can.
fn store(text: &str) -> Result<(), String> {
    let dir = fsd_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    let config = config_path();
    let new = dir.join("config.toml.new");
    std::fs::write(&new, text).map_err(|e| format!("Can't write {}: {e}", new.display()))?;
    let checked = match fsd_exe() {
        Some(exe) => fsd_check(&exe, &new),
        None => Ok(()),
    };
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    std::fs::rename(&new, &config).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("Can't write {}: {e}", config.display())
    })
}

/// Has a running fsd of Ferry's follow the file, and says what came of it.
fn apply() -> String {
    let ours = registered().is_some_and(|r| ours(&r));
    if !ours {
        return "Saved. Ferry Service starts with them when you install it.".into();
    }
    #[cfg(feature = "fsd")]
    return match crate::fsd::reload() {
        Ok(None) => "Saved. Ferry Service starts with them next time it runs.".into(),
        Ok(Some(later)) if later.is_empty() => "Saved. Ferry Service follows them now.".into(),
        Ok(Some(later)) => format!(
            "Saved. Restart Ferry Service to apply {}.",
            later_words(&later)
        ),
        Err(e) => format!("Saved, but Ferry Service couldn't apply them ({e}). Install it again."),
    };
    #[cfg(not(feature = "fsd"))]
    "Saved. Install Ferry Service again to restart it with them.".into()
}

/// The settings fsd applies only when it starts (`later`, as fsd names them), said: "the HTTP
/// port and who can reach it".
#[cfg(any(feature = "fsd", test))]
fn later_words(later: &[String]) -> String {
    let mut words: Vec<&str> = vec![];
    for k in later {
        let w = match k.as_str() {
            "api.rest_enabled" => "turning HTTP on or off",
            "api.rest_port" => "the HTTP port",
            "api.rest_bind" => "who can reach it",
            other => other,
        };
        if !words.contains(&w) {
            words.push(w);
        }
    }
    match words.split_last() {
        None => String::new(),
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// What `fsd service-status` warns about, without its "WARNING: ". An fsd without the command
/// (older than it) says nothing.
fn service_warnings(exe: &Path) -> Vec<String> {
    let Ok(out) = crate::platform::command(exe).arg("service-status").output() else {
        return vec![];
    };
    warnings_in(&String::from_utf8_lossy(&out.stderr))
}

fn warnings_in(said: &str) -> Vec<String> {
    said.lines()
        .filter_map(|l| l.strip_prefix("WARNING: "))
        .map(str::to_owned)
        .collect()
}

/// The log folder Ferry's settings name, when it's there.
fn config_logs() -> Option<String> {
    let text = std::fs::read_to_string(config_path()).ok()?;
    let doc = parse(&text).ok()?;
    let dir = PathBuf::from(doc.get("log_dir")?.as_str()?);
    dir.is_dir().then(|| app_path(&dir))
}

/// Whether `config` (a path fsd gives) is Ferry's settings file.
#[cfg(feature = "fsd")]
fn is_ferrys_config(config: &str) -> bool {
    let mine = config_path();
    let mine = mine.canonicalize().unwrap_or(mine);
    let theirs = PathBuf::from(config);
    theirs.canonicalize().unwrap_or(theirs) == mine
}

/// fsd's settings from Ferry's file for it, or the ones Install would write.
pub fn settings() -> Result<FsdShown, String> {
    Ok(FsdShown {
        settings: settings_in(&config_now()?)?,
        usual: usual_skip(),
    })
}

/// Changes fsd's folders and what it leaves out in Ferry's file for it, and has Ferry's fsd
/// service follow them.
pub fn set_settings(settings: &FsdSettings) -> Result<FsdSaved, String> {
    {
        if let Some(r) = registered().filter(|r| !ours(r)) {
            return Err(format!(
                "Another search service runs with its own settings ({}). Change them there.",
                r.place
            ));
        }
        let text = with_settings(&config_now()?, settings)?;
        store(&text)?;
        Ok(FsdSaved {
            settings: settings_in(&text)?,
            note: apply(),
        })
    }
}

/// How fsd is doing: [`status_here`], then what the fsd answering says.
pub fn status() -> FsdStatus {
    let mut s = status_here();
    ask(&mut s);
    s
}

/// What can be known without asking fsd, which may be slow to answer: its program, its
/// service and its settings file. `state` is "asking" until [`status`] has fsd's answer
/// ("unknown" in a build that can't ask).
pub fn status_here() -> FsdStatus {
    let reg = registered();
    // On macOS Ferry's service runs its own copy, which is what Full Disk Access is given to.
    let running = reg
        .as_ref()
        .filter(|r| cfg!(target_os = "macos") && ours(r))
        .and_then(|r| service_program(&r.text));
    #[cfg_attr(not(feature = "fsd"), allow(unused_mut))]
    let mut s = FsdStatus {
        exe: running.or_else(fsd_exe).map(|e| app_path(&e)),
        service: reg.as_ref().map(|r| r.place.clone()),
        ours: reg.as_ref().is_some_and(ours),
        config: app_path(&config_path()),
        state: if cfg!(feature = "fsd") {
            "asking"
        } else {
            "unknown"
        },
        roots: vec![],
        entries: 0,
        problem: None,
        daemon: None,
        warnings: vec![],
        logs: None,
    };
    if s.ours
        && let Some(exe) = fsd_exe()
    {
        s.warnings = service_warnings(&exe);
    }
    s
}

/// Fills in what the fsd answering says about itself and its index.
#[cfg_attr(not(feature = "fsd"), allow(unused_variables))]
fn ask(s: &mut FsdStatus) {
    #[cfg(feature = "fsd")]
    if let Ok(Some(i)) = crate::fsd::about() {
        if s.ours && !is_ferrys_config(&i.config_path) {
            s.warnings.push(format!(
                "The search service answering was started with {}, not Ferry Service's settings. Restart Ferry \
                 Service to put it back.",
                i.config_path
            ));
        }
        s.logs = Some(app_path(Path::new(&i.log_dir)));
        s.daemon = Some(FsdDaemon {
            pid: i.pid,
            version: i.version,
            config: app_path(Path::new(&i.config_path)),
            started_secs: i.started_secs,
            system_service: i.system_service,
            extensions: i.extensions,
            extension_problems: i.extension_problems,
            full_disk_access: i.full_disk_access,
            kept_out: i.kept_out.iter().map(|p| app_path(Path::new(p))).collect(),
        });
    }
    if s.logs.is_none() {
        s.logs = config_logs();
    }
    #[cfg(feature = "fsd")]
    match crate::fsd::index() {
        Ok(None) => s.state = "off",
        Ok(Some(i)) => {
            s.state = if i.crawled { "ready" } else { "indexing" };
            (s.roots, s.entries) = (i.roots, i.entries);
        }
        Err(e) => {
            s.state = "off";
            s.problem = Some(e);
        }
    }
}

/// Installs fsd as a service with Ferry's settings and starts it: for this user while they're
/// signed in, or on Windows for the whole PC from startup. Installing again restarts it. fsd
/// itself stops another one running with Ferry's settings first.
pub fn install() -> Result<FsdStatus, String> {
    {
        let exe = fsd_exe().ok_or_else(|| {
            // A development build carries none until the build script makes it.
            let how = if cfg!(debug_assertions) {
                "Build it with scripts/ferry.sh build --debug, then try again."
            } else {
                "Put it where it can be found, then try again."
            };
            format!(
                "Can't find {} on the {}. {how}",
                exe_name(),
                crate::platform::COMPUTER
            )
        })?;
        if let Some(r) = registered().filter(|r| !ours(r)) {
            return Err(format!(
                "Another search service already runs with its own settings ({}). Ferry leaves it alone and searches with it.",
                r.place
            ));
        }
        let exe = crate::platform::lasting_exe(&exe)?;
        let config = config_path();
        write_config(&config)?;
        add_extensions(&config)?;
        put_rules_extension(&extensions_dir(&fsd_dir()))?;
        let args = [
            "--config".to_string(),
            config.to_string_lossy().into_owned(),
            "install-service".to_string(),
        ];
        crate::platform::run_for_service(&exe, &args).map_err(|e| {
            format!(
                "Couldn't install Ferry Service: {} It ran {} with the settings in {}.",
                said(e),
                exe.display(),
                config.display()
            )
        })?;
        Ok(status())
    }
}

/// Stops Ferry's fsd service and removes it. Its settings and index stay in their folder.
pub fn uninstall() -> Result<FsdStatus, String> {
    {
        let Some(r) = registered() else {
            return Ok(status());
        };
        if !ours(&r) {
            return Err(format!(
                "This search service ({}) wasn't installed by Ferry, so it's left as it is. Remove it with: fsd uninstall-service",
                r.place
            ));
        }
        let exe = fsd_exe().ok_or_else(|| {
            format!(
                "Can't find {}, which removes Ferry Service. Put it back, then try again.",
                exe_name()
            )
        })?;
        crate::platform::run_for_service(&exe, &["uninstall-service".to_string()]).map_err(
            |e| {
                format!(
                    "Couldn't remove Ferry Service: {} It ran {}.",
                    said(e),
                    exe.display()
                )
            },
        )?;
        Ok(status())
    }
}

/// Stops Ferry's fsd service and starts it again from its registration, which also puts it back
/// when another fsd took its place: fsd itself stops one running with Ferry's settings first.
pub fn restart() -> Result<FsdStatus, String> {
    let Some(r) = registered() else {
        return Err("Ferry Service isn't installed. Install it first.".into());
    };
    if !ours(&r) {
        return Err(format!(
            "This search service ({}) wasn't installed by Ferry, so it's left as it is. Restart it with: fsd restart-service",
            r.place
        ));
    }
    let exe = fsd_exe().ok_or_else(|| {
        format!(
            "Can't find {}, which restarts Ferry Service. Install it again instead.",
            exe_name()
        )
    })?;
    crate::platform::run_for_service(&exe, &["restart-service".to_string()]).map_err(|e| {
        if e.contains("unrecognized subcommand") {
            "This Ferry Service can't restart itself. Install it again instead.".to_string()
        } else {
            format!(
                "Couldn't restart Ferry Service: {} It ran {}.",
                said(e),
                exe.display()
            )
        }
    })?;
    Ok(status())
}

/// Has the running fsd crawl its folders again now, for what it missed: any fsd that answers,
/// Ferry's or another (as `fs reindex` does). The index stays searchable meanwhile.
pub fn reindex() -> Result<FsdStatus, String> {
    #[cfg(feature = "fsd")]
    {
        if !crate::fsd::reindex()? {
            return Err("Ferry Service isn't running. Start it first.".into());
        }
        Ok(status())
    }
    #[cfg(not(feature = "fsd"))]
    Err("This Ferry was built without Ferry Service's searches.".into())
}

/// Has the running fsd tidy its index now (any fsd that answers, as `reindex`), and says what
/// went, in a line.
pub fn tidy_index() -> Result<String, String> {
    #[cfg(feature = "fsd")]
    {
        let Some(t) = crate::fsd::tidy()? else {
            return Err("Ferry Service isn't running. Start it first.".into());
        };
        let gone = t.excluded + t.outside + t.archives;
        Ok(if gone == 0 && t.compacted == 0 {
            "The index was tidy already.".into()
        } else {
            format!(
                "Tidied in {:.1} s: {} left out now, {} outside the folders, {} in archives that are gone, {} removed entries' room given back.",
                t.millis as f64 / 1000.0,
                t.excluded,
                t.outside,
                t.archives,
                t.compacted
            )
        })
    }
    #[cfg(not(feature = "fsd"))]
    Err("This Ferry was built without Ferry Service's searches.".into())
}

/// Where to let Ferry's fsd into Desktop, Documents and Downloads, on macOS: opens System
/// Settings at Full Disk Access, and gives the program the service runs, for the UI to show in
/// Finder to drag into its list. fsd stays out of those folders until then instead of having
/// macOS ask.
pub fn allow() -> Result<Option<PathBuf>, String> {
    crate::platform::open_full_disk_access()?;
    Ok(registered()
        .filter(ours)
        .and_then(|r| service_program(&r.text))
        .or_else(fsd_exe))
}

/// The program a launchd service runs: the first of its ProgramArguments.
fn service_program(plist: &str) -> Option<PathBuf> {
    let args = &plist[plist.find("<key>ProgramArguments</key>")?..];
    let start = args.find("<string>")? + "<string>".len();
    let end = start + args[start..].find("</string>")?;
    let exe = args[start..end]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    Some(PathBuf::from(exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_folder_is_put_in_the_file_and_taken_out() {
        let was = "# mine\nwatch_paths = [\"/a\"]\n\n[code]\nmax_file_bytes = 5\n";
        let with = with_code_folder(was, "/b/c", true, true).unwrap();
        let doc: toml_edit::DocumentMut = with.parse().unwrap();
        let list = |a: &toml_edit::Item| -> Vec<String> {
            let a = a.as_array().unwrap().iter();
            a.map(|v| v.as_str().unwrap().to_string()).collect()
        };
        assert_eq!(list(&doc["code"]["folders"]), ["/b/c"]);
        assert_eq!(list(&doc["watch_paths"]), ["/a", "/b/c"]);
        assert!(with.contains("# mine") && with.contains("max_file_bytes = 5"));
        let without = with_code_folder(&with, "/b/c", false, false).unwrap();
        let doc: toml_edit::DocumentMut = without.parse().unwrap();
        assert!(list(&doc["code"]["folders"]).is_empty());
        assert_eq!(list(&doc["watch_paths"]), ["/a", "/b/c"]);
        assert!(with_code_folder("code = 1", "/b", true, false).is_err());
    }

    #[test]
    fn a_launchd_service_s_program_is_its_first_argument() {
        let plist = "<dict>\n\t<key>Label</key><string>fs.daemon</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/Applications/Ferry &amp; Co.app/Contents/MacOS/ferry-fsd</string>\n\t\t<string>--config</string>\n\t</array>\n</dict>";
        assert_eq!(
            service_program(plist),
            Some(PathBuf::from(
                "/Applications/Ferry & Co.app/Contents/MacOS/ferry-fsd"
            ))
        );
        assert_eq!(service_program("<dict></dict>"), None);
    }

    #[test]
    fn how_long_fsd_has_run() {
        assert_eq!(running_for(100, 100), "0s");
        assert_eq!(running_for(100, 50), "0s");
        assert_eq!(running_for(0, 59), "59s");
        assert_eq!(running_for(0, 125), "2m");
        assert_eq!(running_for(0, 3 * 3600 + 120), "3h 2m");
        assert_eq!(running_for(0, 2 * 86400 + 5 * 3600), "2d 5h");
    }

    #[test]
    fn service_status_warnings_lose_their_label() {
        assert_eq!(
            warnings_in("WARNING: launchd runs another fs.daemon\nnoise\nWARNING: b\n"),
            ["launchd runs another fs.daemon", "b"]
        );
        assert!(warnings_in("").is_empty());
    }

    #[test]
    fn toml_strings_are_escaped() {
        assert_eq!(toml_str("/Users/me"), "\"/Users/me\"");
        assert_eq!(toml_str(r"C:\Users\a"), r#""C:\\Users\\a""#);
        assert_eq!(toml_str("a\"b\tc"), "\"a\\\"b\\u0009c\"");
    }

    // Unix paths: on Windows a full path starts with a drive.
    #[cfg(not(windows))]
    #[test]
    fn config_has_the_home_folder_and_the_web_api_alone() {
        let text = config_text(
            &["/Users/me".into()],
            Path::new("/Users/me/Library/Application Support/ferry-files/fsd"),
        );
        let parsed: toml::Value = toml::from_str(&text).expect("valid TOML");
        assert_eq!(parsed["watch_paths"][0].as_str(), Some("/Users/me"));
        assert_eq!(
            parsed["data_dir"].as_str(),
            Some("/Users/me/Library/Application Support/ferry-files/fsd/index")
        );
        assert_eq!(parsed["api"]["rest_enabled"].as_bool(), Some(true));
        assert_eq!(parsed["api"]["grpc_enabled"].as_bool(), Some(false));
        assert_eq!(parsed["archive_index"]["enabled"].as_bool(), Some(false));
        assert_eq!(parsed["disks"]["index_all"].as_bool(), Some(true));
        let home = dirs::home_dir().unwrap();
        assert_eq!(parsed["watcher"]["live_folders"][0].as_str(), home.to_str());
        assert_eq!(
            parsed["extensions_dir"].as_str(),
            Some("/Users/me/Library/Application Support/ferry-files/fsd/extensions")
        );
        assert_eq!(
            parsed["extensions"]["rules"]["scripts"]
                .as_array()
                .map(Vec::len),
            Some(0)
        );
    }

    #[test]
    fn an_older_config_gets_the_rules_extension_once() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("fsd.toml");
        let old = "# mine\nwatch_paths = [\"/a\"]\n\n[api]\nrest_enabled = true\n";
        std::fs::write(&config, old).unwrap();
        add_extensions(&config).unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        let parsed: toml::Value = toml::from_str(&text).expect("valid TOML");
        assert!(parsed["extensions_dir"].as_str().is_some());
        assert_eq!(parsed["api"]["rest_enabled"].as_bool(), Some(true));
        assert!(parsed["extensions"]["rules"].is_table());
        add_extensions(&config).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), text);
    }

    #[test]
    fn config_lists_each_drive() {
        let text = config_text(&[r"C:\".into(), r"D:\".into()], Path::new("/tmp/f"));
        let parsed: toml::Value = toml::from_str(&text).expect("valid TOML");
        let roots: Vec<_> = parsed["watch_paths"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap())
            .collect();
        assert_eq!(roots, [r"C:\", r"D:\"]);
    }

    #[test]
    fn fsd_errors_lose_the_command_name() {
        assert_eq!(
            plain("install-service: `launchctl bootstrap` failed: boom\n".into()),
            "`launchctl bootstrap` failed: boom"
        );
        assert_eq!(plain("a: b".into()), "a: b");
    }

    // Unix paths: on Windows a full path starts with a drive.
    #[cfg(not(windows))]
    #[test]
    fn settings_change_and_the_rest_stays() {
        let text = config_text(&["/Users/me".into()], Path::new("/tmp/f"));
        let s = settings_in(&text).unwrap();
        assert_eq!(s.folders, ["/Users/me"]);
        assert_eq!(s.skip, usual_skip());
        assert!(!s.hidden);
        // Ferry's own fsd indexes disks as they're connected, until turned off.
        assert!(s.disks && s.new_disks);
        let changed = FsdSettings {
            folders: vec![
                "/Users/me".into(),
                "/Volumes/Photos".into(),
                "/Users/me".into(),
            ],
            skip: vec![
                "  **/build/**  ".into(),
                String::new(),
                "**/build/**".into(),
            ],
            hidden: true,
            text: false,
            lists: vec![],
            tidy: true,
            disks: false,
            new_disks: false,
            keep_unplugged: true,
            web_dir: None,
            web_address: String::new(),
            http: FsdHttp::default(),
            http_user: None,
        };
        let out = with_settings(&text, &changed).unwrap();
        assert_eq!(
            settings_in(&out).unwrap(),
            FsdSettings {
                folders: vec!["/Users/me".into(), "/Volumes/Photos".into()],
                skip: vec!["**/build/**".into()],
                hidden: true,
                text: false,
                lists: vec![],
                tidy: true,
                disks: false,
                new_disks: false,
                keep_unplugged: true,
                web_dir: None,
                web_address: "http://127.0.0.1:7700/".into(),
                http: FsdHttp::default(),
                http_user: None,
            }
        );
        assert!(out.contains("tidy_interval_hours = 24"), "{out}");
        assert!(
            out.contains("[disks]\nwatch_new = false\nindex_all = false"),
            "{out}"
        );
        // Turned off, it says 0 rather than leaving the daily one.
        let off = with_settings(
            &out,
            &FsdSettings {
                tidy: false,
                ..changed.clone()
            },
        )
        .unwrap();
        assert!(!settings_in(&off).unwrap().tidy);
        // Comments and the other settings keep their place.
        assert!(out.starts_with("# fsd's settings, written by Ferry"));
        assert!(out.contains("# Ferry searches by name"));
        assert!(out.contains("rest_enabled = true"));
        assert!(
            out.contains("watch_paths = [\n    \"/Users/me\",\n    \"/Volumes/Photos\",\n]"),
            "{out}"
        );
        // A file without exclusions gets them.
        let bare = with_settings("data_dir = \"/d\"\nlog_dir = \"/l\"\n", &changed).unwrap();
        assert!(settings_in(&bare).unwrap().hidden);
        // Nor does a file without [disks] get one while it stays off.
        assert!(!bare.contains("[disks]"), "{bare}");
        let on = FsdSettings {
            disks: true,
            ..changed.clone()
        };
        assert!(
            settings_in(&with_settings(&bare, &on).unwrap())
                .unwrap()
                .disks
        );
    }

    #[test]
    fn new_disks_are_indexed_apart_from_the_startup_disk() {
        let text = config_text(&["/Users/me".into()], Path::new("/tmp/f"));
        let mut s = settings_in(&text).unwrap();
        s.disks = false;
        let own_off = with_settings(&text, &s).unwrap();
        assert!(
            own_off.contains("watch_new = true\nindex_all = false"),
            "{own_off}"
        );
        assert_eq!(settings_in(&own_off).unwrap(), s);
        s.disks = true;
        s.new_disks = false;
        let new_off = with_settings(&own_off, &s).unwrap();
        assert_eq!(settings_in(&new_off).unwrap(), s);
        // A file that names index_all alone has fsd do both.
        let both = settings_in("watch_paths = []\n[disks]\nindex_all = true\n").unwrap();
        assert!(both.disks && both.new_disks);
    }

    #[test]
    fn an_unplugged_disks_files_stay_until_turned_off() {
        let text = config_text(&["/Users/me".into()], Path::new("/tmp/f"));
        let mut s = settings_in(&text).unwrap();
        assert!(s.keep_unplugged);
        assert!(!with_settings(&text, &s).unwrap().contains("keep_unplugged"));
        s.keep_unplugged = false;
        let off = with_settings(&text, &s).unwrap();
        // The other disk settings stay as they are.
        assert!(
            off.contains("watch_new = true\nindex_all = true\nkeep_unplugged = false"),
            "{off}"
        );
        assert!(!settings_in(&off).unwrap().keep_unplugged);
        s.keep_unplugged = true;
        let on = with_settings(&off, &s).unwrap();
        assert!(settings_in(&on).unwrap().keep_unplugged);
    }

    #[test]
    fn reading_text_turns_on_and_off() {
        let text = config_text(&["/Users/me".into()], Path::new("/tmp/f"));
        let mut s = settings_in(&text).unwrap();
        assert!(!s.text);
        s.text = true;
        let on = with_settings(&text, &s).unwrap();
        assert!(settings_in(&on).unwrap().text);
        let cfg: toml::Value = toml::from_str(&on).unwrap();
        assert_eq!(
            cfg["content"]["extension_limits"]["md"].as_integer(),
            Some(131072)
        );
        assert!(cfg["content"]["extension_limits"].get("*").is_none());
        // The user's own limits stay while it's on.
        let own = on.to_string().replace("md = 131072", "md = 7");
        assert!(with_settings(&own, &s).unwrap().contains("md = 7"));
        s.text = false;
        let off = with_settings(&on, &s).unwrap();
        assert!(!settings_in(&off).unwrap().text);
        assert!(!off.contains("md = "), "{off}");
    }

    #[test]
    fn file_lists_are_added_and_taken_out() {
        let text = config_text(&[std::env::temp_dir()], Path::new("/tmp/f"));
        let mut s = settings_in(&text).unwrap();
        assert!(s.lists.is_empty());
        assert!(!with_settings(&text, &s).unwrap().contains("file_lists"));
        let list = app_path(&std::env::temp_dir().join("Old drive.efu"));
        s.lists = vec![list.clone(), list.clone()];
        let with = with_settings(&text, &s).unwrap();
        assert_eq!(settings_in(&with).unwrap().lists, [list]);
        let cfg: toml::Value = toml::from_str(&with).unwrap();
        let native = std::env::temp_dir().join("Old drive.efu");
        assert_eq!(
            cfg["file_lists"]["paths"][0].as_str(),
            Some(native.to_string_lossy().as_ref())
        );
        s.lists.clear();
        let without = with_settings(&with, &s).unwrap();
        assert!(settings_in(&without).unwrap().lists.is_empty());
        s.lists = vec!["lists/a.efu".into()];
        assert!(with_settings(&text, &s).unwrap_err().contains("full path"));
    }

    #[test]
    fn fsd_objections_fit_in_a_line() {
        let unread = "Failed to load config: Config error: TOML parse error at line 1, column 15\n  |\n1 | watch_paths = 3\n  |               ^\ninvalid type: integer `3`, expected a sequence\n\n";
        assert_eq!(
            objection(unread),
            "invalid type: integer `3`, expected a sequence (TOML parse error at line 1, column 15)"
        );
        assert_eq!(
            objection("WARNING: watch_path does not exist\nERROR: a\nERROR: b\n"),
            "a; b"
        );
        assert_eq!(objection(" odd \n"), "odd");
    }

    #[test]
    fn a_folder_of_pages_is_served_and_taken_away() {
        let site = tempfile::tempdir().unwrap();
        let text = config_text(&[site.path().to_path_buf()], site.path());
        let s = settings_in(&text).unwrap();
        assert_eq!(
            (s.web_dir.as_deref(), s.web_address.as_str()),
            (None, "http://127.0.0.1:7700/")
        );
        let dir = app_path(site.path());
        let on = with_settings(
            &text,
            &FsdSettings {
                web_dir: Some(dir.clone()),
                ..s.clone()
            },
        )
        .unwrap();
        assert_eq!(settings_in(&on).unwrap().web_dir, Some(dir));
        assert!(on.contains("rest_enabled = true"), "{on}");
        let off = with_settings(
            &on,
            &FsdSettings {
                web_dir: None,
                ..s.clone()
            },
        )
        .unwrap();
        assert_eq!(settings_in(&off).unwrap().web_dir, None);
        assert!(!off.contains("web_dir"), "{off}");
        let file = site.path().join("page.html");
        std::fs::write(&file, "x").unwrap();
        for bad in ["web".to_string(), app_path(&file)] {
            assert!(
                with_settings(
                    &text,
                    &FsdSettings {
                        web_dir: Some(bad),
                        ..s.clone()
                    }
                )
                .is_err()
            );
        }
        // Another port and a wildcard address: the browser goes to this computer's.
        let other = text.replace(
            "rest_enabled = true",
            "rest_enabled = true\nrest_port = 8080\nrest_bind = \"0.0.0.0\"",
        );
        assert_eq!(
            settings_in(&other).unwrap().web_address,
            "http://127.0.0.1:8080/"
        );
    }

    #[test]
    fn the_http_settings_are_read_and_only_what_changed_is_written() {
        let site = tempfile::tempdir().unwrap();
        let text = config_text(&[site.path().to_path_buf()], site.path());
        let s = settings_in(&text).unwrap();
        assert_eq!(s.http, FsdHttp::default());
        let h = FsdHttp {
            port: 8123,
            network: true,
            sign_in_for_all: false,
            os_login: true,
            ..s.http
        };
        let on = with_settings(
            &text,
            &FsdSettings {
                http: h,
                ..s.clone()
            },
        )
        .unwrap();
        let back = settings_in(&on).unwrap();
        assert_eq!(back.http, h);
        assert_eq!(back.web_address, "http://127.0.0.1:8123/");
        assert!(on.contains("rest_bind = \"0.0.0.0\""), "{on}");
        assert!(on.contains("auth_mode = \"writes\""), "{on}");
        assert!(on.contains("os_login = true"), "{on}");
        // Saved again unchanged, an address of the user's own stays.
        let own = on.replace("\"0.0.0.0\"", "\"192.168.1.20\"");
        let kept = with_settings(&own, &settings_in(&own).unwrap()).unwrap();
        assert!(kept.contains("192.168.1.20"), "{kept}");
        // Off, and back to this computer alone.
        let off = with_settings(
            &on,
            &FsdSettings {
                http: FsdHttp {
                    on: false,
                    network: false,
                    ..h
                },
                ..s.clone()
            },
        )
        .unwrap();
        let off = settings_in(&off).unwrap().http;
        assert!(!off.on && !off.network && off.port == 8123);
        let zero = FsdHttp { port: 0, ..h };
        assert!(with_settings(&text, &FsdSettings { http: zero, ..s }).is_err());
    }

    #[test]
    fn a_token_is_kept_by_its_digest_and_taken_away() {
        let site = tempfile::tempdir().unwrap();
        let text = config_text(&[site.path().to_path_buf()], site.path());
        assert!(!settings_in(&text).unwrap().http.token);
        let hash = blake3::hash(b"x").to_hex();
        let on = with_token(&text, Some(&hash)).unwrap();
        assert!(
            on.contains(&format!("auth_token_hash = \"{hash}\"")),
            "{on}"
        );
        let s = settings_in(&on).unwrap();
        assert!(s.http.token);
        // Other settings saved leave it there.
        let http = FsdHttp {
            os_login: true,
            ..s.http
        };
        let other = with_settings(&on, &FsdSettings { http, ..s }).unwrap();
        assert!(other.contains(hash.as_str()), "{other}");
        let off = with_token(&other, None).unwrap();
        let h = settings_in(&off).unwrap().http;
        assert!(!h.token && h.os_login && !off.contains("auth_token_hash"));
    }

    #[test]
    fn fsds_own_user_is_kept_with_its_passwords_hash_alone() {
        let site = tempfile::tempdir().unwrap();
        let text = config_text(&[site.path().to_path_buf()], site.path());
        let s = settings_in(&text).unwrap();
        assert_eq!(s.http_user, None);
        assert!(s.http.downloads);
        let hash = password_hash("open sesame").unwrap();
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        let on = with_account(&text, Some(("ferry", &hash))).unwrap();
        assert!(!on.contains("open sesame"));
        let s = settings_in(&on).unwrap();
        assert_eq!(s.http_user.as_deref(), Some("ferry"));
        // Downloads turned off are written; the user stays.
        let http = FsdHttp {
            downloads: false,
            ..s.http
        };
        let off = with_settings(&on, &FsdSettings { http, ..s }).unwrap();
        assert!(off.contains("downloads = false"), "{off}");
        let s = settings_in(&off).unwrap();
        assert!(!s.http.downloads);
        assert_eq!(s.http_user.as_deref(), Some("ferry"));
        let gone = with_account(&off, None).unwrap();
        assert_eq!(settings_in(&gone).unwrap().http_user, None);
        assert!(!gone.contains("http_password_hash"));
    }

    #[test]
    fn settings_applied_at_startup_are_said_in_words() {
        let k = |a: &[&str]| later_words(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(k(&["api.rest_port"]), "the HTTP port");
        assert_eq!(
            k(&["api.rest_enabled", "api.rest_port", "api.rest_bind"]),
            "turning HTTP on or off, the HTTP port and who can reach it"
        );
    }

    // Unix paths: on Windows a full path starts with a drive.
    #[cfg(not(windows))]
    #[test]
    fn settings_need_a_full_folder_path() {
        let s = |folders: &[&str]| FsdSettings {
            folders: folders.iter().map(|f| f.to_string()).collect(),
            skip: vec![],
            hidden: false,
            text: false,
            lists: vec![],
            tidy: false,
            disks: false,
            new_disks: false,
            keep_unplugged: true,
            web_dir: None,
            web_address: String::new(),
            http: FsdHttp::default(),
            http_user: None,
        };
        assert!(
            with_settings("", &s(&[]))
                .unwrap_err()
                .contains("Add a folder")
        );
        assert!(
            with_settings("", &s(&["me/docs"]))
                .unwrap_err()
                .contains("full path")
        );
        assert!(
            with_settings("x = ", &s(&["/a"]))
                .unwrap_err()
                .contains("mistake")
        );
    }

    #[test]
    fn only_a_user_service_with_ferrys_config_is_ours() {
        let config = config_path().to_string_lossy().into_owned();
        let with = |text: &str, user| Registered {
            text: text.into(),
            place: String::new(),
            user,
        };
        assert!(ours(&with(&format!("<string>{config}</string>"), true)));
        assert!(!ours(&with(&format!("<string>{config}</string>"), false)));
        assert!(!ours(&with("<string>/etc/fs/config.toml</string>", true)));
    }

    #[test]
    fn fs_example_configs_leave_out_what_ferry_does() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let check = |file: &str, want: &[&str]| {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let have = settings_in(&text).unwrap().skip;
            let missing: Vec<_> = want
                .iter()
                .filter(|p| !have.iter().any(|h| h == *p))
                .collect();
            assert!(missing.is_empty(), "{file} lacks {missing:?}");
        };
        let usual = USUAL_SKIP;
        check("scripts/config.macos.toml", usual);
        check("scripts/config.windows.toml", usual);
        check("crates/fs-daemon/config.toml", usual);
        #[cfg(target_os = "macos")]
        check("scripts/config.macos.toml", MAC_SKIP);
    }
}
