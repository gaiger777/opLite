<!-- 상태: 구현 완료(87-1~87-7), main 합침 — 실험실 확인 통과(2026-12-05, main 0bb16555), GitHub 탐침·main CI는 통제자 -->
# Orbivisor 계획 87: VM 사용량 계량(빌링 지표) — 할당 구간·실행 시간·CPU·디스크·네트워크 바이트와 패킷의 원장, 기간별 합, 사용량 화면 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** VM마다 할당 구간(실효 vCPU·메모리·붙은 볼륨 크기·전원, 보류 값, 누가·무엇으로 바꿨나)과 사용 합(CPU 초·디스크 바이트·횟수·게스트 기준
받은/보낸 바이트와 **패킷**)을 VM을 지운 뒤에도 남는 추가만 하는 원장에 쌓고(Raft 로그로 옮기고 스냅샷 밖 곁 장부 `metering.redb`에 — 구성원마다 한 벌),
카운터 초기화·마이그레이션·노드 정지·늦은 자료를 견디며 빈틈은 `coverage`·품질로 드러내고, 기간(1시간·1일·1주·1달·1년·달력·사용자 지정)별 합을
API·CLI·CSV·화면(`/usage`, VM 상세 모니터 › 사용량, 네트워크 차트 기간 합)으로 본다. 요금·청구서는 하지 않는다.
**설계:** `docs/superpowers/specs/2026-12-03-metering-design.md`(§6.1 표 C1~C15가 덮을 쓰기 길, §9 시험 목록, §12 주인 물음).
**선행:** 계획 54(`RunningHardware`), 60(표본기·RRD), 62·83(폴더·권한), 73(`Attributed`·`ChangeMeta`), 79(데이터 형식·soak), 85(화면 틀).

## 범위
| 포함 | 제외 |
|---|---|
| `orbivisor-types/src/metering.rs`(모양·사건·칸·품질·구간 셈·기간 자르기·반올림), 설정 `SettingsSpec.metering`, 기능 `metering` | 요금표·청구서·통화·세금·기간 잠금 |
| 상태 머신 적용 때 사건 파생(C1~C15), VM·볼륨 status 쓰기를 리더 시각으로 싸기, 활성화 `baseline` | 폴더 쇼백(비용), 할당량 연결 |
| 곁 장부 `metering.redb`(사건·시간 칸·날 합·보존 접기), 빈 구간 메우기 피어 RPC | 스냅샷·백업 저장소, thin 실제 바이트, 떠 있는 IP·LB, 장치 통과 |
| 노드 계량기(차이의 합·초기화 견딤·마지막 읽기·체크포인트·대기열), tap 패킷 읽기, `Command::Meter`, 열린 칸 RPC | 노드 인터페이스 패킷, 패킷 버림·오류 |
| `/v1/usage/*` 질의·CSV/JSON 내보내기(결정적)·권한(그때 폴더), CLI `usage` | 바깥 시계열 DB, `/metrics` 누적 카운터(후속) |
| 웹 `/usage`(VM별·폴더별·붙지 않은 볼륨), VM 모니터 탭 `[지표 \| 사용량]`, 네트워크 차트 기간 합, 문서 | 여러 클러스터 장부 합치기, 볼륨 줄이기 기능 |

