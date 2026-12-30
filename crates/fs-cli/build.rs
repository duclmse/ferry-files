fn main() {
    // `--version` names the commit built: the crates this program is built from.
    build_version(&[".", "../fs-protocol", "../ferry-text", "../../Cargo.lock"]);
}

include!("../../build/version.rs");
