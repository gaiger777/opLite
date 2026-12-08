# GPU — "GPU를 통째로·쪼개서(MIG)·나눠서(vGPU) VM에 주고, GPU 노드에만 놓고, 어디로 옮기든 GPU 노드로 가며, 노드와 VM의 GPU를 본다" (설계)

상위 설계: 계획 53 최적 배치·균형 조정기(`placement`·`scheduler::fits`), 계획 54 실행 중 하드웨어(`RunningHardware`), 계획 55 로컬 디스크 HA, 계획 60·81 지표 기록(RRD)·용량 예측·
HA 시뮬레이션, 계획 62 폴더·권한·할당량, 계획 64 NUMA·CPU 고정, 계획 73 선언형·Terraform, 계획 79 데이터 형식·섞인 판, 계획 82 하드웨어 감시, 계획 86 오버커밋,
계획 87 사용량 계량, 계획 90 fleet, 계획 93 에너지(DPM).

주인의 요청(2026-12-08):
1. passthrough, MIG, vGPU
2. VM을 만들 때 GPU를 고르면 GPU 노드에만 놓이게 — 자동·수동 둘 다
3. 그러려면 OpenStack 호스트 집합(host aggregate)처럼 노드를 묶는 방법(폴더를 쓰거나 종류로 나누거나)
4. VM GPU 모니터링·GPU 노드 모니터링 화면
5. GPU VM이 노드 사이를 움직이는 모든 길(백업·DR·복원·마이그레이션 등)은 GPU 노드로만
6. 그 밖에 필요한 것을 생각해 가장 좋은 방안으로

주인은 물음 없이 권고안으로 끝까지 나아가길 바란다. 결정은 이 문서에 적고, 물음은 §19에 권고 기본값과 함께 둔다.

**목표**
- 노드가 자기 GPU(PCI 장치·IOMMU 그룹·드라이버·vGPU 형식·MIG)를 찾아 알린다.
- 클러스터 자원 **GPU 풀**이 "이 GPU들을 이렇게 쓴다"(통째로 / vGPU 형식 / MIG 배치)를 정한다.
- VM은 "이 풀에서 이 프로필 N개"를 청한다.
- 배치기는 GPU 자리가 있는 노드만 고른다. VM을 켜는 노드가 실제 장치를 골라 QEMU에 붙인다.
- **노드 그룹**(호스트 집합)으로 노드를 묶고, 배치 규칙·GPU 풀·VM이 그룹을 가리킨다.
- 노드를 고르는 모든 길(새로 켜기·HA·비우기·DRS·DPM·복원·되돌리기·복제·DR·fleet)이 같은 GPU 조건을 지난다.
- GPU 지표(사용률·메모리·온도·전력·ECC·Xid)를 노드·VM마다 RRD·Prometheus·웹에 보인다.
- 할당량·계량·경보·권한을 GPU까지 넓힌다.

---

## 1. 지금 있는 것 (조사 2026-12-08, main `3cc07627`)

### 1.1 배치
- 새 VM과 켜기: `vms::prepare_with`(`orbivisor-api/src/vms.rs:310`)가 `scheduler::schedule_with`(`scheduler.rs:947`) → `placement::candidates_with`(`placement.rs:206`)를 부른다.
  후보를 거르는 것은 `vm_fits`와 빈 `hard_violations`이고, 순위는 `compare`(HA 그룹 우선순위 → soft 벌점 → 부하 → 남은 메모리 → id)다.
- 노드 조건은 모두 `scheduler::fits`(`scheduler.rs:1344`) 한 곳이다. 차례는 템플릿·위트니스·온라인·유지보수·종료·HA·arch·디스크 닿음·풀·브리지·SDN·physnet·
  방화벽·QoS·TPM/SB(`firmware_caps`)·`cpu_fits`·`numa_fits`(계획 64 `Assign`)·`room_check_as`(계획 86)다.
- 배치 규칙 `PlacementRuleSpec`(`orbivisor-types/src/placement.rs:96`)은 VM↔VM·VM↔노드 hard/soft 규칙이고, 노드는 이름 목록이나 `node_tag`(`key=value` 레이블)로 고른다.
  노드 레이블은 `Resource.labels`이고 `node label` CLI와 `PUT /nodes/{key}`로 바꾼다. HA 그룹(`HaGroupSpec`)은 노드와 우선순위·`restricted`다.
- **노드 그룹(호스트 집합) 자원은 없다.** 폴더(계획 62)는 VM·네트워크·풀만 담는다(`FolderKind::of`, `folder.rs:105`).

### 1.2 VM이 노드를 고르는 길 (모두 `fits()`에 닿지만 감싸는 함수는 길마다 다르다)
| 길 | 자리 | 감싸는 함수 |
|---|---|---|
| 만들기·켜기·고치기 | `vms.rs` `create_vm`·`write_spec`·`start_spec` | `prepare`·`schedule_with` |
| 라이브 마이그레이션 | `migrate_vm` → `check_migration` | `migration_fits` |
| HA 다시 켜기 | `ha.rs` `recover_vm` → `recovery_pick` → `pick` | `vm_fits_admit`·`replica_fits_admit` |
| HA 옮기기·되돌아가기 | `pick_live`·`target` | `replica_migration_fits*` |
| DRS(균형 조정) | `balance.rs` `plan`·`fix_rules`·`target_ok` | `candidates_with` |
| 비우기·유지보수 | `tasks/drain.rs` `pick_target` | 따로 도는 고리 + `migration_fits_with` |
| DPM 대기 | `power_manager.rs` → 비우기 | 비우기 길 |
| 백업 복원 | `backups.rs` `restore_backup` → `restore_store_node` | **`fits()`를 부르지 않음**(저장소 닿음만) |
| 스냅샷 되돌리기 | `snapshots.rs` `revert_snapshot` | `prepare` |
| 복제·템플릿 배포 | `tasks/clone.rs` `start_node` | `node_fits`·`schedule` |
| fleet 받는 쪽 | `fleet_incoming.rs` `plan` | 후보마다 `prepare_with` |
| DR 전환 | `dr/scheduler.rs` | `act_on_vm("start")` → 켜기 길 |

### 1.3 장치·하드웨어
- `VmSpec`(`vm.rs:39`)에는 디스크·NIC·CD-ROM·cloud-init·TPM·SB·게스트 에이전트·NUMA·hugepages가 있다. **hostdev·vfio·PCI 칸은 없다.**
- QEMU 명령은 `build_cmdline`(`orbivisor-qemu/src/cmdline.rs:68`)이 만든다. 핫플러그 `pcie-root-port` 자리, `check_compat`·`check_layout`(`HostProfile`)이 있다.
- `NodeStatus`(`node.rs:78`)에는 cpus·메모리·arch·`topology`(계획 64)·`hardware`(계획 82, 건강)·`power`(계획 93)가 있다.
  **PCI 목록·IOMMU·vfio·mdev·NVIDIA 읽기는 어디에도 없다.** 유일하게 걸리는 "GPU"는 흉내 화면 장치 `virtio-gpu-pci`다.

### 1.4 지표·경보·계량
- 지표는 노드 `orbivisord/src/metrics/{sampler,host,store,rrd,history}.rs`가 5초마다 모아 `{data}/metrics/node.rrd`·`vm/{id}.rrd`·`power/node.rrd`에 둔다.
- Prometheus는 `orbivisor-api/src/prometheus.rs`(`orbivisor_node_*`·`orbivisor_vm_*`)이고, 열 목록은 `NODE_FIELDS`·`VM_FIELDS`·`POWER_FIELDS`(`metrics.rs:363–398`)다.
- 기능 목록은 `FEATURES`(`node.rs:471–550`)이고, 막는 곳은 `cluster::require_feature`(409 `cluster_upgrading`)다.

---

## 2. 조사 — 다른 곳은 어떻게 하나

