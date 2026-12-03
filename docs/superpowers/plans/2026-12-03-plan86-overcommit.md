# Orbivisor 계획 86: 오버커밋률 설정 (CPU·메모리) — 설정 가능한 비율·최대치 제한·하나의 셈·HA 비상 천장·화면의 "할당 3 / 32 vCPU (물리 8 × 4배)" 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** CPU·메모리 오버커밋률을 클러스터 값 + 노드별 덮어쓰기로 설정하고(CPU 기본 ×4.0·1.0~16.0, 메모리 기본 ×1.0·0.5~1.5 — ×1.0 초과는 위험 확인),
할당 가능 = 물리 × 비율을 "들어가나·얼마 남았나"를 묻는 **모든** 곳(켜기·만들기·고정 노드 켜기·마이그레이션·핫플러그·비우기·균형 조정·되돌아가기·권고 적용·
복제·DR·VMware 이전·`/vm-checks`·HA 예약·HA 복구·시뮬레이션·N+1·예측·용량 경보·용량 보기)이 같은 함수 하나로 쓴다. 사용률(%)은 늘 물리 기준.
**설계:** `docs/superpowers/specs/2026-12-03-overcommit-design.md`(§1 표 M1~M25가 고칠 곳 목록).
**선행:** 계획 64(전용 CPU·hugepages·`small_memory_mib`), 75(`GET /capacity`), 81(예측·시뮬레이션·`failure_outcome`·용량 경보), 대시보드 2차(`AllocValue`).

## 범위
| 포함 | 제외 |
|---|---|
| `SettingsSpec.overcommit`(클러스터 % + `nodes` 덮어쓰기 + `memory_ack`), 기능 `overcommit`, 검증·확인·감사·이력·선언형 | 메모리 되찾기(벌룬·KSM·압박 지표) |
| `Inventory::room`·`room_fits`(하나의 셈), `fits`에 한도, 따로 셈 지우기(M5~M11·M14·M20·M21) | 부하 따라 비율을 스스로 바꾸기(동적 비율) |
| `Admission::Failover`(HA: CPU ×16까지, 메모리 max(설정, ×1.0)까지) | 균형 조정기가 초과 노드에서 빼내기 |
| `POST /overcommit/preview`, `GET /capacity` `limits`, 예측 기본 비율 = 설정, 경보 `overcommit_exceeded`, 새 클러스터 기본값 설치 | CPU steal·준비 시간 지표, 예약·몫(shares), 스토리지 오버커밋 |
| CLI `settings set overcommit.*`·`node overcommit`·`overcommit preview`, 웹 설정 섹션·노드 덮어쓰기·대시보드 분모·오류 문구 | 옛 판으로 되돌리기(설정을 쓴 뒤) |

