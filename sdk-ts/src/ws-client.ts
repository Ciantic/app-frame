import { z } from "zod";
import type { SafeHttpResult } from "./client.ts";
import { ApiError, type ErrorPayload, UnexpectedApiError } from "./errors.ts";
import type { HttpOperation, StreamKind, StreamOperation } from "./operations.ts";

export interface WebSocketLike {
  readonly readyState: number;
  send(data: string): void;
  close(code?: number, reason?: string): void;
  addEventListener(type: "open", listener: () => void): void;
  addEventListener(type: "message", listener: (event: { readonly data: unknown }) => void): void;
  addEventListener(type: "error", listener: (event: unknown) => void): void;
  addEventListener(type: "close", listener: (event: unknown) => void): void;
}

export type WsClientOptions = {
  readonly url: string;
  readonly createSocket?: (url: string) => WebSocketLike;
};

type ServerFrame =
  | { readonly kind: "response"; readonly id: string; readonly status: number; readonly body?: unknown }
  | { readonly kind: "subscribed"; readonly id: string }
  | { readonly kind: "event"; readonly id: string; readonly data: unknown }
  | { readonly kind: "stream_end"; readonly id: string }
  | { readonly kind: "stream_error"; readonly id: string; readonly status: number; readonly body?: unknown }
  | { readonly kind: "pong"; readonly id?: string }
  | { readonly kind: "error"; readonly status: number; readonly body: unknown };

type PendingRpc = {
  readonly resolve: (frame: { readonly status: number; readonly body?: unknown }) => void;
  readonly reject: (err: unknown) => void;
};

type ActiveSubscription = {
  onSubscribed: () => void;
  onEvent: (data: unknown) => void;
  onEnd: () => void;
  onError: (status: number, body: unknown) => void;
};

export interface WsSubscription<TEvent, TClientMsg = never> extends AsyncIterable<TEvent> {
  readonly id: string;
  unsubscribe(): void;
  send: [TClientMsg] extends [never] ? never : (message: TClientMsg) => void;
}

export class WsClient {
  private readonly url: string;
  private readonly createSocket: (url: string) => WebSocketLike;
  private socket: WebSocketLike | undefined;
  private connectPromise: Promise<void> | undefined;
  private nextId = 1;
  private readonly pendingRpcs = new Map<string, PendingRpc>();
  private readonly subscriptions = new Map<string, ActiveSubscription>();

  constructor(options: WsClientOptions) {
    this.url = options.url;
    this.createSocket =
      options.createSocket ??
      ((url: string) => {
        const WsCtor = (globalThis as { WebSocket?: new (url: string) => WebSocketLike }).WebSocket;
        if (!WsCtor) {
          throw new Error("globalThis.WebSocket is not available; pass createSocket");
        }
        return new WsCtor(url);
      });
  }

  connect(): Promise<void> {
    if (this.socket && this.socket.readyState === 1) {
      return Promise.resolve();
    }
    if (this.connectPromise) {
      return this.connectPromise;
    }

    const ws = this.createSocket(this.url);
    this.socket = ws;

    this.connectPromise = new Promise<void>((resolve, reject) => {
      let settled = false;

      ws.addEventListener("open", () => {
        settled = true;
        resolve();
      });

      ws.addEventListener("error", (err) => {
        if (!settled) {
          settled = true;
          this.connectPromise = undefined;
          reject(err instanceof Error ? err : new Error("WebSocket connection error"));
        }
      });

      ws.addEventListener("close", () => {
        const closeErr = new UnexpectedApiError(503, null, "websocket_closed");
        if (!settled) {
          settled = true;
          reject(closeErr);
        }
        this.connectPromise = undefined;
        this.socket = undefined;
        for (const pending of this.pendingRpcs.values()) {
          pending.reject(closeErr);
        }
        this.pendingRpcs.clear();
        for (const sub of this.subscriptions.values()) {
          sub.onError(503, { title: "Service Unavailable", status: 503 });
        }
        this.subscriptions.clear();
      });

      ws.addEventListener("message", (event) => {
        if (typeof event.data !== "string") {
          return;
        }
        const frame = JSON.parse(event.data) as ServerFrame;
        this.handleFrame(frame);
      });
    });

    return this.connectPromise;
  }

  close(): void {
    this.socket?.close();
    this.socket = undefined;
    this.connectPromise = undefined;
  }

  async exec<TRes, TErr extends ErrorPayload>(
    operation: HttpOperation<TRes, TErr, boolean, boolean>,
  ): Promise<TRes> {
    const result = await this.safeExec(operation);
    if (!result.ok) {
      throw result.error;
    }
    return result.data;
  }

