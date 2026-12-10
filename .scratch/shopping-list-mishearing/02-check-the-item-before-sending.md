# Check a shopping item before it is sent to the family group; ask again when it looks misheard

Status: deployed and on since 2026-11-30; the "um..." fix (6055a281) is on the Pi since 2026-12-10. Spoken check of a doubtful item owed (needs WhatsApp re-paired first)
Priority: high
Reported: 2026-11-29
Reporter: mazda ("issues with … understanding things onto the shopping list"); evidence pull, Kev probe and write-up by claude
Related: `01-asr-prompt-has-no-shopping-or-skip-example.md` (fewer mishearings at the source), spec `openspec/specs/shopping-list-write`, OpenSpec change `kev-ranker` (the Kev client and bands)

## The problem

Whatever the recogniser writes between "add" and "to the shopping list" is sent
(`skills/shopping_list.rs:51-56`; the only check is "at least 2 characters",
`whatsapp.rs:231-273`). So "that", "me", "lots" and "chenith" all went to the family
group. The box then says "added chenith", the speaker tries again, and the wrong item
stays in the group: 6 sessions in 90 days ended with both. The family asks in the group
what "night trail gloves" and "vsco's cloth" are. Counts and every turn:
`01` and `probe/shopping_turns_table.md`.

## What was measured (2026-11-29, Kev-4B on the Studio, zero-shot)

One question per item: *The speech recogniser heard "add X to the shopping list". Is
the item a real thing a household would buy, or a mishearing?* Options: real item /
mishearing. Script: `probe/kev_item_plausibility.py`. Items: all 79 distinct items
judged plausible, the 13 clearly misheard, the 6 probably misheard.

| Hold the item when p(real item) is below | Good items held (of 79) | Clearly misheard caught (of 13) | Probably misheard caught (of 6) |
|---|---|---|---|
| 0.4 | 1 | 9 | 2 |
| **0.5** | **1** | **12** | **4** |
| 0.6 | 6 | 12 | 4 |

- The one good item held at 0.5 is "salt" (0.31), which was sent three times, so 3 of
  118 good turns.
- Missed at every threshold: "large night trail gloves" (0.86), "tim tomatoes" (0.87),
  "marcy rice" (0.84). They read like real products.
- About 60 ms a call.
- The threshold was read off the same items it is scored on, and the set is small.
  Treat 12 of 13 as an upper bound until it is checked on items it has not seen.
- Kev **cannot repair** an item. Asked which of the family's usual items "chenith" was
  (cheddar among the options), it answered none at 0.59. It can only say "this looks
  wrong".

## Where this sits (added 2026-11-29)

Maz asked for the item to be "re-examined for an item that you might buy". Three ways
were tried; the result is an order of steps:

1. **Listen again** with a shopping prompt (`03`). This is the step that actually
   recovers the item: 92 → 99 of 106 labelled clips.
2. **This check**, on whatever item step 1 leaves. It cannot recover an item, but it
   stops most of what is still wrong from reaching the group. Of the six items still
   wrong after step 1 in the probe, Kev scores "lots" 0.17, "ivar" 0.32 and "all kid
   food" 0.36, all held at 0.5.
3. **Not** a text rewrite by Gemma: it repaired 1 of 14 and changed 8 of 79 good
   items (`03` has the table).

## Proposed behaviour

1. **Known items go straight through.** An item the household has had on the list
   before is sent as today, with no model call. This is what stops "salt" being
   questioned. The list of known items starts from the items the box itself has sent
   (they are in the logs; seed a file from the 79 good ones) and grows with each item
   that is sent and not retried within two minutes.
2. **Never-items are held without a model.** Pronouns and fillers ("that", "it", "me",
   "this", "them", "the", "some", "lots"), a single letter, or an item that still
   contains "shopping list" or "to the show".
3. **Anything else is scored by Kev.** At or above the threshold it is sent. Below, it
   is held.
