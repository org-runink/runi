// SPDX-License-Identifier: Apache-2.0

// Package opensearch keeps an OpenSearch (or Elasticsearch-compatible) index in
// step with a Barn table, using the standard library alone.
//
// A Barn table is a versioned log of rows kept on an object store. That is a
// good place to keep data and a poor place to search it. This package reads the
// table's change feed ([barn.Snapshot.ChangesSince]) and writes each change to
// an index with the _bulk API, so the table stays the source of truth and the
// index is a derived, rebuildable view of it.
//
// # Guarantees
//
// Replaying is safe. Every document is written with an external version
// computed from the row's (commit version, ordinal) position, using the
// external_gte version type, so the same change applied twice leaves the index
// as it was, and an older change never overwrites a newer one. That lets a
// consumer that crashed between indexing and saving its cursor simply run
// again from its last saved cursor.
//
// Deletes are written as bulk deletes with the same external version. OpenSearch
// remembers a delete only for index.gc_deletes (60 seconds by default); a
// replayed older write that arrives after that window could bring a deleted
// document back. Keep the cursor close behind the table, or raise that setting
// on indexes that see deletes.
//
// The cursor only moves forward over a batch that was fully accepted. A batch
// that is partly rejected for a reason a retry cannot fix (a mapping conflict,
// say) fails the whole Sync with a message naming the first rejected
// documents, and the cursor stays where it was.
//
// # Limits
//
// A commit version must be below 2^39 and a row's ordinal below 2^24, so that
// the pair fits one 63-bit external version. Document ids are the row key; a
// key longer than 512 bytes (the OpenSearch limit) is replaced by "sha256:"
// and the hex digest of the key, and the original key is kept in the document.
//
// Rows are NOT merged by key: see the caveats on [barn.Snapshot.ChangesSince].
// For a table whose keys are rewritten, the newest row of every key is always
// present, which is what an index of current state needs.
package opensearch

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/org-runink/runi/barn"
)

// Limits of the external version encoding; see the package comment.
const (
	maxVersion = int64(1)<<39 - 1
	maxOrdinal = int64(1)<<24 - 1
	maxIDBytes = 512
)

// ErrVersionRange is returned when a change's position does not fit the
// external version encoding.
var ErrVersionRange = errors.New("opensearch: change position outside the external version range")

// Auth selects how requests are authenticated. At most one method may be set.
type Auth struct {
	Username, Password string // HTTP basic
	APIKey             string // "Authorization: ApiKey <value>" (the base64 id:key)
	BearerToken        string // "Authorization: Bearer <value>"
}

// Config configures an [Indexer]. Endpoints and Index are required.
type Config struct {
	// Endpoints are base URLs such as https://search.example:9200. A transport
	// failure moves on to the next endpoint.
	Endpoints []string
	// Index is the index (or alias or data stream) every document is written to.
	Index string
	Auth  Auth
	// HTTPClient is used for every request. The default has a 30 second
	// timeout and the system trust store; supply your own for custom CAs,
	// mTLS, proxies or request signing.
	HTTPClient *http.Client
	// Pipeline is an optional ingest pipeline applied to indexed documents.
	Pipeline string
	// Refresh is passed as the refresh parameter of each bulk request: "",
	// "true" or "wait_for". Leave it empty for throughput.
	Refresh string
	// BatchRows and BatchBytes bound one bulk request; the defaults are 500
	// rows and 5 MiB. A single document larger than BatchBytes is sent alone.
	BatchRows  int
	BatchBytes int
	// MaxRetries is how many times a request, or the retryable items of one,
	// is retried (429, 502, 503, 504 and transport errors). Default 5.
	MaxRetries int
	// MinBackoff and MaxBackoff bound the wait between retries, doubling from
	// the first. Defaults 200ms and 10s. A Retry-After header is honoured.
	MinBackoff, MaxBackoff time.Duration
	// Mapper turns a change into the JSON document to index. The default is
	// described on [DefaultDocument]. A Mapper error fails the Sync.
	Mapper func(barn.Change) ([]byte, error)
	// Sleep replaces the retry wait, for tests. It must return early with the
	// context's error if the context ends.
	Sleep func(ctx context.Context, d time.Duration) error
}

// Report says what one Sync did.
type Report struct {
	// From and To are the cursor before and after: every change in (From, To]
	// is now in the index.
	From, To int64
	// Indexed and Deleted count documents written and removed.
	Indexed, Deleted int
	// Conflicts counts documents the index already held at the same or a newer
	// version, which a replay produces and which are not errors.
	Conflicts int
	// Retries counts retried requests and retried items.
	Retries int
	// Requests counts bulk requests sent.
	Requests int
}

