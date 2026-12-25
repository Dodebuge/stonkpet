//! KB REST 호출 (설계서 9.2, 9.3, 10장).
//!
//! 요청은 조회용 [`Endpoint`]로만 만든다. KB는 조회도 모두 POST이고, 업무 오류를 HTTP 200에
//! 담아 보내므로 응답의 `dataHeader`까지 확인한다. 값은 자릿수를 맞춘 문자열로 온다
//! (`"0000000360050.00"`, 앞뒤 공백). 오류에는 응답 본문을 담지 않는다.

use crate::token::{Issued, Token, TokenStore};
use crate::ProviderError;
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeDelta, Utc};
use reqwest::{header, redirect, StatusCode};
use rust_decimal::Decimal;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use stockpet_core::quote::{AverageCost, DailyClose, Market, Quote, Symbol};

const HOST: &str = "https://developer.kbsec.com:32484";
const TIMEOUT: Duration = Duration::from_secs(10);
/// 업무 오류 코드 "조회할 자료가 없습니다".
const NO_DATA: &str = "1861";
/// 미국 거래소 코드(`krx_cd`). 종목이 어디에 있는지 알려 주는 조회가 없어 차례로 찾는다.
const US_EXCHANGES: [&str; 3] = ["NAS", "NYS", "AMX"];
/// 해외 잔고를 이어서 조회하는 최대 횟수.
const MAX_PAGES: usize = 20;

/// 발급받은 키. 계좌는 키에 묶여 있어 따로 고르지 않는다.
#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub app_key: String,
    pub app_secret: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(***)")
    }
}

/// 이 앱이 부를 수 있는 KB REST 주소의 전부.
#[derive(Clone, Copy, Debug)]
enum Endpoint {
    Token,
    /// 주식현재가. 종목명과 시장 구분도 함께 온다.
    Price,
    /// 통합차트. 일봉만 쓴다.
    Candles,
    /// 잔고현황 조회(체결기준).
    Holdings,
    /// 해외주식 현재가. 최대 15분 지연된 값이다.
    UsPrice,
    /// 해외주식 차트. 일봉만 쓴다. 종목명도 함께 온다.
    UsCandles,
    /// 해외주식 잔고평가조회.
    UsHoldings,
}

impl Endpoint {
    #[cfg(test)]
    const ALL: [Endpoint; 7] = [
        Endpoint::Token,
        Endpoint::Price,
        Endpoint::Candles,
        Endpoint::Holdings,
        Endpoint::UsPrice,
        Endpoint::UsCandles,
        Endpoint::UsHoldings,
    ];

    fn path(self) -> &'static str {
        match self {
            Endpoint::Token => "/oauth2/token",
            Endpoint::Price => "/api/v1/ivu10140",
            Endpoint::Candles => "/api/v1/ivs11560",
            Endpoint::Holdings => "/api/v1/ssqm2952",
            Endpoint::UsPrice => "/api/v1/gss10030",
            Endpoint::UsCandles => "/api/v1/gsc10060",
            Endpoint::UsHoldings => "/api/v1/spqm2226",
        }
    }
}

/// 시세를 볼 거래소 (`excg_clsf`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Exchange {
    /// KRX와 NXT 통합.
    All,
    Krx,
}

pub struct KbClient {
    http: reqwest::Client,
    credentials: Credentials,
    host: String,
    token: TokenStore,
    /// 찾아낸 미국 종목의 거래소.
    us_exchanges: Mutex<HashMap<String, &'static str>>,
}

