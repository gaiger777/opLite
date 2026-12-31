# vm-export

> 기준 main `419a61f6` (2026-12-30) · 도메인 protection · 계보 계획 72, 103, 177, 194 · 안내서 `docs/guide/vms.md#ova로-내보내기`

## Purpose

VM 내보내기는 꺼진 VM을 VMware 계열 도구가 받는 OVF 패키지(서술자·매니페스트·VMDK 디스크)로 파일 풀에 쓰고, 그 파일들을 OVA 하나로 흘려 내려받게
한다. VM을 다른 가상화 제품으로 옮기거나 클러스터 밖에 두려는 관리자가 API·CLI·웹으로 쓴다. 디스크 전체가 클러스터 밖으로 나가므로 따로 주는
권한 `vm.export`로 다룬다.

## Requirements

### Requirement: 내보내기 요청은 기록과 Task를 함께 만든다

API는 `POST /vms/{key}/export`가 검사를 모두 지나면 단계 `pending`인 kind `vm-export` 리소스와 그것을 쓸 Task `vm-export`를 만들어 202
`{export, task}`로 답하고, Task를 만들지 못하면 만든 리소스를 지워야 한다(SHALL).

#### Scenario: 이름을 준 요청

- **GIVEN** 꺼진 VM `web`과 dir 풀 `local`이 있다
- **WHEN** `{"pool": "local", "name": "web-ova"}`로 `POST /vms/web/export`를 부른다
- **THEN** 202이고 `task.spec.op.kind`는 `vm-export`, `export.name`은 `web-ova`, `export.spec.hw_version`은 14다
- **AND** `export.spec.node`는 파일을 쓸 노드의 id이고, 감사 설명은 `vm export web → pool local`이다

#### Scenario: 이름을 주지 않은 요청

- **WHEN** `{"pool": "local"}`만 보낸다
- **THEN** 이름은 `web-<yyyymmdd-HHMMSS>`(UTC) 꼴이고, VM 이름이 47자를 넘으면 47자까지만 쓴다

#### Scenario: 이름이 겹친다

- **WHEN** 이미 있는 내보내기의 이름으로 부른다
- **THEN** 409 `name_taken`이고 Task를 만들지 않는다

### Requirement: 요청 값은 정해진 꼴만 받는다

API는 내보내기 요청의 `guest_os`가 1~64자의 영문자·숫자·`_`가 아니거나, `hw_version`이 7~21 밖이거나, 이름이 리소스 이름 규칙에 맞지 않거나, 모르는 칸이 있으면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 하드웨어 버전이 범위 밖이다

- **WHEN** `hw_version`을 6으로 보낸다
- **THEN** 400 `invalid_request`다(22도 같다)

#### Scenario: guestId에 빈칸이 있다

- **WHEN** `guest_os`를 `a b`로 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 모르는 칸

- **WHEN** 본문에 `"extra": 1`이 있다
- **THEN** 400 `invalid_request`다

### Requirement: 모든 노드가 기능을 알릴 때만 내보낸다

API는 기능 `vm-export`를 알리지 않은 노드가 하나라도 있으면 권한과 본문의 꼴을 지난 내보내기 요청을 다른 검사에 앞서 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남았다

- **GIVEN** 노드 하나가 `vm-export`를 알리지 않는다
- **WHEN** `{"pool": "local"}`로 `POST /vms/web/export`를 부른다
- **THEN** 409 `cluster_upgrading`이고 내보내기를 만들지 않는다

### Requirement: 만들기에는 VM의 내보내기 권한과 풀의 할당 권한이 든다

API는 내보내기 요청에 그 VM의 `vm.export`를, 대상 풀이 공용 풀이 아니면 그 풀의 `storage.allocate`도 요구해야 한다(SHALL).

#### Scenario: 운영자

- **WHEN** 내장 역할 `operator`만 가진 사용자가 `POST /vms/web/export`를 부른다
- **THEN** 그 역할에 `vm.export`가 없으므로 403이다

#### Scenario: 풀에 할당 권한이 없다

- **GIVEN** 사용자가 `web`의 `vm.export`는 있고 풀 `nfs1`은 읽기만 할 수 있다(공용 풀이 아니다)
- **WHEN** `{"pool": "nfs1"}`로 부른다
- **THEN** 403 `forbidden`이다
- **AND** 풀을 볼 수도 없으면 404다

### Requirement: 내보낸 것은 원본 VM의 권한을 따른다

API는 `GET /vm-exports`와 `GET /vm-exports/{key}`에 내보낸 VM의 `system.read`를, `DELETE /vm-exports/{key}`·`POST /vm-exports/{key}/download-link`·
`GET /vm-exports/{key}/download/{token}`에 그 VM의 `vm.export`를 요구하고, VM이 지워졌으면 루트에서 그 권한을 보아야 한다(SHALL).

#### Scenario: 볼 수 있는 것만 목록에 든다

- **GIVEN** 사용자가 폴더 `/a`의 VM만 볼 수 있고, `/a`의 VM과 `/b`의 VM을 내보낸 것이 하나씩 있다
- **WHEN** `GET /vm-exports`를 부른다
- **THEN** 200이고 `/a`의 VM을 내보낸 것만 온다
- **AND** `/b`의 VM을 내보낸 것을 `GET /vm-exports/{key}`로 읽으면 404다

#### Scenario: 읽기만 있는 사용자

- **GIVEN** 사용자가 `web`의 `system.read`는 있고 `vm.export`는 없다
- **WHEN** `web`을 내보낸 것의 링크를 청하거나 지운다
- **THEN** 403 `forbidden`이다

#### Scenario: 원본 VM을 지웠다

- **GIVEN** `web`을 내보낸 뒤 `web`을 지웠다
- **WHEN** `web`이 있던 폴더에만 권한이 있는 사용자가 그 내보내기를 읽는다
- **THEN** 404다
- **AND** 내보내기와 파일은 남아 있고, 루트의 `vm.export`가 있는 사용자가 내려받고 지울 수 있다

### Requirement: 파일을 둘 수 있는 풀에만 쓴다

API는 대상 풀이 디렉터리·NFS·CephFS 중 어느 것도 아니면 400 `pool_not_file`로, 그런 이름의 풀이 없으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 백업 표시가 없는 CephFS 풀

- **GIVEN** 꺼진 VM `web`과 내보낼 공간이 충분하고 준비된 CephFS 풀 `files`가 있다
- **WHEN** 권한이 있는 사용자가 `POST /vms/web/export`에 `{"pool":"files"}`를 보낸다
- **THEN** `backups`가 꺼져 있어도 202로 내보내기 Task를 받는다

#### Scenario: LVM-thin 풀

- **WHEN** LVM-thin 풀 `thin`으로 내보낸다
- **THEN** 400 `pool_not_file`이다

#### Scenario: 없는 풀

- **WHEN** `{"pool": "nope"}`로 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 꺼지고 자리 잡은 VM만 내보낸다

API와 실행기는 `spec.power`가 `stopped`이고 `status.phase`가 `stopped` 또는 `failed`인 VM(템플릿 포함)만 내보내고, API는 이중화 설정·보조·합칠 쓰기가 남아 있으면
내보내기 Task를 만들 때 409 `ft_active`로 거절해야 한다(SHALL).

#### Scenario: 켜진 VM

- **GIVEN** `web`이 켜져 있다
- **WHEN** `POST /vms/web/export`를 부른다
- **THEN** 409 `vm_running`이다

#### Scenario: 바뀌는 중인 VM

- **WHEN** 전원 Task가 끝나지 않았거나 옮기는 중인 VM과, 라이브 복원 중인 VM을 차례로 내보낸다
- **THEN** 409 `vm_busy`와 409 `vm_restoring`이다

#### Scenario: 요청 뒤 Task가 시작할 때 켜져 있다

- **WHEN** Task `vm-export`가 시작할 때 `web`이 켜져 있다
- **THEN** Task는 `VM "web" is running; stop it to export it`으로 실패하고 내보내기는 `failed`다

#### Scenario: 그 VM의 다른 Task가 끝나지 않았다

- **GIVEN** 꺼진 `web`의 스냅샷·복제·백업이나 다른 내보내기 Task가 끝나지 않았다
- **WHEN** `web`을 내보낸다
- **THEN** 202로 받고, 같은 노드에 맡긴 `web`의 앞 Task가 끝난 뒤에 쓰기 시작한다

#### Scenario: 컨테이너와 도구 설치 중인 VM

- **WHEN** 다른 조건이 맞는 컨테이너 또는 `vm-template-tools`가 끝나지 않은 꺼진 VM에 내보내기 요청을 보낸다
- **THEN** 컨테이너는 409 `container_unsupported`, 도구 설치 중인 VM은 409 `vm_busy`다

