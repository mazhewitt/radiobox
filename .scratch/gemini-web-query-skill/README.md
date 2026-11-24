# General knowledge / web-grounded questions via Gemini API

Status: deferred (on hold 2026-11-24, Maz: "if the kev thing works then we might be able to do the websearch in the local llm"; revisit after the Kev ranker change `kev-ranker` has landed — the provider eval in `02-provider-eval.md` and the proposal review wait with it; see `.scratch/decision-ladder/README.md` "Decided 2026-11-24") — was: ready-for-human (provider not settled: Maz 2026-11-15 wants the biggest model the latency allows and a Claude-vs-Gemini eval first, designed in `02-provider-eval.md`; the proposal review and its three open questions wait for that result) — was: ready-for-human (proposal review: `openspec/changes/web-query-skill/` written 2026-11-15, three open questions for Maz in `design.md`; implementation waits for the review) — was: escalated 2026-11-14 by the scratch-loop (see Comments; the escalation was a workflow artefact) — was: ready-for-agent (refined 2026-11-11, Maz — **all six decisions as recommended: Gemini + Search grounding; transcript text only leaves the LAN; English MVP; picker class + aggregator tool; ~2-sentence cap; OpenSpec change, proposal first for Maz's review**; see "## Refined 2026-11-11") — was: needs-triage
Reported: 2026-05-27
Reporter: mazda (family feature request)
Salvaged: 2026-09-28 from the unmerged branch `claude/gemma-production-patterns-rUtp4` (f30eb409), deleted in the branch clean-up. Written in May 2026: the latency, memory-budget and picker/aggregator notes below predate later routing and hardware work — re-check them at triage.

## What

The family wants to ask general questions that need current, real-world information — things Gemma can't answer because it has no web access and a fixed knowledge cutoff.

### Use case

> "What are the opening times of the Gemeinde?"

This requires web-grounded search: the answer depends on a specific local office, changes seasonally, and isn't in any static dataset the orchestrator has access to.

Other likely examples from the same household:
- "When does Migros close today?"
- "What's the train to Zürich HB?"
- "Is there school tomorrow?"
- "What year did Switzerland join the UN?"

## Why Gemini

Gemini API with grounding (Google Search) is a natural fit:
- Built-in web search — no separate search API + summarisation step.
- Speaks German well (Gemeinde context is Swiss-German household).
- Free tier is generous for household query volumes.
- Google Search grounding returns cited, current results.

Gemma (local) can't do this — no web access, and factual recall on local/temporal questions is unreliable even when the answer is in training data.

## Suggested approach

### New skill: `web_query`

A new skill in the orchestrator that calls the Gemini API instead of local Ollama. This is the first cloud-dependent skill in the voice path.

**Picker routing:** Add `web_query` to the picker's advertised skill list. Description along the lines of "general knowledge questions, opening times, real-world facts, anything that needs a web search." Question-word utterances ("when", "what", "where", "how", "who", "is there") that don't match an existing skill are strong signals.

**No regex fast-path** — unlike lights or BBC, the utterance space is open-ended. The picker (or aggregator fallthrough) is the right routing surface.

**Response path:** Gemini returns prose → Piper TTS speaks it. No tool call needed — the answer *is* the response.

### Fallback when offline

If the Gemini API is unreachable (network down, quota exceeded), Gemma should generate an honest spoken reply: "I can't look that up right now." Don't attempt to answer factual/temporal questions from the local model.

### Config

- `RADIOBOX_GEMINI_API_KEY` — API key, stored alongside Spotify/Hue creds.
- `RADIOBOX_GEMINI_MODEL` — model tag (default: `gemini-2.5-flash` or current equivalent).
- Grounding enabled by default for all queries routed to this skill.

## Constraints

- **First cloud API in the voice path.** Adds ~1–3s latency (internet round-trip) and an external dependency. Every other skill resolves locally or over LAN.
- **Memory budget is why we use Gemini remotely, not locally.** The Mac Studio's 32GB is already committed: ~10GB for Gemma resident in Ollama, the rest for OS and services. A second local model isn't viable without evicting Gemma.
- **Privacy:** voice transcripts leave the LAN for the first time. Household-only, but worth noting.

## Open questions

- Should the response be capped in length? Gemini can be verbose; a `max_output_tokens` limit (say 150 tokens) keeps TTS responses concise for a voice interface.
- Language: should the system prompt specify German, or let Gemini match the query language?
- Should `llm_fallthrough` (aggregator) also have a `web_query` tool so it can route there as a safety net, or is picker-only routing sufficient?

## Out of scope (MVP)

- Follow-up / multi-turn conversation ("and what about Saturday?").
- Caching repeated queries.
- Displaying sources or citations (voice-only, no screen).
- Using Gemini for any existing skill (BBC, weather, timer, etc.) — those stay on Gemma.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent (unit 1 = OpenSpec proposal)

### Decisions (Maz, all as recommended)

1. **Provider: the Gemini API with Google Search grounding.** One call, the best source for local
   Swiss facts, and the free tier fits household volume. Rejected:
   - local Gemma plus self-hosted SearXNG: more parts, weaker local results, and the query
     leaves the LAN anyway;
   - the Claude API's web search.
2. **Privacy, stated as a property in the spec.** Only the **transcript text** of turns routed to
   `web_query` is sent to Google. Never audio, and nothing from other turns. This is the first
   transcript egress in the voice path.
3. **The MVP is English only.** Questions asked in English are answered in English. German
   questions need an ASR language change, a separate issue:
   `.scratch/asr-german-questions/01-asr-forced-english.md`.
4. **Routing:**
   - add a new picker class, `web_query`, **with corpus rows** in `sounds/picker_aug.csv`;
   - add **negative rows** so commands phrased as questions stay with their skills: "what's
     playing", "what's the weather", "how long left on the timer", "when is the bin
     collection", "what can you do";
   - give the `llm_fallthrough` aggregator the same tool, so unclear questions that fall
     through can still reach it.
5. **The answer is capped at about 2 sentences:** a system instruction plus
   `max_output_tokens` ≈ 120. Offline, over quota, any error, or more than 6 s → speak "I
   can't look that up right now." Never answer a factual or temporal question from Gemma.
6. **It is an OpenSpec change.** It adds a new capability and the first cloud dependency in the
   voice path. The proposal comes first and Maz reviews it; implementation follows.

### Facts checked 2026-11-11 (correcting the May constraints)

- **Memory is not the reason to use the cloud any more.** The Studio is the M5 Ultra with 96 GB.
  The reason is current information: any answer about opening times or trains needs a web
  search, whatever model writes it.
- **The ASR is forced to English:** `crates/radiobox-asr-server/src/lib.rs:116`,
  `params.set_language(Some("en"))`.
- **Skills** live under `crates/radiobox-orchestrator/src/skills/`:
  - the picker is in `picker.rs` and `classifier.rs`;
  - the aggregator is `llm_fallthrough.rs`;
  - the weights are retrained with `make train-picker`.

  An aggregator-only tool without picker corpus rows gets confidently misrouted (memory
  `voice-help-shipped-state`: "what can you do?" → weather at 0.94).
- **Secrets:** the other cloud credentials live in the SOPS-encrypted inventory
  (`deploy/ansible/SOPS.md`, `inventory/group_vars/*.sops.yml`).

### Unit 1 — OpenSpec proposal (`openspec/changes/web-query-skill/`)

Write `proposal.md`, `design.md`, `tasks.md` and the spec delta(s) from the decisions above,
then stop for Maz's review. Status: `ready-for-human`, reason "proposal review". It must cover:

- **The capability spec:**
  - which questions route to `web_query` and which don't (the negatives above);
  - the spoken answer bound;
  - the honest failure reply;
  - the privacy property, word for word from decision 2;
  - English only.
- **Design:**
  - **The model:** check the current Gemini model id and the grounding API shape against
    Google's docs at proposal time, not from this file. Name it in config:
    `RADIOBOX_GEMINI_MODEL`, `RADIOBOX_GEMINI_API_KEY` (SOPS).
  - **The timeout:** 6 s.
  - **Network path:** which host makes the call (the orchestrator on the Pi). Check whether
    the Pi's egress goes through gluetun/Nord. It probably shouldn't, for this call.
  - **Spans:** a `web_query` span with latency, `ok`, and the failure class. **No transcript**
    in spans beyond what existing turn spans already log.
  - **Picker:** the retrain plan. How many positive and negative rows, and the corpus routing
    check (`corpus_routing_matrix.rs` or the classifier regression test) that proves the
    negatives still route to their skills.
- **Tasks:** red-first per behaviour.
  - A mocked Gemini HTTP fixture covers success, timeout, quota (429) and malformed responses.
    No live API calls in `test-local`.
  - One env-gated live smoke.
  - A VM `/say` check: "when does Migros close today" → a spoken answer; "what's playing" →
    `now_playing`.
- `openspec validate --strict` passes.

### Out of scope (unchanged from the MVP list above)

Multi-turn follow-ups, caching, citations, and German.

## Comments

### 2026-11-14 scratch-loop escalation (two attempts failed)

Attempt 1: critic finding (major). The skill-routing MODIFIED requirement in the delta pinned a stale aggregator order ending "maths", "waste-collection", "web-query". It omitted help (slot 11, skills/help.rs:126) and control-lights (slot 10), so web-query's slot was ambiguous. The real test (assembly_snapshot_tests.rs:212-226) asserts [..., "waste-collection", "help"]. The dispatch list also omitted speaker-zone and reclaim-speaker. Because `openspec archive` replaces a MODIFIED requirement wholesale, the stale list would be pinned after archiving. design.md D6 did not say whether web_query goes before or after help. Needed: rewrite the dispatch, picker and aggregator lists from the current code, state web-query's exact slot and why, make design.md name the same number, and update the pinned test vector.

Attempt 2: inert tests. `openspec validate gemini-web-query-skill --strict` stayed green under mutation (web-query/spec.md line 7, renaming '#### Scenario' to '#### Xcenario' on the only scenario of requirement 1). Validation only checks scenario presence, so the check needs rewriting to observe that defect.

The working-tree changes under openspec/changes/gemini-web-query-skill/ were reverted with jj restore.

### 2026-11-15 (Claude, after the run): proposal recovered and landed for review

The escalation above was not a defect in the proposal. Attempt 2 fixed the major finding, and the
loop's resolution checker confirmed it. The loop then rejected the unit because its mutation
stage renamed a `#### Scenario` heading and `openspec validate --strict` stayed green. That shows
a gap in the validator, and a document unit has no tests to mutate.

- Recovered the attempt-2 files from the jj operation log (working-copy snapshot `23853cf1`).
- Renamed the change to `openspec/changes/web-query-skill/`, the name unit 1 gives.
- Fixed the critics' minor findings, each checked against the code first:
  - the teaching line cap reads 30 words, matching its own scenario and the code test;
  - the span is `orch.web_query` (every orchestrator stage is namespaced);
  - the picker class is the skill id `web-query`; `web_query` is the tool only;
  - `train_picker.rs` needs the class registered, or new rows silently train `llm_fallthrough`
    (task 3.4);
  - the negatives are gated by an offline classifier test (task 3.5); the live aggregator rows,
    including "tell me a joke" still producing no tool call, are a by-hand run (task 3.6),
    because `corpus_routing_matrix.rs` is `#[ignore]`;
  - the timeout test runs on paused time, no real 6 s delay;
  - the key renders like the Shelly credentials block, not like the Hue app key; `.env.example`
    is in task 5.1.
- `openspec validate web-query-skill --strict` passes. Nothing under `openspec/specs/` changed.

**For Maz's review** (`design.md`, "Open Questions"):
1. Should the dev VM get a key, so the VM `/say` check gets a real answer?
2. Should Gemini "thought" steps be turned off for latency?
3. `decision-ladder` D4/D5 recommend a regex claim for question shapes and a spoken
   "Searching the web…" cue. This proposal has neither, per decision 4. In or out?

Also worth a look: D1. Google's docs now describe a different API (the Interactions API) and
newer model ids than the ones in this file. The agent read them from the public docs on
2026-11-15; I have not checked them myself, and task 0.1 re-checks them before any code.

### 2026-11-15 (claude, session): provider reopened, eval designed

- Maz's Claude plan includes monthly API credits that cover the Claude API and its web search
  tool (not Claude Code). So Claude is a candidate alongside Gemini. At household volume both are
  free; cost does not decide it.
- Maz: "I would rather go bigger and let the latency decide", and asked for a small eval of
  effectiveness and speed for both. Design: `02-provider-eval.md` (six arms, 40 questions in
  five groups, three timing passes, blind grading, a decision rule). Effort is part of each arm
  (Maz: "the low of the bigger one against the middle of the smaller one").
- The eval also tests design D2. Claude's search cannot see the Pi's IP, and Gemini's use of it
  was assumed, so local questions run with and without the town.
- `openspec/changes/web-query-skill/` is unchanged. D1, D2 and D4 get revised from the eval result.
