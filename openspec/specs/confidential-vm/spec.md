# confidential-vm

> 기준 main `439f0bb0` (2026-12-31) · 도메인 access · 계보 계획 106, 194 · 안내서 `docs/guide/security.md#기밀-vmsev-snptdx`

## Purpose

기밀 VM은 CPU(AMD SEV-SNP·Intel TDX)가 게스트 메모리를 VM마다 다른 키로 암호화해 노드 관리자와 하이퍼바이저가 읽거나 몰래 바꾸지 못하게 하는
VM이다. VM을 만드는 사람은 스펙의 `confidential`에 기술을 고르고, 노드는 자기가 그 기술을 할 수 있는지 알려 스케줄러가 준비된 노드에만 놓게
한다. 켠 노드는 게스트의 증명 보고서와 견줄 기준값을 남기며, 보고서의 검증은 플랫폼이 아니라 게스트 주인의 검증 서비스가 한다.

## Requirements

### Requirement: 기밀 표시는 기술 이름 하나다

API는 VM 스펙의 `confidential`에 `sev-snp`와 `tdx`만 받고, 기밀 VM이 아니면 그 칸을 내보내지 않아야 한다(SHALL).

#### Scenario: 두 기술

- **WHEN** `"confidential": "sev-snp"`나 `"confidential": "tdx"`를 담은 스펙을 읽고 다시 쓴다
- **THEN** 같은 값이 나온다

#### Scenario: 모르는 값

- **WHEN** `"confidential"`에 `sev`, `SEV-SNP`, `auto` 가운데 하나를 넣어 `POST /vms`를 부른다
- **THEN** 스펙을 풀지 못해 400이다

#### Scenario: 기밀 VM이 아니다

- **WHEN** `confidential`을 주지 않은 VM을 읽는다
- **THEN** `spec`에 `confidential` 칸이 없다

### Requirement: 모든 노드가 기능을 알릴 때만 기밀 VM을 받는다

API는 `POST /vms`, `PUT /vms/{key}`, 스냅샷 되돌리기로 쓸 스펙에 `confidential`이 있고 기능 `confidential-vm`을 알리지 않은 노드가 하나라도 있으면 스펙의 칸
검증과 충돌 검사보다 먼저 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만들기

- **GIVEN** `confidential-vm`을 알리지 않은 노드가 하나 있다
- **WHEN** `tpm: true`와 `confidential: "sev-snp"`를 함께 담아 `POST /vms`를 부른다
- **THEN** 충돌하는 칸이 있어도 409 `cluster_upgrading`이다

#### Scenario: 보통 VM

- **GIVEN** 같은 클러스터다
- **WHEN** `confidential`이 없는 VM을 만든다
- **THEN** 201이다

#### Scenario: 위트니스 노드

- **GIVEN** 기능을 알리지 않은 노드가 위트니스뿐이다
- **WHEN** 기밀 VM을 만든다
- **THEN** 위트니스도 세므로 409 `cluster_upgrading`이다

#### Scenario: 이 검사보다 먼저 나는 거절

- **GIVEN** `confidential-vm`을 알리지 않은 노드가 하나 있다
- **WHEN** 다른 VM이 쓰는 MAC을 NIC에 준 기밀 VM을 만든다
- **THEN** 409 `mac_in_use`다

### Requirement: 함께 쓸 수 없는 칸은 모두 한꺼번에 알려 거절한다

API는 `POST /vms`, `PUT /vms/{key}`, 스냅샷 되돌리기로 쓸 기밀 VM의 스펙이 칸 검증을 지났는데 함께 쓸 수 없는 칸이 있으면 400 `confidential_conflicts`로 거절하고
`details.conflicts`에 걸린 칸을 모두 `machine`, `firmware`, `secure_boot`, `tpm`, `gpus`, `hugepages`, `max_memory_mib`, `max_vcpus`, `cpu`, `numa_memory` 차례로
담아야 한다(SHALL).

#### Scenario: 기밀 VM의 공유 폴더 제한

- **WHEN** 공유 폴더가 있는 VM을 기밀 VM으로 만들려고 한다
- **THEN** 함께 쓸 수 없는 칸 목록에 `shares`를 포함한다

#### Scenario: 칸마다의 조건

- **WHEN** 다음 가운데 하나를 어긴 스펙을 본다: 머신은 `q35`, 펌웨어는 `uefi`, `secure_boot`와 `tpm`은 꺼짐, GPU 청구와 `hugepages`는 없음,
  `max_memory_mib`와 `cpu.max_vcpus`는 없거나 켤 때 값과 같음, CPU 모델은 `host`이고 플래그 없음, `numa.memory`는 없음
- **THEN** 어긴 칸의 이름 하나만 나온다(모델이 `cluster`이거나 플래그 `+aes`가 있으면 `cpu`)

#### Scenario: 여러 칸이 걸린다

- **WHEN** `secure_boot: true`, `tpm: true`, `max_memory_mib: 512`, CPU 모델 `max`인 기밀 VM을 만든다
- **THEN** 400 `confidential_conflicts`이고 `details.conflicts`는 `["secure_boot", "tpm", "max_memory_mib", "cpu"]`다
- **AND** `message`도 같은 칸을 같은 차례로 적고, `POST /vm-checks`의 `problems`에도 `confidential_conflicts`가 나온다

#### Scenario: 막지 않는 것

- **WHEN** 켤 때 값과 같은 상한, 메모리 묶기 없는 vNUMA 모양, `dedicated` CPU 정책을 함께 쓴다
- **THEN** 충돌이 없다

#### Scenario: 이미 기밀인 VM을 고친다

- **GIVEN** 꺼진 SEV-SNP VM이 있다
- **WHEN** 기술은 그대로 두고 `tpm: true`를 넣어 `PUT /vms/{key}`를 부른다
- **THEN** 400 `confidential_conflicts`이고 `details.conflicts`는 `["tpm"]`이다

#### Scenario: 칸 검증에 먼저 걸린다

- **WHEN** `firmware: "bios"`와 `tpm: true`를 함께 담은 기밀 VM을 만든다
- **THEN** 400 `invalid_request`(`tpm needs UEFI firmware`)이고 `details.conflicts`는 없다

#### Scenario: 강화의 조건도 함께 어긴다

- **WHEN** `hardened: true`이고 암호화가 없는 기밀 VM에 `tpm: true`를 담아 만든다
- **THEN** 400 `confidential_conflicts`다(`hardened_requires`는 그다음에 본다)

### Requirement: 새로 고른 기술은 준비된 노드가 있어야 한다

