# Weather: single open-meteo blip → user-visible "couldn't reach" error

Status: needs-triage
Reported: 2026-05-13
Reporter: mazda (Pi wake-word §7.2 manual test)

## What

Wake-word query on the Pi at 13:00:18:

> User: "what's the weather like tomorrow"
> Pi:   "I couldn't reach the weather service for Küsnacht just now."

The same query against the same Pi 60 seconds later returns:

> "Tomorrow in Küsnacht expect a high of 12 degrees and a low of 6
> degrees with some rain."

So open-meteo had a transient hiccup (single failed GET) and the
graceful-degradation path fired correctly. Behaviour matched the
spec.

Pi orchestrator log shows the failure:

```
WARN weather: open-meteo fetch failed
  err=GET https://api.open-meteo.com/v1/forecast?...&forecast_days=2&timezone=auto
  horizon=tomorrow location=Küsnacht
```

The error message itself is truncated by the logger
(`warn!(err = %e, ...)` uses the top-level Display impl) — the
underlying reqwest cause (probably TLS handshake / DNS / connection
reset) is lost. That's a separate minor logging issue.

## Why this matters

The fetch-failed path is "correct" — the user hears something
intelligible — but the friction is real: a single 3-second hiccup
against a free public API produces a wrong-feeling response. A
household-voice user retries and gets the answer, so the cost is
"feels flaky" rather than "doesn't work".

Open-meteo is a free public service. It has occasional hiccups. We
have **no retry layer** above `WeatherClient::fetch` — one timeout
or non-2xx and we're in the error-template branch.

## Suggested approach (in increasing cost)

1. **Single retry with short backoff inside `WeatherClient::fetch`**:
   first attempt → 3s timeout → on failure, sleep 300ms, retry
   once with another 3s timeout. Total wall-clock budget for the
   skill rises from 3s to ~6.3s in the failure case (still inside
   the 8s prose-comp budget), but the success case is unchanged.
   Caters for the most common hiccup (single TLS retry succeeds).
2. **Cache last good forecast per (lat, lon, horizon)** with a
   short TTL (e.g. 10 minutes). On fetch failure within the TTL
   window, speak the cached forecast with a "(last updated X
   minutes ago)" tail. Bigger code change; needs a Mutex<HashMap>
   on `WeatherClient`. Decided against in design.md ("No client-side
   cache for open-meteo") on the basis of "human-utterance cadence
   doesn't need it" — but the cadence isn't the question; the
   question is "what to speak when fetch fails".
3. **Move to a paid API with an SLA**. Out of scope.

My read: #1 is right. It's 10 lines of code, costs ~300ms in the
already-failing case, and matches the "always speak something
useful" principle. Don't do #2 yet — caching introduces invalidation
concerns that aren't earning their complexity until #1's failure
rate is measured.

## Bonus fix: log the full error chain

Change the WARN log shape at
[`crates/radiobox-orchestrator/src/skills/weather.rs`](../../../crates/radiobox-orchestrator/src/skills/weather.rs)
from:

```rust
warn!(err = %e, horizon = horizon.as_str(), location = %loc.name,
      "weather: open-meteo fetch failed");
```

to use the alternate Display (`#`) to get the anyhow chain:

```rust
warn!(err = ?e.context("open-meteo fetch failed"), ...);
// or just
warn!(err = %format_args!("{e:#}"), ...);
```

So we can actually see *why* the fetch failed when investigating
future reports.

## Acceptance (when promoted)

- One retry with backoff inside `WeatherClient::fetch`.
- The full anyhow error chain visible in WARN logs.
- No regression on the happy path (still ≤ original 3s when the
  first attempt succeeds).
- No regression on the §4 timeout test (the 3.5s upper bound now
  becomes ~6.8s if retried; either keep the test as-is and accept
  a longer ignored test, or relax the bound).

## Related

- Weather skill: [openspec/changes/2026-05-13-weather-skill/](../../openspec/changes/2026-05-13-weather-skill/)
- The "no client-side cache" decision in
  [design.md](../../openspec/changes/2026-05-13-weather-skill/design.md)
  is still right for the cadence reason; this issue is about retry
  not caching.
