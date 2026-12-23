fn main() {
    // fsd's gRPC client, from the proto fsd is built from; protoc comes bundled, so none is needed
    // on the PATH.
    #[cfg(feature = "grpc")]
    {
        let protoc = protoc_bin_vendored::protoc_bin_path()
            .unwrap_or_else(|e| panic!("protoc-bin-vendored has no protoc for this computer: {e}"));
        // SAFETY: a build script runs on one thread.
        unsafe { std::env::set_var("PROTOC", protoc) };
        tonic_prost_build::configure()
            .build_server(false)
            .build_client(true)
            .build_transport(false)
            .compile_protos(
                &["../fs-protocol/proto/fs.proto"],
                &["../fs-protocol/proto"],
            )
            .unwrap_or_else(|e| panic!("fs.proto didn't compile: {e}"));
    }
}
