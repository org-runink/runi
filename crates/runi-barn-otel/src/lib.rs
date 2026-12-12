// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! OpenTelemetry traces and metrics for [Barn](runi_barn).
//!
//! Barn's core crate carries no telemetry dependency. This crate adds it from
//! outside, in two pieces:
//!
//! * [`OtelStore`] wraps any [`Store`] and records one span and one set of
//!   metrics for every object-store call. Because the whole of Barn's
//!   correctness rests on `put_if_absent`, the wrapper also counts **lost
//!   commit races**: a `put_if_absent` on a `_log/` object that finds the key
//!   taken is exactly one commit conflict, and each one makes the table
//!   re-read the head and retry.
//! * [`Telemetry::put`], [`delete`](Telemetry::delete),
//!   [`compact`](Telemetry::compact), [`vacuum`](Telemetry::vacuum) and
//!   [`changes_since`](Telemetry::changes_since) wrap the matching [`Table`]
//!   calls in a span, so the store spans a table call causes are its children
//!   (on the calling thread), and record compaction results.
//!
//! # Wiring
//!
//! ```no_run
//! use std::sync::Arc;
//! use runi_barn::{MemStore, Options, Table};
//! use runi_barn_otel::Telemetry;
//! use runi_seal::Kek;
//!
//! // Providers are yours to configure; `global()` reads the global ones.
//! let telemetry = Telemetry::global();
//! let store = telemetry.wrap_store(MemStore::new());
//! let kek = Kek::generate("k1").unwrap();
//! let table = Table::open(store, kek, "acme", "events", Options::default()).unwrap();
//! # let _ = table;
//! ```
//!
//! # What is recorded
//!
//! | Instrument | Kind | Attributes |
//! |---|---|---|
//! | `barn.store.requests` | counter | `barn.store.operation`, `barn.object.kind`, `barn.result` (`ok`, `exists`, `not_found`, `error`) |
//! | `barn.store.duration` | histogram, s | same |
//! | `barn.store.bytes` | counter, By | `barn.store.operation`, `barn.object.kind`, `barn.direction` (`out` written, `in` read) |
//! | `barn.commit.conflicts` | counter | `barn.object.kind` (`log` or `tx`) |
//! | `barn.table.operations` | counter | `barn.table.operation`, `barn.result` (`ok` or the error kind) |
//! | `barn.table.duration` | histogram, s | same |
//! | `barn.compaction.files_removed`, `.files_added`, `.rows` | counters | none |
//! | `barn.vacuum.deleted` | counter | none |
//!
//! # What is never recorded
//!
//! Row keys, payloads, object keys and error messages. An object key contains
//! the tenant scope and table name, so by default those are not attributes
//! either; [`Telemetry::include_table_names`] turns them on. Spans carry the
//! error *kind* only.
//!
//! # Limits, stated
//!
//! A table reads its data files on worker threads; store spans started there
//! have no parent unless the caller's OpenTelemetry context reaches them. The
//! `barn.commit.conflicts` count is the observable form of Barn's internal
//! commit retries: Barn does not report its retry count any other way.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use opentelemetry::global::{self, BoxedTracer};
use opentelemetry::metrics::{Counter, Histogram, Meter};
use opentelemetry::trace::{Span, SpanKind, Status, TraceContextExt, Tracer};
use opentelemetry::{Context as OtelContext, KeyValue};
use runi_barn::{
    Change, CompactResult, ErrorKind, Result, Row, Snapshot, Store, Table, VacuumResult,
};
use runi_context::Context;

/// The instrumentation scope name used by [`Telemetry::global`].
pub const SCOPE_NAME: &str = "runi-barn-otel";