impl fmt::Debug for KbClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KbClient(***)")
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ReplyHeader {
    result_code: String,
    /// `A`는 성공, `B`는 실패.
    process_flag: String,
    process_code: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Reply {
    data_header: ReplyHeader,
    data_body: Value,
}

#[derive(Deserialize)]
struct TokenBody {
    access_token: String,
    expires_in: u64,
}

#[derive(Deserialize)]
struct PriceBody {
    is_nm: String,
    now_prc: String,
    #[serde(default)]
    mkt_clsf_nm: String,
    #[serde(default)]
    indx_nm: String,
}

/// 다른 거래소의 종목이면 값이 비어 올 수 있다.
#[derive(Default, Deserialize)]
#[serde(default)]
struct UsPriceBody {
    now_prc_p4: String,
    /// 이 가격의 한국 시각. `20260622`, `15270000`(1/100초까지).
    kor_dt: String,
    kor_tm: String,
}

/// 국내와 해외 일봉은 가격 필드 이름만 다르다.
#[derive(Deserialize)]
struct CandlesBody {
    out2: Vec<Candle>,
    #[serde(default)]
    hngl_is_nm: String,
    #[serde(default)]
    eng_is_nm: String,
}

#[derive(Deserialize)]
struct Candle {
    dt: String,
    #[serde(rename = "hgh_prc_p2", alias = "hgh_prc_p4")]
    high: String,
    #[serde(rename = "lw_prc_p2", alias = "lw_prc_p4")]
    low: String,
    #[serde(rename = "cls_prc_p2", alias = "cls_prc_p4")]
    close: String,
    vlm: String,
}

#[derive(Deserialize)]
struct HoldingsBody {
    tl_data_cnt: String,
    #[serde(rename = "Record1")]
    records: Vec<Holding>,
}

#[derive(Deserialize)]
struct Holding {
    is_cd: String,
    /// 국내 종목은 비어 있다.
    crncy_cd: String,
    /// 정산수량. 체결됐지만 결제되지 않은 매매까지 반영한 수량이다.
    ec_q: String,
    /// 소수점으로 보유한 정산수량.
    ec_q_p6: String,
    byng_avr_prc: String,
}

#[derive(Deserialize)]
struct UsHoldingsBody {
    /// 비어 있으면 마지막 쪽이다.
    #[serde(default)]
    nxt_key: String,
    #[serde(rename = "Record2")]
    records: Vec<UsHolding>,
}

#[derive(Deserialize)]
struct UsHolding {
    is_cd: String,
    frgn_hld_q_p6: String,
    byng_avr_prc_p4: String,
}

/// 요청이 실패한 이유.
#[derive(Debug, PartialEq)]
enum Failure {
    /// 토큰을 새로 받아야 한다.
    Token,
    /// 접속은 됐지만 조회 조건이나 계좌 때문에 처리하지 못했다. KB의 업무 오류 코드.
    Business(String),
    Unauthorized,
    Forbidden,
    RateLimited,
    Network,
    Invalid,
}

impl From<Failure> for ProviderError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Token | Failure::Unauthorized => ProviderError::Unauthorized,
            Failure::Forbidden => ProviderError::Forbidden,
            Failure::RateLimited => ProviderError::RateLimited { retry_after: None },
            Failure::Network => ProviderError::Network,
            Failure::Business(_) | Failure::Invalid => ProviderError::InvalidResponse,
        }
    }
}

impl KbClient {
    pub fn new(credentials: Credentials) -> Result<Self, ProviderError> {
        Self::build(credentials, HOST.into(), true)
    }

    /// 가짜 서버로 연결하는 시험용 클라이언트.
    #[cfg(test)]
    pub(super) fn for_test(host: String) -> Self {
        let credentials = Credentials {
            app_key: "fake-app-key".into(),
            app_secret: "fake-app-secret".into(),
        };
        Self::build(credentials, host, false).unwrap()
    }

