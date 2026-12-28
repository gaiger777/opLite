# vmware-sources

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 72 · 안내서 `docs/guide/backup.md#vcenter-일괄-이전과-따뜻한-이전`

## Purpose

원본 연결(`vmware-source`)은 저장해 두고 쓰는 vCenter나 ESXi의 주소·자격 증명·인증서 지문이다. 관리자가 API·CLI(`vmware` 아래 `vmware source`)·웹에서 한 번 등록하면, VM을
옮기려는 사용자가 비밀번호를 모른 채 그 원본의 인벤토리(폴더·클러스터·호스트·데이터스토어·네트워크·VM)를 찾아보고 이전 계획에 쓴다. 이 스펙은 연결의 등록·확인·바꾸기·지우기와 인벤토리
읽기를 다루고, VM을 실제로 옮기는 일은 다루지 않는다.

## Requirements

### Requirement: 원본 연결은 루트의 권한으로 읽고 바꾸고 찾아본다

API는 `GET /vmware-sources`와 `GET /vmware-sources/{key}`에 루트의 `cluster.read`를, 만들기·바꾸기·지우기·다시 확인에 루트의 `cluster.admin`을, `GET /vmware-sources/{key}/inventory`에
루트의 `vm.create`를 요구하고 없으면 403으로 거절해야 한다(SHALL).

#### Scenario: operator가 연결을 만든다

- **WHEN** 역할이 `operator`인 사용자가 `POST /vmware-sources`를 부른다
- **THEN** 403이다

#### Scenario: viewer가 보고 찾아본다

- **WHEN** 역할이 `viewer`인 사용자가 `GET /vmware-sources`와 `GET /vmware-sources/vc1/inventory`를 부른다
- **THEN** 목록은 200이고 인벤토리는 403이다

### Requirement: 옛 노드가 있으면 vSphere에 닿는 요청을 받지 않는다

API는 기능 `vmware-migrate`를 알리지 않은 노드가 하나라도 있으면 만들기·바꾸기·다시 확인·인벤토리 요청을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 만들기와 찾아보기

- **GIVEN** `vmware-migrate`를 알리지 않은 노드가 있고 연결 `vc1`이 이미 있다
- **WHEN** `POST /vmware-sources`와 `GET /vmware-sources/vc1/inventory`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 보기와 지우기

- **GIVEN** 같은 상태다
- **WHEN** `GET /vmware-sources`나 `DELETE /vmware-sources/vc1`을 부른다
- **THEN** 이 기능을 보지 않고 처리한다(200, 204)

### Requirement: 연결 칸은 정한 꼴이어야 한다

API는 원본 연결의 칸을 저장할 꼴로 고친 뒤 검사해, 호스트가 이름이나 IP가 아니거나(스킴·포트·경로가 붙음) 포트가 0이거나 사용자·비밀번호가 제어 문자 없는 1~256바이트가 아니거나
지문이 SHA-256(16진 64자)이 아니거나 `vddk.libdir`가 절대 경로가 아니거나 `datacenter_hint`가 제어 문자 없는 1~80바이트가 아니면 400 `invalid_vmware_source`로 거절해야 한다(SHALL).

#### Scenario: 저장하는 꼴로 고친다

- **WHEN** 호스트를 `"  VCenter.Example.com "`으로, 지문을 콜론 없는 소문자 16진 64자로 준다
- **THEN** 호스트는 `vcenter.example.com`으로, 지문은 대문자 콜론 구분(`AB:CD:…`)으로 저장된다

#### Scenario: 틀린 호스트

- **WHEN** 호스트를 `a/b`, `https://vc`, `vc:443` 가운데 하나로 준다
- **THEN** 400 `invalid_vmware_source`다

#### Scenario: IPv6 주소와 기본 포트

- **WHEN** 호스트를 `fd00::10`으로 주고 `port`를 뺀다
- **THEN** 받아들이고 포트는 443이다

#### Scenario: 틀린 이름

- **WHEN** `name`이 1~63자의 소문자·숫자·`-`가 아니거나 UUID 꼴이다
- **THEN** 연결하기 전에 400 `invalid_request`다

### Requirement: 지문 없는 만들기는 서버의 지문만 알린다

API는 `POST /vmware-sources`에 `fingerprint`가 없으면 `vddk`를 뺀 다른 칸을 검사한 뒤 원본에 TLS로 연결만 해 409 `untrusted_certificate`로 답하고, 자격 증명을 원본에 보내거나 연결을
저장하지 않아야 한다(SHALL).

#### Scenario: 처음 보는 인증서

- **WHEN** 지문 없이 연결 `vc1`을 만든다
- **THEN** 409 `untrusted_certificate`이고 `details.fingerprint`는 서버 인증서의 SHA-256 지문, `details.thumbprint_sha1`은 SHA-1 썸프린트다
- **AND** 원본은 `Login` 요청을 받지 않는다

#### Scenario: 닿지 않는 주소

- **WHEN** 지문 없이 준 주소에 연결할 수 없다
- **THEN** 502 `vmware_unreachable`이다

#### Scenario: VDDK 디렉터리가 틀렸다

- **WHEN** 지문 없이 `{"vddk": {"libdir": "opt/vddk"}}`를 넣어 만든다
- **THEN** 400이 아니라 409 `untrusted_certificate`다
- **AND** 맞는 지문을 넣어 다시 보내면 인증서를 잰 뒤 400 `invalid_vmware_source`다

### Requirement: 지문이 다른 서버에는 자격 증명을 보내지 않는다

노드는 원본에 직접 여는 연결(로그인, 인벤토리, 원본의 데이터스토어 `/folder` 읽기)마다 서버 인증서의 SHA-256 지문을 TLS 핸드셰이크 안에서 저장한 지문과 비교하고, 다르면 요청을 하나도
보내지 않고 끊어야 한다(SHALL).

#### Scenario: 저장한 지문과 다른 인증서

- **WHEN** 연결의 지문이 서버가 내민 인증서의 지문과 다르다
- **THEN** 409 `fingerprint_mismatch`이고 `details.fingerprint`는 지금 서버의 지문이다
- **AND** 원본은 어떤 HTTP 요청도 받지 않는다

#### Scenario: CA와 이름은 보지 않는다

- **GIVEN** 인증서가 스스로 서명한 것이고 이름이 호스트와 다르다
- **WHEN** 그 인증서의 지문이 저장한 지문과 같다
- **THEN** 연결한다(CA·유효 기간·이름을 검증하지 않고 지문만 본다)

### Requirement: 만들기는 로그인에 성공해야 저장한다

API는 지문이 있는 만들기에서 원본에 로그인해 본 뒤에만 연결을 저장하고, 원본이 알린 종류·판을 `status`에 적어 201로 답해야 한다(SHALL).

#### Scenario: vCenter를 등록한다

- **WHEN** 맞는 지문과 비밀번호로 vCenter 8.0.2를 등록한다
- **THEN** 201이고 `status.kind`는 `vcenter`, `status.version`은 `8.0.2`이며 `status.checked_at`이 있다

#### Scenario: 단독 ESXi

- **WHEN** `about.apiType`이 `HostAgent`인 서버를 등록한다
- **THEN** `status.kind`는 `esxi`이고, 서버가 알리지 않으면 `status.instance_uuid`는 없다

#### Scenario: 비밀번호가 틀렸다

- **WHEN** 원본이 로그인을 거절한다
- **THEN** 400 `vmware_auth`이고 연결은 저장되지 않는다

#### Scenario: 같은 이름

- **GIVEN** 연결 `vc1`이 이미 있다
- **WHEN** 같은 이름으로 만든다
- **THEN** 로그인해 본 뒤 409 `name_taken`이다

#### Scenario: 같은 서버를 다른 이름으로

- **GIVEN** 연결 `vc1`이 이미 있다
- **WHEN** 같은 호스트·포트·사용자를 `vc2`라는 이름으로 만든다
- **THEN** 201이다(겹침은 이름만 본다)

#### Scenario: 레이블을 준다

- **WHEN** `labels`를 넣어 만든다
- **THEN** 그대로 저장하고, 뒤의 바꾸기는 저장된 레이블을 그대로 둔다

### Requirement: 비밀번호는 응답과 기록에 나가지 않는다

API는 원본 연결의 비밀번호를 클러스터 상태에만 저장하고 응답·watch 사건·설정 이력·감사 설명·디버그 출력에 넣지 않아야 한다(SHALL).

