# fleet-move

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 mobility · 계보 계획 90, 91, 94, 106, 194, 201 · 안내서 `docs/guide/fleet.md#라이브로-옮기기`, `docs/guide/fleet.md#콜드-마이그레이션`, `docs/guide/fleet.md#모르는-확정-풀기in_doubt`

## Purpose

클러스터 사이 옮기기의 보내는 쪽은 이 클러스터의 VM 하나를 원격으로 등록한 다른 클러스터로 같은 id·MAC으로 넘긴다. 켜진 채
옮기기(`fleet-migrate`)는 디스크와 메모리를 보내고, 꺼진 채 옮기기(`fleet-move`)는 디스크와 펌웨어 파일을 보낸다. 관리자가 API·CLI·웹으로
쓰며, 대상이 확정했는지 끝내 모르면 `resolve`로 푼다. 아래에서 "원본"은 보내는 클러스터나 그 노드, "대상"은 받는 클러스터다.

## Requirements

### Requirement: 옮기기는 VM의 vm.fleet_move와 원격 읽기 권한이 있어야 한다

API는 `POST /vms/{key}/fleet-migrate`, `POST /vms/{key}/fleet-move`, `POST /vms/{key}/fleet-migrate/resolve`를 그 VM에 권한 `vm.fleet_move`가 있는 사용자에게만
허락하고, 앞의 둘은 원격 클러스터를 읽을 권한도 요구해야 한다(SHALL).

#### Scenario: 다른 클러스터로 이동할 때의 공유 폴더

- **WHEN** VM에 이 클러스터의 공유 폴더가 붙어 있는데 다른 클러스터로 옮기거나 라이브 마이그레이션을 요청한다
- **THEN** `share_attached`로 거절한다. 공유 폴더 연결을 먼저 해제해야 한다

#### Scenario: operator의 요청

- **GIVEN** 내장 역할 operator에는 `vm.fleet_move`가 없다(내장 역할로는 admin만 가진다)
- **WHEN** operator가 `POST /vms/web/fleet-migrate?dry_run=true`를 부른다
- **THEN** 403이다

#### Scenario: CPU 검사를 넘기는 요청

- **WHEN** `cluster.admin`이 없는 사용자가 `{"remote": "b", "force_cpu": true}`로 `POST /vms/web/fleet-migrate`를 부른다
- **THEN** 403이고 VM은 바뀌지 않는다

### Requirement: 이 클러스터의 모든 노드가 fleet-migrate를 알릴 때만 옮긴다

API는 이 클러스터에 기능 `fleet-migrate`를 알리지 않는 노드가 있거나, 공유 LVM 디스크가 있는데 `lvm-shared-identity`를 알리지 않는 노드가 있으면
두 옮기기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 노드 셋 가운데 하나가 `fleet-migrate`를 알리지 않는다
- **WHEN** `POST /vms/web/fleet-move`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 공유 LVM 디스크

- **GIVEN** 모든 노드가 `fleet-migrate`를 알리지만 한 노드가 `lvm-shared-identity`를 알리지 않고, VM의 디스크가 VG 상태를 아는 공유 LVM 풀에 있다
- **WHEN** `POST /vms/web/fleet-migrate`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 역할에 권한 넣기

- **GIVEN** 노드 하나가 `fleet-migrate`를 알리지 않는다
- **WHEN** 권한 목록에 `vm.fleet_move`를 넣어 역할을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 대상이 모르는 기능이 필요한 VM은 보내지 않는다

API는 대상의 `GET /cluster/features`를 읽어 옮기기에 필요한 기능이 없으면 409 `remote_upgrading`으로 거절하고 `details`에 `remote`와 `feature`를 담아야 한다(SHALL).

#### Scenario: 대상이 클러스터 사이 옮기기를 모른다

- **GIVEN** 원격 `b`가 `fleet-migrate`를 알리지 않는다
- **WHEN** `POST /vms/web/fleet-migrate?dry_run=true`를 부른다
- **THEN** 409 `remote_upgrading`이고 `details.feature`는 `fleet-migrate`다

#### Scenario: VM에 따라 더 필요한 기능

- **WHEN** 공유 LVM 디스크, GPU 청구, 기밀 VM 설정 가운데 하나가 있는 VM을 보낸다
- **THEN** 차례로 `lvm-shared-identity`, `gpu`, `confidential-vm`이 대상에 없으면 409 `remote_upgrading`이다

#### Scenario: 대상에 닿지 않는다

- **WHEN** 대상이 답하지 않는다
- **THEN** 502 `remote_unreachable`이고 VM은 바뀌지 않는다

### Requirement: 켜진 채 옮기기는 다른 작업이 없는 실행 중인 VM만 받는다

API는 `POST /vms/{key}/fleet-migrate`에서 템플릿, 바쁜 VM, GPU VM, 기밀 VM, 실행 중이 아닌 VM을 409로 거절해야 한다(SHALL).

#### Scenario: 거절하는 VM

- **WHEN** 템플릿, 끝나지 않은 다른 작업이 있는 VM, GPU VM, 기밀 VM, 꺼진 VM에 차례로 요청한다
- **THEN** 409이고 코드는 차례로 `vm_is_template`, `vm_busy`, `gpu_live_migration_unsupported`, `confidential_live_migration_unsupported`, `vm_not_running`이다

#### Scenario: 이미 옮기는 중이다

- **GIVEN** VM에 옮기기 표시(`status.fleet_move`)가 있다
- **WHEN** 다시 `POST /vms/web/fleet-migrate`를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: 끝나지 않은 하드웨어 변경이나 스냅샷 Task

- **WHEN** VM의 핫플러그 Task나 스냅샷 Task가 끝나지 않았다
- **THEN** 409 `vm_busy`다

#### Scenario: 라이브 복원이나 내보내기 중이다

- **WHEN** 라이브 복원 중인 VM과, 끝나지 않은 Task `vm-export`가 있는 VM을 보낸다
- **THEN** 차례로 409 `vm_restoring`, 409 `vm_exporting`이다(꺼진 채 옮기기도 같다)

#### Scenario: 컨테이너의 클러스터 간 이동

- **WHEN** 다른 조건이 맞는 일반 격리 또는 강한 격리 컨테이너를 켜진 채 다른 클러스터로 옮긴다
- **THEN** 409 `container_unsupported`이며 대상에 예약 요청을 보내지 않는다

### Requirement: 꺼진 채 옮기기는 꺼진 VM을 받고 shutdown이면 먼저 끈다

API는 `POST /vms/{key}/fleet-move`에서 켜진 VM을 409 `vm_running`으로 거절하되, `shutdown=true`면 원하는 전원 상태를 `stopped`로 바꾸고 받아야 한다(SHALL).

#### Scenario: 켜진 VM

- **WHEN** 켜진 VM `web`에 `{"remote": "b"}`로 `POST /vms/web/fleet-move`를 부른다
- **THEN** 409 `vm_running`이다

#### Scenario: 먼저 끄고 옮긴다

- **WHEN** 켜진 VM에 `POST /vms/web/fleet-move?shutdown=true`를 부른다
- **THEN** 202이고 Task는 VM이 꺼지기를 15분까지 기다린 뒤 예약한다
- **AND** 그 안에 꺼지지 않으면 Task는 `did not stop in time`으로, 그 사이 원하는 전원 상태가 다시 켜짐이 되면 `was started again`으로 실패한다

#### Scenario: 꺼진 VM에 CPU 강제

- **WHEN** `{"remote": "b", "force_cpu": true}`로 `POST /vms/web/fleet-move`를 부른다
- **THEN** 400이다(꺼진 VM은 켤 때 CPU를 해석한다)

#### Scenario: 컨테이너의 클러스터 간 이동

- **WHEN** 다른 조건이 맞는 일반 격리 또는 강한 격리 컨테이너를 꺼진 채 다른 클러스터로 옮긴다
- **THEN** 409 `container_unsupported`이며 대상에 예약 요청을 보내지 않는다

### Requirement: 스냅샷이나 복제가 있는 VM은 보내지 않는다

API는 두 옮기기 모두에서 VM 스냅샷이나 디스크의 볼륨 스냅샷이 있으면 409 `migration_unsupported`, 다른 노드로 복제하는 VM이면 409 `vm_replicated`로 거절해야 한다(SHALL).

#### Scenario: 스냅샷

- **GIVEN** VM `web`에 스냅샷이 하나 있다
- **WHEN** `POST /vms/web/fleet-migrate?dry_run=true`를 부른다
- **THEN** 409 `migration_unsupported`이고 설명은 `delete snapshots first`로 끝난다

#### Scenario: 볼륨 스냅샷과 복제

- **WHEN** 디스크에 볼륨 스냅샷이 있는 VM과 `spec.replication`이 비어 있지 않은 VM을 보낸다
- **THEN** 차례로 409 `migration_unsupported`, 409 `vm_replicated`다

### Requirement: 꺼진 채 옮기기는 디스크가 있는 온라인 노드에서 돈다

API는 `vm-fleet-move` Task를 노드 로컬 풀의 디스크가 있는 노드에, 그런 디스크가 없으면 VM의 노드에, 그것도 없으면 요청을 받은 노드에 만들어야 한다(SHALL).

#### Scenario: 로컬 디스크가 여러 노드에 있다

- **WHEN** VM의 로컬 디스크 둘이 서로 다른 노드에 있다
- **THEN** 409 `migration_unsupported`다

#### Scenario: 그 노드가 오프라인이다

- **WHEN** 로컬 디스크가 있는 노드가 오프라인이다
- **THEN** 409 `node_offline`이다

### Requirement: 미리 보기는 대상의 판단에 원본의 경고를 더한다

API는 USB 참조 등 원본의 사전 검사를 통과한 `dry_run=true`인 요청에서 아무것도 쓰지 않고 대상의 `POST /fleet/incoming?dry_run=true`를 불러, 대상이 받으면 그 미리 보기의 경고 앞에 원본의 경고를 붙여 200으로 답하고
대상이 막으면 409 `remote_rejected`로 답해야 한다(SHALL).

#### Scenario: 다른 클러스터로 옮기기 전 장치 해제

