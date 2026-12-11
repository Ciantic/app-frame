import { z } from "zod";
import {
  type BatchEntry,
  type BatchEntryResult,
  BatchEntryResultSchema,
} from "./batch.ts";
import {
  ApiError,
  BatchRollbackError,
  type ErrorPayload,
  UnexpectedApiError,
} from "./errors.ts";
import type {
  AnyOperation,
  BatchChild,
  BatchOperation,
  HttpOperation,
  TransactionChild,
  TransactionOperation,
} from "./operations.ts";

export type ApiClientOptions = {
  readonly baseUrl: string;
  readonly batchPath?: string;
  readonly fetch?: typeof globalThis.fetch;
  readonly headers?: HeadersInit;
  readonly credentials?: RequestCredentials;
};

export type ExecResult<TOp> =
  TOp extends HttpOperation<infer TRes, any, any, any>
    ? TRes
    : TOp extends TransactionOperation<infer TOps>
      ? {
          readonly committed: true;
          readonly results: { -readonly [K in keyof TOps]: ExecResult<TOps[K]> };
        }
      : TOp extends BatchOperation<infer TOps>
        ? { -readonly [K in keyof TOps]: ExecResult<TOps[K]> }
        : never;

export type SafeHttpResult<TRes, TErr extends ErrorPayload = never> =
  | { readonly ok: true; readonly status: number; readonly data: TRes }
  | {
      readonly ok: false;
      readonly status: number;
      readonly error: ([TErr] extends [never] ? never : ApiError<TErr>) | UnexpectedApiError;
    };

export type SafeTransactionResult<TOps extends readonly TransactionChild[]> =
  | {
      readonly committed: true;
      readonly results: { -readonly [K in keyof TOps]: SafeResult<TOps[K]> };
    }
  | {
      readonly committed: false;
      readonly results: { -readonly [K in keyof TOps]?: SafeResult<TOps[K]> };
    };

export type SafeResult<TOp> =
  TOp extends HttpOperation<infer TRes, infer TErr, any, any>
    ? SafeHttpResult<TRes, TErr>
    : TOp extends TransactionOperation<infer TOps>
      ? SafeTransactionResult<TOps>
      : TOp extends BatchOperation<infer TOps>
        ? { -readonly [K in keyof TOps]: SafeResult<TOps[K]> }
        : never;

export class ApiClient {
  private readonly baseUrl: string;
  private readonly batchPath: string;
  private readonly fetchImpl: typeof globalThis.fetch;
  private readonly defaultHeaders: HeadersInit | undefined;
  private readonly credentials: RequestCredentials | undefined;

  constructor(options: ApiClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.batchPath = options.batchPath ?? "/api/batch";
    this.fetchImpl = options.fetch ?? globalThis.fetch.bind(globalThis);
    this.defaultHeaders = options.headers;
    this.credentials = options.credentials;
  }

  async exec<TOp extends AnyOperation>(operation: TOp): Promise<ExecResult<TOp>> {
    if (operation.kind === "request") {
      const result = await this.executeHttp(operation);
      if (!result.ok) {
        throw result.error;
      }

      return result.data as ExecResult<TOp>;
    }

    if (operation.kind === "transaction") {
      const entries = [toBatchEntry(operation)];
      const rawResults = await this.sendBatch(entries);
      const txResult = rawResults[0];
      if (!txResult) {
        throw new UnexpectedApiError(500, null, "empty_batch_response");
      }

      const safeTx = mapBatchResult(operation, txResult);
      if (!("committed" in safeTx)) {
        throw new UnexpectedApiError(500, txResult, "invalid_transaction_result");
      }

      return unwrapTransaction(safeTx) as ExecResult<TOp>;
    }

    const entries = operation.operations.map(toBatchEntry);
    const rawResults = await this.sendBatch(entries);
    const safeResults = operation.operations.map((op, index) => {
      const raw = rawResults[index];
      if (!raw) {
        throw new UnexpectedApiError(500, null, "missing_batch_result");
      }

      return mapBatchResult(op, raw);
    });

    return safeResults.map((item) => {
      if ("committed" in item) {
        return unwrapTransaction(item);
      }

      if (!item.ok) {
        throw item.error;
      }

      return item.data;
    }) as ExecResult<TOp>;
  }

