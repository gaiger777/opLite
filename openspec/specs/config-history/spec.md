# config-history

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 automation · 계보 계획 73, 178, 181, 183, 184, 185, 193, 194, 195 · 안내서 `docs/guide/declarative.md#설정-기록`

## Purpose

설정 리소스가 바뀔 때마다 누가·언제·어디서·왜 바꿨는지를 클러스터 상태와 함께 남기고, 타임라인과 앞뒤 비교로 보여 준다. 남긴 줄을 써서 리소스 하나,
지운 리소스, 또는 범위 안의 여러 리소스를 그때의 설정으로 되돌린다. 비밀은 값 없이 바뀌었다는 표시만 남는다.

## Requirements

### Requirement: 기록 종류의 설정이 바뀔 때마다 이력 한 줄이 남는다

기록하는 종류의 리소스가 만들어지거나 spec·레이블이 실제로 바뀌거나 지워지면, 상태 머신은 그 쓰기와 같은 거래로 이력 한 줄(`create`·`update`·`delete`)을 남겨야 한다(SHALL).

#### Scenario: 만들기와 바꾸기와 지우기

- **WHEN** 볼륨을 만들고, `size_bytes`를 1에서 2로 바꾸고, 지운다
- **THEN** 이력은 `create`·`update`·`delete` 세 줄이고, 줄의 `revision`은 그 쓰기의 클러스터 revision이다
- **AND** `delete` 줄의 spec은 지우기 직전 spec이다

#### Scenario: 레이블만 바꾸기

- **WHEN** spec은 그대로 두고 레이블 `team`을 단다
- **THEN** 새 레이블을 담은 `update` 줄이 남는다

#### Scenario: 줄이 남지 않는 쓰기

- **WHEN** 지금과 같은 spec·레이블을 쓰거나, status만 쓰거나, 쓰기가 거절된다
- **THEN** 이력 줄은 늘지 않는다

### Requirement: 이력을 남기는 종류와 되돌릴 수 있는 종류는 정해져 있다

상태 머신은 정해진 42개 종류만 이력에 남겨야 하고, 되돌리기 API는 그 가운데 매니페스트로 쓸 수 있는 33개 종류만 받아야 한다(SHALL).

#### Scenario: 프로비저닝한 그룹

- **WHEN** IdP가 `scim-group`을 만들거나 바꾼다
- **THEN** 일반 그룹(`group`)과 달리 구성 이력을 남기지 않는다. 영역(`realm`)은 계속 기록한다

#### Scenario: 남기고 되돌릴 수 있는 종류

- **WHEN** 이 종류의 리소스를 바꾼 뒤 그 줄로 되돌리기를 요청한다: `vm` `volume` `network` `router` `floating-ip` `security-group` `load-balancer` `tls-certificate` `storage-pool` `folder`
  `placement-rule` `ha-group` `ha-check` `backup-job` `backup-store` `remote` `grant` `access-role` `group` `alert-rule` `notification-target` `realm` `settings` `certificate`
  `acme-account` `acme-dns` `node-hardware` `node-power` `gpu-pool` `node-group` `network-zone` `shared-folder` `s3-bucket`
- **THEN** 줄이 남고, 되돌리기 API가 그 종류를 받는다

#### Scenario: 남기기만 하는 종류

- **WHEN** 이 종류의 리소스를 바꾼다: `user` `node-fence` `pdu` `key-provider` `ai-assistant` `vmware-source` `apply-set` `recovery-plan` `port-mirror`
- **THEN** 줄은 남지만 그 줄로 되돌리기를 요청하면 400 `invalid_request`이고 아무것도 바뀌지 않는다

#### Scenario: 남기지 않는 종류

- **WHEN** 작업 기록이나 설치 상태나 세션 같은 나머지 종류(`node` `task` `session` `api-token` `two-factor` `snapshot` `backup` `sdn` `ceph` `flow-watch` `alert-silence` 등)를 바꾼다
- **THEN** 이력 줄이 남지 않는다

#### Scenario: 이력이 없는 종류를 묻는다

- **WHEN** `GET /history/task/x`를 부른다
- **THEN** 400이다

### Requirement: 모든 구성원이 같은 이력을 갖는다

상태 머신은 이력 줄의 시각을 리더가 쓰기를 제안하기 직전에 찍은 시각으로 남기고, 모든 Raft 구성원이 같은 줄을 갖게 해야 한다(SHALL).

#### Scenario: 따르는 노드로 보낸 쓰기

- **GIVEN** 3노드 클러스터
- **WHEN** 리더가 아닌 노드에서 볼륨을 만들고 바꾸고 지운다
- **THEN** 세 노드의 이력이 같고, 줄의 시각은 리더가 찍은 시각이다

#### Scenario: 스냅샷으로 따라잡은 노드

- **WHEN** 노드가 Raft 스냅샷을 받아 상태를 바꾼다
- **THEN** 그 노드의 이력은 스냅샷을 만든 노드의 이력과 같고, 전에 갖고 있던 줄은 남지 않는다

### Requirement: 모든 노드가 기능을 알 때만 이력이 남고 열린다

클러스터의 노드 하나라도 기능 `config-history`를 알리지 않으면, API는 이력을 남기지 않은 채 쓰기를 처리하고 이력 읽기와 되돌리기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 업그레이드 중의 쓰기

- **GIVEN** 노드 하나가 `config-history`를 알리지 않았다
- **WHEN** 볼륨을 바꾼다
- **THEN** 쓰기는 되지만 이력 줄은 없다
- **AND** 마지막 노드가 기능을 알린 뒤의 바뀜부터 줄이 남는다

#### Scenario: 업그레이드 중의 읽기

- **GIVEN** 노드 하나가 `config-history`를 알리지 않았다
- **WHEN** `GET /history`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 되돌리기에 필요한 기능

- **GIVEN** 모든 노드가 `config-history`를 알리지만 하나가 `declarative`를 알리지 않았다
- **WHEN** 되돌리기를 요청한다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 줄은 누가 어디서 왜 바꿨는지 담는다

API로 온 바뀜이면, 이력 줄은 사용자와 인증 방식(세션, 또는 토큰과 그 이름), 출처, 사유, 그 요청의 감사 줄 id(`request`)를 담아야 한다(SHALL).

#### Scenario: CLI에서 사유와 함께 바꾼다

- **WHEN** `admin`이 머리 `Orbivisor-Client: cli/0.1.0`과 `Orbivisor-Change-Reason: INC-7 open http`로 보안 그룹을 만든다
- **THEN** 줄의 `source`는 `cli`, `reason`은 `INC-7 open http`, `actor.user`는 `admin`이다
- **AND** `request`는 그 요청이 남긴 감사 줄의 `id`와 같다

#### Scenario: 출처를 정하는 차례

- **WHEN** 요청의 `Orbivisor-Client`가 `cli/…`, `terraform/…` 또는 `tofu/…`, `web`이다
- **THEN** 출처는 차례로 `cli`, `terraform`, `web`이다
- **AND** 머리가 모르는 이름이거나, 64자를 넘거나, 영숫자와 `/._-` 밖의 글자가 있으면 `api`다
- **AND** 머리가 없으면 로그인 세션은 `web`, API 토큰은 `api`다

#### Scenario: 긴 사유

- **WHEN** 사유에 제어 문자가 있거나 200자를 넘는다
- **THEN** 제어 문자를 빼고 200자까지만 남는다

### Requirement: 요청 뒤에서 일어난 바뀜의 출처를 구별한다

사용자의 요청이 직접 쓰지 않은 바뀜이면, 이력 줄은 출처를 `task`·`apply`·`terraform`·`assistant`·`system` 가운데 그 일을 한 쪽으로 남겨야 한다(SHALL).

#### Scenario: Task가 바꾼 설정

- **WHEN** 사용자 `alice`가 시작한 Task가 VM의 spec을 바꾼다
- **THEN** 줄의 `source`는 `task`, `actor.user`는 `alice`, `actor.task`는 그 Task의 id다
- **AND** 시작한 요청에 사유를 주었어도 그 줄에는 사유(`reason`)와 감사 줄 id(`request`)가 없다

#### Scenario: 매니페스트 적용

- **WHEN** 적용 묶음 `web`으로 매니페스트를 적용한다
- **THEN** 바뀐 리소스의 줄은 `source`가 `apply`이고 `apply_set`이 그 묶음을 가리킨다
- **AND** Terraform이 보낸 적용이면 `source`는 `terraform`이다

#### Scenario: 적용이 따로 시작한 Task의 줄

- **WHEN** 매니페스트 적용이 볼륨의 크기를 늘려 볼륨 Task가 따로 돈다
- **THEN** 그 Task가 쓴 줄의 `source`는 `task`이고 `apply_set`·`restored_from`·`reason`이 없다

#### Scenario: 사람이 승인한 도우미의 제안

- **WHEN** 사용자가 AI 도우미의 제안을 승인해 리소스가 바뀐다
- **THEN** `source`는 `assistant`이고 주체는 승인한 사용자다
- **AND** 클라이언트가 머리 `Orbivisor-Client: assistant`를 보내도 출처는 `assistant`가 되지 않는다

#### Scenario: 클러스터가 스스로 바꾼 설정

- **WHEN** 사용자도 Task도 없는 뒷일이 spec을 바꾼다
- **THEN** `source`와 인증 방식은 `system`이고 사용자는 없다

### Requirement: 비밀은 값 없이 바뀜 표시만 남는다

상태 머신은 비밀 칸을 `{"$secret": "set"}`·`"same"`·`"changed"`·`"cleared"` 가운데 하나로 바꾸어 남기고, 이력 어디에도 평문·해시·지문을 남기지 않아야 한다(SHALL).

#### Scenario: 가리는 칸

