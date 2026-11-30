// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"bytes"
	"net/netip"
	"strconv"
	"strings"
)

// MaxV1Len is the longest PROXY v1 header, CRLF included.
const MaxV1Len = 107

// MaxV2Body is the longest PROXY v2 body (addresses plus TLVs) ParseProxy
// accepts.
const MaxV2Body = 4096

var (
	v2Sig    = []byte{0x0d, 0x0a, 0x0d, 0x0a, 0x00, 0x0d, 0x0a, 0x51, 0x55, 0x49, 0x54, 0x0a}
	v1Prefix = []byte("PROXY ")
)

// Command says what the sender asks the receiver to do with the connection.
type Command int

const (
	// CommandLocal is the sender's own connection (a health check): there is
	// no client address.
	CommandLocal Command = iota
	// CommandProxy is a proxied connection: the addresses are the client's.
	CommandProxy
)

// Family is the address family of a PROXY header.
type Family int

const (
	// FamilyUnspec is not specified.
	FamilyUnspec Family = iota
	// FamilyInet is IPv4.
	FamilyInet
	// FamilyInet6 is IPv6.
	FamilyInet6
	// FamilyUnix is a Unix socket; its addresses are skipped.
	FamilyUnix
)

// Transport is the transport protocol of a PROXY header.
type Transport int

const (
	// TransportUnspec is not specified.
	TransportUnspec Transport = iota
	// TransportStream is TCP.
	TransportStream
	// TransportDgram is UDP.
	TransportDgram
)

// TLV is one PROXY v2 type-length-value extension.
type TLV struct {
	Kind  byte
	Value []byte
}

// ProxyHeader is a parsed PROXY header. Source and Destination are valid
// only for a CommandProxy header over IPv4 or IPv6.
type ProxyHeader struct {
	Command     Command
	Family      Family
	Transport   Transport
	Source      netip.AddrPort
	Destination netip.AddrPort
	TLVs        []TLV
}

// ProxyError is why a header did not parse. Code is a stable short name.
type ProxyError struct{ Code string }

func (e *ProxyError) Error() string { return "proxy protocol header: " + e.Code }

// The errors ParseProxy returns. ErrTruncated means "valid so far, read
// more"; every other one is final. Compare with ==.
var (
	ErrTruncated       = &ProxyError{"truncated"}
	ErrNotProxy        = &ProxyError{"not_proxy"}
	ErrTooLarge        = &ProxyError{"too_large"}
	ErrBadV1           = &ProxyError{"bad_v1"}
	ErrBadVersion      = &ProxyError{"bad_version"}
	ErrBadCommand      = &ProxyError{"bad_command"}
	ErrBadFamily       = &ProxyError{"bad_family"}
	ErrBadAddressBlock = &ProxyError{"bad_address_block"}
	ErrBadTLV          = &ProxyError{"bad_tlv"}
)

// ParseProxy parses a PROXY protocol v1 or v2 header from the start of buf
// and returns it with the number of bytes it occupied; whatever follows is
// the connection's own data.
//
// It is strict and bounded: a header that is almost right is an error, a v1
// header is at most MaxV1Len bytes, a v2 body at most MaxV2Body, and no input
// makes it panic. Believing the sender is the caller's decision (see
// TrustedProxies).
func ParseProxy(buf []byte) (ProxyHeader, int, error) {
	switch {
	case bytes.HasPrefix(buf, v2Sig):
		return parseV2(buf)
	case bytes.HasPrefix(buf, v1Prefix):
		return parseV1(buf)
	}
	partial := func(sig []byte) bool { return len(buf) < len(sig) && bytes.HasPrefix(sig, buf) }
	if len(buf) == 0 || partial(v2Sig) || partial(v1Prefix) {
		return ProxyHeader{}, 0, ErrTruncated
	}
	return ProxyHeader{}, 0, ErrNotProxy
}

func parsePort(s string) (uint16, bool) {
	if s == "" || len(s) > 5 || (len(s) > 1 && s[0] == '0') {
		return 0, false
	}
	for i := 0; i < len(s); i++ {
		if s[i] < '0' || s[i] > '9' {
			return 0, false
		}
	}
	n, err := strconv.ParseUint(s, 10, 16)
	return uint16(n), err == nil
}

