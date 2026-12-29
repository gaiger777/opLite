# vm-import

> 기준 main `0ae8cf42` (2026-12-29) · 도메인 protection · 계보 계획 29, 30, 80, 116, 177 · 안내서 `docs/guide/backup.md#vmware에서-가져오기`

## Purpose

VM 가져오기는 VMware VM 한 대를 Orbivisor VM으로 옮긴다. 사용자가 OVA 파일을 올리거나 ESXi·vCenter 데이터스토어의 VM을 고르면 노드가 원본의
하드웨어를 읽어 새 VM의 제안을 만들고(`vm-import` 리소스), 사용자가 값을 정해 실행하면 디스크를 볼륨으로 바꿔 꺼진 VM을 만든다. 여러 대를
한꺼번에 옮기거나 켜진 채 옮기는 일은 이 capability가 아니다. 디스크 이미지 파일로 VM을 이전하면서 그 디스크를 이미지로도 남기는 웹의 길도 여기서 다룬다.

## Requirements

### Requirement: OVA의 사전 확인과 올리기는 같은 검사를 쓴다

API는 `POST /vm-imports/ova/check`와 `POST /vm-imports/ova`에서 이름, 예약 이름, 위트니스 노드, 이름 겹침, 업로드 디렉터리의 여유를 같은 검사로 보고 본문을 받기 전에 거절해야 한다(SHALL).

#### Scenario: 받을 수 있는 OVA

- **WHEN** 운영자가 쓰지 않은 이름과 여유 안의 크기로 `POST /vm-imports/ova/check`를 부른다
- **THEN** 204이고 가져오기는 만들어지지 않는다

#### Scenario: 이름을 쓸 수 없다

- **WHEN** 이름이 규칙에 맞지 않거나 예약 이름 `ova`·`esxi`다
- **THEN** 두 경로 모두 400 `invalid_request`다
- **AND** 같은 이름의 가져오기가 있으면 두 경로 모두 409 `name_taken`이다

#### Scenario: 여유가 모자라다

- **WHEN** 업로드 디렉터리의 여유가 파일 크기에 1 GiB를 더한 것보다 적다
- **THEN** 두 경로 모두 507 `insufficient_storage`다

#### Scenario: 위트니스 노드에 올린다

- **WHEN** 접속한 노드가 위트니스다
- **THEN** 다른 노드에 올리라는 400 `invalid_request`다

### Requirement: 올린 OVA는 원본과 제안이 든 가져오기가 된다

API는 `POST /vm-imports/ova`로 받은 OVA를 접속한 노드에 두고 원본 VM과 제안을 읽어 단계 `ready`인 kind `vm-import` 리소스를 만들어야 한다(SHALL).

#### Scenario: vSphere가 내보낸 OVA

- **WHEN** 운영자가 이름 `web01`로 올바른 OVA를 올린다
- **THEN** 201이고 `status.phase`는 `ready`, `status.source_vm`은 원본의 CPU·메모리·펌웨어·디스크·NIC, `status.proposal`은 새 VM의 제안이다
- **AND** `spec.node`는 올린 노드다

#### Scenario: 파일 이름을 주지 않는다

- **WHEN** `file_name` 없이 이름 `web01`로 올린다
- **THEN** 원본의 파일 이름은 `web01.ova`로 적힌다

### Requirement: 끝내지 못한 올리기는 남지 않는다

API는 OVA를 끝까지 받지 못했거나 읽지 못했거나 가져오기를 저장하지 못하면 받은 파일을 지우고 가져오기를 남기지 않아야 한다(SHALL).

#### Scenario: OVA가 아닌 파일

- **WHEN** OVA로 읽을 수 없는 파일을 올린다
- **THEN** 400 `invalid_ova`이고 가져오기도 원본 디렉터리도 남지 않는다

#### Scenario: 길이가 없거나 다르다

- **WHEN** `Content-Length` 없이 올린다
- **THEN** 411 `length_required`다
- **AND** 본문이 알린 길이보다 짧거나 길면 400이고 받은 파일을 지운다

#### Scenario: 올리는 사이 이름이 쓰였다

- **GIVEN** 같은 이름 `web01`로 두 올리기가 함께 사전 검사를 지났다
- **WHEN** 하나가 먼저 저장된 뒤 다른 하나가 본문을 다 받는다
- **THEN** 늦은 쪽은 409 `name_taken`이고 받은 파일을 지운다

### Requirement: OVA는 온전한 tar와 OVF 하나여야 한다

노드는 tar가 깨졌거나, 항목이 한도를 넘거나 이름이 겹치거나, 링크·특수 파일 항목이 있거나, OVF가 정확히 하나가 아니거나, OVF가 가리키는 파일이 묶음에 없는 OVA를 거절해야 한다(SHALL).

#### Scenario: 깨진 묶음

- **WHEN** tar 머리의 체크섬이 틀리거나 파일이 중간에 끊긴 OVA를 읽는다
- **THEN** `the file is not an OVA (tar) archive`나 `the OVA is truncated`로 거절한다

#### Scenario: 심볼릭 링크가 든 묶음

- **WHEN** 묶음에 심볼릭 링크 항목이 있다
- **THEN** `unsupported tar entry type`으로 거절한다

#### Scenario: 한도를 넘는 묶음

- **WHEN** 항목이 10,000개를 넘거나 항목 이름이 4 KiB를 넘는다
- **THEN** 그 OVA를 거절한다

#### Scenario: OVF가 가리키는 디스크가 없다

- **WHEN** OVF가 `disk1.vmdk`를 가리키는데 묶음에 그 파일이 없다
- **THEN** `file "disk1.vmdk" is not in the OVA`로 거절한다

#### Scenario: 겹치거나 틀린 항목

- **WHEN** 이름이 같은 항목이 둘이거나, `.mf`가 둘이거나, `.mf`의 줄 모양이 틀렸거나, `.ovf`가 4 MiB나 `.mf`가 1 MiB를 넘는다
- **THEN** 400 `invalid_ova`다

#### Scenario: 긴 이름을 적는 항목

- **WHEN** 묶음에 긴 이름을 적는 pax나 GNU 머리 항목이 있다
- **THEN** 그 항목은 다음 파일의 이름과 크기로 읽고 거절하지 않는다

### Requirement: OVF는 지원하는 디스크를 가진 VM 한 대여야 한다

노드는 VM이 여러 대이거나, DTD가 있거나, 디스크 형식을 VMDK가 아닌 것으로 적었거나, 디스크 파일에 압축·분할을 적었거나, 디스크 32개나 NIC 16개를 넘는 OVF를 거절해야 한다(SHALL).

#### Scenario: VM이 여러 대인 OVF

- **WHEN** OVF에 `VirtualSystemCollection`이 있다
- **THEN** `only single-VM OVA files are supported`로 거절한다

#### Scenario: 압축하거나 나눈 디스크

- **WHEN** 디스크 파일에 `ovf:compression`이나 `ovf:chunkSize`가 있다
- **THEN** 그 OVF를 거절한다

#### Scenario: 디스크가 너무 많다

- **WHEN** 디스크가 33개이거나 NIC가 17개다
- **THEN** 그 OVF를 거절한다

#### Scenario: 하드웨어가 빠진 OVF

- **WHEN** CPU 수나 메모리 크기나 `VirtualHardwareSection`이 없거나, 디스크에 파일이 없거나, 디스크가 모르는 컨트롤러에 있다
- **THEN** 빠진 것을 말하며 그 OVF를 거절한다

### Requirement: 옮기지 않는 장치와 확인하지 못하는 것은 경고로 알린다

노드는 원본에서 알아본 옮기지 않는 장치, OVA의 서명, 해시를 확인할 수 없는 디스크를 거절하지 않고 가져오기의 경고로 적어야 한다(SHALL).

#### Scenario: CD-ROM과 플로피가 있는 원본

- **WHEN** 원본에 CD-ROM, 플로피, USB 장치가 있다
- **THEN** 가져오기는 `ready`이고 종류마다 `is not imported`가 든 경고가 있다

#### Scenario: 모르는 해시로 적은 매니페스트

- **WHEN** `.mf`가 디스크의 해시를 모르는 알고리즘으로 적었다
- **THEN** 그 디스크를 확인하지 못한다는 경고를 적고 받는다

#### Scenario: 디스크가 여러 컨트롤러에 있다

- **WHEN** 원본 디스크가 두 컨트롤러에 나뉘어 있다
- **THEN** `disk0`이 부팅 디스크인지 확인하라는 경고를 적는다
- **AND** ESXi 원본이 `bios.hddOrder`로 부팅 디스크를 적었으면 이 경고가 없다

#### Scenario: 경고가 너무 많은 OVA

- **WHEN** OVA를 읽으며 서로 다른 경고가 50개를 넘게 나온다
- **THEN** 앞의 50개와 `… and N more` 한 줄을 적고, 제안에서 나온 경고는 그 뒤에 따로 적는다

### Requirement: 원본 디스크의 차례를 정해 첫 디스크로 부팅한다

노드는 원본의 컨트롤러와 주소로 디스크의 차례를 정해 `disk0`부터 이름을 붙이고, 새 VM은 그 첫 디스크에만 부팅 차례 1을 주어야 한다(SHALL).

