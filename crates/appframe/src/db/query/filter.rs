//! The filter tree, its operand, and the typed handle a column is filtered through.

use crate::db::Column;
use crate::db::Columns;
use crate::db::Queryable;
use crate::db::query::Bind;
use crate::db::query::BindList;
use crate::db::query::capability::ContainsArg;
use crate::db::query::capability::HasAny;
use crate::db::query::capability::HasBetween;
use crate::db::query::capability::HasContains;
use crate::db::query::capability::HasContainsAll;
use crate::db::query::capability::HasEndsWith;
use crate::db::query::capability::HasEq;
use crate::db::query::capability::HasGt;
use crate::db::query::capability::HasGte;
use crate::db::query::capability::HasILike;
use crate::db::query::capability::HasLike;
use crate::db::query::capability::HasLt;
use crate::db::query::capability::HasLte;
use crate::db::query::capability::HasNeq;
use crate::db::query::capability::HasNotAny;
use crate::db::query::capability::HasNotBetween;
use crate::db::query::capability::HasNotContains;
use crate::db::query::capability::HasNotContainsAll;
use crate::db::query::capability::HasNotEndsWith;
use crate::db::query::capability::HasNotILike;
use crate::db::query::capability::HasNotLike;
use crate::db::query::capability::HasNotOverlaps;
use crate::db::query::capability::HasNotStartsWith;
use crate::db::query::capability::HasOverlaps;
use crate::db::query::capability::HasStartsWith;
use crate::schema::FilterOperator;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

/// Type-erased filter node shared by `Query<M>`, nested `include_many` queries, and JSON serde.
#[derive(Clone, Debug)]
pub enum RawFilter {
    Leaf(RawLeaf),
    Group(RawGroup),
}

/// One type-erased comparison: a column name, the operator, and its operand.
#[derive(Clone, Debug)]
pub struct RawLeaf {
    pub column: String,
    pub operator: FilterOperator,
    pub operand: Operand,
}

/// A combinator and its children; every group renders in parentheses.
#[derive(Clone, Debug)]
pub struct RawGroup {
    pub combinator: Combinator,
    pub filters: Vec<RawFilter>,
}

impl PartialEq for RawFilter {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (RawFilter::Leaf(left), RawFilter::Leaf(right)) => {
                left.column == right.column
                    && left.operator == right.operator
                    && left.operand.eq_operand(&right.operand)
            }
            (RawFilter::Group(left), RawFilter::Group(right)) => {
                left.combinator == right.combinator && left.filters == right.filters
            }
            _ => false,
        }
    }
}

impl Eq for RawFilter {}

impl RawFilter {
    /// Flattens same-combinator children and drops one-child groups.
    pub fn normalize(self) -> Self {
        let RawFilter::Group(group) = self else {
            return self;
        };

        let mut filters = Vec::with_capacity(group.filters.len());
        for filter in group.filters {
            match filter.normalize() {
                RawFilter::Group(child) if child.combinator == group.combinator => {
                    filters.extend(child.filters);
                }
                other => filters.push(other),
            }
        }

        match filters.len() {
            1 => filters.pop().expect("one filter"),
            _ => RawFilter::Group(RawGroup {
                combinator: group.combinator,
                filters,
            }),
        }
    }
}

/// Typed filter expression for model `M`; wraps [`RawFilter`].
#[derive(Clone)]
pub struct Filter<M: Queryable> {
    raw: RawFilter,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Queryable> Filter<M> {
    pub(crate) fn from_raw(raw: RawFilter) -> Self {
        Self {
            raw,
            _marker: PhantomData,
        }
    }

    pub fn as_raw(&self) -> &RawFilter {
        &self.raw
    }

    pub fn into_raw(self) -> RawFilter {
        self.raw
    }

    /// A comparison with any operator and operand, for one no handle covers; `render()` validates it like any leaf.
    pub fn leaf(column: M::Column, operator: FilterOperator, operand: Operand) -> Self {
        Self::from_raw(RawFilter::Leaf(RawLeaf {
            column: column.name().to_owned(),
            operator,
            operand,
        }))
    }

    pub fn group(combinator: Combinator, filters: impl IntoIterator<Item = Filter<M>>) -> Self {
        Self::from_raw(RawFilter::Group(RawGroup {
            combinator,
            filters: filters.into_iter().map(Filter::into_raw).collect(),
        }))
    }

    pub fn and(filters: impl IntoIterator<Item = Filter<M>>) -> Self {
        Filter::group(Combinator::And, filters)
    }

    pub fn or(filters: impl IntoIterator<Item = Filter<M>>) -> Self {
        Filter::group(Combinator::Or, filters)
    }

    /// Flattens same-combinator children and drops one-child groups; opt-in, because it changes serialization.
    pub fn normalize(self) -> Self {
        Self::from_raw(self.raw.normalize())
    }
}

impl<M: Queryable> fmt::Debug for Filter<M> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.raw.fmt(formatter)
    }
}

