// SPDX-License-Identifier: Apache-2.0

package opensearch

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/org-runink/runi/barn"
)

// fake is a minimal OpenSearch _bulk endpoint with external_gte semantics.
type fake struct {
	mu       sync.Mutex
	docs     map[string]json.RawMessage // id -> document
	versions map[string]int64           // id -> current external version
	requests []string                   // raw bulk bodies
	queries  []url.Values
	auth     []string
	// failWhole returns a status (and Retry-After) to answer the nth request
	// (1-based) with, instead of processing it; 0 means process it.
	failWhole func(n int) (int, string)
	// failItem returns a status to report for an item instead of applying it.
	failItem func(id string, n int) int
}

func newFake() *fake {
	return &fake{docs: map[string]json.RawMessage{}, versions: map[string]int64{}}
}

func (f *fake) handler(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.auth = append(f.auth, r.Header.Get("Authorization"))
	f.queries = append(f.queries, r.URL.Query())
	if r.Method == http.MethodPut {
		if strings.HasSuffix(r.URL.Path, "/exists") {
			w.WriteHeader(400)
			fmt.Fprint(w, `{"error":{"type":"resource_already_exists_exception"}}`)
			return
		}
		fmt.Fprint(w, `{"acknowledged":true}`)
		return
	}
	var raw bytes.Buffer
	raw.ReadFrom(r.Body)
	f.requests = append(f.requests, raw.String())
	n := len(f.requests)
	if f.failWhole != nil {
		if st, ra := f.failWhole(n); st != 0 {
			if ra != "" {
				w.Header().Set("Retry-After", ra)
			}
			w.WriteHeader(st)
			return
		}
	}
	type meta struct {
		ID      string `json:"_id"`
		Version int64  `json:"version"`
		VType   string `json:"version_type"`
		Index   string `json:"_index"`
	}
	var items []string
	sc := bufio.NewScanner(&raw)
	sc.Buffer(make([]byte, 1<<20), 1<<24)
	for sc.Scan() {
		var m map[string]meta
		if err := json.Unmarshal(sc.Bytes(), &m); err != nil {
			w.WriteHeader(400)
			return
		}
		for action, mt := range m {
			var doc json.RawMessage
			if action == "index" {
				sc.Scan()
				doc = append(json.RawMessage(nil), sc.Bytes()...)
			}
			status := 200
			switch {
			case f.failItem != nil && f.failItem(mt.ID, n) != 0:
				status = f.failItem(mt.ID, n)
			case mt.VType != "external_gte" || mt.Index == "":
				status = 400
			case mt.Version < f.versions[mt.ID]:
				status = 409
			case action == "delete":
				if _, ok := f.docs[mt.ID]; !ok {
					status = 404
				}
				delete(f.docs, mt.ID)
				f.versions[mt.ID] = mt.Version
			default:
				f.docs[mt.ID] = doc
				f.versions[mt.ID] = mt.Version
			}
			errPart := ""
			if status == 400 {
				errPart = `,"error":{"type":"mapper_parsing_exception","reason":"bad field"}`
			}
			items = append(items, fmt.Sprintf(`{"%s":{"_id":%q,"status":%d%s}}`, action, mt.ID, status, errPart))
		}
	}
	fmt.Fprintf(w, `{"errors":false,"items":[%s]}`, strings.Join(items, ","))
}

func (f *fake) server(t *testing.T) *httptest.Server {
	s := httptest.NewServer(http.HandlerFunc(f.handler))
	t.Cleanup(s.Close)
	return s
}

func table(t *testing.T) *barn.Table {
	t.Helper()
	tb, err := barn.Open(barn.NewMemStore(), "acme", "orders")
	if err != nil {
		t.Fatal(err)
	}
	return tb
}

func noSleep(rec *[]time.Duration) func(context.Context, time.Duration) error {
	return func(ctx context.Context, d time.Duration) error {
		if rec != nil {
			*rec = append(*rec, d)
		}
		return ctx.Err()
	}
}

