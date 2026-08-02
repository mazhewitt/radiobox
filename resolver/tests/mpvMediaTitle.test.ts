import { describe, it, expect, beforeEach } from 'vitest'
import { parseMpvMessages } from '../src/mpvEvents.js'
import { currentState, __setContentRefForTests } from '../src/playback.js'

/**
 * mpv's `media-title` is metadata when the container carries any, and the
 * URL's own basename when it does not. HLS master playlists carry none, so
 * mpv reports the filename — and letting that overwrite the title the
 * resolver already worked out means "what's playing" answers with a URL.
 *
 * Found on the box 2026-08-02 after "the news" was retargeted at the BBC News
 * brand (a tier3 HLS path): the spoken answer was
 * `pc_hd_abr_v2_uk_hls_master.m3u8?__gda__=…`, long enough that TTS timed out
 * at 10 s and the turn produced silence.
 */

const HLS_URL =
  'https://as-hls-uk-live.akamaized.net/pool_904/live/uk/bbc_news/pc_hd_abr_v2_uk_hls_master.m3u8?__gda__=1785698703_5d4555b60a5a24563b0859f67c583226'
const HLS_BASENAME =
  'pc_hd_abr_v2_uk_hls_master.m3u8?__gda__=1785698703_5d4555b60a5a24563b0859f67c583226'

function emitMediaTitle(value: string): void {
  parseMpvMessages(
    JSON.stringify({ event: 'property-change', name: 'media-title', data: value }) + '\n',
  )
}

describe('mpv media-title', () => {
  beforeEach(() => {
    __setContentRefForTests({
      url: HLS_URL,
      title: 'BBC News — 02/08/2026 12:01 GMT',
      source: 'tier3',
      tier: 'tier3',
      cookieRequired: false,
    })
    currentState.title = 'BBC News — 02/08/2026 12:01 GMT'
  })

  it('ignores a media-title that is just the stream URL basename', () => {
    emitMediaTitle(HLS_BASENAME)

    expect(currentState.title).toBe('BBC News — 02/08/2026 12:01 GMT')
    expect(currentState.title).not.toContain('.m3u8')
  })

  it('still accepts real stream metadata, which live radio depends on', () => {
    // Live radio streams carry genuine now-playing metadata, and updating the
    // title from it is the whole point of observing this property. Only the
    // URL-derived fallback is rejected.
    emitMediaTitle('Kate Bush - Running Up That Hill')

    expect(currentState.title).toBe('Kate Bush - Running Up That Hill')
  })

  it('ignores an empty media-title rather than blanking a good one', () => {
    emitMediaTitle('')

    expect(currentState.title).toBe('BBC News — 02/08/2026 12:01 GMT')
  })
})
