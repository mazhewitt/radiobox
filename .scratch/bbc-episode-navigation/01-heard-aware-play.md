# Heard-aware play: resume part-heard, offer unheard

Status: ready-for-human — all decisions taken 2026-09-11 (README D5, D8–D11).
Prerequisite (D7) landed 2026-09-11 — `fix-content-resolution-service-spec-contradiction` archived. Promote with
`/opsx:propose bbc-episode-navigation`.
Reported: 2026-09-11
Reporter: mazda (real failure: "play More or Less" replayed the episode just
heard; there was no way to ask for a different one)

## The turn

1. "play more or less" → resolves exactly as today (catalog short-circuit,
   `b006qshd`, tier 1).
2. Before playing, the orchestrator fetches the programme's episode listing
   (new, see below) with `heard` flags.
3. Newest item **not heard** → play it from the start, as today. Nothing
   changes for a programme you keep up with.
3b. Newest item **part-heard** (saved position above the floor, below the
   heard threshold) → play it and seek to the saved position, confirmation
   *"Playing More or Less, <title>, from 14 minutes in."* No question.
4. Newest item **heard** → speak *"You've already listened to the latest
   episode. Would you like me to find one you haven't listened to?"* and open
   the follow-up window with one candidate: the newest unheard episode
   (`programme_id` = its episode pid, `label` = its title).
   - "yes" / anything the decider maps to the candidate → `RunAnswer` plays
     it; confirmation names it: *"Playing More or Less, Is every card
     shuffle unique?"* — and if *that* episode is part-heard, it resumes and
     the confirmation adds "from N minutes in" (same rule as 3b).
   - "no" → play the latest anyway (D6).
   - silence / timeout → nothing plays (D6).
5. No unheard episode (same edition, D10) within the listing cap → *"You've
   heard everything recent, playing the latest."* and play the latest (D11).

## Design sketch

**Resolver**
- `PlaybackState` gains `programme_id` and `episode_pid` for on-demand items
  (tier 1: from the feed `<guid>`; tier 3: from the brand→episode step).
- **Heard store** (D5): a JSON file on the resolver's existing state volume,
  keyed by episode pid: `{ programme_id, last_position_s, max_position_s,
  duration_s, last_played_at }`. Written on `eof-reached` (position =
  duration), on stop/pause, and on the next `/play` (whichever comes
  first), from the `playback-time` observer already in `mpvEvents.ts`.
  `last_position_s` drives resume (the user may have rewound);
  `max_position_s` drives `heard`. Both derived flags (`heard`,
  `resume_from_s`) returned on the listing. Fire-and-forget, `warn` on write failure, never blocks playback.
- **Resume** = the existing restart mechanics: after first-playing, `POST
  /seek { position_s: resume_from_s }` (absolute), the same call
  `playback_control restart` makes with 0. Only for on-demand; live radio
  never resumes.
- `GET /programmes/:pid/episodes` → newest-first `[{ episode_pid, title,
  subtitle, published_at, duration_s, heard }]`, capped (50). Reuses
  `fetchFeedText` + parser from `tier1Rss.ts`.
- `POST /play/chosen` accepts optional `episode_pid`; tier 1 plays that item
  instead of `items[0]`. **Deploy landmine:** the body is
  `additionalProperties: false` and the orchestrator posts the whole
  candidate, so the resolver must ship before or with the orchestrator (see
  the `phonetic` comment at `playRoute.ts:135`).

**Orchestrator**
- On a tier 1 `DeterministicClear`/ranked pick, call the listing; branch
  per the turn above. One extra resolver round-trip (feed fetch, ~700 ms
  for a 2.7 MB feed) on the fast path — acceptable, but measure; a short
  listing cache in the resolver (feeds are `max-age=300`) would hide it.
- New question prompt + a `PickFrom` clarification with one episode
  candidate. Verify the decider's handling of a bare "yes"/"no" against a
  single candidate — the shipped "did you mean X?" path is the precedent,
  but "no → play latest anyway" is a new outcome (today "no" dismisses).
- `RunAnswer` re-entry posts `/play/chosen` with `episode_pid`.
- **`last_bbc.position_s` is deleted (D5).** The provider-named-resume cold
  path re-plays by `episode_pid` (stored in `last_bbc` in place of the
  title for on-demand) and lets the resolver's `resume_from_s` do the seek.
  Spec delta to `provider-named-resume` in this change.
- Edition filter (D10): edition = pid prefix (`m0`/`w3ct`/`p0`) and a
  duration band around the anchor; the listing takes an optional
  `edition_of=<episode_pid>` so the filter lives in one place.
- Confirmation text gains an optional "from N minutes in" suffix (minutes
  only, rounded down; "from 1 hour 5 minutes in" for long programmes).
  Spoken *before* the seek lands is fine — the seek is sub-second.

## Out of scope

- Any "continue where you left off?" question (D1 — the BBC Sounds behaviour
  we are explicitly avoiding).
- Tier 3 brands: `children.json` is page-1-alphabetical for big brands
  (`brandEpisode.ts:202`), so a heard-aware listing there is unreliable.
  First cut: tier 3 plays as today, no question.
- Spotify shows (they have their own episode page; could follow the same
  shape later).

## Test surface

- Resolver unit: heard store write on eof / stop / next play; `heard`
  derivation at the threshold; listing from the `tier1Rss` fixture with
  flags; `/play/chosen` + `episode_pid` selects the item; unknown pid →
  typed error.
- Orchestrator unit: listing with newest heard → question + one-candidate
  clarification; newest unheard → plays immediately from 0; newest
  part-heard → play + seek + "from N minutes in" and **no question**;
  position under 120 s → from 0, no suffix; edition filter skips the other
  edition's items; all-heard → announcement + latest; "no" → latest;  Decider fake returns `Answer`/`Dismiss`.
- Regression pin for the rule: newer episode exists AND an older one is
  part-heard → plays the newer one, no mention of the older one.
- Routing corpus: "yes"/"no"/"play it anyway" rows for the new window.
- `make test-all` legs: (a) play More or Less, seek to 40 %, stop, "play
  more or less" → same `episode_pid`, `mediaTime` ≈ 40 %, confirmation
  carries "from N minutes in"; (b) seek to 95 %, stop, "play more or less"
  → spoken question, answer "yes", `episode_pid` is the second listing
  item.

## Comments

(none yet)
