//! gRPC's file calls through a real server and client, plain and over TLS.

use super::*;
use crate::api::grpc::proto::{
    DeleteRequest, FetchRequest, MoveRequest, PathRequest, PictureHashesRequest, ReadFileRequest,
    ThumbnailRequest, WriteChunk, file_search_client::FileSearchClient,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Request};

const TOKEN: &str = "secret";

struct Served {
    _dir: tempfile::TempDir,
    root: PathBuf,
    port: u16,
    cert: Option<String>,
    fingerprint: String,
    stop: CancellationToken,
    cfg: Arc<tokio::sync::RwLock<crate::config::Config>>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn serve(tls: bool) -> Served {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for d in ["data", "extensions", "tantivy"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let port = free_port();
    let mut text = format!(
        "data_dir = {:?}\nlog_dir = {:?}\nextensions_dir = {:?}\n\n[api]\nauth_token_hash = \"{}\"\n\
         rest_enabled = false\ngrpc_enabled = true\ngrpc_port = {port}\n",
        root.join("data").display().to_string(),
        root.join("data").display().to_string(),
        root.join("extensions").display().to_string(),
        blake3::hash(TOKEN.as_bytes()).to_hex(),
    );
    let mut cert = None;
    let mut fingerprint = String::new();
    if tls {
        let made = crate::api::tls::generate_cert(&root, vec!["localhost".into()]).unwrap();
        text += &format!(
            "tls_cert = {:?}\ntls_key = {:?}\n",
            made.cert.display().to_string(),
            made.key.display().to_string()
        );
        cert = Some(std::fs::read_to_string(&made.cert).unwrap());
        fingerprint = made.fingerprint;
    }
    let file = root.join("config.toml");
    std::fs::write(&file, text).unwrap();
    let cfg = Arc::new(tokio::sync::RwLock::new(
        crate::config::load(&file).unwrap(),
    ));
    let svc = crate::api::grpc::FileSearchService {
        store: Arc::new(crate::store::FileStore::empty()),
        tantivy: Arc::new(
            crate::store::tantivy_store::TantivyStore::new(&root.join("tantivy")).unwrap(),
        ),
        config: Arc::clone(&cfg),
        metrics: crate::indexer::crawler::IndexMetrics::new(),
        reindex_tx: tokio::sync::watch::channel(false).0,
        watch_list: crate::watch_list::WatchList::new(Arc::clone(&cfg)),
        downloads: crate::api::web::Downloads::new(Arc::clone(&cfg), CancellationToken::new()),
        stop: CancellationToken::new(),
    };
    let api = cfg.read().await.api.clone();
    let wanted = Grpc::wanted(&api).unwrap();
    let stop = CancellationToken::new();
    Grpc(svc).start(&wanted, &api, stop.clone()).await.unwrap();
    Served {
        _dir: dir,
        root,
        port,
        cert,
        fingerprint,
        stop,
        cfg,
    }
}

async fn client(s: &Served, tls: bool) -> Result<FileSearchClient<Channel>, String> {
    let scheme = if tls { "https" } else { "http" };
    let mut endpoint = Endpoint::from_shared(format!("{scheme}://127.0.0.1:{}", s.port))
        .map_err(|e| e.to_string())?;
    if tls {
        crate::api::tls::install_provider();
        let pem = s.cert.clone().unwrap_or_default();
        endpoint = endpoint
            .tls_config(
                ClientTlsConfig::new()
                    .ca_certificate(Certificate::from_pem(pem))
                    .domain_name("localhost"),
            )
            .map_err(|e| e.to_string())?;
    }
    let channel = endpoint.connect().await.map_err(|e| e.to_string())?;
    Ok(FileSearchClient::new(channel))
}

fn signed<T>(message: T) -> Request<T> {
    let mut r = Request::new(message);
    r.metadata_mut()
        .insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());
    r
}

fn path(p: &Path) -> String {
    p.display().to_string()
}

fn chunks(to: &Path, replace: bool, parts: &[&[u8]]) -> Vec<WriteChunk> {
    parts
        .iter()
        .enumerate()
        .map(|(i, d)| WriteChunk {
            path: if i == 0 { path(to) } else { String::new() },
            replace: i == 0 && replace,
            data: d.to_vec(),
        })
        .collect()
}

async fn write(
    c: &mut FileSearchClient<Channel>,
    to: &Path,
    replace: bool,
    parts: &[&[u8]],
) -> Result<u64, Code> {
    let stream = tokio_stream::iter(chunks(to, replace, parts));
    c.write_file(signed(stream))
        .await
        .map(|r| r.into_inner().size)
        .map_err(|s| s.code())
}

async fn read(c: &mut FileSearchClient<Channel>, p: &Path, offset: u64, length: u64) -> Vec<u8> {
    let mut stream = c
        .read_file(signed(ReadFileRequest {
            path: path(p),
            offset,
            length,
        }))
        .await
        .unwrap()
        .into_inner();
    let mut out = vec![];
    while let Some(chunk) = stream.message().await.unwrap() {
        out.extend(chunk.data);
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thumbnail_comes_small_and_upright() {
    let s = serve(false).await;
    let mut c = client(&s, false).await.unwrap();
    // A 400×200 JPEG whose EXIF says it's turned a quarter (orientation 6).
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(400, 200, image::Rgb([10, 120, 200]))
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let tiff = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    let mut app1 = vec![0xFF, 0xE1];
    app1.extend(((2 + 6 + tiff.len()) as u16).to_be_bytes());
    app1.extend(b"Exif\0\0");
    app1.extend(tiff);
    let photo = s.root.join("work/photo.jpg");
    std::fs::create_dir_all(photo.parent().unwrap()).unwrap();
    std::fs::write(&photo, [&jpeg[..2], &app1, &jpeg[2..]].concat()).unwrap();

    let t = c
        .thumbnail(signed(ThumbnailRequest {
            path: path(&photo),
            size: 100,
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        (t.mime.as_str(), t.width, t.height),
        ("image/jpeg", 200, 400)
    );
    let back = image::load_from_memory(&t.data).unwrap();
    assert_eq!((back.width(), back.height()), (50, 100));

    let text = s.root.join("work/a.txt");
    std::fs::write(&text, b"not a picture").unwrap();
    let refused = c
        .thumbnail(signed(ThumbnailRequest {
            path: path(&text),
            size: 0,
        }))
        .await
        .unwrap_err();
    assert_eq!(refused.code(), Code::InvalidArgument);
}

/// Pictures are hashed where they are, as Ferry hashes them, and one that can't be is answered
/// with why, the rest still hashed.
#[tokio::test(flavor = "multi_thread")]
async fn pictures_are_hashed_as_ferry_hashes_them() {
    let s = serve(false).await;
    let mut c = client(&s, false).await.unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_fn(300, 150, |x, y| {
        let disc = (x as i32 - 200).pow(2) + (y as i32 - 60).pow(2) < 900;
        image::Rgb(if disc {
            [250, 240, 30]
        } else {
            [(x / 2) as u8, (y + 40) as u8, 90]
        })
    })
    .write_to(&mut png, image::ImageFormat::Png)
    .unwrap();
    let png = png.into_inner();
    let photo = s.root.join("work/p.png");
    std::fs::create_dir_all(photo.parent().unwrap()).unwrap();
    std::fs::write(&photo, &png).unwrap();
    // Settled: a picture modified just before it's hashed isn't kept, as it may change unseen.
    std::fs::File::options()
        .write(true)
        .open(&photo)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
        .unwrap();
    let text = s.root.join("work/a.txt");
    std::fs::write(&text, b"not a picture").unwrap();
    let gone = s.root.join("work/gone.jpg");

    let asked = vec![path(&photo), path(&text), path(&gone)];
    let mut stream = c
        .picture_hashes(signed(PictureHashesRequest {
            paths: asked.clone(),
            model: String::new(),
        }))
        .await
        .unwrap()
        .into_inner();
    let mut got = std::collections::HashMap::new();
    while let Some(h) = stream.message().await.unwrap() {
        got.insert(h.path.clone(), h);
    }
    assert_eq!(got.len(), 3);
    let (img, w, h) = fs_protocol::pictures::decode("png", &png, 256).unwrap();
    let want = fs_protocol::pictures::hashed(&img, w, h);
    let p = &got[&asked[0]];
    assert_eq!(p.error, "");
    assert_eq!(
        (p.phash, p.detail.as_slice(), p.width, p.height, p.size),
        (want.phash, &want.detail[..], 300, 150, png.len() as u64)
    );
    assert_eq!(p.how, fs_protocol::pictures::HOW);
    assert!(p.mtime_secs > 0);
    assert!(!got[&asked[1]].error.is_empty() && got[&asked[1]].phash == 0);
    assert!(!got[&asked[2]].error.is_empty());

    // Kept on disk: the same file again is answered from fsd's store, not decoded. Its bytes
    // are spoiled here with its size and modified time kept, which only the store can answer.
    let when = std::fs::metadata(&photo).unwrap().modified().unwrap();
    let spoil = |when: std::time::SystemTime| {
        std::fs::write(&photo, vec![0u8; png.len()]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&photo)
            .unwrap()
            .set_modified(when)
            .unwrap();
    };
    spoil(when);
    let mut again = c
        .picture_hashes(signed(PictureHashesRequest {
            paths: vec![path(&photo)],
            model: String::new(),
        }))
        .await
        .unwrap()
        .into_inner();
    let kept = again.message().await.unwrap().unwrap();
    assert_eq!(
        (kept.error.as_str(), kept.phash, kept.width),
        ("", want.phash, 300)
    );
    // A changed file is decoded again: these bytes aren't a picture.
    spoil(when + std::time::Duration::from_secs(10));
    let mut changed = c
        .picture_hashes(signed(PictureHashesRequest {
            paths: vec![path(&photo)],
            model: String::new(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(!changed.message().await.unwrap().unwrap().error.is_empty());

    // Asked for the AI model's vectors, which it hasn't (no file in its data folder, or built
    // without it): the hashes all the same, and why there's no vector.
    spoil(when);
    let mut with_model = c
        .picture_hashes(signed(PictureHashesRequest {
            paths: vec![path(&photo)],
            model: "small".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    let h = with_model.message().await.unwrap().unwrap();
    assert_eq!((h.error.as_str(), h.phash), ("", want.phash));
    assert!(h.vector.is_empty() && !h.vector_error.is_empty(), "{h:?}");
    let unknown = c
        .picture_hashes(signed(PictureHashesRequest {
            paths: vec![path(&photo)],
            model: "huge".into(),
        }))
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), Code::InvalidArgument);

    let too_many = c
        .picture_hashes(signed(PictureHashesRequest {
            paths: vec![path(&photo); 1025],
            model: String::new(),
        }))
        .await
        .unwrap_err();
    assert_eq!(too_many.code(), Code::InvalidArgument);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_read_and_changed_over_grpc() {
    let s = serve(false).await;
    let mut c = client(&s, false).await.unwrap();
    let file = s.root.join("work/a.txt");

    assert_eq!(
        write(&mut c, &file, false, &[b"hello ", b"world"]).await,
        Ok(11)
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"hello world");
    assert_eq!(
        write(&mut c, &file, false, &[b"again"]).await,
        Err(Code::AlreadyExists)
    );
    assert_eq!(write(&mut c, &file, true, &[b"Hello!"]).await, Ok(6));
    assert_eq!(read(&mut c, &file, 0, 0).await, b"Hello!");
    assert_eq!(read(&mut c, &file, 1, 3).await, b"ell");

    // A big file comes in more than one chunk, whole.
    let big: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
    let big_file = s.root.join("work/big.bin");
    assert_eq!(
        write(&mut c, &big_file, false, &[&big]).await,
        Ok(big.len() as u64)
    );
    assert_eq!(read(&mut c, &big_file, 0, 0).await, big);

    let listed = c
        .list_dir(signed(PathRequest {
            path: path(&s.root.join("work")),
        }))
        .await
        .unwrap()
        .into_inner()
        .entries;
    let mut names: Vec<_> = listed.iter().map(|e| e.name.as_str()).collect();
    names.sort();
    // No piece of a write is left behind.
    assert_eq!(names, ["a.txt", "big.bin"]);

    // The disk the root is on comes with its space.
    let volumes = c
        .list_volumes(signed(crate::api::grpc::proto::ListVolumesRequest {}))
        .await
        .unwrap()
        .into_inner()
        .volumes;
    assert!(
        volumes
            .iter()
            .any(|v| v.total_bytes > 0 && v.free_bytes <= v.total_bytes),
        "{volumes:?}"
    );

    let moved = s.root.join("work/sub/b.txt");
    c.move_path(signed(MoveRequest {
        from: path(&file),
        to: path(&moved),
        replace: false,
    }))
    .await
    .unwrap();
    let gone = c
        .stat(signed(PathRequest { path: path(&file) }))
        .await
        .unwrap_err();
    assert_eq!(gone.code(), Code::NotFound);
    let st = c
        .stat(signed(PathRequest { path: path(&moved) }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!((st.name.as_str(), st.size, st.is_dir), ("b.txt", 6, false));
    let taken = c
        .move_path(signed(MoveRequest {
            from: path(&big_file),
            to: path(&moved),
            replace: false,
        }))
        .await
        .unwrap_err();
    assert_eq!(taken.code(), Code::AlreadyExists);

    let folder = s.root.join("work/new/deeper");
    c.make_dir(signed(PathRequest {
        path: path(&folder),
    }))
    .await
    .unwrap();
    assert!(folder.is_dir());
    c.delete_path(signed(DeleteRequest {
        path: path(&s.root.join("work/new")),
        trash: false,
    }))
    .await
    .unwrap();
    assert!(!s.root.join("work/new").exists());
    c.delete_path(signed(DeleteRequest {
        path: path(&moved),
        trash: false,
    }))
    .await
    .unwrap();
    assert!(!moved.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn grpc_changes_need_the_token_and_spare_protected_paths() {
    let s = serve(false).await;
    let mut c = client(&s, false).await.unwrap();
    let file = s.root.join("f.txt");
    std::fs::write(&file, b"x").unwrap();

    let unsigned = c
        .make_dir(PathRequest {
            path: path(&s.root.join("d")),
        })
        .await
        .unwrap_err();
    assert_eq!(unsigned.code(), Code::Unauthenticated);
    let unsigned = c
        .write_file(tokio_stream::iter(chunks(
            &s.root.join("w"),
            false,
            &[b"x"],
        )))
        .await
        .unwrap_err();
    assert_eq!(unsigned.code(), Code::Unauthenticated);
    assert!(!s.root.join("d").exists() && !s.root.join("w").exists());

    let planted = s.root.join("extensions/evil");
    assert_eq!(
        write(&mut c, &planted, false, &[b"x"]).await,
        Err(Code::PermissionDenied)
    );
    let moved_in = c
        .move_path(signed(MoveRequest {
            from: path(&file),
            to: path(&planted),
            replace: false,
        }))
        .await
        .unwrap_err();
    assert_eq!(moved_in.code(), Code::PermissionDenied);
    let removed = c
        .delete_path(signed(DeleteRequest {
            path: path(&s.root),
            trash: false,
        }))
        .await
        .unwrap_err();
    assert_eq!(removed.code(), Code::PermissionDenied);
    assert!(file.exists());

    let relative = c
        .stat(signed(PathRequest {
            path: "a/../b".into(),
        }))
        .await
        .unwrap_err();
    assert_eq!(relative.code(), Code::InvalidArgument);
    let climbing = c
        .stat(signed(PathRequest {
            path: format!("{}/../x", path(&s.root)),
        }))
        .await
        .unwrap_err();
    assert_eq!(climbing.code(), Code::InvalidArgument);
}

#[tokio::test(flavor = "multi_thread")]
async fn grpc_takes_tls_only_when_it_has_a_certificate() {
    let s = serve(true).await;
    let mut c = client(&s, true).await.unwrap();
    let file = s.root.join("t.txt");
    assert_eq!(write(&mut c, &file, false, &[b"secure"]).await, Ok(6));
    assert_eq!(read(&mut c, &file, 0, 0).await, b"secure");

    // A plain client gets no answer.
    let plain = match client(&s, false).await {
        Ok(mut c) => c
            .stat(signed(PathRequest { path: path(&file) }))
            .await
            .map(|_| ())
            .map_err(|e| e.code()),
        Err(_) => Err(Code::Unavailable),
    };
    assert!(plain.is_err(), "{plain:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_fsd_fetches_a_file_from_another() {
    let from = serve(true).await;
    let to = serve(false).await;
    let mut a = client(&from, true).await.unwrap();
    let mut b = client(&to, false).await.unwrap();
    let big: Vec<u8> = (0..900_000u32).map(|i| (i % 253) as u8).collect();
    let original = from.root.join("work/big.bin");
    write(&mut a, &original, false, &[&big]).await.unwrap();
    let copy = to.root.join("got/big.bin");
    let ask = |fingerprint: &str, token: &str, size: u64, replace: bool| FetchRequest {
        from_server: format!("https://localhost:{}", from.port),
        from_authorization: format!("Bearer {token}"),
        from_certificate: fingerprint.to_string(),
        from_path: path(&original),
        path: path(&copy),
        replace,
        size,
    };
    let size = big.len() as u64;

    let got = b
        .fetch_file(signed(ask(&from.fingerprint, TOKEN, size, false)))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(got.size, size);
    assert_eq!(std::fs::read(&copy).unwrap(), big);

    // Not over a file there, unless asked.
    let refused = b
        .fetch_file(signed(ask(&from.fingerprint, TOKEN, size, false)))
        .await
        .unwrap_err();
    assert_eq!(refused.code(), Code::AlreadyExists);

    // Another certificate than the one named, the other's token wrong, a size that isn't the
    // file's: nothing is written, and the copy there stays as it was.
    let other = "AB:".repeat(31) + "AB";
    std::fs::write(&copy, b"old").unwrap();
    for (fp, token, n) in [
        (other.as_str(), TOKEN, size),
        (from.fingerprint.as_str(), "wrong", size),
        (from.fingerprint.as_str(), TOKEN, size + 1),
    ] {
        let r = b.fetch_file(signed(ask(fp, token, n, true))).await;
        assert!(r.is_err(), "{fp} {token} {n}");
        assert_eq!(std::fs::read(&copy).unwrap(), b"old");
    }
    let left: Vec<_> = std::fs::read_dir(copy.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");

    // Only for a caller that may change files here.
    let mut plain = Request::new(ask(&from.fingerprint, TOKEN, size, true));
    plain.metadata_mut().clear();
    assert_eq!(
        b.fetch_file(plain).await.unwrap_err().code(),
        Code::Unauthenticated
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn web_downloads_need_the_setting_and_the_right_to_change_files() {
    use crate::api::grpc::proto::{
        DownloadId, DownloadRequest, StatsRequest, WatchDownloadsRequest,
    };
    let s = serve(false).await;
    let mut c = client(&s, false).await.unwrap();
    let asked = DownloadRequest {
        url: "http://127.0.0.1/a".into(),
        folder: path(&s.root),
        ..Default::default()
    };
    let e = c.start_download(asked.clone()).await.unwrap_err();
    assert_eq!(e.code(), Code::Unauthenticated);
    let e = c.watch_downloads(WatchDownloadsRequest {}).await;
    assert_eq!(e.unwrap_err().code(), Code::Unauthenticated);
    let e = c.cancel_download(DownloadId::default()).await.unwrap_err();
    assert_eq!(e.code(), Code::Unauthenticated);

    let offered = c.get_stats(signed(StatsRequest {})).await.unwrap();
    assert!(!offered.into_inner().web_downloads);
    let e = c.start_download(signed(asked.clone())).await.unwrap_err();
    assert_eq!(e.code(), Code::FailedPrecondition);
    assert!(e.message().contains("web_downloads = true"), "{e}");

    s.cfg.write().await.api.web_downloads = true;
    let offered = c.get_stats(signed(StatsRequest {})).await.unwrap();
    assert!(offered.into_inner().web_downloads);
    // Nothing in the config opens this computer's own addresses.
    let e = c.start_download(signed(asked)).await.unwrap_err();
    assert_eq!(e.code(), Code::InvalidArgument);
    let id = DownloadId { id: "none".into() };
    let e = c.cancel_download(signed(id)).await.unwrap_err();
    assert_eq!(e.code(), Code::NotFound);
}