#### Scenario: 응답

- **WHEN** 연결을 만들고, 하나를 보고, 목록을 본다
- **THEN** 세 응답 모두 `password` 칸이 없고 비밀번호 글자가 들어 있지 않다

#### Scenario: watch 사건

- **WHEN** `viewer`가 `GET /watch?kinds=vmware-source`를 구독한 채 연결이 만들어지고 지워진다
- **THEN** 두 사건에 호스트와 사용자는 있고 `password` 칸은 없다

#### Scenario: 설정 이력

- **WHEN** 비밀번호를 바꾼다
- **THEN** 이력의 `password` 자리에는 값 대신 `{"$secret": "changed"}`가 남는다(만들면 `set`, 그대로면 `same`)

#### Scenario: 감사 설명

- **WHEN** 연결 `vc1`을 만든다
- **THEN** 감사 설명은 `vmware-source create vc1 (vcenter.example.com, user <사용자>, fingerprint AB:CD…)` 꼴이다(443이 아닌 포트는 호스트 뒤에, VDDK 길은 끝에 `, vddk`)

#### Scenario: 로그인에 실패한 요청의 감사 설명

- **WHEN** 맞는 지문과 틀린 비밀번호로 `vc1`을 만들거나 바꾼다
- **THEN** 성공했을 때와 같은 꼴의 설명(`vmware-source create vc1 (…)`, `vmware-source update vc1 (…)`)이 남고 비밀번호는 없다
- **AND** 로그인 전에 거절한 요청(칸 검사, 지문 없음, `password_required`)에는 이 설명이 없고, 다시 확인과 지우기의 설명은 `vmware-source check vc1`과 `vmware-source delete vc1`이다

#### Scenario: 비밀번호를 바꾸는 길

- **WHEN** 연결을 저장한 뒤 `password`를 넣은 바꾸기를 하지 않는다
- **THEN** 저장된 비밀번호는 그대로다(저절로 바꾸는 일이 없다)

### Requirement: 바꾸기는 준 칸만 바꾸고 로그인에 성공해야 저장한다

API는 `PATCH /vmware-sources/{key}`에서 준 칸만 바꾼 값으로 원본에 로그인해 본 뒤에만 저장하고 원본이 알린 종류·판과 확인한 때를 `status`에 적어야 한다(SHALL).

#### Scenario: 틀린 비밀번호로 바꾼다

- **WHEN** 틀린 `password`만 보낸다
- **THEN** 400 `vmware_auth`이고 저장된 비밀번호는 앞의 것이다

#### Scenario: 한 칸만 바꾼다

- **WHEN** `{"datacenter_hint": "DC1"}`을 보낸다
- **THEN** 200이고 `spec.datacenter_hint`만 `DC1`로 바뀐다(`null`을 보내면 지운다)

#### Scenario: 쓰는 이전 계획이 있다

- **GIVEN** 끝나지 않은 이전 계획이 이 연결을 쓴다
- **WHEN** 비밀번호를 바꾼다
- **THEN** 막지 않고 바꾼다

#### Scenario: 바꿀 수 없는 칸

- **WHEN** `name`이나 `labels`를 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 빈 바꾸기

- **WHEN** `{}`를 보낸다
- **THEN** 원본에 다시 로그인해 본 뒤 200이고 연결의 `revision`이 오른다

### Requirement: 주소나 사용자를 바꾸면 비밀번호를 다시 받는다

API는 바꾸기로 호스트·포트·사용자 가운데 하나라도 저장된 값과 달라지는데 `password`가 없으면 어디에도 연결하지 않고 400 `password_required`로 거절해야 한다(SHALL).

#### Scenario: 다른 포트로 돌린다

- **WHEN** 다른 서버의 `port`와 `fingerprint`를 `password` 없이 보낸다
- **THEN** 400 `password_required`이고 그 서버는 요청을 하나도 받지 않는다

#### Scenario: 같은 값을 다시 준다

- **WHEN** 지금과 같은 `host`·`port`·`user`를 `password` 없이 보낸다
- **THEN** 200이다

#### Scenario: 비밀번호를 함께 준다

- **WHEN** 다른 서버의 `port`·`fingerprint`와 그 서버의 `password`를 보낸다
- **THEN** 200이고 새 서버에 로그인한다

### Requirement: 바꾸기와 지우기는 본 revision을 지킨다

API는 `If-Match`가 연결의 지금 `revision`과 다른 바꾸기·지우기를, 그리고 `If-Match`가 없어도 읽은 뒤 쓰기 전에 다른 요청이 연결의 스펙을 바꾼 바꾸기를 412 `revision_mismatch`로
거절해야 한다(SHALL).

#### Scenario: 낡은 revision으로 지운다

- **WHEN** 앞선 `revision`을 `If-Match`로 적어 `DELETE /vmware-sources/{key}`를 부른다
- **THEN** 412 `revision_mismatch`이고 연결은 남는다

#### Scenario: 두 관리자가 겹쳐 바꾼다

- **WHEN** 한 바꾸기가 원본에 로그인하는 사이에 다른 바꾸기가 저장된다
- **THEN** 앞의 것은 `If-Match`가 없어도 412 `revision_mismatch`다

### Requirement: VDDK 길의 썸프린트는 서버가 잰다

API는 `vddk`를 주면 원본 인증서를 직접 재어 SHA-1 썸프린트를 `spec.transport.vddk.thumbprint_sha1`에 넣고, 그때 잰 SHA-256 지문이 연결의 지문과 다르면 409 `fingerprint_mismatch`로 거절해야
한다(SHALL).

#### Scenario: VDDK로 등록한다

- **WHEN** `{"vddk": {"libdir": "/opt/vddk"}}`를 넣어 만든다
- **THEN** 응답의 `spec.transport.vddk`에 `libdir`와 서버가 잰 `thumbprint_sha1`이 있다

#### Scenario: 기본 길

- **WHEN** `vddk`를 빼고 만들거나, 바꾸기에서 `{"vddk": null}`을 보낸다
- **THEN** 데이터스토어 `/folder` 읽기이고 응답에 `transport` 칸이 없다

#### Scenario: 인증서가 바뀌었다

- **GIVEN** VDDK 길인 연결이다
- **WHEN** 바꾸기에 `vddk` 없이 `host`·`port`·`fingerprint` 가운데 하나를 준다
- **THEN** `libdir`는 두고 썸프린트를 다시 잰다

#### Scenario: 디렉터리 없이 다시 준다

- **GIVEN** `libdir`가 저장된 VDDK 길의 연결이다
- **WHEN** 바꾸기에 `{"vddk": {}}`를 보내거나 `vmware source set vc1 --vddk`를 `--vddk-libdir` 없이 부른다
- **THEN** 저장된 `libdir`가 없어지고 노드 설정 `[vmware]`의 `vddk_libdir`를 쓴다

### Requirement: 이전 계획이 쓰는 연결은 지우지 않는다

API는 `DELETE /vmware-sources/{key}`에서 이 연결을 쓰는 이전 계획(`vmware-migration`)이 하나라도 있으면 409 `source_in_use`로 거절해야 한다(SHALL).

#### Scenario: 계획이 있다

- **WHEN** 계획 `wave1`이 쓰는 연결을 지운다
- **THEN** 409 `source_in_use`이고 메시지에 그 계획의 이름이 있다

#### Scenario: 끝난 계획도 센다

- **GIVEN** 연결을 쓰는 계획이 취소됐지만 지워지지 않았다
- **WHEN** 연결을 지운다
- **THEN** 409 `source_in_use`다

#### Scenario: 계획을 모두 지웠다

- **WHEN** 계획을 지운 뒤 연결을 지운다
- **THEN** 204다

### Requirement: 다시 확인은 새로 로그인한 결과를 상태에 적는다

API는 `POST /vmware-sources/{key}/actions/check`를 받으면 이 노드의 세션과 인벤토리 캐시를 버리고 새로 로그인해, 성공하면 종류·판과 확인한 때를, 실패하면 앞의 종류·판을 둔 채 `status.error`와
확인한 때를 적어야 한다(SHALL).

#### Scenario: 닿는 원본

- **WHEN** 앞서 실패한 연결을 다시 확인해 로그인된다
- **THEN** 200이고 `status.error`가 없어지고 `status.checked_at`이 지금이다

