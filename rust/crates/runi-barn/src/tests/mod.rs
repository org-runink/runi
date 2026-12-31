// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Unit tests, one module per area, plus the tests for sealing and the file store.

use std::fmt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use runi_context::Context;
use runi_seal::{Kek, Sealer};

use crate::table::aad;
use crate::{Error, ErrorKind, MemStore, Options, Result, Row, Store, Table};

mod barn_test;
mod compat_test;
mod corrupt_test;
mod coverage2_test;
mod coverage_test;
mod deep_test;
mod example_test;
mod filestore_test;
mod final_test;
mod internals_test;
mod lastmile_test;
mod multitable_test;
mod notfound_test;
mod order_clock_test;
mod own_commit_test;
mod perf_test;
mod property_test;
mod read_path_test;
mod residue_test;
mod seal_test;
mod store_test;
mod total_test;

pub(crate) fn ctx() -> Context {
    Context::background()
}

/// The key ring every test table seals with.
pub(crate) fn kek() -> Kek {
    match Kek::from_bytes([42; 32], "barn-test") {
        Ok(k) => k,
        Err(e) => panic!("test kek: {e}"),
    }
}

/// Seals `plain` exactly as a table would store it under `key`.
pub(crate) fn sealed(key: &str, plain: &[u8]) -> Vec<u8> {
    kek().seal(&aad(key), plain).expect("seal")
}

/// Opens what a table stored under `key`.
pub(crate) fn unsealed(key: &str, blob: &[u8]) -> Vec<u8> {
    kek().open(&aad(key), blob).expect("open")
}

/// Replaces `key` with `plain`, sealed as the table would have sealed it, so a
/// corruption test reaches the decoder rather than stopping at the seal.
pub(crate) fn overwrite_sealed(ms: &MemStore, key: &str, plain: &[u8]) {
    ms.overwrite(key, &sealed(key, plain));
}

pub(crate) fn open_on(st: Arc<dyn Store>, table: &str, opts: Options) -> Result<Table> {
    Table::open_arc(st, Arc::new(kek()), "acme", table, opts)
}

pub(crate) fn mem() -> Arc<MemStore> {
    Arc::new(MemStore::new())
}

/// newTable.
pub(crate) fn new_table(opts: Options) -> (Table, Arc<MemStore>) {
    let st = mem();
    let tb = open_on(st.clone(), "events", opts).expect("open");
    (tb, st)
}

pub(crate) fn orders(st: &Arc<MemStore>, opts: Options) -> Table {
    open_on(st.clone(), "orders", opts).expect("open")
}

pub(crate) fn row(k: &str, v: &[u8]) -> Row {
    Row::new(k, v)
}

pub(crate) fn put1(tb: &Table, k: &str, v: &[u8]) -> i64 {
    tb.put(&ctx(), &[row(k, v)]).expect("put")
}

/// clock — a hand-wound clock; every reading is
/// distinct (+1 ms), and `advance` jumps it.
#[derive(Clone)]
pub(crate) struct TestClock(Arc<Mutex<SystemTime>>);

impl TestClock {
    pub(crate) fn new() -> Self {
        // 2026-01-01T00:00:00Z
        TestClock(Arc::new(Mutex::new(
            UNIX_EPOCH + Duration::from_secs(1_767_225_600),
        )))
    }
    pub(crate) fn now(&self) -> SystemTime {
        let mut t = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *t += Duration::from_millis(1);
        *t
    }
    pub(crate) fn advance(&self, d: Duration) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) += d;
    }
    pub(crate) fn opts(&self) -> Options {
        let c = self.clone();
        Options::default().clock(move || c.now())
    }
}

/// logKey (table acme/orders).
pub(crate) fn log_key(v: i64) -> String {
    format!("tables/acme/orders/_log/{v:020}.json")
}

/// twoCommits.
pub(crate) fn two_commits() -> (Arc<MemStore>, TestClock) {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts());
    for k in ["a", "b"] {
        put1(&tb, k, k.as_bytes());
    }
    (ms, ck)
}

/// errIO, as a store's own error type.
#[derive(Debug)]
pub(crate) struct ErrIo;
impl fmt::Display for ErrIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("object store unavailable")
    }
}
impl std::error::Error for ErrIo {}

pub(crate) fn err_io() -> Error {
    Error::with_source(ErrorKind::Store, ErrIo)
}

pub(crate) fn is_io(e: &Error) -> bool {
    e.find::<ErrIo>().is_some()
}

pub(crate) fn hook(
    f: impl Fn(&str) -> Result<()> + Send + Sync + 'static,
) -> Option<crate::store::FailHook> {
    Some(Arc::new(f))
}

/// faultStore — fails the trip-th eligible call.
pub(crate) struct FaultStore {
    pub(crate) inner: Arc<dyn Store>,
    pub(crate) method: &'static str,
    trip: AtomicI64,
    n: AtomicI64,
}

impl FaultStore {
    pub(crate) fn new(inner: Arc<dyn Store>, method: &'static str) -> Arc<Self> {
        Arc::new(FaultStore {
            inner,
            method,
            trip: AtomicI64::new(0),
            n: AtomicI64::new(0),
        })
    }
    pub(crate) fn arm(&self, trip: i64) {
        self.n.store(0, Ordering::SeqCst);
        self.trip.store(trip, Ordering::SeqCst);
    }
    pub(crate) fn count(&self) -> i64 {
        self.n.load(Ordering::SeqCst)
    }
    fn hit(&self, method: &str) -> bool {
        if !self.method.is_empty() && self.method != method {
            return false;
        }
        let n = self.n.fetch_add(1, Ordering::SeqCst) + 1;
        let trip = self.trip.load(Ordering::SeqCst);
        trip != 0 && n == trip
    }
}

impl Store for FaultStore {
    fn put(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        if self.hit("Put") {
            return Err(err_io());
        }
        self.inner.put(ctx, k, d)
    }
    fn put_if_absent(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        if self.hit("PutIfAbsent") {
            return Err(err_io());
        }
        self.inner.put_if_absent(ctx, k, d)
    }
    fn get(&self, ctx: &Context, k: &str) -> Result<Vec<u8>> {
        if self.hit("Get") {
            return Err(err_io());
        }
        self.inner.get(ctx, k)
    }
    fn list(&self, ctx: &Context, p: &str) -> Result<Vec<String>> {
        if self.hit("List") {
            return Err(err_io());
        }
        self.inner.list(ctx, p)
    }
    fn delete(&self, ctx: &Context, k: &str) -> Result<()> {
        if self.hit("Delete") {
            return Err(err_io());
        }
        self.inner.delete(ctx, k)
    }
}

/// A test PRNG (splitmix64): property tests need reproducible streams, not
/// any particular generator's sequence.
pub(crate) struct Rng(u64);
impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed)
    }
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub(crate) fn intn(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}
