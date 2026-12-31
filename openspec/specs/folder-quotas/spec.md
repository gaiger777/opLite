# folder-quotas

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 62, 64, 66, 67, 68, 83, 94, 177, 194, 195 · 안내서 `docs/guide/folders.md#할당량`

## Purpose

폴더 할당량은 폴더와 그 아래 전부가 쓸 수 있는 자원의 상한이다. 클러스터 관리자나 위 폴더의 관리자가 팀 폴더에 상한을 두면, 팀은 그 안에서
스스로 VM과 네트워크를 만든다. 이 스펙은 상한을 두고 읽는 법, 사용량을 세는 법, 상한을 넘는 쓰기를 거절하는 공통 규칙을 적는다.

## Requirements

### Requirement: 폴더 종류가 받는 차원에만 상한을 둔다

API는 폴더의 `quota`에 그 종류가 받지 않는 개수·크기 차원의 상한이 있으면 만들기와 바꾸기를 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 종류 폴더와 공간

- **GIVEN** 종류 폴더를 아직 쓰는(`spaces-only`를 모르는 노드가 있는) 클러스터다
- **WHEN** 폴더에 할당량을 둔다
- **THEN** `vm` 폴더는 `vcpus`, `memory_mib`, `disk_bytes`, `vms`, `dedicated_vcpus`, `backup_bytes`를 받는다
- **AND** `network` 폴더는 `routers`, `floating_ips`, `networks`, `load_balancers`를 받고, 공간(`workspace`)은 이 열 가지를 모두 받는다

#### Scenario: 종류에 맞지 않는 차원

- **GIVEN** 같은 클러스터이고 모든 노드가 `sdn-routing`을 안다
- **WHEN** `vm` 폴더에 `{"routers": 2, "floating_ips": 5}`를 둔다
- **THEN** 400이고 메시지는 `quota routers cannot be set on a vm folder`다

#### Scenario: 공간만 쓰는 클러스터

- **GIVEN** 모든 노드가 `folder-workspaces`, `spaces-only`, `sdn-routing`을 안다
- **WHEN** `kind`를 `vm`으로 적고 `{"routers": 2}`를 주어 폴더를 만든다
- **THEN** 폴더는 공간으로 만들어지므로 201이고 그 상한을 받는다

#### Scenario: 할당량이 없는 종류

- **GIVEN** 종류 폴더를 아직 쓰는(`spaces-only`를 모르는 노드가 있는) 클러스터다
- **WHEN** `storage` 폴더를 `{"vms": 1}`로 만든다
- **THEN** 400이고 메시지는 `a quota can only be set on a vm, network or workspace folder`다(`host` 폴더도 같다)

#### Scenario: 모르는 칸

- **WHEN** `quota`에 `{"cpus": 1}`을 보낸다
- **THEN** 400이다

### Requirement: GPU 상한은 풀 이름의 꼴만 본다

API는 `quota.gpus`의 열쇠가 리소스 이름 규칙에 맞지 않으면 400으로 거절하고, 그런 GPU 풀이 있는지는 보지 않아야 한다(SHALL).

#### Scenario: 이름이 아닌 열쇠

- **WHEN** `{"quota": {"gpus": {"Not A Pool!": 1}}}`로 `PATCH /folders/{id}`를 부른다
- **THEN** 400이고 메시지는 `quota gpus: "Not A Pool!" is not a gpu pool name`이다

#### Scenario: 아직 없는 풀

- **GIVEN** GPU 풀 `a100`이 아직 없다
- **WHEN** `{"quota": {"gpus": {"a100": 0}}}`을 둔다
- **THEN** 200이고, 풀이 생긴 뒤 그 폴더에서는 `a100`을 청구한 VM을 켤 수 없다

### Requirement: 나중에 더한 차원은 모든 노드가 알 때만 둔다

API는 새 할당량에 있는 차원의 기능을 알리지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 차원마다의 기능

- **WHEN** 할당량을 두거나 바꾼다
- **THEN** `dedicated_vcpus`는 `numa`, `routers`와 `floating_ips`는 `sdn-routing`, `networks`와 `load_balancers`는 `sdn-services`,
  `backup_bytes`는 `backup-store`, `gpus`는 `gpu`를 모든 노드가 알려야 한다

#### Scenario: 새 차원을 뺀 할당량

- **GIVEN** 폴더에 `dedicated_vcpus` 상한이 있고, 그 뒤 `numa`를 모르는 노드가 들어왔다
- **WHEN** `{"vcpus": 4, "dedicated_vcpus": 2}`로 바꾼다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `{"vcpus": 4}`로 바꾸면 200이다

### Requirement: 할당량은 통째로 바꾼다

API는 `PATCH /folders/{id}`의 `quota`를 지금 할당량과 합치지 않고 통째로 바꿔 넣으며, `null`이거나 상한이 하나도 없으면 할당량을 지워야 한다(SHALL).

#### Scenario: 일부 차원만 보낸다

- **GIVEN** 폴더의 할당량이 `{"vcpus": 32, "vms": 20}`이다
- **WHEN** `{"quota": {"vms": 10}}`을 보낸다
- **THEN** 할당량은 `{"vms": 10}`이 되어 vCPU 상한이 없어진다

#### Scenario: 빈 할당량

- **WHEN** `{"quota": null}`이나 `{"quota": {"gpus": {}}}`을 보낸다
- **THEN** 200이고 폴더에 할당량이 없다

#### Scenario: 칸이 없다

- **WHEN** `quota` 없이 `{"name": "renamed"}`만 보낸다
- **THEN** 할당량은 그대로다

#### Scenario: 감사 기록

- **WHEN** 폴더 `/teamA`의 할당량을 바꾼다
- **THEN** 감사 로그의 설명은 `folder quota /teamA`다

### Requirement: 할당량은 부모 쪽의 권한으로 바꾼다

API는 할당량을 두거나 바꾸는 요청에 그 폴더가 아니라 부모 폴더의 `inventory.quota`를, 맨 위 폴더면 루트의 `inventory.quota`를 요구해야 한다(SHALL).

#### Scenario: 자식 폴더의 상한을 나눈다

- **GIVEN** 앨리스가 `/teamA`에 `inventory.folder`·`inventory.move`·`inventory.quota`를 가졌고 루트에는 없다
- **WHEN** `/teamA/dev`에 `{"vms": 3}`을 둔다
- **THEN** 200이다

#### Scenario: 자기 폴더의 상한을 올린다

- **WHEN** 같은 앨리스가 `/teamA`에 `{"vms": 100}`을 둔다
- **THEN** 403 `forbidden`이다

#### Scenario: 할당량과 함께 만든다

- **WHEN** `quota`를 적어 폴더를 만든다
- **THEN** 부모의 `inventory.folder`와 `inventory.quota`가 모두 있어야 한다

#### Scenario: 옮기면서 바꾼다

- **WHEN** 한 요청에서 `parent`와 `quota`를 함께 바꾼다
- **THEN** `inventory.quota`는 새 부모에서 본다

#### Scenario: 내장 역할

- **WHEN** 부모에 내장 역할 `operator`만 받은 사용자가 할당량을 바꾼다
- **THEN** 그 역할에는 `inventory.quota`가 없으므로 403이다

### Requirement: 상한은 지금 사용량보다 낮게 둘 수 있다

API와 상태 머신은 할당량만 바꾸는 요청에서 새 상한을 지금 사용량과 견주지 않고 받아야 한다(SHALL).

#### Scenario: 사용량 아래로 낮춘다

- **GIVEN** 폴더의 VM 두 대가 메모리 512 MiB를 쓴다
- **WHEN** 상한을 `{"memory_mib": 256}`으로 바꾼다
- **THEN** 200이고 VM은 그대로다

### Requirement: 사용량은 하위 트리에 할당한 양이다

API와 상태 머신은 VM 사용량을 그 폴더와 모든 하위 폴더에 든 VM의 합으로, VM이 켜졌는지와 상관없이 스펙에 적힌 양으로 세야 한다(SHALL).

#### Scenario: 이중화한 VM은 보조와 체크포인트 몫도 쓴다

- **GIVEN** 템플릿이 아닌 VM 하나의 `spec.ft`가 있고 소켓 2개, 코어 3개, 메모리 1024 MiB, 디스크 합계 15바이트다
- **WHEN** 하위 폴더의 VM 사용량을 더한다
- **THEN** VM은 한 대이고 vCPU는 12개, 메모리는 3072 MiB, 디스크는 30바이트로 센다
- **AND** 형식이 정해진 스펙과 저장된 JSON에서 계산한 값이 같다

