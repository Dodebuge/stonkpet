---
name: pet-frames
description: StockPet 캐릭터 이미지를 만들거나 늘린다. 새 캐릭터의 원본 그림 준비(생성 프롬프트), 원본 한 장을 여러 프레임으로 늘리기, 앱에 등록하고 확인하기까지 다룬다. "캐릭터 이미지 만들어줘", "움직임을 자연스럽게", "프레임 늘려줘", "새 캐릭터 추가" 같은 요청에 쓴다.
---

# 캐릭터 이미지 만들기

이 스킬은 **원본 그림을 변형해 프레임을 늘린다.** 새 그림을 그리지는 않는다. 새 자세나 표정이 필요하면 1단계의 프롬프트로 사용자가 이미지 생성 도구에서 원본을 만든다. 이미지 생성 API는 사용자가 고르고 승인하기 전에는 부르지 않으며, 키를 요구하지 않는다.

규격과 대체 순서는 `docs/stock-pet-design.md` 4장을 따른다.

## 1. 원본 준비

동작마다 한 장씩, 정사각형 투명 PNG로 준비한다. 파일 이름은 아래 이름에 `.png`를 붙인다.

| 구분 | 이름 |
|---|---|
| 대기 | `calm` `healthy` `joy` `frenzy` `gloomy` `scream` `patient` |
| 걷기 | `walk-a`(평온·건강) `walk-joy` `walk-frenzy` `walk-gloomy` `walk-scream` |
| 잠 | `sleep-happy` `sleep-plain` `sleep-nightmare` |
| 공통 | `drag` `fall` `land` `confused` |

`healthy`와 `walk-*`는 없어도 된다. 비슷한 대기 그림(`calm`, `joy` 등)에서 만든다. 그 밖에 없는 동작은 건너뛴다.

사용자에게 줄 프롬프트 틀. 첫 장을 만든 뒤 그 그림을 참고 이미지로 넣어야 캐릭터가 같게 유지된다.

```text
[캐릭터 설명], [동작과 표정], full body, facing right, pixel art,
transparent background, centered, same size and same foot position
as the reference image, no text, no shadow, no watermark
```

- 기존 캐릭터, 회사 로고와 닮은 그림은 상표나 저작권 문제가 있을 수 있음을 알린다.
- 생성 도구가 넣은 워터마크나 AI 표시는 지우지 않는다.
- 받은 압축 파일은 새 임시 폴더에 풀고, 그림을 직접 열어 본 뒤 쓴다.

## 2. rig.json (선택)

없어도 숨쉬기, 점프, 흔들림은 된다. 발 떼기, 눈 깜빡임, 풍선 움직임은 위치를 알려 줘야 한다. 좌표는 **원본 높이를 390으로 본 값**이며, 그림을 열어 보고 정한다.

```json
{
  "calm": {
    "file": "01_idle_calm.png",
    "feet": [108, 168, 226, 284, 346],
    "eyes": [[198, 118, 244, 163.5], [283, 118, 327, 163.5]],
    "closedEyes": "08_sleep_plain.png"
  },
  "frenzy": { "file": "sheet.png", "part": 1, "scale": 0.95 },
  "sleep-happy": { "float": [[300, -99, 999, 122]] },
  "drag": { "scale": 0.94, "pivotY": 32 }
}
```

| 항목 | 뜻 |
|---|---|
| `file` | 원본 파일 이름. 없으면 `<동작>.png` |
| `part` | 가로로 두 자세가 든 그림이면 `1` 왼쪽, `2` 오른쪽 |
| `scale` | 크기 보정. 회전하거나 뛰는 동작이 잘리면 줄인다 |
| `feet` | 왼발 왼쪽·오른쪽 x, 오른발 왼쪽·오른쪽 x, 다리가 시작되는 y |
| `eyes`, `closedEyes` | 눈 영역 `[왼쪽, 위, 오른쪽, 아래]`과, 같은 위치에 감은 눈이 그려진 그림 |
| `float` | 몸과 따로 떠다니는 영역(꿈 풍선, 물음표). 몸과 겹치지 않게 잡는다 |
| `still` | 움직이지 않을 영역(바닥선, AI 표시). 몸과 겹치지 않게 잡는다 |
| `pivotY` | 회전 중심의 y. 집힘은 머리 쪽 |

동작의 크기나 장수는 `make-frames.ps1`의 `Counts`와 `Motion`에서 바꾼다.

## 3. 프레임 만들기 (Windows)

바로 덮어쓰지 말고 비어 있는 임시 폴더에 만든다.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .claude/skills/pet-frames/make-frames.ps1 -Source <원본 폴더> -Out <빈 임시 폴더> -Rig <rig.json>
```

1. "잘림" 경고가 없어야 한다. 있으면 `scale`을 줄인다.
2. 동작마다 여러 프레임을 이어 붙여 눈으로 확인한다. 발이 바닥에 붙어 있는지, 눈과 풍선이 찢어지지 않는지 본다.
3. 확인한 뒤 `~/Pictures/StockPet` 같은 이미지 폴더로 복사한다. 다른 그림이 이미 있으면 먼저 사용자에게 묻는다. 예전 장수가 더 많았다면 남은 프레임이 섞이지 않게 정리한다.

## 4. 앱에 등록

설정 창의 **이미지**에서 경로와 fps를 넣고 저장한다. 권장 fps:

| 동작 | fps | 동작 | fps |
|---|---|---|---|
| calm, healthy | 8 | walk-a | 평온 8, 건강 10 |
| joy, scream | 12 | walk-joy | 12 |
| frenzy | 14 | walk-frenzy, walk-scream | 16, 14 |
| gloomy, patient | 5 | walk-gloomy | 6 |
| sleep-happy, sleep-plain | 4 | drag, fall | 10 |
| sleep-nightmare | 8 | land, confused | 12, 6 |

우클릭 메뉴의 **기분 미리보기**로 모든 동작을 확인한다.

## 지킬 것

- 사용자 캐릭터의 원본과 결과 이미지는 **커밋하지 않는다.** 저장소에는 직접 만들었거나 사용 허가를 받은 그림만 넣는다.
- 변형으로 만든 프레임을 새로 그린 그림이라고 설명하지 않는다.
