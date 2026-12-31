# cluster-settings

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 32, 182, 192, 200, 195, 201 · 안내서 `docs/guide/getting-started.md#업데이트`

## Purpose

클러스터 설정은 모든 노드가 함께 따르는 값(업데이트 채널, HA, 할당 배율, 보안 정책 등)을 절로 나눠 담은 리소스 하나다. 관리자가 API와 CLI
`settings`, 웹 화면 `/settings`로 읽고 바꾼다. 이 스펙은 모든 절에 걸리는 규칙(권한, 검사, 동시 수정, 섞인 판, 기본값, 감사)을
다룬다. 절 하나하나의 뜻과 범위는 그 절을 가진 capability가, 웹 화면의 틀은 `settings-ui`가 다룬다.

## Requirements

### Requirement: 설정은 클러스터에 하나이고 처음 쓸 때 생긴다

API는 `cluster`라는 이름의 `settings` 리소스 하나만 두고, 리소스가 아직 없으면 `GET /settings`에 기본값을 담은 모양으로 답하며 처음 바꾸는 `PATCH /settings`에서
그 리소스를 만들어야 한다(SHALL).

#### Scenario: 한 번도 쓰지 않았다

- **WHEN** 설정 리소스가 없는 클러스터에서 `GET /settings`를 부른다
- **THEN** 200이고 `id`는 `00000000-0000-0000-0000-000000000000`, `name`은 `cluster`, `revision`은 0, `spec`은 `{"updates": {"channel": "stable"}}`이다
- **AND** 읽기만으로는 리소스가 생기지 않는다

#### Scenario: 처음 바꾸고 다시 바꾼다

- **WHEN** 관리자가 `{"updates": {"channel": "testing"}}`을 보내고, 이어서 `stable`로 되돌린다
- **THEN** 첫 요청은 200이고 새 `id`를 가진 리소스를 만든다
- **AND** 둘째 요청은 같은 `id`를 바꾸고 `revision`이 커진다

### Requirement: 설정은 루트의 클러스터 읽기 권한으로 읽는다

API는 루트의 `cluster.read`가 있는 주체에게만 `GET /settings`를 답해야 한다(SHALL).

#### Scenario: 운영자와 조회 사용자

- **WHEN** 전역 역할이 `operator`나 `viewer`인 사용자가 `GET /settings`를 부른다
- **THEN** 200이다

#### Scenario: 조회 사용자와 설정 화면

- **WHEN** 루트 `cluster.read`는 있으나 `cluster.admin`은 없는 사용자가 웹에서 `/settings`를 연다
- **THEN** 웹에서는 권한 안내를 보인다. 같은 사용자의 `GET /settings`는 허용한다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 `GET /settings`를 부른다
- **THEN** 401 `unauthorized`다

#### Scenario: 전역 역할이 없는 사용자

- **GIVEN** 사용자의 전역 역할이 `none`이고 루트에 받은 권한이 없다
- **WHEN** `GET /settings`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 설정은 클러스터 관리자만 바꾼다

API는 루트의 `cluster.admin`이 없는 주체의 `PATCH /settings`를 어느 절이든 403 `forbidden`으로 거절하고 아무것도 쓰지 않아야 한다(SHALL).

#### Scenario: 운영자와 조회 사용자

- **WHEN** 전역 역할이 `operator`나 `viewer`인 사용자가 `{"updates": {"channel": "testing"}}`을 보낸다
- **THEN** 403 `forbidden`이고 설정 리소스는 생기지 않는다

### Requirement: 라이선스 키는 설정 응답에 싣지 않는다

API는 `GET /settings`와 `PATCH /settings`의 응답에서 저장된 라이선스 키 칸(`subscription`, `licenses`)을 관리자에게도 빼야 한다(SHALL).

#### Scenario: 키를 넣은 클러스터

- **GIVEN** 라이선스 키가 저장돼 있고 다른 절은 기본값이다
- **WHEN** 사용자가 `GET /settings`를 부른다
- **THEN** `spec`은 `{"updates": {"channel": "stable"}}`이고 응답 어디에도 키 문자열이 없다

#### Scenario: API 문서

- **WHEN** `GET /openapi.json`의 문서에서 설정 응답의 스키마 `SettingsSpec`을 본다
- **THEN** `subscription` 칸이 없다

### Requirement: 아는 절을 하나 이상 주어야 한다

API는 바꿀 절이 하나도 없거나, 모르는 칸이나 절이 받지 않는 값이 든 `PATCH /settings`를 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 빈 본문

- **WHEN** 관리자가 `{}`를 보낸다
- **THEN** 400 `invalid_request`이고 메시지는 줄 수 있는 절의 이름을 늘어놓는다

#### Scenario: 모르는 칸과 값

- **WHEN** `{"updates": {"mirror": "x"}}`, `{"telemetry": {"interval": 1}}`, `{"updates": {"channel": "nightly"}}`를 차례로 보낸다
- **THEN** 셋 다 400 `invalid_request`다

#### Scenario: 제 API로만 바꾸는 칸

- **WHEN** 본문에 `subscription`, `licenses`, `image_catalog` 가운데 하나를 담는다
- **THEN** 400 `invalid_request`다

### Requirement: 준 절만 바꾼다

API는 `PATCH /settings`에 준 절만 바꾸고 주지 않은 절은 그대로 두며, 값이 `null`인 절과 칸은 `null`에 지움의 뜻이 있는 `overcommit`(그 안의 노드 덮어쓰기와
그 칸 포함), `login_notice`, `energy.carbon`이 아니면 주지 않은 것으로 다뤄야 한다(SHALL).

#### Scenario: 다른 절은 그대로다

- **GIVEN** `voters`가 3이고 `shutdown_policy`가 `migrate`다
- **WHEN** `{"updates": {"channel": "testing"}}`만 보낸다
- **THEN** 200이고 `voters`는 3, `shutdown_policy`는 `migrate`로 남는다

