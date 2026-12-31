# telemetry

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 lifecycle · 계보 계획 33, 201 · 안내서 `docs/guide/subscription.md#텔레메트리`

## Purpose

텔레메트리는 클러스터의 규모와 판을 담은 짧은 사용 보고를 리더가 정한 끝점으로 보내는 기능이다. 기본은 꺼짐이고, 관리자가 API·CLI·웹에서 켠다. 켜기 전에
보낼 보고를 그대로 볼 수 있으며, 보고에는 이름과 주소가 들지 않고 클러스터는 무작위 id로만 구분된다.

## Requirements

### Requirement: 텔레메트리는 켠 클러스터에서만 보고를 보낸다

리더는 보낼 때인지 확인할 때마다 설정 `telemetry.enabled`를 읽어, 거짓이거나(정하지 않았으면 거짓이다) 설정을 읽지 못하면 보고를 보내지 않아야 한다(SHALL).

#### Scenario: 정한 적이 없다

- **WHEN** 텔레메트리를 바꾼 적이 없는 클러스터의 설정을 읽는다
- **THEN** `spec`에 `telemetry` 칸이 없고, 이는 `enabled`가 거짓이고 끝점이 없는 것과 같다

#### Scenario: 끝점만 정했다

- **GIVEN** `{"telemetry": {"enabled": false, "endpoint": "https://…"}}`를 저장했다
- **WHEN** 리더가 보낼 때인지 여러 번 확인한다
- **THEN** 끝점에 요청이 가지 않고 `status.telemetry.last_sent_at`도 생기지 않는다

#### Scenario: 켠다

- **GIVEN** 끝점만 정해 둔 클러스터다
- **WHEN** `PATCH /settings`로 `telemetry.enabled`를 `true`로 바꾼다
- **THEN** 리더가 다음 확인 때 첫 보고를 보낸다

#### Scenario: 설정을 읽지 못한다

- **WHEN** 리더가 저장된 설정을 읽지 못한다
- **THEN** 켜짐으로 보지 않고, 그 회차는 보고를 보내지 않은 채 끝난다

#### Scenario: 끈 직후 리더가 바뀐다

- **GIVEN** 텔레메트리를 끈 커밋을 아직 적용하지 않은 노드가 새 리더가 됐다
- **WHEN** 새 리더가 처음 확인한다
- **THEN** 앞 커밋을 적용한 뒤에 설정을 읽으므로 보고를 보내지 않는다

### Requirement: 끝점은 사용자 정보가 없는 https 주소만 받는다

API는 `telemetry.endpoint`가 호스트가 있는 `https://` 주소가 아니거나 주소에 사용자 정보가 들어 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: https 주소가 아니다

- **WHEN** 끝점으로 `http://telemetry.example.com/r`, `https://`, `https://bad host/r`, `telemetry.example.com`을 차례로 보낸다
- **THEN** 모두 400 `invalid_request`이고 설정은 저장되지 않는다

#### Scenario: 사용자 정보가 들었다

- **WHEN** `https://<사용자>@telemetry.example.com/r`처럼 호스트 앞에 `@`가 있는 주소를 보낸다
- **THEN** 400 `invalid_request`이고 메시지는 `telemetry.endpoint must not contain credentials`다

#### Scenario: 끝점을 지운다

- **GIVEN** 텔레메트리가 꺼져 있고 끝점이 저장돼 있다
- **WHEN** `{"telemetry": {"endpoint": ""}}`를 보낸다
- **THEN** 200이고 끝점이 지워져 `spec`에서 `telemetry` 칸이 빠진다

### Requirement: 쓸 끝점이 없으면 켜 둘 수 없다

API는 `telemetry` 절을 바꾼 결과가 켜짐인데 저장된 끝점도 빌드에 넣은 기본 끝점(빌드 변수 `ORBIVISOR_TELEMETRY_URL`, 이 변수가 없으면 옛 이름 `OPL_TELEMETRY_URL`)도 없으면 400 `telemetry_endpoint_required`로 거절해야 한다(SHALL).

#### Scenario: 끝점 없이 켠다

- **GIVEN** 기본 끝점을 넣지 않은 빌드이고 끝점을 정하지 않았다
- **WHEN** `{"telemetry": {"enabled": true}}`를 보낸다
- **THEN** 400 `telemetry_endpoint_required`이고 메시지는 `set telemetry.endpoint; this build has no default endpoint`다

#### Scenario: 켠 채로 끝점을 지운다

- **GIVEN** 같은 빌드에서 끝점을 정하고 켰다
- **WHEN** `{"telemetry": {"endpoint": ""}}`를 보낸다
- **THEN** 400 `telemetry_endpoint_required`이고 끝점은 그대로다

#### Scenario: 기본 끝점이 있는 빌드

- **GIVEN** 기본 끝점을 넣은 빌드이고 끝점을 정하지 않았다
- **WHEN** `{"telemetry": {"enabled": true}}`를 보낸다
- **THEN** 켜지고 리더는 기본 끝점으로 보낸다

#### Scenario: 새 이름의 빌드 변수가 비었다

- **GIVEN** 빌드할 때 `ORBIVISOR_TELEMETRY_URL`은 빈 값이고 `OPL_TELEMETRY_URL`에는 주소가 있었다
- **WHEN** 끝점을 정하지 않고 `{"telemetry": {"enabled": true}}`를 보낸다
- **THEN** 옛 이름을 보지 않아 기본 끝점이 없는 빌드이므로 400 `telemetry_endpoint_required`다

### Requirement: 처음 켤 때 무작위 보고 id를 만들고 꺼도 남긴다

API는 텔레메트리를 켠 설정에 보고 id가 없으면 무작위 UUID v4를 만들어 `status.telemetry.id`에 적고, 그 뒤의 켜기와 끄기에서는 이 값을 바꾸지 않아야 한다(SHALL).

#### Scenario: 처음 켠다

- **WHEN** 끝점과 함께 `enabled`를 `true`로 보낸다
- **THEN** 200이고 답의 `status.telemetry.id`에 판 4의 UUID가 있다

#### Scenario: 다시 켜고 끈다

- **GIVEN** 켜서 id가 생겼다
- **WHEN** 한 번 더 켜고, 이어서 끈다
- **THEN** 다시 켠 답은 `revision`까지 같고, 끈 뒤에도 id와 끝점이 그대로다

### Requirement: 보고 id 새로 만들기는 id만 바꾼다

API는 `POST /telemetry/reset-id`를 받으면 텔레메트리가 꺼져 있어도 `status.telemetry.id`만 새 UUID v4로 바꾸고 라이선스 키를 뺀 설정을 200으로 답해야 한다(SHALL).

#### Scenario: 새 id를 받는다

- **GIVEN** 켠 적이 있어 id가 있다
- **WHEN** `POST /telemetry/reset-id`를 부른다
- **THEN** 200이고 답의 id는 앞의 것과 다르며 `GET /settings`도 같은 값을 보인다

#### Scenario: 설정이 아직 없다

- **WHEN** 설정을 저장한 적이 없는 클러스터에서 부른다
- **THEN** 200이고 기본값인 설정이 새 id와 함께 만들어진다

