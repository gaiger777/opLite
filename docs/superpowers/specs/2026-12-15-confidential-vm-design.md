# 계획 106 설계: 기밀 VM — AMD SEV-SNP·Intel TDX

상태: 설계(2026-12-15). 보안 로드맵 6번(`../plans/2026-12-04-remaining-work.md`).
주인 지침 "추천방식으로 끝까지 진행" — 물음은 권고안으로 정했다(§12).

## 1. 지금과 목표
- 지금: 계획 98·99·103·104·105가 VM끼리, 노드 바깥(디스크·SSH), 노드 부팅을 막는다. 그래도 **노드 root·하이퍼바이저는 게스트
  메모리를 그대로 읽고 바꾼다** — QEMU 프로세스 메모리, `/proc/<pid>/mem`, 메모리 스냅샷·이주 스트림, 코어 덤프. 디스크 암호화(103)의
  키도 QEMU 메모리 안에 있다. 클라우드의 "기밀 컴퓨팅"(Azure·GCP Confidential VM, vSphere의 SEV-ES·TDX VM)에 견줄 것이 없다.
- 목표(VMware vSphere 8 "AMD SEV-SNP·Intel TDX VM" 수준의 첫 판):
  1. **기밀 VM**: VM 스펙 `confidential: sev-snp | tdx` — 게스트 메모리를 CPU가 VM마다 다른 키로 암호화하고 무결성을 지켜(SNP RMP·
     TDX SEPT) 하이퍼바이저가 읽거나 몰래 바꾸지 못한다. QEMU(10.x)·KVM 그대로(VMM을 바꾸지 않음).
  2. **노드 능력**: 노드가 CPU·커널(KVM)·펌웨어(OVMF/TDVF)·QEMU가 갖춰졌는지 읽어 알리고(`NodeStatus.confidential`), 배치기는
     기술이 맞고 자리(ASID·HKID)가 남은 노드에만 놓는다.
  3. **제약을 막고 알리기**: 라이브 이주·메모리 스냅샷·풍선·KSM·hugepages·메모리/vCPU 핫플러그·GPU 통과·호스트 vTPM·Secure Boot
     pflash는 기밀 VM에서 되지 않는다 — API가 분명한 오류(무엇을 끄라)로 막고, HA·비우기는 "꺼서 다른 노드에서 다시 켜기"로 간다.
  4. **증명 재료**: 게스트가 스스로 만드는 증명 보고서(SNP attestation report·TDX quote)를 검증하는 쪽(relying party)이 쓸
     **예상 launch measurement**(SNP measurement·TDX MRTD)와 입력값, VM을 가리키는 `host_data`·`mrconfigid`를 보인다.
- 막는 것: 노드 root·QEMU 탈취·메모리 덤프·DMA로 게스트 메모리 읽기·바꾸기, 게스트 메모리 페이지를 다른 곳에 다시 매핑하기
  (SNP·TDX 무결성). 막지 않는 것(§11): 디스크·네트워크(게스트가 암호화해야 — 103 암호화 권장), 서비스 거부(호스트는 VM을 끌 수 있다),
  부채널 일부, 호스트가 보이는 장치(가상 디스크·NIC·콘솔)를 통한 공격, 검증 서비스(relying party) — 게스트·사용자 몫.

## 2. VM 스펙과 제약
- `VmSpec.confidential: Option<CvmTech>` — `sev-snp` | `tdx`(kebab). 없으면 쓰지 않아 옛 노드도 VM을 푼다. 모든 노드(위트니스 빼고)가
  기능 `confidential-vm`을 알릴 때만 받는다(409 `cluster_upgrading`, 104 `hardened`와 같은 길 — 검증보다 먼저).
- 실행 중에는 바꿀 수 없다(409 `vm_running`). 꺼진 VM은 켜고 끄기를 바꿀 수 있다(디스크는 그대로).
- 함께 쓸 수 없는 칸(순수 `VmSpec::confidential_conflicts() -> Vec<&'static str>`, 늘 같은 순서 — 400 `confidential_conflicts`,
  `details.conflicts`, 메시지는 고칠 칸 목록):

