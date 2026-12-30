# system-logs

> 기준 main `369fe894` (2026-12-30) · 도메인 observe · 계보 계획 138 · 안내서 `docs/guide/logs.md#노드-로그`

## Purpose

노드 로그와 VM 로그는 장애가 났을 때 노드에 SSH로 들어가지 않고 API와 웹에서 바로 읽는 로그다. 노드 로그는 정해 둔 출처의 journald 줄이고, VM 로그는
QEMU의 오류 출력과 직렬 콘솔 기록의 이번 실행과 지난 실행이다. 클러스터 관리자는 노드 로그를, VM의 콘솔을 열 수 있는 사람은 그 VM의 로그를 읽으며,
비밀 같은 값은 가려서 나온다.

## Requirements

### Requirement: 노드 로그는 루트의 `cluster.admin`이 있어야 읽는다

API는 `GET /nodes/{key}/logs`와 `GET /nodes/{key}/logs/sources`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: viewer와 operator

- **WHEN** 역할이 `viewer`나 `operator`인 사용자가 `GET /nodes/node1/logs?source=kernel`이나 `GET /nodes/node1/logs/sources`를 부른다
- **THEN** 403이고 노드는 `journalctl`도 `systemctl`도 돌리지 않는다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 `GET /nodes/node1/logs?source=kernel`을 부른다
- **THEN** 401이다

### Requirement: 데몬은 표준 출력이 저널에 연결된 때만 로그 등급을 붙인다

`orbivisord`는 시작할 때 `JOURNAL_STREAM`과 표준 출력의 장치 번호·inode가 일치하면 로그 이벤트 맨 앞에 등급을 붙이고 그 밖에는 원래 형식으로 써야 한다(SHALL).

#### Scenario: 저널에 오류와 경고를 쓴다

- **WHEN** 표준 출력과 `JOURNAL_STREAM`의 `장치:inode`가 같고 오류·경고·정보·디버그 이벤트를 출력한다
- **THEN** 각 이벤트 앞에 차례로 `<3>`, `<4>`, `<6>`, `<7>`이 붙고 뒤의 등급 이름과 본문은 그대로다
- **AND** 추적 수준(`TRACE`)도 `<7>`이다

#### Scenario: 표준 출력을 다른 파일로 돌린다

- **WHEN** `JOURNAL_STREAM`이 없거나 값이 `1:23`인데 표준 출력이 `1:42`이거나 표준 출력의 파일 정보를 얻을 수 없다
- **THEN** 오류 이벤트에도 `<3>`을 붙이지 않는다

### Requirement: 노드 로그는 정해 둔 출처만 읽는다

API는 `source`로 `orbivisord`, `kernel`, `network`, `storage`, `ceph`, `system`만 받고, 노드는 그 출처에 정해 둔 유닛의 줄만 셸 없이 부른 `journalctl`로 읽어야
한다(SHALL).

#### Scenario: 유닛이 정해진 출처

- **WHEN** 관리자가 `source=orbivisord`나 `source=system`으로 읽는다
- **THEN** 앞의 것은 `orbivisord.service`의 줄이고, 뒤의 것은 `init.scope`(PID 1), `NetworkManager.service`, `chronyd.service`의 줄이다

#### Scenario: 네트워크와 스토리지

- **WHEN** 관리자가 `source=network`나 `source=storage`로 읽는다
- **THEN** 앞의 것은 `ovn-controller.service`, `ovs-vswitchd.service`, `ovsdb-server.service`의 줄을 담고, 뒤의 것은 `sanlock.service`, `wdmd.service`,
  `iscsid.service`, `multipathd.service`의 줄이다

#### Scenario: 커널

- **WHEN** 관리자가 `source=kernel`로 읽는다
- **THEN** 노드는 유닛 대신 `_TRANSPORT=kernel`로 고르므로 지난 부팅의 커널 줄도 나온다

#### Scenario: Ceph

- **GIVEN** 노드의 systemd에 `ceph-osd@0.service`만 올라와 있다
- **WHEN** 관리자가 `source=ceph`로 읽는다
- **THEN** 노드는 `ceph-mon@*`, `ceph-osd@*`, `ceph-mgr@*`로 유닛을 찾아 `ceph-osd@0.service`의 줄을 읽는다
- **AND** 찾은 유닛이 없으면 `journalctl`을 부르지 않고 빈 `lines`와 `more: false`를 준다

#### Scenario: 목록에 없는 출처

- **WHEN** 관리자가 `source=sshd`를 주거나, `source`를 빼거나, `source=kernel&unit=sshd`처럼 모르는 인자를 더한다
- **THEN** 400 `invalid_request`이고 `journalctl`은 돌지 않는다

### Requirement: 출처 목록은 그 노드에 유닛이 있는지 알린다

API는 `GET /nodes/{key}/logs/sources`에 노드 이름과 여섯 출처를 모두 답하고, 출처마다 그 노드의 systemd에 올라온 유닛이 하나라도 있는지를 `available`로 알려야
한다(SHALL).

#### Scenario: 일부 유닛만 있는 노드

- **GIVEN** 노드에 `orbivisord.service`와 `init.scope`가 올라와 있고 `sanlock.service`는 `not-found`다
- **WHEN** 관리자가 출처 목록을 읽는다
- **THEN** `orbivisord`와 `system`은 `available`이 참이고 `network`, `storage`, `ceph`는 거짓이다
- **AND** `kernel`은 늘 참이다

### Requirement: 잘못된 조건은 로그를 읽기 전에 거절한다

API는 `journalctl`을 돌리기 전에 없는 노드의 로그 읽기를 404 `not_found`로, 개수·찾기 글·시각·커서가 정한 꼴이나 범위를 벗어난 노드 로그 읽기를 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 범위를 벗어난 값

- **WHEN** 관리자가 `limit=0`, `limit=1001`, 201자인 `search`, `level=loud`, `since=yesterday` 가운데 하나를 준다
- **THEN** 400 `invalid_request`다(`limit`은 1~1000, `search`는 200자까지, 시각은 유닉스 밀리초나 RFC 3339다)

#### Scenario: 서로 맞지 않는 값

- **WHEN** `since=2000&until=1000`을 주거나 `before_cursor`와 `after_cursor`를 함께 준다
- **THEN** 400 `invalid_request`다

#### Scenario: journald의 꼴이 아닌 커서

- **WHEN** 영숫자와 `=`, `;`, `-` 밖의 글자가 든 커서나 512자를 넘는 커서를 준다
- **THEN** 400 `invalid_request`다

#### Scenario: 없는 노드

- **WHEN** 관리자가 `GET /nodes/nope/logs?source=kernel`을 부르는데 그런 이름의 노드가 없다
- **THEN** 404 `not_found`다

### Requirement: 커서 없는 읽기는 끝 시각부터 앞으로 새 것부터 준다

노드는 커서가 없는 노드 로그 읽기에서 `until`(없으면 지금)부터 앞으로, `level` 이상인 줄을 `limit`개까지 새 것부터 주어야 한다(SHALL).

#### Scenario: 조건을 주지 않았다

- **WHEN** 관리자가 `GET /nodes/node1/logs?source=orbivisord`를 부른다
- **THEN** 지금부터 앞으로 모든 수준(`level`의 기본은 `debug`)의 줄이 200개까지 새 것부터 나온다

#### Scenario: 수준을 준다

- **WHEN** `level=warning`으로 읽는다
- **THEN** journald의 우선순위 0~4인 줄만 나온다(`error`는 0~3, `info`는 0~6, `debug`는 0~7)

#### Scenario: 밀리초 시각

- **WHEN** `since=1700000000500&until=1700000900001`로 읽는다
- **THEN** 노드는 `since`를 초로 내리고 `until`을 초로 올려 1700000000초부터 1700000901초까지 읽는다

### Requirement: 커서로 앞 줄과 뒤 줄을 이어 읽는다

노드는 `before_cursor`가 있으면 그 줄보다 앞의 줄을, `after_cursor`가 있으면 그 줄보다 뒤의 줄을 읽고, 답의 `cursor`에 그 방향으로 마지막에 훑은 줄을 담아야
한다(SHALL).

#### Scenario: 더 앞 보기

