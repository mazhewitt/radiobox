# voice-tiered-asr — parked

Status: **parked, never executed**. Archived without delivery on 2026-05-09.

## Why this change is being parked, not implemented

This change proposed a tiered audio path — Moonshine Medium MLX → deterministic
rule layer → Gemma fallback — to bring closed-set wake-to-music latency from
~2.5 s warm down to ≤ 300 ms. It also moved the orchestrator off the Pi onto
the Mac natively so MLX could run in-process.

The trigger for opening it was a +2 s "voice.intent" warm budget that felt
fragile when adding new utility domains (timers, shopping list). The companion
spike [`utility-domains-spike`](../2026-05-09-utility-domains-spike/) was
opened in parallel to ask the cheaper question first: *does prompt growth
actually regress the audio path enough to need a different architecture?*

The utility-domains-spike measurement (`prompt-growth-{A,B,C}-*.json`,
2026-05-09 dev-laptop run) answered the question:

| Config (audio corpus, 50 utterances) | Median | p95 | Real accuracy |
|---|---|---|---|
| A — today's prompt | 658 ms | 2085 ms | 49/54 |
| B — A + `set_timer` + `add_to_shopping_list` tools | 695 ms (+37) | 2257 ms (+172) | 49/54 |
| C — B + 4 utility few-shots | 690 ms (+32) | 2788 ms (+703) | 49/54 |

Median regression on the closed-set hot path is +32–37 ms — well under the
100 ms "ship as tools" threshold from the spike's decision matrix. The p95
inflation in C is concentrated on long-tail `search_*` and programme calls,
**which the tiered architecture also can't avoid**: search and programme
play_audio have open-vocabulary arguments, and Moonshine Base's WER on
open-vocab text isn't recoverable by regex (per the
[pi-asr-spike report](../2026-05-07-pi-asr-spike/report.md) — no per-token
confidence, transcript errors masked silently). So those calls would still
fall through to Gemma in the tiered design. The "tier" only helps closed-set,
where there's barely any regression to fix.

In short: the architectural problem voice-tiered-asr was solving turned out
not to exist at the magnitudes assumed in its proposal.

## What was done before parking

- Phase 0 spike script committed (`scripts/spike-moonshine-medium.py`,
  commit `e501347`) — never executed against any host. Removed at archive
  time.
- The `scripts/README.md` entry for that script — also removed.
- No `radiobox-asr` crate, no rule matcher, no launchd unit, no `intent()`
  edits. Phases 1–3 never started.

## When to re-open this

Re-open if any of the following hold:

1. Real-mic warm wake-to-music latency on the deployed Mac Studio + Pi path
   feels noticeably worse than the May-2026 baseline despite the VAD-endpoint,
   satellite-local-ack, and Piper-thinking-phrase changes that have already
   shipped.
2. The MCP / utility tool surface grows past ~3 new domains and the long-tail
   p95 starts crossing a felt-bad threshold (~3 s) in real use.
3. A measured Mac-Studio Moonshine warm number lands materially below the
   current Gemma-on-closed-set median (~600 ms), making the parallel-router
   shape suddenly cheap to build.

If re-opened, the design notes in this proposal still apply — particularly
the Moonshine **Base** vs **Medium** choice, the `mlx-rs` vs Python-sidecar
escape hatch, and the open-vocab → fallback routing rule. The
`useful-moonshine-mlx` install path documented in
[scripts/spike-moonshine-medium.py](https://github.com/anthropics/) (commit
`e501347`, since removed) can be recovered from git history.

## Files removed at archive time

- `scripts/spike-moonshine-medium.py`
- `scripts/README.md` § "spike-moonshine-medium.py"
