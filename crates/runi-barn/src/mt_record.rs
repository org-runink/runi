// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The multi-table commit record (`_tx/%020d.json`) and the group checkpoint.
//! Pure codecs: no I/O, never panic on any
//! input (the decoders are fuzzed with random bytes).

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::error::Error;
use crate::log::corrupt;
use crate::log::{FileEntry, file_from_json, file_to_json, int_field, json_string, str_field};

/// The on-disk format tag of records and checkpoints.
pub(crate) const FORMAT: &str = "mt1";
/// Decoders refuse objects larger than this (a record is metadata, not data).
pub(crate) const MAX_OBJECT_BYTES: usize = 32 << 20;
/// A transaction touches at most this many tables.
pub(crate) const MAX_PARTICIPANTS: usize = 1024;

pub(crate) const PART_APPEND: &str = "append";
pub(crate) const PART_COMPACT: &str = "compact";
pub(crate) const PART_ADOPT: &str = "adopt";

/// One table's share of a transaction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Participant {
    pub(crate) table: String,
    /// `append`, `compact` or `adopt`.
    pub(crate) op: String,
    /// `None`: not asserted (appends). `Some(v)`: valid only if the table is
    /// at `v` when the record replays; for `adopt` it is the version adopted.
    pub(crate) base_version: Option<i64>,
    pub(crate) add: Vec<FileEntry>,
    pub(crate) remove: Vec<String>,
}

/// One `_tx/<seq>` commit record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TxRecord {
    pub(crate) seq: i64,
    pub(crate) txid: String,
    pub(crate) parent_seq: i64,
    pub(crate) ts: i64,
    pub(crate) writer: String,
    /// The idempotency key (the txid when the caller gave none).
    pub(crate) idem: String,
    /// Correlation id of the request that caused the commit.
    pub(crate) trace: String,
    pub(crate) participants: Vec<Participant>,
}

impl TxRecord {
    pub(crate) fn to_json(&self) -> Vec<u8> {
        let mut s = String::with_capacity(256 + self.participants.len() * 200);
        s.push_str("{\"fmt\":\"");
        s.push_str(FORMAT);
        s.push_str("\",\"seq\":");
        s.push_str(&self.seq.to_string());
        s.push_str(",\"txid\":");
        json_string(&mut s, &self.txid);
        s.push_str(",\"parent_seq\":");
        s.push_str(&self.parent_seq.to_string());
        s.push_str(",\"ts\":");
        s.push_str(&self.ts.to_string());
        s.push_str(",\"writer\":");
        json_string(&mut s, &self.writer);
        s.push_str(",\"idem\":");
        json_string(&mut s, &self.idem);
        s.push_str(",\"trace\":");
        json_string(&mut s, &self.trace);
        s.push_str(",\"participants\":[");
        for (i, p) in self.participants.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"table\":");
            json_string(&mut s, &p.table);
            s.push_str(",\"op\":");
            json_string(&mut s, &p.op);
            s.push_str(",\"base_version\":");
            match p.base_version {
                Some(v) => s.push_str(&v.to_string()),
                None => s.push_str("null"),
            }
            s.push_str(",\"files_add\":[");
            for (j, f) in p.add.iter().enumerate() {
                if j > 0 {
                    s.push(',');
                }
                file_to_json(&mut s, f, false);
            }
            s.push_str("],\"files_remove\":[");
            for (j, r) in p.remove.iter().enumerate() {
                if j > 0 {
                    s.push(',');
                }
                json_string(&mut s, r);
            }
            s.push_str("]}");
        }
        s.push_str("]}");
        s.into_bytes()
    }

    pub(crate) fn from_json(b: &[u8]) -> std::result::Result<TxRecord, String> {
        if b.len() > MAX_OBJECT_BYTES {
            return Err("record too large".into());
        }
        let v: Value = serde_json::from_slice(b).map_err(|e| e.to_string())?;
        let Value::Object(o) = v else {
            return Err("record is not a JSON object".into());
        };
        let fmt = str_field(&o, "fmt")?;
        if fmt != FORMAT {
            return Err(format!("unsupported record format {fmt:?}"));
        }
        let parts = match o.get("participants") {
            Some(Value::Array(a)) if a.len() <= MAX_PARTICIPANTS => a,
            Some(Value::Array(_)) => return Err("too many participants".into()),
            _ => return Err("participants: not an array".into()),
        };
        let mut participants = Vec::with_capacity(parts.len());
        for p in parts {
            let Value::Object(m) = p else {
                return Err("participant is not an object".into());
            };
            participants.push(participant_from_json(m)?);
        }
        Ok(TxRecord {
            seq: int_field(&o, "seq")?,
            txid: str_field(&o, "txid")?,
            parent_seq: int_field(&o, "parent_seq")?,
            ts: int_field(&o, "ts")?,
            writer: str_field(&o, "writer")?,
            idem: str_field(&o, "idem")?,
            trace: str_field(&o, "trace")?,
            participants,
        })
    }
}

