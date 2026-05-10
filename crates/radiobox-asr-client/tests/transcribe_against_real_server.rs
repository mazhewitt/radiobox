//! Integration test exercising the client against a real running ASR server.
//!
//! Skipped unless `RADIOBOX_ASR_URL` is set. Start a server with `make asr-server-dev`
//! and then run:
//!
//! ```bash
//! RADIOBOX_ASR_URL=http://127.0.0.1:8645 cargo test -p radiobox-asr-client \
//!     --test transcribe_against_real_server -- --nocapture
//! ```

use radiobox_asr_client::transcribe;

#[tokio::test]
async fn transcribes_play_radio_1_when_server_available() {
    let url = match std::env::var("RADIOBOX_ASR_URL") {
        Ok(u) => u,
        Err(_) => {
            eprintln!("skipping: set RADIOBOX_ASR_URL to a running radiobox-asr-server to run");
            return;
        }
    };
    let wav = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../sounds/play-radio-1.wav"
    ))
    .expect("read play-radio-1.wav");

    let resp = transcribe(&url, &wav, "test-turn", 5_000)
        .await
        .expect("transcribe");
    eprintln!(
        "transcript={:?} dur_ms={} model_id={}",
        resp.transcript, resp.dur_ms, resp.model_id
    );
    assert!(
        resp.transcript.contains("radio") && resp.transcript.contains("1"),
        "transcript should mention radio 1: {:?}",
        resp.transcript
    );
    assert!(resp.dur_ms > 0);
    assert!(!resp.model_id.is_empty());
}
