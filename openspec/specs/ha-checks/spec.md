# ha-checks

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 placement · 계보 계획 52, 82, 177, 181, 194 · 안내서 `docs/guide/ha.md#ha-상태-검사`, `docs/guide/ha.md#다중-조건-검사`

## Purpose

HA 상태 검사는 리스가 살아 있는데 일부가 망가진 노드를 찾아 대응한다. 노드가 네트워크 링크·핑·공유 스토리지 풀의 경로를 재고, 리더가 정한
시간보다 오래 실패한 검사에 경고·라이브 마이그레이션·다른 노드에서 다시 켜기·전원 끄기로 대응한다. 관리자는 검사 하나에 대상 하나나 여러 조건의
트리를 둔다(트리의 평가와 관찰 모드는 `ha-check-conditions`).

## Requirements

### Requirement: 클러스터를 읽는 사람은 보고 관리자만 바꾼다

API는 종류 `ha-check`의 목록 `GET /ha-checks`와 조회 `GET /ha-checks/{key}`를 루트의 `cluster.read`로, 만들기 `POST /ha-checks`·통째로 바꾸기
`PUT /ha-checks/{key}`·지우기 `DELETE /ha-checks/{key}`를 루트의 `cluster.admin`으로 받아야 한다(SHALL).

#### Scenario: 관리자가 만든다

- **WHEN** 관리자가 이름 `vmnet`과 `{"role": "vm", "target": {"kind": "link", "iface": "bond0"}}`로 `POST /ha-checks`를 부른다
- **THEN** 201이고 답의 `spec`은 보낸 그대로다(기본값인 `grace_secs` 10, `enabled` true는 쓰지 않는다)

#### Scenario: 운영자가 바꾸려 한다

- **WHEN** `operator` 역할의 사용자가 만들기·바꾸기·지우기를 부른다
- **THEN** 모두 403이고, 목록과 조회는 200이다

#### Scenario: 지운 검사

- **WHEN** 관리자가 `DELETE /ha-checks/vmnet`을 부른 뒤 조회한다
- **THEN** 지우기는 204, 조회는 404다

#### Scenario: 읽은 리비전으로 바꾸거나 지운다

- **WHEN** `PUT`이나 `DELETE`에 지금과 다른 리비전을 `If-Match`로 준다
- **THEN** 412 `revision_mismatch`이고, 리비전으로 읽을 수 없는 값은 400이며, `If-Match`를 빼면 조건 없이 바꾸거나 지운다

### Requirement: 형식과 한도를 어긴 검사는 받지 않는다

API는 `target`과 `when` 가운데 하나만 있지 않거나, 칸의 값이 한도를 벗어나거나, 이미 검사가 64개인 클러스터에 새로 만들려는 검사를 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 기다릴 시간이 한도 밖이다

- **WHEN** `grace_secs`를 9나 601로 준다
- **THEN** 400이고 9의 설명은 `grace_secs 9 is out of range: use 10-600`이다

#### Scenario: 핑 대상

- **WHEN** 핑 주소가 없거나 9개이거나, 같은 주소가 두 번 있거나, `need`가 0이거나 주소 수보다 크다
- **THEN** 400이다

#### Scenario: 대상과 조건을 함께 준다

- **WHEN** `target`과 `when`을 함께 주거나 둘 다 주지 않는다
- **THEN** 400 `give either target or when, not both`나 `give a target or a when condition`이다

#### Scenario: 노드별 대상의 종류가 다르다

- **GIVEN** `target`이 `link`다
- **WHEN** `nodes`의 한 노드에 `ping` 대상을 준다
- **THEN** 400이다

#### Scenario: 예순다섯 번째 검사

- **GIVEN** 검사가 64개다
- **WHEN** 하나를 더 만든다
- **THEN** 400 `a cluster can have at most 64 HA checks; delete one first`이고, 있는 검사를 바꾸는 것은 200이다

### Requirement: 역할이 기본 대응과 허용하는 대응을 정한다

API는 `on_fail`이 없으면 `storage`는 `restart_elsewhere`, `vm`은 `migrate`, `management`와 `node`는 `warn`으로 보고, 역할이 허용하지 않는
대응을 400으로 거절해야 한다(SHALL).

#### Scenario: 스토리지 검사로 라이브 마이그레이션

- **WHEN** `role`이 `storage`이고 `on_fail`이 `migrate`인 검사를 만든다
- **THEN** 400 `on_fail migrate is not allowed for role storage`다

#### Scenario: 역할마다 허용하는 대응

- **WHEN** 역할마다 `on_fail`의 네 값을 하나씩 주어 대상 하나짜리 검사를 만든다
- **THEN** `management`는 `warn`·`fence`, `storage`는 `warn`·`restart_elsewhere`·`fence`, `node`는 `warn`·`migrate`·`fence`, `vm`은 넷 다 받는다

### Requirement: 검사가 가리키는 노드와 공유 풀이 있어야 한다

API는 `nodes`에 없는 노드 이름이 있거나, 대상·노드별 대상·조건 트리의 풀이 없거나 공유 풀이 아니거나, 풀 대상의 역할이 `storage`·`node`가
아니면 400으로 거절해야 한다(SHALL).

#### Scenario: 없는 노드와 없는 풀

- **WHEN** `nodes`에 `ghost`를 적거나 풀 `missing`을 대상으로 준다
- **THEN** 400 `node "ghost" not found`나 `storage pool "missing" not found`다

#### Scenario: 로컬 풀

- **WHEN** 공유가 아닌 디렉터리 풀이나 LVM-thin 풀을 대상이나 노드별 대상으로 준다
- **THEN** 400 `pool checks need a shared pool (nfs, cephfs, lvm-shared, rbd or shared dir)`다

#### Scenario: VM 네트워크 역할의 풀 조건

- **WHEN** `role`이 `vm`인 검사의 트리 둘째 항에 풀 잎을 둔다
- **THEN** 400 `when.of[1]: a pool target needs role storage or node, not vm`이다

### Requirement: 모든 노드가 기능을 알 때만 만들고 대응한다

API는 `ha-checks`를 알리지 않은 노드가 있으면 모든 검사를, `rule-builder`를 알리지 않은 노드가 있으면 조건 트리·관찰 모드·역할 `node`를 쓰는
검사를 만들거나 바꾸는 요청에 409 `cluster_upgrading`으로 답하고, 리더는 앞의 경우 모든 검사에, 뒤의 경우 트리 검사에만 경고 아닌 대응을
하지 않아야 한다(SHALL).

#### Scenario: `ha-checks`를 모르는 노드가 있다

- **WHEN** 검사를 만들거나 바꾼다
- **THEN** 409 `cluster_upgrading`이고, 지우기는 204다

#### Scenario: `rule-builder`만 모르는 노드가 있다

- **WHEN** 트리 검사와, 대상 하나짜리 `role: vm` 검사를 만든다
- **THEN** 앞은 409 `cluster_upgrading`, 뒤는 201이다

#### Scenario: 옛 노드가 남은 채 검사가 실패한다

- **GIVEN** `ha-checks`를 모르는 노드가 하나 있고 기본 대응이 `migrate`인 검사가 grace 넘게 실패한다
- **WHEN** 리더가 그 실패를 본다
- **THEN** 마이그레이션도 기록 Task `ha-check`도 만들지 않고 리더의 경고 로그만 남는다

#### Scenario: 트리를 모르는 노드가 남은 채 검사가 실패한다

- **GIVEN** 모든 노드가 `ha-checks`를 알고 한 노드만 `rule-builder`를 모른다
- **WHEN** 대응이 `fence`인 트리 검사와 대상 하나짜리 검사가 저마다 한 노드에서 grace를 넘겨 실패한다
- **THEN** 트리 검사는 끄지 않고 `action`이 `warn`인 기록 Task `ha-check`만 남기며, 관찰 모드이면 기록도 남기지 않는다
- **AND** 대상 하나짜리 검사는 역할이 `node`여도 정한 대응을 그대로 한다

### Requirement: 노드는 5초마다 재서 리스 갱신에 싣는다

