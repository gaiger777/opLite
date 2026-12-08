# 계획 95 설계: 데이터센터 GPU(A100·H100·H200·B300)와 NPU 모델별 호환

> 주인 요청(2026-12-09): "gpu 는 nvidia a100, h100, h200, b300 그리고 npu도 있어 종류별로 다 호환되게 해줘".
> 선행: 계획 94(`2026-12-08-gpu-design.md`) — GPU 풀·passthrough·vGPU·MIG·모니터링. 이 계획은 계획 94의 길을 그대로 쓰고
> 모델마다 달라지는 곳(이름·MIG 프로필·큰 BAR·HGX NVLink 패브릭·NPU)만 채운다.

## 1. 목표와 범위
| 포함 | 제외 |
|---|---|
| 알려진 PCI id 표(이름·MIG 프로필·HGX Blackwell 표시) — NVIDIA A100·A800·H100·H800·H200·GH200·B200·B300, AMD Instinct, NPU | 실기 시험(실험실에 GPU·NPU 없음 — 가짜 sysfs·NVML·QEMU 인자 시험만) |
| 장치 종류 `kind: gpu\|npu`, NPU 제조사(`habana`·`huawei`·`rebellions`·`furiosa`·`tenstorrent`) | NPU 분할(Rebellions 공유 없음, RNGD SR-IOV 8 VF는 계획 94 `select.vf` 길로만) |
| MIG 프로필 꼴 넓히기(`+me.all`·`-me`·`+gfx`), MIG-backed vGPU 이름 `…CME`(`+me`), 모델마다 MIG 배치 검사 | 동적 MIG, MIG 놓을 자리(placement) 계산 |
| 큰 BAR: q35 hole64 + OVMF `X-PciMmio64Mb` + `host-phys-bits=on`, aarch64 `virt` `highmem-mmio-size` | Grace(GH200·GB200) 실기 검증 |
| HGX: NVSwitch 찾기(`1af1`·`22a3`), Blackwell HGX(`2909`·`3182`) 알기, 준비 점검 줄 `nvlink fabric` | Fabric Manager 설치·서비스 VM·파티션 API 호출, NVSwitch·CX7 다리 passthrough |
| NPU 준비 점검(vgpu·mig 풀 거절, NVIDIA 드라이버 줄 안 냄), NPU hwmon 지표(온도·전력) | 제조사 CLI 지표(`hl-smi`·`furiosa-smi`·`rbln-smi`·`npu-smi`) |
| 웹 GPU/NPU 표시·제조사 이름·ko/en, 안내서 모델별 호환 표 | |

## 2. 조사(2026-12-09, 출처 확인한 것만 코드에 넣음)
### 2.1 PCI id — pciutils `pci.ids`(2026-12-08 판, https://raw.githubusercontent.com/pciutils/pciids/master/pci.ids)
| 제조사 | id |
|---|---|
| NVIDIA `10de` | A100: `20b0` SXM4 40GB, `20b1`·`20f1` PCIe 40GB, `20b2` SXM4 80GB, `20b3` SXM 64GB, `20b5` PCIe 80GB; A800: `20bd`·`20f3`·`20f5`·`20f6`; H100: `2330` SXM5 80GB, `2331` PCIe, `2321` H100L 94GB(NVL), `2337` SXM5 64GB, `2338` SXM5 96GB, `2339` SXM5 94GB, `233d` 96GB; H800: `2322`·`2324`·`233a`; H200: `2335` SXM 141GB, `233b` NVL; GH200: `2342`·`2348`; B200: `2901`·`290a`, `2909` HGX B200 168GB; B300: `3182` SXM6 AC; NVSwitch: `1af1` A100, `22a3` H100 |
| AMD `1002` | `740f` MI210, `740c` MI250X/MI250, `7408` MI250X, `74a0` MI300A, `74a1` MI300X, `74a2` MI308X, `74a5` MI325X, `74b5`·`74b9` MI300X·MI325X VF, `75a0` MI350X, `75a3` MI355X |
| Rebellions `1eff` | `1020` CA2, `1110` CA11, `1120` CA12, `1210` CA21, `1220` CA22(ATOM+), `1250` CA25, `2030` CR03, `2130` CR13(REBEL), `2230` CR23 — 짝 VF id(+1)도 있음 |
| FuriosaAI `1ed2` | `0000` Warboy, `0001` RNGD, `0002` RNGD-P, `2222` RNGD-S |
| Habana(Intel Gaudi) `1da3` | `1020` Gaudi2, `1060` Gaudi3, `1063` Gaudi3 Add-In(커널 `drivers/accel/habanalabs`) |
| Tenstorrent `1e52` | `faca` Grayskull, `401e` Wormhole, `b140` Blackhole(`tt-kmd` `enumerate.h`와 같음) |
| Huawei `19e5` | 제조사만 — Ascend NPU id는 pci.ids에 없다(확인 못함) |

