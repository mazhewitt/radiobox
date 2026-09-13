# BBC has blacklisted NordVPN's UK exit pool — all BBC audio is dead

Status: done — resolved 2026-08-09 (Nord renumbered the dedicated IP, `84.233.178.21` → `89.18.217.81`, see `04`); re-checked 2026-09-13: resolver `/health` reports `connected:true, detected_country:"GB"`. Kept as the incident record; the directory stays open for `02` (alerting) and `03` (degraded-mode follow-ons).
Reported: 2026-08-06
Reporter: mazda (reported as "can't play radio 4 on the pi"; diagnosed same day)

## What

Every BBC turn on the Pi fails. The voice pipeline is healthy end-to-end — wake,
ASR, routing and kind selection are all correct — and the turn dies at the
resolver:

```
wake detected     confidence=0.961                        ok
voice.asr         "play radio 4"            903 ms        ok
router            skill="bbc"                             ok
resolver.tier1    skip  live_radio                        ok (correct)
resolver.tier2    skip  vpn_unavailable                   <-- fails here
resolver.tier3    skip  live_radio_no_tier3               ok (correct)
                  -> HTTP 422 tier_exhausted -> spoken error
```

Spotify is unaffected: librespot runs outside the tunnel.

## Root cause

Not an outage, not credentials, not the pinned server. **The BBC has stopped
scoring NordVPN's UK exit addresses as UK IPs.**

`resolver/src/vpn.ts:62` derives `connected` from BBC's own
`X-Ip_is_uk_combined`, not from geolocation. The two now disagree:

```
GET https://www.bbc.co.uk/userinfo   (through the tunnel)
{"X-Country": "gb", "X-Ip_is_uk_combined": "no", "X-Ip_is_advertise_combined": "no"}

resolver /health -> {"vpn":{"connected":false,"detected_country":"GB"}}
```

The exit IP is genuinely in the UK and the tunnel is genuinely up. BBC simply
classifies the address as datacentre/VPN.

### It is the whole pool, not one server

14 NordVPN UK servers were probed through a throwaway gluetun container on the
Pi, covering 8 distinct exit ranges. **Every one returned
`X-Ip_is_uk_combined: "no"`:**

| exit range | servers probed |
|---|---|
| 84.233.178.x (CDNEXT Manchester — the pinned one) | uk2961 (prod) |
| 185.137.36.x | uk2293 |
| 188.241.144.x | uk2248 |
| 185.216.146.x | uk2033 |
| 193.160.246.x | uk2887 |
| 193.160.245.x | uk1915, uk1921 |
| 91.196.222.x | uk1784, uk1806, uk1878 |
| 194.88.100.x | uk765, uk812, uk873, uk886, uk888 |

Note how many distinct entry hostnames share a handful of exit ranges — Nord's
UK exit pool is small, so the 8 ranges above are a large fraction of it.

### It happened today, with no change on our side

```
08-06 05:24:33  resolver.tier2 win
08-06 08:56:20  resolver.tier2 win        <-- last working BBC playback
08-06 16:21:53  vpn_unavailable
08-06 16:22:02  vpn_unavailable
```

gluetun had been up 33 hours with no reconnect in its journal across that
boundary — same tunnel, same exit IP `84.233.178.21`. Nothing was deployed. BBC
re-scored the address between 08:56 and 16:21. This is the first
`vpn_unavailable` in 7 days of Loki history.

## Why the obvious fix does not work

Swapping `gluetun_openvpn_config_filename`
(`deploy/ansible/inventory/group_vars/pi.yml:85`) to a different UK server was
the first thing tried, and the probe table above is the result: **there is no
NordVPN UK server left to swap to.** Do not ship a server swap; it will look
like a fix and change nothing.

The single-pinned-server design is still a real weakness (one `.ovpn` ships to
the Pi, no failover), but it is *not* the cause here and fixing it alone would
not restore BBC audio.

## The Dedicated IP is already in use — and it is the blocked address

Checked 2026-08-06 against Nord's API using the `nordvpn_access_token` already
in `deploy/ansible/inventory/group_vars/pi.sops.yml`. **The box is already
configured to use the account's Dedicated IP; there is nothing to switch on.**

```
GET /v1/users/services            -> dedicated_ip, expires 2028-05-05
   details.servers[0].id          -> 1006844
server 1006844                    -> uk2961.nordvpn.com, station 84.233.178.20,
                                     groups: ["Dedicated IP", "Europe"], Manchester
gluetun_openvpn_config_filename   -> uk2961.nordvpn.com.tcp.ovpn   <-- same server
OPENVPN_USER on the Pi == SOPS == /v1/users/services/credentials   <-- same creds
prod exit IP                      -> 84.233.178.21
```

