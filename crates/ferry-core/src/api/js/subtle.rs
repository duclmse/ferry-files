//! A script's `crypto.subtle` (`web.js` makes the objects): Web Crypto's algorithms, by
//! RustCrypto's crates. A key is held by the script as its bytes, hidden in its CryptoKey:
//! secrets as they are, private keys as PKCS #8 and public ones as SPKI, all in hex.
//!
//! An error starts with the name of the DOMException Web Crypto throws for it.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use base64::Engine;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, StreamCipher, block_padding};
use p256::elliptic_curve::Generate;
use rsa::traits::{PrivateKeyParts, PublicKeyParts};
use rsa::{BoxedUint, Oaep, Pkcs1v15Sign, Pss, RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::Digest;
use signature::hazmat::{PrehashSigner, PrehashVerifier};

/// The biggest RSA key a script may make, and the most PBKDF2 rounds: either takes long.
const RSA_BITS: usize = 8192;
const ROUNDS: u64 = 10_000_000;
/// The most bits derived at once.
const DERIVED: u64 = 1 << 16;

pub fn ask(op: &str, a: &Value) -> Result<Value, String> {
    match op {
        "generate" => generate(a),
        "import" => import(a),
        "export" => export(a),
        "public" => public_of(a).map(|k| json!(k)),
        "sign" => sign(a).map(|s| json!(hex::encode(s))),
        "verify" => verify(a).map(|ok| json!(ok)),
        "encrypt" => crypt(a, true).map(|b| json!(hex::encode(b))),
        "decrypt" => crypt(a, false).map(|b| json!(hex::encode(b))),
        "derive" => derive(a).map(|b| json!(hex::encode(b))),
        "pem" => pem(a),
        _ => Err(format!("NotSupportedError: crypto.subtle has no {op}.")),
    }
}

fn rng() -> rand_core::UnwrapErr<getrandom4::SysRng> {
    rand_core::UnwrapErr(getrandom4::SysRng)
}

fn text<'a>(a: &'a Value, k: &str) -> &'a str {
    a.get(k).and_then(Value::as_str).unwrap_or("")
}

fn bytes(a: &Value, k: &str) -> Result<Vec<u8>, String> {
    hex::decode(text(a, k)).map_err(|e| format!("DataError: {e}"))
}

fn data(e: impl std::fmt::Display) -> String {
    format!("DataError: {e}")
}

fn failed(e: impl std::fmt::Display) -> String {
    format!("OperationError: {e}")
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn unb64(a: &Value, k: &str) -> Result<Vec<u8>, String> {
    let s = a
        .get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("DataError: the JWK has no {k}."))?;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .map_err(data)
}

/// The key a question is about: its kind ("secret", "private", "public") and bytes.
fn key(a: &Value) -> Result<(&str, Vec<u8>), String> {
    let k = &a["key"];
    let bytes = hex::decode(text(k, "der")).map_err(data)?;
    Ok((text(k, "kind"), bytes))
}

/// `data` hashed by Web Crypto's `hash` name.
fn hashed(hash: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(match hash {
        "SHA-1" => sha1::Sha1::digest(data).to_vec(),
        "SHA-256" => sha2::Sha256::digest(data).to_vec(),
        "SHA-384" => sha2::Sha384::digest(data).to_vec(),
        "SHA-512" => sha2::Sha512::digest(data).to_vec(),
        _ => return Err(format!("NotSupportedError: no hash {hash}.")),
    })
}

/// Runs `$body` with `$D` the digest type `$hash` names.
macro_rules! by_hash {
    ($hash:expr, $D:ident => $body:expr) => {
        match $hash {
            "SHA-1" => {
                type $D = sha1::Sha1;
                $body
            }
            "SHA-256" => {
                type $D = sha2::Sha256;
                $body
            }
            "SHA-384" => {
                type $D = sha2::Sha384;
                $body
            }
            "SHA-512" => {
                type $D = sha2::Sha512;
                $body
            }
            h => Err(format!("NotSupportedError: no hash {h}.")),
        }
    };
}

fn hmac(hash: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    use hmac::{KeyInit, Mac};
    by_hash!(hash, D => {
        let mut m = hmac::Hmac::<D>::new_from_slice(key).map_err(data_err)?;
        m.update(data);
        Ok(m.finalize().into_bytes().to_vec())
    })
}

fn data_err(e: impl std::fmt::Display) -> String {
    data(e)
}

fn secret(n: usize) -> Vec<u8> {
    let mut b = vec![0; n];
    let _ = getrandom::fill(&mut b);
    b
}

