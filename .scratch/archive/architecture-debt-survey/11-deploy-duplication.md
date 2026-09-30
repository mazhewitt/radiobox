# Deploy: per-service enumeration in five places, four verification surfaces, duplicated group_vars blocks

Status: done 2026-09-30 — Pi deployed by Maz (update-pi, default workspace, clean at cbf6b162) and `make verify-pi` EXIT=0 (ok=80 changed=0 failed=0; read-only confirmed; WhatsApp bridge active, unpaired-WARN skipped) — was: code landed + VM gate green 2026-09-30 (11-B ab62b951, 11-C 8e70a51f, 11-D 3f3f08aa, fixes 0056ad6d + 0213b9a4; `make deploy-vm` EXIT=0, `make test-all` EXIT=0 incl. the verify-vm-full role path); outstanding (Maz): `update-pi` from a clean workspace, then `make verify-pi` (read-only) on the Pi; archive OpenSpec change `remove-lima-provider` — was: code landed 2026-09-29 (11-D Lima provider path removed — all units 11-B/11-C/11-D landed), make deploy-vm + make test-all (plus the owed 11-C make verify-vm / verify-vm-full and Pi make verify-pi after the next update-pi) outstanding (human) — was: code landed 2026-09-29 (11-C verify state/behaviour split + ⚑1b invasive gating), make deploy-vm + make verify-vm + make verify-vm-full + make test-all and a Pi make verify-pi after the next update-pi outstanding (human); 11-D still to do — was: code landed 2026-09-29 (11-B verify manifest), make deploy-vm + make verify-vm + make test-all and a Pi verify after update-pi outstanding (human); 11-C, 11-D still to do strictly serial — was: ready-for-agent (decided 2026-09-29, Maz — all 11-A flags resolved, see "2026-09-29 — flag decisions"; units 11-B, 11-C, 11-D strictly serial) — was: ready-for-human (escalated 2026-09-28, scratch-loop: two attempts failed) — was: ready-for-human (measured 2026-09-28; decision owed — see Comments) — was: ready-for-agent for §2 (decided 2026-09-28, Maz — split verification by kind: Ansible role = state checks, verify.sh = behavioural probes, scripts read a group_vars-rendered manifest; units 11-A classify, 11-B manifest, 11-C de-duplicate. §1 still DEFERRED to the next new service) — was: ready-for-human (2026-09-28 — only §2 is open: verification-surface consolidation (verify.sh 1261 L / health-check.sh 736 L / verification role 667 L / `guarded_units` 4th unit list) needs a design call — which surface is canonical and whether the role stops shelling out to verify.sh; §1 quadlet/service_lifecycle loop DEFERRED until the next service is added; free parts DONE 2026-09-27: D1 §3 group_vars 67360fd6, D2 §4 dead libs a68a4b59, D3 `_e2e_lib.sh` 811ce447; gate `make deploy-vm` + `make test-all` EXIT=0 2026-09-27. Small residual from D3: the play/stop and wake e2e trios still share near-identical scenario bodies (stage_fixture / emit_diagnostics / on_exit) — fold on next touch) — was: ready-for-human (follow-on run 2026-09-27 — free parts DONE: D1 §3 group_vars triplicates → all.yml LANDED 67360fd6f3d1 (11 keys moved, 4 triplicates removed, become vars pinned out of all.yml by test, inventory --host diffs empty), D2 §4 dead `_lib/remote.py` + `vm/smoke_test.py` (+ tests) DELETED a68a4b59964f, D3 shared e2e preamble `deploy/satellite/tests/_e2e_lib.sh` sourced by all 15 e2e tests LANDED 811ce447f968; none escalated; gate: make deploy-vm + make test-all EXIT=0 (2nd attempt; the 1st failed at Gathering Facts on a stale /tmp/ansible-facts interpreter cache left by the implementers' `ansible -c local` renders — cache cleared, not a code fault); wakeword.env on the VM matches the S8 after-render byte-for-byte except the PROBE placeholder; §1 quadlet/service_lifecycle loop rewrite DEFERRED until the next service is added; §2 verification consolidation still needs a design call) — was: ready-for-agent for the free parts (decided 2026-09-27, Maz — §3 group_vars triplicates → all.yml, §4 dead `_lib/remote.py` + `vm/smoke_test.py` deletion, shared e2e preamble lib); §1 quadlet/service_lifecycle loop rewrite DEFERRED until the next service is added; §2 verification consolidation still needs a design call — was: ready-for-human (triaged 2026-09-13)
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: medium (adding a service = 5+ edit sites; drift is the failure mode)

## 1. quadlet_install is 24 copy-pasted template tasks + 7 near-identical volume templates

`roles/quadlet_install/tasks/main.yml` (554 lines, 51 tasks): every install
task is the same 9 lines varying only in src/dest/when/notify; handlers are 12
near-identical restart blocks; the seven `.volume.j2` files differ only in
Description/VolumeName. `service_lifecycle` (289 L) and `verification` (622 L)
repeat the same per-service enumeration again — adding a service means editing
five places.
**Direction:** drive installs/handlers from one `radiobox_units` list with
`loop:`.

## 2. Four overlapping verification surfaces

`roles/verification/tasks/main.yml:299` shells out to
`deploy/satellite/verify.sh` (1217 L) and then re-implements ~20 of the same
checks natively; `health-check.sh` (694 L) re-declares the same unit names and
health URLs; `vm/smoke_test.py` is a fourth. (`verify.sh` is a 46-edge graphify
god node.)
**Direction:** one probe implementation (the shell one Ansible already calls);
the role asserts on its output.

## 3. group_vars duplication

`radiobox_lights_zones` (~90 lines, 11 zones incl. two Shelly IPs) is verbatim
in both `pi.yml` and `laptop_vms.yml`, each commenting they must match.
Likewise `bbc_bridge_packages`, `base_packages`, resolver host/port/CDP vars,
gluetun vars — `pi.yml` literally comments "mirror laptop_vms".
**Direction:** move shared blocks to `group_vars/all.yml`; keep only genuine
per-group overrides. (Knob-default layering is tracked in survey issue 09 §3.)

## 4. Two parallel remote-execution libraries + 13 copy-pasted e2e preambles

`deploy/lib/remote.sh` (bash, used by verify/health/13 e2e tests) and
`deploy/_lib/remote.py` (python, used by bootstrap/smoke) each define their own
"which VM target" resolution — they can drift. Every
`deploy/satellite/tests/*.sh` repeats the same 8-line preamble; the play/stop
and wake trios differ mainly in which WAV they push.
**Direction:** remote.sh shells out to the python resolver for target
resolution; a shared `_e2e_lib.sh` turns each scenario into ~30 lines.

## Comments

- 2026-09-28 (scratch-loop escalation): 11-B (group_vars-rendered verification manifest) not implemented; the implementer pushed back on both attempts, and nothing was changed. Reasons: the issue status was already ready-for-human (decision owed). ⚑1 ("Maz needs to confirm this") is unresolved, and 11-B's health-check.sh consumer depends on it. The manifest's contents (URLs and ports) depend on ⚑10, because 8081, 9999 and CDP 9222 have no group_vars. The pipewire/airplay storm-guard coverage and the bbc-netns/driftwatch question depend on ⚑6. The earlier "ready-for-agent" decision was replaced once 11-A landed (040cf479). Needs Maz to confirm ⚑1 and specify the manifest contents (resolve ⚑6/⚑10) before an agent can proceed.

- 2026-09-27 (Claude, re-verification against HEAD 5ccc7d8f; paths are under `deploy/ansible/`): **still valid; one part fixed, one lib is dead, the surfaces grew.**
  - **§1 holds byte-for-byte.** `roles/quadlet_install/tasks/main.yml` 554 L / 51 tasks, 24 `template` tasks of the same 9-11-line shape; 6 `loop:`s exist but all in disable/teardown paths, none for installs; handlers 63 L = 1 reload + 12 identical restart blocks; 7 `.volume.j2` (zone-state changed 09-20, comment only). `service_lifecycle` 289 L / 38 tasks (13 enable, 11 start, 7 wait). `verification/tasks/main.yml` **622 → 667 L**, 54 tasks, and adds a **4th unit list** `guarded_units` (:9-19). No new service since Aug 30, so the five-site cost has not been paid again yet.
  - **§2 holds; every surface grew.** verify.sh 1217 → **1261**, health-check.sh 694 → **736**, role 667. The role still shells out to verify.sh (:299-315) and natively re-implements ~14 of its probes (gluetun/resolver/orch/piper/wakeword active + /health, netns, CDP relay, arecord, /speak). health-check.sh hard-codes 7 unit names (:33-41) and 6 URLs (:49-56) while the role builds URLs from vars. The 09-21 read-only/full split (107998e7) gated J/K/L/ZW6 behind `RADIOBOX_VERIFY_INVASIVE` but removed no duplication. **`vm/smoke_test.py` is effectively dead** — nothing but its own test references it. Cross-surface features still take two edits: the ranker `/health` block went into health-check.sh (+29) and the role (+41), kept in step by `_lib/tests/test_ranker_health_surfaces.py`; the A10 block went into health-check.sh only. **Unit lists already disagree**: `guarded_units` omits pipewire + airplay; health-check.sh omits whatsapp, librespot, chromium, alloy; service_lifecycle enables 13 but not librespot/alloy/spotify-mock.
  - **§3 holds; nothing moved to all.yml.** `radiobox_lights_zones` is semantically identical in pi.yml :148-216 and laptop_vms.yml :111-184 (11 zones, Shelly IPs .197/.38). The two files share 15 keys, 13 with identical values; **`bbc_cdp_port`, `resolver_port`, `resolver_host`, `resolver_storage_state_path` are already in all.yml with the same values, so the group copies are redundant triplicates.** `bbc_bridge_packages`/`base_packages` appear a 3rd time in ci_vms.yml. Comments: pi.yml:73 "mirror laptop_vms", laptop_vms.yml:105 "UTM mirrors the Pi's zone shape" (no literal "must match" — that phrase in all.yml:95 is about the Spotify redirect URI).
  - **§4 changed.** `lib/remote.sh` 181 → **250 L** (gained `guest_answers`, `require_guest_answers`, `asr_reachable`, `remote_asr_url` in 9896e016, 09-20 — shared environment checks for verify.sh, test-all.sh and the e2e tests). **`_lib/remote.py` (207 L) is dead**: only `_lib/tests/test_remote.py` imports it; bootstrap uses `_lib.lima`, smoke_test uses only `RESOLVER_URL`. This was already true on Aug 30. e2e tests **12 → 15** (episode-offer/stepping/topic, 09-11/12); all 15 carry the 11-line preamble; a 10-line ASR-skip block is copied identically into 4 tests; the 3 episode tests + follow-up-clarify each define their own `listen()`, and the 3 episode tests an identical `resolver()` helper.
  - **Fixed since Aug 30:** stale `deploy/satellite/quadlets/` deleted with a tripwire (3ad46761, from survey 02); journal cursor instead of vacuum (251a2161).

- 2026-09-27 (Maz, via Claude): **decisions.**
  - **§1 loop-driven `quadlet_install` / `service_lifecycle` — DEFERRED** until a new service is actually added (no service has been added since Aug 30, so the five-site cost has not recurred). It is a structural role change that needs `make test-from-scratch-deployment` before a Pi deploy; do it when a real addition pays for that run.
  - **§3 group_vars — GO (free).** Move the 13 identical shared keys out of `pi.yml` / `laptop_vms.yml` into `all.yml` (four of them — `bbc_cdp_port`, `resolver_port`, `resolver_host`, `resolver_storage_state_path` — are already there with the same values, so those group copies are simply deleted); `bbc_bridge_packages` / `base_packages` likewise, with `dfu-util` as the one genuine pi override; `radiobox_lights_zones` becomes one block. Value-only group_vars change → `update.yml` re-applies it, no from-scratch run; verify with `ansible-inventory --host radiobox-pi` / `--host radiobox-vm` showing identical resolved values before and after, then `make deploy-vm` + `make verify-vm`.
  - **§4 — GO (free).** Delete `deploy/_lib/remote.py` + `deploy/_lib/tests/test_remote.py` and `deploy/vm/smoke_test.py` + `deploy/vm/tests/test_smoke_test.py` (both verified dead: nothing but their own tests reference them). Add `deploy/satellite/tests/_e2e_lib.sh` holding the 11-line preamble, the 10-line ASR-skip block (copied in 4 tests), and the shared `listen()` / `resolver()` helpers (defined per-file in the 3 episode tests + follow-up-clarify); the 15 tests source it. Behaviour-neutral; each test still runs with `VM_HOST`/`VM_USER` set.
  - **§2 four verification surfaces** — still `ready-for-human`: consolidating onto verify.sh with the role asserting on its output is a design call (which surface survives; whether health-check.sh's ranker/A10 blocks move into probes). Not blocked on anything; just not decided.
  - **09 §3 (the knob layers) was decided GO today** — recorded in SURVEY.md and to be written into 09 when the running workflow finishes.

### 2026-09-27 — D2 landed (§4 part 1: dead remote.py / smoke_test.py deleted)
Deleted deploy/_lib/remote.py, deploy/_lib/tests/test_remote.py, deploy/vm/smoke_test.py, deploy/vm/tests/ (test_smoke_test.py + __init__.py). Dead-proof: rg for `remote\.py|_lib\.remote|from _lib import remote|smoke_test` hit only the files themselves (every other "remote" hit is deploy/lib/remote.sh); no prose hits in TESTING.md / VM-REQUIREMENTS.md / Makefile; none were in the size-gate baseline. ansible-inventory --host radiobox-pi/radiobox-vm identical before/after. deploy/_lib unittests green, update.yml syntax-check green, satellite *.sh bash -n green, size gate green. Mutation check: n/a (pure deletion, no behaviour under test). Nothing deferred.

### 2026-09-27 — D1 landed (§3: shared group_vars live once in all.yml) — retry after critic reject
- **Moved to all.yml once, deleted from pi.yml + laptop_vms.yml:** radiobox_on_demand_ranking, bbc_bridge_packages, base_packages (common 6-item list), resolver_url_for_orchestrator, gluetun_firewall, gluetun_openvpn_config_filename, radiobox_asr_fallback, radiobox_lights_zones (11 zones, verified identical in every value before merging — only comments differed). **Deleted as triplicates** (already in all.yml, same values): bbc_cdp_port, resolver_port, resolver_host, resolver_storage_state_path. Stale comments fixed (pi.yml "mirror laptop_vms", laptop_vms.yml "UTM mirrors the Pi's zone shape" — replaced by one shared-LAN note on the all.yml block).
- **Critic finding addressed: `ansible_become` / `ansible_become_method` stay in pi.yml and laptop_vms.yml.** They are 2 of the 13 identical keys, but group_vars/all reaches the implicit `localhost`, and a `delegate_to: localhost` + `become: false` task would then sudo on the control laptop (critic reproduced `sudo: a password is required`). New guard `deploy/_lib/tests/test_group_vars_layering.py::test_connection_become_vars_never_live_in_all_yml` + a comment on the all.yml block. `ansible-inventory --host localhost` is now also diffed: no `ansible_*` change (it gains only the data-only moved vars; nothing on localhost/Mac Studio plays reads them — they are consumed only by base_packages/env_rendering).
- **base_packages:** Ansible cannot do "all.yml list + one extra" without a second var, so pi.yml keeps the FULL list incl. dfu-util as its override. ci_vms.yml: its bbc_bridge_packages copy was identical → deleted; its base_packages differs (no systemd-resolved) → kept as an override. ci_vms (no hosts; probed via a scratch copy with a `ci-probe` host) would otherwise have inherited ranking "on" + the 11 zones, so ci_vms.yml pins `radiobox_on_demand_ranking: "off"` and `radiobox_lights_zones: []` (= the template defaults it rendered before). It newly resolves gluetun_firewall/asr_fallback/resolver_url (same as template defaults → identical render) and gluetun_openvpn_config_filename (was undefined; group has no hosts and nothing populates it).
- **Before/after proof:** sops decryption worked, so the real inventory was used (no sops-less copy). `diff inv-before.<h>.yml inv-after.<h>.yml` for radiobox-pi, radiobox-vm, radiobox-lima: **empty** (all three).
- **Tests:** new test_group_vars_layering (5) RED first (shared keys not in all.yml, base_packages not in all.yml), then green; test_ansible_sops_setup systemd-resolved check now reads all.yml. Gate: deploy/_lib unittest 258 OK, update.yml --syntax-check OK, satellite *.sh bash -n OK, size gate OK. **Mutation:** appending ansible_become/_method to all.yml → test_connection_become_vars_never_live_in_all_yml RED; re-adding radiobox_asr_fallback to pi.yml → test_shared_keys_are_defined_once RED; both restored, green.
- Value-only group_vars change: update.yml re-applies it, no from-scratch run needed. `make deploy-vm` + `make verify-vm` (per the decision) not run here — owed by the caller. Nothing else deferred.

### 2026-09-27 — D3 landed (§4 part 2: shared deploy/satellite/tests/_e2e_lib.sh)
- **New `deploy/satellite/tests/_e2e_lib.sh`** holds SCRIPT_DIR/SATELLITE_DIR/REPO_ROOT, `source deploy/lib/remote.sh`, the no-target skip (same message, exit 0), `load_vm_target_from_env` + ORCH/SOUNDS defaults, `fail`, `jget`, `e2e_require_asr` (the ASR skip block, same messages, exit 0, ASR_URL/asr_rc still globals), `listen` (all 4 copies were byte-identical: --max-time 90, same form fields), `resolver`, `stop_playback`. All 15 tests source it; each keeps its own `set -euo pipefail`, header, fixture checks and scenario body; `trap stop_playback EXIT` stays per-test.
- **Kept local where the preamble genuinely differs:** 6 tests (idempotency, listen-no-toolcall, the 3 play-stop, wakeword-stop) run fixture checks before `load_vm_target_from_env` (which can `die`) or never load a target at all → they set `_E2E_DEFER_TARGET_LOAD=1` before sourcing and keep their own `load_vm_target_from_env` in its original position. idempotency's `LOG_DIR=$(mktemp -d)` stays before the source line (it ran before the skip). The 4 wake-* tests keep the RADIOBOX_E2E_LIVE_AUDIO gate before sourcing. ORCHESTRATOR_URL/RESOLVER_URL-style per-test vars untouched.
- **Proof (scratch, not committed):** (1) with VM_HOST/VM_USER/VM_INSTANCE_NAME unset, all 15 + the 4 wake-* with LIVE_AUDIO=1: stderr + exit identical before/after (19 captures). (2) stubbed-target harness (PATH stubs for ssh/scp/curl/nc/ansible-playbook/podman/sleep logging argv; HEAD copies in a scratch tree): full command/request sequence + output + exit identical for all 15, both with ASR unreadable and with ASR reachable (only $RANDOM transfer ids normalised). ansible-inventory --host radiobox-pi/radiobox-vm identical.
- **Tests:** `test_env_failure_preflight` guard tests read the per-script ASR block text, so they went red on the move (2 failures) → updated: guard strings asserted in `_e2e_lib.sh`, each ASR-driving script must source the lib and call `e2e_require_asr`, plus a new behavioural check that the lib's `e2e_require_asr` with a failing `run_remote_root` prints the guest-down skip and exits 0. Gate: deploy/_lib 258 OK, update.yml --syntax-check OK, every tests/*.sh bash -n OK, size gate OK. shellcheck not installed.
- **Mutation:** lib `listen` --max-time 90→91 → stub harness DIFFER (4 episode/follow-up logs); lib ASR skip message/rc-2 branch changed → harness DIFFER (3 ASR tests) and `test_remote_asr_url_is_empty…` RED; deleting `e2e_require_asr` from wake-stop-live → `test_every_listen_driving_e2e…` RED; all restored byte-identical (cmp), green.
- **Deferred:** not run against a live VM (per seam rules; next `make test-all` exercises it). The play/stop and wake trios still carry near-identical scenario bodies (stage_fixture/emit_diagnostics/on_exit) — not in this seam's spec.

## 2026-09-28 — §2 decision (Maz): split verification by kind

Trade-off discussed with Maz: Ansible is the right home for declarative state
(reads units/ports/URLs from group_vars, per-check pass/fail inside the deploy
gate) and the wrong home for procedural probes (restart-then-poll, fixture round
trips, audio: these end up as bash in `command:` blocks, cost an SSH round trip
per task, and lose the source-and-stub testability `test_ranker_health_surfaces`
/ `test_a10_health_surfaces` rely on). The shell scripts are right for probes
but hard-code lists that have already drifted.

**Rule: every check has exactly one home, chosen by kind.**
- *Is the box in state X* (unit active, endpoint 200, file/env rendered, netns
  present) → verification role only.
- *Does behaviour Y work* (round trips, restart-and-recover J/K/L/ZW6, `/speak`
  audio, wake fixture) → `verify.sh` only.
- Unit / URL / port lists → one group_vars-driven list, rendered to the target
  as a manifest the scripts read. No hard-coded lists in any script.
- `health-check.sh` stays as the fast deploy-feedback tool (`fusion/deploy.sh:116`)
  but reads the manifest.

Units, strictly serial, one commit each:

### 11-A — classify every check (docs only, no behaviour change)
Table in this file: every check in `roles/verification/tasks/main.yml` (667 L),
`satellite/verify.sh` (1261 L), `satellite/health-check.sh` (736 L) →
kind (state/behaviour) → single home → duplicates to delete. Include the
cross-surface features currently kept in step by tests (ranker `/health` block,
A10 block) and say where each lands. Flag anything that does not classify
cleanly instead of forcing it.

### 11-B — one unit/URL list, rendered as a manifest
- Move the conditional unit list (today `guarded_units`, role `:9-19`: base 7 +
  librespot/spotify-mock/alloy by flag; add pipewire/airplay by
  `pipewire_enabled`) into one var in role defaults or group_vars. Name it so
  §1's future `radiobox_units` loop can reuse it.
- `env_rendering` renders `{{ radiobox_env_dir }}/verify-manifest.env` (units,
  health URLs, ports). `verify.sh` and `health-check.sh` fetch it through
  `deploy/lib/remote.sh` and fail loudly if it is absent — no hard-coded
  fallback list.
- Adding a template task to an existing role: `update.yml` re-applies it, so no
  `test-from-scratch-deployment` unless the render needs a new directory or
  bootstrap-owned permissions (check; escalate if so).
- Tests: extend the existing source-and-stub python tests so each script reads
  its units from a stubbed manifest; a group_vars test that the Pi and VM
  resolve the expected unit lists.

### 11-C — delete the duplicates per the 11-A table
- Remove the role's native re-implementations of behavioural probes and
  `verify.sh`'s re-implementations of state checks.
- `deploy/test-all.sh:226` runs `verify.sh` directly, so after this it would lose
  the state checks: switch the VM gate to `ansible-playbook verify.yml
  -e target=laptop_vms -e verify_invasive=true --limit radiobox-vm` (=
  `make verify-vm-full`), and update `test_verify_invasive_flag.py`
  (`test_vm_gate_runs_verify_sh_invasively`) to match.
- Read-only vs invasive split (107998e7) must survive: bare `verify-pi` /
  `verify-vm` stay read-only.

Gate: `make deploy-vm`, then `make verify-vm`, `make verify-vm-full`,
`make test-all`. Pi: `make verify-pi` (read-only) after Maz's next `update-pi`.

### 2026-09-28 — 11-A measurement (scratch-loop measurement, ok=true)

## 11-A: classification of every check (reconciled from two independent runs)

### Method
This was a read-only, offline static read of the local repo at 7f6a5102. No Pi, NAS, VM or Loki was touched, and nothing was executed against a target.

**Surfaces**
- deploy/ansible/roles/verification/tasks/main.yml: 667 L, 54 tasks. 44 of them are checks; the other 10 are non-checks (:9, :299, :317, :344, :415, :455, :522, :539, :546, :621).
- deploy/satellite/verify.sh: 1261 L, 53 distinct probe IDs.
- deploy/satellite/health-check.sh: 736 L, 7 check functions (:134-512).
- The decision's `satellite/...` paths resolve to deploy/satellite/.

**How the counts and lines were gathered**
- Line counts with `wc -l`.
- Role tasks with `grep -n '^- name:'`.
- Probe IDs by grepping the probe_pass/probe_fail strings.
- Every helper and probe body was read, so each check is classified by what it runs, not by its message.

**Callers**
- Role :299 runs verify.sh from the control machine with VM_PROVIDER=ssh.
- test-all.sh:226 runs verify.sh directly with RADIOBOX_VERIFY_INVASIVE=1.
- fusion/deploy.sh:116 runs health-check.sh.

**Tests that keep the surfaces in step**
- deploy/_lib/tests/test_ranker_health_surfaces.py: behavioural tests on health-check.sh and textual tests on the role.
- deploy/_lib/tests/test_a10_health_surfaces.py: health-check.sh only.
- deploy/_lib/tests/test_verify_invasive_flag.py.

**Classification rule**
- **State** (S): the check asks whether the box is in state X. Examples: unit active, endpoint status or shape, rendered file/env/Quadlet, container config, netns, systemd properties. Home: the verification role.
- **Behaviour** (B): the check asks whether Y works. Examples: round trips, restart-and-recover, /speak, /play, fixtures, synthetic udev events. Home: verify.sh.
- Checks that fit neither kind cleanly carry ⚑ and point to a flag below.
- health-check.sh rows are marked **view**, meaning a report view. The decision keeps that script, so its rows are not deletion candidates (see ⚑1).

Two independent runs produced this. They agreed on every kind and every home. Run A's role task count (51) was wrong and has been corrected to 54 here. Run B's extra findings were verified and are included.

Key: R:n = role line, V-x = verify.sh probe (with line), H = health-check.sh function.

### A. Unit liveness
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| A1 | gluetun active | R:21, V-E:422 (part), H check_gluetun:134 | S | role | active part of V-E |
| A2 | bbc-netns active | R:27 | S | role | none |
| A3 | chromium active | R:33 | S | role | none |
| A4 | resolver active | R:39, V-P2:503, H:255 | S | role | V-P2 |
| A5 | piper active | R:45, V-X:802, H:309 | S | role | V-X |
| A6 | librespot active (flag) | R:53 | S | role | none |
| A7 | spotify-mock active (flag) | R:60 | S | role | none |
| A8 | driftwatch active (flag) | R:70 | S | role | none |
| A9 | wakeword active | R:185 (unconditional), V-ZW2:1030 (only if RADIOBOX_WAKE_ENABLED=true), H:342 | S ⚑7 | role, extended with the enabled gate | V-ZW2 |
| A10 | whatsapp active (retries 6×5s) | R:191 | S | role | none |
| A11 | orchestrator active | R:238, V-S:698, H:166 | S | role | V-S |
| A12 | alloy active (flag) | R:394 | S | role | none |
| A13 | pipewire active (if installed) | H check_pipewire:432 only | S ⚑6 | role (**gap**) | none |
| A14 | airplay active (if installed) | H check_airplay:468 only | S ⚑6 | role (**gap**) | none |

### B. Health endpoints and payload shape
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| B1 | gluetun :9999 health via podman exec | R:244, V-E, H:134 | S | role | health part of V-E. ⚑10: no group_var for 9999 |
| B2 | resolver /health 200 plus shape (running, vpn.connected, browser.running) | R:250 (status only), V-P:497 (shape), H:255 (shape, degraded if VPN or browser down) | S | role; move V-P's shape assert in | V-P |
| B3 | resolver vpn.connected && detected_country=GB | verify.sh:692 `wait_for_resolver_vpn_ready \|\| true`, plus waits before ZW6 | ⚑5 | undecided | not a check today; its result is discarded |
| B4 | orchestrator /health 200 plus shape (orchestrator, ollama, resolver, tts) | R:256, V-T:704 (shape), H:166 | S | role; move T's shape in | shape half of V-T. The LAN half is ⚑3 |
| B5 | orchestrator spotify not degraded (prod) | R:269 | S | role | none |
| B6 | piper /health 200 plus shape (ready, audio_out, model_path, voice) | R:281, V-Z2:834, H:309 | S | role; move Z2's shape in | V-Z2 |
| B7 | whatsapp /api/health, `failed_when: false` | R:291 | ⚑8 | none | delete it, or make it a debug line |
| B8 | spotify-mock /v1/me/player/devices 200 | R:174 | S | role | none |
| B9 | CDP /json/version has Browser + webSocketDebuggerUrl | V-H:454 | S | role (uri on bbc_cdp_port) | V-H. It supersedes the ss grep at R:338 (C5) |
| B10 | wakeword :8081 /health: 503 = stalled; enabled, capture visible, orchestrator reachable | H:342 only | S | role (**gap**) | none. ⚑10: no group_var for 8081 |
| B11 | pipewire graph answers (`podman healthcheck run`) | H:432 only | S ⚑6 | role (**gap**) | none |
| B12 | airplay :8730 /status is valid JSON (Onkyo informational) | H:468 only | S ⚑6 | role (**gap**) | none |
| B13 | resolver GET /state reachable | V-S10:618 | S | role | V-S10 |

### C. Network and namespace topology
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| C1 | bbc netns present, lo + tun0/wg0, bind inode = live gluetun netns | R:321 (bind only), V-D:373 (all three) | S | role; extend R:321 with the interfaces | V-D |
| C2 | chromium NetworkMode = container:gluetun | V-F:438 | S | role | V-F |
| C3 | chromium netns inode = gluetun inode | V-G:446 | S | role | V-G |
| C4 | SOCKS relay on 127.0.0.1:bbc_socks_port | R:332 | S | role | none |
| C5 | CDP relay on 127.0.0.1:bbc_cdp_port (ss) | R:338 | S | role | R:338. It merges into B9, the stronger shape check |
| C6 | resolver NetworkMode = container:gluetun | V-Q:509 | S | role | V-Q |
| C7 | 127.0.0.1:3000 listener | V-R:515 | S | role (implied by B2) | V-R, outright |
| C8 | orchestrator NetworkMode = host | V-U:714 | S | role | V-U |
| C9 | bbc egress UK-eligible (bbc.co.uk/userinfo) | V-A:389 | ⚑2 | verify.sh | none |
| C10 | root netns egress country (ifconfig.co / ipinfo) | V-B:404 | ⚑2 | verify.sh, or delete | fails only if both endpoints are down; asserts no value |
| C11 | bbc netns cannot reach the LAN gateway | V-C:411 | B (negative isolation round trip) | verify.sh | none |
| C12 | CDP not exposed at VM_HOST:9222 (from the laptop) | V-I:464 | ⚑3 | verify.sh | none |
| C13 | piper not exposed at VM_HOST:8091 | V-Z3:840 | ⚑3 | verify.sh | none |
| C14 | orchestrator /health reachable over the LAN at VM_HOST:8080 | V-T (non-loopback half) | ⚑3 | verify.sh | none |

### D. Rendered files, Quadlets, container and systemd config
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| D1 | Quadlet Image= prefix for 6 units | V-M:339 | S | role | V-M |
| D2 | orchestrator Quadlet image prefix | V-V:720 | S | role | V-V (a subset of M) |
| D3 | piper Quadlet Image= exact ref | V-Y:808 | S | role | V-Y (overlaps M) |
| D4 | piper image exists | V-W:796 | S | role | V-W |
| D5 | 6 units resolve to /run/systemd/generator | V-N:345 | S | role | V-N |
| D6–D8 | legacy handwritten units / unprefixed stack / radiobox-vm-service absent | V-O:351, V-O2:357, V-O3:363 | S ⚑9 | retire, or move to the role | V-O, V-O2, V-O3 |
| D9 | gluetun.env kill-switch on | V-E via verify.sh:113 (needs **both** GLUETUN_FIREWALL=on and FIREWALL=on), H:155 (accepts **either**, detail only) | S ⚑4 | role, once one definition is chosen | env part of V-E. Drop E's fallback to A's country result in the role version |
| D10 | gluetun.env HEALTH_RESTART_VPN=off | R:460 | S | role | none |
| D11 | mpv present in the resolver container | V-S7:523 | S | role | V-S7 |
| D12 | resolver Quadlet AddDevice=/dev/snd iff host has /dev/snd | V-S8:529 | S ⚑11 | role | V-S8 |
| D13 | piper Quadlet AddDevice (pipewire, alsa or null) | V-Z1:814 | S ⚑11 | role | V-Z1 |
| D14 | piper.env RADIOBOX_TTS_LISTEN=127.0.0.1:8091 | V-Z4:853 | S | role | V-Z4 |
| D15 | piper.env audio-out matches the detected backend | V-Z5:859 | S ⚑11 | role | V-Z5 |
| D16 | piper container has /dev/snd or the pipewire-socket mount | V-Z6:868 | S | role | V-Z6 |
| D17 | wakeword Quadlet file present | V-ZW1:1024 | S | role (implied by D1/D5) | V-ZW1 |
| D18 | wakeword container sees a capture device | V-ZW3:1040 (all hosts), R:475 (Pi, `arecord -l`), H:342 capture_device_visible | S | role, keeping ZW3's all-host semantics | V-ZW3 and R:475 (merge into one) |
| D19 | wakeword container sees an output device | V-ZW5:1056 | S | role | V-ZW5 |
| D20 | wakeword has the audio GID (Pi) | R:484 | S | role | none |
| D21–D23 | WhatsApp Restart=always / paired-check script / ExecCondition | R:205, R:219, R:231 | S | role | none |
| D24 | reclaim dir exists and is writable | R:145 | S | role | none |
| D25 | wake-clips spool owned by uid 10001 | R:160 | S | role | none |
| D26–D27 | StartLimitIntervalUSec 300s / StartLimitBurst 10 on guarded_units | R:363, R:374 | S ⚑6 | role; the list moves to the 11-B manifest | none |
| D28 | driftwatch WatchdogTimestamp ≤150s | R:89 | S | role | none |
| D29 | driftwatch started after its script/env mtime | R:116 | S | role | none |

### E. Pi audio and XVF3800
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| E1 | host-session PipeWire user units masked | R:556 | S | role | none |
| E2 | no service-user process holds XVF card fds | R:581 | S | role | none |
| E3 | XVF live capture rate is 48000 | V-XVF1:1107 | S | role | V-XVF1 |
| E4a | XVF2 install: udev rule references the replug unit; the oneshot is installed | V-XVF2:1138 (part a) | S | role | part a of XVF2 |
| E4b | XVF2 trigger: synthetic udev add restarts pipewire, which settles active | V-XVF2 (part b) | B ⚑1b | verify.sh | none |
| E5a | XVF3 config: restore unit numid 5/6, out_gain 60, rule fires the unit, entrypoint PCM% agrees with the baseline | V-XVF3:1202 (part a) | S | role, or a render test for the pct↔steps arithmetic | part a of XVF3 |
| E5b | XVF3 trigger: decoy amixer value plus synthetic add, then the level is restored | V-XVF3 (part b) | B ⚑1b | verify.sh | none |
| E6 | no pcm_dmix errors in the piper journal, last 5 min | R:504 | S ⚑12 | role | none |
| E7 | XVF presence detection | R:539 (`lsusb -d 2886:001a`) vs V-XVF1/2/3 (`arecord -l \| grep Array`) | helper ⚑10 | manifest (11-B) | align on one method |

### F. Behavioural probes
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| F1 | POST /resolve live_radio returns tier2 with a UK Akamai URL | V-R2:543 | B | verify.sh | none |
| F2 | master manifest, child manifest and first segment 200 from the bbc netns | V-R3:553 | B | verify.sh | none |
| F3 | POST /play live_radio | V-S9:592 | B ⚑1b | verify.sh | none |
| F4 | pause, then stop, then state is idle | V-S11:625 | B ⚑1b | verify.sh | none |
| F5 | J/K/L: forced gluetun restart, then netns rebinds, CDP recovers, exactly one chromium | V-J/K/L:648-686 (invasive-gated) | B | verify.sh | none |
| F6 | piper /speak smoke | V-Z7:884, R:493 (Pi, POST "verify") | B ⚑1b | verify.sh | R:493 |
| F7 | POST /listening/start returns the pause envelope | V-ZW4:1050 | B ⚑1b | verify.sh | none |
| F8 | fixture wake round trip to resolver "playing" | V-ZW6:1069 (invasive-gated) | B | verify.sh | none |
| F9 | Lima guest ALSA (P0) / throwaway debian container apt-installs alsa-utils (P1) | V-P0:478, V-P1:486 (VM_PROVIDER=lima only) | S/B ⚑9 | delete if Lima is dead | P0, P1, and the Lima skip branches in I, T, Z3 and J/K/L |

### G. Log shipping and observability
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| G1 | Loki /ready from the host | R:401 | S (remote dependency) | role | none |
| G2 | a recent orchestrator line is queryable in Loki | R:421 | B ⚑13 | role, as an explicit exception (proposed) | none |
| G3 | span/v1 lines are queryable in Loki | R:438 | B ⚑13 | role, as an explicit exception (proposed) | none |
| G4 | the orchestrator journal has span/v1 lines (Pi) | R:513 | S ⚑12 | role | none; overlaps G3 on the Pi |

### H. Cross-surface blocks pinned by tests
| # | Check | Where today | Kind | Home | Delete in 11-C |
|---|---|---|---|---|---|
| H1 | ranker `ranker.status` | R:645 waits for it to leave "unknown", then R:656 asserts "ok" as the hard gate and the last task. H:197-248 reports degraded as WARN (exit 1, never failed); unknown is healthy | S ⚑1 | role is the gate; H is a non-gating view | none. The severities differ on purpose: gate vs display. test_ranker_health_surfaces.py covers both |
| H2 | A10 `a10.reachable` | H:210-247 only. Annotates the message and never changes status | S ⚑1 | health-check.sh only. It must never gate the role | none. test_a10_health_surfaces.py stays |
| H3 | resolver reachable as the orchestrator reports it | H:225 (degraded) | S | view (the role covers it directly through B2) | none |

### Net changes for 11-C
**verify.sh loses these state probes.**
- Deleted outright as plain duplicates: P2, S, X, ZW2, R, V.
- Moved into the role and then deleted from verify.sh: M, N, D, E (active, health and env parts), F, G, H, P (shape), Q, S7, S8, S10, T (shape half), U, W, Y, Z1, Z2, Z4, Z5, Z6, ZW1, ZW3, ZW5, XVF1, XVF2(a), XVF3(a).
- Retired pending confirmation: O, O2, O3 (legacy migration guards) and P0, P1 plus the Lima skip branches (Lima path).

**verify.sh keeps the behaviour probes.** These are A, B (or delete it), C, I, Z3, the LAN half of T, R2, R3, S9, S11, J/K/L, Z7, ZW4, ZW6, XVF2(b) and XVF3(b).

**The role loses three tasks.**
- R:493, the Pi /speak check. It is behaviour, and V-Z7 is the one kept.
- R:338, the CDP ss grep. It is replaced by the V-H JSON shape check on bbc_cdp_port.
- R:475. It is replaced by ZW3's all-host semantics.

It keeps R:299, its call into verify.sh.

**The role gains checks.**
- pipewire and airplay active plus health, under their enable flags.
- wakeword :8081 /health.
- The shape asserts from V-P, V-T and V-Z2.
- The netns interface list from V-D.
- The kill-switch env check, once one definition is chosen.

**Cross-surface blocks.** The ranker block stays split: the role gates and health-check.sh warns. A10 stays in health-check.sh only.

### Flags (need a call or a deliberate 11-C decision)
1. **health-check.sh is a third home that the rule does not name.** The script is kept, and all 7 of its checks are state checks that the role owns or should own. The proposed reading is that health-check.sh is a non-gating report view that reads the 11-B manifest. On that reading it is exempt from "delete duplicates", but it may hold no check the role lacks except informational ones (A10). **Maz needs to confirm this.**

   **1b. Probes with side effects that bypass the invasive gate.** Only J/K/L (verify.sh:649) and ZW6 (:1070) check RADIOBOX_VERIFY_INVASIVE. The following run on every bare `make verify-pi`, which contradicts the 107998e7 claim that bare verify-pi is read-only:
   - S9 starts Radio 4.
   - S11 stops playback.
   - ZW4 pauses or ducks playback.
   - Z7 speaks aloud, and so does role R:493.
   - XVF2(b) restarts radiobox-pipewire through a synthetic udev event.
   - XVF3(b) writes a decoy mixer level.

   11-C should gate these or accept them explicitly.
2. **Egress probes depend on the outside world (A, B).** They ask a state question, but the answer comes from third-party round trips and can flip with no deploy change, for example when Nord re-scores an IP. They are placed in verify.sh. B asserts no value, so it can be deleted.
3. **Checks placed by vantage, not kind (I, Z3, the LAN half of T).** They must run from the control machine against VM_HOST. Moving them to the role would need `delegate_to: localhost`. They also include a positive-control step.
4. **The kill-switch definitions disagree.** verify.sh:113 requires GLUETUN_FIREWALL=on **and** FIREWALL=on. health-check.sh:155 accepts **either**. Pick one definition before de-duplicating. Probe E's fallback to Probe A's GB result couples a state check to an external probe, so drop the fallback in the role version.
5. **A discarded wait.** At verify.sh:692, `wait_for_resolver_vpn_ready || true` asserts nothing, so vpn.connected && GB is not a gate anywhere. Decide whether the role should assert it.
6. **Coverage gaps and an incomplete guarded_units.** The role never checks pipewire or airplay; only health-check.sh does. `guarded_units` (R:9-19) leaves out pipewire, airplay, bbc-netns and driftwatch, even though 11-B says to add pipewire and airplay under their flags.
7. **The wakeword "active" condition drifts across surfaces.** The role asserts it unconditionally. ZW2 asserts it only when RADIOBOX_WAKE_ENABLED=true. health-check.sh reports "disabled" as degraded.
8. **R:291 is a no-op.** It has `failed_when: false` and registers nothing, so it can never fail.
9. **Legacy and Lima-only probes.** O, O2 and O3 are one-time migration guards. P0, P1 and the Lima skip branches only run under VM_PROVIDER=lima. Lima is still wired into hosts.yml:13 (radiobox-lima), deploy/lib/remote.sh:58-78 and test-from-scratch.sh:148 (bootstrap_lima_vm.py). Confirm Lima is dead before deleting these rather than moving them.
10. **Gaps in the 11-B manifest inputs.**
    - The wakeword health port 8081 and the gluetun health port 9999 have no group_var; both are literals.
    - The XVF is detected two different ways: lsusb in the role, `arecord | grep Array` in verify.sh.
    - The CDP port is hard-coded to 9222 in verify.sh, while the role uses bbc_cdp_port.
11. **Some expected values come from runtime detection, not vars (S8, Z1, Z5).** verify.sh infers the expected audio config by probing /dev/snd and the pipewire unit. A role version driven by vars would change the semantics.
12. **Windowed journal scans (R:504, R:513).** They are classified as state, but depend on timing: a 5-minute window for R:504, and the last 2000 lines for R:513.
13. **Loki round trips (R:421, R:438).** By kind they are behaviour, but they are var-driven (loki_endpoint) and Pi-only. Keep them in the role as a named exception, or put loki_endpoint in the 11-B manifest and move them.

### Caveats
- This is a static read of HEAD 7f6a5102. Nothing was executed, so which paths are live or dead on the Pi and VM (Lima, O/O2/O3) is unconfirmed.
- Line numbers will shift once 11-B or 11-C edits the files.
- The "Home" column assumes ⚑1's reading, that health-check.sh is a non-gating view. If Maz reads the rule differently, the H rows become deletions or re-sources.
- Verified counts: 54 role tasks (44 checks + 10 non-checks), 53 verify.sh probe IDs, 7 health-check.sh functions.
- Probes that make several assertions (E, T, XVF2, XVF3) are split into state and behaviour rows.
- Out of scope, noticed in passing: `spotify_mock_port` is defined in both all.yml:83 and laptop_vms.yml:61.
- Nothing was written into the repo. This report is for pasting under "### 11-A" in .scratch/archive/architecture-debt-survey/11-deploy-duplication.md.

Discrepancies: The two runs agree on the substance. Both read the same three surfaces at 7f6a5102 (role 667 L, verify.sh 1261 L, health-check.sh 736 L). For every check they assign the same kind and the same single home, and their deletion sets for 11-C are the same apart from wording. The only disagreement on counts, plus a few omissions, came from Run A. I re-ran the decisive queries myself.

1. **Role task count: Run A was wrong.** Run A said "51 role tasks, of which 7 are non-checks". `grep -c -- '^- name:'` on deploy/ansible/roles/verification/tasks/main.yml returns **54**. Ten of those are non-checks:
   - set_fact :9
   - the verify.sh bridge :299
   - debug/summary tasks :317, :344, :455, :522, :621
   - the epoch capture :415
   - lsusb XVF detect :539
   - UID lookup :546

   That leaves **44 check tasks**, including the no-op :291. Run B's R0 to R53 listing (54 rows) is correct.

2. **verify.sh probe count.** Run A said "about 55". The exact number is **53** distinct probe IDs (A through ZW6, taken from the probe_pass/probe_fail strings). Run B listed all 53 without stating a total.

3. **Ungated side-effect probes: Run A's list was incomplete.** Run A's F4 left out Z7 and role :493. Both POST /speak (spoken aloud on the Pi). `grep RADIOBOX_VERIFY_INVASIVE` shows that only J/K/L (:649) and ZW6 (:1070) are gated. So S9, S11, ZW4, Z7, XVF2(b) and XVF3(b), plus role :493, all run on a bare verify-pi. Run B was right.

4. **guarded_units: Run A was incomplete.** The list at role :9-19 leaves out pipewire, airplay, bbc-netns and driftwatch. Run A named only pipewire and airplay; Run B named all four.

5. **Only Run B found these, and I confirmed them:**
   - No group_var exists for the wakeword health port 8081 or the gluetun health port 9999.
   - The role detects the XVF with `lsusb -d 2886:001a` (:539), while verify.sh uses `arecord -l | grep Array` (:1107/:1138/:1202).
   - `wait_for_resolver_vpn_ready || true` at verify.sh:692 discards its result.
   - Probe B asserts no value.
   - Probe E falls back to Probe A's country result.
   - S8, Z1 and Z5 derive the expected value from runtime detection, not from vars.

6. **Judgment differences, settled below:**
   - V-R (the :3000 listener). Run A said move it; Run B said delete it. **Delete.** Role :250 already GETs 127.0.0.1:{{resolver_port}}/health, which implies the listener.
   - V-C (bbc netns cannot reach the LAN). Run A flagged it F2; Run B called it behaviour. **Behaviour, kept in verify.sh.** It is a negative-isolation round trip to the LAN gateway, not to a third party, so the home is the same either way.

7. **Confirmed as both runs stated:**
   - Kill-switch drift. verify.sh:113 requires both `GLUETUN_FIREWALL=on` and `FIREWALL=on`, while health-check.sh:155 accepts either.
   - Lima is still wired in: hosts.yml:13 (radiobox-lima), deploy/lib/remote.sh and test-from-scratch.sh:148.

### 2026-09-28 — scratch-loop escalation (repeat dispatch)

The loop dispatched this issue again, and the implementer returned blocked: "This task should not have been dispatched. The issue is escalated and its predecessor, 11-B, is not implemented: nothing in deploy/ references verify-manifest. The computed task's 'ready-for-agent' status is out of date." Nothing was changed; the working tree was already clean. The Status stays ready-for-human (escalated). The loop's queue picker should skip issues whose Status line begins with ready-for-human, even when a later "— was: ready-for-agent" clause appears in it.

## 2026-09-29 — flag decisions (Maz)

Every ⚑ in the 11-A table now has an answer. These override the table's "undecided"/"proposed" cells.

- **⚑1 health-check.sh = non-gating report view.** It never fails a deploy and reads the 11-B manifest (no hard-coded unit or URL lists). Its rows are exempt from 11-C's "delete duplicates", but it may hold no check the role lacks except informational ones (A10, H2). The ranker split (H1: role gates, health-check.sh warns) stays.
- **⚑1b gate all side-effect probes.** S9, S11, ZW4, Z7, XVF2(b) and XVF3(b) go behind `RADIOBOX_VERIFY_INVASIVE=1`, like J/K/L and ZW6. The role's R:493 Pi `/speak` is deleted (11-C already planned that; Z7 is the kept copy). After 11-C, bare `make verify-pi` / `make verify-vm` must be genuinely read-only: no playback start/stop/pause, no speech, no unit restart, no mixer writes. `deploy.sh verify`, `verify-*-full` and the test-all VM gate still run everything. Extend `test_verify_invasive_flag.py` to pin each of these six probes as invasive-only.
- **⚑2** delete egress probe B (asserts nothing). A stays in verify.sh.
- **⚑3** I, Z3 and the LAN half of T stay in verify.sh: they run from the control machine against VM_HOST, so they are placed by vantage point.
- **⚑4 kill-switch = AND.** `GLUETUN_FIREWALL=on` **and** `FIREWALL=on`, as verify.sh:113 gates today. health-check.sh switches to the same definition. The role version drops Probe E's fallback to Probe A's GB result.
- **⚑5 warn only.** Keep `wait_for_resolver_vpn_ready` at verify.sh:692, but print a clear `WARN` naming vpn.connected / detected_country on timeout, never fail. Degraded mode covers a geo-block, and a Nord IP re-score must not fail an otherwise good deploy. The waits before ZW6 stay for sequencing.
- **⚑6 guarded units += pipewire and airplay, both under `pipewire_enabled`** (one flag governs both: `all.yml:228` false, `laptop_vms.yml:76` and `host_vars/radiobox-pi.yml:56` true). bbc-netns and driftwatch stay out. The role gains the A13/A14/B11/B12 active + health checks under the same flag.
- **⚑7** the wakeword-active check is required only when `RADIOBOX_WAKE_ENABLED=true`, on every surface (role gains the enabled gate; health-check.sh reports disabled as informational, not degraded).
- **⚑8** delete R:291.
- **⚑9 Lima is dead: delete all of it** — P0, P1, every Lima skip branch (I, T, Z3, J/K/L), and the one-off legacy migration checks O, O2, O3. The Lima provider plumbing itself (hosts.yml:13 `radiobox-lima`, `deploy/lib/remote.sh:58-78`, `test-from-scratch.sh:148` `bootstrap_lima_vm.py`, `_lib.lima` and its tests) is its own unit, 11-D, so 11-C stays a verification-only change.
- **⚑10 manifest inputs.** New group_vars in `all.yml`: `wakeword_health_port: 8081`, `gluetun_health_port: 9999`; every surface uses them. XVF presence = `lsusb -d 2886:001a` everywhere (verify.sh's `arecord -l | grep Array` goes; put the VID:PID in the manifest). verify.sh uses `bbc_cdp_port`, not a literal 9222.
- **⚑11** S8, Z1, Z5 move to the role but keep today's runtime detection (/dev/snd, pipewire unit presence), so the expected values do not change semantics.
- **⚑12** the windowed journal scans (R:504, R:513) are state and stay in the role.
- **⚑13** the Loki round trips (R:421, R:438) stay in the role as a named, Pi-only exception; `loki_endpoint` does not go in the manifest.

### Unit 11-B manifest contents (resolved)
`{{ radiobox_env_dir }}/verify-manifest.env`: the conditional unit list (base 7 + librespot / spotify-mock / alloy by their flags + pipewire and airplay by `pipewire_enabled`), the health URLs every surface probes, and the ports `resolver_port`, `bbc_cdp_port`, `wakeword_health_port`, `gluetun_health_port`, plus the XVF USB id. Rest of the 11-B spec is unchanged.

### 11-D — remove the Lima provider path
Delete `radiobox-lima` from `inventory/hosts.yml`, the Lima branch of `deploy/lib/remote.sh` (`VM_PROVIDER=lima`), the Lima bootstrap in `test-from-scratch.sh`, `deploy/_lib/lima*` and its tests, and any Makefile targets or docs that only serve Lima. `grep -rni lima` over `deploy/ Makefile docs/ CLAUDE.md` must end empty (archives excepted). Gate: `make test-local`; `make deploy-vm` + `make test-all`. No `test-from-scratch-deployment` needed (no Fusion path changes) — escalate if the grep shows the Fusion bootstrap sharing code with Lima.

### 2026-09-29 — 11-B landed (scratch-loop, opus-implementer + adversarial-critic)

**Done:** fixed the critic finding that verify.sh never read its units. It now takes them from the manifest. This builds on the previous attempt's 11-B work already in the tree (group_vars `radiobox_guarded_units`, rendered `verify-manifest.env.j2`, consumed by the verification role, health-check.sh, remote.sh). Probe N in `deploy/satellite/verify.sh` used to be a fixed six-unit `&&` chain. It is now `manifest_units_generator_visible`, which loops over `VERIFY_UNITS`, fails on the first unit that is not Quadlet-generated, and prints the unit list in its pass and fail messages. Every guarded unit (whatsapp, librespot, spotify-mock, alloy, pipewire, airplay) is a `.container` Quadlet installed under the same flag that adds it to the list (quadlet_install/tasks/main.yml:327/331, 383, 451/455, 463/467, 525/529).

**Files:** deploy/_lib/tests/test_ansible_sops_setup.py, deploy/_lib/tests/test_verify_manifest.py (new), deploy/ansible/inventory/group_vars/all.yml, deploy/ansible/roles/env_rendering/{tasks/main.yml,templates/verify-manifest.env.j2}, deploy/ansible/roles/verification/tasks/main.yml, deploy/ansible/roles/xvf3800_init/defaults/main.yml, deploy/lib/remote.sh, deploy/satellite/{health-check.sh,verify.sh,tests/test_health_check.py}.

**Tests added:** `deploy._lib.tests.test_verify_manifest.VerifyShTests.test_probe_n_checks_exactly_the_manifest_units`, `...test_probe_n_fails_when_any_manifest_unit_is_not_generated`, `...test_probe_n_has_no_hard_coded_unit_list`. RED first (`ValueError: substring not found` plus the literal-list assertion), then GREEN.

**Mutation checks:** all 3 mutations went red (hard-coded list: 2 fail; `|| return 1` changed to `|| true`: 1 fails). Restoring verify.sh made it byte-identical again (`cmp`) and the tests green again (26/26).

**Gate:** `python3 -m unittest discover -s deploy/_lib/tests -t .` exit 0; `make test-local` exit 0.

**Critic findings:** "verify.sh never reads its units" was FIXED, not rebutted (sentinel-manifest test plus a mutation check).

**Deferred / owed by a human:** `make deploy-vm`, then `make verify-vm`, then `make test-all`, and a Pi verify after `update-pi`. Behaviour change to watch in that run: Probe N now also checks whatsapp, pipewire, airplay and the per-host librespot / spotify-mock / alloy units. 11-C and 11-D are not started.

- 2026-09-29 (scratch-loop, opus-implementer + adversarial-critic) — **11-C landed.** Verification split by kind: the Ansible verification role keeps state checks, verify.sh keeps behavioural probes; duplicates removed (role R:493 Pi /speak deleted, Z7 kept). ⚑1b: S9, S11, ZW4, Z7, XVF2(b), XVF3(b) now gated behind `RADIOBOX_VERIFY_INVASIVE=1`, so bare verify-pi/verify-vm is read-only. OpenSpec change `openspec/changes/verify-state-behaviour-split/` (network-isolation requirement "UK-routed via Gluetun" REMOVED, replaced by "judged UK-eligible by BBC" via bbc.co.uk/userinfo `X-Ip_is_uk_combined`/`X-Country`, no root-netns Probe B, no fallback; validates `--strict`). Critic round fixed: S9/S11 printf format corruption (verify.sh:278, :312); invasive test stub now returns healthy per-endpoint bodies and asserts PASS + no FAIL for all six probes; spec delta now covers the Probe B deletion. Files: deploy/satellite/verify.sh, health-check.sh, deploy/ansible/roles/verification/tasks/main.yml, deploy/test-all.sh, deploy/_lib/tests/{test_verify_invasive_flag,test_verify_manifest,test_env_failure_preflight,test_verify_state_behaviour_split}.py. Tests: `test_verify_invasive_flag.py::SideEffectProbeGateTests::test_flag_set_fires_the_side_effect` strengthened; new test_verify_state_behaviour_split.py. Mutation test: 16 mutations all red. Gate: `make test-local` EXIT=0. Critic findings rebutted: none (all three fixed; finding 3 done as REMOVED+ADDED since the validator rejects a MODIFIED that drops scenario names). **Deferred / owed by a human:** `make deploy-vm`, `make verify-vm`, `make verify-vm-full`, `make test-all`, Pi `make verify-pi` after the next update-pi. 11-D not started.
- 2026-09-29 (scratch-loop, opus-implementer + adversarial-critic) — **11-D landed: the Lima provider path is gone.** `grep -rni lima deploy/ Makefile docs/ CLAUDE.md` is empty. Deleted: `deploy/test-from-scratch.sh`, `deploy/_lib/lima.py` + `deploy/_lib/tests/test_lima.py`, `deploy/vm/bootstrap_lima_vm.py` + `deploy/vm/VM-REQUIREMENTS.md` (Lima-only; `deploy/vm/` now empty), `radiobox-lima` from `deploy/ansible/inventory/hosts.yml`. Changed: `deploy/lib/remote.sh` is ssh-only (lima case arm, limactl shell/copy branches, `VM_INSTANCE_NAME` / `RADIOBOX_LIMA_*` fallbacks removed); `verify.sh`, `_e2e_lib.sh`, `health-check.sh` messages and `${VM_HOST}` no longer reference `VM_INSTANCE_NAME`; Makefile `test-from-scratch-deployment` repointed to `$(MAKE) deploy-vm` then `$(MAKE) test-all` with new help text (matches CLAUDE.md); Lima text cleaned from `deploy/TESTING.md`, `deploy/fusion/VM-REQUIREMENTS.md`, `deploy/satellite/README.md`, `README.md`, `TEST_STRATEGY.md`, `design/DESIGN.md` (L104, 286, 287, 513), group_vars comments and `env_rendering`. Spec delta `openspec/changes/remove-lima-provider/` (validates `--strict`): test-harness ADDED "From-scratch target is deploy-vm plus test-all", MODIFIED "Test documentation describes target ownership", REMOVED "From-scratch deployment validation target"; resolver-packaging REMOVED "Guest login user is in the `audio` group on qemu hosts". Tests added in `deploy/_lib/tests/test_test_harness.py`: `test_removed_vm_provider_is_gone_everywhere` (repo-wide case-insensitive scan of deploy/, docs/, Makefile, CLAUDE.md; word built as `"li"+"ma"`), `test_from_scratch_target_is_deploy_vm_then_test_all`, `test_remote_sh_resolves_ssh_when_provider_unset` (sources the real remote.sh; regression guard, green before too); the two tests reading test-from-scratch.sh removed; 11-C guards folded in (`test_lima_skip_branch_is_gone` deleted, `test_no_lima_branches` renamed `test_no_loopback_skip_branches`, keeps the `vm_host_is_loopback` check). Red first (`'test-from-scratch.sh' unexpectedly found in recipe`; 20-file offenders list). Mutation test: 4 mutations all red (incl. `# lima` appended to the Makefile, recipe pointed back at test-from-scratch.sh; Makefile restored, `cmp` byte-identical). `bash -n` clean on remote.sh, verify.sh, health-check.sh, _e2e_lib.sh. Gate: `make test-local` EXIT=0; focused suite 296 tests OK. Critic findings rebutted rather than fixed: process note only — deletions were staged via `git rm` while other edits were unstaged; nothing committed by the implementer (harmless under jj, which snapshots both). **Deferred / owed by a human:** `make deploy-vm` + `make test-all` (static tests cannot see runtime breaks in the VM leg), plus the 11-C VM/Pi verify steps above.

### 2026-09-30 — final gate green, after two fixes the gate found
- The first final gate failed in the verification role's WhatsApp check. Cause: 11-C moved the test-all VM gate from `verify.sh` to the role, and the role required `radiobox-whatsapp` active, but an unpaired bridge is correctly skipped by its ExecCondition (`Result=exec-condition`; the dev VM has been unpaired since 2026-09-23). Fixed 0056ad6d (Maz: warn on the VMs, fail on the Pi): `whatsapp_pairing_required` (all.yml true, Pi true, laptop/ci VMs false); a crashed bridge still fails everywhere.
- `make verify-vm` then failed "Check every guarded unit resolve to Quadlet generator output" with rc 141: `grep -q` under `set -o pipefail` SIGPIPEs the writer when the match is FOUND (reproduced on the VM for pipewire, airplay and resolver; timing-dependent, so it only surfaced once pipewire/airplay joined the guarded units). Fixed 0213b9a4: four tasks drain with `grep ... >/dev/null`; a guard test rejects any pipefail task piping into `grep -q`.
- `make test-all` EXIT=0 2026-09-30 (local leg + VM leg via `verify.yml -e verify_invasive=true`, WhatsApp WARN printed, all guarded units ok, all VM e2e stages passed).

