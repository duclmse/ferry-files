//! The password of fsd's own HTTP user (`api.http_user`): the settings file keeps its argon2
//! hash (`api.http_password_hash`), as `/fs/read` can serve that file to whoever reaches the API.
//! Ferry makes the hash and fsd checks a password against it, so both use this one.

use argon2::password_hash::{PasswordHash, PasswordHasher, SaltString, rand_core::OsRng};
use argon2::{Argon2, PasswordVerifier};

/// The hash to keep for `password`, with a salt of its own (a PHC string, `$argon2id$…`).
pub fn hash(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("can't hash the password: {e}"))
}

/// Whether `password` is the one `hash` was made from. A hash that can't be read takes none.
/// Slow on purpose (argon2): call it off an async runtime's threads.
pub fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_matches_its_hash_alone() {
        let h = hash("open sesame").unwrap();
        assert!(h.starts_with("$argon2"));
        assert!(verify("open sesame", &h));
        assert!(!verify("open Sesame", &h));
        assert!(!verify("open sesame", "not a hash"));
        // Salted: the same password hashes differently each time.
        assert_ne!(h, hash("open sesame").unwrap());
    }
}
