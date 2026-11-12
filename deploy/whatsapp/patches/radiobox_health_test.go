package main

import (
	"testing"

	"go.mau.fi/whatsmeow/types/events"
)

func TestHealthReasonDefaultsToDisconnected(t *testing.T) {
	h := &radioboxHealthState{}
	if got := h.Reason(false); got != "disconnected" {
		t.Fatalf("Reason(false) = %q, want disconnected", got)
	}
	if got := h.Reason(true); got != "" {
		t.Fatalf("Reason(true) = %q, want empty", got)
	}
}

func TestHealthReasonClientOutdated(t *testing.T) {
	h := &radioboxHealthState{}
	h.OnEvent(&events.ClientOutdated{})
	if got := h.Reason(false); got != "client_outdated" {
		t.Fatalf("after ClientOutdated Reason = %q, want client_outdated", got)
	}
	// A later plain Disconnected must not hide the precise cause.
	h.OnEvent(&events.Disconnected{})
	if got := h.Reason(false); got != "client_outdated" {
		t.Fatalf("after ClientOutdated+Disconnected Reason = %q, want client_outdated", got)
	}
	// A successful connect clears it.
	h.OnEvent(&events.Connected{})
	if got := h.Reason(false); got != "disconnected" {
		t.Fatalf("after Connected Reason = %q, want disconnected", got)
	}
}

func TestHealthReasonLoggedOut(t *testing.T) {
	h := &radioboxHealthState{}
	h.OnEvent(&events.LoggedOut{})
	if got := h.Reason(false); got != "logged_out" {
		t.Fatalf("after LoggedOut Reason = %q, want logged_out", got)
	}
}

func TestHealthReasonIgnoresUnrelatedEvents(t *testing.T) {
	h := &radioboxHealthState{}
	h.OnEvent(&events.ClientOutdated{})
	h.OnEvent(&events.Message{})
	if got := h.Reason(false); got != "client_outdated" {
		t.Fatalf("unrelated event changed Reason to %q", got)
	}
}
