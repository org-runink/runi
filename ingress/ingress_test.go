// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"bytes"
	"errors"
	"net/netip"
	"strings"
	"testing"

	"github.com/org-runink/runi/chain"
)

func TestProxyCorpusNeverPanics(t *testing.T) {
	for _, r := range rows(t, "proxyproto.vec") {
		b := unhex(t, r[1])
		_, full, ferr := ParseProxy(b)
		for n := 0; n <= len(b); n++ {
			_, used, err := ParseProxy(b[:n])
			if err == nil && used > n {
				t.Fatalf("%s: prefix %d claims %d", r[0], n, used)
			}
		}
		if ferr == nil {
			for n := 0; n < full; n++ {
				if _, _, err := ParseProxy(b[:n]); err == nil {
					t.Fatalf("%s: a cut header parsed at %d", r[0], n)
				}
			}
		}
		for i := 0; i < len(b) && i < 64; i++ {
			c := bytes.Clone(b)
			c[i] ^= 0xff
			ParseProxy(c)
		}
	}
}

func TestProxyBounds(t *testing.T) {
	big := append(unhex(t, "0d0a0d0a000d0a515549540a2111ffff"), make([]byte, 70000)...)
	if _, _, err := ParseProxy(big); err != ErrTooLarge {
		t.Fatal(err)
	}
	max := append(unhex(t, "0d0a0d0a000d0a515549540a21000fff"), make([]byte, MaxV2Body-1)...)
	if _, n, err := ParseProxy(max); err != nil || n != 16+MaxV2Body-1 {
		t.Fatal(n, err)
	}
	edge := append(unhex(t, "0d0a0d0a000d0a515549540a21001000"), make([]byte, MaxV2Body)...)
	if _, _, err := ParseProxy(edge); err != ErrBadTLV {
		t.Fatal(err)
	}
	if _, _, err := ParseProxy(bytes.Repeat([]byte("P"), 1<<20)); err != ErrNotProxy {
		t.Fatal(err)
	}
	if _, _, err := ParseProxy(append([]byte("PROXY UNKNOWN "), bytes.Repeat([]byte("a"), 1<<20)...)); err != ErrTooLarge {
		t.Fatal(err)
	}
	if e := ErrBadV1.Error(); e != "proxy protocol header: bad_v1" {
		t.Fatal(e)
	}
}

func TestTrustedProxies(t *testing.T) {
	tp, err := ParseTrustedProxies("10.0.0.0/8, fd00::/8 ,192.0.2.7,2001:db8::1/128,0.0.0.0/0")
	if err != nil {
		t.Fatal(err)
	}
	for _, ip := range []string{"10.255.255.255", "fd12::1", "192.0.2.7", "2001:db8::1", "8.8.8.8", "::ffff:10.1.1.1"} {
		if !tp.Contains(netip.MustParseAddr(ip)) {
			t.Errorf("%s should match", ip)
		}
	}
	u, _ := ParseTrustedProxies("10.0.0.0/8,fd00::/8")
	for _, ip := range []string{"11.0.0.1", "fe80::1"} {
		if u.Contains(netip.MustParseAddr(ip)) {
			t.Errorf("%s should not match", ip)
		}
	}
	var zero TrustedProxies
	if zero.Contains(netip.MustParseAddr("10.0.0.1")) {
		t.Error("the zero value trusts nobody")
	}
	if e, err := ParseTrustedProxies(""); err != nil || e.Contains(netip.MustParseAddr("10.0.0.1")) {
		t.Error("empty list trusts nobody")
	}
	for _, bad := range []string{"10.0.0.0/33", "fd00::/129", "x", "10.0.0.0/", "10.0.0.0/-1", "10.0.0.0/8,,fd00::/8", "fe80::1%eth0", "1.2.3.4/8/9", "10.0.0.0/08"} {
		if _, err := ParseTrustedProxies(bad); err == nil {
			t.Errorf("%q should fail", bad)
		}
	}
}

func TestUntrustedNeverBecomesEvidence(t *testing.T) {
	tp, rs := setup(t)
	for _, r := range rs {
		if !strings.HasPrefix(r[0], "untrusted_") {
			continue
		}
		e := runResolve(t, tp, r)
		if e.Trusted || e.ClientIP != e.PeerIP || e.ClientPort != e.PeerPort || e.TLS.Protocol != "" || e.OfferID != "" || e.TimePrecision != PrecisionNone {
			t.Errorf("%s: %+v", r[0], e)
		}
	}
}

