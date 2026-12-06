// SPDX-License-Identifier: BSD-3-Clause

package otlp

import (
	"bytes"
	"testing"
	"time"
)

var when = time.Unix(1700000000, 0).UTC()

func sampleLogs() *Logs {
	return &Logs{
		Resource:     []Attr{String("service.name", "riverd")},
		ScopeName:    "river",
		ScopeVersion: "0.1.0",
		Records: []Record{{
			Time:     when,
			Severity: SeverityError,
			Body:     "install failed",
			Attrs:    []Attr{String("step", "sudoers"), Int("attempt", 3), Bool("retryable", false)},
		}},
	}
}

// scopeLogs unwraps the request down to the ScopeLogs message.
func scopeLogs(t *testing.T, enc []byte) []byte {
	t.Helper()
	return only(t, only(t, enc, fReqResourceLogs), fRLScopeLogs)
}

func TestLogsNestingIsWhereACollectorLooks(t *testing.T) {
	enc := sampleLogs().Encode()
	rl := only(t, enc, fReqResourceLogs)

	res := only(t, rl, fRLResource)
	kv := only(t, res, fResAttrs)
	if got := str(t, only(t, kv, fKVKey)); got != "service.name" {
		t.Errorf("resource key = %q", got)
	}
	if got := str(t, only(t, only(t, kv, fKVValue), fAnyString)); got != "riverd" {
		t.Errorf("resource value = %q", got)
	}

	sl := only(t, rl, fRLScopeLogs)
	sc := only(t, sl, fSLScope)
	if got := str(t, only(t, sc, fScopeName)); got != "river" {
		t.Errorf("scope name = %q", got)
	}
	if got := str(t, only(t, sc, fScopeVers)); got != "0.1.0" {
		t.Errorf("scope version = %q", got)
	}

	lr := only(t, sl, fSLLogRecords)
	if got := str(t, only(t, only(t, lr, fLRBody), fAnyString)); got != "install failed" {
		t.Errorf("body = %q", got)
	}
	if got := str(t, only(t, lr, fLRSeverityText)); got != "ERROR" {
		t.Errorf("severity text = %q", got)
	}
	if got := u64(t, only(t, lr, fLRSeverityNum)); got != uint64(SeverityError) {
		t.Errorf("severity number = %d", got)
	}
	if got := u64(t, only(t, lr, fLRTime)); got != uint64(when.UnixNano()) {
		t.Errorf("time = %d", got)
	}
	if got := u64(t, only(t, lr, fLRObservedTime)); got != uint64(when.UnixNano()) {
		t.Errorf("observed time = %d", got)
	}
}

func TestFalseBoolAndZeroIntStillReachTheWire(t *testing.T) {
	// The bug this guards: encoding these through the omit-when-zero helper
	// sends an attribute whose value message is EMPTY, so "retryable=false"
	// arrives as "retryable=<nothing>" and reads as missing, not as false.
	l := &Logs{Records: []Record{{
		Time:     when,
		Severity: SeverityInfo,
		Attrs:    []Attr{Bool("retryable", false), Int("count", 0), Float("ratio", 0)},
	}}}
	lr := only(t, scopeLogs(t, l.Encode()), fSLLogRecords)
	attrs := all(t, lr, fLRAttributes)
	if len(attrs) != 3 {
		t.Fatalf("want 3 attributes, got %d", len(attrs))
	}
	for i, want := range []uint64{fAnyBool, fAnyInt, fAnyDouble} {
		v := only(t, attrs[i], fKVValue)
		if len(v) == 0 {
			t.Fatalf("attribute %d encoded an empty value", i)
		}
		if !has(t, v, want) {
			t.Errorf("attribute %d: want field %d, got %+v", i, want, fields(t, v))
		}
	}
}

func TestBothBooleanValuesEncodeDistinctly(t *testing.T) {
	// false is covered above as the proto3-default trap. true needs its own
	// check: if both encoded the same, every boolean attribute would read as
	// false and nothing else in the suite would notice.
	for _, want := range []bool{true, false} {
		l := &Logs{Records: []Record{{Time: when, Attrs: []Attr{Bool("flag", want)}}}}
		lr := only(t, scopeLogs(t, l.Encode()), fSLLogRecords)
		v := only(t, only(t, lr, fLRAttributes), fKVValue)
		got := u64(t, only(t, v, fAnyBool)) == 1
		if got != want {
			t.Errorf("Bool(%v) decoded as %v", want, got)
		}
	}
}

