fn main() {
    // `--version` names the commit built: the crates this program is built from.
    build_version(&[".", "../../fs-common", "../../../Cargo.lock"]);
}

include!("../../../build/version.rs");
