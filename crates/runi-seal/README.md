<p align="center"><img src="https://raw.githubusercontent.com/org-runink/runi/main/assets/runi-logo-128.png" width="96" alt="Runi"></p>

# runi-seal

AES-256-GCM envelope encryption for data at rest.

Every sealed object gets its own random data key, wrapped by a key-encryption key named by a key id, so a `KeyRing` can rotate keys. The authenticated context binds a blob to its name. There is no plaintext mode. Linux only.

```toml
[dependencies]
runi-seal = "0.1"
```

## Example

```rust
use runi_seal::{Kek, KeyRing, Sealer};

let ring = KeyRing::new(Kek::from_bytes([7; 32], "kek-2026-11")?);
let blob = ring.seal(b"orders/42", b"secret row")?;
assert_eq!(ring.open(b"orders/42", &blob)?, b"secret row");
// The context is bound: the same blob does not open under another name.
assert!(ring.open(b"orders/43", &blob).is_err());
# Ok::<(), runi_seal::Error>(())
```

API documentation: https://docs.rs/runi-seal

## Minimum supported Rust version

MSRV is in `Cargo.toml` (`rust-version`) and is raised only in a minor release.

## Licence

Apache-2.0 (see `LICENSE` and `NOTICE`). The Runink and Barn names are not licensed under it.