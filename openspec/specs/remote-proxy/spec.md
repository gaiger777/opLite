# remote-proxy

> 기준 main `79184548` (2026-12-27) · 도메인 cluster · 계보 계획 37, 90 · 안내서 `docs/guide/backup.md#원격-클러스터`, `docs/guide/fleet.md#쓸-수-있는-때와-권한`, `docs/guide/fleet.md#원격-화면에-들어가기`

## Purpose

이 클러스터의 노드가 등록된 원격 클러스터의 API·watch·콘솔을 저장한 토큰으로 대신 부르는 중계다. 사용자는 이 클러스터의 CLI와 웹에서
원격의 VM을 보고 켜고 끄며, 여러 클러스터 보기의 원격 화면(`fleet-remote-screens`)도 이 중계 위에서 돈다. 이 클러스터의 권한을 먼저 보고, 원격이
토큰 주인의 권한을 다시 본다. 원격의 등록과 토큰은 `remotes`가 다룬다.

## Requirements

### Requirement: 중계는 저장한 토큰으로 요청을 그대로 옮긴다

API는 `* /remotes/{key}/api/{*path}`를 받으면 그 원격의 `/api/v1/{path}`로 메서드·쿼리·본문을 저장한 토큰으로 보내고 상태와 본문을 그대로
흘려 돌려줘야 한다(SHALL).

#### Scenario: 읽기와 VM 동작

- **WHEN** 관리자가 `GET /remotes/dr/api/vms`와 `POST /remotes/dr/api/vms/web/actions/start`를 부른다
- **THEN** 앞은 원격의 VM 목록 200, 뒤는 원격이 만든 Task의 202이고 원격의 `web`이 켜진다

#### Scenario: 원격 쪽 권한은 토큰 주인이 정한다

- **GIVEN** 원격의 `viewer` 사용자 토큰으로 등록했다
- **WHEN** 이 클러스터의 관리자가 원격 VM의 시작을 중계로 부른다
- **THEN** 원격의 403 `forbidden`이 그대로 오고 VM은 꺼진 채다

#### Scenario: 원격의 오류

- **WHEN** 원격에 없는 VM을 읽는다
- **THEN** 원격의 404 `not_found`가 그대로 온다

### Requirement: 관리자가 아니면 허용한 자원만 중계로 읽는다

API는 허용 목록의 경로를 `GET`·`HEAD`로 부르는 중계에는 루트의 `cluster.read`를, 그 밖의 경로와 메서드에는 루트의 `cluster.admin`을
요구해야 한다(SHALL).

#### Scenario: 허용한 경로

- **WHEN** `viewer`가 원격의 `vms`, `nodes`, `cluster`, `version`, `alerts`, `folders/f1/usage`, `fleet/summary`, `license`, `auth/whoami`를 읽는다
- **THEN** 이 클러스터의 확인을 지난다

#### Scenario: 허용하지 않은 경로

- **WHEN** `viewer`가 `users`, `tokens`, `audit`, `remotes`, `auth/sessions`, `license/report`, `folders/f1/grants`, 모르는 경로를 읽는다
- **THEN** 403 `forbidden`이다
- **AND** 경로 조각은 퍼센트 인코딩을 풀어 보므로 `%75sers`도 403이다

#### Scenario: 바꾸는 요청

- **WHEN** `operator`가 원격 VM의 시작이나 지우기를 중계로 부른다
- **THEN** 403이고 원격에는 요청이 가지 않는다

### Requirement: 점 조각과 빈 조각이 든 중계 경로는 거절한다

API는 중계 경로의 조각이 퍼센트 인코딩을 푼 뒤 `.`이나 `..`이거나 비어 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 막는 경로와 막지 않는 경로

- **WHEN** 관리자가 `vms/../nodes`, `vms/%2e%2E/nodes`, `vms//web`, `vms/`를 중계로 읽는다
- **THEN** 모두 400 `invalid_request`다
- **AND** 이름에 점이 든 `vms/a.b`는 원격까지 간다

### Requirement: 중계는 정한 헤더만 옮기고 본문이 이 클러스터의 화면으로 실행되지 않게 한다

