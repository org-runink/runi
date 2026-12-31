// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Tests run against the SDK's in-memory exporters: real spans and real
//! metric aggregation, no collector.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use opentelemetry::metrics::MeterProvider as _;
use opentelemetry::trace::{Status, TracerProvider as _};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use runi_barn::{Error, ErrorKind, MemStore, Options, Result, Row, Store, Table};
use runi_context::Context;
use runi_seal::Kek;

use super::*;

struct Rig {
    spans: InMemorySpanExporter,
    metrics: InMemoryMetricExporter,
    meter_provider: SdkMeterProvider,
    telemetry: Telemetry,
}

fn rig() -> Rig {
    let spans = InMemorySpanExporter::default();
    let tp = SdkTracerProvider::builder()
        .with_simple_exporter(spans.clone())
        .build();
    let metrics = InMemoryMetricExporter::default();
    let mp = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(metrics.clone()).build())
        .build();
    let telemetry = Telemetry::with_tracer(tp.tracer("test"), &mp.meter("test"));
    Rig {
        spans,
        metrics,
        meter_provider: mp,
        telemetry,
    }
}

impl Rig {
    fn spans(&self) -> Vec<SpanData> {
        self.spans.get_finished_spans().expect("spans")
    }

    fn spans_named(&self, name: &str) -> Vec<SpanData> {
        self.spans()
            .into_iter()
            .filter(|s| s.name == name)
            .collect()
    }

    /// Sum of a u64 counter's data points whose attributes contain every
    /// `(key, value)` in `want`, from the newest export.
    fn counter(&self, name: &str, want: &[(&str, &str)]) -> u64 {
        self.meter_provider.force_flush().expect("flush");
        let all = self.metrics.get_finished_metrics().expect("metrics");
        let Some(latest) = all.last() else { return 0 };
        let mut total = 0;
        for sm in latest.scope_metrics() {
            for m in sm.metrics().filter(|m| m.name() == name) {
                if let AggregatedMetrics::U64(MetricData::Sum(sum)) = m.data() {
                    for dp in sum.data_points() {
                        let attrs: Vec<(String, String)> = dp
                            .attributes()
                            .map(|kv| (kv.key.to_string(), kv.value.to_string()))
                            .collect();
                        if want
                            .iter()
                            .all(|(k, v)| attrs.iter().any(|(ak, av)| ak == k && av == v))
                        {
                            total += dp.value();
                        }
                    }
                }
            }
        }
        total
    }

    /// Number of recorded values in an f64 histogram, from the newest export.
    fn histogram_count(&self, name: &str) -> u64 {
        self.meter_provider.force_flush().expect("flush");
        let all = self.metrics.get_finished_metrics().expect("metrics");
        let Some(latest) = all.last() else { return 0 };
        let mut total = 0;
        for sm in latest.scope_metrics() {
            for m in sm.metrics().filter(|m| m.name() == name) {
                if let AggregatedMetrics::F64(MetricData::Histogram(h)) = m.data() {
                    total += h.data_points().map(|dp| dp.count()).sum::<u64>();
                }
            }
        }
        total
    }

    /// Everything the rig recorded, as one debug string, to search for leaks.
    fn everything(&self) -> String {
        self.meter_provider.force_flush().expect("flush");
        format!(
            "{:?}{:?}",
            self.spans(),
            self.metrics.get_finished_metrics()
        )
    }
}

fn attr<'a>(s: &'a SpanData, key: &str) -> Option<&'a opentelemetry::Value> {
    s.attributes
        .iter()
        .find(|kv| kv.key.as_str() == key)
        .map(|kv| &kv.value)
}

fn ctx() -> Context {
    Context::background()
}

fn kek() -> Kek {
    Kek::from_bytes([7; 32], "otel-test").expect("kek")
}

/// A store that can be told to lose one commit race, or to fail `get`.
#[derive(Default)]
struct Flaky {
    inner: MemStore,
    lose_one_log_create: AtomicBool,
    fail_get: AtomicBool,
}

