# Spec-trace run 3 report: the 16 remaining user-facing capabilities (365 scenarios)

Date: 2026-11-22
Run files: `.scratch/spec-traceability/runs/run3-remaining-user-facing/`
Plan: `02-workflow-plan.md`. Rules for verdicts: `01-out-trade-adjudication.md`.

## Result

| Capability | Scenarios | Verified | Test gap | Out-trade | Cannot check | Open change |
|---|---|---|---|---|---|---|
| waste-collection-schedule | 37 | 18 | 19 | 0 | 0 | 0 |
| audio-duck-on-wake | 36 | 4 | 29 | 2 | 1 | 0 |
| maths-and-conversions | 36 | 6 | 21 | 6 | 3 | 0 |
| speaker-zones | 34 | 18 | 11 | 0 | 5 | 0 |
| spoken-response | 31 | 9 | 16 | 6 | 0 | 0 |
| voice-timers | 29 | 4 | 10 | 13 | 2 | 0 |
| podcasts | 27 | 10 | 13 | 2 | 2 | 0 |
| spotify-connect-drift-recovery | 27 | 18 | 9 | 0 | 0 | 0 |
| whatsapp-control | 22 | 0 | 18 | 3 | 1 | 0 |
| continued-conversation | 19 | 5 | 14 | 0 | 0 | 0 |
| provider-named-resume | 18 | 13 | 3 | 1 | 0 | 1 |
| shopping-list-write | 12 | 1 | 8 | 2 | 0 | 1 |
| spotify-speaker-reclaim | 12 | 3 | 8 | 0 | 1 | 0 |
| speaker-warmup | 9 | 1 | 3 | 2 | 3 | 0 |
| voice-help | 9 | 6 | 1 | 2 | 0 | 0 |
| spotify-degraded-stop | 7 | 1 | 5 | 1 | 0 | 0 |
| **Total** | **365** | **117** | **188** | **40** | **18** | **2** |

"Verified" is linked to a test and confirmed by the audit.

What happened to the 40 out-trades:

| Outcome | Count |
|---|---|
| Spec was wrong; corrected (commit `afd5d9c7`) | 33 |
| Major defect, ticketed | 1 |
| Minor defect, ticketed | 1 |
| Minor, could not decide; parked | 5 |

## 1. Major defects

**"What's playing?" from WhatsApp gets no text reply.**
Scenario `whatsapp-control/now-playing-replies-with-the-spoken-text-in-whatsapp`.

- **The spec says:** the kitchen speaks the answer, the same text is sent back
  to the WhatsApp chat, and the message gets a ▶️ reaction.
- **The code does:** speaks and reacts, but sends no text. The now-playing
  skill speaks for itself and returns no confirmation
  (`crates/radiobox-orchestrator/src/skills/now_playing.rs`), and the WhatsApp
  reply is only sent when the outcome has one
  (`crates/radiobox-orchestrator/src/whatsapp_inbound.rs:279`).
- **Why it is a defect:** the original design names `now_playing` as the tool
  this reply exists for. Commit `26d2b446` (2026-07-08) introduced the
  "skills that speak themselves stay silent here" rule to stop double speech,
  and the text reply went with it; nothing records that as intended. The main
  session read both code paths.
- **Fix:** `.scratch/spec-trace-followups/17-whatsapp-whats-playing-gets-no-text-reply.md`,
  `ready-for-agent`. Weather questions from WhatsApp probably have the same
  gap; the ticket says to check.

## 2. Questions for Maz

None.

## 3. Test gaps

188, in `TEST-GAPS.md`. One work order for all 16 capabilities, because most
have only a few gaps: `.scratch/spec-trace-followups/19-run3-capabilities-test-gaps.md`,
`ready-for-agent`.

18 are graded major. The 14 major scenarios with no test at all:

