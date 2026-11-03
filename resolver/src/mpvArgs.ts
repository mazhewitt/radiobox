// mpv invocation surface: the command-line argument builder (including the
// live-radio ffmpeg reconnect flag set and the cookie-attach predicate) and
// the pause/unpause IPC command builders. Extracted verbatim from playback.ts
// (decompose-oversized-source-files).

import { isBbcRelatedUrl } from './cookieJar.js'
import { getMpvIpcSocketPath } from './mpvIpc.js'
import type { ContentRef } from './playback.js'

export function buildPauseIpcCommands(audioOut: string): Array<Array<string | boolean>> {
  const commands: Array<Array<string | boolean>> = [['set_property', 'pause', true]]
  // Release the output device on pause for any real sink (alsa, pipewire) so a
  // live HLS stream stops holding it; `null` has nothing to release.
  if (audioOut !== 'null') {
    commands.push(['set_property', 'ao', 'null'])
  }
  return commands
}

export function buildUnpauseIpcCommands(audioOut: string): Array<Array<string | boolean>> {
  const commands: Array<Array<string | boolean>> = []
  // Restore the real output (alsa or pipewire) before unpausing.
  if (audioOut !== 'null') {
    commands.push(['set_property', 'ao', audioOut])
  }
  commands.push(['set_property', 'pause', false])
  return commands
}

export function shouldAttachCookieHeader(contentRef: ContentRef): boolean {
  // Explicit opt-out wins. Some BBC streams (e.g. the unauthenticated
  // nonuk live-radio Cloudfront manifest) don't need cookies and the full
  // BBC cookie jar is large enough to trip ffmpeg's "overlong headers"
  // guard — so the resolver path that picks those URLs sets
  // cookieRequired:false to suppress the default BBC-host attach.
  if (contentRef.cookieRequired === false) return false
  return Boolean(contentRef.cookieRequired) || isBbcRelatedUrl(contentRef.url)
}

/**
 * Identify resolved live-radio HLS targets so we can opt them into
 * mpv's ffmpeg-demuxer reconnect flag set. Live-radio Tier 2 streams
 * are long-lived Akamai HLS manifests where the watchdog stall
 * threshold is the only safety net; transparent ffmpeg reconnects
 * cover the common keep-alive-closure case before the watchdog fires.
 */
export function isLiveRadioHls(contentRef: ContentRef): boolean {
  if (contentRef.tier !== 'tier2') return false
  let pathname: string
  try {
    pathname = new URL(contentRef.url).pathname
  } catch {
    pathname = contentRef.url
  }
  return pathname.toLowerCase().endsWith('.m3u8')
}

// mpv parses --demuxer-lavf-o as a comma-separated key=value list; values that
// themselves contain commas (e.g. reconnect_on_http_error=4xx,5xx) trip the
// parser. --demuxer-lavf-o-append takes a single key=value per occurrence and
// lets the value carry commas, so we use one flag per AVOption.
//
// multiple_requests=0 is the load-bearing option for Akamai's keep-alive
// timeout: it disables HTTP/1.1 persistent connection reuse, so each HLS
// segment fetch opens a fresh TCP+TLS connection. The CDN's idle-FIN can no
// longer leave mpv with a half-closed socket to reuse on the next segment
// (the failure mode that drove the watchdog to fire every ~2-4 min on the
// pre-fix soak). Cost is one TCP+TLS handshake per 6s segment (~200-500ms),
// which is amortised across the segment duration.
//
// rw_timeout=4000000 (4s) stays as a backstop in case a fresh connection
// itself stalls (e.g., gluetun reconnect, CDN edge issue): a 4-second read
// timeout (under the 6s watchdog threshold) lets ffmpeg's
// reconnect_on_network_error path fire in-process before the watchdog has
// to kill mpv.
//
// reconnect_at_eof=1 is INTENTIONALLY OMITTED: every HLS segment ends in EOF
// by design, so enabling it makes ffmpeg endlessly re-fetch the same URL
// inside each segment (verified on UTM 2026-05-09: "Will reconnect at 236 in
// 0/1/3 seconds, error=End of file" → HLS demuxer collapses with
// `parse_playlist error Immediate exit requested`).
const LIVE_RADIO_RECONNECT_FLAGS = [
  '--demuxer-lavf-o-append=reconnect=1',
  '--demuxer-lavf-o-append=reconnect_streamed=1',
  '--demuxer-lavf-o-append=reconnect_delay_max=5',
  '--demuxer-lavf-o-append=reconnect_on_network_error=1',
  '--demuxer-lavf-o-append=reconnect_on_http_error=4xx,5xx',
  '--demuxer-lavf-o-append=rw_timeout=4000000',
  '--demuxer-lavf-o-append=multiple_requests=0',
] as const

