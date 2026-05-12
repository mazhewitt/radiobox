//! Live Ollama round-trip tests.
//!
//! Marked `#[ignore]` so they don't run in CI. Run manually with:
//!   cargo test -p radiobox-voice -- --ignored --nocapture

use radiobox_voice::{intent, Input, ResolvedPlayable, VoiceConfig};

#[tokio::test]
#[ignore = "requires Ollama daemon with gemma4:e4b pulled"]
async fn text_play_radio_4_round_trip() {
    let cfg = VoiceConfig::default();
    let r = intent(Input::text("play Radio 4".into()), &cfg)
        .await
        .unwrap();
    println!("heard: {}\nplayable: {:?}", r.heard_text, r.playable);
    assert!(matches!(
        r.playable,
        ResolvedPlayable::LiveStation(ref id) if id == "bbc_radio_fourfm"
    ));
}

#[tokio::test]
#[ignore = "requires Ollama daemon with gemma4:e4b pulled"]
async fn text_playback_control_pause() {
    let cfg = VoiceConfig::default();
    let r = intent(Input::text("pause".into()), &cfg).await.unwrap();
    println!("heard: {}\nplayable: {:?}", r.heard_text, r.playable);
    assert!(matches!(
        r.playable,
        ResolvedPlayable::Playback(radiobox_voice::PlaybackAction::Pause)
    ));
}

#[tokio::test]
#[ignore = "requires Ollama daemon with gemma4:e4b pulled"]
async fn text_playback_control_stop() {
    let cfg = VoiceConfig::default();
    let r = intent(Input::text("stop".into()), &cfg).await.unwrap();
    println!("heard: {}\nplayable: {:?}", r.heard_text, r.playable);
    assert!(matches!(
        r.playable,
        ResolvedPlayable::Playback(radiobox_voice::PlaybackAction::Stop)
    ));
}
