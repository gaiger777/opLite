# local-replication

> 기준 main `dd3d6195` (2026-12-28) · 도메인 placement · 계보 계획 55, 59, 103, 177 · 안내서 `docs/guide/ha.md#로컬-디스크-복제와-ha`

## Purpose

로컬 디스크 복제는 실행 중인 VM의 노드 로컬 풀 디스크를 같은 클러스터의 다른 노드로 주기마다 베껴 두는 기능이다. 공유 스토리지가 없어도 노드가 죽으면
HA가 가장 새로운 복제본으로 VM을 켜고, 복제본이 있는 노드로 마이그레이션할 때는 바뀐 블록만 보낸다. 복제는 비동기라 복제본으로 켜면 그 복제본의 시점
뒤에 쓴 데이터는 잃으며, 시스템은 그 시점을 상태와 오류 문구로 알린다.

## Requirements

### Requirement: 복제 대상은 다른 노드의 노드 로컬 풀 셋까지다

API는 `spec.replication`의 대상이 셋을 넘거나 겹치거나, 주기가 `*/N`(N은 1~1440분)이 아니거나, 노드·풀·디스크가 복제에 맞지 않으면 400으로 거절해야 한다(SHALL).

#### Scenario: 대상 노드와 풀을 골라 켠다

- **GIVEN** 노드 로컬 풀 `a`에 디스크 `root`를 둔 VM `web`이 있고, `node2`는 로컬 풀 `b`를 쓸 수 있다
- **WHEN** `replication: [{ node: node2, schedule: "*/5", pool: "b" }]`로 VM을 만든다
- **THEN** 201이고 대상이 그대로 저장된다
- **AND** `schedule`을 빼면 `*/15`이고, `pool`을 빼면 디스크마다 원본과 같은 이름의 풀이다
- **AND** 대상 풀이 원본의 형식을 담지 못하면(raw만 담는 블록 풀의 qcow2 디스크) 복제본은 그 풀의 첫 형식인 raw다

#### Scenario: 대상으로 쓸 수 없는 노드

- **WHEN** 대상으로 없는 노드, 위트니스 `w`, VM 자신의 노드를 하나씩 준다
- **THEN** 저마다 400 `replication target node … not found`, `node "w" is a witness and cannot hold replicas`, `replication target cannot be the VM's own node`다
- **AND** 켜진 채 만들어 스케줄러가 고른 노드가 대상과 같아도 마지막 문구로 거절한다

#### Scenario: 대상 풀을 쓸 수 없다

- **WHEN** 대상 풀이 `node2`가 쓸 수 없는 `a`이거나 공유 풀 `shared`다
- **THEN** 400 `node "node2" cannot use storage pool "a" for the replica of disk "root"` 또는 `replica pool "shared" is shared; replication needs a node-local pool`이다

#### Scenario: 복제할 디스크가 없다

- **GIVEN** 디스크가 공유 풀에만 있거나 하나도 없는 VM `web`
- **WHEN** 복제 대상을 준다
- **THEN** 400 `VM "web" has no disks on node-local pools; replication applies only to them`이다

#### Scenario: 연결 복제 디스크

- **GIVEN** 디스크 `clone`이 `base`의 연결 복제인 VM
- **WHEN** 복제 대상을 준다
- **THEN** 400 `volume "clone" is a linked clone of "base"; flatten it before enabling replication`이다

### Requirement: 모든 노드가 복제를 알 때만 켠다

API는 기능 `node-replication`을 알리지 않은 노드가 하나라도 있으면 복제 대상이 있는 VM을 만들거나 고치는 요청과 지금 복제를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 판 노드가 섞여 있다

- **GIVEN** 두 노드 가운데 하나가 `node-replication`을 알리지 않는다
- **WHEN** 복제 대상이 있는 VM을 만든다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 복제가 없는 VM은 201이고, 주기 `*/0`처럼 값이 틀린 요청은 기능보다 먼저 400이다

#### Scenario: 켠 뒤 옛 판 노드가 합류했다

- **GIVEN** 이미 복제하던 VM이 있고 `node-replication`을 알리지 않는 노드가 하나 생겼다
- **WHEN** 리더가 주기를 확인한다
- **THEN** 복제 Task를 만들지 않는다

#### Scenario: 옛 판 노드가 있는데 지금 복제한다

- **GIVEN** 이미 복제하던 `web`이 있고 `node-replication`을 알리지 않는 노드가 하나 있다
- **WHEN** `web`의 지금 복제를 요청한다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 이미 만든 Task가 시작해도 받는 노드가 `some nodes do not support node replication yet`을 담아 받을 준비를 거절한다

### Requirement: 새 대상의 풀에는 자리를 잡을 권한이 있어야 한다

API는 새로 더하거나 바꾼 복제 대상의 풀마다 `storage.allocate` 권한(공용 풀이면 공간 구성원이어도 된다)을 확인하고, 요청한 사용자가 볼 수 없는 풀이면 없는 풀과 같은 404로 답해야 한다(SHALL).

#### Scenario: 볼 수 없는 풀을 대상으로 준다

- **GIVEN** `alice`는 폴더 `a`의 VM `a1`과 풀 `pool-a`에만 권한이 있다
- **WHEN** `a1`의 복제 대상 풀로 `pool-b`를 준다
- **THEN** 404 `storage pool "pool-b" not found`다
- **AND** `pool-a`를 주면 권한은 지나가고 복제 대상 검사가 답한다

### Requirement: 저장된 대상은 다른 고치기를 막지 않는다

API는 이미 저장된 것과 노드·풀이 같은 복제 대상에는 노드와 풀 검사를 다시 하지 않아야 한다(SHALL).

#### Scenario: 대상 노드가 사라진 VM을 고친다

- **GIVEN** `web`의 대상 `node2`가 저장소에서 사라졌다
- **WHEN** 대상은 그대로 두고 `memory_mib`만 1024로 고친다
- **THEN** 200이다
- **AND** 같은 대상의 풀을 `a`로 바꾸면 400 `replication target node … not found`다

#### Scenario: 저장된 대상을 둔 채 VM 쪽을 바꾼다

- **GIVEN** `web`의 대상 `node2`는 그대로 둔다
- **WHEN** 연결 복제 디스크를 붙이거나 예약 스냅샷을 더한다
- **THEN** 앞은 400 `… is a linked clone of …`, 뒤는 409 `replication_unsupported`다. VM의 디스크와 스냅샷은 고칠 때마다 본다

### Requirement: 스냅샷이 있는 VM은 복제하지 않는다

API는 스냅샷이나 예약 스냅샷이 있는 VM에 복제 대상을 두는 요청을 409 `replication_unsupported`로 거절해야 한다(SHALL).

#### Scenario: 스냅샷이 있는 VM에 복제를 켠다

- **GIVEN** VM `web`에 스냅샷이 하나 있거나 `spec`에 예약 스냅샷이 있다
- **WHEN** 복제 대상을 더한다
- **THEN** 409 `replication_unsupported`이고 문구는 `VM "web" has snapshots (or a snapshot schedule); replicas do not keep snapshots, delete them first`다

### Requirement: 지금 복제는 실행 중인 VM의 한 대상으로 회차를 시작한다

API는 `POST /vms/{key}/replicate`를 `vm.migrate` 권한으로 받아, 실행 중인 VM의 복제 대상 하나로 보내는 Task `vm-replicate`를 만들고 202로 그 Task를 돌려줘야 한다(SHALL).

#### Scenario: 대상이 하나면 노드를 빼도 된다

- **GIVEN** 실행 중인 `web`의 복제 대상이 `node2` 하나다
- **WHEN** 본문 `{}`로 지금 복제를 요청한다
- **THEN** 202이고 `node2`로 보내는 Task `vm-replicate`가 VM이 도는 노드에 생긴다
- **AND** 대상이 여럿이면 400 `VM "web" has several replication targets; choose one with node`, 하나도 없으면 400 `VM "web" has no replication targets`다

#### Scenario: 대상이 아닌 노드

- **WHEN** 복제 대상이 아닌 `node1`을 준다
- **THEN** 400 `node "node1" is not a replication target of VM "web"`다

#### Scenario: 꺼진 VM

- **GIVEN** `web`이 꺼져 있다
- **WHEN** 지금 복제를 요청한다
- **THEN** 409 `vm_not_running` `VM "web" is not running`이다

#### Scenario: 같은 대상의 회차가 끝나지 않았다

- **GIVEN** `node2`로 보내는 `vm-replicate` Task가 끝나지 않았다
- **WHEN** `node2`로 지금 복제를 다시 요청한다
- **THEN** 409 `vm_busy`이고 문구에 그 Task의 id가 있다

#### Scenario: 템플릿

- **WHEN** 템플릿에 지금 복제를 요청한다
- **THEN** 409 `vm_is_template`이다

#### Scenario: 옮기는 중이거나 라이브 복원 중이다

- **WHEN** 마이그레이션 중이거나 다른 클러스터와 주고받는 VM, 라이브 복원 중인 VM에 하나씩 지금 복제를 요청한다
- **THEN** 앞의 둘은 409 `vm_busy`, 라이브 복원 중이면 409 `vm_restoring`이다

#### Scenario: 대상 노드가 오프라인이다

- **GIVEN** 대상 `node2`가 오프라인이다
- **WHEN** 지금 복제를 요청한다
- **THEN** 202로 Task를 주고, 그 Task가 `node "node2" is offline`으로 실패해 같은 까닭이 그 대상의 `error`에 남는다
- **AND** 줄에서 기다리는 사이 `node2`를 대상에서 뺐으면 `node "node2" is no longer a replication target`으로 실패한다

#### Scenario: 같은 VM의 다른 일과 차례로 돈다

- **GIVEN** `web`의 회차가 도는 중이다
- **WHEN** `web`의 핫플러그 Task가 생긴다
- **THEN** 회차가 끝날 때까지 `pending`으로 기다린다

### Requirement: 리더가 대상마다 주기에 맞춰 회차를 만든다

리더는 60초(`[replication] tick_secs`)마다 확인해, 마지막 시도와 마지막 복제 시점 가운데 늦은 때부터 주기 N분이 지난 대상에 `vm-replicate` Task를 만들어야 한다(SHALL).

#### Scenario: 주기가 되었다

