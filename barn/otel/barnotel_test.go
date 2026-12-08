// SPDX-License-Identifier: Apache-2.0

package barnotel

import (
	"context"
	"errors"
	"testing"

	"github.com/org-runink/runi/barn"
	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/codes"
	sdkmetric "go.opentelemetry.io/otel/sdk/metric"
	"go.opentelemetry.io/otel/sdk/metric/metricdata"
	sdktrace "go.opentelemetry.io/otel/sdk/trace"
	"go.opentelemetry.io/otel/sdk/trace/tracetest"
)

type rig struct {
	spans  *tracetest.InMemoryExporter
	reader *sdkmetric.ManualReader
	opts   []Option
}

func newRig(extra ...Option) *rig {
	ex := tracetest.NewInMemoryExporter()
	tp := sdktrace.NewTracerProvider(sdktrace.WithSyncer(ex))
	rd := sdkmetric.NewManualReader()
	mp := sdkmetric.NewMeterProvider(sdkmetric.WithReader(rd))
	return &rig{spans: ex, reader: rd, opts: append([]Option{WithTracerProvider(tp), WithMeterProvider(mp)}, extra...)}
}

// sum returns the total of an int64 counter's points whose attributes include want.
func (r *rig) sum(t *testing.T, name string, want ...attribute.KeyValue) int64 {
	t.Helper()
	var rm metricdata.ResourceMetrics
	if err := r.reader.Collect(context.Background(), &rm); err != nil {
		t.Fatal(err)
	}
	var total int64
	for _, sm := range rm.ScopeMetrics {
		for _, m := range sm.Metrics {
			if m.Name != name {
				continue
			}
			s, ok := m.Data.(metricdata.Sum[int64])
			if !ok {
				t.Fatalf("%s is not an int64 sum", name)
			}
			for _, dp := range s.DataPoints {
				match := true
				for _, w := range want {
					if v, ok := dp.Attributes.Value(w.Key); !ok || v != w.Value {
						match = false
					}
				}
				if match {
					total += dp.Value
				}
			}
		}
	}
	return total
}

func (r *rig) histCount(t *testing.T, name string) uint64 {
	t.Helper()
	var rm metricdata.ResourceMetrics
	if err := r.reader.Collect(context.Background(), &rm); err != nil {
		t.Fatal(err)
	}
	var n uint64
	for _, sm := range rm.ScopeMetrics {
		for _, m := range sm.Metrics {
			if h, ok := m.Data.(metricdata.Histogram[float64]); ok && m.Name == name {
				for _, dp := range h.DataPoints {
					n += dp.Count
				}
			}
		}
	}
	return n
}

func (r *rig) span(t *testing.T, name string) tracetest.SpanStub {
	t.Helper()
	for _, s := range r.spans.GetSpans() {
		if s.Name == name {
			return s
		}
	}
	t.Fatalf("no span %q in %v", name, names(r.spans.GetSpans()))
	return tracetest.SpanStub{}
}

func names(ss tracetest.SpanStubs) []string {
	var out []string
	for _, s := range ss {
		out = append(out, s.Name)
	}
	return out
}

func attr(s tracetest.SpanStub, key attribute.Key) (attribute.Value, bool) {
	for _, kv := range s.Attributes {
		if kv.Key == key {
			return kv.Value, true
		}
	}
	return attribute.Value{}, false
}

func TestClassify(t *testing.T) {
	for key, want := range map[string]string{
		"tables/a/t/_log/00000000000000000001.json":        "log",
		"tables/a/t/data/0123abcd.avro":                    "data",
		"tables/a/t/_checkpoint/00000000000000000010.avro": "checkpoint",
		"tables/a/t/_checkpoint/_last":                     "hint",
		"tables/a/t/":                                      "other",
		"":                                                 "other",
	} {
		if got := classify(key); got != want {
			t.Errorf("classify(%q) = %s, want %s", key, got, want)
		}
	}
}

func TestOutcome(t *testing.T) {
	for _, c := range []struct {
		err  error
		want string
	}{
		{nil, OutcomeOK},
		{barn.ErrExists, OutcomeExists},
		{errors.Join(errors.New("x"), barn.ErrNotFound), OutcomeNotFound},
		{context.Canceled, OutcomeCanceled},
		{context.DeadlineExceeded, OutcomeCanceled},
		{errors.New("boom"), OutcomeError},
	} {
		if got := outcome(c.err); got != c.want {
			t.Errorf("outcome(%v) = %s, want %s", c.err, got, c.want)
		}
	}
}