## 단계 (이 차례로, 단계마다 리뷰 후 main에)
| 단계 | 내용 | 파일 | 시험 | 완료 기준 | 의존 |
|---|---|---|---|---|---|
| 86-1 | **모델·설정 API·CLI**: `orbivisor-types/src/overcommit.rs`(`OvercommitSettings{cpu_pct, memory_pct, memory_ack, nodes}`·`NodeOvercommit`·`MemoryRiskAck`, 상수 `DEFAULT_CPU_PCT=400`·`MIN/MAX_CPU_PCT=100/1600`·`DEFAULT_MEMORY_PCT=100`·`MIN/MAX_MEMORY_PCT=50/150`, 순수 `effective(node)`·`allocatable(node, s)`·`vm_shared_vcpus(vm)`·`validate`), `SettingsSpec.overcommit`, 기능 상수 `overcommit`(`node.rs` FEATURES 끝). API `settings.rs`: `PATCH /settings`의 `overcommit`(병합: `nodes.{id}: null` 지움, `overcommit: null` 옛 동작)·`acknowledge_memory_risk`(→ `memory_ack{by, at, max_pct}`, 모두 ≤100이면 지움)·기능 게이트(검증보다 먼저)·감사 설명·지운 노드 항목 걷기(설정 쓰기·`DELETE /nodes`). 선언형 `kinds/settings.rs` 칸. OpenAPI(`minimum/maximum`)·`gen:api`. CLI `settings set overcommit.cpu=… overcommit.memory=… overcommit=off --acknowledge-memory-risk`, `node overcommit <node> --cpu/--memory/--reset` | `orbivisor-types/src/{overcommit,settings,node,lib}.rs`, `orbivisor-api/src/{settings,cluster}.rs`(노드 지우기), `declarative/kinds/settings.rs`, `orbivisorctl/src/cli.rs`, `web/src/api/schema.d.ts` | 단위: `allocatable` 표(스레드·예약·전용 × 100/125/400/1600, hugepages 있음·없음 × 50/100/150, floor 경계, 공유 스레드 0), `vm_shared_vcpus`(전용 0, 도는 vCPU가 더 큼), 검증 표. API(`tests/overcommit.rs`, FakeStorage): 범위 400 `invalid_overcommit`, 확인 없는 >100 409 `memory_risk_unacknowledged`, 더 올리면 다시 확인, 위트니스·없는 노드 400, 옛 노드 섞임 409 `cluster_upgrading`, 감사 줄·설정 이력, `null` 되돌리기. CLI 인자 시험 | 설정을 쓰고 읽고 되돌릴 수 있고, 아직 **어떤 결정도 바뀌지 않음**(기존 시험 전부 통과) | — |
| 86-2 | **하나의 셈과 막는 곳**: `Inventory.limits`(load가 설정에서), `Inventory::room(node, skip, assign) -> Room{vcpus, memory_mib, allocatable}`(한도 없으면 지금 셈 그대로 — vCPU 무한), `Assign::indexed`의 `Sums`에 공유 vCPU 합, `placement::free_mib`·`allocated_mib`·`free_memory_mib`를 `room` 위로. `fits`에 `room_fits`(한도 있을 때만, `Admission` 인자 — 이 단계는 `Normal`만). 따로 셈 바꾸기: 마이그레이션 `vms.rs:2820`, 메모리 핫플러그 `vms.rs:2417`, **vCPU 핫플러그 새 검사**(`SetVcpus`), 고정 노드 켜기 `starts_on`(`vms.rs:232`), 비우기 `tasks/drain.rs:454`, 균형 `balance.rs:255,478,691,819`, 되돌아가기 `balance.rs:951`, 권고 적용 `placement_api.rs:206`, 점수 `score.rs:253`, 판 `placement_board.rs:125` — 한도가 있으면 보통 메모리 × 비율 분모. 거절 글·409 `overcommit_cpu`·`overcommit_memory`(`no_node` 노드별 까닭에도), `/vm-checks` 경고 `overcommit`(VMware 이전은 경고로 남음), 복제·복원 `tasks/clone.rs:438`·DR(`vm_action` 그대로)은 `fits`로 자동 | `orbivisor-api/src/{scheduler,placement,score,placement_board,placement_api,balance,vms,vm_checks}.rs`, `tasks/{drain,clone}.rs` | **동치 성질 시험**: 한도 없는 무작위 Inventory 200개에서 `room`이 지금 `free_memory_mib`·`free_mib`·`allocated_mib`와 같고 `schedule_with`·`balance::plan`·`pick_target` 결과가 같음, 표·표 없이 같음. 단위: `fits`가 vCPU·메모리 한도로 노드를 뺌, 경계. API(FakeStorage): 만들기(켜진 채)·켜기가 다른 노드로·없으면 409 `no_node`(까닭 글), 고정 노드 켜기, 마이그레이션 409 `overcommit_cpu`, vCPU·메모리 핫플러그 409, 비우기가 자리 없는 VM을 남기고 까닭, 균형 조정이 고르지 않음, 복제 켜기 Task 실패 글, `/vm-checks` 경고 글(가장 여유 있는 노드 이름) | 설정한 클러스터에서 M3~M11·M16~M21이 한도를 지키고, 설정 없는 클러스터는 바이트 단위로 같음 | 86-1 |
| 86-3 | **HA·시뮬레이션·용량·예측·경보·기본값**: `Admission::Failover`(CPU 천장 ×16, 메모리 max(설정, 100 %)) — `ha::pick`·`recovery_pick`(`ha.rs:1656,1763`)·`failure_outcome`(`simulate.rs:78`)가 씀, 못 놓은 까닭 "no node has memory room even for a failover restart". `SimNodeAfter.overcommitted` 뜻 = 설정 비율 넘음. `ha_room`(`scheduler.rs:1028`) 용량·예약 = 할당 가능 메모리(한도 있을 때). `POST /overcommit/preview`(쓰지 않음, 노드별 전·후·바로 초과·N+1 전·후). `GET /capacity` `limits`(노드·합, 셈은 86-2의 `room`과 같은 켜기로 된 VM 기준). `GET /forecast` 기본 비율 = 설정(노드별 실효, 응답 `ratio_source`), 메모리 기준 × 메모리 %, 경보 `capacity_runway`가 설정 따름(`alerts/engine.rs:1281`). 경보 조건 `overcommit_exceeded{resource}`(노드, 리더) + 기본 규칙 한 번(`status.alerts.overcommit_defaults_installed`). 새 클러스터 기본값: 리더가 모든 노드가 `overcommit`을 알 때 한 번, 템플릿 아닌 VM이 없으면 ×4·×1 쓰기, 아니면 표지만(`status.overcommit_defaults_checked`). CLI `overcommit preview`, `capacity`·`node show`의 "할당 3 / 32 (물리 8 × 4.0)" | `orbivisor-api/src/{ha,simulate,simulate_api,scheduler,forecast,dashboard,settings}.rs`, `alerts/engine.rs`, `orbivisor-types/src/{capacity,forecast,simulate,alert,settings}.rs`, `orbivisorctl/src/{cli,alerts}.rs` | HA 3노드(`ha.rs` 시험 꼴): ×1.0에서 노드 장애 → 물리 안에 드는 VM만, CPU는 ×16까지 넘김, 미리 고르기·`POST /simulate`·`/ha/readiness`가 같은 답(같은 함수). `ha_capacity` 할당 가능 기준. 미리 보기가 리비전을 바꾸지 않음, 바로 초과 노드. `limits` 값·`over_*`(비율을 낮춘 뒤 도는 VM 그대로). 예측 기본 비율 = 설정·질의가 이김. 경보 평가(`for_secs`)·기본 규칙 한 번. 기본값 설치: 빈 클러스터만 씀, VM 있으면 표지만, 다시 돌지 않음. 동치: 설정 없으면 HA·시뮬레이션·예측·용량 응답이 지금과 같음 | HA·N+1·예측·경보·용량 보기가 86-2와 같은 셈, 새 클러스터는 ×4·×1로 시작 | 86-2 |
| 86-4 | **웹 설정·노드 덮어쓰기**: `web/src/settings/OvercommitSection.tsx`(`HaSection` 옆, 줄 + 저장 막대 `draft.tsx`·`save.ts`): CPU·메모리 숫자 칸(배, 0.05 단위 표시·% 저장), 쉬운 설명, 메모리 > 1.0이면 경고 상자 + "위험을 알고 적용합니다" 체크(없으면 저장 꺼짐), 노드별 덮어쓰기 목록, 저장 막대 "할당 가능 vCPU 24 → 96 · 바로 초과가 되는 노드 …"(`POST /overcommit/preview`), 한도가 없으면 권유 상자 + "추천값 넣기", 설정 찾기(`SettingsSearch`) 낱말. 노드 상세(`nodes/NodeDetailPage.tsx`) CPU·메모리 칸의 "이 노드 8배"·[바꾸기] 대화상자(값·클러스터 값으로·미리 보기 한 줄·확인). i18n ko/en | `web/src/settings/*`, `web/src/nodes/*`, `web/src/i18n/*` | vitest: 범위 밖 값 저장 꺼짐, 확인 체크 흐름, 저장 막대 전→후 문구(가짜 미리 보기), 권유 상자는 한도 없을 때만, 노드 대화상자 병합 요청 모양(`nodes.{id}`만), 옛 서버(칸 없음)면 섹션 숨김 | 화면에서 설정·덮어쓰기·확인·되돌리기를 하고 무엇이 바뀌는지 미리 봄 | 86-3 |
| 86-5 | **웹 대시보드·용량·오류 문구**: `AllocValue`에 할당 가능 분모 — `ResourcesWidget`·`NodesOverview`·`dashboard/texts.ts`·`CapacityWidget`: "할당 3 / 32 vCPU (물리 8 × 4배)"(`home.allocOfLimit`), `limit` 1, 만든 VM 전체 줄(중립, "모두 켜면 한도를 넘음"). 한도 없으면 지금 화면 그대로(`CPU_OVERCOMMIT_LIMIT` → `LEGACY_CPU_WARN_RATIO`, `physical/capacity.ts:12,94`의 "문제만"은 `limits.over_*` 우선). 노드 카드 "초과" 꼬리표. 용량 예측·시뮬레이션 탭 비율 기본 = 설정("설정값 4.0 — 바꿔 보기"). 오류 문구 `overcommit_cpu`·`overcommit_memory`·`memory_risk_unacknowledged`·`invalid_overcommit`(`i18n/errors.ts`), `/vm-checks` 경고 그리기. 대시보드 권유 한 줄(한도 없을 때, 설정으로 링크) | `web/src/dashboard/*`, `web/src/physical/capacity.ts`, `web/src/capacity/*`, `web/src/i18n/*` | vitest: 분모·글·배수(한도 있음·없음·덮어쓴 노드), 초과 꼬리표, "문제만" 거르기, 만든 VM 전체 > 할당 가능 문구, 오류 문구 ko/en, 옛 서버(`limits` 없음) 그대로 | 대시보드·노드 표·용량 화면이 설정 한도를 분모로, 한도 없는 클러스터는 지금과 같음 | 86-3 |
| 86-6 | **마무리**: web-it e2e(설정에서 CPU ×1 → 대시보드 "초과" → 새 VM 켜기 409 문구 → ×4로 되돌림, 메모리 ×1.2 확인 흐름), 폭 4 × 언어 2 × 테마 2 스크린샷 가로 넘침 0·axe 0, 문서(`docs/guide/` 오버커밋 안내 — 값의 뜻·VMware·Proxmox·Nova와 견줌·HA 비상 천장·되돌리기, 용어집, `docs/index.md`), `data-format.txt` 새 지문(같은 번호 1 + 설명), 실험실 확인(설계 §8 차례), main CI·svc01 일반 시험·GitHub 탐침 | `web/it/*`, `docs/guide/*`, `docs/index.md`, `crates/orbivisord/src/data-format.txt` | e2e·스크린샷·svc01·탐침 | 아래 완료 기준 모두 | 86-1~86-5 |

