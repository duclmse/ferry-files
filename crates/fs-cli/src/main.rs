mod config;
mod tui;

use fs_protocol::ipc_client::{IpcClient, IpcClientError};
use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse, SearchHitDto, SearchResponse};
use fs_protocol::{attrib, efu};

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "fs", version = env!("BUILD_VERSION"), about = "Client for the fs search daemon")]
struct Cli {
    /// The daemon's config file, for its socket; without it, config.toml in
    /// this folder if there is one, else the default socket
    #[arg(short, long)]
    config: Option<std::path::PathBuf>,

    #[command(subcommand)]
    command: Command,
}

// Parsed once per process, so boxing the large `Search` variant buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    /// Search the index (requires daemon to be running)
    Search {
        /// Name pattern or query expression; omit to match all (combine with filter flags)
        #[arg(default_value = "")]
        query: String,
        #[arg(short, long, default_value = "100")]
        limit: u32,
        #[arg(long, default_value = "0")]
        offset: u32,
        #[arg(long)]
        json: bool,
        /// Filter by extension(s). Repeat or comma-separate: --ext rs,toml
        #[arg(short = 'e', long = "ext", value_delimiter = ',')]
        ext: Vec<String>,
        /// Only what is inside this folder (e.g. --path C:/projects)
        #[arg(long)]
        path: Option<String>,
        /// Filter by parent directory name or path
        #[arg(long)]
        parent: Option<String>,
        /// Filter by file size (e.g. >1mb, <=500kb, large)
        #[arg(long)]
        size: Option<String>,
        /// Filter by date modified (e.g. today, last7days, 2024-01-01)
        #[arg(long)]
        modified: Option<String>,
        /// Filter by date created (e.g. thismonth, 2024-01-01)
        #[arg(long)]
        created: Option<String>,
        /// Full-text content search
        #[arg(long)]
        content: Option<String>,
        /// Fuzzy filename match (nucleo scorer)
        #[arg(long)]
        fuzzy: Option<String>,
        /// Filter by regex pattern applied to the full path
        #[arg(long)]
        regex: Option<String>,
        /// Return only files (exclude directories)
        #[arg(long)]
        files_only: bool,
        /// Return only directories
        #[arg(long)]
        dirs_only: bool,
        /// Return only inner archive entries
        #[arg(long)]
        archive_only: bool,
        /// Write the results to this file as an Everything file list (.efu)
        /// instead of printing them; --limit and --offset still apply
        #[arg(long, value_name = "FILE")]
        efu: Option<std::path::PathBuf>,
    },

    /// Show which daemon answers: its process, version, uptime, files and
    /// extensions
    Info,

    /// Print the end of the daemon's newest log file
    Logs {
        /// How many lines
        #[arg(short = 'n', long, default_value = "40")]
        lines: usize,
        /// Keep printing what it writes, until interrupted
        #[arg(short, long)]
        follow: bool,
    },

    /// Show index statistics
    Stats,

    /// Show where the daemon's memory goes: the process as the system counts
    /// it, and the index's parts, used and allocated, per file
    Memory {
        /// Print the report as JSON
        #[arg(long)]
        json: bool,
    },

    /// Show how many files a folder holds at any depth and their size, from
    /// the index, and the folders under it the exclusions leave out
    Size {
        /// The folder, as the index names it
        path: std::path::PathBuf,
        /// Print the answer as JSON
        #[arg(long)]
        json: bool,
    },

    /// Tidy the index: drop what the config no longer covers (paths the
    /// exclusions leave out, outside every watch path and file list, inside
    /// archives that are gone) and give back the room removed entries hold
    Tidy,

    /// Trigger a re-index
    Reindex {
        #[arg(long)]
        full: bool,
    },

    /// Open a file via the daemon
    Open { path: String },

    /// Launch the interactive TUI
    Tui,

    /// Send a command to an extension (e.g. `fs ext sftpd status`)
    Ext {
        /// Extension name
        name: String,
        /// Command to run
        command: String,
    },

    /// Print what changes in the daemon as it happens, one line each, until
    /// interrupted
    Events {
        /// Only these kinds: watch_paths, root, applied (comma-separated)
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
    },

    /// List, add or remove the folders the daemon indexes and watches
    Watch {
        #[command(subcommand)]
        action: Option<WatchAction>,
    },

    /// List, add or remove the folders whose code the daemon indexes, for
    /// Ferry's Find in folder
    Code {
        #[command(subcommand)]
        action: Option<CodeAction>,
    },

    /// Show or change the daemon's config while it runs; it reads its
    /// config file only at startup
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Print the config file, or one key's value (the default)
    Get {
        /// A dotted key, as in search.default_limit
        key: Option<String>,
    },
    /// Set a key to a TOML value: 200, true, "text", ["zip"]; other text is
    /// taken as a string
    Set { key: String, value: String },
    /// Remove a key from the file, so its default applies
    Unset { key: String },
    /// Apply the daemon's config file after editing it by hand
    Reload,
    /// Replace the daemon's config file with this file
    Replace { file: std::path::PathBuf },
}

