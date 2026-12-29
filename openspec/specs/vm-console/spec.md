# vm-console

> 기준 main `79184548` (2026-12-27) · 도메인 compute · 계보 계획 1, 5, 6, 8, 13, 34, 62, 85, 94, 100, 127, 175, 176 · 안내서 `docs/guide/access.md#웹-ui`

## Purpose

VM 콘솔은 도는 VM의 화면(VNC)을 브라우저나 VNC 뷰어로 보고 키보드·마우스를 넣는 길이다. 네트워크가 끊긴 게스트나 부팅 중인 게스트를
다루려는 운영자와 VM 사용자가 웹 화면과 CLI로 쓴다. 어느 노드의 API에 붙어도 VM이 도는 노드의 화면이 열리고, 권한이나 로그인 세션을
잃으면 열려 있던 콘솔도 닫힌다. 컨테이너는 같은 API로 글자 터미널을 연다.

## Requirements

### Requirement: 콘솔은 VM의 VNC 바이트를 WebSocket으로 잇는다

API는 일반 VM의 `GET /vms/{key}/console`에서 WebSocket 업그레이드를 받으면 그 VM의 VNC 소켓에 새 연결을 열어, 받은 바이너리 메시지를 VNC로 쓰고
VNC가 보낸 바이트를 바이너리 메시지로 돌려줘야 한다(SHALL).

#### Scenario: 화면을 연다

- **GIVEN** 이 노드에서 VM `web`이 돈다
- **WHEN** 관리자가 `/api/v1/vms/web/console`을 WebSocket으로 연다
- **THEN** 첫 메시지는 VNC 서버의 인사말 `RFB 003.008\n`을 담은 바이너리 메시지다
- **AND** 클라이언트가 보낸 바이너리 메시지의 바이트가 VNC 서버에 그대로 닿는다

#### Scenario: 바이너리가 아닌 메시지

- **WHEN** 열린 콘솔로 텍스트 메시지나 핑을 보낸다
- **THEN** VNC로 쓰지 않고 연결은 그대로다

#### Scenario: HTTP/2로 연다

- **WHEN** 브라우저가 HTTP/2 연결 위에서 `CONNECT`와 `:protocol` `websocket`으로 콘솔을 연다
- **THEN** 라우팅·권한·감사는 `GET`으로 보고 콘솔이 열린다
- **AND** 응답 상태는 HTTP/1.1의 101이 아니라 200이다

### Requirement: 화면은 노드 안의 유닉스 소켓으로만 낸다

드라이버는 일반 VM을 켤 때마다 QEMU의 VNC 서버를 런타임 디렉터리의 유닉스 소켓 `vm/<VM id>/vnc.sock`에 열어야 한다(SHALL).

#### Scenario: 켠 VM의 소켓

- **GIVEN** 런타임 디렉터리가 `/run/orbivisor`다
- **WHEN** VM을 켠다
- **THEN** `/run/orbivisor/vm/<VM id>/vnc.sock`이 있다
- **AND** QEMU 인자는 `-vnc unix:<그 경로>`이고 VNC의 TCP 포트는 열지 않는다

#### Scenario: 앞 실행이 남긴 소켓

- **GIVEN** 앞 QEMU가 비정상으로 끝나 `vnc.sock` 파일이 남아 있다
- **WHEN** VM을 다시 켠다
- **THEN** 드라이버가 남은 파일을 지우고 QEMU를 띄운다

### Requirement: 켜는 VM마다 콘솔이 쓸 화면과 입력 장치를 단다

드라이버는 일반 VM을 켤 때마다 USB 태블릿과 USB 키보드를 달고, 주 화면으로 쓰는 GPU가 없으면 노드의 CPU 아키텍처에 맞는 흉내 화면 장치도 하나
달아야 한다(SHALL).

#### Scenario: x86_64 노드

- **WHEN** x86_64 노드에서 VM을 켠다
- **THEN** QEMU 인자에 `VGA,id=video0`, `usb-tablet,bus=usb.0`, `usb-kbd,bus=usb.0` 장치가 하나씩 있다

#### Scenario: aarch64 노드

- **GIVEN** `spec.guest_os`가 없는 VM이다
- **WHEN** aarch64 노드에서 켠다
- **THEN** 화면 장치는 `virtio-gpu-pci,id=video0`이고 태블릿과 키보드는 x86_64와 같다

#### Scenario: GPU를 주 화면으로 쓴다

- **GIVEN** x86_64 노드의 VM에 `display`가 `true`인 GPU 청구가 있다
- **WHEN** VM을 켠다
- **THEN** 흉내 화면 `VGA`는 달지 않고 태블릿과 키보드는 단다

### Requirement: 콘솔은 API와 같은 인증을 쓴다

API는 콘솔 요청을 따로 내주는 티켓이나 콘솔 비밀번호 없이 다른 API처럼 `Authorization: Bearer` 토큰이나 로그인 세션 쿠키로 인증해야
한다(SHALL).

#### Scenario: API 토큰으로 연다

- **WHEN** `Authorization` 머리에 유효한 API 토큰을 담아 콘솔을 연다
- **THEN** 쿠키 없이 콘솔이 열린다

#### Scenario: 인증이 없다

- **WHEN** 토큰도 쿠키도 없이 콘솔을 연다
- **THEN** 401 `unauthorized`다

#### Scenario: 다른 사이트의 페이지가 연다

- **GIVEN** 사용자의 브라우저에 유효한 세션 쿠키가 있고 클러스터 설정 `web_origins`는 비어 있다
- **WHEN** `Origin`이 `https://evil.example`인 페이지가 그 쿠키로 콘솔을 연다
- **THEN** 403 `cross_origin`이고 WebSocket은 열리지 않는다

### Requirement: 콘솔은 그 VM의 vm.console 권한으로 연다

API는 콘솔을 여는 사용자나 토큰에 그 VM의 `vm.console`이 없으면 VM을 읽을 수 있을 때 403 `forbidden`으로, 읽을 수 없을 때 404
`not_found`로 거절해야 한다(SHALL).

#### Scenario: 읽기만 할 수 있다

- **GIVEN** 사용자의 역할이 내장 `viewer`다
- **WHEN** 도는 VM `web`의 콘솔을 연다
- **THEN** 403 `forbidden`이다

#### Scenario: 볼 수 없는 VM

- **GIVEN** 폴더 `/teamA`의 grant만 가진 사용자다
- **WHEN** `/teamB`에 있는 VM의 콘솔을 연다
- **THEN** 없는 VM과 같은 404 `not_found`다

#### Scenario: 내장 역할

- **WHEN** 내장 역할 `admin`이나 `operator`를 루트에서 가진 사용자가 콘솔을 연다
- **THEN** 권한 확인을 지난다(`viewer`에는 `vm.console`이 없다)

### Requirement: 돌지 않는 VM의 콘솔은 열지 않는다

API는 VM이 놓인 노드가 없거나, 그 노드에 이 VM의 QEMU가 없거나, VNC 소켓에 연결하지 못하면 콘솔의 WebSocket 요청을 409
`vm_not_running`으로 거절해야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** VM `web`을 만들고 켜지 않았다
- **WHEN** `GET /vms/web/console`을 부른다
- **THEN** 409 `vm_not_running`이다

#### Scenario: 기록보다 먼저 꺼진 VM

- **GIVEN** VM의 `status.node`는 다른 노드를 가리키지만 그 노드의 QEMU는 이미 끝났다
- **WHEN** 콘솔을 연다
- **THEN** 그 노드가 돌지 않는다고 답하고, API는 409 `vm_not_running`으로 거절한다

#### Scenario: 없는 VM