#### Scenario: OVF의 디스크 차례

- **GIVEN** OVF에 SCSI 컨트롤러 둘이 주소 1, 0의 차례로 적혀 있고 디스크가 하나씩 있다
- **WHEN** OVA를 올린다
- **THEN** 주소 0인 컨트롤러의 디스크가 `disk0`이다
- **AND** 컨트롤러 종류가 여럿이면 처음 나온 종류의 디스크가 먼저이고, 한 컨트롤러 안에서는 디스크의 주소 차례다

#### Scenario: `.vmx`의 디스크 차례

- **WHEN** ESXi 원본에 IDE, SATA, SCSI, NVMe 디스크가 있고 `bios.hddOrder`가 없다
- **THEN** 디스크는 IDE, SATA, SCSI, NVMe 차례이고 한 종류 안에서는 버스와 유닛 번호 차례다

#### Scenario: 원본이 부팅 디스크를 적었다

- **WHEN** `.vmx`의 `bios.hddOrder`가 `scsi0:1`이다
- **THEN** `scsi0:1`의 디스크가 `disk0`이고 새 VM은 그 디스크로 부팅한다

### Requirement: 지문을 확인하기 전에는 ESXi에 자격 증명을 보내지 않는다

노드는 ESXi 인증서의 SHA-256 지문이 요청의 지문과 같을 때만 사용자 이름과 비밀번호를 보내야 한다(SHALL).

#### Scenario: 지문을 주지 않는다

- **WHEN** `fingerprint` 없이 `POST /vm-imports/esxi/browse`를 부른다
- **THEN** 409 `untrusted_certificate`이고 `details.fingerprint`는 서버 인증서의 지문이다

#### Scenario: 지문이 다르다

- **WHEN** 서버 인증서와 다른 지문을 준다
- **THEN** 409 `fingerprint_mismatch`이고 서버는 자격 증명을 받지 않는다

#### Scenario: 지문의 모양이 틀렸다

- **WHEN** 콜론과 공백을 뺀 16진 64자가 아닌 지문을 준다
- **THEN** 연결하지 않고 400이다
- **AND** 모양이 맞으면 대소문자, 콜론, 공백은 견줄 때 가리지 않는다

#### Scenario: 연결이나 로그인이 실패한다

- **WHEN** ESXi에 연결할 수 없다
- **THEN** 502 `esxi_unreachable`이다
- **AND** 사용자 이름이나 비밀번호가 틀리면 400 `esxi_auth`다

#### Scenario: 웹에서 처음 보는 인증서

- **WHEN** 웹의 ESXi 작성기에서 처음 연결해 409 `untrusted_certificate`를 받는다
- **THEN** 서버의 지문을 보이고, 사용자가 믿기를 누른 뒤에만 그 지문을 넣어 다시 연결한다
- **AND** 호스트나 포트를 바꾸면 믿은 지문을 쓰지 않고 다시 묻는다

### Requirement: ESXi 찾기는 데이터스토어마다 VM을 요약한다

API는 `POST /vm-imports/esxi/browse`에 모든 데이터스토어를 합쳐 맨 위 디렉터리 500개까지에서 디렉터리마다 첫 `.vmx`를 읽은 요약을 돌려주어야 한다(SHALL).

#### Scenario: 데이터스토어 둘

- **WHEN** 믿은 지문으로 VM이 있는 데이터스토어 둘을 가진 ESXi를 찾는다 (실기 미확인)
- **THEN** 200이고 VM마다 `vmx`, 이름, 게스트 OS, vCPU, 메모리, 디스크 수, `locked`가 있다

#### Scenario: 읽을 수 없는 `.vmx`

- **WHEN** 한 VM의 `.vmx`를 해석할 수 없다
- **THEN** 그 VM에는 `error`가 있고 다른 VM은 그대로 나온다

#### Scenario: 목록을 읽지 못한 데이터스토어

- **WHEN** 데이터스토어 하나의 목록을 읽지 못했다
- **THEN** 그 데이터스토어는 응답에 표시 없이 빠지고 나머지는 나온다
- **AND** 까닭이 연결·로그인·지문의 오류면 요청 전체가 그 오류로 실패한다

#### Scenario: 켜져 있어 보이는 VM

- **WHEN** VM 디렉터리에 잠금·스왑 파일이나 일시 중단 파일 `.vmss`가 있다
- **THEN** 그 VM의 `locked`는 참이다

### Requirement: ESXi 가져오기는 데이터스토어 안의 `.vmx`로 만든다

API는 `POST /vm-imports/esxi`에서 데이터스토어 안의 상대 `.vmx` 경로만 받고, `.vmx`와 디스크 디스크립터만 읽어 단계 `ready`인 가져오기를 만들어야 한다(SHALL).

#### Scenario: VM 하나를 고른다

- **WHEN** 데이터스토어 `datastore1`의 `web01/web01.vmx`로 만든다 (실기 미확인)
- **THEN** 201이고 `spec.source.esxi`에 호스트, 데이터센터, 데이터스토어, `vmx`, 사용자, 지문이 있다
- **AND** 디스크는 아직 내려받지 않는다

#### Scenario: 데이터스토어 밖을 가리키는 경로

