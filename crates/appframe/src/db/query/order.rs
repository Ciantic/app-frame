//! `ORDER BY` terms: a column and a direction after the filters; only `#[db(orderable)]` columns qualify.

use crate::db::Column;
use crate::db::Queryable;
use crate::db::query::ColumnRef;
use crate::db::query::capability::HasOrder;
use std::fmt;
use std::marker::PhantomData;

/// The direction of one `ORDER BY` term.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrderDirection {
    Asc,
    Desc,
}

impl OrderDirection {
    /// The direction as the annotation-free vocabulary spells it: `asc`, `desc`.
    pub fn as_str(self) -> &'static str {
        match self {
            OrderDirection::Asc => "asc",
            OrderDirection::Desc => "desc",
        }
    }

    /// The direction of that name, or `None` when no direction is spelled so.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "asc" => Some(OrderDirection::Asc),
            "desc" => Some(OrderDirection::Desc),
            _ => None,
        }
    }

    /// The names of both directions, for an error that lists what is accepted.
    pub fn names() -> impl Iterator<Item = &'static str> {
        ["asc", "desc"].into_iter()
    }
}

/// Type-erased `ORDER BY` term shared by `Query<M>` and nested `include_many` queries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawOrderTerm {
    pub column: String,
    pub direction: OrderDirection,
}

/// One `ORDER BY` term, usually from `ColumnRef::asc`/`desc`; `render()` validates it like any other term.
#[derive(Clone)]
pub struct OrderTerm<M: Queryable> {
    raw: RawOrderTerm,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Queryable> OrderTerm<M> {
    pub(crate) fn from_raw(raw: RawOrderTerm) -> Self {
        Self {
            raw,
            _marker: PhantomData,
        }
    }

    pub fn as_raw(&self) -> &RawOrderTerm {
        &self.raw
    }

    pub fn into_raw(self) -> RawOrderTerm {
        self.raw
    }

    pub fn asc(column: M::Column) -> Self {
        Self::from_raw(RawOrderTerm {
            column: column.name().to_owned(),
            direction: OrderDirection::Asc,
        })
    }

    pub fn desc(column: M::Column) -> Self {
        Self::from_raw(RawOrderTerm {
            column: column.name().to_owned(),
            direction: OrderDirection::Desc,
        })
    }
}

impl<M: Queryable> fmt::Debug for OrderTerm<M> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OrderTerm")
            .field("column", &self.raw.column)
            .field("direction", &self.raw.direction)
            .finish()
    }
}

impl<M: Queryable> PartialEq for OrderTerm<M> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<M: Queryable> Eq for OrderTerm<M> {}

impl<Tag: HasOrder<C>, C: Column, T> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    /// `ORDER BY "column" ASC`.
    pub fn asc(self) -> OrderTerm<C::Model> {
        OrderTerm::asc(self.column())
    }

    /// `ORDER BY "column" DESC`.
    pub fn desc(self) -> OrderTerm<C::Model> {
        OrderTerm::desc(self.column())
    }
}