impl Store for Flaky {
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        self.inner.put(ctx, key, data)
    }
    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        if key.contains("/_log/") && self.lose_one_log_create.swap(false, Ordering::SeqCst) {
            return Err(Error::exists(key));
        }
        self.inner.put_if_absent(ctx, key, data)
    }
    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        if self.fail_get.load(Ordering::SeqCst) {
            return Err(Error::new(
                ErrorKind::Store,
                "bucket secret-bucket-name is unreachable",
            ));
        }
        self.inner.get(ctx, key)
    }
    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>> {
        self.inner.list(ctx, prefix)
    }
    fn delete(&self, ctx: &Context, key: &str) -> Result<()> {
        self.inner.delete(ctx, key)
    }
}

fn table_on(store: impl Store + 'static, opts: Options) -> Table {
    Table::open(store, kek(), "acme", "events", opts).expect("open table")
}

#[test]
fn table_put_is_a_span_with_store_spans_as_children() {
    let r = rig();
    let table = table_on(r.telemetry.wrap_store(MemStore::new()), Options::default());
    let v = r
        .telemetry
        .put(&table, &ctx(), &[Row::new("k1", "v1")])
        .expect("put");
    assert_eq!(v, 1);

    let parents = r.spans_named("barn.table.put");
    assert_eq!(parents.len(), 1, "one table span");
    let parent = &parents[0];
    assert_eq!(attr(parent, "barn.version"), Some(&1i64.into()));
    assert_eq!(attr(parent, "barn.rows"), Some(&1i64.into()));

    let creates = r.spans_named("barn.store.put_if_absent");
    assert!(
        creates.len() >= 2,
        "a data file and a log entry are created, got {}",
        creates.len()
    );
    for c in &creates {
        assert_eq!(
            c.parent_span_id,
            parent.span_context.span_id(),
            "store spans on the calling thread nest under the table span"
        );
    }
    let kinds: Vec<String> = creates
        .iter()
        .filter_map(|c| attr(c, "barn.object.kind").map(|v| v.to_string()))
        .collect();
    assert!(kinds.contains(&"data".to_owned()) && kinds.contains(&"log".to_owned()));

    assert_eq!(
        r.counter(
            "barn.table.operations",
            &[("barn.table.operation", "put"), ("barn.result", "ok")]
        ),
        1
    );
    assert!(r.counter("barn.store.requests", &[("barn.result", "ok")]) >= 2);
    assert!(r.counter("barn.store.bytes", &[("barn.direction", "out")]) > 0);
    assert!(r.histogram_count("barn.store.duration") >= 2);
    assert_eq!(r.histogram_count("barn.table.duration"), 1);
    assert_eq!(
        r.counter("barn.commit.conflicts", &[]),
        0,
        "no race, no conflict"
    );
}

#[test]
fn reads_count_bytes_in() {
    let r = rig();
    let table = table_on(r.telemetry.wrap_store(MemStore::new()), Options::default());
    r.telemetry
        .put(&table, &ctx(), &[Row::new("k1", "hello")])
        .expect("put");
    let (rec, found) = table.get(&ctx(), "k1").expect("get");
    assert!(found && rec.payload == b"hello");
    assert!(r.counter("barn.store.bytes", &[("barn.direction", "in")]) > 0);
    assert!(!r.spans_named("barn.store.get").is_empty());
    assert!(!r.spans_named("barn.store.list").is_empty());
}