#### Scenario: VM 하나의 몫

- **GIVEN** 소켓 2, 코어 3, 메모리 1024 MiB인 VM에 10바이트와 5바이트 볼륨이 붙어 있다
- **WHEN** 사용량을 센다
- **THEN** `vcpus`는 6, `memory_mib`는 1024, `disk_bytes`는 15, `vms`는 1이다

#### Scenario: 템플릿

- **WHEN** 하위 트리의 템플릿을 센다
- **THEN** 붙은 디스크만 `disk_bytes`에 들고 `vcpus`·`memory_mib`·`vms`·`dedicated_vcpus`는 0이다
- **AND** VM 수 상한이 찬 폴더에도 디스크가 없는 템플릿은 들어간다
- **AND** 템플릿을 보통 VM으로 되돌리면 그 VM의 `vcpus`·`memory_mib`·`vms` 몫이 다시 든다

#### Scenario: 루트에 있는 리소스

- **WHEN** 폴더에 들지 않은 VM을 만든다
- **THEN** 어느 할당량도 묶지 않는다

### Requirement: 디스크는 붙은 볼륨의 크기를 VM마다 센다

API와 상태 머신은 `disk_bytes` 중 VM의 몫을 디스크로 붙은 볼륨의 `size_bytes`로 VM마다 세고, 붙지 않은 볼륨과 CD-ROM의 ISO는 세지 않아야 한다(SHALL).

#### Scenario: 볼륨을 붙인다

- **GIVEN** 상한이 100바이트인 폴더에 60바이트 볼륨이 붙은 VM이 있다
- **WHEN** 60바이트 볼륨이 붙은 VM을 더 만들거나, 지금 VM에 60바이트 볼륨을 더 붙인다
- **THEN** 사용량이 120바이트가 되므로 거절된다

#### Scenario: 붙지 않은 볼륨

- **WHEN** 어느 VM에도 붙지 않은 볼륨을 1000바이트로 늘린다
- **THEN** 폴더의 사용량은 그대로라 받는다

#### Scenario: 공유 볼륨

- **GIVEN** 같은 폴더의 VM 두 대가 100 GiB 공유 볼륨 하나를 쓴다
- **WHEN** 사용량을 센다
- **THEN** 두 VM이 저마다 100 GiB를 써서 `disk_bytes`는 200 GiB다

#### Scenario: 연결 복제

- **WHEN** 연결 복제로 만든 VM을 센다
- **THEN** 실제로 쓴 양이 아니라 볼륨의 가상 크기를 센다

### Requirement: 상태 머신은 공유 폴더와 버킷의 크기 제한을 디스크 몫에 더한다

상태 머신은 `disk_bytes`를 검사할 때 해당 하위 트리의 공유 폴더와 S3 버킷마다 `spec.quota_bytes`를 한 번씩 VM 디스크 몫에 더해야 한다(SHALL).

#### Scenario: VM 디스크와 공유 폴더가 같은 공간에 있다

- **GIVEN** 상태 머신 시험에서 디스크 상한 100바이트인 공간에 디스크 60바이트를 붙인 VM이 있다
- **WHEN** 공유 폴더의 크기 제한으로 41바이트와 40바이트를 차례로 저장하려 한다
- **THEN** 앞의 쓰기는 101로 상한을 넘고 뒤의 쓰기는 된다. 이어서 디스크를 61로 늘리거나 공유 폴더의 제한을 50으로 올리면 거절한다
- **AND** 제한을 30으로 낮추고 디스크를 70으로 늘리면 된다. 이 수치는 상태 머신의 입력으로, API에서 지정할 수 있는 크기 제한의 최솟값은 1 MiB다

#### Scenario: VM 디스크와 버킷의 크기 제한을 합친다

- **GIVEN** 상태 머신 시험에서 디스크 상한 100바이트인 공간에 60바이트 디스크를 붙인 VM이 있다
- **WHEN** 버킷 크기 제한을 41바이트로 두거나 40바이트로 둔다
- **THEN** 앞은 101로 상한을 넘어 거절하고 뒤는 허용한다. 버킷 제한이 40일 때 디스크를 61로 늘리면 거절한다
- **AND** 버킷의 실제 사용량과 객체 수는 이 계산에 넣지 않는다. 상태 머신은 제한이 없으면 0으로 세며 API가 제한 유무를 별도로 검사한다

### Requirement: 디스크 상한이 있는 공간에는 크기 제한이 있는 공유 폴더와 버킷만 넣는다

API는 폴더나 조상의 디스크 상한 아래에 크기 제한 없는 공유 폴더나 버킷이 생기는 생성·이동·제한 해제·폴더 변경 요청을 각각 `share_limit_required`와 `bucket_limit_required`로 거절해야 한다(SHALL).

#### Scenario: 디스크 상한 1 GiB인 공간에 무제한으로 만든다

- **WHEN** NFS 풀을 지정해 그 공간에 공유 폴더를 만들거나 그 안에 든 관리 CephFS 공유 폴더의 `quota_bytes`를 `null`로 바꾼다
- **THEN** 409 `share_limit_required`다. 같은 공간으로 옮겨 넣는 경우에는 해당 항목에 이 코드가 붙는다

#### Scenario: 이미 제한 없는 공유 폴더가 있다

- **WHEN** 그 공유 폴더가 든 공간에 `disk_bytes` 상한을 설정하거나 그 공간을 디스크 상한이 있는 공간 아래로 옮긴다
- **THEN** 두 요청 모두 409 `share_limit_required`다. 하위 공간 안에 그 공유 폴더가 있어도 같은 검사를 한다

#### Scenario: 디스크 상한 4 GiB인 공간에 버킷을 둔다

- **WHEN** 새 버킷에 `quota_bytes`를 주지 않거나 기존 버킷의 제한을 `null`로 바꾼다
- **THEN** 409 `bucket_limit_required`다. 객체 수 제한으로 대신할 수 없다. 크기 제한 3 GiB인 버킷을 둔 뒤 2 GiB인 버킷을 더 만들면 409 `quota_exceeded`다

#### Scenario: 버킷을 담은 폴더의 상한을 바꾼다

- **WHEN** 하위 트리에 크기 제한이 없는 버킷이 있는 채로 폴더에 디스크 상한을 두거나 디스크 상한이 있는 공간 아래로 옮긴다
- **THEN** 두 변경 모두 409 `bucket_limit_required`다. 버킷 자체를 상한이 있는 공간으로 옮기면 해당 항목의 오류에 이 코드를 담는다

### Requirement: 전용 vCPU는 잡을 자리의 수로 따로 센다

API와 상태 머신은 전용 CPU 정책인 VM의 `dedicated_vcpus`를 `max_vcpus`(없으면 소켓 × 코어)에 에뮬레이터가 `isolate`면 1을 더해 세야 한다(SHALL).

#### Scenario: 핫플러그 상한과 에뮬레이터

- **GIVEN** 소켓 2, 코어 2, `max_vcpus` 8, `policy` `dedicated`, `emulator` `isolate`인 VM이다
- **WHEN** 사용량을 센다
- **THEN** `dedicated_vcpus`는 9이고 `vcpus`는 4다

#### Scenario: 상한을 넘는 전용 VM

- **GIVEN** 폴더의 상한이 `{"dedicated_vcpus": 2}`다
- **WHEN** 코어 3개의 전용 VM을 만든다
- **THEN** 409 `quota_exceeded`다
- **AND** 코어 2개의 전용 VM과, 이어서 만든 코어 4개의 공유 CPU VM은 201이다

### Requirement: 네트워크 차원은 리소스의 수를 센다

API와 상태 머신은 하위 트리의 네트워크·라우터·유동 IP·부하 분산기를 하나씩 세고, 바깥 VIP(`external`)가 있는 부하 분산기는 `floating_ips`에도 하나로 세야 한다(SHALL).

#### Scenario: 바깥 VIP가 유동 IP 상한을 쓴다

- **GIVEN** 상한이 `{"floating_ips": 1, "load_balancers": 2}`인 폴더에 바깥 VIP가 있는 부하 분산기가 하나 있다
- **WHEN** 그 폴더에 유동 IP를 만든다
- **THEN** 409 `quota_exceeded`이고 `details.dimension`은 `floating_ips`, `limit`은 1, `used`는 2다

