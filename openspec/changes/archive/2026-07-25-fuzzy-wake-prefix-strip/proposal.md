# Proposal: fuzzy wake-prefix stripping for ASR renderings of "Jarvis"

## Why

The existing wake-phrase strip (`radiobox_orchestrator::wake_phrase`) is a
case-insensitive, find-last-match regex built around the assumption that
Whisper's mis-hearings of "hey jarvis" start with a `j`-word (java, javid,
jevis, ...). That assumption breaks down for a second class of ASR error:
Whisper renders the wake phrase as ordinary content words that don't start
with `j` at all. Real household transcripts from the 2026-07-24 voice-failure
audit (`.scratch/voice-reliability/`) and the 2026-07-25 medium.en bench
(`.scratch/voice-reliability/01-.../bump-asr-to-medium-en`):

- small.en: `my job is resume.` (F2, turn `a647afb8`) — the regex's
  `(hey|hi|ok|okay|ay|may|my)` + j-word alternation partially matches "my
  job" (job starts with j!) and leaves `is resume.` — the residual "is"
  poisons routing to an `unknown_entity` error.
- small.en: `my job is resume playing.` (F3, turn `8371d0e1`) — same partial
  match, residual `is resume playing.` routes to now-playing instead of
  resume.
- small.en: `great jarvis, increased volume.` (F7, turn `0b15e7a1`) — "great"
  isn't in the regex's hey-prefix alternation, so the strip misses entirely
  (`stripped=false`) and the picker sees "great jarvis, increased volume."
  verbatim, misrouting to the bbc skill.
- medium.en (now prod-bound per `bump-asr-to-medium-en`): `your job is
  increase volume.`, `the day job is resume playing.` — medium.en fixed the
  *command* words but still garbles the wake prefix on roughly half of
  clips, in patterns the existing regex doesn't cover at all ("your", "the
  day" is content-shaped, not hey-prefixed). A third medium.en rendering,
  `play jarvis resume.`, is NOT covered by this change — see "Rejected
  entry" under Decision below.

None of these are literal-ish "hey"-prefixed j-word variants, so the current
regex's design (built around a `hey|hi|ok|...` prefix or a bare leading
j-word, both licensed by the wake-source preroll guarantee) cannot cover
them without becoming dangerously permissive (matching "hey" + any word
would eat real commands like "hey, play jazz").

## Decision

Add a second, distinct strip pass: a small, explicit **data table** of known
ASR renderings of the wake phrase, tried before the regex pass, for
`source=wakeword` only. Table-driven (not scattered regex alternations) per
the issue's explicit direction — each entry is an exact, ordered sequence of
normalized (lowercased) word tokens, matched only at the very start of the
transcript. This keeps the false-positive surface auditable (a fixed list of
known-bad renderings) rather than open-ended (a permissive multi-word
regex).

The fuzzy pass runs strictly BEFORE the regex pass because the regex's own
`my` + j-word alternation partially matches these same transcripts and
produces a *worse* result — e.g. on `my job is resume.` the regex leaves the
poisoned `is resume.`, whereas the fuzzy table's `my job is` entry consumes
the whole prefix and leaves the clean `resume.`. Trying fuzzy first lets it
pre-empt that partial regex match.

The fuzzy pass never applies to `source=follow_up`: follow-up transcripts
have no preroll guarantee that a wake phrase precedes the command, so the
literal-word table entries ("great jarvis", "good job", ...) are unsafe
there — a real follow-up utterance could legitimately start with those
words. `source=follow_up` keeps its existing conservative
hey/hi/ok/okay/ay/may/my + j-word regex only (per the prod incident behind
`.scratch/voice-turn-mixup/01-followup-wake-prefix-not-stripped.md` — that
fix already drew this line for the regex; the fuzzy table respects it).

### Rejected entry: `play jarvis`