#[test]
fn a_lost_commit_race_is_counted_and_the_put_still_succeeds() {
    let r = rig();
    let flaky = Flaky::default();
    flaky.lose_one_log_create.store(true, Ordering::SeqCst);
    let table = table_on(r.telemetry.wrap_store(flaky), Options::default());
    let v = r
        .telemetry
        .put(&table, &ctx(), &[Row::new("k1", "v1")])
        .expect("the table retries and wins");
    assert_eq!(v, 1);

    assert_eq!(
        r.counter("barn.commit.conflicts", &[("barn.object.kind", "log")]),
        1
    );
    assert_eq!(
        r.counter(
            "barn.store.requests",
            &[
                ("barn.store.operation", "put_if_absent"),
                ("barn.result", "exists")
            ]
        ),
        1
    );
    let lost: Vec<SpanData> = r
        .spans_named("barn.store.put_if_absent")
        .into_iter()
        .filter(|s| attr(s, "barn.error.kind").is_some())
        .collect();
    assert_eq!(lost.len(), 1, "exactly the lost create is marked");
    assert_eq!(
        lost[0].status,
        Status::Unset,
        "a lost race is an answer, not a failure"
    );
    assert_eq!(
        attr(&lost[0], "barn.error.kind").map(|v| v.to_string()),
        Some("exists".to_owned())
    );
}

#[test]
fn an_absent_key_is_not_an_error() {
    let r = rig();
    let store = r.telemetry.wrap_store(MemStore::new());
    let err = store
        .get(&ctx(), "tables/acme/events/data/none.avro")
        .expect_err("absent");
    assert!(err.is(ErrorKind::NotFound));
    let spans = r.spans_named("barn.store.get");
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].status, Status::Unset);
    assert_eq!(
        r.counter("barn.store.requests", &[("barn.result", "not_found")]),
        1
    );
}

#[test]
fn a_store_failure_marks_the_span_with_the_kind_and_no_message() {
    let r = rig();
    let flaky = Flaky::default();
    flaky.fail_get.store(true, Ordering::SeqCst);
    let store = r.telemetry.wrap_store(flaky);
    let err = store
        .get(&ctx(), "tables/acme/events/_log/00000000000000000001.json")
        .expect_err("fails");
    assert!(err.is(ErrorKind::Store));

    let spans = r.spans_named("barn.store.get");
    assert_eq!(spans.len(), 1);
    assert_eq!(
        spans[0].status,
        Status::Error {
            description: "store".into()
        }
    );
    assert_eq!(
        r.counter("barn.store.requests", &[("barn.result", "error")]),
        1
    );
    assert!(
        !r.everything().contains("secret-bucket-name"),
        "an error message can name a bucket or a key; it must not be exported"
    );
}

#[test]
fn row_keys_payloads_and_tenant_names_are_not_exported_by_default() {
    let r = rig();
    // Names unlikely to occur in any field name or label of the SDK's output.
    let table = Table::open(
        r.telemetry.wrap_store(MemStore::new()),
        kek(),
        "tenant-zq81",
        "ledger-xk42",
        Options::default(),
    )
    .expect("open");
    r.telemetry
        .put(
            &table,
            &ctx(),
            &[Row::new("patient-1234", "ssn-999-00-1111")],
        )
        .expect("put");
    r.telemetry.compact(&table, &ctx()).expect("compact");
    let all = r.everything();
    assert!(
        all.contains("barn.store.put_if_absent"),
        "the search covers real output"
    );
    for secret in [
        "patient-1234",
        "ssn-999-00-1111",
        "tenant-zq81",
        "ledger-xk42",
    ] {
        assert!(
            !all.contains(secret),
            "{secret:?} must not appear in any span or metric"
        );
    }
}

#[test]
fn table_names_are_exported_only_when_asked() {
    let r = rig();
    let telemetry = r.telemetry.clone().include_table_names(true);
    let table = table_on(telemetry.wrap_store(MemStore::new()), Options::default());
    telemetry
        .put(&table, &ctx(), &[Row::new("k", "v")])
        .expect("put");
    let s = &r.spans_named("barn.store.put_if_absent")[0];
    assert_eq!(
        attr(s, "barn.scope").map(|v| v.to_string()),
        Some("acme".to_owned())
    );
    assert_eq!(
        attr(s, "barn.table").map(|v| v.to_string()),
        Some("events".to_owned())
    );
}

