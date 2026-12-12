use super::customer::Customer;
use super::customer::CustomerId;
use crate::db::primitives::money::Money;
use dbkit::DbModel;
use dbkit::DbSelect;
use serde::Deserialize;
use serde::Serialize;
use user_service::db::models::tenant::TenantId;

/// Read-only invoice totals per customer, aggregated over non-deleted invoices.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, DbModel, DbSelect)]
#[db(subquery = r#"
SELECT
    i."tenant_id",
    i."customer_id",
    COUNT(*) AS "invoice_count",
    COALESCE(SUM(i."net_amount"), 0) AS "net_amount",
    COALESCE(SUM(i."tax_amount"), 0) AS "tax_amount",
    COALESCE(SUM(i."total_amount"), 0) AS "total_amount"
FROM "invoice" i
WHERE i."deleted_at" IS NULL
    AND i."customer_id" IS NOT NULL
GROUP BY i."tenant_id", i."customer_id"
"#)]
#[db(tiebreaker = [tenant_id, customer_id])]
#[db(query_permission("invoice:read", "customer:read"))]
pub struct CustomerInvoiceSummary {
    #[db(tenant)]
    #[db(query_ops(eq, any))]
    pub tenant_id: TenantId,

    #[db(query_ops(eq, any))]
    pub customer_id: CustomerId,

    #[db(pgtype = "bigint")]
    #[db(query_ops(eq, gt, gte, lt, lte))]
    #[db(orderable)]
    pub invoice_count: i64,

    #[db(query_ops(eq, gt, gte, lt, lte, between))]
    pub net_amount: Money,

    #[db(query_ops(eq, gt, gte, lt, lte, between))]
    pub tax_amount: Money,

    #[db(query_ops(eq, gt, gte, lt, lte, between))]
    #[db(orderable)]
    pub total_amount: Money,
}

impl CustomerInvoiceSummary {
    pub const CUSTOMER: dbkit::Relation<CustomerInvoiceSummary, Customer> = dbkit::Relation::new(
        "customer",
        dbkit::Cardinality::One,
        &["tenant_id", "customer_id"],
        &["tenant_id", "id"],
    );
}
