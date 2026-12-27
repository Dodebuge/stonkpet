# StockPet 설계서

- 버전: 0.5
- 작성일: 2026-12-24
- 용도: Claude Code(CLI)가 이 문서를 읽고 단계별로 구현한다.
- 대상 OS: Windows 10/11, macOS, Ubuntu 22.04 이상
- 기술 스택: Tauri 2, Rust(로직·통신·창 제어), TypeScript + Vite(그림·설정 화면)

## 0. Claude Code 작업 규칙

구현하는 동안 아래 규칙을 항상 지킨다.

1. **한 번에 한 단계(M0~M5)만 구현한다.** 완료 조건을 확인하고 결과를 보고한 뒤, 사용자 승인을 받고 다음 단계로 간다.
2. **주문 기능을 만들지 않는다.** 매수·매도·정정·취소 API는 호출 코드, 인터페이스, 주석 예제까지 모두 금지한다.
3. **API 스펙을 추측하지 않는다.** 이 문서에 "미확인"으로 적힌 항목은 공식 문서를 확인하거나 사용자에게 묻는다. 특히 KB증권은 9.2의 선행 조건을 만족하기 전에는 구현하지 않는다.
4. **키, 토큰, 계좌번호를 요구하거나 출력하지 않는다.** 사용자가 앱 설정 화면에서 직접 입력한다. 코드, 테스트, 로그, 커밋에 실제 값을 넣지 않는다.
5. `stockpet-core` 크레이트는 Tauri, 네트워크, 파일 시스템, 현재 시각에 의존하지 않는다. 시각과 난수는 인자로 받는다.
6. 가격과 등락률은 `rust_decimal::Decimal`을 쓴다. `f32`, `f64`와 JavaScript `number`로 계산하지 않는다. 화면에는 서식을 맞춘 문자열만 보낸다.
7. Core 로직은 테스트를 함께 작성하고, 단계를 마칠 때 `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, `npm run build`가 모두 통과해야 한다.
8. 외부 패키지는 꼭 필요할 때만 쓰고, 추가할 때 이유를 보고한다.
9. OS마다 다른 코드는 `platform` 모듈 안에만 둔다. 실행해 보지 않은 OS를 동작한다고 보고하지 않는다.
10. 운영 코드에서 `unwrap()`과 `expect()`로 오류를 넘기지 않는다. 앱 시작에 꼭 필요한 초기화는 예외로 한다.
11. 문서와 다르게 구현해야 하면 먼저 이유를 설명하고, 승인되면 이 문서도 함께 고친다.

## 1. 개요

Windows, macOS, Ubuntu의 바탕화면 위에 사는 캐릭터가, 사용자가 등록한 종목의 **기준가 대비 등락률**에 따라 일곱 가지 기분으로 움직이고, 장이 마감되면 잠들어 행복한 꿈이나 악몽을 꾼다. 기준가는 사용자가 입력한 시작가이거나, 계좌를 연결한 경우 보유 종목의 평단가다.

### 범위

| 포함 | 제외 |
|---|---|
| 종목과 시작가 등록 | 주문, 정정, 취소 |
| 토스증권, KB증권 시세 | 매매 신호, 종목 추천 |
| 계좌 연결 후 평단가 조회 | 보유 수량, 평가 금액, 총자산 표시 |
| 사용자가 지정한 이미지로 캐릭터 구성 | 이미지 생성, 편집 |
| 드래그, 낙하, 걷기, 잠자기 | 모바일, 웹 버전 |

### 성공 기준

- 새 시세를 받은 뒤 1초 안에 기분이 바뀐다.
- 대기 상태에서 CPU 평균 2% 이하, 메모리 300MB 이하 (2마리 기준. 3마리는 약 350MB. 웹뷰 프로세스 포함 목표치. M1에서 OS별 실측 후 조정).
- 네트워크가 끊겨도 죽지 않고, 복구되면 조작 없이 다시 연결된다.
- API 키나 이미지가 없어도 모의 시세와 내장 임시 그림으로 전체 동작을 볼 수 있다.

## 2. 기분 규칙

### 2.1 등락률

```text
등락률(%) = (현재가 - 기준가) / 기준가 × 100
```

당일 등락률이 아니라 **기준가를 정한 시점부터의 누적 등락률**이다. 따라서 장이 바뀌어도 초기화되지 않는다.

### 2.2 구간

| 기분 | 코드 | 등락률 r | 움직임 |
|---|---|---|---|
| 광기 | `Frenzy` | r ≥ +10% | 매우 빠르게 뛰어다님 |
| 즐거움 | `Joy` | +5% ≤ r < +10% | 폴짝거리며 빠르게 걷기 |
| 건강 | `Healthy` | +0.5% ≤ r < +5% | 활기차게 걷기 |
| 평온 | `Calm` | -0.5% < r < +0.5% | 앉아 있기, 가끔 산책 |
| 우울 | `Gloomy` | -5% < r ≤ -0.5% | 느리게 걷기, 자주 멈춤 |
| 절규 | `Scream` | -10% < r ≤ -5% | 제자리에서 떨기, 짧게 달리기 |
| 환자 | `Patient` | r ≤ -10% | 거의 누워 있음, 걷지 않음 |

`평온`은 -0.5%와 +0.5% 사이의 빈 구간을 채우기 위해 추가했다. 기준가를 등록한 직후 상태이기도 하다.

### 2.3 경계에서 깜빡임 방지

등락률이 +5% 근처에서 오르내리면 건강과 즐거움이 계속 바뀐다. 그래서 **들어갈 때는 표의 기준을 그대로 쓰고, 나갈 때는 0.2%p 여유**를 둔다. 예를 들어 즐거움은 +5.0%에 시작되고 +4.8% 아래로 내려가야 건강으로 돌아간다.

```rust
use rust_decimal::Decimal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood { Patient, Scream, Gloomy, Calm, Healthy, Joy, Frenzy }

impl Mood {
    fn level(self) -> i8 {
        match self {
            Mood::Patient => -3, Mood::Scream => -2, Mood::Gloomy => -1, Mood::Calm => 0,
            Mood::Healthy => 1, Mood::Joy => 2, Mood::Frenzy => 3,
        }
    }

    fn from_level(level: i8) -> Self {
        match level {
            ..=-3 => Mood::Patient, -2 => Mood::Scream, -1 => Mood::Gloomy, 0 => Mood::Calm,
            1 => Mood::Healthy, 2 => Mood::Joy, 3.. => Mood::Frenzy,
        }
    }
}

pub struct MoodClassifier {
    pub thresholds: [Decimal; 3], // 오름차순. 기본값 [0.5, 5, 10]
    pub hysteresis: Decimal,      // 기본값 0.2
}

impl MoodClassifier {
    pub fn next(&self, current: Mood, change_percent: Decimal) -> Mood {
        let c = current.level();
        if change_percent >= Decimal::ZERO {
            Mood::from_level(self.magnitude_level(change_percent, c.max(0)))
        } else {
            Mood::from_level(-self.magnitude_level(-change_percent, (-c).max(0)))
        }
    }

