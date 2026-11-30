// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"errors"
	"fmt"
	"strconv"
)

// Signer signs a message with a key the caller holds. The package never sees
// or stores a key.
type Signer interface {
	// KeyID is a stable identifier of the key, recorded next to the
	// signature.
	KeyID() string
	// Sign returns a detached Ed25519 signature over exactly msg.
	Sign(msg []byte) ([]byte, error)
}

// Verifier checks a detached Ed25519 signature.
type Verifier interface {
	// Verify reports whether sig is a valid signature of msg by the key named
	// keyID.
	Verify(keyID string, msg, sig []byte) bool
}

// Errors from SignHead.
var (
	ErrEmptyLog  = errors.New("ingress: anchor: the log is empty")
	ErrBadNodeID = errors.New("ingress: anchor: node id must be 1 to 64 of A-Za-z0-9._-")
	ErrBadHash   = errors.New("ingress: anchor: head hash must be 64 lowercase hex characters")
)

// Head is what is signed: which node, how many records, the head hash, and
// when (microseconds since the epoch, from the caller's clock).
type Head struct {
	NodeID string
	Seq    uint64
	Hash   string
	TimeUS uint64
}

// Encode is the canonical, versioned text that is signed.
func (h Head) Encode() []byte {
	return []byte("runi-ingress/head v1\nnode=" + h.NodeID + "\nseq=" + strconv.FormatUint(h.Seq, 10) +
		"\nhead=" + h.Hash + "\ntime_us=" + strconv.FormatUint(h.TimeUS, 10) + "\n")
}

func (h Head) validate() error {
	if h.Seq == 0 || h.Hash == "" {
		return ErrEmptyLog
	}
	if n := len(h.NodeID); n == 0 || n > 64 {
		return ErrBadNodeID
	}
	for i := 0; i < len(h.NodeID); i++ {
		c := h.NodeID[i]
		if !('a' <= c && c <= 'z' || 'A' <= c && c <= 'Z' || '0' <= c && c <= '9' || c == '.' || c == '_' || c == '-') {
			return ErrBadNodeID
		}
	}
	if len(h.Hash) != 64 {
		return ErrBadHash
	}
	for i := 0; i < 64; i++ {
		c := h.Hash[i]
		if !('0' <= c && c <= '9' || 'a' <= c && c <= 'f') {
			return ErrBadHash
		}
	}
	return nil
}

// HeadOf is the Head of l as of time timeUS.
func HeadOf(nodeID string, l *Log, timeUS uint64) Head {
	n, hash := l.Head()
	return Head{NodeID: nodeID, Seq: n, Hash: hash, TimeUS: timeUS}
}

// SignedHead is a Head with its detached signature and the key's id.
type SignedHead struct {
	Head      Head
	KeyID     string
	Signature []byte
}

// SignHead signs h with s. It refuses an empty log, a malformed node id or
// hash, and a signature that is not 64 bytes.
func SignHead(s Signer, h Head) (SignedHead, error) {
	if err := h.validate(); err != nil {
		return SignedHead{}, err
	}
	sig, err := s.Sign(h.Encode())
	if err != nil {
		return SignedHead{}, fmt.Errorf("ingress: anchor: signer failed: %w", err)
	}
	if len(sig) != 64 {
		return SignedHead{}, fmt.Errorf("ingress: anchor: an Ed25519 signature is 64 bytes, got %d", len(sig))
	}
	return SignedHead{Head: h, KeyID: s.KeyID(), Signature: sig}, nil
}

// VerifySignedHead reports whether sh is well formed and v accepts its
// signature.
func VerifySignedHead(v Verifier, sh SignedHead) bool {
	return sh.Head.validate() == nil && len(sh.Signature) == 64 &&
		v.Verify(sh.KeyID, sh.Head.Encode(), sh.Signature)
}
