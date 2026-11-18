# "Unpaired" is indistinguishable from "down"; nothing alerts on a logged-out bridge

Status: needs-triage (reopened 2026-11-18 — the first real logout since the rollout went unnoticed for two days and the spoken re-pair notice did not fire; new idea from Maz: alert the phone. See the 2026-11-18 comment) — was: ready-for-human (2026-09-28 — deployed 09-27 (orchestrator mounts `/var/lib/radiobox/whatsapp-state` read-only, verified by `podman inspect`); change `whatsapp-unpaired-failure-notice` archived 2026-09-28. Live re-pair validation needs a real logout — none in 90 days — close on the next one) — was: code landed 2026-09-23, Pi rollout (deploy + live re-pair validation) outstanding — was: ready-for-agent (decided 2026-09-23, Maz — notice is spoken on a FAILED WhatsApp action, not unprompted/at next wake; signal = sentinel written by the existing paired-check; see Comments) — was: ready-for-human (2026-07-21) — notification channel decided: spoken Piper notice, see Comments; unprompted-speech pathway needs design before implementation
Priority: medium
Reported: 2026-07-08
Reporter: mazda (prod)

## Symptom

"The Pi cannot reach WhatsApp." Investigation showed `curl
http://127.0.0.1:8092/api/health` → connection refused (rc 7, http 000).
That looks identical to "the bridge crashed" — but the bridge was **up and
running**; it was simply **unpaired**, and whatsmeow's REST listener is
**dormant until authenticated**. There is no signal that separates the two.

## Why this matters

- The deploy gate (`verification/tasks/main.yml`) asserts the unit is
  `active`. Right now the unit IS active yet completely non-functional
  (unpaired). `active ≠ paired ≠ reachable`. Green verify, dead feature.
- The `/api/health` probe in verify is deliberately best-effort
  (`status_code: [200, 503]`, `failed_when: false`) precisely because the
  listener is dormant pre-pair — so it can never catch a logout either.
- Nothing tells the operator "you've been logged out, go re-pair." The bridge
  can sit unpaired indefinitely (see issue 01: it doesn't even settle to
  `failed`). The first symptom is a human noticing WhatsApp control is dead.

## Root cause

The bridge exposes no machine-readable, always-available notion of
paired-state. Pairing state lives in the SQLite store
(`whatsmeow_device` row count) and behind an HTTP listener that only exists
once paired. So there's no cheap, listener-independent health signal, and no
alert wired to it.

## Recommended fix

- **Always-on health**: give the bridge a health/status surface that answers
  even when unpaired — either bind `/api/health` before auth and have it report
  `{"paired": false}`, or add a tiny status endpoint. (Radiobox patch surface:
  `deploy/whatsapp/patches/radiobox_*.go`.)
- **Structured logout signal**: emit a distinct structured log line / span on
  the `LoggedOut` event (and on entering the unpaired QR loop) so it's queryable
  in Loki rather than buried in DEBUG QR spam.
- **Alert**: add a Loki/Grafana alert "whatsapp bridge unpaired for > N min"
  (off-box stack already exists — see memory `nas-loki-grafana-log-stack`).
  This is the actual "so it doesn't happen again silently" lever, since a
  logout genuinely can't self-heal.
- **Verify**: keep the `active` gate, but add a **warn-not-fail** paired-state
  probe (store device-row count and/or the always-on health above) so a
  logged-out bridge is visible at deploy time without failing legitimately
  pre-pair hosts (e.g. a fresh dev VM).

## Open question for triage

What's the right notification channel for "go re-pair"? WhatsApp itself is
down (chicken-and-egg), so it must be out-of-band: Loki/Grafana alert →
email/push, or a spoken Piper notice on the box, or both.

## Files

- `deploy/ansible/roles/verification/tasks/main.yml`
- `deploy/whatsapp/patches/`
- monitoring: NAS Loki/Grafana (see memory `nas-loki-grafana-log-stack`)

## Comments

