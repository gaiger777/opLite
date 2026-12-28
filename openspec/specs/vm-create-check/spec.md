# vm-create-check

> 기준 main `79184548` (2026-12-27) · 도메인 compute · 계보 계획 71, 77, 86, 94, 104 · 안내서 `docs/guide/vms.md#만들기-전-미리-확인`

## Purpose

VM을 만들기 전에 서버가 만들기의 검사를 미리 돌려(빠진 검사는 확인 메모) 문제를 화면의 자리마다 모아 주는 확인이다. VM을 만드는
사용자가 웹의 만들기 화면에서, 스크립트를 쓰는 사용자가 CLI의 `--dry-run`과 API에서 쓴다. 확인은 아무것도 만들지 않고 답을 잡아
두지도 않는다.

## Requirements

### Requirement: 확인은 아무것도 만들지 않고 찾은 문제를 모아 답한다

API는 `POST /vm-checks`를 받으면 VM·볼륨·배치 규칙·Task를 만들지 않고 만들 VM(`spec`)과 그 앞에 만들 볼륨(`volumes`)·배치 규칙(`rules`)을
함께 검사해, 문제가 있어도 200과 문제 목록 `problems`로 답해야 한다(SHALL).

#### Scenario: 통과하는 요청

- **GIVEN** 노드 `node1`의 풀 `local`이 준비되어 있다
- **WHEN** 관리자가 새 볼륨 `web-disk0`(1 GiB)을 `volumes`에 싣고 그 볼륨을 디스크로 쓰는 VM `web`을 확인한다
- **THEN** 200이고 `ok`는 `true`, `problems`는 빈 배열이다
- **AND** VM·볼륨·배치 규칙·Task의 수는 그대로이고, 같은 본문으로 `POST /volumes`와 `POST /vms`를 부르면 만들어진다

#### Scenario: 문제가 있는 요청

- **WHEN** 관리자가 이미 있는 이름 `web`으로 확인한다
- **THEN** 200이고 `ok`는 `false`, `problems`에 `at` `name`·`code` `name_taken`·`level` `error`가 있다

#### Scenario: 평문 비밀번호

- **WHEN** `cloud_init.password`에 평문을 넣어 확인한다
- **THEN** 해시하지 않고 검사를 이어 간다
- **AND** 가린 값 `********`을 넣으면 200이고 `problems`에 `at` `spec`·`code` `invalid_request`가 있다

### Requirement: 경고는 통과를 막지 않는다

API는 만들기가 받을 요청이지만 알릴 것이 있으면 그 문제를 `level` `warn`으로 더하고, `level`이 `error`인 문제가 하나도 없으면 `ok`를
`true`로 답해야 한다(SHALL).

#### Scenario: 풀에 남은 공간이 새 디스크보다 적다

- **GIVEN** 볼륨을 둘 노드가 풀 `local`의 남은 공간을 512 MiB로 알렸다
- **WHEN** `local`에 1 GiB 볼륨을 만들어 붙이는 VM을 확인한다
- **THEN** `problems`는 `at` `disks.0`·`code` `pool_space`·`level` `warn` 하나이고 `ok`는 `true`다

#### Scenario: 복제 대상에 GPU 자리가 없다

- **GIVEN** GPU를 청구하고 복제 대상을 둔 VM이고, 대상 노드에는 그 GPU를 줄 자리가 없다
- **WHEN** 루트 `cluster.read`가 있는 사용자가 확인한다
- **THEN** `at` `replication`·`code` `replica_no_gpu`인 경고가 있고 `ok`는 그대로 `true`다

### Requirement: 만들 권한이 없는 폴더의 확인은 거절한다

API는 `spec.folder`의 `vm.create` 권한이 없는 요청을, 그때까지 찾은 문제를 알리지 않고 만들기와 같은 오류로 거절해야 한다(SHALL).

#### Scenario: 다른 팀의 폴더

- **GIVEN** 사용자 `alice`는 폴더 `mine`에서만 VM을 만들 수 있다
- **WHEN** `alice`가 폴더 `theirs`로 확인한다
- **THEN** 폴더를 읽을 수 있으면 403 `forbidden`, 읽을 수 없으면 404다

#### Scenario: 폴더를 주지 않았다

- **WHEN** 폴더에서만 만들 수 있는 `alice`가 `folder` 없이 확인한다
- **THEN** 400 `folder_required`다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 확인한다
- **THEN** 401이다

### Requirement: 모든 노드가 기능을 알릴 때만 확인한다

API는 기능 `vm-check`(`spec.folder`가 있으면 `folders`도)를 알리지 않은 노드가 위트니스를 포함해 하나라도 있으면 확인을 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** `vm-check`를 알리지 않은 노드가 있다
- **WHEN** `POST /vm-checks`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 같은 VM의 `POST /vms`는 201이다

#### Scenario: 폴더를 모르는 노드가 있다

- **GIVEN** 모든 노드가 `vm-check`를 알리지만 한 노드가 `folders`를 알리지 않았다
- **WHEN** `spec.folder`를 적어 확인한다
- **THEN** 문제 목록이 아니라 409 `cluster_upgrading`이다

### Requirement: 풀 수 없거나 너무 큰 본문은 받지 않는다

