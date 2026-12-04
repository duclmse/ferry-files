use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh::client::{self, Handle};
use russh::keys::{load_secret_key, PrivateKeyWithHashAlg};
use russh::ChannelMsg;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::config::{Config, Destination};
use crate::convert::convert_to_bytes;
use crate::error::{AppError, Result};
use crate::hostkey::{self, HostKeyPolicy};
use crate::metrics::Metrics;
use crate::queue::Job;

const CHUNK: usize = 65536;

// ---------------------------------------------------------------------------
// russh client handler
// ---------------------------------------------------------------------------

struct SshHandler {
    host: String,
    port: u16,
    policy: HostKeyPolicy,
}

/// Carries the reason a host key was refused, which russh's own
/// `UnknownKey` error would lose.
#[derive(Debug)]
enum HandlerError {
    Ssh(russh::Error),
    HostKey(String),
}

impl From<russh::Error> for HandlerError {
    fn from(e: russh::Error) -> Self {
        Self::Ssh(e)
    }
}

impl std::fmt::Display for HandlerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ssh(e) => e.fmt(f),
            Self::HostKey(e) => f.write_str(e),
        }
    }
}

impl client::Handler for SshHandler {
    type Error = HandlerError;

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKey,
    ) -> std::result::Result<bool, Self::Error> {
        let (policy, host, port) = (self.policy.clone(), self.host.clone(), self.port);
        let key = server_public_key.clone();
        // Reads and may append to known_hosts.
        tokio::task::spawn_blocking(move || hostkey::verify(&policy, &host, port, &key))
            .await
            .map_err(|e| HandlerError::HostKey(e.to_string()))?
            .map_err(HandlerError::HostKey)?;
        Ok(true)
    }
}

// ---------------------------------------------------------------------------
// Disk strategy - zip already on disk, upload to all destinations
// ---------------------------------------------------------------------------

/// Upload `zip_path` to every destination. Returns `Ok(())` only when all
/// destinations succeed.
pub async fn transfer_all(
    zip_path: &Path,
    job: &Job,
    config: &Config,
    metrics: Arc<Metrics>,
    sem: Arc<Semaphore>,
    shutdown: CancellationToken,
) -> Result<()> {
    let mut errors = Vec::new();

    for dest in &config.destinations {
        let result = upload_with_retry(
            zip_path,
            dest,
            config,
            Arc::clone(&metrics),
            Arc::clone(&sem),
            shutdown.clone(),
        )
        .await;

        if let Err(e) = result {
            tracing::error!(job_id = %job.id, dest = %dest.host, "transfer failed: {e}");
            errors.push(format!("{}: {e}", dest.host));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Transfer(errors.join("; ")))
    }
}

async fn upload_with_retry(
    zip_path: &Path,
    dest: &Destination,
    config: &Config,
    metrics: Arc<Metrics>,
    sem: Arc<Semaphore>,
    shutdown: CancellationToken,
) -> Result<()> {
    let cfg = &config.transfer;
    let policy = config.host_key_policy(dest).map_err(AppError::Ssh)?;
    let base_delay = cfg.retry_delay_secs;

    for attempt in 0..=cfg.max_retries {
        let _permit = sem
            .acquire()
            .await
            .map_err(|e| AppError::Transfer(e.to_string()))?;

        // Hash the zip file once per attempt (re-reads on retry); it's streamed in pieces, never
        // held whole in memory.
        let local_hash = sha256_of_file(zip_path).await?;

        let result = upload_file_to_dest(
            zip_path,
            &local_hash,
            dest,
            &policy,
            cfg.bandwidth_limit_kbps,
        )
        .await;

        match result {
            Ok(bytes) => {
                metrics
                    .bytes_transferred
                    .fetch_add(bytes, Ordering::Relaxed);
                return Ok(());
            }
            Err(e) => {
                tracing::warn!(attempt, dest = %dest.host, "upload attempt failed: {e}");
                metrics.transfer_failures.fetch_add(1, Ordering::Relaxed);

                if attempt < cfg.max_retries {
                    let delay = backoff_secs(base_delay, attempt);
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                        _ = shutdown.cancelled() => {
                            return Err(AppError::Transfer("cancelled on shutdown".into()));
                        }
                    }
                } else {
                    return Err(e);
                }
            }
        }
    }
    unreachable!()
}

