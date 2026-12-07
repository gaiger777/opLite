# 에너지 — "노드·VM이 몇 W를 쓰고 얼마의 CO2를 내는지 보이고, 한가할 때 VM을 모아 빈 호스트를 끄고, 필요하면 다시 깨운다" (설계)

상위 설계: 계획 23·24 HA 리스·전원 펜싱(`PowerFence`), 계획 39 노드 비우기, 계획 44 지표·RRD 기록, 계획 50·53 배치·최적 배치(균형 조정기), 계획 55 로컬 디스크 복제,
계획 73 선언형·설정 이력(`$secret`), 계획 79 데이터 형식·섞인 판·안전망 경보, 계획 81 용량 계획(N+1 판정·시뮬레이션), 계획 82 하드웨어 감시(노드가 자기 BMC를 읽음),
계획 87 과금용 계량(`metering.redb` 시간 칸), 대규모 클러스터(`VoterKeeper`).

주인의 방향(2026-11-25 로드맵, 고정): 남은 작업 문서의 다음 로드맵 "K8s → flow→SG → fleet → SAN 개선 → SDN 내장화 → **energy**"의 마지막(계획 93). 범위(2026-12-07 지시, 권고안):
(1) 노드 전력 — BMC(Redfish·IPMI DCMI), 없으면 RAPL(powercap) 추정, VM 몫 추정(CPU 시간 비례), 지금 지표와 같은 시계열. (2) DPM 같은 전원 관리 — VM을 모으고(지금 라이브 마이그레이션·비우기) 빈 호스트를 끄고,
용량이 필요하면 BMC나 Wake-on-LAN으로 깨움. 정족수·HA N+1·배치 규칙·고정·로컬 저장소를 어기지 않고, 적용 전 미리 보기, 수동·추천·자동 모드, 기본 끔. (3) 탄소 강도 — 사이트마다 정적 값이나
외부 원천의 gCO2/kWh, 노드·VM 배출 추정. (4) 웹·CLI·API·권한, 계량에 VM 에너지(kWh). 주인은 물음 없이 권고안으로 끝까지 나아가길 바란다 — 결정은 이 문서에 적고 물음은 §17에 둔다.

목표: (1) 노드마다 **지금 W**를 가장 믿을 만한 원천(BMC Redfish → IPMI DCMI → ACPI 전력계 → RAPL → 관리자 모델)에서 읽어 원천과 함께 지표·기록 파일(1년)에 남기고,
(2) 그 W를 VM에 **나눠**(바쁜 몫은 CPU 시간 비례, 쉬는 몫은 메모리 비례, 남는 것은 "호스트") VM 차트와 **계량 장부의 시간 칸(Wh)**에 넣으며, (3) 사이트(노드 레이블 `site`)마다
gCO2/kWh(정적 또는 외부 HTTP)를 시간마다 장부에 적어 노드·VM·폴더 배출을 보이고, (4) 노드를 **대기(standby)** — 비우고 OS를 끄기 — 로 바꾸고 BMC·WoL로 **깨우는** 기구를,
정족수·N+1·묶음·고정·로컬 디스크·Ceph·SDN 게이트웨이를 지키는 한 검사 함수 뒤에 두고, (5) 리더의 **전원 관리기**가 한가하면 대기를, 바쁘거나 N+1이 깨지면 깨우기를
추천하거나(`recommend`) 스스로 한다(`auto`) — 기본은 `off`.

## 1. 지금 있는 것(조사 2026-12-07, main `eb3b43dc`)

### 1.1 BMC·전원 펜싱
- `FenceMethod::{Ipmi, Redfish, Command}`(`crates/orbivisor-types/src/fence.rs:41`), 노드마다 1~4개(`MAX_FENCE_METHODS` `:15`). 자격은 Raft의 리소스 `NodeFence`(종류 `Kind::NodeFence`,
  id = 노드 id — `NodeSpec`이 `deny_unknown_fields`라 따로 둠), 응답은 `has_password`만(`orbivisor-api/src/node_fence.rs:30~116`), 비밀번호를 빼고 대상을 바꾸면 400(`spec_of` `:150`).
- 전원 조작 트레이트 `PowerFence { off, status }`(`orbivisor-api/src/power_fence.rs:38`) — **켜기 없음**. 실제 `Fencer`(`:45`): IPMI는 `ipmitool [-I lanplus] … chassis power off|status`
  (비밀번호는 `IPMI_PASSWORD`, `ipmi_args` `:351`), Redfish는 `reqwest` Basic·리디렉트·프록시 없음(`redfish_client` `:310`), 끄기 `ComputerSystem.Reset {"ResetType":"ForceOff"}`(`:277`),
  상태 `PowerState`(`:295`), 응답 1 MiB 상한(`redfish_json` `:523`). 호출 시한 15초(`FENCE_CALL_TIMEOUT` `:21`). 주입점 `AppState.fence: Arc<dyn PowerFence>`(`state.rs:93`).
- 부르는 곳: HA 리더 전원 펜싱(`ha.rs:442`·`fence_power` `:1007` — `ha_capable`·얼리지 않음·**HA VM이 도는** 노드만, `:1062~1075`), `fence-test`(이웃 노드 RPC `FenceStatus`), 이웃 검사
  (`orbivisord/src/fence_watch.rs`, 1시간), 경보의 꺼진 노드 전원 읽기(`alerts/power.rs` — 5분, **유지보수·위트니스는 건너뜀** `:160~164`).
- 하드웨어 감시(계획 82): 리소스 `NodeHardware`(`orbivisor-types/src/node_hardware.rs:22`, `bmc: Redfish|Ipmi|FromFence`, `resolve` `:81`), **노드가 자기 BMC를 읽음**
  (`orbivisord/src/hardware/{mod,bmc,redfish,ipmi,sysfs}.rs`): 롤업 60초·상세 10분·BMC마다 시간당 120요청(`REQUESTS_PER_HOUR`), 자기 리스가 오래되면 쉼. API는 RPC `ReadHardware`로 산 값을 읽음.
- **W 읽기는 부품 조각뿐**: Redfish PSU마다 `PowerInputWatts`(`hardware/redfish.rs:200`), IPMI SDR "Watts" 센서 → `ComponentKind::Other`(`hardware/ipmi.rs:95`), hwmon `power*_input`
  (`hardware/sysfs.rs:157~166`). 노드 전체 W(`PowerControl[].PowerConsumedWatts`·`EnvironmentMetrics`·DCMI `power reading`)·RAPL·지표 시계열은 **없음**. 값은 노드 메모리(`HardwareLive`)에만.
- 가짜: `FakeFence`(`orbivisor-api/tests/ha.rs:2298`, `HaManager::spawn_with_fence` `ha.rs:133`), `tests/power_fence.rs`의 가짜 `ipmitool` 셸(`:55`)·axum Redfish `Bmc`(`:358`, Reset·PowerState),
  `orbivisord/src/hardware/mod.rs:1695` `FakeBmc`, `scripts/fake-redfish.py`(읽기 전용 — `_scenario` 밖 POST는 405, PSU마다 `PowerInputWatts` 180), `scripts/fakehw/`(가짜 `ipmitool`·`smartctl`).

### 1.2 정족수·HA 여유·대기 상태
- `VoterKeeper`(`orbivisor-cluster/src/voters.rs`): 투표 멤버 상한 3|5|7(기본 5, 위트니스 포함), `alive_majority`(`:193` — `alive*2 > voters`), 바꾸기 전·뒤 모두 살아 있는 과반일 때만 한 번에 하나
  (`plan` `:178`), 30초 넘게 리스를 갱신하지 않은 투표 멤버는 건강한 learner(`STANDBY_LEARNERS` = 2)가 있으면 그것으로 바꿈.
- HA 여유: `scheduler::reserve_check(inv, HaReserve)`(`scheduler.rs:1506`)·`ha_capacity`(`:1475`) — 둘 다 `ha_room`(`:1520`): HA 가능·온라인·**유지보수 아님**·종료 표시 없는 노드만 용량으로 셈.
  N+1: `simulate::failure_outcome`(`simulate.rs:82`)·`simulate::readiness`(`:375`) → `HaReadiness{level, spare_mib, worst, reserve, nodes}`(`orbivisor-types/src/simulate.rs:179`), 리더가 10초마다
  (`ha.rs` `plan` `:540`), `GET /ha/readiness`, `POST /simulate`(단계 `Drain`·`Fail`, `simulate.rs:241`).
- **대기 상태는 없음.** 있는 것: `NodeSpec.maintenance`(스케줄러가 뺌 `scheduler.rs:1327`·`:1367`), 종료 표시 `NodeStatus.shutdown{action: Freeze|Failover|Migrate}`(`node.rs:261~281`).
  유지보수 + 빈 노드는 HA가 펜싱·복구하지 않고(HA VM이 없음), 경보도 건너뜀(`alerts/engine.rs:1386`·`:2139`, `alerts/power.rs:160`). 다만 리스 만료 복구 자체는 유지보수를 보지 않고 "HA VM이 없음"에 기댐.

