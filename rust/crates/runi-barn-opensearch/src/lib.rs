// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Index a [Barn](runi_barn) table into OpenSearch.
//!
//! An [`Indexer`] reads a table's change feed
//! ([`Snapshot::changes_since`](runi_barn::Snapshot::changes_since)) and sends
//! it to OpenSearch through the `_bulk` API. It keeps no state of its own: the
//! caller holds a cursor (a Barn version) and the indexer returns the new one.
//!
//! ```no_run
//! use runi_barn::Table;
//! use runi_barn_opensearch::{Auth, Config, Indexer};
//! use runi_context::Context;
//!
//! # fn run(table: &Table) -> Result<(), Box<dyn std::error::Error>> {
//! let cfg = Config::new("https://search.internal:9200", "orders")
//!     .auth(Auth::ApiKey("…".into()));
//! let indexer = Indexer::with_ureq(cfg)?;
//! let ctx = Context::background();
//!
//! let mut cursor = 0; // 0 reads every row the table still holds
//! let report = indexer.sync(&ctx, table, "", cursor)?;
//! if report.is_complete() {
//!     cursor = report.applied_through; // persist this
//! } else {
//!     // report.failed lists rows OpenSearch refused; report.stopped says why
//!     // the run ended early. `applied_through` is still safe to resume from.
//! }
//! # let _ = cursor;
//! # Ok(()) }
//! ```
//!
//! # Replays are idempotent
//!
//! Every document is written with OpenSearch **external versioning**: the
//! document version is the row's position in the table's total order,
//! `(commit version << 32) | ordinal`. OpenSearch accepts a write only if its
//! version is higher than the stored one and answers `409` otherwise, so
//! sending a change twice, out of order, or after a crash changes nothing; a
//! `409` is counted in [`SyncReport::already_applied`], not as a failure.
//! A delete is a bulk `delete` with the tombstone's version, so a late replay
//! of an older write cannot bring the document back (within OpenSearch's
//! `index.gc_deletes` window, 60 seconds by default).
//!
//! # Partial failure
//!
//! A bulk call can succeed for some rows and fail for others. The indexer
//! retries a failed *request* (429, 5xx, no answer) with exponential backoff
//! and jitter, honouring `Retry-After`; it retries only the *rows* a
//! successful response rejected with 429 or 5xx; and it reports every row
//! refused for good (a mapping error, say) in [`SyncReport::failed`] without
//! blocking the rows after it. [`SyncReport::applied_through`] is the highest
//! Barn version below which every row is applied or already applied, so the
//! next run resumes there and nothing is lost.
//!
//! A refusal that applies to the whole request (401, 403, a malformed
//! request) stops the run at once: [`SyncReport::stopped`] says why.
//!
//! # Documents
//!
//! The default document has `key`, `barn_version`, `barn_ord`, `ts_ms` and
//! the payload as `value` (a JSON object), `text` (UTF-8) or `payload_b64`
//! (anything else). Use [`Indexer::with_mapper`] for another shape, or to
//! skip rows. The document id is the row key (at most 512 bytes).
//!
//! # Limits, stated
//!
//! The change feed is not a log: rows are not merged by key, and after a
//! compaction an overwritten intermediate row, or a delete whose rows were
//! compacted away, can be missing (see `Snapshot::changes_since`). The index
//! therefore converges to the table's current rows, not to every historical
//! write. This crate creates no index and no mapping; create them first.
//! `after = 0` reads every row the table still holds, which is also how to
//! rebuild an index.

#![forbid(unsafe_code)]

mod http;

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use runi_barn::{Change, Snapshot, Table};
use runi_context::Context;
use serde_json::{Value, json};

#[cfg(feature = "ureq-client")]
pub use http::UreqClient;
pub use http::{HttpClient, HttpRequest, HttpResponse, TransportError};

/// The longest document id OpenSearch accepts, in bytes.
pub const MAX_ID_BYTES: usize = 512;

/// How a request is authenticated. `Debug` never prints a secret.
#[derive(Clone, Default)]
pub enum Auth {
    /// No `Authorization` header (a cluster behind a proxy, or a test).
    #[default]
    None,
    /// HTTP basic.
    Basic {
        /// The user name.
        user: String,
        /// The password.
        password: String,
    },
    /// `Authorization: ApiKey <base64 id:key>`.
    ApiKey(String),
    /// `Authorization: Bearer <token>`.
    Bearer(String),
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::None => f.write_str("Auth::None"),
            Auth::Basic { user, .. } => {
                write!(f, "Auth::Basic {{ user: {user:?}, password: <redacted> }}")
            }
            Auth::ApiKey(_) => f.write_str("Auth::ApiKey(<redacted>)"),
            Auth::Bearer(_) => f.write_str("Auth::Bearer(<redacted>)"),
        }
    }
}