func TestLogAttributesKeepTheOrderTheyWereWritten(t *testing.T) {
	// Unlike metrics: a record is one event, not a series key, so the author's
	// order is information and sorting would destroy it.
	l := &Logs{Records: []Record{{
		Time:  when,
		Attrs: []Attr{String("zebra", "1"), String("alpha", "2")},
	}}}
	lr := only(t, scopeLogs(t, l.Encode()), fSLLogRecords)
	attrs := all(t, lr, fLRAttributes)
	if got := str(t, only(t, attrs[0], fKVKey)); got != "zebra" {
		t.Errorf("first attribute = %q, want the one written first", got)
	}
}

func TestTraceAndSpanIDsAreCarriedWhenSetAndAbsentOtherwise(t *testing.T) {
	lr := only(t, scopeLogs(t, sampleLogs().Encode()), fSLLogRecords)
	if has(t, lr, fLRTraceID) || has(t, lr, fLRSpanID) {
		t.Error("no trace or span id should be written when none is set")
	}

	l := &Logs{Records: []Record{{
		Time:    when,
		TraceID: bytes.Repeat([]byte{7}, 16),
		SpanID:  bytes.Repeat([]byte{9}, 8),
	}}}
	lr = only(t, scopeLogs(t, l.Encode()), fSLLogRecords)
	if got := only(t, lr, fLRTraceID); !bytes.Equal(got, bytes.Repeat([]byte{7}, 16)) {
		t.Errorf("trace id = %x", got)
	}
	if got := only(t, lr, fLRSpanID); !bytes.Equal(got, bytes.Repeat([]byte{9}, 8)) {
		t.Errorf("span id = %x", got)
	}
}

func TestAZeroTimeEncodesAsUnsetRatherThanTheFarFuture(t *testing.T) {
	// time.Time's zero value has an UnixNano far outside the documented range;
	// taken unsigned it would be a date thousands of years hence, and a
	// collector would file the record there.
	l := &Logs{Records: []Record{{Severity: SeverityInfo, Body: "x"}}}
	lr := only(t, scopeLogs(t, l.Encode()), fSLLogRecords)
	if got := u64(t, only(t, lr, fLRTime)); got != 0 {
		t.Errorf("zero time encoded as %d, want 0 (unset)", got)
	}
}

func TestAnEmptyBatchHasNoResourceOrScopeBlock(t *testing.T) {
	enc := (&Logs{}).Encode()
	rl := only(t, enc, fReqResourceLogs)
	if has(t, rl, fRLResource) {
		t.Error("no resource block should be written when there are no resource attributes")
	}
	if sl := only(t, rl, fRLScopeLogs); len(fields(t, sl)) != 0 {
		t.Errorf("want an empty ScopeLogs, got %+v", fields(t, sl))
	}
}

func TestSeverityNumbersAreTheSpecValues(t *testing.T) {
	// Renumbering to a tidy 1..6 would file every error under debug.
	for _, c := range []struct {
		s    Severity
		n    int32
		text string
	}{
		{SeverityTrace, 1, "TRACE"},
		{SeverityDebug, 5, "DEBUG"},
		{SeverityInfo, 9, "INFO"},
		{SeverityWarn, 13, "WARN"},
		{SeverityError, 17, "ERROR"},
		{SeverityFatal, 21, "FATAL"},
	} {
		if int32(c.s) != c.n {
			t.Errorf("%s = %d, want %d", c.text, c.s, c.n)
		}
		if c.s.String() != c.text {
			t.Errorf("Severity(%d).String() = %q, want %q", c.s, c.s.String(), c.text)
		}
	}
	if got := Severity(2).String(); got != "" {
		t.Errorf("an unnamed severity should have no text, got %q", got)
	}
}

func TestAnUnnamedSeverityWritesNoText(t *testing.T) {
	l := &Logs{Records: []Record{{Time: when, Severity: Severity(2)}}}
	lr := only(t, scopeLogs(t, l.Encode()), fSLLogRecords)
	if has(t, lr, fLRSeverityText) {
		t.Error("an unnamed severity should write no severity_text")
	}
	if got := u64(t, only(t, lr, fLRSeverityNum)); got != 2 {
		t.Errorf("severity number = %d, want 2", got)
	}
}

func TestAddAndAppendBuildTheBatch(t *testing.T) {
	l := &Logs{}
	l.Add(SeverityWarn, "first", String("k", "v")).Add(SeverityInfo, "second")
	l.Append(Record{Time: when, Severity: SeverityTrace, Body: "third"})
	if len(l.Records) != 3 {
		t.Fatalf("want 3 records, got %d", len(l.Records))
	}
	if l.Records[0].Body != "first" || l.Records[2].Body != "third" {
		t.Errorf("records out of order: %+v", l.Records)
	}
	if l.Records[0].Time.IsZero() {
		t.Error("Add should timestamp the record")
	}
}
