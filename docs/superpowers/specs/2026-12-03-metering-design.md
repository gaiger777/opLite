# VM 사용량 계량(빌링 지표) — "이 VM이 언제 무엇을 얼마나 가졌고 얼마나 썼나" (설계)

상위 설계: 계획 54 핫플러그(`RunningHardware`), 계획 60 지표 기록(RRD), 계획 62·83 폴더·권한·작업 공간, 계획 73 설정 이력(`Command::Attributed`·
`ChangeMeta`), 계획 75 인터페이스 카운터, 계획 79 데이터 형식·soak, 계획 81 할당 기록(`metrics/alloc/`), 계획 85 화면 틀(T1~T5).

주인의 요청(2026-12-03, 고정): **"패킷량은 VM에만 들어가면 되고, 추후 빌링을 위한 지표로 활용하려고 해. VM의 경우 1 vCPU 쓰다가 3일 뒤에 2 vCPU로
올렸고, 메모리도 중간에 올리거나 낮추거나, 볼륨을 올리거나 낮추거나, 네트워크도 기간별 받은/보낸 패킷량 — 이것을 볼 수 있는 화면이 필요함."**
같은 대화에서 앞서: 네트워크 차트가 기간(1시간·1일·1주·1달·1년)별 받은/보낸 패킷 합계를 보여 줄 수 있어야 한다.

목표: (1) VM마다 **할당의 시간 구간**(vCPU·메모리·볼륨 크기·전원)과 **실제 사용 합**(CPU 초·디스크 바이트·네트워크 바이트와 패킷)을
VM을 지운 뒤에도 몇 달~몇 년 남기는 **추가만 하는 원장**에 두고, (2) 그 원장이 빌링의 입력으로 믿을 만하게(한 번만 셈·카운터 초기화·이동·
노드 정지·늦은 자료를 견딤·빈틈은 숨기지 않고 표시) 되며, (3) 화면·API·CSV로 "1 vCPU였다가 3일째부터 2 vCPU" 같은 구간과 기간별 합을 본다.
요금표·청구서는 하지 않는다(§11).

## 1. 지금 있는 것(조사 2026-12-03, main `7340dab3`)

### 1.1 VM 네트워크·CPU·디스크 표본 — 5초 **비율**, 바이트만
- 호스트 탐침 `HostProbe::tap_bytes`(`crates/orbivisord/src/metrics/host.rs:49`, Linux 구현 :255)는 `net_counters`(:198)로
  `/sys/class/net/<tap>/statistics/{rx_bytes,tx_bytes}`(:205)만 읽는다. **패킷 수는 읽지 않는다.** 인터페이스 카운터
  `IfaceCounters`(:28 — 계획 75)는 바이트·오류·버림뿐이고 노드 인터페이스용이다.
- 표본기(`metrics/sampler.rs`)는 `INTERVAL` 5초(:27)마다 VM별로 프로세스 CPU 시간·`query-blockstats`·**모든 tap의 합**을 읽어
  (`measure_vm` :454, tap 합 :457-465) 직전 값과의 **초당 비율**을 만든다(`vm_sample` :230, `rate` :120). 탭 카운터는 호스트 쪽 방향이라
  거꾸로 쓴다 — 게스트가 받은 것 = 호스트가 tap으로 보낸 것(:259-261, 주석 host.rs:48).
- 카운터가 줄면(`Decreased` :117) 또는 QEMU pid가 바뀌면(:439-441) 그 구간 표본을 **버리고** 기준을 다시 잡는다. 사라진 VM의 기준은 지운다(:425).
  비율 표본에는 옳지만 **합을 내는 데는 그 구간 트래픽이 사라진다**(재시작·마이그레이션·NIC 핫플러그마다 최대 5초 + 첫 구간).
- vCPU 수는 표본기가 **스펙**(`sockets × cores`, :397-400)에서 가져온다 — 핫플러그로 바뀐 실제 값(`RunningHardware::vcpus`,
  `orbivisor-types/src/hotplug.rs:184`)이 아니다.

### 1.2 RRD 기록 — 차트용, 장부로는 맞지 않음
- 점은 `VmSample`(`orbivisor-types/src/metrics.rs:70` — `net_rx_bps`·`net_tx_bps` 등 `Option<f64>` 비율)이고 파일에는 **f32**로 들어간다
  (`metrics/rrd.rs` 칸 `cell_floats` :197). 층은 5초×720·1분×1440·30분×336·**6시간×1460**(`metrics.rs:475-522`)이고 거친 층은 AVG·MAX·MIN
  (`metrics_math.rs` `consolidate` :82, 알려진 값이 절반 미만이면 모름 `XFF` :13).
- 그래서 (a) 1주 뒤에는 6시간 칸뿐, (b) f32는 유효 숫자 7자리라 한 시간 바이트 합(10⁹~10¹²)을 정확히 못 담고, (c) 평균 × 시간은 모름 칸을
  빼면 합이 아니며, (d) VM을 지우면 파일을 지운다(`metrics/history.rs` `remove_gone` :1587, 로그 :1601). 1년 고리라 그 앞은 없다.
- 계획 81은 할당(vCPU·메모리) 칸을 기존 파일에 붙이지 않고 `metrics/alloc/vm/{id}.rrd`(`rrd.rs:170-181`, 종류 `SeriesKind::VmAlloc` :58)에
  따로 두어 앞 판이 기존 파일을 그대로 읽게 했다(`data_format.rs:17-20`의 판단). 계량은 이 길을 따르지 않는다(§3.1 거절 c).
- 계획 81 예측의 날 값(`orbivisor-types/src/forecast.rs` `fold_daily` :87)은 6시간 칸의 날별 최대라 합이 아니다.

### 1.3 설정 이력(계획 73) — 장부로 맞지 않음
- 표 `history`·`history_seq`(`orbivisor-cluster/src/store.rs:31-35`)는 **spec** 바뀜만(`changes_spec() && history_tracked()` —
  `state_machine.rs:118`) 남긴다. 핫플러그의 실제 값·전원(`status`)은 없다.
- 한도 `HistorySettings`(`orbivisor-types/src/history.rs:257` — 리소스마다 100줄·365일·전체 64 MiB)가 오래된 줄을 지우고, 실험실 12시간에서
  32,563 VM 뒤 한도에 닿아 줄 61,146개가 지워졌다(`docs/reliability.md` "실험실 12시간 결과" 표 아래). 빌링 장부는 그 무엇도 지우면 안 된다.
- 이력은 Raft 스냅샷에 실려(1.4배, base64) 살아 있는 자료가 약 2.5 H, 파일은 두 배 계단으로 자란다(같은 절 "상한"). **무엇이든 Raft 상태에
  쌓으면 이 문제를 되풀이한다.**

### 1.4 출처·시각
- 출처를 단 명령 `Command::Attributed{meta, command}`(`orbivisor-cluster/src/types.rs:73`)의 `meta.at_ms`는 리더가 제안 직전에 찍는다
  (`leader.rs:148-152`) — 노드마다 같은 시각이다. `ChangeMeta`(`orbivisor-types/src/history.rs:139`)에 누가(`actor`)·어디서(`source` — web·cli·
  apply·task·system·assistant :29-47)·감사 줄(`request`)이 있다.
- 그러나 싸는 것은 **기록 종류의 spec 쓰기뿐**이다(`cluster.rs:742-756` `attribute`). VM status 쓰기(reconciler의 `UpdateStatus`·
  `UpdateStatusIf`, `orbivisor-reconciler/src/worker.rs:2135,2253`)에는 시각이 없다 — 전원·핫플러그 실제 값의 바뀐 시각을 노드마다 같게
  알 길이 지금은 없다.

### 1.5 VM·볼륨 모양
- `VmSpec.cpu`·`memory_mib`·`max_memory_mib`·`disks[].volume`(이름)·`nics`·`power`·`template`·`folder`(`vm.rs:39-110`).
- `VmStatus.phase`·`node`·`hardware: RunningHardware`(켤 때 값 + 핫플러그 `layout`, `pending` 다음 재시작 때 바뀔 것 — `vm.rs:1013-1053`)·
  `started_at`(QEMU를 켠 노드 벽시계 ms, `vm.rs:1002`; 쓰는 곳 `worker.rs:1221`, 지우는 곳 :596·:812·:854·:1101·:1131).
- 실효 값: 실행 중 vCPU = `RunningHardware::vcpus()`(hotplug.rs:184), 메모리 = `memory_now()`(:191, virtio-mem 꽂은 것 포함),
  노드가 차지한다고 세는 메모리 = max(스펙, 도는 값)(`allocated_memory_mib` :497).
