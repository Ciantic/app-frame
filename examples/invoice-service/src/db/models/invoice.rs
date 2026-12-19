use super::customer::Customer;
use super::customer::CustomerId;
use super::invoice_row::InvoiceRow;
use super::seller::SellerId;
use crate::db::primitives::date::Date;
use crate::db::primitives::language::Language;
use crate::db::primitives::money::Money;
use appframe::db::db_model;
use chrono::DateTime;
use chrono::Utc;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

db_model! {
    pub type InvoiceId(Uuid) as "uuid" = "uuidv7()";

    pub table Invoice("invoice") {
        columns: {
            id: InvoiceId = inherit,
            tenant_id: TenantId,
            number: Option<String> as "text",
            customer_id: Option<CustomerId>,
            seller_id: Option<SellerId>,
            language: Option<Language>,
            issue_date: Option<Date>,
            due_date: Option<Date>,
            net_amount: Money = inherit,
            tax_amount: Money = inherit,
            total_amount: Money = virtual(r#""net_amount" + "tax_amount""#),
            notes: Option<String> as "text",
            created_at: DateTime<Utc> as "timestamptz" = "now()",
            updated_at: DateTime<Utc> as "timestamptz" = "now()",
            deleted_at: Option<DateTime<Utc>> as "timestamptz",
            version: i64 as "bigint" = "0",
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

        triggers: {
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
                update_of: [number, customer_id, seller_id, language, issue_date, due_date, notes, deleted_at],
                body: r#"
                    update "invoice"
                    set "net_amount" = printf('%.2f', coalesce((
                            select sum(cast("net_amount" as real)) from "invoice_row"
                            where "invoice_id" = new."id" and "tenant_id" = new."tenant_id"
                        ), 0)),
                        "tax_amount" = printf('%.2f', coalesce((
                            select sum(cast("tax_amount" as real)) from "invoice_row"
                            where "invoice_id" = new."id" and "tenant_id" = new."tenant_id"
                        ), 0))
                    where "id" = new."id" and "tenant_id" = new."tenant_id";
                "#,
            }
        }
    }
}