/// Upload the zip file at `local_path` to a single destination. Returns bytes sent.
async fn upload_file_to_dest(
    local_path: &Path,
    local_hash: &str,
    dest: &Destination,
    policy: &HostKeyPolicy,
    limit_kbps: u64,
) -> Result<u64> {
    let session = connect(dest, policy).await?;

    let remote = remote_path(dest, local_path);

    // Open SFTP and upload
    let channel = session
        .channel_open_session()
        .await
        .map_err(|e| AppError::Ssh(e.to_string()))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| AppError::Ssh(e.to_string()))?;
    let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| AppError::Ssh(e.to_string()))?;

    let file = tokio::fs::File::open(local_path)
        .await
        .map_err(AppError::Io)?;
    let bytes = upload_sftp(&sftp, &remote, file, limit_kbps).await?;
    drop(sftp);

    // Verify remote checksum over a fresh exec channel
    verify_checksum(&session, &remote, local_hash).await?;

    Ok(bytes)
}

// ---------------------------------------------------------------------------
// Stream strategy - convert in memory, upload, no zip on disk
// ---------------------------------------------------------------------------

/// Convert `src` directly into SFTP without writing a zip file to disk.
/// The source archive remains on disk until the remote checksum passes.
///
/// Phase 4 note: zip bytes are buffered in RAM before upload because
/// `zip::ZipWriter` requires `Seek`. A future upgrade to `async_zip` would
/// enable true pipe-based streaming with bounded memory.
pub async fn stream_convert_and_transfer(
    src: &Path,
    dest: &Destination,
    config: &Config,
    shutdown: CancellationToken,
) -> Result<()> {
    let policy = config.host_key_policy(dest).map_err(AppError::Ssh)?;
    for attempt in 0..=config.transfer.max_retries {
        let src_c = src.to_path_buf();
        let conv_cfg = config.conversion.clone();

        // Convert on a blocking thread (CPU-bound)
        let zip_bytes = tokio::task::spawn_blocking(move || convert_to_bytes(&src_c, &conv_cfg))
            .await
            .map_err(|e| AppError::Conversion(e.to_string()))??;

        let local_hash = sha256_of(&zip_bytes);

        // Derive remote filename (strip archive extension, add .zip)
        let zip_name = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("archive");
        let remote = format!("{}/{zip_name}.zip", dest.remote_path.trim_end_matches('/'));

        let result = async {
            let session = connect(dest, &policy).await?;

            let channel = session
                .channel_open_session()
                .await
                .map_err(|e| AppError::Ssh(e.to_string()))?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(|e| AppError::Ssh(e.to_string()))?;
            let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
                .await
                .map_err(|e| AppError::Ssh(e.to_string()))?;

            let upload_result = upload_sftp(
                &sftp,
                &remote,
                &zip_bytes[..],
                config.transfer.bandwidth_limit_kbps,
            )
            .await;
            drop(sftp);

            if let Err(e) = upload_result {
                // Best-effort cleanup of partial remote file
                delete_remote(&session, &remote).await;
                return Err(e);
            }

            verify_checksum(&session, &remote, &local_hash).await
        }
        .await;

        match result {
            Ok(()) => return Ok(()),
            Err(e) => {
                tracing::warn!(attempt, dest = %dest.host, "stream attempt failed: {e}");
                if attempt < config.transfer.max_retries {
                    let delay = backoff_secs(config.transfer.retry_delay_secs, attempt);
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                        _ = shutdown.cancelled() => {
                            return Err(AppError::Transfer("cancelled on shutdown".into()));
                        }
                    }
                } else {
                    return Err(e);
                }
            }
        }
    }
    unreachable!()
}

// ---------------------------------------------------------------------------
// SSH helpers
// ---------------------------------------------------------------------------

async fn connect(dest: &Destination, policy: &HostKeyPolicy) -> Result<Handle<SshHandler>> {
    let config = Arc::new(client::Config::default());
    let handler = SshHandler {
        host: dest.host.clone(),
        port: dest.port,
        policy: policy.clone(),
    };
    let mut session = client::connect(config, (dest.host.as_str(), dest.port), handler)
        .await
        .map_err(|e| AppError::Ssh(format!("connect to {}: {e}", dest.host)))?;

    let key = load_secret_key(&dest.ssh_key_path, None)
        .map_err(|e| AppError::Ssh(format!("load key {:?}: {e}", dest.ssh_key_path)))?;

    // best_supported_rsa_hash negotiates the hash alg; None is fine for Ed25519/ECDSA
    let hash_alg = session
        .best_supported_rsa_hash()
        .await
        .map_err(|e| AppError::Ssh(e.to_string()))?
        .flatten();

    let auth_res = session
        .authenticate_publickey(
            &dest.user,
            PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg),
        )
        .await
        .map_err(|e| AppError::Ssh(format!("auth for {}: {e}", dest.user)))?;

    if !auth_res.success() {
        return Err(AppError::Ssh(format!(
            "public-key authentication failed for {}@{}",
            dest.user, dest.host
        )));
    }
    Ok(session)
}

