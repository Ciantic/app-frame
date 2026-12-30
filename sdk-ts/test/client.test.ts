import assert from "node:assert/strict";
import test from "node:test";
import { z } from "zod";
import {
  ApiClient,
  ApiError,
  BatchRollbackError,
  ProblemError,
  UnexpectedApiError,
  batch,
  encodeQueryParams,
  transaction,
  type HttpOperation,
  type OperationOptions,
} from "../src/index.ts";

// --- Sample Zod v4 schemas matching AppFrame.SDK.Zod emitter output ---

const MoneySchema = z
  .codec(z.string().regex(/^-?\d+$/), z.bigint(), {
    decode: (s) => BigInt(s),
    encode: (n) => n.toString(),
  })
  .brand<"Money">();
type Money = z.infer<typeof MoneySchema>;

const CreateOrderInputSchema = z.object({
  orderId: z.string(),
  amount: MoneySchema,
});
type CreateOrderInput = z.infer<typeof CreateOrderInputSchema>;

const OrderDtoSchema = z.object({
  orderId: z.string(),
  amount: MoneySchema,
  status: z.string(),
});
type OrderDto = z.infer<typeof OrderDtoSchema>;

const SearchQuerySchema = z.object({
  q: z.string(),
  tag: z.exactOptional(z.string()),
});
type SearchQuery = z.infer<typeof SearchQuerySchema>;

const OrderErrorSchema = z.discriminatedUnion("error", [
  z.object({ error: z.literal("invalidOrder") }),
  z.object({
    error: z.literal("notFound"),
    orderId: z.string(),
    hint: z.exactOptional(z.string()),
  }),
  z.object({
    error: z.literal("alreadyExists"),
    orderId: z.string(),
    message: z.string(),
  }),
]);
type OrderError = z.infer<typeof OrderErrorSchema>;

const RateLimitErrorSchema = z.object({
  error: z.literal("rateLimited"),
  retryAfterSeconds: z.codec(z.string().regex(/^\d+$/), z.bigint(), {
    decode: (s) => BigInt(s),
    encode: (n) => n.toString(),
  }),
});
type RateLimitError = z.infer<typeof RateLimitErrorSchema>;

// --- Sample operation descriptors (representing future generated output) ---

function createOrder(
  body: CreateOrderInput,
  options?: OperationOptions,
): HttpOperation<OrderDto, OrderError | RateLimitError, true, true> {
  return {
    kind: "request",
    operationId: "createOrder",
    method: "POST",
    path: "/api/orders",
    batchable: true,
    transactional: true,
    body,
    bodySchema: CreateOrderInputSchema,
    responseSchema: OrderDtoSchema,
    errors: [OrderErrorSchema, RateLimitErrorSchema],
    ...(options?.id !== undefined ? { id: options.id } : {}),
  };
}

function searchOrders(
  query: SearchQuery,
  options?: OperationOptions,
): HttpOperation<OrderDto[], OrderError, true, true> {
  return {
    kind: "request",
    operationId: "searchOrders",
    method: "GET",
    path: "/api/orders/search",
    batchable: true,
    transactional: true,
    query: encodeQueryParams(query, SearchQuerySchema),
    responseSchema: z.array(OrderDtoSchema),
    errors: [OrderErrorSchema],
    ...(options?.id !== undefined ? { id: options.id } : {}),
  };
}

function sendWebhook(
  orderId: string,
  options?: OperationOptions,
): HttpOperation<string, never, true, false> {
  return {
    kind: "request",
    operationId: "sendWebhook",
    method: "POST",
    path: "/api/webhooks/order",
    batchable: true,
    transactional: false,
    body: { orderId },
    responseSchema: z.string(),
    errors: [],
    ...(options?.id !== undefined ? { id: options.id } : {}),
  };
}

function healthCheck(): HttpOperation<string, never, false, false> {
  return {
    kind: "request",
    operationId: "healthCheck",
    method: "GET",
    path: "/health",
    batchable: false,
    transactional: false,
    responseSchema: z.string(),
    errors: [],
  };
}

const jsonResponse = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

const money = (n: bigint): Money => MoneySchema.parse(n.toString());

