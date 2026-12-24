fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");

    let builder = tonic_prost_build::configure().build_client(false);

    // Compiled separately: all the calls of go-plugin are implemented,
    // so a missing one must be a compilation error
    builder
        .clone()
        .compile_fds(protox::compile(["plugin.proto"], ["proto"])?)?;
    builder
        // The calls that are not supported are answered with "unimplemented"
        .generate_default_stubs(true)
        .compile_fds(protox::compile(["tfplugin6.11.proto"], ["proto"])?)?;
    Ok(())
}
