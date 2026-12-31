# StockPet

설계서: `docs/stock-pet-design.md`. 구현 전에 해당 단계 절을 읽는다.

## 작업 규칙 (설계서 0장)

1. **한 번에 한 단계(M0~M5)만 구현한다.** 완료 조건을 확인하고 결과를 보고한 뒤, 사용자 승인을 받고 다음 단계로 간다.
2. **주문 기능을 만들지 않는다.** 매수·매도·정정·취소 API는 호출 코드, 인터페이스, 주석 예제까지 모두 금지한다.
3. **API 스펙을 추측하지 않는다.** "미확인" 항목은 공식 문서를 확인하거나 사용자에게 묻는다. KB증권은 설계서 9.2의 선행 조건을 만족하기 전에는 구현하지 않는다.
4. **키, 토큰, 계좌번호를 요구하거나 출력하지 않는다.** 코드, 테스트, 로그, 커밋에 실제 값을 넣지 않는다.
5. `stockpet-core` 크레이트는 Tauri, 네트워크, 파일 시스템, 현재 시각에 의존하지 않는다. 시각과 난수는 인자로 받는다.
6. 가격과 등락률은 `rust_decimal::Decimal`을 쓴다. `f32`, `f64`, JavaScript `number`로 계산하지 않는다. 화면에는 서식을 맞춘 문자열만 보낸다.
7. Core 로직은 테스트를 함께 작성한다. 단계를 마칠 때 `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, `npm run build`가 모두 통과해야 한다.
8. 외부 패키지는 꼭 필요할 때만 쓰고, 추가할 때 이유를 보고한다.
9. OS마다 다른 코드는 `platform` 모듈 안에만 둔다. 실행해 보지 않은 OS를 동작한다고 보고하지 않는다.
10. 운영 코드에서 `unwrap()`과 `expect()`로 오류를 넘기지 않는다. 앱 시작에 꼭 필요한 초기화는 예외로 한다.
11. 문서와 다르게 구현해야 하면 먼저 이유를 설명하고, 승인되면 설계서도 함께 고친다.
12. 커밋 메시지에 Claude 표시를 넣지 않는다. `Co-Authored-By: Claude ...`나 "Generated with Claude Code" 같은 문구를 쓰지 않는다.

## 실행

- 개발 실행: `npm install` 후 `npm run tauri dev` (RustRover: `.run/`의 "Tauri Dev")
- 검사 (CI와 같은 순서, `npm run build`를 먼저): `npm run build`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`

## 실행해 본 OS

- Windows 11: 주요 동작 확인 (`docs/platform-results.md`)
- Raspberry Pi 4 (Debian 13, labwc): 실행, 캐릭터 크기, 고정 위치만 확인
- Ubuntu, macOS: 미확인. macOS는 CI와 설치 파일에서도 뺐다.

## 스킬

- 캐릭터 이미지를 만들거나 프레임을 늘릴 때는 `pet-frames` 스킬(`.claude/skills/pet-frames/SKILL.md`)을 먼저 읽고 따른다. 원본 그림을 변형하는 방식이며, 새 그림은 사용자가 이미지 생성 도구로 준비한다.
- 사용자 캐릭터 이미지와 원본 압축 파일은 커밋하지 않는다.
