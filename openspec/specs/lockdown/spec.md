# lockdown

> 기준 main `6f633c4b` (2026-12-24) · 도메인 access · 계보 계획 104 · 안내서 `docs/guide/security.md#잠금-모드`

## Purpose

잠금 모드는 클러스터 설정 하나로 모든 Linux 노드의 원격 셸(SSH와 Cockpit)을 끄고, 가장 센 모드에서는 로컬 콘솔 로그인까지 막는다. 훔친 노드 계정으로 셸을 얻는 길을
줄이려는 관리자가 API, CLI, 웹으로 쓰며, 예외 사용자만 SSH를 쓰게 둘 수 있다. 노드는 바꾸기 전 상태를 적어 두었다가 되돌리고, API가 없을 때는 노드의 root가 그
노드의 잠금만 푼다.

## Requirements

### Requirement: 잠금 설정은 보낸 값 전체로 바뀐다

API는 `PATCH /settings`의 `lockdown`을 받으면 모드(`off`, `normal`, `strict`)와 예외 사용자를 보낸 값 전체로 바꾸고, 모드가 `off`이면 예외 사용자까지 설정에서 지워야
한다(SHALL).

#### Scenario: 예외 사용자를 적지 않고 모드를 바꾼다

- **GIVEN** 설정이 예외 사용자 `admin`의 `normal`이다
- **WHEN** `{"lockdown": {"mode": "strict", "confirm": "strict"}}`를 보낸다
- **THEN** 200이고 저장된 설정은 예외 사용자가 없는 `strict`다

#### Scenario: 끄기

- **WHEN** `{"lockdown": {"mode": "off", "exception_users": ["admin"]}}`를 보낸다
- **THEN** 200이고 응답의 `spec`에 `lockdown`이 없다
- **AND** 다시 `normal`로 바꿀 때 `admin`을 적지 않으면 예외 사용자는 없다

### Requirement: 예외 사용자는 root가 아닌 서로 다른 이름 16개까지다

API는 `exception_users`가 16개를 넘거나, `root`가 있거나, `[a-z_][a-z0-9_-]*` 꼴의 32자 이하가 아닌 이름이 있거나, 같은 이름이 두 번 있으면 400 `invalid_request`로
거절해야 한다(SHALL).

#### Scenario: 받지 않는 이름

- **WHEN** 예외 사용자로 `root`, `Admin`, `1ops`, `a.b`, 빈 글, 33자 이름을 하나씩 보낸다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: 수와 겹침

- **WHEN** 서로 다른 이름 17개나 `["a", "a"]`를 보낸다
- **THEN** 400 `invalid_request`다
- **AND** 16개는 받는다

#### Scenario: 끄면서 틀린 이름을 보낸다

- **WHEN** `{"lockdown": {"mode": "off", "exception_users": ["root"]}}`를 보낸다
- **THEN** 끄기인데도 400 `invalid_request`다

#### Scenario: 노드에 없는 이름

- **WHEN** 어느 노드에도 없는 사용자 `ghost`를 보낸다
- **THEN** API는 받는다(노드마다 있는지는 노드가 확인해 상태로 알린다)

### Requirement: strict는 보낼 때마다 확인을 받는다

API는 `mode`가 `strict`인 `lockdown`에 `confirm: "strict"`가 없으면 400 `confirmation_required`로 거절해야 한다(SHALL).

#### Scenario: 확인이 없거나 다르다

- **WHEN** `{"mode": "strict"}`나 `{"mode": "strict", "confirm": "yes"}`를 `lockdown`으로 보낸다
- **THEN** 400 `confirmation_required`이고 설정은 그대로다

#### Scenario: 이미 strict인 클러스터의 예외 사용자를 바꾼다

- **GIVEN** 설정이 `strict`다
- **WHEN** 예외 사용자만 달리한 `strict`를 `confirm` 없이 보낸다
- **THEN** 400 `confirmation_required`다

#### Scenario: 틀린 이름과 빠진 확인이 겹쳤다

- **WHEN** 예외 사용자 `root`의 `strict`를 `confirm` 없이 보낸다
- **THEN** 이름 검사가 먼저라 400 `invalid_request`다

### Requirement: Linux 노드는 저마다 설정에 맞추고 60초마다 다시 맞춘다

orbivisord는 Linux에서 일반 노드와 등록을 마친 위트니스마다 다른 노드를 기다리지 않고 클러스터 설정의 잠금 모드에 맞추고, 바뀐 것이 없어도 60초마다 다시 맞춰야
한다(SHALL).

#### Scenario: 설정이 바뀌었다

- **WHEN** 관리자가 모드를 `off`에서 `normal`로 바꾼다
- **THEN** 일반 노드는 5초마다 도는 검사에서 바뀐 것을 보고 곧바로 맞춘다
- **AND** 위트니스는 60초마다 보므로 60초까지 늦는다
- **AND** 노드 사이의 차례는 없고, 한 노드가 맞추지 못해도 다른 노드는 맞춘다

#### Scenario: 바뀐 것이 없다

- **WHEN** 설정도 비상 해제 표시도 그대로다
- **THEN** 일반 노드는 5초 검사 12번(보통 60초)마다, 위트니스는 60초마다 다시 맞춘다
- **AND** 명령이 실패한 맞추기도 앞당겨 다시 하지 않고 이 간격을 따른다

#### Scenario: 맞추는 동안 설정이 또 바뀐다

- **GIVEN** 일반 노드가 `normal`에 맞추는 중이다
- **WHEN** 설정이 `off`로 바뀐다
- **THEN** 하던 맞추기를 끝낸 뒤의 첫 검사에서 `off`에 맞춘다

#### Scenario: 한 노드 안의 차례

- **WHEN** 노드가 `strict`에 맞춘다
- **THEN** 처음 상태 기록, SSH, Cockpit, 로컬 콘솔, 예외 사용자 확인, 상태 읽기 차례로 한다
- **AND** 앞 단계의 명령이 실패해도 까닭을 모아 두고 다음 단계로 간다(처음 상태를 적지 못한 때만 멈춘다)

#### Scenario: 명령이 답하지 않는다

- **WHEN** 유닛을 끄는 `systemctl`이 30초 안에 끝나지 않는다
- **THEN** 그 명령을 `timed out` 오류로 세고 다음 단계로 간다

#### Scenario: 새 노드가 합류한다

- **GIVEN** 설정이 `normal`이다
- **WHEN** Linux 노드가 클러스터에 합류한다
- **THEN** 따로 지시하지 않아도 설정이 그 노드에 복제된 뒤의 첫 맞추기에서 잠근다

#### Scenario: 설정을 읽지 못했다

- **WHEN** 노드가 저장소에서 설정을 읽지 못한다
- **THEN** 그 맞추기는 건너뛰고, 설정이 없는 것으로 보아 되돌리지 않는다

#### Scenario: macOS 노드

- **GIVEN** 설정이 `normal`이다
- **WHEN** macOS 노드가 돈다
- **THEN** 아무것도 바꾸지 않고 `status.lockdown`도 적지 않는다

### Requirement: 바꾸기 전 상태를 처음 한 번 적어 둔다

노드는 잠그려고 무엇을 바꾸기 전에 SSH와 Cockpit 유닛의 켜짐(enabled)과 돎(active), mask되지 않은 콘솔 템플릿, 돌던 콘솔을 데이터 디렉터리의 `lockdown.json`에 권한
0600으로 한 번만 적고, 적지 못한 맞추기에서는 아무것도 바꾸지 않아야 한다(SHALL).

#### Scenario: 처음 잠근다

