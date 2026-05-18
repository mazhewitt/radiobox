// Single source of truth for the wire contract lives in the server crate.
// We compile the same .proto here so the client doesn't pull whisper-rs (the
// server crate's heavy dep) into the orchestrator.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto = "../radiobox-asr-server/proto/asr.proto";
    let include = "../radiobox-asr-server/proto";
    // Server-side stubs are emitted so the integration test in
    // `tests/channel_reuse.rs` can spin up an in-process counting Asr
    // server to verify the persistent `Client` channel is reused
    // across RPCs. Production code does not use the server stubs.
    tonic_build::configure()
        .build_server(true)
        .compile(&[proto], &[include])?;
    println!("cargo:rerun-if-changed={proto}");
    Ok(())
}