위트니스가 아닌 노드는 5초마다 켜진 검사를 자기의 대상(`nodes`에 자기 이름이 있으면 그것)으로 재서 결과(`ok`·`degraded`·`failing`·`unknown`)를
다음 리스 갱신에 싣고, 저장된 것과 다를 때만 노드 상태의 `status.checks`에 써야 한다(SHALL).

#### Scenario: 링크가 끊긴다

- **GIVEN** `eth1`의 `link` 검사 `stor`가 `ok`다
- **WHEN** carrier가 0이 된다
- **THEN** 다음 회차의 보고는 `failing`이고 `since`에 시작한 때가 있다
- **AND** 실패가 이어지는 동안 `since`는 그대로이고 노드 상태를 다시 쓰지 않는다

#### Scenario: 끈 검사와 노드별 대상

- **GIVEN** `enabled: false`인 검사와, 이 노드의 대상을 `eth9`로 덮은 검사가 있다
- **WHEN** 노드가 한 회차를 잰다
- **THEN** 끈 검사는 보고에 없고, 덮은 검사는 `eth9`로 잰다

#### Scenario: 긴 오류

- **WHEN** 오류 글이 200바이트를 넘는다
- **THEN** 글자를 자르지 않는 자리에서 200바이트까지만 싣는다

#### Scenario: 결과가 128개를 넘는다

- **GIVEN** 한 노드가 검사 결과 131개를 갱신에 싣는다
- **WHEN** 리더가 그 갱신을 받는다
- **THEN** 리더의 표에는 그 노드의 앞 128개만 남고 갱신은 거절되지 않는다

### Requirement: 링크는 carrier와 본딩 포트와 브리지 업링크로 본다

노드는 `link` 대상을, 보통 인터페이스는 carrier가 있고 operstate가 `up`이나 `unknown`이면 `ok`, 본딩은 본딩이 `down`이거나 carrier가 없으면
`failing`이고 일부 포트만 나쁘면 `degraded`, 브리지는 업링크 포트가 있는데 링크가 있는 것이 하나도 없으면 `failing`으로 판정해야 한다(SHALL).

#### Scenario: 본딩의 포트 하나가 내려갔다

- **GIVEN** 포트 둘인 본딩의 하나만 링크가 있다
- **WHEN** 노드가 그 본딩을 잰다
- **THEN** 결과는 `degraded`다(실패가 아니므로 대응하지 않는다)

#### Scenario: VM이 붙은 브리지의 업링크가 끊겼다

- **GIVEN** 브리지 `br0`에 tap 포트와 업링크 `eno1`이 있고 `eno1`의 링크가 없다
- **WHEN** 노드가 `br0`을 잰다
- **THEN** 브리지 자신의 carrier가 있어도 `failing`이고 오류는 `bridge br0 has no uplink with a link (eno1 down)`이다

### Requirement: 없는 인터페이스는 본 적이 있을 때만 실패다

노드는 `link`의 인터페이스나 `ping`의 `via` 인터페이스가 지금 없으면, 이 노드에서 본 적이 있는 이름이면 `failing`, 아니면 `unknown`으로
보고해야 한다(SHALL).

#### Scenario: 이름이 다른 노드

- **GIVEN** 검사의 대상 `eth1`이 이 노드에 있은 적이 없다
- **WHEN** 노드가 그 검사를 잰다
- **THEN** `unknown`이고 오류는 `interface eth1 not found on this node`다

#### Scenario: 쓰던 인터페이스가 사라졌다

- **GIVEN** 노드가 `eth1`을 잰 적이 있거나, 다시 시작하기 전 노드 상태의 인터페이스 목록에 `eth1`이 있다
- **WHEN** `eth1`이 사라진다
- **THEN** `failing`이고 오류는 `interface eth1 disappeared from this node`다

### Requirement: 핑은 답한 주소가 모자랄 때만 실패다

노드는 `ping` 대상의 주소마다 동시에 시스템 `ping`을 부르고, 답한 주소가 `need`개보다 적으면 `failing`으로, 다만 `ping`이 없거나 실행할 수
없으면 `unknown`으로 보고해야 한다(SHALL).

#### Scenario: 두 주소 가운데 하나만 답한다

- **GIVEN** 주소 둘의 핑 검사 `gw1`(`need` 1)과 `gw2`(`need` 2)가 있고 하나만 답한다
- **WHEN** 노드가 두 검사를 잰다
- **THEN** `gw1`은 `ok`, `gw2`는 `failing`이다

#### Scenario: `ping`이 설치되지 않았다

- **WHEN** `ping`이 없는 노드가 핑 검사를 잰다
- **THEN** 결과는 `unknown`이고 오류는 `ping not found: install iputils-ping`이다

### Requirement: 풀 경로는 풀 종류마다 실제로 읽어 본다

노드는 `pool` 대상을, 공유 디렉터리·NFS·CephFS는 probe 파일을 3초 안에 읽는지, 공유 LVM은 PV 경로와 iSCSI 접속이 있을 때의 세션 상태, RBD는 `rados stat`의 답으로
판정하고, 없는 풀이거나 이 노드가 쓰지 않는 풀이면 `unknown`으로 보고해야 한다(SHALL).

#### Scenario: 같은 경로에 다른 종류가 연결됐다

- **WHEN** CephFS 풀 자리에 NFS가 있거나 그 반대다
- **THEN** 해당 풀을 마운트한 것으로 보지 않고 `failing`으로 보고한다

#### Scenario: CephFS 마운트와 probe를 구별한다

- **WHEN** 노드가 CephFS 풀을 검사한다
- **THEN** Linux가 아니면 지원하지 않는다. Linux에서 읽은 마운트 목록의 CephFS 경로 집합에 풀의 실제 경로가 없으면 `failing`과 `cephfs pool is not mounted`를 돌려준다
- **AND** 경로가 있으면 파일을 3초 안에 읽는지 검사한다

#### Scenario: 멈춘 NFS

- **WHEN** probe 파일 읽기가 3초 안에 끝나지 않는다
- **THEN** `failing`이고 오류는 `<디렉터리> is not responding`이다
- **AND** 그 읽기가 끝날 때까지 새 읽기를 띄우지 않는다

#### Scenario: 마운트되지 않은 NFS 풀

- **WHEN** NFS 풀이 마운트되지 않은 노드가 그 풀을 잰다
- **THEN** `failing`이고 오류는 `nfs pool is not mounted`다

#### Scenario: multipath 경로 일부가 끊긴 공유 LVM

- **GIVEN** VG의 PV 아래 경로 넷 가운데 둘이 돈다
- **WHEN** 노드가 그 풀을 잰다
- **THEN** `degraded`이고 오류는 `2 of 4 paths running`이며, 하나도 돌지 않으면 `failing`이다
- **AND** 풀에 iSCSI 타깃이 적혀 있으면 로그인된 세션이 없을 때도 `failing`이고, PV 목록을 한 번도 읽지 못했으면 `unknown`이다

#### Scenario: 커널이 NVMe 경로를 하나로 묶는다

- **GIVEN** 유일한 PV `/dev/nvme0n1`의 서브시스템에서 `nvme0`은 `live`, `nvme1`은 `connecting`이다
- **WHEN** 노드가 그 공유 LVM 풀을 잰다
- **THEN** 컨트롤러 둘 중 하나만 살아 있어 `degraded`이고 오류는 `1 of 2 paths running`이다
- **AND** 이름이 `nvme0n1`인 네임스페이스는 경로로 더 세지 않는다

#### Scenario: RBD 풀에 probe 객체가 없다

- **WHEN** `rados stat`이 객체가 없다고 답한다
- **THEN** OSD가 답한 것이므로 `ok`다(`rados`가 없으면 `unknown`)

#### Scenario: 마운트가 사라진 공유 디렉터리