#[derive(Subcommand)]
enum WatchAction {
    /// List the watch paths (the default)
    List,
    /// Add a folder; the daemon crawls it, then watches it
    Add { path: std::path::PathBuf },
    /// Remove a watch path; its entries stay in the index unless --forget
    Remove {
        path: std::path::PathBuf,
        /// Remove its entries from the index too
        #[arg(long)]
        forget: bool,
    },
}

#[derive(Subcommand)]
enum CodeAction {
    /// List the code folders (the default)
    List,
    /// Add a folder, which has to be in a watch path
    Add { path: std::path::PathBuf },
    /// Remove a code folder and its part of the index; no file is touched
    Remove { path: std::path::PathBuf },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    match cli.command {
        Command::Search {
            query,
            limit,
            offset,
            json,
            ext,
            path,
            parent,
            size,
            modified,
            created,
            content,
            fuzzy,
            regex,
            files_only,
            dirs_only,
            archive_only,
            efu,
        } => {
            let opts = SearchOpts {
                ext,
                path,
                parent,
                size,
                modified,
                created,
                content,
                fuzzy,
                regex,
                files_only,
                dirs_only,
                archive_only,
            };
            let output = match efu {
                Some(file) => Output::Efu(file),
                None if json => Output::Json,
                None => Output::Paths,
            };
            if let Err(e) = run_search(cli.config, query, limit, offset, output, opts).await {
                eprintln!("search error: {e}");
                std::process::exit(1);
            }
        }
        Command::Info => {
            if let Err(e) = run_info(cli.config).await {
                eprintln!("info error: {e}");
                std::process::exit(1);
            }
        }
        Command::Logs { lines, follow } => {
            if let Err(e) = run_logs(cli.config, lines, follow).await {
                eprintln!("logs error: {e}");
                std::process::exit(1);
            }
        }
        Command::Size { path, json } => {
            if let Err(e) = run_size(cli.config, &path, json).await {
                eprintln!("size error: {e}");
                std::process::exit(1);
            }
        }
        Command::Memory { json } => {
            if let Err(e) = run_memory(cli.config, json).await {
                eprintln!("memory error: {e}");
                std::process::exit(1);
            }
        }
        Command::Stats => {
            if let Err(e) = run_stats(cli.config).await {
                eprintln!("stats error: {e}");
                std::process::exit(1);
            }
        }
        Command::Tidy => {
            if let Err(e) = run_tidy(cli.config).await {
                eprintln!("tidy error: {e}");
                std::process::exit(1);
            }
        }
        Command::Reindex { full } => {
            if let Err(e) = run_reindex(cli.config, full).await {
                eprintln!("reindex error: {e}");
                std::process::exit(1);
            }
        }
        Command::Open { path } => {
            if let Err(e) = run_open(cli.config, path).await {
                eprintln!("open error: {e}");
                std::process::exit(1);
            }
        }
        Command::Tui => {
            if let Err(e) = run_tui(cli.config).await {
                eprintln!("tui error: {e}");
                std::process::exit(1);
            }
        }
        Command::Ext { name, command } => {
            if let Err(e) = run_extension(cli.config, &name, &command).await {
                eprintln!("extension error: {e}");
                std::process::exit(1);
            }
        }
        Command::Events { kinds } => {
            if let Err(e) = run_events(cli.config, &kinds).await {
                eprintln!("events error: {e}");
                std::process::exit(1);
            }
        }
        Command::Watch { action } => {
            if let Err(e) = run_watch(cli.config, action.unwrap_or(WatchAction::List)).await {
                eprintln!("watch error: {e}");
                std::process::exit(1);
            }
        }
        Command::Code { action } => {
            if let Err(e) = run_code(cli.config, action.unwrap_or(CodeAction::List)).await {
                eprintln!("code error: {e}");
                std::process::exit(1);
            }
        }
        Command::Config { action } => {
            let action = action.unwrap_or(ConfigAction::Get { key: None });
            if let Err(e) = run_config(cli.config, action).await {
                eprintln!("config error: {e}");
                std::process::exit(1);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// IPC client helpers
// ---------------------------------------------------------------------------

/// `--path`'s clause: `under:` reads only the folder's own entries. A
/// separator before the closing quote would escape it, and fsd adds one; a
/// root needs no clause, and a name with a quote stays a `path:` term.
fn folder_clause(dir: &str) -> Option<String> {
    if dir.contains('"') {
        return Some(format!("path:{dir}"));
    }
    let dir = dir.trim_end_matches(['/', '\\']);
    (!dir.is_empty()).then(|| format!("under:\"{dir}\""))
}

async fn ipc_client_for(config_path: Option<std::path::PathBuf>) -> anyhow::Result<IpcClient> {
    let ipc_path = config::ipc_path(config_path.as_deref())?;
    IpcClient::connect(&ipc_path)
        .await
        .map_err(|e| anyhow::anyhow!("ipc connect to {}: {e}", ipc_path.display()))
}

enum Output {
    Paths,
    Json,
    Efu(std::path::PathBuf),
}

struct SearchOpts {
    ext: Vec<String>,
    path: Option<String>,
    parent: Option<String>,
    size: Option<String>,
    modified: Option<String>,
    created: Option<String>,
    content: Option<String>,
    fuzzy: Option<String>,
    regex: Option<String>,
    files_only: bool,
    dirs_only: bool,
    archive_only: bool,
}

async fn run_search(
    config_path: Option<std::path::PathBuf>,
    query: String,
    limit: u32,
    offset: u32,
    output: Output,
    opts: SearchOpts,
) -> anyhow::Result<()> {
    let mut clauses: Vec<String> = Vec::new();

    if !opts.ext.is_empty() {
        clauses.push(format!("ext:{}", opts.ext.join(";")));
    }
    if let Some(p) = opts.path {
        clauses.extend(folder_clause(&p));
    }
    if let Some(p) = opts.parent {
        clauses.push(format!("parent:{p}"));
    }
    if let Some(s) = opts.size {
        clauses.push(format!("size:{s}"));
    }
    if let Some(d) = opts.modified {
        clauses.push(format!("dm:{d}"));
    }
    if let Some(d) = opts.created {
        clauses.push(format!("dc:{d}"));
    }
    if let Some(c) = opts.content {
        clauses.push(format!("content:{c}"));
    }
    if let Some(f) = opts.fuzzy {
        clauses.push(format!("fuzzy:{f}"));
    }
    if let Some(r) = opts.regex {
        clauses.push(format!("path: regex:{r}"));
    }
    // Modifier flags: inject a dummy `*` term so the modifier emits its SQL condition
    if opts.files_only {
        clauses.push("file: *".into());
    }
    if opts.dirs_only {
        clauses.push("folder: *".into());
    }
    if opts.archive_only {
        clauses.push("archive: *".into());
    }

    let query = match (query.is_empty(), clauses.is_empty()) {
        (true, true) => anyhow::bail!("specify a query or at least one filter flag"),
        (true, false) => clauses.join(" "),
        (false, true) => query,
        (false, false) => format!("{query} {}", clauses.join(" ")),
    };
    // A quoted `~` or variable reaches us unexpanded by the shell; fsd's account isn't ours.
    let query = fs_protocol::query_paths::expand(&query);

    let mut client = ipc_client_for(config_path).await?;
    if let Output::Efu(file) = output {
        let written = export_efu(&mut client, &query, limit, offset, &file).await?;
        eprintln!("wrote {written} entries to {}", file.display());
        return Ok(());
    }
    let sr = search_page(&mut client, &query, limit, offset).await?;
    if let Output::Json = output {
        println!("{}", serde_json::to_string_pretty(&sr)?);
    } else {
        for hit in &sr.hits {
            println!("{}", hit.path);
        }
        eprintln!("{} hit(s) (total: {})", sr.hits.len(), sr.total_hits);
        if sr.capped {
            eprintln!("there may be more: the search stopped at search.max_filter_candidates");
        }
    }
    Ok(())
}

async fn search_page(
    client: &mut IpcClient,
    query: &str,
    limit: u32,
    offset: u32,
) -> anyhow::Result<SearchResponse> {
    let resp = client
        .request(IpcRequest::Search {
            query: query.to_owned(),
            limit,
            offset,
        })
        .await
        .map_err(said)?;
    match resp {
        IpcResponse::Search(sr) => Ok(sr),
        IpcResponse::Error { message, .. } => anyhow::bail!("{message}"),
        other => anyhow::bail!("unexpected response: {other:?}"),
    }
}

/// Pages through the results, since the daemon caps one response at
/// `search.max_limit`, and writes them as one list.
async fn export_efu(
    client: &mut IpcClient,
    query: &str,
    limit: u32,
    offset: u32,
    file: &std::path::Path,
) -> anyhow::Result<u32> {
    const PAGE: u32 = 1000;
    let mut text = efu::HEADER.to_owned();
    let mut written = 0;
    loop {
        let want = (limit - written).min(PAGE);
        if want == 0 {
            break;
        }
        let sr = search_page(client, query, want, offset + written).await?;
        for hit in &sr.hits {
            efu::write_entry(&mut text, &efu_entry(hit));
        }
        let got = sr.hits.len() as u32;
        written += got;
        // total_hits counts only as far as the page asked for, so it can't say there are more.
        if got < want {
            break;
        }
    }
    std::fs::write(file, text)
        .map_err(|e| anyhow::anyhow!("cannot write {}: {e}", file.display()))?;
    Ok(written)
}

fn efu_entry(hit: &SearchHitDto) -> efu::Entry {
    let folder = if hit.is_dir {
        attrib::WINDOWS_DIRECTORY
    } else {
        0
    };
    efu::Entry {
        path: hit.path.clone(),
        // Folders have no size of their own in the index.
        size: (!hit.is_dir).then_some(hit.size_bytes),
        // 0 is the index's "unknown".
        mtime: (hit.mtime > 0).then_some(hit.mtime),
        ctime: (hit.ctime > 0).then_some(hit.ctime),
        attributes: Some(attrib::to_windows(hit.attrib_bitmask) | folder),
    }
}

async fn run_stats(config_path: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let mut client = ipc_client_for(config_path).await?;
    let resp = client.request(IpcRequest::Stats).await.map_err(said)?;

    if let IpcResponse::Stats(s) = resp {
        println!("files:           {}", s.total_files);
        println!("dirs:            {}", s.total_dirs);
        println!("content indexed: {}", s.content_indexed);
        println!("archive entries: {}", s.archive_entries_indexed);
        println!("archives:        {}", s.archives_crawled);
        println!("events:          {}", s.events_processed);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        println!("last crawl:      {}", crawl_age(s.last_crawl_secs, now));
    }
    Ok(())
}

async fn run_memory(config_path: Option<std::path::PathBuf>, json: bool) -> anyhow::Result<()> {
    let mut client = ipc_client_for(config_path).await?;
    match client.request(IpcRequest::Memory).await.map_err(said)? {
        IpcResponse::Memory(m) if json => println!("{}", serde_json::to_string_pretty(&m)?),
        IpcResponse::Memory(m) => print!("{}", memory_lines(&m)),
        other => anyhow::bail!("unexpected answer: {other:?}"),
    }
    Ok(())
}

async fn run_size(
    config_path: Option<std::path::PathBuf>,
    path: &std::path::Path,
    json: bool,
) -> anyhow::Result<()> {
    let path = std::path::absolute(path)?.to_string_lossy().into_owned();
    let mut client = ipc_client_for(config_path).await?;
    let asked = std::time::Instant::now();
    let r = match client
        .request(IpcRequest::FolderSize { path })
        .await
        .map_err(said)?
    {
        IpcResponse::FolderSize(r) => r,
        other => anyhow::bail!("unexpected answer: {other:?}"),
    };
    let took = asked.elapsed();
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    if !r.indexed && r.skipped.is_empty() {
        anyhow::bail!("that folder isn't in the index");
    }
    println!(
        "{} files in {} folders, {} ({} ms)",
        r.files,
        r.folders,
        bytes_text(r.bytes),
        took.as_millis()
    );
    for d in &r.skipped {
        println!("not indexed: {d}");
    }
    Ok(())
}

/// `n` bytes, in the largest unit that keeps it at 1 or more.
fn bytes_text(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if v < 10.0 {
        format!("{v:.1} {}", UNITS[unit])
    } else {
        format!("{v:.0} {}", UNITS[unit])
    }
}

/// The report as a table: the process, then each part of the index with
/// what it uses and holds, and per file indexed.
fn memory_lines(m: &fs_protocol::ipc_protocol::MemoryReport) -> String {
    let known = |n: u64| {
        if n == 0 {
            "unknown".to_owned()
        } else {
            bytes_text(n)
        }
    };
    let per = |n: u64| match m.entries {
        0 => "-".to_owned(),
        e => format!("{:.1} B", n as f64 / e as f64),
    };
    let mut out = format!(
        "process:      {} (peak {})\n\
         store:        {}, {} entries ({} removed, not compacted yet; {} with a side row)\n\
         full text:    {} documents{}{}\n",
        known(m.process_bytes),
        known(m.peak_bytes),
        m.store,
        m.entries,
        m.dead_entries,
        m.wide_entries,
        m.fulltext_docs,
        match m.fulltext_unseen {
            0 => String::new(),
            n => format!(", {n} added not searchable yet"),
        },
        if m.fulltext_dirty {
            ", changes not committed yet"
        } else {
            ""
        },
    );
    if m.parts.is_empty() {
        return out;
    }
    out.push_str(&format!(
        "\n{:<14}{:>10}{:>10}{:>11}{:>11}\n",
        "part", "used", "held", "spare", "per file"
    ));
    let (mut used, mut held) = (0u64, 0u64);
    for p in &m.parts {
        used += p.used_bytes;
        held += p.held_bytes;
        out.push_str(&format!(
            "{:<14}{:>10}{:>10}{:>11}{:>11}\n",
            p.name,
            bytes_text(p.used_bytes),
            bytes_text(p.held_bytes),
            bytes_text(p.held_bytes.saturating_sub(p.used_bytes)),
            per(p.held_bytes),
        ));
    }
    out.push_str(&format!(
        "{:<14}{:>10}{:>10}{:>11}{:>11}\n",
        "index",
        bytes_text(used),
        bytes_text(held),
        bytes_text(held.saturating_sub(used)),
        per(held),
    ));
    if m.process_bytes > held {
        out.push_str(&format!(
            "{:<14}{:>10}{:>10}{:>11}{:>11}\n",
            "the rest",
            "",
            bytes_text(m.process_bytes - held),
            "",
            per(m.process_bytes - held),
        ));
        out.push_str(
            "\nthe rest: the program, its threads' stacks, the allocator's own and freed\n\
             memory, the full-text index's buffers and searches in progress.\n",
        );
    }
    out
}

/// An IPC error in plain words: a version mismatch says which side is older.
fn said(e: IpcClientError) -> anyhow::Error {
    use fs_protocol::ipc_protocol::{DecodeError, PROTOCOL_VERSION};
    match e {
        IpcClientError::Decode(DecodeError::VersionMismatch(v)) => anyhow::anyhow!(
            "the daemon speaks protocol version {v} and this fs {PROTOCOL_VERSION}; {}",
            if v < PROTOCOL_VERSION {
                "update or restart the daemon"
            } else {
                "update fs"
            }
        ),
        e => anyhow::anyhow!("{e}"),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn daemon_info(
    config_path: Option<std::path::PathBuf>,
) -> anyhow::Result<fs_protocol::ipc_protocol::DaemonInfo> {
    let mut client = ipc_client_for(config_path).await?;
    match client.request(IpcRequest::Info).await.map_err(said)? {
        IpcResponse::Info(i) => Ok(i),
        other => Err(anyhow::anyhow!("unexpected answer: {other:?}")),
    }
}

async fn run_info(config_path: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let file = config::file_used(config_path.as_deref());
    let info = daemon_info(config_path).await?;
    print!("{}", info_lines(&info, unix_now()));
    // The socket is shared by name: another daemon may have taken it.
    if let Some(file) = file {
        let mine = std::fs::canonicalize(&file).unwrap_or(file);
        let theirs = std::fs::canonicalize(&info.config_path)
            .unwrap_or_else(|_| info.config_path.clone().into());
        if mine != theirs {
            eprintln!(
                "note: this daemon was started with {}, not {}",
                theirs.display(),
                mine.display()
            );
        }
    }
    Ok(())
}

fn info_lines(i: &fs_protocol::ipc_protocol::DaemonInfo, now: u64) -> String {
    let started = match crawl_age(i.started_secs, now).as_str() {
        "never" => "unknown".to_owned(),
        ago => ago.replace(" ago", ""),
    };
    let mut out = format!(
        "pid:         {}\n\
         version:     {}, protocol {}\n\
         running for: {started}\n\
         runs as:     {}\n\
         config:      {}\n\
         data:        {}\n\
         logs:        {}\n\
         socket:      {}\n\
         store:       {}\n\
         extensions:  {}\n",
        i.pid,
        i.version,
        i.protocol,
        if i.system_service {
            "a system service, for every user"
        } else {
            "its user"
        },
        i.config_path,
        i.data_dir,
        i.log_dir,
        i.ipc_path,
        i.store_mode,
        if i.extensions.is_empty() {
            "none".to_owned()
        } else {
            i.extensions.join(", ")
        },
    );
    for p in &i.extension_problems {
        out.push_str(&format!("not loaded:  {p}\n"));
    }
    let words = match (i.full_disk_access, i.kept_out.is_empty()) {
        (None, true) => None,
        (Some(true), true) => Some("yes"),
        (Some(true), false) => Some("yes, since it started: restart it to index what it left out"),
        (Some(false), _) => {
            Some("no: give it in System Settings > Privacy & Security, then restart it")
        }
        (None, false) => {
            Some("can't tell: give it in System Settings > Privacy & Security, then restart it")
        }
    };
    if let Some(words) = words {
        out.push_str(&format!("full disk:   {words}\n"));
    }
    for p in &i.kept_out {
        out.push_str(&format!("left out:    {p}\n"));
    }
    out
}

/// The newest file in `dir`: the daemon's log rolls over daily.
fn newest_log(dir: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .map_err(|e| anyhow::anyhow!("{}: {e}", dir.display()))?
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, e.path()))
        })
        .max()
        .map(|(_, p)| p)
        .ok_or_else(|| anyhow::anyhow!("no log files in {}", dir.display()))
}

/// The last `n` lines of `text`.
fn last_lines(text: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    let body = text.strip_suffix('\n').unwrap_or(text);
    match body.rmatch_indices('\n').nth(n - 1) {
        Some((at, _)) => &text[at + 1..],
        None => text,
    }
}

async fn run_logs(
    config_path: Option<std::path::PathBuf>,
    lines: usize,
    follow: bool,
) -> anyhow::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let dir = std::path::PathBuf::from(daemon_info(config_path).await?.log_dir);
    let mut path = newest_log(&dir)?;
    let text = std::fs::read(&path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&text);
    print!("{}", last_lines(&text, lines));
    if !follow {
        return Ok(());
    }
    let mut at = text.len() as u64;
    let mut out = std::io::stdout();
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        // A new day's file: printed from its start.
        if let Ok(newer) = newest_log(&dir)
            && newer != path
        {
            path = newer;
            at = 0;
        }
        let Ok(mut f) = std::fs::File::open(&path) else {
            continue;
        };
        let len = f.metadata().map_or(0, |m| m.len());
        if len < at {
            at = 0;
        }
        if len == at {
            continue;
        }
        f.seek(SeekFrom::Start(at))?;
        let mut more = Vec::new();
        f.take(len - at).read_to_end(&mut more)?;
        at = len;
        out.write_all(&more)?;
        out.flush()?;
    }
}

