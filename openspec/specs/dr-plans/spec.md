# dr-plans

> 기준 main `79184548` (2026-12-27) · 도메인 protection · 계보 계획 76, 79, 80, 94, 만들기 개편 CX-11 · 안내서 `docs/guide/backup.md#계획-만들기`

## Purpose

복구 계획(`recovery-plan`)은 운영 클러스터의 VM을 재해 복구(DR) 클러스터에서 어떤 차례로, 어느 풀·노드·네트워크에 되살릴지 적은 DR 쪽 리소스다.
리더가 계획의 VM마다 이 클러스터에 있는 사본에서 복구 지점을 찾아 RPO 목표를 지키는지 세고, 못 지키면 경보한다. DR 클러스터의 관리자가
API·CLI·웹으로 계획을 만들고, 장애가 나기 전에 보고로 보호 상태와 장애 조치 준비를 본다.

## Requirements

### Requirement: 읽기는 cluster.read, 바꾸기는 cluster.admin이 있어야 한다

API는 `GET /dr-plans`, `GET /dr-plans/{key}`, `GET /dr-plans/{key}/report`에 루트의 `cluster.read`를, `POST /dr-plans`, `PUT /dr-plans/{key}`,
`DELETE /dr-plans/{key}`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: viewer가 읽는다

- **GIVEN** 계획 `web-tier`가 있다
- **WHEN** viewer가 `GET /dr-plans`, `GET /dr-plans/web-tier`, `GET /dr-plans/web-tier/report`를 부른다
- **THEN** 모두 200이고 목록의 답에는 `items`와 `revision`이 있다
- **AND** 이름 대신 계획의 id로 읽어도 같은 계획이다

#### Scenario: operator와 viewer가 바꾸려 한다

- **WHEN** operator나 viewer가 계획을 만들거나 바꾸거나 지운다
- **THEN** 403이다

#### Scenario: 폴더에만 역할이 있다

- **GIVEN** 루트에는 권한이 없고 폴더 하나에만 admin 역할을 받은 사용자가 있다
- **WHEN** 그 사용자가 계획이나 보고를 읽는다
- **THEN** 403이다. 복구 계획은 폴더에 들지 않고 루트에서만 권한을 본다

### Requirement: 모든 노드가 기능을 알릴 때만 계획을 바꾼다

API는 기능 `dr-plans`를 알리지 않은 노드가 하나라도 있으면 계획 만들기·바꾸기·지우기를 이름·값의 범위·키를 보기 전에, DR 경보 조건을 쓰는 규칙 만들기를 조건을 검사하기 전에 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만들기

- **GIVEN** `dr-plans`를 알리지 않은 노드가 있다
- **WHEN** 이름이 `Bad Name!`이거나 `groups`가 빈 계획으로 `POST /dr-plans`를 부른다
- **THEN** 400이 아니라 409 `cluster_upgrading`이다
- **AND** 본문을 해석하지 못하면(모르는 칸, 빠진 `pool`) 같은 상태에서도 400이다. 본문 해석이 기능 검사보다 먼저다

#### Scenario: 섞인 판에서 없는 계획을 바꾼다

- **WHEN** 같은 상태에서 `PUT /dr-plans/nope`를 부른다
- **THEN** 404가 아니라 409 `cluster_upgrading`이다

#### Scenario: 읽기는 된다

- **WHEN** 같은 상태에서 `GET /dr-plans/p/report`를 부른다
- **THEN** 200이다

#### Scenario: 경보 규칙

- **WHEN** 같은 상태에서 조건 `{"kind": "dr_rpo_exceeded"}`의 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 그룹과 VM의 수·이름·시간이 범위 안이어야 한다

API는 그룹이 1~32개, VM이 모두 500개까지이고 빈 그룹·겹친 그룹 이름·겹친 VM이 없으며, 계획·`source`·풀·노드·그룹·VM의 이름과 세 맵(`networks`·
`security_groups`·`test_networks`)의 이름, 폴더, 시간 칸이 정한 범위에 드는 계획만 받고 아니면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 그룹이 없거나 많다

- **WHEN** `groups`가 빈 계획이나 그룹이 33개인 계획을 보낸다
- **THEN** 400 `invalid_request`이고 메시지에 `groups`가 있다

#### Scenario: VM이 너무 많거나 겹친다

- **WHEN** VM이 501개인 계획, 두 그룹에 `db1`을 함께 넣은 계획, VM이 없는 그룹이 있는 계획을 보낸다
- **THEN** 모두 400이다

#### Scenario: 시간의 범위

- **WHEN** `timeout_secs`를 9나 86401로, `delay_secs`를 3601로, `rpo_target_secs`를 1년(31536000)보다 크게 적는다
- **THEN** 모두 400이다
- **AND** `timeout_secs` 10과 86400, `rpo_target_secs` 0은 받는다

#### Scenario: 이름 모양

- **WHEN** `source`를 `Prod`로, `pool`을 `Bad Pool`로, `networks`의 대상을 `Bad Net`으로 적는다
- **THEN** 400이고 메시지에 그 칸의 이름이 있다
- **AND** `folder`는 폴더 id나 `/dr/prod` 같은 경로만 받고 `a//b`는 400이다

#### Scenario: 계획의 이름

- **WHEN** 모든 노드가 기능을 알리는 클러스터에서 이름이 `Bad Name!`이거나 UUID 모양인 계획을 만든다
- **THEN** 400 `invalid_request`이고, UUID 모양이면 메시지에 `names must not look like an id`가 있다

### Requirement: 적지 않은 칸은 정한 기본값이고 모르는 칸은 받지 않는다

API는 적지 않은 `rpo_target_secs`를 86400, 그룹의 `wait`를 `running`, `timeout_secs`를 600, `delay_secs`를 0, `on_timeout`을 `continue`로 두고, 모르는
칸이 있는 계획은 거절해야 한다(SHALL).

#### Scenario: 짧게 적은 계획

- **WHEN** `source`, `pool`, VM `db1` 하나인 그룹 `db`만 적은 계획을 만든다
- **THEN** 답의 `spec.rpo_target_secs`는 86400, `spec.groups[0].wait`는 `running`, `timeout_secs`는 600, `delay_secs`는 0이다

#### Scenario: 모르는 칸

- **WHEN** spec에 `extra`를, IP 규칙에 `mask`를 적는다
- **THEN** 400이다

### Requirement: NIC마다 주소 체계 하나에 규칙 하나만 둔다

API는 VM의 `ip` 규칙이 규칙마다 `address`와 `dhcp` 가운데 정확히 하나를 갖고, 같은 NIC의 같은 주소 체계에 규칙이 하나이며, NIC 순번이 0~15이고, DNS 서버가
VM마다 겹침을 빼고 셋까지일 때만 받아야 한다(SHALL).

#### Scenario: 받는 규칙

- **WHEN** NIC 0에 `10.0.0.5/24`와 `fd00::5/64`를 함께 적는다
- **THEN** IPv4와 IPv6이 하나씩이므로 받는다

#### Scenario: 어긋난 규칙

- **WHEN** 규칙 하나에 `address`와 `dhcp: true`를 함께 적거나 둘 다 비운다
- **THEN** 400이고 메시지는 `VM "db1" ip[0]: give exactly one of address and dhcp`처럼 VM과 규칙의 자리를 앞에 적는다
- **AND** DHCP 규칙의 `gateway`, NIC 0의 IPv4 규칙 둘, 접두 길이 없는 `10.0.0.5`, 주소 체계가 다른 `gateway`, NIC 16, 서로 다른 DNS 서버 넷도 400이다

### Requirement: 운영 클러스터가 원격으로 등록돼 있어야 한다

API는 계획의 `source`와 이름이 같은 원격이 없으면 계획 만들기와 바꾸기를 409 `dr_source_missing`으로 거절해야 한다(SHALL).

#### Scenario: 없는 원격

- **GIVEN** 등록한 원격은 `prod`뿐이다
- **WHEN** `source: elsewhere`인 계획을 만든다
- **THEN** 409 `dr_source_missing`이고 메시지는 원격을 먼저 등록하라고 한다

#### Scenario: 원격에 닿지 않는다

- **GIVEN** `prod`가 등록돼 있지만 지금 닿지 않는다
- **WHEN** `source: prod`인 계획을 만든다
- **THEN** 201이다. 만들기는 등록 여부만 본다

### Requirement: 계획이 가리키는 이 클러스터의 자원이 있어야 한다

API는 계획과 VM의 복원 풀, VM의 노드, `networks`·`test_networks`의 대상 네트워크, `security_groups`의 대상 보안 그룹이 이 클러스터에 없으면 계획을 400으로 거절해야
한다(SHALL).

#### Scenario: 없는 자원

- **WHEN** `pool: nope`, VM의 `pool: nope`, `node: node9`, `networks: {"lan": "dr-lan"}`(없는 대상), `security_groups: {"web": "dr-web"}`(없는 대상) 가운데
  하나를 담아 보낸다
- **THEN** 400이고 메시지는 없는 이름을 말한다

#### Scenario: 만든 뒤에는 받는다

- **GIVEN** 보안 그룹 `dr-web`을 만들었다
- **WHEN** 같은 `security_groups` 맵과 있는 노드 `node1`을 담아 보낸다
- **THEN** 201이다

