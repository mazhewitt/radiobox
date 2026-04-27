## Context

After slice 3, the dev VM runs three units that should logically be siblings: `radiobox-gluetun.service` (Gluetun, owns `bbc` netns, `podman run …`), `radiobox-bbc-chromium.service` (Chromium, joins `bbc` via `--network=container:gluetun`, `podman run …`), and `vm-service.service` (Fastify, bare `node index.js` in root netns). The first two are hand-written wrapper units around `podman run`; the third is the last bare-metal service in the stack. The slice-3 archive note flags slice 4 as the place to (a) containerise Fastify and (b) translate the wrapper units into Quadlet `.container` files.

The constraint shaping this slice is that we want every later slice (5–9) to install services by dropping a single `.container` file into `/etc/containers/systemd/`. To make that work, slice 4 must commit to the Quadlet pattern *and* prove it on three different shapes: a netns-owning container (Gluetun), a netns-joining container (Chromium-in-`bbc`), and a root-netns LAN-listening container (Fastify). If the Quadlet shape doesn't work for any of these three, the rest of the roadmap is more painful.

Stakeholders: solo dev project. Operator workflow is `deploy/satellite/setup.sh` to provision and `deploy/vm/deploy.sh` to upgrade. Anything that breaks that pair is a problem.

## Goals / Non-Goals

