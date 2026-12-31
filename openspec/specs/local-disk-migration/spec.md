# local-disk-migration

> 기준 main `439f0bb0` (2026-12-31) · 도메인 mobility · 계보 계획 42, 121 · 안내서 `docs/guide/vms.md#라이브-마이그레이션`

## Purpose

노드 로컬 풀에 디스크가 있는 실행 중 VM을 라이브 마이그레이션할 때, 그 디스크를 대상 노드로 복사해 함께 옮긴다. 게스트가 도는 동안
복사하고 게스트가 멈춘 순간 대상 디스크를 원본과 같게 맞추며, 확정 전에 실패하면 원본이, 확정 뒤에는 대상이 유일한 디스크가 된다. 공유
스토리지가 없는 클러스터에서 VM을 끄지 않고 노드를 비우려는 운영자가 쓴다.

## Requirements

### Requirement: 노드 로컬 풀의 디스크만 복사한다

API와 실행기는 `POST /vms/{key}/migrate`로 옮기는 VM의 디스크 가운데 공유가 아닌 풀의 디스크만 복사 대상으로 삼고, 풀을 고르지 않았으면
대상 노드의 같은 이름 풀로 보내야 한다(SHALL).

#### Scenario: 로컬 디스크가 있는 VM

- **GIVEN** VM `db`의 디스크 `data`가 노드마다 따로 있는 풀 `local`에 있다
- **WHEN** `{"node": "node2"}`로 마이그레이션을 부른다
- **THEN** 202이고 Task `vm-migrate`의 `spec.op`은 `kind`와 `node`뿐이다(`pool` 칸이 없다)
- **AND** `data`는 `node2`의 풀 `local`로 복사된다

#### Scenario: 공유 풀의 디스크가 섞였다

- **GIVEN** VM의 디스크 둘은 `local`에, 하나는 공유 풀 `nas`에 있다
- **WHEN** 복사 계획을 세운다
- **THEN** 계획에는 `local`의 둘만 있고 `nas`의 디스크는 옮기지 않는다

### Requirement: 모든 노드가 storage-migration을 알릴 때만 디스크를 복사한다

API는 복사할 디스크가 있는데 기능 `storage-migration`을 알리지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `node2`가 `storage-migration`을 알리지 않았다
- **WHEN** 로컬 디스크가 있는 VM `db`를 `node2`로 옮긴다
- **THEN** 409 `cluster_upgrading`이고 문구는 `some nodes do not support storage migration yet (node2); upgrade them first`다

#### Scenario: 복사할 디스크가 없다

- **GIVEN** 같은 클러스터에서 VM `web`의 디스크는 모두 공유 풀에 있다
- **WHEN** `web`을 `node2`로 옮긴다
- **THEN** 이 기능을 보지 않고 202다

#### Scenario: 대상에 복제본이 있다

- **GIVEN** 대상 노드가 VM의 복제 대상이고 `node-replication`을 알리지 않은 노드가 있다
- **WHEN** 그 노드로 옮긴다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: pool은 복사하는 모든 디스크의 대상 풀이다

API는 요청에 `pool`이 있으면 복사할 디스크를 모두 대상 노드의 그 풀로 보내고, 복사할 디스크가 없으면 400 `invalid_request`로, 그런 풀이 없으면
404 `not_found`로 거절해야 한다(SHALL).

#### Scenario: 공유 풀을 골랐다

- **WHEN** 로컬 디스크가 있는 VM을 `{"node": "node2", "pool": "nas"}`로 옮긴다
- **THEN** 202이고 Task의 `spec.op.pool`은 `nas`다(로컬에서 공유 풀로도 옮긴다)

#### Scenario: 로컬 디스크가 없는 VM

- **WHEN** 디스크가 모두 공유 풀에 있는 VM `web`에 `pool`을 준다
- **THEN** 400 `invalid_request`이고 문구는 `VM "web" has no disks on node-local pools; pool applies only to them`이다

#### Scenario: 없는 풀

- **WHEN** 관리자가 `pool`에 없는 이름 `nope`을 준다
- **THEN** 404다

### Requirement: pools는 디스크마다 대상 풀을 정한다

API는 요청의 `pools`(볼륨 이름이나 id → 풀 이름)에 적힌 디스크만 그 풀로 보내고 나머지는 `pool`이나 같은 이름 풀을 따르게 하며, 복사하지 않는
디스크나 대상의 복제본으로 가는 디스크가 적혀 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 디스크 하나만 다른 풀로

- **GIVEN** 디스크 `os`와 `data`가 풀 `local`에 있다
- **WHEN** `{"node": "node2", "pools": {"data": "hdd"}}`로 옮긴다
- **THEN** `data`는 `node2`의 `hdd`로, `os`는 `local`로 간다

#### Scenario: 공유 풀의 디스크를 적었다

- **WHEN** `pools`에 공유 풀에 있는 이 VM의 디스크를 적는다
- **THEN** 400이고 문구에 `is not a node-local disk of the VM`이 있다

#### Scenario: 복제본으로 가는 디스크를 적었다

- **GIVEN** 대상 노드가 이 VM의 복제 대상이다
- **WHEN** `pools`에 그 로컬 디스크를 적는다
- **THEN** 400이고 문구에 `moves to its replica on the target node; it cannot get another pool`이 있다

#### Scenario: VM의 디스크가 아니거나 없는 풀이다

- **WHEN** `pools`에 이 VM의 디스크가 아닌 볼륨을 적거나, 없는 풀을 적는다
- **THEN** 앞의 것은 400, 뒤의 것은 404다

#### Scenario: disk-move를 모르는 노드가 있다

- **GIVEN** `disk-move`를 알리지 않은 노드가 있다
- **WHEN** `pools`를 주어 옮긴다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 고른 풀에 할당 권한이 있어야 한다

API는 `pool`과 `pools`에 적힌 풀마다 부른 사용자가 그 풀의 `storage.allocate`를 가졌거나 공용 풀을 쓰는 공간 구성원일 것을 요구해야
한다(SHALL).

#### Scenario: 풀을 쓸 권한이 없다

- **GIVEN** 사용자가 VM의 `vm.migrate`는 있고, 공용이 아닌 풀 `fast`는 읽기만 할 수 있다
- **WHEN** `pool`을 `fast`로 주어 옮긴다
- **THEN** 403 `forbidden`이다

#### Scenario: 풀을 고르지 않았다

- **WHEN** 같은 사용자가 `pool` 없이 옮긴다
- **THEN** 같은 이름 풀에 대한 할당 권한은 따로 보지 않는다

#### Scenario: 볼 수 없는 풀

- **WHEN** 사용자가 읽을 권한이 없는 풀 `pool-b`를 `pool`로 준다
- **THEN** 없는 풀과 같은 404이고 문구는 `storage pool "pool-b" not found`다

### Requirement: 대상 노드가 대상 풀을 쓸 수 있어야 한다

API는 복사할 디스크의 대상 풀을 대상 노드에서 쓸 수 없으면 409 `no_capacity`로 거절해야 한다(SHALL).

#### Scenario: 같은 이름 풀이 준비되지 않았다

- **GIVEN** `node2`가 풀 `local`을 준비되지 않았다고 알렸다
- **WHEN** `local`의 디스크 `data`가 있는 VM을 `node2`로 옮긴다
- **THEN** 409 `no_capacity`이고 문구는 `node "node2" cannot use storage pool "local" for disk "data"`다

#### Scenario: 고른 풀이 그 노드의 것이 아니다

- **GIVEN** 풀 `fast`의 `nodes`에 `node2`가 없다
- **WHEN** `pool`을 `fast`로 주어 `node2`로 옮긴다
- **THEN** 409 `no_capacity`다

### Requirement: 대상 풀이 담을 수 있으면 형식을 지킨다

스케줄러는 대상 풀이 디스크의 지금 형식을 담으면 그 형식 그대로, 담지 못하면 그 풀의 기본 형식으로 복사 계획을 세워야 한다(SHALL).

#### Scenario: qcow2를 LVM-thin으로

- **WHEN** 디렉터리 풀의 qcow2 디스크와 raw 디스크를 LVM-thin 풀로 옮긴다
- **THEN** 계획의 `format`은 둘 다 `raw`다

#### Scenario: 디렉터리 풀에서 디렉터리 풀로

- **WHEN** 같은 두 디스크를 같은 이름의 디렉터리 풀로 옮긴다
- **THEN** 하나는 `qcow2`, 하나는 `raw`로 그대로다