#### Scenario: 지우는 `null`

- **WHEN** 한도가 켜진 클러스터에 `{"overcommit": null}`을 보낸다
- **THEN** 200이고 응답의 `spec`에 `overcommit`이 없다

#### Scenario: 지우지 않는 `null`

- **WHEN** `{"voters": null}`만 보낸다
- **THEN** 준 절이 없는 것과 같아 400 `invalid_request`다

### Requirement: 한 요청의 절은 함께 저장되거나 하나도 저장되지 않는다

API는 `PATCH /settings`가 담은 모든 절을 저장하기 전에 검사해 한 번의 쓰기로 저장하고, 절 하나라도 거절되면 나머지 절도 저장하지 않아야 한다(SHALL).

#### Scenario: 두 절을 함께 바꾼다

- **WHEN** `{"ha_reserve": {"nodes": 1}, "ha_start_concurrency": 2}`를 보낸다
- **THEN** 200이고 두 절이 같은 `revision`으로 저장된다

#### Scenario: 한 절이 틀렸다

- **WHEN** `{"updates": {"channel": "testing"}, "voters": 4}`를 보낸다
- **THEN** 400 `invalid_request`이고 업데이트 채널도 바뀌지 않는다

#### Scenario: S3가 쓰는 이름과 다른 설정을 함께 보낸다

- **GIVEN** S3가 `s3.example.com`을 쓰고 있다
- **WHEN** 관리자가 `updates`와 함께 `api_names`에 `opl.s3.example.com`을 넣거나 `web_origins`에 `https://s3.example.com:8006`을 넣는다
- **THEN** 400 `invalid_request`이고 업데이트 설정도 쓰지 않는다. 허용 출처에서는 호스트를 뽑아 대조한다

### Requirement: `If-Match`가 지금 판과 다르면 쓰지 않는다

