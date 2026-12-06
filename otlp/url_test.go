// SPDX-License-Identifier: BSD-3-Clause

package otlp

import "testing"

func TestURLsAppendAPathOnlyWhenTheEndpointHasNone(t *testing.T) {
	for _, c := range []struct{ in, logs, metrics string }{
		{"http://h:4318", "http://h:4318/v1/logs", "http://h:4318/v1/metrics"},
		{"http://h:4318/", "http://h:4318/v1/logs", "http://h:4318/v1/metrics"},
		// A bare host gets the OTLP/HTTP default port.
		{"http://h", "http://h:4318/v1/logs", "http://h:4318/v1/metrics"},
		// Configured whole, including a path: left exactly as given, or a
		// collector behind a proxy would be addressed at /otel/ingest/v1/logs.
		{"http://h/otel/ingest", "http://h/otel/ingest", "http://h/otel/ingest"},
		{"https://h:4318", "https://h:4318/v1/logs", "https://h:4318/v1/metrics"},
		// A bracketed IPv6 literal: the colons inside it are not a port.
		{"http://[::1]", "http://[::1]:4318/v1/logs", "http://[::1]:4318/v1/metrics"},
		{"http://[::1]:9", "http://[::1]:9/v1/logs", "http://[::1]:9/v1/metrics"},
		// No scheme at all: still gets a port and a path, so a bare host:port
		// from a config file works.
		{"collector:4318", "collector:4318/v1/logs", "collector:4318/v1/metrics"},
	} {
		if got := LogsURL(c.in); got != c.logs {
			t.Errorf("LogsURL(%q) = %q, want %q", c.in, got, c.logs)
		}
		if got := MetricsURL(c.in); got != c.metrics {
			t.Errorf("MetricsURL(%q) = %q, want %q", c.in, got, c.metrics)
		}
	}
}
