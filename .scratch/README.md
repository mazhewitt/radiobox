# `.scratch/` — the incoming work funnel

Informal tier of the two-tier tracker (see `docs/agents/issue-tracker.md`).
Anything here is either still being triaged or waiting on a decision; formal
work lives in `openspec/changes/`. Labels are defined in
`docs/agents/triage-labels.md`.

**This index is a map, not a source of truth.** The `Status:` line inside each
file wins. Regenerate the counts below with:

```sh
grep -rl "^Status: ready-for-agent" .scratch --include="*.md" | grep -v /archive/
```

## Where we are (handoff, 2026-11-11) — next Pi release is ready

**Release candidate: `main` after the 2026-11-10/11 scratch loop.** `make test-local` EXIT=0,
`make deploy-vm` HEALTHY, `make test-all` EXIT=0 (all on the Studio, 2026-11-11 ~00:15Z).
Not deployed to the Pi; the Pi runs `335e47d` (deployed 2026-11-10 20:34Z).

What `make update-pi` will change on the Pi:

| Image | Pi now | Release | What changes |
|---|---|---|---|
| orchestrator | `335e47d` | `2a808d5` | Nudges the A10's line-in gate before unprompted speech (WhatsApp replies, `/say`): `warmup.a10_nudge result=sent\|skipped\|error` with the turn's `turn_id` (`wake-warmup-boop-race/04`). |
| wakeword | `3f56a53` | `aa8d29b` | Logs `wake.near_miss` spans for detector runs that peak between 0.2 and the fire threshold, at most one per 30 s; log-only (`family-voice-recognition-gap/01` A.3, OpenSpec change `wake-near-miss-logging`). |
| resolver | `335e47d` | `335e47d` | Unchanged. |

- **The A10 nudge turns on with the deploy.** It reads the same inventory flag as the satellite's
  wake nudge (`a10_gate_nudge_enabled`, already `"true"` in `pi.yml`). Rollback for both: set it
  to `"false"` and redeploy.
- Near-miss rollback: `wake_near_miss_floor: "0"`.
- Env templates gain three lines (`RADIOBOX_A10_GATE_NUDGE_ENABLED` in `orchestrator.env`,
  `RADIOBOX_WAKE_NEAR_MISS_FLOOR` / `_INTERVAL_S` in `wakeword.env`). No Quadlet or bootstrap change.
- Studio-side tools, no deploy: `make record-voice-session` and `radiobox-voice-replay`
  (`family-voice-recognition-gap/01` A.1, A.2; the printable card is `script-card.md` there).

Checks owed after the deploy:
1. `make verify-pi`. Its "orchestrator span pipeline" check goes red when nobody has spoken to the
   box for about 4 h (it greps the last 2000 journal lines); that is not a deploy fault.
2. Loki: the first `wake.near_miss` spans, with peaks between 0.2 and 0.72. Watch the volume for a
   day (ceiling is one per 30 s).
3. Loki: `warmup.a10_nudge` from `radiobox-orchestrator` on the next WhatsApp reply or `/say`. By
   ear during an A10 deaf spell: the reply is heard from its first word.
4. Still owed from the 2026-11-10 release (`live-resume-where-paused` task 3.4): "pause", wait a
   minute, "resume" continues where it stopped; "back to live" jumps to current audio.

Other things waiting on Maz:
- `wake-warmup-boop-race/02` + `03`: the prod re-check is recorded (33 of 37 cold wakes nudged, the
  other 4 skipped because the A10 was already playing; the first wake of the day reached a command
  on 18 of 19 days). Stop and disable `a10-gate-probe.timer`, remove the probe scripts from the Pi,
  archive both.
- `family-voice-recognition-gap/01` section B: the recording sessions.
- `live-resume-where-paused/01` (needs-triage): rewind and skip-forward while behind live.

**The loop's own lesson:** its `04` commit landed a log-capture test that failed 2 of 6 full
orchestrator lib runs. That red gate made it revert two finished items (the recorder and the replay
harness). Both were restored from their jj snapshots and re-verified; the test now runs in its own
binary. `ready-for-agent` queue: empty.

## Previous handoff (2026-09-28 evening)

**Architecture-debt close-out decided with Maz 2026-09-28:** every open survey item
now has a decision and a `ready-for-agent` unit spec — 12 serial units (09b, 04-A/B,
06-A/B/C, 10-A/B, 11-A/B/C, 07 unit 0.5); order and parked leftovers in
`architecture-debt-survey/SURVEY.md` "Close-out plan". 07 units 1–4 wait on Maz
accepting the ADR that unit 0.5 drafts.