- **GIVEN** 실행 중인 `web`의 대상 `node2`가 `*/15`이고 마지막 시도와 시점이 15분보다 앞이다
- **WHEN** 리더가 확인한다
- **THEN** `node2`로 보내는 Task를 만들고 그 대상의 `last_try`를 지금으로 적는다
- **AND** 실패한 회차도 시도로 세어, 다음 회차는 그때부터 15분 뒤다

#### Scenario: 처음 켠 대상

- **GIVEN** 시도한 적이 없는 대상이 있다
- **WHEN** 리더가 확인한다
- **THEN** 주기를 기다리지 않고 바로 만든다

#### Scenario: 리더가 아닌 노드

- **WHEN** 리더가 아닌 노드에서 확인 시각이 된다
- **THEN** Task를 만들지 않는다

### Requirement: 복제할 수 없는 동안은 회차를 만들지 않는다

리더는 VM이 실행 중이 아니거나 이동·라이브 복원 중이거나, 원본 노드가 오프라인·유지보수 중이거나, 같은 VM의 백업·마이그레이션·핫플러그·이중화 보호(`vm-ft-protect`)·복제 Task가
끝나지 않았으면 새 정기 복제 회차를 만들지 않아야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** 주기가 지난 `web`이 꺼져 있다
- **WHEN** 리더가 확인한다
- **THEN** Task를 만들지 않고, 복제본은 끄기 전 마지막 회차의 시점 그대로다

#### Scenario: 대상 노드가 오프라인이다

- **GIVEN** 실행 중인 VM의 대상 `b`가 오프라인이다
- **WHEN** 리더가 확인한다
- **THEN** 주기가 아직 남았어도 Task 없이 그 대상의 `error`에 `node "b" is offline`을 적는다

#### Scenario: 대상 노드가 유지보수 중이다

- **GIVEN** 대상 `b`가 유지보수 중이지만 온라인이고, 원본 노드는 유지보수 중이 아니다
- **WHEN** 주기가 되었다
- **THEN** `b`로 보내는 Task를 만든다

#### Scenario: 클러스터 복원 뒤 복구를 보류하고 있다

- **GIVEN** 클러스터 상태를 복원해 복구 보류가 걸려 있다
- **WHEN** 주기가 되었다
- **THEN** 보류가 풀릴 때까지 어떤 VM의 회차도 만들지 않는다

#### Scenario: 줄에서 기다리는 동안 VM이 옮겨졌다

- **GIVEN** `vm-replicate` Task가 기다리는 사이 `web`이 다른 노드로 옮겨졌다
- **WHEN** 그 Task가 시작한다
- **THEN** 아무것도 보내지 않고 경고 `replication run skipped: the VM is not running on this node`를 달아 성공으로 끝난다

#### Scenario: 주기가 지났지만 같은 VM의 이중화 보호 Task가 남아 있다

- **GIVEN** 리더가 읽은 목록에서 VM `web`의 온라인 대상 `b`에 대한 복제 주기가 지났고 `web`의 `vm-ft-protect` Task가 끝나지 않았다
- **WHEN** 리더가 이번에 복제할 대상을 고른다
- **THEN** `web`에서 `b`로 보내는 `vm-replicate` Task를 만들지 않는다

### Requirement: 리더는 원본 노드에서 도는 회차가 정한 수보다 적을 때만 새로 만든다

리더는 원본 노드마다 도는(`running`) 복제 Task와 이번 확인에서 만든 Task의 합이 자기 설정의 `[replication] max_concurrent`(기본 2)보다 적은 동안만, 가장 오래 시도하지 않은 대상부터 새 Task를 만들어야 한다(SHALL).

#### Scenario: 한 노드에 주기가 된 VM이 셋이다

- **GIVEN** `max_concurrent`가 2이고 같은 노드의 VM 셋이 모두 주기가 되었다
- **WHEN** 리더가 한 번 확인한다
- **THEN** 두 VM의 Task만 만들고, 남은 하나는 도는 Task가 끝난 뒤의 확인에서 만든다

#### Scenario: 이미 둘이 도는 노드에서 지금 복제한다

- **GIVEN** `max_concurrent`가 2이고 그 노드에서 회차 둘이 돈다
- **WHEN** 같은 노드의 다른 VM에 지금 복제를 요청한다
- **THEN** 202이고 셋째 회차가 함께 돈다. 이 수는 리더가 주기 회차를 만들 때만 본다
- **AND** VM 줄에서 기다리는 복제 Task는 세지 않는다

### Requirement: 첫 회차는 전체를, 다음부터는 바뀐 블록만 보낸다

노드는 디스크마다 대상의 복제본이 `ready`이고 크기가 같으며 앞 회차의 비트맵이 온전할 때만 바뀐 블록을 보내고, 아니면 그 디스크만 전체를 보내야 한다(SHALL).

#### Scenario: 두 번째 회차

- **GIVEN** 첫 회차가 디스크 전체를 보내고 끝났다
- **WHEN** 다음 회차가 돈다
- **THEN** 앞 회차 뒤 바뀐 블록만 보내고, `last_full`은 거짓, `last_bytes`는 보낸 양이다
- **AND** 끝나면 앞 회차의 비트맵을 지우고 이번 회차의 비트맵만 남긴다

#### Scenario: 비트맵이 없는 디스크

- **GIVEN** 두 디스크 가운데 하나의 비트맵이 없다. 껐다 켠 raw 디스크나 새로 꽂은 디스크가 그렇다
- **WHEN** 회차가 돈다
- **THEN** 그 디스크만 전체를 보내고 다른 디스크는 바뀐 블록만 보낸다

#### Scenario: 껐다 켠 qcow2 디스크

- **GIVEN** 회차가 끝난 뒤 qcow2 디스크의 VM을 껐다 켰다
- **WHEN** 다음 회차가 돈다
- **THEN** 비트맵이 이미지에 남아 있어 바뀐 블록만 보내고 `last_full`은 거짓이다

#### Scenario: 증분 백업과 함께 쓴다

- **GIVEN** 증분 백업과 복제를 함께 하는 VM
- **WHEN** 복제 회차가 끝나거나 백업이 끝난다
- **THEN** 서로의 비트맵을 지우지 않는다

### Requirement: 받는 쪽에 기준이 없으면 전체로 다시 보낸다

받는 노드는 자기 기록의 복제본이 `ready`가 아니거나 풀·형식·크기가 다르거나 기준 시점보다 오래되었으면 그 디스크의 증분을 거절하고, 보내는 노드는 그 디스크를 전체로 바꿔 한 번 더 보내야 한다(SHALL).

#### Scenario: 대상 노드의 기록에 기준 회차가 없다

- **GIVEN** `status.replication`은 `ready`인데 `node2`의 복제본 기록에 그 회차의 시점이 없다
- **WHEN** 증분 회차가 돈다
- **THEN** 받는 쪽은 아무것도 바꾸지 않고 거절하고, 보내는 쪽은 그 디스크 전체를 보내 회차를 끝낸다

#### Scenario: 받는 쪽 복제본이 더 새롭다

- **GIVEN** 앞 회차가 받는 쪽에서는 끝났지만 원본은 그 결과를 듣지 못했다
- **WHEN** 원본이 더 옛 기준으로 증분을 보낸다
- **THEN** 받는 쪽은 받아들인다. 옛 기준의 바뀐 블록이 새 기준의 것을 모두 담기 때문이다

#### Scenario: 복제본 파일이 사라진 뒤의 전체 회차

- **GIVEN** `node2`의 기록에는 이 노드가 만든 복제본으로 적혀 있지만 그 파일이 없다
- **WHEN** 그 디스크를 전체로 받는다
- **THEN** 같은 id로 복제본을 다시 만들어 받고, 끝나면 `ready`다

### Requirement: 한 회차의 디스크는 한 시점이고 게스트 쓰기를 실패시키지 않는다

드라이버는 VM의 복제할 디스크를 게스트를 잠깐 멈춘 한 순간의 내용으로 함께 보내고, 받는 쪽이 끊기거나 느려도 게스트 쓰기는 성공시키고 그 회차만 실패시켜야 한다(SHALL).

#### Scenario: 디스크가 둘인 VM

- **WHEN** 로컬 디스크가 둘인 VM의 회차가 시작된다
- **THEN** 게스트를 멈춘 동안 두 디스크의 시점을 함께 잡고, 게스트를 이어서 실행한 뒤 그 시점의 내용을 보낸다
- **AND** 공유 풀 디스크는 보내지 않는다

#### Scenario: 보내는 도중 받는 QEMU가 죽는다

- **GIVEN** 증분 회차를 보내는 중이다
- **WHEN** 받는 노드의 QEMU가 죽는다
- **THEN** 회차는 실패하고 게스트 쓰기는 성공한다
- **AND** 앞 회차의 비트맵이 남아 다음 회차가 다시 바뀐 블록만 보낸다

#### Scenario: 게스트 에이전트로 얼리는 VM

- **GIVEN** `guest_agent.freeze_fs`가 켜진 VM
- **WHEN** 회차가 시점을 잡는다
- **THEN** 그 순간만 게스트 파일 시스템을 얼렸다 푼다
- **AND** 얼리지 못하면 얼리지 않은 채 보내고 Task에 경고를 남긴다

#### Scenario: 원본 노드의 임시 공간이 모자란다

- **GIVEN** 게스트가 덮어쓰는 옛 블록을 둘 디렉터리의 남은 공간이 디스크 크기 합의 10%보다 적다
- **WHEN** 회차가 시작된다
- **THEN** 보내지 않고 `not enough space in … for the fleecing images`로 실패한다
- **AND** 보내는 동안 남은 공간이 1 GiB와 파일 시스템의 5% 가운데 큰 쪽보다 줄어도 멈추고 실패한다

### Requirement: 회차는 시간 제한 없이 돌고 10분 동안 멈추면 실패한다

노드는 복제 Task에 전체 시간 제한을 두지 않되, 보낸 양이 10분 동안 늘지 않으면 그 회차를 취소하고 실패시켜야 한다(SHALL).

#### Scenario: 전송이 멈췄다

- **GIVEN** 회차가 보내는 중인데 진행한 바이트가 늘지 않는다
- **WHEN** 10분이 지난다
- **THEN** 전송을 취소하고 회차는 실패하며, 이번 회차의 비트맵만 지운다

