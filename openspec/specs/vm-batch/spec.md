# vm-batch

> 기준 main `6f633c4b` (2026-12-24) · 도메인 compute · 계보 계획 124 · 안내서 `docs/guide/vms.md#여러-vm-한꺼번에-만들기`

## Purpose

여러 VM 한꺼번에 만들기(묶음 만들기)는 같은 구성에 이름만 다른 VM을 1~100대까지 요청 하나와 Task 하나로 만든다. 운영자가 웹·CLI·API로 쓰며,
만들기 전에 대마다 받을 주소와 놓일 노드, 막는 문제를 표로 본다. 대마다 새 디스크와 주소를 따로 주고, 한 대가 실패해도 나머지는 만든다.

## Requirements

### Requirement: 미리 보기와 만들기는 같은 검사를 쓴다

API는 `POST /vm-batch-checks`와 `POST /vm-batches`에 같은 본문을 받아 같은 검사를 돌려, 미리 보기는 찾은 문제를 답에 담아 200으로 답하고 만들기는
오류가 없을 때만 Task `vm-batch-create`를 만들어 202로 답하며 오류가 있으면 아무것도 만들지 않고 409 `vm_batch_invalid`로 거절해야 한다(SHALL).

#### Scenario: 미리 보기의 답

- **WHEN** `names`가 `web-01`~`web-03`이고 NIC가 서브넷 `10.10.0.0/29`인 SDN 네트워크 `tenant`에 있는 본문으로 `POST /vm-batch-checks`를 부른다
- **THEN** 200이고 답은 `ok`, `problems`(묶음 전체의 문제), `rows`, `spread_rule`이다
- **AND** `rows`의 줄마다 `name`, `ok`, `problems`, `node`(켜진 채 만들 때 놓일 노드), `start_node`(꺼진 채 만들 때 켜면 놓일 노드), `ips`(NIC마다의
  주소 목록), `volumes`(만들 볼륨 이름)가 있다(`node`와 `start_node`는 없으면 빠진다)

#### Scenario: 만들기 요청

- **WHEN** 막는 문제가 없는 3대 본문으로 `POST /vm-batches`를 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `vm-batch-create`, `spec.op.names`가 세 이름인 Task다

#### Scenario: 오류가 있는 만들기

- **GIVEN** 미리 보기의 `problems`에 `quota_exceeded` 오류가 있는 본문
- **WHEN** 그 본문으로 `POST /vm-batches`를 부른다
- **THEN** 409 `vm_batch_invalid`이고 `details`는 미리 보기의 답과 같은 꼴이다
- **AND** VM도 Task도 생기지 않는다

#### Scenario: 경고만 있다

- **WHEN** 묶음과 줄의 문제가 모두 `level` `warn`이다
- **THEN** 미리 보기의 `ok`는 `true`이고 만들기는 202다

### Requirement: 미리 보기는 리소스를 만들지 않고 감사에도 남지 않는다

API는 `POST /vm-batch-checks`를 받으면 VM·볼륨·배치 규칙을 만들지 않고 감사 로그에도 적지 않아야 한다(SHALL).

#### Scenario: 미리 보기 뒤

- **WHEN** 관리자가 3대 본문으로 미리 보기를 부른다
- **THEN** VM과 배치 규칙은 0개 그대로다
- **AND** 감사 로그에 `POST /vm-batch-checks` 줄이 없다

### Requirement: 모든 노드가 기능을 알릴 때만 받는다

API는 기능 `vm-batch`를 알리지 않은 노드가 하나라도 있으면 `POST /vm-batches`와 `POST /vm-batch-checks`를 이름·볼륨 검사보다 먼저
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** `vm-batch`를 알리지 않은 노드가 있다
- **WHEN** `names`가 빈 배열인(본문 검사라면 400인) 본문으로 두 경로를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

### Requirement: 한 묶음은 서로 다른 이름 1~100개다

API는 `names`가 비었거나 100개를 넘거나, VM 이름 규칙에 맞지 않는 이름이나 같은 이름이 들어 있으면 두 경로 모두 400으로 거절해야 한다(SHALL).

#### Scenario: 틀린 이름 목록

- **WHEN** `names`가 101개, 빈 배열, `["a", "a"]`, `["Web/1"]`인 본문으로 각각 `POST /vm-batches`를 부른다
- **THEN** 모두 400이고 만들어진 VM은 없다

#### Scenario: 이름 틀은 서버가 풀지 않는다

- **WHEN** `names`에 `web-{n}`을 그대로 보낸다
- **THEN** VM 이름 규칙에 맞지 않아 400이다(번호 펼치기는 CLI와 웹이 한다)

### Requirement: 새 볼륨은 대마다 따로 만든다

API는 `volumes`를 16개까지 받아 볼륨 이름과 `spec.disks[].volume`의 `{name}`을 그 대의 VM 이름으로 바꾸고, 16개를 넘거나 2대 이상인데 `{name}`이
없는 볼륨 이름이 있으면 400으로 거절해야 한다(SHALL).

#### Scenario: 대마다의 디스크

- **WHEN** `volumes`가 `{"name": "{name}-disk0", …}` 하나이고 `spec.disks[0].volume`이 `{name}-disk0`인 3대 묶음을 만든다
- **THEN** 볼륨 셋(`web-01-disk0`~`web-03-disk0`)이 생기고 VM마다 제 이름의 볼륨이 붙는다

#### Scenario: 모든 대가 같은 볼륨 이름

- **WHEN** 2대 묶음의 볼륨 이름이 `disk0`이다
- **THEN** 400이고 메시지에 `{name}`이 들어 있다

#### Scenario: 한 대뿐인 묶음

- **WHEN** `names`가 하나이고 볼륨 이름이 `disk0`이다
- **THEN** 이름 때문에 거절되지 않는다

#### Scenario: 볼륨이 너무 많다

- **WHEN** `volumes`가 17개다
- **THEN** 400이다

#### Scenario: 복사할 이미지가 틀렸다

- **WHEN** `volumes[0].source`가 다른 풀의 볼륨을 가리킨다
- **THEN** 미리 보기는 200이고 묶음의 `problems`에 `at`이 `volumes.0`인 오류가 한 줄 있다(대마다 되풀이하지 않는다)

#### Scenario: 레이블

- **WHEN** 본문의 `labels`가 `{"app": "web"}`이고 `volumes[0].labels`가 `{"tier": "os"}`인 2대 묶음을 만든다
- **THEN** 두 VM에 `app=web`이, 두 볼륨에 `tier=os`가 붙는다

### Requirement: 본문을 풀 수 없거나 만들 폴더의 권한이 없으면 답 대신 오류다

API는 VM 스펙을 풀 수 없거나 머신을 정할 수 없으면 400으로, 대상 폴더에 `vm.create`가 없으면 403(폴더를 읽을 수도 없으면 404)으로 두 경로를 모두
거절하고, 그 밖에 대마다 찾은 문제는 그 대의 `problems`에 담아야 한다(SHALL).

#### Scenario: 볼 수만 있는 사용자

- **GIVEN** 사용자가 폴더 `team`에 `vm.create`가 없다
- **WHEN** `spec.folder`가 `team`인 본문으로 미리 보기와 만들기를 부른다
- **THEN** 둘 다 403이거나 404이고 VM은 생기지 않는다

#### Scenario: 폴더를 적지 않았다

- **GIVEN** 사용자의 `vm.create`가 폴더 `team`에만 있다
- **WHEN** `spec.folder` 없이 미리 보기를 부른다
- **THEN** 400 `folder_required`다

#### Scenario: 풀 권한이 없다

- **GIVEN** 사용자가 폴더의 `vm.create`는 있지만 새 볼륨을 둘 풀의 `storage.allocate`는 없다
- **WHEN** 미리 보기와 만들기를 부른다
- **THEN** 미리 보기는 200이고 줄마다 디스크 자리의 오류가 있으며, 만들기는 409 `vm_batch_invalid`다

#### Scenario: 이름 하나가 이미 있다

- **GIVEN** VM `web-02`가 있다
- **WHEN** `web-01`~`web-03`의 미리 보기를 부른다
- **THEN** 200이고 `web-02` 줄만 `ok`가 `false`이며 그 줄에 `at` `name`, `code` `name_taken`인 오류가 있다

#### Scenario: 머신을 정할 수 없다

- **GIVEN** 클러스터에 아키텍처가 다른 노드(위트니스 빼고)가 섞여 있다
- **WHEN** `spec.machine`과 `spec.node` 없이 미리 보기를 부른다
- **THEN** 요청 전체가 400이고 메시지는 `spec.machine`을 달라고 한다(한 대의 `POST /vm-checks`는 같은 스펙에 200으로 답하고 `at` `compute`인 오류를
  담는다)

### Requirement: 뒤의 대는 앞의 대가 만들어진 것으로 보고 검사한다

API는 대마다의 검사를, 권한·주소·배치 검사를 지난 앞 대의 MAC·주소·새 볼륨은 그 줄에 `name_taken` 오류가 있어도 이미 쓰인 것으로 보고 해야
한다(SHALL).

#### Scenario: SDN 주소가 겹치지 않는다

- **GIVEN** 서브넷이 `10.10.0.0/29`인 SDN 네트워크 `tenant`(게이트웨이 `.1`, 남은 주소 `.2`~`.6`)
- **WHEN** NIC가 `tenant`에 있는 3대의 미리 보기를 부른다
- **THEN** 줄마다 `ips[0]`은 `10.10.0.2`, `10.10.0.3`, `10.10.0.4`다

