// Time budget for a live `/play` whose UK feed was chosen on the readiness-
// timeout rule and falls back to WW (.scratch/bbc-live-stall-recovery/03).
// The resolver's own ceilings on that path, zone/AirPlay setup excluded, must
// fit in 22 s: the orchestrator's resolver client allows 30 s
// (crates/radiobox-orchestrator/src/config.rs) and the satellite's 30 s
// /listen budget also has to cover ASR and intent.
//
//   step                                        ceiling
//   readiness probe (first timeout of a blip)     5.0 s   vpn.ts PROBE_TIMEOUT_MS
//   UK spawn: kill grace + settle + IPC connect   5.3 s   2 s + 0.3 s + 10 x 200 ms
//             + property subscribe                        + 1 s (first IPC command timeout
//                                                         aborts subscribeToProperties)
//   UK first-playing (override cap)               6.0 s   OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS
//   WW spawn: same as the UK spawn                5.3 s
//   WW first-playing                              0 s     /play returns once WW has spawned;
//                                                         the spawn timer and stall watchdog own it after
//   total                                        21.6 s
//
// Excluded like zone setup: an mpv that answers each of the six observe_property
// commands just under the 1 s timeout (up to ~6 s per spawn). A local unix
// socket either answers in milliseconds or hangs, and a hang costs the 1 s row.
//
// A leaf module of literals so playRoute can import it under test mocks;
// tests/unit/liveFallbackBudget.test.ts ties each row to the real constant.

export const LIVE_FALLBACK_CEILING_MS = 22_000

/** First-playing cap for a UK play chosen on the timeout rule (normal plays keep 10 s). */
export const OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS = 6_000

const SPAWN_CEILING_MS = 2_000 + 300 + 10 * 200 + 1_000

export const LIVE_FALLBACK_BUDGET_MS = {
  readinessProbe: 5_000,
  ukSpawn: SPAWN_CEILING_MS,
  ukFirstPlaying: OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS,
  wwSpawn: SPAWN_CEILING_MS,
  wwFirstPlaying: 0,
} as const

export function liveFallbackBudgetTotalMs(): number {
  return Object.values(LIVE_FALLBACK_BUDGET_MS).reduce((a, b) => a + b, 0)
}
