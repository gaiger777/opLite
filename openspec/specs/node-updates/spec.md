# node-updates

> 기준 main `439f0bb0` (2026-12-31) · 도메인 lifecycle · 계보 계획 32, 33, 74, 93, 119, 143, 152, 181, 199 · 안내서 `docs/guide/getting-started.md#업데이트`

## Purpose

노드 패키지 업데이트는 노드마다 APT로 올릴 수 있는 패키지를 확인해 노드 상태에 보이고, 관리자가 고른 노드 하나의 패키지를 올린다.
모든 노드가 따르는 채널(`stable`·`testing`·`enterprise`)은 클러스터 설정 하나로 정하고, 노드의 데몬이 저장소 소스 파일과 인증 파일을 그
설정에 맞춘다. 관리자가 API·CLI·웹으로 쓴다. `orbivisor` 패키지가 바뀌면 VM은 계속 돌고 데몬이 다시 시작하며, 다시 시작한 데몬이 올리기를 이어 지켜본다.

## Requirements

### Requirement: 업데이트를 확인하는 노드만 상태에 업데이트 칸을 둔다

노드는 `[updates] enabled`가 켜졌거나, 정하지 않았고 `apt_get` 파일이 있을 때만 등록하면서 `status.updates`를 두고, 꺼진 노드와 위트니스는
그 칸을 비워야 한다(SHALL).

#### Scenario: apt가 있는 노드

- **GIVEN** `[updates]`에 `enabled`가 없고 `/usr/bin/apt-get`이 있다
- **WHEN** 노드가 처음 등록한다
- **THEN** `status.updates`는 `checked_at`이 `null`이고 `packages`가 빈 값이다

#### Scenario: 다시 등록한다

- **GIVEN** 지난 확인 결과가 `status.updates`에 있다
- **WHEN** 데몬이 다시 시작해 등록한다
- **THEN** 결과를 그대로 둔다
- **AND** `enabled = false`로 바꾸고 등록하면 `status.updates`가 없어진다

#### Scenario: 위트니스

- **WHEN** `[updates] enabled = true`인 위트니스가 등록한다
- **THEN** `status.updates`는 없다

### Requirement: 확인은 설치하지 않고 올릴 패키지를 찾는다

노드는 업데이트를 확인할 때 `apt-get update`와 `apt-get -s dist-upgrade`를 차례로 돌려, 흉내 낸 출력의 `Inst` 줄마다 이름·설치된 판·올릴
판을 500개까지 `status.updates.packages`에 적어야 한다(SHALL).

#### Scenario: 올릴 패키지와 새 의존성

- **GIVEN** 흉내 낸 출력에 `Inst orbivisor [0.2.0] (0.2.1 …)`와 `Inst libnew1 (1.0-1 …)`가 있다
- **WHEN** 노드가 확인한다
- **THEN** `packages`는 `orbivisor`(`current` `0.2.0`, `candidate` `0.2.1`)와 `libnew1`(`current` `null`, `candidate` `1.0-1`)이다
- **AND** `checked_at`은 확인한 유닉스 초이고 `error`는 `null`이다

#### Scenario: 돌리는 명령

- **WHEN** 노드가 확인한다
- **THEN** 두 명령 모두 `LANG=C`이고 `-o DPkg::Lock::Timeout=60`으로 다른 apt의 잠금을 60초까지 기다린다

#### Scenario: 500개가 넘는다

- **WHEN** `Inst` 줄이 600개다
- **THEN** 앞의 500개만 담고 `truncated`가 `true`다

#### Scenario: `Inst`가 아닌 줄이 섞여 있다

- **WHEN** 출력에 `Inst` 줄과 `Conf`·`Remv` 줄이 섞여 있다
- **THEN** `Inst` 줄만 읽어 `packages`를 만든다

### Requirement: 실패한 확인은 까닭을 남기고 목록을 비운다

노드는 확인 명령이 실패하면 `status.updates.error`에 명령과 오류 출력의 끝 5줄을 적고 `packages`를 비우며, 요청으로 만든 확인 Task를 같은
까닭으로 실패시켜야 한다(SHALL).

#### Scenario: 저장소를 읽지 못한다

- **GIVEN** `apt-get update`가 오류 출력 7줄을 내고 종료 코드 100으로 끝난다
- **WHEN** `POST /nodes/node1/updates/refresh`의 Task가 돈다
- **THEN** Task는 `failed`이고 `error`는 `apt-get update -q -o DPkg::Lock::Timeout=60 failed (`로 시작해 오류 출력의 끝 5줄로 끝난다
- **AND** `status.updates.error`가 같은 글이고 `packages`는 비었으며 `checked_at`은 적힌다
- **AND** `apt-get -s dist-upgrade`는 돌리지 않는다

### Requirement: 노드는 시작 1분 뒤와 그 뒤 24시간마다 스스로 확인한다

업데이트를 확인하는 노드는 데몬이 시작하고 `first_check`(기본 1분) 뒤에 처음, 그 뒤 `check_interval`(기본 24시간)마다 업데이트를 확인해야
한다(SHALL).

#### Scenario: 첫 확인

- **GIVEN** `first_check`가 50 ms다
- **WHEN** 노드의 업데이트 에이전트가 시작한다
- **THEN** 기다린 뒤 확인해 `checked_at`과 `packages`를 적는다

#### Scenario: 다른 확인이 도는 중이다

- **GIVEN** 요청으로 만든 확인이 돌고 있다
- **WHEN** 주기 확인의 때가 된다
- **THEN** 기다리지 않고 이번 회차를 넘기며 상태를 고치지 않는다

#### Scenario: 0인 간격

- **WHEN** 노드 설정에 `check_interval = "0s"`를 적는다
- **THEN** 설정을 읽지 못한다

### Requirement: 노드는 지워진 판과 업데이트 칸을 되살린다

업데이트를 확인하는 노드는 에이전트가 시작할 때와 확인할 때 자기 상태의 `version`이 비었거나 이 빌드의 판과 다르면, 또는 `updates`가 비었으면
이 빌드의 판과 `updates` 칸을 다시 적어야 한다(SHALL).

#### Scenario: 옛 리더가 두 칸을 지웠다

- **GIVEN** 노드 상태의 `version`과 `updates`가 없다
- **WHEN** 업데이트 에이전트가 시작한다
- **THEN** `version`은 이 빌드의 판이고 `updates`는 빈 값이다

#### Scenario: 도는 동안 지워졌다

- **WHEN** 두 칸이 지워진 뒤 주기 확인이 돈다
- **THEN** `version`과 확인 결과가 함께 적힌다

### Requirement: 채널은 클러스터에 하나이고 기본은 stable이다

API는 설정 `updates`의 `channel`로 `stable`·`testing`·`enterprise`만 받고, 정하지 않은 클러스터의 채널을 `stable`로 답해야 한다(SHALL).

#### Scenario: 한 번도 바꾸지 않았다

- **WHEN** `GET /settings`를 부른다
- **THEN** `spec.updates.channel`은 `stable`이다

#### Scenario: 채널을 바꾼다

- **WHEN** 관리자가 `{"updates": {"channel": "testing"}}`으로 `PATCH /settings`를 부른다
- **THEN** `spec.updates.channel`은 `testing`이다

#### Scenario: 모르는 채널과 칸

- **WHEN** `{"updates": {"channel": "nightly"}}`나 `{"updates": {"mirror": "x"}}`를 보낸다
- **THEN** 400 `invalid_request`다

### Requirement: enterprise 채널은 구독이 active일 때만 고를 수 있다

API는 채널을 `enterprise`로 보내는 `PATCH /settings`를 모든 노드가 이 빌드 이상이고 구독 상태가 `active`일 때만 받아야 한다(SHALL).

#### Scenario: 구독이 없거나 끝났다

- **WHEN** 구독이 `active`가 아닐 때 채널을 `enterprise`로 바꾼다
- **THEN** 400 `subscription_required`이고 채널은 그대로다
- **AND** 이미 `enterprise`인 클러스터에 `enterprise`를 다시 보내도 똑같이 검사한다

#### Scenario: 이 빌드보다 낮은 노드가 있다

- **WHEN** 이 빌드보다 낮은 노드가 있을 때 채널을 `enterprise`로 바꾼다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 고른 뒤에 구독을 지운다

- **WHEN** 채널이 `enterprise`인 클러스터에서 구독 키를 지운다
- **THEN** 채널은 `enterprise`로 남는다

### Requirement: 저장소 주소와 공개 키가 있을 때만 소스 파일을 쓴다

노드는 저장소 주소(`[updates] apt_url`, 비면 빌드에 넣은 주소)와 저장소 공개 키 파일이 모두 있을 때만 채널을 `Components`로 적은 APT 소스
파일을 써야 한다(SHALL).

#### Scenario: 소스 파일의 내용

