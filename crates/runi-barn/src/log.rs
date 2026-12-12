// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The commit log: file entries, log entries (JSON), checkpoints (Avro), and
//! the immutable live-file state they add up to.

use std::collections::HashMap;
use std::sync::OnceLock;

use runi_avro::{Decoder, Encoder};
use serde_json::{Map, Value};

use crate::error::{Error, ErrorKind, Result};

pub(crate) const OP_APPEND: &str = "append";
pub(crate) const OP_COMPACT: &str = "compact";
/// The first entry of a table restored from a snapshot: it adds the whole
/// imported file set onto an empty state, and the log starts at it.
pub(crate) const OP_IMPORT: &str = "import";

/// One live data file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileEntry {
    pub(crate) path: String,
    pub(crate) rows: i64,
    pub(crate) min_key: String,
    pub(crate) max_key: String,
    pub(crate) bytes: i64,
    pub(crate) dels: i64,
    /// The commit that added the file. Implied by the log entry that carries
    /// the add, so not serialised there; checkpoints store it.
    pub(crate) version: i64,
}

/// One `_log/%020d.json` commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LogEntry {
    pub(crate) version: i64,
    pub(crate) parent: i64,
    /// Unix µs, writer's clock.
    pub(crate) ts: i64,
    pub(crate) writer: String,
    pub(crate) add: Vec<FileEntry>,
    pub(crate) remove: Vec<String>,
    pub(crate) op: String,
}

fn push_str(out: &mut String, s: &str) {
    // serde_json's string escaping for everything this package writes (paths,
    // keys, hex ids); other JSON encoders may additionally escape <, > and &; all
    // decode the same.
    out.push_str(&Value::String(s.to_owned()).to_string());
}

impl LogEntry {
    /// The entry as JSON: struct field order, `dels`
    /// omitted when zero, `version` of a file entry not written.
    pub(crate) fn to_json(&self) -> Vec<u8> {
        let mut s = String::with_capacity(128 + self.add.len() * 160);
        s.push_str("{\"version\":");
        s.push_str(&self.version.to_string());
        s.push_str(",\"parent\":");
        s.push_str(&self.parent.to_string());
        s.push_str(",\"ts\":");
        s.push_str(&self.ts.to_string());
        s.push_str(",\"writer\":");
        push_str(&mut s, &self.writer);
        s.push_str(",\"add\":[");
        for (i, f) in self.add.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            file_to_json(&mut s, f, false);
        }
        s.push_str("],\"remove\":[");
        for (i, p) in self.remove.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            push_str(&mut s, p);
        }
        s.push_str("],\"op\":");
        push_str(&mut s, &self.op);
        s.push('}');
        s.into_bytes()
    }

    /// Parses an entry, leniently:
    /// unknown fields ignored, missing or null fields left zero, a field of
    /// the wrong type an error.
    pub(crate) fn from_json(b: &[u8]) -> std::result::Result<LogEntry, String> {
        let v: Value = serde_json::from_slice(b).map_err(|e| e.to_string())?;
        let obj = match v {
            Value::Object(m) => m,
            Value::Null => return Ok(LogEntry::default()),
            _ => return Err("log entry is not a JSON object".into()),
        };
        let add = match obj.get("add") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .map(file_from_json)
                .collect::<std::result::Result<_, _>>()?,
            Some(_) => return Err("add: not an array".into()),
        };
        let remove = match obj.get("remove") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .map(|x| match x {
                    Value::String(s) => Ok(s.clone()),
                    Value::Null => Ok(String::new()),
                    _ => Err("remove: not a string".to_owned()),
                })
                .collect::<std::result::Result<_, _>>()?,
            Some(_) => return Err("remove: not an array".into()),
        };
        Ok(LogEntry {
            version: int_field(&obj, "version")?,
            parent: int_field(&obj, "parent")?,
            ts: int_field(&obj, "ts")?,
            writer: str_field(&obj, "writer")?,
            add,
            remove,
            op: str_field(&obj, "op")?,
        })
    }
}

/// One file entry as a log entry lays it out; `with_version` also writes the commit
/// that added it (group checkpoints need it, log entries imply it).
pub(crate) fn file_to_json(s: &mut String, f: &FileEntry, with_version: bool) {
    s.push_str("{\"path\":");
    push_str(s, &f.path);
    s.push_str(",\"rows\":");
    s.push_str(&f.rows.to_string());
    s.push_str(",\"minKey\":");
    push_str(s, &f.min_key);
    s.push_str(",\"maxKey\":");
    push_str(s, &f.max_key);
    s.push_str(",\"bytes\":");
    s.push_str(&f.bytes.to_string());
    if f.dels != 0 {
        s.push_str(",\"dels\":");
        s.push_str(&f.dels.to_string());
    }
    if with_version {
        s.push_str(",\"version\":");
        s.push_str(&f.version.to_string());
    }
    s.push('}');
}

pub(crate) fn json_string(s: &mut String, v: &str) {
    push_str(s, v);
}

pub(crate) fn int_field(m: &Map<String, Value>, k: &str) -> std::result::Result<i64, String> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n
            .as_i64()
            .ok_or_else(|| format!("{k}: {n} is not an int64")),
        Some(_) => Err(format!("{k}: not a number")),
    }
}