API는 저장된 설정을 읽지 않고 하는 값 검사와 기능 확인을 지난 `PATCH /settings`의 `If-Match`가 지금 `revision`(리소스가 없으면 0)과 다르면, 보낸 값이 저장된 값과 같더라도 412 `revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 낡은 판

- **GIVEN** 설정의 지금 `revision`이 R이다
- **WHEN** `If-Match: R-1`로 바꾸기를 보낸다
- **THEN** 412 `revision_mismatch`이고, 같은 본문을 `If-Match: R`로 보내면 200이다

#### Scenario: 처음 만들기가 겹친다

- **GIVEN** 설정 리소스가 없다
- **WHEN** 같은 바꾸기 32개를 `If-Match: 0`으로 한꺼번에 보낸다
- **THEN** 하나만 200이고 나머지는 모두 412 `revision_mismatch`다(409 `name_taken`이 아니다)

#### Scenario: 숫자가 아닌 `If-Match`

- **WHEN** `If-Match: abc`로 바꾸기를 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 낡은 판과 틀린 값이 겹쳤다

- **GIVEN** 설정의 지금 `revision`이 R이다
- **WHEN** `If-Match: R-1`로 `{"voters": 4}`와 `{"overcommit": {"cpu_pct": 1700}}`을 차례로 보낸다
- **THEN** 앞의 것은 판을 견주기 전에 400 `invalid_request`다
- **AND** 지금 설정에 합친 뒤에야 검사하는 뒤의 것은 400 `invalid_overcommit`이 아니라 412 `revision_mismatch`다

### Requirement: `If-Match`가 없으면 남의 바꿈 위에 다시 합친다

API는 `If-Match` 없는 `PATCH /settings`가 쓰는 사이 설정이 바뀌면 새 설정을 다시 읽어 준 절만 합쳐 쓰기를 열 번까지 되풀이하고, 그래도 겹치면 409 `busy`로 거절해야
한다(SHALL).

#### Scenario: 서로 다른 절을 함께 바꾼다

- **WHEN** 두 관리자가 `If-Match` 없이 `{"voters": 5}`와 `{"shutdown_policy": "migrate"}`를 동시에 보낸다
- **THEN** 둘 다 200이고 두 절이 모두 저장된다

#### Scenario: 열 번 모두 겹쳤다

- **WHEN** 쓰기가 열 번 모두 다른 쓰기와 겹친다
- **THEN** 409 `busy`이고 메시지는 `the settings kept changing while being updated; try again`이다

### Requirement: 같은 값이면 쓰지 않는다

API는 `PATCH /settings`를 적용한 결과가 저장된 설정과 같으면 쓰지 않고 지금 설정을 200으로 답해야 한다(SHALL).

#### Scenario: 바뀌는 값이 없다

- **WHEN** 저장된 설정에 `{"updates": {}}`를 보낸다
- **THEN** 200이고 `revision`이 그대로다

### Requirement: 판을 알리지 않은 노드가 있으면 아무 절도 바꾸지 않는다

API는 상태에 판(`version`)을 적지 않은 노드가 위트니스까지 통틀어 하나라도 있으면, 앞선 값 검사와 기능 확인을 지난 `PATCH /settings`를 어느 절을 담았든
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드 둘이 남았다

- **GIVEN** `old`와 `ancient`가 판을 알리지 않았다
- **WHEN** `{"updates": {"channel": "testing"}}`을 보낸다
- **THEN** 409 `cluster_upgrading`이고 설정은 그대로다(세는 노드와 메시지는 `version-compat`의 "판의 유무로 막을 때는 판을 적지 않은 노드만 본다")
- **AND** 두 노드가 판을 알리면 같은 요청이 200이다

#### Scenario: 앞선 검사가 먼저 거절한다

- **GIVEN** 판도 기능도 알리지 않은 노드가 있다
- **WHEN** `{"voters": 4}`와 `{"lockdown": {"mode": "normal"}}`을 차례로 보낸다
- **THEN** 앞의 것은 400 `invalid_request`, 뒤의 것은 409 `feature_unavailable`이고 둘 다 저장되지 않는다

### Requirement: 처음부터 있던 확장 절은 모든 노드가 이 빌드 이상일 때만 쓴다

API는 이 빌드보다 낮은 판의 노드가 있으면 `enterprise` 채널, `telemetry`, `voters`, 비어 있지 않은 `web_origins`와 `api_names`를 담은 `PATCH /settings`를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 낮은 판의 위트니스가 남았다

- **GIVEN** 판이 `0.0.1~old`인 노드 `old`가 있다
- **WHEN** `{"telemetry": {"enabled": false}}`를 보낸다
- **THEN** 409 `cluster_upgrading`이고 메시지에 `old`가 있다

#### Scenario: 옛 노드도 아는 채널

- **GIVEN** 같은 노드가 남아 있다
- **WHEN** 채널을 `enterprise`로, 이어서 `testing`으로 바꾼다
- **THEN** `enterprise`는 409 `cluster_upgrading`이고 `testing`은 200이다

#### Scenario: 목록을 비운다

- **GIVEN** 같은 노드가 남아 있다
- **WHEN** `{"web_origins": []}`를 보낸다
- **THEN** 이 규칙으로는 막지 않는다

### Requirement: 기능에 딸린 절은 모든 노드가 그 기능을 알릴 때만 쓴다

API는 아래의 해제 예외를 빼고, 절에 딸린 기능을 알리지 않은 노드가 하나라도 있으면 판이 섞였는지와 상관없이 그 절을 담은 `PATCH /settings`를 409로 거절해야 한다(SHALL).

#### Scenario: 메뉴 숨김 목록을 교체한다

- **WHEN** 관리자가 `PATCH /settings`로 `hidden_menus`를 보낸다
- **THEN** 모든 노드가 `role-menus`를 알리면 네 역할의 숨김 목록 전체를 교체한다. 빠진 역할은 비우고 `{}`로 모두 해제한다
- **AND** 역할마다 정렬과 중복 제거 뒤 64개까지 받는다. 영숫자와 하이픈으로 된 1~40자의 미등록 id도 허용하되 `dashboard`는 모두에게, `users`는 관리자에게 숨길 수 없다

#### Scenario: 기능 이름과 절

- **WHEN** 아래 기능을 알리지 않은 노드가 있을 때 그 절을 담아 보낸다
- **THEN** 409 `cluster_upgrading`이다: `ha-placement`(`shutdown_policy`), `fast-ha`(`ha_reserve`, `ha_start_concurrency`), `ha-flap`(`ha_flap`),
  `placement`(`placement`), `metrics-history`(`prometheus`), `two-factor`(`two_factor`), `cpu-models`(`cpu`), `acme`(`acme`), `config-history`(`history`),
  `dr-plans`(`dr_max_parallel`), `metering`(`metering`), `overcommit`(`overcommit`), `power-metrics`(`energy.carbon`), `dpm`(`energy.dpm`),
  `gpu-default-policy`(`gpu_policy`), `image-library`(`images`), `cluster-upgrade`(`migration`), `api-token-policy`(`api_tokens`),
  `role-menus`(`hidden_menus`), `login-policy`(`passwords`, `sessions`, `login_notice`), `audit-hardening`(`audit`, 차단 해제 예외는 아래와 같다)

#### Scenario: 같은 판이지만 기능이 없다

- **GIVEN** 판은 이 빌드와 같고 기능을 하나도 알리지 않은 위트니스 `old`가 있다
- **WHEN** `{"shutdown_policy": "freeze"}`를 보낸다
- **THEN** 409 `cluster_upgrading`이고 메시지는 `some nodes do not support ha placement yet (old); upgrade them first`다

#### Scenario: 다른 절은 막지 않는다

- **GIVEN** 판은 이 빌드와 같고 `overcommit`만 알리지 않은 노드가 있다
- **WHEN** `{"overcommit": null}`과 `{"voters": 3}`을 차례로 보낸다
- **THEN** 앞의 것은 지우기인데도 409 `cluster_upgrading`이고, 뒤의 것은 200이다

#### Scenario: 끄기는 받는 두 절

- **GIVEN** `lockdown`을 알리지 않은 노드가 있다
- **WHEN** `lockdown`의 `mode`를 `normal`로, 이어서 `off`로 보낸다
- **THEN** `normal`은 409 `feature_unavailable`이고 `off`는 200이다
- **AND** `host_trust`도 같은 코드로 답하되 위트니스가 아닌 노드의 `host-trust`만 본다

#### Scenario: 감사 차단을 푼다

- **WHEN** 현재 `audit.on_failure`가 `block`이고 `audit-hardening`을 모르는 노드가 섞였을 때 `{"audit":{"on_failure":"continue"}}`만 보낸다
- **THEN** 다른 검사도 통과하면 기능 누락으로는 거절하지 않는다. 보존 기간까지 함께 주면 이 예외가 없다

#### Scenario: 호스트 신뢰의 추가 기능

- **WHEN** 기능을 모르는 노드가 있는 상태에서 유효한 TPM 제조사 CA를 두거나 비어 있지 않은 실행 감시 키 목록을 저장한다
- **THEN** 위트니스를 포함하여 앞의 경우 `tpm-identity`, 뒤의 경우 `exec-watch`가 필요하며 누락되면 409 `feature_unavailable`이다

### Requirement: 기본값으로 돌아간 절은 저장하지 않는다

API는 바꾼 결과가 기본값과 같은 절을 저장된 설정과 응답에서 빼되, `updates`는 늘 담고 `voters`, `metering`, `overcommit`은 준 값이 기본값(추천값)이어도 남겨야
한다(SHALL).

#### Scenario: 스토리지 균형을 초기화한다

- **WHEN** 모든 노드가 `storage-balance`를 알리고 권한을 가진 사용자가 `storage_balance`에 `mode=recommend`, `threshold=80`, `days=14`, `groups=[]`를 준다
- **THEN** 저장 값에는 그 절을 남기지 않는다. 일부 칸만 주면 현재 설정에 합치며 `groups`를 주면 목록 전체를 바꾼다
- **AND** 이 절만 보낸 경우 감사에 모드·문턱·기간과 `groups=-`를 남긴다. 그룹이 있으면 이름과 풀 목록을 적는다

#### Scenario: 기본값으로 되돌린다

- **GIVEN** `placement`가 `{"policy": "pack", "mode": "auto", "threshold": 20}`이다
- **WHEN** `{"placement": {"policy": "balance", "mode": "recommend", "threshold": 15}}`를 보낸다
- **THEN** 200이고 응답의 `spec`에 `placement`가 없다

#### Scenario: 기본값이어도 남는 절

- **WHEN** `{"voters": 3}`, `{"metering": {"enabled": true}}`, `{"overcommit": {"cpu_pct": 400, "memory_pct": 100}}`을 보낸다
- **THEN** 세 절은 기본값이나 추천값과 같아도 `spec`에 남는다
- **AND** `updates`는 채널이 기본값이어도 `{"channel": "stable"}`로 남는다

### Requirement: 없거나 범위 밖인 저장 값은 기본값으로 읽는다

노드는 저장된 설정에 절이 없으면 그 절의 기본값으로 동작하고, 저장된 값이 지금 판의 범위를 벗어나면 `ha_flap`, `placement`, `history`, `ha_start_concurrency`,
`dr_max_parallel`은 절 전체를, `migration`은 벗어난 칸을, `metering`은 보존 칸들을 기본값으로, `voters`는 고를 수 있는 값(3, 5)으로 바꿔 읽어야 한다(SHALL).

#### Scenario: 절이 없다

- **WHEN** 저장된 설정이 `{}`다
- **THEN** 채널은 `stable`, 투표 멤버 상한은 3, 종료 정책은 `conditional`, 대상 노드마다 동시에 켜는 수는 4다
- **AND** `overcommit`이 없으면 한도가 없고, `metering`이 없으면 아직 켜지 않은 것으로 본다

#### Scenario: 범위 밖의 값

- **WHEN** 저장된 `placement.threshold`가 51이거나 `ha_start_concurrency`가 0이거나 `history.max_per_resource`가 9다
- **THEN** 차례로 배치 설정 전체가 기본값(`balance`, `recommend`, 15), 4, 이력 한도 전체가 기본값(100줄, 365일, 64 MiB)으로 읽힌다

#### Scenario: 일부 칸만 기본값으로 읽는 절

- **WHEN** 저장된 `migration`이 `{"send": 0, "receive": 1}`이고 `metering`이 `{"enabled": false, "hourly_retention_days": 30}`이다
- **THEN** 보내기 수는 기본값 2, 받기 수는 저장된 1로 읽는다
- **AND** 계량은 꺼진 채로 두고 시간별 보존 일수와 보존 햇수를 모두 기본값으로 읽는다

#### Scenario: 고를 수 없게 된 투표 멤버 상한

- **WHEN** 저장된 `voters`가 1, 4, 7이다
- **THEN** 차례로 3, 3, 5로 읽는다

### Requirement: 설정 바꾸기는 감사 로그에 남는다

노드는 로그인한 주체의 `PATCH /settings`를 감사 쓰기 실패로 차단한 요청을 제외하고 성공과 거절 모두 동작 `PATCH /settings`로 감사 로그에 적고, 받아들인 바꾸기가 `energy`, `overcommit`, `cpu`, `metering`,
`prometheus`, `two_factor`, `lockdown`, `migration`, `host_trust`, `api_tokens`, `passwords`, `sessions`, `login_notice`, `images`, `hidden_menus`, `audit` 가운데 꼭 한 절의 값을 바꿨으면
그 절의 이름과 새 값의 요약을 설명에 적어야 한다(SHALL).

#### Scenario: 한 역할의 메뉴 두 개를 숨긴다

- **WHEN** 조회자의 숨김 목록에 `network`와 `storage`만 남도록 설정을 변경한다
- **THEN** 감사 설명은 `settings hidden-menus admin= operator= viewer=network,storage auditor=`이다. 빈 역할도 적고 숨긴 id는 쉼표로 잇는다

#### Scenario: 잠금 모드를 세 번 바꾼다

- **WHEN** `lockdown`을 예외 사용자 `admin`의 `normal`, `strict`, 예외 사용자 `admin`의 `off`로 차례로 바꾼다
- **THEN** 감사 설명은 차례로 `settings lockdown mode=normal except=[admin]`, `settings lockdown mode=strict except=[]`, `settings lockdown mode=off except=[admin]`이다

#### Scenario: 거절된 요청

- **WHEN** `viewer`가 `{"prometheus": {"enabled": true}}`를 보낸다
- **THEN** 감사 로그에 상태 403인 줄이 남고 설명은 없다

#### Scenario: 절은 주었지만 바뀐 값이 없다

- **WHEN** 관리자가 `{"prometheus": {}}`를 보낸다
- **THEN** 감사 로그에 상태 200인 줄이 남고 설명은 없다

#### Scenario: 감사 설정과 차단된 요청

- **WHEN** 관리자가 `audit`만 바꿔 실패 대응을 `block`, 보존 기간을 180일로 정한다
- **THEN** 변경 감사 설명은 `settings audit on_failure=block retention_days=180`이다
- **AND** 이후 로그를 쓰지 못하는 노드에서 503 `audit_unavailable`로 차단한 요청은 거절 수만 올리고 새 감사 줄로 쌓지 않는다

### Requirement: CLI는 저장된 절을 키와 값 줄로 보인다

CLI `settings get`은 `GET /settings`의 `spec`을 점으로 이은 키와 값의 줄로 내고, `--output json`이면 리소스를 그대로 내야 한다(SHALL).

#### Scenario: 기본값만 있다

- **WHEN** 채널만 있는 설정에서 `orbivisorctl settings get`을 부른다
- **THEN** 출력은 `updates.channel: stable` 한 줄이고, 저장되지 않은 절의 줄은 없다

### Requirement: CLI는 준 키만 `PATCH`로 보낸다

CLI `settings set`은 `KEY=VALUE` 인자를 한 `PATCH /settings`의 본문으로 바꿔 `If-Match` 없이 보내고, 모르는 키나 `=`가 없는 인자가 있으면 아무것도 바꾸지 않고
실패해야 한다(SHALL).

#### Scenario: 여러 키를 한 번에

- **WHEN** `orbivisorctl settings set ha_reserve=nodes:1 ha_start_concurrency=8`을 부른다
- **THEN** 본문은 `{"ha_reserve": {"nodes": 1}, "ha_start_concurrency": 8}`이고 성공하면 `settings updated`를 낸다

#### Scenario: 목록을 비운다

- **WHEN** `web_origins=`을 준다
- **THEN** 본문은 `{"web_origins": []}`다

#### Scenario: 모르는 키

- **WHEN** `updates.mirror=x`를 준다
- **THEN** `unknown setting updates.mirror; known: …`로 실패하고 아는 키 25개를 늘어놓는다

#### Scenario: `=`가 없다

- **WHEN** `updates.channel`만 준다
- **THEN** `expected KEY=VALUE, got "updates.channel"`로 실패한다

#### Scenario: 값의 꼴이 틀렸다

- **WHEN** `voters=five`, `ha_start_concurrency=many`, `ha_reserve=hosts:1`을 하나씩 준다
- **THEN** 보내지 않고 차례로 `voters must be 3 or 5 (got "five")`, `ha_start_concurrency must be a number 1-32 (got "many")`,
  `ha_reserve must be none, nodes:N or percent:P (got "hosts:1")`로 실패한다
- **AND** 꼴이 맞고 범위만 틀린 `voters=4`는 보내고 서버가 400 `invalid_request`로 거절한다

#### Scenario: 감사 정책을 바꾼다

- **WHEN** `settings set audit.on_failure=continue audit.retention_days=180`을 실행한다
- **THEN** `audit` 절의 `on_failure`에는 문자열 `continue`, `retention_days`에는 수 180이 들어간다

### Requirement: CLI는 통째로 바꾸는 정책의 나머지 칸을 지금 값으로 채운다

CLI `settings set`은 `two_factor.*` 키를 받으면 지금 설정을 먼저 읽어, 준 칸만 덮은 정책 전체를 보내야 한다(SHALL).

#### Scenario: 영역만 바꾼다

- **GIVEN** 지금 정책이 `{"roles": ["admin"], "rp_id": "opl.example.com"}`이다
- **WHEN** `two_factor.realms=local, corp`를 준다
- **THEN** 본문의 `two_factor`는 `{"roles": ["admin"], "realms": ["local", "corp"], "rp_id": "opl.example.com"}`이다

#### Scenario: 정책을 지운다

- **WHEN** `two_factor=off`를 준다
- **THEN** 본문은 `{"two_factor": {}}`이고, `two_factor=on`은 보내지 않고 실패한다

### Requirement: 노드 간 암호화는 희망 상태와 전환 단계를 함께 기록한다

클러스터 설정의 `wire_encryption`이 없으면 기본 꺼짐으로 읽고 희망 상태와 단계가 모두 초기값이 되었을 때 저장 항목을 빼야 한다(SHALL).

#### Scenario: 끄기 요청과 단계 완료

- **WHEN** 관리자가 `confirm=disable`로 끄기를 요청한다
- **THEN** 먼저 `enabled`를 거짓으로 바꾸고 진행 중인 단계는 남긴다. 전체가 기본값으로 돌아가면 항목을 없앤다
- **AND** 미리보기는 현재 상태만 돌려주며 켜기 기능 검사나 끄기 확인문 검사를 거치지 않는다

### Requirement: 회수 설정의 저장과 생략

기본 설정을 만드는 새 클러스터에서는 메모리 회수를 켜고 명시적인 변경에는 `memory-reclaim` 기능을 확인해야 한다(SHALL).

#### Scenario: 회수만 끄거나 다른 설정만 바꾸는 경우

- **WHEN** `memory_reclaim.enabled`를 거짓으로 바꾼다
- **THEN** 저장값에서 그 칸을 지운다. 다른 설정만 바꾸는 요청에서 이 칸을 보내지 않으면 원래 값을 지킨다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 설정은 클러스터에 하나이고 처음 쓸 때 생긴다 | `crates/orbivisor-api/src/settings.rs::current` `crates/orbivisor-api/src/settings.rs::write` `crates/orbivisor-types/src/settings.rs::SETTINGS_NAME` | `crates/orbivisor-api/tests/settings.rs::settings_default_until_the_first_patch_creates_them` | 시험 |
| 설정은 루트의 클러스터 읽기 권한으로 읽는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/settings.rs::get_settings` `crates/orbivisor-types/src/authz.rs::builtin_privileges` `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::pageVisible` | `crates/orbivisor-api/tests/settings.rs::only_admins_change_settings` `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `web/src/layout/nav.test.ts` | 시험 |
| 설정은 클러스터 관리자만 바꾼다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/authz.rs::kind_privilege` | `crates/orbivisor-api/tests/settings.rs::only_admins_change_settings` | 시험 |
| 라이선스 키는 설정 응답에 싣지 않는다 | `crates/orbivisor-api/src/settings.rs::public` `crates/orbivisor-types/src/settings.rs::SettingsSpec` | `crates/orbivisor-api/tests/subscription.rs::subscription_is_set_shown_and_removed` `crates/orbivisor-api/tests/license.rs::keys_are_added_previewed_and_removed` `crates/orbivisor-api/tests/openapi.rs::openapi_document_is_served_without_login` | 시험 |
| 아는 절을 하나 이상 주어야 한다 | `crates/orbivisor-api/src/settings.rs::SettingsPatch` `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/settings.rs::settings_patch_checks_the_request` | 시험 |
| 준 절만 바꾼다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/settings.rs::OvercommitPatch` `crates/orbivisor-api/src/backup_jobs.rs::present` | `crates/orbivisor-api/tests/settings.rs::voters_are_three_or_five` `crates/orbivisor-api/tests/settings.rs::shutdown_policy_is_written_unless_default_and_waits_for_the_feature` `crates/orbivisor-api/tests/overcommit.rs::overcommit_settings_are_validated_merged_and_cleared` | 시험 |
| 한 요청의 절은 함께 저장되거나 하나도 저장되지 않는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/settings.rs::write` `crates/orbivisor-api/src/ceph_s3.rs::check_api_names` `crates/orbivisor-api/src/two_factor.rs::origin_host` | `crates/orbivisor-api/tests/ceph.rs::an_api_name_under_the_s3_host_is_refused` | 시험 |
| `If-Match`가 지금 판과 다르면 쓰지 않는다 | `crates/orbivisor-api/src/settings.rs::write` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/settings.rs::settings_patch_checks_the_request` `crates/orbivisor-api/tests/settings.rs::concurrent_first_patches_with_if_match_lose_with_412` | 시험 |
| `If-Match`가 없으면 남의 바꿈 위에 다시 합친다 | `crates/orbivisor-api/src/settings.rs::write` | — | 코드 |
| 같은 값이면 쓰지 않는다 | `crates/orbivisor-api/src/settings.rs::write` | `crates/orbivisor-api/tests/settings.rs::settings_default_until_the_first_patch_creates_them` | 시험 |
| 판을 알리지 않은 노드가 있으면 아무 절도 바꾸지 않는다 | `crates/orbivisor-api/src/cluster.rs::require_upgraded` `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/settings.rs::settings_wait_until_every_node_is_upgraded` | 시험 |
| 처음부터 있던 확장 절은 모든 노드가 이 빌드 이상일 때만 쓴다 | `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/telemetry.rs::telemetry_waits_until_every_node_runs_this_build` `crates/orbivisor-api/tests/subscription.rs::the_enterprise_channel_waits_until_every_node_runs_this_build` | 시험 |
| 기능에 딸린 절은 모든 노드가 그 기능을 알릴 때만 쓴다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/settings.rs::check_lockdown` `crates/orbivisor-api/src/settings.rs::check_host_trust` `crates/orbivisor-api/src/settings.rs::check_tpm_policy` `crates/orbivisor-api/src/host_trust.rs::require_everywhere` `crates/orbivisor-types/src/settings.rs::HiddenMenus::checked` | `crates/orbivisor-api/tests/settings.rs::shutdown_policy_is_written_unless_default_and_waits_for_the_feature` `crates/orbivisor-api/tests/settings.rs::ha_reserve_and_start_concurrency_are_checked_and_wait_for_the_feature` `crates/orbivisor-api/tests/settings.rs::lockdown_is_checked_confirmed_and_audited` `crates/orbivisor-api/tests/overcommit.rs::overcommit_waits_for_every_node_to_know_it` `crates/orbivisor-api/tests/host_trust.rs::settings_are_checked` `crates/orbivisor-api/tests/cpu_models.rs::cpu_models_and_flags_are_gated` `crates/orbivisor-api/tests/energy.rs::carbon_settings_are_checked_gated_and_cleared` `crates/orbivisor-api/tests/image_library.rs::image_settings_wait_for_every_node_to_know_image_library` `crates/orbivisor-api/tests/cluster_upgrades.rs::mixed_versions_refuse_upgrades_and_migration_settings` `crates/orbivisor-api/tests/prometheus.rs::turning_it_on_needs_every_node_to_know_metrics_history` `crates/orbivisor-api/tests/two_factor.rs::two_factor_fails_closed_while_a_node_lacks_the_feature` `crates/orbivisor-api/tests/settings.rs::hidden_menus_are_checked_admin_only_and_wait_for_the_feature` | 시험 |
| 기본값으로 돌아간 절은 저장하지 않는다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/settings.rs::SettingsSpec` `crates/orbivisor-api/src/settings.rs::check_storage_balance` | `crates/orbivisor-api/tests/settings.rs::placement_settings_merge_and_wait_for_the_feature` `crates/orbivisor-api/tests/settings.rs::voters_are_three_or_five` `crates/orbivisor-api/tests/overcommit.rs::memory_overcommit_needs_an_acknowledgement_that_is_recorded` `crates/orbivisor-types/src/settings.rs::empty_spec_means_the_stable_channel` `crates/orbivisor-api/tests/storage_balance.rs::settings_are_checked_and_merged` | 시험 |
| 없거나 범위 밖인 저장 값은 기본값으로 읽는다 | `crates/orbivisor-types/src/settings.rs::SettingsSpec` `crates/orbivisor-types/src/admission.rs::limits` `crates/orbivisor-types/src/metering.rs::effective` | `crates/orbivisor-types/src/settings.rs::empty_spec_means_the_stable_channel` `crates/orbivisor-types/src/settings.rs::placement_is_written_only_when_set` `crates/orbivisor-types/src/settings.rs::history_and_acme_are_written_only_when_set` `crates/orbivisor-types/src/settings.rs::voters_are_written_only_when_set` `crates/orbivisor-types/src/settings.rs::shutdown_policy_is_written_only_when_set` `crates/orbivisor-types/src/settings.rs::ha_reserve_and_start_concurrency_are_written_only_when_set` | 시험 |
| 설정 바꾸기는 감사 로그에 남는다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` | `crates/orbivisor-api/tests/settings.rs::lockdown_is_checked_confirmed_and_audited` `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` `crates/orbivisor-api/tests/cpu_models.rs::cpu_settings_are_checked_and_count_the_affected_vms` | 시험 |
| CLI는 저장된 절을 키와 값 줄로 보인다 | `crates/orbivisorctl/src/cli.rs::settings` `crates/orbivisorctl/src/cli.rs::setting_lines` | `crates/orbivisorctl/src/cli.rs::settings_get_and_set` | 시험 |
| CLI는 준 키만 `PATCH`로 보낸다 | `crates/orbivisorctl/src/cli.rs::settings_set_body` `crates/orbivisorctl/src/cli.rs::ha_reserve_value` `crates/orbivisorctl/src/cli.rs::SETTING_KEYS` `crates/orbivisorctl/src/client.rs::patch` | `crates/orbivisorctl/src/cli.rs::settings_set_body_maps_known_keys` `crates/orbivisorctl/src/cli.rs::settings_get_and_set` `crates/orbivisorctl/src/cli.rs::settings_set_two_factor_policy` | 시험 |
| CLI는 통째로 바꾸는 정책의 나머지 칸을 지금 값으로 채운다 | `crates/orbivisorctl/src/cli.rs::settings` `crates/orbivisorctl/src/cli.rs::settings_set_body` | `crates/orbivisorctl/src/cli.rs::settings_set_two_factor_policy` | 시험 |
| 노드 간 암호화는 희망 상태와 전환 단계를 함께 기록한다 | `crates/orbivisor-types/src/settings.rs::SettingsSpec` `crates/orbivisor-api/src/wire_encryption.rs::set_wire_encryption` `crates/orbivisor-api/src/wire_encryption.rs::keep` | `crates/orbivisor-api/tests/wire_encryption.rs::it_is_turned_on_and_off_one_stage_at_a_time` | 시험 |
| 회수 설정의 저장과 생략 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/overcommit_api.rs::install_new_cluster_overcommit` | — | 코드 |

## 확인 메모

- **계보** — 계획 195의 S3 이름 충돌 검사와 계획 201의 관리자 화면 조건을 반영했다. 단일 절의 이름 충돌은 시험에서 확인하고 여러 절을 함께 보냈을 때의 거절 순서는 코드로 확인했다. 상세한 이름 대조는 `api-availability`에서 다룬다.
- **1100a375 대조** — 기능 공지와 숨김 목록 전체 교체, 감사 설명의 역할별 id를 확인했다. 여러 절을 함께 바꿀 때의 감사 설명은 기존 Q-566과 연결된다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-05-install-update-subscription-design.md`와 계획 32가 설정 리소스, `GET /settings`, `PATCH /settings`, CLI `settings get`·`settings set`을 만들었다. 그 뒤의 계획은 절을 하나씩 더했고 절마다 기능 이름으로 막았다.
- **문서와 코드의 차이**:
  - `docs/guide/getting-started.md` 업데이트 "채널", `docs/guide/subscription.md` 텔레메트리 "설정", 설계 2026-11-05, `crates/orbivisor-api/src/settings.rs::get_settings`의 주석 — `GET /settings`는 로그인한 누구나 읽는다 — 루트의 `cluster.read`가 있어야 하므로 전역 역할이 `none`인 사용자는 403이다.
  - CLI 도움말 `settings set --help`의 키 목록 — `two_factor`, `two_factor.roles`, `two_factor.realms`, `two_factor.rp_id`가 없다 — 명령은 네 키를 받는다. `crates/orbivisorctl/src/cli.rs::SETTING_KEYS`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 라이선스 키: API 문서의 스키마에서 `licenses`도 숨기는 것(시험은 `subscription`만 단언한다).
  - 아는 절: "제 API로만 바꾸는 칸", 빈 본문의 메시지. 준 절만: "지우지 않는 `null`".
  - `If-Match`: 저장된 값과 같은 값을 낡은 판으로 보낸 때, "숫자가 아닌 `If-Match`", "낡은 판과 틀린 값이 겹쳤다". 판을 알리지 않은 노드: "앞선 검사가 먼저 거절한다".
  - 이 빌드 이상: `voters`, `web_origins`, `api_names`와 "목록을 비운다".
  - 기능: `dpm`(`energy.dpm`)의 거절을 보는 시험은 찾지 못했다. `config-history`(`history`)는 `crates/orbivisor-api/tests/declarative_kinds_a.rs::settings_history_is_patched_in_range_behind_its_feature`가 409 `cluster_upgrading`까지 본다. `gpu-default-policy`는 섞인 판 업그레이드 시험 `crates/orbivisord/tests/upgrade.rs`가 CLI로 본다. `acme`의 시험은 상태 409만 보고 코드는 보지 않는다. `api-token-policy`와 `login-policy`는 같은 업그레이드 시험이 `api_tokens`와 `passwords`로 코드 `cluster_upgrading`까지 본다. `host_trust`의 위트니스 예외도 시험이 없다. 업그레이드 시험의 그 단언은 앞 판이 그 기능을 모를 때만 돈다(대장 `Q-1791`).
  - 기본값: 기본값 그대로의 `metering`이 남는 것. 저장 값 읽기: "일부 칸만 기본값으로 읽는 절", 범위 밖의 `ha_flap`과 `dr_max_parallel`, `overcommit`과 `metering`이 없을 때.
  - 감사: "거절된 요청"의 상태 403(시험은 설명이 없는 것만 본다)과 "절은 주었지만 바뀐 값이 없다".
