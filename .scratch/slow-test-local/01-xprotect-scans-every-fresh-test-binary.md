# `make test-local` takes ~1 h after any Rust change — XProtect scans every freshly linked test binary

Status: done (2026-09-29/30) — two causes, both fixed: XProtect first-exec scan (Developer Tools exemption for VS Code + Terminal; fresh exec now ~3 ms) and, the larger half, 2.3M orphaned debuginfo `.o` files in target/debug/deps (`[profile.dev] debug = false`, 4d9f7442) — was: needs-triage
Reported: 2026-09-29
Reporter: Claude (observed during the architecture-debt-survey scratch-loop workflow, wf_ce367fe9-ad8)

## Description

On the laptop, a `make test-local` run that follows a Rust edit takes about an
hour. The Rust tests themselves take under a minute. Nearly all the wall-clock
time goes on macOS's malware scanner checking each new test executable the
first time it runs.

Effect: the architecture-debt-survey scratch-loop workflow spent about 15 h
landing 5 units. Each Rust unit runs the gate 2–4 times (implementer, gate
stage, mutation, retry). Unit 06-A deleted one unused field; its implementer's
`make test-local` ran 21:33 → 22:34 (61 min). The gate stage's re-run straight
after, on the same already-scanned binaries, took about 4 min.

## Evidence (2026-09-29 ~07:50)

- `cargo test` (pid 43098) had been running 55 min at 0.0% CPU. Its child
  `target/debug/deps/waste_collection_mr_green_e2e-86f00d475c305167` (41 MB)
  sat at 0% CPU for 40+ s, while `XprotectService` ran at ~40% CPU.
- The per-binary `finished in` times in `/tmp/scratch-loop-gate.log` sum to
  well under a minute. The largest is 8.09 s (orchestrator unittests), and every
  other binary is ≤ 3.1 s. The hour is spent between binaries.
- A Rust change relinks every test binary in the crate, so each one is a new
  executable (new hash) and gets scanned again. `crates/*/tests/*.rs` = 54
  integration-test files, plus the lib and bin unittest binaries (59 `Running`
  lines in the gate log), at roughly 30–60 s each ≈ 1 h.
- Python, Ansible and resolver-only changes don't relink, so they don't pay this cost.
- Same mechanism as memory `macos-fresh-exec-stall-breaks-stub-tests`: the
  first exec of a fresh executable stalls 20–75 s, and that also times out the
  deploy-lib stub tests.
- Claude Code runs under VS Code here (`TERM_PROGRAM=vscode`).

## Options

1. **Developer Tools exemption (human, System Settings — try first).**
   Privacy & Security → Developer Tools → add Visual Studio Code and Terminal.
   Processes they spawn skip the first-run scan. This is the standard cure for
   slow `cargo test` on macOS, but it is **not yet proven on this machine**. It
   probably needs VS Code restarted, which kills any running Claude session or
   workflow, so apply it between runs.
2. **Fewer test binaries (code).** Fold `crates/radiobox-orchestrator/tests/*.rs`
   into one integration-test crate (`tests/it/main.rs` with one `mod` per
   current file). One binary gets scanned instead of about 50, and linking gets
   cheaper too; this is common Rust practice.
   Cost: one large diff, a shared compile unit for all integration tests, and
   losing `cargo test --test <name>` granularity (`cargo test --test it <mod>::`
   replaces it). Worth doing even if option 1 works, because every contributor
   and the CI box would otherwise need the exemption. **Needs a decision.**
3. **Workflow redundancy (scratch-loop).** The implementer and the gate stage
   both run the full `make test-local`. Once option 1 or 2 lands, the rescan
   cost disappears and this matters much less. Don't change it before then.

## Measurement (to close this or pick option 2)

Before and after option 1, from the Claude/VS Code terminal:

```
touch crates/radiobox-orchestrator/src/lib.rs
cargo test -p radiobox-orchestrator --no-run > /tmp/build.log 2>&1
/usr/bin/time -p cargo test -p radiobox-orchestrator > /tmp/t.log 2>&1; echo EXIT=$?
```

Before: expect tens of minutes, with test processes at 0% CPU and
`XprotectService` busy. Fixed: about 1 min. Also time a fresh stub exec
(`d=$(mktemp -d); printf '#!/bin/sh\nexit 0\n' > $d/x; chmod +x $d/x; time $d/x`),
which should drop from 20–75 s to under 0.1 s.

## Comments

- 2026-09-29 (Claude): Maz added VS Code and Terminal under Developer Tools
  (option 1). It's not effective yet for the process tree started before the
  change: a fresh stub exec from the running Claude session still took 48.4 s,
  with XprotectService busy. Expected, since the exemption attaches when the
  app launches. Re-run the Measurement section after VS Code has been
  restarted (after the architecture-debt workflow wf_ce367fe9-ad8 finishes;
  restarting would kill it). Close as done if the stub exec is under 0.1 s and
  the relinked orchestrator run is about 1 min; otherwise take option 2 to Maz.

- 2026-09-30 (Claude): **closed.** Option 1 (Developer Tools exemption) took effect after the VS Code restart: a fresh executable's first exec dropped from ~48 s to ~3 ms. That was only half the ~1 h, though. The rest was compile time: `target/debug/deps` held 2.3M orphaned `.o` files (169 GB) from macOS `split-debuginfo=unpacked`, and every rustc/link invocation paid for the directory size. Fixed by `[profile.dev] debug = false` plus `cargo clean --profile dev`, and by dropping the duplicate `cargo test -p radiobox-orchestrator --lib contracts` leg from `deploy/test-all.sh` (4d9f7442). Measured `make test-local`: 168 s cold, 137 s after an orchestrator edit; `target/debug/deps` steady at ~1.5k files. Effect on the scratch-loop workflow: 11-B took 32 min end to end including a retry round, vs ~1.6 h per unit before. Option 2 (fold the orchestrator integration tests into one binary) is not needed. If the gate creeps back up, check `ls target/debug/deps | wc -l` first (healthy ≈ 1–2k).