- **GIVEN** `shared`로 표시한 디렉터리 풀의 마운트가 사라져 빈 마운트 지점만 남았다
- **WHEN** 노드가 그 풀을 잰다
- **THEN** 마운트 여부는 NFS·CephFS 풀에서만 보므로 마운트 지점에 probe 파일을 만들고 `ok`다
- **AND** probe 파일이 없고 만들 수도 없는 읽기 전용 디렉터리는 `failing`이다

### Requirement: 클러스터 링크마다 자동 검사를 스스로 만든다

노드는 클러스터 링크마다 그 주소를 가진 인터페이스의 링크를 보는 자동 검사 `cluster-link-1`, `cluster-link-2` …를 리소스 없이 보고하고, 리더는
그 실패에 경고만 하며, API는 `cluster-link-`로 시작하는 이름의 검사를 400으로 거절해야 한다(SHALL).

#### Scenario: 클러스터 링크가 끊긴다

- **GIVEN** 전원 끄기 설정이 있는 노드가 `cluster-link-1`을 10초 넘게 `failing`으로 보고한다
- **WHEN** 리더가 그 보고를 본다
- **THEN** 대응이 `warn`인 기록 Task `ha-check` 하나만 생기고 전원을 끄지 않는다

#### Scenario: 인터페이스가 주소를 잃는다

- **GIVEN** `cluster-link-1`이 한 번 `eno1`과 짝지어졌다
- **WHEN** `eno1`이 그 주소를 잃는다
- **THEN** `eno1`의 링크를 계속 검사한다(짝지은 적이 없으면 `unknown`)

### Requirement: 리더는 grace가 지난 실패에 대응하고 기록한다

리더는 살아 있는 노드가 `failing`으로 보고한 검사가 자기 시계로 `grace_secs` 이상 이어지면 `on_fail`대로 대응하고, 끝난 상태의 기록 Task
`ha-check`를 남겨야 한다(SHALL).

#### Scenario: 경고 검사

- **GIVEN** `management` 검사 `mgmt`가 노드 `n1`에서 grace를 넘겨 실패한다
- **WHEN** 리더가 그 실패를 본다
- **THEN** 대상이 `n1`이고 `action`이 `warn`, `detail`이 노드가 보낸 오류인 `succeeded` Task 하나가 생긴다
- **AND** 실패가 이어지는 동안 더 만들지 않고, 회복한 뒤 다시 grace를 넘겨 실패하면 하나 더 만든다

#### Scenario: 리더가 바뀐다

- **WHEN** 새 임기의 리더가 이어지는 실패를 본다
- **THEN** grace를 처음부터 다시 잰다

#### Scenario: 노드 장애를 복구하는 중이다

- **WHEN** 같은 틱에 복구할 죽은 노드가 있다
- **THEN** 그 틱에는 검사에 대응하지 않는다

#### Scenario: 대응마다 남는 기록의 수

- **WHEN** 실패가 grace를 넘겨 이어진다
- **THEN** `warn`과 `fence`는 실패마다 한 번만 대응하고 기록 Task도 하나다
- **AND** `migrate`와 `restart_elsewhere`는 틱마다 옮길 VM을 다시 보며, 첫 대응에 하나(영향받는 HA VM이 없으면 `vms`가 비었다), 그 뒤로 VM을 새로
  옮기거나 끄기를 요청한 틱마다 하나씩 더 남긴다

### Requirement: 과반이 실패하면 공유 장비 문제로 보고 경고만 한다

리더는 같은 검사를 `ok`·`degraded`·`failing`으로 보고한 살아 있는 노드의 과반이 실패하면, 대상 하나짜리 검사와 대응이 `warn`이 아니고 관찰 모드가
아닌 트리 검사에서는 어느 노드에도 대응하지 않고 기록 Task 하나만 남겨야 한다(SHALL).

#### Scenario: 세 노드 가운데 둘

- **GIVEN** `on_fail`이 `fence`인 검사가 세 노드 가운데 둘에서 실패한다
- **WHEN** grace가 지난다
- **THEN** `failing on 2 of 3 nodes; treating it as a shared failure`인 기록 Task 하나만 생기고 아무 노드도 끄지 않는다

#### Scenario: 과반이 아니게 된다

- **WHEN** 둘 가운데 하나가 회복한다
- **THEN** 남은 노드의 grace를 처음부터 다시 잰 뒤 대응한다

#### Scenario: 과반을 세는 법

- **WHEN** 리더가 검사의 실패가 과반인지 센다
- **THEN** 네 노드 가운데 둘은 과반이 아니고, `unknown`은 세지 않으며, 보고한 노드가 하나면 늘 과반이다

### Requirement: 그 노드에서 검사가 영향을 주는 HA VM에만 대응한다

리더는 그 노드에서 켜기로 된 VM 중 이중화가 소유권을 정하는 VM을 먼저 제외한 뒤, 검사의 영향을 받는 HA VM에만 `migrate`나 `restart_elsewhere`로
대응하고 영향받는 비HA VM은 수만 기록 Task의 `detail`에 적어야 한다(SHALL).

#### Scenario: 스토리지 역할

- **WHEN** `storage` 역할의 검사가 실패한다
- **THEN** `pool` 대상은 그 풀에, `link`·`ping` 대상은 공유 풀에 디스크가 있는 VM에 영향을 준다

#### Scenario: VM 네트워크 역할

- **WHEN** `vm` 역할의 검사가 실패한다
- **THEN** `link`와 `via`가 있는 `ping`은 NIC의 브리지가 그 인터페이스 자신이거나 `master`를 따라 올라간 브리지인 VM에, 그 사슬이 노드의
  언더레이 주소를 가졌으면 VXLAN 네트워크의 VM에도 영향을 준다
- **AND** `via`가 없는 `ping`은 NIC가 있는 모든 VM에 영향을 준다

#### Scenario: HA가 아닌 VM이 함께 있다

- **GIVEN** 영향받는 VM 가운데 하나가 HA가 아니다
- **WHEN** 리더가 `migrate`로 대응한다
- **THEN** 그 VM은 그대로 두고 `detail`이 `; also affects 1 VMs without HA`로 끝난다

#### Scenario: 노드 역할과 트리

- **WHEN** 역할 `node`·`management`의 검사나 트리 검사가 실패한다
- **THEN** `node`·`management`는 앞선 조건을 통과한 모든 VM에 영향을 준다
- **AND** 트리는 그중 링크·핑·풀 잎 하나라도 영향을 주는 VM에, 그런 잎이 없으면 앞선 조건을 통과한 모든 VM에 영향을 준다

#### Scenario: 이중화가 소유권을 정하는 VM

- **GIVEN** `db`의 `status.ft.state.kind`는 `protected`이고 `web`은 보호가 끝났어도 합칠 쓰기(`status.ft.overlay`)가 남아 있다
- **WHEN** 그 노드의 `node` 또는 `management` 검사가 실패한다
- **THEN** 역할을 따지기 전에 두 VM을 모두 제외하므로 옮기거나 다른 노드에서 다시 켜도록 요청하지 않는다
- **AND** HA가 꺼진 VM이라도 이 조건에 해당하면 `detail`의 비HA VM 수에 넣지 않는다

### Requirement: 옮기기 대응은 막는 검사가 없는 노드로 라이브 마이그레이션한다

리더는 `migrate` 대응에서 영향받는 켜진 HA VM을 이름 순으로, 리스가 살아 있고 그 VM을 막는 검사가 실패하지 않은 다른 노드로 라이브 마이그레이션하되
원본 노드마다 진행 중인 것이 `ha_start_concurrency`개를 넘지 않게 해야 한다(SHALL).

#### Scenario: VM 셋과 동시 시작 둘

- **GIVEN** 동시 시작 수가 2이고, 메모리가 가장 많은 노드에서도 같은 검사가 실패한다
- **WHEN** 영향받는 HA VM이 셋인 노드의 검사가 grace를 넘겨 실패한다
- **THEN** 이름이 앞선 두 VM만 검사가 통과한 노드로 옮기는 Task를 만들고, 셋째는 앞의 것이 끝나면 옮긴다
- **AND** 옮긴 VM의 `status.ha`에 옮긴 때(`relocations`)와 떠난 노드(`relocated_from`)를 적는다