    fn build(
        credentials: Credentials,
        host: String,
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
            host,
            token: TokenStore::default(),
            us_exchanges: Mutex::default(),
        })
    }

    /// 키로 시세를 조회할 수 있는지 확인한다.
    pub async fn check(&self) -> Result<(), ProviderError> {
        let samsung = Symbol {
            market: Market::Kr,
            code: "005930".into(),
        };
        self.price(&samsung).await.map(|_| ())
    }

    /// 정규 거래소의 현재가. 설정 화면의 "현재가로 채우기"가 쓴다.
    pub async fn price(&self, symbol: &Symbol) -> Result<Quote, ProviderError> {
        self.quote(symbol, Exchange::Krx).await
    }

    pub(super) async fn quote(
        &self,
        symbol: &Symbol,
        exchange: Exchange,
    ) -> Result<Quote, ProviderError> {
        if symbol.market == Market::Us {
            return Ok(self.us_quote(symbol).await?.1);
        }
        let price = number(&self.price_body(symbol, exchange).await?.now_prc)?;
        if price <= Decimal::ZERO {
            return Err(ProviderError::UnknownSymbol);
        }
        Ok(Quote {
            symbol: symbol.clone(),
            price,
            currency: symbol.market.currency().into(),
            // 체결 시각은 오지 않는다. 조회한 시각으로 대신한다.
            at: Utc::now(),
        })
    }

    /// 미국 종목의 거래소와 현재가.
    async fn us_quote(&self, symbol: &Symbol) -> Result<(&'static str, Quote), ProviderError> {
        let known = self.us_exchanges().get(&symbol.code).copied();
        let candidates = US_EXCHANGES.into_iter();
        for exchange in candidates.filter(|x| known.is_none_or(|k| k == *x)) {
            let query = json!({ "krx_cd": exchange, "is_cd": symbol.code });
            let body: UsPriceBody = match self.query(Endpoint::UsPrice, query).await {
                Err(Failure::Business(_)) => continue, // 이 거래소에 없는 종목
                result => result?,
            };
            let price = number(&body.now_prc_p4)?;
            if price <= Decimal::ZERO {
                continue;
            }
            self.us_exchanges().insert(symbol.code.clone(), exchange);
            let quote = Quote {
                symbol: symbol.clone(),
                price,
                currency: symbol.market.currency().into(),
                at: korean_time(&body.kor_dt, &body.kor_tm).unwrap_or_else(Utc::now),
            };
            return Ok((exchange, quote));
        }
        Err(ProviderError::UnknownSymbol)
    }

    fn us_exchanges(&self) -> std::sync::MutexGuard<'_, HashMap<String, &'static str>> {
        let lock = self.us_exchanges.lock();
        lock.unwrap_or_else(PoisonError::into_inner)
    }

    async fn us_candles(
        &self,
        symbol: &Symbol,
        until: NaiveDate,
        count: usize,
    ) -> Result<CandlesBody, ProviderError> {
        let (exchange, _) = self.us_quote(symbol).await?;
        let query = json!({
            "krx_cd": exchange,
            "is_cd": symbol.code,
            "chrt_clsf": "3", // 일봉
            "bndl": "",
            "mdfy_stk_prc_use_f": "1", // 수정주가
            "rcrd_c": count.to_string(),
            "srch_strt_dy": until.format("%Y%m%d").to_string(), // 이 날부터 과거로
            "clsf": "1",
        });
        Ok(self.query(Endpoint::UsCandles, query).await?)
    }

    pub(super) async fn name(&self, symbol: &Symbol) -> Result<Option<String>, ProviderError> {
        if symbol.market == Market::Us {
            let today = Utc::now().date_naive();
            let body = self.us_candles(symbol, today, 1).await?;
            let names = [body.hngl_is_nm, body.eng_is_nm];
            let mut names = names.iter().map(|name| name.trim());
            return Ok(names.find(|name| !name.is_empty()).map(Into::into));
        }
        let body = self.price_body(symbol, Exchange::Krx).await?;
        let name = body.is_nm.trim();
        Ok((!name.is_empty()).then(|| name.into()))
    }

    async fn price_body(
        &self,
        symbol: &Symbol,
        exchange: Exchange,
    ) -> Result<PriceBody, ProviderError> {
        let excg_clsf = match exchange {
            Exchange::All => "0",
            Exchange::Krx => "1",
        };
        let query = json!({ "excg_clsf": excg_clsf, "shrt_cd": symbol.code });
        match self.query(Endpoint::Price, query).await {
            // 바뀌는 조건이 종목 코드뿐이므로 코드가 잘못된 것으로 본다.
            Err(Failure::Business(_)) => Err(ProviderError::UnknownSymbol),
            result => Ok(result?),
        }
    }

    /// `today`(현지 날짜)까지의 일봉 종가를 최신순으로 돌려준다. 거래가 없던 날은 뺀다.
    pub(super) async fn closes(
        &self,
        symbol: &Symbol,
        today: NaiveDate,
        count: usize,
    ) -> Result<Vec<DailyClose>, ProviderError> {
        let body = match symbol.market {
            Market::Kr => self.kr_candles(symbol, count).await?,
            Market::Us => self.us_candles(symbol, today, count).await?,
        };
        let mut closes = Vec::new();
        for candle in &body.out2 {
            let close = number(&candle.close)?;
            // KB 서버는 드물게 필드가 밀린 일봉을 보낸다. 섞여 있으면 전체를 버리고 다시 받는다.
            if !(number(&candle.low)?..=number(&candle.high)?).contains(&close)
                || close <= Decimal::ZERO
            {
                return Err(ProviderError::InvalidResponse);
            }
            // 장이 열리기 전에는 거래량이 0인 당일 봉이 전일 종가로 채워져 온다.
            if number(&candle.vlm)? > Decimal::ZERO {
                closes.push(DailyClose {
                    trading_date: NaiveDate::parse_from_str(candle.dt.trim(), "%Y%m%d")
                        .map_err(|_| ProviderError::InvalidResponse)?,
                    close,
                });
            }
        }
        closes.sort_by_key(|c| std::cmp::Reverse(c.trading_date));
        Ok(closes)
    }

    async fn kr_candles(
        &self,
        symbol: &Symbol,
        count: usize,
    ) -> Result<CandlesBody, ProviderError> {
        let market = self.price_body(symbol, Exchange::Krx).await?;
        let kosdaq = [&market.mkt_clsf_nm, &market.indx_nm]
            .iter()
            .any(|name| name.contains("KOSDAQ") || name.contains("코스닥"));
        let query = json!({
            "info_ccd": "2", // 수정주가
            "mkt_clsf": if kosdaq { "1" } else { "0" },
            "chrt_clsf": "D",
            "minute_tck_indx": "",
            "is_cd": symbol.code,
            "inq_clsf": "2", // 건수로 조회
            "strt_dy": "",
            "inq_cnt": count.to_string(),
        });
        Ok(self.query(Endpoint::Candles, query).await?)
    }

    /// 키에 연결된 계좌의 평단가.
    pub(super) async fn average_costs(
        &self,
        market: Market,
    ) -> Result<Vec<AverageCost>, ProviderError> {
        match market {
            Market::Kr => self.kr_costs().await,
            Market::Us => self.us_costs().await,
        }
    }

    async fn us_costs(&self) -> Result<Vec<AverageCost>, ProviderError> {
        let mut held = Vec::new();
        let mut key = String::new();
        for _ in 0..MAX_PAGES {
            let query = json!({
                "std_crncy_f": "1", // 외화 기준
                "exch_r_aplc_f": "1",
                "fee_clsf": "",
                "cn_f": "",
                "nxt_key": key,
            });
            let body: UsHoldingsBody = match self.query(Endpoint::UsHoldings, query).await {
                Err(Failure::Business(code)) if code == NO_DATA => return Ok(costs(held)),
                result => result?,
            };
            for row in &body.records {
                // 시장 구분값의 목록이 명세에 없어 코드 모양으로 가린다. 홍콩, 일본, 중국은 숫자다.
                if row
                    .is_cd
                    .trim()
                    .starts_with(|c: char| c.is_ascii_alphabetic())
                {
                    let (price, quantity) = (&row.byng_avr_prc_p4, &row.frgn_hld_q_p6);
                    let (price, quantity) = (number(price)?, number(quantity)?);
                    hold(&mut held, Market::Us, row.is_cd.trim(), price, quantity);
                }
            }
            let next = body.nxt_key.trim();
            if next.is_empty() {
                return Ok(costs(held));
            }
            if next == key {
                break; // 같은 쪽이 되풀이된다
            }
            key = next.into();
        }
        // 일부만 받았으면 빠진 종목을 "보유하지 않음"으로 잘못 알리게 된다.
        Err(ProviderError::InvalidResponse)
    }

    async fn kr_costs(&self) -> Result<Vec<AverageCost>, ProviderError> {
        let query = json!({ "excg_mktpr_ccd": "" });
        let body: HoldingsBody = match self.query(Endpoint::Holdings, query).await {
            Err(Failure::Business(code)) if code == NO_DATA => return Ok(Vec::new()),
            result => result?,
        };
        // 일부만 왔으면 빠진 종목을 "보유하지 않음"으로 잘못 알리게 된다.
        if number(&body.tl_data_cnt)? != Decimal::from(body.records.len()) {
            return Err(ProviderError::InvalidResponse);
        }
        let mut held = Vec::new();
        for row in &body.records {
            let quantity = number(&row.ec_q)?.max(number(&row.ec_q_p6)?);
            if !matches!(row.crncy_cd.trim(), "" | "KRW") {
                continue; // 해외 종목도 섞여 온다
            }
            let price = number(&row.byng_avr_prc)?;
            // "A005930"처럼 종류를 나타내는 글자가 앞에 붙는다.
            let code = row.is_cd.trim();
            let code = match code.len() {
                7 => code.get(1..).unwrap_or(code),
                _ => code,
            };
            hold(&mut held, Market::Kr, code, price, quantity);
        }
        Ok(costs(held))
    }

    /// 조회한다. 토큰이 거절되면 새로 받아 다시 시도하고, 반복되면 멈춘다.
    async fn query<T: DeserializeOwned>(
        &self,
        endpoint: Endpoint,
        body: Value,
    ) -> Result<T, Failure> {
        loop {
            let token = match self.token.get(self.issue()).await {
                Ok(token) => token,
                Err(e) => return Err(narrow(&e)),
            };
            match self.post(endpoint, Some(&token), &body).await {
                Err(Failure::Token) => self.token.reject(&token).await.map_err(|e| narrow(&e))?,
                result => return result,
            }
        }
    }

    async fn issue(&self) -> Result<Issued, ProviderError> {
        let keys = json!({
            "appKey": self.credentials.app_key,
            "appSecret": self.credentials.app_secret,
            "grantType": "client_credentials",
        });
        let body: TokenBody = self.post(Endpoint::Token, None, &keys).await?;
        Ok(Issued {
            token: Token(body.access_token),
            lifetime: Duration::from_secs(body.expires_in),
        })
    }

    async fn post<T: DeserializeOwned>(
        &self,
        endpoint: Endpoint,
        token: Option<&Token>,
        body: &Value,
    ) -> Result<T, Failure> {
        let mut request = self
            .http
            .post(format!("{}{}", self.host, endpoint.path()))
            .json(&json!({
                // 필수 항목이라 비울 수 없다. 이 PC의 정보 대신 공식 예시 값을 보낸다.
                "dataHeader": { "ipAddr": "127.0.0.1", "macAddr": "00:00:00:00:00:00" },
                "dataBody": body,
            }));
        if let Some(token) = token {
            request = request
                .header("appKey", &self.credentials.app_key)
                .header(header::AUTHORIZATION, format!("bearer {}", token.0));
        }
        let response = request.send().await.map_err(|_| Failure::Network)?;
        let status = response.status();
        let text = response.text().await.map_err(|_| Failure::Network)?;
        let reply: Option<Reply> = serde_json::from_str(&text).ok();
        judge(status, reply.as_ref().map(|r| &r.data_header)).map_err(|e| match endpoint {
            // OAuth2에서는 잘못된 키를 400으로 알리기도 한다.
            Endpoint::Token if status == StatusCode::BAD_REQUEST => Failure::Unauthorized,
            _ => e,
        })?;
        let body = reply.unwrap_or_default().data_body;
        serde_json::from_value(body).map_err(|_| Failure::Invalid)
    }
}

