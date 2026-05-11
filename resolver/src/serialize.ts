/**
 * Serial-queue helper.
 *
 * `createSerial()` returns a `run(fn)` function that guarantees its callbacks
 * execute one at a time, in submission order, even when called from
 * concurrent async tasks. Used by the playback module to prevent two
 * `startPlayback` (or `stopPlayback`) calls from racing the `mpvProcess`
 * reference and orphaning a mpv child — see the 2026-05-11 UTM incident
 * where overlapping `/listen` calls left a streaming mpv that `stop`
 * couldn't kill.
 *
 * Rejection releases the lock so the next caller proceeds; the rejection
 * is propagated to the original caller untouched.
 */
export type SerialRunner = <T>(fn: () => Promise<T>) => Promise<T>

export function createSerial(): SerialRunner {
  let tail: Promise<unknown> = Promise.resolve()
  return <T>(fn: () => Promise<T>): Promise<T> => {
    const result = tail.then(() => fn())
    tail = result.catch(() => undefined)
    return result
  }
}