    fn magnitude_level(&self, magnitude: Decimal, current_level: i8) -> i8 {
        for (level, enter) in [(3, self.thresholds[2]), (2, self.thresholds[1]), (1, self.thresholds[0])] {
            let limit = if current_level >= level { enter - self.hysteresis } else { enter };
            if magnitude >= limit {
                return level;
            }
        }
        0
    }
}
```

- 앱을 시작할 때와 기준가가 바뀔 때는 `current`를 `Calm`으로 두고 다시 계산한다.
- 설정 검증: 임계값은 정확히 3개이고 0보다 크며 오름차순이어야 한다. `hysteresis`는 0 이상이면서 첫 임계값과 각 임계값 간격보다 작아야 한다.
- 등락률은 반올림하지 않은 값으로 판정한다. 반올림은 화면에 표시할 때만 한다.

### 2.4 장 마감: 수면과 꿈

장이 마감되면 캐릭터는 기분과 관계없이 잠든다. 어떤 꿈을 꾸는지는 아래 등락률 d로 정한다.

| 꿈 | 코드 | 조건 | 표현 |
|---|---|---|---|
| 행복한 꿈 | `Happy` | d ≥ +0.5% | 웃으며 자기, 하트나 별이 뜬 꿈 풍선 |
| 꿈 없는 잠 | `Plain` | -0.5% < d < +0.5% | 조용히 자기 |
| 악몽 | `Nightmare` | d ≤ -0.5% | 뒤척임, 식은땀, 먹구름 꿈 풍선 |

d의 기준은 `dream.basis`로 고른다.

| 설정값 | 기준 |
|---|---|
| `auto` (기본) | 기준가 방식이 평단가면 마감 가격을 평단가와 비교. 시작가면 직전 장 등락률(마지막으로 끝난 거래일 종가를 그 전 거래일 종가와 비교) |
| `average` | 기준가 방식과 관계없이 마감 가격을 평단가와 비교 |

예전 설정값 `lastSession`은 `auto`로 읽는다. 평단가 기준 종목은 항상 평단가로 꿈을 정한다.

- 장이 마감될 때 **한 번 정하고 다음 장이 시작될 때까지 유지한다.** 시간외 가격이 움직여도 꿈은 바뀌지 않는다.
- 앱을 장 마감 중에 켜거나, 자는 동안 종목·꿈 기준·평단가가 바뀌면 다시 정한다.
- 필요한 값을 얻지 못하면 평단가 대신 직전 장 등락률을 쓰고, 그것도 얻지 못하면 `Plain`으로 둔다. 값을 얻으면 그때 정한다.
- 주말과 휴장일에도 마지막 거래일을 기준으로 계속 잔다.
- 경계가 0.5%로 정해져 있고 한 번만 판정하므로 2.3의 여유값은 적용하지 않는다.

**장 마감의 기준은 정규장이다.** 국내는 09:00~15:30, 미국은 `regularMarket`이며 `ui.openSessions`를 `all`로 바꾸면 시간외 거래도 장중으로 본다. 미국은 데이마켓까지 합치면 거의 하루 종일 열려 있어서, `all`이면 캐릭터가 자는 시간이 매우 짧아진다.

## 3. 기준가

### 3.1 방식

| 방식 | 설정값 | 기준가 |
|---|---|---|
| 시작가 (기본) | `manual` | 사용자가 입력한 가격. "현재가로 채우기" 버튼 제공 |
| 평단가 | `average` | 연결한 계좌에서 조회한 평균 매입가 |

- 두 방식 모두 2장의 규칙을 똑같이 쓴다. 우클릭 메뉴에서 언제든 전환할 수 있다.
- 시작가는 종목의 거래 통화로 입력한다. 미국 주식은 달러이며 환율은 계산하지 않는다.
- 시작가는 0보다 커야 한다.

### 3.2 평단가 조회

- 앱 시작 시, 이후 5분마다, 사용자가 "지금 새로고침"을 누를 때 조회한다.
- 조회에 실패하면 마지막으로 성공한 값을 계속 쓰고 말풍선에 조회 시각을 표시한다.
- 조회는 성공했지만 해당 종목이 없으면(전량 매도 등) 저장된 시작가로 전환하고 한 번 알린다. 시작가도 없으면 입력을 요청한다.
- **조회 실패와 미보유를 반드시 구분한다.** 오류를 미보유로 처리하면 기준가가 잘못 바뀐다.
- 같은 종목을 두 증권사에 보유해도 합산하지 않는다. 사용자가 고른 증권사 값을 쓴다.
- 수수료와 세금은 반영하지 않으므로 증권사 앱의 수익률과 조금 다를 수 있다.

### 3.3 액면분할 대응

분할이나 병합이 일어나면 직접 입력한 시작가가 맞지 않게 된다. 마지막으로 저장한 가격과 새 가격의 차이가 45% 이상이면 "액면분할이나 병합이 있었는지 확인하고 시작가를 수정하세요"라고 알린다. 실제 급등락일 수도 있으므로 시작가를 자동으로 바꾸지는 않는다. 마지막 가격은 `settings.json`과 같은 폴더의 `last-price.json`에 저장하며, 모의 시세에서는 확인하지 않는다.

## 4. 이미지

### 4.1 권장 장수

**권장안(83장)으로 시작한다.** 그림이 부족하면 최소안으로도 모든 기분이 구분된다.

| 구성 | 기분별 대기 | 걷기 | 공통 동작 | 합계 |
|---|---|---|---|---|
| 최소 | 7종 × 4장 = 28 | 없음 (대기 그림을 위아래로 흔들며 이동) | 11 | **39장** |
| **권장** | 아래 표 = 40 | 3종 = 20 | 23 | **83장** |
| 풍부 | 7종 × 8장 = 56 | 7종 × 8장 = 56 | 23 | **135장** |

권장안의 상세 구성:

| 동작 | 장수 | 재생 속도(fps) | 비고 |
|---|---|---|---|
| 광기 대기 | 8 | 14 | 가장 과장된 동작 |
| 즐거움 대기 | 8 | 10 | |
| 건강 대기 | 6 | 8 | |
| 평온 대기 | 4 | 4 | 숨쉬기, 눈 깜빡임 |
| 우울 대기 | 4 | 4 | |
| 절규 대기 | 6 | 12 | 떨림 |
| 환자 대기 | 4 | 3 | |
| 걷기 A (평온, 건강) | 6 | 8 | |
| 걷기 B (즐거움, 광기) | 8 | 12 | 뛰기 |
| 걷기 C (우울, 절규) | 6 | 6 | 환자는 걷지 않으므로 불필요 |
| 잠자기: 행복한 꿈 | 4 | 2 | 장 마감 |
| 잠자기: 꿈 없는 잠 | 4 | 2 | 장 마감 |
| 잠자기: 악몽 | 4 | 4 | 장 마감. 뒤척임이 보이도록 조금 빠르게 |
| 집힘 | 2 | 6 | 드래그 중 |
| 낙하 | 2 | 8 | |
| 착지 | 3 | 10 | 한 번만 재생 |
| 연결 이상 | 4 | 4 | 두리번거림, 물음표 |

공통 동작 최소안 11장: 잠자기 3종 × 2장, 집힘 2, 낙하 1, 연결 이상 2. 착지는 생략한다.

### 4.2 이미지 규격

- 투명 배경 PNG, 256×256픽셀 권장. 화면에는 기본 128 크기로 표시하므로 고해상도 모니터에서도 흐려지지 않는다.
- 모든 프레임에서 발 위치를 같은 높이에 맞춘다. 다르면 캐릭터가 떨려 보인다.
- 오른쪽을 보는 그림만 준비한다. 왼쪽은 좌우를 뒤집어 표시한다.
- PNG 연속 이미지: 폴더 안의 `*.png`를 **자연 정렬**(`2.png`가 `10.png`보다 먼저) 순서로 재생한다.
- GIF: 파일 하나를 지정한다. 투명도가 거칠게 보일 수 있어 PNG를 권장한다. Rust의 `image` 크레이트로 완성된 프레임을 풀어서 PNG와 같은 방식으로 재생한다. 일부만 바뀌는 GIF에서 잔상이 남지 않는지 테스트한다.
- 안전 한도: 동작당 60장, 한 변 1024픽셀. 넘으면 불러오지 않고 이유를 알린다.

### 4.3 이미지 경로 설정

이미지 위치는 코드에 넣지 않고 설정 파일의 `characters`에 저장한다. 설정 화면에서 폴더나 파일을 골라 바꿀 수 있다.

- 허용 경로: 절대 경로, 홈 폴더(`~/Pictures/...`), 상대 경로. 구분자는 모든 OS에서 `/`를 쓸 수 있다.
- 상대 경로는 그 캐릭터의 `basePath`를 기준으로 한다. `basePath`가 상대 경로면 `settings.json`이 있는 폴더를 기준으로 한다.
- 여러 기분이 같은 경로를 가리켜도 된다. 같은 이미지는 메모리에 한 번만 올린다.
- 경로를 저장하면 앱을 다시 시작하지 않아도 새 이미지로 바뀐다. 새 이미지가 모두 정상적으로 열린 뒤에 교체하고, 실패하면 기존 이미지를 유지한다.
- 이미지는 Rust가 읽고 검증한 뒤 앱 전용 URI 스킴(`register_uri_scheme_protocol`)으로 화면에 넘긴다. 웹뷰에는 파일 시스템 접근 권한을 주지 않고, 주소에는 파일 경로가 아닌 내부 ID만 쓴다.
- 동작마다 불투명한 영역을 표시한 저해상도 마스크를 함께 만든다. 8장의 클릭 통과 판정에 쓴다.

그림이 없을 때 찾는 순서:

1. `walk.<기분>` → 같은 기분의 `idle`을 흔들며 이동
2. `idle.<기분>` → `idle.calm` → 내장 임시 그림
3. `sleep.happy`, `sleep.nightmare` → `sleep.plain` 위에 내장 꿈 풍선 표시
4. 그 밖의 공통 동작 → `idle.calm` → 내장 임시 그림 (`land`는 없으면 건너뜀)

내장 임시 그림은 원과 간단한 표정을 코드로 그리고 기분 이름을 함께 표시한다. 기존 캐릭터를 흉내 내지 않는다.

저장소에는 직접 만들었거나 사용 허가를 받은 그림만 넣는다. 사용자가 지정한 이미지 폴더는 커밋하지 않는다.

## 5. 설정 파일

위치: Tauri의 `app_config_dir()` 아래 `settings.json`. 앱 식별자는 `dev.stockpet.desktop`이다.

| OS | 경로 |
|---|---|
| Windows | `%APPDATA%/dev.stockpet.desktop/settings.json` |
| macOS | `~/Library/Application Support/dev.stockpet.desktop/settings.json` |
| Ubuntu | `~/.config/dev.stockpet.desktop/settings.json` |

```json
{
  "schemaVersion": 1,
  "pets": [
    {
      "id": "pet-1",
      "market": "kr",
      "symbol": "005930",
      "character": "my-pet",
      "quoteProvider": "mock",
      "basis": {
        "mode": "manual",
        "startPrice": "70000",
        "currency": "KRW",
        "holdingsProvider": null
      }
    }
  ],
  "mood": {
    "thresholds": ["0.5", "5", "10"],
    "hysteresis": "0.2"
  },
  "dream": {
    "basis": "auto",
    "threshold": "0.5"
  },
  "characters": {
    "my-pet": {
      "basePath": "~/Pictures/StockPet",
      "displaySize": 128,
      "idle": {
        "frenzy":  { "path": "frenzy",  "fps": 14 },
        "joy":     { "path": "joy",     "fps": 10 },
        "healthy": { "path": "healthy", "fps": 8 },
        "calm":    { "path": "calm",    "fps": 4 },
        "gloomy":  { "path": "gloomy",  "fps": 4 },
        "scream":  { "path": "scream",  "fps": 12 },
        "patient": { "path": "patient", "fps": 3 }
      },
      "walk": {
        "calm":    { "path": "walk-a", "fps": 8 },
        "healthy": { "path": "walk-a", "fps": 8 },
        "joy":     { "path": "walk-b", "fps": 12 },
        "frenzy":  { "path": "walk-b", "fps": 14 },
        "gloomy":  { "path": "walk-c", "fps": 6 },
        "scream":  { "path": "walk-c", "fps": 10 }
      },
      "sleep": {
        "happy":     { "path": "sleep-happy",     "fps": 2 },
        "plain":     { "path": "sleep-plain",     "fps": 2 },
        "nightmare": { "path": "sleep-nightmare", "fps": 4 }
      },
      "common": {
        "drag":     { "path": "drag",     "fps": 6 },
        "fall":     { "path": "fall",     "fps": 8 },
        "land":     { "path": "land",     "fps": 10 },
        "confused": { "path": "confused.gif" }
      }
    }
  },
  "providers": {
    "toss": { "holdingsRefreshSeconds": 300 },
    "kb": {
      "pollSeconds": 3,
      "holdingsRefreshSeconds": 300
    }
  },
  "ui": {
    "colorScheme": "kr",
    "hidePrices": false,
    "openSessions": "regular",
    "startAtLogin": false,
    "placement": "auto"
  }
}
```

- 가격과 비율은 정밀도를 지키기 위해 문자열로 저장한다.
- `pets`의 `id`는 서로 달라야 하고 영문, 숫자, `-`, `_`만 쓴다. 여러 캐릭터가 같은 `characters` 항목을 쓸 수 있다.
- `startAtLogin`은 OS에 실제로 등록된 상태가 우선한다.
- PNG 폴더의 `fps` 기본값은 8이다. GIF는 `fps`가 없으면 파일에 든 재생 시간을 쓴다.
- 저장할 때는 임시 파일에 쓴 다음 교체한다. 파일이 깨졌으면 `.bak`으로 옮기고 기본값으로 시작한 뒤 알린다.
- `placement`는 `auto`(돌아다님) 또는 `fixed`(고정 모드, 8장)다.
- `pets`의 `fixedPosition`(선택)은 고정 모드에서 처음 놓을 자리다. 작업 영역의 `[가로, 세로]` 백분율(0~100)이며 `[0, 100]`은 왼쪽 아래다. 사용자가 끌어 옮기면 앱을 다시 켜거나 값을 바꿀 때까지 놓은 자리에 둔다. 없으면 OS가 정한 자리에 둔다.
- `quoteProvider`와 `holdingsProvider`는 따로 고른다. 예: 시세는 토스, 평단가는 KB. `holdingsProvider`가 null이면 `quoteProvider`와 같은 곳을 쓴다. 증권사를 연결하면 모의 시세를 쓰던 캐릭터를 그 증권사로 바꾸고, 고른 증권사의 키가 없으면 키가 있는 증권사를 대신 쓴다. 모의 시세와 실제 평단가는 섞지 않는다.
- API 키, 토큰, 계좌번호, 조회한 평단가는 이 파일에 저장하지 않는다.

## 6. 구조

```mermaid
flowchart LR
    Q["시세 제공자<br/>Mock / Toss / KB"] -->|Quote| H["QuoteHub<br/>종목별 최신값"]
    A["보유종목 제공자<br/>Mock / Toss / KB"] -->|평단가| B[BasisResolver]
    S["settings.json<br/>시작가"] --> B
    H --> E["MoodClassifier"]
    B -->|기준가| E
    B -->|평단가| D[DreamResolver]
    C["장 운영 시간<br/>일봉 종가"] --> D
    D -->|Dream| P
    E -->|Mood| P["PetController<br/>행동 상태 머신"]
    I["CharacterLoader<br/>이미지 경로"] --> W[PetWindow]
    P --> W
    U[마우스] --> P
