// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Rows and the Avro data files that hold them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use runi_avro::{Decoder, Encoder};

use crate::Record;

/// One entry of a data file.
///
/// `ver`/`ord` order rows for last-writer-wins. An appended file is written
/// before its commit version is known (a lost race moves it to a later one), so
/// its rows carry ver 0, meaning "the version of the commit that added this
/// file". Compaction output, imported snapshots and nothing else carry each
/// row's original (ver, ord): a compaction can commit after a concurrent
/// append, and stamping its rows with its own, higher version would let stale
/// values beat newer ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DataRow {
    pub(crate) key: String,
    pub(crate) del: bool,
    /// Unix µs.
    pub(crate) ts: i64,
    pub(crate) payload: Vec<u8>,
    pub(crate) ver: i64,
    pub(crate) ord: i64,
}

impl DataRow {
    /// Whether `self` beats `than` for the same key: version first, then the
    /// position within the commit.
    pub(crate) fn newer(&self, than: &DataRow) -> bool {
        if self.ver != than.ver {
            return self.ver > than.ver;
        }
        self.ord > than.ord
    }

    pub(crate) fn to_record(&self) -> Record {
        Record {
            key: self.key.clone(),
            payload: self.payload.clone(),
            version: self.ver,
            ts: from_micros(self.ts),
        }
    }

    pub(crate) fn into_record(self) -> Record {
        Record {
            key: self.key,
            payload: self.payload,
            version: self.ver,
            ts: from_micros(self.ts),
        }
    }
}

pub(crate) const ROW_SCHEMA: &str = concat!(
    r#"{"type":"record","name":"Row","namespace":"org.runink.store.barn","fields":["#,
    r#"{"name":"key","type":"string"},"#,
    r#"{"name":"op","type":{"type":"enum","name":"Op","symbols":["put","del"]}},"#,
    r#"{"name":"ts","type":{"type":"long","logicalType":"timestamp-micros"}},"#,
    r#"{"name":"payload","type":"bytes"},"#,
    r#"{"name":"ver","type":"long"},"#,
    r#"{"name":"ord","type":"long"}]}"#
);

pub(crate) fn marshal_row(e: &mut Encoder, r: &DataRow) {
    e.string(&r.key);
    e.long(i64::from(r.del));
    e.long(r.ts);
    e.blob(&r.payload);
    e.long(r.ver);
    e.long(r.ord);
}

pub(crate) fn unmarshal_row(d: &mut Decoder<'_>) -> Result<DataRow, runi_avro::Error> {
    let key = d.string()?;
    let del = match d.long()? {
        0 => false,
        1 => true,
        op => return Err(runi_avro::Error::Custom(format!("barn: bad op {op}"))),
    };
    let ts = d.long()?;
    let payload = d.blob()?;
    let ver = d.long()?;
    let ord = d.long()?;
    Ok(DataRow {
        key,
        del,
        ts,
        payload,
        ver,
        ord,
    })
}

/// Unix microseconds of `t` (negative before the epoch, saturating).
pub(crate) fn micros(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_micros()).unwrap_or(i64::MAX),
        Err(e) => i64::try_from(e.duration().as_micros()).map_or(i64::MIN, |m| -m),
    }
}

/// The instant `us` unix microseconds name.
pub(crate) fn from_micros(us: i64) -> SystemTime {
    let d = Duration::from_micros(us.unsigned_abs());
    if us >= 0 {
        UNIX_EPOCH.checked_add(d).unwrap_or(UNIX_EPOCH)
    } else {
        UNIX_EPOCH.checked_sub(d).unwrap_or(UNIX_EPOCH)
    }
}

/// Parses the creation time out of a data path
/// (`data/<16 hex µs><32 hex random>.avro`); `None` for a name this package
/// did not write.
pub(crate) fn data_file_created(path: &str) -> Option<SystemTime> {
    let name = path.strip_prefix("data/")?.strip_suffix(".avro")?;
    if name.len() != 48 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let ts = u64::from_str_radix(&name[..16], 16).ok()?;
    Some(from_micros(ts as i64))
}

/// A row to put, borrowed from the caller: encodes exactly as the
/// [`DataRow`] `rows_to_data` would build for it (a put, version 0).
pub(crate) struct PutRow<'a> {
    pub(crate) key: &'a str,
    pub(crate) payload: &'a [u8],
    pub(crate) ts: i64,
    pub(crate) ord: i64,
}

pub(crate) fn marshal_put_row(e: &mut Encoder, r: &PutRow<'_>) {
    e.string(r.key);
    e.long(0);
    e.long(r.ts);
    e.blob(r.payload);
    e.long(0);
    e.long(r.ord);
}
