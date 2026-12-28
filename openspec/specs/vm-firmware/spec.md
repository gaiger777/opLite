# vm-firmware

> 기준 main `834cb920` (2026-12-28) · 도메인 compute · 계보 계획 21, 59, 177 · 안내서 `docs/guide/vms.md#vtpm과-secure-boot`, `docs/guide/ft.md`

## Purpose

VM 펌웨어는 UEFI 변수(부팅 항목과 Secure Boot 키), VM마다 하나인 vTPM(TPM 2.0), Secure Boot를 다룬다. 이 파일들은 노드 로컬에 있고
클러스터에는 위치·해시·초기화 회차만 두므로, VM이 노드를 옮겨 다녀도 지금 것으로 켜고 낡은 것은 쓰지 않게 한다. Windows 11이나
BitLocker·LUKS 봉인을 쓰는 VM의 운영자가 API·CLI·웹으로 켜고 끄고 초기화한다.

이 문서에서 이중화(FT) 편집 제한은 `spec.ft`가 있거나 `status.ft`에 진행 중인 짝(`seeding`·`protected`), 보조 노드, 사본 또는 합칠 덧씌움이 남은 동안 적용된다. UEFI 변수 검사보다 이 제한을 먼저 확인한다.

## Requirements

### Requirement: 초기화는 설정 권한으로 받아 Task로 한다

API는 `vm.config` 권한이 있는 사람의 `POST /vms/{key}/firmware/reset`을 받으면 Task `vm-firmware-reset`을 만들어 202로 답하고 고른 것을 감사
로그에 남겨야 한다(SHALL).

#### Scenario: 둘 다 초기화

- **GIVEN** 꺼진 vTPM VM `win`의 `firmware_node`가 이 노드다
- **WHEN** `{"uefi_vars": true, "tpm": true}`를 보낸다
- **THEN** 202이고 `spec.op.kind`는 `vm-firmware-reset`, `spec.node`는 이 노드다
- **AND** 감사 로그의 설명은 `vm firmware reset win (uefi vars, tpm)`이다

#### Scenario: 권한이 없다

- **WHEN** `viewer` 역할의 사용자가 초기화를 부른다
- **THEN** 403이다

### Requirement: 초기화 요청은 지울 것을 적는다

API는 `uefi_vars`와 `tpm`이 모두 거짓이거나, `uefi_vars` 없이 `secure_boot`를 주거나, 모르는 칸이 있으면 400으로 거절해야 한다(SHALL).

#### Scenario: 고른 것이 없다

- **WHEN** `{}`를 보낸다
- **THEN** 400이다

#### Scenario: Secure Boot만 바꾸려 한다

- **WHEN** `{"tpm": true, "secure_boot": true}`를 보낸다
- **THEN** 400이다

### Requirement: 꺼져 있고 자리 잡은 VM만 초기화한다

API와 실행기는 VM이 꺼져 있지 않으면 초기화를 거절하고, API는 전원·마이그레이션·스냅샷(찍기·되돌리기)·`vm-clone`·`vm-backup`·`vm-export`
Task나 라이브 복원이 걸린 VM의 초기화를 409로 거절해야 한다(SHALL).

#### Scenario: 켜진 VM

- **WHEN** 실행 중인 VM의 초기화를 부른다
- **THEN** 409 `vm_running`이다

#### Scenario: Task가 도는 때에 VM이 켜져 있다

- **WHEN** 켜진 VM을 대상으로 한 `vm-firmware-reset` Task가 돈다
- **THEN** Task는 `is running`이 든 오류로 실패하고 `firmware_epoch`는 그대로다

#### Scenario: 다른 작업이 걸려 있다

- **WHEN** 백업 Task가 끝나지 않은 꺼진 VM의 초기화를 부른다
- **THEN** 409 `vm_busy`다(내보내기 Task면 `vm_exporting`, 라이브 복원이면 `vm_restoring`)

#### Scenario: 컨테이너와 도구 설치 중인 VM

- **WHEN** 다른 조건이 맞는 컨테이너 또는 `vm-template-tools`가 끝나지 않은 꺼진 VM에 펌웨어 초기화 요청을 보낸다
- **THEN** 컨테이너는 409 `container_unsupported`, 도구 설치 중인 VM은 409 `vm_busy`다

### Requirement: 초기화는 UEFI 변수를 가진 노드에서 돈다

