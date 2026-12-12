// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

/// brokenBody: a store whose get returns a reader whose body
/// fails mid-stream; a Rust store returns the whole object or an error, so
/// the equivalent is a get that found the object and failed reading it.
struct BrokenBody(Arc<MemStore>);

impl Store for BrokenBody {
    fn put(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.0.put(ctx, k, d)
    }
    fn put_if_absent(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.0.put_if_absent(ctx, k, d)
    }
    fn list(&self, ctx: &Context, p: &str) -> Result<Vec<String>> {
        self.0.list(ctx, p)
    }
    fn delete(&self, ctx: &Context, k: &str) -> Result<()> {
        self.0.delete(ctx, k)
    }
    fn get(&self, ctx: &Context, k: &str) -> Result<Vec<u8>> {
        let b = self.0.get(ctx, k)?;
        if !k.contains("/data/") {
            return Ok(b);
        }
        Err(Error::io(
            k,
            std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "connection reset mid-body",
            ),
        ))
    }
}

#[test]
fn scan_fails_when_a_data_file_body_breaks() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts());
    for k in ["a", "b"] {
        put1(&tb, k, k.as_bytes());
    }
    let tb2 = open_on(Arc::new(BrokenBody(ms)), "orders", ck.opts()).unwrap();
    assert!(tb2.scan(&ctx(), "").is_err());
}

// And the other way a body breaks: the bytes arrive, but cut short. The seal
// refuses a truncated object, whatever was left out.
#[test]
fn scan_fails_when_a_data_file_body_is_cut_short() {
    let ms = mem();
    let tb = orders(&ms, Options::default());
    put1(&tb, "a", b"a");
    for k in ms.list(&ctx(), "tables/acme/orders/data/").unwrap() {
        let b = ms.get(&ctx(), &k).unwrap();
        ms.overwrite(&k, &b[..b.len() - 1]);
    }
    let err = orders(&ms, Options::default())
        .scan(&ctx(), "")
        .unwrap_err();
    assert!(err.is(ErrorKind::Corrupt), "{err:?}");
}

#[test]
fn vacuum_stops_on_a_contradictory_log() {
    let (ms, ck) = two_commits();
    let tb = orders(&ms, ck.opts());
    put1(&tb, "c", b"c");
    overwrite_sealed(
        &ms,
        &log_key(3),
        br#"{"version":3,"parent":2,"ts":1,"writer":"x","add":[],"remove":["data/phantom.avro"],"op":"append"}"#,
    );
    ck.advance(Duration::from_secs(48 * 3600));
    let tb2 = orders(&ms, ck.opts());
    assert!(tb2.vacuum(&ctx(), Duration::from_secs(3600)).is_err());
}

#[test]
fn checkpoint_listing_a_future_version_is_rejected() {
    let tb = orders(&mem(), TestClock::new().opts());
    for i in 0..3 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    let s = tb.load_state(&ctx(), Some(2)).unwrap();
    let mut doctored = (*s).clone();
    if let Some(f) = doctored.files.values_mut().next() {
        f.version = s.version + 99;
    }
    tb.write_checkpoint(&ctx(), &doctored).unwrap();
    let err = tb.read_checkpoint(&ctx(), s.version, 1).unwrap_err();
    assert!(err.is(ErrorKind::Corrupt), "{err:?}");
}

#[test]
fn write_data_file_reports_encode_failure() {
    let tb = orders(&mem(), TestClock::new().opts());
    tb.hooks.fail_encode_rows.store(true, Ordering::SeqCst);
    assert!(tb.put(&ctx(), &[row("a", b"1")]).is_err());
    assert_eq!(tb.version(&ctx()).unwrap(), 0);
}

#[test]
fn write_checkpoint_reports_encode_failure() {
    let tb = orders(&mem(), TestClock::new().opts().checkpoint_interval(1));
    put1(&tb, "a", b"1");
    tb.hooks.fail_encode_cp.store(true, Ordering::SeqCst);
    let s = tb.load_state(&ctx(), None).unwrap();
    assert!(tb.write_checkpoint(&ctx(), &s).is_err());
}

#[test]
fn vacuum_validates_history_that_reads_skip() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().checkpoint_interval(1));
    for i in 0..6 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    overwrite_sealed(
        &ms,
        &log_key(2),
        br#"{"version":2,"parent":1,"ts":1,"writer":"x","add":[],"remove":["data/phantom.avro"],"op":"append"}"#,
    );
    let tb2 = orders(&ms, ck.opts());
    tb2.scan(&ctx(), "")
        .expect("a read should not have noticed");
    ck.advance(Duration::from_secs(48 * 3600));
    assert!(tb2.vacuum(&ctx(), Duration::from_secs(3600)).is_err());
}

#[test]
fn compact_stops_if_cancelled_while_waiting_to_replan() {
    let ck = TestClock::new();
    let ms = mem();
    let tb = orders(&ms, ck.opts().compaction(1 << 20, 0.0).max_attempts(5));
    let other = Arc::new(orders(&ms, ck.opts().compaction(1 << 20, 0.0)));
    for i in 0..8 {
        put1(&tb, &format!("k{i}"), b"v");
    }
    let (cctx, cancel) = ctx().with_cancel();
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (ms2, o, f) = (ms.clone(), other.clone(), fired.clone());
    ms.set_fail_put_if_absent(hook(move |key| {
        if f.load(Ordering::SeqCst) || !key.contains("_log/") {
            return Ok(());
        }
        f.store(true, Ordering::SeqCst);
        let saved = ms2.fail_hook();
        ms2.set_fail_put_if_absent(None);
        let _ = o.compact(&ctx());
        ms2.set_fail_put_if_absent(saved);
        cancel.cancel();
        Ok(())
    }));
    let res = tb.compact(&cctx);
    ms.set_fail_put_if_absent(None);
    // A conflict or a cancellation are both acceptable; a wrong table is not.
    if let Err(e) = res {
        assert!(
            e.is(ErrorKind::Canceled) || e.is(ErrorKind::Conflict),
            "unexpected {e:?}"
        );
    }
    assert_eq!(tb.scan(&ctx(), "").unwrap().len(), 8);
}
