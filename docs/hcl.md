# 하드웨어 호환 목록(HCL)

Orbivisor를 어떤 하드웨어에서 확인했고, 무엇을 기대하며, 무엇을 아직 보지 않았는지 적는다(계획 114). 하드웨어를 **읽고 알리는**
기능(PSU·팬·온도·SMART·BMC)은 [하드웨어 감시](guide/hardware.md), 판·지원 기간은 [지원·릴리스 정책](support-policy.md)에 있다.

**세 단계로 적는다.**

| 표시 | 뜻 |
|---|---|
| **시험함** | 실험실이나 CI에서 실제로 돌려 확인했다(어디서인지 함께 적는다) |
| **기대함** | 같은 커널·QEMU 기능을 쓰고 가짜 장치·표준 문서로 시험했으나 그 하드웨어로는 돌려 보지 않았다 |
| **미시험** | 코드는 있거나 표준상 될 것 같지만 확인한 것이 없다 — 도입 전 직접 확인이 필요하다 |

**지금까지 실제 서버 하드웨어로 확인한 것은 없다.** 확인한 환경은 셋이다:

| 환경 | 무엇 | 가속 |
|---|---|---|
| 실험실 svc01·svc02 | Rocky Linux 10 aarch64 VM 둘(Mac 위 UTM, 브리지 망), QEMU를 소스로 빌드해 `/opt/qemu` | TCG(소프트웨어 — 중첩 가상화 없음) |
| GitHub Actions `ubuntu-24.04` | x86_64 VM 러너(4 vCPU, 16 GB), Ubuntu 24.04 꾸러미 QEMU | KVM(클라우드 VM 안의 중첩 KVM) |
| 개발 Mac | Apple Silicon macOS | HVF(개발용) |

