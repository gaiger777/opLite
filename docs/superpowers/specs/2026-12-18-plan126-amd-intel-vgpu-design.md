# 계획 126 설계 — AMD·Intel 시분할 vGPU(MxGPU·SR-IOV)

계획 94의 GPU 풀은 `passthrough`·`vgpu`·`mig` 세 방식이고, `vgpu`(시분할)는 NVIDIA(mdev·벤더 VFIO VF)만 됐다. AMD·Intel은 passthrough 풀
`select.vf: true` + 노드 설정 `--vfs`로 VF를 통째로 주는 것뿐이라 프로필·풀 자리·할당량 단위가 없었다. 이 계획은 **AMD MxGPU와 Intel SR-IOV GPU를
`vgpu` 풀의 일등 시민**으로 만든다: VM은 NVIDIA와 똑같이 `--gpu POOL:PROFILE`로 청하고, VM 만들기 GPU 칸이 남은 자리와 함께 프로필을 보이며,
배치·켜기 검사·할당량·계량·HA·꺼서 옮기기·시뮬레이션이 NVIDIA vGPU와 같은 함수로 돈다. Intel GVT-g(내장 GPU mdev)는 있는 mdev 길로 싸게 받되
**옛 길(legacy)**로 둔다.

## 1. 확인한 사실과 출처

실기는 없다. 아래는 공식 문서·원본 코드로 확인했고, 확인 못 한 것은 "모름"으로 남겼다.

