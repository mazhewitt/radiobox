# "Play <song> by <artist>" with no provider named plays an unrelated BBC programme

Status: ready-for-human (2026-11-29: counted on a month of logs, see "## 2026-11-29" below; one decision for Maz, D1 there) — was: needs-triage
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

## 2026-11-29: a month of logs, and what Kev changes

Counted on every Spotify-intended request on the Pi, 2026-11-01 to 2026-11-29 (24
requests over 44 turns; evidence pull by claude, probe in
`probe-2026-11-29/kev_spotify_shortlist.py`).

**This is the largest Spotify failure: 10 of the 24 requests.** Each was said with no
provider, went to the BBC, and was said again "on spotify" 9 to 53 seconds later. In 8
the Gemma ranker played a BBC programme; in 2 the BBC intent call failed and the box
asked a question. The BBC leg took 8 to 17.5 s each time.

| Heard | The BBC played |
|---|---|
| "play billie eilish" | Miss Me? — Listen BILLIE EILISH! |
| "play lola young" | Young Again |
| "play generals and majors by xtc" | The World Tonight — Major Western powers condemn… |
| "play red red wine by ub40" | 5 Live Science Podcast — … red wine headaches … |
| "play fantastic by wham" | Not by the Playbook — A fantastic adventure |
| "play night nurse" | Debate Night |

In every case the catalogue probe had already said the BBC did not know the name
(`orch.catalog_probe` `below_threshold`, score 0.25 to 0.33) and the classifier chose
`bbc` at 0.99 anyway.

**What the Kev ranker (on the Pi since 2026-11-29) changes.** Replaying the played
title against Kev with the prod question: it answers `none` for 6 of 7 (lola young,
xtc, ub40, wham, night nurse, bob). It keeps "Miss Me? — Listen BILLIE EILISH!" at
0.65, which is at least an episode about her. (The replay gave Kev the played title
and two filler titles, not the real shortlists, which the logs do not hold.) So the
wrong BBC programme mostly stops playing. The household now gets "I couldn't find that" instead, and still has to say it
again with "on spotify".

**Kev is not a router.** Asked "music, or a BBC programme?" from the words alone, it
knows the music acts (0.59 to 0.91 for all ten tried) but calls "more or less" music at
0.70 and "front row" music at 0.60. The BBC index already knows the BBC's programmes;
that is the right source for the BBC side.

### D1 (Maz): when the BBC does not know it, try Spotify

Recommended rule, for a "play X" turn with no provider named:

1. The catalogue probe is below its threshold (the BBC index does not know X), **and**
2. the BBC search ends with no playable pick (Kev `none`, or below the play band),

then search Spotify for X before refusing. Play the Spotify result only when it passes
a match check:

- **Now**: an exact artist name match, or a track whose title and artist both match
  the "X by Y" words. Everything else stays a refusal.
- **After `20-kev-verdict-over-the-spotify-shortlist.md`**: whatever that verdict
  allows, including "did you mean".

Say which provider answered when it was not asked for: "Playing Lola Young on
Spotify." That tells the household what happened and teaches the short form.

This is the "Spotify elimination default" that the README records as deliberately
deferred. Two things have changed since: the BBC side can now say "none" reliably, and
the month of logs shows the cost of not having it (10 of 24).

A faster variant, for after the rule is proven: when the probe is below threshold,
start the Spotify search at the same time as the BBC search, so the fallback costs no
extra seconds.

**Not recommended:** a "X by Y" regex that sends the turn straight to Spotify. Half
the cases above are a bare artist name with no "by", and BBC programmes can contain
"by".

### If D1 is yes: units

1. Fallback on BBC refusal with the "now" match check. Tests: the six rows above as
   router tests (BBC resolver contract `unknown_entity`, Spotify mock returning the
   exact artist or track); a BBC programme the index knows never reaches Spotify; a
   name neither knows is refused once, with one spoken reply. Spec: `skill-routing`
   and `spotify-playback`.
2. The parallel search, measured on the VM first.

