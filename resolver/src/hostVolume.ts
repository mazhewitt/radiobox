/**
 * Host ALSA mixer volume control.
 *
 * Shells out to `amixer` to adjust the system (host) master volume.
 * This is a separate knob from the mpv per-instance `volume` property
 * (the duck/restore knob). Concurrent calls are fine — amixer itself
 * is the serialisation point at the ALSA level.
 */
import * as childProcess from 'node:child_process'

/**
 * Promisify exec at call time (not import time) so the vitest mock of
 * node:child_process.exec is picked up correctly in tests.
 */
function execAsync(cmd: string): Promise<{ stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    childProcess.exec(cmd, (err, stdout, stderr) => {
      if (err) reject(err)
      else resolve({ stdout, stderr })
    })
  })
}

// Allow the device name to be configured via env. Falls back to 'default'
// which works for containers with --ipc=host + /dev/snd passthrough.
//
// IMPORTANT: this MUST be a CTL (mixer) device, not a PCM plugin name —
// `amixer -D` opens a control interface, not a playback PCM. Valid values
// include `default`, `hw:0`, or `hw:CARD=<name>`. Passing a PCM plugin
// like `plug_XVF3800` here fails with "Mixer attach ... error: No such
// file or directory" because the plug device has no CTL backend.
const ALSA_DEVICE = process.env.RADIOBOX_ALSA_DEVICE ?? 'default'

// The simple-mixer control name. Defaults to 'Master' which is correct
// for most consumer audio cards (HDA Intel, etc.), but some USB Audio
// devices expose 'PCM' instead (e.g. ReSpeaker XVF3800 on the kitchen Pi).
const ALSA_MIXER_CONTROL = process.env.RADIOBOX_ALSA_MIXER_CONTROL ?? 'Master'

export interface VolumeHostResult {
  volumePercent: number  // post-adjustment, clamped to [0, 100]
  clamped: boolean       // true if delta would have pushed past 0 or 100
}

/**
 * Parse the first `[NN%]` percentage value from amixer sset/sget output.
 * amixer lines look like:
 *   Mono: Playback 32768 [50%] [on]
 *   Front Left: Playback 32768 [50%] [on]
 */
export function parseAmixerPercent(output: string): number | null {
  const match = output.match(/\[(\d+)%\]/)
  if (!match) return null
  const value = parseInt(match[1], 10)
  if (!Number.isFinite(value)) return null
  return Math.min(100, Math.max(0, value))
}

/**
 * Read the current mixer control percentage via `amixer sget`.
 */
async function getCurrentVolume(): Promise<number> {
  const { stdout } = await execAsync(`amixer -D ${ALSA_DEVICE} sget ${ALSA_MIXER_CONTROL}`)
  const percent = parseAmixerPercent(stdout)
  if (percent === null) {
    throw new Error(`amixer: could not parse current volume from output:\n${stdout}`)
  }
  return percent
}

/**
 * Set the host ALSA Master volume to an absolute percentage in [0, 100].
 *
 * Values outside [0, 100] are clamped; `clamped` is set to true in that case.
 * `unmute` is included for the same reason as in setHostVolume — dropping to 0%
 * toggles channels to [off] and a subsequent raise would be inaudible (observed
 * on UTM 2026-05-17).
 */
export async function setHostVolumeAbsolute(absolutePercent: number): Promise<VolumeHostResult> {
  const clamped = absolutePercent < 0 || absolutePercent > 100
  const clampedValue = Math.min(100, Math.max(0, absolutePercent))

  const { stdout } = await execAsync(`amixer -D ${ALSA_DEVICE} sset ${ALSA_MIXER_CONTROL} ${clampedValue}% unmute`)

  const finalPercent = parseAmixerPercent(stdout)
  if (finalPercent === null) {
    throw new Error(`amixer: could not parse post-adjustment volume from output:\n${stdout}`)
  }

  return {
    volumePercent: finalPercent,
    clamped,
  }
}

/**
 * Adjust the host ALSA Master volume by `deltaPercent` (signed integer in [-100, 100]).
 *
 * Uses `amixer -D <device> sset Master <n>%[+|-]` syntax.
 * Reads current volume first to detect clamping: if `current + delta` falls
 * outside [0, 100], `clamped` is set to true in the result regardless of
 * what amixer reports.
 *
 * Returns the post-adjustment volume percentage and whether clamping occurred.
 */
export async function setHostVolume(deltaPercent: number): Promise<VolumeHostResult> {
  // Read current volume to determine if the requested delta will be clamped.
  const current = await getCurrentVolume()

  const requestedTarget = current + deltaPercent
  const clamped = requestedTarget < 0 || requestedTarget > 100

  // Build the amixer delta argument: "10%+" for +10, "10%-" for -10, "0%+" for 0.
  const absDelta = Math.abs(deltaPercent)
  const sign = deltaPercent >= 0 ? '+' : '-'
  const deltaArg = `${absDelta}%${sign}`

  // `unmute` ensures the control's switch is on. Without it, dropping past
  // 0% toggles the channels to [off] and the subsequent `+` increase
  // increments the dB value but leaves the channels muted — playback
  // continues but is silent at the hardware level (observed on UTM
  // 2026-05-17). Always unmuting on every set is harmless when already on.
  const { stdout } = await execAsync(`amixer -D ${ALSA_DEVICE} sset ${ALSA_MIXER_CONTROL} ${deltaArg} unmute`)

  const finalPercent = parseAmixerPercent(stdout)
  if (finalPercent === null) {
    throw new Error(`amixer: could not parse post-adjustment volume from output:\n${stdout}`)
  }

  return {
    volumePercent: finalPercent,
    clamped,
  }
}