4. **A held item is not sent.** The box says "I heard 'chenith'. What should I add?"
   and opens a follow-up window. The reply is taken as the item (bare "cheddar" or a
   full "add cheddar to the shopping list" both work) and checked the same way. If the
   second attempt is also held, send it anyway and say "added chenith": the speaker has
   now said it twice, and a brand or foreign word the model does not know must still
   be addable.
5. **If Kev does not answer**, send as today. The gate must never be the reason an
   item is lost.
6. Log on the turn: `item_check` = `known` / `never` / `kev_ok` / `kev_held` /
   `kev_unavailable`, and `item_p`. That is the data for moving the threshold.

## Decisions for Maz

**D1. Ask again, or send with a warning?** Recommended: ask again, as in step 4. The
alternative is to send the item and say "added chenith, say 'no' if that's wrong", then
delete the message on "no". That needs message deletion in the WhatsApp bridge, and the
spec forbids changing posted messages (`shopping-list-write/spec.md:10`). It also still
shows the family the wrong item for a few seconds.

**D2. Where does the list of known items come from?** Recommended: the box's own sent
items only (step 1). The bridge also sees what the family types into the group (about
62 messages in 90 days, including brand names such as the washing powder that nobody
says aloud), and reading those would make the list better. But the orchestrator
deliberately ignores that group today (`whatsapp_inbound.rs:140-157`), and reading it
is a change to what the box does with family messages. Say if you want it.

## Build notes

- The Kev client (`crates/radiobox-voice/src/kev.rs`) hard-codes the BBC question.
  Give it a second question with its own instructions and option keys; do not reuse
  the ranker's bands or env names. New settings: `RADIOBOX_SHOPPING_ITEM_CHECK`
  (`off` / `on`, default `off` until deployed on purpose) and
  `RADIOBOX_SHOPPING_ITEM_HOLD_BELOW` (0.5).
- The ranker liveness probe already covers Kev being up.
- Before wiring it in, check the threshold on items it was not read off: write 100
  plausible items (UK and Swiss supermarket, chemist and DIY, including brand and
  German names) and 40 realistic mishearings of them, score them once with the same
  question, and report the same table. If good items held rises above about 5 in 100,
  come back before building.
- Spec: new scenarios in `shopping-list-write` (known item sent directly; held item
  asks and sends nothing; second attempt sent; Kev down sends). The "speaks the item
  back" scenarios stay.
- Tests: router and skill tests with a Kev stub for each `item_check` value; a
  follow-up test for the ask-again reply; the regex path and the LLM path both go
  through the check.

## Not in this ticket

- Splitting "milk and eggs" into two messages. The spec sends conjunctions as said, and
  the family types multi-item messages themselves. One turn in 90 days asked for
  "separately".
- Deleting or correcting a message already sent (see D1).

## Comments

**2026-11-30 (claude): the "listen again" numbers above did not hold on the prod build.**
"Where this sits" says step 1 recovers the item, 92 → 99 of 106. That was mlx-whisper.
On the whisper.cpp build prod runs it is 94 → 97 (`03`, Comments), and the shopping
prompt turned 6 non-shopping media clips into invented "add butter / eggs / salt" items.
`03` is stopped by its own rule and waits for a decision. Adding shopping sentences to the
main prompt gained 2 of 106 and is not recommended (`01`, Comments). So this check is now
the main remaining lever rather than the second step, and if `03` is ever built, this
check has to run after it: an invented "butter" is a known item and would pass straight
through, which is a reason not to build `03` without a stronger guard.

**2026-11-30 (mazda): D1 decided.** "we should build the ask again - not the guess
version of the shopping list fix." So: ask again; no second listening pass (`03`) and no
text rewrite. D2 was not answered; the build uses the recommended source (the box's own
sent items) unless Maz says otherwise.

**2026-11-30 (claude): the threshold checked on items it was not read off.**
`probe/kev_item_plausibility_unseen.py`: 100 plausible items the box has never sent
(UK and Swiss, with brand and German names) and 40 hand-written mishearings, written
before any was scored. Same question as before.

