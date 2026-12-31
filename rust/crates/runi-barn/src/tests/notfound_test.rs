// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;

use super::*;

/// keyFaults — fails get or list for chosen key or
/// prefix suffixes.
pub(crate) struct KeyFaults {
    inner: Arc<MemStore>,
    get_err: Mutex<HashMap<String, Error>>,
    list_err: Mutex<HashMap<String, Error>>,
}

impl KeyFaults {
    fn new(inner: Arc<MemStore>) -> Arc<Self> {
        Arc::new(KeyFaults {
            inner,
            get_err: Mutex::default(),
            list_err: Mutex::default(),
        })
    }
    fn fault(m: &Mutex<HashMap<String, Error>>, s: &str) -> Option<Error> {
        let m = m.lock().unwrap();
        m.iter()
            .find(|(suffix, _)| s.ends_with(suffix.as_str()))
            .map(|(_, e)| e.clone())
    }
    fn fail_get(&self, suffix: &str, e: Error) {
        self.get_err.lock().unwrap().insert(suffix.into(), e);
    }
    fn fail_list(&self, suffix: &str, e: Error) {
        self.list_err.lock().unwrap().insert(suffix.into(), e);
    }
}

impl Store for KeyFaults {
    fn put(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.inner.put(ctx, k, d)
    }
    fn put_if_absent(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.inner.put_if_absent(ctx, k, d)
    }
    fn delete(&self, ctx: &Context, k: &str) -> Result<()> {
        self.inner.delete(ctx, k)
    }
    fn get(&self, ctx: &Context, k: &str) -> Result<Vec<u8>> {
        if let Some(e) = Self::fault(&self.get_err, k) {
            return Err(e);
        }
        self.inner.get(ctx, k)
    }
    fn list(&self, ctx: &Context, p: &str) -> Result<Vec<String>> {
        if let Some(e) = Self::fault(&self.list_err, p) {
            return Err(e);
        }
        self.inner.list(ctx, p)
    }
}

/// checkpointed — a checkpoint at v10 with a hint,
/// two more commits, and a fresh reader that has read nothing.
fn checkpointed() -> (Arc<MemStore>, Arc<KeyFaults>, Table) {
    let ms = mem();
    let w = orders(&ms, TestClock::new().opts().checkpoint_interval(10));
    for i in 0..12u8 {
        put1(&w, &((b'a' + i) as char).to_string(), &[i]);
    }
    assert!(w.last_checkpoint_error().is_none());
    let kf = KeyFaults::new(ms.clone());
    let tb = open_on(
        kf.clone(),
        "orders",
        TestClock::new().opts().checkpoint_interval(10),
    )
    .unwrap();
    (ms, kf, tb)
}

fn want_rows(tb: &Table, n: usize) {
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), n);
}

fn not_found(msg: &str) -> Error {
    Error::new(ErrorKind::NotFound, msg)
}

#[test]
fn missing_hint_falls_back_to_listing() {
    let (_, kf, tb) = checkpointed();
    kf.fail_get("_checkpoint/_last", not_found("gone"));
    want_rows(&tb, 12);
}

#[test]
fn unreadable_hint_is_reported() {
    let (_, kf, tb) = checkpointed();
    kf.fail_get("_checkpoint/_last", err_io());
    assert!(is_io(&tb.latest(&ctx()).unwrap_err()));
}

#[test]
fn checkpoint_listing_failure_is_reported() {
    let (_, kf, tb) = checkpointed();
    kf.fail_list("_checkpoint/", err_io());
    assert!(is_io(&tb.snapshot(&ctx(), 11).unwrap_err()));
    kf.fail_get("_checkpoint/_last", not_found("gone"));
    assert!(is_io(&tb.latest(&ctx()).unwrap_err()));
}

#[test]
fn checkpoint_read_missing_versus_failing() {
    let (_, kf, tb) = checkpointed();
    kf.fail_get("_checkpoint/00000000000000000010.avro", not_found("gone"));
    want_rows(&tb, 12);

    let (_, kf, tb) = checkpointed();
    kf.fail_get("_checkpoint/00000000000000000010.avro", err_io());
    assert!(is_io(&tb.latest(&ctx()).unwrap_err()));
}

#[test]
fn checkpoint_write_hint_missing_versus_failing() {
    let ms = mem();
    let kf = KeyFaults::new(ms.clone());
    let tb = open_on(
        kf.clone(),
        "orders",
        TestClock::new().opts().checkpoint_interval(1),
    )
    .unwrap();
    put1(&tb, "a", b"1");
    assert!(tb.last_checkpoint_error().is_none());
    assert_eq!(tb.read_hint(&ctx()).unwrap(), Some(1));

    kf.fail_get("_checkpoint/_last", err_io());
    put1(&tb, "b", b"2"); // a checkpoint failure does not fail the commit
    assert!(is_io(
        &tb.last_checkpoint_error().expect("checkpoint error")
    ));
    let k = tb.last_key();
    let b = unsealed(&k, &ms.get(&ctx(), &k).unwrap());
    assert_eq!(b, b"1", "the hint must be left at 1");
}
