//! 토스 REST 호출과 토큰 관리 (설계서 9.1, 9.3, 10장).
//!
//! 키로 주문까지 가능할 수 있으므로 요청은 조회용 [`Endpoint`]로만 만든다. 임의의 주소를
//! 받는 함수는 두지 않고 HTTP 클라이언트도 밖에 내놓지 않는다. 오류에는 응답 본문을 담지
//! 않으며, 키와 토큰은 `Debug` 출력에서 가린다.

use crate::ProviderError;
use chrono::{DateTime, Utc};
use reqwest::{header, redirect, Method, StatusCode};
use rust_decimal::Decimal;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;
use stockpet_core::quote::{Market, Quote, Symbol};
use tokio::sync::Mutex;
use tokio::time::Instant;

const REST_HOST: &str = "https://openapi.tossinvest.com";
const STREAM_URL: &str = "wss://openapi-ws.tossinvest.com/ws/v1";
const TIMEOUT: Duration = Duration::from_secs(10);
/// 만료 직전의 토큰을 쓰지 않도록 두는 여유.
const EXPIRY_MARGIN: Duration = Duration::from_secs(300);
/// 이 시간 안에 토큰이 [`MAX_REJECTIONS`]번 거절되면 멈춘다.
const REJECTION_WINDOW: Duration = Duration::from_secs(300);
const MAX_REJECTIONS: usize = 3;

/// 발급받은 키. 화면이나 로그에 값이 나오지 않는다.
#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub client_id: String,
    pub client_secret: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(***)")
    }
}

/// 액세스 토큰. 메모리에만 둔다.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Token(String);

impl Token {
    pub(super) fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(***)")
    }
}

/// 이 앱이 부를 수 있는 토스 REST 주소의 전부.
#[derive(Clone, Copy, Debug)]
pub(super) enum Endpoint {
    Token,
    Prices,
    Stocks,
    Candles,
    Calendar(Market),
}

impl Endpoint {
    #[cfg(test)]
    const ALL: [Endpoint; 6] = [
        Endpoint::Token,
        Endpoint::Prices,
        Endpoint::Stocks,
        Endpoint::Candles,
        Endpoint::Calendar(Market::Kr),
        Endpoint::Calendar(Market::Us),
    ];

    fn method(self) -> Method {
        match self {
            Endpoint::Token => Method::POST,
            _ => Method::GET,
        }
    }

    fn path(self) -> &'static str {
        match self {
            Endpoint::Token => "/oauth2/token",
            Endpoint::Prices => "/api/v1/prices",
            Endpoint::Stocks => "/api/v1/stocks",
            Endpoint::Candles => "/api/v1/candles",
            Endpoint::Calendar(Market::Kr) => "/api/v1/market-calendar/KR",
            Endpoint::Calendar(Market::Us) => "/api/v1/market-calendar/US",
        }
    }
}

#[derive(Default)]
struct TokenState {
    current: Option<(Token, Instant)>,
    /// 최근에 토큰이 거절된 시각들.
    rejections: VecDeque<Instant>,
}

pub struct TossClient {
    http: reqwest::Client,
    credentials: Credentials,
    rest_host: String,
    stream_url: String,
    /// 발급하는 동안 잠가 두므로, 동시에 만료돼도 한 번만 새로 받는다.
    token: Mutex<TokenState>,
}

impl fmt::Debug for TossClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TossClient(***)")
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    result: T,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Price {
    symbol: String,
    timestamp: Option<DateTime<Utc>>,
    last_price: Decimal,
    currency: String,
}

#[derive(Deserialize)]
struct Stock {
    symbol: String,
    name: String,
}

impl TossClient {
    pub fn new(credentials: Credentials) -> Result<Self, ProviderError> {
        Self::build(credentials, REST_HOST.into(), STREAM_URL.into(), true)
    }

    /// 가짜 서버로 연결하는 시험용 클라이언트.
    #[cfg(test)]
    pub(super) fn for_test(rest_host: String, stream_url: String) -> Self {
        let credentials = Credentials {
            client_id: "fake-client-id".into(),
            client_secret: "fake-client-secret".into(),
        };
        Self::build(credentials, rest_host, stream_url, false).unwrap()
    }