#### Scenario: 보낸 때는 남는다

- **GIVEN** 한 시간 전에 보고를 보냈다
- **WHEN** id를 새로 만든다
- **THEN** `last_sent_at`은 그대로라 다음 보고는 원래 때에 새 id로 간다

#### Scenario: 웹에서 누른다

- **WHEN** 관리자가 설정 화면에서 "보고 ID 새로 만들기"를 누른다
- **THEN** 저장 막대를 거치지 않고 바로 이 API를 부르고 새 id를 보인다

#### Scenario: 다른 설정 쓰기와 계속 겹친다

- **WHEN** id 쓰기가 다른 설정 쓰기와 열 번 잇달아 겹친다
- **THEN** 409 `busy`이고 id는 앞의 것 그대로다

### Requirement: 보고 id는 모든 노드가 이 빌드 이상일 때만 새로 만든다

API는 판을 적지 않았거나 이 빌드보다 낮은 노드(위트니스 포함)가 있으면 `POST /telemetry/reset-id`를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 낮은 판의 위트니스가 있다

- **GIVEN** 판이 `0.0.1~old`인 위트니스 `old`가 있다
- **WHEN** `POST /telemetry/reset-id`를 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지에 `old`가 있으며 설정은 만들어지지 않는다

#### Scenario: 미리 보기는 막지 않는다

- **GIVEN** 같은 노드가 남아 있다
- **WHEN** `GET /telemetry/preview`를 부른다
- **THEN** 200이다

### Requirement: 미리 보기와 id 새로 만들기는 클러스터 관리자만 쓴다

API는 루트의 `cluster.admin`이 없는 사용자의 `GET /telemetry/preview`와 `POST /telemetry/reset-id`를 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 운영자와 보기 사용자

- **WHEN** operator와 viewer가 두 API를 부른다
- **THEN** 모두 403 `forbidden`이다

#### Scenario: 상태는 설정을 읽을 수 있으면 본다

- **GIVEN** 관리자가 텔레메트리를 켰다
- **WHEN** 루트의 `cluster.read`가 있는 viewer가 `GET /settings`를 부른다
- **THEN** 200이고 `status.telemetry`를 관리자와 똑같이 본다

### Requirement: 보고에는 이름과 주소를 담지 않는다

API와 리더는 보고를 만들 때 형식 판, 보고 id, 보낸 시각, 수와 합, 종류·판·구독 수준만 담고 리소스 이름, 주소, MAC, 키, 사용자, 고객 이름은 담지 않아야 한다(SHALL).

#### Scenario: 보고의 칸

- **WHEN** 관리자가 `GET /telemetry/preview`를 부른다
- **THEN** 칸은 `schema`(1), `id`, `sent_at`, `versions`, `nodes`, `arch`, `hypervisor`, `cpus`, `memory_gib`, `vms`, `pools`, `networks`, `security_groups`, `backup_jobs`, `imports`,
  `subscription`뿐이다

#### Scenario: 식별할 수 있는 값이 든 클러스터

- **GIVEN** 노드·VM·풀·네트워크·보안 그룹·백업 작업·가져오기에 저마다 이름이 있고, 노드 주소, VM의 MAC, NFS 서버 주소, ESXi 호스트 이름, 라이선스 키가 저장돼 있다
- **WHEN** 보고를 만든다
- **THEN** 보고의 글 어디에도 그 이름, 주소, MAC, 고객 이름, 키가 없다

### Requirement: 노드 수는 위트니스를 넣고 자원 합은 뺀다

API와 리더는 보고의 `versions`와 `nodes.total`에는 위트니스를 넣고 `arch`, `hypervisor`, `cpus`, `memory_gib`에서는 빼야 한다(SHALL).

#### Scenario: 노드 넷 가운데 하나가 위트니스다

- **GIVEN** 일반 노드 셋(CPU 4·8·2, 메모리 8192·16896·1024 MiB)과 CPU 64의 위트니스 하나가 있다
- **WHEN** 보고를 만든다
- **THEN** `nodes`는 `{"total": 4, "witness": 1}`, `cpus`는 14, `memory_gib`는 25(합 25.5를 내림)다

#### Scenario: 노드가 값을 적지 않았다

- **GIVEN** 판과 아키텍처를 적지 않은 일반 노드가 하나 있다
- **WHEN** 보고를 만든다
- **THEN** 그 노드는 `versions`와 `arch`에서 `unknown`으로 센다

#### Scenario: 꺼졌거나 유지보수 중인 노드

- **GIVEN** 일반 노드 하나가 오프라인이거나 유지보수 중이다
- **WHEN** 보고를 만든다
- **THEN** 그 노드도 마지막에 적은 판, 아키텍처, CPU, 메모리로 센다

### Requirement: 풀과 네트워크와 가져오기는 종류마다 센다

API와 리더는 보고의 `pools`를 백엔드 종류별로, `networks`를 `vxlan` 칸이 있으면 `vxlan`, 아니고 VLAN 태그가 있으면 `vlan`, 그 밖은 `bridge`로, `imports`를 원본 종류 `ova`·`esxi`로 나눠 세고,
`security_groups`와 `backup_jobs`에는 보안 그룹과 백업 작업의 전체 수를 담아야 한다(SHALL).

#### Scenario: 여러 종류가 섞였다

- **GIVEN** `dir` 풀 둘과 `nfs` 풀 하나, 브리지·VLAN 태그·VXLAN 네트워크 하나씩, OVA 가져오기 둘과 ESXi 가져오기 하나가 있다
- **WHEN** 보고를 만든다
- **THEN** `pools`는 `{"dir": 2, "nfs": 1}`, `networks`는 `{"bridge": 1, "vlan": 1, "vxlan": 1}`, `imports`는 `{"ova": 2, "esxi": 1}`이다

#### Scenario: 보안 그룹과 백업 작업

- **GIVEN** 보안 그룹 둘과 백업 작업 하나가 있다
- **WHEN** 보고를 만든다
- **THEN** `security_groups`는 2, `backup_jobs`는 1이다

### Requirement: VM은 전체와 도는 것과 HA가 다루는 것을 센다

API와 리더는 보고의 `vms`에 템플릿까지 모든 VM의 수 `total`, `phase`가 `running`인 수 `running`, HA가 다루는 수 `ha`를 담아야 한다(SHALL).

#### Scenario: VM 셋

- **GIVEN** HA를 켠 도는 VM, HA가 없는 도는 VM, 꺼진 VM이 하나씩 있다
- **WHEN** 보고를 만든다
- **THEN** `vms`는 `{"total": 3, "running": 2, "ha": 1}`이다

#### Scenario: HA가 무시하는 VM

- **GIVEN** HA 상태가 `ignored`인 VM이 있다
- **WHEN** 보고를 만든다
- **THEN** 그 VM은 `total`에는 들고 `ha`에는 들지 않는다

#### Scenario: 템플릿

- **GIVEN** VM 템플릿이 하나 있다
- **WHEN** 보고를 만든다
- **THEN** `total`에는 들고 `ha`에는 들지 않는다

