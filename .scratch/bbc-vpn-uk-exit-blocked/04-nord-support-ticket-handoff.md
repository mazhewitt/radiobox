# Hand-off: NordVPN support ticket #21532661

Status: done — the drafted reply was **sent** 2026-08-09 07:08 UTC (Gmail thread `19fe55733566ada2`) and Nord closed the ticket the same evening ("Tell us how we're doing" survey, 20:01 UTC). Nothing outstanding; kept as the hand-off record. Checked 2026-09-13.
Written: 2026-08-09
For: whoever handles this mailbox next (human or assistant). **Assumes no prior
knowledge of the Radiobox project.** Everything needed is in this file.

---

## The one-paragraph version

Mazda owns a NordVPN **Dedicated IP**. On 2026-08-06 the BBC stopped treating it
as a UK address, which broke BBC audio on a home device that streams through the
VPN. A support ticket was raised asking Nord to reassign the address. Before Nord
did anything useful, **the problem fixed itself: Nord renumbered the dedicated IP**
(`84.233.178.21` → `89.18.217.81`). The ticket is still open, Nord's only reply so
far is a generic troubleshooting template, and there is a drafted reply that
reports the resolution and asks one question. Send it, then let the ticket close.

---

## Key facts

| | |
|---|---|
| Ticket | **#21532661** — "Dedicated NordVPN IP addresses" |
| Support address | `support@nordvpn.zendesk.com` |
| Nord agent | Harrison Lowe, replied 2026-08-08 22:49 GMT+3 |
| Nord account | `mazda@aduki.co.uk` |
| Dedicated IP **now** | **`89.18.217.81`** |
| Dedicated IP **during the incident** | `84.233.178.21` (stale — no longer ours) |
| Server (unchanged throughout) | United Kingdom **#2961**, Manchester (`uk2961.nordvpn.com`) |
| DIP subscription renews | 2028-05-05 |
| Incident date | 2026-08-06, block appeared between 08:56 and 16:21 |
| Resolved | Confirmed 2026-08-09 via the Nord account dashboard |

---

## What actually happened

**This was never a connection failure.** That distinction is the single most
important thing in this file, because Nord's first-line support will assume it
was, and every question in their template is aimed at the wrong problem.

The VPN tunnel authenticated normally and stayed up the whole time. Traffic was
exiting in the UK, and the IP still *geolocated* to the UK. What changed is that
the **BBC re-scored the address** as a VPN/datacentre address rather than a
residential one, and refused UK-only content on that basis.

The BBC exposes its own verdict at `https://www.bbc.co.uk/userinfo`. Fetched
through the tunnel it returns a field `X-Ip_is_uk_combined`:

- During the incident: `{"X-Country": "gb", "X-Ip_is_uk_combined": "no"}`
- Now: `{"X-Country": "gb", "X-Ip_is_uk_combined": "yes"}`

Note `X-Country` says `gb` in **both**. Geolocation was never the problem. Only
the BBC's own combined score changed. If anyone tries to diagnose this with a
geolocation lookup, they will conclude everything is fine and be wrong.

**Swapping servers does not help.** 14 different UK servers across 8 separate
exit ranges were tested during the incident and every one was refused. The block
follows the *address*, not the server. This is why the ticket asked for a
reassignment rather than advice about which server to pick.

**The resolution was a renumber, done by Nord.** Mazda changed nothing. The
device's config still points at the same server and was never edited. The Nord
dashboard now shows a different IP against the same Dedicated IP subscription.

One detail that looks like a contradiction but is not: the device's config file
names `84.233.178.20`, which is unchanged. That is the server's **entry point**,
not the exit address. A changed exit IP alongside an unchanged config is exactly
what a renumber looks like. Do not treat it as a misconfiguration.

---

## The drafted reply (unsent, in Gmail drafts)

It does three things:

1. Reports that the problem is resolved and that no further troubleshooting is
   needed.
2. Explains the renumbering, with both IPs and the server, so their records
   match reality.
3. Asks **one** question: *was the reassignment made in response to the report,
   and is reassigning the dedicated IP the standard remedy if the new address
   also gets classified as VPN/datacentre?*

Question 3 is the only reason the ticket is still worth having open. If the
answer is yes, any recurrence becomes "raise a ticket and ask for a reassignment"
instead of another day of diagnosis. That is the entire value of the exchange —
so do not let the ticket be closed without an answer to it, but equally do not
escalate or chase hard if they are vague. It is a nice-to-have.

It also pre-answers their template questions (Linux, no desktop app, home
network, no antivirus/adblocker) purely to avoid another round-trip.

**Before sending, decide about one line:** the draft states the connection is
from a home network in Switzerland. That is true and it heads off a question, but
it volunteers a location. Delete it if that is unwanted.

---

## How to handle Nord's likely replies

| If Nord says… | Do this |
|---|---|
| "Yes, reassignment is the remedy" / any clear answer to the question | Thank them, let it close. **Record the answer** — that is the useful output. |
| Another troubleshooting template (app version, reinstall, try another server) | Do **not** work through it. Reply once: the issue is resolved, this is not the desktop app, and server-swapping was already ruled out. Ask them to answer the one question or close. |
| "Please update the app" / "which app version?" | There is no NordVPN app involved. It is OpenVPN running in a container on Linux. Say so plainly. |
| "Try connecting to a different server" | Already tested: 14 servers, 8 exit ranges, all refused. The block follows the address. |
| Asks for account verification | Fine to confirm account email and the ticket ID. **Never send service credentials** — see the warning below. |
| Nothing / it auto-closes | Acceptable. The problem is solved; only the nice-to-have answer is lost. |

### Do not send credentials

Nord's OpenVPN **service credentials** (a username/password pair distinct from
the account login) are stored encrypted and are what the device uses to connect.
There is no legitimate support reason to email them. If anyone asks for them,
treat it as a red flag and check with Mazda first. Account-level verification
(email address, ticket ID, plan) is normal and fine.

---

## If this happens again

Symptoms would be BBC audio failing or behaving oddly while other services are
fine. The diagnosis is a one-liner: fetch `https://www.bbc.co.uk/userinfo`
through the tunnel and look at `X-Ip_is_uk_combined`. `"no"` means the address
has been blocked again.

The remedy, on this evidence, is to ask Nord to reassign the dedicated IP.
Do not spend time on server swaps or app troubleshooting.

**Important caveat about detection.** Since 2026-08-08 the device no longer fails
loudly when this happens — it silently falls back to BBC's international feed and
keeps playing. That means **a recurrence will probably not be noticed from the
outside**, and nobody will report "BBC is broken" the way they did on 2026-08-06.
The monitoring that would catch it silently is not built yet. So if Mazda ever
mentions BBC content sounding wrong, or the wrong programme playing, treat a
re-block as a live suspect even though nothing appears broken.

---

## Related, for anyone with repo access

- `01-nord-uk-pool-blacklisted.md` — the full incident record, the 14-server
  probe, and the original ticket text. Its older sections still name
  `84.233.178.21`; it is annotated as stale at the top.
- `02-vpn-block-invisible.md` — the unbuilt alerting that would make a
  recurrence visible.
- `03-degraded-mode-global-content.md` — why a block no longer causes an
  outage, and therefore why it is now silent.
