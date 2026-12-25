//! 토스 실시간 체결 WebSocket (설계서 9.1, 9.3).
//!
//! 연결 하나로 전체 종목을 구독한다. 구독 직후에는 스냅샷이 없고 메시지가 빠질 수 있으므로,
//! 구독이 확인되면 REST로 현재가를 받고 이후 60초마다 보정한다. 끊기면 간격을 늘려 가며
//! 다시 연결하고, 키나 권한 문제면 멈추고 사용자에게 맡긴다.

use super::client::{Token, TossClient};
use crate::{ConnectionState, ProviderError, ProviderEvent};
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::Duration;
use stockpet_core::quote::{Market, Quote, Symbol};
use tokio::sync::{mpsc, watch};
use tokio::time::{interval_at, sleep, timeout, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_util::sync::CancellationToken;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// `PING`과 REST 보정 간격.
const KEEPALIVE: Duration = Duration::from_secs(60);
/// `PING`에 `pong`도 오지 않으면 끊긴 것으로 본다.
const SILENCE_LIMIT: Duration = Duration::from_secs(75);
/// 이보다 오래 끊겨 있으면 화면에 연결 이상을 알린다.
const REPORT_AFTER: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// 연결 하나가 끝난 이유.
enum End {
    /// 취소됐거나 받는 쪽이 사라졌다.
    Stop,
    /// 서버가 토큰을 거절했다.
    Revoked(Token),
    Failed(ProviderError),
}

impl From<ProviderError> for End {
    fn from(e: ProviderError) -> Self {
        End::Failed(e)
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Incoming {
    Subscriptions {
        #[serde(default)]
        rejected: Vec<serde_json::Value>,
    },
    Message {
        topic: String,
        data: serde_json::Value,
    },
    Error {
        error: ErrorBody,
    },
    Pong,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct ErrorBody {
    code: String,
}

#[derive(Deserialize)]
struct Trade {
    price: Decimal,
    timestamp: DateTime<Utc>,
    currency: String,
}

pub(super) async fn run(
    client: &TossClient,
    symbols: watch::Receiver<Vec<Symbol>>,
    events: mpsc::Sender<ProviderEvent>,
    cancel: CancellationToken,
) -> Result<(), ProviderError> {
    let (up_tx, up_rx) = watch::channel(false);
    let result = tokio::select! {
        () = cancel.cancelled() => return Ok(()),
        () = report_state(up_rx, &events) => return Ok(()),
        result = reconnect(client, symbols, &events, &up_tx) => result,
    };
    if result.is_err() {
        let state = ProviderEvent::State(ConnectionState::ActionRequired);
        let _ = events.send(state).await; // 받는 쪽이 없으면 알릴 곳도 없다
    }
    result
}

/// 연결되면 `Live`, 5초 넘게 끊겨 있으면 `Reconnecting`을 알린다.
async fn report_state(mut up: watch::Receiver<bool>, events: &mpsc::Sender<ProviderEvent>) {
    loop {
        let state = if *up.borrow_and_update() {
            ConnectionState::Live
        } else {
            match timeout(REPORT_AFTER, up.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => return,
                Err(_) => ConnectionState::Reconnecting,
            }
        };
        if events.send(ProviderEvent::State(state)).await.is_err() || up.changed().await.is_err() {
            return;
        }
    }
}

/// 끊길 때마다 다시 연결한다. 사용자가 조치해야 하는 오류만 `Err`로 돌려준다.
async fn reconnect(
    client: &TossClient,
    mut symbols: watch::Receiver<Vec<Symbol>>,
    events: &mpsc::Sender<ProviderEvent>,
    up: &watch::Sender<bool>,
) -> Result<(), ProviderError> {
    let mut failures = 0;
    loop {
        let end = session(client, &mut symbols, events, up).await;
        if up.send_replace(false) {
            failures = 0; // 한 번이라도 연결됐으면 처음 간격부터 다시 시작한다
        }
        let wait = match end {
            End::Stop => return Ok(()),
            End::Revoked(token) => {
                client.reject(&token).await?;
                Duration::ZERO
            }
            End::Failed(e @ (ProviderError::Unauthorized | ProviderError::Forbidden)) => {
                return Err(e)
            }
            End::Failed(ProviderError::RateLimited {
                retry_after: Some(wait),
            }) => wait,
            End::Failed(_) => backoff(failures),
        };
        failures += 1;
        sleep(wait).await;
    }
}

/// 1, 2, 4초… 최대 60초에 최대 25%의 무작위 지연을 더한다.
fn backoff(failures: u32) -> Duration {
    let base = Duration::from_secs(1 << failures.min(6)).min(MAX_BACKOFF);
    let random = RandomState::new().build_hasher().finish() % 256;
    base + base * random as u32 / 1024
}

/// 연결 하나를 끝까지 처리한다.
async fn session(
    client: &TossClient,
    symbols: &mut watch::Receiver<Vec<Symbol>>,
    events: &mpsc::Sender<ProviderEvent>,
    up: &watch::Sender<bool>,
) -> End {
    match session_inner(client, symbols, events, up).await {
        Ok(end) | Err(end) => end,
    }
}

async fn session_inner(
    client: &TossClient,
    symbols: &mut watch::Receiver<Vec<Symbol>>,
    events: &mpsc::Sender<ProviderEvent>,
    up: &watch::Sender<bool>,
) -> Result<End, End> {
    let network = |_| End::Failed(ProviderError::Network);
    let token = client.token().await?;
    let mut request = client
        .stream_url()
        .into_client_request()
        .map_err(|_| End::Failed(ProviderError::InvalidResponse))?;
    let bearer = token
        .bearer()
        .parse()
        .map_err(|_| End::Failed(ProviderError::InvalidResponse))?;
    request.headers_mut().insert(AUTHORIZATION, bearer);
    let connecting = tokio_tungstenite::connect_async(request);
    let mut socket = match timeout(CONNECT_TIMEOUT, connecting).await {
        Ok(Ok((socket, _))) => socket,
        Ok(Err(WsError::Http(response))) => {
            return Err(match response.status().as_u16() {
                401 => End::Revoked(token),
                403 => End::Failed(ProviderError::Forbidden),
                _ => End::Failed(ProviderError::Network),
            })
        }
        _ => return Err(End::Failed(ProviderError::Network)),
    };

    // 거절된 종목은 다시 선언해도 거절되므로 이 연결 동안 뺀다.
    let mut refused: HashSet<Symbol> = HashSet::new();
    let mut wanted = symbols.borrow_and_update().clone();
    socket
        .send(Message::text(declaration(&wanted)))
        .await
        .map_err(network)?;

    let mut keepalive = interval_at(Instant::now() + KEEPALIVE, KEEPALIVE);
    let mut last_heard = Instant::now();
    loop {
        tokio::select! {
            changed = symbols.changed() => {
                if changed.is_err() {
                    return Ok(End::Stop);
                }
                wanted = symbols.borrow_and_update().clone();
                wanted.retain(|s| !refused.contains(s));
                socket.send(Message::text(declaration(&wanted))).await.map_err(network)?;
            }
            _ = keepalive.tick() => {
                socket.send(Message::text("PING")).await.map_err(network)?;
                snapshot(client, &wanted, events).await?;
            }
            () = tokio::time::sleep_until(last_heard + SILENCE_LIMIT) => {
                return Err(End::Failed(ProviderError::Network));
            }
            frame = socket.next() => {
                let text = match frame {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_)) | Err(_)) | None => {
                        return Err(End::Failed(ProviderError::Network));
                    }
                    Some(Ok(_)) => {
                        last_heard = Instant::now();
                        continue;
                    }
                };
                last_heard = Instant::now();
                match serde_json::from_str(&text) {
                    Ok(Incoming::Subscriptions { rejected }) => {
                        let bad: Vec<Symbol> = wanted
                            .iter()
                            .filter(|s| rejected.iter().any(|r| mentions(r, s)))
                            .cloned()
                            .collect();
                        wanted.retain(|s| !bad.contains(s));
                        for symbol in bad {
                            refused.insert(symbol.clone());
                            emit(events, ProviderEvent::Rejected(symbol)).await?;
                        }
                        snapshot(client, &wanted, events).await?;
                        up.send_if_modified(|up| !std::mem::replace(up, true));
                    }
                    Ok(Incoming::Message { topic, data }) => {
                        if let Some(quote) = trade(&topic, data) {
                            emit(events, ProviderEvent::Quote(quote)).await?;
                        }
                    }
                    Ok(Incoming::Error { error }) => {
                        return Err(match error.code.as_str() {
                            "auth-revoked" => End::Revoked(token),
                            _ => End::Failed(ProviderError::Network),
                        });
                    }
                    // 모르는 프레임은 무시한다. 명세가 늘어나도 끊기지 않게 한다.
                    Ok(Incoming::Pong | Incoming::Unknown) | Err(_) => {}
                }
            }
        }
    }
}

/// 전체 구독 목록. 보낼 때마다 기존 구독을 통째로 대신한다. 체결만 구독한다.
fn declaration(symbols: &[Symbol]) -> String {
    let mut items = vec![serde_json::json!({ "id": "stockpet" })];
    for (market, kind) in [(Market::Kr, "trade:kr"), (Market::Us, "trade:us")] {
        let codes: Vec<&str> = symbols
            .iter()
            .filter(|s| s.market == market)
            .map(|s| s.code.as_str())
            .collect();
        if !codes.is_empty() {
            items.push(serde_json::json!({ "type": kind, "codes": codes }));
        }
    }
    serde_json::Value::Array(items).to_string()
}

/// 거절 항목에 이 종목이 들어 있는지. 항목의 필드 이름에 기대지 않고 값만 비교한다.
fn mentions(rejected: &serde_json::Value, symbol: &Symbol) -> bool {
    match rejected {
        serde_json::Value::String(text) => text.rsplit(':').next() == Some(symbol.code.as_str()),
        serde_json::Value::Object(map) => map.values().any(|v| mentions(v, symbol)),
        serde_json::Value::Array(list) => list.iter().any(|v| mentions(v, symbol)),
        _ => false,
    }
}

fn trade(topic: &str, data: serde_json::Value) -> Option<Quote> {
    let mut parts = topic.splitn(3, ':');
    let market = match (parts.next()?, parts.next()?) {
        ("trade", "kr") => Market::Kr,
        ("trade", "us") => Market::Us,
        _ => return None,
    };
    let code = parts.next()?.to_string();
    let trade: Trade = serde_json::from_value(data).ok()?;
    Some(Quote {
        symbol: Symbol { market, code },
        price: trade.price,
        currency: trade.currency,
        at: trade.timestamp,
    })
}

/// REST 현재가로 보정한다. 호출 한도에 걸리거나 없는 종목이면 이번 보정만 건너뛴다.
async fn snapshot(
    client: &TossClient,
    symbols: &[Symbol],
    events: &mpsc::Sender<ProviderEvent>,
) -> Result<(), End> {
    let quotes = match client.prices(symbols).await {
        Ok(quotes) => quotes,
        Err(ProviderError::RateLimited { .. } | ProviderError::UnknownSymbol) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for quote in quotes {
        emit(events, ProviderEvent::Quote(quote)).await?;
    }
    Ok(())
}

async fn emit(events: &mpsc::Sender<ProviderEvent>, event: ProviderEvent) -> Result<(), End> {
    events.send(event).await.map_err(|_| End::Stop)
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{Reply, RestServer, StreamServer};
    use super::*;

    fn symbol(market: Market, code: &str) -> Symbol {
        Symbol {
            market,
            code: code.into(),
        }
    }

    const PRICE: &str = r#"{"result":[{"symbol":"AAPL","timestamp":"2026-06-18T23:00:00+09:00","lastPrice":"240","currency":"USD"}]}"#;
    const ACK: &str = r#"{"type":"subscriptions","id":"stockpet","subscribed":["trade:us:AAPL"],"rejected":[{"type":"trade:us","code":"stock-not-found","symbol":"NOPE"}]}"#;
    const TRADE: &str = r#"{"type":"message","topic":"trade:us:AAPL","data":{"price":"243.26","volume":"8","timestamp":"2026-06-18T23:30:00.000+09:00","currency":"USD"}}"#;
    const REVOKED: &str = r#"{"type":"error","error":{"code":"auth-revoked","message":"x"}}"#;

    async fn rest() -> RestServer {
        RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => Reply::token(issued),
            _ => Reply::ok(PRICE),
        })
        .await
    }

    #[test]
    fn declares_trades_only() {
        let text = declaration(&[symbol(Market::Kr, "005930"), symbol(Market::Us, "AAPL")]);
        assert_eq!(
            text,
            r#"[{"id":"stockpet"},{"codes":["005930"],"type":"trade:kr"},{"codes":["AAPL"],"type":"trade:us"}]"#
        );
    }

    #[test]
    fn backoff_grows_to_limit() {
        for (failures, secs) in [(0, 1), (1, 2), (2, 4), (6, 60), (99, 60)] {
            let wait = backoff(failures);
            assert!(wait >= Duration::from_secs(secs));
            assert!(wait <= Duration::from_secs(secs) * 5 / 4);
        }
    }

    /// 거절된 종목 알림, REST 보정, 체결, 토큰 취소 뒤 재발급과 재연결까지 확인한다.
    #[tokio::test]
    async fn streams_and_recovers_from_revoked_token() {
        let rest = rest().await;
        // 첫 연결은 체결 하나 뒤에 토큰을 취소하고, 두 번째 연결은 끊지 않는다.
        let stream = StreamServer::start(vec![vec![ACK, TRADE, REVOKED], vec![ACK, TRADE]]).await;
        let client = TossClient::for_test(rest.url(), stream.url());
        let wanted = vec![symbol(Market::Us, "AAPL"), symbol(Market::Us, "NOPE")];
        let (_symbols, rx) = watch::channel(wanted);
        let (tx, mut events) = mpsc::channel(64);
        let cancel = CancellationToken::new();
        let check = async {
            let (mut prices, mut rejected, mut states) = (Vec::new(), Vec::new(), Vec::new());
            while prices.len() < 4 {
                match events.recv().await {
                    Some(ProviderEvent::Quote(q)) => prices.push(q.price.to_string()),
                    Some(ProviderEvent::Rejected(s)) => rejected.push(s.code),
                    Some(ProviderEvent::State(s)) => states.push(s),
                    None => break,
                }
            }
            cancel.cancel();
            assert_eq!(prices, ["240", "243.26", "240", "243.26"]);
            assert_eq!(rejected, ["NOPE", "NOPE"]);
            assert!(!states.contains(&ConnectionState::Reconnecting));
        };
        let all = async { tokio::join!(run(&client, rx, tx, cancel.clone()), check) };
        let (result, ()) = timeout(Duration::from_secs(10), all).await.unwrap();
        assert!(result.is_ok());
        assert_eq!(rest.issued(), 2);
        assert_eq!(stream.auths(), ["Bearer token-1", "Bearer token-2"]);
    }

    /// 끊겼다가 다시 연결되면 조작 없이 이어진다.
    #[tokio::test]
    async fn reconnects_after_drop() {
        let rest = rest().await;
        let shutdown = r#"{"type":"error","error":{"code":"server-shutdown","message":"x"}}"#;
        let stream = StreamServer::start(vec![vec![ACK, shutdown], vec![ACK, TRADE]]).await;
        let client = TossClient::for_test(rest.url(), stream.url());
        let (_symbols, rx) = watch::channel(vec![symbol(Market::Us, "AAPL")]);
        let (tx, mut events) = mpsc::channel(64);
        let cancel = CancellationToken::new();
        let check = async {
            while let Some(event) = events.recv().await {
                if matches!(event, ProviderEvent::Quote(q) if q.price.to_string() == "243.26") {
                    break;
                }
            }
            cancel.cancel();
        };
        let all = async { tokio::join!(run(&client, rx, tx, cancel.clone()), check) };
        timeout(Duration::from_secs(10), all)
            .await
            .unwrap()
            .0
            .unwrap();
        assert_eq!(rest.issued(), 1, "토큰은 그대로 쓴다");
    }

    #[tokio::test]
    async fn blocked_ip_stops_and_asks_for_action() {
        let rest = RestServer::start(|_, _| Reply::status(403)).await;
        let client = TossClient::for_test(rest.url(), String::new());
        let (_symbols, rx) = watch::channel(vec![symbol(Market::Us, "AAPL")]);
        let (tx, mut events) = mpsc::channel(64);
        let result = run(&client, rx, tx, CancellationToken::new()).await;
        assert!(matches!(result, Err(ProviderError::Forbidden)));
        assert!(matches!(
            events.recv().await,
            Some(ProviderEvent::State(ConnectionState::ActionRequired))
        ));
        assert_eq!(rest.paths().len(), 1, "403은 다시 시도하지 않는다");
    }

    #[tokio::test(start_paused = true)]
    async fn long_outage_is_reported_once() {
        let (up_tx, up_rx) = watch::channel(false);
        let (tx, mut events) = mpsc::channel(8);
        let check = async {
            let mut states = Vec::new();
            sleep(Duration::from_secs(3)).await;
            up_tx.send_replace(true);
            sleep(Duration::from_secs(1)).await;
            up_tx.send_replace(false);
            sleep(Duration::from_secs(30)).await;
            up_tx.send_replace(true);
            sleep(Duration::from_secs(1)).await;
            while let Ok(ProviderEvent::State(s)) = events.try_recv() {
                states.push(s);
            }
            states
        };
        let states = tokio::select! {
            () = report_state(up_rx, &tx) => unreachable!(),
            states = check => states,
        };
        use ConnectionState::{Live, Reconnecting};
        assert_eq!(states, [Live, Reconnecting, Live]);
    }
}