impl Auth {
    fn header(&self) -> Option<String> {
        match self {
            Auth::None => None,
            Auth::Basic { user, password } => Some(format!(
                "Basic {}",
                base64(format!("{user}:{password}").as_bytes())
            )),
            Auth::ApiKey(k) => Some(format!("ApiKey {k}")),
            Auth::Bearer(t) => Some(format!("Bearer {t}")),
        }
    }
}

/// When OpenSearch makes written documents searchable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Refresh {
    /// On its own schedule (the default; cheapest).
    #[default]
    Default,
    /// Immediately, on every bulk call (expensive).
    Now,
    /// Hold each bulk call until a refresh has happened.
    WaitFor,
}

/// Where and how to index.
#[derive(Debug, Clone)]
pub struct Config {
    /// The cluster base URL, such as `https://search.internal:9200`.
    pub endpoint: String,
    /// The index to write to. It must exist.
    pub index: String,
    /// Authentication.
    pub auth: Auth,
    /// The most documents in one bulk call (default 500).
    pub batch_docs: usize,
    /// The body size at which a batch is sent (default 5 MiB). Soft: a batch
    /// is sent as soon as it reaches this size, so it can exceed it by one
    /// document.
    pub batch_bytes: usize,
    /// How many times a failed request, or a rejected row, is retried
    /// (default 5).
    pub max_retries: u32,
    /// The first retry delay; each retry doubles it (default 200 ms).
    pub backoff_base: Duration,
    /// The longest retry delay, `Retry-After` aside (default 10 s).
    pub backoff_max: Duration,
    /// Refresh behaviour.
    pub refresh: Refresh,
}

impl Config {
    /// A configuration with the defaults above.
    pub fn new(endpoint: impl Into<String>, index: impl Into<String>) -> Self {
        Config {
            endpoint: endpoint.into(),
            index: index.into(),
            auth: Auth::None,
            batch_docs: 500,
            batch_bytes: 5 * 1024 * 1024,
            max_retries: 5,
            backoff_base: Duration::from_millis(200),
            backoff_max: Duration::from_secs(10),
            refresh: Refresh::Default,
        }
    }

    /// Sets the authentication.
    #[must_use]
    pub fn auth(mut self, auth: Auth) -> Self {
        self.auth = auth;
        self
    }

    /// Sets [`Config::batch_docs`].
    #[must_use]
    pub fn batch_docs(mut self, n: usize) -> Self {
        self.batch_docs = n;
        self
    }

    /// Sets [`Config::max_retries`].
    #[must_use]
    pub fn max_retries(mut self, n: u32) -> Self {
        self.max_retries = n;
        self
    }

    /// Sets [`Config::refresh`].
    #[must_use]
    pub fn refresh(mut self, r: Refresh) -> Self {
        self.refresh = r;
        self
    }

    fn validate(&self) -> Result<(), Error> {
        let bad = |m: &str| Err(Error::Config(m.to_owned()));
        if !(self.endpoint.starts_with("http://") || self.endpoint.starts_with("https://")) {
            return bad("endpoint must start with http:// or https://");
        }
        let i = self.index.as_str();
        if i.is_empty()
            || i.len() > 255
            || i.starts_with(['-', '_', '+'])
            || i == "."
            || i == ".."
            || i.chars().any(|c| {
                c.is_ascii_uppercase()
                    || matches!(
                        c,
                        '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | ',' | '#' | ':'
                    )
            })
        {
            return bad(
                "index name must be non-empty, lower case, and free of \\ / * ? \" < > | , # : and spaces, and must not start with - _ +",
            );
        }
        if self.batch_docs == 0 || self.batch_bytes == 0 {
            return bad("batch_docs and batch_bytes must be at least 1");
        }
        Ok(())
    }

    fn bulk_url(&self) -> String {
        let base = self.endpoint.trim_end_matches('/');
        match self.refresh {
            Refresh::Default => format!("{base}/_bulk"),
            Refresh::Now => format!("{base}/_bulk?refresh=true"),
            Refresh::WaitFor => format!("{base}/_bulk?refresh=wait_for"),
        }
    }
}

