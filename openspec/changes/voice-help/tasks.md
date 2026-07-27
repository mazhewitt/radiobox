## 1. Help content seam

- [x] 1.1 Define `HelpTopic` / `HelpSubtopic` types (topic id, spoken basics text, subtopics with spoken text + taught phrasings) and add `help_fragment() -> Option<HelpTopic>` (default `None`) to the skill trait
- [x] 1.2 Unit test: help topic set assembled from a fixture registry contains exactly the registered skills' topics (TDD for the assembly fn)
- [x] 1.3 Author help content for the initial topics — timers (basics, multiple, cancel/check), music/radio, weather, shopping list, house/lights, maths — reusing `eval/timer_help_doc.md`; timers "multiple" teaches only "set a NEW timer…"
- [x] 1.4 Offline doc-shape test: every subtopic has ≥1 taught phrasing; forbidden phrasings ("another timer", "second timer") absent until timer-improvements/05 lands

## 2. Help skill + aggregator wiring

- [x] 2.1 New `skills/help.rs`: skill registered with no claim and not picker-advertised; `system_prompt_fragment()` with verbatim-copy rule + positive/negative few-shots from the spike; `tool_subset()` with `help(topic: closed enum, subtopic: string)`
- [x] 2.2 Failing test first: aggregator union contains `help`; picker option set does not (mirror `spotify/prompt_tests.rs`)
- [x] 2.3 Handle the `help` tool in the aggregator dispatch path: lookup ladder exact-subtopic → topic basics → overview, speak via `dispatch_confirmation`, no resolver/second-LLM call; unit tests per ladder rung
- [x] 2.4 Author the ~15 s category-level overview text (ends with "ask me how do timers work for more"); test that bare `help()` speaks it
- [x] 2.5 Register the skill in the prod registry builder; assembly snapshot tests updated

## 3. Closed-loop phrasing gate

- [x] 3.1 Promote the spike's closed-loop check to an ignored integration test beside `crates/radiobox-voice/tests/corpus_replay.rs`: every taught phrasing re-parses through the real prompt/tool union to the expected tool (live Ollama, laptop pin) — `tests/help_closed_loop.rs`, 17/17 on laptop nvfp4 0.30.8; first run caught a real doc bug ('what is twelve times eight' → no tool call; maths doc rewritten to fragment-shaped phrasings)
- [x] 3.2 Add the spike's negative controls ("can you set a timer for five minutes?", "how long left on the timer?", "can you play radio 4?") plus representative help utterances to the replay corpus — 9 rows added (`src: "voice-help"`), all pass on laptop

## 4. Gates and landing

- [x] 4.1 `make test-local` green (one pre-existing flake filed as `.scratch/on-demand-search-accuracy/05-mergedsearch-test-timeout-flake.md`)
- [x] 4.2 G2: corpus replay with help fragment added, per-quant — PASS. Laptop: A/B isolated one deterministic fragment-caused flip ('which i was play radio 4.'), fixed with the garbled-play counter-example in `HELP_PROMPT_FRAGMENT`. Mac Studio prod endpoint (2026-07-26 evening): 4/64 drift rows, every one attributed to session noise by A/B (flips identically with and without the fragment; 'jarvis play the weather show.' re-tested 8/8 baseline-correct in isolation). Closed-loop gate vs Studio: 17/17. Zero turn-stealing on all 9 voice-help corpus rows on both endpoints. [mac-studio]
- [ ] 4.3 `make test-all` green [vm] — BLOCKED by two pre-existing dev-VM environment failures, independent of this change: Piper /speak hang (`.scratch/vm-piper-speak-hang/`) and WhatsApp bridge unpaired (needs phone re-pair). All Rust/vitest suites and VM probes other than Z7/whatsapp pass.
- [x] 4.4 Update `.scratch/voice-help` statuses (01 → done/signed-off, 02 → landed pointer to this change; 03/04 gate notes) and cross-file note on `.scratch/timer-improvements/05`
