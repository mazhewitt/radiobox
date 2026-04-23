## Context

The dev VM today is a laptop-hosted Multipass Ubuntu 24.04 guest. Its VPN (NordVPN CLI) sets the system default route to the UK tunnel, so *every* service on the VM — vm-service, any stray curl, apt if it runs during a connection — exits through the UK. That is convenient for BBC access but has two structural problems:

1. It provides no guarantee that BBC-touching code can't leak around the VPN (there is no boundary — if the tunnel drops, traffic falls through to LAN).
2. It couples root-netns services (sshd, mDNS, LAN reachability) to VPN state — if the VPN blocks something, everything on the box is affected.

The target state (DESIGN.md §Network isolation) uses two Linux network namespaces: `root` holds the LAN default route; `bbc` holds `wg0` as its only route and has no LAN reachability at all. Services that need UK-routed access live in `bbc`; everything else lives in `root`. Cross-netns IPC is a unix socket on the shared filesystem.

This slice (Slice 2 in TODO.md) lands the foundation — the namespaces, WireGuard, and the provisioning script — without moving any services yet. Slice 3 moves Chromium into `bbc`; slice 4 containerises; slices 5–9 reshape services on top of this base. Keeping the reshape separate from the service moves means this slice can be validated on its own (`ip netns exec` probes) before anything with behavioural surface depends on it.

## Goals / Non-Goals

**Goals:**
- Ubuntu ARM dev VM has two network namespaces after `deploy/setup.sh` runs: `root` (LAN default route unchanged) and `bbc` (WireGuard `wg0` only).
- `deploy/setup.sh` is idempotent — re-running on an already-provisioned host is a no-op that reports "already configured."
- `deploy/satellite/` is established as the canonical deploy directory with its own `README.md`; `deploy/vm/` continues to work untouched.
- Validation probes exercise the three invariants (UK IP from `bbc`, home IP from root, no LAN from `bbc`) and exit non-zero on any failure.
- WireGuard replaces NordVPN as the VPN mechanism on the VM (NordVPN stays installed in slice 2 only if needed to keep the vm-service systemd unit green; see Risks).

**Non-Goals:**
- Moving any service (vm-service, Chromium) into `bbc`. That is slice 3.
- Containerisation. That is slice 4.
- Touching the orchestrator, any Rust crate, or vm-service code.
- Pi hardware. That is slice 10.
- Provisioning a production WireGuard server — operators supply a working peer config; the script does not issue keys or stand up a relay.

## Decisions

### Decision: WireGuard over NordVPN for the `bbc` netns tunnel

Use WireGuard with a peer config file as the `bbc`-netns VPN, not NordVPN CLI.

**Why:**
- NordVPN CLI manages routes globally and fights netns-scoped configuration; the daemon wants to own the default route and does not cleanly allow "this tunnel lives inside this netns only."
- WireGuard is a kernel interface; creating `wg0` and moving it into the `bbc` netns with `ip link set wg0 netns bbc` is a well-trodden pattern and is what DESIGN.md §Key technical decisions commits to.
- A peer config file is declarative and idempotent — re-running `setup.sh` can check whether `wg0` exists in `bbc` and skip.

**Alternatives considered:**
- *Keep NordVPN, run it inside `bbc` via `ip netns exec`.* Rejected — NordVPN's daemon model assumes system-wide control; fragile in a netns.
- *OpenVPN in `bbc`.* Rejected — slower, more complex config; WireGuard is the DESIGN.md choice.
- *Split-tunnel `AllowedIPs` targeting BBC CDN ranges.* Already rejected in DESIGN.md §Network isolation (CDN IPs drift).

The operator provides a peer config out-of-band (file path via env/flag). Slice 2 does not address how that config is obtained — it is an input to provisioning.

### Decision: `bbc` netns has `wg0` as its only interface plus loopback

Inside `bbc`: `lo` + `wg0`. Default route via `wg0`. No bridge to the root netns. No LAN interface.

Cross-netns IPC (for later slices) will be a unix socket on the shared filesystem mounted into both netns by convention — unix sockets traverse netns via the filesystem, no network plumbing needed. Slice 2 does not create any such socket; slices 3/6/7 do.