func TestPrecisionAndSkew(t *testing.T) {
	tp, rs := setup(t)
	by := map[string][]string{}
	for _, r := range rs {
		by[r[0]] = r
	}
	e := runResolve(t, tp, by["full_us"])
	if s, ok := e.SkewUS(); e.TimePrecision != PrecisionMicros || e.ReceivedAtUS != 1795000000123456 || !ok || s != 543 {
		t.Fatalf("%+v %d", e, s)
	}
	if e := runResolve(t, tp, by["seconds_only"]); e.TimePrecision != PrecisionSeconds {
		t.Fatal(e.TimePrecision)
	}
	if e := runResolve(t, tp, by["millis_only"]); e.TimePrecision != PrecisionMillis {
		t.Fatal(e.TimePrecision)
	}
	if s, _ := runResolve(t, tp, by["clock_skew_behind"]).SkewUS(); s >= 0 {
		t.Fatal(s)
	}
	if _, ok := runResolve(t, tp, by["untrusted_direct"]).SkewUS(); ok {
		t.Fatal("no proxy time, no skew")
	}
	big := Evidence{TimePrecision: PrecisionSeconds, ReceivedAtUS: 0, LocalReceivedAtUS: 1 << 63}
	if s, _ := big.SkewUS(); s != 1<<63-1 {
		t.Fatal(s)
	}
	big = Evidence{TimePrecision: PrecisionSeconds, ReceivedAtUS: 1<<63 + 1, LocalReceivedAtUS: 0}
	if s, _ := big.SkewUS(); s != -1<<63 {
		t.Fatal(s)
	}
	big = Evidence{TimePrecision: PrecisionSeconds, ReceivedAtUS: 1 << 63, LocalReceivedAtUS: 0}
	if s, _ := big.SkewUS(); s != -1<<63 {
		t.Fatal(s)
	}
	big = Evidence{TimePrecision: PrecisionSeconds, ReceivedAtUS: 5, LocalReceivedAtUS: 1<<63 + 4}
	if s, _ := big.SkewUS(); s != 1<<63-1 {
		t.Fatal(s)
	}
}

func TestOfferIDIsNotJA3(t *testing.T) {
	a := OfferID("TLSv1.3", "TLS_AES_256_GCM_SHA384", strings.Repeat("a", 64), strings.Repeat("b", 64))
	if !strings.HasPrefix(a, "hoid1:") || len(a) != 6+64 {
		t.Fatal(a)
	}
	if a == OfferID("TLSv1.2", "TLS_AES_256_GCM_SHA384", strings.Repeat("a", 64), strings.Repeat("b", 64)) {
		t.Fatal("the protocol must matter")
	}
	// Field boundaries matter: moving a byte between fields changes the id.
	if OfferID("ab", "c", "d", "e") == OfferID("a", "bc", "d", "e") {
		t.Fatal("separator missing")
	}
}

func TestDecodeRejectsNonCanonical(t *testing.T) {
	tp, rs := setup(t)
	good := runResolve(t, tp, rs[0]).Encode()
	for name, text := range map[string]string{
		"no trailing newline": strings.TrimSuffix(good, "\n"),
		"empty":               "",
		"version":             strings.Replace(good, "v=1", "v=2", 1),
		"extra line":          good + "x=1\n",
		"missing line":        strings.Replace(good, "reason=proxy_headers\n", "", 1),
		"order":               strings.Replace(strings.Replace(good, "client_port", "tmp", 1), "peer_port", "client_port", 1),
		"bad ip":              strings.Replace(good, "client_ip=2001:db8:aaaa::7", "client_ip=nope", 1),
		"bad port":            strings.Replace(good, "client_port=51234", "client_port=70000", 1),
		"bad precision":       strings.Replace(good, "time_precision=us", "time_precision=ns", 1),
		"precision w/o time":  strings.Replace(good, "received_at_us=1795000000123456", "received_at_us=-", 1),
		"time w/o precision":  strings.Replace(good, "time_precision=us", "time_precision=-", 1),
		"bad trusted":         strings.Replace(good, "trusted=true", "trusted=yes", 1),
		"bad number":          strings.Replace(good, "local_received_at_us=1795000000123999", "local_received_at_us=-1", 1),
	} {
		if _, err := DecodeEvidence(text); err == nil {
			t.Errorf("%s decoded", name)
		}
	}
	if _, err := DecodeEvidence(strings.Replace(good, "v=1", "v=2", 1)); !errors.Is(err, ErrVersion) {
		t.Errorf("version error: %v", err)
	}
	if e, err := DecodeEvidence(strings.Replace(good, "trusted=true", "trusted=false", 1)); err != nil || e.Trusted {
		t.Errorf("false: %v", err)
	}
}