- **GIVEN** 앞 답의 `cursor`가 `c1`이다
- **WHEN** `before_cursor=c1&since=1700000000500`으로 읽는다
- **THEN** 노드는 `journalctl`에 `-r --after-cursor=c1 -S @1700000000`을 넘겨 새 것부터 읽고, `until`은 넘기지 않는다

#### Scenario: 따라 보기

- **GIVEN** 커서 `c3`의 줄 뒤에 `c4`, `c5`가 차례로 쌓였다
- **WHEN** `after_cursor`에 `c3`을 준다
- **THEN** `lines`는 `c5`, `c4` 차례이고 `cursor`는 `c5`이며 `since`와 `until`은 쓰지 않는다

#### Scenario: 처음으로 따라 보기를 시작한다

- **GIVEN** 커서 없는 첫 답의 `lines`가 `c3`, `c2`, `c1` 차례이고 `cursor`는 `c1`이다
- **WHEN** 그 뒤에 쌓인 줄을 이어 읽는다
- **THEN** `after_cursor`에 첫 줄의 커서 `c3`을 주면 새 줄만 나오고, 답의 `cursor`인 `c1`을 주면 이미 받은 `c2`와 `c3`도 다시 나온다
- **AND** 줄이 든 따라 보기의 답부터는 `cursor`가 가장 새 줄이므로 그대로 다음 `after_cursor`로 쓴다

#### Scenario: 더 있을 수 있다

- **WHEN** 훑은 줄이 상한에 닿았거나 고른 줄이 `limit`에 닿았다
- **THEN** `more`가 참이다
- **AND** 훑은 줄이 하나도 없으면 답에 `cursor`가 없다

### Requirement: 찾기는 가린 글에서 글자 그대로 찾는다

노드는 `search`가 있으면 5000줄까지 훑어 비밀 같은 값을 가린 뒤의 글에 그 글자가 대소문자 구분 없이 그대로 든 줄만 주어야 한다(SHALL).

#### Scenario: 대소문자가 다르다

- **WHEN** 글이 `VM start FAILED`인 줄이 있을 때 `search=start fail`로 읽는다
- **THEN** 그 줄이 나온다

#### Scenario: 가려진 값을 찾는다

- **GIVEN** `token=` 뒤의 값이 가려지는 줄이 있다
- **WHEN** 그 값을 `search`로 준다
- **THEN** 그 줄은 나오지 않는다

#### Scenario: 고른 줄이 다 찼다

- **WHEN** 맞는 줄이 `limit`개가 되었다
- **THEN** 거기서 멈추고 `cursor`는 마지막으로 고른 줄, `more`는 참이다
- **AND** 다 차지 않으면 `cursor`는 걸러진 줄까지 쳐서 마지막에 훑은 줄이다

### Requirement: 노드 로그 한 줄은 글을 8 KiB까지 담는다

노드는 줄마다 `at`(유닉스 밀리초), `level`, `unit`, `message`, `cursor`를 담고, 가린 뒤에도 8 KiB를 넘는 글은 글자 경계에서 잘라 `truncated: true`를 붙여야
한다(SHALL).

#### Scenario: 보통 줄

- **WHEN** 우선순위가 3이고 PID가 7인 `orbivisord.service`의 줄을 읽는다
- **THEN** `level`은 `error`, `unit`은 `orbivisord.service`, `pid`는 7이고 `truncated` 칸은 없다

#### Scenario: 유닛이 없는 줄

- **WHEN** 유닛이 없는 커널 줄을 읽는다
- **THEN** `unit`은 syslog 이름인 `kernel`이고 `pid` 칸은 없다

#### Scenario: 긴 글과 UTF-8이 아닌 글

- **WHEN** 글이 12,000바이트인 줄과 UTF-8이 아닌 바이트가 든 줄을 읽는다
- **THEN** 앞의 것은 8,192바이트 이하로 잘리고 `truncated`가 참이며, 뒤의 것은 그 바이트가 바꿈 문자로 나온다

### Requirement: 다른 노드의 로그는 그 노드가 읽어 답한다

API는 다른 노드의 노드 로그와 출처 목록을 노드 사이 연결로 그 노드에 20초까지 묻고, 묻지 못하면 503 `node_unreachable`로 답해야 한다(SHALL).

#### Scenario: 켜진 다른 노드

- **WHEN** 관리자가 노드 `node1`에 `GET /nodes/node2/logs?source=orbivisord`를 부른다
- **THEN** `node2`가 자기 journald를 읽고 비밀 같은 값을 가린 줄을 `node1`에 보내며, 답은 200이다

#### Scenario: 꺼진 노드

- **WHEN** 오프라인인 노드의 로그를 읽는다
- **THEN** 그 노드에 묻지 않고 503 `node_unreachable`이다

#### Scenario: 클러스터 멤버가 아닌 노드

- **WHEN** 노드 리소스는 있지만 클러스터 멤버가 아니거나 연결할 길이 없는 노드의 출처 목록을 읽는다
- **THEN** 503 `node_unreachable`이다

#### Scenario: 멤버가 아닌 노드가 묻는다

- **WHEN** 클러스터 멤버가 아닌 노드가 노드 사이 연결로 노드 로그, 출처 목록, VM 로그 가운데 하나를 달라고 한다
- **THEN** 받은 노드는 권한 거절로 답하고 로그를 읽지 않는다

### Requirement: 기능을 알리지 않은 노드의 로그는 묻지 않는다

API는 노드 로그를 읽을 노드가 `node-logs`를 알리지 않거나 VM 로그를 읽을 다른 노드가 `vm-serial-log`를 알리지 않으면 그 노드에 묻지 않고 409 `node_too_old`로
답해야 한다(SHALL).

#### Scenario: 옛 노드의 노드 로그

- **GIVEN** 롤링 업그레이드 중이라 `node2`가 아직 `node-logs`를 알리지 않는다
- **WHEN** 새 노드에 `GET /nodes/node2/logs?source=kernel`을 부른다
- **THEN** 409 `node_too_old`다

#### Scenario: 옛 노드에 놓인 VM

- **GIVEN** VM `on-old`가 `vm-serial-log`를 알리지 않는 노드에 놓여 있다
- **WHEN** 다른 노드에 `GET /vms/on-old/logs`를 부른다
- **THEN** 409 `node_too_old`다
- **AND** 그 노드가 꺼져 있어도 기능을 먼저 보므로 같은 답이다

### Requirement: journald를 읽지 못한 까닭을 코드로 가른다

API는 노드에 journald가 없으면 409 `logs_unavailable`로, `journalctl`이나 `systemctl`이 실패하면 502 `logs_failed`로 답해야 한다(SHALL).

#### Scenario: journald가 없는 노드

- **WHEN** macOS 개발 노드나 `journalctl` 명령이 없는 노드의 로그를 읽는다
- **THEN** 409 `logs_unavailable`이다

#### Scenario: 명령이 실패했다

- **WHEN** `journalctl`이 0이 아닌 값으로 끝난다
- **THEN** 502 `logs_failed`이고 글은 `journalctl failed: `와 표준 오류의 첫 줄(200자까지)이다
- **AND** 15초 안에 끝나지 않은 명령도 502 `logs_failed`다

### Requirement: 비밀 같은 값은 가려서 보낸다

노드 로그는 글마다, VM 로그는 PEM 개인 키의 시작·끝 표시가 없는 줄마다 `password`, `passwd`, `token`, `secret`, `api_key`(`api-key`, `apikey`), `authorization` 뒤에 `=`나
`:`로 이어진 값과 cephx 키를 `••••`로 바꾸고, 노드 로그는 글 하나에 든 PEM 개인 키의 본문도 바꿔 보내야 한다(SHALL).

#### Scenario: 이름과 값

- **WHEN** 로그 줄이 `login password=<비밀값> ok`나 `{"password": "<비밀값>", "user":"a"}` 꼴이다
- **THEN** 값만 `••••`가 되고 나머지 글은 그대로다
- **AND** 이름의 대소문자는 가리지 않으며 `client_secret=`처럼 앞에 다른 글자가 붙은 이름도 가린다

#### Scenario: 인증 머리말

- **WHEN** 줄에 `Authorization: Bearer <비밀값>`이 있다
- **THEN** `Authorization: Bearer ••••`가 된다

#### Scenario: 이름 없는 cephx 키