/// `last_crawl` is the Unix time the daemon's last full crawl finished.
fn crawl_age(last_crawl: u64, now: u64) -> String {
    if last_crawl == 0 {
        return "never".into();
    }
    let s = now.saturating_sub(last_crawl);
    let (d, h, m) = (s / 86_400, s / 3_600 % 24, s / 60 % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{s}s ago"),
        (0, 0, _) => format!("{m}m {}s ago", s % 60),
        (0, _, _) => format!("{h}h {m}m ago"),
        _ => format!("{d}d {h}h ago"),
    }
}

async fn run_tidy(config_path: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let mut client = ipc_client_for(config_path).await?;
    match client.request(IpcRequest::Tidy).await.map_err(said)? {
        IpcResponse::Tidied(t) => {
            println!("excluded paths removed:  {}", t.excluded);
            println!("outside paths removed:   {}", t.outside);
            println!("gone archives' entries:  {}", t.archives);
            println!("removed entries freed:   {}", t.compacted);
            println!("took:                    {:.1}s", t.millis as f64 / 1000.0);
        }
        other => anyhow::bail!("unexpected answer: {other:?}"),
    }
    Ok(())
}

async fn run_reindex(config_path: Option<std::path::PathBuf>, full: bool) -> anyhow::Result<()> {
    let mut client = ipc_client_for(config_path).await?;
    let resp = client
        .request(IpcRequest::Reindex { full })
        .await
        .map_err(said)?;

    if let IpcResponse::Reindex { accepted } = resp {
        if accepted {
            println!("reindex accepted");
        } else {
            eprintln!("reindex rejected by daemon");
            std::process::exit(1);
        }
    }
    Ok(())
}