#### Scenario: 뒤의 대에서 주소가 모자란다

- **GIVEN** 같은 네트워크
- **WHEN** 6대의 미리 보기를 부른다
- **THEN** 앞의 다섯 줄은 `ok`가 `true`이고, 여섯째 줄에만 `at` `nics.0`, `code` `ip_exhausted`인 오류가 있다

#### Scenario: 스펙에 MAC을 적었다

- **WHEN** 2대 묶음의 `spec.nics[0].mac`에 값을 적었다
- **THEN** 둘째 줄에 `mac_in_use` 오류가 있다(MAC을 비우면 대마다 새로 정한다)

#### Scenario: 이름이 이미 있는 앞 줄도 센다

- **GIVEN** 같은 네트워크이고, 이미 있는 VM `web-02`는 `tenant`를 쓰지 않는다
- **WHEN** `web-01`~`web-03`의 미리 보기를 부른다
- **THEN** `web-02` 줄은 `name_taken`으로 `ok`가 `false`이지만 `ips[0]`은 `10.10.0.3`이고, `web-03`의 `ips[0]`은 `10.10.0.4`다

#### Scenario: 있는 볼륨 하나를 모든 대에 적었다

- **WHEN** `spec.disks[0].volume`이 아무 VM도 쓰지 않는 볼륨 `data`인 2대의 미리 보기를 부른다
- **THEN** 첫 줄에는 그 디스크의 오류가 없고 둘째 줄에 `volume_in_use` 오류가 있다(여러 VM이 함께 붙이는 공유 볼륨이면 이 오류가 없다)

### Requirement: 앞 대의 자리를 센 채 다음 대의 노드를 고른다

API는 앞 대가 놓일 노드에서 그 대가 켜져 자리를 쓰는 것으로 보고 다음 대의 `node`나 `start_node`를 골라야 한다(SHALL).

#### Scenario: 켜진 채 만들 묶음이 자리를 넘는다

- **GIVEN** 오버커밋 한도가 있고, VM을 놓을 수 있는 노드는 하나이며 그 노드에 이 VM 2대 몫의 자리만 남았다
- **AND** 부르는 사용자가 노드 이름을 볼 수 있다(루트 `cluster.read`, 없으면 줄에 `node`만 빠지고 오류는 같다)
- **WHEN** `spec.power`가 `running`인 3대의 미리 보기를 부른다
- **THEN** 앞의 두 줄은 그 노드가 `node`이고, 셋째 줄은 `at` `placement`, `code` `no_node`인 오류다
- **AND** 같은 본문의 만들기는 409 `vm_batch_invalid`다

#### Scenario: 꺼진 채 만들 묶음

- **GIVEN** 같은 노드이고, 부르는 사용자가 노드 이름을 볼 수 있다
- **WHEN** `power`를 적지 않은 3대의 미리 보기를 부른다
- **THEN** 앞의 두 줄은 그 노드가 `start_node`이고, 셋째 줄은 `start_node`가 없고 경고 `overcommit`이 있다
- **AND** 꺼진 채 만들기는 받으므로 `ok`는 `true`다

#### Scenario: Task가 만들 때

- **WHEN** Task가 켜진 채 만들 둘째 대의 노드를 고른다
- **THEN** 이미 만든 첫째 대가 배정된 노드에서 그 VM의 몫을 뺀 자리를 본다

### Requirement: 폴더 할당량은 묶음의 합계로 한 번 본다

API는 모든 대의 사용량(새 볼륨의 크기 포함)을 더해 폴더 할당량과 견주고, 넘으면 줄이 아니라 묶음의 `problems`에 `at` `quota`인 오류로 담아야
한다(SHALL).

#### Scenario: 한 대씩은 되지만 합치면 넘는다

- **GIVEN** 할당량이 VM 2대인 빈 폴더 `team`
- **WHEN** 그 폴더에 3대의 미리 보기를 부른다
- **THEN** `ok`는 `false`이고 모든 줄의 `ok`는 `true`이며, 묶음의 `problems`는 `at` `quota`, `code` `quota_exceeded` 한 줄이다
- **AND** 같은 본문으로 만들면 409 `vm_batch_invalid`이고, 2대로 줄이면 `ok`가 `true`다

### Requirement: 고정 범위는 붙일 수 있는 서브넷 없는 네트워크에만 준다

API는 `static_ips`에 범위를 준 NIC의 네트워크가 없거나 볼 수 없으면 404, `network.assign`이 없으면 403, QEMU NAT `user`이거나 IPAM이 주소를 주는
네트워크(SDN이거나 서브넷이 있음)이면 400 `static_ip_managed`로 거절해야 한다(SHALL).

#### Scenario: NAT NIC

- **WHEN** NIC가 `user`인 묶음에 `static_ips`를 `[{"start": "10.0.2.20", "prefix": 24}]`로 준다
- **THEN** 400 `static_ip_managed`다

#### Scenario: 붙일 수 없는 LAN

- **GIVEN** 사용자가 VM 폴더의 `vm.create`는 있지만 네트워크 `lan`의 `network.assign`은 없다
- **WHEN** `lan` NIC에 고정 범위를 준 미리 보기를 부른다
- **THEN** 403(네트워크를 볼 수도 없으면 404)이고, 쓰는 주소를 짐작할 수 있는 `rows`는 답에 없다

#### Scenario: 범위를 주지 않은 NIC

- **WHEN** NIC가 둘이고 `static_ips`가 `[null, {"start": "192.168.0.150", "prefix": 24}]`다
- **THEN** 첫 NIC는 그대로 두고(DHCP면 `ips[0]`이 빈 목록) 둘째 NIC에만 고정 주소를 준다

### Requirement: 고정 범위의 값은 IPv4 서브넷 안의 쓸 수 있는 주소다

API는 고정 범위가 IPv4가 아니거나, 접두 길이가 8~30 밖이거나, 시작이 망 주소나 브로드캐스트이거나, 게이트웨이가 그 서브넷 밖이거나,
`static_ips`가 VM의 NIC보다 많으면 400으로 거절해야 한다(SHALL).

#### Scenario: 틀린 범위

- **WHEN** 범위가 시작 `192.168.5.255`에 접두 24, `10.0.0.0`/24, `10.0.0.5`/31, `10.0.0.5`/7, `2001:db8::5`/64, 게이트웨이가 `10.0.1.1`인 `10.0.0.5`/24 가운데
  하나다
- **THEN** 400이다

#### Scenario: NIC보다 많은 범위

- **WHEN** NIC가 하나인 스펙에 `static_ips`가 둘이다
- **THEN** 400이다

### Requirement: 고정 범위는 시작부터 다음 빈 주소를 차례로 준다

API는 고정 범위의 시작 주소부터 4096개 안에서, 클러스터가 아는 주소와 게이트웨이를 건너뛰고 브로드캐스트 앞까지 대마다 다음 빈 주소를 주며, 모자라면
묶음에 `ip_exhausted` 오류를 담고, 범위를 준 NIC마다 경고 `lan_unverified`를 붙여야 한다(SHALL).

#### Scenario: 쓰는 주소와 게이트웨이를 건너뛴다

- **GIVEN** LAN 다리 `lan`에 붙은 VM `db`가 cloud-init 고정 주소로 `192.168.5.11`을 쓴다
- **WHEN** 시작 `192.168.5.10`, 접두 24, 게이트웨이 `192.168.5.12`로 3대의 미리 보기를 부른다
- **THEN** 줄의 주소는 `192.168.5.10`, `192.168.5.13`, `192.168.5.14`다
- **AND** 묶음의 `problems`에 `at` `static_ips.0`, `code` `lan_unverified`인 경고가 있다

#### Scenario: 범위 끝에서 모자란다

- **WHEN** 시작 `192.168.5.253`, 접두 24로 3대의 미리 보기를 부른다
- **THEN** `ok`는 `false`이고 묶음의 `problems`에 `at` `static_ips.0`, `code` `ip_exhausted`인 오류가 있다

#### Scenario: 클러스터가 아는 주소

- **WHEN** 주소를 고른다
- **THEN** 같은 네트워크에 붙은 VM(템플릿은 빼고)의 NIC 주소와 cloud-init 고정 IPv4 주소, 그리고 이 묶음이 앞서 준 주소를 건너뛴다
- **AND** 클러스터 밖 장비가 쓰는 주소는 알지 못한다

#### Scenario: 훑는 수의 한도

- **GIVEN** `10.0.0.1`부터 4096개 주소가 모두 쓰인다
- **WHEN** 시작 `10.0.0.1`, 접두 8로 한 대를 달라고 한다
- **THEN** 뒤에 빈 주소가 있어도 모자란 것으로 본다

### Requirement: 대마다 cloud-init에 제 이름과 고정 주소를 넣는다

API는 본문의 cloud-init 호스트 이름을 지워 대마다 VM 이름이 호스트 이름이 되게 하고, 고정 범위에서 받은 주소를 그 NIC 순번의 cloud-init 네트워크에
고정 IPv4 주소로 넣어야 한다(SHALL).

#### Scenario: 고정 주소로 만든 VM