| 칸 | 조건 | 까닭 |
|---|---|---|
| `machine` | `q35`만 | x86_64 기술(Arm CCA는 범위 밖) |
| `firmware` | `uefi`만 | OVMF(SNP)·TDVF(TDX)만 기밀 부팅을 안다 |
| `secure_boot` | 꺼짐 | 펌웨어를 `-bios`로(상태 없는 펌웨어) 올려 변수 저장소(pflash)·SMM이 없다 — launch measurement가 펌웨어를 잰다 |
| `tpm` | 꺼짐 | swtpm 상태는 호스트 파일 — 게스트가 거기 봉인한 키를 호스트가 읽는다(기밀 경계 밖). SVSM vTPM은 다음(§11) |
| `gpus` | 비어 있음 | TDISP(TDX Connect·SEV-TIO) 없는 장치 통과는 게스트 메모리를 호스트 장치에 열어야 한다 |
| `hugepages` | 없음 | 비공개 메모리는 `guest_memfd`(4 KiB) — hugetlb `guest_memfd`는 아직 업스트림 밖 |
| `max_memory_mib` | 없거나 `memory_mib`와 같음 | virtio-mem을 기밀 게스트가 못 쓴다 |
| `cpu.max_vcpus` | 없거나 켤 때 수와 같음 | vCPU 핫플러그(SNP VMSA·TDX vCPU 추가)를 QEMU가 하지 않는다 |
| `cpu.model`·`cpu.flags` | `host`, 플래그 없음 | SNP CPUID 페이지 검증·TDX CPUID 제약. 이주가 없어 이름 있는 모델의 이점도 없다 |
| `numa.memory` | 없음(vNUMA 모양·vCPU 고정은 됨) | `guest_memfd`에 호스트 NUMA 묶기(QEMU `host-nodes`)가 아직 없다 |

- 붙는 것(드라이버가 저절로): KSM 끔(`mem-merge=off`), 빈 메모리 돌려주기(`free_page_reporting`) 끔, virtio 장치 `iommu_platform=on`(§4).
- 강화 VM(104)과 함께: `hardened` + `confidential`이면 `hardened_missing`이 `secure_boot`·`tpm`을 요구하지 않는다(launch
  measurement가 대신함). `encryption`(103)·`gpus` 없음·강화 노드 요구는 그대로.
- 디스크 암호화(103)는 **권장**(막지 않음): 기밀 VM의 디스크가 평문이면 호스트가 읽는다 — 웹이 켜기를 기본으로 두고, 기준 점검
  `vm-encryption`이 그대로 실패로 보인다.
- 게스트 OS: Linux(SNP 게스트 5.19+·TDX 게스트 6.2+ 권장 — 배포판 기준 Ubuntu 24.04·RHEL 9.4+·Rocky 10). Windows는 SNP·TDX를
  paravisor 없이 받지 않으므로 안내서에만 적는다(막지 않음 — 켜지지 않을 뿐).

## 3. 노드 능력
`NodeStatus.confidential: Option<NodeConfidential>` — x86_64 Linux KVM 노드만 쓴다(aarch64·macOS·위트니스·옛 노드는 None).
노드가 시작할 때와 검사 루프가 바뀌었다고 볼 때만 쓴다(`firmware_caps`와 같은 길 — 드라이버 `Hypervisor::confidential_caps()`).

```
NodeConfidential { sev_snp: CvmSupport, tdx: CvmSupport }
CvmSupport {
  state: ready | disabled | unsupported,  // unsupported = CPU가 모름, disabled = CPU는 되지만 아래 하나가 빠짐
  reason: Option<String>,                 // disabled의 까닭(빠진 것 하나 — 차례대로 처음 것)
  slots: Option<u32>,                     // 동시에 켤 수 있는 수(misc cgroup), 모르면 None = 제한 없음으로 봄
  firmware: Option<String>,               // 쓸 펌웨어 경로
  firmware_sha256: Option<String>,        // 그 파일의 SHA-256(측정값이 노드마다 같을지 보는 데)
  qgs: bool,                              // TDX만: 호스트 quote 생성 서비스 소켓이 설정됨(§5.3)
}
```

| 차례 | SEV-SNP | TDX |
|---|---|---|
| CPU | `/proc/cpuinfo` flags `sev_snp` | flags `tdx_host_platform`(커널 6.?+, 없으면 아래 KVM 값만 봄 — §10.3) |
| KVM | `/sys/module/kvm_amd/parameters/sev_snp` = `Y`(커널 6.11+) | `/sys/module/kvm_intel/parameters/tdx` = `Y`(커널 6.16+, 기본 꺼짐 — `kvm_intel.tdx=1`) |
| 장치 | `/dev/sev` 있음 | — |
| QEMU | `qemu-system-x86_64 -object help`에 `sev-snp-guest` | 같은 출력에 `tdx-guest` |
| 펌웨어 | 설정 `[confidential] snp_firmware` 또는 firmware descriptor(`interface-types: uefi`, `mapping.device: memory`, 기능 `amd-sev-snp`) | 설정 `tdx_firmware` 또는 descriptor 기능 `intel-tdx` |
| 매개 | QMP `query-sev-capabilities`의 `cbitpos`·`reduced-phys-bits`(CPU 카탈로그 탐색 QEMU에서 한 번) | — |
| 자리 | `/sys/fs/cgroup/misc.capacity`의 `sev_es` 줄(SNP는 SEV-ES ASID를 씀) | 같은 파일 `tdx` 줄(있으면) |