## 서버 몫 요약
- **모델**: `SettingsSpec.overcommit` 하나(클러스터 % + 노드 덮어쓰기 + 메모리 위험 확인) + 기능 상수 `overcommit`. `NodeSpec`은 바꾸지 않는다.
- **셈**: `Inventory::room` 하나가 남은 vCPU·메모리를 낸다. `fits`가 그것을 보므로 스케줄러·HA·비우기·균형·마이그레이션·복제·DR·`/vm-checks`가 같은 답. 한도가 없으면 지금 셈 그대로.
- **새 끝점**: `POST /overcommit/preview`. **확장**: `PATCH /settings`, `GET /capacity` `limits`, `GET /forecast` 기본 비율, 경보 `overcommit_exceeded`.
- **CLI**: `settings set overcommit.*`, `node overcommit`, `overcommit preview`.

## 첫 화면 묶음 예산
- 계획 77·80 예산(479 KB)을 넘지 않는다. 설정 섹션·노드 덮어쓰기 대화상자는 늦게 받는 조각, 대시보드 글 바꿈은 문구만.

## 완료 기준 (계획 86)
- [ ] 설정 CPU ×1.0~×16.0·메모리 ×0.5~×1.5, 클러스터 값 + 노드 덮어쓰기, 메모리 ×1.0 초과는 확인(누가·언제·몇 %)이 감사·이력에 남음
- [ ] 설계 §1 표의 M1~M25 모두 `room` 하나를 씀(따로 셈 0 — `grep`으로 `status.memory_mib as i64 -` 같은 셈이 남지 않음)
- [ ] 한도를 넘는 켜기·만들기·마이그레이션·핫플러그(vCPU·메모리)는 409 `overcommit_cpu`·`overcommit_memory`와 사람 말 까닭, 비우기·균형 조정은 그 노드를 고르지 않음
- [ ] HA 복구는 CPU ×16까지 넘기고 메모리는 max(설정, ×1.0)까지, 못 켠 VM은 미리 고르기·N+1·시뮬레이션에 같은 까닭으로 보임
- [ ] 비율을 지금 할당 아래로 낮춰도 도는 VM 그대로, 노드 "초과" 표시·경보 `overcommit_exceeded`
- [ ] 설정 없는(업그레이드한) 클러스터의 모든 응답·결정이 지금과 같음(동치 시험), 권유가 보임. 새 클러스터는 ×4·×1로 시작
- [ ] 대시보드·노드 상세에 "할당 3 / 32 vCPU (물리 8 × 4배)", 사용률은 물리 기준, 설정 저장 막대에 "할당 가능 vCPU 8 → 32"
- [ ] 예측·용량 경보의 기본 비율 = 설정, 질의로 "만약"
- [ ] 폭 1024·1280·1440·390 × ko/en × 라이트/다크 가로 넘침 0, axe 0
- [ ] 이 Mac(fmt·clippy·Rust·웹·e2e)·svc01 일반 시험·GitHub 탐침, main CI, 첫 화면 묶음 예산
- [ ] 실험실 확인(설계 §8: 권유 → 미리 보기 → 저장 → 노드 덮어쓰기로 켜기 막힘 → 메모리 확인 → 되돌리기)

