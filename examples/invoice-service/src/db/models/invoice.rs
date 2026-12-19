use super::customer::Customer;
use super::customer::CustomerId;
use super::invoice_row::InvoiceRow;
use super::seller::SellerId;
use crate::db::primitives::date::Date;
use crate::db::primitives::language::Language;
use crate::db::primitives::money::Money;
use appframe::db::SQLITE_NOW_EXPR;
use appframe::db::SQLITE_UUIDV7_EXPR;
use appframe::db::db_model;
use chrono::DateTime;
use chrono::Utc;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

db_model! {
    pub type InvoiceId(Uuid) as postgres("uuid" = "uuidv7()") and sqlite("text" = SQLITE_UUIDV7_EXPR);

    pub table Invoice("invoice") {
        columns: {
            id: InvoiceId = inherit,
            tenant_id: TenantId,
            number: Option<String> as postgres("text") and sqlite("text"),
            customer_id: Option<CustomerId>,
            seller_id: Option<SellerId>,
            language: Option<Language>,
            issue_date: Option<Date>,
            due_date: Option<Date>,
            net_amount: Money = inherit,
            tax_amount: Money = inherit,
            total_amount: Money = virtual(
                postgres: r#""net_amount" + "tax_amount""#,
                sqlite: r#"printf('%s%d.%02d',
                    iif((cast(replace("net_amount", '.', '') as integer) + cast(replace("tax_amount", '.', '') as integer)) < 0, '-', ''),
                    abs((cast(replace("net_amount", '.', '') as integer) + cast(replace("tax_amount", '.', '') as integer))) / 100,
                    abs((cast(replace("net_amount", '.', '') as integer) + cast(replace("tax_amount", '.', '') as integer))) % 100)"#,
            ),
            notes: Option<String> as postgres("text") and sqlite("text"),
            created_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            updated_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            deleted_at: Option<DateTime<Utc>> as postgres("timestamptz") and sqlite("text"),
            version: i64 as postgres("bigint" = "0") and sqlite("integer" = "0"),
        }

        primary_key: id,
        write_guards: tenant_id,

        foreign_keys: {
            tenant_id -> tenant(id),
            customer_id -> customer(id) [scope = tenant_id],
            seller_id -> seller(id) [scope = tenant_id],
        }

        unique: [
            (number),
            (tenant_id, id),
        ]

        indexes: [
            (customer_id),
        ]

        relations: {
            customer: Option<Customer> on (tenant_id, customer_id) = (tenant_id, id),
            rows: Vec<InvoiceRow> on (tenant_id, id) = (tenant_id, invoice_id),
        }

        filters: {
            id: [eq, any],
            tenant_id: [eq, any],
            customer_id: [eq, any],
            seller_id: [eq, any],
            issue_date: [gte, lte],
            deleted_at: [eq, neq],
        }

        order: [created_at, updated_at],

        postgres_triggers: {
            invoice_totals {
                timing: before,
                events: [insert, update],
                columns: [net_amount, tax_amount],
                body: r#"
                    begin
                        new."net_amount" := coalesce((
                            select sum("net_amount") from "invoice_row"
                            where "invoice_id" = new."id" and "tenant_id" = new."tenant_id"
                        ), 0);
                        new."tax_amount" := coalesce((
                            select sum("tax_amount") from "invoice_row"
                            where "invoice_id" = new."id" and "tenant_id" = new."tenant_id"
                        ), 0);
                        return new;
                    end;
                "#,
            }
        }

        sqlite_triggers: {
            invoice_totals_update {
                timing: after,
                events: [update],
                update_of: [number, customer_id, seller_id, language, issue_date, due_date, notes, deleted_at, version],
                body: r#"
                    update "invoice"
                    set ("net_amount", "tax_amount") = (
                        select case when max(abs(net), abs(tax), abs(net + tax)) >= 100000000000000
                                    then raise(abort, 'invoice total overflow')
                                    else printf('%s%d.%02d', iif(net < 0, '-', ''), abs(net) / 100, abs(net) % 100) end,
                               printf('%s%d.%02d', iif(tax < 0, '-', ''), abs(tax) / 100, abs(tax) % 100)
                        from (
                            select coalesce(sum(cast(replace("net_amount", '.', '') as integer)), 0) as net,
                                   coalesce(sum(cast(replace("tax_amount", '.', '') as integer)), 0) as tax
                            from "invoice_row"
                            where "invoice_id" = new."id" and "tenant_id" = new."tenant_id"
                        )
                    )
                    where "id" = new."id" and "tenant_id" = new."tenant_id";
                "#,
            }
        }
    }
}