### 1.3 비우기·균형 조정기·스케줄러
- 비우기: `POST /nodes/{key}/drain`(`orbivisor-api/src/drain.rs:28`·`start_drain` `:40` — 위트니스·오프라인 409 `node_unavailable`, 열린 비우기 409 `node_busy`, `node-drain` 모름 409) → 유지보수 켬
  → `TaskOp::NodeDrain`(그 노드의 실행기). Task `tasks/drain.rs`(`drain` `:49`): 실행 중 VM을 이름 순 하나씩, 들어오는 마이그레이션도 기다려 옮김, 유지보수가 꺼지면 멈춤, 끝에 "N VM(s) were not moved".
  대상 `target` `:342` → `pick_target` `:454`(hard affinity 묶음 `bundle` `:430`), 막힘 코드 `Blocked`(`:308`): `hvf_node`·`placement_rule`·CPU/NUMA·`local_disks`·`no_capacity`·`local_cdrom`·묶음 상대·`busy`.
  미리 보기는 시뮬레이션 단계 `Drain`(`simulate_api.rs:767`, 같은 `target`).
- 균형 조정기: 순수 계획기 `balance.rs`(`plan` `:578`, `imbalance` `:117`, VM 쿨다운 1시간, 동시 2), 리더 일 `balancer.rs`(5분, 첫 회 1분 뒤), 모드 `PlacementMode::{Off, Recommend, Auto}`
  (`orbivisor-types/src/settings.rs:241`), 정책 `Balance|Pack`, 추천 게시판 `placement_board.rs`, 적용 `placement_api.rs`(리더에서만). **쉬는 때에 "유지보수 중인 노드가 있음"이 있다**(안내서 ha.md "최적 배치").
  부하 요약 `LoadSummary{cpu1, cpu5, mem, vms[VmLoad]}`(`orbivisor-types/src/placement.rs:343`)가 리스 갱신(1초)에 실려 리더 메모리로(Raft 아님).
- 스케줄러 `schedule`(`scheduler.rs:938`)·`fits`(`:1344` — 위트니스·유지보수·종료 중 제외, 풀·브리지·SDN·CPU·NUMA·오버커밋).

### 1.4 지표·RRD
- 표본기 5초(`orbivisord/src/metrics/sampler.rs:29`, `node_sample` `:283`, `vm_sample` `:335` — VM CPU는 QEMU `cpu_ns` 차이), 메모리 1시간(`metrics/store.rs:28`), 기록 파일 `metrics/rrd.rs`
  (`OPLRRD`, f32, 칸 64개까지, `raw5s`·`min1`·`min30`·`hour6`), 칸 목록 `MetricField`(`orbivisor-types/src/metrics.rs:268`)·`NODE_FIELDS`(`:330`)·`VM_FIELDS`(`:343`), 영구 칸 id `rrd.rs:101`(1~17),
  칸 더하기 옮김 `Rrd::migrate`(`:667`, 시험 `migrates_added_field` `:1556`). 계획 81은 옛 빌드가 기존 파일을 그대로 읽게 새 `SeriesKind`(디렉터리 `alloc/`)로 갔다(`rrd.rs:56~58` 주석).
- 살아 있는 값만인 칸의 선례: `temp_max_c`(하드웨어 수집기 캐시 `hardware/mod.rs:112` → `sampler.rs:478`, RRD에 없음).
- API: `GET /nodes/{key}/metrics`(`metrics.rs:179`), `/vms/{key}/metrics`(`:243`), `…/metrics/history`(`metrics_history.rs:178`·`:209`), `/metrics/cluster`(`:367`). 웹 `web/src/charts/metrics.ts`
  (`NODE_CHARTS` `:33`, `VM_CHARTS` `:41`), 단위 `charts/format.ts:6`(W 없음).

### 1.5 계량(계획 87)
- 시간 칸 `UsageSlot`(`orbivisor-types/src/metering.rs:563`) — 열쇠 `(vm, hour, node, instance)`, 값은 **정해진 칸**(`cpu_ns`·디스크·망·`measured_ms`·`quality`), 품질 `Quality` 비트(`:518` — `estimated` 등).
  장부 `orbivisor-cluster/src/metering.rs`(`metering.redb`, Raft 밖 곁 장부, 시간 칸 varint 11값 + lz4, 판 바이트 1 — `encode_slots` `:937`), Raft 명령 `Command::Meter{node, hour, …, slots}`
  (`orbivisor-cluster/src/types.rs:81`, 모든 노드가 `metering`을 알 때만). 노드 계량기 `orbivisord/src/metering/collector.rs`(`Reading` `:53`, 정시+2분 봉인, 체크포인트 `open.json` `STATE_VERSION = 1`).
  내보내기 `usage/export.rs`(`AMOUNT_COLUMNS[26]` `:67`, 소수 셋째 자리 고정, 바이트 결정적).

### 1.6 설정·권한·사이트
- 설정은 Raft 리소스 하나 `SettingsSpec`(`deny_unknown_fields`, `settings.rs:24`, 예 `placement` `:75`·`metering` `:114`), `PATCH /settings`(`orbivisor-api/src/settings.rs:664` — 칸마다 `Option`,
  `require_feature`), 선언형 `declarative/kinds/settings.rs`. Terraform에는 `settings`가 없고 `node_hardware`는 있다.
- **사이트·데이터 센터 개념 없음.** 노드 레이블(`Resource.labels`)과 `[node] zone` → 레이블 `zone`이 가장 가깝다(클러스터 지도 판·줄).
- 권한: `privileges!`(`orbivisor-types/src/authz.rs:42~116`, 비트 차례는 뒤에 붙이기만) — 노드는 `cluster.read`·`cluster.admin`, `node.*` 없음. `NodeFence`·`NodeHardware`는 admin만 "계정" 종류
  (`orbivisor-api/src/auth.rs:81~97`). 웹 거울 `web/src/auth/permissions.ts`.
- 경보: `AlertCondition`(`orbivisor-types/src/alert.rs:295`), `NodeAlertMetric`(`:186`)·`VmAlertMetric`(`:247`), 기본 안전 규칙 `default_safety_rules`(`:2372`).
- Wake-on-LAN 없음. 노드 NIC MAC은 `NodeStatus.interfaces[].mac`(`node.rs:151`·`:328`, 노드가 스스로 알림).

## 2. 조사 — 다른 곳은 어떻게 하나 (2026-12-07, 문서 기억 바탕 — 93-1·93-5 첫 일로 다시 확인)

| | vSphere DPM | oVirt "power_saving" 정책 | OpenStack Watcher | Kepler·Scaphandre | Orbivisor 계획 93 |
|---|---|---|---|---|---|
| 노드 전력 | 호스트 전력 차트(iLO·iDRAC·IPMI 센서) | 없음(전원 관리는 펜스 에이전트) | Ceilometer 전력 지표(IPMI) | RAPL(+ACPI·Redfish), eBPF로 프로세스·파드 몫 | **BMC → DCMI → ACPI 전력계 → RAPL → 모델**, 원천을 함께 보임(§4) |
| VM 몫 | 없음(호스트만) | 없음 | 없음 | CPU 사이클·명령 수 비례 모델 | **바쁜 몫 CPU 시간 비례 + 쉬는 몫 메모리 비례**, 남는 것은 호스트(§5) |
| 모으기·끄기 | DRS가 모으고 호스트를 대기(standby)로, 목표 사용률 63 ± 18 %, 보수~공격 5단계, 수동·자동, 호스트마다 덮어쓰기 | 낮은 사용률 호스트에서 VM을 빼고 `HostsInReserve` 넘는 빈 호스트를 끔(`EnableAutomaticHostPowerManagement`) | "saving energy" 전략: 빈 노드를 Ironic으로 끔, 감사(audit) → 행동 계획 승인 | 해당 없음 | 리더 **전원 관리기**: 대기 검사 한 함수, 미리 보기 → 추천/자동, 문턱 낮음 40 %·높음 75 %(§7·§8) |
| 깨우기 | IPMI·iLO 먼저, 없으면 WoL, "대기에서 나오기"를 한 번 성공한 호스트만 자동 대상 | 펜스 에이전트 켜기 | Ironic 켜기 | 해당 없음 | **펜싱 설정의 Redfish·IPMI 켜기 → WoL(같은 L2의 다른 노드가 보냄)**, 한 번 성공한 노드만 `auto` 대상(§6.4) |
| 탄소 | vSphere 8 "Green Metrics"(호스트 전력 × 사용자가 적은 계수) | 없음 | 없음 | 없음(외부에서 곱함) | **사이트마다 정적 또는 외부 HTTP(Electricity Maps 모양)**, 시간마다 장부에(§9) |