  async safeExec<TOp extends AnyOperation>(operation: TOp): Promise<SafeResult<TOp>> {
    if (operation.kind === "request") {
      return (await this.executeHttp(operation)) as SafeResult<TOp>;
    }

    if (operation.kind === "transaction") {
      const entries = [toBatchEntry(operation)];
      const rawResults = await this.sendBatch(entries);
      const txResult = rawResults[0];
      if (!txResult) {
        throw new UnexpectedApiError(500, null, "empty_batch_response");
      }

      return mapBatchResult(operation, txResult) as SafeResult<TOp>;
    }

    const entries = operation.operations.map(toBatchEntry);
    const rawResults = await this.sendBatch(entries);

    return operation.operations.map((op, index) => {
      const raw = rawResults[index];
      if (!raw) {
        throw new UnexpectedApiError(500, null, "missing_batch_result");
      }

      return mapBatchResult(op, raw);
    }) as SafeResult<TOp>;
  }

  private async executeHttp<TRes, TErr extends ErrorPayload>(
    operation: HttpOperation<TRes, TErr, boolean, boolean>,
  ): Promise<SafeHttpResult<TRes, TErr>> {
    const wireBody = encodeOperationBody(operation);
    const response = await this.fetchImpl(this.buildUrl(operation.path, operation.query), {
      method: operation.method,
      headers: this.buildHeaders(wireBody !== undefined),
      ...(wireBody !== undefined ? { body: JSON.stringify(wireBody) } : {}),
      ...(this.credentials !== undefined ? { credentials: this.credentials } : {}),
    });

    const body = await readBodyOrUndefined(response);

    if (response.ok) {
      const data = z.decode(operation.responseSchema, body);
      return { ok: true, status: response.status, data };
    }

    return {
      ok: false,
      status: response.status,
      error: resolveError(response.status, body, operation.errors),
    };
  }

  private async sendBatch(entries: BatchEntry[]): Promise<BatchEntryResult[]> {
    const response = await this.fetchImpl(this.buildUrl(this.batchPath), {
      method: "POST",
      headers: this.buildHeaders(true),
      body: JSON.stringify(entries),
      ...(this.credentials !== undefined ? { credentials: this.credentials } : {}),
    });

    const body = await readBodyOrUndefined(response);

    if (!response.ok) {
      throw resolveError(response.status, body, []);
    }

    return BatchEntryResultSchema.array().parse(body);
  }

  private buildUrl(path: string, query?: string): string {
    const normalizedPath = path.startsWith("/") ? path : `/${path}`;
    const suffix = query !== undefined && query.length > 0 ? `?${query}` : "";
    return `${this.baseUrl}${normalizedPath}${suffix}`;
  }

  private buildHeaders(hasBody: boolean): Headers {
    const headers = new Headers(this.defaultHeaders);
    if (hasBody && !headers.has("Content-Type")) {
      headers.set("Content-Type", "application/json");
    }

    return headers;
  }
}

function encodeOperationBody(op: HttpOperation<any, any, boolean, boolean>): unknown {
  if (op.body === undefined) {
    return undefined;
  }

  if (op.bodySchema !== undefined) {
    return z.encode(op.bodySchema, op.body);
  }

  return op.body;
}

function toBatchEntry(op: BatchChild): BatchEntry {
  if (op.kind === "request") {
    const wireBody = encodeOperationBody(op);
    return {
      kind: "request",
      operationId: op.operationId,
      ...(op.id !== undefined ? { id: op.id } : {}),
      ...(op.query !== undefined && op.query.length > 0 ? { query: op.query } : {}),
      ...(wireBody !== undefined ? { body: wireBody } : {}),
    };
  }

  return {
    kind: "transaction",
    operations: op.operations.map(toBatchEntry),
    ...(op.id !== undefined ? { id: op.id } : {}),
    ...(op.abortParentOnFailure !== undefined
      ? { abortParentOnFailure: op.abortParentOnFailure }
      : {}),
  };
}

