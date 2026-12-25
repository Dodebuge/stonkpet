//! 등락률을 일곱 가지 기분으로 나눈다 (설계서 2.2, 2.3).
//!
//! 기분에 들어갈 때는 표의 기준을 그대로 쓰고, 나갈 때는 `hysteresis`만큼 여유를 둬서
//! 경계 근처에서 기분이 깜빡이지 않게 한다. 기분별 걷기 속도와 대기 시간도 여기서 정한다.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mood {
    Patient,
    Scream,
    Gloomy,
    Calm,
    Healthy,
    Joy,
    Frenzy,
}

/// 기분별 걷기 특성 (설계서 7장 표). 거리는 논리 픽셀, 시간은 초.
pub struct Gait {
    pub speed: f64,
    /// 다음 걷기까지 기다리는 시간의 최소, 최대.
    pub wait: (f64, f64),
    /// 한 번에 걷는 시간의 최소, 최대.
    pub walk: (f64, f64),
}

impl Mood {
    pub const ALL: [Mood; 7] = [
        Mood::Frenzy,
        Mood::Joy,
        Mood::Healthy,
        Mood::Calm,
        Mood::Gloomy,
        Mood::Scream,
        Mood::Patient,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mood::Patient => "환자",
            Mood::Scream => "절규",
            Mood::Gloomy => "우울",
            Mood::Calm => "평온",
            Mood::Healthy => "건강",
            Mood::Joy => "즐거움",
            Mood::Frenzy => "광기",
        }
    }

    /// 걷지 않는 기분(환자)이면 `None`.
    pub fn gait(self) -> Option<Gait> {
        let (speed, wait, walk) = match self {
            Mood::Frenzy => (220.0, (0.5, 2.0), (1.5, 4.0)),
            Mood::Joy => (130.0, (2.0, 5.0), (1.5, 4.0)),
            Mood::Healthy => (80.0, (4.0, 10.0), (2.0, 5.0)),
            Mood::Calm => (50.0, (10.0, 25.0), (2.0, 5.0)),
            Mood::Gloomy => (25.0, (15.0, 40.0), (2.0, 5.0)),
            Mood::Scream => (160.0, (3.0, 8.0), (0.3, 0.8)),
            Mood::Patient => return None,
        };
        Some(Gait { speed, wait, walk })
    }

    fn level(self) -> i8 {
        match self {
            Mood::Patient => -3,
            Mood::Scream => -2,
            Mood::Gloomy => -1,
            Mood::Calm => 0,
            Mood::Healthy => 1,
            Mood::Joy => 2,
            Mood::Frenzy => 3,
        }
    }

    fn from_level(level: i8) -> Self {
        match level {
            ..=-3 => Mood::Patient,
            -2 => Mood::Scream,
            -1 => Mood::Gloomy,
            0 => Mood::Calm,
            1 => Mood::Healthy,
            2 => Mood::Joy,
            3.. => Mood::Frenzy,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodClassifier {
    /// 오름차순. 기본값 [0.5, 5, 10]
    pub thresholds: [Decimal; 3],
    /// 기본값 0.2
    pub hysteresis: Decimal,
}

impl Default for MoodClassifier {
    fn default() -> Self {
        Self {
            thresholds: [Decimal::new(5, 1), Decimal::from(5), Decimal::from(10)],
            hysteresis: Decimal::new(2, 1),
        }
    }
}

impl MoodClassifier {
    /// 설정 파일에서 읽은 값이 규칙에 맞는지 확인한다.
    pub fn validate(&self) -> Result<(), &'static str> {
        let [a, b, c] = self.thresholds;
        if a <= Decimal::ZERO || b <= a || c <= b {
            return Err("기분 임계값은 0보다 크고 오름차순이어야 합니다");
        }
        if self.hysteresis < Decimal::ZERO || self.hysteresis >= a.min(b - a).min(c - b) {
            return Err("hysteresis는 0 이상이고 첫 임계값과 각 임계값 간격보다 작아야 합니다");
        }
        Ok(())
    }

    pub fn next(&self, current: Mood, change_percent: Decimal) -> Mood {
        let c = current.level();
        if change_percent >= Decimal::ZERO {
            Mood::from_level(self.magnitude_level(change_percent, c.max(0)))
        } else {
            Mood::from_level(-self.magnitude_level(-change_percent, (-c).max(0)))
        }
    }

    fn magnitude_level(&self, magnitude: Decimal, current_level: i8) -> i8 {
        for (level, enter) in [
            (3, self.thresholds[2]),
            (2, self.thresholds[1]),
            (1, self.thresholds[0]),
        ] {
            let limit = if current_level >= level {
                enter - self.hysteresis
            } else {
                enter
            };
            if magnitude >= limit {
                return level;
            }
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n`은 0.01% 단위.
    fn next(current: Mood, n: i64) -> Mood {
        MoodClassifier::default().next(current, Decimal::new(n, 2))
    }

    #[test]
    fn ranges_from_calm() {
        for (n, up, down) in [
            (49, Mood::Calm, Mood::Calm),
            (50, Mood::Healthy, Mood::Gloomy),
            (499, Mood::Healthy, Mood::Gloomy),
            (500, Mood::Joy, Mood::Scream),
            (999, Mood::Joy, Mood::Scream),
            (1000, Mood::Frenzy, Mood::Patient),
        ] {
            assert_eq!(next(Mood::Calm, n), up);
            assert_eq!(next(Mood::Calm, -n), down);
        }
    }

    #[test]
    fn hysteresis_on_exit_only() {
        assert_eq!(next(Mood::Joy, 480), Mood::Joy);
        assert_eq!(next(Mood::Joy, 479), Mood::Healthy);
        assert_eq!(next(Mood::Healthy, 499), Mood::Healthy);
        assert_eq!(next(Mood::Frenzy, -1000), Mood::Patient);
    }

    #[test]
    fn validation() {
        let make = |t: [i64; 3], h: i64| MoodClassifier {
            thresholds: t.map(|v| Decimal::new(v, 1)),
            hysteresis: Decimal::new(h, 1),
        };
        assert!(MoodClassifier::default().validate().is_ok());
        assert!(make([5, 50, 100], 0).validate().is_ok());
        for bad in [
            make([0, 50, 100], 0),
            make([50, 5, 100], 2),
            make([5, 50, 100], 5),
            make([5, 7, 100], 2),
            make([5, 50, 100], -1),
        ] {
            assert!(bad.validate().is_err());
        }
    }
}