API는 초기화 Task를 온라인인 `firmware_node`에 맡기고, 그 노드가 없거나 오프라인이면 `spec.node`, `status.node`, 첫 디스크의 노드, 요청을 받은
노드 차례로 처음 있는 것에 맡기되, 오프라인일 때 TPM만 또는 vTPM VM의 변수만 초기화하는 요청은 409 `node_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 변수나 TPM 하나만

- **GIVEN** vTPM VM의 `firmware_node`가 오프라인인 `node2`다
- **WHEN** `{"uefi_vars": true}` 또는 `{"tpm": true}`로 초기화를 부른다
- **THEN** 409 `node_unavailable`이고 메시지에 `node2`가 있다

#### Scenario: 둘 다

- **GIVEN** 같은 VM에 `spec.node`와 `status.node`가 없고 디스크도 없다
- **WHEN** `{"uefi_vars": true, "tpm": true}`를 보낸다
- **THEN** 202이고 Task는 요청을 받은 노드에서 돈다. 끝나면 `firmware_node`와 `tpm_sha256`이 비어 있다

#### Scenario: 켠 적 없는 VM의 디스크가 다른 노드에 있다

- **GIVEN** `firmware_node`·`spec.node`·`status.node`가 없고 첫 디스크의 볼륨이 노드 로컬 풀의 `node2`에 있다
- **WHEN** `node1`에 초기화를 부른다
- **THEN** 202이고 Task의 `spec.node`는 `node2`다

### Requirement: 초기화는 회차를 올리고 고른 것만 버린다

실행기는 초기화마다 `status.firmware_epoch`를 1 올린 뒤 이 노드에서 고른 파일과 그 기록을 지우고, 고르지 않은 지금 것은 남겨야 한다(SHALL).

#### Scenario: 변수만

- **GIVEN** `firmware_epoch`가 1이고 이 노드가 변수와 TPM 상태를 가졌다
- **WHEN** 변수만 초기화한다
- **THEN** `firmware_epoch`는 2, `firmware_node`는 빈 값이고 변수 파일이 없다
- **AND** TPM 상태 파일, `tpm_sha256`, `tpm_node`, `firmware_copies`는 그대로다

#### Scenario: TPM만

- **WHEN** `firmware_node`인 노드에서 TPM만 초기화한다
- **THEN** TPM 디렉터리가 사라지고 `tpm_sha256`·`tpm_node`·`firmware_copies`가 비며, 변수 파일과 `firmware_node`는 남는다

#### Scenario: 앞 초기화를 놓친 노드의 변수

- **GIVEN** VM의 회차는 1인데 이 노드에는 회차 0의 변수가 남아 있다
- **WHEN** TPM만 초기화한다
- **THEN** 그 변수도 지운다

### Requirement: 초기화는 다른 노드에 남은 옛 파일도 지운다

실행기는 초기화한 뒤 위트니스가 아닌 다른 온라인 노드 모두에 회차가 다른 옛 파일을 지우라고 알리고, 닿지 않는 노드가 있어도 Task를
성공으로 끝내야 한다(SHALL).

#### Scenario: 사본을 가진 노드

- **GIVEN** 노드 `b`에 초기화 전 TPM 상태의 사본이 있다
- **WHEN** TPM을 초기화한다
- **THEN** `b`는 자기 회차가 새 회차와 다르므로 그 TPM 상태를 지운다
- **AND** `b`에서 그 VM의 QEMU가 돌면 거절한다

### Requirement: Secure Boot는 꺼져 있고 UEFI 변수가 없을 때만 바로 바꾼다

API는 `PUT /vms/{key}`로 `secure_boot`를 바꿀 때 이중화 편집 검사를 통과하고 VM이 꺼져 있으며 `status.firmware_node`가 없을 때만 변경을 받아야 한다(SHALL).

#### Scenario: 한 번 켠 VM

- **GIVEN** 이중화 편집 제한이 없는 꺼진 VM `win`에 `firmware_node`가 있다
- **WHEN** `secure_boot`를 `true`로 바꾼다
- **THEN** 409 `firmware_reset_required`이고 메시지에 `--secure-boot on --reset-uefi-vars`가 있다

#### Scenario: 켠 적 없는 VM

- **WHEN** 이중화 편집 제한과 `firmware_node`가 없는 꺼진 VM의 `secure_boot`를 바꾼다
- **THEN** 200이다

#### Scenario: 실행 중인 VM

- **GIVEN** 이중화 편집 제한이 없는 UEFI VM이 실행 중이다
- **WHEN** `secure_boot`를 `false`에서 `true`로 바꾼다
- **THEN** UEFI 변수 유무를 검사하기 전에 409 `vm_running`으로 거절한다

#### Scenario: 이중화 중 Secure Boot 변경

- **GIVEN** `spec.ft`가 있는 UEFI VM에서 `secure_boot` 변경에 필요한 기능과 스펙 검증 조건을 갖췄다
- **WHEN** `PUT /vms/{key}`로 `secure_boot`만 `true`로 바꾼다
- **THEN** 409 `ft_active`이고 실행 상태나 `firmware_node` 유무에 따른 검사는 하지 않는다

### Requirement: 변수가 있는 VM의 Secure Boot는 초기화와 함께 바꾼다

실행기는 초기화 요청에 지금과 다른 `secure_boot`가 있으면 UEFI 변수를 초기화하는 같은 Task에서 VM 스펙의 `secure_boot`도 바꿔야 한다(SHALL).

#### Scenario: 켜기

- **WHEN** `{"uefi_vars": true, "secure_boot": true}`를 보낸다
- **THEN** 202 때의 스펙은 그대로이고, Task가 끝나면 `secure_boot`가 `true`, `firmware_node`가 빈 값이다
- **AND** 감사 로그의 설명은 `vm firmware reset win (uefi vars, secure boot on)`이다

#### Scenario: BIOS VM

- **WHEN** 펌웨어가 `bios`인 VM에 같은 요청을 보낸다
- **THEN** 400이고 Task를 만들지 않는다

### Requirement: vTPM과 Secure Boot는 UEFI VM만 쓴다

VM 스펙 검사는 펌웨어가 `uefi`가 아닌 VM의 `tpm`과 `secure_boot`를 거절해야 한다(SHALL).

#### Scenario: BIOS VM의 TPM

- **WHEN** `firmware`가 `bios`이고 `tpm`이 `true`인 스펙을 검사한다
- **THEN** `tpm needs UEFI firmware` 오류다(`secure_boot`면 `secure_boot needs UEFI firmware`)

### Requirement: 모든 노드가 기능을 알릴 때만 쓴다

API는 `vtpm`을 알리지 않은 노드가 하나라도 있으면 `tpm`이나 `secure_boot`가 켜진 VM 스펙 쓰기와 초기화를 409 `cluster_upgrading`으로 거절해야
한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** `vtpm`을 모르는 노드가 있다
- **WHEN** `tpm: true`로 VM을 만들거나 바꾸거나, 초기화를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 두 칸이 없는 VM의 메모리 바꾸기는 200이다

### Requirement: vTPM은 켤 때 달고 떼며, 떼도 상태를 남긴다

노드는 실행 중에 바뀐 `tpm`을 다음 재시작까지 보류로 두고, `tpm`을 꺼도 TPM 상태 파일과 그 기록을 지우지 않아야 한다(SHALL).

#### Scenario: 실행 중에 켠다

- **WHEN** 실행 중인 VM의 `tpm`을 `true`로 바꾼다
- **THEN** 핫플러그 Task는 성공하고 `status.hardware.pending`에 `tpm`이 있다

#### Scenario: 껐다가 다시 켠다

- **GIVEN** 노드 A가 TPM 상태를 가진 VM을 TPM을 끈 채 노드 B에서 돌렸다
- **WHEN** `tpm`을 다시 켜서 B에서 켠다
- **THEN** `tpm_node`는 A로 남아 있었으므로 A의 상태를 받아 같은 TPM으로 켠다

### Requirement: 노드는 시작할 때 펌웨어 능력을 확인해 알린다

노드는 시작할 때 swtpm을 실제로 한 번 띄워 본 결과와 키가 등록된 Secure Boot 펌웨어 파일의 유무를 `status.firmware_caps`의 `tpm`과
`secure_boot`로 알려야 한다(SHALL).

#### Scenario: swtpm을 쓸 수 없다

- **WHEN** `swtpm`이나 `swtpm_setup`이 없거나, `swtpm socket --print-capabilities`에 `tpm-2.0`이 없거나, QEMU의 `-tpmdev help`에 `emulator`가 없거나, 상태·실행 디렉터리에서 swtpm이 뜨지 않는다
- **THEN** `tpm`은 `false`이고 로그에 `TPM is off on this node:`와 까닭을 남긴다

#### Scenario: AppArmor가 swtpm을 막는다

- **GIVEN** `swtpm`과 `swtpm_setup`이 있지만 AppArmor 프로필이 노드의 상태·실행 디렉터리를 허락하지 않아 swtpm이 뜨지 않는다
- **WHEN** 노드가 시작한다
- **THEN** `tpm`은 `false`이고 로그의 까닭은 `swtpm cannot run with this node's state and run directories (…); on Ubuntu/Debian check the AppArmor include /etc/apparmor.d/abstractions/orbivisor-swtpm`다

#### Scenario: Secure Boot 펌웨어 고르기

- **GIVEN** `/etc/qemu/firmware`와 `/usr/share/qemu/firmware`에 QEMU 펌웨어 descriptor가 있다
- **WHEN** 노드가 시작한다
- **THEN** 기능에 `secure-boot`와 `enrolled-keys`가 있는(x86_64는 `requires-smm`도) raw flash UEFI 펌웨어를 고르고, 같은 이름의 파일은 앞
  디렉터리의 것을 쓴다

#### Scenario: 설정으로 정한 펌웨어

- **WHEN** `[hypervisor]`의 `secure_boot_code`와 `secure_boot_vars` 가운데 하나만 적는다
- **THEN** 설정 오류다(둘 다 적으면 그 파일을 쓴다)

#### Scenario: 설정으로 정한 swtpm

- **WHEN** `[hypervisor]`에 `swtpm`과 `swtpm_setup` 경로를 적는다
- **THEN** 그 실행 파일을 쓴다(적지 않은 것은 `PATH`에서 찾는다)

### Requirement: 능력이 없는 노드에는 놓지 않는다

스케줄러는 `tpm` VM을 `firmware_caps.tpm`이 없는 노드에, `secure_boot` VM을 `firmware_caps.secure_boot`가 없는 노드에 놓지 않아야 한다(SHALL).

#### Scenario: 능력을 알리지 않은 노드

- **GIVEN** 노드 `a`에 `firmware_caps`가 없다
- **WHEN** vTPM VM을 놓을 노드를 고른다
- **THEN** `a`를 `node "a" has no swtpm for the VM's TPM (install swtpm and swtpm-tools)`로 거른다

#### Scenario: 이미 그 노드에 고정된 VM

