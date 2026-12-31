// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Delta log actions and their newline-delimited JSON form.

use std::collections::BTreeMap;

use serde_json::{Map, Value as Json, json};

use crate::Error;
use crate::schema::Schema;

/// The reader version this crate writes and reads.
pub const MIN_READER_VERSION: i32 = 1;
/// The writer version this crate writes.
pub const MIN_WRITER_VERSION: i32 = 2;

/// The `protocol` action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Protocol {
    /// minReaderVersion.
    pub min_reader_version: i32,
    /// minWriterVersion.
    pub min_writer_version: i32,
}

/// The `metaData` action.
#[derive(Debug, Clone, PartialEq)]
pub struct Metadata {
    /// Table id (a UUID).
    pub id: String,
    /// Optional table name.
    pub name: Option<String>,
    /// The parsed schema.
    pub schema: Schema,
    /// Partition column names, in order.
    pub partition_columns: Vec<String>,
    /// Table configuration.
    pub configuration: BTreeMap<String, String>,
    /// Creation time, ms since the epoch.
    pub created_time: Option<i64>,
}

/// The `add` action: a data file that is part of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct AddFile {
    /// Table-relative path, URI-encoded as in the log.
    pub path: String,
    /// Partition values (strings, Delta serialisation; `None` is null).
    pub partition_values: BTreeMap<String, Option<String>>,
    /// Size in bytes of the (decrypted) Parquet file.
    pub size: i64,
    /// Modification time, ms since the epoch.
    pub modification_time: i64,
    /// Whether the commit changed data (false for compaction).
    pub data_change: bool,
    /// Stats JSON (numRecords, minValues, maxValues, nullCount).
    pub stats: Option<String>,
}

impl AddFile {
    /// `numRecords` from the stats, when present.
    pub fn num_records(&self) -> Option<u64> {
        let s: Json = serde_json::from_str(self.stats.as_deref()?).ok()?;
        s.get("numRecords")?.as_u64()
    }

    /// The parsed stats JSON, when present.
    pub fn stats_json(&self) -> Option<Json> {
        serde_json::from_str(self.stats.as_deref()?).ok()
    }
}

/// The `remove` action: a tombstone for a data file.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoveFile {
    /// Table-relative path, URI-encoded as in the log.
    pub path: String,
    /// When it was removed, ms since the epoch.
    pub deletion_timestamp: Option<i64>,
    /// Whether the commit changed data.
    pub data_change: bool,
    /// Partition values of the removed file.
    pub partition_values: BTreeMap<String, Option<String>>,
    /// Size of the removed file.
    pub size: Option<i64>,
}

/// One log action.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// `protocol`.
    Protocol(Protocol),
    /// `metaData`.
    Metadata(Metadata),
    /// `add`.
    Add(AddFile),
    /// `remove`.
    Remove(RemoveFile),
    /// `commitInfo` (kept as JSON).
    CommitInfo(Json),
}

fn pv_json(pv: &BTreeMap<String, Option<String>>) -> Json {
    Json::Object(
        pv.iter()
            .map(|(k, v)| (k.clone(), v.clone().map_or(Json::Null, Json::String)))
            .collect(),
    )
}

fn pv_parse(v: Option<&Json>) -> Result<BTreeMap<String, Option<String>>, Error> {
    let mut out = BTreeMap::new();
    if let Some(Json::Object(m)) = v {
        for (k, v) in m {
            let v = match v {
                Json::Null => None,
                Json::String(s) => Some(s.clone()),
                _ => return Err(Error::Format("partition value is not a string".into())),
            };
            out.insert(k.clone(), v);
        }
    }
    Ok(out)
}

impl Action {
    /// The JSON object of this action (one log line).
    pub fn to_json(&self) -> Json {
        match self {
            Action::Protocol(p) => json!({"protocol": {
                "minReaderVersion": p.min_reader_version,
                "minWriterVersion": p.min_writer_version
            }}),
            Action::Metadata(m) => {
                let mut o = Map::new();
                o.insert("id".into(), Json::from(m.id.as_str()));
                if let Some(n) = &m.name {
                    o.insert("name".into(), Json::from(n.as_str()));
                }
                o.insert(
                    "format".into(),
                    json!({"provider": "parquet", "options": {}}),
                );
                o.insert("schemaString".into(), Json::from(m.schema.to_delta_json()));
                o.insert(
                    "partitionColumns".into(),
                    Json::from(m.partition_columns.clone()),
                );
                o.insert(
                    "configuration".into(),
                    Json::Object(
                        m.configuration
                            .iter()
                            .map(|(k, v)| (k.clone(), Json::from(v.as_str())))
                            .collect(),
                    ),
                );
                if let Some(t) = m.created_time {
                    o.insert("createdTime".into(), Json::from(t));
                }
                json!({ "metaData": o })
            }
            Action::Add(a) => {
                let mut o = Map::new();
                o.insert("path".into(), Json::from(a.path.as_str()));
                o.insert("partitionValues".into(), pv_json(&a.partition_values));
                o.insert("size".into(), Json::from(a.size));
                o.insert("modificationTime".into(), Json::from(a.modification_time));
                o.insert("dataChange".into(), Json::from(a.data_change));
                if let Some(s) = &a.stats {
                    o.insert("stats".into(), Json::from(s.as_str()));
                }
                json!({ "add": o })
            }
            Action::Remove(r) => {
                let mut o = Map::new();
                o.insert("path".into(), Json::from(r.path.as_str()));
                if let Some(t) = r.deletion_timestamp {
                    o.insert("deletionTimestamp".into(), Json::from(t));
                }
                o.insert("dataChange".into(), Json::from(r.data_change));
                o.insert("extendedFileMetadata".into(), Json::from(true));
                o.insert("partitionValues".into(), pv_json(&r.partition_values));
                if let Some(s) = r.size {
                    o.insert("size".into(), Json::from(s));
                }
                json!({ "remove": o })
            }
            Action::CommitInfo(c) => json!({ "commitInfo": c }),
        }
    }