#### Scenario: 대역폭 상한

- **GIVEN** `[replication] bandwidth_mib`가 100이고 디스크가 둘이다
- **WHEN** 회차가 돈다
- **THEN** 디스크마다 50 MiB/s까지 보낸다
- **AND** 기본값 0이면 상한이 없다

### Requirement: 받는 노드는 TLS로만 복제본을 받는다

받는 노드는 회차마다 VM을 켜지 않는 QEMU를 하나 띄워 그 VM의 복제본 디스크들을 `[migration] ports`의 빈 포트에서 노드 인증서의 TLS로만 열어야 한다(SHALL).

#### Scenario: 회차를 받을 준비

- **WHEN** 원본이 회차를 시작한다고 알린다
- **THEN** 받는 노드는 디스크마다 쓰기 가능한 내보내기를 열고 주소와 포트를 돌려준다
- **AND** 빈 포트가 없으면 거절하고, 새로 만든 복제본이 있으면 도로 지운다

#### Scenario: 회차가 끝났다

- **WHEN** 회차가 끝나거나 실패하거나 다음 회차가 시작된다
- **THEN** 그 회차의 받는 QEMU를 끈다

### Requirement: 암호화 볼륨의 복제본은 원본과 같은 키로 암호화한다

받는 노드는 원본 볼륨이 암호화되어 있으면 볼륨 기록의 감싼 데이터 키(DEK)를 자기 노드의 KEK로 풀어 복제본과 증분 겹층을 그 키로 암호화해 만들고 열어야 한다(SHALL).

#### Scenario: 암호화 디스크의 회차

- **GIVEN** `web`의 디스크 `root`가 암호화 볼륨이고 `node2`에 그 KEK가 있다
- **WHEN** 첫 회차와 다음 증분 회차를 받는다
- **THEN** 복제본과 겹층은 모두 `root`와 같은 DEK의 LUKS로 암호화되어 있다

#### Scenario: 받는 노드에 KEK가 없다

- **GIVEN** `node2`가 그 KEK를 아직 받지 못했다
- **WHEN** 첫 회차를 받으려 한다
- **THEN** 평문 복제본을 만들지 않고 `the key encryption key … is not on this node yet`을 담아 거절하며 회차는 실패한다

### Requirement: 바뀐 블록은 따로 받아 끝난 뒤에 합친다

받는 노드는 증분을 복제본에 바로 쓰지 않고 겹층 파일에 받아 회차가 끝난 뒤에만 합쳐서, 실패한 증분 회차가 앞 복제본을 바꾸지 않게 해야 한다(SHALL).

#### Scenario: 증분 회차가 도중에 실패한다

- **GIVEN** `node2`에 10:00 시점의 `ready` 복제본이 있다
- **WHEN** 10:15 회차가 도중에 실패한다
- **THEN** 겹층을 버리고 복제본은 10:00 시점 그대로이며 상태도 `ready`다

#### Scenario: 다 받은 뒤 합치기 전에 노드가 재시작했다

- **GIVEN** 끝난 회차의 겹층이 아직 합쳐지지 않았다
- **WHEN** 다음 회차를 받거나, 청소가 돌거나, 그 복제본으로 VM을 켠다
- **THEN** 먼저 겹층을 합친다

### Requirement: 끝났는지 모르는 회차는 비트맵을 둘 다 남긴다

보내는 노드는 받는 쪽이 회차를 받아들였는지 답을 듣지 못하면 앞 회차와 이번 회차의 비트맵을 모두 남기고 회차를 실패시켜야 한다(SHALL).

#### Scenario: 마지막 응답이 사라졌다

- **GIVEN** 증분 회차에서 디스크를 다 보냈다
- **WHEN** 끝내기 요청의 답이 오지 않는다
- **THEN** Task는 `cannot tell whether node "node2" kept the replica`를 담아 실패하고, 다음 회차는 앞 기준으로 바뀐 블록만 보낸다
- **AND** 받는 쪽이 분명히 거절했으면 이번 회차의 비트맵을 지운다

#### Scenario: 전체로 보낸 회차의 마지막 응답이 사라졌다

- **GIVEN** 디스크 하나라도 전체로 보낸 회차라 상태가 `ready`가 아니다
- **WHEN** 끝내기 요청의 답이 오지 않는다
- **THEN** 두 비트맵은 남지만 다음 회차는 모든 디스크를 전체로 보낸다

### Requirement: 받는 노드는 공간이 모자라면 회차를 거절한다

받는 노드는 새 복제본이면 원본의 할당 크기 합이 대상 풀의 남은 공간을 넘을 때, 증분이면 바뀐 양이 대상 풀에, 바뀐 양과 1 GiB의 합이 겹층을 둘 파일 시스템에 들어가지 않을 때 거절해야 한다(SHALL).

#### Scenario: 새 복제본이 들어갈 자리가 없다

- **GIVEN** 원본이 4096바이트를 쓰고 있고 대상 풀 `b`에는 1000바이트가 남았다
- **WHEN** 첫 회차를 받으려 한다
- **THEN** `not enough space in storage pool "b"`와 `need 4096, available 1000`을 담아 거절하고 아무것도 만들지 않는다

#### Scenario: 원본 디스크가 커졌다

- **GIVEN** 복제본보다 원본 디스크를 늘렸다
- **WHEN** 다음 회차가 돈다
- **THEN** 복제본을 새 크기로 늘리고 그 디스크 전체를 받는다

### Requirement: 노드는 자기 기록에 있는 옛 사본만 덮어쓰고 지운다

받는 노드는 자기 기록 파일에 있고 이 노드의 원본도 다른 VM의 디스크도 아닌 볼륨만 덮어쓰거나 지우고, 기록에 없는 같은 id의 볼륨이 풀에 있으면 회차를 거절해야 한다(SHALL).

#### Scenario: 로컬로 알려진 풀이 사실은 같은 저장소다

- **GIVEN** 대상 풀에 원본과 같은 id의 볼륨이 이미 있고 이 노드의 기록에는 없다
- **WHEN** 첫 회차를 받으려 한다
- **THEN** `is not a replica recorded by this node; is the pool really node-local?`을 담아 거절하고 그 볼륨을 건드리지 않는다

#### Scenario: 필요 없어진 복제본

- **GIVEN** VM을 지웠거나, 대상에서 이 노드를 뺐거나, 디스크를 뗐다
- **WHEN** 노드가 시작할 때와 10분마다 도는 청소가 돈다
- **THEN** 그 복제본과 받다 만 겹층, 끝난 회차의 받는 QEMU를 치운다
- **AND** 그 볼륨이 지금 이 노드에 있는 원본이거나 다른 VM의 디스크이면 지우지 않고 기록에서만 뺀다

#### Scenario: 대상 풀을 바꿨다

- **GIVEN** `node2`의 풀 `b`에 복제본이 있는데 대상의 풀을 `c`로 바꿨다
- **WHEN** 다음 회차를 받을 준비를 한다
- **THEN** `b`의 복제본을 지우고 `c`에 새로 만들어 전체를 받는다

### Requirement: 대상마다 복제본의 시점과 마지막 실패를 알린다

노드는 회차가 끝나면 `status.replication`의 그 대상에 상태, 복제본의 시점 `synced_at`, 담은 디스크, 보낸 양·걸린 시간·전체 여부를 적고, 실패하면 앞 시점을 둔 채 `error`에 까닭을 적어야 한다(SHALL).

#### Scenario: 회차가 성공했다

- **WHEN** 10:15에 보내기 시작한 회차가 10:17에 끝난다
- **THEN** 상태는 `ready`, `synced_at`은 보내기 직전인 10:15이고 앞 `error`는 지워진다

#### Scenario: 증분 회차가 실패했다

- **GIVEN** `synced_at`이 10:00인 `ready` 복제본
- **WHEN** 다음 회차가 실패한다
- **THEN** 상태와 `synced_at`은 그대로이고 `error`에 까닭이 남는다

#### Scenario: 원본 노드의 orbivisord가 도중에 재시작했다

- **GIVEN** 회차를 보내는 중이다
- **WHEN** 원본 노드의 `orbivisord`가 재시작한다
- **THEN** 그 회차를 이어서 하지 않고 Task를 실패로 적어 까닭을 그 대상의 `error`에 남긴다
- **AND** 원본 QEMU에 남은 보내기 작업과 임시 이미지를 치우고, 받는 쪽에 회차를 버리게 한다

#### Scenario: 대상에서 뺀 노드

- **WHEN** `spec.replication`에서 뺀 대상이나 없어진 노드의 항목이 상태에 남아 있다
- **THEN** 리더가 확인할 때 그 항목을 지운다
- **AND** 복제본으로 켜는 중이라는 표시(`promote`)가 있는 항목은 남긴다

### Requirement: 모든 로컬 디스크를 온전히 담은 복제본만 쓴다

스케줄러는 상태가 `ready`이고 끝난 회차가 있으며 VM의 지금 로컬 디스크를 모두 같은 크기로 담은 복제본만 복구와, 노드를 저절로 고르는 옮기기에 쓸 수 있는 것으로 봐야 한다(SHALL).

#### Scenario: 디스크를 더하거나 늘렸다

- **GIVEN** `ready` 복제본이 `root`만 담고 있다
- **WHEN** 로컬 풀 디스크 `data`를 더하거나 `root`를 늘린다
- **THEN** 다음 회차가 끝날 때까지 그 복제본을 쓰지 않는다

#### Scenario: 전체를 다시 받는 중이다

- **GIVEN** `ready` 복제본 위에 디스크 하나를 전체로 다시 보내는 회차가 시작되었다
- **WHEN** 그 사이 원본 노드가 죽는다
- **THEN** 상태가 `syncing`이므로 그 복제본으로 켜지 않는다

### Requirement: HA는 가장 새로운 복제본이 있는 노드를 고른다

리더는 노드 로컬 풀 디스크가 있는 HA VM을 복구하거나 HA 상태 검사·불안정 표시 때문에 라이브로 옮길 때 쓸 수 있는 복제본이 있는 노드만 후보로 두고, 강제 배치 규칙을 지키는 노드 가운데 복제본의 시점이 새로운 쪽을 그룹 우선순위보다 먼저 골라야 한다(SHALL).