#[test]
fn compaction_results_are_recorded() {
    let r = rig();
    // Every file is "small", so four one-row commits are worth merging.
    let table = table_on(
        r.telemetry.wrap_store(MemStore::new()),
        Options::default().compaction(1 << 30, 0.5),
    );
    for i in 0..4 {
        r.telemetry
            .put(&table, &ctx(), &[Row::new(format!("k{i}"), "v")])
            .expect("put");
    }
    let c = r.telemetry.compact(&table, &ctx()).expect("compact");
    assert!(c.removed >= 2, "compaction merged files: {c:?}");

    let span = &r.spans_named("barn.table.compact")[0];
    assert_eq!(
        attr(span, "barn.compaction.removed"),
        Some(&(c.removed as i64).into())
    );
    assert_eq!(
        attr(span, "barn.compaction.rows"),
        Some(&(c.rows as i64).into())
    );
    assert_eq!(
        r.counter("barn.compaction.files_removed", &[]),
        c.removed as u64
    );
    assert_eq!(
        r.counter("barn.compaction.files_added", &[]),
        c.added as u64
    );
    assert_eq!(r.counter("barn.compaction.rows", &[]), c.rows as u64);
    assert_eq!(
        r.counter(
            "barn.table.operations",
            &[("barn.table.operation", "compact"), ("barn.result", "ok")]
        ),
        1
    );
}

#[test]
fn a_failed_table_operation_is_labelled_with_its_kind() {
    let r = rig();
    let table = table_on(r.telemetry.wrap_store(MemStore::new()), Options::default());
    let err = r
        .telemetry
        .put(&table, &ctx(), &[Row::new("", "empty key is invalid")])
        .expect_err("invalid");
    assert!(err.is(ErrorKind::Invalid));
    assert_eq!(
        r.counter(
            "barn.table.operations",
            &[("barn.table.operation", "put"), ("barn.result", "invalid")]
        ),
        1
    );
    assert_eq!(
        r.spans_named("barn.table.put")[0].status,
        Status::Error {
            description: "invalid".into()
        }
    );
}

#[test]
fn objects_are_classified_by_path() {
    assert_eq!(
        classify("tables/a/t/data/0001.avro"),
        ("data", Some("a"), Some("t"))
    );
    assert_eq!(
        classify("tables/a/t/_log/00000000000000000009.json").0,
        "log"
    );
    assert_eq!(
        classify("tables/a/t/_checkpoint/_last").0,
        "checkpoint_hint"
    );
    assert_eq!(
        classify("tables/a/t/_checkpoint/00000000000000000010.avro").0,
        "checkpoint"
    );
    assert_eq!(classify("groups/a/g/_tx/00000000000000000003.json").0, "tx");
    assert_eq!(classify("elsewhere/x").0, "other");
    // A table named like a directory must not be mistaken for one.
    assert_eq!(classify("tables/data/_log/_log/1.json").0, "log");
}

#[test]
fn error_kinds_become_snake_case_labels() {
    assert_eq!(kind_label(ErrorKind::RetriesExhausted), "retries_exhausted");
    assert_eq!(kind_label(ErrorKind::NotFound), "not_found");
    assert_eq!(kind_label(ErrorKind::Store), "store");
}

#[test]
fn the_wrapper_is_a_store_for_any_store() {
    // Arc<dyn Store> in, Store out: it composes with the rest of Barn.
    let r = rig();
    let inner: Arc<dyn Store> = Arc::new(MemStore::new());
    let wrapped = r.telemetry.wrap_store(inner);
    wrapped
        .put(&ctx(), "tables/a/t/_checkpoint/_last", b"1")
        .expect("put");
    assert_eq!(
        wrapped
            .get(&ctx(), "tables/a/t/_checkpoint/_last")
            .expect("get"),
        b"1"
    );
    assert_eq!(
        wrapped.inner().list(&ctx(), "tables/").expect("list").len(),
        1
    );
}
