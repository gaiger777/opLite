# watch-stream

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 62, 100, 181, 178, 184, 185, 195 · 안내서 `docs/guide/web-ui.md`, `docs/guide/folders.md#404와-403-거르는-곳`

## Purpose

실시간 변경 알림은 클러스터에 커밋된 리소스의 변경을 WebSocket 하나로 보낸다. 웹 화면과 API 클라이언트가 목록을 한 번 읽은 뒤 되풀이해 묻지
않고 따라가려고 쓰며, 볼 수 있는 것만 받는다. 같은 연결에 노드·VM의 지표를 실어 1시간 차트를 이어 그린다.

## Requirements

### Requirement: 정해진 종류만 구독한다

API는 `GET /watch`의 `kinds`(쉼표로 나눈 종류 이름)에 구독할 수 있는 46종류가 아닌 이름이 하나라도 있거나 `since`가 없으면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 구독할 수 있는 종류

- **WHEN** `GET /watch?kinds=vm, snapshot&since=7`을 부른다
- **THEN** 이름 앞뒤의 빈칸을 떼고 두 종류를 구독한다
- **AND** 구독할 수 있는 종류는 다음 46개다: `vm`, `volume`, `storage-pool`, `node`, `task`, `network`, `snapshot`, `security-group`, `backup`,
  `backup-job`, `vm-import`, `settings`, `ha-group`, `placement-rule`, `alert-rule`, `alert-silence`, `folder`, `access-role`, `grant`, `group`,
  `router`, `floating-ip`, `load-balancer`, `tls-certificate`, `network-migration`, `backup-store`, `vmware-source`, `vmware-migration`, `vmware-vm`, `apply-set`,
  `acme-account`, `acme-dns`, `certificate`, `recovery-plan`, `dr-run`, `ai-assistant`, `volume-snapshot`, `flow-watch`, `flow-suggestion`,
  `node-power`, `key-provider`, `network-zone`, `recovery-check`, `cluster-upgrade`, `shared-folder`, `s3-bucket`

#### Scenario: 구독할 수 없는 종류

- **WHEN** 관리자가 `GET /watch?kinds=user&since=0`을 부른다
- **THEN** 400이고 문구에 `user`가 들어 있다
- **AND** `api-token`, `session`, `notification-target`, `node-fence`, `ceph`, `ha-check`, `remote`, `vm-export`도 같다

#### Scenario: `since`가 없다

- **WHEN** `GET /watch?kinds=vm`을 부른다
- **THEN** 400이고 문구에 `since`가 들어 있다

#### Scenario: 모르는 쿼리

- **WHEN** `GET /watch`에 정해진 넷(`kinds`, `since`, `heartbeat`, `metrics`) 밖의 쿼리를 붙이거나 `heartbeat`·`metrics`에 `true`·`false`가 아닌 값을 준다
- **THEN** 400이다

#### Scenario: WebSocket 요청이 아니다

- **GIVEN** `since`가 이 노드가 아직 이어 줄 수 있는 revision이다
- **WHEN** 관리자가 WebSocket 머리 없이 `GET /watch?kinds=vm&since=…`를 부른다
- **THEN** 400 `invalid_request`다
- **AND** 거절은 종류(400), 권한(403), 오래된 `since`(409), WebSocket 머리(400)의 차례로 본다

### Requirement: 목록의 revision 뒤 변경을 차례대로 보낸다

API는 구독자에게 보내는 변경을 `since`보다 뒤의 것만 커밋된 revision 차례로 보내고, 만들기와 바꾸기는 `put`, 지우기는 `deleted`로 나타내야 한다(SHALL).

#### Scenario: 목록을 읽고 이어서 구독한다

- **GIVEN** `viewer` 역할의 사용자가 `GET /vms`의 `revision`을 `since`로 `GET /watch?kinds=vm,task`를 열었다
- **WHEN** 관리자가 VM `web`을 만들고 켠다
- **THEN** 먼저 `type`이 `put`, `kind`가 `vm`, `resource.name`이 `web`인 메시지가 오고, 이어 `task`와 `vm`의 변경이 온다

#### Scenario: 지운 객체

- **GIVEN** 구독이 열려 있고 구독자가 그 객체를 볼 수 있다
- **WHEN** 구독한 종류의 객체를 지운다
- **THEN** `type`이 `deleted`이고 `revision`은 지운 변경의 것이며 `resource`는 지우기 직전의 객체다

#### Scenario: 아직 적용하지 않은 revision부터 구독한다

- **GIVEN** 다른 노드에서 읽은 목록의 `revision`이 5인데 이 노드는 아직 거기까지 적용하지 않았다
- **WHEN** `since=5`로 구독한다
- **THEN** 거절하지 않고, 5까지의 변경은 보내지 않으며 6부터 보낸다

### Requirement: 이어 줄 수 없는 구독은 까닭을 알리고 끝낸다

API는 `since` 뒤의 변경을 더는 갖고 있지 않으면 구독을 409 `expired`로 거절하고, 연 뒤에 연결이 밀려 변경을 놓치면 `code`가 `lagged`인 `error` 메시지를 보낸 다음
연결을 닫아야 한다(SHALL).

#### Scenario: 너무 오래된 revision

- **GIVEN** 노드는 최근에 적용한 묶음 1024개를 메모리에만 보관한다
- **WHEN** 보관한 것보다 오래된 `since`로 구독하거나, 노드가 다시 시작하기 전의 revision으로 구독한다
- **THEN** 409 `expired`다

#### Scenario: 받는 쪽이 너무 느리다

- **WHEN** 연결이 받지 못한 묶음이 1024개를 넘는다
- **THEN** `{"type":"error","code":"lagged",…}`가 오고 연결이 닫힌다

### Requirement: 상태가 통째로 바뀌면 reset을 보낸다

API는 노드가 스냅샷을 설치해 상태가 통째로 바뀌면 구독한 종류와 상관없이 `{"type":"reset","revision":…}`를 보내야 한다(SHALL).

#### Scenario: 뒤처진 노드가 스냅샷을 받는다

- **GIVEN** 지워진 로그 때문에 스냅샷으로만 따라잡을 수 있는 노드에 연 구독이 있다
- **WHEN** 그 노드가 스냅샷을 설치한다
- **THEN** `type`이 `reset`인 메시지가 온다
- **AND** 연결은 닫지 않고 그 뒤의 변경을 이어 보낸다(클라이언트가 목록을 다시 읽는다)

### Requirement: 루트에서 보는 종류는 구독할 때 권한을 본다

API는 `kinds`에 루트에서 보는 23종류 가운데 루트의 읽기 권한이 없는 종류나, 어디에서도 `network.flows`가 없는 사용자의 흐름 종류(`flow-watch`·`flow-suggestion`)가
하나라도 있으면 구독 전체를 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 폴더 권한만 있는 사용자

- **GIVEN** 사용자가 폴더 하나의 권한만 가졌다
- **WHEN** `GET /watch?kinds=settings&since=0`을 부른다
- **THEN** 403이다

#### Scenario: 종류마다 요구하는 권한

- **WHEN** 루트에서 보는 23종류를 구독한다
- **THEN** `group`과 `ai-assistant`는 루트의 `cluster.admin`을 요구한다
- **AND** `alert-rule`과 `alert-silence`는 루트의 `alert.read`다
- **AND** `backup-store`, `vmware-migration`, `vmware-vm`, `apply-set`, `network-zone`, `recovery-check`는 루트의 `system.read`다
- **AND** `settings`, `backup-job`, `ha-group`, `placement-rule`, `vmware-source`, `acme-account`, `acme-dns`, `certificate`, `recovery-plan`,
  `dr-run`, `node-power`, `key-provider`, `cluster-upgrade`는 루트의 `cluster.read`다
- **AND** 이 종류들은 연 뒤에 변경마다 권한을 다시 보지 않는다

#### Scenario: 흐름 종류

- **WHEN** 어디에서도 `network.flows`가 없는 사용자가 `flow-watch`나 `flow-suggestion`을 구독한다
- **THEN** 403이다

### Requirement: 폴더를 따르는 종류는 볼 수 있는 것의 변경만 보낸다

API는 변경마다 처리하는 21종류 중 `access-role`은 별도 권한 검사 없이, `grant`는 `grant_visible_raw` 판정에 따라, 나머지는 해당 대상(객체 자신, 폴더 또는 주인)의 읽기 권한이 구독자에게 있을 때만 보내야 한다(SHALL).

#### Scenario: 공유 폴더와 버킷의 변경

- **WHEN** `shared-folder`와 `s3-bucket`을 구독한다
- **THEN** 각 객체와 소속 폴더로 읽기를 판단한다. 버킷의 접근 키 비밀값은 저장되지 않으므로 변경 이벤트에도 들어가지 않는다

#### Scenario: 다른 폴더의 VM

- **GIVEN** 사용자 alice는 폴더 a의 권한만 있고 `kinds=vm`을 구독했다
- **WHEN** 관리자가 폴더 b에 VM `b2`를, 이어 폴더 a에 VM `a3`을 만든다
- **THEN** alice에게 처음 오는 메시지는 `a3`의 `put`이고 `b2`는 오지 않는다

#### Scenario: 자기 폴더를 보는 종류