### Requirement: 스냅샷이 있으면 디스크를 복사하지 않는다

API는 복사할 디스크가 있는 VM에 VM 스냅샷이 있거나 복사할 디스크에 볼륨 스냅샷이 있으면 409 `migration_unsupported`로 거절해야 한다(SHALL).

#### Scenario: VM 스냅샷이 있다

- **GIVEN** VM `db`에 스냅샷이 있고 디스크 `data`는 로컬 풀 `local`에 있다
- **WHEN** `db`를 옮긴다
- **THEN** 409 `migration_unsupported`이고 문구가 스냅샷을 먼저 지우라고 알린다

#### Scenario: 볼륨 스냅샷이 있다

- **GIVEN** VM 스냅샷은 없고 `data`에 볼륨 스냅샷 `snap-1`이 있다
- **WHEN** `db`를 옮긴다
- **THEN** 409 `migration_unsupported`다

#### Scenario: 공유 풀만 쓰는 VM

- **GIVEN** 스냅샷이 있는 VM의 디스크가 모두 공유 풀에 있다
- **WHEN** 그 VM을 옮긴다
- **THEN** 스냅샷 때문에 거절하지 않고 202다

### Requirement: 실행기는 복사 계획을 시작할 때 다시 세워 VM 기록에 남긴다

원본 노드의 실행기는 Task를 시작하면 입장 제어의 줄에 서기 전에 그때의 VM·볼륨·풀 기록으로 복사 계획을 다시 세우고, `migrating`을 적는 같은 쓰기에
`status.migration.disks`로 남겨야 한다(SHALL).

#### Scenario: 복사하는 동안의 VM 기록

- **WHEN** 풀 `local`의 qcow2 디스크 `root`를 복사하는 중이다
- **THEN** `status.migration.disks`에 `root`의 볼륨 id, `pool`은 `local`, `format`은 `qcow2`인 항목이 하나 있다

#### Scenario: 그 사이 고른 풀이 지워졌다

- **GIVEN** 요청을 받은 뒤 실행기가 시작하기 전에 `pool`로 고른 풀이 지워졌다
- **WHEN** 실행기가 계획을 세운다
- **THEN** VM을 `migrating`으로 바꾸지 않고 Task가 원인 코드 `pool_not_found`로 실패한다(`pools`로 고른 풀이면 원인 코드 없이 `storage pool "hdd" not found`가 든 오류로 실패한다)

### Requirement: 대상에 자리가 모자라면 복사하기 전에 실패한다

원본 노드의 실행기는 대상 풀마다 새로 만들 디스크의 할당된 크기 합이 대상 노드가 알린 남은 공간보다 크면 대상 노드에 받을 준비를 요청하지 않고 원인 코드
`pool_full`로 실패해야 한다(SHALL).

#### Scenario: 남은 공간보다 크다

- **GIVEN** 디스크의 할당된 크기는 1048576바이트이고 `node2`가 알린 `local`의 남은 공간은 1000바이트다
- **WHEN** Task가 돈다
- **THEN** Task는 `failed`이고 `failure.code`는 `pool_full`, `params`는 `pool`, `node`, `need_bytes` `1048576`, `free_bytes` `1000`이다
- **AND** VM은 원본에서 계속 돌고 `node2`에는 아무것도 만들지 않는다

#### Scenario: 대상이 풀 상태를 알리지 않았다

- **GIVEN** 대상 노드가 그 풀의 상태를 알리지 않았다
- **WHEN** Task가 돈다
- **THEN** 공간을 보지 않고 복사로 간다

#### Scenario: 이미 있는 복제본

- **GIVEN** 대상 노드의 복제 항목이 `ready`이고 그 디스크를 담고 있다
- **WHEN** 필요한 공간을 셈한다
- **THEN** 그 디스크의 크기는 더하지 않는다

### Requirement: 대상은 같은 id와 같은 가상 크기로 새 볼륨을 만든다

대상 노드는 복사할 디스크마다 계획의 풀·형식에 같은 볼륨 id와 원본 이미지의 가상 크기로 볼륨을 만들고, 만든 크기가 원본과 다르면 만든 것을
지우고 실패해야 한다(SHALL).

#### Scenario: 풀이 크기를 올린다

- **GIVEN** 원본 디스크는 1048576바이트이고 대상 풀은 4194304바이트로 올려 만든다
- **WHEN** 대상 노드가 디스크를 만든다
- **THEN** `disk "data" would change size on pool "local" (1048576 → 4194304 bytes)`로 실패하고 만든 볼륨과 기록이 남지 않는다

#### Scenario: 암호화 볼륨

- **GIVEN** 복사할 디스크가 암호화 볼륨이다
- **WHEN** 대상 노드가 디스크를 만든다
- **THEN** 볼륨 기록의 같은 데이터 키를 이 노드의 키 고리로 풀어 암호화 볼륨으로 만들고, 풀지 못하면 실패한다

#### Scenario: 받는 QEMU를 띄우지 못했다

- **WHEN** 디스크를 만든 뒤 받는 QEMU가 뜨지 않는다
- **THEN** 만든 볼륨과 기록을 지우고 실패한다

### Requirement: 대상에 이미 있는 같은 볼륨은 덮지도 지우지도 않는다

대상 노드는 만들려는 풀에 같은 id의 볼륨이 이미 있으면 그 볼륨을 그대로 두고 마이그레이션을 실패시켜야 한다(SHALL).

#### Scenario: 공유인 풀을 로컬로 설정했다

- **GIVEN** 풀 `local`이 실제로는 두 노드가 같은 경로를 보아 `node2`에도 볼륨 `root`의 파일이 있다
- **WHEN** VM을 `node2`로 옮긴다
- **THEN** Task 오류에 `volume "root" already exists on node "node2" in pool "local"; is the pool really node-local?`이 있다
- **AND** 그 파일은 남고 VM은 원본에서 계속 돈다

### Requirement: 대상은 지금의 계획과 맞고 옛 사본이 없을 때만 받는다

대상 노드는 요청의 디스크가 VM 기록의 복사 계획과 다르거나, 기록 잠금을 얻은 뒤 VM이 더는 이 Task로 이 노드에 오는 중이 아니거나, 같은 볼륨·풀을
적은 다른 Task의 기록이 정리 뒤에도 남아 있으면 아무것도 만들지 않고 받기를 거절해야 한다(SHALL).

#### Scenario: 리더를 따라잡지 못해 앞선 사본의 기록이 남는다

- **WHEN** 정리에서 5초 안에 리더의 확인 위치를 반영하지 못하고 다른 Task의 같은 볼륨·풀 기록이 남는다
- **THEN** `left_copy`가 그 기록을 찾아 새 디스크를 만들기 전에 이번 받기를 거절한다

#### Scenario: 디스크 목록이 다르다

- **WHEN** VM 기록의 계획에 있는 디스크를 빼거나 다른 볼륨을 넣어 받을 준비를 요청한다
- **THEN** 문구에 `do not match`가 든 거절이고 볼륨도 기록 파일도 만들지 않는다

#### Scenario: 잠금을 기다리는 사이 원본이 되돌렸다

- **GIVEN** 앞선 받기가 디스크 기록 잠금을 쥐고 있다
- **WHEN** 기다리는 사이 원본이 마이그레이션 표시를 지운다
- **THEN** 잠금을 얻은 뒤 `is not migrating to this node`로 거절한다

#### Scenario: 옛 사본을 지우지 못했다

- **GIVEN** 앞선 마이그레이션이 이 노드에 남긴 사본과 그 기록이 있고 지우기가 실패했다
- **WHEN** 같은 VM을 다시 받는다
- **THEN** `an earlier copy of disk "data" in pool "local" is not cleaned up on this node yet`로 시작하는 오류로 실패한다
- **AND** 다음 받기에서 옛 사본을 지우면 새로 만들고 받는다

### Requirement: 게스트가 도는 동안 TLS로 디스크를 미러한다

대상 노드는 받는 QEMU에서 복사할 디스크만 메모리 포트와 다른 포트의 NBD로 서로 인증하는 TLS를 걸어 내보내고, 원본 노드는 디스크마다 미러
하나로 모두 따라잡을 때까지 복사한 뒤에만 메모리를 보내야 한다(SHALL).

#### Scenario: 둘째 디스크만 로컬이다

- **GIVEN** VM의 첫 디스크는 공유 풀, 둘째 디스크는 로컬 풀에 있다
- **WHEN** 대상 노드가 받을 준비를 한다
- **THEN** 둘째 디스크만 내보내고, 답의 `port`는 61000, `nbd_port`는 61001처럼 `[migration] ports` 안의 서로 다른 포트다

