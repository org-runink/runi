// SPDX-License-Identifier: Apache-2.0

// Package barnotel adds OpenTelemetry traces and metrics to Barn.
//
// It uses the OpenTelemetry API only. Which SDK, sampler and exporter run is
// the application's choice: configure the global providers as usual, or pass
// providers explicitly with [WithTracerProvider] and [WithMeterProvider].
//
// Two wrappers cover Barn at both levels:
//
//   - [WrapStore] wraps the object store a table is opened on. Every Put,
//     PutIfAbsent, Get, List and Delete becomes a client span and is counted
//     and timed. A PutIfAbsent that loses the race for a log version, which is
//     how Barn's optimistic concurrency shows itself, is counted separately as
//     a commit conflict.
//   - [WrapTable] wraps a table. Put, Delete, Get, Scan, Latest, Snapshot,
//     Compact and Vacuum each become a span and are counted and timed. The
//     table call's span is the parent of the store spans it causes, because
//     Barn passes the context through.
//
// Use both for the full picture, or either alone.
//
// # Metrics
//
//	barn.store.requests           {request}   by barn.store.operation, barn.object.class, barn.outcome
//	barn.store.request.duration   s           same attributes
//	barn.store.written            By          bytes written by Put and PutIfAbsent
//	barn.commit.conflicts         {conflict}  PutIfAbsent on a log object that already existed
//	barn.table.operations         {operation} by barn.table.operation, barn.outcome
//	barn.table.operation.duration s           same attributes
//	barn.table.rows               {row}       rows written by Put, deleted by Delete
//
// barn.outcome is ok, exists, not_found, canceled or error. exists and
// not_found are answers a healthy table expects (an atomic create that lost, a
// key that is absent), so they do not mark a span as failed. canceled covers a
// context that ended; only error sets the span status to Error.
// barn.object.class is log, data, checkpoint, hint or other, derived from the
// key's shape, which keeps metric cardinality bounded.
//
// # Privacy
//
// Object keys contain the tenant and table names and row keys can hold
// personal data, so neither is recorded unless you opt in: see
// [WithObjectKeys] and [WithRowKeys].
//
// Get returns a reader, so its duration is the time to open the object, not to
// read it.
package barnotel

import (
	"context"
	"errors"
	"io"
	"strings"
	"time"

	"github.com/org-runink/runi/barn"
	"go.opentelemetry.io/otel"
	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/codes"
	"go.opentelemetry.io/otel/metric"
	"go.opentelemetry.io/otel/trace"
)

// Name is the instrumentation scope name used for the tracer and meter.
const Name = "github.com/org-runink/runi/barn/otel"

// Outcome values of the barn.outcome attribute.
const (
	OutcomeOK       = "ok"
	OutcomeExists   = "exists"
	OutcomeNotFound = "not_found"
	OutcomeCanceled = "canceled"
	OutcomeError    = "error"
)

// Attribute keys.
const (
	AttrStoreOperation = attribute.Key("barn.store.operation")
	AttrTableOperation = attribute.Key("barn.table.operation")
	AttrObjectClass    = attribute.Key("barn.object.class")
	AttrOutcome        = attribute.Key("barn.outcome")
	AttrObjectKey      = attribute.Key("barn.object.key")
	AttrRowKey         = attribute.Key("barn.row.key")
	AttrRows           = attribute.Key("barn.rows")
	AttrVersion        = attribute.Key("barn.version")
)

type config struct {
	tp      trace.TracerProvider
	mp      metric.MeterProvider
	objKeys bool
	rowKeys bool
}

// Option configures instrumentation.
type Option func(*config)

// WithTracerProvider sets the tracer provider; the default is the global one.
func WithTracerProvider(tp trace.TracerProvider) Option { return func(c *config) { c.tp = tp } }

// WithMeterProvider sets the meter provider; the default is the global one.
func WithMeterProvider(mp metric.MeterProvider) Option { return func(c *config) { c.mp = mp } }

// WithObjectKeys records the full object key (tenant and table included) as
// the barn.object.key span attribute on store spans. Off by default.
func WithObjectKeys(on bool) Option { return func(c *config) { c.objKeys = on } }