- **WHEN** 잠긴 적 없는 노드가 `normal`에 맞춘다
- **THEN** `lockdown.json`이 권한 0600으로 생긴다

#### Scenario: 잠긴 채 설정을 바꾼다

- **GIVEN** 노드가 예외 사용자 없는 `normal`이라 SSH가 꺼져 있다
- **WHEN** 예외 사용자를 더하거나 `strict`로 바꾼다
- **THEN** 기록은 다시 쓰지 않아 처음 잠그기 전 상태(SSH 켜짐)로 남는다

#### Scenario: 상태를 읽거나 적지 못했다

- **WHEN** 기록이 없는 노드에서 유닛 상태를 읽는 명령이 실패하거나 파일을 쓰지 못한다
- **THEN** 그 맞추기에서는 SSH, Cockpit, 콘솔을 그대로 두고 까닭을 `status.lockdown.error`로 알린다

### Requirement: 예외 사용자가 없으면 SSH를 끈다

노드는 `normal`과 `strict`에서 예외 사용자가 없으면 켜져 있거나 도는 SSH 서비스와 소켓 유닛을 `disable --now`로 꺼야 한다(SHALL).

#### Scenario: 배포판마다 다른 유닛

- **WHEN** 예외 사용자 없는 `normal`에 맞춘다
- **THEN** `ssh.service`가 있는 노드(Debian)는 `ssh.service`와 `ssh.socket`을, 없는 노드(Rocky)는 `sshd.service`와 `sshd.socket`을 본다
- **AND** `status.lockdown.ssh`는 `off`다

#### Scenario: 누가 SSH를 다시 켰다

- **GIVEN** 잠근 노드에서 누가 `sshd.service`를 다시 켰다
- **WHEN** 노드가 다시 맞춘다
- **THEN** `sshd.service`를 다시 끈다
- **AND** 아무도 건드리지 않았으면 바꾸는 명령을 하나도 부르지 않는다

#### Scenario: 예외 사용자를 비운다

- **GIVEN** 예외 사용자 `admin`이 있어 SSH가 돌고 드롭인이 있다
- **WHEN** 예외 사용자를 비운다
- **THEN** 드롭인을 지우고 SSH를 끈다

### Requirement: 예외 사용자가 있으면 그 사용자만 SSH로 받는다

노드는 예외 사용자가 있으면 SSH 유닛을 처음 상태대로 켜 두고 sshd 드롭인 `/etc/ssh/sshd_config.d/00-orbivisor-lockdown.conf`에 `AllowUsers`와 `PermitRootLogin no`를 써서
도는 SSH 서비스에 다시 읽혀야 한다(SHALL).

#### Scenario: 예외 사용자 둘

- **WHEN** Debian 노드가 예외 사용자 `admin`, `ops`의 `normal`에 맞춘다
- **THEN** 드롭인에 `AllowUsers admin ops`와 `PermitRootLogin no`가 있고 `ssh.service`는 켜진 채 다시 읽는다
- **AND** `status.lockdown.ssh`는 `restricted`다

#### Scenario: 같은 드롭인이 이미 있다

- **GIVEN** 앞의 맞추기가 드롭인을 쓰고 SSH에 다시 읽히는 것까지 오류 없이 끝났다
- **WHEN** 예외 사용자가 그대로인 채 다시 맞춘다
- **THEN** 드롭인을 다시 쓰지 않고 SSH를 다시 읽히지 않는다

#### Scenario: 노드에 없는 사용자

- **GIVEN** 노드에 `admin`은 있고 `ghost`는 없다
- **WHEN** 예외 사용자 `admin`, `ghost`에 맞춘다
- **THEN** 드롭인에는 둘 다 적고 `status.lockdown.missing_users`는 `["ghost"]`다

#### Scenario: 예외 사용자 없는 잠금에 예외 사용자를 더한다

- **GIVEN** 잠그기 전에 켜져 있던 `ssh.service`가 예외 사용자 없는 `normal`이라 꺼져 있다
- **WHEN** 예외 사용자 `admin`을 더하고 맞추기가 오류 없이 끝난다
- **THEN** `ssh.service`는 처음 상태대로 켜져 돌고 드롭인이 있으며 `status.lockdown.ssh`는 `restricted`다

#### Scenario: 누가 SSH를 껐다

- **GIVEN** 잠그기 전에 `sshd.service`가 켜져 있었고 예외 사용자 `admin`이 있다
- **WHEN** 누가 `sshd.service`를 끈다
- **THEN** 다음 맞추기에서 처음 상태대로 다시 켜고 띄운다

#### Scenario: 처음부터 SSH를 끈 노드

- **GIVEN** 잠그기 전에 SSH 유닛이 꺼져 있었다
- **WHEN** 예외 사용자가 있는 `normal`에 맞춘다
- **THEN** SSH를 켜지 않고 `status.lockdown.ssh`는 `off`다

### Requirement: 드롭인이 듣는지 sshd로 확인한다

노드는 새로 쓴 드롭인이 `sshd -t`를 통과하지 못하면 지우고, `sshd -T`의 결과가 root 로그인 거부와 예외 사용자 목록 그대로가 아니면 SSH를 `on`으로 알리며, 두 경우 모두 까닭을
`status.lockdown.error`에 남겨야 한다(SHALL).

#### Scenario: sshd가 설정을 거절한다

- **WHEN** 드롭인을 쓴 뒤 `sshd -t`가 실패한다
- **THEN** 드롭인을 지우고 SSH를 다시 읽히지 않으며, 돌던 SSH는 그대로 돈다
- **AND** `ssh`는 `on`이고 `error`에 `sshd rejects the lockdown drop-in, so it was removed`와 sshd의 오류가 있다

#### Scenario: sshd가 드롭인을 읽지 않는다

- **GIVEN** `sshd_config`가 `sshd_config.d`를 포함하지 않는다
- **WHEN** 예외 사용자 `admin`에 맞춘다
- **THEN** `ssh`는 `on`이고 `error`에 `sshd does not apply the lockdown drop-in`이 있다

#### Scenario: 다른 설정이 사용자를 더하거나 뺐다

- **WHEN** `sshd -T`의 `allowusers`가 예외 사용자 목록과 다르다
- **THEN** 여러 줄로 나뉜 것과 차례가 다른 것은 같다고 보고, 이름이 모자라거나 남으면 듣지 않는 것으로 본다

### Requirement: 설치된 Cockpit은 예외 없이 끈다

노드는 `normal`과 `strict`에서 `cockpit.socket`과 `cockpit.service`가 설치되어 있으면 예외 사용자가 있어도 `disable --now`로 꺼야 한다(SHALL).

#### Scenario: Cockpit이 켜진 노드

- **WHEN** `cockpit.socket`이 켜진 Rocky 노드가 `normal`에 맞춘다
- **THEN** `cockpit.socket`을 끄고 `status.lockdown.cockpit`은 `off`다

#### Scenario: Cockpit이 없는 노드

- **WHEN** Cockpit이 없는 노드가 맞춘다
- **THEN** 오류 없이 `status.lockdown.cockpit`이 `absent`다

### Requirement: strict만 로컬 콘솔 로그인을 막는다

노드는 `strict`에서만 `getty@.service`, `autovt@.service`, `serial-getty@.service`를 mask하고 도는 콘솔을 멈추며, `normal`로 돌아가면 처음 상태 기록에 mask되지
않았다고 적힌 템플릿만 풀고 돌던 콘솔을 다시 띄워야 한다(SHALL).

#### Scenario: strict에 맞춘다

