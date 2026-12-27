//! The mark a browser leaves on what it downloads, for Ferry's files from nearby computers and
//! fsd's from web addresses.

use std::path::Path;

/// Marks the file at `path` as come from another computer, as a browser does what it downloads,
/// so the system asks before a program in it runs: macOS's quarantine, Windows' zone. Linux has
/// none. A disk that can't hold the mark goes without.
pub fn mark(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mark = format!("0081;{now:x};Ferry;");
        let _ = xattr::set(path, "com.apple.quarantine", mark.as_bytes());
    }
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = path;
}