// WithRowKeys records row keys as the barn.row.key span attribute on Get and
// Delete spans. Off by default, since row keys can be personal data.
func WithRowKeys(on bool) Option { return func(c *config) { c.rowKeys = on } }

type instruments struct {
	cfg       config
	tracer    trace.Tracer
	requests  metric.Int64Counter
	reqDur    metric.Float64Histogram
	written   metric.Int64Counter
	conflicts metric.Int64Counter
	tableOps  metric.Int64Counter
	tableDur  metric.Float64Histogram
	rows      metric.Int64Counter
}

func newInstruments(opts []Option) (*instruments, error) {
	in := &instruments{}
	for _, o := range opts {
		o(&in.cfg)
	}
	if in.cfg.tp == nil {
		in.cfg.tp = otel.GetTracerProvider()
	}
	if in.cfg.mp == nil {
		in.cfg.mp = otel.GetMeterProvider()
	}
	in.tracer = in.cfg.tp.Tracer(Name)
	m := in.cfg.mp.Meter(Name)
	var err error
	first := func(e error) {
		if err == nil {
			err = e
		}
	}
	var e error
	in.requests, e = m.Int64Counter("barn.store.requests", metric.WithUnit("{request}"), metric.WithDescription("Object-store requests made by Barn."))
	first(e)
	in.reqDur, e = m.Float64Histogram("barn.store.request.duration", metric.WithUnit("s"), metric.WithDescription("Duration of object-store requests."))
	first(e)
	in.written, e = m.Int64Counter("barn.store.written", metric.WithUnit("By"), metric.WithDescription("Bytes written to the object store."))
	first(e)
	in.conflicts, e = m.Int64Counter("barn.commit.conflicts", metric.WithUnit("{conflict}"), metric.WithDescription("Commits that lost the race for a log version and had to retry."))
	first(e)
	in.tableOps, e = m.Int64Counter("barn.table.operations", metric.WithUnit("{operation}"), metric.WithDescription("Table operations."))
	first(e)
	in.tableDur, e = m.Float64Histogram("barn.table.operation.duration", metric.WithUnit("s"), metric.WithDescription("Duration of table operations."))
	first(e)
	in.rows, e = m.Int64Counter("barn.table.rows", metric.WithUnit("{row}"), metric.WithDescription("Rows written or deleted."))
	first(e)
	return in, err
}

// outcome classifies an error.
func outcome(err error) string {
	switch {
	case err == nil:
		return OutcomeOK
	case errors.Is(err, barn.ErrExists):
		return OutcomeExists
	case errors.Is(err, barn.ErrNotFound):
		return OutcomeNotFound
	case errors.Is(err, context.Canceled), errors.Is(err, context.DeadlineExceeded):
		return OutcomeCanceled
	default:
		return OutcomeError
	}
}

// classify names the kind of object a key refers to, from its shape.
func classify(key string) string {
	switch {
	case strings.Contains(key, "_checkpoint/_last"):
		return "hint"
	case strings.Contains(key, "_checkpoint/"):
		return "checkpoint"
	case strings.Contains(key, "_log/"):
		return "log"
	case strings.Contains(key, "/data/"):
		return "data"
	default:
		return "other"
	}
}

func finish(span trace.Span, out string, err error) {
	span.SetAttributes(AttrOutcome.String(out))
	if out == OutcomeError {
		span.RecordError(err)
		span.SetStatus(codes.Error, err.Error())
	}
	span.End()
}

// ---------------------------------------------------------------- store

type store struct {
	barn.Store
	in *instruments
}

// WrapStore returns st instrumented. It fails only if the meter provider
// refuses to create an instrument.
func WrapStore(st barn.Store, opts ...Option) (barn.Store, error) {
	in, err := newInstruments(opts)
	if err != nil {
		return nil, err
	}
	return &store{Store: st, in: in}, nil
}

