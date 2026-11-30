# Orbivisor 계획 79: 신뢰성 증거 — 기본 경보 안전망·간헐 실패 없애기·장애 주입·장시간 측정·롤링 업그레이드 시험 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 새 클러스터도 처음부터 안전 경보가 울리고(대상 없는 기본 규칙), 알려진 간헐 실패를 원인에서 고치며, 장애 주입·장시간 측정·롤링 업그레이드 시험으로 "믿을 수 있다"는 숫자를 남긴다.

**Architecture:** `AlertRuleSpec.targets` 0~16, 기본 규칙 설치(클러스터 만들기·업그레이드 한 번, 설정 표지), 이벤트 경보 `node_joined`. 시험 빌드 제어 소켓에 결함 넣기(`drop-peer`·시계 건너뜀),
FakeStorage 결함(ENOSPC·지연). 새 시험 묶음 `chaos-it`·`soak-it`·`upgrade-it`(orbivisord tests)과 CI 작업 셋. 결과 문서 `docs/reliability.md`.

**Tech Stack:** Rust(orbivisor-types·api·cluster·reconciler·orbivisord·orbivisorctl), React(경보 화면 작은 것), GitHub Actions. 새 의존성 없음.

**설계 문서:** `docs/superpowers/specs/2026-11-30-reliability-evidence-design.md`
**선행 계획:** 계획 1~78 (완료)

---

## Task

| 단계 | 내용 | 의존 |
|---|---|---|
| 1 | 경보 안전망: targets 0~16, 기본 규칙 설치(만들기·업그레이드), `node_joined`, DR 계획 경고, escrow 덮어쓰기 막기, 웹·CLI("기본 규칙에 대상 붙이기") | — |
| 2 | 간헐 실패 둘 원인 고침 + 반복 실행 스크립트(`scripts/flaky.sh <test> N`) | — |
| 3 | 장애 주입 `chaos-it`(리더 kill·링크 끊기·저장소 가득·느린 저장소·시계·Raft 로그 잘림) + CI 작업 `chaos` | — |
| 4 | 장시간 측정 `soak-it`(3노드 가짜 하이퍼바이저, 1분 표본, 기울기 문턱) + CI 20분 + 실험실 12시간 스크립트 | 3(틀 공유) |
| 5 | 롤링 업그레이드 `upgrade-it`(앞 판 바이너리 → 지금, 섞인 판 확인) + CI 작업 | — |
| 6 | 문서 `docs/reliability.md`(방법·결과), guide 경보 절, index | 1~5 |

## 완료 기준 (계획 79)
- [ ] 이 Mac·svc01·GitHub 탐침 전부, 간헐 실패 둘 50번 반복 통과
- [ ] 리뷰 두 번 고침
- [ ] 실험실: 업그레이드 뒤 기본 규칙 생김·화면 경보, soak 12시간 결과
- [ ] main CI 통과

## 실행 후 기록
