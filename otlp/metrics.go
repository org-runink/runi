// SPDX-License-Identifier: BSD-3-Clause

package otlp

import (
	"math"
	"sort"
	"time"
)

// Field numbers from opentelemetry/proto/metrics/v1/metrics.proto and the
// metrics service request. These are wire contract.
const (
	fReqResourceMetrics = 1 // ExportMetricsServiceRequest.resource_metrics
	fRMResource         = 1 // ResourceMetrics.resource
	fRMScopeMetrics     = 2 // ResourceMetrics.scope_metrics
	fSMScope            = 1 // ScopeMetrics.scope
	fSMMetrics          = 2 // ScopeMetrics.metrics
	fMName              = 1 // Metric.name
	fMDescription       = 2 // Metric.description
	fMUnit              = 3 // Metric.unit
	fMGauge             = 5 // Metric.gauge
	fMSum               = 7 // Metric.sum
	fDataPoints         = 1 // Gauge.data_points, Sum.data_points
	fSumTemporality     = 2 // Sum.aggregation_temporality
	fSumIsMonotonic     = 3 // Sum.is_monotonic
	fDPStartTime        = 2 // NumberDataPoint.start_time_unix_nano
	fDPTime             = 3 // NumberDataPoint.time_unix_nano
	fDPAsDouble         = 4 // NumberDataPoint.as_double
	fDPAttributes       = 7 // NumberDataPoint.attributes
)

// temporalityCumulative is AggregationTemporality.CUMULATIVE: a counter
// reports a running total since its start, not the change since last time.
const temporalityCumulative = 2

// MetricKind distinguishes the two instrument shapes this package encodes.
type MetricKind uint8

// The instrument shapes. A histogram or summary is not produced here; if you
// need one, the official SDK is the better tool.
const (
	// Gauge is an instantaneous reading that may go up or down.
	Gauge MetricKind = iota
	// Counter is a cumulative, monotonic total since the batch's Start.
	Counter
)

// Point is one measurement of a [Metric], with the attributes that identify
// its time series.
type Point struct {
	// Attrs identify the series. They are sorted by key at encode time.
	Attrs []Attr
	// Value is the measurement. Non-finite values are never exported.
	Value float64
}

// Metric is one named instrument and its points.
type Metric struct {
	// Name is the metric name, by convention dotted or underscored.
	Name string
	// Description is optional human-readable text.
	Description string
	// Unit is a UCUM unit such as "By", "ms" or "1".
	Unit string
	// Kind is [Gauge] or [Counter].
	Kind MetricKind
	// Points are the measurements.
	Points []Point
}

// Metrics is a batch of instruments sharing one resource, scope and timestamp.
type Metrics struct {
	// Resource describes what produced the measurements.
	Resource []Attr
	// ScopeName and ScopeVersion name the instrumentation.
	ScopeName    string
	ScopeVersion string
	// Start is when the counters in this batch began accumulating. It is
	// ignored for gauges.
	Start time.Time
	// Time is when the measurements were taken.
	Time time.Time
	// Metrics is the batch.
	Metrics []Metric
}

// Add records one point, creating the metric on first use of its name.
//
// A non-finite value is dropped rather than recorded: NaN and ±Inf poison
// every aggregate a collector computes downstream.
func (m *Metrics) Add(name, unit, description string, kind MetricKind, value float64, attrs ...Attr) {
	if math.IsNaN(value) || math.IsInf(value, 0) {
		return
	}
	for i := range m.Metrics {
		if m.Metrics[i].Name == name {
			m.Metrics[i].Points = append(m.Metrics[i].Points, Point{Attrs: attrs, Value: value})
			return
		}
	}
	m.Metrics = append(m.Metrics, Metric{
		Name:        name,
		Description: description,
		Unit:        unit,
		Kind:        kind,
		Points:      []Point{{Attrs: attrs, Value: value}},
	})
}

// sortedAttrs returns the attributes ordered by key, without disturbing the
// caller's slice.
//
// This is a correctness requirement, not tidiness: a collector identifies a
// series by its attribute set, so the same set written in two orders must
// encode identically or it becomes two series.
func sortedAttrs(a []Attr) []Attr {
	if len(a) < 2 {
		return a
	}
	c := make([]Attr, len(a))
	copy(c, a)
	sort.SliceStable(c, func(i, j int) bool { return c[i].Key < c[j].Key })
	return c
}

// Encode returns the batch as an ExportMetricsServiceRequest, the body of a
// POST to a collector's /v1/metrics.
func (m *Metrics) Encode() []byte {
	ts, start := unixNano(m.Time), unixNano(m.Start)
	var req pb
	req.msg(fReqResourceMetrics, func(rm *pb) {
		rm.resource(fRMResource, sortedAttrs(m.Resource))
		rm.msg(fRMScopeMetrics, func(sm *pb) {
			sm.scope(fSMScope, m.ScopeName, m.ScopeVersion)
			for _, met := range m.Metrics {
				sm.msg(fSMMetrics, func(mm *pb) {
					mm.str(fMName, met.Name)
					mm.str(fMDescription, met.Description)
					mm.str(fMUnit, met.Unit)
					field := uint64(fMGauge)
					if met.Kind == Counter {
						field = fMSum
					}
					mm.msg(field, func(data *pb) {
						for _, pt := range met.Points {
							if math.IsNaN(pt.Value) || math.IsInf(pt.Value, 0) {
								continue
							}
							data.msg(fDataPoints, func(dp *pb) {
								if met.Kind == Counter {
									dp.fixed64(fDPStartTime, start)
								}
								dp.fixed64(fDPTime, ts)
								dp.double(fDPAsDouble, pt.Value)
								for _, a := range sortedAttrs(pt.Attrs) {
									dp.keyValue(fDPAttributes, a)
								}
							})
						}
						if met.Kind == Counter {
							data.tag(fSumTemporality, wtVarint)
							data.varint(temporalityCumulative)
							data.tag(fSumIsMonotonic, wtVarint)
							data.varint(1)
						}
					})
				})
			}
		})
	})
	return req.b
}