### 2.2 PCI 클래스
- NVIDIA 데이터센터 GPU는 0x0302(H100 제품 설명서). AMD MI210·MI250은 0x0380, MI300 이후는 0x1200(pci.ids·amdgpu 드라이버).
- NPU는 0x1200: Rebellions(docs.rbln.ai lspci), FuriosaAI RNGD(`Processing accelerators [1200]: FuriosaAI … [1ed2:0001]`), Gaudi2(`[1200] … [1da3:1020]`),
  Tenstorrent(`tt-kmd` `enumerate.c` — `dev->class = 0x120000`). 계획 94 찾기가 이미 0x1200을 보므로 찾기 길은 그대로다.
- NVSwitch 클래스는 확인하지 못했다 — device id로 안다.

### 2.3 MIG(NVIDIA MIG 사용자 안내서 "Supported MIG Profiles", https://docs.nvidia.com/datacenter/tesla/mig-user-guide/)
| 모델 | 프로필(최대 수) |
|---|---|
| A100 40GB | 1g.5gb(7), 1g.5gb+me(1), 1g.10gb(4), 2g.10gb(3), 3g.20gb(2), 4g.20gb(1), 7g.40gb(1) |
| A100 80GB·H100 80GB | 1g.10gb(7), 1g.10gb+me(1), 1g.20gb(4), 2g.20gb(3), 3g.40gb(2), 4g.40gb(1), 7g.80gb(1) |
| H100 94GB | 1g.12gb(7), +me(1), 1g.24gb(4), 2g.24gb(3), 3g.47gb(2), 4g.47gb(1), 7g.94gb(1) |
| H200 141GB | 1g.18gb(7), +me(1), 1g.35gb(4), 2g.35gb(3), 3g.71gb(2), 4g.71gb(1), 7g.141gb(1) |
| B200 180GB | 1g.23gb(7), +me(1), 1g.45gb(4), 2g.45gb(3), 3g.90gb(2), 4g.90gb(1), 7g.180gb(1) |
| B300 288GB | 1g.34gb(7), +me(1), 1g.67gb(4), 2g.67gb(3), 3g.135gb(2), 4g.135gb(1), 7g.269gb(1) — MIG 됨, 최대 7 |
| RTX PRO 6000 Blackwell | `+gfx`·`+me.all`·`-me` 붙임말, 최대 4(이 계획은 꼴만 받음) |

- MIG-backed vGPU 이름(NVIDIA AI Enterprise vGPU 안내서 "Virtual GPU Types"): `<보드>-<조각>-<GB>C`, 미디어 엔진은 `…CME`. 보드 앞말: A100(PCIe 40) `A100`, HGX 40 `A100X`,
  PCIe 80 `A100D`, HGX 80 `A100DX`, H100 PCIe `H100`, SXM5 80 `H100XM`, SXM5 64 `H100XS`, NVL 94 `H100L`, SXM5 94 `H100XL`, H200 NVL `H200`, H200 SXM `H200X`, HGX B200 `B200X`, HGX B300 `B300X`.