- **WHEN** 다른 검사를 통과한 VM이 USB 장치를 하나 참조한 채 일반 또는 라이브 이동을 요청한다
- **THEN** 미리 보기 단계에서도 409 `usb_attached`로 장치 해제를 요구한다

#### Scenario: 옮길 수 있다

- **WHEN** `{"remote": "b"}`로 `POST /vms/web/fleet-migrate?dry_run=true`를 부른다
- **THEN** 200이고 `target_node`, 디스크마다 `mode`(`copy`나 `shared`), NIC마다 `network`·`l2`, `warnings`가 있다
- **AND** 두 클러스터의 VM은 바뀌지 않고 감사 기록도 남기지 않는다

#### Scenario: 원본에 남는 것

- **GIVEN** VM의 백업이 3개 있고 HA가 켜져 있다
- **WHEN** 미리 보기를 부른다
- **THEN** `warnings`에 `3 backups stay in this cluster`와 이 클러스터의 HA 보호가 끝난다는 경고가 있다

#### Scenario: 대상이 막는다

- **GIVEN** 대상에 이름이 `web`인 VM이 있다
- **WHEN** 미리 보기를 부른다
- **THEN** 409 `remote_rejected`이고 `details.code`는 `name_conflict`다
- **AND** 대상의 답이 403이면 `details.code`는 `forbidden`이다

### Requirement: 받은 옮기기는 VM에 표시를 쓰고 원본 노드의 Task로 돈다

API는 옮기기를 받으면 VM의 `status.fleet_move`에 원격·대상 클러스터 이름·Task id·단계 `reserving`·시작 시각을 쓴 뒤 켜진 채면 Task `vm-fleet-migrate`, 꺼진 채면 Task
`vm-fleet-move`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 켜진 채 옮기기

- **WHEN** `{"remote": "b"}`로 `POST /vms/web/fleet-migrate`를 부른다
- **THEN** 202이고 VM의 `status.phase`는 `migrating`이며 Task는 VM이 도는 노드에서 돈다
- **AND** 이 요청은 대상의 기능만 확인한다. 이름 겹침 같은 대상의 거절은 Task의 실패로 나타난다

#### Scenario: 꺼진 채 옮기기

- **WHEN** 꺼진 VM에 `POST /vms/web/fleet-move`를 부른다
- **THEN** 대상의 미리 보기까지 통과해야 202이고, 대상이 막으면 표시를 쓰지 않고 409 `remote_rejected`다

#### Scenario: Task를 만들지 못한다

- **WHEN** 표시를 쓴 뒤 Task 만들기가 실패한다
- **THEN** 표시를 지우고 그 오류로 답한다

### Requirement: 예약 요청은 같은 VM id와 요청의 맵을 싣는다

원본은 대상의 `POST /fleet/incoming`에 규약 판 1, 원본 클러스터의 표시 이름·고정 식별자·Task id, 원본과 같은 VM id·볼륨 id, 디스크마다 대상 풀, 네트워크·보안 그룹 맵을 보내야 한다(SHALL).

#### Scenario: 이름이 맵에 없다

- **GIVEN** 요청의 `pools`는 `{"local": "fast"}`이고 VM의 디스크는 풀 `local`과 `nfs`에 있다
- **WHEN** 예약을 보낸다
- **THEN** 대상 풀은 차례로 `fast`와 `nfs`다(맵에 없으면 같은 이름)

#### Scenario: GPU 청구

- **GIVEN** VM이 풀 `a100`(장치를 손으로 고정)과 `l4`의 GPU를 청구하고 `gpu_pools`는 `{"a100": "h100"}`이다
- **WHEN** 꺼진 채 옮긴다
- **THEN** 대상에는 `h100`과 `l4`의 청구를 보내고 고정한 장치는 뺀다

#### Scenario: 주소를 새로 받는다

- **WHEN** `{"remote": "b", "new_ips": true}`로 꺼진 채 옮긴다
- **THEN** 예약에 `new_ips: true`를 싣는다

#### Scenario: 이름과 자리

- **WHEN** `{"remote": "b", "name": "web-b", "node": "n3"}`에 대상 폴더 id를 `folder`로 더해 옮긴다
- **THEN** 예약의 VM 이름은 `web-b`이고 `node`·`folder`와 VM의 레이블을 함께 싣는다
- **AND** `name`이 없으면 원본 이름을 싣는다

#### Scenario: CephFS 풀의 정체를 보낸다

- **GIVEN** 원본 디스크를 보는 노드가 `ceph_fsid`를 알렸고 파일 시스템은 `files`, 경로는 `//vm/./a/`다
- **WHEN** 원본이 대상 클러스터에 예약을 요청한다
- **THEN** 그 디스크의 `pool_identity`는 `cephfs://<소문자 fsid>/files/vm/a`다. 빈 경로 요소와 `.`은 빼고 사용자·설정 파일은 넣지 않는다
- **AND** 경로를 생략하면 `cephfs://<소문자 fsid>/files`이고 `ceph_fsid`가 없거나 공백뿐이면 `pool_identity`를 보내지 않는다

#### Scenario: 대상이 판정에 쓰는 사실

- **WHEN** 공유 LVM 풀의 디스크와 보안 그룹이 붙은 NIC가 있는 VM을 옮긴다
- **THEN** 디스크마다 풀의 정체·VG UUID·그 VG를 준비한 노드들의 `host_id`를, 네트워크마다 L2 모양(`network_l2`)을, 보안 그룹마다 규칙의 해시를 싣는다

#### Scenario: 이름과 CA를 바꾼 원본

- **WHEN** 최초 이름과 다른 표시 이름 및 고정 식별자가 있는 클러스터가 이동을 예약한다
- **THEN** `from.cluster`에는 표시 이름, `from.ca_fingerprint`에는 고정 식별자를 담는다. 각각 없으면 최초 이름과 현재 CA 지문을 쓴다

### Requirement: 켜진 채 옮기는 예약은 VM을 켤 때 해석한 CPU를 싣는다

원본은 켜진 채 옮기는 예약에 켤 때 해석한 CPU, 원본 노드의 QEMU 판·가속기·CPU 카탈로그, 실행 중 하드웨어 기록을 싣고, 해석한 CPU를 알 수 없으면 409 `cpu_incompatible`로 거절해야 한다(SHALL).

#### Scenario: CPU 기록이 없는 VM

- **GIVEN** VM이 이름 있는 CPU 모델로 켜졌고 켤 때 해석한 CPU의 기록이 없다
- **WHEN** `POST /vms/web/fleet-migrate`를 부른다
- **THEN** 409 `cpu_incompatible`이고 다시 켠 뒤 옮기라고 알린다

#### Scenario: host나 max로 켠 VM

- **GIVEN** VM이 추가 플래그 없는 `host`나 `max`로 켜졌고 켤 때 해석한 CPU의 기록이 없다
- **WHEN** `POST /vms/web/fleet-migrate`를 부른다
- **THEN** 거절하지 않고 그 모델 이름을 플래그 없이 싣는다
- **AND** 원본 노드가 CPU 정보를 아직 알리지 않았으면 409 `cpu_incompatible`이다

#### Scenario: 꺼진 채 옮기기

- **WHEN** `POST /vms/web/fleet-move`로 옮긴다
- **THEN** CPU와 하드웨어 기록을 싣지 않아 QEMU 판이 다른 클러스터로도 옮긴다

### Requirement: 켜진 채 옮기기는 디스크를 미러한 뒤 메모리를 보낸다

원본 노드는 예약 뒤 복사 모드 디스크를 통로 채널 `nbd`로 미러하고 이어서 채널 `migration`으로 메모리를 보낸 다음 대상의 `POST /fleet/incoming/{vm}/wait`가 성공해야 확정으로 넘어가야 한다(SHALL).

#### Scenario: 복사하는 디스크 하나

- **WHEN** 로컬 디스크 하나를 쓰는 켜진 VM을 옮긴다
- **THEN** Task의 진행 단계는 `reserving`, `copying-disks`, `migrating-memory`, `committing`, `finalizing` 차례다
- **AND** QEMU는 TLS 없이 원본 노드의 유닉스 소켓 `nbd.sock`과 `migration.sock`으로 보낸다

#### Scenario: 단계마다의 한도

- **WHEN** 디스크 미러가 `[migration] disk_timeout`(기본 12시간)을 넘거나 복사량이 10분 동안 늘지 않거나, 메모리 전송이 `[migration] timeout`(기본 30분)을 넘는다
- **THEN** 그 단계가 실패하고 확정으로 넘어가지 않는다

### Requirement: 꺼진 채 옮기기는 디스크와 펌웨어 파일을 보낸다

원본 노드는 복사 모드 디스크를 하나씩 통로 채널 `nbd:<차례>`로 쓰고, UEFI 변수와 TPM 상태가 있으면 채널 `file:uefi-vars`와 `file:tpm`으로 보내야 한다(SHALL).

#### Scenario: UEFI 변수의 크기가 대상과 다르다

- **GIVEN** 대상 노드의 UEFI 변수 템플릿이 보낸 파일과 크기가 다르다
- **WHEN** UEFI VM을 꺼진 채 옮긴다
- **THEN** 옮기기는 성공하고 Task의 경고에 `do not fit the firmware of the target node`가 있다

#### Scenario: 펌웨어 파일을 보내지 못한다

- **WHEN** 파일이 256 MiB를 넘거나 대상이 오류로 답한다
- **THEN** Task는 확정하지 않고 실패한다

### Requirement: 같은 저장소의 디스크는 복사하지 않고 이미지를 지우지 않는다

원본 노드는 대상이 예약의 답에서 `shared`로 정한 디스크를 보내지 않고, 확정 뒤에도 그 볼륨의 기록만 지워야 한다(SHALL).

#### Scenario: 두 클러스터가 같은 RBD 풀을 쓴다

- **GIVEN** 원본이 알린 풀의 정체가 대상 풀과 같고 대상이 `shared`로 답했다
- **WHEN** 켜진 VM을 옮긴다
- **THEN** 디스크를 미러하지 않고 원본 클러스터의 볼륨 기록만 사라지며, 이미지는 어느 쪽도 지우지 않는다

#### Scenario: 답에 없는 디스크