func mustIndexer(t *testing.T, cfg Config) *Indexer {
	t.Helper()
	ix, err := New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	return ix
}

func latest(t *testing.T, tb *barn.Table) *barn.Snapshot {
	t.Helper()
	s, err := tb.Latest(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func TestSyncIndexesPutsAndDeletes(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	srv := f.server(t)
	if _, err := tb.Put(ctx,
		barn.Row{Key: "o-1", Payload: []byte(`{"total":10}`)},
		barn.Row{Key: "o-2", Payload: []byte("plain text")},
		barn.Row{Key: "o-3", Payload: []byte{0xff, 0xfe, 0x00}}); err != nil {
		t.Fatal(err)
	}
	if _, err := tb.Delete(ctx, "o-2"); err != nil {
		t.Fatal(err)
	}
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "orders", Sleep: noSleep(nil)})
	rep, err := ix.Sync(ctx, latest(t, tb), "", 0)
	if err != nil {
		t.Fatal(err)
	}
	if rep.To != 2 || rep.From != 0 || rep.Indexed != 3 || rep.Deleted != 1 || rep.Conflicts != 0 || rep.Requests != 1 {
		t.Fatalf("report = %+v", rep)
	}
	if _, ok := f.docs["o-2"]; ok {
		t.Error("o-2 should be deleted")
	}
	var d struct {
		Key     string          `json:"key"`
		Version int64           `json:"version"`
		Payload json.RawMessage `json:"payload"`
	}
	if err := json.Unmarshal(f.docs["o-1"], &d); err != nil {
		t.Fatal(err)
	}
	if d.Key != "o-1" || d.Version != 1 || string(d.Payload) != `{"total":10}` {
		t.Errorf("doc o-1 = %s", f.docs["o-1"])
	}
	if !strings.Contains(string(f.docs["o-3"]), `"payload_b64":"//4A"`) {
		t.Errorf("binary payload not base64: %s", f.docs["o-3"])
	}
	if f.versions["o-1"] != 1<<24|0 || f.versions["o-3"] != 1<<24|2 {
		t.Errorf("external versions = %v", f.versions)
	}
}

func TestReplayIsIdempotentAndOldWritesLose(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	srv := f.server(t)
	tb.Put(ctx, barn.Row{Key: "k", Payload: []byte(`{"v":1}`)})
	tb.Put(ctx, barn.Row{Key: "k", Payload: []byte(`{"v":2}`)})
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Sleep: noSleep(nil)})
	if _, err := ix.Sync(ctx, latest(t, tb), "", 0); err != nil {
		t.Fatal(err)
	}
	rep, err := ix.Sync(ctx, latest(t, tb), "", 0) // a crash-and-replay from the start
	if err != nil {
		t.Fatal(err)
	}
	if rep.Conflicts != 1 || rep.Indexed != 1 { // version 1 loses (409), version 2 reapplies at the same version
		t.Errorf("replay report = %+v", rep)
	}
	if !strings.Contains(string(f.docs["k"]), `"v":2`) {
		t.Errorf("index must hold the newest write, got %s", f.docs["k"])
	}
}

func TestBatchingByRows(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	srv := f.server(t)
	var rows []barn.Row
	for i := 0; i < 25; i++ {
		rows = append(rows, barn.Row{Key: fmt.Sprintf("k%02d", i), Payload: []byte(`{}`)})
	}
	tb.Put(ctx, rows...)
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", BatchRows: 10, Sleep: noSleep(nil)})
	rep, err := ix.Sync(ctx, latest(t, tb), "", 0)
	if err != nil || rep.Requests != 3 || rep.Indexed != 25 {
		t.Fatalf("rep=%+v err=%v", rep, err)
	}
}

