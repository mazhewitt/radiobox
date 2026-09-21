# WhatsApp bridge image build fails: pinned upstream commit is no longer on any branch

Status: ready-for-agent (decided 2026-09-21, Maz: **option 3 — vendor the pinned tree** (a tarball of upstream `ba18647`, or the checked-out source) under `deploy/whatsapp/` so the image build no longer clones upstream; keep the existing patch step; prove with a local `podman build` of `deploy/whatsapp/Containerfile` and a `make test-local` run)
Reported: 2026-09-11
Reporter: agent (hit during a `make deploy-vm` for an unrelated dependabot bump)

## Symptom

`make deploy-vm` failed in the image-build task for `localhost/radiobox-whatsapp`:

```
STEP 6/16: RUN git clone https://github.com/verygoodplugins/whatsapp-mcp.git . && git checkout "$WHATSAPP_BRIDGE_COMMIT"
fatal: reference is not a tree: ba186471a057da8fa9c908e2e3edfcf9f483acc1
```

The Ansible play aborts there, so **nothing after it deploys** — the resolver and
orchestrator images were never rebuilt on that run. Any `deploy-vm` / `update-pi`
from a tree that rebuilds the WhatsApp image was broken from the moment upstream
rewrote history until this fix.

## Root cause

Upstream `verygoodplugins/whatsapp-mcp` pushed to `main` on 2026-08-28 and the
pinned commit `ba18647` (`chore(main): release 0.2.0 (#48)`, 2026-04-22) is no
longer reachable from any branch or tag (`git ls-remote --heads --tags` has no
ref containing it). The commit still exists — the GitHub API serves it and
`git fetch origin <sha>` succeeds — but a plain `git clone` only carries
ref-reachable history, so the checkout fails.

## Fix (applied)

Clone-then-checkout replaced by fetch-by-SHA:

```
RUN git init -q . \
    && git remote add origin https://github.com/verygoodplugins/whatsapp-mcp.git \
    && git fetch -q --depth 1 origin "$WHATSAPP_BRIDGE_COMMIT" \
    && git checkout -q FETCH_HEAD
```

Same commit, same image content; `git apply` of the Radiobox patch works on the
shallow checkout. Verified: `make deploy-vm` `ok=196 failed=0` after the change,
and the image built through `go vet` + `go test`.

## Open question — needs a human

Fetch-by-SHA depends on GitHub continuing to serve orphaned commits. It does
today and has for years, but a pin that no branch references is one upstream
garbage-collection away from disappearing entirely. Options:

1. Leave the pin at `ba18647` (this fix) and accept that.
2. Move the pin to a commit on current upstream `main` — this is a real bridge
   upgrade, so it needs the whatsmeow bump / 405 history in
   `deploy/whatsapp/Containerfile` and the patch in `deploy/whatsapp/patches/`
   re-checked against it, and the pairing/logout behaviour in 01–03 re-verified.
3. Vendor the pinned tree (or a tarball of it) into the repo so the build no
   longer depends on upstream at all.

Not decided here.


## Comments

- 2026-09-21 (Maz, via scratch-loop): decided option 3 (vendor). Record the upstream SHA and URL next to the vendored tree so a future upgrade knows where it came from.