### Requirement: 구독은 수준만 보고한다

API와 리더는 보고의 `subscription`에 라이선스 상태가 고른 이 클러스터의 구독 수준(`standard`·`premium`) 하나를, 수준이 없으면 `none`을 담아야 한다(SHALL).

#### Scenario: 키가 있다

- **GIVEN** 수준이 `premium`인 유효한 키를 넣었다
- **WHEN** 보고를 만든다
- **THEN** `subscription`은 `premium`이고 고객 이름과 키 id는 없다

#### Scenario: 키가 없다

- **WHEN** 키를 넣은 적이 없는 클러스터의 보고를 만든다
- **THEN** `subscription`은 `none`이다

#### Scenario: 쓸 수 있는 키가 없다

- **GIVEN** 라이선스 상태가 `invalid`라 `GET /subscription`의 답에 `level`이 없다
- **WHEN** 보고를 만든다
- **THEN** `subscription`은 `none`이다

### Requirement: 미리 보기는 꺼져 있어도 지금 id로 보고를 만든다

API는 `GET /telemetry/preview`에 텔레메트리가 꺼져 있어도 지금의 클러스터로 만든 보고를 200으로 답하고, 보고 id가 아직 없으면 `id`를 모두 0인 UUID로 담아야 한다(SHALL).

#### Scenario: 켜기 전

- **WHEN** 켠 적이 없는 클러스터에서 미리 보기를 부른다
- **THEN** 200이고 `id`는 모두 0인 UUID, `sent_at`은 부른 시각이다

#### Scenario: 켠 뒤

- **GIVEN** 켜서 id가 생겼다
- **WHEN** 미리 보기를 부른다
- **THEN** `id`는 `status.telemetry.id`와 같다

### Requirement: 보내는 보고는 미리 보기와 같은 셈으로 만든다

리더는 미리 보기와 같은 함수가 만든 보고를 덧붙이거나 빼는 칸 없이 그대로 JSON 본문으로 `POST`해야 한다(SHALL).

#### Scenario: 켜기 전에 본 것과 보낸 것

- **GIVEN** 모든 노드가 이 빌드 이상이고, 켜기 전에 미리 보기를 보았으며, 그 사이 클러스터가 바뀌지 않았다
- **WHEN** 텔레메트리를 켜서 첫 보고가 간다
- **THEN** 받은 본문은 `id`(0이던 것이 만들어진 id가 됨)와 `sent_at` 말고는 미리 본 것과 같다

### Requirement: 리더만 보고를 보낸다

일반 노드는 확인 간격마다 자기가 리더인지 보고, 과반에게 리더임을 확인한 때에만 보고를 보내야 한다(SHALL).

#### Scenario: 일반 노드 둘과 위트니스 하나

- **WHEN** 세 노드 클러스터에서 텔레메트리를 켠다
- **THEN** 수집 서버가 받는 보고는 하나이고 `nodes`는 `{"total": 3, "witness": 1}`이다

#### Scenario: 리더임을 확인하지 못한다

- **GIVEN** 자기를 리더로 알지만 과반과 끊긴 노드가 있다
- **WHEN** 확인할 때가 된다
- **THEN** 그 회차는 보내지 않고 끝난다

### Requirement: 마지막 전송에서 간격이 지나야 다시 보낸다

리더는 `status.telemetry.last_sent_at`과 자기가 기억하는 전송 시각 가운데 늦은 것에서 `interval`(기본 24시간)이 지나기 전에는 다시 보내지 않아야 한다(SHALL).

#### Scenario: 한 번 보낸다

- **WHEN** 끝점이 2xx로 답한다
- **THEN** `last_sent_at`에 그 보고의 `sent_at`이 적히고 `last_error`는 없으며, 이어지는 확인에서는 보내지 않는다

#### Scenario: 간격이 지났다

- **WHEN** 마지막 전송에서 `interval`이 지난다
- **THEN** 새 `sent_at`과 같은 id로 다시 보낸다

#### Scenario: 리더가 바뀐다

- **GIVEN** 보고를 보낸 리더가 죽어 다른 노드가 리더가 됐다
- **WHEN** 새 리더가 간격이 지나기 전에 확인한다
- **THEN** 보내지 않고 `status.telemetry`도 그대로다

#### Scenario: 보낸 뒤 기록하지 못했다

- **GIVEN** 보고는 갔지만 `last_sent_at` 쓰기가 실패했다
- **WHEN** 같은 리더가 다시 확인한다
- **THEN** 기억한 전송 시각에서 간격이 지날 때까지 보내지 않는다

#### Scenario: 보낸 뒤 기록하기 전에 리더가 바뀐다

- **GIVEN** 보고는 갔지만 `last_sent_at`이 적히기 전에 리더의 데몬이 멈췄다
- **WHEN** 새 리더가 확인한다
- **THEN** 앞 전송을 알 수 없으므로 간격이 지나기 전이라도 한 번 더 보낸다

#### Scenario: 껐다가 켠다

- **GIVEN** 한 시간 전에 보고를 보냈다
- **WHEN** 텔레메트리를 껐다가 다시 켠다
- **THEN** 바로 보내지 않고 앞 전송에서 `interval`이 지난 때 보낸다

#### Scenario: 보낸 뒤 끝점을 바꾼다

- **GIVEN** 한 시간 전에 보고를 보냈다
- **WHEN** 끝점을 다른 주소로 바꾼다
- **THEN** 새 끝점으로 가는 첫 보고도 앞 전송에서 `interval`이 지난 때 보낸다

### Requirement: 실패하면 까닭을 적고 정한 시간 뒤에 다시 보낸다

리더는 보고를 보낸 요청이 실패하면(연결 오류, 시간 초과, 2xx가 아닌 답) 까닭을 `status.telemetry.last_error`에 적고, 실패한 때부터 `retry`(기본 1시간)가 지난 뒤에 다시 보내야 한다(SHALL).

#### Scenario: 수집 서버가 500으로 답한다

- **WHEN** 끝점이 500으로 답한다
- **THEN** `last_error`는 `HTTP 500 Internal Server Error`이고 `last_sent_at`은 바뀌지 않으며, `retry`가 지나기 전에는 요청이 더 가지 않는다

#### Scenario: 다시 보내 성공한다

- **GIVEN** 앞 전송이 실패해 `last_error`가 있다
- **WHEN** `retry` 뒤에 보낸 것이 2xx를 받는다
- **THEN** `last_sent_at`이 적히고 `last_error`는 지워진다
- **AND** 간 것은 실패한 보고를 쌓아 둔 것이 아니라 그때의 클러스터와 시각으로 새로 만든 보고 하나다

#### Scenario: 연결하지 못하거나 시간이 넘었다

- **WHEN** 끝점에 연결하지 못하거나 30초 안에 답이 오지 않는다
- **THEN** `last_error`에 연결 오류와 그 원인들이 `: `로 이어져 적힌다

#### Scenario: 실패한 뒤 리더가 바뀐다