- **WHEN** cloud-init `hostname`이 `same-for-all`이고 고정 범위가 시작 `192.168.5.10`, 접두 24, 게이트웨이 `192.168.5.1`인 묶음을 만든다(`192.168.5.11`은 다른 VM이
  쓴다)
- **THEN** 둘째 VM의 `cloud_init.networks[0]`은 `{"ipv4": {"mode": "static", "address": "192.168.5.12/24", "gateway": "192.168.5.1"}}`다
- **AND** 만들어진 VM의 `cloud_init`에 `hostname`이 없다

#### Scenario: cloud-init을 적지 않았다

- **WHEN** 본문에 `cloud_init`이 없고 고정 범위만 있다
- **THEN** 고정 주소만 담은 cloud-init을 만들어 넣는다

#### Scenario: IPv6 설정도 적었다

- **GIVEN** 본문의 `cloud_init.networks[0]`에 `ipv4`와 `ipv6` 설정이 모두 있다
- **WHEN** 첫 NIC에 고정 범위를 준 묶음을 만든다
- **THEN** VM마다 `networks[0].ipv4`만 받은 고정 주소로 바뀌고 `ipv6`은 본문 그대로다

### Requirement: 평문 비밀번호는 Task를 만들기 전에 대마다 해시로 바꾼다

API는 cloud-init 비밀번호가 평문이면 계획을 보관하고 Task를 만들기 전에 대마다 다른 솔트의 SHA-512 crypt 해시로 바꿔야 한다(SHALL).

#### Scenario: 평문 비밀번호로 만든 묶음

- **WHEN** cloud-init 비밀번호를 평문으로 적은 3대 묶음을 만든다
- **THEN** 202로 받은 Task 어디에도 그 평문이 없다
- **AND** VM마다 저장된 비밀번호는 `$6$`으로 시작하고, 같은 평문이어도 VM마다 값이 다르다

#### Scenario: 이미 해시다

- **WHEN** 비밀번호를 crypt 해시로 적었다
- **THEN** 그대로 쓴다

### Requirement: 고르게 나누면 켜진 채 만드는 대를 되도록 서로 다른 노드에 둔다

API의 미리 보기와 Task는 `spread`가 참이고(기본) 2대 이상이면 묶음 전체를 묶은 soft anti-affinity를 얹어 노드를 고르고, Task는 켜진 채 노드 없이
만드는 대마다 그 노드를 VM에 적어야 한다(SHALL).

#### Scenario: 노드 둘에 두 대

- **GIVEN** 같은 조건의 노드 `a`와 `b`가 있고 새 디스크는 공유 풀에 있다
- **WHEN** `power`가 `running`인 2대를 `spread` 없이(기본 참) 만든다
- **THEN** 두 VM은 `a`와 `b`에 하나씩 놓인다

#### Scenario: 노드보다 대가 많다

- **WHEN** 같은 클러스터에 3대를 만든다
- **THEN** soft 규칙이므로 셋째 대도 거절되지 않고 둘 가운데 한 노드에 놓인다

#### Scenario: 나누지 않는 때

- **WHEN** `spread`가 `false`이거나, `spec.node`를 적었거나, 꺼진 채 만든다
- **THEN** Task는 묶음 규칙으로 노드를 고르지 않는다(꺼진 채 만든 VM은 노드 없이 만들어진다)

#### Scenario: 꺼진 채 만들 묶음의 미리 보기

- **GIVEN** 같은 클러스터이고, 부르는 사용자가 노드 이름을 볼 수 있다
- **WHEN** `power`를 적지 않은 2대의 미리 보기를 부른다
- **THEN** 두 줄의 `start_node`는 `a`와 `b`로 갈린다
- **AND** 나누기 규칙을 남기지 못한 묶음이면(경고 `spread_rule_skipped`) 만든 뒤 켤 때 이 나눔을 따를 규칙이 없다

### Requirement: 규칙을 쓸 수 있으면 나누기 규칙을 남긴다

Task는 나누기를 고른 사용자가 배치 규칙을 쓸 수 있고(루트 `cluster.admin`) 이름이 비어 있었으면, 끝에 만들어진 대가 둘 이상일 때 그 대들만 담은
`soft-anti-affinity` 배치 규칙 `<첫 이름>-spread`를 만들어야 한다(SHALL).

#### Scenario: 관리자의 묶음

- **WHEN** 관리자가 `web-01`~`web-03`을 미리 보고 만든다
- **THEN** 미리 보기의 `spread_rule`은 `web-01-spread`이고, 끝나면 `vms`가 세 이름인 배치 규칙 `web-01-spread`가 있다

#### Scenario: 일부만 만들어졌다

- **WHEN** `web-02`가 실패하고 나머지 두 대가 만들어졌다
- **THEN** 규칙의 `vms`는 `web-01`과 `web-03`이고, 만들어진 대가 하나 이하면 규칙을 만들지 않는다

#### Scenario: 규칙을 남길 수 없다

- **WHEN** 사용자가 배치 규칙을 쓸 수 없거나 `web-01-spread`라는 규칙이 이미 있다
- **THEN** 미리 보기에 `spread_rule`이 없고 묶음의 `problems`에 `at` `spread`인 경고 `spread_rule_skipped`가 있다
- **AND** 만들기는 막히지 않고 만들 때만 나눈다

#### Scenario: 긴 이름

- **WHEN** 첫 이름에 `-spread`를 붙이면 63자를 넘는다
- **THEN** 첫 이름의 앞 56자만 쓰고 끝의 `-`는 뗀다

### Requirement: 끝나지 않은 묶음의 수를 제한한다

API는 끝나지 않은 `vm-batch-create` Task가 클러스터에 3개이거나 요청을 받은 노드에 그 사용자의 것이 2개이면 만들기를 409 `too_many_batches`로 거절해야
한다(SHALL).

#### Scenario: 한 사용자의 셋째 묶음

- **GIVEN** 한 사용자가 같은 노드에 보낸 묶음 둘이 아직 끝나지 않았다
- **WHEN** 그 사용자가 같은 노드에 한 대짜리 묶음을 또 보낸다
- **THEN** 409 `too_many_batches`다

#### Scenario: 클러스터의 넷째 묶음

- **GIVEN** 여러 사용자의 묶음 셋이 아직 끝나지 않았다
- **WHEN** 묶음을 아직 보내지 않은 사용자가 묶음을 보낸다
- **THEN** 409 `too_many_batches`다

#### Scenario: 함께 들어온 요청

- **WHEN** 한 노드에 요청 여럿이 함께 들어와 모두 검사를 지났다
- **THEN** Task를 만들기 바로 전에 하나씩 수를 다시 세어 한도를 넘는 요청은 409 `too_many_batches`다

#### Scenario: 미리 보기

- **WHEN** 한도가 찬 동안 미리 보기를 부른다
- **THEN** 이 한도로 거절하지 않는다

### Requirement: 한 사용자의 묶음 검사는 한 번에 하나씩 돈다

API는 한 노드에서 같은 사용자가 보낸 미리 보기와 만들기의 검사를 앞의 것이 끝난 뒤에 돌려야 한다(SHALL).

#### Scenario: 겹친 미리 보기

- **GIVEN** 한 사용자의 100대 미리 보기가 도는 중이다
- **WHEN** 그 사용자가 같은 노드에 미리 보기를 또 보낸다
- **THEN** 거절하지 않고, 앞의 검사가 끝난 뒤에 답한다
- **AND** 다른 사용자의 미리 보기는 기다리지 않는다

### Requirement: 복구 보류 중 켜진 채 만들 묶음은 Task를 만들기 전에 막는다

API는 클러스터가 복구 보류 중이고 `spec.power`가 `running`이면 루트 `cluster.admin`이 없는 사용자의 만들기를 409 `restore_hold`로 거절해야 한다(SHALL).

#### Scenario: 보류 중의 묶음

- **GIVEN** 상태 백업에서 복구한 클러스터가 아직 복구 확인 전이다
- **WHEN** 폴더 권한만 가진 사용자가 켜진 채 만들 묶음을 보낸다
- **THEN** 409 `restore_hold`이고 Task는 생기지 않는다
- **AND** 꺼진 채 만들 묶음은 이 까닭으로 막지 않는다

### Requirement: Task는 만든 사용자의 권한으로 대마다 볼륨과 VM을 차례로 만든다

Task는 요청을 받은 노드에서 만든 사용자로서 대마다 새 볼륨을 하나씩 만들어 그 Task가 끝나기를 기다린 뒤 VM을 만들고, 그 대가 끝난 뒤에 다음 대로
넘어가야 한다(SHALL).

#### Scenario: 진행 표시

- **WHEN** 10대 묶음의 셋째 대 `web-03`을 만들고 있다
- **THEN** Task의 `progress.stage`는 `3/10 web-03`이다

#### Scenario: 모두 만들었다

- **WHEN** 디스크가 하나씩인 3대 묶음이 끝난다
- **THEN** Task는 `succeeded`이고 VM 셋과 볼륨 셋이 있다

#### Scenario: 그사이 권한을 잃었다

- **GIVEN** 202를 받은 뒤 사용자의 `vm.create`를 거뒀다
- **WHEN** Task가 다음 대를 만든다
- **THEN** VM 만들기가 지금 권한으로 다시 검사해 거절하고 그 대는 실패한다

#### Scenario: 미리 본 SDN 주소와 노드는 예상이다

