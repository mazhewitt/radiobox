# Piper TTS image can't be built from scratch: Cargo.lock is dockerignored and apt cargo is 1.75

Status: needs-triage
Priority: high (latent: any cold build fails, e.g. a fresh hotfix workspace or a lost image cache)
Reported: 2026-10-10
Reporter: Claude, found during the whatsmeow 405 hotfix (whatsapp-bridge-stability/06)

## Symptom

`make deploy-vm` from a fresh `~/radiobox-hotfix` jj workspace (empty
`.cache/radiobox/images/`) failed while building `radiobox-piper:v1.0.0-cbd0002`:

```
RUN cargo build --release
error: failed to parse manifest at `.../hyper-util-0.1.21/Cargo.toml`
  feature `edition2024` is required ... not stabilized in this version of Cargo (1.75.0)
```

Main and the Pi only keep working because a tar for that tag is cached
(`.cache/radiobox/images/radiobox-piper-v1.0.0-cbd0002.tar`, built 2026-09-20).
The hotfix got past this by seeding its cache from main's tars.

## Root cause (two compounding defects)

1. **`tts/.dockerignore` excludes `Cargo.lock`.** `cbd0002a` (2026-09-20, "commit
   Cargo lockfiles") committed `tts/Cargo.lock` but never removed it from the
   ignore list. So every build re-resolves to the newest crates. The committed lock pins
   `hyper-util 0.1.20`; the build pulled `0.1.21`, which needs edition 2024.
2. **The builder uses Ubuntu 22.04's apt `cargo` (1.75).** Even with the lock in
   the context, `tts/Cargo.lock` is `version = 4`, which needs cargo ≥ 1.78. So
   un-ignoring the lock alone won't fix it.

## Fix sketch

- Remove `Cargo.lock` from `tts/.dockerignore`; build with `cargo build --release --locked`.
- Replace apt `cargo` with a pinned rustup toolchain in the `ubuntu:22.04`
  builder (e.g. `rustup-init -y --default-toolchain <pinned> --profile minimal`).
  Keep the builder on 22.04: the runtime stage is `ubuntu:22.04`, and a
  `rust:*-bookworm` builder would link against a newer glibc (2.36 vs 2.35).
  Alternatively, move both stages together.
- Add a guard test, like the other deploy-lib checks, asserting that no
  `.dockerignore` excludes a committed `Cargo.lock`.
- Check the other images for the same pattern. Only `tts/.dockerignore` lists
  `Cargo.lock` today.

## Acceptance

- `podman build --platform linux/arm64 -f tts/Containerfile tts/` succeeds with
  no image cache, and the resulting binary uses the locked crate versions.

## Related hotfix-workspace landmine (same session)

`satellite/src/radiobox_wakeword.egg-info/` is tracked, and the committed
`SOURCES.txt` is stale (missing `tests/test_wakeword_verifier_hook.py`, added in
196a91f). Every `make test-local` regenerates it, which dirties `satellite/`.
The wakeword image tag then gets `-dirty-<epoch>`, and a deploy rebuilds and
ships about 630 MB and restarts wakeword for no reason. Fix: untrack `*.egg-info/`
and add it to `.gitignore`.