- **WHEN** 예약의 답에 어떤 볼륨의 모드가 없다
- **THEN** 복사 모드로 다룬다

### Requirement: 공유 LVM 디스크는 켜진 채 옮길 때 활성화를 넘긴다

원본 노드는 VG의 정체를 아는 공유 LVM 디스크를 예약 전에 공유로 켜고, 대상이 `shared`로 정하지 않은 것은 곧바로 이 노드 전용으로 되돌리고, 확정 뒤에는 꺼야 한다(SHALL).

#### Scenario: 같은 VG를 보는 두 클러스터

- **WHEN** sanlock VG 하나를 함께 보는 클러스터로 켜진 VM을 옮긴다
- **THEN** 원본 노드는 LV를 공유로 바꾼 뒤 확정 뒤에 끄고, LV는 지우지 않는다

#### Scenario: 되돌린다

- **WHEN** 활성화를 넘긴 뒤 확정 전에 옮기기가 실패한다
- **THEN** 원본 노드가 LV를 다시 이 노드 전용으로 바꾸고, 대상이 아직 켜 두어 바꾸지 못하면 reconciler가 다시 한다

#### Scenario: 꺼진 채 옮긴다

- **WHEN** 같은 VG를 보는 클러스터로 꺼진 VM을 옮긴다
- **THEN** 디스크를 복사하지 않고, LV를 공유로도 전용으로도 바꾸지 않으며 지우지도 않는다

### Requirement: 통로는 대상 노드에 먼저 붙고 대역폭 상한을 지킨다

원본 노드는 통로 연결마다 예약이 준 대상 노드의 주소, 원격의 URL 차례로 3초씩 시도하고, 방향마다 요청의 `bandwidth_mib`(없거나 0이면 `[fleet] bandwidth_mib`)를 넘지 않게 보내야 한다(SHALL).

#### Scenario: 대상 디스크 준비가 길어진다

- **WHEN** 꺼진 VM의 대상 노드가 2초 내에 이미지 준비를 마치지 못해 `STILL_PREPARING` 문구로 응답한다
- **THEN** 원본은 1초씩 기다려 다시 연결하며 2시간 한도에 이르면 중단한다
- **AND** 같은 예약이 아직 넘겨받지 않은 새 이미지는 재사용한다

#### Scenario: 주소의 차례

- **GIVEN** 예약의 `endpoints`는 `https://10.0.0.2:8006`이고 원격의 URL은 `https://b.example/`이다
- **WHEN** 통로를 연다
- **THEN** `https://10.0.0.2:8006`, `https://b.example` 차례로 시도하고, 대상이 표나 예약을 거절하면 다음 주소로 가지 않는다

#### Scenario: 상한을 정하지 않는다

- **WHEN** 요청의 `bandwidth_mib`와 `[fleet] bandwidth_mib`가 모두 없거나 0이다(설정의 기본값은 0)
- **THEN** 통로는 속도를 제한하지 않는다
- **AND** 켜진 채 옮기기의 메모리 전송은 `[migration] bandwidth_mib`가 있으면 QEMU가 그 값으로 제한한다

#### Scenario: 디스크가 둘인 켜진 VM

- **WHEN** `"bandwidth_mib": 200`으로 복사할 디스크가 둘인 켜진 VM을 옮긴다
- **THEN** 미러는 디스크마다 초당 100 MiB, 메모리는 초당 200 MiB를 상한으로 한다

### Requirement: 옮기는 동안 예약의 임대를 늘린다

원본 노드는 예약한 뒤 확정이 끝날 때까지 30초마다 대상의 `POST /fleet/incoming/{vm}/renew`를 부르고, 두 Task에 전체 시간 제한을 두지 않아야 한다(SHALL).

#### Scenario: 오래 걸리는 복사

- **WHEN** 디스크 복사가 일반 Task의 시간 제한보다 오래 걸린다
- **THEN** Task를 끊지 않는다. 늘리기가 한 번 실패하면 경고를 남기고 30초 뒤 다시 한다

### Requirement: 확정은 단계를 먼저 쓴 뒤 보내고 대상의 답으로 판정한다

원본 노드는 표시를 `committing`으로 쓴 뒤 대상의 `POST /fleet/incoming/{vm}/commit`을 부르고, 2xx면 확정, 4xx면 확정 안 됨으로 보며, 5xx나 끊김이면 `[fleet] commit_timeout`(기본 10분)
동안 2초마다 대상의 상태를 물어 판정해야 한다(SHALL).

#### Scenario: 모호한 답 뒤의 상태

- **GIVEN** 확정 요청이 502로 끝났다
- **WHEN** 대상의 `GET /fleet/incoming/{vm}`이 답한다
- **THEN** `committed`면 확정이고, `absent`나 `aborting`이면 확정 안 됨이다
- **AND** 이 Task의 예약이 `ready`나 `preparing`이면 확정을 다시 보내고, 다른 Task의 예약이면 모름으로 두고 계속 묻는다

### Requirement: 확정을 끝내 모르면 in-doubt로 남긴다

원본 노드는 `commit_timeout`이 지나도록 확정을 모르면 표시를 `in-doubt`로 쓰고 `fleet_commit_unknown:`으로 시작하는 오류로 Task를 실패시키며, 원본 VM을 다시 돌리지도 지우지도 않아야 한다(SHALL).

#### Scenario: 확정의 답과 상태 묻기가 모두 실패한다

- **GIVEN** 대상은 확정했지만 원본은 확정의 답도 상태도 받지 못한다
- **WHEN** `commit_timeout`이 지난다
- **THEN** Task는 실패하고 원본의 VM 기록과 디스크 이미지가 남으며 `GET /fleet/moves`의 그 줄은 `state`가 `in-doubt`다
- **AND** 감사 로그에 `vm.fleet_migrate.in_doubt`(꺼진 채면 `vm.fleet_move.in_doubt`)가 남는다

### Requirement: 확정된 옮기기는 원본에서 VM을 지운다

원본 노드는 확정 뒤 멈춘 QEMU를 끄고, 볼륨 기록, VM 기록 차례로 지운 다음 복사한 원본 이미지와 UEFI 변수·TPM 파일을 지워야 한다(SHALL).

#### Scenario: 디스크를 복사한 옮기기

- **WHEN** 로컬 디스크 하나를 복사해 옮기기가 끝난다
- **THEN** 원본 클러스터에 VM과 볼륨의 기록이 없고 원본 이미지도 지워지며, 대상의 VM은 같은 id로 있다
- **AND** 감사 로그에 `vm.fleet_migrate.out`이나 `vm.fleet_move.out`이 남는다

#### Scenario: 멈춘 원본 QEMU를 끄지 못했다

- **WHEN** 켜진 채 옮기기가 확정된 뒤 원본 QEMU를 끄지 못한다
- **THEN** Task는 `the source QEMU is still there` 경고와 함께 성공하고, 노드가 시작할 때와 30분마다 도는 정리가 QEMU와 원본 이미지를 치운다

#### Scenario: 원본 이미지를 지우지 못했다

- **WHEN** 확정된 뒤 복사한 원본 이미지를 지우지 못한다
- **THEN** Task는 성공하고 같은 정리가 다시 지운다. 꺼진 채 옮기기만 `the source copy of a moved disk is still there` 경고를 남기고, 켜진 채 옮기기는 노드 로그에만 적는다

### Requirement: 확정 전에 실패한 옮기기는 원본으로 되돌린다

원본 노드는 확정을 보내기 전에 실패했거나 대상이 확정을 거절했으면 대상에 `abort`를 보내고 표시를 지워 VM을 원본에 남겨야 한다(SHALL).

#### Scenario: 켜진 채 옮기다 복사가 끊긴다

- **WHEN** 디스크 미러가 실패한다
- **THEN** Task는 실패하고 VM은 `status.fleet_move` 없이 `running`이며, 대상의 예약은 사라지고 원본 이미지는 그대로다
- **AND** HA VM이면 Task가 QEMU를 이어서 실행하지 않고 reconciler에 맡긴다

#### Scenario: 꺼진 채 옮기다 복사가 끊긴다

- **WHEN** 디스크 쓰기가 실패한다
- **THEN** VM은 꺼진 채 원본에 남고, 다시 `POST /vms/web/fleet-move`를 부르면 옮길 수 있다

#### Scenario: 먼저 끈 VM

- **GIVEN** 켜진 VM을 `shutdown=true`로 껐다
- **WHEN** 확정 전에 옮기기가 실패한다
- **THEN** 원하는 전원 상태는 `stopped` 그대로이고 VM을 다시 켜지 않는다

#### Scenario: 대상에 닿지 않는다

- **WHEN** `abort`가 대상에 닿지 않는다
- **THEN** 경고만 남기고 원본을 되돌린다(대상의 예약은 임대가 끝나면 대상이 치운다)

### Requirement: 다시 뜬 원본은 확정했을 수 있으면 대상에 먼저 묻는다

원본 노드는 재시작으로 끊기거나 원본 정리에 실패한 옮기기를 표시의 단계로 가려, `reserving`·`copying`·`migrating`이면 되돌리고 `committing`·`finalizing`이면 대상에 물은 답대로 정리를 잇거나 되돌려야 한다(SHALL).

#### Scenario: 확정을 보내기 전에 끊겼다

- **GIVEN** 표시가 `migrating`인 채 데몬이 멈췄다
- **WHEN** 데몬이 다시 뜬다
- **THEN** 표시를 지우고 VM은 원본에서 `running`이다

#### Scenario: 대상이 확정했다

- **GIVEN** 표시가 `committing`이고 대상에 그 VM이 확정돼 있다
- **WHEN** 데몬이 다시 뜬다
- **THEN** 원본의 VM·볼륨 기록을 지우고, Task는 실패로 끝난다

#### Scenario: 예약이 아직 있다

- **GIVEN** 표시가 `committing`이고 대상의 예약이 이 Task의 `ready`다
- **WHEN** 데몬이 다시 뜬다
- **THEN** `abort`를 보내고, 성공하면 원본으로 되돌린다
- **AND** `abort`가 실패하면 상태를 한 번 더 물어 `committed`면 정리를 잇고, 이 Task의 예약이나 `absent`·`aborting`이면 되돌리고, 답이 없거나 다른 Task의 예약이면 표시를 `in-doubt`로 쓴다