#### Scenario: 바깥 VIP를 붙이고 뗀다

- **GIVEN** 같은 폴더에 바깥 VIP가 없는 부하 분산기가 하나 더 있다
- **WHEN** 그 부하 분산기에 바깥 VIP를 붙인다
- **THEN** 409 `quota_exceeded`다
- **AND** 첫 부하 분산기에서 바깥 VIP를 떼면 받고, 그 뒤에는 둘째에 붙일 수 있다

#### Scenario: 세지 않는 종류

- **WHEN** 네트워크 옮기기나 보안 그룹을 그 폴더에 둔다
- **THEN** 어느 차원도 늘지 않는다

### Requirement: 백업 바이트는 VM을 따라간다

API와 상태 머신은 백업의 크기를 그 VM이 지금 든 폴더에서 세고, VM이 지워졌으면 백업할 때의 VM 폴더에서 세야 한다(SHALL).

#### Scenario: 백업의 크기

- **WHEN** `backup_bytes` 사용량을 센다
- **THEN** 백업 저장소의 백업은 처음 쓴 바이트(`store_stats.new_bytes`), 백업 풀의 백업은 디스크 파일의 `stored_bytes` 합이다

#### Scenario: VM을 옮기면 백업도 옮겨 센다

- **GIVEN** 폴더 `/team`의 상한이 100바이트이고 사용량이 50바이트다
- **WHEN** 백업이 60바이트인 VM `b`를 `/team`으로 옮긴다
- **THEN** 그 항목은 `quota_exceeded`이고 메시지는 `folder /team would use 110 of 100 bytes of backups`다
- **AND** 백업이 없는 VM은 들어간다

#### Scenario: 지운 VM의 백업

- **GIVEN** `/team`에 있을 때 백업한 VM을 지웠다
- **WHEN** 사용량을 센다
- **THEN** 그 백업은 계속 `/team`에 들고, 백업을 지우면 빠진다

### Requirement: 할당량이 있는 모든 조상을 지킨다

API와 상태 머신은 쓰기가 든 폴더에서 루트까지 할당량이 있는 모든 폴더의 상한을 저마다의 하위 트리 사용량으로 확인해야 한다(SHALL).

#### Scenario: 부모가 더 빡빡하다

- **GIVEN** `/a`의 상한이 vCPU 4, 할당량이 없는 `/a/b`, 상한이 vCPU 100인 `/a/b/c`가 있고 `/a/b`의 VM이 vCPU 2개를 쓴다
- **WHEN** `/a/b/c`에 vCPU 3개 VM을 만든다
- **THEN** `/a`가 5가 되므로 거절되고, vCPU 2개 VM은 받는다

#### Scenario: 자식 상한의 합

- **WHEN** 부모의 상한보다 큰 상한을 자식 폴더에 둔다
- **THEN** 부모의 몫을 미리 떼지 않으므로 받는다

### Requirement: 사용량을 늘리는 쓰기만 거절한다

API와 상태 머신은 GPU와 새 백업의 확인을 빼면, 쓰기 뒤의 사용량이 상한보다 크고 쓰기 전보다도 클 때만 그 쓰기를 거절해야 한다(SHALL).

#### Scenario: 상한을 이미 넘은 폴더

- **GIVEN** 메모리 상한이 1024 MiB인 폴더에 2048 MiB VM이 두 대 있다
- **WHEN** `PUT /vms/{key}`로 한 VM의 메모리를 1024 MiB로 줄이면서 코어를 1개에서 4개로 늘린다
- **THEN** 받는다(vCPU에는 상한이 없다)
- **AND** 이어서 메모리를 1536 MiB로 늘리면 `used` 3584, `limit` 1024로 거절된다

#### Scenario: 노드와 전원만 바꾼다

- **GIVEN** 상한을 넘은 폴더다
- **WHEN** HA 복구, 마이그레이션, 끄기가 VM의 `node`나 `power`만 바꾼다
- **THEN** 할당량 때문에 막히지 않는다

#### Scenario: 딱 맞게 채운다

- **GIVEN** 상한이 `{"vms": 2}`인 폴더에 VM이 한 대 있다
- **WHEN** VM을 한 대 더 만든다
- **THEN** 사용량이 상한과 같으므로 받는다

#### Scenario: 템플릿을 되돌린다

- **GIVEN** 상한이 `{"vms": 2}`인 폴더에 VM 두 대와 템플릿 하나가 있다
- **WHEN** 템플릿을 보통 VM으로 되돌린다(`DELETE /vms/{key}/template`)
- **THEN** VM이 세 대가 되므로 템플릿 표시를 지우는 쓰기가 거절되고 템플릿으로 남는다

### Requirement: 넘는 쓰기는 폴더와 차원을 알리며 거절한다

API는 할당량을 넘는 쓰기를 409 `quota_exceeded`로 거절하고, 상한을 넘은 폴더와 차원 하나를 `details`의 `folder`·`dimension`·`limit`·`used`에 담아야 한다(SHALL).

#### Scenario: 미리 확인에서 거절된다

- **GIVEN** 폴더 `/team`의 상한이 VM 2대이고 하위 폴더 `/team/prod`에 VM이 두 대 있다
- **WHEN** `/team/prod`에 VM을 만든다
- **THEN** 409 `quota_exceeded`이고 메시지는 `folder /team would use 3 of 2 VMs`다
- **AND** `details`는 `folder`가 `/team`의 id, `dimension`이 `vms`, `limit`이 2, `used`가 3이다

#### Scenario: 상태 머신에서 거절된다

- **WHEN** 네트워크·라우터·유동 IP·부하 분산기처럼 미리 확인이 없는 쓰기나, 확인을 지난 뒤 경쟁에서 진 쓰기가 상한을 넘는다
- **THEN** 코드와 `details`는 같고, 메시지는 경로 대신 폴더 id로 `folder <id> would use 34 of 32 vCPUs`다

#### Scenario: 여러 폴더와 차원을 함께 넘는다

- **WHEN** 쓰기 하나가 폴더 둘의 상한을 넘고, 그 폴더에서 `vcpus`와 `vms`를 함께 넘는다
- **THEN** 폴더 id가 앞서는 폴더의 `vcpus`만 알린다. 한 폴더 안의 차례는 `vcpus`, `memory_mib`, `disk_bytes`, `vms`, `dedicated_vcpus`, `routers`,
  `floating_ips`, `networks`, `load_balancers`, `backup_bytes`다
- **AND** GPU 상한과 새 백업의 거절은 id 차례가 아니라 가까운 폴더부터 본다

### Requirement: 여러 노드가 동시에 써도 상한을 지킨다

상태 머신은 VM·네트워크·라우터·유동 IP·부하 분산기의 쓰기, 폴더 옮기기, 볼륨 늘리기를 커밋 순서대로 확인해, 어느 노드가 받았든 사용량을 늘려 GPU가
아닌 상한을 넘기는 쓰기를 적용하지 않아야 한다(SHALL).

#### Scenario: 두 노드에서 동시에 만든다

- **GIVEN** 상한이 VM 20대인 빈 폴더다
- **WHEN** 두 노드가 그 폴더에 VM을 50대씩 동시에 만든다
- **THEN** 20대만 만들어지고 나머지 80건은 `quota_exceeded`다
- **AND** 모든 노드의 목록에 VM이 20대다

#### Scenario: 이미 커진 디스크의 기록

- **GIVEN** 상한이 100바이트인 폴더의 VM에 90바이트 볼륨이 붙어 있고, 늘리기 Task가 볼륨의 상태(`disk_bytes`)에 실제 크기 104바이트를 적었다
- **WHEN** 볼륨의 크기를 104바이트로 기록한다
- **THEN** 디스크는 이미 컸으므로 상한을 넘어도 받는다
- **AND** 105바이트로 올리는 기록은 거절된다

### Requirement: 옮긴 폴더는 하위 트리의 몫을 가져간다

상태 머신은 폴더의 부모를 바꾸는 쓰기에서 옮길 하위 트리의 사용량을 새 조상들의 사용량에 더해 확인하고, API는 그 가운데 VM의 몫(디스크와 백업 포함)을
먼저 확인해야 한다(SHALL).

#### Scenario: 할당량 있는 폴더 아래로 옮긴다

