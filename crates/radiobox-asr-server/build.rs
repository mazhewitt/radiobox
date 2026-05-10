fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_build::compile_protos("proto/asr.proto")?;
    println!("cargo:rerun-if-changed=proto/asr.proto");
    Ok(())
}
