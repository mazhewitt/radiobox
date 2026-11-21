# Parked: minor out-trades Claude could not decide

Minor spec-vs-code differences where neither side could be shown to be the
intended one. Per Maz (2026-11-22) these are parked: nothing changes and Maz is
not asked. Each stays unlinked in the ledger, so it shows up again if someone
later writes a test for it or edits the scenario.

Anything here can be settled in one line by whoever knows the intent. Rules for
what counts as minor and as unsure: `01-out-trade-adjudication.md`.

## live-radio

- `live-radio/restart-the-programme-after-recent-tune-in-succeeds` (pilot,
  2026-11-22). The spec says the restart confirmation is spoken in parallel
  with the stream restart, with no perceptible gap. The code speaks it after
  the restart completes (`crates/radiobox-orchestrator/src/skills/playback_control/restart.rs:60`);
  only "back to live" and relative seeks use `tokio::join!` to speak in
  parallel. The rewind-shim design
  (`openspec/changes/archive/2026-05-20-live-radio-rewind-via-manifest-shim/design.md:157`)
  wanted parallel speech for restart too; no decision drops it. Lean: accept
  the code, since the phrase needs the programme title from the schedule
  lookup first. The wording clause of the same scenario was corrected
  (commit `46402ad4`).