**2026-07-21 (mazda, triage decision):** Notification channel decided —
**spoken Piper notice on the box** (not a Grafana/email alert). On detecting
the logged-out state, the orchestrator speaks a one-time "WhatsApp needs
re-pairing" notice, delivered at the next wake interaction (never unprompted
into an empty room), once per logout episode. Rationale: impossible to miss
on a household device; no NAS SMTP setup. Note the interaction with issue
01's ExecCondition decision: the unpaired bridge is fully down, so the
trigger signal is the store device-row count / structured logout event, not
a live bridge endpoint. The structured logout log line and the warn-not-fail
verify probe from the Recommended-fix list still apply; the always-on Go
health endpoint is largely mooted by the ExecCondition approach. Remains
ready-for-human: the unprompted-speech pathway through orchestrator→satellite
is a new design surface (likely an OpenSpec promotion).

- 2026-09-23 (Maz, via Claude, triage Q&A): **delivery point narrowed — supersedes the
  "at the next wake interaction" part of the 2026-07-21 decision.** The notice is spoken
  **only when a WhatsApp action fails** (send / react / whatever voice path hits the bridge and
  gets `BridgeError::Unreachable`): instead of the generic "can't reach WhatsApp" reply, say
  "WhatsApp is logged out and needs re-pairing" when the host says unpaired. No unprompted
  speech, no pending-notice slot, no once-per-episode bookkeeping — so no OpenSpec-level new
  surface; a small ADDED scenario on the WhatsApp capability spec is enough.
  **Signal (Claude's design, recorded so the agent needn't choose):**
  - `roles/env_rendering/files/radiobox-whatsapp-paired-check.sh` already decides
    paired vs unpaired on every start attempt (and a clean logout exit → `Restart=always` →
    re-runs it). Make it also maintain a sentinel in a host state dir, e.g.
    `/var/lib/radiobox/whatsapp-state/unpaired` — touch on 0 device rows, remove on paired.
    The fail-safe branch (probe error → permit start) must NOT write the sentinel.
  - Mount that dir read-only into the orchestrator Quadlet (edit
    `quadlet_install/templates/*.j2`, NOT `deploy/satellite/quadlets`; add the Ansible
    `file:` task creating the host dir — rootful podman won't — see memory
    `quadlet-source-of-truth-landmine`). Adding a Volume to an existing unit is not a
    structural change; `make test-all` suffices, no from-scratch run.
  - Orchestrator: new config path for the sentinel; on `Unreachable`, check it and pick the
    reply. Sentinel present → re-pair phrase; absent → existing reply unchanged. Emit a marker
    (`whatsapp.failure=unpaired|down`) so Loki can count them.
  - Tests: paired-check script tests in `deploy/_lib/tests` (0 rows → sentinel written;
    rows → removed; probe error → untouched; stubs as exported bash fns per memory
    `macos-fresh-exec-stall-breaks-stub-tests`); orchestrator unit tests for both replies
    driven by a temp sentinel path; then `make test-local` + `make test-all`.
  - Out of scope: the always-on Go health endpoint (mooted by ExecCondition, per 07-21), Grafana.



- 2026-09-23 (scratch-loop, opus-implementer + adversarial-critic): Implemented. Paired-check
  writes a host "unpaired" sentinel when the store has 0 devices (mounted into the orchestrator
  via a new Quadlet Volume); a failed WhatsApp action with the sentinel present speaks a
  "needs re-pairing" reply instead of the generic failure. Second round fixed both critic
  findings: (1) stale sentinel after re-pair — the fresh-pairing-flag branch now `rm -f`s the
  sentinel (no podman call); trade-off: if the operator never scans, the sentinel stays absent
  until the next unit start after the 15-min flag TTL. (2) spec delta now a MODIFIED block
  copying the full "Failure to deliver is spoken back" requirement, adding only "AND the host
  unpaired sentinel is absent"; `openspec validate --strict` passes; proposal/tasks wording fixed.
  Tests: test_whatsapp_paired_check.py::test_fresh_pairing_flag_clears_sentinel (replaces
  ..._leaves_sentinel_untouched) and ::test_state_after_successful_repair_is_paired; mutation
  (deleting the rm line) turned 2/2 red. Gate: `make test-local` EXIT=0 (one earlier run hung
  in http_listen at 0% CPU — macOS fresh-exec stall; passes alone and on re-run). No critic
  findings rebutted. Deferred: `make test-all` not run; `deploy-vm` for the new Volume and the
  Pi rollout + live re-pair validation are for a human.

