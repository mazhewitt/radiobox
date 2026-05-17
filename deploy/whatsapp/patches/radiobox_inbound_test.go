// Radiobox patch tests: inbound webhook retry policy + payload shape.
//
// Uses httptest to assert that the bridge's outbound webhook honours
// the exponential-backoff schedule from design.md D7 (1s/2s/5s/10s on
// 5xx, no retry on 4xx, drop after max attempts).
package main

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"
)

func TestRadioboxDeliverSendsExpectedPayload(t *testing.T) {
	received := make(chan RadioboxInboundPayload, 1)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Content-Type") != "application/json" {
			t.Errorf("Content-Type: want application/json, got %q", r.Header.Get("Content-Type"))
		}
		body, _ := io.ReadAll(r.Body)
		var p RadioboxInboundPayload
		if err := json.Unmarshal(body, &p); err != nil {
			t.Fatalf("unmarshal: %v", err)
		}
		received <- p
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	payload := RadioboxInboundPayload{
		ChatJID:   "abc@g.us",
		SenderJID: "alice@s.whatsapp.net",
		MessageID: "M1",
		Text:      "play radio 4",
		Timestamp: "2026-05-17T14:23:11Z",
	}
	err := radioboxDeliver(
		context.Background(), srv.Client(), srv.URL, payload,
		func(time.Duration) {}, func(string, ...interface{}) {},
	)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	got := <-received
	if got != payload {
		t.Errorf("payload mismatch:\n got: %+v\nwant: %+v", got, payload)
	}
}

func TestRadioboxDeliverRetriesOn503ThenSucceeds(t *testing.T) {
	var attempts int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		n := atomic.AddInt32(&attempts, 1)
		if n == 1 {
			w.WriteHeader(http.StatusServiceUnavailable)
			return
		}
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	var slept []time.Duration
	err := radioboxDeliver(
		context.Background(), srv.Client(), srv.URL,
		RadioboxInboundPayload{Text: "x"},
		func(d time.Duration) { slept = append(slept, d) },
		func(string, ...interface{}) {},
	)
	if err != nil {
		t.Fatalf("expected success after retry, got: %v", err)
	}
	if attempts != 2 {
		t.Errorf("attempts: want 2, got %d", attempts)
	}
	if len(slept) != 1 || slept[0] != 1*time.Second {
		t.Errorf("backoff: want one 1s sleep, got %v", slept)
	}
}

func TestRadioboxDeliverDoesNotRetryOn4xx(t *testing.T) {
	var attempts int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		atomic.AddInt32(&attempts, 1)
		w.WriteHeader(http.StatusBadRequest)
	}))
	defer srv.Close()

	err := radioboxDeliver(
		context.Background(), srv.Client(), srv.URL,
		RadioboxInboundPayload{Text: "x"},
		func(time.Duration) {}, func(string, ...interface{}) {},
	)
	if err == nil {
		t.Fatal("expected error on 4xx, got nil")
	}
	if attempts != 1 {
		t.Errorf("4xx must not retry; attempts: want 1, got %d", attempts)
	}
}

func TestRadioboxDeliverFullBackoffSchedule(t *testing.T) {
	var attempts int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		atomic.AddInt32(&attempts, 1)
		w.WriteHeader(http.StatusInternalServerError)
	}))
	defer srv.Close()

	var slept []time.Duration
	err := radioboxDeliver(
		context.Background(), srv.Client(), srv.URL,
		RadioboxInboundPayload{Text: "x"},
		func(d time.Duration) { slept = append(slept, d) },
		func(string, ...interface{}) {},
	)
	if err == nil {
		t.Fatal("expected error after exhausting retries, got nil")
	}
	// 4 attempts total: initial + 3 retries → 3 sleeps (1s, 2s, 5s).
	// The schedule entries are 1s/2s/5s/10s and we sleep BEFORE the
	// next attempt; the final entry (10s) is never slept on because
	// there's no further attempt after it.
	if attempts != 4 {
		t.Errorf("attempts: want 4, got %d", attempts)
	}
	wantSleeps := []time.Duration{1 * time.Second, 2 * time.Second, 5 * time.Second}
	if len(slept) != len(wantSleeps) {
		t.Fatalf("sleep count: want %d, got %d (%v)", len(wantSleeps), len(slept), slept)
	}
	for i, want := range wantSleeps {
		if slept[i] != want {
			t.Errorf("sleep[%d]: want %v, got %v", i, want, slept[i])
		}
	}
}