## 단계 (이 차례로, 단계마다 리뷰 후 main에)
| 단계 | 내용 | 파일 | 시험 | 완료 기준 | 의존 |
|---|---|---|---|---|---|
| 87-1 | **모델·순수 셈·설정**: `orbivisor-types/src/metering.rs` — `BillingShape{power, vcpus, memory_mib, configured_vcpus?, configured_memory_mib?, cpu_policy, hugepages, disks[volume id], nics, nics_tap, folder{id, path}, name, template, node}`·`VolumeShape{size_bytes, pool{id,name,backend}, format, linked, content, folder}`, 순수 `shape_of(vm, resolve_volume)`(실효 = 돌면 `RunningHardware::vcpus()`·`memory_now()`, 아니면 스펙 — 설계 §3.1·§6.2)·`volume_shape`·`diff → Option<EventKind>`, `MeterEvent{subject, at_ms, raft_index, kind, shape, changed_by{actor, source, task, request}}`, `UsageSlot{vm, hour, node, instance, rev, cpu_ns, disk_{read,write}_{bytes,ops}, net_{rx,tx}_{bytes,packets}, measured_ms, quality}`·`Quality` 비트(설계 §5.6), 구간 셈 `segments(events, from, until)`·`attach_join`(VM 붙음 ∩ 볼륨 크기)·정수 적분(vCPU·ms, MiB·ms, 바이트·ms u128)·마지막 반올림(소수 셋째, GiB = 1024 MiB)·`coverage`, 기간 자르기 `periods(from, until, step, tz)`(`jiff`, ISO 주, 정시 아닌 오프셋 `hour_aligned`), 고정 기간 이름. `SettingsSpec.metering{enabled, hourly_retention_days 400(31~1100), retention_years 5(1~10)}`·검증·`PATCH /settings`·선언형 칸·감사 설명, 기능 상수 `METERING = "metering"`(FEATURES 끝). OpenAPI 스키마만(끝점은 87-4) | `orbivisor-types/src/{metering,settings,node,lib}.rs`, `orbivisor-api/src/{settings,declarative/kinds/settings}.rs`, `Cargo.toml`(`jiff`) | 단위: C1~C15 각각의 앞/뒤 VM → 사건 0/1개·값(핫플러그 실효 vs 보류, 줄이기 실패로 도는 메모리 > 스펙, 꺼진 VM = 스펙, 같은 값 쓰기 = 사건 없음, 복제 상태만 바뀜 = 없음), 붙음 ∩ 크기 구간, 1→2 vCPU 3일째 바뀜의 vCPU·시간, DST 바뀌는 날(America/New_York)·Asia/Kolkata 날 경계, 반올림을 마지막 한 번(합 ≠ 반올림 합의 예), 설정 범위 400 | 모든 셈이 IO 없는 함수로 시험됨, 설정 저장·되돌리기 | — |
| 87-2 | **바뀜 잡기·곁 장부**: `orbivisor-cluster/src/metering.rs` — `metering.redb`(표 `events`·`usage_day`·`usage_daily`·`subjects`·`meta` — 설계 §4.3, 자체 판 1, 모르는 판이면 옆으로 치움), `apply_entries`(`state_machine.rs` 이력 기록기 :136 옆)에서 계량 종류(Vm·Volume)의 앞 값을 쥐고(`apply_command_keeping`) `diff`로 사건을 냄, 시각 = `meta.at_ms`를 subject별 단조로, 열쇠 `(subject, raft_index)`, 곁 장부 먼저 커밋 → `cluster.redb`. `Cluster::attribute`(`cluster.rs:742`)가 `metering`이 모든 노드에 있으면 Vm·Volume status 쓰기(`UpdateStatus`·`UpdateStatusIf`)도 `Attributed`로 쌈(이력 줄은 늘지 않음 — spec만). 활성화: 리더 janitor tick이 모든 노드가 기능을 알고 설정이 없으면 `metering.enabled = true`를 한 번 씀 → 그 엔트리 적용이 모든 VM·볼륨 `baseline`(C15). 빈 구간: `meta.applied` index 구간, `install_snapshot` 뒤 빈 구간 탐지, 피어 RPC `ReadMeteringRange{from_index, to_index, page}`(`orbivisor-peer`)로 이웃에서 받음(열쇠 덮어쓰기), 메우는 동안 `incomplete`. 보존: 구성원마다 하루 한 번 접기·지우기. 관찰 노드는 장부 없음 | `orbivisor-cluster/src/{metering,state_machine,cluster,store}.rs`, `orbivisor-peer/src/*`, `orbivisor-api/src/janitor.rs`, `orbivisord/src/{bootstrap,member}.rs` | 쓰기 길 행렬: 시험 클러스터에서 C1~C14를 실제 API·Task로(만들기·`update_vm`·핫플러그 Task·켜기/끄기·볼륨 늘리기·복제·배포·복원·VMware 가져오기 흉내·선언형·이력 되돌리기·지운 것 살리기·마이그레이션·지우기) 하고 사건 수·값·`changed_by`를 봄, 같은 값 쓰기 0개, 다시 적용(곁 장부 커밋 뒤 죽음 흉내) 같은 줄, 리더 바뀜에서 시각 단조, 세 구성원 장부 요약(FNV) 같음, 스냅샷으로 따라잡은 구성원이 메운 뒤 같음, 기능 없는 노드가 있으면 싸기·활성화 없음, status 쓰기 싸기 뒤 `history` 줄 수 그대로, 1년치 넣고 접기 10바퀴 파일 크기 ±10 % | Raft에 쓰인 모든 청구 모양 바뀜이 정확히 한 번 사건이 되고 VM을 지워도 남음, 스냅샷 크기 그대로 | 87-1 |
| 87-3 | **사용 칸 모으기**: 탐침 `tap_counters(name) -> TapCounters{rx/tx_bytes, rx/tx_packets, ifindex}`(`orbivisord/src/metrics/host.rs`, Linux sysfs — 가짜 탐침도), 표본기 `measure_vm`(`sampler.rs:454`)이 tap별·디스크 장치별 카운터를 같이 읽어 새 `orbivisord/src/metering/collector.rs`에 넘김(차트 비율은 그대로). 계량기: 카운터 출처별 기준(CPU = (pid, started_at), 디스크 = (인스턴스, 장치), tap = (이름, ifindex)), 초기화 = 지금 값 전부를 차이로 + `counter_reset`, 게스트 기준 방향, UTC 정시 칸, `measured_ms`. 마지막 읽기 `final_read(vm)` — reconciler 멈춤 길과 마이그레이션 원본 `stop_source`(`tasks/migrate.rs:1253`)가 부름. 1분 체크포인트 `{data_dir}/metering/open.json`(원자 쓰기), 다시 켤 때 같은 인스턴스면 차이 되찾기(정시 넘으면 나눔·`estimated`). 닫기: H+1시간+2분에 `Command::Meter{node, hour, sent_at_ms, slots[≤256]}`(새 명령, 기능 게이트) → 대기열 `metering/outbox/`(커밋 뒤 지움), 늦은 몫은 `rev+1` 전체 칸. 리더가 `Meter`에도 `at_ms` 찍음, 상태 머신이 `usage_day`에 열쇠 `(vm, hour, node, instance)` 덮어쓰기(낮은 `rev` 무시), 시계 차 > 60초 `clock_skew`. 열린 칸 RPC `ReadOpenUsage{vms}` | `orbivisord/src/metrics/{host,sampler}.rs`, `orbivisord/src/metering/*`, `orbivisor-reconciler/src/worker.rs`, `orbivisor-api/src/tasks/migrate.rs`, `orbivisor-cluster/src/{types,leader,state_machine,metering}.rs`, `orbivisor-peer/src/*` | 가짜 탐침·시험 시계: tap ifindex 바뀜·값 줄어듦·NIC 핫플러그·디스크 장치 떼기·QEMU 재시작, 게스트 rx = 호스트 tx, 패킷 합, 데몬 재시작 뒤 되찾기(같은 시간·정시 넘음), 마지막 읽기 있음/없음의 `measured_ms`, 마이그레이션 중간(원본·대상 칸 따로, 합 겹침 0), 같은 `Meter` 두 번·`rev` 덮어쓰기, 대기열 재전송(리더 없음 → 다시), 시계 차 표시, 사용자 모드 NIC `no_tap`, 표본기 tick 시간 +5 % 이하 | 노드가 시간마다 VM별 정확한 차이 합을 장부에 한 번 넣고, 잃은 몫은 `coverage`로 드러남 | 87-2 |
| 87-4 | **질의 API·내보내기·CLI**: `orbivisor-api/src/usage.rs` — `GET /v1/usage/vms`(기간 합 줄, 찾기·폴더(하위 포함)·지운 것·템플릿·정렬·쪽), `GET /v1/usage/vms/{id}`(지운 것도: 구간 목록·`changed_by`·보류·단계 막대 hour/day/week/month/year·합계·`coverage`·품질·`final`·`window`·`open`), `GET /v1/usage/folders`(구간마다 그때 폴더로 나눔), `GET /v1/usage/volumes?attached=false`, `GET /v1/usage/export?kind&format=csv\|json`(흘려 냄, 열·차례 고정, UTC ISO + 시간대 열, 원 정수 칸, 머리 `Orbivisor-Generated-At`·`Orbivisor-Metering-Index`, 감사 `usage.export`). 고정 기간(롤링 5 + 달력 8) + `from`/`until`, `tz`, 지금 시간은 `ReadOpenUsage` 모으기(`fan_out.rs`). 권한: 구간 폴더의 `system.read`, 지운 폴더는 루트, `hidden_segments`. 빈틈 있는 구성원이면 빈틈 없는 구성원으로 넘김, 관찰 노드는 구성원으로. 기능 게이트·없으면 404 `metering_unavailable`. OpenAPI·`gen:api`·`schema.d.ts`. CLI `usage`·`usage vm`·`usage folders`·`usage volumes --unattached`(`-o table\|csv\|json`, 절대 시각·연도) | `orbivisor-api/src/{usage,lib,fan_out}.rs`, `orbivisorctl/src/usage.rs`, `web/src/api/schema.d.ts` | API(FakeStorage — 메모 "새 API 시험은 FakeStorage"): 1→2 vCPU 구간·합, 메모리 늘림·줄임, 볼륨 늘림·바꿈·뗌의 디스크 GiB·시간, 지운 VM, 폴더 옮김 나뉨, 폴더 사용자 몫만·`hidden_segments`, 지운 폴더 → 루트만, 열린 칸 포함·`open`, `final` 7일, 내보내기 두 번 바이트 같음·CSV 열 순서·소수, Asia/Seoul 이번 달 경계, 1,000 VM 한 달 표 ≤ 1 s·VM 하나 1년 ≤ 200 ms(벤치 시험), CLI 표·CSV 스냅숏 | 설계 §7의 질의가 모두 답하고 내보내기가 결정적 | 87-3 |
| 87-5 | **웹 `/usage` 화면**: 사이드바 VM 묶음에 `usage`("사용량", 템플릿 뒤 — `layout/nav.ts`·`nav.test.ts`), `web/src/usage/UsagePage.tsx`(T1 — 화면 탭 VM별·폴더별·붙지 않은 볼륨), 기간 고르기 `UsagePeriodPicker`(롤링 5·달력 8·사용자 지정 날짜+시각, 고른 창을 연도 포함 절대 시각 한 줄 + 시간대), 기준 전환 실행/할당(vCPU·메모리 열), `DataTable` 열 우선순위·고정폭 숫자·큰 수 묶음 + 정확한 값 툴팁·합계 줄, 덮음 < 99 % 주의 + 품질 툴팁, "지금 시간 포함 — 확정 아님", 지운 VM 꼬리표, 찾기·폴더 칩·지운 것/템플릿 체크(거르기 줄 규칙), 내보내기 메뉴(CSV·JSON — 지금 질의 그대로), 줄 → VM 모니터 › 사용량 또는 지운 VM 넓은 서랍(T2, 87-6 부품), 폴더별 트리 표, 붙지 않은 볼륨 표, 빈 상태(계량 시작 전·섞인 판 "모든 노드를 올리면 계량이 시작됩니다"), 휴대폰 카드, 팔레트 낱말, i18n ko/en | `web/src/usage/*`, `web/src/layout/nav.ts`, `web/src/i18n/*` | vitest: 기간 고르기 → 질의(`from`·`until`·`tz`), 절대 시각 글(연도), 기준 전환 열, 합계 줄, 덮음 주의, 지운 VM·폴더 칩·체크, 내보내기 주소, 권한 없는 폴더 줄 없음 + 가려짐 알림, 옛 서버(끝점 없음)면 메뉴 숨김, 표 떨림 없음(`calm`) | 운영자·폴더 사용자가 기간·폴더별 VM 사용량을 표로 보고 CSV로 냄 | 87-4 |
| 87-6 | **웹 VM 상세 사용량·네트워크 기간 합**: VM 모니터 탭에 보기 전환 `[지표 \| 사용량]`(`?tab=monitor&view=usage`, 탭 수 7 그대로), `web/src/usage/VmUsageView.tsx` — 할당 계단 차트(vCPU·메모리·디스크 볼륨별, 꺼진 구간 빗금, 바뀐 곳 표시 → 누가·언제·무엇으로·감사 줄 링크, 보류 ◇ "다음 재시작 때"), 합계 한 줄, 네트워크 막대(시간·날·주·달, 패킷/바이트 전환, 받음·보냄, 올리면 정확한 값·품질), CPU 초·디스크 막대(접힘), 표로 보기(구간 표·단계 표), CSV. 지운 VM용 같은 부품의 넓은 서랍. 지표 보기 네트워크 차트 머리(`charts/MetricChart`·`VM_CHARTS`)에 "이 기간 받음 n 패킷 · n GiB / 보냄 …"(장부 합계, 실제 창 툴팁). 기간 고르기는 지표와 공유 | `web/src/usage/*`, `web/src/vms/VmMetrics.tsx`, `web/src/vms/VmDetailPage.tsx`, `web/src/charts/*`, `web/src/i18n/*` | vitest: 구간 → 계단 점(1 → 2 vCPU 3일째), 꺼진 구간, 바뀐 곳 툴팁 글(연도 포함 절대 시각·누가·출처), 보류 표시, 막대 단위 기본(1일 → 시간별, 1달 → 날별, 1년 → 달별), 패킷/바이트 전환, 네트워크 차트 머리 기간 합 + 옛 서버면 없음, `?view=usage` 주소·뒤로 가기, 지운 VM 서랍 | VM 하나의 할당 바뀜과 기간별 받은/보낸 패킷을 한 화면에서 봄 | 87-4 (87-5와 나란히 가능) |
| 87-7 | **마무리**: web-it e2e(가짜 시계 클러스터: 1 vCPU로 켬 → 3일 뒤 2 vCPU 핫플러그 → 메모리 늘림·줄임 → 볼륨 늘림·새 볼륨으로 바꿈 → 마이그레이션 → 지움 → `/usage`·VM 사용량·CSV가 그대로), 폭 1024·1280·1440·390 × ko/en × 라이트/다크 스크린샷 가로 넘침 0·axe 0, 문서(`docs/guide/` 사용량 안내 — 무엇을 재나·청구 기준 셋·실효와 보류·품질 표시·확정·시간대·CSV 열 사전·OpenStack·VMware와 견줌, 용어집, `docs/index.md`), `data-format.txt`(같은 번호 1 + 판단: `Meter`·싼 status 쓰기·`metering.redb` 자체 판), soak에 곁 장부 크기 열(`scripts/soak-lab.sh`·`soak node1 store`), 실험실 확인(svc01·svc02: `iperf3`·`ping -c N` 패킷 수와 장부 합 1 % 안, 마이그레이션 중 트래픽, 노드 하나 끈 동안 `coverage`), main CI·svc01 일반 시험·GitHub 탐침 | `web/it/*`, `docs/guide/*`, `docs/index.md`, `crates/orbivisord/src/data-format.txt`, `scripts/soak-lab.sh`, `docs/reliability.md` | e2e·스크린샷·svc01·탐침·실험실 | 아래 완료 기준 모두 | 87-1~87-6 |