#### Scenario: 원본 정리가 실패한다

- **GIVEN** 데몬은 멈추지 않았고 표시가 `finalizing`이다
- **WHEN** 원본의 볼륨이나 VM 기록을 지우지 못한다
- **THEN** Task는 실패하고, 같은 규칙으로 대상에 물어 확정이면 정리를 한 번 더 한다
- **AND** 그것도 실패하면 표시가 `finalizing`으로 남아 `resolve`로 푼다

### Requirement: start를 준 꺼진 채 옮기기는 확정 뒤 대상에서 켠다

원본 노드는 요청에 `start: true`가 있으면 원본을 정리한 뒤 대상의 `POST /vms/{id}/actions/start`를 부르고, 켜지 못해도 옮기기를 성공으로 끝내야 한다(SHALL).

#### Scenario: 대상이 켜기를 거절한다

- **WHEN** 대상이 켜기에 409로 답한다
- **THEN** Task는 `succeeded`이고 경고에 `did not start it`이 있으며, VM은 대상에 꺼진 채 있다

### Requirement: 옮기는 동안 원본 클러스터는 VM을 건드리지 않는다

원본의 reconciler와 리더는 `status.fleet_move`가 있는 VM을 이어서 실행하거나 HA로 복구하거나 배치로 옮기지 않아야 한다(SHALL).

#### Scenario: 확정을 기다리는 VM

- **GIVEN** 표시가 `committing`이고 원본 QEMU는 메모리를 보낸 뒤 멈춰 있다
- **WHEN** reconciler가 그 VM을 맞춘다
- **THEN** QEMU를 이어서 실행하지 않고 상태도 쓰지 않는다

#### Scenario: 끄고 옮기기의 예외

- **GIVEN** 표시가 `reserving`이고 원하는 전원 상태가 `stopped`다
- **WHEN** reconciler가 그 VM을 맞춘다
- **THEN** VM을 끈다

### Requirement: resolve는 대상에 물어 끝나지 않은 표시를 푼다

API는 `POST /vms/{key}/fleet-migrate/resolve`를 받으면 대상이 확정했을 때 원본의 기록을 지우고 `outcome`을 `committed`로, 확정하지 않았을 때 표시를 지우고 `rolled-back`으로 답해야 한다(SHALL).

#### Scenario: 대상이 확정했다

- **GIVEN** 표시가 `in-doubt`이고 대상에 그 VM이 확정돼 있다
- **WHEN** `{}`로 `resolve`를 부른다
- **THEN** 200 `committed`이고 원본의 VM·볼륨 기록이 사라지며, 복사한 원본 이미지는 원본 노드의 정리가 지운다

#### Scenario: 대상에 예약이 없다

- **WHEN** 대상의 상태가 `absent`다
- **THEN** 200 `rolled-back`이고 켜진 채 옮기던 VM의 `status.phase`는 `running`이 된다
- **AND** 이 Task의 예약이 아직 있으면 `abort`가 성공한 뒤에만 표시를 지운다

#### Scenario: 되돌린 뒤 공유 풀의 원본 기록이 남았다

- **GIVEN** `resolve`가 `rolled-back`으로 끝나 원본의 `fleet_move` 표시가 지워지고 `source` 기록에 NFS 풀의 복사 원본 하나가 남았다
- **WHEN** 다음 정리에서 그 볼륨이 여전히 같은 공유 풀을 가리키지만 `status.node`에는 다른 노드가 적혀 있다
- **THEN** 원본 디스크를 보존하고 노드의 디스크 기록 파일만 지운다

#### Scenario: 아직 모른다

- **WHEN** 대상에 닿지 않거나 대상에 다른 Task의 예약이 있다
- **THEN** 409 `fleet_commit_unknown`이고 표시는 그대로다

#### Scenario: 풀 것이 없다

- **WHEN** 표시가 없는 VM과, 옮기기 Task가 끝나지 않은 VM에 `resolve`를 부른다
- **THEN** 차례로 409 `fleet_not_in_doubt`, 409 `vm_busy`다

#### Scenario: in-doubt가 아닌 남은 표시

- **GIVEN** 옮기기 Task는 끝났거나 지워졌는데 표시가 `finalizing`이나 `reserving`으로 남았다
- **WHEN** `{}`로 `resolve`를 부른다
- **THEN** `in-doubt`일 때와 같이 대상에 물어 푼다

### Requirement: 대상에 묻지 않고 원본을 지키는 것은 cluster.admin만 한다

API는 `resolve`의 `force`가 `keep-source`이면 `cluster.admin`을 요구하고, 대상에 묻지 않고 표시를 지워 `outcome`을 `kept-source`로 답해야 한다(SHALL).

#### Scenario: 대상에 닿지 않아 강제한다

- **WHEN** 관리자가 `{"force": "keep-source"}`로 부른다
- **THEN** 200 `kept-source`이고 표시가 없다. 대상이 이미 확정했다면 VM은 두 클러스터에 함께 있게 된다
- **AND** 원본의 디스크 기록이 남아도 볼륨이 계속 같은 공유 풀을 가리키면 정리 때 `status.node`가 비어 있어도 원본은 보존한다

#### Scenario: 다른 값

- **WHEN** `{"force": "yes"}`로 부른다
- **THEN** 400이다

### Requirement: 옮기기 목록은 진행 중인 것과 최근에 끝난 보내기를 보인다

API는 `GET /fleet/moves`에서 사용자가 볼 수 있는 VM의 보내는 표시와 받는 예약, 그리고 끝난 지 30일이 지나지 않은 채 남아 있는 `vm-fleet-migrate`·`vm-fleet-move` Task를 진행 중인 것부터 최근 차례로 답해야 한다(SHALL).

#### Scenario: 끝난 옮기기

- **WHEN** 옮기기가 성공한 뒤 `GET /fleet/moves`를 부른다
- **THEN** 줄의 `direction`은 `out`, `state`는 `succeeded`, `name`은 옮긴 VM의 이름이다

#### Scenario: 원본에서 사라진 VM

- **GIVEN** 옮기기가 성공해 VM의 기록이 원본에 없다
- **WHEN** 루트에 모든 권한이 있는 사용자(내장 admin)가 범위 없는 로그인으로 목록을 부른다
- **THEN** 그 줄이 있고, 루트의 `cluster.read`와 폴더 하나의 권한만 있는 사용자에게는 없다

#### Scenario: 부를 수 있는 사람

- **WHEN** 루트의 `cluster.read` 없이 폴더 권한만 있는 사용자가 `GET /fleet/moves`를 부른다
- **THEN** 403이다

#### Scenario: 들어오는 옮기기

- **GIVEN** 다른 클러스터가 이 클러스터에 VM을 예약했다
- **WHEN** 목록을 부른다
- **THEN** 줄의 `direction`은 `in`, `state`는 `preparing`·`ready`·`aborting` 가운데 하나이고 `done_bytes`·`total_bytes`·`started_at`은 0이다
- **AND** 확정되거나 되돌려지면 그 줄은 사라진다

#### Scenario: resolve로 확정을 확인한 옮기기

- **GIVEN** 확정을 몰라 실패한 옮기기를 `resolve`가 `committed`로 풀었다
- **WHEN** 관리자가 목록을 부른다
- **THEN** Task가 실패로 끝났으므로 줄의 `state`는 `failed`다

### Requirement: CLI는 같은 API로 옮기고 푼다

CLI는 `orbivisorctl vm fleet-migrate`에서 `--wait`를 줄 때만, `orbivisorctl vm fleet-move`에서 `--dry-run`이 아니면 늘 Task가 끝날 때까지 24시간을 한도로 진행을 보이며 기다려야 한다(SHALL).

#### Scenario: 확정을 모른다

- **WHEN** `orbivisorctl vm fleet-migrate web --remote b --wait`의 Task가 `fleet_commit_unknown`으로 실패한다
- **THEN** 끝 코드는 3이고 `orbivisorctl vm fleet-resolve web`을 안내한다

#### Scenario: 기다리지 않는다

- **WHEN** `--wait` 없이 `orbivisorctl vm fleet-migrate web --remote b`를 실행한다
- **THEN** `moving vm web to b: task <Task id>`를 출력하고 끝난다

#### Scenario: 풀기와 목록

- **WHEN** `orbivisorctl vm fleet-resolve web --force-keep-source`와 `orbivisorctl fleet moves`를 실행한다
- **THEN** 앞의 것은 `{"force": "keep-source"}`를 보내고, 뒤의 것은 `VM`·`DIRECTION`·`PEER`·`STATE`·`STAGE`·`BYTES`·`TASK` 표를 보인다

#### Scenario: 미리 보기와 경고

- **WHEN** `orbivisorctl vm fleet-migrate web --remote b --dry-run`을 실행한다
- **THEN** 대상 노드, 디스크마다의 모드와 풀, NIC마다의 네트워크와 L2, `warning:` 줄을 출력한다
- **AND** 기다린 옮기기가 경고와 함께 성공하면 경고마다 `warning:` 줄을 표준 오류에 쓴다

### Requirement: 웹은 기능과 권한이 있을 때만 다른 클러스터로 옮기기를 연다

웹의 VM 옮기기 대화상자는 그 VM에 `vm.fleet_move`가 있고 모든 노드가 `fleet-migrate`를 알릴 때만 다른 클러스터를 고르게 하고, 대상의 미리 보기를 받은 뒤에만 보낼 수 있게 해야 한다(SHALL).

#### Scenario: 새 이전 작성기에서 이동 대화상자를 닫은 뒤의 경로

- **WHEN** 새 이전 작성기에서 같은 ID로 옮기는 대화상자를 닫고 결과 화면 열기를 선택한다
- **THEN** 원격 원본을 선택하려면 원격 읽기와 루트 `cluster.admin`이 필요하므로 일반 진입에서는 `/fleet/moves`로 간다. 이름을 인코딩한 `/vms/{이름}` 분기는 비관리자용이지만 이 진입 경로에서는 실행되지 않는다
- **AND** 설명의 원격 연결·이동 목록 링크는 각 화면에 진입할 수 있을 때만 보인다