- **Proxmox VE 8**: "자원 매핑(Resource Mappings)"이 클러스터 이름 하나에 노드마다 PCI 장치를 묶는다. VM은 매핑을 가리키므로 HA·마이그레이션 대상을 그 매핑이 있는 노드로 좁힌다.
  mdev(vGPU) 형식도 매핑에 둔다. 권한은 `Mapping.Use`다. 실행 중 마이그레이션은 장치가 VFIO 마이그레이션을 지원할 때만이고(실험적), passthrough는 메모리 스냅샷을 막는다.
- **OpenStack Nova**: 호스트 집합(aggregate)은 노드를 여러 집합에 담고 메타데이터를 단다. flavor의 `extra_specs`가 집합 메타데이터와 맞는 노드로 거른다
  (`AggregateInstanceExtraSpecsFilter`, Placement의 "필요한 특성"). GPU는 `pci_passthrough:alias`(PCI 별칭)나 `resources:VGPU=1`(Placement 자원 공급자, vGPU 형식마다
  자원 공급자 하나)로 청한다. "격리된 집합"(GPU 노드에 GPU가 아닌 VM을 두지 않기)은 필요한 특성·금지 특성으로 한다.
- **VMware vSphere**: 하드웨어 가속 그래픽은 공유 vGPU(NVIDIA 프로필, `grid_a100-4c` 등)와 DirectPath I/O다. vGPU VM은 vMotion이 되지만 DirectPath는 안 된다.
  DRS는 vGPU VM의 GPU 자리를 고려하고, 유지보수 때 옮길 수 없는 VM은 사람이 꺼야 한다.
- **NVIDIA vGPU(KVM)**: 호스트에 vGPU 관리자(유료 NVIDIA AI Enterprise·vGPU 소프트웨어)를 깐다. 형식은 두 방식으로 드러난다.
  - Ampere 이전과 커널 6.8 이전: mdev(`/sys/bus/pci/devices/<BDF>/mdev_supported_types/nvidia-NNN` — `/sys/class/mdev_bus/<BDF>`와 같은 곳).
    형식 디렉터리마다 `name`(`GRID T4-1B`·`NVIDIA L40S-4Q`)·`description`(`num_heads=4, frl_config=60, framebuffer=2048M,
    max_resolution=4096x2160, max_instance=4`)·`available_instances`·`create`·`device_api`·`devices/`가 있다. 만들기는 `create`에 UUID를
    쓰고, 지우기는 `/sys/bus/mdev/devices/<UUID>/remove`에 `1`을 쓴다. SR-IOV가 없는(옛) GPU는 늘 mdev다.
  - vGPU 17 이후의 SR-IOV GPU(Ada·Hopper·Blackwell, Ampere A100·A30·A40 포함)를 RHEL 10·Ubuntu 24.04 이후에서: 벤더 VFIO 방식.
    VF는 NVIDIA 스크립트 `/usr/lib/nvidia/sriov-manage -e <PF>`로만 켠다(`sriov_numvfs`를 쓰지 않음, 리부트·드라이버 다시 싣기 뒤 꺼짐).
    VF마다 `/sys/bus/pci/devices/<VF>/nvidia/{creatable_vgpu_types,current_vgpu_type,vgpu_params}`가 있고, `creatable_vgpu_types`는
    머리 줄 `ID : vGPU Name` 아래 `557 : NVIDIA A40-1Q` 꼴의 표다. `current_vgpu_type`에 번호를 쓰면 만들어지고(그 뒤 그 VF의
    `creatable_vgpu_types`는 빔), `0`을 쓰면 지워진다.
  (2026-12-08 NVIDIA vGPU 안내서 "Installing and Configuring NVIDIA Virtual GPU Manager"로 확인.)
  - 시분할 vGPU는 GPU 하나에 **한 가지 형식만** 둔다. 섞인 크기 모드는 일부 GPU·판에만 있다.
  - **MIG-backed vGPU**(A100·A30·H100·H200·B200): 호스트가 MIG를 켜고 GPU 인스턴스를 만들면 그 인스턴스를 바탕으로 한 vGPU 형식(예: `A100-3-20C`)이 생긴다.
    MIG 명령(MIG 안내서 "Getting Started with MIG", 2026-12-08 확인): 켜기 `nvidia-smi -i <idx> -mig 1`(성공 `Enabled MIG Mode for GPU …`,
    쓰는 중이거나 리셋이 필요하면 `Warning: MIG mode is in pending enable state for GPU …:In use by another client` — 리부트나
    `nvidia-smi --gpu-reset`), 만들기 `nvidia-smi mig -i <idx> -cgi 9,3g.20gb -C`(GI와 기본 CI를 함께), 지우기는 CI 먼저 `-dci` 다음 GI `-dgi`,
    보기 `-lgip`(프로필)·`-lgi`(GI, 열 `Name Profile Instance Placement`). MIG-backed 형식이 어느 GI 위인지는 mdev의
    `nvidia/gpu_instance_id`로 본다. MIG 인스턴스는 리부트 뒤 사라지므로 노드가 다시 만든다.
  - KVM 위 vGPU 라이브 마이그레이션은 특정 드라이버·QEMU VFIO 마이그레이션 v2에서만 된다.
- **AMD·Intel**: AMD Instinct MxGPU·Intel Data Center GPU Flex·일부 Arc/iGPU는 SR-IOV VF를 VM에 통째로(VF passthrough) 준다. 모니터링은 sysfs
  (`gpu_busy_percent`·`mem_info_vram_used`·hwmon)이거나 `amd-smi`다.
- **모니터링**: NVIDIA는 NVML(`libnvidia-ml.so`)이 표준이고 DCGM exporter가 Prometheus 이름(`DCGM_FI_DEV_GPU_UTIL` 등)의 사실상 표준이다. vGPU마다의 사용률은
  NVML vGPU API(`nvmlDeviceGetVgpuUtilization`·`nvmlVgpuInstanceGetFbUsage`)가 준다. **passthrough GPU는 호스트가 못 본다**(장치가 vfio-pci에 묶여 있음).
  그래서 게스트 안에서 읽어야 한다.

---

## 3. 목표·목표 아님

### 3.1 목표
1. 노드 GPU 찾기와 준비 점검: PCI·IOMMU·vfio·NVIDIA vGPU 관리자·MIG·SR-IOV를 찾고, "이 노드는 passthrough/vGPU/MIG를 쓸 수 있나"와 그 까닭을 보인다.
2. **GPU 풀**(클러스터 자원): 이름·방식(`passthrough`·`vgpu`·`mig`)·고르는 조건(벤더/장치 id·모델·노드 그룹·노드)·vGPU 형식 허용 목록·MIG 배치.
3. VM GPU 청구 `VmSpec.gpus`: 풀·프로필·개수, 선택 장치(수동 고정).
   - 자동: 배치기가 GPU 자리가 있는 노드를 고른다.
   - 수동: `--node`와 선택 장치로 고정한다.
4. **노드 그룹**(호스트 집합): 노드를 여러 그룹에 담고, 배치 규칙·HA 그룹·GPU 풀·VM 배치가 그룹을 가리키며, "GPU 노드 아끼기"(GPU를 안 쓰는 VM은 피함)를 건다.
5. 모든 이동 길이 GPU 조건을 지난다(§9 표). GPU VM은 라이브로 옮기지 않으므로, 비우기·DPM·DRS는 정책에 따라 "꺼서 다른 GPU 노드에서 켜기"나 "막기"를 한다.
6. 모니터링: 노드 GPU 지표(NVML·sysfs) 5초 표본·RRD·Prometheus, vGPU/MIG VM 지표(NVML vGPU), passthrough VM 지표(게스트 에이전트로, 고르면).
   화면은 GPU 개요·노드 GPU 탭·VM GPU 탭·대시보드 카드다.
7. 경보 기본 규칙(Xid·ECC·온도·GPU 사라짐), 할당량(폴더마다 풀별 GPU 수), 계량(GPU 시간), 권한(`gpu.use`), 선언형·Terraform·OpenAPI·CLI.

