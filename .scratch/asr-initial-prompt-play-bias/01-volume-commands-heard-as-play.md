# "Volume up" is heard as "play bob" / "fold him up": the ASR prompt has no volume or stop examples

Status: ready-for-human (`sentence5` deployed to the Studio 2026-11-27 20:03 UTC; what is left is the week's watch for stops nobody asked for, to 2026-12-04 — see the last comment) — was: ready-for-human (decided 2026-11-24, Maz: ship `sentence5`; deploy owed) — was: ready-for-human (two candidate prompts measured; choosing one, `make test-all` and the Studio deploy are yours)
Reported: 2026-11-24
Reporter: mazda (via the 2026-11-23 Spotify session)
Related: `.scratch/asr-prod-corpus-eval/02-laptop-handoff.md` (the prompt's gate: re-measure any change with `radiobox-asr-eval` on the Studio), `deploy/asr-vocabulary.txt`

## What happened (Pi, 2026-11-23, times UTC)

What was said is from the wake clips, re-transcribed with whisper large-v3 and no prompt.

| Clip | Said | Prod heard | Then |
|---|---|---|---|
| 18:54:14 `6a19c94a` | "volume up" | "fold him up" | no route, 10 s teaching reply |
| 18:54:22 `f6f8b297` | "volume up" | "play bob" | BBC played "Travels with Bob" |
| 19:02:40 `69157c16` | "volume seven" | "play volume 7" | BBC clarify prompt, then the weather (`.scratch/follow-up-cross-talk-run-as-command/`) |

The speaker's "volume" is hard: whisper without a prompt hears "follow him up" /
"pull him up". Prod heard two other "volume up"s from the same voice correctly
(18:55:41, 18:58:55).

## Cause

The prod initial prompt (`deploy/asr-vocabulary.txt`, eval name `sentence4`) is five
example sentences. Four contain "play"; none is a volume, stop or pause command. On
unclear audio after "Hey Jarvis" the decoder completes with "play …".

The gold set already had it. In the holdout, 2 of the 7 "volume up" clips came out as
"hey jarvis, play monk." and "hey jarvis, play..." under `sentence4`.

Replaying the three clips through `radiobox-asr-server` + `ggml-large-v3.bin` with the
prod prompt gives "fold him up", "follow him up" and "play volume 7" — two of the
three exactly as prod, all three wrong.

## Candidates (measured on the Studio, 2026-11-24)

`sentence5`:
> Hey Jarvis, play Radio 4. Hey Jarvis, volume up. Hey Jarvis, set volume 7. Hey Jarvis, stop playing. Hey Jarvis, play 6 Music. Hey Jarvis, play Charli XCX on Spotify. Hey Jarvis, play Avicii, a-ha, The Weeknd, Placebo, Blur. Play my Daily Mix and Release Radar. BBC World Service, Mini-Cokes, Flims. Thank you.

`sentence6`:
> Hey Jarvis, volume up. Hey Jarvis, stop. Hey Jarvis, play Radio 4. Hey Jarvis, set volume 7. Hey Jarvis, play 6 Music. Hey Jarvis, pause. Hey Jarvis, play Charli XCX on Spotify. Hey Jarvis, play Avicii, a-ha, The Weeknd, Placebo, Blur. Play my Daily Mix and Release Radar. BBC World Service, Mini-Cokes, Flims. Thank you.

| prompt | holdout commands | dev commands | both | dev short | dev WER | non-command clips left with text (holdout + dev, lower is better) |
|---|---|---|---|---|---|---|
| `sentence4` (prod) | 73/84 | 525/592 | 598/676 | 152/163 | 0.06 | 122/129 |
| `sentence5` | 74/84 | 534/592 | 608/676 | 158/163 | 0.04 | 123/129 |
| `sentence6` | 73/84 | 533/592 | 606/676 | 157/163 | 0.04 | 127/129 |

Both fix all three of yesterday's clips ("volume up", "volume up", "set volume 7") and
both gold "play monk" / "play..." clips. Latency is unchanged (p50 ~255 ms).
`sentence6` turned one gold "stop playing" into "stop". Entity score drops by one
(244 → 243 of 272) for both.

One risk seen, on one clip: the 2 s wake-only clip (19:02:13, "Hi Jarvis" and nothing
else) comes out as "hey jarvis, stop playing." (`sentence5`) or "hey jarvis, stop."
(`sentence6`); the prod prompt gives "don't forget to subscribe to the channel".
Prod never sent that clip to ASR (the verifier rejected the wake), but it shows what a
bare wake can become: a complete command instead of nonsense. The gold set's
non-command clips left with some text (the eval's "media → command" column, which
counts any text, not only command-shaped text) went from 122 to 123 of 129 for
`sentence5` and to 127 for `sentence6`.

Results and both prompt files are kept on the Studio since 2026-11-24 (copied from the
session scratchpad, not re-run): `/usr/local/var/radiobox/turn-audit/asr-eval/results/{dev,holdout}/large-v3__sentence{5,6}.*`
and `…/asr-eval/prompts/sentence{5,6}.txt`.

## Recommendation

`sentence5`: the better command score, and the non-command column all but unchanged.
`sentence6` buys nothing for its five extra non-command transcripts.

## Also possible, and independent

A deterministic pre-claim for the volume shape with a stray leading verb
("play volume 7" → `volume_set 7`). It would have caught the third clip only.

## Comments

- 2026-11-24 (Maz, grilling session): decided.
  - **`sentence5` ships.** Not `sentence6`.
  - **A bare wake heard as "stop playing" is accepted.** Music stopping is a milder
    failure than the 10 s teaching reply, and it is one clip. Watch the turn audit for
    stops nobody asked for during the first week after the deploy. A guard (ignore a
    stop from a capture with no speech after the wake) is built only if they appear.
  - **The volume pre-claim is built as well**, as its own item:
    `02-volume-shape-with-a-stray-leading-verb.md`. A prompt change can be undone by
    the next ASR bump; a regex claim cannot.
  - **It ships on its own**, on the Studio, apart from the Pi release that carries the
    Spotify and listen-window fixes of the same day: a different host and a different
    rollback (put `sentence4` back and redeploy).
- 2026-11-27 (claude, on Maz's go): **`sentence5` is in prod.**
  - `deploy/asr-vocabulary.txt` is the measured prompt file, byte for byte (`8dfd1ac1`).
    `make test-all` green with the dev ASR server restarted on the new prompt.
  - `make deploy-macstudio` from a clean workspace at `4182293d`, exit 0. The ASR
    LaunchDaemon plist carries the new prompt and the server restarted (20:03 UTC).
  - Checks: `eval-asr` on the 91 reference clips against prod, 91 of 91 answered, p50
    277 ms, p95 332 ms, 78 normalised matches; the 13 misses are digit and spelling
    forms ("radio 4" for "Radio Four"), none an invented volume or stop command.
    `make verify-pi-asr` ok.
  - The open ASR change's prompt rule (`openspec/changes/bump-asr-to-large-v3`) now
    names volume and stop examples as the accepted exception.
  - **Watch until 2026-12-04:** the nightly turn audit, for stops (and volume steps)
    that nobody asked for. Rollback: put `sentence4` back
    (`jj file show -r a2bd7396 deploy/asr-vocabulary.txt`) and redeploy the Studio.