const SECONDS: &[f64] = &[
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

struct Inner {
    tracer: BoxedTracer,
    store_requests: Counter<u64>,
    store_duration: Histogram<f64>,
    store_bytes: Counter<u64>,
    commit_conflicts: Counter<u64>,
    table_ops: Counter<u64>,
    table_duration: Histogram<f64>,
    files_removed: Counter<u64>,
    files_added: Counter<u64>,
    compacted_rows: Counter<u64>,
    vacuum_deleted: Counter<u64>,
}

/// The handle every wrapper shares: one tracer, one meter, the instruments.
/// Cheap to clone.
#[derive(Clone)]
pub struct Telemetry {
    inner: Arc<Inner>,
    include_names: bool,
}

impl Telemetry {
    /// Telemetry on the global tracer and meter providers (the ones an
    /// application sets with `opentelemetry::global::set_*_provider`).
    pub fn global() -> Self {
        Self::new(global::tracer(SCOPE_NAME), &global::meter(SCOPE_NAME))
    }

    /// Telemetry on a tracer and meter you built from your own providers.
    pub fn new(tracer: BoxedTracer, meter: &Meter) -> Self {
        let counter = |name: &'static str, desc: &'static str, unit: &'static str| {
            meter
                .u64_counter(name)
                .with_description(desc)
                .with_unit(unit)
                .build()
        };
        let histogram = |name: &'static str, desc: &'static str| {
            meter
                .f64_histogram(name)
                .with_description(desc)
                .with_unit("s")
                .with_boundaries(SECONDS.to_vec())
                .build()
        };
        Telemetry {
            include_names: false,
            inner: Arc::new(Inner {
                tracer,
                store_requests: counter(
                    "barn.store.requests",
                    "Object-store calls made by Barn.",
                    "{request}",
                ),
                store_duration: histogram(
                    "barn.store.duration",
                    "Duration of object-store calls made by Barn.",
                ),
                store_bytes: counter(
                    "barn.store.bytes",
                    "Bytes written to (out) and read from (in) the object store.",
                    "By",
                ),
                commit_conflicts: counter(
                    "barn.commit.conflicts",
                    "Atomic creates of a commit object that lost the race (each makes the table retry).",
                    "{conflict}",
                ),
                table_ops: counter(
                    "barn.table.operations",
                    "Table operations by result.",
                    "{operation}",
                ),
                table_duration: histogram("barn.table.duration", "Duration of table operations."),
                files_removed: counter(
                    "barn.compaction.files_removed",
                    "Data files merged away by compaction.",
                    "{file}",
                ),
                files_added: counter(
                    "barn.compaction.files_added",
                    "Data files written by compaction.",
                    "{file}",
                ),
                compacted_rows: counter(
                    "barn.compaction.rows",
                    "Rows written by compaction.",
                    "{row}",
                ),
                vacuum_deleted: counter(
                    "barn.vacuum.deleted",
                    "Objects deleted by vacuum.",
                    "{object}",
                ),
            }),
        }
    }

    /// Like [`Telemetry::new`] for a concrete tracer, such as
    /// `provider.tracer("barn")` from an SDK provider.
    pub fn with_tracer<T>(tracer: T, meter: &Meter) -> Self
    where
        T: Tracer + Send + Sync + 'static,
        T::Span: Send + Sync + 'static,
    {
        Self::new(BoxedTracer::new(Box::new(tracer)), meter)
    }

    /// Adds the tenant scope and table name (`barn.scope`, `barn.table`) to
    /// store spans and metrics. Off by default: they identify tenants, and
    /// metric attributes multiply series.
    #[must_use]
    pub fn include_table_names(mut self, yes: bool) -> Self {
        self.include_names = yes;
        self
    }

    /// Wraps `store` so every call is traced and counted.
    pub fn wrap_store<S: Store>(&self, store: S) -> OtelStore<S> {
        OtelStore {
            inner: store,
            t: self.clone(),
        }
    }

    /// [`Table::put`] inside a `barn.table.put` span.
    pub fn put(&self, table: &Table, ctx: &Context, rows: &[Row]) -> Result<i64> {
        self.table_op("put", |span| {
            let r = table.put(ctx, rows);
            if let Ok(v) = &r {
                span.set_attribute(KeyValue::new("barn.version", *v));
            }
            span.set_attribute(KeyValue::new("barn.rows", rows.len() as i64));
            r
        })
    }

    /// [`Table::delete`] inside a `barn.table.delete` span.
    pub fn delete<K: AsRef<str>>(&self, table: &Table, ctx: &Context, keys: &[K]) -> Result<i64> {
        self.table_op("delete", |span| {
            let r = table.delete(ctx, keys);
            if let Ok(v) = &r {
                span.set_attribute(KeyValue::new("barn.version", *v));
            }
            span.set_attribute(KeyValue::new("barn.rows", keys.len() as i64));
            r
        })
    }

    /// [`Table::compact`] inside a `barn.table.compact` span; the result is
    /// recorded as span attributes and as the `barn.compaction.*` counters.
    pub fn compact(&self, table: &Table, ctx: &Context) -> Result<CompactResult> {
        let r = self.table_op("compact", |span| {
            let r = table.compact(ctx);
            if let Ok(c) = &r {
                span.set_attribute(KeyValue::new("barn.version", c.version));
                span.set_attribute(KeyValue::new("barn.compaction.removed", c.removed as i64));
                span.set_attribute(KeyValue::new("barn.compaction.added", c.added as i64));
                span.set_attribute(KeyValue::new("barn.compaction.rows", c.rows as i64));
            }
            r
        });
        if let Ok(c) = &r {
            self.inner.files_removed.add(c.removed as u64, &[]);
            self.inner.files_added.add(c.added as u64, &[]);
            self.inner.compacted_rows.add(c.rows as u64, &[]);
        }
        r
    }

    /// [`Table::vacuum`] inside a `barn.table.vacuum` span.
    pub fn vacuum(
        &self,
        table: &Table,
        ctx: &Context,
        retention: Duration,
    ) -> Result<VacuumResult> {
        let r = self.table_op("vacuum", |span| {
            let r = table.vacuum(ctx, retention);
            if let Ok(v) = &r {
                span.set_attribute(KeyValue::new("barn.vacuum.deleted", v.deleted.len() as i64));
                span.set_attribute(KeyValue::new("barn.vacuum.skipped", v.skipped.len() as i64));
            }
            r
        });
        if let Ok(v) = &r {
            self.inner.vacuum_deleted.add(v.deleted.len() as u64, &[]);
        }
        r
    }

    /// [`Snapshot::changes_since`] inside a `barn.table.changes_since` span.
    pub fn changes_since(
        &self,
        snapshot: &Snapshot<'_>,
        ctx: &Context,
        prefix: &str,
        after: i64,
    ) -> Result<Vec<Change>> {
        self.table_op("changes_since", |span| {
            let r = snapshot.changes_since(ctx, prefix, after);
            if let Ok(rows) = &r {
                span.set_attribute(KeyValue::new("barn.rows", rows.len() as i64));
            }
            span.set_attribute(KeyValue::new("barn.after", after));
            r
        })
    }

    /// Runs `f` inside a `barn.table.<op>` span that is the current
    /// OpenTelemetry context for the duration, and records the operation
    /// counter and duration. `f` receives the span to add attributes to.
    pub fn table_op<T>(
        &self,
        op: &'static str,
        f: impl FnOnce(&mut OtelSpan) -> Result<T>,
    ) -> Result<T> {
        let parent = OtelContext::current();
        let span = self
            .inner
            .tracer
            .span_builder(format!("barn.table.{op}"))
            .with_kind(SpanKind::Internal)
            .with_attributes([KeyValue::new("barn.table.operation", op)])
            .start_with_context(&self.inner.tracer, &parent);
        let cx = parent.with_span(span);
        let guard = cx.clone().attach();
        let started = Instant::now();
        let mut handle = OtelSpan { cx: cx.clone() };
        let r = f(&mut handle);
        let elapsed = started.elapsed().as_secs_f64();
        let result = match &r {
            Ok(_) => "ok".to_owned(),
            Err(e) => {
                cx.span().set_status(Status::error(kind_label(e.kind())));
                kind_label(e.kind())
            }
        };
        let attrs = [
            KeyValue::new("barn.table.operation", op),
            KeyValue::new("barn.result", result),
        ];
        self.inner.table_ops.add(1, &attrs);
        self.inner.table_duration.record(elapsed, &attrs);
        drop(guard);
        cx.span().end();
        r
    }
}

