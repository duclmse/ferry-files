//! Encrypting the passwords in Ferry's own file: each by itself, with AES-256-GCM and its
//! connection's id, so one put under another id doesn't open.
//!
//! The key is made from a random one kept beside the file (`ferry.passwords.key`) and the
//! system's id for the computer (`platform::machine_id`), so a copy of both files, as in a backup,
//! isn't enough on its own. It doesn't keep them from a program run as the same user, which can
//! read all three: only the keychain can ask about that.

use super::write_private;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use std::path::Path;

const KEY_LEN: usize = 32;

/// How one is kept, its first byte: whether the computer's id went into its key. Without one (a
/// system that gives none), the key file alone opens it.
const WITH_COMPUTER: u8 = 1;
const KEY_FILE_ONLY: u8 = 0;

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| format!("The system gave no random numbers: {e}"))?;
    Ok(b)
}

/// The key file's bytes; None when it isn't there or isn't one.
fn read_key(dir: &Path) -> Option<[u8; KEY_LEN]> {
    std::fs::read(dir.join("ferry.passwords.key"))
        .ok()?
        .try_into()
        .ok()
}

fn cipher(kept: &[u8; KEY_LEN], computer: &str) -> LessSafeKey {
    let mac = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, kept);
    let key = ring::hmac::sign(&mac, format!("Ferry passwords 1:{computer}").as_bytes());
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_ref()).expect("SHA-256 gives 32 bytes"))
}

/// `secret` encrypted for connection `id`, as text. The key is made the first time.
pub fn seal(dir: &Path, id: &str, secret: &str) -> Result<String, String> {
    let kept = match read_key(dir) {
        Some(k) => k,
        None => {
            let k = random()?;
            write_private(&dir.join("ferry.passwords.key"), &k)
                .map_err(|e| format!("Couldn't save the key for Ferry's passwords: {e}"))?;
            k
        }
    };
    let computer = crate::platform::machine_id();
    let how = if computer.is_some() {
        WITH_COMPUTER
    } else {
        KEY_FILE_ONLY
    };
    let nonce: [u8; NONCE_LEN] = random()?;
    let mut body = secret.as_bytes().to_vec();
    cipher(&kept, &computer.unwrap_or_default())
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(id.as_bytes()),
            &mut body,
        )
        .map_err(|_| "Couldn't encrypt the password.")?;
    Ok(STANDARD.encode([&[how][..], &nonce, &body].concat()))
}

/// What `seal` encrypted for `id`; None when this key, computer or id isn't the one it was for.
pub fn open(dir: &Path, id: &str, text: &str) -> Option<String> {
    let kept = read_key(dir)?;
    let all = STANDARD.decode(text).ok()?;
    let (&how, rest) = all.split_first()?;
    let (nonce, body) = rest.split_at_checked(NONCE_LEN)?;
    let computer = match how {
        WITH_COMPUTER => crate::platform::machine_id()?,
        KEY_FILE_ONLY => String::new(),
        _ => return None,
    };
    let mut body = body.to_vec();
    let plain = cipher(&kept, &computer)
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).ok()?,
            Aad::from(id.as_bytes()),
            &mut body,
        )
        .ok()?;
    String::from_utf8(plain.to_vec()).ok()
}