- **GIVEN** `apt_url`이 `https://apt.example.com/orbivisor`이고 채널은 `testing`이다
- **WHEN** 노드가 `/etc/apt/sources.list.d/oplite.sources`를 쓴다
- **THEN** 첫 줄은 관리 표시 `# managed by opld; edits are overwritten`이다
- **AND** `Types: deb`, `URIs: https://apt.example.com/orbivisor`, `Suites: trixie`, `Components: testing`, `Signed-By: <공개 키 경로>`가 이어지고
  파일 권한은 0644다

#### Scenario: 공개 키가 없다

- **GIVEN** 공개 키 파일이 없고, 노드가 전에 쓴 소스 파일이 있다
- **WHEN** 노드가 소스 파일을 맞춘다
- **THEN** 새로 쓰지 않고 전에 쓴 파일을 지우며 경고를 로그에 남긴다

#### Scenario: 주소가 없다

- **WHEN** `apt_url`도 빌드에 넣은 주소도 비었다
- **THEN** 소스 파일을 쓰지 않는다(관리자가 직접 둔 APT 소스로 확인하고 올린다)

### Requirement: 채널이 바뀌면 소스 파일을 새로 쓰고 곧 확인한다

업데이트를 확인하는 노드는 시작할 때와 설정이 바뀔 때마다 소스 파일과 인증 파일을 지금 설정에 맞추고, 도는 중에 파일을 새로 썼으면 다음
주기를 기다리지 않고 확인해야 한다(SHALL).

#### Scenario: stable에서 testing으로

- **GIVEN** 노드가 `Components: stable`인 소스 파일을 쓰고 첫 확인을 마쳤다
- **WHEN** 관리자가 채널을 `testing`으로 바꾼다
- **THEN** 소스 파일이 `Components: testing`으로 바뀌고 노드가 곧 다시 확인한다

#### Scenario: 채널과 무관한 설정이 바뀌었다

- **WHEN** 파일 내용이 달라지지 않는 설정을 바꾼다
- **THEN** 파일을 다시 쓰지 않고 확인도 앞당기지 않는다

#### Scenario: 인증 파일을 지우기만 했다

- **GIVEN** 채널은 `enterprise`이고 노드가 소스 파일과 인증 파일을 두었다
- **WHEN** 관리자가 라이선스 키를 지운다
- **THEN** 인증 파일을 지우지만 새로 쓴 파일이 없으므로 확인을 앞당기지 않는다

### Requirement: enterprise 채널이면 저장소 인증 파일을 둔다

노드는 채널이 `enterprise`이고, 라이선스가 업데이트를 막지 않으며(`updates_blocked`가 거짓), 쓸 수 있는 키(`license`의 뜻 — 끝났거나 시작 전이거나
대체된 키도 든다)가 있을 때만 저장소 호스트의 APT 인증 파일을 0600으로 두고, 그렇지 않으면 자기가 쓴 인증 파일을 지워야 한다(SHALL).

#### Scenario: enterprise로 바꾼다

- **GIVEN** `apt_url`이 `https://apt.example.com:8443/orbivisor`이고 키가 저장돼 있다
- **WHEN** 채널을 `enterprise`로 바꾼다
- **THEN** 노드가 첫 줄이 관리 표시인 `/etc/apt/auth.conf.d/oplite.conf`를 호스트 `apt.example.com:8443`의 인증으로 쓴다
- **AND** 파일 권한은 0600이다

#### Scenario: 키가 여럿이다

- **GIVEN** 채널은 `enterprise`이고 `updates_blocked`가 거짓이다
- **WHEN** 끝난 키와 `active`인 키가 함께 저장돼 있다
- **THEN** `active`인 첫 키를 쓰고, 그런 키가 없으면 끝났거나 시작 전이거나 대체된 첫 키를 쓴다

#### Scenario: 키를 지우거나 채널을 바꾼다

- **WHEN** 키를 지우거나 채널을 `stable`로 바꾼다
- **THEN** 인증 파일이 없어진다

#### Scenario: 유예가 끝났다

- **GIVEN** 채널은 `enterprise`이고, 하나뿐인 키가 끝난 지 31일이며 그 전부터 있던 일반 노드가 있다(`updates_blocked`가 참)
- **WHEN** 노드가 주기 확인 앞에 파일을 다시 맞춘다
- **THEN** 인증 파일을 두지 않는다(끝난 지 하루인 키면 둔다)

#### Scenario: 인증으로 쓸 수 없는 주소나 키 id

- **WHEN** `apt_url`에서 호스트를 찾지 못하거나(`https:///orbivisor`) 호스트나 키 id에 공백·제어 문자가 있다
- **THEN** 인증 파일을 쓰지 않고 전에 쓴 것은 지운다

#### Scenario: http 주소

- **WHEN** `apt_url`이 `http://apt.example.com`이고 나머지 조건은 맞다
- **THEN** `https://`일 때와 똑같이 인증 파일을 쓴다

### Requirement: 관리 표시가 없는 파일은 건드리지 않는다

노드와 패키지의 제거 스크립트는 첫 줄이 관리 표시가 아닌 소스 파일을, 노드는 그런 인증 파일을 고치거나 지우지 않아야 한다(SHALL).

#### Scenario: 관리자가 직접 쓴 소스 파일

- **GIVEN** 소스 파일의 첫 줄이 `Types: deb`다
- **WHEN** 채널이 바뀐다
- **THEN** 파일은 그대로이고 경고만 로그에 남는다

#### Scenario: 빈 파일

- **WHEN** 소스 파일이 비었거나 공백뿐이다
- **THEN** 노드가 관리하는 파일로 보고 새로 쓴다

#### Scenario: 패키지를 지운다

- **WHEN** 패키지 `orbivisor`를 `remove`나 `purge`한다
- **THEN** 관리 표시가 있는 소스 파일은 지우고 없는 파일은 남긴다
- **AND** 패키지를 올릴 때는 어느 쪽도 지우지 않는다

### Requirement: 다시 확인 요청은 그 노드에서 도는 확인 Task 하나를 돌려준다

API는 `POST /nodes/{key}/updates/refresh`를 받으면 대상과 실행 노드가 그 노드인 Task `node-update-check`를 202로 돌려주고, 그 노드에 끝나지 않은
확인 Task가 있으면 새로 만들지 않고 그것을 돌려주어야 한다(SHALL).

#### Scenario: 새 확인

- **WHEN** 관리자가 `POST /nodes/node1/updates/refresh`를 부른다
- **THEN** 202이고 Task의 `spec.op.kind`는 `node-update-check`, `spec.node`와 `spec.target`은 그 노드의 id다
- **AND** Task가 `succeeded`가 되면 `GET /nodes/node1`의 `status.updates`가 새 결과다

#### Scenario: 확인이 이미 걸려 있다

- **GIVEN** 그 노드의 확인 Task가 `pending`이다
- **WHEN** 다시 부른다
- **THEN** 202이고 같은 Task id다

#### Scenario: 주기 확인이 도는 중이다

- **WHEN** 확인 Task가 도는 동안 주기 확인이 먼저 돌고 있다
- **THEN** 그 확인이 끝나기를 기다렸다가 확인한다
- **AND** Task가 10분 안에 끝나지 않으면 시간 초과로 실패한다

#### Scenario: 확인하는 중에 데몬이 다시 시작했다

- **GIVEN** `node-update-check`가 `running`이다
- **WHEN** 데몬이 다시 시작한다
- **THEN** 이어 하지 않고 `interrupted: orbivisord restarted while the task was running`으로 실패한다

#### Scenario: 데몬의 업데이트가 꺼져 있다

- **WHEN** 상태에는 `status.updates`가 있지만 데몬의 업데이트가 꺼진 노드에서 확인 Task가 실행된다
- **THEN** apt를 부르지 않고 `updates are not enabled on this node`로 실패한다

### Requirement: 업데이트 요청은 확인하는 온라인 노드에만 받는다

API는 다시 확인과 올리기에서 루트의 `cluster.admin`이 없으면 403, 없는 노드면 404, 업데이트를 확인하지 않는 노드면 400
`updates_unsupported`, 오프라인 노드면 409 `node_offline`, 판을 적지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로 이 차례로 거절해야
한다(SHALL).

#### Scenario: 확인하지 않는 노드

- **GIVEN** `node1`에 `status.updates`가 없다(위트니스, apt가 없거나 꺼 둔 노드)
- **WHEN** 관리자가 `POST /nodes/node1/updates/refresh`나 `POST /nodes/node1/upgrade`를 부른다
- **THEN** 400 `updates_unsupported`다

#### Scenario: 권한이 없다

- **WHEN** 역할이 `operator`나 `viewer`인 사용자가 두 경로를 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 오프라인 노드

- **WHEN** `status.online`이 `false`인 노드로 두 경로를 부른다
- **THEN** 409 `node_offline`이다

#### Scenario: 판을 적지 않은 노드가 있다

- **GIVEN** `status.version`이 없는 위트니스 `old`가 있다
- **WHEN** `node1`로 두 경로를 부른다
- **THEN** 409 `cluster_upgrading`이고 Task를 만들지 않는다

