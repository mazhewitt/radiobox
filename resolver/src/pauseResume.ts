// The pause/unpause bodies: the audio-device release-and-restore dance that
// rides on mpv's `pause` property, plus the null-audio short-circuit.
// Extracted verbatim from playback.ts (decompose-oversized-source-files); the
// public `pausePlayback` / `unpausePlayback` entry points stay there and wrap
// these in the playback serial queue.

import {
  currentState,
  nullAudioPlaybackActive,
  transitionTo,
  getState,
  getAudioOut,
  type PlaybackState,
} from './playback.js'
import { sendIpcCommand } from './mpvIpc.js'
import { mpvProcess } from './mpvProcess.js'
import {
  buildPauseIpcCommands,
  buildUnpauseIpcCommands,
} from './mpvArgs.js'

export async function pausePlaybackBody(): Promise<PlaybackState> {
  if (nullAudioPlaybackActive) {
    transitionTo('paused')
    return getState()
  }

  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return { state: 'idle' }
  }

  if (currentState.state === 'playing') {
    const audioOut = getAudioOut()
    const [pauseCommand, releaseCommand] = buildPauseIpcCommands(audioOut)
    await sendIpcCommand({ command: pauseCommand })
    if (releaseCommand) {
      try {
        await sendIpcCommand({ command: releaseCommand })
      } catch {
        // Preserve pause semantics even when mpv refuses to switch devices.
      }
    }
    // State will be updated via property change event
    // Brief wait for the event to arrive
    await new Promise((resolve) => setTimeout(resolve, 200))
  }

  return getState()
}

export async function unpausePlaybackBody(): Promise<PlaybackState> {
  if (nullAudioPlaybackActive) {
    transitionTo('playing')
    return getState()
  }

  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return { state: 'idle' }
  }

  if (currentState.state === 'paused') {
    const audioOut = getAudioOut()
    const [restoreCommand, unpauseCommand] = buildUnpauseIpcCommands(audioOut)
    if (restoreCommand) {
      try {
        await sendIpcCommand({ command: restoreCommand })
      } catch {
        // Fall back to unpausing on the existing device if restore fails.
      }
    }
    await sendIpcCommand({ command: unpauseCommand })
    // State will be updated via property change event
    // Brief wait for the event to arrive
    await new Promise((resolve) => setTimeout(resolve, 200))
  }

  return getState()
}