## Previous handoff (2026-09-28 ~16:00)

**Architecture-debt loop, 2026-09-27 — two serial Workflow runs landed 20 refactor
commits on main (each seam: opus-implementer → adversarial-critic → abandon-and-retry
once), final gates `make deploy-vm` + `make test-all` EXIT=0 twice. Pi deploy
run by Maz 2026-09-28, finished ~10:49: orchestrator/resolver/wakeword/gluetun all
active, `/health` green, Pi resolver env has `RADIOBOX_RESOLVER_DEBUG_ROUTES=0`, wakeword env
renders 0.72 / VAD 0.5 / `WARMUP_ENABLED=True` from the new no-default template. The
orchestrator was not restarted (no crate changed) — expected. **Live wake round-trip
VERIFIED by ear 2026-09-28 ~15:55 (play World Service, stop, weather)** — after TWO
unrelated faults: (1) the A10's line-in stage was dead while every telemetry point said
sound (mpv playing, sink monitor −25 dBFS, XVF PCM 70 %, A10 API `status play`, mic
−18 dBFS) — Maz's A10 power cycle alone fixed it; (2) ~15:45 the XVF3800 dropped off
USB 5× in 80 s → the D4 replug self-heal fired, but the wakeword container hung in a
PortAudio spin until its health kill, twice → ~3 min wake outage; Maz rebooted the Pi
at 15:49 (not needed, it was recovering). Neither is a deploy regression. Filed as
`.scratch/a10-silent-line-in/01` (needs-triage) + a dated comment on
`xvf-udev-self-heal-producer-resync`. **OpenSpec tidy 2026-09-28: all seven active changes
archived** (fix-stale-didnt-catch-that-note, start-timer-silences-chime,
whatsapp-unpaired-failure-notice, live-readiness-timeout-not-geoblock, live-stall-backoff-retry,
spotify-autoresume-after-driftwatch-restart, spotify-soundalike-artist-match); spec diffs read
line by line, no prose regressed; the unfinished rollout tasks are carried, verbatim and
unticked, to `health-hangs…/01`, `search-improvements/16`, `librespot-connect-session-drift/01`.
Pushed to origin/main. Not pushed.**
- `architecture-debt-survey/05` — done, archived (orchestrator `turn_decision.rs`).
- `architecture-debt-survey/08` — done, archived: R1–R7 + §7 debug-route gate
  (`urls.ts`, `errorMessage`/`fetchWithTimeout`/`ensureVpnReady`, one route error
  mapping, `SnapshotRefresher<T>`, `searchCorpus`, README/headers/`auth.ts` tests,
  `tierSpans.ts` runTiers, `/snapshot` + `/evaluate` off on the Pi). §6 tier taxonomy
  deferred to the next `/play` contract delta with item 12's residual.
- `architecture-debt-survey/09` — done, archived: S1–S8 (shared conftest, `play_cue`,
  one warm-up flag, turn_policy takes raw facts / plans the second window / owns the
  follow-up rules and step, `wakeword.env.j2` has no `| default(` layer). Knob
  divergence (confidence 0.72 vs 0.5, VAD 0.5 vs 0.0) is now a one-file decision for Maz.
- `architecture-debt-survey/11` — free parts done (group_vars → all.yml, dead
  `remote.py`/`smoke_test.py` deleted, `_e2e_lib.sh` shared by the 15 e2e tests);
  §2 verification-surface consolidation still a design call.
- `architecture-debt-survey/07` — design decided (lifecycle-first Player ⊃ Episode ⊃
  Spawn, inner-out, ADR not OpenSpec), unit 0 ratchet test landed; next = placements
  scout + ADR draft. `bbc-live-stall-recovery/04` relabelled deferred → 07 unit 4.
- 04 / 06 / 10 re-verified (all still valid, three grew) and parked with named triggers.
- Memories added: `workflow-agents-committing-in-jj`, `ansible-local-render-poisons-facts-cache`.
- `ready-for-agent` queue at that time: EMPTY (superseded by the evening close-out plan above).

### Previous handoff (2026-09-22 ~05:30)

