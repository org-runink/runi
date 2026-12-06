// SPDX-License-Identifier: BSD-3-Clause

package otlp

import (
	"encoding/binary"
	"math"
	"testing"
)

// A minimal protobuf reader, for tests.
//
// Every encoder test asserts through this rather than against a byte string,
// so a test fails when a collector would read the wrong thing, not merely when
// a field order changes. A byte-for-byte golden does the opposite: it passes a
// reordering that breaks nothing and fails one that does.

type field struct {
	num  uint64
	wire uint64
	val  []byte
}

// fields decodes every field of a message.
func fields(t *testing.T, b []byte) []field {
	t.Helper()
	var out []field
	for len(b) > 0 {
		tag, n := uvarint(t, b)
		b = b[n:]
		f := field{num: tag >> 3, wire: tag & 7}
		switch f.wire {
		case wtVarint:
			v, n := uvarint(t, b)
			b = b[n:]
			f.val = binary.LittleEndian.AppendUint64(nil, v)
		case wtFixed64:
			if len(b) < 8 {
				t.Fatalf("truncated fixed64 in field %d", f.num)
			}
			f.val, b = b[:8], b[8:]
		case wtLen:
			l, n := uvarint(t, b)
			b = b[n:]
			if uint64(len(b)) < l {
				t.Fatalf("truncated length-delimited field %d", f.num)
			}
			f.val, b = b[:l], b[l:]
		default:
			t.Fatalf("unexpected wire type %d in field %d", f.wire, f.num)
		}
		out = append(out, f)
	}
	return out
}

func uvarint(t *testing.T, b []byte) (uint64, int) {
	t.Helper()
	v, n := binary.Uvarint(b)
	if n <= 0 {
		t.Fatalf("bad varint")
	}
	return v, n
}

// only returns the single occurrence of a field, failing if there is not
// exactly one.
func only(t *testing.T, b []byte, num uint64) []byte {
	t.Helper()
	got := all(t, b, num)
	if len(got) != 1 {
		t.Fatalf("want exactly one field %d, got %d", num, len(got))
	}
	return got[0]
}

// all returns every occurrence of a field, in order.
func all(t *testing.T, b []byte, num uint64) [][]byte {
	t.Helper()
	var out [][]byte
	for _, f := range fields(t, b) {
		if f.num == num {
			out = append(out, f.val)
		}
	}
	return out
}

// has reports whether a field is present at all.
func has(t *testing.T, b []byte, num uint64) bool {
	t.Helper()
	return len(all(t, b, num)) > 0
}

func u64(t *testing.T, b []byte) uint64 {
	t.Helper()
	if len(b) != 8 {
		t.Fatalf("want 8 bytes, got %d", len(b))
	}
	return binary.LittleEndian.Uint64(b)
}

func f64(t *testing.T, b []byte) float64 {
	t.Helper()
	return math.Float64frombits(u64(t, b))
}

func str(t *testing.T, b []byte) string {
	t.Helper()
	return string(b)
}
