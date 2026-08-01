# Pi dropped off Wi-Fi for 4+ h with zero signal — add a log-silence alert + rejoin resilience

Status: ready-for-agent for fix 1's delivery channel (ntfy contact point,
decided 2026-08-01); fixes 2 and 3 (Wi-Fi rejoin resilience) DEFERRED —
mazda changed the network config after the incident, so wait and see whether
it recurs before building a watchdog. The log-silence alert is now the
detector for that recurrence.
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
