## Why

Lima sits between `make test-local` and the UTM stage in the layered test pipeline, but it has never caught a bug that local + UTM would not have caught. Its original raison d'être — audio passthrough and BBC browser automation — is already punted to UTM (real audio is "reserved for UTM"; cold Lima trips BBC anti-scrape, so `RADIOBOX_SKIP_BBC_BROWSER_TESTS=1` on Lima). What remains is a slow, every-run gate that mostly proves bootstrap-from-scratch works, plus the iteration-loop knobs (`LIMA_KEEP_INSTANCE`, `LIMA_REBUILD_IMAGES`, `LIMA_VM_MEMORY_GIB`) that exist only because Lima is in the inner loop. Phase 3 container migration is mature enough that we can demote Lima to a single explicit "from scratch" target and let UTM be the canonical regression surface.

## What Changes

- **BREAKING** `make test-all` no longer runs a Lima stage. It becomes `local + UTM` — the pre-merge regression gate against real audio, wake-word, and BBC playback.
- **BREAKING** `make test-iter` and `make test-lima` are removed. Daily inner loop is `make test-local`; integration is `make test-all`.
- New target `make test-from-scratch-deployment` runs Lima disposably with a fresh Debian image, applies `bootstrap.yml`, and verifies the Quadlet stack comes up healthy. Invoked manually when `deploy/ansible/`, Quadlet units, or `bootstrap_lima_vm.py` change.
- Retire iteration knobs: `LIMA_KEEP_INSTANCE`, `LIMA_REBUILD_IMAGES`, `LIMA_VM_MEMORY_GIB`, `LIMA_AUDIO_DEVICE`. The from-scratch target runs once, fresh, null-audio.
- Simplify `bootstrap_lima_vm.py`: drop audio-device passthrough, audio-group provisioning, qemu/vz audio branching. Lima is null-audio only.
- Retire `RADIOBOX_LIMA_SSH_*` env-override indirection in `deploy/deploy-utm.sh`. UTM gets its own first-class inventory entry; the shared inventory is renamed to drop the lima-specific name.
- Update `deploy/TESTING.md` and `TEST_STRATEGY.md` to reflect the two-stage default (local + UTM) and the explicit from-scratch target.
- Resolver Tier 1 RSS live tests (`podcast.integration.test.ts`) move from the Lima stage into the UTM stage (or run wherever `RADIOBOX_LIVE_INTEGRATION=1` is set against a reachable resolver — they need network, not a VM).

## Capabilities

### New Capabilities

- *(none)* — no new user-facing capability; this is a test-harness restructure.

### Modified Capabilities

- `test-harness`: redefine the layered pipeline. `make test-all` becomes local + UTM (Lima removed from default flow). Lima is reframed as a disposable from-scratch deployment validator behind a separate explicit target, exercised only when bootstrap/Quadlet/ansible roles change. Iteration-loop targets and knobs are retired.

## Impact

- **Code/files affected:**
  - `Makefile` — remove `test-iter`, `test-lima`, recompose `test-all`, add `test-from-scratch-deployment`.
  - `deploy/_lib/` test-harness scripts — drop Lima-stage orchestration from `test-all`; carve out a from-scratch entrypoint.
  - `deploy/vm/bootstrap_lima_vm.py` — drop audio passthrough and related provisioning branches.
  - `deploy/deploy-utm.sh` — replace `RADIOBOX_LIMA_SSH_*` env-override with a dedicated UTM inventory.
  - `deploy/ansible/inventory/host_vars/radiobox-lima.yml` (+ `.sops.yml`) — rename to a shared `radiobox-vm.*` (or split into `radiobox-vm` shared + `radiobox-utm`/`radiobox-lima` overrides).
  - `deploy/TESTING.md`, `TEST_STRATEGY.md`, `README.md` — documentation refresh.
  - `openspec/specs/test-harness/spec.md` — requirements rewritten to match the new pipeline shape (delta in this change).
- **Phase context:** Phase 3 (container migration on the VM) — Slices 5 and 6 are complete; the bootstrap/Quadlet surface is stable enough that fresh-bootstrap validation no longer needs to gate every test run.
- **Tier coverage:** unchanged. Tier 1 RSS still runs without VPN; Tier 2/3 still require UK VPN on UTM. The change only moves where each test executes, not what it tests.
- **Developer workflow:** the inner loop becomes faster and quieter (no Lima boot per run). The pre-merge gate becomes more honest (UTM is the source of truth for audio/BBC). Cost: developers must have UTM running with UK VPN before `make test-all` — already the contract for the UTM stage today.
- **Risk:** if a bootstrap/Quadlet regression lands without anyone running `test-from-scratch-deployment`, it can reach UTM where the harness never re-bootstraps. Mitigation: documentation and PR-time checklist for changes touching `deploy/ansible/**`, Quadlet units, or `bootstrap_lima_vm.py`.
