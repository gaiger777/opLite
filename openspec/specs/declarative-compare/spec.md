# declarative-compare

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 automation · 계보 계획 73, 82, 88, 177, 178, 181, 184, 185, 188, 192, 193, 194, 195, 200 · 안내서 `docs/guide/declarative.md#화면에서-적용하기` `docs/guide/declarative.md#매니페스트` `docs/guide/declarative.md#적용비교계획내보내기`

## Purpose

선언 비교는 매니페스트 문서와 클러스터의 지금 값을 견주어 무엇이 달라질지를 계획의 단계와 칸으로 보인다. 사람이 웹에서 고친 칸과 서버가 채운 칸은
건드리지 않고, 비밀은 값을 보이지 않은 채 같은지 다른지만 가린다. 매니페스트를 Git에 두는 운영자와 CI가 CLI `diff`·`plan`과 웹의 YAML 적용으로 쓴다. CLI와 웹은 파일을
읽어 크기 문자열과 비밀을 푼 뒤 서버에 JSON 문서를 보낸다.

## Requirements

### Requirement: 계획은 선언한 칸만 지금 값과 견준다

API는 있는 리소스의 문서를 받으면 지금 값에 선언을 얹어(객체는 칸마다, 목록과 값은 통째로) 견주고, 선언하지 않은 칸은 지금 값 그대로 두어야 한다(SHALL).

#### Scenario: 접근 키를 발급한 뒤 버킷을 다시 비교한다

- **GIVEN** `S3Bucket` 문서가 `lock_days`를 7로 지정했고 생성 후 별도로 접근 키를 발급했다
- **WHEN** 같은 문서로 미리 본다
- **THEN** 현재 값과 선언 값 양쪽에서 접근 키를 빼고 잠금 일수가 있으면 버전 관리를 켠 값으로 비교한다. 결과는 `unchanged`다
- **AND** `spec.keys`를 명시하면 빈 목록이라도 어댑터가 거절한다. 키는 별도로 관리한다

#### Scenario: 이전에 내보낸 공유 폴더의 선언을 비교한다

- **WHEN** 같은 공유 폴더에 대해 `metadata.folder`가 `/team`인 문서와 그 경로 대신 `spec.folder`에 같은 폴더 id를 둔 문서를 각각 계획한다
- **THEN** 다른 설정이 같으면 두 계획 모두 `unchanged`다. 경로를 폴더 id로 풀 수 있으면 그 값으로 `spec.folder`를 채운다

#### Scenario: 스토리지 균형 절을 선언한 설정

- **WHEN** 변경할 설정 칸으로 `storage_balance`가 선택된다
- **THEN** 설정 요청 본문은 그 절의 `mode`, `threshold`, `days`, `groups`를 모두 포함한다. 절이 선택되지 않았으면 보내지 않는다

#### Scenario: 칸 하나만 다르다

- **GIVEN** VM `web01`의 `memory_mib`가 256이다
- **WHEN** `memory_mib`만 512로 바꾼 같은 문서로 `POST /apply?dry_run=true`를 부른다
- **THEN** 200이고 그 단계는 `action`이 `update`, `diff`는 `[{"path": "memory_mib", "op": "replace", "old": 256, "new": 512}]`이다

#### Scenario: 밖에서 더한 것을 선언하지 않았다

- **GIVEN** 보안 그룹 `web-sg`에 누가 레이블 `team`을 더했고 문서에는 그 레이블이 없다
- **WHEN** 같은 문서로 다시 계획한다
- **THEN** 그 단계는 `unchanged`이고 레이블은 남는다

#### Scenario: 목록은 통째로 견준다

- **GIVEN** 지금 값의 `nics`가 원소 하나이고 문서의 `nics`는 다른 네트워크의 원소 하나다
- **WHEN** 둘을 견준다
- **THEN** 바뀐 칸의 `path`는 원소의 자리가 아니라 `nics`이고, 목록 전체가 선언한 목록으로 바뀐다

### Requirement: 역할별 메뉴는 저장할 형태로 비교한다

API는 `Settings` 문서의 `hidden_menus`를 현재 설정에 얹고 이전 선언에서 빠진 칸을 처리한 뒤, 역할별 목록을 정렬하고 중복과 빈 목록을 제거한 값으로 변경 여부를 판단해야 한다(SHALL).

#### Scenario: 차례와 중복만 바뀌었다

- **GIVEN** `cluster`의 `viewer` 목록이 `[network, storage]`이고 다른 변경은 없다
- **WHEN** `hidden_menus: {viewer: [storage, network, storage]}`를 미리 본다
- **THEN** `unchanged`다. 역할별 한도인 64개도 중복을 제거한 뒤 센다

#### Scenario: 묶음 없이 일부 역할만 선언한다

- **GIVEN** `operator`와 `viewer`에 각각 숨긴 메뉴가 있다
- **WHEN** `hidden_menus: {viewer: []}`만 선언한다
- **THEN** `viewer` 목록만 사라지고 `operator`는 그대로다. `hidden_menus: {}`만 얹으면 기존 두 목록이 모두 남는다
- **AND** `hidden_menus: null`을 선언하면 두 목록이 모두 없어지고 `hidden_menus` 자체가 없는 설정과 같아진다

#### Scenario: 같은 묶음의 이전 선언에서 역할을 뺀다

- **GIVEN** 묶음이 `hidden_menus.viewer`만 선언했고 그 밖의 숨긴 메뉴는 없다
- **WHEN** 같은 설정을 다시 선언하면서 그 역할을 뺀다
- **THEN** 앞서 선언한 목록이 사라지고 빈 메뉴 객체가 남아도 비교할 때 `hidden_menus`가 없는 것으로 본다

### Requirement: null로 적은 칸은 기본값으로 돌린다

API는 문서가 비밀이 아닌 칸을 `null`로 적으면, VM·부하 분산기·설정에서 서버가 정하는 칸이 아닌 한 지금 값에서 그 칸을 지워
견주고, 값이 없는 칸과 `null`인 칸은 같은 것으로 보아야 한다(SHALL).

#### Scenario: 값이 있는 칸을 null로 적었다

- **GIVEN** 보안 그룹의 `description`에 글이 있다
- **WHEN** `description: null`인 문서로 계획한다
- **THEN** `diff`에 `path`가 `description`, `op`가 `remove`인 줄이 있다

#### Scenario: 없는 칸을 null로 적었다

- **WHEN** 지금 값에 없는 칸을 `null`로 적었다
- **THEN** 그 칸은 바뀐 것으로 세지 않는다

#### Scenario: 서버가 정하는 칸을 null로 적었다

- **WHEN** VM의 `node`나 NIC의 `mac`·`ips`, 부하 분산기의 `vip`, 설정의 `voters`·`metering`을 `null`로 적은 문서로 계획한다
- **THEN** 적지 않은 것과 같게 지금 값으로 채워 차이로 세지 않는다

### Requirement: 적용 묶음의 앞 선언에서 뺀 칸은 기본값으로 돌아간다

API는 `apply_set`을 준 요청에서 그 묶음이 기억하는 앞 선언에 있던 끝 칸이 이번 문서에 없으면, 서버가 정하는 칸이나 비밀 칸이 아닌 한 지금 값에서 그 칸을 지운 것과
견주어야 한다(SHALL).

#### Scenario: 설명을 뺐다

- **GIVEN** 묶음 `net`으로 `description: web tier`와 `rules: []`를 적용한 보안 그룹이 있다
- **WHEN** 같은 묶음으로 `rules: []`만 적어 계획한다
- **THEN** 그 단계는 `update`이고 `diff[0]`은 `path`가 `description`, `op`가 `remove`다
- **AND** 적용하면 설명이 없어지고, 묶음 밖에서 더한 레이블 `team`은 남는다

#### Scenario: 묶음 없이 적용한다

- **WHEN** `apply_set` 없이 설명을 뺀 문서로 계획한다
- **THEN** 앞 선언을 알지 못하므로 설명은 지금 값 그대로이고 단계는 `unchanged`다

#### Scenario: 서버가 정하는 칸을 뺐다

- **GIVEN** 묶음의 앞 선언에 VM의 `node`나 유동 IP의 `address`, 부하 분산기의 `vip`, 설정의 `voters`가 있었다
- **WHEN** 같은 묶음으로 그 칸만 뺀 문서를 계획한다
- **THEN** 지금 값이 남고 차이로 세지 않는다

### Requirement: 갈래가 바뀐 객체는 통째로 바꾼다

API는 선언한 객체 칸과 지금 값의 `kind`나 `type`이 다르거나, 백업 작업의 `vms`나 `pool`·`store` 가운데 하나를 선언했으면 칸마다 얹지
않고 선언한 것으로 통째로 바꾸어야 한다(SHALL).

#### Scenario: DNS 공급자의 종류를 바꿨다

- **GIVEN** 지금 값의 `provider`가 `kind: cloudflare`이고 `api_token`이 있다
- **WHEN** `provider`를 `kind: hook`과 `path`로 선언한다
- **THEN** 견줄 값의 `provider`에는 `kind`와 `path`만 있고 옛 `api_token`은 남지 않는다

#### Scenario: 갈래를 적지 않았다

- **GIVEN** 지금 값이 `{"kind": "per_node", "nodes": ["a"]}`다
- **WHEN** `{"nodes": ["b"]}`만 선언한다
- **THEN** 같은 갈래로 보고 `kind`는 남긴 채 `nodes`만 바꾼다

#### Scenario: 백업 작업의 대상과 둘 곳

- **GIVEN** 백업 작업의 지금 값이 `vms: {"names": ["a"]}`와 `pool: bk`다
- **WHEN** 묶음 없이 `vms: {"all": true}`와 `store: s3`을 선언한다
- **THEN** 견줄 값의 `vms`는 `{"all": true}`뿐이고 `store`는 `s3`이며 `pool`은 없다

### Requirement: 서버가 채운 칸은 선언하지 않으면 차이가 아니다

API는 서버가 정하는 칸을 문서가 선언하지 않았으면 지금 값으로 채워 견주어야 한다(SHALL).

#### Scenario: 같은 계획에서 만드는 CephFS 풀

- **GIVEN** 아직 조회되지 않는 풀의 `StoragePool` 선언에 `backend.kind`가 `cephfs`다
- **WHEN** 그 풀을 지정한 볼륨에 `format`을 생략하고 생성 기본값을 채운다
- **THEN** `qcow2`를 넣는다. 형식을 명시하면 이 단계에서 바꾸지 않는다

#### Scenario: 만든 문서를 다시 계획한다

- **GIVEN** `mac` 없이 선언한 VM과 `format` 없이 선언한 볼륨을 적용해 서버가 MAC과 형식을 채웠다
- **WHEN** 같은 문서로 다시 계획한다
- **THEN** `summary.unchanged`가 문서 수와 같고 `update`는 0이다

