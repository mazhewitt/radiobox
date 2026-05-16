## D1. Why a pure predicate instead of inlining the `state == "playing"` check

The change is one branch and could be inlined as `if result.get("state").and_then(Value::as_str) != Some("playing") { … }`. Extracting `should_speak_now_playing(result: &Value) -> bool` instead pays off three ways:

1. **Testability without an `OrchestratorContext`.** `dispatch_spotify_now_playing` takes `&OrchestratorContext`, which carries a real `SpotifyClient`, `AppState`, satellite client, etc. Standing up a fake for one unit test is wasteful. A pure predicate on `&Value` is testable in a `#[test]` with two lines of JSON.

2. **Documents the rule.** The predicate's name and signature say "decide whether to speak for *any* now-playing envelope" — a more honest expression of intent than a `!=` on a stringy field buried in a 90-line function. Future callers (BBC branch, possibly) can adopt the same predicate if/when policy aligns; until then it stays Spotify-only.

3. **Locks the contract in a place a critic can review.** The predicate is in the same file as `dispatch_spotify_now_playing` and adjacent to `now_playing_confirmation_text`. A reviewer who asks "what if the LLM returns a result without `state`?" sees the answer in the unit tests.

## D2. Why the predicate defaults to "speak" when `state` is missing

`should_speak_now_playing` returns `true` for inputs without a `state` key, with `state` set to something other than `"playing"`, or with `state` set to a non-string. The risk model:

- **False positive (speak when we shouldn't):** the user hears a spurious "Now playing &lt;title&gt;" during Spotify playback. Annoying.
- **False negative (don't speak when we should):** the user gets silence on an idle envelope or an unknown-state envelope. Functionally broken — the household no longer knows whether the assistant heard them.

The current code path emits `state` on every Spotify branch (`Playing`, `Idle`, and the spotify-API-blip Idle fallback that goes through `attach_idle_confirmation`). The BBC branch likewise emits `state`. So a missing `state` would represent a future regression in some other producer, and defaulting to "speak" preserves user feedback during that hypothetical regression rather than going silent. False-negative is worse here; "speak by default" is the right side to err on.

## D3. Why not also gate the BBC branch in this change

The BBC branch in `dispatch_now_playing` (lines 90–140) speaks a TTS confirmation while a BBC stream may be actively playing — symmetric to the Spotify case. On Pi the audio mixes cleanly (dmix), so this is purely a UX question: should "what's playing on BBC Radio 4" speak "Now playing BBC Radio 4" over the live stream?

Three reasons to defer:

1. **Different sink, different evidence.** The reported failure mode is the UTM ALSA collision on Spotify. No equivalent reproducer exists for BBC; ALSA collisions don't happen because the BBC playback path runs through the resolver, not through a same-process librespot.

2. **Different "answer" shape.** For a song on Spotify, the audio is the answer. For a live BBC station, the audio is the station's continuous programming; the user's question is which *station* — answered by the spoken "Radio 4." The spoken confirmation arguably carries more information than the stream alone.

3. **Scope discipline.** This is a one-line product-correct fix for one observed UX/ALSA failure. Bundling a BBC behaviour change inflates the blast radius and invites a different conversation about whether to suppress all post-action TTS during any playback (the `playback_control` confirmations, the chime, etc.). Hand to `critic` after merge and let that conversation happen on its own slot.

## D4. Why no integration test for `dispatch_spotify_now_playing`

The Spotify `dispatch_spotify_now_playing` path is not covered by an integration test today (only `claim_regex_matches` is unit-tested in `now_playing.rs`; level4 e2e tests touch `ResolvedPlayable::NowPlaying` but not the provider branch). Adding one would require:

- A fake `SpotifyClient` returning `SpotifyNowPlaying::Playing { … }`,
- A fake `OrchestratorContext` with the `current_provider` pre-set to `Spotify`,
- A fake satellite client to capture (or refuse) the `dispatch_confirmation` POST.

That is multiple fixtures' worth of effort for a single one-line gate whose behavioural contract is fully captured by the predicate. The four predicate unit tests are the regression coverage. If a future change adds a fake-context test harness for this path (e.g. for `spotify-in-aggregator-tool-union`), that is the right moment to add the integration case.

## D5. Why no change to `dispatch_confirmation` or `tts.rs`

`dispatch_confirmation` already returns `Option<_>` — it's a no-op when TTS is disabled or the satellite is unreachable. The current envelope already omits `tts` when `dispatch_confirmation` returns `None`. So the change is fully expressible at the call site: don't make the call. Pushing the decision into `dispatch_confirmation` would require it to know about `now_playing`, `state` strings, and provider context — a leak. The call-site gate keeps the abstractions intact.

## D6. Why no `spoken-response` capability delta

`openspec/specs/spoken-response/spec.md:75` already states: "A failed TTS attempt SHALL NOT turn a successful playback, pause, stop, search, or **now-playing** command into a failed command response, and it SHALL NOT replace the primary typed error for a failed command. The response envelope SHALL include TTS diagnostics whenever TTS was attempted." The new behaviour is "no TTS attempted on Playing-spotify" — which the spec already permits (TTS is best-effort and may not be attempted at all). No clause in `spoken-response` is contradicted; the requirement to modify is the provider-aware now-playing requirement in `playback`, which is where the Spotify-Playing branch is specified in the first place.