API는 중계 요청에 `Content-Type`·`Content-Length`·`If-Match`·`Accept`만, 응답에 `Content-Length`·`ETag`·`Retry-After`·
`Content-Disposition`만 옮기고, JSON이 아닌 본문은 `application/octet-stream`으로, 모든 응답은 `X-Content-Type-Options: nosniff`와
`Content-Security-Policy: default-src 'none'; sandbox`로 돌려줘야 한다(SHALL).

#### Scenario: JSON과 그 밖의 본문

- **WHEN** 원격의 `vms`(JSON)와 `cluster/ca`(PEM)를 중계로 읽는다
- **THEN** `Content-Type`은 각각 `application/json`과 `application/octet-stream`이고 둘 다 위의 두 보안 헤더가 있다

#### Scenario: 이 클러스터의 자격

- **WHEN** 쿠키·`Origin`·`Authorization`이 든 요청을 중계한다
- **THEN** 셋 모두 원격에 가지 않고 `Authorization`은 저장한 토큰으로 채워진다

### Requirement: 연결 실패와 토큰 거절은 원격의 문제로 알린다

API는 중계에서 원격에 닿지 못하면 502 `remote_unreachable`로, 원격이 저장한 토큰을 401로 거절하면 502 `remote_unauthorized`로 답하고,
WebSocket이면 같은 코드를 닫는 번호 `4502`로, 원격의 그 밖의 4xx·5xx 거절을 `4000 + 상태`와 원격의 오류 코드로 알려야 한다(SHALL).

#### Scenario: 원격이 꺼졌거나 토큰이 지워졌다

- **WHEN** 원격이 멈춘 뒤, 또는 원격에서 토큰을 지운 뒤 `GET /remotes/dr/api/vms`를 부른다
- **THEN** 502 `remote_unreachable`, 502 `remote_unauthorized`다(뒤의 메시지는 `orbivisorctl remote set --token-file`을 안내한다)

#### Scenario: WebSocket 거절

- **WHEN** 원격이 콘솔을 403 `forbidden`으로, watch를 400 `invalid_request`로 거절한다
- **THEN** 브라우저 연결을 받은 뒤 `4403` `forbidden`, `4400` `invalid_request`로 닫는다
- **AND** 원격이 3xx처럼 4xx·5xx가 아닌 상태로 답하면 `4502` `remote_unreachable`이다

#### Scenario: 토큰 거절은 이 클러스터의 로그아웃이 아니다

- **WHEN** CLI와 웹이 원격 VM 목록에서 502 `remote_unauthorized`를 받는다
- **THEN** CLI는 그 메시지를 그대로 보이고 다시 로그인하라고 하지 않으며, 웹은 로그아웃하지 않고 까닭을 보인다
- **AND** 중계가 401로 답하면 이 클러스터의 세션이 끝난 것으로 본다

### Requirement: 중계한 변경은 두 클러스터의 감사에 남고 보낸 사람을 알린다

API는 `GET`·`HEAD`·`OPTIONS`가 아닌 중계를 감사에 원격 이름과 경로로 남기고, 모든 중계 요청에 `X-Orbivisor-On-Behalf-Of:
<이 클러스터>/<사용자>`를 붙이며, 이 머리를 받은 클러스터는 권한에 쓰지 않고 감사 설명에만 남겨야 한다(SHALL).

#### Scenario: VM 시작을 중계한다

- **GIVEN** 이 클러스터의 이름은 `test`다
- **WHEN** 관리자 `admin`이 원격 `dr`의 VM `web`을 중계로 시작한다
- **THEN** 이 클러스터의 감사는 `action` `POST /remotes/{key}/api/{*path}`, 대상 `remotes/dr`, 설명 `remote=dr POST /vms/web/actions/start`다
- **AND** 원격의 감사는 사용자가 토큰 주인이고 설명에 `on-behalf-of=test/admin`이 있다

#### Scenario: 한글 이름

- **WHEN** 사용자 이름에 보이는 ASCII가 아닌 글자나 `%`가 있다
- **THEN** 그 바이트를 퍼센트 인코딩해 보내고, 받는 쪽은 200바이트까지만 남긴다

