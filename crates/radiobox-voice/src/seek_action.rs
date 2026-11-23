//! The `seek_relative` action of a `playback_control` tool call.
//!
//! Split out of `tools.rs`, which is at its size bound. The aggregator prompt
//! and tool schema (`radiobox-common/src/skill_prompts.rs`) tell the model to
//! answer "rewind" / "go back a bit" with `action: "seek_relative"` and a
//! signed `delta_s`.

use serde_json::Value;

use crate::types::PlaybackAction;

/// `action: "seek_relative"` with its signed `delta_s` (seconds; negative =
/// rewind). The aggregator is told to send `delta_s: 0` when no amount was
/// spoken, and the orchestrator answers a zero seek with "by how much?", so a
/// missing or unreadable `delta_s` is read as 0 rather than failing the turn.
pub(crate) fn seek_relative_action(raw: &str, args: &Value) -> Option<PlaybackAction> {
    if raw.to_lowercase().replace([' ', '-'], "_") != "seek_relative" {
        return None;
    }
    let delta = args.get("delta_s");
    let seconds = delta
        .and_then(Value::as_f64)
        .or_else(|| delta.and_then(Value::as_str)?.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite())
        .unwrap_or(0.0);
    // `as` saturates: an absurd magnitude stays absurd and is refused later.
    Some(PlaybackAction::SeekRelative {
        delta_s: seconds.round() as i32,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::tools::{tool_call_to_command, ToolCall};
    use crate::types::{PlaybackAction, ResolvedPlayable};

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall::new(name, args)
    }

    fn playback_action(args: Value) -> PlaybackAction {
        match tool_call_to_command(&call("playback_control", args)).unwrap().playable {
            ResolvedPlayable::Playback(action) => action,
            other => panic!("expected Playback, got {other:?}"),
        }
    }

    #[test]
    fn playback_control_seek_relative_carries_the_signed_delta() {
        assert_eq!(
            playback_action(json!({"action": "seek_relative", "delta_s": -300, "heard_text": "go back five minutes or so"})),
            PlaybackAction::SeekRelative { delta_s: -300 }
        );
        assert_eq!(
            playback_action(json!({"action": "seek_relative", "delta_s": 30, "heard_text": "skip on a bit"})),
            PlaybackAction::SeekRelative { delta_s: 30 }
        );
    }

    #[test]
    fn playback_control_seek_relative_without_an_amount_is_a_zero_seek() {
        // Zero is what the orchestrator answers with "by how much?".
        for args in [
            json!({"action": "seek_relative", "heard_text": "rewind"}),
            json!({"action": "seek_relative", "delta_s": 0, "heard_text": "rewind"}),
            json!({"action": "seek_relative", "delta_s": "a bit", "heard_text": "rewind a bit"}),
        ] {
            assert_eq!(
                playback_action(args.clone()),
                PlaybackAction::SeekRelative { delta_s: 0 },
                "{args}"
            );
        }
    }

    #[test]
    fn playback_control_seek_relative_accepts_a_float_or_numeric_string_delta() {
        assert_eq!(
            playback_action(json!({"action": "seek_relative", "delta_s": -300.0, "heard_text": "x"})),
            PlaybackAction::SeekRelative { delta_s: -300 }
        );
        assert_eq!(
            playback_action(json!({"action": "seek_relative", "delta_s": "-60", "heard_text": "x"})),
            PlaybackAction::SeekRelative { delta_s: -60 }
        );
    }

    #[test]
    fn playback_control_delta_is_ignored_for_other_actions() {
        assert_eq!(
            playback_action(json!({"action": "pause", "delta_s": -300, "heard_text": "pause"})),
            PlaybackAction::Pause
        );
    }
}
