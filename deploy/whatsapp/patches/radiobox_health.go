// Radiobox patch: `reason` on GET /api/health (honest error).
//
// Upstream /api/health reports only `connected` and `status`, so a bridge
// rejected with "Client outdated (405)" looked identical to a transient
// disconnect and the orchestrator spoke "please try again". This tracks the
// last connection-state event and exposes it as `reason`
// (`client_outdated` | `logged_out` | `disconnected`) on a 503; `connected`
// and `status` are unchanged and a connected bridge carries no `reason`.
//
// Wired into main.go by 0001-radiobox-hooks.patch. See
// .scratch/whatsapp-bridge-stability/06-client-outdated-405-silent-death.md.
package main

import (
	"sync"

	"go.mau.fi/whatsmeow/types/events"
)

type radioboxHealthState struct {
	mu     sync.Mutex
	reason string // "" = no specific cause recorded
}

var radioboxHealth = &radioboxHealthState{}

// OnEvent is registered as a whatsmeow event handler. A precise cause
// (client_outdated / logged_out) is sticky until the next Connected, so the
// Disconnected that follows it does not hide it.
func (h *radioboxHealthState) OnEvent(evt interface{}) {
	h.mu.Lock()
	defer h.mu.Unlock()
	switch evt.(type) {
	case *events.Connected:
		h.reason = ""
	case *events.ClientOutdated:
		h.reason = "client_outdated"
	case *events.LoggedOut:
		h.reason = "logged_out"
	}
}

// Reason returns the `reason` field for /api/health: empty when connected,
// otherwise the recorded cause or "disconnected".
func (h *radioboxHealthState) Reason(connected bool) string {
	if connected {
		return ""
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.reason == "" {
		return "disconnected"
	}
	return h.reason
}