```

- 시세 계층은 캐릭터를 모르고, 캐릭터 계층은 증권사를 모른다.
- 체결이 몰려도 종목별 최신값만 남기고, 0.25초마다 기분을 계산한다.

### 역할 분담

| Rust | TypeScript (웹뷰) |
|---|---|
| 시세, 기준가, 기분, 꿈, 행동 상태 머신 | 전달받은 그림을 캔버스에 재생 |
| 창 이동, 드래그 추적, 낙하 물리 | 말풍선, 설정 화면 |
| 증권사 통신, 키 보관, 파일 읽기 | 마우스 누름과 놓음 전달 |

웹뷰는 증권사와 직접 통신하지 않는다. 창 위치도 Rust의 이동 루프가 직접 바꾼다. 매 프레임 웹뷰와 메시지를 주고받으면 움직임이 끊기기 때문이다. 이동 루프는 걷기, 드래그, 낙하 중에만 초당 60회 돌고, 멈춰 있을 때는 쉰다.

### 프로젝트 구성

```text
stockpet/
├─ CLAUDE.md                     # 0장의 규칙을 옮겨 적는다
├─ Cargo.toml                    # 워크스페이스
├─ package.json
├─ docs/
│  ├─ stock-pet-design.md        # 이 문서
│  ├─ platform-results.md        # M0 시험 결과
│  └─ kb-api/                    # 사용자가 넣는 KB 공식 문서. git 제외
├─ crates/
│  ├─ stockpet-core/             # 순수 로직
│  └─ stockpet-providers/        # Mock, Toss, KB
├─ src-tauri/                    # 창, 트레이, 설정, 키 저장, 이미지
│  ├─ capabilities/              # pet.json, settings.json
│  └─ src/platform/              # windows.rs, macos.rs, linux.rs
├─ src/                          # TypeScript: pet, settings
└─ .github/workflows/ci.yml      # Windows, Ubuntu 빌드 (macOS는 당분간 제외)
```

프런트엔드 프레임워크는 쓰지 않는다. 화면이 두 개뿐이라 TypeScript만으로 충분하다.

### 주요 타입

```rust
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Market { Kr, Us }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Symbol { pub market: Market, pub code: String }