/// Why an indexer could not start or could not read the feed.
#[derive(Debug)]
pub enum Error {
    /// The configuration is unusable.
    Config(String),
    /// Reading the table failed.
    Feed(runi_barn::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Config(m) => write!(f, "runi-barn-opensearch: config: {m}"),
            Error::Feed(e) => write!(f, "runi-barn-opensearch: reading the change feed: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Feed(e) => Some(e),
            Error::Config(_) => None,
        }
    }
}

impl From<runi_barn::Error> for Error {
    fn from(e: runi_barn::Error) -> Self {
        Error::Feed(e)
    }
}

/// A row OpenSearch refused for good, or that could not be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemFailure {
    /// The row key (the document id).
    pub key: String,
    /// The Barn commit version of the change.
    pub version: i64,
    /// The change's ordinal within its commit.
    pub ord: i64,
    /// The HTTP status OpenSearch gave the row (or the whole request); 0 when
    /// the row was never sent.
    pub status: u16,
    /// OpenSearch's error type (`mapper_parsing_exception`, …), or a short
    /// code of this crate's (`id_too_long`, `version_overflow`,
    /// `retries_exhausted`).
    pub kind: String,
    /// OpenSearch's reason text. It can quote the field that failed.
    pub reason: String,
}

/// What one run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Changes read from the feed.
    pub read: usize,
    /// Documents written (created or updated).
    pub indexed: usize,
    /// Documents deleted.
    pub deleted: usize,
    /// Changes OpenSearch already had (409 on the external version): a replay.
    pub already_applied: usize,
    /// Changes the mapper chose to skip.
    pub skipped: usize,
    /// Whole requests sent again.
    pub retried_requests: u32,
    /// Rows sent again after a response rejected them with 429 or 5xx.
    pub retried_items: usize,
    /// Rows refused for good.
    pub failed: Vec<ItemFailure>,
    /// Every change at or below this Barn version is applied or already
    /// applied. Resume from here.
    pub applied_through: i64,
    /// Why the run ended before the end of the feed, if it did.
    pub stopped: Option<String>,
}

impl SyncReport {
    /// Whether every change was applied and the run reached the end.
    pub fn is_complete(&self) -> bool {
        self.failed.is_empty() && self.stopped.is_none()
    }
}

type Mapper = Arc<dyn Fn(&Change) -> Option<Value> + Send + Sync>;
type Sleeper = Arc<dyn Fn(Duration) + Send + Sync>;

/// Sends a table's changes to OpenSearch. Cheap to share by reference; it
/// holds no per-run state.
pub struct Indexer {
    cfg: Config,
    client: Arc<dyn HttpClient>,
    mapper: Mapper,
    sleep: Sleeper,
}

/// One change, rendered for the bulk body.
struct Item {
    key: String,
    version: i64,
    ord: i64,
    delete: bool,
    /// The action line, and for an index the document line, each ending `\n`.
    lines: Vec<u8>,
}

enum Outcome {
    Done,
    Conflict,
    Retry,
    Fail(u16, String, String),
}

impl Indexer {
    /// An indexer that sends through `client`.
    pub fn new(cfg: Config, client: impl HttpClient + 'static) -> Result<Self, Error> {
        cfg.validate()?;
        Ok(Indexer {
            cfg,
            client: Arc::new(client),
            mapper: Arc::new(default_document),
            sleep: Arc::new(std::thread::sleep),
        })
    }

    /// An indexer on the bundled `ureq` client.
    #[cfg(feature = "ureq-client")]
    pub fn with_ureq(cfg: Config) -> Result<Self, Error> {
        Self::new(cfg, UreqClient::new())
    }

    /// Replaces the document builder. Return `None` to skip a change. The
    /// closure sees deletes too (`change.deleted`); their return value is
    /// ignored, a delete is always a bulk `delete`.
    #[must_use]
    pub fn with_mapper(
        mut self,
        f: impl Fn(&Change) -> Option<Value> + Send + Sync + 'static,
    ) -> Self {
        self.mapper = Arc::new(f);
        self
    }

    /// Replaces how the indexer waits between retries (tests record the delays
    /// instead of sleeping).
    #[must_use]
    pub fn with_sleeper(mut self, f: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        self.sleep = Arc::new(f);
        self
    }

    /// Reads the changes under `prefix` committed after Barn version `after`
    /// from the table's newest snapshot and indexes them.
    pub fn sync(
        &self,
        ctx: &Context,
        table: &Table,
        prefix: &str,
        after: i64,
    ) -> Result<SyncReport, Error> {
        let snap = table.latest(ctx)?;
        self.sync_snapshot(ctx, &snap, prefix, after)
    }

