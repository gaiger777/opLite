# 오버커밋률 설정 (CPU·메모리) — "이 노드에 vCPU·메모리를 얼마까지 내주나" (설계)

상위 설계: 계획 50 배치 규칙·HA 정책, 계획 51 빠른 HA(미리 고르기), 계획 53 최적 배치(부하 점수·균형 조정), 계획 64 NUMA·전용 CPU·hugepages,
계획 75 `GET /capacity`, 계획 80·대시보드 2차(`AllocValue`·"할당"·"실행 중"), 계획 81 용량 예측·HA 시뮬레이션·용량 경보.

주인의 결정(2026-12-03, 고정): **"CPU 오버커밋률은 사용자 설정 가능하나 최대치 제한, 메모리도 사용자 설정 가능하나 최대치 제한 (VMware, Proxmox 환경
참조해서)"**. 앞서 보인 값: CPU 기본 ×4.0·최대 ×16.0, 메모리 기본 ×1.0·최대 ×1.5(×1.0을 넘기려면 위험을 안다는 명시 확인 — 메모리를 되찾는 장치가
아직 없음), 클러스터 하나의 값 + 노드별 덮어쓰기, **할당 가능 = 물리 × 비율**, 사용률(%)은 늘 물리 기준.

목표: (1) "들어가나·얼마 남았나"를 묻는 **모든** 곳이 같은 함수 하나로 같은 답을 내고, (2) 그 답이 설정한 비율을 따르며, (3) 운영자가 화면에서
"할당 3 / 32 vCPU (물리 8 × 4배)"처럼 한도와 그 뜻을 바로 읽고, 비율을 바꿀 때 무엇이 바뀌는지 미리 본다.

## 1. 지금 있는 것(조사 2026-12-03, main `d40aedd4`)

오버커밋 설정은 없다. "들어가나"를 정하는 곳이 흩어져 있고 **셈이 서로 다르다**. 이것이 이 설계의 중심이다 — 하나라도 빠뜨리면 같은 VM에 화면·스케줄러·
HA·균형 조정이 다른 답을 낸다.

### 1.1 공유 vCPU — 어디에도 한도가 없다

- 노드 조건 `fits`(`orbivisor-api/src/scheduler.rs:866`)는 위트니스·온라인·유지보수·종료·HA·아키텍처·풀·브리지·SDN·physnet·방화벽·QoS·TPM·
  Secure Boot·CPU 모델(`cpu_fits` :183)·**전용 CPU·hugepages·NUMA**(`numa_fits` :405, :984)만 본다. 공유(`CpuPolicy::Shared`) vCPU는 몇 개를
  놓아도 통과한다.
- 웹 상수 `CPU_OVERCOMMIT_LIMIT = 4`(`web/src/physical/capacity.ts:12`)가 주의 색의 선일 뿐이다(`capacity.ts:94` "문제만" 거르기,
  `dashboard/texts.ts:50`, `dashboard/CapacityWidget.tsx:66`, `dashboard/ResourcesWidget.tsx:589`).
- 예측은 질의 `vcpu_ratio`(기본 `DEFAULT_VCPU_RATIO = 4.0`, 최대 `MAX_VCPU_RATIO = 64.0` — `orbivisor-types/src/forecast.rs:37-38`,
  기준 `node_baseline` :414 = 공유 스레드 × 비율, 검사 `orbivisor-api/src/forecast.rs:124-127`), 용량 경보는 그 기본값을 그대로
  (`orbivisor-api/src/alerts/engine.rs:1254,1281`).
- vCPU 핫플러그(`hotplug::Step::SetVcpus`, `orbivisor-types/src/hotplug.rs:24`)는 자리를 보지 않는다(`vms.rs:2399` `check_hotplug_room`은 메모리만).

### 1.2 보통 메모리 — 사실상 ×1.0, 그러나 곳마다 다르게

기본 셈은 **보통 메모리**(`small_memory_mib` `scheduler.rs:494` = 노드 메모리 − hugepages 풀)에서 **켜기로 된 VM**(`spec.power == Running` &&
`spec.node`)의 `vm_small_mib`(:506 — hugepages VM은 0, 아니면 `hotplug::allocated_memory_mib` = 스펙과 도는 크기 중 큰 것)을 뺀 것이다.

| # | 곳 | 파일:줄 | 지금 셈 | 막나 |
|---|---|---|---|---|
| M1 | `Inventory::free_memory_mib` | `scheduler.rs:308` | 보통 메모리 − Σ 켜기로 된 VM의 `vm_small_mib` | 함수(아래가 씀) |
| M2 | `placement::free_mib`(후보 순서·`Candidate.free_mib`) | `placement.rs:353`, 표 `Assign::indexed` :48 | M1과 같되 `Assign`을 따름 | **아니오**(순서만) |
| M3 | 처음 놓기·켜기 `schedule_with` | `scheduler.rs:540`(호출 `vms.rs:525` `prepare_with`, `vms.rs:2239-2289` `vm_action` start) | M2로 순서만 — "메모리가 모자라도 고른다"(:537) | 아니오 |
| M4 | 노드를 고정한 VM 켜기 `starts_on` | `vms.rs:232` | CPU·NUMA만 | 아니오 |
| M5 | 라이브 마이그레이션 대상 | `vms.rs:2820`(`start_migration_warned`) | M1 < `vm_small_mib` → 409 `no_capacity` | 예 |
| M6 | 메모리 핫플러그 | `vms.rs:2417-2433` `check_hotplug_memory` | M1 − 지금 크기 | 예 |
| M7 | 비우기(유지보수) 대상 | `tasks/drain.rs:405,454` `pick_target` | M2 < `vm_small_mib` | 예 |
| M8 | 균형 조정 옮기기 | `balance.rs:463,478` `target_ok`, 값은 :819 `slots.total − slots.allocated` | **노드 메모리 전체**(:255 `status.memory_mib`) − `allocated_mib`(hugepages VM 포함) | 예 |
| M9 | 균형 조정 규칙 바로잡기 | `balance.rs:686-691` | **노드 메모리 전체** − `allocated_mib` ≥ `spec.memory_mib` | 예 |
| M10 | 되돌아가기(failback) | `balance.rs:951` `awaits_failback` | M1 | 예 |
| M11 | 최적 배치 권고 적용 재검사 | `placement_api.rs:206` | **노드 메모리 전체** − `allocated_mib` → `target_ok` | 예 |
| M12 | HA 복구 `recovery_pick`·`pick` | `ha.rs:1763`, `ha.rs:1656`, 호출 :1295 | M2로 순서만 | 아니오 |
| M13 | HA 미리 고르기·N+1 `failure_outcome` | `simulate.rs:78`(호출 `ha.rs:557`, `simulate_api.rs:467,876`) | M12와 같음, 뒤 상태 `overcommitted` = Σ`vm_small_mib` > 보통 메모리(:166-175) | 아니오(표시만) |
| M14 | HA 용량 예약 `ha_capacity`·`reserve_check`·`ha_room` | `scheduler.rs:991,1017,1028` | **노드 메모리 전체** 합, `allocated_memory_mib`(hugepages 포함) 합 | 예(HA VM 켜기, 409 `ha_capacity`) |
| M15 | 시뮬레이션 "VM 더하기" | `simulate_api.rs:673,689` | M14 + M3 | M14만 |
| M16 | `/vm-checks` 켤 노드 예상 | `vm_checks.rs:444-455` `start_node` | M3 | 아니오 |
| M17 | VMware 이전 사전 확인·받아들이기 | `vmware_migrations.rs:625` `check_planned` → M16, :722 `admit` | M16 | 아니오 |
| M18 | 복제·복원·템플릿 배포 켜기 | `tasks/clone.rs:438-451` `start_node` | `node_fits`(메모리 안 봄) 또는 `schedule` | 아니오 |
| M19 | DR 실행의 켜기 | `dr/scheduler.rs:782-806` → `vms::vm_action` "start" | M3·M4 | 아니오 |
| M20 | 부하 점수의 메모리 몫 | `score.rs:253` | `allocated_mib`(hugepages 포함) ÷ 노드 메모리 전체 | 점수만 |
| M21 | 배치 상태 판 | `placement_board.rs:125` | `allocated_mib`, 분모 노드 메모리 전체 | 표시 |
| M22 | 용량 보기 `GET /capacity` | `orbivisor-types/src/capacity.rs:313-360` | **`status` 기준**(`placed_on` :26 — QEMU가 뜬 단계), `overcommit` = 공유 vCPU ÷ 공유 스레드, 보통 할당 ÷ 보통 메모리 | 표시 |
| M23 | 예측 기준 | `forecast.rs:414-436`(types) | 보통 메모리 100 %, vCPU = 공유 스레드 × `vcpu_ratio` | 표시·경보 |
| M24 | 용량 경보 | `alerts/engine.rs:1254-1281`(`capacity_runway`), `ha_capacity_insufficient` = M13 판정 | M23·M13 | 경보 |
| M25 | 웹 | `physical/capacity.ts:12,94`, `dashboard/texts.ts:40-55`, `CapacityWidget.tsx:66`, `ResourcesWidget.tsx:570-600`, `NodesOverview.tsx:182-215`, `MeterFacts.tsx:29` `AllocValue`(분모를 prop으로) | 분모 = 물리 | 표시 |