**Scratch loop, 2026-09-21 → 22 — six iterations landed on main, PUSHED and
DEPLOYED to the Pi at 2026-09-22 ~07:05 (`update-pi` ok=184 failed=0; orchestrator
`29acff2`, WhatsApp image rebuilt from the vendored tree `v0.2.0-ba18647-3caa331`,
resolver unchanged `5c8fa45`; `/health` ranker + tool_call both `ok`, WhatsApp
reachable).** Final gate: `make deploy-vm` (ok=163 failed=0, VM
orchestrator `29acff2`) then `make test-all` EXIT=0 (local + VM e2e green).
Every iteration ran `make test-local` alone (EXIT=0) plus a critic pass.

- `mcp-tool-handler-parity/01` — done (`5dd58ea3`), dir archived 2026-09-22: `GET /mcp/tools` advertises
  only the 8 handled tools; parity test both directions.
  OpenSpec `mcp-advertise-only-handled-tools` archived 2026-09-22; the stale
  scenario heading was renamed by hand in the same commit.
- `inference-liveness-probes/03` — done (`7749e64a`): shared tool-call probe on
  `/health.tool_call` (shopping-list skill's real prompt, intent deadline, same
  tick as the ranker). OpenSpec `tool-call-liveness-probe` archived 2026-09-22.
  Follow-ups owed: Grafana rule + `health-check.sh` read for `tool_call`.
- `follow-up-window-real-command-discarded/01` — done (`c738391e`), dir archived 2026-09-22: decider
  `unrelated` falls through to the class-2 command arm; cross-talk proven
  discarded through a real picker. OpenSpec `follow-up-unrelated-falls-through`
  archived 2026-09-22.
- `config-test-builder` — done (`69894bda` + `b540f3cd`), dir archived 2026-09-22: `Config::test_default()`
  behind `test-support`; 38 literal sites, −1.5k lines, pure refactor.
  Side-fix `4c6da020`: size-gate self-test literal (22 → 21).
- `whatsapp-bridge-stability/05` — done (`3caa3312`): upstream `ba18647`
  vendored under `deploy/whatsapp/upstream/`; local arm64 podman build proven;
  `scripts/check_whatsapp_vendor.sh` tripwire in `test-local`. Next Pi deploy
  rebuilds the WhatsApp image (tag advances) — expect a longer `update-pi`.
- `voice-help/04` — done (`29acff28`): confident-wake no-route speaks "I can't do
  that. I can help with radio and podcasts, music, timers, weather, the
  shopping list, maths and the lights. Ask me what I can do." OpenSpec
  `no-route-teaching-backstop` archived 2026-09-22. **Live Pi check owed: does it
  SOUND right?** Wording is a one-line change in `help_topics.rs`.
- Closed by decision: `search-improvements/14` (wontfix — keyword claims run
  before the index probe, so the extractor never sees a provider clue; measured
  scores recorded), `wake-corpus-workflows/02` (answered by the 08-30 sweep).
  Parked: `voice-help/03`. Deferred: `timer-improvements/02` behind
  `m5-ultra-studio-upgrade/01` (Pi→Studio LAN measured 6–25 ms, not a concern).
  Decided-but-undesigned: `librespot-connect-session-drift/01` (requirement on
  `spotify-connect-drift-recovery`; mechanism via `/opsx:propose`).
- `ready-for-agent` queue is EMPTY again. All four OpenSpec changes archived
  2026-09-22 (main-spec diffs read: only the intended rewrites removed).
- Memories added: `concurrent-test-local-runs-collide`,
  `size-gate-update-baseline-selftest-literal`.

### Previous handoff (2026-09-21 ~02:30)

Prod (Pi) runs `origin/main` as of the 2026-09-21 01:14 `update-pi` — everything
landed on 2026-09-20 is deployed and pushed. Gates were green end to end
(`test-local`, `deploy-vm`, `test-all` 121/0). Three OpenSpec changes archived
that night; five `.scratch` dirs archived.

**Scratch loop, 2026-09-21 morning — all three landed on main and DEPLOYED to the Pi at 10:35 (`update-pi` ok=184 failed=0; resolver `5c8fa45`, orchestrator `c23b4cb` healthy). Not pushed.**
- `verify-pi-invasive-probes/01` — done (`107998e7`). Bare `verify-pi`/`verify-vm` read-only;
  `verify-pi-full`/`verify-vm-full`, deploy.sh's verify and the test-all VM gate set
  `RADIOBOX_VERIFY_INVASIVE=1`. Decision amended: the deploy playbooks never ran the
  verification role, so they cannot set it. Effective immediately (verify.sh runs from the laptop).
