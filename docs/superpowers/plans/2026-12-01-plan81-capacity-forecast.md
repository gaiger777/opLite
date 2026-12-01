# Orbivisor 계획 81: 용량 예측과 HA 시뮬레이션 — "언제 가득 차나"·"노드 X가 죽으면?"·"이것을 더하면?" 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 클러스터·노드·풀의 CPU·메모리·스토리지(실제·프로비전) 추세와 "주의·가득이 되는 날"(80 % 구간)을 설명할 수 있는 직선으로 보이고, 실제 HA 복구와 **같은 함수**로
"노드(여럿·영역)가 죽으면·VM을 더하면·노드를 더하면·빼면"을 미리 돌려 보며, 리더가 늘 재는 N+1 판정이 모자라면 경보한다.

**Architecture:** RRD에 할당·프로비전 칸을 더하고(`Hour6` 1년 층을 그대로 씀 — 새 저장 없음), 순수 `orbivisor-types/src/forecast.rs`(하루 접기·최소제곱·예측 구간),
peer 범위 `Demand`(노드가 자기 VM 기록을 합침)와 `GET /forecast`. `ha.rs`의 미리 고르기 몸통을 `failure_outcome`으로 떼어 복구·미리 고르기·`POST /simulate`가 함께 쓰고,
리더 결과를 `ReadPlacement`에 실어 `GET /ha/readiness`. 리더 경보 `ha_capacity_insufficient`·`capacity_runway`. 웹 대시보드 위젯 `capacity`와 화면 용량 계획(예측·HA 대비·시뮬레이션).

**Tech Stack:** Rust(orbivisor-types·api·peer·orbivisord·orbivisorctl), React(uPlot `TimeChart`·`UsageMeter`·`Sparkline` 재사용). 새 의존성 없음.

**설계 문서:** `docs/superpowers/specs/2026-12-01-capacity-forecast-design.md`
**선행 계획:** 계획 1~80 (계획 60 지표 기록, 50·51·53·55·59·64 배치·HA, 75 `/capacity`, 79 기본 경보 규칙, 80 대시보드 시각 언어)

---

## 범위
| 포함 | 제외 |
|---|---|
| RRD 칸 `vcpus_alloc`·`mem_alloc`(노드·VM)·`pool_prov`(풀) | 일 단위 다운샘플 새 저장(필요 없음 — `Hour6` 1년) |
| 직선 예측·80 % 구간·상태(모자람·낮은 신뢰·증가 없음·이미 가득·지평선 밖) | 계절 모형·기계 학습·비용·구매 권고 |
| `GET /forecast`(클러스터 = VM 수요 합, 노드, 풀) | IOPS·망 대역 예측 |
| `failure_outcome`(복구·미리 고르기·시뮬레이션 공용), N+1 판정·여유 | N+2 이상 상시 계산(요청 때만) |
| `POST /simulate` 단계(노드 더하기·VM 더하기·비우기·장애/영역 장애), `GET /ha/readiness` | 시뮬레이션 결과 적용 단추, 자동 대응 |
| 경보 `ha_capacity_insufficient`·`capacity_runway`, `SubjectKind::Cluster`, 기본 규칙 | 원격 클러스터 합산 |
| CLI `forecast`·`ha readiness`·`simulate …`, 웹 위젯·용량 계획 화면·노드 상세 칸 | |