드러난 어긋남(이 계획이 함께 고친다 — 비율이 들어오면 모두 같은 함수):
- **분모가 둘이다**: M8·M9·M11·M14·M20·M21은 노드 메모리 **전체**(hugepages 풀 포함)와 hugepages VM 포함 할당을, 나머지는 보통 메모리끼리 견준다.
  hugepages 풀이 큰 노드에서는 균형 조정이 "자리 있음"이라 고른 대상을 마이그레이션(M5)이 409로 거절할 수 있다.
- **"켜진 VM"이 둘이다**: 배치(M1~M21)는 `spec`(켜기로 된 것, 막 켜는 중 포함), 용량 보기(M22)는 `status`(QEMU가 뜬 것)를 센다. 켜기 직후·끄기 직후
  잠깐 다르다.
- **처음 놓기·켜기·HA·복제·DR은 메모리를 막지 않는다**(M3·M4·M12·M18·M19) — 옮기기만 막는다(M5·M7~M11). 켤 때 넘치게 놓은 뒤 옮기지 못하는 일이 생긴다.

## 2. 조사 — VMware·Proxmox·OpenStack은 어떻게 하나

| 제품 | CPU | 메모리 | 한도를 넘으면 |
|---|---|---|---|
| **vSphere** | 고정 한도 없음, 일반 지침은 작업 부하 따라(공식 "4:1"은 없음 — 1:1에서 시작, 호스트 CPU 80 % 이하·준비 시간으로 판단). DRS 고급 옵션 "CPU Over-Commitment": `MaxVcpusPerClusterPct` **0~500 %**(클러스터 vCPU:pCPU), `MaxVcpusPerCore` **0~32**(호스트, 6.5 U2부터 1:1부터). 7.0 문서는 이 옵션이 더는 화면에 없다고 적는다 | 페이지 공유(TPS)·벌룬·압축·호스트 스왑으로 되찾으며 오버커밋. DRS `MaxHostMemOvercommitPct`(호스트의 쓸 수 있는 메모리 — 커널·예약 뺀 것 — 대비 %, 0 = 오버커밋 끔). HA 승인 제어는 예약 기반으로 **켜기**를 막음 | `MaxVcpusPerClusterPct`를 넘으면 **켜기가 막힘**("exceeded the limit on the host"), DRS가 옮김 |
| **Proxmox VE** | 비율 설정 없음(무제한) | 비율 설정 없음. KSM(기본 켬)·벌룬(VM마다)·Linux 지연 할당에 기댐 | 막지 않음 — 넘치면 호스트 OOM |
| **OpenStack Nova** | `cpu_allocation_ratio` — 예전 기본 **16.0**, Stein에 `initial_cpu_allocation_ratio`(16.0), **Antelope(27.0.0)부터 4.0** | `ram_allocation_ratio` — 예전 **1.5**, Antelope부터 **1.0** | 배치(Placement)가 용량 = (전체 − 예약) × 비율로 막음, 켜진·놓인 인스턴스가 할당을 잡음 |

근거:
- Nova 스케줄링 문서(기본값과 Antelope 변경): <https://docs.openstack.org/nova/latest/admin/scheduling.html>
- vSphere DRS CPU 오버커밋 옵션 범위와 켜기 막힘: <https://vcdx200.uw.cz/2018/01/vsphere-65-drs-cpu-over-commitment.html>,
  Broadcom KB 344239(클러스터 최대 vCPU = 전체 pCPU × 비율 ÷ 100): <https://knowledge.broadcom.com/external/article/344239/the-total-number-of-virtual-cpus-present.html>,
  vSphere 7.0 자원 관리(옵션 화면에서 빠짐): <https://docs.vmware.com/en/VMware-vSphere/7.0/com.vmware.vsphere.resmgmt.doc/GUID-755AB944-F3D0-43DD-82CD-8CDDDF8674E8.html>
- `MaxHostMemOvercommitPct`: <https://knowledge.broadcom.com/external/article/319787/drs-advanced-option-maxhostmemovercommit.html>
- vSphere 메모리 되찾기 넷(TPS·벌룬·압축·스왑)과 "호스트 스왑까지는 가지 말 것": vSphere 8.0 성능 모범 사례
  <https://vmware.com/docs/vsphere-esxi-vcenter-server-80-performance-best-practices>, 메모리 관리 백서 <https://www.vmware.com/docs/mem-mgmt-vsphere5-perf>
- vCPU:pCPU 지침(정적 비율로는 KPI를 못 맞춤, 1:1 시작): <https://blogs.vmware.com/cloud-foundation/2025/06/04/vcpu-to-pcpu-ratio-guidelines/>
- Proxmox 동적 메모리(KSM·벌룬): <https://pve.proxmox.com/wiki/Dynamic_Memory_Management>, KSM: <https://pve.proxmox.com/wiki/Kernel_Samepage_Merging_(KSM)>
- RHEL vCPU 오버커밋(작업 부하 따라, 운영 전 시험): <https://docs.redhat.com/en/documentation/red_hat_enterprise_linux/10/deploy-vcpu_overcommitment>

### 2.1 값을 정함 — 앞서 보인 값 그대로

- **CPU 기본 ×4.0**: Nova가 오랜 16.0에서 2023년(Antelope)에 4.0으로 내렸다 — "설정 가능한 비율 + 기본값" 모델에서 지금 업계 기본이다. 지금 웹의
  주의 선(`CPU_OVERCOMMIT_LIMIT`)과 예측 기본(`DEFAULT_VCPU_RATIO`)도 4다 — 바꾸지 않으면 화면·예측의 뜻이 그대로 이어진다.
- **CPU 최대 ×16.0**: Nova의 옛 기본(그 위로는 일반 서버 작업 부하에서 쓰지 않음), ESXi의 코어당 vCPU 상한 32의 절반. vSphere 클러스터 옵션(최대 500 %)보다
  넉넉해 VDI·개발·시험 클러스터를 막지 않는다. 더 키울 까닭(예: 경량 VM 수천)은 비율이 아니라 VM 크기를 줄일 일이다. 공유 vCPU는 넘쳐도 느려질 뿐
  죽지 않으므로 상한을 Nova 옛 기본에 둔다.
