# BBC resume after pause — prod incident 2026-10-10

Maz paused From Our Own Correspondent (FOOC, `b006qjlq`, episode `m0032qlf`)
at 15:36:51 UTC. About 53 minutes later they tried to resume it, and it took
five attempts in 70 seconds. Only the fifth, "play From Our Own
Correspondence", worked: it took the plain heard-aware path and resumed from
1167 s. Forty seconds later a stray wake with an invented transcript started
Spotify over it.

Loki window: 2026-10-10 16:29:40–16:32:40 UTC, Pi (`radiobox-pi`).

| Time (UTC) | Heard (ASR) | Outcome | Issue |
|---|---|---|---|
| 16:29:47 | "the job is resumed" | mangled ASR, routed to weather, teaching reply | — (ASR) |
| 16:30:01 | "hey, jarvis, resume" | `playback_control` resume (provider Bbc), resolver `POST /play` 404 in 3 ms, spoken error | **01** |
| 16:30:13 | "resume for my own correspondent" | classifier 0.54, LLM fallthrough, no tool call, teaching reply | — (see 01's Comments) |
| 16:30:24–32 | "play." then follow-up "from our own correspondent." | clarification asked; the answer was routed with `pending_kind=repeat_that` / `follow_up_decider=unrelated`, scoped bbc intent `ok=false`, silence | **03** |
| 16:30:50 | "play from our own correspondent where I left off" | programme found; `episode` = "where i left off" classified as a **topic**, `no_topic_match`, refused | **02** |
| 16:31:07 | "play from our own correspondence" | ✅ `play_latest`, `resume_from_s=1167` | — |
| 16:31:53 | "the weeknd, placebo, blur, daily mix, …" (~1.3 s capture) | invented transcript; Spotify "ALL SONGS BY THE WEEKND" replaced FOOC | **04** |

## Staging

1. **01** (ready-for-agent): bare "resume" on BBC uses the provider-named
   resume core. This is the headline bug: "resume" never works for on-demand
   BBC.
2. **02** (ready-for-agent, via OpenSpec promotion): "where I left off" as an
   episode selector. This changes the `episode-navigation` selector
   classification, so it goes through an OpenSpec change. It doesn't depend
   on 01; the two share no files.
3. **03** (needs-triage): the clarification answer is dropped. It needs
   diagnosis before a fix can be decided.
4. **04** (needs-triage): an invented transcript from a short capture started
   Spotify mid-programme. Related to `voice-turn-mixup/02`.

Loop-able now: 01, 02.
