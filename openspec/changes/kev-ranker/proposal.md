## Why

When the box cannot tell which BBC programme the user meant, a Gemma call (the on-demand ranker) picks one title from a shortlist. Gemma will rarely say "none of these", so it plays the wrong programme: 26 of 88 calls in the spike ("miles david" played Front Row, "taylor swift" played Swift Justice). It also returns only an index, so the box has no confidence to act on.

Kev-4B is a small classifier model (a "decision model": it picks one option from a list and returns a probability for each, with no text generated). On the prod Mac Studio it played a wrong programme 2 times in 88, refused 18 of 20 queries that should be refused, and answered in 52 ms at p95. Maz decided on 2026-11-24 to use it for the ranker only (`.scratch/kev-decision-model/01-kev-for-classification-calls.md`, "Refined 2026-11-24"). This is step 1 of the decision ladder (`.scratch/decision-ladder/README.md`, "Decided 2026-11-24", D6).

## What Changes

- **The ranker call moves from Gemma to Kev-4B.** The orchestrator asks Kev one multiple-choice question over the shortlist titles plus a `none` option. The follow-up decider and the skill picker stay on Gemma.
- **Three bands on Kev's top-choice probability (p).** p ≥ 0.6 plays. 0.4 ≤ p < 0.6 asks "I'm not sure. Did you mean A, B, or C?" through the existing `PickFrom` follow-up window. Below 0.4, or a top choice of `none`, refuses. Both thresholds are settings.
- **No window, no ask.** On a channel that cannot open a follow-up window (`/say`, WhatsApp), or on a turn that is itself a follow-up, a mid-band match is refused, as an ambiguous match is today.
- **Kev unreachable keeps today's error path.** Ask when a candidate cleared the plausibility floor, refuse otherwise. The box never falls back to the Gemma ranker.
- **Every ranker log line carries p and the band**, so the thresholds can be re-cut from real turns.
- **A new Studio service.** One Kev instance runs as a launchd daemon on the Mac Studio and serves the LAN. Prod (the Pi) and `make test-all` (the dev VM) share it. `make test-local` needs no Kev: it replays a fixture captured from the spike cases.
- **The ranker liveness probe and its Grafana alert now watch Kev.** The probe also checks that Kev serves at the pinned temperature, because the thresholds depend on it.
- **BREAKING (spec):** "The ranker's pick plays at any score" is removed. A ranker pick now has a probability floor.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `content-resolution`: the ranker's request and answer shape, the play/ask/refuse bands, a third confirmation trigger (`unsure`), the probability on the rank log line, the refusal rules, and what the ranker liveness probe checks.

## Impact

- **Phase and targets:** Phase 2. Tier 1 and Tier 3 on-demand resolution only; live radio is not touched. Targets: mac-studio (new Kev service), the Pi and the dev VM (orchestrator config).
- **Rust:** `crates/radiobox-voice/src/ranker.rs` (a Kev client beside the Gemma one), `crates/radiobox-orchestrator/src/on_demand.rs`, `ranking.rs`, `ranker_probe.rs`, `config/subsystems.rs`, `server.rs`. `skills/bbc.rs` reuses its `PickFrom` path unchanged.
- **Deploy:** a new Ansible role and launchd plist on the Studio (Python, run with `uv`, on MLX), new `orchestrator.env.j2` lines and inventory values, a reachability check in verify, and new runbook text on the existing ranker alerts.
- **New dependency:** Kev (`github.com/jaredpalmer/kev`, Apache-2.0) at a pinned commit, plus about 9.3 GB of RAM on the Studio.
- **Not changed:** the resolver, the satellite, the resolver contract fixtures, the `rank_path` value set, and the `log-aggregation` alert rules.