#### Scenario: 닿지 않는 원본

- **WHEN** 원본에 연결할 수 없다
- **THEN** `status.error`에 까닭을 적은 뒤 502 `vmware_unreachable`로 답한다

#### Scenario: 확인이 아닌 요청의 실패

- **GIVEN** 앞선 확인이 성공해 `status.error`가 없다
- **WHEN** 인벤토리 읽기가 502 `vmware_unreachable`로 실패한다
- **THEN** `status`는 바뀌지 않는다(`checked_at`은 마지막 확인의 때다)

### Requirement: 원본의 실패는 까닭마다 정한 코드로 알린다

API는 원본과 이야기하다 실패하면 로그인 거절은 400 `vmware_auth`, 원본 쪽 권한 부족은 400 `vmware_permission`, 읽기 전용 API(무료 ESXi)는 400 `vmware_restricted`, 연결 실패·시간 초과·HTTP
오류·읽을 수 없는 응답은 502 `vmware_unreachable`, 그 밖의 vSphere 결함은 400 `vmware_error`로 답해야 한다(SHALL).

#### Scenario: 원본 사용자의 권한이 모자란다

- **WHEN** 원본이 `NoPermission` 결함을 준다
- **THEN** 403이 아니라 400 `vmware_permission`이고, 원본이 알렸으면 메시지에 모자란 vSphere 권한의 이름이 있다

#### Scenario: 연결이 거절됐다

- **WHEN** 닫힌 포트에 연결한다
- **THEN** 502 `vmware_unreachable`이다

### Requirement: 원본의 답은 정한 시간과 크기까지만 기다린다

노드는 원본으로 가는 연결을 TCP와 TLS를 합쳐 15초, 응답 머리와 본문 조각을 저마다 60초까지만 기다리고, 응답 하나가 64 MiB를 넘으면 읽기를 멈춰야 한다(SHALL).

#### Scenario: 답하지 않는 서버

- **WHEN** 서버가 TCP 연결만 받고 TLS에 답하지 않는다
- **THEN** 15초 뒤 502 `vmware_unreachable`이다

#### Scenario: 너무 큰 응답

- **WHEN** 응답 본문이 64 MiB를 넘는다
- **THEN** 502 `vmware_unreachable`이다

### Requirement: 원본에는 요청을 받은 노드가 연결한다

원본에 닿는 요청(만들기·바꾸기·다시 확인·인벤토리)을 받은 노드는 리더나 다른 노드에 넘기지 않고 스스로 원본에 연결하고, 세션과 인벤토리 캐시를 자기 메모리에만 두어야 한다(SHALL).

#### Scenario: 다른 노드에 묻는다

- **GIVEN** 노드 A가 `vc1`의 인벤토리를 10초 전에 읽었다
- **WHEN** 노드 B에 `GET /vmware-sources/vc1/inventory`를 처음 부른다
- **THEN** 노드 B가 따로 로그인해 읽고, `fetched_at`은 노드 B가 읽은 때다

#### Scenario: 받은 노드만 원본에 닿지 않는다

- **GIVEN** 노드 A는 원본에 닿고 노드 B는 닿지 않는다
- **WHEN** 노드 B에 `POST /vmware-sources/vc1/actions/check`를 부른다
- **THEN** 노드 A를 거치지 않고 502 `vmware_unreachable`이다

#### Scenario: 데몬을 다시 시작했다

- **WHEN** 노드의 데몬을 다시 시작한 뒤 인벤토리를 읽는다
- **THEN** 60초가 지나지 않았어도 새로 로그인해 원본에서 읽는다

### Requirement: 노드는 원본의 세션을 다시 쓰고 5분 쉬면 로그아웃한다

노드는 원본마다 로그인한 세션 하나를 들고 뒤의 요청에 다시 쓰고, 마지막으로 꺼내 쓴 때부터 300초가 지나면 버리고 쓰는 곳이 없을 때 원본에 `Logout`을 보내야 한다(SHALL).

#### Scenario: 만든 뒤 찾아본다

- **WHEN** 연결을 만든 노드에서 인벤토리를 두 번 읽는다
- **THEN** 만들 때의 세션을 쓰고 새로 로그인하지 않는다

#### Scenario: 쉰 세션

- **GIVEN** 세션을 300초 넘게 쓰지 않아 30초마다 도는 훑기가 버렸고 원본이 `Logout`을 받았다
- **WHEN** 인벤토리를 읽는다
- **THEN** 새로 로그인해 200으로 답한다

### Requirement: 끝난 세션은 한 번 다시 로그인한다

노드는 원본이 요청을 `NotAuthenticated` 결함으로 거절하면 저장한 자격 증명으로 다시 로그인해 같은 요청을 한 번만 더 보내야 한다(SHALL).

#### Scenario: 원본이 세션을 끝냈다

- **WHEN** 원본이 세션을 끝낸 뒤 노드가 요청을 보낸다
- **THEN** 로그인을 한 번 더 하고 요청은 성공한다
- **AND** 비밀번호는 `Login` 요청에만 들어 있다

### Requirement: 인벤토리는 노드가 60초 담아 둔다

API는 `GET /vmware-sources/{key}/inventory`에 같은 노드가 60초 안에 읽은 인벤토리가 있으면 그것을 읽은 때(`fetched_at`)와 함께 주고, `refresh=true`면 원본에서 다시 읽어야 한다(SHALL).

#### Scenario: 이어서 두 번 읽는다

- **WHEN** 60초 안에 두 번 부른다
- **THEN** `fetched_at`이 같고 원본은 한 번만 읽힌다

#### Scenario: 다시 읽는다

- **WHEN** `?refresh=true`로 부른다
- **THEN** 원본에서 다시 읽는다(세션은 그대로 쓴다)

#### Scenario: 읽기가 실패했다

- **WHEN** 원본에서 읽다가 오류가 난다
- **THEN** 그 세션을 버리고 오류로 답하며, 원본에서 읽어야 하는 다음 요청은 새로 로그인한다
- **AND** 60초 안에 담아 둔 인벤토리가 있으면 `refresh` 없는 요청은 그것을 200으로 받는다

### Requirement: 바뀐 연결의 캐시는 쓰지 않는다

노드는 캐시에 담을 때의 연결 스펙이 그 노드에 지금 적용된 스펙과 조금이라도 다르면 그 세션과 인벤토리를 쓰지 않아야 한다(SHALL).

#### Scenario: 다른 노드에서 바꾸었다

- **GIVEN** 노드 A와 B가 모두 연결 `vc1`의 인벤토리를 담고 있다
- **WHEN** 노드 A에서 비밀번호를 바꾸고, 노드 B가 그 바꾸기를 적용한 뒤 노드 B에서 인벤토리를 읽는다
- **THEN** 노드 B는 새 비밀번호로 로그인해 원본에서 다시 읽는다

#### Scenario: 지웠다

- **WHEN** 연결을 지운다
- **THEN** 그 요청을 받은 노드는 세션과 인벤토리를 버리고, 지우기를 적용한 다른 노드에서도 그 연결은 404 `not_found`다
- **AND** 다른 노드에 남은 세션은 쓰이지 않고, 300초를 쉰 뒤의 훑기(30초마다)에서 로그아웃한다

### Requirement: 인벤토리는 종류별 목록이고 경로로 나무를 잇는다

API는 인벤토리를 `datacenters`·`folders`·`computes`·`hosts`·`datastores`·`networks`·`vms`의 목록으로 주고, VM과 폴더에는 루트 폴더 아래의 경로를 붙여 경로 순으로 늘어놓아야 한다(SHALL).

#### Scenario: 폴더 안의 VM

- **WHEN** 데이터센터 `DC1`의 VM 폴더 `Prod`에 있는 `web01`을 읽는다
- **THEN** `path`는 `DC1/vm/Prod/web01`, `folder`는 `DC1/vm/Prod`, `datacenter`는 `DC1`이고 호스트가 클러스터에 있으면 `cluster`는 그 이름이다

#### Scenario: 폴더 안의 데이터센터

- **WHEN** 데이터센터 `DC2`가 폴더 `Europe` 안에 있다
- **THEN** 데이터센터의 `path`와 그 아래 VM의 `datacenter`는 `Europe/DC2`다

#### Scenario: 객체가 많다