- **WHEN** 줄에 이름 없이 cephx 키 꼴의 글(`AQ`로 시작해 `==`로 끝나는 40~42자의 base64)이 있다
- **THEN** 그 글이 `••••`가 된다
- **AND** 더 긴 base64 글의 가운데에 든 같은 꼴은 그대로 나온다

#### Scenario: 노드 로그의 개인 키

- **WHEN** journald의 글 하나에 PEM 개인 키가 시작 표시부터 끝 표시까지 들어 있다
- **THEN** 두 표시 사이가 `••••` 하나로 바뀌고, 끝 표시가 없으면 글의 끝까지 가린다
- **AND** PEM 인증서는 가리지 않는다

#### Scenario: 값이 이어지지 않은 낱말

- **WHEN** 줄이 `token expired for user`나 `tokens=5`다
- **THEN** 그대로 나온다

### Requirement: VM 로그는 여러 줄에 걸친 개인 키의 몸통도 가린다

API는 VM 로그의 글에서 PEM 개인 키의 시작 표시가 있는 줄과 끝 표시가 있는 줄 사이의 줄을 모두 `••••`로 바꿔야 한다(SHALL).

#### Scenario: 여러 줄의 키

- **WHEN** 직렬 콘솔 기록에 시작 줄, 몸통 두 줄, 끝 줄로 된 개인 키가 있다
- **THEN** 몸통 두 줄은 저마다 `••••`이고 시작 줄, 끝 줄, 그 앞뒤의 줄은 남는다

#### Scenario: 시작 줄이 잘려 나갔다

- **GIVEN** 끝만 읽어 글의 첫 개인 키 표시가 끝 줄이다
- **WHEN** VM 로그를 읽는다
- **THEN** 글의 처음부터 그 끝 줄 앞까지 모두 가린다

### Requirement: 로그 읽기는 사용자마다 초당 5번까지다

API는 한 노드에서 한 사용자가 1초 안에 노드 로그, 출처 목록, VM 로그를 합쳐 5번 넘게 읽으면 429 `rate_limited`와 `Retry-After: 1`로 거절해야 한다(SHALL).

#### Scenario: 여섯째 읽기

- **WHEN** 관리자가 1초 안에 `GET /nodes/node1/logs?source=kernel`을 여섯 번 부른다
- **THEN** 앞의 다섯은 200이고 여섯째는 429 `rate_limited`다

#### Scenario: 다른 사용자와 다른 노드

- **WHEN** 한 사용자가 한도에 닿은 때 다른 사용자가 읽거나, 같은 사용자가 다른 노드의 API로 읽는다
- **THEN** 사용자마다, 요청을 받은 노드마다 따로 세므로 거절되지 않는다

#### Scenario: 실패한 읽기도 센다

- **WHEN** 관리자가 1초 안에 `limit=1001`인 노드 로그 읽기를 다섯 번 불러 400을 받고 `GET /nodes/node1/logs?source=kernel`을 부른다
- **THEN** 여섯째는 429 `rate_limited`다
- **AND** 409 `node_too_old`와 503 `node_unreachable`로 끝난 읽기도 한 번으로 센다
- **AND** 없는 노드(404), 모르는 출처나 인자(400), 범위 밖의 `tail_bytes`(400)는 세기 전에 끝난다

### Requirement: VM 로그는 그 VM의 `vm.console`이 있어야 읽는다

API는 `GET /vms/{key}/logs`에 그 VM의 `vm.console`을 요구해야 한다(SHALL).

#### Scenario: 보기만 할 수 있는 사용자

- **WHEN** 역할이 `viewer`인 사용자가 `GET /vms/web/logs`를 부른다
- **THEN** 403이다

### Requirement: VM 로그는 고른 종류의 끝만 준다

API는 `kind`로 고른 VM 로그의 끝 `tail_bytes`바이트를 주고, 앞을 잘랐으면 첫 줄 조각을 빼고 `truncated: true`로 알려야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** 인자 없이 `GET /vms/web/logs`를 부른다
- **THEN** `kind`는 `qemu`이고 끝 65,536바이트까지 읽는다
- **AND** 고를 수 있는 종류는 `qemu`, `qemu_previous`, `serial`, `serial_previous`다

#### Scenario: 끝 10바이트

- **GIVEN** 직렬 콘솔 기록이 `early line`, `login: root`, `ready` 세 줄이다(줄바꿈까지 29바이트)
- **WHEN** `kind=serial&tail_bytes=10`으로 읽는다
- **THEN** `text`는 `ready`와 줄바꿈이고 `truncated`는 참이며 `size`는 29다

#### Scenario: 한 줄이 끝 범위보다 길다

- **GIVEN** 파일이 `tail_bytes`보다 크고 끝 `tail_bytes`바이트 안에 줄바꿈이 하나도 없다
- **WHEN** 그 로그를 읽는다
- **THEN** `exists`와 `truncated`는 참이고 `text`는 빈 글이다

#### Scenario: UTF-8이 아닌 바이트

- **WHEN** 기록에 UTF-8이 아닌 바이트가 있다
- **THEN** 그 바이트가 `text`에 바꿈 문자(U+FFFD)로 나온다

#### Scenario: 받지 않는 인자

- **WHEN** `kind=journal`, `tail_bytes=0`, `tail_bytes=1048577`, `path=/etc/shadow` 가운데 하나를 준다
- **THEN** 400 `invalid_request`다

### Requirement: 없는 VM 로그는 오류가 아니라 빈 답이다

API는 고른 VM 로그의 파일이 없거나 VM이 아직 어느 노드에도 놓이지 않았으면 200과 `exists: false`, 빈 `text`로 답해야 한다(SHALL).

#### Scenario: 켠 적이 없는 VM

- **WHEN** 노드에 놓였지만 켠 적이 없는 VM의 로그를 읽는다
- **THEN** 200이고 `exists`는 거짓, `text`는 빈 글, `size`는 0이다

#### Scenario: 놓이지 않은 VM

- **GIVEN** VM의 `status.node`와 `spec.node`가 모두 없다
- **WHEN** 로그를 읽는다
- **THEN** 200이고 `exists`는 거짓이며 답에 `node` 칸이 없다

#### Scenario: 없는 VM

- **WHEN** 관리자가 `GET /vms/nope/logs`를 부르는데 그런 이름의 VM이 없다
- **THEN** 404 `not_found`다

### Requirement: VM 로그는 VM이 놓인 노드의 것을 읽는다

API는 VM의 `status.node`(없으면 `spec.node`)에 있는 로그를 읽고, 다른 노드면 5초까지 묻고 묻지 못하면 503 `node_unreachable`로 답해야 한다(SHALL).

#### Scenario: 다른 노드에 있는 VM

- **WHEN** VM이 놓이지 않은 노드에 `GET /vms/web/logs?kind=serial`을 부른다
- **THEN** 답의 `node`는 VM이 놓인 노드의 id이고 `text`는 그 노드에 있는 기록의 끝이다

#### Scenario: 꺼진 노드에 있는 VM

- **WHEN** VM이 놓인 노드가 오프라인이다
- **THEN** 503 `node_unreachable`이다

#### Scenario: 옮긴 VM

- **GIVEN** VM이 `node1`에서 `node2`로 라이브 마이그레이션되었다
- **WHEN** 로그를 읽는다
- **THEN** `node2`에서 새로 시작한 기록이 나오고, `node1`에 남은 앞 기록은 이 API로 나오지 않는다

### Requirement: 켤 때마다 이번 로그를 지난 로그로 돌린다

노드는 VM을 켜거나 마이그레이션을 받을 때마다 앞 실행의 로그를 지난 실행의 로그로 옮기고 새 로그를 권한 0600의 빈 파일로 시작해야 한다(SHALL).

#### Scenario: 두 번 다시 켰다

- **WHEN** 같은 노드에서 VM을 세 번째로 켠다
- **THEN** `qemu`는 셋째 실행의 것이고 `qemu_previous`는 둘째 실행의 것이며 첫 실행의 것은 없다

#### Scenario: 켜지 못했다

- **WHEN** QEMU가 오류를 내고 바로 끝난다
- **THEN** 그 오류 출력이 `qemu`에 남고, 켜기 오류의 까닭도 같은 글이다

#### Scenario: VM이 꺼졌다