#### Scenario: 없는 폴더

- **WHEN** 경로 모양이 맞지만 이 클러스터에 없는 `folder`를 적는다
- **THEN** 계획을 받는다. 폴더는 되살릴 때 본다(`dr-failover`)
- **AND** `source_backup_pool`은 운영 클러스터의 풀이라 이름 모양만 보고 이 클러스터에서 찾지 않는다

### Requirement: 한 VM은 한 계획에만 넣는다

API는 원격의 고정 식별자(없으면 CA 지문)가 같은 다른 계획에 이미 있는 VM을 담은 계획 만들기와 바꾸기를 409 `dr_vm_in_other_plan`으로 거절하고 그 VM과 계획의 이름을 `details`에
담아야 한다(SHALL).

#### Scenario: 다른 계획에 든 VM

- **GIVEN** 계획 `p`가 원격 `prod`의 `db1`을 가졌다
- **WHEN** `prod`의 `db1`을 담은 계획 `q`를 만든다
- **THEN** 409 `dr_vm_in_other_plan`이고 `details`는 `{"vm": "db1", "plan": "p"}`다

#### Scenario: 같은 계획을 고친다

- **WHEN** 계획 `p`를 `db1`을 그대로 둔 채 바꾼다
- **THEN** 200이다

#### Scenario: 원격의 이름이 다르다

- **GIVEN** 같은 운영 클러스터를 두 이름으로 등록해 현재 CA 지문은 다르지만 `cluster_identity`가 같다
- **WHEN** 다른 이름의 원격으로 `db1`을 담은 계획을 만든다
- **THEN** 409 `dr_vm_in_other_plan`이다. 두 원격의 식별자로 견준다

#### Scenario: 웹이 그 계획으로 잇는다

- **WHEN** 웹의 계획 탭에서 저장한 것이 `details`가 `{"vm": "db1", "plan": "db-tier"}`인 `dr_vm_in_other_plan`으로 거절된다
- **THEN** `db1`이 이미 `db-tier`에 있다고 알리고 `/dr-plans/db-tier`로 가는 링크를 준다

### Requirement: 만든 계획의 답에는 첫 보호 상태가 있다

API는 계획을 만들면 그 자리에서 VM마다의 보호 상태를 세어 저장하고 201 답의 `status.protection`과 `status.checked_at`에 담아야 한다(SHALL).

#### Scenario: 사본이 하나만 있다

- **GIVEN** `web1`의 한 시간 전 사본이 있고 `db1`의 사본은 없다
- **WHEN** 그룹 `db`(`db1`)와 그룹 `web`(`web1`)의 계획을 만든다
- **THEN** 201이고 `status.protection`은 그룹 차례로 `db1`은 `ok: false`·`issue: no-recovery-point`, `web1`은 `ok: true`·`backup: web1-copy`다
- **AND** 감사 로그의 설명은 `dr-plan create <이름>`이다

#### Scenario: 이름이 겹친다

- **WHEN** 이미 있는 이름으로 만든다
- **THEN** 409 `name_taken`이다

### Requirement: 바꾸기는 계획을 통째로 바꾸고 판을 맞춰 본다