- **CPU 최소 ×1.0**: 1 아래("공유 스레드보다 적게 내줌")는 전용 CPU(`host_resources.dedicated_cpus`)와 예약 CPU가 할 일이다 — 두 장치를 같은 뜻으로 겹치지 않는다.
- **메모리 기본 ×1.0**: Nova도 Antelope에서 1.5 → 1.0으로 내렸다. Orbivisor에는 메모리를 되찾는 장치(벌룬·KSM·압축·호스트 압박 지표)가 **없다** —
  넘치면 Linux OOM 킬러가 다른 VM의 QEMU를 죽인다. vSphere가 오버커밋을 견디는 까닭(TPS·벌룬·압축)이 우리에게는 없다.
- **메모리 최대 ×1.5 + 명시 확인**: Nova의 옛 기본. 게스트가 잡은 메모리를 다 건드리지 않는 개발·시험 VM(Linux 지연 할당 — Proxmox가 벌룬 없이 기대는 것)에서는
  실제로 쓸 데가 있다. ×1.0을 넘기려면 "되찾는 장치가 없어 넘치면 VM이 강제 종료될 수 있음"을 안다는 확인을 받고 누가·언제 확인했는지 남긴다(§4.3).
- **메모리 최소 ×0.5**: 1 아래는 쓸모가 있다 — 보통 메모리(`small_memory_mib`)에는 호스트 OS·QEMU 자체 몫이 빠져 있지 않으므로 ×0.9처럼 호스트 여유를 남기는 데
  쓴다(vSphere `MaxHostMemOvercommitPct`도 "커널·예약을 뺀" 메모리 기준이다).
- 값은 **백분율 정수**로 저장한다(`cpu_pct` 100~1600, `memory_pct` 50~150, 1 단위) — Raft에 부동소수를 두지 않고 vSphere 옵션처럼 %로 읽힌다. 화면·CLI는
  "×4.0", "4배"로 보인다.

## 3. 뜻 (설계 물음 1)

### 3.1 할당 가능

노드 `n`, 실효 비율 `c`(CPU %)·`m`(메모리 %)(노드 덮어쓰기가 있으면 그것, 없으면 클러스터 값):

```
공유 스레드(n)     = threads − reserved − dedicated            # capacity.rs:314와 같은 셈
할당 가능 vCPU(n)  = floor(공유 스레드 × c / 100)
보통 메모리(n)     = small_memory_mib(n)                       # 노드 메모리 − hugepages 풀
할당 가능 메모리(n) = floor(보통 메모리 × m / 100)  MiB
```

- **오버커밋하지 않는 것**: 전용 CPU(`numa_fits`가 정확히 셈 — 비율 무관), hugepages(풀에서 페이지 단위), 예약 CPU. 전용 VM의 vCPU와 hugepages VM의 메모리는
  위 몫에 들지 않는다(지금 `vm_small_mib`·`vcpus_shared`와 같음).
- 공유 스레드가 0이면 할당 가능 vCPU 0 — 공유 VM은 그 노드에 놓지 못한다(지금은 놓임 — 설정한 클러스터에서만 바뀜, §6).
- `floor`: 32.0 → 32, 8 × 1.25 = 10. 메모리 MiB 내림. 시험은 경계(정확히 한도 = 들어감, 1 넘음 = 막힘).

### 3.2 무엇을 세나 — **켜기로 된 VM만**(채택) vs 만든 모든 VM

- **채택: 켜기로 된 VM**(`spec.power == Running` && `spec.node`, `Assign`을 따름, 마이그레이션 중이면 원본·대상 둘 다 — `placement::occupied`). VM 하나의 몫은
  - vCPU: 공유 정책이면 `max(spec.cpu.vcpus(), 도는 하드웨어의 vCPU)`, 전용이면 0
  - 메모리: `vm_small_mib`(지금 그대로 — hugepages면 0, 아니면 스펙과 도는 크기 중 큰 것)
- 까닭: vSphere(켜기 막힘·HA 승인 제어)·Nova(배치가 놓인 인스턴스의 할당을 잡음)·Proxmox(켤 때 메모리) 모두 **꺼진 VM은 물리 자원을 쓰지 않는다**고 본다. 꺼진
  VM까지 세면 "VM을 만들어 두고 번갈아 켜기"(시험·DR 대기 VM)가 한도에 막히고, DR 대기 VM(계획 76)이 많은 클러스터는 쓸모없는 한도가 된다. 지금 배치 셈
  (M1·M2)이 이미 이 뜻이므로 "1.0이면 지금과 같은 답"이 성립한다.
- 꺼진 VM은 **켤 때** 한도를 본다 — 켜기가 409 `overcommit_cpu`·`overcommit_memory`로 막힐 수 있다는 것을 화면이 미리 알린다(§7.3 "모두 켜면 넘음").
- **용량 보기도 같은 셈으로**: `GET /capacity`에 이 셈(`committed`)을 새 칸으로 더한다(§5.1). `status` 기준의 `vcpus_allocated`·`allocated_mib`(M22)은 옛 칸으로
  남기되 화면의 한도 줄은 새 칸을 쓴다 — 두 "실행 중"이 화면에 함께 나오지 않게.

### 3.3 대시보드 문구 — 뜻에 맞춤

대시보드 2차는 "할당" = 만든 모든 VM(`vcpus_defined`·`defined_mib`, 중립색), "실행 중" = 켜진 VM(위험색)으로 정했다. 한도는 켜진 VM에 걸리므로 **분모(할당 가능)는
켜진 VM 줄에 붙는다**. 권고(§11 물음 1):

| 줄 | 값 | 예 |
|---|---|---|
| **할당**(한도가 있는 줄, 주의·위험색) | 켜기로 된 VM ÷ 할당 가능 | `할당 3 / 32 vCPU (물리 8 × 4배)`, `할당 12 / 16 GiB (물리 16 GiB × 1배)` |
| **만든 VM 전체**(중립) | 만든 모든 VM(꺼진 것 포함) | `만든 VM 전체 40 vCPU · 모두 켜면 한도를 넘음` |

즉 "할당"이라는 말을 **한도에 걸리는 수**에 준다(주인이 보인 예 "할당 3 / 32 vCPU (물리 8 × 4배)"와 같음). 꺼진 VM을 포함한 수는 "만든 VM 전체"로 이름을 바꾼다.
한도가 없는(옛 동작) 클러스터는 지금 화면 그대로다(분모 = 물리, `CPU_OVERCOMMIT_LIMIT` 주의 선).

## 4. 설정 (설계 물음 4·7)

### 4.1 모양 — `SettingsSpec.overcommit`(채택) vs 따로 둔 싱글턴 종류 vs `NodeSpec` 칸

```rust
// orbivisor-types/src/overcommit.rs
#[serde(deny_unknown_fields)]
pub struct OvercommitSettings {
    pub cpu_pct: u16,                         // 100..=1600
    pub memory_pct: u16,                      // 50..=150
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_ack: Option<MemoryRiskAck>,    // memory_pct 또는 어느 노드든 > 100이면 있어야 함
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nodes: BTreeMap<Uuid, NodeOvercommit>,// 노드별 덮어쓰기
}
pub struct NodeOvercommit { pub cpu_pct: Option<u16>, pub memory_pct: Option<u16> }
pub struct MemoryRiskAck { pub by: String, pub at: Timestamp, pub max_pct: u16 }
// SettingsSpec { …, #[serde(default, skip_serializing_if = "Option::is_none")] pub overcommit: Option<OvercommitSettings> }
```

- **설정 칸(채택)**: 계획 73 `history`·계획 76 `dr_max_parallel`과 같은 길이다 — `PATCH /settings`가 기능 상수를 모든 노드가 알 때만 받는다(409 `cluster_upgrading`).
  비밀이 아니고(`cluster.read`에 보여도 됨), 설정 이력·감사·선언형(`declarative/kinds/settings.rs`)을 그대로 얻는다. 계획 84 AI가 싱글턴 종류를 고른 까닭(키가
  `GET /settings`에 섞임)은 여기 없다.
