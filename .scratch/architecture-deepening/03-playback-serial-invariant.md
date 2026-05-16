# Deepen: playback serial invariant should live at the seam

Status: resolved (2026-05-16)
Resolved by: OpenSpec change `fold-playback-serial-into-seam` (deployed to UTM 2026-05-16)
Follow-up: `.scratch/playback-watchdog-respawn-outside-queue/` covers the watchdog respawn path that was explicitly scoped out of the parent change


Reported: 2026-05-11
Reporter: mazda
Source: /improve-codebase-architecture review

## Files

- [resolver/src/serialize.ts](../../resolver/src/serialize.ts) (24)
- [resolver/src/playback.ts](../../resolver/src/playback.ts) (1289)
- [resolver/src/playRoute.ts](../../resolver/src/playRoute.ts) (459)

## Problem

Commit 99e7888 fixed an mpv-orphan race by wrapping `startPlayback`/`stopPlayback` in a serial runner. `serialize.ts` exports a generic primitive that callers in `playRoute.ts` must remember to use. The invariant "only one playback mutation at a time" lives in caller discipline, not at the seam — the conditions under which the next race will appear.

## Deletion test

Removing serialize.ts surfaces the race instantly — it earns its keep. But the seam is wrong: a primitive callers must thread through is shallower than an interface that enforces the invariant.

## Deepening sketch

Fold serial enforcement into `playback.ts`'s public functions so the invariant can't be forgotten. `createSerial` becomes an internal implementation detail, not a module the caller threads through.

## Notes

- Lowest-risk of the five; mostly a move-and-rewire.
- Good candidate to do first as a warm-up for the larger refactors.
