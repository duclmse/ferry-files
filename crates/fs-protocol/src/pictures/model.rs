//! The AI models Find similar pictures can look with: Meta's DINOv2, small or base, from
//! Hugging Face at a fixed revision. Named here, without the model itself (feature `ai`), so a
//! client that only asks fsd for vectors knows which it asks for.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Model {
    #[default]
    Small,
    Base,
}

impl Model {
    pub const ALL: [Model; 2] = [Model::Small, Model::Base];

    /// As settings and gRPC's `PictureHashesRequest.model` name it.
    pub fn key(self) -> &'static str {
        match self {
            Model::Small => "small",
            Model::Base => "base",
        }
    }

    /// From `key`: small for anything else.
    pub fn from_key(key: &str) -> Model {
        Self::named(key).unwrap_or_default()
    }

    /// From `key`, exactly.
    pub fn named(key: &str) -> Option<Model> {
        Model::ALL.into_iter().find(|m| m.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Model::Small => "DINOv2 small",
            Model::Base => "DINOv2 base",
        }
    }

    /// Its file's size: a file of another is a broken download or another model.
    pub fn bytes(self) -> u64 {
        match self {
            Model::Small => 88_249_960,
            Model::Base => 346_345_912,
        }
    }

    /// The numbers in a picture's vector.
    pub fn dim(self) -> usize {
        match self {
            Model::Small => 384,
            Model::Base => 768,
        }
    }

    /// The model and how a picture is made ready for it (`ai::input`): another value makes kept
    /// vectors count for nothing, in Ferry's cache and fsd's alike.
    pub fn how(self) -> &'static str {
        match self {
            Model::Small => "dinov2-small-1",
            Model::Base => "dinov2-base-1",
        }
    }

    /// Its file's name where it's kept.
    pub fn file_name(self) -> String {
        format!("dinov2-{}.safetensors", self.key())
    }

    /// Where it's downloaded from, `facebook/dinov2-*` (Apache-2.0) at the revision checked,
    /// and its SHA-256.
    pub fn source(self) -> (&'static str, &'static str) {
        match self {
            Model::Small => (
                "https://huggingface.co/facebook/dinov2-small/resolve/ed25f3a31f01632728cabb09d1542f84ab7b0056/model.safetensors",
                "ae1e99fcefd534ed978cdeb8326f08030c96e28b7a81ffcbc98a857c84d14be1",
            ),
            Model::Base => (
                "https://huggingface.co/facebook/dinov2-base/resolve/f9e44c814b77203eaa57a6bdbbd535f21ede1415/model.safetensors",
                "d73036b56966966d07975d696bde331762f37297e2f095de8cea0040c3aa0841",
            ),
        }
    }

    /// The model whose file `file` is, by its size.
    pub fn of_file(file: &Path) -> Option<Model> {
        let len = file.metadata().ok()?.len();
        Model::ALL.into_iter().find(|m| m.bytes() == len)
    }
}