An early draft of the table included `&["play", "jarvis"]`, targeting the
medium.en rendering `play jarvis resume.` (the third F2-shaped clip from the
`bump-asr-to-medium-en` bench). Review caught that this entry regresses a
real, unbounded class of legitimate commands: "play jarvis <artist/track/
podcast>" is a plausible thing to actually say (e.g. "play Jarvis Cocker" —
Pulp's frontman), and DEFAULT_PATTERN's regex pass does NOT match it today,
so it currently reaches the LLM verbatim. The unguarded `play jarvis` entry
would have silently stripped `play jarvis cocker` down to `cocker`, an
over-stripping regression strictly worse than the one corpus clip it fixed.
**The entry was dropped from the table.** `play jarvis resume.` is therefore
NOT covered by this change — it falls through the fuzzy pass, is also
missed by the regex pass (it isn't hey-prefixed and doesn't start with a
`j`-word), and reaches the LLM unstripped, same as today. This is an
accepted residual gap (see Risk in Impact below): the F2 medium.en clip is a
single corpus observation, not (yet) a recurring pattern, so leaving it
unfixed is preferable to shipping an entry that corrupts a whole class of
real "play jarvis <name>" requests. If `play jarvis <command-word>`
renderings recur in the nightly audit, revisit with a narrower guard — e.g.
only fire when nothing meaningful follows "jarvis" (an end-of-utterance or
closed-vocab-command-word check), which "resume." satisfies but "cocker" or
"cocker on spotify" do not — rather than re-adding the unguarded entry.

Observability: when the fuzzy pass fires, the orchestrator logs
`stripped_fuzzy=true` and `fuzzy_removed=<text>` on the existing per-turn
"post-ASR transcript ready" log line (and on the `wake.stripped_empty`
short-circuit line, if the entire transcript was fuzzy wake-prefix). This
lets the nightly over-stripping audit (`.scratch/voice-reliability/06-...`)
watch specifically for fuzzy false positives, separately from regex misses.

### Table entries shipped

| entry (normalized tokens) | source transcript |
|---|---|
| `the day job is` | medium.en: "the day job is resume playing." |
| `your job is` | medium.en: "your job is increase volume." |
| `my job is` | small.en: "my job is resume(.|playing.)" |
| `good job` | small.en: "good job, it was a play radio 4." |
| `great jarvis` | small.en: "great jarvis, increased volume."/"play radio 4."/"pause." |
| `job is` | bare fallback for "job is ..." without a leading pronoun |
| `javas` | listed in the issue as a known rendering |
| `javis` | listed in the issue as a known rendering |

Each entry's first word is unique across the table, so match order does not
affect which entry (if any) fires.

### Guards

- Start-anchored: the first fuzzy-matched token must begin at byte 0 of the
  transcript, modulo leading whitespace/dashes (same dialogue-dash tolerance
  the regex pass already has for Whisper's `"- hey, jarvis."` dialogue-mode
  artefacts). A table word appearing mid-utterance (e.g. "play the **my job
  is** done podcast") must never strip.
- No entry targets a content-verb-plus-name shape ("play `<anything>`") —
  the rejected `play jarvis` entry (above) is the concrete lesson: an entry
  whose second token could plausibly be an artist/track/podcast name is a
  standing over-stripping risk and was excluded rather than guarded
  narrowly, for this first cut.
- Every entry's first word is unique across the table (enforced by a unit
  test, `fuzzy_wake_prefix_entries_have_unique_first_words`), so match order
  can never matter and a future table edit that breaks the invariant fails
  CI immediately.
- Whole-transcript match (no content left, e.g. "my job is.") yields the
  same `StrippedEmpty` outcome as the regex pass's wake-phrase-only case,
  short-circuiting to the late-boop rather than invoking the LLM on an
  empty string.
