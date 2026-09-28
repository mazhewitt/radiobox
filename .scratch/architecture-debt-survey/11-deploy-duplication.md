# Deploy: per-service enumeration in five places, four verification surfaces, duplicated group_vars blocks

Status: ready-for-agent for §2 (decided 2026-09-28, Maz — split verification by kind: Ansible role = state checks, verify.sh = behavioural probes, scripts read a group_vars-rendered manifest; units 11-A classify, 11-B manifest, 11-C de-duplicate. §1 still DEFERRED to the next new service) — was: ready-for-human (2026-09-28 — only §2 is open: verification-surface consolidation (verify.sh 1261 L / health-check.sh 736 L / verification role 667 L / `guarded_units` 4th unit list) needs a design call — which surface is canonical and whether the role stops shelling out to verify.sh; §1 quadlet/service_lifecycle loop DEFERRED until the next service is added; free parts DONE 2026-09-27: D1 §3 group_vars 67360fd6, D2 §4 dead libs a68a4b59, D3 `_e2e_lib.sh` 811ce447; gate `make deploy-vm` + `make test-all` EXIT=0 2026-09-27. Small residual from D3: the play/stop and wake e2e trios still share near-identical scenario bodies (stage_fixture / emit_diagnostics / on_exit) — fold on next touch) — was: ready-for-human (follow-on run 2026-09-27 — free parts DONE: D1 §3 group_vars triplicates → all.yml LANDED 67360fd6f3d1 (11 keys moved, 4 triplicates removed, become vars pinned out of all.yml by test, inventory --host diffs empty), D2 §4 dead `_lib/remote.py` + `vm/smoke_test.py` (+ tests) DELETED a68a4b59964f, D3 shared e2e preamble `deploy/satellite/tests/_e2e_lib.sh` sourced by all 15 e2e tests LANDED 811ce447f968; none escalated; gate: make deploy-vm + make test-all EXIT=0 (2nd attempt; the 1st failed at Gathering Facts on a stale /tmp/ansible-facts interpreter cache left by the implementers' `ansible -c local` renders — cache cleared, not a code fault); wakeword.env on the VM matches the S8 after-render byte-for-byte except the PROBE placeholder; §1 quadlet/service_lifecycle loop rewrite DEFERRED until the next service is added; §2 verification consolidation still needs a design call) — was: ready-for-agent for the free parts (decided 2026-09-27, Maz — §3 group_vars triplicates → all.yml, §4 dead `_lib/remote.py` + `vm/smoke_test.py` deletion, shared e2e preamble lib); §1 quadlet/service_lifecycle loop rewrite DEFERRED until the next service is added; §2 verification consolidation still needs a design call — was: ready-for-human (triaged 2026-09-13)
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