API는 `POST /vms`, `PUT /vms/{key}`, 스냅샷 되돌리기가 VM을 기밀로 만들거나 기술을 바꿀 때 위트니스가 아닌 노드 가운데 그 기술이 `ready`인 노드가 없으면 409
`confidential_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 준비된 노드가 없는 기술

- **GIVEN** 노드 `cvm2`만 SEV-SNP가 `ready`이고, 다른 노드의 SEV-SNP는 `disabled`, 모든 노드의 TDX는 `unsupported`이거나 알리지 않았다
- **WHEN** `confidential: "tdx"`로 VM을 만든다
- **THEN** 409 `confidential_unavailable`이고 `message`는 `no node can run TDX VMs`로 시작한다
- **AND** `confidential: "sev-snp"`는 201이다

#### Scenario: 꺼진 VM의 기술을 바꾼다

- **GIVEN** 같은 클러스터의 꺼진 SEV-SNP VM이다
- **WHEN** `PUT /vms/{key}`로 `tdx`로 바꾼다
- **THEN** 409 `confidential_unavailable`이다
- **AND** `confidential`을 빼는 것은 200이다

#### Scenario: 기술이 그대로인 고치기

- **GIVEN** SEV-SNP VM이 있고 그 기술이 `ready`이던 노드가 모두 `disabled`가 됐다
- **WHEN** 기술을 그대로 둔 채 다른 칸을 고친다
- **THEN** 준비된 노드가 있는지는 보지 않는다

#### Scenario: 준비된 노드가 오프라인이다

- **GIVEN** SEV-SNP를 `ready`로 알린 노드가 하나뿐이고 그 노드가 오프라인이거나 유지보수 중이다
- **WHEN** SEV-SNP VM을 꺼진 채 만든다
- **THEN** 201이다(켤 때는 배치 검사가 그 노드를 뺀다)

#### Scenario: 디스크 스냅샷으로 되돌린다

- **GIVEN** 기밀을 끈 꺼진 VM에 SEV-SNP이던 때의 메모리 없는 스냅샷이 있다
- **WHEN** `POST /vms/{key}/snapshots/{name}/revert`를 부른다
- **THEN** SEV-SNP가 `ready`인 노드가 없으면 409 `confidential_unavailable`이다
- **AND** 있으면 202이고 되돌린 VM의 `confidential`은 다시 `sev-snp`다

#### Scenario: 복제와 보통 백업 복원

- **GIVEN** 꺼진 SEV-SNP VM과 그 백업이 있고, SEV-SNP가 `ready`인 노드가 없다
- **WHEN** 스펙을 바꾸지 않고 VM을 복제하거나 백업을 보통 복원한다(`live`가 아니다)
- **THEN** 준비된 노드를 보지 않고 202이며, `confidential: "sev-snp"`를 물려받은 꺼진 VM이 생긴다

### Requirement: 기밀 표시는 꺼진 VM에서만 바꾼다

API는 `power`가 `stopped`이고 `phase`가 `stopped`나 `failed`인 VM이 아니면, 기능·충돌 칸·준비된 노드 검사를 지난 `PUT /vms/{key}`라도 `spec.confidential`을 넣거나 빼거나
다른 기술로 바꾸는 것을 409 `vm_running`으로 거절해야 한다(SHALL).

#### Scenario: 켜진 VM에서 뺀다

- **GIVEN** SEV-SNP VM이 `running`이다
- **WHEN** `confidential`을 뺀 스펙으로 고친다
- **THEN** 409 `vm_running`이다

#### Scenario: 끄면서 뺀다

- **WHEN** 같은 VM에 `power: "stopped"`와 `confidential` 빼기를 한 요청에 담는다
- **THEN** 409 `vm_running`이다

#### Scenario: 켜진 VM에 넣는다

- **GIVEN** 기밀이 아닌 VM이 `running`이다
- **WHEN** `confidential: "sev-snp"`를 넣는다
- **THEN** 함께 쓸 수 없는 칸이 없고 SEV-SNP가 `ready`인 노드가 있으면 409 `vm_running`이다
- **AND** 함께 쓸 수 없는 칸이 있으면 400 `confidential_conflicts`가, `ready`인 노드가 없으면 409 `confidential_unavailable`이 먼저 나온다

#### Scenario: 끈 뒤에 뺀다

- **GIVEN** 먼저 전원만 꺼 `phase`가 `stopped`가 됐다
- **WHEN** `confidential`을 뺀다
- **THEN** 200이고 `spec`에 `confidential`이 없다

### Requirement: 노드는 기술마다 처음 빠진 것을 까닭으로 알린다

위트니스가 아닌 x86_64 노드는 `status.confidential`의 `sev_snp`와 `tdx`를 CPU가 모르면 `unsupported`, 갖출 것이 모두 있으면 `ready`, 하나라도 빠졌으면 정해진 차례에서 처음
빠진 것을 `reason`에 담은 `disabled`로 알려야 한다(SHALL).

#### Scenario: SEV-SNP가 준비된 노드

- **GIVEN** CPU 플래그 `sev_snp`, KVM, `kvm_amd`의 `sev_snp`가 `Y`, `/dev/sev`, QEMU 객체 `sev-snp-guest`, 읽을 수 있는 펌웨어, C 비트 자리가 모두 있다
- **WHEN** 노드가 능력을 읽는다
- **THEN** `sev_snp.state`는 `ready`이고 `reason`이 없다

#### Scenario: SEV-SNP에서 빠진 것의 차례

- **WHEN** KVM, `kvm_amd`의 `sev_snp`, `/dev/sev`, QEMU 객체, 펌웨어, C 비트 자리 가운데 여럿이 빠졌다
- **THEN** 이 차례에서 처음 빠진 것이 까닭이다(예: `KVM is not available`, `kvm_amd has SEV-SNP off (sev_snp=N)`, `no /dev/sev (load the ccp driver)`)

#### Scenario: TDX

- **WHEN** `kvm_intel`의 `tdx`가 `Y`이고 QEMU 객체 `tdx-guest`와 펌웨어가 있다
- **THEN** CPU 플래그 `tdx_host_platform`을 모르는 커널에서도 `tdx.state`는 `ready`다
- **AND** 플래그도 없고 `tdx`도 `Y`가 아니면 `unsupported`, 플래그는 있는데 `tdx`가 `N`이면 `disabled`다

#### Scenario: QEMU에 묻지 못한다

- **GIVEN** SEV-SNP의 CPU 플래그, KVM, `kvm_amd`의 `sev_snp`, `/dev/sev`를 갖췄다
- **WHEN** `-object help`를 실행하지 못하거나 5초 안에 끝나지 않는다
- **THEN** `sev_snp.state`는 `disabled`이고 `reason`은 `this QEMU has no sev-snp-guest object (QEMU 9.1+)`이며 노드 로그에 경고가 남는다

#### Scenario: 능력을 알리지 않는 노드

- **WHEN** aarch64 노드나 위트니스 노드가 등록한다
- **THEN** `status.confidential`이 없다

### Requirement: 노드는 동시에 켤 수 있는 수와 펌웨어를 함께 알린다

노드는 CPU가 아는 기술에 대해 `misc.capacity`에서 읽은 자리 수를 `slots`에, 찾은 펌웨어의 경로와 SHA-256을 `firmware`와 `firmware_sha256`에, `disabled`여도 담아야
한다(SHALL).

#### Scenario: 자리 수

- **GIVEN** cgroup의 `misc.capacity`에 `sev_es 509` 줄이 있다
- **WHEN** SEV-SNP 능력을 읽는다
- **THEN** `slots`는 509다(TDX는 `tdx` 줄을 읽는다)

#### Scenario: 자리 수를 모른다

- **WHEN** 그 줄이나 파일이 없다
- **THEN** `slots` 칸이 없고, 배치는 수를 제한하지 않는다

#### Scenario: 준비되지 않은 노드

- **WHEN** KVM이 없어 SEV-SNP가 `disabled`다
- **THEN** `slots`와 `firmware_sha256`은 그대로 나온다

### Requirement: 펌웨어는 설정이 먼저고 없으면 QEMU 펌웨어 설명 파일에서 찾는다

노드는 `orbivisord.toml`의 `[confidential]`에 `snp_firmware`나 `tdx_firmware`가 있으면 그 파일을, 없으면 QEMU 펌웨어 설명 파일(firmware descriptor)에서 고른 상태 없는
펌웨어를 써야 한다(SHALL).

#### Scenario: 설명 파일로 찾는다

- **GIVEN** `snp_firmware`가 없고 `/etc/qemu/firmware`나 `/usr/share/qemu/firmware`에 인터페이스 `uefi`, 매핑 `memory`, 대상 x86_64 q35, 기능
  `amd-sev-snp`인 설명 파일이 있다
- **WHEN** 노드가 SEV-SNP 펌웨어를 찾는다
- **THEN** 그 `filename`을 쓴다(TDX는 기능 `intel-tdx`)

#### Scenario: 고르지 않는 펌웨어

- **WHEN** 설명 파일의 매핑이 `flash`이거나 기능이 `amd-sev`, `amd-sev-es`뿐이다
- **THEN** 고르지 않는다

#### Scenario: 차례

- **WHEN** 두 디렉터리에 같은 이름의 설명 파일이 있다
- **THEN** `/etc/qemu/firmware`의 것을 쓰고, 그것이 빈 파일이면 그 이름을 건너뛴다
- **AND** 남은 것은 파일 이름 차례로 본다

#### Scenario: 설정한 파일이 없다

- **WHEN** `snp_firmware`가 가리키는 파일을 읽을 수 없다
- **THEN** 설명 파일로 넘어가지 않고 `disabled`이며 까닭은 `cannot read the SEV-SNP firmware`로 시작한다

### Requirement: TDX quote 서비스 소켓은 유닉스 소켓 경로만 받는다

노드는 비어 있지 않은 `[confidential] tdx_qgs`가 `unix:/경로`나 `/경로`가 아니면 시작을 거부하고, 맞으면 TDX가 `unsupported`가 아닐 때 `tdx.qgs`를 `true`로 알리며 켜는
TDX VM에 그 소켓을 넘겨야 한다(SHALL).

#### Scenario: 유닉스 소켓

- **WHEN** `tdx_qgs = "unix:/var/run/tdx-qgs/qgs.socket"`인 TDX 노드에서 TDX VM을 켠다
- **THEN** QEMU의 `tdx-guest` 객체에 그 경로의 `quote-generation-socket`이 들어간다

#### Scenario: 다른 꼴

- **WHEN** `tdx_qgs = "vsock:2:4050"`이다
- **THEN** 설정을 읽지 못해 시작하지 않는다

#### Scenario: TDX를 모르는 CPU

- **WHEN** 유닉스 소켓을 적었지만 노드의 TDX가 `unsupported`다
- **THEN** `tdx.qgs`는 `false`다

#### Scenario: 소켓이 없다

- **WHEN** `tdx_qgs`를 비운 노드의 다른 조건이 모두 갖춰졌다
- **THEN** `tdx.state`는 그대로 `ready`이고 소켓은 넘기지 않는다

### Requirement: 노드는 시작할 때 읽은 능력을 노드 상태에 지킨다

노드는 등록 전에 능력을 한 번 읽어 등록할 때 `status.confidential`에 쓰고, 그 뒤 검사 루프에서 저장된 값이 읽은 값과 다르면 다시 써야 한다(SHALL).

#### Scenario: 등록

- **WHEN** 능력을 읽은 노드가 등록한다
- **THEN** `status.confidential`은 읽은 값이고, 읽은 값이 없는 노드가 등록하면 남아 있던 값을 지운다

#### Scenario: 값이 지워졌다

- **GIVEN** 등록 뒤 다른 쓰기가 `status.confidential`을 지웠다
- **WHEN** 검사 루프가 한 번 돈다
- **THEN** 읽은 값을 다시 쓴다
- **AND** 값이 같으면 노드 리소스의 revision이 오르지 않는다

### Requirement: 기밀 VM은 그 기술이 준비되고 자리가 남은 노드에만 놓는다

스케줄러는 기밀 VM을 놓을 노드에서 그 기술이 `ready`가 아니면 까닭 `not_confidential_capable`로, `slots`가 있는데 그 노드에서 켜기로 된 같은 기술의 다른 VM이 다 채웠으면
까닭 `confidential_slots_full`로 그 노드를 빼야 한다(SHALL).

#### Scenario: 까닭의 글

- **WHEN** SEV-SNP VM을 놓을 수 없는 노드를 본다
- **THEN** 값을 알리지 않은 노드는 `not reported by the node (not_confidential_capable)`, CPU가 모르면 `the CPU does not support it (not_confidential_capable)`,
  `disabled`면 노드가 알린 `reason` 뒤에 `(not_confidential_capable)`이 붙는다

#### Scenario: 자리가 찼다

- **GIVEN** `slots`가 1인 노드 `cvm2`에 SEV-SNP VM 하나가 켜져 있고 다른 노드는 능력을 알리지 않았다
- **WHEN** SEV-SNP VM을 하나 더 켠 채로 만든다
- **THEN** 409 `no_node`이고 `details.nodes`의 `cvm2`에는 `confidential_slots_full`이, 다른 노드에는 `not_confidential_capable`이 있다
- **AND** 루트 `cluster.read`가 없는 사용자에게는 `details`와 노드마다의 까닭 없이 나간다

#### Scenario: 자리로 세지 않는 것

- **WHEN** 같은 노드에 꺼진 SEV-SNP VM과 켜진 TDX VM이 있다
- **THEN** SEV-SNP 자리를 쓰지 않으며, 놓으려는 VM 자신도 세지 않는다

#### Scenario: 노드를 정해 켠다

- **WHEN** 능력을 알리지 않은 노드 `plain`을 `spec.node`로 주고 켠 채로 만든다
- **THEN** 409 `no_node`이고 `message`에 `cannot run SEV-SNP VMs: not reported by the node (not_confidential_capable)`이 있다

#### Scenario: HA가 다시 켤 노드

- **GIVEN** HA 정책이 있는 SEV-SNP VM의 노드가 죽었고, 남은 노드 가운데 `cvm2`만 SEV-SNP가 `ready`다
- **WHEN** HA가 VM을 되살린다
- **THEN** `cvm2`에서 다시 켠다

#### Scenario: 켜면서 복제한다

- **GIVEN** 꺼진 SEV-SNP VM이 있고 SEV-SNP가 `ready`인 노드가 없다
- **WHEN** `start: true`로 `POST /vms/{key}/clone`을 부른다
- **THEN** 202이고, Task는 `confidential`을 물려받은 새 VM을 꺼진 채 만들고 놓지 못한 까닭과 `start "<이름>" later`를 경고로 남긴다

### Requirement: 켜는 노드는 기술과 칸을 다시 확인한다

노드는 기밀 VM의 QEMU 명령줄을 만들 때 함께 쓸 수 없는 칸이 있거나 자기에게 그 기술의 값이 없으면 QEMU를 띄우지 않아야 한다(SHALL).

#### Scenario: 노드가 그 기술을 하지 않는다

- **WHEN** SEV-SNP 값이 없거나 KVM이 아닌 노드가 SEV-SNP VM을 켜라는 일을 받는다
- **THEN** `confidential_unavailable: this node cannot run SEV-SNP VMs`로 실패하고 QEMU는 뜨지 않는다

#### Scenario: 저장된 스펙에 충돌이 남아 있다

- **WHEN** Secure Boot나 메모리 상한처럼 함께 쓸 수 없는 칸이 남은 기밀 VM을 켠다
- **THEN** `confidential_conflicts: a confidential VM cannot use …`로 실패하고 걸린 칸을 API와 같은 차례로 모두 적는다

#### Scenario: TPM이 남아 있다

- **WHEN** 저장된 스펙에 `tpm: true`가 남은 기밀 VM을 이 VM의 TPM 상태 파일이 없는 노드가 켠다
- **THEN** 충돌을 보기 전에 `the TPM state of VM <id> is missing on this node`로 실패하고 QEMU는 뜨지 않는다
- **AND** 상태 파일이 있으면 `confidential_conflicts`이고 걸린 칸에 `tpm`이 든다

#### Scenario: 디스크·NIC 붙이기용 포트

- **WHEN** 메모리와 vCPU 상한이 켤 때 값과 같고 실행 중 붙이기용 PCIe 포트만 있다
- **THEN** 켠다

### Requirement: 기밀 VM은 상태 없는 펌웨어 하나로 켠다

노드는 기밀 VM을 찾은 펌웨어 파일 하나를 `-bios`로 올려 켜고, UEFI 변수 파일을 만들거나 다른 노드에서 가져오지 않아야 한다(SHALL).

#### Scenario: 켜기

- **WHEN** SEV-SNP 노드에서 UEFI 기밀 VM을 켠다
- **THEN** QEMU 인자에 `-bios <펌웨어 경로>`가 있고 `pflash`가 없다
- **AND** VM의 UEFI 변수 파일이 생기지 않는다

#### Scenario: 다른 노드의 변수 기록

- **GIVEN** 기밀로 바꾸기 전에 다른 노드에서 돌아 `status.firmware_node`가 그 노드다
- **WHEN** 이 노드에서 기밀 VM으로 켠다
- **THEN** 변수 파일을 받아 오지 않고 `status.firmware_node`도 바꾸지 않는다

### Requirement: 기밀 VM의 QEMU는 메모리를 숨기는 구성으로 뜬다

노드는 기밀 VM의 QEMU에 그 기술의 기밀 객체를 달고, 게스트 메모리를 memfd 백엔드로 두며, 모든 virtio 장치에 `iommu_platform=on`을 붙이고, SMM과 메모리 합치기와 풍선
장치를 쓰지 않아야 한다(SHALL).

#### Scenario: SEV-SNP

- **WHEN** 디스크, NIC, 게스트 에이전트가 있는 4096 MiB SEV-SNP VM을 켠다
- **THEN** `-machine`에 `smm=off`, `mem-merge=off`, `confidential-guest-support=cvm0`이 있고, 메모리는 `memory-backend-memfd`, 객체는 정책 `0x30000`의
  `sev-snp-guest`다
- **AND** virtio 디스크·NIC·직렬 장치가 모두 `iommu_platform=on`이고, 노드가 빈 메모리 돌려주기를 켰어도 풍선 장치가 없다

#### Scenario: TDX

- **WHEN** 같은 VM을 `tdx`로 켠다
- **THEN** `-machine`에 `kernel-irqchip=split`이 더 있고 객체는 `sept-ve-disable`을 켠 `tdx-guest`다

#### Scenario: vNUMA

- **WHEN** 게스트 노드가 둘인 기밀 VM을 켠다
- **THEN** 게스트 노드마다 memfd 백엔드 하나가 있고 호스트 노드에 묶지 않는다

### Requirement: 켠 뒤 붙이는 virtio 장치도 IOMMU 뒤에 둔다

노드는 켤 때 남긴 증명 재료 기록이 있는 기밀 VM에 virtio 디스크나 virtio NIC를 실행 중에 붙일 때 `iommu_platform`을 켜야 한다(SHALL).

#### Scenario: 실행 중 디스크 붙이기

- **GIVEN** 노드가 이 VM을 기밀로 켜 증명 재료 기록을 남겼다
- **WHEN** virtio 디스크나 virtio NIC를 붙인다
- **THEN** `device_add`에 `iommu_platform: true`가 들어간다
- **AND** SCSI 디스크에는 넣지 않는다(켤 때 단 컨트롤러가 이미 IOMMU 뒤에 있다)

### Requirement: 증명 보고서에 VM을 가리키는 값을 넣는다

노드는 기밀 VM을 켤 때 고정 이름 `orbivisor/cvm/v1`과 VM id로 셈한 값을 SEV-SNP는 SHA-256으로 `host-data`에, TDX는 SHA-384로 `mrconfigid`에 넣어야 한다(SHALL).

#### Scenario: 같은 VM

- **WHEN** 같은 VM을 껐다 켜거나 다른 노드에서 켠다
- **THEN** 값이 같다(SEV-SNP 32바이트, TDX 48바이트)

#### Scenario: 다른 VM

- **WHEN** id가 다른 VM을 켠다
- **THEN** 값이 다르다

### Requirement: 켠 노드가 견줄 값을 VM 상태에 남긴다

노드는 기밀 VM을 켠 뒤 `status.confidential`에 기술, 켠 노드와 시각, 예상 측정값 `measurement`, `host_data`, 펌웨어 SHA-256, vCPU 수를 쓰고 VM이 꺼지면 지워야 한다(SHALL).

#### Scenario: SEV-SNP VM을 켠다

- **WHEN** SEV-SNP VM을 켠다
- **THEN** `status.confidential`에 그 값들과 `cpu_sig`, `policy`(`0x30000`), `verified`가 있고 `node`는 켠 노드다
- **AND** `host_data`는 SEV-SNP의 `HOST_DATA`이며, TDX VM이면 `MRCONFIGID` 값이고 `cpu_sig`·`policy`·`verified`가 없다

#### Scenario: 끈다

- **WHEN** 그 VM을 끈다
- **THEN** `status.confidential`이 없다

#### Scenario: orbivisord를 다시 시작한다

- **GIVEN** 기밀 VM의 QEMU가 도는 채로 orbivisord만 다시 시작했다
- **WHEN** 노드가 그 VM에 다시 붙는다
- **THEN** 켤 때 남긴 기록에서 같은 값을 쓴다

#### Scenario: 보통 VM

- **WHEN** 기밀이 아닌 VM을 켠다
- **THEN** `status.confidential`이 없다

### Requirement: 예상 측정값은 펌웨어 표로 셈한다

노드는 `measurement`를 SEV-SNP면 펌웨어 표와 vCPU 수와 CPU 서명으로 셈한 launch digest로, TDX면 펌웨어 표로 셈한 MRTD로 내야 한다(SHALL).

#### Scenario: SEV-SNP의 vCPU 수

- **WHEN** 같은 펌웨어와 CPU 서명으로 vCPU 1개와 4개의 값을 셈한다
- **THEN** 두 값은 다르고 각각 참조 도구 `sev-snp-measure`의 값과 같다

#### Scenario: TDX

- **WHEN** TDX 펌웨어의 값을 셈한다
- **THEN** 참조 도구 `dstack-mr`의 한 번에 재는 셈과 같다

### Requirement: 측정값을 셈하지 못해도 VM을 켠다

노드는 펌웨어를 읽지 못하거나 펌웨어 표가 없어 `measurement`를 셈하지 못하면 그 값을 빈 문자열로 두고 VM은 그대로 돌게 해야 한다(SHALL).

#### Scenario: 표가 없는 펌웨어

- **WHEN** SEV-SNP 표가 없는 펌웨어로 켰다
- **THEN** `measurement`는 빈 문자열이고 `host_data`, 펌웨어 SHA-256, vCPU 수는 채워지며 노드 로그에 경고가 남는다

#### Scenario: 펌웨어를 읽지 못한다

- **WHEN** QEMU가 뜬 뒤 노드가 펌웨어 파일을 읽지 못한다
- **THEN** `measurement`와 `firmware_sha256`이 모두 빈 문자열이고 VM은 그대로 돈다

### Requirement: SEV-SNP로 켜졌는지 QEMU에 묻는다

노드는 SEV-SNP VM을 켠 뒤 QMP `query-sev`의 답이 `sev-snp`이고 `running`일 때만 `status.confidential.verified`를 `true`로 써야 한다(SHALL).

#### Scenario: 답이 다르다

- **WHEN** 답의 종류가 `sev-es`이거나 상태가 `launch-update`이거나, 답이 오지 않는다
- **THEN** `verified`는 `false`이고 VM은 그대로 돈다

#### Scenario: TDX

- **WHEN** TDX VM을 켠다
- **THEN** 물을 명령이 없어 `verified` 칸이 없다

### Requirement: CLI는 켠 기밀 VM의 증명 재료를 그대로 보인다

CLI는 `vm attestation <VM>`으로 `status.confidential`의 값을 한 줄에 하나씩, `-o json`이면 그 객체 그대로 출력하고, 값이 없으면 오류로 끝나야 한다(SHALL).

#### Scenario: SEV-SNP VM

- **WHEN** 켠 SEV-SNP VM에 `vm attestation`을 부른다
- **THEN** `tech`, `node`(이름), `started`, `measurement`, `host data`, `firmware sha256`, `vcpus`, `cpu signature`, `policy`, `verified` 차례로 나온다

#### Scenario: TDX VM

- **WHEN** `measurement`를 셈하지 못한 TDX VM에 부른다
- **THEN** `measurement: not computed`, `verified: unknown`이고 `cpu signature`와 `policy` 줄이 없다

#### Scenario: 값이 없다

- **WHEN** 기밀이 아닌 VM이나 켜지 않은 기밀 VM에 부른다
- **THEN** 각각 `is not a confidential VM`, `has no attestation values yet; they are computed when it starts`로 끝난다

### Requirement: CLI는 기밀 기술을 고르고 상태를 줄로 보인다

CLI는 `vm create`와 `vm set`의 `--confidential`로 `sev-snp`나 `tdx`를 넣고 `off`로 빼며, `vm get`과 `node get`에 `confidential:` 줄을 보여야 한다(SHALL).

#### Scenario: 끄기

- **WHEN** `vm set web --confidential off`를 부른다
- **THEN** 보내는 스펙에서 `confidential`이 빠진다

#### Scenario: VM의 줄

- **WHEN** 켠 SEV-SNP VM과 꺼진 TDX VM에 `vm get`을 부른다
- **THEN** 앞은 `confidential: SEV-SNP on node cvm2 (verified yes)`와 측정값·`host data`·펌웨어 해시 줄이고, 뒤는
  `confidential: TDX (values are computed when it starts)` 한 줄이다

#### Scenario: 노드의 줄

- **WHEN** 능력을 알린 노드에 `node get`을 부른다
- **THEN** `confidential: SEV-SNP ready (slots 509) · TDX unsupported`처럼 나오고, `disabled`는 까닭을, quote 서비스 없는 TDX `ready`는 `no quote service`를 덧붙인다
- **AND** 능력을 알리지 않은 노드에는 줄이 없다

### Requirement: 웹은 준비된 기술만 고르게 하고 맞지 않는 칸을 맞춰 잠근다

웹의 VM 보안 칸은 모든 노드가 `confidential-vm`을 알릴 때 `ready`인 노드가 있는 기술만 고르게 하고, 고르면 함께 쓸 수 없는 칸을 기밀 VM에 맞는 값으로 바꾸어 끌 때까지
잠가야 한다(SHALL).

#### Scenario: 고를 수 있는 기술이 없다

- **WHEN** 어느 노드도 두 기술 가운데 하나도 `ready`가 아니다
- **THEN** 두 항목 모두 고를 수 없고 준비된 노드가 없다는 안내가 보인다
- **AND** 이미 고른 기술은 준비된 노드가 없어져도 고를 수 있는 채로 남는다

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** `confidential-vm`을 알리지 않은 노드가 하나 있다
- **WHEN** VM 만들기의 고급 설정을 연다
- **THEN** 기밀 VM 칸이 보이지 않는다
- **AND** 이미 기밀인 VM을 고칠 때는 보인다

#### Scenario: 새 VM에서 고른다

- **GIVEN** SEV-SNP가 `ready`인 노드가 있고 키 공급자가 있으며, TPM을 켜고 최대 vCPU에 8을 넣었다
- **WHEN** VM 만들기에서 SEV-SNP를 고른다
- **THEN** TPM은 꺼지고 최대 vCPU는 비며 두 칸과 Secure Boot·펌웨어 칸이 잠기고, 바꾼 칸을 알리는 글이 보인다
- **AND** 디스크 암호화가 켜지고 만들기 본문은 `machine: "q35"`, `firmware: "uefi"`, `confidential: "sev-snp"`를 담는다

#### Scenario: GPU를 청구한 새 VM

- **WHEN** VM 만들기에서 GPU를 청구한 뒤 SEV-SNP를 고른다
- **THEN** GPU 청구가 비워진다

#### Scenario: 고치기 화면

- **WHEN** 켜진 VM이나 GPU를 쓰는 VM의 보안 칸을 연다
- **THEN** 기밀 VM 고르기가 잠기고 까닭이 보인다

#### Scenario: 서버가 거절한다

- **WHEN** 서버가 `details.conflicts`가 `["tpm", "gpus", "max_vcpus"]`인 400 `confidential_conflicts`를 준다
- **THEN** 칸 이름을 옮겨 "기밀 VM은 다음을 쓸 수 없습니다: TPM, GPU, vCPU 핫플러그 상한."으로 시작하는 글을 보인다
- **AND** 409 `no_node`의 까닭에 `not_confidential_capable`이나 `confidential_slots_full`이 있으면 할 일을 알리는 글을 덧붙인다

### Requirement: 웹은 기밀 VM을 배지로 알리고 증명 재료를 계산값으로 표시한다

웹은 VM 목록과 상세 머리에 기밀 VM의 기술을 적은 배지를 달고, 상세의 기밀 VM 카드에 켠 VM의 증명 재료를 "계산값 — 실기 검증 전" 표시와 함께 보이며, 꺼진 VM에는
켜면 계산된다고 알려야 한다(SHALL).

#### Scenario: 배지

- **WHEN** `spec.confidential`이 `sev-snp`인 VM이 있는 VM 목록이나 그 VM의 상세를 연다
- **THEN** "기밀(SEV-SNP)" 배지가 보인다(`tdx`면 "기밀(TDX)")

#### Scenario: 켠 VM

- **WHEN** 켠 SEV-SNP VM의 상세를 연다
- **THEN** 측정값을 앞뒤 8자로 줄여 보이고 복사 단추는 전체를 복사하며, "계산값 — 실기 검증 전" 표시가 있다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 기밀 VM의 상세를 연다
- **THEN** "켜면 계산됩니다."가 보이고 `HOST_DATA` 줄은 없다

#### Scenario: 노드의 능력 카드

- **WHEN** 능력을 알린 노드의 개요를 연다
- **THEN** "기밀 컴퓨팅" 카드가 기술마다 상태, 자리 수, 펌웨어, `disabled`의 까닭을 보이고, quote 서비스 없는 TDX `ready`에는 경고를 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 기밀 표시는 기술 이름 하나다 | `crates/orbivisor-types/src/vm.rs::VmSpec` `crates/orbivisor-types/src/cvm.rs::CvmTech` | `crates/orbivisor-types/src/vm.rs::confidential_is_omitted_when_unset_and_round_trips` | 시험 |
| 모든 노드가 기능을 알릴 때만 기밀 VM을 받는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` | `crates/orbivisor-api/tests/confidential.rs::confidential_vm_waits_for_every_node_to_know_confidential_vm` | 시험 |
| 함께 쓸 수 없는 칸은 모두 한꺼번에 알려 거절한다 | `crates/orbivisor-types/src/vm.rs::confidential_conflicts` `crates/orbivisor-api/src/vms.rs::check_confidential` | `crates/orbivisor-types/src/vm.rs::confidential_conflicts_table` `crates/orbivisor-api/tests/confidential.rs::confidential_vm_lists_every_conflict` `crates/orbivisor-types/src/vm.rs::a_vm_without_shares_is_unchanged` | 시험 |
| 새로 고른 기술은 준비된 노드가 있어야 한다 | `crates/orbivisor-api/src/vms.rs::check_confidential` `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` | `crates/orbivisor-api/tests/confidential.rs::confidential_vm_needs_a_node_ready_for_its_technology` | 시험 |
| 기밀 표시는 꺼진 VM에서만 바꾼다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::is_stopped` | `crates/orbivisor-api/tests/confidential.rs::confidential_cannot_change_while_running` | 시험 |
| 노드는 기술마다 처음 빠진 것을 까닭으로 알린다 | `crates/orbivisor-driver/src/cvm.rs::detect` `crates/orbivisor-driver/src/qemu.rs::confidential_caps` `crates/orbivisord/src/member.rs` | `crates/orbivisor-driver/src/cvm.rs::snp_ready_node` `crates/orbivisor-driver/src/cvm.rs::snp_disabled_reasons_follow_the_table_order` `crates/orbivisor-driver/src/cvm.rs::tdx_ready_and_disabled` `crates/orbivisor-driver/src/cvm.rs::cpus_without_the_flags_are_unsupported_and_slots_are_optional` | 시험 (실기 미확인) |
| 노드는 동시에 켤 수 있는 수와 펌웨어를 함께 알린다 | `crates/orbivisor-driver/src/cvm.rs::detect` `crates/orbivisor-driver/src/cvm.rs::support` | `crates/orbivisor-driver/src/cvm.rs::snp_disabled_reasons_follow_the_table_order` `crates/orbivisor-driver/src/cvm.rs::cpus_without_the_flags_are_unsupported_and_slots_are_optional` | 시험 (실기 미확인) |
| 펌웨어는 설정이 먼저고 없으면 QEMU 펌웨어 설명 파일에서 찾는다 | `crates/orbivisor-driver/src/cvm.rs::firmware` `crates/orbivisor-qemu/src/firmware.rs::discover_cvm` `crates/orbivisor-qemu/src/firmware.rs::cvm_firmware` | `crates/orbivisor-driver/src/cvm.rs::snp_firmware_falls_back_to_the_descriptor` `crates/orbivisor-qemu/src/firmware.rs::picks_stateless_confidential_firmware` `crates/orbivisor-qemu/src/firmware.rs::confidential_firmware_follows_the_descriptor_order` | 시험 (실기 미확인) |
| TDX quote 서비스 소켓은 유닉스 소켓 경로만 받는다 | `crates/orbivisord/src/config.rs::qgs_socket` `crates/orbivisor-driver/src/cvm.rs::detect` `crates/orbivisor-qemu/src/cmdline.rs::cvm_launch` | `crates/orbivisord/src/config.rs::confidential_section` `crates/orbivisor-qemu/src/cmdline.rs::tdx_with_a_quote_service_uses_a_json_object` | 시험 (실기 미확인) |
| 노드는 시작할 때 읽은 능력을 노드 상태에 지킨다 | `crates/orbivisord/src/member.rs` `crates/orbivisord/src/bootstrap.rs::register_node` `crates/orbivisord/src/checks.rs` | `crates/orbivisord/src/bootstrap.rs::registration_records_the_confidential_capabilities` `crates/orbivisord/src/checks.rs::the_confidential_capabilities_are_written_again_when_cleared` | 시험 |
| 기밀 VM은 그 기술이 준비되고 자리가 남은 노드에만 놓는다 | `crates/orbivisor-api/src/scheduler.rs::not_confidential` `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/placement.rs::occupied` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::hide_node_reasons` `crates/orbivisor-api/src/tasks/clone.rs::start_node` | `crates/orbivisor-api/src/scheduler.rs::confidential_vm_goes_only_to_ready_nodes_with_free_slots` `crates/orbivisor-api/tests/confidential.rs::confidential_vm_runs_only_on_ready_nodes_with_free_slots` `crates/orbivisor-api/tests/confidential.rs::ha_restarts_a_confidential_vm_only_on_a_ready_node` | 시험 (실기 미확인) |
| 켜는 노드는 기술과 칸을 다시 확인한다 | `crates/orbivisor-qemu/src/cmdline.rs::check_compat` `crates/orbivisor-qemu/src/cmdline.rs::cvm_conflicts` `crates/orbivisor-driver/src/tpm.rs::prepare_state` | `crates/orbivisor-qemu/src/cmdline.rs::confidential_vms_check_the_node_and_the_conflicts` `crates/orbivisor-driver/src/qemu.rs::confidential_vms_launch_with_the_stateless_firmware` | 시험 |
| 기밀 VM은 상태 없는 펌웨어 하나로 켠다 | `crates/orbivisor-qemu/src/cmdline.rs::cvm_launch` `crates/orbivisor-reconciler/src/worker.rs::prepare_firmware` `crates/orbivisor-reconciler/src/worker.rs::own_firmware` | `crates/orbivisor-driver/src/qemu.rs::confidential_vms_launch_with_the_stateless_firmware` `crates/orbivisor-reconciler/tests/firmware.rs::confidential_vms_record_their_launch_and_keep_no_variables` | 시험 (실기 미확인) |
| 기밀 VM의 QEMU는 메모리를 숨기는 구성으로 뜬다 | `crates/orbivisor-qemu/src/cmdline.rs::cvm_launch` `crates/orbivisor-qemu/src/cmdline.rs::numa_args` | `crates/orbivisor-qemu/src/cmdline.rs::sev_snp_vm` `crates/orbivisor-qemu/src/cmdline.rs::tdx_vm` `crates/orbivisor-qemu/src/cmdline.rs::confidential_vnuma_uses_a_memfd_per_node` `crates/orbivisor-qemu/src/cmdline.rs::confidential_scsi_controllers_are_behind_the_iommu` | 시험 (실기 미확인) |
| 켠 뒤 붙이는 virtio 장치도 IOMMU 뒤에 둔다 | `crates/orbivisor-driver/src/qemu.rs::add_disk` `crates/orbivisor-driver/src/qemu.rs::add_nic` | — | 코드 (실기 미확인) |
| 증명 보고서에 VM을 가리키는 값을 넣는다 | `crates/orbivisor-types/src/cvm.rs::host_data` `crates/orbivisor-types/src/cvm.rs::mrconfigid` `crates/orbivisor-reconciler/src/resolve.rs` | `crates/orbivisor-types/src/cvm.rs::host_data_and_mrconfigid_match_fixed_vectors` `crates/orbivisor-reconciler/tests/firmware.rs::confidential_vms_record_their_launch_and_keep_no_variables` | 시험 (실기 미확인) |
| 켠 노드가 견줄 값을 VM 상태에 남긴다 | `crates/orbivisor-driver/src/qemu.rs::record_cvm` `crates/orbivisor-driver/src/qemu.rs::confidential_launch` `crates/orbivisor-driver/src/cvm.rs::launch_status` `crates/orbivisor-reconciler/src/worker.rs::reconcile` | `crates/orbivisor-reconciler/tests/firmware.rs::confidential_vms_record_their_launch_and_keep_no_variables` `crates/orbivisor-reconciler/tests/firmware.rs::ordinary_vms_have_no_confidential_record` `crates/orbivisor-driver/src/cvm.rs::launch_status_records_what_a_verifier_needs` | 시험 (실기 미확인) |
| 예상 측정값은 펌웨어 표로 셈한다 | `crates/orbivisor-qemu/src/cvm_measure.rs::snp_launch_digest` `crates/orbivisor-qemu/src/cvm_measure.rs::tdx_mrtd` | `crates/orbivisor-qemu/src/cvm_measure.rs::snp_launch_digest_matches_sev_snp_measure` `crates/orbivisor-qemu/src/cvm_measure.rs::tdx_mrtd_matches_dstack_mr` | 시험 (실기 미확인) |
| 측정값을 셈하지 못해도 VM을 켠다 | `crates/orbivisor-driver/src/qemu.rs::record_cvm` `crates/orbivisor-driver/src/cvm.rs::launch_status` | — | 코드 |
| SEV-SNP로 켜졌는지 QEMU에 묻는다 | `crates/orbivisor-driver/src/qemu.rs::record_cvm` `crates/orbivisor-driver/src/cvm.rs::snp_running` | `crates/orbivisor-driver/src/cvm.rs::snp_running_reads_query_sev` | 시험 (실기 미확인) |
| CLI는 켠 기밀 VM의 증명 재료를 그대로 보인다 | `crates/orbivisorctl/src/firmware.rs::attestation` `crates/orbivisorctl/src/firmware.rs::attestation_lines` | `crates/orbivisorctl/src/firmware.rs::attestation_lines_list_every_value` | 시험 |
| CLI는 기밀 기술을 고르고 상태를 줄로 보인다 | `crates/orbivisorctl/src/firmware.rs::firmware_update` `crates/orbivisorctl/src/firmware.rs::confidential_lines` `crates/orbivisorctl/src/firmware.rs::node_confidential_line` | `crates/orbivisorctl/src/firmware.rs::firmware_update_sets_and_clears_confidential` `crates/orbivisorctl/src/firmware.rs::firmware_lines_show_the_confidential_bundle` `crates/orbivisorctl/src/firmware.rs::node_confidential_line_shows_each_technology` | 시험 |
| 웹은 준비된 기술만 고르게 하고 맞지 않는 칸을 맞춰 잠근다 | `web/src/vms/form/FirmwareSection.tsx::ConfidentialField` `web/src/vms/confidential.ts::confidentialFields` `web/src/vmBuilder/Advanced.tsx` `web/src/i18n/errors.ts::errorMessage` | `web/src/vmBuilder/Confidential.test.tsx` `web/src/vms/form/SecuritySection.test.tsx` `web/src/vms/confidential.test.ts` `web/src/i18n/i18n.test.ts` | 시험 |
| 웹은 기밀 VM을 배지로 알리고 증명 재료를 계산값으로 표시한다 | `web/src/vms/detail/ConfidentialCard.tsx::ConfidentialCard` `web/src/nodes/NodeConfidentialCard.tsx::NodeConfidentialCard` `web/src/vms/VmListPage.tsx` `web/src/vms/detail/VmHeader.tsx` | `web/src/vms/detail/ConfidentialCard.test.tsx` `web/src/nodes/NodeConfidentialCard.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 기밀 VM의 공유 폴더 제한 조건을 반영했다. 공유를 넣은 경우와 비운 경우의 자료형 시험을 대조했다.

- **계보**: 설계 `docs/superpowers/specs/2026-12-15-confidential-vm-design.md`와 계획 `docs/superpowers/plans/2026-12-15-plan106-confidential-vm.md`(타입·노드 능력·API·웹의 네
  단계). 계획의 실행 기록이 설계와 다르게 만든 곳(C 비트를 CPUID에서 읽기, 충돌 칸 이름, 예약 스냅샷)을 밝힌다.
- **실기 미확인의 근거**: `docs/hcl.md`가 SEV-SNP·TDX를 "미시험"으로 두고, `docs/guide/security.md` 기밀 VM 절과 계획 106이 실기 확인을 남겼으며, 설계 §10.2가 확인할 것(능력·자리·펌웨어 해시,
  켜기, 증명 값 비교, 메모리 가림, HA와 비우기, 자리 한도)을 적었다. 이 흐름에 드는 요구사항 12개에만 붙였다(대장 `U-63`. 같은 하드웨어에서 점검이 내는 결과는
  `security-baseline`의 `U-61`이다). 배치 요구사항은 설계 §10.2의 ⑤·⑦이 HA와 자리 한도를 적어 붙였다. 켠 뒤
  붙이는 장치는 근거가 간접이다: 설계 §10.3의 4번이 virtio의 `iommu_platform=on`을 실기에서 정할 것으로 두지만 실행 중 붙이기를 따로 적지는 않는다. "측정값을 셈하지 못해도 VM을 켠다"는
  실기로 확인하지 못했다고 적은 곳이 없어 붙이지 않았다. 충돌 400과 `confidential_unavailable`은 계획 106이 aarch64 실험실에서 확인했다고 적어 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/security.md` 제약 절과 설계 §2 — 위트니스를 뺀 모든 노드가 기능을 알 때 받는다 — 코드는 위트니스도 센다.
  - 같은 안내서의 노드 준비 절과 설계 §3 — 검사 루프가 바뀌었다고 볼 때도 능력을 쓴다 — 능력은 orbivisord가 시작할 때 한 번만 읽고, 검사 루프는 읽어 둔 값과 저장된 값을 견줄 뿐이다.
  - 같은 절 — x86_64 Linux KVM 노드만 쓴다 — x86_64면 KVM이 아니어도 `unsupported`나 `disabled`(`KVM is not available`)로 쓴다.
  - 설계 §3 — C 비트 자리를 QMP `query-sev-capabilities`로 읽는다 — CPUID 0x8000001F에서 읽고 `reduced-phys-bits`는 1로 고정한다.
  - 켤 수 없는 노드의 오류 문구 — `orbivisorctl node show`를 보라 — 그런 명령은 없고 `node get`이다. `crates/orbivisor-qemu/src/cmdline.rs::CmdlineError`.
  - `docs/guide/security.md` 배치·이동·HA·스냅샷 절과 설계 §6 — 복원도 준비되고 자리가 남은 노드에만 놓는다 — 라이브 복원은 풀과 백업 저장소만 보고 고른 노드에서 바로 켠다(보통 복원은
    켤 때 배치 검사를 받는다). `crates/orbivisor-api/src/tasks/live_restore.rs::begin`.
  - 같은 절 — 내보내기는 디스크라 그대로다 — 내보낸 OVF에는 기밀 설정이 없고, 가져오기는 늘 기밀이 아닌 VM을 만든다. `crates/orbivisor-api/src/vm_imports.rs`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 기밀 표시는 기술 이름 하나다: "모르는 값"의 400(시험은 스펙을 풀지 못하는 것만 본다).
  - 모든 노드가 기능을 알릴 때만 기밀 VM을 받는다: "위트니스 노드", "이 검사보다 먼저 나는 거절".
  - 함께 쓸 수 없는 칸은 모두 한꺼번에 알려 거절한다: "이미 기밀인 VM을 고친다", "칸 검증에 먼저 걸린다", "강화의 조건도 함께 어긴다".
  - 새로 고른 기술은 준비된 노드가 있어야 한다: "기술이 그대로인 고치기", "준비된 노드가 오프라인이다", "디스크 스냅샷으로 되돌린다", "복제와 보통 백업 복원".
  - 기밀 표시는 꺼진 VM에서만 바꾼다: "켜진 VM에 넣는다". "끄면서 뺀다"는 시험이 409만 보고 코드 이름은 보지 않는다.
  - 노드는 기술마다 처음 빠진 것을 까닭으로 알린다: "QEMU에 묻지 못한다", "능력을 알리지 않는 노드"의 위트니스.
  - TDX quote 서비스 소켓은 유닉스 소켓 경로만 받는다: "소켓이 없다"의 `ready`(소켓을 넘기지 않는 것은 명령줄 시험이 본다), "TDX를 모르는 CPU".
  - 기밀 VM은 그 기술이 준비되고 자리가 남은 노드에만 놓는다: "켜면서 복제한다", "자리가 찼다"의 `cluster.read`가 없는 사용자.
  - 켜는 노드는 기술과 칸을 다시 확인한다: "TPM이 남아 있다"(시험은 명령줄만 만들어 TPM 상태를 먼저 보는 차례를 보지 못한다).
  - 켠 노드가 견줄 값을 VM 상태에 남긴다: "orbivisord를 다시 시작한다". 끄는 여러 길 가운데 시험이 보는 것은 보통 끄기뿐이고, 켜진 VM의 값은 가짜 드라이버의 것이다.
  - SEV-SNP로 켜졌는지 QEMU에 묻는다: "답이 오지 않는다", "TDX".
  - CLI는 켠 기밀 VM의 증명 재료를 그대로 보인다: "값이 없다"와 `-o json`.
  - 웹은 준비된 기술만 고르게 하고 맞지 않는 칸을 맞춰 잠근다: "GPU를 청구한 새 VM", 이미 기밀인 VM에 칸이 보이는 것, 이미 고른 기술이 남는 것. 잠기는 칸 가운데 머신·CPU·hugepages·NUMA
    메모리의 잠금도 코드로만 확인했다.
  - 웹은 기밀 VM을 배지로 알리고 증명 재료를 계산값으로 표시한다: "배지".
