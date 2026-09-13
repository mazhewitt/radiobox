# Spotify response model: stop discarding `artists` and `album` at the deserialisation boundary

Status: done (implemented 2026-08-02, scratch-loop — see Comments). Both
sub-items landed; `make test-all` outstanding as the loop's final gate. Split
out 2026-08-02 from [[04-spotify-side]] on mazda's instruction — "split out the
loopable elements"
Reported: 2026-07-26 (as part of 04)
Reporter: claude (architecture review)

## Why this is its own file

`04-spotify-side.md` is `ready-for-human` because it is gated on **Gate 1**, an
activations pull off the live host that no agent can do and that settles two
judgement calls (Spotify's strictness thresholds, and whether the extracted
queries are clean).

**Gate 2 is not gated on any of that.** It changes no behaviour on its own, is
entirely offline-testable, and is upstream of all three symptoms in 04. 04 says
so itself: *"Arguably this one could go to the loop ahead of Gate 1, since it
changes no behaviour on its own."* Holding an inert struct change behind a
week-long data pull costs a week and buys nothing.

04 stays `ready-for-human` and remains the home for A (match confidence), B
(resolve by description) and C (query extraction). **Nothing here decides any
of those** — this issue exists only to stop throwing the data away.

## Sub-item 1 — widen the response structs (the actual Gate 2)

`crates/radiobox-orchestrator/src/spotify/search.rs:28-52`:

```rust
struct RawTrack {
    uri: String,
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    popularity: Option<u32>,
}
```

Spotify's track objects in the **same response** carry a full `album` object
and an `artists` array. Both are dropped at deserialisation. That single
decision is upstream of:

- **no artist name to compare against** → no match confidence (04 §A)
- **no album on the track** → no containment queries, so *"the Doors album with
  Riders on the Storm on it"* cannot be answered (04 §B). Once this lands, that
  case is: `type=track` search → top track → `track.album.uri` → play. **One
  existing API call, no LLM, no new dependency.**
- `popularity` is deserialised, `#[allow(dead_code)]`, and never read.

**What to add:** `artists: Vec<RawArtistRef>` (name only, plus `uri` if free)
to `RawTrack`; `album: Option<RawAlbumRef>` (name + `uri`) to `RawTrack`;
`artists` to `RawAlbum`. Keep them `#[serde(default)]` — a missing field must
not fail the whole search response.

**Explicitly NOT in scope:** reading these fields anywhere. No scoring, no
verdict, no threshold, no query change. The point is that the diff is inert —
if `make test-local` behaviour changes at all, something is wrong.

**Test surface:** the existing deserialisation tests in `spotify/search.rs`,
extended with a fixture carrying a realistic nested `album` + `artists` payload.
Assert the fields survive the round-trip AND that a response *missing* them
still deserialises. Both directions matter — the second is what keeps this
inert.

**Watch for:** `#[allow(dead_code)]` will now be load-bearing on the new fields
too (nothing reads them yet). Add it deliberately with a comment saying which
slice will consume each, rather than letting a future reader delete an unread
field as cruft. That is exactly how `popularity` ended up fetched-and-ignored.

## Sub-item 2 — pin today's "play my Release Radar" behaviour

Independent of sub-item 1, and worth doing first because it is pure
characterisation.

04 §B flags this as a regression risk that **must not** be discovered later:

> The client has no library endpoints at all — the playlist path takes the
> first search result whose `owner.id == "spotify"`
> (`search.rs:306-325`). Release Radar *is* Spotify-owned so this probably
> surfaces something plausible, but it resolves via **public search, not the
> user's library**, so it may be finding a different user's playlist of the
> same name. Capture current behaviour before touching anything.

Write the characterisation test that captures what the code does today —
including the uncomfortable part (a public-search hit, not the user's own
playlist). Do **not** fix it. A test that documents surprising behaviour is the
whole deliverable; changing the resolution strategy needs auth-scoped endpoints
and is its own slice.

## Landing gate

`make test-local` green. No VM leg needed — both sub-items are offline.

## Where it lives

