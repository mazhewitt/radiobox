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

Two reasons to defer (and one tempting argument that doesn't actually hold up):

1. **Different "answer" shape.** For a song on Spotify, the audio is the answer. For a live BBC station, the audio is the station's continuous programming; the user's question is which *station* — answered by the spoken "Radio 4." The spoken confirmation arguably carries more information than the stream alone. This is the load-bearing argument for deferral.

2. **Scope discipline.** This is a one-line product-correct fix for one observed UX/ALSA failure. Bundling a BBC behaviour change inflates the blast radius and invites a different conversation about whether to suppress all post-action TTS during any playback (the `playback_control` confirmations, the chime, etc.). Hand to `critic` after merge and let that conversation happen on its own slot.

It would be tempting to also argue "BBC doesn't have the ALSA collision because it runs through the resolver, not through a same-process librespot." That argument is **wrong** on UTM: BBC audio plays via `mpv` (spawned by the resolver), and `mpv` also opens an ALSA device. If a user says "what's playing on BBC" while BBC is playing on UTM, `piper` would still contend with `mpv` for the `default` sink. The ALSA argument is therefore symmetric between BBC and Spotify on UTM (and absent on Pi for both, thanks to dmix). The deferral stands on the UX-asymmetry argument alone.

## D4. Why no integration test for `dispatch_spotify_now_playing`

The Spotify `dispatch_spotify_now_playing` path is not covered by an integration test today (only `claim_regex_matches` is unit-tested in `now_playing.rs`; level4 e2e tests touch `ResolvedPlayable::NowPlaying` but not the provider branch). Adding one would require:

- A fake `SpotifyClient` returning `SpotifyNowPlaying::Playing { … }`,
- A fake `OrchestratorContext` with the `current_provider` pre-set to `Spotify`,
- A fake satellite client to capture (or refuse) the `dispatch_confirmation` POST.

That is multiple fixtures' worth of effort for a single one-line gate whose behavioural contract is fully captured by the predicate. The four predicate unit tests are the regression coverage. If a future change adds a fake-context test harness for this path (e.g. for `spotify-in-aggregator-tool-union`), that is the right moment to add the integration case.

## D5. Why no change to `dispatch_confirmation` or `tts.rs`

`dispatch_confirmation` already returns `Option<_>` — it's a no-op when TTS is disabled or the satellite is unreachable. The current envelope already omits `tts` when `dispatch_confirmation` returns `None`. So the change is fully expressible at the call site: don't make the call. Pushing the decision into `dispatch_confirmation` would require it to know about `now_playing`, `state` strings, and provider context — a leak. The call-site gate keeps the abstractions intact.

## D6. Why the spec scenario carries two THEN clauses (and only one is mechanically verifiable)

The new scenario in the `playback` delta has two distinct THEN clauses:

- "no TTS confirmation is dispatched for this turn" — an **internal-behaviour** assertion about the orchestrator's call graph; verifiable only with a TTS spy or trace assertion.
- "the envelope contains no `tts` diagnostic field" — an **envelope-observable** assertion that any black-box MCP-level test can check.

The two are not equivalent. The `tts` field is also absent on Spotify-Playing in pathological setups today: with `RADIOBOX_TTS_ENABLED=false`, with the satellite unreachable, or with piper returning an error. So envelope-absence of `tts` is a *necessary* condition for the new policy but not a *sufficient* one — a future contributor could revert the gate, run tests with TTS disabled, and see the envelope-level assertion still pass.

Both clauses are kept because they answer different questions: the internal one fixes the contract (no dispatch attempt), the envelope one gives black-box tests a hook. A live-validation step (`tasks.md` 6.3, verifies no `aplay: Device or resource busy` in the journal and no audible spoken confirmation) carries the internal-clause assurance in lieu of a TTS-spy integration test. That's an acceptable trade for a one-line gate; adding a TTS-spy harness solely for this regression would be over-investment.

## D7. Why this change doesn't address `speak_error` paths in `dispatch_spotify_playback`

`crates/radiobox-orchestrator/src/skills/playback_control.rs` calls `speak_error` (not `dispatch_confirmation`) in the error path of `dispatch_spotify_playback` (around lines 237 and 325 at the time of writing) — for example, when a Spotify pause/resume/stop fails with a `Device or resource busy` 404 or a Spotify-degraded response. That call also dispatches TTS while Spotify *may* still be holding the ALSA `default` device exclusively, so in principle it shares the same UTM-collision exposure as the original `dispatch_spotify_now_playing` symptom.

This change deliberately does **not** gate `speak_error`:

- The failure mode here is by-construction rare: it requires a Spotify Web API error *during* active playback, which the family doesn't hit in normal kitchen use.
- The product argument is different: an error-path `speak_error` is the *only* signal the user gets that the command failed. Suppressing it would silence the failure entirely. That trade is worse than risking the rare ALSA collision.
- A general fix (option A — UTM dmix alias) covers this path along with every other; option B as shipped here is targeted at the `now_playing` flow where the audio itself is the user-perceptible answer. The `playback_control` error path does not have that property.

The residual is acknowledged: if `speak_error` on a Spotify error in active playback collides with librespot's ALSA hold and the user hears no spoken error, the user will see no audible feedback — and the structured envelope still carries the typed error for any MCP client. This is treated as known-and-acceptable, with option A available as a future fix if the residual becomes user-visible.

## D8. Why no `spoken-response` capability delta

`openspec/specs/spoken-response/spec.md:75` already states: "A failed TTS attempt SHALL NOT turn a successful playback, pause, stop, search, or **now-playing** command into a failed command response, and it SHALL NOT replace the primary typed error for a failed command. The response envelope SHALL include TTS diagnostics whenever TTS was attempted." The new behaviour is "no TTS attempted on Playing-spotify" — which the spec already permits (TTS is best-effort and may not be attempted at all). No clause in `spoken-response` is contradicted; the requirement to modify is the provider-aware now-playing requirement in `playback`, which is where the Spotify-Playing branch is specified in the first place.