- **WHEN** VM을 끈 뒤 로그를 읽는다
- **THEN** 마지막 실행의 기록이 그대로 나온다

### Requirement: 일반 VM의 직렬 콘솔은 `virt` 보드에서만 기록한다

노드는 일반 VM 중 `virt` 보드의 VM을 켤 때 보드에 늘 있는 직렬 포트에 기록만 하는 백엔드를 달고, 다른 보드의 VM에는 직렬 포트를 새로 달지 않아야 한다(SHALL).

#### Scenario: `virt` VM

- **WHEN** `virt` VM을 켠다
- **THEN** QEMU는 노드가 열어 넘긴 파일에 직렬 콘솔의 글을 덧붙여 쓰고, 게스트가 보는 장치는 기록하지 않을 때와 같다

#### Scenario: `q35` VM

- **WHEN** `q35` VM을 켠다
- **THEN** QEMU 명령줄에 직렬 포트 인자가 없고 직렬 콘솔 기록도 없다

#### Scenario: 전용 커널로 부팅하는 컨테이너

- **WHEN** 암호화 디스크와 기밀 설정이 없는 강한 격리 컨테이너를 x86_64 노드에서 시작한다
- **THEN** 보드가 `virt`가 아니어도 `ttyS0`와 직렬 소켓을 사용하고 콘솔 기록을 준비한다

### Requirement: 암호화 디스크가 있거나 기밀인 VM은 직렬 콘솔을 기록하지 않는다

노드는 디스크 가운데 하나라도 암호화된 VM이나 기밀 VM을 켤 때 직렬 콘솔을 기록하지 않고 자기에게 남아 있던 그 VM의 직렬 기록 둘을 지워야 한다(SHALL).

#### Scenario: 암호화한 VM을 다시 켠다

- **GIVEN** 평문일 때 켠 `virt` VM의 `serial`과 `serial_previous`가 노드에 있다
- **WHEN** 그 VM을 암호화한 뒤 같은 노드에서 켠다
- **THEN** 두 기록이 지워지고 새 기록이 생기지 않는다
- **AND** QEMU의 오류 출력은 그대로 남긴다

### Requirement: 응답은 `virt`가 아닌 VM과 암호화·기밀 VM에 직렬 기록이 없음을 알린다

API는 VM이 `virt` 보드가 아니거나 VM 암호화를 켰거나 기밀 VM이면 VM 로그 응답의 `serial_port`를 거짓으로 답해야 한다(SHALL).

#### Scenario: `q35` VM

- **WHEN** `q35` VM에 `GET /vms/pc/logs?kind=serial_previous`를 부른다
- **THEN** 200이고 `serial_port`와 `exists`가 거짓이다

#### Scenario: 기밀 VM

- **WHEN** `spec.confidential`이 있는 `virt` VM의 로그를 읽는다
- **THEN** `serial_port`는 거짓이다

### Requirement: 직렬 콘솔 기록은 4 MiB를 넘으면 끝 2 MiB만 남긴다

노드는 30초마다 모든 VM의 이번 직렬 콘솔 기록을 보고 4 MiB를 넘은 것을 끝 2 MiB로 줄여야 한다(SHALL).

#### Scenario: 한도를 넘었다

- **WHEN** 이번 직렬 콘솔 기록이 4 MiB보다 1바이트 크다
- **THEN** 다음 확인 뒤 크기는 2 MiB이고, QEMU가 그 뒤에 쓰는 글은 새 끝에 이어진다

#### Scenario: 한도까지 찼다

- **WHEN** 기록이 꼭 4 MiB다
- **THEN** 줄이지 않는다

#### Scenario: QEMU의 오류 출력

- **WHEN** `qemu`의 파일이 4 MiB를 넘는다
- **THEN** 줄이지 않는다(켤 때마다 새로 시작한다)

### Requirement: 웹은 로그를 읽을 권한이 있을 때만 로그 탭을 보인다

웹 화면은 노드 상세의 로그 탭을 루트의 `cluster.admin`이 있는 사용자에게만, VM 상세의 로그 탭을 그 VM의 `vm.console`이 있는 사용자에게만 보여야 한다(SHALL).

#### Scenario: viewer가 노드 상세를 연다

- **WHEN** 역할이 `viewer`인 사용자가 노드 상세를 연다
- **THEN** 로그 탭이 없다

#### Scenario: viewer가 VM 상세를 연다

- **WHEN** 역할이 `viewer`인 사용자가 VM 상세를 연다
- **THEN** 로그 탭이 없다

### Requirement: 웹의 노드 로그는 주의 이상 1시간으로 열고 실시간으로 잇는다

웹 화면은 노드 로그 탭을 `orbivisord` 출처의 `warning` 이상, 지난 1시간으로 열고, 실시간을 켜면 2초마다 가장 새로 본 줄 뒤만 물어야 한다(SHALL).

#### Scenario: 탭을 연다

- **WHEN** 관리자가 노드 상세의 로그 탭을 연다
- **THEN** 화면은 `source=orbivisord&level=warning`과 1시간 앞의 `since`로 묻는다
- **AND** 그 노드에 유닛이 없는 출처는 흐리게 보이지만 고를 수 있다

#### Scenario: 아직 본 줄이 없다

- **GIVEN** 조건에 맞는 줄이 하나도 없다
- **WHEN** 실시간을 켠다
- **THEN** 2초마다 묻지 않고 30초마다 처음 읽기를 다시 한다

#### Scenario: 시각이 든 링크로 온다

- **WHEN** `?tab=logs&source=kernel&until=<시각>`으로 연다
- **THEN** 커널 출처를 그 시각의 1시간 앞부터 1분 뒤까지 읽고, 그 시각 무렵의 로그라고 알린다
- **AND** 지금 로그 보기를 누르거나 실시간을 켜면 `until` 없이 다시 읽는다

#### Scenario: 읽다가 실패했다

- **WHEN** 본 줄이 있어 2초마다 묻다가 오류를 받는다
- **THEN** 오류를 보이고 실시간을 끈다

#### Scenario: 화면이 숨었거나 답이 늦다

- **WHEN** 실시간을 켠 채 브라우저 문서가 숨었거나 앞 물음의 답이 아직 오지 않았다
- **THEN** 그 차례에는 묻지 않고, 풀린 뒤의 다음 차례부터 다시 묻는다

### Requirement: 웹의 노드 로그는 조건을 고르고 앞 줄을 이어 본다

웹 화면은 노드 로그의 수준과 지난 시간을 정해 둔 넷 가운데 고르고 글로 찾게 하며, 답의 `more`가 참일 때만 더 앞 보기를 보여 누르면 앞 줄을 목록 아래에 이어야
한다(SHALL).

#### Scenario: 수준과 시간을 바꾼다

- **WHEN** 수준에서 오류를, 시간에서 6시간을 고른다
- **THEN** `level=error`와 6시간 앞의 `since`로 다시 묻는다
- **AND** 고를 수 있는 수준은 오류·주의 이상·정보 이상·전부이고 시간은 15분·1시간·6시간·24시간이다

#### Scenario: 글로 찾는다

- **WHEN** 찾기 칸에 `disk full`을 쓰고 Enter를 누른다
- **THEN** 그때 `search=disk full`로 묻는다
- **AND** 칸을 비우면 Enter 없이도 바로 `search` 없이 다시 묻는다

#### Scenario: 더 앞 줄을 잇는다

- **GIVEN** 처음 읽기의 답에서 `cursor`는 `c1`이고 `more`는 참이다
- **WHEN** 더 앞 보기를 누른다
- **THEN** `before_cursor=c1`과 처음 읽기의 `since`로 묻고, 받은 줄을 목록의 맨 아래에 잇는다
- **AND** 그 답의 `more`가 거짓이면 단추가 없어진다

#### Scenario: 줄을 펼친다

- **WHEN** PID가 7인 줄을 누른다
- **THEN** 글 전체와 복사 단추, `PID 7`이 나온다
- **AND** `truncated`가 참인 줄이면 8 KiB에서 잘렸다고 알린다

#### Scenario: 다른 창에 갔다가 돌아온다

- **WHEN** 실시간을 끈 채 브라우저의 다른 창에 갔다가 돌아온다
- **THEN** 저절로 다시 묻지 않고, 새로 읽기를 눌러야 다시 묻는다