- **GIVEN** 서브넷 `10.10.0.0/29`의 SDN 네트워크에서 3대의 미리 보기가 `10.10.0.2`, `10.10.0.3`, `10.10.0.4`를 보였다
- **WHEN** Task가 돌기 전에 다른 VM이 `10.10.0.3`을 가져간다
- **THEN** Task는 만들 때 주소와 노드를 다시 골라 세 대를 `10.10.0.2`, `10.10.0.4`, `10.10.0.5`로 만들고 실패로 세지 않는다

#### Scenario: 설정 이력의 출처

- **WHEN** CLI로 바꾸는 이유 `release 3`(`orbivisor-change-reason` 머리)을 달아 묶음을 만든다
- **THEN** 만들어진 VM의 설정 이력에는 출처가 `task`가 아니라 `cli`로, 만든 사용자와 이유 `release 3`, 묶음 Task의 id와 함께 남는다

### Requirement: 만들기 직전에 고정 주소를 다시 본다

Task는 고정 주소를 받은 대를 만들기 전에 클러스터가 아는 주소를 다시 보고, 그 주소를 다른 VM이 쓰면 볼륨을 만들지 않고 그 대를 `ip_in_use`로 실패시켜야
한다(SHALL).

#### Scenario: 검사한 뒤 주소를 빼앗겼다

- **GIVEN** 미리 정한 `web-02`의 주소가 `192.168.5.13`이다
- **WHEN** Task가 `web-02`에 이르기 전에 다른 VM이 같은 네트워크에서 cloud-init 고정 주소로 `192.168.5.13`을 쓴다
- **THEN** `web-02`는 만들지 않고 실패한 대로 세며 다른 주소를 새로 고르지 않는다

### Requirement: 실패한 대를 건너뛰고 나머지를 만든다

Task는 한 대가 실패해도 다음 대를 계속 만들고, 끝에 실패한 대가 있으면 만든 대를 남긴 채 원인 코드 `vm_batch_partial`로 실패해야 한다(SHALL).

#### Scenario: 가운데 대가 실패한다

- **GIVEN** 3대 묶음을 받은 뒤 Task가 돌기 전에 다른 요청이 VM `web-02`를 만들었다
- **WHEN** Task가 끝난다
- **THEN** Task는 `failed`이고 `failure.code`는 `vm_batch_partial`이며 `web-01`과 `web-03`은 있다
- **AND** `failure.params`는 `created` `2`, `failed` `web-02`, `total` `3`, `reason_code` `name_taken`이고 `reason`은 첫 실패의 원문이다

#### Scenario: 여러 대가 다른 까닭으로 실패한다

- **WHEN** 두 대가 서로 다른 까닭으로 실패한다
- **THEN** `failed`에는 두 이름이 `, `로 이어져 있고 `reason`과 `reason_code`는 먼저 실패한 대의 것이다

#### Scenario: 새 볼륨을 만들지 못했다

- **WHEN** 3대 묶음에서 `web-02-disk0`을 만드는 볼륨 Task만 실패한다
- **THEN** `web-02`는 VM을 만들지 않고 실패한 대로 세며, `reason_code`는 `task_failed`이고 `reason`에 볼륨 Task의 오류가 들어 있다

### Requirement: 실패한 대가 만든 볼륨만 지운다

Task는 실패한 대를 위해 이 묶음이 만든 볼륨만 id와 이름이 모두 같을 때 만든 사용자의 `storage.allocate`를 확인하고 지워야 한다(SHALL).

#### Scenario: VM을 만들지 못한 대의 볼륨

- **GIVEN** `web-02-disk0`을 만든 뒤 `web-02`의 VM 만들기가 `name_taken`으로 실패했다
- **WHEN** Task가 그 대를 마친다
- **THEN** 볼륨 `web-02-disk0`은 지워지고 다른 대의 볼륨은 남는다

#### Scenario: 같은 이름의 남의 볼륨

- **WHEN** `web-02-disk0`이라는 볼륨이 이미 있어 그 대의 볼륨 만들기가 거절됐다
- **THEN** 이 묶음이 만든 것이 아니므로 그 볼륨을 지우지 않는다

#### Scenario: 지우지 못했다

- **WHEN** 볼륨 지우기가 거절되거나 실패한다
- **THEN** 노드 로그에 경고만 남기고 다음 대로 간다

### Requirement: 만들 계획은 받은 노드의 메모리에만 있다

노드는 묶음의 계획을 30분 동안 메모리에만 두고, 이미 만든 VM은 남긴 채 다시 뜬 뒤 묶음을 이어 만들지 않아야 한다(SHALL).

#### Scenario: 도는 중에 orbivisord가 다시 떴다

- **GIVEN** 10대 묶음이 4대를 만들고 도는 중이다
- **WHEN** 그 노드의 orbivisord가 다시 시작한다
- **THEN** Task는 `failed`이고 `failure.code`는 `task_interrupted`이며, 만든 4대는 남고 나머지는 만들지 않는다

#### Scenario: 시작 전에 다시 떴다

- **GIVEN** 묶음 Task가 아직 `pending`이다
- **WHEN** 그 노드의 orbivisord가 다시 시작해 Task를 돌린다
- **THEN** 계획이 없으므로 `failure.code`가 `vm_batch_expired`로 실패한다(계획을 둔 지 30분이 지난 뒤 시작해도 같다)

### Requirement: 감사에 묶음 한 줄과 대마다의 결과를 남긴다

API와 Task는 만들기 요청을 한 줄로 적고, 대마다의 성공과 실패, 묶음이 만든 볼륨·지운 볼륨·남긴 배치 규칙을 만든 사용자와 Task id를 담아 한 줄씩 적어야
한다(SHALL).

#### Scenario: 3대 묶음의 감사

- **WHEN** 관리자가 3대 묶음을 만들어 모두 끝난다
- **THEN** `POST /vm-batches` 한 줄(설명 `vm batch 3: web-01 … web-03`)과 사용자가 `admin`인 `vm-batch.create` 세 줄이 있다

#### Scenario: 그 밖의 줄

- **WHEN** 볼륨을 만들고, 한 대가 실패해 그 볼륨을 지우고, 나누기 규칙을 남긴다
- **THEN** `vm-batch.volume`, `vm-batch.volume-delete`, `vm-batch.failed`(설명에 까닭), `vm-batch.rule` 줄이 있다

### Requirement: CLI는 이름 틀을 펼쳐 묶음 하나를 보낸다

CLI의 `vm create NAME --count N`(1~100)은 이름 틀의 `{n}`을 번호로 바꾼 이름 목록과 `--new-disk`·`--static-ip`·`--no-spread`로 지은 본문 하나를 보내고, 틀이나
옵션이 틀리면 묶음을 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 이름 펼치기

- **WHEN** `web`에 `--count 3 --first 8`을 준다
- **THEN** `{n}`이 없으므로 `web-{n}`으로 보고 마지막 번호의 자릿수로 0을 채워 `web-08`, `web-09`, `web-10`을 보낸다(`--first`의 기본은 1)
- **AND** `db-{n}-x --count 2 --pad 2`는 `db-01-x`, `db-02-x`다

#### Scenario: 새 디스크와 고정 범위

- **WHEN** `--new-disk local:8:rocky10 --static-ip nic0=192.168.0.150/24,gw=192.168.0.1 --start`를 더한다
- **THEN** 볼륨은 이름 `{name}-disk0`, 풀 `local`, 8 GiB, 풀 종류에 맞는 형식(dir 풀이면 `qcow2`), `source.volume` `rocky10`이고 `spec.power`는 `running`이다
- **AND** `static_ips`는 `[{"start": "192.168.0.150", "prefix": 24, "gateway": "192.168.0.1"}]`이고 `spread`는 `true`다(`--no-spread`면 `false`)
- **AND** `--new-disk`를 두 번 주면 볼륨은 `{name}-disk0`과 `{name}-disk1`이고 첫 디스크만 `boot_order`가 1이다

#### Scenario: 틀린 틀과 옵션

- **WHEN** 틀에 `{n}`이 둘이거나, 펼친 이름이 VM 이름 규칙에 맞지 않거나, `--pad 7`, `--count 101`, `--new-disk local:0`, `--static-ip nic0=192.168.0.150`을 준다
- **THEN** 묶음을 보내지 않고 실패한다

#### Scenario: 있는 볼륨을 붙이려 한다

- **WHEN** `--count 3 --disk data`를 준다
- **THEN** 대마다 제 디스크를 갖도록 `--new-disk POOL:GIB[:IMAGE]`를 쓰라는 오류로 끝난다

### Requirement: CLI는 표로 미리 보이고 결과를 4시간까지 기다린다

CLI의 `vm create --count`는 `--dry-run`이면 `POST /vm-batch-checks`만 불러 `NAME  ADDRESSES  NODE  PROBLEMS` 표와 묶음 문제를 찍고 오류가 있으면 실패로 끝나며,
아니면 묶음 Task가 끝나기를 4시간까지 기다려 결과를 알려야 한다(SHALL).

#### Scenario: 문제가 있는 미리 보기

- **GIVEN** 셋째 대의 이름이 이미 있다
- **WHEN** `--dry-run`으로 부른다
- **THEN** 표에 `web-09  192.168.0.151  n2` 같은 줄이, 그 밑에 `warning: static_ips.0: …` 줄이 있다
- **AND** `the batch has problems; no VM would be created`로 끝나고 끝 코드는 1이다

