## 1. Implementation

- [x] 1.1 Red first: two fires while ringing → both ring in order (was: second ignored)
- [x] 1.2 Replace the `AtomicBool` with ringing state + FIFO queue; one worker task, duck → chime → announce-if-coexisted → restore per ring
- [x] 1.3 `Timer.coexisted` set on both timers when a second is added while one is pending; `fire_announcement` phrase
- [x] 1.4 Fire loop passes the `TimerFireEvent`'s timer through; announcer wired to `dispatch_confirmation`
- [x] 1.5 `execute_cancel_timer` silences only when the cancelled timer is the one ringing (or nothing is pending)
- [x] 1.6 `stop_everything` drops queued fires (`silence_all`)
- [x] 1.7 Tests: queue order + announcements, lone chime-only, stop-then-next, silence_all, cancel B while A rings, start while A rings with B queued; duck/restore balanced; mutation checks
- [x] 1.7a A wake over a ring holds the queue (no announcement, no next ring) until the listen resolves; watchdog-bounded
- [x] 1.7b A ring the user silenced does not announce (no extra phrase over the turn's ack)
- [x] 1.7c Ring + announcement run in supervised tasks; a panicking announcer cannot wedge `is_active()`
- [x] 1.7d `run_server` boot-wiring test: two coexisting past-due timers ring and announce via `dispatch_confirmation`
- [x] 1.8 Gates: `make test-local`, `make test-all` (2026-11-11: test-local green at landing; `make deploy-vm` + `make test-all` EXIT=0 on the Studio as the scratch-loop final gate, on 6aed8625)
- [ ] 1.9 Human check after Pi deploy (two "new" timers 1 and 2 minutes)
