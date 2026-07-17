# Gemma intent extraction degrades over long sessions on Ollama 0.31.1 (KV-cache contamination)

Status: ready-for-human — RE-PINNED to 0.30.8 (2026-07-06, user-approved; auto_update_enabled=0). NOTE the cache-state sensitivity exists on 0.30.8 TOO (exact-path A/B: post-suite state → play_live_radio(radio 1); fresh server → clarify window opens; temp 0.0, identical prompt). The clarify e2e now flushes the intent model (keep_alive:0 unload) before its turns and `make test-all` is fully green. Remaining: watch upstream for a KV-cache determinism fix; consider a minimal repro (needs accumulated session state — single-shot replicas don't trigger it). Prod (Mac Studio, 0.30.9, long-lived sessions) is exposed to the same class of drift — watch turn logs for garbage `query=` extractions.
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