## 알고 받아들인 제한
- 메모리를 되찾는 장치가 없어 메모리 최대는 ×1.5, ×1.0 초과는 실제 사용이 넘치면 OOM이 날 수 있다(확인으로 알림).
- 설정을 쓴 뒤 옛 판으로 되돌리기는 지원하지 않는다(`overcommit: null`·경보 규칙 지운 뒤에는 됨 — 계획 73·76·81과 같음).
- 초과 노드에서 VM을 빼내지 않는다(새 자리만 막음).
- 한도를 켠 클러스터에서 HA는 보통 메모리를 넘겨 켜지 않는다(지금은 넘겨 켬) — 설계 §5.3.
- vCPU 한도는 "켜기로 된 VM" 기준이라 꺼진 VM을 많이 만들어 둘 수 있다(켤 때 막힘 — 화면이 "모두 켜면 넘음"으로 알림).

## 실행 후 기록
- **86-1** (`feat/plan86-overcommit`): `orbivisor-types/src/overcommit.rs`(상수·`OvercommitSettings`·`allocatable`·`shared_vcpus`·
  `validate`), `SettingsSpec.overcommit`, 기능 `overcommit`(FEATURES 끝 — `ai-assistant` 뒤), `PATCH /settings`의 `overcommit`·
  `acknowledge_memory_risk`(400 `invalid_overcommit`, 409 `memory_risk_unacknowledged`·`cluster_upgrading`, 감사 설명), 노드 지우기가
  덮어쓰기를 지움, 선언형 칸, CLI `settings set overcommit.cpu|memory|overcommit=on|off --acknowledge-memory-risk`·
  `node overcommit`, OpenAPI·`schema.d.ts`, `data-format.txt` 같은 번호 1. 설계 §11 세 물음은 추천안 채택(설계 §11.1).
