fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");

    let descriptors = protox::compile(["plugin.proto", "tfplugin6.5.proto"], ["proto"])?;

    tonic_prost_build::configure()
        .message_attribute(".", "#[allow(dead_code)]")
        .build_client(false)
        .compile_fds(descriptors)?;
    Ok(())
}
