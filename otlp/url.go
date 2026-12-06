// SPDX-License-Identifier: BSD-3-Clause

package otlp

import "strings"

// The OTLP/HTTP default port and the paths a collector listens on.
const (
	defaultPort = "4318"
	logsPath    = "/v1/logs"
	metricsPath = "/v1/metrics"
)

// ContentType is the media type of an encoded batch, and the value to send in
// the Content-Type header. OTLP/HTTP's protobuf encoding is what a collector
// accepts by default.
const ContentType = "application/x-protobuf"

// LogsURL returns the URL to post an encoded [Logs] batch to.
//
// A bare host gets the OTLP/HTTP default port and the logs path. An endpoint
// that already names a path is returned unchanged, so a collector behind a
// reverse proxy at /otel/ingest is addressed by configuring exactly that.
func LogsURL(endpoint string) string { return url(endpoint, logsPath) }

// MetricsURL returns the URL to post an encoded [Metrics] batch to, following
// the same rules as [LogsURL].
func MetricsURL(endpoint string) string { return url(endpoint, metricsPath) }

// url appends path to a bare endpoint and leaves one that already names a path
// alone.
func url(endpoint, path string) string {
	e := strings.TrimRight(endpoint, "/")
	rest := e
	if i := strings.Index(rest, "://"); i >= 0 {
		rest = rest[i+3:]
	}
	if strings.Contains(rest, "/") {
		return e // configured whole, including its path
	}
	if !hasPort(rest) {
		e += ":" + defaultPort
	}
	return e + path
}

// hasPort reports whether a host:port authority carries a port, allowing for a
// bracketed IPv6 literal, where the colons inside the brackets are not one.
func hasPort(authority string) bool {
	if i := strings.LastIndex(authority, "]"); i >= 0 {
		return strings.Contains(authority[i:], ":")
	}
	return strings.Contains(authority, ":")
}