#### Scenario: 허브의 이름을 바꿨다

- **WHEN** 표시 이름이 `east`인 허브의 `alice`가 요청을 중계한다
- **THEN** 보낸 사람은 `east/alice`로 전달한다. 표시 이름이 없으면 최초 이름을 쓴다

### Requirement: watch 중계는 구독한 종류로 권한을 정한다

API는 `GET /remotes/{key}/api/watch`를 원격의 watch에 WebSocket으로 잇되, `kinds`가 비지 않고 모두 허용한 종류이면 루트의 `cluster.read`를,
아니면 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 원격의 사건

- **WHEN** `viewer`가 `kinds=vm,task`로 잇고 원격에 VM `web`이 생긴다
- **THEN** `type` `put`, `kind` `vm`인 사건이 온다

#### Scenario: 허용하지 않은 종류

- **WHEN** `viewer`가 `kinds=vm,grant`나 `kinds=group`으로 잇는다
- **THEN** 연결 전에 403이다

#### Scenario: WebSocket이 아닌 요청

- **WHEN** 관리자가 같은 경로를 보통 `GET`으로 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 한쪽이 닫는다

- **WHEN** 열린 watch나 콘솔 중계에서 원격이 연결을 닫는다
- **THEN** 원격이 보낸 닫는 번호와 까닭 그대로 브라우저 쪽도 닫는다
- **AND** 브라우저가 닫으면 원격 쪽도 닫고, 사이에서는 글과 바이너리 프레임만 옮긴다

### Requirement: 콘솔 중계는 루트의 콘솔 권한을 열린 동안 다시 본다

API는 `GET /remotes/{key}/api/vms/{vm}/console`에 루트의 `cluster.read`와 `vm.console`을 요구하고, 열린 동안 2초마다 `vm.console`을 다시 보아
잃었으면 `4403` `forbidden`으로 닫으며, 열기를 성공과 실패 모두 감사 `remote.console`로 남겨야 한다(SHALL).

#### Scenario: 콘솔을 연다

- **WHEN** 관리자가 원격 `dr`의 VM `web` 콘솔을 연다
- **THEN** 원격 VNC의 바이트가 양쪽으로 오가고 감사는 `remote.console`, 상태 101, 대상 `remotes/dr`, 설명 `remote=dr vm=web`이다

#### Scenario: 권한이 없거나 잃었다

- **WHEN** `viewer`가 콘솔을 열거나, `operator`가 연 뒤 역할이 `viewer`로 내려간다
- **THEN** 앞은 403이고 뒤는 `4403` `forbidden`으로 닫힌다

### Requirement: 노드마다 원격 하나에 WebSocket 중계를 32개까지 연다

API는 이 노드가 그 원격에 연 watch·콘솔 중계가 이미 32개이면 429 `too_many_connections`와 `Retry-After: 10`으로 거절해야 한다(SHALL).

#### Scenario: 33번째 연결

- **GIVEN** 원격 `dr`에 watch 중계가 32개 열려 있다
- **WHEN** 하나를 더 연다
- **THEN** 429이고, 하나를 닫으면 다시 열 수 있다

### Requirement: CLI는 원격 VM을 중계로 보고 원격의 Task를 기다리지 않는다

CLI는 `remote vms`와 `remote vm`으로 중계를 불러 원격 VM을 보이거나 켜고 끄고, 원격이 만든 Task를 기다리지 않고 요청했다는 것과 Task의 id만
출력해야 한다(SHALL).

#### Scenario: 원격 VM을 끈다

- **WHEN** `remote vm dr stop web --force`를 실행한다
- **THEN** 중계로 `vms/web/actions/stop?mode=force`를 부르고 `vm web on remote dr: force stop requested (task <id>)`를 출력한다
- **AND** `start --force`는 `--force is only for stop`으로 실패한다

#### Scenario: 원격 VM 목록

- **WHEN** `remote vms dr`을 실행한다
- **THEN** `GET /remotes/dr/api/vms`를 불러 `vm list`와 같은 열로 보인다