func TestStoreSpansAndMetrics(t *testing.T) {
	ctx := context.Background()
	r := newRig(WithObjectKeys(true))
	st, err := WrapStore(barn.NewMemStore(), r.opts...)
	if err != nil {
		t.Fatal(err)
	}
	key := "tables/a/t/_log/00000000000000000001.json"
	if err := st.PutIfAbsent(ctx, key, []byte("12345")); err != nil {
		t.Fatal(err)
	}
	if err := st.PutIfAbsent(ctx, key, []byte("x")); !errors.Is(err, barn.ErrExists) {
		t.Fatalf("second create should lose: %v", err)
	}
	if _, err := st.Get(ctx, "tables/a/t/data/missing.avro"); !errors.Is(err, barn.ErrNotFound) {
		t.Fatalf("get: %v", err)
	}
	if _, err := st.List(ctx, "tables/a/"); err != nil {
		t.Fatal(err)
	}

	if got := r.sum(t, "barn.store.requests", AttrStoreOperation.String("put_if_absent"), AttrOutcome.String(OutcomeOK)); got != 1 {
		t.Errorf("ok creates = %d", got)
	}
	if got := r.sum(t, "barn.store.requests", AttrStoreOperation.String("put_if_absent"), AttrOutcome.String(OutcomeExists)); got != 1 {
		t.Errorf("lost creates = %d", got)
	}
	if got := r.sum(t, "barn.commit.conflicts"); got != 1 {
		t.Errorf("conflicts = %d, want 1", got)
	}
	if got := r.sum(t, "barn.store.written", AttrObjectClass.String("log")); got != 5 {
		t.Errorf("bytes written = %d, want 5 (the losing write must not count)", got)
	}
	if got := r.sum(t, "barn.store.requests", AttrOutcome.String(OutcomeNotFound), AttrObjectClass.String("data")); got != 1 {
		t.Errorf("not_found gets = %d", got)
	}
	if got := r.histCount(t, "barn.store.request.duration"); got != 4 {
		t.Errorf("duration samples = %d, want 4", got)
	}

	lost := r.spans.GetSpans()[1]
	if lost.Status.Code == codes.Error {
		t.Error("a lost atomic create is an expected answer, not a failed span")
	}
	if v, _ := attr(lost, AttrOutcome); v.AsString() != OutcomeExists {
		t.Errorf("span outcome = %v", v)
	}
	if v, ok := attr(lost, AttrObjectKey); !ok || v.AsString() != key {
		t.Errorf("object key attribute = %v, %v", v, ok)
	}
	if lost.SpanKind.String() != "client" {
		t.Errorf("span kind = %s", lost.SpanKind)
	}
}

func TestKeysAreOffByDefault(t *testing.T) {
	ctx := context.Background()
	r := newRig()
	st, _ := WrapStore(barn.NewMemStore(), r.opts...)
	st.Put(ctx, "tables/secret-tenant/t/_checkpoint/_last", []byte("1"))
	if _, ok := attr(r.span(t, "barn.store.put"), AttrObjectKey); ok {
		t.Error("object keys must not be recorded unless asked for")
	}
}

type failing struct {
	barn.Store
	err error
}

func (f failing) Put(context.Context, string, []byte) error { return f.err }

func TestStoreErrorMarksSpanFailed(t *testing.T) {
	r := newRig()
	boom := errors.New("disk on fire")
	st, _ := WrapStore(failing{barn.NewMemStore(), boom}, r.opts...)
	if err := st.Put(context.Background(), "k", []byte("v")); !errors.Is(err, boom) {
		t.Fatal(err)
	}
	s := r.span(t, "barn.store.put")
	if s.Status.Code != codes.Error || len(s.Events) != 1 {
		t.Errorf("status=%v events=%d, want Error and the recorded exception", s.Status, len(s.Events))
	}
	if got := r.sum(t, "barn.store.requests", AttrOutcome.String(OutcomeError)); got != 1 {
		t.Errorf("error requests = %d", got)
	}
}