- 볼륨은 따로 된 리소스(`VolumeSpec{pool, size_bytes, format, content, base}` — `storage.rs:458`)이고 VM은 **이름**으로 가리킨다.
  **볼륨은 늘리기만 된다**: `resize_volume`이 같거나 작은 크기를 거절한다(`orbivisor-api/src/volumes.rs:966`, Task `tasks.rs:1950`,
  선언형 `declarative/kinds/volume.rs:175-179` "cannot shrink … make a new volume"). 주인이 말한 "볼륨을 낮추거나"는 **새 볼륨으로 바꾸기·
  떼기·지우기**로 나타난다.
- 폴더: VM은 `VmSpec.folder`, 풀은 `StoragePoolSpec.folder`(`storage.rs:31`). 권한은 폴더 상속 grant + `system.read`
  (`orbivisor-types/src/authz.rs:67-68` — "보기: 목록·상세·지표").

### 1.6 그 밖
- 감사 로그(`orbivisor-types/src/audit.rs:13`)는 사람이 한 요청뿐 — 시스템·HA·핫플러그 실제 반영 시각이 없다.
- Prometheus 내보내기(`orbivisor-api/src/prometheus.rs:77`)는 지금 값(게이지)이다.
- 관찰 노드(`NodeMode::Observer`, `store.rs:76`)는 Raft 로그가 비어 있고 상태 머신을 적용하지 않는다.

**결론**: 지금 것 가운데 빌링 장부가 될 수 있는 것은 없다. 할당 구간은 Raft에서(시각을 리더가 찍게 고쳐), 사용 합은 노드 카운터에서
(비율이 아니라 **차이의 합**으로) 새로 모아야 한다.

## 2. 조사 — OpenStack·Proxmox·VMware는 어떻게 하나