- **노드 덮어쓰기도 설정 안에(채택) vs `NodeSpec` 칸**: `NodeSpec`도 `deny_unknown_fields`이고(`node.rs:19`) 노드 등록이 스펙을 다시 쓴다 — 칸을 더하면 섞인
  판에서 옛 노드가 노드 목록을 풀지 못한다. 설정 한 곳에 두면 클러스터 값과 덮어쓰기가 **한 리비전에 원자적으로** 바뀌고 미리 보기·감사가 하나다. 지운 노드의
  항목은 읽을 때 무시하고 다음 설정 쓰기와 노드 지우기(`cluster.rs:805` `delete_node`)가 걷어 낸다.
- 위트니스 노드에는 덮어쓰기를 받지 않는다(400 — VM을 돌리지 않음).

### 4.2 검증

| 칸 | 범위 | 어기면 |
|---|---|---|
| `cpu_pct`(클러스터·노드) | 100~1600 | 400 `invalid_overcommit`("CPU ratio must be between 1.0 and 16.0") |
| `memory_pct`(클러스터·노드) | 50~150 | 400 `invalid_overcommit` |
| 메모리 > 100(어디든) | `acknowledge_memory_risk: true`가 요청에 있거나, 이미 있는 확인의 `max_pct` 이상이 아님 | 409 `memory_risk_unacknowledged` |
| `nodes` 키 | 있는 노드, 위트니스 아님 | 400 |

상한·하한은 `orbivisor-types`의 상수(`MAX_CPU_PCT = 1600` …)이고 웹·CLI·OpenAPI(`minimum`·`maximum`)가 같은 값을 쓴다.

### 4.3 메모리 위험 확인 (×1.0 초과)

- 누가: 설정을 쓸 수 있는 사람(루트 `cluster.admin` — 지금 `PATCH /settings`와 같음). 노드 덮어쓰기도 같다.
- 어떻게: 요청 `PATCH /settings { overcommit: {…}, acknowledge_memory_risk: true }`. 서버가 `memory_ack = { by: 주체 이름, at, max_pct: 이번 최대 메모리 % }`를 적는다.
  나중에 `max_pct`보다 더 올리면 다시 확인해야 한다. 모든 메모리 %가 100 이하가 되면 `memory_ack`을 지운다.
- 기록: 감사 줄 `settings.update`의 설명에 "memory overcommit ×1.3 acknowledged by alice"(계획 79 감사 설명 꼴), 설정 이력(계획 73)에 그대로 남는다.
- 웹: 메모리 칸이 1.0을 넘으면 경고 상자(되찾는 장치 없음·OOM 위험·권장 용도)와 체크 상자 "위험을 알고 적용합니다"가 나와야 저장 막대가 켜진다. CLI는
  `--acknowledge-memory-risk` 없이 거절.

### 4.4 업그레이드한 클러스터의 기본값 — **조용히 바꾸지 않는다**

- `overcommit`이 **없으면(None) = 옛 동작**: 공유 vCPU 한도 없음, 메모리는 지금 막는 곳(M5~M11·M14)만 지금 셈 그대로. 이 판의 모든 응답·결정이 지금과 같다(동치 시험).
- **새 클러스터**는 ×4.0·×1.0으로 시작한다: 클러스터를 만드는 노드(`orbivisord` bootstrap — 이 판, 그때 유일한 노드)가 처음 설정에
  `overcommit = {cpu_pct: 400, memory_pct: 100}`과 표지 `status.created_with_overcommit_defaults`를 **한 번에** 쓴다(리뷰 I4). 업그레이드한
  클러스터는 이 길을 지나지 않으므로 VM이 없어도(DR 대기·템플릿만·비운 실험실) 기본값을 받지 않는다. 만든 뒤 다시 쓰는 곳이 없어 사람이 끈
  것(`overcommit: null`)이 되살아나지 않는다 — 표지가 있고 설정이 없으면 "끈 것", 표지가 없으면 "한 번도 켜지 않은 것"이다.
  (처음 구현은 리더가 "템플릿 아닌 VM이 없으면" 기본값을 썼다 — 비어 있는 업그레이드 클러스터를 새 것으로 오인하고 사람의 `null`과 겨뤄 바꿨다.)
- 업그레이드한 클러스터에는 **권유**: 설정 화면 맨 위와 대시보드 용량 카드에 "오버커밋 한도가 꺼져 있습니다 — 추천값(CPU ×4, 메모리 ×1)을 적용하면 어떻게 되는지
  보기" 한 줄. 누르면 미리 보기(§5.2)가 "노드 svc02가 바로 초과(vCPU 40 / 32) — 지금 도는 VM은 그대로, 새 켜기만 막힘"처럼 보인다.
- 견준 길: (a) 업그레이드 때 ×4를 바로 적용 — 이미 4배를 넘은 노드에서 다음 켜기·HA 복구가 갑자기 막힌다(조용한 동작 변화), (b) "넘는 노드가 없으면 적용" —
  같은 판이 클러스터마다 다르게 굴어 지원이 어렵다. 그래서 새 클러스터만 자동, 나머지는 사람이 미리 보고 켠다.

## 5. 서버

### 5.1 하나의 셈 (`orbivisor-types/src/overcommit.rs` + `orbivisor-api/src/scheduler.rs`)

```rust
pub struct Limits { settings: Option<OvercommitSettings> }      // Inventory::load가 설정에서 읽어 둠(inv.limits)
pub struct Allocatable { pub vcpus: u32, pub memory_mib: u64, pub cpu_pct: u16, pub memory_pct: u16, pub source: Source /* cluster|node */ }
pub fn allocatable(node: &Node, s: &OvercommitSettings) -> Allocatable           // 순수, 위 §3.1
pub fn vm_shared_vcpus(vm: &Vm) -> u32                                              // §3.2
// scheduler.rs
pub struct Room { pub vcpus: i64, pub memory_mib: i64, pub allocatable: Option<Allocatable> }
impl Inventory { pub fn room(&self, node: &Node, skip: &[Uuid], assign: &Assign) -> Room }
pub enum Admission { Normal, Failover }                                            // §5.3
fn room_fits(inv, spec_or_vm, node, skip, assign, admission) -> Result<(), RoomRefusal>
```

- `room`이 M1·M2·`allocated_mib`의 **유일한** 셈이 된다: 한도가 없으면 지금 셈(메모리 = 보통 메모리 − Σ`vm_small_mib`, vCPU = 무한)을 그대로 돌려주고, 있으면
  할당 가능 − 켜기로 된 VM 몫이다. `Assign::indexed`의 표(`Sums`)에 공유 vCPU 합을 더해 큰 클러스터의 미리 고르기 비용을 지금과 같게 둔다(계획 81 규모 시험 그대로).
- **M8·M9·M11·M14·M20·M21의 "노드 메모리 전체" 분모**: 한도가 있으면 할당 가능 메모리(보통 메모리 기준)로 바꾼다. 한도가 없으면 지금 셈 그대로(동치). 어긋남을
  고치는 것도 설정을 켠 클러스터에서만 일어나 옛 동작의 **결정**(배치·막음·HA·균형 조정·비우기)은 같다. 응답은 선택 칸이
  더해진다(`limits`·`overcommit_suggested`·`ratio_source`·`memory_ratio` 등 — 옛 칸의 값·뜻은 그대로, 리뷰 M5).
- `fits`(노드 조건)에 `room_fits`를 **넣는다**(한도가 있을 때만). 그래서 `schedule_with`·`candidates_with`·`vm_fits`·`node_fits_with`·`migration_fits_with`·
  `replica_*_fits`·`blocked`가 모두 한도를 본다 — 부르는 곳(M3~M19)을 하나씩 고치지 않아도 같은 답이 된다. 지금 따로 메모리를 보던 곳(M5·M6·M7·M10·M8 `target_ok`)은
  `room` 하나를 부르도록 바꾸고 따로 셈을 지운다.