test("direct HTTP request encodes codecs on body and decodes codecs on response", async () => {
  let capturedUrl = "";
  let capturedBody = "";

  const client = new ApiClient({
    baseUrl: "https://example.test/",
    fetch: async (input, init) => {
      capturedUrl = String(input);
      capturedBody = String(init?.body ?? "");
      return jsonResponse(200, { orderId: "ord-1", amount: "4200", status: "created" });
    },
  });

  const order = await client.exec(createOrder({ orderId: "ord-1", amount: money(4200n) }));

  assert.equal(capturedUrl, "https://example.test/api/orders");
  assert.deepEqual(JSON.parse(capturedBody), { orderId: "ord-1", amount: "4200" });
  assert.equal(order.orderId, "ord-1");
  assert.equal(order.amount, 4200n);
  assert.equal(order.status, "created");
});

test("query parameters are appended to direct HTTP URLs", async () => {
  let capturedUrl = "";

  const client = new ApiClient({
    baseUrl: "https://example.test",
    fetch: async (input) => {
      capturedUrl = String(input);
      return jsonResponse(200, []);
    },
  });

  const rows = await client.exec(searchOrders({ q: "acme corp", tag: "vip" }));
  assert.equal(capturedUrl, "https://example.test/api/orders/search?q=acme+corp&tag=vip");
  assert.deepEqual(rows, []);
});

test("declared errors decode through Zod schemas into typed ApiError", async () => {
  const client = new ApiClient({
    baseUrl: "https://example.test",
    fetch: async () =>
      jsonResponse(409, {
        error: "alreadyExists",
        orderId: "ord-1",
        message: "An order with this ID already exists",
      }),
  });

  const res = await client.safeExec(createOrder({ orderId: "ord-1", amount: money(100n) }));
  assert.equal(res.ok, false);
  if (res.ok) return;

  assert.ok(res.error instanceof ApiError);
  assert.equal(res.error.status, 409);
  assert.equal(res.error.code, "alreadyExists");
  assert.equal(res.error.message, "An order with this ID already exists");
  if (res.error.body.error === "alreadyExists") {
    assert.equal(res.error.body.orderId, "ord-1");
  } else {
    assert.fail("Expected alreadyExists error variant");
  }
});

test("error schemas with Zod codecs decode error payloads", async () => {
  const client = new ApiClient({
    baseUrl: "https://example.test",
    fetch: async () => jsonResponse(429, { error: "rateLimited", retryAfterSeconds: "60" }),
  });

  const res = await client.safeExec(createOrder({ orderId: "ord-1", amount: money(100n) }));
  assert.equal(res.ok, false);
  if (res.ok) return;

  assert.ok(res.error instanceof ApiError);
  assert.equal(res.error.code, "rateLimited");
  if (res.error.body.error === "rateLimited") {
    assert.equal(res.error.body.retryAfterSeconds, 60n);
  } else {
    assert.fail("Expected rateLimited error variant");
  }
});

test("undeclared error code falls back to UnexpectedApiError", async () => {
  const client = new ApiClient({
    baseUrl: "https://example.test",
    fetch: async () => jsonResponse(500, { error: "internal_error", message: "db down" }),
  });

  const res = await client.safeExec(healthCheck());
  assert.equal(res.ok, false);
  if (res.ok) return;

  assert.ok(res.error instanceof UnexpectedApiError);
  assert.equal(res.error.status, 500);
  assert.equal(res.error.code, "internal_error");
  assert.equal(res.error.message, "db down");
});

