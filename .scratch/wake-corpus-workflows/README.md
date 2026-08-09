# Wake-corpus agent workflows

Design series answering "is any of the false-activation plan worth a
multi-agent workflow?" (asked 2026-08-09). Verdict: **three places pay, the
rest don't.** Each paying design is recorded concretely enough for a future
session to lift straight into a Workflow script. Parent programme:
`.scratch/wake-false-activation-reduction/`.

## Where workflows pay

| # | File | What | Pattern |
|---|------|------|---------|
| 01 | [Label adjudication](01-label-adjudication-workflow.md) | Parallel judge per heuristic/ASR-disagreement clip, adversarial second vote on FALSE labels | fan-out + asymmetric adversarial verify |
| 02 | [False-wake taxonomy sweep](02-false-wake-taxonomy-sweep.md) | Multi-lens analysis of the labelled false corpus — name what actually triggers us | multi-modal sweep + synthesis + completeness critic |
| 03 | [Retrain-eval-report pipeline](03-retrain-eval-report-pipeline.md) | Recurring corpus → labels → retrain → ROC-compare → memo run | staged pipeline, agent stages embedded in scripts |

## Where they don't (decided — don't re-litigate without new facts)

- **Replay harness knob sweep**: pure deterministic compute (486 clips ×
  ~12 configs, frame-by-frame). A script. Agents add nothing but cost.
- **The implementation tasks** (labelling script, replay harness, training
  script, satellite verifier plumbing): disjoint files but a shared satellite
  test suite — parallel implementers collide on test runs, and the repo
  convention for parallel work is **jj workspaces, not git worktrees**
  (CLAUDE.md), while Workflow's `isolation: worktree` creates git worktrees
  on this jj-colocated repo. Use the existing scratch-loop / single
  implementer dispatch; the programme's bottleneck is data and live-soak
  weeks, not code throughput.
- **The ship/no-ship operating-point decision** (end of the offline sweep):
  one critic-agent pass over the decision memo. A judge panel is
  over-engineering for reading a knee off one ROC.

## Cross-cutting constraints (bind all three designs)

1. **Agents can't hear.** Every workflow starts with a deterministic
   feature-extraction stage (script, no agents) that materialises one JSON
   per clip: local mlx-whisper transcript, wake confidence, VAD stats
   (`vad_speech_ms`, endpointed), span timeline ±20 s (dispatches, retries,
   what TTS spoke), hour-of-day, playback state, inter-wake gap. Agents
   consume JSON only. Whisper runs on the laptop (per
   voice-turn-audit-workflow memory — avoid the CLI batch mode, the
   `_c<conf>` filename suffix breaks its output naming).
2. **Privacy gate — DECIDED 2026-08-09: approved.** Mazda OK'd wake-clip
   *transcripts* going to the Claude API (clips themselves still never leave
   the NAS/LAN; whisper stays local). Scope of the approval is transcripts +
   derived features in agent prompts — raw audio going anywhere off-LAN
   would be a new decision.
3. **LAN-bound.** The NAS is LAN-only; none of these can run as cloud
   scheduled routines. Local invocation (manual or /loop) only.

## Sequencing vs the parent series

Parent 02's *scripts* (feature extraction, span-join labeller, replay
harness) are prerequisites here, not products of these workflows. Order:
build parent-02 scripts (scratch-loop) → run 01 (adjudication) to finish
`labels.csv` → run 02 (taxonomy) on the false set → offline knob sweep +
verifier training (parent 01/03, scripts) → 03 recurs monthly after the
verifier ships.
