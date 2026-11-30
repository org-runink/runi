// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"fmt"
	"math/bits"
	"net/netip"
	"strconv"
	"strings"
)

// HTTPHeader is one request header.
type HTTPHeader struct{ Name, Value string }

const (
	hXFF      = "x-forwarded-for"
	hXFP      = "x-forwarded-port"
	hRA       = "x-received-at"
	hRAMs     = "x-received-at-ms"
	hRAUs     = "x-received-at-us"
	hTLSProto = "x-tls-protocol"
	hTLSCiph  = "x-tls-cipher"
	hTLSCL    = "x-tls-cipherlist-sha256"
	hTLSExt   = "x-tls-extensions-sha256"
)

var forwardedNames = [9]string{hXFF, hXFP, hRA, hRAMs, hRAUs, hTLSProto, hTLSCiph, hTLSCL, hTLSExt}

// TrustedProxies is a set of CIDR ranges (IPv4 and IPv6) whose members are
// trusted proxies. The zero value trusts nobody.
type TrustedProxies struct{ prefixes []netip.Prefix }

// ParseTrustedProxies parses a comma-separated list of "address" or
// "address/prefix". An empty string is the empty set. Host bits in a prefix
// are ignored. An IPv4-mapped IPv6 peer matches IPv4 entries.
func ParseTrustedProxies(list string) (*TrustedProxies, error) {
	t := &TrustedProxies{}
	if strings.TrimSpace(list) == "" {
		return t, nil
	}
	for _, raw := range strings.Split(list, ",") {
		e := strings.TrimSpace(raw)
		if e == "" {
			return nil, fmt.Errorf("ingress: trusted proxies: empty entry")
		}
		var p netip.Prefix
		var err error
		if strings.Contains(e, "/") {
			p, err = netip.ParsePrefix(e)
		} else {
			var a netip.Addr
			if a, err = netip.ParseAddr(e); err == nil && a.Zone() == "" {
				p = netip.PrefixFrom(a, a.BitLen())
			}
		}
		if err != nil || !p.IsValid() || p.Addr().Zone() != "" {
			return nil, fmt.Errorf("ingress: trusted proxies: invalid entry %q", e)
		}
		t.prefixes = append(t.prefixes, p.Masked())
	}
	return t, nil
}

// Contains reports whether ip is inside any range.
func (t *TrustedProxies) Contains(ip netip.Addr) bool {
	ip = ip.Unmap()
	for _, p := range t.prefixes {
		if p.Contains(ip) {
			return true
		}
	}
	return false
}

func newDirect(peer netip.AddrPort, local uint64, trusted bool, reason string) Evidence {
	return Evidence{
		ClientIP: peer.Addr(), ClientPort: peer.Port(),
		PeerIP: peer.Addr(), PeerPort: peer.Port(),
		LocalReceivedAtUS: local, Trusted: trusted, Reason: reason,
	}
}

// asciiEqualFold compares a header name with one of the lowercase names this
// package reads, folding ASCII only (strings.EqualFold also folds Unicode).
func asciiEqualFold(name, lower string) bool {
	if len(name) != len(lower) {
		return false
	}
	for i := 0; i < len(name); i++ {
		c := name[i]
		if 'A' <= c && c <= 'Z' {
			c += 'a' - 'A'
		}
		if c != lower[i] {
			return false
		}
	}
	return true
}

// Resolve builds the evidence for one request.
//
// peer is the TCP peer. proxy is the PROXY protocol header read from that
// connection, or nil. headers are the request headers (names compared
// case-insensitively). local is this service's clock, microseconds since the
// epoch.
//
// The proxy's headers and PROXY header are believed only when peer is
// trusted. Duplicated or malformed headers yield no evidence from them: the
// peer's own address is recorded, Trusted is false, and Reason says which
// header and why. The Reason values:
//
//	direct                            untrusted peer, nothing forwarded
//	untrusted_peer_headers_ignored    untrusted peer sent forwarding or PROXY headers
//	proxy_headers                     trusted peer, headers valid
//	proxy_protocol                    trusted peer, valid PROXY header, no headers
//	proxy_protocol_and_headers        both present and they agree
//	proxy_header_conflict             both present and they disagree
//	duplicate_header:<name>           a forwarding header appeared twice
//	missing_header:<name>             a required header is absent
//	malformed_header:<name>           a header failed validation
//	inconsistent_received_at          the three receive times disagree
//
// The second, millisecond and microsecond receive times must agree to the
// second; the best precision present is kept and a coarser one is recorded in
// TimePrecision.
func (t *TrustedProxies) Resolve(peer netip.AddrPort, proxy *ProxyHeader, headers []HTTPHeader, local uint64) Evidence {
	fail := func(reason string) Evidence { return newDirect(peer, local, false, reason) }
	forwarded := false
	for _, h := range headers {
		for _, n := range forwardedNames {
			if asciiEqualFold(h.Name, n) {
				forwarded = true
			}
		}
	}
	if !t.Contains(peer.Addr()) {
		if forwarded || proxy != nil {
			return fail("untrusted_peer_headers_ignored")
		}
		return fail("direct")
	}
	var declared netip.AddrPort
	if proxy != nil && proxy.Command == CommandProxy {
		declared = proxy.Source
	}
	if !forwarded {
		if !declared.IsValid() {
			return fail("missing_header:" + hXFF)
		}
		e := newDirect(peer, local, true, "proxy_protocol")
		e.ClientIP, e.ClientPort = declared.Addr(), declared.Port()
		return e
	}
	p, reason := parseForwarded(headers)
	if reason != "" {
		return fail(reason)
	}
	reason = "proxy_headers"
	if declared.IsValid() {
		if declared.Addr() != p.ip || declared.Port() != p.port {
			return fail("proxy_header_conflict")
		}
		reason = "proxy_protocol_and_headers"
	}
	e := Evidence{
		ClientIP: p.ip, ClientPort: p.port,
		PeerIP: peer.Addr(), PeerPort: peer.Port(),
		ReceivedAtUS: p.atUS, TimePrecision: p.precision,
		LocalReceivedAtUS: local, TLS: p.tls, Trusted: true, Reason: reason,
	}
	if p.tls.Protocol != "" && p.tls.Cipher != "" && p.tls.CipherlistSHA256 != "" && p.tls.ExtensionsSHA256 != "" {
		e.OfferID = OfferID(p.tls.Protocol, p.tls.Cipher, p.tls.CipherlistSHA256, p.tls.ExtensionsSHA256)
	}
	return e
}

