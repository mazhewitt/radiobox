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
from this index SHALL therefore carry `source: "tier3"` and play via the
`/programmes` brand→episode resolution described in "Brand candidates resolve to
a playable episode without a browser". Such a candidate SHALL NOT count towards
`tier1_count` and SHALL NOT be eligible for the deterministic-clear Tier 1
short-circuit, whose contract is that the chosen candidate plays via RSS.

The index reflects **current availability and is not a stable membership
oracle**. The player slice is a churn index with holes — measured 2026-07-27,
`The News Quiz` and `The World at One` were absent from it while both remained
BBC programmes. A miss SHALL therefore be treated as evidence that a title is not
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