- **GIVEN** 꺼진 Secure Boot VM의 노드가 Secure Boot 펌웨어가 없는 노드로 정해져 있다
- **WHEN** VM을 켠다
- **THEN** 노드를 다시 고르지 않고, 노드가 켜다 실패해 까닭을 `last_error`에 남긴다

### Requirement: Secure Boot VM은 키가 등록된 변수로 켠다

드라이버는 Secure Boot VM의 변수 파일이 없으면 Secure Boot 펌웨어의 변수 원본에서 만들고, 그 펌웨어가 없는 노드에서는 켜지 않아야 한다(SHALL).

#### Scenario: 처음 켜기

- **WHEN** 변수 파일이 없는 q35 Secure Boot VM을 켠다
- **THEN** 변수는 키가 등록된 원본의 사본이고 QEMU 인자에 `smm=on`과 `driver=cfi.pflash01,property=secure,value=on`이 있다

#### Scenario: 펌웨어가 없는 노드

- **WHEN** Secure Boot 펌웨어가 없는 노드에서 켠다
- **THEN** `this node has no Secure Boot firmware` 오류로 켜지 않는다

### Requirement: swtpm은 VM마다 하나이고 QEMU와 함께 끝난다

드라이버는 vTPM VM의 swtpm을 QEMU보다 먼저 orbivisord에서 떼어 띄우고, QEMU가 끝나거나 뜨지 못하면 그 swtpm도 끝내야 한다(SHALL).

#### Scenario: 장치

- **WHEN** vTPM VM을 켠다
- **THEN** q35는 `tpm-crb`, virt는 `tpm-tis-device`를 다른 장치 뒤에 달아 앞 장치의 인자는 그대로다

#### Scenario: QEMU가 뜨지 못한다

- **WHEN** swtpm이 뜬 뒤 QEMU가 시작하지 못한다
- **THEN** swtpm을 끝내고 TPM 상태 파일은 남긴다

#### Scenario: pid 파일이 다른 프로세스를 가리킨다

- **WHEN** pid 파일의 프로세스 명령줄에 이 VM의 제어 소켓이 없다
- **THEN** 그 프로세스를 죽이지 않는다

#### Scenario: QEMU 없이 남은 swtpm

- **GIVEN** orbivisord가 멈춘 사이 QEMU는 끝나고 swtpm만 남았다
- **WHEN** orbivisord가 다시 시작한다
- **THEN** 그 swtpm을 끝내고 VM의 실행 디렉터리를 지운다

#### Scenario: swtpm이 뜨지 않는다

- **WHEN** swtpm의 제어 소켓이 5초 안에 생기지 않거나 `swtpm_setup`이 60초를 넘긴다
- **THEN** 켜기가 실패하고 QEMU를 띄우지 않는다

### Requirement: 새 TPM은 기록된 상태가 없을 때만 만든다

노드는 `status.tpm_sha256`이 없는 VM을 켤 때만 새 TPM을 만들고, 이 노드에 이미 있는 지금 회차의 상태 파일은 덮어쓰지 않아야 한다(SHALL).

#### Scenario: 처음 켜기

- **WHEN** `tpm_sha256`이 없는 vTPM VM을 켠다
- **THEN** `swtpm_setup`이 0700 디렉터리에 새 상태를 만든다

#### Scenario: 있어야 할 상태가 없다

- **WHEN** 새로 만들지 않기로 한 켜기인데 이 노드에 상태 파일이 없다
- **THEN** 드라이버는 `the TPM state of VM <id> is missing on this node`로 실패한다

#### Scenario: 첫 해시를 기록하기 전에 노드가 죽었다

- **GIVEN** 노드 `a`에서 처음 켠 VM의 `tpm_sha256`이 기록되기 전에 `a`가 죽었다
- **WHEN** 노드 `b`에서 켠다
- **THEN** 기록된 상태가 없으므로 새 TPM으로 켠다

### Requirement: vTPM VM은 지금 TPM 상태로만 켠다

노드는 `tpm_sha256`이 있는 VM을 이 노드의 지금 상태(해시가 `tpm_sha256`과 같거나 이 노드가 `tpm_node`인 파일)로, 없으면 온라인인 `tpm_node`,
온라인인 `firmware_copies` 차례로 받은 상태로 켜고, 얻지 못하면 켜지 않은 채 까닭을 남기고 다시 시도해야 한다(SHALL).

#### Scenario: 기록한 뒤에 바뀐 상태

- **GIVEN** 이 노드가 `tpm_node`이고 이 노드의 TPM 파일 해시가 `tpm_sha256`과 다르다
- **WHEN** 이 노드에서 켠다
- **THEN** 다른 노드에서 받지 않고 그 파일로 켠다

#### Scenario: 상태를 가진 노드가 주지 못한다

- **GIVEN** `tpm_node`는 `a`, 사본은 `b`이고 `a`에서 받기가 실패한다
- **WHEN** 다른 노드에서 켠다
- **THEN** `b`에서 받아 켠다

#### Scenario: 이 노드의 낡은 파일

- **GIVEN** 이 노드는 `firmware_node`이지만 `tpm_node`가 아니고, 이 노드의 TPM 파일 해시가 `tpm_sha256`과 다르다
- **WHEN** 이 노드에서 켠다
- **THEN** 그 파일을 쓰지 않고 `tpm_node`에서 받는다

#### Scenario: 어디서도 얻지 못한다

- **GIVEN** `tpm_node`인 `a`가 오프라인이고 사본이 없다
- **WHEN** 다른 노드에서 켠다
- **THEN** phase는 `starting`에 머물고 `last_error`에 `a`와 `vm firmware reset <VM> --tpm`이 나온다
- **AND** `a`가 돌아오면 켠다

### Requirement: 켜기는 TPM 상태를 얻을 수 있는지 먼저 본다