/// The span of a table operation, as handed to [`Telemetry::table_op`]'s
/// closure so it can add attributes.
pub struct OtelSpan {
    cx: OtelContext,
}

impl OtelSpan {
    /// Adds an attribute to the span. Never pass row keys or payloads.
    pub fn set_attribute(&mut self, kv: KeyValue) {
        self.cx.span().set_attribute(kv);
    }
}

/// A [`Store`] that traces and counts every call to the store it wraps.
/// Build one with [`Telemetry::wrap_store`].
pub struct OtelStore<S> {
    inner: S,
    t: Telemetry,
}

impl<S> OtelStore<S> {
    /// The wrapped store.
    pub fn inner(&self) -> &S {
        &self.inner
    }

    fn call<T>(
        &self,
        op: &'static str,
        key: &str,
        out_bytes: usize,
        f: impl FnOnce() -> Result<T>,
        in_bytes: impl FnOnce(&T) -> usize,
    ) -> Result<T> {
        let t = &*self.t.inner;
        let (kind, scope, table) = classify(key);
        let mut attrs = vec![
            KeyValue::new("barn.store.operation", op),
            KeyValue::new("barn.object.kind", kind),
        ];
        if self.t.include_names {
            if let Some(s) = scope {
                attrs.push(KeyValue::new("barn.scope", s.to_owned()));
            }
            if let Some(s) = table {
                attrs.push(KeyValue::new("barn.table", s.to_owned()));
            }
        }
        let parent = OtelContext::current();
        let mut span = t
            .tracer
            .span_builder(format!("barn.store.{op}"))
            .with_kind(SpanKind::Client)
            .with_attributes(attrs.clone())
            .start_with_context(&t.tracer, &parent);
        let started = Instant::now();
        let r = f();
        let elapsed = started.elapsed().as_secs_f64();
        let result = match &r {
            Ok(_) => "ok",
            Err(e) if e.is(ErrorKind::Exists) => "exists",
            Err(e) if e.is(ErrorKind::NotFound) => "not_found",
            Err(_) => "error",
        };
        if let Err(e) = &r {
            span.set_attribute(KeyValue::new("barn.error.kind", kind_label(e.kind())));
            // Lost races and absent keys are answers, not failures.
            if result == "error" {
                span.set_status(Status::error(kind_label(e.kind())));
            }
            if op == "put_if_absent" && result == "exists" && (kind == "log" || kind == "tx") {
                t.commit_conflicts
                    .add(1, &[KeyValue::new("barn.object.kind", kind)]);
            }
        }
        attrs.push(KeyValue::new("barn.result", result));
        t.store_requests.add(1, &attrs);
        t.store_duration.record(elapsed, &attrs);
        if let Ok(v) = &r {
            let in_n = in_bytes(v);
            for (n, direction) in [(out_bytes, "out"), (in_n, "in")] {
                if n > 0 {
                    t.store_bytes.add(
                        n as u64,
                        &[
                            KeyValue::new("barn.store.operation", op),
                            KeyValue::new("barn.object.kind", kind),
                            KeyValue::new("barn.direction", direction),
                        ],
                    );
                    span.set_attribute(KeyValue::new("barn.bytes", n as i64));
                }
            }
        }
        span.end();
        r
    }
}