- **GIVEN** 상한이 vCPU 1인 `/team`에 vCPU 1개 VM이, 할당량이 없는 `/other`에 vCPU 1개 VM이 있다
- **WHEN** `/other`의 부모를 `/team`으로 바꾼다
- **THEN** 409 `quota_exceeded`이고 메시지는 `folder /team would use 2 of 1 vCPUs`다
- **AND** `/other`의 이름만 바꾸는 요청은 200이다

#### Scenario: 라우터가 든 폴더

- **GIVEN** 라우터 상한이 1이고 이미 하나가 있는 네트워크 폴더다
- **WHEN** 라우터가 하나 든 다른 네트워크 폴더를 그 아래로 옮긴다
- **THEN** 409 `quota_exceeded`이고, 상태 머신이 거절하므로 메시지는 폴더 id로 `folder <id> would use 2 of 1 routers`다

#### Scenario: 빈 폴더

- **WHEN** 빈 폴더를 상한이 찬 폴더 아래로 옮긴다
- **THEN** 받는다

### Requirement: 새 백업은 백업 몫을 다 썼을 때만 막는다

API는 새 백업을 만들거나 백업 풀의 백업을 저장소로 옮기는 요청에서 VM의 폴더와 조상 가운데 `backup_bytes` 사용량이 상한 이상인 폴더가 있으면 409
`quota_exceeded`로 거절해야 한다(SHALL).

#### Scenario: 이미 다 썼다

- **GIVEN** 폴더 `/teamA`의 상한이 100바이트이고 100바이트를 쓰고 있다
- **WHEN** 그 폴더의 VM을 백업한다
- **THEN** 409 `quota_exceeded`이고 메시지는 `folder /teamA already uses 100 of 100 bytes of backups`다

#### Scenario: 옛 백업을 저장소로 옮긴다

- **GIVEN** 폴더 `/teamA`가 100바이트 가운데 100바이트를 쓰고 있고, 그 폴더의 VM은 백업한 뒤 옮긴 적이 없다
- **WHEN** 그 VM의 백업 풀 백업에 `POST /backups/{key}/actions/convert`를 부른다
- **THEN** 새 백업과 같은 메시지의 409 `quota_exceeded`다

#### Scenario: 받은 백업이 상한을 넘긴다

- **GIVEN** 사용량이 99바이트다
- **WHEN** 백업을 요청한다
- **THEN** 크기를 미리 알 수 없으므로 받고, 끝난 백업이 상한을 넘겨도 지우거나 실패로 바꾸지 않는다

### Requirement: GPU 상한은 VM을 켤 때 센다

API는 GPU를 청구한 VM을 켤 때 폴더와 조상마다 하위 트리에서 켜기로 된 VM의 GPU 단위 합이 그 풀의 상한을 넘으면 409 `quota_exceeded`로 거절해야 한다(SHALL).

#### Scenario: 상한을 넘겨 켠다

- **GIVEN** 폴더의 상한이 `{"gpus": {"a100": 1}}`이고 `a100` 하나를 쓰는 VM이 켜져 있다
- **WHEN** 같은 풀의 GPU 하나를 청구한 VM을 켠 채로 만든다
- **THEN** 409 `quota_exceeded`이고 `details.dimension`은 `gpus:a100`, `limit`은 1이다

#### Scenario: 꺼진 VM

- **WHEN** 같은 VM을 `power` `stopped`로 만든다
- **THEN** 201이다

#### Scenario: 세는 때

- **WHEN** 켠 채 만들기, 꺼진 VM 켜기, 스펙에서 `power`를 `running`으로 바꾸기, 켜진 VM의 GPU 청구 바꾸기 가운데 하나를 요청한다
- **THEN** 상한을 센다. passthrough 장치, vGPU, MIG 인스턴스는 하나가 1이다

#### Scenario: 다른 풀

- **WHEN** 상한을 적지 않은 풀의 GPU를 쓰는 VM을 켠다
- **THEN** 할당량으로 막지 않는다

### Requirement: 사용량 보기는 묶는 폴더를 알려 준다

API는 `GET /folders/{id}/usage`를 부르면 폴더를 읽을 수 있는 사용자에게 하위 트리의 `usage`, 할당량이 있는 폴더와 조상을 가까운 것부터 담은 `limits`,
차원마다 남은 몫이 가장 적은 폴더 `binding`을 답해야 한다(SHALL).

#### Scenario: 부모에 상한이 있다

- **GIVEN** `/team`의 상한이 `{"vms": 2}`이고 할당량이 없는 `/team/prod`에 VM이 두 대(코어 1, 메모리 256 MiB) 있다
- **WHEN** `/team/prod`의 사용량을 읽는다
- **THEN** 200이고 `path`는 `/team/prod`, `usage`는 `{"vcpus": 2, "memory_mib": 512, "disk_bytes": 0, "vms": 2}`다
- **AND** `limits`에는 `/team`의 경로·할당량·하위 트리 사용량이 있고 `binding`은 `vms`가 `/team`의 id다

#### Scenario: 쓰지 않는 차원

- **WHEN** 전용 vCPU, 백업, 라우터·유동 IP·네트워크·부하 분산기를 쓰지 않는 폴더를 읽는다
- **THEN** 그 칸은 0으로 나오지 않고 빠진다

#### Scenario: 남은 몫이 같다

- **GIVEN** 폴더와 부모의 남은 vCPU가 같다
- **WHEN** 사용량을 읽는다
- **THEN** `binding`의 `vcpus`는 가까운 폴더다

#### Scenario: 볼 수 없는 폴더

- **WHEN** 읽을 권한이 없는 폴더의 사용량을 읽는다
- **THEN** 404다

### Requirement: 볼 수 없는 조상의 상한은 감춘다

API는 사용량 보기에서 요청한 사용자가 읽을 수 없는 조상 폴더를 `limits`와 `binding`에서 빼야 한다(SHALL).

#### Scenario: 자식 폴더만 볼 수 있다

- **GIVEN** `/top`의 상한이 VM 10대, `/top/kid`의 상한이 VM 5대이고 앨리스는 `/top/kid`에만 `viewer`다
- **WHEN** 앨리스가 `/top/kid`의 사용량을 읽는다
- **THEN** `limits`는 `/top/kid` 하나이고 `binding`은 `vms`가 `/top/kid`다
- **AND** 관리자가 읽으면 `limits`가 둘이다

#### Scenario: 감춘 상한에 걸린다

- **WHEN** 앨리스의 쓰기가 볼 수 없는 조상의 상한을 넘는다
- **THEN** 그래도 409 `quota_exceeded`로 거절된다

### Requirement: CLI는 준 차원만 바꾼다

CLI의 `folder quota set`은 지금 할당량을 읽어 옵션으로 준 차원만 덮어쓰고, 값이 `none`인 차원은 지워서 보내야 한다(SHALL).

#### Scenario: 한 차원을 바꾼다

- **GIVEN** `/teamA`의 할당량이 `{"vcpus": 32, "vms": 2}`다
- **WHEN** `orbivisorctl folder quota set /teamA --vms 3`을 부른다
- **THEN** 보내는 본문은 `{"quota": {"vcpus": 32, "vms": 3}}`이다
- **AND** `folder /teamA: quota 32 vCPUs, 3 VMs`가 나온다

#### Scenario: 단위

- **WHEN** `--memory 128G --disk 2T`를 준다
- **THEN** `memory_mib`는 131072, `disk_bytes`는 2 TiB다. 단위가 없으면 메모리는 MiB, 디스크와 백업은 바이트로 읽는다
- **AND** 온전한 MiB가 아닌 메모리(`1000K`)와 수가 아닌 값(`--vms many`)은 할당량을 바꾸는 요청을 보내지 않고 실패한다

#### Scenario: GPU 풀

- **GIVEN** 할당량에 `{"vms": 2, "gpus": {"l40s": 4}}`가 있다
- **WHEN** `--gpu a100=2 --gpu l40s=none`을 준다
- **THEN** `{"vms": 2, "gpus": {"a100": 2}}`가 된다

#### Scenario: 할당량을 지운다

- **WHEN** `orbivisorctl folder quota clear /teamA`를 부르거나, `set`으로 남은 차원을 모두 `none`으로 지운다
- **THEN** 보내는 본문은 `{"quota": null}`이고 `folder /teamA: quota -`가 나온다

#### Scenario: 옵션이 없다

- **WHEN** 차원을 하나도 주지 않고 `folder quota set /teamA`를 부른다
- **THEN** 요청을 보내지 않고 줄 옵션을 알리며 실패한다