- **WHEN** `vm`, `network`, `storage-pool`, `security-group`, `router`, `floating-ip`, `load-balancer`, `tls-certificate`, `network-migration`, `node`가 바뀐다
- **THEN** 그 객체의 `system.read`(든 폴더와 그 조상, 루트에서 내려오거나 그 객체에 직접 받은 것)가 있을 때 보낸다
- **AND** `folder`는 그 폴더 자체의 `system.read`가 있을 때 보낸다
- **AND** `vm-import`는 폴더가 없어 루트에 있는 객체로 보고, 루트에서 아래로 내려오는 `system.read`가 있을 때 보낸다

#### Scenario: 공용 객체

- **GIVEN** 사용자가 아래로 내려가는 폴더 권한을 하나라도 가진 공간 구성원이다
- **WHEN** 어느 폴더에도 들지 않은 `network`·`storage-pool`·`security-group`이나 템플릿 VM이 바뀐다
- **THEN** 그 객체에 받은 권한이 없어도 보낸다

#### Scenario: 주인을 따르는 종류

- **WHEN** 다른 객체에 딸린 종류가 바뀐다
- **THEN** `volume`은 디스크로 붙은 VM(붙지 않았거나 공유 디스크이면 풀), `snapshot`은 VM, `backup`은 VM(지워졌으면 만든 때의 폴더), `volume-snapshot`은 그 볼륨의
  풀에서 `system.read`를 본다
- **AND** `task`는 VM·볼륨·스냅샷·백업·볼륨 스냅샷·가져오기를 다루는 작업이면 그 대상의 주인에서 `system.read`를, 대상 객체가 없는 작업(노드·Ceph 등)이면 루트의
  `cluster.read`를 본다

#### Scenario: 공용 객체에 딸린 것

- **GIVEN** 공간 구성원이 공용 풀과 공용 템플릿은 읽을 수 있지만 루트의 권한은 없다
- **WHEN** 공용 풀의 붙지 않은 볼륨이나 볼륨 스냅샷, 공용 템플릿의 디스크·스냅샷·백업이 바뀐다
- **THEN** 그 구성원에게 보내지 않는다
- **AND** 공용 풀의 붙지 않은 ISO 볼륨만은 공용 풀처럼 보낸다

#### Scenario: 권한 부여와 역할

- **WHEN** `grant`나 `access-role`이 바뀐다
- **THEN** `grant`는 `cluster.admin`이거나, 자기나 자기 그룹이 받은 것이거나, 대상에 `permission.modify`가 있을 때만 보낸다
- **AND** `access-role`은 구독한 누구에게나 보낸다

#### Scenario: 볼 수 있는 것이 없는 사용자

- **GIVEN** 사용자의 역할이 `none`이고 받은 권한이 없다
- **WHEN** `kinds=vm`을 구독한다
- **THEN** 연결은 열리고 VM의 변경은 오지 않는다

### Requirement: 옮겨져 안 보이게 된 객체는 이름과 id만 담은 지우기로 알린다

API는 구독자가 든 폴더의 권한으로 읽던 `vm`·`network`·`storage-pool`·`security-group`·`router`·`floating-ip`·`load-balancer`·`tls-certificate`·`network-migration`·`node`가 다른 폴더로 옮겨져
읽을 수 없게 되면, 바뀐 객체 대신 이름·id·revision만 담고 `spec`과 `status`가 `null`인 `deleted`를 보내야 한다(SHALL).

#### Scenario: 볼 수 없는 폴더로 옮긴다

- **GIVEN** 폴더 a만 볼 수 있는 alice가 `kinds=vm`을 구독했고 VM `a3`이 폴더 a에 있다
- **WHEN** 관리자가 `a3`을 폴더 b로 옮긴다
- **THEN** alice에게 `type`이 `deleted`, `resource.name`이 `a3`, `resource.spec`이 `null`인 메시지가 온다
- **AND** 그 뒤 `a3`을 켜도 아무것도 오지 않는다

### Requirement: 구독자의 권한이 바뀌면 연결을 닫는다

API는 권한 부여·역할·그룹·폴더 트리·사용자의 변경으로 구독자의 유효 권한이 달라지면 `code`가 `permissions`인 오류를 보내고 연결을 닫아야 한다(SHALL).

#### Scenario: 새 권한을 받았다

- **GIVEN** alice가 `kinds=vm`을 구독했다
- **WHEN** 관리자가 alice에게 폴더 b의 `viewer`를 준다
- **THEN** `{"type":"error","code":"permissions",…}`가 오고 연결이 닫힌다

#### Scenario: 권한이 닿는 폴더 아래의 트리가 바뀌었다

- **GIVEN** alice가 폴더 a에서 아래로 내려가는 권한을 받고 `kinds=vm`을 구독했다
- **WHEN** 관리자가 폴더 a 아래에 폴더를 새로 만들거나 지운다
- **THEN** alice의 권한이 닿는 폴더가 달라져 `code`가 `permissions`인 오류가 오고 연결이 닫힌다
- **AND** 폴더 권한 없이 전역 역할만 가진 구독자의 연결은 닫히지 않는다

#### Scenario: 남의 권한만 바뀌었다

- **WHEN** 관리자가 다른 사용자 bob을 만들고 bob이 로그인한다
- **THEN** alice의 연결은 닫히지 않고 계속 받는다

### Requirement: 딸린 객체의 보임이 바뀌는 이동이면 연결을 닫는다

API는 `volume`·`snapshot`·`backup`·`task`·`volume-snapshot` 가운데 하나라도 구독한 연결에서 VM이나 스토리지 풀이 다른 폴더로 옮겨져 그 VM·풀 자신이 구독자에게 새로
보이거나 안 보이게 되면, 딸린 객체마다 사건을 만들지 않고 `code`가 `permissions`인 오류를 보내고 닫아야 한다(SHALL).

#### Scenario: Task를 함께 구독한다

- **GIVEN** 폴더 a만 볼 수 있는 alice가 `kinds=vm,task`를 구독했다
- **WHEN** 관리자가 VM `a3`을 폴더 b로 옮긴다
- **THEN** `code`가 `permissions`인 오류가 오고 연결이 닫힌다

#### Scenario: 새 VM

- **WHEN** 관리자가 폴더 a에 VM을 새로 만든다
- **THEN** 연결을 닫지 않고 그 VM의 `put`을 보낸다

#### Scenario: VM이나 풀을 지운다

- **WHEN** 볼 수 있던 VM이나 풀을 지운다
- **THEN** 연결을 닫지 않고, 그 종류를 구독했으면 `deleted`를 보낸다

### Requirement: 흐름 관측과 제안은 범위의 VM을 모두 볼 수 있을 때만 보낸다

API는 `flow-watch`와 `flow-suggestion`의 변경을, 구독자가 그 범위의 VM마다(폴더 범위면 그 폴더에도) `network.flows`를 가졌을 때만 보내야 한다(SHALL).

#### Scenario: 볼 수 없는 폴더의 관측

- **GIVEN** 폴더 a의 `operator`인 alice가 `kinds=flow-watch`를 구독했다
- **WHEN** 관리자가 폴더 b 범위의 관측 `hidden`을, alice가 폴더 a 범위의 관측 `mine`을 만든다
- **THEN** alice에게는 `mine`만 온다

#### Scenario: 제안의 상대 VM

- **WHEN** alice가 볼 수 있는 제안의 근거에 읽을 수 없는 VM이 상대로 들어 있다
- **THEN** 그 상대는 `{"kind":"vm_hidden"}`으로 바뀌어 온다

#### Scenario: 제안의 상태

- **GIVEN** `ready`로 저장된 제안의 범위나 근거가 되는 구성이 그 뒤에 바뀌었다
- **WHEN** 그 제안의 변경이 온다
- **THEN** `resource.status.state`는 목록·조회처럼 보낼 때 다시 견주어 셈한 `stale`이다

### Requirement: 네트워크 옮기기의 변경에서 볼 수 없는 VM의 기록을 뺀다

API는 `network-migration`의 변경을 보낼 때 구독자가 읽을 수 없는 VM의 기록과 지정 주소를 빼야 한다(SHALL).

#### Scenario: VM 둘 가운데 하나만 볼 수 있다

- **GIVEN** 관리자가 만든 옮기기에 VM 둘이 들어 있고 dave는 하나만 읽을 수 있다
- **WHEN** 그 옮기기의 변경이 dave에게 온다
- **THEN** `resource.status.vms`는 한 줄이고 볼 수 없는 VM의 id가 메시지 어디에도 없다
- **AND** 계획에 없는 VM이 쥔 주소(`held_ips`)는 관리자에게도 보내지 않는다

### Requirement: 변경은 저장된 객체를 담는다

API는 변경의 `resource`에 저장된 객체를 담고, 백업의 잠금과 흐름 제안의 상태를 빼고는 목록·조회가 응답에서만 셈해 채우는 칸을 넣지 않아야 한다(SHALL).

#### Scenario: 응답에서만 채우는 칸

- **WHEN** `security-group`이나 `alert-rule`의 변경이 온다
- **THEN** `GET /security-groups`가 주는 `status.nics`·`status.unresolved_members`와 `GET /alert-rules`가 주는 `status.evaluator`·`status.expression`이 없다

#### Scenario: 보기로 주는 종류

- **WHEN** `router`, `floating-ip`, `load-balancer`의 변경이 온다
- **THEN** 목록이 덧붙이는 `gateways`·`hosting`(라우터), `state`·`vm_name`(유동 IP), `vip_state`·`members`(부하 분산기)가 없다

#### Scenario: 자동 확장의 원본을 볼 수 없다