pub(crate) fn str_field(m: &Map<String, Value>, k: &str) -> std::result::Result<String, String> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(format!("{k}: not a string")),
    }
}

pub(crate) fn file_from_json(v: &Value) -> std::result::Result<FileEntry, String> {
    let m = match v {
        Value::Object(m) => m,
        Value::Null => return Ok(FileEntry::default()),
        _ => return Err("add: entry is not an object".into()),
    };
    Ok(FileEntry {
        path: str_field(m, "path")?,
        rows: int_field(m, "rows")?,
        min_key: str_field(m, "minKey")?,
        max_key: str_field(m, "maxKey")?,
        bytes: int_field(m, "bytes")?,
        dels: int_field(m, "dels")?,
        version: 0,
    })
}

pub(crate) const CHECKPOINT_SCHEMA: &str = concat!(
    r#"{"type":"record","name":"CheckpointFile","namespace":"org.runink.store.barn","fields":["#,
    r#"{"name":"path","type":"string"},{"name":"rows","type":"long"},"#,
    r#"{"name":"minKey","type":"string"},{"name":"maxKey","type":"string"},"#,
    r#"{"name":"bytes","type":"long"},{"name":"dels","type":"long"},{"name":"version","type":"long"}]}"#
);

pub(crate) fn marshal_cp(e: &mut Encoder, f: &FileEntry) {
    e.string(&f.path);
    e.long(f.rows);
    e.string(&f.min_key);
    e.string(&f.max_key);
    e.long(f.bytes);
    e.long(f.dels);
    e.long(f.version);
}

pub(crate) fn unmarshal_cp(
    d: &mut Decoder<'_>,
) -> std::result::Result<FileEntry, runi_avro::Error> {
    Ok(FileEntry {
        path: d.string()?,
        rows: d.long()?,
        min_key: d.string()?,
        max_key: d.string()?,
        bytes: d.long()?,
        dels: d.long()?,
        version: d.long()?,
    })
}

/// The live file set at one version. Once built and shared it is never
/// mutated — replay works on a private clone — so it can be cached and held
/// by snapshots on any number of threads.
#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) version: i64,
    pub(crate) files: HashMap<String, FileEntry>,
    /// The first version of the log this state was built from: 1, or the
    /// version of the import that restored the table.
    pub(crate) floor: i64,
    sorted: OnceLock<Vec<FileEntry>>,
}

impl Clone for State {
    fn clone(&self) -> Self {
        // A fresh order: the clone is about to be mutated by a replay.
        State {
            version: self.version,
            files: self.files.clone(),
            floor: self.floor,
            sorted: OnceLock::new(),
        }
    }
}

impl State {
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        State {
            floor: 1,
            ..State::default()
        }
    }

    pub(crate) fn at(version: i64, floor: i64, files: HashMap<String, FileEntry>) -> Self {
        State {
            version,
            files,
            floor,
            sorted: OnceLock::new(),
        }
    }

    /// The live files in commit order (Version, then path within a commit).
    /// Computed once per state and shared.
    ///
    /// Not by path alone: a data file is named for the microsecond it was
    /// created, and two files in one tick of a coarse clock would come back in
    /// random order. Version is assigned by the log and is the sequence meant.
    pub(crate) fn sorted_files(&self) -> &[FileEntry] {
        self.sorted.get_or_init(|| {
            let mut out: Vec<FileEntry> = self.files.values().cloned().collect();
            out.sort_unstable_by(|a, b| {
                a.version.cmp(&b.version).then_with(|| a.path.cmp(&b.path))
            });
            out
        })
    }

    /// The state after `e`, leaving `self` untouched.
    pub(crate) fn apply(&self, e: &LogEntry) -> Result<State> {
        let mut n = self.clone();
        n.apply_here(e)?;
        Ok(n)
    }

    /// Applies `e` IN PLACE, for a state no one else can see yet. A failed call
    /// leaves the state half-applied and fit only to be discarded. Replaying in
    /// place keeps a cold read linear in the log it replays.
    pub(crate) fn apply_here(&mut self, e: &LogEntry) -> Result<()> {
        if e.version != self.version + 1 || e.parent != self.version {
            return Err(corrupt(format!(
                "entry v{} (parent {}) does not follow v{}",
                e.version, e.parent, self.version
            )));
        }
        if e.op == OP_IMPORT && (!self.files.is_empty() || !e.remove.is_empty()) {
            return Err(corrupt(format!(
                "v{} is an import onto a non-empty table",
                e.version
            )));
        }
        self.version = e.version;
        self.sorted = OnceLock::new();
        for p in &e.remove {
            if self.files.remove(p).is_none() {
                return Err(corrupt(format!(
                    "v{} removes {p}, which is not live",
                    e.version
                )));
            }
        }
        for f in &e.add {
            if self.files.contains_key(&f.path) || !f.path.starts_with("data/") {
                return Err(corrupt(format!(
                    "v{} adds {} twice or outside data/",
                    e.version, f.path
                )));
            }
            let mut f = f.clone();
            f.version = e.version;
            self.files.insert(f.path.clone(), f);
        }
        Ok(())
    }
}

pub(crate) fn corrupt(msg: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Corrupt, format!("barn: corrupt table: {msg}"))
}
