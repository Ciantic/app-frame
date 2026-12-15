//! Typed relation descriptors connecting two `Queryable` models for `QueryGraph` and `include` navigation.

use crate::db::Cardinality;
use std::marker::PhantomData;

/// A typed relation edge from `Src` to `Dst` with local/target join columns.
#[derive(Debug)]
pub struct Relation<Src, Dst> {
    pub name: &'static str,
    pub cardinality: Cardinality,
    pub includable: bool,
    pub local_key: &'static [&'static str],
    pub target_key: &'static [&'static str],
    _marker: PhantomData<fn() -> (Src, Dst)>,
}

impl<Src, Dst> Clone for Relation<Src, Dst> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Src, Dst> Copy for Relation<Src, Dst> {}

impl<Src, Dst> Relation<Src, Dst> {
    /// Creates an includable relation edge from `Src` to `Dst`.
    pub const fn new(
        name: &'static str,
        cardinality: Cardinality,
        local_key: &'static [&'static str],
        target_key: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            cardinality,
            includable: true,
            local_key,
            target_key,
            _marker: PhantomData,
        }
    }

    /// Sets whether this relation may be navigated via `include`.
    pub const fn with_includable(mut self, includable: bool) -> Self {
        self.includable = includable;
        self
    }

    /// Constructs the inverse relation from `Dst` to `Src` by swapping `local_key` and `target_key`.
    pub const fn inverse(
        &self,
        name: &'static str,
        cardinality: Cardinality,
    ) -> Relation<Dst, Src> {
        Relation {
            name,
            cardinality,
            includable: self.includable,
            local_key: self.target_key,
            target_key: self.local_key,
            _marker: PhantomData,
        }
    }
}