- 표를 다는 PCI id: 메모리가 한 가지로 맞는 것만(`20b0`·`20b1`·`20f1` 40GB, `20b2`·`20b5`·`2330`·`2331` 80GB, `2321`·`2339` 94GB, `2335`·`233b` 141GB, `3182` B300).
  A800·H800·H100 64/96GB·GH200·B200(`2909`는 이름이 168GB라 180GB 표와 맞는지 모름)은 이름만 — 배치 검사를 하지 않는다.

### 2.4 큰 BAR(QEMU·edk2 원본, NVIDIA 문서)
- BAR1: A100 PCIe 80GB 128 GiB, H100 PCIe 128 GiB, H200 NVL 256 GiB(NVIDIA 제품 설명서). SXM·B200·B300의 BAR는 공개 수치가 없다.
  NVIDIA vGPU 안내서 표 "GPUs Requiring 64 GB or More of MMIO Space": B300·B200 HGX 768 GB, H200 512 GB, H100 256 GB, A100 80GB 256 GB, A100 40GB 128 GB(VM에 줄 MMIO).
- QEMU q35: `pci-hole64-size` 기본 32 GiB. 창 끝이 `phys-bits`를 넘으면 QEMU가 "phys-bits too low"로 끝난다(`hw/i386/pc.c`, 7.1부터).
  `host`·`max` CPU는 6.0부터 `host-phys-bits=on`이 기본이나 이름 있는 모델(`EPYC-Genoa`·`x86-64-v3` 따위)은 40비트(1 TiB)다.
- OVMF: 64비트 창 기본 32 GiB(`PcdPciMmio64Size`). `-fw_cfg name=opt/ovmf/X-PciMmio64Mb,string=<MiB>`(상한 16 TiB, edk2-stable202505부터 값이 그대로 쓰임).
  NVIDIA 알려진 문제 200719557이 같은 우회를 권한다. 새 edk2는 phys-bits로 창을 스스로 잡으나(202211부터) 판에 따라 1/8~1/4이라 명시한다.
- aarch64 `virt`: 높은 PCIe 창 기본 512 GiB, `highmem-mmio-size`(QEMU 10.0부터, 2의 거듭제곱 ≥ 512 GiB, 창은 제 크기로 줄 맞춤). 맞지 않는 창은 오류 없이 꺼진다.

### 2.5 HGX와 Fabric Manager(NVIDIA Fabric Manager 사용자 안내서)
- 방식: 전체 passthrough(GPU와 NVSwitch를 한 VM에 — 게스트가 FM을 돌림, 하이퍼바이저가 NVSwitch MMIO 거르기), 공유 NVSwitch(FM이 서비스 VM에서 파티션을 켜고 GPU만 손님 VM에 — "권하는 방식"),
  vGPU(호스트가 패브릭을 다룸). 기본 파티션 HGX H100/H200·B200/B300 1/2/4/8.
- HGX B200·B300: NVSwitch가 PCI 장치로 보이지 않고 CX7 다리 PF가 보인다. 4세대 NVSwitch는 FM 외에 NVLSM이 있어야 한다.

### 2.6 NPU 가상화
- Rebellions: PCI passthrough만, NPU 공유 없음, 게스트 64비트 MMIO CR13 512 GB·CA25 128 GB(docs.rbln.ai). CLI `rbln-smi`.
- FuriosaAI RNGD: SR-IOV 8 VF(developer.furiosa.ai), Warboy passthrough 안내. CLI `furiosa-smi`.
- Gaudi: passthrough만, SR-IOV·MIG 없음(docs.habana.ai). CLI `hl-smi`. 커널 드라이버가 hwmon을 등록.
- AMD Instinct: SR-IOV는 out-of-tree GIM(MxGPU — MI210·MI300X·MI325X·MI350). CLI `amd-smi`.
- Tenstorrent: `tt-kmd`가 hwmon을 등록. 가상화 문서 없음.
- Huawei Ascend: id·클래스·가상화 모두 확인 못함(사이트가 본문을 주지 않음).

