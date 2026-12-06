// SPDX-License-Identifier: BSD-3-Clause

package otlp

import "math"

// Protobuf wire types, from the encoding specification.
const (
	wtVarint  = 0 // int32, int64, uint64, bool, enum
	wtFixed64 = 1 // fixed64, sfixed64, double
	wtLen     = 2 // string, bytes, embedded messages
)

// pb is a protobuf message being written.
//
// It is a writer and nothing more: no schemas, no descriptors, no reflection,
// and it cannot read. That is what lets this package have no dependencies —
// OTLP needs a dozen message shapes, and writing them costs less than a code
// generator and its runtime.
type pb struct{ b []byte }

// varint appends a bare varint with no tag, used for tags themselves.
func (p *pb) varint(v uint64) {
	for v >= 0x80 {
		p.b = append(p.b, byte(v)|0x80)
		v >>= 7
	}
	p.b = append(p.b, byte(v))
}

// tag appends a field tag: the field number shifted left three, or'd with the
// wire type.
func (p *pb) tag(field, wt uint64) { p.varint(field<<3 | wt) }

// bytesField appends a length-delimited field, even when empty.
func (p *pb) bytesField(field uint64, v []byte) {
	p.tag(field, wtLen)
	p.varint(uint64(len(v)))
	p.b = append(p.b, v...)
}

// str appends a string field, omitting it when empty as proto3 omits a default.
func (p *pb) str(field uint64, s string) {
	if s == "" {
		return
	}
	p.tag(field, wtLen)
	p.varint(uint64(len(s)))
	p.b = append(p.b, s...)
}

// uintField appends a varint field, omitting it when zero.
//
// Take care with values whose zero is meaningful: a bool that is genuinely
// false must go through tag and varint directly, or it arrives as no value at
// all rather than as false.
func (p *pb) uintField(field, v uint64) {
	if v == 0 {
		return
	}
	p.tag(field, wtVarint)
	p.varint(v)
}

// fixed64 appends a 64-bit little-endian field, always, including zero: OTLP
// timestamps are fixed64 and a zero one means "unset", not "absent".
func (p *pb) fixed64(field, v uint64) {
	p.tag(field, wtFixed64)
	p.b = append(p.b,
		byte(v), byte(v>>8), byte(v>>16), byte(v>>24),
		byte(v>>32), byte(v>>40), byte(v>>48), byte(v>>56))
}

// double appends a double field: the IEEE-754 bits as a fixed64.
func (p *pb) double(field uint64, v float64) { p.fixed64(field, math.Float64bits(v)) }

// msg appends an embedded message, length-prefixed.
//
// It takes a closure because a length-delimited field cannot be streamed: the
// length is known only once the inner message is complete.
func (p *pb) msg(field uint64, f func(*pb)) {
	var inner pb
	f(&inner)
	p.bytesField(field, inner.b)
}

// Field numbers of common.v1.KeyValue and common.v1.AnyValue.
const (
	fKVKey     = 1
	fKVValue   = 2
	fAnyString = 1
	fAnyBool   = 2
	fAnyInt    = 3
	fAnyDouble = 4
	fResAttrs  = 1 // Resource.attributes
	fScopeName = 1 // InstrumentationScope.name
	fScopeVers = 2 // InstrumentationScope.version
)

// keyValue appends one attribute as a common.v1.KeyValue.
func (p *pb) keyValue(field uint64, a Attr) {
	p.msg(field, func(kv *pb) {
		kv.str(fKVKey, a.Key)
		kv.msg(fKVValue, func(av *pb) {
			switch a.Kind {
			case KindString:
				av.str(fAnyString, a.Str)
			case KindBool:
				// Written unconditionally: false IS the proto3 default, so the
				// omit-when-zero helper would send an empty value, and the
				// attribute would read as missing rather than as false.
				av.tag(fAnyBool, wtVarint)
				var n uint64
				if a.Bool {
					n = 1
				}
				av.varint(n)
			case KindInt:
				av.tag(fAnyInt, wtVarint)
				av.varint(uint64(a.Int))
			case KindFloat:
				av.double(fAnyDouble, a.Float)
			}
		})
	})
}

// scope appends an InstrumentationScope, omitted entirely when unnamed.
func (p *pb) scope(field uint64, name, version string) {
	if name == "" && version == "" {
		return
	}
	p.msg(field, func(sc *pb) {
		sc.str(fScopeName, name)
		sc.str(fScopeVers, version)
	})
}

// resource appends a Resource, omitted entirely when it carries no attributes.
func (p *pb) resource(field uint64, attrs []Attr) {
	if len(attrs) == 0 {
		return
	}
	p.msg(field, func(res *pb) {
		for _, a := range attrs {
			res.keyValue(fResAttrs, a)
		}
	})
}
