# 에너지 — "노드가 몇 W를 쓰는지 알고, 한가할 때 노드를 비워 끄고, 필요하면 다시 깨우며, 그만큼의 kWh와 탄소를 센다" (설계)

상위 설계: 계획 51 노드 전원 끄기 펜싱(`NodeFence` IPMI·Redfish·명령), 계획 53 최적 배치·균형 조정기(`recommend`·`auto`), 계획 60 지표 기록(RRD),
계획 77·81 용량 예측·HA 시뮬레이션·N+1 판정(`POST /simulate`·`GET /ha/readiness`), 계획 79 데이터 형식·섞인 판·기본 안전 규칙, 계획 82 하드웨어 감시
(BMC Redfish/IPMI LAN·in-band IPMI·hwmon), 계획 86 오버커밋(할당 가능 = 물리 × 배율), 계획 87 사용량 계량(곁 장부 `UsageSlot`), 계획 92 SDN 자동 관리자(리더 관리자 틀).
하위 프로젝트 11 노드 유지보수·비우기(`node-drain`), 호스트 종료 정책(`shutdown.rs`).

주인의 방향(남은 작업 문서 "다음 로드맵" — K8s → flow→SG → fleet → SAN 개선 → SDN 내장화 → **energy**, 계획 93): 한 계획으로 (1) 전력 지표 — BMC가 있으면 Redfish/IPMI DCMI 전력
읽기(계획 82가 BMC 읽기를 이미 함), 없으면 RAPL(`/sys/class/powercap`) 추정, VM 몫은 CPU 시간으로 추정, 기록은 지금 지표 RRD에, kWh 합. (2) DPM 같은 전원 관리 —
클러스터가 한가하면 노드를 비워(라이브 마이그레이션 — 노드 비우기·유지보수와 배치·HA 대비·용량 예측 재사용) 끄고, 부하나 HA 필요가 오르면 Wake-on-LAN이나 BMC로 깨움.
엄격한 안전(정족수·HA N+1·위트니스를 깨지 않음, 옮길 수 없는 로컬 VM이 있는 노드는 건드리지 않음, 수동·자동 모드, 먼저 미리 보기). (3) 탄소 — 전력망 탄소 강도(gCO2/kWh,
고정값 + 선택 일정)와 탄소 합. (4) 웹(대시보드 카드·노드 전력·DPM 설정과 미리 보기)·CLI·API. (5) 값싸면 계량(계획 87)에 걸기.
주인은 물음 없이 권고안으로 끝까지 나아가길 바란다 — 결정은 이 문서에 적고 물음은 §20에 둔다.

목표: (1) 노드마다 **지금 전력(W)과 그 원천**(BMC·IPMI·hwmon 전력계·RAPL·모델)을 5초 표본에 싣고, 노드 전력을 RRD에 남겨 **기간 kWh**를 센다. (2) VM마다 **추정 전력 몫**을
보이고(동적 몫은 CPU 시간, 유휴 몫은 할당 메모리), 계량 장부에 VM의 kWh·탄소를 쌓는다. (3) 설정한 **탄소 강도**(고정·주간 일정)로 노드·클러스터·VM의 탄소(gCO2e)를 센다.
(4) **DPM**: 리더의 전원 관리자가 한가한 클러스터에서 안전 규칙을 모두 지키는 노드 하나를 골라 비우고(지금 `node-drain`) OS로 끄고(대기), 부하·HA 대비·자리 모자람·노드 장애에
깨운다(WoL·BMC·명령). `off`·`recommend`(추천과 미리 보기만)·`auto` 모드, 노드마다 **깨우기 시험**을 지난 뒤에만 자동으로 끈다. (5) 웹·CLI·API·경보·Prometheus.

## 1. 지금 있는 것(조사 2026-12-07, main `eb3b43dc`)

### 1.1 BMC·하드웨어 읽기(계획 82)
- 노드가 **자기 BMC를 관리망으로** 읽는다(`orbivisord/src/hardware/bmc.rs:1-7`): Redfish 롤업 60초(`ROLLUP_EVERY` `:25`), 상세(전원 공급 장치·팬·온도·저장 장치) 10분
  (`DETAIL_EVERY` `:26`), 이벤트 기록 5분, 실패하면 1분 → 10분 물러서기, 세 번 이어 실패하면 닿지 않음. 한 BMC에 동시에 요청 하나(`bmc_lock`).
  이 노드의 HA 리스가 오래됐으면 BMC를 읽지 않는다(이웃이 펜싱으로 BMC를 쓸 수 있으므로 — `hardware/mod.rs:13-14`).
- Redfish(`hardware/redfish.rs`): 시간당 요청 상한 **120**(`REQUESTS_PER_HOUR` `:15` — 롤업 60번 + 상세·기록), 옛 `Chassis/{id}/Power`·`Thermal`과 새
  `PowerSubsystem`·`ThermalSubsystem`을 둘 다 앎(`:64-66`, `detail` `:440`). 전원 공급 장치의 `PowerInputWatts`를 값으로 읽어 두기는 한다(`psu` `:193-205`) —
  **시스템 전체 전력(`PowerControl[].PowerConsumedWatts`·`EnvironmentMetrics.PowerWatts`)은 읽지 않는다.** 롤업에 `PowerState`(`:418`).
- IPMI(`hardware/ipmi.rs`): `ipmitool sdr elist`의 값 열을 단위째 읽음 — `140 Watts`는 `Unit::Watts`·`ComponentKind::Other`(`value_of` `:87-95`, 시험 고정물 `Pwr Consumption`
  `:232`). **DCMI(`ipmitool dcmi power reading`)는 부르지 않는다.** in-band(`/dev/ipmi0`, 자격 없음)와 LAN(82-5) 출력이 같다.
- 값(온도·RPM·W)은 **Raft에 두지 않고** 노드 메모리 캐시에만, 다른 노드는 RPC `ReadHardware`로 읽는다(`orbivisor-types/src/hardware.rs:1-3`). 예외 하나: CPU·보드
  최고 온도는 측정기가 5초 표본 `NodeSample.temp_max_c`로 싣는다(실시간만, RRD 아님 — `orbivisor-types/src/metrics.rs:34-38`, `hardware/mod.rs:5-6`). **같은 길로 전력을 실을 수 있다.**
- 설정: 노드마다 `NodeHardware`(id = 노드 id, `orbivisor-types/src/node_hardware.rs:22` `NodeHardwareSpec{bmc, inband_ipmi, smart, ignore}` — `deny_unknown_fields`),
  BMC는 `Redfish`·`Ipmi`·`FromFence`(펜싱 설정의 첫 방법을 읽기에 씀 `:66-94`). 비밀번호는 Raft에만, API는 `has_password`.
- 펜싱 실행기(`orbivisor-api/src/power_fence.rs`): 트레이트 `PowerFence{off, status}`(`:38-41`) — **켜기가 없다.** Redfish `ComputerSystem.Reset{"ResetType":"ForceOff"}`(`:277-289`),
  IPMI `ipmitool … chassis power off|status`(비밀번호는 `IPMI_PASSWORD` 환경 변수 — `ipmi_args` `:351`), 명령 방법 `CommandFence{off, status}`(`orbivisor-types/src/fence.rs`).
  시험은 가짜 `ipmitool` 셸 스크립트와 프로세스 안 가짜 Redfish 서버(axum, 127.0.0.1)로 돈다(`orbivisor-api/tests/power_fence.rs:1-2`).
- 오프라인 노드의 전원 읽기(`orbivisor-api/src/alerts/power.rs:1-7`): 리더가 리스를 잃은 노드의 BMC로 **전원만** 읽어 `node_offline` 알림 덧말과 조건 `node_power_off`에 씀 —
  **유지보수 노드는 읽지 않는다**(`:160-164`).
- RAPL·`/sys/class/powercap`·hwmon `power*_input`을 읽는 곳은 없다(저장소 전체 grep 0).

### 1.2 지표 표본과 기록(계획 60·81)
- 측정기(`orbivisord/src/metrics/sampler.rs`)가 5초마다 노드·VM을 재 메모리에 1시간(`store.rs`), 분마다 RRD로(`history.rs:1-7`). RRD는 시리즈마다 고정 크기 파일에
  네 층(Raw5s 1시간·Min1 1일·Min30 1주·Hour6 1년), 칸은 AVG·MAX·MIN(`rrd.rs:1-12`, 안내 `docs/architecture.md` §12.2). 한 파일 칸 상한 64(`MAX_FIELDS`).
