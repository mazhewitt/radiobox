# Skill ownership confirmation (task 3)

Verified 2026-05-13 against the pre-S2.5 baseline at `crates/radiobox-orchestrator/src/skills/snapshots/tool_definitions_pre_s25.json`.

Each of the three "dual-mode" skills (regex claim first, LLM tool as fallback) has a tool schema in `tool_definitions()`:

- `now_playing.rs` → claims via `NOW_PLAYING_RE`; also exposes the `now_playing` tool for open-vocab LLM dispatch. **Owns `now_playing` schema + prompt fragment.**
- `playback_control.rs` → claims via regex table over `pause/stop/resume/etc.`; also exposes the `playback_control` tool for open-vocab LLM dispatch. **Owns `playback_control` schema + prompt fragment.**
- `stop_everything.rs` → claims via `^stop everything$`; also exposes the `stop_everything` tool for open-vocab LLM dispatch. **Owns `stop_everything` schema + prompt fragment.**

The design.md "Decisions → Which skills get fragments" mapping table is **confirmed** with no corrections needed.
