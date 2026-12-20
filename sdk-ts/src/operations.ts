import { z } from "zod";
import type { ErrorPayload } from "./errors.ts";

export type HttpMethod = "GET" | "POST" | "PATCH" | "PUT" | "DELETE";

export type OperationOptions = {
  readonly id?: string;
};

/**
 * Pure descriptor of a single HTTP route call.
 */
export type HttpOperation<
  TRes,
  TErr extends ErrorPayload = never,
  TBatchable extends boolean = boolean,
  TTransactional extends boolean = boolean,
> = {
  readonly kind: "request";
  readonly operationId: string;
  readonly method: HttpMethod;
  readonly path: string;
  readonly batchable: TBatchable;
  readonly transactional: TTransactional;
  readonly wsRpc?: boolean;
  readonly requireAuth?: boolean;
  readonly permissions?: readonly string[];
  readonly scopedPermissions?: readonly string[];
  readonly id?: string;
  readonly query?: string;
  readonly body?: unknown;
  readonly bodySchema?: z.core.$ZodType<any, unknown>;
  readonly responseSchema: z.core.$ZodType<TRes, unknown>;
  readonly errors: readonly z.core.$ZodType<TErr, unknown>[];
};

export type StreamKind = "server_push" | "bidirectional";

/**
 * Pure descriptor of a WebSocket stream route subscription.
 */
export type StreamOperation<
  TEvent,
  TClientMsg = never,
  TErr extends ErrorPayload = never,
  TKind extends StreamKind = StreamKind,
> = {
  readonly kind: "stream";
  readonly streamKind: TKind;
  readonly operationId: string;
  readonly requireAuth?: boolean;
  readonly permissions?: readonly string[];
  readonly tenantPermissions?: readonly string[];
  readonly id?: string;
  readonly query?: string;
  readonly body?: unknown;
  readonly bodySchema?: z.core.$ZodType<any, unknown>;
  readonly eventSchema: z.core.$ZodType<TEvent, unknown>;
  readonly clientMessageSchema?: z.core.$ZodType<TClientMsg, unknown>;
  readonly errors: readonly z.core.$ZodType<TErr, unknown>[];
};

/**
 * An `HttpOperation` allowed inside `batch(...)`.
 */
export type BatchableHttpOperation<
  TRes = any,
  TErr extends ErrorPayload = any,
  TTransactional extends boolean = boolean,
> = HttpOperation<TRes, TErr, true, TTransactional>;

/**
 * An `HttpOperation` allowed inside `transaction(...)` (and therefore also `batch(...)`).
 */
export type TransactionalHttpOperation<
  TRes = any,
  TErr extends ErrorPayload = any,
> = HttpOperation<TRes, TErr, true, true>;

export type TransactionChild =
  | TransactionalHttpOperation<any, any>
  | TransactionOperation<readonly TransactionChild[]>;

export type BatchChild =
  | BatchableHttpOperation<any, any, boolean>
  | TransactionOperation<readonly TransactionChild[]>;

export type TransactionOptions = {
  readonly id?: string;
  readonly abortParentOnFailure?: boolean;
};

/**
 * Pure descriptor of a transactional block (root transaction or nested savepoint)
 * executed via `POST /api/batch`.
 */
export type TransactionOperation<TOps extends readonly TransactionChild[]> = {
  readonly kind: "transaction";
  readonly id?: string;
  readonly abortParentOnFailure?: boolean;
  readonly operations: TOps;
};

/**
 * Pure descriptor of a batch executed via `POST /api/batch`.
 */
export type BatchOperation<TOps extends readonly BatchChild[]> = {
  readonly kind: "batch";
  readonly operations: TOps;
};

export type AnyOperation =
  | HttpOperation<any, any, boolean, boolean>
  | TransactionOperation<readonly TransactionChild[]>
  | BatchOperation<readonly BatchChild[]>;

/**
 * Groups one or more batchable operations (requests and/or transactions) into a
 * single `POST /api/batch` call.
 */
export function batch<const TOps extends readonly [BatchChild, ...BatchChild[]]>(
  operations: TOps,
): BatchOperation<TOps> {
  return { kind: "batch", operations };
}

/**
 * Groups one or more transactional operations (and/or nested savepoint
 * transactions) into a database transaction executed via `POST /api/batch`.
 */