- **WHEN** 부하 분산기는 볼 수 있지만 자동 확장의 원본 VM을 볼 수 없는 주체가 변경을 구독한다
- **THEN** 그 부하 분산기의 변경에서 `status.autoscale`은 빠진다

### Requirement: 비밀은 변경에 싣지 않는다

API는 목록·조회 응답이 빼거나 가리는 비밀을 변경 메시지에서도 빼거나 가려야 한다(SHALL).

#### Scenario: cloud-init

- **WHEN** cloud-init 비밀번호나 `user_data`가 든 VM·스냅샷·백업의 변경이 온다
- **THEN** 구독자가 관리자여도 두 칸은 가림 글로 바뀌어 있다

#### Scenario: 자격 증명을 담은 종류

- **WHEN** 자격 증명을 담은 종류의 변경이 온다
- **THEN** `storage-pool`의 CHAP 비밀과 NVMe의 양쪽 인증 키, `vmware-source`의 비밀번호, `ai-assistant`의 API 키와 MCP 비밀(`mcp_secrets`), `backup-store`의 저장소 키와 S3 비밀 키, `key-provider`의 KMIP
  클라이언트 키, `acme-account`·`acme-dns`·`certificate`의 비밀은 `put`에도 `deleted`에도 없다
- **AND** `vm`·`volume`·`snapshot`·`backup`의 감싼 데이터 키도 없다

#### Scenario: 설정

- **WHEN** 관리자가 구독 키를 넣는다
- **THEN** `settings`의 변경은 오지만 `subscription`과 `licenses` 칸이 없다

#### Scenario: 주소에 든 비밀

- **WHEN** 주소가 `https://u:secret@a.example/x.iso?token=t0k`인 `volume-download` Task의 변경이 온다
- **THEN** `spec.op.url`은 `https://***@a.example/x.iso?***`다
- **AND** `settings`의 이미지 카탈로그 주소와 체크섬 주소도 같은 방식으로 가리며, `GET /settings`가 그대로 주는 관리자에게도 변경에서는 가린다

#### Scenario: 컨테이너 생성 작업

- **WHEN** `container-create` Task의 변경을 받는다
- **THEN** `draft.url`과 `draft.checksum_url`에서 비밀 부분을 가리며 `draft.cloud_init`의 문자열 `password`와 `user_data`는 관리자에게도 가린다

### Requirement: vendor-data는 VM을 고칠 수 있는 구독자에게만 보인다

API는 VM·스냅샷·백업의 변경과 cloud-init을 실은 Task의 변경에서, 구독자에게 그 변경의 주인에 대한 `vm.config`가 없으면 `vendor_data`도 가려야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 구독자

- **WHEN** `vendor_data`가 든 VM의 변경이 `vm.config`가 없는 구독자에게 온다
- **THEN** `spec.cloud_init.vendor_data`는 가림 글이고 `user`는 그대로다

#### Scenario: 고칠 수 있는 구독자

- **WHEN** 같은 변경이 `vm.config`가 있는 구독자에게 온다
- **THEN** `vendor_data`는 그대로이고 `user_data`는 가림 글이다

#### Scenario: Task의 주인

- **WHEN** cloud-init을 실은 `vm-clone`이나, 템플릿 초안을 실은 `volume-download` Task의 변경이 온다
- **THEN** `vm-clone`은 새 VM이 아니라 원본 VM에서, `volume-download`는 받는 볼륨의 주인(붙지 않았으면 풀)에서 `vm.config`를 본다

#### Scenario: 컨테이너의 초안

- **WHEN** `container-create` 작업에 `draft.cloud_init.vendor_data`가 있다
- **THEN** 대상 VM이 있으면 그 VM에서, 없으면 초안 폴더와 대상 id로 정한 VM에서 `vm.config`를 확인하고 없으면 가린다

### Requirement: 백업의 변경은 셈한 잠금을 담는다

API는 `backup`의 `put`에 목록·조회와 같은 규칙으로 셈한 잠금을 `status.lock`으로 넣어야 한다(SHALL).

#### Scenario: 잠금 정책이 있는 풀의 백업

- **GIVEN** 백업 풀의 잠금 정책이 7일이다
- **WHEN** 그 풀의 백업이 `ready`가 된 변경이 온다
- **THEN** `resource.status.lock`은 만든 때에서 7일 뒤의 `until`과 `source` `policy`다

### Requirement: 바라면 30초마다 하트비트를 보낸다

API는 `heartbeat=true`로 연 연결에 변경이 있든 없든 30초마다 `{"type":"heartbeat"}`를 보내야 한다(SHALL).

#### Scenario: 조용한 클러스터

- **WHEN** `GET /watch?kinds=vm&since=…&heartbeat=true`를 열고 아무것도 바꾸지 않는다
- **THEN** 약 30초 뒤 `{"type":"heartbeat"}`가 온다

#### Scenario: 바라지 않았다

- **WHEN** `heartbeat` 없이 연다
- **THEN** 하트비트는 오지 않는다

### Requirement: HTTP/2 연결에서도 구독한다

API는 HTTP/2의 확장 CONNECT(`:protocol`이 `websocket`)로 온 구독을 HTTP/1.1의 WebSocket 요청과 같은 경로·권한·출처 확인으로 받아야 한다(SHALL).

#### Scenario: 같은 HTTP/2 연결로 구독과 만들기

- **GIVEN** 클라이언트가 ALPN으로 h2를 골라 로그인했다
- **WHEN** 확장 CONNECT로 `/api/v1/watch?kinds=vm&since=…`를 열고 같은 연결에서 VM `h2-web`을 만든다
- **THEN** 구독은 200으로 열리고 `h2-web`의 `put`이 온다

### Requirement: 지표 구독은 지금 구독을 통째로 바꾼다

API는 `metrics=true`로 연 연결에서 `{"type":"metrics-subscribe","targets":[…]}`를 받으면 그 연결의 지표 구독을 `targets`로 통째로 바꾸고, 대상마다 새 표본을
`type`이 `metrics`인 메시지로 보내야 한다(SHALL).

#### Scenario: 노드와 VM을 구독한다

- **GIVEN** VM `web`과 `db`가 도는 노드의 표본이 시각 5000에 나왔다
- **WHEN** 연결이 그 노드와 `web`을 구독했다
- **THEN** 노드와 `web`의 메시지가 하나씩 오고 `db`는 오지 않는다
- **AND** 메시지는 `kind`, `id`, `at`, 표본 그대로인 `sample`, 기록의 칸 이름으로 된 `values`를 담고 값이 없는 칸은 `null`이다

#### Scenario: 빈 목록

- **WHEN** `targets`가 빈 배열이다
- **THEN** 지표가 멎고, 다른 구독이 없으면 노드의 흐름도 닫힌다

#### Scenario: `metrics=true` 없이 열었다

- **WHEN** 그런 연결이 `metrics-subscribe`를 보낸다
- **THEN** 메시지를 버리고 아무 답도 하지 않으며 연결은 닫지 않는다

#### Scenario: 읽을 수 없는 메시지

- **WHEN** `metrics=true`인 연결이 JSON이 아니거나 모르는 `type`·칸이 든 글을 보낸다
- **THEN** 답 없이 버리고 지금 지표 구독과 연결을 그대로 둔다

### Requirement: 볼 수 없거나 한도를 넘은 지표 대상은 까닭과 함께 돌려준다

API는 지표 구독의 대상 가운데 없거나 구독자가 읽을 수 없는 것은 `reason`이 `forbidden`, 64개를 넘은 것은 `limit`인 `metrics-denied`로 돌려주고 나머지만 구독해야
한다(SHALL).

#### Scenario: 없는 VM

- **WHEN** `viewer`가 있는 노드·VM과 없는 VM id를 함께 구독한다
- **THEN** `{"type":"metrics-denied","reason":"forbidden","targets":[…]}`에 없는 VM만 들어 있다(읽을 수 없는 VM과 같은 답이다)

#### Scenario: 권한이 없는 사용자

- **WHEN** 역할이 `none`인 사용자가 노드와 VM을 구독한다
- **THEN** 두 대상이 모두 `forbidden`으로 돌아온다

#### Scenario: 65번째 대상

- **WHEN** 서로 다른 대상 65개를 구독한다
- **THEN** 앞의 64개만 권한을 보고, 마지막 하나는 `reason`이 `limit`인 메시지로 돌아온다

### Requirement: 노드마다 지표 흐름 하나를 나눠 쓴다

API 노드는 여러 연결이 같은 노드나 그 노드의 VM을 구독해도 노드마다 지표 흐름을 하나만 열고, 구독한 연결이 없어진 노드의 흐름은 닫아야 한다(SHALL).

#### Scenario: 연결 50개

- **WHEN** 연결 50개가 같은 노드를 구독한다
- **THEN** 50개가 모두 지표를 받고 그 노드에 연 흐름은 하나다
- **AND** 연결을 모두 닫으면 흐름도 곧바로 닫힌다

#### Scenario: 다른 노드를 구독한 연결이 남았다

- **GIVEN** 연결 하나는 노드 n1을, 다른 하나는 n2를 구독했다
- **WHEN** n1을 구독한 연결이 닫힌다
- **THEN** n1의 흐름은 5초마다 하는 다음 다시 보기나 다른 연결이 구독을 바꾸는 때에 닫힌다

#### Scenario: 흐름이 끊겼다

