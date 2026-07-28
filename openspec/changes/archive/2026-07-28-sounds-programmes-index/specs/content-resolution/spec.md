## MODIFIED Requirements

### Requirement: Resolver logs catalog short-circuit observability

The resolver SHALL log structured observability data for every on-demand `kind: "audio"` request so the team can measure how often the curated catalog short-circuit fires versus how often the merged Tier 1 + Tier 3 path runs to completion. This data is the input for future decisions about retiring or reshaping the curated catalog.

The merged-path log line SHALL additionally carry a `programmes_index_count`, counting the candidates contributed by the supplementary programmes index. That count SHALL be reported separately from both `tier1_count` and `tier3_count`, and folded into neither: `tier1_count` means "resolved by parsing an RSS feed", which these feedless entries never are, and `tier3_count` means "returned by the browser search", which they are not either. Keeping it separate is what makes the two existing counts still answer the questions they were added for — whether the curated catalog earns its keep, and how much the browser search contributes.

#### Scenario: Short-circuit log line on a curated-catalog hit

- **WHEN** the resolver short-circuits Tier 3 because Tier 1 produced a deterministic-clear hit
- **THEN** the resolver emits one structured log line including at least `rank_path_pre: "catalog_short_circuit"`, `tier1_count`, `short_circuited_tier3: true`, and the chosen `programme_id`

#### Scenario: Merged-path log line when the catalog does not win outright

- **WHEN** the resolver runs the merged path to completion (no short-circuit)
- **THEN** the resolver emits one structured log line including at least `rank_path_pre: "merged"`, `tier1_count`, `tier3_count`, `merged_count`, and `short_circuited_tier3: false`

#### Scenario: Programmes-index contributions are counted separately

- **WHEN** the merged path emits candidates drawn from the supplementary programmes index
- **THEN** the log line reports them in `programmes_index_count`
- **AND** `tier1_count` is unchanged by their presence
- **AND** a short-circuited request reports `programmes_index_count` of 0, because the index can never trigger the short-circuit

## ADDED Requirements

### Requirement: A supplementary programmes index sourced from the /programmes A–Z player slice

The resolver SHALL maintain a second in-memory catalogue index, built from the BBC `/programmes` A–Z **player** slice (`GET /programmes/a-z/by/<letter>/player.json?page=N`), which enumerates what is currently available to play and adds a measured 4,349 net-new entries.

It exists because the BBC podcast directory covers podcastable shows only and
omits titles that have no RSS feed — measured 2026-07-28, `Today`, `PM`, `The
World at One`, `The World This Weekend` and `BBC News` are all absent from its
1,004 entries.

This index is NOT a second Tier 1 source. "Tier 1" in this system names a
playback path, not a lookup: a candidate carrying `source: "tier1"` is played by
parsing its RSS feed and these entries have no feed. Every candidate produced
from this index SHALL therefore carry `source: "tier3"` and play by resolving
the brand PID to a child episode VPID through the `/programmes` JSON API, then
playing that VPID via Tier 2 MediaSelector. Such a candidate SHALL NOT count towards
`tier1_count` and SHALL NOT be eligible for the deterministic-clear Tier 1
short-circuit, whose contract is that the chosen candidate plays via RSS.

The index reflects **current availability and is not a stable membership
oracle**. The player slice is a churn index with holes — re-measured 2026-07-28
over a complete 523-page crawl, `The News Quiz` is absent from it while
remaining a BBC programme. (`The World at One` was recorded as absent on
2026-07-27; that reading was wrong. It is present as `World at One`,
`b006qptc` — the earlier probe compared exact title strings and the index
carries canonical `/programmes` titles, which often drop a leading article.
Any elimination decision consulting this index must therefore match titles the
way the resolver's scorer does, not by string equality.) A miss SHALL
therefore be treated as evidence that a title is not
currently available on the BBC, never as proof that it does not exist there; any
elimination decision that leans on this index SHALL state that distinction where
it is configured.

The index SHALL contain only programmes whose `ownership.service.type` is
`radio` and whose `programme.type` is `brand` or `series`. Bare episodes SHALL be
excluded: they compete with their own parent inside the high-confidence band, and
a confident wrong match on the play path *plays* the wrong thing.

Each entry's title SHALL be taken from the nested `programme.title`, which the
source already supplies un-inverted, and NOT from the outer A–Z display title,
which is inverted (`"Pact, The"`).

The index SHALL be keyed by programme PID, so that a PID appearing under more
than one letter yields exactly one entry (measured: 878 of 6,143 rows).

Each entry SHALL carry its kind (`brand` or `series`) and its first-broadcast
date, so that a title matching more than one PID can be resolved deterministically
in favour of a `brand` over a `series`, and below that in favour of the more
recent first-broadcast date. An entry missing a PID or a title SHALL be skipped
rather than fail the build, and the skip count SHALL be logged.

This index SHALL be kept separate from the podcast directory catalog and SHALL
NOT be merged into it. Membership of the directory catalog is itself the claim
that an RSS feed exists; these entries have none, and the two sets are
complementary rather than nested (measured: 100 directory entries are absent from
the player slice). A candidate produced from this index SHALL carry the href
shape the brand→episode resolver matches, `/sounds/brand/<pid>`, for **both**
kinds: that resolver works from the PID against the `/programmes` API and never
inspects the href, and a `series` entry resolves through it exactly as a `brand`
does.

#### Scenario: An index match is a Tier 3 candidate, not a Tier 1 one

- **WHEN** a heard query matches an entry in this index and not the podcast directory
- **THEN** the emitted candidate carries `source: "tier3"` and the href `/sounds/brand/<pid>`
- **AND** it is excluded from `tier1_count` and from the deterministic-clear Tier 1 short-circuit
- **AND** it plays via brand→episode resolution followed by Tier 2 MediaSelector, never via RSS

#### Scenario: Radio brands and series are indexed, everything else is dropped

- **WHEN** the resolver builds the index from an A–Z player page containing radio brands, radio series, radio episodes, television entries and entries with no ownership service
- **THEN** the resulting index contains exactly the radio brands and radio series
- **AND** contains no episode, no television entry, and no entry whose ownership service type is absent or null

#### Scenario: Titles come from the nested programme, already un-inverted

- **WHEN** an A–Z entry carries the display title `"Pact, The"` and a nested `programme.title` of `"The Pact"`
- **THEN** the index entry's title is `"The Pact"`
- **AND** no un-inversion transform is applied to it

#### Scenario: A PID listed under several letters yields one entry

- **WHEN** the same programme PID appears in more than one letter's pages
- **THEN** the index contains exactly one entry for that PID

#### Scenario: A title matching several PIDs resolves by kind then recency

- **WHEN** two index entries share a title
- **AND** one is a `brand` and the other a `series`
- **THEN** the `brand` is preferred
- **WHEN** two entries share a title and are the same kind
- **THEN** the one with the more recent first-broadcast date is preferred

#### Scenario: Malformed entries are skipped, not fatal

- **WHEN** an A–Z page contains an entry with no programme PID or no title
- **THEN** that entry is excluded from the index
- **AND** the count of skipped entries is logged
- **AND** every well-formed entry on the page is indexed normally
