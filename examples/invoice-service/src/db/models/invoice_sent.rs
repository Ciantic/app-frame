use super::customer::Customer;
use super::customer::CustomerId;
use super::invoice::Invoice;
use super::invoice::InvoiceId;
use super::invoice_row_sent::InvoiceRowSent;
use super::seller::Seller;
use super::seller::SellerId;
use crate::db::primitives::e_invoice_address::EInvoiceAddress;
use crate::db::primitives::e_invoice_operator::EInvoiceOperator;
use crate::db::primitives::email_address::EmailAddress;
use crate::db::primitives::language::Language;
use crate::db::primitives::money::Money;
use appframe::db::SQLITE_UUIDV7_EXPR;
use appframe::db::db_model;
use chrono::DateTime;
use chrono::Utc;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

db_model! {
    pub type InvoiceSentId(Uuid) as postgres("uuid" = "uuidv7()") and sqlite("text" = SQLITE_UUIDV7_EXPR);

    pub table InvoiceSent("invoice_sent") {
        columns: {
            id: InvoiceSentId = inherit,
            tenant_id: TenantId,
            invoice_id: InvoiceId,
            sent_at: DateTime<Utc> as postgres("timestamptz") and sqlite("text"),
            number: String as postgres("text") and sqlite("text"),
            customer_id: Option<CustomerId>,
            customer_name: String as postgres("text") and sqlite("text"),
            customer_email: EmailAddress,
            customer_address: String as postgres("text") and sqlite("text"),
            customer_business_id: String as postgres("text") and sqlite("text"),
            customer_e_invoice_address: Option<EInvoiceAddress>,
            customer_e_invoice_operator: Option<EInvoiceOperator>,
            seller_id: Option<SellerId>,
            seller_name: String as postgres("text") and sqlite("text"),
            seller_business_id: String as postgres("text") and sqlite("text"),
            seller_e_invoice_address: Option<EInvoiceAddress>,
            seller_e_invoice_operator: Option<EInvoiceOperator>,
            language: Language,
            issue_date: DateTime<Utc> as postgres("timestamptz") and sqlite("text"),
            due_date: DateTime<Utc> as postgres("timestamptz") and sqlite("text"),
            notes: String as postgres("text") and sqlite("text"),
            net_amount: Money,
            tax_amount: Money,
            total_amount: Money,
        }

        primary_key: id,
        write_guards: tenant_id,

        foreign_keys: {
            tenant_id -> tenant(id),
            invoice_id -> invoice(id) [scope = tenant_id],
            customer_id -> customer(id) [scope = tenant_id],
            seller_id -> seller(id) [scope = tenant_id],
        }

        unique: [
            (tenant_id, id),
        ]

        relations: {
            invoice: Invoice on (tenant_id, invoice_id) = (tenant_id, id),
            customer: Option<Customer> on (tenant_id, customer_id) = (tenant_id, id),
            seller: Option<Seller> on (tenant_id, seller_id) = (tenant_id, id),
            rows: Vec<InvoiceRowSent> on (tenant_id, id) = (tenant_id, invoice_sent_id),
        }
    }
}