func ev(i int) Evidence {
	return Evidence{
		ClientIP: netip.MustParseAddr("203.0.113.9"), ClientPort: uint16(40000 + i),
		PeerIP: netip.MustParseAddr("203.0.113.9"), PeerPort: uint16(1000 + i),
		LocalReceivedAtUS: 1795000000000000 + uint64(i), Reason: "direct",
	}
}

func filled(n int) *Log {
	l := &Log{}
	for i := 0; i < n; i++ {
		if seq := l.Append(ev(i)); seq != uint64(i) {
			panic(seq)
		}
	}
	return l
}

func TestLogVerifyAndTamper(t *testing.T) {
	l := filled(5)
	if err := l.Verify(); err != nil {
		t.Fatal(err)
	}
	if n, h := l.Head(); n != 5 || len(h) != 64 {
		t.Fatal(n, h)
	}
	if n, h := (&Log{}).Head(); n != 0 || h != "" {
		t.Fatal(n, h)
	}
	es, err := l.Entries()
	if err != nil || len(es) != 5 || es[3] != ev(3) {
		t.Fatal(err)
	}

	links := l.Links()
	edited := append([]chain.Link(nil), links...)
	edited[2].Body = []byte(ev(99).Encode())
	if _, err := LoadLog(edited); !isBreak(err, 2, chain.Altered) {
		t.Fatal(err)
	}
	swapped := append([]chain.Link(nil), links...)
	swapped[1], swapped[2] = swapped[2], swapped[1]
	if _, err := LoadLog(swapped); !isBreak(err, 1, chain.Reordered) {
		t.Fatal(err)
	}
	deleted := append(append([]chain.Link(nil), links[:2]...), links[3:]...)
	if _, err := LoadLog(deleted); !isBreak(err, 2, chain.Replaced) {
		t.Fatal(err)
	}
	// A body that chains but is not an Evidence is refused.
	junk := []chain.Link{chain.Seal(chain.Bound, "", []byte("not evidence"))}
	if _, err := LoadLog(junk); !errors.Is(err, ErrFormat) {
		t.Fatal(err)
	}
	back, err := LoadLog(links)
	if err != nil {
		t.Fatal(err)
	}
	back.Append(ev(5))
	if n, _ := back.Head(); n != 6 {
		t.Fatal(n)
	}
	// Links returns a copy: editing it does not touch the log.
	links[0].Body = []byte("x")
	if err := l.Verify(); err != nil {
		t.Fatal(err)
	}
	// A log whose own records were edited in place fails Verify and Entries.
	bad := &Log{links: edited}
	if bad.Verify() == nil {
		t.Fatal("edited log verified")
	}
	if _, err := bad.Entries(); err == nil {
		t.Fatal("edited log gave entries")
	}
	bad = &Log{links: junk}
	if _, err := bad.Entries(); !errors.Is(err, ErrFormat) {
		t.Fatal(err)
	}
}

func isBreak(err error, idx int, f chain.Fault) bool {
	var b *chain.Break
	return errors.As(err, &b) && b.Index == idx && b.Fault == f
}

