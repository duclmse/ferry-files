//! Passwords for locked archives (ZIP, RAR, 7z), as typed when one asked for it. They are kept
//! for this run only, never saved, by the archive (its device and path), and given to what reads
//! that archive (`with`): the ZIP reader asks `current`, and `ferry-ext-archive` gets it through
//! its own `with_password`.

use crate::device::Device;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

static KNOWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

thread_local! {
    /// The password for the archive being read on this thread, inside `with`.
    static NOW: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn key(dev: &Device, path: &str) -> String {
    format!("{}:{}\n{path}", dev.kind(), dev.label())
}

/// Keeps `password` for the archive at `path` on `dev`, for this run.
pub fn remember(dev: &Device, path: &str, password: &str) {
    KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(key(dev, path), password.to_owned());
}

/// Forgets the password kept for the archive (a wrong one, say).
pub fn forget(dev: &Device, path: &str) {
    if let Some(m) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(&key(dev, path));
    }
}

fn known(dev: &Device, path: &str) -> Option<String> {
    KNOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()?
        .get(&key(dev, path))
        .cloned()
}

/// Runs `f`, reading the archive at `path` on `dev`, with the password kept for it.
pub fn with<T>(dev: &Device, path: &str, f: impl FnOnce() -> T) -> T {
    let pw = known(dev, path);
    let before = NOW.with(|n| n.replace(pw.clone()));
    #[cfg(feature = "archive")]
    let out = ferry_ext_archive::with_password(pw.as_deref(), f);
    #[cfg(not(feature = "archive"))]
    let out = f();
    NOW.with(|n| *n.borrow_mut() = before);
    out
}

/// The password for the archive being read, inside `with`.
pub(crate) fn current() -> Option<String> {
    NOW.with(|n| n.borrow().clone())
}

/// The words the messages for a locked archive have, which `asks` looks for.
pub(crate) const LOCKED_WORDS: &str = "locked with a password";
pub(crate) const WRONG_WORDS: &str = "password isn't right";

/// Whether `message` says a password is wanted for the archive, or the one given is wrong: then
/// the UI asks for one.
pub fn asks(message: &str) -> bool {
    message.contains(LOCKED_WORDS) || message.contains(WRONG_WORDS)
}

/// Whether `message` says the password given was wrong.
pub fn wrong(message: &str) -> bool {
    message.contains(WRONG_WORDS)
}

/// The message for `name` locked: a password is wanted, or the one given is wrong.
pub(crate) fn locked(name: &str) -> String {
    if current().is_some() {
        format!("The {WRONG_WORDS} for {name}.")
    } else {
        format!("{name} is {LOCKED_WORDS}.")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_messages_ask_for_a_password() {
        assert!(super::asks(&super::locked("a.zip")));
        assert!(!super::wrong(&super::locked("a.zip")));
        assert!(!super::asks("a.zip: not in the ZIP."));
    }
}
