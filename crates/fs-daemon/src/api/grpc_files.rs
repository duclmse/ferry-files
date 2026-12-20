//! gRPC's file calls (`ListDir`, `ReadFile`, `WriteFile`…), as REST's `/fs/*` routes: the same
//! path checks (`api::files`), the same protected paths, and changes only for the token or an
//! administrator.

// tonic's handlers return `Status` itself; boxing it here would only be unboxed again.
#![allow(clippy::result_large_err)]

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status, Streaming};

use super::files;
use super::grpc::proto::{
    DeleteRequest, Done, Drive, Drives, FileChunk, FileInfo, Listing, MoveRequest, PathRequest,
    PictureHash, PictureHashesRequest, ReadFileRequest, SmallPicture, ThumbnailRequest, Volume,
    Volumes, WriteChunk,
};
use super::grpc::FileSearchService;

type Result<T> = std::result::Result<T, Status>;

/// What one `FileChunk` carries: well under tonic's 4 MiB message limit.
const CHUNK: usize = 256 * 1024;

impl FileSearchService {
    /// Reading files is refused to a limited user, as on REST: fsd may read what that user can't.
    async fn may_read<T>(&self, request: &Request<T>) -> Result<()> {
        crate::api::auth::grpc_not_limited(
            &self.config.read().await.api,
            &crate::api::auth::grpc_caller(request),
        )
    }

    async fn unprotected(&self, targets: &[&Path]) -> Result<()> {
        match files::protected_target(&self.config, targets).await {
            Ok(None) => Ok(()),
            Ok(Some(p)) => Err(Status::permission_denied(format!(
                "path is protected: {}",
                p.display()
            ))),
            Err(e) => Err(Status::internal(e)),
        }
    }