API는 `volumes`나 `rules`가 16개를 넘거나 본문에 모르는 칸이 있거나 `spec`을 VM 스펙으로 풀 수 없으면 확인을 400으로 거절해야 한다(SHALL).

#### Scenario: 만들 것의 수

- **WHEN** `volumes`와 `rules`를 16개씩 실어 확인한다
- **THEN** 200이다
- **AND** 둘 가운데 하나라도 17개면 400 `invalid_request`다

#### Scenario: 모르는 칸

- **WHEN** 본문에 `"extra": 1`을 더해 확인한다
- **THEN** 400이다

### Requirement: 문제마다 만들기 화면의 자리와 만들기의 오류 코드를 붙인다

API는 문제마다 고칠 자리 `at`, 만들기가 낼 오류 코드 `code`와 글 `message`를 싣고, 자리와 코드가 같은 문제는 먼저 찾은 하나만 남겨야 한다(SHALL).

#### Scenario: 코드로 정하는 자리

- **WHEN** 준비 단계가 오류를 낸다
- **THEN** `mac_in_use`·`ip_in_use`·`ip_exhausted`·`ips_without_subnet`·`invalid_qos`·`qos_dscp_needs_sdn`·`qos_unsupported`·
  `firewall_unsupported`와 `network_`로 시작하는 코드는 `nics`에 붙는다
- **AND** `volume_in_use`·`volume_not_ready`를 비롯해 `volume_`으로 시작하는 코드와 `pool_unavailable`·`pool_space`는 `disks`, `cdrom_local`은
  `cdroms`, `cloud_init_managed_nic`은 `cloudInit`에 붙는다
- **AND** `no_node`·`node_unavailable`·`no_capacity`·`placement_rule`·`rule_conflict`·`machine_arch_mismatch`는 `placement`, `cpu_`로 시작하는
  코드와 `unknown_cpu_model`·`unknown_cpu_flag`·`invalid_cpu_flags`·`invalid_numa`·`invalid_host_resources`·`host_cpus_in_use`·
  `hugepages_in_use`는 `compute`에 붙는다
- **AND** `ha_`로 시작하는 코드는 `protection`, `replication_unsupported`는 `replication`, `quota_exceeded`는 `quota`, `name_taken`은 `name`,
  `cluster_upgrading`과 줄을 가리키지 못한 `invalid_request`는 `spec`에 붙는다

#### Scenario: 오류 글이 가리키는 줄

- **GIVEN** `spec.disks`가 `a`, `b`이고 `spec.cdroms`의 첫 매체가 `x.iso`다
- **WHEN** 준비 단계의 오류 글이 `volume "b" is already attached to VM "a"`다
- **THEN** 자리는 `disks.1`이다(뒤에 나온 VM 이름 `a`는 보지 않는다)
- **AND** `volume "x.iso" not found`의 자리는 `cdroms.0`이다

#### Scenario: 화면이 제 말로 옮길 값

- **WHEN** 만들 규칙 `web-zone`을 지킬 노드가 없어 `placement_rule`이 난다
- **THEN** 그 문제의 `params.rules`는 `web-zone`이다
- **AND** `params`는 `ha_capacity`(`need_mib`·`capacity_mib`·`reserve_mib`·`used_mib`·`group`)와 `quota_exceeded`(`dimension`·`limit`·`used`)에도
  있고, 옮길 값이 없는 문제에는 칸이 없다

#### Scenario: 권한이 모자란 NIC의 세부 칸

- **WHEN** 첫 NIC에 붙일 권한이 없는 보안 그룹을 적거나, 네트워크를 고칠 권한 없이 `allowed_addresses`를 적는다
- **THEN** 자리는 `nics.0.security_groups`나 `nics.0.allowed_addresses`다

### Requirement: 머신을 정하지 못하면 이름과 머신의 문제만 답한다

API는 `spec.machine`이 없고 지정한 노드나 클러스터의 아키텍처로 머신을 정할 수 없으면, 만들 권한을 확인한 뒤 이름 문제와 `at` `compute`의
문제만 담아 답해야 한다(SHALL).

#### Scenario: 아키텍처가 섞인 클러스터

- **GIVEN** aarch64 노드와 x86_64 노드가 함께 있다
- **WHEN** `machine`과 `node` 없이 VM `db`를 확인한다
- **THEN** 200이고 `problems`는 `at` `compute`·`code` `invalid_request` 하나이며 `ok`는 `false`다

### Requirement: 권한 거절이 있으면 더 깊은 검사를 하지 않는다

API는 붙이거나 만들 것, CPU 플래그, 노드 자원과 커널 공유 컨테이너 권한 가운데 403이나 404로 거절된 것이 하나라도 있으면, 거절을 자리마다 모두 담되 할당량·배치·주소 검사는 하지 않고
`node`·`machine`·`cpu_model`을 `null`, `ips`를 빈 배열로 답해야 한다(SHALL).

#### Scenario: 볼 수 없는 볼륨

- **GIVEN** 볼륨 `secret-disk`는 `alice`가 볼 수 없는 폴더의 VM `payroll`이 쓴다
- **WHEN** `alice`가 그 볼륨을 디스크로 적어 확인한다
- **THEN** `problems`는 `at` `disks.0`·`code` `not_found` 하나이고 글은 만들기의 404와 같다
- **AND** 답에 `payroll`이나 `volume_in_use`가 나오지 않는다

