/**
 * Speaker-zone state for `pipewire-airplay-zones`.
 *
 * The resolver owns the active content zone (design Decision 5): it persists the
 * *preference*, discovers which sinks actually exist at startup, retargets live
 * content on a switch, and falls back to the kitchen when the living-room
 * receiver (Onkyo over AirPlay) is unreachable.
 *
 * PipeWire access is behind the {@link PipeWireController} interface so the zone
 * logic is unit-testable anywhere (mocked controller). The concrete adapter is
 * in {@link createPipeWireController}: sink presence and live content retarget
 * use `pw-dump`/`pw-metadata` against the shared socket (the exact retarget verb
 * is confirmed by feasibility gate 1.6 before it ships), but living-room
 * *reachability* is answered by the `pyatv` sidecar — the Onkyo is AirPlay-2
 * only, so the AirPlay session lives in the sidecar, not the PipeWire graph
 * (feasibility gate 2026-06-07, design Decision 5).
 */
import { readFileSync, writeFileSync, mkdirSync, existsSync } from 'node:fs'
import { dirname } from 'node:path'
import { playbackSerial } from './serial.js'
import { getAirplayStatus, setAirplaySession, type AirplaySessionAction } from './airplaySidecar.js'

/**
 * Drives the sidecar's AirPlay session lifecycle (power on/remember-input/switch
 * to AirPlay/stream on `start`; restore-input/power-off on `stop`). Injectable so
 * the zone logic stays unit-testable without a live sidecar.
 */
export type AirplaySessionFn = (action: AirplaySessionAction) => Promise<void>

/**
 * Routes the currently-playing content onto the active zone's sink. Implemented
 * by the playback layer as a kill+respawn of the player on the new sink — the
 * `pw-metadata target.object/target.node` retarget verb does NOT relocate a
 * running mpv on this WirePlumber 0.5.8 stack (verified live on UTM 2026-06-09:
 * neither id nor name, neither `target.object` nor `target.node`, nor a
 * default-sink flip moves it), so a short-gap respawn is the mechanism (design
 * task 1.7 fallback). The respawn reads the effective zone itself, so this takes
 * no argument and is a no-op when nothing is playing. Injected so the zone logic
 * stays unit-testable without a live player.
 */
export type RerouteContentFn = () => Promise<void>

/**
 * Whether content is currently up (playing or paused). A zone switch only
 * opens/closes the AirPlay session when this is true: an idle session streams
 * silence into the Onkyo, latches stale, and the forced re-attach at play time
 * trips the receiver's session lockout (~5 min of silence — observed live on
 * UTM 2026-06-11). With no content, the switch just persists the preference;
 * {@link prepareZoneForPlayback} opens the one real session at play time, with
 * audio right behind it.
 */
export type HasActiveContentFn = () => boolean

export type Zone = 'kitchen' | 'living_room'
export const ZONES: readonly Zone[] = ['kitchen', 'living_room']
export function isZone(v: unknown): v is Zone {
  return v === 'kitchen' || v === 'living_room'
}

/**
 * The slice of PipeWire the zone logic needs. Implemented for real by
 * {@link createPipeWireController}; mocked in tests.
 */
export interface PipeWireController {
  /** Zones whose sink is currently present in the PipeWire graph. */
  listAvailableZones(): Promise<Zone[]>
  /**
   * Whether a zone's sink can currently carry audio. For `kitchen` (a local
   * ALSA device) this is true whenever the sink is present; for `living_room`
   * it means the `pyatv` sidecar reports the Onkyo as reachable (mDNS-present
   * and an AirPlay session can be established).
   */
  isZoneReachable(zone: Zone): Promise<boolean>
  /**
   * Move pulse-client content streams (librespot) onto the zone's sink (task
   * 4.13). mpv is a native PipeWire client pinned at spawn and respawned on a
   * switch, but librespot must NOT be restarted (it would drop the Spotify
   * Connect session) and a running stream ignores `pw-metadata` retargets on
   * this WirePlumber stack — the pulse-native `pactl move-sink-input` is the
   * one verb that relocates it live (proven on the Pi 2026-06-11). Optional:
   * absent on mocks that don't care. Best-effort — a failed move never fails
   * the switch.
   */
  moveContentStreamsToZone?(zone: Zone): Promise<void>
}