공통으로 배울 것: (1) 노드 전체 W는 **BMC가 가장 정확**하고 RAPL은 CPU·DRAM 몫뿐이다 — 원천을 숨기지 말 것. (2) 끄기는 **비우기 + 여유 검사**의 겹침이고 모두 "추천 → 자동" 두 단계,
자동 깨우기는 **확인된 깨우기 길**이 있는 호스트만. (3) 탄소는 W × 시간 × 계수 — 계수를 시간 단위로 남겨야 지난 보고가 바뀌지 않는다.

## 3. 목표·목표 아님

### 3.1 목표
1. **노드 전력**: 원천 다섯 차례(§4.1), 5초 표본의 `power_w`·원천, 기록 파일 1년, 부하 요약에 실어 리더가 앎, `node stats`·노드 차트·Prometheus.
2. **VM 몫**: 5초마다 VM의 추정 W(§5), VM 차트, 계량 시간 칸 `energy_mwh`(품질 늘 `estimated`), 노드 시간 에너지도 장부에.
3. **탄소**: `settings.energy.carbon`(기본 값 + 사이트마다 정적/외부 HTTP), 리더가 시간마다 사이트 강도를 Raft로 적음(§9), `GET /energy`·보고·사용량 CSV의 gCO2.
4. **대기·깨우기 기구**: 노드 전원 설정(리소스 `NodePower`), Task `node-standby`(검사 → 비우기 → OS 끄기 → 꺼짐 확인)·`node-wake`(BMC 켜기/WoL → 온라인 → 유지보수 끔), 미리 보기(`dry_run`),
   **대기 검사 한 함수**(§7) — 정족수·N+1·묶음·고정·로컬 디스크·Ceph·SDN 게이트웨이·API 노드·복제본.
5. **전원 관리기**: `off`(기본)·`manual`·`recommend`·`auto`, 낮음/높음 문턱·지속 시간·최소 켜진 노드·하루 대기 횟수 상한, 깨우기 계기(수요·N+1·뜻밖의 오프라인·배치 실패), 전체 계획 미리 보기.
6. 표면: API·OpenAPI·CLI(`energy …`, `node standby|wake|power …`)·웹(에너지 화면·노드 전원·VM 차트·사용량 열·지도)·경보(`node_wake_failed`, 지표 `power_w`)·기능 상수 둘·시험(가짜 BMC·RAPL·WoL·탄소 원천, `energy-it`).

### 3.2 목표 아님
- PDU·UPS 콘센트 단위 읽기(SNMP), 랙 전력 상한(power capping — Redfish `PowerLimit`), CPU 주파수·C-state 조정(governor) — 후속(§16).
- PUE(시설 효율 계수)·물·내재 탄소(embodied) — 후속. 탄소는 운영 전기의 직접 배출만.
- "탄소가 낮은 시간·사이트로 일을 옮김"(carbon-aware 스케줄링) — 강도 기록이 쌓인 뒤 후속.
- 노드 전체 롤링 끄기(야간 일정표) — 전원 관리기 `auto`와 겹친다. 일정은 경보·자동화 밖 cron으로 `energy set --mode`를 부르게 안내.
- macOS(HVF)·위트니스 노드의 전력·대기.

## 4. 노드 전력 읽기 (결정 1)

### 4.1 원천과 차례 — 노드마다 처음 되는 것 하나
| 차례 | 원천(`source`) | 읽는 것 | 간격 | 뜻 |
|---|---|---|---|---|
| 1 | `redfish` | 새 스키마 `Chassis/{id}/EnvironmentMetrics` `PowerWatts.Reading`, 없으면 옛 `Chassis/{id}/Power` `PowerControl[0].PowerConsumedWatts` | 2분 | 노드 전체(PSU 입력) |
| 2 | `ipmi_dcmi` | `ipmitool [-I lanplus …] dcmi power reading` "Instantaneous power reading: N Watts"(BMC IPMI over LAN, 없으면 호스트 안 `/dev/ipmi0`) | 2분 | 노드 전체 |
| 3 | `acpi_meter` | hwmon 칩 이름 `power_meter`(ACPI 전력계 드라이버 `acpi_power_meter`)의 `power1_average`, 없으면 `power1_input`(µW) | 5초 | 노드 전체 |
| 4 | `rapl` | `/sys/class/powercap/intel-rapl:N/energy_uj`(패키지마다, 하위 `dram` 있으면 더함 — AMD Zen도 같은 드라이버) 차이 ÷ 시간 + 노드 설정 `other_watts`(기본 0) | 5초 | CPU 소켓·DRAM 몫(+ 적은 나머지) — **노드 전체보다 작다** |
| 5 | `model` | 노드 설정 `idle_watts + (max_watts − idle_watts) × CPU 사용률` — 둘 다 적었을 때만 | 5초 | 추정 |
| — | 없음 | `power_w: null` | | 모름(0이 아님) |

- 같은 BMC 설정을 다시 쓴다: 1·2는 계획 82 `NodeHardware.bmc`(읽기 전용 계정 권함 — 전력 읽기는 `ReadOnly`로 됨). `bmc`가 없으면 1·2는 건너뛴다(펜싱 계정을 몰래 쓰지 않음 — `from_fence`면 씀).
- **BMC 부하**: 지금 예산(시간당 120 — 롤업 60, 상세 ≈6 + 바뀔 때, 이벤트 기록 12)에 전력 30을 더해 ≈108. 상한은 그대로 두고, 상한에 닿으면 전력 읽기가 먼저 미뤄진다(건강 롤업 먼저).
  2분 사이의 5초 점은 마지막 값을 그대로 쓴다(계단). 실패는 계획 82의 물러나기를 따르고, 세 번 이어 실패하면 다음 차례 원천으로 내려간다(바뀔 때만 info 로그 한 줄).
- RAPL: `energy_uj`는 `max_energy_range_uj`에서 감김을 견딘다. 커널 5.10부터 root만 읽음 — orbivisord는 root. aarch64(실험실)에는 없다.
- ACPI 전력계·RAPL 경로는 계획 82 `[test] hardware_root` 아래에서 읽는다(가짜 트리로 시험).
- 원천 판정은 순수 함수 `pick_power_source(avail) -> Option<PowerSource>`(`orbivisor-types/src/energy.rs` — 새), 실제 읽기는 `orbivisord/src/hardware/power.rs`(새).

### 4.2 어디에 두나
- **노드 메모리 + 기록 파일**: `NodeSample.power_w: Option<f32>`·`power_source: Option<PowerSource>`, RRD 칸 `power_w`(노드)·VM `power_w`(§5). **Raft에 쓰지 않는다**(지표와 같음).
  칸을 더하는 길은 93-1 **첫 일**로 정한다: 옛 빌드가 `Rrd::migrate`로 칸이 더해진 파일을 열면 `.v{n}`로 옮겨 기록을 잃는지 확인 — 잃으면 계획 81처럼 새 `SeriesKind::Power`(디렉터리
  `metrics/power/node.rrd`·`metrics/power/vm/{id}.rrd`, VM 파일 따라가기는 `vm/`과 같은 정리 함수를 공유)로, 아니면 `NODE_FIELDS`·`VM_FIELDS` 끝에 붙인다. 칸 id 18·19.
- **부하 요약**: `LoadSummary.power_w: Option<u32>`·`power_source`(선택 칸 — 옛 리더는 버림). 리더의 전원 관리기와 `GET /energy`가 쓴다.
- **노드 상태**: `NodeStatus.energy: Option<NodeEnergyState{source, idle_watts_learned}>`(바뀔 때만 — 원천이 바뀌거나 학습 값이 5 % 넘게 바뀔 때, 많아야 10분에 한 번). 화면이 노드 목록에서 원천을 보이게.

### 4.3 쉬는 전력(idle) 기준
- VM 몫(§5)과 대기 절약 추정(§8.3)에 쓴다. 노드 설정 `idle_watts`가 있으면 그것, 없으면 **학습 값** = 지난 7일 `min30` 층 칸 최소값들의 10번째 백분위(하루치가 모이기 전에는
  지금까지 본 최소). `model` 원천이면 설정의 `idle_watts`.

## 5. VM 몫 (결정 2)

5초 표본마다(같은 읽기 — 새 읽기 없음):
- `P` = 노드 W, `I` = 쉬는 기준(§4.3, `P`를 넘지 않게 자름), 바쁜 몫 `D = P − I`.
- VM *i*의 W = `D × cpu_i / cpu_host` + `I × mem_i / mem_node`. `cpu_i`는 QEMU 프로세스 CPU 시간 차이(지금 `vm_sample`), `cpu_host`는 같은 5초의 **호스트 전체** CPU 시간
  (`/proc/stat` 바쁜 합 — VM 밖 프로세스 몫이 남음), `mem_i`는 VM 할당 메모리, `mem_node`는 노드 메모리 전체.