**Why no bridge now:** adding a veth pair or loopback bridge before anything needs it would be implementation-first design. Slice 3 will add exactly the bridge that slice-3's Fastify↔Chromium CDP link needs, and no more.

### Decision: `setup.sh` is a laptop-run orchestrator; provisioning logic ships as an on-guest script it invokes

`deploy/satellite/setup.sh` runs **on the laptop**, mirroring the shape of `deploy/vm/deploy.sh`. It uses the same multipass/ssh transport to execute an on-guest provisioner (`deploy/satellite/provision-guest.sh` or an inlined here-doc) as root. The operator never has to SSH into the VM to run provisioning — the laptop orchestrates the whole thing.

**Why:**
- `deploy/vm/deploy.sh` already owns the laptop→guest transport pattern for vm-service deploys. A parallel "setup" workflow that requires `multipass shell` + manual `sudo bash setup.sh` breaks the solo-developer ergonomic and duplicates transport code.
- Having `setup.sh` on the laptop side means the daily workflow is `bash deploy/satellite/setup.sh` (from the repo root, no context switch), not "SSH in and run a thing."
- The on-guest provisioner is still a small bash script — idempotent, guarded by `check-or-act` patterns (`ip netns list | grep -q '^bbc' || ip netns add bbc`, `command -v wg || apt install wireguard`, etc.). The split is **where it runs from**, not how it mutates state.

**Alternatives considered:**
- *Operator SSHes in and runs `setup.sh` directly on the VM.* Rejected — breaks the "one command from the laptop" ergonomic and requires re-implementing transport abstractions (multipass vs ssh) that already exist in `deploy.sh`.
- *Ansible playbook.* Rejected — adds a control-node dependency and YAML for two hosts. Solo project; second tool adds cognitive load for no payoff at this scale.
- *Nix.* Rejected — larger learning curve than the problem justifies; team of one.

### Decision: factor shared transport/env helpers out of `deploy/vm/deploy.sh` into `deploy/lib/`

`deploy/vm/deploy.sh` today contains reusable helpers (`run_remote`, `run_remote_root`, `run_remote_with_guest_env`, `copy_guest_env_file`, `read_env_value`, `log`, `die`, VM_PROVIDER detection). `deploy/satellite/setup.sh` needs the same transport machinery. Duplicating it would mean two copies of multipass/ssh detection drift apart the moment one is touched.

Extract the shared surface into `deploy/lib/remote.sh` (and `deploy/lib/env.sh` if the split is natural). Both `deploy/vm/deploy.sh` and `deploy/satellite/setup.sh` `source` it. Each caller supplies its own `.env` file path and its own list of keys to read; the lib stays agnostic.

**Scope of the extraction:**
- `run_remote`, `run_remote_root`, `run_remote_with_guest_env`
- `copy_guest_env_file` (generalised — takes the source + destination paths)
- `read_env_value`, `append_env_if_set`
- `log`, `die`, `require_command`
- VM_PROVIDER resolution (multipass | ssh) from an env file

**Non-scope:** the `deploy.sh` specifics (TypeScript build, npm install, vm-service restart, NordVPN connect) stay in `deploy.sh`. Only the transport/plumbing moves.

**Why now:** slice 2 is the first slice to need a second deploy entry point. Deferring the extraction means `setup.sh` either copy-pastes `run_remote` or SSHes in manually — both lock in future friction. Doing the extraction in the same slice that introduces the second caller keeps the commit coherent.

**Risk:** refactoring `deploy/vm/deploy.sh` on the critical path of the daily driver. **Mitigation:** extraction is mechanical (move functions, add `source`); behaviour unchanged; validated by running `deploy/vm/deploy.sh` end-to-end against the current VM before considering the task done.

### Decision: `deploy/vm/deploy.sh` invokes `deploy/satellite/setup.sh` as a prerequisite check (non-mutating on already-provisioned hosts)

Once extracted, `deploy/vm/deploy.sh` gets a new first step: call `deploy/satellite/setup.sh` (or more precisely, call its verify path — `deploy/satellite/verify.sh`). Because `setup.sh` is idempotent, calling it unconditionally is safe; a simpler approach is to call `verify.sh` and only invoke `setup.sh` if verification fails.

