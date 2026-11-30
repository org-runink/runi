// SPDX-License-Identifier: BSD-3-Clause

package ingress

import (
	"errors"
	"fmt"
	"sync"

	"github.com/org-runink/runi/chain"
)

// ErrUnknownAnchor is returned by VerifyFrom for an anchor this log does not
// contain: the log was shortened or rewritten after the anchor was taken.
var ErrUnknownAnchor = errors.New("ingress: the anchored head is not in this log")

// Log is an append-only, hash-chained list of Evidence, built on the chain
// package. It is safe for concurrent use. It keeps the records in memory and
// does no I/O: Links gives you the sealed records to store wherever you keep
// them, encrypted as you see fit, and LoadLog reads them back and verifies
// them.
type Log struct {
	mu    sync.Mutex
	links []chain.Link
}

// Append seals e after the current head and returns its sequence number,
// counted from 0.
func (l *Log) Append(e Evidence) uint64 {
	l.mu.Lock()
	defer l.mu.Unlock()
	prev := ""
	if n := len(l.links); n > 0 {
		prev = l.links[n-1].Hash
	}
	l.links = append(l.links, chain.Seal(chain.Bound, prev, []byte(e.Encode())))
	return uint64(len(l.links) - 1)
}

// Head returns the number of records (the next sequence number) and the head
// hash, "" for an empty log. It is cheap enough to call per request.
func (l *Log) Head() (n uint64, hash string) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if len(l.links) == 0 {
		return 0, ""
	}
	return uint64(len(l.links)), l.links[len(l.links)-1].Hash
}

// Links returns a copy of the sealed records, oldest first.
func (l *Log) Links() []chain.Link {
	l.mu.Lock()
	defer l.mu.Unlock()
	return append([]chain.Link(nil), l.links...)
}

// LoadLog verifies links and returns a Log that continues from them. It
// returns a *chain.Break if the chain does not hold, and an error if a body
// is not a canonical Evidence.
func LoadLog(links []chain.Link) (*Log, error) {
	if _, err := chain.Verify(chain.Bound, links); err != nil {
		return nil, err
	}
	for i, k := range links {
		if _, err := DecodeEvidence(string(k.Body)); err != nil {
			return nil, fmt.Errorf("ingress: record %d: %w", i, err)
		}
	}
	return &Log{links: append([]chain.Link(nil), links...)}, nil
}

// Verify checks the whole chain: an edit, a deletion or a reordering returns
// a *chain.Break. Removing the newest records leaves a shorter chain that
// still verifies; compare Head with a copy kept elsewhere (VerifyFrom).
func (l *Log) Verify() error {
	_, err := chain.Verify(chain.Bound, l.Links())
	return err
}

// VerifyFrom checks the log from an anchor, a head (n records, head hash)
// kept elsewhere such as a signed one, to the tip: the record the anchor
// names must be in the log with that hash and every record after it must
// chain on. It returns the tip. An anchor with n == 0 checks the whole log.
func (l *Log) VerifyFrom(n uint64, hash string) (tipN uint64, tipHash string, err error) {
	links := l.Links()
	if n == 0 {
		head, err := chain.Verify(chain.Bound, links)
		return uint64(len(links)), head, err
	}
	if n > uint64(len(links)) {
		return 0, "", ErrUnknownAnchor
	}
	if links[n-1].Hash != hash {
		return 0, "", ErrUnknownAnchor
	}
	head, err := chain.VerifyFrom(chain.Bound, hash, links[n:])
	return uint64(len(links)), head, err
}

// Entries returns every record decoded, oldest first, after verifying the
// chain.
func (l *Log) Entries() ([]Evidence, error) {
	links := l.Links()
	if _, err := chain.Verify(chain.Bound, links); err != nil {
		return nil, err
	}
	out := make([]Evidence, len(links))
	for i, k := range links {
		e, err := DecodeEvidence(string(k.Body))
		if err != nil {
			return nil, fmt.Errorf("ingress: record %d: %w", i, err)
		}
		out[i] = e
	}
	return out, nil
}