#### Scenario: 빈 포트가 하나뿐이다

- **GIVEN** 대상 노드의 `[migration] ports`에 빈 포트가 하나 남았다
- **WHEN** 로컬 디스크가 있는 VM을 옮긴다
- **THEN** `no free migration port in`이 든 오류로 실패하고 대상 풀에 파일이 남지 않는다

### Requirement: 미러는 게스트가 멈춘 스위치오버 직전에 끝낸다

원본 노드는 메모리 전송이 게스트를 멈춘 `pre-switchover`에 닿으면 모든 미러를 오류 없이 끝낸 뒤에만 전송을 이어 가고, 하나라도 실패하면
마이그레이션을 취소해야 한다(SHALL).

#### Scenario: 미러를 끝낸다

- **WHEN** 디스크 둘을 미러하던 전송이 `pre-switchover`에 닿는다
- **THEN** 두 미러를 끝내고 대상 연결을 닫은 다음 `migrate-continue`를 보낸다

#### Scenario: 마지막에 쓰기 오류가 났다

- **WHEN** 스위치오버에서 미러 하나가 `Input/output error`로 끝난다
- **THEN** `migrate-continue`를 보내지 않고 `migrate_cancel`로 취소하며 VM은 원본에서 이어서 돈다

### Requirement: 디스크 복사에는 시간·정체·대역폭 한도가 있다

원본 노드는 디스크 복사가 `[migration] disk_timeout`(기본 12시간) 안에 끝나지 않거나 복사한 양의 합이 10분 동안 늘지 않으면 실패시키고,
`[migration] bandwidth_mib`이 0이 아니면 그 값을 복사하는 디스크 수로 나눠 디스크마다의 상한으로 걸어야 한다(SHALL).

#### Scenario: 시간 안에 끝나지 않는다

- **WHEN** 복사량은 늘지만 `disk_timeout`이 지난다
- **THEN** 미러를 치우고 `disk copy did not finish within 12h`가 든 오류로 실패한다

#### Scenario: 링크가 끊겨 멈췄다

- **WHEN** 10분 동안 복사량이 늘지 않는다
- **THEN** 미러를 치우고 `disk copy made no progress for 10m`이 든 오류로 실패한다

#### Scenario: 디스크가 둘이다

- **GIVEN** `bandwidth_mib = 100`이다
- **WHEN** 디스크 둘을 복사한다
- **THEN** 디스크마다 50 MiB/s가 상한이다

#### Scenario: 틀린 설정

- **WHEN** `disk_timeout = "0s"`나 단위 없는 `"12"`로 노드를 시작한다
- **THEN** 설정을 읽지 못해 시작하지 않는다

### Requirement: 복사의 진행률은 두 단계로 적는다

원본 노드의 실행기는 디스크를 복사하는 동안 Task의 `status.progress`에 단계 `copying-disks`와 디스크 전체의 `done_bytes`·`total_bytes`를, 메모리를
보내기 시작하면 단계 `migrating-memory`를 적고, 이미 끝난 Task에는 적지 않아야 한다(SHALL).

#### Scenario: 메모리 단계로 넘어간다

- **WHEN** 디스크 복사가 끝나고 메모리를 보내기 시작한다
- **THEN** `stage`는 `migrating-memory`이고 `done_bytes`와 `total_bytes`는 디스크 복사의 마지막 값에서 시작한다
- **AND** Task가 성공하면 `progress`가 없다

#### Scenario: 쓰는 간격

- **WHEN** 복사량이 계속 바뀐다
- **THEN** 첫 변화는 곧바로, 그 뒤에는 5초에 한 번까지 적는다

#### Scenario: 다른 쪽이 Task를 끝냈다

- **GIVEN** 복사하는 동안 Task가 `failed`로 적혔다
- **WHEN** 복사가 이어진다
- **THEN** Task를 `running`으로 되살리지 않는다

### Requirement: 미러하는 중에 취소하면 원본에서 계속 돈다

원본 노드의 실행기는 디스크를 미러하는 동안 Task에 취소 요청이 붙으면 복사를 그만두고 원본 VM을 그대로 둔 채 Task를 원인 코드
`task_cancelled`로 실패시켜야 한다(SHALL).

#### Scenario: 큰 디스크를 복사하다 취소한다

- **GIVEN** 복제본이 없는 노드로 미러하는 중이고 `vm-migrate` Task의 단계가 `copying-disks`다
- **WHEN** `POST /tasks/{key}/cancel`이 202로 받아들여진다
- **THEN** 1초 안팎으로 미러를 치우고 Task는 `failed`, `failure.code`는 `task_cancelled`다
- **AND** 대상 노드가 만든 사본은 다른 실패와 같이 지운다

### Requirement: 증분 백업의 변경 기록은 형식이 그대로일 때만 함께 옮긴다

원본 노드는 미러하는 디스크의 변경 기록(dirty bitmap)을 메모리와 함께 대상으로 보내되, qcow2에서 raw로 바뀌는 디스크의 것은 미러 전에 지우고
복제본을 따라잡아 옮길 때는 보내지 않아야 한다(SHALL).

#### Scenario: qcow2에서 raw로

- **GIVEN** qcow2 디스크에 변경 기록 `opl-a`, `opl-old`가 있다
- **WHEN** 그 디스크를 raw로 미러한다
- **THEN** 미러를 시작하기 전에 둘을 지운다(다음 백업은 전체다)

#### Scenario: 복제본이 있는 노드로 옮겼다

- **GIVEN** VM에 다른 복제 대상과 증분 백업이 있다
- **WHEN** 복제본을 따라잡아 옮긴다
- **THEN** 다른 대상으로의 다음 복제와 다음 백업은 전체다

### Requirement: 확정 뒤에는 볼륨 기록을 옮긴 다음 원본을 지운다

원본 노드의 실행기는 확정된 뒤 볼륨 기록의 풀·형식·노드를 대상으로 고친 다음에만 마이그레이션 표시를 지우고, 원본 QEMU가 꺼진 것을 확인한 다음에만
원본 볼륨을 지워야 한다(SHALL).

#### Scenario: 성공한 복사

- **WHEN** `node1`의 `local`에 있던 디스크 `root`를 `node2`로 옮긴다
- **THEN** 볼륨의 이름과 id는 그대로이고 `status.node`는 `node2`다
- **AND** `node1`의 파일과 `node1`의 기록 파일이 지워지고 `node2`의 파일은 남는다

#### Scenario: 연결 복제였던 디스크

- **GIVEN** 디스크의 `spec.base`가 템플릿의 볼륨을 가리킨다
- **WHEN** 확정된다
- **THEN** 같은 풀·같은 형식이어도 `spec.base`를 지운다(대상은 기반까지 읽어 쓴 독립 볼륨이다)

#### Scenario: 원본을 지우지 못했다

- **WHEN** 확정 뒤 원본 볼륨 지우기가 실패한다
- **THEN** Task는 `succeeded`이고 원본 파일과 기록 파일이 남아 다음 정리가 다시 지운다

#### Scenario: 원본 QEMU가 꺼지지 않는다

- **WHEN** 확정 뒤 원본 QEMU를 끄지 못한다
- **THEN** 원본 볼륨을 지우지 않고 정리로 미룬다

### Requirement: 확정 전에 실패하면 원본은 그대로 두고 대상의 사본을 지운다

원본 노드의 실행기는 확정 전에 실패하면 볼륨 기록과 원본 볼륨을 바꾸지 않고 VM을 원본에서 계속 돌리며, 대상 노드가 받는 QEMU를 끄고 만든 사본을
지우게 해야 한다(SHALL).

#### Scenario: 단계마다의 실패

- **WHEN** 대상의 크기가 달라짐, 미러 중 연결 끊김, 스위치오버의 쓰기 오류, 대상의 받기 실패 가운데 하나가 난다
- **THEN** Task는 `failed`이고 VM은 원본에서 `running`이며 볼륨 기록의 `pool`과 `status.node`는 원본 그대로다
- **AND** 대상의 사본과 두 노드의 기록 파일이 지워진다

#### Scenario: 대상 노드에 닿지 않는다

- **WHEN** 되돌리는 동안 대상 노드가 답하지 않는다
- **THEN** 원본은 계속 돌고, 대상의 사본은 그 노드의 다음 정리가 지운다

### Requirement: 노드는 기록 파일에 적힌 남은 사본만 지운다