- 그래서 VM 합 ≤ 노드 W이고, 남는 것(호스트 프로세스·할당 안 된 메모리 몫)은 **"호스트(나누지 않음)"**으로 보고에 남는다 — 빈 노드의 쉬는 W를 VM에 떠넘기지 않는다.
- 원천이 `rapl`이면 VM 몫도 그만큼 작다(원천을 VM 값에도 함께 보임). 원천이 없으면 VM W도 `null`.
- 순수 함수 `vm_power_shares(node_w, idle_w, host_cpu_ns, vms[(cpu_ns, mem_mib)], node_mem_mib) -> Vec<f32>`(`orbivisor-types/src/energy.rs`) — 시험이 합 ≤ 노드·음수 없음·0 나누기 없음을 본다.

### 5.1 계량 장부(계획 87)
- 노드 계량기의 `Reading`에 VM W를 더하고 시간 칸에 `energy_mwh += W × Δt`(밀리Wh, 정수). 칸 품질은 늘 `estimated`(모델 값)이고, 원천을 칸에 `energy_source`(u8)로 남긴다
  (한 시간 안에 바뀌면 그 시간의 "가장 나쁜" 원천 — `redfish` < … < `model`).
- **노드 에너지**도 남긴다: `Command::Meter`에 선택 칸 `node_energy: Option<NodeEnergy{mwh, source, measured_ms}>` — 노드가 지워져도 보고가 남게(RRD는 노드 로컬).
- 장부 바뀜: `UsageSlot`·`UsageTotals`에 `energy_mwh`·`energy_source`(`#[serde(default)]`), `encode_slots`·`encode_totals` 판 바이트 2(판 1 읽기 그대로), 새 표 `node_energy`((node, hour) → mwh·source),
  체크포인트 `STATE_VERSION = 2`(판 1을 읽고 에너지 0부터). 새 칸은 모든 노드가 `energy-metrics`를 알 때만 보낸다(옛 노드가 모르는 `Meter`를 받지 않게).
- 내보내기 `AMOUNT_COLUMNS` 끝에 `energy_kwh`·`co2_g`(§9.3) — 소수 셋째 자리 고정, 기존 열 차례·바이트 그대로(기능 없는 클러스터는 두 열을 내지 않음).

## 6. 대기·깨우기 기구 (결정 3)

### 6.1 노드 전원 설정 — 리소스 `NodePower`(새 종류, id·이름 = 노드)
`NodeSpec`이 `deny_unknown_fields`라 `NodeFence`·`NodeHardware`처럼 따로 둔다.
```jsonc
{
  "meter": { "idle_watts": 95, "max_watts": 420, "other_watts": 60 },   // 선택: 모델·RAPL 보탬·쉬는 기준 덮어쓰기(1~10000)
  "standby": {
    "allowed": true,                       // 이 노드를 대기로 보낼 수 있나(기본 true — 전원 관리기가 off면 쓰이지 않음)
    "wake": "auto",                        // auto(BMC 있으면 BMC, 없으면 WoL) | bmc | wol
    "wol": { "mac": "3c:ec:ef:12:34:56", "broadcast": "10.0.0.255", "port": 9 }   // 선택: 없으면 노드 상태의 관리 NIC MAC·그 서브넷 브로드캐스트
  }
}
```
- 상태 `NodePowerStatus{state: on|entering_standby|standby|waking|wake_failed, since, by: manual|dpm, task?, wake_verified_at?, cycles: [오늘 대기 시각…], last_error?}` — 리더(Task)가 쓴다.
- `PUT`·`DELETE /nodes/{key}/power-settings`(If-Match, `cluster.admin`, 위트니스·macOS 400), `GET`은 `cluster.read`. 선언형 종류 `NodePower`(비밀 없음), Terraform `orbivisor_node_power`(일반 종류 표에 한 줄).
- `POST /nodes/{key}/power-settings/test`: 깨우기 길을 **켜지 않고** 본다 — BMC면 펜싱 설정의 Redfish·IPMI로 전원 상태 읽기(15초), WoL이면 보낼 노드(§6.4)가 있는지·MAC 모양.

### 6.2 대기로(Task `node-standby`, 리더 노드의 실행기)
1. **검사**(§7 `standby_blockers`) — 하나라도 있으면 409 `standby_blocked`(이유 목록). `dry_run: true`면 여기서 멈추고 미리 보기(§7.3)를 200으로.
2. `NodePower.status.state = entering_standby`, 노드 유지보수 켬(비우기와 같은 `set_maintenance`).
3. **비우기**: 지금 `start_drain`과 같은 Task `node-drain`를 만들고 기다린다(옮기기는 그 노드의 실행기 — 지금 그대로). 실패("N VM(s) were not moved")·유지보수가 꺼짐·30분 넘음이면 **되돌림**:
   유지보수를 원래대로(대기가 켠 것이면 끔), 상태 `on`, Task 실패(옮긴 VM은 돌려놓지 않음 — 비우기와 같음).
4. 끝 검사: 그 노드에 `spec.node`인 실행 중 VM 0·들어오는 마이그레이션 0·검사(1) 다시 통과(그 사이 바뀐 것).
5. **OS 끄기**: 그 노드에 노드 사이 RPC `PowerOffSelf{task}` — 노드가 Raft를 `read_index`로 다시 읽어 상태가 `entering_standby`이고 로컬 QEMU가 없고 HA watchdog이 꺼져 있으면(빈 노드는 magic close —
   ha.md "HA VM이 없을 때 정상 종료") 답한 뒤 2초 후 `systemctl poweroff`(`[power] poweroff_cmd`, 시험 고리). 거절이면 되돌림.
6. **꺼짐 확인**(10분): 리스 끊김 + (BMC가 있으면) 펜싱 설정으로 전원 `Off`. BMC가 없으면 리스 끊김 + 노드 주소 ping 없음 3분. 확인되면 `state = standby`, `cycles`에 시각.
   10분 넘어 꺼지지 않으면 상태 `standby`가 아니라 `on`으로 두고 Task 실패 "node did not power off" — 유지보수는 남김(운영자가 봄), 경보 `node_standby_failed`는 만들지 않고 Task 실패 알림으로.
- 대기 노드는 **유지보수 + 빈 노드**라 HA가 펜싱·복구하지 않고 경보가 건너뛴다(§1.2) — 새 예외를 만들지 않는다. 다만 셋을 고친다: (a) 균형 조정기의 쉬는 이유 "유지보수 노드가 있음"에서
  `state = standby`인 노드는 뺌(늘 쉬지 않게), (b) 다시 등록할 때 종료 표시(`Failover`)를 지우는 지금 길을 대기 노드에도(정상), (c) 노드 목록·지도의 "오프라인"을 "대기"로.
- 리더 자신은 대기로 보내지 않는다(409 `node_is_leader` — 작업이 그 노드에서 돌기 때문, 리더 옮기기는 후속). 전원 관리기도 리더를 고르지 않는다.

### 6.3 깨우기(Task `node-wake`, 리더 노드의 실행기)
1. 상태 `waking`. 방법 고르기(`wake`): `bmc` → 그 노드 `NodeFence`의 첫 Redfish·IPMI 방법으로 **켜기**(새 `PowerFence::on` — Redfish `ComputerSystem.Reset {"ResetType":"On"}`,
   IPMI `chassis power on`, 15초 시한). `Command` 방법은 켜기가 없어 건너뜀. `wol` → §6.4. `auto` → BMC 방법이 있으면 BMC, 실패하거나 없으면 WoL.
2. 온라인 기다림(`wake_timeout`, 기본 15분 — 노드가 다시 등록하고 리스를 갱신). 그 사이 BMC가 `On`을 30초 안에 보이지 않으면 한 번 더 켜기.
3. 온라인이면: 유지보수 끔(대기가 켠 것만), `state = on`, `wake_verified_at = 지금`. 넘으면 `state = wake_failed`, 경보 `node_wake_failed`(기본 안전 규칙), 유지보수는 남김.
- 깨운 노드는 비어 있다 — 균형 조정기·처음 놓기가 채운다(되돌려 놓지 않음).
- 대기가 아닌 꺼진 노드(장애)도 깨우기를 받는다(`POST …/wake`는 `state`와 상관없이 — 오프라인일 때만, 온라인이면 409 `node_online`) — 운영자 손 켜기 단추가 된다.

