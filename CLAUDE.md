# Radiobox

Voice-controlled BBC audio player. See DESIGN.md for full architecture.

## Tech stack

- **Rust** (axum, reqwest, tokio) — orchestrator on Linux VM (Mac Studio)
- **Node/TypeScript** (Playwright, Fastify) — unified resolver (T1/T2/T3) on Linux VM
- **Python** (OpenWakeWord) — wake word detection on Raspberry Pi

## Repository layout

- `crates/` — Rust workspace: orchestrator, voice, common
- `resolver/` — unified resolver service (deploys to VM via Podman)
- `satellite/` — Python wake word + audio bridge (deploys to Pi)
- `openspec/specs/` — centralised specs describing system capabilities
- `deploy/` — provisioning and deployment scripts per target

## Conventions

- Specs describe user-facing capabilities, not implementation components
- Rust crates are split by dependency tree for incremental build speed
- Two languages with a clear boundary: Rust on Mac Studio, Node on VM
- Browser automation uses the accessibility tree (ARIA roles), never CSS selectors
- Content access prefers the simplest tier that works (RSS > API > browser)

## Development environment

- Development happens on a MacBook laptop, not the Mac Studio (which is the deployment target for the brain)
- The VM runs on the Mac Studio — deployment is via rsync/scp over LAN
- When testing anything that requires a UK IP (Tier 2 API calls, Tier 3 browser automation, BBC Sounds playback), remind the user to turn on the UK VPN in the VM before proceeding
- If using NordVPN in the VM, enable LAN discovery before connecting (`nordvpn set lan-discovery enable`) to keep SSH/LAN access after VPN connect

## Current phase

Phase 3: Migration to on-VM containers (Podman/Quadlet).
Slice 5 (Orchestrator container) and Slice 6 (Resolver consolidation) complete.

## Testing

`make test-all` = local + UTM. `make test-local` for offline-only iteration.

Run `make test-from-scratch-deployment` only for bootstrap-only changes that `update.yml` (= `deploy-utm` + `test-all`) never re-runs. Gate: `bootstrap_lima_vm.py`, `bootstrap.yml`, the `base_packages`/`podman_systemd`/`gluetun_netns` roles, new system provisioning (packages, users, udev/ALSA, modules, file/dir+perms), and structural Quadlet changes (adding/removing/renaming a `.container`/`.network`/`.volume`, or its mounts/network/cross-unit ordering). Skip for value-only `group_vars`/`host_vars` edits and existing-unit directive/`.env.j2` tweaks — `update.yml` re-applies and `verify` checks those every deploy.

## Bug Fixes

When you see an issue or bug, fix it with TDD: find the right test surface, locate an existing test or write a failing test that reproduces the problem, then make that test pass.

## Agent skills

### Issue tracker

Two-tier: informal incoming work (bug reports, half-formed ideas) lives as local markdown under `.scratch/<feature>/`; promoted work becomes an OpenSpec change under `openspec/changes/<name>/`. See `docs/agents/issue-tracker.md`.

### Triage labels

Canonical defaults (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`) recorded as a `Status:` line in each `.scratch/` issue file. See `docs/agents/triage-labels.md`.

### Domain docs

Multi-context. `CONTEXT-MAP.md` at the root explains the relationship between `design/DESIGN.md` (architecture), `CONTEXT.md` (lazy cross-cutting glossary), and `openspec/specs/` (capability-specific terms). See `docs/agents/domain.md`.