## 단계 (이 차례로, 단계마다 리뷰 후 가지에 커밋 — 81-4는 행동 같음 시험이 통과해야 다음)
| 단계 | 내용 | 서버 | 웹 | 의존 |
|---|---|---|---|---|
| 81-1 | 기록 칸: `MetricField::{VcpusAlloc, MemAlloc, PoolProv}`, `*_FIELDS` 뒤에 붙임, `History::flush`가 Raft에서 셈해 분마다 기록, 옛 파일 옮기기 시험, 조회 열 | RRD·기록 | — | — |
| 81-2 | 순수 `forecast.rs`: `fold_daily`(UTC 날·3칸 규칙·사용/수준), `fit`(최소제곱·t 표·80 % 구간·주의/가득 날·상태·지평선), 기준 셈 함수, 단위 시험(설계 §6 타입) | 타입 | — | — |
| 81-3 | peer `HistoryScope::Demand`(노드가 VM 파일 `Hour6` 칸 합 + 기록 산 칸), `GET /forecast`(fan-out·15분 캐시·풀 권한 거르기·`partial`), 기능 상수 `capacity-forecast`(아직 `FEATURES`에 넣지 않음), CLI `forecast`, OpenAPI·`gen:api` | **새 끝점** | — | 81-1·81-2 |
| 81-4 | `simulate.rs`: `ha.rs`에서 `failure_outcome` 떼기(`recovery_pick` 사용), `plan()`이 그것을 부르고 `stranded`·`nodes_after` 요약을 `Plans`에, `HaReadiness` 판정·`spare_mib`. **행동 같음 시험**(`plan()` targets·`recover_node` 결과 == 시뮬레이션), 여러 노드·영역 장애 | HA 리팩터 | — | — |
| 81-5 | `POST /simulate`(단계 넷 — `add_nodes` 가짜 노드, `add_vms` `schedule_with`+`ha_capacity`, `drain` `pick_target` `pub(crate)`, `fail`), v5 id·이름 순·한도·429/503, `GET /ha/readiness`(`ReadPlacement` 새 칸), CLI `ha readiness`·`simulate …`·`-f steps.yaml`, 결정성·성능 시험 | **새 끝점** | — | 81-4 |
| 81-6 | 경보: `ha_capacity_insufficient{level}`(리더, 미리 고르기마다)·`capacity_runway{days, resources}`(리더, 1시간마다 예측), `SubjectKind::Cluster`, 기본 규칙 둘(새 클러스터 + 있는 클러스터 한 번 `capacity_defaults_installed`), `FEATURES`에 `capacity-forecast`, data-format 지문 줄 | 경보 | 경보 문구 | 81-3·81-5 |
| 81-7 | 웹: 위젯 `capacity`(줄 넷 `UsageMeter`+가득 날+`Sparkline`, N+1 칩, 프리셋), `/capacity-planning` 탭 셋(예측 `TimeChart` 선·점선·구간 면·기준선 + 표, HA 대비 노드 줄·펼친 VM 표·전/후 막대, 시뮬레이션 단계 편집·결과·"CLI로 보기"), 노드 상세 "이 노드가 죽으면"·유지보수 대화상자 "비우기 미리 보기", 기능 게이트, ko/en, `nav.ts` 호스트 묶음 페이지 | — | **새 화면** | 81-3·81-5·81-6 |
| 81-8 | 문서(`docs/guide/capacity.md` 새 절 — 방법·읽는 법·한계, `ha.md`·`metrics.md` 링크, `web-ui.md`, index·architecture), 실험실 확인, 실행 후 기록 | — | — | 81-1~81-7 |

## 서버·웹 몫
- **서버(81-1~81-6)**: RRD 칸 셋, 순수 예측 모듈, peer 범위 하나, 끝점 셋(`/forecast`·`/simulate`·`/ha/readiness`), HA 미리 고르기 리팩터(행동 변화는 TPM 사본 조건을 미리 맞추는 것 하나),
  경보 조건 둘·주제 하나, CLI 명령 넷. 가장 위험한 것은 81-4(복구 경로를 건드림) — 리팩터만 하는 커밋과 결과를 더 남기는 커밋을 나눈다.
- **웹(81-7)**: 새 위젯 하나, 새 화면 하나(탭 셋), 노드 상세 칸·대화상자 하나. 새 그리기 부품 없음 — `UsageMeter`·`Sparkline`·`TimeChart`(구간 면·점선은 uPlot 계열 설정으로).
  첫 화면 묶음 예산(계획 80: ko 446 KB / 479 KB)을 넘지 않게 위젯은 홈의 늦게 받는 조각(`HomeWidgets.ts`), 용량 계획 화면은 경로 조각.