fn generate(a: &Value) -> Result<Value, String> {
    let alg = text(a, "alg");
    match alg {
        "HMAC" => {
            let bits = a["length"].as_u64().unwrap_or(match text(a, "hash") {
                "SHA-384" | "SHA-512" => 1024,
                _ => 512,
            });
            if bits == 0 || bits > 4096 {
                return Err("OperationError: an HMAC key is 1 to 4096 bits here.".into());
            }
            Ok(json!({"secret": hex::encode(secret(bits.div_ceil(8) as usize))}))
        }
        "AES-GCM" | "AES-CBC" | "AES-CTR" | "AES-KW" => {
            let bits = a["length"].as_u64().unwrap_or(0);
            if ![128, 192, 256].contains(&bits) {
                return Err("OperationError: an AES key is 128, 192 or 256 bits.".into());
            }
            Ok(json!({"secret": hex::encode(secret(bits as usize / 8))}))
        }
        "RSASSA-PKCS1-v1_5" | "RSA-PSS" | "RSA-OAEP" => {
            let bits = a["bits"].as_u64().unwrap_or(2048) as usize;
            if !(1024..=RSA_BITS).contains(&bits) {
                return Err(format!(
                    "OperationError: an RSA key is 1024 to {RSA_BITS} bits here."
                ));
            }
            let e = bytes(a, "exp")?;
            let e = BoxedUint::from_be_slice_vartime(if e.is_empty() { &[1, 0, 1] } else { &e });
            let k = RsaPrivateKey::new_with_exp(&mut rng(), bits, e).map_err(failed)?;
            pair_rsa(&k)
        }
        "ECDSA" | "ECDH" => match text(a, "curve") {
            "P-256" => pair_ec(&p256::SecretKey::generate_from_rng(&mut rng())),
            "P-384" => pair_ec384(&p384::SecretKey::generate_from_rng(&mut rng())),
            c => Err(format!("NotSupportedError: no curve {c}.")),
        },
        "Ed25519" => {
            let k = ed25519_dalek::SigningKey::generate(&mut rng());
            pair_ed(&k)
        }
        _ => Err(format!(
            "NotSupportedError: crypto.subtle can't make {alg} keys."
        )),
    }
}

fn pair_rsa(k: &RsaPrivateKey) -> Result<Value, String> {
    use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};
    let private = k.to_pkcs8_der().map_err(failed)?;
    let public = k.to_public_key().to_public_key_der().map_err(failed)?;
    Ok(
        json!({"private": hex::encode(private.as_bytes()), "public": hex::encode(public.as_bytes())}),
    )
}

fn pair_ec(k: &p256::SecretKey) -> Result<Value, String> {
    use p256::pkcs8::{EncodePrivateKey, EncodePublicKey};
    let private = k.to_pkcs8_der().map_err(failed)?;
    let public = k.public_key().to_public_key_der().map_err(failed)?;
    Ok(
        json!({"private": hex::encode(private.as_bytes()), "public": hex::encode(public.as_bytes())}),
    )
}

fn pair_ec384(k: &p384::SecretKey) -> Result<Value, String> {
    use p384::pkcs8::{EncodePrivateKey, EncodePublicKey};
    let private = k.to_pkcs8_der().map_err(failed)?;
    let public = k.public_key().to_public_key_der().map_err(failed)?;
    Ok(
        json!({"private": hex::encode(private.as_bytes()), "public": hex::encode(public.as_bytes())}),
    )
}

fn pair_ed(k: &ed25519_dalek::SigningKey) -> Result<Value, String> {
    use ed25519_dalek::pkcs8::{EncodePrivateKey, EncodePublicKey};
    let private = k.to_pkcs8_der().map_err(failed)?;
    let public = k.verifying_key().to_public_key_der().map_err(failed)?;
    Ok(
        json!({"private": hex::encode(private.as_bytes()), "public": hex::encode(public.as_bytes())}),
    )
}

/// A private key's public one, as SPKI in hex.
fn public_of(a: &Value) -> Result<String, String> {
    let (_, der) = key(a)?;
    let pair = match text(a, "alg") {
        "ECDSA" | "ECDH" => match text(&a["key"], "curve") {
            "P-384" => pair_ec384(&ec384_private(&der)?)?,
            _ => pair_ec(&ec_private(&der)?)?,
        },
        "Ed25519" => pair_ed(&ed_private(&der)?)?,
        _ => pair_rsa(&rsa_private(&der)?)?,
    };
    Ok(text(&pair, "public").to_string())
}

fn rsa_private(der: &[u8]) -> Result<RsaPrivateKey, String> {
    use rsa::pkcs8::DecodePrivateKey;
    RsaPrivateKey::from_pkcs8_der(der).map_err(data)
}

fn rsa_public(der: &[u8]) -> Result<RsaPublicKey, String> {
    use rsa::pkcs8::DecodePublicKey;
    RsaPublicKey::from_public_key_der(der).map_err(data)
}

fn ec_private(der: &[u8]) -> Result<p256::SecretKey, String> {
    use p256::pkcs8::DecodePrivateKey;
    p256::SecretKey::from_pkcs8_der(der).map_err(data)
}

fn ec_public(der: &[u8]) -> Result<p256::PublicKey, String> {
    use p256::pkcs8::DecodePublicKey;
    p256::PublicKey::from_public_key_der(der).map_err(data)
}

fn ec384_private(der: &[u8]) -> Result<p384::SecretKey, String> {
    use p384::pkcs8::DecodePrivateKey;
    p384::SecretKey::from_pkcs8_der(der).map_err(data)
}

fn ec384_public(der: &[u8]) -> Result<p384::PublicKey, String> {
    use p384::pkcs8::DecodePublicKey;
    p384::PublicKey::from_public_key_der(der).map_err(data)
}