#[derive(Clone, Debug)]
pub struct Quote { pub symbol: Symbol, pub price: Decimal, pub currency: String, pub at: DateTime<Utc> }

#[derive(Clone, Debug)]
pub struct AverageCost { pub symbol: Symbol, pub average_price: Decimal, pub currency: String }

#[derive(Clone, Debug)]
pub struct DailyClose { pub trading_date: NaiveDate, pub close: Decimal }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dream { Nightmare, Plain, Happy }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState { Connecting, Live, Reconnecting, ActionRequired }

pub enum ProviderEvent { Quote(Quote), State(ConnectionState), Rejected(Symbol) }

#[async_trait]
pub trait QuoteProvider: Send + Sync {
    fn supported_markets(&self) -> &[Market];
    /// 취소될 때까지 실행한다. 종목 목록이 바뀌면 `symbols`로 전달된다.
    async fn run(
        &self,
        symbols: watch::Receiver<Vec<Symbol>>,
        events: mpsc::Sender<ProviderEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError>;
    /// 화면에 보여 줄 종목명. 제공하지 않으면 `None`.
    async fn name(&self, symbol: &Symbol) -> Result<Option<String>, ProviderError>;
}

#[async_trait]
pub trait HoldingsProvider: Send + Sync {
    /// 조회 실패는 `Err`, 미보유는 결과 목록에 없는 것으로 구분한다.
    async fn average_costs(&self, market: Market) -> Result<Vec<AverageCost>, ProviderError>;
}

#[async_trait]
pub trait DailyCloseProvider: Send + Sync {
    /// 끝난 거래일의 종가를 최신순으로 반환한다. 진행 중인 거래일은 제외한다.
    async fn recent_closes(&self, symbol: &Symbol, count: usize) -> Result<Vec<DailyClose>, ProviderError>;
}

#[async_trait]
pub trait MarketCalendar: Send + Sync {
    /// 설정의 openSessions에 따라 정규장 또는 전체 세션으로 판단한다.
    async fn is_open(&self, market: Market, now: DateTime<Utc>) -> Result<bool, ProviderError>;
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("network error")]
    Network,
    #[error("authentication failed")]
    Unauthorized,
    #[error("access denied")]
    Forbidden,
    #[error("rate limited")]
    RateLimited { retry_after: Option<std::time::Duration> },
    #[error("unexpected response")]
    InvalidResponse,
    #[error("unknown symbol")]
    UnknownSymbol,
    /// 장이 막 끝나 종가가 아직 확정되지 않았다.
    #[error("not ready yet")]
    NotReady,
    /// 사용자가 계좌를 골라야 한다.
    #[error("account not selected")]
    AccountRequired,
}
```

토스는 WebSocket, KB는 주기적 REST 조회로 구현 방식이 다르지만 둘 다 `run`으로 감싸서 나머지 코드는 차이를 모르게 한다. 현재가와 기준가의 통화가 다르면 계산하지 않고 오류를 표시한다.

## 7. 행동 상태 머신

기분과 행동은 별도 축이다. 상태 머신은 행동을 정하고, 기분은 그 행동의 그림, 속도, 걷는 빈도를 정한다.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Walk: 무작위 시간 경과 (환자 제외)
    Walk --> Idle: 목적지 도착 또는 환자로 변경
    Idle --> Sleep: 장 마감
    Walk --> Sleep: 장 마감
    Sleep --> Idle: 장 시작
    Idle --> Confused: 연결 이상
    Walk --> Confused: 연결 이상
    Confused --> Idle: 연결 복구
    Idle --> Drag: 집기
    Walk --> Drag: 집기
    Sleep --> Drag: 집기
    Confused --> Drag: 집기
    Drag --> Fall: 놓기
    Fall --> Drag: 다시 집기
    Fall --> Land: 바닥 도착
    Land --> Drag: 집기
    Land --> Idle: 재생 완료
```

