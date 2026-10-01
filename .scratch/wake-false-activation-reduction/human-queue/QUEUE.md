# Wake-corpus human listening queue -- 2026-08-30

These 9 clips are the ones an automated label should NOT decide. Everything else
in the 325-clip corpus is settled: 131 agreed true, 63 agreed false, and 125
disagreements where Gemini transcribed the audio verbatim and found no wake phrase.

Why these 9 matter more than their number suggests: a **missed true wake becomes a
negative in verifier training**, the most damaging label error available -- it
teaches the verifier to suppress exactly the wakes you wanted. Eight are too faint
for a model to call safely; one is someone quoting the phrase rather than
addressing the box.

**How to answer:** click a clip to open VS Code's audio player, listen, then put
`true` / `false` / `unsure` in the Answer column and save. Ignore what the model
thought if your ears disagree -- you are the ground truth here.

- **true** = someone in the room was addressing the device
- **false** = anything else (TV, radio, conversation, a near-miss word, quoting)
- **unsure** = you genuinely cannot tell

When the table is full, tell me and I'll fold the answers into `labels.csv`.


| #   | Clip                                                     | When        | Conf | Why queued      | What the model heard                                                                                                                                                                                         | Answer |
| --- | -------------------------------------------------------- | ----------- | ---- | --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------ |
| 1   | [01_2026-08-12_c0.76.wav](clips/01_2026-08-12_c0.76.wav) | 18:22 08-12 | 0.76 | faint / unclear | The speech in the foreground is, "Did that sound weird?", and it sounds like a person speaking in the room, with faint broadcast audio in the backg...<br>*whisper: So that's not weird.*                    | false  |
| 2   | [02_2026-08-18_c0.93.wav](clips/02_2026-08-18_c0.93.wav) | 19:15 08-18 | 0.93 | faint / unclear | The foreground speech is "Will? Yeah?", accompanied by faint background chatter ("...watching it... got it..."). The speech sounds like people inte...<br>*whisper: Yeah, I got it. Yeah.*                   | false  |
| 3   | [03_2026-08-19_c0.91.wav](clips/03_2026-08-19_c0.91.wav) | 13:44 08-19 | 0.91 | faint / unclear | The audio contains faint background speech ("nella...") followed by a quiet "Mm?", which sounds like people speaking live in the room.<br>*whisper: (nothing)*                                               | false  |
| 4   | [04_2026-08-20_c0.75.wav](clips/04_2026-08-20_c0.75.wav) | 17:18 08-20 | 0.75 | faint / unclear | 1) The speech is: "...headed back to the UK after six years in America..." 2) The primary speech sounds like TV/radio/broadcast audio, accompanied ...<br>*whisper: ...the UK after six years in America...* | false  |
| 5   | [05_2026-08-20_c0.73.wav](clips/05_2026-08-20_c0.73.wav) | 19:15 08-20 | 0.73 | faint / unclear | The clip contains faint, muffled, and largely unintelligible speech (sounding faintly like "... and... one..."). It sounds like background audio fr...<br>*whisper: (nothing)*                               | false  |
| 6   | [06_2026-08-22_c0.97.wav](clips/06_2026-08-22_c0.97.wav) | 08:30 08-22 | 0.97 | quoted speech   | The speech in the clip is: "He's like, 'Hey, Jarvis...'" and it sounds like a person speaking live in the room.<br>*whisper: He's like, hey, Garvin.*                                                        | true   |
| 7   | [07_2026-08-25_c0.73.wav](clips/07_2026-08-25_c0.73.wav) | 14:18 08-25 | 0.73 | faint / unclear | The speaker in the room faintly says, "think I was ready to add."<br>*whisper: (nothing)*                                                                                                                    | false  |
| 8   | [08_2026-08-25_c0.93.wav](clips/08_2026-08-25_c0.93.wav) | 19:55 08-25 | 0.93 | faint / unclear | The audio faintly captures broadcast speech, likely from a TV or radio, saying, “…picture of all these cavities.”<br>*whisper: (nothing)*                                                                    | false  |
| 9   | [09_2026-08-29_c0.77.wav](clips/09_2026-08-29_c0.77.wav) | 08:45 08-29 | 0.77 | faint / unclear | The speech, which is faint and partially unintelligible, is transcribed as: “... judge ... change.” It sounds like a person speaking in the room.<br>*whisper: (nothing)*                                    | false  |

---

## Notes

Clip 6 is the reported-speech case (the model heard someone say *"He's like,
'Hey, Jarvis...'"*). The phrase was spoken but not addressed to the box -- I'd
call that **false**, but it's your call, and worth deciding deliberately because
it sets the policy for every future quoted-phrase clip.

Watch for the clip transcribed *"think I was ready to add."* -- that reads like
the tail of "...add X to the shopping list" with the wake phrase lost in noise.
If it is, it's a true wake the pipeline nearly buried.

Audio here is a local copy (gitignored); originals live on the NAS under
`/volume1/docker/radiobox-logs/wake-clips/date=*/`.
