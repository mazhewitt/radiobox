import type { Page } from 'playwright'

export type PlaybackStateValue =
  | 'playing'
  | 'paused'
  | 'stopped'
  | 'loading'
  | 'error'
  | 'idle'

export interface PlaybackState {
  state: PlaybackStateValue
  mediaTime?: number
  duration?: number | null
  source?: string
  error?: { code: number; message: string }
}

export interface MediaFields {
  readyState: number
  paused: boolean
  currentTime: number
  duration: number
  error: { code: number; message: string } | null
  currentSrc: string
}

// Accessible-name matching is locale-sensitive and BBC can rename controls.
// Keeping both lists here is the single source of truth so drift lands in one file.
const ACCEPTED_PLAY_NAMES: ReadonlyArray<string | RegExp> = [
  'Play',
  'Resume',
  /^Play\b/i,
  /^Resume\b/i,
]

const ACCEPTED_PAUSE_NAMES: ReadonlyArray<string | RegExp> = [
  'Pause',
  /^Pause\b/i,
]

export class PlaybackControlNotFoundError extends Error {
  constructor(verb: 'play' | 'pause' | 'stop') {
    super(`playback control not found for verb: ${verb}`)
    this.name = 'PlaybackControlNotFoundError'
  }
}

export class NoMediaOnPageError extends Error {
  constructor() {
    super('no media element present on the current page')
    this.name = 'NoMediaOnPageError'
  }
}

// HTMLMediaElement.readyState: HAVE_CURRENT_DATA = 2
const HAVE_CURRENT_DATA = 2

export function mapMediaFieldsToState(fields: MediaFields | null): PlaybackState {
  if (!fields) return { state: 'idle' }

  const { readyState, paused, currentTime, duration, error, currentSrc } = fields
  const base = {
    mediaTime: currentTime,
    duration: Number.isFinite(duration) ? duration : null,
    source: currentSrc || undefined,
  }

  if (error) {
    return { ...base, state: 'error', error: { code: error.code, message: error.message } }
  }
  // readyState < HAVE_CURRENT_DATA means the media element hasn't buffered playable
  // data yet. That's "loading" regardless of the paused flag — the post-click
  // transient is paused=true + readyState=0 while BBC's player JS wires up the
  // stream, and we must not misread that as "stopped". A user-paused element
  // retains readyState=4 because data is still buffered, so this check only
  // catches the startup path.
  if (readyState < HAVE_CURRENT_DATA) {
    return { ...base, state: 'loading' }
  }
  // Live streams have no meaningful currentTime=0 — pausing live is functionally
  // equivalent to stopping, because resuming re-snaps to the live edge. Fold that
  // into the "stopped" terminal state so callers don't have to special-case live.
  const isLive = !Number.isFinite(duration)
  if (paused && (currentTime === 0 || isLive)) {
    return { ...base, state: 'stopped' }
  }
  if (paused) {
    return { ...base, state: 'paused' }
  }
  return { ...base, state: 'playing' }
}

// One page evaluation that walks shadow roots to find the first media element.
// Returns null if no <audio>/<video> is present anywhere (including shadow DOM).
// String-form evaluate keeps DOM types out of the Node tsconfig.
const PROBE_MEDIA_SCRIPT = `(() => {
  function findMedia(root) {
    const direct = root.querySelector('audio, video');
    if (direct) return direct;
    const all = root.querySelectorAll('*');
    for (const el of Array.from(all)) {
      if (el.shadowRoot) {
        const found = findMedia(el.shadowRoot);
        if (found) return found;
      }
    }
    return null;
  }
  const media = findMedia(document);
  if (!media) return null;
  const err = media.error
    ? { code: media.error.code, message: media.error.message || ('MediaError code ' + media.error.code) }
    : null;
  return {
    readyState: media.readyState,
    paused: media.paused,
    currentTime: media.currentTime,
    duration: media.duration,
    error: err,
    currentSrc: media.currentSrc,
  };
})()`

