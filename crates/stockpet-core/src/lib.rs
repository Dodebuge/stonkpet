//! StockPet의 순수 로직.
//!
//! Tauri, 네트워크, 파일 시스템, 현재 시각에 의존하지 않는다. 시각과 난수는 모두
//! 인자로 받으므로 모든 규칙을 단위 테스트로 재현할 수 있다.
//!
//! - [`mood`]: 등락률 → 일곱 가지 기분 (설계서 2.1~2.3)
//! - [`dream`]: 장 마감 후의 꿈 (2.4)
//! - [`quote`]: 시세 타입과 기준가 대비 등락률 (2.1, 3장)
//! - [`basis`]: 시작가와 평단가 중 기준가 선택 (3장)
//! - [`behavior`]: 행동 상태 전이표 (7장)
//! - [`motion`]: 걷기, 드래그, 낙하 계산 (7장, 8장)
//! - [`format`]: 화면에 보낼 가격과 등락률 문자열 (0장 규칙 6)

pub mod basis;
pub mod behavior;
pub mod dream;
pub mod format;
pub mod mood;
pub mod motion;
pub mod quote;
