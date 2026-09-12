## Why

"Play More or Less" replays the episode you just finished, and there is no way
to ask for a different one: BBC on-demand always plays the newest RSS item,
nothing records which episode was served, and next/previous on the BBC provider
is a deliberate refusal. The fix mazda asked for (2026-09-11) is one spoken
turn: *"You've already listened to the latest episode. Would you like me to
find one you haven't listened to?"* → *"Yes"* → the newest unheard episode
plays and is named. Recording position costs almost nothing extra on top of
recording "heard", so a part-heard episode silently resumes and says so —
**without ever asking "continue where you left off?"**, the BBC Sounds
behaviour we are explicitly avoiding. Promoted from
`.scratch/bbc-episode-navigation/01-heard-aware-play.md` (all thirteen design
decisions taken; prerequisite spec change
`fix-content-resolution-service-spec-contradiction` archived 2026-09-11).

## What Changes

- **Resolver remembers episodes.** A persisted per-episode memory (keyed by
  BBC episode pid) records last position, furthest position, duration and
  last-played time, written from the mpv observers the resolver already has.
  Two derived facts come out of it: `heard` (EOF, or furthest position ≥ 90 %
  of duration) and `resume_from_s` (last position, only if ≥ 120 s).
- **Resolver lists a programme's episodes** — new `GET
  /programmes/:programme_id/episodes`, newest-first, capped at 50, each item
  carrying `episode_pid`, `title`, `subtitle`, `published_at`, `duration_s`,
  `heard`, `resume_from_s`; optional `edition_of=<episode_pid>` keeps the list
  to the same edition as an anchor (pid prefix + duration band), because the
  More or Less feed interleaves Radio 4, World Service and bonus cuts.
- **Play a specific episode** — `POST /play/chosen` gains optional
  `episode_pid`; Tier 1 plays that item instead of the newest. `GET /state`
  and the play responses carry `programme_id` and `episode_pid` for on-demand.
  Mixed deploys are safe: the resolver's validator strips unknown body
  fields, so an older resolver ignores `episode_pid` and plays the newest
  episode. The resolver still ships first so the feature takes effect.
- **Heard-aware play turn** in the orchestrator's BBC skill for Tier 1 picks:
  newest unheard → play from the start (unchanged); newest part-heard → play,
  seek to `resume_from_s`, confirmation gains "from N minutes in"; newest
  heard → ask, with the newest unheard same-edition episode as the single
  candidate of a follow-up window. "Yes" plays and names it (resuming if it,
  too, is part-heard); "no" plays the latest anyway; silence plays nothing.
  Nothing unheard within the cap → "You've heard everything recent, playing the
  latest." and play it.
- **One owner for "where was I".** The orchestrator's in-memory
  `last_bbc.position_s` cursor is deleted; `last_bbc` stores the episode pid
  for on-demand, and the cold "resume the BBC" path replays that exact episode
  and lets the resolver's `resume_from_s` supply the seek.
- **Follow-up windows can declare what "no" means.** A clarification MAY carry
  a fallback action run on dismissal (this question's is "play the latest");
  windows without one keep today's close-and-run-nothing behaviour.
- Riding along on touched surfaces: the stale `kind` enum in the playback-API
  requirement (`podcast|on_demand` → `audio`), and the duplicated
  `/resolve/chosen` / `/play/chosen` route bodies collapse into one handler
  (architecture-debt 08 §4).
- **Not in this change:** explicit stepping ("the one before", "last
  Saturday's") and topic picks — programme issues 02/03; Tier 3 brands (their
  episode listing is page-1-alphabetical, unreliable) play as today with no
  question; Spotify shows.

## Capabilities

### New Capabilities

- `episode-navigation`: heard-aware play of on-demand programmes — the
  resolver's per-episode memory (heard / resume position), the programme
  episode listing with edition filtering, the play / resume-and-tell / ask
  decision on "play X", and the unheard-episode follow-up question.

### Modified Capabilities

- `content-resolution-service`: `/play/chosen` accepts `episode_pid`; new
  `GET /programmes/:programme_id/episodes` on the canonical surface; `GET
  /state` and play responses expose `programme_id` / `episode_pid` for
  on-demand; playback-API `kind` enum corrected to what the resolver accepts.
- `provider-named-resume`: per-provider memory no longer holds a BBC position
  cursor; the cold on-demand path replays by episode pid and seeks to the
  resolver's `resume_from_s`.
- `continued-conversation`: a clarification MAY declare a dismissal fallback
  action; dismissal of such a window runs it instead of nothing.
- `podcasts`: "play the latest episode" scenario notes the heard-aware branch
  that now sits between resolution and playback.

## Impact

- **Tiers / VPN:** Tier 1 (RSS) only — the listing is a feed fetch, no VPN, no
  browser. Tier 3 untouched.
- **Deployment targets:** `vm` and prod resolver container (new host-mounted
  state file `/var/lib/radiobox/episode-memory.json` via the existing
  `Volume=` + Ansible `file` pattern used for `catalog-snapshot.json` — an
  existing-unit tweak, no `test-from-scratch-deployment`); `mac-studio`
  orchestrator. Resolver deploys first.
- **Code:** `resolver/src/{playRoute,playback,mpvEvents,types}.ts`,
  `resolver/src/tiers/tier1Rss.ts`, new `resolver/src/episodeMemory.ts` +
  `programmesRoute.ts`; `crates/radiobox-orchestrator/src/{skills/bbc.rs,
  on_demand.rs, follow_up.rs, server.rs, playback_ops/resume.rs,
  http/listening.rs, resolve/candidates.rs}`, `crates/radiobox-voice/src/skill.rs`;
  routing corpus rows for the new window; `deploy/ansible/roles/quadlet_install`.
- **Phase:** Phase 2+ on-demand UX; unblocks programme issues 02 and 03.
