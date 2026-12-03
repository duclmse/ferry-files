//! On Windows the exe carries the app's icon as icon resource 1, the one GPUI gives its
//! windows (`src/app_icon.rs`).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/icon.ico", "1");
        if let Err(e) = res.compile() {
            panic!("Can't build the icon into the exe: {e}");
        }
    }
}