| 항목 | 사실 | 출처 |
|---|---|---|
| AMD MxGPU 지원 GPU | MI210·MI300X·MI325X·MI350X·MI355X·MI350P·Radeon PRO V710(MI300A·V620은 목록에 없음) | [AMD Instinct virtualization 문서](https://instinct.docs.amd.com/projects/virt-drv/en/latest/) |
| AMD PF·VF PCI id | PF MI210 `740f`·V710 `7460`·MI300X `74a1`·MI308X `74a2`·MI325X `74a5`·MI350X `75a0`·MI355X `75a3`·MI350P `75a8`, VF V710 `7461`·MI300X `74b5`·MI350X `75b0`·MI355X `75b3` | [MxGPU-Virtualization `amdgv_marketing_name.c`](https://github.com/amd/MxGPU-Virtualization/blob/main/src/libgv/core/amdgv_marketing_name.c) |
| AMD VF 수 | GIM 모듈 인자 `vf_num=N0,N1,…`(GPU마다, 1~31). GIM이 `pci_enable_sriov()`를 스스로 부르고 `sriov_configure`가 없어 **`sriov_numvfs`로 바꾸지 못한다**. MI210 1개, MI300X 1(SPX)·8(CPX), MI350X/355X 1·2·8, V710 1~12(시간 분할). 분할 모드는 `amd-smi set --accelerator-partition`(VM이 없을 때) | [`gim_config.c`](https://github.com/amd/MxGPU-Virtualization/blob/main/src/gim/gim_shim/gim_config.c), [GPU partitioning](https://instinct.docs.amd.com/projects/virt-drv/en/latest/userguides/GPU_partitioning.html) |
| AMD PF 드라이버 이름 | PCI 드라이버 `gim`(`gim_driver_name[] = "gim"`), 호스트는 `modprobe.blacklist=amdgpu`, VF는 libvirt `hostdev`(vfio), 게스트는 `amdgpu` | `gim_drv.c`, [Host configuration](https://instinct.docs.amd.com/projects/virt-drv/en/latest/userguides/Host_configuration.html), [VM setup](https://instinct.docs.amd.com/projects/virt-drv/en/latest/userguides/VM_setup.html) |
| AMD 스케줄 | `sch_policy`(V710 기본 1 = HW solid), VF 시간 조각은 amd-smi `gfx_timeslice`(µs) — 쓸 수 있는지 모름. VF framebuffer가 똑같이 나뉘는지 모름(`pf_fb_size` 따위) | `gim_config.c`, `amdsmi.h` |
| Intel xe SR-IOV PF | `has_sriov`: TGL·ADL·ATS-M(Flex — `xe.force_probe` 필요)·BMG·PTL·NVL. 모듈 인자 `xe.max_vfs`(지금 기본 "제한 없음", 0이면 끔 — 드라이버가 `pci_sriov_set_totalvfs`로 `sriov_totalvfs`를 줄임). VF는 `sriov_numvfs`로 켬(`xe_pci_sriov_configure` — PF 모드가 아니면 `-ENODEV`, 켠 채 다른 수면 `-EBUSY` → 0을 먼저) | [`xe_pci.c`](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/xe/xe_pci.c), `xe_pci_sriov.c`, `xe_sriov_pf.c` |
| Intel xe 자동 배정 | "auto" 모드에서 VF를 켜면 VF마다 GGTT·VRAM·문맥·doorbell을 똑같이 나누고 시간 조각 16 ms·선점 16000 µs를 준다(`XE_FAIR_EXEC_QUANTUM_MS`). 값을 하나라도 바꾸면 "custom" 모드가 되고 VF가 꺼졌을 때만 auto로 돌아간다 | [`xe_sriov_pf_provision.c`](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/xe/xe_sriov_pf_provision.c), `xe_gt_sriov_pf_config.c` |
| Intel xe sysfs(6.19부터) | `/sys/bus/pci/devices/<pf>/sriov_admin/{pf,vfN}/profile/{exec_quantum_ms,preempt_timeout_us,sched_priority}`, `.bulk_profile/*`(쓰기만), 7.0부터 `vram_quota`. 0 = 제한 없음 | [ABI sysfs-driver-intel-xe-sriov](https://kernel.org/doc/Documentation/ABI/testing/sysfs-driver-intel-xe-sriov) |
| Intel i915 SR-IOV | 위 커널 i915에는 PF SR-IOV가 없다. Intel i915 backports(Flex·Max): `i915.max_vfs`(기본 0), `/sys/class/drm/card*/prelim_iov/{pf,vfN}/gt[0,1]/{exec_quantum_ms,preempt_timeout_us,lmem_quota,…}`, `auto_provisioning` 기본 켬 | [intel-gpu-i915-backports](https://github.com/intel-gpu/intel-gpu-i915-backports) `i915_params.c`·`intel_iov_sysfs.c` |
| Intel PCI id | ATS-M `56c0`(Flex 170)·`56c1`(Flex 140)·`56c2`(Flex 170V), PVC `0bd5`·`0bd6`(Max 1550)·`0bda`(Max 1100), BMG `e211`(Arc Pro B60)·`e212`(B50)·`e222`(B65)·`e223`(B70) | [`include/drm/intel/pciids.h`](https://github.com/torvalds/linux/blob/master/include/drm/intel/pciids.h), pci.ids |
| Intel GVT-g | 위 커널에 남아 있음. Broadwell·Skylake·Kaby Lake·Broxton·Coffee Lake·Comet Lake만(`is_supported_device`), `i915.enable_gvt=1` + 모듈 `kvmgt`, GuC 제출과 함께 못 씀. 형식 `i915-GVTg_V5_{1,2,4,8}`(gen8은 `V4_*`) — 끝 수가 GPU당 수, `name` 파일이 없고 `description`에 `low_gm_size`·`high_gm_size` | [`intel_gvt.c`](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/i915/intel_gvt.c), `gvt/vgpu.c`, `gvt/kvmgt.c`, `drivers/vfio/mdev/mdev_sysfs.c` |
| VF 격리 | xe: VF의 VRAM 접근은 VF마다 뿌리가 따로인 LMTT(Local Memory Translation Table)를 거친다. AMD: SR-IOV의 메모리 공간·인터럽트·DMA 분리(문서는 일반론), GIM `guard`(기본 1)가 잘못하는 VF를 막음 | `xe_lmtt.c`, AMD 문서 |
| 알려진 보안 공지(검색 조각 — 본문 미확인) | AMD-SB-6027(CVE-2026-0427 VM 사이 공유 레지스터 — GIM 8.2.0.K에서 고침, CVE-2024-36332 VF MMIO 격리), AMD-SB-6005(악성 VF가 전원 관리 펌웨어를 멈춤 — DoS) | [AMD-SB-6027](https://www.amd.com/en/resources/product-security/bulletin/amd-sb-6027.html), [AMD-SB-6005](https://www.amd.com/en/resources/product-security/bulletin/amd-sb-6005.html) |

## 2. 모양: "몫" 형식

NVIDIA 시분할 규칙(GPU 하나에 형식 하나, 첫 vGPU가 정함, 자리 = 그 형식의 `max_instances`)에 그대로 맞춘다. 그래서 자리 셈 `gpu_fits`·풀 상태·
할당량·계량·HA·꺼서 옮기기·시뮬레이션·웹 VM 만들기 칸은 **고치지 않는다**.

- **형식 하나 = "이 GPU를 VF N개로"**: 이름 `<모델 앞말>-<N>`(`FLEX170-4`, `MI300X-8`, 모르는 모델은 `INTEL-E20B-4`), id `sriov-<N>`, framebuffer
  = 장치 메모리 ÷ N(메모리는 노드가 읽은 값, 없으면 모델 표 — 모르면 0), `max_instances` = N, 새 칸 `VgpuType.vfs = N`(NVIDIA 형식은 없음 → 바이트 그대로).
- **노드가 내는 형식**: PF(VF 아님, GPU)이고
  - AMD + 드라이버 `gim` → **지금 켜진 VF 수 하나**(GIM이 정함 — 노드가 바꾸지 못함);
  - Intel + 드라이버 `xe` → 1·2·4·8… ≤ `sriov_totalvfs`(드라이버가 허용한 수), 지금 켜진 수가 그 밖이면 더함;
  - Intel + 드라이버 `i915` + `drm/card*/prelim_iov`(또는 `iov`)가 있음(backports) → xe와 같음.
  - 그 밖(amdgpu에 묶인 AMD, 위 커널 i915, `xe.max_vfs=0`)은 형식이 없고 준비 점검이 까닭·고칠 명령을 보인다.
- **지금 형식**(`current_vgpu_type`): VM이 그 PF의 VF를 쓰면 켜진 VF 수의 형식, 아니면 없음(빈 GPU — 다음 vGPU가 형식을 정함). 노드 GPU 루프가
  `in_use_by`를 채운 뒤 정한다.
- **VF 시간 조각**(`GpuDevice.vf_schedule`, Intel만): 첫 VF의 `exec_quantum_ms`·`preempt_timeout_us`(xe `sriov_admin/vf1/profile`, i915
  `prelim_iov/vf1/gt[0]`). 0(제한 없음)이면 점검이 경고한다(§5).

## 3. VM 켜기(노드 할당기)

`gpu_fits`가 고른 장치가 몫 형식이면(`VgpuType.vfs`), 노드 GPU 잠금 안에서:

1. `sriov_numvfs`가 N이 아니면 — 그 PF의 VF를 쓰는 할당(vGPU VF·passthrough VF)이 없을 때만(자리 셈이 이미 다른 형식이 있는 GPU를 고르지 않지만 sysfs로
   한 번 더 봄) — `sriov_drivers_autoprobe`에 0(새 VF를 호스트 xe·amdgpu가 잡지 않게), `sriov_numvfs` 0 → N. 드라이버가 자동 배정한다. **AMD GIM이면 바꾸지
   않고** "AMD GIM set M VFs …; this profile needs N"로 켜지 않는다.
2. `virtfn0..N-1` 가운데 안 쓰는 VF 하나 — IOMMU 그룹이 있어야 하고, `vfio-pci`(또는 그 변형 `amd-vfio-pci`)가 아니면 `driver_override` → `unbind` →
   `drivers_probe`로 묶는다.
3. 할당 `vgpu{type_id: "sriov-N", vf}`, QEMU에는 VF를 PCI 장치로(NVIDIA 벤더 VFIO VF와 같은 길 — QEMU 인자 모양 그대로).

끄기·실패 되돌림은 쓸 것이 없다(VF는 vfio-pci에 남고 VF 수도 그대로 — 다음 VM이 바로 씀). VF 수는 GPU가 빌 때 다음 형식이 바꾼다.

Intel GVT-g는 mdev 길 그대로다(형식 id `i915-GVTg_V5_4`, `create`에 UUID). 찾기가 `name` 파일이 없는 GVT 형식을 이름 `GVTg_V5_4`·자리 4·framebuffer
`low_gm_size + high_gm_size`로 읽는다. 할당기는 장치가 NVIDIA일 때만 벤더 VFIO 길을 쓴다(GVT-g iGPU와 NVIDIA 벤더 VFIO GPU가 한 노드에 있어도 맞게).

## 4. 노드·풀·점검

- **VF 주인**(`pool::owner_on`): PF를 vgpu 풀이 가지면 그 VF는 어느 풀에도 들지 않는다 — `select.vf` passthrough 풀이 같은 VF를 따로 주지 못하게(NVIDIA
  벤더 VFIO VF에도 같은 규칙 — 앞 판에서 NVIDIA vgpu 풀 PF의 VF를 `select.vf` 풀이 함께 잡던 설정은 그 VF를 잃는다). 자리 셈·노드 루프·점검·풀 상태·`GET /gpus`·미리 보기가 이 함수를 쓴다.
- **노드 설정 `--vfs`**: vgpu 풀이 가진 AMD·Intel PF와 GIM PF에는 쓰지 않는다. 점검이 `<주소> vfs` 줄에 알린다(풀 → warn + `node gpu set … --no-vfs`,
  GIM → fail "GIM sets the VF count").
- **풀 상태 `ready`**(vgpu): NVIDIA 장치는 vGPU 관리자, AMD·Intel 장치는 몫 형식을 냄. 노드 목록 칩의 "vGPU"도 몫 형식이 있으면 붙는다.
- **준비 점검 장치 줄**(vgpu 풀의 AMD·Intel GPU):

| 상황 | 상태 | 글·고칠 명령 |
|---|---|---|
| 몫 형식 있음 | ok | `vgpu gpu pool P, Intel SR-IOV (xe), 4 of 31 VFs enabled, profiles FLEX170-1, …` (AMD는 `AMD MxGPU (gim, VF count set by GIM)`) |
| GVT-g 형식 있음 | ok | `vgpu gpu pool P, Intel GVT-g (legacy), N vGPU types` |
| AMD가 amdgpu 따위 | fail | GIM 필요 — `grubby … modprobe.blacklist=amdgpu && reboot` + GIM 설치 |
| GIM인데 VF 0 | fail | `vf_num`·amd-smi 분할 |
| xe인데 `sriov_totalvfs` 0 | fail | `grubby … xe.max_vfs=16 && reboot`(또는 PF 모드 없는 GPU·커널) |
| 위 커널 i915 + SR-IOV 장치 | fail | xe로: `grubby … modprobe.blacklist=i915 xe.force_probe=<id> && reboot`(또는 i915 backports `i915.max_vfs`) |
| i915 내장 GPU, 형식 없음 | fail | GVT-g: `grubby … i915.enable_gvt=1 && echo kvmgt > /etc/modules-load.d/kvmgt.conf && reboot` |
| VF 시간 조각 0 | warn `<주소> time slice` | 고칠 명령 없음(§5) |

  MIG 풀의 AMD·Intel·NPU 장치와 vgpu 풀의 NPU는 그대로 fail("only NVIDIA GPUs offer …").
- **CLI**: `gpu pool create NAME --mode vgpu --vendor 8086 [--device 56c0] [--vgpu-type FLEX170-4,FLEX170-8]` — 새 옵션은 없다(`--vendor 1002`도 같음).
- **웹**: 풀 만들기 서랍의 방식 설명에 AMD·Intel, vgpu + AMD·Intel 모델이면 형식 뜻 한 줄(Intel: VF 수를 노드가 맞춤, AMD: GIM이 정함), 형식은 수 순.
  VM 만들기 GPU 칸·VM GPU 탭·노드 GPU 탭(vGPU 형식 자리·framebuffer)은 그대로 보인다.

## 5. 보안

- **VF 사이 격리**는 하드웨어·호스트 드라이버 몫이다(xe LMTT·GuC, AMD GIM·SR-IOV). 우리는 VF를 통째로 vfio-pci에 넘기고 PF·호스트 드라이버는 VM에 주지
  않는다. 같은 GPU의 VF는 **같은 물리 GPU의 캐시·메모리 대역·엔진을 시간으로 나눈다** — 계획 99(곁채널)의 "물리 자원을 나누는 VM은 서로를 엿볼 수
  있다"와 같은 부류다. 그래서 VM을 서로 믿지 못하는 테넌트로 나눌 때는 풀의 `allowed_folders`로 테넌트마다 풀(= GPU 묶음)을 나누거나 passthrough를
  쓰라고 안내한다(문서). AMD 공지 AMD-SB-6027(VF 사이 공유 레지스터)은 GIM 8.2.0.K 이상을 요구한다(문서 한계에 적음).
- **시간 독점(DoS)**: xe는 자동 배정 때 16 ms를 주지만 커널·backports 판에 따라 0(제한 없음)일 수 있다 — 점검이 경고한다. 우리가 값을 쓰지 않는 까닭:
  xe에서 값을 바꾸면 "custom" 모드가 되어 다음 VF 수 바꾸기 때 자동 배정이 꺼진다(메모리 없는 VF) — 실기 없이 쓰면 더 위험하다.
- **VF 재사용**: 끈 VM의 VF는 다음 VM이 받는다. vfio-pci가 장치를 열고 닫을 때 FLR(함수 리셋)을 하고, VF 수를 바꾸면 VF가 지워졌다 다시 생긴다(드라이버가
  새로 배정). 호스트가 VF 메모리를 따로 지우지는 않는다 — 드라이버·펌웨어의 리셋에 맡긴다(한계).
- **호스트 드라이버가 VF를 잡지 않게**: VF 수를 바꾸기 전에 `sriov_drivers_autoprobe = 0`(새 VF가 호스트 xe·amdgpu에 묶여 호스트 커널이 VF를 만지지
  않게). 그래도 묶여 있으면 vfio-pci로 옮긴다. `sriov_drivers_autoprobe`는 0으로 남는다 — 풀을 지운 뒤 노드 설정 `--vfs`로 켠 VF도 호스트 드라이버에
  묶이지 않는다(필요하면 사람이 1을 쓴다).
- **누가 VF 배치를 바꾸나**: 풀(어느 GPU·허용 형식 `vgpu_types`)은 루트 `cluster.admin`, 청구는 VM 폴더 `gpu.use` + 풀 `allowed_folders`. VF 수 바꾸기는
  **GPU가 빌 때만**, 노드 할당기가 노드 GPU 잠금 안에서 한다(바꾼 sysfs 줄은 노드 로그 `gpu sysfs write`). 관리자는 `vgpu_types`로 허용 수를 좁혀
  사용자가 GPU를 1개짜리로 통째 잡지 못하게 할 수 있다.
- **안전한 기본값**: 노드는 커널 인자·모듈 설정을 바꾸지 않는다(점검이 명령만 보임). IOMMU 그룹이 없거나 (노드가 알린) 그룹을 다른 장치와 나누는 VF는
  주지 않는다(그 밖의 그룹 문제는 vfio·QEMU가 거절 — 닫힌 쪽으로 실패). 노드 설정이 뺀(`exclude`) VF는 주지도, VF 수를 바꿔 없애지도 않는다. vgpu 풀이 가진 PF의 VF는 다른
  풀이 못 가진다. AMD는 GIM이 정한 VF 수만 쓴다. NPU·MIG 길은 그대로 막는다.

## 6. 호환·데이터 형식

새 칸 `VgpuType.vfs`·`GpuDevice.vf_schedule`은 없으면 쓰지 않는다 — NVIDIA·GPU 없는 노드의 상태 바이트는 그대로, 고정물 7개 중 바뀐 것은 Flex 이름뿐
(`model`이 모델 표에서 `Intel Data Center GPU Flex 170`). 앞 판 노드는 모르는 칸을 버리고(`deny_unknown_fields` 없음), AMD·Intel 몫 형식을 알리지
않으므로 섞인 판에서 그 노드에는 자리가 없을 뿐이다(자리 셈은 노드가 알린 형식만 봄) → 새 기능 상수 없이 같은 데이터 번호.

## 7. 한계

- 실기 확인 없음 — 가짜 sysfs(Flex 170 xe·MI300X GIM·GVT-g iGPU)와 시험으로만. AMD VF framebuffer가 똑같이 나뉘는지, xe VF 시간 조각 기본값이 어느
  커널부터 16 ms인지, MI210·MI325X VF id는 모름.
- AMD VF 수·분할 모드(amd-smi)와 AMD·Intel 시간 조각·스케줄 정책은 우리가 바꾸지 않는다.
- 섞인 형식 없음(GPU 하나에 VF 수 하나). Intel VF 메모리를 형식마다 다르게(`vram_quota`) 나누지 않는다.
- GVT-g는 옛 길: 화면(`display=on`)·GVT 형식 섞기 없음, RHEL 계열 커널은 GVT-g를 빌드하지 않을 수 있다.
- AMD·Intel VF 지표는 VM마다 나누지 않는다(호스트 sysfs 지표는 PF 하나 — GIM PF에는 `gpu_busy_percent`도 없음).
- 라이브 마이그레이션 없음(xe VF 마이그레이션 `vfio/xe`는 아직 위 커널 밖).