fn ed_private(der: &[u8]) -> Result<ed25519_dalek::SigningKey, String> {
    use ed25519_dalek::pkcs8::DecodePrivateKey;
    ed25519_dalek::SigningKey::from_pkcs8_der(der).map_err(data)
}

fn ed_public(der: &[u8]) -> Result<ed25519_dalek::VerifyingKey, String> {
    use ed25519_dalek::pkcs8::DecodePublicKey;
    ed25519_dalek::VerifyingKey::from_public_key_der(der).map_err(data)
}

fn uint(b: &[u8]) -> BoxedUint {
    BoxedUint::from_be_slice_vartime(b)
}

/// A key read in `format`: {kind, der}, with what's to know of it (an RSA key's bits and
/// exponent, an EC key's curve).
fn import(a: &Value) -> Result<Value, String> {
    let alg = text(a, "alg");
    let format = text(a, "format");
    let jwk = &a["jwk"];
    let raw = || bytes(a, "data");
    let done = |kind: &str, der: Vec<u8>| Ok(json!({"kind": kind, "der": hex::encode(der)}));
    match alg {
        "HMAC" | "AES-GCM" | "AES-CBC" | "AES-CTR" | "AES-KW" | "PBKDF2" | "HKDF" => {
            let k = match format {
                "raw" => raw()?,
                "jwk" => unb64(jwk, "k")?,
                f => return Err(format!("NotSupportedError: a {alg} key isn't read as {f}.")),
            };
            if alg.starts_with("AES") && ![16, 24, 32].contains(&k.len()) {
                return Err("DataError: an AES key is 128, 192 or 256 bits.".into());
            }
            done("secret", k)
        }
        "RSASSA-PKCS1-v1_5" | "RSA-PSS" | "RSA-OAEP" => {
            let (kind, der) = match format {
                "pkcs8" => {
                    let der = raw()?;
                    rsa_private(&der)?;
                    ("private", der)
                }
                "spki" => {
                    let der = raw()?;
                    rsa_public(&der)?;
                    ("public", der)
                }
                "jwk" => {
                    let (n, e) = (uint(&unb64(jwk, "n")?), uint(&unb64(jwk, "e")?));
                    if jwk.get("d").is_some() {
                        let d = uint(&unb64(jwk, "d")?);
                        let primes = vec![uint(&unb64(jwk, "p")?), uint(&unb64(jwk, "q")?)];
                        let k = RsaPrivateKey::from_components(n, e, d, primes).map_err(data)?;
                        let p = pair_rsa(&k)?;
                        ("private", hex::decode(text(&p, "private")).map_err(data)?)
                    } else {
                        use rsa::pkcs8::EncodePublicKey;
                        let k = RsaPublicKey::new(n, e).map_err(data)?;
                        let der = k.to_public_key_der().map_err(data)?;
                        ("public", der.as_bytes().to_vec())
                    }
                }
                f => return Err(format!("NotSupportedError: an RSA key isn't read as {f}.")),
            };
            let public = if kind == "private" {
                rsa_private(&der)?.to_public_key()
            } else {
                rsa_public(&der)?
            };
            Ok(json!({
                "kind": kind, "der": hex::encode(der),
                "bits": public.n().bits(),
                "exp": hex::encode(public.e().to_be_bytes_trimmed_vartime()),
            }))
        }
        "ECDSA" | "ECDH" => {
            let curve = match format {
                "jwk" => text(jwk, "crv"),
                _ => text(a, "curve"),
            };
            let (kind, der) = match (curve, format) {
                ("P-256", "jwk") | ("P-384", "jwk") => ec_jwk(curve, jwk)?,
                ("P-256", "raw") => {
                    use p256::pkcs8::EncodePublicKey;
                    let k = p256::PublicKey::from_sec1_bytes(&raw()?).map_err(data)?;
                    (
                        "public",
                        k.to_public_key_der().map_err(data)?.as_bytes().to_vec(),
                    )
                }
                ("P-384", "raw") => {
                    use p384::pkcs8::EncodePublicKey;
                    let k = p384::PublicKey::from_sec1_bytes(&raw()?).map_err(data)?;
                    (
                        "public",
                        k.to_public_key_der().map_err(data)?.as_bytes().to_vec(),
                    )
                }
                ("P-256", "pkcs8") => {
                    let d = raw()?;
                    ec_private(&d)?;
                    ("private", d)
                }
                ("P-384", "pkcs8") => {
                    let d = raw()?;
                    ec384_private(&d)?;
                    ("private", d)
                }
                ("P-256", "spki") => {
                    let d = raw()?;
                    ec_public(&d)?;
                    ("public", d)
                }
                ("P-384", "spki") => {
                    let d = raw()?;
                    ec384_public(&d)?;
                    ("public", d)
                }
                (c, f) => {
                    return Err(format!(
                        "NotSupportedError: an EC key on {c} isn't read as {f} here."
                    ));
                }
            };
            Ok(json!({"kind": kind, "der": hex::encode(der), "curve": curve}))
        }
        "Ed25519" => {
            use ed25519_dalek::pkcs8::EncodePublicKey;
            let (kind, der) = match format {
                "raw" => {
                    let b: [u8; 32] = raw()?.try_into().map_err(|_| data("not 32 bytes"))?;
                    let k = ed25519_dalek::VerifyingKey::from_bytes(&b).map_err(data)?;
                    (
                        "public",
                        k.to_public_key_der().map_err(data)?.as_bytes().to_vec(),
                    )
                }
                "pkcs8" => {
                    let d = raw()?;
                    ed_private(&d)?;
                    ("private", d)
                }
                "spki" => {
                    let d = raw()?;
                    ed_public(&d)?;
                    ("public", d)
                }
                "jwk" => {
                    if jwk.get("d").is_some() {
                        let b: [u8; 32] = unb64(jwk, "d")?
                            .try_into()
                            .map_err(|_| data("not 32 bytes"))?;
                        let p = pair_ed(&ed25519_dalek::SigningKey::from_bytes(&b))?;
                        ("private", hex::decode(text(&p, "private")).map_err(data)?)
                    } else {
                        let b: [u8; 32] = unb64(jwk, "x")?
                            .try_into()
                            .map_err(|_| data("not 32 bytes"))?;
                        let k = ed25519_dalek::VerifyingKey::from_bytes(&b).map_err(data)?;
                        (
                            "public",
                            k.to_public_key_der().map_err(data)?.as_bytes().to_vec(),
                        )
                    }
                }
                f => {
                    return Err(format!(
                        "NotSupportedError: an Ed25519 key isn't read as {f}."
                    ));
                }
            };
            done(kind, der)
        }
        _ => Err(format!("NotSupportedError: crypto.subtle has no {alg}.")),
    }
}

