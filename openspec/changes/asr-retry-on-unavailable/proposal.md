# Retry the ASR fast path once on a transient connection failure

## Why

On 2026-11-23 the Pi's "couldn't hear you" errors were the orchestrator failing to open a TCP connection to the Mac Studio ASR server (`tcp connect error`, surfaced as `Unavailable`). The server was up; the Pi's Wi-Fi link to it dropped for seconds at a time. The spec says a connection refusal falls through to the fallback immediately, so each dropped link cost a whole voice turn.

A connection failure is cheap to retry: it returns in single-digit milliseconds, so a short pause before the second attempt costs little and can ride out a brief drop.

## What changes

- The fast path retries exactly once on a transient connection failure (`Unavailable`), after a short fixed backoff, instead of falling through at once.
- The deadline-miss retry is unchanged.
- Non-deadline server errors and malformed responses are still not retried.
- The `voice.asr` span already records `retried` and `retry_first_attempt_ms`; a connection-failure retry sets them the same way.

## Out of scope

- Retrying more than once, or retrying server-side errors.
- Fixing the Pi's Wi-Fi. A 250 ms retry does not cover the outages seen on 2026-11-23, which lasted about 15 minutes; the link itself needs fixing.