API는 `PUT /dr-plans/{key}`를 받으면 레이블과 spec을 보낸 것으로 통째로 바꾸고, `If-Match`가 있는데 지금 판과 다르면 412 `revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 목표를 바꾼다

- **WHEN** 지금 판을 `If-Match`로 주고 레이블 `tier=web`과 `rpo_target_secs: 3600`인 spec을 보낸다
- **THEN** 200이고 답의 `spec.rpo_target_secs`는 3600, `labels.tier`는 `web`이다
- **AND** 감사 로그의 설명은 `dr-plan update <이름>`이다

#### Scenario: 새로 넣은 VM의 보호 상태

- **GIVEN** 계획에 `web1`만 있다
- **WHEN** `web2`를 더한 spec을 보낸다
- **THEN** 바꾼 답의 `status.protection`은 바꾸기 전에 센 것이라 `web2`가 없다. 리더가 곧 다시 세면 나오고, 보고는 바로 `web2`를 센다

#### Scenario: 낡은 판

- **WHEN** 바꾸기 앞의 판을 `If-Match`로 다시 보낸다
- **THEN** 412 `revision_mismatch`다
- **AND** 보호 상태와 지금 실행을 쓸 때도 계획의 판이 오르므로 spec이 그대로여도 어긋날 수 있다

#### Scenario: 도는 실행

- **GIVEN** 그 계획의 실행이 돌고 있다
- **WHEN** 계획을 바꾼다
- **THEN** 바뀐다. 실행은 시작한 때의 계획 사본(`spec.plan_spec`)으로 간다

### Requirement: 계획을 지켜보는 경보가 없으면 만들기와 바꾸기의 답이 알린다

API는 계획을 만들거나 바꾼 답의 `warnings`에, 이 계획에 걸리는 켠 규칙이 없는 `dr_source_returned`·`dr_rpo_exceeded`·`dr_run_failed` 조건마다 한 줄을 담아야 한다(SHALL).

#### Scenario: 규칙이 하나도 없다

- **WHEN** 경보 규칙이 없는 클러스터에서 계획을 만든다
- **THEN** 201이고 `warnings`는 세 줄이며 첫 줄에 `dr_source_returned`와 `default-dr-source-returned`가 있다

#### Scenario: 끈 규칙과 다른 계획의 규칙

- **GIVEN** 켠 `dr_source_returned` 규칙, 끈 `dr_rpo_exceeded` 규칙, `plans: ["other"]`인 `dr_run_failed` 규칙이 있다
- **WHEN** 계획을 바꾼다
- **THEN** `warnings`는 `dr_rpo_exceeded`와 `dr_run_failed` 두 줄이다

#### Scenario: 모두 지켜본다

- **WHEN** 알림 대상이 없더라도 세 조건의 켠 규칙이 모두 이 계획에 걸리는 상태에서 바꾼다
- **THEN** 답에 `warnings`가 없다

#### Scenario: 웹이 알린다

- **WHEN** 웹에서 계획을 만들거나 저장한 답에 `warnings`가 있다
- **THEN** 저장은 된 채로, 켠 규칙이 없는 DR 경보 조건들의 이름을 알림 하나로 보인다

### Requirement: 이전 출처 레이블은 서버만 단다

API는 `POST /dr-plans?migrated_from=orbivisor`로 만든 계획에만 레이블 `orbivisor.io/migrated-from=orbivisor`를 달고, 요청 본문의 그 레이블은 버리며, 바꾸기에서는 이미 단 값을
지켜야 한다(SHALL).

#### Scenario: 이전 마법사의 계획

- **WHEN** `?migrated_from=orbivisor`로 만들고 빈 `labels`로 바꾼다
- **THEN** 만든 답과 바꾼 답 모두 레이블이 `orbivisor`다

#### Scenario: 본문으로 단다

- **WHEN** 질의 없이 본문의 `labels`에 그 레이블을 적어 만든다
- **THEN** 만든 계획에 그 레이블이 없다

#### Scenario: 맞지 않는 출처

- **WHEN** `?migrated_from=disk_image`로 만든다
- **THEN** 400 `invalid_request`다

### Requirement: 도는 실행이나 남은 시험이 있는 계획은 지우지 않는다

API는 그 계획의 도는 실행이 있으면 409 `dr_run_active`로, 지난 시험이 만든 시험 VM이나 거품 네트워크가 남아 있으면 409 `dr_cleanup_required`로, `If-Match`가 지금 판과
다르면 412 `revision_mismatch`로 지우기를 거절해야 한다(SHALL).

#### Scenario: 시험이 돈다

- **WHEN** 시험을 시작한 계획을 지운다
- **THEN** 409 `dr_run_active`다

#### Scenario: 시험 VM이 남았다

- **GIVEN** 끝난 시험이 만든, 이 계획의 시험 라벨을 단 VM `web1-drt`가 남아 있다
- **WHEN** 계획을 지운다
- **THEN** 409 `dr_cleanup_required`이고 메시지에 남은 이름이 있다
- **AND** 그 VM을 치운 뒤 지우면 204다

#### Scenario: 낡은 판으로 지운다

- **WHEN** 지금 판과 다른 `If-Match`로 지운다
- **THEN** 412 `revision_mismatch`이고 계획과 실행 기록이 그대로 있다

#### Scenario: 웹에서 지운다

- **WHEN** 관리자가 계획 탭의 지우기를 누른다
- **THEN** 계획 이름을 그대로 쳐야 지울 수 있고, 서버가 `dr_cleanup_required`로 거절하면 먼저 뒷정리하라고 알린다
- **AND** 도는 실행이 있으면 지우기 단추가 막혀 있다

### Requirement: 계획을 지우면 그 실행 기록도 지운다

API는 계획을 지우면 204로 답하고 그 계획의 실행 기록을 함께 지워야 한다(SHALL).

#### Scenario: 끝난 실행만 있다

- **GIVEN** 끝난 시험 넷과 장애 조치 하나의 기록이 있다
- **WHEN** 계획을 지운다
- **THEN** 204이고 실행 기록이 남지 않으며 `GET /dr-plans/web-tier`는 404 `not_found`다
- **AND** 감사 로그의 설명은 `dr-plan delete <이름>`이다

#### Scenario: 되살린 VM

- **GIVEN** 장애 조치가 만든 VM이 있다
- **WHEN** 계획을 지운다
- **THEN** 그 VM은 그대로 있다

### Requirement: 복구 지점은 운영 클러스터에서 온 가장 새 준비된 사본이다

리더와 API는 계획의 VM마다, `spec.origin.ca_fingerprint`가 계획의 원격 식별자(`cluster_identity`, 없으면 `ca_fingerprint`)와 같고 원본 VM 이름이 같은 `ready` 사본 가운데 만든 때가 가장 새 것을 복구 지점으로 골라야 한다(SHALL).

#### Scenario: 여러 사본

- **GIVEN** `db1`의 사본이 두 시간 전 것, 한 시간 전 것, 더 새지만 `failed`인 것, 더 새지만 다른 클러스터에서 온 것으로 넷 있다
- **WHEN** 보호 상태를 센다
- **THEN** 복구 지점은 한 시간 전 사본이고 `age_secs`는 3600, `ok`는 참이다

#### Scenario: 이 클러스터에서 뜬 백업

- **GIVEN** `web1`의 백업이 이 클러스터에서 뜬 것(`origin`이 없음)뿐이다
- **WHEN** 보호 상태를 센다
- **THEN** `ok: false`, `issue: no-recovery-point`다

#### Scenario: 원격을 지웠다

- **WHEN** 계획의 `source` 원격을 지운다
- **THEN** 모든 VM이 `no-recovery-point`가 된다. 원격이 등록돼 있고 닿지 않기만 하면 저장된 원격 식별자로 그대로 센다

### Requirement: 증분 사본은 체인이 모두 준비돼 있을 때만 복구 지점이다

리더와 API는 증분 사본의 부모를 끝까지 따라가 하나라도 `ready`가 아니거나 없으면 그 사본을 복구 지점으로 쓰지 않아야 한다(SHALL).

#### Scenario: 체인 가운데가 받는 중이다

- **GIVEN** 전체 사본 `full`, 그 증분 `inc1`, 다시 그 증분 `inc2`가 있고 `inc1`이 `receiving`이다
- **WHEN** 보호 상태를 센다
- **THEN** 복구 지점은 `full`이다

#### Scenario: 부모가 없다

- **GIVEN** `full`이 지워져 `inc1`과 `inc2`만 있다
- **WHEN** 보호 상태를 센다
- **THEN** `no-recovery-point`다

### Requirement: 검증에 실패한 사본은 쓰지 않고 까닭을 남긴다

리더와 API는 사본이나 그 부모의 검증(`status.verify`)이 실패했으면 그 사본을 복구 지점에서 빼고, 준비된 가장 새 사본이 그런 것이면 `ok: false`와 `issue: verify-failed`를 적어야
한다(SHALL).

#### Scenario: 앞의 사본이 있다

- **GIVEN** 1분 전 사본은 검증에 실패했고 10분 전 사본은 멀쩡하다
- **WHEN** 보호 상태를 센다
- **THEN** `backup`은 10분 전 사본이고 `ok: false`, `issue: verify-failed`다

#### Scenario: 그 사본뿐이다

- **GIVEN** 검증에 실패한 사본만 있다
- **WHEN** 보호 상태를 센다
- **THEN** `backup`은 비고 `issue`는 `no-recovery-point`가 아니라 `verify-failed`다

### Requirement: 복구 지점이 RPO 목표보다 오래되면 보호하지 못한 것이다

리더와 API는 복구 지점의 나이(지금에서 원본 백업을 만든 때를 뺀 초)가 `rpo_target_secs`보다 크면 `ok: false`와 `issue: over-rpo`(가장 새 사본이
검증에 실패했으면 `verify-failed`)를 적고, 목표가 0이면 나이를 보지 않아야 한다(SHALL).

#### Scenario: 이틀 된 사본

- **GIVEN** 목표가 86400이고 `web2`의 가장 새 사본이 이틀 전 것이다
- **WHEN** 보호 상태를 센다
- **THEN** `backup`은 그 사본이고 `ok: false`, `issue: over-rpo`다

#### Scenario: 목표를 껐다

- **WHEN** 같은 사본을 `rpo_target_secs: 0`으로 센다
- **THEN** `ok: true`다

#### Scenario: 오래됐고 검증도 실패했다

- **GIVEN** 목표가 86400이고 `web1`의 1분 전 사본은 검증에 실패했으며 그 앞의 사본은 이틀 전 것이다
- **WHEN** 보호 상태를 센다
- **THEN** `backup`은 이틀 전 사본이고 `ok: false`, `issue`는 `over-rpo`가 아니라 `verify-failed`다

### Requirement: 리더가 보호 상태를 다시 세고 바뀐 것만 쓴다

리더는 5초마다 계획·백업·원격이 바뀌었는지 보아 바뀌었으면 곧, 아니면 60초마다 모든 계획의 보호 상태를 다시 세고, 나이 말고 바뀐 것이 있을 때만 계획의 `status`에 써야
한다(SHALL).

#### Scenario: 새 사본이 온다

- **GIVEN** `db1`의 복구 지점이 30시간 전 사본이라 `over-rpo`다
- **WHEN** 10분 전에 뜬 `db1`의 사본이 준비된다
- **THEN** `status.protection`의 `db1`이 새 사본과 `ok: true`로 바뀐다

#### Scenario: 나이만 흐른다

- **WHEN** 사본도 계획도 원격도 바뀌지 않은 채 여러 번 다시 센다
- **THEN** 계획의 `revision`은 오르지 않는다. 저장된 `age_secs`는 `checked_at` 때의 것이다

### Requirement: 보고는 지금이나 고른 시점의 보호 상태를 다시 센다

API는 `GET /dr-plans/{key}/report`를 받을 때마다 보호 상태를 지금 다시 세고, 질의 `point_in_time`(유닉스 초)이 있으면 그 시각 이하에 만든 사본으로만 세되 나이는 지금에서 재야
한다(SHALL).

#### Scenario: 지금의 보고

- **GIVEN** 계획의 두 VM 가운데 `web1`만 두 시간 전 사본이 있다
- **WHEN** 보고를 읽는다
- **THEN** 200이고 `source_registered`는 참, `total`은 2, `protected`는 1, `web1`의 `age_secs`는 7200쯤이다

#### Scenario: 앞의 시점

- **GIVEN** `web1`의 사본은 10분 전 것뿐이다
- **WHEN** 한 시간 전을 `point_in_time`으로 준다
- **THEN** 답의 `point_in_time`이 그 시각이고 `web1`은 `no-recovery-point`다

#### Scenario: 준비도 그 시점으로 센다

- **GIVEN** `web1`의 사본은 10분 전 것뿐이다
- **WHEN** 한 시간 전을 `point_in_time`으로 준다
- **THEN** `failover_readiness`의 `web1`에도 `recovery-point` 문제가 있다
- **AND** `point_in_time`이 아닌 모르는 질의 칸을 주면 400이다

#### Scenario: 원격이 지워진 계획의 보고

- **GIVEN** 계획의 `source` 원격이 지워졌다
- **WHEN** 보고를 읽는다
- **THEN** 200이고 `source_registered`는 거짓, 모든 VM이 `no-recovery-point`이며 준비에도 `recovery-point` 문제가 있다
- **AND** CLI는 `warning: remote prod is not registered, so no recovery points are matched`를 찍고 웹의 개요도 등록되지 않았다고 알린다

### Requirement: 보고는 최근 시험과 장애 조치를 함께 보인다

API의 보고는 최근 끝난 시험을 새것부터 셋까지 `tests`에, 마지막으로 끝난 장애 조치를 `last_failover`에, 도는 실행을 `running`에, 지난 시험이 남긴 VM과 네트워크를 `leftovers`에 담아야
한다(SHALL).

#### Scenario: 시험이 넷이다

- **GIVEN** 끝난 시험 `t0`~`t3`과 끝난 재해 장애 조치 `f1`이 있고, `t2`에서 `db1`이, `f1`에서 `web1`이 실패했다
- **WHEN** 보고를 읽는다
- **THEN** `tests`는 `t3`, `t2`, `t1` 차례이고 `t2`의 `failed_vms`는 `["db1"]`이다
- **AND** `last_failover`는 `f1`이고 `failed_vms`는 `["web1"]`이며, 도는 실행이 없으므로 `running`은 없다

#### Scenario: 운영 쪽에서 아직 멈추지 않은 VM

- **GIVEN** 재해 장애 조치 뒤 계획의 `status.source_fence_pending`에 `db1`이 있다
- **WHEN** 보고를 읽는다
- **THEN** 답의 `source_fence_pending`에 `db1`이 있다. 그런 VM이 없으면 이 칸이 없다

### Requirement: 보고는 장애 조치가 쓸 자원이 이 클러스터에 있는지 본다

API의 보고는 VM마다 복구 지점, 복원 풀과 노드, 복구 지점이 쓰는 네트워크·보안 그룹·GPU 풀의 대상(계획의 맵, 없으면 같은 이름)이 이 클러스터에 있는지 보고 없는 것을
`failover_readiness`의 `issues`에 `recovery-point`·`pool`·`node`·`network`·`security-group`·`gpu-pool` 가운데 하나로 적어야 한다(SHALL).

#### Scenario: GPU 풀의 대상이 없다

- **GIVEN** `web1`의 사본이 GPU 풀 `a100`을 쓰고 이 클러스터에는 `h100`만 있다
- **WHEN** 맵 없이 보고를 읽고, `gpu_pools: {"a100": "h100"}`로 바꾼 뒤 다시 읽는다
- **THEN** 앞의 보고에는 `{"kind": "gpu-pool", "name": "a100"}`가 있고 뒤의 보고에는 없다

#### Scenario: 보안 그룹과 노드가 없다

- **GIVEN** `networks`가 `lan`을 있는 `dr-lan`으로 바꾸고, 사본의 NIC는 이 클러스터에 없는 보안 그룹 `web`을 쓴다
- **WHEN** 준비를 센다
- **THEN** 그 VM의 `issues`는 `security-group` `web` 하나다. `user` 네트워크의 NIC는 보지 않는다
- **AND** 없는 노드를 적고 사본이 없는 VM의 `issues`는 `node`와 `recovery-point`다

#### Scenario: 만든 뒤 대상이 없어졌다

- **GIVEN** 계획의 `networks`가 `lan`을 `dr-lan`으로 바꾸고 `web1`의 복구 지점이 `lan`을 쓰는데, 계획을 만든 뒤 `dr-lan`이 지워졌다
- **WHEN** 보고를 읽는다
- **THEN** `web1`의 `issues`에 `{"kind": "network", "name": "dr-lan"}`이 있다
- **AND** 맵을 고치지 않고 `rpo_target_secs`만 바꿔 저장하면 400이다

### Requirement: 보호하지 못한 VM이 있는 계획마다 경보 하나가 울린다

리더는 저장된 `status.protection`에 `ok`가 아닌 VM이 있는 계획마다 조건 `dr_rpo_exceeded`의 경보를 울리고, 모두 지키게 되면 풀어야 한다(SHALL).

#### Scenario: 계획을 거른 규칙

- **GIVEN** 규칙의 `plans`가 `["web-tier", "off"]`이고, `web-tier`는 VM 둘이 모두 RPO를 못 지키며, `off`는 목표가 0이고 모두 지키고, `other`는 못 지킨다
- **WHEN** 경보를 평가한다
- **THEN** `web-tier`의 경보 하나만 울리고 대상은 종류 `recovery_plan`, 이름 `web-tier`다
- **AND** 문구는 `plan web-tier: 2 of 2 VMs over RPO 24h (web3 34h, db1 no recovery point)`와 다음 줄 `Plan: /dr-plans/web-tier`다
- **AND** 두 VM이 모두 지키면 60초 뒤 풀렸다고 알린다

#### Scenario: 목표를 끈 계획

- **GIVEN** `rpo_target_secs`가 0인 계획 `off`의 `db1`에 복구 지점이 없다
- **WHEN** 경보를 평가한다
- **THEN** `plan off: 1 of 2 VMs unprotected (db1 no recovery point)`로 울린다. 나이만 오래된 VM은 세지 않는다

#### Scenario: 못 지킨 VM이 많다

- **GIVEN** VM 일곱이 모두 복구 지점이 없다
- **WHEN** 문구를 만든다
- **THEN** 이름은 다섯까지 적고 끝에 `+2 more`를 붙인다

#### Scenario: 가장 새 사본이 검증에 실패했다

- **GIVEN** `rpo_target_secs`가 0인 계획의 `web1`이 `issue: verify-failed`다
- **WHEN** 문구를 만든다
- **THEN** 목표가 0이어도 울리고 문구에 `web1 newest copy failed verification`이 있다

#### Scenario: 울리는 동안 계획을 지운다

- **GIVEN** `web-tier`의 경보가 울리고 있고 규칙이 풀림도 알린다
- **WHEN** 계획을 지운다
- **THEN** 다음 평가에서 경보가 없어지고 풀림을 `The recovery plan was deleted.`로 알린다

#### Scenario: 틀린 계획 거르기

- **WHEN** 규칙의 `plans`에 이름 모양이 틀린 `Bad`나 이름 257개를 적는다
- **THEN** 규칙이 검사를 지나지 못한다. 이름은 256개까지다

### Requirement: CLI는 파일이나 옵션으로 계획을 쓴다

CLI는 `dr plan create`에서 `-f` 파일(YAML·JSON, `-`이면 표준 입력)이나 `--source`·`--pool`·`--group`을 받아 계획을 만들고, `dr plan set`에서 파일의 계획을 `If-Match`와 함께 통째로 보내고, `dr plan delete`로
지워야 한다(SHALL).

#### Scenario: 옵션으로 만든다

- **WHEN** `dr plan create web --source prod --pool local --group db=db1,db2 --group app=a1 --folder /dr`를 친다
- **THEN** 그룹 `db`, `app` 차례의 VM 이름만 담아 보내고 나머지는 서버의 기본값에 맡긴다
- **AND** `dr-plan web created (3 VMs)`처럼 답의 계획에 든 VM 수를 찍고 답의 `warnings`마다 `warning: …` 한 줄을 찍는다

#### Scenario: 파일과 옵션을 섞는다

- **WHEN** `-f`와 `--source`를 함께 주거나, 파일 없이 `--group`을 빼고 부른다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 파일에 판이 없다

- **WHEN** spec만 적은 파일로 `dr plan set web -f spec.json`을 친다
- **THEN** 지금 계획을 읽어 그 `revision`을 `If-Match`로, 그 `labels`를 본문에 담아 보낸다

#### Scenario: 파일에 판이 있다

- **WHEN** `revision`과 `labels`가 모두 있는 파일(레이블이 있는 계획의 `dr plan get web -o json` 출력을 고친 것)로 `dr plan set`을 친다
- **THEN** 지금 계획을 읽지 않고 파일의 `revision`과 `labels`로 보낸다
- **AND** 레이블이 없는 계획의 출력에는 `labels` 칸이 없으므로, 그 파일이면 지금 계획을 읽어 레이블을 가져오고 `If-Match`는 파일의 `revision`이다

### Requirement: CLI는 계획과 보고를 표로 보인다

CLI는 `dr plan list`에서 계획마다 VM 수와 RPO를 지키는 수를, `dr plan get`에서 비지 않은 맵과 그룹·VM 표를, `dr report`에서 VM마다의 복구 지점·나이·상태와
장애 조치 준비의 문제, 최근 시험, 지난 장애 조치를 보여야 한다(SHALL).

#### Scenario: 목록의 한 줄

- **GIVEN** VM 셋 가운데 둘이 RPO를 지키고, 마지막 시험이 RTO 300초에 `partial`로 끝난 계획 `web`이 있다
- **WHEN** `dr plan list`를 친다
- **THEN** `web prod 3 2/3 5m (partial) idle`의 차례로 칸이 찬다
- **AND** 아직 세지 않은 계획의 `RPO-OK`는 `-`이고 도는 실행이 있으면 `STATE`는 `running`이다

#### Scenario: 맵 줄

- **WHEN** `networks`와 `gpu_pools`만 있는 계획을 `dr plan get`으로 본다
- **THEN** `networks: lan=dr-lan`과 `gpu pools: a100=h100` 줄이 있고 `test networks` 줄은 없다

#### Scenario: 보고의 상태 칸

- **WHEN** `dr report web-tier`를 친다
- **THEN** 상태 칸은 `ok`, `over RPO`, `no recovery point`, `newest copy failed verification` 가운데 하나다
- **AND** `--point-in-time`에 RFC 3339 시각을 주면 그 시각의 유닉스 초를 `point_in_time`으로 보낸다

#### Scenario: 보고의 나머지 줄

- **GIVEN** `web1`의 네트워크 `lan`이 이 클러스터에 없고, 끝난 시험 `web-test-1`은 RTO 300초에 `partial`, 재해 장애 조치 `web-failover-9`는 RTO 4000초에 성공했다
- **WHEN** `dr report web`을 친다
- **THEN** 표 뒤에 `failover not ready: web1: network lan missing`이 있고, 시험 표의 RTO는 성공하지 않은 시험이라 `>=5m`이다
- **AND** 끝에 `last failover: web-failover-9 (failover-disaster) succeeded, RTO 66m`이 있고, 도는 실행이 있으면 `running:` 줄이 이어진다
- **AND** 운영 쪽에서 아직 멈추지 않은 VM이 있으면 그 이름과 `dr fence-source`를 알리는 `warning:` 줄이 있다

### Requirement: 웹은 쓸 수 없는 사람과 섞인 판에서 계획을 고치지 못하게 한다

웹의 `/dr-plans`, `/dr-plans/:name`, `/dr-plans/-new` 화면은 루트의 `cluster.admin`이 없거나 `dr-plans`를 알리지 않은 노드가 있으면 새 계획과 저장을 주지 않아야 한다(SHALL).

#### Scenario: viewer

- **WHEN** viewer가 목록과 계획 화면을 연다
- **THEN** 계획과 보호 상태는 보이고 새 계획 단추, 저장 단추, 그룹을 옮기는 단추는 없다

#### Scenario: 모르는 노드가 있다

- **GIVEN** `node-b`가 `dr-plans`를 알리지 않는다
- **WHEN** 관리자가 화면을 연다
- **THEN** `node-b`가 DR 계획을 지원하지 않는다고 알리고, 목록에는 새 계획 단추가, 계획 탭에는 저장 단추가 없으며 작성기는 만들기를 보내지 않는다

### Requirement: 웹은 상태만 바뀐 어긋남이면 새 판으로 다시 저장한다

웹의 계획 화면은 저장이 `revision_mismatch`로 거절되면 계획을 다시 읽어, spec이 편집을 시작한 때와 같으면 새 판으로 한 번 더 보내고 다르면 덮어쓸지 다시 읽을지 묻게 해야 한다(SHALL).

#### Scenario: 보호 상태만 바뀌었다

- **GIVEN** 판 4를 고치는 동안 보호 상태가 쓰여 판이 7이 됐고 spec은 그대로다
- **WHEN** 저장한다
- **THEN** 판 4로 보낸 뒤 판 7로 다시 보내 저장되고 충돌을 알리지 않는다

#### Scenario: 다른 사람이 spec을 바꿨다

- **GIVEN** 다른 사람이 RPO 목표를 바꿔 판이 9가 됐다
- **WHEN** 저장한다
- **THEN** 먼저 바뀌었다고 알리고 고친 초안을 그대로 둔 채 덮어쓰기와 다시 읽기를 준다
- **AND** 덮어쓰기를 고르면 판 9로 보내고, 다시 읽기를 고르면 고친 것을 버린다

#### Scenario: 탭을 떠났다 온다

- **WHEN** 저장하지 않고 개요 탭에 갔다 온다
- **THEN** 고친 초안이 남아 있다

### Requirement: 웹의 목록과 개요는 보호 상태와 장애 조치 준비를 보인다

웹은 `/dr-plans` 목록에서 계획마다 RPO를 지키는 VM 수·마지막 시험의 결과와 RTO·도는 실행을, `/dr-plans/:name`의 개요에서 보고로 VM마다 복구 지점·나이·상태·장애 조치
준비와 최근 시험·지난 장애 조치를 보여야 한다(SHALL).

#### Scenario: 목록의 한 줄

- **GIVEN** 원천이 `prod`이고 VM 셋 가운데 둘이 RPO를 지키며, 마지막 시험이 RTO 754초에 성공했고 실행이 도는 계획 `web-tier`가 있다
- **WHEN** 목록을 연다
- **THEN** 그 줄에 `prod`, `3`, 막대와 `2/3 within RPO`, `Succeeded`와 `RTO 12m 34s`가 있고, 도는 실행은 `/dr-runs/<id>`로 잇는다
- **AND** 아직 시험하지 않은 계획은 시험한 적이 없다고 적는다

#### Scenario: 개요의 보호 표

- **GIVEN** `db1`은 한 시간 전 사본 `db1-copy`가 있고 `web2`는 사본이 없다
- **WHEN** 계획 화면을 연다
- **THEN** `db1`의 줄에 `db1-copy`, `1h 0m`, `Within RPO`가, `web2`의 줄에 `No recovery point`가 있다
- **AND** 최근 시험 표의 줄은 그 실행 화면으로 잇고 실패한 VM의 이름을 보인다

#### Scenario: 준비되지 않은 VM

- **GIVEN** 보고에서 `web1`의 `issues`가 `network` `lan`과 `pool` `fast`이고, 마지막 시험의 `readiness_issues`가 1이다
- **WHEN** 개요를 연다
- **THEN** `web1`의 준비 칸에 `network lan missing`과 `pool fast missing`이, 표 위에 `1 VM not ready for failover`가 있다
- **AND** 마지막 시험이 준비되지 않은 VM 하나를 찾았다고 알리고 그 시험 실행으로 잇는다

### Requirement: 웹의 VM 고르기는 원격의 VM과 그 원격의 사본을 후보로 보인다

웹은 그룹에 VM을 넣을 때 계획의 원격에 있는 VM과 이 클러스터에 있는 그 원격(CA 지문)의 `ready` 사본의 원본 VM을 합치고, 이미 그 계획에 든 VM을 뺀 후보를 이름 순으로 보여야
한다(SHALL).

#### Scenario: 원격과 사본을 합친다

- **GIVEN** 원격에 `web1`과 `db1`이 있고, 이 클러스터에 그 원격의 `db1` 사본 둘과 `old` 사본, 다른 클러스터의 `other` 사본, `failed`인 `broken` 사본이 있다
- **WHEN** 후보를 센다
- **THEN** 후보는 `db1`, `old`, `web1` 차례이고 `db1`에는 더 새 사본의 시각이 붙으며, `other`와 `broken`은 없다

#### Scenario: 이미 계획에 든 VM

- **GIVEN** 계획에 `web1`이 있다
- **WHEN** 그룹 `db`에 VM을 더하는 창을 연다
- **THEN** 원격에만 있는 `app1`과 사본만 있는 `db9`는 고를 수 있고 `web1`은 없다

#### Scenario: 원격의 목록을 읽지 못한다

- **WHEN** 원격에 닿지 않아 VM 목록을 읽지 못한다
- **THEN** 읽지 못한 까닭을 알리고 이 클러스터에 있는 사본의 VM만 후보로 보인다

### Requirement: 웹은 검사를 지난 계획만 보내고 비슷한 계획은 VM을 비운다

웹의 새 계획 작성기와 계획 탭은 VM이 없는 그룹이나 반만 찬 맵 줄처럼 형식이 틀린 칸이 있으면 요청을 보내지 않고 그 칸을 보이며, 있는 계획과 비슷하게 만들 때는 그룹의 꼴과
네트워크·보안 그룹·시험 네트워크 맵은 베끼고 VM은 비워야 한다(SHALL).

#### Scenario: 기본값

- **GIVEN** 등록된 원격이 `prod` 하나뿐이다
- **WHEN** 작성기를 연다
- **THEN** 원천은 `prod`, 이름은 `prod-dr`, 복원 풀은 여유가 가장 큰 풀이다

#### Scenario: 빈 그룹

- **WHEN** 그룹에 VM을 넣지 않고 만들기를 누른다
- **THEN** 요청을 보내지 않고 그 그룹의 창을 열어 VM을 하나 이상 넣으라고 한다

#### Scenario: 비슷하게 만들기

- **WHEN** 목록의 `web-tier`에서 비슷하게 만들기를 고른다
- **THEN** 작성기는 `web-tier`의 그룹을 VM 없이 연다. VM은 한 계획에만 들 수 있기 때문이다
- **AND** 이름은 `web-tier-2`이고 복원 풀과 네트워크 맵 `lan → dr-lan`은 그대로다

#### Scenario: 반만 찬 맵 줄과 시험망 경고

- **GIVEN** 계획 탭에서 시험 네트워크 맵의 첫 줄은 장애 조치도 쓰는 `dr-lan`을 대상으로 하고 둘째 줄은 원본 이름만 있다
- **WHEN** 저장을 누른다
- **THEN** 요청을 보내지 않고 둘째 줄에 두 이름을 모두 채우거나 줄을 지우라고 한다. 첫 줄에는 장애 조치도 이 네트워크를 쓴다는 경고만 있다
- **AND** 둘째 줄을 지우면 저장된다. 라우터가 붙은 네트워크, 공급자 네트워크, 브리지 네트워크가 대상이어도 경고만 한다

#### Scenario: 그룹의 차례

- **GIVEN** 작성기에 그룹 `group-1`, `db`가 차례로 있다
- **WHEN** 차례 창에서 `db`를 위로 옮기고 만든다
- **THEN** 보낸 `groups`는 `db`, `group-1` 차례다. 차례 창은 그룹이 둘 이상일 때만 있다

#### Scenario: 새로 고침과 떠나기

- **GIVEN** 작성기에서 이름을 `app`으로 고쳤다
- **WHEN** 같은 탭에서 새로 고친다
- **THEN** 이름 `app`인 초안이 이어진다
- **AND** 다른 화면으로 가려 하면 버릴지 묻고, 버리면 다음에 여는 작성기는 기본값으로 시작한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 읽기는 cluster.read, 바꾸기는 cluster.admin이 있어야 한다 | `crates/orbivisor-api/src/dr/mod.rs::create_plan` `crates/orbivisor-api/src/dr/mod.rs::plan_report` `crates/orbivisor-api/src/resources.rs::list_dr_plans` | `crates/orbivisor-api/tests/dr.rs::admins_manage_plans_and_viewers_read_them` | 시험 |
| 모든 노드가 기능을 알릴 때만 계획을 바꾼다 | `crates/orbivisor-api/src/dr/mod.rs::create_plan` `crates/orbivisor-api/src/dr/mod.rs::update_plan` `crates/orbivisor-api/src/dr/mod.rs::delete_plan` `crates/orbivisor-types/src/node.rs::DR_PLANS` | `crates/orbivisor-api/tests/dr.rs::plans_are_checked` `crates/orbivisor-api/tests/alerts.rs::dr_rules_wait_for_dr_plans` | 시험 |
| 그룹과 VM의 수·이름·시간이 범위 안이어야 한다 | `crates/orbivisor-types/src/dr.rs::validate` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-types/src/dr/tests.rs::plan_validation_errors` `crates/orbivisor-api/tests/dr.rs::plans_are_checked` | 시험 |
| 적지 않은 칸은 정한 기본값이고 모르는 칸은 받지 않는다 | `crates/orbivisor-types/src/dr.rs::RecoveryPlanSpec` `crates/orbivisor-types/src/dr.rs::DrGroup` | `crates/orbivisor-types/src/dr/tests.rs::plan_round_trips_with_defaults` | 시험 |
| NIC마다 주소 체계 하나에 규칙 하나만 둔다 | `crates/orbivisor-types/src/dr.rs::validate_ip_rules` | `crates/orbivisor-types/src/dr/tests.rs::ip_rule_validation` | 시험 |
| 운영 클러스터가 원격으로 등록돼 있어야 한다 | `crates/orbivisor-api/src/dr/mod.rs::check_plan` `crates/orbivisor-types/src/dr.rs::ERR_SOURCE_MISSING` | `crates/orbivisor-api/tests/dr.rs::plans_are_checked` | 시험 |
| 계획이 가리키는 이 클러스터의 자원이 있어야 한다 | `crates/orbivisor-api/src/dr/mod.rs::check_plan` | `crates/orbivisor-api/tests/dr.rs::plans_are_checked` | 시험 |
| 한 VM은 한 계획에만 넣는다 | `crates/orbivisor-api/src/dr/mod.rs::check_plan` `crates/orbivisor-types/src/dr.rs::ERR_VM_IN_OTHER_PLAN` `crates/orbivisor-types/src/remote.rs::identity` | `crates/orbivisor-api/tests/dr.rs::plans_are_checked` | 시험 |
| 만든 계획의 답에는 첫 보호 상태가 있다 | `crates/orbivisor-api/src/dr/mod.rs::first_status` `crates/orbivisor-api/src/dr/mod.rs::create_plan` | `crates/orbivisor-api/tests/dr.rs::admins_manage_plans_and_viewers_read_them` | 시험 |
| 바꾸기는 계획을 통째로 바꾸고 판을 맞춰 본다 | `crates/orbivisor-api/src/dr/mod.rs::update_plan` | `crates/orbivisor-api/tests/dr.rs::admins_manage_plans_and_viewers_read_them` | 시험 |
| 계획을 지켜보는 경보가 없으면 만들기와 바꾸기의 답이 알린다 | `crates/orbivisor-api/src/dr/mod.rs::alert_warnings` `crates/orbivisor-types/src/alert.rs::applies_to_plan` | `crates/orbivisor-api/tests/dr.rs::plan_writes_warn_when_dr_alerts_are_missing` | 시험 |
| 이전 출처 레이블은 서버만 단다 | `crates/orbivisor-api/src/resources.rs::MigratedFromQuery` `crates/orbivisor-api/src/dr/mod.rs::create_plan` `crates/orbivisor-types/src/resource.rs::keep_migrated_from` | `crates/orbivisor-api/tests/dr.rs::a_migration_plan_gets_the_migrated_from_label_from_the_server` | 시험 |
| 도는 실행이나 남은 시험이 있는 계획은 지우지 않는다 | `crates/orbivisor-api/src/dr/mod.rs::delete_plan` `crates/orbivisor-api/src/dr/mod.rs::leftovers` | `crates/orbivisor-api/tests/dr.rs::plans_with_test_leftovers_are_not_deleted` `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` | 시험 |
| 계획을 지우면 그 실행 기록도 지운다 | `crates/orbivisor-api/src/dr/mod.rs::delete_plan` `crates/orbivisor-api/src/dr/mod.rs::delete_run` | `crates/orbivisor-api/tests/dr.rs::the_report_and_run_records_show_tests_and_failovers` `crates/orbivisor-api/tests/dr.rs::admins_manage_plans_and_viewers_read_them` | 시험 |
| 복구 지점은 운영 클러스터에서 온 가장 새 준비된 사본이다 | `crates/orbivisor-types/src/dr.rs::points` `crates/orbivisor-types/src/dr.rs::from_source` `crates/orbivisor-api/src/dr/protection.rs::source_ca` `crates/orbivisor-types/src/remote.rs::identity` | `crates/orbivisor-types/src/dr/tests.rs::protection_picks_newest_ready_copy_from_the_source` `crates/orbivisor-api/tests/dr.rs::the_leader_recounts_protection_when_copies_change_and_writes_only_changes` | 시험 |
| 증분 사본은 체인이 모두 준비돼 있을 때만 복구 지점이다 | `crates/orbivisor-types/src/dr.rs::chain_ready` | `crates/orbivisor-types/src/dr/tests.rs::incremental_copies_need_a_ready_chain` | 시험 |
| 검증에 실패한 사본은 쓰지 않고 까닭을 남긴다 | `crates/orbivisor-types/src/dr.rs::chain_verify_failed` `crates/orbivisor-types/src/dr.rs::newest_verify_failed` | `crates/orbivisor-types/src/dr/tests.rs::protection_flags_a_newest_copy_that_failed_verification` | 시험 |
| 복구 지점이 RPO 목표보다 오래되면 보호하지 못한 것이다 | `crates/orbivisor-types/src/dr.rs::protection_at` | `crates/orbivisor-types/src/dr/tests.rs::protection_picks_newest_ready_copy_from_the_source` | 시험 |
| 리더가 보호 상태를 다시 세고 바뀐 것만 쓴다 | `crates/orbivisor-api/src/dr/protection.rs::run` `crates/orbivisor-api/src/dr/protection.rs::DrProtectionConfig` `crates/orbivisor-api/src/dr/protection.rs::recount` | `crates/orbivisor-api/tests/dr.rs::the_leader_recounts_protection_when_copies_change_and_writes_only_changes` | 시험 |
| 보고는 지금이나 고른 시점의 보호 상태를 다시 센다 | `crates/orbivisor-api/src/dr/mod.rs::plan_report` `crates/orbivisor-types/src/dr.rs::protection_at` | `crates/orbivisor-api/tests/dr.rs::the_report_and_run_records_show_tests_and_failovers` `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` | 시험 |
| 보고는 최근 시험과 장애 조치를 함께 보인다 | `crates/orbivisor-api/src/dr/mod.rs::plan_report` `crates/orbivisor-api/src/dr/mod.rs::summary` | `crates/orbivisor-api/tests/dr.rs::the_report_and_run_records_show_tests_and_failovers` | 시험 |
| 보고는 장애 조치가 쓸 자원이 이 클러스터에 있는지 본다 | `crates/orbivisor-types/src/dr.rs::vm_readiness` `crates/orbivisor-types/src/dr.rs::failover_readiness_at` `crates/orbivisor-api/src/dr/mod.rs::inventory` | `crates/orbivisor-api/tests/dr.rs::failover_readiness_checks_gpu_pools` `crates/orbivisor-types/src/dr/tests.rs::failover_readiness_checks_maps_pools_and_nodes` `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` | 시험 |
| 보호하지 못한 VM이 있는 계획마다 경보 하나가 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::rpo_findings` `crates/orbivisor-api/src/alerts/engine.rs::subject_rule` `crates/orbivisor-types/src/dr.rs::rpo_summary` `crates/orbivisor-types/src/alert.rs::DrRpoExceeded` | `crates/orbivisor-api/tests/alerts.rs::dr_rpo_alerts_fire_per_plan_and_resolve` `crates/orbivisor-api/tests/alerts.rs::unprotected_vms_alert_even_without_an_rpo_target` `crates/orbivisor-types/src/dr/tests.rs::rpo_summary_names_the_bad_vms` `crates/orbivisor-types/src/dr/tests.rs::protection_flags_a_newest_copy_that_failed_verification` `crates/orbivisor-types/src/alert.rs::dr_conditions` | 시험 |
| CLI는 파일이나 옵션으로 계획을 쓴다 | `crates/orbivisorctl/src/dr.rs::plan` `crates/orbivisorctl/src/dr.rs::plan_parts` `crates/orbivisorctl/src/dr.rs::CreateArgs` | `crates/orbivisorctl/src/dr.rs::create_sends_the_plan` `crates/orbivisorctl/src/dr.rs::set_puts_the_whole_plan_with_if_match` `crates/orbivisorctl/src/dr.rs::parses_flags_and_requires_what_is_needed` | 시험 |
| CLI는 계획과 보고를 표로 보인다 | `crates/orbivisorctl/src/dr.rs::plan_row` `crates/orbivisorctl/src/dr.rs::plan_view` `crates/orbivisorctl/src/dr.rs::report_view` `crates/orbivisorctl/src/dr.rs::readiness_lines` | `crates/orbivisorctl/src/dr.rs::list_runs_and_report_are_tables` `crates/orbivisorctl/src/dr.rs::durations_and_rows` `crates/orbivisorctl/src/dr.rs::plan_view_shows_the_maps` | 시험 |
| 웹은 쓸 수 없는 사람과 섞인 판에서 계획을 고치지 못하게 한다 | `web/src/dr/PlansPage.tsx::PlansPage` `web/src/dr/PlanPage.tsx::PlanView` `web/src/dr/create/plan.tsx::planProblems` | `web/src/dr/PlansPage.test.tsx` `web/src/dr/PlanPage.test.tsx` | 시험 |
| 웹은 상태만 바뀐 어긋남이면 새 판으로 다시 저장한다 | `web/src/dr/PlanPage.tsx::EditPlan` `web/src/dr/model.ts::sameSpec` | `web/src/dr/PlanPage.test.tsx` | 시험 |
| 웹의 목록과 개요는 보호 상태와 장애 조치 준비를 보인다 | `web/src/dr/PlansPage.tsx::PlansPage` `web/src/dr/PlanPage.tsx::Overview` `web/src/dr/parts.tsx::ReadinessCell` | `web/src/dr/PlansPage.test.tsx` `web/src/dr/PlanPage.test.tsx` | 시험 |
| 웹의 VM 고르기는 원격의 VM과 그 원격의 사본을 후보로 보인다 | `web/src/dr/model.ts::candidates` `web/src/dr/VmPickerDialog.tsx::VmPickerDialog` `web/src/dr/create/plan.tsx::VmAdder` | `web/src/dr/model.test.ts` `web/src/dr/PlanPage.test.tsx` | 시험 |
| 웹은 검사를 지난 계획만 보내고 비슷한 계획은 VM을 비운다 | `web/src/dr/create/plan.tsx::initialPlan` `web/src/dr/create/plan.tsx::planFrom` `web/src/dr/create/plan.tsx::OrderPicker` `web/src/dr/create/PlanCreate.tsx::readPageDraft` `web/src/dr/model.ts::validate` `web/src/dr/model.ts::testNetworkIssues` | `web/src/dr/PlanPage.test.tsx` `web/src/dr/model.test.ts` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-27-dr-orchestration-design.md`와 계획 76이 계획·보호 상태·보고·경보·CLI·웹과 기능 `dr-plans`를 만들었다. 검증 실패 까닭, 장애 조치 준비, 한 VM 한 계획,
    `point_in_time` 보고는 계획 76의 두 차례 리뷰에서 더해졌다.
  - 계획 79가 만들기·바꾸기 답의 `warnings`를, 계획 94(94-5)가 `gpu_pools`와 준비 문제 `gpu-pool`을, 만들기 개편 CX-11(`docs/superpowers/plans/2026-12-06-create-ux.md`)이 새 계획 작성기를,
    계획 80이 이전 출처 레이블을 서버가 달게 하는 것을 더했다.
