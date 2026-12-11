// SPDX-License-Identifier: Apache-2.0

package barn

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"math"
	"math/rand/v2"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/org-runink/runi/avro"
)

const (
	opAppend  = "append"
	opCompact = "compact"
)

// fileEntry describes one live data file.
type fileEntry struct {
	Path   string `json:"path"`
	Rows   int64  `json:"rows"`
	MinKey string `json:"minKey"`
	MaxKey string `json:"maxKey"`
	Bytes  int64  `json:"bytes"`
	Dels   int64  `json:"dels,omitempty"`
	// Version is the commit that added the file. It is implied by the log entry
	// that carries the add, so it is not serialised there; checkpoints store it.
	Version int64 `json:"-"`
}

// logEntry is one _log/%020d.json commit.
type logEntry struct {
	Version int64       `json:"version"`
	Parent  int64       `json:"parent"`
	TS      int64       `json:"ts"` // unix µs, writer's clock
	Writer  string      `json:"writer"`
	Add     []fileEntry `json:"add"`
	Remove  []string    `json:"remove"`
	Op      string      `json:"op"`
}

// state is the live file set at one version. Once built it is never mutated —
// apply works on a clone — so it can be cached and shared by snapshots.
type state struct {
	version int64
	files   map[string]fileEntry

	// sortedFiles' answer, computed once. A state is immutable, so the order
	// cannot go stale; every read of the table asks for it, and sorting the
	// whole live file set per Scan, per Get and per Compact plan is work the
	// answer to which never changes.
	sortOnce sync.Once
	sorted   []fileEntry
}

func emptyState() *state { return &state{files: map[string]fileEntry{}} }

func (s *state) clone() *state {
	// A fresh zero sync.Once: the clone is about to be mutated by apply, so it
	// must compute its own order rather than inherit the original's.
	return &state{version: s.version, files: maps.Clone(s.files)}
}

// sortedFiles returns the live files in the order they were committed. The
// slice is shared with every other caller and memoised, so callers read it and
// never write to it.
//
// The order is the commit Version, not the path. A data file is named for the
// microsecond it was created, so sorting by path USUALLY gives commit order —
// and silently stops doing so the moment two files share a timestamp, because
// the rest of the name is random. That is not a theoretical window: it depends
// on the platform's clock granularity, which on Windows is between 0.5 ms and
// 15.6 ms, so a fast writer puts several commits inside one tick and they come
// back in random order. Version is assigned by the log and is exactly the
// sequence we mean, so it holds however quick the writer is and however coarse
// the clock. Path breaks ties within a single commit, which keeps the result
// deterministic rather than map-order.
func (s *state) sortedFiles() []fileEntry {
	s.sortOnce.Do(func() {
		out := make([]fileEntry, 0, len(s.files))
		for _, f := range s.files {
			out = append(out, f)
		}
		sort.Slice(out, func(i, j int) bool {
			if out[i].Version != out[j].Version {
				return out[i].Version < out[j].Version
			}
			return out[i].Path < out[j].Path
		})
		s.sorted = out
	})
	return s.sorted
}

// apply returns the state after e, leaving s untouched. It refuses entries that
// do not chain.
func (s *state) apply(e *logEntry) (*state, error) {
	n := s.clone()
	if err := n.applyHere(e); err != nil {
		return nil, err
	}
	return n, nil
}

// applyHere applies e to s IN PLACE. It is for a state no one else can see yet
// — a clone being caught up by a replay — because a state that someone has
// read is immutable by contract: a snapshot taken at an old version must never
// change, and a cached head must not change under a concurrent reader. A
// failed call leaves s half-applied and fit only to be discarded.
//
// Replaying in place is what keeps a cold read linear in the log it replays.
// Cloning the whole live file set per entry made catching up n commits cost
// n²/2 map inserts, which is exactly the shape of cost that is invisible on a
// short log and ruinous on a long one.
func (s *state) applyHere(e *logEntry) error {
	if e.Version != s.version+1 || e.Parent != s.version {
		return fmt.Errorf("%w: entry v%d (parent %d) does not follow v%d", ErrCorrupt, e.Version, e.Parent, s.version)
	}
	s.version = e.Version
	for _, p := range e.Remove {
		if _, ok := s.files[p]; !ok {
			return fmt.Errorf("%w: v%d removes %s, which is not live", ErrCorrupt, e.Version, p)
		}
		delete(s.files, p)
	}
	for _, f := range e.Add {
		if _, ok := s.files[f.Path]; ok || !strings.HasPrefix(f.Path, "data/") {
			return fmt.Errorf("%w: v%d adds %s twice or outside data/", ErrCorrupt, e.Version, f.Path)
		}
		f.Version = e.Version
		s.files[f.Path] = f
	}
	return nil
}

