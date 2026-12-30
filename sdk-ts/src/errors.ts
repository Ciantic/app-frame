import { z } from "zod";

// Wire shape for route-specific error payloads.
export type ErrorPayload = {
  readonly error: string;
  readonly message?: string;
};

/**
 * Typed HTTP / domain error returned by an AppFrame endpoint and decoded
 * via one of the route's declared Zod error schemas.
 */
export class ApiError<TBody extends ErrorPayload = ErrorPayload> extends Error {
  readonly status: number;
  readonly code: TBody["error"];
  readonly body: TBody;

  constructor(status: number, body: TBody, message?: string) {
    super(message ?? extractErrorMessage(body) ?? `API request failed (${body.error}, HTTP ${status}).`);
    this.name = new.target.name;
    this.status = status;
    this.code = body.error;
    this.body = body;
  }
}

const problemFields = { title: z.string(), detail: z.string() };

export const ProblemSchema = z.discriminatedUnion("type", [
  z.object({ ...problemFields, type: z.literal("/problems/permission-denied"), status: z.literal(403) }),
  z.object({ ...problemFields, type: z.literal("/problems/unique-violation"), status: z.literal(409) }),
  z.object({ ...problemFields, type: z.literal("/problems/foreign-key-violation"), status: z.literal(409) }),
  z.object({ ...problemFields, type: z.literal("/problems/version-conflict"), status: z.literal(409) }),
  z.object({ ...problemFields, type: z.literal("/problems/check-violation"), status: z.literal(422) }),
  z.object({ ...problemFields, type: z.literal("/problems/not-null-violation"), status: z.literal(422) }),
]);

export type Problem = z.infer<typeof ProblemSchema>;

export class ProblemError extends Error {
  readonly status: Problem["status"];
  readonly code: Problem["type"];
  readonly body: Problem;

  constructor(body: Problem) {
    super(body.detail);
    this.name = new.target.name;
    this.status = body.status;
    this.code = body.type;
    this.body = body;
  }
}

export type RequestError<TErr extends ErrorPayload> =
  | ([TErr] extends [never] ? never : ApiError<TErr>)
  | ProblemError
  | UnexpectedApiError;

/**
 * Fallback error returned or thrown when the server responds with an HTTP
 * status or payload that does not match any declared endpoint error schema.
 */
export class UnexpectedApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly body: unknown;

  constructor(status: number, body: unknown, code = "unexpected_error", message?: string) {
    super(message ?? extractErrorMessage(body) ?? `Unexpected API error (HTTP ${status}).`);
    this.name = new.target.name;
    this.status = status;
    this.code = code;
    this.body = body;
  }
}

/**
 * Thrown by `client.exec(...)` when a transaction in a batch rolled back
 * without a more specific inner operation error.
 */
export class BatchRollbackError extends Error {
  readonly results: readonly unknown[];

  constructor(results: readonly unknown[], message = "Batch transaction rolled back.") {
    super(message);
    this.name = new.target.name;
    this.results = results;
  }
}

function extractErrorMessage(body: unknown): string | undefined {
  if (typeof body !== "object" || body === null) {
    return undefined;
  }

  const record = body as Record<string, unknown>;
  if (typeof record["message"] === "string" && record["message"].length > 0) {
    return record["message"];
  }
  if (typeof record["detail"] === "string" && record["detail"].length > 0) {
    return record["detail"];
  }
  if (typeof record["title"] === "string" && record["title"].length > 0) {
    return record["title"];
  }

  return undefined;
}

export function resolveError<TErr extends ErrorPayload>(
  status: number,
  body: unknown,
  errorSchemas: readonly z.core.$ZodType<TErr, unknown>[],
): RequestError<TErr> {
  const problem = ProblemSchema.safeParse(body);
  if (problem.success && problem.data.status === status) {
    return new ProblemError(problem.data);
  }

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