- **다루지 않는 것**:
  - VM 설정의 일반 검사와 `PUT /vms/{key}`의 나머지 — `vm-config`, 미리 확인의 틀 — `vm-create-check`, VM 만들기 화면의 틀 — `vm-create-wizard`, 켜기 요청에서 노드를 다시 고르는
    차례와 `no_capacity` — `vm-power`, 배치 검사의 공통 틀과 규칙 — `placement-rules`
  - 라이브 마이그레이션의 409 `confidential_live_migration_unsupported` — `live-migration`, 다른 클러스터로 옮기기와 409 `remote_upgrading` — `fleet-move`, 옮겨 받는 쪽의 같은 검사 —
    `fleet-incoming`, 라이브로 옮길 수 없는 VM의 판정과 꺼서 옮기기 — `cold-move`, 비우기의 정책 — `node-maintenance`, 되돌아가기 — `ha-groups`, HA 복구의 차례 — `ha-recovery`, DPM —
    `dpm`, 최적 배치 — `optimal-placement`, 업그레이드의 처리 — `cluster-upgrade`, 진단의 옮기기 막힘 — `diagnose`
  - 메모리 스냅샷과 메모리 되돌리기의 409 `confidential_state_not_savable`, 예약 스냅샷이 디스크만 담는 것 — `vm-snapshots`. 복제와 배포의 나머지 — `templates-clones`(여기서는 기밀
    설정이 어떻게 되는지만 적었다)
  - 백업 복원의 나머지 — `backup-restore`, 라이브 복원 — `live-restore`, 다른 클러스터에서 백업 사본 받기 — `backup-copies`, 복원을 쓰는 복구 점검과 DR — `recovery-checks` `dr-plans` `dr-runs` `dr-failover`,
    내보내기 — `vm-export`, 가져오기 — `vm-import`
  - 기밀 VM의 `mem-merge=off`와 풍선 장치의 노드 설정 — `qemu-isolation`(여기서는 기밀 VM의 QEMU 구성으로만 적었다), 펌웨어 초기화와 UEFI 변수 — `vm-firmware`, 디스크 암호화 —
    `disk-encryption`, 기밀 VM의 직렬 콘솔을 기록하지 않는 것 — `system-logs`
  - 강화 VM이 요구하는 칸과 400 `hardened_requires`(기밀이면 Secure Boot와 TPM을 빼는 것 포함) — `hardened-vm`. 강화와 기밀을 함께 켤 때의 400 `confidential_conflicts`는 여기 것이다.
    호스트의 TPM 증명과 노드의 신뢰 — `host-trust`. 점검 `cvm-support`, `cvm-firmware-same`, `vm-confidential` — `security-baseline`
  - 게스트 보고서의 검증, 디스크 키를 증명 뒤에 내주기 — 만들지 않았다(설계 §11)
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 배포의 덮어쓰기로 충돌하는 기밀 VM이 만들어진다. 지금 동작 — 기밀 VM이나 템플릿을 복제하며 CPU 모델·플래그, hugepages, NUMA 메모리 묶기, GPU 청구를 주거나 상한이 있는
    원본의 vCPU·메모리를 바꾸면 함께 쓸 수 없는 칸을 보지 않고 202로 받는다. 그 VM은 켤 때 노드의 `confidential_conflicts`로 실패하고, 이후의 `PUT`은 400이다. 의심하는 까닭 — API 설명은
    덮어쓰기가 VM 만들기와 같은 검사를 한다고 하고, 만들기는 같은 스펙을 400으로 막는다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::clone_vm`,
    `crates/orbivisor-types/src/template.rs::apply_overrides`.
  - 결함 의심: 라이브 복원이 기밀 기술을 보지 않고 노드를 고른다. 지금 동작 — 그 기술이 준비되지 않았거나 자리가 찬 노드가 골라져도 요청 때 거절이나 경고가 없고, 기술이 없는 노드에서는
    디스크와 VM을 만든 뒤 켜기가 `confidential_unavailable`로 실패한다. 의심하는 까닭 — 안내서와 설계 §6은 복원도 거른다고 하고 다른 켜기 길은 먼저 거른다. 앵커 —
    `crates/orbivisor-api/src/backups.rs::restore_store_node`, `crates/orbivisor-api/src/tasks/live_restore.rs::begin`.
  - 결함 의심: 백업 복원이 기능 `confidential-vm`을 보지 않는다(대장 `Q-882`, `hardened-vm`도 같다). 지금 동작 — 그 기능을 모르는 노드가 있어도 기밀 표시가 든 VM을 저장한다. 의심하는 까닭 — 같은
    함수가 TPM과 게스트 에이전트는 옛 노드가 스펙을 풀지 못한다는 까닭으로 409 `cluster_upgrading`으로 막고, `VmSpec`은 모르는 칸을 거절한다. 앵커 —
    `crates/orbivisor-api/src/backups.rs::start_restore`. 다른 클러스터의 사본 받기는 앞의 `require_current`가 버전이 낮은 노드를 막아, 버전은 같고 기능 목록이 다른 때만 남는다(대장 `Q-918`).
  - 의문: 펌웨어 파일을 바꾼 뒤 orbivisord를 다시 시작하지 않으면 노드가 알리는 `firmware_sha256`은 옛 값이고, 켠 VM의 `measurement`와 `firmware_sha256`은 새 파일의 값이다. 능력을 한 번만 읽는
    다른 칸(`firmware_caps`)과 같은 길이라 의도로 보이지만, 점검 `cvm-firmware-same`이 옛 해시로 판단한다. 앵커 — `crates/orbivisor-driver/src/qemu.rs::confidential_caps`.
  - 의문: 증명 재료 기록을 쓰지 못하거나 QEMU가 돌기 시작한 직후 orbivisord가 죽어 기록이 없으면, `status.confidential`이 비고 그 뒤 붙이는 virtio 장치에 `iommu_platform`이 붙지 않는다.
    게스트가 그 장치를 거절하는지는 확인하지 못했다. 앵커 — `crates/orbivisor-driver/src/qemu.rs::record_cvm`.
  - 의문: 자리 셈은 `spec.power`가 `running`인 VM만 센다. 끄는 중이라 QEMU가 아직 도는 VM의 자리는 비었다고 본다. 앵커 — `crates/orbivisor-api/src/placement.rs::occupied`.
  - 의문: 자리는 요청을 받은 노드의 목록으로만 세고 저장소가 쓸 때 다시 세지 않는다. 두 노드의 API가 거의 함께 기밀 VM을 켜면 자리보다 많이 놓일 수 있다. 앵커 —
    `crates/orbivisor-api/src/scheduler.rs::not_confidential`.
  - 이미 대장에 있는 것: 펌웨어 초기화로 기밀 VM에 `secure_boot: true`가 들어가는 것은 `Q-261`(그 VM은 `PUT`으로 켜면 400, 켜기 동작으로 켜면 노드의 다시 확인에 걸린다), 풍선 장치의 기록이
    실제와 다른 것은 `Q-323`. CLI가 강화한 기밀 VM에 TPM과 Secure Boot를 켜 보내는 결함 의심은 `hardened-vm`에 적혀 있다(`Q-914`).
    노드를 정해 켜는 요청의 409 `no_node`가 노드를 볼 수 없는 사용자에게도 노드 이름과 까닭을 주는 것은 `Q-553`이다.
