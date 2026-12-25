//! 증권사 액세스 토큰 관리 (설계서 9.3, 10장).
//!
//! 토큰은 메모리에만 두고 `Debug` 출력에서 가린다. 발급하는 동안 잠가 두므로 동시에
//! 만료돼도 한 번만 새로 받는다.

use crate::ProviderError;
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// 만료 직전의 토큰을 쓰지 않도록 두는 여유.
const EXPIRY_MARGIN: Duration = Duration::from_secs(300);
/// 이 시간 안에 토큰이 [`MAX_REJECTIONS`]번 거절되면 멈춘다.
const REJECTION_WINDOW: Duration = Duration::from_secs(300);
const MAX_REJECTIONS: usize = 3;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Token(pub(crate) String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(***)")
    }
}

/// 방금 발급받은 토큰과 유효 시간.
pub(crate) struct Issued {
    pub(crate) token: Token,
    pub(crate) lifetime: Duration,
}

#[derive(Default)]
struct State {
    current: Option<(Token, Instant)>,
    /// 최근에 토큰이 거절된 시각들.
    rejections: VecDeque<Instant>,
}

#[derive(Default)]
pub(crate) struct TokenStore(Mutex<State>);

impl TokenStore {
    /// 유효한 토큰을 돌려준다. 없거나 곧 만료될 때만 `issue`를 실행한다.
    pub(crate) async fn get(
        &self,
        issue: impl Future<Output = Result<Issued, ProviderError>>,
    ) -> Result<Token, ProviderError> {
        let mut state = self.0.lock().await;
        if let Some((token, expires)) = &state.current {
            if Instant::now() < *expires {
                return Ok(token.clone());
            }
        }
        let Issued { token, lifetime } = issue.await?;
        let usable = lifetime.saturating_sub(EXPIRY_MARGIN).max(lifetime / 2);
        state.current = Some((token.clone(), Instant::now() + usable));
        Ok(token)
    }

    /// 서버가 거절한 토큰을 버린다. 다른 곳에서 이미 새로 받았으면 아무것도 하지 않는다.
    /// 거절이 짧은 시간에 반복되면 `Unauthorized`로 멈춘다.
    pub(crate) async fn reject(&self, bad: &Token) -> Result<(), ProviderError> {
        let mut state = self.0.lock().await;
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
}