- **WHEN** 노드가 다시 시작하거나 닿지 않아 흐름이 끝나거나 열리지 않는다(여는 한도 5초)
- **THEN** 1초부터 두 배씩 30초까지 기다리며 다시 연다
- **AND** 변경 알림의 연결은 닫지 않는다

### Requirement: 밀어 주지 않는 노드에는 5초마다 묻는다

API 노드는 기능 `metrics-stream`을 알리지 않는 노드나 표본을 밀어 주지 않는 노드의 지표를 5초마다 물어, 지난번보다 새 표본만 같은 `metrics` 메시지로 보내야
한다(SHALL).

#### Scenario: 밀어 주지 않는 노드

- **WHEN** 그런 노드를 구독한다
- **THEN** 첫 물음의 표본(시각 1000)은 보내지 않고, 5초 뒤 물음에서 나온 새 표본(시각 2000)부터 보낸다

#### Scenario: 롤링 업그레이드 중의 옛 노드

- **GIVEN** 옛 노드가 `metrics-stream`을 알리지 않는다
- **WHEN** 새 노드의 API에 연 연결이 옛 노드를 구독한다
- **THEN** 거절하지 않고 물어서 얻은 지표를 보낸다

### Requirement: 노드는 멤버가 고른 표본만 틱마다 밀어 준다

노드는 클러스터 멤버인 노드가 연 지표 흐름에, 표본을 잴 때마다(5초) 그 요청이 고른 노드 표본과 VM 표본만 보내야 한다(SHALL).

#### Scenario: VM 하나만 고른다

- **GIVEN** 다른 노드가 VM a만 고른 흐름을 열었다
- **WHEN** 노드 표본과 a·b가 든 틱, b만 든 틱, a만 든 틱이 차례로 나온다
- **THEN** 첫째와 셋째 틱에서 a의 표본만 오고, 고른 것이 없는 둘째 틱은 오지 않는다

#### Scenario: 받는 쪽이 노드의 틱보다 늦다

- **WHEN** 흐름이 받지 못한 틱이 노드가 들고 있는 4개를 넘는다
- **THEN** 놓친 틱은 건너뛰고 남아 있는 틱부터 이어 보내며, 이때는 구독한 연결에 `metrics-gap`이 가지 않는다

#### Scenario: 멤버가 아닌 노드

- **WHEN** 멤버가 아닌 노드가 흐름을 연다
- **THEN** 권한 거절(`PermissionDenied`)이다

### Requirement: 지표는 VM이 도는 노드를 따라간다

API 노드는 지표를 구독한 연결이 있는 동안 5초마다 VM이 도는 노드를 다시 보아, 옮겨진 VM의 구독을 새 노드의 흐름으로 옮겨야 한다(SHALL).

#### Scenario: 마이그레이션이 끝났다

- **GIVEN** 연결이 노드 n1에서 도는 VM을 구독했다
- **WHEN** VM이 n2로 옮겨져 `status.node`가 바뀐다
- **THEN** 5초 안팎에 n2의 흐름에서 그 VM을 고르고, 연결은 다시 구독하지 않아도 이어 받는다

#### Scenario: 꺼진 VM

- **WHEN** 구독한 VM에 `status.node`가 없다
- **THEN** 거절하지 않고, 노드가 정해질 때까지 그 VM의 지표만 오지 않는다

### Requirement: 느린 연결은 지표를 건너뛰고 틈을 알린다

API는 연결 하나에 보내지 못한 지표 묶음(노드 하나의 틱 하나가 묶음 하나)이 8개 쌓이면 그 연결의 새 묶음을 버리고, 다음 지표를 보낸 뒤 `{"type":"metrics-gap"}`을
보내야 한다(SHALL).

#### Scenario: 받는 쪽이 멈췄다가 돌아온다

- **WHEN** 연결의 묶음 8개가 찬 동안 표본이 더 나온다
- **THEN** 넘친 묶음은 그 연결에만 가지 않고, 다시 받기 시작하면 `metrics-gap`이 한 번 온다
- **AND** 노드 넷을 구독한 연결은 5초마다 묶음 넷이 생겨 하나만 구독한 연결보다 빨리 찬다
- **AND** 이 때문에 연결을 닫지 않는다

### Requirement: 웹은 읽은 목록에 변경을 반영한다

웹 화면은 목록들을 읽고 그 가운데 가장 작은 `revision`부터 구독 하나를 열어, 가진 것보다 새 변경만 목록에 반영해야 한다(SHALL).

#### Scenario: 목록보다 새 변경

- **GIVEN** 목록들의 가장 작은 `revision`이 7이고 VM `web`은 꺼져 있다
- **WHEN** `since=7`로 연 구독에서 revision 9의 `web`이 `running`으로 온다
- **THEN** 화면의 `web`이 다시 읽지 않고 `running`으로 바뀐다

#### Scenario: 가진 것보다 오래된 변경

- **WHEN** 가진 설정의 revision이 9인데 revision 4의 변경이 온다
- **THEN** 버린다

#### Scenario: 서버가 상태를 덧붙이는 목록

- **WHEN** `router`와 `floating-ip`의 변경이 잇달아 온다
- **THEN** 변경을 목록에 넣지 않고 1초 모아 그 목록을 한 번만 다시 읽는다

#### Scenario: 변경이 다른 조회를 낡게 한다

- **WHEN** `settings`가 바뀌거나 노드가 새로 들어오거나 떠난 변경이 온다
- **THEN** 구독(라이선스) 상태를 다시 읽는다
- **AND** `folder`의 변경이 오면 자기 권한 표(`GET /permissions/mine`)를 다시 읽는다

### Requirement: 웹은 읽을 수 있는 종류만 구독한다

웹 화면은 연결할 때마다 자기 권한을 다시 읽어 읽을 수 있는 종류만 구독하고, 더는 읽을 수 없는 종류의 옛 목록을 버려야 한다(SHALL).

#### Scenario: 아무 권한도 없는 사용자

- **GIVEN** 루트에도 어느 폴더에도 권한이 없는 사용자다
- **WHEN** 화면이 구독을 연다
- **THEN** `kinds`에 `node`, `backup-job`, `ha-group`, `placement-rule`, `settings`가 없고 노드 목록을 묻지 않는다

#### Scenario: 폴더 권한만 있는 사용자

- **GIVEN** 루트 권한은 없고, 안의 객체를 읽을 수 있는 폴더가 하나라도 있거나 노드에 직접 받은 권한이 있다
- **WHEN** 화면이 구독을 연다
- **THEN** `kinds`에 `node`를 넣고 `GET /nodes`를 부르며, 볼 수 있는 노드만 서버가 고른다
- **AND** `backup-job`, `ha-group`, `placement-rule`, `settings`는 넣지 않는다

#### Scenario: 권한을 잃은 뒤 다시 연결한다

- **WHEN** 노드와 설정을 더는 읽을 수 없게 된 뒤 다시 연결한다
- **THEN** 화면이 갖고 있던 노드 목록과 설정을 버리고 VM 목록은 남긴다

### Requirement: 웹은 이어 받을 수 없으면 목록부터 다시 읽는다

웹 화면은 구독이 `error`·`reset`을 받거나 끊기거나 연결 시도가 30초 안에 끝나지 않으면 1초부터 두 배씩 30초까지 기다리며 목록을 다시 읽고 새로 구독해야
한다(SHALL).

#### Scenario: 밀려서 끊겼다

- **WHEN** 서버가 `code`가 `lagged`인 오류를 보낸다
- **THEN** 화면은 끊김 상태가 되고 1초 뒤 목록을 다시 읽어 새 값을 보인다

#### Scenario: 곧바로 다시 끊긴다

- **WHEN** 새 연결도 바로 끊긴다
- **THEN** 다음에는 2초를 기다린다
- **AND** 연결이 30초 넘게 이어진 뒤 닫히면 다시 1초부터 기다린다

#### Scenario: 모르는 메시지와 읽을 수 없는 메시지

- **WHEN** 모르는 `type`의 메시지가 온 뒤 `web`의 변경이 오고, 이어 JSON이 아닌 메시지가 온다
- **THEN** 모르는 것은 무시하고 `web`의 변경을 반영하며, 읽을 수 없는 메시지에서 연결을 끊고 목록부터 다시 읽는다

#### Scenario: 탭으로 돌아온다

- **GIVEN** 기다리는 시간이 8초로 늘어 있다
- **WHEN** 숨었던 탭이 다시 보이거나 망이 돌아온다
- **THEN** 기다리지 않고 바로 다시 연결한다

#### Scenario: 답하지 않는 서버

- **WHEN** 목록 요청이나 구독 열기가 30초 동안 답하지 않는다
- **THEN** 그 시도를 버리고 끊김으로 표시한 뒤 다시 시도한다

### Requirement: 웹은 소리 없이 끊긴 연결을 알아챈다

웹 화면은 하트비트를 한 번이라도 보낸 연결에서 75초 동안 아무것도 받지 못하면 끊긴 것으로 보고 다시 연결해야 한다(SHALL).

#### Scenario: 하트비트가 멎었다

- **GIVEN** 연결이 하트비트를 한 번 받았다
- **WHEN** 그 뒤 아무것도 오지 않는다
- **THEN** 60초까지는 그대로 두고, 75초를 넘었는지 15초마다 보아 90초 안에 끊긴 것으로 표시한 뒤 1초 이상 기다려 새로 연결한다

#### Scenario: 하트비트를 보내지 않는 서버

