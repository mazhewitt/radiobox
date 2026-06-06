## Context

`ControlLightsSkill` routes three ways (see `mod.rs` header):
1. **Regex claim** (`claims_via_regex`) — fast, no LLM. `match_intent` requires an exact configured alias (`find_word_bounded`) and either on/off or a colour that `colour::resolve` recognises. A near-miss fails the alias or colour check and **returns `None` → does not claim → falls through.**
2. **Picker overlay** (`picker_advertised`) — classifier routes the utterance to control_lights, then a scoped LLM call with the control_lights tool.
3. **Aggregator** (`aggregator_order`) — control_lights is one tool in the union the LLM picks from.

Paths 2 and 3 already receive near-miss utterances. They fail because:
- The prompt (`CONTROL_LIGHTS_PROMPT_FRAGMENT`) tells gemma to pass the room **verbatim**, so it emits `zone='sitting room'` → `find_by_canonical` returns `None` → UnknownEntity.
- The colour table is curated (~50 named colours + ~10 white tones + scenes), **not** the full CSS set. gemma is never told the vocabulary, so `description='banana'` → `colour::resolve` returns `None` → UnknownEntity.

The skill holds `Arc<LightsRuntime>`, and `tool_subset(&self)` / `colour.rs` are in-process, so the live zone roster and the colour vocabulary are both available to build a per-install tool schema.

## Goals / Non-Goals

**Goals:**
- "turn the sitting room lights on" turns on the `living room` zone (reliable — eval 5/5).
- "set the balcony lights to banana" sets balcony to an in-table colour (`yellow`) and confirms it aloud (common colours reliable; exotic colours best-effort, see the resolved colour note below and `eval-result.md`).
- Keep the regex fast path and the colour-science math byte-for-byte unchanged.
- Make the gemma vocabulary (zones, colours) generated from the runtime/table so it can't drift.
- Gate the behaviour on an eval-corpus check.

**Non-Goals:**
- No fuzzy/edit-distance matching in Rust for *zones* (gemma does the semantics; "sitting room" ≠ "living room" by edit distance anyway).
- No refuse-and-list path for unknown rooms — best-guess snap + spoken confirmation is the agreed UX.
- No new colour-*science* (the sRGB→xy math is unchanged; `hex_to_xy` just delegates to a shared `rgb_to_xy`).
- No changes to Shelly/Hue backends, deployment, Ansible, or the SOPS app_key lifecycle.

**Scope amended during apply** (user direction, 2026-06-06): the original plan kept the curated ~50-colour subset and leaned entirely on gemma for the long tail. Live testing showed qualified W3C names ("light cyan", "pale turquoise") silently dropped their qualifier and set the bare colour. The colour vocabulary is now the **full W3C/CSS Color-4 set** resolved deterministically via the `csscolorparser` crate (longest spoken n-gram wins), so W3C names work without the LLM; gemma is retained only as the best-effort normaliser for non-CSS words.

## Decisions

### D1 — Zone roster goes in the tool schema, built from the runtime
`ControlLightsSkill::tool_subset(&self)` builds the `zone` parameter from `self.runtime.zones` (canonical `backend.name()` values). The configured names are surfaced to the LLM (enumerated in the `zone` description; optionally as a JSON-schema `enum`) and the prompt instructs: "map the room the user named to the closest of these configured zones." gemma then emits a canonical name → `find_by_canonical` matches.

*Alternative considered — fuzzy match in `find_by_canonical`*: rejected. Room synonyms ("sitting room"→"living room", "lounge"→"living room") are semantic, not lexical; edit distance can't bridge them, and gemma already sees the utterance.

*Enum vs description*: an `enum` of configured names forces gemma onto a valid value (schema-level snap) and aligns with the "always snap, never refuse" decision — a genuinely-absent room ("garage") is forced to the nearest, which is the chosen behaviour. Final form (enum and/or description) settled during apply; `find_by_canonical` stays strict either way so an off-list emission degrades to a clean refusal rather than a wrong action.

### D2 — Colour vocabulary is exposed from `colour.rs` and injected into the schema
`colour.rs` gains a function returning the known vocabulary (named colours + white tones + scene names) derived from the existing tables. The control_lights tool schema/prompt carries this list and instructs: "map any colour, white tone, or scene the user names to the closest entry in this list." Because the target is always in-table, `colour::resolve(description)` succeeds and the spoken confirmation names an in-table colour.

*Alternative — let gemma emit a hex*: rejected per the colour-strategy decision (lower trust in gemma-e4b structured output; the curated table gives vetted xy values and predictable confirmations).
*Alternative — hand-copy the vocab into the prompt string*: rejected — drifts from the table. Generate it.

### D3 — Regex fast path unchanged; gemma is the generalisation layer
Known phrasings (exact alias + known colour) keep the zero-LLM regex path. Near-misses pay the existing picker/aggregator round-trip — the same cost any non-regex utterance already pays. Clean division of labour: regex = exact/fast, gemma = the long tail.

### D4 — Confirmation is the safety net
No new "are you sure" turn. The existing `dispatch_zone` confirmation ("Setting the {zone} lights to {canonical}.") already speaks the resolved zone and colour, so a wrong snap is audible and correctable. This is what makes best-guess snapping acceptable.

### D5 — Static `default_intent_*` path carries vocab but a representative roster
`default_intent_tools()` / `default_intent_prompt()` (CLI/eval, no live runtime) get the colour vocabulary and a representative zone list. The live per-install roster only exists on the orchestrator path via `tool_subset(&self)`.

## Risks / Trade-offs

- **gemma fails to snap/normalise reliably** → eval-gate it: add near-miss rows to the picker/aggregator corpus and check before done. Semantic mapping is gemma's strength (contrast the bare-percent arithmetic refusal), but it must be measured, not assumed.
- **Wrong snap acts on the wrong room/colour** → mitigated by D4 (spoken confirmation) and the non-destructive nature of a light command; the user re-asks.
- **Vocabulary list bloats the prompt / schema** → the colour table is ~70 entries and zones ~11; both are small. Acceptable token cost on the already-warm model.
- **Prompt/table drift** → mitigated by D2 (generate the vocab from the table) and by a test asserting the schema vocab matches `colour.rs`.

## Open Questions

- ~~Final `zone` schema form — `enum` of configured names vs enumerated description~~ **Resolved during apply: enumerated description (no JSON `enum`).** The eval gate (`eval-result.md`) showed zone snapping at 4/4 across two runs with description-only enumeration, so the heavier `enum` form was unnecessary. The load-bearing risk turned out to be *colour* adherence, not zones: gemma initially echoed exotic colour words verbatim (7/10); a prompt-strengthening pass (firmer "translate, never echo" instruction + diverse worked examples) lifted it to 9/10. `colour::resolve` / `find_by_canonical` stay strict either way, so a residual miss (`tangerine`) degrades to a clean spoken refusal rather than a wrong action (D4).
