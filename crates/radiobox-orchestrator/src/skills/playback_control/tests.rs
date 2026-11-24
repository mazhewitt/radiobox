//! Regex-claim tests for the playback-control skill: which utterances the
//! closed vocabulary claims, as which action, and which it leaves for the
//! LLM. Moved out of `mod.rs` on 2026-11-24 to bring that file under the
//! source-size bound; the module path (`playback_control::tests`) is
//! unchanged.

use super::*;

fn match_action(text: &str) -> PlaybackAction {
    let resolved = PlaybackControlSkill::match_regex(&Utterance::text(text)).expect("match");
    match resolved.playable {
        ResolvedPlayable::Playback(a) => a,
        other => panic!("expected Playback, got {:?}", other),
    }
}

#[test]
fn pause_resume_stop() {
    assert_eq!(match_action("pause"), PlaybackAction::Pause);
    assert_eq!(match_action("resume"), PlaybackAction::Resume);
    assert_eq!(match_action("stop"), PlaybackAction::Stop);
    // `bye` is a common ASR mishearing of "stop" after the wake
    // phrase strips. Punctuation is stripped by normalise_utterance.
    assert_eq!(match_action("bye"), PlaybackAction::Stop);
    assert_eq!(match_action("bye!"), PlaybackAction::Stop);
}

// ── provider-named-resume: §3.3 recognition ────────────────────────

// spec: provider-named-resume/bbc-resume-phrasings-claim
#[test]
fn resume_provider_bbc_phrasings() {
    for p in [
        "resume the bbc",
        "resume bbc",
        "resume the radio",
        "resume radio",
    ] {
        assert_eq!(
            match_action(p),
            PlaybackAction::ResumeProvider(ResumeTarget::Bbc),
            "{p:?} should resume BBC"
        );
    }
}

// spec: provider-named-resume/resume-spotify-is-claimed-by-playback-control-not-spotifyskill
#[test]
fn resume_provider_spotify_claims_here_not_play_spotify() {
    // Claimed by playback-control's regex → never falls through to
    // SpotifySkill's `\bspotify\b` → play_spotify.
    assert_eq!(
        match_action("resume spotify"),
        PlaybackAction::ResumeProvider(ResumeTarget::Spotify)
    );
    assert!(
        PlaybackControlSkill::match_regex(&Utterance::text("resume spotify")).is_some(),
        "playback-control must claim 'resume spotify'"
    );
}

// spec: provider-named-resume/bare-resume-is-not-a-provider-named-resume
#[test]
fn bare_resume_is_not_provider_named() {
    assert_eq!(match_action("resume"), PlaybackAction::Resume);
}

// spec: provider-named-resume/jarvis-prefixed-provider-resume-claims
#[test]
fn jarvis_prefixed_provider_resume() {
    assert_eq!(
        match_action("jarvis resume the bbc"),
        PlaybackAction::ResumeProvider(ResumeTarget::Bbc)
    );
    assert_eq!(
        match_action("Jarvis, resume spotify."),
        PlaybackAction::ResumeProvider(ResumeTarget::Spotify)
    );
}

/// Anchoring guard: provider-named resume must not steal "play …" or
/// trailing-content utterances.
#[test]
fn resume_provider_rejects_overreach() {
    assert!(
        PlaybackControlSkill::match_regex(&Utterance::text("resume the bbc news")).is_none()
    );
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("play spotify")).is_none());
    assert!(
        PlaybackControlSkill::match_regex(&Utterance::text("resume spotify playlist"))
            .is_none()
    );
}

// .scratch/bbc-resume-after-pause/05: misheard short "resume" sightings.
#[test]
fn short_resume_sightings_claim_bare_resume() {
    assert_eq!(match_action("the job is resumed."), PlaybackAction::Resume);
    assert_eq!(match_action("HR was resumed."), PlaybackAction::Resume);
    assert_eq!(match_action("resuming"), PlaybackAction::Resume);
}

#[test]
fn short_resume_shortcut_fences() {
    let none = |t: &str| PlaybackControlSkill::match_regex(&Utterance::text(t)).is_none();
    assert!(none("it was you."));
    assert!(none("talks resumed today in geneva after the break"));
    assert!(none("don't resume"));
    assert!(none("do not resume"));
    assert!(none("play resume radio"));
    assert!(none("play the resume podcast"));
    assert!(none("resume the bbc news"));
    assert!(none("resumes"));
    // "resume the timer" belongs to TimerSkill (dispatched after us).
    assert!(none("resume the timer"));
    assert!(none("resume timer"));
    assert_eq!(
        match_action("resume spotify"),
        PlaybackAction::ResumeProvider(ResumeTarget::Spotify)
    );
    assert_eq!(
        match_action("resume the bbc"),
        PlaybackAction::ResumeProvider(ResumeTarget::Bbc)
    );
}

