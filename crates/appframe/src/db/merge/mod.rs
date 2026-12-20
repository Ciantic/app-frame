//! Upsert inputs: `MergeAction`, `MergeOutcome`, and the `MERGE ... USING unnest(...)` builder.

pub(crate) mod query;

use crate::schema::Schema;
use crate::schema::SchemaExpr;
use crate::schema::SchemaField;
pub use query::MergeAction;
pub use query::MergeColumnSpec;
pub use query::MergeDialect;
pub use query::MergeError;
pub use query::MergeExecutor;
pub use query::MergeLimits;
pub use query::MergeOutcome;
pub use query::MergeQuery;
pub use query::MergeRow;
pub use query::MergeStep;
pub use query::RenderedMerge;
pub use query::check_batch_preconditions;

impl Schema for MergeAction {
    fn schema() -> SchemaExpr {
        SchemaExpr::named(
            "MergeAction",
            SchemaExpr::Enum(vec!["inserted".to_owned(), "updated".to_owned()]),
            None,
        )
    }
}

impl<T: Schema> Schema for MergeOutcome<T> {
    fn schema() -> SchemaExpr {
        let inner = T::schema();
        let name = match &inner {
            SchemaExpr::Named { name, .. } => format!("MergeOutcome{name}"),
            _ => "MergeOutcome".to_owned(),
        };
        SchemaExpr::named(
            name,
            SchemaExpr::obj(
                vec![
                    SchemaField::new("action", MergeAction::schema(), false),
                    SchemaField::new("value", inner, false),
                ],
                None,
            ),
            None,
        )
    }
}