- **WHEN** 콘솔이 도는 노드가 `strict`에 맞춘다
- **THEN** 세 템플릿이 모두 mask되고 `getty@tty1.service`가 멈추며 `status.lockdown.console`은 `off`다

#### Scenario: normal로 돌아간다

- **GIVEN** 관리자가 잠그기 전부터 `serial-getty@.service`를 mask해 두었다
- **WHEN** `strict`에서 `normal`로 바꾼다
- **THEN** `getty@.service`와 `autovt@.service`만 풀고 `getty@tty1.service`를 다시 띄운다
- **AND** `serial-getty@.service`는 mask된 채이고 `console`은 `on`이다

### Requirement: off는 노드를 잠그기 전 상태로 되돌린다

노드는 모드가 `off`가 되면 드롭인을 지우고 기록에 켜짐과 돎으로 적힌 유닛과 콘솔만 되돌린 뒤, 유닛과 콘솔을 되돌리고 SSH에 설정을 다시 읽히는 데 오류가 없으면
`lockdown.json`을 지워야 한다(SHALL).

#### Scenario: 처음대로

- **GIVEN** 잠그기 전에 `sshd.service`와 `cockpit.socket`은 켜져 있었고 `sshd.socket`은 꺼져 있었다
- **WHEN** `normal`에서 `off`로 바꾼다
- **THEN** 앞의 둘을 켜고 띄우며 `sshd.socket`은 꺼진 채 둔다
- **AND** `lockdown.json`이 없어진다

#### Scenario: strict에서 곧바로 끈다

- **WHEN** `strict`에서 `off`로 바꾼다
- **THEN** 콘솔을 먼저 되돌리고 이어서 SSH와 Cockpit을 되돌린다

#### Scenario: 잠긴 적 없는 노드

- **WHEN** 기록이 없는 노드의 설정이 `off`다
- **THEN** 유닛을 바꾸는 명령을 부르지 않는다

#### Scenario: 되돌리다 실패했다

- **WHEN** SSH나 Cockpit 유닛을 켜거나 띄우는 명령이 실패한다
- **THEN** 기록을 남겨 두고 `status.lockdown`에 모드 `off`와 까닭을 알리며, 다음 맞추기(보통 60초 뒤)에 다시 되돌린다

#### Scenario: 잠긴 노드의 데몬을 멈춘다

- **WHEN** 잠긴 노드에서 orbivisord를 멈춘다
- **THEN** 잠금과 `lockdown.json`은 그대로 남는다
- **AND** 다시 돌 때 설정이 `off`면(잠금이 꺼진 다른 클러스터에 합류한 때도) 첫 맞추기에서 처음 상태로 되돌린다

### Requirement: systemd가 없는 노드는 잠그지 못했다고 알린다

Linux 노드는 systemd로 부팅하지 않았으면 아무 명령도 부르지 않고, 모드가 `off`가 아닐 때 `status.lockdown.error`로 잠금이 걸리지 않았다고 알려야 한다(SHALL).

#### Scenario: systemd가 없다

- **WHEN** `/run/systemd/system`이 없는 노드에서 설정이 `normal`이다
- **THEN** `ssh`는 `on`, `error`는 `this node does not run systemd; lockdown is not enforced`이고 `lockdown.json`을 만들지 않는다
- **AND** 설정이 `off`면 아무것도 알리지 않는다

### Requirement: 노드는 맞춘 뒤 다시 읽은 상태를 알린다

노드는 맞춘 뒤 SSH와 Cockpit 유닛, sshd 설정, 콘솔 템플릿을 다시 읽은 결과를 노드 리소스의 `status.lockdown`으로 알리고, 모드가 `off`이고 비상 해제도 오류도 없으면
그 칸을 비워야 한다(SHALL).

#### Scenario: 칸과 값

- **WHEN** 잠긴 노드의 `GET /nodes/{key}`를 읽는다
- **THEN** `mode`, `ssh`(`off`, `restricted`, `on`), `cockpit`(`off`, `on`, `absent`), `console`(`on`, `off`)이 있다
- **AND** `missing_users`, `overridden`, `error`는 값이 있을 때만 있다

#### Scenario: 값을 정하는 것

- **WHEN** 맞춘 뒤 상태를 다시 읽는다
- **THEN** `ssh`는 도는 SSH 유닛이 없으면 `off`, 돌고 드롭인이 있으며 `sshd -T`가 읽은 설정이 드롭인과 맞으면 `restricted`, 그 밖에는 `on`이다
- **AND** `cockpit`은 유닛이 없으면 `absent`, 하나라도 돌면 `on`, 아니면 `off`다
- **AND** `console`은 세 템플릿이 모두 mask됐을 때만 `off`다(콘솔이 도는지는 보지 않는다)

#### Scenario: 잠금을 껐다

- **WHEN** 모드가 `off`이고 처음 상태로 되돌렸다
- **THEN** `status.lockdown`이 없다

#### Scenario: 상태가 그대로다

- **WHEN** 60초 뒤 다시 맞춘 결과가 앞과 같다
- **THEN** 잠금 상태 때문에 노드 리소스를 다시 쓰지는 않는다

#### Scenario: orbivisord를 재시작한다

- **WHEN** 잠긴 노드가 다시 등록한다
- **THEN** 일반 노드는 첫 맞추기가 끝날 때까지 앞의 `status.lockdown`이 남는다
- **AND** 위트니스는 등록하면서 그 칸이 비고, 바로 이어지는 맞추기가 다시 적는다

### Requirement: 비상 해제는 API 없이 그 노드의 잠금을 푼다

`orbivisord lockdown release`는 API와 정족수 없이 데이터 디렉터리에 표시 파일 `lockdown-release`를 만들고 그 노드를 곧바로 잠그기 전 상태로 되돌리며, 노드는 표시가 있는 동안
설정을 따르지 않고 `status.lockdown.overridden`을 `true`로 알려야 한다(SHALL).

#### Scenario: 잠긴 노드를 푼다

- **GIVEN** 예외 사용자 없는 `normal`로 잠긴 노드다
- **WHEN** 그 노드에서 `orbivisord lockdown release`를 부른다
- **THEN** SSH와 Cockpit이 처음 상태로 켜지고 `lockdown.json`이 없어진다
- **AND** 설정이 `normal`인 채로도 다시 끄지 않고 `mode`는 `normal`, `overridden`은 `true`다

#### Scenario: 정족수를 잃었거나 데몬이 멈췄다

- **WHEN** 클러스터가 쓰기를 받지 못하거나 orbivisord가 돌지 않는 노드에서 명령을 부른다
- **THEN** 노드의 설정 파일만 읽고 똑같이 되돌린다

#### Scenario: 되돌리다 실패했다

- **WHEN** SSH나 Cockpit 유닛을 되돌리는 명령 하나가 실패한다
- **THEN** 까닭을 내고 0이 아닌 코드로 끝나지만 표시 파일은 남아, 도는 데몬이 다음 맞추기에서 다시 되돌린다

#### Scenario: 표시 파일만 만들었다

- **GIVEN** `strict`라 콘솔로 들어갈 수 없어 다른 매체로 부팅해 `lockdown-release` 파일만 만들었다
- **WHEN** 일반 노드를 보통으로 부팅해 orbivisord가 돈다
- **THEN** 첫 검사에서 처음 상태로 되돌린다

#### Scenario: 잠금이 꺼진 노드에서 부른다

- **GIVEN** 설정이 `off`다
- **WHEN** `orbivisord lockdown release`를 부른다
- **THEN** 표시 파일이 생기고 `status.lockdown`은 `mode`가 `off`, `overridden`이 `true`이며 경보는 울리지 않는다
- **AND** 나중에 `normal`로 바꿔도 그 노드는 `resume`을 부를 때까지 따르지 않고, 그때는 경보가 울린다