- **GIVEN** 실패해 `retry`를 기다리던 리더가 죽었다
- **WHEN** 새 리더가 확인한다
- **THEN** 다시 보낼 시각은 앞 리더의 메모리에만 있었으므로 기다리지 않고 보낸다

#### Scenario: 보고를 만들지 못한다

- **WHEN** 리더가 클러스터의 목록을 읽지 못해 보고를 만들지 못한다
- **THEN** 요청을 보내지 않고, `retry`를 기다리지 않고 다음 확인(기본 60초) 때 다시 만든다

#### Scenario: 전송 기록과 설정의 `revision`

- **WHEN** 전송이 성공하거나 앞과 다른 까닭으로 실패해 기록을 적는다
- **THEN** 설정의 `revision`이 올라, 그 전에 읽은 `revision`을 `If-Match`로 보낸 `PATCH /settings`는 412 `revision_mismatch`다
- **AND** 까닭이 이미 적힌 `last_error`와 같으면 쓰지 않아 `revision`도 그대로다

### Requirement: 보고는 정한 끝점에만 가고 리다이렉트를 따르지 않는다

리더는 보고를 `https`로 정한 끝점에만 보내고, 3xx 응답은 따르지 않고 실패로 적어야 한다(SHALL).

#### Scenario: 끝점이 307로 답한다

- **WHEN** 끝점이 307과 다른 주소를 답한다
- **THEN** 요청은 하나로 끝나고 `last_error`는 `HTTP 307`로 시작하며 `last_sent_at`은 생기지 않는다

#### Scenario: 프록시를 거친다

- **GIVEN** 리더인 데몬의 환경 변수 `HTTPS_PROXY`에 프록시 주소가 있다
- **WHEN** 보고를 보낸다
- **THEN** 그 프록시를 거쳐 정한 끝점으로 보낸다

### Requirement: 낮은 판의 노드가 남아 있으면 보내지 않는다

리더는 판을 적지 않았거나 이 빌드보다 낮은 노드가 있는 동안 보고를 보내지 않아야 한다(SHALL).

#### Scenario: 롤링 업그레이드 중이다

- **GIVEN** 켜져 있고 판이 `0.0.1`인 노드가 남아 있다
- **WHEN** 리더가 보낼 때인지 확인한다
- **THEN** 보내지 않는다

#### Scenario: 낮은 노드가 없어진다

- **WHEN** 그 노드를 클러스터에서 뺀다
- **THEN** 다음 확인 때 보고가 간다

### Requirement: 켜져 있는데 끝점이 없으면 까닭을 한 번만 적는다

리더는 텔레메트리가 켜져 있는데 설정에도 빌드에도 끝점이 없으면 `last_error`에 까닭을 적되 같은 까닭이 이미 있으면 다시 쓰지 않아야 한다(SHALL).

#### Scenario: 기본 끝점이 있던 빌드에서 켰다

- **GIVEN** 끝점 없이 켠 설정이 있고 지금 리더의 빌드에는 기본 끝점이 없다
- **WHEN** 리더가 여러 번 확인한다
- **THEN** `last_error`는 `no telemetry endpoint: set telemetry.endpoint`이고 설정의 `revision`은 한 번만 오른다

### Requirement: 보고 id가 없으면 먼저 적고 보낸다

리더는 보낼 때 `status.telemetry.id`가 없으면 새 id를 먼저 저장하고 저장된 값으로 보고를 만들어야 한다(SHALL).

#### Scenario: 켜기의 두 쓰기 사이에 확인한다

- **GIVEN** 켜기가 `spec`은 썼고 id는 아직 쓰지 않았다
- **WHEN** 리더가 먼저 id를 적고 보고를 보낸다
- **THEN** 이어지는 켜기는 이미 있는 id를 두므로 첫 보고와 그 뒤 보고의 id가 같다

#### Scenario: id를 적지 못한다

- **WHEN** id 쓰기가 실패한다
- **THEN** 그 회차는 보고를 보내지 않는다

### Requirement: 노드 설정이 보내는 때와 더 믿을 CA를 정한다

노드 데몬은 시작할 때 읽은 자기 노드 설정 `[telemetry]`의 `tick`(기본 60초), `interval`(24시간), `retry`(1시간)와 `ca_file`을 리더인 동안 따르고, `ca_file`을 읽지 못하거나 그 안에 인증서가 없으면
클러스터의 노드로 뜨지 않아야 한다(SHALL).

#### Scenario: 적지 않았다

- **WHEN** `[telemetry]`가 없는 설정으로 시작한다
- **THEN** 60초마다 확인하고, 24시간마다 보내며, 실패하면 1시간 뒤 다시 보내고, 시스템이 믿는 CA만 믿는다

#### Scenario: 사설 수집 서버

- **WHEN** `ca_file`에 인증서 둘이 든 PEM 파일을 적는다
- **THEN** 시스템이 믿는 CA에 두 인증서를 더해 믿는다

#### Scenario: 노드마다 값이 다르다

- **GIVEN** 24시간 간격의 리더가 보고를 보낸 뒤 멈췄고, 남은 일반 노드는 `interval = "2s"`로 다시 시작했다
- **WHEN** 그 노드가 리더가 된다
- **THEN** 자기 설정의 2초를 따라 같은 id로 다음 보고를 보낸다

#### Scenario: 클러스터에 든 노드의 `ca_file`이 틀렸다

- **WHEN** 이미 클러스터에 든 노드(위트니스 포함)를 없는 파일이나 인증서가 없는 파일을 적은 `ca_file`로 시작한다
- **THEN** 클러스터 저장소를 열기 전에 오류로 끝난다

#### Scenario: 클러스터에 들지 않은 노드의 `ca_file`이 틀렸다

- **WHEN** 클러스터에 들지 않은 노드를 같은 설정으로 시작한다
- **THEN** 데몬은 떠서 만들기나 합류를 기다리고, `cluster init`과 `cluster join`이 그 까닭의 오류로 실패한다

#### Scenario: 잘못된 값

- **WHEN** `interval = "0s"`, `retry = "1d"`, 이 절에 없는 `endpoint = "x"`를 각각 적는다
- **THEN** 설정을 풀지 못한다

### Requirement: CLI는 텔레메트리 명령마다 API 하나를 부른다

CLI는 `telemetry show`·`telemetry enable`·`telemetry disable`·`telemetry reset-id`에서 받은 설정의 텔레메트리 부분을 줄로 보이고, `telemetry preview`에서는 받은 보고를 JSON 그대로 보여야 한다(SHALL).

#### Scenario: 상태를 본다

- **WHEN** `telemetry show`를 부른다
- **THEN** `GET /settings`를 읽어 `enabled`, `endpoint`, `id`, `last sent`, `last error` 다섯 줄을 보이고, 보낸 적이 없으면 `never`, 없는 값은 `none`이다

#### Scenario: 켜고 끈다

- **WHEN** `telemetry enable --endpoint <주소>`, `telemetry enable`, `telemetry disable`을 부른다
- **THEN** 셋 다 `PATCH /settings`이고 `endpoint`는 옵션을 준 첫 명령의 본문에만 있다