- **WHEN** 없는 VM `web-1`의 콘솔을 관리자가 연다
- **THEN** 404 `not_found`다

### Requirement: WebSocket이 아닌 콘솔 요청은 400이다

API는 도는 VM의 콘솔 요청이 WebSocket 업그레이드가 아니면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 보통 GET

- **GIVEN** VM `web`이 이 노드에서 돈다
- **WHEN** `Upgrade` 머리 없이 `GET /vms/web/console`을 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 꺼진 VM에 보통 GET

- **GIVEN** VM `web`이 요청을 받은 노드에 놓였고 꺼져 있다
- **WHEN** `Upgrade` 머리 없이 같은 요청을 보낸다
- **THEN** VM이 도는지를 먼저 보므로 409 `vm_not_running`이다

#### Scenario: 다른 노드에 놓인 꺼진 VM에 보통 GET

- **GIVEN** VM `web`이 꺼져 있고 `status.node`는 다른 멤버 노드다
- **WHEN** `Upgrade` 머리 없이 같은 요청을 보낸다
- **THEN** 그 노드에 묻기 전에 업그레이드인지를 보므로 400 `invalid_request`다

### Requirement: 다른 노드에서 도는 VM은 그 노드로 중계한다

API는 VM의 `status.node`가 요청을 받은 노드가 아니면 노드 사이 gRPC `Console` 스트림을 그 노드에 열어 WebSocket과 이어야 한다(SHALL).

#### Scenario: 노드 A의 API로 노드 B의 VM을 연다

- **GIVEN** VM `web`이 노드 B에서 돈다
- **WHEN** 노드 A의 API에서 `web`의 콘솔을 연다
- **THEN** B의 VNC 서버가 보낸 인사말이 A의 WebSocket으로 온다
- **AND** 클라이언트가 보낸 바이트가 B의 VNC 서버에 닿는다

#### Scenario: 클라이언트가 화면을 늦게 받는다

- **WHEN** 중계 중에 클라이언트가 화면 데이터를 늦게 읽어 받는 방향이 막힌다
- **THEN** 두 방향을 따로 돌리므로 클라이언트의 입력은 계속 VM으로 간다

#### Scenario: 노드가 아닌 상대가 연다

- **WHEN** 클러스터 멤버의 노드 인증서가 없는 상대가 노드 사이 포트의 `Console`을 부른다
- **THEN** VNC 소켓을 열기 전에 거절한다

### Requirement: VM의 노드에 닿지 못하면 502로 답한다

API는 VM이 도는 노드에 콘솔 스트림을 10초 안에 열지 못하거나 그 노드가 돌지 않음이 아닌 오류를 답하면 502 `console_unavailable`로
거절해야 한다(SHALL).

#### Scenario: 응답이 없는 노드

- **GIVEN** VM이 도는 노드가 연결은 받지만 응답하지 않는다
- **WHEN** 다른 노드의 API로 콘솔을 연다
- **THEN** 10초 뒤 502 `console_unavailable`이다

#### Scenario: 열린 뒤에는 시간 제한이 없다

- **GIVEN** 중계 콘솔이 열렸다
- **WHEN** 화면 변화와 입력 없이 10초가 지난다
- **THEN** 콘솔은 열린 채다

#### Scenario: 멤버가 아닌 노드를 가리킨다

- **GIVEN** VM의 `status.node`가 지금 멤버 목록에 없는 노드다
- **WHEN** 콘솔을 연다
- **THEN** 연결을 시도하지 않고 409 `vm_not_running`이다

### Requirement: 권한을 잃은 콘솔은 닫는다

API는 콘솔이 열려 있는 동안 2초마다 연 사용자가 그 VM의 지금 폴더에서 `vm.console`을 가졌는지 다시 보고, 잃었거나 VM이 없어졌으면
콘솔을 닫아야 한다(SHALL).

#### Scenario: grant를 뺀다

- **GIVEN** 폴더 grant로 `vm.console`을 얻은 `alice`가 VM `a1`의 콘솔을 열었고, 권한이 있는 동안 콘솔은 열린 채다
- **WHEN** 관리자가 그 폴더의 grant를 지운다
- **THEN** 다음 확인에서 콘솔이 닫힌다

#### Scenario: VM을 다른 폴더로 옮긴다

- **GIVEN** 사용자가 폴더 `/teamA`에서만 `vm.console`을 가졌고 그 안의 VM 콘솔을 열었다
- **WHEN** 그 VM을 `/teamB`로 옮긴다
- **THEN** 다음 확인에서 콘솔이 닫힌다

#### Scenario: VM 기록을 읽지 못한다

- **WHEN** 다시 보는 때에 클러스터 저장소에서 그 VM의 기록을 읽다가 오류가 난다
- **THEN** 닫지 않고 2초 뒤에 다시 본다

### Requirement: 로그인 세션이 끝나면 그 세션으로 연 콘솔도 닫는다

API는 쿠키 세션으로 연 콘솔이면 2초마다 그 세션이 살아 있는지도 보고, 로그아웃·만료·유휴 끊기·비밀번호 변경으로 끝났으면 콘솔을
닫아야 한다(SHALL).

#### Scenario: 다른 탭에서 로그아웃한다

- **GIVEN** 웹에서 로그인한 세션으로 콘솔을 열었다
- **WHEN** 같은 브라우저의 다른 탭에서 로그아웃한다
- **THEN** 다음 확인에서 콘솔이 닫힌다

#### Scenario: 비밀번호를 바꾼다

- **GIVEN** 쿠키 세션으로 연 콘솔이 있다
- **WHEN** 관리자가 그 사용자의 비밀번호를 바꿔 세션 세대가 올라간다
- **THEN** 다음 확인에서 콘솔이 닫힌다

#### Scenario: 토큰으로 연 콘솔

- **GIVEN** API 토큰으로 콘솔을 열었다
- **WHEN** 같은 사용자의 웹 세션이 끝난다
- **THEN** 이 확인은 콘솔을 닫지 않는다

### Requirement: 한쪽이 끝나면 콘솔 전체를 닫는다

API는 VNC 쪽(중계면 상대 노드의 스트림)이나 클라이언트 쪽 가운데 하나가 끝나면 나머지도 끝내고, 까닭 코드가 없는 닫기 프레임을
클라이언트에 보내야 한다(SHALL).

#### Scenario: VM을 끈다

- **GIVEN** 콘솔이 열려 있다
- **WHEN** VM의 QEMU가 끝나 VNC 연결이 닫힌다
- **THEN** 클라이언트는 닫기 프레임을 받는다

#### Scenario: 브라우저 탭을 닫는다

- **WHEN** 클라이언트가 WebSocket을 닫는다
- **THEN** 그 콘솔의 VNC 연결도 닫히고 VM은 계속 돈다

#### Scenario: 라이브 마이그레이션이 끝난다

- **GIVEN** 옮기는 중인 VM의 콘솔을 원본 노드에서 열어 두었다
- **WHEN** 옮기기가 확정돼 원본 QEMU가 끝난다
- **THEN** 콘솔이 닫히고, 다시 열면 `status.node`가 가리키는 대상 노드의 화면이 열린다

### Requirement: 감사 실패로 차단되지 않은 콘솔 열기는 성공·실패 모두 기록한다

API는 감사 실패 정책에 의해 차단된 요청을 제외한 콘솔 요청마다 `action`이 `GET /vms/{key}/console`인 감사 항목 하나를 응답 상태와 함께 남겨야 한다(SHALL).

#### Scenario: 없는 VM의 콘솔