API는 꺼진 vTPM VM의 동작 `start`에서 켤 노드가 `tpm_node`도 `firmware_copies`의 노드도 아니고 온라인인 `tpm_node`나 사본도 없으면 409
`tpm_state_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 상태를 가진 노드가 오프라인이다

- **GIVEN** `tpm_node`가 오프라인인 `node2`이고 사본이 없으며, VM은 어느 노드에도 고정되지 않아 켤 노드가 `node1`로 정해진다
- **WHEN** `POST /vms/win/actions/start`를 부른다
- **THEN** 409 `tpm_state_unavailable`이고 전원은 `stopped` 그대로다

#### Scenario: 켤 노드에 사본이 있다

- **WHEN** `firmware_copies`에 켤 노드가 있는 채 다시 부른다
- **THEN** 202다

#### Scenario: PUT으로 켠다

- **GIVEN** 앞의 VM에 사본이 없고 켤 노드는 `node1`이다
- **WHEN** `PUT /vms/win`으로 `power`를 `running`으로 바꾼다
- **THEN** 이 409 없이 저장하고, `node1`은 VM을 켜지 않은 채 `last_error`에 까닭을 남기고 다시 본다

### Requirement: UEFI 변수는 받지 못해도 켠다

노드는 꺼진 UEFI VM을 켤 때 변수가 다른 노드에 있으면 받아 오되, 받지 못하면 경고만 남기고 이 노드의 파일이나 원본으로 켜야 한다(SHALL).

#### Scenario: 받기

- **GIVEN** `firmware_node`가 다른 노드다
- **WHEN** 이 노드에서 켠다
- **THEN** 그 노드에서 변수를 받고 `firmware_node`는 이 노드가 된다

#### Scenario: 받지 못한다

- **WHEN** 그 노드가 답하지 않는다
- **THEN** VM은 켜지고 `last_error`는 비어 있으며 `firmware_node`는 이 노드다

#### Scenario: 도는 VM에 다시 붙는다

- **WHEN** orbivisord가 다시 시작해 도는 VM에 붙는다
- **THEN** 변수를 받지 않는다

#### Scenario: 변수를 가진 노드가 오프라인이고 TPM 상태는 받았다

- **GIVEN** `firmware_node`인 `b`는 오프라인이고 TPM 상태는 `a`에서 받았다
- **WHEN** 노드 `c`에서 켠다
- **THEN** 변수도 `a`에서 받는다(`b`가 온라인이면 `b`에서 받는다)

### Requirement: 펌웨어 파일은 확인한 뒤에만 받는다

노드는 다른 노드가 보낸 TPM 상태는 SHA-256이 맞을 때만, UEFI 변수는 크기가 자기 변수 원본과 같을 때만 두고, 어긋나면 지금 파일을 그대로 둬야
한다(SHALL).

#### Scenario: 해시가 다르다

- **WHEN** 받은 TPM 상태의 SHA-256이 기록과 다르다
- **THEN** 버리고 있던 파일을 지킨다. 맞으면 디렉터리 0700, 파일 0600으로 둔다

#### Scenario: 초기화 전의 변수

- **WHEN** 보내는 노드의 회차가 VM의 회차와 다르다
- **THEN** 그 노드는 변수를 주지 않는다

#### Scenario: 지금 것을 가진 노드

- **WHEN** 그 VM이 도는 노드나 `firmware_node`·`tpm_node`인 노드에 사본을 밀어 둔다
- **THEN** 받는 노드가 거절한다

#### Scenario: 너무 큰 TPM 상태

- **WHEN** TPM 상태가 4 MiB보다 크다
- **THEN** 받지 않는다

### Requirement: 회차가 다른 옛 파일로 켜지 않는다

노드는 켤 때 이 노드의 회차가 VM의 `firmware_epoch`와 다르면 받지 않은 UEFI 변수와 지금 것이 아닌 TPM 상태를 지운 뒤 회차를 맞춰야 한다(SHALL).

#### Scenario: 초기화할 때 오프라인이던 노드

- **GIVEN** 이 노드에 회차 0의 변수가 있고 VM의 회차는 1이다
- **WHEN** 이 노드에서 켠다
- **THEN** 옛 변수를 지우고 `firmware.epoch`에 1을 적는다

#### Scenario: 회차 파일을 읽지 못한다

- **WHEN** `firmware.epoch`가 깨졌다
- **THEN** 아무 파일도 지우지 않고 회차만 다시 적는다

### Requirement: 노드는 TPM 상태의 해시를 기록하고 사본을 밀어 둔다

`tpm_node`인 노드는 VM을 켜고 끌 때와 도는 동안 60초마다 상태 파일의 해시를 보고, 바뀌었으면 `tpm_sha256`을 고치고 `firmware_copies`를 비우며,
이 노드가 `firmware_node`이기도 하면 사본이 없는 사본 대상에 UEFI 변수와 함께 밀어 둬야 한다(SHALL).

#### Scenario: 도는 동안 바뀐다

- **GIVEN** 사본 대상이 `b`이고 해시와 사본이 기록돼 있다
- **WHEN** swtpm이 상태 파일을 바꿔 쓴다
- **THEN** 다음 확인에서 `tpm_sha256`이 새 해시가 되고 `b`에 다시 민 뒤 `firmware_copies`는 `b`다

#### Scenario: 밀지 못한다

- **WHEN** 사본 대상 `b`에 밀기가 실패한다
- **THEN** VM은 그대로 돌고 `b`는 `firmware_copies`에 없으며, 60초 뒤의 확인에서 다시 민다

#### Scenario: 로컬 디스크 복제 회차가 끝났다

- **GIVEN** 복제 대상 `g`가 사본 대상인데 `firmware_copies`에 없다
- **WHEN** `g`로 보내는 복제 회차가 끝난다
- **THEN** 바로 `g`에 밀고 `firmware_copies`에 더한다. 밀지 못해도 회차는 성공이다

### Requirement: 사본은 복제 대상과 HA 노드에 셋까지 둔다

노드는 사본 대상을 로컬 디스크 복제 대상, HA VM이면 HA 가능 노드(그룹 우선순위, 이름 차례) 순으로 셋까지 고르고, 오프라인·유지보수·위트니스이거나
TPM 능력이 없는 노드와, HA로 고를 때 `restricted` HA 그룹 밖의 노드는 빼야 한다(SHALL).

#### Scenario: 복제와 HA가 함께 있다

- **GIVEN** 복제 대상 `g`와 HA 가능 노드 `b`, `c`, `d`가 있다
- **WHEN** 사본 대상을 고른다
- **THEN** 사본 대상은 `g`, `b`, `c`다

#### Scenario: `restricted` HA 그룹

- **GIVEN** HA 가능 노드는 `b`, `c`, `d`이고 VM의 HA 그룹에는 우선순위가 높은 차례로 `d`, `c`만 있다
- **WHEN** 그룹이 `restricted`다
- **THEN** 사본 대상은 `d`, `c`다(`restricted`가 아니면 `d`, `c`, `b`)

#### Scenario: 둘 다 아니다

- **WHEN** HA도 복제도 아닌 vTPM VM이다
- **THEN** 사본을 두지 않는다

### Requirement: 지운 VM의 펌웨어 파일을 노드에 남기지 않는다

실행기는 VM이 지워진 것을 보면 이 노드의 `{data_dir}/vm/{id}`를 바로 지우고, 놓친 것은 30분마다 도는 정리가 1시간 넘게 바뀌지 않았고 두 차례
이어 본 것만 지워야 한다(SHALL).

#### Scenario: VM을 지운다

- **WHEN** 꺼진 VM을 지운다
- **THEN** 그 상태 디렉터리가 사라지고 다른 VM의 것은 남는다

#### Scenario: 끝나지 않은 Task가 있다

- **GIVEN** 지운 VM의 id를 대상으로 한 Task가 끝나지 않았다
- **WHEN** 이 노드가 VM이 지워진 것을 본다
- **THEN** 디렉터리를 두고 Task가 끝나면 지운다

#### Scenario: 리더에 닿지 못한다

- **WHEN** 리더 확인 읽기가 네 번 실패한다
- **THEN** 지우지 않고 주기 정리에 맡긴다

#### Scenario: 복구 보류 중이다

- **GIVEN** 클러스터가 복구 보류 중이다
- **WHEN** 주기 정리의 차례가 온다
- **THEN** 아무것도 지우지 않고 앞 차례에 본 후보도 잊는다

### Requirement: 정리는 초기화 전의 TPM 상태를 지운다

실행기의 주기 정리는 이 노드의 회차가 VM의 회차와 다르고 지금 것이 아닌 TPM 상태를 두 차례 이어 보면 지워야 한다(SHALL).

#### Scenario: 초기화할 때 오프라인이던 노드

- **GIVEN** 노드에 초기화 전 TPM 상태가 남아 있고 그 VM은 이 노드에서 돌지 않는다
- **WHEN** 정리가 두 차례 돈다
- **THEN** TPM 상태를 지우고 UEFI 변수는 둔다
- **AND** 이 노드가 `tpm_node`이거나 해시가 `tpm_sha256`과 같은 상태는 지우지 않는다

### Requirement: CLI는 되돌릴 수 없는 초기화를 확인받는다

CLI의 `vm firmware reset`은 `--uefi-vars`와 `--tpm` 가운데 하나 이상을 받고, `--tpm`이면 `--yes`가 없을 때 VM 이름을 치게 하며, `--no-wait`가 없으면
Task가 끝나기를 기다려야 한다(SHALL).

#### Scenario: 터미널이 아니다

- **WHEN** 표준 입력이 터미널이 아닌데 `--yes` 없이 `vm firmware reset win --tpm`을 부른다
- **THEN** 요청을 보내지 않고 `pass --yes to confirm it`이 든 오류로 끝난다

#### Scenario: 이름을 잘못 친다

- **WHEN** 묻는 말에 `yes`를 친다
- **THEN** `cancelled`로 끝난다

#### Scenario: Secure Boot와 함께

- **WHEN** `vm set fw --secure-boot on --reset-uefi-vars`를 부른다
- **THEN** 초기화 요청 하나로 바꾸고 `vm fw: UEFI variables reset, Secure Boot on`을 찍는다

#### Scenario: 도움말 묶음

- **WHEN** 하위 명령 없이 `vm firmware`를 부른다
- **THEN** `reset`이 유일한 하위 명령이다

### Requirement: 웹의 초기화 창은 VM 이름을 입력해야 보낸다

웹 화면은 꺼진 VM에서만 초기화 창을 열고, 지울 것을 고르고 VM 이름을 입력해야 요청을 보내며, Secure Boot를 바꾸면 UEFI 변수 초기화를 함께
골라야 한다(SHALL).

#### Scenario: Secure Boot 끄기

- **WHEN** VM 화면에서 "Secure Boot 끄기"를 누른다
- **THEN** UEFI 변수가 골라진 채 잠기고, 이름을 입력해 확인하면 `{"uefi_vars": true, "secure_boot": false}`를 보낸다

#### Scenario: 켜진 VM

- **WHEN** VM이 실행 중이다
- **THEN** 초기화 단추가 막히고 까닭을 보인다

### Requirement: CLI와 웹은 TPM 상태의 자리와 노드의 능력을 보인다

CLI와 웹 화면은 VM의 TPM 상태를 가진 노드와 사본 노드, 그리고 노드가 알린 `firmware_caps`를 보여야 한다(SHALL).

#### Scenario: CLI의 VM

- **GIVEN** `tpm`을 켠 VM의 `tpm_node`는 `a`, 사본은 `b`다
- **WHEN** `vm get`을 부른다
- **THEN** `tpm: on (state on node a, copies: b)`를 보인다
- **AND** 아직 상태가 없으면 `tpm: on (no state yet; made on first start)`, `tpm`을 껐는데 상태가 남았으면 `tpm: off (state kept on node a)`다

#### Scenario: CLI의 노드

- **GIVEN** 노드의 `firmware_caps`는 `tpm`만 참이다
- **WHEN** `node get`을 부른다
- **THEN** `firmware: tpm yes, secure boot no`를 보인다
- **AND** `node list`의 두 열은 `true`와 `false`이고, 능력을 알리지 않은 노드는 `-`다

#### Scenario: 웹

- **WHEN** VM 화면의 보안 카드와 노드 목록을 연다
- **THEN** 보안 카드는 TPM 상태의 노드, 사본 노드, UEFI 변수의 노드를 이름으로 보인다
- **AND** 노드 목록의 펌웨어 열은 `TPM 예, Secure Boot 아니오` 꼴이고, 능력을 알리지 않은 노드는 "모름"이다

### Requirement: 웹 폼은 쓸 수 없는 펌웨어 칸을 막고 까닭을 보인다

웹의 VM 폼은 펌웨어가 UEFI가 아니거나 고른 노드(자동이면 위트니스가 아닌 모든 노드)에 능력이 없으면 꺼진 TPM·Secure Boot 스위치를 켜지 못하게
막고, VM이 꺼져 있지 않거나 `firmware_node`가 있으면 Secure Boot 스위치를 막으며, 그 까닭을 보여야 한다(SHALL).

#### Scenario: 능력을 알린 노드가 없다

- **GIVEN** 노드를 자동으로 두었고 어느 노드에도 `firmware_caps`가 없다
- **WHEN** VM 고치기의 보안 구획을 연다
- **THEN** 꺼진 TPM과 Secure Boot 스위치가 막히고 TPM을 돌릴 수 있는 노드가 없다고 알린다

#### Scenario: 이미 켠 칸

- **GIVEN** `tpm`을 켠 VM인데 고른 노드에 TPM 능력이 없다
- **WHEN** 보안 구획을 연다
- **THEN** 까닭을 보이되 TPM 스위치는 끌 수 있다

#### Scenario: UEFI 변수가 있는 VM

- **GIVEN** 꺼진 VM에 `firmware_node`가 있다
- **WHEN** 보안 구획을 연다
- **THEN** Secure Boot 스위치가 막히고 VM 화면의 "펌웨어 초기화"에서 바꾸라고 알린다. TPM 스위치는 막지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 초기화는 설정 권한으로 받아 Task로 한다 | `crates/orbivisor-api/src/vm_firmware.rs::reset_firmware` `crates/orbivisor-api/src/vm_firmware.rs::reset_detail` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/vtpm_api.rs::firmware_reset_makes_a_task_for_a_stopped_vm` `crates/orbivisor-api/src/vm_firmware.rs::the_audit_detail_names_what_was_reset` | 시험 |
| 초기화 요청은 지울 것을 적는다 | `crates/orbivisor-api/src/vm_firmware.rs::reset_firmware` `crates/orbivisor-api/src/vm_firmware.rs::FirmwareResetRequest` | `crates/orbivisor-api/tests/vtpm_api.rs::firmware_reset_makes_a_task_for_a_stopped_vm` | 시험 |
| 꺼져 있고 자리 잡은 VM만 초기화한다 | `crates/orbivisor-api/src/vm_firmware.rs::reset_firmware` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/tasks/firmware.rs::reset` `crates/orbivisor-api/src/containers.rs::refuse` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` | `crates/orbivisor-api/tests/vtpm_api.rs::firmware_reset_makes_a_task_for_a_stopped_vm` `crates/orbivisor-api/tests/vtpm_tasks.rs::firmware_reset_bumps_the_epoch_and_removes_this_nodes_files` `crates/orbivisor-api/tests/containers.rs::unsupported_actions_say_so` | 시험 |
| 초기화는 UEFI 변수를 가진 노드에서 돈다 | `crates/orbivisor-api/src/vm_firmware.rs::reset_node` `crates/orbivisor-api/src/snapshots.rs::vm_placement` | `crates/orbivisor-api/tests/vtpm_api.rs::a_vars_only_reset_of_a_tpm_vm_needs_its_node` | 시험 |
| 초기화는 회차를 올리고 고른 것만 버린다 | `crates/orbivisor-api/src/tasks/firmware.rs::reset` `crates/orbivisor-api/src/tasks/firmware.rs::reset_status` `crates/orbivisor-api/src/tasks/firmware.rs::write_reset` | `crates/orbivisor-api/tests/vtpm_tasks.rs::firmware_reset_bumps_the_epoch_and_removes_this_nodes_files` `crates/orbivisor-api/tests/vtpm_tasks.rs::a_reset_also_drops_files_left_from_an_older_reset` `crates/orbivisor-api/src/tasks/firmware.rs::reset_of_the_vars_keeps_the_tpm_holder_and_copies` `crates/orbivisor-api/src/tasks/firmware.rs::reset_of_the_tpm_keeps_the_vars_of_this_node` | 시험 |
| 초기화는 다른 노드에 남은 옛 파일도 지운다 | `crates/orbivisor-api/src/tasks/firmware.rs::purge_elsewhere` `crates/orbivisor-peer/src/server.rs::purge_firmware` `crates/orbivisor-peer/src/firmware.rs::purge` | `crates/orbivisor-api/tests/two_nodes.rs::a_tpm_reset_removes_old_tpm_states_on_other_nodes` `crates/orbivisor-peer/tests/grpc.rs::firmware_purge_removes_old_files_only` | 시험 |
| Secure Boot는 꺼져 있고 UEFI 변수가 없을 때만 바로 바꾼다 | `crates/orbivisor-api/src/vm_firmware.rs::check_secure_boot_change` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/vtpm_api.rs::secure_boot_changes_with_a_reset_of_the_uefi_variables` | 시험 |
| 변수가 있는 VM의 Secure Boot는 초기화와 함께 바꾼다 | `crates/orbivisor-api/src/vm_firmware.rs::reset_firmware` `crates/orbivisor-api/src/tasks/firmware.rs::set_secure_boot` | `crates/orbivisor-api/tests/vtpm_api.rs::secure_boot_changes_with_a_reset_of_the_uefi_variables` `crates/orbivisor-api/src/vm_firmware.rs::the_audit_detail_names_what_was_reset` | 시험 |
| vTPM과 Secure Boot는 UEFI VM만 쓴다 | `crates/orbivisor-types/src/vm.rs::VmSpec::validate` | `crates/orbivisor-types/src/vm.rs::tpm_and_secure_boot_need_uefi` | 시험 |
| 모든 노드가 기능을 알릴 때만 쓴다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vm_firmware.rs::reset_firmware` | `crates/orbivisor-api/tests/vtpm_api.rs::old_nodes_refuse_tpm_secure_boot_and_the_guest_agent` | 시험 |
| vTPM은 켤 때 달고 떼며, 떼도 상태를 남긴다 | `crates/orbivisor-types/src/hotplug.rs::changes` `crates/orbivisor-types/src/firmware.rs::move_firmware_node` | `crates/orbivisor-api/tests/vtpm_api.rs::tpm_and_agent_channel_changes_wait_for_a_restart` `crates/orbivisor-types/src/firmware.rs::moving_the_firmware_node_keeps_the_tpm_holder` | 시험 |
| 노드는 시작할 때 펌웨어 능력을 확인해 알린다 | `crates/orbivisor-driver/src/qemu.rs::firmware_caps` `crates/orbivisor-driver/src/tpm.rs::tpm_check` `crates/orbivisor-qemu/src/firmware.rs::discover` `crates/orbivisor-qemu/src/firmware.rs::secure_boot_pair` `crates/orbivisord/src/config.rs::validate` `crates/orbivisord/src/config.rs::swtpm` | `crates/orbivisor-driver/src/qemu.rs::firmware_caps_read_swtpm_and_the_secure_boot_files` `crates/orbivisor-driver/src/tpm.rs::tpm_capability_needs_both_binaries_and_the_backend` `crates/orbivisor-driver/src/tpm.rs::tpm_check_reads_the_ubuntu_qemu_help_and_explains_failures` `crates/orbivisor-qemu/src/firmware.rs::picks_the_debian_enrolled_firmware` `crates/orbivisor-qemu/src/firmware.rs::earlier_dirs_shadow_and_names_order` `crates/orbivisord/src/config.rs::hypervisor_section_sets_swtpm_and_secure_boot_firmware` | 시험 |
| 능력이 없는 노드에는 놓지 않는다 | `crates/orbivisor-api/src/scheduler.rs::base_fits` | `crates/orbivisor-api/src/scheduler.rs::tpm_and_secure_boot_vms_need_the_node_capabilities` | 시험 |
| Secure Boot VM은 키가 등록된 변수로 켠다 | `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-qemu/src/cmdline.rs::build` | `crates/orbivisor-driver/src/qemu.rs::secure_boot_vars_come_from_the_enrolled_template` `crates/orbivisor-qemu/src/cmdline.rs::secure_boot_uses_smm_and_the_enrolled_firmware` | 시험 |
| swtpm은 VM마다 하나이고 QEMU와 함께 끝난다 | `crates/orbivisor-driver/src/tpm.rs::start` `crates/orbivisor-driver/src/tpm.rs::alive` `crates/orbivisor-driver/src/tpm.rs::terminate` `crates/orbivisor-qemu/src/cmdline.rs::build` | `crates/orbivisor-driver/src/tpm.rs::swtpm_starts_detached_and_ends_with_its_client` `crates/orbivisor-driver/src/tpm.rs::only_the_owner_is_killed` `crates/orbivisor-driver/src/qemu.rs::a_failed_qemu_takes_its_swtpm_down` `crates/orbivisor-driver/src/qemu.rs::restart_stops_a_swtpm_left_without_its_qemu` `crates/orbivisor-qemu/src/cmdline.rs::tpm_goes_after_everything_else` | 시험 |
| 새 TPM은 기록된 상태가 없을 때만 만든다 | `crates/orbivisor-types/src/firmware.rs::tpm_source` `crates/orbivisor-driver/src/tpm.rs::prepare_state` | `crates/orbivisor-reconciler/tests/tpm.rs::a_new_tpm_is_created_only_without_a_recorded_state` `crates/orbivisor-driver/src/tpm.rs::prepare_creates_only_fresh_state` `crates/orbivisor-types/src/firmware.rs::tpm_source_follows_the_start_rules` | 시험 |
| vTPM VM은 지금 TPM 상태로만 켠다 | `crates/orbivisor-types/src/firmware.rs::tpm_source` `crates/orbivisor-types/src/firmware.rs::tpm_unavailable` `crates/orbivisor-reconciler/src/worker.rs::prepare_firmware` | `crates/orbivisor-reconciler/tests/tpm.rs::the_tpm_state_is_fetched_from_the_holder_then_a_copy` `crates/orbivisor-reconciler/tests/tpm.rs::a_stale_tpm_on_the_vars_node_is_replaced_from_the_tpm_node` `crates/orbivisor-reconciler/tests/tpm.rs::a_vm_whose_tpm_state_is_unreachable_waits` `crates/orbivisor-types/src/firmware.rs::tpm_source_follows_the_start_rules` | 시험 |
| 켜기는 TPM 상태를 얻을 수 있는지 먼저 본다 | `crates/orbivisor-api/src/vm_firmware.rs::check_tpm_state` `crates/orbivisor-api/src/vms.rs::start_spec` | `crates/orbivisor-api/tests/vtpm_api.rs::start_refuses_a_tpm_vm_whose_state_no_node_can_give` | 시험 |
| UEFI 변수는 받지 못해도 켠다 | `crates/orbivisor-reconciler/src/worker.rs::fetch_firmware` `crates/orbivisor-reconciler/src/worker.rs::own_firmware` `crates/orbivisor-types/src/firmware.rs::vars_source` | `crates/orbivisor-reconciler/tests/firmware.rs::variables_are_fetched_from_the_node_that_has_them` `crates/orbivisor-reconciler/tests/firmware.rs::failed_fetch_does_not_stop_the_start` `crates/orbivisor-reconciler/tests/firmware.rs::running_vm_is_not_fetched_when_reattached` | 시험 |
| 펌웨어 파일은 확인한 뒤에만 받는다 | `crates/orbivisor-peer/src/firmware.rs::receive_push` `crates/orbivisor-peer/src/server.rs::uefi_vars` `crates/orbivisor-peer/src/server.rs::push_firmware` `crates/orbivisor-api/src/firmware.rs::fetch_tpm` `crates/orbivisor-peer/src/firmware.rs::MAX_TPM_BYTES` | `crates/orbivisor-peer/tests/grpc.rs::tpm_state_is_fetched_only_when_its_hash_matches` `crates/orbivisor-peer/tests/grpc.rs::uefi_vars_are_fetched_from_a_member` `crates/orbivisor-peer/tests/grpc.rs::firmware_copies_are_checked_before_they_are_kept` | 시험 |
| 회차가 다른 옛 파일로 켜지 않는다 | `crates/orbivisor-driver/src/tpm.rs::adopt_firmware_epoch` `crates/orbivisor-driver/src/tpm.rs::prepare_vars` `crates/orbivisor-driver/src/tpm.rs::prepare_state` | `crates/orbivisor-driver/src/tpm.rs::vars_of_an_older_epoch_are_removed` `crates/orbivisor-driver/src/tpm.rs::adopting_a_new_epoch_removes_files_not_received` `crates/orbivisor-driver/src/tpm.rs::an_unreadable_epoch_deletes_nothing` | 시험 |
| 노드는 TPM 상태의 해시를 기록하고 사본을 밀어 둔다 | `crates/orbivisor-reconciler/src/worker.rs::sync_firmware` `crates/orbivisor-reconciler/src/worker.rs::push_copies` `crates/orbivisor-reconciler/src/config.rs::FIRMWARE_SYNC_INTERVAL` `crates/orbivisor-api/src/tasks/firmware.rs::push_replica_copy` | `crates/orbivisor-reconciler/tests/tpm.rs::the_tpm_hash_is_recorded_and_copies_are_pushed` | 시험 |
| 사본은 복제 대상과 HA 노드에 셋까지 둔다 | `crates/orbivisor-types/src/firmware.rs::firmware_copy_nodes` `crates/orbivisor-types/src/firmware.rs::MAX_FIRMWARE_COPIES` | `crates/orbivisor-types/src/firmware.rs::copy_nodes_put_replication_targets_first_then_ha_nodes_by_group` | 시험 |
| 지운 VM의 펌웨어 파일을 노드에 남기지 않는다 | `crates/orbivisor-api/src/tasks/firmware.rs::remove_deleted_state_dir` `crates/orbivisor-api/src/tasks/firmware.rs::sweep_state_dirs` `crates/orbivisor-api/src/tasks/firmware.rs::sweep_state_dirs_every` `crates/orbivisor-api/src/tasks/firmware.rs::STATE_DIR_MIN_AGE` | `crates/orbivisor-api/tests/vtpm_tasks.rs::deleting_a_vm_removes_its_state_directory` `crates/orbivisor-api/tests/vtpm_tasks.rs::state_directories_of_deleted_vms_are_removed` `crates/orbivisor-api/tests/vtpm_tasks.rs::a_deleted_vm_keeps_its_state_directory_while_a_task_targets_it` | 시험 |
| 정리는 초기화 전의 TPM 상태를 지운다 | `crates/orbivisor-api/src/tasks/firmware.rs::sweep_state_dirs` | `crates/orbivisor-api/tests/vtpm_tasks.rs::the_sweep_removes_tpm_states_from_before_a_reset` | 시험 |
| CLI는 되돌릴 수 없는 초기화를 확인받는다 | `crates/orbivisorctl/src/firmware.rs::reset_with_secure_boot` `crates/orbivisorctl/src/firmware.rs::confirmed` `crates/orbivisorctl/src/firmware.rs::reset_parts` | `crates/orbivisorctl/src/firmware.rs::reset_confirmation_and_parts` `crates/orbivisord/tests/vtpm.rs::firmware_and_guest_agent_through_the_cli` | 시험 |
| 웹의 초기화 창은 VM 이름을 입력해야 보낸다 | `web/src/vms/VmFirmware.tsx::FirmwareResetDialog` `web/src/vms/VmFirmware.tsx::VmSecurity` | `web/src/vms/VmFirmware.test.tsx` | 시험 |
| CLI와 웹은 TPM 상태의 자리와 노드의 능력을 보인다 | `crates/orbivisorctl/src/firmware.rs::firmware_lines` `crates/orbivisorctl/src/firmware.rs::node_firmware_line` `crates/orbivisorctl/src/firmware.rs::caps_cell` `web/src/vms/VmFirmware.tsx::VmSecurity` `web/src/nodes/NodesPage.tsx` | `crates/orbivisorctl/src/firmware.rs::firmware_lines_show_tpm_secure_boot_and_agent` `crates/orbivisorctl/src/firmware.rs::node_firmware_caps` `web/src/vms/VmFirmware.test.tsx` `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 웹 폼은 쓸 수 없는 펌웨어 칸을 막고 까닭을 보인다 | `web/src/vms/form/FirmwareSection.tsx::SecuritySection` `web/src/vms/form.ts::firmwareUnavailable` | `web/src/vms/VmFormPage.test.tsx` `web/src/vms/form.test.ts` | 시험 |

## 확인 메모

- **계보**:
  - 계획 21(`docs/superpowers/plans/2026-10-31-plan21-uefi-vars-pool-shared.md`)이 `status.firmware_node`와 UEFI 변수 받아 오기를 만들었다.
  - 설계 `docs/superpowers/specs/2026-11-18-vtpm-secure-boot-guest-agent-design.md`와 계획 59가 vTPM·Secure Boot·초기화 Task·사본·상태 디렉터리
    정리를 만들었다. `status.tpm_node`를 `firmware_node`와 나눈 것과 다른 노드의 옛 파일 지우기는 계획 59의 리뷰에서 더해졌다.
- **실기 확인**: 계획 59는 실제 Ubuntu 게스트의 vTPM·Secure Boot 부팅이 GitHub의 KVM 시험에서 통과했다고 적었다. 이 스펙을 쓰면서 시험을 돌리지는
  않았다.
- **문서와 코드의 차이**:
  - 안내서는 지운 VM의 상태 디렉터리를 주기 정리가 지운다고 한다. 코드는 지우기를 본 바로 뒤 지우고 주기 정리는 놓친 것만 지운다
    (`crates/orbivisor-api/src/tasks/firmware.rs::remove_deleted_state_dir`).
  - 안내서는 초기화의 권한을 `Write` Vm이라 한다. 코드는 `vm.config`다(`crates/orbivisor-api/src/authz_routes.rs::ROUTES`).
  - 안내서는 TPM만 초기화의 409 `node_unavailable`을 TPM VM의 것으로 적는다. 코드는 `firmware_node`가 오프라인이면 TPM 상태가 없는 VM의 TPM만
    초기화도 거절한다(`crates/orbivisor-api/src/vm_firmware.rs::reset_node`).
  - 안내서는 `firmware_node`가 없으면 초기화 Task가 디스크를 가진 노드에서, 설계 §5와 `VmFirmwareReset`의 주석은 요청 노드에서 돈다고 한다. 코드는
    `spec.node`, `status.node`, 첫 디스크의 노드, 요청 노드 차례다(`crates/orbivisor-api/src/snapshots.rs::vm_placement`).
  - 안내서 "한계"는 사본이 60초 시점이라고 한다. 코드는 TPM 해시가 바뀐 때만 다시 밀므로, UEFI 변수만 바뀌면 사본의 변수는 그 앞의 것이다
    (`crates/orbivisor-reconciler/src/worker.rs::sync_firmware`).
  - 안내서의 초기화 거절 목록에는 내보내기 중의 409 `vm_exporting`과 라이브 복원 중의 409 `vm_restoring`이 없다
    (`crates/orbivisor-api/src/snapshots.rs::check_no_export_task`, `crates/orbivisor-api/src/snapshots.rs::check_not_restoring`).
  - 안내서 `docs/guide/vms.md`(vTPM의 "AppArmor")는 postinst가 swtpm 프로필의 local 파일에 include 한 줄을 더하고 purge는 그 줄만 뺀다고 한다.
    설치 스크립트는 include와 새 경로의 규칙 여섯 줄을 더하고 purge가 모두 뺀다(`packaging/deb/postinst::swtpm_apparmor`,
    `packaging/deb/postrm::swtpm_apparmor_purge`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 이중화 중 Secure Boot 변경의 409 `ft_active`와 실행·변수 검사 순서는 코드로 확인했다.
  - 노드는 시작할 때 펌웨어 능력을 확인해 알린다: `swtpm`에 `tpm-2.0`이 없는 때, AppArmor가 실제로 swtpm을 막는 것과 까닭의 AppArmor 부분(시험은 뜨지
    않는 가짜 swtpm으로 까닭의 앞머리만 본다)
  - 꺼져 있고 자리 잡은 VM만 초기화한다: 다른 작업이 걸려 있다
  - 초기화는 UEFI 변수를 가진 노드에서 돈다: 켠 적 없는 VM의 디스크가 다른 노드에 있다
  - 초기화는 다른 노드에 남은 옛 파일도 지운다: 닿지 않는 노드가 있어도 Task가 성공한다는 것(회차 확인과 QEMU가 도는 노드의 거절은 시험이 있다)
  - 능력이 없는 노드에는 놓지 않는다: 이미 그 노드에 고정된 VM(`crates/orbivisord/tests/vtpm.rs`의 시험은 노드가 하나라 다시 고르지 않는 것을 보이지 못한다)
  - swtpm은 VM마다 하나이고 QEMU와 함께 끝난다: swtpm이 뜨지 않는다
  - 켜기는 TPM 상태를 얻을 수 있는지 먼저 본다: PUT으로 켠다. 설계의 스테이지 보고 S5가 이 길은 보지 않고 작업자가 기다린다고 밝혀 의도로 보았다
  - 펌웨어 파일은 확인한 뒤에만 받는다: 지금 것을 가진 노드 가운데 `firmware_node`·`tpm_node`(VM이 도는 노드의 거절은 시험이 있다), 너무 큰 TPM 상태
  - 노드는 TPM 상태의 해시를 기록하고 사본을 밀어 둔다: 밀지 못한다, 로컬 디스크 복제 회차가 끝났다
  - 사본은 복제 대상과 HA 노드에 셋까지 둔다: 유지보수·위트니스 노드를 빼는 것(오프라인과 TPM 능력은 시험이 있다)
  - 지운 VM의 펌웨어 파일을 노드에 남기지 않는다: 리더에 닿지 못한다, 복구 보류 중이다
  - CLI는 되돌릴 수 없는 초기화를 확인받는다: 터미널이 아니다
  - 웹 폼은 쓸 수 없는 펌웨어 칸을 막고 까닭을 보인다: 이미 켠 칸
- **다루지 않는 것**:
  - 이중화 설정과 보호 상태 전환은 `vm-ft`에서 다룬다.
  - 초기화 Task가 끝나지 않은 동안의 켜기·재시작 409 `vm_busy`와 켤 노드 고르기 — `vm-power`
  - 스냅샷의 UEFI 변수·TPM 사본 — `vm-snapshots`. TPM 상태의 암호화와 키 — `disk-encryption`. Task의 줄·시간 제한·재시작 — `tasks`
  - 만들기 기본값과 설정 바꾸기 — `vm-config`. 만들기 전 미리 확인 — `vm-create-check`. 만들기 화면 — `vm-create-wizard`
  - 보류의 일반 규칙 — `vm-hotplug`
  - 죽은 노드의 vTPM VM을 사본 노드에서만 복구하는 것 — `ha-recovery`. 마이그레이션 때 변수·TPM 옮기기 — `live-migration`
  - 복제·배포가 새 TPM을 갖는 것 — `templates-clones`. 백업의 TPM 상태 — `backups`, 복원의 TPM 상태 — `backup-restore`. 다른 클러스터로 옮길 때 받는 노드의 펌웨어 확인 — `fleet-incoming`,
    변수와 TPM 상태를 받는 것 — `fleet-receive`
  - swtpm의 AppArmor 규칙 파일(`packaging/deb/apparmor/orbivisor-swtpm`)과 그것을 넣고 빼는 설치 스크립트 — 맡은 capability가 없다(대장 Q-28). 규칙은
    기본 경로만 열어, `data_dir`·`run_dir`을 바꾼 노드는 손으로 더해야 한다
  - 강화 VM과 기밀 VM의 펌웨어 조건 — `hardened-vm`, `confidential-vm`. 게스트 에이전트 — `guest-agent`
- **남은 의문**:
  - 결함 의심: 펌웨어 초기화로 강화 VM의 Secure Boot를 끌 수 있다. 지금 동작 — `{"uefi_vars": true, "secure_boot": false}`를 보내면 API는
    `VmSpec::validate`(UEFI인지)만 보고 202로 받고, 실행기도 같은 검사만 하고 스펙을 쓴다. `hardened`가 참인데 `secure_boot`가 거짓인 VM이 남는다.
    기밀 VM도 `secure_boot: true`를 받아 저장하고, 그 VM은 QEMU 명령줄을 만들 때 거절되어 켜지지 않는다. 의심하는 까닭 — `PUT`은 같은 바꾸기를
    400 `hardened_requires`(기밀 VM은 `confidential_conflicts`)로 막고, 안내서는 강화 VM에서 이 칸을 끄는 바꾸기도 400이라고 한다. 앵커 —
    `crates/orbivisor-api/src/vm_firmware.rs::reset_firmware`, `crates/orbivisor-api/src/tasks/firmware.rs::set_secure_boot`,
    `crates/orbivisor-api/src/vms.rs::check_hardened`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: Secure Boot를 바꾸는 초기화가 끊기면 `secure_boot`만 바뀐 채 남는다. 지금 동작 — 실행기는 스펙의 `secure_boot`를 먼저 쓰고 그 뒤에 새 회차를
    쓴다. 그 사이 orbivisord가 멈추거나, 600초 제한에 걸리거나, 회차 쓰기가 거절되거나 VM을 다시 읽지 못하면 Task는 실패하고 `secure_boot`를 되돌리지
    않는다. 의심하는 까닭 — `firmware_node`와 회차가 그대로라 다음 켜기가 옛 변수를 쓴다(키 없는 변수면 Secure Boot가 걸리지 않는다). 새 회차를 쓴 뒤에
    끊기면 다음 켜기가 옛 변수를 지우므로 괜찮고, 같은 초기화를 다시 부르면 풀린다. 앵커 — `crates/orbivisor-api/src/tasks/firmware.rs::reset`,
    `crates/orbivisor-api/src/tasks/firmware.rs::write_reset`. 먼저 쓰고 되돌리지 않는 모양은 Q-73과 같지만 고칠 자리가 다르다. 코드로만 확인, 재현하지
    않음.
  - 대장에 뿌리가 같은 항목이 있는 것:
    - Q-204 — VM이 놓인 노드가 온라인인지 보지 않고 Task를 받는다. `firmware_node`와 `spec.node`가 같은 오프라인 노드면 "둘 다" 초기화도 202로 받고, 리더가
      유예 뒤 `node <id> is offline`으로 실패시킨다. 409 `node_unavailable`의 문구는 둘 다 초기화하라고 안내한다. 고칠 자리는
      `crates/orbivisor-api/src/vm_firmware.rs::reset_node`다.
    - Q-162·Q-163·Q-173 — 암호화 전환과 다른 작업이 서로의 끝나지 않은 Task를 보지 않는다. 초기화와 전환도 그렇다. 같은 노드면 VM의 줄이 차례를 지키지만,
      꺼진 채 노드를 옮긴 VM은 두 Task의 노드가 달라 겹칠 수 있다(`crates/orbivisor-api/src/vm_encrypt.rs::check`). 겹친 결과는 끝까지 따라가지 않았다.
  - 이미 대장에 있는 것: 고정된 노드의 켜기가 펌웨어 능력을 보지 않는다(D-163), 암호화 전환 중 TPM 상태와 기록의 어긋남(Q-171), 전환 뒤 다른 노드에
    남는 옛 vTPM 사본(Q-175), VM 지우기가 일부 끝나지 않은 Task를 보지 않는다(Q-164·Q-203 — 초기화 Task도 같다).