#### Scenario: 거절할 까닭이 겹친다

- **GIVEN** CA 교체가 진행 중이지 않고 `node1`의 올리기가 끝나지 않았으며, 채널이 `enterprise`이며 라이선스의 업데이트가 막혔다
- **WHEN** 관리자가 두 경로를 부른다
- **THEN** 올리기는 409 `license_required`이고, 라이선스를 보지 않는 다시 확인은 409 `upgrade_in_progress`다
- **AND** 판을 적지 않은 노드까지 있으면 둘 다 409 `cluster_upgrading`이다

#### Scenario: CA 교체 중 올리기와 다시 확인의 차이

- **WHEN** 노드 판과 지원 여부 검사를 통과했으나 클러스터가 CA 교체 중이다
- **THEN** 수동 올리기는 라이선스 확인에 앞서 409 `ca_rotation_running`으로 거절한다
- **AND** 다시 확인에는 이 교체 검사가 없다

### Requirement: 올리는 노드의 확인은 올리기가 끝날 때까지 쉰다

노드에 끝나지 않은 올리기가 있는 동안 API는 그 노드의 다시 확인을 409 `upgrade_in_progress`로 거절하고, 노드는 주기 확인을 건너뛰며 올리기가
돌면서 확인 잠금을 잡은 동안 실행된 확인 Task를 확인 없이 성공으로 끝내야 한다(SHALL).

#### Scenario: 올리는 중에 다시 확인한다

- **GIVEN** `node1`의 `node-upgrade`가 `running`이다
- **WHEN** `POST /nodes/node1/updates/refresh`를 부른다
- **THEN** 409 `upgrade_in_progress`이고 메시지는 `node "node1" is being upgraded; it checks for updates when the upgrade ends`다

#### Scenario: 올리기 앞에 만들어진 확인 Task

- **WHEN** 올리는 동안 그 노드의 `node-update-check`가 실행된다
- **THEN** apt를 부르지 않고 `succeeded`로 끝난다

#### Scenario: 주기 확인

- **WHEN** 올리는 동안 주기 확인의 때가 된다
- **THEN** 확인하지 않고, 올리기가 끝난 뒤의 회차부터 다시 확인한다

### Requirement: 클러스터에서 한 번에 한 노드만 올린다

API는 `scheduled`가 아닌 미완료 클러스터 업그레이드 또는 어느 노드든 끝나지 않은(`pending` 포함) `node-upgrade`·`node-package-install`·`node-os-patch`·`san-prepare` Task가 있으면 단일 노드 올리기를 거절하고,
노드는 이 네 종류의 다른 Task가 `running`이면 새로 맡은 올리기를 시작하지 않아야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 예약만으로 단일 노드 업데이트를 거절하지 않는다. 별도의 미완료 `node-os-patch` 작업이 있으면 거절한다. 확인 작업은 이 제한에 들지 않는다

#### Scenario: 클러스터 업그레이드 중 노드 하나만 올린다

- **GIVEN** 클러스터 업그레이드가 `scheduled`가 아닌 미완료 상태이고 실행 중인 개별 노드 올리기는 없다
- **WHEN** 관리자가 한 노드의 업그레이드를 요청한다
- **THEN** 409 `upgrade_in_progress`로 거절하고 `scheduled`가 아닌 미완료 클러스터 업그레이드 이름을 알린다

#### Scenario: 다른 노드에서 공유 LVM을 준비한다

- **GIVEN** 다른 노드의 `san-prepare`가 `pending`이다
- **WHEN** 단일 노드 올리기를 요청한다
- **THEN** 409 `upgrade_in_progress`다

#### Scenario: 다른 올리기가 끝나지 않았다

- **GIVEN** 이 노드나 다른 노드의 `node-upgrade`가 끝나지 않았다
- **WHEN** `POST /nodes/node1/upgrade`를 부른다
- **THEN** 409 `upgrade_in_progress`이고 메시지는 `node "node1" is still being upgraded or prepared; upgrade one node at a time`처럼 올리는 노드를 적는다

#### Scenario: 두 노드로 온 요청이 함께 지나갔다

- **GIVEN** 다른 노드의 올리기 Task가 `running`이다
- **WHEN** 이 노드가 자기 `node-upgrade` Task를 시작한다
- **THEN** apt를 부르지 않고 `upgrade_in_progress: node "<노드>" is being upgraded`로 실패한다

#### Scenario: 앞의 올리기가 끝났다

- **WHEN** 앞의 `node-upgrade`가 `succeeded`나 `failed`이고 `scheduled`가 아닌 미완료 클러스터 업그레이드와 `node-upgrade`·`node-package-install`·`node-os-patch`·`san-prepare` Task가 모두 없으며 다른 선행 조건을 만족할 때 부른다
- **THEN** 202이고 새 Task `node-upgrade`다

#### Scenario: 올리던 노드가 꺼진 채다

- **GIVEN** `node2`의 `node-upgrade`가 `running`인 채 `node2`가 오프라인이 되었다
- **WHEN** `POST /nodes/node1/upgrade`를 부른다
- **THEN** `node2`가 돌아와 그 Task를 끝내거나 `node2`를 클러스터에서 지워 리더가 그 Task를 실패로 끝낼 때까지 409 `upgrade_in_progress`다
- **AND** 아직 `pending`이던 Task면 리더가 오프라인 유예 60초 뒤 실패로 끝내므로 그 뒤에는 202다

#### Scenario: 묶음에서 패키지를 설치하는 중이다

- **WHEN** 끝나지 않은 `node-package-install`이 있을 때 그 노드의 갱신 확인 또는 클러스터 내 다른 수동 업그레이드를 요청한다
- **THEN** `node-upgrade`와 마찬가지로 409 `upgrade_in_progress`로 거절한다
- **AND** `node-update-prepare`만 진행 중이면 이 조건에는 걸리지 않는다

### Requirement: 라이선스의 업데이트가 막히면 enterprise 채널에서 올리지 않는다

API는 채널이 `enterprise`이고 라이선스의 업데이트가 막힌 상태면 `POST /nodes/{key}/upgrade`를 409 `license_required`로 거절해야 한다(SHALL).

#### Scenario: 유예가 끝났다

- **GIVEN** 채널이 `enterprise`이고 라이선스가 모자란 채 30일 유예가 지났다
- **WHEN** 올리기를 부른다
- **THEN** 409 `license_required`이고 메시지는 키를 더하라고 한다

#### Scenario: 유지보수 기간이 끝난 영구형

- **GIVEN** 라이선스 상태는 `active`이지만 업데이트 권리가 끝나고 30일이 지났다
- **WHEN** 올리기를 부른다
- **THEN** 409 `license_required`이고 메시지에 권리가 끝난 날짜와 유지보수 갱신 키를 넣으라는 말이 있다

#### Scenario: 다른 채널

- **WHEN** 채널이 `stable`이나 `testing`이다
- **THEN** 라이선스를 보지 않고 받는다

#### Scenario: 키가 없다

- **GIVEN** 채널이 `enterprise`이고 저장된 키가 하나도 없거나 쓸 수 있는 키가 없다(라이선스 상태 `none`·`invalid`)
- **WHEN** 올리기를 부른다
- **THEN** 업데이트가 막힌 상태가 아니므로 라이선스를 까닭으로 거절하지 않는다(인증 파일은 두지 않는다)

### Requirement: 올리기는 도는 VM을 멈추거나 옮기지 않고 노드를 재부팅하지 않는다

API는 노드에 도는 VM이나 유지보수·비우기 상태를 보지 않고 올리기를 받고, 올리기는 VM을 옮기거나 노드를 재부팅하지 않으며 `orbivisor` 패키지의
스크립트는 데몬만 다시 시작해야 한다(SHALL).

#### Scenario: VM이 도는 노드를 올린다

- **GIVEN** 유지보수가 아닌 `node1`에서 VM이 돈다
- **WHEN** `POST /nodes/node1/upgrade`를 부른다
- **THEN** 경고나 되묻기 없이 202다
- **AND** `orbivisor` 패키지가 바뀌면 켜져 있는(enable) `orbivisord.service`를 다시 시작하고, VM의 QEMU는 데몬 밖에 있어 계속 돈다

#### Scenario: 커널이나 QEMU가 함께 올라간다

- **WHEN** 올린 패키지에 커널이나 QEMU가 있다
- **THEN** 올리기는 노드를 재부팅하지 않고 도는 VM도 다시 켜지 않은 채 끝난다

### Requirement: 올리기는 데몬 밖의 일시 유닛에서 돈다

노드는 `node-upgrade` Task를 `systemd-run`으로 띄운 유닛 `orbivisor-upgrade-<Task id 32자>`에서 `apt-get update`와 `apt-get -y dist-upgrade`를 돌려,
패키지가 데몬을 다시 시작해도 apt가 끊기지 않게 해야 한다(SHALL).

#### Scenario: 유닛의 명령

