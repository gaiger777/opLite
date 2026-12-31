# backup-restore

> 기준 main `439f0bb0` (2026-12-31) · 도메인 protection · 계보 계획 27, 40, 59, 62, 64, 65, 68, 76, 94, 96, 103, 107, 139, 175, 176, 177, 194 · 안내서 `docs/guide/backup.md#백업과-복원`, `docs/guide/backup.md#저장소로-백업과-복원`

## Purpose

백업 복원은 백업 풀이나 백업 저장소의 VM 백업에서 새 VM을 만든다. 지금 있는 VM은 덮어쓰지 않으므로, 디스크를 잃거나 VM을 지운 운영자가 API·CLI·웹으로
안전하게 되살릴 수 있다. 다른 클러스터나 다른 네트워크로 되살릴 때는 복원 맵으로 네트워크·보안 그룹·게스트 주소·GPU 풀을 바꾼다.

## Requirements

### Requirement: 복원은 꺼진 새 VM을 만든다

API는 `POST /backups/{key}/restore`를 받으면 미리 정한 새 VM id를 대상으로 하는 Task `backup-restore`를 만들어 202로 답하고, 실행기는 그 id의 새 VM을
꺼진 채 만들며 백업과 원래 VM을 바꾸지 않아야 한다(SHALL).

#### Scenario: 복원 요청

- **GIVEN** 백업 풀에 `ready` 백업 `b1`이 있다
- **WHEN** `{"name": "web-2", "pool": "local"}`로 `POST /backups/b1/restore`를 부른다
- **THEN** 202이고 답의 `spec.op`는 `kind`가 `backup-restore`, `backup`이 백업의 id, `name`이 `web-2`, `pool`이 `local`이다
- **AND** `spec.target`은 아직 없는 VM의 id이고, 감사 로그의 설명은 `backup restore b1 → web-2`다

#### Scenario: Task가 끝났다

- **WHEN** Task가 `succeeded`로 끝난다
- **THEN** VM `web-2`의 id는 Task의 `spec.target`이고 `spec.power`는 `stopped`이며 메모리는 백업한 VM과 같다
- **AND** 백업 `b1`은 `ready`인 채 그대로 있다

#### Scenario: 원래 VM을 지운 뒤

- **GIVEN** 백업한 VM `web`을 지웠다
- **WHEN** 같은 이름 `web`으로 복원한다
- **THEN** 202다

### Requirement: 백업의 `backup.restore`가 있어야 한다

API는 그 백업의 `backup.restore`가 없는 사용자의 복원 요청을 거절해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **WHEN** 내장 역할 `viewer`인 사용자가 `b1`을 복원한다
- **THEN** 403 `forbidden`이다

#### Scenario: 운영자

- **WHEN** 내장 역할 `operator`인 사용자가 `b1`을 복원한다
- **THEN** 202다

### Requirement: 새 VM이 쓸 것마다 그 권한이 든다

API는 복원 요청에 새 폴더의 `vm.create`, 대상 풀에 VM 디스크를 만들 권한, 맵을 쓴 뒤의 NIC 네트워크(`user`는 빼고)마다 `network.assign`, 허용 주소가 든 NIC의
네트워크마다 `network.config`를 더 요구해야 한다(SHALL).

#### Scenario: 공유 폴더가 포함된 백업 복원

- **WHEN** 백업 VM 스펙에 공유 폴더가 있다
- **THEN** CLI `--no-shares`는 `no_shares=true`를 보내 연결을 비우고 복원한다. `--isolated`와는 함께 줄 수 없다. 사용자가 연결을 유지하면 바꾼 스펙으로 공유 폴더의 권한과 준비 상태를 검사한다

#### Scenario: 대상 풀의 권한이 없다

- **GIVEN** 대상 풀은 폴더에 들어 있고, 사용자는 그 풀을 읽을 수만 있고 `storage.allocate`가 없다
- **WHEN** 그 풀로 복원한다
- **THEN** 403 `forbidden`이고, 풀을 읽을 수도 없으면 404다

#### Scenario: 맵으로 바꾼 네트워크의 권한이 없다

- **GIVEN** 사용자가 네트워크 `lan`의 `network.assign`은 있고 `dr-lan`은 읽기만 할 수 있다
- **WHEN** `"networks": {"lan": "dr-lan"}`을 주어 복원한다
- **THEN** 403 `forbidden`이다

#### Scenario: 맨 위에 만들 권한이 없다

- **GIVEN** 사용자의 `vm.create`는 폴더 `/teamA`에만 있고, 백업한 VM에는 폴더가 없다
- **WHEN** `folder` 없이 복원한다
- **THEN** 400 `folder_required`다

#### Scenario: 컨테이너를 복원한다

- **WHEN** `vm.create` 등 VM을 만들 권한만 갖고 일반 격리 컨테이너를 복원한다
- **THEN** 새 폴더의 `vm.container`가 없으면 403 `forbidden`이고 강한 격리에는 이 권한을 추가로 요구하지 않는다
- **AND** 모든 노드가 `containers`를 알아야 하고 강한 격리는 `container-vm`까지 필요하며 빠진 기능이 있으면 409 `cluster_upgrading`이다

### Requirement: 준비된 백업만 되살린다

API는 `status.phase`가 `ready`가 아닌 백업의 복원을 409 `backup_not_ready`로, 지우는 Task가 끝나지 않은 백업의 복원을 409 `backup_busy`로 거절해야 한다(SHALL).

#### Scenario: 준비되지 않은 백업

- **WHEN** `pending`, `failed`, `receiving`인 백업을 차례로 복원한다
- **THEN** 모두 409 `backup_not_ready`다

#### Scenario: 지우는 중인 백업

- **GIVEN** `b1`의 `backup-delete` Task가 끝나지 않았다
- **WHEN** `b1`을 복원한다
- **THEN** 409 `backup_busy`다

#### Scenario: 같은 백업을 여러 번

- **GIVEN** `b1`을 복원하는 Task가 끝나지 않았다
- **WHEN** 다른 이름 `web-3`으로 `b1`을 또 복원한다
- **THEN** 202다

#### Scenario: 잠긴 백업과 의심 백업

- **GIVEN** `ready` 백업 하나는 잠겨 있고, 다른 하나는 의심 표시가 있다
- **WHEN** 둘을 API로 복원한다
- **THEN** 둘 다 202다

#### Scenario: 기다리는 사이 백업이 바뀌었다

- **WHEN** Task가 시작할 때 백업이 없어졌거나 `ready`가 아니다
- **THEN** Task는 `backup was deleted`나 `backup is not ready`로 실패하고 볼륨도 VM도 만들지 않는다

### Requirement: 쓰이지 않는 이름으로만 되살린다

API는 새 이름이 이름 규칙에 맞지 않으면 400으로, 이미 있는 VM의 이름이면 409 `name_taken`으로 거절하고, 실행기는 시작할 때 그 이름의 VM이 있으면 디스크를
만들기 전에 실패해야 한다(SHALL).

#### Scenario: 이미 쓰는 이름

- **GIVEN** VM `web`이 있다
- **WHEN** `{"name": "web", "pool": "local"}`로 복원한다
- **THEN** 409 `name_taken`이다

#### Scenario: 틀린 이름

- **WHEN** 이름 `Bad Name`으로 복원하거나 이름을 빼고 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 기다리는 사이 이름이 쓰였다

- **WHEN** Task가 시작할 때 `web-2`라는 VM이 이미 있다
- **THEN** Task는 원인 코드 `restore_name_taken`과 오류 `VM "web-2" already exists`로 실패한다

### Requirement: 새 VM은 백업한 때의 폴더에 놓인다

API는 새 VM의 폴더를 요청의 `folder`로, 없으면 백업에 담긴 VM 스펙의 폴더(백업한 때의 폴더)가 아직 있을 때 그 폴더로, 그것도 없으면 맨 위로 정해야
한다(SHALL).

#### Scenario: 폴더를 주지 않는다

- **GIVEN** 백업한 때 VM이 폴더 `/team`에 있었고 그 폴더가 아직 있다
- **WHEN** `folder` 없이 복원한다
- **THEN** 새 VM을 `/team`에 두는 것으로 보고 그 폴더의 권한과 할당량을 본다

#### Scenario: 폴더가 지워졌다

- **GIVEN** 백업한 때의 폴더를 지웠다
- **WHEN** 관리자가 `folder` 없이 복원한다
- **THEN** 새 VM은 맨 위에 놓인다

#### Scenario: 폴더를 모르는 노드가 있다

- **GIVEN** `folders`를 알리지 않은 노드가 있다
- **WHEN** `folder`를 주어 복원한다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 폴더 할당량을 요청 때 본다

API는 무중단 이중화 설정(`spec.vm_spec.ft`)이 없는 백업을 복원할 때 백업의 VM 스펙과 디스크별 `virtual_bytes`의 합으로 계산한 사용량을 대상 폴더에 더해
할당량을 넘으면 Task를 만들기 전에 409 `quota_exceeded`로 거절해야 한다(SHALL).