#### Scenario: VM의 노드와 전원, 템플릿 표시

- **WHEN** VM 문서가 `spec.node`, `state`, `spec.template`을 적지 않았다
- **THEN** 지금 노드와 전원, 템플릿 표시를 그대로 두고 차이로 세지 않는다

#### Scenario: NIC의 MAC과 주소

- **GIVEN** 문서의 `nics`가 `mac`과 `ips`를 적지 않았다
- **WHEN** 같은 자리의 NIC가 지금과 같은 네트워크를 가리킨다
- **THEN** 지금의 `mac`과 `ips`로 채워 견준다
- **AND** 그 자리의 네트워크가 다르면 채우지 않는다

#### Scenario: 별칭 CPU 모델

- **GIVEN** VM을 별칭 모델(예: `x86-64-v3`)로 만들어 버전 모델로 고정되었다
- **WHEN** 같은 별칭을 적은 문서로 계획하고, 별칭이 지금도 같은 버전 모델로 풀린다
- **THEN** `cpu.model`은 차이가 아니다

#### Scenario: 다른 종류의 서버 칸

- **WHEN** 볼륨의 `base`, 유동 IP의 `address`, 부하 분산기의 `vip`, 설정의 `voters`·`metering`을 적지 않은 문서로 계획한다
- **THEN** 모두 지금 값으로 채워 차이로 세지 않는다
- **AND** 부하 분산기 `proxy`를 생략하면 기존 값을 유지하고 `null`이면 해제한다
- **AND** 부하 분산기의 `external.ip`는 문서의 외부 네트워크가 지금과 같을 때만 지금 값으로 채운다

### Requirement: 바뀌는 칸은 경로와 앞뒤 값으로 보인다

API는 `update`와 `create` 단계의 `diff`에 바뀌는 칸마다 점으로 이은 `path`, `op`(`add`·`remove`·`replace`), 있는 쪽의 `old`와 `new`를 칸 이름 차례로 담아야
한다(SHALL).

#### Scenario: 안쪽 칸과 더한 칸

- **GIVEN** 지금 값이 `cpu.cores` 2이고 문서가 `cpu.cores` 4와 새 칸 `disk`를 선언한다
- **WHEN** 둘을 견준다
- **THEN** `cpu.cores`는 `replace`(`old` 2, `new` 4)이고 `disk`는 `add`이며 `old`가 없다

#### Scenario: 레이블만 다르다

- **GIVEN** 문서의 spec은 지금 값과 같고 `metadata.labels`에 새 레이블이 있다
- **WHEN** 계획한다
- **THEN** 그 단계는 `update`로 세지만 `diff`는 답에 없다

#### Scenario: 만드는 단계의 칸

- **WHEN** 아직 없는 VM의 문서를 계획한다
- **THEN** `diff`는 기본값까지 채운 spec의 맨 위 칸마다 한 줄이고 `op`는 모두 `add`이며 `old`가 없다

#### Scenario: 저장하는 꼴의 경로와 값

- **GIVEN** 어느 노드에 배치된 꺼진 VM이 있다
- **WHEN** `state: running`과 다른 노드의 이름을 `spec.node`에 적은 문서로 계획한다
- **THEN** 전원의 `path`는 `state`가 아니라 `power`이고 `old`는 `stopped`, `new`는 `running`이다
- **AND** `node`의 `old`와 `new`는 노드의 이름이 아니라 id다

### Requirement: 레이블은 얹되 Terraform은 통째로 맡는다

API는 선언한 레이블을 현재 값에 얹고 `manager`가 `terraform`이면 선언에서 빠진 일반 레이블을 떼되, 관리 방식과 관계없이 `orbivisor.io/ft-vm`은
서버에 있던 값만 남겨야 한다(SHALL).

#### Scenario: Terraform의 적용

- **GIVEN** 객체의 레이블이 `tier: db`, `added-in-web: x`, `orbivisor.io/other: keep`이다
- **WHEN** `"manager": "terraform"`으로 레이블 `tier: web`만 선언한다
- **THEN** 원하는 레이블은 `tier: web`, `orbivisor.io/other: keep`, `orbivisor.io/managed-by: terraform`이다

#### Scenario: 묶음도 관리자도 없는 적용

- **WHEN** 같은 객체를 `manager`와 `apply_set` 없이 적용한다
- **THEN** `added-in-web`은 그대로 남는다

#### Scenario: 묶음에서 뺀 레이블

- **GIVEN** 묶음의 앞 선언에 있던 레이블을 이번 문서에서 뺐다
- **WHEN** 같은 묶음으로 계획한다
- **THEN** 그 레이블은 원하는 레이블에서 빠진다

#### Scenario: 보조 볼륨을 표시하는 레이블

- **GIVEN** 한 객체에는 `orbivisor.io/ft-vm`이 없고 다른 객체에는 원래 VM의 id가 적혀 있다
- **WHEN** 각 객체의 선언에 `orbivisor.io/ft-vm`을 다른 VM의 id로 지정해 레이블을 계산한다
- **THEN** 첫 객체에는 이 키가 생기지 않고 두 번째 객체에는 원래 id가 남는다
- **AND** 묶음으로 관리하거나 Terraform이 레이블을 교체해도, 선언에서 이 키를 빼도 결과는 같다

### Requirement: 다른 관리자의 객체를 바꾸는 단계는 막는다

API는 바꿀 칸이나 레이블이 있는 단계의 객체를 다른 관리자(레이블 `orbivisor.io/managed-by`가 `terraform`이거나 다른 적용 묶음의 레이블 `orbivisor.io/apply-set`)가
맡고 있으면 그 단계를 `managed_elsewhere`로 막아야 한다(SHALL).

#### Scenario: Terraform의 객체

- **GIVEN** 객체에 `orbivisor.io/managed-by: terraform`이 있다
- **WHEN** 적용 묶음으로나 묶음 없이 그 객체를 바꾸는 문서로 계획한다
- **THEN** 그 단계는 `blocked`이고 문제의 코드는 `managed_elsewhere`이며 문구가 `Terraform`을 든다

#### Scenario: 다른 묶음의 객체

- **GIVEN** 객체가 묶음 `web`의 것이다
- **WHEN** 묶음 `db`나 `"manager": "terraform"`으로 그 객체를 바꾼다
- **THEN** `managed_elsewhere`로 막힌다
- **AND** spec이 지금 값과 같아도 자기 관리 레이블을 달아야 하는 단계라 막힌다

#### Scenario: 묶음 없는 적용이 묶음의 객체를 바꾼다

- **WHEN** `apply_set`과 `manager` 없이 묶음 `web`의 객체를 바꾼다
- **THEN** 충돌이 아니고 묶음 레이블은 그대로 남는다

#### Scenario: 맡은 관리자가 그대로 다시 적용한다

- **WHEN** Terraform이 맡은 객체를 `"manager": "terraform"`과 같은 문서로 계획한다
- **THEN** 그 단계는 막히지 않고 `unchanged`다

### Requirement: force_conflicts는 막지 않고 관리를 넘겨받는다

API는 `"force_conflicts": true`인 요청에서 `managed_elsewhere`로 막지 않고, 적용 묶음이나 Terraform이 바꾸는 객체에서 앞 관리자의 레이블을 떼고 자기 레이블을 달아야
한다(SHALL).

#### Scenario: 묶음이 Terraform의 객체를 넘겨받는다

- **WHEN** 묶음 `web`이 `force_conflicts`로 Terraform의 객체를 바꾼다
- **THEN** `orbivisor.io/apply-set`은 `web`이 되고 `orbivisor.io/managed-by`는 없어진다

#### Scenario: Terraform이 묶음의 객체를 넘겨받는다

- **WHEN** `"manager": "terraform"`과 `force_conflicts`로 묶음 `web`의 객체를 바꾼다
- **THEN** `orbivisor.io/managed-by`는 `terraform`이 되고 `orbivisor.io/apply-set`은 없어진다

### Requirement: secretRef는 저장한 비밀을 그대로 둔다

API는 비밀 칸에 `{"secretRef": …}`가 오면 그 객체에 저장한 비밀을 그대로 두고 차이로 세지 않아야 한다(SHALL).

#### Scenario: 내보낸 문서를 다시 적용한다

- **GIVEN** 영역 `corp`에 `backend.bind_password`가 저장되어 있다
- **WHEN** 그 칸이 `{"secretRef": "Realm/corp/backend.bind_password"}`인 문서를 적용한다
- **THEN** 계획은 `unchanged`이고 저장한 비밀번호는 그대로다

#### Scenario: 참조의 글은 읽지 않는다

- **WHEN** `secretRef`의 글이 비었거나 다른 객체를 가리킨다
- **THEN** 가리킨 객체를 찾지 않고 문서의 객체에 저장한 비밀을 그대로 둔다

### Requirement: 저장한 비밀이 없는 참조는 막는다

API는 새로 만드는 리소스나 VM이 아닌 있는 리소스의 비밀 칸에 적은 `secretRef`를 채울 저장한 값이 없으면 그 단계를 막고 다시 줄 칸을
`path`로 알려야 한다(SHALL).

#### Scenario: 새로 만드는 영역

- **WHEN** 아직 없는 영역 `corp2`의 문서가 `backend.bind_password`를 `secretRef`로 적었다
- **THEN** 그 단계는 `blocked`이고 문제의 코드는 `secret_missing`, `path`는 `backend.bind_password`다

#### Scenario: 새로 만드는 VM

- **WHEN** 아직 없는 VM `db02`의 문서가 `cloud_init.password`를 `secretRef`로 적었다
- **THEN** 문제의 코드는 `secret_unresolved`다(`cloud_init.user_data`도 같다)

### Requirement: 보낼 곳이 바뀐 비밀 참조는 채우지 않고 막는다

API는 문서가 비밀을 `secretRef`로 적었고 그 비밀을 보내는 대상(주소·사용자·CA 등)이 지금 값과 다르면, 그 참조를 저장한 비밀로 채우지 않고 그 단계를 `secret_target_changed`로
막아야 한다(SHALL).

#### Scenario: 공유 풀의 NVMe 인증 키를 참조한다

- **GIVEN** 양방향 인증을 쓰는 풀에서 내보낸 매니페스트의 키 참조를 유지한다
- **WHEN** 포털만 바꾸거나 NQN만 바꿔 적용을 미리 본다
- **THEN** 두 경우 모두 키 두 개에 각각 `secret_target_changed`가 나오고 NQN 변경에는 `immutable`도 함께 나온다
- **AND** 원본을 그대로 미리 보면 `unchanged`가 1이다

#### Scenario: 영역의 서버를 바꿨다

- **GIVEN** 영역 `corp`의 내보낸 문서가 있다
- **WHEN** `backend.url`만 다른 서버로 바꾸고 `bind_password`는 `secretRef`로 둔 채 계획한다
- **THEN** 그 단계는 `blocked`이고 문제의 코드는 `secret_target_changed`다