#### Scenario: 관리자 권한을 받지 않은 사용자의 VM 상세 이동

- **WHEN** `vm.fleet_move`를 받은 사용자가 VM 상세에서 다른 클러스터를 고르는데 `GET /fleet`이 403을 반환한다
- **THEN** 대화상자는 열려도 대상 목록을 채우지 못하고 미리 보기로 진행할 수 없다(Q-2075)

#### Scenario: 원격의 공용으로 옮긴다

- **WHEN** 원격의 대상 폴더로 공용을 고른다
- **THEN** 빈 선택 값으로 두고 요청에 `folder`를 싣지 않는다. 특정 폴더를 고르면 경로를 표시하고 그 id를 보낸다

#### Scenario: 대상이 켜진 채 옮기기를 막는다

- **WHEN** 켜진 VM의 미리 보기를 대상이 거절하고, 꺼진 채 옮기면 되는 까닭이다
- **THEN** 꺼진 채 옮기기를 권하고, 고르면 `shutdown=true`로 보낸다

#### Scenario: 옮기기 화면에서 푼다

- **GIVEN** 화면 `/fleet/moves`에 `in-doubt`인 줄이 있다
- **WHEN** `vm.fleet_move`가 있는 사용자가 풀기를 연다
- **THEN** 대상에 다시 묻기를 고를 수 있고, 원본 지키기는 `cluster.admin`만 확인 글 `keep-source`를 그대로 적은 뒤 보낼 수 있다

#### Scenario: 고를 수 없는 원격과 빈 맵

- **WHEN** 요약을 읽지 못한 원격이나 `fleet-migrate`를 알리지 않는 원격이 목록에 있다
- **THEN** 그 원격은 고를 수 없다
- **AND** 대상에 같은 이름이 없는 풀·네트워크·보안 그룹은 비어 있어 골라야 보낼 수 있다

#### Scenario: 진행을 본다

- **WHEN** 사용자가 `/fleet/moves`나 옮기는 중인 VM의 상세를 연다
- **THEN** 목록은 5초마다 다시 읽고 `in-doubt`인 옮기기를 위의 띠로 따로 보이며, 풀기 단추는 그 VM에 `vm.fleet_move`가 있을 때만 있다
- **AND** VM 상세는 단계 줄을 보이고, 꺼진 채 옮기기의 단계 줄에는 메모리가 없다

### Requirement: 보내는 쪽 감사

원본 클러스터는 옮기기의 시작·확정·모름·풀기와 켜진 채 옮기기의 되돌림을 감사 로그에 남겨야 한다(SHALL).

#### Scenario: 시작과 풀기

- **WHEN** 옮기기를 시작하고 나중에 `resolve`로 푼다
- **THEN** 시작 요청의 감사 설명은 켜진 채면 `vm.fleet_migrate.start`, 꺼진 채면 `vm.fleet_move.start`로 시작하고 VM 이름과 원격 이름을 담는다
- **AND** 풀기의 설명은 두 방식 모두 `vm.fleet_migrate.resolve`로 시작하고 Task id와 `outcome`을 담는다

#### Scenario: Task가 남기는 줄