노드는 마이그레이션이 끝난 뒤 자기 기록 파일 `{data_dir}/migration-disks/{task}.json`에 자기가 만들었거나 원본이라고 적힌 볼륨이면서 볼륨 기록이 가리키는
지금 위치(로컬 풀은 노드와 풀 이름, 공유 풀은 풀 이름)가 아닌 것만 지워야 한다(SHALL).

#### Scenario: 되돌려진 대상과 확정된 대상

- **GIVEN** 대상 노드의 기록에 풀 `local`의 사본이 만들었다(`created`)고 적혀 있다
- **WHEN** 마이그레이션이 끝난 뒤 정리가 돈다
- **THEN** 볼륨 기록이 아직 원본 노드를 가리키면 사본과 기록을 지우고, 이 노드의 `local`을 가리키면 기록만 지운다

#### Scenario: 같은 공유 풀의 볼륨을 다른 노드에서 쓴다

- **GIVEN** 대상 기록에 `created: true`인 볼륨이 하나 있고, 지금 볼륨의 풀 이름은 그 기록과 같다
- **WHEN** 풀이 `shared: true`인 디렉터리이고 `status.node`가 비었거나 다른 노드를 가리킬 때 정리한다
- **THEN** 볼륨을 지우지 않고 대상 기록만 지운다
- **AND** NFS·RBD·공유 LVM도 같은 규칙을 쓰며 정리 때문에 볼륨의 `status.node`를 고쳐 쓰지 않는다

#### Scenario: 확정됐지만 볼륨 기록이 아직 원본이다

- **GIVEN** 원본 노드의 기록이 있고 볼륨 기록은 아직 원본 노드를 가리킨다
- **WHEN** 정리가 돈다
- **THEN** 원본 볼륨을 지우지 않는다

#### Scenario: 만들었는지 모르는 볼륨

- **GIVEN** 기록에 볼륨이 있지만 만들었다는 표시가 없다(만들다 죽었거나 남의 파일이다)
- **WHEN** 취소나 정리가 그 기록을 본다
- **THEN** 볼륨은 남기고 기록만 지운다

#### Scenario: 기록 파일의 꼴

- **WHEN** 대상 노드가 디스크를 만든다
- **THEN** 만들기 전에 `role`이 `target`인 기록을 0600으로 쓰고, 만든 뒤 그 볼륨의 `created`를 `true`로 다시 쓴다

#### Scenario: 원본 노드의 기록

- **WHEN** 원본 노드가 복사를 준비한다
- **THEN** 대상 노드에 받을 준비를 요청하기 전에 확정 뒤 지울 원본을 `role`이 `source`인 기록에 쓰고, 쓰지 못하면 복사를 시작하지 않고 실패한다
- **AND** 대상의 복제본으로 옮기는 디스크는 이 노드의 복제본으로 남으므로 적지 않는다

#### Scenario: 읽을 수 없는 기록과 없는 풀

- **WHEN** 정리가 읽을 수 없는 기록 파일이나, 풀의 기록이 없는 사본을 만난다
- **THEN** 앞의 것은 경고하고 건너뛰어 볼륨을 건드리지 않고, 뒤의 것은 지운 것으로 보고 기록만 지운다

### Requirement: 위치가 확정되지 않았거나 사본을 쓸 수 있으면 정리를 미룬다

노드는 디스크를 받는 준비가 끝나고 리더가 확인한 위치까지 변경을 반영한 뒤, 해당 마이그레이션이 끝났고 기록에 든 볼륨을 옮기는 Task가 없으며
이 노드의 QEMU가 쓰지 않는 것으로 판단한 사본만 정리해야 한다(SHALL).

#### Scenario: 리더 상태 확인이 한 번 실패한다

- **WHEN** 남은 디스크 기록이 있고 첫 `read_index`가 실패한다
- **THEN** 5초 기한까지 200ms보다 더 남았으면 200ms 뒤 남은 시간을 넘겨 재시도한다
- **AND** 다시 확인할 시간이 없으면 이번 정리를 멈추고 다음 주기에 다시 본다. 기록이 없으면 리더에게 묻지 않는다

#### Scenario: 팔로워가 실패한 마이그레이션의 사본을 정리한다

- **GIVEN** 받는 노드는 팔로워이고 취소한 마이그레이션의 `target` 기록과 로컬 사본이 남았으며 받는 QEMU는 꺼졌다
- **WHEN** `read_index`로 리더가 확인한 인덱스까지 반영하고 볼륨이 여전히 원본 노드에 있는 것을 확인한다
- **THEN** 팔로워도 자기 노드에 만든 사본과 기록을 지운다
- **AND** 5초의 전체 기한 내에 리더 상태를 확인하지 못하면 이번 디스크 정리에서 어느 기록도 지우지 않는다

#### Scenario: 같은 노드의 로컬 풀로 되옮긴다

- **GIVEN** 이 노드의 `local`에 대상 기록이 남았고 지금 볼륨의 풀은 `nas`다
- **WHEN** 이 노드의 `volume-move`가 그 볼륨을 `local`로 되옮기는 중이라 정리 때 `running`이 보인다
- **THEN** 사본과 기록을 남긴다. 성공 후 다시 확인한 위치가 이 노드이고 풀이 `local`이면 기록만 지운다
- **AND** 한 기록에 든 볼륨 중 하나라도 옮기기가 끝나지 않았거나 Task 목록을 읽지 못하면 그 기록 전체를 미룬다

#### Scenario: 다른 노드에 이름이 같은 로컬 풀이 있다

- **WHEN** 옮기기가 끝나 볼륨 위치가 다른 노드의 `local`로 바뀐다
- **THEN** 이 노드의 같은 이름만으로는 현재 사본으로 보지 않는다. 여기서 만든 옛 사본은 사용 여부 등 나머지 정리 조건에 따라 삭제 대상이 될 수 있다

#### Scenario: 받을 준비와 겹쳤다

- **GIVEN** 대상 노드가 디스크를 만들고 받는 QEMU를 띄우는 중이다
- **WHEN** 정리가 돌 차례가 된다
- **THEN** 받을 준비가 끝날 때까지 아무 사본도 지우지 않는다

#### Scenario: 아직 옮기는 중이다

- **WHEN** VM의 `status.migration.task`가 기록의 Task인 동안 정리가 돈다
- **THEN** 사본과 기록을 그대로 둔다

#### Scenario: 도는 VM의 옛 풀 사본

- **GIVEN** VM이 이 노드에서 돌고 볼륨 기록은 이 노드의 풀 `fast`를 가리키며 기록 파일에는 `local`의 사본이 있다
- **WHEN** 정리가 돈다
- **THEN** 도는 VM이 쓸 수 없는 위치로 보고 QEMU를 보지 않고 `local`의 사본을 지운다

#### Scenario: 복구 보류 중이다

- **GIVEN** 클러스터가 상태 복구 뒤의 보류 중이다
- **WHEN** 정리가 돌 차례가 된다
- **THEN** 남은 QEMU도 사본도 건드리지 않고 다음 차례(기본 30분 뒤)에 다시 본다

### Requirement: 복사 중에 원본 노드가 다시 시작하면 되돌린다

노드는 디스크를 복사하던 중 orbivisord가 다시 시작하면 남은 미러를 치운 뒤 마이그레이션 표시를 지워 VM을 원본에서 계속 돌리고, 대상 노드는 시작할 때와
30분마다의 정리에서 받는 QEMU를 끄고 사본을 지워야 한다(SHALL).

#### Scenario: 복사 중 재시작

- **GIVEN** 미러가 도는 중이다
- **WHEN** 원본 노드의 orbivisord가 다시 시작한다
- **THEN** Task는 `interrupted`로 시작하는 오류로 `failed`이고, VM은 원본에서 `running`이며 원본 파일은 그대로다
- **AND** 대상 노드의 정리가 받는 QEMU를 끄고 사본과 기록을 지운다

#### Scenario: 남은 미러를 치우지 못한다

- **WHEN** 미러 치우기가 세 번 잇달아 실패하거나 QEMU에 붙지 못한다
- **THEN** 경고를 남기고 표시를 지운다(그 전까지는 표시를 남긴 채 다시 한다)

### Requirement: 확정 뒤 원본 노드가 멈추면 두 노드가 나눠 끝낸다

대상 노드는 자기에게 확정된 VM을 넘겨받을 때 볼륨 기록을 먼저 자기 노드로 고친 뒤 마이그레이션 표시를 지우고, 원본 노드는 다시 시작한 뒤 남은 원본
QEMU를 끄고 원본 볼륨을 지워야 한다(SHALL).