    /// Parses one log line. Actions a reader-version-1 reader may ignore
    /// (`txn`, `cdc`, `domainMetadata`, ...) yield `None`.
    pub fn from_json(line: &str) -> Result<Option<Action>, Error> {
        let v: Json =
            serde_json::from_str(line).map_err(|e| Error::Format(format!("log line: {e}")))?;
        let o = v
            .as_object()
            .ok_or_else(|| Error::Format("log line is not an object".into()))?;
        let field = |o: &Json, k: &str| o.get(k).cloned();
        let str_of = |o: &Json, k: &str| -> Result<String, Error> {
            o.get(k)
                .and_then(Json::as_str)
                .map(str::to_owned)
                .ok_or_else(|| Error::Format(format!("log action lacks {k}")))
        };
        if let Some(p) = o.get("protocol") {
            let int = |k: &str| {
                p.get(k)
                    .and_then(Json::as_i64)
                    .and_then(|x| i32::try_from(x).ok())
                    .ok_or_else(|| Error::Format(format!("protocol lacks {k}")))
            };
            return Ok(Some(Action::Protocol(Protocol {
                min_reader_version: int("minReaderVersion")?,
                min_writer_version: int("minWriterVersion")?,
            })));
        }
        if let Some(m) = o.get("metaData") {
            let schema = Schema::from_delta_json(&str_of(m, "schemaString")?)?;
            let partition_columns = m
                .get("partitionColumns")
                .and_then(Json::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let configuration = m
                .get("configuration")
                .and_then(Json::as_object)
                .map(|c| {
                    c.iter()
                        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            return Ok(Some(Action::Metadata(Metadata {
                id: str_of(m, "id")?,
                name: m.get("name").and_then(Json::as_str).map(str::to_owned),
                schema,
                partition_columns,
                configuration,
                created_time: m.get("createdTime").and_then(Json::as_i64),
            })));
        }
        if let Some(a) = o.get("add") {
            return Ok(Some(Action::Add(AddFile {
                path: str_of(a, "path")?,
                partition_values: pv_parse(a.get("partitionValues"))?,
                size: a
                    .get("size")
                    .and_then(Json::as_i64)
                    .ok_or_else(|| Error::Format("add lacks size".into()))?,
                modification_time: a
                    .get("modificationTime")
                    .and_then(Json::as_i64)
                    .unwrap_or(0),
                data_change: a.get("dataChange").and_then(Json::as_bool).unwrap_or(true),
                stats: a.get("stats").and_then(Json::as_str).map(str::to_owned),
            })));
        }
        if let Some(r) = o.get("remove") {
            return Ok(Some(Action::Remove(RemoveFile {
                path: str_of(r, "path")?,
                deletion_timestamp: r.get("deletionTimestamp").and_then(Json::as_i64),
                data_change: r.get("dataChange").and_then(Json::as_bool).unwrap_or(true),
                partition_values: pv_parse(r.get("partitionValues"))?,
                size: r.get("size").and_then(Json::as_i64),
            })));
        }
        if let Some(c) = field(&v, "commitInfo") {
            return Ok(Some(Action::CommitInfo(c)));
        }
        Ok(None)
    }
}

/// Serialises a commit: one JSON object per line, newline-terminated.
pub(crate) fn encode_commit(actions: &[Action]) -> Vec<u8> {
    let mut out = Vec::with_capacity(256 * actions.len());
    for a in actions {
        // serde_json never fails to serialise a Value.
        out.extend_from_slice(a.to_json().to_string().as_bytes());
        out.push(b'\n');
    }
    out
}

/// Parses a commit file.
pub(crate) fn decode_commit(bytes: &[u8]) -> Result<Vec<Action>, Error> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| Error::Format("commit is not UTF-8".into()))?;
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if let Some(a) = Action::from_json(line)? {
            out.push(a);
        }
    }
    Ok(out)
}

