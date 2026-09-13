# BBC episode navigation — don't replay what I've heard; let me move through a programme

Umbrella for "I listened to the latest More or Less and wanted to hear a
different one, and couldn't say it". Captured 2026-09-11 from an exploration
session with mazda.

**The feature (mazda, 2026-09-11):**

> "Hey Jarvis, play More or Less" … "You've already listened to the latest
> episode. Would you like me to find one you haven't listened to?" … "Yes"
> … *(plays the newest episode you haven't heard, naming it)*

**Scope:** heard-aware play, silent per-episode resume, explicit stepping.

**Resume rule (mazda, 2026-09-11):** never ask "continue where you left off?"
— that BBC Sounds prompt, fired when a *newer* episode exists, is the thing
to avoid. Plain "play X" always selects the latest episode. Whatever episode
gets selected (the latest, an older one you stepped back to, an unheard one
you said yes to) resumes from its saved position if it has one, and the
confirmation says so: *"Playing More or Less, Is every card shuffle unique?,
from 14 minutes in."* Resume is a property of the chosen episode, never a
question.

| # | Issue | Status |
|---|---|---|
| 01 | Heard-aware play: resume part-heard, offer unheard | **SHIPPED 2026-09-12** → archived as `openspec/changes/archive/2026-09-12-bbc-episode-navigation/`; capability spec `openspec/specs/episode-navigation/` (issue file removed) |
| 02 | Explicit stepping: "the one before", "last Saturday's" | **SHIPPED 2026-09-12** → `openspec/changes/bbc-episode-stepping/` (archive pending; issue file removed); `episode` selector on `play_audio`, shared `episode_selector/` module, cursor = listing `last_played_at`, bare phrases as a regex claim, misses spoken, "next" on the newest asks |
| 03 | Pick an episode by topic, or from a spoken list | **SHIPPED 2026-09-13** → `openspec/changes/bbc-episode-topic-and-list/` (archive pending; issue file removed); `Topic` selector class + pure `skills::episode_topic` scorer (asymmetric query coverage, `CONFIDENT` 0.6 / `MARGIN` 0.15), listing `description` + `?limit=`, three-candidate `Choose` window with ordinal pre-check, seventh tool `list_episodes`, and the resolver-generated contract fixtures under `contracts/resolver/` |

## What we established

**Today's behaviour.** BBC on-demand always plays the newest item: tier 1
takes `items[0]` of the RSS feed (`resolver/src/tiers/tier1Rss.ts`), the
tier 3 brand path picks the latest child. `next`/`previous` on the BBC
provider are deliberately refused with "there's nothing to skip on the radio"
(`playback` spec). The resolver's `PlaybackState` holds a title and tier for
the current item; the programme id is stored only for live stations. Nothing
anywhere records which episode played — the activations buffer records the
*request* (`name: "more or less"`), not the served episode.

**Metadata we actually have** (verified 2026-09-11 against the live More or
Less feed, `p02nrss1` → 301 → `b006qshd.rss`, 1,139 items): per item a
title (the topic question), pubDate, `itunes:duration`, an episode pid via
`<guid>urn:bbc:podcast:<pid>` / `<ppg:canonical>`, a one-line
`itunes:subtitle`, and a rich description with segment timestamps and guests.
**There are no episode numbers**: no `itunes:episode`/`itunes:season` in any
feed checked (`b006qykl`, `b006qshd`, `p02nq0gn`, `b04lg7kg`), and
`/programmes` JSON `position` is `null` on every child of More or Less, In
Our Time, The Archers and Desert Island Discs. Numbers exist only for
brand→series→episode drama structures. "Episode 3" has no meaning here.

**What BBC Sounds does.** One flat newest-first list per brand (title,
one-line summary, date, duration), no series, no filter, no in-brand search,
no next/previous control. Autoplay continues into the next-*older* item.
Listeners identify episodes by topic and date, never by number.

**The mixed-edition landmine.** The More or Less feed interleaves the Radio 4
edition (28 min, `m0…` pids), the World Service edition (9 min, `w3ct…`
pids) and bonus episodes (~6 min, `p0…`). "The newest one you haven't
heard" after the Radio 4 episode is, naively, the World Service cut of the
same week.

**Machinery already in place.**
- The follow-up window + closed-prompt decider + `RunAnswer` re-entry
  (`continued-conversation`, `follow_up.rs`). The shipped "I'm not sure. Did
  you mean More or Less?" question is a *one-candidate* `PickFrom`; a "yes"
  reply resolves to that candidate. 01's question is the same shape with a
  different prompt and an episode as the candidate.
- Spotify's `EpisodeSelector` classifier + `parse_relative_date`
  (`crates/radiobox-orchestrator/src/spotify/episodes.rs`, `episode_date.rs`)
  for 02. Deterministic, provider-agnostic, should be lifted not duplicated.
- The resolver already observes mpv `eof-reached` and `playback-time`
  (`mpvEvents.ts`), which is everything "heard" needs.

## Decisions settled

| # | Decision | Why |
|---|---|---|
| D1 | **Resume is silent and per-episode.** The store records position as well as heard; a selected episode with a saved position resumes and *tells* you. It never changes *which* episode is selected and never asks. | mazda 2026-09-11 (revised the same day from "no resume") |
| D2 | **Plain "play X" always selects the latest episode**, then: unheard → play from the start; part-heard → resume + tell; heard → ask "find one you haven't listened to?". | mazda 2026-09-11 — this *is* the feature |
| D3 | **Direction follows Spotify's spec:** previous/before/older/earlier = older; next/after/newer = newer. | Cross-provider consistency; Sounds autoplay reads downwards too |
| D4 | **No "episode N".** A bare number is `Unrecognised` on the BBC path. | No numbers exist in the metadata |
| D5 | **The resolver owns played/position memory — the only owner.** `last_bbc.position_s` is deleted; the provider-named-resume cold path reads the position from the resolver and replays by `episode_pid`. `provider-named-resume` spec delta ships in the same change. | mazda 2026-09-11; resolver alone sees EOF + playback-time |
| D7 | **Debt 12 is a separate spec-only change, landed first.** | mazda 2026-09-11 |
| D8 | **Heard = EOF or max position ≥ 90 % of duration.** Below that the episode is part-heard and resumes. | mazda 2026-09-11 |
| D9 | **Resume floor = 2 minutes.** A saved position under 120 s plays from the start, no suffix. | mazda 2026-09-11 |
| D10 | **Same edition as the anchor.** Unheard-offer and stepping stay in the edition of the heard/playing item (pid prefix + duration band). | mazda 2026-09-11 |
| D11 | **All 50 recent heard → "You've heard everything recent, playing the latest."** No question, no deeper search. | mazda 2026-09-11 |
| D12 | **"Next" on the newest episode asks about the one before** via the same one-candidate window. | mazda 2026-09-11 (issue 02) |
| D13 | **Topic picks auto-play a confident match and name it;** only ambiguous matches ask. | mazda 2026-09-11 (issue 03) |
| D14 | **Three titles, no paging.** The list turn speaks the three newest unheard entries of the cursor's edition and opens one three-candidate window; "more" would need a second window, which `continued-conversation` forbids. | mazda 2026-09-12 (issue 03) |
| D15 | **Topic search spans the whole feed, in the cursor's edition.** Resolver `?limit=` (1..2000); the orchestrator asks `limit=2000&edition_of=<cursor>`; without a cursor the whole feed. | mazda 2026-09-12 (issue 03) |
| D6 | **Silence refuses, "no" plays the latest anyway.** The user asked for the programme; a spoken "no" means "play it regardless". Silence/timeout plays nothing (matches search-improvements D2). | Consistency with the confirm-the-guess window |

## Open decisions

None — all settled (D5, D7–D13 on 2026-09-11; D14–D15 on 2026-09-12).

## Architecture-debt cross-check (2026-09-11)

Checked against `.scratch/architecture-debt-survey/`. One finding changes the
design; one spec issue should be settled first; the rest are shrink-on-touch
co-requisites.

### Changes the design: there is already a resume memory (debt 06)

`ServerState.last_bbc.position_s` (`server.rs:335-344`) is an in-memory,
non-persisted on-demand resume cursor, refreshed on every pause/duck
(`http/listening.rs:135`) and consumed by the `provider-named-resume` cold
path, which re-resolves by *title* and then seeks to it. D5 as first written
("the resolver owns the heard store") would create a **second** memory of
"where you were", keyed by pid instead of title, persisted instead of not,
on the other side of the HTTP boundary — exactly the co-varying
`current_provider`/`last_bbc`/`last_spotify`/`last_playback` cluster debt 06
wants folded into one `PlaybackMemory`.

**Prerequisite decision — TAKEN (D5): the resolver owns played/position memory.** Rationale: the resolver (it alone sees EOF and playback-time; the orchestrator only
hears about pauses), and on touch:
- `last_bbc.position_s` is **removed**; the provider-named-resume cold path
  reads the position from the resolver (listing/`state`) instead. That
  *shrinks* the god struct rather than adding to it.
- `last_bbc.station_or_title` for on-demand becomes the `episode_pid` so a
  cold "resume the BBC" replays the exact episode, not a title re-resolve
  that could land on a newer one.
- This needs a delta to `provider-named-resume` ("SHALL NOT be persisted",
  "position cursor" wording) in the same change. Not optional: the shipped
  spec pins the field this design deletes.

### Settle first: the `content-resolution-service` contradiction (debt 12)

01 adds an orchestrator-facing `GET /programmes/:pid/episodes` and extends
`/play/chosen`. The spec delta for that cannot be written honestly while
`:8`/`:143` still say `/resolve` is the *only* orchestrator entry point and
`:171` says the opposite. **Decided (D7): 12 lands first as its own spec-only change.** It is a
decision, not code, and it unblocks the search bug too.

### Co-requisites (shrink-on-touch, not blockers)

- **Debt 08 §4** — `/resolve/chosen` and `/play/chosen` are byte-identical
  35-line route bodies. Adding `episode_pid` to one means editing both or
  letting them diverge. Dedupe into one handler on touch.
- **Debt 07** — the heard store hooks `mpvEvents.ts`'s observers, which sit
  in the playback mutual-import knot. Rule for the new module: it takes the
  state as a *parameter* and never imports `playback.js`; `heard` /
  `resume_from_s` derivation is a pure function over `{last, max,
  duration}` + thresholds. Don't add a fifth `*Internal` setter.
- **Debt 05** — the unheard / part-heard / heard → play / resume / ask
  branch is a decision table. Write it as a pure `fn` in the bbc skill
  (facts in → `Play{from}` | `Ask{candidate}` out), driver around it. Small
  local instance of the 05 pattern, not a dependency on 05.
- **Debt 03 / 04** — 02's `episode` field on `play_audio` touches the
  parallel enums, `tool_call_to_command`, the tool schema and bbc.rs's copy
  of the scoped-call block. Expected tax (~8 edits); shed bbc.rs's copy of
  the block while there per the standing rule.

**Net:** 01 is promotable now — the debt-12 spec-only change `fix-content-resolution-service-spec-contradiction` was archived 2026-09-11 (both specs now name `/resolve/candidates` + `/resolve/chosen` + `/play` + `/play/chosen` as the surface the new listing endpoint extends). Residual carried into 01: the playback-API requirement's stale `kind` enum (`live_radio|podcast|on_demand` vs the resolver's `live_radio|audio`) — fix it in 01's `content-resolution-service` delta since 01 touches `/play/chosen` anyway.

