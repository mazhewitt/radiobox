# Vendored upstream WhatsApp bridge — provenance

This directory is a **verbatim copy of one subdirectory of an upstream commit**.
Nothing here is Radiobox code; do not edit these files. Radiobox changes go in
`deploy/whatsapp/patches/` (a `git apply`-ed patch plus added `radiobox_*.go`
files), applied on top of this tree at image build time.

| | |
|---|---|
| Upstream repo | <https://github.com/verygoodplugins/whatsapp-mcp> |
| Upstream commit | `ba186471a057da8fa9c908e2e3edfcf9f483acc1` (`chore(main): release 0.2.0 (#48)`, 2026-04-22) |
| Vendored on | 2026-09-22 |
| Licence | MIT (see `LICENSE`, copied from the same commit) |
| Vendored size | ~148 KB (7 files) |

## Why vendored rather than fetched

Upstream force-pushed `main` on 2026-08-28 and `ba18647` is no longer reachable
from any branch or tag. A `git clone` + `checkout` fails outright
(`reference is not a tree`); a `git fetch --depth 1 origin <sha>` still works
only because GitHub serves orphaned commits — one upstream garbage collection
away from an unbuildable image, and the failure lands mid-`deploy`, aborting
everything after it. See
`.scratch/whatsapp-bridge-stability/05-upstream-pin-orphaned-by-history-rewrite.md`.

## What is vendored, and what is not

Vendored: `whatsapp-bridge/` (the Go bridge — the only part the image builds)
and the upstream `LICENSE`.

Not vendored: `.git`, the `whatsapp-mcp-server/` Python FastMCP half, docs,
CI config, and everything else at the upstream top level. The Radiobox image
has never used any of it.

**`whatsmeow` is not vendored.** The bridge's WhatsApp library is pinned
separately and bumped at build time by `WHATSMEOW_VERSION` in
`deploy/whatsapp/Containerfile` (`go get` + `go mod tidy`), because WhatsApp
hard-rejects stale clients with "Client outdated (405)" independently of the
bridge version. This means the vendored `go.mod` / `go.sum` are upstream's and
are rewritten inside the build; they are kept as vendored so the tree is a
faithful copy of the commit, not because they are what gets compiled.

## How this tree was produced

```bash
# in a scratch directory outside the repo
git init -q .
git fetch -q --depth 1 https://github.com/verygoodplugins/whatsapp-mcp.git \
    ba186471a057da8fa9c908e2e3edfcf9f483acc1
git checkout -q FETCH_HEAD

# then, from the repo root
cp -R <scratch>/whatsapp-bridge deploy/whatsapp/upstream/whatsapp-bridge
cp    <scratch>/LICENSE         deploy/whatsapp/upstream/LICENSE
```

To take a new upstream version, see "Bumping the upstream bridge pin" in
`deploy/whatsapp/README.md`. A bump is a **re-vendor**, not just an edit to
`whatsapp_bridge_commit_sha` in `deploy/whatsapp/upstream.yml`.
