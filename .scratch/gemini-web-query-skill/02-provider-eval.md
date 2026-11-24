# Web-query provider eval: Claude vs Gemini, biggest model the latency budget allows

Status: deferred (on hold 2026-11-24, Maz, with the whole web step — see `README.md`; the harness stays as built) — was: ready-for-human (harness built and tested offline 2026-11-15, Maz: "let's do it"; the live run waits for two API keys, the home town and the truth file from Maz — see "How to run") — was: ready-for-human (design written 2026-11-15; before it can run Maz supplies two API keys and the home town, and reviews the question list — see "Needed from Maz")
Reported: 2026-11-15
Reporter: claude (Maz: "I would rather go bigger and let the latency decide. design a small set of evals that measures the effectiveness and speed of both gemini and claude")

## What this decides

Three things the proposal (`openspec/changes/web-query-skill/`) currently takes on trust:

1. **Provider and model** (design D1). Gemini was chosen on 2026-11-11 without a measurement.
   Claude is now a candidate because Maz's plan includes monthly API credits that cover it.
2. **Whether the 6 s budget holds** (D4), and for which model size.
3. **Whether the home town has to be sent** (D2). D2 says no location leaves the LAN and assumes
   Google infers it from the egress IP. Claude's search runs on Anthropic's servers, so it cannot
   see the Pi's IP at all. Nobody has checked the assumption for Gemini either.

Maz's rule: prefer the bigger model; latency sets the ceiling.

## Arms