- **WHEN** 올리기가 시작한다
- **THEN** 유닛은 `--collect`, `DEBIAN_FRONTEND=noninteractive`, `LANG=C`로 돌고 다른 apt의 잠금을 600초까지 기다린다
- **AND** 관리자가 고친 설정 파일은 지금 것을 둔다(`--force-confdef`, `--force-confold`)
- **AND** `apt-get update`가 실패하면 `dist-upgrade`를 돌리지 않는다

#### Scenario: 로그

- **WHEN** 유닛이 돈다
- **THEN** 출력은 `/var/log/orbivisor/upgrade-<Task id>.log`에 쌓이고 첫 줄은 `opl-upgrade: start`, 끝 줄은 `opl-upgrade: exit <코드>`다
- **AND** 노드는 끝난 올리기의 로그를 지우지 않아 올릴 때마다 파일이 하나씩 남는다

#### Scenario: 업데이트가 꺼진 채 Task를 받았다

- **WHEN** 상태에는 `status.updates`가 있지만 데몬의 업데이트가 꺼져 있다
- **THEN** Task는 `updates are not enabled on this node`로 실패한다

### Requirement: 올리기의 결과는 유닛의 끝 상태로 정한다

노드는 올리기 유닛을 `poll`(기본 2초)마다 보아 성공으로 끝나면 Task를 `succeeded`로, 실패로 끝나면 로그의 끝 20줄을 담아 `failed`로 끝내야
한다(SHALL).

#### Scenario: 성공

- **WHEN** 유닛이 `Result=success`로 끝난다
- **THEN** Task는 `succeeded`다. 유닛이 도는 동안은 `running`이다

#### Scenario: apt가 실패했다

- **GIVEN** 로그가 25줄이다
- **WHEN** 유닛이 실패로 끝난다
- **THEN** Task의 `error`는 `the upgrade failed; last log lines:` 뒤에 끝 20줄이다

#### Scenario: 유닛을 띄우지 못했다

- **WHEN** `systemd-run`이 실패한다
- **THEN** Task는 `systemd-run failed (`로 시작하고 그 오류 출력을 담은 글로 실패한다

### Requirement: 다시 시작한 데몬은 올리기를 이어 본다

노드는 다시 시작했을 때 `running`인 자기 `node-upgrade` Task를 중단으로 실패시키지 않고 Task id로 찾은 유닛을 이어 지켜보아야 한다(SHALL).

#### Scenario: 올리기가 데몬을 다시 시작했다

- **GIVEN** 유닛이 아직 돈다
- **WHEN** 새 데몬이 뜬다
- **THEN** Task는 `running`으로 남고 유닛을 다시 띄우지 않으며, 유닛이 끝나면 그 결과로 끝난다

#### Scenario: 이름을 바꾸기 앞의 데몬이 띄운 유닛

- **GIVEN** `orbivisor-upgrade-…` 유닛은 없고 `opl-upgrade-<Task id 32자>` 유닛이 돈다
- **WHEN** 새 데몬이 뜬다
- **THEN** 옛 이름의 유닛을 이어 본다

#### Scenario: 유닛의 상태를 읽지 못한다

- **WHEN** `systemctl`이 계속 실패한다
- **THEN** `poll`마다 60번까지 다시 읽고, 그래도 안 되면 지금 이름의 유닛으로 이어 본다

### Requirement: 사라진 유닛은 로그에 남은 표시로 가린다

노드는 올리기 유닛이 사라졌으면 로그의 종료 줄이 있을 때는 그 코드로, 시작 줄만 있을 때는 중단으로 판정하고, 시작 줄도 없으면 이어 보던
올리기는 유닛을 새로 띄우고 직접 띄운 올리기는 실패로 끝내야 한다(SHALL).

#### Scenario: 종료 줄이 있다

- **WHEN** 로그가 `opl-upgrade: exit 0`으로 끝난다
- **THEN** Task는 `succeeded`다. `exit 100`이면 `the upgrade failed; last log lines:`로 실패한다

#### Scenario: 도중에 끊겼다

- **GIVEN** 로그에 `opl-upgrade: start`만 있다(올리는 중에 전원이 꺼졌다)
- **WHEN** 새 데몬이 이어 본다
- **THEN** `dpkg --audit`가 비었으면 `the upgrade was interrupted; start it again`으로 실패한다
- **AND** `dpkg --audit`가 무언가 알리면 `the upgrade was interrupted; run "dpkg --configure -a" on the node`로 실패한다

#### Scenario: 유닛을 띄우기 전에 데몬이 멈췄다

- **GIVEN** 로그가 없다
- **WHEN** 새 데몬이 이어 본다
- **THEN** 유닛을 띄우고 지켜본다

#### Scenario: 띄운 유닛이 셸을 시작하지 못했다

- **WHEN** 방금 띄운 유닛이 시작 줄 없이 사라진다
- **THEN** Task는 `the upgrade did not start; try again`으로 실패한다

### Requirement: 올리기가 끝나면 업데이트를 다시 확인한다

노드는 다른 올리기가 돌거나 데몬의 업데이트가 꺼져 시작하지 않은 때를 빼고, 올리기가 성공이든 실패든 끝나면 Task를 끝내기 전에 업데이트를 한 번
다시 확인해 `status.updates`에 적어야 한다(SHALL).

#### Scenario: 성공한 뒤

- **WHEN** 유닛이 성공으로 끝난다
- **THEN** `apt-get update`와 `apt-get -s dist-upgrade`를 한 번씩 돌리고, Task가 `succeeded`일 때 `packages`는 남은 것만이다

#### Scenario: 실패한 뒤

- **WHEN** 올리기가 실패한다
- **THEN** 똑같이 다시 확인하고 Task의 `error`는 올리기의 실패다

#### Scenario: 다시 확인이 실패했다

- **GIVEN** 올리기의 유닛은 성공으로 끝났다
- **WHEN** 이어서 도는 `apt-get update`가 실패한다
- **THEN** Task는 `succeeded`이고, 확인의 실패는 `status.updates.error`에만 남는다

### Requirement: 올리기는 취소하거나 시간으로 끊지 않는다

노드는 `node-upgrade` Task에 시간 한도를 두지 않고, API는 그 Task의 취소를 409 `not_cancellable`로 거절해야 한다(SHALL).

#### Scenario: 오래 걸리는 올리기

- **WHEN** 유닛이 다른 Task의 한도인 10분을 넘겨 돈다
- **THEN** Task는 `running`으로 남는다

#### Scenario: 취소를 부른다

- **WHEN** 도는 `node-upgrade`에 `POST /tasks/{key}/cancel`을 부른다
- **THEN** 409 `not_cancellable`이다

### Requirement: CLI는 확인 결과를 표로 보인다

CLI `node updates`는 노드의 확인 시각, 오류, 올릴 패키지 표를 보이고, `--refresh`면 다시 확인 Task가 성공한 뒤의 결과를 보여야 한다(SHALL).

#### Scenario: 다시 확인하고 보기

- **WHEN** `orbivisorctl node updates n1 --refresh`를 실행한다
- **THEN** `checked: <UTC 시각>`과 `PACKAGE CURRENT CANDIDATE` 표가 나오고 새로 설치할 패키지의 `CURRENT`는 `-`다
- **AND** `truncated`면 `(only the first N packages are shown)`이 붙는다

#### Scenario: 올릴 것이 없거나 확인한 적이 없다

- **WHEN** `packages`가 비었다
- **THEN** 마지막 확인이 성공했으면 `checked: <UTC 시각>` 뒤에 `no updates available`, 확인한 적이 없으면 `checked: never`만 나온다
- **AND** 마지막 확인이 실패했으면 `no updates available` 없이 `checked: <UTC 시각>`과 `error: <까닭>`이 나온다

#### Scenario: 다시 확인이 끝나지 않거나 실패했다

- **WHEN** `--refresh`로 만든 Task가 실패하거나 15분 안에 끝나지 않는다
- **THEN** 확인 결과를 보이지 않고 `task <id> failed: <까닭>`이나 `task <id> did not finish in 15 minutes`로 시작하는 오류로 실패한다

#### Scenario: 확인하지 않는 노드

- **WHEN** `status.updates`가 없는 노드 `w`를 본다
- **THEN** `node w does not check for updates`로 실패한다(`-o json`이면 실패하지 않고 `null`을 낸다)

### Requirement: CLI는 기다리라고 할 때만 올리기를 기다린다

CLI `node upgrade`는 올리기 Task를 만들고 Task를 따라가는 명령을 알리며, `--wait`이면 24시간까지 끝나기를 기다려야 한다(SHALL).

#### Scenario: 바로 돌아온다

- **WHEN** `orbivisorctl node upgrade n1`을 실행한다
- **THEN** ``upgrade of n1 started (task t1); follow it with `orbivisorctl task get t1` ``가 나온다

#### Scenario: 끝까지 기다린다