  async safeExec<TRes, TErr extends ErrorPayload>(
    operation: HttpOperation<TRes, TErr, boolean, boolean>,
  ): Promise<SafeHttpResult<TRes, TErr>> {
    if (operation.wsRpc === false) {
      return {
        ok: false,
        status: 404,
        error: new UnexpectedApiError(404, null, "ws_rpc_disabled"),
      };
    }

    await this.connect();
    const id = operation.id ?? `req-${this.nextId++}`;
    const wireBody =
      operation.body === undefined
        ? undefined
        : operation.bodySchema !== undefined
          ? z.encode(operation.bodySchema, operation.body)
          : operation.body;

    const raw = await new Promise<{ readonly status: number; readonly body?: unknown }>(
      (resolve, reject) => {
        this.pendingRpcs.set(id, { resolve, reject });
        this.sendFrame({
          kind: "request",
          id,
          operationId: operation.operationId,
          ...(operation.query !== undefined && operation.query.length > 0
            ? { query: operation.query }
            : {}),
          ...(wireBody !== undefined ? { body: wireBody } : {}),
        });
      },
    );

    if (raw.status >= 200 && raw.status < 300) {
      return {
        ok: true,
        status: raw.status,
        data: z.decode(operation.responseSchema, raw.body),
      };
    }

    return {
      ok: false,
      status: raw.status,
      error: resolveWsError(raw.status, raw.body, operation.errors),
    };
  }

  async subscribe<
    TEvent,
    TClientMsg = never,
    TErr extends ErrorPayload = never,
    TKind extends StreamKind = StreamKind,
  >(
    operation: StreamOperation<TEvent, TClientMsg, TErr, TKind>,
  ): Promise<WsSubscription<TEvent, TClientMsg>> {
    await this.connect();
    const id = operation.id ?? `sub-${this.nextId++}`;
    const wireBody =
      operation.body === undefined
        ? undefined
        : operation.bodySchema !== undefined
          ? z.encode(operation.bodySchema, operation.body)
          : operation.body;

    const queue: Array<
      | { readonly kind: "event"; readonly value: TEvent }
      | { readonly kind: "end" }
      | { readonly kind: "error"; readonly error: unknown }
    > = [];
    let waiter: (() => void) | undefined;
    let closed = false;

    const wake = () => {
      const w = waiter;
      waiter = undefined;
      w?.();
    };

    await new Promise<void>((resolve, reject) => {
      let subscribed = false;
      this.subscriptions.set(id, {
        onSubscribed: () => {
          subscribed = true;
          resolve();
        },
        onEvent: (data) => {
          try {
            const decoded = z.decode(operation.eventSchema, data);
            queue.push({ kind: "event", value: decoded });
          } catch (err) {
            queue.push({ kind: "error", error: err });
          }
          wake();
        },
        onEnd: () => {
          closed = true;
          queue.push({ kind: "end" });
          wake();
        },
        onError: (status, body) => {
          const err = resolveWsError(status, body, operation.errors);
          if (!subscribed) {
            reject(err);
            return;
          }
          closed = true;
          queue.push({ kind: "error", error: err });
          wake();
        },
      });

      this.sendFrame({
        kind: "subscribe",
        id,
        operationId: operation.operationId,
        ...(operation.query !== undefined && operation.query.length > 0
          ? { query: operation.query }
          : {}),
        ...(wireBody !== undefined ? { body: wireBody } : {}),
      });
    });

    const unsubscribe = () => {
      if (closed) {
        return;
      }
      closed = true;
      this.subscriptions.delete(id);
      if (this.socket && this.socket.readyState === 1) {
        this.sendFrame({ kind: "unsubscribe", id });
      }
      queue.push({ kind: "end" });
      wake();
    };

    const sendFn = (message: TClientMsg) => {
      if (closed) {
        throw new Error(`subscription ${id} is closed`);
      }
      const encoded =
        operation.clientMessageSchema !== undefined
          ? z.encode(operation.clientMessageSchema, message)
          : message;
      this.sendFrame({ kind: "stream_message", id, body: encoded });
    };

    const asyncIterator = async function* (): AsyncGenerator<TEvent, void, void> {
      try {
        while (true) {
          while (queue.length === 0) {
            await new Promise<void>((r) => {
              waiter = r;
            });
          }
          const next = queue.shift()!;
          if (next.kind === "event") {
            yield next.value;
          } else if (next.kind === "error") {
            throw next.error;
          } else {
            return;
          }
        }
      } finally {
        unsubscribe();
      }
    };

    return {
      id,
      unsubscribe,
      send: sendFn as WsSubscription<TEvent, TClientMsg>["send"],
      [Symbol.asyncIterator]: asyncIterator,
    };
  }

  private sendFrame(frame: Record<string, unknown>): void {
    if (!this.socket || this.socket.readyState !== 1) {
      throw new UnexpectedApiError(503, null, "websocket_not_open");
    }
    this.socket.send(JSON.stringify(frame));
  }

  private handleFrame(frame: ServerFrame): void {
    switch (frame.kind) {
      case "response": {
        const pending = this.pendingRpcs.get(frame.id);
        if (!pending) {
          return;
        }
        this.pendingRpcs.delete(frame.id);
        pending.resolve({ status: frame.status, body: frame.body });
        return;
      }
      case "subscribed": {
        this.subscriptions.get(frame.id)?.onSubscribed();
        return;
      }
      case "event": {
        this.subscriptions.get(frame.id)?.onEvent(frame.data);
        return;
      }
      case "stream_end": {
        const sub = this.subscriptions.get(frame.id);
        this.subscriptions.delete(frame.id);
        sub?.onEnd();
        return;
      }
      case "stream_error": {
        const sub = this.subscriptions.get(frame.id);
        this.subscriptions.delete(frame.id);
        sub?.onError(frame.status, frame.body);
        return;
      }
      case "pong":
      case "error":
        return;
    }
  }
}

function resolveWsError<TErr extends ErrorPayload>(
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
