# GPU

노드가 자기 GPU(PCI·IOMMU 그룹·드라이버·NVIDIA vGPU 형식·MIG·SR-IOV)를 찾아 알리고, **GPU 풀**이 같은 종류 GPU를 한 방식(passthrough·vGPU·MIG)으로
모으며, VM은 풀 이름과 프로필로 GPU를 청한다. 시분할 vGPU는 NVIDIA vGPU와 **AMD MxGPU·Intel SR-IOV**(GPU를 VF 여럿으로 나눈 몫 — 계획 126)다. 그래서 GPU VM은 그 풀의 장치가 있는 노드면 어디서든 켜지고, 켜기·HA·비우기·DPM·복원 같은 모든 길이
GPU 자리가 있는 노드로만 간다. GPU VM은 라이브로 옮기지 못하므로 **이동 정책**(`block|restart|stop`)과 **콜드 마이그레이션**(`vm move --cold`)을 쓴다.
**노드 그룹**은 노드를 이름으로 묶어(손 목록·레이블·GPU 자동) 배치 규칙·HA 그룹·GPU 풀·VM 배치에 쓰고, GPU 노드를 GPU VM 몫으로 아낀다(계획 94).
NPU(Rebellions·FuriosaAI·Intel Gaudi·Huawei Ascend·Tenstorrent 같은 AI 가속기)도 같은 풀로 통째로(passthrough) 준다 — 모델마다 무엇이 되는지는
[모델별 호환](#모델별-호환)(계획 95).
처음 보는 사람은 [README](../../README.md)의 빠른 시작부터. 배치 규칙·HA 그룹 일반은 [고가용성](ha.md#배치-규칙과-ha-정책), N+1은 [용량 계획](capacity.md#ha-대비n1),
지표·경보 일반은 [클러스터 운영](cluster.md#지표), 사용량 장부는 [사용량(계량)](usage.md)에 있다. 설계는 [GPU 설계](../superpowers/specs/2026-12-08-gpu-design.md).

- [쓸 수 있는 때와 권한](#쓸-수-있는-때와-권한)
- [준비](#준비)
- [준비 점검 읽기](#준비-점검-읽기)
- [GPU 풀](#gpu-풀)
- [VM에 GPU 주기](#vm에-gpu-주기)
- [노드 그룹과 GPU 노드 아끼기](#노드-그룹과-gpu-노드-아끼기)
- [옮기기: 이동 정책과 콜드 마이그레이션](#옮기기-이동-정책과-콜드-마이그레이션)
- [복원·DR·fleet](#복원drfleet)
- [모니터링](#모니터링)
- [할당량·계량](#할당량계량)
- [권한·감사](#권한감사)
- [CLI·API 요약](#cliapi-요약)
- [모델별 호환](#모델별-호환)
- [AMD·Intel vGPU](#amdintel-vgpu)
- [한계](#한계)

```bash
orbivisorctl node gpu check svc03                     # 이 노드가 GPU를 내줄 준비가 됐나(줄마다 ok|warn|fail + 고칠 명령)
orbivisorctl gpu pool create a100 --mode passthrough --vendor 10de --device 20b5 --dry-run   # vfio-pci에 묶일 함수 미리 보기
orbivisorctl gpu pool create a100 --mode passthrough --vendor 10de --device 20b5
orbivisorctl node-group create gpu --auto-gpu --reserve gpu          # GPU 노드를 묶고 GPU 없는 VM은 되도록 밀어냄(soft·80)
orbivisorctl vm create train --cores 16 --memory 65536 --disk train-root --gpu a100x2 --gpu-policy restart
orbivisorctl gpu list                                 # 클러스터 GPU 표: 노드·주소·모델·풀·쓰는 VM·사용률·메모리·온도·전력
orbivisorctl vm move train svc04 --cold               # 끄고 옮겨 다시 켬(GPU VM은 라이브로 옮기지 못함)
```

## 쓸 수 있는 때와 권한

- **기능 `gpu`.** 모든 노드가 이 판이어야 GPU 풀·노드 그룹·VM의 GPU 칸(`gpus`·`gpu_policy`·`gpu_guest_metrics`·`placement.node_group`)·노드 GPU 설정·폴더
  할당량 `gpus`·GPU 경보 규칙을 쓴다. 아니면 **409** `cluster_upgrading`. 노드는 모든 노드가 `gpu`를 알 때만 `NodeStatus.gpus`를 쓴다.
- **GPU를 쓰지 않는 클러스터는 그대로다.** GPU가 없는 노드는 `gpus`를 쓰지 않고(장치가 있을 때만), GPU 기록 파일·Prometheus 줄·계량 열이 생기지 않는다.
  Raft·노드 상태·QEMU 인자·내보내기 바이트가 계획 94 앞과 같다(고정물 시험).
- **Linux 노드만.** GPU 찾기·묶기 루프는 Linux 노드에서만 돈다(macOS·위트니스는 없음).
- **되돌리기.** 데이터 형식 번호는 그대로 1이라 업그레이드하는 동안은 앞 판으로 되돌려도 된다. GPU를 쓰기 시작한 뒤 앞 판으로 내리는 것은 지원하지 않는다
  ([되돌리기 전에 지울 것](cluster.md#되돌리기-전에-지울-것)).
- **권한.** 풀·노드 그룹·`/gpus`·점검 읽기는 루트 `cluster.read`(viewer도 됨), 바꾸기와 노드 GPU 설정은 루트 `cluster.admin`. VM에 GPU 청구를 넣거나
  바꾸려면 VM 폴더의 **`gpu.use`**(operator·admin 역할에 있음, viewer 없음)와 풀의 `allowed_folders` 허용이 필요하다([권한·감사](#권한감사)).

## 준비

우리가 바꾸는 것은 장치 드라이버 묶음(vfio-pci), 풀이 시키는 MIG 배치, 노드 설정의 SR-IOV VF 수뿐이다. **커널 명령 줄·모듈 설정·드라이버 설치는 하지
않는다** — [준비 점검](#준비-점검-읽기)이 무엇이 빠졌는지와 고칠 명령 한 줄을 보인다. 노드는 시작할 때, 60초마다, 풀·노드 그룹·VM·이 노드가 바뀔 때
GPU를 다시 찾는다.

### IOMMU와 vfio

- **IOMMU.** 펌웨어(BIOS/UEFI)에서 VT-d·AMD-Vi를 켜고 커널 명령 줄에 `intel_iommu=on`(Intel)·`amd_iommu=on`(AMD)·`iommu=pt`를 넣고 재부팅한다.
  Rocky·RHEL은 `grubby --update-kernel=ALL --args="intel_iommu=on amd_iommu=on iommu=pt" && reboot`(다른 쪽 인자는 커널이 무시한다). aarch64는 SMMU를
  펌웨어에서 켠다. 노드는 `/sys/class/iommu`가 있는지로 본다.
- **인터럽트 재매핑.** 꺼져 있으면(`/proc/interrupts`에 `IR-`가 없음) vfio가 장치를 거절한다. 하드웨어가 지원하지 않으면 위험을 알고
  `echo "options vfio_iommu_type1 allow_unsafe_interrupts=1" > /etc/modprobe.d/vfio.conf`.
- **vfio-pci 모듈.** `modprobe vfio-pci && echo vfio-pci > /etc/modules-load.d/vfio-pci.conf`. orbivisord는 시작할 때 한 번 vfio를 보므로(`HostProfile.vfio`)
  뒤에 모듈을 실으면 orbivisord를 다시 시작한다(아니면 GPU VM 켜기가 `gpu_vfio_missing`).
- **IOMMU 그룹 격리.** passthrough는 그룹 하나를 통째로 넘긴다. 그룹에 GPU와 같은 슬롯의 함수(오디오 `.1` 등)와 PCI 다리만 있으면 `isolated`, 다른
  장치가 함께 있으면 `shared`라 쓰지 않는다(ACS override는 쓰지 않는다 — 슬롯을 옮기거나 다른 GPU를 쓴다).
- **호스트 콘솔 GPU.** `boot_vga` 장치는 passthrough 풀이 묶지 않고 점검이 경고한다. GPU로 쓰지 않을 장치는 노드 설정에서 뺀다:
  `orbivisorctl node gpu set svc03 --exclude 0000:03:00.0`.

### NVIDIA vGPU 관리자

vGPU·MIG 풀은 노드에 **NVIDIA vGPU 관리자(호스트 드라이버)**가 있어야 한다. 설치와 라이선스는 NVIDIA 문서를 따른다:
[NVIDIA Virtual GPU Software User Guide](https://docs.nvidia.com/vgpu/latest/grid-vgpu-user-guide/index.html)의
"Installing and Configuring the NVIDIA Virtual GPU Manager"(Red Hat Enterprise Linux KVM 절). 노드가 보는 것:

- 드라이버 판 `/proc/driver/nvidia/version`. vGPU 관리자는 형식 목록이 있는지로 본다 — **mdev**(`mdev_supported_types/*`, T4·A100 등 앞 세대)
  또는 **벤더 VFIO**(SR-IOV GPU의 VF `nvidia/creatable_vgpu_types`, RHEL 10·Ubuntu 24.04 이후의 L40S·H100 등). `systemctl is-active nvidia-vgpu-mgr`는 보지 않는다.
- 벤더 VFIO는 VF를 먼저 켜야 한다: `orbivisorctl node gpu set svc03 --vfs 0000:41:00.0=1`(NVIDIA는 수를 고를 수 없어 0이 아니면 `sriov-manage -e`로 모든 VF를
  켜고, 0이면 `-d`로 끈다 — 노드가 재부팅 뒤에도 다시 켠다).
- 형식 이름의 앞말 `GRID `·`NVIDIA `는 뗀다(`L40S-4Q`). 노드가 보이는 형식은 웹 노드 GPU 탭의 "vGPU 형식"(쓰임/최대·framebuffer)과
  `GET /nodes/{key}`의 `status.gpus.devices[].vgpu_types`에 있다.
- **NVML**(`libnvidia-ml.so.1`)은 실행 때 dlopen한다 — 빌드에 NVIDIA가 필요 없고 없으면 조용히 끈다. NVML이 없으면 NVIDIA GPU 지표와 MIG(읽기·배치)가 없다.

### MIG

MIG 풀은 GPU마다 같은 배치(`mig_layout`, GPU 인스턴스 프로필 목록, 7개까지)를 둔다. 노드는 **GPU가 비었을 때만** `nvidia-smi -i <GPU> -mig 1`로 MIG를
켜고 지금 인스턴스를 지운 뒤(`mig -dci`·`-dgi`) 배치대로 만든다(`mig -cgi … -C`). MIG를 켜는 데 GPU 리셋이 필요하면 상태에 `reset_required`(점검의 고칠 명령
`nvidia-smi -r -i <주소>` 또는 노드 재부팅), VM이 쓰는 GPU의 배치가 다르면 바꾸지 않고 `layout_pending`(비워질 때 바뀜). 풀을 지워도 MIG는 끄지 않는다
(사람이 끈다). 프로필 이름과 GPU마다 가능한 배치는 [NVIDIA MIG User Guide](https://docs.nvidia.com/datacenter/tesla/mig-user-guide/index.html)를 본다.
MIG에는 vGPU 관리자와 NVML이 둘 다 필요하다.

### SR-IOV

- **AMD·Intel**(MI210·Flex 등): `orbivisorctl node gpu set svc05 --vfs 0000:c1:00.0=8`이 `sriov_numvfs`에 쓴다(바꿀 때는 0을 먼저). VF를 VM에 통째로 주려면
  passthrough 풀의 셀렉터에 `vf: true`를 둔다(`gpu pool create … --vf`). 프로필·풀 자리·할당량 단위가 있는 길은 vgpu 풀이다([AMD·Intel vGPU](#amdintel-vgpu)) —
  vgpu 풀이 가진 PF에는 노드 설정 VF 수를 쓰지 않고(VM 형식이 정함), AMD GIM PF는 VF 수를 GIM이 정한다(`sriov_numvfs`에 쓰지 않음).
- **NVIDIA**: VF는 벤더 VFIO vGPU용이다(위). 점검의 `<주소> vfs` 줄이 "4 of 8 VFs enabled"처럼 원하는 수와 지금 수를 견준다.

## 준비 점검 읽기

```bash
orbivisorctl node gpu check svc03
# STATE  ITEM                 DETAIL
# ok     iommu                IOMMU is on
# warn   interrupt remapping  interrupt remapping is off; vfio refuses devices unless unsafe interrupts are allowed
# ok     vfio                 vfio-pci is loaded
# ok     nvml                 NVML is available
# warn   0000:03:00.0         boot VGA (host console) in passthrough gpu pool a100
# ok     0000:41:00.0         passthrough gpu pool a100, vfio-pci, IOMMU group 42
# fail   0000:42:00.0         shares its IOMMU group with 0000:40:01.0; passthrough needs the whole group
# fix interrupt remapping: echo "options vfio_iommu_type1 allow_unsafe_interrupts=1" > /etc/modprobe.d/vfio.conf
# fix 0000:03:00.0: orbivisorctl node gpu set svc03 --exclude 0000:03:00.0
```

줄은 이 차례다: 찾기 오류 → IOMMU → 인터럽트 재매핑 → vfio → NVIDIA(드라이버·vGPU 관리자는 vgpu·mig 풀이 이 노드 장치를 가질 때만, NVML) → 장치마다(주소 순)
→ 노드 설정(VF 수·없는 제외 장치). `fail`이 있어도 끝 코드는 0이다. 웹은 노드 상세 **GPU** 탭의 "준비 점검"(고칠 명령에 복사 단추).

| 항목 | ok | warn / fail과 할 일 |
|---|---|---|
| `discovery` | — | fail: GPU 찾기 오류(NVML이 2초 안에 답하지 않음 등) |
| `iommu` | IOMMU is on | fail: 펌웨어·커널 명령 줄([IOMMU와 vfio](#iommu와-vfio)) |
| `interrupt remapping` | on | warn: 재매핑이 꺼짐 — `allow_unsafe_interrupts` |
| `vfio` | vfio-pci is loaded | fail: `modprobe vfio-pci` + `modules-load.d` |
| `nvidia driver` / `nvidia vgpu manager` | 판·관리자 있음 | fail: vgpu·mig 풀이 쓰는데 드라이버·관리자가 없음 |
| `nvml` | available | warn: NVIDIA GPU 지표·MIG 없음 |
| 장치(passthrough 풀) | `vfio-pci, IOMMU group N` | fail `has no IOMMU group`·`shares its IOMMU group with …`, warn `boot VGA`·`bound to nvidia; the node binds it to vfio-pci …`(곧 묶음) |
| 장치(vgpu 풀) | `N vGPU types` | warn: 형식을 하나도 내지 않음(관리자·VF 확인) |
| 장치(vgpu 풀, AMD·Intel) | `Intel SR-IOV (xe), 4 of 31 VFs enabled, profiles …`·`AMD MxGPU (gim, …)`·`Intel GVT-g (legacy)` | fail: GIM 없음(amdgpu)·GIM VF 0·`xe.max_vfs` 0·위 커널 i915·GVT-g 꺼짐 — 고칠 명령([AMD·Intel vGPU](#amdintel-vgpu)), warn `<주소> time slice`(VF 시간 조각 0 = 제한 없음) |
| 장치(mig 풀) | `N MIG instances` | warn `MIG is off`(GPU가 비면 켬)·`MIG layout differs …`(`layout_pending`)·`MIG mode changed; reset …`(`reset_required`) |
| 장치(풀 밖·제외) | `not in a gpu pool`·`excluded by node config` | — |
| `<주소> vfs` | `N VFs enabled` | fail 장치 없음·SR-IOV 없음·지원 수보다 큼·GIM PF, warn 켠 수가 다름·vgpu 풀이 VF 수를 정함(`--no-vfs`) |

**GPU가 없는 노드**(또는 아직 GPU를 알리지 않은 노드)는 `warn gpus the node reports no GPUs (none found, not a Linux node, or the node does not know GPUs
yet)` 한 줄뿐이다 — IOMMU·vfio 줄은 GPU 장치를 찾은 노드에만 나온다.

## GPU 풀

풀 하나는 "같은 방식으로 쓰는 같은 종류 GPU의 모음"이다. VM은 노드의 PCI 주소가 아니라 풀 이름(과 프로필)으로 청하므로 다른 노드로 갈 수 있다.
장치는 **셀렉터**(`vendor_id`·`device_ids`·`model_contains`·`node_group`·`nodes`·`vf`)나 **손 목록**(`devices: [{node, address}]`) 둘 중 하나로 고른다.
같은 모델끼리 묶는 것을 권한다.

노드는 켤 때 풀의 장치 가운데 하나를 고른다. VM이 호스트 NUMA 노드에 묶이면(전용 CPU·hugepages·`numa.memory`, [하드웨어](hardware.md))
그 노드(첫 게스트 노드의 호스트 노드)에 붙은 GPU를 먼저 고른다 — 없으면 다른 NUMA 노드의 GPU를 준다(soft).

| 방식(`mode`) | VM의 프로필 | 노드가 하는 일 | 자리 |
|---|---|---|---|
| `passthrough` | 없음(장치 하나 = 1) | 격리됐고 비었고 호스트 콘솔이 아닌 장치(와 같은 슬롯 함수)를 `vfio-pci`에 묶어 둔다 — VM마다 풀고 묶지 않는다 | 장치 수 |
| `vgpu` | vGPU 형식 이름(`L40S-4Q`, AMD·Intel은 VF 몫 `FLEX170-4`·`MI300X-8`), `vgpu_types`가 비면 노드가 보이는 모든 형식 | 장치는 nvidia 드라이버에. 켤 때 mdev를 만들거나(VM id에서 만든 UUID v5) 빈 VF에 형식 번호를 씀, 끄면 치움 | GPU마다 첫 vGPU가 형식을 정하고 `max_instances`까지 — 같은 형식이 있는 GPU를 먼저 채워 빈 GPU를 아낌 |
| `mig` | **MIG 바탕 vGPU 형식 이름**(`A100D-3-40C`) 또는 MIG 프로필(`3g.40gb` — 그 인스턴스 위의 형식을 고름) | 비었을 때 MIG를 켜고 `mig_layout`대로 인스턴스를 만듦 | 그 프로필의 인스턴스 수 |

```bash
# passthrough: A100 80GB(10de:20b5)를 통째로
orbivisorctl gpu pool create a100 --mode passthrough --vendor 10de --device 20b5 --dry-run
# would bind to vfio-pci:
# NODE   ADDRESS       FUNCTIONS
# svc03  0000:41:00.0  0000:41:00.0
orbivisorctl gpu pool create a100 --mode passthrough --vendor 10de --device 20b5

# vgpu: GPU 노드 그룹의 L40S(10de:26b9), 형식 둘만 허용
orbivisorctl gpu pool create l40s --mode vgpu --vendor 10de --device 26b9 --node-group gpu --vgpu-type L40S-4Q,L40S-12Q

# vgpu: Intel Flex 170(8086:56c0, xe) — GPU를 4·8 VF로 나눈 몫만 허용(AMD는 --vendor 1002)
orbivisorctl gpu pool create flex --mode vgpu --vendor 8086 --device 56c0 --vgpu-type FLEX170-4,FLEX170-8

# mig: A100마다 3g.40gb 하나와 2g.20gb 둘
orbivisorctl gpu pool create a100mig --mode mig --vendor 10de --device 20b5 --mig-layout 3g.40gb,2g.20gb,2g.20gb

orbivisorctl gpu pools
# NAME     MODE         DEVICES        PROFILES                 CAPACITY                     NODES    ENABLED
# a100     passthrough  10de:20b5      -                        1/4                          2/2 ready  true
# l40s     vgpu         10de:26b9 group=gpu  L40S-4Q,L40S-12Q   L40S-4Q 3/12, L40S-12Q 0/4   1/1 ready  true
orbivisorctl gpu pool set l40s --vgpu-type L40S-4Q --dry-run    # 준 값만(목록은 통째로), --disable은 새 청구에 장치를 주지 않음
orbivisorctl gpu pool get a100                                  # spec·status JSON
orbivisorctl gpu pool delete a100                               # 장치는 원래 드라이버로(VM이 쓰면 409 gpu_pool_in_use)
```

- **미리 보기**(`--dry-run`, `POST|PUT /gpu-pools?dry_run=true`)는 쓰지 않고 노드가 vfio-pci에 묶을 함수(`bind`)와 풀에 들 장치(`devices`)를 돌려준다.
- **겹침.** 장치 하나는 풀 하나에만 든다. 손 목록끼리 또는 손 목록 ↔ 셀렉터가 같은 장치를 가리키면 **409** `gpu_device_taken`(`details{pool, node, address}`).
  셀렉터끼리 겹치면 **먼저 만든 풀**이 갖고 진 풀의 상태에 경고가 남는다.
- **바꾸기·지우기.** 이 풀을 청한 VM의 프로필이 새 설정에서 안 되거나, 지울 때 VM이 이 풀을 청하거나 쓰면 **409** `gpu_pool_in_use`(`details.vms`).
  풀에서 빠진 passthrough 장치는 원래 드라이버로 돌아간다(노드가 `{data_dir}/gpu/bound`에 묶은 것을 적어 둔다).
- **상태**(리더가 2초 모아·30초마다, 바뀔 때만 씀): `nodes[{node, devices, ready, error}]`, `capacity[{profile, total, used}]`(total = 빈 노드에 하나씩
  채운 수, used = 할당 수), `warnings`. `ready`는 passthrough면 장치가 모두 vfio-pci, vgpu면 vGPU 관리자, mig면 MIG가 켜짐(그리고 노드 온라인·찾기 오류 없음)이다.
- **CLI의 범위.** `gpu pool create`는 셀렉터 풀(`--vendor`·`--device`·`--node-group`, VF는 `--vf`)이나 손 장치 목록 풀(`--pci svc01/0000:41:00.0`, 여러 번)을
  만들고, `--allowed-folder /team-a`(경로나 id, 여러 번)로 청할 수 있는 VM 폴더를 정한다. `gpu pool set`은 셀렉터 풀의 조건, 손 목록 풀의 `--pci`(목록 통째로),
  `--allowed-folder`·`--no-allowed-folders`를 바꾼다. `model_contains`·`nodes`는 [선언형·Terraform](#선언형terraform)으로.

### 웹

**인프라 › 노드·클러스터 › GPU**(`/gpu`): 풀 카드(방식·모델·장치 수·프로필마다 쓰임 막대·준비/노드·경고, admin은 고치기·지우기), GPU 표(노드 → 노드 GPU 탭,
VM → VM GPU 탭, 30초마다), 준비 안 된 노드(IOMMU 꺼짐·vfio 없음·찾기 오류·풀 노드 `ready: false`의 까닭 → 점검), **GPU 노드 그룹 만들기**(GPU 자동·이름
`gpu-nodes`로 미리 채운 서랍). **풀 생성** 서랍: 방식 → 모델(찾은 장치에서) → 노드 그룹 → 허용 vGPU 형식 → MIG 배치(찾은 프로필 단추 + 7칸 그림) → 설명·켬
→ **미리 보기** → 만들기. 409는 무엇이 막는지 문장으로 보인다. 화면에 없는 칸(`allowed_folders`·손 장치 등)은 고칠 때 그대로 둔다.

### 선언형·Terraform

매니페스트 종류 `GpuPool`·`NodeGroup`(내보내기 `290-gpu-pools.yaml`·`280-node-groups.yaml`, 적용 차례 노드 그룹 → GPU 풀 → VM), spec은 저장 꼴 그대로다.
풀의 `allowed_folders`는 매니페스트에서 VM 폴더 경로다([선언형 운영](declarative.md#매니페스트)).

```yaml
apiVersion: orbivisor.io/v1
kind: GpuPool
metadata: { name: mi210 }
spec:
  mode: passthrough
  select: { vendor_id: "1002", device_ids: ["740f"], vf: true }   # SR-IOV VF를 통째로
  allowed_folders: [/ml]
---
apiVersion: orbivisor.io/v1
kind: GpuPool
metadata: { name: a100-svc03 }
spec:
  mode: passthrough
  devices: [{ node: svc03, address: "0000:41:00.0" }]             # 손 목록
```

Terraform은 `orbivisor_gpu_pool`·`orbivisor_node_group` 자원과 `orbivisor_vm`의 `gpus`·`gpu_policy`·`gpu_guest_metrics`·`placement`다 —
[orbivisor_gpu_pool](../../terraform/docs/resources/gpu_pool.md), [orbivisor_node_group](../../terraform/docs/resources/node_group.md),
[orbivisor_vm](../../terraform/docs/resources/vm.md). 같은 계획에서 노드 그룹 `auto_gpu.pool`이 함께 만들 풀을 가리키면 그룹 단계(풀보다 앞)가 400이다 —
풀을 먼저 적용한 뒤 다시 한다.

## VM에 GPU 주기

```bash
orbivisorctl vm create train --cores 16 --memory 65536 --disk train-root --gpu a100x2       # passthrough 둘(자동)
orbivisorctl vm create render --cores 8 --memory 32768 --disk render-root --gpu l40s:L40S-4Q --node-group gpu
orbivisorctl vm create pin1 --node svc03 --cores 8 --memory 32768 --disk pin1-root --gpu a100@0000:41:00.0   # 그 장치에 고정
orbivisorctl vm set render --gpu l40s:L40S-12Q      # 목록 전체를 바꿈 — 실행 중이면 "다음 켤 때"
orbivisorctl vm set render --no-gpu
orbivisorctl vm gpu train                           # 청구, 켠 노드가 준 장치(풀·프로필·노드·주소·vGPU/MIG 인스턴스), 지난 1시간 GPU 지표
orbivisorctl node gpu history svc03 0000:41:00.0 --range day   # GPU 하나의 지표 기록 요약(기본 지난 1시간, -o json은 답 그대로)
```

- **문법** `--gpu POOL[:PROFILE][xN][@DEVICE][,soft][,display]`(여러 번, 청구 8개·청구마다 1~8개). vgpu·mig 풀은 프로필이 필요하고 passthrough는 없다(400). 개수는 마지막
  `x숫자`로 읽는다 — `rtx6000`처럼 x와 숫자로 끝나는 풀 이름은 `rtx6000x1`로 쓴다. 같은 풀 vGPU는 VM당 형식 하나다(NVIDIA 규칙).
- **자동**(장치 없음): 배치기가 GPU 자리가 있는 노드만 고르고, 켜는 노드가 **같은 함수**(`gpu_fits`)로 노드 GPU 잠금 안에서 장치를 고른다(동시 켜기 둘이
  같은 장치를 잡지 않음). 모자라면 **409** `insufficient_gpu`와 무엇이 왜 모자란지: "no node has 1 free L40S-12Q in gpu pool l40s (svc03: GPU types in use:
  L40S-4Q×3)". `cluster.read`가 없는 사용자에게는 괄호 속 노드마다 까닭을 뗀다.
- **수동**(`@DEVICE`): VM의 `--node`가 있어야 하고(400) 그 노드의 그 장치를 쓴다. 고정 VM은 다른 노드로 가지 않는다. `,soft`(JSON `pin: soft`)면 그 장치를 못 쓸 때
  같은 풀의 다른 장치를 쓴다(장치 없이 쓰면 400). `,display`(JSON `display: true`)면 그 GPU를 주 화면으로(흉내 화면을 뺌, BIOS q35는 `x-vga=on`) —
  예 `--gpu a100@0000:41:00.0,soft,display`.
- **메모리는 고정된다.** vfio가 게스트 메모리를 모두 고정하므로 GPU VM은 메모리 핫플러그(`max_memory_mib`)를 받지 않고(400) virtio-mem을 빼며, 배치가 이 VM의
  메모리를 [오버커밋](capacity.md#오버커밋할당-배율) 배율과 관계없이 ×1.0으로 센다(한도가 `Unlimited`일 때만 빼고). 펌웨어는 UEFI를 권한다. 64비트 BAR 합이
  16 GiB를 넘으면 q35에 `pci-hole64-size`를 늘리고 UEFI면 OVMF 64비트 창, KVM이면 `host-phys-bits=on`도 단다([큰 BAR](#큰-bar8장-vm)).
- **막는 것.** 메모리 스냅샷과 메모리 스냅샷 되돌리기 **409** `gpu_state_not_savable`(디스크만 스냅샷은 됨), 라이브 마이그레이션 **409**
  `gpu_live_migration_unsupported`("stop the VM and start it on another node, or use `vm move --cold`"), 실행 중 GPU 바꿈은 핫플러그가 아니라 보류("다음 켤 때",
  `gpu_hotplug_unsupported`).
- **노드 그룹에 놓기.** `--node-group G [--node-group-mode hard|soft]`(기본 hard — 그룹 밖에 놓지 않음, soft는 벌점 50). GPU가 없는 VM에도 쓴다.
- **게스트 지표.** passthrough GPU는 호스트가 사용률을 못 본다 — `--gpu-guest-metrics on`이고 게스트 에이전트가 있으면 30초마다 게스트 안에서
  `nvidia-smi --query-gpu=…`(Windows `nvidia-smi.exe`)를 돌려 읽는다. 기본은 꺼짐(게스트 안에서 명령을 돌리므로 주인이 켬).
- **웹.** VM 만들기 화면의 구성도 아래 **GPU** 칸(GPU를 알린 노드가 있고, 이 폴더에 `gpu.use`가 있고, 쓸 수 있는 풀이 있을 때만): 풀 → 프로필(남은 자리) →
  개수 → 자동/수동(노드·장치) → 노드 그룹(soft 체크)·이동 정책·게스트 지표 → 자리 미리 보기 한 줄("들어감: node-a에서 켜집니다" — `POST /simulate`). 칸은
  청구 하나만 짓는다(여럿은 JSON·CLI·`apply`). VM 상세 **GPU** 탭: 이동 정책, 청구, 할당, 차트(사용률·메모리·인코더/디코더), passthrough에 게스트 지표가 꺼져
  있으면 "호스트에서 확인할 수 없음 — 게스트 지표를 활성화하세요" 스위치. VM 목록에는 GPU VM이 있을 때만 GPU 열(`L40S-4Q`·`2× a100`).

## 노드 그룹과 GPU 노드 아끼기

노드 그룹은 이름 있는 노드 집합이다(OpenStack 집합과 같은 자리). 멤버는 **손 목록 ∪ 레이블 셀렉터 ∪ GPU 자동**이고 리더가 계산해 상태에 쓴다. 노드는
여러 그룹에 들 수 있다. 클러스터는 그룹을 저절로 만들지 않는다.

```bash
orbivisorctl node-group create gpu --auto-gpu --reserve gpu                  # GPU가 있는 모든 노드, 아끼기 soft·80
orbivisorctl node-group create a100-nodes --auto-gpu --pool a100             # 풀 a100의 장치가 있는 노드만
orbivisorctl node-group create rack-a --selector zone=rack-a --node svc09    # 레이블 + 손
orbivisorctl node-group create ml --selector gpu=h100 --reserve team=ml --mode hard   # team=ml 레이블이 없는 VM은 못 들어감
orbivisorctl node-group list | get NAME | set NAME … | delete NAME           # 쓰는 VM·규칙·HA 그룹·풀이 있으면 409 node_group_in_use
```

**누가 그룹을 쓰나.** VM `placement.node_group`(`--node-group`), 배치 규칙 `node_group`(`nodes`·`node_tag` 대신 — 멤버를 노드로 봄), HA 그룹 `node_group`
(노드 목록 대신, 멤버 우선순위는 모두 0 — `nodes: []`), GPU 풀 셀렉터 `node_group`. CLI는 `placement-rule create|set … --node-group GROUP`,
`ha-group create|set … --node-group GROUP`(목록 `--node`와 함께 쓰지 않음 — 표의 노드 칸은 `group:GROUP`)이다.

**예약 대상**(`reserve`): GPU 노드가 GPU 없는 VM으로 차서 GPU VM이 못 들어가는 것을 막는다.

| `reserve.for` | `mode: soft`(기본) | `mode: hard` |
|---|---|---|
| `gpu` | GPU를 청하지 않는 VM이 이 그룹 노드에 놓이면 벌점 `weight`(1~100, 기본 80) — 다른 곳에 자리가 없으면 들어간다 | GPU를 청하지 않는 VM은 들어가지 못한다(`gpu_reserved`) |
| 레이블 `key=value` | 그 레이블이 없는 VM에 벌점 | 그 레이블이 없는 VM은 못 들어간다 |

soft 벌점은 배치 규칙의 soft 벌점과 같이 더해지고, [최적 배치](ha.md#최적-배치)의 규칙 고치기가 hard 위반이 없을 때 벌점 없는 노드로 옮긴다(`reserve:<그룹>`).
**웹** 인프라 › 노드·클러스터 › **노드 그룹**(`/node-groups`): 표(멤버·조건 칩·아끼기·멤버 노드에서 도는 VM 수·멤버 노드의 GPU 합), 만들기·고치기 서랍, 지우기
409는 무엇이 쓰는지 보인다.

## 옮기기: 이동 정책과 콜드 마이그레이션

GPU VM은 라이브로 옮기지 않는다. 그래서 "라이브로 옮겨 비우는" 길에는 VM마다 **이동 정책**(`gpu_policy`)을 쓴다. VM에 없으면 클러스터 기본
(설정 `gpu_policy` — `orbivisorctl gpu policy restart`, admin, 모든 노드가 `gpu-default-policy`를 알아야 함, 아니면 **409** `cluster_upgrading`),
그것도 없으면 `block`이다. 웹은 GPU 화면의 **이동 정책 › 클러스터 기본값**(admin만 바꿈), 선언형은 `Settings` 문서의 `gpu_policy`다.
VM 만들기 GPU 칸의 "클러스터 기본값"은 VM에 정책을 적지 않는다는 뜻이다.

| 정책 | 비우기·유지보수 | HA 되돌아가기(failback) |
|---|---|---|
| `block`(기본) | 남기고 비우기 Task가 끝에 "N GPU VM(s) block the drain: train (gpu_policy block: …)"로 실패 | 하지 않음 |
| `restart` | 켤 조건으로 대상을 골라 콜드 마이그레이션(다운타임) | 콜드 마이그레이션으로 옮겨 돌아감 |
| `stop` | 끄고 둔다 | 하지 않음 |

```bash
orbivisorctl vm set train --gpu-policy restart
orbivisorctl gpu policy                     # 클러스터 기본(cluster GPU move policy: block)
orbivisorctl gpu policy restart             # 정책 없는 GPU VM 모두
orbivisorctl vm move train svc04 --cold     # 끔(15분) → 대상 다시 확인 → 노드 바꾸고 켬 → 5분 안에 못 켜면 원래 노드에서 다시 켬
```

- **콜드 마이그레이션**(`POST /vms/{key}/move {node, cold: true}`, 권한 `vm.migrate`, Task `vm-move-cold`): 꺼진 VM은 노드만 바꾼다. 대상에 GPU 자리가 없으면 **409**
  `insufficient_gpu`, hard 규칙이면 `placement_rule`. **공유 풀 디스크만** 옮긴다 — 노드 로컬 디스크 VM은 **409** `migration_unsupported`(먼저 공유 풀로 옮긴다).
  GPU가 없는 VM에도 쓸 수 있다.
- **비우기 대화상자**(웹 "노드 비우기…")에는 그 노드에 GPU VM이 있을 때 VM·청구·지금 정책과 "모든 VM의 정책을 다음으로 설정" + 적용이 붙는다. 비우기 미리 보기는 GPU VM을
  `gpu_live_migration_unsupported`로 막힘에 보인다.
- **HA 다시 켜기**는 GPU 자리가 있는 노드만 고른다. 자리가 없으면(GPU 노드가 모두 꺼졌거나 대기 포함) VM은 `status.ha.waiting: insufficient_gpu`와 `last_error`
  "HA cannot find a node for this VM: no node has …"로 기다린다. HA 옮기기(라이브)는 GPU VM을 건너뛴다.
- **N+1·시뮬레이션.** [HA 대비](capacity.md#ha-대비n1)와 `simulate`가 실제 복구와 같은 함수라 GPU 자리 N+1을 이미 센다. GPU VM을 더해 보려면
  `simulate -f`의 `add_vms`에 `gpus`(그리고 `placement`)를 넣는다(수동 `device`는 400 — 가짜 VM에 노드가 없음):

```yaml
- add_vms: {"count":4,"vcpus":8,"memory_mib":32768,"disks":[{"pool":"ceph","size_bytes":85899345920}],"gpus":[{"pool":"l40s","profile":"L40S-4Q"}]}
- fail: {"nodes":["svc03"]}
```

- **DRS(최적 배치)**는 GPU VM을 옮길 후보에서 뺀다(`has GPUs`). **DPM**은 GPU VM이 도는 노드를 끄지 않고(거절 `gpu_vms`), `insufficient_gpu`로 기다리는 VM의 풀
  장치를 가진 대기 노드를 깨운다(`insufficient_gpu`, 추천 모드에서도) — [에너지와 전원 관리](energy.md#안전-규칙).
- **복제·템플릿 배포**는 청구를 복사하되 수동 고정 `device`는 뺀다. 배포 때 청구를 바꿀 수 있다: `template deploy --gpu a100x2`(여러 번 — 청구 전체),
  `--no-gpu`(빼기), API `POST /vms/{key}/clone`의 `gpus`(바꾼 청구는 새 폴더의 `gpu.use`와 풀의 `allowed_folders`를 본다 — 모든 노드가 기능
  `deploy-gpus`를 알 때만, 아니면 409 `cluster_upgrading`). **로컬 디스크 복제** 대상에 GPU 자리가 없으면 경고(`replica_no_gpu` — HA 때 켤 수 없음).

## 복원·DR·fleet

백업·DR·다른 클러스터의 풀 이름이 다를 수 있어 **풀 맵**을 받는다. 복원은 VM을 꺼진 채 만드므로 복원 노드에는 GPU 조건이 없고, 켤 때 켜기 길을 지난다.

```bash
orbivisorctl backup restore train-20261208-030000 --name train --pool ceph --gpu-pool a100=dr-a100   # 주지 않은 풀은 같은 이름이어야 함
orbivisorctl backup restore train-20261208-030000 --name train --pool ceph --no-gpu                  # GPU 청구를 뺌
orbivisorctl vm fleet-move train --remote dc2 --gpu-pool a100=b-a100                                 # 없으면 같은 이름, 수동 고정 장치는 뺌
```

- **복원**(`RestoreRequest.gpu_pools`·`no_gpu`): 맵 뒤 풀이 이 클러스터에 없으면 **400** `gpu_pool_missing`, 백업에 없는 풀을 맵에 적으면 400.
- **DR 계획**(`RecoveryPlanSpec.gpu_pools`): 장애 조치 준비(보고서·실행)에 풀이 없으면 `gpu-pool` 항목으로 보이고, 실행의 복원 요청에는 그 VM이 쓰는 풀의 맵만
  싣는다. CLI 옵션은 없다(DR 계획 API의 `gpu_pools`로 둔다). 계획 확인(`check`)은 GPU를 보지 않는다.
- **fleet**: 라이브(`vm fleet-migrate`)는 GPU VM이면 **409** `gpu_live_migration_unsupported`. 콜드 마이그레이션(`vm fleet-move`)은 풀 맵을 받고, 받는 클러스터가 `gpu`를
  모르면 **409** `remote_upgrading`.

## 모니터링

### 차트와 기록

- **5초 표본.** 노드는 자기가 알린 GPU만 읽는다(GPU가 없으면 아무것도 안 함). NVIDIA는 NVML(사용률 gpu·mem, FB 사용/전체, 온도·최대 동작 온도, 전력,
  SM 클럭, ECC volatile 정정·비정정, Xid), AMD는 sysfs `gpu_busy_percent`·`mem_info_vram_{used,total}`·hwmon 온도·전력, Intel은 hwmon·`gt_act_freq_mhz`(사용률 없음).
  NVML 호출은 따로 둔 스레드에서 2초 제한 — 넘으면 그 표본을 버리고 `gpus.error`를 쓴다(노드가 멈추지 않음).
- **VM 값.** vGPU·MIG는 호스트 NVML의 인스턴스 값을 mdev UUID나 NVML VM id로 VM에 잇는다. passthrough는 [게스트 지표](#vm에-gpu-주기)를 켠 VM만.
- **기록(RRD).** `{data_dir}/metrics/gpu/<주소>.rrd`(칸 `util`·`mem_util`·`fb_used_mib`·`fb_total_mib`·`temp_c`·`power_w`·`sm_clock_mhz`·`ecc_corrected`·`ecc_uncorrected`)와
  `metrics/vm-gpu/<VM id>.rrd`(`util`·`mem_util`·`fb_used_mib`·`enc_util`·`dec_util` — VM의 모든 GPU 합, VM을 따라 주인 노드로 옮겨 감). 층은 다른 기록과 같다.
  API `GET /metrics/gpu/{node}/{address}?range=…`·`GET /metrics/vm-gpu/{vm}?range=…`(기존 기록 질의 모양).
- **노드 전력.** 노드 W 원천이 RAPL·모델이면 GPU W를 더한다(Prometheus·화면 원천 `rapl+gpu`·`model+gpu`, BMC 원천은 이미 들어 있어 더하지 않음).
- **웹.** 노드 상세 **GPU** 탭(노드가 GPU를 알릴 때만): 호스트 사실(IOMMU·재매핑·vfio-pci·NVIDIA 드라이버·vGPU 관리자·NVML), 준비 점검, 장치 고르기(`?gpu=주소`) →
  드라이버·풀·메모리·NUMA·격리·VF, MIG 배치 그림(7칸)·`layout_pending`/`reset_required`, vGPU 형식 자리, 차트 넷(사용률·메모리·온도·전력), admin "GPU 설정"(제외·VF 수).
  노드 목록에는 GPU 노드가 있을 때만 GPU 열 칩(`2× A100 80GB · MIG`). 홈 **GPU** 카드(GPU 노드가 있으면 용량 여유 뒤에 끼움): 평균 사용률·GPU 수·붙은 VM 수·풀마다
  쓰임 막대·GPU 경보 수·"GPU 열기".

### Prometheus와 DCGM

노드마다 `GET /api/v1/metrics`([Prometheus](cluster.md#prometheus))에 GPU가 있을 때만 줄이 생긴다. 이름과 뜻은 NVIDIA
[DCGM exporter](https://github.com/NVIDIA/dcgm-exporter)의 필드에 맞췄다 — 이미 DCGM 대시보드를 쓰면 아래로 바꿔 읽는다.

| Orbivisor | 레이블 | DCGM 필드 | 다른 점 |
|---|---|---|---|
| `orbivisor_gpu_utilization_ratio` | `node`, `gpu`(PCI 주소), `model`, `pool` | `DCGM_FI_DEV_GPU_UTIL` | 0~1(DCGM은 %) |
| `orbivisor_gpu_memory_used_bytes` | 〃 | `DCGM_FI_DEV_FB_USED` | 바이트(DCGM은 MiB) |
| `orbivisor_gpu_memory_total_bytes` | 〃 | `DCGM_FI_DEV_FB_USED` + `DCGM_FI_DEV_FB_FREE` | 바이트 |
| `orbivisor_gpu_temperature_celsius` | 〃 | `DCGM_FI_DEV_GPU_TEMP` | |
| `orbivisor_gpu_power_watts` | 〃 | `DCGM_FI_DEV_POWER_USAGE` | |
| `orbivisor_gpu_ecc_errors_total` | 〃 + `kind` = `corrected`·`uncorrected` | `DCGM_FI_DEV_ECC_SBE_VOL_TOTAL`·`DCGM_FI_DEV_ECC_DBE_VOL_TOTAL` | counter, 드라이버를 올린 뒤의 누적(volatile) |
| `orbivisor_gpu_xid_errors_total` | 〃 + `xid` | `DCGM_FI_DEV_XID_ERRORS` | counter — Xid 번호마다 **이 노드 프로세스가 산 동안의 수**(DCGM은 마지막 Xid 값) |
| `orbivisor_gpu_assigned` | `node`, `gpu`, `vm_id` | — | 1 = 그 GPU가 VM에 붙음 |
| `orbivisor_vm_gpu_utilization_ratio`, `orbivisor_vm_gpu_memory_used_bytes` | `vm_id`, `gpu`, `pool`, `profile` | — (vGPU 인스턴스·게스트 값) | vGPU·MIG는 호스트 NVML, passthrough는 게스트 에이전트 |
| `orbivisor_gpu_pool_capacity`, `orbivisor_gpu_pool_used` | `pool`, `profile` | — | 리더 노드만(겹쳐 더하지 않게) |

SM 클럭·메모리 사용률(`mem_util`)·인코더/디코더는 기록과 화면에만 있고 Prometheus에는 없다. 팬·PCIe 처리량·스로틀 비트·MIG 인스턴스별 메모리·GPM은 읽지 않는다.

### 경보

기본 안전 규칙 다섯이 모든 노드가 `gpu`를 알 때 대상 없이 한 번 깔린다([기본 안전 규칙](cluster.md#기본-안전-규칙)). GPU가 없으면 대상이 없어 울리지 않는다.

| 기본 규칙 | 조건 | 심각도 | `--for` | 평가 |
|---|---|---|---|---|
| `default-gpu-xid` | `gpu_xid{critical_set}` — 지난 1시간 안에 치명 Xid(비면 48·63·64·74·79·92·94·95). 79(GPU fell off the bus)는 노드 재시작 필요 | critical | 0 | 노드, 부품 = GPU 주소 |
| `default-gpu-ecc-uncorrectable` | `gpu_ecc_uncorrectable` — 드라이버를 올린 뒤 비정정 ECC > 0(GPU 리셋·드라이버 다시 올리면 풀림) | critical | 0 | 노드 |
| `default-gpu-temperature` | `gpu_temperature{celsius}` — 없으면 NVML 최대 동작 온도 − 5 ℃, 그것도 모르면 85 ℃ | warning | 300초 | 노드 |
| `default-gpu-missing` | `gpu_missing` — 풀에 이름으로 넣은 장치나 VM에 붙은 장치가 노드 목록에서 사라짐 | critical | 0 | 리더 |
| `default-gpu-pool-exhausted` | `gpu_pool_exhausted` — 풀 프로필 남은 자리가 0이고 켜라 했는데 돌지 않는 VM이 그 풀·프로필을 청함 | warning | 0 | 리더, 대상 종류 `gpu_pool` |

```bash
orbivisorctl alert rule create gpu-hot --when 'gpu_temperature(celsius=80) for 10m' --severity warning --target ops-mail
orbivisorctl alert rule create xid79 --when 'gpu_xid(critical_set=[79])' --severity critical --target phone
```

GPU 조건은 조건 트리(`and`·`or`·`not`)에 넣지 못한다(400). 노드 경보는 표본에 있는 GPU만 본다(표본에 없는 GPU는 모름). 웹 경보의 `gpu_pool` 대상 링크는
아직 경보 화면(`/alerts`)으로 간다.

## 할당량·계량

- **할당량**(`FolderQuota.gpus`, 풀마다 GPU 단위 — vGPU·MIG 인스턴스 하나 = 1): 켤 때(켜진 채 만들기·GPU 바꾸기 포함) 조상 폴더마다 하위의 켜진 VM GPU 합 + 이
  VM이 상한을 넘으면 **409** `quota_exceeded`("folder /ml would use 5 of 4 GPUs of gpu pool \"a100\"", `details.dimension = "gpus:a100"`). 꺼진 VM은 세지
  않는다. 두는 법은 `orbivisorctl folder quota set /ml --gpu a100=4`(여러 번, `a100=none`은 지우기 — `folder usage`가 풀마다 "GPUs (a100): 3 of 4
  (bound by /ml)"), `PATCH /api/v1/folders/{id}` `{"quota": {"gpus": {"a100": 4}}}`, 매니페스트 `Folder`의 `quota.gpus`, 웹 폴더 할당량 창의 "GPU 풀 a100의 GPU"
  칸(GPU 노드가 있는 클러스터의 VM 폴더 — [폴더 할당량](folders.md))이다.
- **계량**(`UsageSlot.gpu: [{pool, profile, seconds}]`): 계량기가 VM `status.gpus`(할당 하나 = 단위 하나)를 초로 쌓는다. 내보내기 `include=gpu`면
  `vms`·`vm`·`folders` 합 열 끝에 표에 나온 (풀, 프로필)마다 **`gpu_hours_<풀>_<프로필>`**(passthrough는 `gpu_hours_<풀>`) 열이 붙는다. GPU를 쓰지 않으면 열도
  없다(바이트 그대로). 질의 답(`GET /usage/vms`·`/usage/vms/{key}`·`/usage/folders`)의 합에는 늘 `gpu: [{pool, profile?, hours}]`가 든다(쓰지 않았으면 빠짐).
  CLI는 `--include gpu`(표에 GPU 단위·시간 합 열 `GPU_H`, `energy,gpu`로 함께):

```bash
orbivisorctl usage --include gpu --period this-month                 # 표: VM마다 GPU_H
orbivisorctl usage --include gpu --period this-month -o csv > gpu-hours.csv   # 풀·프로필마다 gpu_hours_* 열
```

  사용량 목록 JSON(`/usage/vms` 등)·화면에는 GPU 시간 칸이 없다. 요금표는 없다(계획 87 — 무엇에 얼마를 매길지는 요금 쪽이 고름). [사용량(계량)](usage.md#csv-열-사전).

## 권한·감사

- **`gpu.use`**: VM에 GPU 청구를 넣거나 바꾸려면(바뀌지 않으면 보지 않음) VM 폴더에 필요하다 — 없으면 **403**. 기본 역할 operator·admin에 있다. 사용자 정의 역할에는
  CLI·API로 넣는다(웹 역할 편집 화면의 권한 목록에는 아직 없다).
- **`allowed_folders`**(풀 spec, 비면 모든 폴더): VM 폴더(조상 포함)가 목록에 없으면 **403**. VM 폴더·공간 폴더만 받는다(400).
- **감사**: 요청 줄(`POST /gpu-pools` 등 — `gpu_pool.create|update|delete NAME (mode)`, `node_group.*`), VM 만들기·고치기의 `vm.gpu pool[:profile][xN][@device],…`·`vm.gpu none`,
  노드 PUT의 `node.gpu vfs=… exclude=…`, 노드의 시스템 줄 `node.gpu-bind`(`ADDR -> vfio-pci (gpu pool P)`)·`node.mig-layout`.

## CLI·API 요약

| CLI | API | 권한 |
|---|---|---|
| `gpu list` | `GET /gpus` → `{items: [{node, node_name, device, pool?, uses?: [{vm, vm_name, assignment}], sample?}]}` | `cluster.read` |
| `gpu pools`, `gpu pool get\|create\|set\|delete` (`--dry-run`) | `GET\|POST /gpu-pools`, `GET\|PUT\|DELETE /gpu-pools/{key}`(`?dry_run=true` → `{bind, devices}`) | 읽기 `cluster.read`, 쓰기 `cluster.admin` |
| `node gpu check NODE` | `GET /nodes/{key}/gpu-check` → `{items: [{item, state, detail, fix?}]}` | `cluster.read` |
| `node gpu set NODE --vfs ADDR=N\|--no-vfs --exclude ADDR\|--no-exclude` | `PUT /nodes/{key}`의 `spec.gpu{vfs?, exclude?}`(`{}`면 지움) | `cluster.admin` |
| `node-group list\|get\|create\|set\|delete` | `GET\|POST /node-groups`, `GET\|PUT\|DELETE /node-groups/{key}` | 읽기 `cluster.read`, 쓰기 `cluster.admin` |
| `vm create\|set --gpu … --node-group G --node-group-mode hard\|soft --gpu-policy block\|restart\|stop --gpu-guest-metrics on\|off`, `vm set --no-gpu` | VM `spec.gpus`·`placement{node_group, mode}`·`gpu_policy`·`gpu_guest_metrics` | `vm.config` + `gpu.use` |
| `vm move VM NODE --cold` | `POST /vms/{key}/move {node, cold: true}` → 202 Task `vm-move-cold` | `vm.migrate` |
| `vm gpu VM [--range …]` | VM `status.gpus`, `GET /metrics/vm-gpu/{key}` | VM 읽기 |
| — | `GET /metrics/gpu/{node}/{address}` | `cluster.read` |
| `backup restore … --gpu-pool OLD=NEW\|--no-gpu`, `vm fleet-move … --gpu-pool SRC=DST` | 복원·fleet 요청의 `gpu_pools`·`no_gpu` | 복원·fleet 권한 |

오류 코드: `insufficient_gpu`·`gpu_feature_missing`(배치 까닭)·`gpu_device_taken`·`gpu_pool_in_use`·`node_group_in_use`·`gpu_state_not_savable`·
`gpu_live_migration_unsupported`·`gpu_pool_missing`·`quota_exceeded`(`gpus:<풀>`)·`cluster_upgrading`.

## 모델별 호환

계획 95가 모델마다 다른 곳(이름·MIG 프로필·큰 BAR·HGX 패브릭·NPU)을 채웠다. **실기로 확인한 모델은 없다** — 아래 "고정물"은 출처(pci.ids·NVIDIA
MIG/vGPU/Fabric Manager 안내서·제조사 문서·QEMU/edk2 원본)대로 적은 가짜 sysfs·NVML·QEMU 인자 시험으로 확인했다는 뜻이고, "실기 필요"는 하드웨어에서만
알 수 있는 것이다. 설계와 출처는 [계획 95 설계](../superpowers/specs/2026-12-09-accel-compat-design.md).

### NVIDIA 데이터센터 GPU

| 모델(PCI id `10de:…`) | passthrough | MIG(GPU당 최대 7) | MIG-backed vGPU 이름 | 고정물로 확인 | 실기 필요 |
|---|---|---|---|---|---|
| A100 40GB(`20b0` SXM4, `20b1`·`20f1` PCIe) | 됨 | 1g.5gb·1g.5gb+me·1g.10gb·2g.10gb·3g.20gb·4g.20gb·7g.40gb | `A100-…`, `A100X-…` | 이름·MIG 배치 검사 | 벤더 VFIO 형식 목록 |
| A100 80GB(`20b2` SXM4, `20b5` PCIe) | 됨 | 1g.10gb·+me·1g.20gb·2g.20gb·3g.40gb·4g.40gb·7g.80gb | `A100D-…`, `A100DX-…` | 이름·MIG·찾기(계획 94 고정물) | |
| H100 80GB(`2330` SXM5, `2331` PCIe) | 됨 | A100 80GB와 같은 이름 | `H100-…`, `H100XM-…` | 이름·MIG·HGX 8장+NVSwitch 넷 찾기·점검 | Fabric Manager와 함께 |
| H100 94GB(`2321` H100L/NVL, `2339` SXM5) | 됨 | 1g.12gb·+me·1g.24gb·2g.24gb·3g.47gb·4g.47gb·7g.94gb | `H100L-…`, `H100XL-…` | 이름·MIG | |
| H200 141GB(`2335` SXM, `233b` NVL) | 됨 | 1g.18gb·+me·1g.35gb·2g.35gb·3g.71gb·4g.71gb·7g.141gb | `H200-…`, `H200X-…` | 이름·MIG·8장 큰 BAR 인자 | |
| B300(`3182` SXM6) | 됨 | 1g.34gb·+me·1g.67gb·2g.67gb·3g.135gb·4g.135gb·7g.269gb | `B300X-…` | 이름·MIG·HGX(NVSwitch 안 보임) 점검·8장 큰 BAR 인자 | BAR 크기, Fabric Manager+NVLSM |
| B200(`2901`·`290a`, `2909` HGX) | 됨 | 꼴만 받음(1g.23gb…7g.180gb — 표 없음) | `B200X-…` | 이름·HGX 점검 | MIG 표 대응 |
| A800·H800·H100 64/96GB·GH200 | 됨 | 꼴만 받음(MIG 안내서에 SKU별 표 없음) | `A800D-…`, `H800…` | 이름 | 모두 |

- **MIG 배치 검사**: MIG 풀의 `mig_layout`이 그 모델 표에 없는 프로필이거나, 프로필마다 최대 수(예: `+me`는 하나)·계산 조각 합 7을 넘으면 준비 점검에
  `<주소> mig layout` 경고가 뜬다(예: H200에 A100 80GB 배치 `7g.80gb`). 놓을 자리까지는 보지 않는다 — `nvidia-smi`가 거절하면 노드 `gpus.error`에 보인다.
- **프로필 꼴**: `<n>g.<GB>gb`에 `+me`, RTX PRO Blackwell의 `+me.all`·`-me`·`+gfx`. MIG-backed vGPU 이름 `<보드>-<조각>-<GB>C`, 미디어 엔진은 `…CME`(`+me` 바탕).
- **Windows 게스트**: NVIDIA는 A30·A100·A800·H100·H200·B200·B300에서 MIG-backed vGPU Windows VM을 지원하지 않는다(vGPU 안내서 제한 절).

### HGX 보드와 NVLink(Fabric Manager)

HGX A100·H100·H200 보드는 NVSwitch가 PCI 장치(`10de:1af1`·`10de:22a3`)로 보인다 — 노드는 이것을 GPU가 아니라 `status.gpus.nvswitches`로 알리고 웹 노드 GPU 탭에
"NVSwitch 4개(HGX)"로 보인다. HGX B200·B300은 NVSwitch가 PCI에 보이지 않고(CX7 다리 뒤) GPU id로 안다. 준비 점검의 `nvlink fabric` 줄:

| 상황 | 상태 | 할 일(NVIDIA Fabric Manager 안내서) |
|---|---|---|
| passthrough 풀이 HGX GPU를 가짐 | warn | **공유 NVSwitch**(권함): 서비스 VM에 NVSwitch(또는 B200/B300의 CX7 다리 PF)와 Fabric Manager(`FABRIC_MODE=1`, Blackwell은 NVLSM도)를 두고 GPU 파티션(1·2·4·8장)을 켠 뒤 손님 VM에 그 GPU만 준다. **전체 passthrough**: GPU와 패브릭 장치를 모두 한 VM에 주고 게스트가 Fabric Manager를 돌린다 |
| vGPU·MIG 풀만 | ok | 호스트에서 Fabric Manager(Blackwell은 NVLSM도)를 돌린다 |

Orbivisor는 찾기·점검·안내만 한다 — 파티션 켜기, NVSwitch·CX7 다리 passthrough는 하지 않는다. 한두 장 VM에 NVLink가 필요 없으면 PCIe로도 돈다(파티션 밖 NVLink는 꺼 둔다).

### 큰 BAR(8장 VM)

VM의 GPU 64비트 BAR 합이 16 GiB를 넘으면 창 = `2^n ≥ 합 × 2`를 잡는다.

| 8장 VM | BAR1(GPU당) | q35 `pci-hole64-size`·OVMF `X-PciMmio64Mb` | aarch64 `highmem-mmio-size` | NVIDIA 권장 VM MMIO 합 |
|---|---|---|---|---|
| A100 80GB·H100 | 128 GiB(제품 설명서) | 4096G | 2048G | 2 TB(256 GB×8) |
| H200 NVL | 256 GiB(제품 설명서) | 8192G | 4096G | 4 TB(512 GB×8) |
| B300 | 공개 수치 없음 — 512 GiB로 셈 | 16384G(OVMF 상한 16 TiB) | 8192G | 6 TB(768 GB×8) |

- **q35**: `-global q35-pcihost.pci-hole64-size=<창>`, UEFI면 `-fw_cfg name=opt/ovmf/X-PciMmio64Mb,string=<창 MiB>`(OVMF 기본 창 32 GiB — NVIDIA 알려진 문제
  200719557의 우회와 같음), KVM이면 `-cpu …,host-phys-bits=on`(이름 있는 CPU 모델은 40비트 = 1 TiB라 QEMU가 "phys-bits too low"로 끝남). 호스트 CPU 주소 폭이
  46비트(64 TiB) 이상이면 RAM 4 TiB와 함께 든다.
- **aarch64 `virt`**: 높은 PCIe 창 기본 512 GiB에 들면(H100 두 장까지) 그대로이고, 넘으면 `-machine virt,highmem-mmio-size=<창>,…` — **QEMU 10.0 이상**이어야 한다
  (낮으면 속성을 모른다며 켜지지 않는다). KVM IPA 폭도 창 끝까지 닿아야 한다.

### NPU·AI 가속기

| 제조사(PCI vendor) | 찾는 장치 이름(device id) | 클래스 | passthrough | 분할 | 지표 |
|---|---|---|---|---|---|
| Rebellions(`1eff`) | RBLN-CA2·CA11·CA12·CA21·CA22(ATOM+)·CA25·CR03·CR13(REBEL)·CR23 | 0x1200 | 됨(제조사가 KVM passthrough만 지원, 게스트 64비트 MMIO CR13 512 GB·CA25 128 GB) | 없음(NPU 공유 미지원) | hwmon 있으면 온도·전력 |
| FuriosaAI(`1ed2`) | Warboy(`0000`)·RNGD(`0001`)·RNGD-P·RNGD-S | 0x1200 | 됨 | RNGD SR-IOV 8 VF — passthrough 풀 `select.vf`로 | hwmon 있으면 |
| Intel Gaudi(`1da3`) | Gaudi2(`1020`)·Gaudi3(`1060`·`1063`) | 0x1200 | 됨(제조사: passthrough만, SR-IOV·MIG 없음) | 없음 | hwmon 온도·전력 |
| Tenstorrent(`1e52`) | Grayskull·Wormhole·Blackhole | 0x1200 | 됨 | 없음 | hwmon 온도·전력 |
| Huawei Ascend(`19e5`) | 이름 없음(pci.ids에 없음 — PCI id로 보임) | 0x1200으로 찾음 | 됨(확인 못함) | 확인 못함 | hwmon 있으면 |
| AMD Instinct(`1002`) — GPU로 셈 | MI210·MI250(X)·MI300A·MI300X·MI308X·MI325X·MI350X·MI355X | 0x0380(MI2xx)·0x1200(MI3xx) | 됨 | MxGPU SR-IOV(GIM 드라이버) — vgpu 풀([AMD·Intel vGPU](#amdintel-vgpu)) 또는 `select.vf` | sysfs 사용률·VRAM·hwmon |

- NPU는 GPU 표·노드 GPU 탭에 **NPU** 배지와 함께 보이고(`kind: npu`), 풀은 **passthrough만** 된다 — vgpu·mig 풀이 NPU를 가지면 준비 점검이 그 장치 줄을
  fail로 알린다("only NVIDIA GPUs offer …"). 제조사를 모르는 0x1200 장치도 NPU로 찾는다.
- 지표는 장치 아래 hwmon의 온도·전력뿐이다. 사용률·메모리는 제조사 CLI(`rbln-smi`·`furiosa-smi`·`hl-smi`·`npu-smi`·`amd-smi`)에만 있어 읽지 않는다 —
  게스트에서는 VM 안 도구로 본다.
- 드라이버는 게스트에 깐다(호스트는 vfio-pci로 묶음). 제조사 VM 안내서의 게스트 MMIO 요구는 위 [큰 BAR](#큰-bar8장-vm) 계산으로 덮는다(BAR 합이 16 GiB를 넘을 때).

## AMD·Intel vGPU

계획 126([설계](../superpowers/specs/2026-12-18-plan126-amd-intel-vgpu-design.md)). AMD MxGPU와 Intel SR-IOV GPU는 GPU 하나를 **SR-IOV VF N개**로 나누고
VF 하나를 VM 하나에 통째로 준다 — 하드웨어(GPU 펌웨어·GuC)가 VF 사이 시간을 나누고(MI300X·MI350 분할 모드는 공간 분할) 장치 메모리를 VF마다 떼어 준다.
그래서 형식 하나는 "이 GPU를 VF 몇 개로"이고, 나머지는 NVIDIA vGPU와 같다: VM은 `--gpu flex:FLEX170-4`로 청하고, GPU 하나에 형식 하나(첫 vGPU가 정함),
같은 형식이 있는 GPU를 먼저 채우며, 배치·켜기 검사·할당량(vGPU 하나 = 1)·계량(`gpu_hours_flex_FLEX170-4`)·HA·콜드 마이그레이션·시뮬레이션·VM 만들기 GPU 칸이 같은
길로 돈다. Intel GVT-g(내장 GPU mdev)도 같은 vgpu 풀로 받지만 **옛 길**이다.

| | AMD MxGPU | Intel SR-IOV(xe) | Intel SR-IOV(i915 backports) | Intel GVT-g(옛 길) |
|---|---|---|---|---|
| GPU(PCI id) | MI210 `740f`·MI300X `74a1`·MI308X `74a2`·MI325X `74a5`·MI350X `75a0`·MI355X `75a3`·MI350P `75a8`·Radeon PRO V710 `7460` | Arc Pro B50 `e212`·B60 `e211`·B65 `e222`·B70 `e223`(Battlemage), Flex `56c0`·`56c1`·`56c2`(`xe.force_probe`), 내장 Gen12 | Flex 170·140·170V, Max 1550 `0bd5`·`0bd6`·1100 `0bda` | Broadwell~Comet Lake 내장 GPU |
| 호스트 드라이버(노드가 보는 것) | PF가 `gim`에 묶임(amdgpu는 막음) | PF가 `xe`, `sriov_totalvfs` > 0 | PF가 `i915` + `drm/card*/prelim_iov` | PF가 `i915` + `mdev_supported_types/i915-GVTg_*` |
| 형식 | `MI300X-8` — **GIM이 켠 VF 수 하나** | `B60-1`·`-2`·`-4`·`-8`·`-16`(≤ 허용 수, 지금 수 더함) | xe와 같음 | `GVTg_V5_4`(끝 수 = GPU당 수) |
| VF 수 바꾸기 | 사람이: GIM `vf_num`(GPU마다), MI300X·MI350은 `amd-smi set --accelerator-partition`(VM이 없을 때) | 노드가 **GPU가 비었을 때** VM을 켜며 `sriov_drivers_autoprobe=0`, `sriov_numvfs` 0 → N(드라이버가 메모리·시간 조각을 똑같이 나눔) | xe와 같음(`auto_provisioning`) | 없음(mdev를 만듦) |
| 게스트 | `amdgpu`(ROCm) | Intel GPU 드라이버(xe·i915 VF) | 같음 | i915 |

- **framebuffer**는 장치 메모리 ÷ N(노드가 읽은 값, 없으면 모델 표 — B65·B70·MI308X·MI350P는 모름 0). AMD VF 메모리가 똑같이 나뉘는지는 GIM 설정
  (`pf_fb_size` 따위)에 달려 있다 — 어림값이다.
- **VF 고르기**: 노드가 `virtfn0…`에서 안 쓰는 VF(IOMMU 그룹이 있어야 함)를 골라 vfio-pci에 묶어(`amd-vfio-pci` 같은 변형 드라이버면 그대로) QEMU에 PCI 장치로
  준다. 끄면 VF는 vfio-pci에 남고 VF 수도 그대로다. vgpu 풀이 가진 PF의 VF는 `select.vf` passthrough 풀에 들지 않는다(NVIDIA 벤더 VFIO VF도 같음).
  노드 설정이 뺀(`--exclude`) VF는 주지 않고 그 VF가 있는 동안 VF 수도 바꾸지 않는다. VF 수를 바꾸기 전 `sriov_drivers_autoprobe`에 0을 쓰고 되돌리지 않는다.
- **AMD에서 형식이 GIM 수와 다르면**(GIM을 다시 올려 VF 수가 바뀜) VM을 켜지 않고 `last_error`에 "AMD GIM set M VFs on GPU …; this profile needs N"을 남긴다.
- **VF 시간 조각**(Intel): 노드가 첫 VF의 `exec_quantum_ms`·`preempt_timeout_us`를 읽어(xe `sriov_admin`은 커널 6.19부터, i915 `prelim_iov`) 0(제한 없음)이면
  점검이 `<주소> time slice` 경고를 낸다 — 한 VM이 GPU를 오래 쥐어 다른 VM을 느리게 할 수 있다. 위 커널 xe는 자동 배정 때 16 ms·16000 µs를 준다. Orbivisor는
  값을 쓰지 않는다(xe는 값을 바꾸면 "custom" 배정이 되어 다음 VF 수 바꾸기 때 자동 배정이 꺼진다).
- **준비 점검의 고칠 명령**(커널 인자·모듈은 사람이 바꾼다):

```bash
# AMD: 호스트 amdgpu를 막고 AMD GIM(github.com/amd/MxGPU-Virtualization)을 설치
grubby --update-kernel=ALL --args="modprobe.blacklist=amdgpu" && reboot
# Intel xe: VF 허용 수(0이면 SR-IOV 꺼짐), Flex는 xe.force_probe=<id>와 modprobe.blacklist=i915
grubby --update-kernel=ALL --args="xe.max_vfs=16" && reboot
grubby --update-kernel=ALL --args="modprobe.blacklist=i915 xe.force_probe=56c0" && reboot
# Intel GVT-g(옛 길): 커널이 CONFIG_DRM_I915_GVT_KVMGT로 빌드돼야 한다
grubby --update-kernel=ALL --args="i915.enable_gvt=1" && echo kvmgt > /etc/modules-load.d/kvmgt.conf && reboot
```

- **보안.** 같은 GPU의 VF는 하드웨어가 메모리를 떼어 주지만(xe는 VF마다 따로인 LMTT) 캐시·메모리 대역·엔진을 시간으로 나눈다 — 서로 믿지 못하는 테넌트는
  풀의 `allowed_folders`로 GPU 묶음을 나누거나 passthrough를 쓴다(계획 99 곁채널과 같은 부류). AMD는 VM 사이 공유 레지스터 공지(AMD-SB-6027)를 고친
  GIM 8.2.0.K 이상을 쓴다. VF를 다시 쓸 때 VF 메모리를 지우는 일은 드라이버·펌웨어의 리셋(vfio FLR)에 맡긴다. 관리자는 풀 `vgpu_types`로 허용 수를 좁혀
  사용자가 GPU를 1개짜리 형식으로 통째 잡지 못하게 할 수 있다.

## 한계

- **AMD·Intel vGPU(계획 126)도 실기로 확인하지 않았다** — 가짜 sysfs(Flex 170 xe·MI300X GIM·GVT-g 내장 GPU)와 시험뿐이다. VF 지표는 VM마다 나누지 않고,
  VF 수·시간 조각·스케줄 정책(AMD `sch_policy`·amd-smi, Intel `sriov_admin`)은 바꾸지 않으며, GPU 하나에 VF 수 하나(섞인 크기 없음), GVT-g는 화면
  (`display=on`)이 없다.
- **진짜 GPU·NPU 하드웨어로 확인하지 않았다**([모델별 호환](#모델별-호환)의 "실기 필요"). sysfs·NVML 모양은 NVIDIA·AMD 문서와 가짜 sysfs 트리 일곱(A100 MIG·L40S 벤더 VFIO·T4 mdev·MI210 VF·Flex VF·공유 그룹·IOMMU
  꺼짐)과 계획 95의 모델별 트리 다섯(HGX H100·HGX B300·H200 NVL·NPU 노드·NPU hwmon)으로만 시험했다. vfio 길은 흉내 IOMMU 위 QEMU `edu` 장치로 시험한다(`vfio-it`). 실기에서 모양이 다르면 고쳐야 한다 — 문제가 보이면 `node gpu check`와
  `GET /nodes/{key}`의 `status.gpus`를 함께 알려 달라.
- **GPU VM 라이브 마이그레이션이 없다**(vGPU 라이브 마이그레이션도 막음). 비우기·DPM은 정책, 손으로는 `vm move --cold`. 콜드 마이그레이션은 공유 풀 디스크만 — 노드 로컬
  디스크 GPU VM은 먼저 디스크를 공유 풀로 옮긴다.
- **MIG는 정적 배치만**(청구마다 인스턴스를 만들고 지우는 동적 MIG 없음). MIG 풀 청구가 맨 MIG 프로필(`3g.40gb`)이면 그 프로필 위의
  MIG 바탕 vGPU 형식(풀 `vgpu_types` 안, 이름 순 첫째)을 노드가 고른다 — 노드가 그런 형식을 알리지 않으면 그 GPU에는 자리가 없다. MIG-backed vGPU를 어느 GPU 인스턴스에 둘지는 드라이버에 맡긴다. NVML이 없으면 MIG를
  읽지도 맞추지도 않는다(`nvidia-smi mig -lgi`로 대신 읽기는 없음 — 점검의 NVML 줄도 그렇게 알린다).
- **섞인 크기 vGPU가 없다** — GPU 하나에는 한 형식만(NVIDIA 시분할 규칙, AMD·Intel은 VF 수 하나), 형식이 정해진 GPU에 다른 형식은 빈 GPU로 간다. VM당 여러 vGPU의 `multi-vGPU` 판정도 없다.
- **GPU 핫플러그 없음**(실행 중 바꿈은 다음 켤 때).
- **지표**: passthrough GPU는 게스트 에이전트를 켠 VM만, Intel 사용률(PMU)·VM 전력 몫의 GPU 몫·팬·PCIe·스로틀·MIG 인스턴스별 메모리·GPM 없음. Xid 수는 노드 프로세스를
  다시 시작하면 0부터. 노드 모델 이름은 NVML 이름, 없으면 [알려진 모델 표](#모델별-호환)의 이름(표에 없으면 비어 `10de:20b5`로 보임 — pci.ids
  파일을 읽지는 않음). vGPU 관리자는 형식 목록으로만 판정한다.
  라이선스(NLS) 상태는 보지 않는다.
- **화면 빈틈**: 웹에는 용량 계획 화면의 풀 남은
  프로필(GPU 화면의 쓰임 막대로 본다)이 없고, VM GPU 탭의 고치기는 청구가 하나일 때만이다. GPU 탭·노드 그룹 탭은 GPU가 없는 클러스터에도 보인다(열면 빈 상태).
- 노드 그룹 `auto_gpu.pool`이 같은 선언 계획의 새 풀을 가리키면 400(풀을 먼저). 할당량 `gpus`는 API 요청 때만 센다(같은 VM 잠금 아래 차례로).
- 웹 e2e 시험이 없다(시험 데몬에 가짜 GPU 노드를 만들 길이 없음 — vitest와 API 시험으로 덮음).
