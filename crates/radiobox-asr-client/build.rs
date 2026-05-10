// Single source of truth for the wire contract lives in the server crate.
// We compile the same .proto here so the client doesn't pull whisper-rs (the
// server crate's heavy dep) into the orchestrator.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto = "../radiobox-asr-server/proto/asr.proto";
    let include = "../radiobox-asr-server/proto";
    tonic_build::configure()
        .build_server(false)
        .compile(&[proto], &[include])?;
    println!("cargo:rerun-if-changed={proto}");
    Ok(())
}