- 뿌리(`sys`·`proc`·`dev`·cgroup)는 바꿀 수 있는 `CvmEnv` — 시험은 가짜 디렉터리, QEMU는 가짜 셸 스크립트(계획 104·105와 같음).
- 설정 `orbivisord.toml [confidential]`: `snp_firmware`, `tdx_firmware`(경로, 비면 descriptor), `tdx_qgs`(예:
  `unix:/var/run/tdx-qgs/qgs.socket`, 비면 없음). 예시 파일·`docs/architecture.md`에 적는다.
- 기능 문자열 `confidential-vm`: 노드가 새 칸·런타임 칸을 알 때 알린다(능력과 상관없이 — 능력은 `state`).

## 4. QEMU 명령줄(`orbivisor-qemu` `build`)
`VmRuntimeSpec.confidential: Option<RuntimeCvm{tech, host_data: String(base64)}>`(reconciler `resolve.rs`가 채움, 없으면 쓰지
않아 옛 정의와 바이트까지 같다). 노드 쪽 값(펌웨어·cbitpos)은 `HostProfile.confidential`에서. `check_compat`이 §2의 제약을 다시
보고(옛 기록으로 켜도) 노드가 그 기술을 못 하면 `CmdlineError::ConfidentialUnavailable`.

SEV-SNP(QEMU 9.1+):
```
-machine q35,smm=off,mem-merge=off,confidential-guest-support=cvm0,memory-backend=ram0,accel=kvm
-cpu host
-m 4096M
-object memory-backend-memfd,id=ram0,size=4096M
-object sev-snp-guest,id=cvm0,cbitpos=51,reduced-phys-bits=1,policy=0x30000,host-data=<base64 32바이트>
-bios /usr/share/edk2/ovmf/OVMF.amdsev.fd          (pflash 두 줄 없음)
```
TDX(QEMU 10.1+):
```
-machine q35,smm=off,mem-merge=off,kernel-irqchip=split,confidential-guest-support=cvm0,memory-backend=ram0,accel=kvm
-cpu host
-m 4096M
-object memory-backend-memfd,id=ram0,size=4096M
-object tdx-guest,id=cvm0,sept-ve-disable=on,mrconfigid=<base64 48바이트>
-bios /usr/share/edk2/ovmf/OVMF.inteltdx.fd
```
- QGS가 설정되면 TDX `-object`를 JSON 꼴로 쓴다: `{"qom-type":"tdx-guest","id":"cvm0","sept-ve-disable":true,"mrconfigid":"…",
  "quote-generation-socket":{"type":"unix","path":"…"}}`(SocketAddress는 점 표기가 아닌 JSON이 안전).
- vNUMA가 있으면 노드마다 `memory-backend-memfd,id=ram-node<i>`(`host-nodes`·`policy` 없음), `-machine memory-backend=`은 빼고
  `-numa node,memdev=`(지금 길 그대로).
- virtio-pci 장치(디스크·NIC·scsi·serial·balloon 없음)에 `,iommu_platform=on` — Linux 기밀 게스트는 `VIRTIO_F_ACCESS_PLATFORM`
  없는 장치를 거절한다. QEMU가 이미 저절로 켜는지 확실하지 않아 명시한다(§10.3).
- 없는 것: pflash 두 줄·`-global cfi.pflash01`·UEFI 변수 파일(드라이버가 VM마다 변수 사본을 만들지 않음 — `firmware_node`가
  생기지 않는다), swtpm, virtio-mem, balloon, vfio.
- 정책 고정: SNP `policy=0x30000`(SMT 허용·예약 비트 17, DEBUG·MIGRATE_MA 끔), TDX `sept-ve-disable=on`(Linux 게스트 요구), DEBUG 끔.
- `host_data`(SNP)·`mrconfigid`(TDX): `SHA-256("orbivisor/cvm/v1" ‖ vm_id 16바이트)`·`SHA-384(같은 입력)`(순수
  `orbivisor_types::cvm::host_data`·`mrconfigid`). 보고서에 PSP·TDX 모듈이 넣어 주므로 검증하는 쪽이 "이 보고서가 그 VM의 것"인지 본다.
  VM 복제·배포는 id가 새로워 값도 바뀐다.
