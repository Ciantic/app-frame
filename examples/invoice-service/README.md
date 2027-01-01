# Invoice service

Demonstration of invoices in the app frame; not a production billing system.

## Scope

- Store customers, sellers, invoice headers and their line items in the
  tenant-owned `customer`, `seller`, `invoice` and `invoice_row` tables.
- Compute row amounts before every write and invoice totals after every row
  change with PostgreSQL triggers.
- Provide `Customer`, `Seller`, `Invoice` and `InvoiceRow` models with dbkit
  query, insert, patch, delete and select derives.
- Provide a read-only `CustomerInvoiceSummary` subquery model that aggregates
  non-deleted invoice totals per customer, with relations both ways between a
  summary and its customer.
- Describe the customer and row relations and the schema constraints with
  dbkit annotations; dbkit records the joins but does not load them.
- Expose the schema as `invoice_service::db::schema::SCHEMA`.

## Layout

- [router.rs](./src/router.rs) — registers CRUD routes, the read-only customer
  invoice summary query and the send operation for the example backend.
- [operations](./src/operations) — custom invoice operations and their inputs.
- [schema.rs](./src/db/schema.rs) — exposes `invoice_service::db::schema::SCHEMA`,
  which generates the tables, tenant-scoped foreign keys and triggers on demand.
- [models](./src/db/models) — the model structs and their id newtypes.
- [primitives](./src/db/primitives) — `Money`, `Quantity`, `TaxRate`, `Date`,
  `EmailAddress`, `Unit`, `Language` and the e-invoice fields.

`tenant_id` uses `TenantId` from `user-service`. Invoices reference customers
on `(tenant_id, customer_id)`, sellers on `(tenant_id, seller_id)`, and rows
reference invoices on `(tenant_id, invoice_id)`, so a reference cannot cross a
tenant. Tenants are owned by another service, so their ids have no local
foreign keys.

## Computed amounts

The source schema marks amounts as computed. PostgreSQL enforces them here, so
every writer, including a dbkit patch, sees the same values:

- A row's `net_amount` is `round(quantity * unit_price, 2)`, `tax_amount` is
  `round(net_amount * tax_rate, 2)` and `total_amount` is their sum.
- An invoice's `net_amount` and `tax_amount` are the sums of its rows; a
  generated column computes `total_amount` from them.
- Changing a row bumps its invoice's `updated_at` and `version`.

The `customer` and `rows` relation fields are filled by the caller; dbkit does
not load them. Watch subscriptions, upsert and default query
filters from the source schema have no counterpart in this repository yet; a
query that hides trashed invoices passes `deleted_at.is_null()` explicitly.

## Development

```bash
cargo nextest run -p invoice-service
```

The tests start a throwaway Postgres through
[pgtest-server](../pgtest-server), so podman must be available.
