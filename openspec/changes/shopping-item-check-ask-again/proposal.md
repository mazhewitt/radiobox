## Why

Spoken shopping adds are sent to the family WhatsApp group exactly as the recogniser heard them, so mishearings ("weeknd", "boxes to the show.", "me") land on the list and nobody can tell what was meant (.scratch/shopping-list-mishearing/01, 02). Checking the item first and asking again when it looks wrong catches most of them for one extra question.

## What Changes

- Behind `RADIOBOX_SHOPPING_ITEM_CHECK` (`off` / `on`, default `off`; with it off, behaviour is unchanged), a spoken shopping item is checked in order: known items → never-list → Kev's "real item or mishearing?" question (`RADIOBOX_SHOPPING_ITEM_HOLD_BELOW`, default 0.5) → Kev unavailable sends as today.
- A held item is not sent; the box says "I heard '<item>'. What should I add?" and opens a 10 s follow-up window. The reply is checked again and never asks twice.
- Nobody answers: a Kev-held item is sent as "<item>?"; a never-list item is not sent.
- Known items: a compiled-in seed plus a state file on the box that grows with confirmed items.
- Typed (WhatsApp control group) and direct `/mcp/tools/add_to_shopping_list` adds are not checked.
- Turn log: `item_check`, `item_p`, `item_attempt`, `item_sent_unconfirmed`.

## Capabilities

### Modified Capabilities
- `shopping-list-write`: the check, the ask-again window, the no-answer send (deltas in unit B).
- `continued-conversation`: the new `ShoppingItem` window — its reply bypasses the decider and the picker, stop and dismissal still close it, it takes a late reply for a short grace, and it is exempt from the one-hop cap (unit B).

## Impact

`crates/radiobox-voice/src/kev.rs` (a second Kev question beside the ranker's); `crates/radiobox-orchestrator/src/skills/shopping_item_check.rs` (new), the shopping skill and the follow-up window (unit B); `config/subsystems.rs` (two settings); `deploy/ansible` orchestrator env template and `group_vars/all.yml`. No resolver contract change.
