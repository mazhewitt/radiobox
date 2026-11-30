use std::sync::Arc;

use serde_json::{json, Value};

use crate::server::ServerState;
use crate::whatsapp::{normalize_item, BridgeError};

use super::errors::AppError;

/// Normalize an item, validate the configured group JID is set, and POST to
/// the WhatsApp bridge. Returns the JSON `result` payload on success; maps
/// bridge errors per design.md D10.
pub async fn execute_add_to_shopping_list(
    state: &Arc<ServerState>,
    raw_item: &str,
) -> Result<Value, AppError> {
    let normalized = normalize_item(raw_item).ok_or_else(|| AppError::Validation {
        tool: Some("add_to_shopping_list".to_string()),
        message: "item is empty after normalization".to_string(),
    })?;

    send_normalized(state, normalized).await
}

/// Send a held shopping item nobody confirmed (openspec change
/// `shopping-item-check-ask-again`). `normalized` is the item exactly as a
/// normal send would have composed it (`normalize_item`); a question mark is
/// appended. A new message, never an edit of an earlier one.
pub async fn send_shopping_item_unconfirmed(
    state: &Arc<ServerState>,
    normalized: &str,
) -> Result<Value, AppError> {
    send_normalized(state, format!("{normalized}?")).await
}

/// Validate the configured group JID and POST `normalized` to the bridge.
async fn send_normalized(state: &Arc<ServerState>, normalized: String) -> Result<Value, AppError> {
    let jid = state.config.shopping_list_group_jid.as_str();
    if jid.is_empty() {
        return Err(AppError::Validation {
            tool: Some("add_to_shopping_list".to_string()),
            message: "RADIOBOX_SHOPPING_LIST_GROUP_JID is not configured".to_string(),
        });
    }

    match state.whatsapp_client.send(jid, &normalized).await {
        Ok(send) => {
            tracing::info!(
                jid = %jid,
                item = %normalized,
                bridge_message = %send.bridge_message,
                "shopping-list item sent to WhatsApp",
            );
            Ok(json!({
                "item": normalized,
                "group_jid": jid,
                "wa_message_id": send.bridge_message,
                "tier": "wa_send",
            }))
        }
        Err(BridgeError::Unreachable(msg)) => {
            // whatsapp-bridge-stability/03: the host paired-check leaves a
            // sentinel when the bridge's store has 0 devices (logged out).
            let unpaired = state.config.whatsapp_unpaired_sentinel.exists();
            // whatsapp-bridge-stability/06: otherwise ask the bridge why. A
            // health read on the failure path (not the sentinel channel): the
            // sentinel is a host-written file and cannot carry the bridge's
            // in-process event state. Bounded by the client's 3 s timeout;
            // any error fails open to "down".
            let outdated = !unpaired
                && matches!(
                    state.whatsapp_client.health().await,
                    Ok(report) if report.reason.as_deref() == Some("client_outdated")
                );
            let failure = if unpaired {
                "unpaired"
            } else if outdated {
                "outdated"
            } else {
                "down"
            };
            tracing::warn!(
                whatsapp.failure = failure,
                error = %msg,
                "WhatsApp bridge unreachable",
            );
            Err(AppError::WhatsAppUnreachable {
                tool: Some("add_to_shopping_list".to_string()),
                message: msg,
                unpaired,
                outdated,
            })
        }
        Err(BridgeError::SendFailed(msg)) => Err(AppError::WhatsAppSendFailed {
            tool: Some("add_to_shopping_list".to_string()),
            message: msg,
        }),
    }
}