- **WHEN** 비밀이 있는 리소스를 만들거나 바꾸거나 지운다
- **THEN** 다음 칸이 표시로 바뀌어 남는다
  - `vm`의 cloud-init `password`·`user_data`와 감싼 암호화 키, `volume`의 감싼 데이터 키, `key-provider`의 KMIP 클라이언트 키
  - `user`의 비밀번호 해시와 지난 비밀번호 목록, `realm`의 `bind_password`·`client_secret`과 `scim.tokens[]` 안의 `secret_hash`, `remote`의 토큰
  - `node-fence`·`node-hardware`·`pdu`·`vmware-source`의 비밀번호(`pdu`는 `priv_password`도), `storage-pool`의 iSCSI CHAP 비밀과 NVMe의 `auth.key`·`auth.mutual.key`
  - `notification-target`의 `password`·`token`과 webhook 헤더의 값, `backup-store`의 암호화 키와 S3 비밀 키
  - `ai-assistant`의 API 키와 MCP 비밀, `settings`의 구독과 라이선스
  - `acme-account`의 EAB HMAC 키와 계정 키, `acme-dns`의 공급자 토큰과 키

#### Scenario: 비밀번호를 바꾼다

- **GIVEN** VMware 원본이 비밀번호와 함께 만들어졌다
- **WHEN** 레이블을 바꾸고, 비밀번호를 바꾸고, 원본을 지운다
- **THEN** 네 줄의 비밀번호 자리는 차례로 `set`, `same`, `changed`, `set` 표시다
- **AND** 저장한 바이트 어디에도 두 비밀번호가 없다

#### Scenario: webhook과 카탈로그의 URL

- **GIVEN** 아직 봉인하지 않은 webhook URL의 경로에 비밀이 들어 있다
- **WHEN** 그 대상을 만들고 이력을 읽는다
- **THEN** URL은 `https://hooks.example.com/…`처럼 줄인 글로, 헤더의 값은 비밀 표시로 남는다
- **AND** 설정의 이미지 카탈로그 URL도 비밀이 들어갈 수 있는 부분을 뺀 글로 남는다

#### Scenario: 비밀을 status에 두는 리소스

- **WHEN** 공유 인증서가 발급되어 개인 키가 인증서의 status에 저장된다
- **THEN** 이력 줄에는 spec과 레이블만 담기므로 그 키는 이력에 없다

#### Scenario: 이력을 읽는 모든 길

- **WHEN** 비밀이 있는 리소스의 이력을 목록, 줄 하나, `compare=live`로 읽는다
- **THEN** 어느 답에도 비밀 값이 없다

#### Scenario: 봉인한 webhook 주소

- **WHEN** URL을 봉인한 알림 대상을 저장하고 주소를 유지한 뒤 다른 주소로 바꾼다
- **THEN** 주소 자리에 차례로 `set`, `same`, `changed` 비밀 표시가 남는다

### Requirement: 보존 한도를 넘은 줄은 오래된 것부터 지운다

이력 줄을 쓸 때, 상태 머신은 리소스마다의 줄 수(기본 100), 나이(기본 365일), 압축한 전체 크기(기본 64 MiB) 한도를 넘은 줄을 오래된 것부터 지워야 한다(SHALL).

#### Scenario: 리소스마다의 줄 수

- **GIVEN** `max_per_resource`가 10이다
- **WHEN** 네트워크를 만들고 20번 바꾸고 지운다
- **THEN** 가장 새 10줄만 남고 마지막 줄은 `delete`다

#### Scenario: 나이

- **GIVEN** `max_age_days`가 7이고 첫날에 만든 폴더 다섯의 줄이 있다
- **WHEN** 8일 뒤 다른 폴더를 만든다
- **THEN** 오래된 다섯 줄은 지워지고 새 줄만 남는다
- **AND** 나이는 노드의 시계가 아니라 새로 쓴 줄의 시각으로 잰다

#### Scenario: 전체 크기

- **GIVEN** `max_total_mib`가 8이다
- **WHEN** 압축해도 8 MiB를 넘는 줄들이 쌓인다
- **THEN** 가장 오래된 줄부터 지워 8 MiB 이하로 남는다

#### Scenario: 지운 리소스의 마지막 줄

- **GIVEN** 지운 리소스의 `delete` 줄이 나이나 전체 크기 한도를 넘었다
- **WHEN** 다른 리소스의 이력 줄을 쓴다
- **THEN** 그 `delete` 줄도 지워지고, 그 뒤로는 지운 리소스를 이력에서 찾거나 살릴 수 없다
- **AND** 방금 쓴 줄은 한도를 넘어도 남는다

#### Scenario: 한꺼번에 지우는 양

- **GIVEN** 나이 한도를 줄여 수천 줄이 한꺼번에 한도를 넘었다
- **WHEN** 이력 줄을 하나 쓴다
- **THEN** 나이와 전체 크기 때문에 지우려고 살피는 줄은 쓰기 한 번에 256줄까지다
- **AND** 이력을 쓰는 일이 없으면 한도를 넘은 줄도 그대로 남는다

### Requirement: 보존 한도는 설정으로 바꾼다

`PATCH /settings`의 `history`로 보존 한도를 바꾸면, API는 준 칸만 합치고 `max_per_resource` 10~1000, `max_age_days` 7~3650, `max_total_mib` 8~512 밖의 값을 400으로 거절해야 한다(SHALL).

#### Scenario: 범위 밖의 값

- **WHEN** `{"history": {"max_per_resource": 5}}`로 설정을 바꾼다
- **THEN** 400이고 설정은 그대로다

#### Scenario: 기본값으로 돌리기

- **GIVEN** `history`에서 `max_age_days`만 기본값과 다르다
- **WHEN** `{"history": {"max_age_days": 365}}`를 보낸다
- **THEN** 저장한 설정에서 `history` 칸이 없어진다

#### Scenario: 업그레이드 중

- **GIVEN** 노드 하나가 `config-history`를 알리지 않았다
- **WHEN** `{"history": {"max_age_days": 30}}`을 보낸다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 타임라인을 조건으로 거른다

`GET /history`는 줄을 새것부터 주고, `kind`·`key`·`folder`·`user`·`source`·`apply_set`·`since`·`until` 가운데 준 조건에 모두 맞는 줄만 주어야 한다(SHALL).

#### Scenario: 종류와 출처

- **GIVEN** 보안 그룹 `web-sg`를 CLI로 만들고 웹에서 바꿨다
- **WHEN** `GET /history?kind=SecurityGroup&source=cli`를 부른다
- **THEN** `create` 줄 하나만 온다(종류는 `security-group`과 `SecurityGroup` 둘 다 받는다)

#### Scenario: 폴더

- **WHEN** `folder=/prod`로 부른다
- **THEN** 줄에 남은 폴더가 지금 트리에서 `/prod`이거나 그 아래인 줄이 온다
- **AND** 그 뒤에 폴더의 이름이나 부모를 바꿨으면 옛 경로가 아니라 지금 경로로 찾는다
- **AND** `folder=network:/prod`면 네트워크 트리의 줄만 온다

#### Scenario: 기간

- **WHEN** `since`나 `until`을 유닉스 밀리초 또는 RFC 3339 시각으로 준다
- **THEN** 그 기간의 줄만 온다

#### Scenario: 잘못된 조건

- **WHEN** 모르는 `source`나 모르는 인자를 주거나, `kind` 없이 `key`를 준다
- **THEN** 400이다
- **AND** 없는 적용 묶음 이름을 `apply_set`으로 주면 404다

### Requirement: 타임라인을 쪽으로 이어 읽는다

`GET /history`는 읽을 수 있고 조건에 맞는 줄로 `limit`(기본 100, 1~1000)을 채우고, 더 있을 수 있으면 다음 쪽의 `before`로 쓸 `next_before`를 함께 주어야 한다(SHALL).

#### Scenario: 다음 쪽

- **WHEN** `limit=1`로 읽고 받은 `next_before`를 `before`로 주어 다시 읽는다
- **THEN** 앞 쪽의 줄보다 오래된 줄이 온다

#### Scenario: 한도 밖의 쪽 크기

- **WHEN** `limit`이 0이거나 1001이다
- **THEN** 400이다

#### Scenario: 맞는 줄이 드문 조건

- **GIVEN** 이력이 50,000줄을 넘고 최근 50,000줄에는 조건에 맞는 줄이 없다
- **WHEN** 그 조건으로 읽는다
- **THEN** 빈 쪽과 `next_before`가 오고, 그것으로 이어 읽을 수 있다

### Requirement: 목록의 줄은 바뀐 칸을 알려 준다

이력 목록은 spec 본문 대신, 바꾸기 줄마다 바로 앞 줄과(읽을 수 없는 앞 줄과의 비교는 확인 메모의 `Q-1637`) 달라진 칸의 경로(`changed`, 20개까지)와 짧은 앞뒤 값(`values`, 3개까지)을 주어야 한다(SHALL).

#### Scenario: 칸 하나를 바꾼 줄

- **WHEN** 보안 그룹의 `description`을 `a`에서 `b`로 바꾸고 이력을 읽는다
- **THEN** 그 줄의 `changed`는 `["description"]`이다

#### Scenario: 이름과 레이블

- **WHEN** 이름과 레이블 `team`을 바꾼다
- **THEN** `changed`에 `name`과 `labels.team`이 있다

#### Scenario: 값을 싣지 않는 칸

- **WHEN** 바뀐 칸이 목록이거나 64바이트를 넘는 글이거나 비밀이다
- **THEN** 경로는 `changed`에 있지만 `values`에는 없다

#### Scenario: 만들기와 지우기

- **WHEN** 만들기 줄이나 지우기 줄을 읽는다
- **THEN** `changed`는 비어 있다

### Requirement: 읽을 수 없는 리소스의 이력은 없는 것과 같다

