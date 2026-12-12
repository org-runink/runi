// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Classic single-file Parquet checkpoints (`<version>.checkpoint.parquet`).
//!
//! One row per action (`protocol`, `metaData`, every live `add` and every
//! known `remove` tombstone) in the nested schema of the Delta protocol,
//! shredded into repetition/definition levels (Dremel) by a small generic
//! shredder. Reading looks leaves up by path, so checkpoints with extra
//! columns (`txn`, `*_parsed`, ...) from other writers still load.

use std::collections::{BTreeMap, HashMap};

use crate::log::{Action, AddFile, Metadata, Protocol, RemoveFile};
use crate::parquet::{self, Leaf, Logical, Physical, Repetition, SchemaElement};
use crate::schema::Schema;
use crate::table::Snapshot;
use crate::{Error, log};

use Repetition::{Optional, Repeated, Required};

enum Node {
    Leaf(&'static str, Physical, Logical, Repetition),
    Group(&'static str, Repetition, Logical, Vec<Node>),
}

fn s(name: &'static str) -> Node {
    Node::Leaf(name, Physical::ByteArray, Logical::String, Optional)
}
fn i64n(name: &'static str) -> Node {
    Node::Leaf(name, Physical::Int64, Logical::None, Optional)
}
fn i32n(name: &'static str) -> Node {
    Node::Leaf(name, Physical::Int32, Logical::None, Optional)
}
fn b(name: &'static str) -> Node {
    Node::Leaf(name, Physical::Boolean, Logical::None, Optional)
}
fn map(name: &'static str) -> Node {
    Node::Group(
        name,
        Optional,
        Logical::Map,
        vec![Node::Group(
            "key_value",
            Repeated,
            Logical::None,
            vec![
                Node::Leaf("key", Physical::ByteArray, Logical::String, Required),
                s("value"),
            ],
        )],
    )
}

fn checkpoint_schema() -> Vec<Node> {
    vec![
        Node::Group(
            "add",
            Optional,
            Logical::None,
            vec![
                s("path"),
                map("partitionValues"),
                i64n("size"),
                i64n("modificationTime"),
                b("dataChange"),
                s("stats"),
            ],
        ),
        Node::Group(
            "remove",
            Optional,
            Logical::None,
            vec![
                s("path"),
                i64n("deletionTimestamp"),
                b("dataChange"),
                b("extendedFileMetadata"),
                map("partitionValues"),
                i64n("size"),
            ],
        ),
        Node::Group(
            "metaData",
            Optional,
            Logical::None,
            vec![
                s("id"),
                s("name"),
                s("description"),
                Node::Group(
                    "format",
                    Optional,
                    Logical::None,
                    vec![s("provider"), map("options")],
                ),
                s("schemaString"),
                Node::Group(
                    "partitionColumns",
                    Optional,
                    Logical::List,
                    vec![Node::Group(
                        "list",
                        Repeated,
                        Logical::None,
                        vec![s("element")],
                    )],
                ),
                map("configuration"),
                i64n("createdTime"),
            ],
        ),
        Node::Group(
            "protocol",
            Optional,
            Logical::None,
            vec![i32n("minReaderVersion"), i32n("minWriterVersion")],
        ),
    ]
}

fn flatten(nodes: &[Node], out: &mut Vec<SchemaElement>) {
    for n in nodes {
        match n {
            Node::Leaf(name, p, l, r) => out.push(SchemaElement::leaf(name, *p, *r, *l)),
            Node::Group(name, r, l, ch) => {
                out.push(SchemaElement::group(name, *r, ch.len(), *l));
                flatten(ch, out);
            }
        }
    }
}

fn leaf_count(n: &Node) -> usize {
    match n {
        Node::Leaf(..) => 1,
        Node::Group(_, _, _, ch) => ch.iter().map(leaf_count).sum(),
    }
}

/// A value to shred: mirrors the schema tree.
enum NV<'a> {
    Null,
    I32(i32),
    I64(i64),
    Bool(bool),
    Str(&'a str),
    Group(Vec<NV<'a>>),
    Rep(Vec<NV<'a>>),
}

fn opt_str(v: Option<&str>) -> NV<'_> {
    v.map_or(NV::Null, NV::Str)
}

fn map_nv(m: &BTreeMap<String, Option<String>>) -> NV<'_> {
    NV::Group(vec![NV::Rep(
        m.iter()
            .map(|(k, v)| NV::Group(vec![NV::Str(k), opt_str(v.as_deref())]))
            .collect(),
    )])
}

struct Shredder {
    leaves: Vec<Leaf>,
}

impl Shredder {
    fn emit_null(&mut self, node: &Node, first: usize, rep: u8, def: u8) {
        for l in &mut self.leaves[first..first + leaf_count(node)] {
            if l.max_rep > 0 {
                l.rep.push(rep);
            }
            if l.max_def > 0 {
                l.def.push(def);
            }
            l.num_values += 1;
        }
    }

    /// `rep_depth` is the number of repeated ancestors of `node`.
    fn shred(
        &mut self,
        node: &Node,
        v: &NV<'_>,
        first: usize,
        rep: u8,
        def: u8,
        rep_depth: u8,
    ) -> Result<(), Error> {
        let r = match node {
            Node::Leaf(_, _, _, r) | Node::Group(_, r, _, _) => *r,
        };
        match r {
            Optional if matches!(v, NV::Null) => {
                self.emit_null(node, first, rep, def);
                Ok(())
            }
            Optional => self.content(node, v, first, rep, def + 1, rep_depth),
            Required => self.content(node, v, first, rep, def, rep_depth),
            Repeated => {
                let NV::Rep(items) = v else {
                    return Err(Error::Format("checkpoint: repeated value expected".into()));
                };
                if items.is_empty() {
                    self.emit_null(node, first, rep, def);
                    return Ok(());
                }
                let depth = rep_depth + 1;
                for (i, item) in items.iter().enumerate() {
                    let r = if i == 0 { rep } else { depth };
                    self.content(node, item, first, r, def + 1, depth)?;
                }
                Ok(())
            }
        }
    }

    fn content(
        &mut self,
        node: &Node,
        v: &NV<'_>,
        first: usize,
        rep: u8,
        def: u8,
        rep_depth: u8,
    ) -> Result<(), Error> {
        match node {
            Node::Group(_, _, _, children) => {
                let NV::Group(vals) = v else {
                    return Err(Error::Format("checkpoint: group value expected".into()));
                };
                if vals.len() != children.len() {
                    return Err(Error::Format("checkpoint: group width".into()));
                }
                let mut at = first;
                for (c, cv) in children.iter().zip(vals) {
                    self.shred(c, cv, at, rep, def, rep_depth)?;
                    at += leaf_count(c);
                }
                Ok(())
            }
            Node::Leaf(_, p, _, _) => {
                let l = &mut self.leaves[first];
                if l.max_rep > 0 {
                    l.rep.push(rep);
                }
                if l.max_def > 0 {
                    l.def.push(def);
                }
                l.num_values += 1;
                match (p, v) {
                    (Physical::Int32, NV::I32(x)) => l.plain.extend_from_slice(&x.to_le_bytes()),
                    (Physical::Int64, NV::I64(x)) => l.plain.extend_from_slice(&x.to_le_bytes()),
                    (Physical::ByteArray, NV::Str(x)) => {
                        parquet::push_byte_array(&mut l.plain, x.as_bytes())
                    }
                    (Physical::Boolean, NV::Bool(x)) => {
                        let k = l.num_defined;
                        if k.is_multiple_of(8) {
                            l.plain.push(0);
                        }
                        if *x && let Some(last) = l.plain.last_mut() {
                            *last |= 1 << (k % 8);
                        }
                    }
                    _ => return Err(Error::Format("checkpoint: leaf value type".into())),
                }
                l.num_defined += 1;
                Ok(())
            }
        }
    }
}

fn action_row<'a>(a: &'a Action, schema_json: &'a str) -> Vec<NV<'a>> {
    let mut row = vec![NV::Null, NV::Null, NV::Null, NV::Null];
    match a {
        Action::Add(f) => {
            row[0] = NV::Group(vec![
                NV::Str(&f.path),
                map_nv(&f.partition_values),
                NV::I64(f.size),
                NV::I64(f.modification_time),
                NV::Bool(f.data_change),
                opt_str(f.stats.as_deref()),
            ]);
        }
        Action::Remove(r) => {
            row[1] = NV::Group(vec![
                NV::Str(&r.path),
                r.deletion_timestamp.map_or(NV::Null, NV::I64),
                NV::Bool(r.data_change),
                NV::Bool(true),
                map_nv(&r.partition_values),
                r.size.map_or(NV::Null, NV::I64),
            ]);
        }
        Action::Metadata(m) => {
            row[2] = NV::Group(vec![
                NV::Str(&m.id),
                opt_str(m.name.as_deref()),
                NV::Null,
                NV::Group(vec![
                    NV::Str("parquet"),
                    NV::Group(vec![NV::Rep(Vec::new())]),
                ]),
                NV::Str(schema_json),
                NV::Group(vec![NV::Rep(
                    m.partition_columns
                        .iter()
                        .map(|c| NV::Group(vec![NV::Str(c)]))
                        .collect(),
                )]),
                NV::Group(vec![NV::Rep(
                    m.configuration
                        .iter()
                        .map(|(k, v)| NV::Group(vec![NV::Str(k), NV::Str(v)]))
                        .collect(),
                )]),
                m.created_time.map_or(NV::Null, NV::I64),
            ]);
        }
        Action::Protocol(p) => {
            row[3] = NV::Group(vec![
                NV::I32(p.min_reader_version),
                NV::I32(p.min_writer_version),
            ]);
        }
        Action::CommitInfo(_) => {}
    }
    row
}

/// Serialises the checkpoint of `snap`; returns the file and its row count.
pub(crate) fn write(snap: &Snapshot) -> Result<(Vec<u8>, usize), Error> {
    let nodes = checkpoint_schema();
    let mut elems = vec![SchemaElement::root(nodes.len())];
    flatten(&nodes, &mut elems);
    let levels = parquet::leaf_levels(&elems);
    let mut sh = Shredder {
        leaves: levels
            .iter()
            .map(|&(r, d)| Leaf {
                max_rep: r,
                max_def: d,
                ..Leaf::default()
            })
            .collect(),
    };
    let mut actions = Vec::with_capacity(snap.files.len() + snap.tombstones.len() + 2);
    actions.push(Action::Protocol(snap.protocol));
    actions.push(Action::Metadata(snap.metadata.clone()));
    actions.extend(snap.files.iter().cloned().map(Action::Add));
    let mut tombs: Vec<&RemoveFile> = snap.tombstones.values().collect();
    tombs.sort_by(|a, b| a.path.cmp(&b.path));
    actions.extend(tombs.into_iter().cloned().map(Action::Remove));
    let schema_json = snap.metadata.schema.to_delta_json();
    for a in &actions {
        let row = action_row(a, &schema_json);
        let mut first = 0;
        for (n, v) in nodes.iter().zip(&row) {
            sh.shred(n, v, first, 0, 0, 0)?;
            first += leaf_count(n);
        }
    }
    let bytes = parquet::write_file(&elems, &sh.leaves, actions.len(), &[])?;
    Ok((bytes, actions.len()))
}

/// The number of rows (actions) in a checkpoint file.
pub(crate) fn row_count(bytes: &[u8]) -> Result<usize, Error> {
    Ok(parquet::read_file(bytes)?.num_rows)
}

#[derive(Debug, Clone)]
enum LV {
    I32(i32),
    I64(i64),
    Bool(bool),
    Str(String),
}

/// One leaf's entries grouped by row: (def level, value when defined).
type RowEntries = Vec<Vec<(u8, Option<LV>)>>;

fn leaf_rows(e: &SchemaElement, leaf: &Leaf, num_rows: usize) -> Result<RowEntries, Error> {
    let p = e
        .physical
        .ok_or_else(|| Error::Format("checkpoint leaf type".into()))?;
    let mut vals: Vec<LV> = Vec::with_capacity(leaf.num_defined);
    match p {
        Physical::Int32 => vals.extend(
            leaf.plain
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| LV::I32(i32::from_le_bytes([c[0], c[1], c[2], c[3]]))),
        ),
        Physical::Int64 => vals.extend(leaf.plain.as_chunks::<8>().0.iter().map(|c| {
            let mut a = [0u8; 8];
            a.copy_from_slice(c);
            LV::I64(i64::from_le_bytes(a))
        })),
        Physical::Boolean => vals
            .extend((0..leaf.num_defined).map(|k| LV::Bool(leaf.plain[k / 8] >> (k % 8) & 1 == 1))),
        Physical::ByteArray => {
            for v in parquet::byte_arrays(&leaf.plain) {
                let v = std::str::from_utf8(v?)
                    .map_err(|_| Error::Format("checkpoint string not UTF-8".into()))?;
                vals.push(LV::Str(v.to_owned()));
            }
        }
        Physical::Double => return Err(Error::Format("checkpoint: unexpected double".into())),
    }
    if vals.len() != leaf.num_defined {
        return Err(Error::Format("checkpoint: value count".into()));
    }
    let mut rows: RowEntries = Vec::with_capacity(num_rows);
    let mut vi = vals.into_iter();
    for i in 0..leaf.num_values {
        let r = if leaf.max_rep > 0 { leaf.rep[i] } else { 0 };
        let d = if leaf.max_def > 0 { leaf.def[i] } else { 0 };
        if r == 0 {
            rows.push(Vec::new());
        }
        let v = if d == leaf.max_def { vi.next() } else { None };
        rows.last_mut()
            .ok_or_else(|| Error::Format("checkpoint: first level not a row start".into()))?
            .push((d, v));
    }
    if rows.len() != num_rows {
        return Err(Error::Format("checkpoint: row count".into()));
    }
    Ok(rows)
}

struct Cols {
    rows: HashMap<String, RowEntries>,
}

impl Cols {
    fn get(&self, path: &str) -> Option<&RowEntries> {
        self.rows.get(path)
    }