| Hold when p(real item) is below | Good items held (of 100) | Mishearings caught (of 40) |
|---|---|---|
| 0.3 | 1 | 24 |
| 0.4 | 1 | 29 |
| **0.5** | **4** | **35** |
| 0.6 | 8 | 38 |

- Good items held at 0.5: "zopf" (0.19), "aa batteries" (0.44), "aromat" (0.48),
  "plasters" (0.49). Under the "about 5 in 100" bar set above, so 0.5 stands as the
  starting value. Each is held once only: after its second saying it is sent and
  becomes a known item.
- Missed at 0.5: "cheddah" (0.74), "night real gloves" (0.84), "i live oil", "son
  cream", "sour though". As before, what reads like a product gets through.
- The 40 mishearings are mine and are more obviously garbled than the real ones were
  (the real set: 12 of 13 clear, 4 of 6 probable). Read 35 of 40 as generous.

**2026-11-30 (claude): build notes from reading the follow-up code.**

- The reply to "What should I add?" must not go through the general follow-up path. An
  open prompt's reply goes to the Gemma decider and then the picker
  (`follow_up.rs`, `decide_command_arm`); a bare "cheddar" would not be placed on the
  shopping skill and could be placed on a play skill. The existing `Continuation` kind
  is the model: it skips the decider, joins the reply to a held prefix and routes the
  result as a normal command. A new kind for this question does the same: a reply that
  is already "add X to the shopping list" is used as it is; anything else becomes
  "add <reply> to the shopping list". The stop and dismissal pre-checks still run
  first, so "never mind" and "stop" close the window with nothing sent.
- A turn that arrived through a window never opens another (`ctx.is_follow_up`, as the
  BBC question uses). That gives "the second attempt is sent" without a counter.
- Change to proposed step 4: a never-item ("that", "me", a single letter) is not sent on
  the second attempt either. The box says it did not catch it and adds nothing. The
  "send it anyway" rule exists for brands and foreign words, and those are not pronouns.
- Open choice for Maz: when the box asks and nobody answers before the window closes.
  (a) Send nothing. (b) Send the item as heard with a question mark ("chenith?"), for
  Kev-held items only. In the 90 days about half the wrong items were never corrected by
  the speaker, so under (a) about half the held items would vanish without a trace.
  Recommended: (b).

**2026-11-30 (mazda): no-answer behaviour decided.** "I like the 'Send it as heard with a
question mark ("chenith?")' … version", for Kev-held items only.

## Build spec (2026-11-30, supersedes "Proposed behaviour" where they differ)

Everything is behind `RADIOBOX_SHOPPING_ITEM_CHECK` (`off` / `on`, default `off`). With it
off, behaviour is byte-identical to today.

**Which turns are checked.** Spoken turns only, on both the regex path and the scoped-LLM
path of the shopping skill. Typed turns (WhatsApp control group) and direct
`/mcp/tools/add_to_shopping_list` calls are not checked: the text is exact and there is
nobody to ask.

**The check, in order** (item normalised: trimmed, lower-cased, trailing full stop off):

1. `known`: the item is in the known-items list → send as today.
2. `never`: a pronoun or filler alone ("that", "it", "me", "this", "them", "the", "some",
   "lots"), a single character, or an item containing "shopping list" or "to the show"
   → held.
3. Kev, one `choice` question (wording as in `probe/kev_item_plausibility.py` variant A,
   options "real item" / "mishearing"). p(real item) at or above
   `RADIOBOX_SHOPPING_ITEM_HOLD_BELOW` (default 0.5) → `kev_ok`, send. Below →
   `kev_held`, held.
4. Kev error or timeout → `kev_unavailable`, send as today.

**A held item, first attempt.** Nothing is sent. The box says "I heard '<item>'. What
should I add?" and opens a follow-up window (10 s).