#### Scenario: VM 수가 찼다

- **GIVEN** 폴더 `/team`의 VM 할당량이 1이고 이중화 설정이 없는 VM 한 대와 그 VM의 백업이 있다
- **WHEN** `folder` 없이 `a3`으로 복원한다
- **THEN** 409 `quota_exceeded`이고 글은 `folder /team would use 2 of 1 VMs`다

#### Scenario: 받은 뒤에 할당량이 찼다

- **GIVEN** 이중화 설정이 없는 백업의 복원 요청을 202로 받은 뒤 다른 VM이 폴더의 남은 할당량을 썼거나 폴더가 지워졌다
- **WHEN** Task가 디스크를 모두 복사하고 새 VM `a3`을 쓴다
- **THEN** Task는 `cannot create VM "a3"`으로 시작하는 오류로 실패하고 만든 볼륨을 지운다

### Requirement: 백업이 가리키는 네트워크·보안 그룹·GPU 풀이 있어야 한다

API는 맵을 쓴 뒤의 VM 스펙이 가리키는 네트워크나 보안 그룹이 이 클러스터에 없으면 400 `invalid_request`로, GPU 풀이 없으면 400 `gpu_pool_missing`으로
거절해야 한다(SHALL).

#### Scenario: 네트워크와 보안 그룹

- **GIVEN** 백업한 VM의 NIC가 네트워크 `lan`과 보안 그룹 `web`을 쓰고, 둘 다 이 클러스터에 없다
- **WHEN** 복원하고, `lan`을 만든 뒤 또 복원하고, `web`도 만든 뒤 또 복원한다
- **THEN** 차례로 `network "lan"`을 말하는 400, `security group "web"`을 말하는 400, 202다

#### Scenario: GPU 풀

- **GIVEN** 백업한 VM이 GPU 풀 `a100`을 청구하고 이 클러스터에는 `h100`만 있다
- **WHEN** 맵 없이 복원한다
- **THEN** 400 `gpu_pool_missing`이고 글은 `gpu_pools`로 바꾸거나 `no_gpu`로 빼라고 한다

#### Scenario: 옮긴 네트워크가 NIC의 설정을 받지 못한다

- **GIVEN** 백업한 VM의 NIC에 속도 제한(`qos`)이나 보안 그룹이 있다
- **WHEN** 맵으로 그 NIC를 `user` 네트워크로 옮겨 복원한다
- **THEN** `qos`가 있으면 400 `invalid_qos`, 보안 그룹만 있으면 400 `invalid_request`다
- **AND** `qos`에 DSCP 표시가 있는데 SDN이 아닌 네트워크로 가면 400 `qos_dscp_needs_sdn`이다

#### Scenario: NIC 설정을 모르는 노드가 있다

- **WHEN** `sdn-services`를 알리지 않은 노드가 있는데 NIC에 `qos`가 있거나, `sdn-routing`을 알리지 않은 노드가 있는데 SDN NIC에 보안 그룹이 있다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: TPM·게스트 에이전트·NUMA 설정이 든 백업은 모든 노드가 알 때만 되살린다

API는 백업이 TPM 상태·`tpm`·`secure_boot`를 담았는데 `vtpm`을, `guest_agent`를 담았는데 `guest-agent`를, 게스트 도구 설정을 담았는데 `guest-tools`를, 전용
CPU·vNUMA·hugepages를 담았는데 `numa`를 알리지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: TPM 상태가 든 백업

- **GIVEN** `vtpm`을 알리지 않은 노드가 있고, 백업의 `status.tpm_state`가 참이다
- **WHEN** 그 백업을 복원한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 받은 뒤 옛 노드가 들어왔다

- **GIVEN** TPM을 쓰는 VM의 복원 Task가 기다리는 사이 `vtpm`을 모르는 노드가 생겼다
- **WHEN** Task가 시작한다
- **THEN** 볼륨을 만들기 전에 `some nodes do not support vtpm yet`으로 시작하는 오류로 실패한다

### Requirement: 풀 백업은 파일과 대상 풀을 함께 쓰는 노드에서 되살린다

API는 `status.node`가 있는 풀 백업의 Task를 그 노드에, 없으면 요청의 `node`나 백업 풀과 대상 풀을 함께 쓸 수 있는 온라인 노드 가운데 이름이 가장 앞선 노드에
두고, 그 노드가 두 풀을 쓸 수 없으면 409로 거절해야 한다(SHALL).

#### Scenario: 노드에만 있는 백업

- **GIVEN** 공유가 아닌 백업 풀의 백업 `b1`을 노드 `n2`가 썼다
- **WHEN** `node` 없이 복원하고, `"node": "node1"`로 또 복원한다
- **THEN** 앞의 것은 202이고 Task의 노드가 `n2`이며, 뒤의 것은 409 `backup_on_other_node`다

#### Scenario: 대상 풀이 그 노드에 없다

- **GIVEN** `b1`은 `n2`에 있고 풀 `here`의 노드 목록에는 `n2`가 없다
- **WHEN** 풀 `here`로 복원한다
- **THEN** 409 `pool_not_on_node`다

#### Scenario: 고른 노드의 풀이 준비되지 않았다

- **GIVEN** `status.node`가 없는 백업이고, `n2`의 백업 풀은 마운트되지 않았다
- **WHEN** `"node": "n2"`로 복원한다
- **THEN** 409 `pool_unavailable`이다

#### Scenario: 두 풀을 함께 쓰는 노드가 없다

- **WHEN** `node` 없이, 어느 온라인 노드에서도 백업 풀과 함께 쓸 수 없는 풀로 복원한다
- **THEN** 409 `no_node`다

#### Scenario: 노드가 오프라인이다

- **GIVEN** 노드 `n2`가 오프라인이다
- **WHEN** `status.node`가 없는 백업을 `"node": "n2"`로 복원하거나, `n2`가 쓴 백업을 `node` 없이 복원한다
- **THEN** 둘 다 409 `node_offline`이다

#### Scenario: 다른 노드에서 도는 Task

- **WHEN** `n2`가 쓴 백업의 복원 Task가 다른 노드에서 시작한다
- **THEN** `backup is stored on node`로 시작하는 오류로 실패하고 볼륨을 만들지 않는다

### Requirement: 저장소 백업은 저장소와 대상 풀을 함께 쓰는 노드에서 되살린다

API는 백업 저장소의 백업을 되살릴 Task를 요청의 `node`에, 없으면 저장소와 대상 풀을 함께 쓸 수 있는 온라인 노드 가운데 요청을 받은 노드를 먼저, 그다음 이름이
앞선 노드에 두어야 한다(SHALL).

#### Scenario: 요청을 받은 노드가 쓸 수 있다

- **GIVEN** 노드 `a`와 `b`가 모두 저장소와 대상 풀을 쓸 수 있다
- **WHEN** `b`가 `node` 없는 복원 요청을 받는다
- **THEN** Task의 노드는 `b`다

#### Scenario: 고른 노드가 저장소를 쓸 수 없다

- **WHEN** 저장소를 쓸 수 없는 노드를 `node`로 준다
- **THEN** 409 `store_not_on_node`다

#### Scenario: 저장소가 준비되지 않았다

- **WHEN** 저장소의 상태가 `ready`가 아닌 때 복원한다
- **THEN** 409 `store_not_ready`다

#### Scenario: 그 밖의 거절

- **WHEN** 오프라인 노드를 `node`로 주거나, 저장소는 쓸 수 있지만 대상 풀을 쓸 수 없는 노드를 주거나, `node` 없이 둘을 함께 쓰는 온라인 노드가 없다
- **THEN** 차례로 409 `node_offline`, 409 `pool_not_on_node`나 `pool_unavailable`, 409 `no_node`다
- **AND** 백업이 가리키는 저장소가 이 클러스터에 없으면 400 `invalid_request`다

### Requirement: 증분 백업은 체인을 이어 되살린다

API는 부모가 있는 풀 백업을 `incremental-backup`을 알리는 노드에서만 되살리게 하고, 실행기는 부모를 거슬러 전체 백업까지의 파일을 디스크마다 하나로 이어 읽되
체인이 어긋나면 볼륨을 만들기 전에 실패해야 한다(SHALL).

#### Scenario: 기능을 모르는 노드

- **GIVEN** 노드 `old`가 `incremental-backup`을 알리지 않는다
- **WHEN** `"node": "old"`로 증분 백업 `b2`와 전체 백업 `b1`을 복원한다
- **THEN** `b2`는 409 `cluster_upgrading`이고 `b1`은 202다

#### Scenario: 증분 둘을 거친 백업

- **GIVEN** 전체 백업 `b1` 위에 증분 `b2`, `b3`이 있고 둘 다 같은 블록을 바꿨다
- **WHEN** `b3`과 `b2`를 각각 복원한다
- **THEN** `b3`의 디스크는 `b3`이 쓴 블록을, `b2`의 디스크는 `b2`가 쓴 블록을 담고, 바뀌지 않은 곳은 둘 다 `b1`의 내용이다
- **AND** 새 볼륨은 다른 파일을 가리키지 않는다

