# Bridge goes permanently dead on "Client outdated (405)"; user hears "please try again"

Status: ready-for-agent (code landed 2026-11-12, all three units; Pi deploy + NAS rule import outstanding, then close on next real 405 self-heal or drill) — was: ready-for-agent (units 1 and 2 landed 2026-11-12; remaining: unit 3 (layer C)) — was: ready-for-agent (refined 2026-11-11, Maz — **all three layers A + B + C**, as three serial loop units; see "## Refined 2026-11-11" at the bottom) — was: needs-triage
Priority: high
Reported: 2026-10-10
Reporter: mazda (prod: "the Pi cannot reach WhatsApp")

## Symptom

"Add oat milk" / "add tinned chickpeas" (2026-10-10 08:56 and 09:20 CEST) →
spoken "I couldn't reach WhatsApp, please try again." Retrying can't help: the
bridge had been dead since **2026-10-06 00:24 CEST**, over 4 days, and nothing
flagged it before a user tried to send.

## This is NOT a logout (issues 01–03 don't cover it)

| Signal | Logout (01–03) | This incident |
|---|---|---|
| `whatsmeow_device` rows | 0 | **1** (still paired) |
| unpaired sentinel | present | absent |
| unit | active / skipped | `active running`, `NRestarts=0` since 09-28 |
| `/api/health` | 503 / refused | **503** `{"connected":false,"status":"disconnected"}` |
| orchestrator span | `whatsapp.failure="unpaired"` | `whatsapp.failure="down"` |

## Root cause (Pi journal, `journalctl -u radiobox-whatsapp`)

```
Oct 06 00:24:42  <stream:error code="503"/>  → routine disconnect, auto-reconnect
Oct 06 00:24:45  <failure location="lla" reason="405"/>
                 Client outdated (405) connect failure (client version: 2.3000.1040847988)
                 OnDisconnect() called, but it was expected, so not emitting event
Oct 06 00:24:51  <failure location="atn" reason="405"/> … same; then silence
```

1. **WhatsApp raised its minimum client version.** whatsmeow hard-codes the
   version it advertises (`store.waVersion`). Our pin
   (`WHATSMEOW_VERSION=v0.0.0-20260604205742-c6a4b703e48f` in
   `deploy/whatsapp/Containerfile`) sends `2.3000.1040847988`; whatsmeow main
   now sends `2.3000.1049558099`. **This is the second time:** `a5687bde`
   (2026-06-11) bumped the pin for the same 405, and the Containerfile comment
   says "Bump again on the next 405". Expect this roughly every few months.
2. **The bridge never retries.** whatsmeow treats a 405 as an *expected*
   disconnect and emits `events.ClientOutdated` instead of `events.Disconnected`.
   Upstream `main.go` only logs on `ClientOutdated` (≈ line 1805) and never
   signals `reconnectChan`, so the reconnect loop stops. The process stays
   alive and healthy as far as systemd can tell. `Restart=always` never fires,
   and a restart would not help anyway because the baked version is the same.
3. **Every layer misreports it:**
   - `/api/send` → HTTP 500 `"Not connected to WhatsApp"` → `BridgeError::Unreachable`
     → `AppError::WhatsAppUnreachable{unpaired:false}` → "I couldn't reach
     WhatsApp, **please try again**" (`http/errors.rs:345`). That tells the user a
     retry might work, which is wrong for a permanent fault.
   - orchestrator `/health` reason = "bridge HTTP up but not authenticated"
     (`health.rs`), which is wrong too: the bridge *is* authenticated.
   - Nothing alerts. The `Client outdated` ERROR line sat in Loki for 4 days.

## Fix: two layers (self-heal first, better error as the backstop)

### A. Self-heal: refresh the advertised version at runtime (bridge patch)

