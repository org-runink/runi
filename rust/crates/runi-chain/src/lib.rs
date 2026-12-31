// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Makes a sequence of records tamper-evident: each record is sealed with a
//! hash that covers the record before it, so changing, moving or swapping
//! one breaks the chain at that point, and [`verify`] says where and how.
//!
//! It is for logs that must not be quietly rewritten: decisions taken on
//! someone's behalf, approvals, payments released, a cluster's self-healing
//! actions. The records are yours. You give this crate the bytes that stand
//! for a record (your canonical encoding), and it keeps the links:
//!
//! ```
//! use runi_chain::{bound, seal, verify};
//! let l1 = seal(bound, "", b"body 1".to_vec());
//! let l2 = seal(bound, &l1.hash, b"body 2".to_vec());
//! let head = verify(bound, &[l1, l2.clone()])?;
//! assert_eq!(head, l2.hash);
//! # Ok::<(), runi_chain::Break>(())
//! ```
//!
//! [`verify`] walks the links in order and stops at the first break,
//! reporting what kind it is:
//!
//! - [`Fault::Altered`]: a link's body no longer matches its hash. It was
//!   edited after it was sealed.
//! - [`Fault::Reordered`]: a link names, as the one before it, a link that is
//!   in the chain but somewhere else. Records were moved.
//! - [`Fault::Replaced`]: a link names, as the one before it, a hash that is
//!   not in the chain at all. The record it was sealed after was swapped out
//!   or removed.
//!
//! For a log that grows for ever, [`Chain`] appends in O(1) — one hash per
//! record — and its [`Checkpoint`] (the count of links and the head hash) is
//! a short line of text that can be stored or replicated elsewhere; a later
//! reader verifies only what was appended since with
//! [`Checkpoint::verify`], not the whole log from genesis.
//!
//! # Choosing a hasher
//!
//! [`bound`] hashes the previous link's hash together with the body, with a
//! domain prefix, so the link is part of what is sealed. Use it for new
//! chains. [`body_only`] hashes the body alone; use it only when your body
//! already carries the previous hash (for example as a `prev_hash` field in
//! the encoded record). With `body_only` and a body that does not carry it,
//! the hash does not bind the order, and `verify` can only catch a reorder
//! through the `prev` fields, which an editor can rewrite.
//!
//! # What it does not do
//!
//! It is tamper-EVIDENT, not tamper-proof, and nothing is signed. Whoever can
//! write the log can rewrite the whole chain consistently from any point on.
//! Removing the NEWEST records leaves a shorter chain that still verifies:
//! keep each new head somewhere the writer cannot change (another system, a
//! published digest) and compare against it.
//!
//! It does not encode your records: two encodings of the same record that
//! differ by one byte are different records. It keeps nothing: storage,
//! sequence numbers and concurrency are yours. It writes nothing to disk.
//!
//! SHA-256 is the RustCrypto `sha2` crate (0.10.9, MIT/Apache-2.0).

#![forbid(unsafe_code)]

use std::fmt;
use std::str::FromStr;

use sha2::{Digest, Sha256};

/// One sealed record: the caller's bytes, the hash of the link before it
/// (`""` for the first), and its own hash.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Link {
    /// The hash of the link this one was sealed after; `""` for the first.
    pub prev: String,
    /// This link's hash, lowercase hex.
    pub hash: String,
    /// The caller's bytes.
    pub body: Vec<u8>,
}

/// Computes a link's hash from the previous hash and the body.
pub type Hasher = fn(prev: &str, body: &[u8]) -> String;

/// Separates this crate's [`bound`] hashes from any other SHA-256 over the
/// same bytes.
const DOMAIN: &[u8] = b"runi/chain v1\x00";

fn hex(sum: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(sum.len() * 2);
    for &b in sum {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 15)] as char);
    }
    s
}

/// hex(sha256(domain, prev, 0x00, body)): the previous hash is part of what
/// is sealed. Use it for new chains.
pub fn bound(prev: &str, body: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(DOMAIN);
    h.update(prev.as_bytes());
    h.update([0u8]);
    h.update(body);
    hex(&h.finalize())
}

/// hex(sha256(body)). Use it only when `body` already carries the previous
/// hash; see the crate documentation.
pub fn body_only(_prev: &str, body: &[u8]) -> String {
    hex(&Sha256::digest(body))
}

/// The link that follows `prev`.
pub fn seal(h: Hasher, prev: &str, body: Vec<u8>) -> Link {
    Link {
        prev: prev.to_owned(),
        hash: h(prev, &body),
        body,
    }
}

/// How a chain broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fault {
    /// The body does not match the link's hash.
    Altered = 1,
    /// The link names another link of this chain as the one before it.
    Reordered = 2,
    /// The link names a hash that is not in this chain as the one before it.
    Replaced = 3,
}

