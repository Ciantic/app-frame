# Example WebSocket chat

Small chat server demonstrating `#[ws_route]` stream routes over WebSocket, with messages stored in PostgreSQL through appframe's dbkit model derives.

## Routes

- `chat` (bidirectional stream): subscribe to receive all chat messages; send `stream_message` frames with `{"user":"alice","text":"hello"}` to insert a row into `chat_message` and broadcast it.
- `history` (server-push stream): on subscribe, loads the latest 50 messages from the database in chronological order and then ends with `stream_end`.

The schema is described in [schema.sql](./src/schema.sql), generated from the `ChatMessage` model:

```bash
cargo run -p example-websocket-chat -- --schema
```

## Run

```bash
cargo run -p example-websocket-chat
# or
LISTEN_ADDR=127.0.0.1:8080 DATABASE_URL=postgres://... cargo run -p example-websocket-chat
```

Without `DATABASE_URL`, the binary starts a throwaway PostgreSQL via `pgtest-server` and applies the schema on startup. With `DATABASE_URL`, it also applies the schema before serving.

Connect with any WebSocket client to `ws://127.0.0.1:3000/ws`. Frames use the appframe multiplexed WebSocket protocol:

```json
{"kind":"subscribe","id":"chat","operationId":"chat"}
```

```json
{"kind":"stream_message","id":"chat","body":{"user":"alice","text":"hello"}}
```

```json
{"kind":"subscribe","id":"history","operationId":"history"}
```

```json
{"kind":"unsubscribe","id":"chat"}
```

A valid `stream_message` is inserted into `chat_message` and broadcast as an `event` frame to every subscriber of the `chat` stream:

```json
{"kind":"event","id":"chat","data":{"id":"019...","user":"alice","text":"hello","sent_at":"2026-01-01T00:00:00Z"}}
```

## Tests

```bash
cargo nextest run -p example-websocket-chat
```