#### Scenario: 볼 수 없는 네트워크의 주소

- **WHEN** `alice`가 볼 수 없는 SDN 네트워크의 NIC를 주소 없이, 또는 서브넷 안팎의 주소를 적어 확인한다
- **THEN** 세 경우 모두 `problems`는 `at` `nics.0`·`code` `not_found` 하나이고 `ips`는 빈 배열이다

#### Scenario: 거절이 여럿이다

- **GIVEN** `alice`는 볼륨 `a`의 풀을 보기만 할 수 있고 볼륨 `b`는 볼 수 없다
- **WHEN** 디스크를 `b`, `a` 차례로 적어 확인한다
- **THEN** `problems`는 `disks.0`의 `not_found`와 `disks.1`의 `forbidden` 둘이다(만들기는 첫 거절 하나만 답한다)

#### Scenario: 관리자만 켤 수 있는 CPU 플래그

- **GIVEN** `alice`는 폴더에서 VM을 만들 수 있지만 클러스터 관리자가 아니다
- **WHEN** 관리자만 켤 수 있는 CPU 플래그를 켜서 확인한다
- **THEN** `at` `compute`의 `cpu_flag_restricted`가 있고 `machine`은 `null`이다

#### Scenario: 노드 자원을 쓸 권한이 없다

- **GIVEN** `alice`에게 VM을 만들 폴더의 `vm.dedicated`가 없다
- **WHEN** 전용 CPU처럼 노드 자원을 쓰는 VM을 확인한다
- **THEN** `at` `compute`의 403 거절이 있고 `machine`은 `null`이다

#### Scenario: 커널 공유 컨테이너를 만들 권한이 없다

- **WHEN** 폴더의 `vm.create`는 있으나 `vm.container`가 없는 주체가 커널 공유 컨테이너를 미리 확인한다
- **THEN** `compute`에 `forbidden` 문제가 생긴다. 강한 격리에는 이 추가 권한이 필요 없다

### Requirement: 거절이 없으면 할당량과 준비 단계의 문제를 함께 알린다

API는 권한 거절이 없으면 디스크로 적은 만들 볼륨의 크기까지 더한 폴더 할당량 문제와, 만들기의 준비 단계가 낸 첫 오류를 한 답에 함께 담아야 한다(SHALL).

#### Scenario: 할당량과 없는 ISO

- **GIVEN** 폴더 `team`의 메모리 할당량이 128 MiB다
- **WHEN** 256 MiB VM을 틀린 이름과 없는 ISO로 확인한다
- **THEN** `problems`는 차례로 `name`, `quota`의 `quota_exceeded`, `cdroms.0`의 `invalid_request` 셋이다

#### Scenario: 준비 단계의 문제가 둘이다

- **WHEN** 없는 네트워크와 없는 볼륨을 함께 적어 확인한다
- **THEN** 준비 단계의 문제는 먼저 걸린 네트워크 하나만 나온다

#### Scenario: 아직 없는 볼륨의 디스크 할당량

- **GIVEN** 폴더의 디스크 할당량이 10 GiB 남았다
- **WHEN** 20 GiB 볼륨을 `volumes`에 싣고 그 볼륨을 `spec.disks`에도 적어 확인한다
- **THEN** `at` `quota`·`code` `quota_exceeded`가 있다

### Requirement: 만들 볼륨은 볼륨 만들기의 검사를 거쳐 준비된 볼륨으로 본다

API는 `volumes`의 볼륨마다 풀이 있는지와 풀의 할당 권한을 먼저 보고 이름·크기·형식 같은 `POST /volumes`의 검사를 돌려, 문제를 그 볼륨을
가리키는 `disks.N`(없으면 `disks`)에 붙이고 풀을 쓸 수 있는 볼륨은 준비된 볼륨으로 얹어 나머지를 검사해야 한다(SHALL).

#### Scenario: 없는 풀

- **WHEN** 없는 풀 `nope`에 만들 볼륨을 싣는다
- **THEN** `problems`는 `disks.0`의 `invalid_request` 하나이고 권한 거절처럼 준비 단계를 돌리지 않아 `machine`은 `null`이다

#### Scenario: 이미 있는 이름

- **GIVEN** 볼륨 `web-disk0`이 이미 있다
- **WHEN** 같은 이름의 볼륨을 `volumes`에 싣는다
- **THEN** `disks.0`의 `name_taken`이 있다

#### Scenario: 볼 수 없는 풀에 틀린 볼륨

- **GIVEN** 풀 `local`이 `alice`가 볼 수 없는 폴더에 있다(폴더가 없는 풀은 공간의 구성원이면 VM 디스크에 쓸 수 있다)
- **WHEN** `alice`가 `local`에 크기 0인 볼륨이나 이름이 틀린 볼륨을 싣는다
- **THEN** 크기나 이름의 문제 대신 `disks.0`의 거절(`forbidden`이나 `not_found`) 하나만 나오고, 풀이 노드 로컬인지 드러나지 않는다

### Requirement: 만들 배치 규칙은 규칙을 만들 수 있는 사용자의 것만 얹는다