#### Scenario: 부모가 없어졌다

- **WHEN** `b2`가 없어진 뒤 `b3`을 복원한다
- **THEN** Task의 오류는 `backup chain is broken: the parent of backup "b3" was deleted`다

### Requirement: 기록과 맞는 백업 파일만 되살린다

실행기는 풀 백업이면 매니페스트가 버전 1·2이고 백업 기록과 맞으며 파일이 백업 디렉터리 안의 일반 파일일 때만, 저장소 백업이면 디스크 수가 기록과 같을 때만
되살리고, 새 VM의 스펙은 매니페스트가 아니라 백업 기록에서 가져와야 한다(SHALL).

#### Scenario: 모르는 버전

- **WHEN** 매니페스트의 `version`이 3이다
- **THEN** Task는 `manifest version 3`을 말하는 오류로 실패하고 볼륨도 VM도 없다

#### Scenario: 기록과 다르다

- **WHEN** 매니페스트의 메모리가 기록과 다르거나 디스크가 하나 적다
- **THEN** Task는 `backup manifest does not match the backup record`로 실패한다

#### Scenario: 심볼릭 링크

- **WHEN** `disk1.qcow2`나 `vars.fd`가 디렉터리 밖을 가리키는 심볼릭 링크다
- **THEN** Task는 `disk1.qcow2 is not a regular file`처럼 실패한다

#### Scenario: 받지 않는 디스크 파일

- **WHEN** 매니페스트의 디스크 파일 이름에 경로가 들었거나, 디스크 파일이 다른 파일을 바탕으로 가리키는 이미지다
- **THEN** Task는 볼륨을 만들기 전에 `cannot restore disk`로 시작하는 오류로 실패한다

#### Scenario: 백업 뒤에 키를 회전했다

- **GIVEN** 암호화 VM의 풀 백업을 만든 뒤 KEK를 회전해, 기록의 감싼 키가 매니페스트의 것과 다르다
- **WHEN** 복원한다
- **THEN** 감싼 키의 차이는 어긋난 것으로 보지 않고 되살린다

#### Scenario: 저장소 백업

- **WHEN** 저장소 백업의 매니페스트에 든 디스크 수가 백업 기록과 다르다
- **THEN** Task는 `backup manifest does not match the backup record`로 실패한다

### Requirement: 디스크마다 대상 풀에 새 볼륨을 만든다

실행기는 백업한 디스크마다 이름이 `{새 이름}-disk{i}`이고 가상 크기와 내용이 백업과 같은 새 볼륨을 대상 풀이 담는 형식으로 만들어야 한다(SHALL).

#### Scenario: 디렉터리 풀로

- **GIVEN** 백업에 4 MiB와 2 MiB 디스크가 있고, 백업한 뒤 원래 디스크를 고쳤다
- **WHEN** `web-2`로 풀 `other`에 복원한다
- **THEN** `ready`인 볼륨 `web-2-disk0`(4 MiB)과 `web-2-disk1`(2 MiB)이 qcow2로 있고 내용은 백업한 때의 것이다

#### Scenario: 블록 풀로

- **WHEN** LVM-thin 풀로 복원한다
- **THEN** 볼륨의 형식은 `raw`다

#### Scenario: 저장소 백업

- **WHEN** 저장소의 12 MiB 디스크 백업을 복원한다
- **THEN** 새 볼륨의 내용은 백업한 디스크와 같다

#### Scenario: 볼륨 이름이 이미 있다

- **GIVEN** `web-2-disk0`이라는 볼륨이 이미 있다
- **WHEN** `web-2`로 복원한다
- **THEN** 새 볼륨의 이름은 `web-2-disk0-2`다

#### Scenario: 컨테이너의 루트를 복원한다

- **WHEN** 일반 격리의 풀 백업과 저장소 백업, 강한 격리의 저장소 백업을 각각 디렉터리 풀로 되살린다
- **THEN** 모두 `raw`이고 앞의 두 루트는 `rootfs`, 강한 격리의 루트는 `guest-rootfs`다
- **AND** RBD 풀을 대상으로 하면 400 `invalid_request`이고 강한 격리에서 도우미의 `max_sessions`가 0이면 복사 전에 작업이 실패한다

### Requirement: 새 VM은 원본의 MAC·노드·HA·예약·복제·GPU 장치를 물려받지 않는다

실행기는 일반 복원으로 만드는 VM의 NIC마다 새 MAC을 주고, 노드 배정·HA·스냅샷 예약·복제 대상·무중단 이중화 설정·GPU 청구의 고정 장치를 비워야 한다(SHALL).

#### Scenario: 복제 대상이 있던 VM

- **GIVEN** 백업한 VM에 복제 대상이 하나 있다
- **WHEN** 복원한다
- **THEN** 새 VM의 `node`와 `ha`는 없고 `replication`은 비어 있으며 MAC은 원래 VM과 다르다

#### Scenario: GPU 장치를 손으로 고른 VM

- **GIVEN** 백업한 VM의 GPU 청구가 장치 주소 하나를 고정했다
- **WHEN** 풀을 `h100`으로 바꿔 복원한다
- **THEN** 새 VM의 청구는 풀 `h100`이고 `device`는 없다

#### Scenario: 템플릿의 백업

- **GIVEN** 모든 노드가 `templates`를 알린다
- **WHEN** 템플릿의 백업을 복원한다
- **THEN** 새 VM도 템플릿이다

#### Scenario: 비우지 않는 설정

- **GIVEN** 백업한 VM에 CPU 모델과 플래그, 디스크의 버스와 부팅 순서, 게스트 에이전트 설정, VM 고정(`placement`), 라벨 `env=prod`가 있다
- **WHEN** 모든 노드가 `placement`를 알릴 때 복원한다
- **THEN** 새 VM의 CPU·디스크·게스트 에이전트 설정과 `placement`는 백업한 때와 같고, 백업이 담지 않는 라벨은 없다
- **AND** `placement`를 알리지 않은 노드가 있으면 새 VM의 `placement`는 비어 있다

#### Scenario: 이중화하던 VM의 백업

- **GIVEN** 백업의 `spec.vm_spec.ft`에 원본의 이중화 설정이 있고 복원 사전 검사를 통과했다
- **WHEN** `live`를 `false`로 두고 `web2`로 복원한다
- **THEN** `web2`의 `spec.power`는 `stopped`이고 `spec.ft`와 `spec.node`는 없다

### Requirement: IPAM이 관리하는 주소는 비어 있을 때만 지킨다

실행기는 IPAM이 주소를 관리하는 네트워크(SDN이거나 서브넷이 있는 브리지·VXLAN)에 붙는 NIC의 백업한 주소가 그 네트워크의 서브넷 안이고 비어 있으면 그대로
두고, 아니면 새 주소를 받아 바뀐 것을 Task의 경고로 남겨야 한다(SHALL).

#### Scenario: 원래 VM이 아직 쓰는 주소

- **GIVEN** 백업한 VM이 SDN 네트워크 `tenant`의 주소를 아직 쓴다
- **WHEN** 주소를 주지 않고 복원한다
- **THEN** Task는 `succeeded`이고 새 VM은 다른 주소를 받는다
- **AND** `status.error`에 원래 주소가 쓰이거나 서브넷 밖이라는 글과 새로 받은 주소가 있다

#### Scenario: 서브넷이 찼다

- **WHEN** 새로 줄 빈 주소가 없다
- **THEN** Task는 `cannot give the VM addresses: `로 시작하는 오류로 실패한다

#### Scenario: 고정 주소를 쓰던 NIC를 IPAM 네트워크로 옮긴다

- **GIVEN** 백업한 VM의 NIC 0은 서브넷이 없는 `lan`에 있고 cloud-init에 고정 주소가 있다
- **WHEN** 주소를 주지 않고 `"networks": {"lan": "tenant"}`로 서브넷이 있는 `tenant`로 옮겨 복원한다
- **THEN** NIC 0은 `tenant`의 새 주소를 받고 cloud-init의 NIC 0 주소 항목은 비며, 경고에 `NIC 0: dropped its cloud-init address settings`가 있다

#### Scenario: 서브넷이 없는 네트워크로 옮긴다

- **WHEN** `ips`에 주소가 있는 NIC 0을 SDN이 아니고 서브넷이 없는 네트워크 `lan`으로 옮겨 복원한다
- **THEN** NIC 0의 `ips`는 비고 경고에 `NIC 0: network "lan" has no subnets; dropped its addresses`가 있다
- **AND** 템플릿의 백업이면 모든 NIC의 `ips`를 비우고 이 경고를 남기지 않는다

### Requirement: 게스트에 남는 주소와 이름을 경고한다

실행기는 맵을 쓴 뒤의 cloud-init에 고정 IP 주소나 호스트 이름이 있으면 복원을 성공으로 끝내되 켜기 전에 바꾸라는 경고를 Task의 `status.error`에 남겨야
한다(SHALL).

#### Scenario: 고정 주소가 남았다

