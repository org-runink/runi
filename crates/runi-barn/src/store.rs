// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The object-store surface a table needs, and [`MemStore`], its in-memory
//! reference implementation.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock};

use runi_context::Context;

use crate::error::{Error, Result, check};

/// The object-store surface barn needs. Implement it over S3, GCS, MinIO, a
/// filesystem ([`FileStore`](crate::FileStore)) or anything else with an
/// atomic create; it is a trait so tests can inject faults too.
/// [`MemStore`] is a complete in-memory implementation.
///
/// A store holds bytes only. The [`Table`](crate::Table) seals every object
/// before it reaches the store and opens it after, so a store never sees
/// plaintext and needs no key.
///
/// Keys are slash-separated paths of the form `tables/<scope>/<table>/<path>`.
/// A store treats them as opaque strings: it must not clean, case-fold or
/// otherwise rewrite them, and a key read back from `list` must be accepted
/// unchanged by `get` and `delete`.
///
/// Two errors are part of the contract: `put_if_absent` reports a key that
/// already exists with [`ErrorKind::Exists`](crate::ErrorKind::Exists), and
/// `get` reports a missing key with
/// [`ErrorKind::NotFound`](crate::ErrorKind::NotFound). Any other error, from
/// either method, is a failure and is returned to the caller rather than read
/// as "taken" or "absent".
///
/// Every method must honour `ctx`, and all of them must be safe for concurrent
/// use: a table reads its data files in parallel, and any number of tables, in
/// this process or others, may share one store.
pub trait Store: Send + Sync {
    /// Stores `data` under `key`, creating or replacing it. barn uses it only
    /// for the advisory `_checkpoint/_last` hint.
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()>;

    /// Stores `data` under `key` only if `key` does not exist; otherwise
    /// returns an `Exists` error and leaves the object untouched. It must be an
    /// atomic create: when several callers race for one key, exactly one
    /// succeeds. Everything the table's correctness rests on is that one
    /// primitive.
    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()>;

    /// Returns the whole object stored under `key`, or a `NotFound` error.
    /// An object whose `put_if_absent` or `put` has returned must be readable.
    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>>;

    /// Returns the full key of every object whose key begins with `prefix`, in
    /// any order. A plain string prefix, not a directory listing; complete,
    /// including every object whose create has returned. No match is an empty
    /// result, not an error.
    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>>;

    /// Removes `key`. Deleting a key that does not exist is not an error.
    fn delete(&self, ctx: &Context, key: &str) -> Result<()>;
}

impl<S: Store + ?Sized> Store for Arc<S> {
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        (**self).put(ctx, key, data)
    }
    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        (**self).put_if_absent(ctx, key, data)
    }
    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        (**self).get(ctx, key)
    }
    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>> {
        (**self).list(ctx, prefix)
    }
    fn delete(&self, ctx: &Context, key: &str) -> Result<()> {
        (**self).delete(ctx, key)
    }
}

/// A fault hook consulted before every atomic create (tests).
pub(crate) type FailHook = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

/// An in-memory [`Store`]: the reference implementation, and enough to run a
/// table in a test without any infrastructure.
///
/// It implements the one guarantee the table rests on — `put_if_absent` is an
/// atomic create — and is safe for concurrent use (readers share a read lock),
/// so the optimistic-concurrency paths are exercised honestly. It is not
/// durable, and it holds whatever bytes it is given: a table hands it sealed
/// objects, so it never holds plaintext either.
///
/// `MemStore::default()` is an empty store.
pub struct MemStore {
    /// Objects, split over [`SHARDS`] ordered maps by a hash of the key, so
    /// readers of different keys do not contend on one lock.
    objects: Vec<RwLock<BTreeMap<String, Arc<[u8]>>>>,
    fail_put_if_absent: RwLock<Option<FailHook>>,
}

/// How many ordered maps a [`MemStore`] splits its objects over.
const SHARDS: usize = 16;

impl Default for MemStore {
    fn default() -> Self {
        MemStore {
            objects: (0..SHARDS).map(|_| RwLock::new(BTreeMap::new())).collect(),
            fail_put_if_absent: RwLock::new(None),
        }
    }
}

