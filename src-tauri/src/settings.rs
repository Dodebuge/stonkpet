//! `settings.json`의 형식, 검증, 읽기와 쓰기 (설계서 5장).
//!
//! 가격과 비율은 정밀도를 지키려고 문자열로 저장한다. 저장은 임시 파일에 쓴 뒤 교체하고,
//! 읽지 못하는 파일은 `.bak`으로 옮긴 뒤 기본값으로 시작한다. 키, 토큰, 계좌번호,
//! 조회한 평단가는 이 파일에 저장하지 않는다.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;
use stockpet_core::behavior::Behavior;
use stockpet_core::dream::{Dream, DreamBasis};
use stockpet_core::mood::{Mood, MoodClassifier};
use stockpet_core::quote::{Market, Symbol};

const SCHEMA_VERSION: u32 = 1;
/// 캐릭터마다 웹뷰가 하나씩 늘어난다. 메모리를 재서 정한 값이다 (`docs/platform-results.md`).
pub const MAX_PETS: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub schema_version: u32,
    /// 화면에 나오는 캐릭터. 하나가 종목 하나를 맡는다.
    pub pets: Vec<PetConfig>,
    #[serde(default)]
    pub mood: MoodClassifier,
    #[serde(default)]
    pub dream: DreamConfig,
    #[serde(default)]
    pub characters: BTreeMap<String, Character>,
    /// 증권사 설정. 지금은 `kb.pollSeconds`만 쓰고 나머지는 그대로 보존한다. 키는 두지 않는다.
    #[serde(default)]
    pub providers: serde_json::Value,
    #[serde(default)]
    pub ui: Ui,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PetConfig {
    pub id: String,
    pub market: Market,
    pub symbol: String,
    pub character: String,
    pub quote_provider: String,
    pub basis: Basis,
    /// 고정 모드에서 처음 놓을 자리. 작업 영역의 [가로, 세로] 백분율(0~100)이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_position: Option<(u8, u8)>,
}

impl PetConfig {
    pub fn symbol(&self) -> Symbol {
        Symbol {
            market: self.market,
            code: self.symbol.clone(),
        }
    }

