package main

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"testing"
	"time"

	"go.mau.fi/whatsmeow/store"
)

type versionHarness struct {
	r       *radioboxVersionRefresher
	current store.WAVersionContainer
	latest  store.WAVersionContainer
	err     error
	fetches int
	clock   time.Time
	logs    []string
}

func newVersionHarness(current, latest store.WAVersionContainer) *versionHarness {
	h := &versionHarness{current: current, latest: latest, clock: time.Date(2026, 11, 12, 9, 0, 0, 0, time.UTC)}
	h.r = &radioboxVersionRefresher{
		fetch: func(ctx context.Context) (store.WAVersionContainer, error) {
			h.fetches++
			return h.latest, h.err
		},
		get:         func() store.WAVersionContainer { return h.current },
		set:         func(v store.WAVersionContainer) { h.current = v },
		now:         func() time.Time { return h.clock },
		logf:        func(f string, a ...interface{}) { h.logs = append(h.logs, fmt.Sprintf(f, a...)) },
		minInterval: radioboxVersionMinInterval,
	}
	return h
}

func (h *versionHarness) hasLog(s string) bool {
	for _, l := range h.logs {
		if strings.Contains(l, s) {
			return true
		}
	}
	return false
}

func signalled(ch chan bool) bool {
	select {
	case <-ch:
		return true
	default:
		return false
	}
}

var (
	baked = store.WAVersionContainer{2, 3000, 1049558099}
	newer = store.WAVersionContainer{2, 3000, 1050000000}
	older = store.WAVersionContainer{2, 3000, 1040847988}
)

func TestClientOutdatedNewerVersionSetsAndReconnects(t *testing.T) {
	h := newVersionHarness(baked, newer)
	ch := make(chan bool, 1)
	h.r.OnClientOutdated(context.Background(), ch)
	if h.current != newer {
		t.Fatalf("version = %v, want %v", h.current, newer)
	}
	if !signalled(ch) {
		t.Fatal("expected reconnect signal")
	}
	want := "radiobox whatsapp client_outdated refreshed=" + baked.String() + "→" + newer.String()
	if !h.hasLog(want) {
		t.Fatalf("missing log %q in %v", want, h.logs)
	}
}

func TestClientOutdatedSameOrOlderNoReconnect(t *testing.T) {
	for _, latest := range []store.WAVersionContainer{baked, older} {
		h := newVersionHarness(baked, latest)
		ch := make(chan bool, 1)
		h.r.OnClientOutdated(context.Background(), ch)
		if h.current != baked {
			t.Fatalf("latest %v: version changed to %v", latest, h.current)
		}
		if signalled(ch) {
			t.Fatalf("latest %v: unexpected reconnect", latest)
		}
	}
}

func TestClientOutdatedFetchErrorKeepsBakedVersion(t *testing.T) {
	h := newVersionHarness(baked, store.WAVersionContainer{})
	h.err = errors.New("dial tcp: no route")
	ch := make(chan bool, 1)
	h.r.OnClientOutdated(context.Background(), ch)
	if h.current != baked {
		t.Fatalf("version changed to %v", h.current)
	}
	if signalled(ch) {
		t.Fatal("unexpected reconnect")
	}
	if !h.hasLog("radiobox whatsapp client_outdated refresh_failed reason=dial tcp: no route") {
		t.Fatalf("missing refresh_failed log in %v", h.logs)
	}
}

func TestRefreshRateLimitedToOncePerTenMinutes(t *testing.T) {
	h := newVersionHarness(baked, baked)
	h.r.Refresh(context.Background(), "startup")
	h.latest = newer
	h.clock = h.clock.Add(10*time.Minute - time.Second)
	ch := make(chan bool, 1)
	h.r.OnClientOutdated(context.Background(), ch)
	if h.fetches != 1 || h.current != baked || signalled(ch) {
		t.Fatalf("at +9m59s: fetches=%d version=%v, want 1 fetch and no change", h.fetches, h.current)
	}
	h.clock = h.clock.Add(time.Second)
	h.r.OnClientOutdated(context.Background(), ch)
	if h.fetches != 2 || h.current != newer || !signalled(ch) {
		t.Fatalf("at +10m: fetches=%d version=%v, want refresh + reconnect", h.fetches, h.current)
	}
}

func TestStartupRefreshAdoptsNewerVersion(t *testing.T) {
	h := newVersionHarness(baked, newer)
	if !h.r.Refresh(context.Background(), "startup") || h.current != newer {
		t.Fatalf("startup refresh: version=%v", h.current)
	}
}
