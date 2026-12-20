//! Delete inputs: the builder that hard-deletes rows by identity and checks each version.

pub(crate) mod query;

pub use query::DeleteDialect;
pub use query::DeleteError;
pub use query::DeleteExecutor;
pub use query::DeleteKey;
pub use query::DeleteLimits;
pub use query::DeleteQuery;
pub use query::RenderedDelete;
pub use query::check_batch_preconditions;