- **WHEN** `vmx`가 `.vmx`로 끝나지 않거나 `..` 조각이나 `\`를 담았다
- **THEN** 400 `invalid_request`다

#### Scenario: 분산 스위치나 NSX에 이은 NIC

- **WHEN** NIC가 분산 스위치나 NSX 네트워크에 이어져 있다
- **THEN** 원본 네트워크의 이름은 포트 그룹 이름(없으면 `dvs:{id}`)이나 `nsx:{id}`이고, 실행할 때 이으라는 경고가 있다

### Requirement: ESXi에서는 통째로 받을 수 있는 디스크만 받는다

노드는 스냅샷, RDM, 다른 데이터스토어의 디스크, 한 덩어리 VMFS·flat이 아닌 디스크를 가진 VM의 가져오기를 만들지 않아야 한다(SHALL).

#### Scenario: 스냅샷이 있는 VM

- **WHEN** 디스크 디스크립터가 스냅샷 디스크다 (실기 미확인)
- **THEN** 디스크의 경로와 `the VM has snapshots; consolidate or delete them in VMware first`가 든 400이다

#### Scenario: 디스크립터가 아닌 디스크

- **WHEN** 디스크 파일이 디스크립터 한도 64 KiB보다 크다
- **THEN** `only VMFS and flat disks can be imported`가 든 400이다

#### Scenario: 디스크 경로가 데이터스토어를 벗어난다

- **WHEN** `.vmx`의 디스크 경로가 `..`를 담거나 다른 데이터스토어를 가리킨다
- **THEN** 그 VM을 거절한다
- **AND** 데이터스토어를 이름 대신 볼륨 UUID로 적은 경로는 같은 데이터스토어여도 거절한다

### Requirement: 켜져 있어 보이는 ESXi VM은 경고만 한다

노드는 VM 디렉터리에 잠금·스왑·일시 중단 파일이 있으면 막지 않고 VMware에서 끄라는 경고를 가져오기에 적어야 한다(SHALL).

#### Scenario: 잠금 파일이 있다

- **WHEN** VM 디렉터리에 `.lck`로 끝나는 항목이나 `.vswp`가 있다 (실기 미확인)
- **THEN** 201이고 `the VM looks powered on (lock files found); power it off before importing` 경고가 있다

#### Scenario: 일시 중단된 VM

- **WHEN** VM 디렉터리에 `.vmss`가 있다
- **THEN** 메모리 상태를 가져오지 않는다는 경고가 있다

### Requirement: ESXi 비밀번호는 요청을 받은 노드의 메모리에만 둔다

노드는 ESXi 비밀번호를 리소스와 Task에 적지 않고 요청을 받은 노드의 메모리에만 두며, 비밀번호를 잃은 가져오기는 실행하거나 다시 시작할 때 `failed`로 바꾸어야 한다(SHALL).

#### Scenario: 리소스를 읽는다

- **WHEN** ESXi 가져오기를 `GET /vm-imports/{key}`로 읽는다
- **THEN** 원본 칸에 비밀번호가 없다

#### Scenario: 노드가 다시 시작했다

- **WHEN** 끝나지 않은 ESXi 가져오기를 가진 노드의 orbivisord가 다시 시작한다
- **THEN** 가져오기는 `failed`이고 `status.error`는 가져오기를 다시 만들라고 한다

#### Scenario: 비밀번호 없이 실행한다

- **WHEN** 원본 노드에 비밀번호가 없는 `ready` ESXi 가져오기를 그 노드에서 실행한다
- **THEN** 409 `import_failed`이고 가져오기는 `failed`가 된다
- **AND** 다른 노드에서 실행하면 202이고, 원본 노드의 Task가 실패하며 가져오기는 `failed`가 된다

#### Scenario: 꺼진 노드의 가져오기를 강제로 지운다

- **WHEN** 원본 노드가 꺼져 있는 ESXi 가져오기를 `force=true`로 지운다
- **THEN** 가져오기는 없어지지만 비밀번호는 그 노드의 orbivisord가 다시 시작할 때까지 메모리에 남는다

#### Scenario: 웹의 비밀번호

- **WHEN** 웹의 ESXi 작성기에서 연결하고 가져오기를 만든다
- **THEN** 비밀번호는 요청 본문에만 있고 주소와 브라우저 저장소에는 없다

### Requirement: 제안은 게스트 OS와 원본 하드웨어에서 정한다

노드는 원본의 게스트 OS, vCPU, 메모리, 펌웨어, 네트워크 이름으로 새 VM의 제안을 만들고 그대로 옮기지 못하는 것을 경고로 적어야 한다(SHALL).

#### Scenario: Linux 원본

- **WHEN** 원본이 Linux이고 vCPU 4개, 소켓당 코어 2개다
- **THEN** 제안은 디스크 `virtio-blk`, NIC `virtio`, 소켓 2개, 코어 2개다

#### Scenario: Windows 원본

- **WHEN** 원본이 디스크 6개 이하의 Windows다
- **THEN** 제안은 디스크 `sata`, NIC `e1000e`다
- **AND** 디스크가 7개 이상이면 `virtio-blk`를 제안하고 경고한다

#### Scenario: 이름이 같은 네트워크

- **WHEN** 원본 네트워크와 이름이 같은 Orbivisor 네트워크가 있다
- **THEN** 제안은 둘을 잇고, 이름이 같은 것이 없는 원본 네트워크는 비워 둔다

#### Scenario: 원본에 MAC이 있다

- **WHEN** 원본 NIC에 MAC 주소가 있다
- **THEN** 가져온 VM을 켜기 전에 VMware VM을 끄라는 경고가 있다

#### Scenario: 그대로 옮길 수 없는 CPU와 메모리

- **WHEN** 원본의 vCPU 5개가 소켓당 코어 2개로 나누어떨어지지 않는다
- **THEN** 소켓 1개에 코어 5개를 제안한다
- **AND** 메모리가 64 MiB보다 작거나 담을 수 없을 만큼 크면 64 MiB를 제안하고 경고한다

#### Scenario: UEFI 원본

- **WHEN** 원본의 펌웨어가 UEFI다
- **THEN** 제안도 `uefi`이고 부트 항목(NVRAM)은 옮기지 않는다는 경고가 있다

### Requirement: 실행 값은 제안보다 앞서고 원본 네트워크는 모두 이어야 한다

API는 `POST /vm-imports/{key}/run`에서 준 값은 그대로, 주지 않은 값은 제안으로 채우고, 이을 네트워크가 없는 원본 네트워크가 있으면 거절해야 한다(SHALL).

#### Scenario: 일부만 바꾼다

- **GIVEN** 제안이 `virtio-blk`와 소켓 1개다
- **WHEN** 디스크 버스만 `sata`로 주어 실행한다
- **THEN** 새 VM은 `sata`를 쓰고 소켓은 제안대로 1개다
- **AND** `import_spec`은 USB 참조를 빈 목록으로 두고 보장 메모리를 명시하지 않는다

#### Scenario: 이을 네트워크가 없다

- **WHEN** 요청에도 제안에도 원본 네트워크 `VM Network`의 짝이 없다
- **THEN** `no network mapping for`가 든 400이다

#### Scenario: SATA에 디스크가 너무 많다

- **WHEN** 디스크 7개를 `sata`로 실행한다
- **THEN** SATA 포트가 6개라는 400이다

#### Scenario: CPU 모델을 고른다

- **WHEN** `cpu_model` 없이 실행한다
- **THEN** 새 VM의 CPU 모델은 `host`다
- **AND** 버전이 없는 별칭을 주면 그때의 버전 모델로 고정해 Task에 넣는다

#### Scenario: CPU 모델을 모르는 노드가 있다

- **WHEN** 기능 `cpu-models`를 모르는 노드가 있는데 `host`·`max`가 아닌 모델이나 `cpu_flags`를 준다
- **THEN** 409 `cluster_upgrading`이고 Task를 만들지 않는다

### Requirement: 가져온 VM은 원본의 보안 표시를 옮기지 않은 꺼진 VM이다

노드는 가져온 VM을 노드가 배정되지 않은 `q35`의 꺼진 VM으로 만들고, 강화·기밀·디스크 암호화·TPM·Secure Boot·고가용성·로컬 복제·무중단 이중화를 모두 끈 채 두어야 한다(SHALL).

#### Scenario: 원본 MAC을 지킨다

- **WHEN** `keep_macs`를 주지 않고 실행한다
- **THEN** 새 VM의 NIC는 원본의 MAC을 쓰고 전원 의도는 꺼짐이다

#### Scenario: 보안 표시

- **WHEN** 어떤 원본이든 가져온다
- **THEN** 새 VM에는 강화·기밀·암호화·TPM·Secure Boot 표시가 없고, 실행 요청에 그것을 켜는 칸도 없다

#### Scenario: 새 MAC을 받는다

- **WHEN** `keep_macs`를 거짓으로 주어 실행한다
- **THEN** 새 VM의 NIC는 원본과 다른 새 MAC을 받고 원본 MAC이 겹치는지 보지 않는다

#### Scenario: 가져온 VM의 가용성 설정

- **WHEN** OVA에서 `web`을 가져온다
- **THEN** `web`의 `spec.machine`은 `q35`이고 `spec.power`는 `stopped`다
- **AND** `spec.node`, `spec.ha`, `spec.ft`가 없고 `spec.replication`은 비어 있다

### Requirement: 쉬고 있는 가져오기만 실행한다

API는 단계가 `ready`나 `importing`이고 끝나지 않은 Task가 없는 가져오기에만 Task `vm-import`를 만들어야 한다(SHALL).

#### Scenario: 실행을 시작한다

- **WHEN** `ready` 가져오기를 올바른 값으로 실행한다
- **THEN** 202와 Task `vm-import`를 주고 가져오기는 `importing`이다

#### Scenario: 이미 실행 중이다

- **WHEN** 끝나지 않은 `vm-import` Task가 있는 가져오기를 다시 실행하거나 지운다
- **THEN** 409 `import_busy`다

#### Scenario: 끝났거나 쓸 수 없는 가져오기

- **WHEN** `done`인 가져오기를 실행한다
- **THEN** 409 `import_done`이다
- **AND** `failed`인 가져오기면 409 `import_failed`다

#### Scenario: Task 없이 `importing`에 남았다

- **WHEN** 끝나지 않은 Task가 없는 `importing` 가져오기를 실행한다
- **THEN** 실행할 수 있고, 앞선 Task가 VM을 이미 만들었으면 `done`으로 바꾸고 409 `import_done`이다

#### Scenario: 실행 둘이 겹친다

- **WHEN** 같은 가져오기를 두 요청이 함께 실행한다
- **THEN** 하나만 202이고 다른 하나는 409 `import_busy`다
- **AND** Task를 만들지 못하면 가져오기를 앞 상태로 되돌린다

#### Scenario: 감사에 남는 값

- **WHEN** CPU 모델·플래그나 NUMA 값을 주어 실행한다
- **THEN** 감사 설명에 가져오기 이름, 새 VM 이름, 그 값이 남는다

### Requirement: 실행 요청은 디스크를 옮기기 전에 거절할 것을 거절한다

API는 Task를 만들기 전에 VM·볼륨 이름, MAC, 풀, 네트워크, 하드웨어 값, 원본 노드의 상태를 확인해야 한다(SHALL).

#### Scenario: 이름이 겹친다

- **WHEN** 새 VM의 이름이나 볼륨 이름 `{VM 이름}-disk0`을 이미 쓰고 있다
- **THEN** 409 `name_taken`이고 가져오기는 `ready`다

#### Scenario: 풀을 원본 노드에서 쓸 수 없다

- **WHEN** 원본 노드가 풀의 노드 목록에 없다
- **THEN** 409 `pool_not_on_node`다

#### Scenario: MAC이 겹친다

- **WHEN** 다른 VM이 원본의 MAC을 쓰고 있고 `keep_macs`가 참이다
- **THEN** 409 `mac_in_use`다

#### Scenario: 없는 이름이나 틀린 값

- **WHEN** 없는 풀, 없는 네트워크, 소켓 0개를 준다
- **THEN** 400 `invalid_request`다

#### Scenario: 원본 노드를 쓸 수 없다

- **WHEN** 원본 노드가 꺼져 있거나 클러스터에 없다
- **THEN** 409 `node_offline`이다
- **AND** 풀이 그 노드에서 준비되지 않았으면 409 `pool_unavailable`이다

#### Scenario: NIC의 주소를 정한다

- **WHEN** `ips`가 원본 NIC보다 많거나 한 NIC에 IPv4 주소를 둘 준다
- **THEN** 400 `invalid_request`다
- **AND** 기능 `sdn`을 모르는 노드가 있으면 409 `cluster_upgrading`이고, 요청 뒤에 다른 VM이 그 주소를 쓰면 다른 주소로 바꾸지 않고 Task가 실패한다

### Requirement: 실행은 새 VM이 놓일 자리의 권한을 본다

API는 실행을 부른 주체에게 `folder`를 주든 주지 않든 루트의 `vm.create`가 있고, 고른 네트워크·풀·CPU 설정을 쓸 권한이 모두 있을 때만 Task를 만들어야 한다(SHALL).

#### Scenario: 폴더에만 만들 권한이 있다

- **GIVEN** 사용자의 `vm.create`는 폴더 `/teamA`에만 있다
- **WHEN** `folder`를 `/teamA`로 주어 실행한다
- **THEN** 실행하지 못한다. 가져오기를 볼 수 있으면 403, 볼 수 없으면 404다

#### Scenario: 네트워크와 풀의 권한

- **WHEN** 이은 네트워크의 `network.assign`이나 풀의 `storage.allocate`가 없다
- **THEN** 403이고, 그 네트워크나 풀을 볼 수도 없으면 404다
- **AND** 네트워크 `user`는 권한을 보지 않고, 공용 풀은 공간의 구성원이면 쓸 수 있다

#### Scenario: 제한된 CPU 플래그를 켠다

- **WHEN** 클러스터 관리자가 아닌 주체가 제한된 플래그를 `cpu_flags`로 켠다
- **THEN** 403 `cpu_flag_restricted`다

#### Scenario: 전용 CPU를 요청한다

- **WHEN** `vm.dedicated`가 없는 주체가 전용 CPU나 hugepages로 실행한다
- **THEN** 403이다

#### Scenario: 폴더를 모르는 노드가 있다

- **WHEN** 기능 `folders`가 켜지지 않은 클러스터에서 `folder`를 준다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 실행은 폴더 할당량을 먼저 본다

API는 새 VM의 vCPU·메모리·전용 CPU와 원본 디스크 용량의 합이 새 VM이 놓일 폴더나 그 조상의 할당량을 넘으면 Task를 만들지 않아야 한다(SHALL).

#### Scenario: 디스크 할당량을 넘는다

- **WHEN** 원본 디스크 용량의 합이 폴더에 남은 디스크 할당량보다 크다
- **THEN** 409 `quota_exceeded`이고 가져오기는 `ready`다

#### Scenario: 변환한 디스크가 적힌 용량보다 크다

- **GIVEN** 원본이 적은 용량은 할당량 안이지만 변환한 볼륨의 실제 크기는 할당량을 넘는다
- **WHEN** Task가 디스크를 옮긴 뒤 VM을 저장한다
- **THEN** 저장이 거절되어 Task가 실패하고 만든 볼륨을 지운다

### Requirement: 실행에는 가장 큰 디스크만큼의 여유가 필요하다

노드는 업로드 디렉터리에 디스크의 크기(OVA는 묶음 안 파일의 크기, ESXi는 디스크의 용량)와 1 GiB를 더한 여유가 없으면 그 디스크를 꺼내거나 내려받지 않아야 한다(SHALL).

#### Scenario: 요청 때 모자라다

- **WHEN** 원본 노드에서 실행을 부르는데 그 노드의 여유가 가장 큰 디스크를 받기에 모자라다
- **THEN** 507 `insufficient_storage`다

#### Scenario: 실행 중에 모자라졌다

- **WHEN** Task가 디스크를 꺼내기 직전에 여유가 모자라다
- **THEN** Task는 `not enough space in the upload directory`로 실패하고 가져오기는 `ready`로 돌아간다

#### Scenario: 다른 노드에서 부른다

- **WHEN** 원본 노드의 여유가 모자란데 다른 노드에서 실행을 부른다
- **THEN** 요청 때는 여유를 보지 않아 202이고, 원본 노드의 Task가 실패하며 가져오기는 `ready`로 돌아간다

### Requirement: Task는 원본 노드에서 디스크마다 볼륨 하나를 만든다

노드는 원본 디스크를 하나씩 풀의 기본 형식 볼륨 `{VM 이름}-disk{i}`로 바꾸고, 모두 준비된 뒤 VM을 만들고 노드에 둔 원본 파일과 자격 증명을 지워야 한다(SHALL).

#### Scenario: OVA를 가져온다

- **WHEN** 디스크 하나인 OVA 가져오기 `web01`을 VM 이름 `web`으로 실행한다
- **THEN** 볼륨 `web-disk0`의 내용은 원본 디스크와 같고 VM `web`은 꺼져 있다
- **AND** 가져오기는 `done`이고 `status.vm`은 새 VM이며 올린 OVA는 지워졌다

#### Scenario: ESXi에서 가져온다

- **WHEN** ESXi 가져오기를 실행한다 (실기 미확인)
- **THEN** 노드가 디스크를 통째로 내려받아 볼륨으로 바꾸고 꺼진 VM을 만든다

#### Scenario: 오래 걸리는 변환

- **WHEN** 변환이 Task의 기본 제한 시간을 넘는다
- **THEN** Task는 시간 때문에 실패하지 않는다

#### Scenario: 줄에서 기다린 사이 바뀌었다

- **WHEN** Task가 시작할 때 새 VM의 이름이나 원본 MAC을 다른 VM이 쓰고 있거나 풀을 쓸 수 없다
- **THEN** 디스크를 옮기기 전에 실패한다
- **AND** 볼륨 이름만 그새 쓰였으면 실패하지 않고 `web-disk0-2`처럼 번호를 붙인다

#### Scenario: 실행을 취소한다

- **WHEN** 도는 `vm-import` Task의 취소를 요청한다
- **THEN** 409 `not_cancellable`이다
- **AND** Task는 진행률을 적지 않고, 실패한 뒤의 실행은 디스크를 처음부터 다시 꺼내거나 받는다

### Requirement: 원본과 다르거나 다른 파일을 가리키는 디스크는 볼륨이 되지 않는다

노드는 `.mf`의 해시나 디스크립터의 길이와 다른 디스크, 다른 파일을 가리키는 디스크를 만나면 Task를 실패시켜야 한다(SHALL).

#### Scenario: 해시가 다르다

- **WHEN** `.mf`의 해시와 디스크가 다른 OVA를 실행한다
- **THEN** 올리기는 받았지만 Task는 `checksum mismatch for`로 실패하고 볼륨이 남지 않는다

#### Scenario: 받은 길이가 다르다

- **WHEN** ESXi가 디스크립터의 용량과 다른 길이를 보낸다
- **THEN** Task가 실패하고 볼륨이 남지 않는다

#### Scenario: 다른 파일을 가리키는 VMDK

- **WHEN** OVA의 디스크가 다른 파일을 가리키는 텍스트 디스크립터뿐인 VMDK다
- **THEN** 이미지를 열기 전에 Task가 실패하고 볼륨이 남지 않는다
- **AND** 다른 꼴의 이미지는 `qemu-img info`로 읽은 파일 가운데 자기 아닌 것이 있으면 변환하지 않고 실패한다

### Requirement: 실패한 실행은 흔적을 지우고 다시 실행할 수 있다

노드는 실행이 VM을 만들기 전에 실패하면 만든 볼륨과 임시 파일을 지우고 까닭을 적어 가져오기를 `ready`로, ESXi 비밀번호를 잃었으면 `failed`로 바꾸어야 한다(SHALL).

#### Scenario: 다른 값으로 다시 실행한다

- **GIVEN** 실행이 실패해 가져오기가 `ready`이고 `status.error`에 까닭이 있다
- **WHEN** 다른 값으로 다시 실행한다
- **THEN** VM이 만들어지고 가져오기는 `done`이다

### Requirement: 다시 시작한 노드는 끊긴 가져오기를 정리한다

노드는 orbivisord가 시작할 때 자기 노드의 끊긴 가져오기를 VM이 있으면 `done`, 없으면 OVA는 `ready`로 ESXi는 `failed`로 바꾸고, 주인 없는 원본 디렉터리를 지워야 한다(SHALL).

#### Scenario: 실행 중에 끊겼다

- **WHEN** 끝나지 않은 Task가 없는 `importing` OVA 가져오기를 가진 노드가 다시 시작하고 VM이 없다
- **THEN** 가져오기는 `ready`이고 `status.error`는 `the import was interrupted`다
- **AND** ESXi 가져오기면 비밀번호를 잃었으므로 `failed`이고, VM이 이미 있으면 어느 쪽이든 `done`이고 원본을 지운다

#### Scenario: 원본 파일이 사라졌다

- **WHEN** `source.ova`가 없는 `ready` OVA 가져오기가 있다
- **THEN** 가져오기는 `failed`이고 `status.error`는 `source files are gone`이다

#### Scenario: 다른 노드의 가져오기

- **WHEN** 다른 노드가 원본을 가진 가져오기가 있다
- **THEN** 그대로 둔다

#### Scenario: VM을 만들기 바로 전에 죽었다

- **GIVEN** 볼륨을 모두 준비한 뒤 VM을 만들기 전에 orbivisord가 죽었다
- **WHEN** 노드가 다시 시작한다
- **THEN** 준비된 볼륨은 지우지 않고 남기며, 그 볼륨을 지우기 전에는 같은 VM 이름의 실행이 409 `name_taken`이다

#### Scenario: 복구 보류 중에 시작한다

- **WHEN** 클러스터가 복구 보류 중일 때 노드가 시작한다
- **THEN** 끊긴 가져오기와 원본 디렉터리를 그대로 둔다

### Requirement: 지우기는 원본만 지우고 만든 VM은 남긴다

API는 `DELETE /vm-imports/{key}`에 Task `vm-import-delete`로 노드에 둔 원본 파일·자격 증명과 가져오기를 지우고, 원본 노드가 꺼져 있으면 `force`일 때만 기록을 지워야 한다(SHALL).

#### Scenario: 끝난 가져오기를 지운다

- **WHEN** `done`인 가져오기를 지운다
- **THEN** 202이고 가져오기는 없어지며 만든 VM과 볼륨, VMware의 원본 VM은 남는다

#### Scenario: 원본 노드가 꺼져 있다

- **WHEN** 원본 노드가 오프라인인 가져오기를 `force` 없이 지운다
- **THEN** 409 `node_offline`이다
- **AND** `force=true`면 200이고 `message`가 파일이 그 노드에 남는다고 알린다

#### Scenario: 살아 있는 노드에 `force`를 준다

- **WHEN** 원본 노드가 살아 있는 가져오기를 `force=true`로 지운다
- **THEN** 202이고 Task가 원본 파일까지 지운다
- **AND** 끝나지 않은 Task가 있으면 `force=true`여도 409 `import_busy`다

### Requirement: 가져오기는 루트의 권한으로만 다룬다

API는 폴더에 속하지 않는 가져오기를 루트의 `system.read`로 읽게 하고 루트의 `vm.create`로 만들고 실행하고 지우게 해야 한다(SHALL).

#### Scenario: 뷰어

- **WHEN** 루트의 뷰어가 가져오기를 올리거나 실행하거나 지운다
- **THEN** 403이다
- **AND** `GET /vm-imports`와 `GET /vm-imports/{key}`는 읽을 수 있다

#### Scenario: 폴더의 권한만 있는 사용자

- **WHEN** 폴더 하나의 권한만 있는 사용자가 `GET /vm-imports`를 부른다
- **THEN** 목록이 비어 있다

### Requirement: CLI는 검토할 것을 보이고 실행이 끝날 때까지 기다린다

CLI는 `import ova`, `import esxi-browse`, `import esxi`, `import list`, `import get`, `import run`, `import delete`로 가져오기를 다루고 비밀번호를 인자로 받지 않아야 한다(SHALL).

#### Scenario: OVA를 올린다

- **WHEN** `import ova web01.ova --name web01`을 실행한다
- **THEN** CLI는 서버에 먼저 확인한 뒤 파일 이름과 함께 올리고 `import get web01`로 검토하라고 알린다

#### Scenario: 원본 이름 없는 `--net`

- **GIVEN** 원본 네트워크가 둘이다
- **WHEN** `import run web01 --name web --pool local --net lan`을 실행한다
- **THEN** 실행하지 않고 `--net lan needs SOURCE=NETWORK`로 원본 네트워크를 알린다

#### Scenario: 믿지 않은 인증서

- **WHEN** `--fingerprint` 없이 `import esxi-browse`를 실행한다
- **THEN** 서버의 지문을 보이고 확인한 뒤 `--fingerprint`로 다시 하라고 알린다

#### Scenario: ESXi 비밀번호를 받는 차례

- **WHEN** `--password-file` 없이 `import esxi-browse`를 실행한다
- **THEN** 환경 변수 `ORBIVISOR_ESXI_PASSWORD`를 쓰고, 그것도 없으면 터미널에서 묻는다

#### Scenario: 오래 걸리는 실행과 강제 지우기

- **WHEN** `import run`으로 큰 디스크를 가져온다
- **THEN** CLI는 Task가 끝날 때까지 24시간까지 기다린다
- **AND** `import delete web01 --force`가 기록만 지웠으면 파일이 남은 노드를 알리는 서버의 글을 보인다

### Requirement: 웹은 필요한 것을 모두 고른 뒤에만 만들고 실행한다

웹은 `/migrations/-new`의 OVA·ESXi 작성기와 `/imports/:name`에서 원본·이름·풀·네트워크 가운데 빠지거나 겹친 것이 있으면 요청을 보내지 않고 그 칸에 알려야 한다(SHALL).

#### Scenario: 볼륨 이름이 겹친다

- **GIVEN** 볼륨 `web01-disk0`이 이미 있다
- **WHEN** VM 이름 `web01`로 실행을 누른다
- **THEN** 만들 볼륨이 이미 있다고 알린다

#### Scenario: 실행할 수 없는 사용자

- **WHEN** 루트의 `vm.create`가 없는 사용자가 화면을 연다
- **THEN** 원본은 보이고 실행 양식과 지우기 단추는 없다

#### Scenario: OVA를 올리고 이어서 맞춘다

- **WHEN** OVA 작성기에서 `Web01.ova`와 이름 `web02`로 만든다
- **THEN** 서버에 먼저 확인한 뒤 진행률을 보이며 올리고, 같은 화면이 대상 맞추기로 바뀌어 제안으로 채운 값과 원본 노드에서 여유가 가장 큰 풀을 보인다
- **AND** 올리기가 거절되면 그 자리에 까닭을 보이고 다시 올릴 수 있다

#### Scenario: ESXi의 VM을 고른다

- **WHEN** ESXi 작성기의 VM 목록에 읽지 못한 VM과 `Web Server 01`이 있다
- **THEN** 읽지 못한 VM은 까닭과 함께 고를 수 없고, `Web Server 01`을 고르면 가져오기 이름 `web-server-01`을 제안한다
- **AND** 사용자가 고친 이름은 다른 VM을 골라도 그대로 둔다

#### Scenario: 클러스터의 CPU 기준이 있다

- **GIVEN** 클러스터에 CPU 기준 모델이 있다
- **WHEN** `/imports/:name`의 실행 양식을 연다
- **THEN** CPU 모델은 `host`가 아니라 `cluster`가 골라져 있다

#### Scenario: 실행이 실패해 돌아왔다

- **GIVEN** 메모리를 2048로 고쳐 실행했다
- **WHEN** 실행이 실패해 가져오기가 `ready`로 돌아온다
- **THEN** 양식에 고친 값이 남아 있고 다시 실행할 수 있다

#### Scenario: 꺼진 노드의 가져오기를 지운다

- **WHEN** 원본 노드가 꺼진 가져오기를 웹에서 지운다
- **THEN** 지우지 못하고 `orbivisorctl import delete {이름} --force`로 지우는 방법을 알린다

### Requirement: 디스크 이미지로 이전하며 이미지로도 남기면 VM은 복사본으로 만든다

웹의 디스크 이미지 작성기는 이미지로도 남기기를 고르면 고른 볼륨을 이미지로 표시하고 VM은 복사본 볼륨 `{VM 이름}-disk`로 만들어야 한다(SHALL).

#### Scenario: 이미지로도 남긴다

- **GIVEN** 풀 `fast`에 어느 VM에도 붙지 않은 볼륨 `upload`가 있다
- **WHEN** 그 볼륨과 VM 이름 `web`을 고르고 이미지로도 남기기를 골라 만든다
- **THEN** 같은 풀에 복사본 `web-disk`를 만들어 다 될 때까지 기다린 뒤, `PUT /volumes/{key}/role`로 `upload`를 이미지로 표시하고, `web-disk`를 첫 디스크로 쓰는 VM `web`을 만든다

#### Scenario: 남기지 않는다

- **WHEN** 이미지로도 남기기를 고르지 않고 만든다
- **THEN** 복사본 없이 고른 볼륨을 첫 디스크로 쓰는 VM을 만든다

#### Scenario: 복사본의 이름을 이미 쓴다

- **WHEN** 볼륨 `web-disk`가 이미 있는데 VM 이름 `web`으로 이미지로도 남기려 한다
- **THEN** 요청을 보내지 않고 그 이름의 볼륨이 있다고 알린다

#### Scenario: 이미지 라이브러리를 모르는 노드가 있다

- **WHEN** 기능 `image-library`를 모르는 노드가 있다
- **THEN** 이미지로도 남기는 선택지를 보이지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| OVA의 사전 확인과 올리기는 같은 검사를 쓴다 | `crates/orbivisor-api/src/vm_imports.rs::check_new`, `crates/orbivisor-api/src/vm_imports.rs::check_ova` | `crates/orbivisor-api/tests/vm_imports.rs::check_and_upload_reject_with_the_same_codes`, `crates/orbivisor-api/tests/vm_imports.rs::witness_nodes_do_not_take_uploads` | 시험 |
| 올린 OVA는 원본과 제안이 든 가져오기가 된다 | `crates/orbivisor-api/src/vm_imports.rs::upload_ova`, `crates/orbivisor-api/src/vm_imports/ova.rs::parse_ova` | `crates/orbivisor-api/tests/vm_imports.rs::uploads_an_ova_and_proposes_a_vm` | 시험 |
| 끝내지 못한 올리기는 남지 않는다 | `crates/orbivisor-api/src/vm_imports.rs::upload_ova`, `crates/orbivisor-api/src/vm_imports.rs::DirGuard` | `crates/orbivisor-api/tests/vm_imports.rs::invalid_ova_is_rejected_and_removed` | 시험 |
| OVA는 온전한 tar와 OVF 하나여야 한다 | `crates/orbivisor-api/src/vm_imports/ova.rs::read_index`, `crates/orbivisor-api/src/vm_imports/ova.rs::parse_ova` | `crates/orbivisor-api/tests/ova.rs::rejects_broken_archives`, `crates/orbivisor-api/tests/ova.rs::limits_name_length_and_entry_count`, `crates/orbivisor-api/tests/ova.rs::rejects_bad_ova_layouts`, `crates/orbivisor-api/tests/ova.rs::pax_header_overrides_path_and_size`, `crates/orbivisor-api/tests/ova.rs::gnu_long_name_names_the_next_entry`, `crates/orbivisor-api/tests/ova.rs::parses_manifest_lines` | 시험 |
| OVF는 지원하는 디스크를 가진 VM 한 대여야 한다 | `crates/orbivisor-api/src/vm_imports/ovf.rs::parse_ovf` | `crates/orbivisor-api/tests/ova.rs::rejects_unsupported_ovf`, `crates/orbivisor-api/tests/ova.rs::limits_disks_and_nics` | 시험 |
| 옮기지 않는 장치와 확인하지 못하는 것은 경고로 알린다 | `crates/orbivisor-api/src/vm_imports/ova.rs::parse_ova`, `crates/orbivisor-api/src/vm_imports/ovf.rs::parse_ovf`, `crates/orbivisor-api/src/vm_imports/ova.rs::cap_warnings`, `crates/orbivisor-api/src/vm_imports/vmx.rs::vmx_to_source` | `crates/orbivisor-api/tests/ova.rs::parses_vsphere_ovf`, `crates/orbivisor-api/tests/ova.rs::unsupported_manifest_digest_is_a_warning`, `crates/orbivisor-api/tests/ova.rs::warnings_are_unique_and_capped`, `crates/orbivisor-api/tests/vmx.rs::warns_about_devices_that_are_not_imported`, `crates/orbivisor-api/tests/vmx.rs::hdd_order_puts_the_boot_disk_first` | 시험 |
| 원본 디스크의 차례를 정해 첫 디스크로 부팅한다 | `crates/orbivisor-api/src/vm_imports/ovf.rs::parse_ovf`, `crates/orbivisor-api/src/vm_imports/vmx.rs::vmx_to_source`, `crates/orbivisor-api/src/vm_imports.rs::import_spec` | `crates/orbivisor-api/tests/ova.rs::orders_controllers_of_a_kind_by_address`, `crates/orbivisor-api/tests/vmx.rs::orders_disks_by_controller_bus_and_unit`, `crates/orbivisor-api/tests/vmx.rs::hdd_order_puts_the_boot_disk_first`, `crates/orbivisor-api/tests/vm_import_tasks.rs::imports_an_ova_into_a_stopped_vm` | 시험 |
| 지문을 확인하기 전에는 ESXi에 자격 증명을 보내지 않는다 | `crates/orbivisor-api/src/vmware/http.rs::connect`, `crates/orbivisor-api/src/vm_imports.rs::esxi_error`, `crates/orbivisor-api/src/vm_imports.rs::check_fingerprint`, `crates/orbivisor-types/src/vm_import.rs::normalize_fingerprint`, `web/src/migrate/create/esxi.tsx::esxiSpec` | `crates/orbivisor-api/tests/esxi.rs::a_wrong_fingerprint_fails_before_any_credentials_are_sent`, `crates/orbivisor-api/tests/esxi.rs::without_a_fingerprint_the_server_fingerprint_is_returned_untrusted`, `crates/orbivisor-api/tests/vm_imports.rs::browse_needs_a_trusted_fingerprint`, `crates/orbivisor-types/src/vm_import.rs::normalizes_fingerprints`, `web/src/migrate/create/esxi.test.tsx` | 시험 |
| ESXi 찾기는 데이터스토어마다 VM을 요약한다 | `crates/orbivisor-api/src/vm_imports.rs::browse_esxi`, `crates/orbivisor-api/src/vm_imports.rs::browse_dir` | `crates/orbivisor-api/tests/vm_imports.rs::browse_lists_vms_on_every_datastore`, `crates/orbivisor-api/tests/vm_imports.rs::detects_powered_on_vms_and_disks_without_descriptors` | 시험 |
| ESXi 가져오기는 데이터스토어 안의 `.vmx`로 만든다 | `crates/orbivisor-api/src/vm_imports.rs::create_esxi`, `crates/orbivisor-api/src/vm_imports.rs::valid_vmx_path`, `crates/orbivisor-api/src/vm_imports/vmx.rs::vmx_to_source` | `crates/orbivisor-api/tests/vm_imports.rs::creates_an_import_from_esxi`, `crates/orbivisor-api/tests/vm_imports.rs::esxi_import_rejects_what_it_cannot_import`, `crates/orbivisor-api/tests/vmx.rs::nics_on_a_distributed_switch_use_the_port_group`, `crates/orbivisor-api/tests/vmx.rs::nics_on_an_nsx_network_use_the_opaque_network_id` | 시험 |
| ESXi에서는 통째로 받을 수 있는 디스크만 받는다 | `crates/orbivisor-api/src/vm_imports/vmx.rs::check_flat`, `crates/orbivisor-api/src/vm_imports/vmx.rs::disk_path` | `crates/orbivisor-api/tests/vmx.rs::rejects_snapshots_rdm_and_other_layouts`, `crates/orbivisor-api/tests/vmx.rs::resolves_disk_paths_in_the_datastore`, `crates/orbivisor-api/tests/vm_imports.rs::detects_powered_on_vms_and_disks_without_descriptors` | 시험 |
| 켜져 있어 보이는 ESXi VM은 경고만 한다 | `crates/orbivisor-api/src/vm_imports.rs::create_esxi` | `crates/orbivisor-api/tests/vm_imports.rs::detects_powered_on_vms_and_disks_without_descriptors` | 시험 |
| ESXi 비밀번호는 요청을 받은 노드의 메모리에만 둔다 | `crates/orbivisor-api/src/vm_imports.rs::ImportCredentials`, `crates/orbivisor-api/src/vm_imports.rs::check_credentials`, `crates/orbivisor-api/src/vm_imports.rs::sweep`, `crates/orbivisor-api/src/vm_imports.rs::delete_import`, `web/src/migrate/create/esxi.tsx::esxiSpec` | `crates/orbivisor-types/src/vm_import.rs::esxi_source_has_no_password`, `crates/orbivisor-api/tests/vm_imports.rs::esxi_run_without_credentials_fails_the_import`, `crates/orbivisor-api/tests/vm_imports.rs::startup_fails_esxi_imports_whose_credentials_are_lost`, `crates/orbivisor-api/tests/vm_import_tasks.rs::esxi_import_without_credentials_fails`, `web/src/migrate/create/esxi.test.tsx` | 시험 |
| 제안은 게스트 OS와 원본 하드웨어에서 정한다 | `crates/orbivisor-types/src/vm_import.rs::propose` | `crates/orbivisor-types/src/vm_import.rs::linux_gets_virtio`, `crates/orbivisor-types/src/vm_import.rs::windows_gets_sata_and_e1000e`, `crates/orbivisor-types/src/vm_import.rs::splits_cores_into_sockets`, `crates/orbivisor-types/src/vm_import.rs::too_many_sata_disks_fall_back_to_virtio_blk`, `crates/orbivisor-types/src/vm_import.rs::maps_networks_with_the_same_name`, `crates/orbivisor-types/src/vm_import.rs::source_macs_warn_to_power_off_the_original`, `crates/orbivisor-types/src/vm_import.rs::small_memory_becomes_minimum_with_warning`, `crates/orbivisor-types/src/vm_import.rs::huge_memory_becomes_minimum_with_warning`, `crates/orbivisor-types/src/vm_import.rs::uefi_warns_about_boot_entries` | 시험 |
| 실행 값은 제안보다 앞서고 원본 네트워크는 모두 이어야 한다 | `crates/orbivisor-api/src/vm_imports.rs::import_spec`, `crates/orbivisor-api/src/vm_imports.rs::run_import`, `crates/orbivisor-api/src/cpu.rs::require_cpu_feature`, `crates/orbivisor-api/src/cpu.rs::check_cpu` | `crates/orbivisor-api/src/vm_imports.rs::import_spec_takes_the_proposal_unless_the_run_overrides_it`, `crates/orbivisor-api/src/vm_imports.rs::import_spec_needs_a_mapping_for_every_source_network`, `crates/orbivisor-api/src/vm_imports.rs::import_spec_puts_at_most_six_disks_on_sata` | 시험 |
| 가져온 VM은 원본의 보안 표시를 옮기지 않은 꺼진 VM이다 | `crates/orbivisor-api/src/vm_imports.rs::import_spec` `crates/orbivisor-api/src/tasks/import.rs::import` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` | — | 코드 |
| 쉬고 있는 가져오기만 실행한다 | `crates/orbivisor-api/src/vm_imports.rs::run_import`, `crates/orbivisor-api/src/vm_imports.rs::check_idle`, `crates/orbivisor-api/src/vm_imports.rs::finish_made` | `crates/orbivisor-api/tests/vm_imports.rs::run_and_delete_need_an_idle_import`, `crates/orbivisor-api/tests/vm_imports.rs::importing_without_a_running_task_is_idle`, `crates/orbivisor-api/tests/vm_imports.rs::run_finishes_an_import_whose_vm_was_made` | 시험 |
| 실행 요청은 디스크를 옮기기 전에 거절할 것을 거절한다 | `crates/orbivisor-api/src/vm_imports.rs::run_import`, `crates/orbivisor-api/src/ipam.rs::check_requested`, `crates/orbivisor-api/src/volumes.rs::check_pool_on`, `crates/orbivisor-api/src/backups.rs::check_online` | `crates/orbivisor-api/tests/vm_imports.rs::run_checks_the_request`, `crates/orbivisor-api/tests/vm_imports.rs::importing_without_a_running_task_is_idle` | 시험 |
| 실행은 새 VM이 놓일 자리의 권한을 본다 | `crates/orbivisor-api/src/vm_imports.rs::run_import`, `crates/orbivisor-api/src/authz/mod.rs::require_in_folder`, `crates/orbivisor-api/src/numa.rs::require_privilege`, `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `crates/orbivisor-api/src/authz/owners.rs::import`, `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool`, `crates/orbivisor-api/src/cpu.rs::check_flag_privilege` | — | 코드 |
| 실행은 폴더 할당량을 먼저 본다 | `crates/orbivisor-api/src/vm_imports.rs::run_import`, `crates/orbivisor-api/src/quota.rs::precheck`, `crates/orbivisor-types/src/quota.rs::FolderUsage`, `crates/orbivisor-api/src/tasks.rs::mark_ready`, `crates/orbivisor-cluster/src/folders.rs::quota_check` | — | 코드 |
| 실행에는 가장 큰 디스크만큼의 여유가 필요하다 | `crates/orbivisor-api/src/vm_imports.rs::check_extract_space`, `crates/orbivisor-api/src/tasks/import.rs::fetch` | `crates/orbivisor-api/tests/vm_imports.rs::esxi_run_needs_space_for_the_largest_disk`, `crates/orbivisor-api/tests/vm_import_tasks.rs::extract_needs_space_in_the_upload_directory` | 시험 |
| Task는 원본 노드에서 디스크마다 볼륨 하나를 만든다 | `crates/orbivisor-api/src/tasks/import.rs::import`, `crates/orbivisor-api/src/tasks.rs::execute`, `crates/orbivisor-api/src/tasks/clone.rs::volume_name`, `crates/orbivisor-api/src/disk_move.rs::cancel_task` | `crates/orbivisor-api/tests/vm_import_tasks.rs::imports_an_ova_into_a_stopped_vm`, `crates/orbivisor-api/tests/vm_import_tasks.rs::imports_from_esxi_into_a_stopped_vm`, `crates/orbivisord/tests/vm_import.rs::ova_import_creates_a_stopped_vm_with_the_disk_contents`, `crates/orbivisor-api/tests/vm_import_tasks.rs::failed_run_can_be_run_again_with_other_values`, `crates/orbivisor-api/src/tasks/clone.rs::volume_name_joins_cuts_and_numbers` | 시험 |
| 원본과 다르거나 다른 파일을 가리키는 디스크는 볼륨이 되지 않는다 | `crates/orbivisor-api/src/vm_imports/ova.rs::extract`, `crates/orbivisor-api/src/vm_imports/esxi.rs::download`, `crates/orbivisor-api/src/tasks/import.rs::fetch`, `crates/orbivisor-driver/src/storage.rs::check_image`, `crates/orbivisor-driver/src/storage.rs::check_source_header` | `crates/orbivisor-api/tests/vm_import_tasks.rs::checksum_mismatch_fails_and_leaves_no_volumes`, `crates/orbivisor-api/tests/vm_import_tasks.rs::esxi_download_of_the_wrong_length_fails_and_leaves_no_volumes` | 시험 |
| 실패한 실행은 흔적을 지우고 다시 실행할 수 있다 | `crates/orbivisor-api/src/tasks/import.rs::discard` | `crates/orbivisor-api/tests/vm_import_tasks.rs::failed_run_can_be_run_again_with_other_values`, `crates/orbivisor-api/tests/vm_imports.rs::run_starts_a_task_and_failure_returns_to_ready`, `crates/orbivisor-api/tests/vm_import_tasks.rs::esxi_import_without_credentials_fails` | 시험 |
| 다시 시작한 노드는 끊긴 가져오기를 정리한다 | `crates/orbivisor-api/src/vm_imports.rs::sweep`, `crates/orbivisor-api/src/tasks.rs::sweep_orphans`, `crates/orbivisor-api/src/restore_hold.rs::active` | `crates/orbivisor-api/tests/vm_imports.rs::startup_sweeps_import_directories`, `crates/orbivisor-api/tests/vm_imports.rs::startup_returns_interrupted_imports_to_ready`, `crates/orbivisor-api/tests/vm_imports.rs::startup_finishes_imports_whose_vm_was_made`, `crates/orbivisor-api/tests/vm_imports.rs::startup_fails_esxi_imports_whose_credentials_are_lost` | 시험 |
| 지우기는 원본만 지우고 만든 VM은 남긴다 | `crates/orbivisor-api/src/vm_imports.rs::delete_import`, `crates/orbivisor-api/src/tasks/import.rs::delete` | `crates/orbivisor-api/tests/vm_imports.rs::delete_removes_files_and_force_forgets_an_unreachable_import`, `crates/orbivisor-api/tests/vm_import_tasks.rs::imports_an_ova_into_a_stopped_vm`, `crates/orbivisor-api/tests/vm_imports.rs::run_and_delete_need_an_idle_import` | 시험 |
| 가져오기는 루트의 권한으로만 다룬다 | `crates/orbivisor-api/src/authz/owners.rs::import`, `crates/orbivisor-types/src/authz.rs::kind_privilege` | `crates/orbivisor-api/tests/vm_imports.rs::operators_upload_and_viewers_only_read`, `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` | 시험 |
| CLI는 검토할 것을 보이고 실행이 끝날 때까지 기다린다 | `crates/orbivisorctl/src/cli.rs::import`, `crates/orbivisorctl/src/cli.rs::import_run_body`, `crates/orbivisorctl/src/cli.rs::esxi_password`, `crates/orbivisorctl/src/client.rs::IMPORT_WAIT` | `crates/orbivisorctl/src/cli.rs::import_ova_checks_then_uploads_with_the_file_name`, `crates/orbivisorctl/src/cli.rs::import_run_builds_the_body`, `crates/orbivisorctl/src/cli.rs::import_run_reads_the_import_for_a_bare_net_and_waits`, `crates/orbivisorctl/src/cli.rs::import_esxi_explains_an_untrusted_certificate`, `crates/orbivisorctl/src/cli.rs::parses_import_esxi_commands`, `crates/orbivisorctl/src/cli.rs::import_delete_force_shows_the_server_message` | 시험 |
| 웹은 필요한 것을 모두 고른 뒤에만 만들고 실행한다 | `web/src/imports/ImportPage.tsx::ImportPage`, `web/src/imports/imports.ts::validateRun`, `web/src/migrate/create/ova.tsx::ovaProblems`, `web/src/migrate/create/esxi.tsx::esxiProblems`, `web/src/migrate/create/target.tsx::targetProblems`, `web/src/migrate/create/ImportTarget.tsx::ImportTarget` | `web/src/imports/ImportPage.test.tsx`, `web/src/imports/imports.test.ts`, `web/src/migrate/NewMigrationPage.test.tsx`, `web/src/migrate/create/esxi.test.tsx`, `web/src/migrate/create/requests.test.ts` | 시험 |
| 디스크 이미지로 이전하며 이미지로도 남기면 VM은 복사본으로 만든다 | `web/src/migrate/create/disk.tsx::diskRequest`, `web/src/migrate/create/disk.tsx::diskProblems`, `web/src/migrate/create/disk.tsx::diskSpec` | `web/src/migrate/create/requests.test.ts` | 시험 |

## 확인 메모

- **계보**: 계획 29(OVA), 30(ESXi), 80(웹의 이전 화면), 116(이미지로도 남기기). 단계 마법사는 만들기 개편(코드 주석의 CX-10)이 작성기로 바꾸었다. 설계는
  `docs/superpowers/specs/2026-11-04-vmware-import-design.md`다.
- **실기 확인**: ESXi·vCenter의 `/folder`를 읽는 흐름은 가짜 ESXi로만 시험했고 실제 ESXi·vCenter에서는 시험하지 않았다고 안내서 "VMware에서 가져오기"와 설계의
  "알려진 틈(계획 30)"이 적었다. 그 흐름을 대표하는 시나리오에 `(실기 미확인)`을 붙였다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` "VMware에서 가져오기"의 API — 읽기는 모든 사용자다 — 루트의 `system.read`가 들어 폴더 권한만 있는 사용자의 목록은 비어 있다(대장 `D-737`·`D-740`과 같은 꼴).
    `crates/orbivisor-api/src/authz/owners.rs::import`
  - 같은 절의 "볼륨" — 블록 풀은 raw로 옮긴다 — 모든 노드가 기능 `lvm-shared-qcow2`를 알면 공유 LVM 풀은 qcow2다. `crates/orbivisor-api/src/volumes.rs::pool_default`
  - `docs/guide/folders.md` "권한 목록"과 폴더 설계 — 폴더의 `vm.create`로 그 폴더에 가져오기를 할 수 있다 — 가져오기의 실행에는 `folder`를 줘도 루트의 `vm.create`가 든다. 웹은 이미 루트로 막는다.
    `crates/orbivisor-api/src/authz_routes.rs::ROUTES`
  - 기밀 설정이 옮겨지지 않는 것은 차이 대장 `D-692`에 있다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 끝내지 못한 올리기는 남지 않는다: 길이가 없거나 다르다, 올리는 사이 이름이 쓰였다.
  - OVF는 지원하는 디스크를 가진 VM 한 대여야 한다: 하드웨어가 빠진 OVF.
  - ESXi 찾기는 데이터스토어마다 VM을 요약한다: 디렉터리 500개 한도(본문), 목록을 읽지 못한 데이터스토어.
  - ESXi 비밀번호는 요청을 받은 노드의 메모리에만 둔다: 다른 노드에서 실행(Task 쪽만 시험한다), 꺼진 노드의 가져오기를 강제로 지운다.
  - 실행 값은 제안보다 앞서고 원본 네트워크는 모두 이어야 한다: CPU 모델의 별칭 고정, 모르는 노드가 있을 때.
  - 쉬고 있는 가져오기만 실행한다: 실행 둘이 겹친다, 감사에 남는 값.
  - 실행 요청은 디스크를 옮기기 전에 거절할 것을 거절한다: 409 `pool_unavailable`, NIC의 주소.
  - 실행에는 가장 큰 디스크만큼의 여유가 필요하다: 다른 노드에서 부른다(Task 쪽만 시험한다).
  - Task는 원본 노드에서 디스크마다 볼륨 하나를 만든다: 실행을 취소한다. 번호 붙이기는 이름을 짓는 함수만 시험한다.
  - 원본과 다르거나 다른 파일을 가리키는 디스크는 볼륨이 되지 않는다: 다른 파일을 가리키는 VMDK. 같은 검사의 시험은 `volume-import`에 있다.
  - 다시 시작한 노드는 끊긴 가져오기를 정리한다: VM을 만들기 바로 전에 죽었다, 복구 보류 중에 시작한다.
  - CLI는 검토할 것을 보이고 실행이 끝날 때까지 기다린다: 환경 변수와 터미널의 차례, 24시간.
  - 디스크 이미지로 이전하며 이미지로도 남기면 VM은 복사본으로 만든다: 요청을 보내는 차례, 복사본의 이름을 이미 쓴다, 이미지 라이브러리를 모르는 노드가 있다.