- 거절 까닭(사람 말, `/vm-checks`·409 본문·HA 이유에 같은 글): `node "svc02" has 4 of 32 allocatable vCPUs left (8 threads × 4.0); VM "db" needs 8` /
  `node "svc02" has 2048 of 16384 MiB allocatable memory left (16384 MiB × 1.0); VM "db" needs 4096`. 코드: 409 `overcommit_cpu`·`overcommit_memory`
  (`ScheduleError::NoNode`의 노드별 까닭에 들어가 `no_node` 응답의 `details.nodes[]`로도 보임).

### 5.2 끝점

- `GET /settings` — `overcommit` 칸(없으면 없음).
- `PATCH /settings { overcommit: {cpu_pct, memory_pct, nodes} | null, acknowledge_memory_risk? }` — 기능 `overcommit`(검증보다 먼저 409 `cluster_upgrading`),
  `null`은 옛 동작으로(되돌리기). 노드 하나의 덮어쓰기는 `overcommit.nodes.{id}` 병합(`null`이면 지움) — 웹 노드 상세가 이것만 보낸다.
- `POST /overcommit/preview`(루트 `cluster.read`, 쓰지 않음) — 바디 = 제안 `OvercommitSettings`(없으면 추천값). 노드마다 `{node, before: Allocatable|null,
  after: Allocatable, committed: {vcpus, memory_mib}, over_after: {cpu, memory}}`, 합, "바로 초과가 되는 노드", HA N+1 판정 전·후(§5.4 같은 함수). 웹 저장 막대의
  "할당 가능 vCPU 8 → 32"와 권유 미리 보기가 이것을 쓴다.
- `GET /capacity` — 노드마다 `limits?: {cpu_pct, memory_pct, source, vcpus_allocatable, memory_allocatable_mib, vcpus_committed, memory_committed_mib,
  over_cpu, over_memory}`, 합(`totals.limits`, 온라인 노드). 선택 칸 — 옛 노드 답에는 없음, 한도가 없으면 없음. `overcommit`(비율 칸)의 뜻은 그대로.
- `GET /forecast` — `vcpu_ratio` 질의의 **기본값이 설정 값**이 된다(노드마다 실효 CPU %, 클러스터는 노드 기준의 합). 질의를 주면 지금처럼 "만약 이 비율이면"
  (범위는 호환을 위해 지금 그대로 0 초과~`MAX_VCPU_RATIO` 64 — "만약"은 설정 상한과 따로 묻는 것이다. 응답의 `vcpu_ratio`에 쓴 값을 적는다). 메모리 할당 기준(`memory_mib`)은 보통 메모리 × 메모리 %. 한도가 없으면 지금 그대로(4.0, ×1.0). 응답에 `ratio_source:
  settings|query|default`.
- 용량 경보 `capacity_runway`는 질의 없이 부르므로 설정 값을 따른다(`alerts/engine.rs:1281`의 `DEFAULT_VCPU_RATIO`를 `None` = 설정으로).

### 5.3 막는 곳과 넘을 때 (설계 물음 2)

| 곳 | 한도가 있으면 | 넘을 때 |
|---|---|---|
| 만들기(켜진 채)·켜기 `prepare_with`·`vm_action start`(M3) | `fits`에 든 `room_fits` | 다른 노드를 고름, 아무 데도 없으면 409 `no_node`(노드별 까닭에 한도 글) |
| 노드를 고정한 켜기(M4 `starts_on`) | `room_fits` 더함 | 꺼진 VM이면 지금처럼 다른 노드를 고르고(“고정 노드가 켤 수 없으면 켤 수 있는 노드로” 규칙 그대로), 없으면 409 `overcommit_*` |
| 라이브 마이그레이션(M5) | `migration_fits`가 봄 | 409 `overcommit_*`(지금 `no_capacity` 대신 — 웹 `i18n/errors.ts`에 두 코드, 옛 `no_capacity`도 남김) |
| vCPU·메모리 핫플러그(M6, 새로 vCPU) | `room` | 409 `overcommit_*` |
| 비우기(M7) | `migration_fits_with`·`room` | 그 VM은 남고 비우기 Task가 까닭을 적음(지금 메모리 모자람과 같은 길) |
| 균형 조정·되돌아가기·권고 적용(M8~M11) | `room` | 그 옮기기를 고르지 않음 |
| 복제·복원·템플릿 배포 켜기(M18) | `node_fits`/`schedule` → `fits` | Task 실패, 까닭 |
| DR 실행(M19) | `vm_action` 그대로 | 그 VM 결과 실패 + 까닭(DR 보고서) |
| VMware 이전(M17) | `/vm-checks` → 막힘이 아니라 **경고**(꺼진 채 들여오므로 — 켤 때 막힘) | `admit`은 지금처럼 경고를 적음 |
| `/vm-checks`(M16) | 켤 노드 예상이 없으면 경고 `overcommit` + 사람 말 까닭(“어느 노드에도 vCPU 8개 자리가 없음 — 가장 여유 있는 svc01: 4 / 32 남음”) | 경고 |
| HA 용량 예약(M14) | 용량 = HA 대상 노드의 **할당 가능 메모리** 합, 예약 = 큰 노드 N대의 할당 가능 메모리 | 409 `ha_capacity`(그대로) |
| **HA 복구(M12·M13)** | `Admission::Failover`: CPU 비율은 보지 않되 **최대 ×16**까지, 메모리는 **max(설정, ×1.0) × 보통 메모리**까지 | 놓을 곳이 없으면 `Pick::NoNode`(까닭 "no node has memory room even for a failover restart"), 경보·HA 대비에 보임 |

**HA는 비상으로 비율을 넘어도 되나 — 권고: CPU는 넘어도 됨, 메모리는 물리까지.**
- CPU: 공유 vCPU가 넘치면 느려질 뿐이다. 장애 중에는 "느리게라도 켜짐"이 "안 켜짐"보다 낫다(vSphere도 HA 재시작은 DRS 비율 옵션보다 HA 정책을 따른다).
  그래도 상한 ×16(설정할 수 있는 최대)에서 멈춘다 — 끝없는 쏠림을 막는다.
- 메모리: 되찾는 장치가 없으므로 보통 메모리(×1.0)를 넘겨 켜면 호스트 OOM이 **이미 살아 있던 VM**을 죽인다 — 복구가 장애를 넓힌다. 그래서 비상 천장은
  `max(설정 %, 100 %)`: ×0.9로 여유를 둔 클러스터는 장애 때 그 여유를 쓰고, ×1.3을 확인한 클러스터는 ×1.3까지.
- 동작 변화(설정을 켠 클러스터만): 지금 HA는 메모리가 넘쳐도 켠다(§1 M12). 한도를 켜면 물리를 넘는 복구는 하지 않는다. 그 VM은 HA 대비(N+1)·
  `ha_capacity_insufficient` 경보에 **미리** "못 켬"으로 나오므로(같은 함수) 장애 전에 안다. 옛 동작 클러스터는 그대로.
- 시뮬레이션(M13·M15)·N+1도 `Admission::Failover`로 같은 함수를 돈다 — `SimNodeAfter.overcommitted`의 뜻은 "설정 비율을 넘음(비상으로 허용됨)",
  `oom_risk`는 그대로(지금 사용 + 옮겨 온 RSS 추정 > 보통 메모리).

### 5.4 비율을 지금 할당 아래로 낮추기 (설계 물음 3)

