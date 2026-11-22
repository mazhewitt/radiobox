# Spec-trace run 4 report: keep-alive and infrastructure, part A (332 scenarios)

Date: 2026-11-22
Run files: `.scratch/spec-traceability/runs/run4-keepalive-and-infra-a/`
Plan: `02-workflow-plan.md`. Rules for verdicts: `01-out-trade-adjudication.md`.

## Result

| Capability | Scenarios | Verified | Test gap | Out-trade | Cannot check | Open change |
|---|---|---|---|---|---|---|
| browser-control | 71 | 0 | 35 | 25 | 11 | 0 |
| pi-deployment | 60 | 1 | 30 | 10 | 18 | 1 |
| content-resolution-service | 46 | 17 | 22 | 7 | 0 | 0 |
| latency-observability | 42 | 6 | 28 | 8 | 0 | 0 |
| resolver-packaging | 39 | 2 | 8 | 9 | 20 | 0 |
| network-isolation | 32 | 0 | 11 | 6 | 15 | 0 |
| container-self-healing | 16 | 1 | 8 | 1 | 6 | 0 |
| device-health | 12 | 0 | 10 | 2 | 0 | 0 |
| vm-service-health | 9 | 1 | 4 | 4 | 0 | 0 |
| inference-warmth | 5 | 0 | 4 | 0 | 1 | 0 |
| **Total** | **332** | **28** | **160** | **72** | **71** | **1** |

"Verified" is linked to a test and confirmed by the audit.

What happened to the 72 out-trades:

| Outcome | Count |
|---|---|
| Spec was wrong; corrected (commit `a7fb5bf2`) | 50, two of them major |
| Minor defect, ticketed | 8 |
| Minor, could not decide; parked | 14 |

## 1. Major defects

None.

## 2. Questions for Maz

None.

## 3. The two major out-trades, both corrected

Both describe things that were removed long ago, so neither is a live risk.

- `browser-control/playback-via-the-dedicated-verbs`. The spec had callers
  posting to `/playback/play`, `/playback/pause` and `/playback/stop`, which
  drove the BBC Sounds page. The archived change `deepen-resolver-cascade`
  deleted that surface (commit `40c6a830`, 2026-05-20) once mpv became the
  playback path; the change carried no `browser-control` delta. The scenario
  now names the mpv-backed `/play`, `/pause`, `/unpause` and `/stop`.
- `content-resolution-service/tier-2-transient-failure-falls-back-to-tier-3-for-live-radio`.
  The third copy of the live-radio Tier 3 fallback (the pilot and run 2 fixed
  the other two). The refuter noticed that those earlier corrections were now
  being cited as evidence, set them aside, and confirmed from the code and the
  original change instead.

## 4. Test gaps

160, in `TEST-GAPS.md`. Work order:
`.scratch/spec-trace-followups/21-run4-capabilities-test-gaps.md`,
`ready-for-agent`. Five are major:

| Scenario | What is unproven |
|---|---|
| `container-self-healing/a-hung-health-handler-does-not-freeze-the-probe` | The health-check stanza is the same in the orchestrator, resolver and piper units |
| `container-self-healing/vpn-degraded-resolver-is-not-restarted` | The resolver's health check hits `/health`, which stays 200 when the VPN is degraded |
| `container-self-healing/runtime-self-heal-restores-the-whole-bbc-stack-not-just-gluetun` | Gluetun's restart brings back all six services that share its network |
| `pi-deployment/fresh-pi-deploy-provisions-the-app-key` | A fresh Pi gets the Hue app key file, with the right content and mode |
| `content-resolution-service/gluetun-is-not-connected-and-on-demand-is-blocked` | Tier 1 podcasts are still served while the VPN is down |

Most gaps in these capabilities are about rendered deployment files, where the
test is a render-and-assert on a template.

## 5. Counts and where the detail is

- **50 spec corrections**, commit `a7fb5bf2`; the message lists them. The
  causes repeat:
  - `browser-control` (21): the browser-driven playback surface and its
    page-derived state. Eight of its scenarios now say only that a
    `/playback/*` route is not registered. They are true, but they describe a
    removed feature and are candidates for deletion.
  - The orchestrator checking the resolver's `/health` before delegating
    (`vm-service-health`, 4). It does not; the resolver refuses with a 503.
  - Names and counts that moved on: UTM or Lima for the dev VM (Fusion), six
    container images (eight), date-based image tags (revision-based), one-time
    legacy-unit removal steps that deployment no longer runs.
  - An unrecoverable gluetun backs off to an hour between restarts and is not
    capped into `failed`.
- **8 minor defects**, one ticket:
  `.scratch/spec-trace-followups/20-run4-minor-defects-infrastructure.md`.
  The ones worth knowing about: a playback-start timeout is recorded as
  `ok: true` in the span archive, so counting failed starts by `ok: false`
  misses them; the resolver's `/health` always reports version `unknown`; and
  one failed image load stops the prune handlers for every other service.
- **14 parked**, `PARKED.md`, "Run 4".
- **71 cannot be checked from the repo**, 9 major. Most are deployment
  behaviour that only `verify-pi` or a running systemd can prove: container
  kill-and-restart, who holds the XVF card, the chime staying on the kitchen
  sink. They are not yet linked to the verify checks that cover them (see
  below).
- **1 covered by an open change.**

All 49 specs now pass `openspec validate --specs`. `resolver-packaging` had
been failing since before this programme: a hard-wrapped first sentence put
its SHALL on a line the validator does not read.

## Not done yet: linking deployment scenarios to verify checks

The plan was to record scenarios that only a verify check can prove as ledger
rows of the form `verify-pi:<check>` or `manual`, so they stop counting as
unlinked. Run 4 classified 71 such scenarios but the classifier names the
check in free text, not as a check ID. Turning those into ledger rows needs a
pass over `deploy/ansible/roles/verification/` and `deploy/satellite/verify.sh`
to map each to a named check. That is a separate, small piece of work.

## Left for a later pass

From the prose-alignment agent:

- Three requirement headings are now false but were not renamed, because an
  open change matches requirements by heading: `browser-control`
  "Orchestrator delegates all Tier 3 work to the resolver via `POST /resolve`"
  and "Playback is controlled exclusively through `/playback/*`", and
  `vm-service-health` "Orchestrator gates Tier 2 and Tier 3 on /health".
- `content-resolution-service`, scenario "Pi uses --ao=alsa for real audio
  output": the Pi renders `RADIOBOX_AUDIO_OUT=pipewire`. Not in the corrected
  set; needs a correction.
- `pi-deployment`: "the seven containers shared with UTM" and a
  `make deploy-utm` reference are stale names.
- `latency-observability`: the `orch.resolve` stage still lists `/resolve`.
- Four corrected scenarios were confirmed route-by-route but not traced end to
  end (the `tier1_path` skip reason, the `/stop` → `idle` transition, and the
  `action=reused` counts in the deploy summary).

## Method notes

- Only 33 of 332 scenarios were linked at all, and the audit rejected 5. These
  capabilities are specified in detail and tested very little.
- No agent failed. 89 agents, about 8 minutes, 6.8M tokens: about 20,500
  tokens per scenario.

## State

| | Scenarios |
|---|---|
| Done (pilot, runs 1 to 4) | 1,471 of 1,671 |
| Verified links in the ledger | 381 |
| Claimed links (pilot, unaudited) | 12 |
| Test gaps listed | 770 |

Next: run 5, the last 13 capabilities (200 scenarios).