### 2.7 확인하지 못한 것(코드에 넣지 않음)
NVSwitch PCI 클래스, Blackwell NVSwitch id(없음이 맞는 듯), SXM·B200·B300 BAR1 크기, A800·H800·H20 MIG 표, Ascend id·클래스, `tt-smi` 이름, Rebellions VF 쓰임, Gaudi3 lspci 클래스(Gaudi2로 미룸),
GIM VF 수.

## 3. 설계
### 3.1 타입(`orbivisor-types/src/gpu/`)
- `GpuVendor`에 `habana`·`huawei`·`rebellions`·`furiosa`·`tenstorrent`를 더함(`#[serde(other)] other`라 앞 판은 `other`로 읽음). `makes_npus()`.
- `AccelKind{gpu, npu}`와 `GpuDevice.kind`(GPU면 쓰지 않음 — 계획 94 바이트 그대로). 판단 `AccelKind::of(vendor, class)`: 0x1200이면서 NVIDIA·AMD·Intel이 아니거나,
  NPU 제조사의 0x03xx 아닌 장치 → NPU. Huawei iBMC VGA(0x0300)는 GPU, MI300X(0x1200)는 GPU.
- `NodeGpus.nvswitches`(주소, 비면 안 씀).
- 새 `models.rs`: `KnownModel{vendor_id, device_id, name, mig: [(프로필, 최대)], nvlink5_hgx}` 표, `known_model`, `is_nvswitch`, `mig_layout_problem`(없는 프로필·최대 수·조각 합 ≤ 7).
- `is_mig_profile`이 `+me.all`·`-me`·`+gfx`도 받음.
- `gpu_check`: ① `nvlink fabric` 줄 — NVSwitch가 있거나 풀이 가진 장치가 HGX Blackwell이면. NVIDIA 장치를 가진 passthrough 풀이 있으면 warn(FM[+NVLSM] — 공유 NVSwitch 또는 전체 passthrough),
  아니면 ok(호스트가 FM을 돌려야 함) ② mig 풀 장치의 `<주소> mig layout` warn(표가 있는 모델만) ③ NVIDIA 아닌 장치를 가진 vgpu·mig 풀은 장치 줄 fail("only NVIDIA GPUs offer …; put this NPU in a passthrough pool")
  ④ NVIDIA 드라이버 줄은 NVIDIA 장치를 가진 vgpu·mig 풀이 있을 때만.

### 3.2 노드(`orbivisor-driver`·`orbivisord`)
- 찾기: device id가 NVSwitch면 `nvswitches`로(장치 줄 아님). 모델 이름은 NVML 이름, 없으면 표 이름. `kind`를 단다.
- `mig_profile_of`: `…CME` → `+me`.
- 지표: NVIDIA가 아닌 모든 장치(AMD·Intel·NPU)를 sysfs·hwmon으로 읽음(NPU는 hwmon 온도·전력만 나옴).

### 3.3 QEMU(`orbivisor-qemu`)
- `big_bar_window` = BAR 합 > 16 GiB면 `2^n ≥ 합 × 2`(계획 94 셈 그대로). q35: `pci-hole64-size`, UEFI면 `-fw_cfg name=opt/ovmf/X-PciMmio64Mb,string=min(창 MiB, 16 TiB)`,
  KVM이면 `-cpu …,host-phys-bits=on`(이미 `phys-bits`가 있으면 그대로).