#### Scenario: 이중화 설정이 남은 정지 VM

- **GIVEN** `web`은 꺼져 있고 `spec.ft`가 남아 있으며, 전원과 디스크·대상 풀 검사를 통과했다
- **WHEN** `POST /vms/web/export`로 `local` 풀에 내보내기를 요청한다
- **THEN** 409 `ft_active`이고 `vm-export` Task는 생기지 않는다
- **AND** API는 앞서 만든 `pending` 내보내기 리소스의 삭제를 시도한다

### Requirement: 디스크와 풀을 함께 쓰는 노드에서 쓴다

API는 VM에 정해진 노드가 있으면 그 노드를, 없으면 대상 풀과 VM의 모든 디스크를 쓸 수 있는 온라인 노드 가운데 이름이 가장 앞선 노드를 골라 Task를 맡겨야 한다(SHALL).

#### Scenario: 맞는 노드가 없다

- **GIVEN** `web`에 정해진 노드가 없고, 디스크는 `node1`의 로컬 풀에 있으며 대상 풀은 `node2`에만 있다
- **WHEN** 내보낸다
- **THEN** 409 `no_node`다

#### Scenario: 정해진 노드가 대상 풀을 쓰지 못한다

- **GIVEN** `web`이 `node1`에 정해져 있다
- **WHEN** 노드 목록에 `node1`이 없는 풀과, `node1`에서 준비되지 않은 NFS 풀로 차례로 내보낸다
- **THEN** 409 `pool_not_on_node`와 409 `pool_unavailable`이다

#### Scenario: 만드는 중인 디스크

- **WHEN** 디스크 하나가 아직 만드는 중인 볼륨이다
- **THEN** 409 `volume_not_ready`다

### Requirement: 대상 풀에 디스크의 합과 1 GiB가 남아 있어야 한다

API는 고른 노드가 알린 대상 풀의 남은 공간이 디스크마다의 할당 크기(모르면 가상 크기)의 합에 1 GiB를 더한 값보다 적으면 507 `insufficient_storage`로
거절해야 한다(SHALL).

#### Scenario: 자리가 모자라다

- **GIVEN** 디스크 둘의 할당 크기가 4 GiB와 2 GiB이고 풀에 6 GiB가 남았다
- **WHEN** 그 풀로 내보낸다
- **THEN** 507 `insufficient_storage`다

#### Scenario: 남은 공간을 모른다

- **WHEN** 노드가 그 풀의 크기를 아직 알리지 않았다
- **THEN** 이 검사로 거절하지 않고, 쓰다가 자리가 차면 Task가 실패한다

### Requirement: 디스크마다 streamOptimized VMDK 하나를 쓴다

실행기는 VM의 디스크 차례대로 볼륨의 지금 내용을 streamOptimized VMDK `<VM 이름>-disk<번호>.vmdk`로 바꿔 `<풀>/orbivisor-exports/<내보내기 id>/`에 쓰고, 다 쓰지 못한 파일을 그
이름으로 남기지 않아야 한다(SHALL).

#### Scenario: 디스크 둘

- **GIVEN** `web`의 디스크가 `web-root`, `web-data` 차례다
- **WHEN** 내보낸다
- **THEN** `web-disk0.vmdk`는 `web-root`의, `web-disk1.vmdk`는 `web-data`의 내용이다

#### Scenario: VMDK에 적는 값

- **WHEN** `hw_version`을 19로 qcow2나 raw 볼륨을 내보낸다
- **THEN** VMDK의 가상 크기와 내용은 볼륨과 같고, 디스크립터의 `ddb.virtualHWVersion`은 `19`, `ddb.adapterType`은 `lsilogic`이다

#### Scenario: 변환이 실패한다

- **WHEN** `qemu-img`가 도중에 실패한다
- **THEN** 쓰던 `<파일>.part`를 지운다

#### Scenario: 스냅샷이 있는 VM

- **GIVEN** `web`에 스냅샷이 있고 그 뒤에 디스크를 더 썼다
- **WHEN** 내보낸다
- **THEN** VMDK는 지금 내용이고 스냅샷은 내보낸 파일에 없다

#### Scenario: 연결 복제

- **GIVEN** `web`의 디스크가 템플릿 디스크를 기반으로 하는 연결 복제다
- **WHEN** 내보낸다
- **THEN** VMDK는 기반의 데이터까지 합친 온전한 디스크이고 다른 파일을 가리키지 않는다

#### Scenario: 디스크가 없는 VM

- **WHEN** 디스크가 없는 꺼진 VM을 1 GiB 넘게 남은 풀로 내보낸다
- **THEN** 거절하지 않고, `status.files`는 서술자와 매니페스트 둘이다

### Requirement: 암호화 VM의 내보내기는 평문이고 감사에 남긴다

실행기는 암호화 볼륨을 이 노드가 푼 키로 열어 암호화하지 않은 VMDK로 쓰고, API는 암호화 VM을 내보내는 요청의 감사 설명에 `(plaintext export of encrypted VM)`을 붙여야 한다(SHALL).

#### Scenario: 암호화 VM

- **GIVEN** `spec.encryption`이 있는 꺼진 VM `vault`가 있다
- **WHEN** 관리자가 풀 `nfs1`로 내보낸다
- **THEN** 감사 설명은 `vm export vault → pool nfs1 (plaintext export of encrypted VM)`이다
- **AND** 받은 VMDK는 키 없이 읽힌다

#### Scenario: 노드가 키를 풀지 못한다

- **WHEN** Task를 맡은 노드에 그 볼륨의 키를 감싼 키가 없다
- **THEN** Task는 실패하고 내보내기는 `failed`다

### Requirement: 서술자는 VM의 하드웨어를 OVF로 적는다

실행기는 VM의 vCPU·소켓당 코어·메모리·디스크·NIC·펌웨어를 OVF 1.0 서술자 `<VM 이름>.ovf`에 `vmx-<두 자리 hw_version>`으로 적고, virtio-blk와 scsi 디스크는
합쳐서 pvscsi 하나에 15개까지, SATA 디스크는 AHCI 하나에 30개까지 두고 넘으면 컨트롤러를 더해야 한다(SHALL).

#### Scenario: 읽개로 되읽는다

- **GIVEN** vCPU 4개(소켓당 코어 2), 메모리 4096 MiB, UEFI, virtio-blk 디스크 둘, NIC 셋인 VM이다
- **WHEN** 쓴 서술자를 이 저장소의 OVF 읽개로 읽는다
- **THEN** 같은 CPU·메모리·펌웨어·디스크 차례와 크기·네트워크 이름이 나오고 경고가 없다
- **AND** virtio NIC는 `VmxNet3`, e1000e NIC는 `E1000e`로 적힌다

#### Scenario: 디스크가 16개다

- **WHEN** virtio-blk 디스크 16개인 VM을 적는다
- **THEN** SCSI 컨트롤러는 둘이고 단위 번호 7은 쓰지 않는다

#### Scenario: 펌웨어와 Secure Boot

- **WHEN** Secure Boot를 켠 UEFI VM과 BIOS VM을 적는다
- **THEN** 앞은 `firmware`가 `efi`이고 `bootOptions.efiSecureBootEnabled`가 `true`, 뒤는 `firmware`가 `bios`다

#### Scenario: 버스가 섞인 디스크

- **GIVEN** 디스크가 `sata`, `virtio-blk`, `scsi` 차례인 VM이다
- **WHEN** 서술자를 적는다
- **THEN** AHCI 컨트롤러 하나와 pvscsi 컨트롤러 하나를 디스크가 처음 나온 차례(AHCI가 먼저)로 적는다
- **AND** `virtio-blk`와 `scsi` 디스크는 같은 pvscsi의 단위 번호 0과 1이다

#### Scenario: 한 자리 하드웨어 버전

- **WHEN** `hw_version`을 7과 19로 차례로 내보낸다
- **THEN** 서술자의 `VirtualSystemType`은 `vmx-07`과 `vmx-19`다

### Requirement: MAC 주소는 청할 때만 적는다

실행기는 `keep_macs`가 참일 때만 NIC의 고정 MAC을 `addressType` `manual`과 함께 서술자에 적어야 한다(SHALL).

#### Scenario: 청하지 않았다

- **GIVEN** NIC의 MAC이 `52:54:00:12:34:56`인 VM이다
- **WHEN** `keep_macs` 없이 내보낸다
- **THEN** 서술자에 그 주소와 `addressType`이 없다

#### Scenario: MAC이 정해지지 않은 NIC

- **WHEN** `keep_macs`를 켜고, MAC이 스펙에 없는 NIC가 있는 VM을 내보낸다
- **THEN** 그 NIC에는 주소를 적지 않고 `status.warnings`에 대상에서 새 MAC을 받는다는 경고를 남긴다

