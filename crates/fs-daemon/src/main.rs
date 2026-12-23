use fs_daemon::config;
use fs_daemon::daemon;
use fs_daemon::extensions;
use fs_daemon::service;
use fs_daemon::zidx::{ZidxBuilder, ZidxIndex};

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "fsd", version = fs_daemon::VERSION, about = "Cross-platform file-search daemon")]
struct Cli {
    #[arg(short, long, default_value = "config.toml")]
    config: std::path::PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the search daemon
    Daemon {
        /// Started by the system's service manager for every user (set by
        /// install-service --system; on Windows the SCM starts it this way)
        #[arg(long)]
        service: bool,
        /// Started again with the rights `watcher.elevate` asked for
        #[arg(long, hide = true)]
        elevated: bool,
    },

    /// Stop the daemon that uses this config's data folder, cleanly: it
    /// saves its index first
    Stop {
        /// Seconds to wait for it to finish
        #[arg(long, default_value = "60")]
        wait: u64,
    },

    /// Copy the index to FILE, to keep or to use on another computer. A
    /// running fsd saves it first, so the copy has every change so far
    ExportIndex {
        /// Where to write the copy
        file: std::path::PathBuf,
    },

    /// Replace the index with FILE, one export-index wrote. fsd must be
    /// stopped; it catches up with what changed since at its next start. The
    /// index it replaces is kept as index.fsid.before-import
    ImportIndex {
        /// The index file to use
        file: std::path::PathBuf,
    },

    /// Validate the configuration file
    ValidateConfig,

    /// Generate a token for the REST file-change routes
    GenerateToken,

    /// Make a self-signed certificate and key for TLS (cert.pem and key.pem
    /// beside the config), to name in api.tls_cert and api.tls_key
    #[cfg(any(feature = "http", feature = "grpc"))]
    GenerateCert {
        /// A name or address clients reach this computer by; repeat for more
        #[arg(long = "name", default_value = "localhost")]
        names: Vec<String>,
        /// The folder to write them in, instead of the config's
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },

    /// Run fsd as a service: Windows service, systemd unit or launchd job.
    /// Starts it now and at every boot (--system) or sign-in (--user)
    InstallService {
        #[command(flatten)]
        scope: ScopeArgs,
    },

    /// Stop the service and remove it
    UninstallService {
        #[command(flatten)]
        scope: ScopeArgs,
    },

    /// Show whether the service is running, and which file and program the
    /// service manager runs for it
    ServiceStatus {
        #[command(flatten)]
        scope: ScopeArgs,
    },

    /// Stop the service and start it again from its installed file
    RestartService {
        #[command(flatten)]
        scope: ScopeArgs,
    },

    /// Create or inspect .zidx index files
    Zidx {
        #[command(subcommand)]
        action: ZidxAction,
    },
}

#[derive(clap::Args)]
struct ScopeArgs {
    /// For your user only, while you are signed in (default on Linux and macOS)
    #[arg(long, conflicts_with = "system")]
    user: bool,
    /// For the whole computer, from boot; needs root or an administrator
    /// (default and only choice on Windows)
    #[arg(long)]
    system: bool,
}

impl ScopeArgs {
    fn scope(&self) -> service::Scope {
        if self.system {
            service::Scope::System
        } else if self.user {
            service::Scope::User
        } else {
            service::Scope::default_for_os()
        }
    }
}

#[derive(Subcommand)]
enum ZidxAction {
    /// Build a .zidx sidecar index from a ZIP file
    Build {
        /// Source ZIP file
        zip: std::path::PathBuf,
        /// Output path (default: <zip-stem>.zidx next to the ZIP)
        #[arg(short, long)]
        out: Option<std::path::PathBuf>,
    },

    /// List entries in a .zidx index file as an indented tree
    Ls {
        /// Path to the .zidx file
        zidx: std::path::PathBuf,
        /// Sub-path inside the archive to list from (default: root)
        #[arg(default_value = "")]
        path: String,
        /// Maximum recursion depth (0 = unlimited)
        #[arg(short, long, default_value = "0")]
        depth: u32,
    },