#### Scenario: 만들기

- **WHEN** `--dry-run` 없이 3대를 만들어 모두 끝난다
- **THEN** 진행을 `1/3 web-01`처럼 표준 오류에 찍고 끝에 `3 VMs created`를 찍는다

#### Scenario: 만들기가 409로 거절됐다

- **WHEN** 서버가 409 `vm_batch_invalid`로 답한다
- **THEN** `details`를 미리 보기와 같은 표로 찍고 실패로 끝난다

#### Scenario: 4시간이 지났다

- **GIVEN** 묶음 Task가 아직 `running`이다
- **WHEN** 기다린 지 4시간이 지난다
- **THEN** `stopped waiting for task <id> after 240 minutes (state: running); it may still be running`으로 시작하는 오류로 끝나고 Task는 계속 돈다

#### Scenario: JSON으로 미리 본다

- **WHEN** `--dry-run -o json`으로 부르고 답의 `ok`가 `false`다
- **THEN** 표 대신 답을 JSON 그대로 찍고 끝 코드 1로 끝난다

### Requirement: 웹은 오류 없는 미리 보기를 받은 뒤에만 만들기를 연다

웹의 VM 만들기 화면은 빈 바탕에서 만들 개수를 2 이상으로 두면 만들기 단추로 대화상자를 열고, 마지막으로 받은 서버의 미리 보기가 `ok`일 때만
대화상자의 만들기 단추를 눌리게 해야 한다(SHALL).

#### Scenario: 놓을 노드가 없는 대가 있다

- **GIVEN** 만들 개수가 2이고 서버의 미리 보기에서 `web-2` 줄에 `no_node` 오류가 있다
- **WHEN** 대화상자를 연다
- **THEN** 표의 `web-2` 줄에 짧은 문구 "놓을 노드 없음"이 보이고 만들기 단추는 눌리지 않는다

#### Scenario: 값을 고친다

- **WHEN** 이름 틀, 첫 번호, 자릿수, 고정 범위, 나누기를 고친다
- **THEN** 0.4초 뒤 미리 보기를 다시 부르고, 그 본문에서 cloud-init 비밀번호는 뺀다
- **AND** 새 답이 올 때까지 만들기 단추는 앞의 답을 따르며, 그사이 보낸 만들기도 서버가 같은 검사로 다시 본다

#### Scenario: 만들 개수 칸

- **WHEN** 만들 개수에 `150`을 적는다
- **THEN** 100으로 줄인다
- **AND** 템플릿에서 만들 때는 이 칸이 없다

#### Scenario: 이름 틀이 틀렸다

- **WHEN** 이름 틀에 `{n}`이 없거나 둘이다
- **THEN** `{n}`이 꼭 하나 있어야 한다고 알리고 미리 보기를 보내지 않는다

#### Scenario: 대화상자의 기본값

- **WHEN** VM 이름 `web`, 만들 개수 10으로 대화상자를 연다
- **THEN** 이름 틀은 `web-{n}`, 첫 번호는 1, 자릿수는 2(마지막 번호의 자릿수)이고 "노드에 고르게 나누기"가 켜져 있다
- **AND** DHCP와 고정 IP 범위의 선택은 서브넷 없는 LAN NIC에만 있고 기본은 DHCP다

#### Scenario: 새 디스크의 이름

- **GIVEN** VM 이름이 `web`이고 만들 개수가 2다
- **WHEN** 새 디스크 `web-disk0`이 있는 구성으로 대화상자를 연다
- **THEN** 본문의 볼륨 이름과 `spec.disks[].volume`은 `{name}-disk0`이다
- **AND** `web-`으로 시작하지 않는 새 디스크 이름은 그대로 보내므로 서버의 400이 대화상자에 보이고 만들기 단추는 눌리지 않는다

#### Scenario: 문제의 설명

- **GIVEN** 미리 보기의 묶음 문제가 `quota_exceeded`이고 `params`가 `dimension` `memory_mib`, `used` `6144`, `limit` `4096`이다
- **WHEN** 대화상자가 그 답을 보인다
- **THEN** 표 위에 폴더 할당량을 넘는다는 문구가 메모리 6 GiB와 한도 4 GiB로 나온다
- **AND** 줄의 문제에 마우스를 올리면 자세한 설명이 나오고, 번역이 없는 코드는 서버의 글을 그대로 보인다

### Requirement: 웹은 실패한 묶음에서 빠진 대만 다시 보낸다

웹의 대화상자는 묶음 Task가 `failed`이면 이름 목록 가운데 아직 없는 VM의 이름만 담은 본문으로 다시 만들 수 있게 해야 한다(SHALL).

#### Scenario: 한 대가 빠졌다

- **GIVEN** `web-1`과 `web-2` 가운데 `web-2`가 만들어지지 않았다
- **WHEN** 묶음 Task가 `reason_code` `no_node`로 실패한다
- **THEN** 실패한 이름과 짧은 까닭을 보이고 "빠진 1대 다시 만들기" 단추를 둔다
- **AND** 누르면 `names`가 `["web-2"]`인 묶음을 보내며, 고정 범위의 주소는 서버가 그때 다시 고른다

#### Scenario: 만드는 중

- **WHEN** 10대 묶음을 보낸 뒤 Task가 셋째 대 `web-03`을 만들고 있다
- **THEN** 대화상자의 칸이 잠기고 "만드는 중: 3/10 web-03"이 보이며, 창을 닫아도 Task는 계속 돈다
- **AND** 만들기 요청이 거절됐으면 진행 대신 서버의 오류를 보인다

#### Scenario: 모두 만들었다