#### Scenario: 너무 자주 옮긴 VM

- **GIVEN** VM이 옮기기 창 안에서 이미 `max_relocate`번 옮겼다
- **WHEN** 그 VM에 영향을 주는 검사 `vmnet`이 실패한다
- **THEN** 옮기지 않고 `status.ha.error`에 `HA check vmnet failed; not moving the VM: gave up after 1 relocations`를 적는다

#### Scenario: 거절된 마이그레이션

- **WHEN** 마이그레이션 시작이 거절된다
- **THEN** 그 VM은 60초 뒤에 다시 해 본다

### Requirement: 다른 노드에서 다시 켜기는 받을 노드가 있는 VM에만 끄기를 요청한다

리더는 `restart_elsewhere` 대응에서 받을 노드가 있고 `max_relocate`에 닿지 않은 영향받는 HA VM에만 끄기 요청 `status.ha.evict`를 쓰고, 노드가 끈
뒤 다른 노드에서 다시 켜야 한다(SHALL).

#### Scenario: 스토리지 풀 경로가 끊긴다

- **GIVEN** 풀 `nas`의 검사가 노드 `src`에서만 grace를 넘겨 실패하고 HA VM `on-nas`의 디스크가 그 풀에 있다
- **WHEN** 리더가 그 실패에 대응한다
- **THEN** 리더가 `evict`에 `from`(`src`), `check`(`nas`), `reason`(`HA check nas failed: …`)을 적는다
- **AND** `src`가 VM을 끄고 나서야 검사가 통과한 노드로 옮겨 켜고, 옮긴 기록을 하나 더한다

#### Scenario: 받을 노드가 없다

- **GIVEN** 다른 노드가 모두 그 VM을 막는 다른 검사에 실패한다
- **WHEN** 리더가 `restart_elsewhere`로 대응한다
- **THEN** VM을 끄지 않고 기록 Task도 쓰지 않으며, 받을 노드가 생기면 그때 요청한다

#### Scenario: 요청이 있는 동안의 사용자 마이그레이션

- **WHEN** `evict`가 있는 VM을 마이그레이션한다
- **THEN** 409 `vm_busy`(`the VM is being restarted elsewhere by an HA check`)다

#### Scenario: 자주 옮긴 VM의 검사가 회복한다

- **GIVEN** `max_relocate`에 닿아 끄지 않고 `status.ha.error`만 적은 VM이 있다
- **WHEN** 그 검사가 회복한다
- **THEN** 리더가 그 오류를 지운다

### Requirement: 노드는 끄기 요청을 받으면 디스크를 놓은 뒤에 VM을 넘긴다

노드는 켜기로 된 HA VM에 자기 노드를 가리키는 `status.ha.evict`가 있고 이중화가 소유권을 정하지 않을 때만 QEMU를 SIGKILL로 끝내고 파일 디스크의 쓰기를
내보내고 디스크 볼륨을 끈 뒤 요청을 지우며 `relocate_from`을 기록해야 한다(SHALL).

#### Scenario: VM을 껐다

- **WHEN** 노드가 요청을 받아 VM을 끄고 디스크를 놓았다
- **THEN** VM의 phase는 `failed`, `last_error`는 `HA check stor failed on this node; restarting elsewhere`이고 `evict`는 없다
- **AND** 크래시로 세지 않고 원하는 상태는 켜기 그대로다

#### Scenario: 끄거나 디스크를 놓지 못한다

- **WHEN** QEMU가 끝나지 않거나 내보내기(5초)나 볼륨 끄기가 실패한다
- **THEN** 요청을 남긴 채 `last_error`에 까닭을 적고 다시 해 본다

#### Scenario: 지난 요청

- **WHEN** 요청이 다른 노드에 온 것이거나 VM을 끄기로 했거나 HA를 껐다
- **THEN** VM을 끄지 않고 요청만 지운다

#### Scenario: 끄기 요청을 처리할 때 이중화가 소유권을 정한다

- **GIVEN** 이 노드에 `status.ha.evict`가 남아 있다
- **WHEN** 노드가 요청을 처리하려는데 `status.ft.state.kind`가 `protected`이거나 `status.ft.overlay`가 남아 있다
- **THEN** 지난 요청으로 보아 `evict`만 지우고, 이 요청으로 QEMU를 끄거나 디스크를 놓거나 `relocate_from`을 새로 적지 않는다

### Requirement: 거두지 않은 끄기 요청은 까닭을 다시 보고 전원 끄기로 넘긴다

리더는 노드가 20초 안에 거두지 않은 끄기 요청을, 관찰 모드가 아닌 켜진 검사가 아직 그 노드에서 실패하고 과반의 실패가 아니며 대응이
`restart_elsewhere` 그대로면 임기 안에서 노드마다 한 번 전원 끄기로 넘기고, 아니면 요청을 거둬야 한다(SHALL).

#### Scenario: 전원 끄기 설정이 있는 노드

- **GIVEN** 노드가 VM `a`와 `a2`의 요청을 20초 동안 거두지 않았고 그 노드의 전원 끄기 설정이 있다
- **WHEN** 리더가 지난 요청을 다시 본다
- **THEN** 전원 끄기를 한 번 요청하고 기록 Task 하나에 `the node did not stop VMs a, a2 within 20s; requested a power-off of the node`를 적는다

#### Scenario: 전원 끄기 설정이 없는 노드

- **WHEN** 전원 끄기 설정이 없는 노드가 20초 안에 요청을 거두지 않는다
- **THEN** `the node did not stop the VM and has no power fencing; leaving it`인 실패 기록 Task만 남기고, 노드가 나중에 끄면 그때 옮긴다

#### Scenario: 까닭이 사라졌다

- **WHEN** 검사가 회복했거나 공유 실패로 바뀌었거나, 검사를 지웠거나 대응을 `warn`으로 바꿨다
- **THEN** 전원을 끄지 않고 요청을 거두며 VM은 그 노드에서 그대로 돈다(이미 넘긴 요청도 같다)

#### Scenario: 얼린 노드와 유지보수 노드

- **GIVEN** 20초가 지났고 까닭도 그대로인데, 그 노드가 호스트 종료 정책으로 얼렸거나 유지보수 중이다
- **WHEN** 리더가 지난 요청을 다시 본다
- **THEN** 전원을 끄지 않고 요청을 남긴 채 틱마다 다시 보며, 풀린 뒤에도 까닭이 그대로면 그때 넘긴다

#### Scenario: 리더 자신이거나 리더가 바뀌었다

- **WHEN** 전원 끄기 설정이 있는 리더 자신이 20초 안에 요청을 거두지 않는다
- **THEN** 끄지 않고 `… within 20s; the node is the leader and cannot power itself off`인 실패 기록 Task를 남긴다
- **AND** 새 임기의 리더는 남은 요청을 이어받아 20초를 처음부터 다시 잰다

### Requirement: 전원 끄기 대응은 전원 끄기 설정이 있는 다른 노드에만 요청한다

리더는 `fence` 대응에서 대상 노드가 자기가 아니고 노드의 전원 끄기 설정이 있을 때만 그 노드의 전원 끄기를 요청하고, 아니면 까닭을 적은 기록 Task만
남겨야 한다(SHALL).

#### Scenario: 끌 수 있는 노드

- **GIVEN** 네 노드 가운데 한 노드가 `fence` 검사 `mgmt`에 실패하고 전원 끄기 설정이 있다
- **WHEN** grace가 지난다
- **THEN** 한 번 끄고, 꺼짐을 확인하면 그 노드의 HA VM을 노드 장애처럼 복구한다
- **AND** 기록 Task의 `vms`는 그 노드의 HA VM이고 `detail`은 `…; requested a power-off of the node`다

#### Scenario: 전원 끄기 설정이 없다

- **WHEN** 전원 끄기 설정이 없는 노드가 `fence` 검사에 grace를 넘겨 실패한다
- **THEN** `failed`인 기록 Task에 `…; no power fencing configured`를 적고 VM은 그대로다

