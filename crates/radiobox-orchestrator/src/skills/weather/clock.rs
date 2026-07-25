//! Local-clock read for the weather skill, with the per-thread test
//! override used to exercise the late-evening horizon fall-through.

/// Returns the orchestrator's current local hour and minute. Test override
/// via `RADIOBOX_WEATHER_NOW_HHMM=<HH>:<MM>` (e.g. `23:45`) — used by
/// §6.6 to exercise the late-evening fall-through. Production uses
/// `chrono::Local::now()`; the kitchen Pi and Mac Studio both run
/// Europe/Zurich (`project_deployment_single_household`), so the local
/// hour matches open-meteo's `timezone=auto` view.
pub(super) fn current_local_hour_minute() -> (u32, u32) {
    // Tests pin the clock per-thread, NOT via the env var: each
    // `#[tokio::test]` runs its dispatch on its own thread, so a
    // thread-local can't leak into concurrently-running tests. The env
    // override below is process-global and read at dispatch time — when the
    // §6.6 test used it, any other weather test with a dispatch in flight
    // saw 23:45, triggered its own tomorrow refetch, and flaked its
    // open-meteo call-count assertion.
    #[cfg(test)]
    if let Some((h, m)) = tests_now_hhmm::get() {
        return (h, m);
    }
    if let Ok(stub) = std::env::var("RADIOBOX_WEATHER_NOW_HHMM") {
        if let Some((h, m)) = stub.split_once(':') {
            if let (Ok(h), Ok(m)) = (h.parse::<u32>(), m.parse::<u32>()) {
                return (h, m);
            }
        }
    }
    // Unit tests that don't pin the clock get a deterministic midday so a
    // "today" query always has remaining hourly slots — otherwise their
    // open-meteo call-count assertions flake after the local late-evening
    // fall-through cutoff. Tests that DO exercise the fall-through set
    // `RADIOBOX_WEATHER_NOW_HHMM` explicitly (handled above).
    #[cfg(test)]
    {
        return (12, 0);
    }
    #[cfg(not(test))]
    {
        use chrono::Timelike;
        let now = chrono::Local::now();
        (now.hour(), now.minute())
    }
}

/// Per-thread clock override for tests (see `current_local_hour_minute`).
#[cfg(test)]
pub(super) mod tests_now_hhmm {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
    }

    pub(crate) fn get() -> Option<(u32, u32)> {
        NOW.with(|c| c.get())
    }

    pub(crate) fn set(h: u32, m: u32) {
        NOW.with(|c| c.set(Some((h, m))));
    }

    pub(crate) fn clear() {
        NOW.with(|c| c.set(None));
    }
}