**RESOLVED 2026-08-09 — Nord renumbered the dedicated IP.** The DIP is now
`89.18.217.81`, still on UK #2961 (Manchester), confirmed on the Nord account
dashboard. Nothing changed on our side: the ovpn config still points at
`remote 84.233.178.20:443` (the server entry point, not the exit), and no
credentials or server selection were touched. BBC scores the new address as
UK-eligible (`X-Ip_is_uk_combined: "yes"`, verified from the Pi), so live UK
content works again.

Two things this establishes for next time:
- **The remedy is a renumber, not a server swap.** The 14-server probe below
  proved swapping servers does nothing, because the block follows the address.
  Asking Nord to reassign the DIP is the lever that actually worked.
- **`84.233.178.21` is stale everywhere it appears below.** It was the DIP at
  the time of the incident; it is not ours any more. Read the rest of this file
  as a record of the incident, not as current fact.

The ticket asking Nord to confirm whether reassignment is their standard remedy
is still open (#21532661).

So the exit IP that BBC was refusing **was** the dedicated IP. A dedicated address
does not help here because BBC blacklists by hosting range/ASN (CDNEXT
Manchester), not by observed sharing — being the only user of the address is
irrelevant if the whole netblock is flagged.

Corollary worth keeping: probing five other UK Dedicated-IP servers
(uk1708/uk2781/uk2805/uk2913/uk2943, covering 138.199, 149.40, 185.81, 84.20,
86.54) returned `AUTH_FAILED` on every one. DIP servers are access-controlled
per assignment, so **the other DIP ranges cannot be tested without owning a DIP
there** — their status vs BBC is unknown, not "fine".

## The actual decision needed (human)

The household connection is in Switzerland — `X-Country: "ch"` from home
broadband — so the VPN is load-bearing, not optional. BBC audio cannot work
without a UK IP that BBC scores as UK. Options, none of which an agent can
action:

1. **Ask Nord support to relocate the Dedicated IP** to another UK range (there
   are 10 distinct UK DIP netblocks: 84.20, 84.233, 86.54, 93.114, 138.199,
   149.40, 185.59, 185.81, 188.212, 195.206). Cheapest and least disruptive —
   no new subscription, and the deploy change is a one-line
   `gluetun_openvpn_config_filename` swap plus the new `.ovpn`. **But it is a
   gamble**: the target range cannot be probed beforehand (see above), and if
   BBC acted at Nord's ASN level rather than per-range, a move buys nothing.
2. **Switch VPN provider** to one whose UK ranges BBC still accepts. Needs a
   probe before subscribing — this is a moving target and providers' marketing
   claims should not be trusted.
3. **A UK residential endpoint** — WireGuard back to a UK friend/family
   broadband line, or a residential-IP service. Most robust against BBC
   blacklisting because the IP genuinely is residential; highest setup cost and
   depends on someone else's uptime.
4. **Wait it out** — Nord rotates IPs and BBC blocks lapse. Free, but leaves the
   box broken for an unknown period and gives no guarantee.

Order of attack: try 1 first (a support ticket costs nothing and the rollback is
trivial), fall back to 3 if BBC has acted ASN-wide.

**Independent of all four**, `03-degraded-mode-global-content.md` restores live
radio (including Radio 4) and all podcasts with no UK IP at all, by switching to
BBC's WW feed when readiness fails. It needs no purchase and no third party, so
it is the only option that does not depend on someone else saying yes — but it
cannot serve on-demand programmes, so it complements a working VPN rather than
replacing one.

Whichever is chosen, the acceptance test is the same and takes seconds:
`X-Ip_is_uk_combined` must come back `"yes"` through the tunnel.

## How to file the Nord ticket

**Channels** (no phone support): 24/7 **live chat** — "Chat with support" at the
bottom of any article on <https://support.nordvpn.com/hc/en-us>, fastest route;
**email form** at <https://support.nordvpn.com/hc/en-us/requests/new> or
`support@nordvpn.com`, ~24 h turnaround. Use the account email
`mazda@aduki.co.uk` so they can find the subscription.

**One-shot constraint — matters more than the channel.** Nord's own dedicated-IP
article states the location may be changed **"once per subscription"**. So a
relocation is a single, non-repeatable move; there is no iterating through UK
ranges until one passes BBC. Combined with the fact that other UK DIP ranges
cannot be probed beforehand (AUTH_FAILED — see above), a blind relocation risks
burning the one change for nothing.

Two things to do about that, both in the opening message:

1. Frame it first as a **blacklist replacement**, not a location change — the IP
   is unusable for its purchase purpose. A replacement may not consume the
   one-per-subscription location change; ask them to confirm explicitly whether
   it does before they action anything.
2. Ask them to **tell you the candidate IP or netblock before committing**, so
   it can be checked against BBC first. Nord has no documented blacklist policy,
   so this has to be asked for rather than assumed.

### Draft opening message

> My dedicated IP has been blocked by the BBC and is no longer usable for the
> purpose I bought it for. I'd like a replacement IP in a different UK range.
>
> Account: mazda@aduki.co.uk
> Dedicated IP server: uk2961.nordvpn.com (Manchester), exit IP 84.233.178.21
>
> The IP still geolocates to the UK, but the BBC no longer classifies it as a UK
> address. Their own endpoint, https://www.bbc.co.uk/userinfo, returns through
> the tunnel:
>
>     {"X-Country": "gb", "X-Ip_is_uk_combined": "no"}
>
> `X-Ip_is_uk_combined` is the field BBC's own site uses to decide whether to
> serve UK content, so this is BBC classifying the address as datacentre/VPN
> rather than a geolocation error. It returned "yes" until around 09:00 UTC on
> 6 August 2026 and has returned "no" since, with no change or reconnection at
> my end — the tunnel had been up 33 hours continuously across that change.
>
> I've also confirmed this is not specific to my server: 14 of your UK servers
> across 8 different exit ranges all return "no" from the same test.
>
> Two questions before anything is changed:
>
> 1. Does a blacklist replacement count as the one-per-subscription dedicated IP
>    location change, or is it handled separately?
> 2. Can you tell me the candidate IP or netblock before making the change, so I
>    can verify it against the BBC first? I only get one location change, so I'd
>    rather not spend it on a range that's also blocked.

**If they refuse or the replacement is also blocked**, that is the signal BBC
acted at Nord's ASN level, and option 3 (UK residential endpoint) becomes the
route — plus `03-degraded-mode-global-content.md`, which restores live radio and
podcasts regardless of what Nord says.

## Reusable probe harness

The throwaway-container probe used to produce the table above is worth keeping
if this recurs. It runs a second gluetun on the Pi with a candidate `.ovpn`,
checks BBC through it, and tears it down without touching prod:

```sh
# per candidate: download config, run isolated gluetun, probe, destroy
curl -sSf -o "$WORK/${host}.nordvpn.com.tcp.ovpn" \
  "https://downloads.nordcdn.com/configs/files/ovpn_tcp/servers/${host}.nordvpn.com.tcp.ovpn"
podman run -d --rm --name gluetun-probe --cap-add NET_ADMIN --device /dev/net/tun \
  -e VPN_SERVICE_PROVIDER=custom -e VPN_TYPE=openvpn \
  -e OPENVPN_CUSTOM_CONFIG="/gluetun/openvpn/${host}.nordvpn.com.tcp.ovpn" \
  -e OPENVPN_USER="$OPENVPN_USER" -e OPENVPN_PASSWORD="$OPENVPN_PASSWORD" \
  -e FIREWALL=off -e HEALTH_SERVER_ADDRESS=127.0.0.1:9998 \
  -e HTTP_CONTROL_SERVER_ADDRESS=127.0.0.1:8001 \
  -v "$WORK:/gluetun/openvpn:ro,Z" localhost/radiobox-gluetun:v3.41.1
# wait for "Initialization Sequence Completed", then:
podman exec gluetun-probe wget -qO- https://www.bbc.co.uk/userinfo
```

Two gotchas that cost time:

- **`curl` inside `radiobox-resolver` is broken** —
  `error setting certificate file: /etc/ssl/certs/ca-certificates.crt`. Probe
  with `podman exec radiobox-resolver node -e 'fetch(...)'` instead. The gluetun
  image's `wget` is fine.
- **Nord throttles rapid reconnects.** Probing back-to-back produces spurious
  `AUTH_FAILED` that looks like a lapsed subscription but is not. Pace candidates
  ~45 s apart, and confirm against prod gluetun still being connected before
  believing an auth error.

## Where it lives

- `resolver/src/vpn.ts` — the readiness probe; `connected` comes from
  `X-Ip_is_uk_combined`
- `resolver/src/resolver/cascade.ts:49` — the tier-2 gate that skips on it
- `deploy/ansible/inventory/group_vars/pi.yml:85` — the pinned server filename
- `deploy/ansible/roles/env_rendering/files/*.ovpn` — the single shipped config

## Related

- `02-vpn-block-invisible.md` — this failed silently for hours; gluetun reported
  `healthy` throughout
- Prior VPN incident (2026-07-31) was `AUTH_FAILED` from a lapsed
  Revolut-billed subscription — a *different* failure mode with the same
  symptom. Distinguishing tell: `connected:false` + `detected_country:"GB"`
  means blacklisting; no tunnel at all means auth/billing.
