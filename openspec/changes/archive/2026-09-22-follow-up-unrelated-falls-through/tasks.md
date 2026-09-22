## 1. Implementation

- [x] 1.1 Map `FollowUpDecision::Unrelated` to `FollowUpAction::RunCommand` in `follow_up::classify`, leaving every other `Discard` source untouched
- [x] 1.2 Update the `follow_up` module doc (the class list) and the `Discard` variant doc
- [x] 1.3 Record the decider's raw verdict on the receive span as `follow_up_decider`

## 2. Tests

- [x] 2.1 Unit: `classify` on `Unrelated` yields `RunCommand` with the raw utterance
- [x] 2.2 Flip the tests that pinned the terminal discard, naming the reason
- [x] 2.3 Keep the cross-talk tests green THROUGH the command-arm guardrail
- [x] 2.4 Integration at `/listen`: an `unrelated` verdict on a routable command runs it and closes the window; an unroutable one is discarded with the window left open