/// An EC JWK as PKCS #8 or SPKI.
fn ec_jwk(curve: &str, jwk: &Value) -> Result<(&'static str, Vec<u8>), String> {
    let point = [vec![4], unb64(jwk, "x")?, unb64(jwk, "y")?].concat();
    let private = jwk.get("d").is_some();
    macro_rules! read {
        ($c:ident) => {{
            use $c::pkcs8::{EncodePrivateKey, EncodePublicKey};
            if private {
                let k = $c::SecretKey::from_slice(&unb64(jwk, "d")?).map_err(data)?;
                if k.public_key().to_sec1_bytes()[..] != point[..] {
                    return Err("DataError: the JWK's d isn't its x and y's.".into());
                }
                Ok((
                    "private",
                    k.to_pkcs8_der().map_err(data)?.as_bytes().to_vec(),
                ))
            } else {
                let k = $c::PublicKey::from_sec1_bytes(&point).map_err(data)?;
                Ok((
                    "public",
                    k.to_public_key_der().map_err(data)?.as_bytes().to_vec(),
                ))
            }
        }};
    }
    match curve {
        "P-384" => read!(p384),
        _ => read!(p256),
    }
}

fn export(a: &Value) -> Result<Value, String> {
    let alg = text(a, "alg");
    let format = text(a, "format");
    let (kind, der) = key(a)?;
    let hexed = |b: &[u8]| Ok(json!(hex::encode(b)));
    match (kind, format) {
        ("secret", "raw") | ("private", "pkcs8") | ("public", "spki") => hexed(&der),
        ("secret", "jwk") => Ok(json!({"kty": "oct", "k": b64(&der)})),
        ("public", "raw") => match alg {
            "ECDSA" | "ECDH" => match text(&a["key"], "curve") {
                "P-384" => hexed(&ec384_public(&der)?.to_sec1_bytes()),
                _ => hexed(&ec_public(&der)?.to_sec1_bytes()),
            },
            "Ed25519" => hexed(ed_public(&der)?.as_bytes()),
            _ => Err(format!(
                "InvalidAccessError: a {alg} key isn't written as raw."
            )),
        },
        (_, "jwk") => match alg {
            "ECDSA" | "ECDH" => {
                let curve = text(&a["key"], "curve");
                let (point, d) = match (curve, kind) {
                    ("P-384", "private") => {
                        let k = ec384_private(&der)?;
                        (k.public_key().to_sec1_bytes(), Some(k.to_bytes().to_vec()))
                    }
                    ("P-384", _) => (ec384_public(&der)?.to_sec1_bytes(), None),
                    (_, "private") => {
                        let k = ec_private(&der)?;
                        (k.public_key().to_sec1_bytes(), Some(k.to_bytes().to_vec()))
                    }
                    _ => (ec_public(&der)?.to_sec1_bytes(), None),
                };
                let half = (point.len() - 1) / 2;
                let mut j = json!({
                    "kty": "EC", "crv": curve,
                    "x": b64(&point[1..1 + half]), "y": b64(&point[1 + half..]),
                });
                if let Some(d) = d {
                    j["d"] = json!(b64(&d));
                }
                Ok(j)
            }
            "Ed25519" => {
                let (x, d) = if kind == "private" {
                    let k = ed_private(&der)?;
                    (k.verifying_key().to_bytes(), Some(k.to_bytes()))
                } else {
                    (ed_public(&der)?.to_bytes(), None)
                };
                let mut j = json!({"kty": "OKP", "crv": "Ed25519", "x": b64(&x)});
                if let Some(d) = d {
                    j["d"] = json!(b64(&d));
                }
                Ok(j)
            }
            _ => {
                let bytes = |u: &BoxedUint| b64(&u.to_be_bytes_trimmed_vartime());
                if kind == "private" {
                    let mut k = rsa_private(&der)?;
                    k.precompute().map_err(failed)?;
                    let p = k.primes();
                    let (Some(dp), Some(dq), Some(qi)) = (k.dp(), k.dq(), k.crt_coefficient())
                    else {
                        return Err("OperationError: the key has no CRT values.".into());
                    };
                    Ok(json!({
                        "kty": "RSA", "n": bytes(k.n().as_ref()), "e": bytes(k.e()),
                        "d": bytes(k.d()), "p": bytes(&p[0]), "q": bytes(&p[1]),
                        "dp": bytes(dp), "dq": bytes(dq), "qi": bytes(&qi),
                    }))
                } else {
                    let k = rsa_public(&der)?;
                    Ok(json!({"kty": "RSA", "n": bytes(k.n().as_ref()), "e": bytes(k.e())}))
                }
            }
        },
        (k, f) => Err(format!(
            "InvalidAccessError: a {k} key isn't written as {f}."
        )),
    }
}