#### Scenario: 설정에 끝점이 없다

- **GIVEN** 저장된 끝점이 없고 이 CLI의 빌드에 기본 끝점이 있다
- **WHEN** `telemetry show`를 부른다
- **THEN** `endpoint` 줄은 그 CLI 빌드의 기본 끝점에 `(build default)`를 붙인 것이다

#### Scenario: JSON으로 받는다

- **WHEN** `--output json`으로 `telemetry show`를 부른다
- **THEN** 다섯 줄 대신 설정 리소스 전체를 JSON으로 낸다

### Requirement: 웹은 보낼 보고를 보이고 확인을 받은 뒤에만 켜기를 저장하게 한다

관리자용 웹 설정 화면은 텔레메트리의 지금 상태를 보이고, 관리자가 "사용 통계 보내기"를 켜려 하면 미리 보기 API의 보고를 대화상자로 보인 뒤 확인을 받아야만 켜기를 저장할 값으로 올려야 한다(SHALL).

#### Scenario: 확인하고 저장한다

- **WHEN** 스위치를 누르고 대화상자에서 확인한다
- **THEN** 아직 요청은 가지 않고 저장하면 켜진다는 글이 보이며, 저장 막대로 저장해야 `{"telemetry": {"enabled": true}}`가 간다

#### Scenario: 취소한다

- **WHEN** 대화상자에서 취소한다
- **THEN** 스위치는 꺼진 채이고 저장할 값이 없다

#### Scenario: 미리 보기를 받지 못한다

- **WHEN** 미리 보기가 403으로 거절된다
- **THEN** 대화상자가 열리지 않고 카드에 까닭이 보인다

#### Scenario: 끝점을 고치면서 켠다

- **WHEN** 보고 받을 주소를 적고 확인한 뒤 저장한다
- **THEN** 앞뒤 빈칸을 뺀 주소와 `enabled`가 `PATCH` 하나로 함께 간다

#### Scenario: 끈다

- **WHEN** 켜진 스위치를 끄고 보고 받을 주소를 비운 뒤 저장한다
- **THEN** 대화상자 없이 `{"telemetry": {"enabled": false, "endpoint": ""}}`가 `PATCH` 하나로 간다

#### Scenario: 끝점이 없어 저장이 거절된다

- **WHEN** 켜기를 저장한 답이 400 `telemetry_endpoint_required`다
- **THEN** 카드에 "먼저 텔레메트리 끝점을 정하세요. 이 빌드에는 기본 끝점이 없습니다."가 보인다

#### Scenario: 카드의 상태