- `courtesy-wake-only-strip/01` — done (`c23b4cb7`), on the Pi.
  Known gap recorded: a mis-heard NAME ("thank you, java.") still re-prompts.
- `bbc-vpn-uk-exit-blocked/03` follow-on 1 — done (`5c8fa454`), WW rewind proven on the Fusion
  VM (`a4786fb6`), on the Pi. Follow-on 2 still `ready-for-human`.
- Also: Dependabot lockfile bump committed on its own (`6f9fe471`).
- Gates: `make test-local` green per commit; `deploy-vm` + `make test-all` 121/0 (EXIT=0) after.
- The three OpenSpec change dirs were archived 2026-09-21 (`2026-09-21-verify-invasive-probes-opt-in`,
  `-courtesy-beats-wake-only-strip`, `-degraded-rewind-feed-aware`); main-spec diffs read and clean.
- `ready-for-agent` queue is now EMPTY.

**Live proofs owed (daytime / in the room):**
- Zone preference survives `systemctl restart radiobox-resolver` (`resolver-zone-state-unmounted/01`, living-room receiver on).
- A10 power-cycle → `/health.a10.reachable:false` + exactly one WARN, then recovery (`a10-eq-rearm-after-power-cycle/`).
- VPN rules fire: a real geo-block, or point the VM resolver at the WW base for 20 min (`bbc-vpn-uk-exit-blocked/02`); ranker rule: stop the Studio Ollama ≥20 min (`inference-liveness-probes/01`).
- Resolver span `ts` in the NAS archive after the next BBC turn (`archive/span-archive-resolver-rows-lack-ts/01`).
- VAD 0.5 confirmation week ends 2026-09-27 (`wake-false-activation-reduction/01`).

**Supervised session, not loop:** `wake-false-activation-reduction/03` verifier training.

**Environment notes from the night:** Loki :3100 answers only from the Pi (memory
`loki-unreachable-from-laptop-query-via-pi`); the laptop can stall 20–75 s on the
first exec of a fresh temp executable, which fakes deploy-lib test timeouts
(memory `macos-fresh-exec-stall-breaks-stub-tests`). Dependabot #30 (quinn-proto)
is a lockfile-only bump, not reachable from our binaries.

## Loop-able now (`ready-for-agent`)

These are the ones the scratch-loop can pick up without a human first.

**Filed 2026-11-14 (Maz: "include the github dependabot items"):**

- `dependabot-alerts-2026-11/01` — 48 open Dependabot alerts on 11 packages in 5 lockfiles;
  ~~three serial lockfile-only units (resolver npm, `Cargo.lock` rustls, three `uv.lock` files).~~
  Landed 2026-11-14 (all three units). Pushed and deployed to the Pi and the Studio 2026-11-15:
  48 alerts → 17, all `filelock` on turn_audit's Python 3.10 lock branch. Floor raised to
  Python 3.11 and re-locked 2026-11-15 (Maz). **Done 2026-11-15: 0 alerts open.**

**Triage Q&A 2026-09-23 (Maz) — newly ready-for-agent:**

- `librespot-connect-session-drift/01` — ~~auto-resume after a driftwatch restart: driftwatch
  POSTs `{"event":"restarted"}` to the orchestrator's `/spotify/event`; orchestrator transfers
  back with `play:true` if Spotify was playing ≤2 min before. ADDED requirement on
  `spotify-connect-drift-recovery` (`/opsx:propose` first).~~
  (code landed 2026-09-27, deployed, OpenSpec change archived 2026-09-28; guard leg observed 09-28
  09:38 (`skipped_guard`/`provider_not_spotify`); resume leg awaits a drift mid-listen)
- `whatsapp-bridge-stability/03` — ~~"needs re-pairing" reply on a *failed WhatsApp action*
  (not unprompted); paired-check script writes an `unpaired` sentinel the orchestrator reads.~~
  (code landed 2026-09-23, deployed 09-27 with the state mount verified, OpenSpec change archived
  2026-09-28; live re-pair validation needs a real logout)
- `timer-improvements/06` — ~~starting a timer silences a ringing chime~~ (landed 2026-09-23); fix the stale
  "`i-didnt-catch-that` is unused" notes (the satellite DOES play it — keep the bake).

