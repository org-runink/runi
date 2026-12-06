// SPDX-License-Identifier: BSD-3-Clause

package otlp

import "time"

// Field numbers from opentelemetry/proto/logs/v1/logs.proto and the logs
// service request. These are wire contract.
const (
	fReqResourceLogs = 1  // ExportLogsServiceRequest.resource_logs
	fRLResource      = 1  // ResourceLogs.resource
	fRLScopeLogs     = 2  // ResourceLogs.scope_logs
	fSLScope         = 1  // ScopeLogs.scope
	fSLLogRecords    = 2  // ScopeLogs.log_records
	fLRTime          = 1  // LogRecord.time_unix_nano
	fLRSeverityNum   = 2  // LogRecord.severity_number
	fLRSeverityText  = 3  // LogRecord.severity_text
	fLRBody          = 5  // LogRecord.body
	fLRAttributes    = 6  // LogRecord.attributes
	fLRTraceID       = 9  // LogRecord.trace_id
	fLRSpanID        = 10 // LogRecord.span_id
	fLRObservedTime  = 11 // LogRecord.observed_time_unix_nano
)

// Severity is an OTLP SeverityNumber.
//
// The gaps are the specification's, which reserves room for DEBUG2..4 and the
// like. Renumbering these to a tidy 1..6 would be silently wrong: a collector
// would file every error under debug.
type Severity int32

// The severities this package names. Any value the specification allows may be
// used; these are the six with conventional meanings.
const (
	SeverityTrace Severity = 1
	SeverityDebug Severity = 5
	SeverityInfo  Severity = 9
	SeverityWarn  Severity = 13
	SeverityError Severity = 17
	SeverityFatal Severity = 21
)

// String returns the conventional severity text, or the empty string for a
// value this package does not name.
func (s Severity) String() string {
	switch s {
	case SeverityTrace:
		return "TRACE"
	case SeverityDebug:
		return "DEBUG"
	case SeverityInfo:
		return "INFO"
	case SeverityWarn:
		return "WARN"
	case SeverityError:
		return "ERROR"
	case SeverityFatal:
		return "FATAL"
	}
	return ""
}

// Record is one log record: an event, with when it happened and what it was
// about.
type Record struct {
	// Time is when the event happened. A zero Time is encoded as zero, which a
	// collector reads as "unset" and replaces with its own receive time.
	Time time.Time
	// Severity is the record's SeverityNumber. Its text is derived.
	Severity Severity
	// Body is the human-readable message.
	Body string
	// Attrs are the record's attributes, kept in the order given.
	Attrs []Attr
	// TraceID is 16 bytes, or nil. Set it to join this record to a trace.
	TraceID []byte
	// SpanID is 8 bytes, or nil.
	SpanID []byte
}

// Logs is a batch of records sharing one resource and scope.
type Logs struct {
	// Resource describes what produced the records: service.name, host.name
	// and so on. Omitted from the encoding when empty.
	Resource []Attr
	// ScopeName and ScopeVersion name the instrumentation that emitted them.
	ScopeName    string
	ScopeVersion string
	// Records is the batch.
	Records []Record
}

// Append adds a record to the batch and returns the batch, so calls chain.
func (l *Logs) Append(r Record) *Logs {
	l.Records = append(l.Records, r)
	return l
}

// Add appends a record with the given severity, body and attributes, timed now.
func (l *Logs) Add(sev Severity, body string, attrs ...Attr) *Logs {
	return l.Append(Record{Time: time.Now(), Severity: sev, Body: body, Attrs: attrs})
}

// unixNano is t in nanoseconds since the Unix epoch, or 0 for the zero time.
//
// time.Time.UnixNano is documented as undefined for times far from 1970, and
// the zero Time is one of those: it would yield a large negative number, which
// as an unsigned timestamp is a date in the far future.
func unixNano(t time.Time) uint64 {
	if t.IsZero() {
		return 0
	}
	return uint64(t.UnixNano())
}

// Encode returns the batch as an ExportLogsServiceRequest, the body of a POST
// to a collector's /v1/logs.
func (l *Logs) Encode() []byte {
	var req pb
	req.msg(fReqResourceLogs, func(rl *pb) {
		rl.resource(fRLResource, l.Resource)
		rl.msg(fRLScopeLogs, func(sl *pb) {
			sl.scope(fSLScope, l.ScopeName, l.ScopeVersion)
			for _, r := range l.Records {
				sl.msg(fSLLogRecords, func(lr *pb) {
					ts := unixNano(r.Time)
					lr.fixed64(fLRTime, ts)
					lr.fixed64(fLRObservedTime, ts)
					lr.uintField(fLRSeverityNum, uint64(r.Severity))
					lr.str(fLRSeverityText, r.Severity.String())
					lr.msg(fLRBody, func(av *pb) { av.str(fAnyString, r.Body) })
					// Not sorted: see the package documentation.
					for _, a := range r.Attrs {
						lr.keyValue(fLRAttributes, a)
					}
					if len(r.TraceID) > 0 {
						lr.bytesField(fLRTraceID, r.TraceID)
					}
					if len(r.SpanID) > 0 {
						lr.bytesField(fLRSpanID, r.SpanID)
					}
				})
			}
		})
	})
	return req.b
}