- **WHEN** 하트비트를 받은 적이 없는 연결이 120초 동안 조용하다
- **THEN** 끊지 않는다

### Requirement: 웹의 1시간 차트는 지표를 받는 동안 덜 묻는다

웹 화면은 노드·VM의 1시간 차트가 보이는 동안 그 대상을 지표 구독에 넣고, 점을 받는 동안에는 기록을 5초 대신 1분마다 다시 읽어야 한다(SHALL).

#### Scenario: 첫 점과 다음 점

- **GIVEN** 1시간 차트의 칸이 `1,2,3`이다
- **WHEN** 이 연결의 첫 점이 온다
- **THEN** 점을 더하고, 빈 구간을 메우려고 기록을 한 번 다시 읽는다
- **AND** 다음 점부터는 다시 읽지 않고 차트 끝에 더해 `2,3,4`가 된다

#### Scenario: 틈이 있었다

- **WHEN** `metrics-gap`이 온다
- **THEN** 어느 대상의 틈인지 메시지에 없으므로 구독한 차트의 기록을 모두 한 번씩 다시 읽는다

#### Scenario: 거절되거나 끊겼다

- **WHEN** 대상이 `metrics-denied`로 돌아오거나 연결이 끊긴다
- **THEN** 그 차트는 5초마다 묻는 것으로 돌아간다

#### Scenario: 원격 클러스터의 화면

- **WHEN** 원격 클러스터를 보고 있다
- **THEN** 구독에 `heartbeat`와 `metrics`를 붙이지 않고 차트는 5초마다 묻는다

### Requirement: 올린 인증서의 변경 이벤트에는 개인 키를 넣지 않는다

감시 스트림은 권한 범위 안의 `TlsCertificate` 이벤트를 보낼 때 인증서 사양에서 개인 키를 가려야 한다(SHALL).

#### Scenario: 네트워크 폴더에서 인증서를 바꾼다

- **WHEN** 해당 인증서를 읽을 수 있는 사용자가 변경 이벤트를 받는다
- **THEN** `redact_json`을 거친 사양이므로 개인 키 원문은 볼 수 없다. 라우터의 `bgp` 및 네트워크 영역의 `evpn` 이웃 암호는 별표로 가린다. 포트 미러링은 이 감시 대상 목록에 추가되지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 정해진 종류만 구독한다 | `crates/orbivisor-api/src/watch.rs::parse_kinds` `crates/orbivisor-api/src/watch.rs::WATCHABLE` `crates/orbivisor-api/src/watch.rs::WatchQuery` | `crates/orbivisor-api/tests/streams.rs::watch_rejects_secret_kinds_and_bad_queries` `crates/orbivisor-api/src/watch.rs::snapshots_are_watchable` | 시험 |
| 목록의 revision 뒤 변경을 차례대로 보낸다 | `crates/orbivisor-api/src/watch.rs::stream` `crates/orbivisor-cluster/src/watch.rs::Watch` `crates/orbivisor-cluster/src/watch.rs::WatchEvent` | `crates/orbivisor-api/tests/streams.rs::watch_streams_changes_after_revision` `crates/orbivisor-cluster/tests/single_node.rs::watch_follows_list_without_gaps_or_duplicates` `crates/orbivisor-cluster/src/watch.rs::skips_live_events_at_or_before_since` | 시험 |
| 이어 줄 수 없는 구독은 까닭을 알리고 끝낸다 | `crates/orbivisor-api/src/watch.rs::watch` `crates/orbivisor-api/src/watch.rs::stream` `crates/orbivisor-cluster/src/watch.rs::feed` `crates/orbivisor-cluster/src/watch.rs::WatchError` `crates/orbivisor-cluster/src/watch.rs::HISTORY` | — | 코드 |
| 상태가 통째로 바뀌면 reset을 보낸다 | `crates/orbivisor-cluster/src/watch.rs::reset` `crates/orbivisor-api/src/watch.rs::judge` | — | 코드 |
| 루트에서 보는 종류는 구독할 때 권한을 본다 | `crates/orbivisor-api/src/watch.rs::watch` `crates/orbivisor-api/src/watch.rs::per_event` `crates/orbivisor-types/src/authz.rs::kind_privilege` | `crates/orbivisor-api/tests/permissions.rs::watch_filters_events_and_closes_when_permissions_change` | 시험 |
| 폴더를 따르는 종류는 볼 수 있는 것의 변경만 보낸다 | `crates/orbivisor-api/src/watch.rs::judge` `crates/orbivisor-api/src/authz/owners.rs::of_event` `crates/orbivisor-api/src/authz/owners.rs::volume` `crates/orbivisor-api/src/authz/owners.rs::task` `crates/orbivisor-types/src/authz_eval.rs::object_target` `crates/orbivisor-api/src/permissions.rs::grant_visible` `crates/orbivisor-api/src/watch.rs::WATCHABLE` `crates/orbivisor-api/src/authz/owners.rs` | `crates/orbivisor-api/tests/permissions.rs::watch_filters_events_and_closes_when_permissions_change` | 시험 |
| 옮겨져 안 보이게 된 객체는 이름과 id만 담은 지우기로 알린다 | `crates/orbivisor-api/src/watch.rs::judge` `crates/orbivisor-api/src/authz/owners.rs::stored` | `crates/orbivisor-api/tests/permissions.rs::watch_filters_events_and_closes_when_permissions_change` | 시험 |
| 구독자의 권한이 바뀌면 연결을 닫는다 | `crates/orbivisor-api/src/watch.rs::still_valid` `crates/orbivisor-api/src/authz/mod.rs::bumps` `crates/orbivisor-api/src/authz/index.rs::same_rights` | `crates/orbivisor-api/tests/permissions.rs::watch_filters_events_and_closes_when_permissions_change` | 시험 |
| 딸린 객체의 보임이 바뀌는 이동이면 연결을 닫는다 | `crates/orbivisor-api/src/watch.rs::judge` `crates/orbivisor-api/src/watch.rs::derived` `crates/orbivisor-api/src/authz/owners.rs::apply` | `crates/orbivisor-api/tests/permissions.rs::watch_of_derived_kinds_closes_when_a_vm_moves_out` | 시험 |
| 흐름 관측과 제안은 범위의 VM을 모두 볼 수 있을 때만 보낸다 | `crates/orbivisor-api/src/flow_watches.rs::visible_json` `crates/orbivisor-api/src/flow_suggestions.rs::present_json` | `crates/orbivisor-api/tests/flow_watches.rs::network_flows_is_required_per_vm` `crates/orbivisor-api/tests/flow_suggestions.rs::suggestions_follow_permissions_and_limits` | 시험 |
| 네트워크 옮기기의 변경에서 볼 수 없는 VM의 기록을 뺀다 | `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-api/src/network_migrations.rs::redact_json` | `crates/orbivisor-api/tests/network_migrate.rs::unreadable_vms_are_left_out_of_plans_and_records` | 시험 |
| 변경은 저장된 객체를 담는다 | `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-api/src/security_groups.rs::count_nics` `crates/orbivisor-types/src/alert.rs::AlertRuleStatus` `crates/orbivisor-api/src/routing.rs::fip_view` `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisor-api/src/load_balancers.rs::redact_json` | — | 코드 |
| 비밀은 변경에 싣지 않는다 | `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-api/src/watch.rs::public` `crates/orbivisor-api/src/watch.rs::redact_task_json` `crates/orbivisor-api/src/pools.rs::redact_json` | `crates/orbivisor-api/src/watch.rs::events_hide_the_cloud_init_password` `crates/orbivisor-api/src/watch.rs::events_hide_download_credentials` `crates/orbivisor-api/src/watch.rs::task_events_hide_template_passwords_and_checksum_urls` `crates/orbivisor-api/src/watch.rs::settings_events_hide_catalog_url_queries` `crates/orbivisor-api/tests/subscription.rs::watch_does_not_send_the_key` `crates/orbivisor-api/tests/pools_chap.rs::chap_secrets_are_write_only_everywhere` `crates/orbivisor-api/tests/vmware_types.rs::vmware_source_events_hide_the_password` `crates/orbivisor-api/tests/ai_settings.rs::the_api_key_is_write_only` `crates/orbivisor-api/src/pools.rs::nvme_views_drop_only_the_keys` | 시험 |
| vendor-data는 VM을 고칠 수 있는 구독자에게만 보인다 | `crates/orbivisor-api/src/watch.rs::writer` `crates/orbivisor-api/src/watch.rs::public` `crates/orbivisor-api/src/watch.rs::redact_task_json` `crates/orbivisor-api/src/authz/owners.rs::task` | — | 코드 |
| 백업의 변경은 셈한 잠금을 담는다 | `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-api/src/backup_locks.rs::lock_json` | `crates/orbivisor-api/tests/backup_locks.rs::watch_events_carry_the_lock` | 시험 |
| 바라면 30초마다 하트비트를 보낸다 | `crates/orbivisor-api/src/watch.rs::HEARTBEAT` `crates/orbivisor-api/src/watch.rs::stream` | `crates/orbivisor-api/tests/streams.rs::watch_sends_heartbeats_when_asked` | 시험 |
| HTTP/2 연결에서도 구독한다 | `crates/orbivisor-api/src/h2.rs::before_routing` `crates/orbivisor-api/src/h2.rs::WsUpgrade` | `crates/orbivisor-api/tests/h2.rs::the_api_speaks_h2_with_rest_same_origin_cookies_and_websockets` | 시험 |
| 지표 구독은 지금 구독을 통째로 바꾼다 | `crates/orbivisor-api/src/metrics_stream.rs::Incoming` `crates/orbivisor-api/src/metrics_stream.rs::set` `crates/orbivisor-api/src/metrics_stream.rs::dispatch` `crates/orbivisor-api/src/watch.rs::stream` | `crates/orbivisor-api/tests/metrics_stream.rs::subscribed_metrics_ride_the_watch_connection` `crates/orbivisor-api/tests/metrics_stream.rs::a_user_without_rights_is_denied_and_watch_ignores_subscriptions_without_the_flag` | 시험 |
| 볼 수 없거나 한도를 넘은 지표 대상은 까닭과 함께 돌려준다 | `crates/orbivisor-api/src/metrics_stream.rs::set` `crates/orbivisor-api/src/metrics_stream.rs::MAX_TARGETS` | `crates/orbivisor-api/tests/metrics_stream.rs::subscribed_metrics_ride_the_watch_connection` `crates/orbivisor-api/tests/metrics_stream.rs::a_user_without_rights_is_denied_and_watch_ignores_subscriptions_without_the_flag` | 시험 |
| 노드마다 지표 흐름 하나를 나눠 쓴다 | `crates/orbivisor-api/src/metrics_stream.rs::MetricsRouter` `crates/orbivisor-api/src/metrics_stream.rs::rebalance` `crates/orbivisor-api/src/metrics_stream.rs::feed` | `crates/orbivisor-api/tests/metrics_stream.rs::many_connections_share_one_stream_per_node` | 시험 |
| 밀어 주지 않는 노드에는 5초마다 묻는다 | `crates/orbivisor-api/src/metrics_stream.rs::open` `crates/orbivisor-api/src/metrics_stream.rs::Poller` `crates/orbivisor-api/src/metrics_stream.rs::POLL` `crates/orbivisor-types/src/node.rs::METRICS_STREAM` | `crates/orbivisor-api/tests/metrics_stream.rs::a_source_that_does_not_push_is_polled` | 시험 |
| 노드는 멤버가 고른 표본만 틱마다 밀어 준다 | `crates/orbivisor-peer/src/server.rs::stream_metrics` `crates/orbivisor-peer/src/metrics.rs::select` `crates/orbivisord/src/metrics/store.rs::push_tick` `crates/orbivisord/src/metrics/sampler.rs::INTERVAL` | `crates/orbivisor-peer/tests/grpc.rs::metrics_ticks_are_streamed_from_a_member` `crates/orbivisord/src/metrics/store.rs::a_tick_is_stored_and_sent_to_subscribers` | 시험 |
| 지표는 VM이 도는 노드를 따라간다 | `crates/orbivisor-api/src/metrics_stream.rs::refresh` `crates/orbivisor-api/src/metrics_stream.rs::rebalance` `crates/orbivisor-api/src/metrics_stream.rs::REFRESH` | — | 코드 |
| 느린 연결은 지표를 건너뛰고 틈을 알린다 | `crates/orbivisor-api/src/metrics_stream.rs::CONN_BUFFER` `crates/orbivisor-api/src/metrics_stream.rs::dispatch` `crates/orbivisor-api/src/metrics_stream.rs::take_gap` `crates/orbivisor-api/src/watch.rs::stream` | — | 코드 |
| 웹은 읽은 목록에 변경을 반영한다 | `web/src/api/LiveProvider.tsx::LiveProvider` `web/src/api/live.ts::applyEvent` `web/src/api/live.ts::REFRESH_ON` | `web/src/api/LiveProvider.test.tsx` `web/src/api/live.test.ts` | 시험 |
| 웹은 읽을 수 있는 종류만 구독한다 | `web/src/api/LiveProvider.tsx::LiveProvider` `web/src/auth/permissions.ts::lists` `web/src/api/live.ts::VIEW_KINDS` | `web/src/api/LiveProvider.test.tsx` | 시험 |
| 웹은 이어 받을 수 없으면 목록부터 다시 읽는다 | `web/src/api/LiveProvider.tsx::LiveProvider` `web/src/api/LiveProvider.tsx::CONNECT_TIMEOUT_MS` `web/src/api/LiveProvider.tsx::MAX_RETRY_MS` | `web/src/api/LiveProvider.test.tsx` | 시험 |
| 웹은 소리 없이 끊긴 연결을 알아챈다 | `web/src/api/LiveProvider.tsx::SILENCE_MS` `web/src/api/LiveProvider.tsx::WATCHDOG_MS` | `web/src/api/LiveProvider.test.tsx` | 시험 |
| 웹의 1시간 차트는 지표를 받는 동안 덜 묻는다 | `web/src/charts/metrics.ts::useHistoryStream` `web/src/charts/metrics.ts::STREAMING_REFETCH_MS` `web/src/api/metricsStream.ts::MetricsHub` `web/src/api/metricsStream.ts::appendPoint` | `web/src/api/LiveProvider.test.tsx` `web/src/api/metricsStream.test.ts` | 시험 |
| 올린 인증서의 변경 이벤트에는 개인 키를 넣지 않는다 | `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-types/src/router/bgp.rs::redact_json` `crates/orbivisor-types/src/tls_certificate.rs::redact_json` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — 구독 목록에 기존에 빠진 공유 폴더와 신규 버킷을 포함했다. 사용자마다 다른 버킷 변경 수신은 코드 대조다.