- 받는다(막지 않는다). 도는 VM은 **절대 건드리지 않는다** — 옮기지도 끄지도 않는다. 새 켜기·옮겨 오기·핫플러그만 막힌다.
- 그 노드는 `limits.over_cpu`/`over_memory`(용량 보기), 대시보드 노드 카드·표의 "초과" 꼬리표, 노드 표 "문제만" 거르기의 `overcommit` 문제(지금 웹 셈을 서버 값으로).
- 경보 조건 `overcommit_exceeded { resource: cpu|memory|any }`(노드 경보, 리더 평가, `for_secs` 기본 300) — 기본 규칙 하나를 기능 `overcommit`과 함께 한 번 깐다
  (계획 81의 `capacity_defaults_installed`와 같은 표지 꼴 `status.alerts.overcommit_defaults_installed`).
- 저장 막대·미리 보기가 "이 값으로 낮추면 svc02가 바로 초과(40 / 32) — 지금 도는 VM은 그대로, 새 켜기만 막힘"을 보인다.
- 균형 조정기가 초과 노드에서 VM을 **빼내는** 것은 하지 않는다(범위 밖 — vSphere DRS는 함. §10 후속). 초과 노드로는 옮기지 않는다(위 `room`).

## 6. 섞인 판·데이터 형식 (설계 물음 7)

- 기능 상수 `overcommit`(`FEATURES` 끝, `HARDWARE_HEALTH` 뒤 — 계획 84가 먼저 합쳐지면 그 뒤): 설정 칸 `overcommit`, `POST /overcommit/preview`,
  `GET /capacity`의 `limits`, 경보 조건 `overcommit_exceeded`. 쓰기는 모든 노드가 알 때만(409 `cluster_upgrading`). 미리 보기는 온라인 노드가 모두 알 때만.
- 막는 판정은 **설정이 있을 때만** 켜진다 — 설정은 모든 노드가 새 판일 때만 쓰일 수 있으므로, 옛 노드가 리더·API인 동안 한도가 반쯤 지켜지는 일이 없다.
  업그레이드 중에는 모든 노드가 옛 동작이다(동치 시험).
- `SettingsSpec`·`AlertCondition`이 `deny_unknown_fields`/태그 열거라 설정을 쓴 뒤 옛 판으로 되돌리기는 지원하지 않는다 — 계획 73(`history`)·76(`dr_max_parallel`)·
  81(용량 경보)과 같은 알려진 제한. `PATCH /settings {overcommit: null}`과 경보 규칙 지우기로 되돌린 뒤 내릴 수 있다(문서).
