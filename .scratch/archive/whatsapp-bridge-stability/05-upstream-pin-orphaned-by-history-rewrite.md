# WhatsApp bridge image build fails: pinned upstream commit is no longer on any branch

Status: done (implemented 2026-09-22) — was ready-for-agent (decided 2026-09-21, Maz: **option 3 — vendor the pinned tree** (a tarball of upstream `ba18647`, or the checked-out source) under `deploy/whatsapp/` so the image build no longer clones upstream; keep the existing patch step; prove with a local `podman build` of `deploy/whatsapp/Containerfile` and a `make test-local` run)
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

- 2026-09-22 (agent): **implemented option 3 — vendored.** `deploy/whatsapp/upstream/whatsapp-bridge/`
  now holds the upstream `whatsapp-bridge/` subdirectory of `ba18647` verbatim (plus upstream
  `LICENSE`, MIT, redistribution fine), and the Containerfile `COPY`s it instead of
  `git init`/`fetch`/`checkout`. The build no longer touches GitHub, so an upstream gc of the
  orphaned SHA can no longer break `deploy`.
  - **Size: 152 KB, 7 files** (`main.go`, `main_test.go`, `webhook.go`, `go.mod`, `go.sum`,
    `.golangci.yml`, `LICENSE`). Not vendored: `.git`, the `whatsapp-mcp-server/` Python half,
    docs, CI. Verified byte-identical to a fresh fetch of `ba18647` via `diff -r`.
  - **Patch mechanism unchanged:** `git apply` still works, because it applies against the
    working directory when paths resolve and the patch paths are `whatsapp-bridge/...` relative
    to `/src`. Proven twice — `git apply --check` in a non-repo scratch tree, and STEP 14 of the
    real image build succeeding with no `.git` anywhere under `/src`. `patch -p1` was not needed.
    `git` stays in the build-stage apt install: `git apply` itself requires it.
  - **Build proof:** the exact command the `image_delivery` role runs
    (`podman build --platform=linux/arm64 --build-arg WHATSAPP_BRIDGE_COMMIT=ba1864... -f
    deploy/whatsapp/Containerfile deploy/whatsapp/`, from the repo root) → **EXIT=0**, including
    `go vet ./...` and `go test ./...` (`ok whatsapp-client`) inside the image. The built binary
    runs: `Starting WhatsApp client... / Connection attempt 1/3... / Dialing
    wss://web.whatsapp.com/ws/chat`. Negative control: hiding
    `upstream/whatsapp-bridge/` fails the build at STEP 6 (`no such file or directory`), so the
    vendored tree is genuinely the source of truth. Proof images were removed afterwards.
  - `WHATSAPP_BRIDGE_COMMIT` is kept and still passed by Ansible (image tag input); it is now
    informational, recorded as `org.opencontainers.image.revision` on the image (verified via
    `podman inspect`). `upstream.yml` keeps `whatsapp_bridge_commit_sha` — its comment now says
    the value is provenance for the vendored tree and a bump means re-vendoring.
  - Provenance recorded in `deploy/whatsapp/upstream/PROVENANCE.md` (URL, SHA, date, exact copy
    commands, and that `whatsmeow` is bumped at build time, not vendored). README
    §"Bumping the upstream bridge pin" rewritten for the vendored workflow.
  - **Gates:** `scripts/check-source-file-size.sh` enumerates only
    `crates|resolver|satellite|airplay|tts|tools` `src/**.{rs,ts,py}`, so the vendored `.go`
    files are out of scope — no exclusion or baseline change needed (gate still reports the same
    276 files). Nothing in `.gitignore`/`.dockerignore` excludes them; there is no
    `deploy/whatsapp/.dockerignore`.
  - **No spec delta.** `openspec/specs/whatsapp-control/spec.md:37` names the pinned
    `verygoodplugins/whatsapp-mcp` fork but not how it is obtained, so no requirement describes
    the clone/fetch step. No `openspec/changes/` directory created.
  - `make test-local` → **EXIT=2, pre-existing and unrelated**: the only failure is the size-gate
    **self-test**, which hardcodes `[[ "$expected_grand" -eq 22 ]]`
    (`scripts/tests/test_check_source_file_size.sh:344`) while the committed baseline has had 21
    entries since `69894bda` dropped `crates/radiobox-orchestrator/src/whatsapp_inbound.rs`
    (804 lines) from it without updating the literal. Both files are clean vs HEAD, so this is red
    at HEAD too. Everything else green: 70 Rust suites `ok`, 50 vitest files passed, xvf_flash
    gate 7/0, and the real size gate itself `✓`.
- 2026-09-22 (scratch-loop, post-critic): added the drift guard the critic asked
  for — `scripts/check_whatsapp_vendor.sh` (+ self-test) in `make test-local`:
  the SHA in `upstream.yml` must appear in `PROVENANCE.md`, and every
  `patches/*.patch` must `git apply --check` against a throwaway copy of the
  vendored tree. Self-test proves both failure modes fail loud. Containerfile
  comments corrected: whatsmeow is still fetched (`go get`), so the build is not
  hermetic; `git` stays for the proven `git apply` step with `patch -p1` as the
  documented fallback. Not done here: `go mod vendor` for a hermetic build — a
  separate decision if the module proxy ever becomes a problem.