    fn build(
        credentials: Credentials,
        rest_host: String,
        stream_url: String,
        https_only: bool,
    ) -> Result<Self, ProviderError> {
        let http = reqwest::Client::builder()
            .redirect(redirect::Policy::none())
            .https_only(https_only)
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| ProviderError::Network)?;
        Ok(Self {
            http,
            credentials,
            rest_host,
            stream_url,
            token: Mutex::default(),
        })
    }

    pub(super) fn stream_url(&self) -> &str {
        &self.stream_url
    }

    /// 키가 유효하고 이 PC의 IP가 허용됐는지 확인한다.
    pub async fn check(&self) -> Result<(), ProviderError> {
        self.get::<serde::de::IgnoredAny>(Endpoint::Calendar(Market::Kr), &[])
            .await
            .map(|_| ())
    }

    /// 유효한 토큰을 돌려준다. 없거나 곧 만료되면 새로 받는다.
    pub(super) async fn token(&self) -> Result<Token, ProviderError> {
        let mut state = self.token.lock().await;
        if let Some((token, expires)) = &state.current {
            if Instant::now() < *expires {
                return Ok(token.clone());
            }
        }
        self.issue(&mut state).await
    }

    /// 서버가 거절한 토큰을 버린다. 다른 곳에서 이미 새로 받았으면 아무것도 하지 않는다.
    /// 거절이 짧은 시간에 반복되면 `Unauthorized`로 멈춘다.
    pub(super) async fn reject(&self, bad: &Token) -> Result<(), ProviderError> {
        let mut state = self.token.lock().await;
        if state.current.as_ref().is_none_or(|(t, _)| t != bad) {
            return Ok(());
        }
        state.current = None;
        let now = Instant::now();
        state.rejections.push_back(now);
        state
            .rejections
            .retain(|t| now.duration_since(*t) < REJECTION_WINDOW);
        if state.rejections.len() >= MAX_REJECTIONS {
            state.rejections.clear();
            return Err(ProviderError::Unauthorized);
        }
        Ok(())
    }

    async fn issue(&self, state: &mut TokenState) -> Result<Token, ProviderError> {
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", self.credentials.client_id.as_str()),
            ("client_secret", self.credentials.client_secret.as_str()),
        ];
        let response = self
            .request(Endpoint::Token)
            .form(&form)
            .send()
            .await
            .map_err(|_| ProviderError::Network)?;
        // 잘못된 키는 OAuth2 형식에 따라 400이나 401로 온다.
        if response.status() == StatusCode::BAD_REQUEST {
            return Err(ProviderError::Unauthorized);
        }
        let body: TokenResponse = read(response).await?;
        let lifetime = Duration::from_secs(body.expires_in);
        let usable = lifetime.saturating_sub(EXPIRY_MARGIN).max(lifetime / 2);
        let token = Token(body.access_token);
        state.current = Some((token.clone(), Instant::now() + usable));
        Ok(token)
    }

    fn request(&self, endpoint: Endpoint) -> reqwest::RequestBuilder {
        let url = format!("{}{}", self.rest_host, endpoint.path());
        self.http.request(endpoint.method(), url)
    }

    /// 조회한다. 토큰이 거절되면 새로 받아 다시 시도하고, 반복되면 [`Self::reject`]가 멈춘다.
    pub(super) async fn get<T: DeserializeOwned>(
        &self,
        endpoint: Endpoint,
        query: &[(&str, &str)],
    ) -> Result<T, ProviderError> {
        loop {
            let token = self.token().await?;
            let response = self
                .request(endpoint)
                .query(query)
                .header(header::AUTHORIZATION, token.bearer())
                .send()
                .await
                .map_err(|_| ProviderError::Network)?;
            if response.status() == StatusCode::UNAUTHORIZED {
                self.reject(&token).await?;
                continue;
            }
            return read::<Envelope<T>>(response).await.map(|e| e.result);
        }
    }

    /// 현재가를 조회한다. 응답에 없는 종목은 결과에서 빠진다.
    pub(super) async fn prices(&self, symbols: &[Symbol]) -> Result<Vec<Quote>, ProviderError> {
        if symbols.is_empty() {
            return Ok(Vec::new());
        }
        let codes: Vec<&str> = symbols.iter().map(|s| s.code.as_str()).collect();
        let prices: Vec<Price> = self
            .get(Endpoint::Prices, &[("symbols", &codes.join(","))])
            .await?;
        Ok(prices
            .into_iter()
            .filter_map(|p| {
                Some(Quote {
                    symbol: symbols.iter().find(|s| s.code == p.symbol)?.clone(),
                    price: p.last_price,
                    currency: p.currency,
                    // 오늘 체결이 없으면 시각이 없다. 조회한 시각으로 대신한다.
                    at: p.timestamp.unwrap_or_else(Utc::now),
                })
            })
            .collect())
    }

    /// 종목 하나의 현재가. 설정 화면의 "현재가로 채우기"가 쓴다.
    pub async fn price(&self, symbol: &Symbol) -> Result<Quote, ProviderError> {
        let quotes = self.prices(std::slice::from_ref(symbol)).await?;
        quotes
            .into_iter()
            .next()
            .ok_or(ProviderError::UnknownSymbol)
    }

    pub(super) async fn stock_name(
        &self,
        symbol: &Symbol,
    ) -> Result<Option<String>, ProviderError> {
        let stocks: Vec<Stock> = self
            .get(Endpoint::Stocks, &[("symbols", &symbol.code)])
            .await?;
        Ok(stocks
            .into_iter()
            .find(|s| s.symbol == symbol.code)
            .map(|s| s.name))
    }
}