fn sign(a: &Value) -> Result<Vec<u8>, String> {
    let alg = text(a, "alg");
    let hash = text(a, "hash");
    let msg = bytes(a, "data")?;
    let (kind, der) = key(a)?;
    let need = |want: &str| {
        if kind == want {
            Ok(())
        } else {
            Err(format!(
                "InvalidAccessError: {alg} signs with a {want} key."
            ))
        }
    };
    match alg {
        "HMAC" => {
            need("secret")?;
            hmac(hash, &der, &msg)
        }
        "RSASSA-PKCS1-v1_5" => {
            need("private")?;
            let k = rsa_private(&der)?;
            let h = hashed(hash, &msg)?;
            by_hash!(hash, D => k.sign(Pkcs1v15Sign::new::<D>(), &h).map_err(failed))
        }
        "RSA-PSS" => {
            need("private")?;
            let k = rsa_private(&der)?;
            let h = hashed(hash, &msg)?;
            let salt = a["saltLength"].as_u64().unwrap_or(32) as usize;
            by_hash!(hash, D => k
                .sign_with_rng(&mut rng(), Pss::<D>::new_with_salt(salt), &h)
                .map_err(failed))
        }
        "ECDSA" => {
            need("private")?;
            let h = hashed(hash, &msg)?;
            match text(&a["key"], "curve") {
                "P-384" => {
                    let k = p384::ecdsa::SigningKey::from(ec384_private(&der)?);
                    let s: p384::ecdsa::Signature = k.sign_prehash(&h).map_err(failed)?;
                    Ok(s.to_bytes().to_vec())
                }
                _ => {
                    let k = p256::ecdsa::SigningKey::from(ec_private(&der)?);
                    let s: p256::ecdsa::Signature = k.sign_prehash(&h).map_err(failed)?;
                    Ok(s.to_bytes().to_vec())
                }
            }
        }
        "Ed25519" => {
            use signature::Signer;
            need("private")?;
            Ok(ed_private(&der)?.sign(&msg).to_bytes().to_vec())
        }
        _ => Err(format!("NotSupportedError: {alg} doesn't sign.")),
    }
}

fn verify(a: &Value) -> Result<bool, String> {
    let alg = text(a, "alg");
    let hash = text(a, "hash");
    let msg = bytes(a, "data")?;
    let sig = bytes(a, "sig")?;
    let (kind, der) = key(a)?;
    if alg != "HMAC" && kind != "public" {
        return Err(format!(
            "InvalidAccessError: {alg} verifies with a public key."
        ));
    }
    Ok(match alg {
        "HMAC" => {
            let want = hmac(hash, &der, &msg)?;
            want.len() == sig.len() && want.iter().zip(&sig).fold(0, |d, (x, y)| d | (x ^ y)) == 0
        }
        "RSASSA-PKCS1-v1_5" => {
            let k = rsa_public(&der)?;
            let h = hashed(hash, &msg)?;
            by_hash!(hash, D => Ok::<_, String>(k.verify(Pkcs1v15Sign::new::<D>(), &h, &sig).is_ok()))?
        }
        "RSA-PSS" => {
            let k = rsa_public(&der)?;
            let h = hashed(hash, &msg)?;
            let salt = a["saltLength"].as_u64().unwrap_or(32) as usize;
            by_hash!(hash, D => Ok::<_, String>(k.verify(Pss::<D>::new_with_salt(salt), &h, &sig).is_ok()))?
        }
        "ECDSA" => {
            let h = hashed(hash, &msg)?;
            match text(&a["key"], "curve") {
                "P-384" => {
                    let k = p384::ecdsa::VerifyingKey::from(ec384_public(&der)?);
                    match p384::ecdsa::Signature::from_slice(&sig) {
                        Ok(s) => k.verify_prehash(&h, &s).is_ok(),
                        Err(_) => false,
                    }
                }
                _ => {
                    let k = p256::ecdsa::VerifyingKey::from(ec_public(&der)?);
                    match p256::ecdsa::Signature::from_slice(&sig) {
                        Ok(s) => k.verify_prehash(&h, &s).is_ok(),
                        Err(_) => false,
                    }
                }
            }
        }
        "Ed25519" => {
            let k = ed_public(&der)?;
            match ed25519_dalek::Signature::from_slice(&sig) {
                Ok(s) => k.verify_strict(&msg, &s).is_ok(),
                Err(_) => false,
            }
        }
        _ => return Err(format!("NotSupportedError: {alg} doesn't verify.")),
    })
}