**The reply.** It does not go through the follow-up decider or the picker (see the
build notes above; `Continuation` is the model). After the stop and dismissal
pre-checks: a reply that the shopping regex already claims is used as it is; anything
else becomes "add <reply> to the shopping list". That turn is checked again, with one
difference: it never asks. `known` / `kev_ok` / `kev_held` / `kev_unavailable` → sent,
spoken "added <item>". `never` → not sent, spoken "Sorry, I didn't catch that. Nothing
was added."

**Stop or "never mind" in the window.** Nothing is sent.

**Nobody answers.** When the window closes with no reply taken:
- the held item was `kev_held` → it is sent as "<item>?" (the question mark is the only
  change to the message); nothing is spoken;
- the held item was `never` → nothing is sent.
A new spoken shopping add (with the wake word) arriving before that cancels it: the
speaker has said it again. Any other turn in between does not cancel it.
An orchestrator restart during the window loses the held item (accepted).

**Known items.** Seeded from the 79 good items in `probe/kev_item_plausibility.py`,
compiled in from one file in the repo. Grows in a state file on the box: an item is
added when it is sent after `kev_ok`, or sent on a second attempt. Items sent with a
question mark are not added. No removal in this version.

**Log, on the turn:** `item_check` (`known` / `never` / `kev_ok` / `kev_held` /
`kev_unavailable`), `item_p` when Kev answered, `item_attempt` (1 or 2), and on the
no-answer send `item_sent_unconfirmed=true`.

**Kev client.** A second question beside the ranker's in `crates/radiobox-voice/src/kev.rs`,
with its own instructions and options. It reuses the Kev base URL setting and nothing
else from the ranker (no bands, no ranker env names).

**Spec.** OpenSpec change `shopping-item-check-ask-again`: deltas to
`shopping-list-write` (the scenarios above) and to `continued-conversation` if the new
window kind needs one.

**Units.** A: Kev question, the check module, known-items store, settings (no behaviour
change). B: the skill wiring, the reply path, the no-answer send, spec deltas.

**2026-11-30 (claude): built and landed locally, default off.** Unit A `dd9160b2`, unit B
the commit after it. OpenSpec change `shopping-item-check-ask-again`. `make test-local`
green after each round. An adversarial review ran twice (10 findings, then 3 more, all
fixed and mutation-checked). What it changed from the Build spec above:

