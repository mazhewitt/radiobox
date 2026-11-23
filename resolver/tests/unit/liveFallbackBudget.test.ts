import { describe, expect, it } from 'vitest'
import {
  LIVE_FALLBACK_BUDGET_MS,
  LIVE_FALLBACK_CEILING_MS,
  OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS,
  liveFallbackBudgetTotalMs,
} from '../../src/liveFallbackBudget.js'
import { PROBE_TIMEOUT_MS } from '../../src/vpn.js'
import { KILL_GRACE_MS } from '../../src/mpvProcess.js'
import { RESPAWN_SETTLE_MS } from '../../src/spawnPlayback.js'
import { IPC_COMMAND_TIMEOUT_MS, IPC_CONNECT_MAX_RETRIES, IPC_CONNECT_RETRY_DELAY_MS } from '../../src/mpvIpc.js'

/**
 * `.scratch/bbc-live-stall-recovery/03`: the /play WW-fallback path must fit
 * the resolver's own ceilings (zone setup excluded) in 22 s, well inside the
 * orchestrator's 30 s resolver client and the satellite's 30 s /listen budget.
 * The table is a leaf module of literals; this test ties each row to the real
 * constant so a change elsewhere cannot silently blow the budget.
 */
describe('live WW-fallback time budget', () => {
  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it('each row matches the constant it stands for', () => {
    const spawn =
      KILL_GRACE_MS + RESPAWN_SETTLE_MS + IPC_CONNECT_MAX_RETRIES * IPC_CONNECT_RETRY_DELAY_MS + IPC_COMMAND_TIMEOUT_MS
    expect(LIVE_FALLBACK_BUDGET_MS).toEqual({
      readinessProbe: PROBE_TIMEOUT_MS,
      ukSpawn: spawn,
      ukFirstPlaying: OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS,
      wwSpawn: spawn,
      wwFirstPlaying: 0,
    })
  })

  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it('sums to at most 22 s', () => {
    expect(LIVE_FALLBACK_CEILING_MS).toBe(22_000)
    expect(liveFallbackBudgetTotalMs()).toBeLessThanOrEqual(LIVE_FALLBACK_CEILING_MS)
  })
})