- **다루지 않는 것**:
  - 절의 뜻, 범위, 그 절만의 검사와 화면 카드: `updates` — `node-updates`, `subscription`·`licenses` — `license`, `telemetry`(`POST /telemetry/reset-id` 포함) — `telemetry`, `web_origins`·`api_names` — `api-availability`, `voters` — `raft-voters`, `shutdown_policy` — `host-shutdown`, `ha_reserve`·`ha_start_concurrency` — `ha-recovery`, `ha_flap` — `ha-flap`, `placement` — `optimal-placement`, `images`·`image_catalog` — `image-library`, `prometheus` — `prometheus`, `two_factor` — `two-factor`, `cpu`(응답의 `affected_running_vms` 포함) — `cpu-baseline`, `history` — `config-history`, `acme` — `acme-certificates`, `dr_max_parallel` — `dr-runs`, `metering` — `usage-metering`, `overcommit`(API와 CLI) — `overcommit`, `energy` — `energy`(DPM은 `dpm`), `gpu_policy` — `cold-move`, `lockdown`(CLI `settings lockdown` 포함) — `lockdown`, `host_trust`(CLI `settings host-trust` 포함) — `host-trust`, `migration` — `migration-admission`, `api_tokens` — `api-tokens`, `passwords`·`sessions`·`login_notice` — `login-policy`
  - 카탈로그 URL의 비밀 가리기 — `image-library`, 설정 이벤트 — `watch-stream`, 설정 이력과 되돌리기 — `config-history`, 매니페스트로 바꾸기 — `declarative-apply`
  - 판 비교와 기능 알림의 일반 규칙, 판을 적지 않은 노드를 세는 방법과 409의 메시지 — `version-compat`("판의 유무로 막을 때는 판을 적지 않은 노드만 본다"). 설정이 아닌 쓰기가 어느 판정을 쓰는지 — 그 API를 가진 capability. `voters`가 낮은 판에서 막히는 규칙 — `raft-voters`("낮은 판의 노드가 있으면 상한을 바꾸지 않는다")
  - 새 클러스터가 추천 배율을 담은 설정으로 시작하는 것 — `overcommit`. 감사 로그의 저장과 조회 — `audit-log`
  - 웹 설정 화면의 틀(관리자 접근 조건, 카드별 저장, 장과 목차, 설정 찾기, "바꾼 것만", 도움말 칸)과 처음 설정 도우미, 할당 배율 카드 — `settings-ui`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1685`(`declarative-compare`): 라이선스 키를 저장한 값과 다르게 선언해 막힌 계획의 `diff`에 저장한 키가 가려지지 않고 실린다(루트의 `cluster.admin`이 있을 때).
  - 결함 의심: 여러 절을 한 요청으로 바꾸면 감사 설명은 하나만 남는다. 지금 동작 — 절마다 설명을 적는데 적을 때마다 앞의 설명을 덮어써, 보낸 차례가 아니라 코드가 적는 차례의 마지막 것만 남는다. 예를 들어 `overcommit`과 `images`를 함께 보내면 메모리 위험을 확인했다는 설명이 사라지고, `energy`의 `carbon`과 `dpm`을 함께 보내면 `dpm`만 남는다. 의심하는 까닭 — 설계 `docs/superpowers/specs/2026-12-03-overcommit-design.md`는 메모리 위험을 확인한 사람을 감사 줄의 설명에 남긴다고 적었다(설정의 `memory_ack`에는 남는다). 웹은 카드마다 따로 보내므로 API와 CLI에서만 드러난다. 앵커 — `crates/orbivisor-api/src/audit.rs::detail`, `crates/orbivisor-api/src/settings.rs::patch_settings`.
  - 결함 의심: CLI `settings set two_factor.roles=admin two_factor=off`는 앞의 역할을 알리지 않고 버린다. 지금 동작 — 거절하지 않고 `{"two_factor": {}}`를 보내 정책을 지우며, 차례를 바꾸면 역할만 담은 정책을 보낸다. 의심하는 까닭 — `overcommit=off`는 뒤에 배율이 오면 함께 쓸 수 없다고 거절한다. 대장 `Q-8`과 뿌리가 같다. 앵커 — `crates/orbivisorctl/src/cli.rs::settings_set_body`.
  - 의문: `updates`, `telemetry`, `web_origins`, `api_names`, `voters`, `shutdown_policy`, `ha_reserve`, `ha_start_concurrency`, `ha_flap`, `placement`, `acme`, `history`, `dr_max_parallel`, `gpu_policy`의 바꾸기는 감사에 설명이 없어 무엇을 바꿨는지는 같은 요청의 설정 이력에서만 알 수 있다. 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/settings.rs::patch_settings`.
  - 의문: CLI가 `two_factor.*`와 `ha_flap.*`를 읽고 채워 보낼 때 읽은 판을 `If-Match`로 보내지 않아, 그 사이 남이 바꾼 같은 절의 다른 칸을 덮는다. 대장 `Q-494`(CLI `migrations settings`)와 같은 꼴이다. 앵커 — `crates/orbivisorctl/src/cli.rs::settings`.
  - 의문: CLI `settings set`은 `--output json`을 주어도 바뀐 설정이 아니라 `settings updated`를 낸다. 같은 `PATCH /settings`를 쓰는 텔레메트리 명령과 노드 배율 명령은 JSON을 내고 배치 설정 명령은 글자로 답해, 어느 쪽이 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisorctl/src/cli.rs::settings`.
  - 의문: 텔레메트리를 처음 켜면 절을 저장한 뒤 보고 id를 따로 쓴다. 이 둘째 쓰기가 실패하면 응답은 409 `busy` 같은 오류인데 절은 이미 바뀌어 있다. 앵커 — `crates/orbivisor-api/src/settings.rs::write_status`.
  - 의문: 섞인 판이면서 값도 틀린 요청이 400인지 409인지는 절마다 다르다(`dr_max_parallel`은 기능을 먼저, `ha_reserve`는 범위를 먼저 본다). 규칙으로 삼은 곳을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/settings.rs::patch_settings`.
  - `overcommit`의 CLI 키 차례는 대장 `Q-8`, `migration`의 감사 설명은 `Q-493`, 매니페스트가 바꾸지 못하는 절은 `Q-286`에 있다.
- **증분 근거** — 미리보기에서 기능 검사와 확인문 검사를 생략하는지는 코드로 확인했다.

- **코드 대조** — 균형 설정의 감사 상세와 기본 절 생략은 저장 분기에서도 확인했다. 풀 검사와 모드별 동작은 [스토리지 균형](../storage-balance/spec.md)에 적었다.
