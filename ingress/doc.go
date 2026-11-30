// SPDX-License-Identifier: BSD-3-Clause

// Package ingress records defensible evidence about who connected, for a
// service that sits behind a TLS-terminating proxy such as HAProxy.
//
// Nothing here contacts or scans the visitor. The proxy already knows the
// visitor's address and source port (the field an internet provider needs to
// name a subscriber behind carrier-grade NAT), the time it accepted the
// connection, and some facts about the TLS handshake. It passes them to the
// service as request headers it overwrites, or as a PROXY protocol header.
// The service must believe them only from the proxy: a visitor can send the
// same header names.
//
//   - ParseProxy reads a PROXY protocol v1 or v2 header, strictly and within
//     fixed bounds.
//   - TrustedProxies is a list of CIDR ranges, and its Resolve turns the TCP
//     peer, an optional PROXY header and the request headers into an
//     Evidence. Headers from an untrusted peer are ignored; duplicated or
//     malformed ones fail closed, and the record says why.
//   - OfferID names a TLS handshake as the proxy reported it. It is not JA3
//     or JA4.
//   - Log is an append-only, hash-chained list of Evidence built on the chain
//     package. Head and SignHead produce a signed statement of its head that
//     you can keep somewhere the log's writer cannot change.
//
// The headers Resolve reads, which the proxy must delete from the incoming
// request and then set itself:
//
//	X-Forwarded-For, X-Forwarded-Port         the visitor's address and source port
//	X-Received-At, -Ms, -Us                   epoch seconds, milliseconds, microseconds
//	X-TLS-Protocol, X-TLS-Cipher              what was negotiated
//	X-TLS-Cipherlist-Sha256, X-TLS-Extensions-Sha256   digests of what the client offered
//
// # What it does not do
//
// It is tamper-evident, not tamper-proof: whoever can write the log can
// rewrite all of it, which is why a head signed and stored elsewhere matters.
// It trusts the proxy's clock and address; if the proxy is compromised, so is
// the evidence. It encrypts nothing and does no I/O of any kind: persisting
// the log, and protecting it at rest, are yours.
package ingress
