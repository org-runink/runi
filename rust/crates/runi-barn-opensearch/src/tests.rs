// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The indexer against a fake OpenSearch served over a real TCP socket (so the
//! bundled `ureq` client is exercised end to end) and against scripted
//! clients (for faults that are easier to force than to provoke).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use runi_barn::{Change, MemStore, Options, Record, Row, Table};
use runi_context::Context;
use runi_seal::Kek;
use serde_json::{Value, json};

use super::*;

// ---------------------------------------------------------------- fake server

#[derive(Default)]
struct State {
    /// id -> (external version, document; `None` is a delete tombstone)
    docs: HashMap<String, (i64, Option<Value>)>,
    seen: Vec<Seen>,
    script: VecDeque<Step>,
    /// ids refused for good with a 400
    reject: HashSet<String>,
    /// ids refused once with a 429, then cleared
    reject_once_429: HashSet<String>,
}

#[derive(Debug, Clone)]
struct Seen {
    path: String,
    auth: Option<String>,
    content_type: Option<String>,
    /// the action ids in request order
    ids: Vec<String>,
}

enum Step {
    /// Answer the whole request with this status (and `Retry-After`).
    Status(u16, Option<u64>),
    /// Process the request, but refuse these ids once with 429.
    Reject429(Vec<&'static str>),
}

struct Fake {
    url: String,
    state: Arc<Mutex<State>>,
}

impl Fake {
    fn start() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let state = Arc::new(Mutex::new(State::default()));
        let st = state.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let st = st.clone();
                std::thread::spawn(move || {
                    let _ = handle(conn, &st);
                });
            }
        });
        Fake { url, state }
    }

    fn script(&self, steps: Vec<Step>) {
        self.state.lock().unwrap().script.extend(steps);
    }

    fn reject(&self, ids: &[&str]) {
        self.state
            .lock()
            .unwrap()
            .reject
            .extend(ids.iter().map(|s| (*s).to_owned()));
    }

    fn seen(&self) -> Vec<Seen> {
        self.state.lock().unwrap().seen.clone()
    }

    fn doc(&self, id: &str) -> Option<Value> {
        self.state
            .lock()
            .unwrap()
            .docs
            .get(id)
            .and_then(|(_, d)| d.clone())
    }

    fn version_of(&self, id: &str) -> Option<i64> {
        self.state.lock().unwrap().docs.get(id).map(|(v, _)| *v)
    }

    fn live_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .state
            .lock()
            .unwrap()
            .docs
            .iter()
            .filter(|(_, (_, d))| d.is_some())
            .map(|(k, _)| k.clone())
            .collect();
        v.sort();
        v
    }
}