// Indexer writes Barn changes to one index. It is safe for concurrent use,
// although two Syncs over the same table and index only duplicate work.
type Indexer struct {
	cfg   Config
	base  []*url.URL
	next  atomic.Uint32
	mapFn func(barn.Change) ([]byte, error)
}

// New validates cfg and returns an Indexer.
func New(cfg Config) (*Indexer, error) {
	if len(cfg.Endpoints) == 0 {
		return nil, errors.New("opensearch: no endpoints")
	}
	if cfg.Index == "" || strings.ContainsAny(cfg.Index, "/\\ ,\"*?<>|#") {
		return nil, fmt.Errorf("opensearch: invalid index name %q", cfg.Index)
	}
	n := 0
	for _, s := range []string{cfg.Auth.APIKey, cfg.Auth.BearerToken, cfg.Auth.Username} {
		if s != "" {
			n++
		}
	}
	if n > 1 {
		return nil, errors.New("opensearch: set only one of basic auth, APIKey and BearerToken")
	}
	if cfg.Refresh != "" && cfg.Refresh != "true" && cfg.Refresh != "wait_for" {
		return nil, fmt.Errorf("opensearch: refresh must be empty, \"true\" or \"wait_for\", got %q", cfg.Refresh)
	}
	ix := &Indexer{cfg: cfg, mapFn: cfg.Mapper}
	for _, e := range cfg.Endpoints {
		u, err := url.Parse(strings.TrimRight(e, "/"))
		if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
			return nil, fmt.Errorf("opensearch: invalid endpoint %q", e)
		}
		ix.base = append(ix.base, u)
	}
	if ix.cfg.HTTPClient == nil {
		ix.cfg.HTTPClient = &http.Client{Timeout: 30 * time.Second}
	}
	if ix.cfg.BatchRows <= 0 {
		ix.cfg.BatchRows = 500
	}
	if ix.cfg.BatchBytes <= 0 {
		ix.cfg.BatchBytes = 5 << 20
	}
	if ix.cfg.MaxRetries <= 0 {
		ix.cfg.MaxRetries = 5
	}
	if ix.cfg.MinBackoff <= 0 {
		ix.cfg.MinBackoff = 200 * time.Millisecond
	}
	if ix.cfg.MaxBackoff <= 0 {
		ix.cfg.MaxBackoff = 10 * time.Second
	}
	if ix.cfg.Sleep == nil {
		ix.cfg.Sleep = sleepCtx
	}
	if ix.mapFn == nil {
		ix.mapFn = DefaultDocument
	}
	return ix, nil
}

// DefaultDocument is the mapper used when Config.Mapper is nil. The document
// has "key", "version" (the commit), "ordinal", "ts" (RFC 3339, UTC), and the
// payload under one of: "payload" if it is valid JSON, "payload_text" if it is
// valid UTF-8, otherwise "payload_b64". A tombstone is never mapped; deletes
// carry no document.
func DefaultDocument(c barn.Change) ([]byte, error) {
	d := struct {
		Key     string          `json:"key"`
		Version int64           `json:"version"`
		Ordinal int64           `json:"ordinal"`
		TS      string          `json:"ts"`
		JSON    json.RawMessage `json:"payload,omitempty"`
		Text    string          `json:"payload_text,omitempty"`
		B64     string          `json:"payload_b64,omitempty"`
	}{Key: c.Key, Version: c.Version, Ordinal: c.Ord, TS: c.TS.UTC().Format(time.RFC3339Nano)}
	switch {
	case len(c.Payload) == 0:
	case json.Valid(c.Payload):
		d.JSON = json.RawMessage(c.Payload)
	case utf8.Valid(c.Payload):
		d.Text = string(c.Payload)
	default:
		d.B64 = base64.StdEncoding.EncodeToString(c.Payload)
	}
	return json.Marshal(d)
}

// EnsureIndex creates the index with body (a JSON settings and mappings
// document, or nil for the defaults) unless it already exists.
func (ix *Indexer) EnsureIndex(ctx context.Context, body []byte) error {
	if body == nil {
		body = []byte("{}")
	}
	r, err := ix.do(ctx, http.MethodPut, "/"+url.PathEscape(ix.cfg.Index), nil, body, "application/json")
	if err != nil {
		return err
	}
	if r.status/100 == 2 {
		return nil
	}
	if r.status == http.StatusBadRequest && bytes.Contains(r.body, []byte("resource_already_exists_exception")) {
		return nil
	}
	return fmt.Errorf("opensearch: create index %q: status %d: %s", ix.cfg.Index, r.status, excerpt(r.body))
}

