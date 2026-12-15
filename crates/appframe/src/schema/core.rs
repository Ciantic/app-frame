//! `Schema` trait, auto-deref `SchemaProbe` specialization, and primitive/std implementations.

use super::expr::SchemaExpr;
use std::marker::PhantomData;

pub trait Schema {
    fn schema() -> SchemaExpr;
}

/// Autoref probe allowing macros to query `Schema` when implemented without failing otherwise.
pub struct SchemaProbe<T: ?Sized>(PhantomData<fn() -> T>);

impl<T: ?Sized> SchemaProbe<T> {
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T: ?Sized> Default for SchemaProbe<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[doc(hidden)]
pub trait HasSchema {
    fn probe_schema(&self) -> SchemaExpr;
    fn probe_opt_schema(&self) -> Option<SchemaExpr>;
}

impl<T: Schema + ?Sized> HasSchema for &SchemaProbe<T> {
    fn probe_schema(&self) -> SchemaExpr {
        T::schema()
    }

    fn probe_opt_schema(&self) -> Option<SchemaExpr> {
        Some(T::schema())
    }
}

#[doc(hidden)]
pub trait FallbackSchema {
    fn probe_schema(&self) -> SchemaExpr;
    fn probe_opt_schema(&self) -> Option<SchemaExpr>;
}

impl<T: ?Sized> FallbackSchema for SchemaProbe<T> {
    fn probe_schema(&self) -> SchemaExpr {
        SchemaExpr::Unknown
    }

    fn probe_opt_schema(&self) -> Option<SchemaExpr> {
        None
    }
}

impl Schema for String {
    fn schema() -> SchemaExpr {
        SchemaExpr::String
    }
}

impl Schema for str {
    fn schema() -> SchemaExpr {
        SchemaExpr::String
    }
}

impl<T: Schema + ?Sized> Schema for &T {
    fn schema() -> SchemaExpr {
        T::schema()
    }
}

impl Schema for bool {
    fn schema() -> SchemaExpr {
        SchemaExpr::Boolean
    }
}

impl Schema for f32 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Number
    }
}

impl Schema for f64 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Number
    }
}

impl Schema for i8 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for i16 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for i32 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for i64 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for isize {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for u8 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for u16 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for u32 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for u64 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for usize {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for () {
    fn schema() -> SchemaExpr {
        SchemaExpr::Null
    }
}

impl Schema for serde_json::Value {
    fn schema() -> SchemaExpr {
        SchemaExpr::Unknown
    }
}

impl Schema for uuid::Uuid {
    fn schema() -> SchemaExpr {
        SchemaExpr::Uuid
    }
}

impl Schema for chrono::DateTime<chrono::Utc> {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoDatetime { offset: true }
    }
}

impl Schema for chrono::NaiveDateTime {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoDatetime { offset: false }
    }
}

impl Schema for chrono::NaiveDate {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoDate
    }
}

impl Schema for chrono::NaiveTime {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoTime
    }
}

impl Schema for rust_decimal::Decimal {
    fn schema() -> SchemaExpr {
        SchemaExpr::regex(SchemaExpr::String, r"^-?[0-9]+(\.[0-9]+)?$", "")
    }
}

impl<T: Schema> Schema for Option<T> {
    fn schema() -> SchemaExpr {
        SchemaExpr::exact_optional(T::schema())
    }
}

impl<T: Schema> Schema for Vec<T> {
    fn schema() -> SchemaExpr {
        SchemaExpr::array(T::schema())
    }
}

impl<T: Schema + ?Sized> Schema for Box<T> {
    fn schema() -> SchemaExpr {
        T::schema()
    }
}

impl<T: Schema + ?Sized> Schema for std::sync::Arc<T> {
    fn schema() -> SchemaExpr {
        T::schema()
    }
}

impl<T: Schema + ?Sized> Schema for std::rc::Rc<T> {
    fn schema() -> SchemaExpr {
        T::schema()
    }
}

impl<T: Schema + ToOwned + ?Sized> Schema for std::borrow::Cow<'_, T> {
    fn schema() -> SchemaExpr {
        T::schema()
    }
}

impl<K: Schema, V: Schema, S> Schema for std::collections::HashMap<K, V, S> {
    fn schema() -> SchemaExpr {
        SchemaExpr::Record {
            key: Box::new(K::schema()),
            value: Box::new(V::schema()),
        }
    }
}

impl<K: Schema, V: Schema> Schema for std::collections::BTreeMap<K, V> {
    fn schema() -> SchemaExpr {
        SchemaExpr::Record {
            key: Box::new(K::schema()),
            value: Box::new(V::schema()),
        }
    }
}

impl<K: Schema, V: Schema, S> Schema for indexmap::IndexMap<K, V, S> {
    fn schema() -> SchemaExpr {
        SchemaExpr::Record {
            key: Box::new(K::schema()),
            value: Box::new(V::schema()),
        }
    }
}

impl<T: Schema, S> Schema for std::collections::HashSet<T, S> {
    fn schema() -> SchemaExpr {
        SchemaExpr::array(T::schema())
    }
}

impl<T: Schema> Schema for std::collections::BTreeSet<T> {
    fn schema() -> SchemaExpr {
        SchemaExpr::array(T::schema())
    }
}

macro_rules! impl_tuple_schema {
    ($($name:ident),+ $(,)?) => {
        impl<$($name: Schema),+> Schema for ($($name,)+) {
            fn schema() -> SchemaExpr {
                SchemaExpr::Tuple(vec![$($name::schema()),+])
            }
        }
    };
}

impl_tuple_schema!(T0, T1);
impl_tuple_schema!(T0, T1, T2);
impl_tuple_schema!(T0, T1, T2, T3);
impl_tuple_schema!(T0, T1, T2, T3, T4);
impl_tuple_schema!(T0, T1, T2, T3, T4, T5);

#[cfg(test)]
mod tests {
    use super::*;

    struct LocalNoSchema;

    #[test]
    fn schema_probe_uses_has_schema_over_fallback() {
        assert_eq!(
            (&&SchemaProbe::<String>::new()).probe_schema(),
            SchemaExpr::String
        );
        assert_eq!(
            (&&SchemaProbe::<LocalNoSchema>::new()).probe_schema(),
            SchemaExpr::Unknown
        );
    }
}