### 6.4 Wake-on-LAN
- 매직 패킷(0xFF × 6 + MAC × 16, UDP 9 기본)을 **같은 L2의 다른 온라인 노드**가 보낸다: 대상 노드의 마지막 `NodeStatus.interfaces`에서 MAC의 인터페이스 주소 서브넷을 찾아, 그 서브넷에
  주소가 있는 온라인 노드(리더 먼저) → 노드 사이 RPC `SendWol{mac, broadcast, port}` → 그 노드가 그 인터페이스로 브로드캐스트 3번(1초 간격). 없으면 리더가 모든 인터페이스로 `255.255.255.255`.
- WoL은 NIC·BIOS 설정(`ethtool -s IF wol g`, 재부팅 뒤에도 — NetworkManager `802-3-ethernet.wake-on-lan magic`)이 있어야 한다. 노드가 `ethtool IF`의 `Wake-on: g`를 읽어
  `NodeEnergyState.wol_ready`로 알리고, 웹이 꺼져 있으면 노란 글. 켜는 것은 운영자 몫(안내서 명령).
- 확인할 수 없는 길이다(보냈다 ≠ 켜짐) — 그래서 **`auto` 모드는 한 번 실제로 깨어난(`wake_verified_at`) 노드만** 대기로 보낸다(vSphere와 같음).

## 7. 대기 검사 — 한 함수 (결정 4)

`standby_blockers(inv, node, ctx) -> Vec<Blocker>`(순수, `orbivisor-api/src/power_plan.rs` — 새). 수동·추천·자동·미리 보기 모두 이것을 쓴다. 이유마다 코드·사람 글.

### 7.1 막는 것
| 코드 | 조건 |
|---|---|
| `mode_off` | 설정 모드가 `off`(수동 Task만 — `manual` 이상이면 통과) |
| `upgrading` | `power-management`를 모르는 노드가 있음 |
| `not_eligible` | 위트니스·macOS(HVF)·`NodePower.standby.allowed = false`·오프라인·이미 대기·리더 자신 |
| `no_wake_path` | 깨우기 길 없음(BMC 켜기 방법도 WoL MAC도 없음), `auto`면 `wake_verified_at` 없음도 |
| `quorum` | 이 노드가 투표 멤버이고, 끈 뒤 살아 있는 투표 멤버 − 1이 과반이 안 됨(= **끈 뒤에도 투표 멤버 하나를 더 잃어도 정족수**). 3 투표 클러스터에서는 투표 멤버를 끄지 않는다. |
| `ha_capacity` | 이 노드를 비우고 뺀 뒤의 N+1 판정(`simulate::readiness` — 시뮬레이션 단계 `Drain` 뒤)이 `ok`가 아니거나, `ha_reserve`(`reserve_check`)가 깨짐. 지금 판정이 이미 `ok`가 아니면 그것만으로 막음 |
| `vm_blocked` | 비우기 미리 보기(`Drain` 단계와 같은 `target`)에서 남는 VM이 있음 — 고정(`placement.pinned`)·로컬 디스크·hard 규칙·CPU/NUMA·`local_cdrom`·묶음·`no_capacity` 이유를 그대로 |
| `pinned_vm` | 고정 VM이 이 노드에서 돎(비우기는 고정을 옮기지만 대기는 **사람이 고정한 VM을 움직이지 않는다**) |
| `stopped_local` | 꺼진 VM이 이 노드의 로컬 풀에만 디스크가 있음(대기 중에는 켤 수 없음 — `manual`은 경고로 낮춤) |
| `replica_holder` | 이 노드가 다른 노드 VM의 로컬 디스크 복제본(계획 55)을 가짐 |
| `ceph_daemon` | 이 노드에 Ceph mon·mgr·osd가 있음 |
| `sdn_gateway` | SDN 게이트웨이 후보(`spec.sdn.gateway`)이고 같은 physnet에 남는 온라인 후보가 하나 이하 |
| `last_api` | API 역할 노드이고 남는 온라인 API 노드가 없음 |
| `backup_store` | 노드 로컬 백업 저장소가 있음 |
| `busy` | 이 노드·클러스터에 열린 비우기·대기·깨우기 Task, HA 복구 중, 뜻밖에 오프라인인 노드가 있음(전원 관리기는 고장 난 클러스터에서 더 끄지 않음) |
| `min_hosts` | 끈 뒤 켜진(위트니스가 아닌) 노드가 `min_hosts_on`(기본 2) 미만 |
| `cycle_limit` | 오늘(UTC) 이 노드의 대기 횟수가 `max_cycles_per_day`(기본 2) 이상 — 하드웨어 보호 |
| `headroom` | 비운 뒤 남는 노드의 예상 CPU·메모리 사용률(부하 요약 + 옮겨 온 VM — 균형 조정기의 `NodeUse` 모델)이 높음 문턱(§8.1)을 넘는 노드가 있음 — 전원 관리기 판단에만(수동은 경고) |

- 수동 Task(`POST /nodes/{key}/standby`)는 위 표 가운데 `headroom`·`stopped_local`을 **경고**로 낮추고 나머지는 막는다. `force`는 두지 않는다(안전 검사를 넘는 길 없음 — 정 필요하면 비우기 + 손 끄기).

### 7.2 VoterKeeper와 함께
- 투표 멤버를 끄면 30초 뒤 키퍼가 건강한 learner로 바꾼다(§1.2) — 그래서 `quorum` 검사는 **바꾸기 전** 순간을 본다. 전원 관리기는 투표 멤버가 아닌 노드를 먼저 고른다(§8.2).

### 7.3 미리 보기
`dry_run`·전원 관리기 미리 보기 응답: `{node, blockers[], warnings[], moves[{vm, from, to}], stays_stopped[], readiness_after{level, spare_mib}, voters_after{alive, total}, saving_w?, saving_source}`.
옮기기는 시뮬레이션 `Drain`과 같은 대상이라 실제 비우기와 같을 가능성이 높지만(부하 점수가 그 사이 바뀔 수 있음) 같다고 약속하지 않는다 — 화면 글에 적는다.

## 8. 전원 관리기 (결정 5)

### 8.1 설정 `settings.energy.power_management`
```jsonc
{ "mode": "off",              // off(기본) | manual(사람이 Task만) | recommend(추천) | auto(스스로)
  "low": 40, "high": 75,      // 켜진 노드의 CPU·메모리 예상 사용률 문턱(%) — 5 ≤ low < high ≤ 95, high − low ≥ 15
  "idle_minutes": 30,         // 낮음 아래로 이만큼 이어져야 대기(10~240)
  "wake_minutes": 5,          // 높음 위로 이만큼 이어지면 깨우기(1~60)
  "min_hosts_on": 2,          // 늘 켜 둘 노드 수(2~64, 위트니스 빼고)
  "max_cycles_per_day": 2,    // 노드마다 하루 대기 횟수(1~10)
  "wake_timeout_minutes": 15 }// 5~60
```
`recommend`와 `auto`는 모드 이름을 최적 배치(`placement.mode`)와 같게 둔다. `off`로 바꾸면 대기 노드는 **그대로**(자동으로 깨우지 않음 — 화면이 "대기 노드 N대 — 깨우기"를 보임).

### 8.2 판단(리더, 5분마다 — 균형 조정기와 같은 틀 `orbivisor-api/src/power_mgmt.rs`, 계획기는 순수 `power_plan.rs`)
- **수요**: 켜진 노드마다 부하 요약의 CPU(5분)·메모리 `max(사용, 할당)`, 클러스터 사용률 = 합 ÷ 켜진 용량(CPU 수·메모리). 요약이 없는 노드가 있으면 쉰다(`paused: load unknown`).
- **깨우기 먼저**(차례대로 첫 것):
  1. 뜻밖에 오프라인인 노드가 생김(대기가 아닌 노드의 리스가 `fence_after` 넘게 끊김) → 대기 노드 하나(HA 보충).
  2. N+1 판정이 `ok`가 아님(지금 켜진 노드로) → 하나.
  3. CPU나 메모리 클러스터 사용률이 `high`를 `wake_minutes` 넘게 넘음, 또는 한 노드가 `high` + 10 %p를 넘고 균형 조정기가 옮길 곳이 없음 → 하나.
  4. 지난 5분에 스케줄러가 `no_capacity`로 VM 시작·만들기를 거절함(리더 메모리의 셈 — API 노드가 RPC로 알림) → 하나.
  - 깨울 노드 고르기: `wake_verified_at`가 있는 것 → 노드 메모리가 큰 것 → 쉬는 W가 작은 것 → 이름. 깨우기가 끝나고 10분(자리 잡음) 뒤에야 다음 깨우기·대기를 본다.
- **대기**(깨울 일이 없을 때): CPU·메모리 사용률이 모두 `low` 아래로 `idle_minutes` 이어짐 → 후보마다 `standby_blockers`가 빈 노드 가운데 **옮길 메모리가 적은 것** → 투표 멤버가 아닌 것
  → 쉬는 W가 큰 것(절약 큼) → 이름. **한 회차에 하나**, 끝나고 30분 쉼(되풀이 방지 — 깨우기 뒤 1시간 안에는 대기하지 않음).
