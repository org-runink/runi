package barn

import (
	"context"
	"errors"
	"testing"
	"time"
)

// noLaterLog runs after a reader found log v absent. If a writer committed v
// and then v+1 in the meantime, v+1 is present and so, by now, is v: v is
// written before v+1 and the log is append-only. That is not a hole, and the
// second look at v is what says so.
func TestNoLaterLogToleratesAWriterCommittingBetweenTheReads(t *testing.T) {
	ctx := context.Background()
	mem := NewMemStore()
	tb, err := Open(mem, "acme", "events")
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	for _, v := range []int64{5, 6} {
		if err := mem.PutIfAbsent(ctx, tb.logKey(v), []byte("{}")); err != nil {
			t.Fatalf("seed v%d: %v", v, err)
		}
	}
	if err := tb.noLaterLog(ctx, 5); err != nil {
		t.Fatalf("a v that has appeared since the first miss is not a gap: %v", err)
	}
}

// A v that is still absent while v+1 exists is a real hole and stays corrupt.
func TestNoLaterLogStillReportsARealGap(t *testing.T) {
	ctx := context.Background()
	mem := NewMemStore()
	tb, err := Open(mem, "acme", "events")
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	if err := mem.PutIfAbsent(ctx, tb.logKey(6), []byte("{}")); err != nil {
		t.Fatalf("seed v6: %v", err)
	}
	if err := tb.noLaterLog(ctx, 5); !errors.Is(err, ErrCorrupt) {
		t.Fatalf("v5 missing with v6 present must be ErrCorrupt, got %v", err)
	}
}

// If the second look at v fails for a reason other than "not found", the answer
// is that read error, not a verdict on the log: neither a gap nor a clean head.
func TestNoLaterLogReportsAFailedReReadOfV(t *testing.T) {
	ctx := context.Background()
	mem := NewMemStore()
	kf := &keyFaults{inner: mem}
	tb, err := Open(kf, "acme", "events")
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	if err := mem.PutIfAbsent(ctx, tb.logKey(6), []byte("{}")); err != nil {
		t.Fatalf("seed v6: %v", err)
	}
	boom := errors.New("backend unavailable")
	kf.failGet("00000000000000000005.json", boom)
	err = tb.noLaterLog(ctx, 5)
	if !errors.Is(err, boom) {
		t.Fatalf("a failed re-read of v5 must surface its error, got %v", err)
	}
	if errors.Is(err, ErrCorrupt) {
		t.Fatalf("a read failure is not corruption: %v", err)
	}
}

// A context cancelled WHILE the backoff waits ends the wait with its own error.
// The delay is a random draw up to a day, so the timer is, for all practical
// purposes, never the case that fires first.
func TestBackoffEndsWhenTheContextIsCancelledDuringTheWait(t *testing.T) {
	tb, err := Open(NewMemStore(), "acme", "events")
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	tb.cfg.backoffBase = 24 * time.Hour
	tb.cfg.backoffMax = 24 * time.Hour
	ctx, cancel := context.WithCancel(context.Background())
	time.AfterFunc(20*time.Millisecond, cancel)
	start := time.Now()
	if err := tb.backoff(ctx, 1000); !errors.Is(err, context.Canceled) {
		t.Fatalf("a wait cut short by cancel must return context.Canceled, got %v", err)
	}
	if time.Since(start) > 10*time.Second {
		t.Fatalf("the wait was not cut short: %v", time.Since(start))
	}
}