- **WHEN** 켠 적이 없고 끝점도 정하지 않은 클러스터의 "일반" 카드를 본다
- **THEN** 상태는 "꺼짐", 마지막 전송은 "없음", 보고 받을 주소는 "설정 안 됨 — 빌드에 기본 주소가 있으면 그것을 씀"이다
- **AND** 보고 ID와 마지막 전송 시각이 있으면 그 값을 보이고, 마지막 오류는 있을 때만 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 텔레메트리는 켠 클러스터에서만 보고를 보낸다 | `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-cluster/src/cluster.rs::read_barrier` `crates/orbivisor-types/src/settings.rs::TelemetrySettings` | `crates/orbivisor-api/tests/telemetry_reporter.rs::nothing_is_sent_while_disabled` `crates/orbivisor-types/src/settings.rs::telemetry_is_written_only_when_set` | 시험 |
| 끝점은 사용자 정보가 없는 https 주소만 받는다 | `crates/orbivisor-api/src/settings.rs::check_endpoint` `crates/orbivisor-api/src/settings.rs::apply_telemetry` | `crates/orbivisor-api/tests/telemetry.rs::telemetry_needs_an_https_endpoint` `crates/orbivisor-api/tests/telemetry.rs::enabling_makes_an_id_that_stays_until_reset` | 시험 |
| 쓸 끝점이 없으면 켜 둘 수 없다 | `crates/orbivisor-api/src/settings.rs::apply_telemetry` `crates/orbivisor-types/src/version.rs::TELEMETRY_URL` | `crates/orbivisor-api/tests/telemetry.rs::telemetry_needs_an_https_endpoint` | 시험 |
| 처음 켤 때 무작위 보고 id를 만들고 꺼도 남긴다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/settings.rs::write_status` | `crates/orbivisor-api/tests/telemetry.rs::enabling_makes_an_id_that_stays_until_reset` | 시험 |
| 보고 id 새로 만들기는 id만 바꾼다 | `crates/orbivisor-api/src/settings.rs::reset_telemetry_id` `crates/orbivisor-api/src/settings.rs::write_status` `crates/orbivisor-api/src/settings.rs::public` `web/src/settings/TelemetrySection.tsx::TelemetrySection` | `crates/orbivisor-api/tests/telemetry.rs::enabling_makes_an_id_that_stays_until_reset` `crates/orbivisor-api/tests/telemetry.rs::reset_id_creates_the_settings_and_hides_the_key` `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 보고 id는 모든 노드가 이 빌드 이상일 때만 새로 만든다 | `crates/orbivisor-api/src/settings.rs::reset_telemetry_id` `crates/orbivisor-api/src/cluster.rs::require_current` | `crates/orbivisor-api/tests/telemetry.rs::telemetry_waits_until_every_node_runs_this_build` | 시험 |
| 미리 보기와 id 새로 만들기는 클러스터 관리자만 쓴다 | `crates/orbivisor-api/src/telemetry.rs::preview_telemetry` `crates/orbivisor-api/src/settings.rs::reset_telemetry_id` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/telemetry.rs::only_admins_change_telemetry_or_preview_it` | 시험 |
| 보고에는 이름과 주소를 담지 않는다 | `crates/orbivisor-api/src/telemetry.rs::TelemetryReport` `crates/orbivisor-api/src/telemetry.rs::build_report` | `crates/orbivisor-api/tests/telemetry.rs::preview_counts_resources_without_names_or_addresses` | 시험 |
| 노드 수는 위트니스를 넣고 자원 합은 뺀다 | `crates/orbivisor-api/src/telemetry.rs::build_report` | `crates/orbivisor-api/tests/telemetry.rs::preview_counts_resources_without_names_or_addresses` | 시험 |
| 풀과 네트워크와 가져오기는 종류마다 센다 | `crates/orbivisor-api/src/telemetry.rs::build_report` | `crates/orbivisor-api/tests/telemetry.rs::preview_counts_resources_without_names_or_addresses` | 시험 |
| VM은 전체와 도는 것과 HA가 다루는 것을 센다 | `crates/orbivisor-api/src/telemetry.rs::build_report` `crates/orbivisor-types/src/vm.rs::ha_active` | `crates/orbivisor-api/tests/telemetry.rs::preview_counts_resources_without_names_or_addresses` | 시험 |
| 구독은 수준만 보고한다 | `crates/orbivisor-api/src/telemetry.rs::build_report` `crates/orbivisor-types/src/license.rs::legacy_info` `crates/orbivisor-types/src/license.rs::evaluate` | `crates/orbivisor-api/tests/telemetry.rs::preview_counts_resources_without_names_or_addresses` `crates/orbivisor-api/tests/telemetry.rs::preview_uses_the_telemetry_id` | 시험 |
| 미리 보기는 꺼져 있어도 지금 id로 보고를 만든다 | `crates/orbivisor-api/src/telemetry.rs::preview_telemetry` | `crates/orbivisor-api/tests/telemetry.rs::preview_uses_the_telemetry_id` `crates/orbivisor-api/tests/telemetry.rs::preview_counts_resources_without_names_or_addresses` | 시험 |
| 보내는 보고는 미리 보기와 같은 셈으로 만든다 | `crates/orbivisor-api/src/telemetry.rs::build_report` `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-api/src/telemetry.rs::send` | — | 코드 |
| 리더만 보고를 보낸다 | `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-api/src/telemetry.rs::TelemetryReporter` `crates/orbivisor-cluster/src/cluster.rs::read_barrier` | — | 코드 |
| 마지막 전송에서 간격이 지나야 다시 보낸다 | `crates/orbivisor-api/src/telemetry.rs::due` `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-api/src/telemetry.rs::Memory` `crates/orbivisor-api/src/telemetry.rs::run` | `crates/orbivisor-api/tests/telemetry_reporter.rs::sends_once_and_records_the_time` `crates/orbivisor-api/tests/telemetry_reporter.rs::sends_again_after_the_interval` `crates/orbivisor-api/src/telemetry.rs::a_send_this_leader_remembers_counts_too` `crates/orbivisord/tests/subscription.rs::the_leader_reports_once_even_after_a_failover` | 시험 |
| 실패하면 까닭을 적고 정한 시간 뒤에 다시 보낸다 | `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-api/src/telemetry.rs::send` `crates/orbivisor-api/src/telemetry.rs::chain` `crates/orbivisor-api/src/settings.rs::write_status` | `crates/orbivisor-api/tests/telemetry_reporter.rs::a_failure_is_recorded_and_retried` `crates/orbivisor-api/src/telemetry.rs::due_waits_for_the_interval_and_the_retry` | 시험 |
| 보고는 정한 끝점에만 가고 리다이렉트를 따르지 않는다 | `crates/orbivisor-api/src/telemetry.rs::send` | `crates/orbivisor-api/tests/telemetry_reporter.rs::redirects_are_not_followed` | 시험 |
| 낮은 판의 노드가 남아 있으면 보내지 않는다 | `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-api/src/cluster.rs::require_current` | `crates/orbivisor-api/tests/telemetry_reporter.rs::nothing_is_sent_while_an_old_node_remains` | 시험 |
| 켜져 있는데 끝점이 없으면 까닭을 한 번만 적는다 | `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-api/src/telemetry.rs::NO_ENDPOINT` | `crates/orbivisor-api/tests/telemetry_reporter.rs::a_missing_endpoint_is_recorded` | 시험 |
| 보고 id가 없으면 먼저 적고 보낸다 | `crates/orbivisor-api/src/telemetry.rs::tick` `crates/orbivisor-api/src/settings.rs::write_status` | — | 코드 |
| 노드 설정이 보내는 때와 더 믿을 CA를 정한다 | `crates/orbivisord/src/config.rs::TelemetrySection` `crates/orbivisord/src/config.rs::telemetry_config` `crates/orbivisor-api/src/telemetry.rs::TelemetryConfig` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisord/src/main.rs::become_member` | `crates/orbivisord/src/config.rs::telemetry_section_defaults_and_overrides` `crates/orbivisord/tests/subscription.rs::the_leader_reports_once_even_after_a_failover` | 시험 |
| CLI는 텔레메트리 명령마다 API 하나를 부른다 | `crates/orbivisorctl/src/cli.rs::TelemetryCmd` `crates/orbivisorctl/src/cli.rs::telemetry` `crates/orbivisorctl/src/cli.rs::telemetry_lines` `crates/orbivisorctl/src/cli.rs::telemetry_body` | `crates/orbivisorctl/src/cli.rs::telemetry_commands_call_the_api` `crates/orbivisorctl/src/cli.rs::telemetry_lines_show_the_state` `crates/orbivisorctl/src/cli.rs::telemetry_bodies_send_only_what_was_given` | 시험 |
| 웹은 보낼 보고를 보이고 확인을 받은 뒤에만 켜기를 저장하게 한다 | `web/src/settings/TelemetrySection.tsx::TelemetrySection` `web/src/settings/save.ts::settingsError` `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/settings/SettingsPage.test.tsx` `web/src/layout/nav.test.ts` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-05-install-update-subscription-design.md` §4.3과 §4.6(구현 기록), 계획 33(처음 만듦. 병합 뒤 "id가 없으면 먼저 적고 보낸다"를 더함). 계획 201의 관리 메뉴에서 설정 › 일반에 들어가려면 루트 `cluster.admin`이 필요하다. 설정 API의 조회 조건은 `cluster-settings`가 다룬다.
  계획 43은 이름만 바꿨고 보고의 형식은 그대로다. 라이선스 키가 여럿이 된 뒤(계획 119)에도 보고는 옛 `GET /subscription`과 같은 셈으로 수준 하나만 담는다.
- **문서와 코드의 차이**:
  - `docs/guide/subscription.md` 텔레메트리의 "설정" — 웹은 "일반·업데이트"의 칸에서 "켜기…"를 누르면 보고를 보이고 확인하면 켠다 — "일반" 카드의 스위치 "사용 통계 보내기"이고, 확인은 저장할 값을 올릴 뿐
    저장 막대로 저장해야 켜진다. 앵커 — `web/src/settings/TelemetrySection.tsx::TelemetrySection`.
  - `docs/guide/subscription.md` 텔레메트리의 첫 문장, 웹 문구 `settingsUi.general.telemetryShort`(`web/src/settings/i18n/ko.json`, `en.json`)와 `settings.telemetry.intro`(`web/src/i18n/ko.json`,
    `en.json`) — 안내서는 "수와 버전만", 한국어 문구는 "노드·VM 수와 버전만"이라 하고 영어 문구는 노드·VM 수와 버전만 든다("only"는 없다) — 무작위 보고 id, 아키텍처, 하이퍼바이저, CPU·메모리 합,
    풀·네트워크·가져오기의 종류별 수, 보안 그룹과 백업 작업의 수, 구독 수준도 보낸다. 같은 절의 "보내는 내용"과 같은 카드의 도움말, 미리 보기는 이것들을 보인다. 앵커 —
    `crates/orbivisor-api/src/telemetry.rs::TelemetryReport`.
  - `docs/guide/subscription.md` 텔레메트리의 "보내는 내용"과 `TelemetryReport`의 주석 — `subscription`은 서명이 맞는 키의 수준이다 — 서명이 맞아도 다른 클러스터에 묶인 키만 있으면 `none`이다. 앵커 —
    `crates/orbivisor-types/src/license.rs::evaluate`, `crates/orbivisor-types/src/license.rs::legacy_info`.
  - `docs/guide/subscription.md` 텔레메트리의 "보내는 내용"과 `VmCounts`의 주석 — `vms.ha`는 HA를 켠 VM이다 — HA 상태가 `ignored`인 VM과 템플릿은 빠진다. 앵커 — `crates/orbivisor-types/src/vm.rs::ha_active`.
  - 웹 문구 `settings.telemetry.previewDescription`(`web/src/i18n/ko.json`, `en.json`)과 `docs/guide/subscription.md` 텔레메트리의 명령 보기(`telemetry preview`) — 지금 보낼 보고 그대로다 — 처음 켤 때 보이는 `id`는 모두 0이고 실제 보고에는 그 뒤에 만든 무작위 id가 든다. 대화상자에 그 말이
    없다. 앵커 — `crates/orbivisor-api/src/telemetry.rs::preview_telemetry`.
  - `docs/guide/subscription.md` 텔레메트리의 `[telemetry]` 보기 — `ca_file`을 읽지 못하거나 인증서가 없으면 `orbivisord`가 시작하지 않는다 — 클러스터에 들지 않은 노드는 떠서 기다리고 만들기와 합류가 실패한다. 앵커 —
    `crates/orbivisord/src/member.rs::start_inner`, `crates/orbivisord/src/main.rs::become_member`.
- **의도라고 문서가 밝힌 경계**: 다시 보낼 시각과 보낸 시각은 리더의 메모리에 있어, 실패한 뒤 리더가 바뀌면 `retry`를 기다리지 않고, 보낸 뒤 기록하기 전에 리더가 바뀌면 한 번 더 보낸다. 안내서의 "보내기", 설계 §4.6의
  알려진 틈, 계획 33의 "알고 받아들인 제한"이 함께 적어 시나리오로 두었다. 데몬을 멈출 때도 하던 회차를 기다리지 않고 버린다(`crates/orbivisor-api/src/telemetry.rs::run`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인):
  - 텔레메트리는 켠 클러스터에서만 보고를 보낸다: "설정을 읽지 못한다", "끈 직후 리더가 바뀐다".
  - 쓸 끝점이 없으면 켜 둘 수 없다: "켠 채로 끝점을 지운다", "기본 끝점이 있는 빌드", "새 이름의 빌드 변수가 비었다". "끝점 없이 켠다"의 단언은 기본 끝점이 없는 빌드에서만 돈다.
  - 보고 id 새로 만들기는 id만 바꾼다: "보낸 때는 남는다", "다른 설정 쓰기와 계속 겹친다".
  - 보고 id는 모든 노드가 이 빌드 이상일 때만 새로 만든다: 판을 적지 않은 노드(시험은 판이 낮은 위트니스로 본다).
  - 노드 수는 위트니스를 넣고 자원 합은 뺀다: "꺼졌거나 유지보수 중인 노드".
  - VM은 전체와 도는 것과 HA가 다루는 것을 센다: "HA가 무시하는 VM", "템플릿"(HA가 다루는지의 판단은 `vm.rs`의 단위 시험이 본다).
  - 구독은 수준만 보고한다: "쓸 수 있는 키가 없다".
  - 마지막 전송에서 간격이 지나야 다시 보낸다: "보낸 뒤 기록하기 전에 리더가 바뀐다", "껐다가 켠다", "보낸 뒤 끝점을 바꾼다". "보낸 뒤 기록하지 못했다"는 때를 정하는 함수의 단위 시험만 있다.
  - 실패하면 까닭을 적고 정한 시간 뒤에 다시 보낸다: "연결하지 못하거나 시간이 넘었다", "실패한 뒤 리더가 바뀐다", "보고를 만들지 못한다", "전송 기록과 설정의 `revision`". 실패한 때부터 세는 것과 다시 보낼 때 보고를 새로 만드는 것도
    코드로만 보았다. "수집 서버가 500으로 답한다"의 시험은 `last_error`에 `500`이 드는 것만 본다.
  - 보고는 정한 끝점에만 가고 리다이렉트를 따르지 않는다: `https`가 아니면 보내지 않는 것(클라이언트의 https 전용 설정)과 "프록시를 거친다"(코드는 프록시를 끄지 않고, 의존 라이브러리 `reqwest` 0.13.5의 기본값이 환경 변수를 읽는다).
  - 낮은 판의 노드가 남아 있으면 보내지 않는다: 판을 적지 않은 노드.
  - 켜져 있는데 끝점이 없으면 까닭을 한 번만 적는다: 시험의 단언은 기본 끝점이 없는 빌드에서만 돈다.
  - 노드 설정이 보내는 때와 더 믿을 CA를 정한다: `ca_file`이 틀렸을 때의 두 시나리오(시험은 설정을 만드는 함수의 오류를 본다)와 시스템이 믿는 CA를 그대로 두고 더하는 것(시험은 더한 인증서의 목록만 본다).
  - CLI는 텔레메트리 명령마다 API 하나를 부른다: "설정에 끝점이 없다"의 단언은 기본 끝점이 있는 빌드에서만 그 갈래를 본다. "JSON으로 받는다"는 세 노드 시험이 `status.telemetry`만 꺼내 쓴다.
  - 웹은 보낼 보고를 보이고 확인을 받은 뒤에만 켜기를 저장하게 한다: "끈다"의 대화상자가 없는 것, "카드의 상태"의 마지막 전송 시각의 값(시험은 "없음"이 아닌 것만 본다)과 오류가 없을 때 그 줄이 없는 것.
- **근거가 `코드`인데 일부만 보는 시험이 있는 것**:
  - 리더만 보고를 보낸다: `crates/orbivisord/tests/subscription.rs::the_leader_reports_once_even_after_a_failover`가 일반 노드 둘과 위트니스 하나에서 받은 보고가 하나인 것과 `nodes`의 값을 단언한다.
    누가 보냈는지는 보지 않는다(다른 노드가 먼저 보내도 `last_sent_at`이 적히면 하나다). "리더임을 확인하지 못한다"를 보는 시험은 없다.
  - 보내는 보고는 미리 보기와 같은 셈으로 만든다: `crates/orbivisor-api/tests/telemetry_reporter.rs::sends_once_and_records_the_time`이 받은 본문의 `schema`·`id`·`nodes.total`을, 위의 세 노드 시험이 `nodes`와
    `subscription`을 본다. 미리 보기의 답과 견주는 시험은 없다.
- **다루지 않는 것**:
  - `PATCH /settings`의 공통 틀(모르는 칸, `If-Match`, 섞인 판에서 `telemetry` 절을 409로 거절하는 것, 응답에서 키를 빼는 것) — `cluster-settings`. 설정 이력 — `config-history`
  - 설정 카드의 공통 틀(저장 막대, 관리자의 화면 진입 조건, 설정 찾기) — `settings-ui`
  - 라이선스 키의 검증과 이 클러스터의 구독 수준을 고르는 규칙(키가 여럿이거나, 끝났거나, 아직 시작하지 않았거나, 다른 클러스터에 묶인 때) — `license`. 업데이트 채널 — `node-updates`. 판을 비교하는 규칙 — `version-compat`
  - 상태 백업에 담기는 것 — `state-backup`, 되살리기와 복구 보류 중 쉬는 일 — `cluster-restore`. 클러스터 만들기와 합류의 차례 — `cluster-membership`
  - 끝점·켜기·id 새로 만들기의 감사 줄 — `audit-recording`. 매니페스트의 `telemetry` 절 — `declarative-apply`. 원격 중계에서 이 경로를 관리자만 쓰는 것 — `remote-proxy`
  - 보고를 받는 수집 서버는 제품 밖이다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음. 결함 의심은 없다):
  - 의문: 상태 백업으로 되살린 클러스터가 옛 보고 id로 보고를 보낸다. 지금 동작 — 되살리기는 클러스터와 노드의 기록만 고쳐 켜짐, 끝점, 보고 id, `last_sent_at`이 백업 때의 값으로 남고, 리더의 회차는 복구 보류를 보지 않는다.
    그래서 보류 중에도 기록된 모든 노드의 판이 이 빌드 이상이고 백업의 `last_sent_at`에서 `interval`이 지났으면 보낸다. 원래 클러스터가 아직 돌면 둘이 같은 id로 보낸다. 까닭 — 보류의 취지는 옛 상태를 믿고 켜거나 옮기거나 지우지
    않는 것이라 보고는 그 말에 걸리지 않지만, 쉬는 일의 목록(`crates/orbivisor-api/src/restore_hold.rs`의 머리 주석, 안내서 `docs/guide/patching.md`, `cluster-restore`)에도 텔레메트리의 말이 없어 의도인지 알 수 없다. 앵커 —
    `crates/orbivisor-cluster/src/restore.rs::rewrite_objects`, `crates/orbivisor-api/src/telemetry.rs::tick`.
  - 의문: 이미 시작한 회차는 끄기, id 새로 만들기, 끝점 바꾸기를 따르지 않는다. 지금 동작 — 켜짐·끝점·id는 회차 처음에 한 번만 읽으므로, 그 뒤에 끄거나 id를 새로 만들거나 끝점을 바꿔도 만들던 보고 하나는 옛 id로 옛 끝점에 갈 수 있고
    결과도 `status.telemetry`에 적힌다(요청 하나의 제한은 30초). 다음 회차부터는 새 값을 따른다. 까닭 — 이 예외를 말한 문서나 주석이 없다. 앵커 — `crates/orbivisor-api/src/telemetry.rs::tick`.
  - 의문: 끝점을 고치거나 껐다가 켜도 앞 실패의 기다림이 남는다. 지금 동작 — 다시 보낼 시각은 리더의 메모리에 있고 성공했을 때만 지워져, 틀린 끝점을 고친 뒤에도 최대 `retry`(기본 1시간) 동안 보내지 않고 옛 `last_error`를 보인다.
    리더가 바뀌거나 데몬을 다시 시작하면 풀린다. 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/telemetry.rs::due`, `crates/orbivisor-api/src/telemetry.rs::tick`.
  - 의문(대장 `Q-1769`): 보내기 전에 멈춘 까닭을 관리자가 볼 수 없다. 지금 동작 — 낮은 판의 노드, 설정 읽기 실패, id 쓰기 실패, 보고 만들기 실패는 `status.telemetry`에 남지 않아, 켜져 있고 오류도 없는데 보고만 가지 않는다. 까닭 — 끝점이 없는 때는
    `last_error`에 적는다. 앵커 — `crates/orbivisor-api/src/telemetry.rs::tick`.
  - 의문: 끝점을 정하지 않으면 보고가 갈 주소를 켜기 전에 볼 수 없다. 지금 동작 — 설정과 미리 보기에는 빌드 기본 끝점이 없고, 웹은 "있으면 그것을 씀"이라고만 하며, CLI는 노드가 아니라 자기 빌드의 값을 보여 노드의 빌드와 다르면
    틀린 주소나 `none`을 보인다. 까닭 — 켜기 전에 보낼 것을 그대로 보인다는 기능에서 받는 곳만 빠진다. CLI가 자기 빌드의 값을 보이는 것은 설계 §4.6이 정했다. 앵커 —
    `crates/orbivisorctl/src/cli.rs::telemetry_lines`, `crates/orbivisor-api/src/telemetry.rs::preview_telemetry`.
  - 의문: 끝점의 경로나 질의에 비밀을 두면 루트의 `cluster.read`가 있는 사용자가 본다. 지금 동작 — 검사는 사용자 정보만 막고, `GET /settings`의 끝점과 연결 오류의 `last_error`에 주소 전체가 든다. 까닭 — 같은 응답이 관리자가 아니면
    이미지 카탈로그의 URL을 가리고, 경보 보내기는 오류 글에서 URL을 뺀다. 안내서는 사용자 정보만 말한다. 앵커 — `crates/orbivisor-api/src/settings.rs::check_endpoint`, `crates/orbivisor-api/src/telemetry.rs::send`.
  - 의문: 시계가 앞선 리더가 보내면 그 시각에서 `interval`이 지날 때까지 어느 리더도 보내지 않는다. 지금 동작 — `last_sent_at`이 지금보다 뒤인 때를 가리지 않는다. 앵커 — `crates/orbivisor-api/src/telemetry.rs::due`.
  - 의문: `ca_file`이 틀린 노드의 합류는 토큰을 쓰고 예비 멤버로 더해진 뒤에 실패한다. 지금 동작 — 받는 쪽이 토큰을 지우고 노드를 learner로 더해 인증서를 준 다음에야 새 노드가 `ca_file`을 읽는다. 새 노드는 클러스터에 들지 않은
    채로 남고, 고친 뒤에는 새 토큰이 있어야 한다. 까닭 — 포트가 쓰이는지는 토큰을 쓰기 전에 본다. 앵커 — `crates/orbivisord/src/main.rs::become_member`, `crates/orbivisord/src/member.rs::start_inner`.
  - 의문: SDN 네트워크가 `bridge`로 세어진다. 지금 동작 — `vxlan`도 `vlan`도 없는 네트워크는 모두 `bridge`라 리눅스 브리지를 쓰지 않는 SDN 네트워크도(물리 망의 VLAN 태그가 있어도) 여기에 든다. 까닭 — 네트워크는
    `bridge`·`vxlan`·`sdn` 가운데 하나인데 보고는 둘만 가린다. 안내서가 "그 밖은 `bridge`"라고 적어 결함으로 보지 않았다. 앵커 — `crates/orbivisor-api/src/telemetry.rs::build_report`,
    `crates/orbivisor-types/src/network.rs::NetworkSpec`.
  - 이미 대장에 있는 것: 처음 켤 때 id를 쓰지 못하면 오류로 답하지만 켜기는 저장돼 있다(`Q-573`). 이때도 리더가 id를 먼저 적고 보낸다. 텔레메트리를 바꾼 감사 줄에는 설명이 없다(`Q-569`, id 새로 만들기는 `Q-905`).
    안내서의 텔레메트리 "설정"은 설정을 로그인한 누구나 읽는다고 하지만 루트의 `cluster.read`가 있어야 한다(`D-458`).
