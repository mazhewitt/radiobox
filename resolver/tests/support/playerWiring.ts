/**
 * The playback composition root, for tests: the Player wiring src/index.ts
 * does in start(), and nothing else.
 *
 * This file MIRRORS src/index.ts. index.ts injects the Player's reroute body
 * into zone state (`initZoneState({ rerouteContent: reroutePlaybackBody })`),
 * builds the PipeWire controller only when audio goes through PipeWire, and
 * starts the living-room reachability monitor alongside it. The ADR 0001
 * refactor units update this helper in the same commit as they change that
 * wiring in index.ts, so behaviour files under tests/unit/playback-behaviour/
 * stay byte-for-byte unchanged through the refactor. Behaviour files never
 * import src knot modules (spawnPlayback.js, zone.js internals, …) directly —
 * the wiring they need comes from here.
 *
 * The external boundaries stay injectable: the PipeWire controller (default:
 * index.ts's rule — the real pw-dump/sidecar adapter on `pipewire`, none
 * otherwise; fake its CLIs by mocking node:child_process `exec`) and the
 * AirPlay sidecar session (default: the real sidecar HTTP client; fake it at
 * global fetch). Decided 2026-09-30 (Maz), .scratch/architecture-debt-survey/07.
 */
import { launchBrowser } from '../../src/browser.js'
import { initAudioOut, getState } from '../../src/playback.js'
import { reroutePlaybackBody } from '../../src/spawnPlayback.js'
import {
  initZoneState,
  createPipeWireController,
  startLivingRoomMonitor,
  stopLivingRoomMonitor,
  type AirplaySessionFn,
  type PipeWireController,
} from '../../src/zone.js'

export interface PlayerWiringOptions {
  /** RADIOBOX_AUDIO_OUT: 'alsa' | 'pipewire' | 'null'. */
  audioOut: string
  /** Where zone state persists its preference (RADIOBOX_ZONE_STATE_PATH). */
  zoneStatePath: string
  /**
   * The PipeWire boundary. Omitted ⇒ index.ts's rule: the concrete adapter
   * when `audioOut` is 'pipewire', null otherwise. Pass one to override.
   */
  controller?: PipeWireController | null
  /** The AirPlay sidecar session driver. Omitted ⇒ the real sidecar client. */
  airplaySession?: AirplaySessionFn
  /**
   * The living-room reachability monitor's poll interval. index.ts starts the
   * monitor with its 5 s default whenever a controller is wired; tests shorten it.
   */
  livingRoomMonitorIntervalMs?: number
  /**
   * Launch the BBC browser session first, as index.ts's start() does
   * (`launchBrowser`), so a spawn that attaches the BBC cookie jar can read
   * it. Off by default: without it every cookie read throws "Browser is not
   * initialized". Fake Chromium at its CDP boundary by mocking `playwright`
   * (`chromium.connectOverCDP`).
   */
  browser?: boolean
}

export interface PlayerWiring {
  /** Stop what the wiring started (the reachability monitor). */
  unwire(): void
}

export async function wirePlayer(opts: PlayerWiringOptions): Promise<PlayerWiring> {
  if (opts.browser) await launchBrowser()
  initAudioOut(opts.audioOut)
  const controller = opts.controller !== undefined
    ? opts.controller
    : (opts.audioOut === 'pipewire' ? createPipeWireController() : null)
  await initZoneState({
    controller,
    statePath: opts.zoneStatePath,
    ...(opts.airplaySession ? { airplaySession: opts.airplaySession } : {}),
    rerouteContent: reroutePlaybackBody,
    hasActiveContent: () => {
      const s = getState().state
      return s === 'playing' || s === 'paused'
    },
  })
  if (controller) startLivingRoomMonitor(opts.livingRoomMonitorIntervalMs)
  return { unwire: () => stopLivingRoomMonitor() }
}
