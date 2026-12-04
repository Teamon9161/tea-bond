use super::Bond;
// use crate::SmallStr;
use anyhow::Result;
// use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::ops::Deref;
use std::{
    // collections::HashMap,
    path::Path,
    sync::Arc,
};

/// A cached bond that wraps an `Arc<Bond>` for efficient sharing and caching.
///
/// This struct is used to store bonds in a global cache (`BOND_DICT`) to avoid
/// redundant reads or computations. It implements `Deref` to allow direct access
/// to the underlying `Bond` type.
#[derive(Clone, PartialEq, Eq)]
pub struct CachedBond(Arc<Bond>);

impl Default for CachedBond {
    fn default() -> Self {
        Self::new("", None).unwrap()
    }
}

impl Serialize for CachedBond {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for CachedBond {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let bond = Bond::deserialize(deserializer)?;
        Ok(Self::from_bond(bond))
    }
}

impl Deref for CachedBond {
    type Target = Bond;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::fmt::Debug for CachedBond {
    #[inline]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl CachedBond {
    /// Creates a new `CachedBond` from a bond code and an optional path.
    ///
    /// If the bond is already cached, it returns the cached instance. Otherwise,
    /// it reads the bond from the specified path (or the default path if `None`),
    /// caches it, and returns the new instance.
    ///
    /// # Arguments
    /// * `bond_code` - The code identifying the bond.
    /// * `path` - An optional path to read the bond from. If `None`, the default path is used.
    ///
    /// # Returns
    /// A `Result` containing the `CachedBond` if successful, or an error if the bond could not be read.
    pub fn new(bond_code: &str, path: Option<&Path>) -> Result<Self> {
        // default bond is not cached
        if bond_code.is_empty() {
            let bond = Bond::default();
            return Ok(Self::from_bond(bond));
        }
        Ok(Self(Bond::read(bond_code, path, false)?))
    }

    /// Wraps `bond` as-is, without reading or writing the cache.
    ///
    /// For bonds built from user-supplied fields (e.g. `Bond.from_json`): the
    /// result must hold exactly those fields even if the code is already cached,
    /// and must not leak into the cache unless the caller saves it.
    pub fn detached(bond: Bond) -> Self {
        Self(Arc::new(bond))
    }

    pub fn into_raw(self) -> *const Bond {
        Arc::into_raw(self.0)
    }

    pub fn as_mut_ptr(&self) -> *mut Bond {
        Arc::as_ptr(&self.0) as *mut Bond
    }

    /// Creates a `CachedBond` from a raw pointer to a `Bond`.
    ///
    /// # Safety
    /// The pointer must have been created by `into_raw` and not been freed.
    /// Calling this function with an invalid pointer is undefined behavior.
    pub unsafe fn from_raw(ptr: *const Bond) -> Self {
        let inner = unsafe { Arc::from_raw(ptr) };
        Self(inner)
    }

    /// Creates a `CachedBond` from a bond (or an `Arc<Bond>`) and caches it.
    ///
    /// If the bond is already cached, it returns the cached instance. Otherwise,
    /// it caches the bond and returns the new instance.
    ///
    /// This intentionally prefers whatever's already cached over `bond` — this
    /// also backs `Deserialize for CachedBond`, so a `Bond` embedded in some
    /// unrelated deserialized snapshot (e.g. an old PnL report) must not clobber
    /// the live cache for that code. Callers that just fetched genuinely fresh
    /// data (e.g. a Wind download) and want it to win must call
    /// `bond.save_disk(false)` themselves *before* converting into a
    /// `CachedBond`, so this lookup finds the fresh entry already in place.
    ///
    /// # Arguments
    /// * `bond` - A bond or an `Arc<Bond>` to cache.
    ///
    /// # Returns
    /// A `CachedBond` instance.
    #[inline]
    pub fn from_bond(bond: impl Into<Arc<Bond>>) -> Self {
        let bond = bond.into();
        let code = bond.bond_code();
        if let Ok(cached_bond) = Bond::read_disk(code) {
            Self(cached_bond)
        } else {
            bond.save_disk(false).unwrap();
            Self(bond)
        }
    }
}