func TestPrefixAndNothingNew(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	srv := f.server(t)
	tb.Put(ctx, barn.Row{Key: "a/1", Payload: []byte(`{}`)}, barn.Row{Key: "b/1", Payload: []byte(`{}`)})
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Sleep: noSleep(nil)})
	rep, err := ix.Sync(ctx, latest(t, tb), "a/", 0)
	if err != nil || rep.Indexed != 1 || len(f.docs) != 1 {
		t.Fatalf("rep=%+v err=%v docs=%d", rep, err, len(f.docs))
	}
	rep, err = ix.Sync(ctx, latest(t, tb), "a/", rep.To)
	if err != nil || rep.Requests != 0 || rep.To != 1 {
		t.Fatalf("nothing new should send nothing: %+v %v", rep, err)
	}
}

func TestWholeRequestRetryHonoursRetryAfter(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	f.failWhole = func(n int) (int, string) {
		if n <= 2 {
			return http.StatusTooManyRequests, "3"
		}
		return 0, ""
	}
	srv := f.server(t)
	tb.Put(ctx, barn.Row{Key: "k", Payload: []byte(`{}`)})
	var waits []time.Duration
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Sleep: noSleep(&waits)})
	rep, err := ix.Sync(ctx, latest(t, tb), "", 0)
	if err != nil || rep.Retries != 2 || rep.Requests != 3 || rep.Indexed != 1 {
		t.Fatalf("rep=%+v err=%v", rep, err)
	}
	if len(waits) != 2 || waits[0] < 3*time.Second || waits[1] < 3*time.Second {
		t.Errorf("Retry-After of 3s not honoured: %v", waits)
	}
}

func TestOnlyRejectedItemsAreRetried(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	f.failItem = func(id string, n int) int {
		if id == "k2" && n == 1 {
			return http.StatusTooManyRequests
		}
		return 0
	}
	srv := f.server(t)
	tb.Put(ctx, barn.Row{Key: "k1", Payload: []byte(`{}`)}, barn.Row{Key: "k2", Payload: []byte(`{}`)})
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Sleep: noSleep(nil)})
	rep, err := ix.Sync(ctx, latest(t, tb), "", 0)
	if err != nil || rep.Indexed != 2 || rep.Retries != 1 || rep.Requests != 2 {
		t.Fatalf("rep=%+v err=%v", rep, err)
	}
	if strings.Contains(f.requests[1], `"k1"`) || !strings.Contains(f.requests[1], `"k2"`) {
		t.Errorf("retry must carry only k2: %q", f.requests[1])
	}
}

func TestRetriesExhaustedFails(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	f.failWhole = func(int) (int, string) { return http.StatusServiceUnavailable, "" }
	srv := f.server(t)
	tb.Put(ctx, barn.Row{Key: "k", Payload: []byte(`{}`)})
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", MaxRetries: 2, Sleep: noSleep(nil)})
	rep, err := ix.Sync(ctx, latest(t, tb), "", 0)
	if err == nil || rep.To != 0 {
		t.Fatalf("want failure with the cursor held back, got rep=%+v err=%v", rep, err)
	}
}

func TestPermanentRejectionHoldsCursorAndNamesDocument(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	f.failItem = func(id string, n int) int {
		if id == "bad" {
			return 400
		}
		return 0
	}
	srv := f.server(t)
	tb.Put(ctx, barn.Row{Key: "good", Payload: []byte(`{}`)}, barn.Row{Key: "bad", Payload: []byte(`{}`)})
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Sleep: noSleep(nil)})
	rep, err := ix.Sync(ctx, latest(t, tb), "", 0)
	if err == nil || rep.To != 0 || !strings.Contains(err.Error(), `"bad"`) || !strings.Contains(err.Error(), "mapper_parsing_exception") {
		t.Fatalf("rep=%+v err=%v", rep, err)
	}
}