    /// 평단가를 조회할 곳. 따로 고르지 않았으면 시세 제공자와 같다.
    pub fn holdings_provider(&self) -> &str {
        let chosen = self.basis.holdings_provider.as_ref();
        chosen.unwrap_or(&self.quote_provider)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BasisMode {
    Manual,
    Average,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Basis {
    pub mode: BasisMode,
    pub start_price: Decimal,
    pub currency: String,
    #[serde(default)]
    /// 비어 있으면 시세 제공자와 같은 곳을 쓴다.
    pub holdings_provider: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DreamConfig {
    pub basis: DreamBasis,
    pub threshold: Decimal,
}

impl Default for DreamConfig {
    fn default() -> Self {
        Self {
            basis: DreamBasis::Auto,
            threshold: Decimal::new(5, 1),
        }
    }
}

/// 캐릭터 하나의 이미지 경로 모음. 지정하지 않은 동작은 대체 순서(4.3)를 따른다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Character {
    pub base_path: String,
    pub display_size: u32,
    #[serde(default)]
    pub idle: BTreeMap<Mood, ClipConfig>,
    #[serde(default)]
    pub walk: BTreeMap<Mood, ClipConfig>,
    #[serde(default)]
    pub sleep: BTreeMap<Dream, ClipConfig>,
    #[serde(default)]
    pub common: BTreeMap<Common, ClipConfig>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipConfig {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
}

/// 기분과 관계없는 공통 동작.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Common {
    Drag,
    Fall,
    Land,
    Confused,
}

impl Common {
    pub fn from_behavior(behavior: Behavior) -> Option<Self> {
        match behavior {
            Behavior::Drag => Some(Common::Drag),
            Behavior::Fall => Some(Common::Fall),
            Behavior::Land => Some(Common::Land),
            Behavior::Confused => Some(Common::Confused),
            Behavior::Idle | Behavior::Walk | Behavior::Sleep => None,
        }
    }
}

/// 동작 하나를 가리키는 키.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClipKey {
    Idle(Mood),
    Walk(Mood),
    Sleep(Dream),
    Common(Common),
}

impl ClipKey {
    /// 설정 화면이 쓰는 이름. 예: `idle.calm`
    pub fn name(self) -> String {
        match self {
            ClipKey::Idle(m) => format!("idle.{m:?}"),
            ClipKey::Walk(m) => format!("walk.{m:?}"),
            ClipKey::Sleep(d) => format!("sleep.{d:?}"),
            ClipKey::Common(c) => format!("common.{c:?}"),
        }
        .to_lowercase()
    }
}

impl Character {
    pub fn clips(&self) -> impl Iterator<Item = (ClipKey, &ClipConfig)> {
        let idle = self.idle.iter().map(|(k, c)| (ClipKey::Idle(*k), c));
        let walk = self.walk.iter().map(|(k, c)| (ClipKey::Walk(*k), c));
        let sleep = self.sleep.iter().map(|(k, c)| (ClipKey::Sleep(*k), c));
        let common = self.common.iter().map(|(k, c)| (ClipKey::Common(*k), c));
        idle.chain(walk).chain(sleep).chain(common)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColorScheme {
    /// 상승 빨강, 하락 파랑.
    Kr,
    /// 상승 초록, 하락 빨강.
    Us,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenSessions {
    Regular,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Placement {
    /// 화면을 돌아다닌다.
    Auto,
    /// 고정 모드.
    Fixed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ui {
    pub color_scheme: ColorScheme,
    pub hide_prices: bool,
    /// 장중으로 볼 세션. 모의 시세에서는 쓰지 않는다.
    pub open_sessions: OpenSessions,
    /// 로그인할 때 자동으로 실행. OS에 등록된 상태가 우선한다.
    pub start_at_login: bool,
    pub placement: Placement,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            color_scheme: ColorScheme::Kr,
            hide_prices: false,
            open_sessions: OpenSessions::Regular,
            start_at_login: false,
            placement: Placement::Auto,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            pets: vec![PetConfig {
                id: "pet-1".into(),
                market: Market::Kr,
                symbol: "005930".into(),
                character: "my-pet".into(),
                quote_provider: "mock".into(),
                basis: Basis {
                    mode: BasisMode::Manual,
                    start_price: Decimal::from(70_000),
                    currency: "KRW".into(),
                    holdings_provider: None,
                },
                fixed_position: None,
            }],
            mood: MoodClassifier::default(),
            dream: DreamConfig::default(),
            characters: BTreeMap::from([(
                "my-pet".into(),
                Character {
                    base_path: "~/Pictures/StockPet".into(),
                    display_size: 128,
                    idle: BTreeMap::new(),
                    walk: BTreeMap::new(),
                    sleep: BTreeMap::new(),
                    common: BTreeMap::new(),
                },
            )]),
            providers: serde_json::json!({}),
            ui: Ui::default(),
        }
    }
}

impl Settings {
    /// KB 현재가를 조회하는 간격. 기본 3초, 1~60초.
    pub fn kb_poll(&self) -> Duration {
        let seconds = self.providers["kb"]["pollSeconds"].as_u64().unwrap_or(3);
        Duration::from_secs(seconds.clamp(1, 60))
    }

    /// 모의 시세를 쓰던 캐릭터를 증권사로 옮긴다. 옮긴 캐릭터가 있으면 `true`.
    pub fn leave_mock(&mut self, broker: &str) -> bool {
        let mut moved = false;
        for pet in self.pets.iter_mut().filter(|p| p.quote_provider == "mock") {
            pet.quote_provider = broker.into();
            pet.basis.holdings_provider = None;
            moved = true;
        }
        moved
    }

    /// 모의 시세로 움직일 종목과 기준 가격.
    pub fn mock_symbols(&self) -> Vec<(Symbol, Decimal)> {
        let mock = self.pets.iter().filter(|p| p.quote_provider == "mock");
        mock.map(|p| (p.symbol(), p.basis.start_price)).collect()
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "지원하지 않는 설정 버전입니다: {}",
                self.schema_version
            ));
        }
        if self.pets.is_empty() {
            return Err("등록한 종목이 없습니다".into());
        }
        if self.pets.len() > MAX_PETS {
            return Err(format!("캐릭터는 {MAX_PETS}개까지 등록할 수 있습니다"));
        }
        for (i, pet) in self.pets.iter().enumerate() {
            // 창 이름과 메뉴 번호에 쓰므로 글자를 제한한다.
            let id_ok = (1..=32).contains(&pet.id.len())
                && pet
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
            if !id_ok || self.pets[..i].iter().any(|p| p.id == pet.id) {
                return Err(format!("캐릭터 id가 잘못됐거나 겹칩니다: {}", pet.id));
            }
            let code_ok = (1..=12).contains(&pet.symbol.len())
                && pet
                    .symbol
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
            if !code_ok {
                return Err("종목 코드는 영문, 숫자, '.', '-'로 12자 이내여야 합니다".into());
            }
            let (quotes, holdings) = (pet.quote_provider.as_str(), pet.holdings_provider());
            for name in [quotes, holdings] {
                if !matches!(name, "mock" | "toss" | "kb") {
                    return Err(format!("지원하지 않는 제공자입니다: {name}"));
                }
            }
            if (quotes == "mock") != (holdings == "mock") {
                return Err("모의 시세와 실제 평단가는 함께 쓸 수 없습니다".into());
            }
            if pet.basis.start_price <= Decimal::ZERO {
                return Err(format!("{}: 시작가는 0보다 커야 합니다", pet.symbol));
            }
            if pet.basis.currency != pet.market.currency() {
                return Err("시작가의 통화가 종목의 거래 통화와 다릅니다".into());
            }
            if pet.fixed_position.is_some_and(|(x, y)| x > 100 || y > 100) {
                return Err("고정 위치는 0~100이어야 합니다".into());
            }
            if !self.characters.contains_key(&pet.character) {
                return Err(format!("캐릭터 설정이 없습니다: {}", pet.character));
            }
        }
        self.mood.validate()?;
        if self.dream.threshold <= Decimal::ZERO {
            return Err("꿈 기준값은 0보다 커야 합니다".into());
        }
        for character in self.characters.values() {
            if !(32..=512).contains(&character.display_size) {
                return Err("표시 크기는 32~512여야 합니다".into());
            }
            for (key, clip) in character.clips() {
                if clip.path.trim().is_empty() {
                    return Err(format!("{}의 경로가 비어 있습니다", key.name()));
                }
                if clip.fps.is_some_and(|fps| !(1..=60).contains(&fps)) {
                    return Err(format!("{}의 fps는 1~60이어야 합니다", key.name()));
                }
            }
        }
        Ok(())
    }

    /// 설정을 읽는다. 파일이 없으면 기본값이고, 깨졌으면 `.bak`으로 옮기고 알림 문구를 준다.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                let notice = format!("설정 파일을 읽지 못해 기본값으로 시작합니다: {e}");
                return (Self::default(), Some(notice));
            }
        };
        let parsed = serde_json::from_str::<Self>(&text)
            .map_err(|e| e.to_string())
            .map(Self::fix_markets)
            .and_then(|s| s.validate().map(|()| s));
        match parsed {
            Ok(settings) => (settings, None),
            Err(reason) => {
                let kept = match std::fs::rename(path, path.with_extension("json.bak")) {
                    Ok(()) => "기존 파일은 settings.json.bak으로 옮겼습니다".into(),
                    Err(e) => format!("기존 파일을 옮기지 못했습니다: {e}"),
                };
                let notice =
                    format!("설정 파일에 문제가 있어 기본값으로 시작합니다. {kept} ({reason})");
                (Self::default(), Some(notice))
            }
        }
    }

    /// 예전 버전에서 국내로 저장된 미국 종목(`GOOG`처럼 영문만 있는 코드)을 바로잡는다.
    /// 국내 코드에는 항상 숫자가 있다.
    fn fix_markets(mut self) -> Self {
        for pet in &mut self.pets {
            let digits = pet.symbol.contains(|c: char| c.is_ascii_digit());
            if pet.market == Market::Kr && !digits {
                pet.market = Market::Us;
                pet.basis.currency = Market::Us.currency().into();
            }
        }
        self
    }

    /// 임시 파일에 모두 쓴 다음 교체한다.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)
        };
        write().map_err(|e| format!("설정을 저장하지 못했습니다: {e}"))
    }
}