#### Scenario: 확정 직후 원본의 실행기가 멈췄다

- **GIVEN** `spec.node`는 대상으로 바뀌었고 원본의 실행기가 마무리 전에 멈췄다
- **WHEN** 대상 노드가 VM을 넘겨받는다
- **THEN** 볼륨 기록의 `status.node`는 대상이고 VM은 대상에서 `running`이며, 원본 파일과 기록은 아직 남아 있다
- **AND** 원본이 다시 시작하면 원본 QEMU와 파일과 기록을 지운다

#### Scenario: 옮겨졌지만 Task는 실패로 남는다

- **WHEN** 위의 원본 노드가 다시 시작한다
- **THEN** VM은 옮겨졌어도 Task는 `interrupted`로 시작하는 오류로 `failed`다

### Requirement: 바뀐 것만 받을 수 없는 복제본은 전체부터 보낸다

실행기는 복제 대상 노드로 옮길 때 복제본이 바뀐 블록만 받을 수 없는 디스크가 있으면 그 까닭으로 마이그레이션을 거절하지 않고 그 디스크를 처음부터 모두
보내야 한다(SHALL).

#### Scenario: 대상의 복제본이 낡았다

- **GIVEN** 대상 노드의 복제본 기록이 `stale`이다
- **WHEN** 그 노드로 옮긴다
- **THEN** 대상이 바뀐 블록만 받기를 거절하고, 원본은 그 디스크를 전체부터 보내 마이그레이션을 끝낸다

#### Scenario: 마지막 복제 뒤 크기가 바뀌었다

- **GIVEN** 복제 항목에 적힌 크기가 지금 볼륨 크기와 다르거나, 그 회차의 변경 기록이 디스크에 없다
- **WHEN** 그 노드로 옮긴다
- **THEN** 그 디스크를 전체부터 보낸다

#### Scenario: 복제 대상이 아닌 노드

- **WHEN** 복제 대상이 아닌 노드로 옮긴다
- **THEN** 복제본을 쓰지 않고 새 볼륨에 미러한다

### Requirement: 따라잡을 대상은 복제본을 계획에 맞춰 준비한다

복제 대상 노드는 자기 복제본으로 오는 마이그레이션을 받을 때 디스크마다 복제본이 없으면 같은 id로 만들고, 풀이나 형식이 계획과 다르면 지우고 새로 만들고, 원본보다
작으면 늘려 `syncing`으로 적으며, 준비에 실패하면 이번에 만든 것만 지워야 한다(SHALL).

#### Scenario: 아직 복제하지 않은 대상

- **GIVEN** `node2`는 복제 대상이지만 복제본이 없다
- **WHEN** VM을 `node2`로 옮긴다
- **THEN** `node2`가 같은 볼륨 id로 복제본을 만들어 `syncing`으로 적고 전체를 받는다

#### Scenario: 복제본이 다른 풀에 있다

- **GIVEN** `node2`의 복제본 기록은 풀 `b1`인데 지금 복제 설정의 `pool`은 `b2`다
- **WHEN** VM을 `node2`로 옮긴다
- **THEN** `b1`의 복제본을 지우고 `b2`에 새로 만들어 전체를 받는다

#### Scenario: 늘려도 크기가 같아지지 않는다

- **GIVEN** 복제본이 원본의 가상 크기보다 작고 대상 풀이 크기를 올려 만든다
- **WHEN** 대상 노드가 복제본을 늘린다
- **THEN** `would change size on pool`이 든 오류로 실패하고 VM은 원본에서 계속 돈다

#### Scenario: 기록에 없는 같은 볼륨이 있다

- **GIVEN** 디스크가 둘이고, 첫째의 복제본은 이번에 만들었고, 둘째와 같은 id의 볼륨이 이 노드의 복제본 기록에 없이 그 풀에 있다
- **WHEN** 대상 노드가 둘째를 준비한다
- **THEN** `is not a replica recorded by this node`가 든 오류로 실패하고, 첫째에 만든 것만 지우고 둘째 자리의 볼륨은 남긴다

### Requirement: 뒤집은 복제 대상의 풀은 하나로 정한다

실행기는 복제본으로 옮겨 복제 방향을 뒤집을 때 일정은 그대로 두고, 옛 노드의 풀을 디스크마다 원본 풀과 복제본 풀의 이름이 모두 같으면 비우고
아니면 첫 디스크의 원본 풀로 적어야 한다(SHALL).

#### Scenario: 풀 이름이 다르다

- **GIVEN** `node1`의 풀 `a`에 있는 디스크를 `node2`의 풀 `b`로 일정 `*/15`에 복제한다
- **WHEN** `node2`로 옮긴다
- **THEN** `spec.replication`은 `node`가 `node1`, `schedule`이 `*/15`, `pool`이 `a`인 항목 하나다

#### Scenario: 원본 풀이 여럿이다

- **GIVEN** 두 디스크가 `node1`의 풀 `a1`과 `a2`에 있고 복제본은 모두 `b`에 있다
- **WHEN** `node2`로 옮긴다
- **THEN** 뒤집은 대상의 `pool`은 첫 디스크의 `a1`이다

#### Scenario: 풀 이름이 모두 같다

- **GIVEN** 디스크와 복제본이 두 노드의 같은 이름 풀 `local`에 있다
- **WHEN** `node2`로 옮긴다
- **THEN** 뒤집은 대상에는 `pool`이 없다

### Requirement: CLI는 풀을 고르고 복사 진행을 보인다

CLI는 `vm migrate`에서 `--pool`과 여러 번 쓸 수 있는 `--disk-pool DISK=POOL`을 준 때만 `pool`과 `pools`로 보내고, 기다리는 동안 디스크 복사의 진행을 stderr에
찍어야 한다(SHALL).

#### Scenario: 복사 진행

- **WHEN** `vm migrate web n2 --pool fast`를 실행하고 2 GiB 디스크가 절반 복사됐다
- **THEN** 본문은 `{"node": "n2", "pool": "fast"}`이고 stderr에 `vm web: copying disks 50% (1.0 GiB of 2.0 GiB)`가 찍힌다
- **AND** 퍼센트 줄은 처음과 5퍼센트 포인트 넘게 바뀔 때만, `vm web: migrating memory`는 한 번만 찍는다

#### Scenario: 복제본이 있는 노드로

- **GIVEN** `n2`가 `web`의 복제 대상이다
- **WHEN** `vm migrate web n2`를 실행한다
- **THEN** 퍼센트 대신 `vm web: copying the changes since the replica`와 `vm web: sent 3.0 MiB of changes since the replica`를 찍는다

#### Scenario: 틀린 디스크 풀

- **WHEN** `--disk-pool data`나 `--disk-pool =fast`를 준다
- **THEN** 요청을 보내지 않고 `expected DISK=POOL`이 든 오류로 끝난다

### Requirement: 웹은 복사할 디스크와 대상 풀을 보이고 옮길 수 없으면 막는다

웹의 마이그레이션 대화상자는 노드를 직접 고르고 복사할 디스크가 있으면 디스크 목록과 `Target pool`을 보이고, 고른 노드에 같은 이름 풀이 없거나 VM
스냅샷이 있는 동안 보내기를 막아야 한다(SHALL).

#### Scenario: 풀을 고른다

- **WHEN** `node-b`를 고르고 `Target pool`에서 `fast`를 고른다
- **THEN** 목록에 `web-root on local, 16 GiB`가 보이고 본문은 `{"node": "n2", "pool": "fast"}`다

#### Scenario: 같은 이름 풀이 없다

- **GIVEN** `node-b`의 풀 `local`이 준비되지 않았다
- **WHEN** `node-b`를 고른다
- **THEN** `node-b has no usable local pool. Choose a target pool.`이 보이고 풀을 고를 때까지 단추가 꺼져 있다

#### Scenario: 스냅샷이 있는 VM

- **GIVEN** 로컬 풀에 디스크가 있는 VM에 VM 스냅샷 `s1`이 있다
- **WHEN** 대화상자를 연다
- **THEN** `VMs with snapshots cannot be migrated with disks on node-local pools. Delete the VM's snapshots first.`가 보이고 단추가 꺼져 있다

#### Scenario: 복제본이 있는 노드

- **WHEN** VM의 복제 대상인 노드를 고른다
- **THEN** `Target pool`을 보이지 않고 `pool` 없이 보낸다

