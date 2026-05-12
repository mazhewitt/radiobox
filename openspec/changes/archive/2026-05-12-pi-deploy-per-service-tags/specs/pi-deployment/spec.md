## ADDED Requirements

### Requirement: Image tags are per-service and content-stable

The system SHALL compute a separate revision identifier per service image, derived from the git history of that service's build inputs. A deploy whose source change touches only one service SHALL rebuild and re-transfer only that service's image; the other services' tarballs SHALL remain valid and SHALL be skipped at both the control-machine `creates:` guard and the target-side `copy:` checksum.

Per-service revs SHALL be computed via `git log -1 --format=%h -- <paths...>` (the last commit that touched the service's declared paths) for clean trees, and `<last-commit>-dirty-<epoch>` for trees with uncommitted changes under those paths. Other services SHALL NOT inherit the dirty suffix from an unrelated service's dirty files.

The deploy-time epoch SHALL be evaluated via `lookup('pipe', 'date +%s')` and not via `ansible_date_time.epoch`. The cached fact value violates the invariant that "the same dirty source twice produces two different tags" and is therefore not a usable source for the dirty suffix.

The path map (which files belong to which service's build inputs) SHALL live in `deploy/ansible/roles/image_delivery/vars/main.yml` and SHALL fully cover each service's `podman build` context (Containerfile + source + build-arg-referenced files). Path-map drift SHALL be the only failure mode by which an unchanged-looking image silently masks a real source change; the `verify` role SHALL include an explicit assertion that the locally-tagged image's rev matches `git log -1 -- <paths>` for that service at the current HEAD.

The image-tag layout SHALL remain `<service-prefix>-<rev>` (e.g. `debian-trixie-a1b2c3d`, `v1.0.0-a1b2c3d`). Only the *value* of the rev placeholder changes; tarball filenames under `.cache/radiobox/images/` and `/var/cache/radiobox/images/` retain the same shape. The gluetun special case (`ghcr.io/qdm12/gluetun:vX.Y.Z`) and the whatsapp upstream-bridge pin (`v0.2.0-<bridge-sha>`) SHALL be preserved; only the local-dirty suffix participates in the per-service rev for whatsapp.

The `image_delivery` role SHALL emit an end-of-deploy summary listing each service's resolved tag and whether the tarball was transferred this run (`built`) or already-present on the target (`reused`). The summary runs on the success path; partial-failure diagnostics remain the responsibility of PLAY RECAP and the failed-task output.

#### Scenario: A single-service commit rebuilds only that service

- **GIVEN** the working tree is clean and the previous deploy is on the Pi at SHAs `chromium=A, resolver=A, orchestrator=A, piper=A, wakeword=A, whatsapp=A`
- **WHEN** the next commit modifies only `crates/radiobox-orchestrator/src/main.rs` (giving HEAD a new short SHA `B`)
- **AND** `make deploy-pi` runs
- **THEN** the end-of-deploy summary shows `orchestrator tag=debian-bookworm-B action=built` and the other five services as `action=reused`
- **AND** the Ansible `Copy <service> image archive to target` task is `changed=true` only for orchestrator
- **AND** the PLAY RECAP for the `image_delivery` role shows fewer `changed=` than under the previous monorepo-wide rev scheme

#### Scenario: An idempotent deploy reuses every tarball

- **WHEN** `make deploy-pi` runs twice in succession against an unchanged working tree
- **THEN** the second run shows all six services as `action=reused` in the summary
- **AND** the Ansible PLAY RECAP shows `changed=0` for the `image_delivery` role
- **AND** no `load <service> image` handler fires on the second run

#### Scenario: Per-service dirty isolates the dirty suffix

- **GIVEN** the working tree is dirty only under `satellite/`
- **WHEN** `image_delivery` runs
- **THEN** `wakeword_source_rev` resolves to `<last-commit-touching-satellite>-dirty-<epoch>`
- **AND** the other services' revs are bare short SHAs with no `-dirty-` suffix
- **AND** the next deploy with the same working tree state produces a *different* `wakeword_source_rev` (because epoch advances) and the same revs for the other services

#### Scenario: Cached `ansible_date_time.epoch` does not stale the dirty tag

- **GIVEN** an Ansible fact cache that is less than 1 hour old
- **WHEN** two consecutive dirty deploys run within that hour from the same dirty source content
- **THEN** the two deploys produce two *different* `-dirty-<epoch>` suffixes
- **AND** the second deploy's `creates:` guard correctly invalidates the prior tarball and the new source ships to the target

#### Scenario: First commit on a new service path falls back to HEAD

- **GIVEN** a service's path map points at a directory whose first commit is HEAD itself (newly added in this commit)
- **WHEN** `image_delivery` runs
- **THEN** the service's rev resolves to `git rev-parse --short HEAD` (not empty, not `dirty-only`)
- **AND** the build and tarball name are well-formed

#### Scenario: End-of-deploy summary lists each service's action

- **WHEN** `image_delivery` runs to completion
- **THEN** the play log contains one summary line per service of the form `<service> tag=<resolved-tag> action=<built|reused>`
- **AND** the operator can identify which services were transferred this run from a single block of the log without diffing the full PLAY RECAP
