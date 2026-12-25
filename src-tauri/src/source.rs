//! 설정에 맞는 제공자를 고르고, 제공자 오류를 사용자 안내로 바꾼다.

use crate::settings::{OpenSessions, Settings};
use crate::vault;
use std::sync::Arc;
use stockpet_providers::kb::{KbClient, KbProvider};
use stockpet_providers::mock::MockProvider;
use stockpet_providers::toss::{Sessions, TossClient, TossProvider};
use stockpet_providers::{
    DailyCloseProvider, HoldingsProvider, MarketCalendar, ProviderError, QuoteProvider,
};

pub const TOSS: &str = "토스증권";
pub const KB: &str = "KB증권";

/// 시세, 일봉, 장 운영 시간을 모두 주는 제공자.
pub trait MarketData: QuoteProvider + DailyCloseProvider + MarketCalendar {}
impl<T: QuoteProvider + DailyCloseProvider + MarketCalendar> MarketData for T {}

/// 키가 등록된 증권사. 토큰을 함께 쓰도록 앱 전체가 증권사마다 하나만 쓴다.
#[derive(Clone, Default)]
pub struct Brokers {
    pub toss: Option<Arc<TossClient>>,
    pub kb: Option<Arc<KbClient>>,
}

impl Brokers {
    pub fn from_vault() -> Self {
        let toss = vault::load(vault::TOSS).and_then(|keys| TossClient::new(keys).ok());
        let kb = vault::load(vault::KB).and_then(|keys| KbClient::new(keys).ok());
        Self {
            toss: toss.map(Arc::new),
            kb: kb.map(Arc::new),
        }
    }
}

#[derive(Clone)]
pub struct Source {
    pub label: &'static str,
    pub is_mock: bool,
    /// 키가 없으면 `None`.
    pub data: Option<Arc<dyn MarketData>>,
    pub holdings: Option<Arc<dyn HoldingsProvider>>,
}

impl Source {
    fn new<T: MarketData + HoldingsProvider + 'static>(
        label: &'static str,
        provider: Option<Arc<T>>,
    ) -> Self {
        Self {
            label,
            is_mock: false,
            data: provider.clone().map(|p| p as Arc<dyn MarketData>),
            holdings: provider.map(|p| p as Arc<dyn HoldingsProvider>),
        }
    }
}

pub fn select(
    provider: &str,
    settings: &Settings,
    mock: &Arc<MockProvider>,
    brokers: &Brokers,
) -> Source {
    let sessions = match settings.ui.open_sessions {
        OpenSessions::Regular => Sessions::Regular,
        OpenSessions::All => Sessions::All,
    };
    let toss = brokers
        .toss
        .clone()
        .map(|client| Arc::new(TossProvider::new(client, sessions)));
    match provider {
        "toss" => Source::new(TOSS, toss),
        "kb" => {
            let calendar = toss.map(|p| p as Arc<dyn MarketCalendar>);
            let poll = settings.kb_poll();
            let kb = brokers.kb.clone();
            let kb = kb.map(|client| Arc::new(KbProvider::new(client, calendar, sessions, poll)));
            Source::new(KB, kb)
        }
        _ => Source {
            is_mock: true,
            ..Source::new("모의 시세", Some(mock.clone()))
        },
    }
}

pub fn no_key(label: &str) -> String {
    format!("설정의 증권사에서 {label} 키를 연결하세요")
}

/// 사용자가 할 일을 알려 주는 문구. 키나 응답 내용은 담지 않는다.
pub fn guide(label: &str, error: &ProviderError) -> String {
    match error {
        ProviderError::Network => {
            format!("{label}에 연결하지 못했습니다. 네트워크를 확인하세요")
        }
        ProviderError::Unauthorized => format!(
            "{label}이 키를 거절했습니다. 키가 맞는지, 다른 프로그램이 같은 키를 쓰고 있지 않은지 확인하세요"
        ),
        ProviderError::Forbidden if label == KB => {
            "KB증권이 접속을 막았습니다. KB증권 홈페이지의 Open API에서 사용 신청과 허용 IP를 확인하세요".into()
        }
        ProviderError::Forbidden => format!(
            "{label}이 접속을 막았습니다. {label} 설정 > Open API에서 이 PC의 IP를 허용했는지 확인하세요"
        ),
        ProviderError::RateLimited { .. } => "요청이 너무 많습니다. 잠시 뒤 다시 시도하세요".into(),
        ProviderError::AccountRequired => {
            "설정의 증권사에서 평단가를 조회할 계좌를 고르세요".into()
        }
        ProviderError::UnknownSymbol => "종목 코드를 확인하세요".into(),
        ProviderError::InvalidResponse | ProviderError::NotReady => {
            format!("{label}의 응답을 이해하지 못했습니다. 잠시 뒤 다시 시도하세요")
        }
    }
}
