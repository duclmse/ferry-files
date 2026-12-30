fn main() {
    // CUDA's runtime (cudart_static, in candle-kernels) was built for the static C runtime and asks
    // for libcmt, where Rust links the DLL one: leave libcmt out, or MSVC's linker warns (LNK4098).
    // Only a program's own build script can say so: a dependency's link-arg isn't passed on.
    if std::env::var_os("CARGO_FEATURE_CUDA").is_some()
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg=/NODEFAULTLIB:libcmt.lib");
    }
    windows_name();
    // The crates fsd is built from, as scripts/ferry.sh's `fsd_stale` lists them.
    build_version(&[
        ".",
        "../fs-common",
        "../fs-protocol",
        "../ferry-zip",
        "../ferry-text",
        "../../Cargo.lock",
    ]);
    #[cfg(feature = "http")]
    web_page();
    logic_wasm();

    #[cfg(feature = "grpc")]
    {
        // Use the bundled protoc binary - eliminates the need for protoc on PATH
        // on Windows and other platforms that don't package it by default.
        let protoc = protoc_bin_vendored::protoc_bin_path()
            .expect("protoc-bin-vendored: could not locate bundled protoc binary");
        // SAFETY: a build script runs on one thread.
        unsafe { std::env::set_var("PROTOC", protoc) };

        let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());

        tonic_prost_build::configure()
            .build_server(true)
            // The tests call the server through it; nothing else in fsd does.
            .build_client(true)
            // Emit a file descriptor set so tonic-reflection can enumerate RPCs.
            .file_descriptor_set_path(out_dir.join("fs_descriptor.bin"))
            .compile_protos(
                &["../fs-protocol/proto/fs.proto"],
                &["../fs-protocol/proto"],
            )
            .unwrap_or_else(|e| panic!("tonic_prost_build failed: {e}"));
    }
}

/// The name Windows shows for fsd.exe, in Task Manager and when it asks about a program. fsd works
/// without it, so a computer with no resource compiler still builds it.
fn windows_name() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set("FileDescription", "Ferry Service");
    res.set("ProductName", "Ferry");
    if let Err(e) = res.compile() {
        println!("cargo:warning=fsd.exe is built without its name for Windows ({e})");
    }
}

/// The web page, which `rest.rs` builds in from `FSD_PAGE`. It isn't kept in git: `npm run build`
/// in web/ writes `web/index.html`, and when it's missing, as in a fresh clone, that's run here.
/// Without npm that fails: fsd is built with a page that says so, and its API works as ever.
#[cfg(feature = "http")]
fn web_page() {
    use std::path::PathBuf;
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let file = here.join("web").join("index.html");
    println!("cargo:rerun-if-changed={}", file.display());
    if !file.exists()
        && let Err(e) = build_page(&here.join("..").join("..").join("web"), &file)
    {
        println!(
            "cargo:warning=fsd is built without its web page ({e}): install Node.js, then run `npm ci` and `npm run build` in web/"
        );
        let stand_in = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("index.html");
        std::fs::write(
            &stand_in,
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Ferry</title>\
                 <p>This fsd was built without its web page. Its API works. To get the page, run \
                 <code>npm ci</code> and <code>npm run build</code> in <code>web/</code>, then \
                 build fsd again.</p>",
        )
        .unwrap();
        println!("cargo:rustc-env=FSD_PAGE={}", stand_in.display());
        return;
    }
    println!("cargo:rustc-env=FSD_PAGE={}", file.display());
}

#[cfg(feature = "http")]
fn build_page(web: &std::path::Path, file: &std::path::Path) -> Result<(), String> {
    let npm = |args: &[&str]| {
        let ok = std::process::Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" })
            .args(args)
            .current_dir(web)
            .status()
            .map_err(|e| format!("npm didn't start: {e}"))?
            .success();
        if ok {
            Ok(())
        } else {
            Err(format!("npm {} failed", args.join(" ")))
        }
    };
    // Written by npm when an install finishes.
    if !web.join("node_modules").join(".package-lock.json").exists() {
        npm(&["ci"])?;
    }
    npm(&["run", "build"])?;
    if file.exists() {
        Ok(())
    } else {
        Err("npm run build wrote no page".into())
    }
}

/// The web page's WebAssembly (ferry-logic's `web` feature), which `rest.rs` builds in from
/// `FSD_WASM`. It isn't kept in git: `npm run wasm` in web/ writes `web/logic.wasm` (shrunk by
/// wasm-opt), and when it's missing, as in a fresh clone, it's built here (without wasm-opt, in
/// target/fsd-wasm, so as not to wait on this build's own lock) and written there for next time.
/// Without Rust's wasm32 target that fails: fsd is built with none, says so, and its page
/// answers `/logic.wasm` with Not found.
fn logic_wasm() {
    use std::path::PathBuf;
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let file = here.join("web").join("logic.wasm");
    println!("cargo:rerun-if-changed={}", file.display());
    if !file.exists()
        && let Err(e) = build_wasm(&here, &file)
    {
        println!(
            "cargo:warning=fsd is built without its web page's logic.wasm ({e}): run `npm run wasm` in web/, or `rustup target add wasm32-unknown-unknown`"
        );
        let empty = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("logic.wasm");
        std::fs::write(&empty, b"").unwrap();
        println!("cargo:rustc-env=FSD_WASM={}", empty.display());
        return;
    }
    println!("cargo:rustc-env=FSD_WASM={}", file.display());
}

fn build_wasm(here: &std::path::Path, file: &std::path::Path) -> Result<(), String> {
    let root = here.join("..").join("..");
    let target = "wasm32-unknown-unknown";
    let dir = root.join("target").join("fsd-wasm");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = std::process::Command::new(cargo);
    // A cdylib for this build alone: ferry-logic is a plain library everywhere else.
    cmd.args([
        "rustc",
        "-p",
        "ferry-logic",
        "--lib",
        "--features",
        "web",
        "--crate-type",
        "cdylib",
        "--profile",
        "web",
        "--target",
        target,
    ])
    .current_dir(&root)
    .env("CARGO_TARGET_DIR", &dir);
    // What this build was given is for fsd, not the module.
    for v in [
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "CARGO_MAKEFLAGS",
    ] {
        cmd.env_remove(v);
    }
    let ok = cmd.status().map_err(|e| e.to_string())?.success();
    if !ok {
        return Err("building ferry-logic's web module failed".into());
    }
    let built = dir.join(target).join("web").join("ferry_logic.wasm");
    std::fs::copy(&built, file).map_err(|e| e.to_string())?;
    Ok(())
}

include!("../../build/version.rs");