func parseV1(buf []byte) (ProxyHeader, int, error) {
	// CRLF must end within MaxV1Len bytes: the CR is at index 105 at the latest.
	window := buf
	if len(window) > MaxV1Len-1 {
		window = window[:MaxV1Len-1]
	}
	cr := bytes.IndexByte(window, '\r')
	if cr < 0 {
		if len(buf) >= MaxV1Len-1 {
			return ProxyHeader{}, 0, ErrTooLarge
		}
		return ProxyHeader{}, 0, ErrTruncated
	}
	if cr+1 >= len(buf) {
		return ProxyHeader{}, 0, ErrTruncated
	}
	if buf[cr+1] != '\n' {
		return ProxyHeader{}, 0, ErrBadV1
	}
	line := buf[:cr]
	for _, b := range line {
		if b < 0x20 || b > 0x7e {
			return ProxyHeader{}, 0, ErrBadV1
		}
	}
	consumed := cr + 2
	fields := strings.Split(string(line), " ")
	switch {
	case fields[1] == "UNKNOWN":
		return ProxyHeader{Command: CommandLocal}, consumed, nil
	case (fields[1] == "TCP4" || fields[1] == "TCP6") && len(fields) == 6:
		v4 := fields[1] == "TCP4"
		src, ok1 := parseV1Addr(fields[2], v4)
		dst, ok2 := parseV1Addr(fields[3], v4)
		sp, ok3 := parsePort(fields[4])
		dp, ok4 := parsePort(fields[5])
		if !ok1 || !ok2 || !ok3 || !ok4 {
			return ProxyHeader{}, 0, ErrBadV1
		}
		fam := FamilyInet6
		if v4 {
			fam = FamilyInet
		}
		return ProxyHeader{
			Command:     CommandProxy,
			Family:      fam,
			Transport:   TransportStream,
			Source:      netip.AddrPortFrom(src, sp),
			Destination: netip.AddrPortFrom(dst, dp),
		}, consumed, nil
	}
	return ProxyHeader{}, 0, ErrBadV1
}

func parseV1Addr(s string, v4 bool) (netip.Addr, bool) {
	a, err := netip.ParseAddr(s)
	if err != nil || a.Zone() != "" {
		return netip.Addr{}, false
	}
	if v4 {
		return a, a.Is4()
	}
	return a, a.Is6()
}

func parseV2(buf []byte) (ProxyHeader, int, error) {
	if len(buf) < 16 {
		return ProxyHeader{}, 0, ErrTruncated
	}
	vc, fp := buf[12], buf[13]
	if vc>>4 != 2 {
		return ProxyHeader{}, 0, ErrBadVersion
	}
	var h ProxyHeader
	switch vc & 15 {
	case 0:
		h.Command = CommandLocal
	case 1:
		h.Command = CommandProxy
	default:
		return ProxyHeader{}, 0, ErrBadCommand
	}
	if fp>>4 > 3 || fp&15 > 2 {
		return ProxyHeader{}, 0, ErrBadFamily
	}
	h.Family, h.Transport = Family(fp>>4), Transport(fp&15)
	n := int(buf[14])<<8 | int(buf[15])
	if n > MaxV2Body {
		return ProxyHeader{}, 0, ErrTooLarge
	}
	if len(buf) < 16+n {
		return ProxyHeader{}, 0, ErrTruncated
	}
	body := buf[16 : 16+n]
	addrLen := [...]int{0, 12, 36, 216}[h.Family]
	if len(body) < addrLen {
		return ProxyHeader{}, 0, ErrBadAddressBlock
	}
	if h.Command == CommandProxy {
		switch h.Family {
		case FamilyInet:
			h.Source = netip.AddrPortFrom(netip.AddrFrom4([4]byte(body[0:4])), uint16(body[8])<<8|uint16(body[9]))
			h.Destination = netip.AddrPortFrom(netip.AddrFrom4([4]byte(body[4:8])), uint16(body[10])<<8|uint16(body[11]))
		case FamilyInet6:
			h.Source = netip.AddrPortFrom(netip.AddrFrom16([16]byte(body[0:16])), uint16(body[32])<<8|uint16(body[33]))
			h.Destination = netip.AddrPortFrom(netip.AddrFrom16([16]byte(body[16:32])), uint16(body[34])<<8|uint16(body[35]))
		}
	}
	rest := body[addrLen:]
	for len(rest) > 0 {
		if len(rest) < 3 {
			return ProxyHeader{}, 0, ErrBadTLV
		}
		l := int(rest[1])<<8 | int(rest[2])
		if len(rest) < 3+l {
			return ProxyHeader{}, 0, ErrBadTLV
		}
		h.TLVs = append(h.TLVs, TLV{Kind: rest[0], Value: append([]byte{}, rest[3:3+l]...)})
		rest = rest[3+l:]
	}
	return h, 16 + n, nil
}
