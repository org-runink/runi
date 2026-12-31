// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Table schemas (Delta JSON schema strings) and columnar batches.

use serde_json::{Value as Json, json};

use crate::Error;

/// The column types a table can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataType {
    /// 64-bit signed integer (Delta `long`, Parquet INT64).
    Long,
    /// IEEE 754 double (Delta `double`, Parquet DOUBLE).
    Double,
    /// Delta `boolean`, Parquet BOOLEAN.
    Boolean,
    /// UTF-8 text (Delta `string`, Parquet BYTE_ARRAY + STRING).
    String,
    /// Microseconds since the Unix epoch, UTC (Delta `timestamp`, Parquet
    /// INT64 + TIMESTAMP(MICROS, isAdjustedToUTC)).
    Timestamp,
}

impl DataType {
    /// The Delta schema type name.
    pub fn delta_name(self) -> &'static str {
        match self {
            DataType::Long => "long",
            DataType::Double => "double",
            DataType::Boolean => "boolean",
            DataType::String => "string",
            DataType::Timestamp => "timestamp",
        }
    }

    fn from_delta_name(s: &str) -> Result<Self, Error> {
        Ok(match s {
            "long" => DataType::Long,
            "double" => DataType::Double,
            "boolean" => DataType::Boolean,
            "string" => DataType::String,
            "timestamp" => DataType::Timestamp,
            other => return Err(Error::Unsupported(format!("column type {other:?}"))),
        })
    }
}

/// One column of a schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Column name (unique within the schema).
    pub name: String,
    /// Column type.
    pub data_type: DataType,
    /// Whether the column may hold nulls.
    pub nullable: bool,
}

impl Field {
    /// A field.
    pub fn new(name: impl Into<String>, data_type: DataType, nullable: bool) -> Self {
        Field {
            name: name.into(),
            data_type,
            nullable,
        }
    }
}

/// An ordered list of uniquely named fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schema {
    fields: Vec<Field>,
}

impl Schema {
    /// A schema; names must be non-empty and unique.
    pub fn new(fields: Vec<Field>) -> Result<Self, Error> {
        if fields.is_empty() {
            return Err(Error::Schema("a schema needs at least one field".into()));
        }
        for (i, f) in fields.iter().enumerate() {
            if f.name.is_empty() {
                return Err(Error::Schema("empty field name".into()));
            }
            if fields[..i].iter().any(|g| g.name == f.name) {
                return Err(Error::Schema(format!("duplicate field {:?}", f.name)));
            }
        }
        Ok(Schema { fields })
    }

    /// The fields in order.
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    /// The index of the field named `name`.
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name == name)
    }

    /// The Delta `schemaString` JSON.
    pub fn to_delta_json(&self) -> String {
        let fields: Vec<Json> = self
            .fields
            .iter()
            .map(|f| {
                json!({
                    "name": f.name,
                    "type": f.data_type.delta_name(),
                    "nullable": f.nullable,
                    "metadata": {}
                })
            })
            .collect();
        json!({"type": "struct", "fields": fields}).to_string()
    }

    /// Parses a Delta `schemaString` of primitive columns.
    pub fn from_delta_json(s: &str) -> Result<Self, Error> {
        let v: Json = serde_json::from_str(s).map_err(|e| Error::Format(format!("schema: {e}")))?;
        if v.get("type").and_then(Json::as_str) != Some("struct") {
            return Err(Error::Format("schema: not a struct".into()));
        }
        let mut out = Vec::new();
        for f in v
            .get("fields")
            .and_then(Json::as_array)
            .ok_or_else(|| Error::Format("schema: no fields".into()))?
        {
            let name = f
                .get("name")
                .and_then(Json::as_str)
                .ok_or_else(|| Error::Format("schema: field without name".into()))?;
            let ty = f
                .get("type")
                .and_then(Json::as_str)
                .ok_or_else(|| Error::Unsupported(format!("nested type of column {name:?}")))?;
            let nullable = f.get("nullable").and_then(Json::as_bool).unwrap_or(true);
            out.push(Field::new(name, DataType::from_delta_name(ty)?, nullable));
        }
        Schema::new(out)
    }
}

/// One cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// Null.
    Null,
    /// A `long`.
    Long(i64),
    /// A `double`.
    Double(f64),
    /// A `boolean`.
    Boolean(bool),
    /// A `string`.
    String(String),
    /// A `timestamp` in microseconds since the epoch, UTC.
    Timestamp(i64),
}

/// The values of one column; `None` is null.
#[derive(Debug, Clone, PartialEq)]
pub enum Column {
    /// `long` values.
    Long(Vec<Option<i64>>),
    /// `double` values.
    Double(Vec<Option<f64>>),
    /// `boolean` values.
    Boolean(Vec<Option<bool>>),
    /// `string` values.
    String(Vec<Option<String>>),
    /// `timestamp` values (microseconds, UTC).
    Timestamp(Vec<Option<i64>>),
}