async fn run_open(config_path: Option<std::path::PathBuf>, path: String) -> anyhow::Result<()> {
    let mut client = ipc_client_for(config_path).await?;
    let resp = client
        .request(IpcRequest::Open { path })
        .await
        .map_err(said)?;

    if let IpcResponse::Open { opened, temp_path } = resp {
        if opened {
            if let Some(p) = temp_path {
                println!("opened: {p}");
            } else {
                println!("opened");
            }
        } else {
            eprintln!("daemon could not open the file");
            std::process::exit(1);
        }
    }
    Ok(())
}

async fn run_tui(config_path: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let ipc_path = config::ipc_path(config_path.as_deref())?;
    tui::run(&ipc_path).await
}

async fn run_extension(
    config_path: Option<std::path::PathBuf>,
    name: &str,
    command: &str,
) -> anyhow::Result<()> {
    let mut client = ipc_client_for(config_path).await?;
    let resp = client
        .request(IpcRequest::Extension {
            name: name.to_owned(),
            command: command.to_owned(),
        })
        .await
        .map_err(said)?;

    if let IpcResponse::Extension { output } = resp {
        println!("{output}");
    }
    Ok(())
}

async fn run_events(
    config_path: Option<std::path::PathBuf>,
    kinds: &[String],
) -> anyhow::Result<()> {
    use fs_protocol::ipc_protocol::NoticeKind;
    let kinds = kinds
        .iter()
        .map(|k| NoticeKind::parse(k).ok_or_else(|| anyhow::anyhow!("unknown kind: {k}")))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut client = ipc_client_for(config_path).await?;
    client
        .request(IpcRequest::Subscribe { kinds })
        .await
        .map_err(said)?;
    loop {
        let n = client.next_notice().await.map_err(said)?;
        println!("{}", notice_line(&n));
    }
}