- **GIVEN** 백업한 VM의 cloud-init에 고정 주소 `2001:db8::5/64`가 있다
- **WHEN** 맵 없이 복원한다
- **THEN** Task는 `succeeded`이고 경고에 `the restored VM keeps the cloud-init static IP addresses 2001:db8::5/64; change them before starting it`이 있다

#### Scenario: 관리하지 않는 네트워크의 컨테이너를 되살린다

- **WHEN** `eth0`가 있는 컨테이너를 새 주소 지정 없이 `back`으로 복원한다
- **THEN** 호스트 이름을 새 이름으로 바꾸고 루트의 기존 주소 설정은 그대로 두며 성공한 작업의 `status.error`에 `keeps the address settings of eth0`를 남긴다
- **AND** `guest-rootfs`는 쓰기 도우미 VM에서 고치고 노드의 루트 작성기를 호출하지 않는다

### Requirement: UEFI 변수와 TPM 상태를 되돌린다

실행기는 백업에 담긴 UEFI 변수와 TPM 상태를 Task의 노드에 새 VM의 것으로 두고, 그 노드를 `status.firmware_node`에 적어야 한다(SHALL).

#### Scenario: UEFI VM

- **WHEN** UEFI 변수가 든 풀 백업이나 저장소 백업을 복원한다
- **THEN** 새 VM의 변수 파일은 백업한 것과 같다

#### Scenario: TPM VM

- **WHEN** TPM 상태가 든 백업을 복원한다
- **THEN** 새 VM의 TPM 상태는 백업한 것과 같고 파일 모드는 0600, 디렉터리는 0700이다
- **AND** `status.tpm_sha256`은 그 내용의 해시다

### Requirement: 암호화 백업은 새 키로 되살린다

실행기는 풀 백업이면 백업 기록에 암호화가 적힌 디스크마다, 저장소 백업이면 백업한 VM 스펙에 `encryption`이 있을 때 모든 디스크를, 새 데이터 키로 암호화한
볼륨으로 되살려야 한다(SHALL).

#### Scenario: 암호화 VM의 풀 백업

- **GIVEN** 암호화 볼륨을 쓰는 VM `vault`를 백업했다
- **WHEN** `vault-2`로 복원한다
- **THEN** 새 볼륨은 암호화돼 있고 원래 볼륨의 키가 아닌 새 키로 열리며 내용은 같다

#### Scenario: 암호화 VM의 저장소 백업

- **WHEN** 스펙에 `encryption`이 있는 VM의 저장소 백업을 복원한다
- **THEN** 새 볼륨은 모두 새 키로 암호화된다

#### Scenario: 키 공급자와 vTPM의 키

- **WHEN** 스펙에 `encryption`이 있는 VM의 백업을, 원래 KEK를 쓸 수 있는 클러스터에서 복원한다
- **THEN** 새 볼륨의 키는 원래 키 공급자로 감싸고, 그 공급자가 없으면 기본 공급자로 감싼다
- **AND** 새 VM의 vTPM 데이터 키는 새로 만들지 않고 백업한 VM의 것을 새 VM의 id로 다시 감싼 것이다

### Requirement: 쓸 수 없는 ISO의 드라이브는 비운다

실행기는 새 VM의 CD-ROM이 가리키는 ISO가 없거나, 준비되지 않았거나, Task의 노드에서 쓸 수 없으면 드라이브를 남긴 채 매체만 비우고 드라이브마다 경고를 남겨야
한다(SHALL).

#### Scenario: ISO 하나가 지워졌다

- **GIVEN** 드라이브 셋에 ISO `gone`(부팅 순서 3), ISO `kept`, 빈 매체가 있고 `gone`을 지웠다
- **WHEN** 복원한다
- **THEN** 새 VM의 매체는 차례로 없음, `kept`, 없음이고 첫 드라이브의 부팅 순서는 3이다
- **AND** 경고에 `CD-ROM drive 0: ISO "gone" is not available; the drive is empty`가 있다

### Requirement: 실패한 복원은 만든 것을 지운다

실행기는 orbivisord가 도는 채로 복원이 실패하면, 마지막에 VM을 만들었는지 알 수 없을 때를 빼고, 그 Task가 만든 볼륨과 펌웨어 사본을 지우고 새 VM을 남기지
않아야 한다(SHALL).

#### Scenario: 둘째 디스크를 읽지 못했다

- **GIVEN** 백업의 `disk1.qcow2`가 이미지가 아니다
- **WHEN** `web-2`로 복원한다
- **THEN** Task는 `cannot restore disk "disk1"`을 말하는 오류로 실패한다
- **AND** 볼륨 `web-2-disk0`과 `web-2-disk1`, 대상 풀의 파일, VM `web-2`가 없다

#### Scenario: VM을 만들었는지 알 수 없다

- **WHEN** 마지막에 VM을 쓰는 요청이 시간을 넘기거나 클러스터에 닿지 못한다
- **THEN** Task는 실패하지만, 나중에 생길 수 있는 VM이 쓸 볼륨과 펌웨어 사본은 지우지 않는다

#### Scenario: 복원 중에 orbivisord가 다시 떴다

- **GIVEN** 복원이 첫 디스크를 복사하는 중이다
- **WHEN** 그 노드의 orbivisord가 다시 뜬다
- **THEN** Task는 이어 가지 않고 `interrupted: orbivisord restarted`로 시작하는 오류로 실패하며, 아직 `pending`인 볼륨은 시작할 때의 정리가 지운다
- **AND** 볼륨을 모두 `ready`로 바꾼 뒤 VM을 쓰기 전에 끊겼으면 볼륨이 남아 운영자가 `volume delete`로 지운다

### Requirement: 복원 맵은 모든 노드가 알 때만 받는다

API는 요청에 `networks`·`security_groups`·`cloud_init_networks`·`cloud_init_dns`·`gpu_pools`·`no_gpu`가 있으면 모든 노드가 `restore-remap`을(뒤의 둘은 `gpu`도)
알릴 때만 받고 아니면 409 `cluster_upgrading`으로 거절하며, 받은 맵을 Task의 `spec.op.remap`에 실어야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** `restore-remap`을 알리지 않은 노드가 있다
- **WHEN** 네 가지 네트워크·주소 맵을 하나씩 주어 복원한다
- **THEN** 모두 409 `cluster_upgrading`이고, `"networks": {}`처럼 빈 맵이면 202다

#### Scenario: 맵을 받았다

- **WHEN** 모든 노드가 알릴 때 맵을 주어 복원한다
- **THEN** `spec.op.remap`은 준 맵과 같고, 빈 맵만 주면 `remap` 칸이 없다

#### Scenario: GPU 맵

- **GIVEN** `gpu`를 알리지 않은 노드가 있다
- **WHEN** `gpu_pools`나 `no_gpu`를 준다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 빈 주소 목록

- **WHEN** `"cloud_init_networks": []`를 준다
- **THEN** 빈 맵이 아니라 준 것으로 보아, 옛 노드가 있으면 409 `cluster_upgrading`이고 없으면 새 VM의 cloud-init 주소 설정을 비운다

### Requirement: 맵의 원본 이름은 백업한 VM이 쓰는 것이어야 한다

API는 `networks`·`security_groups`·`gpu_pools`의 원본 이름을 백업한 VM이 쓰지 않거나, `cloud_init_networks`의 항목이 NIC보다 많거나 주소의 꼴이 틀리면
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 백업에 없는 이름

- **WHEN** NIC가 `lan`과 `db`를 쓰는 백업에 `"networks": {"wan": "dr-lan"}`을 준다
- **THEN** 400이고 글에 `no NIC on network "wan"`이 있다

#### Scenario: 주소가 NIC보다 많다

- **WHEN** NIC 둘인 백업에 `cloud_init_networks`를 셋 준다
- **THEN** 400이고 글에 `3 entries but the backed-up VM has 2 NICs`가 있다

#### Scenario: 접두 길이가 없는 주소

- **WHEN** 고정 주소로 `10.0.0.5`를 준다
- **THEN** 400이다

### Requirement: 맵은 NIC의 네트워크와 보안 그룹을 바꾼다

실행기는 새 VM의 NIC에서 `networks`와 `security_groups`에 있는 이름을 대상 이름으로 바꾸고 맵에 없는 이름은 그대로 두며, 두 그룹이 같은 대상으로 가면 한 번만
걸어야 한다(SHALL).

#### Scenario: 일부만 바꾼다

- **GIVEN** 첫 NIC는 `lan`과 그룹 `web`·`ssh`를, 둘째 NIC는 `db`를 쓴다
- **WHEN** `lan`을 `dr-lan`으로, `web`을 `dr-web`으로 바꿔 복원한다
- **THEN** 새 VM의 네트워크는 `dr-lan`과 `db`이고 첫 NIC의 그룹은 `dr-web`과 `ssh`다

#### Scenario: 두 그룹이 하나로

- **WHEN** `web`과 `ssh`를 모두 `dr-ssh`로 바꾼다
- **THEN** 첫 NIC의 그룹은 `dr-ssh` 하나다

