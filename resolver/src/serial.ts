/**
 * Shared playback serialization queue.
 *
 * Every public mutating playback operation (start, stop, pause, unpause,
 * duck, restore, seek) — and, with `pipewire-airplay-zones`, the zone switch —
 * runs through this single queue so the kill-then-spawn critical section is
 * atomic and IPC commands cannot race a respawn or a zone retarget.
 *
 * Extracted from playback.ts so the zone module can serialize zone switches
 * against duck/volume on the same mutex (see design Decision 5) without a
 * circular import.
 *
 * No-reentrancy rule: code already running inside a serialized body MUST invoke
 * another op's `*Body` function directly, never the public wrapper — re-entering
 * the queue from within the queue deadlocks.
 */
export const playbackSerial: <T>(fn: () => Promise<T>) => Promise<T> = (() => {
  let tail: Promise<unknown> = Promise.resolve()
  return <T>(fn: () => Promise<T>): Promise<T> => {
    const result = tail.then(() => fn())
    tail = result.catch(() => undefined)
    return result
  }
})()