API는 `rules`의 규칙마다 배치 규칙의 쓰기 권한과 만들기 검사를 보아 문제를 `placement`에 붙이고, 권한이 있는 사용자의 규칙만 노드를 고르는
검사에 얹어야 한다(SHALL).

#### Scenario: 영역 규칙이 노드를 고른다

- **GIVEN** 노드 `node1`의 레이블이 `zone=a`다
- **WHEN** 관리자가 `node_tag` `zone=a`인 `node-affinity` 규칙을 실어 켜진 VM을 확인한다
- **THEN** `ok`는 `true`, `node`는 `node1`이고 규칙은 만들어지지 않는다

#### Scenario: 맞는 노드가 없는 규칙

- **WHEN** 같은 규칙을 `zone=b`로 싣는다
- **THEN** `problems`는 `placement`의 `rule_conflict`와 `placement_rule` 둘이다

#### Scenario: 규칙의 이름

- **WHEN** 관리자가 이미 있는 배치 규칙의 이름이나 형식이 틀린 이름으로 규칙을 싣는다
- **THEN** 앞은 `placement`의 `name_taken`, 뒤는 `placement`의 `invalid_request`가 있다

#### Scenario: 규칙을 만들 수 없는 사용자

- **GIVEN** `alice`는 배치 규칙을 만들 수 없고 VM `payroll`을 볼 수 없다
- **WHEN** `alice`가 `payroll`과 떨어뜨리는 규칙을 싣고 노드를 정해 확인한다
- **THEN** `problems`는 `placement`의 `forbidden` 하나이고, 답은 `payroll`이 그 노드에서 도는지 드러내지 않는다

### Requirement: 암호화 요청은 키를 만들지 않고 받을 수 있는지만 본다

API는 `spec.encryption`이 요청 꼴(`{}`나 `{"provider": 이름}`)이면 모든 노드가 `disk-encryption`을 알리는지와 그 키 공급자가 있는지를 보고,
데이터 키를 만들지 않은 채 문제를 `at` `spec`에 붙여야 한다(SHALL).

#### Scenario: 기본 공급자로 확인한다

- **GIVEN** 모든 노드가 `disk-encryption`을 알리고 기본 키 공급자가 있다
- **WHEN** 디스크가 모두 암호화 볼륨인 VM을 `"encryption": {}`로 확인한다
- **THEN** `ok`는 `true`이고 `problems`는 빈 배열이다

#### Scenario: 없는 공급자

- **WHEN** `"encryption": {"provider": "nope"}`로 확인한다
- **THEN** 200이고 `ok`는 `false`이며 첫 문제의 글에 `nope`가 있다

#### Scenario: 쓸 공급자나 기능이 없다

- **WHEN** 기본 공급자가 없는데 `{}`로 확인하거나, `disk-encryption`을 알리지 않은 노드가 있을 때 확인한다
- **THEN** 앞은 `at` `spec`의 `no_key_provider`, 뒤는 `at` `spec`의 `cluster_upgrading`이다

#### Scenario: 평문 디스크가 섞였다

- **WHEN** `"encryption": {}`인 VM이 암호화하지 않은 볼륨을 디스크로 쓴다
- **THEN** `code` `disk_not_encrypted`인 오류가 있다

### Requirement: 통과한 확인은 채울 값과 놓일 노드를 예상으로 알린다

API는 준비 단계를 지난 요청의 답에 채운 머신 `machine`, 버전 모델로 고정한 `cpu_model`, NIC마다 받을 주소 `ips`와 놓일 노드의 이름을 싣고
아무것도 잡아 두지 않아야 한다(SHALL).

#### Scenario: 켜진 채 만들 VM

- **WHEN** 관리자가 `power` `running`, `node`와 `machine` 없이 확인한다
- **THEN** `node`는 스케줄러가 고를 `node1`, `machine`은 클러스터 아키텍처의 머신이고 `cpu_model`이 있으며, 주소를 받지 않는 NIC의 `ips` 칸은
  빈 배열이다
- **AND** `start_node` 칸은 없다

#### Scenario: 꺼진 채 만들 VM

- **WHEN** 관리자가 `power` `stopped`, `node` 없이 확인한다
- **THEN** `node`는 `null`이고 `start_node`가 지금 켜면 놓일 `node1`이다

#### Scenario: 꺼진 채 노드를 정했다

- **WHEN** `power` `stopped`에 `node`를 적어 확인한다
- **THEN** `node`는 그 노드의 이름이고 `start_node` 칸은 없다

#### Scenario: 꺼진 채 만들 VM을 받을 노드가 없다

- **WHEN** 지금 켤 수 있는 노드가 하나도 없는 VM을 `power` `stopped`, `node` 없이 확인한다
- **THEN** `ok`는 `true`이고 `start_node` 칸이 없으며, 까닭이 오버커밋 한도가 아니면 문제로 적지 않는다

#### Scenario: 오버커밋 한도 때문에만 켤 노드가 없다

- **GIVEN** 꺼진 채 노드 없이 만들 VM을 켤 노드가 오버커밋 한도 때문에만 없다
- **WHEN** 루트 `cluster.read`가 있는 사용자가 확인한다
- **THEN** `ok`는 `true`이고 `at` `placement`·`code` `overcommit`·`level` `warn`인 문제가 있다
- **AND** 그 `params`에는 VM의 몫 `need_vcpus`·`need_mib`와 `node`·`left_vcpus`·`vcpus`·`left_mib`·`total_mib`가 있다