| 기분 | 걷는 속도(논리 픽셀/초) | 다음 걷기까지 대기 |
|---|---|---|
| 광기 | 220 | 0.5~2초 |
| 즐거움 | 130 | 2~5초 |
| 건강 | 80 | 4~10초 |
| 평온 | 50 | 10~25초 |
| 우울 | 25 | 15~40초 |
| 절규 | 160 (짧은 거리) | 3~8초 |
| 환자 | 0 | 걷지 않음 |

- 장이 닫혀 있으면 연결 이상보다 `Sleep`을 우선한다.
- `Sleep`의 그림은 기분이 아니라 꿈(2.4)이 정한다.
- 자는 캐릭터를 집어 옮기면 잠깐 깼다가, 착지 후 `Idle`을 거쳐 다시 잠든다. 꿈은 바뀌지 않는다.
- 장이 시작되면 깨어나 최신 시세로 기분을 다시 계산한다.
- 기분이 바뀌면 다음 프레임부터 새 그림을 쓰고, 말풍선으로 "건강 → 즐거움 (+5.1%)"을 3초간 보여 준다.

## 8. 화면

### 창

- 창 옵션: `decorations: false`, `transparent: true`, `alwaysOnTop: true`, `skipTaskbar: true`, `resizable: false`, `shadow: false`.
- 화면 전체를 덮지 않고 캐릭터 크기의 작은 창을 옮긴다. 말풍선은 별도 창으로 띄운다.
- 창 위치는 물리 픽셀로 다루고, 속도와 크기는 현재 모니터의 배율을 곱해 계산한다.
- 바닥은 모니터 작업 영역의 아래쪽이다. 모니터가 분리되면 주 모니터로 옮긴다.
- 중복 실행은 `tauri-plugin-single-instance`로 막는다.
- 캐릭터마다 창(`pet:<id>`)을 하나씩 만들고, 말풍선 창은 하나를 함께 쓴다. 알림이 겹치면 차례대로 보여 준다.
- 캐릭터는 **3마리까지**다. 메모리 목표 300MB를 지키는 것은 2마리까지지만, 사용자 요청으로 약 350MB를 쓰는 3마리까지 허용한다 (`docs/platform-results.md`).
- 전체 화면 앱이 있는 모니터의 캐릭터는 숨긴다(Windows). 제목 표시줄 없이 모니터를 모두 덮은 창을 전체 화면으로 본다.

### 드래그

`start_dragging()`은 OS가 이동을 맡아서 던진 속도를 알기 어렵다. 대신 직접 구현한다.

1. 웹뷰가 `pointerdown`에서 포인터를 캡처하고 Rust에 시작을 알린다.
2. Rust 이동 루프가 `cursor_position()`을 읽어 창을 따라 움직인다.
3. `pointerup`을 받으면 마지막 0.1초의 이동량으로 던진 속도를 구하고 낙하로 바꾼다. `pointercancel`이나 포커스 상실도 놓은 것으로 처리한다.

### 클릭 통과

웹뷰 창은 투명한 부분도 클릭을 가로막는다. 커서가 창 위에 있는 동안 0.05초마다 위치를 확인해, 4.3의 마스크에서 투명한 곳이면 `set_ignore_cursor_events(true)`, 캐릭터 위면 `false`로 바꾼다. 통과 상태에서는 웹뷰가 마우스 이벤트를 받지 못하므로 **판정은 반드시 Rust에서 한다.** 드래그 중에는 바꾸지 않는다.

"방해 금지"는 항상 통과 상태로 두는 것이며, 해제는 트레이 메뉴에서 한다.

### OS별 주의점

| OS | 주의점 | 대응 |
|---|---|---|
| Windows | 투명 창을 만들 때 흰 화면이 번쩍일 수 있음 | 숨긴 상태로 만들고 첫 그림이 준비되면 표시. 부족하면 `no_redirection_bitmap` 시험 |
| macOS | 투명 창에 비공개 API가 필요해 App Store에 올릴 수 없음 | `macOSPrivateApi: true`와 `macos-private-api` 기능 사용. App Store 외부로 배포 |
| macOS | `skipTaskbar` 미지원 | `ActivationPolicy::Accessory`로 Dock 아이콘 숨김 |
| Ubuntu | Wayland에서 창 위치 지정, 항상 위, 커서 위치 조회가 지원되지 않음 | GTK 초기화 전에 `GDK_BACKEND=x11`을 설정해 XWayland로 실행. 사용자가 이미 지정한 값은 유지 |
| Ubuntu | X11에서도 항상 위는 창 관리자에 따라 다름 | M0에서 확인 |
| Ubuntu | 트레이 아이콘의 클릭 이벤트가 오지 않음 | 모든 기능을 트레이 **메뉴**에 넣음 |

### 고정 모드

M0에서 위치 이동이나 항상 위가 안 되는 환경은 **고정 모드**로 실행한다. 캐릭터가 창 안에서만 움직이고 창은 OS의 기본 방식으로 옮긴다. 창을 옮길 수 있는 환경에서 사용자가 고정 모드를 고르면 직접 끌어 옮기고, 놓은 자리에 그대로 둔다. 걷기와 낙하는 제자리 동작으로 바꾸고, 기분·꿈·말풍선은 그대로 동작한다. 자동 전환할 때는 이유를 한 번 알린다.

### 조작

| 입력 | 동작 |
|---|---|
| 마우스 올리기 | 종목명, 현재가, 기준가와 방식, 등락률, 시세 시각 표시 |
| 자는 동안 마우스 올리기 | "행복한 꿈 (직전 장 +2.3%)"처럼 꿈과 그 기준 표시 |
| 왼쪽 드래그 | 집어서 옮기기. 놓으면 던진 속도로 낙하 |
| 오른쪽 클릭 | 기준 전환(시작가/평단가), 기분 미리보기, 방해 금지, 설정, 종료 |

- **기분 미리보기**는 일곱 가지 기분, 세 가지 잠, 공통 동작을 강제로 재생해, 지정한 이미지를 시세와 상관없이 확인하는 기능이다.
- `hidePrices`를 켜면 가격과 기준가를 숨기고 등락률만 표시한다.
- 색상은 국내 관례(상승 빨강, 하락 파랑)가 기본이고 미국식으로 바꿀 수 있다.
- 연결이 끊기면 말풍선에 "지연됨"을 표시한다.

