// Shared by the build scripts of the programs that print a version (fsd, fs, fs-ext-sftpd), each
// with `include!("../../build/version.rs")`: a build script can't depend on another crate's code
// without a crate of its own for it.

/// Sets `BUILD_VERSION` for `env!`: the crate's version and the commit built, with "-dirty" when
/// `sources` (the program's crates and Cargo.lock, relative to the crate) differ from it, as in
/// "0.1.0 (e2cfdee428-dirty)". The version alone outside a git checkout (a source archive) or
/// without git, unless the commit is given as `BUILD_COMMIT`.
fn build_version(sources: &[&str]) {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let shown = |commit: &str| {
        let v = if commit.is_empty() {
            version.clone()
        } else {
            format!("{version} ({commit})")
        };
        println!("cargo:rustc-env=BUILD_VERSION={v}");
    };
    println!("cargo:rerun-if-env-changed=BUILD_COMMIT");
    if let Ok(given) = std::env::var("BUILD_COMMIT") {
        return shown(&given);
    }
    let hash = git(&["rev-parse", "--short=10", "HEAD"]).unwrap_or_default();
    if !hash.is_empty() {
        // Without rerun-if-changed lines Cargo reruns this on any change in the crate; with
        // them, only on a new commit or checkout (HEAD, its branch, packed refs) and edits to the
        // sources. Not on git's index, which git (and an editor's git) rewrites all the time.
        let mut watched = vec!["HEAD".to_string(), "packed-refs".into()];
        if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
            watched.push(branch);
        }
        for name in watched {
            // A path that doesn't exist would make Cargo rerun this on every build.
            if let Some(p) = git(&["rev-parse", "--git-path", &name])
                .filter(|p| std::path::Path::new(p).exists())
            {
                println!("cargo:rerun-if-changed={p}");
            }
        }
        for s in sources {
            println!("cargo:rerun-if-changed={s}");
        }
    }
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(sources);
    let dirty = !hash.is_empty() && git(&status).is_some_and(|s| !s.is_empty());
    shown(&if dirty { format!("{hash}-dirty") } else { hash });
}

/// git's output, trimmed, run in the crate's folder; None when it fails or isn't there.
fn git(args: &[&str]) -> Option<String> {
    // No optional locks: `git status` would otherwise refresh the index as it reads it.
    let out = std::process::Command::new("git")
        .arg("--no-optional-locks")
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