- `recommend`: 추천 게시판(최적 배치 게시판과 같은 모양, 회차마다 새로)에 `{id, action: standby|wake, node, reason, saving_w?, preview}`. 적용 `POST /power-management/recommendations/{id}/apply`
  (리더에서만, 지금 상태로 다시 검사 — 아니면 409 `recommendation_stale`).
- `auto`: 곧바로 Task. 감사 로그 `power.standby`·`power.wake`(detail `auto: svc03 standby (cpu 22% < 40% for 30m), saving ~180 W`).
- **균형 조정기와**: 전원 관리기가 Task를 돌리는 동안 균형 조정기는 쉰다(지금의 "비우기 중" 이유 그대로). 전원 관리기는 균형 조정기의 `pack`/`balance`를 바꾸지 않는다(모으기는 비우기로 함).

### 8.3 절약 추정
- 대기 후보의 `saving_w` = 그 노드의 쉬는 W(§4.3) + 그 노드 VM이 옮겨 가도 남는 몫은 0으로 봄(VM 몫은 다른 노드로 감). 원천이 `rapl`·`model`이면 "추정" 표시, 없으면 `null`("모름").
- `GET /energy`의 `standby_saving_w` = 대기 노드들의 쉬는 W 합(대기 중 BMC가 주는 대기 전력이 있으면 뺌 — Redfish는 꺼져도 W를 줌).

### 8.4 전체 계획 미리 보기
`POST /power-management/preview {settings?}` — 지금(또는 준 설정으로) 전원 관리기가 **연이어** 할 일을 끝까지 돌려 본다(대기 n대를 차례로 — 한 회차 하나 규칙은 무시, 각 단계 뒤 시뮬레이션 상태로):
`{steps[{action, node, moves, readiness_after, saving_w}], stop_reason, total_saving_w, warnings}`. Raft 쓰기·Task 없음(시뮬레이션 API와 같은 한도·429·30초).
시뮬레이션 `POST /simulate`에 단계 `standby {node}`(= `Drain` + 그 노드 끔, 막힘은 `standby_blockers`)도 더한다.

## 9. 탄소 강도 (결정 6)

### 9.1 설정 `settings.energy.carbon`
```jsonc
{ "default_g_per_kwh": 436,                     // 0~2000, 기본 없음(없으면 탄소를 셈하지 않음)
  "sites": [                                     // 노드 레이블 site의 값마다, 최대 32
    { "site": "seoul-1", "g_per_kwh": 436 },
    { "site": "dc-eu", "source": { "url": "https://api.electricitymaps.com/v3/carbon-intensity/latest?zone=DE",
        "pointer": "/carbonIntensity", "header": "auth-token", "token": "…",   // token은 비밀 — 쓰기만
        "every_minutes": 60, "fallback_g_per_kwh": 380 } } ] }
```
- 노드의 사이트 = 노드 레이블 `site`(없으면 기본). 레이블은 지금 `node label`·`PUT /nodes/{key}`로 둔다 — 새 칸 없음.
- 외부 원천은 **모양 하나**(HTTPS GET + JSON 포인터 + 선택 머리 비밀) — Electricity Maps·영국 carbonintensity.org.uk(`/data/0/intensity/actual`)·사내 원천을 덮는다. WattTime(MOER, lbs/MWh·로그인 흐름)은 후속.
- 비밀 `token`은 다른 비밀과 같은 틀: Raft의 설정에만, 응답·watch·설정 이력(`$secret`)·선언형(`secretRef`, 대상 URL이 바뀌면 `secret_target_changed`)·로그·오류 글에서 가림, 빼고 보내면 같은 URL일 때 저장된 것.
- 리더가 가져온다(15초 시한, 응답 64 KiB, 리디렉트 없음, 사이트마다 `every_minutes` 5~1440). 실패하면 마지막 값(6시간까지), 그 뒤 `fallback_g_per_kwh`, 없으면 기본 값 — 쓴 값의 출처를 `source: static|external|stale|fallback`로.

### 9.2 시간마다 장부에
- 리더가 **정시마다** 사이트마다 그 시간의 강도(외부면 그 시간에 가져온 값들의 평균) 하나를 Raft 명령 `Command::CarbonIntensity{hour, sites[{site, g_per_kwh, source}]}`로 적고, 구성원이
  곁 장부 새 표 `carbon_hour`((site, hour) → g·source)에 쌓는다(계량 장부와 같은 보존·빈틈 메우기). 사이트 32개 × 하루 24 × 30 B ≈ 23 KiB/일.
- 그래서 지난 보고는 설정을 바꿔도 바뀌지 않는다. 강도가 없는 시간(기능 전·리더 없음)은 그 시간의 기본 값으로 메우고 품질 `estimated`.

### 9.3 배출 셈
- 노드·VM 시간 칸의 gCO2 = `energy_mwh / 1e6 × g_per_kwh(그 노드의 그 시간 사이트)` — VM은 **그 시간에 돌던 노드의 사이트**(시간 칸 열쇠에 노드가 있음).
- `GET /energy`의 지금 배출률 g/h = 노드 W × 사이트 강도. 보고·CSV `co2_g`(소수 셋째 자리).

## 10. API·CLI 요약
| 바뀜 | 내용 |
|---|---|
| 지표 | `NodeSample.power_w`·`power_source`, `VmSample.power_w`, 기록 조회 칸 `power_w`, `/metrics/cluster` 합, Prometheus `orbivisor_node_power_watts{source}`·`orbivisor_vm_power_watts` |
| `GET /api/v1/energy` | `{nodes[{node, name, state, power_w, source, idle_w, site, g_per_kwh, co2_g_per_h}], totals{power_w, co2_g_per_h, standby_nodes, standby_saving_w}, top_vms[≤10]}` — `cluster.read`, VM 줄은 볼 수 있는 VM만 |
| `GET /api/v1/energy/report` | `?from&to&by=node\|site\|vm\|folder` → kWh·gCO2·덮음(`measured_ms`)·품질, 노드는 장부 `node_energy`, VM·폴더는 계량 권한과 같음(계획 87) |
| 노드 | `GET\|PUT\|DELETE /nodes/{key}/power-settings`, `POST …/power-settings/test`, `POST /nodes/{key}/standby {dry_run?}`(200 미리 보기 / 202 Task / 409 `standby_blocked`·`node_is_leader`), `POST /nodes/{key}/wake`(202 / 409 `node_online`) |
| 전원 관리 | `GET /api/v1/power-management`(모드·상태·쉬는 이유·추천·진행 Task), `POST …/preview`, `POST …/recommendations/{id}/apply` |
| 설정 | `PATCH /settings {"energy": {"power_management": {…}, "carbon": {…}}}` — 준 칸만, `cluster.admin` |
| 시뮬레이션 | 단계 `standby {node}` |
| 사용량 | 시간 칸·합 `energy_kwh`·`co2_g`, CSV 두 열 |
| 경보 | 조건 `node_wake_failed`(기본 안전 규칙), 지표 `NodeAlertMetric::PowerW`·`VmAlertMetric::PowerW` |
| CLI | `energy status`·`energy report --by site --from … --to …`·`energy set --mode recommend --low 40 --high 75 …`·`energy carbon set --default 436 --site seoul-1=436 --site-source dc-eu=URL --pointer /carbonIntensity --token-stdin`, `power-management recommendations\|apply ID\|preview`, `node power get\|set NODE --wake bmc\|wol --mac … --idle-watts …\|test`, `node standby NODE [--dry-run] [--wait]`, `node wake NODE [--wait]`, `node stats`·`vm stats`에 W 열, `simulate standby NODE` |

## 11. 웹
- **에너지 화면**(인프라 › 용량 계획 옆 "에너지", 지연 조각): 타일(지금 W·오늘 kWh·g/h·대기 노드와 절약 W), 노드 표(상태 켜짐/대기/깨는 중/깨우기 실패·W·원천 칩("BMC"·"추정")·사이트·강도), 차트(클러스터 W 1일·1주),
  보고 탭(기간·묶음 — kWh·gCO2 표와 CSV), **전원 관리 탭**(모드·문턱 요약, 쉬는 이유, 추천 표 — 대기/깨우기·이유·절약·"미리 보기"·"적용"(admin), auto면 시작한 Task, "전체 계획 미리 보기" 단계 목록),
  admin의 "설정" 서랍(모드·문턱·지속·최소 노드·횟수, 탄소 기본·사이트 표(정적/외부 — 비밀 칸 `type=password`, "설정됨" 표시)).
