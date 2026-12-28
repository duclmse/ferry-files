//! On Windows the exe carries the app's icon as icon resource 1, the one GPUI gives its
//! windows (`src/app_icon.rs`), and the name Windows shows for it (in Task Manager, say), which
//! would be the package's otherwise.
fn main() {
    // CUDA's runtime (cudart_static, in candle-kernels) was built for the static C runtime and asks
    // for libcmt, where Rust links the DLL one: leave libcmt out, or MSVC's linker warns (LNK4098).
    // Only a program's own build script can say so: a dependency's link-arg isn't passed on.
    if std::env::var_os("CARGO_FEATURE_CUDA").is_some()
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg=/NODEFAULTLIB:libcmt.lib");
    }
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/icon.ico", "1");
        res.set("FileDescription", "Ferry");
        res.set("ProductName", "Ferry");
        if let Err(e) = res.compile() {
            panic!("Can't build the icon into the exe: {e}");
        }
    }
}