### 3.2 목표 아님 (§18 후속)
- GPU VM의 **라이브 마이그레이션**(vGPU VFIO 마이그레이션 포함). 이 계획은 꺼서 옮기기만 한다. 하드웨어로 시험할 수 없기 때문이다.
- **동적 MIG**(켤 때 GI/CI를 만들고 끌 때 지우기). 이 계획은 풀에 적은 정적 배치만 한다.
- 섞인 크기 vGPU 모드, Intel GVT-g, 컨테이너 GPU, 게스트 드라이버·라이선스 서버(NLS) 관리.
- GPU 핫플러그. GPU를 바꾸려면 VM을 꺼야 한다.
- vGPU 관리자·드라이버 설치. 우리는 찾고 알리기만 한다. 설치는 안내서에 적는다.

---

## 4. 노드 GPU 찾기 (결정 1)

### 4.1 무엇을 읽나 (`orbivisor-driver/src/gpu/discover.rs`, sysfs 뿌리를 인자로 받아 시험에서 가짜 트리를 씀)
- `/sys/bus/pci/devices/*`에서 클래스 `0x0300`(VGA)·`0x0302`(3D)·`0x0380`(표시 기타)와, 클래스 `0x1200`(가속기 — 일부 데이터센터 GPU)을 읽는다.
  읽는 칸은 vendor·device·subsystem·`numa_node`·`iommu_group`·드라이버(`driver` 링크)·`sriov_totalvfs`/`sriov_numvfs`·`physfn`(VF인지)·`boot_vga`다.
- **IOMMU**: `/sys/kernel/iommu_groups/<n>/devices`. 그룹에 GPU와 그 오디오 함수(같은 slot의 `.1`)만 있으면 `isolated`이고, 다른 장치가 있으면 `shared`다.
  `shared`인 GPU를 passthrough하려면 그룹 전체를 줘야 하므로 막고 까닭을 보인다. ACS override는 쓰지 않는다.
- **IOMMU 켜짐**: `/sys/class/iommu/*`가 있는지. 없으면 커널 명령 줄 안내를 붙인다(`intel_iommu=on`·`amd_iommu=on`·`iommu=pt`. aarch64는 SMMU가 펌웨어에서 켜짐).
  인터럽트 재매핑도 본다. `/sys/module/vfio_iommu_type1/parameters/allow_unsafe_interrupts`가 0인데 재매핑이 꺼져 있으면(`/proc/interrupts`에 `IR-` 접두가 없음) 경고한다.
- **vfio**: `vfio-pci` 모듈이 실려 있는지(`/sys/bus/pci/drivers/vfio-pci`). 없으면 `modprobe vfio-pci`를 한 번 해 본다.
- **NVIDIA**:
  - `/proc/driver/nvidia/version`으로 드라이버 판을 읽는다. vGPU 관리자 여부는 `nvidia-vgpu-mgr`(`systemctl is-active nvidia-vgpu-mgr`)와
    `mdev_supported_types` 또는 `nvidia/creatable_vgpu_types`가 있는지로 본다.
  - 형식 목록은 mdev면 `mdev_supported_types/<t>/{name,description,available_instances}`, 벤더 VFIO면 VF의 `nvidia/creatable_vgpu_types`(번호·이름 표)다.
    `description`의 `max_instance`·`framebuffer`를 푼다. 이름의 앞말 `GRID `·`NVIDIA `는 뗀다(`L40S-4Q`). 벤더 VFIO 형식은 PF의 형식으로
    모으고(VF 하나가 형식을 가지면 그 VF 목록은 비므로 모든 VF의 합), 지금 형식은 VF `current_vgpu_type`(0이 아님)의 이름이다.
    벤더 VFIO에는 `max_instance`가 없어 `framebuffer`는 이름의 숫자(GB)에서, 자리 수는 켠 VF 수(장치 메모리를 알면 메모리÷framebuffer와 작은 쪽)로 둔다.
  - MIG는 NVML(§8.1)로 읽는다: MIG 모드, GPU 인스턴스·계산 인스턴스, 그 위의 MIG-backed vGPU 형식. NVML이 없으면 `nvidia-smi mig -lgi`·`-lgip`로 대신한다.
- **AMD·Intel SR-IOV**: VF 수(`sriov_numvfs`), VF가 `vfio-pci`에 묶일 수 있는지.

### 4.2 모양 — `NodeStatus.gpus: Option<NodeGpus>` (없으면 쓰지 않아 옛 노드도 푼다)
```text
NodeGpus { iommu: IommuState{enabled, interrupt_remapping}, vfio: bool,
           nvidia: Option<NvidiaHost{driver, vgpu_manager: bool, mode: mdev|vendor_vfio, nvml: bool}>,
           devices: Vec<GpuDevice>, error: Option<String> }
GpuDevice { address: "0000:41:00.0", vendor_id, device_id, vendor: nvidia|amd|intel|other, model: "NVIDIA A100 80GB PCIe",
            numa_node: Option<u32>, iommu_group: u32, isolation: isolated|shared{others: Vec<String>},
            driver: Option<String>, functions: Vec<String> /* 같은 slot의 오디오 등 */,
            vf_of: Option<String>, vfs: {total, enabled},
            memory_mib: Option<u64>, mig: Option<MigState{enabled, instances: Vec<MigInstance{gi, profile, placement}>}>,
            vgpu_types: Vec<VgpuType{id, name, framebuffer_mib, max_instances, mig_backed: bool}>,
            current_vgpu_type: Option<String>, in_use_by: Vec<Uuid> /* 지금 붙은 VM */ }
```
- 노드는 바뀔 때만 상태를 쓴다(기존 등록과 같은 비교). 찾기는 시작할 때, 60초마다, 그리고 VM을 켜고 끌 때 한 번 더 돈다.

### 4.3 준비 점검 (`GET /nodes/{key}/gpu-check`, CLI `node gpu check`)
- 표로 보인다: IOMMU·인터럽트 재매핑·vfio 모듈·장치마다 IOMMU 격리·드라이버 묶임·NVIDIA 관리자·NVML·MIG 모드·SR-IOV VF 수.
  줄마다 `ok|warn|fail`과 고칠 명령 한 줄을 붙인다(예: `grubby --update-kernel=ALL --args="intel_iommu=on iommu=pt"`).
- 우리가 바꾸는 것은 장치 드라이버 묶음(§7.2)과, 풀이 시킬 때의 MIG 모드·MIG 배치·VF 수(§5.3)뿐이다. 커널 명령 줄·모듈 설정은 바꾸지 않고 안내만 한다.

---

## 5. GPU 풀 (결정 2 — 새 Raft 종류 `GpuPool`)

### 5.1 왜 풀인가
- VM이 노드의 PCI 주소를 직접 가리키면 다른 노드로 갈 수 없다. Proxmox의 매핑과 OpenStack의 PCI 별칭·자원 공급자가 같은 까닭으로 이름을 둔다.
- 풀 하나는 "같은 방식으로 쓰는 같은 종류 GPU의 모음"이다. VM은 풀 이름과 프로필로 청하므로, 그 풀에 장치가 있는 노드면 어디든 갈 수 있다.