#### Scenario: 디스크마다 다른 풀

- **GIVEN** 복사할 디스크가 둘 이상이고 모든 노드가 `disk-move`를 알린다
- **WHEN** 디스크 하나에 다른 풀을 고른다
- **THEN** 그 디스크만 `pools`에 담아 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드 로컬 풀의 디스크만 복사한다 | `crates/orbivisor-api/src/scheduler.rs::disk_moves` `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/tasks/migrate.rs::plan_disks` | `crates/orbivisor-api/tests/migrate.rs::local_disks_are_copied_to_the_same_named_pool` `crates/orbivisor-api/src/scheduler.rs::disk_moves_copy_only_local_disks_to_the_same_or_given_pool` | 시험 |
| 모든 노드가 storage-migration을 알릴 때만 디스크를 복사한다 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisor-api/tests/migrate.rs::local_disks_are_copied_to_the_same_named_pool` | 시험 |
| pool은 복사하는 모든 디스크의 대상 풀이다 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/scheduler.rs::migration_moves` | `crates/orbivisor-api/tests/migrate.rs::pool_picks_where_local_disks_go` `crates/orbivisor-api/tests/two_nodes.rs::local_disks_go_to_the_given_pool` | 시험 |
| pools는 디스크마다 대상 풀을 정한다 | `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/scheduler.rs::override_pools` `crates/orbivisor-types/src/task.rs::needs_disk_move` | — | 코드 |
| 고른 풀에 할당 권한이 있어야 한다 | `crates/orbivisor-api/src/vms.rs::migrate_vm` `crates/orbivisor-api/src/authz/mod.rs::require_pool` `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool` | `crates/orbivisor-api/tests/permissions.rs::migrate_pools_isos_and_clone_folders_are_checked` | 시험 |
| 대상 노드가 대상 풀을 쓸 수 있어야 한다 | `crates/orbivisor-api/src/scheduler.rs::node_fits_with` `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/migrate.rs::local_disks_are_copied_to_the_same_named_pool` `crates/orbivisor-api/tests/migrate.rs::pool_picks_where_local_disks_go` `crates/orbivisor-api/src/scheduler.rs::node_fits_with_moves_checks_the_target_pool_instead_of_the_volume_node` | 시험 |
| 대상 풀이 담을 수 있으면 형식을 지킨다 | `crates/orbivisor-api/src/scheduler.rs::disk_moves` `crates/orbivisor-types/src/storage.rs::pool_formats` | `crates/orbivisor-api/src/scheduler.rs::disk_moves_copy_only_local_disks_to_the_same_or_given_pool` | 시험 |
| 스냅샷이 있으면 디스크를 복사하지 않는다 | `crates/orbivisor-api/src/vms.rs::check_migration` | `crates/orbivisor-api/tests/migrate.rs::local_disks_of_a_vm_with_snapshots_are_not_moved` `crates/orbivisor-api/tests/migrate.rs::local_disks_with_volume_snapshots_are_not_moved` | 시험 |
| 실행기는 복사 계획을 시작할 때 다시 세워 VM 기록에 남긴다 | `crates/orbivisor-api/src/tasks/migrate.rs::plan_disks` `crates/orbivisor-api/src/tasks/migrate.rs::mark_migrating` | `crates/orbivisor-api/tests/two_nodes.rs::local_disks_are_copied_to_the_other_node` | 시험 |
| 대상에 자리가 모자라면 복사하기 전에 실패한다 | `crates/orbivisor-api/src/tasks/migrate.rs::prepare_copy` | `crates/orbivisor-api/tests/two_nodes.rs::failed_disk_copies_are_deleted_on_the_target` | 시험 |
| 대상은 같은 id와 같은 가상 크기로 새 볼륨을 만든다 | `crates/orbivisor-api/src/incoming.rs::create_recorded` `crates/orbivisor-api/src/incoming.rs::receive` | `crates/orbivisor-api/tests/incoming.rs::refuses_a_changed_size_or_an_existing_volume` `crates/orbivisor-api/tests/incoming.rs::failed_start_deletes_the_copied_disks` | 시험 |
| 대상에 이미 있는 같은 볼륨은 덮지도 지우지도 않는다 | `crates/orbivisor-api/src/incoming.rs::create_recorded` `crates/orbivisor-api/src/migration_disks.rs::decide` | `crates/orbivisor-api/tests/two_nodes.rs::failed_disk_copies_are_deleted_on_the_target` `crates/orbivisor-api/tests/incoming.rs::refuses_a_changed_size_or_an_existing_volume` | 시험 |
| 대상은 지금의 계획과 맞고 옛 사본이 없을 때만 받는다 | `crates/orbivisor-api/src/incoming.rs::incoming` `crates/orbivisor-api/src/incoming.rs::receive` `crates/orbivisor-api/src/incoming.rs::left_copy` | `crates/orbivisor-api/tests/incoming.rs::refuses_disks_that_differ_from_the_migration` `crates/orbivisor-api/tests/incoming.rs::a_migration_rolled_back_while_waiting_for_the_lock_is_refused` `crates/orbivisor-api/tests/incoming.rs::an_earlier_copy_left_in_place_fails_the_receive` | 시험 |
| 게스트가 도는 동안 TLS로 디스크를 미러한다 | `crates/orbivisor-driver/src/qemu.rs::mirror_disks` `crates/orbivisor-driver/src/qemu.rs::start_mirrors` `crates/orbivisor-driver/src/qemu.rs::wait_mirrors_ready` `crates/orbivisor-api/src/tasks/migrate.rs::send` | `crates/orbivisor-driver/src/qemu.rs::mirror_disks_starts_one_mirror_per_disk_and_waits_until_ready` `crates/orbivisor-driver/src/qemu.rs::incoming_exports_disks_on_a_second_port` `crates/orbivisor-api/tests/incoming.rs::creates_exports_and_deletes_the_copied_disks` `crates/orbivisord/tests/migration.rs::migrates_a_vm_with_local_disks` | 시험 |
| 미러는 게스트가 멈춘 스위치오버 직전에 끝낸다 | `crates/orbivisor-driver/src/qemu.rs::complete_mirrors` | `crates/orbivisor-driver/src/qemu.rs::migrate_completes_mirrors_at_pre_switchover` `crates/orbivisor-driver/src/qemu.rs::mirror_error_at_switchover_cancels_the_migration` | 시험 |
| 디스크 복사에는 시간·정체·대역폭 한도가 있다 | `crates/orbivisor-api/src/tasks/migrate.rs::DISK_STALL` `crates/orbivisor-api/src/tasks/migrate.rs::copy_disks` `crates/orbivisor-driver/src/qemu.rs::wait_mirrors_ready` `crates/orbivisord/src/config.rs::default_migration_disk_timeout` | `crates/orbivisor-driver/src/qemu.rs::failed_stalled_or_slow_disk_copy_clears_the_mirrors` `crates/orbivisord/src/config.rs::migration_section_parses_ports_and_timeout` | 시험 |
| 복사의 진행률은 두 단계로 적는다 | `crates/orbivisor-api/src/tasks/migrate.rs::report_copy` `crates/orbivisor-api/src/tasks/migrate.rs::write_progress` | `crates/orbivisor-api/tests/two_nodes.rs::local_disks_are_copied_to_the_other_node` `crates/orbivisor-api/tests/two_nodes.rs::progress_does_not_revive_a_finished_task` `crates/orbivisord/tests/migration.rs::migrates_a_vm_with_local_disks` | 시험 |
| 미러하는 중에 취소하면 원본에서 계속 돈다 | `crates/orbivisor-api/src/tasks/migrate.rs::copy_disks` `crates/orbivisor-api/src/tasks/migrate.rs::roll_back` `crates/orbivisor-api/src/disk_move.rs::cancellable` | — | 코드 |
| 증분 백업의 변경 기록은 형식이 그대로일 때만 함께 옮긴다 | `crates/orbivisor-driver/src/qemu.rs::mirror_disks` `crates/orbivisor-api/src/tasks/migrate.rs::send` | `crates/orbivisor-driver/src/qemu.rs::mirror_disks_starts_one_mirror_per_disk_and_waits_until_ready` `crates/orbivisor-driver/src/qemu.rs::migrate_completes_mirrors_at_pre_switchover` `crates/orbivisor-driver/src/qemu.rs::migrate_sends_the_last_catch_up_pass_at_pre_switchover` | 시험 |
| 확정 뒤에는 볼륨 기록을 옮긴 다음 원본을 지운다 | `crates/orbivisor-api/src/tasks/migrate.rs::finish` `crates/orbivisor-reconciler/src/resolve.rs::apply_disk_moves` `crates/orbivisor-reconciler/src/resolve.rs::move_volume` `crates/orbivisor-api/src/migration_disks.rs::clean_up` | `crates/orbivisor-api/tests/two_nodes.rs::local_disks_are_copied_to_the_other_node` `crates/orbivisor-reconciler/tests/resolve.rs::apply_disk_moves_rewrites_the_volumes_once_committed` `crates/orbivisor-reconciler/tests/resolve.rs::apply_disk_moves_drops_the_base_of_a_linked_clone` `crates/orbivisord/tests/migration.rs::a_linked_clone_migrates_to_a_local_pool_of_another_node` | 시험 |
| 확정 전에 실패하면 원본은 그대로 두고 대상의 사본을 지운다 | `crates/orbivisor-api/src/tasks/migrate.rs::roll_back` `crates/orbivisor-api/src/incoming.rs::abort_receiving` | `crates/orbivisor-api/tests/two_nodes.rs::failed_disk_copies_are_deleted_on_the_target` `crates/orbivisord/tests/migration.rs::migrates_a_vm_with_local_disks` | 시험 |
| 노드는 기록 파일에 적힌 남은 사본만 지운다 | `crates/orbivisor-api/src/migration_disks.rs::decide` `crates/orbivisor-api/src/migration_disks.rs::clean_up` `crates/orbivisor-api/src/migration_disks.rs::still_recorded` `crates/orbivisor-api/src/migration_disks.rs::write` `crates/orbivisor-api/src/incoming.rs::create_recorded` `crates/orbivisor-api/src/tasks/migrate.rs::prepare_copy` `crates/orbivisor-api/src/migration_disks.rs::delete_volumes` `crates/orbivisor-types/src/storage.rs::is_shared` | `crates/orbivisor-api/src/migration_disks.rs::target_copies_are_deleted_unless_the_vm_came_here` `crates/orbivisor-api/src/migration_disks.rs::source_copies_are_deleted_once_the_vm_left` `crates/orbivisor-api/src/migration_disks.rs::target_entries_not_created_here_are_never_deleted` `crates/orbivisor-api/src/migration_disks.rs::records_round_trip_through_the_directory` `crates/orbivisor-api/tests/incoming.rs::disks_not_created_here_are_never_deleted` `crates/orbivisor-api/tests/incoming.rs::sweep_keeps_the_disks_of_shared_pools` | 시험 |
| 위치가 확정되지 않았거나 사본을 쓸 수 있으면 정리를 미룬다 | `crates/orbivisor-api/src/migration_disks.rs::lock` `crates/orbivisor-api/src/migration_disks.rs::decide` `crates/orbivisor-api/src/migration_disks.rs::clean_up` `crates/orbivisor-api/src/tasks/migrate.rs::sweep` `crates/orbivisor-api/src/tasks/migrate.rs::sweep_every` `crates/orbivisor-api/src/migration_disks.rs::being_moved` `crates/orbivisor-cluster/src/cluster.rs::read_index` `crates/orbivisor-types/src/task.rs::is_finished` `crates/orbivisor-api/src/tasks/volume_move.rs::run` `crates/orbivisor-reconciler/src/resolve.rs::move_volume` | `crates/orbivisor-api/tests/incoming.rs::sweep_waits_while_disks_are_being_received` `crates/orbivisor-api/src/migration_disks.rs::unfinished_migrations_are_kept` `crates/orbivisor-api/src/migration_disks.rs::copies_left_in_another_pool_are_deleted_when_the_vm_is_here` `crates/orbivisor-api/tests/incoming.rs::sweep_leaves_a_disk_being_moved_alone` `crates/orbivisor-api/tests/two_nodes.rs::failed_disk_copies_are_deleted_on_the_target` | 시험 |
| 복사 중에 원본 노드가 다시 시작하면 되돌린다 | `crates/orbivisor-reconciler/src/worker.rs::clear_migration` `crates/orbivisor-reconciler/src/worker.rs::CANCEL_ATTEMPTS` `crates/orbivisor-api/src/tasks/migrate.rs::sweep_every` `crates/orbivisor-api/src/tasks/migrate.rs::sweep` | `crates/orbivisor-api/tests/two_nodes.rs::restarting_the_source_while_copying_rolls_the_migration_back` `crates/orbivisor-reconciler/tests/migration.rs::leftover_disk_mirrors_are_cleared_before_the_mark` `crates/orbivisor-reconciler/tests/migration.rs::the_mark_is_cleared_when_mirrors_cannot_be_cleared` `crates/orbivisor-api/tests/incoming.rs::sweep_deletes_copied_disks_left_behind` | 시험 |
| 확정 뒤 원본 노드가 멈추면 두 노드가 나눠 끝낸다 | `crates/orbivisor-reconciler/src/worker.rs::clear_migration` `crates/orbivisor-reconciler/src/resolve.rs::apply_disk_moves` `crates/orbivisor-api/src/tasks/migrate.rs::sweep` | `crates/orbivisor-api/tests/two_nodes.rs::source_stopping_after_the_commit_is_finished_by_both_nodes` `crates/orbivisor-reconciler/tests/migration.rs::taking_over_a_copied_disk_moves_the_volume_record_first` | 시험 |
| 바뀐 것만 받을 수 없는 복제본은 전체부터 보낸다 | `crates/orbivisor-api/src/tasks/migrate.rs::replica_base` `crates/orbivisor-api/src/tasks/migrate.rs::catch_up` `crates/orbivisor-api/src/scheduler.rs::migration_moves` | `crates/orbivisor-api/tests/replication.rs::a_replica_that_cannot_take_the_changes_is_caught_up_in_full` `crates/orbivisor-api/tests/replication.rs::only_replication_targets_are_caught_up` | 시험 |
| 따라잡을 대상은 복제본을 계획에 맞춰 준비한다 | `crates/orbivisor-api/src/replica_receive.rs::prepare_migration` `crates/orbivisor-api/src/replica_receive.rs::prepare_full` `crates/orbivisor-api/src/replica_receive.rs::drop_moved_replicas` `crates/orbivisor-api/src/replica_receive.rs::undo` | — | 코드 |
| 뒤집은 복제 대상의 풀은 하나로 정한다 | `crates/orbivisor-api/src/tasks/migrate.rs::reverse_target` | `crates/orbivisor-api/tests/replication.rs::migrating_to_the_replica_node_sends_only_the_changes_and_turns_the_replication_around` | 시험 |
| CLI는 풀을 고르고 복사 진행을 보인다 | `crates/orbivisorctl/src/cli.rs::vm_migrate` `crates/orbivisorctl/src/cli.rs::migrate_progress` `crates/orbivisorctl/src/cli.rs::catch_up_progress` `crates/orbivisorctl/src/disk_move.rs::parse_disk_pool` | `crates/orbivisorctl/src/cli.rs::vm_migrate_sends_the_pool_and_shows_progress` `crates/orbivisorctl/src/cli.rs::migrate_progress_lines` `crates/orbivisorctl/src/cli.rs::vm_migrate_to_a_replica_shows_the_changes_sent` `crates/orbivisorctl/src/disk_move.rs::disk_pools_parse` | 시험 |
| 웹은 복사할 디스크와 대상 풀을 보이고 옮길 수 없으면 막는다 | `web/src/vms/VmMigrateDialog.tsx` | `web/src/vms/VmMigrateDialog.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 남은 디스크 정리 전 리더 확인의 전체 기한과 재시도 간격을 반영했다. 일시적인 통신 실패 후 실제 복귀 시간은 측정하지 않았다.

- **계보**: 계획 42가 디스크 복사, 대상 풀 `pool`, 기록 파일과 정리를 만들었고, 계획 121이 디스크마다의 풀 `pools`와 복사 중 취소를 더했다. 연결 복제의
  `base` 지우기는 계획 58, 복제본으로 옮기기는 `local-replication`의 계보다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md#라이브-마이그레이션` — "취소는 없다"(세 곳) — 시작 전, 줄, `copying-disks` 단계에서 취소를 받는다.
    앵커 `crates/orbivisor-api/src/disk_move.rs::cancellable`
  - 같은 절 — "디스크마다 다른 풀은 고를 수 없다", "대상 풀은 하나다" — `pools`와 `--disk-pool`로 고른다. 앵커 `crates/orbivisor-api/src/scheduler.rs::override_pools`
  - 같은 절 — "블록 풀이면 raw" — 모든 노드가 공유 LVM의 qcow2를 알면 공유 LVM 풀은 qcow2를 그대로 담는다. 앵커 `crates/orbivisor-types/src/storage.rs::pool_formats`
  - 같은 절 — "꺼진 VM의 디스크 옮기기와 한 노드 안에서 디스크만 다른 풀로 옮기기는 없다" — 같은 노드의 다른 풀로는 켜진 VM과 꺼진 VM의 디스크를 모두 `volume-move`가 옮긴다.
    앵커 `crates/orbivisor-api/src/disk_move.rs::move_volume`
  - `docs/superpowers/specs/2026-11-10-storage-migration-design.md` §1·§3.7·§6 — 디스크마다의 풀과 취소를 넣지 않는다 — 계획 121이 둘 다 넣었다.
    앵커 `crates/orbivisor-api/src/scheduler.rs::override_pools`
  - `docs/superpowers/specs/2026-11-17-templates-linked-clones-design.md` §9 — "공간 검사는 이미 원본의 가상 크기를 본다" — 할당된 크기를 본다(안내서는 맞게 적었다).
    앵커 `crates/orbivisor-api/src/tasks/migrate.rs::prepare_copy`