- **WHEN** 관리자가 없는 VM `web-1`의 콘솔을 열어 404를 받는다
- **THEN** 감사 항목의 `status`는 404, `user`는 `admin`, `target`은 종류 `vms`와 키 `web-1`이다
- **AND** 같은 VM을 읽은 `GET /vms/web-1`은 남지 않는다

#### Scenario: 열린 콘솔

- **WHEN** HTTP/1.1로 콘솔이 열린다
- **THEN** 감사 항목의 `status`는 101이다(HTTP/2면 200)

#### Scenario: 권한이 없다

- **WHEN** `viewer`가 콘솔을 열어 403을 받는다
- **THEN** 그 거절도 `status` 403으로 남는다

#### Scenario: 닫은 때와 입력

- **WHEN** 콘솔에 글자를 넣고 닫는다
- **THEN** 입력한 내용과 닫은 시각은 감사 로그에 남지 않는다

#### Scenario: 감사 기록 실패로 차단한다

- **WHEN** 권한 검사를 통과했지만 이 노드의 감사 기록이 실패 중이고 실패 정책이 `block`이다
- **THEN** 처리 전에 503 `audit_unavailable`과 `Retry-After: 5`를 돌려준다
- **AND** 거절 횟수만 세고 이 거절을 별도의 감사 항목으로 쌓지 않는다

### Requirement: CLI는 로컬 포트로 VNC 뷰어를 콘솔에 잇는다

CLI의 `vm console`은 `127.0.0.1`의 포트를 열고, 그 포트로 들어온 연결마다 콘솔 WebSocket을 하나씩 열어 Ctrl-C를 받을 때까지 이어야
한다(SHALL).

#### Scenario: 포트를 정한다

- **GIVEN** VM `web`이 돈다
- **WHEN** `orbivisorctl vm console web --port 5901`을 실행하고 VNC 뷰어로 `127.0.0.1:5901`에 붙는다
- **THEN** `console of web: vnc://127.0.0.1:5901 (Ctrl-C to quit)`을 출력한다
- **AND** 뷰어는 VM의 인사말 `RFB 003.008\n`을 받는다
- **AND** `--output json`을 줘도 JSON이 아니라 같은 글 한 줄을 출력한다

#### Scenario: 정한 포트를 쓸 수 없다

- **GIVEN** 다른 프로세스가 `127.0.0.1:5901`에서 듣고 있다
- **WHEN** `--port 5901`로 실행한다
- **THEN** `cannot listen on 127.0.0.1:5901` 오류로 끝난다

#### Scenario: 포트를 정하지 않는다

- **WHEN** `--port` 없이 실행한다
- **THEN** 기본값 0으로 비어 있는 포트를 골라 그 번호를 출력한다

#### Scenario: 없는 VM

- **WHEN** 없는 VM의 이름으로 실행한다
- **THEN** 포트를 열기 전에 API의 404 오류로 끝난다

#### Scenario: 콘솔을 열지 못한다

- **GIVEN** VM이 꺼져 있다
- **WHEN** 뷰어가 로컬 포트에 붙는다
- **THEN** 그 연결만 끊고 stderr에 `console connection closed: `로 시작하는 줄을 쓴다
- **AND** 명령은 끝나지 않고 다음 연결을 받는다

#### Scenario: 저장한 클러스터 CA

- **GIVEN** 로그인할 때 저장한 클러스터 CA가 있다
- **WHEN** 콘솔 WebSocket을 연다
- **THEN** 시스템의 인증 기관을 쓰지 않고 그 CA로만 서버 인증서를 확인한다

### Requirement: 웹은 vm.console이 있는 도는 VM에만 콘솔을 권한다

웹의 VM 목록, 행 메뉴, 미리 보기 서랍, VM 상세, 명령 팔레트는 VM에 `vm.console`이 없으면 콘솔을 여는 단추와 항목을 보이지 않고, 있어도 VM이
`running`이나 `migrating`이 아니면 열 수 없게 해야 한다(SHALL).

#### Scenario: 목록의 도는 VM

- **WHEN** 관리자가 VM 목록에서 `running`인 `web`과 `stopped`인 `db`를 본다
- **THEN** `web` 줄에는 `/vms/web/console`을 새 탭으로 여는 단추가 있고 `db` 줄에는 없다

#### Scenario: 권한이 없는 사용자

- **WHEN** `viewer`가 VM 상세를 연다
- **THEN** 콘솔 단추도 개요의 콘솔 칸도 없다

#### Scenario: 보고 있는 동안 VM이 꺼진다

- **GIVEN** VM 상세의 머리에 콘솔 단추가 있다
- **WHEN** VM이 `stopped`가 된다
- **THEN** 같은 단추가 막히고 VM이 멈췄다는 까닭을 보인다

#### Scenario: 옮기는 중인 VM

- **WHEN** VM이 `migrating`이다
- **THEN** 콘솔은 열 수 있다(전원 동작과 지우기는 막힌다)

#### Scenario: 명령 팔레트

- **GIVEN** `db`는 `stopped`이고 사용자에게 `vm.console`이 있다
- **WHEN** 명령 팔레트에 `console db`를 친다
- **THEN** 콘솔 항목이 막힌 채 까닭과 함께 보이고, `vm.console`이 없는 VM이면 항목이 없다

### Requirement: 콘솔 화면은 권한과 VM 상태를 확인하고 연다

웹의 `/vms/:name/console` 화면은 그 VM의 `vm.console`이 있고 VM이 `running`이나 `migrating`인 동안에만 콘솔 WebSocket을 열어 두어야
한다(SHALL).

#### Scenario: 권한 없이 주소로 들어온다

- **WHEN** `viewer`가 `/vms/web/console`을 바로 연다
- **THEN** 콘솔을 쓸 권한이 없다는 알림만 보이고 WebSocket을 열지 않는다

#### Scenario: 꺼진 VM

- **WHEN** `stopped`인 VM의 콘솔 화면을 연다
- **THEN** VM이 실행 중이 아니라는 안내를 보이고 WebSocket을 열지 않는다

#### Scenario: 보는 동안 VM을 끈다

- **GIVEN** 콘솔 화면이 `running`인 VM에 연결돼 있다
- **WHEN** 끄기를 요청해 VM이 `stopping`이 된다
- **THEN** QEMU가 아직 끝나지 않았어도 웹은 연결을 닫고 VM이 실행 중이 아니라는 안내로 바꾼다
- **AND** API는 상태로 닫지 않으므로 CLI로 붙은 뷰어는 QEMU가 끝날 때까지 화면을 본다

#### Scenario: VM 목록을 읽지 못한다

- **WHEN** `GET /vms`가 403으로 실패한다
- **THEN** 콘솔 대신 그 오류를 알림으로 보인다

#### Scenario: 없는 VM

- **WHEN** 관리자가 없는 VM의 이름으로 콘솔 화면을 연다
- **THEN** 그 이름의 VM이 없다는 제목을 보인다

#### Scenario: 상세의 옛 콘솔 탭 주소

- **WHEN** `/vms/web?tab=console`을 연다
- **THEN** `/vms/web/console`로 넘어간다

### Requirement: 도는 VM에서 끊긴 웹 콘솔은 사용자가 다시 잇는다

웹 콘솔은 VM이 `running`이나 `migrating`인 채로 연결이 끊기면 끊겼다는 상태와 다시 연결 단추를 보이고, 그 단추를 누르기 전에는 새 연결을
열지 않아야 한다(SHALL).

#### Scenario: 다시 연결

- **GIVEN** 연결된 콘솔이 끊겼다
- **WHEN** 사용자가 다시 연결 단추를 누른다
- **THEN** 앞 연결을 정리하고 같은 VM id의 콘솔 주소로 새 연결을 연다

#### Scenario: 콘솔 화면을 연 채 VM이 꺼졌다 켜진다