- 노드: 행 메뉴 "대기로 전환…"(대화상자 = 미리 보기: 옮기기 목록·N+1 뒤·정족수·경고·막힘 이유, 확인) · "깨우기", 상태 배지 "대기"(달 그림 — 색 말고 글도), 노드 상세 모니터 탭 전력 차트(원천 글),
  하드웨어 탭 아래 "전원 관리" 절(깨우기 방법·WoL MAC(인터페이스에서 고르기)·`Wake-on: g` 안내·쉬는/최대 W·"깨우기 길 시험"·마지막 확인된 깨우기).
- VM 상세 모니터: 전력 차트 "추정" 표시와 계산 설명 도움말. 사용량 화면 열 kWh·gCO2(기능 있을 때). 클러스터 지도: 대기 노드는 흐린 칸 + "대기" 꼬리표.
- 옛 서버(기능 없음)면 새 칸·메뉴 숨김. i18n ko/en, 도움말 주제. **첫 화면 묶음은 늘지 않는다**(에너지 화면·대화상자는 지연 조각, 노드 표 배지 글은 노드 조각 묶음).

## 12. 권한·보안
- **새 권한 없음.** 읽기(`GET /energy`·노드 전력·전원 관리 상태) `cluster.read`, VM 전력·사용량 에너지는 VM 읽기·계량 권한 그대로. 대기·깨우기·전원 설정·설정 `energy`·추천 적용은 `cluster.admin`
  (비우기와 같음 — 호스트를 끄는 일이라 operator에게 주지 않음. 최적 배치 적용(operator)과 다름을 안내서에 적음).
- `NodePower`는 비밀이 없어 "계정" 종류가 아니다(읽기 `cluster.read`). 깨우기 BMC 자격은 `NodeFence`의 것을 쓰고 새로 받지 않는다.
- `PowerOffSelf`는 노드 사이 RPC(상호 TLS) + 노드가 Raft로 상태를 다시 확인 — API에서 곧바로 노드를 끄는 길은 없다. 시험 고리 `[power] poweroff_cmd`·`[test]`는 기능 빌드(`metrics-it` 틀)에만.
- 매직 패킷은 인증이 없다(같은 L2의 누구나 켤 수 있음 — 끄는 길은 아님). 안내서에 관리망 분리를 권함.
- 외부 탄소 원천: HTTPS만(`http`는 400 — 시험 빌드만 예외), 리디렉트·프록시 없음, 응답 상한, 오류 글에 URL 질의·머리 없음.

## 13. 판·호환·업그레이드

### 13.1 기능 상수(`FEATURES` 끝 — 계획 92가 더한 것 뒤, 이 차례)
- **`energy-metrics`**: 노드 전력 읽기·RRD 칸·부하 요약 칸·`NodeStatus.energy`·`NodePower.meter`·VM 몫·`Meter` 에너지 칸·`node_energy`·`CarbonIntensity` 명령·`settings.energy.carbon`·
  `GET /energy*`·경보 지표·사용량 두 열. 모든 노드가 알 때만 설정·명령을 받음(409 `cluster_upgrading`), 그 전에는 노드가 읽기만 하고 장부에 보내지 않음.
- **`power-management`**: `NodePower.standby`·상태, Task 둘·RPC 둘(`PowerOffSelf`·`SendWol`)·`PowerFence::on`, `settings.energy.power_management`, 전원 관리기, 미리 보기, 시뮬레이션 단계, 경보 조건.
  모든 노드(위트니스 포함)가 알아야 함 — 옛 노드는 대기 노드를 "오프라인"으로만 본다.

### 13.2 data-format
- 93-1(`NodeStatus.energy`·`LoadSummary` 선택 칸·종류 `NodePower`(새 — 옛 노드는 모르는 종류를 건너뜀 확인)·RRD 칸 — 같은 번호 1), 93-2(`Command::Meter` 선택 칸·`metering.redb` 판 바이트 2·새 표 `node_energy`·
  `open.json` 판 2 — 장부 형식 판이 오르므로 data-format 번호 +1, 되돌리기 전에 지울 것 없음(판 1 읽기 유지)), 93-3(`Command::CarbonIntensity`·새 표 `carbon_hour`·설정 칸 — 같은 번호 1), 93-4(`NodePower.status`·
  `TaskOp::NodeStandby`·`NodeWake` — 같은 번호 1). 단계마다 지문 한 줄 + 판단 주석.

### 13.3 업그레이드 중
- 전원 관리기는 `power-management`가 모이기 전에는 쉰다(`paused: some nodes do not support power management yet`). 대기 노드가 있는 채 옛 판으로 되돌리기는 지원하지 않는다 — **되돌리기 전에 모두 깨우고
  모드를 off로**(안내서 "되돌리기 전에 지울 것"에 한 줄).

## 14. 시험

| 층 | 무엇 | 어디서 |
|---|---|---|
| Rust 단위 | `pick_power_source` 차례·내려가기, RAPL 감김·`dram` 더하기, DCMI 출력 파서(고정물 — 판 셋), Redfish `EnvironmentMetrics`·`PowerControl` 파서, `vm_power_shares`(합 ≤ 노드·쉬는 몫·0 나누기·`null`), 쉬는 기준 학습, 장부 판 1↔2 왕복·판 1 읽기, 체크포인트 판 2, `co2` 셈·사이트 고르기·빈 시간 메우기, `standby_blockers` 표(위 §7.1 코드마다 — 3·5 투표 정족수, N+1 ok/degraded, 고정·로컬·복제본·Ceph·게이트웨이·마지막 API·최소 노드·횟수), `power_plan` 표(대기 고르기 차례·한 회차 하나·쉼·깨우기 계기 넷·`auto`는 확인된 깨우기만), 매직 패킷 바이트, 외부 원천 응답 파서(포인터·숫자 아님·64 KiB) | 이 Mac·svc01 |
| orbivisord(가짜) | `FakeBmc`에 `EnvironmentMetrics`·`PowerControl`, 가짜 `ipmitool dcmi power reading`(`scripts/fakehw/bin`), `[test] hardware_root` 아래 가짜 powercap·`power_meter` hwmon, BMC 요청 수 ≤ 120/시간(전력 더해서), 원천 바뀜 로그 한 번, RRD 칸 더하기·옛 파일 열기, 계량기 에너지 적분(5초 × 1시간 = 기대 Wh ± 0.1 %), `PowerOffSelf` 거절 셋(상태·QEMU·watchdog), `SendWol` 소켓 고정물 | 이 Mac(리눅스 경로는 svc01) |
| Rust API(FakeStorage + `FakeFence`에 `on` 더함) | `GET /energy`(가짜 부하 요약 W), 보고·CSV 두 열·바이트 결정적, 탄소 설정·비밀 가림(보기·watch·이력·선언형 KEEP/MOVED), 가짜 HTTP 원천(실패 → stale → fallback), `CarbonIntensity` 정시 한 번, 대기 Task 흐름(가짜 노드가 `PowerOffSelf`에 답하고 리스를 끊음 → `standby`), 비우기 실패 되돌림, 꺼지지 않음 실패, 깨우기 BMC·WoL(가짜 피어가 받은 패킷 기록)·시간 넘음 → `wake_failed` + 경보, 409 표(`standby_blocked`·`node_is_leader`·`node_online`·섞인 판), 권한(operator 403), 전원 관리기 회차(recommend 게시판·적용 stale·auto Task·감사), 미리 보기 한도, 시뮬레이션 `standby`, 균형 조정기가 대기 노드 때문에 쉬지 않음 | 이 Mac·svc01 일반 시험 |
| `energy-it`(기능 빌드, 한 호스트 데몬 셋 — `migration-it` 틀) | 가짜 Redfish(`scripts/fake-redfish.py`에 `PowerControl`·`EnvironmentMetrics`·`Reset` POST 더함, `--on-power-on CMD`·`--on-power-off CMD` 고리)로 노드 셋째를 대기(`[power] poweroff_cmd` = 데몬 멈춤 + 가짜 BMC `Off`) → 깨우기(Reset `On` → 고리가 데몬 다시 켬) → 온라인·유지보수 끔, 그 사이 VM 하나(TCG)가 옮겨지고 계속 돎, 정족수: 투표 3에서 막힘 확인 후 `voters=5`·노드 다섯(관찰 노드 둘은 VM 없는 데몬)로 통과 | GitHub 탐침 `linux-kvm`(svc01에서도 돎) |
| 웹 vitest | 에너지 화면 타일·표·원천 칩, 전원 관리 탭(추천·적용·미리 보기 단계), 설정 서랍(보내기 꼴·비밀), 노드 대기 대화상자(막힘·경고·옮기기), 깨우기, 노드 전원 절(MAC 고르기·시험), VM 전력 차트 "추정", 사용량 열, 지도 대기 꼬리표, 옛 서버 숨김. 스크린샷 1440·390 × ko/en 넘침 0·axe 0 | 이 Mac |
| 실험실 | §14.1 | svc01·svc02 |