### Requirement: 맵은 cloud-init 주소와 DNS를 바꾼다

실행기는 `cloud_init_networks`와 `cloud_init_dns`를 받으면 새 VM의 cloud-init에서 그 칸만 통째로 바꾸고(IPAM이 주소를 관리하는 NIC의 주소는
빼고) 백업에 cloud-init이 없으면 새로 붙여야 한다(SHALL).

#### Scenario: 없던 cloud-init

- **GIVEN** 백업한 VM의 NIC는 서브넷이 없는 브리지 네트워크에 있고 cloud-init이 없다
- **WHEN** 고정 주소 `10.20.0.5/24`와 DNS 서버 `10.20.0.1`을 준다
- **THEN** 새 VM의 cloud-init은 준 `networks`와 `dns`만 담는다

#### Scenario: 주소만 바꾼다

- **GIVEN** 백업한 VM의 NIC는 서브넷이 없는 브리지 네트워크에 있고, cloud-init에 사용자 `ops`, 고정 주소, DNS 서버 `192.168.1.1`이 있다
- **WHEN** `cloud_init_networks`로 DHCP만 준다
- **THEN** 새 VM의 주소는 DHCP이고 사용자와 DNS 서버는 그대로다

### Requirement: SDN NIC에 준 고정 주소는 그대로 잡거나 실패한다

실행기는 `cloud_init_networks`가 SDN 네트워크의 NIC에 준 고정 주소를 cloud-init이 아니라 그 NIC의 IPAM 주소로 잡고, 잡을 수 없으면 다른 주소로 바꾸지 않고
Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 비어 있는 주소

- **GIVEN** 백업한 VM의 NIC 둘을 서브넷이 `10.10.0.0/24`인 SDN 네트워크 `tenant`로 옮긴다
- **WHEN** 첫 NIC에만 `10.10.0.50/24`를 주어 복원한다
- **THEN** 첫 NIC의 `ips`는 `10.10.0.50`이고 둘째 NIC는 IPAM이 고른 다른 주소를 받는다
- **AND** 첫 NIC의 cloud-init 주소 항목은 비어 있고 경고가 없다

#### Scenario: 이미 쓰는 주소

- **WHEN** 다른 VM이 쓰는 `10.10.0.50`을 준다
- **THEN** Task는 `cannot give NIC 0 the requested address 10.10.0.50 on network "tenant"`를 말하는 오류로 실패하고 VM이 없다

### Requirement: GPU 청구는 풀을 바꾸거나 뺀다

실행기는 `gpu_pools`에 있는 GPU 풀 이름을 대상 이름으로 바꾸고, `no_gpu`가 참이면 새 VM에서 GPU 청구를 모두 빼야 한다(SHALL).

#### Scenario: 풀을 바꾼다

- **WHEN** `a100`을 청구한 백업에 `"gpu_pools": {"a100": "h100"}`을 준다
- **THEN** 새 VM의 청구는 풀 `h100`이다

#### Scenario: GPU를 뺀다

- **WHEN** 같은 백업에 `"no_gpu": true`를 준다
- **THEN** 새 VM에 GPU 청구가 없다

### Requirement: CLI는 복원이 끝날 때까지 기다린다

CLI의 `backup restore`는 `--live`와 `--isolated`가 없으면 Task가 끝날 때까지 최대 24시간 기다린 뒤 결과를 보여야 한다(SHALL).

#### Scenario: 복원한다

- **WHEN** `orbivisorctl backup restore b1 --name copy --pool local`을 돌린다
- **THEN** 새 VM이 만들어진 뒤 `vm copy restored from backup b1`을 보이고 끝난다

#### Scenario: 이름이 없다

- **WHEN** `--isolated` 없이 `--name`을 빼고 돌린다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

### Requirement: CLI의 `--ip`는 백업의 cloud-init 설정과 합친다

CLI의 `backup restore`는 `--ip`로 준 NIC와 주소 체계만 백업의 cloud-init 주소 설정에서 바꿔 보내고, 맵 옵션을 주지 않으면 그 칸을 본문에 넣지 않아야 한다(SHALL).

#### Scenario: NIC 하나의 주소를 준다

- **GIVEN** 백업의 둘째 NIC에 고정 주소 `192.168.1.9/24`가, DNS 검색 도메인에 `corp`이 있다
- **WHEN** `--ip 0=10.0.0.5/24,gw=10.0.0.1,dns=1.1.1.1`을 준다
- **THEN** 본문의 `cloud_init_networks`는 첫 항목이 준 주소이고 둘째 항목이 `192.168.1.9/24`다
- **AND** `cloud_init_dns`의 서버는 `1.1.1.1`, 검색 도메인은 `corp`이다

#### Scenario: 받지 않는 값

- **WHEN** `--ip 0=slaac`이나 접두 길이가 없는 `--ip 0=10.0.0.5`를 준다
- **THEN** 인자 오류다

#### Scenario: 함께 쓸 수 없는 GPU 옵션

- **WHEN** `--gpu-pool a=b`와 `--no-gpu`를 함께 준다
- **THEN** 인자 오류다

### Requirement: 웹은 네트워크와 없는 보안 그룹의 대상을 고르게 한다

웹의 복원 대화상자는 백업한 VM의 네트워크마다 대상을 같은 이름이 있으면 그것으로 골라 두고, 이 클러스터에 없는 보안 그룹의 대상을 물으며, 고르지 않은 것이
있으면 요청을 보내지 않고 바꾼 것만 보내야 한다(SHALL).

#### Scenario: 없는 네트워크가 있다

- **GIVEN** 백업한 VM이 `lan`·`dmz`·`user`를 쓰고 이 클러스터에는 `lan`과 `dr-dmz`가 있다
- **WHEN** `dmz`의 대상을 고르지 않고, 다음에는 `dr-dmz`를 골라 복원을 누른다
- **THEN** 처음에는 네트워크를 고르라는 오류가 보이고, 다음에는 본문이 `networks`에 `{"dmz": "dr-dmz"}`만 담는다
- **AND** `user`는 묻지 않는다

#### Scenario: 없는 보안 그룹이 있다

- **GIVEN** NIC의 그룹이 `web`과 `prod-db`이고 이 클러스터에는 `web`과 `dr-db`가 있다
- **WHEN** 대화상자를 열어 `prod-db`의 대상으로 `dr-db`를 고르고 복원한다
- **THEN** `web`은 묻지 않고 본문의 `security_groups`는 `{"prod-db": "dr-db"}`다

#### Scenario: 이름과 풀

- **WHEN** 이미 있는 VM의 이름을 적고 풀을 고르지 않은 채 복원을 누른다
- **THEN** 두 칸에 오류가 보이고 요청을 보내지 않는다

#### Scenario: 복원 단추

