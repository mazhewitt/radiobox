// Radiobox patch: runtime WhatsApp Web version refresh (self-heal on 405).
//
// WhatsApp rejects clients advertising a stale web version with
// "Client outdated (405)". Upstream only logs events.ClientOutdated and never
// reconnects, so the bridge stayed alive-but-dead until someone bumped the
// whatsmeow pin. This refresher asks web.whatsapp.com for the current
// version (whatsmeow.GetLatestVersion) at startup and on a 405, adopts it if
// it is newer than the one in use, and signals the reconnect loop. Any fetch
// failure keeps the baked version (fail open). Refreshes are rate-limited.
//
// Wired into main.go by 0001-radiobox-hooks.patch. See
// .scratch/whatsapp-bridge-stability/06-client-outdated-405-silent-death.md.
//
// Greppable log lines (the Loki alert matches these verbatim):
//
//	radiobox whatsapp client_outdated refreshed=<old>→<new>
//	radiobox whatsapp client_outdated refresh_failed reason=<...>
package main

import (
	"context"
	"fmt"
	"net/http"
	"strings"
	"sync"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/store"
)

// radioboxVersionMinInterval bounds refreshes to at most one per window.
const radioboxVersionMinInterval = 10 * time.Minute

// radioboxVersionFetchTimeout bounds the GET of https://web.whatsapp.com/
// (whatsmeow.GetLatestVersion, ~40 KB). Measured 2026-11-12 from the laptop:
// ~50 ms (5 runs, max 0.39 s cold). Not measured on the Pi; its worst observed
// 2.4 GHz WiFi gateway RTT is ~120 ms (2026-09-23 Radio 4 stall), so a
// handful of round trips plus the body fits well inside 5 s. The startup
// refresh runs before the first Connect, so this is the most a boot with no
// network yet can delay connecting; on timeout the baked version is kept
// (fail open) and the bridge connects exactly as it did before this patch.
const radioboxVersionFetchTimeout = 5 * time.Second

// radioboxVersionRefresher holds every collaborator as an injectable field so
// tests never touch the network or the process-global whatsmeow version.
type radioboxVersionRefresher struct {
	fetch       func(ctx context.Context) (store.WAVersionContainer, error)
	get         func() store.WAVersionContainer
	set         func(store.WAVersionContainer)
	now         func() time.Time
	logf        func(format string, args ...interface{})
	minInterval time.Duration

	mu      sync.Mutex
	last    time.Time
	hasLast bool
}

// newRadioboxVersionRefresher wires the real whatsmeow collaborators.
func newRadioboxVersionRefresher() *radioboxVersionRefresher {
	httpClient := &http.Client{Timeout: radioboxVersionFetchTimeout}
	return &radioboxVersionRefresher{
		fetch: func(ctx context.Context) (store.WAVersionContainer, error) {
			v, err := whatsmeow.GetLatestVersion(ctx, httpClient)
			if err != nil {
				return store.WAVersionContainer{}, err
			}
			if v == nil {
				return store.WAVersionContainer{}, fmt.Errorf("empty version")
			}
			return *v, nil
		},
		get:         store.GetWAVersion,
		set:         store.SetWAVersion,
		now:         time.Now,
		logf:        func(format string, args ...interface{}) { fmt.Printf(format+"\n", args...) },
		minInterval: radioboxVersionMinInterval,
	}
}

// Refresh fetches the current WhatsApp Web version and adopts it when newer.
// trigger names the log prefix ("startup" or "client_outdated"). It returns
// true only when a newer version was set. Fetch errors, rate-limited calls
// and same/older versions leave the version in use untouched.
func (r *radioboxVersionRefresher) Refresh(ctx context.Context, trigger string) bool {
	r.mu.Lock()
	now := r.now()
	if r.hasLast && now.Sub(r.last) < r.minInterval {
		r.mu.Unlock()
		r.logf("radiobox whatsapp %s refresh_skipped reason=rate_limited", trigger)
		return false
	}
	r.last = now
	r.hasLast = true
	r.mu.Unlock()

	current := r.get()
	latest, err := r.fetch(ctx)
	if err != nil {
		reason := strings.ReplaceAll(err.Error(), "\n", " ")
		r.logf("radiobox whatsapp %s refresh_failed reason=%s", trigger, reason)
		return false
	}
	if latest.IsZero() {
		r.logf("radiobox whatsapp %s refresh_failed reason=empty_version", trigger)
		return false
	}
	if !current.LessThan(latest) {
		r.logf("radiobox whatsapp %s refresh_unchanged version=%s latest=%s", trigger, current, latest)
		return false
	}
	r.set(latest)
	r.logf("radiobox whatsapp %s refreshed=%s→%s", trigger, current, latest)
	return true
}

// OnClientOutdated handles events.ClientOutdated: refresh and, when a newer
// version was adopted, signal the bridge's reconnect loop (non-blocking, the
// channel already holding a signal is as good as sending one).
func (r *radioboxVersionRefresher) OnClientOutdated(ctx context.Context, reconnect chan<- bool) {
	if !r.Refresh(ctx, "client_outdated") {
		return
	}
	select {
	case reconnect <- true:
	default:
	}
}
