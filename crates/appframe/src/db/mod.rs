//! Database building blocks: models, columns, queries, patches, inserts, merges, deletes, and DDL.

#[cfg(not(any(feature = "postgres", feature = "sqlite")))]
compile_error!("appframe requires at least one database feature: `postgres` or `sqlite`");

macro_rules! dispatch_dialect {
    ($dialect:expr, $module:ident::$operation:ident($($arg:expr),* $(,)?)) => {
        match $dialect {
            #[cfg(feature = "postgres")]
            $crate::db::Dialect::Postgres => $crate::db::postgres::$module::$operation($($arg),*),
            #[cfg(feature = "sqlite")]
            $crate::db::Dialect::Sqlite => $crate::db::sqlite::$module::$operation($($arg),*),
        }
    };
}

macro_rules! dispatch_backend {
    ($db:expr, $module:ident::$operation:ident($($arg:expr),* $(,)?)) => {
        match $db.as_backend() {
            #[cfg(feature = "postgres")]
            $crate::db::pool::BackendRef::Postgres(pg) => $crate::db::postgres::$module::$operation(pg, $($arg),*).await,
            #[cfg(feature = "sqlite")]
            $crate::db::pool::BackendRef::Sqlite(sq) => $crate::db::sqlite::$module::$operation(sq, $($arg),*).await,
        }
    };
}

#[doc(hidden)]
pub mod batch;
mod codec;
mod columns;
pub mod ddl;
pub mod delete;
mod dialect;
pub mod insert;
pub mod merge;
mod model;
pub mod patch;
mod pool;
#[cfg(feature = "postgres")]
pub mod postgres;
pub mod query;
mod select;
#[cfg(feature = "sqlite")]
pub mod sqlite;

pub use crate::schema::FilterOperator;
pub use appframe_macros::DbCodec;
pub use appframe_macros::DbDelete;
pub use appframe_macros::DbInsert;
pub use appframe_macros::DbMerge;
pub use appframe_macros::DbModel;
pub use appframe_macros::DbPatch;
pub use appframe_macros::DbProjection;
pub use appframe_macros::DbQuery;
pub use appframe_macros::DbType;
pub use appframe_macros::DbValue;
pub use appframe_macros::db_model;
pub use codec::ArrayElement;
pub use codec::DbArguments;
pub use codec::DbCodec;
pub use codec::DbRow;
pub use codec::FromDbRow;
pub use codec::ScalarKind;
pub use codec::ValueKind;
#[doc(hidden)]
pub use codec::assert_valid_query_ops;
pub use columns::Column;
pub use columns::Columns;
pub use delete::DeleteError;
pub use delete::DeleteKey;
pub use delete::DeleteLimits;
pub use delete::DeleteQuery;
pub use delete::RenderedDelete;
pub use delete::check_batch_preconditions as check_delete_preconditions;
pub use dialect::Dialect;
pub use dialect::DialectSql;
pub use dialect::SQLITE_NOW_EXPR;
pub use dialect::SQLITE_TIMESTAMP_FORMAT;
pub use dialect::SQLITE_UUIDV7_EXPR;
pub use indexmap;
pub use insert::Assignment;
pub use insert::InsertError;
pub use insert::InsertQuery;
pub use insert::InsertRow;
pub use insert::RenderedInsert;
pub use merge::MergeAction;
pub use merge::MergeColumnSpec;
pub use merge::MergeError;
pub use merge::MergeLimits;
pub use merge::MergeOutcome;
pub use merge::MergeQuery;
pub use merge::MergeRow;
pub use merge::MergeStep;
pub use merge::RenderedMerge;
pub use merge::check_batch_preconditions as check_merge_preconditions;
pub use model::AutoIncrement;
pub use model::Cardinality;
pub use model::ColumnMeta;
pub use model::DbType;
pub use model::Deletable;
pub use model::ErasedColumn;
pub use model::ForeignKey;
pub use model::ForeignKeyAction;
pub use model::Index;
pub use model::Insertable;
pub use model::Mergeable;
pub use model::Meta;
pub use model::Model;
pub use model::Patchable;
pub use model::PostgresTrigger;
pub use model::Queryable;
pub use model::SqliteTrigger;
pub use model::SubQuery;
pub use model::TableFragment;
pub use model::TableMeta;
pub use model::TriggerEvent;
pub use model::TriggerLevel;
pub use model::TriggerRef;
pub use model::TriggerTiming;
pub use model::UniqueKey;
pub use model::WriteGuardRow;
pub use patch::Patch;
pub use patch::PatchColumnSpec;
pub use patch::PatchError;
pub use patch::PatchLimits;
pub use patch::PatchQuery;
pub use patch::PatchRow;
pub use patch::RenderedPatch;
pub use patch::check_batch_preconditions as check_patch_preconditions;
pub use pool::AnyDb;
pub use pool::Db;
#[cfg(feature = "postgres")]
pub use postgres::PgDb;
pub use query::Bind;
pub use query::BindList;
pub use query::ColumnRef;
pub use query::Combinator;
pub use query::Filter;
pub use query::GraphRelation;
pub use query::GraphTable;
pub use query::IntoColumns;
pub use query::JoinKeyVal;
pub use query::Operand;
pub use query::OrderDirection;
pub use query::OrderTerm;
pub use query::PlannedChildQuery;
pub use query::PlannedChildSql;
pub use query::Query;
pub use query::QueryGraph;
pub use query::QueryLimits;
pub use query::QueryPlan;
pub use query::QueryProjection;
pub use query::RawFilter;
pub use query::RawGroup;
pub use query::RawInclude;
pub use query::RawLeaf;
pub use query::RawOrderTerm;
pub use query::RawQuery;
pub use query::Relation;
pub use query::Rendered;
pub use query::capability::*;
pub use select::IncludedMap;
pub use select::SelectRow;
pub use select::Selected;
pub use select::selected;
pub use select::selected_if;
pub use serde_json;
#[cfg(feature = "sqlite")]
pub use sqlite::SqliteDb;

// Derives must use appframe's enabled drivers, independent of the consuming crate's features.
#[cfg(feature = "postgres")]
#[doc(hidden)]
#[macro_export]
macro_rules! __appframe_postgres {
    ($($item:item)*) => { $($item)* };
}

#[cfg(not(feature = "postgres"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __appframe_postgres {
    ($($tokens:tt)*) => {};
}