fn crypt(a: &Value, encrypt: bool) -> Result<Vec<u8>, String> {
    let alg = text(a, "alg");
    let msg = bytes(a, "data")?;
    let (kind, k) = key(a)?;
    match alg {
        "AES-GCM" => {
            let iv = bytes(a, "iv")?;
            if iv.len() != 12 {
                return Err("NotSupportedError: AES-GCM takes a 12-byte iv here.".into());
            }
            if a["tagLength"].as_u64().is_some_and(|t| t != 128) {
                return Err("NotSupportedError: AES-GCM's tag is 128 bits here.".into());
            }
            let aad = bytes(a, "aad")?;
            let p = Payload {
                msg: &msg,
                aad: &aad,
            };
            let nonce =
                aes_gcm::Nonce::<aes_gcm::aead::consts::U12>::try_from(&iv[..]).map_err(failed)?;
            macro_rules! go {
                ($C:ty) => {{
                    let c = <$C>::new_from_slice(&k).map_err(data)?;
                    if encrypt {
                        c.encrypt(&nonce, p).map_err(failed)
                    } else {
                        c.decrypt(&nonce, p)
                            .map_err(|_| failed("the data or its key is wrong."))
                    }
                }};
            }
            match k.len() {
                16 => go!(aes_gcm::Aes128Gcm),
                24 => go!(aes_gcm::AesGcm<aes::Aes192, aes_gcm::aead::consts::U12>),
                _ => go!(aes_gcm::Aes256Gcm),
            }
        }
        "AES-CBC" => {
            let iv = bytes(a, "iv")?;
            if iv.len() != 16 {
                return Err("OperationError: AES-CBC takes a 16-byte iv.".into());
            }
            macro_rules! go {
                ($A:ty) => {{
                    if encrypt {
                        let c = cbc::Encryptor::<$A>::new_from_slices(&k, &iv).map_err(data)?;
                        Ok(c.encrypt_padded_vec::<block_padding::Pkcs7>(&msg))
                    } else {
                        let c = cbc::Decryptor::<$A>::new_from_slices(&k, &iv).map_err(data)?;
                        c.decrypt_padded_vec::<block_padding::Pkcs7>(&msg)
                            .map_err(|_| failed("the data or its key is wrong."))
                    }
                }};
            }
            match k.len() {
                16 => go!(aes::Aes128),
                24 => go!(aes::Aes192),
                _ => go!(aes::Aes256),
            }
        }
        "AES-CTR" => {
            let iv = bytes(a, "counter")?;
            if iv.len() != 16 {
                return Err("OperationError: AES-CTR takes a 16-byte counter.".into());
            }
            let mut buf = msg;
            macro_rules! go {
                ($A:ty) => {{
                    match a["length"].as_u64().unwrap_or(64) {
                        32 => ctr::Ctr32BE::<$A>::new_from_slices(&k, &iv)
                            .map_err(data)?
                            .apply_keystream(&mut buf),
                        128 => ctr::Ctr128BE::<$A>::new_from_slices(&k, &iv)
                            .map_err(data)?
                            .apply_keystream(&mut buf),
                        64 => ctr::Ctr64BE::<$A>::new_from_slices(&k, &iv)
                            .map_err(data)?
                            .apply_keystream(&mut buf),
                        n => {
                            return Err(format!(
                                "NotSupportedError: AES-CTR counts in 32, 64 or 128 bits here, not {n}."
                            ));
                        }
                    }
                }};
            }
            match k.len() {
                16 => go!(aes::Aes128),
                24 => go!(aes::Aes192),
                _ => go!(aes::Aes256),
            }
            Ok(buf)
        }
        "RSA-OAEP" => {
            let hash = text(a, "hash");
            let label = bytes(a, "label")?;
            by_hash!(hash, D => {
                let pad = if label.is_empty() {
                    Oaep::<D>::new()
                } else {
                    Oaep::<D>::new_with_label(label.clone())
                };
                if encrypt {
                    if kind != "public" {
                        return Err("InvalidAccessError: RSA-OAEP encrypts with a public key.".into());
                    }
                    rsa_public(&k)?.encrypt(&mut rng(), pad, &msg).map_err(failed)
                } else {
                    if kind != "private" {
                        return Err("InvalidAccessError: RSA-OAEP decrypts with a private key.".into());
                    }
                    rsa_private(&k)?.decrypt(pad, &msg).map_err(failed)
                }
            })
        }
        _ => Err(format!(
            "NotSupportedError: {alg} doesn't {}.",
            if encrypt { "encrypt" } else { "decrypt" }
        )),
    }
}