// Sync indexes every change under prefix that snap can see after version
// after, and returns what it did. On success the index holds everything up to
// Report.To, which is the cursor to save. On error the report still shows how
// far it got, but the cursor must not advance: re-run from after.
func (ix *Indexer) Sync(ctx context.Context, snap *barn.Snapshot, prefix string, after int64) (Report, error) {
	rep := Report{From: after, To: after}
	changes, err := snap.ChangesSince(ctx, prefix, after)
	if err != nil {
		return rep, fmt.Errorf("opensearch: read changes: %w", err)
	}
	var batch []op
	size := 0
	flush := func() error {
		if len(batch) == 0 {
			return nil
		}
		err := ix.sendBatch(ctx, batch, &rep)
		batch, size = batch[:0], 0
		return err
	}
	for _, c := range changes {
		o, err := ix.toOp(c)
		if err != nil {
			return rep, err
		}
		if len(batch) > 0 && (len(batch) >= ix.cfg.BatchRows || size+o.size() > ix.cfg.BatchBytes) {
			if err := flush(); err != nil {
				return rep, err
			}
		}
		batch = append(batch, o)
		size += o.size()
	}
	if err := flush(); err != nil {
		return rep, err
	}
	rep.To = snap.Version()
	return rep, nil
}

// op is one bulk action: a meta line and, for an index action, a document.
type op struct {
	id      string
	del     bool
	meta    []byte
	doc     []byte
	version int64
}

func (o op) size() int { return len(o.meta) + len(o.doc) + 2 }

func (ix *Indexer) toOp(c barn.Change) (op, error) {
	if c.Version < 0 || c.Version > maxVersion || c.Ord < 0 || c.Ord > maxOrdinal {
		return op{}, fmt.Errorf("%w: version %d ordinal %d (key %q)", ErrVersionRange, c.Version, c.Ord, c.Key)
	}
	ver := c.Version<<24 | c.Ord
	id := c.Key
	if len(id) > maxIDBytes {
		sum := sha256.Sum256([]byte(c.Key))
		id = "sha256:" + hex.EncodeToString(sum[:])
	}
	action := "index"
	if c.Deleted {
		action = "delete"
	}
	meta, err := json.Marshal(map[string]map[string]any{action: {
		"_index": ix.cfg.Index, "_id": id, "version": ver, "version_type": "external_gte",
	}})
	if err != nil {
		return op{}, err
	}
	o := op{id: id, del: c.Deleted, meta: meta, version: ver}
	if !c.Deleted {
		doc, err := ix.mapFn(c)
		if err != nil {
			return op{}, fmt.Errorf("opensearch: map row %q: %w", c.Key, err)
		}
		if bytes.ContainsAny(doc, "\n") {
			var buf bytes.Buffer
			if err := json.Compact(&buf, doc); err != nil {
				return op{}, fmt.Errorf("opensearch: mapper output for %q is not JSON: %w", c.Key, err)
			}
			doc = buf.Bytes()
		} else if !json.Valid(doc) {
			return op{}, fmt.Errorf("opensearch: mapper output for %q is not JSON", c.Key)
		}
		o.doc = doc
	}
	return o, nil
}

// bulkResponse is the part of the _bulk reply this package reads.
type bulkResponse struct {
	Errors bool                        `json:"errors"`
	Items  []map[string]bulkItemResult `json:"items"`
}

type bulkItemResult struct {
	ID     string `json:"_id"`
	Status int    `json:"status"`
	Error  *struct {
		Type   string `json:"type"`
		Reason string `json:"reason"`
	} `json:"error"`
}

func retryableStatus(s int) bool {
	return s == http.StatusTooManyRequests || s == http.StatusBadGateway ||
		s == http.StatusServiceUnavailable || s == http.StatusGatewayTimeout
}