### 설정 화면

1. **종목**: 시장, 종목 코드, 시세 제공자, 기준 방식, 시작가
2. **이미지**: 동작별 경로 선택, 미리보기, 장수와 오류 표시
3. **증권사**: 키 입력, 연결 시험, 계좌 선택, 연결 해제
4. **일반**: 꿈 기준, 장 마감 기준(정규장/전체), 색상, 가격 숨기기, 자동 실행

## 9. 증권사 연동

### 9.1 토스증권

공식 문서에서 확인한 내용이다. 구현 직전에 최신 명세로 다시 확인한다.

| 기능 | 호출 |
|---|---|
| 토큰 | `POST /oauth2/token` (폼 전송, `grant_type=client_credentials`) |
| 현재가 | `GET /api/v1/prices?symbols=...` |
| 종목명 | `GET /api/v1/stocks?symbols=...` |
| 일봉 | `GET /api/v1/candles` (`interval=1d`). 직전 장 등락률 계산용 |
| 장 운영 시간 | `GET /api/v1/market-calendar/KR`, `/US` (직전·당일·다음 영업일 반환) |
| 계좌 | `GET /api/v1/accounts` |
| 보유 종목 | `GET /api/v1/holdings` + `X-Tossinvest-Account` 헤더 |
| 실시간 | `wss://openapi-ws.tossinvest.com/ws/v1` |

- REST 주소는 `https://openapi.tossinvest.com`이고, 모든 호출과 WebSocket 연결에 `Authorization: Bearer <토큰>`을 붙인다.
- 평단가는 보유 종목 항목의 `averagePurchasePrice`이며 **거래 통화 기준**이다.
- 미국 장 세션은 `dayMarket`, `preMarket`, `regularMarket`, `afterMarket`이고 휴장일에는 모두 null이다. 시각은 한국 시간이다.
- 국내 달력은 KRX와 NXT 통합 기준이다. 정규장은 `integrated.regularMarket`의 `startTime`, `endTime`이고 휴장이면 null이다 (2026-12-25 공식 명세 확인).
- 국내 일봉 종가가 정규장 기준인지 NXT를 포함하는지는 공식 명세에 없어 **미확인**이다. 우선 장 마감 1분 뒤의 당일 봉을 끝난 것으로 보고, 장 마감 뒤 실제 응답으로 확인해 조정한다.

구독 요청과 체결 메시지 예시:

```json
[{"id":"req-1"},{"type":"trade:kr","codes":["005930"]},{"type":"trade:us","codes":["AAPL"]}]
```

```json
{"type":"message","topic":"trade:us:AAPL","data":{"price":"243.26","volume":"8","timestamp":"2026-06-18T23:30:00.000+09:00","currency":"USD"}}
```

| 제약 | 구현 |
|---|---|
| 유효 토큰은 클라이언트당 1개. 새로 발급하면 이전 토큰이 무효 | 토큰은 한 곳에서만 발급하고 시세와 계좌 조회가 함께 쓴다. 동시에 만료돼도 재발급은 한 번만 한다 |
| 등록하지 않은 IP는 403 | 재시도하지 않고 허용 IP 확인을 안내 |
| 계정당 동시 연결 2개 | 앱 전체에서 연결 1개만 사용 |
| 구독 배열이 기존 구독 전체를 교체 | 항상 전체 목록 전송. 연결당 100개, 초당 5회 이내 |
| 180초간 보낸 메시지가 없으면 종료 | 60초마다 텍스트 `PING` 전송 |
| 구독 직후 스냅샷 없음, 메시지 누락 가능 | 구독 확인 뒤 REST로 현재가 조회. 이후 60초마다 보정. 시각이 더 최신인 값만 반영 |

### 9.2 KB증권

KB의 개인용 Open API는 2026년 7월 오픈베타로 시작됐다. 아래 내용은 2026-12-25에 포털의 API문서(Excel, JSON), 오류코드 목록과 포털이 연결한 공식 예제 저장소에서 확인했다. 내려받은 문서는 `docs/kb-api/`(git 제외)에 둔다.

| 항목 | 확인한 내용 |
|---|---|
| 포털 | `https://openapi.kbsec.com`, 예제 `https://github.com/kbsecurities/kb-openapi` |
| 기본 주소 | `https://developer.kbsec.com:32484` |
| 호출 형식 | 조회도 모두 `POST /api/v1/{TR 코드 소문자}`. 본문은 `dataHeader`(`ipAddr`, `macAddr` 필수)와 `dataBody` |
| 인증 | `POST /oauth2/token`에 `appKey`, `appSecret`, `grantType`. 유효 시간 86,400초. 이후 `appKey` 헤더와 `Authorization: bearer {토큰}` |
| 현재가 | `IVU10140`: `now_prc`, `is_nm`. `excg_clsf` 0 통합, 1 KRX, 2 NXT. 체결 시각은 없음 |
| 일봉 | `IVS11560`: `chrt_clsf` D, `mkt_clsf` 0 KOSPI, 1 KOSDAQ. `dt`, `cls_prc_p2`, `vlm` |
| 평단가 | `SSQM2952` 잔고현황(체결기준): `byng_avr_prc` 매입평균가, `ec_q` 정산수량. 계좌를 고르는 입력값은 없음 |
| 호출 한도 | API마다 5초에 200번 |
| 오류 | HTTP 200이어도 `resultCode`(200 성공, 9999 실패)와 `processFlag`(A 성공, B 실패)를 확인. `E`, `I`, `T`로 시작하는 코드는 포털 오류코드 목록 참고 |
| 실시간 WebSocket | 공개된 API 목록에 없음 |
| 해외 현재가 | `GSS10030`: `krx_cd`(NAS, NYS, AMX), `is_cd`. `now_prc_p4`, 한국 시각 `kor_dt`, `kor_tm`. 시세는 최대 15분 지연 |
| 해외 일봉 | `GSC10060`: `chrt_clsf` 3, `mdfy_stk_prc_use_f` 1 수정주가. `dt`, `cls_prc_p4`, `vlm`, 종목명 `hngl_is_nm` |
| 해외 평단가 | `SPQM2226`: `std_crncy_f` 1 외화 기준. `byng_avr_prc_p4`, `frgn_hld_q_p6`, `mkt_clsf`. `nxt_key`가 빌 때까지 이어서 조회 |

명세에 없어 **미확인**으로 남은 것:

- 휴장일의 장운영상태(`SZQM0771`) 응답. 그래서 KB의 장 운영 정보는 쓰지 않는다.
- 오류 코드가 `resultCode`와 `processCode` 중 어디로 오는지. 두 곳을 모두 확인한다.
- 일봉 종가에 NXT 체결이 들어가는지.
- 한 키에 유효한 토큰의 수.
- 다른 거래소의 종목을 조회했을 때의 해외 현재가 응답. 업무 오류와 0원을 모두 "없음"으로 본다.
- 해외 잔고 `mkt_clsf`의 값 목록(그래서 영문으로 시작하는 코드를 미국 종목으로 본다)과 연속 조회에서 `cn_f`를 채워야 하는지.
- `BRK.B`처럼 점이 있는 미국 종목 코드의 표기.