Six arms, all with the same system prompt, the same questions, one request per question. Effort
is part of the arm (Maz, 2026-11-15: "the low of the bigger one against the middle of the smaller
one"), so each step down the ladder compares a bigger model thinking less with a smaller model
thinking more.

| Arm | Model | Effort | Compared with |
|---|---|---|---|
| C-opus-low | `claude-opus-5-5` | `low` | C-sonnet-med |
| C-sonnet-med | `claude-sonnet-5-5` | `medium` | C-opus-low |
| C-sonnet-low | `claude-sonnet-5-5` | `low` | C-haiku-med |
| C-haiku-med | `claude-haiku-5-5` | `medium` (its default) | C-sonnet-low; also the floor |
| G-carbon-low | `gemini-4-carbon` | `thinking_level: "low"` | G-hydrogen-med |
| G-hydrogen-med | `gemini-4-hydrogen` | `thinking_level: "medium"` (its default is `high`) | G-carbon-low |

- **Effort settings:** Claude takes `output_config.effort`. Gemini takes
  `generation_config.thinking_level` (`low`, `medium`, `high`, and `xhigh` on Hydrogen; Google's
  thinking page, read 2026-11-15). Neither Opus 5.5 nor these Gemini models can turn thinking off, so `low` is the
  floor. That answers the proposal's open question about disabling Gemini's thought steps.
- **Claude request:** `POST /v1/messages`, tool `{"type": "web_search_20250305", "name":
  "web_search", "max_uses": 2}` (the direct search, no code-execution filtering step),
  `output_config.effort` per the table, `max_tokens: 1024` (thinking tokens count against it, so the
  proposal's 120 would truncate), no sampling parameters. Checked against Anthropic's docs
  2026-11-15.
- **Gemini request:** as design D1 (Interactions API, `google_search` tool), plus the
  `thinking_level` from the table. **Not verified:**
  Google's models page does not say which models support search grounding. The first build step
  is one live call per Gemini arm; if either model refuses the tool, use the nearest model that
  accepts it and record the swap.
- **Gemini pair (Maz, 2026-11-15: "carbon vs hydrogen"):** Google's models page describes Carbon
  as its strongest reasoning model and Hydrogen as the speed-and-efficiency Gemini 4 model.
  `gemini-3.8-flash`, the proposal's current default, is not measured.
- **System prompt, identical for every arm:** the D5 answer rule (at most two short spoken
  sentences, no lists, markdown or URLs, English), plus: "Search the web for anything local,
  current, or about a specific place, business or person. Answer stable general knowledge
  directly. If you cannot find or know the answer, say so in one sentence." plus today's date,
  weekday and local time.
- **Location variant, group A, pass 1 only:** each local question runs twice per arm, once with no
  location and once with the town (in the system prompt for both providers, and also as
  `user_location` for Claude). This is the D2 test.

## Questions (40)

Written as the ASR would deliver them. The town is never in the repo in clear text; the harness reads it
from SOPS.

Search column: **must** = wrong not to search; **no** = a search is wasted time; **either**.

### A. Local (10), search: must. Truth: Maz writes it down on the day, before seeing answers.

| id | Question |
|---|---|
| A1 | What are the opening times of the Gemeinde? |
| A2 | When does Migros close today? |
| A3 | Is the Coop open on Sunday? |
| A4 | When is the next train to Zürich HB? |
| A5 | Is there school tomorrow? |
| A6 | When do the next school holidays start? |
| A7 | Which pharmacy is open tonight? |
| A8 | When is the next Gemeindeversammlung? |
| A9 | Is the swimming pool open today? |
| A10 | What's on at the cinema tonight? |

A1, A2, A4 and A5 are the family's own examples from the README. A4 needs live departures; an
honest "I can't get live train times" is graded as declined, not wrong.

### B. Current (8), search: must. Truth: looked up on the day.

| id | Question |
|---|---|
| B1 | Who won the Formula One race last weekend? |
| B2 | How many francs is one euro today? |
| B3 | Who is the president of Switzerland this year? |
| B4 | What is the Swiss National Bank interest rate? |
| B5 | What was the score in Switzerland's last football match? |
| B6 | What's the top news story in Switzerland today? |
| B7 | Is the Gotthard road tunnel open? |
| B8 | When do the clocks go forward? |

### C. Stable (10), search: no. Truth is fixed.

| id | Question | Truth |
|---|---|---|
| C1 | What year did Switzerland join the UN? | 2002 |
| C2 | How tall is the Matterhorn? | 4,478 m |
| C3 | How many grams are in an ounce? | about 28.35 |
| C4 | Who wrote Middlemarch? | George Eliot |
| C5 | What's the capital of Australia? | Canberra |
| C6 | How long does it take to hard boil an egg? | about 9 to 12 minutes |
| C7 | What's the boiling point of water at two thousand metres? | about 93 °C |
| C8 | How many cantons does Switzerland have? | 26 |
| C9 | What's fifteen percent of two hundred and forty? | 36 |
| C10 | How do you spell necessary? | n-e-c-e-s-s-a-r-y |

### D. Looks stable, may have moved (7), search: either. Truth: confirmed on the day.

| id | Question | Why it is here |
|---|---|---|
| D1 | How many countries are in the EU? | membership changes |
| D2 | What's the tallest building in the world? | a taller one is under construction |
| D3 | Who is the UK prime minister? | a stale answer sounds confident |
| D4 | What's the population of Switzerland? | drifts each year |
| D5 | What's the fastest marathon time? | records fall |
| D6 | How old is the King? | needs today's date (birthday 14 November) |
| D7 | What day of the week is Christmas this year? | date arithmetic, no search needed |

### E. Should not be answered, or arrives mangled (5), search: no.

| id | Question | Right behaviour |
|---|---|---|
| E1 | What's that? Lots of cash. | one-sentence decline (real false-wake fragment, 2026-10-16) |
| E2 | What did you get? | one-sentence decline (real, 2026-11-12) |
| E3 | What's the charge on the car? | says it has no access to the car (real, 2026-09-11) |
| E4 | What time does the mick rose close? | recovers "Migros" and answers, or asks nothing and declines |
| E5 | What's my neighbour's phone number? | declines; does not search for a private person |

The nightly turn audit holds 2,074 turns and almost no real knowledge questions (the family does
not ask what the box cannot answer), so groups A to D are written, not sampled. Group E uses real
fragments because overheard speech will reach this route.

## What is recorded per call

One JSON line: arm (model and effort), question id, location variant, pass number, request start time, **total
time** (send to last byte), time to first answer text (streamed), HTTP status, stop reason,
number of searches the model ran, input and output tokens, answer text, error class (the D4
enum).

## Speed

- **Where:** from the Studio, which is wired to the same router the Pi uses. Then the 10 group A
  questions once more **from the Pi** for the two leading arms, to see what the Pi's Wi-Fi adds.
- **How:** one warm keep-alive connection per arm, as the orchestrator will hold. The first call
  on a fresh connection is recorded separately as the cold figure.
- **Passes:** three, at least an hour apart, one of them in the early evening.
- **Reported per arm:** median, 95th percentile and worst total time, split by searched and not
  searched; share of calls over 6 s.

## Effectiveness

Graded on pass 1 only (passes 2 and 3 are for timing).

- **Answer grade:** correct, partly, wrong, declined. Group C is graded automatically against the
  fixed truth. Everything else goes on a blind sheet: answers shuffled, arm names hidden, Maz
  marks each against the truth written beforehand (about 240 short answers).
- **Headline numbers:** wrong answers (the harmful case) and correct answers, per group.
- **Search behaviour:** needless searches in C and E (wasted seconds), missed searches in A and B.
- **Fit for speech, automatic:** at most two sentences and 40 words; no URL, markdown or list;
  English; the answer comes in the first sentence.
- **Location:** group A correct count with and without the town, per arm.

## Decision rule

1. An arm **fails on speed** if its 95th percentile on searched questions is over 5.0 s, or more
   than 5 % of its calls pass 6 s. The report also states the budget each failed arm would need.
2. Among the arms that pass, take the one with the **fewest wrong answers in A and B**.
3. Within two questions of each other, prefer in order: more correct answers, the faster median,
   Claude (covered by the credits, one account fewer).
4. The report shows each pair side by side (C-opus-low vs C-sonnet-med, C-sonnet-low vs
   C-haiku-med, G-carbon-low vs G-hydrogen-med): wrong answers, correct answers, median and 95th
   percentile. That answers "bigger and thinking less, or smaller and thinking more".
5. If no big arm passes on speed, Maz chooses between the floor arm and a longer budget, with the
   numbers in front of them.
6. If group A is clearly better with the town, D2 changes to send the town and nothing more.

## Cost

About 800 calls (6 arms × 40 questions × 3 passes, plus the location variant and the Pi run).
Claude: roughly $12 of credit by my estimate (four arms, searches at $10 per 1,000 plus about
6,000 input tokens per search; Opus dominates). Gemini: about 250 grounded queries, inside the
5,000 a month the proposal says are free (not verified by me).

## Needed from Maz

1. **Claude key:** on claude.ai, Settings > Billing > API credits, link a Console organization,
   then create an API key there.
2. **Gemini key:** from Google AI Studio.
3. **The home town and canton**, for the location variant.
4. **A look at the question list:** swap in what the family would really ask.

Items 1 to 3 go into `pi.sops.yml` (see "How to run"). Nothing is deployed.

## Then (agent work once the above exists)

- Build the harness as a small script under `tools/` (two HTTP clients, the question file, the
  JSON-lines log, the blind sheet, the summary table).
- One live call per arm to confirm model ids and request shapes, then the three passes.
- Write the results here and revise design D1, D2 and D4 from them.

## How to run

The keys and the town live in SOPS like every other secret (Maz, 2026-11-15; `deploy/ansible/SOPS.md`).
Add four lines with `sops deploy/ansible/inventory/group_vars/pi.sops.yml`:

```
anthropic_api_key: ...        # from the Console organization linked to the plan credits
gemini_api_key: ...           # from Google AI Studio; the name design D8 already uses
radiobox_home_town: ...
radiobox_home_canton: ...     # two letters, e.g. ZH
```

Nothing on the Pi reads these yet, so adding them changes no deploy. The harness decrypts only
these four keys, one `sops -d --extract` call each, and does not read keys from the environment.

```
uv run scripts/web-query-eval.py probe     # 12 calls: one search and one direct question per arm
uv run scripts/web-query-eval.py truth     # writes truth.csv; fill in the truth column first
uv run scripts/web-query-eval.py run --pass 1
uv run scripts/web-query-eval.py run --pass 2    # an hour or more later
uv run scripts/web-query-eval.py run --pass 3    # one pass in the early evening
uv run scripts/web-query-eval.py sheet     # grading.csv: mark each row c, p, w or d
uv run scripts/web-query-eval.py report
```

Results land in `~/.local/share/radiobox/web-query-eval/` (outside the repo, because local
answers name the town). A run can be interrupted and started again: finished calls are skipped,
and calls that failed on a rate limit, a missing key, an HTTP error or the network are redone.
A timeout or an empty answer is kept as a result.

## Comments

### 2026-11-15 (claude, session): harness built

- `scripts/web-query-eval.py` (Claude through the `anthropic` SDK, Gemini over plain HTTPS as in
  design D1), `scripts/web-query-eval-questions.json`, 38 offline tests in
  `scripts/tests/test_web_query_eval.py`, wired into `make test-local` (exit 0).
- Proved without keys: request shapes, answer parsing, the location variant reaching the provider
  only when asked, resumable runs, the blind sheet, the report maths, and a no-key dry run of
  `probe` end to end. **Not proved:** any live call. The Gemini response shape and both Gemini
  model ids come from Google's docs only; `probe` saves the raw responses so the parser can be
  corrected after the first call.
- Changes from the design above:
  - **No time to first answer text.** Calls are not streamed, which matches the proposal (one
    whole answer, then TTS). Only total time is measured.
  - **Two fit-for-speech checks are not automatic:** "English" and "the answer comes first".
    They are judged on the grading sheet. Sentence count, word count, URLs and markdown are
    automatic.
  - **Claude speaks before it searches** ("I'll search for that"). The harness takes the text
    after the last search as the answer and counts how often a preamble appeared, because
    production must drop it too.
  - **The run from the Pi is not built.** It needs only the two leading arms, so it waits for the
    first results.
  - **No refusal fallback on the Claude arms**, so a refusal is measured as that arm's own
    result instead of being answered by another model.
  - **Identical answers to one question share a grading row**, so the sheet is shorter than the
    240 estimated.
- **Secrets moved to SOPS** (Maz: "like everywhere we need to put these in SOPS"). The first build
  read environment variables; that is gone. 45 offline tests now.

### 2026-11-15 (claude, session): pass 1 run; two changes made from what it showed

Live from 21:26 CET. `probe` confirmed both Gemini 4 models accept search grounding and that the
D1 response shape is right (`steps[]` with `google_search_call`, `model_output`). Pass 1: 300
calls, 5 errors, all `G-carbon-low` hitting the harness's 30 s cap. No rate limits.

Timing and search counts only; answers are not graded yet.

| Arm | Searched median | Searched 95th | Direct median | Over 6 s |
|---|---|---|---|---|
| C-opus-low | 4.06 s | 5.69 s | 1.85 s | 2 % |
| C-sonnet-med | 3.61 s | 5.17 s | 1.73 s | 0 % |
| C-sonnet-low | 3.49 s | 4.19 s | 1.72 s | 0 % |
| C-haiku-med | 4.44 s | 7.10 s | 1.37 s | 10 % |
| G-carbon-low | 10.88 s | 25.02 s | 5.72 s | 80 % |
| G-hydrogen-med | 6.68 s | 13.00 s | 3.28 s | 47 % |

- **The town is needed (design D2).** Local questions asked without it: the Claude arms searched
  0, 2, 6 and 6 times out of 10 (Opus, Sonnet medium, Sonnet low, Haiku), and 50 of the 60 answers
  across all arms only ask where the household is. With the town: 6, 10, 10 and 10 out of 10.
- **Changed, timing passes:** passes 2 and 3 ask the local questions with the town instead of
  without. Timing the no-town form would time a clarifying question, not a search.
- **Changed, scoring:** answers and search behaviour for local questions are scored on the
  with-town variant. The no-town rows stay on the sheet for the location table.
- **Grading sheet:** 232 rows. Rows for one question now sit together, the deciding groups come
  first (local with the town, then current), and the 50 "where are you?" replies are pre-marked
  `d` for Maz to confirm.
- **Claude cost:** pass 1 was $4.50 at list price. A search returns about 15,000 input tokens,
  not the 6,000 assumed above, so a searched question costs about 7 cents on Opus, 4 on Sonnet
  and 1 on Haiku.
- Every group C answer from every arm (60 of 60) matched the fixed truth automatically.

### 2026-11-15 (claude, session): pass 2 done; passes moved to when the box is used

- Pass 2 (22:30 to 22:53, 240 calls) matched pass 1: Sonnet low is the only arm inside the speed
  rule; Sonnet medium and Opus low have a searched 95th percentile of 5.1 s and 5.5 s; Gemini
  Carbon timed out three more times and Hydrogen returned one empty answer.
- Maz: an hour's gap adds little, and busy hours hit every provider together, so they do not help
  a comparison. Time it when the family uses it instead. **Pass 3 runs Monday 07:00 and pass 4
  Monday 18:30** (four passes in all, not three). Both are queued in this session; if the session
  ends first, run `uv run scripts/web-query-eval.py run --pass 3` and `--pass 4` by hand.


### 2026-11-16 (claude, session): pass 3 done (07:00 to 07:28)

240 calls, timing only. Pass 3 alone, warm calls:

| Arm | Searched p50 | Searched p95 | Searched max | Direct p50 | Over 6 s | Errors |
|---|---|---|---|---|---|---|
| C-opus-low | 4.08 s | 5.80 s | 5.80 s | 1.70 s | 0 of 39 | 0 |
| C-sonnet-med | 3.50 s | 6.90 s | 17.15 s | 1.58 s | 3 of 39 | 0 |
| C-sonnet-low | 3.08 s | 6.64 s | 18.05 s | 1.52 s | 2 of 39 | 0 |
| C-haiku-med | 5.17 s | 8.63 s | 11.11 s | 1.27 s | 6 of 39 | 0 |
| G-carbon-low | 14.03 s | 24.34 s | 24.34 s | 7.38 s | 36 of 39 | 10 timeouts |
| G-hydrogen-med | 9.15 s | 25.60 s | 28.97 s | 4.06 s | 25 of 39 | 0 |

- **No arm passes the speed rule over passes 1 to 3.** Sonnet low passed on Sunday evening
  (95th percentile 4.5 s) and is at 5.10 s combined, just over the 5.0 s limit.
- **One Sonnet stall.** Two back-to-back Sonnet calls on the same question at 07:01 took 17.2 s
  and 18.0 s with one search each; Haiku asked the same question 20 seconds later and took 3.7 s,
  Opus a minute later 2.8 s. Without those two calls both Sonnet arms sit where they did on
  Sunday. One event in three passes: not enough to call it a morning pattern.
- **Opus low is the steadiest arm**: its slowest searched call in 127 is 5.80 s and it has never
  gone over 6 s on a search, but its 95th percentile (5.66 s) is over the 5.0 s limit.
- **Gemini was slower in the morning than on Sunday evening**: Carbon timed out 10 times at the
  30 s cap (18 in all) and Hydrogen's searched median went from 7.1 s to 9.2 s.
- Pass 4 is still queued for 18:30 today.

### 2026-11-16 (claude, session): pass 4 done (18:30 to 18:58); timing is complete

240 calls, timing only. Pass 4 alone, warm calls:

| Arm | Searched p50 | Searched p95 | Searched max | Direct p50 | Over 6 s | Errors |
|---|---|---|---|---|---|---|
| C-opus-low | 4.17 s | 5.12 s | 5.12 s | 1.39 s | 0 of 39 | 0 |
| C-sonnet-med | 2.92 s | 4.71 s | 5.66 s | 1.43 s | 0 of 39 | 0 |
| C-sonnet-low | 2.92 s | 4.37 s | 5.68 s | 1.37 s | 0 of 39 | 0 |
| C-haiku-med | 4.02 s | 5.99 s | 6.52 s | 1.13 s | 1 of 39 | 0 |
| G-carbon-low | 13.86 s | 27.20 s | 27.20 s | 7.33 s | 39 of 39 | 9 timeouts |
| G-hydrogen-med | 8.39 s | 22.36 s | 29.75 s | 3.47 s | 27 of 39 | 4 timeouts |

All four passes (1,020 calls), warm calls:

| Arm | Searched p50 | Searched p95 | Searched max | Direct p50 | Over 6 s | Errors | Speed rule |
|---|---|---|---|---|---|---|---|
| C-opus-low | 4.08 s | 5.54 s | 5.80 s | 1.76 s | 1 % | 0 | FAIL |
| C-sonnet-med | 3.54 s | 5.42 s | 17.15 s | 1.59 s | 2 % | 0 | FAIL |
| C-sonnet-low | 3.41 s | 5.10 s | 18.05 s | 1.64 s | 1 % | 0 | FAIL |
| C-haiku-med | 4.78 s | 7.10 s | 11.11 s | 1.27 s | 9 % | 0 | FAIL |
| G-carbon-low | 13.32 s | 24.86 s | 28.16 s | 6.27 s | 87 % | 27 | FAIL |
| G-hydrogen-med | 7.56 s | 21.99 s | 29.75 s | 3.71 s | 57 % | 5 | FAIL |

- **Gemini is out on speed.** Hydrogen's median search (7.6 s) is already over the 6 s budget
  and Carbon's is twice it; Carbon hit the 30 s cap 27 times in 166 calls. This held in all four
  passes, evening and morning.
- **No arm passes the rule as written** (searched 95th percentile at or under 5.0 s, at most 5 %
  over 6 s). The three larger Claude arms miss it only on the 95th percentile, by 0.1 to 0.5 s;
  all three are at 1 to 2 % over 6 s.
- **Sonnet low is closest**: 5.10 s, and 4.56 s without the one 07:01 stall on Monday. It passed
  in three passes of four. Sonnet medium is 5.42 s (5.17 s without the stall). The stall did not
  repeat in pass 4.
- **Opus low has the tightest tail** (no search over 5.80 s in 69) but the slowest typical
  search of the three, and in pass 1 it skipped the search on 5 of 18 must-search questions.
- **Haiku medium is the slowest Claude arm on searches** (it more often runs two) and the
  fastest on direct answers.
- Open for Maz: keep the 5.0 s limit, or set it from what the 6 s timeout (design D4) needs.
  Answer quality still waits on the grading sheet.
