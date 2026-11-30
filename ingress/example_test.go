// SPDX-License-Identifier: BSD-3-Clause

package ingress_test

import (
	"fmt"
	"net/netip"

	"github.com/org-runink/runi/ingress"
)

func Example() {
	trusted, _ := ingress.ParseTrustedProxies("fd00::/8")
	peer := netip.MustParseAddrPort("[fd00::10]:44321") // the proxy
	headers := []ingress.HTTPHeader{
		{Name: "X-Forwarded-For", Value: "2001:db8::7"},
		{Name: "X-Forwarded-Port", Value: "51234"},
		{Name: "X-Received-At", Value: "1795000000"},
		{Name: "X-Received-At-Ms", Value: "1795000000123"},
	}
	e := trusted.Resolve(peer, nil, headers, 1795000000500000)
	fmt.Println(e.Trusted, e.ClientIP, e.ClientPort, e.TimePrecision.Code(), e.Reason)

	// The same headers from a peer that is not the proxy are ignored.
	forged := trusted.Resolve(netip.MustParseAddrPort("203.0.113.5:1000"), nil, headers, 1795000000500000)
	fmt.Println(forged.Trusted, forged.ClientIP, forged.Reason)

	// Keep the evidence in a hash chain: an edit, a move or a deletion shows.
	var log ingress.Log
	log.Append(e)
	log.Append(forged)
	fmt.Println(log.Verify())
	// Output:
	// true 2001:db8::7 51234 ms proxy_headers
	// false 203.0.113.5 untrusted_peer_headers_ignored
	// <nil>
}
