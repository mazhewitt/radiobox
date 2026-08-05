// Radiobox patch tests: upstream's WEBHOOK_URL delivery is gated on the
// variable actually being set.
//
// Radiobox never sets WEBHOOK_URL (it uses WHATSAPP_INBOUND_WEBHOOK_URL, a
// separate mechanism in radiobox_inbound.go). Upstream's sendWebhookPayload
// fell back to a hardcoded http://localhost:8769/whatsapp/webhook, where
// nothing listens, printing "Error sending webhook: ... connection refused"
// for every forwarded message and polluting the journal/Loki.
//
// The patch makes sendWebhookPayload return early when WEBHOOK_URL is unset
// or empty. When it IS set, behaviour is unchanged.
//
// These tests observe sendWebhookPayload itself: the unset case asserts that
// none of the function's three terminal log lines are printed, which is true
// only if it returned before attempting delivery (a connection-refused error
// still prints). Stdlib only (net/http/httptest).
package main

import (
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
)

// captureStdout runs fn with os.Stdout redirected to a pipe and returns
// everything fn wrote. sendWebhookPayload reports via fmt.Printf, so this
// is how a real journal consumer would observe it.
func captureStdout(t *testing.T, fn func()) string {
	t.Helper()
	r, w, err := os.Pipe()
	if err != nil {
		t.Fatalf("os.Pipe: %v", err)
	}
	orig := os.Stdout
	os.Stdout = w
	done := make(chan string, 1)
	go func() {
		b, _ := io.ReadAll(r)
		done <- string(b)
	}()
	fn()
	os.Stdout = orig
	if err := w.Close(); err != nil {
		t.Fatalf("close pipe writer: %v", err)
	}
	out := <-done
	_ = r.Close()
	return out
}

func TestSendWebhookPayloadIsSilentWhenWebhookURLUnset(t *testing.T) {
	// The pair is deliberate: t.Setenv registers the restore-on-cleanup (and
	// bars t.Parallel, which matters because these tests swap os.Stdout), but
	// it can only set a value. os.Unsetenv is what produces the genuinely
	// *unset* state this test is about, as distinct from set-but-empty
	// (covered separately below).
	t.Setenv("WEBHOOK_URL", "")
	if err := os.Unsetenv("WEBHOOK_URL"); err != nil {
		t.Fatalf("unsetenv: %v", err)
	}

	out := captureStdout(t, func() {
		sendWebhookPayload(WebhookPayload{Sender: "alice", Content: "hi", ChatJID: "abc@g.us"})
	})

	// Every path through upstream's delivery attempt prints exactly one of
	// these. Silence means we never attempted delivery.
	for _, marker := range []string{"Error sending webhook", "Webhook sent", "Webhook failed"} {
		if strings.Contains(out, marker) {
			t.Errorf("WEBHOOK_URL unset: expected no delivery attempt, but stdout contained %q\nfull output: %q", marker, out)
		}
	}
	if out != "" {
		t.Errorf("WEBHOOK_URL unset: expected no output at all, got %q", out)
	}
}

func TestSendWebhookPayloadIsSilentWhenWebhookURLEmpty(t *testing.T) {
	t.Setenv("WEBHOOK_URL", "")

	out := captureStdout(t, func() {
		sendWebhookPayload(WebhookPayload{Sender: "alice", Content: "hi", ChatJID: "abc@g.us"})
	})

	if out != "" {
		t.Errorf("WEBHOOK_URL empty: expected no delivery attempt, got stdout %q", out)
	}
}

// TestSendWebhookPayloadDoesNotHitHardcodedDefault positively confirms where
// the request would have gone: with the fallback restored, the POST lands on a
// listener bound to the hardcoded default port.
//
// It is a supplement, NOT the load-bearing regression guard. It needs to bind
// a fixed port and t.Skip()s if it cannot, and a skip does not fail
// `go test ./...` — so in a build environment that cannot bind 127.0.0.1:8769
// it contributes nothing. The two stdout assertions above carry the guarantee
// on their own: both were confirmed to go red when the fallback is restored.
func TestSendWebhookPayloadDoesNotHitHardcodedDefault(t *testing.T) {
	hit := make(chan string, 1)
	srv := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		select {
		case hit <- r.URL.Path:
		default:
		}
		w.WriteHeader(http.StatusOK)
	}))
	ln, err := net.Listen("tcp", "127.0.0.1:8769")
	if err != nil {
		t.Skipf("cannot bind hardcoded default webhook port: %v", err)
	}
	srv.Listener = ln
	srv.Start()
	defer srv.Close()

	t.Setenv("WEBHOOK_URL", "")
	if err := os.Unsetenv("WEBHOOK_URL"); err != nil {
		t.Fatalf("unsetenv: %v", err)
	}

	sendWebhookPayload(WebhookPayload{Sender: "alice", Content: "hi", ChatJID: "abc@g.us"})

	select {
	case path := <-hit:
		t.Fatalf("WEBHOOK_URL unset: request unexpectedly delivered to hardcoded default (path %q)", path)
	default:
	}
}

func TestSendWebhookPayloadDeliversWhenWebhookURLSet(t *testing.T) {
	received := make(chan WebhookPayload, 1)
	contentType := make(chan string, 1)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		contentType <- r.Header.Get("Content-Type")
		body, _ := io.ReadAll(r.Body)
		var p WebhookPayload
		if err := json.Unmarshal(body, &p); err != nil {
			t.Errorf("unmarshal: %v", err)
		}
		received <- p
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	t.Setenv("WEBHOOK_URL", srv.URL)

	payload := WebhookPayload{
		Sender:   "alice@s.whatsapp.net",
		Content:  "play radio 4",
		ChatJID:  "abc@g.us",
		IsFromMe: false,
	}
	out := captureStdout(t, func() { sendWebhookPayload(payload) })

	if ct := <-contentType; ct != "application/json" {
		t.Errorf("Content-Type: want application/json, got %q", ct)
	}
	got := <-received
	if got != payload {
		t.Errorf("payload mismatch:\n got: %+v\nwant: %+v", got, payload)
	}
	if !strings.Contains(out, "Webhook sent") {
		t.Errorf("expected success log, got %q", out)
	}
}