func TestEndpointFailoverAndAuth(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	srv := f.server(t)
	dead := httptest.NewServer(http.NotFoundHandler())
	deadURL := dead.URL
	dead.Close() // connection refused
	tb.Put(ctx, barn.Row{Key: "k", Payload: []byte(`{}`)})
	for name, tc := range map[string]struct {
		auth Auth
		want string
	}{
		"apikey": {Auth{APIKey: "abc=="}, "ApiKey abc=="},
		"bearer": {Auth{BearerToken: "tok"}, "Bearer tok"},
		"basic":  {Auth{Username: "u", Password: "p"}, "Basic dTpw"},
	} {
		f.mu.Lock()
		f.auth = nil
		f.mu.Unlock()
		ix := mustIndexer(t, Config{Endpoints: []string{deadURL, srv.URL}, Index: "i", Auth: tc.auth, Sleep: noSleep(nil)})
		if _, err := ix.Sync(ctx, latest(t, tb), "", 0); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		if len(f.auth) == 0 || f.auth[len(f.auth)-1] != tc.want {
			t.Errorf("%s: authorization = %v, want %q", name, f.auth, tc.want)
		}
	}
}

func TestPipelineRefreshAndLongKey(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	srv := f.server(t)
	long := strings.Repeat("x", 600)
	tb.Put(ctx, barn.Row{Key: long, Payload: []byte(`{}`)})
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Pipeline: "p1", Refresh: "wait_for", Sleep: noSleep(nil)})
	if _, err := ix.Sync(ctx, latest(t, tb), "", 0); err != nil {
		t.Fatal(err)
	}
	q := f.queries[len(f.queries)-1]
	if q.Get("pipeline") != "p1" || q.Get("refresh") != "wait_for" {
		t.Errorf("query = %v", q)
	}
	if len(f.docs) != 1 {
		t.Fatal("no doc")
	}
	for id, doc := range f.docs {
		if !strings.HasPrefix(id, "sha256:") || len(id) != 71 {
			t.Errorf("id = %q", id)
		}
		if !strings.Contains(string(doc), long) {
			t.Error("original key must stay in the document")
		}
	}
}

func TestMapperErrorAndNonJSON(t *testing.T) {
	ctx := context.Background()
	tb, f := table(t), newFake()
	srv := f.server(t)
	tb.Put(ctx, barn.Row{Key: "k", Payload: []byte(`{}`)})
	boom := errors.New("boom")
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Mapper: func(barn.Change) ([]byte, error) { return nil, boom }, Sleep: noSleep(nil)})
	if _, err := ix.Sync(ctx, latest(t, tb), "", 0); !errors.Is(err, boom) {
		t.Errorf("want mapper error, got %v", err)
	}
	ix = mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Mapper: func(barn.Change) ([]byte, error) { return []byte("not json"), nil }, Sleep: noSleep(nil)})
	if _, err := ix.Sync(ctx, latest(t, tb), "", 0); err == nil || !strings.Contains(err.Error(), "not JSON") {
		t.Errorf("want not-JSON error, got %v", err)
	}
	ix = mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Mapper: func(barn.Change) ([]byte, error) { return []byte("{\n\"a\": 1\n}"), nil }, Sleep: noSleep(nil)})
	if _, err := ix.Sync(ctx, latest(t, tb), "", 0); err != nil {
		t.Errorf("a pretty-printed document must be compacted, got %v", err)
	}
	if len(f.requests) == 0 || strings.Count(f.requests[len(f.requests)-1], "\n") != 2 {
		t.Errorf("bulk body must be one line per document: %q", f.requests[len(f.requests)-1])
	}
}

func TestVersionRange(t *testing.T) {
	ix := mustIndexer(t, Config{Endpoints: []string{"http://x"}, Index: "i"})
	if _, err := ix.toOp(barn.Change{Record: barn.Record{Key: "k", Version: 1}, Ord: 1 << 24}); !errors.Is(err, ErrVersionRange) {
		t.Errorf("ordinal overflow: %v", err)
	}
	if _, err := ix.toOp(barn.Change{Record: barn.Record{Key: "k", Version: 1 << 39}}); !errors.Is(err, ErrVersionRange) {
		t.Errorf("version overflow: %v", err)
	}
}

