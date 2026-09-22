## Why

An off-menu request after a confident wake ("hey jarvis, order a pizza") lands
in the `/listen` no-route path and hears **"Sorry, I didn't get that."**
(`crates/radiobox-orchestrator/src/http/listen/mod.rs`). That sounds like a
mishearing, so the user repeats themselves louder — the box can't do the thing,
and nothing in the response says so.

With the voice-help surface shipped (`2026-07-27-voice-help`), a confident-wake
no-route is a teaching moment instead: name what the box CAN do and invite the
capability question. The aggregator prompt deliberately dropped prose refusals
(`skill_prompts.rs`), so the **handler**, not the LLM, is the right place for
capability-aware refusal wording.

Filed as `.scratch/voice-help/04-no-route-teaching-backstop.md`; decided
2026-09-21 (Maz): **go** — wording derived from the authored help overview, one
source of truth; the wake-confidence gating stays byte-identical.

## What Changes

- **Add** `radiobox_common::help_topics::CATEGORIES` (the capability categories
  the authored `OVERVIEW` names) and `no_route_teaching()`, a ≤ 30-word line
  composed from them: "I can't do that. I can do radio and podcasts, music,
  timers, weather, shopping list, maths and lights. Ask me what I can do."
  A doc-shape test asserts every category it names also appears verbatim in
  `OVERVIEW`, so the two spoken surfaces cannot drift.
- **Change** the confident-wake no-route branch to speak
  `no_route_teaching()` instead of "Sorry, I didn't get that.", through the
  same `speak_error()` Piper path (no new canned asset).
- **Add** one `orch.recv` span attribute, `no_route_response`
  (`"teaching"` when spoken, `"silent"` when suppressed), so the
  wake-confidence / false-wake analytics can still separate the two no-route
  outcomes now that the spoken phrase has changed.
- **Unchanged**: `suppress_wakeword_no_toolcall_error` and
  `no_route_wake_confidence` gating (a low-confidence wake stays silent — no
  capabilities pitch to an empty room), the `no_speech` result shape, the
  `existing_error_tts` path (a lower layer already voiced something), the
  `stripped_empty` wake-only short-circuit (ASR heard nothing beyond the wake
  phrase → late-boop, never reaches this branch), and the ASR-unreachable
  error TTS.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speech-understanding`: the no-route spoken phrase becomes the
  capability-teaching backstop; the gating requirement is otherwise unchanged.
- `voice-help`: the authored help content is now also the source of the
  no-route backstop wording (an added scenario under "Help content lives
  beside the capability it describes").

## Impact

- **Code**: `crates/radiobox-common/src/help_topics.rs`,
  `crates/radiobox-orchestrator/src/http/listen/mod.rs`,
  `crates/radiobox-orchestrator/src/config.rs` (doc comment),
  `crates/radiobox-orchestrator/tests/http_listen.rs`,
  `crates/radiobox-orchestrator/tests/mcp_contract_say.rs`.
- **Runtime**: one spoken line changes length (4 → 24 words) on a low-frequency
  path; Piper timeout is 30 s in prod (`group_vars/pi.yml: tts_timeout_secs`)
  and the ~60-word help overview already speaks on the same path, so there is
  no new length risk.
- **Deploy**: none (no new env vars, no new assets).
- **Out of scope**: `.scratch/voice-help/03` (grounded compose fallback, parked
  no-go), and any change to wake-confidence thresholds.
- `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2` — comment only.