/// 보유 종목 한 줄을 더한다. 현금과 융자, 온주와 소수점으로 나뉜 줄은 수량으로 가중 평균한다.
fn hold(
    held: &mut Vec<(AverageCost, Decimal)>,
    market: Market,
    code: &str,
    price: Decimal,
    quantity: Decimal,
) {
    if quantity <= Decimal::ZERO {
        return;
    }
    match held.iter_mut().find(|(cost, _)| cost.symbol.code == code) {
        Some((cost, total)) => {
            let sum = cost.average_price * *total + price * quantity;
            *total += quantity;
            cost.average_price = sum / *total;
        }
        None => held.push((
            AverageCost {
                symbol: Symbol {
                    market,
                    code: code.into(),
                },
                average_price: price,
                currency: market.currency().into(),
            },
            quantity,
        )),
    }
}

fn costs(held: Vec<(AverageCost, Decimal)>) -> Vec<AverageCost> {
    held.into_iter().map(|(cost, _)| cost).collect()
}

/// `20260622`, `15270000` 모양의 한국 시각. 읽을 수 없으면 `None`.
fn korean_time(date: &str, time: &str) -> Option<DateTime<Utc>> {
    let text = format!("{}{}", date.trim(), time.trim().get(..6)?);
    let local = NaiveDateTime::parse_from_str(&text, "%Y%m%d%H%M%S").ok()?;
    Some((local - TimeDelta::hours(9)).and_utc())
}

