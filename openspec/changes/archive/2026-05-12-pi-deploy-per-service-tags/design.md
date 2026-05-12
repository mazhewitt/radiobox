# Design — Per-service image tags

## Goal

`make deploy-pi` (and `make deploy-utm`) should rebuild and re-transfer only the images whose source actually changed since the last deploy. The dominant case today — "change one line in orchestrator, all six containers re-ship over LAN" — must become "change one line in orchestrator, only the orchestrator image re-ships".

## Non-goals

- **Not changing where images are built.** Build still happens on the control machine (laptop) and is delegated to localhost; the target loads the resulting tarball via `podman load`. The "no registry" property of the role is preserved.
- **Not changing the cache retention bound.** Sibling change `pi-image-cache-retention` (archived 2026-05-12) keeps 2 tarballs per service; that bound holds for the new tag scheme unchanged.
- **Not introducing content-hash tags.** A naïve hash-of-all-files-under-prefix would be more robust to git history rewrites and to checkouts at unrelated SHAs, but it forces a full tree walk on every deploy. `git log -1 --format=%h -- <paths>` is O(history-walk) and indexed; it's the right tool when the inputs are tracked files anyway.

## Decisions

### D1 — Per-service rev from `git log -1`

For each service, compute its rev as:

```sh
git log -1 --format=%h -- <paths...>
```

This returns the short SHA of the commit that most recently modified any file under `<paths>`. It's git-native, fast, deterministic across machines with the same history, and trivially debuggable (`git show <sha>` shows what shipped). It's also bisection-friendly: if a service image misbehaves, the tag SHA is the commit to start from.

**Edge case — first commit / sparse history.** If the path didn't exist in the repo before the current SHA (e.g., a brand-new service added in HEAD), `git log -1 -- <new-path>` returns HEAD's short SHA. Correct behaviour.

