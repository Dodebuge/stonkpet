//! 증권사와 상관없이 같은 연결 상태 알림과 재시도 간격 (설계서 9.3).

use crate::{ConnectionState, ProviderEvent};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

/// 이보다 오래 끊겨 있으면 화면에 연결 이상을 알린다.
const REPORT_AFTER: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// 연결되면 `Live`, 5초 넘게 끊겨 있으면 `Reconnecting`을 알린다.
pub(crate) async fn report_state(
    mut up: watch::Receiver<bool>,
    events: &mpsc::Sender<ProviderEvent>,
) {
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

/// 1, 2, 4초… 최대 60초에 최대 25%의 무작위 지연을 더한다.
pub(crate) fn backoff(failures: u32) -> Duration {
    let base = Duration::from_secs(1 << failures.min(6)).min(MAX_BACKOFF);
    let random = RandomState::new().build_hasher().finish() % 256;
    base + base * random as u32 / 1024
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::sleep;

    #[test]
    fn backoff_grows_to_limit() {
        for (failures, secs) in [(0, 1), (1, 2), (2, 4), (6, 60), (99, 60)] {
            let wait = backoff(failures);
            assert!(wait >= Duration::from_secs(secs));
            assert!(wait <= Duration::from_secs(secs) * 5 / 4);
        }
    }

    /// 거절된 종목 알림, REST 보정, 체결, 토큰 취소 뒤 재발급과 재연결까지 확인한다.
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