#### Scenario: 감사 로그에 남지 않는다

- **WHEN** 노드에서 `release`나 `resume`을 부른다
- **THEN** 감사 로그에는 항목이 없고, 클러스터에는 `status.lockdown.overridden`과 경보로만 드러난다

### Requirement: 재개하면 다시 클러스터 설정을 따른다

`orbivisord lockdown resume`은 비상 해제 표시를 지우고, 도는 데몬은 다음 검사에서 클러스터 설정대로 다시 잠가야 한다(SHALL).

#### Scenario: 해제를 끝낸다

- **GIVEN** 설정이 `normal`이고 노드가 비상 해제 중이다
- **WHEN** `orbivisord lockdown resume`을 부른다
- **THEN** 다음 맞추기에서 SSH를 다시 끄고 `overridden`이 없어진다
- **AND** 일반 노드는 5초마다, 위트니스는 60초마다 표시를 본다

#### Scenario: 해제한 적이 없다

- **WHEN** 표시가 없는 노드에서 부른다
- **THEN** 오류 없이 끝난다

### Requirement: 잠금을 따르지 않는 온라인 노드는 경보를 울린다

리더는 설정의 모드가 `off`가 아닌 동안 온라인 노드의 `status.lockdown`이 비상 해제 중이거나 오류가 있으면 그 노드를 대상으로 경보 `node_lockdown_overridden`을 울려야
한다(SHALL).

#### Scenario: 비상 해제한 노드

- **GIVEN** 설정이 `normal`이고 조건이 `node_lockdown_overridden`인 규칙이 있다
- **WHEN** 노드가 `overridden`을 알린다
- **THEN** 그 노드의 경보가 울리고 글에 `orbivisord lockdown resume`을 하라는 말이 있다
- **AND** 노드가 다시 설정을 따르면 경보가 풀리기 시작한다

#### Scenario: 맞추지 못한 노드

- **WHEN** 노드가 비상 해제 없이 `error`를 알린다
- **THEN** 글이 `Node <이름> cannot apply the lockdown mode: <까닭>`인 경보가 울린다

#### Scenario: 울리지 않는 때

- **WHEN** 설정이 `off`이거나, 노드가 꺼져 있거나, `status.lockdown`이 없거나, `missing_users`만 있다
- **THEN** 경보가 울리지 않는다

### Requirement: 잠금 경보 규칙은 모든 노드가 lockdown을 알릴 때만 생긴다

리더는 모든 노드가 기능 `lockdown`을 알린 뒤에 기본 규칙 `default-node-lockdown-overridden`을 심각도 `warning`, 지속 시간 0초로 한 번 깔고, API는 그 전에 이 조건의 규칙을 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 노드를 하나씩 올린다

- **GIVEN** 다른 기능은 모두 알리지만 `lockdown`을 모르는 노드 `old1`이 있다
- **WHEN** 리더가 다른 기본 규칙을 깐다
- **THEN** 잠금 규칙은 깔지 않는다
- **AND** 리더가 바뀌지 않아도 `old1`이 `lockdown`을 알리면 그때 깐다

#### Scenario: 섞인 판에서 규칙을 만든다

- **GIVEN** `lockdown`을 모르는 노드가 남아 있다
- **WHEN** 조건이 `node_lockdown_overridden`인 규칙을 `POST /alert-rules`로 만든다
- **THEN** 409 `cluster_upgrading`이다(잠금 설정을 켤 때의 409 `feature_unavailable`과 코드가 다르다)

### Requirement: CLI는 strict를 보내기 전에 확인 옵션을 요구한다

CLI `settings lockdown`은 `--except`로 준 이름 전체를 예외 사용자로 `PATCH /settings`에 보내고, `strict`이면 `--yes-strict`가 없을 때 아무것도 보내지 않고 실패해야
한다(SHALL).

#### Scenario: 확인 옵션 없이 strict

- **WHEN** `orbivisorctl settings lockdown strict`를 부른다
- **THEN** 요청을 보내지 않고, 콘솔 로그인도 꺼지며 복구에 부트 로더의 복구 모드가 필요하다는 까닭과 `--yes-strict`를 알린다

#### Scenario: 확인한 strict

- **WHEN** `orbivisorctl settings lockdown strict --except admin,ops --yes-strict`를 부른다
- **THEN** 본문은 `{"lockdown": {"mode": "strict", "exception_users": ["admin", "ops"], "confirm": "strict"}}`다

#### Scenario: 예외 없는 normal

- **WHEN** `orbivisorctl settings lockdown normal`을 부른다
- **THEN** 앞서 정한 예외 사용자를 비우고, 모든 노드의 SSH가 꺼졌다는 줄과 비상 해제 명령을 출력한다

### Requirement: 웹은 엄격으로 바꾸기 전에 묻고 노드마다 맞춘 결과를 보인다

웹 설정 화면의 잠금 모드 카드는 엄격으로 바꾸기 전에 확인을 받고, 예외 사용자를 서버와 같은 규칙으로 저장 전에 검사하며, 노드마다 맞춘 결과를 보여야 한다(SHALL).

#### Scenario: 엄격을 고른다

- **GIVEN** 저장된 모드가 엄격이 아니다
- **WHEN** 엄격을 고른다
- **THEN** 확인 대화상자가 뜨고, 확인해야 엄격이 골라지며 복구 모드 경고가 보인다
- **AND** 저장하면 `confirm: "strict"`와 예외 사용자를 함께 보낸다

#### Scenario: 이미 엄격이다

- **GIVEN** 저장된 모드가 엄격이다
- **WHEN** 예외 사용자만 고쳐 저장한다
- **THEN** 다시 묻지 않고 `confirm: "strict"`를 실어 보낸다

#### Scenario: 예외 사용자를 적는다

- **WHEN** `root`를 적는다
- **THEN** root는 예외 사용자가 될 수 없다는 오류가 보인다
- **AND** 쉼표나 빈칸으로 나눈 이름 가운데 겹친 것은 하나로 줄인다

#### Scenario: 비상 해제 안내

- **WHEN** 보통이나 엄격을 고른다
- **THEN** 노드의 로컬 콘솔에서 `orbivisord lockdown release`를 하라는 안내가 보이고, 끔이면 보이지 않는다

#### Scenario: 노드 줄

- **WHEN** 한 노드는 없는 사용자 `ops`를, 다른 노드는 비상 해제를 알렸다
- **THEN** 앞 노드의 줄에 없는 사용자 `ops`, 뒤 노드의 줄에 풀림(비상)이 보인다
- **AND** `status.lockdown`이 없는 노드는 알리지 않음으로 보인다

### Requirement: 웹 노드 화면은 잠금 상태를 머리의 칩 하나로 보인다

웹 노드 화면은 `status.lockdown`에 오류가 있으면 잠금 오류, 비상 해제 중이면 풀림(비상), 그 밖에 모드가 `off`가 아니면 잠김 칩 하나를 머리에 보여야 한다(SHALL).

#### Scenario: 잠긴 노드와 풀린 노드

- **WHEN** `mode`가 `normal`인 노드와, 거기에 `overridden`까지 `true`인 노드를 차례로 연다
- **THEN** 앞은 잠김 칩만, 뒤는 풀림(비상) 칩만 보인다

#### Scenario: 오류와 비상 해제가 함께 있다

- **WHEN** `error`와 `overridden`이 함께 있는 노드를 연다
- **THEN** 잠금 오류 칩만 보이고 풍선에 까닭이 있다