### 5.2 `GpuPoolSpec`
```text
GpuPoolSpec {
  mode: passthrough | vgpu | mig,
  // 어떤 장치가 이 풀에 드나 — 둘 중 하나
  select: Selector { vendor_id, device_ids: Vec<u16>,   // 예: 10de / [20b5]
                     model_contains: Option<String>,
                     node_group: Option<String>,        // 이 노드 그룹 노드만
                     nodes: Vec<String>,                // 비면 모든 노드
                     vf: bool },                        // passthrough에서 SR-IOV VF를 고름
        | devices: Vec<{node, address}>,               // 수동: 장치를 하나하나 적음
  // vgpu: 허용하는 vGPU 형식 이름(예: "L40S-4Q", "L40S-12Q"). 비면 노드가 보이는 모든 형식.
  vgpu_types: Vec<String>,
  // mig: GPU마다 둘 MIG 배치(프로필 이름 목록, 예: ["3g.40gb","2g.20gb","2g.20gb"])와 그 위의 vGPU 형식 허용 목록(vgpu_types)
  mig_layout: Vec<String>,
  description, enabled: bool (기본 true)
}
GpuPoolStatus { nodes: Vec<{node, devices: Vec<address>, ready: bool, error}>, capacity: Vec<{profile, total, used}> }
```
- 장치 하나는 풀 하나에만 든다. 겹치면 뒤에 만든 풀이 409 `gpu_device_taken`이고, 셀렉터로 겹치면 상태에 경고를 보이고 먼저 만든 풀이 갖는다.
- 상태(`status`)는 리더가 노드 `gpus`와 VM 할당을 합쳐 쓴다. 바뀔 때만 쓴다.
- 프로필:
  - `passthrough`는 프로필이 없다(장치 하나 = 1).
  - `vgpu`는 vGPU 형식 이름이다(`L40S-4Q`).
  - `mig`는 MIG-backed vGPU 형식 이름이다(`A100-3-20C`). 시분할 vGPU와 같은 방식으로 붙지만 MIG 인스턴스를 바탕으로 한다.
- 권고: **풀은 같은 모델끼리**다. 셀렉터 기본은 `device_ids` 하나다. 섞인 모델 풀은 만들 수 있지만 상태에 `mixed_models` 경고를 낸다.

### 5.3 풀이 노드에 시키는 것 (노드 `GpuKeeper`, 장치가 비었을 때만)
- `passthrough`: 장치(와 같은 slot의 함수)를 `vfio-pci`에 묶는다(§7.2). `vf: true`면 노드 설정 `gpu.vfs`(§5.4)대로 VF를 켠다.
- `vgpu`: NVIDIA vGPU 관리자가 있어야 한다. 없으면 풀 노드 상태가 `ready: false`이고 "nvidia vGPU manager not found"를 보인다. 장치는 nvidia 드라이버에 둔다.
- `mig`: GPU가 비었으면 MIG 모드를 켜고(`nvidia-smi -i <idx> -mig 1`, 다시 시작이 필요하면 상태에 "reset required"), `mig_layout`대로 GPU 인스턴스와
  계산 인스턴스를 만든다(`nvidia-smi mig -cgi … -C`). 지금 배치가 `mig_layout`과 다르고 쓰는 VM이 있으면 바꾸지 않고 `layout_pending`을 보인다.
- 풀을 지우거나 장치가 풀에서 빠지면 원래 드라이버로 되돌린다. MIG는 끄지 않는다(사람이 끔). 붙은 VM이 있으면 409 `gpu_pool_in_use`다.

### 5.4 노드 GPU 설정 (`NodeSpec.gpu: Option<NodeGpuConfig>`)
- `vfs: {address → count}`: SR-IOV VF 수(AMD·Intel·NVIDIA 벤더 VFIO vGPU). 리부트 뒤에도 노드가 다시 쓴다. NVIDIA는 수를 고를 수 없고 `sriov-manage -e`가
  모든 VF를 켠다(수가 0이 아니면 켬, 0이면 끔 `-d`). AMD·Intel은 `sriov_numvfs`에 쓴다(바꿀 때는 0을 먼저).
- `exclude: Vec<address>`: 이 노드에서 GPU로 쓰지 않을 장치(예: 호스트 콘솔용 `boot_vga`). 기본으로 `boot_vga=1`은 제외 후보로 보이고, passthrough 풀이 고르면 경고한다.

---

## 6. VM GPU 청구 (결정 3)

### 6.1 `VmSpec.gpus: Vec<GpuRequest>` (비면 쓰지 않음)
```text
GpuRequest { pool: String, profile: Option<String> /* vgpu·mig는 필수, passthrough는 없음 */,
             count: u8 /* 1..=8, 기본 1 */,
             device: Option<String> /* 수동: "0000:41:00.0" — 이때 VM의 spec.node도 있어야 함 */ ,
             display: bool /* 기본 false — 이 GPU를 주 화면으로(흉내 화면 끔) */,
             pin: hard|soft /* 수동 고정일 때만, 기본 hard */ }
VmSpec.gpu_guest_metrics: bool  // passthrough GPU 지표를 게스트 에이전트로 읽기(§10.1), 기본 false
```
- 한 VM에 여러 청구를 둘 수 있다(예: passthrough 2 + 다른 풀). 같은 풀 vgpu는 VM당 형식 하나다(NVIDIA는 VM당 다른 형식을 섞지 못함).
  VM당 vGPU가 여럿인 것은 형식이 `multi-vGPU`를 지원할 때만이다. 노드가 형식 설명에서 읽어 알리고, 아니면 400 `gpu_multi_vgpu_unsupported`다.
- **자동**: `device`가 없으면 배치기가 노드를 고르고, 그 노드가 장치를 고른다(§7.1).
- **수동**: `spec.node` + `device`면 그 장치에 고정한다. 그 장치가 그 노드의 그 풀에 있어야 한다(아니면 400 `gpu_device_not_in_pool`).
  수동 고정 VM은 다른 노드로 가지 않는다. HA는 고정을 따르고, `ha_may_violate`처럼 `--gpu-pin-soft`면 고정이 풀린다(§9).
- 펌웨어: passthrough·vGPU는 UEFI를 권한다. BIOS면 경고만 한다(큰 BAR는 `-global q35-pcihost.pci-hole64-size`를 장치 메모리 합만큼 늘림, §7.3).
- 메모리: GPU가 있는 VM은 **메모리를 고정**한다. vfio가 게스트 메모리를 모두 고정(pin)하므로 balloon·virtio-mem·KSM·오버커밋을 쓸 수 없다.
  이것을 검사(400 `gpu_memory_not_pinnable`)하고, 배치가 메모리를 hard로 센다(계획 86의 배율을 이 VM에는 1.0으로).

### 6.2 기록 — `VmStatus.gpus: Vec<GpuAssignment>` (켠 노드가 `running`과 함께 쓰고, 끄면 지움)
- `{pool, profile, node, address, vgpu: Option<{uuid|vf, type_id}>, mig: Option<{gi, ci}>}`. 화면·지표 잇기·HA 판단에 쓴다.
- 같은 장치를 두 VM이 잡지 않게, 실제 장치 고르기는 그 노드의 GPU 잠금 안에서 그 노드의 `running` VM 기록과 노드 상태를 합쳐 한다(§7.1).
  배치는 리더가 혼자 하므로, 같은 노드로 가는 두 배치가 자리를 넘치게 잡는 것은 배치기가 §7.1 `gpu_fits`로 셀 때 막는다.

---

## 7. 장치 고르기·QEMU (결정 4)

### 7.1 자리 셈 — 순수 함수 `orbivisor-types/src/gpu/fit.rs`
- `gpu_fits(node: &NodeGpus, pools, running: &[GpuAssignment], want: &[GpuRequest]) -> Result<Vec<Pick>, GpuShortage>`. 리더 배치기와 VM을 켜는 노드가 **같은 함수**를 쓴다.
  리더 쪽 `running`은 그 노드에 놓인(켜는 중 포함) GPU VM의 `status.gpus`와, 아직 장치가 정해지지 않은 청구(`spec.gpus`)를 합친 것이다.
- 규칙:
  - passthrough: 풀 장치 중 안 쓰는 것이고, 격리돼 있어야(`isolated`) 한다.
  - vgpu(시분할): GPU마다 `current_type`(첫 vGPU가 정함)이 같고 `max_instances` 밖에 남은 자리가 있거나, 빈 GPU여야 한다.
    **채우기(pack)**: 이미 같은 형식이 있는 GPU를 먼저 고른다. 빈 GPU를 아껴 큰 형식이 들어갈 자리를 남긴다.
  - mig: 그 프로필의 MIG-backed 형식이 생기는 인스턴스 중 안 쓰는 것이다.
  - NUMA: VM이 NUMA를 쓰면(계획 64) GPU의 `numa_node`가 VM의 NUMA 노드에 있는 것을 먼저 고른다(soft). `--numa auto`면 GPU의 NUMA 노드에 vCPU를 놓는다.