/// 상태 코드를 [`ProviderError`]로 바꾸고 본문을 읽는다. 오류 본문은 읽지 않는다.
async fn read<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, ProviderError> {
    let status = response.status();
    match status {
        s if s.is_success() => response.json().await.map_err(|e| {
            if e.is_decode() {
                ProviderError::InvalidResponse
            } else {
                ProviderError::Network
            }
        }),
        StatusCode::UNAUTHORIZED => Err(ProviderError::Unauthorized),
        StatusCode::FORBIDDEN => Err(ProviderError::Forbidden),
        StatusCode::NOT_FOUND => Err(ProviderError::UnknownSymbol),
        StatusCode::TOO_MANY_REQUESTS => Err(ProviderError::RateLimited {
            retry_after: response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.parse().ok())
                .map(Duration::from_secs),
        }),
        s if s.is_server_error() => Err(ProviderError::Network),
        _ => Err(ProviderError::InvalidResponse),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{Reply, RestServer};
    use super::*;

    fn samsung() -> Symbol {
        Symbol {
            market: Market::Kr,
            code: "005930".into(),
        }
    }

    const PRICE: &str = r#"{"result":[{"symbol":"005930","timestamp":"2026-03-25T09:30:00.123+09:00","lastPrice":"72000","currency":"KRW"}]}"#;

    /// 10장: 조회와 토큰 발급 외의 주소가 없어야 한다.
    #[test]
    fn endpoints_are_read_only() {
        for endpoint in Endpoint::ALL {
            let path = endpoint.path();
            assert!(!path.contains("order") && !path.contains("buying") && !path.contains("sell"));
            let is_token = matches!(endpoint, Endpoint::Token);
            assert_eq!(endpoint.method() == Method::GET, !is_token, "{path}");
        }
    }

    #[test]
    fn secrets_are_hidden_in_debug_output() {
        let client = TossClient::for_test("http://x".into(), "ws://x".into());
        let token = Token("fake-token".into());
        let text = format!("{client:?} {:?} {token:?}", client.credentials);
        assert!(!text.contains("fake"), "{text}");
    }

    #[tokio::test]
    async fn concurrent_expiry_issues_one_token() {
        // 첫 토큰은 모두 거절하고 두 번째 토큰부터 받아 준다.
        let server = RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => Reply::token(issued),
            _ if request.auth == "Bearer token-1" => Reply::status(401),
            _ => Reply::ok(PRICE),
        })
        .await;
        let client = TossClient::for_test(server.url(), String::new());
        client.token().await.unwrap();
        let symbols = [samsung()];
        let (a, b, c) = tokio::join!(
            client.prices(&symbols),
            client.prices(&symbols),
            client.prices(&symbols)
        );
        for quotes in [a, b, c] {
            assert_eq!(quotes.unwrap()[0].price, Decimal::from(72_000));
        }
        assert_eq!(server.issued(), 2);
    }

    #[tokio::test]
    async fn repeated_rejection_stops() {
        let server = RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => Reply::token(issued),
            _ => Reply::status(401),
        })
        .await;
        let client = TossClient::for_test(server.url(), String::new());
        let result = client.prices(&[samsung()]).await;
        assert!(matches!(result, Err(ProviderError::Unauthorized)));
        assert_eq!(server.issued(), 3);
    }

    #[tokio::test]
    async fn statuses_become_errors_and_redirects_are_not_followed() {
        let server = RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => Reply::token(issued),
            "/api/v1/prices" => Reply::status(429).header("Retry-After", "7"),
            "/api/v1/stocks" => Reply::status(404),
            "/api/v1/market-calendar/KR" => Reply::status(403),
            "/api/v1/market-calendar/US" => Reply::status(302).header("Location", "/moved"),
            _ => Reply::status(503),
        })
        .await;
        let client = TossClient::for_test(server.url(), String::new());
        assert!(matches!(
            client.prices(&[samsung()]).await,
            Err(ProviderError::RateLimited { retry_after: Some(d) }) if d.as_secs() == 7
        ));
        assert!(matches!(
            client.stock_name(&samsung()).await,
            Err(ProviderError::UnknownSymbol)
        ));
        assert!(matches!(
            client.check().await,
            Err(ProviderError::Forbidden)
        ));
        let us: Result<serde_json::Value, _> =
            client.get(Endpoint::Calendar(Market::Us), &[]).await;
        assert!(matches!(us, Err(ProviderError::InvalidResponse)));
        assert!(!server.paths().iter().any(|p| p == "/moved"));
        let candles: Result<serde_json::Value, _> = client.get(Endpoint::Candles, &[]).await;
        assert!(matches!(candles, Err(ProviderError::Network)));
    }
}
