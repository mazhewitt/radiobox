// Radiobox patch: outbound webhook for inbound WhatsApp text messages.
//
// When WHATSAPP_INBOUND_WEBHOOK_URL is set, the bridge POSTs every text
// message it observes to that URL with an exponential-backoff retry
// policy. Distinct from the upstream `WEBHOOK_URL` path (webhook.go),
// which uses a different payload shape and no retry — we keep both.
//
// Upstream's path is byte-identical to upstream WHEN `WEBHOOK_URL` is set.
// It no longer falls through to upstream's hardcoded
// http://localhost:8769/whatsapp/webhook when the variable is unset, which
// is the one deliberate divergence: Radiobox never sets `WEBHOOK_URL`, so
// that fallback POSTed to a dead port for every forwarded message and filled
// the journal (and Loki) with "connection refused". See
// radiobox_webhook_gate_test.go and
// .scratch/whatsapp-bridge-stability/04-upstream-webhook-default-noise.md.
//
// Wired into the upstream message-handling path by a one-line patch in
// main.go's handleMessage (see deploy/whatsapp/patches/0001-radiobox-hooks.patch).
//
// See openspec/changes/add-whatsapp-control/specs/whatsapp-control/spec.md
// — "Requirement: The WhatsApp bridge pushes inbound messages to the
// orchestrator over a webhook".
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"os"
	"time"
)

// radioboxWebhookClient is independent of the upstream `webhookClient`
// (webhook.go). 5s per-attempt timeout per design.md D7.
var radioboxWebhookClient = &http.Client{Timeout: 5 * time.Second}

// RadioboxInboundPayload is the JSON body the orchestrator's
// `POST /whatsapp/inbound` handler expects. Snake-case keys match the
// Rust `InboundPayload` deserializer in `whatsapp_inbound.rs`.
type RadioboxInboundPayload struct {
	ChatJID   string `json:"chat_jid"`
	SenderJID string `json:"sender_jid"`
	MessageID string `json:"message_id"`
	Text      string `json:"text"`
	Timestamp string `json:"timestamp"`
}

// radioboxBackoffSchedule is the retry schedule per design.md D7:
// 1s, 2s, 5s, 10s — max 4 attempts (one initial + 3 retries),
// ~18s of wall clock across all attempts.
var radioboxBackoffSchedule = []time.Duration{
	1 * time.Second,
	2 * time.Second,
	5 * time.Second,
	10 * time.Second,
}

// radioboxDeliver POSTs `payload` to `url`. Returns nil on first 2xx;
// retries on 5xx / network error per the backoff schedule; logs a final
// error and returns it after the schedule is exhausted. 4xx is logged
// at warn level and NOT retried (per design.md D7).
//
// `sleep` is parameterised so tests can pass a no-op or fast-fwd
// implementation; production callers pass `time.Sleep`.
func radioboxDeliver(
	ctx context.Context,
	client *http.Client,
	url string,
	payload RadioboxInboundPayload,
	sleep func(time.Duration),
	logf func(format string, args ...interface{}),
) error {
	body, err := json.Marshal(payload)
	if err != nil {
		return fmt.Errorf("marshal inbound payload: %w", err)
	}

	var lastErr error
	for attempt := 0; attempt < len(radioboxBackoffSchedule); attempt++ {
		req, reqErr := http.NewRequestWithContext(
			ctx, http.MethodPost, url, bytes.NewReader(body),
		)
		if reqErr != nil {
			return fmt.Errorf("build inbound request: %w", reqErr)
		}
		req.Header.Set("Content-Type", "application/json")

		resp, sendErr := client.Do(req)
		if sendErr == nil {
			status := resp.StatusCode
			_ = resp.Body.Close()
			if status >= 200 && status < 300 {
				return nil
			}
			if status >= 400 && status < 500 {
				logf("inbound webhook: orchestrator returned %d (4xx) — not retrying", status)
				return fmt.Errorf("orchestrator returned %d", status)
			}
			lastErr = fmt.Errorf("orchestrator returned %d", status)
		} else {
			lastErr = sendErr
		}

		// 5xx or network error — back off and retry, unless this was the
		// last attempt.
		if attempt < len(radioboxBackoffSchedule)-1 {
			delay := radioboxBackoffSchedule[attempt]
			logf("inbound webhook: attempt %d failed (%v); retrying in %v",
				attempt+1, lastErr, delay)
			sleep(delay)
		}
	}
	logf("inbound webhook: dropping message after %d attempts (last error: %v)",
		len(radioboxBackoffSchedule), lastErr)
	return lastErr
}

// RadioboxSendInbound is called from main.go's handleMessage AFTER
// content is extracted. No-op when WHATSAPP_INBOUND_WEBHOOK_URL is
// unset. Silently drops non-text events (caller is responsible for
// passing text="" when the message is non-text — we early-return).
//
// Returns immediately; delivery runs in a goroutine so message
// processing stays non-blocking. Failures are logged, not surfaced.
func RadioboxSendInbound(payload RadioboxInboundPayload) {
	url := os.Getenv("WHATSAPP_INBOUND_WEBHOOK_URL")
	if url == "" {
		return
	}
	if payload.Text == "" {
		return
	}
	go func() {
		_ = radioboxDeliver(
			context.Background(),
			radioboxWebhookClient,
			url,
			payload,
			time.Sleep,
			func(format string, args ...interface{}) {
				fmt.Printf("[radiobox-inbound] "+format+"\n", args...)
			},
		)
	}()
}