#### Scenario: 폴더를 적는 법

- **WHEN** `folder quota` 명령이나 `folder usage`에 폴더를 적는다
- **THEN** 접두사가 없으면 VM 트리의 경로(공간 포함)로, 네트워크 폴더는 `network:/tenant`나 id로 찾는다

#### Scenario: 루트

- **WHEN** `folder quota set / --vms 3`이나 `folder usage /`를 부른다
- **THEN** 루트에는 할당량이 없으므로 `/ is the root of the tree, not a folder`로 실패한다

### Requirement: CLI의 사용량은 묶는 폴더와 함께 보인다

CLI의 `folder usage`는 차원마다 한 줄로 사용량을 보이고, 상한이 있으면 묶는 폴더의 상한과 경로를 붙여야 한다(SHALL).

#### Scenario: 두 차원에 상한이 있다

- **GIVEN** `/teamA`의 할당량이 vCPU 32, VM 2대이고 vCPU 2개, 메모리 512 MiB, VM 2대를 쓴다
- **WHEN** `orbivisorctl folder usage /teamA`를 부른다
- **THEN** `vCPUs: 2 of 32 (bound by /teamA)`, `memory (MiB): 512`, `disk: 0B`, `VMs: 2 of 2 (bound by /teamA)`가 차례로 나온다

#### Scenario: 쓰지 않고 상한도 없는 차원

- **WHEN** 유동 IP를 쓰지 않고 상한도 없는 네트워크 폴더를 본다
- **THEN** 유동 IP 줄은 나오지 않는다(전용 vCPU, 라우터, 네트워크, 부하 분산기, 백업도 같다)

### Requirement: 웹은 묶는 폴더의 막대를 보인다

웹의 할당량 탭은 상한이 있는 차원마다 묶는 폴더의 사용량과 상한으로 막대를 그리고, 그 폴더가 조상이면 경로를 보여야 한다(SHALL).

#### Scenario: 부모가 묶는다

- **GIVEN** `/teamA/prod`의 상한이 vCPU 64, `/teamA`의 상한이 vCPU 8·VM 2대이고 `/teamA`가 vCPU 6개와 VM 3대를 쓴다
- **WHEN** `/teamA/prod`의 할당량을 연다
- **THEN** vCPU 막대는 6 / 8이고 `/teamA`가 묶는다고 보인다
- **AND** VM 막대는 3 / 2로 상한을 넘었다고 보이고, 상한이 없는 메모리와 디스크는 사용량만 보인다

#### Scenario: 쓰지 않는 백업과 전용 vCPU

- **WHEN** 백업이나 전용 vCPU를 쓰지 않고 상한도 없는 폴더를 연다
- **THEN** 그 막대는 없다

### Requirement: 웹은 모든 칸이 맞을 때만 할당량을 저장한다

웹의 할당량 창은 칸 가운데 하나라도 0 이상의 수가 아니면 오류를 보이고 보내지 않으며, 모두 맞으면 빈 칸을 뺀 할당량 전체를 `If-Match`와 함께 보내야 한다(SHALL).

#### Scenario: 폴더 종류마다의 칸

- **WHEN** 할당량 창을 연다
- **THEN** `vm` 폴더는 vCPU·메모리·디스크·VM 수·전용 vCPU·백업, `network` 폴더는 라우터·유동 IP·네트워크·부하 분산기 칸이 있고, 공간은 이 열 칸이 모두 있다

#### Scenario: 틀린 칸

- **WHEN** GPU 풀 `l40s` 칸에 `x`를 넣고 저장한다
- **THEN** 그 칸에 0 이상의 정수를 넣으라는 오류가 보인다
- **AND** 개수 칸은 소수도 받지 않고, 메모리·디스크·백업 칸은 GiB 단위의 소수를 받는다

#### Scenario: 지운 풀의 상한

- **GIVEN** 할당량이 `{"vms": 3, "gpus": {"old": 2}}`이고 GPU가 있는 노드와 풀 `a100`이 있다
- **WHEN** `a100`에 4를 넣고 `old`를 비운 뒤 저장한다
- **THEN** 보내는 본문은 `{"quota": {"vms": 3, "gpus": {"a100": 4}}}`다

#### Scenario: GPU 노드가 없다

- **WHEN** GPU가 있는 노드가 없는 클러스터에서 `vm` 폴더나 공간의 창을 연다
- **THEN** 풀마다의 GPU 칸은 나오지 않는다

#### Scenario: 바꿀 권한이 없다