export async function probeMediaElement(page: Page): Promise<MediaFields | null> {
  return page.evaluate<MediaFields | null>(PROBE_MEDIA_SCRIPT)
}

export async function getPlaybackState(page: Page): Promise<PlaybackState> {
  const fields = await probeMediaElement(page)
  return mapMediaFieldsToState(fields)
}

async function findControl(
  page: Page,
  names: ReadonlyArray<string | RegExp>,
): Promise<ReturnType<Page['getByRole']> | null> {
  for (const name of names) {
    const locator = page.getByRole('button', { name })
    if ((await locator.count()) > 0) return locator.first() as any
  }
  return null
}

async function waitForState(
  page: Page,
  matches: (s: PlaybackState) => boolean,
  timeoutMs: number,
): Promise<PlaybackState> {
  const start = Date.now()
  let last = await getPlaybackState(page)
  while (!matches(last) && Date.now() - start < timeoutMs) {
    await new Promise((r) => setTimeout(r, 100))
    last = await getPlaybackState(page)
  }
  return last
}

// Post-click confirmation timeouts. Play is the slow verb — BBC instantiates the
// media element and buffers the HLS stream only after the click, which can take
// 2-4s over the VPN before state leaves "stopped/idle". Pause is synchronous.
const PLAY_CONFIRM_MS = 5000
const PAUSE_CONFIRM_MS = 2000

export async function playbackPlay(page: Page): Promise<PlaybackState> {
  // No media-present precondition: BBC Sounds instantiates the media element
  // when Play is clicked, so requiring one beforehand is wrong. The play
  // control itself is the correctness gate — absence of a matching control
  // means this page has no playback surface.
  const control = await findControl(page, ACCEPTED_PLAY_NAMES)
  if (!control) throw new PlaybackControlNotFoundError('play')
  await control.click()
  return waitForState(page, (s) => s.state === 'playing' || s.state === 'loading', PLAY_CONFIRM_MS)
}

export async function playbackPause(page: Page): Promise<PlaybackState> {
  const pre = await probeMediaElement(page)
  if (!pre) throw new NoMediaOnPageError()
  const control = await findControl(page, ACCEPTED_PAUSE_NAMES)
  if (!control) throw new PlaybackControlNotFoundError('pause')
  await control.click()
  return waitForState(page, (s) => s.state === 'paused' || s.state === 'stopped', PAUSE_CONFIRM_MS)
}

export async function playbackStop(page: Page): Promise<PlaybackState> {
  const pre = await probeMediaElement(page)
  if (!pre) throw new NoMediaOnPageError()

  // Only click pause if we're currently playing. If already paused, BBC swaps
  // the button label to "Play", so looking for a pause control would 404.
  if (!pre.paused) {
    const control = await findControl(page, ACCEPTED_PAUSE_NAMES)
    if (!control) throw new PlaybackControlNotFoundError('stop')
    await control.click()
    await waitForState(page, (s) => s.state === 'paused' || s.state === 'stopped', PAUSE_CONFIRM_MS)
  }

  // On-demand: seek to 0 so currentTime reflects "stopped at beginning".
  // Live: skipping the seek is fine — isLive in state-mapping folds paused→stopped.
  const mid = await probeMediaElement(page)
  if (mid && Number.isFinite(mid.duration)) {
    await page.evaluate(SEEK_ZERO_SCRIPT)
  }

  return getPlaybackState(page)
}

const SEEK_ZERO_SCRIPT = `(() => {
  function findMedia(root) {
    const direct = root.querySelector('audio, video');
    if (direct) return direct;
    const all = root.querySelectorAll('*');
    for (const el of Array.from(all)) {
      if (el.shadowRoot) {
        const found = findMedia(el.shadowRoot);
        if (found) return found;
      }
    }
    return null;
  }
  const media = findMedia(document);
  if (media) media.currentTime = 0;
})()`
