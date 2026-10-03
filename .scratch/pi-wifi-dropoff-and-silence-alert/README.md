# Pi dropped off Wi-Fi for 4+ h with zero signal — add a log-silence alert + rejoin resilience

Status: needs-info — **downgraded 2026-08-03 from ready-for-agent** by the
scratch-loop. The channel is decided (ntfy) but the *mechanism* is not, and no
ntfy exists anywhere in the repo, so there is nothing for a Grafana webhook to
point at. One question blocks it — see "Blocker (2026-08-03)" below. Fixes 2
and 3 (Wi-Fi rejoin resilience) remain DEFERRED — mazda changed the network
config after the incident, so wait and see whether it recurs before building a
watchdog. The log-silence alert is still the intended detector for that
recurrence.
Reported: 2026-07-27
Reporter: mazda (noticed deploy failing) / agent (diagnosis)

## Incident (2026-07-27)

At 09:07:51 CEST, mid-healthy-operation (all containers green seconds
before), the Pi's wlan0 dropped and `wpa_supplicant` logged "Trying to
associate with 9a:30:66:56:20:d6 (SSID='Aduki-IOT' freq=5520 MHz)" — its
last shipped log line is 09:07:55. It never rejoined; ~4 h of total
silence until mazda power-cycled it (~13:20). 5520 MHz is a DFS channel,
so a radar-triggered AP channel hop is the plausible trigger; Pis are
known to wedge re-associating after DFS moves. Not seen at any other IP
(full .2-subnet sweep from the Studio: only the Shellys + unrelated
hosts). No undervoltage/shutdown/panic in the journal tail.

Nobody and nothing noticed for 4 hours — the kitchen box was dead to
voice since breakfast and the only symptom was a failed `make update-pi`.

## Fix directions

1. **Log-silence alert (do this one regardless).** The NAS Grafana stack
   already ingests every Pi journal line; an alert on
   `absent_over_time({job="systemd-journal"}[15m])` (or a
   `count_over_time == 0` rule, mirroring the existing
   `rank-fallback.yml` provisioning shape in
   `deploy/nas/loki-grafana/grafana/provisioning/alerting/`) turns ANY
   total-Pi-death — Wi-Fi, power, SD card — into a notification instead
   of a surprise. This would also have caught today's other two
   alive-but-dead incidents (Studio ollama wedge was visible on the Pi's
   /health; ASR deadline misses were visible as error spans) had it
   existed with companion rules; same theme as the bug-storm assessment.
2. **Wi-Fi rejoin resilience on the Pi.** Options: NetworkManager
   connection with `connection.autoconnect-retries=0` (infinite) +
   periodic `nmcli` watchdog timer that bounces wlan0 after N minutes
   without carrier/route; and/or pin the IOT SSID association to
   non-DFS channels / add a 2.4 GHz profile as fallback. Decide after
   checking the AP side (was 09:07 a DFS event or an AP reboot?).
3. Consider a tiny cron on the Pi that pings the NAS every minute and
   `nmcli device reconnect wlan0` after 3 consecutive failures —
   cheapest self-heal, no router changes.

## Status of fix 1 (already shipped)

The alert rule exists:
`deploy/nas/loki-grafana/grafana/provisioning/alerting/pi-log-silence.yml`
(15 m of zero `{job="systemd-journal"}` lines, with the NoData→0 reduce so
Loki's empty result actually fires). What is missing is delivery — that file
records "no contact point is configured in this stack", so the alert only
changes state on a Grafana page nobody has open.

## Decision (mazda, 2026-08-01) — delivery channel

**ntfy push.** Add a Grafana webhook contact point → ntfy (NAS-side, beside
Loki) and wire `pi-log-silence-15m` to it as the first rule on the channel.
The whole path stays NAS-side, so it still works when the Pi is the thing that
died — which is the case that motivated the rule. The WhatsApp control group
was rejected: the bridge runs on the Pi, so it cannot send the Pi's own death
notice, and it inherits the bridge's silent-logout dormancy.

Shared with [[studio-ollama-serve-wedge]] follow-up 1, which wants a companion
rule on `ollama.reachable=false`. One contact point serves both; do them
together.

## Blocker (2026-08-03) — the mechanism is undecided, so the loop stopped

The scratch-loop picked this up, found it not implementable as labelled, and
downgraded it rather than guessing. What is missing:

**There is no ntfy anywhere in this repo.** `grep -rn ntfy` outside `.scratch/`
returns exactly one hit — a comment in `pi-log-silence.yml` noting that no
contact point is configured. `deploy/nas/loki-grafana/compose.yml` runs Loki,
Grafana, span-export and wake-clips; there is no ntfy service for a webhook to
target. The 2026-08-01 decision settles the **channel** (ntfy, not the WhatsApp
control group, for the stated reason that the bridge runs on the Pi and cannot
report the Pi's own death). It does not settle **which ntfy**.

The choice is not cosmetic, which is why it was not guessed:

1. **Self-host ntfy on the NAS**, beside Loki, webhook pointing at it over the
   compose network. Keeps the whole path NAS-side, so it survives the Pi dying
   — the case that motivated the rule. Open sub-question: the NAS must be
   reachable from outside the LAN for alerts to arrive when nobody is home,
   which is a router/exposure decision, not a repo decision.
2. **Hosted ntfy.sh.** No new service, works off-LAN immediately. But on
   ntfy.sh the **topic name is the only access control** — anyone who guesses or
   observes it can read household alerts (which would carry Pi hostnames and
   health detail) and publish fake ones. That is a security posture call for
   mazda, not for an agent.
3. Something already on the network (an existing ntfy/Gotify, or a different
   channel entirely — email, Pushover, Signal).

**To unblock:** answer only that question. Everything downstream is mechanical
and already specified — one contact point in
`deploy/nas/loki-grafana/grafana/provisioning/alerting/`, `pi-log-silence-15m`
wired to it, plus the companion `ollama.reachable=false` rule from
[[../studio-ollama-serve-wedge]]. Note there is currently **no test coverage of
the NAS stack at all** (nothing under `deploy/_lib/tests/` or `scripts/tests/`
touches `loki-grafana`), so whoever implements it should decide whether a YAML
validity check is worth adding — `make test-local` will not catch a malformed
provisioning file, and a broken contact point fails silently, which is exactly
the failure mode this issue exists to remove.

## Comments

**2026-10-03 — more rules waiting on the contact point.** `nas-archive-freshness-alert/01`
(refined today) adds `nas-archive-freshness.yml` with three rules: span-export
heartbeat absent, span archive stale, and wake-clip uploads absent. Like
the others they are Grafana-only until ntfy lands. Maz chose to keep delivery
tracked here rather than in a new issue. When the "which ntfy" blocker is
resolved, wire all provisioned rules (now six files), not just `pi-log-silence-15m`.