- **WHEN** 객체가 500개를 넘는다
- **THEN** 500개씩 나누어 끝까지 읽어 한 응답에 담는다(VM 2,000대도 모두 들어 있다)

#### Scenario: 호스트 인증서

- **WHEN** vCenter가 호스트의 인증서를 알려 준다
- **THEN** 그 호스트의 `certificate_sha256`에 SHA-256 지문이 있다

#### Scenario: 템플릿과 FT VM

- **WHEN** 템플릿과 FT VM이 있는 원본의 인벤토리를 읽는다
- **THEN** 거르지 않고 모두 `vms`에 담으며 `template`과 `ft`가 참이다
- **AND** 받는 질의는 `refresh`뿐이고 다른 질의 칸을 주면 400 `invalid_request`다

### Requirement: VM 요약은 부팅 차례의 디스크와 이름으로 푼 네트워크를 담는다

API는 인벤토리의 VM마다 디스크를 `bios.hddOrder`에 적힌 것 먼저, 그다음 컨트롤러 종류(ide·sata·scsi·nvme)·버스·유닛 차례로 놓고, NIC의 네트워크를 원본에서 보이는 이름으로 풀어야 한다(SHALL).

#### Scenario: 스냅샷이 있는 VM

- **WHEN** 디스크가 스냅샷의 델타 `web01-000002.vmdk`를 쓰고 있다
- **THEN** `current_file`은 그 델타이고 `file`은 체인 맨 아래의 `web01.vmdk`다
- **AND** `snapshots`에 스냅샷마다 이름과 부모가 있다

#### Scenario: 부팅 차례

- **GIVEN** `bios.hddOrder`가 `scsi0:1`이고 디스크는 `scsi0:0`, `scsi0:1`, `sata0:0`이다
- **WHEN** 인벤토리를 읽는다
- **THEN** 디스크는 `scsi0:1`, `sata0:0`, `scsi0:0` 차례다

#### Scenario: 분산 포트 그룹과 NSX

- **WHEN** NIC이 분산 포트 그룹이나 NSX 네트워크에 붙어 있다
- **THEN** `network`는 그 이름이고, 이름을 찾지 못하면 `dvs:<키>`나 `nsx:<id>`다
- **AND** 원본이 업링크라고 알린 포트 그룹은 `networks`에 없다

### Requirement: 인벤토리는 이미 계획에 든 VM을 알린다

API는 인벤토리 응답의 `migrating`에 끝나지 않은 이전 항목의 `instance_uuid`와 계획·항목 이름을 담아야 한다(SHALL).

#### Scenario: 두 VM이 계획에 들었다

- **GIVEN** 계획 `wave1`에 `web01`과 `db01`이 들어 있고 끝나지 않았다
- **WHEN** 관리자가 인벤토리를 읽는다
- **THEN** `migrating`에 두 줄이 있다
- **AND** 다른 원본의 계획에 든 VM도 가리지 않고 함께 담는다

#### Scenario: 루트의 `vm.create`만 받은 사용자

- **GIVEN** 사용자가 루트에서 `vm.create` 하나만 받았고, 끝나지 않은 계획에 `web01`이 들어 있다
- **WHEN** 그 사용자가 인벤토리를 읽는다
- **THEN** 200이고 `migrating`에 `web01`의 줄이 있다(권한이 하나라도 있으면 이전 항목을 읽는 `system.read`도 있는 것으로 센다)

### Requirement: CLI는 지문을 확인하기 전에 비밀번호를 묻지 않는다

CLI는 `vmware source add`에 `--fingerprint`가 없으면 비밀번호를 읽지 않고 자리 표시만 보내, 서버가 알린 지문과 함께 `--fingerprint`로 다시 부르라는 오류로 끝나야 한다(SHALL).

#### Scenario: 처음 더한다

- **WHEN** `orbivisorctl vmware source add vc1 --host vc --user u`를 부른다
- **THEN** 실패로 끝나고 오류에 `rerun with --fingerprint <지문>`이 있다
- **AND** 요청 본문의 `password`는 `-`다

#### Scenario: 바꾸거나 다시 확인할 때 지문이 다르다

- **WHEN** `vmware source set`이나 `vmware source check`가 409 `fingerprint_mismatch`를 받는다
- **THEN** 실패로 끝나고 오류에 지금 서버의 지문이 있다

### Requirement: CLI는 비밀번호를 인자로 받지 않는다

CLI는 원본의 비밀번호를 `--password-file`의 파일, 환경 변수 `ORBIVISOR_VMWARE_PASSWORD`, 터미널 입력의 차례로 찾아 읽어야 한다(SHALL).

#### Scenario: 파일에서 읽는다

- **WHEN** `--password-file`을 준다
- **THEN** 환경 변수와 상관없이 그 파일의 내용에서 끝의 줄바꿈만 떼고 쓴다

#### Scenario: 비밀번호를 바꾼다

- **WHEN** `vmware source set vc1 --password`를 부르고 파일과 환경 변수가 없다
- **THEN** 터미널에서 새 비밀번호를 묻는다(`--password`는 값을 받지 않는 표시다)

### Requirement: CLI의 원본 명령은 같은 API를 쓴다

CLI는 `vmware source list`·`vmware source get`·`vmware source set`·`vmware source check`·`vmware source delete`·`vmware source browse`로 이 스펙의 API를 부르고, 비밀번호 칸이 없는 서버의 답만 보여야
한다(SHALL).

#### Scenario: 목록

- **WHEN** `vmware source list`를 부른다
- **THEN** 칸은 `NAME HOST USER KIND VERSION TRANSPORT ERROR`이고, 443이 아닌 포트는 호스트 뒤에 붙는다

#### Scenario: 인벤토리의 VM 표

- **WHEN** `vmware source browse vc1 --path DC1/vm/Prod --refresh`를 부른다
- **THEN** 원본에서 다시 읽어 경로가 `DC1/vm/Prod`로 시작하는 VM만 `PATH NAME POWER OS CPU MEMORY DISKS SNAPSHOTS CBT` 표로 보인다
- **AND** `-o json`이면 `--path`와 상관없이 서버의 답 전체다

#### Scenario: 바꿀 것이 없다

- **WHEN** 바꿀 옵션 없이 `vmware source set vc1`을 부른다
- **THEN** 요청을 보내지 않고 `nothing to change`로 실패한다

### Requirement: 웹은 지문을 믿는다고 하기 전에는 연결을 저장하지 않는다

웹 화면은 처음 보는 인증서면 서버가 알린 SHA-256 지문과 SHA-1 썸프린트를 보이고, 사용자가 믿는다고 정한 뒤에만 그 지문을 넣어 다시 보내야 한다(SHALL).

#### Scenario: 빠른 카드로 더한다

- **WHEN** `/migrations/sources`의 카드에 호스트·사용자·비밀번호를 넣고 만든다
- **THEN** 첫 요청에는 `fingerprint`가 없고, 지문 둘이 카드 안에 보인다
- **AND** 믿는다는 상자를 켜지 않고 다시 누르면 요청을 보내지 않는다

#### Scenario: 지문을 받은 뒤 주소를 고친다

- **GIVEN** 카드가 `vc2.example.com:443`의 지문을 받아 보이고 있다
- **WHEN** 호스트나 포트를 고친다
- **THEN** 지문과 믿는다는 상자가 사라지고, 만들면 `fingerprint` 없이 보내 새 주소의 지문을 다시 묻는다

#### Scenario: 이름을 짓는다

- **WHEN** 카드에서 이름을 고치지 않고 호스트에 `vc2.example.com`을 넣는다
- **THEN** 이름은 `vc2`다(호스트가 IP면 `vcenter`)

#### Scenario: 만든 뒤

- **WHEN** 상자를 켜고 만들어 201을 받는다
- **THEN** 카드의 비밀번호 칸이 비고, 비밀번호는 브라우저 저장소와 질의 캐시에 없다

#### Scenario: 고치는 중에 인증서가 달라졌다

- **WHEN** 고치기 요청이 409 `fingerprint_mismatch`를 받는다
- **THEN** 새 지문을 보이는 확인 단계로 가고, 믿는다고 눌러야 새 지문을 넣어 다시 보낸다

### Requirement: 웹의 고치기는 바꾼 칸만 보낸다

웹 화면은 연결을 고칠 때 바꾼 칸만 보내고, 호스트·포트·사용자를 바꾸었는데 비밀번호가 비어 있으면 요청하지 않고 다시 넣으라고 알려야 한다(SHALL).