- **WHEN** Task가 `succeeded`로 끝난다
- **THEN** 대화상자를 닫고 VM 목록 `/vms`로 간다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 미리 보기와 만들기는 같은 검사를 쓴다 | `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-api/src/vm_batches.rs::check_vm_batch` `crates/orbivisor-api/src/vm_batches.rs::create_vm_batch` `crates/orbivisor-types/src/vm_batch.rs::VmBatchCheck` | `crates/orbivisor-api/tests/vm_batches.rs::the_quota_is_counted_for_the_whole_batch` `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` | 시험 |
| 미리 보기는 리소스를 만들지 않고 감사에도 남지 않는다 | `crates/orbivisor-api/src/vm_batches.rs::check_vm_batch` `crates/orbivisor-api/src/audit.rs::QUIET_BATCH_CHECK` | `crates/orbivisor-api/tests/vm_batches.rs::the_preview_gives_each_vm_its_own_address_and_creates_nothing` `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` | 시험 |
| 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/vm_batches.rs::create_vm_batch` `crates/orbivisor-api/src/vm_batches.rs::check_vm_batch` `crates/orbivisor-types/src/node.rs::VM_BATCH` | `crates/orbivisor-api/tests/vm_batches.rs::a_mixed_cluster_refuses_batches_before_reading_the_body` | 시험 |
| 한 묶음은 서로 다른 이름 1~100개다 | `crates/orbivisor-api/src/vm_batches.rs::check_shape` `crates/orbivisor-types/src/vm_batch.rs::MAX_BATCH` | `crates/orbivisor-api/tests/vm_batches.rs::bad_batches_are_refused_up_front` | 시험 |
| 새 볼륨은 대마다 따로 만든다 | `crates/orbivisor-api/src/vm_batches.rs::check_shape` `crates/orbivisor-api/src/vm_batches.rs::one_spec` `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-types/src/vm_batch.rs::fill` | `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` `crates/orbivisor-api/tests/vm_batches.rs::bad_batches_are_refused_up_front` | 시험 |
| 본문을 풀 수 없거나 만들 폴더의 권한이 없으면 답 대신 오류다 | `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-api/src/vms.rs::fill_machine` `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/authz/mod.rs::require_new` | `crates/orbivisor-api/tests/vm_batches.rs::a_folder_user_needs_vm_create_in_the_folder` | 시험 |
| 뒤의 대는 앞의 대가 만들어진 것으로 보고 검사한다 | `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-api/src/vm_checks.rs::Extra` `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/vm_batches.rs::the_preview_gives_each_vm_its_own_address_and_creates_nothing` | 시험 |
| 앞 대의 자리를 센 채 다음 대의 노드를 고른다 | `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-api/src/vm_checks.rs::start_node` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vm_batches.rs::spread_node` | — | 코드 |
| 폴더 할당량은 묶음의 합계로 한 번 본다 | `crates/orbivisor-api/src/quota.rs::precheck_new_vms` `crates/orbivisor-api/src/vm_batches.rs::check_batch` | `crates/orbivisor-api/tests/vm_batches.rs::the_quota_is_counted_for_the_whole_batch` | 시험 |
| 고정 범위는 붙일 수 있는 서브넷 없는 네트워크에만 준다 | `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-api/src/ipam.rs::managed` | `crates/orbivisor-api/tests/vm_batches.rs::a_lan_static_range_skips_addresses_the_cluster_knows` `crates/orbivisor-api/tests/vm_batches.rs::a_folder_user_needs_vm_create_in_the_folder` | 시험 |
| 고정 범위의 값은 IPv4 서브넷 안의 쓸 수 있는 주소다 | `crates/orbivisor-types/src/vm_batch.rs::check_range` `crates/orbivisor-api/src/vm_batches.rs::check_batch` | `crates/orbivisor-types/src/vm_batch.rs::static_ranges_are_checked` `crates/orbivisor-api/tests/vm_batches.rs::a_lan_static_range_skips_addresses_the_cluster_knows` | 시험 |
| 고정 범위는 시작부터 다음 빈 주소를 차례로 준다 | `crates/orbivisor-types/src/vm_batch.rs::static_addresses` `crates/orbivisor-types/src/vm_batch.rs::MAX_SCAN` `crates/orbivisor-api/src/vm_batches.rs::known_addresses` | `crates/orbivisor-api/tests/vm_batches.rs::a_lan_static_range_skips_addresses_the_cluster_knows` `crates/orbivisor-types/src/vm_batch.rs::static_addresses_skip_used_gateway_and_broadcast` `crates/orbivisor-types/src/vm_batch.rs::scanning_is_bounded` | 시험 |
| 대마다 cloud-init에 제 이름과 고정 주소를 넣는다 | `crates/orbivisor-api/src/vm_batches.rs::one_spec` | `crates/orbivisor-api/tests/vm_batches.rs::a_lan_static_range_skips_addresses_the_cluster_knows` | 시험 |
| 평문 비밀번호는 Task를 만들기 전에 대마다 해시로 바꾼다 | `crates/orbivisor-api/src/vm_batches.rs::hash_password` `crates/orbivisor-api/src/vms.rs::crypt_password` | `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` | 시험 |
| 고르게 나누면 켜진 채 만드는 대를 되도록 서로 다른 노드에 둔다 | `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-api/src/vm_checks.rs::start_node` `crates/orbivisor-api/src/vm_batches.rs::spread_node` `crates/orbivisor-api/src/vm_batches.rs::one` `crates/orbivisor-api/src/placement.rs::soft` `crates/orbivisor-api/src/placement.rs::compare` | — | 코드 |
| 규칙을 쓸 수 있으면 나누기 규칙을 남긴다 | `crates/orbivisor-api/src/vm_batches.rs::check_batch` `crates/orbivisor-api/src/vm_batches.rs::spread_name` `crates/orbivisor-api/src/vm_batches.rs::execute` | `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` `crates/orbivisor-api/tests/vm_batches.rs::the_preview_gives_each_vm_its_own_address_and_creates_nothing` | 시험 |
| 끝나지 않은 묶음의 수를 제한한다 | `crates/orbivisor-api/src/vm_batches.rs::create_vm_batch` `crates/orbivisor-api/src/vm_batches.rs::running_batches` `crates/orbivisor-api/src/vm_batches.rs::MAX_PER_USER` `crates/orbivisor-types/src/vm_batch.rs::MAX_RUNNING` | `crates/orbivisor-api/tests/vm_batches.rs::a_failed_vm_does_not_stop_the_others` | 시험 |
| 한 사용자의 묶음 검사는 한 번에 하나씩 돈다 | `crates/orbivisor-api/src/vm_batches.rs::check_lock` `crates/orbivisor-api/src/vm_batches.rs::check_vm_batch` `crates/orbivisor-api/src/vm_batches.rs::create_vm_batch` | — | 코드 |
| 복구 보류 중 켜진 채 만들 묶음은 Task를 만들기 전에 막는다 | `crates/orbivisor-api/src/vm_batches.rs::create_vm_batch` `crates/orbivisor-api/src/restore_hold.rs::check_start` | — | 코드 |
| Task는 만든 사용자의 권한으로 대마다 볼륨과 VM을 차례로 만든다 | `crates/orbivisor-api/src/vm_batches.rs::run` `crates/orbivisor-api/src/vm_batches.rs::execute` `crates/orbivisor-api/src/vm_batches.rs::one` `crates/orbivisor-api/src/declarative/apply.rs::wait_task` `crates/orbivisor-api/src/vms.rs::create_vm` `crates/orbivisor-api/src/audit.rs::change_meta` | `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` | 시험 |
| 만들기 직전에 고정 주소를 다시 본다 | `crates/orbivisor-api/src/vm_batches.rs::statics_free` `crates/orbivisor-api/src/vm_batches.rs::one` | — | 코드 |
| 실패한 대를 건너뛰고 나머지를 만든다 | `crates/orbivisor-api/src/vm_batches.rs::execute` `crates/orbivisor-api/src/declarative/apply.rs::wait_task` `crates/orbivisor-types/src/task_failure.rs::VM_BATCH_PARTIAL` | `crates/orbivisor-api/tests/vm_batches.rs::a_failed_vm_does_not_stop_the_others` | 시험 |
| 실패한 대가 만든 볼륨만 지운다 | `crates/orbivisor-api/src/vm_batches.rs::drop_volume` `crates/orbivisor-api/src/vm_batches.rs::one` | `crates/orbivisor-api/tests/vm_batches.rs::a_failed_vm_does_not_stop_the_others` | 시험 |
| 만들 계획은 받은 노드의 메모리에만 있다 | `crates/orbivisor-api/src/vm_batches.rs::Batches` `crates/orbivisor-api/src/vm_batches.rs::BATCH_TTL` `crates/orbivisor-api/src/vm_batches.rs::run` `crates/orbivisor-api/src/tasks.rs::start` | — | 코드 |
| 감사에 묶음 한 줄과 대마다의 결과를 남긴다 | `crates/orbivisor-api/src/vm_batches.rs::record` `crates/orbivisor-api/src/vm_batches.rs::execute` `crates/orbivisor-api/src/vm_batches.rs::create_vm_batch` | `crates/orbivisor-api/tests/vm_batches.rs::a_batch_creates_volumes_and_vms_without_plain_passwords` | 시험 |
| CLI는 이름 틀을 펼쳐 묶음 하나를 보낸다 | `crates/orbivisorctl/src/cli.rs::batch_names` `crates/orbivisorctl/src/cli.rs::batch_body` `crates/orbivisorctl/src/cli.rs::parse_new_disk` `crates/orbivisorctl/src/cli.rs::parse_static_ip` `crates/orbivisor-types/src/vm_batch.rs::expand_names` | `crates/orbivisorctl/src/cli.rs::vm_create_count_sends_one_batch` `crates/orbivisor-types/src/vm_batch.rs::names_expand_with_padding_and_start` `crates/orbivisor-types/src/vm_batch.rs::bad_patterns_are_refused` | 시험 |
| CLI는 표로 미리 보이고 결과를 4시간까지 기다린다 | `crates/orbivisorctl/src/cli.rs::vm_batch` `crates/orbivisorctl/src/cli.rs::print_batch_check` `crates/orbivisorctl/src/client.rs::wait_task_watch` | `crates/orbivisorctl/src/cli.rs::vm_create_count_sends_one_batch` | 시험 |
| 웹은 오류 없는 미리 보기를 받은 뒤에만 만들기를 연다 | `web/src/vmBuilder/BatchDialog.tsx::BatchDialog` `web/src/vmBuilder/BuilderPage.tsx::tryCreate` `web/src/vmBuilder/Summary.tsx::NameFields` `web/src/vmBuilder/Summary.tsx::CreateBar` `web/src/vmBuilder/model/batch.ts::checkBatchBody` `web/src/vmBuilder/model/batch.ts::batchBody` `web/src/vmBuilder/model/batch.ts::defaultPattern` `web/src/vmBuilder/model/batch.ts::lanNics` `web/src/vmBuilder/BatchDialog.tsx::problemHelp` | — | 코드 |
| 웹은 실패한 묶음에서 빠진 대만 다시 보낸다 | `web/src/vmBuilder/BatchDialog.tsx::BatchDialog` `web/src/vmBuilder/model/batch.ts::missingNames` `web/src/vmBuilder/model/batch.ts::batchBody` | `web/src/vmBuilder/model/batch.test.ts` `web/src/vmBuilder/BatchDialog.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-17-plan124-bulk-vm-create-design.md`와 계획 `docs/superpowers/plans/2026-12-17-plan124-bulk-vm-create.md`(계획 124)가 모두를
    정했다. 설계 §8.1의 보안 리뷰 반영이 앞 절을 고친다: 실패한 대의 볼륨을 id로 지우기, 사용자마다의 한도, 고정 범위의 네트워크 권한, 볼륨·규칙의 감사
    줄, 사용자마다 검사 한 줄, 고정 주소 다시 보기, 나누기 규칙을 만들어진 대로만 남기기.
  - 대마다의 검사는 계획 71의 만들기 전 미리 확인에 앞 대를 얹은 것이고, Task의 틀은 계획 73의 선언형 적용을 따른다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` "여러 VM 한꺼번에 만들기"의 만들기 항목 — 끝나지 않은 묶음이 그 사용자의 것 2개면 409다 — 코드는 요청을 받은 노드가 받은 묶음만
    센다. 다른 노드로 보내면 셋째 묶음도 받고, 그때는 클러스터 한도 3개만 막는다. `crates/orbivisor-api/src/vm_batches.rs::of_user`
  - 같은 곳, 설계 §5 — 노드가 다시 시작해 계획이 사라지면 `vm_batch_expired`다 — 도는 중이던 Task는 공통 규칙대로 `task_interrupted`로 끝나고,
    `vm_batch_expired`는 아직 시작하지 않은 Task에만 나온다. `crates/orbivisor-api/src/tasks.rs::start`
  - 설계 §3 — 고정 범위의 시작은 게이트웨이가 아니어야 한다 — 코드는 시작이 게이트웨이와 같아도 받고 그 주소를 건너뛴다.
    `crates/orbivisor-types/src/vm_batch.rs::static_addresses`
  - 설계 §3과 `VmBatchCheck.problems`의 주석(OpenAPI 설명) — 묶음 문제의 자리는 `names`·`quota`·`static_ips.N`·`spread`다 — 코드는 이미지 복사 출처의 문제를
    `volumes.N`으로도 담고, `names`는 쓰지 않는다(이름 문제는 400이거나 그 줄의 `name`이다). `crates/orbivisor-api/src/vm_batches.rs::check_batch`
  - CLI `vm create --count`의 도움말과 설계 §1 — 2~100대다 — 1도 받는다(안내서와 API는 1~100). `crates/orbivisorctl/src/cli.rs::batch_names`
  - `docs/guide/vms.md` "여러 VM 한꺼번에 만들기"의 API 항목 — 대마다의 검사는 만들기 전 미리 확인과 같다 — 머신을 정할 수 없을 때 미리 확인은 200에 `at`
    `compute`인 문제를 담고, 묶음은 요청 전체를 400으로 거절한다. `crates/orbivisor-api/src/vm_batches.rs::check_batch`
  - `POST /vm-batches`의 OpenAPI 설명 — 끝나지 않은 묶음 Task가 3개면 409 `too_many_batches`다 — 요청을 받은 노드에 그 사용자의 것이 2개일 때도 같은
    409다. `crates/orbivisor-api/src/vm_batches.rs::create_vm_batch`
  - 웹의 `vm_batch_partial` 고치는 법 문구(`web/src/tasks/failures/i18n/ko.json`) — 여러 대 만들기에서 "빠진 대 다시 만들기"를 누른다 — 그 단추는 묶음을
    보낸 대화상자에만 있고, 닫은 뒤에는 돌아갈 길이 없다. `web/src/vmBuilder/BatchDialog.tsx::BatchDialog`
  - 설계 §6 웹 — 이름 칸이 이름 틀로 바뀌고, 직접 고친 디스크 이름과 있는 볼륨 디스크는 막는 문제이며, 만들면 VM 목록으로 간다 — 이름 틀은 대화상자의 칸이고,
    그런 디스크는 웹이 막지 않아 서버의 400이나 줄의 오류로 보이며, Task가 성공한 뒤에 목록으로 간다. `web/src/vmBuilder/model/batch.ts::batchBody`
  - 설계 §4 — 평문 비밀번호는 요청을 받을 때 한 번 해시한다 — 검사를 지난 뒤 대마다 다른 솔트로 해시한다(안내서는 맞다).
    `crates/orbivisor-api/src/vm_batches.rs::hash_password`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 미리 보기와 만들기는 같은 검사를 쓴다: "미리 보기의 답"의 `volumes`와 노드 칸, "경고만 있다"의 만들기.
  - 미리 보기는 리소스를 만들지 않고 감사에도 남지 않는다: 볼륨을 만들지 않는 것(시험은 볼륨 없는 본문으로 VM과 배치 규칙의 수만 본다).
  - 한 묶음은 서로 다른 이름 1~100개다: 시험은 `POST /vm-batches`만 부른다. "이름 틀은 서버가 풀지 않는다".
  - 새 볼륨은 대마다 따로 만든다: "한 대뿐인 묶음", "볼륨이 너무 많다", "복사할 이미지가 틀렸다", "레이블".
  - 본문을 풀 수 없거나 만들 폴더의 권한이 없으면 답 대신 오류다: 시험은 403과 404를 모두 통과시킨다. "폴더를 적지 않았다", "풀 권한이 없다", "이름 하나가
    이미 있다", "머신을 정할 수 없다", 스펙을 풀 수 없는 400.
  - 뒤의 대는 앞의 대가 만들어진 것으로 보고 검사한다: "스펙에 MAC을 적었다", "이름이 이미 있는 앞 줄도 센다", "있는 볼륨 하나를 모든 대에 적었다".
  - 폴더 할당량은 묶음의 합계로 한 번 본다: 새 볼륨의 크기를 더하는 것(시험의 할당량은 VM 수뿐이다).
  - 고정 범위는 붙일 수 있는 서브넷 없는 네트워크에만 준다: 시험은 403과 404를 모두 통과시킨다. IPAM 네트워크의 400, "범위를 주지 않은 NIC".
  - 고정 범위의 값은 IPv4 서브넷 안의 쓸 수 있는 주소다: "NIC보다 많은 범위". API의 400은 브로드캐스트만 시험하고 나머지는 단위 시험이 오류 종류로 본다.
  - 고정 범위는 시작부터 다음 빈 주소를 차례로 준다: "클러스터가 아는 주소"의 템플릿 빼기와 NIC 주소.
  - 대마다 cloud-init에 제 이름과 고정 주소를 넣는다: "cloud-init을 적지 않았다", "IPv6 설정도 적었다".
  - 평문 비밀번호는 Task를 만들기 전에 대마다 해시로 바꾼다: "이미 해시다".
  - 규칙을 쓸 수 있으면 나누기 규칙을 남긴다: "일부만 만들어졌다", "규칙을 남길 수 없다", "긴 이름", 규칙의 종류 `soft-anti-affinity`(시험은
    이름과 `vms`만 본다).
  - 끝나지 않은 묶음의 수를 제한한다: "클러스터의 넷째 묶음", "함께 들어온 요청", "미리 보기".
  - Task는 만든 사용자의 권한으로 대마다 볼륨과 VM을 차례로 만든다: "진행 표시", "그사이 권한을 잃었다", "미리 본 SDN 주소와 노드는
    예상이다", "설정 이력의 출처", 대와 볼륨의 차례.
  - 실패한 대를 건너뛰고 나머지를 만든다: "여러 대가 다른 까닭으로 실패한다", "새 볼륨을 만들지 못했다", `reason`의 값.
  - 실패한 대가 만든 볼륨만 지운다: "같은 이름의 남의 볼륨", "지우지 못했다", `storage.allocate` 확인.
  - 감사에 묶음 한 줄과 대마다의 결과를 남긴다: 요청 줄의 설명, Task id, "그 밖의 줄".
  - CLI는 이름 틀을 펼쳐 묶음 하나를 보낸다: `--no-spread`, 둘째 `--new-disk`와 `boot_order`, `--count 101`, "있는 볼륨을 붙이려 한다". `--pad 7`은 단위 시험이 틀 펼치기 함수로만 본다.
  - CLI는 표로 미리 보이고 결과를 4시간까지 기다린다: "만들기", "만들기가 409로 거절됐다", "4시간이 지났다", "JSON으로 미리 본다", 끝 코드의 값(시험은 실패로 끝나는 것만 본다).
  - 웹은 실패한 묶음에서 빠진 대만 다시 보낸다: 다시 만들기 단추와 보내는 요청(시험은 빠진 이름 셈, 준 이름만 담는 본문, 실패 까닭의 문구를 따로 본다),
    "만드는 중", "모두 만들었다".
  - 근거가 `코드`인 "웹은 오류 없는 미리 보기를 받은 뒤에만 만들기를 연다"에도 일부를 보는 시험이 있다: `web/src/vmBuilder/BatchDialog.test.tsx`(`no_node`의 짧은
    문구, "문제의 설명", 미리 보기가 `ok`이면 단추가 풀림)와 `web/src/vmBuilder/model/batch.test.ts`(기본 틀과 자릿수, `{name}` 바꾸기, 비밀번호 빼기, 틀린 이름 틀은
    빈 목록). 오류가 있을 때 단추가 눌리지 않는 것은 시험이 없다.
- **다루지 않는 것**:
  - VM 하나 만들기의 검증과 `vm create`의 나머지 옵션 — `vm-config`
  - 대마다 돌리는 검사의 항목과 자리 이름, `node`·`start_node`를 볼 수 있는 조건 — `vm-create-check`, 만들기 화면의 나머지 — `vm-create-wizard`
  - cloud-init 칸의 뜻과 호스트 이름 기본값 — `install-media`, 템플릿에서 만들기 — `templates-clones`
  - 볼륨 만들기의 검증과 만들 노드(로컬 풀의 새 디스크는 API 노드에 생겨 그 노드에 VM이 묶인다) — `volumes`, 이미지 볼륨 복사 `volume-copy` — `volume-snapshots`
  - 오버커밋 한도의 셈과 거절 — `overcommit`, 노드 점수 — `placement-scoring`, 배치 규칙의 뜻과 나중의 적용 — `placement-rules`
  - 할당량의 셈 — `folder-quotas`, SDN과 서브넷의 주소 주기, 주소 칸 옆 IP 맵(`GET /networks/{key}/ip-map`) — `ipam-dhcp`
  - 복구 보류의 시작과 끝 — `cluster-restore`
  - Task의 줄, 제한 시간이 없는 종류, 재시작으로 끊긴 Task, 취소(묶음 Task는 취소할 수 없다), Task를 읽는 권한,
    CLI가 Task를 기다리는 공통 규칙 — `tasks`
  - 설정 이력의 저장과 보기 — `config-history`
  - 만든 VM 켜기 — `vm-power`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 이미 대장에 있는 것과 뿌리가 같은 것:
    - `Q-17`·`Q-170`: 폴더 권한으로 묶음을 만든 사용자가 그 Task를 읽지 못한다. Task 주인 표에 `VmBatchCreate`가 없어 루트 `cluster.read`로 본다. CLI는 202를 받은 뒤
      첫 Task 조회에서 실패하고, 웹 대화상자는 Task를 찾지 못해 "만드는 중"에 머문다. `crates/orbivisor-api/src/authz/owners.rs::task`,
      `web/src/vmBuilder/BatchDialog.tsx::BatchDialog`
    - `Q-20`: 묶음을 만든 API 토큰이 만료·폐기되거나 지워져도 Task가 남은 대를 계속 만들 수 있다. 권한 색인은 (사용자, 토큰)마다 캐시되고, 폴더·grant·역할·
      그룹·사용자가 바뀌어 새로 지을 때만 토큰을 다시 본다. HTTP 요청은 인증이 만료를 먼저 막지만 Task는 인증을 지나지 않는다.
      `crates/orbivisor-api/src/authz/mod.rs::index`, `crates/orbivisor-api/src/authz/mod.rs::bumps`
    - `Q-199`: 미리 보기가 대기 노드를 깨울 수 있다(DPM이 켜져 있을 때). 줄의 검사가 `no_node`나 `ha_capacity`로 끝나면 만들기와 같이 리더에 자리 부족을 알린다.
      `crates/orbivisor-api/src/vms.rs::no_node_error`, `crates/orbivisor-api/src/vms.rs::check_ha_capacity`
    - `Q-6`: 오버커밋 한도가 있으면, 꺼진 채 만들 줄의 경고 `overcommit`이 hard 배치 규칙만 막았을 때도 붙을 수 있다.
      `crates/orbivisor-api/src/scheduler.rs::overcommit_hint_for`
    - `Q-216`(켜기 미리 보기의 `Q-200`과 같은 갈래): 미리 보기는 복구 보류를 보지 않는다. 보류 중 루트 `cluster.admin`이 없는 사용자의 켜진 채 만들기는 미리 보기가 `ok` `true`인데 만들기는 409
      `restore_hold`다(`POST /vm-checks`도 같다). `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`
    - `Q-213`·`Q-215`: 암호화 요청의 일부와 GPU·노드 그룹 권한을 보지 않는 것은 묶음의 미리 보기도 같다. 그 대는 Task가 만들 때 실패한다.
  - 결함 의심: 도는 중에 orbivisord가 다시 뜨면 만들던 대의 새 볼륨이 남아 다시 만들기를 막는다 · 묶음 Task에는 끊긴 뒤의 뒷정리가 없어 그 대의 끝난 볼륨이
    남는다. 끝나지 않은 볼륨도, 그 볼륨 Task가 아직 `pending`이었거나 다른 노드에서 돌면(RBD·공유 LVM 풀은 id가 가장 작은 노드) 끝까지 만들어져 남는다. 같은
    이름으로 다시 만들면 그 줄이 `name_taken`이라 409 `vm_batch_invalid`다 · 실패한 대의 볼륨은 지우고, 설계 §5는 노드가 다시 시작한 뒤에도 웹이 빠진
    이름만 다시 만든다고 한다 · `crates/orbivisor-api/src/tasks.rs::cleanup`, `crates/orbivisor-api/src/vm_batches.rs::one`,
    `crates/orbivisor-api/src/volumes.rs::pool_node`
  - 결함 의심: 이름 틀이 틀려도 웹의 만들기 단추가 눌린다 · `ok`인 미리 보기를 받은 뒤 틀에서 `{n}`을 지우면 앞의 답이 남아 "0대 만들기"가 눌리고, `names`가
    빈 본문을 보내 400을 받는다 · 화면은 틀이 틀렸다고 알리면서 단추는 막지 않는다(잘못 만들어지는 VM은 없다) ·
    `web/src/vmBuilder/BatchDialog.tsx::BatchDialog`
  - 결함 의심: 시작 전에 리더가 끝낸 묶음이 사용자 한도에 계속 세어진다 · 사용자 한도는 노드 메모리의 표를 세고 이 표는 Task를 돌린 뒤나 만들지 못했을 때만
    지운다. 노드가 오래 오프라인으로 보여 리더가 `pending` Task를 실패로 끝내면 항목이 남아, 두 번이면 그 사용자는 orbivisord를 다시 시작할 때까지 그
    노드에서 409 `too_many_batches`를 받는다 · 한도는 끝나지 않은 묶음을 센다고 한다 · `crates/orbivisor-api/src/vm_batches.rs::of_user`,
    `crates/orbivisor-api/src/tasks.rs::begin`, `crates/orbivisor-api/src/janitor.rs::decide`
  - 결함 의심: 본문의 cloud-init 고정 주소가 모든 대에 똑같이 들어간다 · LAN NIC의 `cloud_init.networks[]`에 고정 IPv4 주소를 적고 고정 범위를 주지 않으면 모든
    대가 같은 주소로 만들어진다. 문제도 경고도 없고, 줄의 `ips`가 비어 웹 표는 "DHCP", CLI 표는 `dhcp`로 보인다 · 같은 자리의 MAC은 둘째 줄부터 막고, 고정
    범위는 다른 VM의 cloud-init 주소를 피한다. 다른 VM과 겹치는 cloud-init 주소를 보지 않는 것은 한 대 만들기도 같지만, 요청 하나가 겹침을 만들고 표가
    DHCP로 보이는 것은 묶음만의 것이다 · `crates/orbivisor-api/src/vm_batches.rs::one_spec`, `crates/orbivisor-api/src/vm_batches.rs::check_batch`,
    `web/src/vmBuilder/BatchDialog.tsx::BatchDialog`, `crates/orbivisorctl/src/cli.rs::print_batch_check`
  - 결함 의심: 웹의 여러 대 만들기가 고른 장애 영역을 버린다 · 배치에서 영역을 고르고 만들 개수를 2 이상으로 두면 영역 규칙이 묶음 본문에 들어가지 않아, "꼭"이어도
    다른 영역에 놓일 수 있고 알리지 않는다 · 한 대 만들기는 규칙을 VM보다 먼저 만들고 미리 확인에도 넣는다 ·
    `web/src/vmBuilder/model/batch.ts::batchBody`, `web/src/vmBuilder/model/requests.ts::zoneRule`
  - 결함 의심: CLI의 `--new-disk`가 `vm create`의 다른 옵션과 맞물리지 않는다 · `--boot disk,cdrom`은 `the VM has no disk0`으로 끝난다. `--cdrom`과 `--boot cdrom`은
    CD와 첫 새 디스크가 함께 `boot_order` 1이라 거절된다. `--preset windows11`이어도 새 디스크는 `virtio-blk`다. `--encrypt`는 VM에만 붙어 모든 줄이
    `disk_not_encrypted`다 · 새 디스크를 이 옵션들을 적용한 뒤에 더한다. 프리셋의 주석은 디스크를 SATA로 한다고 한다(한 대 만들기의 `--disk`는 맞물린다) ·
    `crates/orbivisorctl/src/cli.rs::batch_body`, `crates/orbivisorctl/src/media.rs::parse_boot`, `crates/orbivisorctl/src/firmware.rs::apply_preset`
  - 결함 의심: 암호화 이미지를 복사하는 암호화 VM 묶음을 잘못 거절한다 · `volumes[].source`가 암호화 볼륨이고 `volumes[].spec.encryption`을 비우면 볼륨 만들기는
    원본의 공급자로 암호화하는데, 묶음의 검사는 그 볼륨을 평문으로 보아 줄마다 `disk_not_encrypted`다(`encryption`을 `{}`로 적으면 지난다) · 볼륨 만들기의
    주석은 요청이 없어도 원본 공급자로 암호화한다고 한다 · `crates/orbivisor-api/src/vm_batches.rs::check_batch`,
    `crates/orbivisor-api/src/volumes.rs::create_volume`, `crates/orbivisor-api/src/vms.rs::check_encrypted_disks`
  - 의문: 미리 보기가 남긴다고 한 나누기 규칙을 끝에 만들지 못해도(그사이 같은 이름이 생김 등) Task는 경고 없이 `succeeded`이고 노드 로그에만 남는다 · 의도인지
    적은 곳을 찾지 못했다 · `crates/orbivisor-api/src/vm_batches.rs::execute`
  - 의문: 풀의 남은 공간을 묶음의 합계로 보지 않는다 · 경고 `pool_space`는 새 볼륨 하나하나를 남은 공간과 견주어, 100 GiB 남은 풀에 8 GiB 디스크 100개를 만들어도
    경고가 없다 · 할당량은 합계로 본다. 디스크가 여럿인 VM 하나의 `POST /vm-checks`도 같은 검사라 뿌리는 묶음만의 것이 아니다 ·
    `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`
  - 의문: `cloud_init.user_data`가 사용자·비밀번호·SSH 키를 가린다는 경고가 묶음에는 없다 · 한 대 만들기는 응답 머리 `orbivisor-warning`으로 알리는데 묶음 Task는 그
    답을 버리고, 미리 보기에도 없다(웹은 화면에서 따로 알린다) · 같은 스펙인데 한 대일 때만 서버가 알린다 · `crates/orbivisor-api/src/vm_batches.rs::one`,
    `crates/orbivisor-api/src/vms.rs::user_data_warning`
