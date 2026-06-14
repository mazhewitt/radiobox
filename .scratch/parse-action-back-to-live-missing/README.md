# `parse_action` decoder is missing the `back_to_live` arm

Status: resolved (2026-06-14) — `back_to_live` arm added to `parse_action` (aliases back_to_live/go_live/catch_up/return_to_live) + `playback_control_back_to_live_parses` decoder test; `cargo test -p radiobox-voice` green (74 passed)

## Symptom

`PlaybackAction::BackToLive` exists in [crates/radiobox-voice/src/types.rs:62](../../crates/radiobox-voice/src/types.rs#L62) and is listed in the `playback_control` schema's `enum` array in [crates/radiobox-common/src/skill_prompts.rs:174](../../crates/radiobox-common/src/skill_prompts.rs#L174). But the decoder's `parse_action` helper in [crates/radiobox-voice/src/tools.rs:172-183](../../crates/radiobox-voice/src/tools.rs#L172-L183) has no arm for `"back_to_live"`.

Result: if Gemma emits `playback_control(action="back_to_live")`, `parse_action` returns `None` and `tool_call_to_command` rejects the call with `BadArgument`. The runtime enum value can never be reached via the tool-call path.

Found during critic review of `add-maths-and-conversions-skill` group 1, 2026-05-21. Pre-existing — not introduced by that change.

## Fix sketch (TDD per CLAUDE.md)

1. Add a failing decoder test: `playback_control_back_to_live_parses` — `{"action": "back_to_live", "heard_text": "back to live"}` → `Command::PlaybackControl { action: BackToLive, .. }`.
2. Add the matching arm to `parse_action`:
   ```rust
   "back_to_live" | "go_live" | "catch_up" | "return_to_live" => Some(PlaybackAction::BackToLive),
   ```
   (The aliases mirror the trigger phrases enumerated in `PLAYBACK_CONTROL_PROMPT_FRAGMENT`.)
3. Verify test passes.

## Sizing

~5 lines of code, ~10 lines of test. ~5 minutes.

## Related

- The live-radio rewind feature ([commit 6414137](https://example)) introduced `BackToLive` and wired it into the prompt + schema, but the decoder arm was missed.