#### Scenario: 알릴 것이 없다

- **WHEN** `status.lockdown`이 없는 노드를 연다
- **THEN** 잠금 칩이 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 잠금 설정은 보낸 값 전체로 바뀐다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/settings.rs::LockdownPatch` `crates/orbivisor-types/src/lockdown.rs::LockdownSettings` | `crates/orbivisor-api/tests/settings.rs::lockdown_is_checked_confirmed_and_audited` | 시험 |
| 예외 사용자는 root가 아닌 서로 다른 이름 16개까지다 | `crates/orbivisor-types/src/lockdown.rs::check_exception_users` `crates/orbivisor-types/src/lockdown.rs::MAX_EXCEPTION_USERS` `crates/orbivisor-types/src/lockdown.rs::MAX_USER_NAME` `crates/orbivisor-api/src/settings.rs::check_lockdown` | `crates/orbivisor-types/src/lockdown.rs::exception_users_are_checked` `crates/orbivisor-api/tests/settings.rs::lockdown_is_checked_confirmed_and_audited` | 시험 |
| strict는 보낼 때마다 확인을 받는다 | `crates/orbivisor-api/src/settings.rs::check_lockdown` | `crates/orbivisor-api/tests/settings.rs::lockdown_is_checked_confirmed_and_audited` | 시험 |
| Linux 노드는 저마다 설정에 맞추고 60초마다 다시 맞춘다 | `crates/orbivisord/src/checks.rs::LockdownWatch` `crates/orbivisord/src/checks.rs::LOCKDOWN_EVERY` `crates/orbivisord/src/checks.rs::CHECK_INTERVAL` `crates/orbivisord/src/checks.rs::run_once` `crates/orbivisord/src/lockdown.rs::enforce` `crates/orbivisord/src/lockdown.rs::witness_pass` `crates/orbivisord/src/lockdown.rs::wanted` `crates/orbivisord/src/lockdown.rs::COMMAND_TIMEOUT` `crates/orbivisord/src/member.rs::start_witness` `crates/orbivisord/src/member.rs::BRIDGE_REFRESH` | — | 코드 |
| 바꾸기 전 상태를 처음 한 번 적어 둔다 | `crates/orbivisord/src/lockdown.rs::record_first_state` `crates/orbivisord/src/lockdown.rs::FirstState` `crates/orbivisord/src/lockdown.rs::write_private` | `crates/orbivisord/src/lockdown.rs::normal_without_exceptions_disables_ssh_and_cockpit_then_off_restores` `crates/orbivisord/src/lockdown.rs::exceptions_keep_ssh_with_a_drop_in_on_debian` | 시험 |
| 예외 사용자가 없으면 SSH를 끈다 | `crates/orbivisord/src/lockdown.rs::enforce` `crates/orbivisord/src/lockdown.rs::ssh_units` | `crates/orbivisord/src/lockdown.rs::normal_without_exceptions_disables_ssh_and_cockpit_then_off_restores` `crates/orbivisord/src/lockdown.rs::exceptions_keep_ssh_with_a_drop_in_on_debian` | 시험 |
| 예외 사용자가 있으면 그 사용자만 SSH로 받는다 | `crates/orbivisord/src/lockdown.rs::enforce` `crates/orbivisord/src/lockdown.rs::write_drop_in` `crates/orbivisord/src/lockdown.rs::drop_in_text` `crates/orbivisord/src/lockdown.rs::DROP_IN` | `crates/orbivisord/src/lockdown.rs::exceptions_keep_ssh_with_a_drop_in_on_debian` `crates/orbivisord/src/lockdown.rs::drop_in_names_the_users_and_refuses_root` | 시험 |
| 드롭인이 듣는지 sshd로 확인한다 | `crates/orbivisord/src/lockdown.rs::write_drop_in` `crates/orbivisord/src/lockdown.rs::sshd_applies` `crates/orbivisord/src/lockdown.rs::observe` | `crates/orbivisord/src/lockdown.rs::a_rejected_drop_in_is_removed_and_reported` `crates/orbivisord/src/lockdown.rs::drop_in_names_the_users_and_refuses_root` | 시험 |
| 설치된 Cockpit은 예외 없이 끈다 | `crates/orbivisord/src/lockdown.rs::enforce` `crates/orbivisord/src/lockdown.rs::COCKPIT_UNITS` `crates/orbivisord/src/lockdown.rs::present` | `crates/orbivisord/src/lockdown.rs::normal_without_exceptions_disables_ssh_and_cockpit_then_off_restores` `crates/orbivisord/src/lockdown.rs::exceptions_keep_ssh_with_a_drop_in_on_debian` | 시험 |
| strict만 로컬 콘솔 로그인을 막는다 | `crates/orbivisord/src/lockdown.rs::enforce` `crates/orbivisord/src/lockdown.rs::GETTY_TEMPLATES` `crates/orbivisord/src/lockdown.rs::masked` | `crates/orbivisord/src/lockdown.rs::strict_masks_the_console_and_normal_brings_it_back` | 시험 |
| off는 노드를 잠그기 전 상태로 되돌린다 | `crates/orbivisord/src/lockdown.rs::restore` `crates/orbivisord/src/lockdown.rs::first_state` `crates/orbivisord/src/lockdown.rs::reconcile` | `crates/orbivisord/src/lockdown.rs::normal_without_exceptions_disables_ssh_and_cockpit_then_off_restores` `crates/orbivisord/src/lockdown.rs::strict_masks_the_console_and_normal_brings_it_back` | 시험 |
| systemd가 없는 노드는 잠그지 못했다고 알린다 | `crates/orbivisord/src/lockdown.rs::reconcile` `crates/orbivisord/src/lockdown.rs::LockdownEnv` | `crates/orbivisord/src/lockdown.rs::without_systemd_lockdown_is_an_error` | 시험 |
| 노드는 맞춘 뒤 다시 읽은 상태를 알린다 | `crates/orbivisord/src/lockdown.rs::observe` `crates/orbivisord/src/lockdown.rs::reconcile` `crates/orbivisor-types/src/lockdown.rs::NodeLockdown` `crates/orbivisord/src/checks.rs::write_status` `crates/orbivisord/src/lockdown.rs::witness_pass` `crates/orbivisord/src/bootstrap.rs::record_node` `crates/orbivisord/src/bootstrap.rs::register_witness` | — | 코드 |
| 비상 해제는 API 없이 그 노드의 잠금을 푼다 | `crates/orbivisord/src/main.rs::lockdown_command` `crates/orbivisord/src/lockdown.rs::release` `crates/orbivisord/src/lockdown.rs::released` `crates/orbivisord/src/lockdown.rs::RELEASE_FILE` | `crates/orbivisord/src/lockdown.rs::release_restores_and_overrides_until_resume` | 시험 |
| 재개하면 다시 클러스터 설정을 따른다 | `crates/orbivisord/src/main.rs::lockdown_command` `crates/orbivisord/src/lockdown.rs::resume` `crates/orbivisord/src/checks.rs::LockdownWatch` | `crates/orbivisord/src/lockdown.rs::release_restores_and_overrides_until_resume` | 시험 |
| 잠금을 따르지 않는 온라인 노드는 경보를 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::lockdown_findings` `crates/orbivisor-types/src/alert.rs::AlertCondition` | `crates/orbivisor-api/tests/alerts.rs::a_released_node_raises_node_lockdown_overridden` | 시험 |
| 잠금 경보 규칙은 모든 노드가 lockdown을 알릴 때만 생긴다 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/alert.rs::is_lockdown` `crates/orbivisor-types/src/node.rs::LOCKDOWN` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/alerts.rs::lockdown_default_waits_for_the_last_node` `crates/orbivisor-types/src/alert.rs::node_lockdown_overridden_condition` | 시험 |
| CLI는 strict를 보내기 전에 확인 옵션을 요구한다 | `crates/orbivisorctl/src/security.rs::lockdown_body` `crates/orbivisorctl/src/security.rs::set_lockdown` `crates/orbivisorctl/src/cli.rs::SettingsCmd` | `crates/orbivisorctl/src/security.rs::lockdown_body_asks_for_strict_confirmation` `crates/orbivisorctl/src/cli.rs::lockdown_and_hardened_commands_parse` | 시험 |
| 웹은 엄격으로 바꾸기 전에 묻고 노드마다 맞춘 결과를 보인다 | `web/src/settings/LockdownSection.tsx::LockdownSection` `web/src/settings/LockdownSection.tsx::usersError` `web/src/settings/LockdownSection.tsx::splitUsers` `web/src/settings/LockdownSection.tsx::NodeState` | `web/src/settings/LockdownSection.test.tsx` | 시험 |
| 웹 노드 화면은 잠금 상태를 머리의 칩 하나로 보인다 | `web/src/nodes/NodeHeader.tsx::LockdownChip` | `web/src/nodes/NodeHeader.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-14-lockdown-baseline-design.md` 2절과 계획 104(`docs/superpowers/plans/2026-12-14-plan104-lockdown-baseline.md`의 104-1, 104-4)가
  설정, 맞추기, 비상 해제, 경보, CLI, 웹을 만들었다. 같은 계획의 실험실 확인 뒤, 노드를 하나씩 올리는 동안 기본 경보 규칙이 깔리지 않던 결함을 고쳤다. 계획 127은 같은 맞추기 길에
  로그인 경고문을 얹었다(`login-policy`).
