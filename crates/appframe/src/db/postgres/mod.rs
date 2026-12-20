mod codec;
#[doc(hidden)]
pub use codec::PgArrayElement;
#[doc(hidden)]
pub use codec::PgColumn;
pub(crate) use codec::PgValue;
#[doc(hidden)]
pub use codec::bind_column;
pub mod ddl;
pub(crate) mod delete;
#[doc(hidden)]
pub use delete::PgDeleteKey;
pub(crate) mod insert;
pub(crate) mod merge;
#[doc(hidden)]
pub use merge::PgMergeRow;
pub(crate) mod patch;
#[doc(hidden)]
pub use patch::PgPatchRow;
pub(crate) mod plan;
mod pool;
pub(crate) mod render;
pub mod schema;

use crate::db::DeleteDialect;
use crate::db::DeleteError;
use crate::db::DeleteKey;
use crate::db::DeleteLimits;
use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::InsertError;
use crate::db::InsertRow;
use crate::db::MergeDialect;
use crate::db::MergeError;
use crate::db::MergeLimits;
use crate::db::MergeRow;
use crate::db::Meta;
use crate::db::PatchDialect;
use crate::db::PatchError;
use crate::db::PatchLimits;
use crate::db::PatchRow;
use crate::db::PlannedChildSql;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::Rendered;
use crate::db::RenderedDelete;
use crate::db::RenderedInsert;
use crate::db::RenderedMerge;
use crate::db::RenderedPatch;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::query;
pub use pool::PgDb;

/// PostgreSQL SQL dialect marker implementing [`SqlDialect`] and batch mutation dialect traits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Postgres;

impl SqlDialect for Postgres {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }

    fn render_select(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        raw: &RawQuery,
        limits: &QueryLimits,
        extra_select: &[&str],
        apply_default_limit: bool,
    ) -> Result<Rendered, query::Error> {
        render::render_select(
            meta,
            columns,
            raw,
            limits,
            extra_select,
            apply_default_limit,
        )
    }

    fn render_child_batch_plan(
        &self,
        meta: Meta,
        columns: &[&'static dyn ErasedColumn],
        local_and_target_cols: (&[&str], &[&str]),
        child_query: &RawQuery,
        is_many: bool,
        extra_select: &[&str],
        limits: &QueryLimits,
    ) -> Result<PlannedChildSql, query::Error> {
        plan::render_child_batch_plan(
            meta,
            columns,
            local_and_target_cols,
            child_query,
            is_many,
            extra_select,
            limits,
        )
    }

    fn render_insert<P: InsertRow>(
        &self,
        meta: &TableMeta,
        entries: &[P],
    ) -> Result<Vec<RenderedInsert>, InsertError> {
        insert::render(meta, entries)
    }

    fn generate_ddl_body(
        &self,
        owned: &[TableMeta],
        known: &[TableMeta],
    ) -> Result<String, Vec<String>> {
        ddl::generate_body(owned, known)
    }
}

impl<P: PatchRow> PatchDialect<P> for Postgres {
    type Output = RenderedPatch;

    fn render_patch(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: PatchLimits,
    ) -> Result<Self::Output, PatchError> {
        patch::render(entries, returning, limits)
    }
}

impl<P: MergeRow> MergeDialect<P> for Postgres {
    type Output = RenderedMerge;

    fn render_merge(
        &self,
        entries: &[P],
        returning: &[&str],
        limits: MergeLimits,
    ) -> Result<Self::Output, MergeError> {
        merge::render(entries, returning, limits)
    }
}

impl<K: DeleteKey> DeleteDialect<K> for Postgres {
    type Output = RenderedDelete;

    fn render_delete(
        &self,
        entries: &[K],
        returning: &[&str],
        limits: DeleteLimits,
    ) -> Result<Self::Output, DeleteError> {
        delete::render(entries, returning, limits)
    }
}