    /// [`Indexer::sync`] on a snapshot you already hold.
    pub fn sync_snapshot(
        &self,
        ctx: &Context,
        snap: &Snapshot<'_>,
        prefix: &str,
        after: i64,
    ) -> Result<SyncReport, Error> {
        let changes = snap.changes_since(ctx, prefix, after)?;
        Ok(self.index_changes(ctx, &changes, after, snap.version()))
    }

    /// Indexes `changes`, which must be in commit order (as the feed returns
    /// them). `after` is the cursor they were read from and `through` the
    /// version they were read up to.
    pub fn index_changes(
        &self,
        ctx: &Context,
        changes: &[Change],
        after: i64,
        through: i64,
    ) -> SyncReport {
        let mut rep = SyncReport {
            read: changes.len(),
            applied_through: after,
            ..SyncReport::default()
        };
        // The lowest Barn version with a change not (yet) applied.
        let mut lowest_open: Option<i64> = None;
        let note = |lowest: &mut Option<i64>, v: i64| {
            *lowest = Some(lowest.map_or(v, |l| l.min(v)));
        };

        let mut batch: Vec<Item> = Vec::new();
        let mut batch_bytes = 0usize;
        let mut stop: Option<String> = None;

        let mut i = 0;
        while i < changes.len() && stop.is_none() {
            let ch = &changes[i];
            i += 1;
            if let Some(e) = ctx.err() {
                note(&mut lowest_open, ch.record.version);
                stop = Some(format!("context ended: {e}"));
                break;
            }
            match self.render(ch) {
                Render::Skip => rep.skipped += 1,
                Render::Fail(f) => {
                    note(&mut lowest_open, f.version);
                    rep.failed.push(f);
                }
                Render::Item(it) => {
                    batch_bytes += it.lines.len();
                    batch.push(it);
                    if batch.len() >= self.cfg.batch_docs || batch_bytes >= self.cfg.batch_bytes {
                        let items = std::mem::take(&mut batch);
                        batch_bytes = 0;
                        stop = self.send(ctx, items, &mut rep, &mut lowest_open);
                    }
                }
            }
        }
        if stop.is_none() && !batch.is_empty() {
            stop = self.send(ctx, std::mem::take(&mut batch), &mut rep, &mut lowest_open);
        }
        if let Some(why) = stop {
            // Everything not yet sent is unapplied.
            for ch in &changes[i.min(changes.len())..] {
                note(&mut lowest_open, ch.record.version);
            }
            for it in &batch {
                note(&mut lowest_open, it.version);
            }
            rep.stopped = Some(why);
        }
        rep.applied_through = match lowest_open {
            None => through.max(after),
            Some(v) => (v - 1).max(after),
        };
        rep
    }

    /// Keeps indexing: syncs, waits `poll`, syncs again from the new cursor,
    /// until `ctx` ends. `on_report` sees every run (persist the cursor from
    /// it). Returns the last cursor.
    pub fn follow(
        &self,
        ctx: &Context,
        table: &Table,
        prefix: &str,
        mut after: i64,
        poll: Duration,
        mut on_report: impl FnMut(&SyncReport),
    ) -> Result<i64, Error> {
        while ctx.err().is_none() {
            let rep = self.sync(ctx, table, prefix, after)?;
            after = rep.applied_through;
            on_report(&rep);
            let mut waited = Duration::ZERO;
            while waited < poll && ctx.err().is_none() {
                let slice = Duration::from_millis(20).min(poll - waited);
                std::thread::sleep(slice);
                waited += slice;
            }
        }
        Ok(after)
    }

    fn render(&self, ch: &Change) -> Render {
        let (version, ord) = (ch.record.version, ch.ord);
        let fail = |kind: &str, reason: String| {
            Render::Fail(ItemFailure {
                key: ch.record.key.clone(),
                version,
                ord,
                status: 0,
                kind: kind.to_owned(),
                reason,
            })
        };
        if ch.record.key.len() > MAX_ID_BYTES {
            return fail(
                "id_too_long",
                format!(
                    "the key is {} bytes; OpenSearch ids are at most {MAX_ID_BYTES}",
                    ch.record.key.len()
                ),
            );
        }
        let Some(ext) = external_version(version, ord) else {
            return fail(
                "version_overflow",
                format!(
                    "commit version {version} / ordinal {ord} does not fit the external version"
                ),
            );
        };
        let mut lines = Vec::new();
        let (op, doc) = if ch.deleted {
            ("delete", None)
        } else {
            match (self.mapper)(ch) {
                Some(d) => ("index", Some(d)),
                None => return Render::Skip,
            }
        };
        let action = json!({ op: {
            "_index": self.cfg.index,
            "_id": ch.record.key,
            "version": ext,
            "version_type": "external",
        }});
        push_json(&mut lines, &action);
        if let Some(d) = doc {
            push_json(&mut lines, &d);
        }
        Render::Item(Item {
            key: ch.record.key.clone(),
            version,
            ord,
            delete: ch.deleted,
            lines,
        })
    }