구현 방향:

- 국내와 미국 주식을 REST로 `pollSeconds`(기본 3초) 간격으로 조회한다. 확인된 호출 한도에 맞춰 조정한다.
- 기본 주소는 코드에 고정한다. 설정으로 바꿀 수 있으면 키가 다른 서버로 전송될 수 있다.
- 장이 닫혀 있으면 자는 동안 보여 줄 현재가를 종목마다 한 번만 조회한다. 마감 단일가를 받도록 장이 끝난 뒤 1분(미국은 지연 때문에 20분)까지는 조회를 이어 간다.
- 미국 종목의 거래소를 알려 주는 조회가 없어 NAS, NYS, AMX 순서로 찾고 기억한다.
- 평단가는 국내와 해외를 따로 조회한다. 한쪽이 실패해도 다른 쪽에 영향을 주지 않는다.
- 필수 항목인 `ipAddr`와 `macAddr`에는 이 PC의 정보 대신 공식 예시 값을 보낸다.
- KB에서 장 운영 시간을 얻을 수 없으므로 토스 달력을 쓰고, 토스도 연결되지 않았으면 평일 정규장(국내 09:00~15:30, 미국 현지 09:30~16:00, 서머타임 반영)으로 판단한다. 이 경우 공휴일과 조기 폐장을 구분하지 못한다는 점을 설정 화면에 표시한다.
- 실시간 WebSocket이 확인되면 KB 제공자 안에서만 바꾼다.

### 9.3 공통 오류 처리

| 상황 | 처리 | 연결 상태 |
|---|---|---|
| 네트워크 끊김, 5xx, `server-shutdown` | 1, 2, 4초… 최대 60초 간격에 무작위 지연을 더해 재시도 | 5초 넘으면 `Reconnecting` |
| 401, `auth-revoked` | 토큰을 새로 받아 재시도. 5분 안에 3회 반복되면 중단 | `ActionRequired` |
| 403 | 중단하고 안내 | `ActionRequired` |
| 429 | `Retry-After`만큼, 없으면 지수 백오프로 대기 | 유지 |
| 종목 코드 오류 | 해당 종목만 중단하고 알림 | 유지 |

`auth-revoked`가 반복되면 다른 프로그램이 같은 키를 쓰고 있을 가능성이 높으므로 그렇게 안내한다. 거래가 적어 체결이 없는 것은 연결 이상이 아니다. `pong` 응답이나 REST 성공 여부로 판단한다.

## 10. 보안

- 발급받은 키로 주문까지 가능할 수 있으므로 **주문 권한이 있는 키로 간주한다.**
- 키와 선택한 계좌 식별자는 OS 보안 저장소에 증권사별로 저장한다: Windows 자격 증명 관리자, macOS 키체인, Linux Secret Service. Rust 크레이트는 `keyring` 4.2를 쓴다 (2026-12-25 기준 최신 안정판. 5.0은 알파).
- Linux에서 Secret Service를 쓸 수 없으면 **파일에 대신 저장하지 않는다.** 실행 중에만 메모리에 두고 다음 실행 때 다시 입력받는다.
- 토큰은 메모리에만 둔다. 화면에는 계좌번호 끝 4자리만 표시한다.
- 웹뷰는 키를 입력받아 Rust로 한 번 전달할 뿐, 저장된 키나 토큰을 다시 읽는 명령은 만들지 않는다.
- REST 호출은 임의의 URL을 받지 않는다. 9장의 조회 API와 토큰 발급만 담은 `Endpoint` 열거형으로만 요청을 만들고, HTTP 클라이언트는 이 모듈 밖에 공개하지 않는다. 리다이렉트는 따라가지 않는다.
- WebSocket은 `trade:kr`, `trade:us`만 구독한다.
- 창별 권한을 나눈다. 캐릭터 창에는 그림 재생과 드래그에 필요한 명령만, 설정 창에는 설정 명령만 허용한다. Tauri는 등록한 앱 명령을 기본적으로 모든 창에 열어 두므로, `build.rs`의 `AppManifest::commands`로 명령을 선언하고 `capabilities`에서 창별로 허용한다.
- 웹뷰는 앱에 포함된 파일만 불러오고 CSP로 외부 연결을 막는다.
- 로그에는 `Authorization` 헤더, 토큰 요청과 응답 본문, 계좌번호, 평단가를 남기지 않는다. 키와 토큰 타입은 `Debug` 출력에서 값을 가린다.
- HTTPS와 WSS만 사용하고 인증서 검증을 끄지 않는다.
- 연결 해제를 누르면 저장된 키와 메모리의 계좌 정보를 모두 지운다.

## 11. 테스트

| 대상 | 확인할 것 |
|---|---|
| 기분 구간 | `Calm`에서 0.49 → 평온, 0.5 → 건강, 4.99 → 건강, 5 → 즐거움, 9.99 → 즐거움, 10 → 광기. 음수도 대칭 |
| 깜빡임 방지 | 즐거움에서 4.8 → 즐거움 유지, 4.79 → 건강. 광기에서 -10 → 환자로 바로 전환 |
| 기준가 | 시작가·평단가 전환, 조회 실패 시 이전 값 유지, 미보유 시 시작가 전환, 통화 불일치 |
| 꿈 | -0.5, -0.49, 0.49, 0.5 경계. `auto`의 기준 선택, 값이 없을 때 대체 순서, 시간외 가격이 바뀌어도 유지, 주말과 휴장일, 마감 중 앱 시작 |
| 상태 머신 | 모든 상태와 입력 조합에서 허용되지 않은 전이가 없음. 환자는 걷지 않음 |
| 이미지 | 자연 정렬, 홈 폴더와 상대 경로, GIF 프레임 합성, 빈 폴더, 깨진 파일, 대체 순서, 교체 실패 시 기존 이미지 유지 |
| 토스 | 가짜 서버로 끊김, `auth-revoked`, 구독 거절, 순서가 뒤바뀐 시세, 동시 401에서 재발급 1회 |
| 보안 | `Endpoint`에 주문 경로가 없음. 리다이렉트를 따라가지 않음. 로그와 `Debug` 출력에 가짜 키와 토큰이 나오지 않음. 캐릭터 창에서 설정 명령이 거부됨 |
| 창 | 배율이 다른 모니터 사이 이동, 모니터 분리, 드래그 도중 포커스 상실. OS별 수동 확인 |

`MockQuoteProvider` 시나리오: `sweep`(-12%에서 +12%까지 왕복하며 모든 기분 통과), `flicker`(+5% 경계에서 흔들림), `disconnect`(끊김과 복구), `closed-happy`, `closed-plain`, `closed-nightmare`(장 마감과 세 가지 잠). Mock은 평단가도 제공한다.