#### Scenario: 서브넷이 있는 네트워크의 NIC

- **WHEN** IPv4 서브넷이 있는 SDN 네트워크의 NIC를 주소 없이 확인한다
- **THEN** 그 NIC의 `ips` 칸은 만들면 받을 서브넷의 가장 낮은 빈 주소이고, 그 주소는 잡히지 않는다

### Requirement: 노드 이름을 볼 수 없는 사용자에게는 노드를 알리지 않는다

API는 루트 `cluster.read`가 없는 사용자의 확인에는 `node`를 `null`로 두고 `start_node`를 싣지 않으며, 놓을 노드가 없는 까닭에서 노드마다의
내용을 빼야 한다(SHALL).

#### Scenario: 폴더 사용자의 확인

- **GIVEN** `alice`는 폴더 `team`에서 VM을 만들 수 있지만 루트 `cluster.read`가 없다
- **WHEN** `alice`가 켜진 VM과 꺼진 VM을 차례로 확인한다
- **THEN** 둘 다 `ok`는 `true`이고 `machine`은 있지만, `node`는 `null`이고 `start_node` 칸은 없다

#### Scenario: 놓을 노드가 없다

- **WHEN** 받을 노드가 없는 켜진 VM을 `alice`가 확인한다
- **THEN** `placement`의 `no_node`가 있고 글에 노드 이름이나 노드마다의 까닭이 없다

### Requirement: 확인은 감사 로그에 남지 않는다

API는 `POST /vm-checks`를 감사 로그에 적지 않아야 한다(SHALL).

#### Scenario: 확인하고 만든다

- **WHEN** 관리자가 VM `web`을 확인한 뒤 만든다
- **THEN** 감사 로그에는 `POST /vms`가 있고 `POST /vm-checks`는 없다

### Requirement: CLI의 dry-run은 확인만 보내고 오류가 있으면 실패로 끝난다

CLI는 `vm create`에 `--dry-run`이 있으면(`--count` 없이) VM을 만들지 않고 같은 본문을 `POST /vm-checks`로만 보내 결과를 출력하고, 오류가
있으면 끝 코드 1로 끝나야 한다(SHALL).

#### Scenario: 경고만 있는 확인

- **WHEN** `vm create web --disk web-disk0 --nic lan --dry-run --start`의 답이 경고 하나와 노드 `n3`이다
- **THEN** 본문의 `spec.power`는 `running`이고, 출력은 `AT  CODE  MESSAGE` 표(글 앞에 `warning: `)와 `ok: node n3, cpu host, machine virt`이며
  성공으로 끝난다

#### Scenario: 켜지 않는 확인

- **WHEN** `--start` 없이 `--dry-run`으로 확인해 통과한다
- **THEN** 본문에 `power`가 없고 출력은 `ok: node -, cpu host, machine virt`다

#### Scenario: 오류가 있는 확인

- **WHEN** 답에 오류가 둘 있다
- **THEN** 표를 출력하고 `the check found 2 problem(s); the VM would not be created`로 실패한다
- **AND** `-o json`이면 답을 그대로 출력하고 똑같이 실패한다

#### Scenario: 확인을 모르는 서버

- **WHEN** 서버가 404 `no API at …`이나 409 `cluster_upgrading`으로 답한다
- **THEN** 앞은 `the server does not support --dry-run (POST /vm-checks); upgrade it`, 뒤는
  `the cluster does not support --dry-run until every node is upgraded: …`로 실패한다