/// 토큰을 받다가 생긴 오류. 업무 오류와 섞이지 않게 옮긴다.
fn narrow(error: &ProviderError) -> Failure {
    match error {
        ProviderError::Network => Failure::Network,
        ProviderError::Unauthorized => Failure::Unauthorized,
        ProviderError::Forbidden => Failure::Forbidden,
        ProviderError::RateLimited { .. } => Failure::RateLimited,
        _ => Failure::Invalid,
    }
}

/// HTTP 상태와 `dataHeader`로 성공 여부를 정한다. 코드의 뜻은 포털의 오류코드 목록을 따른다.
/// 어느 필드에 오는지는 적혀 있지 않아 두 곳을 모두 본다.
fn judge(status: StatusCode, header: Option<&ReplyHeader>) -> Result<(), Failure> {
    let codes = header.map(|h| [h.result_code.trim(), h.process_code.trim()]);
    for code in codes.into_iter().flatten() {
        match code {
            "E011" | "T041" | "T042" | "T043" | "T044" => return Err(Failure::Token),
            "E022" | "I451" | "T022" => return Err(Failure::Unauthorized),
            "E023" | "E031" | "E063" | "I446" | "I613" | "T045" => return Err(Failure::Forbidden),
            "E041" | "E042" | "I435" => return Err(Failure::RateLimited),
            _ => {}
        }
    }
    match status {
        StatusCode::UNAUTHORIZED => return Err(Failure::Token),
        StatusCode::FORBIDDEN => return Err(Failure::Forbidden),
        StatusCode::TOO_MANY_REQUESTS => return Err(Failure::RateLimited),
        s if s.is_server_error() => return Err(Failure::Network),
        s if !s.is_success() => return Err(Failure::Invalid),
        _ => {}
    }
    match header {
        Some(h) if h.result_code.trim() != "200" => Err(Failure::Network), // 9999: 서비스 오류
        Some(h) if h.process_flag.trim() == "A" => Ok(()),
        Some(h) if h.process_flag.trim() == "B" => {
            Err(Failure::Business(h.process_code.trim().into()))
        }
        _ => Err(Failure::Invalid),
    }
}