- 탐침은 `linux-kvm`만 바뀐다(`energy-it` 한 줄). `ldap`·`package` 바뀜 없음. 일반 시험은 svc01.

### 14.1 실험실 확인(93-7, **2026-12-14 뒤**)
- 실험실은 aarch64 TCG VM 둘(실제 BMC·RAPL·ACPI 전력계 없음)이고 투표 멤버 둘이다. 그래서: (1) 원천 없음 → `null`·"모름"을 확인, `NodePower.meter`의 `idle_watts`·`max_watts`로 `model` 원천 →
  노드·VM W·차트·한 시간 뒤 계량 `energy_kwh`·노드 에너지, (2) 탄소 — svc01 사이트 정적, svc02 사이트 외부 원천(실험실 안 `fake-carbon` — `scripts/fake-redfish.py`와 같은 표준 라이브러리 HTTP에 `/intensity`)
  → 정시 장부·보고 gCO2·원천 끊김 → stale, (3) 전원 관리 `recommend` → 쉬는 이유·`quorum` 막힘(투표 둘)·미리 보기 막힘 표, 수동 `node standby svc02 --dry-run` 409 이유, (4) 가짜 Redfish를
  svc01에 띄워 svc02 `power-settings test`(전원 상태 읽기). **실제 전원 주기**(OS 끄기·BMC 켜기)는 실험실 VM을 끄면 다시 켤 길(호스트 쪽 손)이 없고 투표 둘이라 정족수도 막으므로 하지 않고 `energy-it`으로 갈음한다.
- 실제 BMC(iDRAC·iLO·XCC·Supermicro)의 `EnvironmentMetrics`·DCMI 값·`ResetType: On`, 실제 WoL은 계획 82와 같이 "손 확인 남음"으로 둔다.

## 15. 위험
| 위험 | 대응 |
|---|---|
| 대기가 정족수를 깨거나 다음 장애에 정족수가 없음 | `quorum` 규칙(끈 뒤에도 하나 더 잃어도 과반), 리더는 끄지 않음, 투표 멤버 아닌 노드 먼저, 시험 표(3·5·7 투표) |
| 대기 뒤 장애에 HA VM을 켤 곳이 없음 | `ha_capacity`(끈 뒤 N+1 `ok` + `ha_reserve`), 장애가 생기면 깨우기 계기 1·2, 깨우기 실패 경보 |
| 깨우기가 안 됨(WoL 꺼짐·BMC 바뀜) → 용량이 돌아오지 않음 | `auto`는 확인된 깨우기 노드만, 깨우기 길 시험, 실패하면 다른 대기 노드, `node_wake_failed` 기본 경보, `min_hosts_on` |
| 켜고 끄기 되풀이(문턱 근처 잡음) | 지속 시간 30분·5분, 낮음·높음 사이 15 %p 이상, 한 회차 하나, 깨우기 뒤 1시간 대기 금지, 하루 횟수 상한 |
| 비우기가 반쯤 되고 멈춤 | 비우기 실패면 되돌림(유지보수 끔·상태 on), 옮긴 VM은 그 자리(지금 비우기와 같음) |
| 노드가 꺼지지 않음(`systemctl poweroff` 멈춤) | 10분 뒤 Task 실패·유지보수 남김, BMC 강제 끄기는 하지 않음(빈 노드라 급하지 않음 — 운영자가 봄) |
| Ceph·SDN 게이트웨이·복제본·백업 저장소 노드를 끔 | §7.1 막힘 코드, 시험 표 |
| 전력 값이 틀림(RAPL은 일부, 모델은 추정) | 원천을 늘 함께 보임, VM 값·장부 칸은 늘 `estimated`, 보고에 원천 열, 안내서에 "청구에 쓸 때는 BMC 원천만 권함" |
| BMC 부하 증가 | 2분 간격, 시간당 120 상한 그대로(전력이 먼저 미뤄짐), `_stats` 요청 수 시험 |
| 외부 탄소 원천 장애·잘못된 값 | 시한·상한·숫자 범위 0~2000 밖은 버림, stale 6시간 → fallback, 출처 표시 |
| 장부 판 2를 옛 노드가 읽음 | 새 칸은 기능 뒤, 판 1 읽기 유지, data-format 번호 +1, 섞인 판 시험 |
| 대기 노드가 있는 채 되돌리기 | 안내서 "되돌리기 전에 지울 것", 옛 판은 대기 노드를 오프라인 유지보수 노드로 볼 뿐(깨지지 않음) |
| 실제 하드웨어 미확인 | 가짜 BMC·`energy-it`, 계획 82와 같은 "손 확인 남음" 표시, 12/14 뒤 실험실은 원천 없음·모델·정족수 막힘만 |

## 16. 범위 밖·후속
- 리더 대기(리더 옮기기 뒤), 대기 노드를 N+1 셈에 "깨울 수 있는 용량"으로 넣기(vSphere HA처럼), 깨우기 시간을 배운 선제 깨우기(예측 — 계획 81 예측과 묶기).
- PDU·UPS(SNMP)·전력 상한(`PowerLimit`)·CPU governor, PUE·내재 탄소, WattTime·탄소 기준 배치, 일정표(야간 대기).
- 대기 중 BMC 대기 전력 학습(지금은 Redfish가 주면 빼고, 아니면 0).

## 17. 주인에게 물을 것 (권고 기본값과 함께)
1. **전력 원천 차례** — BMC Redfish → IPMI DCMI → ACPI 전력계 → RAPL(+`other_watts`) → 관리자 모델, 원천을 늘 함께 보임. 대안: RAPL만(Kepler처럼). 권고: **그대로**(§4.1).
2. **BMC 전력 읽기 간격** — 2분(시간당 요청 120 상한 안, 사이는 계단). 대안: 1분 + 상한 180. 권고: **2분**(§4.1).
3. **VM 몫 공식** — 바쁜 몫 CPU 시간 비례 + 쉬는 몫 할당 메모리 비례, 남는 것은 "호스트"로 남김(VM 합 ≤ 노드). 대안: 노드 W 전체를 CPU 시간으로 나눔(쉬는 VM 0, 빈 시간 몫이 VM에 감). 권고: **그대로**(§5).
4. **계량** — VM Wh를 계량 시간 칸에 넣고 늘 `estimated`, 노드 에너지도 장부에. 대안: 지표만(장부 판 안 바꿈). 권고: **장부에**(§5.1).
5. **탄소 원천** — 기본 값 + 사이트(노드 레이블 `site`)마다 정적 또는 외부 HTTP JSON 하나의 모양(Electricity Maps 등), 시간마다 Raft로 장부에. 대안: 정적만. 권고: **그대로**(§9).
6. **모드** — `off`(기본)·`manual`·`recommend`·`auto`, `off`로 바꿔도 대기 노드는 그대로. 권고: **그대로**(§8.1).
7. **정족수 규칙** — 끈 뒤에도 투표 멤버 하나를 더 잃어도 과반(3 투표면 투표 멤버를 끄지 않음), 리더는 끄지 않음. 대안: 끈 뒤 과반만. 권고: **하나 더 견딤**(§7.1).
8. **HA 규칙** — 끈 뒤 N+1 판정 `ok` + `ha_reserve` 유지, 지금 `ok`가 아니면 대기 없음. 대안: `degraded`까지 허용. 권고: **`ok`만**(§7.1).
9. **끄기·깨우기 방법** — 노드가 스스로 OS 정상 종료(BMC 강제 끄기 없음), 깨우기는 `NodeFence`의 Redfish·IPMI 켜기 → 없으면 WoL(같은 L2의 다른 노드가 보냄). 권고: **그대로**(§6).
10. **자동 대상** — `auto`는 한 번 실제로 깨어난 노드만, 노드마다 하루 대기 2번, 한 회차 하나. 권고: **그대로**(§6.4·§8.2).
11. **막는 노드** — 고정 VM·로컬 디스크 VM·복제본·Ceph 데몬·마지막 SDN 게이트웨이·마지막 API 노드·로컬 백업 저장소. 대안: 고정 VM은 옮김(비우기처럼). 권고: **모두 막음**(§7.1).
12. **권한** — 새 권한 없이 대기·깨우기·설정·적용은 `cluster.admin`, 읽기 `cluster.read`. 대안: 새 권한 `cluster.power`. 권고: **새 권한 없음**(§12).
13. **기능 상수** — `energy-metrics`·`power-management` 둘(읽기와 전원 조작을 따로 켬). 권고: **둘**(§13.1).
14. **실험실** — 12/14 뒤 원천 없음·모델·탄소·계량·정족수 막힘만, 실제 전원 주기는 `energy-it`(가짜 Redfish 고리)로 갈음. 권고: **그대로**(§14.1).

**결정(추천안 채택, 2026-12-07)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 93 단계의 기준). 답이 오면 해당 단계 앞에서 바꾼다.
