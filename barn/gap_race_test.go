package barn

import (
	"context"
	"errors"
	"testing"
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
