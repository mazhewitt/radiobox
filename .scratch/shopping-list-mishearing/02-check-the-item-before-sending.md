# Check a shopping item before it is sent to the family group; ask again when it looks misheard

Status: ready-for-human (two decisions for Maz below; the rest is specified)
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