// call runs one store operation under a span and records its metrics.
func (s *store) call(ctx context.Context, op, key string, size int, f func(ctx context.Context) error) error {
	class := classify(key)
	attrs := []attribute.KeyValue{AttrStoreOperation.String(op), AttrObjectClass.String(class)}
	if s.in.cfg.objKeys {
		attrs = append(attrs, AttrObjectKey.String(key))
	}
	ctx, span := s.in.tracer.Start(ctx, "barn.store."+op, trace.WithSpanKind(trace.SpanKindClient), trace.WithAttributes(attrs...))
	start := time.Now()
	err := f(ctx)
	out := outcome(err)
	set := metric.WithAttributes(AttrStoreOperation.String(op), AttrObjectClass.String(class), AttrOutcome.String(out))
	// The span has ended or will end below, but the metrics must not be
	// cancelled with a cancelled request.
	mctx := context.WithoutCancel(ctx)
	s.in.requests.Add(mctx, 1, set)
	s.in.reqDur.Record(mctx, time.Since(start).Seconds(), set)
	if size > 0 && out == OutcomeOK {
		s.in.written.Add(mctx, int64(size), metric.WithAttributes(AttrObjectClass.String(class)))
	}
	if op == "put_if_absent" && out == OutcomeExists && class == "log" {
		s.in.conflicts.Add(mctx, 1)
	}
	finish(span, out, err)
	return err
}

func (s *store) Put(ctx context.Context, key string, data []byte) error {
	return s.call(ctx, "put", key, len(data), func(ctx context.Context) error { return s.Store.Put(ctx, key, data) })
}

func (s *store) PutIfAbsent(ctx context.Context, key string, data []byte) error {
	return s.call(ctx, "put_if_absent", key, len(data), func(ctx context.Context) error { return s.Store.PutIfAbsent(ctx, key, data) })
}

func (s *store) Get(ctx context.Context, key string) (io.ReadCloser, error) {
	var rc io.ReadCloser
	err := s.call(ctx, "get", key, 0, func(ctx context.Context) (err error) {
		rc, err = s.Store.Get(ctx, key)
		return err
	})
	return rc, err
}

func (s *store) List(ctx context.Context, prefix string) ([]string, error) {
	var keys []string
	err := s.call(ctx, "list", prefix, 0, func(ctx context.Context) (err error) {
		keys, err = s.Store.List(ctx, prefix)
		return err
	})
	return keys, err
}

func (s *store) Delete(ctx context.Context, key string) error {
	return s.call(ctx, "delete", key, 0, func(ctx context.Context) error { return s.Store.Delete(ctx, key) })
}

// ---------------------------------------------------------------- table

// Table is a [barn.Table] whose operations are traced and counted. Methods
// not listed here come from the embedded table unchanged.
type Table struct {
	*barn.Table
	in *instruments
}

// WrapTable returns t instrumented.
func WrapTable(t *barn.Table, opts ...Option) (*Table, error) {
	in, err := newInstruments(opts)
	if err != nil {
		return nil, err
	}
	return &Table{Table: t, in: in}, nil
}

// op runs one table operation under a span and records its metrics. attrs are
// span-only attributes known before the call; done may add more after it.
func (t *Table) op(ctx context.Context, name string, attrs []attribute.KeyValue, f func(ctx context.Context, span trace.Span) error) error {
	ctx, span := t.in.tracer.Start(ctx, "barn.table."+name, trace.WithSpanKind(trace.SpanKindInternal),
		trace.WithAttributes(append(attrs, AttrTableOperation.String(name))...))
	start := time.Now()
	err := f(ctx, span)
	out := outcome(err)
	set := metric.WithAttributes(AttrTableOperation.String(name), AttrOutcome.String(out))
	mctx := context.WithoutCancel(ctx)
	t.in.tableOps.Add(mctx, 1, set)
	t.in.tableDur.Record(mctx, time.Since(start).Seconds(), set)
	finish(span, out, err)
	return err
}