    pub(super) async fn list_drives_call<T>(
        &self,
        request: Request<T>,
    ) -> Result<Response<Drives>> {
        self.may_read(&request).await?;
        let drives = tokio::task::spawn_blocking(files::drives::list_drives)
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(Drives {
            drives: drives
                .into_iter()
                .map(|d| Drive {
                    letter: d.letter,
                    label: d.label.unwrap_or_default(),
                    total_bytes: d.total_bytes.unwrap_or(0),
                    free_bytes: d.free_bytes.unwrap_or(0),
                })
                .collect(),
        }))
    }

    pub(super) async fn list_volumes_call<T>(
        &self,
        request: Request<T>,
    ) -> Result<Response<Volumes>> {
        self.may_read(&request).await?;
        let paths = self.config.read().await.watch_paths.clone();
        let volumes = tokio::task::spawn_blocking(move || files::drives::list_volumes(&paths))
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(Volumes {
            volumes: volumes
                .into_iter()
                .map(|v| Volume {
                    path: v.path,
                    name: v.name,
                    total_bytes: v.total_bytes,
                    free_bytes: v.free_bytes,
                })
                .collect(),
        }))
    }

    pub(super) async fn list_dir_call(
        &self,
        request: Request<PathRequest>,
    ) -> Result<Response<Listing>> {
        self.may_read(&request).await?;
        let path = read_path(&request.into_inner().path)?;
        let items = files::list_dir(&path)
            .await
            .map_err(|e| io_status(e, &path))?;
        Ok(Response::new(Listing {
            entries: items
                .into_iter()
                .map(|i| info(i.name, i.path, &i.meta))
                .collect(),
        }))
    }

    pub(super) async fn stat_call(
        &self,
        request: Request<PathRequest>,
    ) -> Result<Response<FileInfo>> {
        self.may_read(&request).await?;
        let path = read_path(&request.into_inner().path)?;
        Ok(Response::new(stat(&path).await?))
    }

    pub(super) async fn thumbnail_call(
        &self,
        request: Request<ThumbnailRequest>,
    ) -> Result<Response<SmallPicture>> {
        use files::thumbnail;
        self.may_read(&request).await?;
        // A thumbnail hands out the picture, as reading it does.
        if !self.config.read().await.api.downloads {
            return Err(Status::permission_denied(
                "downloads are off: to turn them on, set downloads = true under [api] in fsd's config",
            ));
        }
        let req = request.into_inner();
        let path = read_path(&req.path)?;
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| io_status(e, &path))?;
        if meta.is_dir() {
            return Err(Status::invalid_argument("a folder has no thumbnail"));
        }
        if meta.len() > thumbnail::MOST_FILE {
            return Err(Status::invalid_argument("too large to make a thumbnail of"));
        }
        let size = thumbnail::side(req.size);
        let _turn = thumbnail::DECODING
            .acquire()
            .await
            .map_err(|_| Status::unavailable("thumbnails stopped"))?;
        let t = tokio::task::spawn_blocking(move || thumbnail::make(&path, size))
            .await
            .map_err(|e| Status::internal(e.to_string()))?
            .map_err(Status::invalid_argument)?;
        Ok(Response::new(SmallPicture {
            data: t.bytes,
            mime: t.mime.to_string(),
            width: t.width,
            height: t.height,
        }))
    }

    pub(super) async fn picture_hashes_call(
        &self,
        request: Request<PictureHashesRequest>,
    ) -> Result<Response<ReceiverStream<Result<PictureHash>>>> {
        use files::thumbnail::DECODING;
        self.may_read(&request).await?;
        // A picture's hash says something of what it shows: given only where reading is.
        if !self.config.read().await.api.downloads {
            return Err(Status::permission_denied(
                "downloads are off: to turn them on, set downloads = true under [api] in fsd's config",
            ));
        }
        let paths = request.into_inner().paths;
        if paths.len() > MOST_HASHED {
            return Err(Status::invalid_argument(format!(
                "at most {MOST_HASHED} pictures at a time"
            )));
        }
        let store = match files::hash_store::kept(&self.config).await {
            Some(data_dir) => tokio::task::spawn_blocking(move || files::hash_store::at(&data_dir))
                .await
                .ok()
                .flatten(),
            None => None,
        };
        if let Some(s) = store.clone().filter(|s| s.tidy_due()) {
            tokio::task::spawn_blocking(move || s.tidy());
        }
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let stop = self.stop.clone();
        tokio::spawn(async move {
            for asked in paths {
                // Each waits its turn with the thumbnails' decoding, so a search can't take
                // more of the computer than a grid of thumbnails does.
                let turn = tokio::select! {
                    t = DECODING.acquire() => t,
                    () = stop.cancelled() => return,
                    () = tx.closed() => return,
                };
                let Ok(turn) = turn else { return };
                let (tx, store) = (tx.clone(), store.clone());
                tokio::spawn(async move {
                    let answer = hashed(asked, store).await;
                    drop(turn);
                    let _ = tx.send(Ok(answer)).await;
                });
            }
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }

    pub(super) async fn read_file_call(
        &self,
        request: Request<ReadFileRequest>,
    ) -> Result<Response<ReceiverStream<Result<FileChunk>>>> {
        self.may_read(&request).await?;
        if !self.config.read().await.api.downloads {
            return Err(Status::permission_denied(
                "downloads are off: to turn them on, set downloads = true under [api] in fsd's config",
            ));
        }
        let req = request.into_inner();
        let path = read_path(&req.path)?;
        let mut file = tokio::fs::File::open(&path)
            .await
            .map_err(|e| io_status(e, &path))?;
        let meta = file.metadata().await.map_err(|e| io_status(e, &path))?;
        if meta.is_dir() {
            return Err(Status::invalid_argument(format!(
                "a folder, not a file: {}",
                path.display()
            )));
        }
        file.seek(std::io::SeekFrom::Start(req.offset))
            .await
            .map_err(|e| io_status(e, &path))?;
        let mut left = if req.length == 0 {
            u64::MAX
        } else {
            req.length
        };
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let stop = self.stop.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; CHUNK];
            while left > 0 {
                let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                let read = tokio::select! {
                    r = file.read(&mut buf[..want]) => r,
                    () = stop.cancelled() => return,
                };
                let chunk = match read {
                    Ok(0) => return,
                    Ok(n) => {
                        left -= n as u64;
                        Ok(FileChunk {
                            data: buf[..n].to_vec(),
                        })
                    }
                    Err(e) => Err(io_status(e, &path)),
                };
                let failed = chunk.is_err();
                // The client went away.
                if tx.send(chunk).await.is_err() || failed {
                    return;
                }
            }
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }

    pub(super) async fn write_file_call(
        &self,
        request: Request<Streaming<WriteChunk>>,
    ) -> Result<Response<FileInfo>> {
        let caller = crate::api::auth::grpc_caller(&request);
        crate::api::auth::grpc_may_change(&self.config.read().await.api, &caller)?;
        let mut stream = request.into_inner();
        let first = stream
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("no file was named"))?;
        let target = self.write_target(&first.path, first.replace).await?;
        let info = write_into(&target, first.data, &mut stream, None).await?;
        Ok(Response::new(info))
    }

    /// Where `path` may be written: not protected, and a file there only when `replace`.
    pub(super) async fn write_target(&self, path: &str, replace: bool) -> Result<Target> {
        let path = change_path(path)?;
        self.unprotected(&[&path]).await?;
        let existing = tokio::fs::symlink_metadata(&path).await.ok();
        if existing.is_some() && !replace {
            return Err(taken(&path));
        }
        if existing.as_ref().is_some_and(|m| m.is_dir()) {
            return Err(Status::invalid_argument(format!(
                "a folder is there: {}",
                path.display()
            )));
        }
        let (parent, name) = match (path.parent(), path.file_name()) {
            (Some(p), Some(n)) => (p.to_path_buf(), n.to_string_lossy().into_owned()),
            _ => return Err(Status::invalid_argument("a file can't be written there")),
        };
        Ok(Target {
            path,
            parent,
            name,
            existing,
            replace,
        })
    }

    pub(super) async fn make_dir_call(
        &self,
        request: Request<PathRequest>,
    ) -> Result<Response<Done>> {
        let caller = crate::api::auth::grpc_caller(&request);
        crate::api::auth::grpc_may_change(&self.config.read().await.api, &caller)?;
        let path = change_path(&request.into_inner().path)?;
        self.unprotected(&[&path]).await?;
        tokio::fs::create_dir_all(&path)
            .await
            .map_err(|e| io_status(e, &path))?;
        Ok(Response::new(Done {}))
    }

    pub(super) async fn move_path_call(
        &self,
        request: Request<MoveRequest>,
    ) -> Result<Response<Done>> {
        let caller = crate::api::auth::grpc_caller(&request);
        crate::api::auth::grpc_may_change(&self.config.read().await.api, &caller)?;
        let req = request.into_inner();
        let src = change_path(&req.from)?;
        let dst = change_path(&req.to)?;
        self.unprotected(&[&src, &dst]).await?;
        tokio::task::spawn_blocking(move || move_blocking(&src, &dst, req.replace))
            .await
            .map_err(|e| Status::internal(e.to_string()))??;
        Ok(Response::new(Done {}))
    }

    pub(super) async fn delete_path_call(
        &self,
        request: Request<DeleteRequest>,
    ) -> Result<Response<Done>> {
        let caller = crate::api::auth::grpc_caller(&request);
        crate::api::auth::grpc_may_change(&self.config.read().await.api, &caller)?;
        let req = request.into_inner();
        let path = change_path(&req.path)?;
        self.unprotected(&[&path]).await?;
        tokio::task::spawn_blocking(move || -> Result<()> {
            let meta = std::fs::symlink_metadata(&path).map_err(|e| io_status(e, &path))?;
            if req.trash {
                files::trash::to_trash(&path).map_err(Status::internal)
            } else if meta.is_dir() {
                std::fs::remove_dir_all(&path).map_err(|e| io_status(e, &path))
            } else {
                std::fs::remove_file(&path).map_err(|e| io_status(e, &path))
            }
        })
        .await
        .map_err(|e| Status::internal(e.to_string()))??;
        Ok(Response::new(Done {}))
    }
}