fn notice_line(n: &fs_protocol::ipc_protocol::Notice) -> String {
    use fs_protocol::ipc_protocol::Notice;
    match n {
        Notice::WatchPaths { roots } => format!("watch paths: {}", roots.join(", ")),
        Notice::Root {
            root,
            state,
            entries,
        } => format!(
            "{root}: {} ({} entries)",
            state.label(),
            group_thousands(*entries)
        ),
        Notice::Applied { events, folders } => {
            format!("{events} changes in {}", folders.join(", "))
        }
        Notice::Lagged(missed) => format!("missed {missed} notices"),
    }
}

/// One line per watch path: the path, its crawl state and entry count,
/// the paths padded to one width.
fn watch_table(r: &fs_protocol::ipc_protocol::RootsResponse) -> String {
    let width = r.roots.iter().map(|p| p.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for (i, root) in r.roots.iter().enumerate() {
        match r.status.get(i) {
            Some(s) => out.push_str(&format!(
                "{root:<width$}  {:<8}  {} entries crawled\n",
                s.state.label(),
                group_thousands(s.entries)
            )),
            None => out.push_str(&format!("{root}\n")),
        }
    }
    out
}

fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

async fn run_watch(
    config_path: Option<std::path::PathBuf>,
    action: WatchAction,
) -> anyhow::Result<()> {
    // The daemon resolves paths from its own working folder, not this one.
    let absolute = |p: std::path::PathBuf| -> anyhow::Result<String> {
        let p = std::path::absolute(&p)?;
        Ok(p.to_string_lossy().into_owned())
    };
    let request = match action {
        WatchAction::List => IpcRequest::Roots,
        WatchAction::Add { path } => IpcRequest::WatchAdd {
            path: absolute(path)?,
        },
        WatchAction::Remove { path, forget } => IpcRequest::WatchRemove {
            path: absolute(path)?,
            forget,
        },
    };
    let mut client = ipc_client_for(config_path).await?;
    let resp = client.request(request).await.map_err(said)?;
    if let IpcResponse::Roots(r) = resp {
        if r.roots.is_empty() {
            eprintln!("no watch paths");
        }
        print!("{}", watch_table(&r));
    }
    Ok(())
}

/// One line per code folder: the path, its state, and what's indexed of it.
fn code_table(folders: &[fs_protocol::code::CodeFolder]) -> String {
    use fs_protocol::code::CodeState;
    let width = folders
        .iter()
        .map(|f| f.path.chars().count())
        .max()
        .unwrap_or(0);
    folders
        .iter()
        .map(|f| {
            let state = match f.state {
                CodeState::Ready => "ready",
                CodeState::Offline => "offline",
                _ => "reading",
            };
            format!(
                "{:<width$}  {state:<8}  {} files, {}, index {}\n",
                f.path,
                group_thousands(f.files),
                bytes_text(f.bytes),
                bytes_text(f.disk_bytes),
            )
        })
        .collect()
}

async fn run_code(
    config_path: Option<std::path::PathBuf>,
    action: CodeAction,
) -> anyhow::Result<()> {
    // The daemon resolves paths from its own working folder, not this one.
    let absolute = |p: std::path::PathBuf| -> anyhow::Result<String> {
        Ok(std::path::absolute(&p)?.to_string_lossy().into_owned())
    };
    let request = match action {
        CodeAction::List => IpcRequest::CodeFolders,
        CodeAction::Add { path } => IpcRequest::CodeAdd {
            path: absolute(path)?,
        },
        CodeAction::Remove { path } => IpcRequest::CodeRemove {
            path: absolute(path)?,
        },
    };
    let mut client = ipc_client_for(config_path).await?;
    let resp = client.request(request).await.map_err(said)?;
    if let IpcResponse::CodeFolders(folders) = resp {
        if folders.is_empty() {
            eprintln!("no code folders");
        }
        print!("{}", code_table(&folders));
    }
    Ok(())
}

async fn run_config(
    config_path: Option<std::path::PathBuf>,
    action: ConfigAction,
) -> anyhow::Result<()> {
    use fs_protocol::ipc_protocol::ConfigChange;
    let request = match action {
        ConfigAction::Get { key } => IpcRequest::ConfigGet { key },
        ConfigAction::Set { key, value } => IpcRequest::ConfigChange {
            change: ConfigChange::Set { key, value },
        },
        ConfigAction::Unset { key } => IpcRequest::ConfigChange {
            change: ConfigChange::Unset { key },
        },
        ConfigAction::Reload => IpcRequest::ConfigChange {
            change: ConfigChange::Reload,
        },
        ConfigAction::Replace { file } => IpcRequest::ConfigChange {
            change: ConfigChange::Replace {
                text: std::fs::read_to_string(&file)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?,
            },
        },
    };
    let mut client = ipc_client_for(config_path).await?;
    let resp = client.request(request).await.map_err(said)?;
    match resp {
        IpcResponse::Config(v) if v.from_file => println!("{}", v.text.trim_end()),
        IpcResponse::Config(v) => println!("{}  (default)", v.text),
        IpcResponse::ConfigApplied(a) => print!("{}", applied_lines(&a)),
        _ => {}
    }
    Ok(())
}

fn applied_lines(a: &fs_protocol::ipc_protocol::ConfigApplied) -> String {
    let mut out = String::from("applied\n");
    if !a.restart.is_empty() {
        out.push_str(&format!("restart fsd to apply: {}\n", a.restart.join(", ")));
    }
    if !a.reloaded.is_empty() {
        out.push_str(&format!("reloaded: {}\n", a.reloaded.join(", ")));
    }
    for p in &a.problems {
        out.push_str(&format!("not reloaded: {p}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_sent_as_under_without_its_last_separator() {
        assert_eq!(
            folder_clause("/home/me/").as_deref(),
            Some(r#"under:"/home/me""#)
        );
        assert_eq!(
            folder_clause(r"C:\Program Files\").as_deref(),
            Some(r#"under:"C:\Program Files""#)
        );
        assert_eq!(folder_clause("/a b").as_deref(), Some(r#"under:"/a b""#));
        assert_eq!(folder_clause("/"), None);
        assert_eq!(folder_clause(r#"/a"b"#).as_deref(), Some(r#"path:/a"b"#));
    }

    #[test]
    fn memory_lines_show_each_part_per_file_and_the_rest() {
        use fs_protocol::ipc_protocol::{MemoryPart, MemoryReport};
        let m = MemoryReport {
            process_bytes: 600 << 20,
            peak_bytes: 700 << 20,
            store: "memory".into(),
            entries: 1 << 20,
            dead_entries: 3,
            wide_entries: 2,
            parts: vec![MemoryPart {
                name: "records".into(),
                used_bytes: 36 << 20,
                held_bytes: 40 << 20,
            }],
            fulltext_docs: 5,
            fulltext_unseen: 1,
            fulltext_dirty: true,
        };
        let out = memory_lines(&m);
        assert!(out.contains("600 MB (peak 700 MB)"), "{out}");
        assert!(out.contains("1048576 entries (3 removed"), "{out}");
        assert!(
            out.contains("1 added not searchable yet, changes not committed"),
            "{out}"
        );
        let records = out.lines().find(|l| l.starts_with("records")).unwrap();
        assert!(
            records.contains("36 MB") && records.contains("40 MB"),
            "{records}"
        );
        assert!(
            records.contains("4.0 MB") && records.ends_with("40.0 B"),
            "{records}"
        );
        let rest = out.lines().find(|l| l.starts_with("the rest")).unwrap();
        assert!(rest.contains("560 MB"), "{rest}");
        assert_eq!(bytes_text(512), "512 B");
        assert_eq!(bytes_text(1536), "1.5 KB");
    }

    #[test]
    fn info_names_the_daemon_and_its_files() {
        let i = fs_protocol::ipc_protocol::DaemonInfo {
            pid: 7,
            version: "0.1.0 (abc)".into(),
            protocol: 10,
            config_path: "/c/config.toml".into(),
            data_dir: "/c/index".into(),
            log_dir: "/c/logs".into(),
            ipc_path: "/tmp/fs.sock".into(),
            store_mode: "memory".into(),
            started_secs: 1_000,
            system_service: false,
            extensions: vec![],
            extension_problems: vec!["x: no manifest".into()],
            full_disk_access: Some(false),
            kept_out: vec!["/Users/me/Documents".into()],
        };
        let text = info_lines(&i, 1_000 + 3_660);
        assert!(text.starts_with("pid:         7\nversion:     0.1.0 (abc), protocol 10\n"));
        assert!(text.contains("running for: 1h 1m\n"));
        assert!(text.contains("config:      /c/config.toml\n"));
        assert!(text.contains("extensions:  none\nnot loaded:  x: no manifest\n"));
        assert!(text.contains("full disk:   no: "));
        assert!(text.ends_with("left out:    /Users/me/Documents\n"));
    }

    #[test]
    fn the_last_lines_of_a_log() {
        assert_eq!(last_lines("a\nb\nc\n", 2), "b\nc\n");
        assert_eq!(last_lines("a\nb\nc", 2), "b\nc");
        assert_eq!(last_lines("a\nb\n", 5), "a\nb\n");
        assert_eq!(last_lines("a\n", 0), "");
    }

    #[test]
    fn a_config_change_says_what_needs_a_restart() {
        let a = fs_protocol::ipc_protocol::ConfigApplied {
            restart: vec!["data_dir".into(), "watcher".into()],
            reloaded: vec!["rar2zip".into()],
            problems: vec!["sftpd: does not reload".into()],
        };
        assert_eq!(
            applied_lines(&a),
            "applied\nrestart fsd to apply: data_dir, watcher\nreloaded: rar2zip\n\
             not reloaded: sftpd: does not reload\n"
        );
    }

    #[test]
    fn notices_print_one_line_each() {
        use fs_protocol::ipc_protocol::{Notice, RootState};
        assert_eq!(
            notice_line(&Notice::Root {
                root: "/a".into(),
                state: RootState::Ready,
                entries: 1200
            }),
            "/a: ready (1,200 entries)"
        );
        assert_eq!(
            notice_line(&Notice::Applied {
                events: 3,
                folders: vec!["/a".into(), "/b".into()]
            }),
            "3 changes in /a, /b"
        );
    }

    #[test]
    fn watch_paths_print_as_a_table() {
        use fs_protocol::ipc_protocol::{RootState, RootStatus, RootsResponse};
        let r = RootsResponse {
            roots: vec!["C:/Users".into(), "D:/A".into()],
            crawled: true,
            status: vec![
                RootStatus {
                    state: RootState::Ready,
                    entries: 1_204_331,
                },
                RootStatus {
                    state: RootState::Crawling,
                    entries: 12,
                },
            ],
        };
        assert_eq!(
            watch_table(&r),
            "C:/Users  ready     1,204,331 entries crawled\nD:/A      crawling  12 entries crawled\n"
        );
    }

    fn hit(path: &str, is_dir: bool) -> SearchHitDto {
        SearchHitDto {
            path: path.into(),
            name: String::new(),
            extension: None,
            size_bytes: 7,
            mtime: 1_704_067_200,
            ctime: 0,
            is_dir,
            attrib_bitmask: attrib::HIDDEN | attrib::ARCHIVE,
            archive_path: None,
            snippet: None,
            is_symlink: false,
        }
    }

    #[test]
    fn crawl_age_reads_as_time_ago() {
        let now = 1_800_000_000;
        assert_eq!(crawl_age(0, now), "never");
        assert_eq!(crawl_age(now - 42, now), "42s ago");
        assert_eq!(crawl_age(now - 125, now), "2m 5s ago");
        assert_eq!(crawl_age(now - 3 * 3_600 - 60, now), "3h 1m ago");
        assert_eq!(crawl_age(now - 2 * 86_400 - 3_600, now), "2d 1h ago");
        // A clock set back since the crawl.
        assert_eq!(crawl_age(now + 10, now), "0s ago");
    }

    #[test]
    fn hits_become_everything_rows() {
        let file = efu_entry(&hit("/a/b.txt", false));
        assert_eq!(file.size, Some(7));
        assert_eq!(file.mtime, Some(1_704_067_200));
        assert_eq!(file.ctime, None, "0 is unknown, written empty");
        assert_eq!(file.attributes, Some(0x22));
        let folder = efu_entry(&hit("/a", true));
        assert_eq!(folder.size, None);
        assert!(folder.is_dir());
    }
}