### Requirement: 게스트 종류는 요청, 가져온 원본, 기본값 차례로 정한다

실행기는 서술자의 `vmw:osType`에 요청의 `guest_os`를, 없으면 그 VM을 만든 가져오기(`vm-import`)의 원본 값이 `Guest`로 끝나는 guestId일 때 그 값을, 그것도 없으면
`otherGuest64`를 적고 경고를 남겨야 한다(SHALL).

#### Scenario: 가져온 VM

- **GIVEN** 원본 guestId가 `ubuntu64Guest`인 OVA에서 가져온 VM이다
- **WHEN** `guest_os` 없이 내보낸다
- **THEN** 서술자의 `vmw:osType`은 `ubuntu64Guest`다

#### Scenario: 모르는 게스트

- **WHEN** 직접 만든 VM을 `guest_os` 없이 내보낸다
- **THEN** 서술자의 `vmw:osType`은 `otherGuest64`이고 `status.warnings`에 `otherGuest64`가 든 경고가 있다

#### Scenario: 가져오기 기록이 없는 VM

- **GIVEN** 가져온 뒤 그 `vm-import` 기록을 지운 VM, VMware 이전(`vmware-vm`)으로 옮겨 온 VM, 가져온 VM을 복제한 VM이다
- **WHEN** `guest_os` 없이 차례로 내보낸다
- **THEN** 셋 다 `vmw:osType`이 `otherGuest64`이고 `status.warnings`에 그 경고가 있다

#### Scenario: OS 번호

- **WHEN** guestId가 `windows9_64Guest`, `winXPProGuest`, `ubuntu64Guest`, `otherLinuxGuest`, `otherGuest64`인 서술자를 적는다
- **THEN** `OperatingSystemSection`의 `ovf:id`는 차례로 103, 105, 101, 36, 1이다

### Requirement: 넣지 못한 설정은 경고로 알린다

실행기는 vTPM, CD-ROM, cloud-init, NUMA·전용 CPU·hugepages, 핫플러그 한도, HA·배치·복제, 보안 그룹·SDN 주소·NIC 속도 제한을 서술자에 넣지 않고, VM이 그 설정을 쓰면 `status.warnings`에 항목마다
경고를 남겨야 한다(SHALL).

#### Scenario: vTPM과 CD-ROM이 있는 VM

- **WHEN** vTPM, CD-ROM, 보안 그룹을 쓰는 VM을 내보낸다
- **THEN** `status.warnings`에 `vTPM`, `CD-ROM`, `security groups`가 든 경고가 하나씩 있다

#### Scenario: cloud-init을 쓰는 VM

- **WHEN** `spec.cloud_init`이 있는 VM을 내보낸다
- **THEN** 경고 `the cloud-init seed is not exported`가 있고, cloud-init의 사용자·비밀번호·키는 서술자에 쓰지 않는다

#### Scenario: aarch64 VM

- **WHEN** `machine`이 `virt`인 VM을 내보낸다
- **THEN** 내보내되 x86 VMware 호스트가 켤 수 없다는 경고를 남긴다

### Requirement: 다 쓴 내보내기는 파일마다 크기와 SHA-256을 가진다

실행기는 디스크를 쓴 뒤 다시 읽어 잰 SHA-256을 매니페스트 `<VM 이름>.mf`에 적고, 모든 파일을 쓴 뒤에만 내보내기를 `ready`로 바꾸며 `status.files`에 서술자·매니페스트·디스크 차례로 이름·크기·해시를 남겨야
한다(SHALL).

#### Scenario: 디스크 둘인 VM

- **WHEN** `web`의 내보내기가 끝난다
- **THEN** `status.phase`는 `ready`이고 `status.files`의 이름은 `web.ovf`, `web.mf`, `web-disk0.vmdk`, `web-disk1.vmdk` 차례다
- **AND** 각 `size`와 `sha256`은 풀의 파일과 같고 `web.mf`는 `SHA256(web.ovf)= `로 시작하는 세 줄이다
- **AND** `status.ova_bytes`는 내려받을 OVA의 크기다

#### Scenario: 쓰는 동안의 단계

- **WHEN** Task가 디스크를 쓰는 중이다
- **THEN** `status.phase`는 `writing`이고, 내보내기와 Task에 진행 퍼센트는 없다

### Requirement: 실패한 내보내기는 파일을 남기지 않는다

실행기는 `vm-export` Task가 실패하면 다 쓰지 못한(`pending`이나 `writing`) 내보내기의 디렉터리를 지우고 단계를 `failed`로, 까닭을 `status.error`에 남기며, 리소스는 사용자가 지울 때까지
두어야 한다(SHALL).

#### Scenario: 쓰다가 자리가 찼다

- **WHEN** 디스크를 쓰다 `No space left`로 실패한다
- **THEN** Task는 `failed`이고 내보내기는 `failed`이며 `status.error`가 있고 디렉터리가 없다
- **AND** `DELETE /vm-exports/{key}`로 지울 수 있다

#### Scenario: 쓰는 중에 orbivisord가 다시 시작했다

- **WHEN** Task가 도는 노드의 orbivisord가 다시 뜬다
- **THEN** 이어서 쓰지 않고 Task를 실패시킨 뒤 같은 정리를 한다

### Requirement: 내려받기 링크는 10분 동안 만든 사용자만 쓴다

API는 `POST /vm-exports/{key}/download-link`에 `{url, expires_in}`으로 600초 동안 유효한 서명 링크를 주고, 그 링크를 만든 사용자의 인증이 있는 요청에만 파일을 내주어야 한다(SHALL).

#### Scenario: 링크를 만든 사용자

- **WHEN** 관리자가 링크를 받아 그 `url`을 자기 인증으로 부른다
- **THEN** `expires_in`은 600이고 내려받기는 200이다
- **AND** 링크를 만든 요청의 감사 설명은 `vm-export download-link <내보내기 이름>`이고, 기한 안에는 같은 링크로 다시 받을 수 있다

#### Scenario: 다른 사용자

- **WHEN** 역할이 `admin`인 다른 사용자 `bob`이 그 `url`을 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 틀리거나 지난 링크

- **WHEN** 기한이 지났거나, 고쳤거나, 다른 내보내기에 준 토큰으로 부른다
- **THEN** 410 `link_expired`다

#### Scenario: 링크를 만들지 않은 노드

- **WHEN** `node1`의 API에서 받은 `url`을 같은 사용자가 기한 안에 `node2`의 API로 부른다
- **THEN** `node2`도 그 링크를 받아들인다(서명 키를 클러스터 공용 비밀(`shared_key`, 없으면 CA 개인키)에서 뽑아 노드마다 같다)

### Requirement: 다 쓴 내보내기만 내려받는다

API는 단계가 `ready`가 아닌 내보내기의 링크 만들기와 내려받기를 409 `export_not_ready`로 거절해야 한다(SHALL).

#### Scenario: 쓰는 중

- **WHEN** 쓰는 중인 내보내기의 링크를 청한다
- **THEN** 409 `export_not_ready`다

#### Scenario: 실패했다

- **WHEN** `failed`인 내보내기의 링크를 청한다
- **THEN** 409 `export_not_ready`이고 문구에 실패한 까닭이 든다

### Requirement: 내려받기는 OVA 하나나 파일 하나를 흘린다

API는 내려받기를 기본으로 서술자·매니페스트·디스크 차례의 ustar(`application/x-tar`, 이름 `<VM 이름>.ova`)로, `format=ovf&file=<이름>`이면 그 파일 하나로 흘리고 `Content-Length`에 정확한 크기를 적어야 한다(SHALL).

#### Scenario: OVA

- **WHEN** `web-ova`의 링크를 그대로 부른다
- **THEN** `Content-Length`와 받은 바이트 수는 `status.ova_bytes`와 같고, 첫 항목은 `web.ovf`, 파일 이름은 `web.ova`다
- **AND** 그 OVA를 `POST /vm-imports/ova`로 올리면 같은 CPU·메모리·디스크·NIC의 원본으로 읽힌다

#### Scenario: 파일 하나

- **WHEN** `?format=ovf&file=web.ovf`로 부른다
- **THEN** 200, `application/xml`이고 본문은 풀의 `web.ovf`와 같다

#### Scenario: 틀린 조합

- **WHEN** `format=ovf`를 `file` 없이, `file`을 `format=ovf` 없이, 없는 파일 이름으로 차례로 부른다
- **THEN** 400, 400, 404다

#### Scenario: 8 GiB가 넘는 디스크

- **WHEN** 9 GiB인 VMDK가 든 OVA를 흘린다
- **THEN** 그 항목 앞에 `size=`를 적은 pax 머리가 있다

#### Scenario: 이어 받기를 청한다

