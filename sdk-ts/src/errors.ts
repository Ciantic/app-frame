/**
 * Base wire shape shared by all typed AppFrame HTTP error payloads.
 */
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