- **AND** 볼 수 없는 폴더의 404는 서버의 글 그대로 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 확인은 아무것도 만들지 않고 찾은 문제를 모아 답한다 | `crates/orbivisor-api/src/vm_checks.rs::check_vm` `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vms.rs::hash_password` | `crates/orbivisor-api/tests/vm_checks.rs::a_passing_check_names_the_node_and_creates_nothing` `crates/orbivisor-api/tests/vm_checks.rs::names_and_machines_are_checked_too` `crates/orbivisor-api/src/vms.rs::previews_do_not_hash_passwords` | 시험 |
| 경고는 통과를 막지 않는다 | `crates/orbivisor-api/src/vm_checks.rs::Problems` `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vms.rs::replica_gpu_warnings` | `crates/orbivisor-api/tests/vm_checks.rs::planned_volumes_are_checked_like_volume_creates` `crates/orbivisor-api/src/vm_checks.rs::the_same_slot_and_code_is_kept_once` | 시험 |
| 만들 권한이 없는 폴더의 확인은 거절한다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/authz/mod.rs::require_in_folder` | `crates/orbivisor-api/tests/vm_checks.rs::a_folder_without_vm_create_is_refused` | 시험 |
| 모든 노드가 기능을 알릴 때만 확인한다 | `crates/orbivisor-api/src/vm_checks.rs::check_vm` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-types/src/node.rs::VM_CHECK` | `crates/orbivisor-api/tests/vm_checks.rs::old_nodes_make_the_check_wait_for_the_upgrade` | 시험 |
| 풀 수 없거나 너무 큰 본문은 받지 않는다 | `crates/orbivisor-api/src/vm_checks.rs::VmCheckRequest` `crates/orbivisor-api/src/vm_checks.rs::MAX_PLANNED_VOLUMES` `crates/orbivisor-api/src/vm_checks.rs::MAX_PLANNED_RULES` `crates/orbivisor-api/src/vms.rs::parse_spec` | `crates/orbivisor-api/tests/vm_checks.rs::planned_lists_are_capped` `crates/orbivisor-api/tests/vm_checks.rs::a_folder_without_vm_create_is_refused` | 시험 |
| 문제마다 만들기 화면의 자리와 만들기의 오류 코드를 붙인다 | `crates/orbivisor-api/src/vm_checks.rs::area_of` `crates/orbivisor-api/src/vm_checks.rs::slot_of` `crates/orbivisor-api/src/vm_checks.rs::params_of` `crates/orbivisor-api/src/vms.rs::attachment_problems` | `crates/orbivisor-api/src/vm_checks.rs::each_code_has_its_slot` `crates/orbivisor-api/src/vm_checks.rs::named_items_narrow_the_slot` `crates/orbivisor-api/src/vm_checks.rs::the_same_slot_and_code_is_kept_once` `crates/orbivisor-api/tests/vm_checks.rs::planned_zone_rules_steer_the_node` `crates/orbivisor-api/tests/nic_allowed_addresses.rs::setting_allowed_addresses_needs_network_config` | 시험 |
| 머신을 정하지 못하면 이름과 머신의 문제만 답한다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vms.rs::default_machine` | `crates/orbivisor-api/tests/vm_checks.rs::names_and_machines_are_checked_too` | 시험 |
| 권한 거절이 있으면 더 깊은 검사를 하지 않는다 | `crates/orbivisor-api/src/vm_checks.rs::is_refusal` `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vms.rs::attachment_problems` `crates/orbivisor-api/src/containers.rs::check_privilege` | `crates/orbivisor-api/tests/vm_checks.rs::refused_attachments_do_not_run_the_deeper_checks` `crates/orbivisor-api/tests/vm_checks.rs::independent_problems_are_collected_with_their_slots` `crates/orbivisor-api/tests/vm_checks.rs::creates_keep_the_first_refusal_by_volume_name` | 시험 |
| 거절이 없으면 할당량과 준비 단계의 문제를 함께 알린다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/quota.rs::precheck_new_vm` `crates/orbivisor-api/src/vms.rs::prepare_with` | `crates/orbivisor-api/tests/vm_checks.rs::independent_problems_are_collected_with_their_slots` | 시험 |
| 만들 볼륨은 볼륨 만들기의 검사를 거쳐 준비된 볼륨으로 본다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/volumes.rs::check_new_volume` `crates/orbivisor-api/src/authz/mod.rs::require_vm_disk_pool` | `crates/orbivisor-api/tests/vm_checks.rs::planned_volumes_are_checked_like_volume_creates` `crates/orbivisor-api/tests/vm_checks.rs::planned_volumes_in_hidden_pools_are_refused_before_other_checks` | 시험 |
| 만들 배치 규칙은 규칙을 만들 수 있는 사용자의 것만 얹는다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/placement_rules.rs::check` | `crates/orbivisor-api/tests/vm_checks.rs::planned_zone_rules_steer_the_node` `crates/orbivisor-api/tests/vm_checks.rs::rules_the_caller_may_not_create_do_not_steer_the_check` | 시험 |
| 암호화 요청은 키를 만들지 않고 받을 수 있는지만 본다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/encryption.rs::provider` `crates/orbivisor-api/src/vms.rs::check_encrypted_disks` | `crates/orbivisor-api/tests/hardened.rs::vm_check_accepts_an_encryption_request` | 시험 |
| 통과한 확인은 채울 값과 놓일 노드를 예상으로 알린다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vm_checks.rs::start_node` `crates/orbivisor-types/src/vm_check.rs::VmCheck` | `crates/orbivisor-api/tests/vm_checks.rs::a_passing_check_names_the_node_and_creates_nothing` | 시험 |
| 노드 이름을 볼 수 없는 사용자에게는 노드를 알리지 않는다 | `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/cpu.rs::sees_node_names` `crates/orbivisor-api/src/vms.rs::hide_node_reasons` | `crates/orbivisor-api/tests/vm_checks.rs::planned_zone_rules_steer_the_node` | 시험 |
| 확인은 감사 로그에 남지 않는다 | `crates/orbivisor-api/src/audit.rs::QUIET_CHECK` `crates/orbivisor-api/src/audit.rs::layer` | `crates/orbivisor-api/tests/vm_checks.rs::checks_are_not_audited` | 시험 |
| CLI의 dry-run은 확인만 보내고 오류가 있으면 실패로 끝난다 | `crates/orbivisorctl/src/cli.rs::post_vm_check` `crates/orbivisorctl/src/cli.rs::print_vm_check` | `crates/orbivisorctl/src/cli.rs::vm_create_dry_run_checks_without_creating` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-25-dnd-builder-design.md`(계획 71) 9절이 `POST /vm-checks`, 기능 `vm-check`, CLI `--dry-run`을 만들었다.
    리뷰에서 권한 거절 뒤 멈추기, 16개 상한, 비밀번호를 해시하지 않기가 더해졌다. 나머지 절의 빌더는 `vm-create-wizard`다.
  - 계획 77-5가 `start_node`를 더했다.
  - 계획 86이 경고 `overcommit`, 94-5가 경고 `replica_no_gpu`, 104-4가 암호화 요청(`{}`·`{"provider": 이름}`)의 확인을 더했다.
  - 처음 지도에 있던 계획 120은 백업 보관 달력·배치 규칙·보안 그룹 통신·경보 규칙의 미리 보기이고, 시험 `crates/orbivisor-api/tests/previews.rs`는
    계획 83-3의 폴더 구성원·권한 주기의 미리 보기다. 둘 다 VM 만들기의 확인을 다루지 않아 지도에서 뺐다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md` 만들기 전 미리 확인 — 지금 경고는 `pool_space` 하나 — 코드는 `overcommit`과 `replica_no_gpu`도 경고로 낸다.
  - 같은 절 — cloud-init 비밀번호의 가린 값 `********`은 만들기처럼 400 — 확인은 200이고 `problems`에 `at` `spec`의 `invalid_request`로 담는다.
  - 같은 절과 `crates/orbivisor-types/src/vm_check.rs::VmCheckProblem`의 `at` 목록 — `nics`·`nics.N`까지만 적었다 — 코드는
    `nics.N.security_groups`와 `nics.N.allowed_addresses`도 낸다.
  - 설계 71 9.2 — 준비 단계 오류의 자리에 `node_maintenance`를 적었다 — 코드의 자리 표에는 그 코드가 없고 `node_unavailable`이 `placement`다.
  - `docs/guide/vms.md` 만들기 전 미리 확인의 검사 차례 — 모으는 권한 검사로 네트워크·볼륨·ISO·복제 풀과 CPU 플래그·NUMA를 적었다 — 코드는
    보안 그룹과 허용 주소의 권한, 암호화 공급자도 그 자리에서 본다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 확인은 아무것도 만들지 않고 찾은 문제를 모아 답한다: "평문 비밀번호"의 답 모양(함수 시험은 해시하지 않는 것과 오류만 본다).
  - 경고는 통과를 막지 않는다: "복제 대상에 GPU 자리가 없다".
  - 모든 노드가 기능을 알릴 때만 확인한다: "폴더를 모르는 노드가 있다"와 위트니스를 포함하는 것(시험은 노드 하나짜리 클러스터다).
  - 만들 권한이 없는 폴더의 확인은 거절한다: 403과 404를 가르는 것(시험은 둘 다 통과시킨다).
  - 풀 수 없거나 너무 큰 본문은 받지 않는다: 17개일 때의 코드 `invalid_request`(시험은 상태만 본다), "모르는 칸"(시험의
    본문은 `spec`도 비어 있어 모르는 칸 때문에 거절됐는지 가르지 못한다).
  - 문제마다 만들기 화면의 자리와 만들기의 오류 코드를 붙인다: `ha_capacity`·`quota_exceeded`의 `params`, `nics.0.security_groups`.
  - 권한 거절이 있으면 더 깊은 검사를 하지 않는다: "관리자만 켤 수 있는 CPU 플래그", "노드 자원을 쓸 권한이 없다".
  - 만들 배치 규칙은 규칙을 만들 수 있는 사용자의 것만 얹는다: "규칙의 이름".
  - 거절이 없으면 할당량과 준비 단계의 문제를 함께 알린다: "준비 단계의 문제가 둘이다", "아직 없는 볼륨의 디스크 할당량".
  - 암호화 요청은 키를 만들지 않고 받을 수 있는지만 본다: "쓸 공급자나 기능이 없다", "평문 디스크가 섞였다", 문제의 자리 `spec`, 데이터
    키를 만들지 않는 것.
  - 통과한 확인은 채울 값과 놓일 노드를 예상으로 알린다: "꺼진 채 만들 VM을 받을 노드가 없다", 꺼진 채 노드를 정했을 때의 `node` 값,
    "서브넷이 있는 네트워크의 NIC".
  - 노드 이름을 볼 수 없는 사용자에게는 노드를 알리지 않는다: "놓을 노드가 없다".