// sendBatch sends ops, retrying the retryable ones, and fails on any rejection
// that a retry cannot fix.
func (ix *Indexer) sendBatch(ctx context.Context, ops []op, rep *Report) error {
	pending := append([]op(nil), ops...)
	for attempt := 0; ; attempt++ {
		var body bytes.Buffer
		for _, o := range pending {
			body.Write(o.meta)
			body.WriteByte('\n')
			if !o.del {
				body.Write(o.doc)
				body.WriteByte('\n')
			}
		}
		q := url.Values{}
		if ix.cfg.Pipeline != "" {
			q.Set("pipeline", ix.cfg.Pipeline)
		}
		if ix.cfg.Refresh != "" {
			q.Set("refresh", ix.cfg.Refresh)
		}
		rep.Requests++
		r, err := ix.do(ctx, http.MethodPost, "/_bulk", q, body.Bytes(), "application/x-ndjson")
		var retryAfter time.Duration
		var failed []op
		switch {
		case err != nil:
			if ctx.Err() != nil {
				return ctx.Err()
			}
			failed = pending
		case retryableStatus(r.status):
			failed = pending
			retryAfter = r.retryAfter
		case r.status/100 != 2:
			return fmt.Errorf("opensearch: bulk request rejected: status %d: %s", r.status, excerpt(r.body))
		default:
			var br bulkResponse
			if err := json.Unmarshal(r.body, &br); err != nil {
				return fmt.Errorf("opensearch: unreadable bulk reply: %w", err)
			}
			if len(br.Items) != len(pending) {
				return fmt.Errorf("opensearch: bulk reply has %d items for %d actions", len(br.Items), len(pending))
			}
			var fatal []string
			for i, item := range br.Items {
				for _, r := range item { // one entry: the action name
					switch {
					case r.Status/100 == 2:
						if pending[i].del {
							rep.Deleted++
						} else {
							rep.Indexed++
						}
					case r.Status == http.StatusConflict:
						rep.Conflicts++ // the index already holds this version or a newer one
					case r.Status == http.StatusNotFound && pending[i].del:
						rep.Deleted++ // already gone
					case retryableStatus(r.Status):
						failed = append(failed, pending[i])
					default:
						if len(fatal) < 3 {
							what := "status " + strconv.Itoa(r.Status)
							if r.Error != nil {
								what = r.Error.Type + ": " + r.Error.Reason
							}
							fatal = append(fatal, fmt.Sprintf("%q (%s)", pending[i].id, what))
						}
					}
				}
			}
			if len(fatal) > 0 {
				return fmt.Errorf("opensearch: documents rejected, cursor not advanced: %s", strings.Join(fatal, "; "))
			}
		}
		if len(failed) == 0 {
			return nil
		}
		if attempt >= ix.cfg.MaxRetries {
			if err != nil {
				return fmt.Errorf("opensearch: bulk request failed after %d retries: %w", attempt, err)
			}
			return fmt.Errorf("opensearch: %d documents still refused (overloaded) after %d retries", len(failed), attempt)
		}
		rep.Retries++
		wait := ix.cfg.MinBackoff << attempt
		if wait <= 0 || wait > ix.cfg.MaxBackoff {
			wait = ix.cfg.MaxBackoff
		}
		if retryAfter > wait {
			wait = retryAfter
		}
		if err := ix.cfg.Sleep(ctx, wait); err != nil {
			return err
		}
		pending = failed
	}
}

// reply is one HTTP answer: its status, its body and any Retry-After.
type reply struct {
	status     int
	body       []byte
	retryAfter time.Duration
}

// do sends one request, trying each endpoint in turn on a transport error.
func (ix *Indexer) do(ctx context.Context, method, path string, q url.Values, body []byte, ctype string) (reply, error) {
	start := int(ix.next.Add(1)-1) % len(ix.base)
	var lastErr error
	for k := 0; k < len(ix.base); k++ {
		u := *ix.base[(start+k)%len(ix.base)]
		u.Path = strings.TrimRight(u.Path, "/") + path
		u.RawQuery = q.Encode()
		req, err := http.NewRequestWithContext(ctx, method, u.String(), bytes.NewReader(body))
		if err != nil {
			return reply{}, err
		}
		req.Header.Set("Content-Type", ctype)
		req.Header.Set("Accept", "application/json")
		switch a := ix.cfg.Auth; {
		case a.APIKey != "":
			req.Header.Set("Authorization", "ApiKey "+a.APIKey)
		case a.BearerToken != "":
			req.Header.Set("Authorization", "Bearer "+a.BearerToken)
		case a.Username != "":
			req.SetBasicAuth(a.Username, a.Password)
		}
		resp, err := ix.cfg.HTTPClient.Do(req)
		if err != nil {
			lastErr = err
			if ctx.Err() != nil {
				return reply{}, ctx.Err()
			}
			continue
		}
		data, rerr := io.ReadAll(io.LimitReader(resp.Body, 64<<20))
		resp.Body.Close()
		if rerr != nil {
			lastErr = rerr
			continue
		}
		r := reply{status: resp.StatusCode, body: data}
		if n, err := strconv.Atoi(resp.Header.Get("Retry-After")); err == nil && n > 0 && retryableStatus(r.status) {
			r.retryAfter = time.Duration(n) * time.Second
		}
		return r, nil
	}
	return reply{}, lastErr
}

func excerpt(b []byte) string {
	if len(b) > 300 {
		b = b[:300]
	}
	return strings.TrimSpace(string(b))
}

func sleepCtx(ctx context.Context, d time.Duration) error {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-t.C:
		return nil
	}
}
