import assert from "node:assert/strict";
import test from "node:test";
import { z } from "zod";
import {
  ProblemError,
  UnexpectedApiError,
  WsClient,
  type HttpOperation,
  type StreamOperation,
  type WebSocketLike,
} from "../src/index.ts";

class MockWebSocket implements WebSocketLike {
  readyState = 1;
  readonly sent: Array<Record<string, unknown>> = [];
  private readonly listeners = new Map<string, Array<(event: any) => void>>();

  send(data: string): void {
    this.sent.push(JSON.parse(data) as Record<string, unknown>);
  }

  close(): void {
    this.readyState = 3;
    this.emit("close", {});
  }

  addEventListener(type: string, listener: (event: any) => void): void {
    const list = this.listeners.get(type) ?? [];
    list.push(listener);
    this.listeners.set(type, list);
  }

  emit(type: string, event: any): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }

  emitServerFrame(frame: Record<string, unknown>): void {
    this.emit("message", { data: JSON.stringify(frame) });
  }
}

test("WsClient exec and safeExec handle wsRpc and responses", async () => {
  const socket = new MockWebSocket();
  const client = new WsClient({
    url: "ws://localhost/ws",
    createSocket: () => {
      queueMicrotask(() => socket.emit("open", {}));
      return socket;
    },
  });

  const echoOp: HttpOperation<{ readonly text: string }, never, true, false> = {
    kind: "request",
    operationId: "echo",
    method: "POST",
    path: "/api/echo",
    batchable: true,
    transactional: false,
    wsRpc: true,
    body: { text: "hi" },
    responseSchema: z.object({ text: z.string() }),
    errors: [],
  };

  const execPromise = client.exec(echoOp);
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(socket.sent.length, 1);
  const reqFrame = socket.sent[0]!;
  assert.equal(reqFrame["kind"], "request");
  assert.equal(reqFrame["operationId"], "echo");

  socket.emitServerFrame({
    kind: "response",
    id: reqFrame["id"],
    status: 200,
    body: { text: "hi" },
  });
  assert.deepEqual(await execPromise, { text: "hi" });

  const denied = client.safeExec(echoOp);
  await new Promise((r) => setTimeout(r, 0));
  socket.emitServerFrame({
    kind: "response",
    id: socket.sent[1]!["id"],
    status: 403,
    body: {
      type: "/problems/permission-denied",
      status: 403,
      title: "Permission denied",
      detail: "You do not have permission to perform this operation.",
    },
  });
  const result = await denied;
  assert.ok(!result.ok && result.error instanceof ProblemError);
  assert.equal(result.error.code, "/problems/permission-denied");

  const noWsOp: HttpOperation<string, never, false, false> = {
    kind: "request",
    operationId: "health",
    method: "GET",
    path: "/health",
    batchable: false,
    transactional: false,
    wsRpc: false,
    responseSchema: z.string(),
    errors: [],
  };
  const safeRes = await client.safeExec(noWsOp);
  assert.equal(safeRes.ok, false);
  if (!safeRes.ok) {
    assert.ok(safeRes.error instanceof UnexpectedApiError);
    assert.equal(safeRes.error.code, "ws_rpc_disabled");
  }
});

test("WsClient subscribe streams events, supports bidirectional send and unsubscribe", async () => {
  const socket = new MockWebSocket();
  const client = new WsClient({
    url: "ws://localhost/ws",
    createSocket: () => {
      queueMicrotask(() => socket.emit("open", {}));
      return socket;
    },
  });

  const bidiOp: StreamOperation<{ readonly seq: number }, { readonly ack: number }, never, "bidirectional"> = {
    kind: "stream",
    streamKind: "bidirectional",
    operationId: "bidiStream",
    eventSchema: z.object({ seq: z.number() }),
    clientMessageSchema: z.object({ ack: z.number() }),
    errors: [],
  };

  const subPromise = client.subscribe(bidiOp);
  await new Promise((r) => setTimeout(r, 0));
  const subFrame = socket.sent[0]!;
  assert.equal(subFrame["kind"], "subscribe");
  const subId = subFrame["id"] as string;
  socket.emitServerFrame({ kind: "subscribed", id: subId });

  const sub = await subPromise;
  sub.send({ ack: 7 });
  assert.deepEqual(socket.sent[1], { kind: "stream_message", id: subId, body: { ack: 7 } });

  socket.emitServerFrame({ kind: "event", id: subId, data: { seq: 1 } });
  socket.emitServerFrame({ kind: "event", id: subId, data: { seq: 2 } });
  socket.emitServerFrame({ kind: "stream_end", id: subId });

  const received: number[] = [];
  for await (const item of sub) {
    received.push(item.seq);
  }
  assert.deepEqual(received, [1, 2]);
});

test("WsClient subscribe rejects on initial stream_error", async () => {
  const socket = new MockWebSocket();
  const client = new WsClient({
    url: "ws://localhost/ws",
    createSocket: () => {
      queueMicrotask(() => socket.emit("open", {}));
      return socket;
    },
  });

  const streamOp: StreamOperation<{ readonly now: string }> = {
    kind: "stream",
    streamKind: "server_push",
    operationId: "clock",
    eventSchema: z.object({ now: z.string() }),
    errors: [],
  };

  const subPromise = client.subscribe(streamOp);
  await new Promise((r) => setTimeout(r, 0));
  const subFrame = socket.sent[0]!;
  socket.emitServerFrame({
    kind: "stream_error",
    id: subFrame["id"],
    status: 401,
    body: { title: "Unauthorized", status: 401 },
  });

  await assert.rejects(subPromise, (err: unknown) => {
    assert.ok(err instanceof UnexpectedApiError);
    assert.equal(err.status, 401);
    return true;
  });
});