- **WHEN** 내려받기 요청에 `Range: bytes=1048576-`을 싣는다
- **THEN** 206이 아니라 200이고 처음부터 전체를 보낸다
- **AND** 응답에 `Cache-Control: no-store`가 있고 `Accept-Ranges`는 없다

### Requirement: 기록과 크기가 다른 파일은 온전한 것처럼 보내지 않는다

API는 흘리는 중에 파일을 읽지 못하거나 파일의 크기가 `status.files`의 크기와 다르면 내려받기를 정상으로 끝내지 않고 연결을 끊어야 한다(SHALL).

#### Scenario: 파일이 바뀌었다

- **GIVEN** 내보낸 뒤 풀의 VMDK가 기록보다 짧아졌다
- **WHEN** OVA를 내려받는다
- **THEN** 흐름은 `changed since the export was written`으로 끝나고 tar의 끝 표시를 보내지 않는다

#### Scenario: 받는 동안 파일이 없어졌다

- **GIVEN** OVA를 받는 중이고 아직 차례가 오지 않은 `web-disk1.vmdk`가 풀에서 없어졌다
- **WHEN** 그 파일의 차례가 된다
- **THEN** 흐름은 `cannot open web-disk1.vmdk`로 시작하는 오류로 끝나고 tar의 끝 표시를 보내지 않는다

### Requirement: 파일이 다른 노드에 있으면 그 노드에서 받아 넘긴다

API는 내보낸 파일이 접속한 노드에서 보이지 않으면(파일을 쓴 노드가 아니고 공유 풀이 여기서 준비되지도 않음) 파일을 쓴 노드에서 받아 같은 크기와 차례로 넘겨야 한다(SHALL).

#### Scenario: 다른 노드의 로컬 풀

- **GIVEN** 파일이 `node2`의 로컬 dir 풀에만 있다
- **WHEN** `node1`의 API에서 링크를 만들고 내려받는다
- **THEN** 200이고 `Content-Length`와 본문이 `node2`의 파일과 같다(`format=ovf`도 같다)

#### Scenario: 쓴 노드에 닿지 않는다

- **WHEN** `node2`가 오프라인이거나 30초 안에 흐름의 머리를 보내지 않는다
- **THEN** 503 `node_unreachable`이다

#### Scenario: 쓴 노드가 이 흐름을 모른다

- **WHEN** `node2`의 판이 내보내기 내려받기의 노드 사이 요청을 모른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 파일을 내줄 노드에 풀이 없다

- **GIVEN** 파일이 NFS 풀에 있고, 파일을 내줄 노드에서 그 풀이 마운트돼 있지 않다
- **WHEN** 내려받는다
- **THEN** 409 `pool_unavailable`이고 빈 마운트 자리를 읽지 않는다

### Requirement: 지우기 Task가 파일과 기록을 함께 지운다

API는 `DELETE /vm-exports/{key}`를 받으면 파일이 있는 노드에 Task `vm-export-delete`를 만들어 202로 답하고, 실행기는 내보내기의 디렉터리를 지운 뒤에 리소스를 지워야 한다(SHALL).

#### Scenario: 다 쓴 내보내기

- **WHEN** `ready`인 `web-ova`를 지운다
- **THEN** 202이고 Task가 끝나면 디렉터리가 없고 `GET /vm-exports/web-ova`는 404다
- **AND** 감사 설명은 `vm-export delete web-ova`다

#### Scenario: 쓰거나 지우는 중

- **WHEN** 끝나지 않은 `vm-export`나 `vm-export-delete` Task가 있는 내보내기를 지운다
- **THEN** 409 `export_busy`다

#### Scenario: 로컬 풀의 노드가 오프라인이다

- **GIVEN** 파일이 공유가 아닌 풀에 있고 파일을 쓴 노드가 오프라인이다
- **WHEN** 지운다
- **THEN** 409 `node_offline`이고 리소스는 남는다

#### Scenario: 공유 풀

- **GIVEN** 파일이 NFS 풀에 있고 파일을 쓴 노드가 오프라인이다
- **WHEN** 지운다
- **THEN** 그 풀을 쓸 수 있는 다른 온라인 노드가 지운다

#### Scenario: 풀을 쓸 노드가 없거나 풀이 없어졌다

- **WHEN** 공유 풀의 내보내기를 그 풀을 쓸 수 있는 온라인 노드가 하나도 없을 때 지우고, 이미 없는 풀을 가리키는 내보내기를 지운다
- **THEN** 앞은 409 `pool_unavailable`이고 리소스가 남으며, 뒤는 202이고 Task가 리소스만 지운다

### Requirement: CLI는 내보내기를 시작하고 청하면 끝까지 기다려 내려받는다

CLI는 `vm export`에서 준 옵션만 요청에 담고, `--wait`나 `--download`가 있을 때만 Task가 끝나기를 최대 24시간 기다린 뒤 경고를 표준 오류에 보이고 `--download`의 파일에 OVA를 받아야 한다(SHALL).

#### Scenario: 기다리지 않는다

- **WHEN** `orbivisorctl vm export web --pool nfs1 --guest-os ubuntu64Guest --keep-macs`를 돌린다
- **THEN** 본문은 `{"pool": "nfs1", "guest_os": "ubuntu64Guest", "keep_macs": true}`이고 `vm-export web-out started (task t1)` 꼴의 한 줄을 출력한다

#### Scenario: 내려받기까지

- **WHEN** `--download web.ova`를 붙인다
- **THEN** `--wait`가 없어도 끝날 때까지 기다리고 `web.ova`에 OVA를 쓴다(`-`면 표준 출력)

### Requirement: CLI는 내보낸 것을 보이고 내려받고 지운다

CLI는 `export list`·`export get`·`export download`·`export delete`로 내보내기를 다루고, 받은 크기가 `Content-Length`와 다르면 `export download`를 실패로 끝내야 한다(SHALL).

#### Scenario: 목록

- **WHEN** `orbivisorctl export list`를 돌린다
- **THEN** 열은 `NAME VM POOL PHASE OVA FILES ERROR`이고 VM은 이름으로, 볼 수 없거나 지운 VM은 id로 보인다

#### Scenario: 내려받을 이름

- **WHEN** `-O` 없이 `export download web-out`을, `--file web.ovf`를 붙여 다시 돌린다
- **THEN** 앞은 `<VM 이름>.ova`에, 뒤는 `web.ovf`에 쓴다

#### Scenario: 지우기

- **WHEN** `export delete web-out`을 돌린다
- **THEN** 지우기 Task가 끝난 뒤 `vm-export web-out deleted`를 출력한다

#### Scenario: 이미 있는 파일과 끊긴 내려받기

- **WHEN** `export download web-out -O web.ova`를 `web.ova`가 있는 자리에서 돌리고, 다시 돌려 받는 중에 연결이 끊긴다
- **THEN** 앞은 묻지 않고 `web.ova`를 새 내용으로 바꾸고, 뒤는 `the download was cut off`로 실패한다

### Requirement: 웹은 꺼진 VM에서만 내보내기를 연다

웹은 그 VM의 `vm.export`가 있는 사용자에게만 VM 메뉴의 내보내기를 보이고, 그 권한이 있고 VM이 꺼져 있을 때만 `/vm-exports?export=<VM 이름>`에서 내보내기 카드를 열어야 한다(SHALL).

#### Scenario: 켜진 VM

- **WHEN** 켜진 VM의 메뉴를 열거나 그 VM의 `/vm-exports?export=app` 주소로 들어간다
- **THEN** 메뉴 항목은 까닭과 함께 흐리고, 주소로 들어가면 카드를 열지 않고 까닭을 알린 뒤 `export`를 주소에서 지운다

#### Scenario: 권한이 없다

- **WHEN** `vm.export`가 없는 운영자가 VM 메뉴를 연다
- **THEN** 내보내기 항목이 없다
- **AND** `/vm-exports?export=web` 주소로 들어가면 카드를 열지 않고 권한이 없다고 알린 뒤 `export`를 주소에서 지운다

#### Scenario: 내보내기 풀 목록

- **GIVEN** 사용자에게 CephFS 풀 `files`와 RBD 풀 `rbd`의 `storage.allocate`가 있다
- **WHEN** 꺼진 VM의 내보내기 카드를 연다
- **THEN** `files`는 목록에 있고 `rbd`는 없다

#### Scenario: 카드의 처음 값

- **GIVEN** 게스트 에이전트가 알린 OS가 `Ubuntu 24.04.1 LTS`인 x86_64 VM이다
- **WHEN** 카드에서 바로 Enter를 누른다
- **THEN** 본문은 `storage.allocate`가 있는 파일 풀 가운데 여유가 가장 큰 것과 `"guest_os": "ubuntu64Guest"`다
- **AND** 하드웨어 버전을 7~21 밖으로 고치면 보내지 않는다