- 2026-11-18 (Maz, via Claude — incident + new idea): **the first real logout since the
  rollout. The live validation this ticket was waiting for failed, and Maz wants a phone alert.**

  **Incident (Pi, all times CET).**
  - Sun 15 Nov 19:14: last successful send.
  - Mon 16 Nov 08:06:47: `<stream:error code="401"><conflict type="device_removed"/>`;
    whatsmeow logged "sending LoggedOut event and deleting session". This is the phone side
    unlinking the device; nothing on the Pi caused it.
  - Mon 08:06 to Wed 18 Nov 10:04: about 50 hours logged out with no signal to anyone.
  - Wed 18 Nov 10:04:15 and 10:04:28: Maz asked twice to add oat milk to the shopping list.
    Both failed; the bridge answered `/api/send` with HTTP 500 "Not connected to WhatsApp".
  - State when diagnosed (10:09): unit `active running`, `NRestarts=0`, started 12 Nov 21:34;
    `/api/health` → 503 `{"connected":false,"reason":"logged_out","status":"disconnected"}`;
    `whatsmeow_device` has 0 rows.

  **Finding 1: the spoken re-pair notice never fired.** The orchestrator logged
  `whatsapp.failure="down"` for both turns and spoke the generic failure line, not the
  "needs re-pairing" line. `/var/lib/radiobox/whatsapp-state/` was empty: no `unpaired`
  sentinel. Cause: the sentinel is written only by the paired-check, which runs on a unit
  start attempt. On `device_removed` the bridge process deletes its session and keeps running,
  so the unit never restarts and the check never re-runs. The 2026-09-23 design assumed a
  logout ends in a clean exit and a restart; this loss mode (the same one seen 2026-08-26)
  does not. The tests covered the script, not this path.
  Possible fixes, not chosen: (a) the orchestrator reads the bridge's own answer, since
  `/api/health` now reports `reason: logged_out` while unpaired and the failed send already
  carries "Not connected to WhatsApp"; (b) the bridge exits on the LoggedOut event so
  `Restart=always` re-runs the paired-check; (c) a timer re-runs the paired-check.
  (a) needs no new moving part but must still tell logged-out from the 405 client-outdated
  mode in issue 06, which is also "paired or not, not connected".

  **Finding 2: a notice spoken only on a failed action cannot shorten the outage.** Even had
  it fired, the first anyone would have heard was Wednesday morning, two days in. Nobody is
  told until they try to use it.

  **Idea (Maz): alert the phone when the bridge logs out.** Push a message to Maz's phone at
  the time of the logout, so the re-pair happens before anyone in the family hits the failure.
  This reopens the 2026-07-21 channel decision (spoken notice only, no out-of-band alert);
  the spoken notice stays as the in-room fallback.
  Most of the plumbing exists, so this is likely one more alert rule, not a new channel:
  - **Channel: already decided elsewhere.** `.scratch/pi-wifi-dropoff-and-silence-alert/`
    settled on self-hosted ntfy on the NAS, LAN-only (refined 2026-11-11; code landed
    2026-11-12; NAS import and the phone fire drill are still outstanding). A logout alert
    only reaches the phone once that drill is done. LAN-only means no push while Maz is away
    from home.
  - **Pattern: already in the repo.**
    `deploy/nas/loki-grafana/grafana/provisioning/alerting/whatsapp-client-outdated.yml` is a
    provisioned Grafana rule over the bridge's journal lines for the 405 mode (issue 06). A
    sibling rule for logout would match the whatsmeow line "Got device removed stream error,
    sending LoggedOut event and deleting session" (in Loki via Alloy, `unit=` label).
  Open for triage:
  - **Trigger.** A rule on the one-off LoggedOut line fires once and is lost if Loki or the
    NAS is down at that moment. A state signal would be sturdier: a periodic "unpaired" line
    (from the fix for Finding 1, or a small Pi-side probe of `/api/health`
    `reason: logged_out`) that the rule can alert on for as long as it holds.
  - **Scope.** Whether one "WhatsApp bridge not usable" alert should cover logout, the 405
    mode and a bridge that is plain down, or stay one rule per cause.
  - **All-clear.** Whether a "paired again" message is wanted.
  - **Order.** Finding 1 (the spoken notice) is a plain bug and can be fixed without waiting
    for this decision.