## 서버 몫 요약
- **모델**: `orbivisor-types/src/metering.rs`(순수) + 설정 `SettingsSpec.metering` + 기능 `metering`.
- **원장**: 상태 머신 적용 때 파생(할당 사건) + `Command::Meter`(사용 칸) → 구성원마다 스냅샷 밖 `metering.redb`. 빈 구간은 이웃에서 메움.
- **새 명령·RPC**: `Command::Meter`, 피어 `ReadMeteringRange`·`ReadOpenUsage`. **바뀜**: `Cluster::attribute`가 Vm·Volume status 쓰기도 쌈.
- **새 끝점**: `GET /v1/usage/{vms, vms/{id}, folders, volumes, export}`. **CLI**: `usage`.

## 첫 화면 묶음 예산
- 계획 77·80 예산(479 KB)을 넘지 않는다. `/usage`와 VM 사용량 보기는 늦게 받는 조각, 네트워크 차트 머리는 문구만.

## 완료 기준 (계획 87)
- [x] 설계 §6.1 C1~C15 모든 쓰기 길이 정확히 한 번 사건이 되고(같은 값 쓰기 0), 사건에 실효·보류 값과 누가·무엇으로가 남음
- [x] VM을 지워도 사건·사용 칸이 남고, 시간 칸 400일·날 합과 사건 5년 보존(설정), 1,000 VM 정상 상태 구성원당 ≤ 0.5 GiB
- [x] Raft 스냅샷·`history` 크기가 계량 전과 같음(곁 장부는 스냅샷에 안 실림)
- [x] 카운터 초기화(QEMU 재시작·NIC/디스크 핫플러그)·마이그레이션 중간·데몬 재시작에서 합이 맞고, 노드 정지는 `coverage`로 드러남
- [x] 게스트 기준 받은/보낸 바이트·**패킷**이 VM에만, 실험실 패킷 합이 `iperf3`·`ping`과 1 % 안 — 실험실 2026-12-05 닫힌 시간 차이 ≤ 0.01 %(아래 "실험실 확인 결과")
- [x] 같은 `Meter` 다시 받음·늦은 `rev`·다시 적용에서 한 번만, 세 구성원 장부 요약 같음(스냅샷으로 따라잡은 구성원 포함)
- [x] 기간(롤링 1시간·1일·1주·1달·1년, 달력, 사용자 지정) × 시간대(DST·+05:30)별 합이 정확하고, 화면은 연도 포함 절대 시각
- [x] 폴더 사용자는 자기 폴더의 그때 구간만, 옮긴 VM은 폴더별로 나뉨
- [x] CSV·JSON 내보내기가 같은 질의에 바이트까지 같음
- [x] 섞인 판에서 아무것도 쓰지 않음, 모든 노드가 올라오면 자동 시작(`baseline`)
- [x] 폭 1024·1280·1440·390 × ko/en × 라이트/다크 가로 넘침 0, axe 0, 표 떨림 0
- [ ] 이 Mac(fmt·clippy·Rust·웹·e2e)·svc01 일반 시험·GitHub 탐침, main CI, 첫 화면 묶음 예산 — 이 Mac·svc01은 됨, 탐침·main CI는 합친 뒤, 묶음은 87-7 리뷰 1 참고

## 알고 받아들인 제한
- 노드가 갑자기 죽으면 그 노드의 열린 시간 칸(체크포인트 뒤 최대 1분 + 닫기 전 몫)은 잃는다 — 지어내지 않고 `coverage`로 보인다.
- 사용 칸은 시간 단위라 롤링 기간·정시가 아닌 시간대 오프셋의 경계는 정시로 맞춰진다(응답 `window`·`hour_aligned`로 알림). 할당 구간은 ms 정확.
- CPU 초는 QEMU 프로세스 전체(에뮬레이션·I/O 스레드 포함)다 — 게스트 안 CPU 시간과 다르다(TCG 실험실에서는 크게 다름).
- 계량을 켠 뒤 옛 판으로 되돌리기는 지원하지 않는다(계획 73·76·81·86과 같음 — 설계 §8.3).
- 계량 시작 전과 섞인 판 동안의 과거는 장부에 없다(되찾을 수 없음).
- 볼륨은 늘리기만 된다 — "줄이기"는 새 볼륨으로 바꾸기·떼기·지우기로 장부에 나타난다.
- 관찰 노드는 장부를 갖지 않는다(질의는 구성원으로 넘김).

## 주인 물음 (설계 §12 — 답이 없으면 권고안으로 진행)
1. 화면 기본 청구 기준: **실행**(전환으로 할당), API·CSV는 둘 다
2. 보존: 시간 단위 **400일**, 날 합·바뀜 기록 **5년**
3. 꺼진 VM의 디스크: **셈**(붙지 않은 볼륨도 따로)
4. 템플릿: 장부에 남기되 기본 화면·CSV에서 뺌
5. 패킷 버림·오류: 넣지 않음
6. 보기 권한: 새 권한 없이 그 폴더의 `system.read`(대안 `usage.read`)
7. 업그레이드한 클러스터 자동 켜기: **켬**(되돌리기 제한을 받아들임)
8. 볼륨 줄이기 기능: 더하지 않음

## 실행 후 기록

### 단계 (2026-12-03, 가지 `feat/plan87-metering`)

| 단계 | 커밋 | 한 것 |
|---|---|---|
| 합치기 | 65343c35 | main(`started_at`·`guest_os`, 홈 VM별 사용량 고침) |
| 87-1 | a6c728f9 | 모델·순수 셈·설정·기능 상수·`PATCH /settings`·선언형·`schema.d.ts`·`data-format.txt` 같은 번호 1 |
| 87-2 | 032355a8 | 곁 장부 `metering.redb`·적용 때 사건 파생·status 쓰기 싸기·활성화·메우기 RPC·보존 |
| 합치기 | 315da2cf | main(계획 86 오버커밋·디스크 사용) |
| 87-3 | f606dc78 + 5a504318(리뷰 1) | `Command::Meter`·노드 계량기·tap 패킷 탐침·장치별 디스크·마지막 읽기·체크포인트·대기열·`ReadOpenUsage`·메우기를 날 범위로 |
| 87-4 | 9be0f3fc + a96daf6b(시험 채움) + 리뷰 1(이 기록의 커밋) | `/v1/usage/{vms, vms/{key}, folders, volumes, export}`·고정 기간·시간대·열린 칸·`final`·권한(그때 폴더)·결정적 CSV/JSON·피어 `ReadLedger`·CLI `usage` |
| 87-5·87-6 | 411896cd·648d502f + 12c1b31e(리뷰 1) | 웹 `/usage`·VM 모니터 › 사용량·네트워크 차트 기간 합 |
| 87-7 | 8b327e02 + 29c0fd80(리뷰 1) + 이 기록 | web-it e2e·스크린샷·사용량 안내·data-format 판단·soak 곁 장부 열, 계획 87 전체 리뷰 1 |

주인 물음 8개는 답이 없어 권고안으로 진행했다(설계 §12 "결정(추천안 채택)"). 구현이 설계와 달라진 점·잰 크기·적용 비용은 설계 §13.

### 87-2가 둔 것
- `orbivisor-cluster/src/metering.rs` — `Ledger`(표 `events (종류, 주체, index) → (시각, lz4 JSON)`·`event_seq`·`subjects`·`usage_day (날, VM)`·
  `usage_daily (날, VM)`·`meta`, 자체 판 1 — 모르는 판이면 옆으로 치움), 적용 묶음 `Batch`(`entry`·`before`·`after`·`finish`), 보존 `prune`(한 번에 2,000줄),
  메우기 `export_range`·`import`·`close_gap`, 요약 `digest`(FNV), 시간 칸 `put_usage`(87-3의 `Meter`가 쓴다).
- 바뀜을 잡는 곳: `state_machine.rs` `apply_entries` — 엔트리마다 `Batch::entry`(빈 구간·리더 시계), 명령 앞 `Batch::before`(앞 모양), 명령 뒤
  `Batch::after`(새 모양과 `diff`, 설정이면 켜기·끄기와 `baseline`), 묶음 끝 `Batch::finish`(곁 장부 먼저 커밋 → 책갈피는 `cluster.redb` 거래로).
