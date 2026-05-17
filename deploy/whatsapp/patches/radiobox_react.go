// Radiobox patch: POST /api/react handler.
//
// Stamps a WhatsApp reaction on an existing message via whatsmeow's
// BuildReaction → SendMessage flow. Wired into the upstream REST server
// by a one-line patch in main.go's startRESTServer (see the patch in
// deploy/whatsapp/patches/0001-radiobox-hooks.patch).
//
// See openspec/changes/add-whatsapp-control/specs/whatsapp-control/spec.md
// — "Requirement: The WhatsApp bridge exposes a reaction endpoint".
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/types"
)

// ReactRequest is the JSON body accepted by POST /api/react.
//
// The orchestrator supplies SenderJID because whatsmeow's BuildReaction
// signature is (chat, sender, messageID, reaction) — the protocol Key
// is built from all three identifiers.
type ReactRequest struct {
	MessageID string `json:"message_id"`
	ChatJID   string `json:"chat_jid"`
	SenderJID string `json:"sender_jid"`
	Emoji     string `json:"emoji"`
}

// ReactResponse mirrors the existing /api/send envelope so the
// orchestrator's BridgeClient code path is identical.
type ReactResponse struct {
	Success bool   `json:"success"`
	Message string `json:"message"`
}

// sendWhatsAppReaction stamps `emoji` on the message identified by
// (chatJID, messageID), authored by senderJID. Returns (success, message)
// where `message` is a free-text confirmation or failure reason that
// the orchestrator surfaces in BridgeError::SendFailed.
func sendWhatsAppReaction(
	client *whatsmeow.Client,
	chatJID, senderJID, messageID, emoji string,
) (bool, string) {
	if !client.IsConnected() {
		return false, "Not connected to WhatsApp"
	}

	chat, err := types.ParseJID(chatJID)
	if err != nil {
		return false, fmt.Sprintf("Error parsing chat_jid: %v", err)
	}
	sender, err := types.ParseJID(senderJID)
	if err != nil {
		return false, fmt.Sprintf("Error parsing sender_jid: %v", err)
	}

	reaction := client.BuildReaction(chat, sender, types.MessageID(messageID), emoji)
	if _, err := client.SendMessage(context.Background(), chat, reaction); err != nil {
		return false, fmt.Sprintf("Failed to send reaction: %v", err)
	}
	return true, "Reaction sent"
}

// registerReactHandler wires POST /api/react onto the package-level
// http.DefaultServeMux. Called from startRESTServer via a one-line
// upstream patch.
func registerReactHandler(client *whatsmeow.Client) {
	http.HandleFunc("/api/react", func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost {
			http.Error(w, "Method not allowed", http.StatusMethodNotAllowed)
			return
		}

		var req ReactRequest
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			http.Error(w, "Invalid request format", http.StatusBadRequest)
			return
		}

		if req.MessageID == "" {
			http.Error(w, "message_id is required", http.StatusBadRequest)
			return
		}
		if req.ChatJID == "" {
			http.Error(w, "chat_jid is required", http.StatusBadRequest)
			return
		}
		if req.SenderJID == "" {
			http.Error(w, "sender_jid is required", http.StatusBadRequest)
			return
		}
		if req.Emoji == "" {
			http.Error(w, "emoji is required", http.StatusBadRequest)
			return
		}

		success, message := sendWhatsAppReaction(
			client, req.ChatJID, req.SenderJID, req.MessageID, req.Emoji,
		)

		w.Header().Set("Content-Type", "application/json")
		if !success {
			w.WriteHeader(http.StatusInternalServerError)
		}
		_ = json.NewEncoder(w).Encode(ReactResponse{
			Success: success,
			Message: message,
		})
	})
}
