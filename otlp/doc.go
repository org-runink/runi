// SPDX-License-Identifier: BSD-3-Clause

// Package otlp encodes OpenTelemetry logs and metrics as OTLP protobuf and
// sends them over HTTP, using the standard library alone.
//
// The official OpenTelemetry Go SDK is the right choice for most services, and
// this package is not a replacement for it: it has no tracing, no samplers, no
// instrumentation registry, no batching processor and no views. What it has is
// a dependency list of nothing at all.
//
// That matters in a narrow but real set of places. A binary built for an
// appliance or an initramfs, a vendored or air-gapped build, a service whose
// supply chain is audited line by line, a sidecar that must stay small: in
// those, pulling gRPC and a protobuf runtime in order to post a log record is
// the wrong trade. OTLP itself is a modest wire format. The messages needed for
// logs and metrics are written here by hand, in a few hundred lines, and sent
// with net/http.
//
// # Which to use
//
//   - [Logs] is a batch of [Record] values: an event each, with a severity, a
//     body, attributes, and optionally the trace and span it belongs to.
//     Records answer "what happened".
//   - [Metrics] is a batch of gauges and cumulative counters, added through
//     [Metrics.Add]. Metrics answer "how much".
//   - [Client] posts either one to a collector, over http or https, with a
//     caller-supplied [net/http.Client] when the defaults will not do.
//
// Both batches encode through [Logs.Encode] and [Metrics.Encode] if you would
// rather send the bytes yourself.
//
// # Two behaviours worth knowing
//
// Metric attributes are sorted by key before encoding. A collector identifies a
// time series by its attribute set, so two batches that differ only in the
// order attributes were added must encode identically, or they become two
// series. Log attributes are deliberately NOT sorted: a record is one event
// rather than a series key, and the order the caller wrote is worth keeping.
//
// Non-finite metric values are never exported. NaN and ±Inf are dropped by
// [Metrics.Add] and again at encode time, because a collector that accepts one
// poisons every aggregate computed from it downstream.
//
// # Example
//
// A gauge and a counter to a collector on loopback:
//
//	m := &otlp.Metrics{
//		Resource: []otlp.Attr{otlp.String("service.name", "my-service")},
//		Time:     time.Now(),
//	}
//	m.Add("queue_depth", "1", "items waiting", otlp.Gauge, 7, otlp.String("queue", "ingest"))
//
//	c := &otlp.Client{Endpoint: "http://127.0.0.1:4318"}
//	if err := c.SendMetrics(ctx, m); err != nil {
//		log.Print(err)
//	}
//
// # Specification
//
// The encoding follows the OTLP protobuf definitions: opentelemetry/proto/
// logs/v1/logs.proto, metrics/v1/metrics.proto and common/v1/common.proto. Field
// numbers are wire contract, so they are named constants here rather than
// integers at the call site, and the tests assert through a protobuf reader so
// that a change fails when a collector would read the wrong thing.
package otlp
