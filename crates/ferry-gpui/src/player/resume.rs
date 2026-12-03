//! Where each file was stopped, kept in `resume.json` to go on from there next time.

use super::*;

/// Where each file was stopped: "path|size|mtime" → (seconds, when, in seconds since 1970).
type Resumes = BTreeMap<String, (f64, u64)>;
/// How many are remembered; the ones played longest ago are forgotten first.
const RESUME_KEEP: usize = 300;
/// Stopped before this, or this close to the end: it starts from the beginning next time.
const RESUME_EDGE: f64 = 5.0;

fn resume_file() -> std::path::PathBuf {
    crate::store::file().with_file_name("resume.json")
}

fn resumes() -> Resumes {
    std::fs::read(resume_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Where `key` was stopped, if it's worth going on from.
pub(super) fn resume_at(key: &str, duration: f64) -> Option<f64> {
    let (t, _) = *resumes().get(key)?;
    (t >= RESUME_EDGE && t < duration - RESUME_EDGE).then_some(t)
}

/// Notes `t` (of `duration`) as where `key` is, or forgets it near the start or the end; false
/// when nothing changed.
fn note_resume(all: &mut Resumes, key: &str, t: f64, duration: f64, now: u64) -> bool {
    if duration <= 0.0 {
        return false;
    }
    if t >= RESUME_EDGE && t < duration - RESUME_EDGE {
        all.insert(key.to_string(), (t, now));
        while all.len() > RESUME_KEEP {
            let oldest = all.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone());
            match oldest {
                Some(k) => all.remove(&k),
                None => break,
            };
        }
        true
    } else {
        all.remove(key).is_some()
    }
}

pub(super) fn remember(key: &str, t: f64, duration: f64) {
    let mut all = resumes();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if note_resume(&mut all, key, t, duration, now) {
        let at = resume_file();
        if let Some(dir) = at.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_vec(&all) {
            let part = at.with_extension("json.part");
            if std::fs::write(&part, text).is_ok() {
                let _ = std::fs::rename(&part, &at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn where_it_stopped_is_kept_unless_near_an_edge() {
        let mut all = super::Resumes::new();
        assert!(super::note_resume(&mut all, "a", 60.0, 600.0, 1));
        assert_eq!(all["a"], (60.0, 1));
        // Near the start or the end: forgotten.
        assert!(super::note_resume(&mut all, "a", 597.0, 600.0, 2));
        assert!(all.is_empty());
        assert!(!super::note_resume(&mut all, "b", 2.0, 600.0, 3));
        // Past the most kept, the one played longest ago goes.
        for i in 0..=super::RESUME_KEEP as u64 {
            super::note_resume(&mut all, &format!("k{i}"), 30.0, 600.0, 10 + i);
        }
        assert_eq!(all.len(), super::RESUME_KEEP);
        assert!(!all.contains_key("k0") && all.contains_key("k1"));
    }
}