/// "altered", "reordered" or "replaced".
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Fault::Altered => "altered",
            Fault::Reordered => "reordered",
            Fault::Replaced => "replaced",
        })
    }
}

/// [`verify`]'s error: the first link that does not hold, counted from 0
/// within the links given, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Break {
    /// The position of the link, from 0.
    pub index: usize,
    /// How it broke.
    pub fault: Fault,
}

impl fmt::Display for Break {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let i = self.index;
        match self.fault {
            Fault::Altered => write!(
                f,
                "chain: link {i} was altered: its body does not match its hash"
            ),
            Fault::Reordered => write!(
                f,
                "chain: link {i} is out of order: the link it was sealed after is elsewhere in the chain"
            ),
            Fault::Replaced => write!(
                f,
                "chain: link {i} does not follow the link before it: the record it was sealed after was replaced or removed"
            ),
        }
    }
}

impl std::error::Error for Break {}

/// Checks a whole chain, whose first link must follow `""`. It returns the
/// head hash (`""` for an empty chain) or the [`Break`] at the first link
/// that does not hold.
pub fn verify(h: Hasher, links: &[Link]) -> Result<String, Break> {
    verify_from(h, "", links)
}

/// Checks links that continue a chain whose last known hash is `root`: a
/// segment, or a chain checked against a head kept elsewhere.
pub fn verify_from(h: Hasher, root: &str, links: &[Link]) -> Result<String, Break> {
    let mut prev = root;
    for (i, l) in links.iter().enumerate() {
        if h(&l.prev, &l.body) != l.hash {
            return Err(Break {
                index: i,
                fault: Fault::Altered,
            });
        }
        if l.prev != prev {
            return Err(Break {
                index: i,
                fault: misplaced(links, i, &l.prev),
            });
        }
        prev = &l.hash;
    }
    Ok(prev.to_owned())
}

/// Tells a moved link from a swapped one: does the hash it was sealed after
/// belong to some other link of this chain?
fn misplaced(links: &[Link], at: usize, prev: &str) -> Fault {
    if links
        .iter()
        .enumerate()
        .any(|(j, o)| j != at && o.hash == prev)
    {
        Fault::Reordered
    } else {
        Fault::Replaced
    }
}

/// A point in a chain: how many links it has and the hash of the last. It
/// prints as `"<len>:<hash>"` and parses back from that, so it can be stored
/// or sent wherever a head must be kept out of the writer's reach.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Checkpoint {
    /// The number of links up to and including the head.
    pub len: u64,
    /// The head hash; `""` for the empty chain.
    pub hash: String,
}

impl Checkpoint {
    /// Checks `links` as the continuation of the chain at this checkpoint and
    /// returns the checkpoint after them. Only the new links are hashed; the
    /// [`Break`] index counts within `links`.
    pub fn verify(&self, h: Hasher, links: &[Link]) -> Result<Checkpoint, Break> {
        let hash = verify_from(h, &self.hash, links)?;
        Ok(Checkpoint {
            len: self.len + links.len() as u64,
            hash,
        })
    }
}

impl fmt::Display for Checkpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.len, self.hash)
    }
}

/// A [`Checkpoint`] text that does not parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadCheckpoint;

impl fmt::Display for BadCheckpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "chain: a checkpoint is \"<len>:<hex hash>\", with an empty hash only at length 0",
        )
    }
}

impl std::error::Error for BadCheckpoint {}

impl FromStr for Checkpoint {
    type Err = BadCheckpoint;
    fn from_str(s: &str) -> Result<Checkpoint, BadCheckpoint> {
        let (len, hash) = s.split_once(':').ok_or(BadCheckpoint)?;
        let len: u64 = len.parse().map_err(|_| BadCheckpoint)?;
        let hex_ok = hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex_ok || (len == 0) != hash.is_empty() {
            return Err(BadCheckpoint);
        }
        Ok(Checkpoint {
            len,
            hash: hash.to_owned(),
        })
    }
}

/// The writing end of a chain: it remembers only the head, so appending is
/// one hash, whatever the length.
#[derive(Clone, Debug)]
pub struct Chain {
    h: Hasher,
    head: Checkpoint,
}

impl Chain {
    /// An empty chain sealed with `h`.
    pub fn new(h: Hasher) -> Chain {
        Chain {
            h,
            head: Checkpoint::default(),
        }
    }

    /// A chain that continues from `head`, for a writer that restarts.
    pub fn resume(h: Hasher, head: Checkpoint) -> Chain {
        Chain { h, head }
    }

    /// Seals `body` after the head and makes it the new head.
    pub fn append(&mut self, body: Vec<u8>) -> Link {
        let l = seal(self.h, &self.head.hash, body);
        self.head.hash.clone_from(&l.hash);
        self.head.len += 1;
        l
    }

    /// The current head.
    pub fn head(&self) -> &Checkpoint {
        &self.head
    }
}