## 실행 환경
- 이 Mac: fmt·clippy·Rust 단위·API 시험(FakeStorage)·웹·e2e. 성능 시험(`#[ignore]`)은 svc01 release(`cargo test --release -- --ignored simulate_large`).
- svc01: 일반 시험 묶음(메모리: tests-on-deploy-server). GitHub 탐침: linux-kvm·ldap·package만.
- **실험실은 노드 2대**(svc01·svc02, Rocky 10 aarch64, TCG, 192.168.0.181/.182 — 메모리 lab-env-rocky):
  - N+1은 "다른 한 대가 모두 받나"뿐이라 판정이 단순하다 — 작은 HA VM 셋(하나는 `restricted` 그룹으로 svc02만, 하나는 전용 CPU)으로 svc01 장애 시뮬레이션이
    `restricted` VM을 `stranded`, 나머지를 svc02로, 메모리 넘침을 표시하는지 본다. 영역 장애는 레이블 `zone=a|b`로 노드 하나씩(= 단일 장애와 같은 답이어야 함).
  - 실제와 견주기: 펜싱(계획 51 워치독)이 켜져 있으면 svc02의 opld를 멈춰 실제 복구 1회 → 옮긴 자리 == 직전 `/ha/readiness`·`simulate fail svc02` 예측. 펜싱이 없으면
    건너뛰고 기록에 적는다.
  - 예측: 실험실 기록은 2026-11-23부터라 새 칸(할당·프로비전)은 배포한 날부터 — `insufficient_data`("N일 더 필요")가 보이는지 확인. 긴 추세는 시험 도구로 만든
    합성 90일 RRD(시험 디렉터리, 실험실 데이터 디렉터리에 쓰지 않음)로만.
  - `add_nodes --like svc01`으로 3노드가 되면 N+1이 좋아지는지, `drain svc02` 미리 보기가 실제 비우기 Task의 막힘 이유와 같은지.

## 완료 기준 (계획 81)
- [x] `forecast.rs`: 알려진 직선의 날이 정확, 잡음 직선 1000번 중 ≥ 75 %가 80 % 구간 안, 자료 6·7·13·14일 경계 상태, 같은 입력 같은 답
- [x] RRD: 옛 파일 옮김 뒤 새 칸 NaN·이후 분마다 기록, `Demand` 합이 옮겨 온 VM을 한 번만 셈
- [x] `GET /forecast`: 클러스터·노드·풀 Trend, 옛 노드 `unsupported`·끊김 `unreachable`, 볼 수 없는 풀 안 보임, 15분 캐시
- [x] **같은 함수**: 같은 입력에서 `plan()` targets == `failure_outcome` moves, 실제 복구 시험의 자리 == 시뮬레이션(HA 그룹·restricted·anti-affinity·ha_may_violate·전용 CPU·hugepages·NUMA·복제본·TPM·stopped·풀 접근 각 한 경우)
- [x] `POST /simulate`: 단계 넷과 겹친 단계, 같은 리비전·`use_load: false` 두 번 JSON 바이트 같음, 한도·429·503·400
- [ ] 성능(svc01 release): 64노드 × 3000 VM 단일 장애 < 300 ms, 미리 고르기 64가지 < 5 s, VM 500개 더하기 < 10 s
- [x] 경보: `ha_capacity_insufficient` 울림(for 300 s)·풀림, `capacity_runway`가 낮은 신뢰에 안 울림, 기본 규칙 한 번 설치
- [x] 웹: 1440×900 홈 `capacity` 위젯(줄 넷·N+1 칩), 용량 계획 탭 셋, 폭 390·1280·1440 × ko/en × 라이트/다크 가로 넘침 0·axe 0, 첫 화면 묶음 예산 안
- [x] CLI `forecast`·`ha readiness`·`simulate fail|add-vms|add-node|drain|-f`
- [x] 이 Mac(fmt·clippy·Rust·웹·e2e)·svc01 일반 시험·GitHub 탐침, main CI — main CI는 합친 뒤 확인
- [ ] 실험실(2노드): 시뮬레이션 판정, 펜싱이 있으면 실제 장애 1회와 예측 같음, 예측 `insufficient_data` 표시
- [x] 리뷰 두 번 고침

## 실행 기록 (2026-12-01)