#### Scenario: 종류마다의 대상

- **WHEN** 비밀을 `secretRef`로 적은 문서에서 아래 칸 가운데 하나라도 지금 값과 다르다
- **THEN** 영역은 `backend`의 `kind`·`url`·`bind_dn`·`issuer`·`client_id`·`ca_pem`, 알림 대상은 `target`의 `kind`·`host`·`port`·`user`·`tls`·`url`·`ca_pem`, 원격은 `url`·`ca_fingerprint`를
  대상으로 본다
- **AND** 백업 저장소의 S3 비밀 키는 `endpoint`·`ca_pem`·`access_key_id`·`insecure_http`, ACME DNS는 `server`·`key_name`·`url`을 대상으로 보고, 백업 저장소의
  `encryption.key`와 ACME 계정의 `eab.hmac_key`는 대상이 없어 언제나 채운다

#### Scenario: 글의 끝만 다르다

- **GIVEN** 영역의 저장한 `ca_pem`은 끝 줄바꿈이 없다
- **WHEN** 비밀을 `secretRef`로 두고 앞뒤 공백, CRLF, 끝 줄바꿈만 다른 `url`과 `ca_pem`을 적어 대상을 견준다
- **THEN** 같은 대상이라 저장한 비밀을 채우고, 빈 글은 칸이 없는 것과 같다

#### Scenario: DNS 공급자의 종류가 다르다

- **GIVEN** ACME DNS의 지금 `provider.kind`가 `rfc2136`이다
- **WHEN** `provider`를 `kind: power_dns`로 바꾸고 `api_key`를 `secretRef`로 적는다
- **THEN** 옛 갈래의 비밀을 옮기지 않고 `secret_target_changed`가 아니라 `secret_missing`으로 막힌다

### Requirement: webhook의 줄인 URL과 빈 헤더 값은 저장한 값을 뜻한다

API는 알림 대상의 문서가 webhook URL을 내보낸 줄인 꼴로 적거나 헤더 값을 빈 글로 적으면 저장한 값으로 채우고, 채울 값이 없으면 `secret_missing`으로 막아야 한다(SHALL).

#### Scenario: 내보낸 webhook을 다시 계획한다

- **GIVEN** 저장한 URL에 경로가 있고 헤더 `X-Key`에 값이 있다
- **WHEN** URL이 `https://hooks.example/…`이고 `X-Key`가 빈 글, `token`이 `secretRef`인 문서를 견준다
- **THEN** 셋 모두 저장한 값으로 채워져 차이가 없다

#### Scenario: 새 알림 대상에 줄인 URL을 적었다

- **WHEN** 아직 없는 알림 대상을 같은 문서로 계획한다
- **THEN** `target.token`, `target.url`, `target.headers.X-Key`가 저마다 `secret_missing`이다

#### Scenario: URL을 바꾸고 헤더 값을 비웠다

- **WHEN** URL을 다른 서버로 바꾸고 `token`은 `secretRef`, `X-Key`는 빈 글로 둔다
- **THEN** 토큰은 `secret_target_changed`, 헤더는 `secret_missing`이고 저장한 값은 새 URL의 문서에 들어가지 않는다

### Requirement: 평문 비밀은 저장한 값과 같은지만 견준다

API는 비밀 칸에 평문이 오면 저장한 비밀과 견주어 같으면 차이로 세지 않고, 해시로 저장한 VM의 cloud-init 비밀번호는 평문이 그 해시와 맞는지로 견주어야 한다(SHALL).

#### Scenario: 같은 비밀번호를 다시 적용한다

- **GIVEN** VM `db01`의 비밀번호가 SHA-512 crypt 해시로 저장되어 있다
- **WHEN** 만들 때와 같은 평문을 적은 문서로 계획한다
- **THEN** 그 단계는 `unchanged`다

#### Scenario: 다른 비밀번호

- **WHEN** 다른 평문을 적은 문서로 계획한다
- **THEN** 그 단계는 `update`이고 `diff`의 `path`는 `cloud_init.password`다

### Requirement: 계획은 비밀 칸의 값을 보이지 않는다

API는 계획의 `diff`에서 비밀 칸이 바뀌면 앞뒤 값을 `(changed)`로, 비밀 칸을 품은 객체를 통째로 보일 때는 그 안의 비밀을 `(secret)`로 바꾸어야 한다(SHALL).

#### Scenario: 비밀번호만 바꿨다

- **WHEN** 있는 VM의 `cloud_init.password`를 다른 평문으로 적어 계획한다
- **THEN** `diff`는 `[{"path": "cloud_init.password", "op": "replace", "old": "(changed)", "new": "(changed)"}]`이다

#### Scenario: 비밀을 가진 리소스를 만든다

- **WHEN** 비밀번호를 적은 새 VM을 계획한다
- **THEN** `diff`의 `cloud_init` 값 안에서 `password`는 `(secret)`이고 답에 평문이 없다

#### Scenario: 비밀 칸인 것

- **WHEN** VM의 `cloud_init.password`·`cloud_init.user_data`, 원격의 `token`, 영역의 `backend.bind_password`·`backend.client_secret`, 알림 대상의 `target.password`·`target.token`,
  백업 저장소의 `encryption.key`·`backend.s3.secret_access_key`가 계획에 든다
- **THEN** 모두 가린다(스토리지 풀의 CHAP 비밀과 NVMe의 양쪽 인증 키, `bmc.password`, `eab.hmac_key`, ACME DNS 공급자의 비밀, 올린 TLS 인증서의 개인 키와 BGP 이웃 암호도 같다)

### Requirement: 웹훅의 주소와 헤더는 조회 화면에 보이는 값으로 계획에 표시한다

API는 웹훅 생성·변경을 저장할 값으로 비교한 뒤 `diff`의 앞뒤 값에 조회용 주소와 빈 헤더 값을 사용하고, 가려서 같아진 두 값은 변경 사실을 표시해야 한다(SHALL).

#### Scenario: 새 알림 대상의 설정 전체가 보인다

- **WHEN** 경로가 있는 웹훅 주소와 헤더, 토큰이 있는 `NotificationTarget`을 새로 만드는 계획을 세운다
- **THEN** `target` 안의 주소는 `https://hooks.example/…`처럼 줄이고 헤더 이름은 남긴 채 각 값을 빈 문자열로 바꾼다. 토큰은 `(secret)`로 보인다

#### Scenario: 호스트가 같고 경로나 헤더 값만 달라졌다

- **WHEN** 같은 호스트의 경로나 기존 헤더 값을 바꾸어 미리 본다
- **THEN** 단계는 `update`다. 가린 뒤 `old`와 `new`가 같으면 `new`에 `(changed)`를 표시한다
- **AND** 점을 포함하는 헤더 이름처럼 가린 객체에서 경로로 값을 찾을 수 없으면 그쪽 값도 `(changed)`로 대체한다

### Requirement: 켜진 VM의 하드웨어 바꿈은 알리기만 한다

API는 멈추지 않은 VM의 하드웨어를 바꾸는 단계에 `"restart": true`를 달 뿐 그 VM을 껐다 켜지 않아야 한다(SHALL).

#### Scenario: 켜진 VM의 메모리를 늘린다

- **GIVEN** 켜진 VM `web01`의 메모리가 256 MiB다
- **WHEN** 512 MiB로 바꾼 파일로 `orbivisorctl plan`을 부른다
- **THEN** `~ Vm web01`과 `memory_mib: 256 -> 512` 아래에 `note: the VM is running; this hardware change applies by hotplug or at its next restart`가 나온다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM의 메모리를 바꾼다
- **THEN** `restart`는 답에 없다

### Requirement: CLI는 매니페스트 파일을 이름 차례로 읽는다

CLI는 `-f`(`--filename`)로 준 경로를 준 차례로 읽되, 디렉터리에서는 `*.yaml`·`*.yml`·`*.json`만 이름 차례로 읽고 `-R`(`--recursive`)일 때만 아래 디렉터리로 내려가야 한다(SHALL).

#### Scenario: 디렉터리

- **GIVEN** 디렉터리에 `a.json`(문서 하나의 배열), `notes.txt`, `web.yaml`(`---`로 이은 문서 셋)이 있다
- **WHEN** 그 디렉터리를 `-f`로 준다
- **THEN** 문서는 넷이고 `a.json`의 것이 먼저이며 `notes.txt`는 읽지 않는다

#### Scenario: 표준 입력

- **WHEN** `-f -`로 부른다
- **THEN** 표준 입력을 YAML로 읽는다

#### Scenario: 파일을 주지 않았다

- **WHEN** `-f` 없이 `diff`나 `plan`을 부른다
- **THEN** 요청을 보내지 않고 `give manifest files with -f PATH`로 끝난다

### Requirement: CLI는 크기 문자열을 숫자로 바꿔 보낸다

CLI는 이름이 `_bytes`나 `_mib`로 끝나는 칸의 글을 정수와 단위(`K`·`Ki`·`M`·`Mi`·`G`·`Gi`·`T`·`Ti`)로 읽어 숫자로 바꾸고, 읽을 수 없으면 보내지 않아야 한다(SHALL).

#### Scenario: 단위가 있는 크기

- **WHEN** `size_bytes: 40Gi`와 `memory_mib: 2Gi`를 적은 파일을 읽는다
- **THEN** 보내는 값은 42949672960과 2048이다

#### Scenario: 단위가 없는 MiB

- **WHEN** `memory_mib: "512"`를 적었다
- **THEN** 512 MiB로 읽는다

#### Scenario: 받지 않는 크기

- **WHEN** `1.5Gi`나 `3Qi`를 적었거나, `_mib` 칸에 MiB로 나누어떨어지지 않는 `1G`를 적었다
- **THEN** 오류로 끝나고 요청을 보내지 않는다

### Requirement: CLI는 비밀 칸의 secretFrom만 평문으로 푼다

CLI는 비밀 칸과 webhook의 `target.url`·`target.headers.*`에 적은 `{"secretFrom": {"env": …}}`와 `{"secretFrom": {"file": …}}`를 보내기 전에 평문으로 풀고, 다른 칸에 있으면 오류로
끝내야 한다(SHALL).

#### Scenario: 파일에서 읽는다

- **GIVEN** 매니페스트 파일 옆에 끝 줄바꿈이 있는 `pw.txt`가 있다
- **WHEN** VM의 `cloud_init.password`가 `{secretFrom: {file: pw.txt}}`다
- **THEN** 상대 경로를 매니페스트 파일의 디렉터리에서 찾아 끝 줄바꿈을 뺀 글을 보낸다

#### Scenario: 비밀 칸이 아니다

- **WHEN** VM의 `description`이나 `cloud_init.vendor_data`, 레이블, 또는 `kind`가 없는 문서에 `secretFrom`을 적었다
- **THEN** `not a secret field`를 담은 오류로 끝난다