OpenStack은 둘로 나눈다. Ceilometer가 libvirt vNIC·vCPU·디스크를 **누적(cumulative) 카운터**로 폴링하고(`network.incoming.packets`는
vNIC의 `rx_packets`에서 읽는 누적 패킷 수, 인터페이스별 — [Ceilometer telemetry measurements](https://docs.openstack.org/ceilometer/2024.1/admin/telemetry-measurements.html),
[pollsters.net](https://docs.openstack.org/ceilometer/queens/api/ceilometer.compute.pollsters.net.html)), 인스턴스 생성·크기 바꾸기·삭제는
알림(이벤트)으로 받아 Gnocchi가 리소스 속성(flavor)의 **변경 이력**과 집계 시계열을 따로 둔다. CloudKitty는 그 위에서 기간(기본 1시간)별로
요금표를 곱하고, Nova의 `os-simple-tenant-usage`는 인스턴스의 켠·끝난 시각으로 테넌트별 vCPU·메모리·디스크 **할당 시간**을 낸다.
Proxmox VE는 VM마다 RRD(netin·netout 바이트, cpu, diskread·diskwrite)만 두고 패킷 수·장부가 없어 빌링은 외부 도구가 API를 폴링한다.
VMware는 vCenter 성능 카운터(`net.packetsRx/Tx`)를 모으고 Aria Operations의 가격 정책이 **할당 기준·사용 기준**을 고르게 하며 꺼진 VM은
저장소만 매기는 등 전원 상태에 따라 다르게 매기는 선택을 둔다([Aria Operations 가격 정책](https://docs.vmware.com/en/VMware-Aria-Operations/8.18/Configuring-Operations/GUID-354740BB-1956-477B-8D4C-20545FB6D75E.html),
[Aria Automation 가격 카드](https://docs.vmware.com/en/VMware-Aria-Automation/8.17/Using-Automation-Assembler/GUID-A9CC17C2-1DDB-45D0-93AB-6C1602DFA986.html) —
꺼진 VM 저장소가 할당 정책에서 어떻게 매겨지는지는 문서에서 분명히 찾지 못했다). 세 곳의 공통점이 이 설계의 모양이다: **(1) 할당은 바뀜
사건의 구간으로, (2) 사용은 누적 카운터의 차이로, (3) 둘을 기간에 맞춰 합치고, (4) 할당 기준·실행 기준·사용 기준 중 무엇으로 매길지는
요금 쪽이 고른다** — 그래서 장부는 셋을 모두 담고 요금은 정하지 않는다.

## 3. 무엇을 재나 (설계 물음 1)

### 3.1 VM마다의 두 갈래

**(가) 할당 구간(사건)** — Raft에 기록된 VM·볼륨의 상태가 바뀌는 순간마다 "청구 모양"(`BillingShape`) 하나:

| 칸 | 뜻 | 출처 |
|---|---|---|
| `power` | `running`(QEMU가 돎 — 일시 정지·마이그레이션 중 포함) / `stopped` / `deleted` | `status.phase`·`status.hardware`의 있음 |
| `vcpus` | 실효 vCPU: 돌면 `RunningHardware::vcpus()`, 꺼져 있으면 `spec.cpu.vcpus()` | hotplug.rs:184, vm.rs:766 |
| `memory_mib` | 실효 메모리: 돌면 `memory_now()`, 꺼져 있으면 `spec.memory_mib` | hotplug.rs:191 |
| `configured_vcpus`·`configured_memory_mib` | 스펙 값(다음 재시작 때 될 값). 실효와 다를 때만 씀 | `spec` |
| `cpu_policy`·`hugepages` | 공유/전용 CPU(계획 64)·hugepages — 다르게 매길 수 있어 | `spec.cpu`·`spec.numa` |
| `disks` | 붙은 볼륨 id 목록(디스크 순서). 크기는 볼륨 사건에서 | `spec.disks[].volume` → 이름 색인 |
| `nics` | NIC 수(사용자 모드 `user` 제외 수도 같이) | `spec.nics` |
| `folder` | 폴더 id + 그때의 폴더 경로 글(`/prod/web`) | `spec.folder` |
| `name`·`template` | 그때의 이름, 템플릿인지 | |
| `node` | 돌던 노드(정보용, 청구 기준 아님) | `status.node` |

볼륨도 같은 장부에 자기 사건을 낸다: `size_bytes`·`pool`(id·이름·백엔드 종류 = 저장소 등급)·`format`·`linked`(연결 복제)·`content`(디스크/ISO)·
`deleted`, 그리고 풀의 폴더. **VM의 디스크 GiB·시간 = 그 VM에 붙어 있던 구간 ∩ 볼륨 크기 구간**을 질의 때 맞춘다(§6.2) — 그래서 볼륨을 늘린
순간(볼륨 사건)과 붙이고 뗀 순간(VM 사건)이 모두 정확히 반영된다. 붙지 않은 볼륨도 저장소를 차지하므로 따로 보인다(§7.1 "붙지 않은 볼륨").

**(나) 사용 합(카운터)** — VM을 돌리는 노드가 시간(UTC 정시)마다 VM별로:

| 칸 | 단위 | 출처 | 비고 |
|---|---|---|---|
| `cpu_ns` | 나노초 | `/proc/<pid>/stat` utime+stime(`host.rs` `process`) | QEMU 프로세스 전체(에뮬레이션·I/O 스레드 포함) |
| `disk_read_bytes`·`disk_write_bytes`·`disk_read_ops`·`disk_write_ops` | 바이트·횟수 | `query-blockstats` 장치별 | |
| `net_rx_bytes`·`net_tx_bytes` | 바이트 | tap `tx_bytes`·`rx_bytes`(**거꾸로** — 게스트 기준) | NIC별로 재고 VM 합으로 냄 |
| `net_rx_packets`·`net_tx_packets` | 패킷 | tap `tx_packets`·`rx_packets`(거꾸로) | **새로 읽음** |
| `measured_ms` | ms | 성공한 측정이 덮은 시간 | 데이터 품질(§5.6) |
| `quality` | 비트 | 카운터 초기화·추정·늦음·시계 차이 | §5.6 |

### 3.2 재지 않는 것 — 그리고 까닭
- **메모리 사용량(RSS)**: 게이지라 "얼마나 썼나"의 합이 아니고 QEMU 겹비용이 섞인다. 차트(RRD `mem_rss_mib`)에 그대로 있다. 메모리는 할당
  (MiB·시간)으로 매긴다(세 제품 모두 그렇다).
- **패킷 버림·오류**(`rx_dropped`·`rx_errors`): 빌링 대상이 아니고(받지 못한 것을 매기지 않는다) 노드 인터페이스 쪽에 이미 경보 지표가 있다
  (계획 75·82). 장부에 넣지 않는다.
- **노드의 패킷**: 주인 결정대로 VM만. 노드 인터페이스는 지금 그대로(바이트·오류).
- **사용자 모드 NIC**(`network: user`)는 tap이 없어 잴 수 없다 — 그 VM의 네트워크 칸은 `null`과 품질 `no_tap`.
- **스냅샷·백업이 차지한 저장소**, 볼륨의 실제 쓴 바이트(thin), 떠 있는 IP·부하 분산기 — 후속(§11).

### 3.3 이것으로 가능한 청구 기준(장부는 고르지 않는다)
| 기준 | 셈 | 예 |
|---|---|---|
| 할당 기준(있는 동안) | Σ 구간 길이 × 값, 전원 무관 | vCPU·시간(할당), 메모리 GiB·시간(할당) — Nova simple-tenant-usage |
| 실행 기준 | Σ `power=running` 구간 × 값 | vCPU·시간(실행), 메모리 GiB·시간(실행), 실행 시간 |
| 저장소 | Σ 붙은(또는 있는) 볼륨 구간 × GiB | 디스크 GiB·시간 — 전원 무관(권고) |
| 사용 기준 | 카운터 합 | CPU 초, 디스크 읽기/쓰기 바이트, 받은/보낸 바이트·패킷 |

API·CSV는 **모두** 낸다. 화면 기본 열은 §7과 §12(주인에게 물을 것) 1번.

## 4. 장부를 어디에 두나 (설계 물음 2)

### 4.1 채택 — "Raft 로그로 옮기고, 스냅샷 밖의 곁 장부에 쌓는다"

```
 API·Task·reconciler 쓰기 ─┐                 ┌─ 구성원 A: 상태 머신 적용 → cluster.redb(지금 그대로)
  (VM·볼륨 status도 리더가  │   Raft 로그     │                         └→ metering.redb(곁 장부, 스냅샷에 안 실림)
   시각을 찍게 쌈 §5.1)     ├──────────────▶ ├─ 구성원 B: 같은 차례로 같은 사건 → metering.redb
 노드 계량기: 정시마다       │  Meter 명령     └─ 구성원 C: …            (늦게 합류·스냅샷을 받은 구성원은 이웃에서 메움 §4.4)
  VM별 사용 칸 묶음 ────────┘  (리더가 시각 찍음)
```

1. **할당 사건**은 상태 머신이 Raft 엔트리를 적용할 때 VM·볼륨·설정의 앞 값과 새 값의 `BillingShape`을 견주어, 바뀌었을 때만 사건 하나를 낸다
   (같은 값 쓰기·청구와 무관한 status 쓰기 — 복제 상태·경보 표시 등 — 는 사건이 없다). 사건 시각 = 엔트리의 `meta.at_ms`(리더 시각), 사건 열쇠 =
   `(subject, raft_index)`.
2. **사용 칸**은 VM을 돌린 노드가 정시가 지나면(+2분 기다림) 그 시간의 VM별 칸을 새 명령 `Command::Meter{node, hour, slots[]}`로 Raft에 낸다
   (노드 하나·시간 하나에 엔트리 하나, VM 256개마다 나눔). 상태 머신은 이것을 `objects`에 두지 않고 곁 장부에 넣기만 한다.
3. 곁 장부 `{data_dir}/metering.redb`는 **Raft 상태가 아니다**: 스냅샷에 실리지 않고 `cluster.redb`와 따로 연다. 투표 멤버·learner마다 한 벌씩
   (모두 같은 로그를 같은 차례로 적용하므로 같은 내용 — 결정적 함수). 관찰 노드는 갖지 않고 질의를 구성원에 넘긴다.
4. Raft 로그는 스냅샷마다(5000개) 잘리므로 로그에 실린 `Meter`·출처 메타는 몇 분~몇 시간 뒤 사라진다 — 오래 남는 것은 곁 장부뿐이다.

### 4.2 거절한 것
| 안 | 거절 까닭 |
|---|---|
| (a) Raft 상태에 표를 더함(이력처럼) | 스냅샷에 실려 살아 있는 자료가 2.5배, 파일은 두 배 계단(§1.3, `docs/reliability.md`). 1,000 VM 1년 시간 칸 수억 바이트를 Raft에 두면 합류·스냅샷이 무너진다. 한도로 자르면 장부가 아니다 |
| (b) 노드 로컬만(각 노드가 자기가 돌린 VM의 것) | 노드를 잃으면 함께 잃음, 옮겨 다닌 VM의 기록이 노드마다 흩어져 질의마다 모든 노드에 물어야 하고 꺼진 노드는 빈칸, 노드를 빼면 영원히 없음 |
| (c) RRD를 넓힘(계획 81처럼 따로 둔 파일) | f32·비율·AVG 합치기·1년 고리·VM 지우면 파일 지움(§1.2) — 합이 정확하지 않고 오래 못 감 |
| (d) 설정 이력(계획 73) 재사용 | spec만, status(실효·전원) 없음, 한도로 지움, 스냅샷 부담(§1.3) |
| (e) 리더 루프가 사건을 만들어 Raft 상태에 씀 | (a)와 같은 크기 문제 + 리더가 바뀔 때 빠짐·겹침을 따로 막아야 함. 적용 때 파생하면 Raft 차례가 곧 한 번만 셈이다 |
| (f) 사용 칸을 Raft 대신 노드 간 RPC로 구성원마다 밀어 넣기 | 넣기·재시도·차례·구성원 바뀜을 새로 짜야 함. Raft 로그가 이미 "모든 구성원에 같은 차례로 한 번"을 준다. 하루 엔트리 수십 개라 로그 부담 없음 |
| (g) 바깥 시계열 DB(Prometheus·Gnocchi) | 새 의존, 클러스터 밖이라 VM 삭제·폴더 귀속·권한을 모름. 후속으로 누적 카운터를 `/metrics`에 내보내 바깥 빌링이 쓰게 할 수는 있다(§11) |
| (h) 곁 장부를 자체 파일 형식(세그먼트)으로 | 색인·거래·지우기를 새로 짬. redb는 이미 쓰고, 작은 줄(≤ 2 KiB)만 두므로 §1.3의 큰 값 문제가 없다 |

### 4.3 곁 장부 표(`metering.redb`, 형식 판 1 — 메타 표에 판 번호)
| 표 | 열쇠 → 값 | 줄 크기 |
|---|---|---|
| `events` | (subject_kind u8, subject u128, at_ms u64, raft_index u64) → `MeterEvent`(모양 전체, postcard/JSON + lz4) | ~150 B |
| `usage_day` | (vm u128, day u32 = UTC 날 번호) → 그 날의 시간 칸 목록 `[(hour u8, node, instance, rev, 값…)]` varint 묶음 | ~0.6 KiB(24칸) |
| `usage_daily` | (vm u128, day u32) → 날 합 한 칸(시간 칸을 보존 기간 뒤 접은 것) | ~50 B |
| `subjects` | subject → 첫·마지막 사건 시각, 마지막 이름·폴더(목록·찾기용 색인) | ~100 B |
| `meta` | 판, 계량 시작 시각·index, 적용한 index 범위(빈틈 검사), 마지막 보존 정리 | |

**크기(1,000 VM이 1년 내내 돌 때 — 위쪽 한계)**:
- 시간 칸: 1,000 × 365 `usage_day` 줄 × ~0.6 KiB ≈ **220 MiB/년**(varint — 쉬는 VM은 더 작다).
- 날 합: 1,000 × 365 × 50 B ≈ 18 MiB/년.
- 사건: 전원 켜기·끄기 하루 2번(많이 잡음) + 바뀜 → 1,000 × 730 × 150 B ≈ 110 MiB/년, 보통 서버 VM은 수 MiB.
- 기본 보존(§12-2 권고: 시간 칸 400일, 날 합·사건 5년)이면 정상 상태 ≈ 250 MiB(시간) + 90 MiB(날 합 5년) + 사건 ≤ 0.5 GiB. 구성원마다 한 벌.
- Raft 로그 부담: 노드마다 시간당 `Meter` 엔트리 하나(VM 100개면 ~5 KiB). 상태 쓰기를 싸는 출처 메타는 VM status 쓰기마다 ~100 B 더해짐.

**압축·보존**: 구성원마다 하루 한 번(노드 로컬 일, Raft 아님 — 보존은 시각 기준이라 구성원마다 같은 결과) 400일 넘은 `usage_day`를 `usage_daily`로
접고 줄을 지우며, 5년 넘은 사건·날 합을 지운다. 줄이 작아 redb가 풀린 페이지를 다시 쓴다 — §1.3의 "큰 값 하나가 두 배 블록을 쥠"이 없고,
스냅샷을 다시 쓰는 일이 없으므로 "옛 조각 + 새 조각" 두 벌도 없다. 시험이 1년치를 넣고 지우기를 되풀이해 파일 크기가 정상 상태에 머무는지
본다(§9).

### 4.4 빠진 구간 메우기(스냅샷을 받은 구성원·새 구성원·옛 판이었던 구성원)
- `meta`에 "곁 장부가 적용한 Raft index 구간"을 둔다. 엔트리를 적용하지 않고 스냅샷을 설치하면(`install_snapshot`, `state_machine.rs:783`) 그
  사이가 빈다.
- 빈 구성원은 이웃 구성원에게 `ReadMeteringRange{from_index, to_index}`(새 피어 RPC, 쪽 나눔 4 MiB)로 그 구간이 만든 줄(`events`의 raft_index,
  `usage_day` 칸의 raft_index)을 받아 넣는다. 받는 것도 열쇠 기준 덮어쓰기라 몇 번 받아도 같다.
- 메우기 전에는 그 구성원의 질의 답에 `incomplete: true`를 달고, API는 빈틈 없는 구성원(리더 먼저)에 질의를 넘긴다.
- 새로 합류한 구성원은 처음부터(계량 시작 index부터) 모두 받는다(1,000 VM 1년 ≈ 0.4 GiB, 배경에서 천천히).

## 5. 빌링으로 믿을 만하게 (설계 물음 3)

### 5.1 같은 시각 — 리더가 찍는다
- 기능 `metering`이 모든 노드에 있으면 `Cluster::attribute`(`cluster.rs:742`)가 **VM·볼륨의 status 쓰기도** `Attributed`로 싼다
  (출처는 작업 지역 `ChangeContext` — Task 안이면 그 Task, 아니면 system). `Attributed`는 계획 73부터 모든 노드가 풀고, 상태 머신은 spec이
  바뀔 때만 이력 줄을 남기므로(`state_machine.rs:118`) **이력 크기는 그대로**다. 리더는 이미 모든 `Attributed`에 `at_ms`를 찍는다(`leader.rs:150`).
- 리더가 바뀌어 시계가 뒤로 가도 구간이 거꾸로 되지 않게 subject마다 사건 시각 = max(이 엔트리 `at_ms`, 그 subject의 앞 사건 시각).
- `Meter` 명령에도 리더가 `at_ms`를 찍고 노드가 보낸 `sent_at_ms`와 견주어 |차이| > 60초면 그 칸들에 `clock_skew` 품질을 단다(노드 시계로
  정시를 잘랐으므로 시간 칸 귀속이 그만큼 어긋날 수 있다는 표시).

### 5.2 단조 카운터 — 차이의 합, 초기화를 견딤
노드 계량기(`orbivisord/src/metering/collector.rs`)는 표본기의 같은 5초 읽기(새 읽기 없음 — `measure_vm`이 패킷·tap별 값·ifindex를 더 읽음)를
받아 **카운터 출처마다** 앞 값을 쥔다:

| 출처 | 열쇠(같은 카운터인가) | 초기화 판단 | 초기화 때 |
|---|---|---|---|
| CPU | QEMU 인스턴스 = (pid, `started_at`) | 열쇠가 바뀜 | 새 인스턴스의 첫 값 전부를 새 구간의 차이로(프로세스가 0부터 셈) |
| 디스크 | (인스턴스, 블록 장치 이름) | 열쇠가 바뀜(핫플러그) 또는 값이 줄어듦 | 지금 값 전부를 차이로 |
| tap | (tap 이름, `ifindex`) | `ifindex`가 바뀜(장치를 다시 만듦) 또는 값이 줄어듦 | 지금 값 전부를 차이로(tap은 0부터 셈) |

- 차이는 늘 ≥ 0. 64비트 넘침은 셈하지 않는다(10 Gbps로 수백 년).
- 초기화가 있었던 칸은 `counter_reset` 품질(정보용 — 값은 맞다). 표본기의 비율 버림(§1.1)과 다르다.
- **멈추기 직전 마지막 읽기**: reconciler가 QEMU를 끄거나(`worker.rs` 멈춤 길), 마이그레이션 원본이 넘긴 뒤 원본 QEMU를 끄기 전
  (`orbivisor-api/src/tasks/migrate.rs` `stop_source` :1253) 계량기의 `final_read(vm)`를 부른다 — 마지막 ≤5초가 사라지지 않게. 못 부르면(크래시·
  강제 종료) 그 몫은 잃고 `measured_ms`가 짧아진다.
- **데몬 재시작**: 계량기는 1분마다 열린 시간 칸과 카운터 기준(인스턴스 열쇠 포함)을 `{data_dir}/metering/open.json`에 원자 쓰기한다.
  다시 켰을 때 QEMU가 같은 인스턴스로 아직 돌면 그 사이 차이를 잃지 않는다(누적 카운터이므로). 그 차이가 정시를 넘었으면 두 칸에 시간 비율로
  나누고 `estimated` 품질.

### 5.3 VM이 시간 중간에 노드를 옮김
- 칸 열쇠는 `(vm, hour, node, instance)` — 원본 노드와 대상 노드가 같은 시간에 따로 칸을 낸다. 바이트는 각자 잰 것만 더하므로 **겹치지 않는다**.
  질의가 시간 안의 칸들을 더한다.
- 마이그레이션 중(두 QEMU가 다 있음) 대상의 tap은 넘긴 뒤에야 트래픽이 흐르고, 원본은 위의 마지막 읽기로 닫는다.
- 할당 구간은 Raft 사건이라 노드와 무관하게 하나로 이어진다(`node` 칸만 바뀜 — 사건을 내지만 금액에는 영향 없음).

### 5.4 노드가 꺼져 있던 시간 — 빈틈은 숨기지 않는다
- 사용 칸은 노드에만 있으므로 노드가 죽으면 열린 칸(최대 1시간 + 체크포인트 뒤 1분)은 잃는다. HA로 다른 노드에서 다시 켜면 그때부터 새 칸.
- **덮은 비율** = Σ `measured_ms` ÷ 그 기간 `running` 구간 길이(할당 사건에서 — Raft가 진실). 질의·화면·CSV마다 `coverage`(0~1)를 낸다.
  1 미만인 칸을 지어내 채우지 않는다(추정치를 원하면 요금 쪽에서).
- 할당 구간은 노드가 죽어도 잃지 않는다(Raft). 단 노드가 죽은 동안 VM의 `phase`는 펜싱·HA가 바꿀 때까지 `running`으로 남을 수 있다 — 그 구간은
  실행 시간으로 셈되고 사용 칸은 비므로 `coverage`가 그것을 드러낸다. 펜싱이 VM을 실패로 적는 시각이 그 구간의 끝이다(지금 HA 동작 그대로).

### 5.5 한 번만 — 다시 보내도·늦어도
- 노드는 시간 H를 H+1시간+2분에 닫아(`sealed`) `Meter`로 낸다. 쓰기가 실패하면 로컬 대기열(`{data_dir}/metering/outbox/`)에 두고 다시 보낸다.
  Raft 커밋이 끝나야 지운다.
- 상태 머신은 칸 열쇠 `(vm, hour, node, instance)`로 **덮어쓴다**(더하지 않는다). 같은 칸을 두 번 받아도 한 번이다.
- 닫은 뒤 그 시간의 몫이 더 생기면(재시작 뒤 되찾은 차이 §5.2) 그 칸 전체를 `rev + 1`로 다시 낸다 — 높은 `rev`가 이긴다. 그 칸에 `late` 품질.
- 늦게 와도 받는다(기한 없음). 다만 "확정"을 알린다: 기간의 끝 + 7일이 지났고 그 기간 칸이 모두 닫혔으면 응답 `final: true`. 청구서를 낼
  때는 확정된 기간만 쓰라고 안내한다(문서).
- 사건 열쇠의 `raft_index`, 상태 머신의 곁 장부 쓰기 차례(곁 장부 먼저 커밋 → `cluster.redb` 커밋): 그 사이에 죽으면 다시 적용하며 같은 열쇠로
  덮어써 한 번이다.

### 5.6 자료 품질(칸·구간마다, 응답·CSV에 그대로)
| 표시 | 뜻 |
|---|---|
| `partial` | 덮은 비율 < 99 % |
| `counter_reset` | 그 칸에서 카운터를 다시 잡음(값은 맞음) |
| `estimated` | 재시작 뒤 되찾은 몫을 시간 비율로 나눔 |
| `late` | 닫은 뒤 고쳐짐(`rev` > 0) |
| `clock_skew` | 노드 시계가 리더와 60초 넘게 다름 |
| `no_tap`·`no_blockstats` | 그 칸을 잴 수 없음(사용자 모드 NIC, QMP 실패) |
| `before_start` | 계량 시작 전 구간(값 없음) |

### 5.7 시간대·반올림
- 저장은 모두 **UTC**(사건 ms, 시간 칸 = UTC 정시). 화면은 브라우저 시간대·**연도 포함 절대 시각**(`2026-12-03 14:00`).
- 기간 경계(날·주·달·해)는 요청의 IANA 시간대(`tz=Asia/Seoul`, 웹은 `Intl…timeZone`, CLI는 시스템 시간대, 없으면 UTC)로 서버가 자른다(`jiff`,
  시스템 tzdata). 할당 구간은 ms로 정확히 자르고, 사용 칸은 시간 칸 단위라 **정시가 아닌 오프셋**(+05:30 등)의 날 경계는 그 시간 칸이 시작한 날에
  넣고 응답에 `hour_aligned: false`를 단다. 주는 월요일 시작(ISO).
- 속에서는 정수로 셈한다: vCPU·ms, MiB·ms, 바이트·ms(u128), 바이트·패킷·ns(u64). **반올림은 마지막 한 번** — 시간은 소수 셋째 자리(반 올림),
  GiB = 1024 MiB, 합계는 정수에서 내고 반올림한 값을 다시 더하지 않는다. CSV는 원 정수 칸(`vcpu_ms` 등)도 함께 내 요금 쪽이 다시 셈할 수 있다.

## 6. 바뀜을 잡는 곳 (설계 물음 4)

### 6.1 한 곳에서 — 상태 머신 적용
바뀜이 일어나는 곳은 많지만 **모두 Raft에 VM·볼륨을 쓰는 것으로 끝난다**. 그래서 곳마다 사건 코드를 넣지 않고(빠뜨리기 쉬움·두 번 냄),
상태 머신 적용(`state_machine.rs` `apply_entries`, 이력 기록기 `recorder.record` 자리 :136 옆)에서 **앞 값·새 값의 `BillingShape`을 견주는 순수 함수**
하나(`orbivisor-types/src/metering.rs` `shape_of(vm, names)`·`diff`)가 사건을 낸다. 앞 값은 `apply_command_keeping`이 이력용으로 이미 쥐는 것을
계량 종류(Vm·Volume)에도 쥐게 한다. 한 엔트리가 사건 하나 이하, 열쇠 `raft_index`라 **정확히 한 번**.

아래 표는 그 함수가 덮어야 하는 쓰기 길이다 — 시험 행렬(§9)이 길마다 사건 수·값·출처를 본다:

| # | 바뀜 | 어디서(쓰는 곳) | Raft 쓰기 | 사건 |
|---|---|---|---|---|
| C1 | VM 만들기 | `vms.rs:1225` `create_vm` | Create Vm | `created`(꺼짐, 스펙 값) |
| C2 | 스펙 고치기(vCPU·메모리·디스크 붙이기/떼기·NIC·폴더) | `vms.rs:1406` `update_vm` | UpdateSpec | 꺼져 있으면 실효 바뀜, 돌면 `configured_*`만(다음 재시작 때 — 보류) |
| C3 | 핫플러그(vCPU·메모리·디스크·NIC) | `tasks/hotplug.rs:212` `apply`, 실효 기록 `update_hardware` :673, 보류 `write_pending` :185 | UpdateStatus(hardware) | 실효 vCPU·메모리·붙은 디스크 바뀜 |
| C4 | 켜기·끄기·크래시·재부팅 반영 | reconciler `worker.rs:1221`(켬)·:596·:812·:854·:1101·:1131(꺼짐) | UpdateStatus/If | `power` 바뀜. 재시작으로 보류 값이 실효가 됨 |
| C5 | 볼륨 늘리기 | `volumes.rs:944`, Task `tasks.rs:1945` | UpdateSpec Volume | 볼륨 사건 `size` |
| C6 | 볼륨 만들기·지우기 | `volumes.rs`(만들기·지우기) | Create/Delete Volume | 볼륨 사건 |
| C7 | 템플릿 배포·복제 | `tasks/clone.rs`, `tasks/template.rs` | Create Vm·Volume | C1·C6 |
| C8 | 백업 복원·라이브 복원 | `tasks/backup.rs:1040` `restore`, `tasks/live_restore.rs` | Create/UpdateSpec | C1/C2 |
| C9 | VMware·OVA 가져오기 | `tasks/vmware.rs`, `vmware_migrations.rs:1400`(started_at), `tasks/import.rs` | Create·status | C1·C4 |
| C10 | DR 장애 넘김 | `dr/mod.rs`(`failover_plan` :1279 이후 실행) | Create/UpdateSpec/status | 상대 클러스터 VM은 그 클러스터의 장부(클러스터마다 따로) |
| C11 | 선언형 적용 | `declarative/kinds/vm.rs`·`volume.rs:228` | UpdateSpec(출처 `apply`) | C2·C5 |
| C12 | 이력 되돌리기·지운 것 살리기 | `history.rs:1102` `restore_one`, :1325 `restore_point` | UpdateSpec/Create(같은 id) | C2/C1 — 같은 subject로 이어짐(지운 구간 뒤 새 구간) |
| C13 | 라이브·저장소 마이그레이션, HA 다시 켜기 | `tasks/migrate.rs`, HA | UpdateSpec(node)·status | `node`만(금액 무관) 또는 C4 |
| C14 | VM 지우기 | `vms.rs:2087` | Delete Vm | `deleted` — 구간 닫음, 기록은 남음 |
| C15 | 계량 시작(활성화) | 리더(§8.2) | Settings `metering` 쓰기 | 모든 VM·볼륨의 `baseline` 사건(같은 엔트리 안에서 objects를 읽어 — 결정적) |
| C16 | 볼륨 붙이기·떼기 끝점(계획 88 — CSI) | `vm_disks.rs` `attach_disk`·`detach_disk`(`write_spec` — C2·C3과 같은 길) | UpdateSpec, 도는 VM이면 UpdateStatus(hardware) | 꺼져 있으면 `changed`(디스크), 돌면 핫플러그 Task가 실효 디스크를 바꿀 때 `changed` |

### 6.2 보류(재시작 때 적용)와 실효
- **청구는 실효 값**으로 한다(돌고 있는 QEMU가 실제로 가진 것). 스펙을 4 vCPU로 바꿨으나 핫플러그가 안 되어 다음 재시작에 적용되면 그때까지 실효는
  옛 값이고, 사건은 `configured_vcpus = 4`만 달린다 — 화면은 "다음 재시작 때 4 vCPU" 표시를 차트에 단다. 재시작(C4)이 실효를 바꾸는 순간이
  청구가 바뀌는 순간이다.
- 메모리는 줄이기 실패로 도는 값이 스펙보다 클 수 있다 — 실효는 `memory_now()`(실제로 가진 것)이다.
- 꺼진 VM은 실효 = 스펙(다음에 켤 값). 할당 기준 청구가 꺼진 VM의 vCPU를 셀지는 요금 쪽 선택(§3.3).

## 7. 질의·API·CLI (설계 물음 5)

### 7.1 끝점(모두 기능 `metering` 뒤, 읽기)
| 끝점 | 답 |
|---|---|
| `GET /v1/usage/vms?from&until&tz&period=custom\|this_month…&folder&q&include=deleted,templates&sort&page` | VM 줄마다 기간 합: 실행 시간, vCPU·시간(할당/실행), 메모리 GiB·시간(할당/실행), 디스크 GiB·시간, CPU 초, 디스크 읽기/쓰기 바이트·횟수, 받은/보낸 바이트·패킷, `coverage`, 품질 합, 이름·폴더(그때)·지웠는지 |
| `GET /v1/usage/vms/{id}?from&until&tz&step=hour\|day\|week\|month\|year` | 한 VM(지운 것도 id로): **할당 구간 목록**(`[{from, until, power, vcpus, memory_mib, disks:[{volume, gib, pool}], configured?, changed_by:{actor, source, task, request}}]`), 단계별 사용 막대(받은/보낸 바이트·패킷·CPU 초·디스크), 합계, `coverage`, `final` |
| `GET /v1/usage/folders?from&until&tz&folder` | 폴더(하위 포함)별 합 — 구간마다 **그때의 폴더**로 나눔(달 중간에 옮긴 VM은 두 폴더에 나뉨) |
| `GET /v1/usage/volumes?from&until&tz&attached=false` | 붙지 않은 볼륨(풀 폴더 귀속)의 GiB·시간 |
| `GET /v1/usage/export?kind=vms\|vm\|folders\|volumes&format=csv\|json&…` | 위와 같은 질의를 흘려 냄(§7.3) |

- 고정 기간: 지난 1시간·1일·1주·1달·1년(지금 끝, 롤링)과 달력 기간(오늘·어제·이번 주·지난주·이번 달·지난달·올해·작년) + `from`–`until`.
  롤링 기간의 사용 칸은 **정시 단위**라 덮은 창을 응답 `window{from, until}`으로 정확히 알린다(예: 13:00 ~ 지금).
- **지금 시간(닫지 않은 칸)**: `until`이 마지막 닫힌 시간 뒤면 API가 칸을 가진 노드들에 `ReadOpenUsage{vms}`(피어 RPC, 기존 `fan_out.rs`)를 물어
  더하고 `open: true`를 단다. 꺼진 노드의 열린 칸은 빠지고 `coverage`에 드러난다.
- 최대 범위 10년, 단계 점 수 ≤ 1000(넘으면 400).

### 7.2 권한
- 새 권한을 더하지 않는다(§12-6에서 물음): **구간의 폴더에 `system.read`** 가 있으면 그 구간을 본다. 지금 VM이 있는 폴더가 아니라 **그때 폴더**
  — 다른 폴더로 옮겨 간 VM의 옛 구간은 옛 폴더를 볼 수 있는 사람이 본다(쇼백이 맞음). 지운 폴더의 구간은 루트에 `system.read`가 있는 사람만.
- VM 목록 줄은 볼 수 있는 구간만 더한다(그 사람 몫). 응답 `hidden_segments`(수)로 가려진 것이 있음을 알린다.
- 지운 VM도 그 규칙 그대로 보인다(VM 상세가 없으므로 `/usage/vms/{id}` 화면이 대신).

### 7.3 내보내기 — 결정적
- CSV(RFC 4180, UTF-8 BOM 없음, LF), 열 순서·이름 고정(영어 snake_case), 시각은 ISO 8601 UTC(`2026-12-03T05:00:00Z`) + 요청 시간대 열 하나,
  줄 차례 = (폴더 경로, VM 이름, VM id), 소수는 고정 셋째 자리, 원 정수 칸 같이.
- 같은 질의·같은 장부면 **바이트까지 같다**: 만든 시각은 본문이 아니라 머리 `Orbivisor-Generated-At`, 장부 위치는 `Orbivisor-Metering-Index`
  (적용한 Raft index). JSON도 같은 규칙(열쇠 차례 고정).
- 행 수 한도 없음(흘려 냄), 감사 로그에 `usage.export`(누가·범위·폴더).

### 7.4 CLI
`orbivisorctl usage [--from --until | --period this-month] [--folder] [--tz] [-o csv|json|table]`, `usage vm <name|id> [--step day]`(구간 표 +
단계 표), `usage folders`, `usage volumes --unattached`. 표의 시각은 절대·연도 포함.

## 8. 섞인 판·데이터 형식·기능·예산 (설계 물음 7)

### 8.1 기능·섞인 판
- 기능 상수 `metering`(`node.rs` FEATURES 끝, `AI_ASSISTANT` 뒤). **모든 노드가 가질 때만**: status 쓰기 싸기(§5.1), `Meter` 명령 내기(옛 노드는 모르는
  명령을 오류로 다룬다 — `types.rs:56-58`의 원칙), 활성화.
- 섞인 동안 아무것도 쓰지 않는다 → 그동안의 사용은 장부에 없다(화면에 "모든 노드를 올리면 계량이 시작됩니다").

### 8.2 활성화·끄기
- 설정 `SettingsSpec.metering{enabled, hourly_retention_days(기본 400, 31~1100), retention_years(기본 5, 1~10)}`. 리더(janitor tick)가 모든 노드가
  기능을 알고 설정이 없으면 한 번 `enabled: true`를 쓴다(시스템 감사) — 업그레이드한 클러스터에도 켠다(§12-7에서 물음; 계량은 동작을 바꾸지 않고
  못 잰 과거는 되찾을 수 없으므로). 이 엔트리가 `baseline`(C15)이고 `meta`의 "계량 시작"이다.
- 끄면(`enabled: false`) 사건·`Meter`를 내지 않고, 다시 켜면 새 `baseline`. 끈 동안은 `before_start`처럼 빈 구간.

### 8.3 데이터 형식
- `metering.redb`는 새 파일 — 앞 판은 보지 않는다. Raft 로그의 `Meter` 명령·싼 status 쓰기는 앞 판이 **로그를 다시 적용할 때** 풀지 못한다.
  계획 73·76·81·86처럼 **번호는 1 그대로**, `data-format.txt`에 판단을 적고 "계량을 켠 뒤 옛 판으로 되돌리기는 지원하지 않는다(로그가 스냅샷으로
  잘린 뒤 + 설정 `metering: null`이면 됨)"를 알고 받아들인 제한으로 둔다. `metering.redb` 머리의 자체 판 번호가 곁 장부 형식을 지킨다(모르는 판이면
  그 파일만 옆으로 치우고 이웃에서 다시 받음 — §4.4).

### 8.4 성능 예산
| 곳 | 예산 |
|---|---|
| 적용 때 모양 견주기(사건 없음) | VM 쓰기당 ≤ 20 µs(앞 값 풀기 포함), 곁 장부 쓰기는 사건이 있는 배치만 |
| 계량기 | 표본기 읽기에 tap당 sysfs 2개(패킷) + `ifindex` 1개 더함, 5초 tick 시간 +5 % 이하, 체크포인트 1분 1회 |
| Raft | 노드당 시간당 엔트리 1~4개, status 쓰기마다 +~100 B |
| 질의 | VM 하나 1년(단계 날) ≤ 200 ms, VM 1,000개 한 달 표 ≤ 1 s(날 합 + 시간 칸), 내보내기 1,000 VM × 한 달 시간 단위 ≤ 5 s |
| 디스크 | 1,000 VM 정상 상태 ≤ 0.5 GiB/구성원(§4.3) |
| 웹 | 첫 화면 묶음 예산(계획 77·80, 479 KB) 그대로 — 사용량 화면은 늦게 받는 조각 |

## 9. 시험 (설계 물음 7)
- **순수(types)**: `shape_of`·`diff`(C1~C15 각각의 앞/뒤 VM으로 사건 0/1개와 값), 구간 맞추기(VM 붙음 ∩ 볼륨 크기), 기간 자르기(시간대
  Asia/Seoul·America/New_York DST 바뀌는 날·Asia/Kolkata +05:30), 정수 셈·마지막 반올림, `coverage`.
- **계량기**: tap 초기화(ifindex 바뀜·값 줄어듦), NIC 핫플러그, 디스크 장치 붙이기·떼기, QEMU 재시작(pid·started_at 바뀜), 데몬 재시작 뒤 같은
  인스턴스의 차이 되찾기(정시 넘음 → 나눔·`estimated`), 마지막 읽기, 게스트 기준 방향(rx/tx 거꾸로), 패킷.
- **한 번만**: 같은 `Meter` 두 번 적용·높은 `rev` 덮어쓰기·낮은 `rev` 무시, 곁 장부 커밋 뒤·Raft 커밋 전 죽음을 흉내 내 다시 적용.
- **마이그레이션 중간**: 원본·대상 칸이 같은 시간에 따로, 합 = 두 노드 tap 차이 합(겹침 0).
- **지우기·보존**: VM 지운 뒤 질의, 같은 id로 살림, 400일 지난 칸 접기 뒤 합 그대로, 1년치를 넣고 지우기 10바퀴 뒤 파일 크기가 정상 상태 ±10 %.
- **메우기**: 구성원 하나를 멈추고 로그 5000개 넘게 쓴 뒤 스냅샷으로 따라잡게 → 빈 구간 탐지 → 이웃에서 받음 → 세 구성원의 장부 요약(FNV)이 같음.
- **섞인 판**: 기능 없는 노드가 있으면 싸기·`Meter`·활성화 없음(옛 노드 흉내 시험).
- **내보내기 결정성**: 같은 질의 두 번 → 바이트 같음, 차례·소수·시간대 열.
- **권한**: 폴더 사용자는 자기 폴더 구간만, 옮긴 VM의 구간 나뉨, 지운 폴더 → 루트만.
- **e2e·실험실**(단계 계획의 마지막 단계): 1 vCPU로 켬 → (시계를 앞당긴 시험 시계로) 3일 뒤 2 vCPU 핫플러그 → 메모리 늘림·줄임 → 볼륨 늘림·새 볼륨으로
  바꿈 → 마이그레이션 → 지움; 화면·CSV가 그 구간을 그대로 보이고, 실험실에서 `iperf3`·`ping -c N`으로 낸 패킷 수와 장부의 패킷 합이 1 % 안.

## 10. 화면 (설계 물음 6)

### 10.1 자리 — VM 묶음 안 "사용량"
- 사이드바 VM 묶음(`web/src/layout/nav.ts` `id: "vms"` :124)에 항목 `usage`("사용량", `/usage`)를 템플릿 뒤에 둔다.
- 거절: **관리**(아래 고정, 항목 4개 규칙 — `nav.test.ts:64`, 주로 admin 화면인데 폴더 사용자도 자기 사용량을 봐야 함), **새 "보고" 묶음**(항목 하나짜리
  묶음은 메뉴 높이만 늘림 — 계획 80 "최소 메뉴"), **용량 계획 탭**(노드·물리 용량이지 VM별 사용이 아님).
- 화면 탭(T1 목록 틀): **VM별 · 폴더별 · 붙지 않은 볼륨**.

### 10.2 `/usage` VM별 (T1)
```
사용량                                                        [내보내기 ▾ CSV·JSON]
[VM별] [폴더별] [붙지 않은 볼륨]
기간 [이번 달 ▾]  2026-12-01 00:00 ~ 2026-12-03 14:27 (Asia/Seoul)   기준 [실행 ▾ | 할당]
[찾기] [폴더: /prod ×] [지운 VM 포함 □] [템플릿 포함 □]                         [열]
 이름      폴더    실행 시간  vCPU·시간  메모리 GiB·시간  디스크 GiB·시간  받음 패킷  보냄 패킷  받음   보냄   덮음
 web-01   /prod   62.450     124.900    249.800          1,248.0         12.4 M     9.1 M     3.2 GiB 1.1 GiB 100 %
 db-01 ⓘ  /prod   62.450     187.350    …                                                                 97 % ⚠
 old-vm (지움)  /dev  12.000 …
                                                                  합계 줄(아래 고정)
```
- 기간 고르기: 지난 1시간·1일·1주·1달·1년 / 오늘·어제·이번 주·지난주·이번 달·지난달·올해 / 사용자 지정(날짜·시각, 연도 포함). 고른 창을 늘 절대 시각으로
  한 줄에 적는다(제품 규칙 — 장부 화면은 상대 시각을 쓰지 않음).
- 기준 전환 "실행 | 할당"은 vCPU·메모리 열만 바꾼다(디스크는 늘 있는 동안). 숫자 오른쪽 맞춤·고정폭, 큰 수는 묶음(12.4 M) + 툴팁에 정확한 값.
- 덮음 < 99 %면 주의 표시와 툴팁(품질 목록). 닫지 않은 지금 시간이 들면 머리에 "지금 시간 포함 — 확정 아님".
- 줄을 누르면 VM의 사용량(살아 있으면 VM 상세 모니터 › 사용량, 지웠으면 `/usage/vms/<id>` — 같은 부품의 넓은 서랍 T2).
- `DataTable`만(차분한 표 규칙 — 열 폭 고정, 실시간 값 없음 → 떨림 없음), 휴대폰은 카드(이름·실행 시간·vCPU·시간·받음/보냄 패킷).

### 10.3 폴더별 · 붙지 않은 볼륨
- 폴더별: 트리 표(펼침), 열은 VM별과 같고 하위 포함 합, "옮긴 VM은 기간 안에서 나뉨" 도움말 한 줄.
- 붙지 않은 볼륨: 이름·풀·풀 폴더·크기·GiB·시간·마지막으로 붙었던 VM.

### 10.4 VM 상세 — 모니터 탭 안 "사용량" (탭 수 7 그대로)
VM 상세 탭은 이미 7개(개요·모니터·하드웨어·스냅샷과 백업·게스트·기록·권한 — `VmDetailPage.tsx:98-124`)이고 틀 규칙은 "7개까지, 넘으면 합친다"
(screen-audit §4.2-1). 그래서 탭을 더하지 않고 **모니터 탭에 보기 전환** `[지표 | 사용량]`(`?tab=monitor&view=usage`)을 둔다 — 같은 기간 고르기를 쓴다.

```
[지표] [사용량]                       [지난 1달 ▾]  2026-11-03 14:00 ~ 2026-12-03 14:27      [CSV]
할당 ───────────────────────────────────────────────────────────────────
vCPU     1 ▁▁▁▁▁▁▁▁▁┃2 ▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔   (계단, 꺼진 구간은 빗금)
메모리   2 GiB ▁▁▁▁▁▁▁▁▁┃4 GiB ▔▔▔▔▔▔┃3 GiB ▔▔▔▔▔▔▔▔
디스크   root 20 GiB ▁▁▁▁▁┃40 GiB ▔▔▔▔ + data 100 GiB ▔▔▔▔
         ┃ = 바뀐 곳: 누르면 "2026-11-06 10:12 · kim(웹) · vCPU 1 → 2 · 핫플러그" (감사 줄 링크)
         ◇ = 다음 재시작 때 적용될 값
합계  실행 712.4 h · vCPU·시간 1,301.2 · 메모리 GiB·시간 2,480.0 · 디스크 GiB·시간 30,120 · 덮음 99.6 %
네트워크 ─── [날별 ▾ 시간별·날별·주별·달별]  [패킷 | 바이트]
 받음 ▆▆▃▇▆▂▁ …  보냄 ▃▃▂▅▃▁▁ …  (막대 = 그 칸 합, 올리면 정확한 값·품질)
 합계 받음 12,402,113 패킷 (3.2 GiB) · 보냄 9,104,552 패킷 (1.1 GiB)
CPU 초 · 디스크 읽기/쓰기 ─── 같은 막대(접힘)
```
- 계단 차트: 구간 API 그대로(점 수 = 바뀜 수 — 가볍다). 색은 자원 고정색(계획 80), 할당선 규칙(회색 점선)은 차트 쪽 기존 것을 따름.
- 막대 단위는 기간에 맞춰 기본을 고른다(1시간·1일 → 시간별, 1주·1달 → 날별, 1년 → 달별) — 사용자가 바꿀 수 있음.
- 표로 보기(접기): 구간 표(시작·끝·전원·vCPU·메모리·디스크·누가·무엇으로), 단계 표.

### 10.5 모니터 탭 "지표"의 네트워크 차트에 기간 합
- 지금 네트워크 차트(`web/src/charts/metrics.ts` `VM_CHARTS` :41-46, 비율 bytes/s) 머리 통계 줄에 **"이 기간 받음 12.4 M 패킷 · 3.2 GiB / 보냄 …"**을
  더한다(같은 기간 고르기 1시간·1일·1주·1달·1년). 값은 장부 질의(`/usage/vms/{id}` 합계)에서 오고 창은 정시 단위라 툴팁에 실제 창을 적는다.
  RRD에 패킷 열은 더하지 않는다(장부 막대가 그 몫 — §4.2 c).

### 10.6 낱말(ko/en)
사용량 Usage · 계량 metering(문서·설정에서만) · 실행 시간 Running hours · vCPU·시간 vCPU-hours · 메모리 GiB·시간 Memory GiB-hours · 디스크 GiB·시간
Disk GiB-hours · 받은/보낸 패킷 Packets received/sent · 덮음 Coverage · 확정 아님 Not final · 다음 재시작 때 On next restart · 붙지 않은 볼륨 Unattached volumes.
"할당"·"실행"은 대시보드 2차 낱말 그대로.

## 11. 범위 밖·후속 (설계 물음 8)
- **요금·청구**: 요금표(rate card), 청구서·세금·통화·할인, 기간 마감·잠금 — 장부는 입력만 낸다. 다음 계획 후보: "요금표 + 폴더 쇼백(비용 보기)".
- **쇼백**: 폴더별 비용(요금표가 있어야 함). 이 계획은 폴더별 **양**까지.
- **할당량**(계획 62 폴더 할당량)과 사용량 연결·초과 알림.
- 스냅샷·백업이 차지한 저장소, thin 볼륨의 실제 쓴 바이트, 떠 있는 IP·부하 분산기·라우터, 장치 통과, 노드 패킷.
- 바깥 빌링용 누적 카운터 `/metrics` 내보내기(`orbivisor_vm_net_rx_packets_total` 등), 웹훅으로 마감된 시간 칸 밀어 보내기.
- 여러 클러스터(원격·DR) 장부 합치기.

## 12. 주인에게 물을 것 (권고 기본값과 함께)
1. **화면 기본 청구 기준** — vCPU·메모리를 **실행 기준**(켠 동안)으로 보일까, 할당 기준(VM이 있는 동안)으로? 권고: 화면 기본 **실행**, 전환으로 할당,
   API·CSV는 둘 다.
2. **보존 기간** — 권고: 시간 단위 **400일**(지난해 같은 달과 견줄 수 있게), 날 합·바뀜 기록 **5년**(장부 보존 관행). 1,000 VM에서 구성원마다 ≤ 0.5 GiB.
3. **꺼진 VM의 디스크** — 꺼져 있어도 디스크 GiB·시간을 셀까? 권고: **셈**(저장소는 계속 차지 — VMware도 꺼진 VM에 저장소만 매기는 선택을 둔다).
   붙지 않은 볼륨도 따로 보임.
4. **템플릿** — 권고: 장부에는 남기되 화면·CSV 기본에서 뺌("템플릿 포함" 체크).
5. **패킷 버림·오류** — 권고: 넣지 않음(받지 못한 것은 청구 대상 아님).
6. **누가 보나** — 권고: 새 권한 없이 그 폴더의 `system.read`(자기 VM의 사용량은 자기가 봄). 대안: 새 권한 `usage.read`(관리자가 따로 줌 —
   사용량을 고객에게 숨기고 싶을 때).
7. **업그레이드한 클러스터에서 자동으로 켜기** — 권고: **켬**(동작 변화 없음, 지나간 시간은 되찾을 수 없음). 대가: 켠 뒤 옛 판으로 되돌리기 미지원(§8.3).
8. **볼륨 "낮추기"** — 지금 볼륨은 늘리기만 된다(§1.5). 줄이기 기능을 더할까? 권고: **더하지 않음**(파일 시스템을 깨뜨릴 위험), 장부는 새 볼륨으로
   바꾸기·떼기를 그대로 반영.

**결정(추천안 채택, 2026-12-03)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 87-1·87-2 구현 기준):
1. 화면 기본은 **실행 기준**, 전환으로 할당 기준. API·CSV는 둘 다 낸다(`AllocTotals`의 `*_running`·`*_allocated`).
2. 보존: 시간 칸 **400일**(설정 31~1100), 날 합·바뀜 사건 **5년**(설정 1~10). 보존이 지나도 주체마다 기간 앞의 마지막 사건은 남긴다(지금 모양의 근거).
3. 꺼진 VM의 디스크도 **센다**(`attach_join`은 전원과 무관). 붙지 않은 볼륨은 볼륨 사건으로 따로 남아 87-4가 목록으로 낸다.
4. 템플릿은 장부에 **남기고**(`BillingShape.template`) 화면·CSV 기본에서 뺀다(87-4·87-5).
5. 패킷 버림·오류는 **넣지 않는다**.
6. 보기 권한은 새 권한 없이 그 구간 폴더의 **`system.read`**(87-4).
7. 업그레이드한 클러스터도 모든 노드가 기능 `metering`을 알리면 리더가 **한 번 켠다**(설정 `metering`이 없을 때만 — 사람이 끈 것은 다시 켜지 않음). 켠 뒤 옛 판으로
   되돌리기는 지원하지 않는다.
8. 볼륨 줄이기 기능은 **더하지 않는다**.

## 13. 구현 메모(87-1·87-2 — 설계와 달라진 점)
- **사건 열쇠**는 `(주체 종류, 주체, raft_index)`이고 시각은 값에 둔다(§4.3의 `at_ms`를 열쇠에서 뺌). 스냅샷으로 따라잡은 구성원이 같은 엔트리에서 앞
  사건을 모른 채 다른 시각을 셀 수 있어, 열쇠에 시각이 있으면 메운 뒤 같은 사건이 두 줄이 된다. index 차례 = 적용 차례이고 주체마다 시각이 줄지 않으므로
  시간 차례와 같다. 보존·메우기는 따로 둔 차례 표 `event_seq (index, 종류, 주체) → 시각`으로 찾는다.
- **주체마다 단조 시각**은 "이 주체의 더 작은 index 사건의 시각"과 견준다(주체 요약의 마지막 시각이 아니라) — 다시 적용해도 같은 값이다.
- **책갈피**(곁 장부가 어디까지 적용했나 + 지금까지 본 리더 시각)는 곁 장부가 아니라 `cluster.redb` 메타 키 `metering_bookmark` 하나에 적용과 같은 거래로
  둔다(약 80 B, 스냅샷에는 안 실림). 그래야 사건이 없는 묶음은 곁 장부 거래를 열지 않아(묶음마다 fsync 하나 더 하지 않음) 적용이 빨라지고, 곁 장부 커밋 →
  `cluster.redb` 커밋 사이에 죽으면 책갈피도 함께 되돌아가 다시 적용한다. 책갈피의 장부 인스턴스 id가 다르면(파일을 새로 만듦) `[1, index-1]`이 빈 구간이다.
  빈 구간은 계량을 켠 적이 있을 때만 적는다(업그레이드 직후 처음 적용은 빈 구간이 아니다).
- **출처 없는 엔트리의 시각**: reconciler·HA처럼 출처 없이 온 VM·볼륨 status 쓰기는 `Cluster::attribute`가 아니라 **리더**가 `ChangeMeta::system()`으로 싼다
  (`leader::execute`) — 그래서 HA·펜싱이 바꾼 전원도 리더 시각을 받는다. 출처(작업 지역 값)가 있는 쓰기(핫플러그 Task 등)는 `attribute`가 그 출처로 싼다.
  "모든 노드가 기능을 아나"는 1초 기억(`FeatureGate`)한다 — 노드 300개 규모에서 쓰기마다 노드 목록을 풀지 않게. 그래도 싸지 않은 엔트리(섞인 판·HA의 spec
  쓰기)가 사건을 내면 책갈피의 "지금까지 본 리더 시각"을 쓰고 `approx_time: true`를 단다.
- **볼륨 status 쓰기는 사건이 없다**: 볼륨 청구 모양은 spec(크기·풀·형식·기반·내용)과 이름에서만 온다. 풀을 이름으로 찾는 일(풀 id·백엔드·폴더)은 spec이 바뀌었을 때만 한다 —
  풀의 폴더를 옮기거나 풀 이름을 바꾼 것은 그 볼륨의 다음 사건에 반영된다.
- **도는 VM의 디스크**는 도는 QEMU의 기록(`hardware.disks`)이다(실효). 스펙에만 붙인 디스크는 핫플러그가 반영할 때 사건이 된다.
- **사건 값**은 `MeterEvent` JSON을 lz4로 줄인 것(잰 값 186 B). **시간 칸 날 줄**은 칸마다 varint(시간·노드·인스턴스·rev·Raft index·값 열하나·품질 + VM) 묶음을
  lz4로 줄인 것(24칸 461 B — §4.3 견적 0.6 KiB 안). 칸마다 그 칸을 쓴 Raft index를 두어 메우기가 날 줄을 훑어 구간의 칸을 찾는다(87-3이 `Meter`로 채운다).
  **날 합**도 varint 묶음(41 B). 두 표의 열쇠는 §4.3의 `(vm, day)`가 아니라 **`(day, vm)`**이다 — 시간마다 모든 VM의 칸이 함께 오므로 열쇠가
  `(vm, day)`면 잎 페이지가 반씩 갈라져 할당이 1.6배가 됐다(아래 잰 값). 날이 앞이면 쓰기가 뒤에 붙고 보존도 날 범위 하나로 지운다. VM 하나의 한 해는 날마다
  한 번 찾는다(365번 — 87-4 질의 예산 200 ms 안).
- **잰 크기**(`full_scale_ledger_size`, 릴리스, 1,000 VM): 시간 칸 400일 400,000줄 203 MiB + 날 합 5년 1,826,000줄 108 MiB + 사건 VM마다 50개(5만 줄) 12 MiB =
  저장 323 MiB, **할당 358.5 MiB**(열쇠 `(vm, day)`였을 때 521 MiB). 파일은 redb가 두 배씩 늘려 514 MiB 계단에 있다(`compact()`하면 359 MiB) — 설계 예산
  "구성원당 ≤ 0.5 GiB"는 살아 있는 자료로는 맞고 파일 계단으로는 살짝 넘는다. 사건은 하루 두 번 껐다 켜는 VM(해마다 730개)이면 5년에 VM마다 약 0.8 MiB(1,000 VM
  ≈ 0.8 GiB)라 그런 쓰임에서는 예산을 넘는다 — 87-7 soak에서 보고 넘으면 사건 값을 이진 부호로 줄인다. 넣고 보존 정리하기 12바퀴 시험에서 파일은 4바퀴째부터
  같은 크기(868 KiB)에 머문다.
- **적용 비용**(`apply_stays_fast_on_ten_thousand_writes`, 릴리스, 메모리 저장소, 100개 묶음): 계량 없는 VM status 쓰기 1.7 µs/엔트리, 계량이 켜져 있고 사건이
  없으면 2.0 µs(+0.3), 사건이 있으면 2.3 µs — 설계 예산 20 µs 안. 사건 없는 묶음은 곁 장부 거래를 열지 않는다.
- **메우기 쪽**(`MeteringPage`)은 그 구간에서 열리거나 닫힌 켜진 구간(`active`)도 싣는다. 피어 RPC `ReadMeteringRange`는 답하는 구성원이 그 구간을 다 적용했고
  자기 빈 구간과 겹치지 않을 때만 준다. 메우기·보존은 정리 작업 tick(10초)이 구성원마다 부른다(`orbivisor-api/src/metering.rs`), 쓰기는 저장소 스레드에서.
- 관찰 노드도 파일을 열지만(구성원 ↔ 관찰 노드 전환 때문에) 적용하지 않으며, 다시 구성원이 되면 책갈피가 빈 구간을 알린다.