whatsmeow already has the pieces:
`whatsmeow.GetLatestVersion(ctx, httpClient) (*store.WAVersionContainer, error)`
(scrapes web.whatsapp.com's current version) and `store.SetWAVersion(v)`.
mautrix-style bridges use this so a version bump doesn't need a rebuild.

- New `deploy/whatsapp/patches/radiobox_version.go`:
  - **At startup, before `client.Connect()`:** fetch the latest version and
    `SetWAVersion` it if it is newer than the baked one. Fail open: on a fetch
    error, keep the baked version and log it.
  - **On `*events.ClientOutdated`:** refresh the version. If it changed, signal
    `reconnectChan` (the existing loop handles backoff). Rate-limit refreshes
    (e.g. at most one per 10 min) so a protocol-level break can't hammer
    web.whatsapp.com. If the version did not change or the fetch failed, stay
    down and record the state for layer B.
  - Log a structured, greppable line on each outcome
    (`radiobox whatsapp client_outdated refreshed=<old>→<new>` / `refresh_failed`).
- `0001-radiobox-hooks.patch`: add a hunk so the `ClientOutdated` case and the
  pre-connect point call into the new file. Keep the hunk minimal; the logic
  belongs in the `radiobox_*.go` file.
- Tests: `radiobox_version_test.go` with an injectable fetcher (stdlib only,
  like the existing `radiobox_*_test.go`; the Containerfile already gates the
  build on `go test ./...`). Cover: newer → set + reconnect signalled; same or
  older → no reconnect; fetch error → baked version kept, no reconnect;
  rate-limit respected.
- **Limit:** this only fixes the version-number gate. If WhatsApp also changed
  the wire protocol, a library bump is still needed, and layer B must say so.
  Both 405s so far (June, October) look like the version gate. Not proven.

### B. Better error: a precise, non-retry message when healing fails (bridge + orchestrator)

- Bridge `/api/health`: add a `reason` field (`client_outdated` |
  `logged_out` | `disconnected`), set from the event handler. Extend the
  existing patch; keep `connected`/`status` unchanged for compatibility.
- Orchestrator: on a WhatsApp action failure, read the health reason (the same
  way the unpaired sentinel is read, or a health call on the failure path).
  `client_outdated` → speak something like "WhatsApp needs a software update
  before I can send messages." (no "try again"), and emit
  `whatsapp.failure="outdated"`. Fix the `health.rs` reason string so it
  reports the bridge's reason instead of "not authenticated".
- Tests: `whatsapp.rs` / `errors.rs` unit tests for the new variant, using the
  real bridge 500 body (`{"success":false,"message":"Not connected to WhatsApp"}`)
  and the 503 health body with `reason`.

### C. Detection (cheap, optional)

- verify-pi / deep-health: a warn when `/api/health` is 503 **and** the store is
  paired, i.e. paired-but-disconnected for more than N minutes. That catches
  this whole class, not just 405.
- Or a Loki alert on `Client outdated` (stack: memory `nas-loki-grafana-log-stack`).

## Immediate remediation (independent of the above)

Bump `WHATSMEOW_VERSION` in `deploy/whatsapp/Containerfile` to a current
whatsmeow pseudo-version, rebuild, and deploy to the Pi from a clean
workspace. That is the README §bumping recipe; the bridge pin stays (it is
held before upstream 0.3.x bearer-token auth). The store is still paired, so
no QR re-scan should be needed. Check with `curl 127.0.0.1:8092/api/health`
→ 200 `connected:true`.

## Acceptance

- A bridge built with a deliberately stale baked version connects anyway
  (startup refresh), and recovers from a mid-session `ClientOutdated` without
  a restart or redeploy.
- When refresh can't heal it, the spoken reply names the real problem and
  does not say "try again"; the span carries `whatsapp.failure="outdated"`.

## Files

- `deploy/whatsapp/patches/` (new `radiobox_version.go` + test, hunk in `0001-radiobox-hooks.patch`)
- `deploy/whatsapp/Containerfile` (copy the new files; pin bump)
- `crates/radiobox-orchestrator/src/whatsapp.rs`, `http/errors.rs`, `http/shopping.rs`, `health.rs`
- `deploy/ansible/roles/verification/tasks/main.yml` (layer C)

## Comments

- 2026-10-10 (Claude): **Immediate remediation deployed.** `fe3baf59` pins whatsmeow to
  `c386243a72ba` (advertises 2.3000.1049558099) with a `golang:1.27-bookworm` build stage,
  deployed to the Pi at 10:08 CEST from a clean hotfix workspace (`update-pi`: only whatsapp
  built, everything else reused). Bridge `connected:true`, HTTP 200, no 405, still paired
  (no QR scan needed), `verify-pi` green. Outage: 2026-10-06 00:24 → 2026-10-10 10:08.
  Layers A–C above are still open; this issue stays needs-triage.

- 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic): **Unit 2 (layer B) landed.** Bridge `/api/health` now reports `reason` (`client_outdated` | `logged_out` | `disconnected`) via `patches/radiobox_health.go` (+ test) and a hunk in `0001-radiobox-hooks.patch`; Containerfile copies it. Orchestrator reads the health reason on the failure path (`whatsapp.rs`); `client_outdated` speaks "WhatsApp needs a software update before I can send messages." (`http/errors.rs`, `http/shopping.rs`, span `whatsapp.failure="outdated"`); the unpaired sentinel wins over client_outdated; `health.rs` reports the bridge reason; skill.rs round-trips the outcome. Spec delta `openspec/changes/whatsapp-client-outdated-honest-error/` MODIFIES "Failure to deliver is spoken back, never silent" in full, with the generic-reply scenarios excluding client_outdated (critic finding fixed; `openspec validate --strict` passes). Tests: http_say_shopping_list (client_outdated notice, sentinel wins, plain disconnected keeps generic), errors.rs wording/round-trip tests, whatsapp.rs health 503 reason tests, http_tool_schemas health reason, radiobox_health_test.go. Mutation: 14 mutations all red. Gate: make test-local EXIT=0. A one-off failure of the sentinel test was a stale incremental build, not code. Deferred: unit 3 (alert).

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **Build all three layers: A (self-heal), B (honest error), C (detection).** A is wanted
  because the manual remedy (clean workspace, slow Pi image build, a human-run deploy) is
  the expensive part. B and C cover what A can't heal (a real protocol change).