- `RADIOBOX_WAKE_PHRASE_STRIP_REGEX` is untouched — it continues to
  configure only the regex pass; the fuzzy table is not currently
  configurable (it's a fixed Rust constant), matching the issue's "keep it
  a data table, not scattered regexes" framing rather than adding a second
  environment-configurable surface for a first cut.

## What Changes

- `crates/radiobox-orchestrator/src/wake_phrase.rs`: add a
  `FUZZY_WAKE_PREFIXES` data table, a `strip_fuzzy_wake_prefix` matcher, and
  a composed `strip_wakeword(transcript, pattern) -> (StripOutcome, Option<String>)`
  entry point that tries the fuzzy table before falling back to the existing
  `strip`. `maybe_strip` (used by both `wakeword` and `follow_up`) is
  unchanged — `follow_up` keeps calling it directly and is unaffected by the
  new fuzzy pass.
- `crates/radiobox-orchestrator/src/http/listen/mod.rs`: for
  `source=wakeword`, call the new `strip_wakeword` instead of `maybe_strip`;
  other sources keep calling `maybe_strip`. Adds `stripped_fuzzy` and
  `fuzzy_removed` fields to the existing "post-ASR transcript ready" and
  `wake.stripped_empty` log lines.
- `openspec/specs/speech-understanding/spec.md`: the "Wake-phrase strip
  before LLM invocation" requirement is extended (MODIFIED) to document the
  fuzzy table pass, its guards, and the new observability fields, alongside
  the pre-existing regex-pass behaviour (which is unchanged).

## Capabilities

### Modified Capabilities

- `speech-understanding`: extend the "Wake-phrase strip before LLM
  invocation" requirement to add the fuzzy data-table pass (source=wakeword
  only, tried before the regex pass) and its observability fields.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/wake_phrase.rs` (new table +
  matcher + composed entry point, additive — existing `strip`,
  `strip_follow_up`, `maybe_strip` and their tests are unchanged),
  `crates/radiobox-orchestrator/src/http/listen/mod.rs` (call-site swap for
  `source=wakeword` + two log-line field additions).
- **Sibling coupling**: complements `bump-asr-to-medium-en`, which fixed
  medium.en's command-word accuracy but explicitly left the wake-prefix
  garble ("your job is...", "the day job is...") as this issue's residual
  risk. Together they close most of the F2/F3/F7-shaped misroute cluster
  from the 2026-07-24 audit — `play jarvis resume.` (part of F2's
  medium.en shape) remains an accepted gap; see "Rejected entry" above.
- **Risk — under-stripping**: a fixed table is inherently incomplete — new
  ASR renderings not in the table fall through to the regex pass (or through
  unstripped, same as today). The `stripped_fuzzy`/`fuzzy_removed`
  observability is added specifically so the nightly audit (issue 06) can
  catch both under-stripping (new renderings) and over-stripping (a table
  entry firing on real content) as they're discovered, without needing a
  code change to see them.
- **Risk — why `good job` and `job is` are acceptable openers**: these are
  the two loosest entries in the table (a single common English phrase and
  a two-word fragment), so they carry the most over-stripping exposure of
  the shipped set. Two things bound that risk: (1) the fuzzy pass only ever
  runs for `source=wakeword` — the satellite's wake detector has already
  fired and the preroll buffer guarantees the WAV starts at wake-detect, so
  the transcript's opening words are overwhelmingly the (mis-heard) wake
  phrase rather than free-form content, the same gate the existing regex
  pass relies on; (2) base-rate: "good job" and "job is" as the first two
  words of a genuine BBC/Spotify/timer/etc. command are rare in the
  observed household corpus (zero occurrences across the 2026-07-24/25
  bench and the existing regex-pass test corpus) versus the multiple
  confirmed clips where they ARE the mis-heard wake phrase. Both entries
  remain visible to the nightly audit's `stripped_fuzzy` signal, so a false
  positive would surface rather than silently misroute.
- **Operational note — no environment kill-switch (yet)**: unlike the regex
  pass (`RADIOBOX_WAKE_PHRASE_STRIP_REGEX`), the fuzzy table is a fixed Rust
  constant with no environment override. If a shipped entry turns out to
  over-strip in production, the fix requires a code change and a normal
  deploy (`make deploy-vm` / prod rollout) — there is no way to disable a
  single bad entry, or the fuzzy pass as a whole, without a redeploy. This
  is an accepted trade-off for a first cut (the issue's "keep it a data
  table, not scattered regexes" framing was about matching logic, not about
  adding a second env-configurable surface). A follow-up worth considering
  if the table grows or a bad entry ships: a
  `RADIOBOX_WAKE_PHRASE_FUZZY_DISABLE` boolean kill-switch that skips the
  fuzzy pass entirely (falling back to regex-only behaviour), so an
  over-stripping incident can be mitigated with a config flip instead of a
  code deploy. Not implemented here — flagged for a future change if the
  operational need materializes.
- **No deploy/infra changes** — pure orchestrator logic, ships on the next
  normal `make deploy-vm` / prod rollout.