func TestNewValidation(t *testing.T) {
	bad := []Config{
		{Index: "i"},
		{Endpoints: []string{"http://x"}},
		{Endpoints: []string{"http://x"}, Index: "a/b"},
		{Endpoints: []string{"ftp://x"}, Index: "i"},
		{Endpoints: []string{"http://x"}, Index: "i", Auth: Auth{APIKey: "a", BearerToken: "b"}},
		{Endpoints: []string{"http://x"}, Index: "i", Refresh: "maybe"},
	}
	for i, c := range bad {
		if _, err := New(c); err == nil {
			t.Errorf("config %d should be rejected", i)
		}
	}
}

func TestEnsureIndex(t *testing.T) {
	f := newFake()
	srv := f.server(t)
	if err := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "fresh"}).EnsureIndex(context.Background(), nil); err != nil {
		t.Errorf("create: %v", err)
	}
	if err := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "exists"}).EnsureIndex(context.Background(), nil); err != nil {
		t.Errorf("an existing index is not an error: %v", err)
	}
}

func TestRunWithTableCursorResumes(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	data, state, f := table(t), table(t), newFake()
	srv := f.server(t)
	data.Put(ctx, barn.Row{Key: "a", Payload: []byte(`{}`)})
	cur := TableCursor{Table: state, Key: "opensearch/orders"}
	passes := 0
	sleep := func(ctx context.Context, d time.Duration) error {
		passes++
		switch passes {
		case 1:
			data.Put(ctx, barn.Row{Key: "b", Payload: []byte(`{}`)}) // arrives between passes
		case 2:
			cancel()
		}
		return ctx.Err()
	}
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Sleep: sleep})
	var reps []Report
	err := ix.Run(ctx, data, "", cur, time.Second, func(r Report, err error) {
		if err != nil {
			t.Errorf("pass failed: %v", err)
		}
		reps = append(reps, r)
	})
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("Run = %v", err)
	}
	if len(f.docs) != 2 || len(reps) != 2 || reps[1].From != 1 || reps[1].Indexed != 1 {
		t.Fatalf("docs=%d reps=%+v", len(f.docs), reps)
	}
	v, err := cur.Load(context.Background())
	if err != nil || v != 2 {
		t.Fatalf("cursor = %d, %v", v, err)
	}
	// A restart resumes from the saved cursor and re-sends nothing.
	rep, err := ix.runOnce(context.Background(), data, "", cur)
	if err != nil || rep.Requests != 0 {
		t.Fatalf("restart: %+v %v", rep, err)
	}
}

func TestRunKeepsGoingAfterAFailedPass(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	data, f := table(t), newFake()
	f.failWhole = func(n int) (int, string) {
		if n == 1 {
			return 500 + 400/400*0, "" // answered with 500: not retryable, the pass fails
		}
		return 0, ""
	}
	srv := f.server(t)
	data.Put(ctx, barn.Row{Key: "a", Payload: []byte(`{}`)})
	passes := 0
	ix := mustIndexer(t, Config{Endpoints: []string{srv.URL}, Index: "i", Sleep: func(ctx context.Context, d time.Duration) error {
		if passes++; passes == 2 {
			cancel()
		}
		return ctx.Err()
	}})
	var errs int
	ix.Run(ctx, data, "", &MemCursor{}, time.Second, func(r Report, err error) {
		if err != nil {
			errs++
		}
	})
	if errs != 1 || len(f.docs) != 1 {
		t.Fatalf("a failed pass must be retried: errs=%d docs=%d", errs, len(f.docs))
	}
}

func TestRunNeedsInterval(t *testing.T) {
	ix := mustIndexer(t, Config{Endpoints: []string{"http://x"}, Index: "i"})
	if err := ix.Run(context.Background(), nil, "", &MemCursor{}, 0, nil); err == nil {
		t.Error("zero interval must be rejected")
	}
}