- 8장 VM 창: A100 80GB·H100 4 TiB, H200 NVL 8 TiB, B300(BAR1 512 GiB로 셈) 16 TiB — 모두 NVIDIA 권장 MMIO 합 이상이고 46비트(64 TiB) 호스트에 RAM과 함께 든다.
- aarch64 `virt`: 필요 창 = GPU마다 BAR 합을 2^n 칸으로 올려 더한 것의 2^n. 512 GiB보다 크면 `-machine virt,highmem-mmio-size=<n>G,…`(QEMU 10.0 이상 필요 — 한두 장은 기본 창에 듦).

### 3.4 웹
- 표·노드 탭·풀 대화상자에 종류 배지(GPU/NPU)와 제조사 이름(ko/en). `isMigProfile`을 서버와 같은 꼴로.
- 제목은 "GPU" 그대로 두고 설명 글에 NPU를 넣음(경로·권한 이름 바꿈 없음).

### 3.5 판·호환
- 저장 자료형: 선택 칸 둘(`kind`·`nvswitches` — 비면 안 씀)과 enum 값 더함(앞 판은 `other`). `data-format.txt`는 같은 번호 1로 새 지문.
- QEMU 인자: 작은 BAR(≤ 16 GiB)와 GPU 없는 VM은 바이트까지 같음. 큰 BAR q35 UEFI VM은 `-fw_cfg`·`host-phys-bits=on`이 더해짐(다시 켤 때부터).

## 4. 시험
- 타입: 표 정렬·꼴, 요청 모델 이름, MIG 배치(모델 여섯 — 맞는 것·다른 세대 프로필·최대 수·조각 합), 점검(HGX H100 NVSwitch·B300·PCIe·MIG 배치·NPU 풀 셋), 직렬화.
- 드라이버: 가짜 sysfs — HGX H100 8장 + NVSwitch 4, HGX B300, H200 NVL+A100(NVML 이름 우선), NPU 노드(일곱 제조사·NIC 빼기), NPU hwmon. MIG-backed 이름 열셋.
- QEMU: 모델별 8장 창·OVMF·virt, 명령줄 `host-phys-bits`(host·이름 있는 모델·TCG·작은 BAR), virt `highmem-mmio-size`.
- 웹: 종류 배지·제조사 이름·MIG 꼴.

## 5. 위험
- 실기가 없다: 표의 이름·id는 pci.ids를 따랐으나 펌웨어·드라이버 판에 따라 다른 id가 나올 수 있다(표에 없으면 이름만 빔 — 동작은 같음).
- `host-phys-bits=on`은 호스트 주소 폭을 그대로 주므로 주소 폭이 다른 노드로의 라이브 마이그레이션을 막을 수 있다 — GPU VM은 계획 94부터 라이브가 없어 상관없음.
- aarch64 큰 창은 QEMU 10.0 이상이어야 한다(낮으면 QEMU가 속성을 모른다며 켜지지 않음 — 오류 글이 VM `last_error`에 보임).
- HGX 패브릭은 안내만 한다. 공유 NVSwitch 파티션 켜기는 서비스 VM의 FM이 해야 한다.

## 6. 주인 물음(답이 없으면 권고안으로 진행 — 2026-12-09 권고안으로 진행)
1. 실기 없음 — 가짜 sysfs·NVML·인자 시험으로(권고) / 실기 확보까지 미룸
2. 확인 못한 id(Ascend 따위) — 코드에서 빼고 클래스 찾기로 덮음(권고) / 검색 조각으로 넣음
3. NPU를 따로 종류·풀로 — 같은 GPU 풀에 `kind`만(권고) / 새 `NpuPool` 종류
4. HGX 패브릭 — 찾기·점검·안내만(권고) / FM 파티션 API까지
5. 큰 BAR 인자 — 자동(BAR 합 > 16 GiB)(권고) / VM 설정 칸
6. NPU 지표 — hwmon만(권고) / 제조사 CLI 붙이기
7. 화면 이름 — "GPU" 유지·NPU 배지(권고) / "가속기"로 바꿈
