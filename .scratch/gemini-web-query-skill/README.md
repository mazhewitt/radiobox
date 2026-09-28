# General knowledge / web-grounded questions via Gemini API

Status: needs-triage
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