test("batch sends AppFrame operationId wire format and decodes tuple results", async () => {
  let capturedUrl = "";
  let capturedEntries: unknown;

  const client = new ApiClient({
    baseUrl: "https://example.test",
    batchPath: "/api/custom-batch",
    fetch: async (input, init) => {
      capturedUrl = String(input);
      capturedEntries = JSON.parse(String(init?.body ?? "[]"));
      return jsonResponse(200, [
        {
          kind: "transaction",
          id: "tx1",
          committed: true,
          results: [
            {
              kind: "request",
              id: "o1",
              status: 200,
              body: { orderId: "ord-1", amount: "250", status: "created" },
            },
            {
              kind: "request",
              status: 200,
              body: [{ orderId: "ord-1", amount: "250", status: "created" }],
            },
          ],
        },
        {
          kind: "request",
          id: "wh1",
          status: 200,
          body: "sent",
        },
      ]);
    },
  });

  const [txRes, webhookRes] = await client.exec(
    batch([
      transaction(
        [
          createOrder({ orderId: "ord-1", amount: money(250n) }, { id: "o1" }),
          searchOrders({ q: "ord-1" }),
        ],
        { id: "tx1" },
      ),
      sendWebhook("ord-1", { id: "wh1" }),
    ]),
  );

  assert.equal(capturedUrl, "https://example.test/api/custom-batch");
  assert.deepEqual(capturedEntries, [
    {
      kind: "transaction",
      id: "tx1",
      operations: [
        {
          kind: "request",
          id: "o1",
          operationId: "createOrder",
          body: { orderId: "ord-1", amount: "250" },
        },
        {
          kind: "request",
          operationId: "searchOrders",
          query: "q=ord-1",
        },
      ],
    },
    {
      kind: "request",
      id: "wh1",
      operationId: "sendWebhook",
      body: { orderId: "ord-1" },
    },
  ]);

  assert.equal(txRes.committed, true);
  assert.equal(txRes.results[0].amount, 250n);
  assert.equal(txRes.results[1][0]?.orderId, "ord-1");
  assert.equal(webhookRes, "sent");
});

test("short-circuited rolled-back transaction returns partial results in safeExec and throws typed error in exec", async () => {
  const client = new ApiClient({
    baseUrl: "https://example.test",
    fetch: async () =>
      jsonResponse(200, [
        {
          kind: "transaction",
          committed: false,
          results: [
            {
              kind: "request",
              status: 409,
              body: {
                error: "alreadyExists",
                orderId: "ord-1",
                message: "Duplicate order",
              },
            },
          ],
        },
      ]),
  });

  const txOp = transaction([
    createOrder({ orderId: "ord-1", amount: money(100n) }),
    searchOrders({ q: "ord-1" }),
  ]);

  const safeRes = await client.safeExec(txOp);
  assert.equal(safeRes.committed, false);
  assert.equal(safeRes.results.length, 1);
  const first = safeRes.results[0];
  assert.ok(first !== undefined && !first.ok);
  assert.ok(first.error instanceof ApiError);
  assert.equal(first.error.code, "alreadyExists");

  await assert.rejects(
    () => client.exec(txOp),
    (err: unknown) => err instanceof ApiError && err.code === "alreadyExists" && err.status === 409,
  );
});

test("rolled-back transaction without a failing leaf throws BatchRollbackError in exec", async () => {
  const client = new ApiClient({
    baseUrl: "https://example.test",
    fetch: async () =>
      jsonResponse(200, [
        {
          kind: "transaction",
          committed: false,
          results: [],
        },
      ]),
  });

  await assert.rejects(
    () => client.exec(transaction([createOrder({ orderId: "ord-1", amount: money(100n) })])),
    (err: unknown) => err instanceof BatchRollbackError,
  );
});

test("framework problems decode independently of declared route errors", async () => {
  const body = {
    type: "/problems/unique-violation",
    status: 409,
    title: "Unique constraint violation",
    detail: "A record with the same value already exists.",
  };
  const client = new ApiClient({
    baseUrl: "https://example.test",
    fetch: async () => jsonResponse(409, body),
  });
  const result = await client.safeExec(createOrder({ orderId: "ord-1", amount: money(100n) }));
  assert.ok(!result.ok && result.error instanceof ProblemError);
  assert.equal(result.error.code, body.type);
  assert.equal(result.error.message, body.detail);
});

test("unknown problem types and mismatched statuses use the fallback", async () => {
  for (const type of ["/problems/new-type", "/problems/permission-denied"]) {
    const client = new ApiClient({
      baseUrl: "https://example.test",
      fetch: async () => jsonResponse(type === "/problems/new-type" ? 403 : 409, {
        type, status: 403, title: "Denied", detail: "Denied",
      }),
    });
    const result = await client.safeExec(createOrder({ orderId: "ord-1", amount: money(100n) }));
    assert.ok(!result.ok && result.error instanceof UnexpectedApiError);
  }
});