- **GIVEN** 콘솔 화면이 `running`인 VM에 연결돼 있다
- **WHEN** VM을 재시작해 `stopping`과 `stopped`를 지나 다시 `running`이 된다
- **THEN** 도는 상태를 벗어날 때 연결을 닫고, 다시 `running`이 되면 단추 없이 새 연결을 연다

#### Scenario: 서버가 거절한다

- **GIVEN** 웹이 보는 VM의 상태는 `running`이다
- **WHEN** API가 콘솔을 409 `vm_not_running`이나 502 `console_unavailable`로 거절한다
- **THEN** 웹은 그 까닭을 보이지 않고, 끊겼다는 상태와 다시 연결 단추만 보인다

#### Scenario: 앞 연결의 늦은 알림

- **GIVEN** 다시 연결해 연결된 상태다
- **WHEN** 앞 연결의 끊김 이벤트가 뒤늦게 온다
- **THEN** 화면은 연결된 상태 그대로다

#### Scenario: 콘솔을 보는 동안 옮기기가 시작된다

- **GIVEN** `running`인 VM의 콘솔이 연결돼 있다
- **WHEN** VM이 `migrating`이 된다
- **THEN** 다시 연결하지 않고 연결을 그대로 쓴다

#### Scenario: 화면을 떠난다

- **WHEN** 사용자가 콘솔 화면을 떠난다
- **THEN** 연결을 닫는다

### Requirement: 웹 콘솔은 브라우저가 가로채는 입력을 단추로 보낸다

웹 콘솔은 연결된 동안 Ctrl+Alt+Del과 클립보드 글자를 단추로 VM에 보내되, 클립보드는 한 번에 앞의 4096자까지만 글쇠 입력으로 바꿔
보내야 한다(SHALL).

#### Scenario: Ctrl+Alt+Del

- **GIVEN** 콘솔이 연결됐다
- **WHEN** `Ctrl+Alt+Del` 단추를 누른다
- **THEN** 그 글쇠 조합을 VM에 한 번 보낸다

#### Scenario: 클립보드 입력

- **GIVEN** 클립보드에 `aB!`와 줄바꿈 `\r\n`이 있다
- **WHEN** 클립보드 입력 단추를 누른다
- **THEN** `B`와 `!`는 왼쪽 Shift를 누른 채 보내고 `\r\n`은 Return 한 번으로 보낸다
- **AND** 보낸 뒤 포커스는 VM 화면에 있다

#### Scenario: 긴 클립보드

- **GIVEN** 클립보드에 4106자가 있다
- **WHEN** 클립보드 입력 단추를 누른다
- **THEN** 앞의 4096자만 보내고 그 수만 입력했다고 알린다

#### Scenario: 제어 문자와 한글

- **GIVEN** 클립보드에 Esc(`0x1b`), Del(`0x7f`), `한`이 있다
- **WHEN** 클립보드 입력 단추를 누른다
- **THEN** Esc와 Del은 보내지 않고 `한`은 유니코드 keysym `0x0100d55c`로 보낸다

#### Scenario: 브라우저가 클립보드 읽기를 막는다

- **WHEN** 브라우저가 클립보드 읽기를 허락하지 않는다
- **THEN** 아무것도 보내지 않고 허락되지 않았다고 알린다

### Requirement: 웹 콘솔은 VM 화면을 칸에 맞춰 보인다

웹 콘솔은 게스트의 해상도를 바꾸지 않고 VM 화면 전체를 콘솔 칸의 크기에 맞춰 보이고, 브라우저가 전체 화면을 지원하면 전체 화면 단추도 보여야
한다(SHALL).

#### Scenario: 게스트의 해상도가 칸보다 크다

- **WHEN** 콘솔 칸보다 해상도가 큰 VM의 콘솔을 연다
- **THEN** 브라우저가 화면을 줄여 전체를 칸 안에 보인다
- **AND** 게스트에 해상도를 바꿔 달라고 요청하지 않는다

#### Scenario: 전체 화면

- **GIVEN** 브라우저가 전체 화면을 지원한다
- **WHEN** 콘솔 화면에서 전체 화면 단추를 누른다
- **THEN** VM 화면만 전체 화면이 된다
- **AND** 지원하지 않는 브라우저에는 이 단추가 없다

#### Scenario: 키보드를 돌려받는 안내

- **WHEN** 콘솔 화면을 연다
- **THEN** 화면을 누르면 VM에 입력하고 화면 밖을 누르면 키보드를 돌려받는다는 안내를 보인다

#### Scenario: 좁은 창

- **WHEN** 폭이 768px보다 좁은 창에서 콘솔 화면을 연다
- **THEN** 넓은 화면에서 쓰기 좋다는 안내를 더 보이고 콘솔은 그대로 연다

### Requirement: 개요의 화면 미리 보기는 보기 전용이고 스스로 끊는다

VM 상세의 개요는 사용자가 미리 보기를 켰을 때만 콘솔을 보기 전용으로 잇고, 3분이 지나거나 브라우저 탭이 가려지거나 VM이 꺼지면 끊어야
한다(SHALL).

#### Scenario: 미리 보기를 켠다

- **GIVEN** 도는 VM `web`의 개요를 열었고 콘솔 연결은 아직 없다
- **WHEN** 화면 미리 보기 단추를 누른다
- **THEN** 콘솔이 보기 전용으로 이어지고 키보드·마우스 입력을 VM에 보내지 않는다

#### Scenario: 켜 둔 채 3분이 지난다

- **WHEN** 미리 보기를 켠 뒤 3분이 지난다
- **THEN** 연결을 끊고 미리 보기 단추로 돌아간다

#### Scenario: VM이 꺼졌다 켜진다

- **GIVEN** 미리 보기를 보는 중이다
- **WHEN** VM이 꺼졌다가 다시 켜진다
- **THEN** 꺼질 때 끊고, 다시 켜져도 저절로 잇지 않는다

#### Scenario: 다른 VM으로 옮겨 간다

- **GIVEN** VM `web`의 미리 보기를 보는 중이다
- **WHEN** 같은 화면에서 VM `db`의 상세로 간다
- **THEN** `web`의 연결을 끊고 `db`의 미리 보기는 꺼진 채다

### Requirement: 콘솔 화면에서는 웹 단축키를 받지 않는다

웹은 `/vms/:name/console` 화면에서 화면 탭과 휴대폰 탭 막대를 빼고 웹의 단축키를 처리하지 않아야 한다(SHALL).

#### Scenario: 게스트에 칠 글자

- **WHEN** 콘솔 화면에서 `g`, `h`, `?`와 Ctrl+K를 누른다
- **THEN** 다른 화면으로 가지 않고 단축키 표나 명령 팔레트도 열리지 않는다

#### Scenario: 원격 클러스터에 들어간 콘솔

- **WHEN** `/fleet/c/b/vms/web/console`을 연다
- **THEN** 이 클러스터의 콘솔 화면과 같이 화면 탭이 없고 단축키를 받지 않는다

### Requirement: 컨테이너 콘솔은 터미널 입력과 크기 변경을 구분한다

노드는 컨테이너의 콘솔 소켓으로 들어온 입력을 첫 바이트에 따라 키 입력과 크기 변경으로 나누고 잘못된 메시지를 보낸 연결은 끊어야 한다(SHALL).

#### Scenario: 일반 컨테이너의 터미널에 입력한다

- **WHEN** 웹에서 `/api/v1/vms/ct/console`을 열고 글자와 100열 30줄 크기를 보낸다
- **THEN** 키 입력은 종류 0, 길이, UTF-8 바이트이며 크기 변경은 종류 1, 열, 줄이다
- **AND** 종류는 1바이트이고 나머지 숫자는 빅 엔디언 16비트이며 긴 입력은 65,535바이트 단위로 나눈다