export interface ZoneInfo {
  /** The zone content is effectively on this session, or null when no sink is live. */
  zone: Zone | null
  /** The persisted preference (what the user last chose / the default). */
  preference: Zone
  /** False when no sink is currently live (e.g. PipeWire unreachable). */
  active: boolean
}

export interface SetZoneResult {
  ok: boolean
  /** The effective zone after the call. */
  zone: Zone
  reason?: 'unreachable' | 'no_controller'
}

const DEFAULT_STATE_PATH = process.env.RADIOBOX_ZONE_STATE_PATH ?? '/data/zone-state/zone.json'

// ── Module state ─────────────────────────────────────────────────────────────

let controller: PipeWireController | null = null
let statePath = DEFAULT_STATE_PATH
let preference: Zone = 'kitchen'
let effective: Zone | null = 'kitchen'
// AirPlay session lifecycle driver — real sidecar client by default, overridden
// in tests. Reset alongside the rest of the module state.
let airplaySession: AirplaySessionFn = setAirplaySession
// Content rerouter — respawns the player on the active zone's sink (see
// RerouteContentFn). Defaults to a no-op so the zone module never hard-depends
// on playback (it would be a circular import); index.ts injects the real
// `reroutePlaybackBody`. Tests inject a recording spy.
let rerouteContent: RerouteContentFn = async () => {}
// Content-presence probe (see HasActiveContentFn). Defaults pessimistic so a
// missing injection can never open an idle session.
let hasActiveContent: HasActiveContentFn = () => false
// Boot grace for the living-room reachability probe (task 4.12): when the
// concrete controller THROWS (the sidecar itself isn't answering — down or
// still booting), the play path retries through this window before demoting
// content to the kitchen. An authoritative answer is never retried. Defaults
// cover the sidecar's HTTP-bind window after a deploy/restart (~10 s worst
// case); a genuinely dead sidecar costs each living_room-preference play that
// long before kitchen audio, which is acceptable for an abnormal state.
const DEFAULT_SIDECAR_GRACE = { attempts: 5, delayMs: 2000 }
let sidecarGrace = DEFAULT_SIDECAR_GRACE
// Whether Spotify content is up (librespot --onevent 'playing' seen, no
// paused/stopped since). Folded into every content-presence decision so the
// AirPlay session follows Spotify exactly as it follows mpv (task 4.13).
let spotifyActive = false
// Pause grace: a 'paused' event defers the living-room session teardown so a
// quick resume (track skip hiccups, user pauses for a moment) is seamless —
// an immediate teardown turned every pause into a ~30 s cold session rebuild
// on the Onkyo (observed live, 2026-06-11). The grace stays under the Onkyo's
// ~2.5 min NET-idle auto-standby so we always close the session cleanly
// before the receiver starts fighting us; a paused stream past the grace is
// the idle-silence session 4.11 eliminated, so it must not linger forever.
const DEFAULT_SPOTIFY_PAUSE_GRACE_MS = 90_000
let spotifyPauseGraceMs = DEFAULT_SPOTIFY_PAUSE_GRACE_MS
let spotifyPauseTimer: ReturnType<typeof setTimeout> | null = null

function clearSpotifyPauseTimer(): void {
  if (spotifyPauseTimer) {
    clearTimeout(spotifyPauseTimer)
    spotifyPauseTimer = null
  }
}

// ── Persistence ──────────────────────────────────────────────────────────────