- `crates/radiobox-orchestrator/src/spotify/search.rs:28-52` — the lossy structs
- `crates/radiobox-orchestrator/src/spotify/search.rs:306-325` — the playlist path
- `crates/radiobox-orchestrator/src/spotify/search.rs:154-158` — `limit=5`, four discarded

## Related

- [[04-spotify-side]] — the parent; A/B/C all consume this and all stay
  `ready-for-human` behind Gate 1
- [[README]] — programme state of play

## Comments

### 2026-08-02 — scratch-loop: both sub-items landed, diff verified inert

Done in the issue's own order — sub-item 2 (characterisation) first, then
sub-item 1 — because 2 is the safety net for 1.

**Sub-item 2.** `search_playlist_resolves_via_public_search_not_user_library`
pins today's Release Radar resolution. The fixture puts the listener's OWN
playlist **first** in rank order with `owner.id: "mazda"` and a stranger's
identically-named `spotify`-owned playlist second; today's code picks the
stranger's. That ordering is what makes it a real discriminator rather than a
test that passes for the wrong reason.

Not fixed, per the issue. Worth recording *why* it is not a defect: the spec
already says this. `openspec/specs/spotify-playback/spec.md:42-48` —
*"picks the top playlist owned by `spotify` (else the top playlist by any
owner)"*. So the library-vs-public-search gap is a **spec-level** question, not
a code bug, and changing it needs auth-scoped endpoints. No spec delta opened;
the test's doc comment says all of this inline so a future reader does not
"fix" it.

**Sub-item 1.** `RawTrack` gains `artists: Vec<RawArtistRef>` and
`album: Option<RawAlbumRef>`; `RawAlbum` gains `artists`. New `RawArtistRef` /
`RawAlbumRef` carry `name` + `uri`. Every new field is `#[serde(default)]`
`#[allow(dead_code)]` with a doc comment naming its consumer slice (04 §A or
§B), so the next reader does not delete an unread field as cruft — which is
exactly how `popularity` ended up fetched-and-ignored.

**Inertness verified, not assumed.** No production code reads any new field:
the only `.artists` hit above the test module is `parsed.artists` (the
top-level `SearchResponse` page, pre-existing) and every `.album` hit is
`q.album` on `StructuredQuery`. `RawArtistRef`/`RawAlbumRef` appear nowhere
outside `search.rs`.

**Mutation-tested.** Each new assertion was killed on purpose and restored
byte-identically:

| Mutation | Result |
|---|---|
| `#[serde(skip)]` on `RawTrack.artists`/`.album` | round-trip test RED, missing-field test stayed GREEN — correct discrimination (independently re-run in the main loop) |
| drop `#[serde(default)]` from `RawAlbum.artists` | missing-field test RED |
| invert the owner check to `!= "spotify"` | characterisation test RED, plus the pre-existing `search_playlist_field_prefers_spotify_owner` |
| drop `#[serde(default)]` from `RawTrack.album` | **SURVIVED** — see below |

The survivor is not a gap in the tests. serde already maps a missing field to
`None` for `Option<T>`, so `#[serde(default)]` there is a no-op that no test
can kill. It is kept because it states intent, and the same redundancy exists
on the pre-existing `popularity`. Recorded so nobody reads that survival as an
untested assertion later.

**Size gate — the baseline was raised, deliberately.** `search.rs` went
1082 → **1230**, i.e. 48 lines past the +100 band that landed earlier the same
day in [[../archive/oversized-source-files/01-decompose-oversized-source-files]]. The
gate fired and forced the decision, which is the design working. Accepted via
`./scripts/check-source-file-size.sh --update-baseline`, landing as a one-line
baseline diff. Nothing was relocated into a `*_tests.rs` sibling to dodge the
count. If the band should be spent elsewhere, the fixture can be compacted —
but that costs the realistic-nested-payload property this issue asked for.

Note for the programme: the earlier review estimate that this slice would "fit
comfortably inside the 100-line band" was wrong — it needed 148.

`cargo test -p radiobox-orchestrator spotify::search::` 27 passed;
`make test-local` green.
