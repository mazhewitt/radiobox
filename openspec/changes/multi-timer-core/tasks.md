# Tasks

## 1. Core service collection + selectors + call-site adaptation

- [x] 1.1 `Timer` gains `label: Option<String>` (`#[serde(default)]`);
      state becomes `Mutex<Vec<Timer>>`
- [x] 1.2 Selector API on every op (`set`/`cancel`/`pause`/`resume`/
      `extend`/`remaining`/`snapshot_with_remaining`): explicit label
      (case-insensitive) → match; none + exactly one → it; none + several →
      most-recent, with `Ambiguous { candidates }` variant available for
      issue 05; `set` adds; cap 4 → `AtCap` (refuse, never evict)
- [x] 1.3 Skill layer (`skills/timer.rs`) adapted: existing arms keep
      current voice behaviour via the no-selector default; `AtCap` speaks a
      refusal ("You already have four timers — cancel one first.");
      `stop_everything` cancels all
- [x] 1.4 FixedClock tests: two timers independent countdown; pause one,
      other runs; selector semantics incl. most-recent default and
      ambiguous variant; cap refusal leaves all four running;
      `snapshot_with_remaining` ports (incl. paused-freeze)
- [x] 1.5 `cargo test -p radiobox-orchestrator` + `make test-local` green

## 2. Versioned persistence

- [ ] 2.1 v2 envelope `{version: 2, timers: [...]}`; compat read of bare
      v1 `Timer`; load-never-crashes preserved; no-op persists skipped
      (folds in .scratch/timer-improvements/06 item 4)
- [ ] 2.2 Tests: v1 file loads as single-element collection (migration);
      v2 roundtrip with labels; corrupt file → empty, no crash

## 3. Multi-fire tick

- [ ] 3.1 `tick_at` → `Vec<TimerFireEvent>`; `spawn_poller` forwards each
- [ ] 3.2 Test: same-tick double expiry emits two events

## 4. Finish

- [ ] 4.1 Sync delta into `openspec/specs/voice-timers/spec.md` (also drop
      the stale `TimerService::snapshot + Timer::remaining` implementation
      mention at ~line 107 per .scratch/timer-improvements/06's dismissal
      note)
- [ ] 4.2 Archive this change; update `.scratch/timer-improvements/03`
      (and README) statuses