- **WHEN** `orbivisorctl node upgrade n1 --wait`을 실행하고 Task가 성공한다
- **THEN** `node n1 upgraded`가 나온다. Task가 실패하면 그 오류로 실패한다

### Requirement: 웹의 노드 목록은 올릴 패키지 수를 배지로 보인다

웹의 노드 목록은 업데이트를 확인하는 노드마다 올릴 패키지 수를 배지로 보이고, 마지막 확인이 실패했으면 수 대신 실패를 보여야 한다(SHALL).

#### Scenario: 배지의 값

- **WHEN** 노드에 올릴 패키지가 둘이다
- **THEN** 배지는 `2`이고, `truncated`면 `2+`다
- **AND** `error`가 있으면 "확인 실패", 아직 확인하지 않았으면 `—`다

#### Scenario: 확인하지 않는 노드

- **WHEN** `status.updates`가 없다
- **THEN** 칸은 `—`이고 누를 단추가 없으며 행 메뉴에도 "업데이트…"가 없다

### Requirement: 웹은 확인이나 올리기가 도는 동안 단추를 막는다

웹의 업데이트 대화상자는 결과를 노드를 읽을 수 있는 모두에게 보이고, 다시 확인과 업그레이드 단추는 노드를 쓸 수 있는 사람에게만 두며 그 노드의
확인이나 올리기가 도는 동안 막아야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **WHEN** 역할이 `viewer`인 사용자가 배지를 누른다
- **THEN** 패키지 표는 보이고 "다시 확인"과 "업그레이드"는 없다

#### Scenario: 마지막 확인이 실패했다

- **GIVEN** `status.updates.error`가 `apt-get update: E: no network`다
- **WHEN** 대화상자를 연다
- **THEN** 패키지 표 대신 "마지막 확인이 실패했습니다:"와 그 글이 보인다

#### Scenario: 올리는 중이다

- **GIVEN** 그 노드의 `node-upgrade`가 돈다
- **WHEN** 대화상자를 연다
- **THEN** "업그레이드 중…"과 "다시 확인"이 막혀 있다

#### Scenario: 서버가 거절했다

- **WHEN** 업그레이드가 409 `upgrade_in_progress`로 거절된다
- **THEN** 확인 창에 까닭이 보인다

### Requirement: 웹은 올리기 앞에 확인을 받는다

웹은 업그레이드를 보내기 전에 VM은 계속 돌고 데몬이 잠깐 다시 시작하며 다른 노드는 이 올리기가 끝난 뒤에 하라고 알리고 확인을 받아야 한다(SHALL).

#### Scenario: 확인하고 올린다

- **WHEN** 관리자가 "업그레이드"를 누른다
- **THEN** 확인 창이 뜨고, 확인해야 `POST /nodes/{key}/upgrade`를 보낸다

#### Scenario: 대기 노드가 있다

- **GIVEN** 전원 관리로 꺼 둔 노드 `svc03`이 있다
- **WHEN** 확인 창을 연다
- **THEN** 대기 노드는 꺼져 있어 올라가지 않는다는 말과 `svc03`이 함께 보인다

### Requirement: 웹의 채널 카드는 구독이 active일 때만 enterprise를 고르게 한다

웹 설정 화면의 업데이트 카드는 세 채널을 보이고, 구독 상태가 `active`가 아니면 `enterprise` 선택을 막고 까닭을 보여야 한다(SHALL).

#### Scenario: 끝난 구독

- **GIVEN** 구독 상태가 `expired`다
- **WHEN** 관리자가 `/settings/updates`를 연다
- **THEN** enterprise 선택이 막혀 있고 유효한 구독 키가 있어야 한다는 말이 보인다

#### Scenario: 구독이 유효하다

- **WHEN** 구독이 `active`일 때 enterprise를 골라 저장한다
- **THEN** `{"updates": {"channel": "enterprise"}}`를 보낸다

#### Scenario: 서버가 거절했다

- **WHEN** 저장이 400 `subscription_required`로 거절된다
- **THEN** 카드에 enterprise에는 active인 구독이 필요하다는 까닭이 보인다

### Requirement: 저장소 스크립트는 고른 채널만 바꾸고 이미 올린 패키지를 덮지 않는다

저장소 만들기 스크립트는 `stable`·`testing`·`enterprise` 가운데 고른 채널의 색인만 새로 만들어 두 서명이 모두 끝난 뒤에 바꾸고, 이름이 같고
내용이 다른 패키지는 거절해야 한다(SHALL).

#### Scenario: 채널 하나에 더한다

- **GIVEN** 저장소에 `stable` 채널이 있다
- **WHEN** `testing`에 패키지를 더한다
- **THEN** `stable`의 `Packages`는 그대로이고 `Release`는 두 채널을 `Components`로 묶는다
- **AND** 채널의 옛 패키지도 `pool/<채널>/`과 색인에 남는다

#### Scenario: 서명이 실패했다

- **WHEN** `InRelease`나 `Release.gpg`의 서명이 실패한다
- **THEN** 스크립트가 실패하고 색인과 서명은 옛 것 그대로다

#### Scenario: 모르는 채널

- **WHEN** 채널에 `nightly`를 준다
- **THEN** 종료 코드 2로 끝나고 아무것도 만들지 않는다

#### Scenario: 서명 키를 주지 않았다

- **WHEN** 환경 변수 `ORBIVISOR_REPO_GPG_KEY_ID`가 비었다
- **THEN** 종료 코드 1로 끝나고 아무것도 만들지 않는다

#### Scenario: 같은 판을 다시 빌드했다

