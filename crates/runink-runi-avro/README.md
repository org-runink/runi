<p align="center"><img src="https://raw.githubusercontent.com/org-runink/runi/main/assets/runi-logo-128.png" width="96" alt="Runi"></p>

# runi-avro

Apache Avro binary encoding and Object Container Files, std only.

Primitive types, records, arrays, maps, unions and enums; OCF read and write with the null and deflate codecs (raw DEFLATE implemented in std-only Rust). No schema resolution, registries, RPC, snappy or zstd. Apache Avro is a trademark of the Apache Software Foundation; this crate is independent of it.

```toml
[dependencies]
runi-avro = "0.1"
```

## Example

```rust
use runi_avro::{CODEC_DEFLATE, Decoder, Encoder, read_ocf_bytes, write_ocf};

let rows = vec![(1i64, "a".to_string()), (2, "b".to_string())];
let mut file = Vec::new();
write_ocf(&mut file, r#"{"type":"record","name":"R","fields":[]}"#, CODEC_DEFLATE, &rows,
    |e: &mut Encoder, r: &(i64, String)| { e.long(r.0); e.string(&r.1); })?;
let (hdr, back) = read_ocf_bytes(&file, |d: &mut Decoder<'_>| Ok((d.long()?, d.string()?)))?;
assert_eq!(hdr.codec, "deflate");
assert_eq!(back, rows);
# Ok::<(), runi_avro::Error>(())
```

## Known limitations

- The Avro object container format has no checksum for the `null` and `deflate` codecs. A flipped bit inside a block can decode to a different, still valid record. The reader rejects broken framing (sizes, counts, sync markers, truncation) but not altered content. Protect data at rest with authenticated encryption (the sibling `runi-seal` crate does this) or your own checksum.
- A block whose payload is longer than its record count accounts for is rejected as corrupt (`Error::Corrupt`); `read_ocf_partial` returns the records decoded before it.

API documentation: https://docs.rs/runi-avro

## Minimum supported Rust version

MSRV is in `Cargo.toml` (`rust-version`) and is raised only in a minor release.

## Licence

Apache-2.0 (see `LICENSE` and `NOTICE`). The Runink and Barn names are not licensed under it.