function readPreference(path: string): Zone {
  try {
    const raw = JSON.parse(readFileSync(path, 'utf8')) as { zone?: unknown }
    if (isZone(raw.zone)) return raw.zone
  } catch {
    // Missing / unreadable / malformed → first-boot default.
  }
  return 'kitchen'
}

function writePreference(path: string, zone: Zone): void {
  const dir = dirname(path)
  if (!existsSync(dir)) mkdirSync(dir, { recursive: true })
  writeFileSync(path, JSON.stringify({ zone }), { mode: 0o644 })
}

// ── Startup discovery ────────────────────────────────────────────────────────

/**
 * Choose the effective zone for this session: prefer the persisted preference
 * when its sink is present *and* reachable; otherwise fall to any available,
 * reachable sink (kitchen first); null when nothing is usable.
 */
async function discoverEffective(pref: Zone): Promise<Zone | null> {
  // No controller ⇒ audio is not on PipeWire (e.g. RADIOBOX_AUDIO_OUT=alsa, or
  // a host demoted out of pipewire mode with a stale living_room preference).
  // Clamp to kitchen so volume/duck never take the wpctl/RAOP path with no graph.
  if (!controller) return 'kitchen'
  let available: Zone[]
  try {
    available = await controller.listAvailableZones()
  } catch {
    return null // PipeWire unreachable → no live sink
  }
  const usable = async (z: Zone): Promise<boolean> =>
    available.includes(z) && (await controller!.isZoneReachable(z).catch(() => false))

  if (await usable(pref)) return pref
  // Kitchen is the safe fallback; then any other available zone (deduped).
  for (const z of new Set<Zone>(['kitchen', ...available])) {
    if (await usable(z)) return z
  }
  return null
}

/**
 * Initialise zone state at resolver startup. Reads the persisted preference
 * (default `kitchen`), then reconciles it against the sinks actually present.
 */
export async function initZoneState(opts: {
  controller: PipeWireController | null
  statePath?: string
  airplaySession?: AirplaySessionFn
  rerouteContent?: RerouteContentFn
  hasActiveContent?: HasActiveContentFn
  sidecarGrace?: { attempts: number; delayMs: number }
  spotifyPauseGraceMs?: number
}): Promise<void> {
  controller = opts.controller
  statePath = opts.statePath ?? DEFAULT_STATE_PATH
  airplaySession = opts.airplaySession ?? setAirplaySession
  rerouteContent = opts.rerouteContent ?? (async () => {})
  hasActiveContent = opts.hasActiveContent ?? (() => false)
  sidecarGrace = opts.sidecarGrace ?? DEFAULT_SIDECAR_GRACE
  spotifyPauseGraceMs = opts.spotifyPauseGraceMs ?? DEFAULT_SPOTIFY_PAUSE_GRACE_MS
  preference = readPreference(statePath)
  effective = await discoverEffective(preference)
}

// ── Accessors ────────────────────────────────────────────────────────────────

export function getZonePreference(): Zone {
  return preference
}

/** The zone content is effectively on, or null when no sink is live. */
export function getEffectiveZone(): Zone | null {
  return effective
}

export function getZoneInfo(): ZoneInfo {
  return { zone: effective, preference, active: effective !== null }
}

/**
 * The PipeWire sink name the player should target for the active zone, or null
 * when audio is not on PipeWire (no controller — alsa/null output). The playback
 * layer reads this when spawning mpv (`--audio-device=pipewire/<sink>`) so
 * content lands on the active zone from the first sample instead of starting on
 * the default sink and being retargeted (which doesn't work on this WP stack).
 */
export function activePlaybackSink(): string | null {
  if (!controller) return null
  return SINK_NODE_NAMES[effective ?? preference]
}

// ── Mutation ─────────────────────────────────────────────────────────────────