#### Scenario: 리더 자신이 실패한다

- **GIVEN** 리더인 노드에 전원 끄기 설정이 있다
- **WHEN** 그 노드가 `fence` 검사에 grace를 넘겨 실패한다
- **THEN** 끄지 않고 `…; the node is the leader and cannot power itself off`를 적는다(대상 하나짜리 검사는 `failed`, 트리 검사는 경고)
- **AND** 설정이 없으면 대상 하나짜리 검사는 `…; no power fencing configured`를, 트리 검사는 같은 글을 적는다

### Requirement: 검사가 실패한 노드로는 영향받는 VM을 옮기지 않는다

리더는 노드 장애 복구·재시작 옮기기·되돌아가기·검사 대응의 대상을 고를 때, 켜진 `storage`·`vm` 역할의 관찰 모드가 아닌 검사가 `failing`이고 그 검사가
그 VM에 영향을 주는 노드를 grace·과반과 상관없이 빼야 한다(SHALL).

#### Scenario: 스토리지 경로가 끊긴 노드

- **GIVEN** 죽은 노드의 HA VM의 디스크가 풀 `nas`에 있고, 메모리가 넉넉한 노드가 `nas` 검사에 실패한다
- **WHEN** 리더가 그 VM을 복구할 노드를 고른다
- **THEN** 그 노드를 빼고 다른 노드에서 복구한다

#### Scenario: 막지 않는 보고

- **WHEN** 리더가 VM을 받을 노드를 고른다
- **THEN** 보고가 없는 노드, `unknown`·`degraded`, `management` 역할의 실패, 그 VM에 영향을 주지 않는 검사는 막지 않는다

### Requirement: CLI는 준 값만 바꾸고 조건을 식으로 받는다

CLI의 `ha-check`는 `ha-check list`·`ha-check get`·`ha-check create`·`ha-check delete`로 같은 API를 부르고, `ha-check set`은 읽은
검사에서 준 값만 바꿔 읽은 리비전으로 저장하며, `--when`은 `power_off or (link(bond0) and pool(nas))` 같은 식을 트리로 바꿔야 한다(SHALL).

#### Scenario: 준 값만 바꾼다

- **WHEN** `ha-check set vmnet --grace 20`을 부른다
- **THEN** 나머지 칸이 그대로인 스펙을 읽은 `If-Match`로 `PUT`한다

#### Scenario: 대상을 트리로 바꾸고 관찰을 끝낸다

- **WHEN** 대상 하나짜리 검사에 `--when 식 --observe`를, 그 뒤 `--act`를 준다
- **THEN** 앞은 `target`을 지우고 `when`과 `observe: true`를 쓰고, 뒤는 `observe`를 지운다
- **AND** 트리 검사에 `--link eth1`을 주면 `when`과 `observe`를 지우고 대상을 쓴다

#### Scenario: 틀린 식

- **WHEN** `--when hw.cpu`를 준다
- **THEN** 요청을 보내지 않고 자리(`at column 4`)와 함께 오류로 끝난다

#### Scenario: 노드의 결과

- **WHEN** `node checks node1`을 부른다
- **THEN** 그 노드의 `status.checks`를 이름·상태·시작한 때·오류의 표로 보인다(`node checks`는 트리 검사를 `unknown`으로 보인다)

#### Scenario: 목록의 표시

- **WHEN** `ha-check list`를 부른다
- **THEN** `on_fail`이 없는 `storage` 검사의 대응은 역할의 기본인 `restart_elsewhere`로 보인다
- **AND** 트리 검사의 대상은 `when:power_off or (link(bond0) and pool(ceph-rbd))`처럼 식으로, 관찰 모드의 대응은 `fence (observe)`처럼 보인다

### Requirement: 웹은 대상 하나짜리 검사를 목록에서 고치고 트리 검사는 편집기로 보낸다

웹의 `/ha-checks`는 바꿀 권한이 있는 사람에게만 만들기·편집·삭제를 보이고, 대상 하나짜리 검사는 그 화면의 작성기로 만들고 고치며, 트리 검사의
편집은 편집기로 보내야 한다(SHALL).

#### Scenario: 비활성화한 검사

- **WHEN** 목록에 `enabled=false`인 검사와 값이 생략된 검사가 있다
- **THEN** 앞의 상태 칩에는 검사로 장애를 감지하거나 대응하지 않는다는 설명을 붙이고 뒤의 검사는 활성으로 표시한다

#### Scenario: 저장하기 전에 지금 실패하는 노드를 본다

- **GIVEN** 모든 노드가 `rule-builder`를 안다
- **WHEN** 작성기에서 링크 `bond0`을 대상으로 정한다
- **THEN** 같은 대상을 잎 하나인 트리와 대응 `warn`으로 바꿔 `POST /ha-checks/-preview`에 묻고, 참인 노드가 있으면 그 이름과 함께 지금 실패한다고 알린다

#### Scenario: 고쳐서 저장한다

- **WHEN** 대상 하나짜리 검사를 고쳐 저장한다
- **THEN** 읽은 리비전을 `If-Match`로 `PUT`하고, 바꾼 것이 없으면 보내지 않는다

#### Scenario: 트리 검사의 편집

- **WHEN** 트리 검사 `rack`의 편집을 고른다
- **THEN** 작성기 대신 `/ha-checks/rack`으로 간다

#### Scenario: 트리를 모르는 노드가 있다

- **GIVEN** `rule-builder`를 모르는 노드가 있다
- **WHEN** 관리자가 `/ha-checks`를 연다
- **THEN** 여러 조건으로 만들기는 보이지 않고 대상 하나짜리 검사 만들기는 보인다

#### Scenario: 읽기만 하는 사람

