//! Claim-regex smoke checks for the Spotify skill: which utterances the
//! `\b(spotify|album|track|artist|playlist|podcast)\b` probe claims, which
//! it must not, and the documented known collision. Moved verbatim from the
//! single-file skill's `mod tests`.

use super::intent::claim_regex_matches;

#[test]
fn claim_matches_representative_utterances() {
    let yes = [
        // Original `spotify` keyword.
        "play Charli XCX on Spotify",
        "Hey Jarvis play Charli XCX on Spotify",
        "play a-ha on Spotify",
        "play The Weeknd on Spotify",
        "play Daily Mix 1 on Spotify",
        "play the playlist called Daily Mix 2 on Spotify",
        "Hey Jarvis, play Spotify",
        "SPOTIFY",
        "spotify some jazz please",
        // Extended music-account keywords: BBC voice surface
        // effectively never uses these nouns, so claiming Spotify
        // when the user says "album / track / artist / playlist"
        // gives Spotify routing without the literal `spotify` word.
        "play that album",
        "play the new Charli XCX album",
        "play a Charli XCX track",
        "play that track from earlier",
        "play me some Charli XCX as an artist",
        "play my Daily Mix 1 playlist",
        "ALBUM",
        "PLAYLIST",
        // The four family phrasings (per
        // `spotify-explicit-type-markers`). The fourth omits the
        // word 'spotify' entirely — it claims on the `track` keyword.
        "Hey jarvis play the Sam's Town Album on Spotify",
        "play Mr Brightside by the Killers on Spotify",
        "play the 'best of the Killers' playlist on Spotify",
        "play the track Wet Dream by Wet Leg",
        // Podcast keyword (task 3.1). `\bpodcast\b` claims Spotify
        // so utterances like "play the podcast Hard Fork" don't need
        // the literal word "spotify".
        "play the podcast Hard Fork",
        "play the Hard Fork podcast",
        "play Pivot podcast on Spotify",
    ];
    for u in yes {
        assert!(claim_regex_matches(u), "should claim: {u}");
    }
}

#[test]
fn claim_does_not_match_non_spotify_utterances() {
    let no = [
        "play Radio 4",
        "play some music",
        "pause",
        "what's playing",
        "play The Archers",
        // Substrings within other words must not trigger
        // (`\b` is word-bounded).
        "spotifying", // not a real word, but proves \b semantics
        "play spotifyx",
        // Extended-keyword negatives: \b prevents substring matches.
        "tracking down",  // "track" inside "tracking" — no \b break
        "soundtrack",     // "track" inside "soundtrack" — no \b break
        "artistic",       // "artist" inside "artistic" — no \b break
        "albumin levels", // "album" inside "albumin" — no \b break
        // `show` and `episode` are intentionally absent from the
        // claim regex (D2: `show` false-matches imperatives;
        // `episode` has no useful surface yet).
        "show me the weather",
        "show me the news",
        "a new episode aired",
        // `\b` only fires between a word char and a non-word char;
        // in "podcaster" both `t` and `e` are word chars, so
        // `\bpodcast\b` doesn't match. Substring guard for the new
        // keyword.
        "podcaster",
    ];
    for u in no {
        assert!(!claim_regex_matches(u), "should NOT claim: {u}");
    }
}

#[test]
fn claim_known_collision_play_the_track() {
    // Documented known-collision: an utterance like "play The Track"
    // (e.g. a hypothetical BBC programme named "The Track") WILL be
    // mis-claimed by Spotify today because the regex matches `\btrack\b`
    // anywhere. This is the deliberate trade-off recorded in
    // `project_spotify_disambiguation` and the design.md for
    // `spotify-explicit-type-markers` — the family's BBC vocabulary
    // doesn't collide today, so we accept the mis-claim risk in
    // exchange for not requiring "spotify" in every utterance.
    // When `activations` shows real mis-routes, revisit the regex.
    assert!(
        claim_regex_matches("play The Track"),
        "regression: regex no longer mis-claims 'play The Track' — revisit \
         the explicit-marker trade-off (see project_spotify_disambiguation)"
    );
}
