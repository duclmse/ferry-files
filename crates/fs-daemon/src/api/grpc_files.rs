//! gRPC's file calls (`ListDir`, `ReadFile`, `WriteFile`…), as REST's `/fs/*` routes: the same
//! path checks (`api::files`), the same protected paths, and changes only for the token or an
//! administrator.

// tonic's handlers return `Status` itself; boxing it here would only be unboxed again.
#![allow(clippy::result_large_err)]

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::RwLock;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status, Streaming};

use super::files;
use super::grpc::FileSearchService;
use super::grpc::proto::{
    DeleteRequest, Done, Drive, Drives, FileChunk, FileInfo, Listing, MoveRequest, PathRequest,
    PictureHash, PictureHashesRequest, ReadFileRequest, SmallPicture, ThumbnailRequest, Volume,
    Volumes, WriteChunk,
};
use crate::config::Config;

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
        unprotected(&self.config, targets).await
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
        let asked = request.into_inner();
        let paths = asked.paths;
        if paths.len() > MOST_HASHED {
            return Err(Status::invalid_argument(format!(
                "at most {MOST_HASHED} pictures at a time"
            )));
        }
        let model = match asked.model.as_str() {
            "" => None,
            key => Some(fs_protocol::pictures::Model::named(key).ok_or_else(|| {
                Status::invalid_argument(format!("no AI model is called \"{key}\""))
            })?),
        };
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
        let (vectors, no_vectors) = vectors(&self.config, model, store.clone(), tx.clone()).await;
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
                let (vectors, no_vectors) = (vectors.clone(), no_vectors.clone());
                tokio::spawn(async move {
                    let want = vectors.as_ref().map(|v| v.model);
                    let (mut answer, made) = hashed(asked, store, want).await;
                    drop(turn);
                    if answer.error.is_empty() && answer.vector.is_empty() {
                        answer.vector_error = no_vectors;
                    }
                    match (made, vectors) {
                        (Some(made), Some(v)) => {
                            let _ = v.to.send((answer, made)).await;
                        }
                        _ => {
                            let _ = tx.send(Ok(answer)).await;
                        }
                    }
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
            part: parent.join(part_name(&name)),
            path,
            parent,
            name,
            existing,
            replace,
            download: false,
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

/// A picture whose vector is still to be made: the model's input, and where to keep the vector.
/// Only made with feature `ai`.
#[cfg_attr(not(feature = "ai"), allow(dead_code))]
pub(super) struct ToEmbed {
    input: Vec<f32>,
    path: PathBuf,
    stamp: files::hash_store::Stamp,
}

/// The model one `PictureHashes` call makes vectors with, and where its pictures go for them.
#[derive(Clone)]
struct Vectors {
    model: fs_protocol::pictures::Model,
    to: tokio::sync::mpsc::Sender<(PictureHash, ToEmbed)>,
}

/// With `model`, where a call's pictures go for their vectors, which then go on to `tx`; else,
/// or when the model can't be had, why the answers have none.
#[cfg(feature = "ai")]
async fn vectors(
    config: &tokio::sync::RwLock<crate::config::Config>,
    model: Option<fs_protocol::pictures::Model>,
    store: Option<Arc<files::hash_store::HashStore>>,
    tx: tokio::sync::mpsc::Sender<Result<PictureHash>>,
) -> (Option<Vectors>, String) {
    use files::embedding;
    let Some(m) = model else {
        return (None, String::new());
    };
    let data_dir = config.read().await.data_dir.clone();
    let embedder = match embedding::load(&data_dir, m).await {
        Ok(e) => e,
        Err(why) => return (None, why),
    };
    let (to, mut from) = tokio::sync::mpsc::channel::<(PictureHash, ToEmbed)>(2 * embedding::BATCH);
    tokio::spawn(async move {
        // A batch is what has come while the last one ran: the GPU does 16 at once in about the
        // time of a few, the decoding goes on meanwhile.
        while let Some(first) = from.recv().await {
            let mut batch = vec![first];
            while batch.len() < embedding::BATCH {
                match from.try_recv() {
                    Ok(next) => batch.push(next),
                    Err(_) => break,
                }
            }
            let (embedder, store) = (embedder.clone(), store.clone());
            let done = tokio::task::spawn_blocking(move || {
                let inputs: Vec<Vec<f32>> = batch
                    .iter_mut()
                    .map(|(_, t)| std::mem::take(&mut t.input))
                    .collect();
                match embedding::embed(&embedder, &inputs) {
                    Ok(out) => {
                        for ((answer, t), v) in batch.iter_mut().zip(out) {
                            if let Some(s) = &store {
                                s.put_vector(&t.path, t.stamp, m.how(), &v);
                            }
                            answer.vector = v;
                            answer.vector_how = m.how().to_string();
                        }
                    }
                    Err(why) => {
                        tracing::warn!("picture vectors: {why}");
                        for (answer, _) in &mut batch {
                            answer.vector_error = why.clone();
                        }
                    }
                }
                batch
            })
            .await;
            let Ok(done) = done else { return };
            for (answer, _) in done {
                if tx.send(Ok(answer)).await.is_err() {
                    return;
                }
            }
        }
    });
    (Some(Vectors { model: m, to }), String::new())
}

#[cfg(not(feature = "ai"))]
async fn vectors(
    _: &tokio::sync::RwLock<crate::config::Config>,
    model: Option<fs_protocol::pictures::Model>,
    _: Option<Arc<files::hash_store::HashStore>>,
    _: tokio::sync::mpsc::Sender<Result<PictureHash>>,
) -> (Option<Vectors>, String) {
    let why = model.map_or(
        "",
        |_| "this fsd was built without the AI model (feature ai)",
    );
    (None, why.to_string())
}

/// One `PictureHashes` answer: the hashes, or why there are none; with `want`, the model's vector
/// when it was kept, else what's needed to make it.
async fn hashed(
    asked: String,
    store: Option<Arc<files::hash_store::HashStore>>,
    want: Option<fs_protocol::pictures::Model>,
) -> (PictureHash, Option<ToEmbed>) {
    use fs_protocol::pictures::{HOW, Hashed};
    let failed = |path: String, why: String| PictureHash {
        path,
        error: why,
        ..PictureHash::default()
    };
    let path = match read_path(&asked) {
        Ok(p) => p,
        Err(s) => return (failed(asked, s.message().to_string()), None),
    };
    let seen = files::hash_store::now();
    let (meta, stamp) = match tokio::fs::metadata(&path).await {
        Ok(m) if m.is_dir() => return (failed(asked, "a folder, not a picture".into()), None),
        Ok(m) => (files::meta_of(&m), files::hash_store::Stamp::of(&m)),
        Err(e) => {
            return (
                failed(asked, io_status(e, &path).message().to_string()),
                None,
            );
        }
    };
    let size = meta.size;
    let mtime = i64::try_from(meta.mtime_secs).unwrap_or(i64::MAX);
    let made = tokio::task::spawn_blocking(move || {
        let kept = store.as_ref().and_then(|s| s.get(&path, stamp, HOW));
        let vector = want.and_then(|m| store.as_ref()?.get_vector(&path, stamp, m.how()));
        if let Some(h) = kept
            && (want.is_none() || vector.is_some())
        {
            return Ok((h, vector, None));
        }
        let (img, w, ht) = files::hashing::decoded(&path, size)?;
        let h: Hashed = match kept {
            Some(h) => h,
            None => {
                let h = fs_protocol::pictures::hashed(&img, w, ht);
                if let Some(s) = &store {
                    s.put(&path, stamp, seen, HOW, &h);
                }
                h
            }
        };
        #[cfg(feature = "ai")]
        let input = want.map(|_| ToEmbed {
            input: files::embedding::input(&img),
            path,
            stamp,
        });
        #[cfg(not(feature = "ai"))]
        let input = None;
        Ok((h, None, input))
    })
    .await;
    match made {
        Ok(Ok((h, vector, input))) => {
            let vector_how = match (&vector, want) {
                (Some(_), Some(m)) => m.how().to_string(),
                _ => String::new(),
            };
            let answer = PictureHash {
                path: asked,
                size,
                mtime_secs: mtime,
                width: h.width,
                height: h.height,
                phash: h.phash,
                detail: h.detail.to_vec(),
                how: HOW.to_string(),
                error: String::new(),
                vector: vector.unwrap_or_default(),
                vector_how,
                vector_error: String::new(),
            };
            (answer, input)
        }
        Ok(Err(why)) => (failed(asked, why), None),
        Err(e) => (failed(asked, e.to_string()), None),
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

async fn unprotected(config: &RwLock<Config>, targets: &[&Path]) -> Result<()> {
    match files::protected_target(config, targets).await {
        Ok(None) => Ok(()),
        Ok(Some(p)) => Err(Status::permission_denied(format!(
            "path is protected: {}",
            p.display()
        ))),
        Err(e) => Err(Status::internal(e)),
    }
}

/// What tells a file still being written, in its name.
pub(super) const PART: &str = ".fsd-part-";

/// A hidden name beside the file, unique to this write.
fn part_name(name: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        ".{name}{PART}{}-{}",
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
            return Err(io_status(e, dst));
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
    /// Where it's written until it's whole.
    part: PathBuf,
    /// From the web: marked so, and given a number where its name is taken.
    download: bool,
}

impl Target {
    /// A new file called `name`, which is a name alone, in a folder that's there.
    pub(super) async fn download(
        config: &RwLock<Config>,
        folder: &str,
        name: &str,
    ) -> Result<Target> {
        let parent = change_path(folder)?;
        let path = parent.join(name);
        unprotected(config, &[&path]).await?;
        let meta = tokio::fs::metadata(&parent)
            .await
            .map_err(|e| io_status(e, &parent))?;
        if !meta.is_dir() {
            return Err(Status::invalid_argument(format!(
                "not a folder: {}",
                parent.display()
            )));
        }
        Ok(Target {
            part: parent.join(part_name(name)),
            path,
            parent,
            name: name.to_owned(),
            existing: None,
            replace: false,
            download: true,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn part(&self) -> &Path {
        &self.part
    }

    /// Puts the finished file in its place, and says where that is. Blocking.
    fn put(
        part: &Path,
        path: &Path,
        name: &str,
        replace: bool,
        download: bool,
    ) -> std::io::Result<PathBuf> {
        if replace {
            return std::fs::rename(part, path).map(|()| path.to_path_buf());
        }
        if !download {
            return files::no_replace::rename_new(part, path).map(|()| path.to_path_buf());
        }
        // Before it has a name anyone would open.
        fs_protocol::downloaded::mark(part);
        let mut n = 1;
        loop {
            let to = path.with_file_name(super::web::address::numbered(name, n));
            match files::no_replace::rename_new(part, &to) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists && n < 10_000 => n += 1,
                r => return r.map(|()| to),
            }
        }
    }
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
    let part = t.part.clone();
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
        let (p, to, name) = (part.clone(), t.path.clone(), t.name.clone());
        let (replace, download) = (t.replace, t.download);
        tokio::task::spawn_blocking(move || Target::put(&p, &to, &name, replace, download))
            .await
            .map_err(|e| Status::internal(e.to_string()))?
            .map_err(|e| io_status(e, &t.path))
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    stat(&written?).await
}