impl<M: Queryable> PartialEq for Filter<M> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<M: Queryable> Eq for Filter<M> {}

/// What a leaf binds: the arity is in the type, so a hand-built tree cannot render two placeholders for one value.
#[derive(Clone)]
pub enum Operand {
    /// A single value.
    One(Arc<dyn Bind>),
    /// Two values, for `between`.
    Two(Arc<dyn Bind>, Arc<dyn Bind>),
    /// One list operand (single array param on PostgreSQL, or N scalar params on SQLite), and its element count.
    List {
        values: Arc<dyn BindList>,
        len: usize,
    },
    /// No value, for `is_null`, `is_not_null` and `neq` with `null`.
    None,
}

impl Operand {
    pub fn one(value: impl Bind) -> Self {
        Operand::One(Arc::new(value))
    }

    pub fn two(low: impl Bind, high: impl Bind) -> Self {
        Operand::Two(Arc::new(low), Arc::new(high))
    }

    pub fn list<T: Bind>(values: Vec<T>) -> Self
    where
        Vec<T>: BindList,
    {
        Operand::List {
            len: values.len(),
            values: Arc::new(values),
        }
    }

    /// The single value, for a leaf that binds one.
    pub fn value(&self) -> Option<&dyn Bind> {
        match self {
            Operand::One(value) => Some(&**value),
            _ => None,
        }
    }

    /// What the operand holds, for an error that says what arrived.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Operand::One(_) => "one value",
            Operand::Two(_, _) => "two values",
            Operand::List { .. } => "a list",
            Operand::None => "no value",
        }
    }

    fn eq_operand(&self, other: &Self) -> bool {
        match (self, other) {
            (Operand::One(left), Operand::One(right)) => left.eq_dyn(&**right),
            (Operand::Two(left_low, left_high), Operand::Two(right_low, right_high)) => {
                left_low.eq_dyn(&**right_low) && left_high.eq_dyn(&**right_high)
            }
            (
                Operand::List {
                    values: left,
                    len: left_len,
                },
                Operand::List {
                    values: right,
                    len: right_len,
                },
            ) => left_len == right_len && left.eq_dyn(&**right),
            (Operand::None, Operand::None) => true,
            _ => false,
        }
    }
}

impl fmt::Debug for Operand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Operand::One(value) => formatter.debug_tuple("One").field(value).finish(),
            Operand::Two(low, high) => formatter.debug_tuple("Two").field(low).field(high).finish(),
            Operand::List { values, len } => formatter
                .debug_struct("List")
                .field("values", values)
                .field("len", len)
                .finish(),
            Operand::None => formatter.write_str("None"),
        }
    }
}

/// How the children of a group combine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Combinator {
    /// Children must all hold; the top level is this one.
    #[default]
    And,
    /// Any child may hold.
    Or,
}

impl Combinator {
    /// The word the SQL and the JSON key both use.
    pub fn as_str(self) -> &'static str {
        match self {
            Combinator::And => "and",
            Combinator::Or => "or",
        }
    }
}

/// A column with its value type and capability tag; `<Model>::columns()` builds one per field.
pub struct ColumnRef<Tag, C: Column, T> {
    column: C,
    tag: PhantomData<fn() -> Tag>,
    value: PhantomData<fn() -> T>,
}

// Manual, so `Copy` does not require `Tag: Copy` or `T: Copy`.
impl<Tag, C: Column, T> Copy for ColumnRef<Tag, C, T> {}

impl<Tag, C: Column, T> Clone for ColumnRef<Tag, C, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Tag, C: Column, T> fmt::Debug for ColumnRef<Tag, C, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("ColumnRef")
            .field(&self.column.name())
            .finish()
    }
}

// No `PartialEq`: its `eq` would win over an undeclared operator and turn a missing operator into a type error.

impl<Tag, C: Column, T> ColumnRef<Tag, C, T> {
    /// The handle of a column, for the generated `columns()`.
    #[doc(hidden)]
    pub const fn new(column: C) -> Self {
        Self {
            column,
            tag: PhantomData,
            value: PhantomData,
        }
    }