#### Scenario: 사용자를 바꾼다

- **WHEN** 사용자만 고치고 저장한다
- **THEN** 비밀번호를 다시 넣으라는 오류가 보이고 요청은 가지 않는다
- **AND** 비밀번호를 넣어 저장하면 본문은 `user`와 `password`뿐이다

#### Scenario: 다른 칸만 바꾼다

- **WHEN** 비밀번호를 비운 채 데이터센터만 고친다
- **THEN** 본문은 `datacenter_hint`뿐이고 저장된 비밀번호는 그대로다

### Requirement: 웹의 원본 화면은 관리자에게만 바꾸는 단추를 보인다

웹 화면 `/migrations/sources`는 연결마다 주소·종류와 판·지문·마지막 확인의 결과를 보이고, 더하기·고치기·다시 확인·지우기는 `cluster.admin`이 있는 사용자에게만 보여야 한다(SHALL).

#### Scenario: viewer가 연다

- **WHEN** `viewer`가 화면을 연다
- **THEN** 표는 보이고 더하기·고치기 단추와 줄의 메뉴는 없다

#### Scenario: 마지막 확인이 실패한 연결

- **GIVEN** `status.error`가 `connection refused`다
- **WHEN** 화면을 연다
- **THEN** 상태 칩은 실패이고 그 까닭이 함께 보인다

#### Scenario: 실패가 없는 연결의 상태 칩

- **GIVEN** `status.error`가 없다
- **WHEN** 화면을 연다
- **THEN** `status.restricted`가 참이면 읽기 전용이라는 경고, 아니고 `status.checked_at`이 있으면 연결됨, 없으면 확인 전이다

#### Scenario: 계획이 쓰는 연결을 지운다

- **WHEN** 지우기가 409 `source_in_use`를 받는다
- **THEN** 대화상자에 이전 계획을 먼저 지우라는 안내가 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 원본 연결은 루트의 권한으로 읽고 바꾸고 찾아본다 | `crates/orbivisor-api/src/authz_routes.rs`, `crates/orbivisor-api/src/vmware_sources.rs::list_sources` | `crates/orbivisor-api/tests/vmware_api.rs::permissions_and_hidden_objects` | 시험 |
| 옛 노드가 있으면 vSphere에 닿는 요청을 받지 않는다 | `crates/orbivisor-api/src/cluster.rs::require_feature`, `crates/orbivisor-api/src/vmware_sources.rs::create_source`, `crates/orbivisor-api/src/vmware_sources.rs::source_inventory` | `crates/orbivisor-api/tests/vmware_api.rs::old_nodes_make_vmware_routes_wait` | 시험 |
| 연결 칸은 정한 꼴이어야 한다 | `crates/orbivisor-types/src/vmware.rs::normalize`, `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-types/src/vmware.rs::source_normalizes_and_validates`, `crates/orbivisor-api/tests/vmware_api.rs::sources_check_the_fingerprint_hide_the_password_and_cache_sessions` | 시험 |
| 지문 없는 만들기는 서버의 지문만 알린다 | `crates/orbivisor-api/src/vmware_sources.rs::create_source`, `crates/orbivisor-api/src/vmware/http.rs::probe` | `crates/orbivisor-api/tests/vmware_api.rs::sources_check_the_fingerprint_hide_the_password_and_cache_sessions` | 시험 (실기 미확인) |
| 지문이 다른 서버에는 자격 증명을 보내지 않는다 | `crates/orbivisor-api/src/vmware/http.rs::connect`, `crates/orbivisor-api/src/vmware/http.rs::PinnedCert` | `crates/orbivisor-api/tests/vsphere.rs::a_wrong_fingerprint_never_sends_the_password` | 시험 (실기 미확인) |
| 만들기는 로그인에 성공해야 저장한다 | `crates/orbivisor-api/src/vmware_sources.rs::create_source`, `crates/orbivisor-api/src/vmware/client.rs::source_status` | `crates/orbivisor-api/tests/vmware_api.rs::sources_check_the_fingerprint_hide_the_password_and_cache_sessions` | 시험 (실기 미확인) |
| 비밀번호는 응답과 기록에 나가지 않는다 | `crates/orbivisor-api/src/vmware_sources.rs::view`, `crates/orbivisor-types/src/vmware.rs::redact_source_json`, `crates/orbivisor-types/src/vmware.rs::audit_summary`, `crates/orbivisor-types/src/history.rs::history_mask`, `crates/orbivisor-api/src/watch.rs` | `crates/orbivisor-api/tests/vmware_api.rs::sources_check_the_fingerprint_hide_the_password_and_cache_sessions`, `crates/orbivisor-api/tests/vmware_types.rs::vmware_source_events_hide_the_password`, `crates/orbivisor-types/src/vmware.rs::source_round_trips_and_hides_the_password`, `crates/orbivisor-cluster/src/state_machine.rs::labels_count_and_secrets_never_reach_history` | 시험 |
| 바꾸기는 준 칸만 바꾸고 로그인에 성공해야 저장한다 | `crates/orbivisor-api/src/vmware_sources.rs::patch_source` | `crates/orbivisor-api/tests/vmware_api.rs::sources_check_the_fingerprint_hide_the_password_and_cache_sessions` | 시험 |
| 주소나 사용자를 바꾸면 비밀번호를 다시 받는다 | `crates/orbivisor-api/src/vmware_sources.rs::patch_source` | `crates/orbivisor-api/tests/vmware_api.rs::changing_the_endpoint_needs_the_password_again` | 시험 |
| 바꾸기와 지우기는 본 revision을 지킨다 | `crates/orbivisor-api/src/vmware_sources.rs::patch_source`, `crates/orbivisor-api/src/vmware_sources.rs::delete_source`, `crates/orbivisor-api/src/resources.rs::if_match` | — | 코드 |
| VDDK 길의 썸프린트는 서버가 잰다 | `crates/orbivisor-api/src/vmware_sources.rs::vddk_transport`, `crates/orbivisor-api/src/vmware_sources.rs::patch_source` | — | 코드 (실기 미확인) |
| 이전 계획이 쓰는 연결은 지우지 않는다 | `crates/orbivisor-api/src/vmware_sources.rs::check_unused` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` | 시험 |
| 다시 확인은 새로 로그인한 결과를 상태에 적는다 | `crates/orbivisor-api/src/vmware_sources.rs::check_source` | — | 코드 (실기 미확인) |
| 원본의 실패는 까닭마다 정한 코드로 알린다 | `crates/orbivisor-api/src/vmware/mod.rs::from_fault`, `crates/orbivisor-api/src/vmware/mod.rs::api_error` | `crates/orbivisor-api/src/vmware/mod.rs::maps_fault_types`, `crates/orbivisor-api/src/vmware/mod.rs::maps_connection_errors_to_api_codes` | 시험 (실기 미확인) |
| 원본의 답은 정한 시간과 크기까지만 기다린다 | `crates/orbivisor-api/src/vmware/http.rs::connect`, `crates/orbivisor-api/src/vmware/http.rs::send`, `crates/orbivisor-api/src/vmware/client.rs::MAX_RESPONSE` | — | 코드 |
| 원본에는 요청을 받은 노드가 연결한다 | `crates/orbivisor-api/src/vmware_sources.rs::login_status`, `crates/orbivisor-api/src/vmware_sources.rs::source_inventory`, `crates/orbivisor-api/src/vmware_sources.rs::VsphereCache` | — | 코드 |
| 노드는 원본의 세션을 다시 쓰고 5분 쉬면 로그아웃한다 | `crates/orbivisor-api/src/vmware_sources.rs::VsphereCache`, `crates/orbivisor-api/src/vmware_sources.rs::SESSION_IDLE` | `crates/orbivisor-api/tests/vmware_api.rs::idle_sessions_are_logged_out`, `crates/orbivisor-api/tests/vmware_api.rs::sources_check_the_fingerprint_hide_the_password_and_cache_sessions` | 시험 |
| 끝난 세션은 한 번 다시 로그인한다 | `crates/orbivisor-api/src/vmware/client.rs::call` | `crates/orbivisor-api/tests/vsphere.rs::login_relogin_after_expiry_and_logout_on_drop` | 시험 (실기 미확인) |
| 인벤토리는 노드가 60초 담아 둔다 | `crates/orbivisor-api/src/vmware_sources.rs::VsphereCache`, `crates/orbivisor-api/src/vmware_sources.rs::INVENTORY_TTL` | `crates/orbivisor-api/tests/vmware_api.rs::sources_check_the_fingerprint_hide_the_password_and_cache_sessions` | 시험 |
| 바뀐 연결의 캐시는 쓰지 않는다 | `crates/orbivisor-api/src/vmware_sources.rs::VsphereCache` | — | 코드 |
| 인벤토리는 종류별 목록이고 경로로 나무를 잇는다 | `crates/orbivisor-api/src/vmware/inventory.rs::build`, `crates/orbivisor-api/src/vmware/client.rs::retrieve_view` | `crates/orbivisor-api/tests/vsphere.rs::inventory_is_paged_and_resolved_into_a_tree`, `crates/orbivisor-api/tests/vsphere.rs::large_inventory_of_two_thousand_vms`, `crates/orbivisor-api/src/vmware/inventory.rs::datacenters_in_folders_have_a_path` | 시험 (실기 미확인) |
| VM 요약은 부팅 차례의 디스크와 이름으로 푼 네트워크를 담는다 | `crates/orbivisor-api/src/vmware/inventory.rs::vm_from`, `crates/orbivisor-api/src/vmware/inventory.rs::nic_network` | `crates/orbivisor-api/src/vmware/inventory.rs::real_vcenter_vm_with_snapshots_and_two_controllers`, `crates/orbivisor-api/src/vmware/inventory.rs::builds_the_vcsim_inventory` | 시험 (실기 미확인) |
| 인벤토리는 이미 계획에 든 VM을 알린다 | `crates/orbivisor-api/src/vmware_sources.rs::migrating`, `crates/orbivisor-api/src/vmware_sources.rs::source_inventory` | `crates/orbivisor-api/tests/vmware_api.rs::migrations_are_planned_checked_started_and_cancelled` | 시험 |
| CLI는 지문을 확인하기 전에 비밀번호를 묻지 않는다 | `crates/orbivisorctl/src/vmware.rs::source`, `crates/orbivisorctl/src/vmware.rs::trust_error` | `crates/orbivisorctl/src/vmware.rs::add_reports_the_fingerprint_and_preflight_fails_when_blocked` | 시험 |
| CLI는 비밀번호를 인자로 받지 않는다 | `crates/orbivisorctl/src/vmware.rs::password`, `crates/orbivisorctl/src/vmware.rs::PasswordArgs` | — | 코드 |
| CLI의 원본 명령은 같은 API를 쓴다 | `crates/orbivisorctl/src/vmware.rs::source`, `crates/orbivisorctl/src/vmware.rs::source_row`, `crates/orbivisorctl/src/vmware.rs::vm_row` | — | 코드 |
| 웹은 지문을 믿는다고 하기 전에는 연결을 저장하지 않는다 | `web/src/remotes/create/vmwareSource.tsx::QuickVmwareSource`, `web/src/vmware/SourceDialog.tsx::SourceDialog` | `web/src/vmware/SourcesPage.test.tsx` | 시험 |
| 웹의 고치기는 바꾼 칸만 보낸다 | `web/src/vmware/SourceDialog.tsx::SourceDialog`, `web/src/vmware/SourceDialog.tsx::checkSourceForm` | `web/src/vmware/SourcesPage.test.tsx` | 시험 |
| 웹의 원본 화면은 관리자에게만 바꾸는 단추를 보인다 | `web/src/vmware/SourcesPage.tsx::SourcesPage` | `web/src/vmware/SourcesPage.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 72(설계 `docs/superpowers/specs/2026-11-25-vmware2-design.md` §6·§7·§8.1·§8.2·§13)가 원본 연결·세션과 인벤토리 캐시·CLI·화면을 만들었다. 같은 문서 §18의 스테이지 3이 본문의 `transport`를
  `vddk` 칸으로 바꾸고 캐시와 다시 확인을 정했고, 스테이지 4가 무료 ESXi 표시(`status.restricted`)를, 리뷰 1이 `password_required`를 더했다. 화면은 뒤에 `/migrations/sources`로 옮기고 더하기를 빠른
  카드로 바꾸었다(코드 주석의 계획 80과 만들기 개편 CX-8).