- 결과 `GpuShortage{pool, profile, want, free, why}`를 배치 실패 글로 쓴다. 예: "no node has 1 free L40S-12Q in gpu pool l40s (svc03: GPU types in use: L40S-4Q×3)".

### 7.2 드라이버 묶음 (`orbivisor-driver/src/gpu/bind.rs`)
- passthrough 장치는 **풀에 들 때** `vfio-pci`에 묶어 둔다. `driver_override` + `unbind` + `drivers_probe`를 같은 slot의 모든 함수에 한다.
  VM마다 묶고 풀지 않는다. NVIDIA 드라이버를 풀고 다시 묶는 것은 자주 실패하고, 호스트에서 쓸 GPU라면 풀에 넣지 않으면 된다.
- 노드가 다시 시작해도 노드가 풀 상태를 보고 다시 묶는다. 묶기 실패는 풀 노드 상태 오류로 보인다.
- vgpu:
  - mdev면 켤 때 `mdev_supported_types/<t>/create`에 VM별 UUID(VM id에서 만든 v5)를 쓰고, 끄면 `remove`한다.
  - 벤더 VFIO면 빈 VF를 골라 `nvidia/current_vgpu_type`에 형식 번호를 쓰고 VF를 vfio에 붙인다. 끄면 0을 쓴다.
  - 노드가 시작할 때, 도는 VM이 없는 남은 mdev/VF 형식은 치운다(`gpu-sweep`).

### 7.3 QEMU 인자 (`orbivisor-qemu/src/gpu.rs` → `cmdline.rs`)
- passthrough: `-device vfio-pci,host=<BDF>,id=gpu<i>,bus=<루트 포트>[,multifunction=on]`. 같은 slot의 오디오는 `.1` 함수로 붙인다.
  `display=on`이면 흉내 화면을 `none`으로 바꾸고 `x-vga=on`(BIOS)이나 UEFI GOP를 쓴다. 기본은 흉내 화면을 그대로 둔다(콘솔이 늘 보이게).
- mdev: `-device vfio-pci,sysfsdev=/sys/bus/mdev/devices/<uuid>,id=gpu<i>[,display=off]`.
- 벤더 VFIO VF: `-device vfio-pci,host=<VF BDF>,id=gpu<i>`.
- 큰 BAR(16 GiB 넘음): q35는 `-global q35-pcihost.pci-hole64-size=<2^n ≥ 장치 BAR 합 × 2>`, aarch64 virt는 `highmem=on`(이미 기본)이다.
- 메모리 고정: GPU가 있으면 `-overcommit mem-lock=on`을 쓰지 않는다(vfio가 고정함). virtio-mem·balloon 장치는 빼고 그 까닭을 `check_layout`에 더한다.
- `HostProfile`에 `vfio: bool`을 더한다. `check_compat`이 GPU가 있는데 vfio가 없으면 `gpu_vfio_missing`을 낸다.

### 7.4 생애
- 켜기: 노드가 GPU 잠금을 잡고 `gpu_fits`로 고르고, mdev/VF 형식을 만든 뒤 QEMU를 띄운다. 실패하면 만든 것을 되돌리고 오류를 VM `last_error`에 쓴다.
- 끄기·QEMU 사라짐: mdev/VF 형식 치움, `status.gpus` 지움.
- **막는 것**(400/409, 글에 까닭):
  - 메모리 스냅샷과 메모리를 저장하는 모든 길(메모리 스냅샷 되돌리기 포함): passthrough·vGPU 장치 상태를 저장할 수 없다(`gpu_state_not_savable`). 디스크만 스냅샷은 된다.
  - 라이브 마이그레이션: `gpu_live_migration_unsupported`. 글이 "stop the VM and start it on another node, or use `vm move --cold`"를 권한다.
  - GPU 핫플러그(`gpu_hotplug_unsupported`).

---

## 8. 노드 그룹 (결정 5 — 새 Raft 종류 `NodeGroup`)

### 8.1 왜 새 종류인가 (폴더·레이블과 견줌)
- 폴더(계획 62)는 한 부모 나무이고 권한 상속이 목적이다. 노드가 "GPU"이면서 "랙 A"이면서 "고객 X 전용"이려면 여러 그룹에 들어야 하는데, 폴더는 그걸 못 한다.
  노드에 권한 나무를 거는 것도 이 계획의 목표가 아니다.
- 레이블만 쓰면 이름·설명·멤버 목록 화면이 없고, 오타가 조용히 "노드 0개"가 된다.
- 그래서 **OpenStack 집합처럼** 이름 있는 그룹 자원을 둔다. 노드는 여러 그룹에 들 수 있다. 멤버는 손 목록이거나 레이블 셀렉터(자동)다.
  레이블을 그대로 쓰므로 지금의 `node_tag` 규칙과도 어울린다.

### 8.2 `NodeGroupSpec`
```text
NodeGroupSpec { nodes: Vec<String>,                 // 손으로 넣은 노드
                selector: Option<String>,           // 또는/그리고 레이블 key=value (예: gpu=a100)
                auto_gpu: Option<GpuAuto>,          // 또는: GPU가 있는 노드를 자동으로 — {pool: Option<String>} (풀 장치가 있는 노드)
                reserve: Option<Reserve>,           // GPU 노드 아끼기 — 아래
                description, metadata: BTreeMap<String,String> }
NodeGroupStatus { members: Vec<String> }            // 리더가 계산해 씀(바뀔 때만)
Reserve { for_: gpu | labels(key=value), mode: soft | hard, weight }
```
- 멤버는 `nodes ∪ selector에 맞는 노드 ∪ auto_gpu에 맞는 노드`다.
- `cluster init`·업그레이드 때 그룹을 만들지 않는다. 웹 GPU 화면에 "GPU 노드 그룹 만들기"(auto_gpu) 단추를 둔다.
- **아끼기**(OpenStack 격리 집합): `reserve.for_ = gpu`면 GPU를 청하지 않는 VM이 이 그룹 노드에 놓일 때
  - `soft`(권고 기본): 벌점(`weight`, 기본 80)을 받는다. 다른 노드에 자리가 없으면 들어간다.
  - `hard`: 들어가지 못한다.
  - `labels`면 그 레이블을 가진 VM만 들어간다.

### 8.3 누가 그룹을 쓰나
- 배치 규칙: `PlacementRuleSpec.node_group: Option<String>`(`nodes`·`node_tag`와 셋 중 하나). VM↔노드 규칙이 그룹을 가리킨다.
- HA 그룹: `HaGroupSpec.node_group`이 노드 목록 대신 그룹 멤버를 쓴다. 우선순위는 모두 0이고 `restricted`는 그대로다.
- GPU 풀: 셀렉터 `node_group`.
- VM: `VmSpec.placement: Option<{node_group, mode: hard|soft}>`. 규칙을 따로 만들지 않고 VM 하나에 거는 지름길이고, OpenStack flavor `extra_specs`의 자리다.
  `vm create --node-group gpu-a100`이 이것이다.
- 화면: 노드 목록 칩, 노드 그룹 화면(멤버·셀렉터·아끼기·VM 수·GPU 자리 합).

---

## 9. 모든 이동 길 (결정 6 — 요청 5)

**원칙**: GPU 조건은 `scheduler::fits()` 안의 새 단계 `gpu_fits`(§7.1)와 노드 그룹 아끼기(§8.2)로 넣는다. `fits()`를 부르는 길은 저절로 따른다.
GPU VM은 라이브로 옮기지 않으므로 "라이브로 옮겨 비우는" 길에는 **GPU VM 정책**을 둔다.

