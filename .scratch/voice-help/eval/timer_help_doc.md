# Timers — authored help topic (spike draft, 2026-07-22)

Authored against the CURRENT voice surface (multi-timer intent surface,
`.scratch/timer-improvements/05`, has NOT landed — no labels/selectors by
voice yet). Every quoted phrasing below must parse via the aggregator to
the tool named in brackets — the closed-loop test enforces this.

## basics

You can set a kitchen timer by saying 'set a timer for ten minutes'
[start_timer] or 'set a half hour timer' [start_timer]. I'll play a chime
when it finishes.

## multiple

You can run more than one timer at the same time — just ask again while
one is running: 'set a new timer for five minutes' [start_timer].
Naming timers by voice isn't supported yet.

## manage

Say 'add five minutes to the timer' [extend_timer] to give it more time,
'pause the timer' [pause_timer] or 'resume the timer' [resume_timer] to
hold it, and 'cancel the timer' [cancel_timer] to stop it. Ask 'how much
time is left' [query_timer] to check on it.

(Authoring note, found by the closed-loop check: 'set another timer for
five minutes' and 'set another five minute timer' mis-parse to
extend_timer, and 'set a second timer for five minutes' gets no tool call
— do NOT teach those until `.scratch/timer-improvements/05` lands.)
