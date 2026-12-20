//! Insert inputs: the builder that inserts rows and returns their primary keys.

pub(crate) mod query;

pub use query::Assignment;
pub use query::InsertDialect;
pub use query::InsertError;
pub use query::InsertExecutor;
pub use query::InsertLimits;
pub use query::InsertQuery;
pub use query::InsertRow;
pub use query::RenderedInsert;
pub use query::check_batch_preconditions;