- 리더 시각: `Cluster::attribute`(출처가 있는 VM·볼륨 status 쓰기)와 `leader::execute`(출처 없는 것 — `System`), 둘 다 `FeatureGate`(1초 기억)로
  기능 `metering`이 모든 노드에 있을 때만.
- 활성화·메우기·보존: `orbivisor-api/src/metering.rs`(정리 작업 tick이 부름), 피어 RPC `ReadMeteringRange`(`orbivisor-peer/src/metering.rs`).

### 시험
- types 942(계량 17), cluster 237(계량 단위 14 + 시험 클러스터 3: 구성원 셋 장부 요약 같음·리더 시각·이력 그대로, 기능 없는 노드면 싸지 않음, 스냅샷으로
  따라잡은 구성원 메우기 뒤 요약 같음), api 2211(새 2: 설정 검증·저장·기능 게이트, 리더의 한 번 켜기·사람이 끈 것 그대로·옛 노드면 안 켬), orbivisord 372.
- 크기·비용(릴리스): 설계 §13 — 1,000 VM 할당 358.5 MiB(파일 514 MiB 계단), 적용 +0.3 µs/엔트리.

### 87-3이 할 일(이 단계가 남긴 고리)
- `Command::Meter{node, hour, sent_at_ms, slots}`(새 명령 — 기능 게이트, 리더가 `at_ms`)와 상태 머신 갈래: `Ledger::put_usage(txn, index, slots)`를
  `Batch`의 곁 장부 거래로 부르면 된다(칸 열쇠 덮어쓰기·높은 `rev`가 이김·칸마다 Raft index는 이미 됨). 시계 차 > 60초면 `clock_skew`.
- 노드 계량기(`orbivisord/src/metering/collector.rs`)·tap 패킷 탐침·마지막 읽기·체크포인트·대기열·열린 칸 RPC `ReadOpenUsage`.
- 메우기는 시간 칸도 이미 싣는다(`export_range`가 날 줄을 훑어 구간의 칸이 든 줄을 낸다 — 날 줄이 많으면 느리니 87-3에서 날 범위로 좁힐 것).
- 끈 구간(`active`)으로 사건 구간을 자르는 것은 87-4 질의가 한다.
- 실제 API·Task로 C1~C14를 모두 도는 쓰기 길 행렬은 이 단계에서 상태 머신 수준(모든 명령 모양)과 활성화 API까지만 했다 — 87-7 e2e에서 Task 길(핫플러그·복제·
  복원·VMware 가져오기·마이그레이션)을 돈다.

### 87-3이 둔 것 (2026-12-04)
- **명령**: `Command::Meter{node, hour, sent_at_ms, at_ms, slots}`(태그 `meter`, `kind()`는 `None` — 리소스를 다루지 않음). `Cluster::meter`가 기능
  `metering`이 모든 노드에 있을 때만 내고(아니면 `None` → 대기열에 남음), 리더 `leader::execute`가 `at_ms`를 찍는다. 상태 머신은 `objects`를 건드리지 않고
  `Batch::meter`로 곁 장부 `put_usage`(칸 열쇠 덮어쓰기·낮은 `rev` 무시), 명령 안의 `at_ms`·`sent_at_ms` 차 > 60초면 `clock_skew`(벽시계를 보지 않음).
- **메우기 좁힘**: 새 표 `usage_seq (Raft index, 날) → ()`(`put_usage`·`import`가 씀, 보존이 접은 날과 함께 지움) — `export_range`가 그 구간이 쓴 날만 훑는다.
  곁 장부 판은 1 그대로(87-2까지 시간 칸이 없었으므로 옛 줄의 차례 줄이 빠질 일이 없다).
- **노드 계량기** `orbivisord/src/metering/{mod,collector}.rs`: 표본기 `measure_vm`이 같은 읽기(`read_vm`)로 tap별 `TapCounters{rx/tx 바이트·패킷, ifindex}`
  (Linux `/proc/net/dev`를 한 번 읽어 100 ms 동안 다시 씀 + sysfs `ifindex`)·디스크 장치별(`Hypervisor::disk_stats_by_device`)·프로세스 시작 틱·켠 시각을 넘긴다
  (차트 비율은 그대로). 출처별 기준(CPU (pid, 시작 틱), 디스크 (인스턴스, 장치), tap (이름, ifindex)), 초기화 = 지금 값 전부 + `counter_reset`, 게스트 기준
  방향, UTC 정시 칸에 시간 비율로 나눔(합 그대로, 1분 넘는 구간은 `estimated`), `measured_ms`, H+1시간+2분 닫기 → `{data_dir}/metering/outbox/`(원자 쓰기,
  커밋 뒤 지움, 256칸씩), 닫은 뒤 몫은 `rev+1`·`late`(6시간 쥠), 1분 체크포인트 `open.json`(노드 id·판 1 — 남의 것·깨진 것은 버림), 주기 일 10초.
- **마지막 읽기** `orbivisor_driver::FinalRead`: reconciler 멈춤 길(ACPI 요청·강제·HA 펜싱·실패한 HA 검사·남은 마이그레이션 원본)과 마이그레이션 원본
  `stop_source`가 QEMU를 끄기 직전에 부름(2초 제한, 실패해도 끄기를 막지 않음). 데몬 멈춤은 reconciler·Task 실행기 뒤에 마지막 체크포인트.
- **열린 칸 RPC** `ReadOpenUsage{vms}` → 열린 칸 + 대기열(같은 열쇠는 높은 `rev`). 계량기가 없는 노드는 `unimplemented` → `None`.
- **리뷰 1**: 한 번 `/proc`을 읽지 못한 읽기(시작 틱 없음)가 새 인스턴스를 열어 그 구간의 디스크·tap 차이를 버리던 것 → 같은 pid면 이어 셈. 켠 시각이 부팅
  시각(초 단위) 반올림으로 마지막 읽기보다 조금 앞서 보이면 새 QEMU를 기준만 잡던 것 → 1초 여유.

### 87-3 시험
- 계량기 단위 15(가짜 읽기·시험 시계): tap ifindex 바뀜·값 줄어듦, NIC 핫플러그·사용자 모드 `no_tap`, 디스크 떼기·붙이기·`no_blockstats`, QEMU 재시작,
  게스트 rx = 호스트 tx·패킷 합, 정시 나눔, 재시작 되찾기(같은 시간·정시 넘음·그 사이 다른 QEMU), 마지막 읽기 있음/없음의 `measured_ms`, 마이그레이션 중간
  원본·대상 칸(겹침 0), 닫기·`rev+1`, 256칸 나눔, 대기열 재전송(리더 없음 → 다시, 재시작 뒤에도), 남의 체크포인트, `/proc` 읽기 실패. 표본기 → 계량기 1,
  reconciler 마지막 읽기 1, 두 노드 마이그레이션의 마지막 읽기(api `two_nodes`), `Meter` 상태 머신(두 번·`rev`·시계 차·다시 적용 요약 같음·메우기 날 범위) 2 +
  시험 클러스터 2(리더 시각·구성원 셋 같음·기능 없으면 안 냄), 피어 RPC 1.
- 이 Mac: fmt·clippy(`--all-features -D warnings`) 깨끗, types 958·cluster 242·driver 557·reconciler 220·peer 74·orbivisord 413, api 2254(실패 0).
- 표본기 tick 시간(`tick_time_with_the_meter`, 릴리스, VM 100개·가짜 `/proc`·`/sys`): 계량기 있음 +1.77 %(예산 5 %), `/proc/net/dev`를 tap마다가 아니라 한 번 읽어 tap
  읽기 비용 절반.

### 87-4가 할 일(이 단계가 남긴 고리)
- 질의의 "지금 시간"은 `Peers::read_open_usage`로 노드마다 모은다(장부의 칸과 열쇠가 같으면 높은 `rev`).
- 노드가 갑자기 죽은 동안의 몫·6시간보다 늦은 몫은 잃는다 — `coverage`로 드러낸다(87-4 셈).

### 87-4가 둔 것 (2026-12-04)
- **끝점** `orbivisor-api/src/usage.rs`(+ `usage/{calc,export,source}.rs`): `GET /usage/vms`(기간 합 줄 — `q`·`folder`(하위 포함)·
  `include=deleted,templates`·`sort`·`page`/`per_page` ≤ 1000, `totals`·`total_rows`), `/usage/vms/{key}`(id 또는 이름 — 지운 VM도: 할당 구간·
  `changed_by`·보류 값·디스크 크기 구간·단계 막대 `step`(점 ≤ 1000, 넘으면 400)·합계), `/usage/folders`(구간마다 그때 폴더, 지금 트리의 조상에 더함,
  지운 폴더는 자기 줄과 루트에만), `/usage/volumes?attached=false|true`, `/usage/export?kind=vms|vm|folders|volumes&format=csv|json`.
  모든 답의 머리: `from_ms`·`until_ms`·`tz`·`window`(사용 칸 창)·`hour_aligned`·`open`·`final`·`started_ms`·`hidden_segments`.