func TestVerifyFromAnchor(t *testing.T) {
	l := filled(3)
	n, h := l.Head()
	for i := 3; i < 6; i++ {
		l.Append(ev(i))
	}
	tipN, tipH, err := l.VerifyFrom(n, h)
	hn, hh := l.Head()
	if err != nil || tipN != hn || tipH != hh {
		t.Fatal(tipN, tipH, err)
	}
	if tn, th, err := l.VerifyFrom(0, ""); err != nil || tn != hn || th != hh {
		t.Fatal(err)
	}
	if tn, _, err := l.VerifyFrom(hn, hh); err != nil || tn != hn {
		t.Fatal(err)
	}
	if _, _, err := l.VerifyFrom(3, strings.Repeat("0", 64)); err != ErrUnknownAnchor {
		t.Fatal(err)
	}
	if _, _, err := l.VerifyFrom(9, h); err != ErrUnknownAnchor {
		t.Fatal(err)
	}
	// Damage after the anchor.
	l.links[4].Body = []byte(ev(99).Encode())
	if _, _, err := l.VerifyFrom(n, h); err == nil {
		t.Fatal("damage after the anchor verified")
	}
	// A consistent rewrite from record 1 on does not match the earlier anchor.
	re := &Log{}
	re.Append(ev(0))
	re.Append(ev(77))
	re.Append(ev(2))
	if _, _, err := re.VerifyFrom(n, h); err != ErrUnknownAnchor {
		t.Fatal(err)
	}
}

type fake struct {
	sigLen int
	fail   bool
	seen   [][]byte
}

func tag(msg []byte) []byte {
	a := chain.BodyOnly("", msg)
	b := chain.BodyOnly("", append([]byte{1}, msg...))
	return []byte(a + b)[:64]
}

func (f *fake) KeyID() string { return "fake-2026" }
func (f *fake) Sign(msg []byte) ([]byte, error) {
	f.seen = append(f.seen, msg)
	if f.fail {
		return nil, errors.New("boom")
	}
	return tag(msg)[:f.sigLen], nil
}
func (f *fake) Verify(id string, msg, sig []byte) bool {
	return id == "fake-2026" && bytes.Equal(sig, tag(msg))
}

func TestSignHead(t *testing.T) {
	f := &fake{sigLen: 64}
	h := Head{NodeID: "node-1.example", Seq: 12, Hash: strings.Repeat("ab", 32), TimeUS: 1795000000000000}
	s, err := SignHead(f, h)
	if err != nil {
		t.Fatal(err)
	}
	want := "runi-ingress/head v1\nnode=node-1.example\nseq=12\nhead=" + strings.Repeat("ab", 32) + "\ntime_us=1795000000000000\n"
	if string(f.seen[0]) != want || s.KeyID != "fake-2026" || !VerifySignedHead(f, s) {
		t.Fatalf("%q", f.seen[0])
	}
	edits := []func(*SignedHead){
		func(s *SignedHead) { s.Head.Seq++ },
		func(s *SignedHead) { s.Head.TimeUS++ },
		func(s *SignedHead) { s.Head.NodeID = "node-2" },
		func(s *SignedHead) { s.Head.Hash = strings.Repeat("cd", 32) },
		func(s *SignedHead) { s.KeyID = "other" },
		func(s *SignedHead) { s.Signature = s.Signature[:63] },
	}
	for i, edit := range edits {
		c := s
		c.Signature = append([]byte(nil), s.Signature...)
		edit(&c)
		if VerifySignedHead(f, c) {
			t.Errorf("edit %d verified", i)
		}
	}

	bad := h
	bad.Seq = 0
	if _, err := SignHead(f, bad); err != ErrEmptyLog {
		t.Fatal(err)
	}
	for _, id := range []string{"", "has space", "a/b", strings.Repeat("x", 65)} {
		bad = h
		bad.NodeID = id
		if _, err := SignHead(f, bad); err != ErrBadNodeID {
			t.Errorf("%q: %v", id, err)
		}
	}
	for _, hash := range []string{strings.Repeat("AB", 32), strings.Repeat("ab", 31)} {
		bad = h
		bad.Hash = hash
		if _, err := SignHead(f, bad); err != ErrBadHash {
			t.Errorf("%q: %v", hash, err)
		}
	}
	if _, err := SignHead(&fake{sigLen: 63}, h); err == nil {
		t.Fatal("63-byte signature accepted")
	}
	if _, err := SignHead(&fake{fail: true}, h); err == nil {
		t.Fatal("signer failure swallowed")
	}
	n := len(f.seen)
	bad = h
	bad.Hash = "x"
	SignHead(f, bad)
	if len(f.seen) != n {
		t.Fatal("signed an invalid head")
	}
	l := filled(2)
	hd := HeadOf("node-1", l, 5)
	if hd.Seq != 2 || hd.NodeID != "node-1" || hd.TimeUS != 5 {
		t.Fatal(hd)
	}
}
