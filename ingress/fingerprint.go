// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"crypto/sha256"
	"encoding/hex"
)

const offerDomain = "runi/ingress offer v1\x00"

// OfferID names a TLS handshake from four facts a proxy reports about it: the
// negotiated protocol and cipher, and SHA-256 digests of the cipher list and
// the extension list the client offered. The digests must already be 64
// lowercase hex characters. The result is "hoid1:" followed by the hex
// SHA-256 of the domain, protocol, cipher and digests, NUL-separated.
//
// Two connections from the same client software usually share an OfferID;
// different software usually does not. It is NOT JA3 or JA4: those hash the
// parsed ClientHello (versions, curves, point formats, signature algorithms,
// ALPN) and are not computed here, so do not compare an OfferID with
// published JA3 or JA4 lists. Clients that randomise their extension order
// produce a different extension digest on every connection, which makes the
// identifier a weak signal for them. Use it as corroboration, never as
// identification on its own.
func OfferID(protocol, cipher, cipherlistSHA256, extensionsSHA256 string) string {
	h := sha256.New()
	h.Write([]byte(offerDomain))
	for i, p := range []string{protocol, cipher, cipherlistSHA256, extensionsSHA256} {
		if i > 0 {
			h.Write([]byte{0})
		}
		h.Write([]byte(p))
	}
	return "hoid1:" + hex.EncodeToString(h.Sum(nil))
}