func (t *Table) logKey(v int64) string { return fmt.Sprintf("%s_log/%020d.json", t.root, v) }
func (t *Table) checkpointKey(v int64) string {
	return fmt.Sprintf("%s_checkpoint/%020d.avro", t.root, v)
}
func (t *Table) lastKey() string { return t.root + "_checkpoint/_last" }

// listVersions lists dir (under the table root) and returns the versions of
// objects named %020d<ext>, ascending. Other names are ignored.
func (t *Table) listVersions(ctx context.Context, dir, ext string) ([]int64, error) {
	keys, err := t.st.List(ctx, t.root+dir)
	if err != nil {
		return nil, fmt.Errorf("barn: list %s: %w", dir, err)
	}
	var out []int64
	for _, k := range keys {
		name, ok := strings.CutSuffix(strings.TrimPrefix(k, t.root+dir), ext)
		if !ok || len(name) != 20 {
			continue
		}
		v, err := strconv.ParseInt(name, 10, 64)
		if err != nil || v <= 0 {
			continue
		}
		out = append(out, v)
	}
	sort.Slice(out, func(i, j int) bool { return out[i] < out[j] })
	return out, nil
}

func (t *Table) readObject(ctx context.Context, key string) ([]byte, error) {
	rc, err := t.st.Get(ctx, key)
	if err != nil {
		return nil, err
	}
	defer rc.Close()
	return io.ReadAll(rc)
}

func (t *Table) readLog(ctx context.Context, v int64) (*logEntry, error) {
	body, err := t.readObject(ctx, t.logKey(v))
	if err != nil {
		return nil, fmt.Errorf("barn: read log v%d: %w", v, err)
	}
	var e logEntry
	if err := json.Unmarshal(body, &e); err != nil {
		return nil, fmt.Errorf("%w: log v%d: %v", ErrCorrupt, v, err)
	}
	if e.Version != v {
		return nil, fmt.Errorf("%w: log object v%d says version %d", ErrCorrupt, v, e.Version)
	}
	return &e, nil
}

// loadState returns the state at target (-1 = head).
//
// The base it replays from is the newest of (this handle's cached head, the
// checkpoint the _last hint names — or, for time travel, the newest checkpoint
// ≤ target). It then reads the log forward from there, and the first version
// that is not there is one past the head.
//
// THE LOG IS NEVER LISTED. Head discovery used to be a LIST of _log/, and log
// entries are never deleted, so every read of a table paid for every commit the
// table had ever had: thousands of keys, several pages, on each Get and Scan.
// Reading forward costs what the replay already cost plus one miss. It is
// correct because versions are dense (each commit is the atomic create of
// head+1) and a returned PutIfAbsent is readable by a later Get. A missing or
// stale hint or checkpoint still only costs replay, never correctness.
//
// A gap — an entry missing while a later one exists — can only come from
// something outside this package deleting log objects. The version after the
// first miss is read too, so a gap is reported as ErrCorrupt instead of being
// read as the head, where the next commit would fill it and splice old history
// onto new.
func (t *Table) loadState(ctx context.Context, target int64) (*state, error) {
	atHead := target < 0
	base := emptyState()
	t.mu.Lock()
	if c := t.cache; c != nil && (atHead || c.version <= target) {
		base = c
	}
	t.mu.Unlock()

	cpTarget := target
	if atHead {
		cpTarget = math.MaxInt64
	}
	cp, err := t.bestCheckpoint(ctx, cpTarget, atHead)
	if err != nil {
		return nil, err
	}
	if cp > base.version {
		s, err := t.readCheckpoint(ctx, cp)
		switch {
		case err == nil:
			base = s
		case errors.Is(err, ErrNotFound), errors.Is(err, ErrCorrupt):
			// A checkpoint that is missing or does not decode is skipped:
			// replay from the older base is still correct.
		default:
			// The store failed. Falling back would hide that and quietly turn
			// every read into a replay of the whole log.
			return nil, fmt.Errorf("barn: read checkpoint v%d: %w", cp, err)
		}
	}

	s := base
	for v := s.version + 1; atHead || v <= target; v++ {
		e, err := t.readLog(ctx, v)
		if errors.Is(err, ErrNotFound) {
			if gerr := t.noLaterLog(ctx, v); gerr != nil {
				return nil, gerr
			}
			if atHead {
				break
			}
			return nil, fmt.Errorf("%w: v%d (head is v%d)", ErrNoVersion, target, v-1)
		}
		if err != nil {
			return nil, err
		}
		if s == base {
			s = base.clone() // base is shared; the replay's own copy is not
		}
		if err := s.applyHere(e); err != nil {
			return nil, err
		}
	}
	if atHead {
		t.remember(s)
	}
	return s, nil
}