#[test]
fn next_louder_quieter() {
    assert_eq!(match_action("next"), PlaybackAction::Next);
    assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
    assert_eq!(match_action("quieter"), PlaybackAction::VolumeDown);
}

// ── voice-reliability-cold-start §3: natural-language volume forms ──

// spec: skill-routing/a-bit-louder-claims-volumeup
#[test]
fn extended_volume_up_phrasings_claim() {
    for p in [
        "louder",
        "turn it up",
        "turn that up",
        "turn up",
        "volume up",
        "turn it up a bit",
        "turn up a little",
        "up a bit",
        "up a little",
        "a bit louder",
        "a little louder",
        "turn up the volume",
        "raise",
        "raise the volume",
    ] {
        assert_eq!(
            match_action(p),
            PlaybackAction::VolumeUp,
            "{p:?} should claim VolumeUp"
        );
    }
}

// spec: skill-routing/turn-it-down-a-bit-claims-volumedown
// spec: skill-routing/quieten-claims-volumedown
#[test]
fn extended_volume_down_phrasings_claim() {
    for p in [
        "quieter",
        "quiet",
        "quieten",
        "turn it down",
        "turn that down",
        "turn down",
        "volume down",
        "turn it down a bit",
        "turn down a little",
        "down a bit",
        "down a little",
        "a bit quieter",
        "a little quieter",
        "turn down the volume",
        "lower",
        "lower the volume",
    ] {
        assert_eq!(
            match_action(p),
            PlaybackAction::VolumeDown,
            "{p:?} should claim VolumeDown"
        );
    }
}

/// Anchoring guard: the widened volume patterns must not steal
/// content/timer/stop utterances from other skills.
// spec: skill-routing/extended-volume-patterns-do-not-steal-non-volume-utterances
#[test]
fn extended_volume_patterns_do_not_steal_non_volume() {
    for p in [
        "play radio 4",
        "set a five minute timer",
        "stop everything",
        "turn up the radio", // content verb, not a volume command
        "lower the lights",  // belongs to control-lights
        "raise the alarm",   // not a volume command
        "play something quieter",
    ] {
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text(p)).is_none(),
            "{p:?} must NOT claim under the volume patterns"
        );
    }
}

/// §3.4 fall-through: an unrecoverable ASR mis-transcription
/// ("quieter" → "quanta") is edit-distance ~4–5 from any volume verb
/// and is not snapped by any heuristic — it falls through cleanly to
/// the aggregator (no claim, no error in the claim path).
// spec: skill-routing/unrecoverable-token-falls-through-cleanly
#[test]
fn unrecoverable_token_falls_through() {
    assert!(
        PlaybackControlSkill::match_regex(&Utterance::text("quanta")).is_none(),
        "'quanta' must not claim as a volume command — it falls through to the aggregator"
    );
}

#[test]
fn rejects_non_playback() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("play radio 4")).is_none());
    assert!(
        PlaybackControlSkill::match_regex(&Utterance::text("set a five minute timer"))
            .is_none()
    );
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("stop everything")).is_none());
}

#[test]
fn skill_id_is_kebab_case() {
    assert_eq!(PlaybackControlSkill::new().id(), "playback-control");
}

// spec: skill-routing/previous-claims-to-playbackcontrolskill-with-playbackaction-previous
#[test]
fn previous_variants() {
    assert_eq!(match_action("previous"), PlaybackAction::Previous);
    assert_eq!(match_action("previous track"), PlaybackAction::Previous);
    assert_eq!(match_action("go back"), PlaybackAction::Previous);
}

// spec: skill-routing/back-to-live-claims-to-playbackcontrolskill-with-playbackaction-backtolive
#[test]
fn back_to_live_variants() {
    assert_eq!(match_action("back to live"), PlaybackAction::BackToLive);
    assert_eq!(match_action("go live"), PlaybackAction::BackToLive);
    assert_eq!(match_action("return to live"), PlaybackAction::BackToLive);
    assert_eq!(match_action("catch up"), PlaybackAction::BackToLive);
    assert_eq!(match_action("catch up to live"), PlaybackAction::BackToLive);
}

/// Bare "live" must NOT claim — collides with "play live <station>" and
/// conversational uses. The regex requires at least two words.
// spec: skill-routing/bare-live-does-not-claim-to-playbackcontrolskill
#[test]
fn back_to_live_rejects_bare_live() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("live")).is_none());
    // "play live radio four" isn't a single-word match anyway; this just
    // confirms back_to_live doesn't claim it.
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("live radio four")).is_none());
}