Also closed that day: `voice-turn-mixup/02` residual 1 (wontfix), `bbc-vpn-uk-exit-blocked/03`
(follow-on 2 wontfix, archived). Back to needs-info: `voice-turn-mixup/04` (the
`selectionunavailable` fallback was already immediate — the ~10 s is elsewhere). New:
`health-hangs-during-vpn-readiness-timeout/01` (needs-info). 24 done files archived to
`archive/<slug>/` (search-improvements to its own `archive/`).

**Batch-decided 2026-09-22 (Maz, five questions) — suggested order:**

1. `voice-turn-mixup/04` — last-known-good live stream URL cache per station in the
   resolver; serve it on a MediaSelector miss, refresh on success, count hits in a span attr.
2. `voice-turn-mixup/02` residual 1 — satellite boop-tail suppression in `boop_then_listen`
   (`satellite/src/windows.py`); residual 2 (dashboard) stays human.
3. ~~`bbc-vpn-uk-exit-blocked/03` follow-on 2 — **measurement only** (Loki via the Pi:
   on-demand turns inside `degraded` windows, 60 d); report, then `ready-for-human`.~~ measured 2026-09-22
4. ~~`satellite-post-wake-endpointing/01` — corpus sweep of window-1 `RADIOBOX_VAD_NO_SPEECH_MS`
   at 500/800/1200 on the NAS clip corpus; report the table, Maz picks the value.~~ blocked 2026-09-22 (clips end at the bail; needs-info); code landed 2026-11-11 (800 ms + clip tail; Pi deploy outstanding)
5. ~~`architecture-debt-survey/05` — greenlit: extract a pure `TurnDecision` from
   `post_listen`, one seam per commit, `tests/http_listen*.rs` untouched as the oracle.~~
   done 2026-09-27 (4 seams, archived). 08 and 09 followed the same shape via two
   Workflow runs and are done + archived 2026-09-28; 11's free parts done; 07 unit 0 done.
   Nothing `ready-for-agent` remains in the survey until the 07 ADR is reviewed.

**Earlier list (all landed):**
**Twelve as of 2026-09-13** (triage sweep that day, plus four hoisted when the last
five OpenSpec changes were archived that evening; `needs-triage` is empty):

- ~~`inference-liveness-probes/01`, `02`, `04`~~ — **all landed 2026-09-20**: `01` rule provisioned
  (`ranker-probe-degraded.yml`, clears 20 min after the last degraded probe — no
  healthy `info!` line exists yet; live proof owed → `ready-for-human`); `02` done
  (health-check.sh + verify wait/assert, last in the role); `04` done. Spec deltas
  in `openspec/changes/degradation-alerts/` (archive owed).
- ~~`resolver-tier2-span-missing-when-browser-not-ready/01`~~ — **done 2026-09-20**; `02` (search path, zero spans) **also done 2026-09-20**. Was: a not-ready browser
  throws before the `resolver.tier2` span opens, so the turn's span stream just
  stops; open the span first, keep the 503. Hoisted from the archived
  `brand-episode-play-resolution` (its 3b.7).
- ~~`architecture-debt-survey/03` — migrate the seven remaining scoped skills onto
  the `skills::scoped_extract` helper that `bbc-episode-stepping` landed
  (one skill per commit; keep the per-skill divergences).~~ done 2026-09-21, archived.
- ~~`bbc-vpn-uk-exit-blocked/02`~~ — **shipped 2026-09-20** (`vpn-geo-blocked.yml`: impact
  + proactive rules; resolver `vpn readiness` line every 60 s) → `ready-for-human`
  for the live proof. Delivery is still Grafana alert state (no contact point).
- `bbc-vpn-uk-exit-blocked/03` — **re-triaged 2026-09-20 → `ready-for-human`**: follow-on 1
  (degraded rewind) needs a decision on threading `feed` through the auto-swap and
  watchdog-respawn paths the issue itself calls riskier; follow-on 2 needs a
  catalog-miss-while-degraded frequency measurement before investing.
- ~~`resolver-zone-state-unmounted/01`~~ — **landed 2026-09-20**, live check after next Pi deploy. Was: mount the existing
  `radiobox-zone-state.volume` in the resolver Quadlet template (decision
  recorded in the file; non-structural).
- ~~`span-archive-resolver-rows-lack-ts/01`~~ — **done 2026-09-20** (needs a resolver image deploy). Was: emit `ts` on the resolver's
  pino span path; every resolver row in the NAS archive lacks it today.