// noLaterLog checks that v, which is not in the log, is past the head rather
// than a hole in it: v+1 must not be there either.
func (t *Table) noLaterLog(ctx context.Context, v int64) error {
	_, err := t.readObject(ctx, t.logKey(v+1))
	switch {
	case errors.Is(err, ErrNotFound):
		return nil
	case err != nil:
		return fmt.Errorf("barn: read log v%d: %w", v+1, err)
	default:
		// v+1 exists. Logs are append-only and v is written before v+1, so a writer that
		// committed v and v+1 between our two reads makes v appear late, not missing.
		// Look at v once more; only a v that is STILL absent is a hole.
		_, gerr := t.readObject(ctx, t.logKey(v))
		if gerr == nil {
			return nil
		}
		if !errors.Is(gerr, ErrNotFound) {
			return fmt.Errorf("barn: read log v%d: %w", v, gerr)
		}
		return fmt.Errorf("%w: log v%d is missing but v%d exists (gap in the log)", ErrCorrupt, v, v+1)
	}
}

func (t *Table) remember(s *state) {
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.cache == nil || s.version > t.cache.version {
		t.cache = s
	}
}

// speculativeHead returns the state this handle may commit on top of without
// re-reading the log, or nil. It is set only by a commit this handle won: that
// is the one thing that proves the handle was at the head, and the proof is
// still good now unless someone else has committed since — which the atomic
// create, not this guess, is what detects.
func (t *Table) speculativeHead() *state {
	t.mu.Lock()
	defer t.mu.Unlock()
	if !t.atHead {
		return nil
	}
	return t.cache
}

// wonVersion records that this handle published s, so the next commit may
// speculate on it.
func (t *Table) wonVersion(s *state) {
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.cache == nil || s.version > t.cache.version {
		t.cache = s
	}
	t.atHead = true
}

// lostSpeculation records that the guessed version was already taken, so the
// next commit reads the head properly instead of guessing again.
func (t *Table) lostSpeculation() {
	t.mu.Lock()
	t.atHead = false
	t.mu.Unlock()
}

// bestCheckpoint picks the checkpoint to start from, 0 for none. At the head it
// trusts the _last hint if it is present, parses, and is ≤ target; otherwise
// (and for time travel) it lists _checkpoint/.
//
// The hint is advisory, so a hint that does not exist (ErrNotFound) or does
// not parse only means falling back to the listing. A store that fails to
// answer is different: it is returned, because treating it as "no
// checkpoint" would silently replay the whole log on every read.
func (t *Table) bestCheckpoint(ctx context.Context, target int64, atHead bool) (int64, error) {
	if atHead {
		v, ok, err := t.readHint(ctx)
		if err != nil {
			return 0, err
		}
		if ok && v > 0 && v <= target {
			return v, nil
		}
	}
	cps, err := t.listVersions(ctx, "_checkpoint/", ".avro")
	if err != nil {
		return 0, err
	}
	var best int64
	for _, v := range cps {
		if v <= target {
			best = v
		}
	}
	return best, nil
}

// readHint reads the _checkpoint/_last hint. ok is false when there is no
// hint or it does not parse; err is non-nil only when the store failed.
func (t *Table) readHint(ctx context.Context) (v int64, ok bool, err error) {
	body, err := t.readObject(ctx, t.lastKey())
	if errors.Is(err, ErrNotFound) {
		return 0, false, nil
	}
	if err != nil {
		return 0, false, fmt.Errorf("barn: read checkpoint hint: %w", err)
	}
	v, err = strconv.ParseInt(strings.TrimSpace(string(body)), 10, 64)
	return v, err == nil, nil
}