- **GIVEN** `orbivisor_0.2.0_amd64.deb`가 `stable`에 있다
- **WHEN** 이름은 같고 내용이 다른 파일을 `stable`에 더한다
- **THEN** `version already published`로 실패하고 저장소는 그대로다. 내용까지 같으면 넘어간다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 업데이트를 확인하는 노드만 상태에 업데이트 칸을 둔다 | `crates/orbivisord/src/config.rs::UpdatesSection` `crates/orbivisord/src/config.rs::reports_updates` `crates/orbivisord/src/bootstrap.rs::record_node` `crates/orbivisord/src/bootstrap.rs::register_witness` | `crates/orbivisord/src/config.rs::updates_are_enabled_when_apt_get_exists_unless_set` `crates/orbivisord/src/bootstrap.rs::registration_records_whether_updates_are_checked` `crates/orbivisord/src/bootstrap.rs::witness_registration_records_only_the_role_and_architecture` | 시험 |
| 확인은 설치하지 않고 올릴 패키지를 찾는다 | `crates/orbivisor-api/src/updates.rs::check_locked` `crates/orbivisor-api/src/updates.rs::parse_simulate` `crates/orbivisor-api/src/updates.rs::found` `crates/orbivisor-api/src/updates.rs::MAX_PACKAGES` `crates/orbivisor-types/src/node.rs::NodeUpdates` | `crates/orbivisor-api/tests/updates.rs::refresh_runs_a_task_that_records_the_updates` `crates/orbivisor-api/src/updates.rs::parse_simulate_reads_inst_lines` `crates/orbivisor-api/src/updates.rs::found_keeps_at_most_max_packages` | 시험 |
| 실패한 확인은 까닭을 남기고 목록을 비운다 | `crates/orbivisor-api/src/updates.rs::apt` `crates/orbivisor-api/src/updates.rs::failed` `crates/orbivisor-api/src/updates.rs::record_check` | `crates/orbivisor-api/tests/updates.rs::a_failed_apt_command_fails_the_task_and_records_the_error` | 시험 |
| 노드는 시작 1분 뒤와 그 뒤 24시간마다 스스로 확인한다 | `crates/orbivisor-api/src/updates.rs::run_agent` `crates/orbivisor-api/src/updates.rs::refresh` `crates/orbivisord/src/config.rs::UpdatesSection` | `crates/orbivisord/src/config.rs::updates_section_defaults_and_overrides` `crates/orbivisor-api/tests/updates.rs::the_agent_writes_the_sources_for_the_channel_and_checks` `crates/orbivisor-api/src/updates.rs::check_reports_a_missing_apt_get_and_does_not_wait_for_another_check` `crates/orbivisor-api/tests/updates.rs::the_agent_skips_checks_while_the_node_is_upgrading` | 시험 |
| 노드는 지워진 판과 업데이트 칸을 되살린다 | `crates/orbivisor-api/src/updates.rs::restore` `crates/orbivisor-api/src/updates.rs::record` `crates/orbivisor-api/src/updates.rs::change_status` | `crates/orbivisor-api/tests/updates.rs::the_agent_restores_the_version_and_updates` | 시험 |
| 채널은 클러스터에 하나이고 기본은 stable이다 | `crates/orbivisor-types/src/settings.rs::UpdateSettings` `crates/orbivisor-types/src/settings.rs::Channel` `crates/orbivisor-api/src/settings.rs::UpdateSettingsPatch` | `crates/orbivisor-api/tests/settings.rs::settings_default_until_the_first_patch_creates_them` `crates/orbivisor-api/tests/settings.rs::settings_patch_checks_the_request` `crates/orbivisor-types/src/settings.rs::channels_are_lowercase` | 시험 |
| enterprise 채널은 구독이 active일 때만 고를 수 있다 | `crates/orbivisor-api/src/settings.rs::write` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/subscription.rs::status_of` | `crates/orbivisor-api/tests/subscription.rs::the_enterprise_channel_needs_an_active_subscription` `crates/orbivisor-api/tests/subscription.rs::the_enterprise_channel_waits_until_every_node_runs_this_build` | 시험 |
| 저장소 주소와 공개 키가 있을 때만 소스 파일을 쓴다 | `crates/orbivisor-api/src/updates.rs::sync_sources` `crates/orbivisor-api/src/updates.rs::write_sources` `crates/orbivisor-api/src/updates.rs::sources_contents` `crates/orbivisord/src/config.rs::updates_config` `crates/orbivisor-types/src/version.rs::APT_URL` `crates/orbivisor-types/src/version.rs::SUITE` | `crates/orbivisor-api/src/updates.rs::sources_are_deb822_with_the_mark` `crates/orbivisor-api/src/updates.rs::write_sources_needs_the_keyring` `crates/orbivisor-api/src/updates.rs::write_sources_writes_replaces_and_leaves_unmanaged_files` | 시험 |
| 채널이 바뀌면 소스 파일을 새로 쓰고 곧 확인한다 | `crates/orbivisor-api/src/updates.rs::run_agent` `crates/orbivisor-api/src/updates.rs::settings_changed` `crates/orbivisor-api/src/updates.rs::sync_sources` | `crates/orbivisor-api/tests/updates.rs::the_agent_writes_the_sources_for_the_channel_and_checks` | 시험 |
| enterprise 채널이면 저장소 인증 파일을 둔다 | `crates/orbivisor-api/src/updates.rs::sync_auth` `crates/orbivisor-api/src/updates.rs::auth_contents` `crates/orbivisor-api/src/updates.rs::write_auth` `crates/orbivisor-api/src/subscription.rs::apt_credential` | `crates/orbivisor-api/tests/updates.rs::the_agent_writes_the_apt_credentials_for_the_enterprise_channel` `crates/orbivisor-api/src/updates.rs::auth_contents_need_the_enterprise_channel_and_a_signed_key` `crates/orbivisor-api/src/updates.rs::auth_fields_must_be_single_tokens` `crates/orbivisor-api/src/updates.rs::write_auth_writes_0600_replaces_removes_and_leaves_unmanaged_files` | 시험 |
| 관리 표시가 없는 파일은 건드리지 않는다 | `crates/orbivisor-api/src/updates.rs::SOURCES_MARK` `crates/orbivisor-api/src/updates.rs::write_sources` `crates/orbivisor-api/src/updates.rs::write_auth` `packaging/deb/postrm` | `crates/orbivisor-api/src/updates.rs::write_sources_writes_replaces_and_leaves_unmanaged_files` `crates/orbivisor-api/src/updates.rs::write_auth_writes_0600_replaces_removes_and_leaves_unmanaged_files` `packaging/tests/maint-test.sh` | 시험 |
| 다시 확인 요청은 그 노드에서 도는 확인 Task 하나를 돌려준다 | `crates/orbivisor-api/src/updates.rs::refresh_updates` `crates/orbivisor-api/src/updates.rs::refresh_waiting` `crates/orbivisor-api/src/updates.rs::check_waiting` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/tests/updates.rs::refresh_runs_a_task_that_records_the_updates` `crates/orbivisor-api/tests/updates.rs::refresh_returns_the_unfinished_check` `crates/orbivisor-api/tests/updates.rs::refresh_checks_the_node_and_the_caller` `crates/orbivisor-api/src/updates.rs::a_waiting_check_waits_for_the_running_one` | 시험 |
| 업데이트 요청은 확인하는 온라인 노드에만 받는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/updates.rs::refresh_updates` `crates/orbivisor-api/src/updates.rs::upgrade_node` `crates/orbivisor-api/src/updates.rs::check_updates_supported` `crates/orbivisor-api/src/backups.rs::check_online` `crates/orbivisor-api/src/cluster.rs::require_upgraded` `crates/orbivisor-api/src/updates.rs::check_license` `crates/orbivisor-api/src/ca_rotation.rs::refuse_during_rotation` | `crates/orbivisor-api/tests/updates.rs::refresh_checks_the_node_and_the_caller` `crates/orbivisor-api/tests/updates.rs::refresh_waits_until_every_node_is_upgraded` `crates/orbivisor-api/tests/updates.rs::upgrade_checks_the_node_the_caller_and_other_upgrades` | 시험 |
| 올리는 노드의 확인은 올리기가 끝날 때까지 쉰다 | `crates/orbivisor-api/src/updates.rs::refresh_updates` `crates/orbivisor-api/src/updates.rs::upgrading` `crates/orbivisor-api/src/updates.rs::run_agent` `crates/orbivisor-api/src/updates.rs::refresh_waiting` `crates/orbivisor-api/src/updates.rs::check_waiting` | `crates/orbivisor-api/tests/updates.rs::upgrade_runs_apt_in_a_transient_unit_and_checks_afterwards` `crates/orbivisor-api/tests/updates.rs::a_check_task_during_an_upgrade_succeeds_without_checking` `crates/orbivisor-api/tests/updates.rs::the_agent_skips_checks_while_the_node_is_upgrading` `crates/orbivisor-api/src/updates.rs::a_waiting_check_gives_up_during_an_upgrade` | 시험 |
| 클러스터에서 한 번에 한 노드만 올린다 | `crates/orbivisor-api/src/updates.rs::upgrade_node` `crates/orbivisor-api/src/updates.rs::other_upgrade` `crates/orbivisor-api/src/updates.rs::upgrade` `crates/orbivisor-api/src/janitor.rs::decide` `crates/orbivisor-api/src/updates.rs::refresh_updates` `crates/orbivisor-api/src/updates.rs::upgrading` `crates/orbivisor-types/src/task.rs::is_node_upgrade` `crates/orbivisor-api/src/updates.rs::stops_node` `crates/orbivisor-types/src/upgrade.rs::is_active` | `crates/orbivisor-api/tests/updates.rs::upgrade_checks_the_node_the_caller_and_other_upgrades` `crates/orbivisor-api/tests/updates.rs::the_runner_refuses_an_upgrade_while_another_runs` `crates/orbivisor-api/tests/cluster_upgrades.rs::create_and_control` | 시험 |
| 라이선스의 업데이트가 막히면 enterprise 채널에서 올리지 않는다 | `crates/orbivisor-api/src/updates.rs::check_license` `crates/orbivisor-api/src/subscription.rs::status_of` `crates/orbivisor-types/src/license.rs::evaluate` | — | 코드 |
| 올리기는 도는 VM을 멈추거나 옮기지 않고 노드를 재부팅하지 않는다 | `crates/orbivisor-api/src/updates.rs::upgrade_node` `crates/orbivisor-api/src/updates.rs::apt_script` `packaging/deb/postinst` `packaging/deb/orbivisord.service` | — | 코드 (실기 미확인) |
| 올리기는 데몬 밖의 일시 유닛에서 돈다 | `crates/orbivisor-api/src/updates.rs::start_unit` `crates/orbivisor-api/src/updates.rs::apt_script` `crates/orbivisor-api/src/updates.rs::upgrade_unit` | `crates/orbivisor-api/tests/updates.rs::upgrade_runs_apt_in_a_transient_unit_and_checks_afterwards` `crates/orbivisor-api/src/updates.rs::upgrade_script_runs_in_sh` `crates/orbivisor-api/src/updates.rs::upgrade_unit_and_script` | 시험 (실기 미확인) |
| 올리기의 결과는 유닛의 끝 상태로 정한다 | `crates/orbivisor-api/src/updates.rs::run_unit` `crates/orbivisor-api/src/updates.rs::unit_state` `crates/orbivisor-api/src/updates.rs::upgrade_failed` | `crates/orbivisor-api/tests/updates.rs::upgrade_runs_apt_in_a_transient_unit_and_checks_afterwards` `crates/orbivisor-api/tests/updates.rs::a_failed_upgrade_fails_the_task_with_the_last_log_lines` `crates/orbivisor-api/tests/updates.rs::upgrade_fails_when_systemd_run_fails` `crates/orbivisor-api/src/updates.rs::unit_state_reads_systemctl_show` | 시험 (실기 미확인) |
| 다시 시작한 데몬은 올리기를 이어 본다 | `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/updates.rs::run_unit` `crates/orbivisor-api/src/updates.rs::known_state` `crates/orbivisor-api/src/updates.rs::legacy_upgrade_unit` | `crates/orbivisor-api/tests/updates.rs::a_restarted_opld_keeps_watching_the_upgrade_unit` `crates/orbivisor-api/tests/updates.rs::a_restarted_daemon_keeps_watching_the_old_named_upgrade_unit` `crates/orbivisor-api/tests/updates.rs::an_unit_state_that_stays_unreadable_falls_back_to_the_current_name` `crates/orbivisor-api/tests/updates.rs::an_unreadable_unit_state_does_not_skip_the_old_named_unit` | 시험 (실기 미확인) |
| 사라진 유닛은 로그에 남은 표시로 가린다 | `crates/orbivisor-api/src/updates.rs::run_unit` `crates/orbivisor-api/src/updates.rs::judge_gone` `crates/orbivisor-api/src/updates.rs::exit_status` | `crates/orbivisor-api/tests/updates.rs::a_vanished_unit_that_exited_zero_succeeded` `crates/orbivisor-api/tests/updates.rs::a_vanished_unit_uses_the_exit_status_in_the_log` `crates/orbivisor-api/tests/updates.rs::a_vanished_unit_without_an_exit_status_was_interrupted` `crates/orbivisor-api/tests/updates.rs::a_vanished_unit_with_a_dpkg_audit_report_was_interrupted` `crates/orbivisor-api/tests/updates.rs::resuming_an_upgrade_that_never_started_starts_it` | 시험 (실기 미확인) |
| 올리기가 끝나면 업데이트를 다시 확인한다 | `crates/orbivisor-api/src/updates.rs::upgrade` `crates/orbivisor-api/src/updates.rs::record_check` | `crates/orbivisor-api/tests/updates.rs::upgrade_runs_apt_in_a_transient_unit_and_checks_afterwards` `crates/orbivisor-api/tests/updates.rs::a_failed_upgrade_fails_the_task_with_the_last_log_lines` | 시험 |
| 올리기는 취소하거나 시간으로 끊지 않는다 | `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/disk_move.rs::cancellable` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | — | 코드 |
| CLI는 확인 결과를 표로 보인다 | `crates/orbivisorctl/src/cli.rs::node_updates` `crates/orbivisorctl/src/client.rs::wait_task` `crates/orbivisorctl/src/client.rs::TASK_WAIT` | `crates/orbivisorctl/src/cli.rs::node_updates_shows_the_check` | 시험 |
| CLI는 기다리라고 할 때만 올리기를 기다린다 | `crates/orbivisorctl/src/cli.rs::node_upgrade` `crates/orbivisorctl/src/client.rs::UPGRADE_WAIT` `crates/orbivisorctl/src/client.rs::wait_task_for` | `crates/orbivisorctl/src/cli.rs::node_upgrade_starts_the_task` | 시험 |
| 웹의 노드 목록은 올릴 패키지 수를 배지로 보인다 | `web/src/nodes/NodesPage.tsx::UpdatesBadge` `web/src/nodes/NodesPage.tsx::updatesState` `web/src/nodes/NodeActions.tsx::useNodeActions` | `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 웹은 확인이나 올리기가 도는 동안 단추를 막는다 | `web/src/nodes/NodeUpdatesDialog.tsx::NodeUpdatesDialog` | `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 웹은 올리기 앞에 확인을 받는다 | `web/src/nodes/NodeUpdatesDialog.tsx::NodeUpdatesDialog` | `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 웹의 채널 카드는 구독이 active일 때만 enterprise를 고르게 한다 | `web/src/settings/UpdatesSection.tsx::UpdatesSection` | `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 저장소 스크립트는 고른 채널만 바꾸고 이미 올린 패키지를 덮지 않는다 | `packaging/repo/build-repo.sh` | `packaging/tests/build-repo-test.sh` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-05-install-update-subscription-design.md` 3절과 계획 32가 채널, 소스 파일, 확인, 올리기, 저장소 스크립트를 만들었다.
    구현에서 달라진 것은 설계 §3.8에 있다. 계획 33이 `enterprise` 채널과 인증 파일을 더했다.
  - 계획 74(이름 바꾸기)가 유닛 이름을 `orbivisor-upgrade-…`로 바꾸고 옛 이름의 유닛을 이어 보게 했다. 관리 표시와 로그의 `opl-upgrade:` 줄은
    판이 다른 데몬이 함께 읽으므로 옛 이름 그대로다.
  - 계획 119가 라이선스 유예와 409 `license_required`를, 계획 93이 확인 창의 대기 노드 안내를 더했다. 설계
    `docs/superpowers/specs/2026-12-22-plan143-state-backup-patching-design.md`와 계획 143은 올리는 길을 바꾸지 않았고 `docs/guide/patching.md`를 더했다.