/// `_delta_log/00000000000000000042.json`.
pub(crate) fn commit_name(version: u64) -> String {
    format!("_delta_log/{version:020}.json")
}

/// `_delta_log/00000000000000000042.checkpoint.parquet`.
pub(crate) fn checkpoint_name(version: u64) -> String {
    format!("_delta_log/{version:020}.checkpoint.parquet")
}

pub(crate) const LAST_CHECKPOINT: &str = "_delta_log/_last_checkpoint";

/// Parses a log file name into (version, is_checkpoint).
pub(crate) fn parse_log_name(name: &str) -> Option<(u64, bool)> {
    let (digits, rest) = name.split_at_checked(20)?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v = digits.parse().ok()?;
    match rest {
        ".json" => Some((v, false)),
        ".checkpoint.parquet" => Some((v, true)),
        _ => None,
    }
}

/// Percent-encodes a table-relative path for the log (RFC 3986 unreserved
/// characters and `/` stay as they are).
pub(crate) fn uri_encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b'=') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes a log path; rejects paths that would leave the table.
pub(crate) fn uri_decode(path: &str) -> Result<String, Error> {
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = path
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| Error::Format(format!("bad escape in path {path:?}")))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).map_err(|_| Error::Format("path is not UTF-8".into()))?;
    if s.is_empty()
        || s.starts_with('/')
        || s.contains('\\')
        || s.contains('\0')
        || s.split('/').any(|c| c.is_empty() || c == "." || c == "..")
        || s.starts_with("_delta_log/")
        || s.contains("://")
    {
        return Err(Error::Format(format!("unsafe data file path {s:?}")));
    }
    Ok(s)
}

/// Hive-style escaping of a partition directory value.
pub(crate) fn hive_escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b' ') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The directory value Hive uses for a null partition value.
pub(crate) const HIVE_NULL: &str = "__HIVE_DEFAULT_PARTITION__";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{DataType, Field};

    #[test]
    fn action_json_round_trip() {
        let schema = Schema::new(vec![Field::new("a", DataType::Long, true)]).unwrap();
        let mut pv = BTreeMap::new();
        pv.insert("day".to_string(), Some("2026-11-28".to_string()));
        pv.insert("host".to_string(), None);
        let actions = vec![
            Action::Protocol(Protocol {
                min_reader_version: 1,
                min_writer_version: 2,
            }),
            Action::Metadata(Metadata {
                id: "id".into(),
                name: Some("t".into()),
                schema,
                partition_columns: vec!["day".into()],
                configuration: BTreeMap::new(),
                created_time: Some(5),
            }),
            Action::Add(AddFile {
                path: "day=2026-11-28/part-0.parquet".into(),
                partition_values: pv.clone(),
                size: 10,
                modification_time: 7,
                data_change: true,
                stats: Some(r#"{"numRecords":3}"#.into()),
            }),
            Action::Remove(RemoveFile {
                path: "x.parquet".into(),
                deletion_timestamp: Some(9),
                data_change: false,
                partition_values: pv,
                size: Some(10),
            }),
        ];
        let bytes = encode_commit(&actions);
        assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), 4);
        let back = decode_commit(&bytes).unwrap();
        assert_eq!(back, actions);
        let Action::Add(a) = &back[2] else { panic!() };
        assert_eq!(a.num_records(), Some(3));
        // Lines a v1 reader may ignore.
        assert_eq!(
            Action::from_json(r#"{"txn":{"appId":"a","version":1}}"#).unwrap(),
            None
        );
    }

    #[test]
    fn log_names() {
        assert_eq!(commit_name(3), "_delta_log/00000000000000000003.json");
        assert_eq!(
            parse_log_name("00000000000000000003.json"),
            Some((3, false))
        );
        assert_eq!(
            parse_log_name("00000000000000000010.checkpoint.parquet"),
            Some((10, true))
        );
        assert_eq!(parse_log_name("0000000000000000003.json"), None);
        assert_eq!(parse_log_name("_last_checkpoint"), None);
        assert_eq!(parse_log_name(".00000000000000000003.json.tmp"), None);
    }

    #[test]
    fn paths_escape_and_refuse_escapes() {
        let dir = format!("host={}", hive_escape("a/b:c"));
        assert_eq!(dir, "host=a%2Fb%3Ac");
        let enc = uri_encode(&format!("{dir}/part 1.parquet"));
        assert_eq!(enc, "host=a%252Fb%253Ac/part%201.parquet");
        assert_eq!(uri_decode(&enc).unwrap(), format!("{dir}/part 1.parquet"));
        for bad in [
            "../x",
            "/etc/passwd",
            "a/../../b",
            "%2E%2E/x",
            "_delta_log/0.json",
            "a//b",
            "s3://b/k",
        ] {
            assert!(uri_decode(bad).is_err(), "{bad}");
        }
    }
}
