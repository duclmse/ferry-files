//! The six digits two people compare to pair their computers.
//!
//! The one that connected holds itself to a random number first, by its hash (`commitment`), then
//! the other says its own number, then the first number is shown. Six digits made from the
//! connection alone wouldn't do: someone between the two could try a million keys of their own
//! beforehand until both screens showed the same digits. Held to a number before hearing the
//! other, they get one guess in a million, and both people see each guess.

use super::tls::Print;
use ring::digest::{Context, SHA256};

pub type Nonce = [u8; 32];

pub fn nonce() -> Result<Nonce, String> {
    let mut n = [0; 32];
    getrandom::fill(&mut n).map_err(|e| format!("The system gave no random number: {e}"))?;
    Ok(n)
}

/// The SHA-256 of `parts`, each of a fixed length but the first, which names what it's for.
fn hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut c = Context::new(&SHA256);
    for p in parts {
        c.update(p);
    }
    c.finish().as_ref().try_into().expect("SHA-256 is 32 bytes")
}

/// What the computer that connects (`client`) sends of its number first.
pub fn commitment(client: &Print, server: &Print, nonce: &Nonce) -> [u8; 32] {
    hash(&[b"ferry-files pairing commitment 1\0", client, server, nonce])
}

/// The digits both show, "123 456".
pub fn code(
    binding: &[u8; 32],
    client: &Print,
    server: &Print,
    client_nonce: &Nonce,
    server_nonce: &Nonce,
) -> String {
    let h = hash(&[
        b"ferry-files pairing code 1\0",
        binding,
        client,
        server,
        client_nonce,
        server_nonce,
    ]);
    let n = u64::from_be_bytes(h[..8].try_into().expect("8 bytes")) % 1_000_000;
    format!("{:03} {:03}", n / 1000, n % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_depends_on_every_part() {
        let z = [0u8; 32];
        let o = [1u8; 32];
        let all = code(&z, &z, &z, &z, &z);
        assert_eq!(all.len(), 7);
        for c in [
            code(&o, &z, &z, &z, &z),
            code(&z, &o, &z, &z, &z),
            code(&z, &z, &o, &z, &z),
            code(&z, &z, &z, &o, &z),
            code(&z, &z, &z, &z, &o),
        ] {
            assert_ne!(c, all);
        }
        assert_ne!(commitment(&z, &o, &z), commitment(&o, &z, &z));
    }
}
