//! 행동 상태 전이표 (설계서 7장의 상태도).
//!
//! 기분과 행동은 별도 축이다. 이 모듈은 "지금 상태에서 이 사건이 일어나면 어디로
//! 가는가"만 정하고, 언제 사건이 일어나는지는 [`crate::motion`]이 판단한다.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Behavior {
    Idle,
    Walk,
    Sleep,
    Confused,
    Drag,
    Fall,
    Land,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    WalkTimer,
    /// 목적지 도착 또는 환자로 변경.
    StopWalking,
    MarketClosed,
    MarketOpened,
    ConnectionLost,
    ConnectionRestored,
    Grab,
    Release,
    HitFloor,
    LandDone,
}

/// 허용된 전이면 다음 상태, 아니면 `None`(상태 유지).
pub fn transition(from: Behavior, event: Event) -> Option<Behavior> {
    use Behavior::*;
    Some(match (from, event) {
        (Idle, Event::WalkTimer) => Walk,
        (Walk, Event::StopWalking) => Idle,
        (Idle | Walk, Event::MarketClosed) => Sleep,
        (Sleep, Event::MarketOpened) => Idle,
        (Idle | Walk, Event::ConnectionLost) => Confused,
        (Confused, Event::ConnectionRestored) => Idle,
        (Idle | Walk | Sleep | Confused | Fall | Land, Event::Grab) => Drag,
        (Drag, Event::Release) => Fall,
        (Fall, Event::HitFloor) => Land,
        (Land, Event::LandDone) => Idle,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 모든 상태 × 사건 조합을 설계서 상태도의 화살표 목록과 비교한다.
    #[test]
    fn only_documented_transitions() {
        use Behavior::*;
        let states = [Idle, Walk, Sleep, Confused, Drag, Fall, Land];
        let events = [
            Event::WalkTimer,
            Event::StopWalking,
            Event::MarketClosed,
            Event::MarketOpened,
            Event::ConnectionLost,
            Event::ConnectionRestored,
            Event::Grab,
            Event::Release,
            Event::HitFloor,
            Event::LandDone,
        ];
        let documented = [
            (Idle, Walk),
            (Walk, Idle),
            (Idle, Sleep),
            (Walk, Sleep),
            (Sleep, Idle),
            (Idle, Confused),
            (Walk, Confused),
            (Confused, Idle),
            (Idle, Drag),
            (Walk, Drag),
            (Sleep, Drag),
            (Confused, Drag),
            (Drag, Fall),
            (Fall, Drag),
            (Fall, Land),
            (Land, Drag),
            (Land, Idle),
        ];
        let mut seen = Vec::new();
        for from in states {
            for event in events {
                if let Some(to) = transition(from, event) {
                    assert!(
                        documented.contains(&(from, to)),
                        "{from:?} -{event:?}-> {to:?}"
                    );
                    seen.push((from, to));
                }
            }
        }
        assert!(documented.iter().all(|arrow| seen.contains(arrow)));
    }
}