/**
 * Switch the active content zone. Serialised on the playback mutex so it cannot
 * race a duck/restore/volume change (design Decision 5).
 *
 * - Switching to `living_room` first checks reachability; if the Onkyo can't be
 *   reached, content stays where it is, the preference is left unchanged, and
 *   the call reports failure so the voice skill can speak it.
 * - On success the content node(s) are retargeted (no player restart), the
 *   preference is persisted, and the effective zone is updated.
 */
export async function setZone(target: Zone): Promise<SetZoneResult> {
  return playbackSerial(() => setZoneBody(target))
}

async function setZoneBody(target: Zone): Promise<SetZoneResult> {
  if (!controller) {
    return { ok: false, zone: effective ?? preference, reason: 'no_controller' }
  }
  // The AirPlay session follows CONTENT, not the zone preference: with nothing
  // playing, a switch must not open a session — it would stream silence, latch
  // stale, and the forced re-attach at the next play trips the Onkyo's session
  // lockout (~5 min of silence, observed live on UTM 2026-06-11). The spoken
  // confirmation is honest without one: reachability is a control-plane check.
  const contentUp = hasActiveContent() || spotifyActive
  if (target === 'living_room') {
    const reachable = await controller.isZoneReachable('living_room').catch(() => false)
    if (!reachable) {
      // Leave content + preference on the current/kitchen zone; report failure.
      return { ok: false, zone: effective ?? 'kitchen', reason: 'unreachable' }
    }
    // With content up, start the AirPlay session BEFORE rerouting: the sidecar
    // powers on the Onkyo, remembers its input, switches to AirPlay and starts
    // reading the FIFO. Respawn content only once a reader is attached, so the
    // pipe-sink never writes into a FIFO nobody is draining. A start failure
    // aborts the switch. With nothing playing, prepareZoneForPlayback opens the
    // session at play time instead.
    if (contentUp) await airplaySession('start')
  }
  const leavingLivingRoom = effective === 'living_room' && target !== 'living_room'
  // Set the effective zone BEFORE rerouting so the respawn targets the new sink
  // (rerouteContent reads `effective` via activePlaybackSink).
  effective = target
  await rerouteContent()
  await moveContentStreams(target)
  if (leavingLivingRoom && contentUp) {
    // Content is off the living-room sink now; tear the session down (restore the
    // remembered input + power off). Best-effort — the switch already succeeded.
    // No content ⇒ no session was opened, so there is nothing to tear down.
    await airplaySession('stop').catch(() => {})
  }
  preference = target
  writePreference(statePath, target)
  return { ok: true, zone: target }
}

/**
 * Mid-stream fallback: invoked by the reachability monitor when the sidecar
 * reports the living-room AirPlay session has dropped. Retargets content back
 * to the kitchen and
 * updates the effective zone WITHOUT overwriting the persisted preference
 * (so the user returns to the living room once the receiver is back).
 */
export async function fallbackToKitchen(): Promise<void> {
  return playbackSerial(async () => {
    if (effective === 'kitchen' || !controller) return
    // Set effective first so the respawn lands on the kitchen sink.
    effective = 'kitchen'
    await rerouteContent()
    await moveContentStreams('kitchen')
    // We were on the living room (only other zone) — tear the AirPlay session
    // down so the Onkyo's input is restored and it powers off. Best-effort.
    await airplaySession('stop').catch(() => {})
    // preference intentionally left as-is.
  })
}

/**
 * Living-room reachability for the PLAY path. The concrete controller throws
 * when the sidecar itself isn't answering (down or still booting — task 4.12):
 * that's "unknown", not "Onkyo off", so retry through the boot grace window
 * before giving up. An authoritative answer (the sidecar replied) is returned
 * immediately, true or false. Exhausting the grace reports unreachable so the
 * play still lands somewhere audible.
 */
async function livingRoomReachableWithGrace(): Promise<boolean> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await controller!.isZoneReachable('living_room')
    } catch {
      if (attempt >= sidecarGrace.attempts) return false
      await new Promise<void>(resolve => setTimeout(resolve, sidecarGrace.delayMs))
    }
  }
}

