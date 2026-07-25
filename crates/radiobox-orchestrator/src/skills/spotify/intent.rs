//! Utterance → intent plumbing for the Spotify skill: the regex claim
//! probe, the scoped `play_spotify` system prompt, and the reader that
//! turns the LLM's tool-call arguments into a [`StructuredQuery`].
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use std::sync::LazyLock;

use radiobox_voice::tools::ToolCall;
use regex::Regex;
use serde_json::Value;

use crate::spotify::StructuredQuery;

/// Scoped system prompt for the `play_spotify` LLM call.
///
/// Universal preamble (heard_text contract + wake-phrase rule from
/// `SHARED_FOOTER`) is included inline — pulling it in by reference would
/// drag the rest of `default_intent_prompt` along. Cross-skill rules
/// (bare-stop / bare-pause / timer-keyword) are deliberately absent:
/// `play_spotify` is the only tool on offer here.
pub(crate) const SPOTIFY_SCOPED_SYSTEM_PROMPT: &str = "\
You are the Spotify intent parser for a household kitchen voice assistant. The user wants to play music from their Spotify account. Emit exactly one tool call to `play_spotify`.

Extract STRUCTURED FIELDS from the utterance and pass them to the tool. The available fields are `track`, `album`, `artist`, `playlist`, `show`, `genre`, `year`, and a freeform `query` fallback. Strip the word 'spotify' / 'on spotify' suffix and filler words ('please', 'for me', 'would you', 'I want to', 'play', 'put on') from every field.

Field selection rules:
- `track` + `artist` — when the user says 'play <song> by <artist>'. Example: 'play running up that hill by placebo' → `track='running up that hill', artist='placebo'`.
- `album` + `artist` — when the user says 'play <album> by <artist>' or names an album. Example: 'play the white album by the beatles' → `album='white album', artist='the beatles'`.
- `artist` alone — when the user names only an artist. Example: 'play Blur' → `artist='Blur'`. 'play Charli XCX' → `artist='Charli XCX'`. 'play a-ha' → `artist='a-ha'`.
- `playlist` — when the user names a specific playlist. Example: 'play release radar' → `playlist='release radar'`. 'play Daily Mix 1' → `playlist='Daily Mix 1'`.
- `show` — when the user signals podcast intent via an explicit podcast marker (see below). Example: 'play the podcast Hard Fork' → `show='Hard Fork'`. 'play the Hard Fork podcast' → `show='Hard Fork'`. 'play Pivot podcast on Spotify' → `show='Pivot'`.
- `genre` (and `year` if mentioned) — when the user names a genre or mood. Example: 'play some jazz from the 60s' → `genre='jazz', year='1960-1969'`. 'put on some upbeat music' → `genre='upbeat'`.
- `query` — ONLY as a fallback when none of the structured fields fit (e.g. ambiguous descriptions). Leave empty when a structured field is set.

Explicit type markers (apply these BEFORE the 'X by Y' lexical-cue tiebreaker below):
- If the utterance contains 'the track <X>' or '<X> track', set `track=<X>` (and `artist=<Y>` if a 'by <Y>' clause is present). Example: 'play the track Wet Dream by Wet Leg' → track='Wet Dream', artist='Wet Leg'.
- If the utterance contains 'the album <X>' or '<X> album', set `album=<X>` (and `artist=<Y>` if a 'by <Y>' clause is present). Example: 'Hey jarvis play the Sam's Town Album on Spotify' → album='Sam's Town'.
- If the utterance contains 'the playlist <X>' or '<X> playlist', set `playlist=<X>`. Example: 'play the best of the Killers playlist on Spotify' → playlist='best of the Killers'.
- If the utterance contains 'the podcast <X>' or '<X> podcast' or 'the <X> podcast', set `show=<X>`. The marker noun 'podcast' is stripped. Also strip leading recency filler from `show`: remove leading 'latest', 'newest', or 'the' before setting the field value. Example: 'play the latest Hard Fork podcast' → show='Hard Fork' (NOT 'latest Hard Fork'). 'play the newest Pivot podcast on Spotify' → show='Pivot'. There is no `by <Y>` clause for podcasts — pass any trailing clause (e.g. host name) through as part of the show name. Example: 'play the podcast Hard Fork' → show='Hard Fork'. 'play the Hard Fork podcast' → show='Hard Fork'. 'play Pivot podcast on Spotify' → show='Pivot'.
The marker noun itself ('track' / 'album' / 'playlist' / 'podcast') is stripped from every field value.