- **실기 확인**: 계획 76은 2026-11-28 실험실에서 복제한 사본으로 계획 `lab-app`의 보호 상태가 RPO를 지키는 것을 보았다고 적었다. 이 capability의 동작을 실기로 확인하지 못했다고 적은 문서는 읽은 범위에서
  찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` "보호 상태와 RPO 경보" — 경보 본문의 예가 `web2 2d`다 — 경보 문구는 시간까지만 써 이틀이면 `48h`다(`crates/orbivisor-types/src/dr.rs::short_secs`). `2d`는 CLI `dr report`의 꼴이다.
  - `docs/guide/backup.md` "설정·권한·기능·오류" — 모든 온라인 노드가 기능 `dr-plans`를 알아야 한다 — 코드는 등록된 모든 노드를 보므로 꺼진 노드가 알리지 않은 채 남아 있어도 막는다
    (`crates/orbivisor-api/src/cluster.rs::missing_feature`). 설계 §3 끝과 `docs/architecture.md`의 "섞인 판"도 같은 말을 한다.
  - 설계 §3.1 — 읽기 권한은 `dr.read` — 코드는 루트의 `cluster.read`다(안내서는 코드와 같다).
  - 설계 §3.1 — 사본의 `origin.cluster`(원격의 `cluster_name`)와 CA 지문으로 맞춘다 — 서버는 `origin.ca_fingerprint`와 원격의 `identity()`를 대조한다. `D-797`과 `Q-1950`에 각각 서버의 판단 기준과 웹의 예외를 기록했다.
  - 설계 §3.1 — `ip`의 NIC 범위는 복원 때 확인하고 경고한다 — 코드는 0~15 밖이면 계획을 400으로 거절하고, 되살린 VM에 그 NIC가 있는지만 복원 때 본다.
  - `docs/guide/backup.md` "시험 장애 조치"의 장애 조치 준비 — `issues`의 종류를 `recovery-point`, `network`, `security-group`, `pool`, `node` 다섯으로 적는다 — 코드에는 `gpu-pool`도 있다
    (`crates/orbivisor-types/src/dr.rs::ReadinessKind`). `docs/guide/gpu.md`는 적었다.
  - `docs/guide/backup.md` "계획 만들기" — 계획 파일의 예와 맵·검사 설명에 `gpu_pools`가 없다 — 코드는 이 맵을 받아 준비 보고에 쓴다(`crates/orbivisor-types/src/dr.rs::RecoveryPlanSpec`). `docs/guide/gpu.md`에만
    있다.
  - 설계 §3.5 — `dr report <plan> [--json]` — CLI의 공통 옵션 `-o json`이다.
  - `docs/guide/web-ui.md` "DR 화면" — 저장이 어긋나면 "다시 읽기" — 상태만 바뀌었으면 스스로 다시 저장하고, spec이 바뀌었으면 덮어쓰기도 준다.
  - `crates/orbivisor-types/src/alert.rs`의 `DrRpoExceeded` 주석(계약 목록의 설명) — 복구 지점이 없거나 목표보다 오래된 VM — 가장 새 사본이 검증에 실패한 VM도 울린다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 읽기는 cluster.read, 바꾸기는 cluster.admin이 있어야 한다: "폴더에만 역할이 있다".
  - 모든 노드가 기능을 알릴 때만 계획을 바꾼다: 지우기의 409(시험은 만들기·바꾸기와 시험 시작만 본다), 본문을 해석하지 못하면 400인 것.
  - 그룹과 VM의 수·이름·시간이 범위 안이어야 한다: "계획의 이름"(시험은 섞인 판에서 `Bad Name!`이 409인 것만 본다).
  - NIC마다 주소 체계 하나에 규칙 하나만 둔다: 메시지 앞에 붙는 VM과 규칙의 자리(시험은 까닭만 본다).
  - 운영 클러스터가 원격으로 등록돼 있어야 한다: "원격에 닿지 않는다"는 시험의 원격이 닿지 않는 주소라 곁으로만 드러난다.
  - 계획이 가리키는 이 클러스터의 자원이 있어야 한다: "없는 폴더"와 `source_backup_pool`. 메시지가 없는 이름을 말하는 것.
  - 한 VM은 한 계획에만 넣는다: "원격의 이름이 다르다".
  - 만든 계획의 답에는 첫 보호 상태가 있다: 감사 로그의 설명.
  - 바꾸기는 계획을 통째로 바꾸고 판을 맞춰 본다: "도는 실행", 보호 상태를 쓰면 판이 오르는 것, "새로 넣은 VM의 보호 상태", 감사 로그의 설명.
  - 계획을 지켜보는 경보가 없으면 만들기와 바꾸기의 답이 알린다: "웹이 알린다".
  - 도는 실행이나 남은 시험이 있는 계획은 지우지 않는다: 메시지에 남은 이름이 드는 것, 거품 네트워크만 남은 경우, "낡은 판으로 지운다", 도는 실행이 있을 때 막힌 웹 단추.
  - 계획을 지우면 그 실행 기록도 지운다: "되살린 VM", 감사 로그의 설명.
  - 복구 지점이 RPO 목표보다 오래되면 보호하지 못한 것이다: "오래됐고 검증도 실패했다"(시험의 앞 사본은 목표 안이다).
  - 리더가 보호 상태를 다시 세고 바뀐 것만 쓴다: 간격 5초와 60초(시험은 짧은 간격을 준다).
  - 보고는 지금이나 고른 시점의 보호 상태를 다시 센다: "준비도 그 시점으로 센다", "원격이 지워진 계획의 보고"(시험은 저장된 보호 상태가 `no-recovery-point`가 되는 것만 본다).
  - 보고는 최근 시험과 장애 조치를 함께 보인다: 도는 실행이 `running`에, 남은 것이 `leftovers`에 담기는 것, "운영 쪽에서 아직 멈추지 않은 VM"(시험은 목록이 비면 칸이 없는 것만 본다).
  - 보고는 장애 조치가 쓸 자원이 이 클러스터에 있는지 본다: `pool` 문제, "만든 뒤 대상이 없어졌다".
  - 보호하지 못한 VM이 있는 계획마다 경보 하나가 울린다: "울리는 동안 계획을 지운다".
  - CLI는 파일이나 옵션으로 계획을 쓴다: 레이블이 없는 파일의 `dr plan set`, `dr plan delete`, `-f -`. 만들기 시험의 가짜 서버는 VM 둘짜리 답을 주어 `(2 VMs)`를 단언한다.
  - CLI는 계획과 보고를 표로 보인다: "보고의 상태 칸"의 `newest copy failed verification`과 `--point-in-time`, "보고의 나머지 줄"의 준비 문제·`running:`·`warning:` 줄.
  - 웹의 목록과 개요는 보호 상태와 장애 조치 준비를 보인다: 시험한 적이 없는 계획의 글.
  - 웹의 VM 고르기는 원격의 VM과 그 원격의 사본을 후보로 보인다: 원격의 목록을 읽지 못한 까닭을 알리는 것(후보가 사본만인 것은 시험이 있다).
- **확인하지 못한 것**: 위트니스 노드를 VM의 `node`로 적은 계획은 받아지는데, 그 VM을 되살릴 때 어떻게 되는지는 따라가지 않았다(되살리기는 `dr-runs` `dr-failover`).
- **다루지 않는 것**:
  - 시험·뒷정리·취소와 실행 기록, `status.last_test`·`status.run`을 쓰는 것, 경보 `dr_run_failed`, 설정 `dr_max_parallel`(`cluster-settings`가
    이 capability로 넘겼지만 지도에서는 `dr-runs`가 가졌다), 시험 때 격리망 검사와 거품 — `dr-runs`
  - 장애 조치·되돌리기·다시 보호·운영 쪽 막기, `status.source_fence_pending`을 쓰는 것, 경보 `dr_source_returned` — `dr-failover`
  - 사본 받기와 보내기, 받은 사본의 출처 기록 — `backup-copies`. 읽기 전용 저장소에서 가져온 백업 — `backup-store-dr`. 검증 — `backup-store-upkeep`, `incremental-backups`. 의심 판정 — `backup-suspicion`
  - 기밀 VM의 복원과 표시 — `confidential-vm`, 복원 요청의 맵 — `backup-restore`, 원격의 등록과 지우기 — `remotes`
  - 경보 규칙의 공통 동작 — `alert-rules`, 알림 — `alerts`, DR 경보 묶음 만들기(`alert rule add-dr-defaults`) — `alert-defaults`, 권한 계산 — `permissions`, 감사 — `audit-recording`, 목록의 사건 흐름 — `watch-stream`
  - 이전 마법사 화면(`/migrations/-new`) — `vmware-migration`
  - 웹 계획 화면의 시험·뒷정리·취소 단추와 시험 창, 실행 기록 탭, 시험 실행이 적는 `failover_readiness` — `dr-runs`. 장애 조치 창, 다시 보호·막기·비우기 단추와 띠 — `dr-failover`
  - 선언형 매니페스트와 Terraform에는 복구 계획의 종류나 자원이 없다(계약 목록의 `recovery-plan`).
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - `Q-1950`. CA 교체 뒤 서버가 고정 식별자로 선택한 사본이 웹 후보에서 빠질 수 있다. `web/src/dr/VmPickerDialog.tsx`와 `web/src/dr/create/plan.tsx`는 `web/src/dr/model.ts::candidates`에 현재 CA 지문을 준다. 원격 VM 목록에도 없는 경우에 실제로 후보에서 빠지는지는 확인하지 않았다.
  - 이 capability의 오류 코드 `dr_source_missing`, `dr_vm_in_other_plan`, `dr_run_active`, `dr_cleanup_required`는 상수로 정의돼 계약 목록 `contracts/error-codes.tsv`에 없다 — 대장 `Q-676`.
  - 결함 의심: 웹에서 계획을 저장하면 `gpu_pools`가 지워진다. 지금 동작 — 편집 초안에 GPU 풀 맵이 없어, API나 CLI로 넣은 `gpu_pools`가 있는 계획을 계획 탭에서 저장하면 본문에서 빠지고 통째로 바뀌므로
    맵이 없어진다. 비슷하게 만들기에서도 빠진다. 의심하는 까닭 — `docs/guide/gpu.md`는 이 칸을 API로 둔다고 하고, 웹이 모르는 칸을 버린다고 알리지 않는다. 앵커 — `web/src/dr/model.ts::toDraft`,
    `web/src/dr/model.ts::toSpec`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 다시 보내는 RPO 경보의 나이가 멈춘 값이다. 지금 동작 — 그 계획의 어느 VM도 복구 지점·`ok`·까닭이 바뀌지 않는 동안 저장된 나이가 그대로라, 규칙의 `repeat_secs`마다 다시 보내는 알림에
    처음의 나이가 적힌다. 처음 알림은 그때 센 나이이고, 한 VM이라도 바뀌면 모든 VM의 나이를 새로 쓴다. 의심하는 까닭 — 나이만 바뀐 것을 쓰지 않는 것은 안내서가 적은 의도지만, 다시 보내는 문구에
    미치는 결과는 적은 곳이 없다. 앵커 — `crates/orbivisor-api/src/dr/protection.rs::recount`, `crates/orbivisor-api/src/alerts/engine.rs::rpo_findings`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 조건 묶음으로 지켜보는 계획에도 경보 규칙이 없다고 알린다. 지금 동작 — 켠 규칙이 묶음(`any`·`all`) 안에서만 `dr_rpo_exceeded`나 `dr_source_returned`를 쓰면, 그 규칙이 이 계획을 지켜봐도
    만들기·바꾸기의 `warnings`에 그 조건이 든다. 의심하는 까닭 — 묶음은 이 두 조건을 받아 평가하는데 경고는 맨 위 조건의 종류만 견준다. 앵커 — `crates/orbivisor-api/src/dr/mod.rs::alert_warnings`,
    `crates/orbivisor-types/src/alert.rs::plans`, `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf`. 코드로만 확인, 재현하지 않음.
  - 의문: 재해 장애 조치 뒤 운영 쪽에서 아직 멈추지 않은 VM(`status.source_fence_pending`)이 있어도 계획을 지울 수 있고, 지우면 그 목록과 `dr_source_returned` 경보의 근거가 함께 없어진다. 안내서의 지우기
    조건에도 이 경우가 없다. 앵커 — `crates/orbivisor-api/src/dr/mod.rs::delete_plan`.
  - 의문: 한 VM 한 계획은 만들기·바꾸기 때 읽어서만 견준다. 상태 머신에는 이 규칙이 없어 동시에 만든 두 계획은 둘 다 받을 수 있고, 다른 계획의 원격이 지워져 있으면 견주지 않으므로 그 원격을 다시 등록하면
    두 계획이 같은 VM을 갖는다. 앵커 — `crates/orbivisor-api/src/dr/mod.rs::check_plan`.
  - 의문: 복구 지점 고르기는 의심 판정과 부팅 검증의 실패를 보지 않는다. 사본에 의심 판정이 실리지 않는 것(대장 `Q-955`)과 검증·부팅 실패 백업의 다룸(대장 `Q-958`)을 정할 때 함께 볼 일이다. 앵커 —
    `crates/orbivisor-types/src/dr.rs::points`.
  - 의문: 계획을 지운 뒤 실행 기록을 지우지 못하면 로그만 남고, 남은 기록을 치우는 곳이 없다. 실행 기록을 지우는 곳은 계획 지우기와 새 실행을 시작할 때의 정리뿐인데 지운 계획은 새 실행을 시작하지 못한다.
    앵커 — `crates/orbivisor-api/src/dr/mod.rs::delete_run`.
  - 의문: `gpu_pools`는 이름 모양도, 대상이 이 클러스터에 있는지도 보지 않고 받는다. 다른 맵 셋은 저장할 때 둘 다 본다. 틀린 대상은 복구 지점이 그 GPU 풀을 쓸 때 준비 보고의 `gpu-pool`로만 드러난다. 의도를
    적은 문서를 찾지 못했다(`docs/guide/gpu.md`의 "계획 확인"은 계획된 이전의 사전 검사다). 앵커 — `crates/orbivisor-types/src/dr.rs::validate`, `crates/orbivisor-api/src/dr/mod.rs::check_plan`.
  - 의문: 장애 조치 준비는 이름이 있는지만 본다. 노드가 꺼져 있거나 복원 풀이 준비되지 않았거나 계획의 폴더가 없어도 준비가 `ok`라 웹과 CLI가 준비됐다고 보인다. 안내서도 "있는지"라고만 적었다. 앵커 —
    `crates/orbivisor-api/src/dr/mod.rs::inventory`.
  - 의문: 보호 상태를 세는 반복 작업은 기능 `dr-plans`를 보지 않는다. DR 스케줄러는 옛 노드가 막 들어왔을 수 있다며 멈추는데, 이 작업은 섞인 판에서도 계획의 `status`를 쓴다. 앵커 —
    `crates/orbivisor-api/src/dr/protection.rs::run`.
  - 의문: `dr plan get`의 표에는 VM의 `live`와 계획·VM의 `source_backup_pool`이 없어 `-o json`으로만 보인다. 앵커 — `crates/orbivisorctl/src/dr.rs::plan_view`, `crates/orbivisorctl/src/dr.rs::group_rows`.
  - 대장에 이미 있는 것: 계획이 가리키는 원격도 지워지는 것(`Q-593`), 저장소를 바꾸면 만든 사본이 작업의 `keep`으로 지워지는 것(`Q-967`)과 시점 되돌리기가 만든 백업에 출처가 없는 것(`D-758` — 둘 다 이 계획의 복구
    지점을 줄일 수 있다), 옮긴 백업이 원본의 출처를 물려받는 것(`Q-1024`), 계획의 IP 규칙이 쓰는 복원 길(`Q-1027`).