### Requirement: 웹은 원격의 VM 목록을 중계로 보이고 관리자만 켜고 끈다

웹 화면 `/remotes/:name`은 원격의 VM 목록을 중계로 10초마다 읽어 보이고, `cluster.admin`이 있는 사용자에게만 시작·종료·강제 정지를 보이며,
원격이 만든 Task를 지켜보지 않고 요청했다고만 알려야 한다(SHALL).

#### Scenario: 강제 정지

- **WHEN** 관리자가 `/remotes/dr`에서 `web`의 강제 정지를 고르고 확인한다
- **THEN** 확인한 뒤에만 중계로 `stop?mode=force`를 부르고 요청했다고 알린다
- **AND** 이미 멈춘 VM의 종료는 고를 수 없다

#### Scenario: 읽기만 되는 사용자

- **WHEN** `viewer`가 같은 화면을 연다
- **THEN** VM 목록은 보이고 동작 메뉴는 없다

#### Scenario: 다시 읽지 못했다

- **WHEN** 목록을 한 번 읽은 뒤 다음 읽기가 실패한다
- **THEN** 마지막으로 읽은 목록을 두고 까닭을 함께 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 중계는 저장한 토큰으로 요청을 그대로 옮긴다 | `crates/orbivisor-api/src/remote_proxy.rs::proxy` | `crates/orbivisor-api/tests/remotes.rs::the_proxy_reads_and_changes_the_remote` `crates/orbivisor-api/tests/remotes.rs::proxied_changes_need_an_admin_here_and_the_token_role_there` | 시험 |
| 관리자가 아니면 허용한 자원만 중계로 읽는다 | `crates/orbivisor-api/src/remote_proxy.rs::readable` `crates/orbivisor-api/src/remote_proxy.rs::READABLE` `crates/orbivisor-api/src/remote_proxy.rs::FOLDER_ADMIN` | `crates/orbivisor-api/tests/remotes.rs::non_admins_read_only_listed_remote_resources` `crates/orbivisor-api/src/remote_proxy.rs::non_admins_read_only_listed_paths` | 시험 |
| 점 조각과 빈 조각이 든 중계 경로는 거절한다 | `crates/orbivisor-api/src/remote_proxy.rs::check_path` | `crates/orbivisor-api/tests/remotes.rs::the_proxy_refuses_dot_empty_and_plain_watch_and_console_paths` | 시험 |
| 중계는 정한 헤더만 옮기고 본문이 이 클러스터의 화면으로 실행되지 않게 한다 | `crates/orbivisor-api/src/remote_proxy.rs::response_headers` `crates/orbivisor-api/src/remote_proxy.rs::REQUEST_HEADERS` | `crates/orbivisor-api/tests/remotes.rs::proxied_responses_cannot_run_in_the_browser` `crates/orbivisor-api/src/remote_proxy.rs::only_listed_headers_cross` | 시험 |
| 연결 실패와 토큰 거절은 원격의 문제로 알린다 | `crates/orbivisor-api/src/remote_proxy.rs::proxy` `crates/orbivisor-api/src/remote_proxy.rs::refusal` `web/src/remotes/remotes.ts::proxy` | `crates/orbivisor-api/tests/remotes.rs::the_proxy_answers_502_when_the_remote_is_down` `crates/orbivisor-api/tests/remotes.rs::a_refused_remote_token_is_a_502` `crates/orbivisor-api/src/remote_proxy.rs::remote_refusals_become_close_reasons` `crates/orbivisorctl/src/cli.rs::a_refused_remote_token_is_not_a_login_problem` `web/src/remotes/RemotePage.test.tsx` | 시험 |
| 중계한 변경은 두 클러스터의 감사에 남고 보낸 사람을 알린다 | `crates/orbivisor-api/src/remote_proxy.rs::on_behalf_of` `crates/orbivisor-api/src/audit.rs::on_behalf_of` `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-types/src/cluster.rs::shown_name` | `crates/orbivisor-api/tests/remotes.rs::proxied_changes_are_audited_here` `crates/orbivisor-api/src/remote_proxy.rs::on_behalf_of_is_percent_encoded` `crates/orbivisor-api/src/audit.rs::on_behalf_of_keeps_visible_ascii_only` | 시험 |
| watch 중계는 구독한 종류로 권한을 정한다 | `crates/orbivisor-api/src/remote_proxy.rs::relay` `crates/orbivisor-api/src/remote_proxy.rs::watch_readable` `crates/orbivisor-api/src/remote_proxy.rs::WATCH_READABLE` `crates/orbivisor-api/src/remote_proxy.rs::pipe` | `crates/orbivisor-api/tests/remotes.rs::the_proxy_relays_watch_events` `crates/orbivisor-api/src/remote_proxy.rs::watch_kinds_decide_who_may_subscribe` | 시험 (실기 미확인) |
| 콘솔 중계는 루트의 콘솔 권한을 열린 동안 다시 본다 | `crates/orbivisor-api/src/remote_proxy.rs::relay` `crates/orbivisor-api/src/remote_proxy.rs::revoked` `crates/orbivisor-api/src/console.rs::RECHECK` | `crates/orbivisor-api/tests/remotes.rs::the_proxy_relays_the_console` | 시험 (실기 미확인) |
| 노드마다 원격 하나에 WebSocket 중계를 32개까지 연다 | `crates/orbivisor-api/src/remote_proxy.rs::SocketSlot` `crates/orbivisor-api/src/remote_proxy.rs::MAX_SOCKETS` | `crates/orbivisor-api/tests/remotes.rs::websocket_relays_are_capped_per_remote` | 시험 (실기 미확인) |
| CLI는 원격 VM을 중계로 보고 원격의 Task를 기다리지 않는다 | `crates/orbivisorctl/src/cli.rs::remote` `crates/orbivisorctl/src/cli.rs::remote_vm_action` | `crates/orbivisorctl/src/cli.rs::remote_commands_call_the_api` `crates/orbivisorctl/src/cli.rs::parses_remote_commands` | 시험 |
| 웹은 원격의 VM 목록을 중계로 보이고 관리자만 켜고 끈다 | `web/src/remotes/RemotePage.tsx::RemotePage` `web/src/remotes/remotes.ts::remoteVmAction` | `web/src/remotes/RemotePage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 37이 HTTP 중계와 그것을 쓰는 CLI·웹을 만들었다.
  - 계획 90(설계 `docs/superpowers/specs/2026-12-06-fleet-design.md`)이 허용 목록 확장, watch·콘솔 중계, `X-Orbivisor-On-Behalf-Of`를 더했다.
- **실기 확인**: `docs/guide/fleet.md`의 한계 목록은 웹 들어가기·콘솔 중계를, `docs/superpowers/plans/2026-12-06-plan90-fleet.md`의 "90-10 실험실"
  "하지 않은 것"은 들어가기 watch·콘솔 중계를 실험실에서 확인하지 않았다고 적었다. 32개 한도는 이 중계에만 걸리므로 함께 미확인으로 본다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md` 원격 클러스터 절의 한계 — watch와 콘솔은 중계하지 않고, 누가 요청했는지는 이 클러스터의 감사에만 있다 — 둘 다 중계하고 원격 감사에도
    `on-behalf-of=`가 남는다(같은 절의 앞부분은 맞게 적었다).
  - 같은 절 orbivisorctl — `-o json`이면 API 응답 그대로다 — `remote vm`은 늘 글로 출력하고, `remote vms`는 항목 배열만 낸다.
  - `docs/guide/fleet.md` 쓸 수 있는 때와 권한 — 중계 WebSocket은 모든 노드가 기능을 알릴 때만 받고 아니면 409 `cluster_upgrading`이다 —
    중계는 노드의 기능을 보지 않는다.
  - fleet 설계 §7.5 — 원격 쪽 감사는 `console.open`이다 — `GET /vms/{key}/console`이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 연결 실패와 토큰 거절은 원격의 문제로 알린다: 이 클러스터의 401 뒤 CLI의 안내.
  - watch 중계는 구독한 종류로 권한을 정한다: "한쪽이 닫는다".
  - 콘솔 중계는 루트의 콘솔 권한을 열린 동안 다시 본다: 열지 못한 시도의 감사.
  - 노드마다 원격 하나에 WebSocket 중계를 32개까지 연다: `Retry-After`와 오류 코드.
  - 웹은 원격의 VM 목록을 중계로 보이고 관리자만 켜고 끈다: 10초 간격, "다시 읽지 못했다".
