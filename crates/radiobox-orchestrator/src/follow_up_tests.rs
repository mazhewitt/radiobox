//! Tests for `follow_up.rs`, split out of the source file so the 800-line
//! tripwire measures production code. Declared from the parent with
//! `#[path]`, so it stays a child module and `use super::*` reaches the
//! private items under test unchanged.

use super::*;
use radiobox_voice::skill::ClarificationKind;

fn closed(candidates: &[(&str, &str)]) -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::WhichStation,
        candidates: candidates
            .iter()
            .map(|(id, label)| Candidate {
                id: id.to_string(),
                label: label.to_string(),
            })
            .collect(),
        original_query: "the archers omnibus".to_string(),
        prompt_spoken: "which station?".to_string(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

fn open() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::RepeatThat,
        candidates: vec![],
        original_query: "the archers omnibus".to_string(),
        prompt_spoken: "what would you like to play?".to_string(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

// ---- pre-check (3.1) ----

#[test]
fn precheck_stop_before_dismissal() {
    assert_eq!(precheck("stop"), PreCheck::Stop);
    assert_eq!(precheck("Stop."), PreCheck::Stop);
    assert_eq!(precheck("cancel"), PreCheck::Stop);
}

// spec: continued-conversation/an-explicit-dismissal-closes-the-window
#[test]
fn precheck_dismissals() {
    assert_eq!(precheck("nothing"), PreCheck::Dismissal);
    assert_eq!(precheck("not that"), PreCheck::Dismissal);
    assert_eq!(precheck("never mind"), PreCheck::Dismissal);
    // Contraction: interior apostrophe must normalise away so the
    // anchored list matches ("don't worry" → "dont worry").
    assert_eq!(precheck("don't worry"), PreCheck::Dismissal);
    assert_eq!(precheck("Don't worry!"), PreCheck::Dismissal);
}

#[test]
fn precheck_passes_real_replies_through() {
    assert_eq!(precheck("Radio 4"), PreCheck::Continue);
    assert_eq!(
        precheck("play billie eilish on spotify"),
        PreCheck::Continue
    );
    // A command that merely CONTAINS "stop" is not a bare stop.
    assert_eq!(precheck("stop the timer please"), PreCheck::Continue);
}

// ---- classify: stop / dismissal short-circuit ----

#[test]
fn classify_stop_short_circuits_before_decider() {
    let a = classify(
        &closed(&[("radio4", "Radio 4")]),
        "stop",
        PreCheck::Stop,
        Err(DeciderError("decider should not be consulted".into())),
    );
    assert_eq!(a, FollowUpAction::Stop);
}

#[test]
fn classify_dismissal_short_circuits_before_decider() {
    let a = classify(
        &closed(&[("radio4", "Radio 4")]),
        "nothing",
        PreCheck::Dismissal,
        Err(DeciderError("decider should not be consulted".into())),
    );
    assert_eq!(a, FollowUpAction::Dismiss);
}

// ---- classify: dismissal fallback (`on_dismiss`, 4.6) ----

fn with_fallback() -> Clarification {
    let mut c = closed(&[("ep1", "Episode 1")]);
    c.kind = ClarificationKind::PickFrom;
    c.prompt_spoken = "find one you haven't heard?".to_string();
    c.on_dismiss = Some(DismissFallback::RunCandidate {
        candidate: Candidate {
            id: "latest".into(),
            label: "Latest episode".into(),
        },
    });
    c
}

fn yes_no_offer() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::PickFrom,
        candidates: vec![Candidate {
            id: "episode-b006qshd-m001".to_string(),
            label: "Is every card shuffle unique?".to_string(),
        }],
        original_query: "play more or less".to_string(),
        prompt_spoken: "You've already listened to the latest episode. Would you like me to find one you haven't listened to?".to_string(),
        rounds_used: 0,
        on_dismiss: Some(DismissFallback::RunCandidate {
            candidate: Candidate {
                id: "episode-b006qshd-m000".to_string(),
                label: "Why are so many ex-prisoners being sent back to prison?".to_string(),
            },
        }),
    }
}