`VmSpec.gpu_policy: Option<GpuMovePolicy>`이고, 없으면 클러스터 설정 `SettingsSpec.gpu.move_policy`, 그것도 없으면 `block`이다.
- `block`: 그 VM 때문에 비우기·DPM이 멈추고 까닭을 보인다. 권고 기본이다(GPU 일은 갑자기 꺼지면 손해가 큼).
- `restart`: 정상 종료(게스트 ACPI, `shutdown_timeout`) → 다른 GPU 노드에서 켠다(다운타임 있음).
- `stop`: 끄고 둔다.

| 길 | GPU VM일 때 |
|---|---|
| 만들기·켜기 | `fits()` + `gpu_fits` — GPU 자리가 있는 노드만. 없으면 409 `insufficient_gpu` + `GpuShortage` 글 |
| 라이브 마이그레이션 | 409 `gpu_live_migration_unsupported`. **새 `vm move <VM> <NODE> --cold`**(끔 → 대상 노드 `fits` → 켬, 디스크 공유면 복사 없음, 로컬이면 계획 42 디스크 복사) |
| HA 다시 켜기 | `recovery_pick`이 `vm_fits_admit`을 부르므로 GPU 노드만 고른다. 자리가 없으면 그 VM은 `ha: waiting`(까닭 `insufficient_gpu`)이다. **HA 준비도**(계획 81 `GET /ha/readiness`)가 GPU 자리 N+1을 센다 |
| HA 옮기기·되돌아가기 | 라이브라서 GPU VM은 건너뛴다. 되돌아가기(failback)는 정책이 `restart`일 때만 꺼서 옮긴다 |
| DRS(균형 조정) | GPU VM은 옮길 후보에서 뺀다. GPU가 아닌 VM을 옮길 때 아끼기를 지킨다(GPU 노드에서 내보내는 것은 soft 규칙 고치기 `fix_rules`로) |
| 비우기·유지보수 | `drain.rs`가 GPU VM마다 정책을 쓴다. `block`이면 비우기 Task가 "N GPU VMs block the drain"으로 멈춘다(지금 옮길 수 없는 로컬 VM과 같은 모양). `restart`면 대상 노드를 `fits`로 골라 꺼서 옮긴다 |
| DPM 대기 | GPU VM이 도는 노드는 끄지 않는다(안전 규칙 하나 더). 빈 GPU 노드는 끌 수 있다. 깨우기 조건에 "GPU 자리 모자람"을 더한다(`insufficient_gpu`로 기다리는 VM이 있고 대기 중인 노드가 그 풀 장치를 가졌으면) |
| 백업 복원 | 복원은 VM을 꺼진 채 만든다. `--start`면 켜기 길로 간다. **`restore_store_node`(복원 일을 하는 노드)에는 GPU 조건이 필요 없다**(디스크만 씀). 대신 복원 전에 풀이 있는지 확인한다. 풀이 없으면 `--gpu-pool OLD=NEW`로 바꾸거나 `--no-gpu`로 뺀다. 둘 다 없으면 400 `gpu_pool_missing` |
| 스냅샷 되돌리기 | `prepare` 길이다. 디스크만 스냅샷이므로 되돌린 뒤 켜는 것은 켜기 길이다 |
| 복제·템플릿 배포 | 청구를 복사하고, 켜면 켜기 길이다. 수동 고정 `device`는 복사하지 않는다(같은 장치를 둘이 잡지 않게) |
| 로컬 디스크 복제(계획 55) | 복제 대상 노드를 고를 때 GPU 자리를 본다(soft — 자리 없는 대상에는 "HA 시 켤 수 없음" 경고). 장애 때는 HA 행과 같다 |
| DR 계획(계획 78) | 대상 클러스터·노드에 같은 이름 풀이 있는지 계획 점검(`check`)에서 본다. 없으면 `gpu_pool_missing` 경고와 풀 맵(`gpu_pools: {OLD: NEW}`)이다. 전환은 켜기 길이다 |
| fleet 옮기기(계획 90) | 라이브(`fleet-migrate`)는 409 `gpu_live_migration_unsupported`다. 꺼서 옮기기(`fleet-move`)는 `--gpu-pool OLD=NEW` 맵이다(없으면 같은 이름). 받는 쪽 `fleet_incoming::plan`이 `prepare_with` → `gpu_fits`를 지난다. 받는 쪽 기능에 `gpu`가 없으면 409 `remote_upgrading` |
| 시뮬레이션·용량(계획 77·81) | 노드 장애 흉내·"이 VM이 들어가나"에 GPU 자리를 센다. 용량 화면에 풀마다 남은 프로필 수를 보인다 |

- 수동 고정(`device`) VM: 다른 노드로 가지 않는다. HA는 "pinned to node X"로 기다린다. `--gpu-pin-soft`(GpuRequest `pin: soft`)면 그 노드가 없을 때 같은 풀의 다른 장치를 쓴다.

---

## 10. 모니터링 (결정 7 — 요청 4)

### 10.1 읽기
- **NVIDIA**: NVML을 `dlopen("libnvidia-ml.so.1")`로 연다. 빌드에 NVIDIA가 필요 없고, 없으면 조용히 끈다.
  - 크레이트는 `nvml-wrapper`(libloading 기반, MIT/Apache)를 기능 `gpu-nvml`로 쓴다. 의존 검사(`deny.toml`)를 지나야 한다.
  - 노드 GPU마다 읽는다: 사용률(gpu·mem), 프레임버퍼 사용/전체, 온도, 전력(W), 클럭(SM·mem), 팬, ECC(정정·비정정 누적), Xid(이벤트 집합 `nvmlEventSetWait`, 1초 넘게 막지 않음),
    PCIe 처리량, 스로틀 까닭 비트.
  - vGPU 인스턴스마다: `nvmlDeviceGetVgpuUtilization`(gpu·mem·enc·dec), `nvmlVgpuInstanceGetFbUsage`. 인스턴스를 VM과 잇는 것은 mdev UUID / VF 주소 → `status.gpus`다.
  - MIG: GPU 인스턴스마다 메모리 사용이다. 사용률은 GPM(Hopper+)이 있으면 쓰고, 없으면 "n/a"다.
- **AMD**: sysfs `gpu_busy_percent`·`mem_info_vram_{used,total}`·hwmon(`temp1_input`·`power1_average`)이다. `amd-smi`는 쓰지 않는다(값싼 sysfs로 충분).
- **Intel**: hwmon 전력·온도와 `gt_act_freq_mhz`다. 사용률은 i915/xe PMU라서 이 계획에서는 "n/a"다.
- **passthrough VM**: 호스트가 못 본다. VM 설정 `gpu_guest_metrics: on`이고 게스트 에이전트(계획 59)가 있으면, 30초마다 `guest-exec nvidia-smi --query-gpu=… --format=csv,noheader,nounits`
  (Windows는 `nvidia-smi.exe`)로 사용률·메모리를 읽는다. 기본은 꺼짐이다(게스트 안에서 명령을 돌리므로 주인이 켬 — §19 물음 4).

### 10.2 기록
- 노드: `{data}/metrics/gpu/<address>.rrd`(장치마다 파일). 열 `GPU_FIELDS = util, mem_util, fb_used_mib, fb_total_mib, temp_c, power_w, sm_clock_mhz, ecc_corrected, ecc_uncorrected`, 층은 지금 RRD와 같다.
- VM: `{data}/metrics/vm-gpu/<vm id>.rrd`. 열 `VM_GPU_FIELDS = util, mem_util, fb_used_mib, enc_util, dec_util`(VM의 모든 GPU 합). 장치마다의 값은 5초 메모리 표본에만 둔다.
- 5초 표본 `NodeSample.gpus`·`VmSample.gpus`(없으면 쓰지 않음)는 기존 실시간 WebSocket에 실린다.
- 전력: 노드 전력(계획 93)이 RAPL·모델일 때 GPU 전력(NVML)을 더한다(`source: rapl+gpu`). BMC 원천이면 이미 들어 있으니 더하지 않는다.
  VM 전력 몫에 vGPU 사용률 비 × GPU 전력을 더하는 것은 §18 후속이다.