- **86-2**: `Inventory.limits`·`Inventory::room`·`room_check`·`RoomNeed`·`RoomRefusal`(409 `overcommit_cpu`·`overcommit_memory`),
  `placement::small_free`·`committed`(표 `Assign::indexed`에 차지한 노드별 공유 vCPU·보통 메모리 합), `fits`에 한도(설정 있을 때만).
  막는 곳: 만들기·켜기(`fits`), 고정 노드 켜기(`room_starts` — 다른 노드로, 없으면 409 `overcommit_*`), 마이그레이션(`room_receives`
  → 409), vCPU(새)·메모리 핫플러그(409), 비우기(`overcommit_hint` 까닭), 균형 조정(`target_ok`·슬롯·규칙 바로잡기), 되돌아가기
  (`free_memory_mib` → `room`), 권고 적용(`placement_api`), HA 예약(`ha_room` 할당 가능 기준), 점수·배치 판(보통 메모리 분모),
  복제·복원·템플릿 켜기·DR(`fits` 그대로), `/vm-checks` 경고 `overcommit`(VMware 이전은 경고로 남음). 동치 시험
  `overcommit_equivalence.rs`: 고정 씨앗 무작위 Inventory 200개 × 결정 22,595줄의 FNV 요약이 계획 86 전 코드의 값과 같음.
  HA 복구는 86-3까지 보통 한도(설계 §11.1-3).
