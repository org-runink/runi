<p align="center"><img src="https://raw.githubusercontent.com/org-runink/runi/main/assets/runi-logo-128.png" width="96" alt="Runi"></p>

# runi-delta

Embedded Delta Lake tables, sealed at rest.

A table is a directory in the open Delta Lake format: Parquet data files plus a _delta_log of JSON commits, with optional checkpoints. Every file is sealed with runi-seal. Delta Lake is a trademark of its owners; this crate is independent of that project.

```toml
[dependencies]
runi-delta = "0.1"
```

## Example

```rust
use runi_delta::{Batch, Column, DataType, Field, Schema, Table};
use runi_seal::{Kek, KeyRing};

let dir = std::env::temp_dir().join(format!("runi-delta-readme-{}", std::process::id()));
let ring = KeyRing::new(Kek::from_bytes([7; 32], "kek-1")?);
let schema = Schema::new(vec![
    Field::new("ts", DataType::Timestamp, false),
    Field::new("disk_free", DataType::Long, true),
])?;
let table = Table::create(&dir, ring, schema, vec![], Some("health"))?;
let batch = Batch::new(vec![
    Column::Timestamp(vec![Some(1_000_000), Some(2_000_000)]),
    Column::Long(vec![Some(500), None]),
])?;
let v = table.append(&batch)?;
let snap = table.snapshot()?;
assert_eq!(snap.version(), v);
assert_eq!(table.scan(&snap)?.num_rows(), 2);
# std::fs::remove_dir_all(&dir).ok();
# Ok::<(), runi_delta::Error>(())
```

API documentation: https://docs.rs/runi-delta

## Minimum supported Rust version

MSRV is in `Cargo.toml` (`rust-version`) and is raised only in a minor release.

## Licence

Apache-2.0 (see `LICENSE` and `NOTICE`). The Runink and Barn names are not licensed under it.