- **셈**: 사건 → 구간(켜진 구간으로 자름) → 정수 적분, 시간 칸은 그 시간 시작 때의 구간에, 반올림은 원 정수에서 한 번(소수 셋째), 덮음 = 측정 ms ÷
  사용 창 안에서 돌던 ms(< 99 %면 `partial`), 계량 시작 전 창이면 `before_start`. 지금 시간은 열린 칸(`fan_out`으로 노드마다 `ReadOpenUsage`, 위트니스·
  꺼진 노드는 뺌)을 장부 칸과 열쇠로 합침(높은 `rev`). `final` = 열린 칸 없음 + 끝 + 7일.
- **장부 고르기**: 빈 구간 없는 구성원이면 자기 곁 장부, 관찰 노드·빈 구간·장부 없음이면 피어 RPC `ReadLedger{Subjects|Events|Usage|Daily}`
  (`Ledger::read` — 시간 칸·날 합은 바이트 예산으로 쪽 나눔)로 리더부터 빈틈 없는 구성원에게. 답한 구성원이 적용한 index가 내보내기 머리
  `Orbivisor-Metering-Index`. 빈 구간 있는 구성원은 `ReadLedger`를 거절한다.
- **권한**: 라우트는 `List`/`Handler`, 핸들러가 구간마다 그때 폴더의 `system.read`(지운 폴더는 루트, 볼륨은 풀). 볼 구간이 없는 VM 하나 질의는 404.
- **기능 게이트**: 모든 노드가 `metering`을 알 때만 — 아니면 404 `metering_unavailable`(웹은 끝점 없음처럼). 장부를 읽을 수 없으면 503 같은 코드.
- **CLI** `orbivisorctl usage [vm|folders|volumes --unattached]`(`-o table|csv|json`, `--period this-month` 등, 표 시각은 연도 포함·기본 이 컴퓨터
  시간대, `-o csv`는 서버 내보내기를 그대로).
- **리뷰 1**: CSV 칸이 수식처럼 시작하면(`=`·`+`·`-`·`@`·탭·CR) 앞에 `'`(CSV 주입 — 이름 규칙이 막지만 장부의 옛 이름·바깥 이름도 실린다, JSON은
  그대로). 권한 표의 사용량 줄이 설정 이력 주석과 그 줄 사이에 끼어 있던 것을 옮김. svc01 새 툴체인(1.100)의 clippy가 87-3 계량기 시험의
  `fetch_update`(deprecated)를 막던 것 → `compare_exchange`(옛 툴체인에 `try_update`가 없음 — `alerts.rs`와 같은 방법). 87-4의 새 응답 스키마(`Usage*`·`MeterPower`)가
  `data-format.txt` 지문을 바꾼 것을 적지 않아 orbivisord `data_format` 시험이 실패하던 것 → 같은 번호 1로 적음(저장 자료형은 그대로). 셈(반올림 한 번·시간대·덮음)·권한(그때 폴더·지운 폴더 루트·
  `hidden_segments`·볼 수 없는 VM 404)·내보내기 결정성(줄 차례 고정, 만든 시각은 머리만, 열린 칸은 열쇠 차례)·끝점 인증은 고칠 것 없음.

### 87-4 시험
- API(FakeStorage) 9: 1→2 vCPU 구간·합·메모리 늘림·줄임·날 막대, 볼륨 늘림·바꿈·뗌 GiB·시간과 붙지 않은 볼륨, 지운 VM, 폴더 옮김 나뉨·폴더 사용자 몫만·
  `hidden_segments`·지운 폴더 루트만·남의 VM 404, 열린 칸·`open`·`final` 7일, 내보내기 두 번 바이트 같음·CSV 열 차례·소수·따옴표·JSON·감사,
  Asia/Seoul 이번 달 경계·Asia/Kolkata `hour_aligned: false`·나쁜 시간대·점 1000 넘음 400, 섞인 판 404, 질의 예산. 단위 8(창·기간·자르기·시간 칸
  구간·열린 칸 합치기·덮음·볼륨 조각·내보내기 글·CSV 주입). 장부 읽기 쪽 나눔 1(cluster), 피어 `ReadLedger` 1, CLI 표·CSV·VM 하나 스냅숏 3.
- 두 노드(a96daf6b): 빈 구간 있는 learner의 질의가 리더 장부로 넘어감 + 두 노드 열린 칸 모으기 + 머리 index.
- 질의 예산(릴리스, `query_budget`): VM 1,000개 한 달 표 59.5 ms(예산 1 s), VM 하나 1년 날 막대 3.0 ms(예산 200 ms).
- 이 Mac: fmt·clippy(`--all-features -D warnings`) 깨끗, types 956·cluster 243·peer 75·orbivisorctl 407, api(lib·usage·two_nodes·openapi·settings) 883,
  orbivisord 413, 실패 0. 웹 `typecheck` 깨끗(`schema.d.ts` 그대로).
- svc01 일반 시험(리뷰 1 커밋): fmt·clippy·test·starve·scale·storage-dir·storage-api·vmware·vmware-nbd·vmware-qemu·devserver·declarative-qemu ok
  (3,314 통과, 실패 0). test-api는 orbivisor-api lib 시험 컴파일이 메모리 부족(rustc SIGKILL, 87-3 실행 때와 같음)으로 멈춰 같은 소스로
  `CARGO_BUILD_JOBS=2`로 다시 돌려 ok(2,272 통과, 실패 0).

### 87-5가 할 일(이 단계가 남긴 고리)
- 웹은 `web/src/api/schema.d.ts`의 `UsageVmList`·`UsageVmDetail`·`UsageFolderList`·`UsageVolumeList`를 쓴다. 128비트 원 정수 칸(`*_ms_*`·`disk_byte_ms`)은 글.
- 옛 서버·섞인 판은 404 `metering_unavailable`(메뉴 숨김·빈 상태), 장부를 읽을 수 없으면 503 `metering_unavailable`.
- 내보내기 주소는 화면 질의 그대로 `/usage/export?kind=…&format=csv|json`(같은 조건 이름).

### 87-5가 둔 것 (2026-12-04)
- **화면** `web/src/usage/UsagePage.tsx`(늦은 조각 `usage/pages.ts`, 글 묶음 `usage/i18n/{en,ko}.json`): 탭 VM별·폴더별·붙지 않은 볼륨(`?tab`),
  기간 고르기 `UsagePeriodPicker`(롤링 5·달력 8 묶음 + 사용자 지정 `datetime-local` 둘 — 끝이 앞이면 알림, 기간은 주소 `period`/`from`/`until`, 시간대 = 이
  브라우저), 고른 창 한 줄 `2026-12-01 00:00 ~ 2026-12-04 14:27 (Asia/Seoul)`(사용 칸 창이 다르면 풍선), 기준 전환 실행/할당(`?basis` — vCPU·메모리 열 머리에
  "(실행)"), "지금 시간 포함 — 확정 아님"·"확정" 칩, 가려진 구간 알림, 계량 시작 시각, 내보내기 메뉴(지금 탭·질의 그대로 CSV·JSON `<a download>`).
- **표**(`usage/tables.tsx`·`usage/columns.tsx`): VM별 — 찾기(300 ms)·폴더 칩·지운 VM/템플릿 체크를 서버 질의로(합계 줄이 거르기와 맞게), 이름 = VM 모니터 ›
  사용량 링크(같은 기간의 롤링 범위), 지운 VM은 단추 → 넓은 서랍(87-6), 지움·템플릿 꼬리표, 숫자 열 우선순위(좁으면 메모리·디스크·바이트·CPU 초·디스크
  읽기/쓰기 순으로 숨음 — 1280에서 덮음까지 보임), 큰 수 묶음(`12.4 M`·`3.2 GiB`) + 풍선 정확한 값, 덮음 < 99 % ⚠ + 품질 목록 풍선, 합계 줄("VM 11개 합계" —
  `DataTable` 새 `footer`), 1,000줄 넘으면 알림. 폴더별 — 경로 트리(펼치기/접기, 지운 폴더 꼬리표, 루트 "/ (전체)"). 붙지 않은 볼륨 — 이름·풀·풀 폴더·크기·
  GiB·시간·붙지 않은 시간 + 합계(원 정수 `byte_ms`를 BigInt로 더해 한 번 반올림).
- **메뉴**: `layout/nav.ts` VM 묶음 템플릿 뒤 `usage`(`feature: "metering"`), `layout/menuGate.ts` — 노드 하나라도 기능 `metering`이 없으면 사이드바·팔레트에서
  숨김(노드를 못 읽는 사용자는 보임 → 화면이 빈 상태로 답함). 아이콘 `ChartColumnBig`. 도움말 `helpInfo.usage`.
- **빈 상태**: 404 `metering_unavailable`·끝점 없는 옛 서버 → "사용량 계량이 시작되지 않았습니다 — 모든 노드를 올리면 시작", `started_ms` 없음 → 시작 전 안내.

### 87-6이 둔 것 (2026-12-04)
- **VM 모니터 탭** `vms/VmMetrics.tsx`: 보기 전환 `[지표 | 사용량]`(`?view=usage`, 기록을 하나 더해 뒤로 가기가 앞 보기로, 탭 수 7 그대로). 범위 고르기는
  두 보기가 나눔(1시간·1일·1주·1달·1년 → 롤링 기간). 계량 없는 서버면 전환이 없다. 지표 보기는 그동안 기록을 묻지 않는다(`useVmHistory(…, enabled)`).