#[test]
fn affirmative_on_a_yes_no_offer_accepts_the_one_candidate_without_the_decider() {
    let pending = yes_no_offer();
    for reply in ["yes", "Yes please", "go on then", "yeah", "okay"] {
        let pre = precheck_in_window(&pending, reply);
        assert_eq!(pre, PreCheck::Accept, "{reply:?}");
        let action = classify(
            &pending,
            reply,
            pre,
            Err(DeciderError("must not be consulted".into())),
        );
        assert_eq!(
            action,
            FollowUpAction::RunAnswer {
                skill: "bbc".to_string(),
                candidate: pending.candidates[0].clone(),
            },
            "{reply:?}"
        );
    }
}

#[test]
fn affirmative_is_not_an_answer_on_a_multi_candidate_window() {
    let mut pending = yes_no_offer();
    pending.candidates.push(Candidate {
        id: "episode-b006qshd-m002".to_string(),
        label: "Another one".to_string(),
    });
    assert_eq!(precheck_in_window(&pending, "yes"), PreCheck::Continue);
    // Even a stray Accept can never pick from two — and because the decider
    // never ran for a pre-check hit, the `Unrelated` passed here is a
    // placeholder, not a verdict: it must be discarded outright, never routed
    // through the command arm (`.scratch/follow-up-window-real-command-
    // discarded/01` changes only a REAL `unrelated` verdict).
    assert_eq!(
        classify(
            &pending,
            "yes",
            PreCheck::Accept,
            Ok(FollowUpDecision::Unrelated)
        ),
        FollowUpAction::Discard
    );
}

/// A one-candidate offer whose dismissal runs NOTHING ("that's the newest
/// one, shall I play the one before?") is still a yes/no question: the
/// acceptance must stay deterministic even though there is no fallback for
/// the "no". Only the DISMISSAL synonyms depend on a declared fallback.
#[test]
fn affirmative_is_deterministic_on_a_one_candidate_window_without_a_fallback() {
    let mut pending = yes_no_offer();
    pending.on_dismiss = None;
    for reply in ["yes", "go on then", "sure"] {
        let pre = precheck_in_window(&pending, reply);
        assert_eq!(pre, PreCheck::Accept, "{reply:?}");
        assert_eq!(
            classify(
                &pending,
                reply,
                pre,
                Err(DeciderError("must not be consulted".into())),
            ),
            FollowUpAction::RunAnswer {
                skill: "bbc".to_string(),
                candidate: pending.candidates[0].clone(),
            },
            "{reply:?}"
        );
    }
    // The dismissal SYNONYMS still need a declared fallback: without one,
    // "play it anyway" must not be thrown away as a dismissal.
    assert_eq!(
        precheck_in_window(&pending, "play it anyway"),
        PreCheck::Continue
    );
}

// spec: continued-conversation/dismissal-runs-the-declared-fallback
#[test]
fn classify_dismissal_runs_the_declared_fallback() {
    let a = classify(
        &with_fallback(),
        "no",
        PreCheck::Dismissal,
        Err(DeciderError("decider should not be consulted".into())),
    );
    assert_eq!(
        a,
        FollowUpAction::RunAnswer {
            skill: "bbc".into(),
            candidate: Candidate {
                id: "latest".into(),
                label: "Latest episode".into(),
            },
        }
    );
    // The fallback RESOLVES the window as a new turn (epoch++), unlike a
    // plain dismissal which closes without a turn.
    assert_eq!(window_effect(&a), WindowEffect::ResolveNewTurn);
}

#[test]
fn classify_stop_still_wins_over_a_declared_fallback() {
    let a = classify(
        &with_fallback(),
        "stop",
        PreCheck::Stop,
        Err(DeciderError("decider should not be consulted".into())),
    );
    assert_eq!(a, FollowUpAction::Stop);
}

// spec: continued-conversation/windows-without-a-fallback-are-unchanged
#[test]
fn classify_dismissal_without_a_fallback_is_unchanged() {
    let a = classify(
        &closed(&[("radio4", "Radio 4")]),
        "no",
        PreCheck::Dismissal,
        Err(DeciderError("decider should not be consulted".into())),
    );
    assert_eq!(a, FollowUpAction::Dismiss);
}