impl<S: Store> Store for OtelStore<S> {
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        self.call(
            "put",
            key,
            data.len(),
            || self.inner.put(ctx, key, data),
            |_| 0,
        )
    }

    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        self.call(
            "put_if_absent",
            key,
            data.len(),
            || self.inner.put_if_absent(ctx, key, data),
            |_| 0,
        )
    }

    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        self.call("get", key, 0, || self.inner.get(ctx, key), |v| v.len())
    }

    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>> {
        self.call("list", prefix, 0, || self.inner.list(ctx, prefix), |_| 0)
    }

    fn delete(&self, ctx: &Context, key: &str) -> Result<()> {
        self.call("delete", key, 0, || self.inner.delete(ctx, key), |_| 0)
    }
}

/// Splits `tables/<scope>/<table>/<path>` (or the group stream
/// `groups/<scope>/<group>/_tx/<seq>`) into an object kind and the names.
/// The kind is one of `data`, `log`, `checkpoint`, `checkpoint_hint`, `tx`,
/// `other`.
fn classify(key: &str) -> (&'static str, Option<&str>, Option<&str>) {
    let mut p = key.split('/');
    let root = p.next().unwrap_or("");
    if root != "tables" && root != "groups" {
        return ("other", None, None);
    }
    let scope = p.next().filter(|s| !s.is_empty());
    let table = p.next().filter(|s| !s.is_empty());
    let kind = match p.next() {
        Some("data") => "data",
        Some("_log") => "log",
        Some("_checkpoint") => match p.next() {
            Some("_last") => "checkpoint_hint",
            _ => "checkpoint",
        },
        Some("_tx") => "tx",
        _ => "other",
    };
    (kind, scope, table)
}

/// An error kind as a stable snake_case label.
fn kind_label(k: ErrorKind) -> String {
    let dbg = format!("{k:?}");
    let mut out = String::with_capacity(dbg.len() + 2);
    for (i, c) in dbg.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests;