fn derive(a: &Value) -> Result<Vec<u8>, String> {
    let alg = text(a, "alg");
    let hash = text(a, "hash");
    let bits = a["bits"].as_u64().unwrap_or(0);
    if bits == 0 || !bits.is_multiple_of(8) || bits > DERIVED {
        return Err(format!(
            "OperationError: derive a multiple of 8 bits, up to {DERIVED}."
        ));
    }
    let (_, k) = key(a)?;
    let salt = bytes(a, "salt")?;
    let mut out = vec![0; bits as usize / 8];
    match alg {
        "PBKDF2" => {
            let rounds = a["iterations"].as_u64().unwrap_or(0);
            if rounds == 0 || rounds > ROUNDS {
                return Err(format!(
                    "OperationError: PBKDF2 runs 1 to {ROUNDS} rounds here."
                ));
            }
            by_hash!(hash, D => {
                pbkdf2::pbkdf2_hmac::<D>(&k, &salt, rounds as u32, &mut out);
                Ok::<_, String>(())
            })?;
        }
        "HKDF" => {
            let info = bytes(a, "info")?;
            by_hash!(hash, D => hkdf::Hkdf::<D>::new(Some(&salt), &k)
                .expand(&info, &mut out)
                .map_err(failed))?;
        }
        "ECDH" => {
            let (_, other) = (0, hex::decode(text(&a["public"], "der")).map_err(data)?);
            let shared = match text(&a["key"], "curve") {
                "P-384" => {
                    let s = p384::ecdh::diffie_hellman(
                        ec384_private(&k)?.to_nonzero_scalar(),
                        ec384_public(&other)?.as_affine(),
                    );
                    s.raw_secret_bytes().to_vec()
                }
                _ => {
                    let s = p256::ecdh::diffie_hellman(
                        ec_private(&k)?.to_nonzero_scalar(),
                        ec_public(&other)?.as_affine(),
                    );
                    s.raw_secret_bytes().to_vec()
                }
            };
            if out.len() > shared.len() {
                return Err("OperationError: that's more bits than the curve has.".into());
            }
            let n = out.len();
            out.copy_from_slice(&shared[..n]);
        }
        _ => return Err(format!("NotSupportedError: {alg} doesn't derive.")),
    }
    Ok(out)
}