// spec: skill-routing/restart-the-track-claims-to-playbackcontrolskill-with-playbackaction-restart
// spec: skill-routing/play-again-routes-to-restart-not-to-a-content-provider-replay
// spec: skill-routing/play-it-again-does-not-trigger-a-new-spotify-search
#[test]
fn restart_variants() {
    assert_eq!(match_action("restart"), PlaybackAction::Restart);
    assert_eq!(match_action("restart the track"), PlaybackAction::Restart);
    assert_eq!(match_action("restart the episode"), PlaybackAction::Restart);
    assert_eq!(
        match_action("restart the programme"),
        PlaybackAction::Restart
    );
    assert_eq!(match_action("restart track"), PlaybackAction::Restart);
    assert_eq!(
        match_action("rewind to the beginning"),
        PlaybackAction::Restart
    );
    assert_eq!(match_action("rewind to the start"), PlaybackAction::Restart);
    assert_eq!(match_action("start over"), PlaybackAction::Restart);
    assert_eq!(match_action("play again"), PlaybackAction::Restart);
    assert_eq!(match_action("play it again"), PlaybackAction::Restart);
}

#[test]
fn rejects_non_playback_anchors() {
    // Anchored regexes must not fire on partial-word utterances.
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("next radio show")).is_none());
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("play radio 4")).is_none());
    // `^play (?:it )?again$` must reject trailing content.
    assert!(
        PlaybackControlSkill::match_regex(&Utterance::text("play again Radio 4")).is_none()
    );
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("play it again Sam")).is_none());
}

// §3.1 — jarvis-prefixed verbs must regex-claim regardless of whether the
// wake-phrase strip ran upstream. These inputs arrive via /say and corpus
// replay without the wakeword pipeline, so FILLER_LEAD_RE must handle them.
#[test]
fn jarvis_prefixed_stop_variants() {
    assert_eq!(match_action("Jarvis, stop."), PlaybackAction::Stop);
    assert_eq!(match_action("Jarvis stop"), PlaybackAction::Stop);
}

#[test]
fn jarvis_prefixed_pause() {
    assert_eq!(match_action("jarvis pause"), PlaybackAction::Pause);
}

#[test]
fn jarvis_prefixed_volume_and_next() {
    assert_eq!(match_action("jarvis louder"), PlaybackAction::VolumeUp);
    assert_eq!(match_action("jarvis next"), PlaybackAction::Next);
}

// §3.2 — mid-utterance j-word must NOT match. The regex is anchored (^),
// but this test guards against over-reach: "play java tutorial" starts
// with "play", not a j-word, so it should still be rejected.
#[test]
fn jword_mid_utterance_does_not_match() {
    assert!(
        PlaybackControlSkill::match_regex(&Utterance::text("play java tutorial")).is_none(),
        "j-word in mid-utterance must not claim as playback-control"
    );
}

// §3.4 — covers specs/skill-routing/spec.md scenario "Whisper j-word
// mishearing also strips". The wake-phrase strip's fallback branch
// matches `j\w+`; the FILLER_LEAD_RE alternation enumerates the family
// members so /say and corpus-replay paths produce the same normalised
// utterance whether Whisper transcribed "jarvis" or one of its
// routine mishearings.
#[test]
fn jword_whisper_mishearings() {
    assert_eq!(match_action("java pause"), PlaybackAction::Pause);
    assert_eq!(match_action("jevis louder"), PlaybackAction::VolumeUp);
    assert_eq!(match_action("jericho next"), PlaybackAction::Next);
}

// §3.5 — covers specs/skill-routing/spec.md scenario "Wakeword path is
// unchanged by this normalisation". On the production wakeword path
// `wake_phrase::strip` has already removed the wake-word upstream, so
// the per-skill normaliser sees the bare verb. The new j-word branch
// in FILLER_LEAD_RE must be a no-op for those inputs.
#[test]
fn jword_strip_is_noop_when_already_stripped() {
    assert_eq!(match_action("stop"), PlaybackAction::Stop);
    assert_eq!(match_action("pause"), PlaybackAction::Pause);
    assert_eq!(match_action("louder"), PlaybackAction::VolumeUp);
}

// ── add-time-based-seek: regex coverage for SeekRelative ────────────

// spec: skill-routing/rewind-5-minutes-claims-to-playbackcontrolskill-with-seekrelative-300
#[test]
fn seek_relative_rewind_minutes() {
    assert_eq!(
        match_action("rewind 5 minutes"),
        PlaybackAction::SeekRelative { delta_s: -300 }
    );
}

#[test]
fn seek_relative_skip_forward_seconds() {
    assert_eq!(
        match_action("skip forward 30 seconds"),
        PlaybackAction::SeekRelative { delta_s: 30 }
    );
}

// spec: skill-routing/rewind-an-hour-claims-with-the-shared-parse-duration
#[test]
fn seek_relative_rewind_an_hour() {
    assert_eq!(
        match_action("rewind an hour"),
        PlaybackAction::SeekRelative { delta_s: -3600 }
    );
}