export function transaction<const TOps extends readonly [TransactionChild, ...TransactionChild[]]>(
  operations: TOps,
  options?: TransactionOptions,
): TransactionOperation<TOps> {
  return {
    kind: "transaction",
    operations,
    ...(options?.id !== undefined ? { id: options.id } : {}),
    ...(options?.abortParentOnFailure !== undefined
      ? { abortParentOnFailure: options.abortParentOnFailure }
      : {}),
  };
}

/**
 * Encodes a typed query object into a URL query string without a leading `?`.
 */
export function encodeQueryParams(
  query: Readonly<Record<string, unknown>> | undefined,
  schema?: z.core.$ZodType<any, unknown>,
): string {
  if (query === undefined) {
    return "";
  }

  const encoded = (schema !== undefined ? z.encode(schema, query) : query) as Record<
    string,
    unknown
  >;
  const params = new URLSearchParams();

  for (const [key, value] of Object.entries(encoded)) {
    if (value === undefined || value === null) {
      continue;
    }

    if (Array.isArray(value)) {
      for (const item of value) {
        if (item !== undefined && item !== null) {
          params.append(key, String(item));
        }
      }
    } else {
      params.append(key, String(value));
    }
  }

  return params.toString();
}

/**
 * Encodes a structured `Queryable` query object into a `q=<url-encoded JSON>`
 * query string without a leading `?`.
 */
export function encodeQueryJson(
  query: unknown,
  schema?: z.core.$ZodType<any, unknown>,
): string {
  if (query === undefined || query === null) {
    return "";
  }

  const encoded = schema !== undefined ? z.encode(schema, query) : query;
  return `q=${encodeURIComponent(JSON.stringify(encoded))}`;
}

/**
 * Narrows an entity's full field map based on a literal `select` tuple.
 */
export type SelectedFields<
  TFields,
  TSelect extends readonly (keyof TFields)[] | null | undefined,
> = [TSelect] extends [null | undefined]
  ? TFields
  : TSelect extends readonly (infer K extends keyof TFields)[]
    ? [K] extends [never]
      ? TFields
      : keyof TFields extends K
        ? Partial<TFields>
        : { [P in K]: TFields[P] }
    : TFields;

/**
 * Rebuilds the query literal shape from the `select`/`include` type arguments of a
 * query operation, so `{Entity}Selected` can still narrow the response.
 */
export type QueryShape<TSelect, TInclude = undefined> =
  ([TSelect] extends [undefined]
    ? { readonly select?: never }
    : [undefined] extends [TSelect]
      ? { readonly select?: TSelect & ({} | null) }
      : { readonly select: TSelect & ({} | null) }) &
  ([TInclude] extends [undefined]
    ? { readonly include?: never }
    : [undefined] extends [TInclude]
      ? { readonly include?: TInclude & ({} | null) }
      : { readonly include: TInclude & ({} | null) });

export type FieldSchemas<TFields> = {
  readonly [K in keyof TFields]: z.core.$ZodType<TFields[K], unknown>;
};

export function buildProjectionSchema<TResult>(
  fields: Readonly<Record<string, z.core.SomeType>>,
  query?: {
    readonly select?: readonly string[] | null | undefined;
    readonly include?: Readonly<Record<string, unknown>> | null | undefined;
  },
  includes?: Readonly<Record<string, (subQuery: any) => z.core.SomeType>>,
): z.ZodType<TResult, unknown>;
export function buildProjectionSchema(
  fields: Readonly<Record<string, z.core.SomeType>>,
  query?: {
    readonly select?: readonly string[] | null | undefined;
    readonly include?: Readonly<Record<string, unknown>> | null | undefined;
  },
  includes?: Readonly<Record<string, (subQuery: any) => z.core.SomeType>>,
): z.ZodType<unknown, unknown> {
  const shape: Record<string, z.core.SomeType> = {};
  const select = query?.select;

  if (!select || select.length === 0) {
    for (const [key, schema] of Object.entries(fields)) {
      shape[key] = schema;
    }
  } else {
    for (const key of select) {
      const schema = fields[key];
      if (schema !== undefined) {
        shape[key] = schema;
      }
    }
  }

  if (query?.include && includes) {
    for (const [key, subQuery] of Object.entries(query.include)) {
      if (subQuery !== undefined && subQuery !== null) {
        const buildInclude = includes[key];
        if (buildInclude) {
          shape[key] = buildInclude(subQuery);
        }
      }
    }
  }

  return z.object(shape);
}