fn handle(mut conn: TcpStream, state: &Arc<Mutex<State>>) -> std::io::Result<()> {
    let mut r = BufReader::new(conn.try_clone()?);
    let mut request_line = String::new();
    r.read_line(&mut request_line)?;
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_owned();
    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let mut line = String::new();
        r.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;

    let lines: Vec<Value> = body
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).expect("ndjson"))
        .collect();
    // (op, id, version, doc)
    let mut ops: Vec<(String, String, i64, Option<Value>)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (op, meta) = lines[i].as_object().unwrap().iter().next().unwrap();
        let id = meta["_id"].as_str().unwrap().to_owned();
        assert_eq!(
            meta["version_type"], "external",
            "every write must be externally versioned"
        );
        let version = meta["version"].as_i64().unwrap();
        let doc = if op == "index" {
            i += 1;
            Some(lines[i].clone())
        } else {
            None
        };
        ops.push((op.clone(), id, version, doc));
        i += 1;
    }

    let mut st = state.lock().unwrap();
    st.seen.push(Seen {
        path,
        auth: headers.get("authorization").cloned(),
        content_type: headers.get("content-type").cloned(),
        ids: ops.iter().map(|o| o.1.clone()).collect(),
    });
    match st.script.pop_front() {
        Some(Step::Status(code, retry_after)) => {
            drop(st);
            return respond(&mut conn, code, retry_after, b"{\"error\":\"scripted\"}");
        }
        Some(Step::Reject429(ids)) => st
            .reject_once_429
            .extend(ids.into_iter().map(str::to_owned)),
        None => {}
    }

    let mut items = Vec::new();
    let mut errors = false;
    for (op, id, version, doc) in ops {
        let (status, result, err): (u16, &str, Option<(&str, &str)>) =
            if op == "index" && st.reject_once_429.remove(&id) {
                (
                    429,
                    "",
                    Some(("es_rejected_execution_exception", "queue full")),
                )
            } else if op == "index" && st.reject.contains(&id) {
                (
                    400,
                    "",
                    Some(("mapper_parsing_exception", "failed to parse")),
                )
            } else {
                match st.docs.get(&id).map(|(v, d)| (*v, d.is_some())) {
                    Some((cur, _)) if cur >= version => (
                        409,
                        "",
                        Some((
                            "version_conflict_engine_exception",
                            "version conflict, current version is higher or equal",
                        )),
                    ),
                    existing => {
                        if op == "index" {
                            st.docs.insert(id.clone(), (version, doc));
                            (
                                if matches!(existing, Some((_, true))) {
                                    200
                                } else {
                                    201
                                },
                                "created",
                                None,
                            )
                        } else {
                            st.docs.insert(id.clone(), (version, None));
                            if matches!(existing, Some((_, true))) {
                                (200, "deleted", None)
                            } else {
                                (404, "not_found", None)
                            }
                        }
                    }
                }
            };
        errors |= err.is_some();
        let mut item = json!({"_index": "x", "_id": id, "status": status});
        if !result.is_empty() {
            item["result"] = json!(result);
        }
        if let Some((t, reason)) = err {
            item["error"] = json!({"type": t, "reason": reason});
        }
        items.push(json!({ op: item }));
    }
    drop(st);
    let out = serde_json::to_vec(&json!({"took": 1, "errors": errors, "items": items})).unwrap();
    respond(&mut conn, 200, None, &out)
}

fn respond(
    conn: &mut TcpStream,
    code: u16,
    retry_after: Option<u64>,
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(s) = retry_after {
        head.push_str(&format!("Retry-After: {s}\r\n"));
    }
    head.push_str("\r\n");
    conn.write_all(head.as_bytes())?;
    conn.write_all(body)?;
    conn.flush()
}

// -------------------------------------------------------------------- helpers

fn ctx() -> Context {
    Context::background()
}

fn table() -> Table {
    let kek = Kek::from_bytes([9; 32], "os-test").expect("kek");
    Table::open(MemStore::new(), kek, "acme", "orders", Options::default()).expect("open")
}

fn chg(key: &str, payload: &[u8], version: i64, ord: i64) -> Change {
    Change {
        record: Record {
            key: key.to_owned(),
            payload: payload.to_vec(),
            version,
            ts: SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_000),
        },
        ord,
        deleted: false,
    }
}

fn del(key: &str, version: i64, ord: i64) -> Change {
    Change {
        deleted: true,
        record: Record {
            payload: Vec::new(),
            ..chg(key, b"", version, ord).record
        },
        ..chg(key, b"", version, ord)
    }
}

fn indexer(fake: &Fake) -> Indexer {
    Indexer::with_ureq(Config::new(&fake.url, "orders")).expect("indexer")
}

type Sleeps = Arc<Mutex<Vec<Duration>>>;

fn recording(ix: Indexer) -> (Indexer, Sleeps) {
    let sleeps: Sleeps = Arc::default();
    let s = sleeps.clone();
    (ix.with_sleeper(move |d| s.lock().unwrap().push(d)), sleeps)
}

// ---------------------------------------------------------------------- tests