async fn upload_sftp(
    sftp: &russh_sftp::client::SftpSession,
    remote: &str,
    mut data: impl tokio::io::AsyncRead + Unpin,
    limit_kbps: u64,
) -> Result<u64> {
    use tokio::io::AsyncReadExt;
    let mut file = sftp
        .create(remote)
        .await
        .map_err(|e| AppError::Ssh(e.to_string()))?;

    let mut total = 0u64;
    let start = Instant::now();

    let mut chunk = vec![0u8; CHUNK];
    loop {
        let n = data.read(&mut chunk).await.map_err(AppError::Io)?;
        if n == 0 {
            break;
        }
        file.write_all(&chunk[..n]).await.map_err(AppError::Io)?;
        total += n as u64;
        throttle_async(total, limit_kbps, &start).await;
    }

    file.flush().await.map_err(AppError::Io)?;
    Ok(total)
}

async fn verify_checksum(session: &Handle<SshHandler>, remote: &str, expected: &str) -> Result<()> {
    let mut channel = session
        .channel_open_session()
        .await
        .map_err(|e| AppError::Ssh(e.to_string()))?;
    channel
        .exec(true, format!("sha256sum {}", shell_quote(remote)))
        .await
        .map_err(|e| AppError::Ssh(e.to_string()))?;

    let mut output = Vec::new();
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { ref data }) => output.extend_from_slice(data),
            Some(ChannelMsg::ExitStatus { .. }) | None => break,
            _ => {}
        }
    }

    let stdout = String::from_utf8_lossy(&output);
    let actual = stdout
        .split_whitespace()
        .next()
        .ok_or_else(|| AppError::Transfer("remote sha256sum returned empty output".into()))?;

    if actual != expected {
        return Err(AppError::Transfer(format!(
            "checksum mismatch: expected {expected} got {actual}"
        )));
    }
    Ok(())
}

async fn delete_remote(session: &Handle<SshHandler>, remote: &str) {
    if let Ok(mut ch) = session.channel_open_session().await {
        let _ = ch
            .exec(true, format!("rm -f {}", shell_quote(remote)))
            .await;
        loop {
            match ch.wait().await {
                Some(ChannelMsg::ExitStatus { .. }) | None => break,
                _ => {}
            }
        }
    }
}

/// The remote side runs these through a shell, and archive names often hold
/// spaces, quotes or `$`.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn remote_path(dest: &Destination, local: &Path) -> String {
    let name = local
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive.zip");
    format!("{}/{name}", dest.remote_path.trim_end_matches('/'))
}

// ---------------------------------------------------------------------------
// Local helpers
// ---------------------------------------------------------------------------