impl Column {
    /// An empty column of `ty`.
    pub fn empty(ty: DataType) -> Self {
        match ty {
            DataType::Long => Column::Long(Vec::new()),
            DataType::Double => Column::Double(Vec::new()),
            DataType::Boolean => Column::Boolean(Vec::new()),
            DataType::String => Column::String(Vec::new()),
            DataType::Timestamp => Column::Timestamp(Vec::new()),
        }
    }

    /// The column's type.
    pub fn data_type(&self) -> DataType {
        match self {
            Column::Long(_) => DataType::Long,
            Column::Double(_) => DataType::Double,
            Column::Boolean(_) => DataType::Boolean,
            Column::String(_) => DataType::String,
            Column::Timestamp(_) => DataType::Timestamp,
        }
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        match self {
            Column::Long(v) | Column::Timestamp(v) => v.len(),
            Column::Double(v) => v.len(),
            Column::Boolean(v) => v.len(),
            Column::String(v) => v.len(),
        }
    }

    /// Whether the column has no rows.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of nulls.
    pub fn null_count(&self) -> usize {
        match self {
            Column::Long(v) | Column::Timestamp(v) => v.iter().filter(|x| x.is_none()).count(),
            Column::Double(v) => v.iter().filter(|x| x.is_none()).count(),
            Column::Boolean(v) => v.iter().filter(|x| x.is_none()).count(),
            Column::String(v) => v.iter().filter(|x| x.is_none()).count(),
        }
    }

    /// The cell at `row`.
    pub fn get(&self, row: usize) -> Option<Value> {
        Some(match self {
            Column::Long(v) => v.get(row)?.map_or(Value::Null, Value::Long),
            Column::Timestamp(v) => v.get(row)?.map_or(Value::Null, Value::Timestamp),
            Column::Double(v) => v.get(row)?.map_or(Value::Null, Value::Double),
            Column::Boolean(v) => v.get(row)?.map_or(Value::Null, Value::Boolean),
            Column::String(v) => v
                .get(row)?
                .as_ref()
                .map_or(Value::Null, |s| Value::String(s.clone())),
        })
    }

    /// Appends one cell; the value must match the column type (or be null).
    pub fn push(&mut self, v: Value) -> Result<(), Error> {
        match (self, v) {
            (Column::Long(c), Value::Long(x)) => c.push(Some(x)),
            (Column::Long(c), Value::Null) => c.push(None),
            (Column::Timestamp(c), Value::Timestamp(x)) => c.push(Some(x)),
            (Column::Timestamp(c), Value::Null) => c.push(None),
            (Column::Double(c), Value::Double(x)) => c.push(Some(x)),
            (Column::Double(c), Value::Null) => c.push(None),
            (Column::Boolean(c), Value::Boolean(x)) => c.push(Some(x)),
            (Column::Boolean(c), Value::Null) => c.push(None),
            (Column::String(c), Value::String(x)) => c.push(Some(x)),
            (Column::String(c), Value::Null) => c.push(None),
            (c, v) => {
                return Err(Error::Schema(format!(
                    "value {v:?} does not fit a {} column",
                    c.data_type().delta_name()
                )));
            }
        }
        Ok(())
    }

    /// Appends all rows of `other` (same type).
    pub fn extend(&mut self, other: Column) -> Result<(), Error> {
        match (self, other) {
            (Column::Long(a), Column::Long(b)) | (Column::Timestamp(a), Column::Timestamp(b)) => {
                a.extend(b)
            }
            (Column::Double(a), Column::Double(b)) => a.extend(b),
            (Column::Boolean(a), Column::Boolean(b)) => a.extend(b),
            (Column::String(a), Column::String(b)) => a.extend(b),
            _ => return Err(Error::Schema("column type mismatch".into())),
        }
        Ok(())
    }

    /// The rows at `idx`, in that order.
    pub(crate) fn take(&self, idx: &[usize]) -> Column {
        match self {
            Column::Long(v) => Column::Long(idx.iter().map(|&i| v[i]).collect()),
            Column::Timestamp(v) => Column::Timestamp(idx.iter().map(|&i| v[i]).collect()),
            Column::Double(v) => Column::Double(idx.iter().map(|&i| v[i]).collect()),
            Column::Boolean(v) => Column::Boolean(idx.iter().map(|&i| v[i]).collect()),
            Column::String(v) => Column::String(idx.iter().map(|&i| v[i].clone()).collect()),
        }
    }