- **실기 확인**: 계획 32의 "알고 받아들인 제한"과 "실행 후 기록"은 진짜 `systemd-run`·`systemctl`로 하는 업그레이드를 CI에서 시험하지 않고 가짜 스크립트로 시험한다고
  적고, 설계 2026-11-05 §3.7은 설치 ISO의 전 구간 시험도 판 표시까지만 보며 실제 업그레이드는 가짜 스크립트 시험으로 한다고 적는다. `(실기 미확인)` 다섯은 이 말을 근거로 한다.
  - 계획 118은 실험실 두 노드의 업그레이드를 꾸러미 단계 `skip`으로 돌리기로 적었고(118-6 시험), 그 계획의 "결과"에는 실험실 업그레이드 기록이 없다. `node-upgrade`를 실제 노드에서
    돌렸다는 기록은 찾지 못했다.
  - 데몬이 다시 시작해도 VM이 계속 도는 것은 계획 74의 "배포(업그레이드 길)"에 실험실 기록이 있다. 바이너리와 유닛을 놓고 새 `postinst configure`를 돌린 것이고 `node-upgrade`로 한 것은 아니다.
  - 저장소 스크립트가 만든 저장소를 진짜 apt가 읽고 `dist-upgrade`를 흉내 내는 것은 CI의 Debian 13 컨테이너(`packaging/tests/repo-test.sh`)가 본다.
- **구성 요소별로 멈추는 것**: `docs/guide/patching.md`의 표 가운데 코드로 확인한 것은 데몬 줄이다(postinst의 `systemctl restart`, 유닛의 `KillMode=process`).
  커널·QEMU·OVN·swtpm 줄은 배포판 패키지의 동작이라 이 저장소의 코드로 확인할 수 없다. 올리기는 `dist-upgrade`라 이 패키지들도 함께 올리고, 안내서는 OVN·OVS가 다시
  시작하는 동안 그 노드 VM의 네트워크가 잠깐 끊길 수 있고 새 커널은 재부팅한 뒤, 새 QEMU는 VM을 새로 켜거나 옮긴 뒤에 쓰인다고 적는다. 데몬이 다시 시작하는 동안의 HA 리스와 watchdog은 `node-fencing`이다.
- **인증 파일과 `http://`**: `docs/guide/subscription.md`는 apt가 이 인증을 https에만 보내므로 `apt_url`이 `http://`면 인증이 가지 않는다고 적는다. apt의 동작이라 이 저장소의
  코드로는 확인할 수 없다. 인증 줄의 모양도 그 안내서에 있다.
