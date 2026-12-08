// SPDX-License-Identifier: Apache-2.0

package opensearch

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/org-runink/runi/barn"
)

// These tests talk to a real OpenSearch (or Elasticsearch-compatible) server.
// They run only when BARN_OPENSEARCH_URL is set, for example
//
//	docker run -d -p 127.0.0.1:9200:9200 -e discovery.type=single-node \
//	  -e DISABLE_SECURITY_PLUGIN=true opensearchproject/opensearch:2
//	BARN_OPENSEARCH_URL=http://127.0.0.1:9200 go test ./opensearch -run Integration
//
// They create and delete indexes named barn-it-*.
func liveURL(t *testing.T) string {
	t.Helper()
	u := os.Getenv("BARN_OPENSEARCH_URL")
	if u == "" {
		t.Skip("set BARN_OPENSEARCH_URL to run against a real OpenSearch")
	}
	return u
}

func osReq(t *testing.T, method, base, path string, body string) (int, map[string]any) {
	t.Helper()
	req, err := http.NewRequest(method, base+path, strings.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	var out map[string]any
	json.Unmarshal(b, &out)
	return resp.StatusCode, out
}

func TestIntegrationAgainstRealOpenSearch(t *testing.T) {
	base := liveURL(t)
	ctx := context.Background()
	index := fmt.Sprintf("barn-it-%d", time.Now().UnixNano())
	t.Cleanup(func() { osReq(t, http.MethodDelete, base, "/"+index, "") })

	ix, err := New(Config{Endpoints: []string{base}, Index: index, Refresh: "true"})
	if err != nil {
		t.Fatal(err)
	}
	if err := ix.EnsureIndex(ctx, nil); err != nil {
		t.Fatalf("create index: %v", err)
	}
	if err := ix.EnsureIndex(ctx, nil); err != nil {
		t.Fatalf("creating an index that exists must not fail: %v", err)
	}

	tb, _ := barn.Open(barn.NewMemStore(), "acme", "orders")
	tb.Put(ctx, barn.Row{Key: "o-1", Payload: []byte(`{"total":10,"status":"new"}`)},
		barn.Row{Key: "o-2", Payload: []byte("plain text payload")},
		barn.Row{Key: "o/3 with spaces & symbols?", Payload: []byte{0xff, 0x00, 0x01}})
	tb.Put(ctx, barn.Row{Key: "o-1", Payload: []byte(`{"total":12,"status":"paid"}`)})
	tb.Delete(ctx, "o-2")

	snap, _ := tb.Latest(ctx)
	rep, err := ix.Sync(ctx, snap, "", 0)
	if err != nil {
		t.Fatalf("sync: %v", err)
	}
	t.Logf("first sync: %+v", rep)
	if rep.To != 3 {
		t.Fatalf("report %+v", rep)
	}

	// o-1 holds the newest write; o-2 is gone; the odd key round-trips.
	_, doc := osReq(t, http.MethodGet, base, "/"+index+"/_doc/o-1", "")
	src, _ := doc["_source"].(map[string]any)
	pl, _ := src["payload"].(map[string]any)
	if pl["status"] != "paid" || pl["total"] != float64(12) {
		t.Errorf("o-1 should hold the newest write, got %v", doc)
	}
	if st, _ := osReq(t, http.MethodGet, base, "/"+index+"/_doc/o-2", ""); st != 404 {
		t.Errorf("o-2 was deleted, GET gave %d", st)
	}
	id := url.PathEscape("o/3 with spaces & symbols?")
	if st, d := osReq(t, http.MethodGet, base, "/"+index+"/_doc/"+id, ""); st != 200 || d["_source"].(map[string]any)["payload_b64"] != "/wAB" {
		t.Errorf("odd key / binary payload: %d %v", st, d)
	}

	// Replaying the whole history must be harmless and must not resurrect the
	// old o-1 or the deleted o-2.
	rep2, err := ix.Sync(ctx, snap, "", 0)
	if err != nil {
		t.Fatalf("replay: %v", err)
	}
	t.Logf("replay: %+v", rep2)
	_, doc = osReq(t, http.MethodGet, base, "/"+index+"/_doc/o-1", "")
	if pl := doc["_source"].(map[string]any)["payload"].(map[string]any); pl["status"] != "paid" {
		t.Errorf("replay overwrote the newest o-1: %v", doc)
	}
	if st, _ := osReq(t, http.MethodGet, base, "/"+index+"/_doc/o-2", ""); st != 404 {
		t.Errorf("replay resurrected o-2 (%d)", st)
	}

	// Search sees the live rows only.
	_, cnt := osReq(t, http.MethodGet, base, "/"+index+"/_count", "")
	if cnt["count"] != float64(2) {
		t.Errorf("count = %v, want 2 (o-1 and the odd key)", cnt["count"])
	}

	// An incremental pass picks up only what is new.
	tb.Put(ctx, barn.Row{Key: "o-4", Payload: []byte(`{"total":1}`)})
	snap2, _ := tb.Latest(ctx)
	rep3, err := ix.Sync(ctx, snap2, "", rep.To)
	if err != nil || rep3.Indexed != 1 || rep3.To != 4 {
		t.Fatalf("incremental: %+v %v", rep3, err)
	}
}