- 비root QEMU(98-5)·SELinux(98-6): `/dev/sev`는 QEMU가 KVM 초기화 때(사용자 내리기 전) 연다고 보고 fd 넘기기를 하지 않는다.
  `svirt_t`가 `sev_device_t`를 열 수 있는지는 실기에서 본다(§10.2 — 막히면 `orbivisor.cil`에 허용 한 줄).

## 5. 증명 재료(launch measurement)
### 5.1 범위
게스트가 증명 보고서를 만들고(SNP: `/dev/sev-guest`·configfs-tsm, TDX: `/dev/tdx_guest`·QGS를 거친 quote), 검증은 게스트 주인의
검증 서비스(예: Intel Trust Authority, virtee `snpguest verify`, Keylime·Veraison)가 한다. 플랫폼은 **비교할 기준값**만 낸다:
예상 measurement와 그 입력, `host_data`/`mrconfigid`. 검증 서비스·키 내주기(KBS)는 이 계획 밖(§11).

### 5.2 계산(노드, 켤 때)
- 순수 모듈 `orbivisor-qemu::cvm_measure`:
  - SNP `snp_launch_digest(firmware, vcpus, cpu_sig, guest_features=0x1, vmm=QEMU) -> [u8;48]` — OVMF 끝의 GUID 표(SEV 메타데이터
    섹션·SEV-ES reset block)를 읽어 펌웨어 페이지 → 메타데이터 섹션(zero·secrets·cpuid) → vCPU마다 VMSA 페이지 차례로 SNP
    PAGE_INFO 해시를 잇는다(virtee `sev-snp-measure`와 같은 셈, 커널 해시 없음).
  - TDX `tdx_mrtd(firmware) -> [u8;48]` — TDVF 메타데이터("TDVF" 서명 표)의 섹션마다 `MEM.PAGE.ADD`(4 KiB마다)와 `MR_EXTEND`
    속성 섹션의 `MR.EXTEND`(256바이트마다)를 SHA-384로 잇는다.
  - `cpu_sig`는 `/proc/cpuinfo`의 family·model·stepping으로 만든 CPUID(1).EAX(`-cpu host`이므로 호스트 값).
- 드라이버가 켤 때(시작·HA 되살리기·찬 옮기기) 계산해 켜기 결과에 넣고, reconciler가 `VmStatus.confidential`에 쓴다(바뀔 때만):

```
VmConfidentialStatus {
  tech, node: Uuid, started_at,
  measurement: String(hex, SNP launch digest | TDX MRTD), host_data: String(hex — TDX는 mrconfigid),
  firmware_sha256, vcpus, cpu_sig: Option<String(hex)>(SNP), policy: Option<String(hex)>(SNP),
  verified: Option<bool>,   // SNP: QMP `query-sev`가 sev-type=sev-snp·state=running(아니면 거짓), TDX: None(QMP 확인 수단 미정 — §10.3)
}
```
- 계산을 못 하면(펌웨어 표를 못 읽음) VM은 켜고 `measurement`를 빈 값, 노드 로그 경고(측정값이 없다고 VM을 막지 않는다 — 검증은 게스트
  쪽 몫이므로).
- 측정값은 노드의 펌웨어에 달렸다 → 같은 기술의 노드는 같은 펌웨어를 두라(기준 점검 `cvm-firmware-same`, §8).

### 5.3 TDX quote
TDX 게스트의 quote는 호스트의 QGS(Intel DCAP)가 서명한다. QGS 설치·PCCS는 노드 운영체제 몫(안내서), 설정 `tdx_qgs`가 있으면 QEMU에
소켓을 넘기고 `CvmSupport.qgs = true`. 없어도 TD는 켜진다(게스트의 quote 만들기만 실패) — 웹 노드 카드에 "quote 서비스 없음" 경고.
SNP는 게스트가 PSP에 직접 묻는다(호스트 서비스 없음; VCEK 인증서는 게스트가 AMD KDS에서).

