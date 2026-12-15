//! Per-connection WebSocket multiplexing loop for RPC requests and active streams.

use crate::api::ApiError;
use crate::api::Bytes;
use crate::api::HeaderMap;
use crate::api::Method;
use crate::api::Request;
use crate::api::StreamContext;
use crate::ws::CompiledRouter;
use crate::ws::protocol::ClientFrame;
use crate::ws::protocol::ServerFrame;
use crate::ws::protocol::api_error_parts;
use crate::ws::protocol::response_body_json;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::AsyncRead;
use tokio::io::AsyncWrite;
use tokio::sync::Mutex;
use tokio::sync::Semaphore;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

struct SubscriptionHandle {
    cancel: watch::Sender<bool>,
    incoming: Option<mpsc::Sender<Bytes>>,
}

impl<S> CompiledRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    /// Runs the multiplexed RPC and stream dispatch loop on an upgraded `WebSocketStream`.
    pub async fn handle_socket<T>(
        self: Arc<Self>,
        state: S,
        ws_stream: WebSocketStream<T>,
        handshake_headers: HeaderMap,
    ) where
        T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (mut ws_tx, mut ws_rx) = ws_stream.split();
        let (out_tx, mut out_rx) = mpsc::channel::<ServerFrame>(self.config.outbound_buffer.max(1));

        let writer = tokio::spawn(async move {
            while let Some(frame) = out_rx.recv().await {
                let Ok(text) = serde_json::to_string(&frame) else {
                    continue;
                };
                if ws_tx.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            let _ = ws_tx.close().await;
        });

        let subscriptions: Arc<Mutex<HashMap<String, SubscriptionHandle>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let rpc_semaphore = Arc::new(Semaphore::new(self.config.max_in_flight_requests.max(1)));

        while let Some(msg_result) = ws_rx.next().await {
            let msg = match msg_result {
                Ok(msg) => msg,
                Err(_) => break,
            };

            let raw_text = match msg {
                Message::Text(text) => text.to_string(),
                Message::Binary(bytes) => match String::from_utf8(bytes.to_vec()) {
                    Ok(text) => text,
                    Err(_) => {
                        let _ = out_tx
                            .send(ServerFrame::Error {
                                status: 400,
                                body: json!({
                                    "title": "Bad Request",
                                    "status": 400,
                                    "detail": "binary frame is not valid UTF-8 JSON"
                                }),
                            })
                            .await;
                        continue;
                    }
                },
                Message::Ping(_) | Message::Pong(_) => continue,
                Message::Close(_) => break,
                Message::Frame(_) => continue,
            };

            let frame: ClientFrame = match serde_json::from_str(&raw_text) {
                Ok(frame) => frame,
                Err(error) => {
                    let _ = out_tx
                        .send(ServerFrame::Error {
                            status: 400,
                            body: json!({
                                "title": "Bad Request",
                                "status": 400,
                                "detail": format!("invalid WebSocket frame: {error}")
                            }),
                        })
                        .await;
                    continue;
                }
            };

            match frame {
                ClientFrame::Ping { id } => {
                    let _ = out_tx.send(ServerFrame::Pong { id }).await;
                }
                ClientFrame::Request {
                    id,
                    operation_id,
                    params,
                    query,
                    body,
                } => {
                    let Some(handler) = self.rpc.get(&operation_id).cloned() else {
                        let (status, err_body) = api_error_parts(ApiError::NotFound);
                        let _ = out_tx
                            .send(ServerFrame::Response {
                                id,
                                status,
                                body: Some(err_body),
                            })
                            .await;
                        continue;
                    };

                    let Ok(permit) = rpc_semaphore.clone().try_acquire_owned() else {
                        let _ = out_tx
                            .send(ServerFrame::Response {
                                id,
                                status: 429,
                                body: Some(json!({
                                    "title": "Too Many Requests",
                                    "status": 429,
                                    "detail": "max in-flight WebSocket requests exceeded"
                                })),
                            })
                            .await;
                        continue;
                    };

                    let req = build_request(&handshake_headers, params, query, body);
                    let state = state.clone();
                    let out_tx = out_tx.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        let frame = match handler(state, req).await {
                            Ok(res) => ServerFrame::Response {
                                id,
                                status: res.status.as_u16(),
                                body: response_body_json(&res),
                            },
                            Err(err) => {
                                let (status, body) = api_error_parts(err);
                                ServerFrame::Response {
                                    id,
                                    status,
                                    body: Some(body),
                                }
                            }
                        };
                        let _ = out_tx.send(frame).await;
                    });
                }
                ClientFrame::Subscribe {
                    id,
                    operation_id,
                    params,
                    query,
                    body,
                } => {
                    let Some(entry) = self.streams.get(&operation_id) else {
                        let (status, err_body) = api_error_parts(ApiError::NotFound);
                        let _ = out_tx
                            .send(ServerFrame::StreamError {
                                id,
                                status,
                                body: Some(err_body),
                            })
                            .await;
                        continue;
                    };

                    {
                        let subs = subscriptions.lock().await;
                        if subs.contains_key(&id) {
                            let (status, err_body) = api_error_parts(ApiError::conflict(format!(
                                "subscription `{id}` already exists"
                            )));
                            let _ = out_tx
                                .send(ServerFrame::StreamError {
                                    id,
                                    status,
                                    body: Some(err_body),
                                })
                                .await;
                            continue;
                        }
                        if subs.len() >= self.config.max_subscriptions {
                            let _ = out_tx
                                .send(ServerFrame::StreamError {
                                    id,
                                    status: 429,
                                    body: Some(json!({
                                        "title": "Too Many Requests",
                                        "status": 429,
                                        "detail": "max active subscriptions exceeded"
                                    })),
                                })
                                .await;
                            continue;
                        }
                    }

                    let handler = entry.handler.clone();
                    let bidirectional = entry.bidirectional;
                    let req = build_request(&handshake_headers, params, query, body);
                    let (cancel_tx, mut cancel_rx) = watch::channel(false);
                    let (in_tx, in_rx) = if bidirectional {
                        let (tx, rx) = mpsc::channel(64);
                        (Some(tx), Some(rx))
                    } else {
                        (None, None)
                    };

                    {
                        let mut subs = subscriptions.lock().await;
                        subs.insert(
                            id.clone(),
                            SubscriptionHandle {
                                cancel: cancel_tx,
                                incoming: in_tx,
                            },
                        );
                    }

                    let stream_ctx = StreamContext::new(cancel_rx.clone(), in_rx);
                    let state = state.clone();
                    let out_tx = out_tx.clone();
                    let subscriptions = subscriptions.clone();

                    tokio::spawn(async move {
                        let result = handler(state, req, stream_ctx).await;
                        let mut stream = match result {
                            Ok(stream) => stream,
                            Err(err) => {
                                subscriptions.lock().await.remove(&id);
                                let (status, err_body) = api_error_parts(err);
                                let _ = out_tx
                                    .send(ServerFrame::StreamError {
                                        id,
                                        status,
                                        body: Some(err_body),
                                    })
                                    .await;
                                return;
                            }
                        };

                        if out_tx
                            .send(ServerFrame::Subscribed { id: id.clone() })
                            .await
                            .is_err()
                        {
                            subscriptions.lock().await.remove(&id);
                            return;
                        }

                        loop {
                            let next_item = tokio::select! {
                                biased;
                                _ = cancel_rx.changed() => {
                                    if *cancel_rx.borrow() {
                                        break;
                                    }
                                    continue;
                                }
                                item = stream.next() => item,
                            };

                            match next_item {
                                Some(Ok(event)) => {
                                    let data =
                                        serde_json::from_slice::<serde_json::Value>(&event.data)
                                            .unwrap_or_else(|_| {
                                                serde_json::Value::String(
                                                    String::from_utf8_lossy(&event.data)
                                                        .into_owned(),
                                                )
                                            });
                                    if out_tx
                                        .send(ServerFrame::Event {
                                            id: id.clone(),
                                            data,
                                        })
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                                Some(Err(err)) => {
                                    let (status, err_body) = api_error_parts(err);
                                    let _ = out_tx
                                        .send(ServerFrame::StreamError {
                                            id: id.clone(),
                                            status,
                                            body: Some(err_body),
                                        })
                                        .await;
                                    break;
                                }
                                None => {
                                    let _ = out_tx
                                        .send(ServerFrame::StreamEnd { id: id.clone() })
                                        .await;
                                    break;
                                }
                            }
                        }

                        subscriptions.lock().await.remove(&id);
                    });
                }
                ClientFrame::Unsubscribe { id } => {
                    if let Some(sub) = subscriptions.lock().await.remove(&id) {
                        let _ = sub.cancel.send(true);
                    }
                }
                ClientFrame::StreamMessage { id, body } => {
                    let incoming = {
                        let subs = subscriptions.lock().await;
                        subs.get(&id).and_then(|s| s.incoming.clone())
                    };
                    let Some(tx) = incoming else {
                        let (status, err_body) = api_error_parts(ApiError::bad_request(format!(
                            "no bidirectional subscription `{id}`"
                        )));
                        let _ = out_tx
                            .send(ServerFrame::StreamError {
                                id,
                                status,
                                body: Some(err_body),
                            })
                            .await;
                        continue;
                    };

                    if let Ok(bytes) = serde_json::to_vec(&body) {
                        let _ = tx.send(Bytes::from(bytes)).await;
                    }
                }
            }
        }

        let drained: Vec<SubscriptionHandle> = {
            let mut subs = subscriptions.lock().await;
            subs.drain().map(|(_, v)| v).collect()
        };
        for sub in drained {
            let _ = sub.cancel.send(true);
        }

        drop(out_tx);
        let _ = writer.await;
    }
}

fn build_request(
    handshake_headers: &HeaderMap,
    params: HashMap<String, String>,
    query: String,
    body: Option<serde_json::Value>,
) -> Request {
    let body_bytes = match body {
        Some(value) => serde_json::to_vec(&value)
            .map(Bytes::from)
            .unwrap_or_default(),
        None => Bytes::new(),
    };

    Request {
        method: Method::GET,
        path: String::new(),
        query,
        headers: handshake_headers.clone(),
        body: body_bytes,
        path_params: params.into_iter().collect(),
    }
}