- **시험 범위** 옮기기 시험은 Task를 다른 노드에 두고 볼륨 위치를 직접 바꿨다. 실제 실행 노드와 저장 위치의 관계는 코드로 확인했다.
- **시험 범위** 리더 확인 실패와 같은 디스크의 후속 받기 거절이 이어지는 경우는 코드로 확인했다.
- **시험이 없는 시나리오**: `pools`의 다섯 시나리오 모두, 고른 풀의 403과 풀을 고르지 않은 때, 미러 중 취소, 복제 대상일 때의 `node-replication` 검사, 실행 전에 풀이 지워짐,
  대상이 풀 상태를 알리지 않음, 암호화 볼륨 만들기, 대역폭 나누기, 진행률을 쓰는 간격, 원본 QEMU가 꺼지지 않음, 원본 노드가 기록을 쓰지 못함, 풀의 기록이 없는 사본, 공유 풀 중 NFS·RBD·공유 LVM과 `status.node`의 저장값 유지,
  팔로워 역할을 고정한 정리와 5초 만료, 여러 볼륨 중 하나의 이동과 Task 목록 읽기 실패, 복구 보류 중의 정리, 따라잡아 옮긴 뒤의 다른 복제와 백업, 따라잡을 대상의 준비 네 시나리오 모두, 원본 풀이 여럿이거나 이름이 모두 같을 때의 뒤집은 풀, 웹의 디스크마다 다른 풀. 모두
  코드로만 확인했다.