- **The bridge may fetch the current version from web.whatsapp.com**, at startup and on a 405,
  failing open to the baked version.
- **Spoken wording on `client_outdated`:** "WhatsApp needs a software update before I can send
  messages." (no "try again").

The design under "## Fix: two layers" above is the spec; this section only adds the slicing
and the facts checked today.

### Facts checked 2026-11-11

- Upstream still only logs the event: `deploy/whatsapp/upstream/whatsapp-bridge/main.go:1805`
  (`case *events.ClientOutdated:`), and never signals `reconnectChan`.
- No version-refresh code exists under `deploy/whatsapp/` (no `GetLatestVersion` /
  `SetWAVersion` use). Confirm both exist in the **pinned** whatsmeow (`3f078cf5`'s pin)
  before writing against them; if either is missing at that pin, stop and say so.
- The spoken string is `crates/radiobox-orchestrator/src/http/errors.rs:345`
  (`AppError::WhatsAppUnreachable` → "I couldn't reach WhatsApp, please try again.").
- Patch wiring: new `radiobox_*.go` files must be `COPY`'d in `deploy/whatsapp/Containerfile`
  (lines ~40–45 list the existing ones), and the build gates on `go test ./...`. The vendored
  upstream tree has a drift tripwire (`scripts/check_whatsapp_vendor.sh`, in `test-local`):
  keep upstream untouched and put all changes in `patches/`.
- Alert selectors in this stack use the journal unit label, e.g.
  `{unit="radiobox-orchestrator.service"}`; the bridge is `radiobox-whatsapp.service`.

### Units (serial, in this order)

**Unit 1 — A, bridge self-heal** (`deploy/whatsapp/patches/`)
- New `radiobox_version.go` + `radiobox_version_test.go`, a minimal hunk in
  `0001-radiobox-hooks.patch` calling it before `client.Connect()` and from the
  `ClientOutdated` case, and Containerfile `COPY` lines.
- Behaviour and tests exactly as in layer A above: newer → set + reconnect signalled;
  same/older → no reconnect; fetch error → baked version kept, no reconnect; rate limit
  (≤ 1 refresh / 10 min) respected; injectable fetcher and clock; stdlib only.
- Greppable log lines: `radiobox whatsapp client_outdated refreshed=<old>→<new>` and
  `radiobox whatsapp client_outdated refresh_failed reason=<...>` (unit 3 alerts on these).
- Proof: a local arm64 `podman build` of the bridge image passes its `go test` gate.
  Mutation-check: removing the reconnect signal must red a test.

**Unit 2 — B, honest error** (bridge `/api/health` + orchestrator)
- Bridge: `/api/health` gains `reason` (`client_outdated` | `logged_out` | `disconnected`), set
  from the event handler; `connected`/`status` unchanged (extend the same patch/files as unit 1).
- Orchestrator: on a WhatsApp action failure, learn the reason (a health read on the failure
  path, or the same channel the unpaired sentinel uses; pick the simpler and say why).
  `client_outdated` → new outcome speaking the wording above, span `whatsapp.failure="outdated"`.
  `health.rs` reports the bridge's reason instead of "bridge HTTP up but not authenticated".
- Tests: `whatsapp.rs` / `errors.rs` / `health.rs` unit tests built from the real bodies quoted
  in this issue (500 `{"success":false,"message":"Not connected to WhatsApp"}`, 503 health with
  `reason`). Existing `unpaired` and plain `down` paths keep their wording; pin that too.

**Unit 3 — C, alert** (`deploy/nas/loki-grafana/grafana/provisioning/alerting/`)
- New `whatsapp-client-outdated.yml`: fires when `{unit="radiobox-whatsapp.service"}` shows
  `Client outdated` with no later `refreshed=` line, or any `refresh_failed` line, within the
  window (choose the window and say why, in the file header, like the sibling rules). Same
  NoData→0 reduce pattern as `pi-log-silence.yml`. Delivery comes from the ntfy contact point in
  `pi-wifi-dropoff-and-silence-alert` (default policy), so no per-rule wiring here.
- Must pass that issue's provisioning test once it lands; if this unit lands first, it follows the
  sibling files' shape and that test covers it later.

### Human steps after landing

- Pi deploy from a clean workspace (rebuilds the WhatsApp image: expect a longer `update-pi`).
  Journal shows the startup refresh line (`refreshed=` or "already current"); `curl
  127.0.0.1:8092/api/health` → 200 `connected:true`, now with `reason` absent or empty when connected.
- NAS: import the new rule (`deploy/nas/deploy-loki-grafana.sh`).
- Close when the next real 405 self-heals (look for `refreshed=` in Loki), or after a
  deliberate drill: build with a stale baked version and confirm it connects anyway.

### 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic)

Unit 1 (layer A, bridge self-heal) landed. `deploy/whatsapp/patches/radiobox_version.go`: stdlib-only refresher with swappable fetcher, get/set version, clock and log; rate-limited to one refresh per 10 min; runs at startup and on `events.ClientOutdated`; adopts the fetched version only if newer, then non-blocking signal on reconnectChan; fetch failure keeps the baked version (fail open). Logs `radiobox whatsapp client_outdated refreshed=<old>→<new>` and `... refresh_failed reason=<...>`. Minimal hunk in `0001-radiobox-hooks.patch`, two COPY lines in the Containerfile. GetLatestVersion/SetWAVersion exist at the pinned whatsmeow.

Tests: `radiobox_version_test.go` (newer sets+reconnects, same/older no reconnect, fetch error keeps baked, rate limit denied at +9m59s / allowed at +10m). Mutation: 4 mutations in the diff, all red. Gate: `make test-local` exit 0; local arm64 podman build ran `go vet && go test` ok.

Critic finding (15 s fetch timeout unjustified): fixed. Now `radioboxVersionFetchTimeout` = 5 s; laptop GET of https://web.whatsapp.com/ about 50 ms (worst cold 0.39 s), not measured on the Pi (worst WiFi gateway RTT seen about 120 ms); timeout falls back to baked version so boot behaves as before.

Deferred: units 2 and 3; Pi deploy and drill (see Human steps). Nothing deployed.

- 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic): **Unit 3 (layer C, alert) landed.** New `deploy/nas/loki-grafana/grafana/provisioning/alerting/whatsapp-client-outdated.yml` plus textual and evaluator tests in `deploy/_lib/tests/test_alert_rules_provisioned.py`. The rule fires on any `client_outdated refresh_failed` line, or when the newest 405 is later than the newest `client_outdated refreshed=` line. Leg O matches only the bridge's unique `Client outdated - please update` line (each 405 also logs a whatsmeow `Client outdated (405)` line, and one episode can hold duplicate 405s, so line counts cannot express "no later refreshed="). Legs O and R take the newest timestamp via `label_format ts` + `unwrap` + `max(max_over_time(...[24h]))`; leg F counts refresh_failed lines; condition `($FF >= 1) || ($FO > $FR)`; NoData->0 replaceNN reduce; same-second ties count as healed; boot-time `startup` refresh lines are not matched. Critic finding (double-counted "Client outdated", major): fixed, not rebutted. LogQL verified against a throwaway Loki 3.4.2 (the NAS version): old rule fired on a healed episode, new stays quiet; fires on failed refresh, no newer version, rejected new version. Tests: 12 in WhatsappClientOutdatedRule (bare-substring rejection, quiet/fire episode replays, legs on the unit); red against the old file before green. Mutation: 12 mutations, all red. Gate: make test-local exit 0. Human steps outstanding: NAS rule import (`deploy/nas/deploy-loki-grafana.sh`) and Pi deploy. Not deployed.