- **`usage/VmUsageView.tsx`**(늦은 조각 `usage/lazy.ts`): 할당 계단(vCPU·메모리·디스크 볼륨마다 — 순수 셈 `usage/model.ts`), 꺼진 구간 빗금, 바뀐 곳 세로 줄 단추 →
  판(언제·누가·무엇으로·작업 링크 `/tasks?task=`·감사 줄 id 복사), 보류 ◇ "다음 재시작 때", 합계 한 줄, 네트워크 막대(시간·날·주·달 — 점이 1000을 넘는 단위는
  끔, 패킷/바이트, 받음·보냄, 막대 풍선에 정확한 값·품질), CPU 초·디스크 읽기/쓰기 막대(접힘), 표로 보기(구간 표·막대 표), CSV(`kind=vm`, 같은 기간·단위).
  휴대폰은 줄 이름이 계단 위로.
- **지운 VM 서랍** `usage/VmUsageDrawer.tsx`(`/usage?vm=<id>`, 넓은 Sheet). **네트워크 차트 머리** `usage/NetworkTotals.tsx`: "이 기간 받음 3.8 M 패킷 · 1.3 GiB /
  보냄 …"(장부 합계, 풍선 = 실제 창) — `MetricCharts`의 새 `extras`(나란한 차트는 같은 높이의 빈 줄로 그림 시작을 맞춤).

### 87-5·87-6 리뷰 1
- 장부에 아직 없는 VM(계량 서버의 404 `not_found` "vm … not found" — 막 만든 VM)을 옛 서버로 보아 사용량 전환이 사라지던 것 → `isUnavailable`은
  `metering_unavailable`과 끝점 없는 옛 서버("no API at …")만, 그 밖의 404는 `isMissing` → "이 기간에 사용량이 없습니다".
- 바뀐 곳 판(Popover)에 이름이 없던 것(axe `aria-dialog-name`) → 판 제목으로 `aria-labelledby`.
- 구간 표의 "무엇으로" 칸이 "kim (웹)"으로 "누가"를 되풀이 → 출처만. 바뀐 곳 글 "vCPU 1 vCPU → 2 vCPU" → "vCPU 1 → 2".
- 사이드바: 사용량 항목 아이콘이 없던 것 → `ChartColumnBig`. 1440×900에서 위 메뉴 17개가 3px 넘쳐 스크롤되던 것 → 스크롤 칸 아래 여백 8 → 4px.
- 휴대폰(390) VM 사용량: 줄 이름 칸이 계단을 절반으로 줄이던 것 → 이름을 계단 위로. 폴더 트리 이름 칸이 펼침 단추와 줄바꿈되던 것 → `flex`.
- VM별 표 1280: 숫자 열이 넘쳐 덮음이 잘리던 것 → 우선순위 조정(덮음·패킷이 남음).
- ko/en 열쇠 같음(사용량·주 묶음·도움말), axe 0(`/usage` 세 탭·지운 VM 서랍·VM 사용량 + 바뀐 곳 판, 1440·390). 옛 서버 확인: `orbivisord/src/web.rs`가
  `/api/*` 없는 길에 404 `not_found` "no API at …" → 메뉴(노드 기능)·화면(빈 상태)·VM 전환 모두 숨김.

### 87-5·87-6 시험
- vitest: `usage/UsagePage.test.tsx` 17(기간 → `from`·`until`·`tz`·연도 포함 글, 기준 전환 열 머리, 합계 줄, 덮음 주의, 지운 VM·폴더 칩·체크 → 질의, 내보내기
  주소, 가려짐 알림, 옛 서버 메뉴 숨김·빈 상태, 폴더 트리, 붙지 않은 볼륨 합계, `calm`), `usage/VmUsageView.test.tsx` 9(계단·꺼짐·바뀐 곳 판, 보류, 패킷/바이트,
  단계 고르기·점 한도, CSV·표로 보기, `?view=usage`·뒤로 가기·네트워크 기간 합, 옛 서버 없음, 장부에 없는 VM, 지운 VM 서랍), `usage/model.test.ts` 6,
  `layout/nav.test.ts`(항목 17). 웹 전체 281 파일 3,601 통과, `typecheck`·`lint` 깨끗.
- 스크린샷(vite + 흉내 API, ko, 시간대 Asia/Seoul): `~/ai-pjt/opLite-wt/shots-p87/` — `usage-vms-{1920,1440,1280,1024,390}`, `usage-vms-1280-dark`, `usage-folders-{1920,1280}`,
  `usage-volumes-1920`, `usage-deleted-1920`, `vm-usage-{1920,390}`, `vm-usage-change-1920`, `vm-metrics-1920`. 가로 넘침 0.

### 계획과 다른 점
- 붙지 않은 볼륨 표에 "마지막에 붙었던 VM" 칸 없음(API에 없음).
- 바뀐 곳의 "감사 줄 링크"는 감사 줄 id 복사 + 작업 링크(감사 화면에 요청 id 거르기가 없음).
- 지운 VM 넓은 서랍은 87-6에서(같은 부품). 합계 줄은 `DataTable` tfoot. 메뉴 숨김은 끝점 404가 아니라 노드 기능(`metering`)으로(첫 화면에 질의를 더하지
  않게 — 화면 자체는 404를 빈 상태로).
- VM 사용량 보기의 기간은 지표의 롤링 범위 다섯과만 나눔(달력 기간·사용자 지정은 `/usage`에서). 열 묶음 띠(사용·할당·네트워크)는 두지 않음.

### 87-7이 할 일(이 단계가 남긴 고리)
- web-it e2e는 `/usage`의 표·합계 줄·내보내기 주소와 VM 모니터 `?view=usage`의 계단(`role=img` aria 글)·바뀐 곳 판으로 확인한다.
- 스크린샷 1024·1280·1440·390 × ko/en × 라이트/다크 — 87-5·87-6 리뷰에서 본 폭은 위 목록. 흉내 API는 `~/ai-pjt/opLite-wt/shots-p87/tools/shots.mjs`.
- 문서(`docs/guide/`)는 화면 이름 "사용량", 기준 "실행/할당", 덮음·품질 풍선, "지금 시간 포함 — 확정 아님"을 쓴다.

### 87-7이 둔 것 (2026-12-05)
- **web-it e2e** `browser_shows_metered_usage`(`crates/orbivisord/tests/web.rs` + `web/e2e/usage.spec.ts`): 한 호스트의 노드 둘(이 Mac은 TCG — HVF는
  마이그레이션을 거절), 공유 디렉터리 풀, 디스크 둘(root·data)의 1 vCPU·256 MiB VM `meter`를 켬 → `vm set --cores 2`(aarch64는 보류 → 다시 켜 실효) →
  메모리 512(보류 → 다시 켬) → 384(보류 → 다시 켬) → `data` 16 → 32 MiB 늘림(도는 동안) → 끈 채 `data`를 떼고 `data2`를 붙여 켬(처음부터 붙은 디스크는
  도는 동안 뗄 수 없음) → node2로 라이브 마이그레이션 → 브라우저 1(VM 모니터 › 사용량: vCPU 계단 "1 vCPU … ; 2 vCPU …"·메모리 계단 256 → 512 → 384·바뀐 곳 판
  "vCPU 1 → 2") → 강제 정지·지움 → API: 지운 VM의 구간(vCPU [1, 2], 메모리 [256, 512, 384], 보류 구간 `configured_*`, 도는 구간의 노드 node1 → node2 —
  마이그레이션 구간은 출처 `task`·admin, 사람이 바꾼 구간은 admin), 디스크 크기 구간(root 64 MiB, data 16 → 32 MiB, data2 32 MiB가 data를 뗀 뒤부터),
  목록은 `include=deleted`일 때만, 붙지 않은 볼륨에 data, 고정 창 CSV 내보내기 두 번 바이트 같음·머리 `Orbivisor-Metering-Index`·지운 VM 줄 →
  브라우저 2(`/usage`: 체크 전 빈 표 → "지운 VM 포함" → 지운 꼬리표·"Total of 1 VM"·CSV 메뉴 주소 `include=deleted`로 받은 CSV에 그 줄·넓은 서랍의
  계단·붙지 않은 볼륨 탭). 이 Mac 31초.
- **e2e가 찾은 것**: 기간 안의 VM이 모두 지워졌으면 VM별 표가 빈 상태(`EmptyState`)로 바뀌며 거르기 줄째 사라져 "지운 VM 포함"을 켤 수 없었다 →
  빈 표도 표 안의 빈 글로(거르기 줄 그대로), vitest 회귀 1.
- **가짜 시계 대신 벽시계**: 할당 사건 시각은 리더가 찍으므로(설계 §5.1) 데몬 e2e에서 "3일 뒤"는 몇 초 뒤다. 날·달 셈(1 → 2 vCPU 3일째, 시간대 경계)은
  API 시험(`orbivisor-api/tests/usage.rs` — 곁 장부에 넣은 사건)이 본다. 데몬에 시험용 시계 비틀기를 넣지 않았다(운영 코드에 시험 갈래가 생김).
- **스크린샷** `~/ai-pjt/opLite-wt/shots-p87/final/`(vite + 흉내 API, 시간대 Asia/Seoul): `/usage` VM별·폴더별·붙지 않은 볼륨, VM 모니터 › 사용량 —
  폭 1024·1280·1440·390 × ko/en × 라이트/다크 = 64장, 가로 넘침 모두 0, axe(wcag2a·wcag2aa·best-practice) 모두 0.