/// The SHA-256 of a file, read a piece at a time.
async fn sha256_of_file(path: &Path) -> Result<String> {
    use tokio::io::AsyncReadExt;
    let mut f = tokio::fs::File::open(path).await.map_err(AppError::Io)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf).await.map_err(AppError::Io)?;
        if n == 0 {
            return Ok(hex::encode(h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

fn sha256_of(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

fn throttle_delay(bytes_sent: u64, limit_kbps: u64, elapsed_secs: f64) -> Option<Duration> {
    if limit_kbps == 0 {
        return None;
    }
    let rate = limit_kbps as f64 * 1024.0;
    let allowed = (rate * elapsed_secs.max(f64::EPSILON)) as u64;
    if bytes_sent > allowed {
        let sleep_s = (bytes_sent - allowed) as f64 / rate;
        Some(Duration::from_secs_f64(sleep_s))
    } else {
        None
    }
}

async fn throttle_async(bytes_sent: u64, limit_kbps: u64, start: &Instant) {
    if let Some(d) = throttle_delay(bytes_sent, limit_kbps, start.elapsed().as_secs_f64()) {
        tokio::time::sleep(d).await;
    }
}

fn backoff_secs(base: u64, attempt: u32) -> u64 {
    base.saturating_mul(1u64 << attempt.min(8)).min(300)
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_keeps_names_literal() {
        assert_eq!(shell_quote("/in/a b.zip"), "'/in/a b.zip'");
        assert_eq!(shell_quote("it's $HOME.zip"), r"'it'\''s $HOME.zip'");
    }

    #[test]
    fn backoff_sequence() {
        let delays: Vec<u64> = (0..7).map(|a| backoff_secs(10, a)).collect();
        assert_eq!(delays, [10, 20, 40, 80, 160, 300, 300]);
    }

    #[test]
    fn sha256sum_output_parse() {
        let output = "abc123ef  /remote/file.zip\n";
        let actual = output.split_whitespace().next().unwrap();
        assert_eq!(actual, "abc123ef");
    }

    #[test]
    fn backoff_cap() {
        for a in 0..20 {
            assert!(backoff_secs(10, a) <= 300);
        }
    }

    #[test]
    fn backoff_base_zero_always_zero() {
        for a in 0..10 {
            assert_eq!(backoff_secs(0, a), 0);
        }
    }

    #[test]
    fn sha256_of_produces_64_hex_chars_and_is_deterministic() {
        let d1 = sha256_of(b"hello");
        let d2 = sha256_of(b"hello");
        assert_eq!(d1.len(), 64, "SHA-256 must be 64 hex chars");
        assert_eq!(d1, d2, "same input must produce same digest");
        assert!(d1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[tokio::test]
    async fn sha256_of_file_matches_sha256_of_bytes() {
        let dir = std::env::temp_dir().join(format!("r2z-sha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.bin");
        let data: Vec<u8> = (0..3 * CHUNK + 17).map(|i| (i % 251) as u8).collect();
        std::fs::write(&f, &data).unwrap();
        let got = sha256_of_file(&f).await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, sha256_of(&data));
    }

    #[test]
    fn sha256_of_different_inputs_differ() {
        assert_ne!(sha256_of(b"abc"), sha256_of(b"abd"));
        assert_ne!(sha256_of(b""), sha256_of(b"a"));
    }

    #[test]
    fn remote_path_strips_trailing_slash() {
        let dest = crate::config::Destination {
            host: "server".into(),
            port: 22,
            user: "user".into(),
            remote_path: "/remote/".into(),
            ssh_key_path: "/key".into(),
            host_key_check: None,
            host_keys: vec![],
        };
        let local = Path::new("/tmp/archive.zip");
        assert_eq!(remote_path(&dest, local), "/remote/archive.zip");
    }

    #[test]
    fn remote_path_no_trailing_slash() {
        let dest = crate::config::Destination {
            host: "server".into(),
            port: 22,
            user: "user".into(),
            remote_path: "/remote".into(),
            ssh_key_path: "/key".into(),
            host_key_check: None,
            host_keys: vec![],
        };
        let local = Path::new("/tmp/archive.zip");
        assert_eq!(remote_path(&dest, local), "/remote/archive.zip");
    }

    #[tokio::test]
    async fn throttle_zero_kbps_returns_immediately() {
        let start = std::time::Instant::now();
        throttle_async(u64::MAX, 0, &start).await; // limit=0 → immediate return
        assert!(
            start.elapsed().as_millis() < 50,
            "should return without sleeping"
        );
    }

    // ── throttle_delay (pure computation) ────────────────────────────────────

    #[test]
    fn throttle_delay_200kb_in_half_second_at_100kbps() {
        // rate = 100 * 1024 = 102 400 B/s
        // allowed in 0.5 s = 51 200 B;  sent = 200 * 1024 = 204 800 B
        // excess = 153 600 B  →  sleep = 153 600 / 102 400 = 1.5 s
        let d = throttle_delay(200 * 1024, 100, 0.5).unwrap();
        let secs = d.as_secs_f64();
        assert!(
            (secs - 1.5).abs() < 0.01,
            "expected ~1.5 s, got {secs:.4} s"
        );
    }

    #[test]
    fn throttle_delay_within_budget_returns_none() {
        // 10 KB in 0.5 s at 100 kbps: allowed = 51 200 B, sent = 10 240 → no sleep
        assert!(throttle_delay(10 * 1024, 100, 0.5).is_none());
    }

    #[test]
    fn throttle_delay_zero_limit_returns_none() {
        assert!(throttle_delay(u64::MAX, 0, 1.0).is_none());
    }
}