- **WHEN** `backup.restore`나 `vm.create` 가운데 하나라도 어디에도 없는 사용자와, 둘 다 어딘가에 있는 사용자가 백업 표를 연다
- **THEN** 앞의 사용자에게는 복원 단추가 없고, 뒤의 사용자에게는 있되 `ready`가 아닌 백업의 것은 눌리지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 복원은 꺼진 새 VM을 만든다 | `crates/orbivisor-api/src/backups.rs::restore_backup` `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` | `crates/orbivisor-api/tests/backups.rs::restore_records_a_task_for_a_new_vm` `crates/orbivisor-api/tests/backup_tasks.rs::restore_makes_a_stopped_vm_from_the_backup` `crates/orbivisord/tests/backup.rs::running_vm_backup_restores_to_a_new_vm` | 시험 |
| 백업의 `backup.restore`가 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/backups.rs::viewers_read_backups_and_operators_manage_them` | 시험 |
| 새 VM이 쓸 것마다 그 권한이 든다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/authz/mod.rs::require_pool` `crates/orbivisor-api/src/authz/mod.rs::require_networks` `crates/orbivisor-api/src/vms.rs::check_allowed_addresses` `crates/orbivisor-api/src/containers.rs::check_privilege` `crates/orbivisor-api/src/containers.rs::require_containers` `crates/orbivisor-types/src/backup.rs::apply` `crates/orbivisor-api/src/shares.rs::check_vm` `crates/orbivisorctl/src/media.rs::fill` `crates/orbivisorctl/src/cli.rs::isolated_body` | — `crates/orbivisor-api/tests/backups.rs::restoring_without_the_shared_folders` `crates/orbivisorctl/src/media.rs::restore_map_fills_the_request` | 코드 |
| 준비된 백업만 되살린다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/backups.rs::backup_tasks` `crates/orbivisor-api/src/tasks/backup.rs::restore` | `crates/orbivisor-api/tests/backups.rs::restore_validates_the_request` `crates/orbivisor-api/tests/backups.rs::delete_records_a_task_where_the_backup_pool_is` `crates/orbivisor-api/tests/backups.rs::restore_records_a_task_for_a_new_vm` | 시험 |
| 쓰이지 않는 이름으로만 되살린다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-api/src/tasks/backup.rs::restore` | `crates/orbivisor-api/tests/backups.rs::restore_validates_the_request` | 시험 |
| 새 VM은 백업한 때의 폴더에 놓인다 | `crates/orbivisor-api/src/backups.rs::start_restore` | `crates/orbivisor-api/tests/quotas.rs::clone_and_restore_are_checked_before_the_task` | 시험 |
| 폴더 할당량을 요청 때 본다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/quota.rs::precheck` `crates/orbivisor-types/src/quota.rs::vm_usage` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-types/src/quota.rs::of_vm` `crates/orbivisor-api/src/tasks/clone.rs::discard` | `crates/orbivisor-api/tests/quotas.rs::clone_and_restore_are_checked_before_the_task` | 시험 |
| 백업이 가리키는 네트워크·보안 그룹·GPU 풀이 있어야 한다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/vms.rs::check_security_groups` `crates/orbivisor-api/src/backups.rs::check_gpu_pools` `crates/orbivisor-api/src/vms.rs::check_nic_qos` | `crates/orbivisor-api/tests/backups.rs::restore_needs_the_networks_and_security_groups_of_the_backup` `crates/orbivisor-api/tests/gpu_moves.rs::restore_maps_or_drops_gpu_pools` | 시험 |
| TPM·게스트 에이전트·NUMA 설정이 든 백업은 모든 노드가 알 때만 되살린다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/numa.rs::require_numa_feature` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/tasks/backup.rs::restore` | `crates/orbivisor-api/tests/vtpm_api.rs::restore_refuses_tpm_backups_on_old_clusters` | 시험 |
| 풀 백업은 파일과 대상 풀을 함께 쓰는 노드에서 되살린다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/backups.rs::first_node` `crates/orbivisor-api/src/volumes.rs::check_pool_on` `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/backups.rs::check_online` | `crates/orbivisor-api/tests/backups.rs::backups_in_local_pools_are_handled_on_their_node` `crates/orbivisor-api/tests/backups.rs::restore_validates_the_request` `crates/orbivisor-api/tests/backup_tasks.rs::restore_runs_only_on_the_node_holding_the_backup` `crates/orbivisor-api/tests/backups.rs::offline_nodes_do_not_take_backup_tasks` | 시험 |
| 저장소 백업은 저장소와 대상 풀을 함께 쓰는 노드에서 되살린다 | `crates/orbivisor-api/src/backups.rs::restore_store_node` `crates/orbivisor-api/src/backups.rs::check_store` `crates/orbivisor-api/src/backups.rs::check_store_on` `crates/orbivisor-api/src/backups.rs::check_online` `crates/orbivisor-api/src/backups.rs::find_store` | — | 코드 |
| 증분 백업은 체인을 이어 되살린다 | `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-api/src/tasks/backup.rs::read_chain` `crates/orbivisor-api/src/tasks/backup.rs::disk_chains` | `crates/orbivisor-api/tests/backups.rs::incremental_backups_restore_on_nodes_that_know_them` `crates/orbivisor-api/tests/backup_tasks.rs::restoring_an_incremental_backup_reads_its_whole_chain` | 시험 |
| 기록과 맞는 백업 파일만 되살린다 | `crates/orbivisor-api/src/tasks/backup.rs::read_manifest` `crates/orbivisor-api/src/tasks/backup.rs::regular_file` `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::read_snapshot` `crates/orbivisor-api/src/tasks/backup.rs::disk_chains` | `crates/orbivisor-api/tests/backup_tasks.rs::restore_refuses_another_manifest_version` `crates/orbivisor-api/tests/backup_tasks.rs::restore_checks_the_manifest_against_the_backup_record` `crates/orbivisor-api/tests/backup_tasks.rs::restore_refuses_symlinks_in_the_backup` | 시험 |
| 디스크마다 대상 풀에 새 볼륨을 만든다 | `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::serve` `crates/orbivisor-api/src/tasks/clone.rs::volume_name` `crates/orbivisor-api/src/tasks/clone.rs::copy_format` `crates/orbivisor-api/src/containers.rs::check_root_pool` `crates/orbivisor-api/src/tasks/agent_inject.rs::check_personalise` | `crates/orbivisor-api/tests/backup_tasks.rs::restore_makes_a_stopped_vm_from_the_backup` `crates/orbivisor-api/tests/backup_tasks.rs::restore_into_a_block_pool_writes_raw_volumes` `crates/orbivisor-api/tests/backup_store_tasks.rs::stopped_vm_backup_restores_and_deletes` `crates/orbivisor-api/src/tasks/clone.rs::volume_name_joins_cuts_and_numbers` `crates/orbivisor-api/tests/containers.rs::a_backup_comes_back_as_a_container` `crates/orbivisor-api/tests/containers.rs::a_guest_root_is_personalised_by_the_helper` `crates/orbivisor-api/tests/containers.rs::a_node_without_helpers_says_so_before_copying` | 시험 |
| 새 VM은 원본의 MAC·노드·HA·예약·복제·GPU 장치를 물려받지 않는다 | `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/tasks/backup_store.rs::restore` `crates/orbivisor-api/src/tasks/live_restore.rs::begin` | `crates/orbivisor-api/tests/backup_tasks.rs::restore_makes_a_stopped_vm_from_the_backup` `crates/orbivisor-api/tests/gpu_moves.rs::restore_maps_or_drops_gpu_pools` | 시험 |
| IPAM이 관리하는 주소는 비어 있을 때만 지킨다 | `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/ipam.rs::assign_new` `crates/orbivisor-api/src/ipam.rs::managed` `crates/orbivisor-api/src/ipam.rs::strip_sdn_nic_config` | `crates/orbivisor-api/src/ipam/tests.rs::restored_addresses_are_kept_when_free_and_replaced_with_a_warning` `crates/orbivisor-api/src/ipam/tests.rs::sdn_nics_of_new_vms_lose_groups_and_static_cloud_init` | 시험 |
| 게스트에 남는 주소와 이름을 경고한다 | `crates/orbivisor-api/src/tasks/clone.rs::identity_warning` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/tasks/container.rs::adopt` | `crates/orbivisor-api/tests/backup_tasks.rs::restore_empties_cdrom_drives_whose_iso_is_gone` `crates/orbivisor-api/tests/containers.rs::a_backup_comes_back_as_a_container` `crates/orbivisor-api/tests/containers.rs::a_guest_root_is_personalised_by_the_helper` | 시험 |
| UEFI 변수와 TPM 상태를 되돌린다 | `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::restore` | `crates/orbivisor-api/tests/backup_tasks.rs::restore_makes_a_stopped_vm_from_the_backup` `crates/orbivisor-api/tests/backup_store_tasks.rs::stopped_vm_backup_restores_and_deletes` `crates/orbivisor-api/tests/vtpm_tasks.rs::backups_carry_the_tpm_state_to_the_restored_vm` | 시험 |
| 암호화 백업은 새 키로 되살린다 | `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::restore` `crates/orbivisor-api/src/tasks.rs::fresh_encryption` `crates/orbivisor-api/src/tasks.rs::sealed_key` `crates/orbivisor-api/src/tasks.rs::restored_tpm_key` `crates/orbivisor-api/src/encryption.rs::moved` | `crates/orbivisor-api/tests/backup_tasks.rs::encrypted_pool_backup_keeps_the_key_and_restores_with_a_new_one` | 시험 |
| 쓸 수 없는 ISO의 드라이브는 비운다 | `crates/orbivisor-api/src/tasks/backup.rs::available_media` | `crates/orbivisor-api/tests/backup_tasks.rs::restore_empties_cdrom_drives_whose_iso_is_gone` | 시험 |
| 실패한 복원은 만든 것을 지운다 | `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks/clone.rs::discard` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::sweep_orphans` | `crates/orbivisor-api/tests/backup_tasks.rs::failed_restore_removes_the_volumes_it_made` | 시험 |
| 복원 맵은 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/backups.rs::RestoreRequest` `crates/orbivisor-api/src/backups.rs::start_restore` `crates/orbivisor-types/src/node.rs::RESTORE_REMAP` `crates/orbivisor-types/src/backup.rs::RestoreRemap::is_empty` | `crates/orbivisor-api/tests/backups.rs::restore_maps_wait_for_restore_remap` `crates/orbivisor-api/tests/backups.rs::restore_maps_ride_on_the_task` | 시험 |
| 맵의 원본 이름은 백업한 VM이 쓰는 것이어야 한다 | `crates/orbivisor-types/src/backup.rs::RestoreRemap::check` `crates/orbivisor-api/src/backups.rs::start_restore` | `crates/orbivisor-api/tests/backups.rs::restore_maps_are_checked` `crates/orbivisor-api/tests/gpu_moves.rs::restore_maps_or_drops_gpu_pools` | 시험 |
| 맵은 NIC의 네트워크와 보안 그룹을 바꾼다 | `crates/orbivisor-types/src/backup.rs::RestoreRemap::apply` | `crates/orbivisor-api/tests/restore_remap.rs::restore_maps_networks_groups_and_adds_cloud_init` `crates/orbivisor-types/src/backup.rs::restore_remap_rewrites_nics_and_cloud_init` | 시험 |
| 맵은 cloud-init 주소와 DNS를 바꾼다 | `crates/orbivisor-types/src/backup.rs::RestoreRemap::apply` `crates/orbivisor-api/src/tasks/backup.rs::apply_remap` | `crates/orbivisor-api/tests/restore_remap.rs::restore_maps_networks_groups_and_adds_cloud_init` `crates/orbivisor-api/tests/restore_remap.rs::restore_overwrites_cloud_init_addresses` | 시험 |
| SDN NIC에 준 고정 주소는 그대로 잡거나 실패한다 | `crates/orbivisor-api/src/tasks/backup.rs::apply_remap` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` | `crates/orbivisor-api/tests/restore_remap.rs::sdn_nics_take_the_given_address_or_fail` | 시험 |
| GPU 청구는 풀을 바꾸거나 뺀다 | `crates/orbivisor-types/src/backup.rs::RestoreRemap::apply` | `crates/orbivisor-api/tests/gpu_moves.rs::restore_maps_or_drops_gpu_pools` | 시험 |
| CLI는 복원이 끝날 때까지 기다린다 | `crates/orbivisorctl/src/cli.rs::BackupCmd` `crates/orbivisorctl/src/client.rs::BACKUP_WAIT` | `crates/orbivisord/tests/backup.rs::running_vm_backup_restores_to_a_new_vm` | 시험 |
| CLI의 `--ip`는 백업의 cloud-init 설정과 합친다 | `crates/orbivisorctl/src/media.rs::fill` `crates/orbivisorctl/src/media.rs::parse_restore_ip` `crates/orbivisor-types/src/dr.rs::cloud_init_networks` | `crates/orbivisorctl/src/media.rs::restore_map_fills_the_request` `crates/orbivisorctl/src/media.rs::parses_restore_addresses` | 시험 |
| 웹은 네트워크와 없는 보안 그룹의 대상을 고르게 한다 | `web/src/backups/BackupTable.tsx::RestoreDialog` `web/src/backups/BackupTable.tsx::BackupTable` | `web/src/backups/BackupsPage.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 공유 폴더가 포함된 백업 복원 조건을 반영했다. 기존 공유 폴더에 대한 참조와 복원 대상 디스크를 구별했다. 공유 데이터 자체의 복구는 미확인이다.

- **계보**: 설계 `docs/superpowers/specs/2026-11-04-backup-design.md`(새 VM으로만 되살린다, §2.4 복원 Task)에서 복원에 닿는 줄과 안내서의 두 절을 읽었다. 계획 문서는 통독하지 않고 열셋 모두
  파일과 제목이 있는지 보았으며, 아래에서 "본문"이라고 적은 것은 복원이 나오는 줄을 검색해 읽은 것이다. 27(복원)과 40(증분 체인)은 제목, 59(TPM 상태), 62(폴더와 권한), 64(`vm.dedicated`와
  `numa`), 65(SDN 주소), 94(GPU 맵), 103(암호화 백업), 139(`plan139-2` 허용 주소의 권한)는 본문, 68(저장소 백업)과 76(복원 맵과 `restore-remap`)은 설계·안내서와 코드 주석이다. 107은 본문에
  복원이라는 말은 없지만 IPAM을 서브넷이 있는 커널 네트워크로 넓히며 `assign_new`와 `strip_sdn_nic_config`를 고쳤다. 96(기능 `guest-tools`)은 코드 주석에서만 이어진다.
- **실기 확인**: 복원 흐름을 실제 장비에서 확인하지 못했다고 적은 문서는 찾지 못했다(찾은 범위: `docs/architecture.md`와 계획 27·76을 낱말로 검색). `docs/architecture.md` 19절은 계획 68의 S3를
  CI의 SeaweedFS와 가짜 S3로만 시험했다고 적었지만, 저장소 종류의 이야기이고 복원을 짚지 않아 `(실기 미확인)`을 붙이지 않았다(`backup-stores`의 몫).
  - 설계 176 §6은 강한 격리의 루트를 쓰기 도우미 VM에서 고치게 한다. `docs/guide/containers.md`의 복제와 복원 뒤의 이름과 주소 절에서 관리하지 않는 주소 처리 차이를 대조했다.
- **문서와 코드의 차이**:
  - 대장에 있는 것: `docs/guide/backup.md`의 권한 문장(복원은 operator 이상)은 `D-740`과 같은 줄이다. 복원은 역할이 아니라 백업의 `backup.restore`와 새 VM이 쓸 것마다의 권한을 본다.
  - `docs/guide/backup.md` 복원 맵 — 대상 네트워크나 보안 그룹을 쓸 권한이 없으면 400이다 — 네트워크는 읽을 수 있으면 403, 볼 수 없으면 404이고, 보안 그룹은 권한을 보지 않는다
    (`crates/orbivisor-api/src/authz/mod.rs::require`, `crates/orbivisor-api/src/backups.rs::start_restore`). 뒤의 것은 아래 결함 의심이다.
  - 같은 문서의 복원 — 새 볼륨은 블록 풀이면 raw, 아니면 qcow2다 — 공유 LVM 풀은 모든 노드가 `lvm-shared-qcow2`를 알리면 qcow2다(`crates/orbivisor-api/src/tasks/clone.rs::copy_format`).
  - 같은 문서의 복원 맵 — 웹은 네트워크를 고르게 한다 — 웹은 이 클러스터에 없는 보안 그룹의 대상도 묻는다(`web/src/backups/BackupTable.tsx::RestoreDialog`).
  - 설계 `docs/superpowers/specs/2026-11-04-backup-design.md`의 한계 — 형식 버전이 다른 매니페스트는 400이다 — 요청은 202로 받고 Task가 실패한다(같은 설계의 §2.4 구현 줄은 코드와 같다).
  - `docs/guide/encryption.md` 백업과 복원 — 암호화 풀 백업의 복원 대상은 파일 풀이다 — 대상 풀의 종류를 가리지 않고 블록 풀이면 LUKS를 거쳐 쓴다. 같은 문서의 표는 블록 풀로의 풀 백업 복원이
    된다고 적었다(`crates/orbivisor-api/src/tasks/backup.rs::restore`, `crates/orbivisor-driver/src/storage/lvm.rs::import_chain`).
  - `docs/guide/folders.md`의 "만들기·배포·복원" — CD-ROM에 넣는 ISO는 그 풀을 읽을 수 있어야 하고 못 보면 404다 — 복원은 ISO의 권한을 보지 않고, 있고 쓸 수 있으면 그대로 넣는다
    (`crates/orbivisor-api/src/tasks/backup.rs::available_media`).
  - `docs/guide/ha.md` 최적 배치의 "업그레이드 중" — 복원으로 만든 VM은 고정을 버리고, 모든 노드가 알 때 고정을 받는 것은 복제본이라고만 적었다 — 모든 노드가 `placement`를 알리면 복원한 VM도
    고정을 그대로 받는다(`crates/orbivisor-api/src/tasks/clone.rs::create_vm`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 복원은 꺼진 새 VM을…: 감사 설명. 준비된 백업만…: "잠긴 백업과 의심 백업", "기다리는 사이 백업이 바뀌었다". 쓰이지 않는 이름으로만…: "기다리는 사이 이름이 쓰였다"
  - 새 VM은 백업한 때의 폴더에…: 요청의 `folder`, "폴더가 지워졌다", "폴더를 모르는 노드가 있다". 시험은 할당량 거절로만 폴더를 드러낸다. 폴더 할당량을…: "받은 뒤에 할당량이 찼다"(없는 폴더의
    VM 만들기를 저장소가 거절하는 시험만 있다)
  - 백업이 가리키는 네트워크…: "옮긴 네트워크가 NIC의 설정을 받지 못한다", "NIC 설정을 모르는 노드가 있다"
  - TPM·게스트 에이전트·NUMA…: `guest-agent`·`guest-tools`·`numa`, "받은 뒤 옛 노드가 들어왔다"
  - 기록과 맞는…: "저장소 백업", "받지 않는 디스크 파일", "백업 뒤에 키를 회전했다". 디스크마다…: "볼륨 이름이 이미 있다"는 이름 짓는 함수의 시험만 있다.
  - 새 VM은 원본의 MAC…: "템플릿의 백업", "비우지 않는 설정", "이중화하던 VM의 백업", 스냅샷 예약. 시험의 원본에 넣어 둔 것은 복제 대상과 GPU 장치뿐이라, 노드와 HA는 새 VM에 없다는 것만 단언한다. 게스트에 남는…: 호스트 이름
  - IPAM이 관리하는 주소는…: 시험은 주소를 채우고 빼는 함수만 본다. 복원 Task의 상태와 경고로 이어지는 것, 서브넷이 있는 브리지·VXLAN, 템플릿은 코드로만 확인했다.
  - 암호화 백업은…: "암호화 VM의 저장소 백업", "키 공급자와 vTPM의 키". 실패한 복원은…: "VM을 만들었는지 알 수 없다", "복원 중에 orbivisord가 다시 떴다", 펌웨어 사본
  - 복원 맵은…: "GPU 맵", "빈 주소 목록". 웹은…: "복원 단추"에서 권한이 없는 사용자
  - CLI는 복원이…: 24시간. "이름이 없다"와 CLI의 `--ip`는…의 "함께 쓸 수 없는 GPU 옵션"은 `crates/orbivisorctl/src/cli.rs` 안의 명령줄 시험이 본다.
  - 대상 풀의 RBD 거부와 각 경로의 `raw` 형식 강제는 코드에서 확인했다.
- **다루지 않는 것**:
  - 백업 만들기·보기·지우기, 복원 중인 백업의 지우기 거절, `/backups` 화면 — `backups`. 증분을 만드는 규칙과 비트맵 — `incremental-backups`
  - `live`와 `--live`·`--wait`, 새 폴더의 `vm.power` — `live-restore`. `--isolated`와 격리 복원, 복구 시험 — `recovery-checks`. 파일 단위 복원 — `file-restore`, 게스트로 되돌려 쓰기 — `guest-file-restore`
  - DR 실행이 같은 복원 길을 쓰고 라벨을 다는 것 — `dr-runs` `dr-failover`, 계획의 맵 — `dr-plans`. 다른 클러스터의 백업 받기 — `backup-copies`, 읽기 전용 저장소에서 가져온 백업 — `backup-store-dr`
  - 저장소의 상태와 청크 읽기 — `backup-stores`. 백업의 검증과 가비지 수집 — `backup-store-upkeep`. 의심 백업의 복원 경고 — `backup-suspicion`. 백업 잠금 — `backup-locks`
  - 할당량의 셈 — `folder-quotas`. 전용 CPU·hugepages VM의 `vm.dedicated` — `numa-pinning`. 권한 셈과 공용 풀을 쓰는 공간 구성원 — `effective-permissions`
  - Task의 줄(복원은 백업의 줄에 선다)·시간 제한·읽을 권한 — `tasks`. 취소할 수 있는 Task(복원 Task의 취소는 409 `not_cancellable`이다) — `volume-move`. 데이터 키와 키 공급자 — `disk-encryption` `key-providers`
  - 꺼진 새 VM을 켤 때의 배치 검사 — `host-trust` `confidential-vm` `overcommit`. 복제와 템플릿 배포 — `templates-clones`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**(`Q-1958`은 모의 API에서 재현했고 나머지는 코드로 확인):
  - 결함 의심 `Q-1958` — 복원 사전 검사는 백업에 `ft`가 있으면 보조 몫까지 포함해 vCPU·전용 vCPU·디스크를 두 배, 메모리를 세 배로 세지만 새 VM은 `ft`를 지운 채 만든다.
    한도 512 MiB 중 256 MiB를 쓰는 폴더에 256 MiB 백업을 복원하는 [모의 요청](../../reviews/834cb920/README.md)에서 `ft`가 없으면 202, 있으면 1,024 MiB로 계산돼 409 `quota_exceeded`였다.
    요청 접수까지만 확인했으며 디스크 복원은 실행하지 않았다. `crates/orbivisor-api/src/backups.rs::start_restore`, `crates/orbivisor-types/src/quota.rs::vm_usage`, `crates/orbivisor-api/src/tasks/clone.rs::create_vm`
  - 대장에 있는 것: 평문 VM에 붙인 암호화 디스크가 저장소 백업에서 평문 볼륨으로 되살아난다 `Q-941`. 복원이 기능 `confidential-vm`과 `hardened-vm`을 보지 않는다 `Q-882`. 지우기 Task의 다시 확인이 라이브
    복원 Task를 보지 않는다 `Q-978`(라이브 복원 쪽은 `Q-947`). 읽기 전용으로 붙인 다른 클러스터의 복원을 주인이 모른다 `Q-996`. 검증 실패가 이번에 고르지 않은 백업에 번지지 않는다 `Q-992`. 사라진 청크를
    물려받은 증분이 `ready`가 된다 `Q-993`.
  - 결함 의심(보안 그룹과 ISO는 높음, 나머지는 중간): 복원이 VM 만들기가 보는 권한 일부를 보지 않는다. 지금 동작 — 새 VM의 보안 그룹(맵으로 바꾼 것도)의 `network.assign`, CD-ROM에 남는 ISO를 읽을 권한, GPU
    청구의 `gpu.use`와 풀의 `allowed_folders`, 노드 그룹의 `node_group.assign`, 제한된 CPU 플래그의 권한을 보지 않고 있는지만 보거나 아예 보지 않는다. 의심하는 까닭 — VM 만들기는 모두 본다.
    `docs/guide/folders.md`는 복원도 새로 거는 보안 그룹의 `network.assign`과 ISO를 읽을 권한을 본다고, `docs/guide/gpu.md`는 VM에 청구를 넣으려면 `gpu.use`와 허락한 폴더가 든다고 적었다. 복제·배포도 보안 그룹과
    ISO는 같은 뿌리다(GPU와 노드 그룹은 바꾼 청구만 본다). 앵커 — `crates/orbivisor-api/src/backups.rs::start_restore`, `crates/orbivisor-api/src/vms.rs::check_attachments`,
    `crates/orbivisor-api/src/cpu.rs::check_flag_privilege`.
  - 결함 의심(중간, 동작은 높음): 서브넷이 있는 브리지·VXLAN 네트워크의 NIC에 준 고정 주소가 다른 주소로 바뀐 채 복원이 성공한다. 지금 동작 — `cloud_init_networks`(CLI `--ip`)의 주소가 cloud-init에서 빠지고
    IPAM 주소로 옮겨지지 않아, NIC는 백업한 주소나 새로 고른 주소를 받고 `dropped its cloud-init address settings` 경고만 남는다. 의심하는 까닭 — SDN이면 준 주소를 잡거나 실패한다. 계획 107이 IPAM을 커널
    네트워크로 넓혔는데 맵은 SDN인지만 본다. DR 계획의 IP 규칙도 같은 길을 쓴다. 앵커 — `crates/orbivisor-api/src/tasks/backup.rs::apply_remap`, `crates/orbivisor-api/src/ipam.rs::managed`,
    `crates/orbivisor-api/src/ipam.rs::strip_sdn_nic_config`.
  - 결함 의심(중간): 암호화 VM의 저장소 백업은 원래 KEK가 없는 다른 클러스터에서 디스크를 다 받은 뒤 실패한다. 지금 동작 — 새 볼륨의 키는 이 클러스터의 공급자로 만들지만, 그 뒤 vTPM 데이터 키를 풀려고 원래
    KEK를 찾다가 실패하고 만든 볼륨을 지운다. TPM이 없는 암호화 VM도 같다. 의심하는 까닭 — `docs/guide/encryption.md`는 다른 클러스터로는 풀 백업 대신 저장소 백업을 쓰라고 하고, 볼륨 키에는 기본 공급자로
    넘어가는 길이 있다. 요청 때도 알리지 않는다. 앵커 — `crates/orbivisor-api/src/tasks/backup_store.rs::restore`, `crates/orbivisor-api/src/tasks.rs::restored_tpm_key`,
    `crates/orbivisor-api/src/encryption.rs::moved`.
  - 의문(중간): 마지막 검증이 실패한 백업의 복원을 막지도 알리지도 않는다. 지금 동작 — 요청, CLI, 웹의 복원 대화상자가 `status.verify`를 보지 않고, 웹 목록의 배지로만 드러난다. 까닭 — 의심 백업은 웹 대화상자가
    경고하고, 복구 지점 찾기와 DR은 검증에 실패한 백업을 뺀다. 의도인지 적은 곳은 찾지 못했다. 앵커 — `crates/orbivisor-api/src/backups.rs::start_restore`, `web/src/backups/BackupTable.tsx::RestoreDialog`.
  - 의문(낮음): 요청이 없는 폴더의 id를 거절하지 않는다. 지금 동작 — 권한 검사를 통과하는 관리자면 202이고, Task는 디스크를 다 복사한 뒤 저장소가 VM 쓰기를 거절해 실패하며 볼륨을 지운다. 까닭 — 요청 때 알 수
    있는 잘못이다. 관리자가 권한 검사를 통과한다는 앞부분은 따라가지 않았다. 앵커 — `crates/orbivisor-api/src/backups.rs::start_restore`, `crates/orbivisor-api/src/tasks/clone.rs::create_vm`.
  - 의문(낮음): 고정 주소를 쓰던 NIC를 IPAM 네트워크로 옮기면 어긋나는 두 경고가 남는다. 지금 동작 — `keeps the cloud-init static IP addresses`가 먼저, 그 주소를 뺐다는 `dropped its cloud-init address settings`가
    뒤에 붙는다. 까닭 — 앞의 경고를 주소를 빼기 전에 만든다. 앵커 — `crates/orbivisor-api/src/tasks/backup.rs::restore`, `crates/orbivisor-api/src/tasks/clone.rs::create_vm`.