### 10.3 Prometheus (`orbivisor_gpu_*`, DCGM 이름과 뜻을 맞추고 표에 대응을 적음)
- `orbivisor_gpu_utilization_ratio{node,gpu,model,pool}`, `orbivisor_gpu_memory_used_bytes`, `…_memory_total_bytes`, `orbivisor_gpu_temperature_celsius`, `orbivisor_gpu_power_watts`,
  `orbivisor_gpu_ecc_errors_total{kind=corrected|uncorrected}`, `orbivisor_gpu_xid_errors_total{xid}`, `orbivisor_gpu_assigned{vm}`(0/1).
- VM: `orbivisor_vm_gpu_utilization_ratio{vm,pool,profile}`, `orbivisor_vm_gpu_memory_used_bytes`.
- 풀: `orbivisor_gpu_pool_capacity{pool,profile}`·`…_used`.

### 10.4 경보 기본 규칙(계획 79 안전 규칙 목록에 더함, 대상 없이 한 번)
- `default-gpu-xid`: 치명 Xid(48·63·64·74·79·92·94·95 등 — 표는 코드에)가 나면 critical이다. 79(GPU fell off the bus)는 "노드 다시 시작 필요"를 붙인다.
- `default-gpu-ecc-uncorrectable`: 비정정 ECC가 늘면 critical이다.
- `default-gpu-temperature`: 5분 평균이 `max_operating_temp`(NVML)-5 ℃를 넘거나 없으면 85 ℃ 넘으면 warning이다.
- `default-gpu-missing`: 풀 장치가 노드 목록에서 사라지면 critical이다.
- `default-gpu-pool-exhausted`: 풀 프로필 남은 자리가 0이고 `insufficient_gpu`로 기다리는 VM이 있으면 warning이다.

### 10.5 화면
- **GPU 개요**(인프라 영역 새 탭 "GPU"): 풀 카드(방식·모델·프로필별 쓰임 막대), GPU 표(노드·주소·모델·풀·쓰임·사용률·메모리·온도·전력·붙은 VM),
  준비 안 된 노드 목록(§4.3 점검 링크).
- **노드 GPU 탭**: 장치마다 실시간 차트 넷(사용률·메모리·온도·전력, 1시간~1년 RRD), IOMMU·드라이버·MIG 배치 그림(슬롯 7칸에 인스턴스 블록), vGPU 형식 자리.
- **VM GPU 탭**: 할당(풀·프로필·노드·장치), 차트(vGPU/MIG는 NVML, passthrough는 게스트 에이전트이거나 "호스트에서 보이지 않음 — 게스트 지표 켜기").
- **대시보드 카드**: 클러스터 GPU 사용률·풀 쓰임·경보 수. **VM 만들기 마법사**에 GPU 단계(풀 → 프로필 → 개수 → 자동/수동 노드·장치, 자리 미리 보기).
- 노드 목록에 GPU 칩(`2× A100 · MIG`), VM 목록에 GPU 열(`L40S-4Q`)을 둔다. fleet 찾기 줄에도 GPU 열을 둔다.

---

## 11. 할당량·계량·권한 (결정 8 — 요청 6)

- **할당량**: `FolderQuota.gpus: BTreeMap<pool, u32>`. 그 풀에서 쓰는 GPU 단위의 합이고, vGPU·MIG는 인스턴스 1 = 1이다. 켤 때 센다(지금 vCPU 할당량과 같은 자리).
- **계량**(계획 87): `UsageSlot`에 `gpu: Vec<{pool, profile, seconds}>`를 더한다. 내보내기 CSV에 `gpu_hours_<pool>_<profile>` 열이다.
  요금 단가는 계획 87 가격표에 프로필별 줄로 단다.
- **권한**:
  - 새 권한 `gpu.use`: VM에 GPU 청구를 넣거나 바꾸려면 VM 폴더에 필요하다. 풀은 폴더에 들지 않으므로 대상은 루트다.
    풀마다 좁히려면 `GpuPoolSpec.allowed_folders`(비면 모두)를 쓴다.
  - 풀·노드 그룹 만들기·바꾸기는 `cluster.admin`이다. 노드 GPU 설정은 `node.admin`이다.
- **감사**: `gpu_pool.*`·`node_group.*`·VM GPU 바꿈·드라이버 묶음·MIG 배치 바꿈을 남긴다.

---

## 12. API·CLI 요약

- `GET/POST /gpu-pools`, `GET/PUT/DELETE /gpu-pools/{key}`
- `GET /gpus`(클러스터 GPU 표 — 노드 `gpus` + 할당 + 최신 표본)
- `GET /nodes/{key}/gpu-check`, `PUT /nodes/{key}` `gpu` 칸
- `GET/POST /node-groups`, `GET/PUT/DELETE /node-groups/{key}`
- VM `gpus`·`placement`·`gpu_policy` 칸, `POST /vms/{key}/move`(꺼서 옮기기)
- 지표: `GET /metrics/gpu/{node}/{address}`, `GET /metrics/vm-gpu/{vm}`(기존 기록 질의 모양)
- CLI:
  - `orbivisorctl gpu list|pools`
  - `gpu pool create NAME --mode passthrough|vgpu|mig --vendor 10de --device 20b5 [--node-group G] [--vgpu-type T …] [--mig-layout 3g.40gb,2g.20gb,2g.20gb]`
  - `gpu pool get|set|delete`
  - `node gpu check NODE`, `node gpu set NODE --vfs 0000:41:00.0=8 --exclude …`
  - `node-group create NAME [--node N …] [--selector k=v] [--auto-gpu [--pool P]] [--reserve gpu --mode soft|hard]`, `node-group list|get|set|delete`
  - `vm create … --gpu POOL[:PROFILE][xN][@DEVICE] [--node-group G] [--gpu-policy block|restart|stop]`
  - `vm move VM NODE --cold`, `vm gpu VM`(할당·지표)
- 선언형·Terraform(계획 73): `gpu_pool`·`node_group` 자원, VM `gpus` 블록.

---

## 13. 판·호환·업그레이드

- 기능 상수 `gpu`(`FEATURES` 끝)다. 없는 노드가 있으면 다음이 409 `cluster_upgrading`이다:
  - GPU 풀·노드 그룹 만들기, VM `gpus`·`placement`, 할당량 `gpus`
  - 배치기는 `gpu` 기능이 없는 노드에 GPU VM을 놓지 않는다.
- 모든 새 칸은 비면 쓰지 않는다. GPU를 쓰지 않는 클러스터는 다음이 계획 94 전과 같다(고정물로 확인):
  - Raft 바이트·`NodeStatus` 바이트, QEMU 인자, OpenAPI 기존 칸, 웹 요청
  - `gpus`가 없으면 찾기 결과도 쓰지 않는다. GPU가 없는 노드는 `gpus: None`이고 빈 목록이 아니다.
- data-format: 새 종류 둘(`GpuPool`·`NodeGroup`)이라 지문 번호를 1 올린다(계획 79 규칙). 판 섞임 시험을 더한다.

---

## 14. 시험