- **문서**: [사용량](../../guide/usage.md)(무엇을 재나·청구 기준 셋·실효와 보류·덮음과 품질·확정·기간과 시간대·화면·CLI와 API·CSV 열 사전·OpenStack·VMware와
  견줌·설정·보존·크기·한계), 용어집 "자원과 사용량"에 10줄, `docs/index.md`(진행 줄·설계·계획 링크), [신뢰성](../../reliability.md) 곁 장부 단락. README는 그대로.
- **data-format.txt**: 87-1·87-2·87-4가 이미 지문 줄을 적었다(같은 번호 1). 87-7은 주석만 — `Meter`·싼 status 쓰기는 기능 게이트가 막고, history·스냅샷은
  그대로, `metering.redb`·`open.json`은 자체 판 1(지문 그대로, `data_format` 시험 통과).
- **soak**: `soak-it`의 1분 CSV에 `ledger_bytes` 열, 끝에 `soak nodeN ledger: …`(표별). `scripts/soak-lab.sh`도 `ledger_bytes` 열과 끝 줄 "metering ledger n MiB".
  이 Mac 5분(139바퀴): 세 노드 모두 836 KiB(사건 834줄 326 KiB, 주체 278줄) — 표 크기·줄 수가 같다.

### 87-7 리뷰 1 (계획 87 전체 — `git diff main...HEAD`)
앞 리뷰가 없던 87-1·87-2(모델·곁 장부·적용)와 단계 사이 맞물림을 봤다.
- **고침 — 사건 보존이 멈춤**: `Ledger::prune` 3단계가 기한 앞 사건을 index 차례로 "한도 × 4"(8,000)줄만 훑었다. 남기는 근거(오래 바뀌지 않은 살아 있는
  VM의 마지막 사건)가 그만큼 앞에 쌓이면 그 뒤 지운 VM의 사건을 영영 지우지 못하고 `more`도 서지 않았다(5년 뒤 VM 8,000개 넘는 클러스터). 근거는
  주체마다 많아야 하나이므로 "한도 + 주체 수"만큼 훑는다. 회귀 시험 `retention_is_not_stuck_behind_many_kept_events`(고치기 전 실패 확인).
- **맞물림 확인(고칠 것 없음)**: 품질 이름 여덟(types `Quality::names` = API = 웹 `usage.quality.*` = 문서), 설정 범위(31~1100일·1~10년 = 검증 = 문서),
  기간 이름(API `1mo`·`this_month` ↔ 웹 ↔ CLI `this-month`), CSV 열 차례(`AMOUNT_COLUMNS` = 문서 열 사전 = e2e 머리), 곁 장부 경로(`cluster.redb` 옆 =
  soak·soak-lab), 상태 머신 적용 차례(곁 장부 먼저 → 책갈피와 `cluster.redb`), `attribute`의 기능 게이트.
- **남김(계획 87 밖)**: `orbivisorctl`은 선언형 적용 말고는 `Orbivisor-Client` 머리를 보내지 않아 CLI로 바꾼 구간의 "무엇으로"가 "API"다(계획 73부터 설정 이력도
  같음 — e2e에서 봄). CLI 클라이언트가 모든 쓰기에 `cli/<판>`을 실으면 되지만 감사·이력 시험 여럿의 기대가 바뀌므로 따로.
- **첫 화면 묶음**: index.html의 module script + modulepreload(gzip -9) + 가장 큰 언어 조각으로 잰 값이 ko 506.0 KB·en 497.7 KB, 같은 방법으로 main은 504.3·496.1 KB
  — 계획 87의 몫은 +1.7 KB(메뉴 항목·메뉴 문·모니터 보기 전환·네트워크 합 문구). 계획 76 끝 479 KB는 main이 이미 이 잼으로 넘는다(잰 방법이 계획 77과 다를 수 있음
  — 따로 볼 것).

### 87-7 시험
- 이 Mac: fmt·clippy(`--workspace --all-targets --all-features -D warnings`) 깨끗. types·cluster·peer·orbivisorctl 1,682, orbivisord(bin) 391, api(lib·usage·settings·
  two_nodes·janitor·openapi) 892 — 실패 0. 웹 `typecheck`·`lint` 깨끗, vitest 281 파일 3,602 통과. web-it 13 통과(219초, 새 `browser_shows_metered_usage` 포함). soak 5분 통과.
- svc01 일반 시험(29c0fd80): fmt·clippy·test·test-api·starve·scale·storage-dir·storage-api·vmware·vmware-nbd·vmware-qemu·devserver·declarative-qemu 13단계 모두 ok, 5,588 통과·실패 0.

### 실험실 확인: main 합친 뒤 배포 때
이 가지는 실험실에 배포하지 않았다(실험실 노드·VM을 건드리지 않음). main에 합쳐 svc01·svc02에 배포한 뒤 차례로:
1. **계량 시작**: `orbivisorctl settings get -o json | jq .spec.metering` → `enabled: true`, `orbivisorctl usage --period 1h`가 표를 낸다(404면 한 노드가 옛 판).
2. **패킷 수(1 % 안)**: 브리지 NIC VM 둘(`m1` svc01, `m2` svc02, 같은 네트워크)을 만들고, 정시 직후 시작해 `m1`에서 `ping -c 10000 -i 0.01 <m2>`와
   `iperf3 -c <m2> -t 300`(그리고 `-u -b 100M -t 300`), 게스트 안 `ip -s link`(또는 `/proc/net/dev`)의 rx/tx 패킷·바이트를 앞뒤로 적는다. 그 시간이 닫힌 뒤
   (정시 + 2분 넘어) `orbivisorctl usage vm m1 --from <정시> --until <다음 정시> -o json`의 `net_{rx,tx}_{packets,bytes}`가 게스트 차이와 1 % 안인지 본다
   (`m2`도). 안 닫힌 시간이면 `open: true`로 같은 값을 본다.
3. **마이그레이션 중 트래픽**: `m1`에 `iperf3 -c <m2> -t 600`을 걸어 두고 `orbivisorctl vm migrate m1 svc02`, 끝난 뒤 그 시간의 `usage vm m1` 합 = 게스트 카운터
   차이(1 % 안), 응답에 원본·대상 두 노드의 칸이 있고 품질에 `partial`이 없다(마지막 읽기).
4. **노드 하나 끈 동안 덮음**: 도는 VM이 있는 svc02의 orbivisord를 `systemctl stop orbivisord`로 10분 멈췄다 켜고(VM은 그대로 돎), 그 시간의
   `coverage`가 1 아래·품질 `partial` 또는 데몬 재시작 되찾기(`estimated`)로 보이는지, 다음 시간은 1인지 본다. 노드 전원을 끄는 경우(펜싱·HA)는 그 VM의
   빈 몫이 `coverage`로만 드러나고 지어낸 값이 없는지.
5. 세 구성원 장부 요약이 같은지(`metering_digest` — 질의 머리 `Orbivisor-Metering-Index`가 같은 때), `scripts/soak-lab.sh` 30분의 `ledger_bytes`.
6. 끝나면 `m1`·`m2`와 볼륨을 지운다.

GitHub 탐침(web-it `browser_shows_metered_usage` 포함)과 main CI는 통제자가 돌린다.


### 실험실 확인 결과 (2026-12-05, main 0bb16555)
svc01(리더)·svc02, Rocky 10 aarch64, TCG. 시험 VM `m1`·`m2`는 내장 카탈로그 debian-12 aarch64(`image get --template`)에서 1 vCPU·768 MiB로 배포했다.

**망 바꿈**: 절차의 네트워크 `lan`(vmbr0)은 노드마다 따로인 브리지(업링크 없음, DHCP 없음)라 노드 사이 VM이 서로 닿지 않는다 — 처음 `lan`에 만든 m1·m2는
주소를 받지 못해 지웠다(장부에 지운 VM으로 남음). 대신 잠깐 VXLAN 네트워크 `m87vx`(VNI 8787)를 만들고 cloud-init 고정 주소(10.87.0.11·.12)를 주고,
svc01의 `oplv8787` 브리지에 임시 주소 10.87.0.1/24를 붙여 ssh로 들어갔다(네트워크를 지우면 브리지와 함께 사라짐). 게스트에 인터넷이 없어 iperf3
꾸러미(bookworm `iperf3`·`libiperf0`·`libsctp1` arm64)는 svc01에서 받아 scp로 넣었다(vendor-data에 싣는 것은 64 KiB 상한에 걸림). `m2`는 템플릿
디스크가 svc01 로컬 풀에 있어 svc01에 배포한 뒤 svc02로 옮겼다. TCG지만 VXLAN 위 TCP가 2.4 Gbit/s까지 나와 속도를 낮출 필요는 없었다.

비교는 게스트 `/proc/net/dev`(eth0)의 차이 ↔ `orbivisorctl usage vm <id> --from <정시> --until <다음 정시> -o json`의 `totals.net_*`(게스트 기준).
게스트 읽기는 정시 + 5~16초(그사이는 쉼, ssh 몇 패킷만)라 장부가 몇 패킷 많은 것은 그 몫이다.