| Scenario | What is unproven |
|---|---|
| `spoken-response/success-template-synthesised-live` | The exact phrase sent to Piper after a successful zone command |
| `spoken-response/failure-template-synthesised-live` | The failure phrase when every relay in a zone fails |
| `spoken-response/piper-is-cold-but-the-lights-still-flip-on-time` | A slow Piper does not delay the lights |
| `audio-duck-on-wake/wake-detection-during-a-firing-chime-ducks-the-chime-sounddevice-backend` | A wake during a chime attenuates the chime |
| `audio-duck-on-wake/pause-preserves-podcast-playback-position` | Pause and unpause keep the podcast position |
| `audio-duck-on-wake/duck-is-restored-once-when-the-follow-up-closes` | Playback comes back to level exactly once after a follow-up |
| `voice-timers/variant-phrasings-are-accepted` | Three phrasings of "ten-minute timer" all set 600 s |
| `voice-timers/a-salvaged-non-arming-timer-command-is-unaffected` | A salvaged "cancel timer" still cancels |
| `spotify-speaker-reclaim/bare-restart-alone-does-not-reclaim-after-a-takeover` | The credentials are restored before librespot restarts |
| `spotify-connect-drift-recovery/cooldown-bounds-restart-frequency` | A second detection inside the cooldown does not restart again |
| `spotify-degraded-stop/background-ducking-pause-does-not-force-stop` | A ducking pause does not restart librespot on every wake |
| `provider-named-resume/cold-spotify-session-replays-context-and-seeks` | A cold Spotify resume replays the stored context at its position |
| `speaker-zones/a-voice-zone-switch-resumes-after-the-reply` | Content resumes on the new zone after a spoken zone switch |
| `waste-collection-schedule/mr-green-request-body-is-hardcoded` | The exact request sent to the collection service |

`whatsapp-control` has no linked test for any of its 22 scenarios. Its gaps
are graded minor because each piece is tested at a lower level, but nothing
proves a scenario end to end.

## 4. Counts and where the detail is

- **33 spec corrections**, commit `afd5d9c7`, all minor; the message lists
  each with its evidence. Eighteen are in `voice-timers` and
  `spoken-response`, mostly one cause: the specs still described `canned_ack`
  and `tts_fallback_phrase` fields in the response envelope. Commit `26d2b446`
  removed them in July and moved acknowledgements to a direct play call to the
  satellite. Six are spoken-template wording in `maths-and-conversions`.
- **1 minor defect**: the podcast catalog loader warns twice where the spec
  says once (`.scratch/spec-trace-followups/18`).
- **5 parked**, `PARKED.md`, "Run 3". One of them, the speaker warm-up skip
  window, was first corrected and then put back: the prose pass could not find
  the window in the code, so the proposed scenario text was not safe to keep.
  The spec describes an idle-time window that does not exist; what shipped
  skips on the amplifier's reported state.
- **18 cannot be checked from the repo**, 4 major: which skill the model picks
  for a maths question (2), that bare "pause" goes to the radio and not the
  timer (model behaviour), and that a speaker reclaim really re-binds the
  device at Spotify.
- **2 covered by open changes**: `live-resume-where-paused` and
  `whatsapp-client-outdated-honest-error`.

## Left for a later pass

From the prose-alignment agent, outside what it was allowed to touch:

- `spoken-response`, scenario "Successful canned short-circuit does NOT issue
  cancel-ack" still uses the string "Playing Radio 4."; the confirmation is
  "Playing BBC Radio 4".
- `spoken-response`, "Canned-WAV short-circuit": says `tts.speak` recognises
  the canned set; the lookup is in `dispatch_confirmation`.
- `maths-and-conversions`, the two gas-mark scenarios: their spoken responses
  were not checked against the template code.
- `voice-help`, "Taught phrasings must parse": says "enforced by an automated
  test"; the live closed-loop check is opt-in.
- `spoken-response`, "Timer acknowledgements use canned WAVs": the claim that
  the satellite picks a random WAV from a manifest was not verified.

## Method notes

- The audit rejected 14 of 131 links (11%).
- The prose-alignment pass caught a correction that did not hold (the warm-up
  window). It checks each new statement against the code, which the
  adjudicator's proposed text had not been.
- No agent failed. 99 agents, about 7 minutes, 7.3M tokens: about 20,100
  tokens per scenario.

## State

| | Scenarios |
|---|---|
| Done (pilot, runs 1 to 3) | 1,139 of 1,671 |
| Verified links in the ledger | 353 |
| Claimed links (pilot, unaudited) | 12 |
| Test gaps listed | 610 |

Every user-facing capability is done. Next: keep-alive and infrastructure
capabilities (532 scenarios, two runs), expected to be almost all minor.