### Requirement: 웹의 VM 로그는 도는 VM의 이번 실행만 실시간으로 잇는다

웹 화면은 VM 로그의 실시간을 도는 VM에만 권하고, 이번 실행의 로그(`qemu`, `serial`)를 볼 때만 2초마다 다시 읽으며, 보일 글이 없으면 까닭을 알려야 한다(SHALL).

#### Scenario: 도는 VM

- **WHEN** 도는 VM의 로그 탭에서 실시간을 켠다
- **THEN** 2초마다 다시 읽고 맨 아래를 보인다
- **AND** 지난 실행을 고르면 되풀이하지 않는다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM의 로그 탭을 연다
- **THEN** 실시간 칸이 없고 `qemu`의 마지막 기록이 나온다

#### Scenario: 기록하지 않는 VM

- **WHEN** `serial_port`가 거짓인 VM에서 직렬 콘솔을 고른다
- **THEN** 직렬 포트가 없거나 암호화·기밀 VM이라 기록하지 않는다고 알린다

#### Scenario: 기록이 없거나 비었거나 잘렸다

- **WHEN** 직렬 콘솔을 기록하는 VM의 답에서 `exists`가 거짓이거나, `exists`는 참인데 `text`가 비었거나, `truncated`가 참이다
- **THEN** 차례로 "아직 기록이 없습니다.", "기록이 비어 있습니다.", 끝 부분만 보인다는 글이 나온다

### Requirement: 웹은 제어 글자를 걷어 보이고 받은 글 그대로 내려받는다

웹 화면은 VM 로그에서 터미널 제어 글자를 걷어 보이고, 내려받는 `.txt`에는 서버에서 받은 글을 그대로 담아야 한다(SHALL).

#### Scenario: GRUB 화면이 든 직렬 기록

