<!-- 상태: 진행 중 -->
# Orbivisor 계획 109: 실험실 장애 주입 — 실제 노드의 전원 끊김·망 끊김·디스크 오류

**Goal:** 실제 노드(svc01·svc02)에 전원 끊김(sysrq `b`)·망 끊김(nft)·디스크 오류(dm `error`)를 자동으로 넣고, 확인된 쓰기 보존·새 리더·HA
복구·자기 펜싱·두 벌 없음·경보·따라잡기·분명한 실패를 단언해 숫자로 남긴다. 찾은 결함은 고친다.

**설계:** `docs/superpowers/specs/2026-12-16-lab-fault-injection-design.md`(§ 번호는 이 문서). 주인 요청 2026-12-16(외부 일정 "[2차] 신뢰성
검증 체계" 1일차).

**Architecture:** 클러스터 밖 제어 호스트에서 도는 `scripts/fault-lab.py`(python3 표준 라이브러리) — 노드마다 따로 ssh(root 명령·QEMU 표본)와
HTTPS API. 위트니스는 실험실 svc01 위의 따로 도는 orbivisord(`cluster_listen` 8017). 고침은 Rust(driver·reconciler).

## 단계

| 단계 | 내용 | 시험 |
|---|---|---|
| 109-1 | 설계·`scripts/fault-lab.py`(결함 셋·단언·JSON 보고·트랩 정리·`--evacuate`) | `python3 -m py_compile`, 실험실 준비 단계(과반수·펜싱·남의 VM 검사) |
| 109-2 | 실험실 실행에서 찾은 결함 고침(설계 §4 — 실행 중 디스크 I/O 오류가 orbivisord에 보이지 않음이 확인되면) | 드라이버·재조정기 단위 시험, 실험실 다시 실행 |
| 109-3 | 실험실 결함마다 두 회차, `docs/reliability.md` "실험실 장애 주입" 절·최근 결과, `docs/guide/development.md` 명령, `docs/index.md` 줄 | 보고 JSON |

## 실행 기록

(아래에 이어 적는다)

## 완료 기준
- [ ] 109-1 스크립트
- [ ] 109-2 찾은 결함 고침
- [ ] 109-3 실험실 두 회차·문서
- [ ] main 합침·CI