#### Scenario: 복제본이 둘이다

- **GIVEN** `node-b`의 복제본은 05:06:00, `node-c`의 복제본은 05:07:00 시점이고, 메모리가 가장 많은 `big`에는 복제본이 없다
- **WHEN** 원본 `node-a`가 죽는다
- **THEN** `node-c`에서 켠다
- **AND** 시점이 같으면 보통의 배치 차례로 고른다

#### Scenario: 쓸 수 있는 복제본이 없다

- **GIVEN** 대상의 복제본이 아직 `pending`이다
- **WHEN** 원본 노드가 죽는다
- **THEN** VM을 옮기지 않고 `last_error`에 `HA cannot find a node for this VM: disk "disk-lonely" is on node-local pool "local" and has no ready replica on a live node`를 적는다

#### Scenario: 꺼진 채 두는 VM

- **GIVEN** `ha.state`가 `stopped`인 VM
- **WHEN** 원본 노드 `node1`이 죽는다
- **THEN** 복제본으로 옮기지 않고 `VM is stopped; its newest data is on node "node1"`로 까닭을 남긴다

#### Scenario: 원본 노드가 살아 있는 재시작

- **GIVEN** 켜기에 거듭 실패해 다른 노드에서 다시 켜려는 로컬 디스크 VM
- **WHEN** 리더가 옮길 노드를 고른다
- **THEN** 최근 쓰기를 잃지 않도록 복제본이 있는 노드를 후보로 보지 않는다

#### Scenario: 도는 VM을 검사나 불안정 때문에 옮긴다

- **GIVEN** `node-b`의 복제본은 05:06:00, `node-c`의 복제본은 05:07:00 시점이고, VM의 그룹에서는 `node-b`가 더 우선이다
- **WHEN** HA 상태 검사의 옮기기 대응이나 미리 옮기기가 이 VM을 옮길 노드를 고른다
- **THEN** 두 노드가 강제 배치 규칙을 지키면 `node-c`를 고른다

### Requirement: 복제본으로 켜면 잃은 데이터의 시점을 남긴다

리더는 복제본으로 복구할 때 그 복제본의 시점과 그 뒤 쓰기를 잃는다는 것을 `last_error`에 적고, 옛 노드·새 노드·복제본 시점·복구 시각을 `status.last_recovery`에 남겨야 한다(SHALL).

#### Scenario: 복제본으로 복구했다

- **GIVEN** `node-c`의 복제본이 2026-10-27 05:07:00 UTC 시점이다
- **WHEN** `node-a`가 죽어 `node-c`에서 복구한다
- **THEN** `last_error`는 `recovering: node node-a failed; restarting from the replica on node node-c taken at 2026-10-27 05:07:00 UTC (writes after that are lost)`다
- **AND** VM이 켜져 `last_error`가 지워진 뒤에도 `last_recovery`는 남는다

### Requirement: 복제본을 원본으로 바꾼 뒤에만 VM을 켠다

노드는 복제본으로 켜라는 표시가 있는 VM을 켜기 전에 다 받은 겹층은 합치고 받다 만 겹층은 버린 다음, 디스크의 볼륨 기록을 자기 노드와 복제본의 풀로 고쳐야 한다(SHALL).

#### Scenario: 복제본으로 켠다

- **GIVEN** 리더가 `node-b`의 항목에 `promote`를 표시했고 `node-b`에 `ready` 복제본이 있다
- **WHEN** `node-b`가 VM을 켠다
- **THEN** 볼륨의 노드·풀·형식을 `node-b`의 것으로 고치고 그 항목을 지운 뒤 켠다

#### Scenario: 잠깐 실패했다

- **WHEN** 볼륨 기록을 고치다 클러스터에 쓰지 못하는 것처럼 다시 하면 될 오류가 난다
- **THEN** VM을 끄지 않고 `cannot promote the replicas: …`를 남긴 뒤 다시 시도한다

#### Scenario: 온전한 복제본이 없다

- **GIVEN** 표시는 있지만 `node-b`의 기록에 `ready` 복제본이 없다
- **WHEN** 켜려 한다
- **THEN** 켜지 않고 `failed to start: disk "root" has no complete replica on node "node-b"`를 남긴다

#### Scenario: 어느 노드에 있는지 모르는 볼륨

- **GIVEN** 표시는 있지만 로컬 풀 디스크의 볼륨 기록에 노드가 없다
- **WHEN** 켜려 한다
- **THEN** 볼륨 기록을 고치지 않고 `… is on node-local pool … but its node is unknown`을 남긴 채 켜지 않는다

### Requirement: 복구한 뒤 복제의 방향을 뒤집는다

리더는 복제본으로 복구하면 `spec.replication`에서 새 노드의 자리를 같은 주기의 옛 원본 노드로 바꾸고, 옛 원본의 상태를 다음 회차가 끝날 때까지 쓸 수 없는 `stale`로 둬야 한다(SHALL).

#### Scenario: 죽었던 노드가 돌아왔다

- **GIVEN** `node-a`의 VM을 `node-c`의 복제본으로 복구했고 대상은 `*/5`였다
- **WHEN** `node-a`가 돌아온다
- **THEN** 다음 확인에서 `node-c`가 `node-a`로 디스크 전체를 보내고, 그 뒤 `node-a`가 `*/5`의 `ready` 대상이 된다
- **AND** `node-a`에 남아 있던, 복제되지 않은 마지막 쓰기는 이 전체 회차가 덮어쓴다

#### Scenario: 원본과 복제본의 풀 이름이 다르다

- **GIVEN** 원본 디스크는 풀 `local`, 복제본은 풀 `b`에 있다
- **WHEN** 복제본으로 복구한다
- **THEN** 옛 원본 노드를 가리키는 새 대상의 `pool`은 `local`이다
- **AND** 두 풀의 이름이 같으면 `pool`을 비우고, 로컬 디스크의 풀이 여럿이면 첫 로컬 디스크의 풀을 적는다

#### Scenario: 복제본 없이 대상 노드로 옮겼다

- **GIVEN** 로컬 풀 디스크가 없어진 VM의 복제 대상에 `node-b`가 남아 있다
- **WHEN** 복구가 `node-b`를 고른다
- **THEN** `node-b`를 복제 대상과 상태에서 뺀다

### Requirement: 돌아온 노드가 복제 대상이 아니면 옛 원본 디스크를 지운다

노드의 청소는 VM과 그 디스크의 볼륨 기록이 다른 노드로 옮겨 갔고 끝나지 않은 마이그레이션·복제 Task가 없으면, 이 노드에 남은 옛 원본 디스크를 이 노드가 복제 대상일 때는 `stale` 복제본으로 남기고 아닐 때는 지워야 한다(SHALL).

#### Scenario: 돌아온 노드가 대상이다

- **GIVEN** `node-a`의 VM을 `node-c`에서 복구했고 대상에는 `node-a`가 있다
- **WHEN** 돌아온 `node-a`의 청소가 돈다
- **THEN** 디스크를 지우지 않고 `stale` 복제본으로 기록하며, 증분은 거절하고 전체만 받는다

#### Scenario: 돌아오기 전에 대상에서 뺐다

- **GIVEN** `node-a`가 돌아오기 전에 `node-a`를 복제 대상에서 뺐다
- **WHEN** 돌아온 `node-a`의 청소가 돈다
- **THEN** `node-a`에 남은 옛 원본 디스크와 그 기록을 지운다. 복제되지 않은 마지막 쓰기도 함께 없어진다

#### Scenario: 볼륨이 아직 이 노드에 있다

- **GIVEN** 볼륨 기록이 아직 `node-a`를 가리키거나 그 VM의 마이그레이션이 끝나지 않았다
- **WHEN** `node-a`의 청소가 돈다
- **THEN** 디스크와 기록을 그대로 둔다

### Requirement: 복제본이 있는 노드로 옮길 때는 바뀐 블록만 보낸다

실행기는 복제 대상 노드로 라이브 마이그레이션할 때 로컬 디스크를 복제본 뒤 바뀐 블록만 거듭 보내 맞추고, 끝나면 복제의 방향을 뒤집어 옛 노드의 디스크를 `ready` 복제본으로 둬야 한다(SHALL).

#### Scenario: 복제 대상으로 옮긴다

- **GIVEN** `node2`에 `ready` 복제본이 있다
- **WHEN** `web`을 `node2`로 마이그레이션한다
- **THEN** 남은 양이 64 MiB 아래가 될 때까지 많아야 다섯 번 바뀐 블록을 보내고, 게스트가 멈춘 동안 마지막 것을 보낸다
- **AND** 원본 QEMU가 꺼진 것을 확인했으면 옛 노드는 `ready` 대상이라 다음 회차가 바뀐 블록만 보내고, 확인하지 못했으면 다음 회차가 전체를 보낸다

#### Scenario: 따라잡기가 실패했다

- **WHEN** 바뀐 블록을 보내는 도중 실패한다
- **THEN** VM은 원본에서 계속 돌고, 그 대상은 `syncing`이 되어 다음 회차가 전체를 보낸다

#### Scenario: 다른 풀을 골랐다

- **GIVEN** `node2`의 복제본은 풀 `b`에 있다
- **WHEN** 다른 풀을 골라 `node2`로 옮긴다
- **THEN** 409 `migration_unsupported`이고 문구가 풀을 빼거나 `node2`를 복제 대상에서 빼라고 알린다

### Requirement: 복제 설정은 노드 설정 파일이 정한다

노드는 설정 파일의 `[replication]`에서 확인 간격, 동시에 보내는 수, 대역폭을 읽고, 확인 간격이나 동시 수가 0이면 시작하지 않아야 한다(SHALL).

#### Scenario: 값을 정하지 않았다

- **WHEN** `[replication]` 없이 시작한다
- **THEN** `tick_secs`는 60, `max_concurrent`는 2, `bandwidth_mib`는 0이다

#### Scenario: 동시 수가 0이다

- **WHEN** `max_concurrent = 0`으로 시작한다
- **THEN** `replication.tick_secs and replication.max_concurrent must be at least 1`로 시작을 거절한다

### Requirement: CLI로 회차를 돌리고 복제본의 나이를 본다

