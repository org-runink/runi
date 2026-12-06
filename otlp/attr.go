// SPDX-License-Identifier: BSD-3-Clause

package otlp

// AttrKind says which field of an [Attr] holds its value.
type AttrKind uint8

// The kinds an attribute value may take. OTLP's AnyValue also has array and
// map forms; neither is produced here, because neither has a use in a log
// record or a metric attribute that a flat key does not serve better.
const (
	KindString AttrKind = iota
	KindInt
	KindFloat
	KindBool
)

// Attr is one key/value attribute of a record, a data point or a resource.
//
// It is a flat struct rather than an interface so that building one allocates
// nothing and a batch of them is one contiguous slice. The field named by Kind
// is the one that carries the value; the others are zero.
type Attr struct {
	// Key is the attribute name. OpenTelemetry's semantic conventions
	// (service.name, host.name, and so on) are worth following where one fits.
	Key string
	// Kind selects which of the value fields below is in use.
	Kind AttrKind
	// Str holds the value when Kind is [KindString].
	Str string
	// Int holds the value when Kind is [KindInt].
	Int int64
	// Float holds the value when Kind is [KindFloat].
	Float float64
	// Bool holds the value when Kind is [KindBool].
	Bool bool
}

// String returns a string-valued attribute.
func String(key, v string) Attr { return Attr{Key: key, Kind: KindString, Str: v} }

// Int returns an integer-valued attribute.
func Int(key string, v int64) Attr { return Attr{Key: key, Kind: KindInt, Int: v} }

// Float returns a float-valued attribute.
func Float(key string, v float64) Attr { return Attr{Key: key, Kind: KindFloat, Float: v} }

// Bool returns a boolean-valued attribute.
func Bool(key string, v bool) Attr { return Attr{Key: key, Kind: KindBool, Bool: v} }
