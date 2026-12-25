//! Whether an archive is signed. A signature covers what's in the archive, so a changed one no
//! longer fits it, and what checks it (Android, iOS, Java, NuGet, Visual Studio) may refuse it.

use super::split;
use crate::device::reader::RangeReader;
use crate::device::{Device, Result, basename};
use ferry_zip::Zip;
use std::io::{Read, Seek, SeekFrom};

/// The end of an APK's signing block (signature schemes v2 and later), just before the
/// directory: https://source.android.com/docs/security/apksigning/v2
const APK_BLOCK: &[u8; 16] = b"APK Sig Block 42";

/// The signed archives that a change at `path`, a file or folder in an archive, would change:
/// that archive, and those it's in.
pub fn signed(dev: &Device, path: &str) -> Result<Vec<String>> {
    let mut found = vec![];
    let mut at = path;
    while let Some((archive, _)) = split(at) {
        if is_signed(dev, archive)? {
            found.push(archive.to_string());
        }
        at = archive;
    }
    Ok(found)
}

fn is_signed(dev: &Device, archive: &str) -> Result<bool> {
    let (st, tree) = super::opened(dev, archive)?;
    if by_names(tree.all.keys().map(String::as_str)) {
        return Ok(true);
    }
    if !basename(archive).to_ascii_lowercase().ends_with(".apk") {
        return Ok(false);
    }
    Ok(has_block(RangeReader::of(dev, archive, st.size)))
}

fn has_block(from: impl Read + Seek) -> bool {
    let Ok(zip) = Zip::open(from) else {
        return false;
    };
    let Some(at) = zip.directory_start().checked_sub(16) else {
        return false;
    };
    let mut from = zip.into_inner();
    let mut end = [0; 16];
    from.seek(SeekFrom::Start(at)).is_ok() && from.read_exact(&mut end).is_ok() && end == *APK_BLOCK
}

/// Whether the names in an archive include a signature's.
fn by_names<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    // A JAR's (and an APK's v1): META-INF/NAME.SF with NAME.RSA, .DSA or .EC beside it.
    let (mut lists, mut keys) = (vec![], vec![]);
    for name in names {
        let parts: Vec<&str> = name.split('/').collect();
        match parts.as_slice() {
            // NuGet's, and a VSIX's (an OPC package's digital signature).
            [".signature.p7s"] | ["package", "services", "digital-signature", _, ..] => {
                return true;
            }
            // An iOS app's.
            ["Payload", app, "_CodeSignature", _, ..] if app.ends_with(".app") => return true,
            [meta, file] if meta.eq_ignore_ascii_case("META-INF") => {
                let file = file.to_ascii_uppercase();
                match file.rsplit_once('.') {
                    Some((n, "SF")) => lists.push(n.to_string()),
                    Some((n, "RSA" | "DSA" | "EC")) => keys.push(n.to_string()),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    lists.iter().any(|n| keys.contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_are_told_by_their_names() {
        let is = |names: &[&str]| by_names(names.iter().copied());
        assert!(is(&["META-INF/CERT.SF", "META-INF/CERT.RSA", "a.dex"]));
        assert!(is(&["META-INF/me.sf", "META-INF/me.ec"]));
        assert!(!is(&["META-INF/MANIFEST.MF", "META-INF/A.SF", "x/A.RSA"]));
        assert!(!is(&["META-INF/A.SF", "META-INF/B.RSA"]));
        assert!(is(&["Payload/Go.app/_CodeSignature/CodeResources"]));
        assert!(is(&[".signature.p7s", "lib/a.dll"]));
        assert!(is(&["package/services/digital-signature/origin.psdor"]));
        assert!(!is(&["docs/.signature.p7s", "Payload/readme.txt"]));
    }

    #[test]
    fn an_apks_block_is_found_before_its_directory() {
        let zip = ferry_zip::write([("a.dex", &b"code"[..], true)]).unwrap();
        assert!(!has_block(std::io::Cursor::new(&zip)));
        let z = Zip::open(std::io::Cursor::new(&zip)).unwrap();
        let at = z.directory_start() as usize;
        // As apksigner puts it: between the entries and the directory, whose place moves.
        let mut signed = zip[..at].to_vec();
        signed.extend(APK_BLOCK);
        signed.extend(&zip[at..]);
        let end = signed.len() - 22 + 16;
        signed[end..end + 4].copy_from_slice(&(at as u32 + 16).to_le_bytes());
        assert!(has_block(std::io::Cursor::new(&signed)));
    }
}