/**
 * Prepare the active content zone for a freshly-starting play, BEFORE mpv is
 * spawned, bringing up the living-room AirPlay session when that's where content
 * belongs. This is the play path, NOT a user switch: it never changes the
 * persisted preference. The chosen sink is read back by the playback layer via
 * {@link activePlaybackSink} so mpv launches directly on it.
 *
 * Four jobs the bare `setZone`-on-switch model missed (found on UTM 2026-06-09/10):
 *  1. On a living_room-only host (UTM has no XVF kitchen sink) content defaults
 *     to the living_room pipe-sink, but nothing ever started the AirPlay session
 *     — so mpv wrote into a FIFO no one was draining and the Onkyo stayed off
 *     (silent). A plain `/play` must start the session when content lands on the
 *     living room. Running this BEFORE the spawn means the FIFO reader is already
 *     attached when mpv's first sample arrives.
 *  2. The effective zone is discovered once at startup, where it can race the
 *     sidecar's boot and latch `null`. Re-discovering here heals that without a
 *     restart.
 *  3. A living_room PREFERENCE is re-probed even when a boot race or an earlier
 *     fallback demoted `effective` to the kitchen (task 4.12): the preference is
 *     the user's truth, and fallbackToKitchen's contract is that they return to
 *     the living room once the receiver is back. The probe rides the boot grace
 *     (see {@link livingRoomReachableWithGrace}) so a play seconds after a
 *     sidecar restart waits out the boot window instead of demoting.
 *  4. If the living room is genuinely unreachable, content falls to the kitchen
 *     so the play is still audible (effective is set to kitchen; mpv launches
 *     on it).
 *
 * Best-effort: a failed session call never fails the play.
 */
export async function prepareZoneForPlayback(): Promise<void> {
  if (!controller) return
  return playbackSerial(async () => {
    if (effective === null) effective = await discoverEffective(preference)
    const target: Zone = preference === 'living_room' ? 'living_room' : (effective ?? preference)
    if (target === 'living_room') {
      const reachable = await livingRoomReachableWithGrace()
      if (!reachable) {
        // Onkyo unreachable: fall content to the kitchen so the play is audible.
        effective = 'kitchen'
        return
      }
      await airplaySession('start').catch(() => {})
    }
    effective = target // update effective WITHOUT persisting the preference
  })
}

/**
 * Tear the living-room AirPlay session down when playback ends (restore the
 * Onkyo's input + power it off). Called from `stopPlaybackBody`, which already
 * holds the playback mutex, so this takes NO lock. The effective zone is left
 * unchanged — the next play returns content to the same zone. A still-active
 * Spotify stream keeps the session: it owns it now (task 4.13).
 */
export async function endLivingRoomSessionForStop(): Promise<void> {
  if (spotifyActive) return
  if (effective === 'living_room') await airplaySession('stop').catch(() => {})
}

// ── Spotify content (task 4.13) ──────────────────────────────────────────────
//
// librespot is the second content producer. Its pulse stream lands on the
// default sink (kitchen) at creation, and the player must never be restarted
// (a restart drops the Spotify Connect session) — so zone moves use the
// pulse-native pactl move (see PipeWireController.moveContentStreamsToZone)
// and the session lifecycle is driven by librespot's --onevent hook POSTing
// player events to /spotify/event.

/** Move pulse content streams onto a zone's sink. Best-effort. */
async function moveContentStreams(zone: Zone): Promise<void> {
  if (!controller?.moveContentStreamsToZone) return
  await controller.moveContentStreamsToZone(zone).catch(() => {})
}

export function isSpotifyActive(): boolean {
  return spotifyActive
}

export type SpotifyPlayerEvent = 'playing' | 'paused' | 'stopped'