CI는 Windows와 Ubuntu에서 빌드와 자동 테스트를 돌린다. macOS는 당분간 제외한다. 투명 창, 항상 위, 드래그는 CI로 확인할 수 없으므로 실제 화면에서 확인한다.

테스트와 자동화에서는 실제 증권사 서버를 호출하지 않는다. 실제 연결은 사용자가 앱에서 직접 확인한다.

## 12. 구현 단계

### M0. OS별 창 시험
가장 불확실한 부분을 먼저 확인한다. 사용할 OS마다 작은 시험 앱을 실행하고 결과를 `docs/platform-results.md`에 적는다.

- [ ] 프로젝트 뼈대, `CLAUDE.md`, `.gitignore`, CI
- [ ] 배경이 투명하고 번쩍임이 없음
- [ ] 다른 창을 클릭해도 항상 위에 있음
- [ ] 코드로 창을 초당 60회 옮겨도 부드러움
- [ ] 창 밖에서도 커서 위치를 읽을 수 있음
- [ ] 투명한 부분은 클릭이 통과하고 캐릭터는 집힘
- [ ] 빠르게 드래그해도 놓치지 않음
- [ ] 트레이 메뉴로 종료할 수 있음
- [ ] 작업 표시줄이나 Dock에 나타나지 않음
- [ ] 배율이 다른 모니터 사이를 오갈 수 있음 (모니터가 여러 대일 때)

**완료 조건:** 시험한 OS마다 항목별 성공·실패가 기록되어 있고, 실패 항목마다 우회 방법이나 고정 모드 적용 여부가 정해져 있다. 시험하지 못한 OS는 "미확인"으로 적는다.

### M1. 돌아다니는 캐릭터
- [x] 트레이, 걷기, 드래그, 던지기, 낙하
- [x] 내장 임시 그림
- [x] 고정 모드

**완료 조건:** 이미지와 키 없이 실행하면 임시 캐릭터가 걸어 다니고 집어 던질 수 있다. 웹뷰 프로세스를 포함한 CPU와 메모리 실측값을 보고한다.

### M2. 기분과 이미지 설정
- [x] `MoodClassifier`, 시작가 기준, Mock 시세
- [x] 장 마감 수면과 꿈 (Mock 일봉과 장 운영 시간 사용)
- [x] `settings.json` 읽기, 쓰기, 검증
- [x] PNG 폴더와 GIF 불러오기, 대체 순서, 이미지 설정 화면
- [x] 기분 미리보기

**완료 조건:** `sweep` 시나리오에서 일곱 가지 기분이, `closed-*` 시나리오에서 세 가지 잠이 모두 나오고, 설정 화면에서 바꾼 이미지가 재시작 없이 적용된다.

### M3. 토스 시세
- [x] OS 보안 저장소, `Endpoint` 제한, 창별 권한, 토큰 관리
- [x] WebSocket 구독, 재연결, REST 보정, 장 운영 시간, 일봉
- [ ] 사용자 키로 실제 시세와 네트워크 복구 확인

**완료 조건:** 사용자가 자기 키로 실제 종목을 확인한다. 네트워크를 껐다 켜면 자동으로 복구된다.

### M4. 평단가와 KB증권
- [x] 토스 계좌 선택, 평단가 조회, 기준 전환
- [ ] 사용자 키로 실제 평단가 확인
- [x] `docs/kb-api/`를 근거로 KB 국내·미국 시세와 평단가 구현
- [ ] 사용자 KB 키로 실제 시세와 평단가 확인

**완료 조건:** 우클릭 메뉴로 시작가와 평단가를 전환할 수 있고, 평단가 기준 꿈이 동작하며, 표시된 평단가가 증권사 앱과 일치한다.

### M5. 마무리
- [x] 여러 종목, 여러 캐릭터 (캐릭터마다 웹뷰가 늘어나므로 메모리 실측 후 최대 수를 정함: 3마리)
- [x] 자동 실행 (`tauri-plugin-autostart`)
- [x] 전체 화면 앱에서 숨기기. Windows부터 구현하고 다른 OS는 가능한 범위만
- [x] 설치 파일: Windows NSIS, macOS DMG, Ubuntu deb와 AppImage. 각 OS의 CI에서 만든다 (macOS는 당분간 제외)
- [ ] 24시간 실행 시험 (`scripts/soak.ps1`)

**완료 조건:** 새 PC에 설치해 종목 등록까지 할 수 있고, 24시간 동안 메모리가 계속 늘지 않는다.

## 13. 사용자가 확인할 것

- [ ] 실제로 쓸 OS 정하기. M0은 그 OS의 실제 화면에서 실행해야 한다
- [ ] 개발 도구 설치 (아래)
- [ ] 토스 Open API 신청, 키 발급, 현재 IP 등록 (M3 전)
- [ ] KB Open API 신청, API 문서를 `docs/kb-api/`에 저장 (M4 전)
- [ ] 이미지 준비. M2까지는 임시 그림으로 가능
- [ ] 다른 사람에게 배포할 계획이라면 각 증권사 약관과 OS별 코드 서명 준비. 이 설계는 개인 사용을 전제로 한다

### 개발 도구

공통으로 Rust(stable)와 Node.js LTS가 필요하다.

| OS | 추가로 필요한 것 |
|---|---|
| Windows | Microsoft C++ Build Tools("C++를 사용한 데스크톱 개발"), WebView2(최신 Windows에는 포함) |
| macOS | `xcode-select --install` |
| Ubuntu | 아래 패키지 |

```bash
sudo apt update;
sudo apt install -y libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev;
```

Windows에서는 WSL이 아니라 Windows 터미널에서 개발한다. WSL에서 실행하면 Linux 앱이 만들어져 Windows 창 동작을 확인할 수 없다.

## 14. 참고 문서

- 토스증권 개요: https://openapi.tossinvest.com/openapi-docs/overview.md
- 토스증권 REST 명세: https://openapi.tossinvest.com/openapi-docs/latest/openapi.json
- 토스증권 WebSocket 명세: https://openapi.tossinvest.com/openapi-docs/latest/asyncapi.json
- 토스증권 보유 종목 모델: https://openapi.tossinvest.com/openapi-docs/latest/api-reference/Models/HoldingsItem.md
- KB증권 Open API 포털: https://openapi.kbsec.com
- KB증권 Open API 안내: https://blog.kbsec.com/about/kb%EC%A6%9D%EA%B6%8C-open-api-%EC%82%AC%EC%9A%A9%EB%B2%95/
- Tauri 사전 준비: https://v2.tauri.app/start/prerequisites/
- Tauri 창 API (Rust): https://docs.rs/tauri/latest/tauri/webview/struct.WebviewWindow.html
- 창 기능의 OS별 지원 (tao): https://docs.rs/tao/latest/tao/window/struct.Window.html
- Tauri 트레이: https://v2.tauri.app/learn/system-tray/
- Tauri 창별 권한: https://v2.tauri.app/security/capabilities/