    /// Sends one batch with retries. Returns why the run must stop, if it must.
    fn send(
        &self,
        ctx: &Context,
        items: Vec<Item>,
        rep: &mut SyncReport,
        lowest_open: &mut Option<i64>,
    ) -> Option<String> {
        let mut pending = items;
        let mut attempt: u32 = 0;
        loop {
            let mut body = Vec::new();
            for it in &pending {
                body.extend_from_slice(&it.lines);
            }
            let mut headers = vec![("Content-Type".to_owned(), "application/x-ndjson".to_owned())];
            if let Some(h) = self.cfg.auth.header() {
                headers.push(("Authorization".to_owned(), h));
            }
            let req = HttpRequest {
                url: self.cfg.bulk_url(),
                headers,
                body,
            };

            let mut wait_hint: Option<Duration> = None;
            let whole_failure: Option<(u16, String)>; // retriable, whole-request
            match self.client.post(&req) {
                Err(e) => whole_failure = Some((0, e.to_string())),
                Ok(resp) if matches!(resp.status, 429 | 500 | 502 | 503 | 504) => {
                    wait_hint = resp.retry_after;
                    whole_failure = Some((resp.status, snippet(&resp.body)));
                }
                Ok(resp) if (200..300).contains(&resp.status) => {
                    match parse_items(&resp.body, pending.len()) {
                        Some(outcomes) => {
                            let mut still = Vec::new();
                            for (it, out) in pending.into_iter().zip(outcomes) {
                                match out {
                                    Outcome::Done if it.delete => rep.deleted += 1,
                                    Outcome::Done => rep.indexed += 1,
                                    Outcome::Conflict => rep.already_applied += 1,
                                    Outcome::Retry => still.push(it),
                                    Outcome::Fail(status, kind, reason) => {
                                        *lowest_open = Some(
                                            lowest_open.map_or(it.version, |l| l.min(it.version)),
                                        );
                                        rep.failed.push(ItemFailure {
                                            key: it.key,
                                            version: it.version,
                                            ord: it.ord,
                                            status,
                                            kind,
                                            reason,
                                        });
                                    }
                                }
                            }
                            if still.is_empty() {
                                return None;
                            }
                            if attempt >= self.cfg.max_retries {
                                for it in still {
                                    *lowest_open =
                                        Some(lowest_open.map_or(it.version, |l| l.min(it.version)));
                                    rep.failed.push(ItemFailure {
                                        key: it.key,
                                        version: it.version,
                                        ord: it.ord,
                                        status: 429,
                                        kind: "retries_exhausted".to_owned(),
                                        reason: "OpenSearch kept rejecting the row as overloaded"
                                            .to_owned(),
                                    });
                                }
                                return None;
                            }
                            rep.retried_items += still.len();
                            pending = still;
                            attempt += 1;
                            (self.sleep)(self.backoff(attempt, None));
                            continue;
                        }
                        None => {
                            return Some(self.fail_batch(
                                pending,
                                resp.status,
                                "malformed_response",
                                "the bulk response did not list one result per row".to_owned(),
                                rep,
                                lowest_open,
                            ));
                        }
                    }
                }
                Ok(resp) => {
                    // 4xx other than 429: this request will never be accepted.
                    let why = format!("HTTP {}: {}", resp.status, snippet(&resp.body));
                    return Some(self.fail_batch(
                        pending,
                        resp.status,
                        "http_error",
                        why,
                        rep,
                        lowest_open,
                    ));
                }
            }

            let (status, why) = whole_failure.expect("set on every retriable branch");
            if attempt >= self.cfg.max_retries {
                let msg = if status == 0 {
                    format!("no answer after {} attempts: {why}", attempt + 1)
                } else {
                    format!("HTTP {status} after {} attempts: {why}", attempt + 1)
                };
                return Some(self.fail_batch(
                    pending,
                    status,
                    "retries_exhausted",
                    msg,
                    rep,
                    lowest_open,
                ));
            }
            rep.retried_requests += 1;
            attempt += 1;
            (self.sleep)(self.backoff(attempt, wait_hint));
            if let Some(e) = ctx.err() {
                let msg = format!("context ended: {e}");
                return Some(self.fail_batch(pending, 0, "canceled", msg, rep, lowest_open));
            }
        }
    }

