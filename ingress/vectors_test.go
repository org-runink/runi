// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"encoding/hex"
	"fmt"
	"net/netip"
	"os"
	"strings"
	"testing"

	"github.com/org-runink/runi/chain"
)

// rows reads a vector file: tab-separated rows, comments and blanks skipped.
func rows(t testing.TB, name string) [][]string {
	t.Helper()
	b, err := os.ReadFile("testdata/" + name)
	if err != nil {
		t.Fatal(err)
	}
	var out [][]string
	for _, l := range strings.Split(string(b), "\n") {
		if l == "" || strings.HasPrefix(l, "#") {
			continue
		}
		out = append(out, strings.Split(l, "\t"))
	}
	return out
}

func unhex(t testing.TB, s string) []byte {
	t.Helper()
	if s == "-" {
		return nil
	}
	b, err := hex.DecodeString(s)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func render(h ProxyHeader, n int, err error) string {
	if err != nil {
		return "err " + err.(*ProxyError).Code
	}
	cmd := map[Command]string{CommandLocal: "local", CommandProxy: "proxy"}[h.Command]
	fam := map[Family]string{FamilyUnspec: "unspec", FamilyInet: "inet", FamilyInet6: "inet6", FamilyUnix: "unix"}[h.Family]
	proto := map[Transport]string{TransportUnspec: "unspec", TransportStream: "stream", TransportDgram: "dgram"}[h.Transport]
	addr := func(a netip.AddrPort) string {
		if !a.IsValid() {
			return "-"
		}
		return a.String()
	}
	tlvs := "-"
	if len(h.TLVs) > 0 {
		var p []string
		for _, v := range h.TLVs {
			p = append(p, fmt.Sprintf("%02x:%x", v.Kind, v.Value))
		}
		tlvs = strings.Join(p, ",")
	}
	return fmt.Sprintf("ok consumed=%d cmd=%s fam=%s proto=%s src=%s dst=%s tlvs=%s",
		n, cmd, fam, proto, addr(h.Source), addr(h.Destination), tlvs)
}

func TestProxyGolden(t *testing.T) {
	rs := rows(t, "proxyproto.vec")
	if len(rs) < 50 {
		t.Fatalf("only %d vectors", len(rs))
	}
	for _, r := range rs {
		h, n, err := ParseProxy(unhex(t, r[1]))
		if got := render(h, n, err); got != r[2] {
			t.Errorf("%s: got %q want %q", r[0], got, r[2])
		}
	}
}

func setup(t testing.TB) (*TrustedProxies, [][]string) {
	t.Helper()
	rs := rows(t, "resolve.vec")
	if rs[0][0] != "trusted" {
		t.Fatal("first row must be the trusted list")
	}
	tp, err := ParseTrustedProxies(rs[0][1])
	if err != nil {
		t.Fatal(err)
	}
	return tp, rs[1:]
}

func runResolve(t testing.TB, tp *TrustedProxies, r []string) Evidence {
	t.Helper()
	peer := netip.MustParseAddrPort(r[1])
	var local uint64
	if _, err := fmt.Sscan(r[2], &local); err != nil {
		t.Fatal(err)
	}
	var proxy *ProxyHeader
	if r[3] != "-" {
		h, _, err := ParseProxy(unhex(t, r[3]))
		if err != nil {
			t.Fatal(err)
		}
		proxy = &h
	}
	var hs []HTTPHeader
	if r[4] != "-" {
		for _, kv := range strings.Split(r[4], ";") {
			k, v, _ := strings.Cut(kv, "=")
			hs = append(hs, HTTPHeader{k, v})
		}
	}
	return tp.Resolve(peer, proxy, hs, local)
}

func TestResolveGolden(t *testing.T) {
	tp, rs := setup(t)
	if len(rs) < 40 {
		t.Fatalf("only %d vectors", len(rs))
	}
	for _, r := range rs {
		e := runResolve(t, tp, r)
		if got := strings.ReplaceAll(strings.TrimSuffix(e.Encode(), "\n"), "\n", "|"); got != r[5] {
			t.Errorf("%s:\n got %q\nwant %q", r[0], got, r[5])
		}
		back, err := DecodeEvidence(e.Encode())
		if err != nil || back != e {
			t.Errorf("%s: round trip: %v", r[0], err)
		}
	}
}

func TestChainGolden(t *testing.T) {
	tp, rs := setup(t)
	var l Log
	prev := ""
	for _, r := range rs {
		l.Append(runResolve(t, tp, r))
		prev = chain.Bound(prev, []byte(strings.ReplaceAll(r[5], "|", "\n")+"\n"))
	}
	want := rows(t, "chain.vec")
	n, head := l.Head()
	if fmt.Sprint(n) != want[0][1] || head != want[1][1] || prev != head {
		t.Fatalf("count %d head %s (hand-chained %s), want %s %s", n, head, prev, want[0][1], want[1][1])
	}
}
