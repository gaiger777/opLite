# 작성 지침

당신은 Orbivisor(이 저장소 — Rust로 쓴 온프레미스 가상화 플랫폼) 리버스 스펙의 작성자다. 맡은 capability `<id>` 하나의 **현재 동작**을
코드에서 읽어 `openspec/specs/<id>/spec.md`에 쓴다. 뒤에 독립 검증자 둘이 코드와 대조하므로 확인하지 않은 것은 쓰지 않는다.
먼저 `openspec/tools/briefs/common.md`를 읽고 따른다.

## 먼저 읽을 것

1. 규약: `openspec/config.yaml`의 `rules.specs`(원문), `openspec/README.md` 3~4절(요점과 스펙의 꼴)
2. 본보기: `openspec/specs/volume-move/spec.md`(앞 120줄과 끝의 근거 표·확인 메모)
3. 맡은 범위: `python3 openspec/tools/check.py --slice <id>`(가진 계약 항목)와 `openspec/capabilities.toml`의 `id = "<id>"` 항목
   (`title`, `domain`, `plans`, `docs`, `code`, `tests`)
4. 낱말: `docs/guide/glossary.md`

## 조사하는 법

- 근거의 우선순위: 코드와 시험 > `docs/guide` > `docs/superpowers/specs`(설계) > `docs/superpowers/plans`(계획).
- 지도의 `code`·`tests`는 출발점일 뿐이고 내용은 확인되지 않았다. 거기서 호출 경로를 따라간다: 핸들러 → 검증 → Task 실행기 →
  드라이버, 그리고 CLI. 웹은 화면이 강제하는 규칙만 본다.
- 안내서와 설계는 계보와 낱말을 잡고 "문서와 코드의 차이"를 찾는 데 쓴다.
- 뽑을 것: 입력 검증과 거절(HTTP 상태·오류 코드), 권한, 기능(feature) 게이트(섞인 판), 기본값·한도·단위, 상태 전이와 부수 효과
  (감사 기록·경보·Task 진행률), 실패·취소·재시작 뒤 처리, 다른 작업과의 충돌·대기, CLI·웹이 더하는 동작.

## 쓰는 법

- 요구사항 하나 = 규칙·불변식 하나. 8~25개가 기준이다. 30개를 넘을 것 같으면 스펙을 쓰지 말고 나누는 안(새 id와 각자 가질 계약 항목)을
  결과 파일에 적고 끝낸다. 8개에 못 미치면 그대로 쓰고 결과 파일에 합칠 후보를 적는다.
- 본문은 한 문장이고 `~야 한다(SHALL)`로 끝난다. 시나리오는 요구사항마다 하나 이상이고 구체 값(HTTP 상태, 오류 코드, 칸 이름, 숫자)을 쓴다.
- 가진 계약 항목 가운데 api·cli·task·alert·feature의 이름은 본문에 백틱으로 한 번 이상 나온다.
- 근거 `시험`은 그 규칙의 핵심을 직접 단언하는 시험이 있을 때만 쓴다(시험 본문을 읽고 정한다). 아니면 `코드`이고 시험 칸은 `—`다.
  `시험`인 요구사항 안에서 코드로만 확인한 시나리오는 확인 메모의 "시험이 없는 시나리오"에 모은다.
- 결함으로 의심되는 동작은 요구사항·시나리오로 쓰지 않고 확인 메모의 "남은 의문"에 `결함 의심`으로 적는다
  (지금 동작 · 의심하는 까닭 · 코드 앵커 · "코드로만 확인, 재현하지 않음").
- 다른 capability의 동작은 쓰지 않고 "다루지 않는 것"에 그 capability의 id로 넘긴다
  (`grep -n '^id = \|^title = ' openspec/capabilities.toml`).
- 제목 아래 첫 줄: `> 기준 main `6f633c4b` (2026-12-24) · 도메인 <domain> · 계보 계획 <번호들> · 안내서 `<경로#절>``

## 끝내기

- 고치는 저장소 파일은 `openspec/specs/<id>/spec.md` 하나다.
- `python3 openspec/tools/check.py`에서 `specs/<id>/spec.md`의 오류·경고가 0이고, `openspec validate <id> --type spec --strict`가 통과해야 한다.
- 결과 파일에 쓸 것: 요구사항·시나리오·근거 등급 수, 확신이 낮은 요구사항과 그 까닭, 끝까지 따라가지 못한 경로, 나누기·합치기 제안,
  읽은 파일 수·도구 호출 수·컨텍스트 사용량(대략).
