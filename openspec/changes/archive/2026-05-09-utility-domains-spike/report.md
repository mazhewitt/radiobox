# Utility-domains-spike — outcome report

**Status:** Closed without full measurement. Recommendation taken via implementation, not via measurement.

**Date closed:** 2026-05-09

## What got done

- ✅ Corpus: 5 shopping-list fixtures + 6 timer fixtures recorded on the Jabra Chat 50 ([sounds/add-*.wav](../../../sounds/), [sounds/set-timer-*.wav](../../../sounds/)). `manifest-utility.toml` declares ground truth.
- ✅ Spike binary scaffold: [crates/radiobox-voice/examples/prompt_growth_smoke.rs](../../../crates/radiobox-voice/examples/prompt_growth_smoke.rs) built; configs A/B/C constants written.
- ✅ Parallel-race scaffold: [crates/radiobox-voice/spike/router_race/](../../../crates/radiobox-voice/spike/router_race/) binary built; regex grammar (15/15 unit tests pass); Ollama and Moonshine branches both implemented; race via `tokio::spawn` joins.
- ❌ Moonshine Base never actually installed on Mac Studio (task 3.1).
- ❌ Prompt-growth measurement runs (2.3, 2.4, 2.5) never executed.
- ❌ Parallel-race measurement run (4.6) never executed.
- ❌ Decision matrix never computed against measured numbers (5.2).

## What we did instead

We took **option A — "add as ordinary tools"** without first measuring the prompt-growth regression. The decision was driven by:

1. Operator preference for the simplest path that could possibly work (memory: `feedback_no_overengineering`).
2. The shopping-list integration was urgent enough that waiting for full measurement was friction with little upside — the fallback paths (parallel router) are larger projects that can be revisited if a regression actually shows up.
3. WhatsApp send infrastructure was already a settled call (memory: `reference_whatsapp_mcp`) — only the trigger surface was open.
4. Live ship-test on UTM and Pi (in [shopping-list-add](../shopping-list-add/proposal.md)) is the practical regression check: if `play_*` audio latency or accuracy noticeably degrades after the new tool is in the prompt, we'll feel it in daily use. To date no such regression has been reported.

## Outstanding questions (deferred)

- Prompt-growth regression on the audio path is **not measured**. If users start reporting that "Hey Jarvis, play Radio 4" feels slower than it used to, the spike binary still exists ([prompt_growth_smoke.rs](../../../crates/radiobox-voice/examples/prompt_growth_smoke.rs)); revive the corpus runs against configs A/B (today) and use the same decision matrix.
- Moonshine Mac-Studio numbers are still **not measured**. If the audio path regresses and adding more tools is on the roadmap (`set_timer` next), the parallel-router exit ramp is still on the table — the [router_race binary](../../../crates/radiobox-voice/spike/router_race/) is ready to run.
- The `set_timer` follow-up was punted entirely. It will face the same prompt-growth question one more tool down the line; that's a reasonable point to revive measurement before adding it.

## Recommendation captured retroactively

**Add as ordinary tools.** This is what shipped via [shopping-list-add](../shopping-list-add/proposal.md). The spike's investment in the corpus and the two scaffold binaries is not wasted — it remains as the regression-detection toolkit if the prompt grows further (timer, calendar, etc.) and the audio path needs to be re-measured.

## Files left in the tree

- `sounds/add-*.wav`, `sounds/set-timer-*.wav` — production-quality fixtures, kept for any future audio-corpus work.
- `sounds/manifest-utility.toml` — ground-truth manifest for the utility fixtures.
- `crates/radiobox-voice/examples/prompt_growth_smoke.rs` — kept as the prompt-growth measurement harness.
- `crates/radiobox-voice/spike/router_race/` — kept as the parallel-router prototype.

These files are intentionally *not* deleted on archive: they're the diff between "we explored and abandoned" and "we explored, abandoned, and erased the path back".