이력을 읽거나 되돌리기를 요청한 사용자가 그 리소스를 지금 읽을 수 없거나 그 줄이 남은 때의 폴더에서 읽을 수 없으면, API는 그 줄을 목록에서 빼고 직접 물으면 없는 것과 같은 404로 답해야 한다(SHALL).

#### Scenario: 볼 수 없는 VM

- **GIVEN** `alice`는 폴더 `/a`만 읽을 수 있고 VM `b1`은 `/b`에 있다
- **WHEN** `alice`가 `b1`의 이력, `b1`의 줄 하나, `b1`의 되돌리기를 요청한다
- **THEN** 모두 없는 VM의 이름을 줬을 때와 같은 상태와 본문의 404다

#### Scenario: 다른 폴더에서 옮겨 온 VM

- **GIVEN** VM이 `alice`가 읽을 수 없는 폴더에서 읽을 수 있는 폴더로 옮겨졌다
- **WHEN** `alice`가 그 VM의 이력을 읽는다
- **THEN** 옮기기 전의 줄은 빠지고, 옮긴 줄의 상세는 앞 줄 없이(`against` 없음) 보인다

#### Scenario: 지운 리소스

- **GIVEN** 다른 폴더로 옮긴 적이 없는 리소스를 지웠다
- **WHEN** 그 이력을 읽는다
- **THEN** 그 리소스가 있던 폴더를 읽을 수 있는 사용자에게만 보인다

#### Scenario: 볼 수 있는 리소스의 없는 줄

- **GIVEN** 사용자가 보안 그룹 `web-sg`를 읽을 수 있다
- **WHEN** 그 이력에 없는 revision을 묻는다
- **THEN** 404이고, 오류는 리소스가 아니라 그 줄이 없다고 말한다

### Requirement: 리소스 하나의 이력은 지운 뒤에도 찾는다

`GET /history/{kind}/{key}`는 key를 id, 지금 이름, 지운 리소스의 마지막 이름 차례로 찾아 그 리소스의 줄을 새것부터 1,000줄까지 주어야 한다(SHALL).

#### Scenario: 지운 리소스를 이름으로

- **GIVEN** 보안 그룹 `web-sg`를 지웠고 같은 이름의 것이 없다
- **WHEN** `GET /history/security-group/web-sg`를 부른다
- **THEN** 첫 줄이 `delete`인 그 리소스의 이력이 온다

#### Scenario: 이름이 다시 쓰였을 때

- **GIVEN** `web-sg`를 지운 뒤 같은 이름으로 새로 만들었다
- **WHEN** 이름으로 이력을 읽는다
- **THEN** 새 리소스의 이력이 온다
- **AND** 지운 것의 이력은 그 id로 읽는다

#### Scenario: 지운 이름을 찾는 범위

- **WHEN** 지운 리소스를 이름으로 묻는데 최근 50,000줄 안에 그 이름의 줄이 없다
- **THEN** 404이고, 줄이 남아 있으면 id로는 읽힌다
- **AND** 폴더의 줄에는 화면 이름이 아니라 id가 이름으로 남으므로 지운 폴더는 id로 묻는다

### Requirement: 줄 하나를 앞 줄이나 지금 값이나 다른 줄과 견준다

`GET /history/{kind}/{key}/{revision}`은 그 줄의 전체 기록과, `compare`(`prev`·`live`·revision, 기본 `prev`)가 고른 것과 spec이 다른 경로마다 앞뒤 값을 주어야 한다(SHALL).

#### Scenario: 앞 줄과 비교

- **GIVEN** 보안 그룹의 `description`을 `a`에서 `b`로 바꿨다
- **WHEN** 바꾼 줄을 `compare` 없이 읽는다
- **THEN** `diff`는 `description`이 `a`에서 `b`로 바뀐 한 줄이다

#### Scenario: 지금 값과 비교

- **WHEN** 만든 줄을 `compare=live`로 읽는다
- **THEN** `diff`는 그 줄에서 지금 리소스까지의 차이다
- **AND** 양쪽에 다 있는 비밀 칸은 차이로 보이지 않고, 한쪽에만 있으면 값 없이 표시로 보인다

#### Scenario: 지운 리소스를 지금 값과 비교

- **WHEN** 지운 리소스의 줄을 `compare=live`로 읽는다
- **THEN** 견줄 상대(`against`)가 없고, 그 줄의 칸 모두가 없어진 것으로 `diff`에 나온다

#### Scenario: 다른 줄과 비교

- **WHEN** revision 20의 줄을 `compare=10`으로 읽는다
- **THEN** `against`는 10이고 `diff`는 10의 줄에서 20의 줄까지의 차이다

#### Scenario: 레이블만 바뀐 줄의 상세

- **WHEN** 레이블만 바뀐 줄을 읽는다
- **THEN** `diff`는 비어 있고, 바뀐 레이블은 목록의 `changed`로 안다

#### Scenario: 잘못된 비교 상대

- **WHEN** `compare`가 `prev`·`live`·숫자가 아니다
- **THEN** 400이고, 없거나 사용자가 읽을 수 없는 줄의 revision이면 404다

### Requirement: 관찰 노드는 구성원에게 이력을 읽어 온다