CLI는 `vm replicate`로 회차를 돌려 끝나면 보낸 양과 방식을 알리고, `vm replication`으로 대상마다 상태·시점·나이·마지막 전송·크기·오류를 표로 보여야 한다(SHALL).

#### Scenario: 회차를 돌리고 기다린다

- **WHEN** `vm replicate web`을 실행하고 1 MiB의 바뀐 블록을 보낸다
- **THEN** `vm web: replicated to node2 (1.0 MiB, incremental)`을 찍는다
- **AND** `--no-wait`면 `vm web: replication task t1 started`만 찍고, 건너뛴 회차면 보낸 양 대신 `replication run skipped: …` 경고를 찍는다

#### Scenario: 대상을 정한다

- **WHEN** `vm set web --replicate node2,*/5,pool=fast --replicate node3`을 실행한다
- **THEN** 대상 목록 전체가 `node2`(`*/5`, 풀 `fast`)와 `node3`으로 바뀐다
- **AND** `--no-replicate`는 대상을 모두 빼고, `--replicate`와 함께 쓰지 못한다

#### Scenario: VM을 볼 때의 복제 줄과 경고

- **WHEN** 복제하는 VM에 `vm get`을 실행한다
- **THEN** 표준 오류에 대상마다 상태와 나이를 담은 `replication:` 줄이 나온다
- **AND** 볼륨·풀을 읽을 수 있고 이중화하지 않은 로컬 디스크 VM을 만들거나 `vm set`으로 HA·복제 설정을 바꾼 결과 HA가 활성이고 복제 대상이 없으면 `has no replica (add --replicate)`로 끝나는 경고가 나온다
- **AND** HA를 켜 둔 채 `vm set web --no-replicate`로 마지막 대상까지 빼도 같다

#### Scenario: 준비되었지만 쓸 수 없는 복제본

- **GIVEN** `ready` 복제본을 만든 뒤 로컬 디스크 `data`를 더했다
- **WHEN** `vm replication web`을 본다
- **THEN** ERROR 칸에 `HA cannot use it: disk "data" changed`가 나온다

#### Scenario: 복제본으로 켠 적이 있는 VM

- **WHEN** `status.last_recovery`가 있는 VM에 `vm replication`을 실행한다
- **THEN** 표 아래에 죽은 노드, 켠 노드, 복제본의 시점과 그 뒤 쓰기를 잃었다는 줄이 나온다
- **AND** `-o json`이면 대상 항목만 그대로 찍는다

### Requirement: 웹은 복제 대상을 고르고 뒤처진 정도를 보인다

웹은 VM 폼에서 복제 대상을 셋까지 고르게 하고, VM의 "스냅샷·백업" 탭에 있는 복제 카드에 대상마다 상태, 마지막 시점과 나이, 보낸 양, 다음 회차, 오류를 보이며 실행 중인 VM이면 지금 복제를 할 수 있게 해야 한다(SHALL).

#### Scenario: 대상 둘의 상태

- **GIVEN** `node-b`는 252초 전 시점의 `ready`이고 `node-c`는 오류가 있다
- **WHEN** VM의 "스냅샷·백업" 탭을 연다
- **THEN** 대상마다 상태, 나이, 보낸 양, 다음 회차가 보이고 `node-c`에는 오류가 보인다

#### Scenario: 꺼진 VM

- **GIVEN** 복제 대상이 있는 VM이 꺼져 있다
- **WHEN** 복제 카드를 본다
- **THEN** 지금 복제 단추가 실행 중인 VM만 복제한다는 까닭과 함께 막혀 있다

#### Scenario: 준비되었지만 쓸 수 없는 복제본

- **GIVEN** `ready` 복제본을 만든 뒤 로컬 디스크를 더하거나 늘렸다
- **WHEN** 복제 카드를 본다
- **THEN** 바뀐 디스크 때문에 HA가 그 복제본을 쓸 수 없다는 안내가 보인다

#### Scenario: 폼에서 대상을 고른다

- **WHEN** VM 폼에서 복제 대상을 더한다
- **THEN** VM 자신의 노드와 위트니스를 뺀 노드에서 고르고, 셋까지 더하거나 뺄 수 있다
- **AND** 예약 스냅샷과 함께 쓰면 보내지 못하게 막는다

#### Scenario: 노드 표

- **WHEN** 노드 표를 본다
- **THEN** 노드마다 그 노드를 복제 대상으로 둔 VM의 수가 보이고, 누르면 VM과 상태가 보인다

#### Scenario: 복제가 없는 HA VM

- **GIVEN** 웹이 볼륨과 풀 목록을 읽었고 이중화하지 않은 HA VM에 복제 대상이 없다
- **WHEN** 로컬 풀 디스크가 있는 VM의 개요나 복제 카드를 연다
- **THEN** 첫 로컬 디스크를 들어 노드가 죽으면 다른 노드에서 켤 수 없다고 경고한다
- **AND** 편집 화면에서는 현재 입력한 HA 상태와 복제 대상·디스크를 기준으로 하며 새 디스크는 선택한 풀을 확인한다

#### Scenario: 무중단 이중화 설정이나 사본이 남아 있다

