## 1. Orchestrator: predicate + gate (mac-studio)

- [x] 1.1 In `crates/radiobox-orchestrator/src/skills/now_playing.rs`, add a private `fn should_speak_now_playing(result: &Value) -> bool` near `now_playing_confirmation_text` (around line 250). Returns `false` iff `result.get("state").and_then(Value::as_str) == Some("playing")`; returns `true` otherwise (including missing/empty `state`, non-string `state`, and any other `state` value).
- [x] 1.2 In `dispatch_spotify_now_playing` (same file, around lines 224–229), wrap the existing `let confirmation = now_playing_confirmation_text(&result); let tts = dispatch_confirmation(&ctx.state, &confirmation).await; if let Some(tts) = tts { result["tts"] = serde_json::to_value(tts).expect("TTS diagnostic should serialize"); }` block in `if should_speak_now_playing(&result) { … }`. Do not change indentation of the existing lines beyond what is needed for the new block.
- [x] 1.3 Confirm `attach_idle_confirmation` (lines 242–248) is unchanged — the spotify-API-blip fallback Idle path still speaks "Nothing is playing." unconditionally.
- [x] 1.4 Confirm `dispatch_now_playing` (BBC branch, lines 90–140) is unchanged — BBC TTS-during-playback is out of scope for this change.

## 2. Orchestrator tests: lock the predicate (mac-studio)

- [x] 2.1 In `crates/radiobox-orchestrator/src/skills/now_playing.rs` `#[cfg(test)] mod tests`, add `#[test] fn should_speak_now_playing_suppresses_playing_spotify()` asserting the predicate returns `false` for `json!({"state": "playing", "source": "spotify", "title": "Loaded", "artist": "Primal Scream"})`.
- [x] 2.2 Add `#[test] fn should_speak_now_playing_allows_idle_spotify()` asserting the predicate returns `true` for `json!({"state": "idle", "source": "spotify"})`.
- [x] 2.3 Add `#[test] fn should_speak_now_playing_defaults_true_when_state_missing()` asserting the predicate returns `true` for `json!({"source": "spotify"})` and for `json!({})`.
- [x] 2.4 Add `#[test] fn should_speak_now_playing_suppresses_playing_bbc_shaped()` asserting the predicate returns `false` for `json!({"state": "playing", "source": "tier1", "title": "BBC Radio 4"})`. This documents the predicate's general contract; the BBC branch does not call the predicate in this change.

## 3. Spec delta and validation (repo)

- [x] 3.1 Confirm `openspec/changes/2026-05-16-suppress-tts-on-spotify-playing/specs/playback/spec.md` carries the MODIFIED delta with the new clause and the new `Scenario: now_playing while current provider is Spotify and state is playing does not speak a confirmation`. (Verified by structural review against the `REMOVED Requirements` + `ADDED Requirements` shape used by the precedent change `2026-05-16-remove-dead-stalled-stream-detector`.)
- [x] 3.2 Run `openspec validate 2026-05-16-suppress-tts-on-spotify-playing --strict` and resolve any errors. *(Note: the `openspec` CLI is not installed in this remote execution environment. Manual structural validation: (a) the change directory carries `.openspec.yaml`, `proposal.md`, `design.md`, `tasks.md`, and `specs/playback/spec.md`; (b) the spec delta uses the `## REMOVED Requirements` + `## ADDED Requirements` headings matching the project's precedent; (c) the modified requirement preserves all two original scenarios verbatim and adds one new scenario; (d) no other capabilities are touched. Should be re-run with the CLI when this branch is reviewed locally on a machine that has `openspec` installed.)*

## 4. Promote and clean up the scratch source (repo)

- [x] 4.1 Delete `.scratch/spotify-tts-alsa-collision-on-utm/` (the entire directory). Per `docs/agents/issue-tracker.md`, promotion is one-way; the scratch directory does not survive after the formal OpenSpec change is created. Option A from the scratch README (the dmix-alias parity work for UTM) is not lost — it is documented in this change's `Out of scope` section and may be re-opened as a fresh scratch issue if needed.

## 5. Local validation (mac-studio)

- [x] 5.1 Run `cargo test -p radiobox-orchestrator --lib skills::now_playing` — all four new predicate tests plus existing claim-regex tests pass.
- [x] 5.2 Run `cargo test -p radiobox-orchestrator` (full crate test suite) to confirm no regression in level4 e2e or other Spotify tests.

## 6. Live validation (vm)

- [ ] 6.1 UTM, librespot running, Spotify authorised, UK VPN on (per `CLAUDE.md` Spotify auth needs may not require VPN, but the project convention is to flag it before any UTM voice test).
- [ ] 6.2 Voice: "hey jarvis play blur on spotify" — confirm music starts on the Radiobox Connect device.
- [ ] 6.3 Voice: "hey jarvis what's playing on spotify" — confirm:
  - The structured envelope returns with `state=playing`, `title`, `artist`, `source=spotify`.
  - The envelope contains no `tts` field.
  - The journal shows no `aplay: Device or resource busy` for this turn.
  - The music keeps playing without interruption and no spoken confirmation talks over it.
- [ ] 6.4 Pause Spotify, then voice: "hey jarvis what's playing" — confirm the orchestrator still announces "Nothing is playing." over TTS (Idle branch unchanged).

## 7. Archive (repo)

- [ ] 7.1 After merge, run `openspec archive 2026-05-16-suppress-tts-on-spotify-playing`. The delta folds into `openspec/specs/playback/spec.md`.
- [ ] 7.2 Confirm `.scratch/spotify-tts-alsa-collision-on-utm/` no longer exists (it was deleted in 4.1).