/// A key as Node reads one: PEM text, or DER with the type it's said to be. What it is:
/// {kind, der, alg ("RSA", "EC", "Ed25519"), curve, bits}, private keys as PKCS #8 and public ones
/// as SPKI.
fn pem(a: &Value) -> Result<Value, String> {
    let (label, der) = match a.get("pem").and_then(Value::as_str) {
        Some(text) => {
            let start = text
                .find("-----BEGIN ")
                .ok_or("DataError: that isn't a PEM key.")?;
            let rest = &text[start + 11..];
            let end = rest
                .find("-----")
                .ok_or("DataError: that isn't a PEM key.")?;
            let label = rest[..end].to_string();
            let body = &rest[end + 5..];
            let stop = body
                .find("-----END")
                .ok_or("DataError: the PEM key has no end.")?;
            let b64: String = body[..stop]
                .lines()
                .filter(|l| !l.contains(':'))
                .collect::<String>()
                .split_whitespace()
                .collect();
            let der = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(data)?;
            (label, der)
        }
        None => {
            let der = bytes(a, "data").or_else(|_| bytes(a, "der"))?;
            let label = match (text(a, "type"), text(a, "want")) {
                ("pkcs1", "public") => "RSA PUBLIC KEY",
                ("pkcs1", _) => "RSA PRIVATE KEY",
                ("sec1", _) => "EC PRIVATE KEY",
                ("spki", _) | (_, "public") => "PUBLIC KEY",
                _ => "PRIVATE KEY",
            };
            (label.to_string(), der)
        }
    };
    let out = |kind: &str, der: Vec<u8>, alg: &str, curve: Option<&str>, bits: Option<u32>| json!({"kind": kind, "der": hex::encode(der), "alg": alg, "curve": curve, "bits": bits});
    let rsa_bits = |k: &RsaPublicKey| k.n().bits();
    match label.as_str() {
        "PRIVATE KEY" => {
            if let Ok(k) = rsa_private(&der) {
                return Ok(out(
                    "private",
                    der,
                    "RSA",
                    None,
                    Some(rsa_bits(&k.to_public_key())),
                ));
            }
            if ec_private(&der).is_ok() {
                return Ok(out("private", der, "EC", Some("P-256"), None));
            }
            if ec384_private(&der).is_ok() {
                return Ok(out("private", der, "EC", Some("P-384"), None));
            }
            if ed_private(&der).is_ok() {
                return Ok(out("private", der, "Ed25519", None, None));
            }
            Err("DataError: Ferry reads RSA, P-256, P-384 and Ed25519 keys.".into())
        }
        "PUBLIC KEY" => {
            if let Ok(k) = rsa_public(&der) {
                return Ok(out("public", der, "RSA", None, Some(rsa_bits(&k))));
            }
            if ec_public(&der).is_ok() {
                return Ok(out("public", der, "EC", Some("P-256"), None));
            }
            if ec384_public(&der).is_ok() {
                return Ok(out("public", der, "EC", Some("P-384"), None));
            }
            if ed_public(&der).is_ok() {
                return Ok(out("public", der, "Ed25519", None, None));
            }
            Err("DataError: Ferry reads RSA, P-256, P-384 and Ed25519 keys.".into())
        }
        "RSA PRIVATE KEY" => {
            use rsa::pkcs1::DecodeRsaPrivateKey;
            let k = RsaPrivateKey::from_pkcs1_der(&der).map_err(data)?;
            let p = pair_rsa(&k)?;
            let der = hex::decode(text(&p, "private")).map_err(data)?;
            Ok(out(
                "private",
                der,
                "RSA",
                None,
                Some(rsa_bits(&k.to_public_key())),
            ))
        }
        "RSA PUBLIC KEY" => {
            use rsa::pkcs1::DecodeRsaPublicKey;
            use rsa::pkcs8::EncodePublicKey;
            let k = RsaPublicKey::from_pkcs1_der(&der).map_err(data)?;
            let spki = k.to_public_key_der().map_err(data)?.as_bytes().to_vec();
            Ok(out("public", spki, "RSA", None, Some(rsa_bits(&k))))
        }
        "EC PRIVATE KEY" => {
            if let Ok(k) = p256::SecretKey::from_sec1_der(&der) {
                let p = pair_ec(&k)?;
                let der = hex::decode(text(&p, "private")).map_err(data)?;
                return Ok(out("private", der, "EC", Some("P-256"), None));
            }
            let k = p384::SecretKey::from_sec1_der(&der).map_err(data)?;
            let p = pair_ec384(&k)?;
            let der = hex::decode(text(&p, "private")).map_err(data)?;
            Ok(out("private", der, "EC", Some("P-384"), None))
        }
        "ENCRYPTED PRIVATE KEY" => {
            Err("NotSupportedError: Ferry doesn't read encrypted keys: decrypt it first.".into())
        }
        l => Err(format!("DataError: Ferry doesn't read a {l}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_encrypts_and_derives_as_described() {
        // RFC 4231's first case.
        let key = json!({"kind": "secret", "der": "0b".repeat(20)});
        let mac = sign(&json!({"alg": "HMAC", "hash": "SHA-256", "key": key,
            "data": hex::encode("Hi There")}))
        .unwrap();
        assert_eq!(
            hex::encode(mac),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // RFC 6070's PBKDF2-HMAC-SHA1.
        let k = json!({"kind": "secret", "der": hex::encode("password")});
        let d = derive(&json!({"alg": "PBKDF2", "hash": "SHA-1", "key": k,
            "salt": hex::encode("salt"), "iterations": 2, "bits": 160}))
        .unwrap();
        assert_eq!(hex::encode(d), "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957");
        // What's encrypted comes back, and each kind of key signs and verifies.
        let aes = json!({"kind": "secret", "der": "00".repeat(32)});
        for (alg, more) in [
            ("AES-GCM", json!({"iv": "00".repeat(12)})),
            ("AES-CBC", json!({"iv": "00".repeat(16)})),
            ("AES-CTR", json!({"counter": "00".repeat(16), "length": 64})),
        ] {
            let mut a = json!({"alg": alg, "key": aes, "data": hex::encode("secret words")});
            a.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let c = crypt(&a, true).unwrap();
            a["data"] = json!(hex::encode(c));
            assert_eq!(crypt(&a, false).unwrap(), b"secret words", "{alg}");
        }
        for (alg, more) in [
            ("ECDSA", json!({"curve": "P-256", "hash": "SHA-256"})),
            ("ECDSA", json!({"curve": "P-384", "hash": "SHA-384"})),
            ("Ed25519", json!({})),
            (
                "RSASSA-PKCS1-v1_5",
                json!({"bits": 1024, "hash": "SHA-256"}),
            ),
            (
                "RSA-PSS",
                json!({"bits": 1024, "hash": "SHA-256", "saltLength": 32}),
            ),
        ] {
            let mut a = json!({"alg": alg});
            a.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let pair = generate(&a).unwrap();
            let curve = a["curve"].clone();
            a["key"] = json!({"kind": "private", "der": pair["private"], "curve": curve});
            a["data"] = json!(hex::encode("signed"));
            let s = sign(&a).unwrap();
            a["key"] = json!({"kind": "public", "der": pair["public"], "curve": curve});
            a["sig"] = json!(hex::encode(&s));
            assert!(verify(&a).unwrap(), "{alg}");
            a["data"] = json!(hex::encode("other"));
            assert!(!verify(&a).unwrap(), "{alg}");
            // Written as a JWK and read back, it's the same key.
            a["format"] = json!("jwk");
            let jwk = export(&a).unwrap();
            a["jwk"] = jwk;
            let back = import(&a).unwrap();
            assert_eq!(back["der"], pair["public"], "{alg}");
        }
    }
}