- **다루지 않는 것**:
  - 웹의 VM 만들기 화면(`/vms/-new`): 용도 카드와 구성도, 확인을 부르는 때와 답을 보이는 법, 만들기의 차례와 다시 만들기, 요청 보기 —
    `vm-create-wizard`
  - 만들기 요청 자체와 준비 단계의 규칙 하나하나 — `vm-config`, 디스크 — `vm-disks`, ISO와 cloud-init — `install-media`,
    CPU 모델 — `cpu-models`, NUMA — `numa-pinning`, 펌웨어와 vTPM — `vm-firmware`, NIC — `vm-nics`
  - 한도를 셈하는 법과 경고 `overcommit`의 조건 — `overcommit`, 켜기 미리 보기 — `vm-power`
  - 여러 대 만들기와 그 미리 보기(`--count`, 만들 개수 2 이상, `POST /vm-batch-checks`) — `vm-batch`
  - 같은 검사를 쓰는 선언형 적용 — `declarative-apply`, VMware 이전의 VM마다 확인 — `vmware-preflight`
  - 암호화 요청의 뜻과 데이터 키 — `disk-encryption`, 키 공급자 — `key-providers`, 강화 VM의 요구 칸 — `hardened-vm`, 기밀 VM의 칸 —
    `confidential-vm`, GPU 칸 — `vm-gpus`
  - 볼륨 만들기의 검사 — `volumes`, 배치 규칙 — `placement-rules`, 폴더 할당량의 셈 — `folder-quotas`
  - 울타리 토큰이 이 경로를 부를 수 있는 것 — `api-tokens`, 도우미의 도구는 이 경로를 부르지 못한다(허용 표에 없다) — `ai-tools`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 이미지 라이브러리의 이미지로 만드는 VM은 서버 확인이 늘 실패한다 · 웹은 이미지를 복사할 새 디스크의 요청에 `source`를 넣어 확인의
    `volumes`에도 그대로 싣는데, 서버의 `volumes` 항목은 모르는 칸을 받지 않아 400이 되고 화면은 서버에 확인하지 못했다고 알린다(만들기는
    된다) · 서버의 칸 설명은 `volumes`가 `POST /volumes`의 본문이라 하고 `POST /volumes`는 `source`를 받는다. 여러 대 만들기의 확인은 `source`를
    따로 본다 · `web/src/vms/form.ts::volumeRequest`, `web/src/vmBuilder/model/requests.ts::checkBody`,
    `crates/orbivisor-api/src/vm_checks.rs::VmCheckRequest`, `crates/orbivisor-api/src/resources.rs::CreateRequest`
  - 결함 의심: 암호화 요청의 일부를 보지 않는다 · `volumes`의 `spec.encryption`에 없는 공급자를 적거나, `spec.encryption`이 요청 꼴이 아니거나(서버가
    정하는 칸을 채움), 공급자의 키를 가진 노드가 없거나, 볼륨만 암호화하는데 `disk-encryption`을 모르는 노드가 있어도 문제가 없다. 만들기는
    400이나 409(`kek_unavailable`·`cluster_upgrading`)로 거절한다 · 확인은 만들기와 같은 검사라고 한다 ·
    `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`, `crates/orbivisor-api/src/volumes.rs::check_new_volume`,
    `crates/orbivisor-api/src/encryption.rs::fill`
  - 결함 의심: 울타리 토큰의 확인이 울타리를 보지 않는다 · 울타리와 다른 레이블이나 울타리 밖의 볼륨을 적어도 통과하지만 만들기는 403
    `fence_violation`이다 · 울타리 토큰이 쓸 수 있는 경로에 확인을 일부러 넣어 두었다 · `crates/orbivisor-api/src/vms.rs::attachment_problems`,
    `crates/orbivisor-api/src/vms.rs::check_attachments`, `crates/orbivisor-api/src/fence.rs::label_new`
  - 결함 의심: GPU와 노드 그룹의 권한을 보지 않는다 · `gpu.use`가 없거나 GPU 풀의 `allowed_folders`에 없는 폴더이거나 `node_group.assign`이 없어도
    확인은 통과하고 만들기는 403이다 · `attachment_problems`의 주석은 `check_attachments`의 검사를 멈추지 않고 돌린다고 한다 ·
    `crates/orbivisor-api/src/vms.rs::attachment_problems`, `crates/orbivisor-api/src/vms.rs::check_attachments`
  - 결함 의심: 복구 보류를 보지 않는다 · 보류 중 켜진 채 만들 VM의 확인은 통과하지만 만들기는 409 `restore_hold`다 · 확인은 만들기와 같은
    검사라고 한다. 켜기 미리 보기의 Q-200과 갈래는 같지만 고칠 자리가 다르다 · `crates/orbivisor-api/src/vms.rs::create_vm`,
    `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`
  - 결함 의심: 놓을 노드의 몇몇 오류가 배치 칸에 붙지 않는다 · 정한 노드의 오버커밋 한도(`overcommit_cpu`·`overcommit_memory`)와 GPU 부족
    (`insufficient_gpu`)은 `at` `spec`이라 화면은 VM 전체에 붙인다 · 같은 까닭의 경고 `overcommit`과 `no_node`는 `placement`다 ·
    `crates/orbivisor-api/src/vm_checks.rs::area_of`
  - 켜진 채 만들 VM의 확인이 `no_node`나 `ha_capacity`로 끝나면 대기 노드를 깨울 수 있다 — Q-199. 웹이 값이 바뀔 때마다 확인을 보내므로 켜기 미리
    보기보다 자주 일어날 수 있다. `crates/orbivisor-api/src/power_manager.rs::record_shortfall`
  - 대장 Q-249: 경고 `pool_space`는 새 볼륨 하나하나를 견주어, 디스크가 여럿이면 합계가 남은 공간을 넘어도 경고가 없다(`vm-batch`와 같은 함수다).
    `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`
  - hard 배치 규칙만 막은 VM에도 경고 `overcommit`이 붙는다 — Q-6.
  - 결함 의심(대장 `Q-389`, 주인은 `placement-rules`): 함께 실은 새 규칙끼리의 모순을 보지 않는다. `crates/orbivisor-api/src/vm_checks.rs::check_planned_in`