- **WHEN** 켜진 채 옮기기가 확정되거나, 확정을 모르게 되거나, 되돌려진다
- **THEN** 동작 이름이 차례로 `vm.fleet_migrate.out`, `vm.fleet_migrate.in_doubt`, `vm.fleet_migrate.rollback`인 줄이 남는다
- **AND** 꺼진 채 옮기기는 `vm.fleet_move.out`과 `vm.fleet_move.in_doubt`를 남긴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 옮기기는 VM의 vm.fleet_move와 원격 읽기 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/fleet_move.rs::fleet_migrate_vm` `crates/orbivisor-types/src/authz.rs::VmFleetMove` `crates/orbivisor-api/src/fleet_move.rs::check_source_vm` `crates/orbivisor-api/src/fleet_move.rs::fleet_move_vm` `crates/orbivisor-api/src/shares.rs::refuse` | `crates/orbivisor-api/tests/fleet_incoming.rs::source_preview_asks_the_remote_and_maps_its_refusals` `crates/orbivisor-api/tests/shares.rs::copies_need_share_use_and_the_vm_stays_in_its_cluster` | 시험 |
| 이 클러스터의 모든 노드가 fleet-migrate를 알릴 때만 옮긴다 | `crates/orbivisor-api/src/fleet_move.rs::require_identity_feature` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::FLEET_MIGRATE` `crates/orbivisor-api/src/permissions.rs::check_privilege_features` | `crates/orbivisor-api/tests/fleet_incoming.rs::source_preview_asks_the_remote_and_maps_its_refusals` | 시험 |
| 대상이 모르는 기능이 필요한 VM은 보내지 않는다 | `crates/orbivisor-api/src/fleet_move.rs::check_remote_feature` | `crates/orbivisor-api/tests/fleet_incoming.rs::source_preview_asks_the_remote_and_maps_its_refusals` `crates/orbivisor-api/tests/fleet_move.rs::a_gpu_vm_waits_for_a_receiver_that_knows_gpus` | 시험 |
| 켜진 채 옮기기는 다른 작업이 없는 실행 중인 VM만 받는다 | `crates/orbivisor-api/src/fleet_move.rs::check_source_vm` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/snapshots.rs::check_no_export_task` `crates/orbivisor-api/src/containers.rs::refuse` | `crates/orbivisor-api/tests/fleet_incoming.rs::source_checks_refuse_snapshots_and_stopped_vms` `crates/orbivisor-api/tests/fleet_incoming.rs::source_preview_asks_the_remote_and_maps_its_refusals` `crates/orbivisor-api/tests/gpu_moves.rs::fleet_migrate_refuses_gpu_vms` `crates/orbivisor-api/tests/confidential.rs::confidential_vm_is_never_migrated_live` | 시험 |
| 꺼진 채 옮기기는 꺼진 VM을 받고 shutdown이면 먼저 끈다 | `crates/orbivisor-api/src/fleet_move.rs::check_cold_source` `crates/orbivisor-api/src/fleet_move.rs::fleet_move_vm` `crates/orbivisor-api/src/tasks/fleet_move.rs::STOP_WAIT` `crates/orbivisor-api/src/containers.rs::refuse` | `crates/orbivisor-api/tests/fleet_move.rs::a_stopped_move_copies_the_disk_and_commits_on_another_qemu` | 시험 |
| 스냅샷이나 복제가 있는 VM은 보내지 않는다 | `crates/orbivisor-api/src/fleet_move.rs::check_movable` | `crates/orbivisor-api/tests/fleet_incoming.rs::source_checks_refuse_snapshots_and_stopped_vms` | 시험 |
| 꺼진 채 옮기기는 디스크가 있는 온라인 노드에서 돈다 | `crates/orbivisor-api/src/fleet_move.rs::cold_source_node` | — | 코드 |
| 미리 보기는 대상의 판단에 원본의 경고를 더한다 | `crates/orbivisor-api/src/fleet_move.rs::fleet_move_vm` `crates/orbivisor-api/src/fleet_move.rs::fleet_migrate_vm` `crates/orbivisor-api/src/usb.rs::refuse` `crates/orbivisor-api/src/fleet_move.rs::fleet_migrate_vm` `crates/orbivisor-api/src/fleet_move.rs::source_warnings` `crates/orbivisor-api/src/fleet_move.rs::remote_rejected` | `crates/orbivisor-api/tests/fleet_incoming.rs::source_preview_asks_the_remote_and_maps_its_refusals` | 시험 |
| 받은 옮기기는 VM에 표시를 쓰고 원본 노드의 Task로 돈다 | `crates/orbivisor-api/src/fleet_move.rs::start_fleet_migrate` `crates/orbivisor-api/src/fleet_move.rs::write_fleet_move` `crates/orbivisor-types/src/fleet_move.rs::FleetMove` | — | 코드 |
| 예약 요청은 같은 VM id와 요청의 맵을 싣는다 | `crates/orbivisor-api/src/fleet_move.rs::base_incoming_request` `crates/orbivisor-api/src/fleet_move.rs::gpu_mapped` `crates/orbivisor-types/src/fleet_move.rs::mapped` `crates/orbivisor-types/src/fleet_move.rs::network_l2` `crates/orbivisor-pki/src/lib.rs::cluster_identity` `crates/orbivisor-types/src/cluster.rs::shown_name` `crates/orbivisor-types/src/storage.rs::pool_identity` `crates/orbivisor-types/src/storage.rs::PoolIdentityInput` `crates/orbivisor-types/src/fleet_move.rs::FleetIncomingDisk` | `crates/orbivisor-api/tests/fleet_move.rs::a_stopped_move_copies_the_disk_and_commits_on_another_qemu` `crates/orbivisor-api/src/fleet_move.rs::gpu_claims_follow_the_pool_map_without_devices` `crates/orbivisor-types/src/storage.rs::identity_table` | 시험 |
| 켜진 채 옮기는 예약은 VM을 켤 때 해석한 CPU를 싣는다 | `crates/orbivisor-api/src/fleet_move.rs::incoming_request` `crates/orbivisor-api/src/fleet_move.rs::resolved_cpu` | — | 코드 |
| 켜진 채 옮기기는 디스크를 미러한 뒤 메모리를 보낸다 | `crates/orbivisor-api/src/tasks/fleet_migrate.rs::run` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::plan_copies` `crates/orbivisor-api/src/tasks/migrate.rs::DISK_STALL` | `crates/orbivisor-api/tests/fleet_migrate.rs::a_running_vm_moves_live_with_its_disk_copied` | 시험 |
| 꺼진 채 옮기기는 디스크와 펌웨어 파일을 보낸다 | `crates/orbivisor-api/src/tasks/fleet_move.rs::copy_disks` `crates/orbivisor-api/src/tasks/fleet_move.rs::send_firmware` `crates/orbivisor-types/src/fleet_move.rs::cold_disk_channel` | `crates/orbivisor-api/tests/fleet_move.rs::a_stopped_move_copies_the_disk_and_commits_on_another_qemu` `crates/orbivisor-api/tests/fleet_move.rs::uefi_variables_follow_or_are_dropped_with_a_warning` | 시험 |
| 같은 저장소의 디스크는 복사하지 않고 이미지를 지우지 않는다 | `crates/orbivisor-api/src/tasks/fleet_migrate.rs::mode_of` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::plan_copies` `crates/orbivisor-api/src/fleet_commit.rs::remove_records` | `crates/orbivisor-api/tests/fleet_migrate.rs::the_shared_storage_mode_never_deletes_the_image` `crates/orbivisor-api/tests/fleet_move.rs::the_same_storage_moves_without_copying_and_a_failed_start_warns` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::disk_modes_default_to_copy` | 시험 |
| 공유 LVM 디스크는 켜진 채 옮길 때 활성화를 넘긴다 | `crates/orbivisor-api/src/tasks/fleet_migrate.rs::set_volumes_shared` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::finalize` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::roll_back` | `crates/orbivisor-api/tests/fleet_migrate.rs::the_same_shared_vg_hands_over_activation_without_copying` `crates/orbivisor-api/tests/fleet_move.rs::a_stopped_vm_moves_on_the_same_shared_vg_without_handing_over_activation` | 시험 |
| 통로는 대상 노드에 먼저 붙고 대역폭 상한을 지킨다 | `crates/orbivisor-api/src/fleet_tunnel.rs::tunnel_endpoints` `crates/orbivisor-api/src/fleet_tunnel.rs::CONNECT_EACH` `crates/orbivisor-api/src/fleet_tunnel.rs::Bucket` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::bandwidth` `crates/orbivisor-api/src/fleet_tunnel.rs::try_connect` `crates/orbivisor-api/src/fleet_tunnel.rs::connect` `crates/orbivisor-api/src/tasks/fleet_receive.rs::open_disk` | `crates/orbivisor-api/src/fleet_tunnel.rs::endpoints_put_the_target_node_first_once` `crates/orbivisor-api/src/fleet_tunnel.rs::bucket_limits_the_rate` `crates/orbivisor-api/tests/fleet_tunnel.rs::bandwidth_is_limited_by_the_token_bucket` `crates/orbivisor-api/tests/fleet_move.rs::a_disk_that_takes_long_to_create_is_received` `crates/orbivisor-api/tests/fleet_move.rs::an_image_that_appears_after_a_timeout_does_not_block_the_next_move` | 시험 |
| 옮기는 동안 예약의 임대를 늘린다 | `crates/orbivisor-api/src/fleet_commit.rs::Renewer` `crates/orbivisor-api/src/fleet_commit.rs::RENEW_EVERY` `crates/orbivisor-api/src/tasks.rs::execute` | — | 코드 |
| 확정은 단계를 먼저 쓴 뒤 보내고 대상의 답으로 판정한다 | `crates/orbivisor-api/src/fleet_commit.rs::commit` `crates/orbivisor-types/src/fleet_move.rs::commit_verdict` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::run` | `crates/orbivisor-types/src/fleet_move.rs::commit_verdicts` | 시험 (실기 미확인) |
| 확정을 끝내 모르면 in-doubt로 남긴다 | `crates/orbivisor-api/src/tasks/fleet_move.rs::run` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::run` | `crates/orbivisor-api/tests/fleet_move.rs::an_ambiguous_commit_is_in_doubt_until_resolved` | 시험 (실기 미확인) |
| 확정된 옮기기는 원본에서 VM을 지운다 | `crates/orbivisor-api/src/tasks/fleet_migrate.rs::finalize` `crates/orbivisor-api/src/tasks/fleet_move.rs::finalize` `crates/orbivisor-api/src/fleet_commit.rs::remove_records` `crates/orbivisor-api/src/tasks/migrate.rs::sweep` | `crates/orbivisor-api/tests/fleet_migrate.rs::a_running_vm_moves_live_with_its_disk_copied` `crates/orbivisor-api/tests/fleet_move.rs::a_stopped_move_copies_the_disk_and_commits_on_another_qemu` | 시험 |
| 확정 전에 실패한 옮기기는 원본으로 되돌린다 | `crates/orbivisor-api/src/tasks/fleet_migrate.rs::roll_back` `crates/orbivisor-api/src/tasks/fleet_move.rs::roll_back` `crates/orbivisor-api/src/fleet_commit.rs::release` | `crates/orbivisor-api/tests/fleet_migrate.rs::a_failed_disk_copy_rolls_back` `crates/orbivisor-api/tests/fleet_move.rs::a_failed_copy_rolls_back_and_can_be_retried` | 시험 (실기 미확인) |
| 다시 뜬 원본은 확정했을 수 있으면 대상에 먼저 묻는다 | `crates/orbivisor-api/src/tasks/fleet_migrate.rs::discard` `crates/orbivisor-api/src/tasks/fleet_move.rs::discard` `crates/orbivisor-api/src/fleet_commit.rs::settle` `crates/orbivisor-api/src/fleet_commit.rs::maybe_committed` | `crates/orbivisor-api/tests/fleet_migrate.rs::a_restarted_source_asks_the_target_before_resuming` `crates/orbivisor-api/tests/fleet_move.rs::a_restarted_source_finishes_or_rolls_back_a_stopped_move` | 시험 |
| start를 준 꺼진 채 옮기기는 확정 뒤 대상에서 켠다 | `crates/orbivisor-api/src/tasks/fleet_move.rs::run` | `crates/orbivisor-api/tests/fleet_move.rs::a_stopped_move_copies_the_disk_and_commits_on_another_qemu` `crates/orbivisor-api/tests/fleet_move.rs::the_same_storage_moves_without_copying_and_a_failed_start_warns` | 시험 |
| 옮기는 동안 원본 클러스터는 VM을 건드리지 않는다 | `crates/orbivisor-reconciler/src/worker.rs::step` `crates/orbivisor-types/src/vm.rs::fleet_held` `crates/orbivisor-api/src/ha.rs::recoverable` `crates/orbivisor-api/src/balance.rs::movable` | — | 코드 |
| resolve는 대상에 물어 끝나지 않은 표시를 푼다 | `crates/orbivisor-api/src/fleet_move.rs::resolve_fleet_migrate` `crates/orbivisor-api/src/fleet_commit.rs::status` `crates/orbivisor-api/src/fleet_commit.rs::release` `crates/orbivisor-api/src/migration_disks.rs::clean_up` `crates/orbivisor-api/src/migration_disks.rs::decide` `crates/orbivisor-types/src/storage.rs::is_shared` | `crates/orbivisor-api/tests/fleet_migrate.rs::in_doubt_moves_are_resolved_by_asking_the_target` `crates/orbivisor-api/tests/fleet_move.rs::an_ambiguous_commit_is_in_doubt_until_resolved` | 시험 (실기 미확인) |
| 대상에 묻지 않고 원본을 지키는 것은 cluster.admin만 한다 | `crates/orbivisor-api/src/fleet_move.rs::resolve_fleet_migrate` `crates/orbivisor-types/src/fleet_move.rs::FORCE_KEEP_SOURCE` `crates/orbivisor-api/src/fleet_commit.rs::release` `crates/orbivisor-api/src/migration_disks.rs::clean_up` `crates/orbivisor-api/src/migration_disks.rs::decide` `crates/orbivisor-types/src/storage.rs::is_shared` | `crates/orbivisor-api/tests/fleet_migrate.rs::in_doubt_moves_are_resolved_by_asking_the_target` | 시험 (실기 미확인) |
| 옮기기 목록은 진행 중인 것과 최근에 끝난 보내기를 보인다 | `crates/orbivisor-api/src/fleet.rs::fleet_moves` `crates/orbivisor-api/src/fleet.rs::MOVES_KEEP_MS` `crates/orbivisor-api/src/authz/index.rs::EffectiveIndex` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/fleet_migrate.rs::a_running_vm_moves_live_with_its_disk_copied` `crates/orbivisor-api/tests/fleet_move.rs::an_ambiguous_commit_is_in_doubt_until_resolved` | 시험 |
| CLI는 같은 API로 옮기고 푼다 | `crates/orbivisorctl/src/fleet.rs::fleet_migrate` `crates/orbivisorctl/src/fleet.rs::fleet_resolve` `crates/orbivisorctl/src/fleet.rs::preview_lines` `crates/orbivisorctl/src/fleet_move.rs::vm_fleet_move` `crates/orbivisorctl/src/client.rs::MIGRATE_WAIT` | `crates/orbivisorctl/src/fleet.rs::fleet_migrate_waits_and_maps_in_doubt_to_exit_3` `crates/orbivisorctl/src/fleet_move.rs::moves_and_prints_warnings` | 시험 |
| 웹은 기능과 권한이 있을 때만 다른 클러스터로 옮기기를 연다 | `web/src/vms/VmMigrateDialog.tsx::VmMigrateDialog` `web/src/fleet/FleetMoveForm.tsx::FleetMoveSheet` `web/src/fleet/MovesPage.tsx::MovesPage` `web/src/fleet/FleetMoveProgress.tsx::FleetMoveStatus` `web/src/fleet/model.ts::moveTargets` `web/src/fleet/model.ts::defaultMap` `web/src/migrate/create/remote.tsx::remoteSpec` `web/src/migrate/sources.ts` `web/src/migrate/NewMigrationPage.tsx` `web/src/vms/VmMigrateDialog.tsx::VmMigrateDialog` `web/src/fleet/FleetMoveForm.tsx` `web/src/fleet/FleetPage.tsx::useFleet` `web/src/migrate/create/MigrationCreate.tsx::RemoteCreate` `web/src/composer/Composer.tsx::Composer` | `web/src/fleet/FleetMoveForm.test.tsx` `web/src/fleet/MovesPage.test.tsx` `web/src/fleet/FleetMoveProgress.test.tsx` `web/src/fleet/move.test.ts` `web/src/migrate/NewMigrationPage.test.tsx` | 시험 |
| 보내는 쪽 감사 | `crates/orbivisor-api/src/fleet_move.rs::fleet_migrate_vm` `crates/orbivisor-api/src/fleet_move.rs::fleet_move_vm` `crates/orbivisor-api/src/fleet_move.rs::resolve_fleet_migrate` `crates/orbivisor-api/src/tasks/fleet_migrate.rs::roll_back` `crates/orbivisor-api/src/tasks/fleet_move.rs::run` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — Q-2075는 위임된 권한과 403 응답을 모의해 선택지 누락을 확인했다. 새 이전 작성기의 종료 후 경로, 통로 재연결과 늦게 생성된 이미지 처리를 분리했다. 2시간 상한은 표 자체의 유효 시간을 연장하지 않는다.