type parsed struct {
	ip        netip.Addr
	port      uint16
	atUS      uint64
	precision Precision
	tls       TLS
}

func parseU64(s string) (uint64, bool) {
	if s == "" || len(s) > 20 || (len(s) > 1 && s[0] == '0') {
		return 0, false
	}
	for i := 0; i < len(s); i++ {
		if s[i] < '0' || s[i] > '9' {
			return 0, false
		}
	}
	n, err := strconv.ParseUint(s, 10, 64)
	return n, err == nil
}

func mulOverflows(a, b uint64) (uint64, bool) {
	hi, lo := bits.Mul64(a, b)
	return lo, hi != 0
}

// parseForwarded validates the nine forwarding headers; a non-empty reason
// means it failed closed.
func parseForwarded(headers []HTTPHeader) (parsed, string) {
	var vals [9]*string
	for i, name := range forwardedNames {
		for j := range headers {
			if asciiEqualFold(headers[j].Name, name) {
				if vals[i] != nil {
					return parsed{}, "duplicate_header:" + name
				}
				vals[i] = &headers[j].Value
			}
		}
	}
	malformed := func(n string) (parsed, string) { return parsed{}, "malformed_header:" + n }
	var p parsed
	if vals[0] == nil {
		return parsed{}, "missing_header:" + hXFF
	}
	ip, err := netip.ParseAddr(*vals[0])
	if err != nil || ip.Zone() != "" {
		return malformed(hXFF)
	}
	p.ip = ip
	if vals[1] == nil {
		return parsed{}, "missing_header:" + hXFP
	}
	port, ok := parsePort(*vals[1])
	if !ok || port == 0 {
		return malformed(hXFP)
	}
	p.port = port

	var nums [3]uint64
	var have [3]bool
	for i, n := range [3]string{hRA, hRAMs, hRAUs} {
		if v := vals[2+i]; v != nil {
			if nums[i], ok = parseU64(*v); !ok {
				return malformed(n)
			}
			have[i] = true
		}
	}
	s, ms, us := nums[0], nums[1], nums[2]
	if !have[0] && !have[1] && !have[2] {
		return parsed{}, "missing_header:" + hRA
	}
	var msAsUS, sAsUS uint64
	if have[1] {
		var over bool
		if msAsUS, over = mulOverflows(ms, 1000); over {
			return malformed(hRAMs)
		}
	}
	if have[0] {
		var over bool
		if sAsUS, over = mulOverflows(s, 1_000_000); over {
			return malformed(hRA)
		}
	}
	secs := make([]uint64, 0, 3)
	if have[0] {
		secs = append(secs, s)
	}
	if have[1] {
		secs = append(secs, ms/1000)
	}
	if have[2] {
		secs = append(secs, us/1_000_000)
	}
	for _, x := range secs[1:] {
		if x != secs[0] {
			return parsed{}, "inconsistent_received_at"
		}
	}
	switch {
	case have[2]:
		p.atUS, p.precision = us, PrecisionMicros
	case have[1]:
		p.atUS, p.precision = msAsUS, PrecisionMillis
	default:
		p.atUS, p.precision = sAsUS, PrecisionSeconds
	}

	text := func(v *string, n string, max int, extra string) (string, bool) {
		if v == nil || *v == "" {
			return "", true
		}
		if len(*v) > max {
			return "", false
		}
		for i := 0; i < len(*v); i++ {
			c := (*v)[i]
			if !('a' <= c && c <= 'z' || 'A' <= c && c <= 'Z' || '0' <= c && c <= '9' || strings.IndexByte(extra, c) >= 0) {
				return "", false
			}
		}
		return *v, true
	}
	hash := func(v *string) (string, bool) {
		if v == nil || *v == "" {
			return "", true
		}
		if len(*v) != 64 {
			return "", false
		}
		for i := 0; i < 64; i++ {
			c := (*v)[i]
			if !('0' <= c && c <= '9' || 'a' <= c && c <= 'f' || 'A' <= c && c <= 'F') {
				return "", false
			}
		}
		return strings.ToLower(*v), true
	}
	if p.tls.Protocol, ok = text(vals[5], hTLSProto, 32, "._-"); !ok {
		return malformed(hTLSProto)
	}
	if p.tls.Cipher, ok = text(vals[6], hTLSCiph, 64, "_-"); !ok {
		return malformed(hTLSCiph)
	}
	if p.tls.CipherlistSHA256, ok = hash(vals[7]); !ok {
		return malformed(hTLSCL)
	}
	if p.tls.ExtensionsSHA256, ok = hash(vals[8]); !ok {
		return malformed(hTLSExt)
	}
	return p, ""
}
