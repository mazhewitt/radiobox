# The ASR is forced to English, so the family can't ask questions in German

Status: needs-triage
Reported: 2026-11-11
Reporter: Claude (found while refining `gemini-web-query-skill`, Maz agreed to file it)

## What

`crates/radiobox-asr-server/src/lib.rs:116` sets `params.set_language(Some("en"))`. Prod runs
whisper large-v3 with an English example-command prompt (since 2026-11-01). A question asked
in German ("Wann schliesst die Migros heute?") is therefore transcribed as English text,
either translated or garbled, before any skill sees it.

This matters for `gemini-web-query-skill`. Its use cases come from a Swiss-German household
(Gemeinde opening times, Migros, trains), but its MVP was scoped to English questions because
of this.

## Questions for triage

- Language auto-detect, or a per-turn choice between en and de? Auto-detect on short commands
  is known to be unreliable, and "hey jarvis" plus a short English command may get detected as
  something else.
- Does auto-detect, or a non-English setting, regress the English command corpus? Measure it with
  `radiobox-asr-eval` (human-gold eval in `tools/turn_audit`) before changing anything. The
  2026-11-01 eval showed the prompt shape is the big lever, so a German example prompt would
  also need evaluating.
- Only `web_query` would want German. Every other skill's extraction and regex pre-claims
  assume English, so a German transcript must not reach them.
- Would the reply be in German too (Piper voice)?

## Not started

Nothing measured yet.