- **86-3**: `Admission{Normal, Failover, Unlimited}`·`room_check_as`·`vm_fits_admit`·`replica_fits_admit`, `Allocatable::failover`
  (CPU = 공유 스레드 × max(설정, ×16.0), 메모리 = 보통 메모리 × max(설정, ×1.0) — 비상이 스스로 물리를 넘기지 않고, 위험을 확인한
  ×1.3·×1.5만 그만큼). `ha::pick`에 `admission` — 죽은 노드 복구(`recovery_pick`·`recover_vm`의 미리 고른 대상 재검사)는
  `Failover`, 살아 있는 노드의 다시 켜기(너무 자주 실패한 VM 옮기기·HA 검사 옮기기)는 `Normal`. 비상 천장에도 들지 않으면
  `failover_shortfall` 까닭 `HA cannot find a node for this VM: no node has memory room even for a failover restart; most room: …`
  (vCPU면 `vCPU room`). `failure_outcome`(미리 고르기·`POST /simulate`·`/ha/readiness`·`ha_capacity_insufficient`)이 같은 함수.
  `SimNodeAfter.overcommitted` = 한도가 있으면 설정 비율(할당 가능)을 넘음(비상으로 허용됨), 없으면 지금 뜻 그대로 + 새
  `limits?: NodeLimits`. 새 모듈 `overcommit_api.rs`: `GET /capacity` 노드 `limits`(`NodeLimits` — 비율·출처·공유 스레드·보통
  메모리·할당 가능·켜기로 된 VM 몫(`placement::committed`)·만든 모든 VM 몫(`spec.node`, 템플릿 빼고)·`over_cpu`·`over_memory`)과
  `totals.limits`(`LimitTotals`, 온라인 노드), `overcommit_suggested`(모든 노드가 기능을 아는데 설정 없음). `POST /overcommit/preview`
  (루트 `cluster.read`, 기능 게이트, 쓰지 않음): 몸 `OvercommitPreviewRequest{cpu_pct?, memory_pct?, nodes?}`(지금 값에 합침 — 없으면
  추천값), 답 `OvercommitPreview{settings, nodes[{before?, after}], totals_before?, totals_after, over[], blocked_vms[], hidden_vms,
  ha_before?, ha_after?}`. 예측: `ratio_source: settings|query|default`·`memory_ratio`, 설정이 있으면 노드마다 실효 비율(할당
  vCPU·할당 메모리 기준만 — 실제 사용은 물리), 질의가 이김, 경보 `capacity_runway`도 `forecast::effective`. 경보 조건
  `overcommit_exceeded{resource: cpu|memory|any}`(리더, 노드, 트리 안 됨, 기능 `overcommit`)와 기본 규칙
  `default-overcommit-exceeded`(warning, 5분) — 계획 82 이름 목록 표지로 한 번(따로 표지 칸 없음). 새 클러스터 기본값
  `ensure_overcommit_defaults`(janitor 리더 tick): 표지 `status.overcommit_defaults_checked`, 템플릿 아닌 VM이 없고 설정이 없을
  때만 ×4.0·×1.0(시스템 감사 `settings.update`), 아니면 표지만. CLI `overcommit preview [--cpu --memory --node]`, `capacity`의
  `svc01: vCPU allocated 3 / 32 (8 threads × 4.0, cluster); memory allocated …`·권유 줄, `forecast --vcpu-ratio`는 선택(없으면
  설정), `alert rule create --condition overcommit_exceeded`. OpenAPI·`schema.d.ts`·`web/src/rules/tree.ts`(새 잎 종류의 대상),
  `data-format.txt` 같은 번호 1. 동치 요약 `0x3473c3469d4c2b0e` 그대로.
  (리뷰에서 바뀜: 새 클러스터 기본값은 리더의 "VM이 없으면"이 아니라 bootstrap이 만들 때 쓴다 — 아래 리뷰 I4.)