- 칸 목록은 고정이다: `NODE_FIELDS` 9(`metrics.rs:330`), `VM_FIELDS` 8(`:343`). 계획 81은 새 칸(할당·프로비전)을 **기존 파일에 넣지 않고 `metrics/alloc/` 아래 따로 둔 파일**에
  넣었다 — 앞 판이 모르는 칸 id가 든 파일을 깨진 것으로 보지 않게(`ALLOC_FIELDS` `:353-356`, `history.rs:5-6`·`:89`·`:119`, data-format 주석 "할당·프로비전 칸(id 15~17)은
  앞 판이 보지 않는 따로 둔 파일"). VM 기록을 새 주인 노드로 밀 때 `alloc/vm`은 그 기능을 아는 노드에만 민다(`history.rs:2508-2511`).
- 기록 조회 `HistoryScope{Node, Vm, Pool, Digest, Demand}`(`metrics.rs:604-616`) — `Demand`(계획 81)는 기능을 알리는 노드에만 묻는다. 클러스터 모으기 `GET /metrics/cluster`는
  위트니스 뺀 노드에 묻고 10초 캐시(`orbivisor-api/src/metrics_history.rs:1-10`).
- Prometheus(`orbivisor-api/src/prometheus.rs`): `orbivisor_node_*`·`orbivisor_vm_*`·`orbivisor_pool_*` — 전력 없음.

### 1.3 유지보수·비우기·종료
- `POST /nodes/{key}/drain` → `start_drain`(`orbivisor-api/src/drain.rs:40`)이 `spec.maintenance = true`를 쓰고 그 노드에 `node-drain` Task. Task(`tasks/drain.rs:1-5`)는 이름 순으로
  하나씩 라이브 마이그레이션, hard affinity 묶음은 함께, 옮기지 못한 VM은 건너뛰고 끝에 까닭과 함께 실패. 대상 고르기 `pick_target`(`:454`). 유지보수 노드는 배치·HA 대상에서 빠짐.
- `NodeSpec`은 `deny_unknown_fields`(`orbivisor-types/src/node.rs:19`) — 새 칸을 넣으면 옛 노드가 노드를 풀지 못한다. 그래서 펜싱(`NodeFence`)·하드웨어(`NodeHardware`)가
  **노드마다 따로 둔 종류**다(`fence.rs:1-3`, `node_hardware.rs:1-4`). 이 계획도 같은 길(§8.1).
- 호스트 종료 정책(`orbivisord/src/shutdown.rs`, `ShutdownPolicy{conditional, freeze, failover, migrate}` `settings.rs:297`): 호스트가 꺼질 때 노드가 `NodeStatus.shutdown{action, maintenance, at}`
  (`node.rs:261`)을 남기고 다시 등록할 때 지운다. 끄기 + `conditional`은 `failover`. 비운 노드에서는 할 일이 없다.
- 경보 `node_offline`·오프라인 전원 읽기·노드 지표 경보는 **유지보수 노드를 뺀다**(`alerts/engine.rs:1622`, `alerts/power.rs:160-164`, `alerts/trees.rs:285`). HA 복구의 전원 끄기
  펜싱은 HA VM이 있는 노드만(`ha.rs` 머리 주석). → 비우고 유지보수로 둔 채 끈 노드는 지금도 "시끄럽지 않게 꺼진 노드"다.

### 1.4 배치·HA 대비·시뮬레이션·오버커밋
- 균형 조정기(`orbivisor-api/src/balancer.rs:1-4`): 리더가 부하 불균형을 재고 `recommend`면 게시판(`PlacementBoard`)에 추천, `auto`면 마이그레이션 Task + 감사 `placement.move`.
  설정 `PlacementSettings{policy: balance|pack, mode: off|recommend|auto, threshold}`(`settings.rs`). 추천 적용 `POST /placement/recommendations/{id}/apply`(`placement_api.rs:71`). → **DPM 모드의 선례.**
- HA N+1(`orbivisor-types/src/simulate.rs`): `ReadinessLevel{ok, degraded, insufficient}`(`:118`), `HaReadiness{level, spare_mib, worst, reserve, nodes}`(`:179`),
  `ReserveCheck`는 "HA 가능·온라인·유지보수 아님·종료 표시 없는 노드"의 메모리로 셈(`:130`). 계산은 실제 복구와 **같은 함수**(`orbivisor-api/src/simulate.rs:1-4`).
- `POST /simulate`(`simulate_api.rs:265`)의 단계 `SimStep{add_nodes, add_vms, drain, fail}`(`simulate.rs:241`) — `drain`은 비우기 Task의 차례·대상 고르기(`simulate_api.rs:767`)로
  `SimDrainResult{moved, blocked}`를, `readiness: true`면 끝 상태의 N+1을 다시 잰다. **"이 노드를 비우면 어디로 가고, 못 가는 VM은 무엇이며, 그 뒤 N+1인가"가 이미 한 함수다.**
- 오버커밋(계획 86): 할당 가능 = 물리 × 배율, 모든 "들어가나"가 한 셈(`scheduler.rs:669` `Admission{Normal, Failover, Unlimited}`), HA 복구만 비상 천장(`Admission::Failover`, `overcommit.rs:217`).
- 용량 예측(계획 81, `forecast.rs`): Hour6 칸의 직선 예측·80 % 구간 — 시간대(하루 안) 모양은 보지 않는다.

### 1.5 리더 루프·투표 멤버
- 리더 일은 모든 비위트니스 노드에서 띄운 루프가 "내가 리더인가"를 보고 한다(`docs/architecture.md` §4 표, `orbivisord/src/member.rs:1275-1306`). 진행이 Raft에 있으면 새 리더가 잇는다.
  계획 92 `SdnAutoKeeper`가 같은 틀의 가장 새 선례(순수 `auto::plan` → 행동 → status를 바뀔 때만 씀, `tick_once` 시험용 공개).
- `VoterKeeper`(`orbivisor-cluster/src/voters.rs:1-20`): 투표 멤버를 설정 `voters`(3·5·7)로 맞추고, 대기 learner `STANDBY_LEARNERS = 2`(`:50`)를 두며, 죽은 투표 멤버를 바꾼다.
  바꾸기 전후 모두 살아 있는 투표 멤버가 과반일 때만. → **투표 멤버를 끄면 키퍼가 그것을 "죽은 투표 멤버"로 보고 바꾼다** — DPM이 투표 멤버를 끄지 않는 까닭(§10).

### 1.6 계량(계획 87)
- 노드의 계량 수집기(`orbivisord/src/metering/collector.rs`)가 VM·시간·노드·QEMU 인스턴스마다 `UsageSlot{cpu_ns, disk_*, net_*, measured_ms, quality}`(`orbivisor-types/src/metering.rs:563`)를
  `Command::Meter`로 곁 장부(`metering.redb`)에 쌓는다. JSON 인코딩이고 `UsageSlot`은 모르는 칸을 버린다(`deny_unknown_fields` 아님) — 새 칸은 기능 게이트로 쓰면 된다.
- 내보내기(`orbivisor-api/src/usage/export.rs:1-3`)는 **열 이름·차례 고정, 같은 질의면 바이트까지 같다** — 열을 늘리면 기존 내보내기가 바뀐다(§12.3).
- 시간대는 `jiff` IANA 시간대(`metering.rs:905` `zone` — 빈 값·`UTC`는 UTC).

### 1.7 경보·기능·데이터 형식
- 경보 조건(`orbivisor-types/src/alert.rs:700-760`)에 `node_power_off`·`hw_*`·`ha_capacity_insufficient`·`capacity_runway` 등. 기본 안전 규칙은 리더가 모든 노드가 기능을 알 때 한 번 깐다
  (`status.alerts.defaults`).
- `FEATURES`(`orbivisor-types/src/node.rs:466`, 끝은 `LVM_SHARED_IDENTITY`). 새 칸·종류·조건은 기능 상수 뒤에서만 쓰고, `data-format.txt`에 지문 한 줄 + 판단 주석(지금 번호 1).
- `SettingsSpec`도 `deny_unknown_fields`(`settings.rs:24`) — 새 설정 칸(`overcommit`·`metering`처럼)은 없으면 쓰지 않고 기능이 모두 있을 때만 받는다.
- Task 기록 선례: `NodePowerOff{method, reason}`(끝난 상태로 만드는 기록 Task, `task.rs:176`), `NodeDrain`(`:172`).

### 1.8 시험·실험실
- 여러 데몬 실제 시험: `orbivisord/tests/ha.rs`(`ha-it` — 한 호스트의 opld 둘 + 위트니스, `[ha] fencing = "process"`, 명령 펜싱, `[test] host_shutdown`으로 호스트 끄기 흉내,
  이 Mac TCG에서도 돔), `cluster.rs`(opld 셋, QEMU 없음). 가짜 Redfish·가짜 `ipmitool`(위 §1.1). GitHub 탐침 `linux-kvm`은 `.github/workflows/ci.yml:495`의 `FEATURES` 목록으로 돈다.
- 실험실: svc01·svc02(Rocky 10 aarch64 UTM VM, TCG) — **BMC 없음, RAPL 없음(ARM), WoL로 깨울 수 없음(UTM VM), 두 노드 모두 투표 멤버.** `test-vm`·`sus78`·`s78-*`·`lk78`은
  2026-12-14까지 건드리지 않는다.

## 2. 조사 — 다른 곳은 어떻게 하나 (2026-12-07, 93-6 앞에서 문서로 다시 확인)

다시 확인(2026-12-07): vSphere DPM `DemandCapacityRatioTarget` 63 %·`DemandCapacityRatioToleranceHost` 18 %(→ 45~81 %),
켜기 판단 5분(`VmDemandHistorySecsHostOn` 300 s) — Broadcom KB 310527·2007560. 끄기 판단 40분(`VmDemandHistorySecsHostOff` 2400 s)은
널리 쓰이는 기본값이나 이번 검색에서 원문을 찾지 못함(설정 `off_window_mins`로 바꿀 수 있어 그대로 둠).
oVirt `power_saving` 정책의 `EnableAutomaticHostPowerManagement`·`HostsInReserve`(빈 호스트 예비 수, 모자라면 켬). OpenStack Watcher
`saving_energy`는 Ironic으로 끄고 켜며 `min_free_hosts_num`(기본 1)·`free_used_percent`(기본 10)로 빈 노드 예비를 둔다.
아래 표·§9 기본값은 그대로 맞다 — 바꿀 것 없음.

| | vSphere DPM | oVirt | OpenStack Watcher | Kepler·Scaphandre | Proxmox VE·XCP-ng | Orbivisor 계획 93 |
|---|---|---|---|---|---|---|
| 전력 읽기 | 호스트 전력 차트(IPMI·CIM) | 호스트 전력 관리 = 펜싱 에이전트(전원만) | Ceilometer 전력 지표(IPMI) | RAPL·hwmon·모델로 프로세스·파드 몫 | 없음(노드 exporter 몫) | **BMC → IPMI DCMI → hwmon 전력계 → RAPL → 모델**(§4) |
| VM 몫 | 없음(호스트만) | 없음 | 없음 | 동적 = CPU 시간 비, 유휴 = 나눔/안 나눔 선택 | 없음 | **동적 = CPU 시간, 유휴 = 할당 메모리, 나머지 "호스트"**(§6) |
| 끄기 결정 | 목표 사용률 63 % ± 18(45~81), 끄기는 40분 창, 켜기는 5분 창, HA 허용 장애·최소 켜진 호스트 | 클러스터 정책 `power_saving` + 예비 호스트 수(`HostsInReserve`), 자동 전원 관리 켜기 | 전략 `saving_energy`(빈 노드를 Ironic으로 끄기) + 통합 전략 | — | 없음 | **45/81 %·40분/5분 창 + 시간대 내다보기 + N+1 시뮬레이션**(§9) |
| 깨우기 | IPMI·iLO·WoL, 처음 쓰기 전 "대기로 들어가기" 시험 | 펜싱 에이전트 on | Ironic power on | — | 없음 | **WoL·BMC·명령, 깨우기 시험을 지난 노드만 자동**(§11) |
| 탄소 | 없음(외부 도구) | 없음 | 없음 | Kepler는 W만, 탄소는 바깥 | 없음 | **고정 강도 + 주간 일정, 잰 때의 강도로 셈**(§7) |

공통으로 배울 것: (1) 끄기는 느리게(긴 창), 켜기는 빠르게(짧은 창) — 비대칭 히스테리시스. (2) 깨우기 방법을 **먼저 시험**하고서야 자동으로 끈다(vSphere). (3) VM 몫 추정은 정답이 없어
공식을 드러내고(Kepler·Scaphandre), 나머지를 "호스트" 몫으로 남겨 합이 맞는다.

## 3. 목표·목표 아님

### 3.1 목표
1. **노드 전력**: 원천 다섯(§4)을 차례로, 5초 표본 `NodeSample.power_w`·`power_source`, 노드 상태에 원천·능력 요약(바뀔 때만), Prometheus `orbivisor_node_power_watts`.
2. **기록·kWh**: 노드 전력·탄소율을 `metrics/power/node.rrd`(따로 둔 파일)에, 기간 kWh·탄소를 AVG 적분으로, 빈 칸(대기·꺼짐·읽기 실패)은 `coverage`로 드러냄.
3. **VM 몫**: 5초 표본 `VmSample.power_w`(추정), 계량 장부 `UsageSlot.energy_mwh`·`co2_mg`(§12), VM 모니터·사용량 화면.
4. **탄소**: 설정 `energy.carbon{intensity, schedule?, timezone?, pue?}`, 잰 때의 강도로 탄소율을 기록, 노드·클러스터·VM 합.
5. **DPM**: 리더 `PowerManager`, 노드마다 `NodePower`(깨우기 방법·DPM 넣기/빼기·상태 단계), `off|recommend|auto`, 순수 판단 `dpm::plan`, 안전 규칙(§10) 전부를 끄기마다 다시 확인,
   깨우기 시험, 수동 `standby`·`wake`, 미리 보기(`dry_run`), 경보 `node_wake_failed`.
6. 표면: API·OpenAPI·CLI·웹(대시보드 카드·노드 전력·설정·미리 보기·대기 노드 표시)·기능 상수 셋·시험(가짜 BMC·가짜 WoL·여러 데몬 `dpm-it`).

### 3.2 목표 아님
- 노드 안 전력 상한(Redfish `PowerLimit`·RAPL 제한·CPU 주파수 정책)·C-state 조정 — 후속(§19).
- 바깥 탄소 강도 API(ElectricityMaps·WattTime) 연동 — 후속. 지금은 고정값 + 일정.
- 저장 장치·스위치·냉각(PUE) 전력 — 노드 밖. PUE 곱은 설정 하나로만(§7.3).
- DPM이 스토리지 마이그레이션(노드 로컬 디스크 복사)으로 노드를 비우기 — 하지 않는다(§10 규칙 9).
- 위트니스·투표 멤버·리더·SDN 중앙·Ceph 데몬 노드를 끄기(§10).
- BMC 강제 끄기(`ForceOff`)로 대기에 들어가기 — 대기는 늘 OS 정상 종료(§11.1).

## 4. 전력 읽기 — 원천과 차례 (결정 1)

### 4.1 원천
| 원천(`PowerSource`) | 무엇을 | 어디서 | 간격 | 품질 |
|---|---|---|---|---|
| `bmc_redfish` | 시스템 입력 전력 | `Chassis/{id}/EnvironmentMetrics` `PowerWatts.Reading` → 없으면 옛 `Chassis/{id}/Power` `PowerControl[0].PowerConsumedWatts` → 없으면 전원 공급 장치 `PowerInputWatts` 합 | 60초 | 측정(벽 전력) |
| `bmc_ipmi` | 〃 | LAN `ipmitool … dcmi power reading`(`Instantaneous power reading: N Watts`) → 없으면 `sdr elist`의 W 센서(`Pwr Consumption`·`Total_Power`·`PS* Input Power` 합) | 60초 | 측정 |
| `ipmi_inband` | 〃 | `/dev/ipmi0`로 같은 두 명령(자격 없음) | 30초 | 측정 |
| `hwmon_meter` | 시스템 전력계 | `/sys/class/hwmon/*/name == power_meter`(ACPI `acpi_power_meter`)의 `power1_average`(µW) — 여러 ARM·x86 서버가 벽 전력을 냄 | 5초 | 측정 |
| `rapl` | CPU 패키지 + DRAM만 | `/sys/class/powercap/intel-rapl:*`(AMD도 같은 이름)의 `energy_uj` 차이(감김 `max_energy_range_uj`), 하위 영역(`:N:M`)은 패키지와 겹쳐 빼고 `dram`만 더함 | 5초 | **부분**(+ 설정 `rapl_overhead_w`) |
| `model` | 추정 | `idle_w + (max_w − idle_w) × CPU 사용률` — 설정이 있을 때만 | 5초 | **추정** |

- **차례**: 위에서 아래로, 첫 번째로 값을 내는 것(설정·장치가 있고 마지막 읽기가 원천 간격의 3배 안). 원천이 바뀌면(BMC가 끊겨 RAPL로) 표본의 `power_source`가 바뀌고 노드 상태의
  요약이 바뀐다(바뀔 때만 씀). 같은 시점에 둘 이상 기록하지 않는다 — 다만 RAPL은 늘 싸게 읽으므로 BMC가 있어도 노드 실시간 화면의 "CPU 몫" 참고로 함께 둔다(기록은 하지 않음).
- RAPL은 벽 전력이 아니다(팬·디스크·NIC·전원 손실 없음). 표본에 `estimated: true`, 화면 꼬리표 "CPU+메모리만(RAPL)". 설정 `rapl_overhead_w`(노드 고정 덧셈, 기본 0)를 두면 그 합을 쓴다.
  RAPL 카운터는 Platypus(CVE-2020-8694) 뒤 root만 읽는다 — orbivisord는 root라 된다. 가상 머신(실험실·CI 러너) 안에는 대개 없다.
- **간격 결정**: BMC 원천은 60초 값이 5초 표본에 그대로 실린다(`power_age_s`로 나이). Redfish 시간당 예산 **120 → 180**(전력 60번 더) — 상세는 전력 덕에 더 늘지 않는다
  (옛 스키마면 전력과 PSU가 같은 `Power` 자원이라 전력 읽기가 PSU 값도 새로 고침). 주인 물음 2.
- 읽기 실패는 하드웨어 원천 상태처럼 같은 까닭을 되풀이 기록하지 않는다. BMC를 읽지 않는 규칙(리스가 오래됨 — §1.1)은 그대로.

### 4.2 설정 자리
- `NodeHardwareSpec`에 선택 칸 `power: Option<PowerMeterConfig>`(계획 82 종류 — "이 노드를 어떻게 읽나"와 같은 곳):
  `{ source: auto|bmc|ipmi_inband|hwmon|rapl|model|none, idle_w?, max_w?, rapl_overhead_w? }` — `auto`(기본)는 §4.1 차례, 나머지는 그 원천만. `idle_w`·`max_w`는 `model`의 몫이자
  §6의 유휴 전력 덮어쓰기. 검사: W는 1~20,000, `idle_w < max_w`. 없으면 직렬화하지 않아 옛 바이트 그대로(기능 `power-metrics` 전에는 409 `cluster_upgrading`).
- BMC는 계획 82의 `bmc`(또는 `from_fence`)를 그대로 쓴다 — 전력을 위해 BMC를 따로 적지 않는다.

### 4.3 모양
```jsonc
// NodeSample(5초, 실시간만이 아니라 RRD에도 — §5)
"power_w": 238.0, "power_source": "bmc_redfish", "power_age_s": 41, "power_estimated": false
// VmSample(5초, 실시간만)
"power_w": 31.4            // 추정(§6)
// NodeStatus.power(바뀔 때만 노드가 씀 — 값은 없음)
"power": { "source": "bmc_redfish", "sources": ["bmc_redfish", "rapl"], "idle_w": 142.0, "idle_learned": true,
           "wol": [{ "iface": "eno1", "mac": "3c:ec:ef:…", "supported": true, "enabled": "g" }] }
```
- `NodeStatus.power.idle_w`: 유휴 전력(§6.2) — 노드가 하루 한 번 다시 셈(바뀔 때만 씀).
- `wol`: `ethtool <if>`의 `Supports Wake-on`·`Wake-on`(물리 이더넷만, 본딩은 포트마다) — DPM의 WoL 후보(§11.2). `ethtool`이 없으면 빈 목록.

## 5. 기록과 kWh (결정 2)

### 5.1 RRD — 따로 둔 파일
- `{data_dir}/metrics/power/node.rrd`, 칸 `POWER_FIELDS = [PowerW, Co2Rate]`(새 `MetricField` 둘 — `power_w`(W), `co2_rate`(g/h)). 계획 81 `alloc/`과 같은 까닭으로 **기존 `node.rrd`에 넣지 않는다**
  (앞 판이 모르는 칸 id가 든 파일을 깨진 것으로 봄). 크기는 칸 둘이라 약 90 KiB.
- `Co2Rate` = `power_w × 그 순간의 탄소 강도 ÷ 1000`(g/h) — **잰 때의 강도로 기록**(§7.2). 강도 설정이 없으면 NaN(모름).
- VM 전력 몫은 RRD에 두지 않는다(VM마다 파일이 늘고 옮길 때 밀어 넘겨야 함) — VM의 기간 합은 계량 장부가 맡는다(§12). 계량이 꺼져 있으면 VM은 실시간 몫만.
- 조회: `HistoryScope::Power`(새 — 기능 `power-metrics`를 알리는 노드에만 묻는다. 옛 노드는 `unsupported`).

### 5.2 kWh 셈(순수 함수 `energy::integrate`)
- 기간 `[from, until)`을 덮는 가장 촘촘한 층(지난 1시간 Raw5s, 1일 Min1, 1주 Min30, 그 밖 Hour6)의 칸마다 `AVG × 칸 길이`를 더함 — kWh = Σ W·s ÷ 3.6e6. 탄소도 같은 꼴(g = Σ g/h × h).
- **빈 칸**(NaN)은 더하지 않고 `coverage = 값 있는 칸 시간 ÷ 기간`을 함께 돌려줌. 노드가 대기(§8)였던 시간은 `NodePower.status`의 대기 구간 기록(최근 50개)과 겹쳐 `standby_s`로 따로 셈 —
  대기 중 전력은 재지 못하므로(노드 수집기가 꺼짐) `standby_w`(설정, 기본 **0** — BMC 대기 전력 수 W는 모름으로 둠)를 곱해 `standby_kwh`로 따로 보임(합에 넣을지는 질의 칸).
- 응답에 `estimated`(원천이 RAPL·모델이었던 칸이 섞임 — 원천은 칸에 없으므로 노드 상태의 원천 바뀜 기록으로 근사; 정확한 칸별 원천은 후속)·`approx`(Hour6 층을 씀).
- 클러스터 합: 노드마다 묻고(fan-out, 지금 `gather`) 더함. 응답에 노드별 줄.

### 5.3 왜 RRD 적분인가(대안 거절)
- (a) 노드가 누적 에너지 카운터(J)를 파일에 따로 둠 — 정확하지만 노드를 지우면 사라지고, 기간 질의마다 시작·끝 값을 찾을 자리가 또 필요(결국 시계열). 거절.
- (b) Raft에 시간별 노드 에너지 — Raft 쓰기가 노드 × 시간마다. 계량 장부(곁 장부)를 노드 단위로 넓히는 것은 후속 후보(§19).
- (c) **RRD AVG 적분**: 이미 1년 남고, 끊겨도 마지막 1분만 잃는다. 오차는 층의 평균 오차뿐(AVG는 칸 안 점의 산술 평균이므로 적분이 정확 — 빈 점만 문제이고 그것을 `coverage`로 보임). **채택.**

## 6. VM 전력 몫 (결정 3)

### 6.1 공식(5초마다, 노드 측정기)
```
P      = 노드 전력(§4)          P_idle = 유휴 전력(§6.2, P보다 크면 P)
P_dyn  = max(0, P − P_idle)
cpu_v  = VM v의 CPU 시간(직전 표본과의 차)      cpu_all = 노드 전체 바쁜 CPU 시간(같은 간격, /proc/stat)
mem_v  = VM v의 할당 메모리(MiB, 핫플러그 포함 — hotplug::allocated_memory_mib)     M = 노드 memory_mib
P_v    = P_dyn × cpu_v / cpu_all  +  P_idle × mem_v / M
P_host = P − Σ P_v           // "호스트·남는 자리" 몫, 0 이상
```
- 동적 몫은 **CPU 시간 비**(주인 요구, Kepler·Scaphandre와 같음). 디스크·망 I/O의 전력은 CPU 시간에 묻어 감(따로 셈하지 않음 — 정확도 대비 값어치 없음).
- 유휴 몫은 **할당 메모리 비** — 노드를 켜 두는 까닭은 대개 메모리 자리이고(DPM도 메모리가 묶음), 놀고 있는 큰 VM도 노드를 켜 두게 하므로 몫을 진다. 할당되지 않은 자리의 유휴는
  `P_host`로 남는다(합이 맞고, "빈 자리의 값"이 보임). 대안(유휴를 vCPU 비로 / 나누지 않음)은 주인 물음 3.
- `cpu_all`이 0이거나 표본이 없으면 동적 몫 0. VM이 이 간격에 막 켜졌으면(기준 없음) 그 VM 몫 없음(지금 측정기 규칙과 같음).

### 6.2 유휴 전력
- 설정 `idle_w`가 있으면 그것. 없으면 **배움**: 노드가 하루 한 번 자기 `power/node.rrd`의 Min30 칸(1주) MIN 값의 **5번째 백분위**(측정 원천 칸만 — RAPL·모델 원천이면 배우지 않고 `model`의
  `idle_w` 또는 0). 칸이 48개(하루치)보다 적으면 아직 모름 → 유휴 몫 0(전부 동적으로 나눔)이고 `idle_learned: false`.
- 하한·상한: `0 ≤ idle_w ≤ P의 Min30 AVG 중앙값`(이상값 막기). 바뀌면 노드 상태 `power.idle_w`(바뀔 때만, 5 % 넘게 바뀔 때만).

## 7. 탄소 (결정 4)

### 7.1 설정(`SettingsSpec.energy.carbon`)
```jsonc
"energy": {
  "carbon": {
    "intensity_g_per_kwh": 424,          // 0~2000, 기본 강도
    "timezone": "Asia/Seoul",            // 일정의 시간대(IANA, 없으면 UTC)
    "schedule": [                        // 선택: 주간 일정(겹치면 뒤가 이김), 최대 64줄
      { "days": ["mon","tue","wed","thu","fri"], "from": "09:00", "until": "18:00", "intensity_g_per_kwh": 480 },
      { "days": ["sat","sun"], "from": "00:00", "until": "24:00", "intensity_g_per_kwh": 390 }
    ],
    "pue": 1.0                           // 선택: 1.0~3.0, 노드 전력에 곱해 시설 몫을 더함(탄소와 kWh 둘 다 — 화면에 "PUE 1.4 반영")
  },
  "dpm": { … }                           // §9.4
}
```
- 순수 함수 `carbon::intensity_at(settings, unix_ms) -> Option<f32>`(시간대 바뀜·일광 절약 포함 — 계량이 이미 쓰는 `jiff`의 IANA 시간대, `orbivisor-types/src/metering.rs:905` `zone`과 같은 규칙: 빈 값·`UTC`는 UTC).
- 기본값 없음 — 설정이 없으면 탄소는 "모름"(화면은 설정 안내). 나라별 기본 강도 표는 두지 않는다(해마다 바뀌고 출처 책임).

### 7.2 잰 때의 강도로 기록
- 노드 측정기가 표본마다 `co2_rate`를 셈해 RRD에 넣는다(§5.1) — 설정을 바꿔도 **지난 기록은 바뀌지 않는다**(그때의 강도가 맞는 값이므로). 화면에 "강도 바꿈은 앞으로의 기록부터".
- 지난 기간을 새 강도로 다시 보고 싶으면 API 질의 칸 `recompute=current`(kWh × 지금 설정의 일정 — Hour6 층이면 6시간 칸 가운데 시각의 강도로 근사, `approx`). 주인 물음 4.
- VM: 계량 수집기가 시간 칸마다 `co2_mg`를 같은 강도로 쌓음(§12).

### 7.3 PUE
- `pue`가 있으면 kWh·탄소 응답과 대시보드 숫자에 곱한다(기록에는 곱하지 않음 — 질의 때 곱해 바꾸기 쉽게). 응답에 `pue` 값을 함께.

## 8. DPM — 구조와 상태 (결정 5)

### 8.1 `NodePower` 종류(노드마다 하나, id·이름 = 노드)
```jsonc
// spec — 관리자가 씀
{ "wake": [                                    // 1~3, 앞에서부터
    { "kind": "wol", "mac": "3c:ec:ef:12:34:56", "iface": "eno1" },     // iface는 대기에 들어갈 때 WoL을 켤 이 노드의 포트, 선택(없으면 MAC으로 찾음)
    { "kind": "bmc" },                         // NodeHardware.bmc(또는 펜싱 첫 방법)로 power on
    { "kind": "command", "on": "/usr/local/bin/pdu-on node3", "status": "…" }  // 리더 노드에서 /bin/sh -c (펜싱 명령 방법과 같은 환경 변수)
  ],
  "dpm": "auto",                               // auto(기본 — 조건이 맞으면 후보) | exclude(절대 끄지 않음)
  "standby_w": 6.0                             // 선택: 대기 중 전력(§5.2), 0~200
}
// status — 리더(전원 관리자)만 씀
{ "phase": "standby",                          // active | evacuating | powering_off | standby | waking | wake_failed
  "since": 1796000000, "by": "dpm|manual", "task": "<uuid>", "maintenance_by_power": true,
  "wake_verified": { "method": "wol", "at": 1795990000, "secs": 142 },   // 깨우기 시험을 지난 기록(§11.4)
  "cycles": [ { "off_at": …, "on_at": …, "method": "wol", "saved_wh": 1840 } ],  // 최근 50개
  "last_error": "…" }
```
- `NodeSpec`을 넓히지 않는 까닭: §1.3(`deny_unknown_fields`). 종류 `NodePower`는 기능 `dpm`이 모든 노드에 있을 때만 받는다(409 `cluster_upgrading`).
- 권한: spec 쓰기는 펜싱·하드웨어와 같은 `Action::Write` on `node-power`(기본 역할 `admin`만), 읽기는 `Read`. 명령 방법(`command`)은 루트 `cluster.admin`(리더에서 셸 — 펜싱 명령과 같은 규칙).
- 노드를 지우면 그 `NodePower`도 지운다(펜싱·하드웨어와 같은 정리).

### 8.2 단계(상태 기계 — 리더만 옮김, 진행은 Raft라 새 리더가 잇는다)
```
active ──(끄기 결정·안전 확인)──▶ evacuating ──(node-drain 성공, VM 0)──▶ powering_off ──(리스 끊김 + 전원 off 확인 또는 10분)──▶ standby
   ▲                                │ 실패·깨우기 신호·안전 깨짐                │ 10분 넘게 온라인 그대로                        │
   │                                ▼                                        ▼                                              │ 깨우기 결정
   └──── 유지보수 풀기(우리가 켰으면) ◀── active로 되돌림 ◀────────────────── 실패 기록                                      ▼
   ▲                                                                                                                       waking
   └────────────────────────────── 노드 등록·리스·온라인 + 유지보수 풀기 ◀──(15분 안)──────────────────────────────────────────┘
                                                                         (15분 넘음, 방법 모두 실패) ──▶ wake_failed(경보, 다음 대기 노드를 깨움)
```
- `evacuating`: 리더가 `spec.maintenance = true`(이미 유지보수였으면 손대지 않고 `maintenance_by_power: false`) + 지금 `start_drain` 몸으로 `node-drain` Task. 비우기 중에도 틱마다 안전
  규칙을 다시 보고, 깨지면 Task를 취소하고 되돌림.
- `powering_off`: 그 노드에 새 Task `node-standby`(§11.1) — 노드가 "비었음·유지보수·내 `NodePower.phase`가 powering_off"를 스스로 확인한 뒤 WoL을 켜고 `systemctl poweroff`.
  리더는 리스가 끊기고(오프라인) BMC가 있으면 `PowerState: Off`를 확인하면 `standby`. 10분 안에 리스가 안 끊기면 실패(노드가 끄기를 거절했거나 systemd가 막힘) → active로 되돌림.
- `standby`: 유지보수 그대로(그래서 `node_offline`·전원 읽기·노드 경보가 이미 조용하다 — §1.3). 리더는 BMC가 있으면 5분마다 전원만 읽어 **누가 켰는데 15분 넘게 등록하지 않으면**
  경보(`node_wake_failed`, 까닭 "powered on but did not join").
- `waking`: 깨우기 방법을 앞에서부터(§11), 방법마다 5분 기다림. 노드가 등록·리스를 갱신하면 리더가 `maintenance_by_power`면 유지보수를 풀고 `active`. 15분 넘게 아무 방법으로도 안 되면
  `wake_failed` + 경보 + 다른 대기 노드 깨우기(필요가 남았으면).
- 손으로 유지보수를 끈/켠 것과 섞임: `active`가 아닌 노드에 관리자가 `maintenance: false`를 쓰면 — `evacuating`이면 비우기 취소·`active`, `standby`면 그대로(오프라인 노드의 표시만 바뀜, 화면 경고),
  깨어나면 원래대로. 관리자가 `node drain`한 노드는 DPM이 건드리지 않는다(`maintenance_by_power: false`인 유지보수 노드는 후보 아님 — §10 규칙 5).

### 8.3 리더 `PowerManager`(새 `orbivisor-api/src/power_manager.rs`)
- 리더에서만(계획 92 `SdnAutoKeeper`와 같은 틀): `NodePower`·Node·Task·Settings watch 2초 모음 + **30초 틱**. 틱마다 입력을 모아 순수 `dpm::plan`(§9) → 행동 하나(끄기 시작 하나·깨우기
  여럿·단계 옮김) → `NodePower.status`를 바뀔 때만 씀. `tick_once`(시험용 공개).
- 부하 입력: 노드마다 지난 40분 Min1 칸(CPU AVG·MAX)·할당(계획 81 `alloc/`)을 **노드 사이 기록 읽기로** 모음(지금 `HistoryScope::Node` — 새 RPC 없음, 30초 틱마다가 아니라 5분마다 캐시),
  "어제·지난주 같은 시간대" 내다보기는 Min30 칸(1주 — §9.2).
- 추천 게시: `recommend` 모드에서 끄기·깨우기 계획을 메모리 게시판에(`GET /dpm`), `POST /dpm/recommendations/{id}/apply`가 그 계획을 **다시 확인한 뒤** 실행(균형 조정기 추천과 같은 꼴).
  리더가 바뀌면 게시판은 비고 다음 틱에 다시 셈.

## 9. DPM 판단 (결정 6 — 순수 `orbivisor-types/src/dpm.rs` `plan(&DpmInputs) -> DpmPlan`)

### 9.1 사용률
- 노드 수요 사용률 `U(n) = max(cpu, mem)`:
  - `cpu` = 지난 창의 CPU 사용(%)를 **물리 스레드** 기준으로(계획 86 배율이 아니라 실제 일) — Min1 칸 AVG의 창 안 최댓값(짧은 봉우리는 Min1 AVG로 깎임).
  - `mem` = **할당 메모리 ÷ 할당 가능 메모리**(계획 86 — 메모리는 사용량이 아니라 할당이 들어가나를 정함).
- 클러스터 `U` = 켜진(active) 노드들의 가중 평균(용량 가중).
- 기본: `low 45 %`·`high 81 %`(vSphere 목표 63 ± 18과 같음 — 설정 `target_low_pct`·`target_high_pct`, 20~95, `low + 10 ≤ high`).

### 9.2 끄기 — 모두 참일 때만, 한 번에 노드 하나
1. 모드가 `recommend`·`auto`, 기능 `dpm` 전 노드, 다른 노드가 `evacuating`·`powering_off`·`waking`이 아님(**클러스터에 바뀜은 한 번에 하나**).
2. 지난 **40분**(설정 `off_window_mins` 20~240) 동안 모든 active 노드 `U < low`(창 안 Min1 최댓값으로).
3. **시간대 내다보기**: 어제와 지난주 같은 시각부터 `lookahead_hours`(기본 2) 사이의 클러스터 `U`(Min30 MAX)도 `low` 아래 — 아침 부하 직전에 끄지 않는다. 기록이 모자라면(새 클러스터) 이 조건은 "모름 = 참"이
   아니라 **거짓**(첫 1주는 내다볼 수 없으면 끄지 않음 — 설정 `require_history: false`로 끌 수 있음).
4. 후보 `c` = §10 규칙을 모두 지나는 노드 가운데 **(옮길 할당 메모리 적은 순, 같으면 유휴 W 큰 순, 같으면 이름 순)**.
5. `c`를 시뮬레이션으로 비움(지금 `simulate_api::drain` 몸 — `SimDrainResult.blocked`가 비어야 함) → 남은 active 노드의 투영 `U`가 모두 `high − 10` 아래, 클러스터 투영 `U < (low+high)/2`.
6. 그 끝 상태에서 **N+1 다시 잼**(`readiness`) — `level == ok`(지금부터 `degraded`·`insufficient`면 아예 끄지 않음), `reserve.ok`.
7. 남은 노드 모두 오버커밋 보통 입장(`Admission::Normal`)에 듦(비상 천장이 아니라).
8. 켜진 노드 수 − 1 ≥ `min_on_hosts`(기본 3, 2~64) 그리고 ≥ 투표 멤버 수 + 1(§10 규칙 1과 함께 — 투표 멤버가 아닌 노드가 적어도 하나 남게).
9. 조절: 마지막 끄기에서 `off_cooldown_mins`(기본 30) 지남, `c`가 깨어난 지 `min_on_mins`(기본 60) 지남, `c`의 하루 끄기 횟수 < `max_cycles_per_day`(기본 2), 허용 창 `windows`가 있으면 그 안.
- 결과 `DpmPlan.off: Option<OffPlan{node, moves[], readiness_after, saved_w(= c의 유휴 W 근사), reasons}>`, 그리고 **노드마다 왜 후보가 아닌지**(`skipped[{node, code, detail}]`) — 미리 보기·화면이 그대로 보임.

### 9.3 깨우기 — 하나라도 참이면, 여럿 가능
| 신호 | 조건 | 몇 대 |
|---|---|---|
| 부하 | active 노드 하나라도 `U > high`가 **5분**(설정 `on_window_mins` 2~30), 또는 클러스터 `U > (low+high)/2`가 5분 | 하나(그 뒤 5분 다시 봄) |
| 내다보기 | 앞으로 `lookahead_hours` 안 어제·지난주 같은 시각 클러스터 `U`가 `high` 위 | 하나 |
| HA 대비 | `readiness.level`이 `ok`가 아님(대기 노드 탓이든 아니든), 또는 `reserve.ok == false` | 대비가 `ok`가 될 때까지 차례로(시뮬레이션으로 "깨우면 ok인가"를 노드마다 봄 — 대기 노드를 active로 되돌린 상태 흉내) |
| 노드 장애 | 대기가 아닌 노드가 오프라인(리스 끊김) | 하나 이상(HA 대비 신호와 함께 셈) |
| 자리 모자람 | 지난 5분에 배치가 자리 없음(`no_capacity`·`ha_capacity`)으로 거절한 요청이 있음(스케줄러가 리더에 신호 — §13) | 하나 |
| 끄기 해제 | 모드를 `off`로 바꿈(권고: 모두 깨움 — 주인 물음 10), 노드 `dpm: exclude`로 바꿈(그 노드) | 해당 모두 |
| 업그레이드 | 끝나지 않은 `node-upgrade` Task가 있음 → **끄기만 멈춤**(깨우지 않음 — 대기 노드는 깨어날 때 업데이트 확인이 잡음, §16.3) | — |
- 깨울 노드 고르기: `wake_verified`가 있는 노드 먼저 → 용량 큰 순 → 유휴 W 작은 순 → 이름 순. `wake_failed` 노드는 손으로 풀 때까지 고르지 않음.
- `recommend` 모드에서도 **HA 대비·노드 장애 신호의 깨우기는 자동**으로 한다(안전 쪽) — 설정 `auto_wake_for_ha: true`(기본)로 끌 수 있음. 주인 물음 5.

### 9.4 설정 `SettingsSpec.energy.dpm`
```jsonc
"dpm": { "mode": "off",                 // off(기본) | recommend | auto
         "target_low_pct": 45, "target_high_pct": 81,
         "off_window_mins": 40, "on_window_mins": 5, "lookahead_hours": 2, "require_history": true,
         "min_on_hosts": 3, "off_cooldown_mins": 30, "min_on_mins": 60, "max_cycles_per_day": 2,
         "auto_wake_for_ha": true,
         "windows": [ { "days": ["mon",…], "from": "20:00", "until": "07:00" } ] }   // 선택: 끄기 허용 창(탄소 일정과 같은 시간대)
```
- 기본값과 같은 칸은 쓰지 않는다(`PlacementSettings`와 같음). 새 클러스터·업그레이드 클러스터 모두 `off`로 시작(주인 물음 5).

## 10. 안전 규칙 (결정 7 — 끄기 후보마다, 끄기 시작 전과 `evacuating`·`powering_off` 틱마다 다시)

| # | 규칙 | 까닭 | 거절 코드 |
|---|---|---|---|
| 1 | **투표 멤버가 아니고 리더가 아님**, 위트니스 아님 | 투표 멤버를 끄면 정족수 여유가 줄고 `VoterKeeper`가 그것을 죽은 멤버로 바꿈(§1.5). 리더를 끄면 이 관리자가 사라짐 | `voter`·`leader`·`witness` |
| 2 | 모든 투표 멤버가 살아 있음(리스 최근), 대기가 아닌 노드 가운데 오프라인 없음, Raft joint 변경 없음 | 이미 무엇이 빠졌을 때 하나 더 빼지 않음 | `cluster_degraded` |
| 3 | 대기 learner(`STANDBY_LEARNERS`) 수를 지킬 수 있음 — 끄면 살아 있는 비투표 구성원이 2 아래로 떨어지면 안 됨 | 죽은 투표 멤버를 바꿀 후보를 남김 | `standby_learner` |
| 4 | SDN 중앙(OVN NB/SB Raft)이 아님, SDN 게이트웨이면 그 라우터의 남는 게이트웨이 ≥ 2, Ceph mon·mgr·OSD가 없음, VIP를 들고 있으면 다른 후보 먼저 | OVN·Ceph 정족수·리밸런싱(OSD 끄기는 데이터 이동), 게이트웨이 HA | `sdn_central`·`sdn_gateway`·`ceph` |
| 5 | `NodePower.spec.dpm != exclude`, 관리자가 켠 유지보수 아님, 끝나지 않은 Task(그 노드의) 없음, 업그레이드 중 아님 | 사람이 다루는 노드를 건드리지 않음 | `excluded`·`maintenance`·`busy` |
| 6 | **깨우기 방법이 있고 `wake_verified`가 있음**(auto 모드 — recommend 미리 보기는 "시험 필요"로 보임), BMC 방법이면 BMC 닿음(`hardware.bmc.reachable`) | 끄고 못 깨우는 것이 가장 나쁜 실패 | `no_wake`·`wake_unverified`·`bmc_unreachable` |
| 7 | 노드 하드웨어 `overall`이 `critical`이 아님(깨어날지 모름), 최근 `wake_failed` 없음 | 〃 | `hardware`·`wake_failed` |
| 8 | 시뮬레이션 비우기에서 **못 옮기는 VM이 0**(hard affinity·로컬 CD·TPM 사본·CPU 모델·브리지·SG 노드 조건 — 지금 비우기와 같은 판정) | "옮길 수 없는 로컬 VM이 있는 노드는 건드리지 않음" | `unmovable_vm` |
| 9 | 이 노드의 **노드 로컬 풀 볼륨을 쓰는 VM이 없음**(켜진 것도 꺼진 것도) — DPM은 스토리지 마이그레이션을 하지 않음, 꺼진 VM은 노드가 자면 켤 수 없음 | 로컬 디스크 복사는 몇 시간·대역 폭, 꺼진 VM 켜기가 막힘 | `local_disks` |
| 10 | 로컬 디스크 복제(계획 55)의 **복제 대상이 아님**, 백업 저장소(노드 로컬 디렉터리)·파일 복원 세션·도는 백업·복제 Task가 없음 | 복제 RPO가 늘고 HA 복구 길이 사라짐 | `replica_target`·`backup` |
| 11 | 끈 뒤 N+1(`ok`)·`ha_reserve`·오버커밋 보통 입장·사용률(§9.2 5~8) | HA N+1을 깨지 않음 | `ha_readiness`·`ha_reserve`·`overcommit`·`load` |
| 12 | `min_on_hosts`·조절·허용 창(§9.2 8~9) | 흔들림 막기 | `min_hosts`·`cooldown`·`window` |
- 규칙은 **모드와 상관없이 같다** — 수동 `POST /nodes/{key}/standby`도 같은 판정을 거친다. 수동에는 규칙 2~4·6~11을 넘는 `force`가 **없다**(주인 물음 7 — 끄고 싶으면 지금처럼 `node drain` +
  손으로 끄기). 수동이 넘을 수 있는 것은 규칙 12(조절·창·최소 호스트는 `--ignore-limits`)와 규칙 6의 "시험 안 됨"(수동 대기가 곧 시험이므로 — §11.4)뿐.
- 순서: 값싼 규칙(1~7·9·10·12)을 먼저 보고, 지난 후보만 시뮬레이션(8·11). 결과마다 첫 거절 코드 + 사람 글.

## 11. 끄기·깨우기 실행 (결정 8)

### 11.1 대기에 들어가기 — OS 정상 종료
- Task `node-standby`(그 노드에서 돎, 새 `TaskOp::NodeStandby`): (1) 이 노드에 VM·들어오는 마이그레이션·끝나지 않은 Task가 없고 유지보수이며 `NodePower.phase == powering_off`인지 확인(아니면 실패 —
  리더의 판단과 노드의 사실이 어긋남), (2) WoL 방법이 있으면 그 포트에 `ethtool -s IF wol g`(실패하면 Task 실패 — 깨울 수 없으니 끄지 않음), (3) Task를 `succeeded`로 쓰고 Raft에 닿은 것을 본 뒤,
  (4) `systemctl poweroff`(호스트 종료 정책은 그대로 돌지만 빈 노드라 할 일 없음 — `shutdown` 표시는 남음). 시험 빌드는 `[test] host_poweroff = "exit"`로 데몬만 끝냄.
- **BMC 강제 끄기는 쓰지 않는다**: 파일 시스템·Raft 로그가 정상으로 닫히지 않음. BMC `GracefulShutdown`도 쓰지 않음(ACPI 전원 단추 — OS가 같은 일을 하되 결과를 알 수 없음). 주인 물음 11.
- 노드가 대기에 들어가도 Raft 멤버십에서 빼지 않는다(learner·관찰 노드 그대로) — 깨어나면 그대로 따라잡음.

### 11.2 Wake-on-LAN
- 매직 패킷(0xFF × 6 + MAC × 16, UDP 9번)을 **대상과 같은 브로드캐스트 영역의 켜진 노드**가 보낸다: 대상 `NodeStatus.interfaces`(마지막 기록)에서 그 MAC 포트의 주소(CIDR)를 찾고, 같은 서브넷에 주소가 있는
  active 노드 가운데 리더 먼저 → 이름 순. 그 노드에 Task `node-wake`(새 `TaskOp::NodeWake{target, method}`)를 만들어 그 노드가 서브넷 브로드캐스트 주소로 3번(1초 간격) 보냄 — 같은 서브넷 노드가 없으면
  이 방법 실패(까닭 "no awake node shares a subnet with eno1 of node3").
- 보내는 코드는 드라이버의 작은 트레이트 `WakeSender{send(mac, broadcast, iface)}` — 실제는 `SO_BROADCAST` UDP, 시험은 가짜(보낸 것 기록). 시험 빌드는 `[test] wol_target = "127.0.0.1:PORT"`.
- WoL은 "닿았는지"를 알 수 없다 → 방법마다 5분 기다림 뒤 다음 방법.

### 11.3 BMC·명령
- `PowerFence` 트레이트에 `on`을 더함: Redfish `ComputerSystem.Reset{"ResetType":"On"}`(BMC가 `On`을 모르면 `PushPowerButton` — 허용 값 `ResetType@Redfish.AllowableValues`를 읽어 고름),
  IPMI `chassis power on`, 명령 방법은 `CommandFence.on`(새 선택 칸 — 없으면 명령 방법으로 깨울 수 없음). 비밀번호 처리·오류 일반화는 지금 펜싱과 같다.
- BMC 깨우기는 **리더**가 한다(BMC는 리더가 닿는 관리망 — 펜싱과 같은 가정). 리더가 닿지 못하면(`fence_check` 실패 기록) 이 방법 실패.
- 기록: 깨우기 시도마다 `node-wake` Task(WoL은 보내는 노드의 실행 Task, BMC·명령은 끝난 상태로 만드는 기록 Task — `NodePowerOff`와 같은 꼴).

### 11.4 깨우기 시험(`POST /nodes/{key}/power-test`)
- 그 노드를 지금 대기에 넣고(§10 판정 — 규칙 6의 "시험 안 됨"만 넘음) 곧바로 깨운다(`wake_after_secs` 기본 60). 성공하면 `wake_verified{method, at, secs}`(깨어나기까지 걸린 시간 — 미리 보기의
  "깨우는 데 약 N분"에 씀). 실패하면 `wake_failed` + 경보 + 다음 방법 안내.
- auto 모드는 `wake_verified`가 있는 노드만 끈다(주인 물음 8). 깨우기 방법을 바꾸면(`wake` 목록이 바뀜) `wake_verified`를 지움.

## 12. 계량 걸기 (결정 9 — 값싸서 넣음)

### 12.1 장부
- `UsageSlot`에 선택 칸 `energy_mwh: u64`(밀리와트시)·`co2_mg: u64`(밀리그램) — 계량 수집기가 5초 측정기의 `VmSample.power_w`(§6)를 시간 칸 안에서 적분, 같은 표본의 탄소 강도로 `co2_mg`.
  둘 다 0이면 직렬화하지 않음(옛 바이트 그대로). `UsageTotals`도 같은 칸. 기능 `usage-energy`가 모든 노드에 있을 때만 씀(옛 노드는 모르는 칸을 버려 자기 장부의 합이 달라지므로).
- 노드 몫(`P_host`)은 장부에 두지 않는다(VM 장부이므로) — 노드 kWh는 §5.

### 12.2 API
- `/usage/vms`·`/usage/vms/{key}`·`/usage/folders`의 합에 `energy_kwh`·`co2_kg`(셋째 자리 — 지금 반올림 규칙 `round_div3`), 계량 화면 열 둘.
- 품질: 그 시간 칸의 전력 원천이 추정(RAPL·모델)이면 `Quality`에 새 비트 `power_estimated`.

### 12.3 내보내기
- CSV·JSON 열은 **질의 `include=energy`일 때만 끝에 둘 더함** — 지금 내보내기는 바이트까지 그대로(계획 87의 결정적 내보내기 약속). 주인 물음 12.

## 13. API·CLI 요약
| 바뀜 | 내용 |
|---|---|
| `NodeSample`·`VmSample` | `power_w`·`power_source`·`power_age_s`·`power_estimated`(노드), `power_w`(VM) — 선택 칸 |
| `NodeStatus.power` | `{source, sources, idle_w, idle_learned, wol[]}`(선택 칸, 노드가 바뀔 때만) |
| `NodeHardwareSpec.power` | `{source, idle_w, max_w, rapl_overhead_w}` — 기능 `power-metrics` |
| `GET /energy` | 클러스터 지금 W·오늘/이번 달 kWh·탄소·PUE·노드별 줄(W·원천·단계)·DPM 요약(대기 수·아낀 kWh 근사) |
| `GET /energy/history?range=|from&until&node=` | 노드(또는 클러스터 합) 전력 열·kWh·탄소·`coverage`·`standby_s`·`estimated`·`approx`, `recompute=current` |
| `GET /nodes/{key}/power` | 지금 W·원천별 값(BMC·RAPL 함께)·유휴 W·WoL 포트·`NodePower` 보기 |
| `GET/PUT/DELETE /nodes/{key}/power-settings` | `NodePower.spec` — 기능 `dpm` |
| `POST /nodes/{key}/standby?dry_run=` | 수동 대기(§10 판정, `ignore_limits`) — 202 `Task`(비우기) 또는 미리 보기 200 `DpmOffPreview` |
| `POST /nodes/{key}/wake` | 수동 깨우기 — 202, `wake_failed` 풀기도 함 |
| `POST /nodes/{key}/power-test` | 깨우기 시험(§11.4) |
| `GET /dpm` | 모드·마지막 판단 시각·추천(끄기/깨우기)·노드마다 후보 아님 까닭·최근 행동 |
| `POST /dpm/preview` | 몸 `{settings?}`(바꿀 설정을 미리 넣어 봄) → `DpmPlan`(같은 순수 함수) — 설정 화면 "미리 보기" |
| `POST /dpm/recommendations/{id}/apply` | 추천 실행(다시 확인 뒤) |
| `PATCH /settings` | `energy.carbon`·`energy.dpm`(기능 `power-metrics`·`dpm`) |
| Task | `node-standby`·`node-wake`(새 `TaskOp`) |
| 경보 | 조건 `node_wake_failed`(리더, 기본 안전 규칙 `default-node-wake-failed` critical), `node_metric`의 지표 `power_w`(노드가 평가) |
| 배치 신호 | 스케줄러가 자리 없음 거절 때 리더에 `RecordPlacementShortfall`(노드 사이 RPC — 리더 메모리, 5분) — 기능 `dpm` 노드만 보냄 |
| Prometheus | `orbivisor_node_power_watts{source}`·`orbivisor_node_power_estimated`·`orbivisor_vm_power_watts`·`orbivisor_cluster_power_watts`·`orbivisor_node_standby` |
| CLI | `energy [--json]`(요약), `energy history [--node N] [--range day\|week\|month\|year] [--recompute]`, `node power NODE`, `node power set NODE --wol MAC[@IF] --bmc --command-on CMD --dpm auto\|exclude --standby-w W`, `node standby NODE [--dry-run] [--ignore-limits]`, `node wake NODE`, `node power-test NODE`, `dpm status`, `dpm set --mode off\|recommend\|auto [--low 45 --high 81 …]`, `dpm preview [--mode …]`, `dpm apply ID`, `energy carbon set --intensity G [--timezone TZ] [--schedule-file F] [--pue X]`, `node hardware set … --power-source … --idle-w --max-w --rapl-overhead-w`, `usage … --include energy` |

## 14. 웹
- **대시보드 카드 "에너지"**(`web/src/dashboard/EnergyWidget.tsx` — 위젯 목록에 더함, 기본 켬): 지금 클러스터 W(원천 섞임이면 "일부 추정" 꼬리표), 오늘·이번 달 kWh, 탄소(kg CO2e — 강도 없으면
  "강도 설정" 고리), DPM 줄("노드 2대 대기 · 이번 달 아낀 약 42 kWh" / "DPM 꺼짐"), 24시간 작은 선(`Sparkline` 재사용).
- **노드 상세**: 개요의 하드웨어 옆 "전력" 구획(지금 W·원천 꼬리표·유휴 W·24시간/7일 차트·kWh·탄소), 대기 노드는 머리 띠 "대기 중(DPM, 3시간 12분) — 깨우기" 단추, 하드웨어 탭에 전력 원천 설정
  (BMC 대화상자 옆 `PowerMeterDialog`), "전원 관리" 대화상자(`NodePowerDialog` — 깨우기 방법(WoL 포트 고르기 — `NodeStatus.power.wol`에서 MAC 채움·BMC·명령), DPM 넣기/빼기, 대기 전력, 시험 단추와 결과).
- **노드 목록·지도**: 단계 칩(대기·깨우는 중·비우는 중·깨우기 실패), 지도(계획 70·75)의 대기 노드는 흐리게 + 달 모양 표시(오프라인 빨강과 다르게).
- **설정 › 에너지**(`web/src/settings/EnergySection.tsx`): 탄소(강도·시간대·주간 일정 표 편집·PUE), DPM(모드 셋·문턱 두 값 막대·창·최소 켜진 노드·조절·허용 창·HA 자동 깨우기) + **미리 보기**
  (`POST /dpm/preview` — "지금 이 설정이면 node4를 끔: VM 6개 → node1(3)·node2(3), 끈 뒤 N+1 ok, 아낌 약 180 W" 또는 노드마다 후보 아님 까닭 표), 저장 막대(계획 80 틀).
- **DPM 상태**(용량 계획 화면의 새 탭 `web/src/capacity/PowerTab.tsx` — 배치 추천과 같은 자리 꼴): 추천 카드(적용), 최근 행동 시간줄, 노드별 단계·까닭.
- **VM 모니터**: 지금 추정 W(꼬리표 "추정 — CPU 시간·할당 메모리 몫"), 사용량 탭에 kWh·탄소 열(기능 있을 때).
- 옛 서버(기능 없음)면 숨김. i18n ko/en, 도움말. 첫 화면 묶음: 대시보드 카드는 늦은 조각(지금 위젯들처럼) — 진입 조각 늘지 않음을 93-7이 잼.

## 15. 권한·보안
- 새 종류 `node-power`의 읽기·쓰기·운영은 지금 역할 표에 펜싱·하드웨어와 같은 줄로(쓰기 admin, 운영 = `standby`·`wake`·`power-test`도 admin — 노드를 끄는 일). 명령 방법은 루트 `cluster.admin`.
- 설정 `energy`는 지금 설정 권한(`settings` 쓰기). `GET /energy`·`/dpm`은 노드 읽기 권한.
- WoL 매직 패킷은 인증이 없다 — 같은 L2의 누구나 노드를 켤 수 있다(켜는 것은 해가 적음, 켜진 노드는 유지보수 그대로 들어오고 리더가 받아 `active`로 — 계획 밖에서 켜진 노드는
  `standby`에서 온라인이 되면 그냥 깨어난 것으로 받음). BMC 비밀은 계획 82 그대로.
- 감사: 끄기·깨우기·시험·설정 바꿈은 감사 기록(`power.standby`·`power.wake` — 자동이면 주체 `system:dpm`).

## 16. 판·호환·업그레이드

### 16.1 기능 상수(`FEATURES` 끝, 이 차례)
- **`power-metrics`**: `NodeSample`·`VmSample` 전력 칸(선택 칸이라 옛 노드는 버림 — 그래도 같은 상수로 묶음), `NodeStatus.power`, `metrics/power/` 파일·`HistoryScope::Power`(옛 노드에 묻지 않음),
  `NodeHardwareSpec.power`(`deny_unknown_fields` — 모든 노드가 알 때만 받음), `SettingsSpec.energy.carbon`, `GET /energy*`, `node_metric` 지표 `power_w`.
- **`dpm`**: 종류 `NodePower`, `SettingsSpec.energy.dpm`, `TaskOp::NodeStandby`·`NodeWake`, `CommandFence.on`(펜싱 방법 — `deny_unknown_fields`라 모든 노드가 알 때만), 경보 `node_wake_failed`,
  배치 신호 RPC, `PowerManager`. 섞인 판에서는 관리자가 쉰다(대기 노드가 이미 있으면 깨우기만 함).
- **`usage-energy`**: `UsageSlot.energy_mwh`·`co2_mg`, 사용량 응답 칸, `include=energy`.
- `require_feature`는 **대기 노드를 포함해** 본다(대기 노드의 `features`는 마지막 기록 — 대기 노드가 옛 판이면 새 기능이 안 켜짐. 안내: 업그레이드 전에 `node wake --all`).

### 16.2 data-format
- `data-format.txt`: 93-1(`NodeHardwareSpec.power`·`NodeStatus.power`·표본 칸·`MetricField` 둘 — 표본은 저장 자료형 아님, RRD 칸 id 18·19는 따로 둔 파일에만, 기능 게이트 → 같은 번호 1),
  93-2(`SettingsSpec.energy.carbon`·응답 타입), 93-3(`UsageSlot` 칸 — 곁 장부, 기능 게이트), 93-4(`NodePower` 종류·`energy.dpm`·`TaskOp` 둘·`CommandFence.on`·경보 조건). 모두 "비면 쓰지 않음 +
  기능 게이트 → 같은 번호". 단계마다 지문 한 줄 + 판단 주석.

### 16.3 업그레이드 중
- 끝나지 않은 `node-upgrade` Task가 있으면 끄기를 멈춤(§9.3). 대기 노드는 업그레이드되지 않은 채 남을 수 있다 — 깨어나면 지금 업데이트 확인이 "뒤처짐"으로 보이고 관리자가 올림.
  `cluster status`·업데이트 화면에 "대기 노드 N대 — 업그레이드 전에 깨우기 권함". `node wake --all`.
- 대기 노드가 옛 판이라 `dpm` 기능이 모두에게 없게 되면(옛 판 노드를 대기에 넣을 수는 없으므로 실제로는 "새 노드를 넣은 뒤 옛 대기 노드" 경우뿐) 관리자는 쉬고 깨우기만 한다.

## 17. 시험

| 층 | 무엇 | 어디서 |
|---|---|---|
| Rust 단위 | 원천 파서(Redfish 새·옛·PSU 합 JSON 고정물, `dcmi power reading` 출력·지원 안 함 출력, `sdr` W 센서 합, hwmon `power_meter` 디렉터리 가짜 sysfs, RAPL `energy_uj` 감김·하위 영역·`dram`), 원천 차례·나이, 모델 식, VM 몫 공식 표(합 = P, 유휴 몫 0일 때, `cpu_all` 0), 유휴 배우기(백분위·하한·상한·원천 거름), `energy::integrate`(층 고르기·빈 칸 `coverage`·대기 구간·PUE), `carbon::intensity_at`(일정 겹침·자정 넘김·시간대·일광 절약), DPM `plan` 표(§9·§10 규칙마다 한 경우 이상 — 거절 코드, 비대칭 창, 내다보기 기록 없음, 한 번에 하나, 깨우기 고르기, HA 신호로 여럿), 상태 기계 옮김(시간 넘김·되돌림·손 유지보수 섞임), WoL 패킷 바이트·서브넷 고르기, `ethtool` 출력 파서, 설정 검사 | 이 Mac·svc01 |
| Rust API(FakeStorage + 가짜 BMC·가짜 WoL) | `GET /energy`·history(가짜 기록 노드), `NodePower` CRUD·권한(operator 403)·섞인 판 409, 수동 `standby`(규칙 거절 코드마다 409 `dpm_refused{code}`·`dry_run` 미리 보기), `wake`, `power-test`, `PowerManager::tick_once`로 끄기 차례 끝까지(유지보수 → `node-drain` → `node-standby` → 리스 끊김 흉내 → `standby` → 부하 흉내 → `node-wake`(WoL 가짜 기록·BMC 가짜 Redfish `Reset On` 기록) → 리스 → `active`·유지보수 풀림), HA 대비 깨우기, `wake_failed` 경보, recommend 게시·apply, 모드 off → 모두 깨움, 리더 바뀜 중간 잇기(두 `Env`), 계량 장부 에너지 칸(기능 있음/없음), CSV `include=energy`·없으면 바이트 그대로, OpenAPI | 이 Mac·svc01 일반 시험 |
| 노드 실제(`power-it`, 선택) | 실제 RAPL·hwmon이 있으면 읽힘(없으면 건너뜀 PROBE 줄) — GitHub 러너는 대개 없음 | 탐침 `linux-kvm`(PROBE 줄만) |
| **여러 데몬 `dpm-it`**(새 기능) | 한 호스트 opld 다섯(설정 `voters = 3` — 투표 셋 + learner 둘), QEMU TCG VM 넷, 가짜 Redfish(시험 프로세스 안 axum: `Reset On` → 그 데몬 다시 띄움, `PowerState`는 데몬 살아 있음), 가짜 WoL(UDP 수신 — 매직 패킷의 MAC으로 데몬 다시 띄움), `[test] host_poweroff = "exit"`: **power-test(WoL·BMC) → auto 모드 → 부하 없음 → learner 하나 대기(VM 옮김·데몬 끝남) → 남은 노드에 들지 않는 큰 메모리 VM 만들기(자리 모자람 신호 — TCG에서 CPU 부하는 느리고 흔들리므로 결정적인 신호로) → 깨움 → active → VM 놓임**, 투표 멤버는 후보 아님, 로컬 디스크 VM이 있는 노드는 후보 아님, 노드 kill -9 → HA 대비 깨우기, 리더 kill(끄기 도중) → 새 리더가 잇기, 시간 줄임(`[test] dpm_tick_secs`·창 분 → 초) | 이 Mac(TCG)·GitHub 탐침 `linux-kvm` |
| 웹 vitest | 카드(원천 섞임·강도 없음·DPM 꺼짐/대기)·노드 전력 구획·대기 띠·`NodePowerDialog`(WoL MAC 채움·시험 결과)·설정 에너지(일정 표·미리 보기 결과·거절 까닭 표)·PowerTab·VM 추정 W·사용량 열, 옛 서버 숨김, 기존 vitest 바뀜 0. 스크린샷 1440·390 × ko/en 넘침 0·axe 0 | 이 Mac |
| 실험실 | §17.2 | svc01·svc02 |

### 17.1 가짜 BMC·가짜 WoL(CI가 하드웨어 없이 돌게)
- **가짜 Redfish**: 지금 `orbivisor-api/tests/power_fence.rs`의 프로세스 안 서버를 `orbivisor-api/tests/common/fake_bmc.rs`로 옮겨 넓힘 — `Systems/1`(`PowerState`), `Actions/ComputerSystem.Reset`
  (`On`·`ForceOff`·`PushPowerButton`, 허용 값 목록), `Chassis/1/Power`(옛 `PowerControl`)·`Chassis/1/EnvironmentMetrics`(새) — 시험이 W 값과 스키마를 고름. 부름 기록. `dpm-it`는 같은 서버에
  "켜기 → 함수 부름"(데몬 다시 띄우기) 고리를 건다.
- **가짜 `ipmitool`**: 지금 셸 스크립트에 `dcmi power reading`·`chassis power on` 출력을 더함(`IPMI_PASSWORD` 기록 규칙 그대로).
- **가짜 WoL**: 드라이버 `WakeSender` 가짜(보낸 MAC·주소 기록) — API 시험. `dpm-it`는 실제 UDP 수신기(127.0.0.1:임의 포트, `[test] wol_target`)가 패킷을 풀어 MAC으로 데몬을 고름.
- **가짜 전력**: `[test] power_w = "file:/…"` — 시험이 파일에 W를 써 원천 `model` 흉내(데몬 다섯이 같은 호스트라 실제 원천이 같으므로).

### 17.2 실험실 확인(93-9, **2026-12-14 뒤**)
- 까닭: 대기 시험은 노드를 끄는 일 — 보호 VM(`test-vm`·`sus78`·`s78-*`·`lk78`)이 있는 동안은 하지 않는다. 그리고 실험실은 **진짜 대기·깨우기를 할 수 없다**(UTM VM은 WoL·BMC가 없고, 두 노드 모두
  투표 멤버라 규칙 1로 늘 거절). 그래서 실험실은 "실제 OS에서 원천·기록·탄소·판단 글"을 보고, 진짜 끄기·깨우기 차례는 `dpm-it`(여러 데몬)가 맡는다.
- 순서: 두 노드에 93 판 배포 → 원천 `none`(RAPL·BMC 없음 — 화면 "전력을 읽을 원천 없음" 안내) → `node hardware set --power-source model --idle-w 40 --max-w 90` → 표본·RRD·kWh·Prometheus →
  탄소 강도·일정·PUE → 대시보드 카드 → VM 추정 W·계량 kWh(한 시간 넘게) → DPM `recommend` + 미리 보기: 두 노드 모두 `voter` 거절 글·`min_hosts` 글 → `node standby svc02 --dry-run` 거절 →
  `node power set svc02 --command-on 'true'`(시험 불가 안내 확인) → 설정 되돌림. aarch64 Rocky 10의 `ethtool` 출력(virtio NIC — `Supports Wake-on` 없음) 확인.
- TCG라 W 값은 의미 없음(모델 값). 숫자는 `dpm-it`.

## 18. 위험
| 위험 | 대응 |
|---|---|
| 끈 노드를 못 깨움(BIOS WoL 꺼짐·BMC 비밀 바뀜·스위치가 대기 포트 링크 내림) | 깨우기 시험을 지난 노드만 auto, 방법 여럿 차례로, 15분 넘으면 `wake_failed` 경보 + 다른 노드 깨움, BMC 닿음 확인, 바꾼 방법은 시험 다시 |
| 끄고 나서 노드 하나가 죽어 N+1이 깨짐 | 끄기 전 N+1 `ok` 확인(§10 규칙 11), 장애 신호에 곧 깨움(`recommend`에서도 자동 — `auto_wake_for_ha`), 깨우는 데 걸리는 시간(`wake_verified.secs`)을 미리 보기에 보임 |
| 정족수·SDN·Ceph를 흔듦 | 투표 멤버·리더·위트니스·대기 learner 수·SDN 중앙·Ceph 데몬 노드는 후보 아님(§10 규칙 1~4) |
| 끄기·켜기가 흔들림(flapping) | 비대칭 창(40분/5분), 내다보기, 깨운 뒤 60분, 끄기 사이 30분, 하루 2번, 한 번에 하나 |
| 아침 부하에 깨우기가 늦음 | 시간대 내다보기(어제·지난주 같은 시각), 허용 창(`windows`)으로 밤만 끄기 |
| 리더가 바뀌는 중 단계가 멈춤 | 단계·`since`가 Raft, 새 리더가 시간 넘김으로 되돌리거나 이음, `dpm-it` 리더 kill 시험 |
| 대기 노드가 업그레이드를 놓침 | 업그레이드 중 끄기 멈춤, 화면·CLI 안내, `node wake --all` |
| VM 몫 추정을 청구에 그대로 씀 | 화면·내보내기에 "추정" 꼬리표·`power_estimated` 품질 비트, 공식 공개(안내서), CSV는 `include=energy`일 때만 |
| RAPL이 벽 전력보다 작음 | 원천 꼬리표 "CPU+메모리만", `rapl_overhead_w`, BMC·hwmon이 있으면 늘 그것 먼저 |
| Redfish 요청이 늘어 BMC가 느려짐 | 60초·시간당 180 상한, 옛 스키마는 전력·PSU 한 번에, 물러서기 그대로 |
| 탄소 강도 설정이 틀림·오래됨 | "잰 때의 강도" 기록 + `recompute=current`, 설정 화면에 출처 안내(나라 기관 값), 바깥 API는 후속 |
| WoL 매직 패킷 위조로 노드가 켜짐 | 켜진 노드는 유지보수 그대로 들어오고 리더가 받아 `active` — 해 없음(전력만), 안내서 |

## 19. 범위 밖·후속
- 노드 전력 상한(Redfish `PowerLimit`·RAPL 제한)·CPU 주파수·C-state 정책, VM 전력 상한.
- 바깥 탄소 강도 API(ElectricityMaps·WattTime) — 시간별 실제 강도, 탄소를 보고 끄기 창 정하기(탄소 인지 DPM).
- 노드 에너지를 계량 곁 장부에(노드를 지워도 남는 시간별 kWh), 칸별 원천 기록.
- 대기 대신 "얕은 대기"(S3 suspend-to-RAM — 깨어남 빠름, 서버 지원이 고르지 않음).
- DPM이 스토리지 마이그레이션으로 로컬 디스크 VM 노드까지 비우기, 꺼진 로컬 VM을 켜면 그 노드를 깨우기.
- 투표 멤버를 끄기 전에 `VoterKeeper`에 투표를 넘기기(작은 클러스터에서 DPM 넓히기).
- fleet(계획 90)의 클러스터 사이 에너지 합·탄소 비교.

## 20. 주인에게 물을 것 (권고 기본값과 함께)
1. **전력 원천 차례** — BMC(Redfish·IPMI LAN) → in-band IPMI DCMI → hwmon 전력계 → RAPL(+설정 덧셈) → 모델(idle/max W). RAPL·모델은 "추정" 꼬리표. 권고: **그대로**(§4).
2. **BMC 전력 읽기 간격** — 60초, Redfish 시간당 상한 120 → 180. 대안: 120초·상한 그대로. 권고: **60초·180**(§4.1).
3. **VM 몫 공식** — 동적 = CPU 시간 비, 유휴 = 할당 메모리 비, 나머지는 "호스트" 몫. 대안: 유휴를 vCPU 비로 / 유휴를 나누지 않음. 권고: **그대로**(§6).
4. **탄소** — 고정 강도 + 선택 주간 일정(시간대) + 선택 PUE, **잰 때의 강도로 기록**(지난 기록은 바뀌지 않음, `recompute=current`로 다시 보기). 바깥 API는 후속. 권고: **그대로**(§7).
5. **DPM 기본 모드** — 새·업그레이드 클러스터 모두 `off`, 켜면 `recommend` 먼저 권함, `auto`는 고를 때만. `recommend`에서도 HA 대비·노드 장애 깨우기는 자동. 권고: **그대로**(§9.3·§9.4).
6. **문턱·창** — 45 %/81 %, 끄기 40분·켜기 5분, 내다보기 2시간(어제·지난주), 첫 1주는 기록 없으면 끄지 않음, 최소 켜진 노드 3, 끄기 사이 30분, 깨운 뒤 60분, 하루 2번. 권고: **그대로**(§9).
7. **끌 수 없는 노드** — 투표 멤버·리더·위트니스·SDN 중앙·Ceph 데몬·대기 learner 부족·로컬 디스크 VM·복제 대상. 수동 대기에도 `force` 없음(조절·창·최소 노드만 넘김). 대안: 투표를 넘긴 뒤 끄기. 권고: **그대로**(§10), 투표 넘기기는 후속.
8. **깨우기 시험 필수** — auto는 `power-test`를 지난 노드만, 방법을 바꾸면 다시. 권고: **필수**(§11.4).
9. **로컬 디스크** — 노드 로컬 볼륨을 쓰는 VM(켜진·꺼진)이 있는 노드는 후보 아님(DPM은 스토리지 마이그레이션 안 함). 권고: **그대로**(§10 규칙 9).
10. **DPM을 끄면** — 대기 노드를 모두 깨움. 대안: 그대로 대기로 둠. 권고: **모두 깨움**(§9.3).
11. **끄는 방법** — 늘 OS 정상 종료(`node-standby` Task → `systemctl poweroff`), BMC 강제·정상 끄기는 쓰지 않음. 권고: **그대로**(§11.1).
12. **계량 걸기** — 넣음(`UsageSlot.energy_mwh`·`co2_mg`), 내보내기 열은 `include=energy`일 때만(기존 바이트 그대로). 권고: **넣음**(§12).
13. **기능 상수** — `power-metrics`·`dpm`·`usage-energy` 셋(단계마다 — 나란히 할 수 있게). 권고: **셋**(§16.1).
14. **실험실** — 12/14 뒤, 원천은 모델, 탄소·기록·DPM 판단 글만(진짜 대기·깨우기는 UTM·투표 멤버 둘이라 불가 — `dpm-it`가 맡음). 권고: **그대로**(§17.2).
15. **끄기 허용 창** — 선택 칸 `windows`(기본 없음 = 아무 때나, 내다보기가 막음). 대안: 기본을 밤(20:00~07:00)으로. 권고: **기본 없음**(§9.4).

**결정(추천안 채택, 2026-12-07)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 93 단계의 기준). 답이 오면 해당 단계 앞에서 바꾼다.
