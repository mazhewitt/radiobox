# Hand-off: gate the large-v3 ASR bump on the laptop (`make test-all`)

Status: ready-for-human — laptop gate green 2026-11-01; Studio deploy next. Written by the Studio
session that built the eval and made the change.

## What's on main (pushed)

| commit (first line) | what |
|---|---|
| `feat(turn-audit): prod-corpus ASR eval (radiobox-asr-eval) …` | eval tool in `tools/turn_audit` |
| `feat(turn-audit): asr-eval autogold + dev review queue` | |
| `feat(turn-audit): asr-eval run starts its own server …` | |
| `fix(asr): initial prompt as example commands …` | medium.en prompt, superseded by the last commit |
| `feat(turn-audit): asr-eval run-mlx adapter …` | non-whisper candidates |
| **`feat(asr): bump prod ASR to whisper large-v3 with its own example-command prompt`** | **the change to gate** |

The change is `openspec/changes/bump-asr-to-large-v3/` (read `proposal.md`
first; `tasks.md` §3 is this hand-off). Evidence is in `01-design.md` in this
folder. Short version: on 676 labelled prod commands, large-v3 with the new
prompt gets 598 right, against 577 for medium.en with a sentence prompt and 416
for prod today (medium.en, word-list prompt).

What changed that the VM legs exercise:
- `deploy/asr-vocabulary.txt`: new initial prompt (example commands, ends "Thank you.").
- `make asr-server-dev` now defaults to `~/.cache/radiobox/models/ggml-large-v3.bin`.
- `wake_phrase.rs`: fuzzy wake-prefix entry `thank you jarvis`.
- Prod-only: `mac_studios.yml` model pins → `ggml-large-v3` (deploy is on the Studio, not here).

## Your job (laptop)

1. `jj git fetch` and make sure the working copy is on the pushed main with no
   unrelated WIP (`jj status`). If main has moved, rebase onto it and rerun
   `make test-local`.
2. Download the model once (2.9 GiB; sha256 must be
   `64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2`):
   ```
   mkdir -p ~/.cache/radiobox/models
   curl -L -o ~/.cache/radiobox/models/ggml-large-v3.bin \
     https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3.bin
   shasum -a 256 ~/.cache/radiobox/models/ggml-large-v3.bin
   ```
3. Start the dev ASR server in its own terminal: `make asr-server-dev`. Check
   its log names `ggml-large-v3.bin` and that the prompt is the new one. The
   Fusion VM's orchestrator transcribes through this server, so test-all
   exercises the new model and prompt end to end. On an M5 Max laptop, expect
   roughly 250–350 ms per transcript; the deadline is 3,000 ms.
4. `make test-local`, then `make test-all`. Keep the lid open (lid-close sleep
   defeats `caffeinate -i`). Read the per-leg results, not just make's exit
   code.
5. **If a leg fails**, decide whether it's this change:
   - Rerun the failing leg once with `RADIOBOX_ASR_MODEL_PATH` pointed at the
     old medium.en weights and the old prompt
     (`git show 8fbe74a7:deploy/asr-vocabulary.txt`, the last commit before
     this work) to A/B it.
   - Transcript-shape coupling is the known risk: temp-0 gemma decisions (the
     follow-up decider and the picker) flip when the transcript's wording or
     punctuation changes. Casing can't change, because the ASR server lowercases.
   - The house fix is a deterministic regex pre-claim, not prompt hardening.
     TDD it, commit, and rerun.
   - If it's unrelated flakiness, follow the usual re-run rules and note it.
6. When test-all is green: tick `tasks.md` 3.1–3.2, add a short comment to
   this file with the date, the result and any fixes, commit, and push main.

## Not your job (on the Studio)

- `make deploy-macstudio`. The laptop has historically been unable to ssh to
  the Studio (192.168.1.117:22 times out), and the last green
  `deploy-macstudio` ran on the Studio itself (it needs `ssh-add` there). Maz
  runs it from a clean `jj workspace` on the Studio after you report green.
- Archiving the OpenSpec change (after the deploy is verified).

## Gotchas

- `make test-all` does not deploy. It drives whatever images are already on the
  VM. Nothing in this change touches VM images (ASR runs on the laptop), so
  `deploy-vm` is not needed.
- `test-all` needs `make asr-server-dev` running (it was the first thing to
  bite last time).
- The prompt file is shared by dev and prod. Don't edit it to make a test pass.
  Any prompt change must be re-measured with the eval on the Studio
  (`radiobox-asr-eval run … --prompt-file`, data in
  `/usr/local/var/radiobox/turn-audit/asr-eval/`).
- Known, not a failure: "The World This Weekend" is transcribed "the world this
  weeknd" ("The Weeknd" is in the prompt). If a BBC resolution leg names that
  programme, that's the cause. Report it, don't patch the prompt.

## Comments

- 2026-11-01 (Maz, via Claude, laptop): **`make test-all` green on large-v3, no fixes
  needed.** Every leg passed: cargo 71 suites / 0 failed, resolver vitest 1,199,
  contracts 25, satellite pytest 426 (4 skipped), turn_audit 175, shell gates; VM
  verify probes all pass; VM e2e all pass (wake fixture, play/stop, live radio,
  In Our Time, Woman's Hour, podcasts, follow-up clarify classes 3/1/4 on real
  Gemma, episode offer, stepping and topic legs a–c). The sha256 matched. The laptop
  ASR log shows 46 real turn transcripts during the VM legs, all through
  `whisper.cpp/ggml-large-v3` with the new prompt: p50 343 ms, p95 392 ms, max
  722 ms (deadline 3,000 ms). No transcript echoed the prompt or its "Thank you.".
  Deviations from the steps above:
  - **main had diverged.** The laptop held 5 unpushed commits (Shelly Basic auth,
    weather fallback, Shelly secret, e2e SIGPIPE, their scratch filing) on
    `8fbe74a7`. Rebased onto this hand-off (`983b8372`) with no conflicts; the gate
    ran on the rebased tip and they go up with this push.
  - **`deploy-vm` was needed after all.** "Nothing touches VM images" isn't true:
    `wake_phrase.rs` is orchestrator code. The VM was running orchestrator
    `8d110a7`; deployed the rebased tree first (orchestrator image `7b66c30`).
  - **The VM's IP had drifted** to `192.168.158.131` (`.129` in `~/.ssh/config`
    and `/etc/hosts`, same host keys). Ran with `VM_HOST=192.168.158.131`; the
    pinned config is not fixed.
  - **A stale `asr-server-dev` on medium.en** (started 2026-10-30) was holding
    :8645, so the gate would have run the old model; stopped it and restarted
    on large-v3.
- **Deploy order on prod.** `deploy-macstudio` only ships the ASR server. The
  `thank you jarvis` wake strip reaches prod only via `make update-pi`, from a
  clean workspace. Until the Pi has it, the ~3/595 commands that large-v3
  prefixes "thank you jarvis …" (per `01-design.md`) reach the Pi orchestrator
  unstripped. Run `update-pi` with, or before, `deploy-macstudio`.