- **WHEN** HA VM의 `spec.ft`가 있거나 `status.ft`에 보조 노드·사본·합칠 덧씌움 중 하나라도 남아 있다
- **THEN** 웹은 개요·복제 카드·편집 화면에 로컬 디스크 복제 대상이 없다는 경고를 표시하지 않는다
- **AND** 대상과 이전 상태를 합친 행도 없고 이 경고도 없으면 복제 카드 자체를 보이지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 복제 대상은 다른 노드의 노드 로컬 풀 셋까지다 | `crates/orbivisor-types/src/replication.rs::parse_interval` `crates/orbivisor-types/src/replication.rs::MAX_REPLICATION_TARGETS` `crates/orbivisor-api/src/vms.rs::check_replication` `crates/orbivisor-api/src/scheduler.rs::disk_moves` | `crates/orbivisor-api/tests/vms.rs::replication_targets_must_fit_the_cluster` `crates/orbivisor-types/src/vm.rs::validate_checks_replication_targets` `crates/orbivisor-api/tests/templates_api.rs::replication_refuses_linked_clone_disks` | 시험 |
| 모든 노드가 복제를 알 때만 켠다 | `crates/orbivisor-types/src/node.rs::NODE_REPLICATION` `crates/orbivisor-api/src/replication.rs::tick` `crates/orbivisor-api/src/replication.rs::start_replication` `crates/orbivisor-api/src/replica_receive.rs::prepare` | `crates/orbivisor-api/tests/vms.rs::replication_waits_for_all_nodes` `crates/orbivisor-api/tests/replication.rs::replicate_requests_are_checked` `crates/orbivisor-api/tests/replica_receive.rs::prepare_needs_every_node_and_a_target` | 시험 |
| 새 대상의 풀에는 자리를 잡을 권한이 있어야 한다 | `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/authz/mod.rs::require_pool` | `crates/orbivisor-api/tests/permissions.rs::replica_pools_remote_backups_and_shared_pools_are_checked` | 시험 |
| 저장된 대상은 다른 고치기를 막지 않는다 | `crates/orbivisor-api/src/vms.rs::check_replication` | `crates/orbivisor-api/tests/vms.rs::a_removed_target_node_does_not_block_vm_changes` | 시험 |
| 스냅샷이 있는 VM은 복제하지 않는다 | `crates/orbivisor-api/src/vms.rs::check_replication` | `crates/orbivisor-api/tests/vms.rs::replication_and_snapshots_exclude_each_other` | 시험 |
| 지금 복제는 실행 중인 VM의 한 대상으로 회차를 시작한다 | `crates/orbivisor-api/src/vms.rs::replicate_vm` `crates/orbivisor-api/src/replication.rs::start_replication` `crates/orbivisor-types/src/task.rs::VmReplicate` `crates/orbivisor-api/src/snapshots.rs::check_not_migrating` `crates/orbivisor-api/src/snapshots.rs::check_not_restoring` `crates/orbivisor-api/src/tasks/vm_replicate.rs::check` | `crates/orbivisor-api/tests/replication.rs::replicate_requests_are_checked` `crates/orbivisor-api/tests/replication.rs::an_offline_target_fails_the_task_and_the_scheduler_only_records_it` `crates/orbivisor-api/tests/replication.rs::a_replication_task_holds_the_vm_queue` `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` | 시험 |
| 리더가 대상마다 주기에 맞춰 회차를 만든다 | `crates/orbivisor-api/src/replication.rs::plan` `crates/orbivisor-api/src/replication.rs::tick` | `crates/orbivisor-api/src/replication.rs::targets_are_due_after_their_interval_since_the_last_try_or_run` `crates/orbivisor-api/tests/replication.rs::the_scheduler_replicates_due_targets_on_the_leader_only` | 시험 |
| 복제할 수 없는 동안은 회차를 만들지 않는다 | `crates/orbivisor-api/src/replication.rs::plan` `crates/orbivisor-api/src/tasks/vm_replicate.rs::check` `crates/orbivisor-api/src/replication.rs::tick` `crates/orbivisor-api/src/replication.rs::start_replication` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-types/src/ft.rs::VmSpec::ft_conflicts` | `crates/orbivisor-api/src/replication.rs::vms_that_cannot_replicate_now_are_skipped` `crates/orbivisor-api/src/replication.rs::an_offline_target_gets_an_error_instead_of_a_task` `crates/orbivisor-api/tests/replication.rs::a_run_for_a_vm_no_longer_running_here_is_skipped` | 시험 |
| 리더는 원본 노드에서 도는 회차가 정한 수보다 적을 때만 새로 만든다 | `crates/orbivisor-api/src/replication.rs::tick` `crates/orbivisor-api/src/replication.rs::running_per_node` `crates/orbivisor-api/src/replication.rs::start_replication` | `crates/orbivisor-api/tests/replication.rs::the_scheduler_keeps_to_max_concurrent_per_source_node` `crates/orbivisor-api/src/replication.rs::only_running_replications_count_toward_the_limit` | 시험 |
| 첫 회차는 전체를, 다음부터는 바뀐 블록만 보낸다 | `crates/orbivisor-api/src/tasks/vm_replicate.rs::plan` `crates/orbivisor-types/src/replication.rs::replica_bitmap` | `crates/orbivisor-api/tests/replication.rs::the_first_run_sends_the_disks_in_full_and_the_next_only_the_changes` `crates/orbivisor-api/tests/replication.rs::a_disk_without_its_bitmap_is_sent_in_full` `crates/orbivisor-api/tests/replication.rs::a_hotplugged_disk_alone_is_sent_in_full` `crates/orbivisor-api/tests/replication.rs::backup_bitmaps_and_replication_bitmaps_stay_apart` `crates/orbivisord/tests/migration.rs::replicates_a_vm_and_migrates_it_to_its_replica` | 시험 |
| 받는 쪽에 기준이 없으면 전체로 다시 보낸다 | `crates/orbivisor-api/src/replica_receive.rs::refused` `crates/orbivisor-api/src/tasks/vm_replicate.rs::prepare` `crates/orbivisor-api/src/replica_receive.rs::prepare_full` | `crates/orbivisor-api/tests/replication.rs::a_target_without_the_base_run_gets_the_disk_in_full` `crates/orbivisor-api/tests/replica_receive.rs::increments_on_an_older_replica_are_refused` `crates/orbivisor-api/tests/replica_receive.rs::increments_on_a_newer_replica_are_received` `crates/orbivisor-api/tests/replica_receive.rs::a_lost_replica_file_is_created_again` | 시험 |
| 한 회차의 디스크는 한 시점이고 게스트 쓰기를 실패시키지 않는다 | `crates/orbivisor-driver/src/qemu.rs::replicate_disks` `crates/orbivisor-driver/src/qemu.rs::start_fleecing` `crates/orbivisor-driver/src/qemu.rs::check_fleece_space` `crates/orbivisor-driver/src/qemu.rs::fleece_reserve` `crates/orbivisor-driver/src/qemu.rs::halt_and_insert` `crates/orbivisor-driver/src/qemu.rs::insert_filters` | `crates/orbivisor-driver/src/qemu.rs::replicate_disks_sends_one_backup_per_disk_in_one_transaction` `crates/orbivisor-driver/tests/qemu_replica.rs::a_receiver_killed_mid_run_does_not_fail_guest_writes` `crates/orbivisor-driver/src/qemu.rs::sending_stops_when_the_fleecing_space_runs_low` `crates/orbivisor-driver/src/qemu.rs::fleecing_needs_a_tenth_of_the_disks_free` | 시험 |
| 회차는 시간 제한 없이 돌고 10분 동안 멈추면 실패한다 | `crates/orbivisor-api/src/tasks/migrate.rs::DISK_STALL` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks/vm_replicate.rs::send` `crates/orbivisor-driver/src/qemu.rs::wait_sent` | — | 코드 |
| 받는 노드는 TLS로만 복제본을 받는다 | `crates/orbivisor-driver/src/qemu.rs::serve_replicas` `crates/orbivisor-api/src/replica_receive.rs::stop_other_receivers` | `crates/orbivisor-driver/src/qemu.rs::replica_receiver_exports_replicas_and_overlays` `crates/orbivisor-api/tests/replica_receive.rs::a_failed_receiver_start_undoes_what_it_made` | 시험 |
| 암호화 볼륨의 복제본은 원본과 같은 키로 암호화한다 | `crates/orbivisor-api/src/replica_receive.rs::secret` `crates/orbivisor-api/src/replica_receive.rs::create_replica` `crates/orbivisor-reconciler/src/resolve.rs::volume_secret` `crates/orbivisor-driver/src/storage/storages.rs::create_overlay` | — | 코드 |
| 바뀐 블록은 따로 받아 끝난 뒤에 합친다 | `crates/orbivisor-api/src/replica_receive.rs::finish_locked` `crates/orbivisor-reconciler/src/replicas.rs::merge_received` | `crates/orbivisor-api/tests/replica_receive.rs::increments_land_in_an_overlay_that_is_merged_or_discarded` `crates/orbivisor-api/tests/replica_receive.rs::a_received_overlay_is_merged_before_the_next_run` `crates/orbivisor-driver/tests/qemu_replica.rs::a_failed_increment_leaves_the_replica_as_it_was` | 시험 |
| 끝났는지 모르는 회차는 비트맵을 둘 다 남긴다 | `crates/orbivisor-api/src/tasks/vm_replicate.rs::replicate` | `crates/orbivisor-api/tests/replication.rs::a_lost_finish_reply_keeps_both_bitmaps_and_the_next_run_still_increments` | 시험 |
| 받는 노드는 공간이 모자라면 회차를 거절한다 | `crates/orbivisor-api/src/replica_receive.rs::check_space` `crates/orbivisor-api/src/replica_receive.rs::OVERLAY_HEADROOM` | `crates/orbivisor-api/tests/replica_receive.rs::replicas_need_space` `crates/orbivisor-api/tests/replica_receive.rs::increments_need_space_in_the_replica_pool` `crates/orbivisor-api/tests/replica_receive.rs::a_grown_disk_grows_its_replica` | 시험 |
| 노드는 자기 기록에 있는 옛 사본만 덮어쓰고 지운다 | `crates/orbivisor-api/src/replica_receive.rs::prepare_full` `crates/orbivisor-api/src/replica_receive.rs::sweep_record` `crates/orbivisor-api/src/replica_receive.rs::REPLICA_SWEEP_INTERVAL` `crates/orbivisor-api/src/replica_receive.rs::stale_copy` `crates/orbivisor-api/src/replica_receive.rs::drop_moved_replicas` | `crates/orbivisor-api/tests/replica_receive.rs::an_existing_volume_not_recorded_here_is_refused` `crates/orbivisor-api/tests/replica_receive.rs::sweep_deletes_replicas_no_longer_wanted` `crates/orbivisor-api/tests/replica_receive.rs::an_old_primary_leaves_out_disks_of_other_vms` `crates/orbivisor-api/tests/replica_receive.rs::prepare_leaves_out_old_primary_disks_still_on_this_node` | 시험 |
| 대상마다 복제본의 시점과 마지막 실패를 알린다 | `crates/orbivisor-api/src/tasks/vm_replicate.rs::replicate` `crates/orbivisor-api/src/tasks/vm_replicate.rs::discard` `crates/orbivisor-api/src/replication.rs::prune` `crates/orbivisor-api/src/tasks.rs::cleanup` | `crates/orbivisor-api/tests/replication.rs::the_first_run_sends_the_disks_in_full_and_the_next_only_the_changes` `crates/orbivisor-api/tests/replication.rs::a_failed_send_keeps_the_replica_and_the_base_bitmap` `crates/orbivisor-api/src/replication.rs::entries_of_removed_targets_and_nodes_are_pruned_but_promoted_ones_stay` | 시험 |
| 모든 로컬 디스크를 온전히 담은 복제본만 쓴다 | `crates/orbivisor-types/src/replication.rs::replica_ready` `crates/orbivisor-api/src/scheduler.rs::replica_moves` | `crates/orbivisor-types/src/replication.rs::replica_ready_needs_a_complete_replica_of_every_local_disk` | 시험 |
| HA는 가장 새로운 복제본이 있는 노드를 고른다 | `crates/orbivisor-api/src/ha.rs::recovery_pick` `crates/orbivisor-api/src/ha.rs::pick` `crates/orbivisor-api/src/ha.rs::pick_by` `crates/orbivisor-api/src/ha.rs::pick_live` `crates/orbivisor-api/src/ha.rs::relocate` | `crates/orbivisor-api/src/ha.rs::a_vm_with_local_disks_is_recovered_only_from_a_ready_replica_newest_first` `crates/orbivisor-api/tests/ha.rs::a_vm_with_local_disks_restarts_from_its_newest_replica` `crates/orbivisord/tests/ha.rs::an_ha_vm_with_local_disks_restarts_from_its_replica` | 시험 |
| 복제본으로 켜면 잃은 데이터의 시점을 남긴다 | `crates/orbivisor-api/src/ha.rs::recover_vm` `crates/orbivisor-types/src/replication.rs::ReplicaRecovery` | `crates/orbivisor-api/tests/ha.rs::a_vm_with_local_disks_restarts_from_its_newest_replica` `crates/orbivisor-api/tests/replication.rs::an_ha_vm_restarts_from_its_replica_and_the_replication_turns_around` | 시험 |
| 복제본을 원본으로 바꾼 뒤에만 VM을 켠다 | `crates/orbivisor-reconciler/src/replicas.rs::promote` `crates/orbivisor-reconciler/src/worker.rs::start` | `crates/orbivisor-reconciler/tests/promote.rs::a_marked_replica_is_promoted_before_the_vm_starts` `crates/orbivisor-reconciler/tests/promote.rs::a_received_increment_is_merged_before_promotion` `crates/orbivisor-reconciler/tests/promote.rs::an_unfinished_increment_is_discarded_before_promotion` `crates/orbivisor-reconciler/tests/promote.rs::a_transient_promotion_error_is_retried` `crates/orbivisor-reconciler/tests/promote.rs::without_a_complete_replica_the_vm_does_not_start` `crates/orbivisor-reconciler/tests/promote.rs::a_volume_on_an_unknown_node_is_not_promoted` | 시험 |
| 복구한 뒤 복제의 방향을 뒤집는다 | `crates/orbivisor-api/src/ha.rs::reverse_replicas` `crates/orbivisor-api/src/ha.rs::reverse_targets` | `crates/orbivisor-api/tests/ha.rs::a_vm_with_local_disks_restarts_from_its_newest_replica` `crates/orbivisor-api/tests/replication.rs::an_ha_vm_restarts_from_its_replica_and_the_replication_turns_around` `crates/orbivisor-api/tests/ha.rs::recovering_onto_a_target_without_its_replica_drops_the_target` `crates/orbivisor-api/src/ha.rs::recovering_from_a_replica_reverses_the_replication` | 시험 |
| 돌아온 노드가 복제 대상이 아니면 옛 원본 디스크를 지운다 | `crates/orbivisor-api/src/replica_receive.rs::sweep_record` `crates/orbivisor-api/src/replica_receive.rs::demote` `crates/orbivisor-api/src/replica_receive.rs::delete_record` | `crates/orbivisor-api/tests/replica_receive.rs::sweep_turns_an_old_primary_into_a_stale_replica` `crates/orbivisor-api/tests/replica_receive.rs::prepare_takes_over_an_old_primary_record` | 시험 |
| 복제본이 있는 노드로 옮길 때는 바뀐 블록만 보낸다 | `crates/orbivisor-api/src/tasks/migrate.rs::catch_up` `crates/orbivisor-api/src/tasks/migrate.rs::keep_replicas` `crates/orbivisor-api/src/scheduler.rs::migration_moves` | `crates/orbivisor-api/tests/replication.rs::migrating_to_the_replica_node_sends_only_the_changes_and_turns_the_replication_around` `crates/orbivisor-api/tests/replication.rs::a_failed_catch_up_rolls_back_and_leaves_the_replica_syncing` `crates/orbivisor-api/tests/replication.rs::only_replication_targets_are_caught_up` `crates/orbivisord/tests/migration.rs::replicates_a_vm_and_migrates_it_to_its_replica` | 시험 |
| 복제 설정은 노드 설정 파일이 정한다 | `crates/orbivisord/src/config.rs::ReplicationSection` | `crates/orbivisord/src/config.rs::replication_section_sets_the_tick_limit_and_bandwidth_but_not_zero_limits` `crates/orbivisord/src/config.rs::fills_defaults` | 시험 |
| CLI로 회차를 돌리고 복제본의 나이를 본다 | `crates/orbivisorctl/src/cli.rs::vm_replicate` `crates/orbivisorctl/src/cli.rs::vm_replication` `crates/orbivisorctl/src/cli.rs::replica_unusable` `crates/orbivisorctl/src/cli.rs::parse_replica_target` `crates/orbivisorctl/src/cli.rs::ha_replica_warning` `crates/orbivisorctl/src/cli.rs::warn_ha_without_replica` `crates/orbivisorctl/src/cli.rs::vm` | `crates/orbivisorctl/src/cli.rs::vm_replicate_waits_and_reports_the_run` `crates/orbivisorctl/src/cli.rs::vm_replicate_reports_a_skipped_run` `crates/orbivisorctl/src/cli.rs::a_ready_replica_missing_a_changed_disk_is_marked_unusable` `crates/orbivisorctl/src/cli.rs::the_last_recovery_shows_when_and_from_where` `crates/orbivisorctl/src/cli.rs::vm_set_replaces_or_removes_the_replication_targets` `crates/orbivisorctl/src/cli.rs::replication_line_shows_each_target` `crates/orbivisorctl/src/cli.rs::ha_without_a_replica_warns` | 시험 |
| 웹은 복제 대상을 고르고 뒤처진 정도를 보인다 | `web/src/vms/detail/Replication.tsx::Replication` `web/src/vms/replication.ts::replicaRows` `web/src/vms/replication.ts::replicationWarning` `web/src/vms/replication.ts::firstLocalDisk` `web/src/vms/ft/model.ts::holdsFt` `web/src/vms/detail/OverviewTab.tsx::Protection` `web/src/vms/form/useVmEdit.tsx::useVmEdit` `web/src/vms/VmDetailPage.tsx::RecoveryTab` `web/src/vms/form/ReplicationSection.tsx::ReplicationSection` `web/src/nodes/NodesPage.tsx::ReplicasCell` | `web/src/vms/VmDetailPage.test.tsx` `web/src/vms/replication.test.ts` `web/src/vms/haList.test.ts` `web/src/vms/VmFormPage.test.tsx` `web/src/nodes/NodesPage.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 55(로컬 디스크 HA — 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` 9절과 22절), 59(펌웨어 사본 밀기), 103(암호화 VM의
  임시 공간과 같은 키의 복제본). 계획 문서는 통독하지 않고 설계 22절의 전송·복구·시험 부분만 읽었다.
