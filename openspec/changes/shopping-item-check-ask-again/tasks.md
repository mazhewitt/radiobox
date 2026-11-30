## A. Building blocks (no behaviour change)

No spec deltas in this group: nothing calls the new code yet, so no spec'd behaviour changes.

- [x] A.1 Kev item question `KevRanker::real_item_p` in `radiobox-voice/src/kev.rs`, tested against an in-process stub (request bytes, p(real item), non-2xx / malformed / timeout are errors)
- [x] A.2 Settings `RADIOBOX_SHOPPING_ITEM_CHECK` (default off) and `RADIOBOX_SHOPPING_ITEM_HOLD_BELOW` (default 0.5) in `SubsystemConfig`, rendered by `orchestrator.env.j2` from `group_vars/all.yml`
- [x] A.3 `skills/shopping_item_check.rs`: `normalise`, the never-list, the known-items store (seed `shopping_known_items.txt` + state file), `check` in the order known → never → Kev → unavailable
- [ ] A.4 Decide where the known-items state file lives on the box (no existing orchestrator-writable persisted directory fits; see the unit A report)

## B. Wiring

- [ ] B.1 Spec deltas: `shopping-list-write` (check, ask again, no-answer send), `continued-conversation` if the new window kind needs one
- [ ] B.2 Check spoken adds on the regex and scoped-LLM paths of the shopping skill when the setting is on; typed and `/mcp/tools` adds unchecked
- [ ] B.3 Held item: ask, open the 10 s window; the reply path (stop / dismissal pre-checks, shopping regex or "add <reply> to the shopping list", checked again without asking)
- [ ] B.4 No-answer send ("<item>?" for `kev_held`, nothing for `never`); a new spoken shopping add cancels it
- [ ] B.5 Grow the known items after `kev_ok` sends and second-attempt sends; never after a question-mark send
- [ ] B.6 Turn log fields `item_check`, `item_p`, `item_attempt`, `item_sent_unconfirmed`

## C. Deploy and live check

- [ ] C.1 Deploy with the check off; confirm the env renders both settings
- [ ] C.2 Turn the check on for the Pi; live check a known item, a mishearing, a reply and a no-answer
- [ ] C.3 Archive the change
