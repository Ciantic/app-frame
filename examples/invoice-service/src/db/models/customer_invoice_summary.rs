use super::customer::Customer;
use super::customer::CustomerId;
use crate::db::primitives::money::Money;
use appframe::db::DbModel;
use appframe::db::DbQuery;
use serde::Deserialize;
use serde::Serialize;
use user_service::db::models::tenant::TenantId;

/// Read-only invoice totals per customer, aggregated over non-deleted invoices.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, DbModel, DbQuery)]
#[db(subquery(
    postgres = r#"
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
"#,
    sqlite = r#"
WITH totals AS (
    SELECT i."tenant_id", i."customer_id", COUNT(*) AS "invoice_count",
           SUM(CAST(REPLACE(i."net_amount", '.', '') AS INTEGER)) AS net,
           SUM(CAST(REPLACE(i."tax_amount", '.', '') AS INTEGER)) AS tax,
           SUM(CAST(REPLACE(i."total_amount", '.', '') AS INTEGER)) AS total
    FROM "invoice" i
    WHERE i."deleted_at" IS NULL AND i."customer_id" IS NOT NULL
    GROUP BY i."tenant_id", i."customer_id"
)
SELECT "tenant_id", "customer_id", "invoice_count",
       printf('%s%d.%02d', iif(net < 0, '-', ''), abs(net) / 100, abs(net) % 100) AS "net_amount",
       printf('%s%d.%02d', iif(tax < 0, '-', ''), abs(tax) / 100, abs(tax) % 100) AS "tax_amount",
       printf('%s%d.%02d', iif(total < 0, '-', ''), abs(total) / 100, abs(total) % 100) AS "total_amount"
FROM totals
"#
))]
#[db(tiebreaker = [tenant_id, customer_id])]
#[db(query_permission("invoice:read", "customer:read"))]
#[db(relation(
    name = "customer",
    target = Customer,
    cardinality = one,
    local_key = [tenant_id, customer_id],
    target_key = [tenant_id, id]
))]
pub struct CustomerInvoiceSummary {
    #[db(write_guard)]
    #[db(query_ops(eq, any))]
    pub tenant_id: TenantId,

    #[db(query_ops(eq, any))]
    pub customer_id: CustomerId,

    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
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