- **1100a375 대조** — 원격 대상이 공용이면 요청에서 folder가 빠지는 것을 확인했다. 미리 보기와 실행이 공유하는 본문을 대조했다. 실제 원격 이전은 미확인이다.

- **439f0bb0 대조** — 다른 클러스터로 이동할 때의 공유 폴더 조건을 반영했다. 원격 연결 이전의 거절을 대조했다. 실제 두 클러스터를 사용한 전송은 미실행이다.

- **이번 검토** — 받는 쪽 `crates/orbivisor-api/src/fleet_incoming.rs::prepare_target`도 장치 슬롯을 빈 목록으로 전달한다. 같은 클러스터의 이동에서만 USB 인계 절차를 쓴다.

- **계보**:
  - 계획 194 1부에서 CephFS의 클러스터 식별자·파일 시스템 이름·경로로 같은 저장소인지 비교할 값을 만든다.
  - 설계 `docs/superpowers/specs/2026-12-06-fleet-design.md` 8~12절과 계획 90(90-5 미리 보기, 90-6 통로, 90-7 켜진 채 옮기기와 `resolve`, 90-8 꺼진 채 옮기기)이 이 기능을 만들었다.
  - 계획 91-4가 공유 LVM 디스크의 VG 정체와 활성화 넘기기를, 계획 94-5가 GPU VM의 거절과 `gpu_pools`를, 계획 106이 기밀 VM의 거절을 더했다(코드 주석으로 확인).