/// Paths one `PictureHashes` call takes.
const MOST_HASHED: usize = 1024;

/// One `PictureHashes` answer: the hashes, or why there are none.
async fn hashed(asked: String, store: Option<Arc<files::hash_store::HashStore>>) -> PictureHash {
    use fs_protocol::pictures::{Hashed, HOW};
    let failed = |path: String, why: String| PictureHash {
        path,
        error: why,
        ..PictureHash::default()
    };
    let path = match read_path(&asked) {
        Ok(p) => p,
        Err(s) => return failed(asked, s.message().to_string()),
    };
    let seen = files::hash_store::now();
    let (meta, stamp) = match tokio::fs::metadata(&path).await {
        Ok(m) if m.is_dir() => return failed(asked, "a folder, not a picture".into()),
        Ok(m) => (files::meta_of(&m), files::hash_store::Stamp::of(&m)),
        Err(e) => return failed(asked, io_status(e, &path).message().to_string()),
    };
    let size = meta.size;
    let mtime = i64::try_from(meta.mtime_secs).unwrap_or(i64::MAX);
    let made = tokio::task::spawn_blocking(move || {
        if let Some(kept) = store.as_ref().and_then(|s| s.get(&path, stamp, HOW)) {
            return Ok(kept);
        }
        let h: Hashed = files::hashing::hash(&path, size)?;
        if let Some(s) = &store {
            s.put(&path, stamp, seen, HOW, &h);
        }
        Ok(h)
    })
    .await;
    match made {
        Ok(Ok(h)) => PictureHash {
            path: asked,
            size,
            mtime_secs: mtime,
            width: h.width,
            height: h.height,
            phash: h.phash,
            detail: h.detail.to_vec(),
            how: HOW.to_string(),
            error: String::new(),
        },
        Ok(Err(why)) => failed(asked, why),
        Err(e) => failed(asked, e.to_string()),
    }
}

/// A path to read: a bare drive ("G:") is its root.
fn read_path(raw: &str) -> Result<PathBuf> {
    files::validate_path(&files::drive_root(raw)).map_err(Status::invalid_argument)
}

fn change_path(raw: &str) -> Result<PathBuf> {
    files::validate_path(raw).map_err(Status::invalid_argument)
}