Slice 2's safe default: `deploy/vm/deploy.sh` runs `verify.sh` and **fails loudly** if the `bbc` netns is missing, with a message pointing at `deploy/satellite/setup.sh`. It does **not** silently provision — deploying vm-service and provisioning the host are different operations, and coupling them too tightly risks unexpected mutations on a routine deploy. A later slice (likely slice 4, when Podman lands) can promote this to an implicit auto-provision.

**Why:** this keeps the setup-before-deploy *expectation* encoded in the code, without the *automation* of surprise mutations on every deploy.

### Decision: validation probes live alongside the script and are runnable standalone

Probes go in `deploy/satellite/verify.sh` (or equivalent). `setup.sh` runs them at the end of a provisioning run; operators can re-run them at any time to check invariants.

**Probes:**
1. `ip netns exec bbc curl -sI --max-time 10 https://ifconfig.me | head -1` — expect `HTTP/2 200`; body via follow-up `-s` call that is geolocation-checked (UK).
2. `curl -sI --max-time 10 https://ifconfig.me` from root netns — expect success; body reports the operator's home/LAN-exit IP.
3. `ip netns exec bbc curl -sI --max-time 5 http://192.168.0.1` (or another LAN address learned from root netns routing) — expect failure (timeout or unreachable).

The script considers the VM provisioned only if all three pass. A failure in any probe halts the script with an actionable error.

### Decision: `deploy/satellite/` is created now, `deploy/vm/` stays in place

Create `deploy/satellite/` as the new canonical deploy root, seeded with `setup.sh`, `wg0.conf.template`, `verify.sh`, and `README.md`. Leave `deploy/vm/` completely untouched.

**Why:**
- `deploy/vm/` is what keeps the running dev VM green today (vm-service, NordVPN, Chromium). Touching it in slice 2 would risk the daily-driver invariant (TODO.md cross-cutting note).
- The TODO explicitly says `deploy/satellite/` "becomes the canonical deploy directory; the existing `deploy/vm/` is kept until slice 10 retires it."
- Slice 3+ will add material to `deploy/satellite/` incrementally; slice 10 deletes `deploy/vm/`.

## Risks / Trade-offs

- **[Risk]** Installing WireGuard and standing up `wg0` while NordVPN CLI also owns a VPN connection may create a routing conflict that breaks vm-service's UK egress. **Mitigation:** `setup.sh` does *not* disable or disconnect NordVPN. `wg0` lives entirely inside `bbc` netns and cannot affect the root netns's default route. Verify this with a probe that shows the root netns curl still egresses via NordVPN's interface after `setup.sh` runs.
- **[Risk]** Operator forgets to supply a WireGuard peer config and runs `setup.sh` expecting it to "just work." **Mitigation:** Script checks for the config file early; fails with a clear message pointing at `deploy/satellite/wg0.conf.template` and the expected output path. No partial state is left behind on early failure.
- **[Risk]** `ip netns add` requires root. If the script is run as the vm-service user, most steps fail partway. **Mitigation:** Script runs `id -u` at the start; aborts if not root, instructs operator to re-invoke via `sudo bash deploy/satellite/setup.sh`.
- **[Risk]** Multipass/containerd/AppArmor may restrict kernel module loading (`wireguard`) on the guest. **Mitigation:** Detect the kernel-module path first (`modprobe wireguard`); if it fails, report the constraint and the `wireguard-tools` userspace fallback option. This is validation, not a code change — document and defer any fallback decision to when it actually bites.
- **[Trade-off]** A fresh VM run of `setup.sh` depends on the operator having a working WireGuard peer (server side) somewhere. The project does not provide one. Operators bring their own (commercial VPN that supports WireGuard, self-hosted `wg-easy`, etc.). This matches DESIGN.md's "inference host is the only external dependency" framing — WireGuard peer is a second, deliberate external dependency for BBC egress.
- **[Risk]** Idempotency is easy to get wrong in bash (e.g. `ip link add wg0` fails if it already exists). **Mitigation:** Every mutating step guarded by a `check-or-act` pattern; a golden test re-runs `setup.sh` twice in a row on a fresh VM and expects the second run to produce no mutations (verified by structured script logging).