#### Scenario: 환경 변수가 없다

- **WHEN** `secretFrom.env`가 가리키는 변수가 없다
- **THEN** 그 변수의 이름을 든 오류로 끝난다

#### Scenario: 어디서 읽을지 적지 않았다

- **WHEN** 비밀 칸에 `{secretFrom: {}}`을 적었다
- **THEN** 요청을 보내지 않고 `secretFrom needs env or file`로 끝난다

### Requirement: CLI는 지나치게 커지는 매니페스트를 보내지 않는다

CLI는 별칭을 펼치다 파서의 한도를 넘는 YAML과, 파일 하나나 모두 푼 문서의 합이 8 MiB를 넘는 매니페스트를 오류로 끝내야 한다(SHALL).

#### Scenario: 겹겹이 펼치는 별칭

- **WHEN** 원소 열 개인 목록을 별칭으로 열 겹 펼치는 YAML을 읽는다
- **THEN** 읽기가 오류로 끝난다
- **AND** 작은 앵커 하나를 쓰는 문서는 펼쳐 읽는다

#### Scenario: 합이 8 MiB를 넘는다

- **WHEN** 파일마다는 8 MiB 아래지만 푼 문서의 합이 8388608바이트를 넘는다
- **THEN** 요청을 보내지 않고 문서를 나누라는 오류로 끝난다

### Requirement: 웹에서 연 파일은 편집 중인 문서 뒤에 이어 붙인다

웹 화면은 한 번에 고르거나 편집기로 끌어 놓은 파일을 브라우저에서 이름순으로 읽고, 읽기에 성공한 묶음 전체를 문서 구분선 `---`로 이어 기존 글 뒤에 붙여야 한다(SHALL).

#### Scenario: YAML과 JSON 파일을 함께 연다

- **GIVEN** 편집기에 문서 하나가 있고 파일 선택 창은 `.yaml`·`.yml`·`.json`을 제안한다
- **WHEN** 두 객체의 배열이 든 `b.json`과 문서 하나가 든 `a.yaml`을 한 번에 연다
- **THEN** 기존 문서, `a.yaml`, YAML로 바꾼 `b.json`의 두 문서 순으로 편집기에 나타난다. 아직 `POST /apply`는 보내지 않는다

#### Scenario: 한 번에 여는 파일의 총 크기나 읽기에 문제가 있다

- **WHEN** 선택한 파일의 합이 8 MiB를 넘거나 파일 읽기 또는 `.json` 구문 분석이 실패한다
- **THEN** 기존 편집 내용은 유지하고 오류를 표시한다. 글을 고치거나 다음 파일을 성공적으로 열면 그 오류가 사라진다
- **AND** 8 MiB 검사는 그때 연 파일만 합산한다. 직접 쓴 글과 앞서 연 문서를 모두 합친 JSON 요청에는 서버의 별도 한도가 적용된다

### Requirement: 웹은 작성 중인 YAML을 검사하고 변경 확인 직전에 다시 읽는다

웹 화면은 작성 중에 문서 수나 읽기 오류를 보이고, 변경 내용 확인을 누르면 그 순간의 글을 다시 읽어 오류가 있거나 문서가 없으면 계획 요청을 보내지 않아야 한다(SHALL).

#### Scenario: 여러 문서와 참거짓 값

- **WHEN** `---`로 이어 쓴 문서와 최상위 배열을 읽는다
- **THEN** 배열을 한 단계 펼치고 빈 문서와 `null`은 건너뛴다. 값으로 쓴 `yes`·`on`·`y`는 참, `no`·`off`·`n`은 거짓으로 읽으며 대소문자를 가리지 않는다
- **AND** 따옴표로 감싼 글과 `on:` 같은 필드 이름은 글자로 남는다. 별칭과 병합 키를 처리하며 지원하지 않는 사용자 정의 태그는 구문 오류다

#### Scenario: 편집기에서 고칠 곳을 찾는다

- **WHEN** YAML 구문 오류가 발생해 파서가 줄 위치를 알려 준다
- **THEN** 1부터 센 줄 번호와 원인을 보이고 편집기의 해당 줄 번호를 표시한다
- **AND** 객체가 아닌 문서(`notDocument`)와 `metadata.name`이 문자열이 아닌 문서(`noName`)는 1부터 센 문서 번호로 알린다. `apiVersion`이나 종류별 필드의 유효성은 서버에서 확인한다

#### Scenario: 브라우저가 검사하는 크기와 깊이

- **WHEN** `size_bytes: 40Gi`와 `memory_mib: 4Gi`, 단위 없는 `reserve_mib: "512"`를 읽는다
- **THEN** 각각 42949672960, 4096, 512로 변환한다. 소수 크기 문자열, MiB로 나누어떨어지지 않는 단위 포함 `_mib` 값, 변환 결과가 9007199254740991을 넘는 크기 문자열은 `size` 오류다
- **AND** 문서 전체에서 별칭을 펼치며 방문한 값이 500000개를 넘거나 문서 루트를 0으로 센 깊이가 100을 넘으면 `tooLarge` 오류다

### Requirement: 웹은 secretFrom 값을 편집기와 분리해 묻는다

웹 화면은 허용한 `spec` 경로에서 `secretFrom` 값이 객체인 단일 필드 표현을 만나면 별도 비밀번호 칸으로 값을 받고, 편집기의 원문은 유지한 채 입력값이 모두 채워졌을 때만 변환된 문서로 계획을 요청해야 한다(SHALL).

#### Scenario: 환경 변수나 파일 이름이 적힌 문서

- **WHEN** VM의 `cloud_init.password`에 `{secretFrom: {env: DB_PW}}`가 있고 다른 문서는 `file`을 지정한다
- **THEN** 웹은 출처 이름을 안내하고 직접 입력을 기다린다. 입력값은 편집기 YAML이나 계획 질의 열쇠에 덧붙이지 않으며, 작성 단계로 돌아와도 원래 표현이 남는다
- **AND** 입력값을 종류·폴더·이름·필드 경로·출처 글로 구분하므로 앞 문서를 빼도 남은 리소스의 입력값은 유지된다. `secretRef`는 별도 입력 없이 보낸다

#### Scenario: 허용된 비밀 칸과 다른 칸

- **WHEN** `spec.cloud_init.user_data`를 포함한 종류별 비밀 칸이나 웹훅의 `target.url`·`target.headers.X-Key`에 `secretFrom`을 쓴다
- **THEN** 비밀번호 칸이 생긴다. 설명이나 레이블에 같은 표현을 쓰면 `secretPlace` 오류로 종류·이름·경로를 알리고 미리 보기를 막는다

### Requirement: CLI plan은 적용하지 않고 계획을 보인다

CLI `plan`은 `POST /apply?dry_run=true`만 불러 바뀌는 단계를 `+`(만들기)·`~`(바꾸기)·`-`(지우기)·`!`(막힘)로 보이고 그 끝에 단계 수를 한 줄로 적어야 한다(SHALL).

#### Scenario: 섞인 계획

- **GIVEN** 계획에 그대로인 폴더, 메모리를 바꾸는 VM, 만드는 볼륨, 막힌 VM이 하나씩 있다
- **WHEN** 사람이 읽는 꼴로 보인다
- **THEN** 그대로인 폴더는 줄이 없고, 막힌 VM 아래에 `error: <문구> (protected)`가 있다
- **AND** 단계 뒤의 줄은 `Plan: 1 to create, 1 to update, 0 to delete, 1 unchanged, 1 blocked.`이고, 막힌 단계가 없으면 `, <수> blocked`를 적지 않는다

#### Scenario: 칸은 바꾸는 단계에만 보인다

- **WHEN** 만들기·바꾸기·지우기·막힘이 섞인 계획을 사람이 읽는 꼴로 보인다
- **THEN** 바뀌는 칸의 앞뒤 값은 `~` 단계에만 나오고 60자를 넘는 값은 앞 59자와 `…`로 줄인다
- **AND** `+`·`-`·`!` 단계는 종류와 이름, 폴더, 문제만 보인다

#### Scenario: 막힌 단계가 있는 plan

- **WHEN** 막힌 단계가 있는 계획을 `plan`으로 본다
- **THEN** 계획을 보이고 끝 코드 0으로 끝난다

#### Scenario: 묶음 없이 가지치기를 적었다

- **WHEN** `--set` 없이 `--prune`을, 또는 `--prune` 없이 `--prune-data`를 준다
- **THEN** 인자 오류로 끝나고 요청을 보내지 않는다

#### Scenario: JSON으로 본다

- **WHEN** `-o json`을 준다
- **THEN** 서버가 준 계획 JSON을 값을 줄이지 않고 그대로 쓴다

### Requirement: CLI plan --out은 서버 주소와 계획 id만 저장한다

CLI는 `plan --out FILE`이면 문서와 푼 비밀을 담지 않고 `server`와 `plan`만 담은 JSON을 주인만 읽을 수 있게(0600) 써야 한다(SHALL).

#### Scenario: 계획을 저장한다

- **WHEN** `plan -f a.yaml --set web --out plan.json`을 부른다
- **THEN** 파일의 `plan`은 서버가 준 계획 id이고 문서를 담은 칸은 없으며 권한은 0600이다
- **AND** 단계 수의 줄 다음에 `Saved the plan to plan.json (valid 30 minutes on this server).`가 나온다(`-o json`이면 나오지 않는다)

#### Scenario: 이미 있는 파일

- **GIVEN** `plan.json`이 누구나 읽을 수 있게 있다
- **WHEN** 같은 이름으로 저장한다
- **THEN** 내용을 바꾸고 권한도 0600으로 바꾼다

### Requirement: CLI diff의 끝 코드는 같음과 다름과 오류를 가른다

CLI `diff`는 계획만 세워 보인 뒤 바뀔 것이 없으면 0, 만들거나 바꾸거나 지울 것이 있으면 1, 파일이나 요청이 실패했거나 막힌 단계가 있으면 2로 끝나야 한다(SHALL).

#### Scenario: 클러스터와 같다

- **GIVEN** 묶음 `web`으로 적용한 디렉터리가 있다
- **WHEN** 같은 디렉터리로 `orbivisorctl diff -f <디렉터리> --set web`을 부른다
- **THEN** 끝 코드는 0이다

#### Scenario: 다르다

- **WHEN** VM의 메모리를 바꾼 파일로 `diff`를 부른다
- **THEN** 끝 코드는 1이고 오류 문구는 없다

#### Scenario: 읽을 수 없는 파일

- **WHEN** 없는 파일을 `-f`로 준다
- **THEN** 끝 코드는 2다

#### Scenario: 막힌 단계

- **WHEN** 바뀔 단계와 막힌 단계가 함께 있다
- **THEN** 계획을 보인 뒤 `<수> step(s) are blocked`와 함께 끝 코드 2로 끝난다