    /// Show metadata for a specific entry in a .zidx index
    Stat {
        /// Path to the .zidx file
        zidx: std::path::PathBuf,
        /// Path of the entry inside the archive (e.g. src/main.rs)
        path: String,
    },
}

// The runtime only waits on sockets, pipes and timers: CPU work goes to
// spawn_blocking and rayon. A worker per core was 8 more threads, mostly asleep.
#[tokio::main(worker_threads = 4)]
async fn main() {
    let cli = Cli::parse();

    match cli.command {
        Command::GenerateToken => {
            let (token, hash) = config::generate_file_token();
            println!("Token (shown once, send as `Authorization: Bearer <token>`):");
            println!("  {token}");
            println!("Add under [api] in the config:");
            println!("  auth_token_hash = \"{hash}\"");
        }
        #[cfg(any(feature = "http", feature = "grpc"))]
        Command::GenerateCert { names, dir } => {
            let dir = dir.unwrap_or_else(|| {
                cli.config
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_default()
            });
            match fs_daemon::api::tls::generate_cert(&dir, names) {
                Ok(made) => {
                    println!("Add under [api] in the config, then restart fsd:");
                    println!("  tls_cert = {:?}", made.cert.display().to_string());
                    println!("  tls_key = {:?}", made.key.display().to_string());
                    println!("Its fingerprint, which clients that trust it will show:");
                    println!("  {}", made.fingerprint);
                }
                Err(e) => {
                    eprintln!("generate-cert: {e}");
                    std::process::exit(1);
                }
            }
        }
        Command::Stop { wait } => {
            use fs_daemon::stop::{Outcome, stop};
            let outcome = config::load(&cli.config)
                .and_then(|cfg| stop(&cfg.data_dir, std::time::Duration::from_secs(wait)));
            match outcome {
                Ok(Outcome::Stopped) => println!("fsd stopped"),
                Ok(Outcome::Stopping) => {
                    eprintln!("fsd was told to stop and is still shutting down after {wait}s");
                    std::process::exit(2);
                }
                Ok(Outcome::NotRunning) => {
                    eprintln!("fsd is not running for {}", cli.config.display());
                    std::process::exit(3);
                }
                Err(e) => {
                    eprintln!("stop: {e}");
                    std::process::exit(1);
                }
            }
        }
        Command::ExportIndex { file } => {
            let exported = match config::load(&cli.config) {
                Ok(cfg) => fs_daemon::index_file::export(&cfg, &file).await,
                Err(e) => Err(e),
            };
            match exported {
                Ok(x) => {
                    if let Some(why) = &x.not_saved {
                        eprintln!(
                            "fsd is running but did not save its index ({why}): the copy is as it last saved it"
                        );
                    }
                    println!("Exported {} entries to {}", x.entries, file.display());
                }
                Err(e) => {
                    eprintln!("export-index: {e}");
                    std::process::exit(1);
                }
            }
        }
        Command::ImportIndex { file } => {
            let imported = config::load(&cli.config)
                .and_then(|cfg| fs_daemon::index_file::import(&cfg, &file));
            match imported {
                Ok(x) => {
                    println!("Imported {} entries from {}", x.entries, file.display());
                    if let Some(kept) = &x.previous {
                        println!("The index it replaced is kept as {}", kept.display());
                    }
                    println!(
                        "fsd catches up with what changed since at its next start, or crawls the watch paths again if the index came from another computer"
                    );
                }
                Err(e) => {
                    eprintln!("import-index: {e}");
                    std::process::exit(1);
                }
            }
        }
        Command::ValidateConfig => match config::load(&cli.config) {
            Ok(cfg) => {
                let mut errors = config::validate(&cfg);
                match extensions::load(&cli.config) {
                    Ok(loaded) => {
                        errors.extend(loaded.problems);
                        for ext in &loaded.extensions {
                            let name = ext.name().to_owned();
                            errors.extend(
                                ext.validate()
                                    .into_iter()
                                    .map(|e| format!("extension {name}: {e}")),
                            );
                        }
                    }
                    Err(e) => errors.push(e.to_string()),
                }
                for p in config::missing_watch_paths(&cfg) {
                    eprintln!(
                        "WARNING: watch_path does not exist, offline until it appears: {}",
                        p.display()
                    );
                }
                if errors.is_empty() {
                    println!("Config OK");
                    std::process::exit(0);
                } else {
                    for e in &errors {
                        eprintln!("ERROR: {e}");
                    }
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("Failed to load config: {e}");
                std::process::exit(1);
            }
        },
        Command::Daemon { service, elevated } => {
            if service {
                // A service starts in `/` or System32; relative paths in the
                // config mean the config's own folder.
                if let Some(dir) = cli
                    .config
                    .canonicalize()
                    .ok()
                    .and_then(|c| c.parent().map(|d| d.to_path_buf()))
                {
                    let _ = std::env::set_current_dir(dir);
                }
            }
            #[cfg(target_os = "windows")]
            if service {
                if let Err(e) = service::windows::run_as_service(cli.config) {
                    eprintln!("service dispatcher error: {e}");
                    std::process::exit(1);
                }
                return;
            }
            let wants_rights =
                !service && config::load(&cli.config).is_ok_and(|c| c.watcher.elevate);
            if wants_rights {
                match fs_daemon::watcher::elevate::ask(elevated) {
                    Ok(fs_daemon::watcher::elevate::Asked::Restarted) => return,
                    Ok(fs_daemon::watcher::elevate::Asked::Continue) => {}
                    Err(e) => eprintln!("watcher.elevate: {e}"),
                }
            }
            // An elevated fsd on Windows serves the person's unelevated
            // programs, so its pipe is shared as a service's is.
            let opts = daemon::RunOptions {
                system_service: service || (cfg!(windows) && elevated),
            };
            if let Err(e) = daemon::run(cli.config, opts).await {
                eprintln!("daemon error: {e}");
                std::process::exit(1);
            }
        }
        Command::InstallService { scope } => {
            if let Err(e) = install_service(&cli.config, scope.scope()) {
                eprintln!("install-service: {e}");
                std::process::exit(1);
            }
        }
        Command::UninstallService { scope } => match service::uninstall(scope.scope()) {
            Ok(()) => println!("Service '{}' stopped and removed.", service::SERVICE_NAME),
            Err(e) => {
                eprintln!("uninstall-service: {e}");
                std::process::exit(1);
            }
        },
        Command::ServiceStatus { scope } => match service::status(scope.scope()) {
            Ok(st) => {
                println!("Service '{}':", service::SERVICE_NAME);
                for (label, value) in &st.facts {
                    println!("  {:<6} {value}", format!("{label}:"));
                }
                for w in &st.warnings {
                    eprintln!("WARNING: {w}");
                }
            }
            Err(e) => {
                eprintln!("service-status: {e}");
                std::process::exit(1);
            }
        },
        Command::RestartService { scope } => match service::restart(scope.scope()) {
            Ok(notes) => {
                for n in notes {
                    println!("{n}");
                }
                println!("Service '{}' restarted.", service::SERVICE_NAME);
            }
            Err(e) => {
                eprintln!("restart-service: {e}");
                std::process::exit(1);
            }
        },
        Command::Zidx { action } => {
            let result = match action {
                ZidxAction::Build { zip, out } => run_zidx_build(zip, out),
                ZidxAction::Ls { zidx, path, depth } => run_zidx_ls(zidx, path, depth),
                ZidxAction::Stat { zidx, path } => run_zidx_stat(zidx, path),
            };
            if let Err(e) = result {
                eprintln!("zidx error: {e}");
                std::process::exit(1);
            }
        }
    }
}

/// Checks the config before handing it to a service manager, which would
/// otherwise only show a service that keeps failing to start.
fn install_service(config_path: &std::path::Path, scope: service::Scope) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let config_path = config_path
        .canonicalize()
        .map_err(|e| anyhow::anyhow!("cannot find the config {}: {e}", config_path.display()))?;
    #[cfg(windows)]
    let config_path = config::without_verbatim(config_path);
    let cfg = config::load(&config_path)?;
    let errors = config::validate(&cfg);
    if !errors.is_empty() {
        anyhow::bail!("the config has errors:\n  {}", errors.join("\n  "));
    }
    let installed = service::install(&exe, &config_path, scope)?;
    let how = match scope {
        service::Scope::User => "for this user",
        service::Scope::System => "for all users",
    };
    println!(
        "Service '{}' installed {how} and started.",
        service::SERVICE_NAME
    );
    if let Some(file) = installed.file {
        println!("  {}", file.display());
    }
    for note in installed.notes {
        println!("  {note}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// zidx helpers
// ---------------------------------------------------------------------------

fn run_zidx_build(
    zip_path: std::path::PathBuf,
    out_path: Option<std::path::PathBuf>,
) -> anyhow::Result<()> {
    let out_path = out_path.unwrap_or_else(|| zip_path.with_extension("zidx"));
    let count = ZidxBuilder::build(&zip_path, &out_path).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("wrote {} ({} nodes)", out_path.display(), count,);
    Ok(())
}

fn run_zidx_ls(zidx_path: std::path::PathBuf, path: String, max_depth: u32) -> anyhow::Result<()> {
    let idx = ZidxIndex::open(&zidx_path).map_err(|e| anyhow::anyhow!("{e}"))?;

    let start_id = if path.is_empty() {
        0
    } else {
        idx.lookup(&path)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .ok_or_else(|| anyhow::anyhow!("path not found: {path}"))?
    };

    zidx_print_tree(&idx, start_id, 0, max_depth)?;
    Ok(())
}

fn zidx_print_tree(
    idx: &ZidxIndex,
    node_id: u32,
    indent: u32,
    max_depth: u32,
) -> anyhow::Result<()> {
    let node = idx.node(node_id).map_err(|e| anyhow::anyhow!("{e}"))?;
    let name = idx.name(&node).map_err(|e| anyhow::anyhow!("{e}"))?;
    let prefix = "  ".repeat(indent as usize);

    if node.kind == 1 {
        println!("{prefix}{name}/");
        if max_depth == 0 || indent < max_depth {
            for child in idx.children(node_id) {
                let child_id = child.map_err(|e| anyhow::anyhow!("{e}"))?;
                zidx_print_tree(idx, child_id, indent + 1, max_depth)?;
            }
        }
    } else {
        println!(
            "{prefix}{name}  {} [{}]",
            zidx_fmt_size(node.uncompressed_size),
            zidx_compression_name(node.compression),
        );
    }
    Ok(())
}

fn run_zidx_stat(zidx_path: std::path::PathBuf, path: String) -> anyhow::Result<()> {
    let idx = ZidxIndex::open(&zidx_path).map_err(|e| anyhow::anyhow!("{e}"))?;
    let node_id = idx
        .lookup(&path)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .ok_or_else(|| anyhow::anyhow!("path not found: {path}"))?;
    let node = idx.node(node_id).map_err(|e| anyhow::anyhow!("{e}"))?;
    let name = idx.name(&node).map_err(|e| anyhow::anyhow!("{e}"))?;

    println!("name:                 {name}");
    println!(
        "kind:                 {}",
        if node.kind == 1 { "directory" } else { "file" }
    );
    println!("node_id:              {node_id}");
    println!("parent_id:            {}", node.parent);
    println!(
        "uncompressed_size:    {}",
        zidx_fmt_size(node.uncompressed_size)
    );
    println!(
        "compressed_size:      {}",
        zidx_fmt_size(node.compressed_size)
    );
    if node.uncompressed_size > 0 {
        let ratio = node.compressed_size as f64 / node.uncompressed_size as f64 * 100.0;
        println!("compression_ratio:    {ratio:.1}%");
    }
    println!(
        "compression_method:   {}",
        zidx_compression_name(node.compression)
    );
    println!("local_header_offset:  {}", node.local_header_offset);
    Ok(())
}

fn zidx_fmt_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    match bytes {
        b if b >= GB => format!("{:.2} GB", b as f64 / GB as f64),
        b if b >= MB => format!("{:.2} MB", b as f64 / MB as f64),
        b if b >= KB => format!("{:.2} KB", b as f64 / KB as f64),
        b => format!("{b} B"),
    }
}

fn zidx_compression_name(method: u16) -> &'static str {
    match method {
        0 => "stored",
        8 => "deflated",
        _ => "unknown",
    }
}
