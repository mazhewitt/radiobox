# Verifier experiment 1 -- listening queue (2026-10-01)

Five clips the experiment-1 report asks a human to hear before the 2 % true-loss
figure is trusted (`wake-training-set/verifier-2026-10-01/report.md`, "For the human").
Four are **labelled true but the verifier rejects them** and Whisper never heard the
wake phrase in them (Gemini did). One (#4) is labelled true on Gemini's word while
Whisper heard "Hey Jonathan" -- a near-miss name, which the policy says is a negative.

**How to answer:** click a clip to open VS Code's audio player, listen, then put
`true` / `false` / `unsure` in the Answer column, anything you want to say in Notes,
and save. Your ears are the ground truth; ignore what the models thought.

- **true** = the wake phrase was genuinely uttered in the room (quoting it counts -- 2026-08-30 ruling)
- **false** = anything else (TV, radio, conversation, a near-miss word, the name alone)
- **unsure** = you genuinely cannot tell

**Answered 2026-10-01 (Maz): all five TRUE.** #1 and #2 are "hey jarvis" in a silly
voice (the second by his daughter) -- he is happy with those two rejects; #3, #4, #5 are
ordinary real wakes. No label changed value; the four agent rows (#2–#5) became
`label_source: human` in `labels-2026-08-30` / `labels-2026-10-01` on the NAS. The
measured true loss therefore stands as reported: the verifier is wrong on these, not
the labels. New finding for 03: *silly-voice* wakes are a rejected-true family.

What your answers change: if the four rejected trues (#1, #2, #3, #5) are real wakes,
the measured 1.2–2 % loss stands and these are the mumbled/far-field wakes the verifier
will cost us. If any is actually false, the loss is lower than measured. If #4 is
false, that is one more hard negative the verifier currently passes. Either way I fold
the answers into `labels.csv` as `label_source: human` and re-run the table.

| #   | Clip                                                                       | When (UTC)  | Conf | Verifier                                                      | Why flagged                                                                                                           | What the models heard                                                                                                                                       | Answer | Notes                                                                |
| --- | -------------------------------------------------------------------------- | ----------- | ---- | ------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- | ------ | -------------------------------------------------------------------- |
| 1   | [v1_2026-08-22_garvin_c0.97.wav](clips/v1_2026-08-22_garvin_c0.97.wav)     | 08:30 08-22 | 0.97 | rejected, logit -5.46 (the most confident reject of any true) | the quoted-phrase clip you ruled TRUE on 2026-08-30 (August queue #6, same audio as `06_2026-08-22_c0.97.wav`)        | *whisper: "He's like, hey, Garvin."* -- someone quoting the wake phrase mid-sentence                                                                        | True   | happy with the reject - but it was "hey jarvis" but in a silly voice |
| 2   | [v2_2026-08-27_joris_c0.99.wav](clips/v2_2026-08-27_joris_c0.99.wav)       | 17:17 08-27 | 0.99 | rejected, logit -2.71                                         | agent row (Gemini called it true where whisper garbled); detector was 0.99 sure                                       | *whisper: "Hey, Joris!"*                                                                                                                                    |        | true                                                                 | also "hey jarvis" this time daughter in a silly voice |
| 3   | [v3_2026-09-04_drivers_c0.90.wav](clips/v3_2026-09-04_drivers_c0.90.wav)   | 05:52 09-04 | 0.90 | rejected, logit +0.73 (just under the line)                   | agent row; Gemini heard the phrase, whisper did not                                                                   | Gemini: "Hey Jarvis, play Radio 4." -- a person live in the room.<br>*whisper: "Hey drivers, play video 4."*                                                | true   | this one was a real wake                                             |
| 4   | [v4_2026-09-14_jonathan_c0.92.wav](clips/v4_2026-09-14_jonathan_c0.92.wav) | 05:57 09-14 | 0.92 | PASSED, logit +1.83                                           | labelled true on Gemini's word, but whisper heard a near-miss NAME -- if that is what was said, policy makes it false | Gemini: "Hey Jarvis," a person speaking directly in the room over low background broadcast.<br>*whisper: "Hey Jonathan. Hi Tim. Thank you."*                | true   | real wake                                                            |
| 5   | [v5_2026-09-16_tissues_c0.90.wav](clips/v5_2026-09-16_tissues_c0.90.wav)   | 06:51 09-16 | 0.90 | rejected, logit -0.17                                         | agent row; Gemini heard "Hi Jarvis" (not "Hey"), whisper heard neither                                                | Gemini: "Five, three. Hi Jarvis, add tissues to the shopping list." -- a person in the room.<br>*whisper: "My job is to add tissues to the shopping list."* | true   | a real wake                                                          |

Not queued but worth knowing: the other six rejected trues all have "Hey Jarvis" in
the transcript (four are "Hey Jarvis, stop…" said over breakfast radio) -- the model
is wrong on them, not the label, and the shadow week is where that gets handled.