- **NVMe 키** 시험은 응답과 이벤트가 쓰는 두 가림 함수의 결과를 확인한다. 실제 구독에서의 수신은 코드로 대조했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-10-27-robustness-design.md`(계획 12)와 계획 14는 구독을 만든 문서가 아니어서 지도의 계보에서 뺐다. 구독이 나오는 문장을 모두 찾아보니 스냅샷을 구독 종류로
    둔 것과 웹이 Task를 이미 구독한다는 것뿐이고, 구독의 규칙을 정한 곳은 없다.
  - 계획 62(폴더·권한)가 사건마다 거르기, 이름·id만 담은 지우기, `permissions` 닫기를 더했다(`docs/guide/folders.md`).
  - 설계 `docs/superpowers/specs/2026-12-11-metrics-stream-design.md`와 계획 100이 HTTP/2, 노드 사이 지표 흐름과 기능 `metrics-stream`, 지표 구독, 웹의 1시간
    차트를 만들었다.
- **실기 확인**: 계획 100은 실험실의 노드 2대에서 다른 노드와 그 VM의 지표가 5초마다 오는 것과 HTTP/2 응답을 확인했다고 적었다. 앞단 HAProxy의 h2는 실험실에
  HAProxy가 없어 보지 않았다고 적었지만(100-5 "남은 것", 대장 `U-51`) 앞단 프록시의 흐름이라 이 스펙의 요구사항에는 `(실기 미확인)`을 붙이지 않았다. 같은 "남은 것"은 롤링 업그레이드
  중 앞단이 여러 API 노드로 나눠 주면 옛 노드가 새 웹의 `metrics=true`·`heartbeat=true`를 400으로 거절할 수 있다고 밝혔다("모르는 쿼리").
- **문서와 코드의 차이**:
  - `crates/orbivisor-api/src/watch.rs::watch`의 설명 — 토큰이 바뀌어도 `permissions`로 닫는다 — 토큰의 변경은 권한의 세대를 올리지 않아 곧바로 닫히지 않는다(대장 `Q-20`).
  - 같은 설명 — 변경마다 거르는 것은 VM·볼륨·풀·네트워크·스냅샷·백업·가져오기·Task·폴더와 `grant`이고 그 밖은 구독할 때 루트에서 본다 — `node`·`router`·`floating-ip`·
    `load-balancer`·`tls-certificate`·`network-migration`·`security-group`·`volume-snapshot`·`shared-folder`·`s3-bucket`도 변경마다 거르고, `access-role`은 권한을 보지 않으며, 흐름 두 종류는 어디에서든 `network.flows`면 된다.
  - 같은 설명과 `docs/architecture.md` §7.3 — 연 뒤의 오류 `code`는 `expired`·`lagged`·`closed`다 — 연 뒤에는 `lagged`(와 `permissions`)만 온다. `expired`는 열 때의 409뿐이고, `closed`는
    갈래만 있다. 구독이 사는 동안 구독 자신이 저장소를 쥐고 있어 방송이 닫히지 않는다.
  - `docs/architecture.md` §7.3 — 변경을 19종에 대해 흘리고 사건마다 권한으로 거른다 — 46종류이고, 루트에서 보는 23종류는 구독할 때 한 번 본다.
  - 설계 §5.1 — 연결 쿼리는 `metrics=1`이고, 클러스터 전체에 `metrics-stream`이 있을 때만 브라우저가 구독을 보낸다 — 쿼리는 참·거짓이라 `metrics=true`이고, 웹은 기능을 보지
    않고 늘 붙인다(계획 100-4의 기록은 코드와 같다).
  - 설계 §5.2 — 노드 지표의 권한은 루트의 `cluster.read`이고, VM의 자리는 변경 알림으로 따라간다 — 노드는 그 노드의 읽기 권한(호스트 폴더)을 보고, VM의 자리는 5초마다 다시
    본다.
  - 설계 §5.2 — 틈이 생기면 브라우저는 그 대상만 다시 읽는다 — `metrics-gap`에 대상이 없어 구독한 차트를 모두 다시 읽는다.
  - `docs/guide/folders.md` 404와 403 — `/watch`는 이벤트마다 거른다 — 루트에서 보는 23종류는 구독할 때 한 번 본다.
  - `docs/guide/folders.md` 404와 403의 지표 — 노드 지표는 루트의 `cluster.read`다 — 지표 구독과 `GET /nodes/{key}/metrics`는 그 노드의 읽기 권한을 본다(같은 안내서의 호스트 폴더 절은
    맞다).
  - `docs/guide/folders.md` 한계 — 목록을 읽은 뒤 구독하기 전에 옮겨진 객체를 놓칠 수 있다 — 지워진 객체도 놓친다(남은 의문의 둘째 줄).
  - `docs/guide/web-ui.md` 화면 틀 — 소리 없이 끊긴 연결을 75초 안에 알아챈다 — 75초를 넘었는지 15초마다 보므로 75~90초다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 정해진 종류만 구독한다: 46종류 전체의 목록, "구독할 수 없는 종류"의 `user`·`ceph`·`vm-export` 밖의 이름, "모르는 쿼리", 거절의 차례.
  - 목록의 revision 뒤 변경을 차례대로 보낸다: "아직 적용하지 않은 revision부터 구독한다"와 "지운 객체"는 저장소의 구독으로만 단언한다.
  - 루트에서 보는 종류는 구독할 때 권한을 본다: 시험은 `settings`의 상태 403만 본다. 종류마다의 권한 표와 "흐름 종류"는 코드로 확인했다.
  - 폴더를 따르는 종류는 볼 수 있는 것의 변경만 보낸다: "다른 폴더의 VM"을 뺀 모두. 구독으로 받은 메시지를 보는 시험은 `vm`뿐이다.
  - 옮겨져 안 보이게 된 객체는 이름과 id만 담은 지우기로 알린다: `vm` 밖의 여덟 종류.
  - 흐름 관측과 제안은 범위의 VM을 모두 볼 수 있을 때만 보낸다: "제안의 상태"는 조회로만 단언한다.
  - 네트워크 옮기기의 변경에서 볼 수 없는 VM의 기록을 뺀다: `held_ips`를 빼는 것은 만들기 응답과 `GET`으로만 단언한다.
  - 구독자의 권한이 바뀌면 연결을 닫는다: 권한을 준 때만 시험한다. 역할·그룹·폴더 트리·사용자가 바뀐 때는 코드로 확인했다.
  - 딸린 객체의 보임이 바뀌는 이동이면 연결을 닫는다: 스토리지 풀이 옮겨진 때, "VM이나 풀을 지운다".
  - 비밀은 변경에 싣지 않는다: `ai-assistant`의 `mcp_secrets`. `backup-store`·`acme-*`·`certificate`·`key-provider`와 감싼 데이터 키는 가리는 함수의 단위 시험만 있고, 구독으로 받은 메시지를 보는 시험은
    찾지 못했다.
  - 바라면 30초마다 하트비트를 보낸다: "바라지 않았다".
  - 지표 구독은 지금 구독을 통째로 바꾼다: 대상이 있는 구독을 다른 대상으로 바꾸는 것(빈 목록만 시험한다), "읽을 수 없는 메시지".
  - 노드마다 지표 흐름 하나를 나눠 쓴다: "다른 노드를 구독한 연결이 남았다", "흐름이 끊겼다".
  - 노드는 멤버가 고른 표본만 틱마다 밀어 준다: "받는 쪽이 노드의 틱보다 늦다".
  - 밀어 주지 않는 노드에는 5초마다 묻는다: "롤링 업그레이드 중의 옛 노드"는 앞 판으로 도는 업그레이드 시험의 도우미(`crates/orbivisord/tests/upgrade.rs`의 `metrics_arrive`)만
    본다. 그 단언은 앞 판이 그 기능을 모를 때만 돈다(대장 `Q-1791`).
  - 웹은 읽은 목록에 변경을 반영한다: `folder`의 변경 뒤 권한 표를 다시 읽는 것.
  - 웹은 읽을 수 있는 종류만 구독한다: "폴더 권한만 있는 사용자".
  - 웹은 이어 받을 수 없으면 목록부터 다시 읽는다: `reset`을 받은 때, 망이 돌아온 때(`online`).
  - 웹의 1시간 차트는 지표를 받는 동안 덜 묻는다: 1분 간격 자체, 숨은 탭에서 구독을 푸는 것, "원격 클러스터의 화면", "틈이 있었다"에서 기록을 다시 읽는 것
    (시험은 틈을 알리는 데까지 본다).
- **시험이 저장소까지만 보는 요구사항**(근거 `코드`): "이어 줄 수 없는 구독은 까닭을 알리고 끝낸다"와 "상태가 통째로 바뀌면 reset을 보낸다"는 저장소의 구독이 돌려주는 값만 시험이
  있다(`crates/orbivisor-cluster/src/watch.rs::since_before_history_is_expired`, `crates/orbivisor-cluster/src/watch.rs::slow_watcher_gets_lagged`,
  `crates/orbivisor-cluster/src/watch.rs::reset_clears_history_and_is_always_delivered`,
  `crates/orbivisor-cluster/tests/single_node.rs::watch_history_does_not_survive_restart`). API가 그것을 409와 메시지로 바꾸는 것은 코드로 확인했다.
- **시험이 가리는 함수까지만 보는 요구사항**(근거 `코드`): "vendor-data는 VM을 고칠 수 있는 구독자에게만 보인다"는 고칠 수 있는지를 참·거짓으로 받아 가리는 함수만 시험이 있다
  (`crates/orbivisor-api/src/watch.rs::events_hide_user_data_from_readers`, `crates/orbivisor-api/src/watch.rs::task_events_hide_template_passwords_and_checksum_urls`). `vm.config`로 가르는 것은
  코드로 확인했다.
- **다루지 않는 것**:
  - 원격 클러스터의 구독을 중계하는 것과 중계로 구독할 수 있는 종류(대장 `D-40`), 원격 하나에 여는 연결의 한도 — `remote-proxy`
  - 권한·역할의 뜻 — `permissions`, 폴더의 뜻 — `folders`, 유효 권한의 셈 — `effective-permissions`, 토큰의 범위와 폐기 — `api-tokens`, 로그인 세션의 수명 — `login-sessions`
  - HTTP/2의 경계: 확장 CONNECT로 여는 `/watch`는 이 스펙이 주인이다. ALPN 협상(HTTP/2와 HTTP/1.1을 함께 받는 것), `:authority`로 `Host`를 채우는 것, 쿠키로 온 다른 출처의 요청
    (WebSocket 포함)을 403 `cross_origin`으로 막는 것과 허용 출처는 `api-availability`가 주인이다.
  - 콘솔의 WebSocket — `vm-console`, 앞단 프록시의 시간 제한 — `api-availability`
  - 표본의 칸과 재는 방법, `GET /nodes/{key}/metrics`·`GET /vms/{key}/metrics` — `metrics`, 기록과 차트의 범위 — `metrics-history`
  - 종류마다 가리는 비밀의 뜻 — `key-providers`·`disk-encryption`·`shared-lvm`·`image-library`, `vmware-sources`·`backup-stores`·`acme-certificates`·`ai-settings`·`license`
  - 백업 잠금의 셈 — `backup-locks`, 흐름 관측의 범위와 제안의 셈 — `flow-watches`·`flow-suggestions`, 네트워크 옮기기 — `network-migration`
  - 목록이 덧붙이는 칸의 뜻 — `security-groups`·`alert-rules`·`sdn-routers`·`floating-ips`·`load-balancers`
  - Task의 주인 표에 없는 종류(대장 `Q-17`·`Q-170`·`Q-477`)와 지운 VM의 Task(대장 `Q-185`) — `tasks`. 표에 없는 Task의 변경은 대상 객체가 있어도 루트의 `cluster.read`가 있어야 오고,
    지운 VM의 Task는 루트에 있는 VM으로 보아 폴더 사용자에게 오지 않는다.
  - 설정의 뜻과 조회 — `cluster-settings`, 웹 설정 화면의 틀 — `settings-ui`
  - 끊김 띠와 새로고침 단추 — `web-shell`, 관찰 노드가 투표 멤버에게서 상태를 받는 흐름 — `raft-voters`, 기능 협상의 공통 규칙 — `version-compat`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 적용 묶음의 변경이 볼 수 없는 객체를 가리지 않는다(확신 높음). 지금 동작 — `apply-set`은 루트의 `system.read`만으로 구독하고, 변경은 `status.objects`(종류·id·이름·선언한 칸)와
    `status.drift`를 그대로 싣는다. `GET /apply-sets`는 부른 사용자가 읽을 수 없는 객체를 두 곳에서 뺀다. 그래서 `viewer`도 관리자만 읽는 종류(`notification-target`·`grant`·`group`·`realm`·
    `node-hardware`)의 이름과 선언을 구독으로는 받는다. 비밀 칸은 저장할 때 `$secret`으로 바뀐다고 형식의 설명이 적는다(저장까지 따라가지는 않았다). 의심하는 까닭 —
    `docs/superpowers/specs/2026-11-25-declarative-design.md` §13의 권한 표가 묶음을 보는 권한을 "루트 `system.read`(묶음 안 객체는 보이는 것만)"으로 정했고, 같은 처지의 네트워크 옮기기와 흐름
    제안은 변경에서도 목록처럼 뺀다. 앵커 — `crates/orbivisor-api/src/watch.rs::redact`, `crates/orbivisor-api/src/declarative/mod.rs::visible_set`,
    `crates/orbivisor-types/src/apply_set.rs::AppliedObject`.
  - 결함 의심: 구독을 열기 전에 지워진 객체의 `deleted`가 오지 않는다(확신 높음). 지금 동작 — 주인 표는 구독을 열 때의 상태로 뜨고 `since` 뒤의 변경은 그 뒤에 되짚는다. `since`와 여는 때 사이에
    지워졌고 그 사이 앞선 `put`이 없던 `vm`·`network`·`storage-pool`·`node`·`security-group`·`router`·`floating-ip`·`load-balancer`·`tls-certificate`·`network-migration`은 표에 없어 "보이던 적이 없다"고 보고
    건너뛴다. 관리자도 같다. 그 사이 `put`이 있었던 객체와 볼륨·Task 같은 딸린 종류의 지우기는 온다. 의심하는 까닭 — `since`의 설명은 그 뒤의 변경부터 받는다고 하고, 안내서의 한계는 옮겨진
    객체만 말한다. 웹은 연결할 때마다 목록을 다시 읽어 목록과 구독 사이의 짧은 틈에서만 걸린다. 앵커 — `crates/orbivisor-api/src/watch.rs::judge`, `crates/orbivisor-api/src/watch.rs::watch`,
    `crates/orbivisor-api/src/authz/owners.rs::stored`.
  - 결함 의심: 이 노드가 아직 적용하지 않은 revision부터 구독하면 건너뛴 변경이 주인 표에 반영되지 않는다(확신 중간 — 동작은 높음, 뒤처진 노드에서 얼마나 일어나는지는 확인하지 못했다). 지금 동작 —
    주인 표는 그보다 앞의 상태로 뜨는데 `since`까지의 변경은 버려져 표를 고치지 않는다. 그 사이 옮겨진 VM의 딸린 객체를 옛 폴더로 판단하고, 그 사이 만들어진 객체를 뒤에 지우면 바로 위 줄처럼
    `deleted`가 오지 않는다. 의심하는 까닭 — 주인 표의 설명은 이벤트 순서대로 고쳐 그 revision의 주인이라고 한다. 윗줄과 뿌리(표를 뜬 때와 `since`가 어긋남)가 같다. 앵커 —
    `crates/orbivisor-cluster/src/watch.rs::Feed`, `crates/orbivisor-api/src/watch.rs::watch`, `crates/orbivisor-api/src/authz/owners.rs::load`.
  - 결함 의심: 지표 구독은 구독할 때만 권한을 본다(동작은 확신 높음, 결함인지는 중간). 지금 동작 — 대상이 다른 폴더로 옮겨져 읽을 수 없게 되어도, 연결이 닫히지 않는 경우(딸린 종류를 구독하지
    않은 연결의 VM, 모든 연결의 노드)에는 `deleted`를 보낸 뒤에도 그 대상의 지표를 계속 보낸다. 5초마다 VM의 자리를 다시 볼 때도 권한은 보지 않는다. 연결이 닫히거나 구독을 바꾸면 끝난다. 웹은
    `task`를 함께 구독해 VM이 옮겨지면 닫힌다. 의심하는 까닭 — `GET /vms/{key}/metrics`는 부를 때마다 보고, 설계 §2·§5.2는 구독할 때와 권한이 바뀔 때 다시 본다고만 할 뿐 객체가 옮겨진 때를
    다루지 않는다. 앵커 — `crates/orbivisor-api/src/metrics_stream.rs::set`, `crates/orbivisor-api/src/metrics_stream.rs::rebalance`, `crates/orbivisor-api/src/watch.rs::judge`.
  - 결함 의심: VM·풀이 옮겨지지 않고 딸린 객체의 보임만 바뀌면 알리지 않는다(동작은 확신 높음, 결함인지는 중간). 지금 동작 — 연결을 닫는 조건은 VM·풀 자신의 보임이 바뀔 때이고 지우기는 뺀다. 그래서
    디스크를 붙이거나 떼거나, VM을 지우거나(그 VM의 볼륨과 Task), 붙지 않은 볼륨을 볼 수 없는 풀로 옮기거나, 공용 풀을 구성원의 폴더로 옮겨도 닫지도 `deleted`를 보내지도 않는다. 폴더 사용자의
    화면에는 안 보이게 된 볼륨이 남고, 새로 보이게 된 볼륨은 다음에 바뀔 때까지 나타나지 않는다. 의심하는 까닭 — `apply`의 설명은 디스크가 바뀌면 다른 객체의 주인이 바뀔 수 있다고 하고, `judge`의
    주석은 딸린 객체가 자기 사건으로 지워진다고 하지만 VM 지우기는 볼륨을 지우지 않는다. 앵커 — `crates/orbivisor-api/src/watch.rs::judge`, `crates/orbivisor-api/src/authz/owners.rs::apply`,
    `crates/orbivisor-api/src/vms.rs::delete_vm`.
  - 결함 의심: 공용 템플릿이 안 보이게 되어도 `deleted`가 오지 않는다(확신 높음). 지금 동작 — 주인 표는 VM이 템플릿인지 몰라 루트의 템플릿을 보통 VM으로 본다. 그래서 공간 구성원이 보던 공용 템플릿을
    볼 수 없는 폴더로 옮기거나 보통 VM으로 되돌리면 앞뒤 모두 안 보인 것으로 셈해 건너뛰고, 그 VM을 이어 지워도 오지 않는다. 구성원의 목록에는 다시 읽을 때까지 옛 템플릿이 남는다. 새 정보가
    나가는 것은 아니다. 의심하는 까닭 — 다른 폴더로 옮겨져 안 보이게 된 객체는 `deleted`로 알리고, 표의 주석이 템플릿을 모른다는 것만 적을 뿐 그 결과는 적지 않는다. 앵커 —
    `crates/orbivisor-api/src/authz/owners.rs::stored`, `crates/orbivisor-api/src/watch.rs::judge`, `crates/orbivisor-types/src/authz_eval.rs::object_target`,
    `crates/orbivisor-api/src/tasks/template.rs::untemplate`.
  - 결함 의심: 웹 보안 그룹 화면의 "주소를 모으지 못한 구성원" 경고가 변경 뒤 사라진다(확신 중간, 주인은 `security-groups`). 지금 동작 — 화면은 목록 캐시의 `status.unresolved_members`를 쓰는데
    변경에는 그 칸이 없어, 그 그룹의 변경이 목록의 항목을 갈아 끼우면 목록을 다시 읽을 때까지 경고가 보이지 않는다. 의심하는 까닭 — 같은 처지의 `status.nics`는 목록 응답에만 있다는 것을 알고
    화면이 스스로 센다. 앵커 — `web/src/security-groups/SecurityGroupPage.tsx::RulesEditor`, `web/src/api/live.ts::applyEvent`, `crates/orbivisor-api/src/security_groups.rs::count_nics`.
  - 결함 의심(대장 `Q-585`, 주인은 `remote-proxy`): 열린 WebSocket이 로그인 세션을 다시 보지 않는 뿌리가 같다. 로그아웃하거나 세션이 만료되거나 비밀번호를 바꿔 쿠키 세션이 끝나도, 권한이 그대로면
    이미 연 구독은 변경과 지표를 계속 보낸다(동작은 확신 높음, 결함인지는 중간). 이 클러스터 VM의 콘솔은 2초마다 세션을 보아 닫는다. 안내서가 세션이 끝나면 닫힌다고 적은 것은 콘솔뿐이다. 앵커 —
    `crates/orbivisor-api/src/watch.rs::still_valid`, `crates/orbivisor-api/src/console.rs::revoked`, `crates/orbivisor-api/src/auth.rs::session_alive`.
  - 결함 의심(대장 `Q-20`, 주인은 `api-tokens`): 토큰을 지우거나 만료·폐기돼도 이미 연 구독이 곧바로 닫히지 않는다. 지표도 그동안 이어진다.
  - 결함 의심(대장 `Q-468`): `node-power`의 변경이 `command` 방법의 글을 가리지 않는다.
  - 의문: 웹이 소리 없이 끊긴 연결을 버릴 때는 오래 이어졌어도 늘어난 기다림을 1초로 되돌리지 않는다(확신 낮음). 연결이 닫힌 때만 되돌리므로 소리 없는 끊김이 되풀이되면 30초까지 는다. 탭으로 돌아오거나
    망이 돌아오면 바로 연결한다. 앵커 — `web/src/api/LiveProvider.tsx::LiveProvider`.
  - 의문: 네트워크 영역의 목록은 공간 구성원도 읽지만 `network-zone`의 구독은 루트의 `system.read`를 요구한다(확신 낮음). 루트 권한이 없는 구성원의 화면은 영역의 변경을 받지 못한다. 앵커 —
    `crates/orbivisor-api/src/watch.rs::watch`, `crates/orbivisor-types/src/authz.rs::kind_privilege`.
  - 의문: 연결 수의 한도를 `GET /watch`에서 찾지 못했다(확신 낮음). 의도인지는 정하지 못했다. 앵커 — `crates/orbivisor-api/src/watch.rs::watch`.
- **주석 대조** — `crates/orbivisor-api/src/watch.rs`의 허용 목록에는 네트워크 영역에 비밀이 없다고 적혀 있다. 실제 응답은 `redact`에서 EVPN 이웃 암호를 가린다.