export function buildMpvArgs(
  contentRef: ContentRef,
  audioOut: string,
  cookieHeader?: string,
  audioDevice?: string | null,
  opts?: { startAtPercent?: number; startAtSeconds?: number; startFromEndSeconds?: number; targetSink?: string; volumePercent?: number; paused?: boolean },
): string[] {
  const args = [
    '--no-video',
    '--idle=once',
    // --no-terminal suppresses mpv's TTY-style cache-status spam on stderr
    // (`A: 00:00:01 / 00:00:19 (10%) Cache: 17s/1MB`, ~12 lines/s × ~100 B).
    // Without it, the OS pipe buffer fills in ~50 s and mpv blocks on the
    // next write(2), freezing the demuxer thread — visually identical to a
    // network stall, and the actual root cause of the every-2-to-4-min
    // watchdog respawns observed on the 2026-05-09 Pi soak.
    '--no-terminal',
    `--input-ipc-server=${getMpvIpcSocketPath()}`,
    // A paused respawn (a zone reroute of a paused session) starts the way
    // /pause leaves mpv: output released (`ao=null`, see buildPauseIpcCommands),
    // and paused (below). /unpause restores `audioOut` before unpausing.
    `--ao=${opts?.paused ? 'null' : audioOut}`,
  ]

  if (audioOut === 'alsa' && audioDevice && audioDevice.length > 0) {
    args.push(`--audio-device=alsa/${audioDevice}`)
  }

  // pipewire-airplay-zones: pin mpv to the active zone's sink so content lands
  // there from the first sample. The pw-metadata retarget verb does not move a
  // running mpv on this WirePlumber stack, so the sink is chosen at launch (and
  // re-chosen on every respawn, including a zone switch). No targetSink ⇒ mpv
  // autoconnects to the default sink (kitchen) as before.
  if (audioOut === 'pipewire' && opts?.targetSink) {
    args.push(`--audio-device=pipewire/${opts.targetSink}`)
  }

  if (cookieHeader && shouldAttachCookieHeader(contentRef)) {
    args.push(`--http-header-fields=Cookie: ${cookieHeader}`)
  }

  if (isLiveRadioHls(contentRef)) {
    args.push(...LIVE_RADIO_RECONNECT_FLAGS)
  }

  // Start at the ducked level while a duck is in effect (see volume.ts
  // duckedVolumePercent); otherwise mpv's own default (100).
  if (opts?.volumePercent !== undefined) {
    args.push(`--volume=${opts.volumePercent}`)
  }

  // --start=N% positions mpv at N% of the content duration at open time.
  // Used by the live-shim reopen to land near the live edge of the new snapshot.
  if (opts?.startAtPercent !== undefined) {
    args.push(`--start=${opts.startAtPercent}%`)
  }

  // Absolute resume position (seconds) — used when a zone switch respawns
  // on-demand content so it resumes near where it was, not from the top.
  if (opts?.startAtSeconds !== undefined) {
    args.push(`--start=${opts.startAtSeconds}`)
  }

  // `--start=-N`: N seconds before the end of the content, applied by mpv when
  // the file opens (a target before its start lands on its oldest point). The
  // live-shim rewind spawns with it, so a slow manifest delays the start but
  // never moves it (live-rewind-lands-on-target; verified on mpv 0.40 against
  // the real shim: -300 → time-pos 21299.9 of 21600).
  // At least 1: mpv reads `--start=-0` as 0 from the START, the oldest point
  // (verified on mpv 0.40), so a zero placement would land ~6 h back.
  if (opts?.startFromEndSeconds !== undefined) {
    args.push(`--start=-${Math.max(1, opts.startFromEndSeconds)}`)
  }

  if (opts?.paused) {
    args.push('--pause')
  }

  args.push(contentRef.url)
  return args
}