- **WHEN** 부모 폴더의 `inventory.quota`가 없는 사용자가 `/inventory?folder=<id>&tab=quota`를 연다
- **THEN** 사용량은 보이고, 창을 여는 탭의 단추와 더 보기 메뉴의 할당량 항목은 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 폴더 종류가 받는 차원에만 상한을 둔다 | `crates/orbivisor-types/src/folder.rs::validate` `crates/orbivisor-types/src/folder.rs::quota_dimensions` `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::spaces_only` | `crates/orbivisor-types/src/folder.rs::validates_folder_specs` `crates/orbivisor-types/src/folder.rs::workspace_accepts_every_tree` `crates/orbivisor-api/tests/workspaces.rs::workspace_quota_takes_vm_and_network_dimensions` | 시험 |
| GPU 상한은 풀 이름의 꼴만 본다 | `crates/orbivisor-api/src/folders.rs::require_quota_feature` | `crates/orbivisor-api/tests/gpu_api.rs::vm_gpus_need_gpu_use_allowed_folders_and_quota` | 시험 |
| 나중에 더한 차원은 모든 노드가 알 때만 둔다 | `crates/orbivisor-api/src/folders.rs::require_quota_feature` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/numa.rs::numa_fields_are_validated_and_gated` `crates/orbivisor-api/tests/sdn_services.rs::gates_qos_and_network_quotas` `crates/orbivisor-api/tests/backup_store_types.rs::backup_store_fields_need_the_feature` | 시험 |
| 할당량은 통째로 바꾼다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-types/src/folder.rs::is_empty` | — | 코드 |
| 할당량은 부모 쪽의 권한으로 바꾼다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::create_folder` `crates/orbivisor-api/src/folders.rs::parent_target` `crates/orbivisor-types/src/authz.rs::InventoryQuota` | `crates/orbivisor-api/tests/permissions.rs::folder_api_checks_names_cycles_and_parent_privileges` `crates/orbivisord/tests/permissions.rs::folder_grants_quotas_scoped_tokens_and_two_factor_on_one_node` | 시험 |
| 상한은 지금 사용량보다 낮게 둘 수 있다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-cluster/src/folders.rs::quota_check` | `crates/orbivisor-api/tests/quotas.rs::only_growing_updates_are_refused` `crates/orbivisor-cluster/src/folders.rs::only_growing_writes_are_refused` | 시험 |
| 사용량은 하위 트리에 할당한 양이다 | `crates/orbivisor-types/src/quota.rs::of_vm` `crates/orbivisor-types/src/quota.rs::of_vm_value` `crates/orbivisor-types/src/quota.rs::subtree_usage` `crates/orbivisor-api/src/quota.rs::direct_usage` `crates/orbivisor-types/src/quota.rs::vm_usage` | `crates/orbivisor-types/src/quota.rs::vm_usage_counts_allocation_and_templates_count_disks_only` `crates/orbivisor-types/src/quota.rs::nested_quotas_all_hold` `crates/orbivisor-cluster/src/folders.rs::vm_count_quota_refuses_the_extra_vm` | 시험 |
| 디스크는 붙은 볼륨의 크기를 VM마다 센다 | `crates/orbivisor-types/src/quota.rs::disk_names` `crates/orbivisor-api/src/quota.rs::disk_bytes` `crates/orbivisor-cluster/src/folders.rs::vm_usage` `crates/orbivisor-cluster/src/folders.rs::add` | `crates/orbivisor-cluster/src/folders.rs::disk_quota_counts_attached_volumes_and_their_growth` `crates/orbivisor-api/tests/quotas.rs::growing_an_attached_disk_is_refused` | 시험 |
| 상태 머신은 공유 폴더와 버킷의 크기 제한을 디스크 몫에 더한다 | `crates/orbivisor-cluster/src/folders.rs::quota_check` `crates/orbivisor-types/src/quota.rs::of_member_value` `crates/orbivisor-cluster/src/folders.rs::DISK_MEMBERS` | `crates/orbivisor-cluster/src/folders.rs::disk_quota_counts_shared_folder_limits_with_vm_disks` `crates/orbivisor-cluster/src/folders.rs::disk_quota_counts_bucket_limits_with_vm_disks` `crates/orbivisor-api/tests/buckets.rs::a_quota_folder_needs_a_size` | 시험 |
| 디스크 상한이 있는 공간에는 크기 제한이 있는 공유 폴더와 버킷만 넣는다 | `crates/orbivisor-api/src/shares.rs::check_limit` `crates/orbivisor-api/src/shares.rs::check_folder` `crates/orbivisor-api/src/shares.rs::patch_share` `crates/orbivisor-api/src/quota.rs::limits_disk` `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-api/src/buckets.rs::check_limit` `crates/orbivisor-api/src/buckets.rs::check_folder` `crates/orbivisor-api/src/buckets.rs::check_new` `crates/orbivisor-api/src/buckets.rs::patch_bucket` | `crates/orbivisor-api/tests/shares.rs::a_folder_with_a_disk_quota_needs_limited_shares` `crates/orbivisor-api/tests/buckets.rs::a_quota_folder_needs_a_size` | 시험 |
| 전용 vCPU는 잡을 자리의 수로 따로 센다 | `crates/orbivisor-types/src/quota.rs::of_vm` `crates/orbivisor-types/src/quota.rs::of_vm_value` | `crates/orbivisor-types/src/quota.rs::dedicated_vcpus_count_slots_and_isolated_emulator` `crates/orbivisor-api/tests/numa.rs::dedicated_vms_need_the_privilege_and_count_in_the_quota` | 시험 |
| 네트워크 차원은 리소스의 수를 센다 | `crates/orbivisor-types/src/quota.rs::of_network_member` `crates/orbivisor-types/src/quota.rs::of_member_value` `crates/orbivisor-cluster/src/folders.rs::quota_check` | `crates/orbivisor-types/src/quota.rs::network_members_count_routers_and_floating_ips` `crates/orbivisor-cluster/src/folders.rs::network_and_load_balancer_quotas_count_network_folder_members` `crates/orbivisor-cluster/src/folders.rs::router_and_floating_ip_quotas_count_network_folder_members` | 시험 |
| 백업 바이트는 VM을 따라간다 | `crates/orbivisor-api/src/quota.rs::backup_bytes` `crates/orbivisor-cluster/src/folders.rs::load_backups` `crates/orbivisor-types/src/backup.rs::backup_bytes` | `crates/orbivisor-cluster/src/folders.rs::backup_bytes_follow_the_vm_folder` `crates/orbivisor-api/tests/backup_store_types.rs::backup_bytes_are_counted_by_the_usage_view_and_the_precheck` | 시험 |
| 할당량이 있는 모든 조상을 지킨다 | `crates/orbivisor-types/src/quota.rs::quota_ancestors` `crates/orbivisor-types/src/quota.rs::quota_exceeded` | `crates/orbivisor-cluster/src/folders.rs::every_ancestor_quota_holds` `crates/orbivisor-types/src/quota.rs::nested_quotas_all_hold` | 시험 |
| 사용량을 늘리는 쓰기만 거절한다 | `crates/orbivisor-types/src/quota.rs::quota_exceeded` `crates/orbivisor-api/src/quota.rs::precheck_vm` `crates/orbivisor-cluster/src/folders.rs::quota_check` | `crates/orbivisor-types/src/quota.rs::only_growth_is_refused` `crates/orbivisor-cluster/src/folders.rs::only_growing_writes_are_refused` `crates/orbivisor-cluster/tests/three_nodes.rs::concurrent_creates_on_two_nodes_keep_the_folder_quota` | 시험 |
| 넘는 쓰기는 폴더와 차원을 알리며 거절한다 | `crates/orbivisor-types/src/quota.rs::quota_exceeded` `crates/orbivisor-api/src/quota.rs::exceeded` `crates/orbivisor-api/src/quota.rs::precheck` `crates/orbivisor-cluster/src/types.rs::QuotaExceeded` `crates/orbivisor-api/src/error.rs::from` | `crates/orbivisor-api/tests/quotas.rs::creating_past_the_vm_count_is_refused_with_the_folder_path` `crates/orbivisor-api/src/error.rs::folder_rejections_are_conflicts` | 시험 |
| 여러 노드가 동시에 써도 상한을 지킨다 | `crates/orbivisor-cluster/src/state_machine.rs::apply_command_keeping` `crates/orbivisor-cluster/src/folders.rs::quota_check` `crates/orbivisor-cluster/src/folders.rs::finish` | `crates/orbivisor-cluster/tests/three_nodes.rs::concurrent_creates_on_two_nodes_keep_the_folder_quota` `crates/orbivisor-cluster/tests/three_nodes.rs::concurrent_creates_on_two_nodes_keep_the_workspace_quota` `crates/orbivisord/tests/permissions.rs::concurrent_creates_on_two_nodes_keep_the_folder_quota` `crates/orbivisor-cluster/src/folders.rs::a_grown_disk_is_recorded_even_past_the_quota` | 시험 |
| 옮긴 폴더는 하위 트리의 몫을 가져간다 | `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/quota.rs::precheck` `crates/orbivisor-cluster/src/folders.rs::quota_check` | `crates/orbivisor-api/tests/quotas.rs::moving_a_folder_under_a_quota_brings_its_usage` `crates/orbivisor-cluster/src/folders.rs::moving_a_folder_brings_its_subtree_usage` `crates/orbivisor-cluster/src/folders.rs::router_and_floating_ip_quotas_count_network_folder_members` | 시험 |
| 새 백업은 백업 몫을 다 썼을 때만 막는다 | `crates/orbivisor-api/src/quota.rs::check_backup_room` `crates/orbivisor-api/src/backups.rs::start_backup` `crates/orbivisor-api/src/backups.rs::convert_backup` | — | 코드 |
| GPU 상한은 VM을 켤 때 센다 | `crates/orbivisor-api/src/quota.rs::check_gpu_start` `crates/orbivisor-api/src/quota.rs::gpu_units` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::start_spec` | `crates/orbivisor-api/tests/gpu_api.rs::vm_gpus_need_gpu_use_allowed_folders_and_quota` | 시험 (실기 미확인) |
| 사용량 보기는 묶는 폴더를 알려 준다 | `crates/orbivisor-api/src/quota.rs::folder_usage` `crates/orbivisor-types/src/folder.rs::FolderUsage` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/quotas.rs::creating_past_the_vm_count_is_refused_with_the_folder_path` | 시험 |
| 볼 수 없는 조상의 상한은 감춘다 | `crates/orbivisor-api/src/quota.rs::folder_usage` | `crates/orbivisor-api/tests/permissions.rs::permission_views_do_not_leak` | 시험 |
| CLI는 준 차원만 바꾼다 | `crates/orbivisorctl/src/access.rs::apply` `crates/orbivisorctl/src/access.rs::parse_mib` `crates/orbivisorctl/src/access.rs::quota_folder_id` `crates/orbivisorctl/src/access.rs::folder` `crates/orbivisorctl/src/access.rs::quota_text` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` `crates/orbivisorctl/src/access.rs::quota_arguments_merge_and_print` | 시험 |
| CLI의 사용량은 묶는 폴더와 함께 보인다 | `crates/orbivisorctl/src/access.rs::usage_lines` | `crates/orbivisorctl/src/access.rs::folder_commands_send_ids` `crates/orbivisorctl/src/access.rs::parses_items_targets_and_externals` | 시험 |
| 웹은 묶는 폴더의 막대를 보인다 | `web/src/folders/UsageBars.tsx::usageBars` `web/src/inventory/SidePanel.tsx::QuotaTab` | `web/src/folders/UsageBars.test.tsx` `web/src/numa/numa.test.tsx` | 시험 |
| 웹은 모든 칸이 맞을 때만 할당량을 저장한다 | `web/src/folders/FolderDialogs.tsx::QuotaDialog` `web/src/folders/FolderDialogs.tsx::NetworkQuotaDialog` `web/src/folders/FolderDialogs.tsx::parseLimit` `web/src/inventory/SidePanel.tsx::QuotaTab` `web/src/inventory/InventoryPage.tsx::InventoryPage` | `web/src/folders/FolderDialogs.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 디스크 몫에 합산하는 버킷 크기 제한과 조상 할당량 검사, 사용량 조회와 실제 쓰기의 차이를 대조했다.