#[test]
fn classify_non_dismissal_reply_still_reaches_the_decider_path() {
    // A window WITH a fallback must not swallow ordinary replies: the
    // decider's verdict still drives classes 2-4 unchanged.
    let a = classify(
        &with_fallback(),
        "episode 1",
        PreCheck::Continue,
        Ok(FollowUpDecision::Answer {
            candidate_id: "ep1".into(),
        }),
    );
    assert_eq!(
        a,
        FollowUpAction::RunAnswer {
            skill: "bbc".into(),
            candidate: Candidate {
                id: "ep1".into(),
                label: "Episode 1".into(),
            },
        }
    );
    // FLIPPED (`.scratch/archive/follow-up-window-real-command-discarded/01`): an
    // `unrelated` verdict is no longer terminal — the reply falls through to
    // the class-2 command arm, whose guardrail decides.
    let b = classify(
        &with_fallback(),
        "what's the weather",
        PreCheck::Continue,
        Ok(FollowUpDecision::Unrelated),
    );
    assert_eq!(
        b,
        FollowUpAction::RunCommand {
            utterance: "what's the weather".into()
        }
    );
}

// ---- classify: answer arm (9.1 / 9.2 / 9.3) ----

#[test]
fn classify_valid_answer_on_closed_prompt_runs_originating_skill() {
    let pending = closed(&[("radio4", "Radio 4"), ("radio6", "Radio 6 Music")]);
    let a = classify(
        &pending,
        "radio 4",
        PreCheck::Continue,
        Ok(FollowUpDecision::Answer {
            candidate_id: "radio4".into(),
        }),
    );
    assert_eq!(
        a,
        FollowUpAction::RunAnswer {
            skill: "bbc".into(),
            candidate: Candidate {
                id: "radio4".into(),
                label: "Radio 4".into()
            },
        }
    );
}

#[test]
fn classify_answer_id_not_in_candidates_is_discarded() {
    // 9.2 anti-hallucination: decider picked an id we never offered.
    let pending = closed(&[("radio4", "Radio 4")]);
    let a = classify(
        &pending,
        "radio 7",
        PreCheck::Continue,
        Ok(FollowUpDecision::Answer {
            candidate_id: "radio7".into(),
        }),
    );
    assert_eq!(a, FollowUpAction::Discard);
}

#[test]
fn classify_answer_on_open_prompt_is_discarded() {
    // 9.3: an open prompt has no candidate set; answer is invalid.
    let a = classify(
        &open(),
        "something",
        PreCheck::Continue,
        Ok(FollowUpDecision::Answer {
            candidate_id: "whatever".into(),
        }),
    );
    assert_eq!(a, FollowUpAction::Discard);
}

// ---- classify: command / unrelated / fail-safe ----

#[test]
fn classify_command_routes_raw_utterance() {
    let a = classify(
        &open(),
        "play billie eilish on spotify",
        PreCheck::Continue,
        Ok(FollowUpDecision::Command),
    );
    assert_eq!(
        a,
        FollowUpAction::RunCommand {
            utterance: "play billie eilish on spotify".into()
        }
    );
}

/// FLIPPED from `classify_unrelated_is_discarded`
/// (`.scratch/archive/follow-up-window-real-command-discarded/01`, decided
/// 2026-09-21): the decider's `unrelated` verdict is NOT terminal. A real
/// command the decider mislabels must still reach the class-2 routing
/// guardrail, so `classify` hands the RAW utterance to the command arm and
/// only the guardrail (`decide_command_arm`) may discard it.
// spec: speech-understanding/a-follow-up-transcript-that-is-neither-a-command-nor-an-answer-is-unresolved-in-context
#[test]
fn classify_unrelated_falls_through_to_the_command_arm_with_the_raw_utterance() {
    let a = classify(
        &closed(&[("radio4", "Radio 4")]),
        "the weather is nice",
        PreCheck::Continue,
        Ok(FollowUpDecision::Unrelated),
    );
    assert_eq!(
        a,
        FollowUpAction::RunCommand {
            utterance: "the weather is nice".into()
        }
    );
    // …and the cross-talk protection the old discard provided now lives in
    // the guardrail: an unroutable one is dropped, window left OPEN.
    let arm = decide_command_arm(
        &closed(&[("radio4", "Radio 4")]),
        "the weather is nice",
        None,
    );
    assert_eq!(arm, CommandArmAction::Discard);
    assert_eq!(command_arm_window_effect(arm), WindowEffect::Leave);
}