- `data-format.txt`: 같은 번호(1)로 새 지문 + 설명 줄("계획 86: 설정 overcommit·경보 조건 overcommit_exceeded·용량 응답 limits — 기능 상수 overcommit 뒤라
  섞인 판에서 쓰이지 않음 → 같은 번호").
- 선언형(`declarative/kinds/settings.rs`)·Terraform: `overcommit` 칸을 그대로 담는다. 선언형으로 메모리를 지금 확인한 %보다 올리려면 Settings 문서에 주석
  `orbivisor.io/acknowledge-memory-risk: "true"`(이력 되돌리기는 요청의 `acknowledge_memory_risk: true`) — 없으면 그 단계가 막힌다(`memory_risk_unacknowledged`).
  매니페스트에 적힌 `memory_ack`은 확인이 아니다. 확인은 적용하는 주체의 것으로 적고, 적용·되돌리기 요청과 단계의 감사 줄에 같은 말(`memory overcommit ×1.3
  acknowledged by alice`)이 남는다(리뷰 I5).

## 7. CLI·웹 (설계 물음 6)

### 7.1 CLI (`orbivisorctl`)

- `oplctl settings set overcommit.cpu=4 overcommit.memory=1.0` (지금 `settings set key=value` 꼴, `cli.rs:4236-4295`), `overcommit=off`(옛 동작),
  `--acknowledge-memory-risk`.
- `oplctl node overcommit <node> --cpu 8 | --memory 0.9 | --reset`(설정의 `nodes` 병합).
- `oplctl overcommit preview [--cpu 4 --memory 1.0]` — 노드 표(지금 할당 / 할당 가능 전 → 후, 초과).
- `oplctl capacity`·`node show`가 "vCPU 할당 3 / 32 (물리 8 × 4.0, 클러스터 값)"을 보인다.

### 7.2 설정 화면 (`web/src/settings`, 새 `OvercommitSection.tsx` — `HaSection` 옆, 줄 + 저장 막대 꼴 `draft.tsx`·`save.ts`)

```
오버커밋 한도                                                     [클러스터 전체]
 CPU      [ 4.0 ]배   공유 CPU 스레드 1개에 vCPU를 몇 개까지 내줄지. 1.0~16.0.
                       vCPU가 넘치면 느려지지만 멈추지 않습니다. 일반 서버 4배, 개발·VDI는 더 높게.
 메모리   [ 1.0 ]배   보통 메모리(hugepages 뺀) 대비. 0.5~1.5.
                       1.0보다 작게 하면 호스트 여유를 남깁니다.
   ⚠ (1.0 초과일 때) 이 판에는 메모리를 되찾는 기능(벌룬·KSM)이 없어, 실제로 넘치면 VM이 강제 종료될 수 있습니다.
     [ ] 위험을 알고 적용합니다
 노드별 덮어쓰기  svc02  CPU 8.0배  ·  [바꾸기] [지우기]                     (노드 상세에서도)
─ 저장 막대 ─ 할당 가능 vCPU 24 → 96 · 메모리 64 GiB → 64 GiB · 바로 초과가 되는 노드 없음 · HA N+1 그대로   [되돌리기] [저장]
```

- 한도가 없으면(옛 동작) 섹션 머리에 권유 상자와 "추천값 넣기"(값만 채움 — 저장 막대의 미리 보기를 보고 저장).
- 저장 막대 문구는 `POST /overcommit/preview` 결과. 초과가 되는 노드가 있으면 노란 줄 "svc02가 바로 초과(40 / 32) — 지금 도는 VM은 그대로, 새 켜기만 막힘".

### 7.3 노드 상세·대시보드·용량

- 노드 상세(`web/src/nodes/NodeDetailPage.tsx`)의 CPU·메모리 칸: `할당 3 / 32 vCPU (물리 8 × 4배)`, 덮어쓴 노드면 "이 노드 8배"와 [바꾸기] 대화상자(값·클러스터 값으로·
  미리 보기 한 줄, 메모리 > 1.0이면 같은 확인).
- 대시보드(`ResourcesWidget`·`NodesOverview`·`texts.ts`·`CapacityWidget`): `AllocValue`의 `total`에 할당 가능, 글에 "(물리 8 × 4배)"(새 i18n 키
  `home.allocOfLimit` — ko "할당 {{used}} / {{limit}} vCPU (물리 {{threads}} × {{ratio}}배)", en "Allocated {{used}} / {{limit}} vCPU ({{threads}} physical × {{ratio}})"),
  `limit` prop은 1(분모가 이미 한도이므로 ×1 넘음 = 초과). 만든 VM 전체 줄은 중립 + "모두 켜면 한도를 넘음"(만든 수 > 할당 가능일 때).
- `CPU_OVERCOMMIT_LIMIT`는 **한도가 없을 때만** 쓰는 옛 주의 선으로 남기고 이름·주석을 그 뜻으로(`LEGACY_CPU_WARN_RATIO`). "문제만" 거르기의 `overcommit`은
  서버 `limits.over_*`가 있으면 그것.
- 용량 예측 탭·시뮬레이션 탭(`web/src/capacity/SimulateTab.tsx`): 비율 입력의 기본값이 설정 값("설정값 4.0 — 바꿔 보기"), 결과의 "못 켬" 까닭에 한도 글.
- 오류 문구(`web/src/i18n/errors.ts`): `overcommit_cpu`·`overcommit_memory`·`memory_risk_unacknowledged`·`invalid_overcommit`.

## 8. 시험 (설계 물음 8)

- **단위(types)**: `allocatable` 표 — 스레드·예약·전용 조합 × 비율 100/125/400/1600, 메모리 hugepages 풀 있음·없음 × 50/100/150, `floor` 경계(한도와 같음 = 들어감, +1 =
  막힘), 공유 스레드 0. `vm_shared_vcpus`(전용 0, 핫플러그로 늘린 도는 vCPU). 검증 표(범위·확인·위트니스·없는 노드).
- **단위(api)**: `room` — 한도 없음이면 지금 `free_memory_mib`·`free_mib`·`allocated_mib`와 **같은 값**(성질 시험: 무작위 Inventory 200개), `Assign::indexed` 표와
  표 없이 센 값이 같음(계획 81 시험 꼴). `fits`가 한도를 보는지, `Admission::Failover`의 CPU ×16·메모리 max(설정, 1.0) 천장.
- **동치**: 설정이 없는 클러스터에서 스케줄러·HA 미리 고르기·균형 조정 계획·비우기 대상·시뮬레이션·예측·용량 응답의 결정과 옛 칸이 지금과 같음 — 응답에는 선택 칸이 더해질 수 있다(기존 시험 전부 그대로 통과 +
  고정 Inventory 몇 개의 스냅샷).
- **API(`crates/orbivisor-api/tests/overcommit.rs`, FakeStorage — CI `check` 잡에 qemu-img 없음)**: 설정 쓰기·검증·확인·감사 줄·이력, 기능 없는 노드가 섞이면 409,
  막는 곳마다 하나씩 — 만들기(켜진 채), 켜기, 고정 노드 켜기(다른 노드로·409), 마이그레이션 409 `overcommit_cpu`, 메모리·vCPU 핫플러그 409, 비우기가 자리 없는 VM을 남김,
  균형 조정이 고르지 않음, 복제 켜기 실패, HA 용량 예약이 할당 가능 기준, `/vm-checks` 경고 글, `POST /overcommit/preview`가 쓰지 않음(리비전 그대로), 비율 낮추기 뒤
  도는 VM 그대로·`limits.over_cpu`·경보 조건 평가, `GET /forecast` 기본 비율 = 설정, 새 클러스터 기본값 설치·VM 있는 클러스터는 표지만.
- **HA**: 3노드 시험(`ha.rs` 시험 꼴) — 한도 ×1.0에서 노드 하나가 죽으면 물리 안에 드는 VM만 켜지고 나머지는 `NoNode` 까닭, CPU는 ×16까지 넘김. 시뮬레이션이 같은 답(같은 함수).
- **웹(vitest)**: 설정 섹션(값·범위·확인 체크 없으면 저장 꺼짐·저장 막대 전→후), 노드 덮어쓰기 대화상자, `AllocValue` 글 "할당 3 / 32 vCPU (물리 8 × 4배)", 한도 없는 클러스터는
  지금 화면 그대로, 오류 문구. e2e(web-it): 설정에서 CPU ×1로 낮춤 → 대시보드 "초과" → 새 VM 켜기 409 문구.
- **실험실(svc01·svc02, Rocky 10 aarch64, TCG)**: (1) 업그레이드 뒤 설정 없음·권유 보임·동작 그대로, (2) 미리 보기 → ×4·×1 저장, 대시보드 분모 바뀜, (3) svc02에
  CPU 덮어쓰기 ×1 → 4 vCPU VM 둘째 켜기가 다른 노드로 감 → 둘 다 덮어쓰면 409, (4) 메모리 ×1.2 — 확인 없이 409, 확인 뒤 감사 줄, (5) HA 노드 끄기 시험은 하지 않는다
  (실험실 2노드 — N+1 판정 화면만 확인), (6) `overcommit=off`로 되돌림.

## 9. 단계(요약 — 자세한 것은 `docs/superpowers/plans/2026-12-03-plan86-overcommit.md`)

86-1 모델·설정 API·CLI → 86-2 하나의 셈과 막는 곳 전부 → 86-3 HA·시뮬레이션·용량·예측·경보·기본값 설치 → 86-4 웹 설정·노드 덮어쓰기 → 86-5 웹 대시보드·용량·
오류 문구 → 86-6 마무리(e2e·문서·데이터 형식·실험실).

## 10. 범위 밖·후속 (설계 물음 9)

- **메모리 되찾기**: virtio-balloon(게스트 최소·최대), KSM(노드별 켜기·통계), 호스트 메모리 압박 지표(PSI `memory.some/full`, 스왑 입출) — 이것이 생기면 메모리 최대를
  올리고 확인 문구를 바꾼다. 그 전에는 ×1.5가 끝이다.
- **동적 비율**(주인의 처음 생각 "동적"): 실제 CPU 준비 시간·steal·메모리 압박을 보고 노드마다 비율을 스스로 조정 — 측정이 먼저다(아래).
- **CPU steal·준비 시간 지표**: 게스트 steal(`/proc/stat` steal은 게스트 안), 호스트 쪽은 vCPU 스레드의 run-queue 대기(`schedstat`) — 지표 기록(계획 60)에 칸 더하기.
- 균형 조정기가 초과 노드에서 VM을 빼내기(vSphere DRS 꼴), VM·폴더별 예약(reservation)·몫(shares), 디스크(스토리지) 오버커밋 비율(씬 프로비전 한도).
- 호스트 메모리 예약(호스트 OS 몫을 따로 떼기) — 지금은 메모리 ×0.9 같은 비율로 대신한다.

## 11. 주인에게 물을 것 (권고 기본값과 함께)

1. **대시보드 "할당"의 뜻**: 한도는 켜진 VM에 걸리므로 "할당 3 / 32 vCPU (물리 8 × 4배)"의 "할당"을 켜진 VM의 수로 하고, 대시보드 2차의 "할당"(꺼진 VM 포함)은
   "만든 VM 전체"로 이름을 바꾼다. **권고: 그렇게 바꾼다**(§3.3). 아니면 "할당"은 그대로 두고 한도 줄을 "실행 할당"이라 부른다.
2. **업그레이드한 클러스터의 기본값**: 권고는 "옛 동작(한도 없음) + 권유 + 미리 보기 뒤 사람이 켬", 새 클러스터만 ×4·×1 자동(§4.4).
3. **HA 비상 허용**: 권고는 "CPU는 ×16까지 넘어도 켬, 메모리는 max(설정, ×1.0)까지" — 한도를 켠 클러스터에서 HA가 물리 메모리를 넘겨 켜던 지금 동작이 바뀐다(§5.3).

### 11.1 결정 (2026-12-03, 주인이 답을 주지 않아 추천안 채택)

1. **결정(추천안 채택)**: "할당"은 켜진 VM ÷ "물리 × 배율"(한도가 걸리는 수), 꺼진 VM을 포함한 수는 따로 "만든 VM 전체"로 보인다.
   API는 둘 다 낸다 — 한도 줄은 86-2의 `Inventory::room`(켜기로 된 VM, 마이그레이션 중이면 원본·대상 둘 다), 만든 VM 전체는
   지금 `GET /capacity`의 `vcpus_defined`·`defined_mib`(대시보드 2차). 웹 문구는 86-5.
2. **결정(추천안 채택)**: 업그레이드한 클러스터는 설정을 저장할 때까지 한도 없음(지금 동작 — 86-2 동치 시험이 지킴) + 권유(86-3·86-4),
   새 클러스터만 ×4.0·×1.0 자동(86-3).
3. **결정(추천안 채택)**: HA 비상 복구는 CPU를 ×16까지 넘겨 켜고, 메모리는 max(설정 %, ×1.0) × 보통 메모리까지 — 비상이
   스스로 물리(×1.0)를 넘기지는 않되, 위험을 확인해 ×1.0을 넘긴 클러스터(×1.3·×1.5)는 평소처럼 그 확인한 비율까지 켠다(리뷰 M1).
   `Admission::Failover`는 86-3. 86-2 사이에는 HA 복구도 노드 조건(`fits`)의 보통 한도를 따른다(한도를 켠 클러스터에서만, 더 보수적).
   꺼진 채 두는 HA VM(`state: stopped`)은 옮겨도 자리를 잡지 않으므로 어떤 한도도 보지 않는다(리뷰 I1 — `Admission::Unlimited`).

### 11.2 구현에서 정한 것 (86-1·86-2)

- 위험 확인 기록 `memory_ack{by, at(유닉스 초), max_pct}` — `at`은 다른 설정 기록과 같은 유닉스 초.
- 한도가 꺼진 채(설정 없음) 노드 덮어쓰기만 보내면 400(클러스터 전체에 추천값이 몰래 켜지지 않게 — 먼저 `overcommit: {}`).
- PATCH의 `nodes.{id}: null` 말고도 두 칸 모두 `null`인 덮어쓰기가 항목을 지운다(OpenAPI 지도 값이 nullable이 되지 않아
  웹 타입은 객체만 보인다).
- 선언형: (리뷰 I5로 바뀜) 매니페스트의 `memory_ack`은 확인이 아니다 — 위의 주석·요청 칸만. 지금 확인이 원하는 %를 덮으면
  서버 칸처럼 지금 것을 넣어 어긋남이 아니다.
- 분모 둘(§1 "드러난 어긋남")은 **한도가 있을 때만** 보통 메모리로 맞췄다: 막는 곳(M8 `target_ok`·M9·M11·M14)은 할당 가능
  메모리(보통 메모리 × 비율)와 보통 메모리 몫(`vm_small_mib`), 사용률(M20 점수·M21 판·균형 조정의 불균형)은 보통 메모리(물리 —
  "사용률은 늘 물리 기준"). 한도가 없으면 지금 셈 그대로.
- 거절 글(영문 API 문구, 웹은 코드로 번역 — 86-5): `node "svc01" has 2 of 32 allocatable vCPUs left (30 used; 8 shared threads × 4.0);
  the VM needs 4 vCPUs`, 메모리는 `… MiB allocatable memory left (… MiB used; … MiB normal memory × 1.0); the VM needs … MiB`.

### 11.3 구현에서 정한 것 (86-3)

- 메모리 비상 천장 = 보통 메모리 × max(설정 %, 100 %): 비상이 스스로 물리(보통 메모리)를 넘기지는 않는다. 위험을 확인해 ×1.3을
  쓰는 클러스터는 평소에도 ×1.3이므로 비상도 ×1.3까지(§5.3 그대로). CPU 천장은 ×16.0(설정 최대라 설정이 그보다 클 수 없다).
- `Failover`는 **죽은 노드의 복구**에만 쓴다(`recovery_pick` — 미리 고르기·N+1·시뮬레이션 포함). 꺼진 채 두는 HA VM은 (리뷰 I1로 바뀜)
  한도를 보지 않는다(`Unlimited` — 자리를 잡지 않으므로).
  살아 있는 노드에서 옮기는 다시 켜기(너무 자주 실패, HA 검사)는 장애가 아니므로 보통 한도다.
- `Admission::Unlimited`는 "한도가 아니었으면 들었나"를 가리는 데(비상 천장에도 들지 않은 VM의 까닭)와 꺼진 채 옮기는 HA VM에 쓴다.
- 용량 보기의 "만든 모든 VM"(`limits.vcpus_defined`)은 스케줄러처럼 `spec.node`로 센다(옛 칸 `cpu.vcpus_defined`는 `status.node`) —
  한도 줄과 같은 노드 기준. 공유 vCPU·보통 메모리 몫(전용·hugepages 빼고)이라 옛 칸과 수가 다를 수 있다.
- 권유 표지 `overcommit_suggested`는 `GET /capacity`에 둔다(대시보드·설정 화면이 함께 읽음). 사람이 `overcommit: null`로 끈
  클러스터에도 서므로 웹이 닫기를 둔다(86-4·86-5).
- 기본 경보 규칙은 따로 표지(`overcommit_defaults_installed`)를 두지 않고 계획 82의 깐 이름 목록(`status.alerts.defaults`)을 쓴다 —
  기능 `overcommit`은 `rule-builder` 뒤라 그 목록을 늘 쓸 수 있다.
- `overcommit_exceeded`는 온라인 노드만 본다(리뷰 M2 — 내려간 노드는 노드 경보가 알리고, 그 노드로 새로 켜지는 VM이 없다).
  용량 보기의 `limits.over_*`는 오프라인 노드도 그대로 셈한다(한도는 `spec` 기준).
- 미리 보기의 "더는 켜지 못하는 꺼진 VM"은 지금 한도로는 어느 노드에서 켤 수 있고(`schedule`) 제안으로는 아닌 VM이다. 까닭은
  `/vm-checks`·비우기와 같은 `overcommit_hint`(가장 여유 있는 노드).

### 11.4 리뷰에서 정한 것 (86 리뷰 — 86-6 앞)

- 꺼진 채 두는 HA VM은 복구 때 한도를 보지 않는다(I1): `ha::recovery_admission` — 켜는 VM은 `Failover`, 꺼진 채 두는 VM은
  `Unlimited`(`recover_vm`의 미리 고른 대상 재검사와 `recovery_pick` 둘 다). 미리 고르기·N+1·시뮬레이션·미리 보기는 같은 함수라
  그 VM을 "못 옮김"으로도, `ha_capacity_insufficient`로도 내지 않는다.
- 도는 VM의 스펙을 늘리기(I2): 켜진 채 그 노드에 두는 VM이 몫을 늘리면(핫플러그든 다음 껐다 켜기든, 켜진 채 노드를 준 만들기·켜기로
  바꾸기도) `prepare`가 그 노드의 `room_check`(자기 빼고) → 409 `overcommit_*`. 늘리지 않는 고치기는 넘친 노드에서도 받는다.
  껐다 켜기(`reboot`)는 다음 켜기에 적용될 크기가 도는 크기보다 크면 끄기 전에 같은 검사.
- 미리 보기(I3): 노드별 합의 표(`Assign::indexed` — 한도와 상관없어 지금·제안·한도 없는 사본이 함께 씀), 한도 없는 사본은 한 번,
  HA 판정은 쪽마다 한 번(두 쪽을 함께). 같은 클러스터 리비전·같은 정규화한 제안은 5초 동안 다시 셈하지 않고(가리기 전 결과를
  캐시 — 주체마다 가림), 한 주체가 셈하는 동안 그 주체의 다른 미리 보기는 429 `busy`(웹은 1초 뒤 세 번까지 다시 묻는다).
  viewer도 그대로 쓴다(읽기 전용 — 셈은 위로 묶임). 20노드 × VM 2,000: 고치기 전 디버그 14초 → 1.4초.
- 지운 노드의 덮어쓰기(M3): 미리 보기는 지금 설정에 남은 낡은 항목을 무시한다(400이 아님). 웹 `memoryRisk`도 모르는 노드를 세지 않는다.
- 비우기의 한도 까닭(M6)은 묶음(첫째와 hard affinity 상대) 전체의 몫으로 본다.
- "모두 켜면 넘음"(M7)은 노드에 놓인 VM만 센다 — 노드를 정하지 않은 꺼진 VM은 켤 때 노드가 정해진다. 화면의 풍선 도움말이 그렇게 적는다.
- CLI 배수(M8)는 소수 둘째 자리(1 %)보다 잘게 주면 거절한다(몰래 반올림하지 않음).
- 확인이 덮는 바꿈(M9)은 확인을 다시 보내도 `memory_ack`(누가·언제)을 다시 적지 않는다.