- **WHEN** 운영자가 `/ha-checks`를 연다
- **THEN** 목록은 보이고 만들기·편집 단추는 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 클러스터를 읽는 사람은 보고 관리자만 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ha_checks.rs::create_ha_check` `crates/orbivisor-api/src/ha_checks.rs::update_ha_check` `crates/orbivisor-api/src/ha_checks.rs::delete_ha_check` `crates/orbivisor-api/src/resources.rs::list_ha_checks` `crates/orbivisor-api/src/resources.rs::get_ha_check` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/ha_checks.rs::admins_manage_ha_checks_and_others_read` | 시험 |
| 형식과 한도를 어긴 검사는 받지 않는다 | `crates/orbivisor-types/src/ha_check.rs::HaCheckSpec` `crates/orbivisor-types/src/ha_check.rs::MAX_HA_CHECKS` `crates/orbivisor-api/src/ha_checks.rs::check` | `crates/orbivisor-types/src/ha_check.rs::validates_the_spec` `crates/orbivisor-types/src/ha_check.rs::when_checks` `crates/orbivisor-api/tests/ha_checks.rs::invalid_checks_are_rejected` `crates/orbivisor-api/tests/ha_checks.rs::at_most_64_checks` | 시험 |
| 역할이 기본 대응과 허용하는 대응을 정한다 | `crates/orbivisor-types/src/ha_check.rs::default_action` `crates/orbivisor-types/src/ha_check.rs::allows` | `crates/orbivisor-types/src/ha_check.rs::action_defaults_to_the_roles_action` `crates/orbivisor-types/src/ha_check.rs::validates_the_spec` `crates/orbivisor-types/src/ha_check.rs::when_checks` | 시험 |
| 검사가 가리키는 노드와 공유 풀이 있어야 한다 | `crates/orbivisor-api/src/ha_checks.rs::check` `crates/orbivisor-types/src/ha_check.rs::pools` | `crates/orbivisor-api/tests/ha_checks.rs::invalid_checks_are_rejected` `crates/orbivisor-api/tests/ha_checks.rs::when_checks_are_validated_with_the_fencing_safety_rules` | 시험 |
| 모든 노드가 기능을 알 때만 만들고 대응한다 | `crates/orbivisor-api/src/ha_checks.rs::check` `crates/orbivisor-api/src/ha_health.rs::decide` `crates/orbivisor-api/src/ha_health.rs::record_check` `crates/orbivisor-types/src/node.rs::HA_CHECKS` `crates/orbivisor-api/src/ha_health.rs::record_observe` | `crates/orbivisor-api/tests/ha_checks.rs::checks_wait_for_all_nodes` `crates/orbivisor-api/tests/ha_checks.rs::when_checks_are_validated_with_the_fencing_safety_rules` `crates/orbivisor-api/tests/ha.rs::an_old_node_keeps_failing_checks_from_acting` `crates/orbivisor-api/src/ha_health.rs::trees_only_warn_until_every_node_knows_them` | 시험 |
| 노드는 5초마다 재서 리스 갱신에 싣는다 | `crates/orbivisord/src/checks.rs::run_once` `crates/orbivisord/src/checks.rs::CHECK_INTERVAL` `crates/orbivisor-types/src/ha_check.rs::target_for` `crates/orbivisor-types/src/ha_check.rs::truncate_error` `crates/orbivisor-cluster/src/lease.rs::MAX_LEASE_CHECKS` | `crates/orbivisor-cluster/tests/lease.rs::renewals_carry_the_nodes_check_results` `crates/orbivisord/src/checks.rs::a_link_check_fails_when_the_carrier_drops` `crates/orbivisord/src/checks.rs::node_overrides_are_used_and_disabled_checks_are_skipped` `crates/orbivisor-types/src/ha_check.rs::reports_skip_empty_fields_and_cut_long_errors` | 시험 |
| 링크는 carrier와 본딩 포트와 브리지 업링크로 본다 | `crates/orbivisor-driver/src/hostcheck.rs::link_state` `crates/orbivisor-driver/src/hostcheck.rs::bridge_uplinks` | `crates/orbivisor-driver/src/hostcheck.rs::plain_links` `crates/orbivisor-driver/src/hostcheck.rs::active_backup_bond` `crates/orbivisor-driver/src/hostcheck.rs::bridges_are_judged_by_their_uplinks` | 시험 (실기 미확인) |
| 없는 인터페이스는 본 적이 있을 때만 실패다 | `crates/orbivisord/src/checks.rs::missing_iface` | `crates/orbivisord/src/checks.rs::a_missing_interface_fails_only_after_it_was_seen` `crates/orbivisord/src/checks.rs::a_missing_ping_interface_is_unknown_until_it_was_seen` `crates/orbivisord/src/checks.rs::interfaces_recorded_before_a_restart_count_as_seen` | 시험 |
| 핑은 답한 주소가 모자랄 때만 실패다 | `crates/orbivisord/src/checks.rs::evaluate` `crates/orbivisor-driver/src/hostcheck.rs::ping` | `crates/orbivisord/src/checks.rs::ping_checks_need_enough_answers` | 시험 |
| 풀 경로는 풀 종류마다 실제로 읽어 본다 | `crates/orbivisord/src/checks.rs::pool_pending` `crates/orbivisord/src/checks.rs::lvm_shared` `crates/orbivisor-driver/src/hostcheck.rs::probe_dir` `crates/orbivisor-driver/src/hostcheck.rs::pv_paths` `crates/orbivisor-driver/src/hostcheck.rs::nvme_paths` `crates/orbivisor-driver/src/hostcheck.rs::rados_result` `crates/orbivisor-driver/src/mounts.rs::is_pool_mounted` | `crates/orbivisord/src/checks.rs::pool_checks_probe_the_pool_directory` `crates/orbivisord/src/checks.rs::an_unmounted_nfs_pool_fails` `crates/orbivisor-driver/src/hostcheck.rs::multipath_paths` `crates/orbivisor-driver/src/hostcheck.rs::native_nvme_multipath_counts_controllers` `crates/orbivisor-driver/src/hostcheck.rs::rados_arguments_and_results` `crates/orbivisor-driver/src/mounts.rs::finds_cephfs_mounts_and_their_cluster` | 시험 (실기 미확인) |
| 클러스터 링크마다 자동 검사를 스스로 만든다 | `crates/orbivisord/src/checks.rs::auto_checks` `crates/orbivisord/src/checks.rs::remember_auto` `crates/orbivisor-api/src/ha_health.rs::rule` `crates/orbivisor-types/src/ha_check.rs::AUTO_PREFIX` | `crates/orbivisord/src/checks.rs::auto_checks_follow_the_cluster_links` `crates/orbivisord/src/checks.rs::auto_checks_keep_the_interface_that_lost_its_address` `crates/orbivisor-api/tests/ha.rs::a_failing_cluster_link_only_warns` `crates/orbivisor-api/tests/ha_checks.rs::invalid_checks_are_rejected` | 시험 |
| 리더는 grace가 지난 실패에 대응하고 기록한다 | `crates/orbivisor-api/src/ha_health.rs::observe` `crates/orbivisor-api/src/ha_health.rs::decide` `crates/orbivisor-api/src/ha_health.rs::record_check` `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/ha_health.rs::migrate` `crates/orbivisor-api/src/ha_health.rs::restart_elsewhere` | `crates/orbivisor-api/tests/ha.rs::a_failing_check_warns_once_after_its_grace` `crates/orbivisor-api/src/ha_health.rs::grace_restarts_on_a_new_term_and_after_recovery` | 시험 |
| 과반이 실패하면 공유 장비 문제로 보고 경고만 한다 | `crates/orbivisor-api/src/ha_health.rs::shared` `crates/orbivisor-api/src/ha_health.rs::tally` `crates/orbivisor-api/src/ha_health.rs::observe` `crates/orbivisor-types/src/ha_check/tree.rs::decide` | `crates/orbivisor-api/tests/ha.rs::a_check_failing_on_most_nodes_only_warns` `crates/orbivisor-api/src/ha_health.rs::a_failure_on_most_reporting_nodes_is_shared_and_unknown_does_not_count` `crates/orbivisor-api/src/ha_health.rs::a_shared_failure_that_ends_restarts_the_grace_of_the_rest` `crates/orbivisor-api/src/ha_health.rs::a_tree_true_on_most_nodes_only_warns` | 시험 |
| 그 노드에서 검사가 영향을 주는 HA VM에만 대응한다 | `crates/orbivisor-api/src/ha_health.rs::affects` `crates/orbivisor-api/src/ha_health.rs::affected` `crates/orbivisor-api/src/ha_health.rs::bridges_behind` `crates/orbivisor-api/src/ha_health.rs::decide` `crates/orbivisor-api/src/ha_health.rs::decide_tree` `crates/orbivisor-api/src/ha_health.rs::react` `crates/orbivisor-types/src/ft.rs::ft_decides` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-api/src/ha_health.rs::storage_checks_affect_vms_with_disks_on_the_pool_or_on_shared_pools` `crates/orbivisor-api/src/ha_health.rs::vm_checks_follow_masters_to_bridges_and_the_underlay_to_vxlan` `crates/orbivisor-api/tests/ha.rs::a_vm_network_check_migrates_the_ha_vms_on_its_bridge` `crates/orbivisor-api/src/ha_health.rs::a_node_override_target_is_used_for_that_node` | 시험 |
| 옮기기 대응은 막는 검사가 없는 노드로 라이브 마이그레이션한다 | `crates/orbivisor-api/src/ha_health.rs::migrate` `crates/orbivisor-api/src/ha_health.rs::relocated_too_often` `crates/orbivisor-api/src/ha_health.rs::count_relocation` `crates/orbivisor-api/src/ha_health.rs::MIGRATE_RETRY` `crates/orbivisor-api/src/ha_health.rs::blocks` | `crates/orbivisor-api/tests/ha.rs::a_vm_network_check_migrates_the_ha_vms_on_its_bridge` | 시험 |
| 다른 노드에서 다시 켜기는 받을 노드가 있는 VM에만 끄기를 요청한다 | `crates/orbivisor-api/src/ha_health.rs::restart_elsewhere` `crates/orbivisor-api/src/ha_health.rs::clear_check_errors` `crates/orbivisor-api/src/vms.rs::start_migration` | `crates/orbivisor-api/tests/ha.rs::a_failing_storage_check_restarts_the_ha_vms_of_its_pool_elsewhere` `crates/orbivisor-api/tests/ha.rs::restart_elsewhere_needs_a_node_that_can_take_the_vm` `crates/orbivisor-api/tests/migrate.rs::a_vm_being_restarted_elsewhere_by_an_ha_check_is_busy` `crates/orbivisord/tests/ha.rs::a_failing_storage_check_restarts_the_ha_vm_on_another_node` | 시험 |
| 노드는 끄기 요청을 받으면 디스크를 놓은 뒤에 VM을 넘긴다 | `crates/orbivisor-reconciler/src/worker.rs::evict` `crates/orbivisor-reconciler/src/worker.rs::drop_stale_evict` `crates/orbivisor-types/src/ft.rs::ft_decides` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-reconciler/tests/ha.rs::an_evicted_ha_vm_is_killed_and_handed_back_to_the_leader` `crates/orbivisor-reconciler/tests/ha.rs::killing_an_evicted_vm_is_not_counted_as_a_crash` `crates/orbivisor-reconciler/tests/ha.rs::an_evicted_vm_releases_its_disks_before_it_is_handed_back` `crates/orbivisor-reconciler/tests/ha.rs::an_evicted_vm_flushes_its_disks_before_it_is_handed_back` `crates/orbivisor-reconciler/tests/ha.rs::stale_evict_requests_are_dropped_without_killing` `crates/orbivisor-reconciler/tests/ha.rs::an_unkillable_vm_keeps_the_evict_request_and_is_retried` `crates/orbivisor-reconciler/tests/ha.rs::an_evict_request_does_not_stop_a_protected_vm` | 시험 |
| 거두지 않은 끄기 요청은 까닭을 다시 보고 전원 끄기로 넘긴다 | `crates/orbivisor-api/src/ha_health.rs::follow_evictions` `crates/orbivisor-api/src/ha_health.rs::escalate` `crates/orbivisor-api/src/ha_health.rs::withdraw` `crates/orbivisor-api/src/ha_health.rs::still_failing` `crates/orbivisor-api/src/ha_health.rs::EVICT_TIMEOUT` | `crates/orbivisor-api/tests/ha.rs::a_node_that_does_not_stop_the_vm_is_powered_off_or_left_alone` `crates/orbivisor-api/tests/ha.rs::an_evict_request_whose_reason_is_gone_is_withdrawn_instead_of_powering_off` `crates/orbivisor-api/tests/ha.rs::escalated_requests_are_escalated_once_per_node_and_withdrawn_on_recovery` | 시험 |
| 전원 끄기 대응은 전원 끄기 설정이 있는 다른 노드에만 요청한다 | `crates/orbivisor-api/src/ha_health.rs::fence` `crates/orbivisor-api/src/ha.rs::fence_power` | `crates/orbivisor-api/tests/ha.rs::a_fence_check_powers_off_the_node_or_records_that_it_cannot` `crates/orbivisor-api/src/ha_health.rs::the_leader_is_never_powered_off_by_a_tree` | 시험 |
| 검사가 실패한 노드로는 영향받는 VM을 옮기지 않는다 | `crates/orbivisor-api/src/ha_health.rs::blocks` | `crates/orbivisor-api/src/ha_health.rs::only_failing_storage_and_vm_checks_that_affect_the_vm_block_a_node` `crates/orbivisor-api/tests/ha.rs::recovery_avoids_a_node_failing_a_storage_check` `crates/orbivisor-api/tests/ha.rs::relocation_and_failback_avoid_a_node_failing_a_storage_check` | 시험 |
| CLI는 준 값만 바꾸고 조건을 식으로 받는다 | `crates/orbivisorctl/src/cli.rs::ha_check` `crates/orbivisorctl/src/cli.rs::ha_check_set_spec` `crates/orbivisorctl/src/cli.rs::parse_when` `crates/orbivisor-types/src/ha_check/expr.rs::parse` `crates/orbivisorctl/src/cli.rs::ha_check_row` | `crates/orbivisorctl/src/cli.rs::ha_check_set_changes_only_what_is_given` `crates/orbivisorctl/src/cli.rs::ha_check_when_builds_the_tree` `crates/orbivisorctl/src/cli.rs::ha_check_create_and_set_send_the_spec` `crates/orbivisorctl/src/cli.rs::node_checks_rows` `crates/orbivisorctl/src/cli.rs::ha_check_rows` | 시험 |
| 웹은 대상 하나짜리 검사를 목록에서 고치고 트리 검사는 편집기로 보낸다 | `web/src/ha-checks/HaChecksPage.tsx::HaChecksPage` `web/src/ha-checks/create/check.ts::previewBody` `web/src/ha-checks/create/check.ts::previewProblems` `web/src/ha-checks/checks.ts::useRuleBuilderMissing` `web/src/stateHints/stateHint.tsx::stateHint` `web/src/stateHints/i18n/ko.json` | `web/src/ha-checks/HaChecksPage.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — Q-2028의 경로·종류 판정을 확인했다. 같은 종류 안에서 실제 원격 저장소의 동일성까지 보장하지는 않는다.

- [Q-2028 이전 재현](../../reviews/419a61f6/reproduction.md#q-2028) 당시의 경로 합집합 판정은 사라졌다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §8.2와 계획 52가 대상 하나짜리 검사, 노드 검사기, 리더의 대응과 끄기 요청
    `ha.evict`, 기능 `ha-checks`를 만들었다.
  - 설계 `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md` §8과 계획 82가 조건 트리(`when`), 역할 `node`, 관찰 모드, 펜싱 안전 규칙,
    지금 평가를 더했다(기능 `rule-builder`).
  - 계획 181(`docs/superpowers/specs/2026-12-28-plan181-san-connect-design.md` §6)은 공유 LVM의 PV 경로 수에 커널 다중 경로 NVMe 컨트롤러를 반영했다.
- **실기 확인**: `docs/guide/ha.md` HA 상태 검사의 한계는 실제 본딩·LACP 어긋남, NFS 서버 멈춤, iSCSI 경로 끊기를 자동 시험 없이 손으로 확인한다고 적었다. 계획 52의 "다음 계획으로 넘길 사항"은
  본딩 포트 뽑기, LACP 어긋남, NFS 서버 멈춤, multipath 경로 끊기, NVMe, 브리지 업링크의 판정을 아직 손으로 확인하지 않았다고 적었고, 계획 75는 dummy 둘의 active-backup 본딩에서 저하와 끊김을 봤다(`docs/superpowers/plans/2026-11-26-plan75-operator-dashboard.md`).
  계획 181 §10은 커널 타깃에서 NVMe 경로 단절과 풀 경보를 확인했으나 HA 상태 검사의 판정까지 확인했다는 기록은 찾지 못했다.
  그래서 링크와 풀 경로의 판정 두 요구사항의 근거에 `(실기 미확인)`을 붙였다(대장 `U-95`·`U-115`).
- **문서와 코드의 차이**:
  - `docs/guide/ha.md` HA 상태 검사의 역할과 대상 — 역할은 `storage`·`vm`·`management` 셋이고 `pool`은 "`storage`만 쓰고" — 코드는 대상 하나짜리
    검사에도 역할 `node`를 받고 그 역할에서도 `pool`을 받는다(같은 문서의 다중 조건 절은 맞게 적었다).
  - `crates/orbivisor-api/src/declarative/kinds/ha_check.rs`의 머리 주석 — 스스로 만드는 링크 검사의 이름이 `auto-` — 코드는 `cluster-link-`다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - "끄기 요청을 처리할 때 이중화가 소유권을 정한다"에서 `overlay`만 남은 경우와 디스크 해제·`relocate_from` 생략. 보호 상태의 시험은 `evict`가 지워지고 QEMU의 PID가 같은지 본다.
  - 클러스터를 읽는 사람은 보고 관리자만 바꾼다: "읽은 리비전으로 바꾸거나 지운다"(이 API를 부르는 시험은 없고 공통 처리만 읽었다).
  - 모든 노드가 기능을 알 때만 만들고 대응한다: "트리를 모르는 노드가 남은 채 검사가 실패한다"의 관찰 모드와 대상 하나짜리 검사.
  - 풀 경로는 풀 종류마다 실제로 읽어 본다: 공유 LVM과 RBD의 판정을 검사기까지 이은 시험은 없고(드라이버 함수의 시험만 있다), "마운트가 사라진 공유 디렉터리"도 없다.
  - 리더는 grace가 지난 실패에 대응하고 기록한다: "노드 장애를 복구하는 중이다", "대응마다 남는 기록의 수"의 둘째 줄.
  - 그 노드에서 검사가 영향을 주는 HA VM에만 대응한다: "노드 역할과 트리"와 "이중화가 소유권을 정하는 VM"의 `node`·`management` 역할, `overlay` 및 비HA 수 제외. `protected`인 VM의 제외는 `vm` 역할의 링크 검사 시험이 확인한다.
  - 옮기기 대응은 막는 검사가 없는 노드로 라이브 마이그레이션한다: "거절된 마이그레이션", 셋째 VM을 앞의 것이 끝난 뒤 옮기는 것(시험은 기다리는 것까지만 본다).
  - 거두지 않은 끄기 요청은 까닭을 다시 보고 전원 끄기로 넘긴다: "얼린 노드와 유지보수 노드", "리더 자신이거나 리더가 바뀌었다".
  - 전원 끄기 대응은 전원 끄기 설정이 있는 다른 노드에만 요청한다: 대상 하나짜리 검사에서 리더 자신이 실패할 때.
  - CLI는 준 값만 바꾸고 조건을 식으로 받는다: `node checks`가 트리 검사를 `unknown`으로 보이는 것.
  - 웹은 대상 하나짜리 검사를 목록에서 고치고 트리 검사는 편집기로 보낸다: 비활성화한 검사와 "트리를 모르는 노드가 있다".
- **다루지 않는 것**:
  - 설정한 포털 수와 살아 있는 경로 수를 비교하는 풀 경보 `pool_path_down` — `san-connect`
  - 조건 트리의 한도와 안전 규칙, 지금 평가(`POST /ha-checks/-preview`), 리더의 트리 평가와 하드웨어 잎, 트리 검사의 10분 간격과 BMC가 알린 꺼짐, 관찰
    모드의 기록·요약·경보(`ha-check-observe`·`ha_check_observed`), 웹의 편집기 `/ha-checks/:name` — `ha-check-conditions`
  - HA VM의 복구 차례·동시 시작 수·재시작 옮기기와 `max_relocate`, 리스와 자기 강제 차단 — `ha-recovery`
  - 전원 끄기 설정·방법·끄는 명령과 확인·임기마다의 상한과 Task `node-power-off`, 경보 `node_power_off`의 전원 읽기 — `node-fencing`, 끊겼다 돌아오는 노드 — `ha-flap`
  - 최적 배치와 배치 미리보기가 검사에 실패한 노드를 빼는 것 — `optimal-placement`, 되돌아가기의 그룹 규칙 — `ha-groups`
  - 유지보수·노드 비우기 — `node-maintenance`, 호스트 종료 정책의 얼림 — `host-shutdown`, 장애 미리보기 — `ha-simulation`
  - 인터페이스 보고(`node interfaces`), 본딩 포트 상태와 Task `bond-degraded` — `physical-network`
  - 기능 `rule-builder` — `alert-rules`
  - 선언형 `HaCheck`의 적용 — `declarative-apply`. Terraform `orbivisor_ha_check`는 같은 매니페스트를 쓴다.
  - 복구 보류 중에 리더의 HA 틱이 모두 쉬는 것 — `cluster-restore`, 라이브 마이그레이션 자체 — `live-migration`, Task의 보관과 조회 — `tasks`, 공유 풀의 종류 — `storage-pools`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 대상 하나짜리 검사는 유지보수 노드와 얼린 노드에도 `fence`로 대응한다. 지금 동작 — 그런 노드를 빼는 것은 트리 검사와 끄기 요청을 넘기는
    길뿐이고, 요청받은 전원 끄기도 다시 보지 않는다. 의심하는 까닭 — 같은 일을 하는 두 길은 그런 노드를 끄지 않게 고쳐졌다. 앵커 —
    `crates/orbivisor-api/src/ha_health.rs::decide`, `crates/orbivisor-api/src/ha_health.rs::escalate`, `crates/orbivisor-api/src/ha.rs::fence_power`.
  - 결함 의심: 실패가 이어지는 동안 대응을 `fence`로 바꾸면 따르지 않는다. 지금 동작 — 대상 하나짜리 검사가 `warn`으로 이미 대응했으면 `on_fail`을 `fence`로
    바꿔도 그 실패가 끝날 때까지 끄지 않는다. `migrate`·`restart_elsewhere`로 바꾸면 따른다. 노드 잎으로 참인 트리 검사는 바꾸면 리비전이 달라져 잠시 모름이 되므로
    grace부터 다시 재어 새 대응을 하고, `hardware`·`power_off` 잎만으로 참인 트리는 대상 하나짜리와 같다. 의심하는 까닭 — 바꾸기 API의 설명은 진행 중인 실패를 새
    설정으로 다시 판단한다고 했다. 앵커 — `crates/orbivisor-api/src/ha_health.rs::decide`, `crates/orbivisor-api/src/ha_checks.rs::update_ha_check`.
  - 결함 의심: 역할 `node`의 `migrate` 검사는 같은 검사가 실패한 노드로도 옮긴다. 지금 동작 — 대상 거르기가 `storage`·`vm` 역할의 검사만 본다. 의심하는 까닭 —
    안내서는 `migrate`의 대상이 같은 검사가 실패하지 않은 노드라고 했고, 옮긴 곳에서 같은 까닭으로 다시 옮길 수 있다. 앵커 — `crates/orbivisor-api/src/ha_health.rs::blocks`,
    `crates/orbivisor-api/src/ha_health.rs::migrate`.
  - 결함 의심: 아무것도 끄지 못한 `fence`도 다른 노드의 트리 검사를 10분 막는다. 지금 동작 — 대상 하나짜리든 트리든 전원 끄기 설정이 없어 `failed`로 끝난 대응도
    마지막 위험 대응이 되고, 새 리더도 기록의 성공·실패를 보지 않고 읽는다. 의심하는 까닭 — 간격은 여러 노드를 잇달아 끄지 않으려는 것이다. 앵커 —
    `crates/orbivisor-api/src/ha_health.rs::react`, `crates/orbivisor-api/src/ha_health.rs::last_dangerous`.
  - 결함 의심: 웹의 작성기는 역할 `node`의 풀 검사를 고쳐 저장하지 못한다. 지금 동작 — API와 CLI는 역할 `node`에 `pool` 대상을 받지만 작성기는 풀을 `storage`에서만
    받아 대상 오류를 내고, 역할 고르기에 `node`가 없다. 의심하는 까닭 — 같은 화면의 허용 대응표와 트리 편집기는 역할 `node`를 안다. 앵커 —
    `web/src/ha-checks/checks.ts::targetKinds`, `web/src/ha-checks/checks.ts::checkErrors`.
  - 결함 의심(대장 `Q-387`, 주인은 `placement-rules`): 옮기기 대응이 `ha_may_violate` 규칙을 어기는 노드를 고르면 마이그레이션이 409 `placement_rule`로 거절되어 VM이 그 노드에
    남는다. 앵커 — `crates/orbivisor-api/src/ha.rs::pick_live`, `crates/orbivisor-api/src/ha_health.rs::migrate`.
  - 의문: 켜진 채 HA를 켜 보호를 준비 중인 VM(`ha.protect_pending`)도 `migrate`·`restart_elsewhere`의 대상이다. 칸의 설명은 그 동안 HA가 아닌 것처럼
    다룬다고 했고 복구는 뺀다. 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/ha_health.rs::decide`, `crates/orbivisor-api/src/ha.rs::protected`.