fn participant_from_json(m: &Map<String, Value>) -> std::result::Result<Participant, String> {
    let base_version = match m.get("base_version") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(n.as_i64().ok_or("base_version: not an int64")?),
        Some(_) => return Err("base_version: not a number".into()),
    };
    let add = match m.get("files_add") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(file_from_json)
            .collect::<std::result::Result<_, _>>()?,
        Some(_) => return Err("files_add: not an array".into()),
    };
    let remove = match m.get("files_remove") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                Value::String(s) => Ok(s.clone()),
                _ => Err("files_remove: not a string".to_owned()),
            })
            .collect::<std::result::Result<_, _>>()?,
        Some(_) => return Err("files_remove: not an array".into()),
    };
    Ok(Participant {
        table: str_field(m, "table")?,
        op: str_field(m, "op")?,
        base_version,
        add,
        remove,
    })
}

/// One table inside a group checkpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CpTable {
    pub(crate) table: String,
    pub(crate) version: i64,
    pub(crate) floor: i64,
    pub(crate) files: Vec<FileEntry>,
}

/// What a committed idempotency key resolved to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IdemHit {
    pub(crate) seq: i64,
    pub(crate) txid: String,
    pub(crate) versions: Vec<(String, i64)>,
}

/// `_checkpoint/%020d.json`: every table's file set at group seq N, plus the
/// idempotency window. A cache: deleting it only costs replay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GroupCheckpoint {
    pub(crate) seq: i64,
    pub(crate) tables: Vec<CpTable>,
    pub(crate) idem: BTreeMap<String, IdemHit>,
}

impl GroupCheckpoint {
    pub(crate) fn to_json(&self) -> Vec<u8> {
        let mut s = String::with_capacity(256);
        s.push_str("{\"fmt\":\"");
        s.push_str(FORMAT);
        s.push_str("\",\"seq\":");
        s.push_str(&self.seq.to_string());
        s.push_str(",\"tables\":[");
        for (i, t) in self.tables.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"table\":");
            json_string(&mut s, &t.table);
            s.push_str(&format!(
                ",\"version\":{},\"floor\":{},\"files\":[",
                t.version, t.floor
            ));
            for (j, f) in t.files.iter().enumerate() {
                if j > 0 {
                    s.push(',');
                }
                file_to_json(&mut s, f, true);
            }
            s.push_str("]}");
        }
        s.push_str("],\"idem\":[");
        for (i, (k, h)) in self.idem.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"key\":");
            json_string(&mut s, k);
            s.push_str(&format!(",\"seq\":{},\"txid\":", h.seq));
            json_string(&mut s, &h.txid);
            s.push_str(",\"versions\":[");
            for (j, (t, v)) in h.versions.iter().enumerate() {
                if j > 0 {
                    s.push(',');
                }
                s.push_str("{\"table\":");
                json_string(&mut s, t);
                s.push_str(&format!(",\"version\":{v}}}"));
            }
            s.push_str("]}");
        }
        s.push_str("]}");
        s.into_bytes()
    }

    pub(crate) fn from_json(b: &[u8]) -> std::result::Result<GroupCheckpoint, String> {
        if b.len() > MAX_OBJECT_BYTES {
            return Err("checkpoint too large".into());
        }
        let v: Value = serde_json::from_slice(b).map_err(|e| e.to_string())?;
        let Value::Object(o) = v else {
            return Err("checkpoint is not a JSON object".into());
        };
        if str_field(&o, "fmt")? != FORMAT {
            return Err("unsupported checkpoint format".into());
        }
        let arr = |k: &str| -> std::result::Result<Vec<Value>, String> {
            match o.get(k) {
                Some(Value::Array(a)) => Ok(a.clone()),
                _ => Err(format!("{k}: not an array")),
            }
        };
        let mut tables = Vec::new();
        for t in arr("tables")? {
            let Value::Object(m) = t else {
                return Err("table entry is not an object".into());
            };
            let files = match m.get("files") {
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|f| {
                        let mut fe = file_from_json(f)?;
                        if let Value::Object(fm) = f {
                            fe.version = int_field(fm, "version")?;
                        }
                        Ok(fe)
                    })
                    .collect::<std::result::Result<Vec<_>, String>>()?,
                _ => return Err("files: not an array".into()),
            };
            tables.push(CpTable {
                table: str_field(&m, "table")?,
                version: int_field(&m, "version")?,
                floor: int_field(&m, "floor")?,
                files,
            });
        }
        let mut idem = BTreeMap::new();
        for i in arr("idem")? {
            let Value::Object(m) = i else {
                return Err("idem entry is not an object".into());
            };
            let mut versions = Vec::new();
            if let Some(Value::Array(a)) = m.get("versions") {
                for x in a {
                    let Value::Object(xm) = x else {
                        return Err("version entry is not an object".into());
                    };
                    versions.push((str_field(xm, "table")?, int_field(xm, "version")?));
                }
            }
            idem.insert(
                str_field(&m, "key")?,
                IdemHit {
                    seq: int_field(&m, "seq")?,
                    txid: str_field(&m, "txid")?,
                    versions,
                },
            );
        }
        Ok(GroupCheckpoint {
            seq: int_field(&o, "seq")?,
            tables,
            idem,
        })
    }
}

pub(crate) fn bad_record(seq: i64, why: &str) -> Error {
    corrupt(format!("BARN-MT-001: group record _tx/{seq}: {why}"))
}
