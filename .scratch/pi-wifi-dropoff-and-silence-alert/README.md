# Pi dropped off Wi-Fi for 4+ h with zero signal — add a log-silence alert + rejoin resilience

Status: code landed 2026-11-12, NAS import + phone fire drill outstanding — was: ready-for-agent (refined 2026-11-11, Maz — **self-hosted ntfy on the NAS, LAN-only**;
see "## Refined 2026-11-11" at the bottom, which supersedes the Blocker section) — was:
needs-info (downgraded 2026-08-03 from ready-for-agent: channel decided, mechanism not).
Fixes 2 and 3 (Wi-Fi rejoin resilience) remain DEFERRED — wait and see whether
the drop recurs; the log-silence alert is the detector for that.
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

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decision

**ntfy, self-hosted on the NAS, reachable only on the LAN.** No port forward and no ntfy.sh.
Reasons, from Maz's answers:

- The only subscriber is Maz's **Android** phone. Android's ntfy app holds its own connection
  to the server, so a self-hosted server does not need ntfy.sh (iOS would have needed
  `upstream-base-url`, which brings the ntfy.sh dependency back).
- The phone is on **WireGuard to the LAN**, so "alerts while away from home" needs no exposure.
- Self-hosting gives real auth (deny-all default, a publish-only token for Grafana, a
  read-only user for the phone), and alert text never leaves the house.
- **NAS down** is covered outside this stack: Maz gets Synology's own email alerts.

### Scope (loop-able)

1. **ntfy service** in `deploy/nas/loki-grafana/compose.yml`: official `binwiederhier/ntfy`
   image, **pinned tag** (current stable at implementation time, like the other services), config
   in a new `deploy/nas/loki-grafana/ntfy/server.yml` mounted read-only. Host port **3300**
   (same 3xxx family as Grafana 3000, Loki 3100, wake-clips 3200). `restart: unless-stopped`,
   healthcheck on `/v1/health`. Config: `base-url: http://192.168.1.9:3300`,
   `auth-default-access: deny-all`, an auth DB and a message cache (both on a named volume, so a
   phone that reconnects after a tunnel drop still receives what it missed). No
   `upstream-base-url`.
2. **Users and tokens.** One topic, `radiobox-alerts`. A Grafana publisher (write-only on that
   topic) and a phone subscriber (read-only). If the pinned ntfy version supports declarative
   users/ACLs/tokens in `server.yml`, use that, with the secrets coming from the project `.env`
   (the same mechanism as `GRAFANA_ADMIN_PASSWORD`; nothing secret is committed). If it does not,
   document the one-time `ntfy user` / `ntfy access` / `ntfy token` commands in the stack
   README as a human import step. Check the docs for the pinned version; don't assume either.
3. **Grafana contact point + notification policy**, provisioned beside the rules in
   `grafana/provisioning/alerting/`: a webhook contact point to `http://ntfy/radiobox-alerts`
   over the compose network (service name, not the LAN IP), bearer token from the env, and a
   default notification policy routing to it, with resolved notifications on. Every rule in
   the five existing files (`pi-log-silence`, `ranker-probe-degraded`, `rank-fallback`,
   `vpn-geo-blocked`, `nas-archive-freshness`) is delivered through the default policy, with no per-rule
   wiring. **Message shape:** the notification on the phone must show the rule title and summary,
   not a raw JSON blob. Use whichever the pinned versions support (an ntfy Grafana template, or a
   custom webhook payload or title/message in Grafana 11.5), checked against their docs.
4. **Drop the `ollama.reachable=false` companion rule** (studio-ollama-serve-wedge follow-up 1).
   `ranker-probe-degraded.yml` (shipped 2026-09-20) already fires within ~15 min of the Studio
   Ollama not answering, which is the wedge's symptom. Record that on
   `studio-ollama-serve-wedge` instead of adding a second rule.
5. **Update stale comments.** `pi-log-silence.yml` (and any sibling) says "no contact point is
   configured in this stack"; make it name the ntfy contact point. Update the stack README's
   LAN-only/no-auth posture section for the new service.
6. **Test** (in `make test-local`): parse every YAML file under
   `deploy/nas/loki-grafana/grafana/provisioning/` and `compose.yml`. Assert that the default
   policy's receiver names a provisioned contact point, that the contact point targets the
   compose ntfy service, and that the ntfy image tag is pinned. Mutation-check it: a broken
   receiver name must red it. That closes the "a broken contact point fails silently" gap
   noted in the Blocker.
7. **`deploy/nas/deploy-loki-grafana.sh --check`**: also probe `http://192.168.1.9:3300/v1/health`.
   The script never edits `compose.yml` or creates services, so leave the first import to the
   human steps below.

### Human steps (after the loop lands it; out of scope for the agent)

- Container Manager: update the project with the new `compose.yml` and add the token/password
  vars to the project `.env`; create the users/tokens if not declarative.
- Phone: Android "Always-on VPN" on the WireGuard profile; the NAS IP is in its allowed IPs;
  open `http://192.168.1.9:3300/v1/health` on the phone over WireGuard (memory: the laptop
  can't reach NAS :3100, so a UniFi rule may block :3300 too); install ntfy, subscribe to
  `radiobox-alerts` with the read-only user, and allow it to ignore battery optimisation.
- **Fire drill:** Grafana's contact-point "Test" button arrives on the phone off home Wi-Fi
  (on mobile data via WireGuard). Then one real rule: either the ranker-probe drill from
  `inference-liveness-probes/01` (stop the Studio Ollama ≥20 min: fires and clears) or the
  `nas-archive-freshness-alert/01` drill. Then close this issue's fix 1.

### Acceptance

- `make test-local` green with the new provisioning test, and the test reds on a mutated receiver.
- After the human import: a firing rule and its resolution both arrive on the phone as readable
  text, away from home. Publishing to the topic without the Grafana token is refused.

### Known gaps (not this issue)

- Synology's built-in email alerts are sent **by the NAS**, so a NAS that is powered off or
  hung can't send them. Only Synology's cloud monitoring (Active Insight) catches an offline
  NAS. Worth confirming which one is set up.
- Grafana or ntfy dying while the NAS stays up is not alerted by anything. Cheap later fix:
  Synology Container Manager notifications, or an external dead-man heartbeat.
- The phone loses alerts while WireGuard is down; the ntfy message cache only replays what
  arrived while it was away, not alerts Grafana failed to send.

**2026-11-12 — scratch-loop (opus-implementer + adversarial-critic): ntfy + Grafana contact point landed.**
Self-hosted ntfy service, server.yml, ntfy contact point and default policy, comment updates and the
provisioning test (`deploy/_lib/tests/test_ntfy_contact_point_provisioned.py`) are in. Critic finding fixed:
the ntfy pin moved from v2.14.0 to v2.37.2 (current stable) everywhere (compose, server.yml, contact-point
comment, README incl. the `user hash` command). Checked against v2.37.2 source (read-only): declarative
auth-users/access/tokens, auth-file, cache-file, auth-default-access, base-url, upstream-base-url unchanged;
the Grafana template still renders title/message for firing and resolved; tokens are `tk_` + 29 chars;
`ntfy user hash` exists; alpine image so the wget healthcheck works. README now says to mint the token with
`ntfy:v2.37.2 token generate`. Added `test_ntfy_tag_is_the_same_everywhere_in_the_stack` (mutation: v2.14.0 in
the README hash line reds it). 1 mutation, all red. Gate: `make test-local` exit 0. No deploys, no NAS contact.
Outstanding (human): the "Human steps" and fire drill above. Nothing deferred by the agent.
