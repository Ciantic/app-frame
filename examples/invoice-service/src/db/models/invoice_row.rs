use super::invoice::InvoiceId;
use crate::db::primitives::money::Money;
use crate::db::primitives::quantity::Quantity;
use crate::db::primitives::tax_rate::TaxRate;
use crate::db::primitives::unit::Unit;
use appframe::db::SQLITE_NOW_EXPR;
use appframe::db::SQLITE_UUIDV7_EXPR;
use appframe::db::db_model;
use chrono::DateTime;
use chrono::Utc;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

db_model! {
    pub type InvoiceRowId(Uuid) as postgres("uuid" = "uuidv7()") and sqlite("text" = SQLITE_UUIDV7_EXPR);

    pub table InvoiceRow("invoice_row") {
        columns: {
            id: InvoiceRowId = inherit,
            tenant_id: TenantId,
            invoice_id: InvoiceId,
            description: Option<String> as postgres("text") and sqlite("text"),
            quantity: Option<Quantity>,
            unit: Option<Unit>,
            unit_price: Option<Money>,
            tax_rate: Option<TaxRate>,
            net_amount: Money = inherit,
            tax_amount: Money = inherit,
            total_amount: Money = inherit,
            created_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            updated_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            version: i64 as postgres("bigint" = "0") and sqlite("integer" = "0"),
        }

        primary_key: id,
        write_guards: tenant_id,

        foreign_keys: {
            invoice_id -> invoice(id) [scope = tenant_id, on_delete = cascade],
        }

        indexes: [
            (invoice_id),
        ]

        filters: {
            id: [eq, any],
            tenant_id: [eq, any],
            invoice_id: [eq, any],
        }

        order: [total_amount],

        postgres_triggers: {
            invoice_row_totals {
                timing: after,
                events: [insert, update, delete],
                body: r#"
                    begin
                        if tg_op = 'DELETE' then
                            update "invoice" set "updated_at" = now(), "version" = "version" + 1
                            where "id" = old."invoice_id" and "tenant_id" = old."tenant_id";
                            return old;
                        end if;

                        update "invoice" set "updated_at" = now(), "version" = "version" + 1
                        where "id" = new."invoice_id" and "tenant_id" = new."tenant_id";

                        if tg_op = 'UPDATE'
                            and (old."invoice_id", old."tenant_id") is distinct from (new."invoice_id", new."tenant_id")
                        then
                            update "invoice" set "updated_at" = now(), "version" = "version" + 1
                            where "id" = old."invoice_id" and "tenant_id" = old."tenant_id";
                        end if;

                        return new;
                    end;
                "#,
            },
            invoice_row_amounts {
                timing: before,
                events: [insert, update],
                columns: [net_amount, tax_amount, total_amount],
                body: r#"
                    begin
                        new."net_amount" := round(coalesce(new."quantity", 0) * coalesce(new."unit_price", 0), 2);
                        new."tax_amount" := round(new."net_amount" * coalesce(new."tax_rate", 0), 2);
                        new."total_amount" := new."net_amount" + new."tax_amount";
                        return new;
                    end;
                "#,
            },
        }

        sqlite_triggers: {
            invoice_row_amounts_insert {
                timing: after,
                events: [insert],
                body: r#"
                    update "invoice_row"
                    set "net_amount" = printf('%.2f', round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2)),
                        "tax_amount" = printf('%.2f', round(round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2) * coalesce(cast(new."tax_rate" as real), 0), 2)),
                        "total_amount" = printf('%.2f', round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2) + round(round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2) * coalesce(cast(new."tax_rate" as real), 0), 2))
                    where "id" = new."id";
                    update "invoice"
                    set "net_amount" = printf('%.2f', coalesce((
                            select sum(cast("net_amount" as real)) from "invoice_row"
                            where "invoice_id" = new."invoice_id" and "tenant_id" = new."tenant_id"
                        ), 0)),
                        "tax_amount" = printf('%.2f', coalesce((
                            select sum(cast("tax_amount" as real)) from "invoice_row"
                            where "invoice_id" = new."invoice_id" and "tenant_id" = new."tenant_id"
                        ), 0)),
                        "updated_at" = (strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')),
                        "version" = "version" + 1
                    where "id" = new."invoice_id" and "tenant_id" = new."tenant_id";
                "#,
            },
            invoice_row_amounts_update {
                timing: after,
                events: [update],
                update_of: [quantity, unit_price, tax_rate, invoice_id, tenant_id],
                body: r#"
                    update "invoice_row"
                    set "net_amount" = printf('%.2f', round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2)),
                        "tax_amount" = printf('%.2f', round(round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2) * coalesce(cast(new."tax_rate" as real), 0), 2)),
                        "total_amount" = printf('%.2f', round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2) + round(round(coalesce(cast(new."quantity" as real), 0) * coalesce(cast(new."unit_price" as real), 0), 2) * coalesce(cast(new."tax_rate" as real), 0), 2))
                    where "id" = new."id";
                    update "invoice"
                    set "net_amount" = printf('%.2f', coalesce((
                            select sum(cast("net_amount" as real)) from "invoice_row"
                            where "invoice_id" = new."invoice_id" and "tenant_id" = new."tenant_id"
                        ), 0)),
                        "tax_amount" = printf('%.2f', coalesce((
                            select sum(cast("tax_amount" as real)) from "invoice_row"
                            where "invoice_id" = new."invoice_id" and "tenant_id" = new."tenant_id"
                        ), 0)),
                        "updated_at" = (strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')),
                        "version" = "version" + 1
                    where "id" = new."invoice_id" and "tenant_id" = new."tenant_id";
                    update "invoice"
                    set "net_amount" = printf('%.2f', coalesce((
                            select sum(cast("net_amount" as real)) from "invoice_row"
                            where "invoice_id" = old."invoice_id" and "tenant_id" = old."tenant_id"
                        ), 0)),
                        "tax_amount" = printf('%.2f', coalesce((
                            select sum(cast("tax_amount" as real)) from "invoice_row"
                            where "invoice_id" = old."invoice_id" and "tenant_id" = old."tenant_id"
                        ), 0)),
                        "updated_at" = (strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')),
                        "version" = "version" + 1
                    where (old."invoice_id" != new."invoice_id" or old."tenant_id" != new."tenant_id")
                      and "id" = old."invoice_id" and "tenant_id" = old."tenant_id";
                "#,
            },
            invoice_row_totals_delete {
                timing: after,
                events: [delete],
                body: r#"
                    update "invoice"
                    set "net_amount" = printf('%.2f', coalesce((
                            select sum(cast("net_amount" as real)) from "invoice_row"
                            where "invoice_id" = old."invoice_id" and "tenant_id" = old."tenant_id"
                        ), 0)),
                        "tax_amount" = printf('%.2f', coalesce((
                            select sum(cast("tax_amount" as real)) from "invoice_row"
                            where "invoice_id" = old."invoice_id" and "tenant_id" = old."tenant_id"
                        ), 0)),
                        "updated_at" = (strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')),
                        "version" = "version" + 1
                    where "id" = old."invoice_id" and "tenant_id" = old."tenant_id";
                "#,
            },
        }
    }
}