- **86-4** (`e0ff6f32`): 설정 › 일반 "오버커밋(할당 배율)" 카드(`OvercommitSection` — 켜고 끄기, CPU·메모리 배율, 메모리 위험 상자와
  확인 체크, 누가·언제 확인, 노드별 배율 목록), 저장 막대의 미리 보기(`POST /overcommit/preview`, 입력이 멈춘 뒤 400 ms), 노드 배율
  대화상자(`NodeOvercommitDialog` — 노드 상세·노드 목록 ⋯ "노드 배율"), 권유(`overcommit_suggested` — 설정 카드·홈, 사용자별로 닫음).
- **86-5** (`896fba14`): `limits`가 있으면 홈 자원 카드·노드 카드·자세히 판·노드 상세의 "할당" = 켜기로 된 VM ÷ 할당 가능("할당 3 /
  32 vCPU · 물리 8 × 4배"), "초과" 꼬리표, "만든 VM 전체"·"모두 켜면 넘음", "문제만" 거르기, 용량 계획의 비율 출처·"바꿔 보기"·비상 복구
  표시, 오류 문구 ko/en, 경보 `overcommit_exceeded` 편집. `limits`가 없으면 지금 화면 그대로(`LEGACY_CPU_WARN_RATIO`).
- **리뷰** (86-6 앞, main `7340dab3` 합침 뒤): I1 꺼진 채 두는 HA VM은 복구 때 한도를 보지 않음(`ha::recovery_admission` —
  `recover_vm`·`recovery_pick`, 같은 함수라 N+1·시뮬레이션·미리 보기도) + 3노드 HA API 시험(`tests/ha.rs`). I2 켜진 채 그 노드에
  두는 VM이 몫을 늘리면(다음 껐다 켜기에 적용되는 바뀜·켜진 채 노드를 준 만들기 포함) `prepare`가 `room_check` → 409 `overcommit_*`,
  `reboot`는 다음 켜기 크기가 크면 끄기 전에 같은 검사(`RoomNeed::fits_start`·`running`). I3 미리 보기: 노드별 합의 표(`Assign::indexed`)
  하나를 지금·제안·한도 없는 사본이 함께, 한도 없는 사본 한 번(`overcommit_hint_with`), HA 판정은 쪽마다 한 번(두 쪽을 함께),
  리비전·정규화한 제안 5초 캐시(가리기 전 결과 — 주체마다 가림), 주체마다 하나씩(429 `busy`, 웹은 세 번까지 다시 물음), viewer
  그대로. 20노드 × VM 2,000 시험: 고치기 전 디버그 14초 → 1.4초(시험 한도 디버그 5초·release 500 ms). I4 새 클러스터 기본값은
  bootstrap(`install_new_cluster_overcommit` — `orbivisord` `create_cluster`)이 첫 설정에 추천값과 표지 `created_with_overcommit_defaults`를
  한 번에 쓴다. 리더의 `ensure_overcommit_defaults`와 표지 `overcommit_defaults_checked`는 없앴다(빈 업그레이드 클러스터 오인·사람의
  `null`과 겨룸). I5 선언형 적용·이력 되돌리기는 메모리를 지금 확인한 %보다 올리면 명시 확인(주석
  `orbivisor.io/acknowledge-memory-risk: "true"`, 되돌리기 요청 `acknowledge_memory_risk`)이 있어야 하고 없으면 그 단계가
  `memory_risk_unacknowledged`로 막힘, 확인 말은 적용·되돌리기 요청과 단계 감사 줄에(`Adapter::audit_note`·`Step.note`). M1 설계
  §11.1-3 글, M2 `overcommit_exceeded`는 온라인 노드만, M3 미리 보기·웹 `memoryRisk`가 지운 노드의 덮어쓰기를 무시, M4 메모리 배율을
  바꾸면 확인 체크가 풀림(설정·노드 대화상자), M5 "바이트 단위로 같음" 글을 "결정은 같고 응답에 선택 칸이 더해짐"으로, M6 비우기의 한도
  까닭은 묶음 합(`overcommit_bundle_hint`), M7 "모두 켜면 넘음" 풍선 도움말(노드에 놓인 VM만), M8 CLI 배수는 소수 둘째 자리까지(더 잘게면
  거절), M9 확인이 덮는 바꿈은 `memory_ack`을 다시 적지 않음. 시험 빈칸: 동치 요약에 `recovery_pick`·`failure_outcome`(계획 86 전에 있던
  칸만)·HA VM의 `ha_capacity`·꺼진 채 두는 HA VM(순번 i % 4 == 3)을 더함 — 새 요약 `0x9e6430d5f40c3e5e`(26,298줄)은 계획 86 전 코드
  (`ddb43b3c` = `f80aa0e0^`)를 버리는 worktree에 꺼내 같은 시험 파일을 넣고(`ha::pick`의 `admission` 인자만 빼고, `drain::pick_target`을
  `pub(crate)`로) 돌려 얻었다. 그 밖에 viewer·범위 토큰의 PATCH 403, 폴더 사용자의 미리 보기 `hidden_vms`(API), 오프라인 노드 경보.
- **86-6**: web-it e2e `overcommit.spec.ts`(`browser_sets_overcommit_limits` — 새 클러스터가 ×4·×1로 시작함을 확인한 뒤 끄고, 설정에서
  미리 보기를 보고 켜 CPU ×1.0 저장 → 홈 "할당 0 / n vCPU · 물리 n × 1" → 공유 스레드보다 vCPU가 하나 많은 고정 VM 켜기가 409
  `overcommit_cpu` 쉬운 말 → 노드 배율 ×2.0 대화상자 → 홈 "이 노드 ×2"), 문서 [용량 계획 › 오버커밋(할당 배율)](../../guide/capacity.md#오버커밋할당-배율)
  (뜻·기본과 상한·VMware·OpenStack·Proxmox 근거·메모리 위험·HA 비상 천장·미리 보기·경보·CLI·선언형), HA 안내 한 단락, 용어집,
  `docs/index.md`, `data-format.txt`(같은 번호 1). 실험실 확인(설계 §8)·스크린샷 묶음은 남음.
