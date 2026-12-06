// SPDX-License-Identifier: BSD-3-Clause

package otlp_test

import (
	"bytes"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"time"

	"github.com/org-runink/runi/otlp"
)

// A service reports a gauge, a counter and an error to a collector.
//
// The package encodes; the caller sends. Posting is three lines of net/http,
// and keeping it out of the package keeps net/http out of binaries that do not
// already have it — which is worth about 1.6 MB.
func Example() {
	var got struct {
		path string
		size int
	}
	collector := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		got.path, got.size = r.URL.Path, len(b)
		w.WriteHeader(http.StatusOK)
	}))
	defer collector.Close()

	send := func(url string, body []byte) {
		resp, err := http.Post(url, otlp.ContentType, bytes.NewReader(body))
		if err != nil {
			fmt.Println("post:", err)
			return
		}
		defer resp.Body.Close()
		_, _ = io.Copy(io.Discard, resp.Body)
		if resp.StatusCode/100 != 2 {
			fmt.Println("collector answered", resp.Status)
		}
	}

	m := &otlp.Metrics{
		Resource: []otlp.Attr{otlp.String("service.name", "ingest")},
		Start:    time.Unix(1700000000, 0),
		Time:     time.Unix(1700000060, 0),
	}
	m.Add("queue_depth", "1", "items waiting", otlp.Gauge, 7, otlp.String("queue", "events"))
	m.Add("bytes_total", "By", "bytes written", otlp.Counter, 4096)
	send(otlp.MetricsURL(collector.URL), m.Encode())
	fmt.Println("metrics went to", got.path)

	l := &otlp.Logs{
		Resource:  []otlp.Attr{otlp.String("service.name", "ingest")},
		ScopeName: "ingest",
	}
	l.Add(otlp.SeverityError, "batch rejected",
		otlp.String("reason", "schema"),
		otlp.Int("records", 120),
		otlp.Bool("retryable", false),
	)
	send(otlp.LogsURL(collector.URL), l.Encode())
	fmt.Println("logs went to", got.path)
	fmt.Println("the batch was not empty:", got.size > 0)

	// Output:
	// metrics went to /v1/metrics
	// logs went to /v1/logs
	// the batch was not empty: true
}

// An endpoint without a path gets the signal's path and the OTLP/HTTP default
// port. One that already names a path is used exactly as configured, so a
// collector behind a reverse proxy is addressed correctly.
func ExampleLogsURL() {
	fmt.Println(otlp.LogsURL("http://collector:4318"))
	fmt.Println(otlp.LogsURL("http://collector"))
	fmt.Println(otlp.MetricsURL("http://collector:4318"))
	fmt.Println(otlp.LogsURL("https://gateway.example/otel/ingest"))

	// Output:
	// http://collector:4318/v1/logs
	// http://collector:4318/v1/logs
	// http://collector:4318/v1/metrics
	// https://gateway.example/otel/ingest
}

// Non-finite values are dropped rather than exported: one NaN poisons every
// aggregate a collector computes from the series.
func ExampleMetrics_Add() {
	m := &otlp.Metrics{Time: time.Unix(1700000000, 0)}
	m.Add("latency_ms", "ms", "request latency", otlp.Gauge, 12.5, otlp.String("route", "/v1"))
	m.Add("latency_ms", "ms", "request latency", otlp.Gauge, 31.0, otlp.String("route", "/v2"))
	m.Add("latency_ms", "ms", "request latency", otlp.Gauge, nan())

	fmt.Println("metrics:", len(m.Metrics))
	fmt.Println("points: ", len(m.Metrics[0].Points))

	// Output:
	// metrics: 1
	// points:  2
}

func nan() float64 {
	zero := 0.0
	return zero / zero
}
