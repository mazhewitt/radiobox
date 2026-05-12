## ADDED Requirements

### Requirement: Image cache on the target is bounded after every successful deploy

The system SHALL bound `/var/cache/radiobox/images/` on every deploy target to at most `radiobox_image_cache_keep` tarballs per service (default 2 — current plus one rollback). Pruning SHALL occur after the new image is verified loaded into Podman for that service, never before. Targets SHALL include the Pi 5 satellite and the UTM dev VM; no host-specific branching SHALL gate the retention behaviour.

Pruning SHALL be ordered explicitly per service: the handler file SHALL declare the `prune <service> tarballs` listeners before the `restart <service>` handler so the end-of-play flush fires them in the order `Load → Prune → Restart`. If `podman load` for a service fails, the corresponding prune listeners SHALL NOT fire, preserving older tarballs as a recovery surface.

The `image_delivery` role SHALL NOT call `meta: flush_handlers` mid-play — restart handlers from `image_delivery` and `quadlet_install` share names, and an early flush would attempt `systemctl restart radiobox-<service>` before `quadlet_install` has installed the unit files. The end-of-play flush is sufficient because `env_rendering`, `quadlet_install`, and `service_lifecycle` produce no disk pressure that would defeat a post-role prune.

The image-tag scheme (`<git-short-sha>` for clean trees, `<git-short-sha>-dirty-<epoch>` for dirty trees) and the per-tag tarball layout under `/var/cache/radiobox/images/` SHALL be unchanged. Only the lifetime of older tarballs changes.

#### Scenario: First deploy after the change drains the backlog

- **GIVEN** the Pi already carries more than 2 historical tarballs per service in `/var/cache/radiobox/images/` from prior dirty-tagged deploys
- **WHEN** `make deploy-pi` completes successfully against a working tree whose `<git-short-sha>-dirty-<epoch>` is new (so every service's `load` handler fires)
- **THEN** `ls /var/cache/radiobox/images/` lists at most 2 tarballs per service
- **AND** the deploy log shows one `prune <service> tarballs` line per service, listing the kept and removed tarballs

#### Scenario: Idempotent deploy does not prune

- **WHEN** `make deploy-pi` runs twice in succession against an unchanged working tree
- **THEN** the second run's PLAY RECAP shows `changed=0` for the `image_delivery` role
- **AND** no `prune <service> tarballs` handler fires on the second run
- **AND** `/var/cache/radiobox/images/` is byte-identical between the two runs

#### Scenario: Load failure preserves rollback tarballs

- **GIVEN** the `load <service> image` handler for some service fails (e.g. tarball corruption, podman daemon transient error)
- **WHEN** the deploy continues through the rest of the `image_delivery` role
- **THEN** the corresponding `prune <service> tarballs` handler does NOT fire for that service
- **AND** the prior tarballs for that service remain in `/var/cache/radiobox/images/` and are loadable
- **AND** prune handlers for unrelated services that loaded successfully still fire

#### Scenario: Recovery after a transient load failure

- **GIVEN** a prior deploy left a service's load failed and its older tarballs intact
- **WHEN** the next `make deploy-pi` runs against a working tree that changes that service's tag and the load now succeeds
- **THEN** the prune handler for that service fires
- **AND** the tarball count for that service settles to `radiobox_image_cache_keep` (default 2)
- **AND** no transient inflation of `/var/cache/radiobox/images/` persists beyond one successful deploy

#### Scenario: Retention bound is configurable

- **GIVEN** `radiobox_image_cache_keep: 3` is set in `group_vars/all.yml` (or via `-e`)
- **WHEN** `make deploy-pi` completes successfully
- **THEN** each service retains at most 3 tarballs in `/var/cache/radiobox/images/`
- **AND** no other role behaviour changes

#### Scenario: Retention is host-agnostic

- **WHEN** the `image_delivery` role runs against the UTM target with the same `radiobox_image_cache_keep` value
- **THEN** `/var/cache/radiobox/images/` on the UTM is bounded to the same number of tarballs per service as on the Pi
- **AND** the role contains no `when: inventory_hostname == 'radiobox-pi'` style branching for the retention step
