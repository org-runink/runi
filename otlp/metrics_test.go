// SPDX-License-Identifier: BSD-3-Clause

package otlp

import (
	"bytes"
	"math"
	"testing"
	"time"
)

var started = time.Unix(1699990000, 0).UTC()

func sampleMetrics() *Metrics {
	m := &Metrics{
		Resource:     []Attr{String("service.name", "riverd")},
		ScopeName:    "river",
		ScopeVersion: "0.1.0",
		Start:        started,
		Time:         when,
	}
	m.Add("queue_depth", "1", "items waiting", Gauge, 7, String("queue", "ingest"))
	m.Add("bytes_total", "By", "bytes written", Counter, 42)
	return m
}

func scopeMetrics(t *testing.T, enc []byte) []byte {
	t.Helper()
	return only(t, only(t, enc, fReqResourceMetrics), fRMScopeMetrics)
}

func TestGaugeCarriesValueTimeAndAttributes(t *testing.T) {
	sm := scopeMetrics(t, sampleMetrics().Encode())
	m := all(t, sm, fSMMetrics)[0]
	if got := str(t, only(t, m, fMName)); got != "queue_depth" {
		t.Errorf("name = %q", got)
	}
	if got := str(t, only(t, m, fMUnit)); got != "1" {
		t.Errorf("unit = %q", got)
	}
	if got := str(t, only(t, m, fMDescription)); got != "items waiting" {
		t.Errorf("description = %q", got)
	}
	dp := only(t, only(t, m, fMGauge), fDataPoints)
	if got := f64(t, only(t, dp, fDPAsDouble)); got != 7 {
		t.Errorf("value = %v", got)
	}
	if got := u64(t, only(t, dp, fDPTime)); got != uint64(when.UnixNano()) {
		t.Errorf("time = %d", got)
	}
	if got := str(t, only(t, only(t, dp, fDPAttributes), fKVKey)); got != "queue" {
		t.Errorf("attribute key = %q", got)
	}
}

func TestGaugeHasNoStartTimeAndNoTemporality(t *testing.T) {
	// A gauge is an instantaneous reading. A start time or a CUMULATIVE
	// temporality on one tells a collector it is a counter, and it will then
	// compute rates from it.
	sm := scopeMetrics(t, sampleMetrics().Encode())
	g := only(t, all(t, sm, fSMMetrics)[0], fMGauge)
	if has(t, only(t, g, fDataPoints), fDPStartTime) {
		t.Error("a gauge data point must carry no start time")
	}
	if has(t, g, fSumTemporality) || has(t, g, fSumIsMonotonic) {
		t.Error("a gauge must carry no temporality or monotonicity")
	}
}

func TestCounterIsCumulativeMonotonicAndStartsWhereItSays(t *testing.T) {
	sm := scopeMetrics(t, sampleMetrics().Encode())
	m := all(t, sm, fSMMetrics)[1]
	if got := str(t, only(t, m, fMName)); got != "bytes_total" {
		t.Errorf("name = %q", got)
	}
	sum := only(t, m, fMSum)
	if got := u64(t, only(t, sum, fSumTemporality)); got != temporalityCumulative {
		t.Errorf("temporality = %d, want CUMULATIVE", got)
	}
	if got := u64(t, only(t, sum, fSumIsMonotonic)); got != 1 {
		t.Errorf("is_monotonic = %d", got)
	}
	dp := only(t, sum, fDataPoints)
	if got := u64(t, only(t, dp, fDPStartTime)); got != uint64(started.UnixNano()) {
		t.Errorf("start = %d", got)
	}
}

func TestCounterGoesInSumAndGaugeInGauge(t *testing.T) {
	// Swapping these two field numbers is the most consequential mistake
	// available here: the batch still decodes, and every counter silently
	// becomes a gauge.
	sm := scopeMetrics(t, sampleMetrics().Encode())
	ms := all(t, sm, fSMMetrics)
	if !has(t, ms[0], fMGauge) {
		t.Error("a gauge belongs in field 5")
	}
	if !has(t, ms[1], fMSum) {
		t.Error("a counter belongs in field 7")
	}
}