- **가져온 VM의 초기 설정** — `crates/orbivisor-api/tests/vm_import_tasks.rs::imports_an_ova_into_a_stopped_vm`은 `q35`·정지·노드 미배정·원본 MAC을,
  `crates/orbivisor-api/tests/vm_import_tasks.rs::failed_run_can_be_run_again_with_other_values`는 새 MAC을 확인한다. 보안 설정과 `ft`를 비롯한 가용성 설정이 비어 있는지는 코드로 확인했다.
- **살핀 틈**(코드를 읽은 범위):
  - 올린 OVA의 항목 이름은 파일 경로로 쓰이지 않는다. 디스크는 정해진 이름으로만 꺼내고, 링크·특수 항목은 거절하며, 다른 파일을 가리키는 이미지는 변환 전에 막는다. 원본 검사는 파일·LVM·ZFS·RBD
    드라이버가 모두 같은 함수를 쓴다.
  - ESXi 비밀번호는 디버그 출력에서 가려지고, 리소스·Task·감사 설명과 읽은 오류 글에 들어가는 길을 보지 못했다. 감사는 요청 본문을 적지 않는다.
  - 대장 `Q-1026`(복원이 보지 않는 권한)과 견주면 가져오기에는 보안 그룹·ISO·GPU·노드 그룹이 들어갈 칸이 없고, 네트워크·풀·제한된 CPU 플래그·전용 CPU의 권한은 본다. 같은 빠짐은 찾지 못했다.