// spec: skill-routing/fast-forward-twenty-five-minutes-claims-with-a-number-word
#[test]
fn seek_relative_fast_forward_compound_word() {
    assert_eq!(
        match_action("fast forward twenty-five minutes"),
        PlaybackAction::SeekRelative { delta_s: 1500 }
    );
}

#[test]
fn seek_relative_forward_alias() {
    assert_eq!(
        match_action("forward 1 minute"),
        PlaybackAction::SeekRelative { delta_s: 60 }
    );
    assert_eq!(
        match_action("skip ahead 10 seconds"),
        PlaybackAction::SeekRelative { delta_s: 10 }
    );
}

// spec: skill-routing/go-back-30-seconds-claims-to-playbackcontrolskill-with-seekrelative-30
#[test]
fn seek_relative_go_back_with_duration_routes_to_seek_not_previous() {
    assert_eq!(
        match_action("go back 30 seconds"),
        PlaybackAction::SeekRelative { delta_s: -30 }
    );
}

/// Bare "rewind" alone — must NOT claim. There's no canonical default
/// (15s? 30s?), so we fall through to the aggregator.
// spec: skill-routing/bare-rewind-does-not-claim-falls-through-to-aggregator
#[test]
fn seek_relative_bare_rewind_does_not_claim() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("rewind")).is_none());
}

/// Bare "forward" alone — must NOT claim.
#[test]
fn seek_relative_bare_forward_does_not_claim() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("forward")).is_none());
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("fast forward")).is_none());
}

/// Bare "go back" — claims as `Previous`, not seek (Previous pattern
/// is registered first; this guards the precedence invariant).
#[test]
fn seek_relative_bare_go_back_claims_as_previous() {
    assert_eq!(match_action("go back"), PlaybackAction::Previous);
}

/// Unparseable duration — regex captures but parse_duration returns
/// None, so the entry's handler returns None and we fall through.
// spec: skill-routing/rewind-a-bit-does-not-claim-unparseable-duration
#[test]
fn seek_relative_rewind_a_bit_does_not_claim() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("rewind a bit")).is_none());
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("forward some")).is_none());
}

/// Jarvis-prefixed seek must claim — the wake-phrase strip lives in
/// `normalise_utterance` and is shared with the other playback verbs.
#[test]
fn seek_relative_jarvis_prefixed_variants() {
    assert_eq!(
        match_action("jarvis rewind 5 minutes"),
        PlaybackAction::SeekRelative { delta_s: -300 }
    );
    assert_eq!(
        match_action("Jarvis, fast forward 30 seconds"),
        PlaybackAction::SeekRelative { delta_s: 30 }
    );
}

// ── add-absolute-volume-set: regex coverage for VolumeSet ────────────

#[test]
fn volume_set_digit_form() {
    assert_eq!(match_action("volume 7"), PlaybackAction::VolumeSet(7));
}

#[test]
fn volume_set_word_form() {
    assert_eq!(match_action("volume seven"), PlaybackAction::VolumeSet(7));
}

#[test]
fn volume_set_edge_zero() {
    assert_eq!(match_action("set volume 0"), PlaybackAction::VolumeSet(0));
}

#[test]
fn volume_set_edge_ten() {
    assert_eq!(match_action("set volume 10"), PlaybackAction::VolumeSet(10));
}

// spec: playback/voice-utterance-set-the-volume-to-3-parses-to-level-3
#[test]
fn volume_set_set_the_volume_to_digit() {
    assert_eq!(
        match_action("set the volume to 3"),
        PlaybackAction::VolumeSet(3)
    );
}

#[test]
fn volume_set_set_the_volume_to_word() {
    assert_eq!(
        match_action("set the volume to nine"),
        PlaybackAction::VolumeSet(9)
    );
}

#[test]
fn volume_set_volume_to_digit() {
    assert_eq!(match_action("volume to 5"), PlaybackAction::VolumeSet(5));
}

#[test]
fn volume_set_jarvis_prefixed() {
    assert_eq!(
        match_action("jarvis set volume 4"),
        PlaybackAction::VolumeSet(4)
    );
}

#[test]
fn volume_set_rejects_bare_volume() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("volume")).is_none());
}

#[test]
fn volume_set_rejects_volume_eleven_word() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("volume eleven")).is_none());
}

#[test]
fn volume_set_rejects_volume_11_digit() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("volume 11")).is_none());
}

#[test]
fn volume_set_rejects_set_volume_no_level() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("set volume")).is_none());
}

#[test]
fn volume_set_rejects_set_the_volume_no_level() {
    assert!(PlaybackControlSkill::match_regex(&Utterance::text("set the volume")).is_none());
}