/**
 * React to a librespot player event. `playing` marks Spotify content up,
 * brings the living-room session up when that's where content belongs (same
 * path as a BBC play — preference re-probe, boot grace, kitchen fallback) and
 * routes the stream onto the active zone's sink (a fresh librespot stream
 * defaults to the kitchen). `stopped` marks it down and tears the session
 * down unless mpv content still owns it; `paused` defers that teardown by the
 * pause grace so a quick resume re-attaches in place instead of cold-cycling
 * the receiver.
 */
export async function handleSpotifyPlayerEvent(event: SpotifyPlayerEvent): Promise<void> {
  clearSpotifyPauseTimer()
  if (event === 'playing') {
    spotifyActive = true
    await prepareZoneForPlayback()
    await playbackSerial(async () => {
      await moveContentStreams(effective ?? preference)
    })
    return
  }
  spotifyActive = false
  const teardown = async (): Promise<void> =>
    playbackSerial(async () => {
      // hasActiveContent is mpv-only; spotifyActive is already false, so this
      // tears down exactly when no content of either provider remains.
      if (!hasActiveContent() && !spotifyActive) await endLivingRoomSessionForStop()
    })
  if (event === 'paused') {
    spotifyPauseTimer = setTimeout(() => {
      spotifyPauseTimer = null
      void teardown()
    }, spotifyPauseGraceMs)
    // Never keep the process alive just for a pending teardown.
    const t = spotifyPauseTimer as { unref?: () => void }
    if (typeof t.unref === 'function') t.unref()
    return
  }
  await teardown()
}

// ── Living-room reachability monitor ─────────────────────────────────────────
//
// The spec (speaker-zones) requires that if the AirPlay session drops while
// content is on the living room, the resolver falls content back to the kitchen
// rather than leaving playback silent. There is no push channel from the
// sidecar, so we poll it while — and only while — content is effectively on the
// living room, and trigger {@link fallbackToKitchen} on a drop.

let monitorTimer: ReturnType<typeof setInterval> | null = null

/** One reachability tick. Exported so tests can drive it without fake timers. */
export async function pollLivingRoomReachability(): Promise<void> {
  if (effective !== 'living_room' || !controller) return
  const reachable = await controller.isZoneReachable('living_room').catch(() => false)
  if (!reachable) await fallbackToKitchen()
}

export function startLivingRoomMonitor(intervalMs = 5000): void {
  if (monitorTimer) return
  monitorTimer = setInterval(() => {
    void pollLivingRoomReachability()
  }, intervalMs)
  // Never keep the process alive just for the monitor.
  const t = monitorTimer as { unref?: () => void }
  if (typeof t.unref === 'function') t.unref()
}

export function stopLivingRoomMonitor(): void {
  if (monitorTimer) {
    clearInterval(monitorTimer)
    monitorTimer = null
  }
}

// ── Concrete PipeWire adapter ────────────────────────────────────────────────
//
// Sink presence shells `pw-dump` against the shared PipeWire socket; living-room
// *reachability* is delegated to the `pyatv` sidecar (the Onkyo is AirPlay-2
// only, so the session is not a PipeWire node — feasibility gate 2026-06-07).
//
// There is deliberately NO live-retarget verb here: the `pw-metadata
// target.object/target.node` move that gate 1.6 recorded does NOT relocate a
// running mpv on the deployed WirePlumber 0.5.8 stack (verified live on UTM
// 2026-06-09 — tried id+name, target.object+target.node, and a default-sink
// flip; none re-link mpv). Content is instead placed on the right sink by the
// playback layer: a fresh play launches mpv with `--audio-device=pipewire/<sink>`
// (see activePlaybackSink), and a zone switch kill+respawns it there (the
// injected rerouteContent). The pw-* shelling is intentionally NOT unit tested
// (it needs a real graph); the decision logic above is what the mocked tests
// cover.
import { exec } from 'node:child_process'