- **실기 확인**: 계획 104의 실험실 절은 Rocky 10 노드 둘에서 예외 사용자 `admin`이 있는 `normal`, 비상 해제와 재개, `strict`(콘솔은 mask된 것만 봄), `off`, 경보를 확인했다고 적었다.
  예외 사용자 없는 잠금(SSH 끄기), Cockpit 끄기(그 노드에는 없었다), Debian, 위트니스의 기록은 없다. 실제 장비에서 확인하지 못했다고 밝힌 글은 찾지 못해 `(실기 미확인)`은 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/security.md` 웹 — 카드는 설정 › 일반 › 잠금 모드에 있다 — 잠금·호스트 신뢰 장(`/settings/hardening`)에 있다. `web/src/settings/SettingsPage.tsx::CHAPTERS`
  - `docs/guide/security.md` 비상 해제와 재개(명령의 출력도 같다) — `resume` 뒤 몇 초 안에 다시 잠긴다 — 위트니스는 60초마다 보므로 60초까지 걸린다(같은 안내서의 잠금 모드 절은 이
    늦음을 적었다). `crates/orbivisord/src/lockdown.rs::witness_pass`
  - `docs/guide/security.md` strict에서 되살리기 4번 — 고친 뒤 `orbivisord lockdown resume`을 하거나 클러스터 설정을 `normal`이나 `off`로 바꾼다 — 표시 파일은 `resume`만 지운다. 설정을
    `normal`로 바꿔도 그 노드는 풀린 채이고, `off`로 바꾸면 표시가 남아 다음에 잠글 때도 따르지 않는다. `crates/orbivisord/src/lockdown.rs::resume`,
    `crates/orbivisord/src/lockdown.rs::reconcile`
  - 설계 2.2절 — macOS와 systemd가 없는 노드는 기능 `lockdown`을 알리지 않고 기능 검사에서 뺀다 — 이 빌드의 모든 노드가 알리고, 알리지 않은 노드는 모두 센다(계획 104가 까닭과 함께
    적었다). `crates/orbivisor-types/src/node.rs::LOCKDOWN`
  - 설계 2.4절 — 경보 이름은 `node-lockdown-overridden`이다 — 조건은 `node_lockdown_overridden`, 기본 규칙은 `default-node-lockdown-overridden`이다.
    `crates/orbivisor-types/src/alert.rs::default_safety_rules`
- **근거가 `코드`인 요구사항의 가까운 시험**: 한 번 맞추는 함수의 시험은 `crates/orbivisord/src/lockdown.rs`에 있고 모두 가짜 `systemctl`, `sshd`, `getent`를 쓴다.
  - Linux 노드는…: 주기와 곧바로 맞추기, 위트니스, macOS를 보는 시험은 없다.
  - 노드는 맞춘 뒤…: `normal_without_exceptions_disables_ssh_and_cockpit_then_off_restores`와 `exceptions_keep_ssh_with_a_drop_in_on_debian`은 맞추는 함수가 돌려준 값까지, 타입의
    `settings_and_status_round_trip`은 JSON 꼴만 본다. 노드 리소스에 쓰고 비우는 쪽을 보는 시험은 없다(검사 고리의 시험은 잠금 없이 돈다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 잠금 설정은…: "끄기"의 다시 `normal`로 바꾸는 줄.
  - 예외 사용자는…: "끄면서 틀린 이름을 보낸다", "노드에 없는 이름". `1ops`, `a.b`, 빈 글, 겹침은 검사 함수의 시험만 있고 HTTP 상태는 보지 않는다.
  - strict는…: "이미 strict인 클러스터의 예외 사용자를 바꾼다", "틀린 이름과 빠진 확인이 겹쳤다".
  - 바꾸기 전 상태를…: "상태를 읽거나 적지 못했다"(배포판을 가리는 `ssh.service` 첫 조회의 실패만은 오류로 세지 않는다). "잠긴 채 설정을 바꾼다"는 파일이 아니라 그 뒤의 되돌리기로 확인한다.
  - 예외 사용자가 있으면…: "처음부터 SSH를 끈 노드", "누가 SSH를 껐다".
  - 드롭인이…: "다른 설정이 사용자를 더하거나 뺐다"의 이름이 남는 쪽.
  - 설치된 Cockpit은…: 예외 사용자가 있을 때 끄는 것.
  - off는…: "되돌리다 실패했다", "잠긴 노드의 데몬을 멈춘다".
  - 비상 해제는…: "정족수를 잃었거나 데몬이 멈췄다", "되돌리다 실패했다", "표시 파일만 만들었다", "잠금이 꺼진 노드에서 부른다", "감사 로그에 남지 않는다", 하위 명령의 출력.
  - 재개하면…: 5초와 60초.
  - 잠금을 따르지 않는…: "맞추지 못한 노드", "울리지 않는 때"(시험의 주석은 `off`일 때를 말하지만 단언은 없다).
  - 잠금 경보 규칙은…: "섞인 판에서 규칙을 만든다"는 `crates/orbivisord/tests/upgrade.rs`에 있지만 앞 판이 `lockdown`을 모를 때만 도는 단언이다.
  - CLI는…: 요청을 보내지 않는 것과 출력 줄.
  - 웹은…: "이미 엄격이다", "비상 해제 안내", `status.lockdown`이 없는 노드 줄. 웹 노드 화면은…: "오류와 비상 해제가 함께 있다", "알릴 것이 없다".
- **잠금이 막지 않는 것**(코드로 확인): 끄고 알리는 것은 `ssh.*`이나 `sshd.*`의 서비스와 소켓, Cockpit 유닛뿐이다. 다른 이름의 원격 접속 서비스는 그대로이고 `status.lockdown`에도 나오지 않는다.
  `normal`은 로컬 콘솔과 직렬 콘솔을, `strict`도 부트 로더의 복구 모드를 남긴다(안내서가 의도로 적음). 노드 root만 여는 제어 소켓은 잠금과 상관없다.
- **다루지 않는 것**:
  - `PATCH /settings`의 권한, `If-Match`, 저장과 감사 설명, 모든 노드가 `lockdown`을 알리지 않으면 `off` 말고는 409 `feature_unavailable`인 것 — `cluster-settings`. 설정 이력과 되돌리기 —
    `config-history`. 모든 노드가 알 때만 카드를 보이는 것과 저장 막대 — `settings-ui`
  - 노드가 기능을 알리는 때와 되살리기 — `version-compat`, 관리 명령이 설정 파일을 고르는 차례 — `node-layout`, 노드 화면의 나머지 — `nodes`
  - 맞추기에 앞서 놓는 로그인 경고문과 그 sshd 드롭인 — `login-policy`
  - 점검 항목 `lockdown`, `node-lockdown`, `ssh-root-login`, `ssh-password-auth`가 이 상태를 읽는 것과, 이름만 비슷한 커널 lockdown 값의 점검 `kernel-lockdown` — `security-baseline`
  - 규칙 만들기의 나머지 — `alert-rules`, 기본 규칙 묶음의 표지 — `alert-defaults`, 울림과 풀림의 시간, 무음, 웹 경보 설명의 까닭과 고치는 법 — `alerts`
  - 매니페스트가 `lockdown`을 바꾸지 못하는 것 — `declarative-apply`, VM의 콘솔 — `vm-console`, 이름만 비슷한 OVN 접근 잠금(`sdn lockdown`) — `sdn-lockdown`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(높음): SSH에 설정을 다시 읽히지 못했는데 오류 없이 `restricted`로 알린다. 지금 동작 — 드롭인을 쓴 뒤 `reload`가 실패하거나 그 전에 orbivisord가 멈추면, 도는 sshd는 앞의 설정을 쓴다
    (처음 잠글 때면 제한이 없고, 예외 사용자를 뺄 때면 앞의 목록이다). `reload`가 실패한 맞추기는 `restricted`와 오류를 함께 알리지만, 다음 맞추기부터는 드롭인 글이 같아 다시 읽히지 않고 `sshd -T`는
    파일을 읽으므로 오류 없이 `restricted`다. 경보가 풀리고 점검 `ssh-root-login`도 통과한다. `off`와 비상 해제에서 `reload`가 실패하면 다음 맞추기는 드롭인이 이미 없어 다시 읽히지 않고 기록을 지워,
    앞의 제한이 남는다. 의심하는 까닭 — 설계 2.2절은 60초마다 원하는 상태에 맞춘다고 했고, `restricted`의 뜻은 예외 사용자만 받는 것이다. 로그인
    경고문의 드롭인도 같다(`login-policy`). 대장 `Q-825`. 앵커 — `crates/orbivisord/src/lockdown.rs::write_drop_in`, `crates/orbivisord/src/lockdown.rs::restore`,
    `crates/orbivisord/src/lockdown.rs::observe`, `crates/orbivisord/src/lockdown.rs::reconcile_banner`.
  - 결함 의심(높음, 대장 `Q-867`): SSH 유닛을 읽지 못하면 도는 유닛이 없는 것으로 쳐 `ssh`를 `off`로 알리고, 점검 `ssh-root-login`과 `ssh-password-auth`가 통과한다. 판정은 `security-baseline`에 있다.
    앵커 — `crates/orbivisord/src/lockdown.rs::ssh_units`, `crates/orbivisord/src/lockdown.rs::present`.
  - 결함 의심(높음): 예외 사용자 없는 잠금에 예외 사용자를 더하면 제한을 쓰기 전에 SSH를 켠다. 지금 동작 — 유닛을 켜고 띄운 다음 드롭인 쓰기, `sshd -t`, `reload`를 해서 `reload`가 끝날 때까지 SSH가
    잠금의 제한 없이(잠그기 전 설정대로) 돈다. 드롭인을 쓰지 못하거나 `sshd -t`가 실패하면 그렇게 켜진 채 남고(`ssh`는 `on`, 오류와 경보가 있다), `reload`가 실패하면 켜진 채 앞의 의심과 겹쳐 다음 맞추기부터 오류 없이
    `restricted`다. 의심하는 까닭 — 안내서와 웹은 잠금 모드가 원격 root 로그인을 늘 막는다고 한다. 계획 104와 시험이 이 차례를 적었지만 그 사이가 열린다는 말은 없다. 앵커 —
    `crates/orbivisord/src/lockdown.rs::enforce`, `crates/orbivisord/src/lockdown.rs::write_drop_in`.
  - 결함 의심(중간): 처음 상태를 쓰다 실패한 파일이 남으면 되돌릴 기록 없이 잠근다. 지금 동작 — `lockdown.json`을 제자리에 써서, 파일이 생긴 뒤 쓰기가 실패하면 빈 파일이나 잘린 파일이 남는다. 다음
    맞추기는 파일이 있는 것만 보고 적은 것으로 쳐 빈 기록으로 잠근다(읽지 못한다는 오류와 경보는 이어진다). 그 뒤 `off`와 비상 해제는 SSH, Cockpit, 콘솔을 되돌리지 못하고 읽지 못한다는 오류만 되풀이한다. 다른 까닭으로 깨진 파일도 같다.
    의심하는 까닭 — 코드 주석은 적지 못하면 아무것도 바꾸지 않는다고 하고, 같은 파일의 경고문 쓰기는 옆에 쓰고 바꿔치기한다. 앵커 — `crates/orbivisord/src/lockdown.rs::record_first_state`,
    `crates/orbivisord/src/lockdown.rs::write_private`, `crates/orbivisord/src/lockdown.rs::first_state`.
  - 결함 의심(중간): 정족수 없이 다시 시작한 위트니스는 잠금도 비상 해제 표시도 보지 않는다. 지금 동작 — 등록에 성공해야 맞추기를 시작하는데 등록은 클러스터에 쓰는 일이라, 정족수가 돌아올 때까지
    등록만 되풀이한다. 그동안 다시 켜진 SSH를 끄지 않고, 표시 파일만 만들어서는 풀리지 않으며, `resume`도 듣지 않는다. 이미 끈 유닛과 mask는 디스크에 남아 잠긴 채이고, `orbivisord lockdown release`
    명령은 스스로 되돌린다. 일반 노드의 검사는 등록과 따로 돈다. 의심하는 까닭 — 설계 2.4절과 안내서는 정족수가 없어도 노드 혼자 푼다고 한다. 앵커 —
    `crates/orbivisord/src/member.rs::start_witness`, `crates/orbivisord/src/bootstrap.rs::register_witness`.
  - 결함 의심(중간): `normal`이 잠근 뒤에 관리자가 막은 콘솔을 다시 연다. 지금 동작 — 처음 상태 기록에 mask되지 않았다고 적힌 콘솔 템플릿을 잠근 뒤 관리자가 mask하면, `normal`의 다음 맞추기가 풀고
    처음에 돌던 콘솔을 띄운다. 오류도 경보도 없다. 의심하는 까닭 — 코드 주석은 잠금이 mask한 템플릿만 되돌린다고 하고, 안내서와 설계 2.2절의 표는 `normal`이 로컬 콘솔을 그대로 둔다고 한다. 앵커 —
    `crates/orbivisord/src/lockdown.rs::enforce`.
  - 결함 의심(중간): SSH 서버가 없는 노드도 예외 사용자가 있으면 잠금 오류가 된다. 지금 동작 — SSH 유닛이 없어도 드롭인을 쓰고 `sshd -t`를 불러, 맞출 때마다 실행하지 못했다는 오류를 알리고 경보가
    울린다(`ssh`는 `off`다). 의심하는 까닭 — 같은 노드의 보안 사실 수집은 sshd가 없으면 부르지 않고 원격 로그인이 없는 것으로 본다. 앵커 — `crates/orbivisord/src/lockdown.rs::enforce`,
    `crates/orbivisord/src/security.rs::sshd_facts`.
  - 결함 의심(낮음): 콘솔을 다시 띄우지 못하면 다시 시도하지 않는다. 지금 동작 — 템플릿은 풀렸는데 콘솔을 띄우는 명령이 실패하면 그 맞추기만 오류를 알린다. 다음 맞추기는 풀 템플릿이 없어 건너뛰고,
    `off`면 기록을 지우고 상태를 비우며 `normal`이면 `console`을 `on`으로 알린다. 의심하는 까닭 — SSH와 Cockpit 유닛은 지금 상태를 다시 읽어 되풀이한다. 첫 의심과 뿌리가 같다(지금 상태가 아니라 방금
    바꿨는지로 할 일을 정한다). 앵커 — `crates/orbivisord/src/lockdown.rs::restore`, `crates/orbivisord/src/lockdown.rs::enforce`.
  - 결함 의심(낮음): 비상 해제와 데몬의 맞추기가 겹치면 해제한 노드가 잠긴 채 남을 수 있다. 지금 동작 — 맞추기는 표시를 시작할 때 한 번만 본다. 맞추기가 기록을 확인한 뒤에 해제 명령이 SSH,
    Cockpit, 콘솔을 되돌리고 기록을 지우면, 그 맞추기가 되돌린 것을 다시 끈다(콘솔은 `strict`일 때). 명령은 성공으로 끝나고, 기록이 없어 다음 맞추기도 명령을 다시 부르는 것도 되돌리지 못한다. 상태는
    `overridden`이 `true`인 채 `ssh`, `cockpit`, `console` 가운데 다시 끈 것이 `off`다. 의심하는 까닭 — 비상 해제는 처음 상태로 되돌리는 명령인데 둘이 서로를 기다리지 않는다. 앵커 —
    `crates/orbivisord/src/lockdown.rs::reconcile`, `crates/orbivisord/src/lockdown.rs::release`.
  - 결함 의심(낮음): 잠근 뒤 SSH나 Cockpit 꾸러미를 지우면 되돌리기가 끝나지 않는다. 지금 동작 — 기록에 켜짐이나 돎으로 적힌 유닛이 없어졌어도 켜려다 실패해, 설정이 `off`인데도 기록과
    `status.lockdown.error`가 남는다(잠금 오류 칩과 점검 실패가 이어지고, `off`라 경보는 없다). 비상 해제 명령은 0이 아닌 코드로 끝난다. 의심하는 까닭 — 잠글 때는 있는 유닛만 다룬다. 앵커 —
    `crates/orbivisord/src/lockdown.rs::restore`, `crates/orbivisord/src/lockdown.rs::present`.
  - 결함 의심(낮음): 웹에서 모드를 끔으로 둔 채 적은 예외 사용자는 저장됐다는 알림과 함께 사라진다. 지금 동작 — 칸을 고칠 수 있고 요청도 성공하지만, 서버가 `off`의 예외 사용자를 버려 칸이 다시 빈다.
    의심하는 까닭 — 끔이면 저장되지 않는다는 말이 화면에 없다. 앵커 — `web/src/settings/LockdownSection.tsx::LockdownSection`, `crates/orbivisor-api/src/settings.rs::patch_settings`.
  - 결함 의심(낮음): 예외 사용자가 있어 SSH가 `restricted`인 노드도 잠김 칩의 풍선은 SSH가 꺼졌다고 한다. 의심하는 까닭 — 설정 카드의 노드 줄은 SSH 예외 사용자만이라고 한다. 앵커 —
    `web/src/nodes/NodeHeader.tsx::LockdownChip`.
  - 의문(대장 `Q-736`과 뿌리가 같다): 잠긴 노드가 클러스터를 떠나거나 꾸러미를 지워도 잠금을 되돌리지 않는다. SSH, Cockpit, 콘솔이 꺼진 채이고 `lockdown.json`이 남는다. 떠나기만 한 노드는
    `orbivisord lockdown release`로 되돌릴 수 있지만, 표시 파일이 남아 다른 클러스터에 합류해도 `resume`할 때까지 잠금을 따르지 않는다. 꾸러미를 지우면 그 명령도 함께 없어져 다시 설치하거나 손으로
    되돌려야 한다. 꺼진 노드를 다른 노드에서 지운 때(`DELETE /nodes/{key}`)도 그 노드에는 아무것도 하지 않는다. 안내서의 잠금 절과 `docs/guide/getting-started.md`의 지우기에 말이 없다. 앵커 — `crates/orbivisord/src/member.rs::leave`, `crates/orbivisord/src/member.rs::close`,
    `crates/orbivisor-api/src/cluster.rs::delete_node`.
  - 의문: 잠근 뒤에 설치한 SSH나 Cockpit 유닛은 끄지만 기록에 없어 `off`가 다시 켜지 않는다. 의도인지 적은 곳을 찾지 못했다. 앵커 — `crates/orbivisord/src/lockdown.rs::restore`.
  - 의문: 이미 열린 SSH와 Cockpit 세션을 끊는 코드가 없다. 유닛을 멈추거나 다시 읽힐 뿐이고, 유닛을 멈출 때 세션이 끝나는지는 저장소 밖의 유닛 설정이 정한다. 안내서에도 말이 없다. 앵커 —
    `crates/orbivisord/src/lockdown.rs::enforce`.
  - 의문: `restricted`는 접속 조건 없이 부른 `sshd -T`로 정한다. `sshd_config`에 조건부(`Match`) 설정이 있으면 조건에 따라 달라지는 값을 보지 못할 수 있다. sshd의 동작은 여기서 확인하지 않았다. 앵커 —
    `crates/orbivisord/src/lockdown.rs::observe`, `crates/orbivisord/src/lockdown.rs::sshd_applies`.
  - 의문: SSH를 꺼 둔 Debian 노드에서 `sshd -t`가 실행 디렉터리가 없다며 실패할 수 있다. 그러면 "처음부터 SSH를 끈 노드"에 오류와 경보가 따라온다. sshd의 동작은 여기서 확인하지 않았다. 앵커 —
    `crates/orbivisord/src/lockdown.rs::write_drop_in`.
  - 의문(대장 `Q-571`과 같은 꼴): CLI `settings lockdown`은 `--output json`을 주어도 글자 줄을 낸다. 앵커 — `crates/orbivisorctl/src/security.rs::set_lockdown`.
  - 의문(대장 `Q-286`과 같은 목록): 매니페스트로 설정을 처음 만들 때 적은 `lockdown`은 계획에는 나오지만 적용이 알리지 않고 버린다. 설정이 이미 있으면 지금과 다른 `lockdown`은 `immutable`로 막고, 적지
    않으면 지금 값을 둔다. 통째로 바꾸는 적용과 설정 이력 되돌리기는 적지 않은 것도 바꾼 것으로 쳐, 잠금이 그때와 다르면 `immutable`로 막힌다. 계획 104는 `strict` 확인을 실을 자리가 없어 뺐다고 했으나 처음 만들 때는 말하지 않는다. 앵커 —
    `crates/orbivisor-api/src/declarative/kinds/settings.rs::PATCHABLE`, `crates/orbivisor-api/src/declarative/plan.rs::compare`.