### Requirement: 비밀 참조를 복원할 때 인증서와 BGP 이웃을 구별한다

선언 비교는 올린 인증서의 개인 키 보존 참조를 기존 값으로 채우고 라우터 BGP와 영역 EVPN의 이웃 암호는 같은 위치의 주소와 AS 번호가 모두 같은 경우에만 보존해야 한다(SHALL).

#### Scenario: 내보낸 문서를 그대로 비교한다

- **WHEN** 인증서와 부하 분산기를 적용하고 내보낸 두 문서를 다시 비교한다
- **THEN** 저장한 키를 유지하여 둘 모두 변경 없음이다
- **AND** 라우터나 EVPN 영역에서 이웃의 주소나 AS 번호가 바뀌면 그 자리에 있던 암호를 그대로 옮기지 않는다. 대상이 달라지면 `secret_target_changed`, 저장된 값이 없으면 `secret_missing`이다

### Requirement: 영역 선언은 서버의 SCIM 상태를 보존하고 SAML 인증서를 정규화한다

서버는 `Realm`의 선언에 SCIM 상태나 메타데이터 XML을 허용하지 않고, 저장된 SCIM 상태를 보존하면서 인증서의 줄바꿈과 바깥 공백을 정리해 비교해야 한다(SHALL).

#### Scenario: 기존 토큰과 YAML 블록

- **GIVEN** 토큰이 있는 영역에서 `scim`을 빼고 같은 인증서를 여러 줄로 선언한다
- **WHEN** `backend.certificates`의 각 문자열에서 CRLF를 LF로 바꾸고 양 끝 공백을 제거해 비교한다
- **THEN** 그 차이만 있으면 `summary.unchanged`가 1이다. 저장된 `scim`을 선언 누락에 따른 삭제로 보지 않는다

#### Scenario: 선언할 수 없는 입력

- **WHEN** `spec.scim` 또는 `spec.backend.metadata_xml`을 문서에 직접 적어 계획을 요청한다
- **THEN** `POST /apply?dry_run=true`는 200이다. 해당 문서는 `blocked`이고 `problems[].code`는 `missing_reference`다. 전자에는 `scim is not declarative`, 후자에는 `backend.metadata_xml is not declarative`를 담는다
- **AND** SAML은 `idp_entity_id`, `sso_url`, `certificates`를 사용한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 계획은 선언한 칸만 지금 값과 견준다 | `crates/orbivisor-api/src/declarative/plan.rs::compare` `crates/orbivisor-api/src/declarative/diff.rs::overlay` `crates/orbivisor-api/src/declarative/kinds/settings.rs::patch_body` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::to_manifest` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::to_store` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::normalize` `crates/orbivisor-api/src/declarative/kinds/shared_folder.rs::to_store` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` `crates/orbivisor-api/tests/declarative.rs::undeclared_fields_stay_and_dropped_fields_go_back_to_defaults` `crates/orbivisor-api/src/declarative/diff.rs::overlay_merges_objects_and_replaces_lists` `crates/orbivisor-api/tests/buckets.rs::buckets_are_declared_without_their_keys` `crates/orbivisor-api/tests/shares.rs::shared_folders_are_declared` | 시험 |
| 역할별 메뉴는 저장할 형태로 비교한다 | `crates/orbivisor-api/src/declarative/plan.rs::compare` `crates/orbivisor-api/src/declarative/diff.rs::overlay` `crates/orbivisor-api/src/declarative/diff.rs::forget_dropped` `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter` `crates/orbivisor-types/src/settings.rs::HiddenMenus::checked` | — | 코드 |
| null로 적은 칸은 기본값으로 돌린다 | `crates/orbivisor-api/src/declarative/diff.rs::overlay` `crates/orbivisor-api/src/declarative/diff.rs::absent` | `crates/orbivisor-api/src/declarative/diff.rs::overlay_merges_objects_and_replaces_lists` `crates/orbivisor-api/src/declarative/diff.rs::diff_walks_objects_and_compares_lists_whole` | 시험 |
| 적용 묶음의 앞 선언에서 뺀 칸은 기본값으로 돌아간다 | `crates/orbivisor-api/src/declarative/diff.rs::forget_dropped` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` | `crates/orbivisor-api/tests/declarative.rs::undeclared_fields_stay_and_dropped_fields_go_back_to_defaults` `crates/orbivisor-api/src/declarative/diff.rs::dropped_fields_go_back_to_defaults` | 시험 |
| 갈래가 바뀐 객체는 통째로 바꾼다 | `crates/orbivisor-api/src/declarative/diff.rs::same_tag` `crates/orbivisor-api/src/declarative/kinds/backup_job.rs::JobAdapter` | `crates/orbivisor-api/src/declarative/diff.rs::a_changed_tag_replaces_the_object` | 시험 |
| 서버가 채운 칸은 선언하지 않으면 차이가 아니다 | `crates/orbivisor-api/src/declarative/kinds/mod.rs::Adapter` `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` `crates/orbivisor-api/src/declarative/kinds/volume.rs::VolumeAdapter` `crates/orbivisor-api/src/declarative/kinds/floating_ip.rs::FipAdapter` `crates/orbivisor-api/src/declarative/kinds/load_balancer.rs::LbAdapter` `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter` `crates/orbivisor-api/src/declarative/kinds/volume.rs::create_defaults` | `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` | 시험 |
| 바뀌는 칸은 경로와 앞뒤 값으로 보인다 | `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/diff.rs::diff` `crates/orbivisor-api/src/declarative/diff.rs::Change` `crates/orbivisor-api/src/declarative/mod.rs::StepView` | `crates/orbivisor-api/src/declarative/diff.rs::diff_walks_objects_and_compares_lists_whole` `crates/orbivisor-api/tests/declarative.rs::apply_creates_in_order_and_reapplying_changes_nothing` | 시험 |
| 레이블은 얹되 Terraform은 통째로 맡는다 | `crates/orbivisor-api/src/declarative/plan.rs::labels_of` `crates/orbivisor-api/src/tasks/ft_protect.rs::keep_label` | `crates/orbivisor-api/src/declarative/plan.rs::terraform_owns_all_labels_but_the_servers` | 시험 |
| 다른 관리자의 객체를 바꾸는 단계는 막는다 | `crates/orbivisor-api/src/declarative/plan.rs::conflict` `crates/orbivisor-api/src/declarative/plan.rs::owner_of` `crates/orbivisor-api/src/declarative/plan.rs::managed_elsewhere` | `crates/orbivisor-api/src/declarative/plan.rs::terraform_and_sets_do_not_take_each_others_objects` `crates/orbivisor-api/tests/history_api.rs::terraform_objects_are_not_taken_without_force` | 시험 |
| force_conflicts는 막지 않고 관리를 넘겨받는다 | `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/plan.rs::labels_of` | `crates/orbivisor-api/src/declarative/plan.rs::terraform_and_sets_do_not_take_each_others_objects` `crates/orbivisor-api/tests/history_api.rs::terraform_objects_are_not_taken_without_force` | 시험 |
| secretRef는 저장한 비밀을 그대로 둔다 | `crates/orbivisor-api/src/declarative/kinds/secret.rs::refs_to_keep` `crates/orbivisor-api/src/declarative/kinds/secret.rs::restore_kept` `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/tests/declarative.rs::secrets_are_compared_without_being_shown_or_exported` | 시험 |
| 저장한 비밀이 없는 참조는 막는다 | `crates/orbivisor-api/src/declarative/kinds/secret.rs::missing` `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/tests/declarative.rs::secrets_are_compared_without_being_shown_or_exported` `crates/orbivisor-api/src/declarative/kinds/secret.rs::references_keep_the_stored_secret_or_report_it_missing` | 시험 |
| 보낼 곳이 바뀐 비밀 참조는 채우지 않고 막는다 | `crates/orbivisor-api/src/declarative/kinds/secret.rs::restore_kept_if` `crates/orbivisor-api/src/declarative/kinds/secret.rs::same_at` `crates/orbivisor-api/src/declarative/kinds/realm.rs::TARGET` `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::TARGET` `crates/orbivisor-api/src/declarative/kinds/remote.rs::RemoteAdapter` `crates/orbivisor-api/src/declarative/kinds/backup_store.rs::S3_TARGET` `crates/orbivisor-api/src/declarative/kinds/acme_dns.rs::DnsAdapter` `crates/orbivisor-api/src/declarative/kinds/acme_account.rs::AccountAdapter` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::SECRET_TARGETS` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::keep_server_fields` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/src/declarative/kinds/secret.rs::a_changed_target_does_not_get_the_stored_secret` `crates/orbivisor-api/src/declarative/kinds/secret.rs::targets_compare_like_the_handler_stores_them` `crates/orbivisor-api/src/declarative/kinds/backup_store.rs::the_s3_secret_is_kept_only_for_the_same_target` `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::a_new_url_does_not_get_the_stored_token_or_headers` `crates/orbivisor-api/tests/pools_nvme.rs::declarative_keeps_nvme_keys_by_reference` | 시험 |
| webhook의 줄인 URL과 빈 헤더 값은 저장한 값을 뜻한다 | `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::keep` `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::unresolved` | `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::exported_webhooks_keep_the_stored_url_headers_and_token` `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::a_new_url_does_not_get_the_stored_token_or_headers` | 시험 |
| 평문 비밀은 저장한 값과 같은지만 견준다 | `crates/orbivisor-api/src/declarative/kinds/vm.rs::password_matches` `crates/orbivisor-api/src/declarative/plan.rs::compare` | `crates/orbivisor-api/tests/declarative.rs::secrets_are_compared_without_being_shown_or_exported` | 시험 |
| 계획은 비밀 칸의 값을 보이지 않는다 | `crates/orbivisor-api/src/declarative/plan.rs::mask` `crates/orbivisor-types/src/manifest.rs::secret_fields` | `crates/orbivisor-api/tests/declarative.rs::secrets_are_compared_without_being_shown_or_exported` `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` `crates/orbivisor-api/src/declarative/kinds/mod.rs::cli_secret_fields_match_the_adapters` | 시험 |
| 웹훅의 주소와 헤더는 조회 화면에 보이는 값으로 계획에 표시한다 | `crates/orbivisor-api/src/declarative/plan.rs::mask` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/kinds/notification_target.rs::export` `crates/orbivisor-types/src/alert.rs::redact_url` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::alerting_realms_and_settings_apply_round_trip` | 시험 |
| 켜진 VM의 하드웨어 바꿈은 알리기만 한다 | `crates/orbivisor-api/src/declarative/kinds/vm.rs::needs_restart` `crates/orbivisorctl/src/declarative.rs::print_plan` | `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| CLI는 매니페스트 파일을 이름 차례로 읽는다 | `crates/orbivisorctl/src/declarative.rs::read_documents` `crates/orbivisorctl/src/declarative.rs::files_in` `crates/orbivisorctl/src/declarative.rs::parse_text` | `crates/orbivisorctl/src/declarative.rs::sizes_and_secrets_are_resolved_before_sending` | 시험 |
| CLI는 크기 문자열을 숫자로 바꿔 보낸다 | `crates/orbivisorctl/src/declarative.rs::parse_size` `crates/orbivisorctl/src/declarative.rs::resolve` | `crates/orbivisorctl/src/declarative.rs::sizes_and_secrets_are_resolved_before_sending` | 시험 |
| CLI는 비밀 칸의 secretFrom만 평문으로 푼다 | `crates/orbivisorctl/src/declarative.rs::resolve_doc` `crates/orbivisorctl/src/declarative.rs::read_secret` `crates/orbivisor-types/src/manifest.rs::secret_from_allowed` | `crates/orbivisorctl/src/declarative.rs::sizes_and_secrets_are_resolved_before_sending` `crates/orbivisor-types/src/manifest.rs::secret_from_is_only_for_secret_fields` | 시험 |
| CLI는 지나치게 커지는 매니페스트를 보내지 않는다 | `crates/orbivisorctl/src/declarative.rs::parse_text` `crates/orbivisorctl/src/declarative.rs::read_documents` `crates/orbivisorctl/src/declarative.rs::MAX_BYTES` | `crates/orbivisorctl/src/declarative.rs::alias_bombs_are_refused_and_small_anchors_work` | 시험 |
| 웹에서 연 파일은 편집 중인 문서 뒤에 이어 붙인다 | `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `web/src/declarative/YamlEditor.tsx::YamlEditor` `web/src/declarative/documents.ts::filesText` `web/src/declarative/documents.ts::appendText` `web/src/declarative/toYaml.ts::toYaml` | `web/src/declarative/ApplyYamlDialog.test.tsx` | 시험 |
| 웹은 작성 중인 YAML을 검사하고 변경 확인 직전에 다시 읽는다 | `web/src/declarative/readYaml.ts::readYaml` `web/src/declarative/readYaml.ts::sizeValue` `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `web/src/declarative/YamlEditor.tsx::YamlEditor` | `web/src/declarative/readYaml.test.ts` `web/src/declarative/ApplyYamlDialog.test.tsx` `crates/orbivisorctl/src/web_cross.rs::the_web_yaml_editor_reads_manifests_like_apply` | 시험 |
| 웹은 secretFrom 값을 편집기와 분리해 묻는다 | `web/src/declarative/readYaml.ts::readYaml` `web/src/declarative/readYaml.ts::secretSource` `web/src/declarative/readYaml.ts::isSecretField` `web/src/declarative/ApplyYamlDialog.tsx::ApplyYamlDialog` `crates/orbivisor-types/src/manifest.rs::secret_from_allowed` | `web/src/declarative/readYaml.test.ts` `web/src/declarative/ApplyYamlDialog.test.tsx` `crates/orbivisorctl/src/web_cross.rs::the_web_asks_for_the_same_secret_fields` | 시험 |
| CLI plan은 적용하지 않고 계획을 보인다 | `crates/orbivisorctl/src/declarative.rs::plan` `crates/orbivisorctl/src/declarative.rs::print_plan` `crates/orbivisorctl/src/declarative.rs::short` `crates/orbivisorctl/src/declarative.rs::Files` | `crates/orbivisorctl/src/declarative.rs::plans_are_printed_with_marks` | 시험 |
| CLI plan --out은 서버 주소와 계획 id만 저장한다 | `crates/orbivisorctl/src/declarative.rs::plan` `crates/orbivisorctl/src/declarative.rs::write_private` | `crates/orbivisorctl/src/declarative.rs::apply_plans_then_applies_the_shown_plan_and_diff_sets_the_exit_code` | 시험 |
| CLI diff의 끝 코드는 같음과 다름과 오류를 가른다 | `crates/orbivisorctl/src/declarative.rs::diff` `crates/orbivisorctl/src/declarative.rs::Exit` `crates/orbivisorctl/src/main.rs::run` | `crates/orbivisorctl/src/declarative.rs::apply_plans_then_applies_the_shown_plan_and_diff_sets_the_exit_code` `crates/orbivisord/tests/declarative.rs::manifests_apply_drift_restore_export_and_prune_on_two_nodes` | 시험 |
| 비밀 참조를 복원할 때 인증서와 BGP 이웃을 구별한다 | `crates/orbivisor-api/src/declarative/kinds/router.rs::keep_server_fields` `crates/orbivisor-api/src/declarative/kinds/network_zone.rs::keep_server_fields` `crates/orbivisor-api/src/declarative/kinds/router.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/tls_certificate.rs::keep_server_fields` | `crates/orbivisor-api/tests/lb_tls.rs::manifests_name_the_certificates_and_keep_the_key` | 시험 |
| 영역 선언은 서버의 SCIM 상태를 보존하고 SAML 인증서를 정규화한다 | `crates/orbivisor-api/src/declarative/kinds/realm.rs::to_store` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/plan.rs::compare` `crates/orbivisor-api/src/declarative/plan.rs::summarize` `crates/orbivisor-api/src/declarative/kinds/realm.rs::keep_server_fields` `crates/orbivisor-api/src/declarative/kinds/realm.rs::normalize` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::saml_realms_keep_their_scim_tokens` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 버킷의 키와 객체 잠금이 비교에 미치는 영향, 공유 폴더의 옛 선언을 읽는 조건을 확인했다.

- `Q-2049`~`Q-2051`은 웹 읽개와 CLI의 모의 서버 수신 본문 및 거절 결과로 확인했다. `Q-1692`는 `metadata.labels.note_bytes`에 `example`을 준 CLI 요청이 전송 전에 거절됐다. [재현 기록](../../reviews/1100a375/reproduction.md)

- **1100a375 대조** — 계획 200 설계 `docs/superpowers/specs/2026-12-31-plan200-console-help-yaml-menus-notes-design.md`, 웹과 CLI가 함께 읽는 `web/src/declarative/__fixtures__/read.json`, 웹 입력 목록 `web/src/declarative/secretFields.json`을 대조했다.
  공통 예시는 변환 성공 4개와 거절 9개다. CLI 시험은 YAML로 읽고 값을 풀어 비교하므로 파일 선택·JSON 분기·실제 API 수락까지 보장하지 않는다.
  `D-1225`·`Q-1684`의 웹훅 계획 표시는 수정됐다. 생성과 변경의 응답을 검사하는 시험이 있고, 변경 시험에는 점이 든 헤더 이름도 포함된다.

- **419a61f6 대조** — 조회되는 풀은 `pool_default`를 쓰며 같은 계획의 풀은 선언으로 판단한다. CephFS와 볼륨을 함께 선언한 경우는 코드에서 확인했다.

- **369fe894 대조** — 인증서 배열의 끝 줄바꿈·금지된 두 칸은 시험에 있다. CRLF 변환과 `missing_reference` 코드는 구현에서 확인했고 기존 LDAP `ca_pem` 등 다른 PEM 필드로 일반화하지 않는다.

- **이번 검토** — `memory_reclaim`을 명시적으로 끈 값과 저장 후 생략된 값의 차이는 `Q-1689`, 이전 묶음의 객체를 통째로 생략할 때 남을 수 있는 빈 객체는 `Q-1682`와 함께 확인해야 한다. `crates/orbivisor-api/src/declarative/kinds/settings.rs::patch_body`는 패치를 만들 때 사용한다. 비교 결과와는 구분한다.

- **NVMe 참조 검사** `SECRET_TARGETS`는 두 키 모두 포털 목록과 NQN이 같아야 채우도록 정한다. NQN을 바꿀 때의 `immutable`은 `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::precheck`에서 `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::fixed_backend`를 비교한 결과다. 기존 시험은 변경마다 기대한 오류 문자열이 있는지 확인한다. [추가 모의 시험](../../reviews/0f8586d5/reproduction.md#nvme)에서 포털만 변경하면 오류 2개, NQN만 변경하면 3개를 확인했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md` §6·§8.2·§9와 계획 73이 비교·비밀 참조·CLI를 만들었다. §18의 리뷰 1이 `plan --out`에서 문서를 빼고
    `secretFrom`을 비밀 칸으로 좁혔다. `diff`의 막힘이 끝 코드 2인 것과 `--restart`를 두지 않은 것도 §18에서 정했다.
  - 계획 82의 리뷰가 대상이 바뀐 참조를 막는 규칙(`secret_target_changed`)과 대상을 다듬어 견주는 것을 더했다.
  - 계획 88이 `cloud_init.user_data`를 비밀 칸으로 넣었다.