- **잃을 수 있는 데이터의 범위**: 상한을 보장하는 코드는 없다. 잘 돌 때는 주기 + 회차가 걸린 시간 + 확인 간격(기본 60초)이고(회차가 주기보다 길면 주기 자리에 앞 회차의
  시간이 들어간다), VM 줄이나 동시 수에서 기다린 시간이 더해진다. 대상이 오프라인이거나, 원본이 유지보수 중이거나, 복구 보류 중이거나, 회차가 계속 실패하는 동안에는
  끝없이 늘어난다. 전체 회차가 도는 동안과 그 회차가 실패한 뒤에는 그 대상에 쓸 복제본이 없어, 대상이 하나면 HA가 복구하지 못한다.
- **실기 확인**: 설계 22절은 실제 QEMU 시험 넷이 개발 기기(QEMU 11.1, aarch64)에서 통과했다고 적고, QEMU 8.2의 결과는 배포 확인 기록에 적는다고만 한다. 저장소의
  `docs`에서는 그 결과를 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/ha.md` 로컬 디스크 복제 — `last_try`는 복제 Task를 만든 때라고 적는다. 코드는 Task가 실행을 시작할 때 다시 지금으로 쓰고, 주기는 `last_try`와
    `synced_at` 가운데 늦은 때부터 센다. `crates/orbivisor-api/src/tasks/vm_replicate.rs::replicate`, `crates/orbivisor-api/src/replication.rs::plan`
  - 같은 절의 잃는 데이터 — 최악을 "주기 + 회차가 걸린 시간"이라 적는다. 위에 적은 확인 간격과 기다림, 건너뛰는 동안이 빠져 있다. `crates/orbivisor-api/src/replication.rs::tick`
  - 같은 절의 복제하지 않는 때 — 원본 노드의 유지보수와 복구 보류가 없다. 이 둘은 항목의 `error`에도 남지 않는다. `crates/orbivisor-api/src/replication.rs::plan`
  - 같은 절의 복제하지 않는 때 — 대상 노드가 유지보수 중이어도 온라인이면 계속 보낸다는 말이 없다. `crates/orbivisor-api/src/replication.rs::plan`
  - 같은 절의 HA 복구 — 옛 원본이 돌아오기 전에 "대상을 바꿔도 된다"고만 적는다. 그 노드를 대상에서 빼면 돌아온 뒤 청소가 옛 원본 디스크를 지운다.
    `crates/orbivisor-api/src/replica_receive.rs::sweep_record`
  - `ReplicationSchedulerConfig`의 `max_concurrent` 주석 — 끝나지 않은 Task를 센다고 적지만 코드는 도는(`running`) Task만 센다.
    `crates/orbivisor-api/src/replication.rs::running_per_node`
- **시험이 없는 시나리오**(코드로만 확인):
  - 복제 대상은 다른 노드의 노드 로컬 풀 셋까지다: "대상 노드와 풀을 골라 켠다"에서 원본의 형식을 담지 못하는 풀
  - 모든 노드가 복제를 알 때만 켠다: "켠 뒤 옛 판 노드가 합류했다"
  - 새 대상의 풀에는 자리를 잡을 권한이 있어야 한다: 공용 풀의 공간 구성원
  - 저장된 대상은 다른 고치기를 막지 않는다: "저장된 대상을 둔 채 VM 쪽을 바꾼다"
  - 지금 복제는 실행 중인 VM의 한 대상으로 회차를 시작한다: "옮기는 중이거나 라이브 복원 중이다", 기다리는 사이 대상에서 뺀 경우
  - 복제할 수 없는 동안은 회차를 만들지 않는다: "클러스터 복원 뒤 복구를 보류하고 있다", "대상 노드가 유지보수 중이다", 라이브 복원 중, 같은 VM의 미완료 `vm-ft-protect` Task.
    대기 중 다른 노드로 옮긴 경우도 코드로만 확인했다. `a_run_for_a_vm_no_longer_running_here_is_skipped`는 VM을 끈 경우를 확인한다.
    `vm-ft`와 로컬 복제를 함께 설정하면 API가 409 `ft_conflict`로 거절한다. 이중화 Task를 확인하는 시나리오는 리더가 읽은 목록에 대한 방어 검사다.
  - 리더는 원본 노드에서 도는 회차가 정한 수보다 적을 때만 새로 만든다: "이미 둘이 도는 노드에서 지금 복제한다"
  - 한 회차의 디스크는 한 시점이고 게스트 쓰기를 실패시키지 않는다: "게스트 에이전트로 얼리는 VM"(복제 시험은 얼리지 않는 VM만 본다)
  - 끝났는지 모르는 회차는 비트맵을 둘 다 남긴다: "전체로 보낸 회차의 마지막 응답이 사라졌다"
  - 노드는 자기 기록에 있는 옛 사본만 덮어쓰고 지운다: "대상 풀을 바꿨다"
  - 대상마다 복제본의 시점과 마지막 실패를 알린다: "원본 노드의 orbivisord가 도중에 재시작했다"
  - HA는 가장 새로운 복제본이 있는 노드를 고른다: "원본 노드가 살아 있는 재시작"의 전체 흐름(복제본을 보지 않는 고르기의 결과는 단위 시험이 본다), "도는 VM을 검사나 불안정 때문에 옮긴다"
  - 복제본이 있는 노드로 옮길 때는 바뀐 블록만 보낸다: 원본 QEMU가 꺼진 것을 확인하지 못한 경우
  - 근거가 `코드`인 두 요구사항(10분 동안 멈추면 실패, 같은 키로 암호화)은 시험이 부분만 본다: `stalled_replication_is_cancelled`는 한도를 0으로 주고 취소만,
    `replica_receiver_exports_replicas_and_overlays`는 키가 있으면 LUKS로 여는 것만 단언한다
  - CLI의 `--no-replicate` 처리 뒤 경고는 코드로 확인했다. 웹의 복제 경고에서 이중화 예외는 `spec.ft`가 있는 VM의 판정 함수만 직접 시험한다. 사본만 남은 경우, 편집·상세 화면의 이중화 예외와 빈 카드 숨김은 코드로 확인했다.
- **다루지 않는 것**:
  - 노드가 죽었다고 정하고 복제본으로 복구를 시작하는 때, 복구 차례와 동시 수 — `ha-recovery`
  - 그룹 우선순위와 되돌아가기 — `ha-groups`. 되돌아가기의 대상도 쓸 수 있는 복제본이 있는 노드여야 한다
  - 강제 규칙과 `ha_may_violate`의 뜻 — `placement-rules`. 규칙을 모두 지키는 노드가 없을 때 복제본 시점과 어기는 규칙 수의 차례 — `ha-recovery`
  - 비우기와 균형 옮기기에서 복제본 노드 고르기 — `node-maintenance`, `optimal-placement`. 규칙 바로잡기가 복제본이 있는 노드를 찾지 못하는 것은 대장의 `Q-398`이다
  - 노드를 지울 때 복제 대상에서 빼기 — `cluster-membership`
  - 복제하는 VM의 스냅샷 거절 — `vm-snapshots`. 볼륨 하나의 스냅샷 — `volume-snapshots`. 디스크를 다른 풀로 옮기기 — `volume-move`
  - 회차 뒤 UEFI 변수·TPM 상태의 사본 밀기 — `vm-firmware`. 받는 QEMU의 CPU 친화 — `host-reserve`
  - 암호화 VM의 임시 공간 위치와 KEK — `disk-encryption`, `key-providers`
  - GPU 자리가 없는 복제 대상의 경고 — `vm-create-check`. 다른 클러스터로 옮길 때 복제 중인 VM의 거절 — `fleet-move`
  - 라이브 마이그레이션의 나머지 단계(사람이 고른 대상의 준비되지 않은 복제본 따라잡기, 대상이 아닌 노드로 미러하기, 디스크별 풀 고르기) — `local-disk-migration`
  - 다른 클러스터로 백업을 보내는 복제 — `backup-copies`
  - 문서가 한계로 적은 것: 복제본을 지울 때 풀의 `wipe_on_delete`로 덮어 지우지 않는다(`docs/guide/storage.md`). 되돌린 마이그레이션의 대상은 다음 회차까지 `syncing`이다
    (`docs/guide/ha.md`, 설계 22절)
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - `Q-1972` 결함 의심 — 이중화한 VM에 `vm set`으로 HA를 켜면 볼륨·풀 조회가 되는 로컬 디스크에 CLI가 `add --replicate`를 권할 수 있다. 웹은 이중화 VM을 제외하고 서버는 이중화와 복제를 함께 설정하면 409 `ft_conflict`로 거절한다. 근거는 `crates/orbivisorctl/src/cli.rs::vm`, `crates/orbivisorctl/src/cli.rs::ha_without_replication`, `crates/orbivisor-types/src/ft.rs::ft_conflicts`, `crates/orbivisor-api/src/ft_api.rs::check_conflicts`다.
  - 이미 대장에 있는 것: 복제를 받는 QEMU가 예약 CPU를 물려받는다(`Q-342`), 받는 QEMU에 격리의 겹이 없다(`Q-325`). 받는 QEMU는 OOM 점수를 0으로 되돌리므로 `Q-324`와는
    다르다. 암호화 전환 뒤 옛 볼륨의 복제본(`Q-174`)은 답을 찾았다: 전환은 새 id의 볼륨으로 바꾸므로 대상 노드의 청소나 다음 받기 준비가 옛 id의 복제본을 뗀 디스크로 보고 지운다.
  - 결함 의심: 전체 회차가 복제본에 쓰기 전에 실패해도 앞 복제본을 쓰지 못한다. 지금 동작 — `replicate`는 전체로 보낼 디스크가 하나라도 있으면 받는 쪽에 준비를 묻기 전에
    클러스터 상태를 `ready`에서 `syncing`으로 쓰고(증분이 거절된 뒤에도 같다), `prepare_full`은 받는 쪽 기록을 `syncing`으로 쓴다. 복제본의 내용이 덮이기 시작하는 것은
    원본이 `check_fleece_space`로 임시 공간을 보고 `send_replicas`가 백업 작업을 시작한 뒤라, 그 전에는 앞 복제본이 온전하다(크기만 늘었을 수 있다). 실패를 정리하는
    `discard`와 `undo`는 어느 상태도 되돌리지 않는다. 의심하는 까닭 — 원본의 임시 공간 부족, 받을 빈 포트 없음, 준비 요청 실패로 끝난 회차 뒤에도 전체 회차가 한 번 성공할
    때까지 HA가 온전한 앞 복제본으로 켜지 않는다. 임시 공간 부족은 저절로 풀리지 않고, 껐다 켠 raw 디스크 VM은 매번 전체 회차를 지난다. 안내서는 복제본 위에 쓰는 동안만
    `syncing`이라고 적는다. 복제 대상으로의 라이브 마이그레이션도 한 바이트도 보내기 전에 `syncing`으로 쓰고 되돌려도 그대로 두는 같은 꼴인데, 그쪽은 문서가 의도로 적었다.
    `crates/orbivisor-api/src/tasks/vm_replicate.rs::replicate`, `crates/orbivisor-api/src/replica_receive.rs::prepare_full`, `crates/orbivisor-api/src/tasks/migrate.rs::mark_migrating`
  - 결함 의심: 복제본 기록만 잃은 대상은 회차가 계속 실패한다. 지금 동작 — 기록 파일이 없고 복제본 파일은 남은 노드는 증분을 거절하고, 이어서 전체로 받을 때도 남의 볼륨으로 보고
    `is not a replica recorded by this node`로 거절한다. 의심하는 까닭 — `vm_replicate.rs`의 주석과 설계 22절은 기록을 잃으면 그 디스크를 전체로 다시 보낸다고 적는데 남의
    볼륨을 지키는 규칙이 먼저 걸린다. 상태는 `syncing`으로 남아 HA도 쓰지 못하고, 남은 파일을 사람이 치워야 풀린다. 볼륨 파일까지 없어진 노드는 전체로 다시 받는다.
    `crates/orbivisor-api/src/replica_receive.rs::settled_record`, `crates/orbivisor-api/src/replica_receive.rs::prepare_full`
  - 결함 의심: 사라진 복제본 파일을 증분 회차가 되살리지 못한다. 지금 동작 — 증분을 받을지는 기록의 풀·형식·상태·크기·시점만 보고 정하므로, 파일이 없으면 겹층을 만들다 실패하고
    상태는 `ready`로 남아 다음 회차도 증분이다. 의심하는 까닭 — 전체 회차는 사라진 파일을 다시 만드는데 증분은 전체로 바뀌지 않아 계속 실패하고, HA는 없는 복제본을 쓸 수 있다고 본다.
    `crates/orbivisor-api/src/replica_receive.rs::refused`, `crates/orbivisor-api/src/replica_receive.rs::prepare_exports`
  - 결함 의심(대장 `Q-444`): 볼륨 스냅샷이 있는 디스크도 복제한다. 지금 동작 — 복제를 켤 때 VM 스냅샷만 세고, 볼륨 하나의 스냅샷을 만들 때는 복제 여부를 보지 않는다. 의심하는 까닭 — 설계 22절은
    복제본이 스냅샷을 담지 않아 승격 뒤 스냅샷 기록이 매달린다는 까닭으로 VM 스냅샷을 막았고, 라이브 마이그레이션은 볼륨 스냅샷이 있는 디스크를 옮기지 않는다.
    `crates/orbivisor-api/src/vms.rs::check_replication`, `crates/orbivisor-api/src/volume_snapshots.rs::create_volume_snapshot`
  - 결함 의심: 로컬 디스크를 모두 공유 풀로 옮긴 VM은 복제 대상을 빼기 전까지 고칠 수 없다. 지금 동작 — 대상이 남아 있으면 모든 고치기가 400 `has no disks on node-local pools`다.
    의심하는 까닭 — 저장된 대상은 다른 고치기를 막지 않는다는 규칙과 어긋나고, 디스크 옮기기는 대상을 빼거나 알리지 않는다. `crates/orbivisor-api/src/vms.rs::check_replication`
  - 결함 의심: 대상에서 뺀 노드의 비트맵이 원본 디스크에 남는다. 지금 동작 — 앞 회차의 비트맵은 같은 대상의 회차가 성공할 때만 지운다. 의심하는 까닭 — 뺀 대상에는 다음 회차가 없고
    백업의 비트맵 정리도 복제 비트맵은 건드리지 않아, qcow2 디스크에는 지울 때가 없다. `crates/orbivisor-api/src/tasks/vm_replicate.rs::replicate`
  - 결함 의심: 웹의 지금 복제 단추가 서버와 다른 권한을 본다. 지금 동작 — 웹은 `vm.power`가 있으면 단추를 보이고 서버는 `vm.migrate`를 요구한다. 의심하는 까닭 — 내장 역할은 둘을
    함께 갖거나 함께 갖지 않아 드러나지 않지만, 한쪽만 준 사용자 정의 역할에서는 누르면 거절되는 단추가 보이거나 할 수 있는 일의 단추가 보이지 않는다.
    `web/src/vms/detail/Replication.tsx::Replication`, `crates/orbivisor-api/src/authz_routes.rs`
  - 결함 의심: CLI가 경고가 있는 회차의 결과를 숨긴다. 지금 동작 — `vm replicate`는 Task에 경고가 있으면 경고만 찍는다. 의심하는 까닭 — 주석은 건너뛴 회차만 생각했지만, 게스트 파일
    시스템을 얼리지 못한 채 끝까지 보낸 회차에도 경고가 있어 복제가 되었다는 말과 보낸 양이 나오지 않는다. `crates/orbivisorctl/src/cli.rs::vm_replicate`
  - 의문: 복제가 뒤처지거나 계속 실패해도 울리는 경보 조건이 없다. 상태 칸과 CLI·웹에서만 보인다. 뜻한 것인지 정해야 한다. `crates/orbivisor-api/src/replication.rs::tick`
  - 의문: 돌아온 옛 원본의 복제되지 않은 쓰기를 건질 틈이 없다. 대상이면 다음 확인에서 전체 회차가 곧 덮어쓰고, 대상이 아니면 청소가 지운다. 설계 22절이 전체 복사를 의도로 적었지만,
    건져 낼 시간을 주거나 막는 설정은 찾지 못했다. `crates/orbivisor-api/src/replica_receive.rs::sweep_record`
  - 의문: 대상 풀을 바꾸면 새 풀의 공간을 보기 전에 옛 풀의 복제본을 지운다. 새 풀이 모자라면 옛 복제본도 새 복제본도 없다. 설계 22절은 지우고 새로 만든다고만 적고 차례는 적지 않는다.
    `crates/orbivisor-api/src/replica_receive.rs::prepare_exports`