- **다루지 않는 것**:
  - 원격의 등록·바꾸기·지우기, 저장한 토큰의 보관과 교체, 저장한 CA 하나만 믿는 연결, 단계별 시간 제한과 리다이렉트(중계가 307을 받은 때
    포함) — `remotes`
  - 이 중계 위에서 여는 들어가기 화면 `/fleet/c/*` — `fleet-remote-screens`
  - 이 클러스터 VM의 콘솔 — `vm-console`, watch의 공통 규칙 — `watch-stream`
  - 감사 기록의 공통 규칙 — `audit-recording`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `D-40`: 허용 목록이 watch에는 `volume-snapshot`을 두고 읽기에는 `volume-snapshots`를 두지 않았다. 관리자가 아니면 원격의 사건은
    구독하지만 목록은 403이다. 요구사항의 시나리오에는 쓰지 않았다.
  - 결함 의심: 중계의 읽기 허용 목록이 경로의 첫 조각만 본다. 지금 동작 — `nodes`·`cluster`·`vms`로 시작하는 모든 읽기가 이 클러스터의
    `cluster.read`로 지난다. 그 아래에는 경로표가 `cluster.admin`을 요구하는 읽기 7개(노드 로그 둘·펜싱·하드웨어 설정, 상태 백업 셋)와
    `vm.console`을 요구하는 VM 로그가 있다. 원격은 토큰 주인의 권한으로 다시 보므로, 앞의 것은 저장한 토큰의 주인이 원격 관리자일 때, VM 로그는 operator일 때도 이 클러스터의
    읽기 권한만으로 지난다. 상태 백업 파일은 암호화된 그대로다.
    의심하는 까닭 — `READABLE`의 주석은 계정·감사 같은 것은 이 클러스터의 관리자만 읽는다고 하고 `folders`와 `license`는 아래 조각을 이미
    뺐다. `docs/guide/backup.md` 원격 클러스터 절의 표는 첫 조각으로 정하는 것 자체를 규칙으로 적었지만, 그 아래에 관리자 전용 읽기와 VM 로그가
    있다는 것과 그 결과는 말하지 않는다. 같은 절은 원격 토큰을 admin이 아니라 보통 operator로 만들라고 한다. 앵커 —
    `crates/orbivisor-api/src/remote_proxy.rs::readable`, `crates/orbivisor-api/src/authz_routes.rs::ROUTES`. 동작은 확신 높음, 결함인지는 중간.
  - 결함 의심: 원격 콘솔은 이 클러스터의 로그인 세션이나 API 토큰이 끝나도 닫히지 않는다(토큰은 대장 `Q-20`). 지금 동작 — 2초마다 루트의 `vm.console`만 다시 본다. 의심하는
    까닭 — 이 클러스터 VM의 콘솔은 같은 간격에 쿠키 세션도 보아 끝났으면 닫고, fleet 설계 §7.5는 지금 콘솔처럼 다시 본다고 했다. 앵커 —
    `crates/orbivisor-api/src/remote_proxy.rs::revoked`, `crates/orbivisor-api/src/console.rs::revoked`. 동작은 확신 높음, 결함인지는 중간.
  - 열린 watch 중계는 이 클러스터의 권한을 잃어도 닫히지 않는다. 계획 90의 90-3은 다시 보기를 콘솔에만 둔다고 의도로 적었지만, 이 클러스터의
    watch는 보임이 바뀌면 `permissions`를 보내고 닫는다. 앵커 — `crates/orbivisor-api/src/remote_proxy.rs::relay`.
  - 퍼센트 인코딩한 `/`가 든 조각은 한 조각으로 보고 그대로 보낸다. 원격의 앞단 프록시가 경로를 다르게 풀 때의 동작은 확인하지 않았다.