#[test]
fn classify_decider_error_fails_safe_to_discard() {
    // 10.5: decider LLM unreachable → discard, never crash, never guess.
    let a = classify(
        &closed(&[("radio4", "Radio 4")]),
        "radio 4",
        PreCheck::Continue,
        Err(DeciderError("ollama unreachable".into())),
    );
    assert_eq!(a, FollowUpAction::Discard);
}

// ---- command arm guardrail (9.4 / 9.5 / 9.6) ----

#[test]
fn command_arm_runs_only_when_picked_and_tool_produced() {
    let p = closed(&[("radio4", "Radio 4")]);
    assert_eq!(
        decide_command_arm(&p, "x", Some(("bbc", RoutedDispatch::Ran))),
        CommandArmAction::Run
    ); // 9.4
    assert_eq!(decide_command_arm(&p, "x", None), CommandArmAction::Discard); // 9.6
}

fn open_bbc_prompt() -> Clarification {
    Clarification {
        skill: "bbc".into(),
        kind: ClarificationKind::RepeatThat,
        candidates: Vec::new(),
        original_query: "play".into(),
        prompt_spoken: "What would you like to play?".into(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

// ---- .scratch/bbc-resume-after-pause/03: rules 1 + 2 ----

#[test]
fn an_open_prompt_reply_routed_back_to_the_asking_skill_is_its_answer() {
    assert_eq!(
        decide_command_arm(
            &open_bbc_prompt(),
            "from our own correspondent.",
            Some(("bbc", RoutedDispatch::NoTool))
        ),
        CommandArmAction::AnswerOpenPrompt {
            request: "play from our own correspondent.".into()
        }
    );
}

/// A bare answer the asking skill ACTED on and failed for real (not found,
/// LLM/resolver down, or already voiced) is never re-entered: re-entry would
/// hit the resolver and speak a second time. Voiced once (rule 2).
#[test]
fn an_open_prompt_answer_that_failed_for_real_is_not_re_entered() {
    assert_eq!(
        decide_command_arm(
            &open_bbc_prompt(),
            "the quizzical hour.",
            Some(("bbc", RoutedDispatch::Failed))
        ),
        CommandArmAction::FailAloud
    );
}

#[test]
fn routed_dispatch_no_tool_is_only_a_silent_toolless_internal_failure() {
    use radiobox_voice::{SkillFailure, SkillFailureKind, SkillOutcome};
    let no_tool: Result<SkillOutcome, SkillFailure> = Err(SkillFailure::new(
        SkillFailureKind::Internal,
        "model did not pick any tool",
    ));
    assert_eq!(RoutedDispatch::of(&no_tool), RoutedDispatch::NoTool);

    let not_found: Result<SkillOutcome, SkillFailure> =
        Err(
            SkillFailure::new(SkillFailureKind::UnknownEntity, "not found").with_tool("play_audio"),
        );
    assert_eq!(RoutedDispatch::of(&not_found), RoutedDispatch::Failed);

    let unreachable: Result<SkillOutcome, SkillFailure> = Err(SkillFailure::new(
        SkillFailureKind::OllamaUnreachable,
        "ollama unreachable",
    ));
    assert_eq!(RoutedDispatch::of(&unreachable), RoutedDispatch::Failed);

    let mut voiced = SkillFailure::new(SkillFailureKind::Internal, "x");
    voiced.existing_error_tts = Some(serde_json::json!({ "attempted": true }));
    assert_eq!(RoutedDispatch::of(&Err(voiced)), RoutedDispatch::Failed);

    let tooled = SkillFailure::new(SkillFailureKind::Internal, "x").with_tool("play_audio");
    assert_eq!(RoutedDispatch::of(&Err(tooled)), RoutedDispatch::Failed);
}

#[test]
fn a_placed_reply_that_fails_is_voiced_not_discarded() {
    // 9.5 FLIPPED by rule 2: picked + failed speaks, closes the window.
    let closed_p = closed(&[("radio4", "Radio 4")]);
    assert_eq!(
        decide_command_arm(&closed_p, "x", Some(("bbc", RoutedDispatch::NoTool))),
        CommandArmAction::FailAloud
    );
    // Open prompt, a DIFFERENT skill failed: no re-entry, voiced.
    assert_eq!(
        decide_command_arm(
            &open_bbc_prompt(),
            "what's the weather",
            Some(("weather", RoutedDispatch::NoTool))
        ),
        CommandArmAction::FailAloud
    );
    // Already in request shape: re-entering would repeat the failure.
    assert_eq!(
        decide_command_arm(
            &open_bbc_prompt(),
            "Play the zorblax hour",
            Some(("bbc", RoutedDispatch::NoTool))
        ),
        CommandArmAction::FailAloud
    );
    assert_eq!(
        command_arm_window_effect(CommandArmAction::FailAloud),
        WindowEffect::ResolveNewTurn
    );
}

#[test]
fn only_bbc_frames_an_open_prompt_answer() {
    assert_eq!(frame_open_prompt_answer("spotify", "abba"), None);
    assert_eq!(frame_open_prompt_answer("bbc", "  "), None);
    assert_eq!(
        frame_open_prompt_answer("bbc", "Radio 4."),
        Some("play Radio 4.".to_string())
    );
}

// ---- window/round effect ----

#[test]
fn window_effect_per_action() {
    assert_eq!(
        window_effect(&FollowUpAction::Stop),
        WindowEffect::CloseNoTurn
    );
    assert_eq!(
        window_effect(&FollowUpAction::Dismiss),
        WindowEffect::CloseNoTurn
    );
    assert_eq!(window_effect(&FollowUpAction::Discard), WindowEffect::Leave);
    assert_eq!(
        window_effect(&FollowUpAction::RunCommand {
            utterance: "x".into()
        }),
        WindowEffect::ResolveNewTurn
    );
    assert_eq!(
        window_effect(&FollowUpAction::RunAnswer {
            skill: "bbc".into(),
            candidate: Candidate {
                id: "radio4".into(),
                label: "Radio 4".into()
            }
        }),
        WindowEffect::ResolveNewTurn
    );
}

// ---- decider parsing (3.2) ----

#[test]
fn parse_decision_tokens() {
    assert_eq!(
        parse_decision("answer:radio4"),
        Some(FollowUpDecision::Answer {
            candidate_id: "radio4".into()
        })
    );
    // nvfp4 padding: a space after the colon must still parse the id.
    assert_eq!(
        parse_decision("answer: radio4"),
        Some(FollowUpDecision::Answer {
            candidate_id: "radio4".into()
        })
    );
    // hyphenated ids are preserved.
    assert_eq!(
        parse_decision("answer:radio-4"),
        Some(FollowUpDecision::Answer {
            candidate_id: "radio-4".into()
        })
    );
    assert_eq!(parse_decision("command"), Some(FollowUpDecision::Command));
    assert_eq!(
        parse_decision("unrelated"),
        Some(FollowUpDecision::Unrelated)
    );
    // nvfp4 fences output despite response_format (see memory).
    assert_eq!(
        parse_decision("```\ncommand\n```"),
        Some(FollowUpDecision::Command)
    );
    // garbage → None → fail-safe discard upstream.
    assert_eq!(parse_decision(""), None);
    assert_eq!(parse_decision("I think you should..."), None);
    assert_eq!(
        parse_decision("answer:"),
        None,
        "answer with no id is unparseable"
    );
    assert_eq!(
        parse_decision("answering your question"),
        None,
        "'answering' is not 'answer'"
    );
}

#[test]
fn parse_decision_prose_does_not_false_match_command() {
    // nvfp4 explanatory prose mentioning "command"/"unrelated" must NOT
    // be promoted to a decision — anchored on the first token only.
    assert_eq!(
        parse_decision("This is not a command, just background noise."),
        None
    );
    assert_eq!(
        parse_decision("The reply seems unrelated to the question asked."),
        None
    );
    assert_eq!(
        parse_decision("I cannot tell if this is a command or unrelated."),
        None
    );
}

#[test]
fn command_arm_window_effect_overrides_provisional() {
    assert_eq!(
        command_arm_window_effect(CommandArmAction::Run),
        WindowEffect::ResolveNewTurn
    );
    assert_eq!(
        command_arm_window_effect(CommandArmAction::Discard),
        WindowEffect::Leave,
        "an unroutable command must NOT consume the round"
    );
}

/// 9.8 decider-contract: the decision type cannot carry a tool name or
/// extracted arguments — `Answer` holds ONLY a candidate id. This is the
/// decider-not-extractor guarantee, enforced structurally.
#[test]
fn decider_decision_carries_no_tool_or_args() {
    let d = FollowUpDecision::Answer {
        candidate_id: "radio4".into(),
    };
    // The only data on the verdict is the candidate id; there is no
    // field through which a tool call or arguments could flow.
    match d {
        FollowUpDecision::Answer { candidate_id } => assert_eq!(candidate_id, "radio4"),
        _ => unreachable!(),
    }
}

// ---- resolve_decision: deterministic station short-circuit ----

/// A fake decider that records how many times it was consulted, so
/// tests can assert the deterministic station short-circuit skips it
/// entirely rather than merely returning the right answer for the
/// wrong reason.
struct CountingFakeDecider {
    calls: std::sync::atomic::AtomicUsize,
    response: FollowUpDecision,
}

impl CountingFakeDecider {
    fn new(response: FollowUpDecision) -> Self {
        Self {
            calls: std::sync::atomic::AtomicUsize::new(0),
            response,
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl FollowUpDecider for CountingFakeDecider {
    async fn decide(
        &self,
        _pending: &Clarification,
        _reply: &str,
    ) -> Result<FollowUpDecision, DeciderError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.response.clone())
    }
}

#[tokio::test]
async fn resolve_decision_lowercase_station_reply_skips_decider() {
    // The exact medium.en transcript shape that triggered the
    // regression: lowercase, no trailing period.
    let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
    let decision = resolve_decision(&fake, &open(), "bbc radio 4", PreCheck::Continue)
        .await
        .expect("deterministic match must not error");
    assert_eq!(decision, FollowUpDecision::Command);
    assert_eq!(
        fake.call_count(),
        0,
        "decider must not be consulted for a deterministic station claim"
    );
}

#[tokio::test]
async fn resolve_decision_titlecase_punctuated_station_reply_skips_decider() {
    // The base.en-shaped transcript that always worked — must keep
    // working via the SAME deterministic path, not by luck of the LLM.
    let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
    let decision = resolve_decision(&fake, &open(), "BBC Radio 4.", PreCheck::Continue)
        .await
        .expect("deterministic match must not error");
    assert_eq!(decision, FollowUpDecision::Command);
    assert_eq!(
        fake.call_count(),
        0,
        "decider must not be consulted for a deterministic station claim"
    );
}

#[tokio::test]
async fn resolve_decision_generic_bbc_vocab_reply_skips_decider() {
    // provider-routing-index-probe: widening `BbcSkill::match_regex` to
    // the closed generic-BBC vocabulary ("the radio" / "the news")
    // widened `claims_live_station` too, since it's built on
    // `match_regex`. That's a deliberate, kept side effect on this
    // open-clarification path — a reply of "the news" (or "the radio")
    // now takes the SAME deterministic short-circuit a station name
    // does, rather than falling through to the Gemma decider. Pin it.
    for reply in ["the news", "the radio"] {
        let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
        let decision = resolve_decision(&fake, &open(), reply, PreCheck::Continue)
            .await
            .expect("deterministic match must not error");
        assert_eq!(decision, FollowUpDecision::Command, "for reply `{reply}`");
        assert_eq!(
            fake.call_count(),
            0,
            "decider must not be consulted for a deterministic generic-BBC-vocab claim (`{reply}`)"
        );
    }
}

#[tokio::test]
async fn resolve_decision_ambiguous_reply_still_consults_decider() {
    let fake = CountingFakeDecider::new(FollowUpDecision::Unrelated);
    let decision = resolve_decision(&fake, &open(), "the weather is nice", PreCheck::Continue)
        .await
        .expect("fake decider does not error");
    assert_eq!(decision, FollowUpDecision::Unrelated);
    assert_eq!(
        fake.call_count(),
        1,
        "a non-station reply must still go through the decider"
    );
}

#[tokio::test]
async fn resolve_decision_station_reply_on_closed_prompt_still_consults_decider() {
    // The short-circuit is scoped to OPEN prompts (per the module doc);
    // a closed prompt's decider still gets to run its answer:<id>
    // classification even when the reply is a station name.
    let fake = CountingFakeDecider::new(FollowUpDecision::Answer {
        candidate_id: "radio4".into(),
    });
    let pending = closed(&[("radio4", "Radio 4")]);
    let decision = resolve_decision(&fake, &pending, "radio 4", PreCheck::Continue)
        .await
        .expect("fake decider does not error");
    assert_eq!(
        decision,
        FollowUpDecision::Answer {
            candidate_id: "radio4".into()
        }
    );
    assert_eq!(
        fake.call_count(),
        1,
        "closed-prompt replies must still go through the decider"
    );
}

#[tokio::test]
async fn resolve_decision_stop_precheck_short_circuits_before_decider() {
    let fake = CountingFakeDecider::new(FollowUpDecision::Command);
    let _ = resolve_decision(&fake, &open(), "stop", PreCheck::Stop).await;
    assert_eq!(
        fake.call_count(),
        0,
        "PreCheck::Stop must never reach the decider"
    );
}

#[tokio::test]
async fn resolve_decision_dismissal_precheck_short_circuits_before_decider() {
    let fake = CountingFakeDecider::new(FollowUpDecision::Command);
    let _ = resolve_decision(&fake, &open(), "nothing", PreCheck::Dismissal).await;
    assert_eq!(
        fake.call_count(),
        0,
        "PreCheck::Dismissal must never reach the decider"
    );
}

// ---- ordinal pre-check (3.5) ----

/// A three-candidate ambiguous-topic window ("I found a few. A, B, or C.
/// Which one?"). Mirrors `yes_no_offer` but with the multi-candidate shape
/// the ordinal replies are for.
fn three_candidate_pick() -> Clarification {
    let mut c = closed(&[
        ("episode-b006qshd-m001", "Is every card shuffle unique?"),
        ("episode-b006qshd-m002", "How many shuffles?"),
        ("episode-b006qshd-m003", "Shuffling the deck"),
    ]);
    c.kind = ClarificationKind::PickFrom;
    c.prompt_spoken = "I found a few. Which one?".to_string();
    c
}

#[test]
fn ordinal_reply_picks_that_position_without_the_decider() {
    let pending = three_candidate_pick();
    for (reply, idx) in [
        ("the first one", 0usize),
        ("First", 0),
        ("the first", 0),
        ("number one", 0),
        ("1st", 0),
        ("the second", 1),
        ("second", 1),
        ("2nd", 1),
        ("number two", 1),
        ("the second one.", 1),
        ("the third one", 2),
        ("third", 2),
        ("3rd", 2),
        ("the last one", 2),
        ("last", 2),
        ("the last", 2),
    ] {
        let pre = precheck_in_window(&pending, reply);
        assert_eq!(pre, PreCheck::Ordinal(idx + 1), "{reply:?}");
        assert_eq!(
            classify(
                &pending,
                reply,
                pre,
                Err(DeciderError("must not be consulted".into())),
            ),
            FollowUpAction::RunAnswer {
                skill: "bbc".to_string(),
                candidate: pending.candidates[idx].clone(),
            },
            "{reply:?}"
        );
    }
}

#[tokio::test]
async fn ordinal_precheck_short_circuits_before_decider() {
    let fake = CountingFakeDecider::new(FollowUpDecision::Command);
    let pending = three_candidate_pick();
    let pre = precheck_in_window(&pending, "the second one");
    let _ = resolve_decision(&fake, &pending, "the second one", pre).await;
    assert_eq!(
        fake.call_count(),
        0,
        "an ordinal must never reach the decider"
    );
}

#[test]
fn ordinal_beyond_the_candidate_count_is_not_claimed() {
    let mut pending = three_candidate_pick();
    pending.candidates.pop();
    assert_eq!(pending.candidates.len(), 2);
    assert_eq!(
        precheck_in_window(&pending, "the third one"),
        PreCheck::Continue
    );
    // "the last one" still resolves on a two-candidate window.
    assert_eq!(
        precheck_in_window(&pending, "the last one"),
        PreCheck::Ordinal(2)
    );
}

/// A one-candidate window belongs to the "yes" pre-check: there is no
/// position to choose, so "the second one" must fall through to the decider
/// and "yes" must keep accepting.
#[test]
fn ordinal_is_not_claimed_on_a_one_candidate_window() {
    let pending = yes_no_offer();
    assert_eq!(
        precheck_in_window(&pending, "the second one"),
        PreCheck::Continue
    );
    assert_eq!(
        precheck_in_window(&pending, "the first one"),
        PreCheck::Continue
    );
    assert_eq!(precheck_in_window(&pending, "yes"), PreCheck::Accept);
}

#[test]
fn ordinal_is_not_claimed_on_an_open_prompt() {
    let mut pending = open();
    // Even if an open window somehow carried candidates, there is no closed
    // answer space to index into.
    pending.candidates = three_candidate_pick().candidates;
    assert_eq!(
        precheck_in_window(&pending, "the second one"),
        PreCheck::Continue
    );
}

/// "one" alone is a plausible bare answer to other questions, not an
/// ordinal — it must still reach the decider.
#[test]
fn bare_one_is_not_an_ordinal() {
    let pending = three_candidate_pick();
    for reply in ["one", "two", "three", "the one"] {
        assert_eq!(
            precheck_in_window(&pending, reply),
            PreCheck::Continue,
            "{reply:?}"
        );
    }
}

/// A stray `Ordinal` can never index outside the offered set.
#[test]
fn classify_guards_a_stray_ordinal_against_the_candidate_count() {
    let pending = three_candidate_pick();
    // Out of range ⇒ the Ordinal arm resolves nothing, and the decision
    // value is a placeholder (the decider never ran on a pre-check hit), so
    // the reply is discarded outright — never an out-of-set RunAnswer, and
    // never routed through the command arm on a verdict that was never given.
    assert_eq!(
        classify(
            &pending,
            "the fourth one",
            PreCheck::Ordinal(4),
            Ok(FollowUpDecision::Unrelated)
        ),
        FollowUpAction::Discard
    );
}

// ── Courtesy sign-off inside an open window
// (`.scratch/archive/courtesy-phrase-turns/01`) ──────────────────────────────────

#[test]
fn bare_courtesy_in_window_closes_it_silently() {
    for reply in ["thank you", "Thanks!", "thanks jarvis", "cheers"] {
        assert_eq!(
            precheck(reply),
            PreCheck::Courtesy,
            "reply {reply:?} is a courtesy sign-off"
        );
        let action = classify(
            &closed(&[("radio4", "Radio 4"), ("radio3", "Radio 3")]),
            reply,
            precheck(reply),
            Ok(FollowUpDecision::Unrelated),
        );
        assert_eq!(action, FollowUpAction::Courtesy, "reply {reply:?}");
        assert_eq!(window_effect(&action), WindowEffect::CloseNoTurn);
    }
}

#[test]
fn negated_courtesy_in_window_stays_a_dismissal() {
    // Regression guard: "no thank you" / "no thanks" are dismissals (they
    // answer the question "no"), and the courtesy class must not steal them.
    for reply in ["no thank you", "no thanks"] {
        assert_eq!(precheck(reply), PreCheck::Dismissal, "reply {reply:?}");
    }
}