const SINK_NODE_NAMES: Record<Zone, string> = {
  kitchen: process.env.RADIOBOX_KITCHEN_SINK ?? 'kitchen',
  living_room: process.env.RADIOBOX_LIVING_ROOM_SINK ?? 'living_room',
}

function pwExec(cmd: string): Promise<string> {
  return new Promise((resolve, reject) => {
    exec(cmd, { timeout: 2000 }, (err, stdout) => {
      if (err) reject(err)
      else resolve(stdout)
    })
  })
}

interface PwNode {
  type?: string
  info?: { props?: Record<string, unknown>; state?: string }
}

async function pwDump(): Promise<PwNode[]> {
  try {
    return JSON.parse(await pwExec('pw-dump')) as PwNode[]
  } catch {
    return []
  }
}

function nodeName(n: PwNode): string {
  return String(n.info?.props?.['node.name'] ?? '')
}
function mediaClass(n: PwNode): string {
  return String(n.info?.props?.['media.class'] ?? '')
}

export function createPipeWireController(): PipeWireController {
  return {
    async listAvailableZones(): Promise<Zone[]> {
      const dump = await pwDump()
      const sinks = new Set(
        dump.filter(n => mediaClass(n) === 'Audio/Sink').map(nodeName),
      )
      return ZONES.filter(z => sinks.has(SINK_NODE_NAMES[z]))
    },

    async isZoneReachable(zone: Zone): Promise<boolean> {
      if (zone === 'kitchen') {
        // Local ALSA device: present in the graph ⇒ usable.
        const dump = await pwDump()
        return dump.some(
          n => mediaClass(n) === 'Audio/Sink' && nodeName(n) === SINK_NODE_NAMES.kitchen,
        )
      }
      // living_room: the pipe-sink is always present once PipeWire is up; what
      // matters is whether the Onkyo itself is reachable over AirPlay, which
      // only the pyatv sidecar knows. A sidecar that didn't answer (down or
      // booting) cannot speak for the Onkyo — THROW so callers can tell
      // "unknown" from an authoritative "unreachable" (task 4.12). Decision
      // paths that want fail-fast semantics `.catch(() => false)` it.
      const status = await getAirplayStatus()
      if (!status.sidecarUp) throw new Error('airplay sidecar not answering')
      return status.reachable
    },

    async moveContentStreamsToZone(zone: Zone): Promise<void> {
      // Pulse-native move for pulse-client content (librespot): the one verb
      // that relocates a RUNNING stream on this WirePlumber stack without a
      // player restart (pw-metadata target.* does nothing — same finding as
      // mpv, task 4.4; pactl move proven live on the Pi 2026-06-11). pactl
      // talks to pipewire-pulse via PULSE_SERVER (set in resolver.env).
      let inputs: Array<{ index?: number; properties?: Record<string, unknown> }>
      try {
        inputs = JSON.parse(await pwExec('pactl -f json list sink-inputs'))
      } catch {
        return // pipewire-pulse unavailable or no pulse clients — nothing to move
      }
      for (const si of inputs) {
        const app = String(si.properties?.['application.name'] ?? '')
        if (!/librespot/i.test(app) || typeof si.index !== 'number') continue
        await pwExec(`pactl move-sink-input ${si.index} ${SINK_NODE_NAMES[zone]}`).catch(() => {})
      }
    },
  }
}

// ── Test seam ────────────────────────────────────────────────────────────────

export function __resetZoneStateForTests(): void {
  stopLivingRoomMonitor()
  controller = null
  statePath = DEFAULT_STATE_PATH
  preference = 'kitchen'
  effective = 'kitchen'
  airplaySession = setAirplaySession
  rerouteContent = async () => {}
  hasActiveContent = () => false
  sidecarGrace = DEFAULT_SIDECAR_GRACE
  spotifyActive = false
  clearSpotifyPauseTimer()
  spotifyPauseGraceMs = DEFAULT_SPOTIFY_PAUSE_GRACE_MS
}