- **실기 확인**: 안내서와 설계에서 비교·`diff`·`plan`을 실제 장비로 확인하지 못했다고 적은 곳은 찾지 못했다. 계획 73 문서의 실행 기록은 통독하지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/declarative.md` 매니페스트 "비밀" — `user_data`의 `secretFrom`은 오류다 — 코드와 시험은 비밀 칸으로 받는다.
  - 같은 곳 — 저장한 값이 없는데 참조만 오면 `secret_missing`이다 — 없는 VM의 cloud-init 참조는 `secret_unresolved`다.
  - 같은 곳 — ACME DNS도 대상(종류 포함)이 다른데 참조만 오면 `secret_target_changed`다 — 공급자의 `kind`가 다르면 `secret_missing`이다.
  - 같은 곳의 비밀 칸 나열에 iSCSI CHAP 비밀·NVMe 인증 키·BMC 비밀번호가 빠진 것은 `manifest-export`의 `D-1199`다.
  - `docs/guide/declarative.md` "한계" — `--reason`은 `apply`·`plan`·`diff`·`restore`가 보낸다 — `plan`과 `diff`에는 그 인자가 없다. 바로 아래 줄도 `plan`에는 `--reason`이 없다고 적었다(`D-1228`).
  - 같은 곳 — 견줄 때 URL·CA의 앞뒤 공백과 CRLF를 처리기처럼 다듬는다 — 비밀을 채울지 정할 때만 그렇고(원격은 그때도 글자대로 견준다), 바뀐 칸을 찾는 비교는
    영역·원격·알림 대상·백업 저장소에서 다듬지 않는다(남은 의문). `NodeHardware`의 `bmc`는 다듬는다.
  - `docs/guide/declarative.md`의 “화면에서 적용하기”는 크기와 `secretFrom` 규칙이 CLI와 같다고 설명한다. 웹은 크기 문자열을 변환한 결과가 안전한 정수 범위 안이어야 하며 CLI는 `u64`로 계산한다.
    출처가 빈 `{secretFrom: {}}`은 웹에서 출처 안내 없이 값을 묻고 CLI에서는 오류다. 웹의 정수 경계와 빈 출처는 격리한 웹 모의 시험으로 확인했고 CLI 차이는
    `crates/orbivisorctl/src/declarative.rs::parse_size`와 `crates/orbivisorctl/src/declarative.rs::read_secret`에서 확인했다.
  - `docs/guide/web-ui.md`의 한계에 남은 YAML 편집기 부재 설명은 계획 200 전 동작이다. 웹의 묶음 목록과 상세에서 직접 작성·편집할 수 있다.
  - `docs/guide/declarative.md` 관리자 충돌 — `--force-conflicts`는 넘겨받고 다른 관리자의 레이블을 뗀다 — 묶음도 `manager`도 없는 적용은 객체를 바꾸지만 앞 관리자의 레이블을 그대로 둔다.
  - 설계 §9 — `plan --out`은 계획 id·문서 해시·서버 주소를 쓴다 — 코드는 서버 주소와 계획 id만 쓴다. 안내서는 코드와 같다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 빈 `keys` 목록도 거절하는 조건과 공유 폴더 경로와 id가 함께 있을 때의 우선순위는 코드로 확인했다.
  - null로 적은 칸은 기본값으로 돌린다: "서버가 정하는 칸을 null로 적었다". 나머지도 시험은 얹기와 비교 함수만 따로 보고 API로 보내 보지 않는다.
  - 적용 묶음의 앞 선언에서 뺀 칸은 기본값으로 돌아간다: "묶음 없이 적용한다", "서버가 정하는 칸을 뺐다".
  - 갈래가 바뀐 객체는 통째로 바꾼다: "백업 작업의 대상과 둘 곳"(시험은 보내는 본문만 본다).
  - 서버가 채운 칸은 선언하지 않으면 차이가 아니다: "별칭 CPU 모델", "다른 종류의 서버 칸"(부하 분산기의 `vip`는 `crates/orbivisor-api/tests/declarative_kinds_b.rs::load_balancers_name_their_member_vms_and_keep_server_addresses`가 단언한다), "VM의
    노드와 전원, 템플릿 표시", 네트워크가 다른 NIC를 채우지 않는 것.
  - 바뀌는 칸은 경로와 앞뒤 값으로 보인다: "레이블만 다르다", "저장하는 꼴의 경로와 값", "만드는 단계의 칸"(시험은 `memory_mib`가 `add`인 것만 본다).
  - 레이블은 얹되 Terraform은 통째로 맡는다: "묶음에서 뺀 레이블".
  - 다른 관리자의 객체를 바꾸는 단계는 막는다: 문구가 `Terraform`을 드는 것, spec이 같아도 막히는 것. 다른 묶음(`db`)이 바꾸는 것과 묶음 없이 바꾸는 것은 충돌을 가리는 함수만 본다.
  - force_conflicts는 막지 않고 관리를 넘겨받는다: "Terraform이 묶음의 객체를 넘겨받는다"는 레이블을 만드는 함수만 본다.
  - secretRef는 저장한 비밀을 그대로 둔다: 다른 객체를 가리킨 참조(빈 참조는 시험이 있다).
  - 저장한 비밀이 없는 참조는 막는다: `user_data`의 `secret_unresolved`.
  - 보낼 곳이 바뀐 비밀 참조는 채우지 않고 막는다: "DNS 공급자의 종류가 다르다", "종류마다의 대상"에서 영역의 `url`, webhook의 `url`, SMTP의 `host`, S3의 `endpoint`, 늘 채우는 `encryption.key` 말고 나머지 칸.
  - 웹훅 주소와 헤더 — 시험은 경로와 값이 보이지 않는 것, 줄인 주소와 `(changed)`를 확인한다. 각 경로의 `old`·`new`와 토큰의 정확한 표시 위치는 코드로 확인했다.
  - 웹에서 연 파일 — 끌어 놓기, 기존 문서 뒤에 배열 추가, 8 MiB 경계, 파일 읽기 중단은 코드로 확인했다. 시험은 파일 둘의 순서와 잘못된 JSON 오류를 확인한다.
  - 웹의 YAML 검사 — 최상위 배열, 병합 키, 지원하지 않는 태그, 정확한 깊이와 방문 개수의 경계는 코드로 확인했다. 시험은 큰 별칭과 순환 참조의 거절을 본다.
  - 웹의 `secretFrom` — 질의 열쇠와 폴더·출처가 달라진 경우의 구분은 코드로 확인했다. 교차 시험은 경로 목록을 대조하며 모든 종류의 화면 입력을 실행하지는 않는다.
  - 켜진 VM의 하드웨어 바꿈은 알리기만 한다: "꺼진 VM", 껐다 켜지 않는 것(시험은 안내 문구만 본다). 시험은 기능 `qemu-it`에서만 돈다.
  - CLI는 매니페스트 파일을 이름 차례로 읽는다: `-R`, "표준 입력", "파일을 주지 않았다".
  - CLI는 크기 문자열을 숫자로 바꿔 보낸다 — `1G`의 거절은 코드로 확인했다. 공통 읽기 시험은 `reserve_mib: "512"`와 `memory_mib: 1K`의 처리를 본다.
  - CLI는 비밀 칸의 secretFrom만 평문으로 푼다: "어디서 읽을지 적지 않았다".
  - CLI는 지나치게 커지는 매니페스트를 보내지 않는다: "합이 8 MiB를 넘는다"와 파일 하나의 한도.
  - CLI plan은 적용하지 않고 계획을 보인다: "막힌 단계가 있는 plan"의 끝 코드, 막힌 수가 0일 때, "칸은 바꾸는 단계에만 보인다"의 줄임과 막힌 단계, "묶음 없이 가지치기를 적었다", "JSON으로 본다". 든 `plans_are_printed_with_marks`는 출력 함수만 본다. `plan`이
    `POST /apply?dry_run=true`만 부르는 것은 직접 단언하지 않는다.
  - CLI plan --out은 서버 주소와 계획 id만 저장한다: "이미 있는 파일", 저장했다는 안내 줄.
  - CLI diff의 끝 코드는 같음과 다름과 오류를 가른다: "막힌 단계"와 요청이 실패한 때.
  - “보조 볼륨을 표시하는 레이블”의 관리 방식별 최종 값은 코드로 확인했다.
- **다루지 않는 것**:
  - 웹의 편집 시작·복원·계획 확인·재요청 — `apply-sets`. 현재 설정 선택과 내려받기 — `manifest-export`
  - `POST /apply`의 권한·기능 `declarative`·문서 검사·차례·참조·`immutable`·저장한 계획의 수명·Task `apply`와 CLI `apply` — `declarative-apply`
  - 내보내기에서 비밀을 `secretRef`와 줄인 URL로 바꾸는 것, `minimal`, `GET /manifests` — `manifest-export`
  - 묶음이 앞 선언을 기억하고 비밀을 가리는 것, 가지치기, 같은 비교를 쓰는 드리프트 — `apply-sets`
  - 되돌리기의 통째 비교와 비밀, 이력의 가림 — `config-history`
  - 종류마다의 칸 검증과 바꿀 수 있는 칸 — 그 종류의 스펙. BMC 비밀번호의 참조는 `hardware-health`, CHAP 비밀의 참조는 `shared-lvm`, NVMe 인증 키의 참조는 `san-connect`가 적었고, 원격과
    S3 끝점이 바뀐 참조의 막힘은 `remotes`·`backup-stores`에도 있다. 백업 작업의 바꾸기 본문은 `backup-jobs`에 있다.
  - 메모리 위험 확인의 뜻 — `overcommit`, 하드웨어 바꿈이 곧 적용되는지 다음 재시작인지 — `vm-hotplug`, 별칭 CPU 모델을 고정하는 규칙 — `cpu-models`
  - 알림 대상·영역·원격의 API가 비밀을 다루는 규칙 — `notification-targets`·`auth-realms`·`remotes`
- **남은 의문**(웹 모의 확인을 따로 적은 경우 외에는 코드로만 확인):
  - 차이 대장에 이미 있는 것: `Q-1239`(라우터의 목록 칸을 빼도 비워지지 않는다), `Q-1461`·`Q-1469`(줄인 webhook URL을 가리는 표시), `Q-1218`(네트워크 영역의 레이블만 바꾸는 적용),
    `Q-725`(지운 사용자가 남은 그룹은 다시 계획하면 막힌다), `Q-468`(깨우기 명령의 글은 비밀 칸이 아니다),
    `Q-1630`(레이블만 바뀌는 단계는 무엇이 달라지는지 계획에 보이지 않는다), `Q-1653`(감싼 데이터 키가 비밀 칸 목록에 없다 — 같은 목록을 쓰는 계획의 `diff`도 가리지 않는다).
  - 결함 의심(무거움): 비밀 칸을 적지 않은 문서가 보낼 곳을 바꾸면 막히지 않는다. 조건 — 문서가 비밀을 저장한 리소스의 대상 칸을 바꾸고 비밀 칸은 참조로도 적지 않는다. 그
    리소스를 바꿀 권한은 있어야 한다. 지금 동작 — 단계는 `secret_target_changed`가 아니라 `update`이고, 저장한 비밀이 새 대상과 함께 처리기로 간다. 처리기는 비밀을 직접 준 요청으로
    읽어 다시 달라는 400을 내지 않는다. 범위 — 영역, 원격, 알림 대상의 `password`·`token`, BMC, ACME DNS의 공급자, S3의 `access_key_id`, CHAP의 사용자를 어댑터에서 처리기까지 읽어
    확인했다. webhook의 헤더 값은 빈 글이 되어 `secret_missing`으로 막히고, 종류(`kind`)를 바꾸면 옛 비밀이 남지 않으며, VM은 해당하지 않는다. 의심하는 까닭 — 처리기의 주석은
    저장한 비밀을 다른 서버나 계정으로 보내지 않는다고 하고 같은 요청을 직접 받으면 거절하며, 참조를 적은 문서는 같은 까닭으로 막는다. 이 경우를 보는 시험은 찾지 못했다. 되돌리기의 같은 뿌리는
    `config-history`의 `Q-1697`이다. 앵커 —
    `crates/orbivisor-api/src/declarative/plan.rs::compare`, `crates/orbivisor-api/src/declarative/kinds/secret.rs::restore_kept_if`, `crates/orbivisor-api/src/declarative/apply.rs::run_step`,
    `crates/orbivisor-api/src/realms.rs::ldap_of`, `crates/orbivisor-api/src/remotes.rs::spec_of`.
  - 결함 의심: 묶음의 문서에서 객체 칸을 통째로 빼면 기본값으로 돌아가지 않는다. 지금 동작 — 앞 선언의 끝 칸만 지워 빈 객체나 서버가 채운 칸이 남는다. VM의 `ha`를 정책 객체로
    선언했다가 빼면 남은 객체가 HA를 켠 것으로 읽혀 HA가 계속 켜져 있고, 백업 작업의 `copy_to`처럼 필수 칸이 있는 객체를 빼면 요청 전체가 400 `manifest_invalid`가 된다.
    의심하는 까닭 — 안내서는 뺀 칸이 기본값으로 돌아간다고 하고, 백업 저장소의 어댑터는 `immutability`에만 빈 객체를 지우는 처리를 따로 두었다. 앵커 —
    `crates/orbivisor-api/src/declarative/diff.rs::forget_dropped`, `crates/orbivisor-types/src/vm.rs::VmHa`, `crates/orbivisor-api/src/declarative/kinds/backup_store.rs::StoreAdapter`.
  - 결함 의심: 묶음의 문서에서 평문 비밀 칸을 빼도 저장한 비밀이 남는다. 지금 동작 — 묶음은 비밀을 `{"$secret": "set"}`으로 기억해 지울 경로가 그 안의 `$secret`이 되고, 저장한
    비밀은 지워지지 않으며 계획은 `unchanged`다. 의심하는 까닭 — 다른 칸은 빼면 기본값으로 돌아가고, 비밀은 예외라고 적은 문서가 없다(되돌리기는 예외라고 밝힌다). 앵커 —
    `crates/orbivisor-api/src/declarative/plan.rs::declared_of`, `crates/orbivisor-api/src/declarative/diff.rs::forget_dropped`.
  - 결함 의심 — 점이 든 웹훅 헤더 이름의 `secretFrom`을 웹에서 거절한다. 격리한 웹 모의 시험에서 `X-Key`는 값을 물었고 `X.Dot`은 `secretPlace`였다.
    `web/src/declarative/readYaml.ts::isSecretField`는 경로를 점으로 나누어 헤더를 두 칸으로 센다. CLI의 `crates/orbivisorctl/src/declarative.rs::resolve`는
    헤더 이름을 한 칸으로 유지하므로 `crates/orbivisor-types/src/manifest.rs::secret_from_allowed`의 `target.headers.*`와 일치한다. CLI 쪽은 코드로 확인했다.
  - 결함 의심: 막힌 설정 단계의 `diff`에 저장한 라이선스 키가 보인다. 조건 — 있는 설정의 문서가 `subscription`이나 `licenses`를 저장한 값과 다르게 선언한다. 루트 `cluster.admin`이 있는
    사람에게만 보인다(없으면 `forbidden`이고 `diff`가 비어 있다). 지금 동작 — 단계는 `immutable`로 막히지만 저장한 값이 `old`에 가려지지 않고 실린다. API의 답과 `-o json`에 나오고,
    사람이 읽는 CLI 출력은 막힌 단계의 칸을 보이지 않는다. 의심하는 까닭 — `cluster-settings`는 두 칸을 관리자에게도 응답에서 빼고, 내보내기도 뺀다. 계획의 비밀 표시를 정하는 함수는 웹훅과 공통이지만 설정에는 웹훅용 변환이 적용되지 않는다. 앵커 —
    `crates/orbivisor-api/src/declarative/plan.rs::mask`, `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`, `crates/orbivisor-api/src/declarative/kinds/settings.rs::SettingsAdapter`.
  - 결함 의심: 비밀 칸을 `null`로 적으면 계획은 지운다고 하지만 지워지지 않는다. 지금 동작 — OIDC 영역의 `client_secret`이나 `bmc.password`를 `null`로 적으면 `remove`가 든 `update`로
    나오는데, 처리기는 빠진 비밀을 저장한 값으로 채워 아무것도 바뀌지 않고 다시 계획해도 `update`다. 처리기에서 지우는 값은 빈 글이다. 의심하는 까닭 — 계획이 보인 바뀜과 적용의 결과가
    다르다. 앵커 — `crates/orbivisor-api/src/declarative/diff.rs::overlay`, `crates/orbivisor-api/src/realms.rs::oidc_of`, `crates/orbivisor-api/src/node_hardware.rs::settings_of`.
  - 결함 의심: 읽기만 할 수 있는 사람이 비밀이 맞는지 알 수 있다. 지금 동작 — 바꿀 것이 없는 단계는 쓰기 권한을 보지 않고 `unchanged`, 있으면 `forbidden`이라, 볼 수 있는 객체의
    비밀 칸에 적은 평문이 저장한 값과 같은지가 답에 드러난다. 의심하는 까닭 — 조회는 같은 사람에게 비밀을 가린다. 그대로인 단계가 읽기만 보는 것은 안내서가 정한 규칙이라, 비밀
    칸까지 뜻한 것인지는 정하지 못했다. 앵커 — `crates/orbivisor-api/src/declarative/plan.rs::plan_doc`, `crates/orbivisor-api/src/declarative/kinds/vm.rs::password_matches`.
  - 결함 의심: 비밀번호나 user-data를 저장한 적 없는 **있는** VM에 참조를 주면 계획이 막지 않는다. 지금 동작 — 계획은 그 칸을 더하는 `update`로 나오고 적용하는 도중에 400으로 실패한다.
    의심하는 까닭 — 다른 종류는 같은 경우를 계획에서 `secret_missing`으로 막고 안내서도 그렇게 적는다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`, `crates/orbivisor-api/src/vms.rs::hash_password`, `crates/orbivisor-api/src/vms.rs::keep_masked_data`.
  - 결함 의심: 처리기가 다듬어 저장하는 글은 다시 적용해도 늘 다르다. 지금 동작 — 영역의 `ca_pem`을 YAML 블록(`|`)으로 적으면 끝 줄바꿈 때문에 매번 `update`이고, 원격의 `url` 끝에
    `/`를 붙이면 매번 `update`이거나 토큰이 참조일 때 `secret_target_changed`로 막힌다(원격만 대상을 글자대로 견준다). 알림 대상의 SMTP `host`와 webhook `url`·`ca_pem`도 처리기가
    다듬는다. 영역은 적용해도 처리기가 같은 값으로 보아 쓰지 않으므로 `diff`의 끝 코드가 계속 1이다. 의심하는 까닭 — `NodeHardware`의 어댑터는 같은 까닭으로 처리기와 같게 다듬어 견주고, 안내서는
    끝 줄바꿈이 같은 값이라고 한다. 앵커 — `crates/orbivisor-api/src/declarative/kinds/realm.rs::RealmAdapter`,
    `crates/orbivisor-api/src/declarative/kinds/remote.rs::RemoteAdapter`, `crates/orbivisor-types/src/remote.rs::normalize_url`,
    `crates/orbivisor-api/src/alerts/mod.rs::webhook_of`.
  - 결함 의심(낮음): VM의 두 비밀 칸은 객체면 무엇이든 참조로 읽는다. 지금 동작 — CLI를 거치지 않은 요청이 `{"secretFrom": …}`을 그대로 보내면 있는 VM에서는 저장한 값을 두고
    `unchanged`로 답한다. 의심하는 까닭 — 다른 종류는 `secretRef`가 있는 객체만 참조로 읽어 같은 요청이 400이 된다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/vm.rs::VmAdapter`, `crates/orbivisor-api/src/declarative/kinds/secret.rs::refs_to_keep`.
  - 결함 의심(낮음): 서버에 연결할 준비가 실패한 `diff`는 끝 코드 1이다. 지금 동작 — 로그인하지 않은 때, CLI 설정 파일을 읽지 못한 때, 설정의 CA가 틀린 때의 오류는 `diff`에 닿기 전에
    나와 끝 코드 1로 끝난다. 의심하는 까닭 — 1은 "다름"이라 CI가 오류를 차이로 읽는다. CLI `drift`의 비슷한 줄은 `Q-1628`이다. 앵커 — `crates/orbivisorctl/src/main.rs::run`,
    `crates/orbivisorctl/src/cli.rs::run_cli`, `crates/orbivisorctl/src/declarative.rs::diff`.
  - 결함 의심(낮음) — CLI와 웹이 `spec` 밖의 이름도 크기로 읽는다(`Q-1692`, `web/src/declarative/readYaml.ts::readYaml`). 지금 동작 — 레이블이나 webhook 헤더처럼 사용자가 정한 이름이 `_bytes`나 `_mib`로 끝나고 값이 글이면 크기로 읽어 숫자로
    바꾸고, 크기가 아니면 오류로 끝난다. 의심하는 까닭 — 안내서의 규칙은 크기 칸의 이름이고 레이블과 헤더의 값은 글이다. 앵커 — `crates/orbivisorctl/src/declarative.rs::resolve`.
  - 결함 의심(낮음): 추가 포털이 없는 풀의 문서에 빈 `portals`를 적으면 CHAP 비밀의 참조가 막힌다. 지금 동작 — 바뀐 것이 없는데 `secret_target_changed`다. 의심하는 까닭 — 저장할 때 빈
    목록은 칸이 없는 것과 같은데 이 비교만 기본값을 채우기 전의 꼴을 견준다(영역·알림 대상·BMC·S3는 채운 뒤 견준다). 풀의 규칙은 `shared-lvm`에 있다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::PoolAdapter`, `crates/orbivisor-api/src/declarative/kinds/secret.rs::same_at`.
  - 의문: 유동 IP의 `address`만 `null`이 적지 않은 것과 다르다. 지운 것과 견주어 `immutable`로 막힌다. VM·부하 분산기·설정의 서버 칸은 `null`이면 지금 값으로 채운다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/floating_ip.rs::FipAdapter`.
  - 의문: 매니페스트 파일이 하나도 없는 디렉터리를 주면 CLI는 오류 없이 문서 0개를 보낸다. `diff`는 끝 코드 0이고, `--set`과 `--prune`이 함께 있으면 묶음의 모든 것이 빠진 것으로
    계획된다(데이터를 든 종류는 따로 막힌다). 경로를 잘못 적은 것과 가릴 수 없는데 받아들인 것인지는 정하지 못했다. 앵커 —
    `crates/orbivisorctl/src/declarative.rs::read_documents`.
  - 의문: `kind` 칸 없이 칸 이름으로 갈래를 나누는 백업 저장소의 `backend`(`pool`과 `s3`)는 묶음이 앞 선언의 `pool`을 기억하지 않으면 갈래를 바꿀 때 두 갈래가 합쳐져, 그 단계만 `immutable`로 막히지 않고 요청 전체가 400
    `manifest_invalid`가 된다. 묶음이 앞 선언으로 `backend.pool`을 기억하고 있으면 `s3`로 바꿀 때 그 칸이 지워져 그 단계만 막힌다. 앵커 — `crates/orbivisor-api/src/declarative/diff.rs::same_tag`, `crates/orbivisor-types/src/backup_store.rs::StoreBackend`.
- **증분 근거** — 이웃 순서·주소·AS 변경은 코드로 확인했다.

- **시험이 없는 시나리오** — 스토리지 균형 절의 네 칸 구성은 `patch_body`에서 확인했다.