func TestMetricAttributesAreSortedSoOneSeriesDoesNotBecomeTwo(t *testing.T) {
	enc := func(attrs ...Attr) []byte {
		m := &Metrics{Time: when}
		m.Add("m", "1", "", Gauge, 1, attrs...)
		return m.Encode()
	}
	a := enc(String("zone", "a"), Int("shard", 1), Float("ratio", 0.5))
	b := enc(Float("ratio", 0.5), String("zone", "a"), Int("shard", 1))
	if !bytes.Equal(a, b) {
		t.Error("attribute order must not change the encoding")
	}
}

func TestSortingDoesNotDisturbTheCallersSlice(t *testing.T) {
	attrs := []Attr{String("zebra", "1"), String("alpha", "2")}
	m := &Metrics{Time: when}
	m.Add("m", "1", "", Gauge, 1, attrs...)
	m.Encode()
	if attrs[0].Key != "zebra" {
		t.Errorf("Encode reordered the caller's slice: %+v", attrs)
	}
}

func TestResourceAttributesAreSortedToo(t *testing.T) {
	m := &Metrics{Time: when, Resource: []Attr{String("zone", "b"), String("alpha", "a")}}
	m.Add("m", "1", "", Gauge, 1)
	res := only(t, only(t, m.Encode(), fReqResourceMetrics), fRMResource)
	first := all(t, res, fResAttrs)[0]
	if got := str(t, only(t, first, fKVKey)); got != "alpha" {
		t.Errorf("resource attributes should be sorted, first = %q", got)
	}
}

func TestNonFiniteValuesNeverReachTheWire(t *testing.T) {
	// NaN and infinity poison every aggregate computed downstream.
	m := &Metrics{Time: when}
	m.Add("a", "1", "", Gauge, math.NaN())
	m.Add("b", "1", "", Gauge, math.Inf(1))
	m.Add("c", "1", "", Gauge, math.Inf(-1))
	if len(m.Metrics) != 0 {
		t.Fatalf("Add should drop them, got %+v", m.Metrics)
	}

	// And past Add, Encode still refuses them.
	m.Metrics = []Metric{{
		Name:   "sneaky",
		Unit:   "1",
		Kind:   Gauge,
		Points: []Point{{Value: math.NaN()}, {Value: 1}},
	}}
	g := only(t, all(t, scopeMetrics(t, m.Encode()), fSMMetrics)[0], fMGauge)
	if got := len(all(t, g, fDataPoints)); got != 1 {
		t.Errorf("want only the finite point, got %d points", got)
	}
}

func TestPointsOfOneNameGatherUnderASingleMetric(t *testing.T) {
	m := &Metrics{Time: when}
	m.Add("lat", "ms", "", Gauge, 1, String("p", "50"))
	m.Add("lat", "ms", "", Gauge, 2, String("p", "99"))
	if len(m.Metrics) != 1 {
		t.Fatalf("want 1 metric, got %d", len(m.Metrics))
	}
	g := only(t, all(t, scopeMetrics(t, m.Encode()), fSMMetrics)[0], fMGauge)
	if got := len(all(t, g, fDataPoints)); got != 2 {
		t.Errorf("want 2 data points, got %d", got)
	}
}

func TestAMetricsBatchWithNoScopeWritesNoScopeBlock(t *testing.T) {
	m := &Metrics{Time: when}
	m.Add("m", "1", "", Gauge, 1)
	if has(t, scopeMetrics(t, m.Encode()), fSMScope) {
		t.Error("an unnamed scope should write no scope block")
	}
}

func TestSortedAttrsShortCircuitsOnShortSlices(t *testing.T) {
	// The len < 2 path returns the input untouched, which is both the common
	// case and the one that allocates nothing.
	for _, in := range [][]Attr{nil, {String("k", "v")}} {
		if got := sortedAttrs(in); len(got) != len(in) {
			t.Errorf("sortedAttrs(%v) = %v", in, got)
		}
	}
}