- **다루지 않는 것**: 원본 연결과 인벤토리 — `vmware-sources`, 여러 대의 이전, 목록 `/migrations`와 원본 카드 — `vmware-migration`, 동기화 — `vmware-sync`, 전환·되돌리기 — `vmware-cutover`,
  OVA 내보내기 — `vm-export`, 디스크 파일 하나의 가져오기와 이미지 검사의 세부 — `volume-import`, 이미지 표시와 이미지로 VM 만들기의 규칙 — `image-library`, CPU 모델·플래그의 뜻과 별칭 —
  `cpu-models`, 전용 CPU와 NUMA의 규칙 — `numa-pinning`, 할당량 계산 — `folder-quotas`, Task의 줄과 읽는 사람 — `tasks`, 실시간 갱신 — `watch-stream`, 복구 보류 — `cluster-restore`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 실행 요청이 없는 `folder`를 거절하지 않는다. 조건 — 루트의 `vm.create`가 있는 주체가 없는 id나 VM을 담지 못하는 폴더의 id를 준다. 결과 — 202이고 디스크를 모두 옮긴 뒤 VM을 저장할 때
    거절되어 Task가 실패한다. 의심하는 까닭 — VM 만들기는 같은 값을 요청에서 바로 거절한다. 앵커 — `crates/orbivisor-api/src/vm_imports.rs::run_import`,
    `crates/orbivisor-cluster/src/folders.rs::check_write`.
  - 결함 의심: 여유 확인이 자리를 잡아 두지 않는다. 조건 — 한 노드에서 올리기나 실행 여럿이 함께 돈다. 결과 — 저마다 같은 여유를 보고 통과해 남겨 둘 1 GiB까지 쓸 수 있다. 의심하는 까닭 — 상수의 주석은 그
    1 GiB가 Raft 저장소가 있는 데이터 디렉터리에 남겨 둘 여유라고 한다. 앵커 — `crates/orbivisor-api/src/volumes.rs::check_space`, `crates/orbivisor-api/src/tasks/import.rs::fetch`.
  - 결함 의심: 이미지로도 남기다 중간에 실패하면 같은 이름으로 다시 만들 수 없다. 조건 — 복사본을 만든 뒤 이미지 표시나 VM 만들기가 실패한다. 결과 — 복사본 `{VM 이름}-disk`가 남고, 다시 누르면 그 이름이
    이미 있다고 막는다. 의심하는 까닭 — 작성기는 실패한 자리에서 다시 만들게 되어 있다. 앵커 — `web/src/migrate/create/disk.tsx::diskSpec`, `web/src/migrate/create/disk.tsx::diskProblems`.
  - 의문: VM 저장의 결과를 모르면 볼륨이 남는다. 조건 — VM을 저장하다 시간이 넘거나 저장소에 닿지 못한다. 결과 — 볼륨을 지우지 않고, VM이 실제로 없으면 가져오기는 `ready`지만 같은 VM 이름의 실행은
    409 `name_taken`이다. 코드 주석은 새 VM이 볼륨을 쓸 수 있어 일부러 남긴다고 한다. 앵커 — `crates/orbivisor-api/src/tasks/clone.rs::create_vm`.
  - 의문: 루트의 `vm.create`가 있는 주체는 노드에서 임의의 호스트와 포트로 TLS 연결을 시도하게 할 수 있다. 안내서와 설계가 밝힌 동작이고 허용 목록은 없다. 앵커 —
    `crates/orbivisor-api/src/vm_imports.rs::browse_esxi`, `crates/orbivisor-api/src/vmware/http.rs::connect`.
  - 의문: 원본의 Secure Boot와 `.vmx`의 vTPM이 경고 없이 빠진다. `.vmx`는 두 키를 보지 않고 OVF는 설정 가운데 `firmware`만 본다. OVF가 vTPM을 장치 항목(`Item`)으로 적었으면 모르는 장치로 경고한다. 앵커 — `crates/orbivisor-api/src/vm_imports/vmx.rs::vmx_to_source`,
    `crates/orbivisor-api/src/vm_imports/ovf.rs::parse_ovf`.
  - 의문: 찾기가 디렉터리 500개를 넘으면 잘렸다고 알리지 않는다. 설계가 밝힌 동작이다. 앵커 — `crates/orbivisor-api/src/vm_imports.rs::browse_esxi`.
  - 의문: `.mf`에 적힌 `.ovf` 자신의 해시는 확인하지 않고 경고도 없다. 결과 — 해시와 다른 OVF의 CPU·메모리·네트워크가 그대로 제안이 된다. 안내서는 디스크의 해시만 말한다. 앵커 —
    `crates/orbivisor-api/src/vm_imports/ova.rs::parse_ova`.
  - 의문: 제안이 부른 사람이 볼 수 있는지 가리지 않고 이름이 같은 네트워크를 잇는다. 조건 — 루트의 `vm.create`를 아래로 이어지지 않는 grant(`propagate` 거짓)로만 받아 그 네트워크를 볼 수 없다. 결과 — 그 이름의 네트워크가 있음이 드러난다. 앵커 —
    `crates/orbivisor-api/src/vm_imports.rs::upload_ova`, `crates/orbivisor-api/src/vm_imports.rs::create_esxi`.