const checkpointSchema = `{"type":"record","name":"CheckpointFile","namespace":"org.runink.store.barn","fields":[` +
	`{"name":"path","type":"string"},{"name":"rows","type":"long"},` +
	`{"name":"minKey","type":"string"},{"name":"maxKey","type":"string"},` +
	`{"name":"bytes","type":"long"},{"name":"dels","type":"long"},{"name":"version","type":"long"}]}`

func marshalCP(e *avro.Encoder, f fileEntry) {
	e.String(f.Path)
	e.Long(f.Rows)
	e.String(f.MinKey)
	e.String(f.MaxKey)
	e.Long(f.Bytes)
	e.Long(f.Dels)
	e.Long(f.Version)
}

func unmarshalCP(d *avro.Decoder) (fileEntry, error) {
	var f fileEntry
	var err error
	if f.Path, err = d.String(); err != nil {
		return f, err
	}
	if f.Rows, err = d.Long(); err != nil {
		return f, err
	}
	if f.MinKey, err = d.String(); err != nil {
		return f, err
	}
	if f.MaxKey, err = d.String(); err != nil {
		return f, err
	}
	if f.Bytes, err = d.Long(); err != nil {
		return f, err
	}
	if f.Dels, err = d.Long(); err != nil {
		return f, err
	}
	f.Version, err = d.Long()
	return f, err
}

func (t *Table) readCheckpoint(ctx context.Context, v int64) (*state, error) {
	body, err := t.readObject(ctx, t.checkpointKey(v))
	if err != nil {
		return nil, err
	}
	_, files, err := avro.ReadOCF(bytes.NewReader(body), unmarshalCP)
	if err != nil {
		return nil, fmt.Errorf("%w: checkpoint v%d: %v", ErrCorrupt, v, err)
	}
	s := &state{version: v, files: make(map[string]fileEntry, len(files))}
	for _, f := range files {
		if f.Version < 1 || f.Version > v {
			return nil, fmt.Errorf("%w: checkpoint v%d lists %s at v%d", ErrCorrupt, v, f.Path, f.Version)
		}
		s.files[f.Path] = f
	}
	return s, nil
}

// writeCheckpoint stores s as _checkpoint/<v>.avro and advances the hint. A
// concurrent writer of the same checkpoint is fine (same content, first wins).
func (t *Table) writeCheckpoint(ctx context.Context, s *state) error {
	var buf bytes.Buffer
	if err := writeCPOCF(&buf, checkpointSchema, avro.CodecDeflate, s.sortedFiles(), marshalCP); err != nil {
		return err
	}
	if err := t.st.PutIfAbsent(ctx, t.checkpointKey(s.version), buf.Bytes()); err != nil && !errors.Is(err, ErrExists) {
		return err
	}
	// The hint is advisory: only move it forward. A racing writer can still
	// move it back; readers then replay a little more. A missing or garbled
	// hint is replaced; a store that cannot say what the hint is fails the
	// checkpoint write rather than overwrite a hint it could not read.
	cur, ok, err := t.readHint(ctx)
	if err != nil {
		return err
	}
	if ok && cur >= s.version {
		return nil
	}
	return t.st.Put(ctx, t.lastKey(), []byte(strconv.FormatInt(s.version, 10)))
}

type action struct {
	op     string
	add    []fileEntry
	remove []string
}

// commit publishes a as the next log version. It retries lost races with
// jittered exponential backoff; a compaction whose removed files are no longer
// live returns ErrConflict for the caller to re-plan.
//
// # Why the head is guessed first
//
// Reading the head is a LIST of the whole log, so a commit that always reads it
// costs more the more commits a table has already taken — the hundredth commit
// of a run paying for the ninety-nine before it. A handle that has just won a
// version does not need to ask: versions are dense, so if version+1 does not
// exist then version IS the head. Guessing it and letting PutIfAbsent decide
// turns the uncontended case into one atomic create.
//
// The guess cannot publish a wrong version. Winning the create for v+1 proves
// no one else holds v+1, and therefore (density again) that nothing was
// committed after v: the cached state is the head state, the conflict check
// below ran against the real file set, and the entry's parent is right. Losing
// it costs one create and falls back to reading the head properly — which on
// an object store is still cheaper than the LIST it replaced.
func (t *Table) commit(ctx context.Context, a action) (int64, error) {
	if s := t.speculativeHead(); s != nil {
		v, won, err := t.attemptCommit(ctx, a, s)
		if err != nil || won {
			return v, err
		}
		t.lostSpeculation()
	}
	for attempt := 0; attempt < t.cfg.maxAttempts; attempt++ {
		if attempt > 0 {
			if err := t.backoff(ctx, attempt); err != nil {
				return 0, err
			}
		}
		s, err := t.loadState(ctx, -1)
		if err != nil {
			return 0, err
		}
		v, won, err := t.attemptCommit(ctx, a, s)
		if err != nil || won {
			return v, err
		}
	}
	return 0, fmt.Errorf("%w after %d attempts", ErrRetriesExhausted, t.cfg.maxAttempts)
}