#### Scenario: 직접 보낸 크기가 범위를 벗어난다

- **WHEN** 1000열 1줄과 1001열 1줄, 0열 24줄 또는 종류 2를 각각 보낸다
- **THEN** 첫 크기만 입력 통로에 도달하고 나머지 연결은 닫힌다

### Requirement: 같은 컨테이너의 출력을 여러 연결에 나눈다

노드는 새 콘솔 연결에 최근 64 KiB의 출력을 먼저 보내고 이후 출력을 공유하되 밀린 연결 때문에 다른 연결을 막지 않아야 한다(SHALL).

#### Scenario: 늦게 접속했거나 읽기가 멈춘 사용자가 있다

- **WHEN** 출력이 64 KiB를 넘은 뒤 새 사용자가 들어온다
- **THEN** 끝의 64 KiB부터 받고 그 뒤 같은 출력을 본다
- **AND** 읽기가 멈춘 연결이 256조각짜리 대기열에서 밀려나면 해당 연결만 끊긴다

### Requirement: 강한 격리에서는 직렬 포트의 크기를 바꾸지 않는다

웹 화면은 강한 격리의 콘솔을 80×24로 고정하고 드라이버는 크기 메시지를 직렬 포트에 쓰지 않아야 한다(SHALL).

#### Scenario: 두 사용자가 같은 직렬 포트를 본다

- **WHEN** 한쪽이 크기와 키 입력을 보내고 게스트가 출력한다
- **THEN** 게스트에는 키만 전달되고 두 사용자가 같은 출력을 받는다
- **AND** 웹에서는 100열 30줄로 바꿔도 크기 메시지를 보내지 않고 80×24 고정을 안내한다

#### Scenario: 직렬 연결이 끊기거나 게스트가 입력을 읽지 않는다

- **WHEN** 강한 격리에서 직렬 소켓 연결이 끊어진다
- **THEN** 드라이버는 500ms 뒤 다시 연결을 시도한다
- **AND** 입력은 기다리지 않고 쓰기를 시도하므로 버퍼가 차서 쓰지 못한 키는 버리며 출력은 계속 읽는다

### Requirement: 터미널 미리 보기에서는 입력을 차단한다

웹 화면은 컨테이너 콘솔 미리 보기에서 키 입력과 크기 전송을 막고 본 화면에서도 사용자가 직접 입력하기 전까지 터미널의 자동 응답을 보내지 않아야 한다(SHALL).

#### Scenario: 최근 출력을 재생한다

