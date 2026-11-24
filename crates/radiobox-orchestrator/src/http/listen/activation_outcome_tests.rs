//! How a 200-OK skill result maps onto the activation record's
//! `outcome` and `error` for the weather failure states.
use super::*;

#[test]
fn geocode_not_found_without_error_stays_success_with_no_error() {
    // An unknown place name is not a service failure: deliberately left
    // a success, like any other answered turn.
    let result = json!({ "state": "geocode_failed", "spoken": "I couldn't find Atlantis." });
    assert_eq!(
        outcome_for_listen(StatusCode::OK, &result),
        crate::activations::Outcome::Success
    );
    assert_eq!(error_for_listen(&result), None);
}

#[test]
fn ok_state_has_no_activation_error() {
    let result = json!({ "state": "ok", "spoken": "Sunny." });
    assert_eq!(error_for_listen(&result), None);
}