function mapBatchResult(op: BatchChild, raw: BatchEntryResult): SafeResult<BatchChild> {
  if (op.kind === "request") {
    if (raw.kind !== "request") {
      throw new UnexpectedApiError(500, raw, "invalid_batch_result_kind");
    }

    const status = raw.status;
    const body = raw.body;

    if (status >= 200 && status < 300) {
      return {
        ok: true,
        status,
        data: z.decode(op.responseSchema, body),
      };
    }

    return {
      ok: false,
      status,
      error: resolveError(status, body, op.errors),
    };
  }

  if (raw.kind !== "transaction") {
    throw new UnexpectedApiError(500, raw, "invalid_batch_result_kind");
  }

  const rawChildren = raw.results;

  if (raw.committed) {
    if (rawChildren.length !== op.operations.length) {
      throw new UnexpectedApiError(500, raw, "missing_batch_result");
    }

    const mappedChildren = op.operations.map((child, index) => {
      const childRaw = rawChildren[index];
      if (!childRaw) {
        throw new UnexpectedApiError(500, null, "missing_batch_result");
      }

      return mapBatchResult(child, childRaw);
    });

    return {
      committed: true,
      results: mappedChildren,
    };
  }

  if (rawChildren.length > op.operations.length) {
    throw new UnexpectedApiError(500, raw, "unexpected_batch_result_count");
  }

  const mappedChildren = rawChildren.map((childRaw, index) => {
    const child = op.operations[index];
    if (!child) {
      throw new UnexpectedApiError(500, childRaw, "unexpected_batch_result_count");
    }

    return mapBatchResult(child, childRaw);
  });

  return {
    committed: false,
    results: mappedChildren,
  };
}

function unwrapTransaction(
  tx: SafeTransactionResult<readonly TransactionChild[]>,
): { readonly committed: true; readonly results: unknown[] } {
  const unwrapped: unknown[] = [];

  for (const item of tx.results) {
    if (item === undefined) {
      continue;
    }

    if ("committed" in item) {
      unwrapped.push(unwrapTransaction(item));
      continue;
    }

    if (!item.ok) {
      throw item.error;
    }

    unwrapped.push(item.data);
  }

  if (!tx.committed) {
    throw new BatchRollbackError(tx.results);
  }

  return { committed: true, results: unwrapped };
}

function resolveError<TErr extends ErrorPayload>(
  status: number,
  body: unknown,
  errorSchemas: readonly z.core.$ZodType<TErr, unknown>[],
): ([TErr] extends [never] ? never : ApiError<TErr>) | UnexpectedApiError {
  const code = extractErrorCode(body);

  if (code !== undefined) {
    for (const schema of errorSchemas) {
      const parsed = z.safeDecode(schema, body);
      if (parsed.success) {
        return new ApiError(status, parsed.data) as [TErr] extends [never]
          ? never
          : ApiError<TErr>;
      }
    }
  }

  return new UnexpectedApiError(status, body, code);
}

/**
 * Reads `"error"` or RFC 7807 `"title"` from an error response payload.
 */
function extractErrorCode(body: unknown): string | undefined {
  if (typeof body !== "object" || body === null) {
    return undefined;
  }

  const record = body as Record<string, unknown>;
  if (typeof record["error"] === "string" && record["error"].length > 0) {
    return record["error"];
  }
  if (typeof record["title"] === "string" && record["title"].length > 0) {
    return record["title"];
  }

  return undefined;
}

async function readBodyOrUndefined(response: Response): Promise<unknown> {
  if (response.status === 204 || response.status === 205) {
    return undefined;
  }

  const text = await response.text();
  if (text.trim().length === 0) {
    return undefined;
  }

  const contentType = response.headers.get("content-type") ?? "";
  if (contentType.includes("json")) {
    return JSON.parse(text) as unknown;
  }

  return text;
}
