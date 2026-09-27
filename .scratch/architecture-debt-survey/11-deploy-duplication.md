# Deploy: per-service enumeration in five places, four verification surfaces, duplicated group_vars blocks

Status: ready-for-agent for the free parts (decided 2026-09-27, Maz — §3 group_vars triplicates → all.yml, §4 dead `_lib/remote.py` + `vm/smoke_test.py` deletion, shared e2e preamble lib); §1 quadlet/service_lifecycle loop rewrite DEFERRED until the next service is added; §2 verification consolidation still needs a design call — was: ready-for-human (triaged 2026-09-13)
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
