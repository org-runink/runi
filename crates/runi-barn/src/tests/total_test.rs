// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::log::{FileEntry, OP_APPEND};
use crate::table::{Action, change_less};
use crate::{Change, Record};

fn mk(v: i64, ord: i64, key: &str) -> Change {
    Change {
        record: Record {
            key: key.into(),
            payload: Vec::new(),
            version: v,
            ts: UNIX_EPOCH,
        },
        ord,
        deleted: false,
    }
}

#[test]
fn change_ordering_is_total() {
    for (name, a, b, want) in [
        ("older version first", mk(1, 0, "k"), mk(2, 0, "k"), true),
        (
            "newer version not first",
            mk(2, 0, "k"),
            mk(1, 0, "k"),
            false,
        ),
        (
            "same version, lower Ord first",
            mk(1, 1, "k"),
            mk(1, 2, "k"),
            true,
        ),
        (
            "same version, higher Ord not first",
            mk(1, 2, "k"),
            mk(1, 1, "k"),
            false,
        ),
        (
            "same version and Ord, key decides",
            mk(1, 0, "a"),
            mk(1, 0, "b"),
            true,
        ),
        (
            "same version and Ord, key decides the other way",
            mk(1, 0, "b"),
            mk(1, 0, "a"),
            false,
        ),
        ("identical is not less", mk(1, 0, "a"), mk(1, 0, "a"), false),
    ] {
        assert_eq!(change_less(&a, &b), want, "{name}");
    }
    let (x, y) = (mk(1, 0, "a"), mk(1, 0, "b"));
    assert_ne!(change_less(&x, &y), change_less(&y, &x));
    assert!(!change_less(&x, &x));
}

#[test]
fn commit_refuses_an_unserialisable_entry() {
    let tb = orders(&mem(), TestClock::new().opts());
    tb.hooks.fail_marshal_log.store(true, Ordering::SeqCst);
    assert!(tb.put(&ctx(), &[row("a", b"1")]).is_err());
    assert_eq!(tb.version(&ctx()).unwrap(), 0);
}

// Here the
// entry is applied BEFORE it is written, so a refused action never reaches
// the store either.
#[test]
fn commit_refuses_an_action_it_cannot_apply() {
    let ms = mem();
    let tb = orders(&ms, TestClock::new().opts());
    put1(&tb, "seed", b"1");
    let f = |p: &str| FileEntry {
        path: p.into(),
        rows: 1,
        ..FileEntry::default()
    };
    for (name, add) in [
        (
            "the same file added twice",
            vec![f("data/dup.avro"), f("data/dup.avro")],
        ),
        ("a file outside data/", vec![f("../escape.avro")]),
    ] {
        let a = Action {
            op: OP_APPEND,
            add,
            ..Action::default()
        };
        assert!(tb.commit(&ctx(), &a).is_err(), "{name}");
    }
    assert_eq!(
        tb.version(&ctx()).unwrap(),
        1,
        "a refused action was published"
    );
}

/// compactRacer — a competing removal of exactly the
/// planned files, fired when the compaction writes its output.
struct CompactRacer {
    inner: Arc<MemStore>,
    armed: std::sync::atomic::AtomicBool,
    fired: std::sync::atomic::AtomicBool,
    remove: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Store for CompactRacer {
    fn put(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        self.inner.put(ctx, k, d)
    }
    fn put_if_absent(&self, ctx: &Context, k: &str, d: &[u8]) -> Result<()> {
        if self.armed.load(Ordering::SeqCst)
            && k.contains("/data/")
            && !self.fired.swap(true, Ordering::SeqCst)
            && let Some(f) = self.remove.lock().unwrap().as_ref()
        {
            f();
        }
        self.inner.put_if_absent(ctx, k, d)
    }
    fn get(&self, ctx: &Context, k: &str) -> Result<Vec<u8>> {
        self.inner.get(ctx, k)
    }
    fn list(&self, ctx: &Context, p: &str) -> Result<Vec<String>> {
        self.inner.list(ctx, p)
    }
    fn delete(&self, ctx: &Context, k: &str) -> Result<()> {
        self.inner.delete(ctx, k)
    }
}

#[test]
fn compact_stops_when_the_wait_between_plans_ends() {
    let ck = TestClock::new();
    let ms = mem();
    let racer = Arc::new(CompactRacer {
        inner: ms.clone(),
        armed: Default::default(),
        fired: Default::default(),
        remove: Mutex::new(None),
    });
    let tb = open_on(
        racer.clone(),
        "orders",
        ck.opts().compaction(1 << 20, 0.0).max_attempts(5),
    )
    .unwrap();
    let other = Arc::new(orders(&ms, ck.opts().compaction(1 << 20, 0.0)));
    for i in 0..8u8 {
        put1(&tb, &((b'a' + i) as char).to_string(), b"v");
    }
    let s = tb.load_state(&ctx(), None).unwrap();
    let paths: Vec<String> = s.sorted_files().iter().map(|f| f.path.clone()).collect();
    assert!(paths.len() >= 2);
    let o = other.clone();
    *racer.remove.lock().unwrap() = Some(Box::new(move || {
        let a = Action {
            op: OP_APPEND,
            remove: paths.clone(),
            ..Action::default()
        };
        o.commit(&ctx(), &a).expect("competing removal");
    }));
    racer.armed.store(true, Ordering::SeqCst);

    let waits = Arc::new(AtomicI64::new(0));
    let w = waits.clone();
    *tb.hooks.wait_between_plans.lock().unwrap() = Some(Box::new(move |_| {
        w.fetch_add(1, Ordering::SeqCst);
        Err(Error::from_context(runi_context::Error::Canceled))
    }));
    let err = tb.compact(&ctx()).unwrap_err();
    assert!(
        racer.fired.load(Ordering::SeqCst),
        "no conflict was created"
    );
    assert_eq!(waits.load(Ordering::SeqCst), 1);
    assert!(err.is(ErrorKind::Canceled), "{err:?}");
}