실제 x86 서버(BMC 포함)는 들어오는 대로 이 표를 채운다 — [실기로 채울 것](#실기로-채울-것).

## 최소·권장 사양

| 항목 | 최소(확인한 값) | 운영 권장 |
|---|---|---|
| CPU | x86_64 2코어(ISO 설치 시험 VM) | 하드웨어 가상화(Intel VT-x·AMD-V), 소켓당 8코어 이상 |
| 메모리 | 4 GB(ISO 설치 시험 VM) | 호스트 몫 4 GB 이상 + VM 몫(오버커밋률은 노드마다 정한다) |
| 디스크 | 20 GB(ISO 설치 시험 VM, LVM 전체 디스크) | 시스템 디스크는 RAID1(하드웨어 RAID·BMC가 보는 컨트롤러) + VM 디스크는 따로 |
| NIC | 1개(설치가 기본 경로 NIC를 `vmbr0` 브리지로 옮긴다) | 관리·클러스터·VM·스토리지를 나눈 2개 이상, 클러스터 링크 2개([다중 링크](guide/cluster.md)) |
| 노드 수 | 1(단일 노드 클러스터) | HA는 투표 노드 3, 또는 2 + [위트니스](guide/ha.md) |
| 시계 | — | NTP(chrony 등). 리스·선출은 단조 시계라 버티지만 인증서·감사 기록·백업 시각은 벽시계를 쓴다 |

**숫자 근거.** 2 vCPU·4 GB·20 GB는 CI ISO 무인 설치(`iso.yml`)가 설치하고 첫 부팅에 클러스터를 만든 VM의 크기다 — 그 위에 VM을
얼마나 올릴 수 있는지는 재지 않았다. 대규모 숫자(노드 수백, VM 수천)는 가짜 하이퍼바이저로 잰 제어부 규모이고
([규모](scale.md)), 하드웨어 사양 근거가 아니다.

## CPU와 가속

| 항목 | 상태 | 근거·비고 |
|---|---|---|
| x86_64 + KVM | **시험함**(CI 중첩 KVM) | CI `linux-kvm`: VM 켜기·브리지·라이브 이동·vTPM·HA·DPM 시험. 실제 서버는 미시험 |
| x86_64 Intel VT-x / AMD-V 실서버 | **기대함** | 커널 KVM 그대로 — 실기 확인 전 |
| aarch64 + TCG | **시험함**(실험실) | 실험실 svc01·svc02의 모든 기능 확인이 이것 |
| aarch64 + KVM(Ampere·Graviton 등) | **미시험** | KVM aarch64는 CPU 모델이 `host`·`max`뿐이다([클러스터 CPU 기준](guide/cluster.md)) |
| macOS + HVF | 개발용 | 라이브 마이그레이션 받기 없음 |
| 게스트 CPU 모델(x86-64-v2~v4, 명명 모델, 플래그 숨기기) | **기대함** | QEMU 응답으로 카탈로그를 만든다. 실제 CPU 세대가 섞인 클러스터의 기준 고르기는 미시험 |
| NUMA·vCPU 고정·hugepages(2M·1G) | **기대함** | CI 1-NUMA 러너와 가짜 sysfs로 시험. 2소켓 실서버 미시험 |
| AMD SEV-SNP / Intel TDX(기밀 VM) | **미시험** | 명령줄·측정값을 골든으로만 시험([기밀 VM](guide/security.md#기밀-vmsev-snptdx)) |
| RAPL(전력) | **미시험** | 가짜 sysfs만 — VM·ARM에는 대개 없다 |

## 펌웨어·신뢰

| 항목 | 상태 | 근거·비고 |
|---|---|---|
| UEFI 설치(ISO) | **시험함**(CI) | OVMF로 무인 설치 → 디스크 부팅 → 클러스터 만들기 |
| BIOS(레거시) 설치(ISO) | **시험함**(CI) | SeaBIOS로 같은 시험 |
| 설치하며 클러스터 만들기·합류(ISO, 두 노드) | **시험함**(실험실 TCG) | 응답 파일로 첫 노드, 합류 URL을 화면에 쳐서 둘째 노드 → 둘 다 online(계획 155). KVM·실서버는 미시험 |
| 설치기 Secure Boot(shim → GRUB → 커널) | **시험함**(CI) | Microsoft 키 OVMF로 설치기 커널까지. 설치한 시스템의 Secure Boot 부팅은 미시험 |
| 게스트 vTPM·Secure Boot | **시험함**(CI) | swtpm·OVMF Secure Boot VM |
| 호스트 TPM 2.0(원격 증명) | **기대함** | 실험실은 swtpm을 노드 TPM으로 붙여 확인([호스트 신뢰](guide/security.md#호스트-신뢰tpm-원격-증명)). 실제 dTPM·fTPM 미시험 |
| IMA 측정·평가 | **기대함** | 실험실 커널에서 측정 목록 읽기. 서명 체인 평가는 미시험 |

## 스토리지

| 백엔드 | 상태 | 근거·비고 |
|---|---|---|
| 디렉터리(로컬 파일) | **시험함**(CI·실험실) | |
| NFS | **시험함**(CI) | CI는 한 호스트의 NFS 서버. 상용 NAS(NetApp·Synology 등) 미시험 |
| LVM-thin | **시험함**(CI) | 루프 장치 |
| ZFS | **시험함**(CI) | 파일 위 풀. 실제 디스크 풀·특수 vdev 미시험 |
| Ceph RBD(자동 구성 포함) | **시험함**(CI 단일 노드) | 여러 노드 OSD는 미시험. RHEL 계열 노드의 자동 구성은 지원하지 않는다 |
| 공유 LVM(iSCSI + lvmlockd·sanlock) | **시험함**(CI·실험실) | Linux iSCSI 대상. 상용 SAN(FC·iSCSI 어레이) 미시험 |
| NVMe·SAS·SATA 로컬 디스크 | **기대함** | 커널 블록 장치 그대로. SMART 읽기는 가짜 `smartctl`로 시험 |
| 하드웨어 RAID 컨트롤러 | **기대함** | 볼륨은 블록 장치로 쓴다. 상태는 `smartctl -d megaraid,N`·BMC Redfish 저장 장치로 읽는다. `storcli`·`ssacli`는 쓰지 않는다 |
| 소프트웨어 RAID(mdraid) | **기대함** | 상태 읽기는 가짜 `/proc/mdstat`로 시험. ISO는 mdraid 루트를 만들지 않는다 |
| S3 호환 백업 저장소 | **시험함**(CI SeaweedFS) | AWS·상용 객체 저장소의 객체 잠금은 미시험 |
| KMIP 키 서버 | **시험함**(실험실 PyKMIP) | 상용 HSM·KMS 미시험. 서버 인증서는 ECDSA여야 한다([디스크 암호화](guide/encryption.md)) |

## 네트워크

| 항목 | 상태 | 근거·비고 |
|---|---|---|
| virtio·e1000 등 VM NIC | **시험함**(CI·실험실) | |
| 호스트 NIC(Intel·Broadcom·Mellanox 등) | **기대함** | 커널 드라이버로 보이는 이더넷이면 브리지·VLAN에 쓴다. 모델별 확인 없음 |
| 브리지·VLAN-aware 브리지 | **시험함**(CI·실험실) | |
| 본딩(LACP 등) | **기대함** | 본딩 상태 읽기·경보는 시험함. 본딩 만들기는 운영자가 `/etc/network/interfaces`로 |
| VXLAN 오버레이 | **시험함**(CI) | |
| SDN(OVN) | **시험함**(CI 다중 노드·실험실) | |
| 점보 프레임(MTU 9000) | **미시험** | |
| SR-IOV NIC VF를 VM에 | 없음 | GPU VF만 다룬다([GPU](guide/gpu.md)) |
| RDMA·DPDK·스마트 NIC 오프로드 | 없음 | |
| Wake-on-LAN | **미시험** | 가짜 수신기로만 — 실험실 VM은 WoL이 없다 |

## BMC·펜싱·전원

| 항목 | 상태 | 근거·비고 |
|---|---|---|
| IPMI over LAN(`ipmitool lanplus`) — 펜싱·센서 | **기대함** | 가짜 `ipmitool` 출력으로 시험. 실제 BMC 미시험 |
| Redfish — 펜싱·센서·전력 | **기대함** | DMTF 스키마(옛 `Power`/`Thermal`, 새 `PowerSubsystem`/`ThermalSubsystem`)를 흉내 낸 가짜 서버로 시험 |
| Dell iDRAC / HPE iLO / Lenovo XCC / Supermicro | **미시험** | 경로 차이·센서 이름·이벤트 글·시간당 요청 180개를 견디는지 실기 확인이 남았다 |
| 명령 펜싱(`command`) | **시험함**(CI) | 표시 파일을 남기는 명령으로 HA 시험 |
| watchdog(`/dev/watchdog`, wdmd) | **시험함**(실험실 VM의 watchdog 장치) | 서버 보드의 하드웨어 watchdog(iTCO·BMC) 미시험 |
| 스마트 PDU — SNMPv3(APC·Raritan·Eaton·Vertiv 프로필) | **기대함** | 실험실 net-snmp에 APC 콘센트 표를 흉내 낸 스크립트로 확인. 실제 PDU 미시험 |
| 스마트 PDU — Redfish | **기대함** | 가짜 Redfish PDU로 시험 |
| 전원 끄기 펜싱을 PDU 콘센트로 | **기대함** | `command` 방법에 PDU 도구를 넣는 꼴([HA](guide/ha.md)) |

## GPU·가속기

모델별 표는 [GPU › 모델별 호환](guide/gpu.md#모델별-호환)에 있다. 요약: NVIDIA A100·H100·H200·B200·B300, AMD Instinct, Intel Flex의
passthrough·MIG·vGPU·SR-IOV VF는 **기대함**(pci.ids·제조사 문서대로 만든 가짜 sysfs·NVML 시험), **실기로 확인한 모델은 없다**.
IOMMU(VT-d·AMD-Vi)가 켜져 있어야 한다.

## 운영체제

| 노드 OS | 상태 | 비고 |
|---|---|---|
| Debian 13(trixie) amd64 — ISO·`.deb` | **시험함**(CI 꾸러미 설치·ISO 설치) | 지원하는 설치 방식([지원 정책](support-policy.md#지원하는-설치-방식)) |
| Ubuntu 24.04 amd64 — 소스 빌드 | **시험함**(CI 러너) | 꾸러미는 없다 |
| Rocky Linux 10 aarch64 — 소스 빌드 | **시험함**(실험실) | firewalld 포트를 먼저 연다. Ceph 자동 구성은 Debian·Ubuntu만 |
| RHEL·AlmaLinux 9·10 | **기대함** | Rocky와 같은 계열 |
| macOS(Apple Silicon) | 개발용 | |

## 실기로 채울 것

실제 x86 서버가 오면 이 차례로 확인하고 위 표의 "기대함·미시험"을 고친다.

1. ISO로 설치(UEFI, Secure Boot 켬) — 응답 파일 설치 포함([시작하기 › 응답 파일](guide/getting-started.md#응답-파일로-묻지-않고-설치)).
2. KVM VM 켜기·라이브 이동(두 노드), 게스트 CPU 기준(세대가 다른 CPU라면).
3. BMC: `orbivisorctl node hardware set … --redfish`·`test`, 펜싱 `fence-test`, HA 실제 전원 끄기 한 번.
4. TPM 2.0 호스트 증명, IMA.
5. 실제 디스크로 ZFS·LVM-thin, NIC 두 개 이상(본딩·다중 링크), 가능하면 SAN·NAS.
6. RAPL·BMC 전력 읽기, WoL 깨우기.
7. GPU가 있으면 passthrough 하나.

결과는 [신뢰성](reliability.md)에 숫자로, 이 표에는 상태와 날짜로 적는다.
