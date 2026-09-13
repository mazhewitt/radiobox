# Gemma intent extraction degrades over long sessions on Ollama 0.31.1 (KV-cache contamination)

Status: wontfix (upstream) — UNPINNED to 0.32.5 on 2026-08-02; the flushes stay permanently (see "Update 2026-08-02"). History below.
Previously: ready-for-human — RE-PINNED to 0.30.8 (2026-07-06, user-approved; auto_update_enabled=0). NOTE the cache-state sensitivity exists on 0.30.8 TOO (exact-path A/B: post-suite state → play_live_radio(radio 1); fresh server → clarify window opens; temp 0.0, identical prompt). The clarify e2e now flushes the intent model (keep_alive:0 unload) before its turns and `make test-all` is fully green. Remaining: watch upstream for a KV-cache determinism fix; consider a minimal repro (needs accumulated session state — single-shot replicas don't trigger it). Prod (Mac Studio, 0.30.9, long-lived sessions) is exposed to the same class of drift — watch turn logs for garbage `query=` extractions.
Reported: 2026-07-06
Reporter: claude (found during catalog-from-podcast-directory task 7.1; root-caused after test-all Error 22)

## Symptoms (all same root cause, laptop dev Ollama 0.31.1, gemma4:e4b-nvfp4 MLX)

1. `follow-up-clarify-e2e.sh` class 3: vague "play the radio" no longer opens the
   clarify window — extraction hallucinates `play_live_radio(radio 1)` (3/3).
2. `make test-all` Error 22 at the womens-hour podcast e2e: `/listen` returned
   **404**. Turn trace: ASR heard `play woman's hour.` perfectly → scoped BBC
   extraction returned programme **"the radio"** (a phrase from EARLIER turns) →
   resolver searched garbage → on-demand ranker's own Ollama call timed out
   (`ollama_err POST /v1/chat/completions`; server log: `Request terminated:
   context canceled` ×33) → `below_min_plausible` → refused → 404.
3. "play the live lounge": extraction returned NoToolCall for a perfectly-heard
   transcript (opened clarify window instead of searching).

## Proof it's Ollama session state, not code

- Same WAV, 5/5 turns extracted **"the radio"** and 404'd.
- Restarted Ollama.app (clears server-side KV cache slots) — same WAV, 5/5
  extracted **"woman's hour"** and returned 200. No code/config change.
- One deliberate "play the radio" poisoning turn did NOT re-trigger it — the
  corruption accumulates over a long session; prime suspect is the many
  client-cancelled ranker requests corrupting cache slots
  (`~/.ollama/logs/server.log` shows `cache hit total=N matched=N left=1` on
  prompts whose query text differs mid-prompt).
- Short/long single-shot replicas via `/api/chat` extract correctly — the bug
  needs the accumulated session state, so a minimal upstream repro will be work.

## Timeline

- Until 2026-07-03 laptop was pinned to 0.30.8 (see memory
  `ollama-0309-mlx-toolcall-regression` — the 0.30.9 Xcode-26.5 MLX corruption
  saga). Unpinned 2026-07-03 after upstream fix verified for the TOOL-CALL bug.
- Ollama.app self-updated to **0.31.1 on Jul 4 06:41**.
- Last fully green test-all era: Jun 26 commits (on pinned 0.30.8).

## Workaround / decision needed

- **Immediate workaround:** restart Ollama.app before a `make test-all` run
  (clears the cache slots; extraction is then clean).
- **Durable options:** (a) re-pin laptop to 0.30.8 with
  `auto_update_enabled=0` (recipe in memory `ollama-0309-mlx-toolcall-regression`
  — app zip swap, sqlite toggle), or (b) A/B newer releases on an alt port with
  a long-session soak, or (c) minimal repro → upstream issue.
- Prod (Mac Studio) is pinned 0.30.9, auto-update off — no evidence of this
  there, but worth watching turn logs for garbage `query=` extractions.

## Related but separate (fixed 2026-07-06)

The resolver `warm()` vs gluetun race (empty catalog for 1 h after every stack
restart, sending all podcasts through Chromium and widening the flake surface)
is fixed in-repo: degraded start now retries the directory fetch every 60 s
(`resolver/src/catalog/refresher.ts`, tests in `catalogRefresher.test.ts`).

## Update 2026-07-14 (aggregator think:false work)

Two additional findings while landing the aggregator `think: false` flip:

1. **The follow-up decider was stochastic by construction, not (only)
   cache-flipped**: `GemmaDecider` called `chat_text` (temperature 0.2 —
   prose tuning) for a one-token classification, so borderline replies
   ("bbc, radio 4") flipped command↔unrelated between runs. Fixed in code:
   decider now uses `pick_skill` (temperature 0.0, num_predict 16).
2. **Session-state poisoning flips the vague-request extraction after as
   few as TWO LLM calls** — the script's original single top-of-run flush
   stopped being enough (class 1/4 window turns flipped to
   play_live_radio(radio 1) after class 3's two calls). The e2e now
   flushes inside `open_window()` and before every reply leg.

Upstream KV-cache determinism issue remains open; prod (Mac Studio,
long-lived) still exposed — the new `tool_call.salvaged_from_prose`
stderr line (radiobox-voice ollama.rs) gives Loki a counter for one
symptom class.

## Update 2026-08-02 — upstream WONTFIX; laptop unpinned to 0.32.5

**There is no upstream fix coming, so "wait for it" is dead as a plan.**
ollama/ollama#16860 "MLX prompt-cache restore can change deterministic output"
(opened 2026-06-22, our exact symptom — gemma4 MLX at temperature 0 changing
answers with cached prompt order) was closed 2026-06-26 by maintainer
@jessegross as **inherent, not a bug**: the amount of prompt that is cached
changes the batch size, a different batch size selects different kernels, and
different kernels give different floating-point results. His words: the cost of
making it deterministic (disabling caching or restricting kernels) "is too
significant for most use cases. We also don't plan to add a flag for this at
this time." The reporter's patch (`43345b3`, "mlx: disable unsafe prompt cache
restore") was never merged to main. MLX kernels are the least stable, GGUF-on-
Mac somewhat better, CUDA-GGUF similar to MLX.

**Consequence: `flush_intent_model` is permanent, not a workaround awaiting a
fix.** Do not remove the keep_alive:0 flushes from
`deploy/satellite/tests/follow-up-clarify-e2e.sh`.

**Version A/B run on the Fusion VM (2026-08-02)**, candidate 0.32.5 served from
an alt port (`:11435`) with the pinned 0.30.8 left on `:11434`, VM orchestrator
repointed via `/etc/radiobox/orchestrator.env`:

| arm | clarify e2e, flushes DISABLED | full `make test-all` |
|---|---|---|
| 0.30.8 (pinned) | 9/10 pass — 1 run flipped the vague request to a tool call | (green, historically) |
| 0.32.5 (candidate) | 10/10 pass | green, incl. the womens-hour podcast e2e |

Flushes are disabled for that arm by pointing `RADIOBOX_OLLAMA_URL` at a dead
port (`http://127.0.0.1:9`) — the flush curl fails silently and the script runs
unprotected. That is the only sensitive detector we have; note it only fires
~10% of the time, so 10 runs is weak evidence of "better", but it is solid
evidence of "not worse". A same-prompt repetition probe (N=20 identical vague
turns) does **not** drift — 20/20 opened the window on 0.30.8 — because the
cache hit is exact; the drift needs *heterogeneous* interleaved traffic, which
is why the 3-class e2e is the reproducer and a simple loop is not.

Tool-call smoke on 0.32.5 for the models the ORIGINAL 0.30.9 pin protected:
`charaf/qwen3.6-35b-a3b-coding-nvfp4-mlx` and `qwen3.6:27b-mlx` both return
clean `get_weather(city="Paris")` calls, `done_reason=stop`.

**Action taken:** `/Applications/Ollama.app` replaced with 0.32.5 (latest;
0.32.5 also fixes an MLX Metal bug affecting nvfp4 models, which ours are), and
`auto_update_enabled` deliberately left at **0**. The pin is now a
*known-good-version* pin, not a *don't-go-forward* pin: uncontrolled self-update
is what landed 0.30.9 and 0.31.1 on us unannounced, and since the drift class is
inherent, a future release can regress the balance again. Bump deliberately,
re-run the A/B above. Rollback: the 0.30.8 bundle is
`https://github.com/ollama/ollama/releases/download/v0.30.8/Ollama-darwin.zip`.

**Prod (Mac Studio) NOT touched** — still 0.30.9, auto-update off. Same
exposure as before, no worse; bump it separately if desired.

## Comments

**2026-09-13 (Claude, triage sweep):** `wontfix (upstream)` since 2026-08-02; archived 2026-09-13 rather than deleted because
the A/B method, the flush rationale and the rollback bundle URL are the only
record of them (memory `ollama-kv-cache-session-nondeterminism` points here).