- **문서와 코드의 차이**:
  - `docs/guide/getting-started.md` 업데이트의 "거절"과 `POST /nodes/{key}/upgrade`의 API 설명 — 거절은 `updates_unsupported`·`node_offline`·`cluster_upgrading`·`upgrade_in_progress`다
    — `enterprise` 채널이면 409 `license_required`도 있다(`docs/guide/subscription.md`의 "유예와 막는 것"은 바르게 적는다). `crates/orbivisor-api/src/updates.rs::check_license`
  - `crates/orbivisor-api/src/updates.rs`의 `UpdateAgent::shutdown` 주석 — 멈출 때 도는 apt 명령은 혼자 끝난다 — 명령을 `kill_on_drop`으로 띄워 함께 끊는다. `crates/orbivisor-api/src/updates.rs::apt`
  - 설계 §3.8의 웹 — 행 메뉴 "업데이트…"는 admin에게만 있다 — `cluster.read`가 있으면 보인다. `web/src/nodes/NodeActions.tsx::useNodeActions`
  - `GET /settings`를 로그인한 누구나 읽는다는 글은 대장 D-458이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 업그레이드 요청이 실행 중인 `san-prepare`와 겹쳐 거절되는 경우는 시험이 있다. 대기 중인 준비와의 충돌, 실행기 재검사 및 클러스터 업그레이드 각 단계별 거절은 코드로 확인했다.
  - 묶음 준비와 패키지 설치 중 동시 요청을 다르게 처리하는 조건은 코드로 확인했다.
  - 노드는 시작 1분 뒤와…: "다른 확인이 도는 중이다"의 상태를 고치지 않는 것(시험은 기다리지 않는 것까지 본다). 한 번 확인한 뒤의 둘째 확인(건너뛴 회차 뒤에 `check_interval`로 다음 회차가 도는 것은 시험이 있다).
  - enterprise 채널은 구독이…: 끝난 구독(`expired`)의 400(시험은 키가 없을 때와 노드가 한도를 넘은 때를 본다).
  - 채널이 바뀌면…: "채널과 무관한 설정이 바뀌었다", "인증 파일을 지우기만 했다"의 확인을 앞당기지 않는 것.
  - 저장소 주소와 공개 키가…: "주소가 없다", "공개 키가 없다"의 로그 경고. 관리 표시가 없는…: "관리자가 직접 쓴 소스 파일"의 로그 경고,
    패키지를 올릴 때 관리자가 쓴 파일이 남는 것(시험은 관리 표시가 있는 파일로만 본다).
  - enterprise 채널이면…: "유예가 끝났다"의 주기 확인 앞에서 다시 맞추는 것(내용이 없어지는 것은 단위 시험이 본다). "키가 여럿이다".
  - 다시 확인 요청은…: 10분 한도, "확인하는 중에 데몬이 다시 시작했다"(다른 종류의 Task로 같은 규칙을 보는 시험은 `tasks`에 있다).
  - 업데이트 요청은…: 거절의 차례("거절할 까닭이 겹친다").
  - 클러스터에서 한 번에…: "두 노드로 온 요청이 함께 지나갔다"의 `apt-get`을 부르지 않는 것(시험은 `systemd-run`을 부르지 않는 것과 Task의 오류를 본다), "앞의 올리기가 끝났다"의 `failed` 뒤, "올리던 노드가 꺼진 채다"(리더가 Task를 끝내는 규칙의 시험은 `tasks`에 있다).
  - 올리기는 데몬 밖의…: "업데이트가 꺼진 채 Task를 받았다"(확인 Task의 같은 글만 시험이 있다), `apt-get update`가 실패하면 `dist-upgrade`를 돌리지 않는 것(시험은 명령 글만 본다),
    로그를 지우지 않는 것(계획 32의 "알고 받아들인 제한"도 그렇게 적는다).
  - 다시 시작한 데몬은…: "유닛의 상태를 읽지 못한다"의 60번이라는 수(시험은 65번 넘게 읽은 뒤 옛 이름을 찾지 않는 것을 본다).
  - 사라진 유닛은…: "띄운 유닛이 셸을 시작하지 못했다".
  - 올리기가 끝나면…: "다시 확인이 실패했다", 시작하지 않은 올리기 뒤에는 확인하지 않는 것.
  - CLI는 확인 결과를…: `-o json`의 `null`, "다시 확인이 끝나지 않거나 실패했다". CLI는 기다리라고…: Task가 실패한 때와 24시간 한도.
  - 웹의 노드 목록은…: 아직 확인하지 않은 노드의 칸에 보이는 `—`(시험은 단추의 이름만 본다).
- **근거가 `코드`인데 일부만 보는 시험이 있는 것**: 도는 VM을 멈추거나 옮기지 않는 것은 `packaging/tests/maint-test.sh`가 패키지를 올릴 때 enable된 `orbivisord.service`만 다시 시작하는 것을,
  `packaging/tests/build-deb-test.sh`가 유닛의 `KillMode=process`를, `crates/orbivisor-api/src/updates.rs::upgrade_unit_and_script`가 재부팅이 없는 명령 전체를 단언한다. 취소의 409 `not_cancellable`은
  `crates/orbivisor-api/tests/disk_move.rs`가 끝난 볼륨 옮기기 Task로만 단언한다.
- **다루지 않는 것**:
  - 노드를 차례로 올리는 조율과 사전 점검(`updates`·`updates_failed`), 다시 켜기 Task — `cluster-upgrade`
  - 판을 적지 않은 노드의 판정과 409의 글 — `version-compat`, 설정 저장·`If-Match`·권한·CLI `settings` — `cluster-settings`, 설정 화면의 틀 — `settings-ui`
  - 라이선스 키의 검증과 상태(`active`·`expired`)·유예·업데이트 권리의 셈 — `license`(그 상태로 채널 고르기·올리기를 막는 것과 인증 파일에 쓸 키를 고르는 것은 이 스펙)
  - 구성 요소 판(`status.components`)과 권고 대조 — `security-advisories`, 보안 점검의 `updates` 항목 — `security-baseline`
  - 비우기와 유지보수 — `node-maintenance`, 올리는 동안 전원 관리가 끄기를 멈추는 것 — `dpm`, 대기 노드 깨우기 — `node-standby`, 낮은 판의 합류 거절 — `cluster-membership`
  - Task의 조회와 재시작 뒤 공통 처리, 오프라인이거나 지운 노드의 Task를 리더가 끝내는 규칙 — `tasks`, 노드를 클러스터에서 지우기 — `cluster-membership`, `cluster_upgrading`일 때의 선언형 적용 — `declarative-apply`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 패키지를 지워도 저장소 인증 파일이 남는다. 지금 동작 — postrm은 `remove`·`purge` 때 관리 표시가 있는 소스 파일만 지우고 인증 파일은 보지
    않는다. 의심하는 까닭 — 라이선스 키에서 나온 인증 값이 든 파일이고, 소스 파일과 공개 키는 함께 지워진다. 반대 근거 — postrm은 `purge`여도 키가 든 클러스터 상태
    (`/var/lib/orbivisor`)를 일부러 남기고 인증 파일은 0600이라, 이 파일만 남는 것은 관리자가 그 데이터를 손으로 지운 뒤다.
    앵커 — `packaging/deb/postrm`, `crates/orbivisor-api/src/updates.rs::write_auth`.
  - 결함 의심: `systemctl`이 계속 실패로 끝나면 올리기 Task가 끝나지 않아 클러스터의 모든 올리기가 409 `upgrade_in_progress`로 막힌다. 지금 동작 — 이어 보기 첫머리의 60번
    뒤에 도는 본 반복은 유닛의 상태를 읽지 못한 회차를 상한 없이 다시 보고, `node-upgrade`에는 시간 한도도 취소도 없으며 데몬을 다시 시작해도 다시 이어 본다. `systemctl`이
    다시 읽히거나, 노드를 클러스터에서 지우거나, 그 노드의 업데이트를 끄고 데몬을 다시 시작해야 풀린다(뒤의 둘은 Task가 실패로 끝난다). 클러스터 업그레이드도 걸린다: 사전 점검
    `busy`가 시작을 막고, 이미 도는 업그레이드의 꾸러미 단계는 그 Task가 같은 노드의 것이면 끝나기를 기다리고 다른 노드의 것이면 `upgrade_in_progress`로 실패한다. 의심하는 까닭 — 첫머리에는 망가진 systemd를 까닭으로 상한을 두었는데 본 반복에는 없다. 설계 §3.8은 다음 `poll`에 다시
    본다고만 하고 코드 주석은 systemd 자신을 올리는 잠깐을 들 뿐, 계속 실패하는 때를 어떻게 하는지 적은 문서는 찾지 못했다. 앵커 — `crates/orbivisor-api/src/updates.rs::run_unit`,
    `crates/orbivisor-api/src/updates.rs::unit_state`, `crates/orbivisor-api/src/tasks.rs::execute`, `crates/orbivisor-api/src/tasks.rs::perform`.
  - 의문(대장 `Q-1756`): `dist-upgrade`가 지울 패키지는 확인 결과와 웹·CLI에 보이지 않는다. 올리기는 `-y`라 묻지 않고 지운다. 단위 시험 `parse_simulate_reads_inst_lines`는 `Remv` 줄이 든 출력에서
    `Inst` 줄만 고르는 것을 단언하지만, 지울 패키지를 알리지 않는 것이 의도인지는 말하지 않는다. 앵커 — `crates/orbivisor-api/src/updates.rs::parse_simulate`.
  - 의문: `apt_url`도 빌드에 넣은 주소도 비게 되거나 업데이트를 끄면 노드가 전에 쓴 소스 파일이 남아 옛 주소와 채널을 계속 가리킨다. 끈 노드에는 인증 파일도 남는다.
    앵커 — `crates/orbivisor-api/src/updates.rs::sync_sources`, `crates/orbivisord/src/config.rs::updates_config`.
  - 대장 Q-607(`cluster-upgrade`): 올리기가 끝나기 전에 업데이트 목록을 새로 써서 커널을 올린 노드의 재부팅 판정이 틀어진다. 이 스펙의 "올리기가 끝나면 업데이트를 다시 확인한다"가
    그 앞 동작이다.
  - 대장 Q-618(`cluster-upgrade`)에 더한 것: 꾸러미 단계도 같은 올리기라 `apt-get update`가 실패하면 `dist-upgrade`를 하지 않고 Task가 실패한다. 인증 없이 저장소가 어떻게 답하는지는
    Orbivisor 밖이라 확인하지 않았다.
  - 대장 `Q-1780`(`security-advisories`): 올리기가 `orbivisor` 패키지를 바꾸지 않으면 데몬이 다시 켜지지 않아, 함께 올라간 QEMU·OVS·OVN·swtpm의 판(`status.components`)이 하루까지 앞 판으로 남는다.