- **WHEN** 미리 보기에서 창을 40열 10줄로 바꾸거나 본 화면에서 첫 키 입력 전에 터미널이 커서 위치를 자동 응답한다
- **THEN** 미리 보기에서 보낸 메시지는 0개이고 일반 격리 본 화면은 처음 보낸 크기 메시지 1개뿐이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 콘솔은 VM의 VNC 바이트를 WebSocket으로 잇는다 | `crates/orbivisor-api/src/console.rs::console` `crates/orbivisor-api/src/console.rs::bridge` `crates/orbivisor-api/src/h2.rs::before_routing` `crates/orbivisor-api/src/h2.rs::WsUpgrade` | `crates/orbivisor-api/tests/streams.rs::console_bridges_websocket_to_vnc_socket` | 시험 |
| 화면은 노드 안의 유닉스 소켓으로만 낸다 | `crates/orbivisor-qemu/src/paths.rs::RuntimePaths` `crates/orbivisor-qemu/src/cmdline.rs::build` `crates/orbivisor-driver/src/qemu.rs::launch` `crates/orbivisor-driver/src/qemu.rs::console_endpoint` | `crates/orbivisor-qemu/src/cmdline.rs::x86_kvm_uefi_full` `crates/orbivisor-qemu/src/cmdline.rs::aarch64_hvf_minimal` `crates/orbivisor-qemu/src/paths.rs::lays_out_files_under_vm_dir` `crates/orbivisor-driver/tests/qemu_driver.rs::start_inspect_and_force_stop` | 시험 |
| 켜는 VM마다 콘솔이 쓸 화면과 입력 장치를 단다 | `crates/orbivisor-qemu/src/cmdline.rs::build` `crates/orbivisor-types/src/gpu/request.rs::GpuRequest` | `crates/orbivisor-qemu/src/cmdline.rs::x86_kvm_uefi_full` `crates/orbivisor-qemu/src/cmdline.rs::aarch64_hvf_minimal` `crates/orbivisor-qemu/src/cmdline.rs::gpu_vms_get_vfio_devices_without_virtio_mem` | 시험 |
| 콘솔은 API와 같은 인증을 쓴다 | `crates/orbivisor-api/src/authz_routes.rs::layer` `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/auth.rs::check_cookie_origin` | `crates/orbivisor-api/tests/two_nodes.rs::console_of_a_vm_on_another_node_is_relayed` | 시험 |
| 콘솔은 그 VM의 vm.console 권한으로 연다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/authz/mod.rs::require` `crates/orbivisor-types/src/authz.rs::builtin_privileges` | `crates/orbivisor-api/tests/streams.rs::console_bridges_websocket_to_vnc_socket` | 시험 |
| 돌지 않는 VM의 콘솔은 열지 않는다 | `crates/orbivisor-api/src/console.rs::console` `crates/orbivisor-driver/src/qemu.rs::console_endpoint` `crates/orbivisor-peer/src/server.rs::console` | `crates/orbivisor-api/tests/streams.rs::console_bridges_websocket_to_vnc_socket` `crates/orbivisor-peer/tests/grpc.rs::console_is_relayed_to_the_node_running_the_vm` `crates/orbivisor-driver/src/qemu.rs::stop_and_console_on_unknown_vm` | 시험 |
| WebSocket이 아닌 콘솔 요청은 400이다 | `crates/orbivisor-api/src/console.rs::console` `crates/orbivisor-api/src/error.rs::ApiError` | — | 코드 |
| 다른 노드에서 도는 VM은 그 노드로 중계한다 | `crates/orbivisor-api/src/console.rs::relay` `crates/orbivisor-peer/src/client.rs::console` `crates/orbivisor-peer/src/server.rs::console` `crates/orbivisor-peer/src/server.rs::bridge` `crates/orbivisor-peer/src/server.rs::authorize` | `crates/orbivisor-api/tests/two_nodes.rs::console_of_a_vm_on_another_node_is_relayed` `crates/orbivisor-peer/tests/grpc.rs::console_is_relayed_to_the_node_running_the_vm` | 시험 |
| VM의 노드에 닿지 못하면 502로 답한다 | `crates/orbivisor-api/src/console.rs::CONSOLE_OPEN_TIMEOUT` `crates/orbivisor-api/src/console.rs::console` `crates/orbivisor-peer/src/client.rs::ConsoleError` | — | 코드 |
| 권한을 잃은 콘솔은 닫는다 | `crates/orbivisor-api/src/console.rs::revoked` `crates/orbivisor-api/src/console.rs::RECHECK` | `crates/orbivisor-api/tests/permissions.rs::token_cap_task_requester_and_console_revocation` | 시험 |
| 로그인 세션이 끝나면 그 세션으로 연 콘솔도 닫는다 | `crates/orbivisor-api/src/console.rs::revoked` `crates/orbivisor-api/src/auth.rs::session_alive` `crates/orbivisor-api/src/auth.rs::find_session_any` | — | 코드 |
| 한쪽이 끝나면 콘솔 전체를 닫는다 | `crates/orbivisor-api/src/console.rs::bridge` `crates/orbivisor-api/src/console.rs::relay` `crates/orbivisor-peer/src/server.rs::bridge` | — | 코드 |
| 감사 실패로 차단되지 않은 콘솔 열기는 성공·실패 모두 기록한다 | `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/audit.rs::target` `crates/orbivisor-api/src/lib.rs::router` `crates/orbivisor-api/src/authz_routes.rs::refuse_unaudited` `crates/orbivisor-api/src/authz_routes.rs::AUDITED_READS` | `crates/orbivisor-api/tests/audit.rs::reads_are_not_recorded_but_opening_a_console_is` | 시험 |
| CLI는 로컬 포트로 VNC 뷰어를 콘솔에 잇는다 | `crates/orbivisorctl/src/cli.rs::Console` `crates/orbivisorctl/src/console.rs::serve` `crates/orbivisorctl/src/console.rs::open` `crates/orbivisorctl/src/console.rs::bridge` | `crates/orbivisord/tests/e2e.rs::cli_creates_vm_opens_console_and_survives_kill_9` | 시험 |
| 웹은 vm.console이 있는 도는 VM에만 콘솔을 권한다 | `web/src/vms/actions.ts::availability` `web/src/vms/VmListPage.tsx::ConsoleLink` `web/src/vms/VmMenu.tsx::VmMenu` `web/src/vms/VmPeek.tsx::VmPeek` `web/src/vms/detail/VmHeader.tsx` `web/src/vms/detail/OverviewTab.tsx::OverviewTab` `web/src/palette/CommandPalette.tsx::usePaletteItems` | `web/src/vms/VmListPage.test.tsx` `web/src/vms/VmDetailPage.test.tsx` `web/src/vms/actions.test.ts` | 시험 |
| 콘솔 화면은 권한과 VM 상태를 확인하고 연다 | `web/src/vms/ConsolePage.tsx::ConsolePage` `web/src/vms/VmConsole.tsx::VmConsole` `web/src/vms/detail/tabs.ts::legacyTarget` | `web/src/vms/ConsolePage.test.tsx` `web/src/vms/VmConsole.test.tsx` `web/src/vms/detail/tabs.test.ts` `web/src/vms/detail/VmDetail.test.tsx` | 시험 |
| 도는 VM에서 끊긴 웹 콘솔은 사용자가 다시 잇는다 | `web/src/vms/VmConsole.tsx::VmConsole` `web/src/vms/consoleUrl.ts::consoleUrl` `web/src/vms/ContainerConsole.tsx::ContainerConsole` | `web/src/vms/VmConsole.test.tsx` `web/src/vms/ContainerConsole.test.tsx` | 시험 |
| 웹 콘솔은 브라우저가 가로채는 입력을 단추로 보낸다 | `web/src/vms/VmConsole.tsx::PASTE_LIMIT` `web/src/vms/VmConsole.tsx::VmConsole` `web/src/vms/keysyms.ts::keyEvents` | `web/src/vms/VmConsole.test.tsx` | 시험 |
| 웹 콘솔은 VM 화면을 칸에 맞춰 보인다 | `web/src/vms/VmConsole.tsx::VmConsole` `web/src/vms/ConsolePage.tsx::ConsolePage` | `web/src/vms/VmConsole.test.tsx` | 시험 |
| 개요의 화면 미리 보기는 보기 전용이고 스스로 끊는다 | `web/src/vms/detail/OverviewTab.tsx::ConsoleCard` `web/src/vms/detail/OverviewTab.tsx::PREVIEW_IDLE_MS` `web/src/vms/VmConsole.tsx::VmConsole` | `web/src/vms/detail/VmDetail.test.tsx` | 시험 |
| 콘솔 화면에서는 웹 단축키를 받지 않는다 | `web/src/layout/nav.ts::isFullWidth` `web/src/layout/AppLayout.tsx` | `web/src/layout/HeaderTools.test.tsx` `web/src/layout/nav.test.ts` `web/src/layout/AppLayout.test.tsx` | 시험 |
| 컨테이너 콘솔은 터미널 입력과 크기 변경을 구분한다 | `crates/orbivisor-api/src/console.rs::bridge` `crates/orbivisor-driver/src/container/console.rs::read` `crates/orbivisor-driver/src/container/console.rs::serve` `web/src/vms/terminalMessages.ts::keyMessages` `web/src/vms/terminalMessages.ts::sizeMessage` | `crates/orbivisor-driver/src/container/console.rs::sizes_are_limited` `web/src/vms/ContainerConsole.test.tsx` | 시험 |
| 같은 컨테이너의 출력을 여러 연결에 나눈다 | `crates/orbivisor-driver/src/container/console.rs::put` `crates/orbivisor-driver/src/container/console.rs::serve` | `crates/orbivisor-driver/src/container/console.rs::late_readers_get_the_end_of_the_history` `crates/orbivisor-driver/src/container/console.rs::a_stuck_reader_blocks_nobody` | 시험 |
| 강한 격리에서는 직렬 포트의 크기를 바꾸지 않는다 | `crates/orbivisor-driver/src/qemu.rs::console_endpoint` `crates/orbivisor-driver/src/qemu/serial_console.rs::pump` `web/src/vms/ContainerConsole.tsx::ContainerConsole` `crates/orbivisor-driver/src/qemu/serial_console.rs::attach` | `crates/orbivisor-driver/src/qemu/serial_console.rs::one_serial_port_is_shared` `web/src/vms/ContainerConsole.test.tsx` | 시험 |
| 터미널 미리 보기에서는 입력을 차단한다 | `web/src/vms/ContainerConsole.tsx::ContainerConsole` | `web/src/vms/ContainerConsole.test.tsx` | 시험 |

## 확인 메모

- 감사 실패 중 차단 조건과 거절 횟수 집계는 `audit-policy`의 공통 처리 코드에서 확인했다.
- **계보**(계획 문서는 콘솔이 나오는 곳만 검색해 읽었다):
  - 계획 1이 QEMU 인자(VNC 소켓, 화면·태블릿·키보드 장치)를 만들었고, 계획 94가 GPU를 주 화면으로 쓰면 흉내 화면을 빼게 했다(설계
    `docs/superpowers/specs/2026-12-08-gpu-design.md`).
  - 설계 `docs/superpowers/specs/2026-10-20-opl-node-core-design.md`와 계획 5가 콘솔 WebSocket과 CLI를, 계획 6이 다른 노드로의 중계와 CLI의
    CA 확인을 만들었다. 설계 `docs/superpowers/specs/2026-10-23-web-ui-design.md`와 계획 8이 noVNC 화면과 클립보드 입력을 더했다.
  - 계획 13은 비밀번호를 바꿔도 열린 콘솔을 남겼고, 계획 34가 콘솔 열기를 감사에 넣었다. 계획 62가 권한을 잃은 콘솔 닫기(2초)를, 계획
    127이 끝난 세션의 콘솔 닫기를 더해 계획 13의 결정을 쿠키 세션에서 뒤집었다.
  - 계획 85가 상세의 콘솔 탭을 없애고 개요의 콘솔 칸으로 바꿨다. 계획 100이 HTTP/2 위의 WebSocket을 더했다.
  - 계획 175의 글자 콘솔과 설계 176 §5의 직렬 포트 공유를 `docs/guide/containers.md` 만들기 절과 대조했다.
- **문서와 코드의 차이**:
  - `docs/guide/access.md` 비밀번호 변경 — 열린 콘솔은 연결할 때 한 번 인증하므로 비밀번호를 바꿔도 끊기지 않는다 — 쿠키 세션으로 연 콘솔은
    세션 세대가 달라져 다음 확인에서 닫힌다(대장 D-29와 같다).
  - `docs/superpowers/specs/2026-10-23-web-ui-design.md` 콘솔 — 상세 페이지의 탭과 새 탭에서 연다 — 콘솔 탭은 없고, 옛 주소 `?tab=console`은 콘솔 화면으로
    넘긴다(`web/src/vms/detail/tabs.ts::legacyTarget`).
  - `GET /vms/{key}/console`의 API 설명 — 성공은 101, 오류는 4XX뿐이다 — HTTP/2로 열면 200이고, VM의 노드에 닿지 못하면 502
    `console_unavailable`이다(`crates/orbivisor-api/src/console.rs::console`).
  - `crates/orbivisorctl/src/cli.rs`의 `VmCmd::Console` 주석 — 콘솔을 열 수 있는지(없는 VM, 권한) 먼저 확인한다 — `GET /vms/{vm}`만 부르므로
    VM을 읽을 수 있는지만 본다. `vm.console`이 없거나 VM이 꺼져 있어도 포트를 열고, 뷰어가 붙을 때마다 실패한다.
  - `web/src/layout/nav.ts::isFullWidth`의 주석 — 콘솔은 사이드바 없이 전체 폭으로 보인다 — 사이드바와 머리는 그대로 보이고, 빠지는 것은 화면
    탭과 휴대폰 탭 막대다. `docs/guide/web-ui.md`의 "화면 안 탭 없이 전체 폭"에서도 폭을 바꾸는 코드는 찾지 못했다.
  - `docs/guide/vms.md` 라이브 마이그레이션 "옮기는 동안" — 넘어가는 순간 끊겼다가 대상 노드로 다시 연결된다 — 저절로 이어지지 않는다. 웹은
    끊겼다고 보이고 사용자가 다시 연결 단추를 눌러야 하며(VM은 계속 도는 상태라 단추 없이 잇는 경우가 아니다), CLI는 뷰어가 다시 붙어야 한다
    (`web/src/vms/VmConsole.tsx::VmConsole`, `crates/orbivisorctl/src/console.rs::serve`).
  - `docs/architecture.md` 6.5 콘솔 중계 — 권한은 2초마다 다시 본다(중계 코드의 위치는 `server.rs:760-834`) — 쿠키 세션이 살아 있는지도 함께
    본다. 가리키는 줄에는 지금 다른 RPC가 있다(`crates/orbivisor-api/src/console.rs::revoked`, `crates/orbivisor-peer/src/server.rs::console`).
  - `crates/orbivisor-api/src/console.rs::revoked`의 주석 — 저장소를 읽지 못하면 다음 번에 다시 본다 — VM 기록이나 세션을 읽지 못할 때만
    그렇다. 권한 색인을 다시 만들다가 읽기가 실패하면 권한이 없는 것과 같이 보고 콘솔을 닫는다. `/watch`도 색인을 만들지 못하면 닫는다
    (`crates/orbivisor-api/src/authz/mod.rs::index`, `crates/orbivisor-api/src/watch.rs::still_valid`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 이전 소켓 이벤트 무시와 직렬 연결 재시도 간격은 코드에서 확인했다.
  - 콘솔은 VM의 VNC 바이트를 WebSocket으로 잇는다: "바이너리가 아닌 메시지", "HTTP/2로 연다"(HTTP/2 위의 WebSocket은 `/watch`로만
    시험한다 — `crates/orbivisor-api/tests/h2.rs::the_api_speaks_h2_with_rest_same_origin_cookies_and_websockets`).
  - 화면은 노드 안의 유닉스 소켓으로만 낸다: "앞 실행이 남긴 소켓". VNC 인자가 유닉스 소켓 하나뿐인 것은 QEMU 인자 전체를 견주는 스냅샷
    시험이 단언하지만, 도는 QEMU가 TCP 포트를 열지 않았는지를 보는 시험은 없다.
  - 켜는 VM마다 콘솔이 쓸 화면과 입력 장치를 단다: "GPU를 주 화면으로 쓴다"에서 태블릿과 키보드가 남는 것.
  - 콘솔은 API와 같은 인증을 쓴다: 세션 쿠키로 여는 것(콘솔 시험은 모두 Bearer 토큰으로 연다), "인증이 없다", "다른 사이트의 페이지가
    연다"(출처 거절은 `/watch`와 쓰기 요청으로 시험한다 —
    `crates/orbivisor-api/tests/proxy.rs::cross_site_cookie_writes_and_logouts_are_refused`).
  - 콘솔은 그 VM의 vm.console 권한으로 연다: "볼 수 없는 VM", 내장 `operator`로 여는 것. 시험은 403의 상태만 보고 코드는 보지 않는다.
  - 돌지 않는 VM의 콘솔은 열지 않는다: "기록보다 먼저 꺼진 VM"의 API 응답(gRPC의 거절까지만 시험한다), 소켓 연결 실패.
  - 다른 노드에서 도는 VM은 그 노드로 중계한다: "클라이언트가 화면을 늦게 받는다", "노드가 아닌 상대가 연다".
  - 권한을 잃은 콘솔은 닫는다: "VM을 다른 폴더로 옮긴다", "VM 기록을 읽지 못한다". 시험은 닫히는 것을 10초 안에서만 본다.
  - 감사 실패로 차단되지 않은 콘솔 열기는 성공·실패 모두 기록한다: "열린 콘솔", "권한이 없다", "닫은 때와 입력".
  - CLI는 로컬 포트로 VNC 뷰어를 콘솔에 잇는다: 출력 문구와 `--output json`, "정한 포트를 쓸 수 없다", "포트를 정하지 않는다", "없는 VM",
    "콘솔을 열지 못한다", "저장한 클러스터 CA".
  - 웹은 vm.console이 있는 도는 VM에만 콘솔을 권한다: "명령 팔레트"의 막힌 항목과 없는 항목, 미리 보기 서랍이 숨기는 것.
  - 콘솔 화면은 권한과 VM 상태를 확인하고 연다: "보는 동안 VM을 끈다", "없는 VM".
  - 도는 VM에서 끊긴 웹 콘솔은 사용자가 다시 잇는다: "콘솔 화면을 연 채 VM이 꺼졌다 켜진다", "서버가 거절한다".
  - 웹 콘솔은 브라우저가 가로채는 입력을 단추로 보낸다: "브라우저가 클립보드 읽기를 막는다".
  - 웹 콘솔은 VM 화면을 칸에 맞춰 보인다: "전체 화면", "좁은 창", 해상도 변경을 요청하지 않는 것(noVNC `resizeSession`의 기본값인 끔을 그대로
    쓴다). 시험은 noVNC의 맞춤 설정(`scaleViewport`)을 켜는 것만 단언한다.
  - 콘솔 화면에서는 웹 단축키를 받지 않는다: 휴대폰 탭 막대가 없는 것. 원격 콘솔은 주소 판정(`isFullWidth`)만 시험한다.
  - 입력 65,535바이트 단위로 나누기와 출력 대기열 256조각의 실제 경계는 코드로 확인했다.
- **다루지 않는 것**:
  - 원격 클러스터 VM의 콘솔 중계(루트 `vm.console`, 닫는 까닭 `4403`·`4502`, 원격마다 32개, 감사 `remote.console`) — `remote-proxy`.
    원격 화면에 들어가기 — `fleet-remote-screens`
  - 직렬 콘솔 기록과 QEMU 로그(`GET /vms/{key}/logs`도 `vm.console`을 쓴다) — `system-logs`, 같은 권한을 쓰는 원인 찾기 — `diagnose`
  - 로그인·쿠키·허용 출처와 세션 수명 — `login-sessions`, 유휴 끊기와 콘솔 입력을 활동으로 치는 것 — `login-policy`, 토큰의 범위·만료·울타리 —
    `api-tokens`
  - 역할과 grant의 셈 — `effective-permissions`, 감사 항목의 저장·조회 — `audit-log`, 인증 없는 요청의 상한 — `audit-recording`
  - 켜기·끄기 — `vm-power`, VM 설정과 행 메뉴 전체, Arm용 Windows의 화면 장치 `ramfb` — `vm-config`, 옮기기의 확정 — `live-migration`
  - GPU 청구와 주 화면 GPU(`display`)를 고르는 것 — `vm-gpus`
  - 노드 인증서와 멤버 확인 — `cluster-membership`, 링크 고르기 — `multi-link`, QEMU 프로세스와 런타임 디렉터리의 권한 — `qemu-isolation`
  - 노드 자체의 로컬 콘솔 로그인 막기 — `lockdown`, 단축키 표 — `web-shell`, 명령 팔레트 — `command-palette`, 복구 시험의 콘솔 링크 — `recovery-checks`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 Q-20과 같은 뿌리: 토큰을 지우거나 토큰이 만료·폐기돼도 그 토큰으로 연 콘솔은 곧바로 닫히지 않는다. 앵커 —
    `crates/orbivisor-api/src/console.rs::revoked`.
  - 대장 Q-26과 같은 뿌리: 울타리 토큰의 콘솔 열기는 울타리를 보지 않는다. 앵커 — `crates/orbivisor-api/src/fence.rs::check_route`.
  - 결함 의심(낮음): 같은 노드의 콘솔은 클라이언트가 화면을 읽지 않으면 권한도 다시 보지 않는다. 지금 동작 — 한 루프가 두 방향과 닫기 확인을
    함께 돌려, WebSocket으로 보내기가 막힌 동안에는 입력도 권한·세션을 잃은 것도 처리하지 않는다. 의심하는 까닭 — 다른 노드로의 중계와 노드
    사이 서버는 한쪽이 막혀도 다른 쪽이 멈추지 않게 두 방향을 따로 돌린다고 주석에 적었다. 중계도 권한을 잃은 것을 알아채고 입력은 끊지만,
    닫기 프레임을 보내다 같은 까닭으로 막혀 상대 노드의 VNC 연결까지 남는다. 막힌 동안에는 화면도 입력도 흐르지 않으므로 두 길 모두 영향은
    연결이 남는 데 그칠 것으로 보인다. 앵커 — `crates/orbivisor-api/src/console.rs::bridge`, `crates/orbivisor-api/src/console.rs::relay`.
  - 결함 의심(낮음): 세션 쿠키의 두 이름이 서로 다른 값이고 먼저 보는 옛 이름의 세션을 쓸 수 없으면, 로그인은 되는데 콘솔은 열리자마자 닫힌다.
    지금 동작 — 인증은 쓸 수 없는 세션(끝났거나, 그 뒤 비밀번호가 바뀌었거나, 영역이 없는 것)을 건너뛰고 새 이름의 세션을 고르지만, 콘솔은 첫
    쿠키를 그대로 기억해 2초 뒤 끝난 세션으로 본다. 의심하는 까닭 — 같은 확인을 쓰는 AI 도우미는 인증된 사용자의 세션인 쿠키를 골라 쓴다. 두
    값이 갈리는 것은 옛 판 노드가 섞인 때지만, 새 이름의 세션을 골랐을 때는 쿠키를 다시 맞추지 않으므로 업그레이드가 끝난 뒤에도 다시
    로그인하거나 쿠키가 없어질 때까지 이어질 수 있다. 앵커 — `crates/orbivisor-api/src/console.rs::console`,
    `crates/orbivisor-api/src/auth.rs::session_login`, `crates/orbivisor-api/src/ai/tools/dispatch.rs::from_request`.
  - 의문(낮음): 콘솔의 세션 확인이 인증보다 좁다. 지금 동작 — 세션을 연 뒤 사용자의 영역이 지워지거나 비밀번호의 사용 기간이 지나면 새 요청은
    401 `unauthorized`나 403 `password_change_required`인데, 그 세션으로 연 콘솔은 남는다. 영역 쪽은 `docs/guide/access.md` "영역을 지울 때"가
    끊기지 않는다고 적어 받아들인 것일 수 있다. 앵커 — `crates/orbivisor-api/src/auth.rs::session_alive`,
    `crates/orbivisor-api/src/auth.rs::session_login`, `crates/orbivisor-api/src/login_policy.rs::change_required`.
  - 의문(낮음): GPU를 주 화면으로 쓰는 VM에도 웹이 콘솔과 미리 보기를 그대로 권한다. 지금 동작 — 그 VM에는 흉내 화면이 없는데 웹은 상태와
    템플릿인지만 본다. 설계 `docs/superpowers/specs/2026-12-08-gpu-design.md`는 콘솔이 늘 보이게 흉내 화면을 기본으로 둔다고 해 이 VM의 콘솔에는
    게스트 화면이 없을 것으로 보이나, 안내서와 화면에 그 말이 없고 QEMU가 무엇을 보이는지는 확인하지 못했다. 앵커 —
    `crates/orbivisor-qemu/src/cmdline.rs::build`, `web/src/vms/actions.ts::availability`.
  - 의문(낮음, 대장 `Q-301`, `qemu-isolation`과 함께): `vnc.sock`과 그 디렉터리의 권한을 정하는 코드를 찾지 못했다. 지금 동작 — `vm/<VM id>`를 모드 없이 만들고 VNC에 비밀번호를
    걸지 않으므로 접근 제한은 데몬과 QEMU의 umask에 달렸고, 서비스 유닛에도 `UMask`가 없다. 제어 소켓(0600)과 데이터 디렉터리(0700)는 코드가
    직접 정한다. 설치된 노드의 실제 모드는 확인하지 않았다. 앵커 — `crates/orbivisor-driver/src/qemu.rs::launch`,
    `crates/orbivisord/src/control.rs::serve`, `crates/orbivisord/src/main.rs::prepare_data_dir`.
  - 의문(낮음, `recovery-checks`에서 다룰 것): 복구 시험 서랍은 시험이 `kept`이면 `vm.console`과 VM 상태를 보지 않고 콘솔 링크를 보인다.
    들어가면 콘솔 화면이 권한과 상태를 확인한다. VM 목록·상세·명령 팔레트는 둘 다 본다. 앵커 —
    `web/src/backups/recovery/RecoveryCheckSheet.tsx::RecoveryCheckSheet`.
  - 의문(낮음): 이 클러스터의 콘솔에는 동시에 여는 수의 한도가 코드에 없다(원격 중계만 32개다). 한 VM에 여럿이 붙을 때 QEMU의 VNC 서버가 앞 연결을
    끊는지는 QEMU의 기본값에 달렸고 확인하지 않았다. 앵커 — `crates/orbivisor-api/src/console.rs::console`.
  - 의문(낮음): `vm console`이 여는 로컬 포트에는 인증이 없어, 명령이 도는 동안 같은 기계의 다른 사용자도 그 포트로 콘솔에 붙을 수 있다. 도움말과
    안내서에는 이 말이 없다. 받아들인 것인지는 정하지 못했다. 앵커 — `crates/orbivisorctl/src/console.rs::serve`.
  - 의문(낮음): 중계 콘솔을 보는 중에 상대 노드가 응답 없이 사라지면 노드 사이 연결의 keepalive(10초마다, 20초 기다림)가 끊어 콘솔이 닫힐 것으로 보이나,
    끝까지 확인하지 않았다. 앵커 — `crates/orbivisor-peer/src/lib.rs::KEEPALIVE_TIMEOUT`.
