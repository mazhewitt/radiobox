# `make deploy-pi` / `deploy-utm` fail late when Podman machine isn't running

Status: resolved (2026-06-14) — added a `podman-check` fail-fast target (option 1; macOS-only `podman info` probe) wired as a prerequisite of `deploy-vm` (formerly `deploy-utm`), `deploy-pi`, and `update-pi`. Verified both paths: green when the machine is up, clear "run podman machine start" message + non-zero exit when down.
Reported: 2026-05-21
Reporter: mazda

## What

When the laptop's `podman-machine-default` VM isn't running, `make deploy-pi`
gets all the way through fact-gathering, image-tag resolution, and the
Chromium build step (the latter only because its tarball is cached and
`creates:` short-circuits it), then dies on the first build that actually
has to talk to Podman:

```
TASK [image_delivery : Build resolver image (arm64)] ***
fatal: [radiobox-pi -> localhost]: FAILED! => {
  "stderr": "Cannot connect to Podman ... dial tcp 127.0.0.1:63934: connect: connection refused"
}
```

Same failure shape on `make deploy-utm`: any task that shells out to
`podman build` / `podman save` on localhost will hit this once the cache
no longer satisfies it.

## Why it's annoying

- Failure is delayed by a minute or two of unrelated Ansible work, so the
  real cause (machine down) is buried under a wall of green tasks.
- The error text mentions `127.0.0.1:63934` and "Podman socket", which
  reads like a network or daemon-config problem rather than "you forgot
  to run `podman machine start`".
- It happens often in practice — `LAST UP: Never` on a fresh `brew install`
  podman, and the machine doesn't auto-start after a laptop reboot.

## Suggested fix

A preflight in the Makefile (or a thin wrapper script invoked by both
`deploy-pi` and `deploy-utm`) that fails fast — or auto-recovers — before
Ansible is launched. Two plausible shapes; pick one:

1. **Fail-fast check.** Run `podman info >/dev/null 2>&1` first; if it
   fails, exit with a one-line message: `podman machine is not running —
   run \`podman machine start\` and retry`. Cheap, no surprises.
2. **Auto-start.** Same check, but on failure run `podman machine start`
   automatically (only on macOS; Linux hosts use the system Podman and
   don't need a VM). Slightly more magic, but matches how most users
   would fix it anyway.

Either way, the check should sit in a shared prerequisite target so
`deploy-pi`, `deploy-utm`, and anything else that builds images locally
all benefit. Skip the check when `$(shell uname)` is Linux.

## Where it lives

- [Makefile](Makefile) — `deploy-pi`, `deploy-utm`, `update-pi`
  targets. Likely the cleanest spot for a `.podman-running` order-only
  prerequisite.
- [deploy/ansible/roles/image_delivery/tasks/main.yml](deploy/ansible/roles/image_delivery/tasks/main.yml) —
  the tasks that actually shell out to `podman` on localhost (resolver,
  orchestrator, piper, whatsapp, wakeword builds + saves).