    /// `n` copies of `v` (a partition value restored on read).
    pub(crate) fn repeat(ty: DataType, v: &Value, n: usize) -> Result<Column, Error> {
        let mut c = Column::empty(ty);
        match (&mut c, v) {
            (Column::Long(c), Value::Long(x)) | (Column::Timestamp(c), Value::Timestamp(x)) => {
                c.resize(n, Some(*x))
            }
            (Column::Double(c), Value::Double(x)) => c.resize(n, Some(*x)),
            (Column::Boolean(c), Value::Boolean(x)) => c.resize(n, Some(*x)),
            (Column::String(c), Value::String(x)) => c.resize(n, Some(x.clone())),
            (Column::Long(c), Value::Null) | (Column::Timestamp(c), Value::Null) => {
                c.resize(n, None)
            }
            (Column::Double(c), Value::Null) => c.resize(n, None),
            (Column::Boolean(c), Value::Null) => c.resize(n, None),
            (Column::String(c), Value::Null) => c.resize(n, None),
            _ => return Err(Error::Schema("partition value type mismatch".into())),
        }
        Ok(c)
    }
}

/// Rows in columnar form, one [`Column`] per schema field, in schema order.
#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    columns: Vec<Column>,
}

impl Batch {
    /// A batch; every column must have the same length.
    pub fn new(columns: Vec<Column>) -> Result<Self, Error> {
        if let Some(first) = columns.first() {
            let n = first.len();
            if columns.iter().any(|c| c.len() != n) {
                return Err(Error::Schema("columns differ in length".into()));
            }
        }
        Ok(Batch { columns })
    }

    /// An empty batch for `schema`.
    pub fn empty(schema: &Schema) -> Self {
        Batch {
            columns: schema
                .fields()
                .iter()
                .map(|f| Column::empty(f.data_type))
                .collect(),
        }
    }

    /// Builds a batch from rows of cells.
    pub fn from_rows(schema: &Schema, rows: &[Vec<Value>]) -> Result<Self, Error> {
        let mut b = Batch::empty(schema);
        for r in rows {
            if r.len() != b.columns.len() {
                return Err(Error::Schema("row width does not match schema".into()));
            }
            for (c, v) in b.columns.iter_mut().zip(r.iter().cloned()) {
                c.push(v)?;
            }
        }
        Ok(b)
    }

    /// The columns.
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// Consumes the batch into its columns.
    pub fn into_columns(self) -> Vec<Column> {
        self.columns
    }

    /// Number of rows.
    pub fn num_rows(&self) -> usize {
        self.columns.first().map_or(0, Column::len)
    }

    /// The row at `i` as cells.
    pub fn row(&self, i: usize) -> Option<Vec<Value>> {
        self.columns.iter().map(|c| c.get(i)).collect()
    }

    /// Appends all rows of `other`.
    pub fn append(&mut self, other: Batch) -> Result<(), Error> {
        if other.columns.len() != self.columns.len() {
            return Err(Error::Schema("batch width mismatch".into()));
        }
        for (a, b) in self.columns.iter_mut().zip(other.columns) {
            a.extend(b)?;
        }
        Ok(())
    }

    /// Checks the batch against `schema`: width, types and nullability.
    pub(crate) fn check(&self, schema: &Schema) -> Result<(), Error> {
        if self.columns.len() != schema.fields().len() {
            return Err(Error::Schema("batch width does not match schema".into()));
        }
        for (c, f) in self.columns.iter().zip(schema.fields()) {
            if c.data_type() != f.data_type {
                return Err(Error::Schema(format!(
                    "column {:?} has the wrong type",
                    f.name
                )));
            }
            if !f.nullable && c.null_count() > 0 {
                return Err(Error::Schema(format!(
                    "column {:?} is not nullable",
                    f.name
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_schema_string_round_trip() {
        let s = Schema::new(vec![
            Field::new("ts", DataType::Timestamp, false),
            Field::new("host", DataType::String, true),
            Field::new("free", DataType::Long, true),
            Field::new("load", DataType::Double, true),
            Field::new("ok", DataType::Boolean, true),
        ])
        .unwrap();
        let j = s.to_delta_json();
        assert!(j.contains(r#""type":"struct""#));
        assert_eq!(Schema::from_delta_json(&j).unwrap(), s);
    }

    #[test]
    fn schema_rules() {
        assert!(Schema::new(vec![]).is_err());
        assert!(
            Schema::new(vec![
                Field::new("a", DataType::Long, true),
                Field::new("a", DataType::Long, true)
            ])
            .is_err()
        );
        assert!(Schema::from_delta_json(
            r#"{"type":"struct","fields":[{"name":"m","type":{"type":"map"},"nullable":true,"metadata":{}}]}"#
        )
        .is_err());
    }

    #[test]
    fn batch_checks() {
        let s = Schema::new(vec![Field::new("a", DataType::Long, false)]).unwrap();
        let b = Batch::new(vec![Column::Long(vec![Some(1), None])]).unwrap();
        assert!(b.check(&s).is_err());
        assert!(Batch::new(vec![Column::Long(vec![Some(1)]), Column::Double(vec![])]).is_err());
        let mut c = Column::empty(DataType::Long);
        assert!(c.push(Value::String("x".into())).is_err());
    }
}