- **GIVEN** 받은 글에 화면 지우기와 색 바꾸기의 이스케이프 글자가 있다
- **WHEN** 직렬 콘솔을 보고 내려받기를 누른다
- **THEN** 화면에는 이스케이프 글자가 없고 파일에는 그대로 있다
- **AND** 파일 이름은 `web-serial.txt`처럼 VM 이름과 종류이며, 받은 글이 비었으면 단추를 누를 수 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드 로그는 루트의 `cluster.admin`이 있어야 읽는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/node_logs.rs::get_node_logs` `crates/orbivisor-api/src/node_logs.rs::get_node_log_sources` | `crates/orbivisor-api/tests/node_logs.rs::viewers_and_operators_cannot_read_node_logs` | 시험 |
| 데몬은 표준 출력이 저널에 연결된 때만 로그 등급을 붙인다 | `crates/orbivisord/src/main.rs::main` `crates/orbivisord/src/log_format.rs::stdout_is_journal` `crates/orbivisord/src/log_format.rs::priority` `crates/orbivisord/src/log_format.rs::format_event` | `crates/orbivisord/src/log_format.rs::journal_lines_start_with_their_priority` `crates/orbivisord/src/log_format.rs::other_outputs_have_no_priority` | 시험 |
| 노드 로그는 정해 둔 출처만 읽는다 | `crates/orbivisor-types/src/logs.rs::NodeLogSource` `crates/orbivisor-driver/src/journal.rs::journal_args` `crates/orbivisor-driver/src/journal.rs::loaded_units` | `crates/orbivisor-driver/src/journal.rs::arguments_follow_source_level_time_and_cursor` `crates/orbivisor-driver/src/journal.rs::ceph_units_are_found_on_the_node` `crates/orbivisor-api/tests/node_logs.rs::bad_requests_are_refused_before_journalctl` | 시험 (실기 미확인) |
| 출처 목록은 그 노드에 유닛이 있는지 알린다 | `crates/orbivisor-api/src/node_logs.rs::get_node_log_sources` `crates/orbivisor-driver/src/journal.rs::sources` `crates/orbivisor-driver/src/journal.rs::parse_units` | `crates/orbivisor-driver/src/journal.rs::sources_say_which_units_the_node_has` `crates/orbivisor-api/tests/node_logs.rs::admins_read_masked_node_logs` | 시험 |
| 잘못된 조건은 로그를 읽기 전에 거절한다 | `crates/orbivisor-types/src/logs.rs::validate` `crates/orbivisor-types/src/logs.rs::valid_cursor` `crates/orbivisor-api/src/audit.rs::parse_time` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/node_logs.rs::bad_requests_are_refused_before_journalctl` `crates/orbivisor-types/src/logs.rs::queries_are_checked` | 시험 |
| 커서 없는 읽기는 끝 시각부터 앞으로 새 것부터 준다 | `crates/orbivisor-api/src/node_logs.rs::get_node_logs` `crates/orbivisor-driver/src/journal.rs::journal_args` `crates/orbivisor-types/src/logs.rs::LogLevel` | `crates/orbivisor-driver/src/journal.rs::arguments_follow_source_level_time_and_cursor` `crates/orbivisor-types/src/logs.rs::levels_map_to_journald_priorities` | 시험 (실기 미확인) |
| 커서로 앞 줄과 뒤 줄을 이어 읽는다 | `crates/orbivisor-driver/src/journal.rs::journal_args` `crates/orbivisor-driver/src/journal.rs::select` | `crates/orbivisor-driver/src/journal.rs::arguments_follow_source_level_time_and_cursor` `crates/orbivisor-driver/src/journal.rs::reading_masks_before_searching_and_pages` | 시험 (실기 미확인) |
| 찾기는 가린 글에서 글자 그대로 찾는다 | `crates/orbivisor-driver/src/journal.rs::select` `crates/orbivisor-driver/src/journal.rs::scan_count` `crates/orbivisor-driver/src/journal.rs::SCAN_WITH_SEARCH` | `crates/orbivisor-driver/src/journal.rs::reading_masks_before_searching_and_pages` | 시험 (실기 미확인) |
| 노드 로그 한 줄은 글을 8 KiB까지 담는다 | `crates/orbivisor-driver/src/journal.rs::parse_entry` `crates/orbivisor-types/src/logs.rs::NodeLogLine` | `crates/orbivisor-driver/src/journal.rs::entries_are_read_masked_and_cut` `crates/orbivisor-api/tests/node_logs.rs::admins_read_masked_node_logs` | 시험 (실기 미확인) |
| 다른 노드의 로그는 그 노드가 읽어 답한다 | `crates/orbivisor-api/src/node_logs.rs::read` `crates/orbivisor-api/src/node_logs.rs::peer_of` `crates/orbivisor-api/src/node_logs.rs::PEER_TIMEOUT` `crates/orbivisor-peer/src/logs.rs::from_status` `crates/orbivisor-peer/src/server.rs::authorize` | `crates/orbivisor-peer/tests/grpc.rs::node_logs_are_read_from_another_node` `crates/orbivisor-api/tests/node_logs.rs::old_offline_and_journal_less_nodes` | 시험 (실기 미확인) |
| 기능을 알리지 않은 노드의 로그는 묻지 않는다 | `crates/orbivisor-api/src/node_logs.rs::knows_logs` `crates/orbivisor-api/src/vm_logs.rs::read` `crates/orbivisor-types/src/node.rs::NODE_LOGS` `crates/orbivisor-types/src/node.rs::VM_SERIAL_LOG` | `crates/orbivisor-api/tests/node_logs.rs::old_offline_and_journal_less_nodes` `crates/orbivisor-api/tests/vm_logs.rs::a_vm_on_an_old_or_offline_node_cannot_be_read` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| journald를 읽지 못한 까닭을 코드로 가른다 | `crates/orbivisor-api/src/node_logs.rs::logs_error` `crates/orbivisor-driver/src/journal.rs::run` `crates/orbivisor-driver/src/journal.rs::TIMEOUT` | `crates/orbivisor-api/tests/node_logs.rs::old_offline_and_journal_less_nodes` `crates/orbivisor-driver/src/journal.rs::missing_journal_and_bad_queries` | 시험 |
| 비밀 같은 값은 가려서 보낸다 | `crates/orbivisor-types/src/log_mask.rs::mask_secrets` `crates/orbivisor-driver/src/journal.rs::parse_entry` `crates/orbivisor-api/src/vm_logs.rs::mask_text` | `crates/orbivisor-types/src/log_mask.rs::key_values_are_masked` `crates/orbivisor-types/src/log_mask.rs::cephx_keys_are_masked` `crates/orbivisor-types/src/log_mask.rs::private_keys_are_masked` `crates/orbivisor-api/tests/vm_logs.rs::reads_the_tail_of_a_local_log_and_masks_secrets` | 시험 |
| VM 로그는 여러 줄에 걸친 개인 키의 몸통도 가린다 | `crates/orbivisor-api/src/vm_logs.rs::mask_text` | `crates/orbivisor-api/src/vm_logs.rs::masks_private_key_blocks_but_keeps_other_lines` | 시험 |
| 로그 읽기는 사용자마다 초당 5번까지다 | `crates/orbivisor-api/src/log_reads.rs::check` `crates/orbivisor-api/src/node_logs.rs::get_node_logs` `crates/orbivisor-api/src/vm_logs.rs::get_vm_logs` | `crates/orbivisor-api/tests/node_logs.rs::log_reads_are_rate_limited_per_user` `crates/orbivisor-api/src/log_reads.rs::five_reads_a_second_per_user` | 시험 |
| VM 로그는 그 VM의 `vm.console`이 있어야 읽는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/vm_logs.rs::get_vm_logs` | `crates/orbivisor-api/tests/vm_logs.rs::needs_vm_console_and_is_audited_without_the_text` | 시험 |
| VM 로그는 고른 종류의 끝만 준다 | `crates/orbivisor-api/src/vm_logs.rs::get_vm_logs` `crates/orbivisor-types/src/vm_log.rs::VmLogKind` `crates/orbivisor-driver/src/qemu/vm_log.rs::read_tail` | `crates/orbivisor-api/tests/vm_logs.rs::reads_the_tail_of_a_local_log_and_masks_secrets` `crates/orbivisor-api/tests/vm_logs.rs::rejects_bad_parameters` `crates/orbivisor-driver/src/qemu/vm_log.rs::read_tail_drops_the_partial_first_line` | 시험 |
| 없는 VM 로그는 오류가 아니라 빈 답이다 | `crates/orbivisor-api/src/vm_logs.rs::get_vm_logs` `crates/orbivisor-driver/src/qemu/vm_log.rs::read_tail` | `crates/orbivisor-api/tests/vm_logs.rs::reads_the_tail_of_a_local_log_and_masks_secrets` `crates/orbivisor-driver/src/qemu/vm_log.rs::read_tail_drops_the_partial_first_line` | 시험 |
| VM 로그는 VM이 놓인 노드의 것을 읽는다 | `crates/orbivisor-api/src/vm_logs.rs::read` `crates/orbivisor-api/src/vm_logs.rs::PEER_READ_TIMEOUT` `crates/orbivisor-peer/src/client.rs::read_vm_log` | `crates/orbivisor-peer/tests/grpc.rs::vm_logs_are_read_from_a_member` `crates/orbivisor-api/tests/vm_logs.rs::a_vm_on_an_old_or_offline_node_cannot_be_read` | 시험 |
| 켤 때마다 이번 로그를 지난 로그로 돌린다 | `crates/orbivisor-driver/src/qemu.rs::spawn_detached` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-driver/src/qemu/vm_log.rs::rotate` `crates/orbivisor-driver/src/qemu/vm_log.rs::create` | — | 코드 |
| 일반 VM의 직렬 콘솔은 `virt` 보드에서만 기록한다 | `crates/orbivisor-qemu/src/cmdline.rs::build_vm_cmdline` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-driver/src/disk_fds.rs::keep_serial_log` `crates/orbivisor-qemu/src/cmdline.rs::build` | `crates/orbivisor-qemu/src/cmdline.rs::serial_log_backs_the_virt_uart_only` | 시험 |
| 암호화 디스크가 있거나 기밀인 VM은 직렬 콘솔을 기록하지 않는다 | `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-types/src/runtime.rs::DiskSecrets` | — | 코드 |
| 응답은 `virt`가 아닌 VM과 암호화·기밀 VM에 직렬 기록이 없음을 알린다 | `crates/orbivisor-api/src/vm_logs.rs::get_vm_logs` | `crates/orbivisor-api/tests/vm_logs.rs::a_q35_vm_has_no_serial_port` `crates/orbivisor-api/tests/vm_logs.rs::a_confidential_vm_does_not_record_its_serial_console` | 시험 |
| 직렬 콘솔 기록은 4 MiB를 넘으면 끝 2 MiB만 남긴다 | `crates/orbivisor-driver/src/qemu/vm_log.rs::trim_all` `crates/orbivisor-driver/src/qemu/vm_log.rs::trim` `crates/orbivisor-driver/src/qemu/vm_log.rs::TRIM_EVERY` | `crates/orbivisor-driver/src/qemu/vm_log.rs::trim_all_walks_vm_dirs` `crates/orbivisor-driver/src/qemu/vm_log.rs::trim_keeps_the_tail_only_above_the_limit` | 시험 |
| 웹은 로그를 읽을 권한이 있을 때만 로그 탭을 보인다 | `web/src/nodes/NodeDetailPage.tsx::NodeTabs` `web/src/vms/VmDetailPage.tsx::VmDetailPage` | `web/src/nodeLogs/NodeLogsTab.test.tsx` `web/src/vms/VmLogs.test.tsx` | 시험 |
| 웹의 노드 로그는 주의 이상 1시간으로 열고 실시간으로 잇는다 | `web/src/nodeLogs/NodeLogsTab.tsx::NodeLogsTab` `web/src/nodeLogs/NodeLogsTab.tsx::FOLLOW_MS` `web/src/nodeLogs/NodeLogsTab.tsx::EMPTY_FOLLOW_MS` | `web/src/nodeLogs/NodeLogsTab.test.tsx` | 시험 |
| 웹의 노드 로그는 조건을 고르고 앞 줄을 이어 본다 | `web/src/nodeLogs/NodeLogsTab.tsx::NodeLogsTab` `web/src/nodeLogs/NodeLogsTab.tsx::LogLine` | `web/src/nodeLogs/NodeLogsTab.test.tsx` | 시험 |
| 웹의 VM 로그는 도는 VM의 이번 실행만 실시간으로 잇는다 | `web/src/vms/VmLogs.tsx::VmLogs` `web/src/vms/VmLogs.tsx::FOLLOW_MS` | `web/src/vms/VmLogs.test.tsx` | 시험 |
| 웹은 제어 글자를 걷어 보이고 받은 글 그대로 내려받는다 | `web/src/vms/VmLogs.tsx::visibleText` `web/src/vms/VmLogs.tsx::VmLogs` | `web/src/vms/VmLogs.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-19-plan138-logs-diagnosis-design.md`가 노드 로그와 VM 로그의 틀, 권한, 가리기, 속도 제한을 정했다. 계획 138-1이 노드 로그와 기능
  `node-logs`를, 138-2가 VM 로그와 기능 `vm-serial-log`를 만들었다. 138 뒤의 고침이 원인 찾기의 시각 링크, 줄이 없을 때의 30초 간격, 찾기가 4 KiB를 넘는 칸을 싣지 않는 것을 더했다.
- **실기 확인**: `docs/superpowers/plans/2026-12-19-plan138-1-node-logs.md`의 "결과"는 실제 journald를 실험실(138-5)에서 본다고 미뤘고, 설계의 시험 절은 실제 journald로 두 노드에서 다른 노드의
  로그를 읽는 것을 실험실 항목으로 적었다. 그 뒤의 계획, 남은 작업 문서, 안내서와 커밋 글에서 보았다는 기록을 찾지 못했다. 그래서 `journalctl`에 넘기는 인자와 그 출력, 다른 노드 읽기에 기대는
  요구사항 여섯에 `(실기 미확인)`을 붙였다. 출처 목록은 journald가 아니라 `systemctl`을 읽고 문서가 이것을 따로 미루지 않아 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/logs.md` 노드 로그의 표 — 커널 출처는 `journalctl -k`다 — `_TRANSPORT=kernel`로 고르므로 이번 부팅만이 아니라 지난 부팅의 줄도 읽는다
    (`crates/orbivisor-driver/src/journal.rs::journal_args`).
  - 같은 문서 API의 오류 코드 — `node_too_old`, `logs_unavailable`, `node_unreachable`, `rate_limited` 넷만 적는다 — `journalctl`이나 `systemctl`이 실패하면 502 `logs_failed`다. 두 끝점의 OpenAPI
    응답에도 502가 없다(`crates/orbivisor-api/src/node_logs.rs::logs_error`).
  - 같은 문서 VM 로그 — `q35` VM에는 "이 VM에는 직렬 포트가 없어 콘솔 기록이 없습니다."가 보인다 — 화면의 글은 직렬 포트가 없거나 암호화·기밀 VM이라 기록하지 않는다는 것이다
    (`web/src/vms/VmLogs.tsx::VmLogs`).
  - 같은 문서 노드 로그의 찾기 — 글자 포함으로 찾는다고만 적는다 — 찾기는 한 번에 5000줄까지만 훑고, 4 KiB를 넘는 글을 싣지 않도록 `--all`을 뺀다. 그런 줄이 찾기에서 빠진다는 것은 코드의
    주석이 적은 `journalctl`의 동작이고 돌려 보지 않았다.
  - 같은 문서 API의 노드 로그 — 실시간은 `after_cursor=<답의 cursor>`다 — 커서 없는 첫 답의 `cursor`는 가장 오래된 줄이라 그대로 넘기면 받은 줄이 다시 온다. 첫 줄의 커서를 써야 하고 웹도 그렇게
    한다. API 설명의 `NodeLogs.cursor`도 안내서와 같은 말이다(`crates/orbivisor-driver/src/journal.rs::select`).
  - 같은 문서 노드 로그의 실시간 — 새 줄이 없으면 30초마다 다시 읽는다 — 30초는 본 줄이 하나도 없을 때뿐이다. 본 줄이 있으면 새 줄이 없어도 2초마다 묻는다
    (`web/src/nodeLogs/NodeLogsTab.tsx::EMPTY_FOLLOW_MS`).
  - 같은 문서 노드 로그의 표 — 출처의 이름은 스토리지다 — 화면의 이름은 저장소다(`web/src/nodeLogs/i18n/ko.json`). 사소하다.
  - 설계의 `-u systemd`, `logappend=off`, 시간을 직접 고르는 칸은 계획이 `init.scope`, 덧붙여 쓰기, 네 구간으로 바꿨다. 계획 138-2의 보안 절은 암호화 디스크 VM의 직렬 기록도 쓴다고 하지만 코드와
    안내서는 쓰지 않는다. 계획 138-1의 결과는 줄이 없으면 2초마다 다시 읽는다고 하지만 지금은 30초다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 데몬의 저널 출력 시험은 저널 여부를 직접 정해 오류부터 디버그까지 출력한다. 장치·inode 대조와 조회 실패, `TRACE` 등급은 코드로 확인했다.
  - 노드 로그는 정해 둔 출처만 읽는다: "유닛이 정해진 출처"의 `system`, "네트워크와 스토리지".
  - 잘못된 조건은 로그를 읽기 전에 거절한다: 512자를 넘는 커서. 시험은 상태 400만 보고 코드 `invalid_request`는 보지 않는다("목록에 없는 출처", "받지 않는 인자"도 같다).
  - 커서로 앞 줄과 뒤 줄을 이어 읽는다: "더 있을 수 있다"의 훑은 줄이 상한에 닿은 때, "처음으로 따라 보기를 시작한다"의 답의 `cursor`를 준 때.
  - 다른 노드의 로그는 그 노드가 읽어 답한다: 20초. 노드 사이 읽기는 노드 사이 시험이, 503은 API 시험이 따로 본다. "멤버가 아닌 노드가 묻는다"는 VM 로그만
    `crates/orbivisor-peer/tests/grpc.rs::vm_logs_are_read_from_a_member`가 본다.
  - 기능을 알리지 않은 노드의 로그는 묻지 않는다: 꺼진 옛 노드. `rolling_upgrade_from_the_previous_build`의 단언은 앞 판이 기능을 모를 때만 돈다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 노드 로그와 VM 로그의 409는 API 시험이 따로 본다.
  - journald를 읽지 못한 까닭을 코드로 가른다: "명령이 실패했다"의 502와 15초(드라이버 시험은 오류의 갈래와 글만 본다).
  - 로그 읽기는 사용자마다 초당 5번까지다: `Retry-After`, 세 읽기를 합쳐 세는 것, 다른 노드, "실패한 읽기도 센다".
  - VM 로그는 고른 종류의 끝만 준다: "한 줄이 끝 범위보다 길다".
  - 없는 VM 로그는 오류가 아니라 빈 답이다: "놓이지 않은 VM", "없는 VM".
  - VM 로그는 VM이 놓인 노드의 것을 읽는다: 5초, "옮긴 VM".
  - 일반 VM의 직렬 콘솔은 `virt` 보드에서만 기록한다: 시험은 QEMU의 명령줄만 본다.
  - 응답은 `virt`가 아닌 VM과 암호화·기밀 VM에 직렬 기록이 없음을 알린다: VM 암호화를 켠 VM.
  - 직렬 콘솔 기록은 4 MiB를 넘으면 끝 2 MiB만 남긴다: 30초 간격.
  - 웹의 노드 로그는 주의 이상 1시간으로 열고 실시간으로 잇는다: 30초 뒤의 다시 읽기(시험은 2초마다 묻지 않는 것만 본다), 실시간을 켜면 지금 로그로 돌아가는 것, "읽다가 실패했다", "화면이 숨었거나 답이 늦다".
  - 웹의 노드 로그는 조건을 고르고 앞 줄을 이어 본다: 시간 바꾸기, 칸을 비운 때, 더 앞 보기의 `since`, 잘렸다는 표시, "다른 창에 갔다가 돌아온다".
  - 웹의 VM 로그는 도는 VM의 이번 실행만 실시간으로 잇는다: 지난 실행을 고른 때, 기록이 비었거나 잘린 때, 따라갈 때 맨 아래를 보이는 것.
  - 웹은 제어 글자를 걷어 보이고 받은 글 그대로 내려받는다: 파일 이름(시험은 내려받은 글과 빈 기록에서 단추가 잠기는 것만 본다).
