# On-demand search accuracy — asked vs served

Umbrella for the 2026-07-12 investigation into what BBC programme searches were
asked for vs what got played. Four slices, in impact order:

1. [[01-ranker-dead-thinking-timeout]] — **ready-for-agent** — the LLM ranker
   has a 100% failure rate in prod (nvfp4 thinking ~10 s vs 8 s timeout);
   every ambiguous query blind-plays merged index 0.
2. ~~02-fallback-rate-alerting~~ — **done** — promoted and archived as
   `openspec/changes/archive/…-add-rank-fallback-alerting`; alert live on
   aduki-nas.
3. ~~03-unify-scoring-close-loopholes~~ — **done** — promoted and archived as
   `openspec/changes/archive/2026-07-12-unify-candidate-scoring`; one
   resolver-owned symmetric Unicode-aware scorer, single-token and
   script-stripping loopholes closed (FIT ज़िंदगी now scores 0.5, never
   auto-plays).
4. [[04-confirm-the-guess]] — **needs-triage** — "Did you mean X?" over the
   plausible-but-not-certain band instead of auto-play/blind fallback.

A fifth fix already has its own specced issue: bare music names ("miles david")
should route to Spotify via the catalog probe —
`.scratch/on-demand-catalog-index/02-provider-routing-index-probe.md`
(ready-for-agent).

## Evidence — Pi prod logs, 2026-06-12 → 2026-07-12 (Loki, `on-demand ranked`)

| Asked (post-ASR) | Served | Verdict | Path |
|---|---|---|---|
| more or less (×2) | More or Less | ✓ | catalog_short_circuit |
| miles david | Loose Ends (episode blurb contains "Miles From Kinshasa") | ✗ | fallback → index 0 |
| nioni. | refused | ✓ correct refusal | low_confidence |
| pm (×2) | PM | ✓ (index 0 happened to be right) | fallback → index 0 |
| the charge of his death | Poetry Extra — The Charge of the Light Brigade | ~ plausibly right | fallback → index 0 |
| the today programme | Farming Today | ✗ (wanted Today) | fallback → index 0 |
| for my own correspondent | From Our Own Correspondent | ✓ (lucky index 0) | fallback → index 0 |
| the world this weekend | The World This Weekend | ✓ | fallback → index 0 |
| the fit programme | FIT ज़िंदगी | ✗ (ASR mishear of "food programme"; user retried) | catalog_short_circuit, score 1.0 |
| the bbc food programme | The Food Programme | ✓ (the retry) | catalog_short_circuit |
| the food chain | The Food Chain | ✓ | catalog_short_circuit |

Every `fallback_deterministic` line carries
`ollama_err=Some("POST http://192.168.1.117:11434/v1/chat/completions")` —
see slice 1. Run uncapped, the ranker model picks the right answer for the
misses above, so slice 1 alone fixes most of them.

Deliberately NOT proposed: a rewrite. The tier-1-catalog → tier-3-browser →
deterministic-score → LLM-tie-break architecture (archived changes
`2026-05-05-on-demand-candidate-ranking`, `2026-07-07-catalog-from-podcast-directory`)
is sound and well-tested; the failures are one operational gap and two scoring
details.