func TestCancelledContextStillCountsAndIsNotAnError(t *testing.T) {
	r := newRig()
	st, _ := WrapStore(failing{barn.NewMemStore(), context.Canceled}, r.opts...)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	st.Put(ctx, "k", nil)
	if got := r.sum(t, "barn.store.requests", AttrOutcome.String(OutcomeCanceled)); got != 1 {
		t.Errorf("a cancelled request must still be counted, got %d", got)
	}
	if r.span(t, "barn.store.put").Status.Code == codes.Error {
		t.Error("cancellation must not mark the span as an error")
	}
}

func TestTableOperationsNestStoreSpans(t *testing.T) {
	ctx := context.Background()
	r := newRig(WithRowKeys(true))
	st, _ := WrapStore(barn.NewMemStore(), r.opts...)
	raw, err := barn.Open(st, "acme", "orders")
	if err != nil {
		t.Fatal(err)
	}
	tb, err := WrapTable(raw, r.opts...)
	if err != nil {
		t.Fatal(err)
	}
	v, err := tb.Put(ctx, barn.Row{Key: "o-1", Payload: []byte("a")}, barn.Row{Key: "o-2", Payload: []byte("b")})
	if err != nil || v != 1 {
		t.Fatalf("put: %d %v", v, err)
	}
	if _, err := tb.Delete(ctx, "o-1"); err != nil {
		t.Fatal(err)
	}
	if _, ok, err := tb.Get(ctx, "o-2"); err != nil || !ok {
		t.Fatalf("get: %v %v", ok, err)
	}
	recs, err := tb.Scan(ctx, "")
	if err != nil || len(recs) != 1 {
		t.Fatalf("scan: %d %v", len(recs), err)
	}
	snap, err := tb.Latest(ctx)
	if err != nil || snap.Version() != 2 {
		t.Fatalf("latest: %v", err)
	}
	if _, err := tb.Snapshot(ctx, 1); err != nil {
		t.Fatal(err)
	}
	if _, err := tb.Compact(ctx); err != nil {
		t.Fatal(err)
	}
	if _, err := tb.Vacuum(ctx, barn.MinRetention); err != nil {
		t.Fatal(err)
	}

	put := r.span(t, "barn.table.put")
	if v, _ := attr(put, AttrRows); v.AsInt64() != 2 {
		t.Errorf("rows attr = %v", v)
	}
	if v, _ := attr(put, AttrVersion); v.AsInt64() != 1 {
		t.Errorf("version attr = %v", v)
	}
	children := 0
	for _, s := range r.spans.GetSpans() {
		if s.Parent.SpanID() == put.SpanContext.SpanID() && s.Name == "barn.store.put_if_absent" {
			children++
			if s.SpanContext.TraceID() != put.SpanContext.TraceID() {
				t.Error("store span must share the table span's trace")
			}
		}
	}
	if children == 0 {
		t.Errorf("the table put must be the parent of its store spans; spans: %v", names(r.spans.GetSpans()))
	}
	if v, ok := attr(r.span(t, "barn.table.get"), AttrRowKey); !ok || v.AsString() != "o-2" {
		t.Errorf("row key attribute (opted in) = %v %v", v, ok)
	}
	if v, _ := attr(r.span(t, "barn.table.scan"), AttrRows); v.AsInt64() != 1 {
		t.Errorf("scan rows = %v", v)
	}
	if _, ok := attr(r.span(t, "barn.table.compact"), attribute.Key("barn.compact.rows")); !ok {
		t.Error("compact span lacks its result attributes")
	}
	if _, ok := attr(r.span(t, "barn.table.vacuum"), attribute.Key("barn.vacuum.deleted")); !ok {
		t.Error("vacuum span lacks its result attributes")
	}
	if got := r.sum(t, "barn.table.rows", AttrTableOperation.String("put")); got != 2 {
		t.Errorf("rows put = %d", got)
	}
	if got := r.sum(t, "barn.table.rows", AttrTableOperation.String("delete")); got != 1 {
		t.Errorf("rows deleted = %d", got)
	}
	if got := r.sum(t, "barn.table.operations", AttrOutcome.String(OutcomeOK)); got != 8 {
		t.Errorf("table operations = %d, want 8", got)
	}
}
