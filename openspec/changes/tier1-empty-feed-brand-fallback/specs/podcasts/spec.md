## MODIFIED Requirements

### Requirement: Podcast name resolution

The merged on-demand path's Tier 1 leg SHALL match the heard name against the canonical titles of all directory catalog entries, using the same normalised token-overlap scoring (`scoreTitle`) that the merged path applies to Tier 3 candidates. Short-circuit eligibility SHALL be governed by the existing `HIGH_CONFIDENCE` threshold. When two entries' titles score equally, the entry with the most recent last-publish date SHALL win. When no entry reaches `HIGH_CONFIDENCE` by token overlap, a phonetic pass (Double Metaphone over precomputed title encodings) MAY contribute at most one additional candidate to the merged set; a phonetic-only match SHALL score below `HIGH_CONFIDENCE`, SHALL NOT short-circuit Tier 3, and SHALL be marked `phonetic: true` on the emitted candidate. The catalog SHALL NOT carry alias lists. A canonical BBC programme ID supplied as the `name` argument SHALL be detected by regex (`^[bmp][0-9a-z]{7}$`) at the call site — BBC PIDs are issued with `b`, `m` and `p` prefixes (`b006qskw` = PM, `m002bl0x` a TV episode, `p002vsmz` = BBC News), and the earlier `b`-only regex rejected the other two outright.

Every candidate this leg contributes SHALL carry the `phonetic` flag explicitly — `true` for the phonetic pass's contribution, `false` for a token match and for a raw-PID passthrough — never absent. Absent and `false` are different things over the wire, and a consumer that has to guess which one it is received cannot enforce anything. Marking the candidate is a required behaviour of this leg and not merely a convenience for the orchestrator: design D6 of `2026-07-07-catalog-from-podcast-directory` promised that a sound-alike would never auto-play, that promise was enforceable only downstream, and for a month nothing enforced it because the produced candidate was indistinguishable from a token match. Scoring the candidate below `HIGH_CONFIDENCE` stops it short-circuiting the resolver; it does not stop it being played. The flag is what makes the guarantee reach the play decision.

A phonetic candidate's **emitted** score SHALL be capped at a stated constant that sits above every shipped `MIN_PLAUSIBLE` default and below every shipped `HIGH_CONFIDENCE` default, rather than being whatever the token scorer happens to produce for a title the heard words never matched. This states the "scores below `HIGH_CONFIDENCE`" requirement above by construction at the producer instead of as a consequence of the scorer's arithmetic, alongside the existing single-token cap that closes the same shape of loophole. The cap SHALL only ever lower a score, and SHALL NOT put the candidate below `MIN_PLAUSIBLE`: a sound-alike must remain rankable, offerable in a clarification and playable once confirmed — it must only stop being auto-playable.

The cap alone SHALL NOT be relied on as the whole of that guarantee, and the reason is worth stating rather than leaving implicit: no emitted number is robust against a consumer whose threshold is configured below it, and `RADIOBOX_RESOLVER_HIGH_CONFIDENCE` and `RADIOBOX_RANK_HIGH_CONFIDENCE` are independently configured on different hosts. The configuration-independent half of the guarantee lives with the consumer — see `content-resolution`'s "The fast path never opens a window".

#### Scenario: A phonetic candidate's emitted score is capped

- **WHEN** a phonetic pass contributes a candidate whose raw token score against the heard query is above the cap
- **THEN** the emitted `score` is the cap, not the raw score
- **AND** the cap governs the merged ordering too, so the sound-alike cannot outrank a token match scoring between the cap and its raw score
- **AND** the emitted score is still at or above `MIN_PLAUSIBLE`, so the candidate can still be offered for confirmation
- **WHEN** the phonetic candidate's raw token score is already below the cap
- **THEN** its own lower score is emitted unchanged

A PID that is present in the directory catalog SHALL resolve to that catalog entry as a Tier 1 candidate. A PID that is NOT in the catalog SHALL be contributed as a Tier 3 brand candidate (`/sounds/brand/<pid>`), NOT as Tier 1: `source: 'tier1'` asserts that a public RSS feed exists, and Sounds-only brands (BBC News, PM, Today) have no feed. The Tier 1 cascade falls back to the brand only when the feed is empty or missing and no `episode_pid` was requested (see "Empty or missing Tier 1 feed falls back to the Sounds brand" in `content-resolution`); that fallback is a safety net for a feed that has gone away, not a licence to claim Tier 1 for a PID with no catalog entry — doing so would pay a wasted RSS round trip on every such turn and turn any pid-specific play of it into a failed turn.

#### Scenario: Heard name matches a directory title strongly enough to short-circuit

- **WHEN** the user utters "play more or less"
- **AND** the directory catalog holds an entry titled "More or Less"
- **THEN** `scoreTitle("more or less", "More or Less")` returns at least `HIGH_CONFIDENCE`
- **AND** the Tier 1 leg returns that entry as the candidate
- **AND** the merged path short-circuits Tier 3

#### Scenario: Duplicate titles tie-break on freshness

- **WHEN** the heard name scores equally against two catalog entries with the same title (e.g. the Radio 4 and World Service editions of "More or Less")
- **THEN** the Tier 1 leg SHALL return the entry with the most recent last-publish date

#### Scenario: Phonetic near-miss surfaces a candidate without short-circuiting

- **WHEN** the user's heard name (e.g. a misheard "moral less") scores below `HIGH_CONFIDENCE` against every catalog title by token overlap
- **AND** its Double Metaphone encoding matches a catalog title's encoding
- **THEN** the Tier 1 leg SHALL contribute that entry to the merged candidate set with a score below `HIGH_CONFIDENCE`
- **AND** the merged path SHALL NOT short-circuit Tier 3 on that candidate

#### Scenario: A phonetic contribution is distinguishable from a token match

- **WHEN** the Tier 1 leg contributes both a below-threshold token match and a phonetic assist for the same query
- **THEN** the phonetic assist carries `phonetic: true` and the token match carries `phonetic: false`
- **AND** both fields are present on the emitted candidates rather than absent

#### Scenario: Heard name does not match any catalog title strongly enough

- **WHEN** the user utters a name that no catalog title scores against at or above `HIGH_CONFIDENCE` and no phonetic match exists
- **THEN** the Tier 1 leg contributes no candidate to the merged set
- **AND** the merged path proceeds with whatever Tier 3 returns
- **AND** the resolver SHALL NOT 404 solely on the basis of a Tier 1 miss

#### Scenario: A canonical PID is accepted as a name

- **WHEN** the user runs `radiobox play audio b006qykl`
- **THEN** the resolver recognises the input as a canonical programme ID by regex
- **AND** does NOT depend on a catalog entry to do so

#### Scenario: A b-, m- or p-prefixed PID is recognised

- **WHEN** the `name` argument is `b006qskw`, `m002bl0x` or `p002vsmz`
- **THEN** the call site detects it as a programme ID rather than scoring it as a title

#### Scenario: A PID absent from the catalog resolves via the brand path, not RSS

- **WHEN** the `name` argument is a PID with no directory catalog entry (e.g. `p002vsmz`, the BBC News brand, which has no podcast feed)
- **THEN** the candidate carries `source: 'tier3'` with href `/sounds/brand/<pid>`
- **AND** resolution does NOT enter the Tier 1 RSS path, which has no feed to read for it
