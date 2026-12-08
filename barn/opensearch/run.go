// SPDX-License-Identifier: Apache-2.0

package opensearch

import (
	"context"
	"errors"
	"fmt"
	"strconv"
	"sync"
	"time"

	"github.com/org-runink/runi/barn"
)

// Cursor remembers how far a table has been indexed: the commit version up to
// which every change is in the index. Load returns 0 for a cursor that has
// never been saved, which indexes the table from its first change.
type Cursor interface {
	Load(ctx context.Context) (int64, error)
	Save(ctx context.Context, version int64) error
}

// MemCursor keeps the cursor in memory. It is for tests and for indexes that
// are cheap to rebuild from the start; a restart begins again at version 0,
// which is safe because writes are idempotent.
type MemCursor struct {
	mu sync.Mutex
	v  int64
}

// Load implements [Cursor].
func (c *MemCursor) Load(context.Context) (int64, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.v, nil
}

// Save implements [Cursor].
func (c *MemCursor) Save(_ context.Context, v int64) error {
	c.mu.Lock()
	c.v = v
	c.mu.Unlock()
	return nil
}

// TableCursor keeps the cursor as one row of a Barn table, so it lives on the
// same object store as the data and survives a restart of the indexer. Use a
// table other than the one being indexed.
type TableCursor struct {
	Table *barn.Table
	// Key is the row key, for example "opensearch/orders". One table can hold
	// the cursors of many indexes.
	Key string
}

// Load implements [Cursor].
func (c TableCursor) Load(ctx context.Context) (int64, error) {
	rec, ok, err := c.Table.Get(ctx, c.Key)
	if err != nil || !ok {
		return 0, err
	}
	v, err := strconv.ParseInt(string(rec.Payload), 10, 64)
	if err != nil || v < 0 {
		return 0, fmt.Errorf("opensearch: cursor row %q holds %q, not a version", c.Key, rec.Payload)
	}
	return v, nil
}

// Save implements [Cursor].
func (c TableCursor) Save(ctx context.Context, v int64) error {
	_, err := c.Table.Put(ctx, barn.Row{Key: c.Key, Payload: []byte(strconv.FormatInt(v, 10))})
	return err
}

// Run keeps the index in step with t until ctx ends: it loads the cursor,
// takes the table's latest snapshot, syncs, saves the cursor, and then waits
// every before looking again. A failed pass is passed to onSync (which may be
// nil) and retried after the wait; only a cancelled context ends Run, with its
// error.
func (ix *Indexer) Run(ctx context.Context, t *barn.Table, prefix string, cur Cursor, every time.Duration, onSync func(Report, error)) error {
	if every <= 0 {
		return errors.New("opensearch: Run needs a positive interval")
	}
	for {
		rep, err := ix.runOnce(ctx, t, prefix, cur)
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if onSync != nil {
			onSync(rep, err)
		}
		if err := ix.cfg.Sleep(ctx, every); err != nil {
			return err
		}
	}
}

func (ix *Indexer) runOnce(ctx context.Context, t *barn.Table, prefix string, cur Cursor) (Report, error) {
	after, err := cur.Load(ctx)
	if err != nil {
		return Report{}, fmt.Errorf("opensearch: load cursor: %w", err)
	}
	snap, err := t.Latest(ctx)
	if err != nil {
		return Report{From: after, To: after}, fmt.Errorf("opensearch: open snapshot: %w", err)
	}
	rep, err := ix.Sync(ctx, snap, prefix, after)
	if err != nil {
		return rep, err
	}
	if rep.To != after {
		if err := cur.Save(ctx, rep.To); err != nil {
			return rep, fmt.Errorf("opensearch: save cursor: %w", err)
		}
	}
	return rep, nil
}
