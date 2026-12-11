//! Upsert inputs: `MergeAction`, `MergeOutcome`, and the `MERGE ... USING unnest(...)` builder.

mod query;

pub use query::MERGE_ACTION_COL;
pub use query::MergeAction;
pub use query::MergeColumnSpec;
pub use query::MergeError;
pub use query::MergeLimits;
pub use query::MergeOutcome;
pub use query::MergeQuery;
pub use query::MergeRow;
pub use query::RenderedMerge;
pub use query::check_batch_preconditions;
pub use query::render_merge;