- **근거를 `코드`로 둔 것**: "켤 때마다 이번 로그를 지난 로그로 돌린다"는 돌리는 함수와 0600만 시험이 본다(`crates/orbivisor-driver/src/qemu/vm_log.rs::rotate_keeps_one_previous_run`,
  `crates/orbivisor-driver/src/qemu/vm_log.rs::create_makes_an_empty_private_append_file`). 켜기와 받기가 그 함수를 부르는 것은 시험이 없다. 켜지 못한 까닭은
  `crates/orbivisor-driver/src/qemu.rs::start_failure_reports_qemu_stderr_and_cleans_run_dir`이 보지만 파일에 남는 것은 보지 않는다.
- **다루지 않는 것**:
  - 로그 읽기의 감사(`node.logs.read`, `vm.logs.read`, 5분에 한 줄, 실패한 읽기) — `audit-recording`
  - 로그를 모아 보는 원인 찾기와 그 권한, 같은 초당 5번 한도에 드는 원인 찾기를 어떻게 세는지 — `diagnose`, AI 도우미의 도구 `read_logs` — `ai-tools`, 그 도구 묶음 `logs`를 켜는 설정 — `ai-settings`
  - 원격 클러스터의 로그를 중계로 읽는 길 — `remote-proxy`(대장 `Q-584`), 원격으로 들어간 화면의 탭 — `fleet-remote-screens`(대장 `D-511`)
  - 콘솔 화면과 `vm.console`의 뜻 — `vm-console`, 역할과 grant의 셈 — `effective-permissions`
  - 기능 표시와 섞인 판의 공통 규칙 — `version-compat`, 노드 상세의 다른 탭 — `nodes`
  - 지운 VM의 로그를 상태 디렉터리째 지우는 것 — `vm-firmware`(대장 `D-226`), 넘긴 파일의 SELinux 라벨 — `qemu-isolation`
  - 디스크 암호화 — `disk-encryption`, 기밀 VM — `confidential-vm`, 파일 복원 도우미 VM의 콘솔 기록 — `file-restore`
  - CLI에는 로그를 읽는 명령이 없다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 암호화 볼륨을 붙인 평문 `virt` VM의 `serial_port`가 참인 것은 대장 `Q-167`에 있다.
  - 결함 의심: VM 로그가 개인 키 표시가 있는 줄을 그대로 내보낸다. 지금 동작 — PEM 개인 키의 시작 표시나 끝 표시가 든 줄은 가리지 않는다. 키의 본문이 표시와 같은 줄에 있으면(키 전체가 한 줄에
    들었거나, 시작 표시 뒤나 끝 표시 앞에 본문이 붙은 때) 본문이 나가고, 그 줄의 `password=` 같은 값도 나간다. 키 전체가 한 줄에 들면 둘레의 멀쩡한 줄도 가려진다: 글의 첫 표시이면 그 앞의 모든 줄이,
    앞에 다른 키가 있었으면 그 뒤의 줄이 다음 끝 표시까지(없으면 글의 끝까지) `••••`가 된다. 원인 찾기의 QEMU 로그 점검도 같은 함수를 쓴다. 의심하는 까닭 — 노드 로그는 같은 글을 가리고, 설계와
    안내서는 VM 로그도 줄마다 개인 키를 가린다고 한다. 앵커 — `crates/orbivisor-api/src/vm_logs.rs::mask_text`, `crates/orbivisor-types/src/log_mask.rs::mask_secrets`.
  - 결함 의심: 네트워크 출처에 Orbivisor가 띄우는 OVN 중앙 유닛이 없다. 지금 동작 — 출처는 `ovn-northd.service`를 읽지만 노드가 만드는 유닛은 `orbivisor-ovn-northd.service`와 `orbivisor-ovn-`으로
    시작하는 NB·SB 유닛이라 그 줄이 나오지 않는다. 중앙을 세울 때 배포판의 `ovn-northd.service`는 끄고 가리므로 그 이름의 새 줄도 없다. NB·SB 서버는 journald에 오류만 보내고 나머지는
    `/var/log/orbivisor/`의 파일에 쓰므로, 빠지는 것은 오류 줄과 유닛의 시작·끝이다. 의심하는 까닭 — 안내서는 이 출처를 OVN·OVS 유닛이라 하고, `docs/guide/network.md`는 그 로그를
    `journalctl -u orbivisor-ovn-nb`로 보라고 한다. 설계 §1의 표도 같은 네 유닛을 적었지만 중앙 유닛을 뺀 까닭은 없다. 앵커 — `crates/orbivisor-types/src/logs.rs::units`,
    `crates/orbivisor-driver/src/ovn/units.rs::NORTHD_UNIT`, `crates/orbivisor-driver/src/ovn/host.rs::disable_distro_units`.
  - 결함 의심: 암호화하거나 기밀로 바꾼 VM의 옛 직렬 기록이 다른 노드에 남는다. 지금 동작 — 켜는 노드만 자기 기록을 지운다. 전에 평문으로 돌던 다른 노드의 기록은 VM을 지울 때까지 남는다(주기 정리는 VM이
    있으면 TPM 상태만 본다). 의심하는 까닭 — 켤 때의 주석은 콘솔 글이 노드 디스크에 평문으로 남지 않게 전에 남은 기록도 지운다고 한다. 앵커 — `crates/orbivisor-driver/src/qemu.rs::launch`,
    `crates/orbivisor-api/src/tasks/firmware.rs::sweep_state_dirs`.
  - `Q-1549`의 우선순위 누락은 저널 출력에 등급을 붙여 고쳤다. `docs/guide/logs.md`가 설명한 0.1.53까지의 기존 기록은 바꾸지 않는다. 이미 정보로 남은 줄은 `level=warning`이나 `level=error`에서 빠진다. 실제 journald가 등급을 받는 과정은 확인하지 않았다.
  - 결함 의심(확신 낮음, 실제 노드에서 확인해야 한다): 시스템 출처의 시계 맞춤 줄이 배포판에 따라 빠질 수 있다. 지금 동작 — 유닛 이름은 `chronyd.service` 하나로 고정이다. 배포판의 실제 유닛 이름이 다르고
    이것이 별칭이면 그 줄이 나오지 않는다. 배포판의 유닛 이름은 저장소에서 확인할 수 없다. 의심하는 까닭 — `docs/guide/getting-started.md`는 별칭으로 `journalctl -u`를 부르면 빈 결과라고 적었다. 앵커 —
    `crates/orbivisor-types/src/logs.rs::units`.
  - 의문: 앞선 읽기 없이 `after_cursor`를 준 노드 로그 읽기는 감사에 남지 않는다. 따라 보기인지를 이 인자가 있는지로만 정한다. 계획 138-1의 단계 4와 구현 커밋 `fd08c682`가 이렇게 하기로 적었으므로
    의도다. 다만 설계와 안내서의 "처음 한 번은 적는다"는 이 경우에 맞지 않고, VM 로그는 처음 읽기를 기억해 적는다. 감사의 규칙은 `audit-recording`의 몫이다. 앵커 —
    `crates/orbivisor-api/src/node_logs.rs::get_node_logs`, `crates/orbivisor-api/src/vm_logs.rs::first_read`.
  - 의문: 웹의 노드 로그에서 본 줄이 없을 때의 실시간은 오류를 받아도 꺼지지 않을 수 있다. 30초마다 처음 읽기를 다시 하는 갈래는 오류를 던지라는 선택 없이 다시 묻는다. 화면 라이브러리의 기본이 오류를
    던지지 않는 것이면 오류 글만 보이고 실시간은 켜진 채다. 라이브러리의 본문은 저장소에 없어 확인하지 못했다. 앵커 — `web/src/nodeLogs/NodeLogsTab.tsx::NodeLogsTab`.
  - 의문: 이미지가 잠겼거나 QEMU가 제때 뜨지 않은 것 같은 일시 오류로 켜기를 되풀이하면 되풀이마다 로그를 돌리므로, 두 번 실패한 뒤에는 지난 실행의 로그가 남지 않는다. 설계는 지난 실행의 까닭을 남기려고 돌리기를 만들었다. 앵커 —
    `crates/orbivisor-driver/src/qemu.rs::spawn_detached`, `crates/orbivisor-reconciler/src/worker.rs::start`.
  - 의문: 여러 줄로 나뉘어 적힌 개인 키는 노드 로그에서 몸통이 가려지지 않는다(저널 항목마다 따로 가린다. 대장 `Q-1554`). VM 로그도 읽은 범위에 시작 표시와 끝 표시가 모두 없으면
    몸통을 가리지 않는다. 따옴표 앞에 역슬래시가 붙은 JSON의 값도 두 로그 모두 가리지 않는다. 설계의 가리기 목록은 이 꼴을 말하지 않는다. 앵커 —
    `crates/orbivisor-types/src/log_mask.rs::value_after`, `crates/orbivisor-driver/src/journal.rs::parse_entry`, `crates/orbivisor-api/src/vm_logs.rs::mask_text`.
  - 의문: 직렬 기록을 할지는 켤 때만 정하므로, 평문으로 켠 `virt` VM에 실행 중 암호화 볼륨을 붙이면 다음에 켤 때까지 계속 기록한다. 가까운 줄은 대장 `Q-165`다. 앵커 —
    `crates/orbivisor-driver/src/qemu.rs::launch`, `crates/orbivisor-driver/src/qemu.rs::add_disk`.
  - 의문: VM이 있는 노드가 로그 파일을 읽다 실패하면, 그 노드에 닿았는데도 다른 노드의 API는 503 `node_unreachable`로 답한다. 같은 노드에서 읽으면 500이다. 앵커 —
    `crates/orbivisor-api/src/vm_logs.rs::read`.
- **확인하지 못한 것**:
  - 의문: 더 앞 보기에서 `journalctl`이 `-S`와 `--after-cursor`를 함께 받는지. 웹은 늘 `since`를 함께 보내므로 둘을 함께 받지 않는 `journalctl`이면 더 앞 보기는 502 `logs_failed`가 된다. 계획 138-1도 이
    조합을 적었지만 저장소의 시험은 가짜 실행기로만 보고, 실제로 읽었다는 기록이 없다. 앵커 — `crates/orbivisor-driver/src/journal.rs::journal_args`,
    `web/src/nodeLogs/NodeLogsTab.tsx::NodeLogsTab`.
