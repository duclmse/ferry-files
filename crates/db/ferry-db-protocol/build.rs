fn main() {
    // The protocol's messages, from proto/driver.proto. protoc comes bundled, so a driver builds
    // without one on the PATH.
    let protoc = protoc_bin_vendored::protoc_bin_path()
        .unwrap_or_else(|e| panic!("protoc-bin-vendored has no protoc for this computer: {e}"));
    // SAFETY: a build script runs on one thread.
    unsafe { std::env::set_var("PROTOC", protoc) };
    println!("cargo:rerun-if-changed=proto/driver.proto");
    prost_build::compile_protos(&["proto/driver.proto"], &["proto"])
        .unwrap_or_else(|e| panic!("driver.proto didn't compile: {e}"));
}
