# "Play <song> by <artist>" with no provider named plays an unrelated BBC programme

Status: needs-triage
Reported: 2026-11-24
Reporter: mazda (via the 2026-11-23 Spotify session, `.scratch/spotify-track-play-refused-silent/01-track-play-refused-nothing-plays.md`)

## What happened (Pi, 2026-11-23 18:49:53 UTC, turn `af61b6cf`)

Heard: "play generals and majors by xtc" (a song; "on spotify" not said).

- `orch.catalog_probe`: `below_threshold`, score 0.33 — the BBC index did not know it.
- Picker: classifier chose `bbc` at confidence 0.992.
- On-demand ranker (`llm_ranked`, gemma4:e4b-nvfp4): picked index 17, **"The World
  Tonight — Major Western powers condemn Israel's West Bank settlement project"**,
  reason "This title mentions 'Major' in a context related to the query."
  `below_min_plausible=true`, `confirm_trigger="none"`.
- It played. The turn took 18.7 s; the next utterance was "stop".

## Why it matters

Three things each let it through: a failed catalog probe did not weaken the BBC route;
"<title> by <artist>" is not treated as a music shape; and a pick the scorer itself
marked below minimum plausibility was played without a confirm. The README records the
Spotify elimination default as deliberately deferred, and the Kev-4B ranker spike
(2026-09-30, wrong play 2% vs 30%) targets the third.

## For triage

- Should `below_min_plausible` + an LLM pick confirm ("Did you mean …?") or refuse,
  rather than play?
- Should "play X by Y" with a failed catalog probe go to Spotify?

## Comments

**2026-11-24 — second instance, same evening.** 18:54:21 UTC, turn `f6f8b297`: heard
"play bob" (said: "volume up" — the ASR prompt bias,
`.scratch/asr-initial-prompt-play-bias/01-volume-commands-heard-as-play.md`). Probe
`below_threshold` 0.33, classifier `bbc` 0.9993, ranker picked "Travels with Bob"
("a direct match for the query 'bob'"), `below_min_plausible=true`,
`confirm_trigger="none"`. Played, 11.8 s. A one-word query that the catalogue does not
know, played without a confirm.