**Goals:**
- Fastify ships as a Podman image built from `vm-service/Containerfile`, deployed via the same `podman save | ssh ... podman load` flow as Chromium.
- All three guest-side services (`gluetun`, `bbc-chromium`, `vm-service`) are managed via Quadlet `.container` files. No hand-written `.service` wrappers around `podman run` remain.
- Generated unit names stay the same as today (`radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, `radiobox-vm-service.service`) so journalctl filters, verifier probes, and operator muscle memory are unchanged.
- Slice-3 invariants hold bit-for-bit: CDP at root `127.0.0.1:9222`, Fastify on LAN port 3000, Tier 3 still works, the slice-2 SOCKS shim is untouched.
- `deploy/vm/deploy.sh` collapses to image-build + image-load + restart. The legacy `dist/`-rsync, on-guest `npm install`, and `refresh_vm_service_unit` paths go away.

**Non-Goals:**
- Removing the Gluetun port-map pattern. CDP-on-9222 stays exactly as slice 3 left it.
- Cross-netns IPC changes. Orchestrator ↔ Fastify is still LAN HTTP; unix-socket IPC is slice 7.
- Moving Fastify into `bbc`. Fastify stays in root netns — it's a control plane, not a BBC-bound consumer. Moving it would require a new way to expose its LAN port back out of `bbc`, which is exactly the kind of accidental complexity this slice is trying to avoid.
- Replacing the legacy `vm-service.service` unit name without a deprecation window. We keep the same generated name so nothing else has to change.
- Adopting rootless Podman. The `bbc` netns owner has to be rootful (it bind-mounts a netns into `/var/run/netns/`); making one container rootless and the others rootful adds a configuration axis that buys nothing this slice. All three units are rootful, generated under `/etc/containers/systemd/`.
- Image registry. Images continue to ship as `podman save | podman load` artefacts; a registry is deferred to slice 10 (or whenever Pi bring-up needs it).

## Decisions

### D1. Quadlet `.container` files are the unit source of truth

We adopt Quadlet (`/etc/containers/systemd/*.container` → systemd-generated `.service` units) for all three services in this slice. The provisioner copies `.container` files into `/etc/containers/systemd/` and runs `systemctl daemon-reload`; that's the entire unit-install step.

**Why:** Quadlet's `.container` syntax is purpose-built for `podman run`-style services. The hand-written wrappers we have today reproduce a subset of what Quadlet does natively (restart cascade via `BindsTo=`, image pin, env-file load, port publish), but they do so with shell-quoting hazards in `ExecStart=` and a manual `systemctl daemon-reload` after every edit. Quadlet's directives (`Image=`, `Network=`, `PublishPort=`, `EnvironmentFile=`, `Volume=`) read like a `podman run` invocation translated 1:1 into systemd-friendly key/value form. The generated `.service` files are read-only and regenerate on `daemon-reload`, which makes "the operator hand-edited the unit and we silently overwrite it" impossible — divergence shows up immediately on the next deploy.

**Alternatives considered:**
- *Keep hand-written `.service` wrappers, just containerise Fastify.* Avoids one dependency (Quadlet) but locks us into hand-rolling a fourth wrapper for every later slice. Loses the slice-3 hand-off promise that slice 4 is where Quadlet adoption lands. Rejected.
- *Use `podman generate systemd` to emit `.service` files at provision time.* Older Podman pattern, deprecated upstream in favour of Quadlet. Rejected.
- *Compose-style YAML (e.g. `quadlet-compose`).* Adds an abstraction layer over Quadlet for no real gain — three containers, no docker-compose-shaped relationships. Rejected.

### D2. Generated unit names stay the same; `.container` filenames match

A `radiobox-gluetun.container` file generates a `radiobox-gluetun.service` unit. We use the same stem for all three (`radiobox-gluetun`, `radiobox-bbc-chromium`, `radiobox-vm-service`).

**Why:** Slice 2/3 verifier probes, journalctl filters, deploy-script restart commands, and the network-isolation spec all reference these unit names. Renaming generates churn for zero behaviour change. The slice-3 spec already calls out "the Chromium container's systemd unit" by name; keeping the name lets us update its lifecycle wording without re-cataloguing every reference.

**Caveat:** `vm-service.service` (the current bare-Node unit) is renamed to `radiobox-vm-service.service` to align with the `radiobox-` prefix the other two already use. This is the one rename in the slice. Operators who run `systemctl restart vm-service` will need to learn the new name; the deploy script handles it for the automated path. Acceptable churn for naming consistency.

### D3. Fastify container uses `--network=host` (root netns join), not a port-publish

The Fastify container needs two things: bind LAN port 3000 (so the laptop orchestrator can reach it), and reach Chromium's CDP at root-loopback `127.0.0.1:9222` (the slice-3 bridge). It also needs to reach LAN destinations like Ollama in later slices.

We give the Fastify container `Network=host`, which puts it in the root netns directly.

**Why:** The CDP bridge is on root's loopback interface (`127.0.0.1:9222`, port-published by Gluetun). A container in its own netns can't reach root-loopback without further plumbing. With `Network=host`, the container *is* in root netns, which means: (a) `127.0.0.1:9222` resolves naturally; (b) port 3000 binds the host's interface directly with no `PublishPort=` needed; (c) Ollama-on-LAN works in slice 5 with no new bridge work.

**Alternatives considered:**
- *Bridge network + `PublishPort=3000:3000` + `--add-host=host.containers.internal:host-gateway` for CDP.* Works but introduces two new mechanisms (the bridge net and the host-gateway alias) for a service that has no need for netns isolation from root. The Fastify process running as bare Node *was* in root netns; containerising it with `Network=host` preserves that. Rejected as accidental complexity.
- *Move CDP off root-loopback onto a Podman bridge net both can join.* Rejected because it ripples into slice-3 verifier probes and the network-isolation spec ("CDP is reachable from root after provisioning") for no real benefit.

**Consequence:** Fastify-in-container has the same network reachability as bare Node did in slice 3. The only thing that changes from outside the VM is the unit name and the binary path inside the container. From inside the VM, `journalctl -u radiobox-vm-service` shows the same Fastify logs.

### D4. Gluetun gets a forward-looking `127.0.0.1:3000:3000` port-map

Even though Fastify uses `Network=host` in this slice and doesn't need Gluetun to publish anything for it, we add `127.0.0.1:3000:3000` to Gluetun's port-map list now, alongside the existing `127.0.0.1:9222:9222`.

**Why:** The slice-3 spec calls out the Gluetun port-map as the canonical mechanism for publishing a `bbc`-internal TCP port into root. As future slices move services into `bbc` (resolver in slice 6, mpv in slice 7), they will need to publish ports out, and the netns owner has to do it. Pre-declaring the 3000 entry makes the "Fastify could one day be in `bbc`" path obvious without requiring a Gluetun restart at that future point. The actual binding doesn't conflict with anything because Fastify-in-host already binds 0.0.0.0:3000; the loopback-only Gluetun port-map is a no-op until something in `bbc` actually listens on 3000.

**Alternative considered:** *Only add the port-map when a service actually needs it.* Cleaner principle but means a Gluetun restart in a future slice (which cascades to the Chromium container via `BindsTo=`). The cost of declaring it now is one extra Quadlet line; the cost of declaring it later is a real restart cascade in production. Rejected the just-in-time approach.

If this turns out to surprise someone reading the unit, document it in the Quadlet file's leading comment.

### D5. Image build/push reuses the slice-3 helper shape

`deploy/satellite/build-and-push-vm-service.sh` is a near-clone of the existing `build-and-push-chromium.sh`: dated tag (`debian-trixie-<YYYYMMDD>`), `podman build` locally, `podman save | ssh ... podman load`, idempotent skip on tag match.

**Why:** The slice-3 archive specifically called out that slice 4 inherits the established image-build/push pipeline. Diverging from the established pattern for the second image would force operators to learn two flows for one mental model. The script is short enough that a clone is clearer than an abstraction; if we add a third image (orchestrator in slice 5, etc.) we can refactor to a shared helper at that point under the rule of three.

### D6. `deploy/vm/deploy.sh` collapses; no separate "vm-service deploy" script

After this slice, `deploy/vm/deploy.sh` does three things: build the vm-service image, load it on the guest, restart `radiobox-vm-service.service`. Everything else (rsync of `dist/`, on-guest `npm install`, `refresh_vm_service_unit`, the standalone `prepare_browser_runtime` step) is removed.

**Why:** All four removed paths are pre-Quadlet artefacts. Once Fastify is image-based, "deploy" means "ship a new image and restart the unit" — there is no `dist/` on the guest, no `npm install` to run, no unit to refresh (the unit is generated from a Quadlet source the provisioner installed). `prepare_browser_runtime` was the slice-3 atomic-cutover dance; with Fastify on a fresh image and Chromium already containerised, the cutover is "restart the vm-service unit," and Quadlet's restart machinery handles the rest. The script that remains is small enough to read in one screen.

**Caveat:** Operators who edit `vm-service/.env` still need to redeploy, since the env file is bind-mounted into the Fastify container. The deploy script keeps the env-sync step.

### D7. Removed unit files are explicitly cleaned up, not orphaned

`provision-guest.sh` removes `/etc/systemd/system/radiobox-gluetun.service`, `/etc/systemd/system/radiobox-bbc-chromium.service`, and `/etc/systemd/system/vm-service.service` (in addition to installing the Quadlet sources). The cleanup runs unconditionally — re-running on an already-Quadlet-clean guest is a no-op.

**Why:** Leaving the old `.service` files around invites confusion when an operator does `systemctl cat radiobox-gluetun` and gets two sources, or when systemd's unit precedence rules surprise us. Explicit removal makes the source-of-truth flip obvious. Idempotent removal (`rm -f`) means re-running is safe.

## Risks / Trade-offs

- **Risk: Quadlet generator quirks on Ubuntu 24.04.** Quadlet is part of `podman` and matures rapidly; subtle differences between Quadlet versions (e.g. how `Network=container:<name>` resolves at unit-generation time vs. service-start time) could surface as "container starts but doesn't see Gluetun's netns." → Mitigation: the slice's first task is a spike that builds and starts all three Quadlet units on the dev VM and runs the slice-3 verifier against them *before* any other code or doc change. If the spike fails, we adjust the design (or fall back to hand-written wrappers for the netns-join case) before paying the cost of writing the rest.

- **Risk: `Network=host` for Fastify-in-container is too generous.** It exposes the host's full network surface to the container, which is broader than the bare Node process technically needed. → Mitigation: Fastify already runs unsandboxed today (it's a regular `node index.js` under a system user); the container with `Network=host` is no worse than the status quo on attack surface, and arguably better because the rest of the runtime (filesystem, capabilities) is now image-bounded. We're not regressing; we're just not advancing the netns isolation story for Fastify in this slice.

- **Risk: Unit rename `vm-service.service` → `radiobox-vm-service.service` confuses operators.** → Mitigation: deploy script handles the automated path; README explicitly documents the rename. The blast radius is "you ran `systemctl restart vm-service` and got a no-such-unit error"; recovery is `systemctl restart radiobox-vm-service`. Acceptable for naming consistency.

- **Risk: Image-load step on the guest takes longer per deploy than the rsync step did.** A Fastify image is ~120MB compressed (Node base + dist + production deps); `podman load` over Multipass transfer takes ~10–15s. → Mitigation: this is the same path the Chromium image already uses, and slice 3 found it acceptable. If it becomes a bottleneck later, slice 10 introduces a registry, which makes it a `podman pull` over LAN.

- **Trade-off: We're not collapsing to one Containerfile across services.** Each container has its own image and Containerfile, even though they share Node/JS expertise (Fastify) or Debian base (Chromium). → Rationale: the images have very different sizes and rebuild cadences (Chromium's apt layer is heavy and stable; Fastify's `dist/` rebuilds every commit). Sharing a base image now would couple them; we revisit when slice 5's orchestrator image is sized.

## Migration Plan

1. Spike the Quadlet flow on a throwaway branch: write the three `.container` files, drop them into `/etc/containers/systemd/` on the dev VM, `daemon-reload`, run the slice-3 verifier. Confirm Tier 3 still works.
2. Write the Fastify Containerfile + build/push helper.
3. Update `provision-guest.sh` to install Quadlet sources and remove the three hand-written `.service` files. Verifier covers both directions (Quadlet sources present; hand-written sources absent).
4. Update `deploy/vm/deploy.sh` to the slimmed image-build + load + restart shape.
5. Run `deploy/satellite/setup.sh` end-to-end on the dev VM. Run the verifier. Run `radiobox play radio4` and a Tier 3 regression.
6. Spec sync: archive the change, merging the deltas into `openspec/specs/`.

**Rollback:** Per-step. The hand-written `.service` files live in git history; if any of the three Quadlet units fails to generate or behave correctly, revert that one Quadlet file and reinstate the hand-written `.service` from the previous commit. The Fastify container is the most invasive piece; fallback is the bare-Node unit from slice 3, which the deploy script can restore by skipping the image-build step and re-running the old `refresh_vm_service_unit`. We keep the bare-Node code path in git history but not in the live tree — restoring it is a `git revert`, not a feature flag.

## Open Questions

- **Q1.** Does `Network=container:radiobox-gluetun` in a Quadlet `.container` file resolve correctly when both units come up via `daemon-reload` simultaneously, or do we need `After=`/`Requires=` to ensure Gluetun's container exists before Chromium's tries to join? → Resolved during the spike. If Quadlet handles ordering implicitly via the container reference, we use that; otherwise the Quadlet `[Unit] After=radiobox-gluetun.service` directive carries through to the generated unit.
- **Q2.** Do we need a `Volume=` for Fastify's `bbc-storage-state.json`, or is it fine to bind-mount the whole `vm-service/` deploy directory as today? → Resolved during implementation. Smaller surface (named volume just for the storage-state file) is preferable if it doesn't break the BBC ID auth flow's expectations about the file's path.
- **Q3.** Should the Fastify container run as the `vm-service` user inside the container, or as a Podman-managed UID? → Default to the Containerfile-baked user (some unprivileged UID). The host-side Quadlet `User=` directive maps that into the rootful Podman process. Confirm the bind-mounted env file is readable.