이력을 갖지 않는 관찰 노드가 이력 요청을 받으면, API는 리더부터 차례로 Raft 구성원에게 물어 답하고, 아무도 답하지 않으면 503 `history_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 구성원에게 읽기

- **GIVEN** 관찰 노드가 리더와 통한다
- **WHEN** 관찰 노드의 API로 `GET /history`를 부른다
- **THEN** 구성원에게서 읽은 줄이 온다

#### Scenario: 구성원과 끊겼을 때

- **WHEN** 관찰 노드가 어느 구성원에게서도 이력을 읽지 못한다
- **THEN** 503 `history_unavailable`이다

#### Scenario: 아주 큰 이력

- **GIVEN** 리소스 하나의 이력이 노드 사이 답 하나의 예산(32 MiB)보다 크다
- **WHEN** 관찰 노드로 그 이력을 읽는다
- **THEN** 예산에 드는 가장 새 줄들만 온다

### Requirement: 리소스 하나를 이력의 줄로 되돌린다

`POST /history/{kind}/{key}/restore`는 그 줄의 설정으로 선언형 계획을 세우고, `dry_run`이면 계획만, 아니면 막힌 단계가 없을 때에만 계획을 적용하는 Task를 시작해야 한다(SHALL).

#### Scenario: 미리 보기

- **GIVEN** 보안 그룹의 설명과 규칙을 바꿨다
- **WHEN** 만든 줄의 revision과 `"dry_run": true`로 되돌리기를 부른다
- **THEN** 200이고 계획은 바꾸기 한 단계이며 `description`과 `rules`의 차이를 보인다
- **AND** 클러스터의 revision은 그대로다

#### Scenario: 되돌리기

- **WHEN** 같은 요청을 `dry_run` 없이 보낸다
- **THEN** 202이고 답에 계획과 `apply` Task가 있다
- **AND** Task가 끝나면 설명과 규칙은 그 줄의 값이다

#### Scenario: 막힌 계획

- **WHEN** 계획에 막힌 단계가 있는데 `dry_run` 없이 되돌린다
- **THEN** 409 `plan_blocked`이고 아무것도 바뀌지 않는다

#### Scenario: 이미 그 값일 때

- **WHEN** 지금 값과 같은 줄로 되돌리는 계획을 본다
- **THEN** 바꿀 단계가 없다

#### Scenario: 되돌리기를 부를 수 있는 사람

- **WHEN** 어느 폴더에서도 `system.read`가 없는 사용자가 되돌리기를 부른다
- **THEN** 계획을 세우지 않고 403으로 거절한다

#### Scenario: 주소로 미리 보기를 고르기

- **WHEN** 하나 되돌리기를 본문의 `dry_run` 없이 `?dry_run=true`로 부른다
- **THEN** 본문에 `"dry_run": true`를 준 것과 같이 계획만 준다

### Requirement: 되돌리기는 그 줄의 설정 전체로 바꾼다

되돌리기는 그 줄의 spec과 레이블 전체를 적용하여, 그 줄에 없던 칸은 기본값으로 돌리고 그 뒤에 단 레이블은 떼야 한다(SHALL).

#### Scenario: 그때 기본값이던 칸

- **GIVEN** 알림 대상이 켜진 채(기본값) 만들어진 뒤 `enabled`가 `false`로 바뀌었다
- **WHEN** 만든 줄로 되돌린다
- **THEN** `enabled`는 다시 `true`다

#### Scenario: 서버가 다는 레이블

- **WHEN** 레이블이 달라진 리소스를 되돌린다
- **THEN** 레이블은 그 줄의 것이 되지만 `orbivisor.io/`로 시작하는 서버의 레이블은 지금 값을 둔다

### Requirement: 비밀과 이름과 전원은 되돌리지 않는다

되돌리기는 비밀 칸에 지금 저장한 값을 두고(보낼 곳이 달랐던 줄은 다음 요구사항과 확인 메모의 `Q-1697`) 이름과 전원 상태를 바꾸지 않으며, 그 줄에 비밀 표시가 있으면 계획에 경고 `secret_not_restored`를 달아야 한다(SHALL).

#### Scenario: 비밀이 있는 리소스

- **GIVEN** webhook 알림 대상의 URL·토큰·헤더가 저장돼 있다
- **WHEN** 앞선 줄로 되돌린다
- **THEN** 다른 칸은 그 줄의 값이 되고 URL과 토큰과 헤더의 값은 지금 저장한 값 그대로다
- **AND** 비밀 표시나 줄인 URL이 값으로 저장되지 않는다

#### Scenario: 그 뒤에 처음 넣은 비밀

- **GIVEN** 비밀 없이 만든 리소스에 그 뒤 비밀을 넣었고, 그 비밀을 보내는 대상은 그 줄과 지금이 같다
- **WHEN** 비밀이 없던 줄로 되돌린다
- **THEN** 지금 비밀은 그대로 남고, 그 줄에 비밀 표시가 없으므로 경고도 없다

#### Scenario: 켜진 VM

- **GIVEN** 꺼져 있을 때의 줄이 있는 VM이 지금 켜져 있다
- **WHEN** 그 줄로 되돌린다
- **THEN** 계획은 VM을 끄지 않는다

### Requirement: 되돌릴 수 없는 바뀜은 그 단계만 막는다

그 줄의 설정을 지금 적용할 수 없으면, 계획은 까닭의 코드를 달아 그 단계를 `blocked`로 두어야 한다(SHALL).

#### Scenario: 알림 대상의 갈래가 바뀌었다

- **GIVEN** SMTP 알림 대상을 webhook으로 바꿨다
- **WHEN** SMTP이던 줄로 되돌리는 계획을 세운다
- **THEN** 지금 비밀을 새 대상으로 보내지 않도록 그 단계가 `secret_target_changed`로 막힌다

#### Scenario: 비밀을 보낼 곳이 달랐던 줄

- **GIVEN** 비밀번호를 저장한 영역의 `url`을 바꿨고, 되돌릴 줄에도 비밀 표시가 있다
- **WHEN** 옛 `url`이던 줄로 되돌리는 계획을 세운다
- **THEN** 저장한 비밀번호를 옛 서버로 보내지 않도록 그 단계가 `secret_target_changed`로 막힌다

#### Scenario: Terraform이 관리하는 리소스

- **WHEN** Terraform이 관리하는 리소스를 되돌리는 계획을 세운다
- **THEN** `managed_elsewhere`로 막히고, `"force_conflicts": true`를 주면 막지 않는다

#### Scenario: 폴더가 달라졌다

- **WHEN** 지금과 다른 폴더에 있던 줄로 되돌린다
- **THEN** `immutable`로 막히고, 그 폴더가 지워졌으면 `missing_reference`로 막힌다

#### Scenario: 메모리 오버커밋을 다시 올린다

- **GIVEN** 메모리 오버커밋 120%를 확인하고 쓰다가 100%로 내렸다
- **WHEN** 설정을 120%이던 줄로 되돌린다
- **THEN** 409이고 단계는 `memory_risk_unacknowledged`로 막힌다
- **AND** `"acknowledge_memory_risk": true`를 주면 되돌리고, 확인한 사람을 설정과 감사 로그에 남긴다

#### Scenario: 쓰기 권한이 없다

- **GIVEN** 사용자가 리소스를 읽을 수는 있지만 바꿀 권한은 없다
- **WHEN** 되돌리는 계획을 세운다
- **THEN** 그 단계는 `forbidden`으로 막힌다

### Requirement: 지운 리소스를 이력에서 살린다

지운 리소스를 되돌릴 수 있으면 이력의 설정으로 다시 만들고, 새 이름을 따로 주지 않았고 어댑터가 id 재사용을 지원할 때만 옛 id를 써야 한다(SHALL).

#### Scenario: 같은 id로 살린다

- **GIVEN** 규칙이 있는 보안 그룹 `web-sg`를 지웠다
- **WHEN** 지우기 줄의 revision으로 되돌린다
- **THEN** 같은 id와 규칙의 `web-sg`가 다시 생긴다

#### Scenario: 이름이 그새 쓰였다

- **GIVEN** 지운 뒤 같은 이름의 보안 그룹을 새로 만들었다
- **WHEN** 지운 것을 되돌린다
- **THEN** `dry_run`이어도 409 `name_taken`이다
- **AND** `"name": "web-sg-old"`를 주면 새 id로 살아난다

#### Scenario: 원래 이름으로 복원해도 새 id를 받는다

- **WHEN** 원래 이름을 쓸 수 있는 `shared-folder`나 `s3-bucket`의 복원을 완료한다
- **THEN** 새 id를 받는다. `folder`·`grant`·`remote`도 옛 id를 재사용하지 않는다

#### Scenario: 접근 키를 발급했던 버킷을 지웠다

- **WHEN** 원래 폴더가 남아 있고 같은 이름을 다시 쓸 수 있어 `POST /history/s3-bucket/{id}/restore`로 복원 계획을 요청한다
- **THEN** 삭제된 버킷의 설정으로 새로 만드는 단계에 `objects_not_restored` 경고가 붙는다. 버킷 안의 객체와 접근 키는 되살리지 않는다
- **AND** 아직 있는 버킷은 이 경고 없이 설정을 되돌리며 현재 접근 키는 유지한다

#### Scenario: 비밀이 있던 리소스

- **GIVEN** webhook 알림 대상을 지웠다
- **WHEN** 그 줄로 되돌리는 계획을 세운다
- **THEN** 줄인 URL을 채울 값이 없어 `secret_missing`으로 막힌다

#### Scenario: 비밀 칸을 빼고 살린다

- **GIVEN** cloud-init 비밀번호가 있던 VM을 디스크 볼륨은 남기고 지웠다
- **WHEN** 그 줄로 되돌리는 계획을 세운다
- **THEN** 비밀번호 없이 만드는 단계가 되고 경고 `secret_not_restored`가 붙는다

### Requirement: 데이터가 없어진 리소스는 살리지 않는다

지운 볼륨, 지운 백업 저장소, 또는 디스크 볼륨이 하나라도 없는 VM을 되돌리면, 계획은 그 단계를 `data_lost`로 막아야 한다(SHALL).

#### Scenario: 지운 볼륨

- **WHEN** 지운 볼륨 `data`를 `dry_run`으로 되돌린다
- **THEN** 200이고 그 단계는 `data_lost`로 막힌다
- **AND** `dry_run` 없이 부르면 409 `plan_blocked`다

#### Scenario: 디스크를 잃은 VM

- **GIVEN** VM `web`과 그 디스크 볼륨 `web-root`를 지웠다
- **WHEN** `web`을 되돌린다
- **THEN** `data_lost`로 막히고 문구는 없는 볼륨의 이름을 댄다
- **AND** 디스크 볼륨이 모두 남아 있으면 같은 id로 살아난다

### Requirement: 범위 안의 리소스를 한 시점으로 되돌린다

`POST /history/restore`는 `scope`(`kinds`·`folder`·`apply_set`·`keys` 가운데 하나 이상, 모두 맞는 것)에 든 리소스마다 `at`(revision 또는 시각)의 마지막 줄을 찾아 한 계획으로 되돌려야 한다(SHALL).

#### Scenario: 폴더를 한 시점으로

- **GIVEN** 그 시점 뒤에 `/prod`의 VM `web01`은 메모리를 바꿨고 `web02`는 디스크를 남기고 지웠다
- **WHEN** `{"at": {"revision": <그 시점>}, "scope": {"folder": "/prod"}}`로 되돌린다
- **THEN** `web01`의 메모리는 그때 값이 되고 `web02`는 같은 id로 살아난다

#### Scenario: 지운 것을 살리지 않기

- **WHEN** 같은 요청에 `"recreate_deleted": false`를 준다
- **THEN** 지운 `web02`는 계획에 없다

#### Scenario: 범위가 비었다

- **WHEN** `scope`가 비어 있다
- **THEN** 400이다(클러스터 전체를 한 번에 되돌리지 않는다)

#### Scenario: 그 시점을 모르는 리소스

- **GIVEN** 지금 있는 리소스의 남은 이력이 그 시점 뒤의 `update` 줄부터 시작한다(보존 한도로 지워졌거나 기능을 켜기 전에 만들었다)
- **WHEN** 계획을 세운다
- **THEN** 그 단계는 `history_expired`로 막힌다
- **AND** 이미 지워진 리소스이거나 이력 줄이 하나도 없는 리소스면 막힘도 없이 계획에 나오지 않는다

#### Scenario: 살릴 이름이 그새 쓰였다

- **GIVEN** 그 시점 뒤에 지운 리소스와 같은 이름의 것이 새로 생겼다
- **WHEN** 그 시점으로 되돌리는 계획을 세운다
- **THEN** 요청 전체가 아니라 그 단계만 `name_taken`으로 막힌다

#### Scenario: 읽을 수 없는 리소스

- **WHEN** 범위에 요청한 사용자가 읽을 수 없는 리소스가 있다
- **THEN** 그 리소스는 알림 없이 계획에서 빠진다

#### Scenario: 잘못된 범위와 시점

- **WHEN** `keys`가 `종류/이름` 꼴이 아니거나, 되돌릴 수 없는 종류를 주거나, 시각을 풀 수 없다
- **THEN** 400이고, 없는 적용 묶음이면 404다

### Requirement: 시점 뒤에 만든 것은 요청할 때만 지운다

시점 되돌리기는 그 시점에 없던 리소스를 `delete_created`가 참일 때만 지우고, VM·볼륨·백업 저장소는 `allow_data_loss`까지 참이 아니면 `protected`로 막아야 한다(SHALL).

#### Scenario: 데이터가 있는 리소스

- **GIVEN** 그 시점 뒤에 `/prod`에 VM `web03`을 만들었다
- **WHEN** `"delete_created": true`로 계획을 세운다
- **THEN** `web03`의 단계는 `protected`로 막힌다
- **AND** `"allow_data_loss": true`를 더하면 지우기 단계가 되고, 적용하면 `web03`이 지워진다

#### Scenario: 고르지 않았을 때

- **WHEN** `delete_created` 없이 되돌린다
- **THEN** 그 뒤에 만든 리소스는 그대로 남는다

### Requirement: 되돌린 줄은 되돌린 곳을 가리킨다

되돌리기가 리소스를 바꾸면, 되돌리기가 쓴 이력 줄은 `restored_from`에 되돌린 줄이나 시점의 revision을, 출처와 사유에 되돌리기를 요청한 쪽의 것을 담아야 한다(SHALL).

#### Scenario: 되돌린 뒤의 이력

- **WHEN** 토큰만으로(클라이언트 머리 없이) `"reason": "roll back INC-9"`를 주어 되돌린다
- **THEN** 새 줄의 `restored_from`은 되돌린 줄의 revision이고 `reason`은 `roll back INC-9`다
- **AND** `source`는 `apply`가 아니라 요청한 쪽의 `api`다

#### Scenario: 감사 로그

- **WHEN** 설정(`settings`)을 revision 4210의 줄로, `dry_run` 없이 되돌리기 API로 바로 되돌린다
- **THEN** 감사 로그의 설명은 `history restore settings cluster -> r4210`으로 시작한다
- **AND** CLI나 웹처럼 미리 본 계획을 `POST /apply`로 적용하면 설명은 `apply (`로 시작하고 계획의 id를 담는다

#### Scenario: 시점 되돌리기의 줄

- **WHEN** 여러 리소스를 한 시점으로 되돌린다
- **THEN** 되돌린 줄들의 `restored_from`은 모두 같다. 그 시점까지 클러스터 전체의 이력에서 가장 새 줄의 revision이다

### Requirement: CLI로 이력을 본다

`orbivisorctl history`는 타임라인을 표로 보이고, `orbivisorctl history show`는 줄 하나와 `--compare`로 고른 상대의 차이를 보여야 한다(SHALL).

#### Scenario: 거른 타임라인

- **WHEN** `orbivisorctl history vm web01 --source cli --limit 5`를 실행한다
- **THEN** 그 VM의 줄을 `REVISION TIME USER SOURCE OP KIND NAME CHANGED` 표로 보인다
- **AND** 토큰의 바뀜에 사용자가 없으면 `token:<이름>`, 되돌린 줄은 `cli (restore r5)`처럼 보인다
- **AND** 바뀐 칸이 넷을 넘으면 셋과 나머지 수를 보이고, 더 오래된 줄이 있으면 그 경계 revision을 알린다

#### Scenario: 줄 하나의 비교

- **WHEN** `orbivisorctl history show vm web01 81234 --compare live`를 실행한다
- **THEN** 바꾼 사람과 출처와 사유, 지금 값과 다른 경로마다의 앞뒤 값을 보인다

### Requirement: CLI로 되돌린다

`orbivisorctl restore`는 서버의 계획을 먼저 보이고, 확인을 받거나 `--yes`가 있을 때에만 바로 그 계획을 적용해야 한다(SHALL).

#### Scenario: 하나 되돌리기

- **WHEN** `orbivisorctl restore vm web01 --revision 42 --reason "undo INC-1"`을 실행하고 물음에 `y`로 답한다
- **THEN** 보인 계획을 적용하고 Task가 끝나면 만들고 바꾸고 지운 수를 보인다(`--no-wait`면 기다리지 않는다)

#### Scenario: 묻지 못할 때

- **WHEN** 단말이 아닌 곳에서 `--yes` 없이 실행한다
- **THEN** 계획만 보이고 되돌리지 않은 채 오류로 끝난다

#### Scenario: 막힌 계획

- **WHEN** 계획에 막힌 단계가 있다
- **THEN** 묻지 않고 막힌 단계의 수를 알리며 오류로 끝난다(`--dry-run`이면 계획만 보이고 정상으로 끝난다)

#### Scenario: 바꿀 것이 없을 때

- **WHEN** 지금 값과 같은 줄로 `orbivisorctl restore`를 실행한다
- **THEN** 묻지 않고 `No changes.`를 보이며 정상으로 끝난다

#### Scenario: 시점 되돌리기

- **WHEN** `orbivisorctl restore --at 1200 --folder /prod --delete-created --allow-data-loss`를 실행한다
- **THEN** revision 1200으로 되돌리는 계획을 요청한다(`--at 2h`나 RFC 3339면 시각이다)
- **AND** `--folder`·`--set`·`--kind`·`--key`가 하나도 없으면 요청하지 않고 거절한다

### Requirement: 웹의 변경 기록에서 보고 되돌린다

웹의 `/history` 화면은 읽을 수 있는 바뀜을 거르고 앞뒤 값으로 보이고, 되돌리기는 그 리소스를 바꿀 권한이 있는 사용자에게만 내놓으며 서버의 계획을 보인 뒤에만 적용해야 한다(SHALL).

#### Scenario: 거르고 펼치기

- **WHEN** 종류·출처·사용자·폴더·기간을 고른다
- **THEN** 적용 단추 없이 바로 걸러지고, 줄을 펼치거나 대상을 누르면 앞뒤 값의 표가 열린다
- **AND** 비밀은 값 없이 바뀌었다는 표시로 보인다

#### Scenario: 줄로 되돌리기

- **WHEN** 줄의 서랍에서 되돌리기를 고른다
- **THEN** 서버의 계획을 보이고, 확인하면 그 계획을 적용한다
- **AND** 막힌 계획이면 되돌리기 단추가 꺼져 있고, 계획이 낡았거나 없어졌으면 계획을 다시 세운다

#### Scenario: 이름이 쓰였거나 Terraform이 관리하는 리소스

- **WHEN** 살리려는 리소스의 이름이 그새 쓰였다
- **THEN** 새 이름을 받아 계획을 다시 세운다
- **AND** 막힌 까닭이 모두 `managed_elsewhere`면 넘겨받기를 고르는 칸을 보이고, 고르면 `force_conflicts`로 계획을 다시 세운다

#### Scenario: 처음 보이는 범위와 찾기

- **WHEN** 기간을 고르지 않고 `/history`를 연다
- **THEN** 최근 7일의 줄을 보이고, 찾기는 이미 읽은 줄 안에서만 한다
- **AND** 리소스의 메뉴에서 연 변경 기록 서랍은 그 리소스의 줄만 보인다

#### Scenario: 읽기만 하는 사용자

- **WHEN** 쓰기 권한이 없는 사용자가 서랍을 연다
- **THEN** 되돌리기 단추가 없고, 어느 종류의 쓰기 권한도 없으면 화면의 시점 되돌리기도 없다

#### Scenario: 한 시점으로 되돌리기

- **WHEN** 시각과 폴더를 고르고 계획을 본 뒤 입력을 바꾼다
- **THEN** 본 계획은 버려지고 다시 계획을 봐야 적용할 수 있다
- **AND** 데이터를 잃어도 된다는 선택은 그 뒤 만든 것 지우기를 고른 뒤에만 켤 수 있다

### Requirement: 설정 이력에서 네트워크 비밀을 가린다

이력은 올린 TLS 인증서의 `key_pem`과 라우터와 EVPN 네트워크 영역에 중첩된 `password`의 값을 가려야 한다(SHALL).

#### Scenario: 현재 목록에 없는 항목을 되살린다

- **WHEN** 과거의 가려진 비밀을 현재 목록의 같은 순번에서 찾는데 항목이 이미 사라졌다
- **THEN** 채울 값을 찾지 못한 것으로 처리한다. 비밀 칸을 빠뜨린 채 복원하지 않는다
- **AND** 인증서의 공개 체인은 개인 키와 별도로 취급한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 기록 종류의 설정이 바뀔 때마다 이력 한 줄이 남는다 | `crates/orbivisor-cluster/src/history.rs::record` `crates/orbivisor-cluster/src/cluster.rs::attribute` | `crates/orbivisor-cluster/src/state_machine.rs::attributed_writes_leave_history_rows` `crates/orbivisor-cluster/src/state_machine.rs::labels_count_and_secrets_never_reach_history` | 시험 |
| 이력을 남기는 종류와 되돌릴 수 있는 종류는 정해져 있다 | `crates/orbivisor-types/src/resource.rs::history_tracked` `crates/orbivisor-api/src/declarative/export.rs::parse_kind` `crates/orbivisor-types/src/manifest.rs::ALL` `crates/orbivisor-api/src/declarative/kinds/mod.rs::adapter` | `crates/orbivisor-types/src/resource.rs::every_kind_is_classified_for_history` `crates/orbivisor-types/src/manifest.rs::manifest_kinds_map_to_store_kinds` `crates/orbivisor-api/tests/history_api.rs::timeline_shows_changed_paths_sources_and_comparisons` | 시험 |
| 모든 구성원이 같은 이력을 갖는다 | `crates/orbivisor-cluster/src/leader.rs` `crates/orbivisor-cluster/src/history.rs::snapshot_rows` `crates/orbivisor-cluster/src/history.rs::install_rows` | `crates/orbivisor-cluster/tests/history.rs::followers_forward_attributed_writes_and_every_node_keeps_the_same_history` `crates/orbivisor-cluster/src/state_machine.rs::history_is_deterministic` `crates/orbivisor-cluster/src/state_machine.rs::snapshot_carries_history_and_is_unchanged_without_it` | 시험 |
| 모든 노드가 기능을 알 때만 이력이 남고 열린다 | `crates/orbivisor-cluster/src/cluster.rs::attribute` `crates/orbivisor-api/src/history.rs::timeline` `crates/orbivisor-api/src/history.rs::restore_one` | `crates/orbivisor-cluster/tests/history.rs::writes_are_not_attributed_until_every_node_has_the_feature` | 시험 |
| 줄은 누가 어디서 왜 바꿨는지 담는다 | `crates/orbivisor-api/src/audit.rs::change_meta` `crates/orbivisor-api/src/audit.rs::set_principal` `crates/orbivisor-api/src/audit.rs::note_token_name` `crates/orbivisor-types/src/history.rs::from_client` `crates/orbivisor-types/src/history.rs::clean_reason` | `crates/orbivisor-api/tests/config_history.rs::api_writes_carry_actor_client_reason_and_audit_id` `crates/orbivisor-api/tests/config_history.rs::session_writes_come_from_the_web` `crates/orbivisor-types/src/history.rs::sources_from_client_header` `crates/orbivisor-types/src/history.rs::reasons_are_cleaned` | 시험 |
| 요청 뒤에서 일어난 바뀜의 출처를 구별한다 | `crates/orbivisor-api/src/tasks.rs::task_change` `crates/orbivisor-api/src/declarative/apply.rs::run` `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/declarative/kinds/volume.rs` | `crates/orbivisor-api/tests/config_history.rs::task_writes_carry_the_requester_and_the_task` `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative.rs::pools_terraform_labels_and_single_deletes` `crates/orbivisor-api/tests/ai_proposals.rs::a_proposal_is_previewed_by_the_server_and_applied_as_the_approver` `crates/orbivisor-cluster/tests/history.rs::followers_forward_attributed_writes_and_every_node_keeps_the_same_history` | 시험 |
| 비밀은 값 없이 바뀜 표시만 남는다 | `crates/orbivisor-types/src/history.rs::history_mask` `crates/orbivisor-types/src/history.rs::secret_paths` `crates/orbivisor-types/src/acme.rs::CertificateStatus` `crates/orbivisor-types/src/history.rs::is_sealed_at` `crates/orbivisor-types/src/history.rs::mask_key` | `crates/orbivisor-cluster/src/state_machine.rs::labels_count_and_secrets_never_reach_history` `crates/orbivisor-types/src/history.rs::masks_webhook_urls_headers_and_catalog_urls` `crates/orbivisor-types/src/history.rs::view_redaction_is_covered_by_history_mask` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/tests/ai_settings.rs::deleting_the_settings_removes_the_key_from_the_cluster` `crates/orbivisor-api/tests/pools_nvme.rs::nvme_keys_are_write_only_and_can_be_replaced` | 시험 |
| 보존 한도를 넘은 줄은 오래된 것부터 지운다 | `crates/orbivisor-cluster/src/history.rs::record` `crates/orbivisor-cluster/src/history.rs::read_limits` | `crates/orbivisor-cluster/src/state_machine.rs::retention_per_resource_keeps_the_newest_rows` `crates/orbivisor-cluster/src/state_machine.rs::retention_by_age_uses_the_command_time` `crates/orbivisor-cluster/src/state_machine.rs::retention_by_total_bytes_drops_the_oldest` | 시험 |
| 보존 한도는 설정으로 바꾼다 | `crates/orbivisor-api/src/settings.rs::HistorySettingsPatch` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::settings_history_is_patched_in_range_behind_its_feature` | 시험 |
| 타임라인을 조건으로 거른다 | `crates/orbivisor-api/src/history.rs::timeline` `crates/orbivisor-api/src/history.rs::matches` `crates/orbivisor-api/src/history.rs::parse_folder` `crates/orbivisor-api/src/history.rs::within` | `crates/orbivisor-api/tests/history_api.rs::timeline_shows_changed_paths_sources_and_comparisons` `crates/orbivisor-api/src/history.rs::folders_filter_by_path_and_tree` | 시험 |
| 타임라인을 쪽으로 이어 읽는다 | `crates/orbivisor-api/src/history.rs::timeline` | `crates/orbivisor-api/tests/history_api.rs::timeline_shows_changed_paths_sources_and_comparisons` | 시험 |
| 목록의 줄은 바뀐 칸을 알려 준다 | `crates/orbivisor-api/src/history.rs::changed` | `crates/orbivisor-api/src/history.rs::changed_lists_spec_label_and_name_paths` `crates/orbivisor-api/src/history.rs::changed_values_skip_long_lists_and_secrets` | 시험 |
| 읽을 수 없는 리소스의 이력은 없는 것과 같다 | `crates/orbivisor-api/src/history.rs::can_read` `crates/orbivisor-api/src/history.rs::row_readable` `crates/orbivisor-api/src/history.rs::no_row` | `crates/orbivisor-api/tests/history_api.rs::history_hides_objects_the_caller_cannot_read` | 시험 |
| 리소스 하나의 이력은 지운 뒤에도 찾는다 | `crates/orbivisor-api/src/history.rs::resource_history` `crates/orbivisor-api/src/history.rs::resolve_key` | `crates/orbivisor-api/tests/history_api.rs::deleted_objects_come_back_with_their_id_unless_they_hold_data` | 시험 |
| 줄 하나를 앞 줄이나 지금 값이나 다른 줄과 견준다 | `crates/orbivisor-api/src/history.rs::history_row` `crates/orbivisor-api/src/history.rs::neutral_secrets` | `crates/orbivisor-api/tests/history_api.rs::timeline_shows_changed_paths_sources_and_comparisons` | 시험 |
| 관찰 노드는 구성원에게 이력을 읽어 온다 | `crates/orbivisor-api/src/history.rs::read` `crates/orbivisor-api/src/history.rs::unavailable` `crates/orbivisor-peer/src/history.rs::fit_reply` | — | 코드 |
| 리소스 하나를 이력의 줄로 되돌린다 | `crates/orbivisor-api/src/history.rs::restore_one` `crates/orbivisor-api/src/history.rs::finish` | `crates/orbivisor-api/tests/history_api.rs::restoring_one_object_plans_and_marks_the_row` | 시험 |
| 되돌리기는 그 줄의 설정 전체로 바꾼다 | `crates/orbivisor-api/src/history.rs::restore_doc` `crates/orbivisor-api/src/declarative/plan.rs::make_plan` | `crates/orbivisor-api/tests/history_api.rs::restore_brings_back_fields_that_were_at_their_default` `crates/orbivisor-api/src/declarative/plan.rs::terraform_owns_all_labels_but_the_servers` | 시험 |
| 비밀과 이름과 전원은 되돌리지 않는다 | `crates/orbivisor-api/src/history.rs::restore_doc` `crates/orbivisor-api/src/history.rs::fill_secrets` | `crates/orbivisor-api/tests/history_api.rs::webhook_targets_restore_without_their_hidden_url_and_headers` `crates/orbivisor-api/tests/history_api.rs::restore_brings_back_fields_that_were_at_their_default` `crates/orbivisor-api/src/history.rs::secret_marks_take_the_live_value_or_go` | 시험 |
| 되돌릴 수 없는 바뀜은 그 단계만 막는다 | `crates/orbivisor-api/src/history.rs::restore_doc` `crates/orbivisor-api/src/history.rs::acknowledge` `crates/orbivisor-api/src/declarative/plan.rs::make_plan` | `crates/orbivisor-api/tests/history_api.rs::restoring_across_a_target_kind_switch_blocks_only_that_step` `crates/orbivisor-api/tests/overcommit.rs::declarative_apply_and_history_restore_need_an_explicit_memory_acknowledgement` | 시험 |
| 지운 리소스를 이력에서 살린다 | `crates/orbivisor-api/src/history.rs::restore_one` `crates/orbivisor-api/src/history.rs::fill_secrets` `crates/orbivisor-cluster/src/change.rs::reuse_id` `crates/orbivisor-api/src/history.rs::restore_doc` `crates/orbivisor-api/src/history.rs::data_block` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::to_manifest` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::update` `crates/orbivisor-api/src/declarative/kinds/mod.rs::keeps_id_on_restore` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::ShareAdapter` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::BucketAdapter` `crates/orbivisor-api/src/declarative/apply.rs::run_step` | `crates/orbivisor-api/tests/history_api.rs::deleted_objects_come_back_with_their_id_unless_they_hold_data` `crates/orbivisor-api/tests/history_api.rs::webhook_targets_restore_without_their_hidden_url_and_headers` `crates/orbivisor-api/tests/buckets.rs::buckets_are_declared_without_their_keys` | 시험 |
| 데이터가 없어진 리소스는 살리지 않는다 | `crates/orbivisor-api/src/history.rs::data_block` | `crates/orbivisor-api/tests/history_api.rs::deleted_objects_come_back_with_their_id_unless_they_hold_data` | 시험 |
| 범위 안의 리소스를 한 시점으로 되돌린다 | `crates/orbivisor-api/src/history.rs::restore_point` `crates/orbivisor-api/src/history.rs::at_point` | `crates/orbivisor-api/tests/history_api.rs::a_folder_goes_back_to_a_point_in_time` `crates/orbivisor-api/src/history.rs::points_in_time_are_judged_from_the_rows_before` | 시험 |
| 시점 뒤에 만든 것은 요청할 때만 지운다 | `crates/orbivisor-api/src/history.rs::restore_point` | `crates/orbivisor-api/tests/history_api.rs::a_folder_goes_back_to_a_point_in_time` | 시험 |
| 되돌린 줄은 되돌린 곳을 가리킨다 | `crates/orbivisor-api/src/history.rs::meta_for` `crates/orbivisor-api/src/history.rs::finish` `crates/orbivisor-api/src/declarative/apply.rs::run` `crates/orbivisor-api/src/declarative/mod.rs::apply` | `crates/orbivisor-api/tests/history_api.rs::restoring_one_object_plans_and_marks_the_row` `crates/orbivisor-api/tests/overcommit.rs::declarative_apply_and_history_restore_need_an_explicit_memory_acknowledgement` `crates/orbivisord/tests/web.rs::browser_restores_a_vm_from_its_config_history` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| CLI로 이력을 본다 | `crates/orbivisorctl/src/history.rs::history` `crates/orbivisorctl/src/history.rs::history_row` | `crates/orbivisorctl/src/history.rs::history_lists_rows_with_filters` | 시험 |
| CLI로 되돌린다 | `crates/orbivisorctl/src/history.rs::restore` `crates/orbivisorctl/src/history.rs::restore_request` | `crates/orbivisorctl/src/history.rs::restore_bodies_for_one_and_a_point_in_time` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| 웹의 변경 기록에서 보고 되돌린다 | `web/src/history/HistoryPage.tsx::HistoryPage` `web/src/history/api.ts::canRestore` `web/src/history/RestoreDialog.tsx::RestoreDialog` `web/src/history/ChangeDrawer.tsx::ResourceHistoryDrawer` `web/src/history/PointInTimeDialog.tsx::PointInTimeDialog` | `web/src/history/HistoryPage.test.tsx` `web/e2e/history.spec.ts` `crates/orbivisord/tests/web.rs::browser_restores_a_vm_from_its_config_history` | 시험 |
| 설정 이력에서 네트워크 비밀을 가린다 | `crates/orbivisor-types/src/history.rs::secret_paths` `crates/orbivisor-types/src/history.rs::history_mask` `crates/orbivisor-api/src/history.rs::fill_secrets` | `crates/orbivisor-types/src/history.rs::view_redaction_is_covered_by_history_mask` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 계획 194·195에서 추가한 공유 폴더와 버킷의 기록·복원, 웹의 종류 목록을 대조했다. 버킷 복원 경고는 모의 API 시험의 계획 응답 단언을 확인했다. 실제 객체를 복원하는 실험은 하지 않았다.

- **369fe894 대조** — 전체 리소스 종류는 72개다. `history_tracked`의 기록 대상과 `secret_paths`의 재귀 가리기를 대조했다. SCIM 토큰 해시의 이력 출력은 코드 근거다. 저장 시 잠그는 필드는 별도이며 `crates/orbivisor-types/src/sealed.rs::fields`에서 `scim-group`에는 해당 필드가 없다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md` §7·§12·§13과 계획 73이 이력, 되돌리기, 기능 `config-history`를 만들었다.
    그때의 기록 종류보다 지금이 많다(`node-hardware`·`node-power`·`gpu-pool`·`node-group`·`network-zone`·`pdu`·`key-provider`·`ai-assistant`·`recovery-plan`·`shared-folder`·`s3-bucket`).
  - 하나 되돌리기의 "설정 전체로 바꾸기", webhook URL·헤더 가리기, 갈래가 바뀐 비밀의 단계 막힘은 계획 73의 리뷰 1·2에서 더해졌다.
- **실기 확인**: 설계의 스테이지 7은 실제 orbivisord로 적용·되돌리기 흐름과 브라우저 되돌리기를 돌렸다고 적었다. 64 MiB 이력의 스냅샷 보내기
  시간은 재지 않았다고 같은 절이 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/declarative.md`의 지운 리소스 살리기는 새 id를 받는 예외에 공유 폴더와 버킷을 들지 않는다. 두 어댑터는 모두 `crates/orbivisor-api/src/declarative/kinds/mod.rs::keeps_id_on_restore`의 기본값 `false`를 따른다.
  - `docs/guide/declarative.md` 설정 기록 — 기록 종류를 "매니페스트 스물여섯에 … 더한 서른하나", 되돌릴 것을 "매니페스트 스물여섯 종류"라 한다 — 코드는 42개와
    33개다.
  - 같은 절, `orbivisorctl history --help`, `GET /history`의 API 문서(`crates/orbivisor-api/src/history.rs::HistoryQuery`)의 출처 목록에 `assistant`가 없다 — 서버는 남기고
    거르기에도 받는다.
  - `web/src/history/api.ts`의 주석은 거르기 종류가 서버의 `history_tracked`와 같다고 한다 — 29개뿐이다(아래 남은 의문).
  - `crates/orbivisor-api/src/history.rs::FolderPaths`의 주석은 이력에 있는 지운 폴더도 본다고 한다 — 타임라인의 폴더 조건은 지금 있는 폴더만 읽는다. 지운 폴더를
    더하는 것은 시점 되돌리기뿐이다.
  - `orbivisorctl restore --help`의 `--force-conflicts`는 "Terraform·다른 묶음이 관리하는 객체도 되돌린다"고 한다 — 되돌리기는 적용 묶음이 관리하는 객체를 처음부터 막지 않고
    Terraform만 막는다(`crates/orbivisor-api/src/declarative/plan.rs::conflict`).
  - `docs/guide/declarative.md` 되돌리기는 지운 리소스의 비밀 칸을 "빼고 경고"한다고 한다 — webhook의 URL은 `secret_missing`으로 막히고, 비밀이 꼭 있어야 하는 종류는 계획 전체가
    400이다(아래 결함 의심).
  - `docs/guide/declarative.md`와 `docs/guide/access.md`는 지운 리소스의 기록을 "마지막 폴더 기준"으로 보인다고 한다 — 전체 타임라인과 줄 상세는 줄마다의 폴더를 본다(아래 결함 의심).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 버킷 복원 시험은 지운 뒤의 계획 경고만 확인한다. 공유 폴더와 버킷의 재생성 id, 기존 버킷의 키 보존은 복원 처리기와 선언형 어댑터를 대조했다.
  - `node-fence` 되돌리기의 400, 흐름 관측의 줄 없음(종류 표 시험은 있다)
  - 이력 읽기와 되돌리기의 409 `cluster_upgrading`(쓰기와 설정 `history` 쪽은 시험이 있다)
  - Task가 쓴 줄에 사유와 `request`가 없는 것, 적용이 따로 시작한 Task의 줄, 공유 인증서의 키가 이력에 없는 것
  - 한 번에 256줄까지만 살피는 것, 지운 리소스의 마지막 줄이 지워지는 것, 50,000줄을 훑은 빈 쪽과 이름 찾기, `limit` 범위, `since`·`until`
  - 모르는 `source`·모르는 인자·`kind` 없는 `key`의 400, 없는 적용 묶음의 404, 폴더 조건의 HTTP 요청(경로를 가리는 함수의 단위 시험은 있다), `changed`의 20개 한도
  - 이름이 다시 쓰였을 때 이름과 id로 읽기, 지운 리소스의 읽기 권한, 없는 줄의 404 문구
  - 지운 리소스의 `compare=live`, 다른 revision과의 비교와 그 404, 잘못된 `compare`의 400, 레이블만 바뀐 줄의 빈 `diff`, 한쪽에만 있는 비밀의 표시
  - 근거가 `코드`인 "관찰 노드는 구성원에게 이력을 읽어 온다"에도 일부만 보는 시험이 있다: `crates/orbivisor-peer/tests/grpc.rs::members_serve_their_configuration_history`(구성원 사이의 읽기),
    `crates/orbivisor-peer/src/history.rs::replies_fit_the_byte_budget`(답의 예산).
  - 되돌리기의 403과 `?dry_run=true`, 뒤에 처음 넣은 비밀에 경고가 없는 것(비밀이 남는 것은 시험이 있다), 전원을 되돌리지 않는 것
  - "비밀을 보낼 곳이 달랐던 줄"(갈래가 바뀐 경우는 시험이 있다)
  - 되돌리기의 `managed_elsewhere`와 `force_conflicts`(`POST /apply`와 웹 화면 쪽은 시험이 있다), 폴더가 다를 때의 `immutable`·`missing_reference`, 권한 없는 단계의 `forbidden`
  - 디스크를 잃은 VM과 지운 백업 저장소의 `data_lost`, 비밀 칸을 빼고 살리는 VM의 경고
  - `recreate_deleted: false`, `delete_created` 없이 남는 것, 시점 계획의 `history_expired`(판단 함수의 단위 시험은 있다)와 `name_taken`, 읽을 수 없는 것이 빠지는 것, 잘못된 범위
  - 시점 되돌리기의 `restored_from`, 미리 본 계획을 적용할 때의 감사 설명
  - CLI의 `history show` 출력, 물음과 단말이 아닐 때의 거절, 막힌 계획의 끝맺음, `No changes.`(`--yes`로 되돌리는 길은 시험이 있다)
  - 살아 있는 리소스를 되돌릴 때의 경고 `secret_not_restored`와 이름을 바꾸지 않는 것(두 코드 모두 단언하는 Rust 시험이 없다 — 웹 시험은 가짜 답에 넣어 보일 뿐이다)
  - 타임라인의 `apply_set` 조건, `values`의 3개 한도(두 단위 시험 모두 짧은 값이 꼭 셋이다), 리소스 이력의 1,000줄 한도, 양쪽에 다 있는 비밀이 `compare=live`의 차이로 보이지 않는 것
  - 이력을 쓰는 일이 없으면 한도를 넘은 줄도 남는 것, 방금 쓴 줄은 한도를 넘어도 남는 것
  - `folder`·`grant`·`remote`를 살리면 id가 달라지는 것, 시점 되돌리기의 `kinds`·`apply_set` 범위와 시각으로 준 `at`(시험은 `folder`·`keys`와 revision만 쓴다), CLI의 `--at 2h`
- **다루지 않는 것**:
  - 계획의 의존 차례와 저장(30분), 낡은 계획의 412 `plan_stale`, `immutable`·`missing_reference`·`forbidden`의 막힘 규칙 — `declarative-apply`,
    `managed_elsewhere`·`secret_missing`·`secret_target_changed` — `declarative-compare`
  - 매니페스트와 지금 값의 비교, 매니페스트의 비밀 참조 — `declarative-compare`, 매니페스트로 내보내기 — `manifest-export`
  - 드리프트와 "누가 바꿨나", 실제 값을 선언으로 받아들이기 — `apply-sets`
  - 요청마다의 감사 줄과 그 보존·읽기 — `audit-recording`, `audit-log`, `audit-chain`
  - 도우미 제안의 승인과 되돌리기 제안 — `ai-proposals`, 진단이 이력의 바뀜을 쓰는 것 — `diagnose`
  - 설정 쓰기의 공통 규칙 — `cluster-settings`, 인증서의 발급과 키의 보관 — `acme-certificates`, `apply` Task의 줄과 상태 — `tasks`
  - 비밀을 담은 클러스터 상태의 백업 — `state-backup`, 이벤트 구독(이력은 구독할 종류가 아니다) — `watch-stream`
  - 되돌리기가 VM을 만들고 고칠 때 걸리는 규칙 — `vm-nics`를 비롯한 각 리소스의 스펙
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(`Q-2061`). `crates/orbivisor-api/src/tasks/share.rs::delete`는 관리 CephFS의 스냅샷과 하위 볼륨을 지운다. `crates/orbivisor-types/src/manifest.rs::holds_data`는 공유 폴더도 데이터 보호 대상으로 분류하지만 `crates/orbivisor-api/src/history.rs::data_block`과 `crates/orbivisor-api/src/history.rs::restore_doc`에는 지운 공유 폴더를 위한 차단이나 데이터 유실 경고가 없다. 풀과 상위 폴더가 남아 설정을 다시 만들 수 있어도 삭제된 파일은 돌아오지 않는다.
  - 결함 의심(`Q-1637`): 읽을 수 없던 때의 값이 바뀐 칸에 보인다. 타임라인과 리소스 이력은 바뀐 칸을 만들 때 앞 줄을 읽을 수 있는지 보지 않아, 읽을 수 없는 폴더에 있던 때의 짧은 옛 값(3개까지)과
    바뀐 경로가 옮긴 줄에 보일 수 있다. 줄 상세는 같은 앞 줄을 없는 것으로 다루므로 뜻이 어긋난다. `crates/orbivisor-api/src/history.rs::timeline` `crates/orbivisor-api/src/history.rs::changed`
  - 결함 의심(`Q-1697`): 비밀을 넣기 전의 줄로 되돌리면 보낼 곳이 달라도 막히지 않는다. 되돌릴 줄에 비밀 표시가 없고, 지금은 비밀을 저장하고 있으며(그 뒤 처음 넣었거나 지웠다가 다시 넣었다), 그 비밀을 보내는
    대상이 그 줄과 지금이 다르면 그 단계는 `secret_target_changed`가 아니라 `update`이고 지금 저장한 비밀이 그 줄의 대상과 함께 처리기로 간다. 경고도 없다. OIDC 영역, 그 줄에 `user`가 있던 SMTP 알림 대상, 종류가 같은
    BMC, 그리고 그 줄의 형식이 token을 쓰고 헤더가 없던 webhook 가운데 `ca_pem`만 다르거나 그 줄의 URL에 경로와 질의가 없던 것이 해당한다(그런 URL은 이력에 줄이지 않고 남는다). URL에 경로나 질의가 있던 webhook은
    호스트가 다르면 `secret_missing`으로 막히고, LDAP 영역은 `bind_dn`과 `bind_password`의 짝 검증이 거절한다. 그 리소스를 바꿀 권한은 있어야 한다. 비밀 표시가 있는 줄은 같은 까닭으로 막으므로
    뜻이 어긋난다. `declarative-compare`의 `Q-1681`과 뿌리가 같다. `crates/orbivisor-api/src/declarative/plan.rs::whole_spec` `crates/orbivisor-api/src/declarative/kinds/secret.rs::restore_kept_if`
    `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::unresolved`
  - 결함 의심: 지운 폴더에 있던 줄은 폴더 조건으로 찾지 못한다. 지금 있는 폴더의 경로만 읽기 때문이다. `crates/orbivisor-api/src/history.rs::FolderPaths`
  - 결함 의심: 이력이 비밀의 표시를 값처럼 견준다. 비밀을 넣거나 바꾼 다음 줄에서 다른 칸만 바꿔도 표시가 `same`으로 달라져 그 비밀이 `changed`와 `compare=prev`에 나오고 웹은 비밀이
    바뀌었다고 보인다. 거꾸로 비밀만 연달아 두 번 바꾸면 표시가 같아 둘째 줄의 바뀐 칸이 비어 있다. `crates/orbivisor-api/src/history.rs::changed` `web/src/history/describe.ts::changeSummary`
  - 결함 의심: 지운 폴더를 살리면 그때의 이름이 아니라 옛 id가 이름이 된다. 폴더의 저장 이름이 id인데 되돌리기가 그것을 쓴다. 시점 되돌리기로 폴더와 그 안의 VM을 함께 살리면 VM이 원래
    경로를 찾지 못해 `missing_reference`로 막힌다. 설계는 함께 살릴 폴더를 경로 풀기에 미리 넣는다고 했다. `crates/orbivisor-api/src/history.rs::restore_doc` `crates/orbivisor-api/src/folders.rs::create_folder`
  - 결함 의심: 살아 있는 폴더를 되돌리면 이름을 바꾼 적이 없어도 늘 경고 `name_not_restored`가 붙고, 그 뒤 다른 부모로 옮긴 폴더는 바꾸기나 막힘이 아니라 새 폴더 만들기로 계획된다.
    `crates/orbivisor-api/src/history.rs::restore_doc` `crates/orbivisor-api/src/declarative/kinds/mod.rs::key_of_doc`
  - 결함 의심: 비밀이 꼭 있어야 하는 지운 리소스(`remote`의 토큰, `acme-dns`의 공급자 토큰)가 계획 전체를 400 `manifest_invalid`로 만든다. 시점 되돌리기면 범위의 다른 리소스도 되돌리지
    못한다. 갈래가 바뀐 비밀은 같은 까닭으로 그 단계만 막게 고쳐져 있다. `crates/orbivisor-api/src/history.rs::fill_secrets` `crates/orbivisor-api/src/declarative/plan.rs::invalid_doc`
  - 결함 의심: 트리와 뿌리를 함께 준 폴더 조건(`network:/`)이 트리를 보지 않아 폴더가 없는 다른 종류의 줄도 준다. 시점 되돌리기의 `scope.folder`도 같은 함수를 써 범위가 뜻보다 넓어진다.
    `crates/orbivisor-api/src/history.rs::within`
  - 결함 의심: 옮긴 뒤 지운 리소스의 읽기 판단이 길마다 다르다. 그 리소스를 직접 물으면 가장 새 줄의 폴더로, 전체 타임라인과 줄 상세는 줄마다의 폴더로 본다. 안내서와 설계 §13은 마지막 폴더라고
    한다. `crates/orbivisor-api/src/history.rs::resource_readable` `crates/orbivisor-api/src/history.rs::can_read`
  - 결함 의심: 이력이 VM의 cloud-init `vendor_data`를 가리지 않는다. VM 읽기와 구독은 `vm.config`가 없는 사람에게 같은 칸을 가리고 안내서도 그렇게 말하지만, 이력의 줄 상세와 바뀐 칸은
    읽기 권한만으로 보인다(내보내기의 같은 의심은 `manifest-export`에 있다). `crates/orbivisor-types/src/history.rs::history_mask` `crates/orbivisor-api/src/vms.rs::mask_data`
  - 결함 의심: `delete_created`가 Terraform이 관리하는 리소스도 `force_conflicts` 없이 지우기 단계로 둔다. 바꾸기는 `managed_elsewhere`로 막는다. `crates/orbivisor-api/src/declarative/plan.rs::delete_step`
  - 의문(`Q-1647`). 웹의 거르기 29종과 되돌리기 26종은 서버의 42종과 33종보다 적다. `node-hardware`·`node-power`·`gpu-pool`·`node-group`·`network-zone`·`shared-folder`·`s3-bucket`은 서버가 되돌릴 수 있지만 웹에는 단추가 없고,
    여기에 `node-fence`·`pdu`·`key-provider`·`ai-assistant`·`recovery-plan`·`port-mirror`까지 열세 종류는 종류 거르기에 없다. `web/src/history/api.ts::restorable`
  - 의문: 지운 VM을 살릴 때 디스크 볼륨이 남았는지를 이름으로만 본다. 같은 이름으로 새로 만든 볼륨이 있으면 막지 않는다. `crates/orbivisor-api/src/history.rs::data_block`
  - 의문: 줄의 시각은 리더가 찍으므로 시계가 어긋난 노드로 리더가 바뀌면 뒤로 갈 수 있다. 전체 타임라인의 `since`는 앞선 시각의 줄을 처음 만나면 멈추므로 기간 안의 더 오래된 줄을 놓칠 수
    있다(`kind`와 `key`를 함께 주면 멈추지 않는다). `crates/orbivisor-api/src/history.rs::timeline`
  - 의문: 지운 것을 살릴 때 이름을 쓰는 객체가 요청한 사용자에게 보이지 않는 것이어도 `name_taken`으로 답한다. 만들기도 이름이 겹치면 거절하므로 의도일 수 있다. `crates/orbivisor-api/src/history.rs::restore_one`
  - 의문: 살아 있는 리소스를 되돌리면서 준 `name`은 말없이 무시된다. `crates/orbivisor-api/src/history.rs::restore_one`
  - 의문: CLI와 웹의 되돌리기에는 메모리 위험을 확인했다고 줄 칸이 없어, 메모리 오버커밋을 다시 올리는 줄은 API로만 되돌릴 수 있다. `crates/orbivisorctl/src/history.rs::restore_request` `web/src/history/RestoreDialog.tsx::RestoreDialog`
  - 대장에 있는 것: `Q-468`(`node-power`의 명령 글이 가려지지 않는다. `node-fence`의 전원 명령 글도 같다), `Q-806`(옛 종류 경로로 거르면 빈 답), `Q-286`·`Q-842`(매니페스트가 바꿀 수 없는 설정
    절은 되돌리기도 막는다)
- **증분 근거** — 시험은 인증서 마스킹을 확인한다. 라우터·EVPN과 목록 복원 분기는 코드로 확인했다.