    /// Records every row of `items` as failed and returns the stop reason.
    fn fail_batch(
        &self,
        items: Vec<Item>,
        status: u16,
        kind: &str,
        reason: String,
        rep: &mut SyncReport,
        lowest_open: &mut Option<i64>,
    ) -> String {
        for it in items {
            *lowest_open = Some(lowest_open.map_or(it.version, |l| l.min(it.version)));
            rep.failed.push(ItemFailure {
                key: it.key,
                version: it.version,
                ord: it.ord,
                status,
                kind: kind.to_owned(),
                reason: reason.clone(),
            });
        }
        reason
    }

    /// The delay before retry number `attempt` (1 = the first retry).
    fn backoff(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let exp = self
            .cfg
            .backoff_base
            .saturating_mul(
                1u32.checked_shl(attempt.saturating_sub(1))
                    .unwrap_or(u32::MAX),
            )
            .min(self.cfg.backoff_max);
        let jittered = exp.mul_f64(0.75 + 0.5 * jitter());
        match retry_after {
            Some(h) => h.min(Duration::from_secs(60)).max(jittered),
            None => jittered,
        }
    }
}

enum Render {
    Skip,
    Fail(ItemFailure),
    Item(Item),
}

/// `(version << 32) | ord`, when both fit: a non-negative version below 2^31
/// and an ordinal in `0..2^32`, so the result is a positive `i64` that
/// preserves the table's total order.
pub fn external_version(version: i64, ord: i64) -> Option<i64> {
    if !(0..(1i64 << 31)).contains(&version) || !(0..(1i64 << 32)).contains(&ord) {
        return None;
    }
    Some((version << 32) | ord)
}

/// The default document for a change (never called for a delete).
pub fn default_document(ch: &Change) -> Option<Value> {
    let ts_ms = ch
        .record
        .ts
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut doc = serde_json::Map::new();
    doc.insert("key".into(), json!(ch.record.key));
    doc.insert("barn_version".into(), json!(ch.record.version));
    doc.insert("barn_ord".into(), json!(ch.ord));
    doc.insert("ts_ms".into(), json!(ts_ms));
    let p = &ch.record.payload;
    match serde_json::from_slice::<Value>(p) {
        Ok(v @ Value::Object(_)) => {
            doc.insert("value".into(), v);
        }
        _ => match std::str::from_utf8(p) {
            Ok(s) => {
                doc.insert("text".into(), json!(s));
            }
            Err(_) => {
                doc.insert("payload_b64".into(), json!(base64(p)));
            }
        },
    }
    Some(Value::Object(doc))
}

fn push_json(out: &mut Vec<u8>, v: &Value) {
    // A `Value` always serializes.
    out.extend_from_slice(&serde_json::to_vec(v).unwrap_or_default());
    out.push(b'\n');
}

/// Reads the per-row results of a bulk response; `None` when the body is not
/// a bulk response for `n` rows.
fn parse_items(body: &[u8], n: usize) -> Option<Vec<Outcome>> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let items = v.get("items")?.as_array()?;
    if items.len() != n {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for it in items {
        // Each item is `{"index": {...}}` or `{"delete": {...}}`.
        let (op, body) = it.as_object()?.iter().next()?;
        let status = body.get("status")?.as_u64()? as u16;
        let kind = body
            .pointer("/error/type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let reason = body
            .pointer("/error/reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        out.push(match status {
            200..=299 => Outcome::Done,
            404 if op == "delete" => Outcome::Done,
            409 => Outcome::Conflict,
            429 | 500 | 502 | 503 | 504 => Outcome::Retry,
            _ => Outcome::Fail(
                status,
                if kind.is_empty() {
                    "rejected".into()
                } else {
                    kind
                },
                reason,
            ),
        });
    }
    Some(out)
}

/// The first 200 characters of a body, for an error message.
fn snippet(body: &[u8]) -> String {
    String::from_utf8_lossy(body).chars().take(200).collect()
}

/// A value in `[0, 1)` that differs between calls and threads. Jitter only;
/// not for anything that needs randomness.
fn jitter() -> f64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let mut x = N.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed) ^ nanos;
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// Standard base64 with padding.
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests;