    /// The single (scalar) value of `path` in row `r`.
    fn scalar(&self, path: &str, r: usize) -> Option<&LV> {
        self.get(path)?.get(r)?.first()?.1.as_ref()
    }

    fn str(&self, path: &str, r: usize) -> Option<String> {
        match self.scalar(path, r)? {
            LV::Str(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn i64(&self, path: &str, r: usize) -> Option<i64> {
        match self.scalar(path, r)? {
            LV::I64(x) => Some(*x),
            LV::I32(x) => Some(i64::from(*x)),
            _ => None,
        }
    }

    fn bool(&self, path: &str, r: usize) -> Option<bool> {
        match self.scalar(path, r)? {
            LV::Bool(x) => Some(*x),
            _ => None,
        }
    }

    /// Whether the group whose leaf `path` sits `depth` optional levels
    /// below the root is present in row `r`.
    fn present(&self, path: &str, r: usize, depth: u8) -> bool {
        self.get(path)
            .and_then(|rows| rows.get(r))
            .and_then(|e| e.first())
            .is_some_and(|(d, _)| *d >= depth)
    }

    /// A map at `prefix` (".key_value.key"/".key_value.value" leaves) whose
    /// key leaf has definition level `elem_def` when an element exists.
    fn map(
        &self,
        prefix: &str,
        r: usize,
        elem_def: u8,
    ) -> Result<BTreeMap<String, Option<String>>, Error> {
        let mut out = BTreeMap::new();
        let (Some(keys), Some(vals)) = (
            self.find_suffix(prefix, "key"),
            self.find_suffix(prefix, "value"),
        ) else {
            return Ok(out);
        };
        let (Some(k), Some(v)) = (keys.get(r), vals.get(r)) else {
            return Ok(out);
        };
        if k.len() != v.len() {
            return Err(Error::Format("checkpoint: map key/value mismatch".into()));
        }
        for ((kd, kv), (_, vv)) in k.iter().zip(v) {
            if *kd < elem_def {
                continue;
            }
            let Some(LV::Str(key)) = kv else {
                return Err(Error::Format("checkpoint: map key".into()));
            };
            let val = match vv {
                Some(LV::Str(s)) => Some(s.clone()),
                _ => None,
            };
            out.insert(key.clone(), val);
        }
        Ok(out)
    }

    fn find_suffix(&self, prefix: &str, last: &str) -> Option<&RowEntries> {
        self.rows.iter().find_map(|(p, v)| {
            let rest = p.strip_prefix(prefix)?.strip_prefix('.')?;
            let mut parts = rest.split('.');
            let _repeated = parts.next()?;
            (parts.next()? == last && parts.next().is_none()).then_some(v)
        })
    }
}

/// Loads a checkpoint file as the snapshot at `version`.
pub(crate) fn read(bytes: &[u8], version: u64) -> Result<Snapshot, Error> {
    let file = parquet::read_file(bytes)?;
    let paths = parquet::leaf_paths(&file.schema)?;
    let elems: Vec<&SchemaElement> = file
        .schema
        .iter()
        .skip(1)
        .filter(|e| e.num_children == 0)
        .collect();
    let mut rows = HashMap::new();
    for ((p, e), leaf) in paths.iter().zip(&elems).zip(&file.leaves) {
        let top = p.first().map(String::as_str);
        if matches!(top, Some("add" | "remove" | "metaData" | "protocol")) {
            rows.insert(p.join("."), leaf_rows(e, leaf, file.num_rows)?);
        }
    }
    let c = Cols { rows };
    let mut actions = Vec::with_capacity(file.num_rows);
    for r in 0..file.num_rows {
        if c.present("add.path", r, 1) {
            actions.push(Action::Add(AddFile {
                path: c
                    .str("add.path", r)
                    .ok_or_else(|| Error::Format("checkpoint add without path".into()))?,
                partition_values: c.map("add.partitionValues", r, 3)?,
                size: c
                    .i64("add.size", r)
                    .ok_or_else(|| Error::Format("checkpoint add without size".into()))?,
                modification_time: c.i64("add.modificationTime", r).unwrap_or(0),
                data_change: c.bool("add.dataChange", r).unwrap_or(false),
                stats: c.str("add.stats", r),
            }));
        } else if c.present("remove.path", r, 1) {
            actions.push(Action::Remove(RemoveFile {
                path: c
                    .str("remove.path", r)
                    .ok_or_else(|| Error::Format("checkpoint remove without path".into()))?,
                deletion_timestamp: c.i64("remove.deletionTimestamp", r),
                data_change: c.bool("remove.dataChange", r).unwrap_or(false),
                partition_values: c.map("remove.partitionValues", r, 3)?,
                size: c.i64("remove.size", r),
            }));
        } else if c.present("metaData.id", r, 1) {
            let schema = Schema::from_delta_json(
                &c.str("metaData.schemaString", r)
                    .ok_or_else(|| Error::Format("checkpoint metaData without schema".into()))?,
            )?;
            let mut partition_columns = Vec::new();
            if let Some(list) = c.find_suffix("metaData.partitionColumns", "element") {
                for (d, v) in list.get(r).into_iter().flatten() {
                    // metaData(1) partitionColumns(2) list(3) element(4).
                    if *d >= 4
                        && let Some(LV::Str(s)) = v
                    {
                        partition_columns.push(s.clone());
                    }
                }
            }
            let configuration = c
                .map("metaData.configuration", r, 3)?
                .into_iter()
                .filter_map(|(k, v)| Some((k, v?)))
                .collect();
            actions.push(Action::Metadata(Metadata {
                id: c.str("metaData.id", r).unwrap_or_default(),
                name: c.str("metaData.name", r),
                schema,
                partition_columns,
                configuration,
                created_time: c.i64("metaData.createdTime", r),
            }));
        } else if c.present("protocol.minReaderVersion", r, 1) {
            let int = |k: &str| {
                c.i64(k, r)
                    .and_then(|x| i32::try_from(x).ok())
                    .ok_or_else(|| Error::Format(format!("checkpoint {k}")))
            };
            actions.push(Action::Protocol(Protocol {
                min_reader_version: int("protocol.minReaderVersion")?,
                min_writer_version: int("protocol.minWriterVersion")?,
            }));
        }
    }
    let _ = log::MIN_READER_VERSION;
    Snapshot::from_actions(version, actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{DataType, Field};

    fn snap() -> Snapshot {
        let schema = Schema::new(vec![
            Field::new("day", DataType::String, true),
            Field::new("v", DataType::Long, true),
        ])
        .unwrap();
        let mut pv = BTreeMap::new();
        pv.insert("day".to_string(), Some("2026-11-28".to_string()));
        let mut pv_null = BTreeMap::new();
        pv_null.insert("day".to_string(), None);
        let actions = vec![
            Action::Protocol(Protocol {
                min_reader_version: 1,
                min_writer_version: 2,
            }),
            Action::Metadata(Metadata {
                id: "tid".into(),
                name: None,
                schema,
                partition_columns: vec!["day".into()],
                configuration: [("k".to_string(), "v".to_string())].into_iter().collect(),
                created_time: Some(1),
            }),
            Action::Add(AddFile {
                path: "day=2026-11-28/a.parquet".into(),
                partition_values: pv.clone(),
                size: 100,
                modification_time: 2,
                data_change: true,
                stats: Some(r#"{"numRecords":4}"#.into()),
            }),
            Action::Add(AddFile {
                path: "day=__HIVE_DEFAULT_PARTITION__/b.parquet".into(),
                partition_values: pv_null,
                size: 50,
                modification_time: 3,
                data_change: false,
                stats: None,
            }),
            Action::Remove(RemoveFile {
                path: "day=2026-11-28/old.parquet".into(),
                deletion_timestamp: Some(9),
                data_change: true,
                partition_values: pv,
                size: Some(7),
            }),
        ];
        Snapshot::from_actions(5, actions).unwrap()
    }

    #[test]
    fn checkpoint_round_trip() {
        let s = snap();
        let (bytes, n) = write(&s).unwrap();
        assert_eq!(n, 5);
        assert_eq!(row_count(&bytes).unwrap(), 5);
        let back = read(&bytes, 5).unwrap();
        assert_eq!(back.version, 5);
        assert_eq!(back.protocol, s.protocol);
        assert_eq!(back.metadata, s.metadata);
        assert_eq!(back.files, s.files);
        assert_eq!(back.tombstones, s.tombstones);
    }

    #[test]
    fn checkpoint_levels_follow_dremel() {
        let s = snap();
        let (bytes, _) = write(&s).unwrap();
        let f = parquet::read_file(&bytes).unwrap();
        let paths = parquet::leaf_paths(&f.schema).unwrap();
        let at = |p: &str| paths.iter().position(|x| x.join(".") == p).unwrap();
        // add.partitionValues.key_value.key: max rep 1, max def 3.
        let k = &f.leaves[at("add.partitionValues.key_value.key")];
        assert_eq!((k.max_rep, k.max_def), (1, 3));
        // Rows: protocol, metaData (no add: def 0), add a (def 3), add b
        // (def 3), remove (def 0).
        assert_eq!(k.def, [0, 0, 3, 3, 0]);
        assert_eq!(k.rep, [0, 0, 0, 0, 0]);
        // The value leaf is optional below: b's null value has def 3.
        let v = &f.leaves[at("add.partitionValues.key_value.value")];
        assert_eq!(v.max_def, 4);
        assert_eq!(v.def, [0, 0, 4, 3, 0]);
        // metaData.partitionColumns.list.element: one element in row 1.
        let e = &f.leaves[at("metaData.partitionColumns.list.element")];
        assert_eq!((e.max_rep, e.max_def), (1, 4));
        assert_eq!(e.def, [0, 4, 0, 0, 0]);
        // metaData.format.options is an empty map: def 2 (format=1? no:
        // metaData 1, format 2, options 3 -> empty map stops at 3).
        let o = &f.leaves[at("metaData.format.options.key_value.key")];
        assert_eq!(o.def, [0, 3, 0, 0, 0]);
        // protocol.minReaderVersion is an INT32 leaf.
        let pe = f
            .schema
            .iter()
            .find(|e| e.name == "minReaderVersion")
            .unwrap();
        assert_eq!(pe.physical, Some(Physical::Int32));
    }
}