#### Scenario: 컨테이너

- **WHEN** 내보내기 권한이 있는 사용자가 꺼진 컨테이너의 내보내기를 열려고 한다
- **THEN** 컨테이너는 지원하지 않는다는 까닭을 보이고 내보내기 카드를 열지 않는다

### Requirement: 웹 목록은 끝난 내보내기만 내려받고 지우게 한다

웹의 `/vm-exports` 화면은 `ready`인 내보내기에만 내려받기를, `ready`나 `failed`인 것에만 쓸 수 있는 지우기를 두고, 내려받기는 링크를 받아 브라우저가 직접 받게 해야 한다(SHALL).

#### Scenario: 쓰는 중인 것

- **WHEN** 단계가 `writing`이나 `pending`인 줄을 본다
- **THEN** 내려받기 단추가 없고 지우기는 까닭과 함께 흐리다

#### Scenario: 내려받기

- **WHEN** `ready`인 줄의 내려받기를 누른다
- **THEN** 브라우저가 `/api/v1`에 링크의 `url`을 붙인 주소로 받는다

#### Scenario: 권한이 없다

- **WHEN** `vm.export`가 없는 사용자가 목록을 본다
- **THEN** 줄은 보이고 내려받기와 지우기는 없다

#### Scenario: 실패와 경고를 보인다

- **WHEN** `failed`인 줄, 경고가 둘인 `ready` 줄, 원본 VM을 지운 줄을 본다
- **THEN** 차례로 `status.error`의 글, 펼치면 글이 보이는 "경고 2개", VM 자리의 "지워짐"이 보인다

#### Scenario: 카드에서 거절됐다

- **WHEN** 카드에서 보낸 요청이 507 `insufficient_storage`로 거절된다
- **THEN** 카드를 닫지 않고, 풀에 디스크가 들어갈 자리가 없다는 글과 서버의 문구를 함께 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 내보내기 요청은 기록과 Task를 함께 만든다 | `crates/orbivisor-api/src/vm_exports.rs::export_vm` `crates/orbivisor-types/src/backup.rs::default_backup_name` | `crates/orbivisor-api/tests/vm_exports.rs::exports_a_stopped_vm_and_streams_an_ova_that_imports_back` `crates/orbivisor-api/tests/vm_exports.rs::links_belong_to_their_user` | 시험 |
| 요청 값은 정해진 꼴만 받는다 | `crates/orbivisor-api/src/vm_exports.rs::ExportVmRequest` `crates/orbivisor-types/src/vm_export.rs::validate` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` `crates/orbivisor-types/src/vm_export.rs::spec_validates` | 시험 |
| 모든 노드가 기능을 알릴 때만 내보낸다 | `crates/orbivisor-api/src/vm_exports.rs::export_vm` `crates/orbivisor-types/src/node.rs::VM_EXPORT` | `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` | 시험 |
| 만들기에는 VM의 내보내기 권한과 풀의 할당 권한이 든다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vm_exports.rs::export_vm` `crates/orbivisor-api/src/authz/mod.rs::require_pool` `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool` | `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` | 시험 |
| 내보낸 것은 원본 VM의 권한을 따른다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::list_vm_exports` `crates/orbivisor-api/src/resources.rs::get_vm_export` `crates/orbivisor-api/src/authz/owners.rs::around_export` | — | 코드 |
| 파일을 둘 수 있는 풀에만 쓴다 | `crates/orbivisor-api/src/vm_exports.rs::is_file_pool` `crates/orbivisor-api/src/vm_exports.rs::export_vm` `crates/orbivisor-api/src/backups.rs::find_pool` | `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` | 시험 |
| 꺼지고 자리 잡은 VM만 내보낸다 | `crates/orbivisor-api/src/vm_exports.rs::export_vm` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/vms.rs::is_stopped` `crates/orbivisor-api/src/tasks/export.rs::export` `crates/orbivisor-api/src/tasks/snapshot.rs::is_down` `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/containers.rs::refuse` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_inject_task` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-types/src/ft.rs::ft_allows` | `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` `crates/orbivisor-api/tests/containers.rs::unsupported_actions_say_so` | 시험 |
| 디스크와 풀을 함께 쓰는 노드에서 쓴다 | `crates/orbivisor-api/src/backups.rs::backup_node` `crates/orbivisor-api/src/backups.rs::vm_disks` `crates/orbivisor-api/src/volumes.rs::check_pool_on` | — | 코드 |
| 대상 풀에 디스크의 합과 1 GiB가 남아 있어야 한다 | `crates/orbivisor-api/src/vm_exports.rs::check_space` `crates/orbivisor-api/src/vm_exports.rs::SPACE_RESERVE` | — | 코드 |
| 디스크마다 streamOptimized VMDK 하나를 쓴다 | `crates/orbivisor-api/src/tasks/export.rs::export` `crates/orbivisor-api/src/tasks/export.rs::export_dir` `crates/orbivisor-driver/src/storage.rs::export_vmdk_to` `crates/orbivisor-driver/src/storage.rs::BackingKey` | `crates/orbivisor-api/tests/vm_exports.rs::exports_a_stopped_vm_and_streams_an_ova_that_imports_back` `crates/orbivisor-driver/tests/dir_storage.rs::export_vmdk_writes_stream_optimized_vmdk` `crates/orbivisor-driver/src/storage.rs::export_vmdk_writes_stream_optimized_through_a_part_file` | 시험 |
| 암호화 VM의 내보내기는 평문이고 감사에 남긴다 | `crates/orbivisor-api/src/vm_exports.rs::export_vm` `crates/orbivisor-api/src/tasks/export.rs::export` `crates/orbivisor-driver/src/storage.rs::export_vmdk_to` `crates/orbivisor-driver/src/storage/luks.rs::volume_key` | — | 코드 |
| 서술자는 VM의 하드웨어를 OVF로 적는다 | `crates/orbivisor-api/src/vm_imports/ovf_write.rs::write_ovf` | `crates/orbivisor-api/src/vm_imports/ovf_write.rs::round_trips_through_the_ovf_reader` `crates/orbivisor-api/src/vm_imports/ovf_write.rs::writes_what_vmware_expects` `crates/orbivisor-api/src/vm_imports/ovf_write.rs::fills_controllers_and_skips_the_scsi_controller_unit` | 시험 (실기 미확인) |
| MAC 주소는 청할 때만 적는다 | `crates/orbivisor-api/src/vm_imports/ovf_write.rs::write_ovf` `crates/orbivisor-api/src/vm_imports/ovf_write.rs::export_warnings` | `crates/orbivisor-api/src/vm_imports/ovf_write.rs::round_trips_through_the_ovf_reader` `crates/orbivisor-api/tests/vm_exports.rs::links_belong_to_their_user` | 시험 (실기 미확인) |
| 게스트 종류는 요청, 가져온 원본, 기본값 차례로 정한다 | `crates/orbivisor-api/src/tasks/export.rs::guest_os` `crates/orbivisor-api/src/tasks/export.rs::is_guest_id` `crates/orbivisor-api/src/vm_imports/ovf_write.rs::OTHER_GUEST` `crates/orbivisor-api/src/vm_imports/ovf_write.rs::cim_os_id` | `crates/orbivisor-api/src/vm_imports/ovf_write.rs::escapes_text_and_maps_os_ids` `crates/orbivisor-api/tests/vm_exports.rs::links_belong_to_their_user` `crates/orbivisor-api/tests/vm_import_tasks.rs::an_exported_ova_imports_back_with_the_same_disk` | 시험 |
| 넣지 못한 설정은 경고로 알린다 | `crates/orbivisor-api/src/vm_imports/ovf_write.rs::export_warnings` | `crates/orbivisor-api/src/vm_imports/ovf_write.rs::warns_about_what_is_left_out` | 시험 |
| 다 쓴 내보내기는 파일마다 크기와 SHA-256을 가진다 | `crates/orbivisor-api/src/tasks/export.rs::export` `crates/orbivisor-api/src/tasks/export.rs::hash_file` `crates/orbivisor-api/src/vm_imports/ovf_write.rs::write_manifest` | `crates/orbivisor-api/tests/vm_exports.rs::exports_a_stopped_vm_and_streams_an_ova_that_imports_back` `crates/orbivisor-api/src/vm_imports/ovf_write.rs::manifest_reads_back` | 시험 |
| 실패한 내보내기는 파일을 남기지 않는다 | `crates/orbivisor-api/src/tasks/export.rs::discard` `crates/orbivisor-api/src/tasks/export.rs::remove_dir` | `crates/orbivisor-api/tests/vm_exports.rs::a_failed_export_leaves_no_files` | 시험 |
| 내려받기 링크는 10분 동안 만든 사용자만 쓴다 | `crates/orbivisor-api/src/vm_exports.rs::export_download_link` `crates/orbivisor-api/src/vm_exports.rs::check_link` `crates/orbivisor-api/src/vm_exports.rs::link_key` `crates/orbivisor-api/src/vm_exports.rs::LINK_TTL_SECS` `crates/orbivisor-api/src/cluster.rs::shared_secret` `crates/orbivisor-types/src/cluster.rs::shared_secret` | `crates/orbivisor-api/tests/vm_exports.rs::links_belong_to_their_user` `crates/orbivisor-api/src/vm_exports.rs::links_are_bound_to_export_user_and_time` | 시험 |
| 다 쓴 내보내기만 내려받는다 | `crates/orbivisor-api/src/vm_exports.rs::not_ready` `crates/orbivisor-api/src/vm_exports.rs::export_download_link` `crates/orbivisor-api/src/vm_exports.rs::download_export` | `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` `crates/orbivisor-api/tests/vm_exports.rs::a_failed_export_leaves_no_files` | 시험 |
| 내려받기는 OVA 하나나 파일 하나를 흘린다 | `crates/orbivisor-api/src/vm_exports.rs::download_export` `crates/orbivisor-api/src/vm_exports.rs::open_local` `crates/orbivisor-api/src/vm_exports/tar.rs::ova_size` `crates/orbivisor-api/src/vm_exports/tar.rs::spawn` | `crates/orbivisor-api/tests/vm_exports.rs::exports_a_stopped_vm_and_streams_an_ova_that_imports_back` `crates/orbivisor-api/src/vm_exports/tar.rs::headers_are_valid_ustar` | 시험 |
| 기록과 크기가 다른 파일은 온전한 것처럼 보내지 않는다 | `crates/orbivisor-api/src/vm_exports/tar.rs::send_file` `crates/orbivisor-api/src/vm_exports.rs::download_export` | `crates/orbivisor-api/src/vm_exports/tar.rs::stream_size_matches_and_the_ova_reader_reads_it_back` | 시험 |
| 파일이 다른 노드에 있으면 그 노드에서 받아 넘긴다 | `crates/orbivisor-api/src/vm_exports.rs::files_here` `crates/orbivisor-api/src/vm_exports.rs::download_export` `crates/orbivisor-api/src/vm_exports.rs::ExportFiles` `crates/orbivisor-api/src/vm_exports.rs::open_local` `crates/orbivisor-peer/src/client.rs::export_download` `crates/orbivisor-peer/src/client.rs::relay_chunks` `crates/orbivisor-peer/src/vm_export.rs::export_unsupported` `crates/orbivisor-driver/src/storage.rs::check_pool_root` | `crates/orbivisor-api/tests/two_nodes.rs::vm_exports_on_another_node_are_relayed` | 시험 |
| 지우기 Task가 파일과 기록을 함께 지운다 | `crates/orbivisor-api/src/vm_exports.rs::delete_export` `crates/orbivisor-api/src/vm_exports.rs::delete_node` `crates/orbivisor-api/src/vm_exports.rs::export_task` `crates/orbivisor-api/src/volumes.rs::pool_node` `crates/orbivisor-api/src/tasks/export.rs::delete` | `crates/orbivisor-api/tests/vm_exports.rs::exports_a_stopped_vm_and_streams_an_ova_that_imports_back` `crates/orbivisor-api/tests/vm_exports.rs::refuses_what_it_cannot_export` | 시험 |
| CLI는 내보내기를 시작하고 청하면 끝까지 기다려 내려받는다 | `crates/orbivisorctl/src/vm_export.rs::vm_export` `crates/orbivisorctl/src/client.rs::BACKUP_WAIT` | `crates/orbivisorctl/src/vm_export.rs::vm_export_sends_only_what_was_given` `crates/orbivisord/tests/vmware_migration.rs::cold_migration_then_export_round_trips_through_ova` | 시험 |
| CLI는 내보낸 것을 보이고 내려받고 지운다 | `crates/orbivisorctl/src/vm_export.rs::export` `crates/orbivisorctl/src/vm_export.rs::row` `crates/orbivisorctl/src/file_restore.rs::download` | — | 코드 |
| 웹은 꺼진 VM에서만 내보내기를 연다 | `web/src/exports/ExportsPage.tsx::ExportsPage` `web/src/exports/exports.ts::exportReason` `web/src/exports/create/ExportCard.tsx::ExportCard` `web/src/vms/detail/VmHeader.tsx::VmHeader` `web/src/exports/exports.ts::filePools` `web/src/storage/pools.ts::holdsFiles` | `web/src/exports/ExportsPage.test.tsx` `web/src/exports/create/ExportCard.test.ts` | 시험 |
| 웹 목록은 끝난 내보내기만 내려받고 지우게 한다 | `web/src/exports/ExportsPage.tsx::ExportsPage` `web/src/exports/exports.ts::downloadExport` `web/src/exports/create/ExportCard.tsx::ExportCard` | `web/src/exports/ExportsPage.test.tsx` `web/e2e/vmware.spec.ts` | 시험 |