- **실기 미확인의 까닭**:
  - `docs/guide/backup.md`의 "vCenter 일괄 이전과 따뜻한 이전" 절("실제 vCenter에서 손으로 확인하기")이 실험실에 vCenter·ESXi가 없어 `vmware source add`·`check`·`browse`(종류·판과 폴더·클러스터·호스트·분산
    포트 그룹 이름)와 무료 ESXi의 거절을 가짜 vSphere와 vcsim으로만 시험했다고 적었다.
  - "VDDK 길의 썸프린트는 서버가 잰다"와 "끝난 세션은 한 번 다시 로그인한다"의 근거는 같은 절 끝의 "한계."(실제 vCenter·ESXi·VDDK에서 시험하지 않았다)와 설계
    `docs/superpowers/specs/2026-11-25-vmware2-design.md` §14의 "할 수 없는 것과 대신"(실제 VDDK는 배선만 본다)이다.
  - 바꾸기와 세션 다시 쓰기는 우리 쪽의 저장과 노드 캐시의 규칙이고 손 확인 목록에도 없어 붙이지 않았다. 우리 쪽 검사·권한·화면도 같다.
- **문서와 코드의 차이**:
  - 설계 §6과 API의 `datacenter_hint` 설명 — 데이터센터 이름의 힌트다(`crates/orbivisor-types/src/vmware.rs`의 주석은 없으면 인벤토리에서 찾는다고 덧붙인다) — 저장하고 보여 주기만 하고 읽는 코드가 없다. 늘 인벤토리의
    데이터센터를 쓴다.
  - 설계 §7.1 — 다시 쓰는 연결은 둘까지 — 코드는 쉬는 연결을 넷까지, 30초 동안 둔다(`crates/orbivisor-api/src/vmware/http.rs`).
  - 설계 §13 — 원본을 볼 권한이 없으면 "목록에 없음" — 원본은 루트 종류라 목록 요청 자체를 거절한다.
  - 설계 §6 — `status.version`이 `about.version`과 빌드를 함께 담는다 — 코드는 `version`과 `build`를 나누어 담는다.
  - `GET /vmware-sources/{key}/inventory`의 API 설명과 설계 §8.2 — 응답에 비밀이 없다 — 연결의 자격 증명은 없지만 VM의 설명(`annotation`)을 원문 그대로 담는다(아래 남은 의문).
  - 설계 §7.1 — 한도는 요청마다 60초다 — 코드는 응답 머리에 60초, 본문 조각마다 다시 60초라 요청 하나의 전체 시간에는 한도가 없다(`crates/orbivisor-api/src/vmware/http.rs::next_data`).
  - 설계 §7.3 — 인벤토리의 칸은 `clusters`이고 종류마다 한 번씩 읽으며 VM의 `snapshots`는 개수와 우리 것인지다 — 코드는 `computes`(단독 호스트도 담고 `cluster`로 가른다)이고 모든 종류를 보기 하나로 읽으며,
    스냅샷은 전체 목록이고 우리 것인지는 알리지 않는다(`crates/orbivisor-api/src/vmware/inventory.rs::Inventory`).
  - `VmwareSourceStatus.instance_uuid`의 설명(API 문서에 나간다) — 같은 vCenter인지 본다 — 이 값을 견주는 코드가 없다. 쓰는 계획이 있는 연결을 다른 vCenter로 돌려도 이 API는 알리지 않는다
    (`crates/orbivisor-types/src/vmware.rs::VmwareSourceStatus`).
  - `docs/guide/access.md`의 "VMware 이전과 내보내기" — 지문이 틀리면 비밀번호를 보내기 전에 끊는다 — 노드가 직접 여는 연결만 그렇다. VDDK 길의 디스크 읽기는 nbdkit이 따로 연결하고, 노드는 저장한
    SHA-256 지문을 넘기지도 비교하지도 않은 채 비밀번호와 저장한 SHA-1 썸프린트를 넘긴다. 확인을 끄는 인자는 없고, 썸프린트로 확인하는 일은 VDDK의 몫이다(설계 §4가 썸프린트는 SHA-1이라고 밝혔다). 썸프린트는
    저장할 때 SHA-256이 맞는 인증서에서 잰 값이다(`crates/orbivisor-api/src/vmware/reader.rs::vddk_args`, `crates/orbivisor-api/src/tasks/vmware.rs::open_readers`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 원본 연결은 루트의 권한으로 읽고 바꾸고 찾아본다: 바꾸기·지우기·다시 확인의 403(경로표로 확인).
  - 옛 노드가 있으면 vSphere에 닿는 요청을 받지 않는다: 바꾸기와 다시 확인, "보기와 지우기".
  - 연결 칸은 정한 꼴이어야 한다: "틀린 이름". 요청으로 400 `invalid_vmware_source`를 보는 시험은 호스트 `a/b`뿐이고 나머지는 타입의 단위 시험이다.
  - 지문 없는 만들기는 서버의 지문만 알린다: "닿지 않는 주소"(로그인 길의 같은 오류만 시험이 있다), "VDDK 디렉터리가 틀렸다".
  - 지문이 다른 서버에는 자격 증명을 보내지 않는다: "CA와 이름은 보지 않는다"(시험 서버가 스스로 서명한 인증서를 쓰지만 따로 단언하지 않는다).
  - 만들기는 로그인에 성공해야 저장한다: "같은 이름", "레이블을 준다", "같은 서버를 다른 이름으로"(독점 값이 없다는 단위 시험만 있다)와 실패한 뒤 저장되지 않은 것의 직접 확인. "단독 ESXi"는 세션 시험(`standalone_esxi_reads_with_the_session_and_free_esxi_refuses_writes`)이 본다.
  - 비밀번호는 응답과 기록에 나가지 않는다: 실제 감사 줄(설명의 꼴은 단위 시험이 본다), "로그인에 실패한 요청의 감사 설명", "비밀번호를 바꾸는 길".
  - 바꾸기는 준 칸만 바꾸고 로그인에 성공해야 저장한다: `null`로 지우기, "쓰는 이전 계획이 있다", "바꿀 수 없는 칸", "빈 바꾸기".
  - 이전 계획이 쓰는 연결은 지우지 않는다: "끝난 계획도 센다", "계획이 있다"의 메시지에 든 계획 이름(시험은 코드만 본다).
  - 인벤토리는 노드가 60초 담아 둔다: "읽기가 실패했다". 60초가 지나 다시 읽는 것도 직접 보는 시험이 없다.
  - 인벤토리는 종류별 목록이고 경로로 나무를 잇는다: "템플릿과 FT VM".
  - VM 요약은 부팅 차례의 디스크와 이름으로 푼 네트워크를 담는다: `dvs:<키>`.
  - 인벤토리는 이미 계획에 든 VM을 알린다: 다른 원본의 계획에 든 VM, "루트의 `vm.create`만 받은 사용자"(권한을 품는 규칙은 `effective-permissions`가 본다).
  - CLI는 지문을 확인하기 전에 비밀번호를 묻지 않는다: "바꾸거나 다시 확인할 때 지문이 다르다".
  - 웹은 지문을 믿는다고 하기 전에는 연결을 저장하지 않는다: "고치는 중에 인증서가 달라졌다", "지문을 받은 뒤 주소를 고친다", IP에서 짓는 이름.
  - 웹의 원본 화면은 관리자에게만 바꾸는 단추를 보인다: "실패가 없는 연결의 상태 칩"의 읽기 전용과 확인 전.
- **다루지 않는 것**:
  - 이전 계획 만들기, 기능 `vmware-migrate`의 정의 — `vmware-migration`. 미리 확인 — `vmware-preflight`
  - 동기화와 디스크 읽기(`/folder`, vCenter가 알린 인증서로 고정하는 ESXi 호스트 직접 읽기, 호스트 티켓, VDDK로 비밀번호를 넘기는 길), 무료 ESXi를 만났을 때 연결에 표시를 적는 Task — `vmware-sync`
  - 전환·되돌리기·마무리 — `vmware-cutover`
  - 연결을 저장하지 않는 ESXi 한 대 가져오기와 OVA(같은 지문 고정 코드를 쓴다) — `vm-import`
  - watch의 공통 규칙과 종류마다 필요한 권한 — `watch-stream`, 감사 줄의 공통 규칙 — `audit-recording`, 권한 계산 — `permissions`·`effective-permissions`
  - 설정 이력의 보기와 되돌리기 — `config-history`(여기서는 비밀번호 자리만 적었다), 비밀번호를 담은 클러스터 상태의 백업 — `state-backup`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 다시 확인이나 바꾸기에 성공하면 무료 ESXi 표시가 지워진다. 지금 동작 — 동기화가 `RestrictedVersion`을 만나 적은 `status.restricted`를, 로그인에 성공한 상태가 늘 거짓으로 덮는다. 그 뒤 미리 확인은
    따뜻한 이전을 막지 않고 화면은 연결됨으로 보인다(다음 동기화가 다시 실패하며 적는다). 의심하는 까닭 — 로그인만으로는 무료 ESXi인지 알 수 없다고 설계 §18이 적었고, 실패한 확인은 이 값을 지킨다. 앵커 —
    `crates/orbivisor-api/src/vmware/client.rs::source_status`, `crates/orbivisor-api/src/vmware_sources.rs::check_source`, `crates/orbivisor-api/src/tasks/vmware.rs::mark_restricted`.
  - 의문: 지문만 바꾸면 저장한 비밀번호를 다시 받지 않는다. 지금 동작 — 바꾸기에 `fingerprint`만 있으면 `password` 없이 받아, 같은 주소에서 새 지문을 내미는 서버에 저장한 비밀번호로 로그인한다. 의심하는 까닭 — 이
    검사의 주석은 다른 서버로 비밀번호가 가지 않게 하려는 것이라고 하고, 같은 종류의 `remotes`는 지문이 바뀌면 토큰을 다시 받는다. 다만 설계 §18과 안내서는
    호스트·포트·사용자만 들어 범위를 그렇게 정한 것으로도 읽힌다. 앵커 —
    `crates/orbivisor-api/src/vmware_sources.rs::patch_source`.
  - 결함 의심: 지우기와 계획 만들기가 겹치면 없는 연결을 가리키는 계획이 남을 수 있다. 지금 동작 — 지우기는 쓰는 계획이 없는지 본 뒤 따로 지우고, 계획 만들기는 연결을 읽은 뒤 원본의 인벤토리를 읽고 나서 저장하면서 연결이
    아직 있는지 다시 보지 않는다. 그런 계획에서 원본을 읽는 요청(미리 확인·시작·VM 더하기·전환 등)은 409 `source_missing`이다. 의심하는 까닭 — `source_in_use`가 막으려는 상태가 그대로 생긴다. 앵커 —
    `crates/orbivisor-api/src/vmware_sources.rs::delete_source`, `crates/orbivisor-api/src/vmware_migrations.rs::create_migration`.
  - 결함 의심: 로그인하는 사이에 상태만 바뀌어도 바꾸기가 412로 끝난다. 지금 동작 — 바꾸기는 로그인 전에 읽은 `revision`으로 저장하고 상태 쓰기도 `revision`을 올린다. 그 사이 다시 확인이나 무료 ESXi 표시가 상태를 적으면
    `If-Match`가 없어도 412 `revision_mismatch`다. 의심하는 까닭 — `remotes`는 상태만 바뀐 때를 가려 새 `revision`에 쓴다. 앵커 — `crates/orbivisor-api/src/vmware_sources.rs::patch_source`.
  - 결함 의심: 만들기와 다시 확인의 응답이 낡은 `revision`을 준다. 지금 동작 — 만들기는 저장이 돌려준 값을 버려 201의 `revision`이 0이고, 다시 확인은 상태를 쓰기 전의 `revision`을 준다. 그 값을 `If-Match`로
    쓰면 412 `revision_mismatch`다. 의심하는 까닭 — `remotes`·`backup-stores` 등은 저장이 돌려준 값을 넣고 이 API의 바꾸기는 다시 읽어 준다. 앵커 — `crates/orbivisor-api/src/vmware_sources.rs::create_source`,
    `crates/orbivisor-api/src/vmware_sources.rs::check_source`.
  - 결함 의심: 다시 확인이 그 사이 바뀐 연결의 상태를 덮는다. 지금 동작 — 시작할 때 읽은 스펙으로 로그인하고 `revision`을 보지 않고 상태를 쓴다. 그 사이 다른 바꾸기가 저장되면 새 연결에 옛 주소의 실패나 종류·판이 남는다.
    의심하는 까닭 — 바로 이 덮어쓰기를 막는 `update_status_checked`가 따로 있다. 앵커 — `crates/orbivisor-api/src/vmware_sources.rs::check_source`.
  - 결함 의심: 인벤토리 읽기에 전체 한도가 없다. 지금 동작 — 한도는 응답 하나(64 MiB)와 조각 하나(60초)뿐이고 쪽 수·객체 수·전체 시간에는 없다. 원본이 다음 쪽이 있다고 계속 알리면 요청이 끝나지 않고 노드의 메모리가
    는다. 겹친 읽기를 하나로 합치지도 않는다. 의심하는 까닭 — 설계 §7.1의 한도는 멈춘 서버가 요청을 붙잡지 못하게 하려는 것이다. 앵커 — `crates/orbivisor-api/src/vmware/client.rs::retrieve_view`,
    `crates/orbivisor-api/src/vmware_sources.rs::VsphereCache`.
  - 결함 의심: 깊이 겹친 XML 응답에 깊이 한도가 없다. 지금 동작 — SOAP 응답을 재귀 함수로 옮기고 DTD만 막는다. 지문을 믿은 원본이 지나치게 깊은 응답을 주면 노드 데몬이 스택 넘침으로 끝날 수 있다. 넘치는 깊이는 재지
    않았다. 의심하는 까닭 — 크기만 재고 깊이는 재지 않는다. 앵커 — `crates/orbivisor-api/src/vmware/soap.rs::parse_reply`.
  - 결함 의심: 빠른 카드가 옛 지문에서 벗어나지 못한다. 지금 동작 — 지문을 믿은 뒤 만들기 전에 서버 인증서가 바뀌면 409 `fingerprint_mismatch`가 오는데, 카드는 새 지문을 보이지 않고 같은 `호스트:포트`에는 옛 지문만
    다시 보낸다. 의심하는 까닭 — 고치기 대화상자는 연결 칸으로 돌아가 새 지문을 다시 묻는다. 앵커 — `web/src/remotes/create/vmwareSource.tsx::QuickVmwareSource`.
  - 결함 의심: vApp 안의 VM은 경로와 데이터센터가 빠질 수 있다. 지금 동작 — 나무를 `parent`로만 잇고 보기의 종류에 vApp이 없다. 원본이 vApp에 든 VM의 `parent`를 비우면 `path`는 이름뿐이고 `folder`·`datacenter`가
    없다. 의심하는 까닭 — 경로로 거르기에서 빠지고, 데이터센터가 있어야 하는 `/folder` 읽기는 실패한다. 실제 vSphere가 비우는지는 확인하지 못했다. 앵커 — `crates/orbivisor-api/src/vmware/inventory.rs::build`.
  - 결함 의심: `vmware source check`의 지문 오류가 없는 옵션을 권한다. 지금 동작 — 지문이 다르면 `--fingerprint`로 다시 부르라고 하지만 `check`에는 그 옵션이 없다(`vmware source set`에 있다). 의심하는 까닭 — `add`의
    오류 글을 함께 쓴다. 앵커 — `crates/orbivisorctl/src/vmware.rs::trust_error`.
  - 의문: 원본 주소의 범위를 막지 않는다. 지금 동작 — 호스트가 루프백·링크 로컬·사설망이어도 요청을 받은 노드가 그 주소와 포트로 연결한다. 주소를 정하는 만들기·바꾸기와 다시 확인은 루트의 `cluster.admin`이 있어야 하고,
    인벤토리는 루트의 `vm.create`로 저장된 주소에만 닿는다. 요청한 사람에게는 인증서 지문 둘, 연결 오류의 글, HTTP 상태 번호, XML 해석 오류의 글, vSphere 결함의 글이 돌아가고, 응답 본문은 vSphere 꼴일 때만
    인벤토리로 돌아간다. 리다이렉트는 따르지 않는다. 까닭 — URL에서 받기는 같은 대역을 기본으로 막는다(`volume-import`). vCenter는 보통 사설망에 있어 그대로 옮길 규칙은 아니고, 의도를 적은 글은 안내서와 설계에서
    찾지 못했다. 앵커 — `crates/orbivisor-types/src/vmware.rs::normalize`, `crates/orbivisor-api/src/vmware/http.rs::connect`.
  - 의문: 원본이 준 오류 글을 길이 제한 없이 그대로 쓴다. 다시 확인이 실패하면 vSphere 결함의 글이 `status.error`로 클러스터 상태에 저장되고 `cluster.read`가 있는 사용자의 응답과 watch에 나간다. 인벤토리 읽기의 오류
    글은 `vm.create` 사용자에게도 간다. 우리 코드가 그 글에 비밀번호를 넣지는 않지만 원본이 담아 보내는 것은 거르지 않는다(감사에 싣는 같은 꼴은 대장 Q-899). 앵커 —
    `crates/orbivisor-api/src/vmware_sources.rs::check_source`, `crates/orbivisor-api/src/vmware/mod.rs::VsphereError`.
  - 의문: 인벤토리의 자유 글이 루트의 `vm.create`만 있으면 보인다. VM의 `annotation`과 스냅샷의 `description`을 원문 그대로 담아, 원본 운영자가 거기 자격 증명을 적어 두었으면 함께 보인다. `extraConfig`는 디스크
    차례를 정하는 데만 쓰고 내지 않는다. 앵커 — `crates/orbivisor-api/src/vmware/inventory.rs::InvVm`, `crates/orbivisor-api/src/vmware/inventory.rs::InvSnapshot`.
  - 의문: 원본이 알려 주지 않은 속성은 기본값으로 채워 구별되지 않는다. 원본 계정의 권한이 모자라 VM의 설정이 빠지면 CPU 1, 메모리 0, `otherGuest`, BIOS로 보이고 경고가 없다. 까닭 — 읽지 못한 값과 실제 값을 가릴 칸이
    응답에 없다. 실제 vSphere가 무엇을 빼는지는 확인하지 못했다. 앵커 — `crates/orbivisor-api/src/vmware/inventory.rs::vm_from`.
  - 의문: CLI 표가 원본의 글을 거르지 않고 찍는다. VM 이름·경로와 `status.error`에 줄바꿈이나 터미널이 해석하는 글자가 있으면 표가 깨질 수 있다. 앵커 — `crates/orbivisorctl/src/output.rs::table`.
  - 본문 칸의 타입이 틀린 400의 글에 그 값이 실릴 수 있는 것은 대장 Q-937(모든 API가 쓰는 추출기)과 같은 뿌리다. 이 API에서는 비밀번호를 숫자나 참·거짓으로 보냈을 때다.
  - 비밀번호는 클러스터 상태에 암호화하지 않고 저장된다. 안내서 `docs/guide/backup.md`의 원격 클러스터 절이 한계로 밝힌 것이라 의심으로 두지 않았다.
  - 거절의 차례: 바꾸기의 `If-Match`는 로그인한 뒤 저장할 때 견주므로 로그인이 실패하면 412가 아니라 그 오류이고, 지우기는 409 `source_in_use`가 412보다 먼저다.
  - 이전 항목을 읽을 수 없으면 `migrating`을 비우는 가지가 코드에 있지만, 인벤토리를 부를 수 있는 사용자는 늘 `system.read`가 있는 것으로 세므로 내장 권한 확인에서는 닿지 않는다.
  - 연결 수에는 상한이 없다. 비밀번호의 환경 변수는 옛 이름(`OPL_` 머리)도 읽고 경고한다(`version-compat`).
  - 바꾸기는 스펙과 상태를 따로 쓴다. 스펙을 저장한 뒤 상태 쓰기가 실패하면 오류로 답하지만 새 스펙은 남고, 요청을 받은 노드의 캐시는 스펙이 달라 저절로 쓰이지 않는다.
  - `status.error`는 다시 확인이나 바꾸기가 성공할 때만 지워진다. 그 사이 인벤토리 읽기나 동기화가 성공해도 화면에는 실패로 남는다.
  - CLI로는 `datacenter_hint`를 지울 수 없다(`null`을 보내는 옵션이 없다). `vmware source add`·`set`·`check`·`delete`는 `-o json`을 주어도 글 한 줄로 답한다.