/// 자릿수를 맞춘 숫자를 읽는다. 비어 있으면 0이다.
fn number(text: &str) -> Result<Decimal, ProviderError> {
    match text.trim() {
        "" => Ok(Decimal::ZERO),
        text => text.parse().map_err(|_| ProviderError::InvalidResponse),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::test_server::{Reply, RestServer};

    pub fn samsung() -> Symbol {
        Symbol {
            market: Market::Kr,
            code: "005930".into(),
        }
    }

    pub fn ok(body: &str) -> Reply {
        Reply::ok(&format!(
            r#"{{"dataHeader":{{"resultCode":"200","processFlag":"A","processCode":"0011"}},"dataBody":{body}}}"#
        ))
    }

    fn failed(result: &str, flag: &str, process: &str) -> Reply {
        Reply::ok(&format!(
            r#"{{"dataHeader":{{"resultCode":"{result}","processFlag":"{flag}","processCode":"{process}"}},"dataBody":{{}}}}"#
        ))
    }

    pub fn token(n: usize) -> Reply {
        ok(&format!(
            r#"{{"access_token":"token-{n}","token_type":"Bearer","expires_in":86400}}"#
        ))
    }

    pub const PRICE: &str = r#"{"is_nm":"삼성전자","now_prc":"   368500","mkt_clsf_nm":"KOSPI","indx_nm":"코스피 전기 전자"}"#;

    async fn replying(reply: impl Fn(&str) -> Reply + Send + Sync + 'static) -> RestServer {
        RestServer::start(move |request, issued| match request.path.as_str() {
            "/oauth2/token" => token(issued),
            _ => reply(&request.body),
        })
        .await
    }

    /// 10장: 토큰 발급과 정해 둔 조회 여섯 가지 외의 주소가 없어야 한다.
    #[test]
    fn endpoints_are_read_only() {
        let paths = Endpoint::ALL.map(Endpoint::path);
        assert_eq!(
            paths,
            [
                "/oauth2/token",
                "/api/v1/ivu10140",
                "/api/v1/ivs11560",
                "/api/v1/ssqm2952",
                "/api/v1/gss10030",
                "/api/v1/gsc10060",
                "/api/v1/spqm2226"
            ]
        );
    }

    #[test]
    fn secrets_are_hidden_in_debug_output() {
        let client = KbClient::for_test("http://x".into());
        let text = format!("{client:?} {:?}", client.credentials);
        assert!(!text.contains("fake"), "{text}");
    }

    #[test]
    fn padded_numbers() {
        for (text, value) in [
            ("   368500", "368500"),
            ("0000000360050.00", "360050.00"),
            ("  -22.91", "-22.91"),
            ("   ", "0"),
        ] {
            assert_eq!(number(text).unwrap().to_string(), value);
        }
        assert!(number("36x").is_err());
    }

    #[tokio::test]
    async fn reads_price_and_name() {
        let server = RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => token(issued),
            _ if request.auth != "bearer token-1" => Reply::status(401),
            _ if request.body.contains(r#""shrt_cd":"005930""#) => ok(PRICE),
            _ => failed("200", "B", "0001"),
        })
        .await;
        let client = KbClient::for_test(server.url());
        let quote = client.price(&samsung()).await.unwrap();
        assert_eq!(quote.price, Decimal::from(368_500));
        assert_eq!(quote.currency, "KRW");
        let name = client.name(&samsung()).await.unwrap();
        assert_eq!(name.as_deref(), Some("삼성전자"));
        let unknown = Symbol {
            code: "999999".into(),
            ..samsung()
        };
        let result = client.price(&unknown).await;
        assert!(matches!(result, Err(ProviderError::UnknownSymbol)));
    }

    #[tokio::test]
    async fn error_codes_are_translated() {
        for (reply, expected) in [
            (failed("E031", "", ""), "Forbidden"),
            (failed("E022", "", ""), "Unauthorized"),
            (failed("E041", "", ""), "RateLimited { retry_after: None }"),
            (failed("9999", "", ""), "Network"),
            (Reply::status(500), "Network"),
            (Reply::ok("not json"), "InvalidResponse"),
            (
                Reply::status(302).header("Location", "/moved"),
                "InvalidResponse",
            ),
        ] {
            let reply = std::sync::Mutex::new(Some(reply));
            let server = replying(move |_| reply.lock().unwrap().take().unwrap()).await;
            let client = KbClient::for_test(server.url());
            let error = client.check().await.unwrap_err();
            assert_eq!(format!("{error:?}"), expected);
            assert_eq!(server.paths().len(), 2);
        }
    }

    #[tokio::test]
    async fn wrong_key_asks_the_user() {
        let server = RestServer::start(|_, _| Reply::status(400)).await;
        let result = KbClient::for_test(server.url()).check().await;
        assert!(matches!(result, Err(ProviderError::Unauthorized)));
    }

    /// 만료된 토큰은 새로 받아 이어 가고, 계속 거절되면 멈춘다.
    #[tokio::test]
    async fn token_is_renewed_then_gives_up() {
        let server = RestServer::start(|request, issued| match request.path.as_str() {
            "/oauth2/token" => token(issued),
            _ if request.auth == "bearer token-1" => failed("T043", "", ""),
            _ => ok(PRICE),
        })
        .await;
        KbClient::for_test(server.url()).check().await.unwrap();
        assert_eq!(server.issued(), 2);

        let server = replying(|_| failed("T041", "", "")).await;
        let result = KbClient::for_test(server.url()).check().await;
        assert!(matches!(result, Err(ProviderError::Unauthorized)));
        assert_eq!(server.issued(), 3);
    }

    #[tokio::test]
    async fn holdings_give_domestic_average_costs() {
        const ROWS: &str = r#"{"tl_data_cnt":"0005","Record1":[
            {"is_cd":"A005930","crncy_cd":"   ","ec_q":"000000000000001","ec_q_p6":"000000000.000000","byng_avr_prc":"0000000360050.00"},
            {"is_cd":"A005930","crncy_cd":"","ec_q":"000000000000003","ec_q_p6":"","byng_avr_prc":"0000000400050.00"},
            {"is_cd":"A000660","crncy_cd":"","ec_q":"000000000000000","ec_q_p6":"000000000.500000","byng_avr_prc":"0000000200000.00"},
            {"is_cd":"A035720","crncy_cd":"","ec_q":"000000000000000","ec_q_p6":"000000000.000000","byng_avr_prc":"0000000050000.00"},
            {"is_cd":"AAPL","crncy_cd":"USD","ec_q":"000000000000002","ec_q_p6":"","byng_avr_prc":"0000000000155.30"}]}"#;
        let server = replying(|_| ok(ROWS)).await;
        let costs = KbClient::for_test(server.url())
            .average_costs(Market::Kr)
            .await
            .unwrap();
        let seen: Vec<(&str, Decimal)> = costs
            .iter()
            .map(|c| (c.symbol.code.as_str(), c.average_price))
            .collect();
        assert_eq!(
            seen,
            [
                ("005930", Decimal::from(390_050)),
                ("000660", Decimal::from(200_000))
            ]
        );
    }

    /// 3.2: 조회 실패를 "보유하지 않음"으로 처리하지 않는다.
    #[tokio::test]
    async fn failure_is_not_an_empty_account() {
        let costs = |reply: fn() -> Reply| async move {
            let server = replying(move |_| reply()).await;
            KbClient::for_test(server.url())
                .average_costs(Market::Kr)
                .await
        };
        let empty = costs(|| ok(r#"{"tl_data_cnt":"0000","Record1":[]}"#)).await;
        assert!(empty.unwrap().is_empty());
        assert!(costs(|| failed("200", "B", "1861"))
            .await
            .unwrap()
            .is_empty());
        assert!(costs(|| failed("200", "B", "2564")).await.is_err());
        let partial = costs(|| ok(r#"{"tl_data_cnt":"0003","Record1":[]}"#)).await;
        assert!(partial.is_err());
    }

    fn candle(date: &str, close: &str, volume: &str) -> String {
        format!(
            r#"{{"dt":"{date}","hgh_prc_p2":" 372000","lw_prc_p2":" 360000","cls_prc_p2":"{close}","vlm":"{volume}"}}"#
        )
    }

    #[tokio::test]
    async fn closes_skip_empty_days_and_reject_shifted_rows() {
        let good = format!(
            r#"{{"out2":[{},{}]}}"#,
            candle("20260622", " 368500", "0"),
            candle("20260619", " 368500", "132135")
        );
        let server = replying(move |body| {
            if body.contains("shrt_cd") {
                return ok(r#"{"is_nm":"x","now_prc":"1","mkt_clsf_nm":"KOSDAQ"}"#);
            }
            assert!(body.contains(r#""mkt_clsf":"1""#));
            ok(&good)
        })
        .await;
        let closes = KbClient::for_test(server.url())
            .closes(&samsung(), NaiveDate::MAX, 5)
            .await
            .unwrap();
        assert_eq!(closes.len(), 1);
        assert_eq!(closes[0].trading_date.to_string(), "2026-06-19");

        let shifted = format!(r#"{{"out2":[{}]}}"#, candle("20260619", "132135", "9"));
        let server = replying(move |body| {
            ok(if body.contains("shrt_cd") {
                PRICE
            } else {
                &shifted
            })
        })
        .await;
        let client = KbClient::for_test(server.url());
        let result = client.closes(&samsung(), NaiveDate::MAX, 5).await;
        assert!(matches!(result, Err(ProviderError::InvalidResponse)));
    }

    pub fn us(code: &str) -> Symbol {
        Symbol {
            market: Market::Us,
            code: code.into(),
        }
    }

    /// 거래소를 차례로 찾고, 찾은 뒤에는 그 거래소만 조회한다.
    #[tokio::test]
    async fn us_symbol_is_found_on_its_exchange() {
        const PRICE: &str =
            r#"{"now_prc_p4":"  209.6500","kor_dt":"20260622","kor_tm":"15270000"}"#;
        const CANDLES: &str = r#"{"hngl_is_nm":"  ","eng_is_nm":"SPDR ","out2":[
            {"dt":"20260622","hgh_prc_p4":" 211.0","lw_prc_p4":" 206.0","cls_prc_p4":" 209.65","vlm":"10"},
            {"dt":"20260618","hgh_prc_p4":" 211.3900","lw_prc_p4":" 206.5000","cls_prc_p4":" 210.6900","vlm":"241272013"}]}"#;
        let server = replying(|body| match body {
            _ if body.contains(r#""is_cd":"NOPE""#) => failed("200", "B", "0001"),
            _ if body.contains(r#""krx_cd":"NAS""#) => failed("200", "B", "0001"),
            _ if body.contains(r#""krx_cd":"NYS""#) => ok(r#"{"now_prc_p4":" 0.0000"}"#),
            _ if body.contains("chrt_clsf") => ok(CANDLES),
            _ => ok(PRICE),
        })
        .await;
        let client = KbClient::for_test(server.url());
        let quote = client.price(&us("SPY")).await.unwrap();
        assert_eq!(quote.price, Decimal::new(20_965, 2));
        assert_eq!(quote.currency, "USD");
        assert_eq!(quote.at.to_rfc3339(), "2026-06-22T06:27:00+00:00");
        assert_eq!(server.paths().len(), 4); // 토큰과 거래소 세 곳
        client.price(&us("SPY")).await.unwrap();
        assert_eq!(server.paths().len(), 5);
        let name = client.name(&us("SPY")).await.unwrap();
        assert_eq!(name.as_deref(), Some("SPDR"));
        let day = NaiveDate::from_ymd_opt(2026, 6, 22).unwrap();
        let closes = client.closes(&us("SPY"), day, 5).await.unwrap();
        assert_eq!(closes[1].close, Decimal::new(21_069, 2));
        let result = client.price(&us("NOPE")).await;
        assert!(matches!(result, Err(ProviderError::UnknownSymbol)));
    }

    #[tokio::test]
    async fn us_holdings_follow_pages_and_merge_fractions() {
        let row = |code: &str, market: &str, quantity: &str, price: &str| {
            format!(
                r#"{{"is_cd":"{code} ","mkt_clsf":"{market}","frgn_hld_q_p6":"{quantity}","byng_avr_prc_p4":"{price}"}}"#
            )
        };
        let first = format!(
            r#"{{"nxt_key":"K2 ","Record2":[{},{}]}}"#,
            row("LRCX", "NAS", "0000003.000000", "000100.0000"),
            row("00700", "HKS", "0000001.000000", "000400.0000")
        );
        let second = format!(
            r#"{{"nxt_key":"  ","Record2":[{}]}}"#,
            row("LRCX", "NAS", "0000001.000000", "000200.0000")
        );
        let server = replying(move |body| {
            ok(if body.contains(r#""nxt_key":"K2""#) {
                &second
            } else {
                &first
            })
        })
        .await;
        let client = KbClient::for_test(server.url());
        let costs = client.average_costs(Market::Us).await.unwrap();
        assert_eq!(costs.len(), 1);
        assert_eq!(costs[0].symbol, us("LRCX"));
        assert_eq!(costs[0].average_price, Decimal::from(125));
        assert_eq!(costs[0].currency, "USD");

        // 끝까지 받지 못하면 실패로 본다.
        let server = replying(|_| ok(r#"{"nxt_key":"same","Record2":[]}"#)).await;
        let client = KbClient::for_test(server.url());
        assert!(client.average_costs(Market::Us).await.is_err());
    }
}