## 6. 배치·이동·HA·스냅샷
- 배치(`scheduler::base_fits` — 배치·HA·옮기기 대상·DPM·균형·fleet 받기·복원·`starts_on`·`--node`가 모두 지남, 104 `not_hardened`
  옆): `not_confidential(spec, inv, node)` — 기술의 `state`가 `ready`가 아니면 까닭 `node "X" cannot run SEV-SNP VMs: <reason>
  (not_confidential_capable)`, `slots`가 있고 그 노드에 켜기로 된 같은 기술 VM 수가 다 찼으면 `(confidential_slots_full)`.
- 만들기·바꾸기에서 그 기술이 `ready`인 노드가 하나도 없으면 409 `confidential_unavailable`("no node can run SEV-SNP VMs; …
  see `orbivisorctl node show`"). 켜기 때는 배치 까닭(`no_node`)이 알린다.
- 라이브 이주 없음(QEMU·KVM의 SNP·TDX 이주가 업스트림에 없음): `check_migration`·fleet 옮기기 409
  `confidential_live_migration_unsupported`("stop it and start it on another node, or use `vm move --cold`").
  GPU VM(94-5)의 "라이브로 못 옮기는 VM" 길을 넓힌다 — `scheduler::gpu_vm`을 `cold_only(vm) -> Option<&'static str>`("has GPUs"·
  "confidential VM")로 바꿔 균형 조정기·DPM(`movable`)·비우기(`drain` — 정책 `gpu_policy` block·restart·stop을 그대로 씀)·HA
  되돌리기(`restart`면 찬 옮기기)가 같은 길을 탄다.
- HA: 노드가 죽으면 다른 `ready` 노드에서 **다시 켠다**(지금 길 그대로 — 배치 거르기만). HA 보호 점검(ha-checks)은 `base_fits`를 써서
  기밀 VM을 받을 노드가 모자라면 그대로 알린다.
- 스냅샷: 디스크 스냅샷은 된다. 메모리 스냅샷·메모리 되돌리기는 409 `confidential_state_not_savable`(GPU의
  `gpu_state_not_savable`과 같은 자리), 예약 스냅샷은 디스크만(메모리 요청을 조용히 끔 — GPU와 같음). 백업·복제·내보내기는 디스크라
  그대로.
- 오버커밋: 기밀 VM 메모리는 스왑·풍선으로 되돌릴 수 없다(GPU VM과 같음). 이 계획은 오버커밋 셈을 바꾸지 않고 안내서에 "기밀 VM이
  도는 노드는 메모리 비율 100% 이하"를 권한다(§11).

## 7. API·CLI·웹
- API: 새 라우트 없음. `VmSpec.confidential`(만들기·바꾸기·선언형), `VmStatus.confidential`(읽기), `NodeStatus.confidential`.
  오류 코드: 400 `confidential_conflicts`(`details.conflicts`), 409 `confidential_unavailable`·`confidential_live_migration_unsupported`·
  `confidential_state_not_savable`·`cluster_upgrading`·`vm_running`, `no_node` 까닭 `not_confidential_capable`·`confidential_slots_full`.
- 감사: VM 바꾸기 기록에 이미 들어감(새 감사 문구 없음).
- Terraform: VM 리소스 속성 `confidential`(String, `sev-snp`|`tdx`) — `terraform/internal/resources/kinds.go`.
- CLI: `vm create --confidential sev-snp|tdx`, `vm set --confidential sev-snp|tdx|off`(꺼진 VM), `vm show`에 "기밀" 묶음(기술·노드·
  measurement·host_data·펌웨어 해시·확인), `vm attestation <vm> [-o json]`(같은 값만 — 검증 서비스에 넣기 좋게), `node show`에
  `Confidential: SEV-SNP ready (slots 509) · TDX unsupported`. `vm list`의 열은 늘리지 않는다(`vm show`·웹 칩으로 봄).
- 웹:
  - VM 만들기(빌더) 고급 서랍 "펌웨어·보안" 칸에 "기밀 VM" 선택(끔·SEV-SNP·TDX). `ready` 노드가 있는 기술만 고를 수 있고(없으면 풍선에
    까닭), 기능 `confidential-vm`을 모든 노드가 알 때만 보인다. 켜면 UEFI로 두고 Secure Boot·TPM·GPU·hugepages·메모리/vCPU 상한·CPU
    모델 칸을 잠그며(끄면 풀림), 암호화 칸을 켜 두고(키 공급자가 있으면), "라이브로 옮길 수 없음 — HA·비우기는 다시 켜기" 한 줄.
    강화 스위치와 함께 켜면 강화가 TPM·Secure Boot를 채우지 않는다.
  - VM 고치기 보안 카드(`FirmwareSection`)에 같은 선택(꺼진 VM만, 실행 중이면 잠금과 까닭).
  - VM 칩 "기밀(SEV-SNP)"·"기밀(TDX)", VM 상세 개요 "기밀 VM" 카드: 기술·켠 노드·measurement(앞뒤 8자, 복사 단추로 전체)·
    host_data·펌웨어 해시·확인(`verified`)·"검증하는 법" 안내서 링크. 꺼져 있으면 "켜면 계산됨".
  - 옮기기 대화상자: 기밀 VM은 "라이브" 선택을 막고 까닭(GPU VM과 같은 자리). 스냅샷 대화상자: 메모리 칸을 막고 까닭.
  - 노드 개요 하드웨어 카드에 "기밀 컴퓨팅" 줄(SEV-SNP·TDX 상태 칩, 자리, 펌웨어, disabled 까닭, TDX QGS 경고).
  - 오류 번역: 새 코드 넷과 `no_node`의 두 까닭(덧붙임 안내 — 105 `node_untrusted`와 같은 길), `confidential_conflicts`는
    `details.conflicts`를 칸 이름으로.
- 안내서 `docs/guide/security.md` "기밀 VM(SEV-SNP·TDX)" 절: 막는 것·막지 않는 것, 노드 준비(BIOS·커널 인자·펌웨어·QGS), 제약
  표와 까닭, HA·비우기 동작, 증명 재료로 게스트에서 검증하는 법(`snpguest report`·configfs-tsm·`trustauthority-cli`), 권장(디스크
  암호화·같은 펌웨어), 한계·실기 검증 상태.

## 8. 보안 기준 점검(계획 104·105에 더함 — 28 → 31)
| check | 대상 | 결과 | 무게 |
|---|---|---|---|
| `cvm-support` | 노드 | 두 기술 가운데 `ready`가 있으면 통과, `disabled`만 있으면 경고(까닭), 둘 다 `unsupported`·값 없음이면 unknown | 1 (warn) |
| `cvm-firmware-same` | 클러스터 | 기술마다 `ready` 노드의 `firmware_sha256`이 하나면 통과, 여럿이면 경고(노드 이름), `ready` 노드가 없으면 unknown | 1 (warn) |
| `vm-confidential` | VM | 기밀 VM이면 통과, 아니고 VM 노드(없으면 아무 노드)가 `ready`면 경고("could run as a confidential VM"), 아니면 unknown | 1 (warn) |
- 기밀 VM의 `vm-secure-boot`·`vm-tpm`은 통과로 보고 detail "confidential VM: the launch measurement covers firmware"(막은 칸을 실패로 세지 않게).
- 경보: 새 기본 경보 규칙 없음(§12-9). 기밀 VM이 켜지지 못하면 기존 VM 실패·HA 경보가 알린다.

## 9. 기능·호환·데이터 형식
- 기능 `confidential-vm`(106-1에서 상수만, 106-2에서 `FEATURES`에 — 105와 같은 차례). `upgrade.rs` `MIXED_CHECKED`에 더하고 섞인 판
  단언(새 노드가 `confidential`을 받는 VM 만들기를 409 `cluster_upgrading`으로).
- 새 칸은 모두 `Option`·`skip_serializing_if`(옛 노드·옛 정의와 바이트까지 같음). 데이터 형식 지문 새 줄(`VmSpec`·`VmStatus`·
  `NodeStatus`·`VmRuntimeSpec`).
- 성능: 노드 능력은 시작·바뀔 때만 씀. 측정값 계산은 켤 때 한 번(펌웨어 4 MiB 해시 — 수십 ms).

## 10. 시험과 실기 검증
### 10.1 이 계획 안에서(실험실·CI — SEV·TDX CPU 없음)
- 단위: 능력 읽기(가짜 sysfs·procfs·`misc.capacity`·`/dev/sev`·가짜 `qemu -object help` 스크립트 — ready·disabled 까닭 차례·
  unsupported·aarch64 None), firmware descriptor 고르기(`amd-sev-snp`·`intel-tdx`·`memory` 매핑, 설정이 이김), 명령줄 골든(SNP·TDX·
  QGS JSON·vNUMA·iommu_platform·pflash/TPM/balloon 없음·옛 정의 그대로), `check_compat` 거절, `confidential_conflicts` 표, `host_data`·
  `mrconfigid` 고정 벡터, 측정값 골든(합성 펌웨어 — 시험이 GUID 표·TDVF 표를 가진 작은 이미지를 만들고, 기댓값은 참조 도구로 한 번
  뽑아 박음 §10.2), 배치 거르기·자리, 이동·스냅샷 거절, 기준 점검 표.
- API(FakeStorage — 시험이 노드 상태에 `confidential`과 기능을 씀): 400·409 코드들, `no_node` 까닭, 비우기·균형이 기밀 VM을 라이브로
  옮기지 않음, HA 되살리기가 `ready` 노드만.
- 실험실(svc01·svc02, aarch64 TCG): 노드 `confidential` None·기능 알림, 만들기 409 `confidential_unavailable`, 웹·CLI 화면.
- CI는 진짜 기밀 VM을 켜지 못한다(GitHub·자체 러너 모두 SNP/TDX 없음).

### 10.2 실기 검증(미룸 — 하드웨어를 빌릴 때)
- 하드웨어: AMD EPYC 7003(Milan)/9004(Genoa)/9005(Turin) — BIOS SMEE·SEV-SNP·SNP 메모리 범위·SEV-ES ASID 한도, IOMMU 켬. Intel Xeon
  5세대(Emerald Rapids)/6세대(Granite Rapids) — BIOS TME-MT·TDX·SEAM loader, TDX 모듈 적재, `kvm_intel.tdx=1`. 노드 둘(HA·자리 시험).
- 소프트웨어: 호스트 커널 SNP 6.11+·TDX 6.16+, QEMU SNP 9.1+·TDX 10.1+, OVMF/TDVF(배포판 `edk2-ovmf`·`ovmf`), TDX는 DCAP QGS·PCCS.
- 절차(`docs/guide/security.md`와 이 계획 실행 기록에 결과): ① 노드 `confidential` ready·자리·펌웨어 해시 ② Ubuntu 24.04 클라우드
  이미지로 기밀 VM(암호화 켬) 켜기 → 게스트 `dmesg`의 "Memory Encryption Features active: AMD SEV SEV-ES SEV-SNP"·"tdx: Guest
  detected" ③ 게스트에서 보고서(`snpguest report`·configfs-tsm `/sys/kernel/config/tsm/report`, TDX quote) → measurement·MRTD·
  host_data·mrconfigid가 `VmStatus.confidential`과 같은지(다르면 §5.2 셈을 고침 — 그 전까지 웹은 "계산값" 표시) ④ 호스트에서
  `/proc/<pid>/mem`·`dump-guest-memory`로 게스트 비밀 문자열이 보이지 않음 ⑤ 라이브 이주·메모리 스냅샷 거절, 비우기(restart)·HA 노드
  끄기 → 다른 노드에서 다시 켬, 같은 펌웨어면 같은 measurement ⑥ 비root QEMU·SELinux enforcing에서 켜짐(`/dev/sev` 접근) ⑦ 자리
  한도(misc cgroup) 채우기 → `confidential_slots_full`.
- 묶음: 통합 시험 기능 `cvm-it`(`orbivisor-driver`, `ORBIVISOR_CVM_IT=sev-snp|tdx`와 게스트 이미지 경로가 있을 때만 — 켜기·QMP
  `query-sev`·measurement 비교까지). CI에는 넣지 않는다.

### 10.3 QEMU·커널 인자에서 확실하지 않은 것(실기에서 정함)
1. SNP `cbitpos`·`reduced-phys-bits`를 QEMU가 비우면 호스트 값으로 채우는지 — 명시로 피함(`query-sev-capabilities`).
2. SNP에 `memory-backend-memfd` + `-machine memory-backend=`이 필요한지(9.1+는 `guest_memfd`를 따로 만듦 — `ram`도 될 수 있음). memfd로 고정.
3. `smm=off`를 줘야 하는지(SEV-ES·SNP·TDX는 SMM이 없음 — QEMU가 꺼 주는지). 명시.
4. virtio `iommu_platform=on`을 QEMU가 기밀 게스트에 저절로 켜는지. 명시(해롭지 않음).
5. TDX `sept-ve-disable` 기본값, `kernel-irqchip=split`을 QEMU가 저절로 정하는지, PIC·PIT를 꺼야 하는지.
6. TDX QGS `quote-generation-socket`의 `-object` 문법(JSON 꼴로 피함)과 `mrconfigid` base64 길이 검사.
7. TDX를 QMP로 확인하는 명령(`query-tdx`가 없으면 `verified` None 유지).
8. firmware descriptor의 `amd-sev-snp`·`intel-tdx` 펌웨어가 Rocky 10·Debian 13·Ubuntu 24.04 패키지에 있는지와 경로, OVMF AmdSev
   빌드와 일반 `OvmfPkgX64`(SNP 지원) 가운데 디스크 부팅이 되는 쪽 — 설정으로 바꿀 수 있게 둠.
9. CPU 플래그 `tdx_host_platform`과 misc cgroup `tdx` 자리가 커널에 있는지(없으면 KVM 값만, 자리 None).
10. `/dev/sev`를 사용자 내리기 전에 여는지, `svirt_t`의 `sev_device_t` 허용.
11. SNP measurement의 VMSA 셈이 QEMU 10.x·커널 6.11+의 기본 `vmsa_features`와 맞는지(`guest_features=0x1` 가정).

## 11. 한계(첫 판)
- 라이브 이주 없음(SNP·TDX 이주가 업스트림에 들어오면 다음 계획). 메모리 스냅샷·suspend 없음.
- 호스트 vTPM 없음 — SVSM(COCONUT) vTPM·IGVM 부팅은 다음(QEMU `igvm-cfg`).
- 측정된 직접 커널 부팅(`kernel-hashes`)·SNP ID block(`id-block`·`id-auth` — 주인이 서명한 launch digest만 켜짐) 없음.
- 검증 서비스·키 내주기(KBS)·디스크 키를 증명 뒤에 내주기 없음 — 103 키는 지금처럼 노드가 푼다(호스트가 디스크 키를 안다).
- TDISP 장치 통과(TDX Connect·SEV-TIO) 없음. Arm CCA 없음.
- 측정값은 플랫폼이 계산한 기대값(실기로 맞춰 보기 전에는 "계산값") — 게스트 보고서와 다르면 검증 서비스가 거절할 뿐 VM은 그대로.
- 오버커밋 셈에서 기밀 VM 메모리를 따로 빼지 않는다(GPU VM과 같음).

## 12. 정한 것(권고안)
1. **VMM은 QEMU 그대로**, 펌웨어는 `-bios`(상태 없음) OVMF/TDVF. IGVM은 SVSM과 함께 다음(지금은 OVMF만으로 충분하고 QEMU 10.1+만 앎).
2. **기술을 VM이 고른다**(`sev-snp`|`tdx`, `auto` 없음): 측정값·펌웨어·검증 길이 기술마다 달라 HA로 다른 기술 노드에서 켜지면 검증이
   깨진다. 섞인 클러스터는 드물다.
3. 스펙은 **문자열 하나**(`Option<CvmTech>`) — Terraform·CLI·웹이 단순. 나중 칸(정책 등)은 따로 더한다.
4. **정책 고정**(SNP 0x30000, DEBUG 끔, SMT 허용 — 끄면 SMT 켠 노드에서 켜지지 않음; SMT 부채널은 99 core scheduling 몫).
5. **증명은 기준값만**: 노드가 켤 때 예상 measurement·MRTD를 계산해 보이고, 검증 서비스는 두지 않는다(게스트·사용자의 신뢰 경계 —
   플랫폼이 검증하면 플랫폼을 믿어야 해 기밀 VM의 뜻이 줄어든다). QMP로 SNP가 실제로 켜졌는지만 확인.
6. **호스트 vTPM·Secure Boot는 막는다**(경계 밖 상태가 주는 거짓 안심). 강화 VM은 기밀이면 이 둘을 요구하지 않는다.
7. **라이브로 못 옮기는 VM 길을 GPU와 함께 씀**(`cold_only`, 정책 칸 `gpu_policy` 그대로 — 같은 뜻의 칸을 둘 두지 않음; 웹 이름은
   "라이브로 옮길 수 없을 때"). 이름을 일반화한 별칭은 다음.
8. hugepages·NUMA 메모리 묶기·메모리/vCPU 핫플러그·GPU는 **막는다**(지원이 업스트림에 없거나 경계를 깬다) — 조용히 무시하지 않음.
9. **새 기본 경보 없음**: 능력 잃은 노드는 기준 점검과 배치 까닭이, 켜지 못한 VM은 기존 경보가 알린다.
10. 디스크 암호화는 **권장**(웹 기본 켬, 점검 실패로 보임) — 강제하면 키 공급자 없는 클러스터에서 기밀 VM을 못 쓴다.
11. 실험실에 CPU가 없어 **단위·골든 시험으로 끝내고 실기 검증은 미룬다**(§10.2) — 웹·안내서에 "실기 검증 전" 상태를 적는다.