fn info(name: String, path: String, meta: &files::Meta) -> FileInfo {
    FileInfo {
        name,
        path,
        is_dir: meta.is_dir,
        size: if meta.is_dir { 0 } else { meta.size },
        mtime_secs: i64::try_from(meta.mtime_secs).unwrap_or(i64::MAX),
        mode: meta.mode_str.clone(),
    }
}

async fn stat(path: &Path) -> Result<FileInfo> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| io_status(e, path))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(info(
        name,
        path.to_string_lossy().into_owned(),
        &files::meta_of(&meta),
    ))
}

fn taken(path: &Path) -> Status {
    Status::already_exists(format!("already exists: {}", path.display()))
}

fn io_status(e: std::io::Error, path: &Path) -> Status {
    match e.kind() {
        ErrorKind::NotFound => Status::not_found(format!("not found: {}", path.display())),
        ErrorKind::AlreadyExists => taken(path),
        ErrorKind::PermissionDenied => {
            Status::permission_denied(format!("{}: {e}", path.display()))
        }
        _ => Status::internal(format!("{}: {e}", path.display())),
    }
}

/// A hidden name beside the file, unique to this write.
fn part_name(name: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        ".{name}.fsd-part-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// A rename, or across disks a copy and then the original removed.
fn move_blocking(src: &Path, dst: &Path, replace: bool) -> Result<()> {
    let src_meta = std::fs::symlink_metadata(src).map_err(|e| io_status(e, src))?;
    // A rename that changes only case finds its own file at the new name.
    let replace = replace || files::no_replace::case_only(src, dst);
    if !replace && std::fs::symlink_metadata(dst).is_ok() {
        return Err(taken(dst));
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io_status(e, parent))?;
    }
    let renamed = if replace {
        std::fs::rename(src, dst)
    } else {
        files::no_replace::rename_new(src, dst)
    };
    match renamed {
        Ok(()) => return Ok(()),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::AlreadyExists) => {
            return Err(io_status(e, dst))
        }
        // Another disk: copied below.
        Err(_) => {}
    }
    files::copy_recursive(src, dst).map_err(Status::internal)?;
    if src_meta.is_dir() {
        std::fs::remove_dir_all(src)
    } else {
        std::fs::remove_file(src)
    }
    .map_err(|e| Status::internal(format!("copied, but the original stays: {e}")))
}

/// A file to write, checked by `write_target`.
pub(super) struct Target {
    path: PathBuf,
    parent: PathBuf,
    name: String,
    existing: Option<std::fs::Metadata>,
    replace: bool,
}

/// The pieces of a file as they come: a `WriteFile` stream's, or another fsd's `ReadFile`.
pub(super) trait Chunks {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>>;
}

impl Chunks for Streaming<WriteChunk> {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.message().await?.map(|c| c.data))
    }
}

impl Chunks for Streaming<FileChunk> {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.message().await?.map(|c| c.data))
    }
}

/// Writes `first` and what `chunks` gives to `t`, refusing a file of another `size` when one is
/// expected.
pub(super) async fn write_into(
    t: &Target,
    first: Vec<u8>,
    chunks: &mut impl Chunks,
    size: Option<u64>,
) -> Result<FileInfo> {
    tokio::fs::create_dir_all(&t.parent)
        .await
        .map_err(|e| io_status(e, &t.parent))?;
    // Written beside it and renamed into place, so a stream that breaks off leaves the old
    // file, or none, never half of the new one.
    let part = t.parent.join(part_name(&t.name));
    let written = async {
        let mut f = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .await
            .map_err(|e| io_status(e, &part))?;
        let mut total = first.len() as u64;
        f.write_all(&first).await.map_err(|e| io_status(e, &part))?;
        while let Some(chunk) = chunks.next_chunk().await? {
            total += chunk.len() as u64;
            f.write_all(&chunk).await.map_err(|e| io_status(e, &part))?;
        }
        if let Some(size) = size.filter(|s| *s != total) {
            return Err(Status::data_loss(format!(
                "got {total} bytes of the file's {size}"
            )));
        }
        f.flush().await.map_err(|e| io_status(e, &part))?;
        // A replaced file keeps who may read it.
        if let Some(m) = &t.existing {
            let _ = tokio::fs::set_permissions(&part, m.permissions()).await;
        }
        let (p, to, replace) = (part.clone(), t.path.clone(), t.replace);
        tokio::task::spawn_blocking(move || {
            if replace {
                std::fs::rename(&p, &to)
            } else {
                files::no_replace::rename_new(&p, &to)
            }
        })
        .await
        .map_err(|e| Status::internal(e.to_string()))?
        .map_err(|e| io_status(e, &t.path))
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    written?;
    stat(&t.path).await
}