#[test]
fn a_table_is_indexed_end_to_end_over_http() {
    let fake = Fake::start();
    let t = table();
    t.put(
        &ctx(),
        &[
            Row::new("a", r#"{"n":1}"#),
            Row::new("b", "plain text"),
            Row::new("c", vec![0xff, 0xfe, 0x01]),
        ],
    )
    .unwrap();
    t.put(&ctx(), &[Row::new("a", r#"{"n":2}"#)]).unwrap();
    t.delete(&ctx(), &["b"]).unwrap();

    let rep = indexer(&fake).sync(&ctx(), &t, "", 0).unwrap();
    assert!(rep.is_complete(), "{rep:?}");
    assert_eq!(rep.read, 5);
    assert_eq!(rep.indexed, 4);
    assert_eq!(rep.deleted, 1);
    assert_eq!(rep.already_applied, 0);
    assert_eq!(rep.applied_through, 3);

    assert_eq!(
        fake.live_ids(),
        vec!["a".to_owned(), "c".to_owned()],
        "b was deleted"
    );
    let a = fake.doc("a").unwrap();
    assert_eq!(a["value"], json!({"n": 2}), "the newest write won");
    assert_eq!(a["key"], "a");
    assert_eq!(a["barn_version"], 2);
    assert_eq!(fake.doc("c").unwrap()["payload_b64"], "//4B");
    assert_eq!(fake.version_of("a"), external_version(2, 0));

    let seen = fake.seen();
    assert_eq!(seen.len(), 1, "one bulk call for five changes");
    assert_eq!(seen[0].path, "/_bulk");
    assert_eq!(
        seen[0].content_type.as_deref(),
        Some("application/x-ndjson")
    );
}

#[test]
fn text_and_binary_payloads_have_their_own_fields() {
    let d = default_document(&chg("k", b"hello", 1, 0)).unwrap();
    assert_eq!(d["text"], "hello");
    assert!(d.get("value").is_none() && d.get("payload_b64").is_none());
    let d = default_document(&chg("k", br#"{"x":[1,2]}"#, 1, 0)).unwrap();
    assert_eq!(d["value"], json!({"x": [1, 2]}));
    // A JSON scalar is text, not an object: it must not break a mapping.
    let d = default_document(&chg("k", b"42", 1, 0)).unwrap();
    assert_eq!(d["text"], "42");
    assert_eq!(d["ts_ms"], 1_700_000_000_000u64);
}

#[test]
fn replaying_the_feed_changes_nothing() {
    let fake = Fake::start();
    let t = table();
    t.put(&ctx(), &[Row::new("a", "1"), Row::new("b", "2")])
        .unwrap();
    t.delete(&ctx(), &["b"]).unwrap();
    let ix = indexer(&fake);
    let first = ix.sync(&ctx(), &t, "", 0).unwrap();
    assert!(first.is_complete());
    let before = (fake.live_ids(), fake.version_of("a"), fake.version_of("b"));

    // From the start again, as after a crash that lost the cursor.
    let again = ix.sync(&ctx(), &t, "", 0).unwrap();
    assert!(again.is_complete(), "{again:?}");
    assert_eq!(again.indexed + again.deleted, 0, "nothing is written twice");
    assert_eq!(again.already_applied, again.read, "every change was a 409");
    assert_eq!(
        before,
        (fake.live_ids(), fake.version_of("a"), fake.version_of("b"))
    );
    assert_eq!(
        fake.live_ids(),
        vec!["a".to_owned()],
        "the delete was not undone by replaying older writes"
    );
}

#[test]
fn an_older_write_cannot_overwrite_a_newer_one() {
    let fake = Fake::start();
    let ix = indexer(&fake);
    let rep = ix.index_changes(&ctx(), &[chg("k", b"new", 5, 0)], 0, 5);
    assert!(rep.is_complete());
    let rep = ix.index_changes(&ctx(), &[chg("k", b"old", 2, 0)], 0, 2);
    assert_eq!(rep.already_applied, 1);
    assert_eq!(fake.doc("k").unwrap()["text"], "new");
}

#[test]
fn the_cursor_moves_forward_and_only_new_rows_are_sent() {
    let fake = Fake::start();
    let t = table();
    t.put(&ctx(), &[Row::new("a", "1")]).unwrap();
    let ix = indexer(&fake);
    let r1 = ix.sync(&ctx(), &t, "", 0).unwrap();
    assert_eq!((r1.indexed, r1.applied_through), (1, 1));

    t.put(&ctx(), &[Row::new("d", "4")]).unwrap();
    let r2 = ix.sync(&ctx(), &t, "", r1.applied_through).unwrap();
    assert_eq!((r2.read, r2.indexed, r2.applied_through), (1, 1, 2));
    let r3 = ix.sync(&ctx(), &t, "", r2.applied_through).unwrap();
    assert_eq!(
        (r3.read, r3.applied_through),
        (0, 2),
        "an idle table sends nothing"
    );
    assert_eq!(fake.seen().len(), 2, "no request for an empty feed");
}

#[test]
fn a_prefix_selects_rows() {
    let fake = Fake::start();
    let t = table();
    t.put(&ctx(), &[Row::new("eu/1", "x"), Row::new("us/1", "y")])
        .unwrap();
    let rep = indexer(&fake).sync(&ctx(), &t, "eu/", 0).unwrap();
    assert_eq!(rep.indexed, 1);
    assert_eq!(fake.live_ids(), vec!["eu/1".to_owned()]);
}

#[test]
fn a_whole_request_that_fails_is_retried_with_backoff_and_retry_after() {
    let fake = Fake::start();
    fake.script(vec![Step::Status(429, Some(1)), Step::Status(503, None)]);
    let (ix, sleeps) = recording(indexer(&fake));
    let rep = ix.index_changes(&ctx(), &[chg("a", b"1", 1, 0), chg("b", b"2", 1, 1)], 0, 1);
    assert!(rep.is_complete(), "{rep:?}");
    assert_eq!(rep.retried_requests, 2);
    assert_eq!(rep.indexed, 2);
    assert_eq!(fake.seen().len(), 3);

    let s = sleeps.lock().unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(
        s[0],
        Duration::from_secs(1),
        "Retry-After is honoured when it is longer than the backoff"
    );
    // Second retry: 200 ms doubled once = 400 ms, jittered by +-25%.
    assert!(
        s[1] >= Duration::from_millis(300) && s[1] <= Duration::from_millis(500),
        "backoff {:?}",
        s[1]
    );
}

#[test]
fn only_the_rows_a_response_rejected_are_sent_again() {
    let fake = Fake::start();
    fake.script(vec![Step::Reject429(vec!["k2"])]);
    let (ix, sleeps) = recording(indexer(&fake));
    let rep = ix.index_changes(
        &ctx(),
        &[
            chg("k1", b"1", 1, 0),
            chg("k2", b"2", 1, 1),
            chg("k3", b"3", 1, 2),
        ],
        0,
        1,
    );
    assert!(rep.is_complete(), "{rep:?}");
    assert_eq!(
        (rep.indexed, rep.retried_items, rep.retried_requests),
        (3, 1, 0)
    );
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].ids, vec!["k1", "k2", "k3"]);
    assert_eq!(
        seen[1].ids,
        vec!["k2"],
        "the retry carries only the rejected row"
    );
    assert_eq!(sleeps.lock().unwrap().len(), 1);
    assert_eq!(fake.live_ids(), vec!["k1", "k2", "k3"]);
}

#[test]
fn a_row_refused_for_good_is_reported_and_does_not_block_the_rest() {
    let fake = Fake::start();
    fake.reject(&["bad"]);
    let rep = indexer(&fake).index_changes(
        &ctx(),
        &[
            chg("ok1", b"1", 1, 0),
            chg("bad", b"2", 2, 0),
            chg("ok2", b"3", 3, 0),
        ],
        0,
        3,
    );
    assert_eq!(rep.indexed, 2, "the rows around the bad one were written");
    assert_eq!(rep.failed.len(), 1);
    let f = &rep.failed[0];
    assert_eq!((f.key.as_str(), f.version, f.status), ("bad", 2, 400));
    assert_eq!(f.kind, "mapper_parsing_exception");
    assert!(!rep.is_complete());
    assert!(rep.stopped.is_none(), "a poison row does not stop the run");
    assert_eq!(
        rep.applied_through, 1,
        "resume below the failed row's version"
    );
    assert_eq!(fake.live_ids(), vec!["ok1", "ok2"]);
}

#[test]
fn a_refusal_of_the_whole_request_stops_the_run_without_retrying() {
    let fake = Fake::start();
    fake.script(vec![Step::Status(401, None)]);
    let (ix, sleeps) = recording(indexer(&fake));
    let rep = ix.index_changes(&ctx(), &[chg("a", b"1", 4, 0), chg("b", b"2", 5, 0)], 3, 5);
    assert!(
        rep.stopped
            .as_deref()
            .is_some_and(|s| s.starts_with("HTTP 401")),
        "{:?}",
        rep.stopped
    );
    assert_eq!(fake.seen().len(), 1, "a 401 is not retried");
    assert!(sleeps.lock().unwrap().is_empty());
    assert_eq!(rep.failed.len(), 2);
    assert!(
        rep.failed
            .iter()
            .all(|f| f.status == 401 && f.kind == "http_error")
    );
    assert_eq!(rep.applied_through, 3, "nothing moved");
}

#[test]
fn retries_run_out_and_the_run_stops() {
    let fake = Fake::start();
    fake.script((0..4).map(|_| Step::Status(503, None)).collect());
    let cfg = Config::new(&fake.url, "orders").max_retries(2);
    let (ix, sleeps) = recording(Indexer::with_ureq(cfg).unwrap());
    let rep = ix.index_changes(&ctx(), &[chg("a", b"1", 1, 0)], 0, 1);
    assert_eq!(fake.seen().len(), 3, "the first try and two retries");
    assert_eq!(sleeps.lock().unwrap().len(), 2);
    assert_eq!(rep.retried_requests, 2);
    assert!(
        rep.stopped.as_deref().unwrap().contains("after 3 attempts"),
        "{:?}",
        rep.stopped
    );
    assert_eq!(rep.failed[0].kind, "retries_exhausted");
    assert_eq!(rep.applied_through, 0);
}

#[test]
fn rows_rejected_as_overloaded_every_time_fail_after_the_retry_budget() {
    let fake = Fake::start();
    // 429 for k each time it is sent.
    struct Always429(Arc<Mutex<Vec<usize>>>);
    impl HttpClient for Always429 {
        fn post(&self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let n = req
                .body
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .count()
                / 2;
            self.0.lock().unwrap().push(n);
            let items: Vec<Value> = (0..n)
                .map(|_| json!({"index": {"status": 429, "error": {"type": "es_rejected_execution_exception", "reason": "q"}}}))
                .collect();
            Ok(HttpResponse {
                status: 200,
                body: serde_json::to_vec(&json!({"errors": true, "items": items})).unwrap(),
                retry_after: None,
            })
        }
    }
    let _ = &fake;
    let calls: Arc<Mutex<Vec<usize>>> = Arc::default();
    let (ix, _) = recording(
        Indexer::new(
            Config::new("http://x", "orders").max_retries(2),
            Always429(calls.clone()),
        )
        .unwrap(),
    );
    let rep = ix.index_changes(&ctx(), &[chg("a", b"1", 1, 0), chg("b", b"2", 2, 0)], 0, 2);
    assert_eq!(
        *calls.lock().unwrap(),
        vec![2, 2, 2],
        "first try plus two retries, same rows"
    );
    assert_eq!(rep.failed.len(), 2);
    assert!(
        rep.failed
            .iter()
            .all(|f| f.kind == "retries_exhausted" && f.status == 429)
    );
    assert_eq!(rep.applied_through, 0);
    assert!(
        rep.stopped.is_none(),
        "row-level overload is not a reason to stop"
    );
}

#[test]
fn a_transport_error_is_retried() {
    struct Flaky(Mutex<u32>);
    impl HttpClient for Flaky {
        fn post(&self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let mut n = self.0.lock().unwrap();
            *n += 1;
            if *n == 1 {
                return Err(TransportError("connection refused".into()));
            }
            let docs = req
                .body
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .count()
                / 2;
            let items: Vec<Value> = (0..docs)
                .map(|_| json!({"index": {"status": 201}}))
                .collect();
            Ok(HttpResponse {
                status: 200,
                body: serde_json::to_vec(&json!({"errors": false, "items": items})).unwrap(),
                retry_after: None,
            })
        }
    }
    let (ix, sleeps) =
        recording(Indexer::new(Config::new("http://x", "orders"), Flaky(Mutex::new(0))).unwrap());
    let rep = ix.index_changes(&ctx(), &[chg("a", b"1", 1, 0)], 0, 1);
    assert!(rep.is_complete(), "{rep:?}");
    assert_eq!((rep.indexed, rep.retried_requests), (1, 1));
    assert_eq!(sleeps.lock().unwrap().len(), 1);
}

#[test]
fn a_response_that_does_not_match_the_request_is_not_trusted() {
    let fake = Fake::start();
    // The scripted answer is a 200 whose body lists no items.
    struct Empty;
    impl HttpClient for Empty {
        fn post(&self, _: &HttpRequest) -> Result<HttpResponse, TransportError> {
            Ok(HttpResponse {
                status: 200,
                body: b"{}".to_vec(),
                retry_after: None,
            })
        }
    }
    let _ = &fake;
    let ix = Indexer::new(Config::new("http://x", "orders"), Empty).unwrap();
    let rep = ix.index_changes(&ctx(), &[chg("a", b"1", 1, 0)], 0, 1);
    assert_eq!(rep.indexed, 0);
    assert_eq!(rep.failed[0].kind, "malformed_response");
    assert!(rep.stopped.is_some());
    assert_eq!(rep.applied_through, 0);
}

#[test]
fn every_auth_scheme_sends_the_right_header_and_hides_its_secret() {
    for (auth, want) in [
        (
            Auth::Basic {
                user: "user".into(),
                password: "pass".into(),
            },
            Some("Basic dXNlcjpwYXNz"),
        ),
        (Auth::ApiKey("abc123".into()), Some("ApiKey abc123")),
        (Auth::Bearer("tok".into()), Some("Bearer tok")),
        (Auth::None, None),
    ] {
        let fake = Fake::start();
        let cfg = Config::new(&fake.url, "orders").auth(auth.clone());
        let dbg = format!("{cfg:?} {auth:?}");
        for secret in ["pass\"", "abc123", "tok\""] {
            assert!(!dbg.contains(secret), "Debug leaked {secret}: {dbg}");
        }
        let rep =
            Indexer::with_ureq(cfg)
                .unwrap()
                .index_changes(&ctx(), &[chg("a", b"1", 1, 0)], 0, 1);
        assert!(rep.is_complete());
        assert_eq!(fake.seen()[0].auth.as_deref(), want);
    }
}

#[test]
fn batches_are_cut_by_document_count() {
    let fake = Fake::start();
    let cfg = Config::new(&fake.url, "orders").batch_docs(2);
    let ix = Indexer::with_ureq(cfg).unwrap();
    let cs: Vec<Change> = (0..5).map(|i| chg(&format!("k{i}"), b"v", 1, i)).collect();
    let rep = ix.index_changes(&ctx(), &cs, 0, 1);
    assert_eq!(rep.indexed, 5);
    let sizes: Vec<usize> = fake.seen().iter().map(|s| s.ids.len()).collect();
    assert_eq!(sizes, vec![2, 2, 1]);
}

#[test]
fn a_batch_is_sent_once_it_reaches_the_size_limit() {
    let fake = Fake::start();
    let mut cfg = Config::new(&fake.url, "orders");
    cfg.batch_bytes = 300;
    let ix = Indexer::with_ureq(cfg).unwrap();
    let big = vec![b'x'; 1000];
    let rep = ix.index_changes(
        &ctx(),
        &[
            chg("a", b"1", 1, 0),
            chg("big", &big, 1, 1),
            chg("b", b"2", 1, 2),
        ],
        0,
        1,
    );
    assert_eq!(rep.indexed, 3);
    let ids: Vec<Vec<String>> = fake.seen().iter().map(|s| s.ids.clone()).collect();
    // "a" is small, so the batch keeps filling; "big" pushes it over the limit
    // and it is sent; "b" starts the next one.
    assert_eq!(
        ids,
        vec![vec!["a".to_owned(), "big".to_owned()], vec!["b".to_owned()]]
    );
}

#[test]
fn ids_that_cannot_be_sent_are_reported_not_sent() {
    let fake = Fake::start();
    let long = "k".repeat(MAX_ID_BYTES + 1);
    let rep = indexer(&fake).index_changes(
        &ctx(),
        &[chg(&long, b"1", 1, 0), chg("fits", b"2", 1 << 31, 0)],
        0,
        1 << 31,
    );
    assert!(
        fake.seen().is_empty(),
        "nothing valid to send, so no request"
    );
    let kinds: Vec<&str> = rep.failed.iter().map(|f| f.kind.as_str()).collect();
    assert_eq!(kinds, vec!["id_too_long", "version_overflow"]);
    assert!(rep.failed.iter().all(|f| f.status == 0));
    assert_eq!(rep.applied_through, 0);
}

#[test]
fn the_mapper_can_reshape_and_skip() {
    let fake = Fake::start();
    let ix = indexer(&fake).with_mapper(|c| {
        if c.record.key.starts_with("skip") {
            None
        } else {
            Some(json!({"id": c.record.key, "len": c.record.payload.len()}))
        }
    });
    let rep = ix.index_changes(
        &ctx(),
        &[chg("skip-1", b"zz", 1, 0), chg("keep", b"abc", 1, 1)],
        0,
        1,
    );
    assert_eq!((rep.skipped, rep.indexed), (1, 1));
    assert_eq!(fake.doc("keep").unwrap(), json!({"id": "keep", "len": 3}));
    assert!(fake.doc("skip-1").is_none());
}

#[test]
fn deleting_a_document_that_was_never_indexed_is_not_a_failure() {
    let fake = Fake::start();
    let rep = indexer(&fake).index_changes(&ctx(), &[del("ghost", 2, 0)], 0, 2);
    assert!(rep.is_complete(), "{rep:?}");
    assert_eq!(rep.deleted, 1, "a 404 on a delete means it is already gone");
}

#[test]
fn an_ended_context_stops_before_sending() {
    let fake = Fake::start();
    let (c, canceler) = Context::background().with_cancel();
    canceler.cancel();
    let rep = indexer(&fake).index_changes(&c, &[chg("a", b"1", 7, 0)], 6, 7);
    assert!(rep.stopped.as_deref().unwrap().starts_with("context ended"));
    assert!(fake.seen().is_empty());
    assert_eq!(rep.applied_through, 6);
}

#[test]
fn follow_picks_up_new_commits_until_the_context_ends() {
    let fake = Fake::start();
    let t = table();
    t.put(&ctx(), &[Row::new("a", "1")]).unwrap();
    let ix = indexer(&fake);
    let (c, canceler) = Context::background().with_cancel();
    let reports = Mutex::new(Vec::<SyncReport>::new());
    let cursor = std::thread::scope(|s| {
        let h = s.spawn(|| {
            ix.follow(&c, &t, "", 0, Duration::from_millis(30), |r| {
                reports.lock().unwrap().push(r.clone())
            })
        });
        // A commit made while it is following.
        std::thread::sleep(Duration::from_millis(150));
        t.put(&ctx(), &[Row::new("b", "2")]).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while fake.live_ids().len() < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        canceler.cancel();
        h.join().unwrap().unwrap()
    });
    assert_eq!(fake.live_ids(), vec!["a".to_owned(), "b".to_owned()]);
    assert_eq!(cursor, 2, "the returned cursor is the last applied version");
    let total: usize = reports.lock().unwrap().iter().map(|r| r.indexed).sum();
    assert_eq!(total, 2, "each row indexed exactly once while following");
}

#[test]
fn configuration_is_validated() {
    for (url, idx) in [
        ("search:9200", "ok"),
        ("http://h", ""),
        ("http://h", "Upper"),
        ("http://h", "_hidden"),
        ("http://h", "a/b"),
        ("http://h", "a b"),
    ] {
        assert!(
            matches!(
                Indexer::new(Config::new(url, idx), Empty0).err(),
                Some(Error::Config(_))
            ),
            "{url} {idx}"
        );
    }
    assert!(Indexer::new(Config::new("https://h:9200/", "orders-2026.12"), Empty0).is_ok());
    let mut c = Config::new("http://h", "x");
    c.batch_docs = 0;
    assert!(Indexer::new(c, Empty0).is_err());
    assert_eq!(
        Config::new("http://h/", "x")
            .refresh(Refresh::WaitFor)
            .bulk_url(),
        "http://h/_bulk?refresh=wait_for"
    );
    assert_eq!(
        Config::new("http://h", "x")
            .refresh(Refresh::Now)
            .bulk_url(),
        "http://h/_bulk?refresh=true"
    );
}

struct Empty0;
impl HttpClient for Empty0 {
    fn post(&self, _: &HttpRequest) -> Result<HttpResponse, TransportError> {
        Err(TransportError("unused".into()))
    }
}

#[test]
fn external_versions_keep_the_tables_total_order() {
    let v = |a, b| external_version(a, b).unwrap();
    assert!(v(1, 5) < v(2, 0));
    assert!(v(2, 0) < v(2, 1));
    assert!(v(2, (1 << 32) - 1) < v(3, 0));
    assert!(v(0, 0) == 0);
    assert!(external_version(1 << 31, 0).is_none());
    assert!(external_version(1, 1 << 32).is_none());
    assert!(external_version(-1, 0).is_none() && external_version(0, -1).is_none());
    assert!(
        v((1 << 31) - 1, (1 << 32) - 1) > 0,
        "the largest fits a positive i64"
    );
}

#[test]
fn base64_matches_the_rfc_vectors() {
    for (i, o) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64(i.as_bytes()), o);
    }
}
