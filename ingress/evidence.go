// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"errors"
	"fmt"
	"net/netip"
	"strconv"
	"strings"
)

// Precision is how precise the proxy's receive time is. Anything coarser than
// PrecisionMicros means the finer headers were missing and precision was lost;
// the record says so.
type Precision int

const (
	// PrecisionNone: no proxy time was believed.
	PrecisionNone Precision = iota
	// PrecisionSeconds: whole seconds (X-Received-At only).
	PrecisionSeconds
	// PrecisionMillis: milliseconds (X-Received-At-Ms).
	PrecisionMillis
	// PrecisionMicros: microseconds (X-Received-At-Us).
	PrecisionMicros
)

// Code is "-", "s", "ms" or "us".
func (p Precision) Code() string {
	switch p {
	case PrecisionSeconds:
		return "s"
	case PrecisionMillis:
		return "ms"
	case PrecisionMicros:
		return "us"
	}
	return "-"
}

func precisionFromCode(s string) (Precision, bool) {
	for _, p := range []Precision{PrecisionNone, PrecisionSeconds, PrecisionMillis, PrecisionMicros} {
		if p.Code() == s {
			return p, true
		}
	}
	return 0, false
}

// TLS is what the proxy reported about the TLS handshake. Each field is empty
// when the proxy sent nothing (plain HTTP) for it.
type TLS struct {
	Protocol         string
	Cipher           string
	CipherlistSHA256 string // digest of the client's offered cipher list, lowercase hex
	ExtensionsSHA256 string // digest of the client's offered extension list, lowercase hex
}

// Evidence is one piece of evidence about one connection.
type Evidence struct {
	// ClientIP and ClientPort: the proxy-reported client when Trusted,
	// otherwise the TCP peer. The source port is what is needed behind
	// carrier-grade NAT.
	ClientIP   netip.Addr
	ClientPort uint16
	// PeerIP and PeerPort: the TCP peer that actually connected (the proxy,
	// or an attacker).
	PeerIP   netip.Addr
	PeerPort uint16
	// ReceivedAtUS is the proxy's receive time in microseconds since the
	// epoch at the best precision available; TimePrecision says how precise
	// it really is. It is meaningful only when TimePrecision is not
	// PrecisionNone.
	ReceivedAtUS  uint64
	TimePrecision Precision
	// LocalReceivedAtUS is this service's own clock, microseconds since the
	// epoch, so clock skew is visible.
	LocalReceivedAtUS uint64
	// TLS facts, only from a trusted proxy, and OfferID of them when all four
	// are present.
	TLS     TLS
	OfferID string
	// Trusted reports whether the client and facts came from a trusted proxy.
	// Reason is a stable machine-readable explanation; see Resolve.
	Trusted bool
	Reason  string
}

// SkewUS is the local receive time minus the proxy's, in microseconds:
// positive when this service's clock is ahead. ok is false when no proxy time
// was believed.
func (e Evidence) SkewUS() (skew int64, ok bool) {
	if e.TimePrecision == PrecisionNone {
		return 0, false
	}
	l, p := e.LocalReceivedAtUS, e.ReceivedAtUS
	if l >= p {
		if d := l - p; d <= 1<<63-1 {
			return int64(d), true
		}
		return 1<<63 - 1, true
	}
	if d := p - l; d <= 1<<63 {
		return -int64(d), true
	}
	return -1 << 63, true
}

func dash(s string) string {
	if s == "" {
		return "-"
	}
	return s
}

// Encode is the canonical text the chain seals: key=value lines in a fixed
// order, "v=1" first, "-" for an absent value. The Rust crate of the same
// name produces the same bytes.
func (e Evidence) Encode() string {
	at := "-"
	if e.TimePrecision != PrecisionNone {
		at = strconv.FormatUint(e.ReceivedAtUS, 10)
	}
	var b strings.Builder
	line := func(k, v string) { b.WriteString(k + "=" + v + "\n") }
	line("v", "1")
	line("client_ip", e.ClientIP.String())
	line("client_port", strconv.Itoa(int(e.ClientPort)))
	line("peer_ip", e.PeerIP.String())
	line("peer_port", strconv.Itoa(int(e.PeerPort)))
	line("received_at_us", at)
	line("time_precision", e.TimePrecision.Code())
	line("local_received_at_us", strconv.FormatUint(e.LocalReceivedAtUS, 10))
	line("tls_protocol", dash(e.TLS.Protocol))
	line("tls_cipher", dash(e.TLS.Cipher))
	line("tls_cipherlist_sha256", dash(e.TLS.CipherlistSHA256))
	line("tls_extensions_sha256", dash(e.TLS.ExtensionsSHA256))
	line("offer_id", dash(e.OfferID))
	line("trusted", strconv.FormatBool(e.Trusted))
	line("reason", e.Reason)
	return b.String()
}

// Errors from DecodeEvidence.
var (
	// ErrFormat: the text is not the canonical encoding.
	ErrFormat = errors.New("ingress: evidence is not the canonical encoding")
	// ErrVersion: an encoding version this package does not read.
	ErrVersion = errors.New("ingress: unsupported evidence encoding version")
)

// DecodeEvidence parses Encode's output strictly: same keys, same order,
// nothing else.
func DecodeEvidence(text string) (Evidence, error) {
	body, ok := strings.CutSuffix(text, "\n")
	if !ok {
		return Evidence{}, ErrFormat
	}
	lines := strings.Split(body, "\n")
	pos := 0
	var bad bool
	next := func(key string) string {
		if pos >= len(lines) {
			bad = true
			return ""
		}
		v, ok := strings.CutPrefix(lines[pos], key+"=")
		pos++
		if !ok {
			bad = true
		}
		return v
	}
	if v := next("v"); !bad && v != "1" {
		return Evidence{}, ErrVersion
	}
	ip := func(s string) netip.Addr {
		a, err := netip.ParseAddr(s)
		if err != nil || a.Zone() != "" {
			bad = true
		}
		return a
	}
	port := func(s string) uint16 {
		n, err := strconv.ParseUint(s, 10, 16)
		if err != nil {
			bad = true
		}
		return uint16(n)
	}
	num := func(s string) uint64 {
		n, err := strconv.ParseUint(s, 10, 64)
		if err != nil {
			bad = true
		}
		return n
	}
	undash := func(s string) string {
		if s == "-" {
			return ""
		}
		return s
	}
	var e Evidence
	e.ClientIP = ip(next("client_ip"))
	e.ClientPort = port(next("client_port"))
	e.PeerIP = ip(next("peer_ip"))
	e.PeerPort = port(next("peer_port"))
	at := next("received_at_us")
	if at != "-" {
		e.ReceivedAtUS = num(at)
	}
	var okp bool
	e.TimePrecision, okp = precisionFromCode(next("time_precision"))
	if !okp || (at != "-") != (e.TimePrecision != PrecisionNone) {
		bad = true
	}
	e.LocalReceivedAtUS = num(next("local_received_at_us"))
	e.TLS.Protocol = undash(next("tls_protocol"))
	e.TLS.Cipher = undash(next("tls_cipher"))
	e.TLS.CipherlistSHA256 = undash(next("tls_cipherlist_sha256"))
	e.TLS.ExtensionsSHA256 = undash(next("tls_extensions_sha256"))
	e.OfferID = undash(next("offer_id"))
	switch next("trusted") {
	case "true":
		e.Trusted = true
	case "false":
	default:
		bad = true
	}
	e.Reason = next("reason")
	if bad || pos != len(lines) {
		return Evidence{}, fmt.Errorf("%w", ErrFormat)
	}
	return e, nil
}