// attemptCommit tries to publish a as the version after s. won=false with a nil
// error means the version was already taken and the caller should re-read the
// head; everything else is final.
func (t *Table) attemptCommit(ctx context.Context, a action, s *state) (int64, bool, error) {
	for _, f := range a.add {
		if created, ok := dataFileCreated(f.Path); ok && t.cfg.now().Sub(created) > MaxCommitAge {
			return 0, false, fmt.Errorf("%w: %s written %s ago", ErrStaleCommit, f.Path, t.cfg.now().Sub(created))
		}
	}
	for _, p := range a.remove {
		if _, ok := s.files[p]; !ok {
			return 0, false, fmt.Errorf("%w: %s already removed by v≤%d", ErrConflict, p, s.version)
		}
	}
	e := &logEntry{
		Version: s.version + 1, Parent: s.version, TS: t.cfg.now().UnixMicro(),
		Writer: t.writer, Add: a.add, Remove: a.remove, Op: a.op,
	}
	if e.Add == nil {
		e.Add = []fileEntry{}
	}
	if e.Remove == nil {
		e.Remove = []string{}
	}
	body, err := marshalLogEntry(e)
	if err != nil {
		// Not reachable: logEntry is strings, ints and slices of those.
		// Checked rather than ignored because the day someone adds a field
		// that cannot be marshalled, this must fail the commit rather than
		// write an empty log object.
		return 0, false, err
	}
	err = t.st.PutIfAbsent(ctx, t.logKey(e.Version), body)
	if errors.Is(err, ErrExists) {
		return 0, false, nil // lost the race: the caller re-reads the head
	}
	if err != nil {
		return 0, false, fmt.Errorf("barn: commit v%d: %w", e.Version, err)
	}
	next, err := s.apply(e)
	if err != nil {
		return 0, false, err // cannot happen: e was built from s
	}
	t.wonVersion(next)
	if k := t.cfg.checkpointEvery; k > 0 && next.version%k == 0 {
		cpErr := t.writeCheckpoint(ctx, next)
		t.mu.Lock()
		t.cpErr = cpErr
		t.mu.Unlock()
	}
	return next.version, true, nil
}

func (t *Table) backoff(ctx context.Context, attempt int) error {
	// A cancelled context returns its own error without waiting. Without this
	// check the jittered delay can be a few nanoseconds, so the timer is already
	// ready when select runs, and select picks among ready cases at random: a
	// cancelled caller was then sometimes told nil and retried.
	if err := ctx.Err(); err != nil {
		return err
	}
	d := t.cfg.backoffBase << min(attempt, 16)
	if d > t.cfg.backoffMax || d <= 0 {
		d = t.cfg.backoffMax
	}
	d = time.Duration(rand.Int64N(int64(d)) + 1) // full jitter
	timer := time.NewTimer(d)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-timer.C:
		return nil
	}
}

// writeCPOCF is avro.WriteOCF behind a variable, for the same reason as
// writeRowsOCF: the failure is real but unreachable from a caller, and a
// checkpoint that cannot be encoded must not be reported as written.
var writeCPOCF = avro.WriteOCF[fileEntry]

// marshalLogEntry serialises a log entry. It is a variable so the failure can
// be exercised: logEntry holds only strings, ints and slices of those today, so
// nothing a caller does makes this fail, but the commit must refuse rather than
// write an empty log object if that ever changes. An error that is returned and
// never run is not known to work.
var marshalLogEntry = func(e *logEntry) ([]byte, error) { return json.Marshal(e) }
