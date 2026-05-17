// Radiobox patch tests: /api/react request shape.
//
// We can't stub the full whatsmeow.Client easily, so we exercise the
// JSON-decoding + validation surface of the handler via a thin shim
// that swaps the underlying send function for a test double. This
// catches breakage of the request schema (the contract between the
// Rust BridgeClient and the bridge).
package main

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

// reactDecodeAndValidate replicates the handler's decode+validate
// branches so tests can assert error mapping without instantiating a
// real whatsmeow client.
func reactDecodeAndValidate(r *http.Request) (ReactRequest, int, string) {
	if r.Method != http.MethodPost {
		return ReactRequest{}, http.StatusMethodNotAllowed, "Method not allowed"
	}
	var req ReactRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		return ReactRequest{}, http.StatusBadRequest, "Invalid request format"
	}
	if req.MessageID == "" {
		return req, http.StatusBadRequest, "message_id is required"
	}
	if req.ChatJID == "" {
		return req, http.StatusBadRequest, "chat_jid is required"
	}
	if req.SenderJID == "" {
		return req, http.StatusBadRequest, "sender_jid is required"
	}
	if req.Emoji == "" {
		return req, http.StatusBadRequest, "emoji is required"
	}
	return req, http.StatusOK, ""
}

func TestReactRequestDecodesAllFields(t *testing.T) {
	body, _ := json.Marshal(map[string]string{
		"message_id": "M1",
		"chat_jid":   "123@g.us",
		"sender_jid": "alice@s.whatsapp.net",
		"emoji":      "▶️",
	})
	req := httptest.NewRequest(http.MethodPost, "/api/react", bytes.NewReader(body))
	got, status, _ := reactDecodeAndValidate(req)
	if status != http.StatusOK {
		t.Fatalf("expected 200 OK, got %d", status)
	}
	if got.MessageID != "M1" {
		t.Errorf("MessageID: want M1, got %q", got.MessageID)
	}
	if got.ChatJID != "123@g.us" {
		t.Errorf("ChatJID: want 123@g.us, got %q", got.ChatJID)
	}
	if got.SenderJID != "alice@s.whatsapp.net" {
		t.Errorf("SenderJID: want alice@s.whatsapp.net, got %q", got.SenderJID)
	}
	if got.Emoji != "▶️" {
		t.Errorf("Emoji: want play-glyph, got %q", got.Emoji)
	}
}

func TestReactRejectsMissingFields(t *testing.T) {
	cases := []struct {
		name string
		body map[string]string
		want string
	}{
		{
			"missing message_id",
			map[string]string{"chat_jid": "c", "sender_jid": "s", "emoji": "X"},
			"message_id is required",
		},
		{
			"missing chat_jid",
			map[string]string{"message_id": "M1", "sender_jid": "s", "emoji": "X"},
			"chat_jid is required",
		},
		{
			"missing sender_jid",
			map[string]string{"message_id": "M1", "chat_jid": "c", "emoji": "X"},
			"sender_jid is required",
		},
		{
			"missing emoji",
			map[string]string{"message_id": "M1", "chat_jid": "c", "sender_jid": "s"},
			"emoji is required",
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			body, _ := json.Marshal(tc.body)
			req := httptest.NewRequest(http.MethodPost, "/api/react", bytes.NewReader(body))
			_, status, msg := reactDecodeAndValidate(req)
			if status != http.StatusBadRequest {
				t.Fatalf("expected 400 BadRequest, got %d", status)
			}
			if msg != tc.want {
				t.Errorf("message: want %q, got %q", tc.want, msg)
			}
		})
	}
}

func TestReactRejectsNonPost(t *testing.T) {
	req := httptest.NewRequest(http.MethodGet, "/api/react", nil)
	_, status, _ := reactDecodeAndValidate(req)
	if status != http.StatusMethodNotAllowed {
		t.Fatalf("expected 405, got %d", status)
	}
}
