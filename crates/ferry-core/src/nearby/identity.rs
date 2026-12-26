//! What this computer keeps for `nearby`: its certificate and key, its name, and the computers
//! paired with it, in one file only its user can read, as SSH keeps its keys.

use super::tls::{Me, Print};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

const FILE: &str = "nearby.json";

#[derive(Serialize, Deserialize, Clone)]
struct Kept {
    cert: String,
    key: String,
    name: String,
    /// The port used last, tried again so that a firewall's rule stays right.
    #[serde(default)]
    port: u16,
    #[serde(default)]
    receiving: bool,
    #[serde(default)]
    paired: Vec<Paired>,
}

/// A computer paired with this one.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Paired {
    /// Its certificate's fingerprint, in hex.
    pub print: String,
    /// The name it had when it was paired.
    pub name: String,
}

pub struct State {
    at: PathBuf,
    kept: Kept,
    pub me: Me,
}

/// Whether receiving was left on.
pub fn was_receiving(dir: &Path) -> bool {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Kept>(&b).ok())
        .is_some_and(|k| k.receiving)
}

impl State {
    /// The one kept in `dir`, or a new one. A file that can't be read is an error, not a reason
    /// to start again: that would forget every computer paired.
    pub fn open(dir: &Path, name: &str) -> Result<Self, String> {
        let at = dir.join(FILE);
        let damaged = || {
            format!(
                "{} is damaged. Delete it to start again, then pair your computers again.",
                at.display()
            )
        };
        match std::fs::read(&at) {
            Ok(b) => {
                let kept: Kept = serde_json::from_slice(&b).map_err(|_| damaged())?;
                let me = Me {
                    cert: B64.decode(&kept.cert).map_err(|_| damaged())?,
                    key: B64.decode(&kept.key).map_err(|_| damaged())?,
                };
                Ok(State { at, kept, me })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let me = Me::new()?;
                let kept = Kept {
                    cert: B64.encode(&me.cert),
                    key: B64.encode(&me.key),
                    name: super::wire::computer(name),
                    port: 0,
                    receiving: false,
                    paired: Vec::new(),
                };
                let s = State { at, kept, me };
                s.save(&s.kept)?;
                Ok(s)
            }
            Err(e) => Err(format!("Couldn't read {}: {e}", at.display())),
        }
    }

    pub fn name(&self) -> &str {
        &self.kept.name
    }

    pub fn port(&self) -> u16 {
        self.kept.port
    }

    pub fn receiving(&self) -> bool {
        self.kept.receiving
    }

    pub fn paired(&self) -> &[Paired] {
        &self.kept.paired
    }

    pub fn knows(&self, print: &Print) -> Option<&Paired> {
        let print = hex::encode(print);
        self.kept.paired.iter().find(|p| p.print == print)
    }

    /// Changes what's kept, only once it's on the disk.
    fn change(&mut self, f: impl FnOnce(&mut Kept)) -> Result<(), String> {
        let mut new = self.kept.clone();
        f(&mut new);
        self.save(&new)?;
        self.kept = new;
        Ok(())
    }

    pub fn set_name(&mut self, name: &str) -> Result<(), String> {
        let name = super::wire::computer(name);
        self.change(|k| k.name = name)
    }

    pub fn set_port(&mut self, port: u16) -> Result<(), String> {
        self.change(|k| k.port = port)
    }

    pub fn set_receiving(&mut self, on: bool) -> Result<(), String> {
        self.change(|k| k.receiving = on)
    }

    pub fn pair(&mut self, print: &Print, name: &str) -> Result<(), String> {
        let print = hex::encode(print);
        self.change(|k| {
            k.paired.retain(|p| p.print != print);
            k.paired.push(Paired {
                print,
                name: name.to_string(),
            });
        })
    }

    pub fn forget(&mut self, print: &str) -> Result<(), String> {
        self.change(|k| k.paired.retain(|p| p.print != print))
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        let put = || -> std::io::Result<()> {
            if let Some(dir) = self.at.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.at.with_extension("new");
            let _ = std::fs::remove_file(&tmp);
            let mut f = crate::platform::create_private(&tmp)?;
            f.write_all(&serde_json::to_vec_pretty(kept)?)?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, &self.at)
        };
        put().map_err(|e| format!("Couldn't write {}: {e}", self.at.display()))
    }
}