    /// The column the handle names.
    pub const fn column(self) -> C {
        self.column
    }
}

impl<Tag, C: Column, T> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    /// `IS NULL`. Available on every column: on a `NOT NULL` one it simply matches nothing.
    pub fn is_null(self) -> Filter<C::Model> {
        Filter::leaf(self.column, FilterOperator::IsNull, Operand::None)
    }

    pub fn is_not_null(self) -> Filter<C::Model> {
        Filter::leaf(self.column, FilterOperator::IsNotNull, Operand::None)
    }

    fn leaf(self, operator: FilterOperator, operand: Operand) -> Filter<C::Model> {
        Filter::leaf(self.column, operator, operand)
    }
}

impl<Tag: HasEq<C>, C: Column, T: Bind> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn eq(self, value: impl Into<T>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Eq, Operand::one(value.into()))
    }
}

impl<Tag: HasNeq<C>, C: Column, T: Bind> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn neq(self, value: impl Into<T>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Neq, Operand::one(value.into()))
    }
}

impl<Tag: HasGt<C>, C: Column, T: Bind + PartialOrd> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn gt(self, value: impl Into<T>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Gt, Operand::one(value.into()))
    }
}

impl<Tag: HasGte<C>, C: Column, T: Bind + PartialOrd> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn gte(self, value: impl Into<T>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Gte, Operand::one(value.into()))
    }
}

impl<Tag: HasLt<C>, C: Column, T: Bind + PartialOrd> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn lt(self, value: impl Into<T>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Lt, Operand::one(value.into()))
    }
}

impl<Tag: HasLte<C>, C: Column, T: Bind + PartialOrd> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn lte(self, value: impl Into<T>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Lte, Operand::one(value.into()))
    }
}

impl<Tag: HasBetween<C>, C: Column, T: Bind + PartialOrd> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn between(self, low: impl Into<T>, high: impl Into<T>) -> Filter<C::Model> {
        self.leaf(
            FilterOperator::Between,
            Operand::two(low.into(), high.into()),
        )
    }
}

impl<Tag: HasNotBetween<C>, C: Column, T: Bind + PartialOrd> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn not_between(self, low: impl Into<T>, high: impl Into<T>) -> Filter<C::Model> {
        self.leaf(
            FilterOperator::NotBetween,
            Operand::two(low.into(), high.into()),
        )
    }
}

impl<Tag: HasAny<C>, C: Column, T: Bind> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn any<I>(self, values: I) -> Filter<C::Model>
    where
        I: IntoIterator,
        I::Item: Into<T>,
        Vec<T>: BindList,
    {
        let values: Vec<T> = values.into_iter().map(Into::into).collect();

        self.leaf(FilterOperator::Any, Operand::list(values))
    }
}

impl<Tag: HasNotAny<C>, C: Column, T: Bind> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
{
    pub fn not_any<I>(self, values: I) -> Filter<C::Model>
    where
        I: IntoIterator,
        I::Item: Into<T>,
        Vec<T>: BindList,
    {
        let values: Vec<T> = values.into_iter().map(Into::into).collect();

        self.leaf(FilterOperator::NotAny, Operand::list(values))
    }
}

impl<Tag: HasLike<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn like(self, pattern: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Like, Operand::one(pattern.into()))
    }
}

impl<Tag: HasILike<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn ilike(self, pattern: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::ILike, Operand::one(pattern.into()))
    }
}

impl<Tag: HasNotLike<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn not_like(self, pattern: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::NotLike, Operand::one(pattern.into()))
    }
}

impl<Tag: HasNotILike<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn not_ilike(self, pattern: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::NotILike, Operand::one(pattern.into()))
    }
}

impl<Tag: HasStartsWith<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn starts_with(self, prefix: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::StartsWith, Operand::one(prefix.into()))
    }
}

impl<Tag: HasEndsWith<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn ends_with(self, suffix: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::EndsWith, Operand::one(suffix.into()))
    }
}

impl<Tag: HasNotStartsWith<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn not_starts_with(self, prefix: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::NotStartsWith, Operand::one(prefix.into()))
    }
}

impl<Tag: HasNotEndsWith<C>, C: Column> ColumnRef<Tag, C, String>
where
    C::Model: Queryable<Column = C>,
{
    pub fn not_ends_with(self, suffix: impl Into<String>) -> Filter<C::Model> {
        self.leaf(FilterOperator::NotEndsWith, Operand::one(suffix.into()))
    }
}

