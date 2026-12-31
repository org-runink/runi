<p align="center"><img src="https://raw.githubusercontent.com/org-runink/runi/main/assets/runi-logo-128.png" width="96" alt="Runi"></p>

# runi-barn

Runink BARN engine: append-only, versioned key/value tables on an object store, with atomic commit across tables.

No database process: a table is a set of immutable Avro data files plus a JSON transaction log, coordinated only by the store's atomic create. Time travel to any retained version, compaction and vacuum, and every object sealed at rest with runi-seal.

```toml
[dependencies]
runi-barn = "0.2"
```

## Example

```rust
use runi_barn::{MemStore, Options, Row, Table};
use runi_context::Context;
use runi_seal::Kek;

let ctx = Context::background();
let kek = Kek::from_bytes([7; 32], "kek-1")?;
let tb = Table::open(MemStore::new(), kek, "acme", "events", Options::default())?;
let v = tb.put(&ctx, &[Row::new("a", b"hello")])?;
let (rec, found) = tb.get(&ctx, "a")?;
assert!(found && rec.payload == b"hello" && rec.version == v);

let snap = tb.snapshot(&ctx, v)?; // the table as it was at version v
assert_eq!(snap.scan(&ctx, "")?.len(), 1);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Multi-table atomic commit

A `Group` commits several tables together: one `put_if_absent` on a shared `_tx/` stream is the commit point for every table the transaction touches, so a reader sees all of the writes or none of them, and a crash at any step leaves either state intact. Tables are adopted into a group once (one-way: `writers_upgraded = true` acknowledges that every writer of those tables uses this release or later). See `MULTITABLE.md` for the format, limits and rolling-deploy rule, and `ERRORS.md` for the `BARN-MT-nnn` codes.

```rust
use runi_barn::{Group, MemStore, Options, Row};
use runi_context::Context;
use runi_seal::Kek;

let ctx = Context::background();
let kek = Kek::from_bytes([7; 32], "kek-1")?;
let g = Group::open(MemStore::new(), kek, "acme", "shop", Options::default())?;
g.adopt(&ctx, &["orders", "stock"], true)?;

let mut tx = g.begin()?;
tx.idempotency_key("order-8841"); // a retried commit with the same key applies once
tx.put("orders", &[Row::new("o-1", b"2 x sku-9")])?;
tx.put("stock", &[Row::new("sku-9", b"98")])?;
let c = tx.commit(&ctx)?;

// One consistent cut of both tables at the commit's group sequence.
let snap = g.snapshot(&ctx, c.seq)?;
assert_eq!(snap.scan(&ctx, "orders", "")?.len(), 1);
assert_eq!(snap.scan(&ctx, "stock", "")?.len(), 1);
# Ok::<(), Box<dyn std::error::Error>>(())
```

API documentation: https://docs.rs/runi-barn

## Minimum supported Rust version

MSRV is in `Cargo.toml` (`rust-version`) and is raised only in a minor release.

## Licence

Apache-2.0 (see `LICENSE` and `NOTICE`). The Runink and Barn names are not licensed under it.