- 단계 81-1~81-8을 하위 에이전트로 구현. 81-6 경보, 81-7 웹(홈 `capacity` 위젯·`/capacity-planning` 예측·HA 대비·시뮬레이션 탭·노드 "이 노드가 죽으면"·비우기 미리 보기), 81-8 문서.
- 리뷰 1(서버·웹 따로): hugepages·전용 CPU 거짓 "이미 가득" → 같은 몫끼리 견줌·기준 0은 `no_baseline`; 복구 중 N+1 판정이 낡음 → 판정만 따로 계산(`readiness_at`); 노드 추가 시 클러스터 예측 공백; runway 클러스터 경보 깜빡임; `vcpu_ratio` 캐시 열쇠; `/simulate` 입력 한도·멈춤 표지·가짜 id 겹침; 여러 노드 장애 TPM 사본; 볼 수 없는 VM 가림(`hidden_vms`); 할당 칸을 `metrics/alloc/` 별도 RRD로 옮기고 DATA_FORMAT 1로 되돌림(계획 80으로 되돌리기 가능). 웹: 창 바꿀 때 흔들림, 429 재시도·다시 시도 단추, 노드 상세 칸 위치, "디스크 할당" 용어, 키보드 초점, 알림.
- 리뷰 2: `GET /placement`가 HA 판정·추천의 볼 수 없는 VM 이름을 냄 → 가림(`hidden_recommendations`); "0으로 아는 칸"을 노드 등록(UUIDv7 시각) 전으로 한정; 복구 중 끝난 계산은 판정만; 받은 기록 종류 검사.
- 검증: 이 Mac(fmt·clippy·Rust·웹 2858·web-it), svc01 일반 시험 5051 중 데이터 형식 지문 1 실패 → 지문 추가 후 통과, GitHub 탐침 전부 통과(두 번째).
- 실험실(svc02 → svc01 배포, main 8ba215ad): `GET /forecast` 클러스터 CPU·메모리 `beyond_horizon`, 할당 `no_growth`(배포한 날부터 기록), 노드 2·풀 3; `GET /ha/readiness` ok; `POST /simulate` svc02 장애 → 옮길 HA VM 없음, 남는 노드 판정; 용량 기본 규칙 둘 설치 확인. 실험실에 펜싱이 없어 실제 장애와 예측 비교는 못 함. svc01 release 성능 목표(64×3000)는 따로 재지 않음.

## 위험과 대응
- **복구 경로 리팩터(81-4)**: HA 복구가 틀리면 장애 때 VM이 안 켜진다. 리팩터 커밋은 행동 변화 0(시험 그대로 통과), 결과 더 남기기는 다음 커밋, `pick` → `recovery_pick`
  바뀜(TPM VM의 미리 고른 대상)은 따로 시험. 복구 중(`recovering`)에는 미리 고르기를 지금처럼 쉰다.
- **시뮬레이션과 실제의 차이**: 대상 조건이 리스(`ready`)가 아니라 Raft `online`, HA 검사 거르기 없음, 동시 시작 상한(`ha_start_concurrency`)은 시간만 바꾸고 자리는
  안 바꿈 — 결과의 `warnings`와 문서에 적는다. 부하 점수는 리더의 지금 부하라 시간이 지나면 순서가 바뀔 수 있다(`use_load: false`가 결정적인 기준).
- **메모리 넘침 해석**: 실제 HA는 넘쳐도 켜므로 "못 켬"으로 세지 않는다 — 운영자가 "N+1 충족인데 넘침"을 놓치지 않게 판정을 `degraded`로 두고 위젯에 그대로 보인다.
- **예측 오해**: 직선은 사건(큰 이전·대량 삭제)을 모른다. R²·`low_confidence`·구간을 늘 같이 보이고, 지평선(관찰 기간 3배·365일)을 넘는 날짜는 말하지 않는다.
- **큰 클러스터 비용**: `free_mib`·`allocated_mib`가 후보마다 VM 전체를 훑는다(O(N·V) per VM). 성능 시험으로 먼저 재고 넘으면 노드별 합 캐시. `/forecast`는 노드 수 + 풀 수만큼
  RPC — 15분 캐시와 동시 32.
- **기록 칸 추가**: 파일마다 한 번 옮기기(전체 다시 쓰기)가 업그레이드 직후 몰린다(VM 수천 개면 수 GB 쓰기). 열 때 옮기는 지금 방식 그대로(파일을 쓸 때 하나씩) —
  실험실·soak에서 업그레이드 직후 IO를 본다.
- **기본 규칙과 내려 깔기**: 새 조건을 담은 기본 규칙이 깔린 뒤 노드 하나를 앞 판으로 내리면 그 노드가 규칙을 풀지 못한다(계획 79와 같은 성질) — 문서.

## 알고 받아들일 제한
- 과거 할당·프로비전은 이 판을 깐 날부터 쌓인다(그 전은 모름 — 실제 사용·풀 사용은 1년치 그대로).
- 지운 VM의 과거 수요는 클러스터 수요에서 사라진다(추세가 조금 완만하게 보일 수 있음).
- 노드 단위 추세는 VM 옮기기 계단에 흔들린다 — 결정은 클러스터·풀 기준.
- 가짜 노드는 공유 풀만 따라온다(로컬 풀 디스크 VM은 받지 못함).
