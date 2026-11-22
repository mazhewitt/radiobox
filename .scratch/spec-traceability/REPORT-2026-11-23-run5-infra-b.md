# Spec-trace run 5 report: the last 13 infrastructure capabilities (200 scenarios)

Date: 2026-11-23 (workflow run 2026-11-22)
Run files: `.scratch/spec-traceability/runs/run5-infra-b/`
Plan: `02-workflow-plan.md`. Rules for verdicts: `01-out-trade-adjudication.md`.
Summary of the whole pass: `SUMMARY.md`.

## Result

| Capability | Scenarios | Verified | Test gap | Out-trade | Cannot check |
|---|---|---|---|---|---|
| log-aggregation | 33 | 4 | 27 | 0 | 2 |
| turn-audit | 29 | 15 | 12 | 1 | 1 |
| mcp-tool-surface | 26 | 7 | 8 | 11 | 0 |
| activations-buffer | 20 | 2 | 13 | 4 | 1 |
| content-aware-eq | 19 | 10 | 9 | 0 | 0 |
| orchestrator-packaging | 18 | 0 | 6 | 5 | 7 |
| test-harness | 16 | 0 | 11 | 5 | 0 |
| tts-packaging | 12 | 0 | 6 | 3 | 3 |
| asr-server | 9 | 0 | 2 | 3 | 4 |
| spotify-dev-mock | 8 | 4 | 3 | 0 | 1 |
| wakeword-packaging | 6 | 0 | 2 | 4 | 0 |
| xvf-audio-profile | 3 | 0 | 3 | 0 | 0 |
| vm-service-packaging | 1 | 0 | 1 | 0 | 0 |
| **Total** | **200** | **42** | **103** | **36** | **19** |

"Verified" is linked to a test and confirmed by the audit. No scenario was
covered by an open change.

What happened to the 36 out-trades:

| Outcome | Count |
|---|---|
| Spec was wrong; corrected (commit `aec89df7`) | 21 |
| Minor defect, ticketed | 10 |
| Minor, could not decide; parked | 5 |

## 1. Major defects

None.

## 2. Questions for Maz

None. No out-trade in this run was graded major.

## 3. Test gaps

103, in `TEST-GAPS.md`. Work order:
`.scratch/spec-trace-followups/23-run5-capabilities-test-gaps.md`,
`ready-for-agent`.

One is major: `content-aware-eq/https-is-preferred-with-http-fallback`. No
test covers the HTTPS-first path with a self-signed certificate, and that is
the only path the production amplifier serves.

`log-aggregation` has 27 gaps and 4 verified scenarios: the alert rules and
queries are shipped as YAML that nothing parses in a test.

## 4. Counts and where the detail is

- **21 spec corrections**, commit `aec89df7`; the message lists them. The
  causes are the ones run 4 found: UTM named where the dev VM is Fusion
  (`test-harness`), date-based image tags (`orchestrator-packaging`), a
  pre-capture earcon that no longer exists (`wakeword-packaging`), PipeWire
  missing as an audio output (`tts-packaging`). `mcp-tool-surface` had five:
  the play tools forward names to the resolver, and `play_spotify` requires
  only `heard_text`.
- **10 minor defects**, one ticket of seven units:
  `.scratch/spec-trace-followups/22-run5-minor-defects-mcp-activations-verifier.md`.
  Five are on the MCP endpoint: every Spotify failure comes back as HTTP 500
  `internal`, so a client cannot tell a Spotify outage from an orchestrator
  bug, and `now_playing` ignores Spotify and keeps a stale title. Two are in
  the activations buffer; the more useful is that re-ask captures are saved
  without their audio, and those are the turns replay most wants.
- **5 parked**, `PARKED.md`, "Run 5".
- **19 cannot be checked from the repo**, one major: that Piper plays cleanly
  through the USB output device, which needs a listener.

## Left for a later pass

From the prose-alignment agent, outside what it was allowed to touch:

- `test-harness` is now mixed. Its corrected scenarios say Fusion; its
  Purpose, two requirements ("UTM target has a first-class inventory entry",
  "Podcast fixture e2e runs in UTM stage") and several uncorrected scenarios
  still say UTM or Lima. Those scenarios were classed as test gaps, not
  out-trades, so they were not adjudicated.
- `activations-buffer`, schema prose: still describes a fallback from ASR to
  audio-to-Gemma, which the orchestrator now refuses.
- `wakeword-packaging`: describes the boop as 16 kHz and about 250 ms; the
  asset is 22.05 kHz and about 0.4 s.

## Method notes

- The audit rejected 4 of 46 links.
- The prose-alignment agent reported no corrected scenario that failed against
  the code. Its prose edits were read after the commit (the usage limit
  interrupted the run), and nothing needed changing.
- No agent failed. 66 agents, about 7 minutes, 4.7M tokens.