| 층 | 무엇 |
|---|---|
| Rust 단위(types) | `gpu_fits` 표: passthrough 격리·shared 거절, vGPU 같은 형식 채우기·빈 GPU 아끼기·max_instances, MIG 인스턴스, NUMA 먼저, 여러 청구, 수동 고정, 모자람 글. 노드 그룹 멤버 계산(손·셀렉터·auto_gpu 합집합), 아끼기 soft/hard, 정책 해석 |
| Rust 단위(orbivisord) | 가짜 sysfs 트리(`tests/fixtures/sysfs-*`: A100 MIG, L40S 벤더 VFIO, T4 mdev, AMD MI210 VF, Intel Flex, shared IOMMU 그룹)로 찾기, 드라이버 묶음은 쓰기 가능한 가짜 sysfs에서 파일 기록으로 확인, `FakeNvml` trait으로 지표·Xid |
| Rust 단위(qemu) | vfio-pci·mdev·VF 인자, 큰 BAR hole64, 흉내 화면 켬/끔, virtio-mem 빼기, `check_compat` `gpu_vfio_missing` |
| API(FakeStorage) | 풀·그룹 CRUD·권한·409, 배치(`insufficient_gpu`), 모든 이동 길 표(§9 — HA 대기·비우기 block/restart·DRS 제외·DPM 안전·복원 맵·fleet 맵·DR 점검), 할당량·계량·섞인 판 |
| 웹 vitest | GPU 개요·노드 탭·VM 탭·마법사 GPU 단계·노드 그룹 화면, 폭 1440·390 × ko/en 넘침 0·axe 0, 기존 시험 바뀜 0 |
| `vfio-it`(탐침 `linux-kvm`) | GitHub 러너에서 L1 QEMU(`-machine q35,kernel-irqchip=split -device intel-iommu,intremap=on,caching-mode=on` + 흉내 PCI 장치 `edu`)를 띄우고, L1 안에서 우리 `bind.rs`로 `vfio-pci`에 묶은 뒤 L2 QEMU를 우리 인자로 켜 장치가 보이는지(`lspci`)를 본다. **진짜 GPU 없이 vfio 길 전체를 확인**한다 |
| 실험실 | svc01·svc02는 aarch64 TCG라 IOMMU·GPU가 없다. 준비 점검이 "IOMMU off"를 바르게 보이는지, GPU가 없을 때 바뀜 없음(고정물), 가짜 풀 거절 글만 본다 |
| 진짜 GPU | **없다** — §19 물음 1. 하드웨어가 생기면 실험실 단계(94-9)를 따로 연다 |

---

## 15. 단계 (계획 94 — 단계마다 리뷰 후 가지에 합침)

| 단계 | 내용 |
|---|---|
| 94-1 | 타입·순수 판단: `NodeGpus`·`GpuDevice`, `GpuPoolSpec`·`NodeGroupSpec`, `VmSpec.gpus`·`placement`·`gpu_policy`, `VmStatus.gpus`, `gpu_fits`, 그룹 멤버 계산, 기능 `gpu`, data-format |
| 94-2 | 노드 찾기·준비 점검·드라이버 묶음·VF 수·MIG 배치 적용(`GpuKeeper`), 가짜 sysfs |
| 94-3 | 배치: `fits()`에 `gpu_fits`·아끼기·메모리 고정, 노드 그룹 규칙(배치 규칙·HA 그룹·VM `placement`), 리더 풀·그룹 상태 |
| 94-4 | QEMU·생애: 인자, mdev/VF 형식 만들기·치우기, 켤 때 고르기, 막는 것(메모리 스냅샷·라이브·핫플러그) |
| 94-5 | 모든 이동 길(§9): `vm move --cold`, HA·준비도, 비우기 정책, DRS 제외, DPM 안전·깨우기, 복원·DR·fleet 맵, 복제 대상, 시뮬레이션 |
| 94-6 | 모니터링: NVML(`gpu-nvml`)·AMD/Intel sysfs, RRD·표본·Prometheus, 경보 다섯, 게스트 에이전트 지표, 노드 전력 더하기 |
| 94-7 | API·CLI·권한·할당량·계량·감사·선언형/Terraform·OpenAPI |
| 94-8 | 웹: GPU 개요·노드 GPU 탭·VM GPU 탭·마법사 GPU 단계·노드 그룹 화면·대시보드 카드·목록 칩/열 |
| 94-9 | 문서(`docs/guide/gpu.md` 새 — 준비·풀·VM·노드 그룹·이동 정책·모니터링·한계), `vfio-it`, svc01 일반 시험, 탐침, main 합치기·CI, 실험실(GPU 없음 확인) |

---

## 16. 첫 화면 묶음 예산
- GPU 화면·노드 그룹 화면·마법사 GPU 단계는 지연 경로(lazy)다. 첫 화면에는 노드·VM 목록의 칩·열만 더한다(≤ 1.5 KB gzip). 예산 넘으면 단계 리뷰에서 막는다.

---

## 17. 위험

| 위험 | 대응 |
|---|---|
| 진짜 GPU 없이 만듦 → 실제 sysfs·NVML 모양이 다름 | 가짜 트리를 NVIDIA·커널 문서의 실제 경로·파일 내용으로 만들고 출처를 주석에 적음. `vfio-it`로 vfio 길은 진짜로 확인. 안내서에 "검증된 하드웨어 없음"을 적고, 첫 실기에서 고칠 단계를 남김 |
| vGPU 드라이버 판마다 sysfs가 다름(mdev ↔ 벤더 VFIO) | 두 방식을 모두 읽고 `nvidia.mode`로 보임. 모르는 모양이면 `vgpu_manager: false` + 오류 글(조용히 틀리지 않음) |
| 드라이버 묶음이 호스트 화면·다른 장치를 뺏음 | `boot_vga` 기본 제외·경고, shared IOMMU 그룹 거절, 풀에 넣을 때 미리 보기(`--dry-run`이 묶을 함수 목록을 보임) |
| GPU VM 때문에 비우기·DPM이 막힘 | 정책 `block`이 까닭과 VM 목록을 보이고, 웹 비우기 대화상자가 정책을 한 번에 바꾸는 단추를 줌 |
| 메모리 고정으로 노드 메모리 부족 | GPU VM 메모리를 hard로 세고 오버커밋 배율 1.0, 용량 화면에 "고정 메모리" 줄 |
| NVML 호출이 막힘(드라이버 걸림) | NVML 읽기는 따로 둔 스레드에서 2초 제한이다. 넘으면 그 표본을 버리고 `gpu.error`. Xid 대기는 1초 단위 |
| vGPU 형식 섞기 규칙을 잘못 셈 | `gpu_fits`를 노드·리더가 같이 쓰고, 노드가 켤 때 sysfs `available_instances`로 한 번 더 확인해 다르면 실패 + 리더 다시 배치 |

---

## 18. 범위 밖·후속
- GPU VM 라이브 마이그레이션(NVIDIA vGPU VFIO 마이그레이션 — 하드웨어 시험 필요), 동적 MIG, 섞인 크기 vGPU, VM GPU 전력 몫, 게스트 드라이버·라이선스(NLS) 상태 보기,
  컨테이너 GPU, GPU 핫플러그, 노드에 폴더 권한 걸기, Intel 사용률(PMU).

---

## 19. 주인에게 물을 것 (권고 기본값과 함께 — 답이 없으면 권고로 진행)

1. **진짜 GPU 하드웨어가 있나?** 권고: 없다고 보고 가짜 sysfs·`FakeNvml`·`vfio-it`(흉내 IOMMU + 흉내 PCI 장치)로 만든다. 하드웨어가 생기면 94-9 실험실을 다시 연다.
2. **노드 묶기 방식** — 폴더 / 종류(type) / 새 노드 그룹. 권고: **새 `NodeGroup`**이다. 노드가 여러 그룹에 들 수 있고(GPU·랙·고객), 레이블 셀렉터와 GPU 자동 멤버를 지원하며,
   폴더의 권한 나무와 섞이지 않는다. "종류"는 그룹의 `auto_gpu`·셀렉터로 같은 일을 한다.
3. **GPU VM 이동 정책 기본값** — `block`(권고) / `restart` / `stop`. GPU 일(학습)이 갑자기 꺼지면 손해가 커서 막고 알린다.
4. **passthrough VM 게스트 지표**(게스트 에이전트로 게스트 안에서 `nvidia-smi` 실행) — 권고: 있되 기본 꺼짐, VM마다 켬.
5. **GPU 노드 아끼기 기본값** — `soft`·벌점 80(권고) / `hard`. 자리가 모자랄 때 GPU 노드도 쓰게 한다.
6. **MIG** — 정적 배치(권고, 이 계획) / 동적(후속).
7. **vGPU 라이브 마이그레이션** — 이 계획에서는 막고 `vm move --cold`(권고) / 실험적으로 넣기(하드웨어 없이 시험 못 함).
8. **할당량 단위** — 풀마다 인스턴스 수(권고) / 프레임버퍼 GiB.