**Edge case — path with no commits.** If `git log -1 -- <paths>` returns empty (path is fully `.gitignore`d or doesn't exist), fall back to `git rev-parse --short HEAD`. This keeps the tag well-formed and the image identifiable.

### D2 — Per-service dirty detection

For each service, run `git status --porcelain -- <paths...>`. If non-empty, append `-dirty-<epoch>` to that service's rev. Otherwise no suffix.

This is the per-service equivalent of the existing monorepo-wide dirty handling, except scoped: editing a wakeword file does not invalidate orchestrator's tag.

### D3 — Epoch via `lookup('pipe', 'date +%s')`, not `ansible_date_time.epoch`

`ansible_date_time` is gathered once and cached for an hour (per the project's existing fact-cache config). A second dirty deploy within that hour reuses the same epoch, producing the same `-dirty-<epoch>` tag for the same dirty file content — but the cached tag now points at a tarball that no longer matches the current source. The `creates:` guard skips rebuild; stale code ships.

`lookup('pipe', 'date +%s')` evaluates at task time, not at gather_facts time, and is not cached. This is the correct primitive when "the same input twice in one hour should produce different tags" is the desired behaviour.

### D4 — Path map lives in role vars, not host vars

The mapping {service → paths} is structural, not environmental. It belongs with the role, in `deploy/ansible/roles/image_delivery/vars/main.yml`. Host-specific override is not needed; if a service's path map ever needs to differ between Pi and UTM, that signals a deeper repository structure problem.

### D5 — Exclude-pathspec for resolver vs chromium

`resolver/chromium/` lives under `resolver/`. Naïvely, `git log -- resolver/` would include chromium-only changes, falsely invalidating the resolver tag.

Solution: use git pathspec exclude syntax for resolver:

```sh
git log -1 --format=%h -- resolver/ ':(exclude)resolver/chromium/'
```

This is supported on all git versions in our deploy environments (≥ 2.x). It cleanly separates the two builds without restructuring the source tree.

### D6 — Inputs include the Containerfile, not just the source

For each service, the path map MUST include the Containerfile path or its parent directory. A Containerfile-only change (e.g., adjusting a `RUN apt-get` line in `resolver/Containerfile`) must invalidate the relevant service tag. The proposed path maps all subsume the Containerfile by including the service's root directory.

**Special case — orchestrator.** The orchestrator image is built from the workspace root (`-f crates/radiobox-orchestrator/Containerfile .`) using the whole `crates/` tree, `Cargo.toml`, and `Cargo.lock`. The path map includes all three. A change to `crates/radiobox-voice/` correctly bumps the orchestrator tag — voice is linked into the orchestrator binary.

### D7 — End-of-deploy summary is a separate task, not part of the prune handler

Adding a "what shipped" summary line at end-of-play is genuinely useful (the reporter asked for it as a bonus). Implementation: a `debug` task at the bottom of `image_delivery/tasks/main.yml` that walks the build/copy task registers and reports one line per service:

```
chromium      tag=debian-trixie-a1b2c3d        reused
resolver      tag=debian-trixie-a1b2c3d        reused
orchestrator  tag=debian-bookworm-e5f6a7b      built+transferred
piper         tag=v1.0.0-a1b2c3d                reused
wakeword      tag=v1.0.0-a1b2c3d                reused
whatsapp      tag=v0.2.0-ba18647                reused
```

This task is independent of the per-service tagging mechanism — it could be added later as a follow-up. Including it in this change because it's small and adds the observability the reporter explicitly asked for.

## Risks

### R1 — Wrong path map silently ships stale images

If a service builds from a file outside its declared path map (e.g., a shared Rust crate the orchestrator depends on but I forgot to include), changing that file will not bump the orchestrator tag, and the orchestrator image will silently reuse the previous tarball.

**Mitigation:**

1. Path map review is part of this change's review burden. The proposal lists each service's inputs; the apply step checks them against the actual Containerfile + build command.
2. A new verify-side check (see tasks 3.3 / 4.x) asserts that `git log -1 -- <paths>` for each service produces the same SHA that's currently tagged on the local podman image. If it diverges (e.g., somebody edited a path that's missing from the map), the assertion fails fast in the from-scratch test.
3. Worst-case manual recovery: bump a single line in any file under the service's correct path to force a new SHA; or do `rm .cache/radiobox/images/radiobox-<svc>-*.tar` on the control machine to force a rebuild.

### R2 — Detached-HEAD or shallow-clone CI

In a CI context with a shallow clone (`--depth 1`), `git log -1 -- <paths>` may return HEAD's SHA for every service because no other commits are in the shallow history. That's still correct behaviour — every service gets the HEAD SHA, full rebuild — but the optimisation degrades to current behaviour. The from-scratch test (Lima) uses the full repo, so the optimisation is exercised there.

### R3 — First deploy after this change rebuilds everything

The tag scheme changes, so existing target-side tarballs (named with the old monorepo SHA scheme) won't match the new tag scheme. One full transfer cycle is unavoidable. From the second deploy on, the optimisation kicks in.

This is the same one-time cost as the cache-retention change took; documented in the proposal so the operator knows what to expect.

### R4 — `git log` permissions on the control machine

`image_delivery` runs `delegate_to: localhost` and assumes the laptop has full git history for `chdir: ../..`. The existing role already runs `git rev-parse --short HEAD` and `git status --porcelain` from this directory, so no new permission assumption.

## Rejected alternatives

### A1 — Content hash over tracked files

Walk every file under `<service-paths>`, hash content, use the hash as the rev. More robust to history rewrites; works in detached-HEAD CI; doesn't need git to be installed.

**Why rejected:** Adds ~seconds per deploy to walk and hash the trees (resolver/ alone has thousands of files via node_modules-equivalents that need to be filtered out). Forces a `.dockerignore`-style filter list per service. Git already maintains a content index — using it via `git log` is faster and more idiomatic.

### A2 — Ansible `stat` + `lookup('file', ...)` checksum

Hash each Containerfile + tracked source list with Ansible-native primitives. No external git dependency.

**Why rejected:** Same drawback as A1 (must enumerate files) plus the cardinality of "which files exactly are in the build context" duplicates what git already knows.

### A3 — Move build+save to a per-service hashed cache directory

`.cache/radiobox/images/<service>/<hash>.tar`. Skip the tag rename problem entirely.

**Why rejected:** Larger refactor; would break the existing `radiobox-<svc>-<tag>.tar` filename convention on the target, which is also used by the prune handler in `pi-image-cache-retention`. The tag-based scheme is the simpler intervention and lands the same outcome.

### A4 — Track digest of the *built* image instead of the source

`podman inspect <image>` produces an image digest. Use that as the tag suffix.

**Why rejected:** Chicken-and-egg — you can't know the digest until after you've built the image, but the whole point is to *skip* the build for unchanged services. The digest is useful as a verification step (does my locally-built digest match what's already loaded on the Pi?) but it's not the right primitive for the tag.

## Open questions

None blocking. Path map specifics may be refined during apply if a service builds from inputs not captured in the initial proposal — that refinement is a tasks-level edit, not a design change.