## 확인 메모

- **계보**:
  - 계획 194 1부에서 CephFS를 OVF 파일 대상과 웹 내보내기 풀 목록에 추가했다.
  - 설계 `docs/superpowers/specs/2026-11-25-vmware2-design.md` §12·§13과 "스테이지 6", 계획 72(`docs/superpowers/plans/2026-11-25-plan72-vmware2.md`)가 내보내기·내려받기·CLI·웹을 만들었다.
  - 설계 `docs/superpowers/specs/2026-12-14-disk-encryption-design.md`와 계획 103이 암호화 VM의 평문 내보내기를 받아들이고 감사 표시를 더했다. 계획 145가 암호화 연결 복제의 기반까지 열게 했다.
- **실기 확인**:
  - `docs/guide/vms.md` "OVA로 내보내기"의 "확인한 것"은 실제 vSphere·ovftool·VirtualBox에서 받기와 게스트 부팅을 손 확인으로 남겼고, "guestId" 항목은 vSphere가 `addressType=manual`로 MAC을 지키는지
    확인하지 못했다고 한다. 서술자와 MAC의 요구사항에 `(실기 미확인)`을 붙였다. vcsim의 `govc import.ova`는 CI가 돌린다.
  - 계획 72의 실행 기록은 실습 환경에서 작은 VM을 내보내 링크로 받고 지운 것을 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md`의 OVA로 내보내기와 `vm_exports.rs::export_vm`의 API 설명은 dir·NFS만 된다고 적었다. `is_file_pool`은 CephFS도 받고 400 `pool_not_file`의 안내도 세 종류를 열거한다.
  - `crates/orbivisor-types/src/node.rs`의 `VM_EXPORT` 주석 — 내보내기·내려받기 경로를 모든 노드가 알릴 때만 쓴다 — 링크 만들기와 내려받기는 기능을 보지 않는다. 만들기와 지우기(Task)만 본다.
  - `crates/orbivisor-driver/src/storage.rs`의 `VolumeSource` 주석 — `volume_source`는 키를 채우지 않고 부르는 쪽이 넣는다 — 저장소마다의 `volume_source`가 볼륨 기록에서 키를 찾아 넣으며, 내보내기는 그 값에 기댄다.
  - `docs/guide/vms.md` "guestId" — `--guest-os` 다음은 가져오기의 원본 값이다 — 원본 값이 영문자·숫자·`_`이고 `Guest`로 끝날 때만 쓴다.
  - `docs/guide/vms.md` "guestId" — 다음 차례는 그 VM을 만든 VMware 가져오기의 원본 값이다 — `vm-import` 기록이 남은 VM만 그렇고, VMware 이전(`vmware-vm`)으로 옮긴 VM은 `otherGuest64`다(계획 72의 한계 절은
    이것을 적었다).
  - `docs/guide/vms.md` "권한" — 만들기는 풀의 `storage.allocate`도 든다(403). 설계 2026-11-25의 권한 표도 같다 — 대상이 공용 풀이면 공간 구성원은 그 권한 없이 지난다. `docs/guide/folders.md` "공용 자원"의 표에도
    내보내기는 없다(의도인지는 대장 `Q-783`).
  - 웹 카드의 이름 도움말과 내려받기 알림(`web/src/exports/i18n/ko.json`의 `nameHint`·`downloadStarted`) — 내보내기의 이름이 내려받을 파일의 이름이다 — 받는 파일은 `<VM 이름>.ova`다.
  - `docs/guide/vms.md` "내려받기 링크" — 어느 노드에서든 받을 수 있다 — 접속한 노드에서 파일이 보이지 않고 쓴 노드가 오프라인이면 503 `node_unreachable`이다.
  - `docs/guide/vms.md` "경고로 빠지는 것" — 디스크는 pvscsi 15개까지, AHCI 30개까지로 적는다 — VM의 한도가 아니라 컨트롤러 하나의 한도이고, 넘으면 컨트롤러를 더한다.
  - `docs/guide/security.md` 기밀 VM의 "내보내기는 디스크라 그대로다" — 대장 `D-692`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 백업 표시가 없는 CephFS 풀에 내보내기와 웹의 CephFS·RBD 후보 구별은 코드로 확인했다.
  - 내보내기 요청은 기록과 Task를 함께 만든다: "이름이 겹친다", 47자까지 줄이기, Task를 만들지 못했을 때 리소스를 지우는 것.
  - 요청 값은 정해진 꼴만 받는다: 이름 규칙.
  - 만들기에는 VM의 내보내기 권한과 풀의 할당 권한이 든다: "풀에 할당 권한이 없다".
  - 꺼지고 자리 잡은 VM만 내보낸다: "바뀌는 중인 VM", "요청 뒤 Task가 시작할 때 켜져 있다", "그 VM의 다른 Task가 끝나지 않았다", 템플릿, "이중화 설정이 남은 정지 VM", 도구 설치 중인 VM의 `vm_busy`.
  - 디스크마다 streamOptimized VMDK 하나를 쓴다: "스냅샷이 있는 VM", "연결 복제", "디스크가 없는 VM". `an_encrypted_linked_clone_copies_and_exports_with_both_keys`는 볼륨 복사와 백업 내보내기만 보고 VMDK는 보지 않는다.
  - 서술자는 VM의 하드웨어를 OVF로 적는다: `scsi` 디스크, AHCI 30개를 넘을 때, `vmx-07`(시험은 SATA와 virtio-blk를 섞은 것, virtio-blk 16개, 14와 19만 본다).
  - MAC 주소는 청할 때만 적는다: "MAC이 정해지지 않은 NIC"의 서술자(경고의 글은 `warns_about_what_is_left_out`이 본다). VM 만들기·고치기와
    복제가 빈 MAC을 채워 저장하므로 API로 만든 VM은 이 상태가 되지 않는다.
  - 게스트 종류는 요청, 가져온 원본, 기본값 차례로 정한다: "가져오기 기록이 없는 VM".
  - 넣지 못한 설정은 경고로 알린다: "cloud-init을 쓰는 VM", NUMA·핫플러그 한도·HA의 경고.
  - 다 쓴 내보내기는 파일마다 크기와 SHA-256을 가진다: "쓰는 동안의 단계".
  - 실패한 내보내기는 파일을 남기지 않는다: "쓰는 중에 orbivisord가 다시 시작했다".
  - 내려받기 링크는 10분 동안 만든 사용자만 쓴다: "링크를 만들지 않은 노드"(`vm_exports_on_another_node_are_relayed`는 같은 노드에서 만들고 받는다).
  - 내려받기는 OVA 하나나 파일 하나를 흘린다: "이어 받기를 청한다".
  - 다 쓴 내보내기만 내려받는다: 내려받기 경로의 거절(시험은 링크 만들기만 본다), 실패한 까닭이 든 문구.
  - 기록과 크기가 다른 파일은…: 시험은 흐름이 실패로 끝나는 것까지 보고 HTTP 연결이 끊기는 것은 보지 않는다. "받는 동안 파일이 없어졌다"는 시험이 없다.
  - 파일이 다른 노드에 있으면…: "쓴 노드에 닿지 않는다", "쓴 노드가 이 흐름을 모른다", "파일을 내줄 노드에 풀이 없다".
  - 지우기 Task가 파일과 기록을 함께 지운다: "로컬 풀의 노드가 오프라인이다", "공유 풀", "풀을 쓸 노드가 없거나 풀이 없어졌다", 지우는 중의 409, 감사 설명.
  - CLI는 내보내기를 시작하고…: 24시간 한도, 경고의 표준 오류 출력, `-`.
  - 웹 목록은 끝난 내보내기만 내려받고 지우게 한다: "지워짐", 실패한 까닭의 글(경고의 수와 507은 `ExportsPage.test.tsx`가 본다).
  - 근거가 `코드`인 "CLI는 내보낸 것을 보이고 내려받고 지운다"에서 표의 줄(이름 또는 id)만은 `crates/orbivisorctl/src/vm_export.rs`의 단위 시험 `rows_name_the_vm`이 본다.
  - `an_exported_ova_imports_back_with_the_same_disk`는 `storage-it`, `cold_migration_then_export_round_trips_through_ova`는 `qemu-it` 기능의 시험이다.
- **다루지 않는 것**:
  - OVA 올리기와 가져오기 — `vm-import`, 볼륨 내려받기 — `volumes`, 매니페스트를 내보내는 하위 명령 없는 `export` — 이 capability가 아니다(계획 73).
  - Task의 줄(내보내기는 VM, 지우기는 내보내기), 제한 시간 없음, 재시작 때 잇지 않음, Task를 읽는 권한, 모르는 노드가 있을 때 Task를 만들지 않는 것 — `tasks`.
  - 내보내는 동안 409 `vm_exporting`으로 막히는 동작 — 편집과 지우기 `vm-config`, 디스크 `vm-disks`, 핫플러그 `vm-hotplug`, 전원 `vm-power`, 펌웨어 초기화 `vm-firmware`, 템플릿으로 바꾸기·평탄화 `templates-clones`, 암호화 전환 `disk-encryption`, 옮기기
    `live-migration`·`cold-move`·`fleet-move`.
  - 도는 내보내기를 멈추는 길은 없다(취소 요청은 409 `not_cancellable`, 지우기는 409 `export_busy`) — `volume-move`.
  - 공유 디스크가 있는 VM의 409 `shared_disk` — `shared-disks`. 내보내기가 남은 풀을 지우지 못하는 것 — `storage-pools`.
  - 내려받기의 감사 줄(끊긴 흐름, 가린 토큰, 410은 남지 않음) — `audit-recording`. kind `vm-export`를 구독할 수 없는 것 — `watch-stream`.
  - `vm.export`가 드는 내장 역할과 역할에 넣을 때의 기능 확인 — `permissions`, 토큰 범위에 넣을 때 — `api-tokens`. 공용 풀에서의 풀 확인 — `effective-permissions`(대장 `Q-776`, `Q-783`).
  - 데이터 키와 키 공급자 — `disk-encryption`·`key-providers`. 기밀 표시와 강화 표시의 뜻 — `confidential-vm`·`hardened-vm`.
- **비밀과 링크에서 본 것**(두 검증과 반영이 서술자·매니페스트·디스크 쓰기·링크·경로표의 코드를 읽은 범위):
  - 들어가는 것 — 암호화 디스크의 평문(요구사항에 있다. 안내서 `docs/guide/encryption.md`도 적는다), 게스트가 디스크에 남긴 비밀, VM 이름과 네트워크 이름, `keep_macs`일 때의 MAC.
  - 들어가지 않는 것 — 디스크 키(`qemu-img`에 비밀 파일로만 넘긴다), vTPM 상태(경고), cloud-init의 사용자·비밀번호·키와 씨앗(경고), SDN 주소(경고). 서술자·매니페스트·VMDK 디스크립터에 쓰는 코드를 찾지 못했다.
  - 링크 — 주소만으로는 받지 못한다. 경로표가 요청마다 인증과 그 VM의 `vm.export`를 다시 보고, 그다음 서명·사용자·600초 기한을 본다. 기한 안에는 여러 번 쓸 수 있다(설계 §18 스테이지 6이 의도로 적었다).
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장에 있는 것: 공간 구성원이 공용 풀에 내보내기 파일을 두는 것은 `Q-783`, 범위 토큰이 같은 확인을 지나는 것은 `Q-776`, 볼 수 없는 풀(404)과 없는 풀(400)이 갈리는 것은 `Q-779`다.
  - 결함 의심(확신 높음): 암호화 볼륨을 붙인 평문 VM의 내보내기에는 평문 표시가 남지 않는다. 지금 동작 — 감사 표시는 `spec.encryption`이 있는 VM에만 붙는데, 평문 VM에도 암호화 볼륨을 붙일 수 있고
    그 디스크도 평문 VMDK로 나간다. 의심하는 까닭 — 표시의 목적은 암호화된 디스크가 평문으로 나간 것을 남기는 것이다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::export_vm`,
    `crates/orbivisor-api/src/tasks/export.rs::export`.
  - 결함 의심(확신 높음): 파일을 쓴 노드를 클러스터에서 뺀 로컬 풀의 내보내기는 지울 수 없다. 지금 동작 — 없는 노드도 409 `node_offline`이라 리소스가 남고, 그 때문에 풀 지우기도 409 `pool_in_use`다. 의심하는
    까닭 — 같은 처지의 볼륨은 이 노드가 기록만 지우고 백업에는 기록만 지우는 `force`가 있는데 내보내기에는 둘 다 없다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::delete_node`,
    `crates/orbivisor-api/src/backups.rs::check_online`, `crates/orbivisor-api/src/backups.rs::delete_backup`, `crates/orbivisor-api/src/volumes.rs::volume_node`.
  - 결함 의심(확신 높음): 실행기가 아니라 리더가 끝낸 내보내기 Task는 정리되지 않는다. 지금 동작 — 노드가 오프라인이면 리더는 시작하지 않은
    Task만 60초 유예 뒤 실패시키므로 파일 없는 `pending` 내보내기가 남는다. 노드를 클러스터에서 빼면 도는 Task도 실패시키므로 `writing`인 내보내기와 쓰던 파일이 남는다. 웹은 두 단계의 지우기를 흐리게 두고, API·CLI의
    지우기는 공유 풀이거나 노드가 돌아온 뒤에만 된다. VM에 정해진 노드가 오프라인이어도 그 노드가 알린 풀 상태가 준비됨이면 요청을 받으므로 `pending`은 그렇게도 남는다. 의심하는 까닭 — 실행기의 실패는 `failed`로 바꾸고
    파일을 지운다. 앵커 — `crates/orbivisor-api/src/janitor.rs::decide`, `crates/orbivisor-api/src/tasks/export.rs::discard`, `crates/orbivisor-api/src/backups.rs::backup_node`,
    `web/src/exports/ExportsPage.tsx::ExportsPage`.
  - 결함 의심(확신 중간): 실패한 뒤 풀을 쓸 수 없으면 파일을 지우지 못한 채 `failed`가 된다. 지금 동작 — 로그에 경고만 남고 다시 치우지 않으며, 사용자가 그 내보내기를 지울 때에야 지워진다. `status.error`에는 파일이
    남았다는 말이 없다. 의심하는 까닭 — 설계는 실패하면 디렉터리를 지운다고 한다. 앵커 — `crates/orbivisor-api/src/tasks/export.rs::discard`.
  - 결함 의심(확신 중간): GPU, 강화·기밀 표시, 암호화, 게스트 에이전트, CPU 모델과 플래그, UEFI 변수, 디스크의 `serial`·`wwn`·`read_only`, NIC의 `queues`, `restart`, 예약 스냅샷은 내보내지
    않으면서 경고도 없다. 의심하는 까닭 — 다른 빠진 설정은 항목마다 경고한다
    (기밀 표시가 나가지 않는 것 자체는 대장 `D-692`). 앵커 — `crates/orbivisor-api/src/vm_imports/ovf_write.rs::export_warnings`, `crates/orbivisor-types/src/vm.rs::VmSpec`.
  - 결함 의심(확신 중간): 부팅 차례가 경고 없이 빠진다. 지금 동작 — 서술자에는 디스크의 차례만 있고 `boot_order`를 읽는 곳이 없어, 첫 디스크가 아닌 디스크로 켜지던 VM은 받는 쪽이 그 차례를 알 수 없다. 의심하는
    까닭 — 설계는 부팅 디스크가 첫 디스크로 남는다고 보고 `boot_order`를 말하지 않으며, 다른 빠진 설정은 경고한다. 실제 VMware가 어느 디스크로 켜는지는 확인하지 못했다. 앵커 —
    `crates/orbivisor-api/src/vm_imports/ovf_write.rs::write_ovf`, `crates/orbivisor-api/src/vm_imports/ovf_write.rs::export_warnings`, `crates/orbivisor-types/src/vm.rs::DiskSpec`.
  - 결함 의심(확신 중간): 연결 복제의 필요한 공간을 적게 어림한다. 지금 동작 — dir·NFS·CephFS 풀의 연결 복제는 할당 크기(겹층 파일의 크기)에 기반의 데이터가 들지 않는데 VMDK에는 들어가므로, 507이 나올 자리에서 받아들인 뒤 쓰다가
    실패할 수 있고 서술자의 `populatedSize`도 작다. 의심하는 까닭 — 디스크 옮기기는 연결 복제를 가상 크기로, 평탄화는 기반의 할당 크기로 어림한다. 설계는 할당 크기의 합이라고만 적고 연결 복제를 말하지 않는다. 앵커 —
    `crates/orbivisor-api/src/vm_exports.rs::check_space`, `crates/orbivisor-api/src/tasks/export.rs::export`, `crates/orbivisor-api/src/volumes.rs::check_flatten_space`.
  - 의문(중간): 공유 풀의 내보내기도 접속한 노드에서 풀이 준비되지 않았으면 파일을 쓴 노드에서만 받는다. 지금 동작 — 쓴 노드가 오프라인이면 그 풀을 쓸 수 있는 다른 온라인 노드가 있어도 503이고, 접속한 노드가 쓴 노드이면 풀이
    마운트돼 있지 않아도 다른 노드에 묻지 않고 409다. 설계가 쓴 노드에서 받는다고 적어 결함으로 보지 않았지만 지우기는 쓸 수 있는 노드를 찾는다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::files_here`,
    `crates/orbivisor-api/src/vm_exports.rs::download_export`.
  - 의문(중간): 내보낸 파일과 디렉터리의 접근 권한을 따로 좁히지 않는다. 지금 동작 — 프로세스의 기본 권한으로 만들고, 암호화 VM의 평문 디스크도 같다. 백업이 TPM 상태를 0600으로 두는 것과 다르다. 볼륨 파일의 권한과는
    견주지 않았다. 앵커 — `crates/orbivisor-api/src/tasks/export.rs::export`, `crates/orbivisor-api/src/tasks/export.rs::write_small`.
  - 의문(중간): 내보낸 파일에는 보존 기한도 폴더 할당량도 없다. 사람이 지울 때까지 풀에 남고 원본 VM을 지워도 남는다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::export_vm`.
  - 의문(낮음): 내려받기는 파일의 크기만 기록과 견주고 SHA-256은 다시 재지 않는다. 크기가 같게 바뀐 파일은 그대로 나가고 받는 쪽이 매니페스트로 알아낸다. 앵커 —
    `crates/orbivisor-api/src/vm_exports/tar.rs::send_file`.
  - 의문(낮음): 내려받기의 동시 수에는 이 기능만의 한도가 없고, 링크의 기한은 시작할 때만 본다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::download_export`.
  - 의문(낮음): 상태가 `failed`이고 꺼진 VM은 API가 내보내지만 웹은 켜진 VM이라는 까닭으로 막는다. 앵커 — `web/src/exports/exports.ts::exportReason`, `crates/orbivisor-api/src/vms.rs::is_stopped`.
  - 의문(낮음): 공간 확인은 아직 쓰는 중인 다른 내보내기의 몫을 빼지 않아, 같은 풀로 잇달아 청하면 저마다 통과한 뒤 쓰다가 찰 수 있다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::check_space`.
  - 의문(낮음): 풀의 `wipe_on_delete`는 내보내기 지우기에 쓰이지 않는다. 암호화 VM의 평문 VMDK도 파일만 지운다. 설정의 설명이 볼륨만 말하므로 의도일 수 있다. 앵커 — `crates/orbivisor-api/src/tasks/export.rs::remove_dir`,
    `crates/orbivisor-types/src/storage.rs::StoragePoolSpec`.
  - 의문(낮음): 내려받는 중인 내보내기의 지우기를 막지 않는다. 파일 복원 세션이 열린 백업의 지우기는 409 `backup_in_use`다. 앵커 — `crates/orbivisor-api/src/vm_exports.rs::delete_export`,
    `crates/orbivisor-api/src/vm_exports.rs::export_task`.
  - 의문(낮음): CLI는 끊긴 내려받기의 받다 만 파일을 최종 이름으로 남긴다. 파일 복원의 내려받기와 함께 쓰는 함수다. 앵커 — `crates/orbivisorctl/src/file_restore.rs::download`.
- **확인하지 못한 것**:
  - 실제 VMware·ovftool·VirtualBox가 받은 OVA로 무엇을 하는지(부팅 디스크, `ovf:id`, 여러 컨트롤러, 강화·기밀 설정이 없는 VM의 부팅).
  - 본문 흐름이 오류로 끝날 때 HTTP 서버가 연결을 끊는 것(라이브러리 동작), 서버 전체의 연결 한도, 내보낸 파일의 실제 권한 값.
  - 블록 풀은 `volume_source`가 원본 장치와 키를 고르는 코드까지만 읽었다. 그 풀에서 VMDK를 쓰는 시험은 찾지 못했다. ZFS·RBD가 알리는 연결 복제의 할당 크기에 기반이 드는지는 바깥 도구의 동작이라 확인하지 못했다. `crates/orbivisor-api/tests/vmware_types.rs`와 웹의 화면 폭 시험은 읽지 않았다.