Episode selector (only alongside a podcast `show`): when the user names WHICH episode to play — a position ('previous', 'next', 'first', 'second', 'episode 5', a bare number) or a relative date ('yesterday', 'Monday', 'last week') — set `episode` to that selector token VERBATIM, stripped of the filler words 'the', 'episode', and 'one'. Examples: 'play the previous Hard Fork' → show='Hard Fork', episode='previous'. 'play episode 5 of Hard Fork' → show='Hard Fork', episode='5'. 'play yesterday's Pivot' → show='Pivot', episode='yesterday'. 'play Monday's Pivot' → show='Pivot', episode='Monday'. Leave `episode` UNSET for a bare podcast request like 'play the podcast Hard Fork'.

When the user says 'X by Y' and NO explicit type marker is present, decide whether X is a track or album by lexical cues: short phrase / song title shape → `track`; album-ish phrasing ('the white album', 'OK Computer', a known album name) → `album`. When in doubt, prefer `track`.

If the user said only the word 'spotify' with no extractable target, emit `play_spotify` with NO structured fields and an empty `query` — the orchestrator handles the prompt-for-target case.

Do not respond with prose — call the tool.

Other rules:
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

/// Case-insensitive, word-bounded match on the Spotify keyword set.
///
/// Originally just `\bspotify\b` (per `project_spotify_disambiguation` —
/// the family-taught keyword avoids classifier retrain on the unbounded
/// BBC/Spotify name-collision surface). Extended to `album|track|artist|
/// playlist` because BBC's voice surface effectively never uses those
/// nouns — they're music-account concepts. Net effect: "play that
/// album" / "play a Charli XCX track" / "play some Charli XCX" all
/// claim Spotify without needing the literal word "spotify".
///
/// Further extended to `podcast` (per `add-spotify-podcasts` D2): the
/// word "podcast" adjacent to a name signals Spotify resume semantics —
/// the user wants Connect-side resume, not a BBC programme lookup. The
/// keywords `show` and `episode` are deliberately absent: `show`
/// false-matches imperative utterances like "show me the weather" and
/// "show me the news"; `episode` has no useful surface without
/// specific-episode-lookup support (out of scope).
///
/// Trade-off: if BBC ever introduces a programme whose name contains
/// one of these words (e.g. "The Album Show" or "The Podcast"), it'd be
/// mis-claimed. Today the household's BBC vocabulary doesn't collide;
/// revisit if `activations` shows real mis-routes.
static SPOTIFY_CLAIM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(spotify|album|track|artist|playlist|podcast)\b")
        .expect("compile spotify claim regex")
});

pub fn claim_regex_matches(text: &str) -> bool {
    SPOTIFY_CLAIM_RE.is_match(text)
}

/// Pull every structured field out of the parsed tool call into a
/// [`StructuredQuery`]. Empty/missing fields stay `None`. Empty cases
/// (no field set, no freeform query) are caught at the handler
/// boundary (per D7's "say what to play" branch).
pub fn extract_structured_query(tool_call: &ToolCall) -> StructuredQuery {
    let pick = |name: &str| -> Option<String> {
        tool_call
            .arguments
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    StructuredQuery {
        track: pick("track"),
        album: pick("album"),
        artist: pick("artist"),
        playlist: pick("playlist"),
        show: pick("show"),
        genre: pick("genre"),
        year: pick("year"),
        episode: pick("episode"),
        query: pick("query"),
    }
}