impl<Tag: HasContains<C>, C: Column, T: ContainsArg> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
    T::Arg: Bind,
{
    pub fn contains(self, value: impl Into<T::Arg>) -> Filter<C::Model> {
        self.leaf(FilterOperator::Contains, Operand::one(value.into()))
    }
}

impl<Tag: HasNotContains<C>, C: Column, T: ContainsArg> ColumnRef<Tag, C, T>
where
    C::Model: Queryable<Column = C>,
    T::Arg: Bind,
{
    pub fn not_contains(self, value: impl Into<T::Arg>) -> Filter<C::Model> {
        self.leaf(FilterOperator::NotContains, Operand::one(value.into()))
    }
}

impl<Tag: HasOverlaps<C>, C: Column, T: Bind> ColumnRef<Tag, C, Vec<T>>
where
    C::Model: Queryable<Column = C>,
    Vec<T>: BindList,
{
    pub fn overlaps<I>(self, values: I) -> Filter<C::Model>
    where
        I: IntoIterator,
        I::Item: Into<T>,
    {
        let values: Vec<T> = values.into_iter().map(Into::into).collect();

        self.leaf(FilterOperator::Overlaps, Operand::list(values))
    }
}

impl<Tag: HasNotOverlaps<C>, C: Column, T: Bind> ColumnRef<Tag, C, Vec<T>>
where
    C::Model: Queryable<Column = C>,
    Vec<T>: BindList,
{
    pub fn not_overlaps<I>(self, values: I) -> Filter<C::Model>
    where
        I: IntoIterator,
        I::Item: Into<T>,
    {
        let values: Vec<T> = values.into_iter().map(Into::into).collect();

        self.leaf(FilterOperator::NotOverlaps, Operand::list(values))
    }
}

impl<Tag: HasContainsAll<C>, C: Column, T: Bind> ColumnRef<Tag, C, Vec<T>>
where
    C::Model: Queryable<Column = C>,
    Vec<T>: BindList,
{
    pub fn contains_all<I>(self, values: I) -> Filter<C::Model>
    where
        I: IntoIterator,
        I::Item: Into<T>,
    {
        let values: Vec<T> = values.into_iter().map(Into::into).collect();

        self.leaf(FilterOperator::ContainsAll, Operand::list(values))
    }
}

impl<Tag: HasNotContainsAll<C>, C: Column, T: Bind> ColumnRef<Tag, C, Vec<T>>
where
    C::Model: Queryable<Column = C>,
    Vec<T>: BindList,
{
    pub fn not_contains_all<I>(self, values: I) -> Filter<C::Model>
    where
        I: IntoIterator,
        I::Item: Into<T>,
    {
        let values: Vec<T> = values.into_iter().map(Into::into).collect();

        self.leaf(FilterOperator::NotContainsAll, Operand::list(values))
    }
}

/// What `select` accepts: a column, a handle, a set or a list; a handle reduces to its column with `column()`.
pub trait IntoColumns<C: Column> {
    fn into_columns(self) -> Columns<C>;
}

impl<C: Column> IntoColumns<C> for C {
    fn into_columns(self) -> Columns<C> {
        [self].into_iter().collect()
    }
}

impl<Tag, C: Column, T> IntoColumns<C> for ColumnRef<Tag, C, T> {
    fn into_columns(self) -> Columns<C> {
        [self.column].into_iter().collect()
    }
}

impl<C: Column> IntoColumns<C> for Columns<C> {
    fn into_columns(self) -> Columns<C> {
        self
    }
}

impl<C: Column, const N: usize> IntoColumns<C> for [C; N] {
    fn into_columns(self) -> Columns<C> {
        self.into_iter().collect()
    }
}

// Through a reference so a caller can pass a list it does not own; these do not overlap the impls above.
impl<C: Column, const N: usize> IntoColumns<C> for &[C; N] {
    fn into_columns(self) -> Columns<C> {
        self.iter().copied().collect()
    }
}

impl<C: Column> IntoColumns<C> for &[C] {
    fn into_columns(self) -> Columns<C> {
        self.iter().copied().collect()
    }
}

impl<C: Column> IntoColumns<C> for Vec<C> {
    fn into_columns(self) -> Columns<C> {
        self.into_iter().collect()
    }
}

impl<C: Column> IntoColumns<C> for &Vec<C> {
    fn into_columns(self) -> Columns<C> {
        self.iter().copied().collect()
    }
}

impl<C: Column> IntoColumns<C> for &Columns<C> {
    fn into_columns(self) -> Columns<C> {
        self.iter().collect()
    }
}