- **이번 증분** — 계획 177의 `vm-ft` 설정이 있는 VM은 보조 사본의 vCPU와 디스크를 한 번 더 세고 메모리는 체크포인트 몫까지 두 번 더 센다. 전용 vCPU 자리도 두 배지만 템플릿은 이 계산에 앞서 디스크만 한 번 센다. 이 두 예외는 코드로 확인했다. 실제 노드별 자리는 `overcommit`에서 계산한다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-18-folders-permissions-quotas-2fa-design.md` §9와 계획 62가 vCPU·메모리·디스크·VM 수의 상한, 상태 머신의
    확인, 미리 확인, 사용량 보기를 만들었다.
  - 계획 64가 `dedicated_vcpus`, 계획 66이 `routers`·`floating_ips`, 계획 67이 `networks`·`load_balancers`, 계획 68이 `backup_bytes`, 계획 83이 공간의
    할당량, 계획 94가 `gpus`를 더했다.
- **실기 확인**: `docs/guide/gpu.md`의 한계 절이 진짜 GPU 하드웨어로 확인하지 않았다고 적었고 계획 94도 같아, GPU 상한 요구사항에만 `(실기 미확인)`을
  붙였다. 다른 차원에는 그런 기록을 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` 할당량 — "VM 폴더만(네트워크·풀 폴더에 주면 400)", 차원은 다섯 — 네트워크 폴더와 공간도 받고 차원은 열 가지와
    `gpus`다(같은 문서의 공간 절과 `docs/guide/network.md`는 맞다). `orbivisorctl folder quota`의 도움말도 "VM 폴더만"이다.
  - 같은 절의 `details.dimension`과 `docs/architecture.md` §3.2 표의 할당량 차원 — 다섯 가지다 — 열 가지이고, `details.dimension`에는 `gpus:<풀>`도
    나온다.
  - `FolderQuota.gpus`의 주석(OpenAPI 설명) — VM 폴더에만 둔다 — 검사가 `gpus`를 보지 않아 네트워크 폴더에도 받는다(VM이 들 수 없으므로 아무것도 막지
    않는다).
  - 공간이 빠진 설명: `docs/guide/gpu.md` 할당량·계량(웹의 GPU 칸은 VM 폴더에 있다), `FolderSpec.quota`의 주석(VM 폴더와 네트워크 폴더에만 둔다),
    `FolderQuota.backup_bytes`의 주석(VM 폴더만) — 공간도 이 상한들을 받고 웹의 GPU 칸은 공간의 창에도 나온다.
  - `docs/guide/backup.md` 권한·할당량·경보 표 — 할당량 `backup_bytes`는 "저장소로 백업"에만 든다 — 옛 풀 백업을 저장소로 옮기기(`convert`)도 확인해 409를
    낸다.
  - `docs/guide/folders.md` 할당량의 "미리 확인하는 곳" — 새 백업, 옛 백업 옮기기, 만들기 전 확인, 여러 대 만들기, 다른 클러스터에서 받기, 선언형 계획이
    없다 — 이 여섯도 미리 확인한다.
  - `web/src/folders/UsageBars.tsx`의 주석과 설계 §9의 앞부분 — 서버가 사용량을 10초 캐시한다 — 요청마다 새로 센다(같은 설계의 실행 기록은 캐시를 두지
    않았다고 적었다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 공유 폴더의 제한 해제, 폴더 이동 시 하위의 크기 제한 없는 공유 폴더와 버킷 검사, 객체 수 한도만 있는 버킷은 코드로 확인했다.
  - 폴더 종류가 받는 차원에만 상한을 둔다: `host` 폴더, "공간만 쓰는 클러스터"의 할당량. "종류에 맞지 않는 차원"과 "모르는 칸"은 타입의 검증만 시험하고
    HTTP 상태는 없다.
  - GPU 상한은 풀 이름의 꼴만 본다: "아직 없는 풀"(시험의 풀 `a100`은 있는 풀이다). 400의 메시지도 단언하지 않는다.
  - 나중에 더한 차원은 모든 노드가 알 때만 둔다: `sdn-routing`과 `gpu`.
  - 할당량은 부모 쪽의 권한으로 바꾼다: "할당량과 함께 만든다", "옮기면서 바꾼다". "내장 역할"은 역할의 권한 표만 시험한다.
  - 디스크는 붙은 볼륨의 크기를 VM마다 센다: "공유 볼륨", "연결 복제", CD-ROM의 ISO를 세지 않는 것.
  - 네트워크 차원은 리소스의 수를 센다: 보안 그룹을 세지 않는 것.
  - 할당량이 있는 모든 조상을 지킨다: "자식 상한의 합"은 상한 100인 자식을 만드는 것으로만 시험한다.
  - 사용량을 늘리는 쓰기만 거절한다: "템플릿을 되돌린다".
  - 넘는 쓰기는 폴더와 차원을 알리며 거절한다: "상태 머신에서 거절된다"는 오류 변환만 시험하고, 네트워크 쓰기의 시험은 코드만 본다. "여러 폴더와 차원을 함께
    넘는다"를 단언하는 시험은 찾지 못했다.
  - 옮긴 폴더는 하위 트리의 몫을 가져간다: "라우터가 든 폴더"의 메시지(상태 머신의 거절만 시험한다).
  - GPU 상한은 VM을 켤 때 센다: 켜기 동작과 `PUT`에서 세는 것, "다른 풀", 조상 폴더의 상한.
  - 사용량 보기는 묶는 폴더를 알려 준다: "남은 몫이 같다", "볼 수 없는 폴더".
  - 볼 수 없는 조상의 상한은 감춘다: "감춘 상한에 걸린다".
  - CLI는 준 차원만 바꾼다: "옵션이 없다", "루트", `set`으로 모두 지울 때의 `null`, 틀린 값이 바꾸는 요청을 막는 것(값 풀기만 시험한다), "폴더를 적는
    법"의 id.
  - 웹은 모든 칸이 맞을 때만 할당량을 저장한다: "폴더 종류마다의 칸", `If-Match`, 소수를 받는 칸, "바꿀 권한이 없다".
- **다루지 않는 것**:
  - 폴더 만들기·이름 바꾸기·옮기기·지우기와 기능 `folders` — `folders`. 종류 바꾸기와 종류 폴더를 공간으로 합칠 때의 할당량 규칙 — `folder-spaces`.
    리소스를 폴더로 옮기는 `POST /folders/{id}/members`와 그 미리 보기의 `quota` 칸 — `folder-members`. `/inventory` 화면의 틀과 옆 칸의 탭 —
    `inventory-view`. 역할과 grant — `permissions`, 유효 권한의 셈 — `effective-permissions`
  - 어느 요청이 할당량을 미리 확인하는지: 복제·배포와 템플릿 되돌리기 Task는 `templates-clones`, 여러 대의 합계는 `vm-batch`, 만들기 전 확인은
    `vm-create-check`, 볼륨 늘리기와 저장소가 올린 크기의 기록은 `volumes`, 스냅샷 되돌리기는 요청에서 미리 확인하지 않는다(`vm-snapshots`, 대장 `Q-332`), 다른 클러스터에서 받기는 `fleet-incoming`.
    백업은 `backups`, 복원은 `backup-restore`, 라이브 복원은 `live-restore`, 백업의 옮기기와 복사는 `backup-copies`, VM 가져오기는 `vm-import`
  - 전용 CPU의 권한(`vm.dedicated`)과 노드 자리 — `numa-pinning`, 할당 배율 — `overcommit`, 공유 볼륨 — `shared-disks`, GPU 풀 — `gpu-pools`, GPU VM의 배치 — `vm-gpus`
  - 매니페스트 `Folder`의 `quota` — `declarative-apply`. 토큰 범위 — `api-tokens`
- **남은 의문**(별도 표기가 없으면 코드로만 확인)
  - 결함 의심(`Q-2031`). 공유 폴더의 사용량 조회와 생성 거절은 이전에 모의 재현했다. 버킷과 이동 미리 보기는 코드로만 대조했다. `crates/orbivisor-api/src/quota.rs::direct_usage_moved`는 VM·백업·네트워크만 더한다. `folder_usage`와 `preview_moves`에 공유 폴더와 버킷의 몫이 빠져 사용량에 여유가 보여도 `crates/orbivisor-cluster/src/folders.rs::quota_check`가 실제 쓰기를 거절할 수 있다.
  - 결함 의심: 사용량 보기가 GPU를 세지 않는다. 지금 동작 — `usage`와 `limits[].usage`에 GPU 칸이 없어, CLI `folder usage`는 상한이 있는 풀을 늘
    `GPUs (a100): 0 of 4`로 보이고 묶는 폴더도 상한이 가장 작은 폴더로 고른다. 의심하는 까닭 — `docs/guide/gpu.md`는 `3 of 4 (bound by /ml)`로 보인다고 하고
    CLI는 `usage.gpus`를 읽게 짜여 있다(CLI 시험은 서버가 주지 않는 그 칸을 넣은 답을 쓴다). 앵커 — `crates/orbivisor-types/src/folder.rs::FolderUsage`
    `crates/orbivisor-api/src/quota.rs::folder_usage` `crates/orbivisorctl/src/access.rs::usage_lines`.
  - 결함 의심: 묶음 만들기의 확인이 GPU 상한을 합계로 보지 않는다. 지금 동작 — 대마다 지금 켜진 VM만 더해 보고, 합계를 보는 셈에는 GPU가 없어
    상한보다 많은 대를 켜서 만드는 묶음도 확인을 지난다. 그 뒤 Task가 한 대씩 만들다 넘는 대부터 실패한다. 의심하는 까닭 — 다른 차원은 합계로
    보고 아무것도 만들기 전에 거절하며 안내서도 "할당량은 합계로 한 번" 본다고 한다. 앵커 — `crates/orbivisor-api/src/quota.rs::precheck_new_vms`
    `crates/orbivisor-api/src/vm_batches.rs::check_batch`.
  - 결함 의심: 옛 풀 백업을 저장소로 옮길 때 백업한 때의 폴더로 상한을 본다. 지금 동작 — VM을 다른 폴더로 옮긴 뒤 그 백업을 저장소로 옮기면 옛 폴더의
    상한을 확인하지만, 새 백업은 VM이 지금 든 폴더에서 센다. 의심하는 까닭 — 새 백업 요청은 VM의 지금 폴더를 본다. 앵커 —
    `crates/orbivisor-api/src/backups.rs::convert_backup` `crates/orbivisor-api/src/quota.rs::backup_bytes`.
  - 결함 의심: 저장소 사이 백업 복사가 `backup_bytes` 상한을 보지 않는다. 지금 동작 — VM 폴더가 백업 몫을 다 썼어도 `POST /backups/{key}/actions/copy`와
    백업 작업의 `copy_to`는 받고, 끝난 사본의 처음 쓴 바이트가 같은 폴더의 사용량에 더해진다. 의심하는 까닭 — 새 백업과 `convert`는 같은 확인으로 409를 내고,
    설계 §13은 "만들 때 이미 넘었으면 409"에 예외를 적지 않았다. 앵커 — `crates/orbivisor-api/src/backups.rs::start_backup_copy`.
  - 결함 의심: 폴더를 옮기면서 처음으로 할당량을 두면 상한을 사용량보다 낮게 둘 수 없다. 지금 동작 — 할당량이 없던 폴더를 새로 묶는 조상 아래로 옮기며
    사용량보다 낮은 상한을 함께 보내면, 상태 머신이 쓰기 전 사용량을 0으로 보고 409로 거절한다. 의심하는 까닭 — 옮기기와 할당량을 따로 보내면 둘 다
    받는다. 앵커 — `crates/orbivisor-cluster/src/folders.rs::quota_check` `crates/orbivisor-types/src/quota.rs::quota_exceeded`.
  - 결함 의심: 네트워크·라우터·유동 IP·부하 분산기를 옮기는 미리 보기(`dry_run`)가 상한을 넘는 항목도 `ok`로 답한다. 지금 동작 — 이 종류는 상태
    머신만 할당량을 보는데 미리 보기는 쓰지 않으므로 `items[].ok`가 참이고, 넘는 것은 `quota.limits[].after`로만 드러난다. 의심하는 까닭 — VM 항목은
    미리 보기에서도 `quota_exceeded`다. 웹의 옮기기 창은 `quota.limits[]`를 견주어 스스로 막으므로 API를 바로 부르는 쪽에만 드러난다. 고칠 자리는
    `folder-members`의 API다. 앵커 — `crates/orbivisor-api/src/folders.rs::move_one`.
  - 결함 의심: 템플릿 되돌리기가 기반을 푼 뒤에야 할당량으로 거절된다. 지금 동작 — 되돌리면 상한을 넘을 템플릿도 `DELETE /vms/{key}/template`이 202로 받고,
    `vm-untemplate` Task가 디스크마다 기반을 푼 다음 표시를 지우는 쓰기가 거절되어 `cannot record the VM: …`로 실패한다. VM은 기반이 풀린 템플릿으로
    남는다(다음 연결 배포가 기반을 다시 만든다). 의심하는 까닭 — `PUT`·복제·볼륨 늘리기는 디스크를 건드리기 전에 409로 거절한다. 앵커 —
    `crates/orbivisor-api/src/vms.rs::untemplate_vm` `crates/orbivisor-api/src/tasks/template.rs::untemplate`.
  - 결함 의심: 라이브 복원이 GPU 상한을 보지 않는다. 지금 동작 — GPU를 청구한 VM의 백업을 `live`로 복원하면 새 VM을 켜진 채 만들지만 요청과 Task 모두 GPU
    상한을 세지 않아, 폴더의 켜진 GPU가 상한을 넘을 수 있다. 의심하는 까닭 — 켜진 채 만들기와 켜기는 409를 내고, 안내서는 복원이 VM을 꺼진 채 만들어 켤 때 켜기 길을
    지난다고만 적었다. 켜면서 복제하는 `Q-272`와 같은 `create_vm`을 지난다. 앵커 — `crates/orbivisor-api/src/backups.rs::start_restore`
    `crates/orbivisor-api/src/tasks/clone.rs::create_vm`.
  - 의문: GPU 상한은 줄이는 쓰기도 막는다. 상한을 사용량 아래로 낮춘 뒤 켜진 VM의 GPU 청구를 줄여도, 줄인 합이 상한보다 크면 409다. `docs/guide/gpu.md`와
    계획 94가 GPU를 바꿀 때 켜진 합이 상한을 넘으면 409라고 적어 코드와 같으므로 결함 의심으로 두지 않는다. 다만 다른 차원은 늘리는 쓰기만 막는다. 앵커 —
    `crates/orbivisor-api/src/quota.rs::check_gpu_start` `crates/orbivisor-api/src/vms.rs::prepare_with`.
  - 의문: 켜진 GPU VM이나 그런 VM이 든 폴더를 GPU 상한이 있는 폴더로 옮길 때 GPU 상한을 보지 않아, 옮긴 뒤 켜진 합이 상한보다 클 수 있다. 다음 켜기부터는
    막힌다. 안내서와 설계는 켤 때 센다고 적었지만 다른 차원은 옮길 때도 센다. 앵커 — `crates/orbivisor-api/src/folders.rs::move_one`
    `crates/orbivisor-api/src/folders.rs::patch_folder`.
  - 의문: 지운 VM의 백업이 드는 폴더를 지우면 그 바이트가 어느 폴더에도 세지지 않는다. 폴더를 비우는 조건에 백업이 들지 않아 지울 수 있고, 그 뒤에는 부모의
    사용량에서도 빠진다. 설계는 지운 VM의 백업을 백업한 때의 폴더에서 센다고만 적었다. 앵커 — `crates/orbivisor-cluster/src/folders.rs::has_contents`
    `crates/orbivisor-types/src/quota.rs::ancestors`.
  - 의문: `folder quota set`은 읽고 합쳐 보내면서 `If-Match`를 쓰지 않아, 그 사이 다른 사람이 바꾼 차원을 옛 값으로 되돌릴 수 있다. 웹은 `If-Match`를
    보낸다. 앵커 — `crates/orbivisorctl/src/access.rs::folder`.
  - 의문: GPU 상한은 상태 머신이 세지 않아 서로 다른 노드가 동시에 받은 켜기 둘이 함께 상한을 넘길 수 있다. 안내서도 API 요청 때만 센다고 적었다. 앵커
    — `crates/orbivisor-api/src/quota.rs::check_gpu_start`.
  - 켜면서 복제할 때 GPU 상한을 세지 않는 것은 차이 대장의 `Q-272`, 상한을 넘는 스냅샷으로 되돌리면 VM이 꺼진 채 남는 것은 `Q-332`다.