- **Open microphone.** During the question the satellite runs no wake-word detection,
  so everything heard arrives as the reply. Rules added: a reply that a skill resolves
  without a model (for example "play radio 4", "stop", "turn off the kitchen lights")
  runs as that command and the held item stays held; a keyword-only match ("… on BBC
  iPlayer …") is not a command; a reply of more than 6 words is not an answer and the
  window keeps listening; "thank you" closes the window without cancelling.
- **Stop.** "Hey Jarvis, stop" said over the question cancels the held item, the same as
  a bare "stop" in the window. Any other turn in between does not.
- **A failed "<item>?" send is spoken** ("I couldn't add chenith. …"), as a normal failed
  add is.
- **Single character.** A first attempt keeps today's "I didn't catch what to add"; on
  the second attempt it gets the "nothing was added" line.
- **Reply just after the 10 s:** the orchestrator accepts a reply for 3 s more, so one
  still being transcribed at the deadline counts.
- **Known items** live in `/var/lib/radiobox/shopping/known-items.txt`, a new bind mount
  (directory created by the env_rendering role before the container restarts).

Known limits, not fixed here:
- After a cut-off sentence joined by the continuation window ("put eggs on the…"), the
  satellite gives the question only what is left of the first 10 s; a proper fix is a
  satellite change.
- The unarchived changes `follow-up-open-prompt-answer` and
  `continuation-window-on-trailing-ellipsis` modify the same `continued-conversation`
  requirements. Archive this change after them and diff `openspec/specs/` afterwards
  (tasks.md C.3).

**To turn it on (Maz):** set `radiobox_shopping_item_check: "on"` for the Pi and deploy.
Then say an item the box will not know and check the turn's `item_check`, `item_p` and
`item_attempt`. Threshold: `radiobox_shopping_item_hold_below` (0.5).

**2026-11-30 (claude): deployed and on.** Maz chose "Switch it on". `group_vars/pi.yml`
sets `radiobox_shopping_item_check: "on"` (`4d66e0c5`). `make update-pi` from the clean
workspace: 0 failed. `make verify-pi`: green on the second run (the first stopped at the
known idle span check, `.scratch/verify-pi-idle-span-check-false-red/01`). On the Pi:
the container has `/var/lib/radiobox/shopping` (writable), `RADIOBOX_SHOPPING_ITEM_CHECK=on`,
hold-below 0.5, backend kev; the Kev item question answered from inside the container
("chenith": p(real item) 0.33, so it would be held). VM gate (`deploy-vm` + `make
test-all`) green twice before the deploy. Not yet seen on a spoken turn: the tools and
`/say` paths are not checked by design, so the live check needs a voice.

**2026-12-10 (claude): first live turns, and a defect.** Pi, 2026-12-09 (times UTC):

| Time | Heard | Check | What happened |
|---|---|---|---|
| 17:51:23 | "add plasters to the shopping list" | `kev_held`, p 0.487, attempt 1 | Asked "I heard 'plasters'. What should I add?" (plasters was one of the four good items the unseen-item check predicted would be held) |
| 17:51:30 | follow-up capture: "um..." | item "um..", `kev_held`, p 0.24, attempt 2 | **Taken as the answer and sent.** The send failed only because WhatsApp was logged out that day (`outcome=whatsapp_unreachable`). With WhatsApp up, "um.." would have gone to the family group. |
| 18:04:19 | "add light olive oil to the shopping list" | `kev_ok`, p 0.69 | Sent; failed, WhatsApp logged out. |

So the check itself works as built (hold, ask, reply path without the decider, second
attempt). The defect is in what counts as an answer:

1. A hesitation or a bare filler is not an item. "um", "uh", "er", "erm", "hmm", "mm",
   "ah", "oh", "eh", and the one-word replies that answer nothing here ("you", "yes",
   "yeah", "okay", "ok", "right", "so", "well", "bye") must leave the window listening,
   like the no-word reply. "you" is also what the recogniser writes for silence.
2. A leading hesitation is dropped: "um, plasters" is the item "plasters".
3. Normalisation strips one trailing full stop only, so "um..." became "um..". Strip
   all trailing dots and the ellipsis character.

Not changed by this: a second saying that Kev still doubts is sent (the brand-name
rule). That rule assumed the reply is the item; the fix above is what makes that true.

Both items of that evening ("plasters", "light olive oil") never reached the group:
WhatsApp had been logged out since 2026-12-09 02:23 UTC (`device_removed`, the phone
side unlinked the box; third time: 2026-08-26, 2026-11-16, 2026-12-09).

### 2026-12-10: the hesitation fix is deployed

- Fix landed as `6055a281`; `make test-local` green; dev VM gate (`deploy-vm` + `test-all`)
  green on `db229332` (the fix plus the 2026-12-04 network renumbering).
- Pi: `make update-pi` from the clean workspace at `db229332`, ok=191 failed=0;
  `make verify-pi` green (only warning: WhatsApp unpaired). Orchestrator image
  `debian-bookworm-db22933`. The Pi's service addresses are unchanged by the deploy
  (speech, Kev and Ollama on 10.83.1.117, logs and wake clips on 10.83.1.9).
- The known-items file on the Pi has 11 learned lines and no "um" entry: the bad send
  of 2026-12-09 failed (WhatsApp was logged out), so nothing was remembered.
- `main` pushed to origin at `db229332`.

Still owed: WhatsApp re-pair (`make pair-whatsapp-pi`, needs the phone), then one spoken
doubtful item, answered once with "um" and once with the item.