// Put is [barn.Table.Put], traced.
func (t *Table) Put(ctx context.Context, rows ...barn.Row) (v int64, err error) {
	err = t.op(ctx, "put", []attribute.KeyValue{AttrRows.Int(len(rows))}, func(ctx context.Context, sp trace.Span) error {
		v, err = t.Table.Put(ctx, rows...)
		if err == nil {
			sp.SetAttributes(AttrVersion.Int64(v))
			t.in.rows.Add(context.WithoutCancel(ctx), int64(len(rows)), metric.WithAttributes(AttrTableOperation.String("put")))
		}
		return err
	})
	return v, err
}

// Delete is [barn.Table.Delete], traced.
func (t *Table) Delete(ctx context.Context, keys ...string) (v int64, err error) {
	err = t.op(ctx, "delete", []attribute.KeyValue{AttrRows.Int(len(keys))}, func(ctx context.Context, sp trace.Span) error {
		v, err = t.Table.Delete(ctx, keys...)
		if err == nil {
			sp.SetAttributes(AttrVersion.Int64(v))
			t.in.rows.Add(context.WithoutCancel(ctx), int64(len(keys)), metric.WithAttributes(AttrTableOperation.String("delete")))
		}
		return err
	})
	return v, err
}

// Get is [barn.Table.Get], traced.
func (t *Table) Get(ctx context.Context, key string) (rec barn.Record, ok bool, err error) {
	var attrs []attribute.KeyValue
	if t.in.cfg.rowKeys {
		attrs = append(attrs, AttrRowKey.String(key))
	}
	err = t.op(ctx, "get", attrs, func(ctx context.Context, sp trace.Span) error {
		rec, ok, err = t.Table.Get(ctx, key)
		return err
	})
	return rec, ok, err
}

// Scan is [barn.Table.Scan], traced.
func (t *Table) Scan(ctx context.Context, prefix string) (recs []barn.Record, err error) {
	err = t.op(ctx, "scan", nil, func(ctx context.Context, sp trace.Span) error {
		recs, err = t.Table.Scan(ctx, prefix)
		sp.SetAttributes(AttrRows.Int(len(recs)))
		return err
	})
	return recs, err
}

// Latest is [barn.Table.Latest], traced.
func (t *Table) Latest(ctx context.Context) (snap *barn.Snapshot, err error) {
	err = t.op(ctx, "latest", nil, func(ctx context.Context, sp trace.Span) error {
		snap, err = t.Table.Latest(ctx)
		if err == nil {
			sp.SetAttributes(AttrVersion.Int64(snap.Version()))
		}
		return err
	})
	return snap, err
}

// Snapshot is [barn.Table.Snapshot], traced.
func (t *Table) Snapshot(ctx context.Context, version int64) (snap *barn.Snapshot, err error) {
	err = t.op(ctx, "snapshot", []attribute.KeyValue{AttrVersion.Int64(version)}, func(ctx context.Context, sp trace.Span) error {
		snap, err = t.Table.Snapshot(ctx, version)
		return err
	})
	return snap, err
}

// Compact is [barn.Table.Compact], traced. The span carries the files removed
// and added and the rows written.
func (t *Table) Compact(ctx context.Context) (res barn.CompactResult, err error) {
	err = t.op(ctx, "compact", nil, func(ctx context.Context, sp trace.Span) error {
		res, err = t.Table.Compact(ctx)
		sp.SetAttributes(attribute.Int("barn.compact.removed", res.Removed), attribute.Int("barn.compact.added", res.Added),
			attribute.Int("barn.compact.rows", res.Rows), AttrVersion.Int64(res.Version))
		return err
	})
	return res, err
}

// Vacuum is [barn.Table.Vacuum], traced. The span carries the number of
// objects deleted and skipped.
func (t *Table) Vacuum(ctx context.Context, retention time.Duration) (res barn.VacuumResult, err error) {
	err = t.op(ctx, "vacuum", []attribute.KeyValue{attribute.Float64("barn.vacuum.retention_seconds", retention.Seconds())}, func(ctx context.Context, sp trace.Span) error {
		res, err = t.Table.Vacuum(ctx, retention)
		sp.SetAttributes(attribute.Int("barn.vacuum.deleted", len(res.Deleted)), attribute.Int("barn.vacuum.skipped", len(res.Skipped)))
		return err
	})
	return res, err
}
