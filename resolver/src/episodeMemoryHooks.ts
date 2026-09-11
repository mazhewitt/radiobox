/**
 * The seam between mpv's playback observers and the episode memory store
 * (bbc-episode-navigation, design Decisions 2 and 3).
 *
 * `episodeMemory.ts` is a leaf and must not import `playback.js`
 * (architecture-debt 07); the playback modules must not grow another
 * `*Internal` setter. So this module owns the single attached store and
 * exposes five call-site hooks that take the observed `PlaybackState` **as a
 * parameter**. Playback calls them; nothing here calls back into playback,
 * and the state shape is declared structurally so there is no import edge in
 * either direction.
 *
 * Write policy (design.md Risks): `playback-time` fires ~1/s and only touches
 * RAM; the file is written on end-of-file, pause, stop and the next play.
 * `save()` is synchronous and warn-never-throw, so callers fire it and forget.
 *
 * Only on-demand items are recorded: live radio has a `stationId` and no
 * episode pid, and there is nothing to resume.
 */

/** The slice of `PlaybackState` the memory needs. Declared here, not imported. */
export interface ObservedPlayback {
  stationId?: string
  programmeId?: string
  episodePid?: string
  mediaTime?: number
  duration?: number | null
}

/** The slice of `EpisodeMemory` the hooks use — keeps test fakes honest. */
export interface EpisodeMemorySink {
  observe(episodePid: string, programmeId: string, positionS: number, durationS: number | null): void
  markEof(episodePid: string): void
  save(): void
}

let sink: EpisodeMemorySink | null = null

/** Wire the store at startup (index.ts). Unattached = every hook is a no-op. */
export function attachEpisodeMemory(memory: EpisodeMemorySink): void {
  sink = memory
}

export function detachEpisodeMemory(): void {
  sink = null
}

/** The identity to record, or null when this is not a recordable on-demand item. */
function recordable(state: ObservedPlayback | null | undefined):
  { episodePid: string; programmeId: string } | null {
  if (!sink || !state) return null
  if (state.stationId) return null
  if (!state.episodePid || !state.programmeId) return null
  return { episodePid: state.episodePid, programmeId: state.programmeId }
}

/** Fold the latest observed position into RAM. No-op without a position yet. */
function observe(state: ObservedPlayback): void {
  const id = recordable(state)
  if (!id) return
  if (typeof state.mediaTime !== 'number' || !isFinite(state.mediaTime)) return
  sink!.observe(id.episodePid, id.programmeId, state.mediaTime, state.duration ?? null)
}

/** mpv `playback-time` tick: RAM only. */
export function onPlaybackTime(state: ObservedPlayback): void {
  observe(state)
}

/** mpv `eof-reached`: heard, position pinned to the duration, then written. */
export function onEof(state: ObservedPlayback): void {
  const id = recordable(state)
  if (!id) return
  observe(state)
  sink!.markEof(id.episodePid)
  sink!.save()
}

export function onPause(state: ObservedPlayback): void {
  if (!recordable(state)) return
  observe(state)
  sink!.save()
}

export function onStop(state: ObservedPlayback): void {
  if (!recordable(state)) return
  observe(state)
  sink!.save()
}

/** Called with the *outgoing* state, before the next item replaces it. */
export function onPlayStart(prevState: ObservedPlayback): void {
  if (!recordable(prevState)) return
  observe(prevState)
  sink!.save()
}