/// 테스트마다 비어 있는 임시 폴더를 만든다.
#[cfg(test)]
pub fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("stockpet-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 설계서 5장의 예시 JSON을 그대로 읽고, 다시 써도 내용이 같아야 한다.
    #[test]
    fn design_doc_example_round_trips() {
        let doc = include_str!("../../docs/stock-pet-design.md");
        let json = doc
            .split("```json")
            .nth(1)
            .and_then(|s| s.split("```").next())
            .unwrap();
        let settings: Settings = serde_json::from_str(json).unwrap();
        settings.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );
    }

    #[test]
    fn save_load_and_recover_from_broken_file() {
        let dir = test_dir("settings");
        let path = dir.join("settings.json");
        assert_eq!(Settings::load(&path), (Settings::default(), None));

        let mut settings = Settings::default();
        settings.pets[0].basis.start_price = Decimal::new(123_456, 1);
        settings.pets[0].fixed_position = Some((0, 100));
        settings.save(&path).unwrap();
        settings.save(&path).unwrap(); // 이미 있는 파일도 교체된다
        assert_eq!(Settings::load(&path), (settings.clone(), None));

        settings.pets[0].symbol = "GOOG".into(); // 국내로 잘못 저장된 미국 종목
        settings.save(&path).unwrap();
        let fixed = Settings::load(&path).0.pets.remove(0);
        assert_eq!(fixed.market, Market::Us);
        assert_eq!(fixed.basis.currency, "USD");

        std::fs::write(&path, "{ broken").unwrap();
        let (loaded, notice) = Settings::load(&path);
        assert_eq!(loaded, Settings::default());
        assert!(notice.is_some());
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json.bak")).unwrap(),
            "{ broken"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 예전 설정의 "직전 장"은 종목의 기준을 따르는 값으로 읽는다.
    #[test]
    fn old_dream_basis_is_auto() {
        let json = r#"{"basis":"lastSession","threshold":"0.5"}"#;
        let dream: DreamConfig = serde_json::from_str(json).unwrap();
        assert_eq!(dream, DreamConfig::default());
    }

    #[test]
    fn rejects_invalid_values() {
        let broken: [fn(&mut Settings); 13] = [
            |s| s.pets[0].basis.holdings_provider = Some("toss".into()),
            |s| s.schema_version = 2,
            |s| s.pets.push(s.pets[0].clone()), // 같은 id
            |s| s.pets[0].id = "a@b".into(),
            |s| {
                let ids = 0..=MAX_PETS;
                let pet = |i| PetConfig {
                    id: format!("pet-{i}"),
                    ..s.pets[0].clone()
                };
                s.pets = ids.map(pet).collect();
            },
            |s| s.pets.clear(),
            |s| s.pets[0].symbol = "../x".into(),
            |s| s.pets[0].basis.start_price = Decimal::ZERO,
            |s| s.pets[0].basis.currency = "USD".into(),
            |s| s.pets[0].quote_provider = "other".into(),
            |s| s.characters.clear(),
            |s| s.dream.threshold = Decimal::ZERO,
            |s| s.pets[0].fixed_position = Some((0, 101)),
        ];
        let mut mixed = Settings::default();
        mixed.pets[0].quote_provider = "toss".into();
        mixed.pets[0].basis.holdings_provider = Some("kb".into());
        assert!(mixed.validate().is_ok());
        assert_eq!(mixed.kb_poll().as_secs(), 3);
        mixed.providers = serde_json::json!({ "kb": { "pollSeconds": 0 } });
        assert_eq!(mixed.kb_poll().as_secs(), 1);
        assert!(!mixed.leave_mock("kb"));
        assert_eq!(mixed.pets[0].quote_provider, "toss");
        let mut overseas = Settings::default();
        overseas.pets[0].market = Market::Us;
        overseas.pets[0].basis.currency = "USD".into();
        overseas.pets[0].basis.holdings_provider = Some("mock".into());
        assert!(overseas.leave_mock("kb"));
        assert_eq!(overseas.pets[0].holdings_provider(), "kb");
        assert!(overseas.validate().is_ok());
        assert!(Settings::default().validate().is_ok());
        for change in broken {
            let mut settings = Settings::default();
            change(&mut settings);
            assert!(settings.validate().is_err());
        }
    }
}
