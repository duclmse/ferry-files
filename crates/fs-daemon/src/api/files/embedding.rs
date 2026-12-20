//! Find similar pictures' AI model in fsd (feature `ai`): the vectors of a server's pictures,
//! made where they are (gRPC `PictureHashes` with a `model`), so a client neither reads the
//! pictures nor runs the model. The model and the way a picture is made ready for it are
//! `fs_protocol::pictures::ai`, Ferry's own, so a vector made here is one Ferry would make.
//!
//! The model's file isn't downloaded by fsd: whoever runs it puts it in `data_dir/models`, which
//! is what turns this on. A model is loaded when first asked for and let go after `IDLE` unused,
//! as base holds about 350 MB.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fs_protocol::pictures::ai::{self, Embedder, LoadError};
use fs_protocol::pictures::Model;

pub use fs_protocol::pictures::ai::{input, pack, BATCH};

/// How long a loaded model is kept unused.
const IDLE: Duration = Duration::from_secs(10 * 60);

struct Held {
    model: Arc<Embedder>,
    used: Instant,
}

type Key = (PathBuf, Model);

fn held() -> &'static Mutex<HashMap<Key, Held>> {
    static HELD: OnceLock<Mutex<HashMap<Key, Held>>> = OnceLock::new();
    HELD.get_or_init(Default::default)
}

/// Where model `m`'s file is looked for.
pub fn model_file(data_dir: &Path, m: Model) -> PathBuf {
    data_dir.join("models").join(m.file_name())
}

/// Model `m`, loaded from `data_dir`'s copy (once: later calls share it), or why it can't be.
pub async fn load(data_dir: &Path, m: Model) -> Result<Arc<Embedder>, String> {
    // One load at a time, so two calls don't each read and check a model.
    static LOADING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let key = (data_dir.to_path_buf(), m);
    let _turn = LOADING.lock().await;
    if let Some(h) = held().lock().map_err(|e| e.to_string())?.get_mut(&key) {
        h.used = Instant::now();
        return Ok(h.model.clone());
    }
    let file = model_file(data_dir, m);
    let f = file.clone();
    let loaded = tokio::task::spawn_blocking(move || Embedder::load_from(&f, m))
        .await
        .map_err(|e| e.to_string())?;
    let model = Arc::new(loaded.map_err(|e| said(e, &file, m))?);
    tracing::info!(
        "{} loaded from {}, on the {}",
        m.name(),
        file.display(),
        if model.on_gpu() { "GPU" } else { "CPU" }
    );
    held().lock().map_err(|e| e.to_string())?.insert(
        key.clone(),
        Held {
            model: model.clone(),
            used: Instant::now(),
        },
    );
    tokio::spawn(let_go_when_idle(key));
    Ok(model)
}

async fn let_go_when_idle(key: Key) {
    loop {
        tokio::time::sleep(IDLE).await;
        let Ok(mut all) = held().lock() else { return };
        let Some(h) = all.get(&key) else { return };
        // A call still going holds its own reference.
        if h.used.elapsed() >= IDLE && Arc::strong_count(&h.model) == 1 {
            all.remove(&key);
            tracing::info!("{} let go, unused", key.1.name());
            return;
        }
    }
}

/// Why model `m` couldn't be loaded from `file`, for the client and the log.
fn said(e: LoadError, file: &Path, m: Model) -> String {
    let missing = matches!(e, LoadError::Missing);
    let why = match e {
        LoadError::Missing => format!(
            "fsd has no copy of {}: put {} (from {}) at {}",
            m.name(),
            m.file_name(),
            m.source().0,
            file.display()
        ),
        LoadError::Damaged => format!(
            "fsd's copy of {} was damaged, so it was deleted: put it at {} again",
            m.name(),
            file.display()
        ),
        e => format!("fsd couldn't load {}: {e}", m.name()),
    };
    if missing {
        tracing::debug!("{why}");
    } else {
        tracing::warn!("{why}");
    }
    why
}

/// The vectors of `inputs` (made with `input`): one call to the model at a time, whoever asks,
/// so two searches don't share the GPU (or the cores) and each wait on the other. Blocking.
pub fn embed(model: &Embedder, inputs: &[Vec<f32>]) -> Result<Vec<Vec<u8>>, String> {
    static RUNNING: Mutex<()> = Mutex::new(());
    let _turn = RUNNING.lock().map_err(|e| e.to_string())?;
    let out = model
        .embed(inputs)
        .map_err(|e| format!("the AI model failed: {e}"))?;
    Ok(out.iter().map(|v| ai::pack(v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_missing_model_says_where_to_put_it() {
        let dir = tempfile::tempdir().unwrap();
        let Err(why) = load(dir.path(), Model::Small).await else {
            panic!("loaded a model that isn't there");
        };
        let want = model_file(dir.path(), Model::Small);
        assert!(why.contains(&want.display().to_string()), "{why}");
        assert!(why.contains("huggingface.co"), "{why}");
    }

    /// With the model: `FERRY_AI_MODEL=/path/dinov2-small.safetensors cargo test -p fs-daemon
    /// --features ai the_ai_model -- --ignored` (or dinov2-base's).
    #[tokio::test]
    #[ignore]
    async fn the_ai_model_is_loaded_once_and_embeds() {
        let file = PathBuf::from(std::env::var_os("FERRY_AI_MODEL").expect("FERRY_AI_MODEL"));
        let m = Model::of_file(&file).expect("a DINOv2 small or base");
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        std::fs::copy(&file, model_file(dir.path(), m)).unwrap();
        let a = load(dir.path(), m).await.unwrap();
        let b = load(dir.path(), m).await.unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(300, 200, |x, y| {
            image::Rgb([x as u8, y as u8, 128])
        }));
        let v = embed(&a, &[input(&img)]).unwrap();
        assert_eq!(v[0].len(), 2 * m.dim());
    }
}