impl std::fmt::Debug for MemStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemStore")
            .field("objects", &self.num_objects())
            .finish()
    }
}

impl MemStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many objects are stored.
    pub fn num_objects(&self) -> usize {
        self.objects
            .iter()
            .map(|s| s.read().unwrap_or_else(PoisonError::into_inner).len())
            .sum()
    }

    /// The shard `key` lives in. The last bytes of a key are the ones that
    /// vary (a version number, a random name), so they are what is hashed.
    fn shard(&self, key: &str) -> &RwLock<BTreeMap<String, Arc<[u8]>>> {
        let b = key.as_bytes();
        let mut h: u32 = 0x811c_9dc5;
        for &x in &b[b.len().saturating_sub(12)..] {
            h = (h ^ u32::from(x)).wrapping_mul(0x0100_0193);
        }
        &self.objects[(h >> 8) as usize % SHARDS]
    }

    /// Replaces an object unconditionally (tests corrupt objects with it).
    #[cfg(test)]
    pub(crate) fn overwrite(&self, key: &str, data: &[u8]) {
        self.shard(key)
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), Arc::from(data));
    }

    /// Installs (or with `None` removes) the fault hook `put_if_absent`
    /// consults. It is read under the lock and called after the lock is
    /// released, so a hook may use the store itself or replace itself.
    #[cfg(test)]
    pub(crate) fn set_fail_put_if_absent(&self, f: Option<FailHook>) {
        *self
            .fail_put_if_absent
            .write()
            .unwrap_or_else(PoisonError::into_inner) = f;
    }

    #[cfg(test)]
    pub(crate) fn fail_hook(&self) -> Option<FailHook> {
        self.fail_put_if_absent
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A store that encrypts every object at rest itself, for example an
/// encrypting backend (its authenticated context bound to the full key).
/// A table opened with [`Table::open_on_sealing_store`](crate::Table::open_on_sealing_store)
/// hands such a store its plaintext objects with no barn-side layer.
///
/// Implementing it is a promise: the store never persists a byte of an object
/// unsealed. [`FileStore`](crate::FileStore) does not make it and must be used
/// through [`Table::open`](crate::Table::open) with a sealer.
pub trait SealingStore: Store {}

/// Memory is not at rest: nothing a [`MemStore`] holds outlives the process.
impl SealingStore for MemStore {}

impl<S: SealingStore + ?Sized> SealingStore for Arc<S> {}

impl Store for MemStore {
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        check(ctx)?;
        self.shard(key)
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), Arc::from(data));
        Ok(())
    }

    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        check(ctx)?;
        let hook = self
            .fail_put_if_absent
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(key)?;
        }
        let mut objects = self
            .shard(key)
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if objects.contains_key(key) {
            return Err(Error::exists(key));
        }
        objects.insert(key.to_owned(), Arc::from(data));
        Ok(())
    }

    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        check(ctx)?;
        let objects = self
            .shard(key)
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        match objects.get(key) {
            Some(b) => Ok(b.to_vec()),
            None => Err(Error::not_found(key)),
        }
    }

    /// Sorted, so answers are deterministic (the contract allows any order).
    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>> {
        check(ctx)?;
        let mut out: Vec<String> = Vec::new();
        for shard in &self.objects {
            let objects = shard.read().unwrap_or_else(PoisonError::into_inner);
            // Each map is ordered, so its keys with the prefix are one
            // contiguous run starting at the prefix itself.
            out.extend(
                objects
                    .range::<str, _>((
                        std::ops::Bound::Included(prefix),
                        std::ops::Bound::Unbounded,
                    ))
                    .map(|(k, _)| k)
                    .take_while(|k| k.starts_with(prefix))
                    .cloned(),
            );
        }
        out.sort_unstable();
        Ok(out)
    }

    fn delete(&self, ctx: &Context, key: &str) -> Result<()> {
        check(ctx)?;
        self.shard(key)
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
        Ok(())
    }
}