- **다루지 않는 것**:
  - 이동의 공통 검사, 대상 노드 고르기, 미리 보기(답의 `disks_copied` 포함), 메모리 전송, 확정과 원본 끄기의 공통 순서, `vm.migrate` — `live-migration`
  - `node`를 빼고 `pool`이나 `pools`를 줄 때 그 풀을 보지 않고 노드를 고르는 것 — `live-migration`(그 스펙의 남은 의문)
  - 이동의 차례와 기다리는 중의 취소 — `migration-admission`
  - 취소 요청을 받는 단계와 권한, 같은 노드 안에서 풀만 바꾸기 — `volume-move`
  - 바뀐 블록만 보내는 따라잡기, 다른 풀을 고르면 거절, 실패 뒤의 `syncing` — `local-replication`
  - 노드 비우기가 풀을 고르지 않는 것 — `node-maintenance`, 다른 클러스터로 옮기기 — `fleet-move`, 그때 받는 노드에 남은 사본의 정리 — `fleet-receive`(같은 `decide`를 쓴다)
  - 끊긴 이동의 표시를 지우고 원본을 이어서 실행하는 것과 주인 없는 받는 QEMU를 끄는 공통 규칙 — `live-migration`(이 스펙은 미러와 사본을 다룬다)
  - 원본 볼륨은 풀의 `wipe_on_delete`와 관계없이 덮어 지우지 않는다. `docs/guide/storage.md`가 남은 일로 적은 한계다.
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 복제본으로 옮기는 중의 취소는 받아들이지만 듣지 않는다. 지금 동작 — 단계가 `copying-disks`라 202인데, 따라잡기는 취소 감시를 시작하기 전에 갈라져 끝까지 간다. 의심하는
    까닭 — 설계 `2026-12-17-disk-move-shared-disk-design.md` §5.4는 따라잡기도 한 패스가 끝난 뒤 취소를 본다고 적었다. 앵커 — `crates/orbivisor-api/src/disk_move.rs::cancellable`,
    `crates/orbivisor-api/src/tasks/migrate.rs::catch_up`, `crates/orbivisor-driver/src/qemu.rs::catch_up_passes`.
  - 결함 의심: 미러가 막 끝난 때 붙은 취소도 202를 받고 듣지 않는다. 지금 동작 — 미러가 성공으로 끝났으면 취소 요청을 보지 않고 메모리를 보낸다. 의심하는 까닭 — 취소 API의 설명은 Task가
    `task_cancelled`로 끝난다고 한다. 시작하는 순간의 같은 꼴은 `Q-490`이다. 앵커 — `crates/orbivisor-api/src/tasks/migrate.rs::copy_disks`.
  - 결함 의심: `pools`를 준 미리 보기가 진짜 요청과 다르게 답한다. 지금 동작 — `disk-move`는 Task를 만들 때만 보므로, 모르는 노드가 있어도 `dry_run`은 200이고 진짜 요청은 409
    `cluster_upgrading`이다. 의심하는 까닭 — 미리 보기는 요청과 같은 검사를 돌린다. 앵커 — `crates/orbivisor-api/src/vms.rs::check_migration`,
    `crates/orbivisor-types/src/task.rs::needs_disk_move`.
  - 결함 의심: 연결 복제 디스크의 공간을 모자라게 셈한다. 지금 동작 — 복사는 기반까지 읽어 독립 볼륨으로 쓰는데, 디렉터리 풀의 qcow2는 덮개의 할당된 크기만 더한다. 검사를 지난 뒤 대상 풀이
    찰 수 있다(확정 전이라 원본은 남는다). 의심하는 까닭 — `volume-move`는 같은 경우를 볼륨 크기로 셈하고 연결 복제 설계 §9는 가상 크기를 본다고 적었다. 앵커 —
    `crates/orbivisor-api/src/tasks/migrate.rs::prepare_copy`, `crates/orbivisor-api/src/disk_move.rs::plan_move`.
  - 결함 의심: 디스크를 복사하는 동안 대상 풀의 기록을 지울 수 있다. 지금 동작 — 풀 지우기는 볼륨 기록의 풀만 보는데 복사 중인 볼륨은 아직 원본 풀을 가리킨다. 확정되면 볼륨이 없는 풀을 가리키고,
    되돌리면 풀을 찾지 못해 사본이 남는다. 의심하는 까닭 — 볼륨이 남은 풀은 지우지 않는다는 규칙이 깨진다. 가까운 것은 `Q-96`이다. 앵커 —
    `crates/orbivisor-api/src/resources.rs::delete_pool`, `crates/orbivisor-api/src/migration_disks.rs::delete_volumes`.
  - 결함 의심: 준비되지 않은 복제본이 이미 쓰는 공간을 다시 더한다. 지금 동작 — 복제 항목이 `ready`가 아니면 디스크 전체의 할당된 크기를 필요한 공간에 더해, 자리가 빠듯하면 `pool_full`로
    실패할 수 있다. 의심하는 까닭 — 복제 회차의 같은 셈은 이미 있는 복제본을 상태와 관계없이 뺀다. 앵커 — `crates/orbivisor-api/src/tasks/migrate.rs::prepare_copy`,
    `crates/orbivisor-api/src/replica_receive.rs::check_space`.
  - 확정 뒤 볼륨 기록의 할당된 크기는 다음 재기까지 원본의 값이다. 앵커 — `crates/orbivisor-reconciler/src/resolve.rs::move_volume`.
  - 이미 대장에 있는 것: 입장 제어의 몫이 디스크 복사에 걸리지 않는다(`Q-492` — `bandwidth_mib`이 0이면 상한이 없다). 만든 뒤 `created`를 쓰기 전에 죽으면 파일이 남는다(`Q-180`과 같은
    뿌리 — 여기서는 다음 마이그레이션이 이미 있는 볼륨이라며 실패한다).