- **실기 확인**: `docs/guide/fleet.md#한계`는 실험실(aarch64 TCG)에서 같은 저장소·복사 라이브와 꺼진 채 옮기기를 확인했고, 복사 중 대상 죽이기와 `in_doubt` 풀기는 확인하지 않았고 처리량과 다운타임은 재지 않았다고
  적었다. 계획 90의 90-10 기록도 같고 장애 주입을 하지 않았다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/fleet.md` 같은 저장소와 한계 절에는 NFS·RBD·공유 LVM만 있다. `base_incoming_request`는 노드의 `ceph_fsid`를 알면 CephFS도 비교할 수 있게 보낸다.
  - `docs/guide/fleet.md#모르는-확정-풀기in_doubt` — 확정을 끝내 모르면 "VM은 어디서도 돌지 않는다" — 대상이 확정했다면 대상의 reconciler가 그 VM을 돌린다. 원본이 멈춰 있을 뿐이다. 켜진 채
    옮기기 Task의 오류 문구(`paused in both clusters`)와 웹의 안내 글(`fleet.progress.inDoubt`, `fleet.moves.doubtHint`)도 같다.
  - `docs/guide/fleet.md#라이브로-옮기기` — 통로는 "일회용 표"를 쓴다 — 표는 30분 동안 여러 연결에 쓴다.
  - 설계 §8.1 — 켜진 채 옮기기도 대상의 미리 보기를 통과해야 시작한다 — `dry_run`이 아닌 `fleet-migrate`는 대상의 기능만 보고 202로 답하고, 대상의 거절은 Task의 실패가 된다. 꺼진 채 옮기기는 먼저 묻는다.
  - 설계 §8.1 — 원본이 `cdrom_local`·`restart_required`·`+invtsc`도 본다 — 원본의 검사에 없다.
  - 설계 §8.9 — `in_doubt`이면 기본 경보 `fleet_move_in_doubt`가 난다 — 그 이름의 경보가 코드에 없다. 알리는 것은 실패한 Task, 감사 기록, 웹의 띠다.
    계획 90의 90-7과 90-9는 이 경보를 90-10으로 미룬 일로 적었다.
  - 설계 §8.9 — 원본 정리가 도중에 실패하면 다음 노드 정리가 대상에 확정을 확인하고 정리를 잇는다 — 노드 정리는 대상에 묻지 않고 표시가 있는 VM의 디스크 기록은 그대로 둔다. 실패한 Task의 정리가 한 번 더 할 뿐이고
    그 뒤에는 `resolve`를 불러야 한다(`crates/orbivisor-api/src/tasks/migrate.rs::sweep`).
  - `docs/guide/fleet.md#라이브로-옮기기`의 `fleet moves`와 설계 §11 — 끝난 옮기기를 30일 보인다 — 목록은 남아 있는 Task로 만드는데 리더가 끝난 Task를 만든 지 7일(`task_max_age_days` 기본값)이나 1000개를 넘으면
    지운다(`crates/orbivisor-api/src/janitor.rs::expired_tasks`).
  - `docs/guide/fleet.md#쓸-수-있는-때와-권한` 감사 — 원본의 감사 이름을 `vm.fleet_migrate.*`로만 적었다 — 꺼진 채 옮기기는 `vm.fleet_move.start`·`.out`·`.in_doubt`를 남기고 되돌림은 남기지 않으며, 풀기는 `vm.fleet_migrate.resolve`다.
  - `docs/guide/fleet.md#쓸-수-있는-때와-권한` 옮기기 — VM의 `vm.fleet_move`를 grant로 주면 된다 — 원격 클러스터를 읽을 권한도 있어야 한다(`crates/orbivisor-api/src/fleet_move.rs::fleet_migrate_vm`).
  - `docs/guide/fleet.md#라이브로-옮기기` 막히는 VM — 호스트 장치 패스스루가 막힌다 — 원본의 검사는 GPU 청구만 보고, VM 스펙에서 GPU 밖의 패스스루 칸을 찾지 못했다(`crates/orbivisor-api/src/fleet_move.rs::check_source_vm`).
  - `docs/guide/fleet.md#라이브로-옮기기` 함께 가지 않는 것 — 계량 장부를 원본에서 "옮김"으로 닫는다 — 계량 코드에서 옮기기를 가르는 곳을 검색으로 찾지 못했다. 계획 90의 90-7은 따로 적는 일을 미루고 VM 기록 지우기로 갈음한다고 적었다
    (`crates/orbivisor-cluster/src/metering.rs`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS 경로 정규화·식별자 생략은 `identity_table`이 함수 결과를 본다. 공백만 있는 식별자와 실제 예약 JSON의 칸 생략은 코드로 확인했다.
  - `rolled-back`·`kept-source` 뒤 공유 풀 원본의 정리. `crates/orbivisor-api/tests/incoming.rs::sweep_keeps_the_disks_of_shared_pools`는 `target` 기록만 확인한다.
  - 옮기기는 VM의 vm.fleet_move…: "CPU 검사를 넘기는 요청", 원격 읽기 권한.
  - 이 클러스터의 모든 노드가…: "공유 LVM 디스크", "역할에 권한 넣기", 꺼진 채 옮기기의 409.
  - 대상이 모르는 기능…: 공유 LVM과 기밀 VM의 기능, "대상에 닿지 않는다".
  - 켜진 채 옮기기는 다른 작업이…: 템플릿, "끝나지 않은 하드웨어 변경이나 스냅샷 Task", "라이브 복원이나 내보내기 중이다".
  - 꺼진 채 옮기기는 꺼진 VM을…: 15분 한도와 다시 켜진 때.
  - 스냅샷이나 복제가…: "볼륨 스냅샷과 복제".
  - 미리 보기는…: "원본에 남는 것", 대상이 403일 때.
  - 예약 요청은…: 풀 맵이 대상까지 가는 것(맵의 함수와 GPU 풀만 시험이 있다). `new_ips`는 미리 보기의 200만 본다. 노드·폴더·레이블과 "대상이 판정에 쓰는 사실".
  - 켜진 채 옮기기는 디스크를…: 단계의 차례, `wait`가 성공해야 확정하는 것, "단계마다의 한도".
  - 꺼진 채 옮기기는 디스크와…: TPM 상태, "펌웨어 파일을 보내지 못한다".
  - 공유 LVM 디스크는…: 복사로 정해진 디스크를 되돌리는 것, "되돌린다".
  - 통로는…: 대상이 거절하면 다음 주소로 가지 않는 것, 메모리 전송의 상한, "디스크가 둘인 켜진 VM".
  - 확정은…: 2초 간격과 확정 다시 보내기(판정표만 시험이 있다).
  - 확정된 옮기기는…: "멈춘 원본 QEMU를 끄지 못했다", "원본 이미지를 지우지 못했다".
  - 확정 전에 실패한…: HA VM, "먼저 끈 VM", "대상에 닿지 않는다".
  - 다시 뜬 원본은…: "예약이 아직 있다", "원본 정리가 실패한다".
  - resolve는…: 다른 Task의 예약, 남은 예약의 `abort`, 409 `vm_busy`, "in-doubt가 아닌 남은 표시". 대상에 묻지 않고…: 관리자가 아닌 사용자의 403.
  - 옮기기 목록은…: 30일, "원본에서 사라진 VM"의 권한, "부를 수 있는 사람". "들어오는 옮기기"는 웹 시험이 화면만 본다.
  - CLI는…: 24시간 한도.
  - 웹은…: 5초마다 다시 읽는 것.
- **다루지 않는 것**:
  - 예약·임대·확정과 되돌림의 받는 쪽, 대상의 이름·MAC·주소·CPU·풀 검사, 같은 저장소의 판정, HA 그룹·배치 고정·폴더를 빼는 것 — `fleet-incoming`. 대상 노드의 받을 준비, 표의 확인과 통로의 받는 끝, 다 받기를
    기다리는 것, 꺼진 채 받는 디스크와 펌웨어 파일(변수 파일의 크기를 템플릿과 견주어 버리는 판정과 받는 쪽의 256 MiB 상한 포함) — `fleet-receive`
  - 원격 등록·토큰·원격 지우기의 409 `remote_in_use` — `remotes`. 여러 클러스터 목록과 찾기 — `fleet-view`
  - 클러스터 안 라이브 마이그레이션 — `live-migration`, 그때 로컬 디스크를 대상 노드로 복사하는 것 — `local-disk-migration`, 꺼서 다른 노드로 옮기기 — `cold-move`
  - 옮기는 중인 VM의 전원·설정·스냅샷·볼륨 동작의 409 — `vm-power`, `vm-config`, `vm-snapshots`, `volumes`, `volume-snapshots`, `volume-move`
  - 통로 소켓의 소유자와 권한 — `qemu-isolation`. Task의 줄과 조회, 끝난 Task의 보관 — `tasks`. sanlock과 `host_id` — `shared-lvm`
  - 이미 대장에 있는 것: 공유 볼륨의 기록을 지우는 것 `Q-55`, 보내는 중인 VM과 비우기 `Q-360`, 게스트 도구 설치 중의 옮기기 `Q-311`, 보호 준비 중과 옮기는 VM의 N+1 판정 `Q-417`, 비우기 시뮬레이션 `Q-420`,
    문서의 `vtpm_encrypted` `D-138`
- **받는 쪽과 걸치는 것**(코드로만 확인. 대장 `Q-536`, `Q-537`):
  - 통로 표의 수명 30분과 긴 복사(`Q-536`). 원본은 표를 늘리거나 새로 받지 않는다. 표가 끝난 뒤 새 연결을 열면 403 `ticket_invalid`이고, 켜진 채 옮기기의 Task는 `migrating the memory failed`로, 꺼진 채 옮기기의 Task는
    `cannot copy disk`나 `cannot send`로 실패해 원본으로 되돌린다. 이미 열린 연결은 끊기지 않으므로 디스크가 하나이고 보낼 펌웨어 파일이 없는 꺼진 VM은 30분을 넘겨도 끝난다. 앵커 —
    `crates/orbivisor-api/src/tasks/fleet_migrate.rs::run`, `crates/orbivisor-api/src/tasks/fleet_move.rs::copy_disks`, `crates/orbivisor-api/src/fleet_tunnel.rs::verify`.
  - 확정한 대상이 4xx로 답하는 때(`Q-537`). 원본은 확정의 4xx를 까닭과 상관없이 확정 안 됨으로 보고 상태를 다시 묻지 않은 채 되돌린다. 되돌리며 보낸 `abort`가 실패해도(409 `incoming_committed`여도) 경고만 남기고 원본을 다시 돌린다.
    앵커 — `crates/orbivisor-api/src/fleet_commit.rs::commit`, `crates/orbivisor-api/src/tasks/fleet_migrate.rs::roll_back`, `crates/orbivisor-api/src/tasks/fleet_move.rs::roll_back`.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 의문: 확정된 VM이 대상에서 사라졌으면 확정 안 됨으로 본다. 지금 동작 — 대상이 확정한 뒤 그 VM을 지웠거나 셋째 클러스터로 옮겼으면 상태가 `absent`이고, `resolve`와 다시 뜬 원본은 원본을 되돌려 돌린다. 원본이 이미
    확정을 알고 쓴 `finalizing`에서도 다시 묻고 같은 답을 따른다. 셋째 클러스터에 VM이 있으면 두 벌이 된다. 앵커 — `crates/orbivisor-types/src/fleet_move.rs::commit_verdict`,
    `crates/orbivisor-api/src/fleet_commit.rs::settle`.
  - 의문: 원본 노드가 옮기는 도중 죽으면 VM이 오래 멈춘다. 지금 동작 — 리더는 오프라인 노드의 `running` Task를 닫지 않고, 표시가 있는 VM은 HA가 복구하지 않으며, `resolve`는 Task가 끝나지 않아 409 `vm_busy`다. 노드가
    돌아오거나 클러스터에서 빠질 때까지 풀 길을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/janitor.rs`, `crates/orbivisor-api/src/ha.rs::recoverable`, `crates/orbivisor-api/src/fleet_move.rs::resolve_fleet_migrate`.
  - 결함 의심: 리더가 닫은 옮기기 Task의 표시가 남는다. 지금 동작 — 시작 전에 노드가 오프라인이 되거나 노드가 빠지면 리더가 Task를 실패로 닫지만 실행기의 실패 정리를 거치지 않아 `status.fleet_move`가 남고, 사람이 `resolve`를 부를
    때까지 VM의 다른 동작이 409다. 의심하는 까닭 — Task를 만들지 못했을 때는 표시를 지운다. 앵커 — `crates/orbivisor-api/src/janitor.rs`, `crates/orbivisor-api/src/tasks.rs::cleanup`.
  - 결함 의심: 대상의 준비가 10초를 넘으면 켜진 채 옮기기의 예약이 실패한다. 지금 동작 — 원본은 원격 요청마다 답의 머리를 10초만 기다리는데, 켜진 VM을 받는 대상은 볼륨을 만들고 받는 QEMU를 띄운 뒤에 예약에 답한다. 넘으면 Task는
    `cannot reach remote cluster`로 실패하고 되돌린다. `wait`도 같은 10초다. 의심하는 까닭 — 대상이 자기 노드의 준비를 기다리는 한도는 120초, 다 받기를 기다리는 한도는 180초다. 준비가 실제로 10초를 넘는지는 재지 않았다. 앵커 —
    `crates/orbivisor-api/src/remote_client.rs::HEADER_TIMEOUT`, `crates/orbivisor-api/src/fleet_move.rs::remote_json`, `crates/orbivisor-peer/src/client.rs::MIGRATE_INCOMING_TIMEOUT`.
  - 결함 의심: 옮긴 VM의 유동 IP가 떨어지지 않는다. 지금 동작 — 확정 뒤의 정리는 볼륨과 VM의 기록만 지워, 유동 IP가 원본에 없는 VM을 가리킨 채 남는다. 미리 보기의 경고에도 없다. 의심하는 까닭 — VM 지우기 API는 그 VM에 붙은
    유동 IP를 뗀다. 앵커 — `crates/orbivisor-api/src/fleet_commit.rs::remove_records`, `crates/orbivisor-api/src/routing.rs::detach_vm`.
  - 결함 의심: viewer는 성공한 보내기를 목록에서 보지 못한다. 지금 동작 — 성공하면 원본에 VM이 없고, VM이 없는 줄은 루트에 모든 권한이 있고 범위 토큰이 아닐 때만 나온다. 모든 VM을 볼 수 있는 viewer와 operator에게도 없다. 의심하는
    까닭 — 안내서는 목록을 `cluster.read`(viewer 이상)의 것으로 적었고 함수의 주석은 루트를 모두 보는 주체라고 한다. 앵커 — `crates/orbivisor-api/src/fleet.rs::fleet_moves`, `crates/orbivisor-api/src/authz/index.rs::EffectiveIndex`.
  - 결함 의심: 끝난 옮기기를 30일 보인다는 한도가 기본 설정에서 쓰이지 않는다. 지금 동작 — 목록은 30일까지 거르지만 그 전에 리더가 만든 지 7일이 지났거나 1000개를 넘긴 끝난 Task를 지워 줄도 사라진다. 의심하는 까닭 — 상수의 주석과
    설계 §11, 안내서가 30일이라고 한다. 앵커 — `crates/orbivisor-api/src/fleet.rs::MOVES_KEEP_MS`, `crates/orbivisor-api/src/janitor.rs::expired_tasks`.
  - 결함 의심: 경고와 함께 성공한 옮기기가 목록에서 실패처럼 보인다. 지금 동작 — 성공한 Task의 경고가 줄의 `error`에 그대로 실리고 웹은 빨간 글로 보인다. 의심하는 까닭 — API의 설명은 `error`를 끝난 실패만의 까닭이라고 한다. 앵커 —
    `crates/orbivisor-api/src/fleet.rs::fleet_moves`, `crates/orbivisor-types/src/fleet_move.rs::FleetMoveRow`, `web/src/fleet/MovesPage.tsx`.
  - 결함 의심: 켜진 채 옮기기는 VM의 노드가 오프라인인지 보지 않는다. 지금 동작 — 기록의 단계가 `running`이면 202로 받고, 리더가 60초쯤 뒤 Task를 닫으면 표시가 남아 위의 "리더가 닫은 옮기기 Task"가 된다. 의심하는 까닭 — 꺼진 채 옮기기는
    409 `node_offline`이다. 노드가 끊긴 뒤 기록의 단계가 바뀌는지는 끝까지 따라가지 않았다. 앵커 — `crates/orbivisor-api/src/fleet_move.rs::check_source_vm`, `crates/orbivisor-api/src/fleet_move.rs::cold_source_node`.
  - 결함 의심: 웹이 켜진 GPU VM에 꺼진 채 옮기기를 권하지 않고 GPU 풀을 고를 칸이 없다. 지금 동작 — 켜진 GPU VM은 켜진 채 옮기기가 먼저 골라지고 409 `gpu_live_migration_unsupported`를 받아도 다른 방식을 권하지 않는다. GPU 풀의 이름이 다르면
    API나 CLI로만 옮길 수 있다. 의심하는 까닭 — 기밀 VM은 처음부터 꺼진 채 옮기기만 고르게 하고, 서버의 오류 글은 꺼서 옮기라고 한다. 앵커 — `web/src/fleet/model.ts::suggestCold`, `web/src/fleet/FleetMoveForm.tsx::FleetMoveSheet`.
  - 의문: 되돌리는 `abort`가 실패했을 때 다시 뜬 원본과 `resolve`가 다르게 한다. 다시 뜬 원본은 상태를 한 번 더 물어 이 Task의 예약이 남아 있으면 되돌리고, `resolve`는 409 `fleet_commit_unknown`으로 멈춘다. 앵커 —
    `crates/orbivisor-api/src/fleet_commit.rs::settle`, `crates/orbivisor-api/src/fleet_move.rs::resolve_fleet_migrate`.
  - 의문: 켜진 채 옮기기는 `new_ips`와 `start`를 거절하지 않고 무시한다. 꺼진 채 옮기기는 맞지 않는 `force_cpu`를 400으로 막는다. 앵커 — `crates/orbivisor-api/src/fleet_move.rs::incoming_request`.
  - 의문: `vm fleet-move`는 확정을 모를 때 끝 코드 3과 `vm fleet-resolve` 안내를 내지 않는다. `vm fleet-migrate --wait`만 낸다. 앵커 — `crates/orbivisorctl/src/fleet_move.rs::vm_fleet_move`.