| 단계 | 한 일 | 잰 값 | 판정 |
|---|---|---|---|
| 1 계량 | `settings get` → `metering.enabled: true`(보존 400일·5년), `usage --period 1h` 표 나옴 | 계량 시작 `started_ms` 05:23:35Z, 그 시간 칸은 `before_start` | 통과 |
| 2 패킷 수 | 06:00~07:00Z에 m1 → m2 `ping -c 10000 -i 0.01`(손실 0), `iperf3` TCP `-b 500M -t 300`(17.5 GB), UDP `-u -b 100M -t 300`(2,682,400 데이터그램, 받는 쪽 손실 0.084 %), 이어서 3단계 TCP 600초 | 닫힌 06시(게스트 06:00:16→07:00:06): **m1** 받은 패킷 219,560 ↔ 장부 219,575(+0.007 %), 보낸 패킷 3,294,229 ↔ 3,294,234(+0.0002 %), 받은 바이트 14,838,196 ↔ 14,839,502, 보낸 바이트 30,153,449,935 ↔ 30,153,450,235. **m2** 받은 패킷 3,402,454 ↔ 3,402,471(+0.0005 %), 보낸 패킷 219,458 ↔ 219,458, 보낸 바이트 14,823,371 ↔ 14,823,371(같음). 덮음 1.0, 품질 없음. 열린 칸(06:12:48, 2단계 끝): m1 받음 160,162 ↔ 160,188, 보냄 3,122,355 ↔ 3,122,378, m2 받음 3,227,966 ↔ 3,227,992 | 통과(모두 0.01 % 안) |
| 2' 켠 시간 | 05시(만들고 켬 → 06:00) 장부 ↔ 부팅 뒤 게스트 전체 | m1 받음 장부 8,141 ↔ 게스트 8,128(06:00:16, +13), m2 받음 99,004 ↔ 98,990 | 통과(+0.16 % — 게스트 NIC 드라이버가 올라오기 전 브리지가 tap에 흘린 방송 프레임은 호스트 tx로 세지만 게스트는 못 봄) |
| 3 마이그레이션 중 | m1에 `iperf3 -c m2 -t 600 -b 100M`(6.98 GB, 재전송 5, 50 Mbit/s 아래 구간 없음) 걸고 06:13:46 `vm migrate m1 svc02`(디스크 1.1 GiB 복사 + 메모리, 6.7초) | 06시 m1 합 = 위 2단계 값(원본 svc01 칸 + 대상 svc02 칸의 합이 게스트 차이와 0.01 % 안 — 한쪽 칸이 빠졌으면 수 GB가 모자람). 구간 둘: 06:00 svc01(system) → 06:13:52.595 svc02(admin, task). 품질 `[]`(`partial` 없음), 덮음 1.0 | 통과 |
| 4 데몬 멈춤(같은 시간 안) | svc02 `systemctl stop orbivisord` 07:05:00 → 07:15:01 시작(m1·m2 모두 svc02, QEMU PID 그대로 — KillMode=process). 멈춘 동안 07:07~07:12 `iperf3 -b 50M -t 300` | 07:15:04 "resumed from the checkpoint vms=2 open=2". 열린 07시(07:17): m1 받음 15,169 ↔ 게스트 15,146(+ssh), 보냄 43,054 ↔ 43,032, 덮음 0.999, 품질 없음 | 통과 — 같은 인스턴스·같은 시간이라 체크포인트에서 차이를 그대로 되찾음(빈 몫 없음, 그래서 덮음이 1 아래로 가지 않음) |
| 4' 데몬 멈춤(정시 넘음, 덧붙임) | svc02 07:56:00 → 08:04:00 멈춤, 07:50~08:10 `iperf3 -b 20M -t 1200` | 08:02:41(svc02가 아직 못 보냄): 07시 m1·m2 덮음 **0.0**, `partial`, 값 0. 08:04:04 되찾은 뒤: 07시 덮음 1.0, `estimated,late`; 08시 덮음 1.0, `estimated`. m1 07시 보냄 77,315 ↔ 게스트 77,696(−0.49 %), 08시 34,574 ↔ 34,193(+1.1 %) — 8분 빈 몫을 시간 비율로 나눈 어림. **07+08시 합**: 보낸 패킷 111,889 ↔ 111,889, 보낸 바이트 4,882,634,858 ↔ 4,882,634,858(같음), 받은 패킷 38,788 ↔ 38,780 | 통과 — 정시를 넘는 빈 몫은 `estimated`로, 보내기 전에는 `partial`·덮음 0으로 보이고, 두 시간 합은 정확 |
| 5 장부 같음 | 두 노드에 같은 질의를 동시에: `GET /usage/export?kind=vms\|folders\|volumes&format=csv`(05:00~08:00Z)와 `kind=vms&format=json&include=deleted` | `Orbivisor-Metering-Index` 793388 = 793388(folders·volumes), vms는 793386/793387(그사이 다른 Raft 쓰기 하나). 내보낸 바이트 sha256 넷 모두 두 노드 같음. `metering.redb` 두 노드 모두 565,248 B(시작부터 끝까지 그대로) | 통과(대리 확인 — 아래 발견 2). soak-lab 30분은 시험 VM·토큰을 만들므로 건너뜀 |
| 6 치우기 | m1·m2(두 벌)·볼륨·템플릿 `m87tpl`·받은 `debian-12-arm64`·네트워크 `m87vx`(svc01·svc02 `oplv8787`과 임시 주소 사라짐)·svc01 `~/m87key`, svc02 임시 systemd 유닛 지움 | `vm list` = test-vm·sus78, `volume list` = root·alpine-3-24·sus78, `network list` = lan, 템플릿 없음. 설정 바꾸지 않음 | 끝 |

**발견**(고칠 것은 없음 — 버그 아님):
1. **절차의 `lan` 가정**: 실험실 `lan`(vmbr0)은 노드 안 브리지라 노드 사이 트래픽·DHCP가 없다. 다음 실험실 확인은 VXLAN 네트워크(위)나 SDN 네트워크를 쓴다.
2. **장부 요약(`metering_digest`)은 API·CLI로 볼 수 없다**(2026-12-23 `GET /usage/ledger`·`orbivisorctl usage ledger`로 더함) — `Cluster::metering_digest`는 시험에서만 쓴다. 실험실에서는 같은 index의 내보내기 바이트가
   같은지로 대신 봤다. `Orbivisor-Metering-Index`는 내보내기(`/usage/export`)에만 있고 `/usage/vms` 등 JSON 질의에는 없다(안내서 표와 맞음). 또 index는
   Raft 적용 번호라 다른 쓰기(도는 VM status)로 계속 오르므로 두 노드에 거의 동시에 물어야 같다.
   2026-12-23 `usage ledger`를 실험실에서 처음 돌려 **고칠 것** 하나를 찾았다: 계획 142 시험(12-22)에서 두 노드가 차례로 빈 저장소로 다시 합류해
   두 장부 모두 앞 구간(1~1590027)이 없었고, 메우기는 "그 구간을 다 가진 구성원"만 찾아 영영 실패했다 — 빈 구간이 있는 장부는 질의에 답하지 않으니
   그날부터 사용량 질의가 `metering_unavailable`이었다. 고침(가지 `fix/metering-lost-range`): 부분 메우기(`partial` — 답하는 구성원이 가진 것만 주고
   빠진 부분 `missing`을 알림), 모든 구성원이 답했는데 아무에게도 없는 부분은 잃은 구간(`lost`)으로, 같은 앞 구간이 거듭 비면 합침, 메우기 읽기는
   Raft 적용 위치가 아니라 곁 장부 책갈피로 답할지 정함(스냅샷만 설치하고 엔트리 전인 구성원이 빈 장부로 "다 있다"고 답하던 틈).
3. **데몬만 멈춘 경우는 덮음이 1 아래로 남지 않는다** — 같은 QEMU가 계속 돌면 체크포인트로 차이를 되찾아 그 시간이 `measured`로 채워진다(정시를 넘으면
   `estimated`). 덮음 < 1이 남는 것은 노드가 죽거나 QEMU가 바뀌어 되찾을 수 없을 때뿐이다(설계대로; 절차 4의 "덮음 1 아래"는 되찾기 전 잠깐만 보임).
   어림 나눔은 시간마다 ±1 %쯤 틀릴 수 있으나(위 −0.49 %·+1.1 %) 두 시간 합은 정확하다.
4. **새로 켠 VM의 첫 열린 칸** — 켜고 첫 5초 표본 전 몇 초가 `measured`가 아니라 몇 분 동안은 덮음 0.97~0.99·`partial`로 보인다(05:37 m1 0.977). 그 시간이
   닫히면 1.0(05시 m1·m2 모두 1.0). 마이그레이션 시간의 `measured_ms`는 원본·대상이 겹쳐 잰 몇 초만큼 `running_ms`보다 크다(06시 m1 3,607,261 > 3,600,000 —
   덮음은 1.0으로 잘림, 값은 겹치지 않음).
5. 같은 이름의 지운 VM이 장부에 있으면(처음 `lan` m1·m2) 이름 질의가 헷갈릴 수 있어 id로 물었다 — 이름 질의가 지금 VM을 고르는지는 따로 보지 않았다.
