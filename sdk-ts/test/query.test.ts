/**
 * Query typing tests for the Rust `example-backend` generated SDK.
 *
 * Regenerate the TypeScript SDK with:
 *
 * ```
 * cargo run -p example-backend -- --sdk-ts
 * ```
 */

import assert from "node:assert/strict";
import test from "node:test";
import { z } from "zod";
import { ApiClient, batch, transaction } from "../src/index.ts";
import {
  queryCustomer,
  queryInvoice,
  queryInvoiceRow,
  InvoiceFieldSchema,
  InvoiceFilterSchema,
  InvoiceIdSchema,
  InvoiceInsertSchema,
  InvoicePKSchema,
  InvoiceProjectionSchema,
  MoneySchema,
  type Date as InvoiceDate,
  type InvoiceField,
  type InvoiceFilter,
  type InvoiceId,
  type InvoiceInsert,
  type InvoicePK,
  type InvoiceProjection,
  type Money,
  type TenantId,
} from "../src/generated/index.ts";

type AssertExact<TActual, TExpected> =
  (<T>() => T extends TActual ? 1 : 2) extends (<T>() => T extends TExpected ? 1 : 2)
    ? true
    : never;

// Compile-time check that types.ts and schemas.ts agree bidirectionally.
const _schemaTypeChecks: [
  AssertExact<z.output<typeof InvoiceIdSchema>, InvoiceId>,
  AssertExact<z.output<typeof MoneySchema>, Money>,
  AssertExact<z.input<typeof MoneySchema>, string>,
  AssertExact<z.output<typeof InvoiceFieldSchema>, InvoiceField>,
  AssertExact<z.output<typeof InvoiceInsertSchema>, InvoiceInsert>,
  AssertExact<z.output<typeof InvoicePKSchema>, InvoicePK>,
  AssertExact<z.output<typeof InvoiceProjectionSchema>, InvoiceProjection>,
  AssertExact<z.output<typeof InvoiceFilterSchema>, InvoiceFilter>,
] = [true, true, true, true, true, true, true, true];
void _schemaTypeChecks;

// Compile-time type checks for query narrowing and excess property rejection.
export async function verifyQueryTypes(
  client: ApiClient,
  tenantId: TenantId,
  minIssueDate: InvoiceDate,
): Promise<void> {
  // 1. No query => all InvoiceFields.
  const allInvoices = await client.exec(queryInvoice());
  const first = allInvoices[0];
  if (first) {
    const _id: InvoiceId = first.id;
    const _num: string | null = first.number;
    const _total: Money = first.total_amount;
    const _created: globalThis.Date = first.created_at;
    void [_id, _num, _total, _created];
  }

  // 2. Literal select narrows returned object keys.
  const projected = await client.exec(
    queryInvoice({
      select: ["id", "number"],
      filters: {
        tenant_id: tenantId,
        issue_date__gte: minIssueDate,
      },
      order_by: ["created_at desc"],
      limit: 10,
    }),
  );
  const p = projected[0];
  if (p) {
    const _id: InvoiceId = p.id;
    const _num: string | null = p.number;
    // @ts-expect-error total_amount was not selected
    void p.total_amount;
    void [_id, _num];
  }

  // 3. Customer and InvoiceRow queries in batch and transaction.
  const [customers, rows, tx] = await client.exec(
    batch([
      queryCustomer({ select: ["id", "name"] }),
      queryInvoiceRow({ select: ["id", "total_amount"] }),
      transaction([queryInvoice({ select: ["id"] })]),
    ]),
  );
  void customers[0]?.name;
  void rows[0]?.total_amount;
  void tx.results[0][0]?.id;

  // 4. Negative compile-time checks: mistyped keys, unknown fields, disallowed filter ops.
  // @ts-expect-error mistyped 'filter' instead of 'filters'
  void queryInvoice({ filter: { tenant_id: tenantId } });

  // @ts-expect-error unknown column in select
  void queryInvoice({ select: ["nonExistent"] });

  // @ts-expect-error notes has no allowed filter ops
  void queryInvoice({ filters: { notes: "hello" } });
}

test("queryInvoice encodes q=<JSON> and decodes projected response", async () => {
  const tenantId = "11111111-1111-7111-8111-111111111111" as TenantId;
  const invoiceId = "22222222-2222-7222-8222-222222222222" as InvoiceId;
  const minIssueDate = "2026-01-15" as InvoiceDate;

  const op = queryInvoice({
    select: ["id", "number", "total_amount", "created_at"],
    filters: {
      tenant_id: tenantId,
      issue_date__gte: minIssueDate,
    },
    order_by: ["created_at desc"],
    limit: 5,
  });

  assert.ok(op.query && op.query.startsWith("q="), `expected q= query string, got: ${op.query}`);
  const decodedWire = JSON.parse(decodeURIComponent(op.query.slice(2))) as Record<string, unknown>;
  assert.deepEqual(decodedWire, {
    select: ["id", "number", "total_amount", "created_at"],
    filters: {
      tenant_id: "11111111-1111-7111-8111-111111111111",
      issue_date__gte: "2026-01-15",
    },
    order_by: ["created_at desc"],
    limit: 5,
  });

  const wireResponse = [
    {
      id: invoiceId,
      number: "INV-001",
      total_amount: "25.00",
      created_at: "2026-01-16T12:00:00.000Z",
    },
  ];

  const parsed = z.decode(op.responseSchema, wireResponse);
  assert.equal(parsed.length, 1);
  assert.equal(parsed[0]!.id, invoiceId);
  assert.equal(parsed[0]!.number, "INV-001");
  assert.equal(parsed[0]!.total_amount, "25.00");
  assert.ok(parsed[0]!.created_at instanceof globalThis.Date);
  assert.equal(parsed[0]!.created_at.toISOString(), "2026-01-16T12:00:00.000Z");
});
