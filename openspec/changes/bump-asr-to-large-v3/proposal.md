## Why

The family still often isn't understood (`m5-ultra-studio-upgrade/01`). The
M5 Ultra Studio removes the latency reason medium.en was chosen, and a new
eval built from prod wake clips (`.scratch/asr-prod-corpus-eval/01-design.md`)
measured candidates on the audio prod's ASR actually hears. It has 805
labelled clips: a 100-clip holdout and 206 dev clips labelled by hand, plus 499
auto-labelled where Gemini agreed with a whisper model.

Commands right, out of 676 (and out of the 177 labelled by hand):

| ASR config | all 676 | hand 177 | p50 / p95 ms (M5 Ultra, gRPC) |
|---|---|---|---|
| medium.en + word-list prompt (prod before this change) | 416 | 83 | 156 / 203 |
| medium.en + sentence prompt | 577 | 116 | 148 / 192 |
| **large-v3 + its sentence prompt (this change)** | **598** | **129** | 247 / 302 (281 / 345 under gemma load) |

Two separate findings drive the change:

1. **Prompt shape.** The satellite's 600 ms ASR preroll often clips the "hey"
   off "hey jarvis", so whisper hears "ey jarvis" and writes "javascript",
   "chavez" or "my job is". An initial prompt written as example commands
   ("Hey Jarvis, play Radio 4. …") restores that context; a bare word list
   doesn't. Whisper also echoes the prompt into near-silence, so the prompt must
   contain no sentence that would be harmful as an invented command, and must
   end on "Thank you.", which the orchestrator already treats as a terminal
   courtesy phrase.
2. **Model.** With prompts tuned, large-v3 beats medium.en on the hand-labelled
   commands, 21 vs 7 discordant (p = 0.013). turbo, and every non-whisper
   candidate tried (Parakeet TDT v2/v3 incl. FluidAudio/ANE, Granite Speech 5.0
   2B/470m, Moonshine, SenseVoice), scored at or below medium.en.

large-v3 continues the prompt's closing "Thank you." into a clipped wake
phrase ("thank you jarvis stop."). The wake strip doesn't know that prefix,
so the fuzzy wake-prefix table gains a `thank you jarvis` entry.

## What Changes

- `deploy/ansible/inventory/group_vars/mac_studios.yml`: the four model pins
  move to `ggml-large-v3` (sha256 `64d182b4…d1e2`, matching HuggingFace's LFS
  oid). medium.en weights stay on disk for rollback.
- `deploy/asr-vocabulary.txt`: example-command prompt ending "Thank you.", with
  "BBC World Service" as a name rather than a "play …" sentence.
- `crates/radiobox-orchestrator/src/wake_phrase.rs`: `["thank", "you", "jarvis"]`
  fuzzy entry, with tests for the strip and for the composed courtesy decision.
- Dev parity: `make asr-server-dev` and `deploy/fusion/setup-host.sh` default to
  large-v3. The model download timeout goes 900 → 1800 s for the 2.9 GiB file.
- `RADIOBOX_ASR_TIMEOUT_MS` is unchanged (3000 ms).

## Risk

- **Transcript-shape coupling** (memory: asr-model-bump-llm-decider-coupling).
  A model or prompt change can flip temp-0 LLM decisions. The server lowercases
  every transcript, so casing can't shift, but punctuation and wording can.
  Gate: `make test-all` (follow-up-clarify and picker legs) on the Fusion VM
  with `make asr-server-dev` serving large-v3 and this prompt.
- **Prompt echo.** Command-shaped echoes on the 805 clips: 5, the same as
  medium.en with its prompt. Three are the "thank you jarvis" prefix the new
  table entry strips. One is a cut-off "play" that becomes "play radio 4",
  and one is "please word service" heard as "play world service".
- **"The World This Weekend"** (BBC programme) is written as "the world this
  weeknd" by every prompted whisper config, because "The Weeknd" is in the
  vocabulary. Follow-up: confirm the BBC resolver still finds it.

## Rollback

One-commit revert of the four model group_vars and `deploy/asr-vocabulary.txt`,
then `make deploy-macstudio`. The medium.en weights remain at
`/usr/local/var/radiobox/models/ggml-medium.en.bin`. The fuzzy-table entry is
harmless under medium.en and can stay.