- ~~`verify-pi-wipes-onbox-journal/01`~~ — **done 2026-09-20** (cursor in all five scripts,
  `verify-pi` help says INVASIVE); Probe J / fixture-probe opt-in gating stays a human decision.
- ~~`vm-test-suite-gaps/01`~~ — **done 2026-09-20** (VM_HOST preflight, positive controls on
  Probes I/Z3, ASR skip in all four e2e scripts);
  `03` (filed 2026-09-20, needs-info): PipeWire engine wedge reds Z7/ZW6 — restart fixes it.
- ~~`courtesy-phrase-turns/01`~~ — **done 2026-09-20** (silent `courtesy` pre-claim; spec deltas
  in `openspec/changes/courtesy-phrase-turns/`, archive owed; "thank you, jarvis" on the
  wakeword source is still swallowed by the wake-only strip — human call).
- ~~`scratch-loop-misgraded-minors/01`~~ — **code landed 2026-10-03** (A/B/C done; Pi single-line `warmup.ended` check owed after next deploy). Was: **filed 2026-10-01** (retro of run
  `wf_6a0ee820-7d0`): three spec/decision gaps that shipped as dropped critic
  minors. A: `wake.dispatch` `ok` on non-2xx; B: warm-up stderr on rc=0, plus
  single-line tails; C: the resolver turn-header guard enumerates `resolve/*.rs`.
  Independent; each is a few lines plus a test.
- `wake-false-activation-reduction/03` — verifier training, unblocked by the
  2 s-preroll corpus (replays at 100 %); exclude the 9 human-queue clips.
  **Not loop-able as-is** (needs the NAS corpus mounted, a training run, and a
  human ship decision) — run it as a supervised session, not from the loop.

## Waiting on a human decision (`ready-for-human` / `needs-info`)

Not loop-able — each needs a judgement, hardware, or data that does not exist
yet. The ones worth deciding first, because a one-line answer unblocks work:

- `gemini-web-query-skill/` — **proposal review (2026-11-15)**: web-grounded answers ("when does
  Migros close today?") via the Gemini API with Google Search grounding — the first cloud
  dependency and first transcript to leave the LAN. Decided 2026-11-11 (all six as recommended);
  the proposal is `openspec/changes/web-query-skill/` with three open questions in `design.md`.
  **Provider reopened 2026-11-15 (Maz):** Claude is a candidate too (plan API credits), and Maz wants
  the biggest model the latency allows. Eval designed in `02-provider-eval.md`; it needs two API
  keys, the home town and a look at the question list from Maz. The proposal review waits for it.
- `a10-silent-line-in/01` — **needs-triage (filed 2026-09-28)**: two faults in one
  test. (1) A10 line-in stage dead while mpv/sink-monitor/XVF PCM/A10 API/mic all said
  sound; A10 power cycle alone fixed it — decide: accept-and-record the recipe or hunt an
  API field that sees the analog input stage (`getPlayerStatus` `status play` is NOT it).
  (2) XVF3800 USB re-enumeration storm → ~3 min wake outage; D4 self-heal fired; the
  satellite's hang-until-health-kill + the engine's 10 s SIGKILL stop are the gaps, and a
  cable/port swap is the cheap hardware check — recorded on
  `xvf-udev-self-heal-producer-resync/README.md` (ready-for-human).
- ~~`aggregator-cold-prefill-deadline/01`~~ — **done 2026-09-20**: on the Pi since
  the 09-19 deploy, 0 `ollama_unreachable` in Loki, aggregator turns ~1 s.
- `wake-false-activation-reduction/01` — **decided + deployed 2026-09-20**: VAD 0.5 live; one confirmation week owed. Was: ship `RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD=0.5`?
  The 2026-08-30 sweep picked it (−59 % false wakes, 2.2 % true loss); the knob
  is still OFF in prod. One `group_vars` line + Pi deploy.
- `a10-eq-rearm-after-power-cycle/` — **signal landed 2026-09-20** (`/health.a10` + one throttled WARN;
  spec delta `openspec/changes/a10-reachability-signal/`); live proof owed → `ready-for-human`. Was: build the "A10 unreachable for N plays"
  WARN or drop it. Recommend build: the A10 went off-network again 2026-09-12
  and nothing surfaced. Yes → `ready-for-agent` as written.
- `jj-ansible-deploy-compat/01` — **decided 2026-09-20 (both), now `ready-for-agent`.** Was: commit the Cargo lockfiles + `npm ci` in the
  resolver image build, so the CLAUDE.md hotfix-workspace recipe actually works.
- ~~`list-turn-outlives-listen-watchdog/01`~~ — **done 2026-09-13**: the watchdog
  now defers to a still-resolving turn / live follow-up window instead of
  reaping it; spoken list titles bounded. Residual: list TTS still ~9.9 s on the
  VM's Piper (see file). Needs the next Pi deploy.
- `vm-test-suite-gaps/02` — `needs-info`: a VM leg left `wakeword.env` in
  fixture mode, so the next `test-vm` fails ZW2/ZW3/ZW5 for a reason unrelated
  to the code; three scripts share one `/tmp` backup path. Restore = `make deploy-vm`.
- `inference-liveness-probes/03` — one shared tool-call probe vs one per LLM
  call shape (scoped extraction, picker). Recommend one shared probe extending
  `ranker_probe.rs`.
- ~~`search-improvements/15`~~ — **done 2026-09-20**: zero-title-similarity refusal on the legacy
  `/resolve {kind:audio,name}` path (the integration flake); candidates path untouched.
- `resolver-zone-state-unmounted` is decided; `mcp-tool-handler-parity/01`
  (option 1 vs 2) and `bbc-search-endpoint-missing/01` (repoint / build /
  retire — zero prod uses in 30 d) are the two remaining small design calls.
- ~~Three **recommend close** files~~ — **closed + archived 2026-09-20**:
  `openwakeword-late-fire-tuning/` (wontfix), `picker-classifier-corpus-growth/`
  (done), `listen-text-input-and-asr-placement/` (wontfix).
- `search-improvements/04-spotify-side.md` — gated on **Gate 1**, one
  activations pull off the live host. Settles A's thresholds and C's premise
  together; pull once, resolve both.
- `search-improvements/11-bbc-intent-live-radio-misfire.md` — **re-decision
  needed.** Its recorded fix was found unimplementable 2026-08-02 (both station
  vocabularies are already anchored closed sets), so the choice is layer 1
  (prompt) vs a deterministic pre-claim vs layer 3.
- `voice-help/03`, `04` — unblocked since 2026-07-27; go/no-go on promotion.
- `voice-turn-mixup/04` — `selectionunavailable` is daily-ish for Radio 4 FM
  around 05:00 UTC (19 in 30 d); pick a mitigation.
- `librespot-connect-session-drift/01` — is "resume after an autonomous
  restart" a new requirement on `spotify-connect-drift-recovery` or a change?
- `architecture-debt-survey/04`, `06`, `10` — refactor programmes still parked, re-verified
  2026-09-27 (all valid, three grew); 04 + 06 want one joint go/no-go, 10 is on-touch with
  `wake-warmup-boop-race/02` as the trigger. `07` — design decided, ADR draft + placements
  scout owed before unit 1. `11` — §2 verification-surface consolidation is a design call.
  `09` residual — confidence 0.72 vs 0.5 and VAD 0.5 vs 0.0 layer divergence, one-file decision.
- `satellite-post-wake-endpointing/01` — 33 vad-bail turns/month; pick the
  window-1 no-speech grace via a corpus sweep (filed 2026-09-20).
- `turn-audit-orchestrator-join-gap/01` — `needs-info`: 165 turns with no
  orchestrator span; query written, run it from the NAS (filed 2026-09-20).
- `m5-ultra-studio-upgrade/01` — planning note for the October machine; its
  hardware-independent items were hoisted 2026-09-20.
- ~~`corpus-replay-per-quant-ci-gating/` — deferred, runner capacity.~~ unit 1 landed 2026-11-13; unit 2 landed 2026-11-14 (human deploy/import/fire-drill steps outstanding).
- `dev-vm-tmp-perms-regress-on-boot/` — `/tmp` flips back to 0755 at runtime;
  boot mechanisms all say 1777; next step is an audit watch, not a guess.

## Awaiting validation on the box

Code shipped and confirmed *deployed*, but nobody has stood at the mic and
confirmed the symptom is gone. **Mostly cleared 2026-09-13** — the sweep
closed what Loki, the NAS archive, the Pi's `/health` and Gmail could answer
(after-boop timeouts, wake-only strips, re-prompts, orchestrator archive rows,
whatsapp webhook noise, the Nord ticket, Piper's playback bound). What's left
genuinely needs an event that hasn't happened:

- `whatsapp-bridge-stability/01`, `02` — need a real logout; none in 90 days.
- `spotify-refresh-token-revoked/01` — needs a captured recurrence; none in 60.
- `librespot-connect-session-drift/README.md` — needs the next natural drift
  to fire signature C end-to-end.

## Long-running programmes

- `search-improvements/` — the big one; has its own `README.md` with the state
  of play, the decision log (D1–D14) and a forwarding map. **Read that first.**
- `self-healing-unattended-operation/` — epic, partly shipped
- `voice-help/`, `timer-improvements/`,
  `whatsapp-bridge-stability/`, `wake-false-activation-reduction/`,
  `bbc-vpn-uk-exit-blocked/` — each has a README staging its issues in
  dependency order, and **that order beats smallest-first**
- `architecture-debt-survey/` — `SURVEY.md` is the index; 01/02/03/05/08/09/12 done
  (03/05/08/09 files archived under `archive/architecture-debt-survey/`)

## `archive/`

Closed work, kept for history. A directory moves here when every issue in it is
closed; if one residual remains, the residual is hoisted into a live directory
*first* so archiving cannot bury it (done 2026-08-02 for
`xvf3800-pcm-resets-on-usb-enum` → `volume-set-perceptual-feel/02`; 2026-09-13
for `span-archive-missing-orchestrator-spans` → `span-archive-resolver-rows-lack-ts/`
and `bbc-episode-navigation` → `follow-up-window-real-command-discarded/`).

Archived 2026-09-21: `courtesy-wake-only-strip`, `verify-pi-invasive-probes` (both done that
morning, on the Pi), `list-turn-outlives-listen-watchdog` (done 2026-09-13, now on the Pi; its
conditional residual — list TTS near the 10 s budget on slow Piper — stays in the file),
`weather-icon-ch2-horizon-null` (done, deployed 2026-09-19) and `voice-reliability/` (all six
landed 2026-07-25, deployed + reconciled 2026-08-02, all seven OpenSpec changes archived, no
re-reports in seven weeks).

Archived 2026-09-20: `openwakeword-late-fire-tuning`, `picker-classifier-corpus-growth`,
`listen-text-input-and-asr-placement` (all three were 2026-09-13 recommend-closes).

Archived 2026-09-20 (evening): `courtesy-phrase-turns`, `resolver-tier2-span-missing-when-browser-not-ready`,
`span-archive-resolver-rows-lack-ts`, `aggregator-cold-prefill-deadline` (all done + spec-archived),
and `verify-pi-wipes-onbox-journal` (vacuum fixed; its residual — gating Probe J / the fixture
probe behind a flag — hoisted to `verify-pi-invasive-probes/01`, ready-for-human).

Archived 2026-09-13: `turn-audit-nightly-ffmpeg-missing` (fixed, deployed,
backfilled 49/50 nights the same day), `boop-then-nothing-listens`, `wake-warmup-boop-race`,
`span-archive-missing-orchestrator-spans`, `oversized-source-files`,
`resolver-dependabot-highs`, `resolver-contract-fixtures` (CLAUDE.md now links
the archive path), `bbc-episode-navigation`, `clarify-vague-request-ollama-0311`
(wontfix upstream, kept for its A/B method), `vm-piper-speak-hang`.

Code comments that cite a `.scratch/<dir>` path are historical citations and are
deliberately NOT repointed when the directory archives (precedent: the
2026-08-02 archives); live docs and `.scratch/` files are.

Archived files keep their original inbound links from `openspec/changes/archive/`
— those are historical records and are deliberately left unedited. Links from
*live* `.scratch/` files are repointed at the archive path.

## Conventions worth not re-learning

- One issue per directory, files numbered `NN-short-name.md`
- `Status:` near the top; conversation appends under `## Comments`
- A decision recorded in a file **can expire.** Three were found stale on
  2026-08-02 alone, each correct when written and invalidated by a capability
  that landed later. If a decision rests on something being impossible, say
  what would reopen it.
- **"Awaiting validation" is usually answerable from Loki.** The 2026-09-13
  sweep closed nine directories without anyone at the mic, because each file
  had named the log line or span that would prove it. Name that signal when
  filing, and the next sweep can close you too.
- **"Blocked on data" expires too.** Three files sat for months waiting for a
  week of production data that had been in Loki since June. When a file says
  "blocked on N days of X", write the query.