## 01 landed — what 02/03 inherit (2026-09-12)

- Resolver: `GET /programmes/:programme_id/episodes[?edition_of=<pid>]` (newest-first, cap 50, `heard` / `resume_from_s` joined from the persisted episode memory; 60 s feed cache shared with Tier 1 resolve); `POST /play/chosen` + `POST /resolve/chosen` accept `episode_pid`; `/state` carries `programme_id` / `episode_pid`.
- Orchestrator: `resolve::programme_episodes`, `resolve::play_chosen(.., Some(pid))`, pure `skills::episode_play::decide_episode_play`, the yes/no offer window (`PickFrom` + `on_dismiss`), deterministic "yes"/"no" pre-checks, `OrchestratorContext.follow_up_candidate_id` for re-entry by pid.
- Findings on the way: single-file bind mounts need in-place writes (temp+rename detaches the mount); Fastify strips unknown body fields rather than rejecting them (the "400 on mixed deploy" comment was wrong); the live decider classes "go on then" as unrelated (now handled before the decider) and a real command like "what's the weather" inside the window as unrelated (still open, pinned in an ignored live test).

## 02 landed — what 03 inherits (2026-09-12)

- Orchestrator: `crates/radiobox-orchestrator/src/episode_selector/` (lifted from `spotify/`; `classify_episode_selector(token, Numerals)`, `select_episode` generic over `SelectableEpisode`), pure `skills::episode_step::{cursor_for, select_for}`, `on_demand_plan::plan_selected_episode`, `skills::bbc_step` (bare-phrase `STEP_PATTERNS` claim + `play_known_episode`, shared with the answer turn), `skills::scoped_extract` (bbc.rs's copy of the scoped-LLM-call block is gone — **debt 03: seven scoped skills still carry their own copy**), `LastBbc.programme_title`.
- Resolver: listing entries carry `last_played_at`; `POST /play` and `POST /play/chosen` responses now carry `programme_id` / `episode_pid` (the shipped 01 spec required it but only `/state` did — so 01's cold resume-by-pid had never fired in production; found by the stepping e2e).
- Voice: `Command::PlayAudio { episode }` / `ResolvedPlayable::Audio { name, episode }`; `play_audio` schema + `BBC_EPISODE_RULE` in `radiobox-common`; corpus rows for the four named phrasings (the bare form is expected as `playback_control/previous` because production never shows it to the model).
- Findings on the way: the follow-up pre-check now accepts a bare "yes" deterministically on ANY one-candidate window (it used to require a dismissal fallback); the live model classifies "play the one before" as a playback verb, which is why the bare phrase must be a regex claim; the `make test-local` deploy-lib WhatsApp tests time out under CPU load from a concurrent `deploy-vm` (they pass alone).

## 03 landed — the programme is complete (2026-09-13)

- Orchestrator: `EpisodeSelector::Topic(String)` (any leftover token on the BBC path — a mis-extracted phrase is now a spoken miss, not a silent newest-episode play), pure `skills::episode_topic::{strip_filler, searchable_topic, score, decide}` — **not** the resolver's symmetric scorer: driven over the real feed it topped out at 0.20 for "card shuffles", so the topic path uses asymmetric query coverage (design.md amended on the record); `on_demand_plan::plan_topic` / `plan_episode_list`, `EpisodeAskKind::{Choose, ListOffer}`, `follow_up::PreCheck::Ordinal`, MCP `AmbiguousTopic` 404 naming the titles, `POST /mcp/tools/list_episodes`.
- Resolver: listing entries carry `description` (markup stripped; `<description>` wins over `<itunes:summary>` — the live feed carries both on 1,140/1,141 items); `?limit=` up to 2000 (900 KB, 1.05 s cold / 4 ms warm on the VM).
- Test seam: `contracts/resolver/<route>/<case>.json` generated by `resolver/tests/contract/` and consumed by `resolve::contracts::contract(...)`; `with_field` is override-only so a stub cannot put back a field the resolver stopped emitting; `make test-contracts` in the local gate; guard hook denies hand-edits. It caught two divergences on day one (`ResolveResponse.episode_pid`, `CandidatesResponse.query`).
- Findings on the way: the programme's own name echoed into `episode` ("more or less") scored against every branded entry and would have asked a spurious three-way question — `searchable_topic` strips name tokens and "episode(s)" (critic); the feed served to a non-UK laptop has 463 items vs 1,140 via the VM's UK exit, so capture fixtures from the VM; `GET /mcp/tools` advertises 21 tools but only the BBC/playback/shopping/spotify ones have POST handlers (`.scratch/mcp-tool-handler-parity/`); the dev VM's `/tmp` mode resets to 0755 at runtime, not only at boot (`.scratch/dev-vm-tmp-perms-regress-on-boot/`).

## Comments

**2026-09-13 (Claude, triage sweep):** Programme complete (01/02/03 all archived under `openspec/changes/archive/`,
last on 2026-09-13); directory archived. One residual hoisted so it is not buried:
"a real command spoken inside a yes/no offer window is classed `unrelated` by
the live decider and discarded" — now
`.scratch/follow-up-window-real-command-discarded/`.
