# node-fencing

> 기준 main `834cb920` (2026-12-28) · 도메인 placement · 계보 계획 51, 82, 93, 117, 154, 177 · 안내서 `docs/guide/ha.md#ha-vm과-자기-강제-차단`

## Purpose

장애 노드 강제 차단은 리더가 응답하지 않는 노드의 전원을 BMC(IPMI·Redfish), 관리자 명령 또는 PDU 콘센트로 끄고, 꺼진 것을 확인해 HA 복구(`ha-recovery`)가 그
노드의 HA VM을 watchdog 기다림 없이 옮길 수 있게 한다. 관리자가 노드마다 끄는 방법을 API·CLI·웹으로 두고, 끄지 않고 전원만 읽어 방법이 닿는지 확인한다.
리더는 같은 방법으로 오프라인 노드의 전원을 읽어 경보에도 쓴다.

## Requirements

### Requirement: 노드마다 끄는 방법을 한 벌 둔다

API는 `PUT /nodes/{key}/fence`를 받으면 그 노드의 끄는 방법 1~4개를 적은 차례 그대로 통째로 바꾸어 종류 `node-fence`의 리소스 하나(id와
이름이 노드와 같다)로 저장해야 한다(SHALL).

#### Scenario: 두고 읽기

- **GIVEN** 강제 차단 설정이 없는 노드 `node2`
- **WHEN** `ipmi`, `redfish`, `command` 방법을 하나씩 담아 `PUT /nodes/node2/fence`를 부른다
- **THEN** 200이고 답의 `node`는 `node2`, `methods`는 보낸 차례의 셋이다
- **AND** 노드 id로 부른 `GET /nodes/{key}/fence`가 같은 답을 준다

#### Scenario: 기본값

- **WHEN** `ipmi` 방법에 `address`와 `user`만 준다
- **THEN** `port`는 623, `lanplus`는 `true`다
- **AND** `redfish` 방법의 `insecure`는 주지 않으면 `false`다

#### Scenario: 설정이 없다

- **WHEN** 설정이 없는 노드에 `GET /nodes/{key}/fence`나 `DELETE /nodes/{key}/fence`를 부른다
- **THEN** 404 `not_found`다

#### Scenario: 지우기

- **WHEN** 설정이 있는 노드에 `DELETE /nodes/{key}/fence`를 부른다
- **THEN** 204이고 저장된 설정이 없어진다

#### Scenario: 같은 내용을 다시 저장한다

- **GIVEN** `revision`이 7인 저장된 설정
- **WHEN** `If-Match` 없이 같은 내용으로 `PUT /nodes/{key}/fence`를 부른다
- **THEN** 200이고 `revision`은 7 그대로다

### Requirement: 방법의 형식을 저장하기 전에 본다

API는 방법이 0개이거나 4개를 넘거나, 모르는 종류·칸이 있거나, 방법의 칸이 형식에 맞지 않으면 400 `invalid_request`로 거절한다.
PDU는 노드에 연결된 모든 콘센트와 설정이 일치하고 쓰기 계정이 있을 때만 허용한다. 사용 중인 연결과 PDU 주소의 변경을 거절해야 한다(SHALL).

#### Scenario: 두 전원 중 하나만 지정

- **GIVEN** 노드에 서로 다른 PDU의 콘센트 두 개가 연결되어 있다
- **WHEN** `PUT /nodes/{key}/fence`에 하나만 적거나 한쪽에 쓰기 계정이 없다
- **THEN** 400이다. 두 개를 모두 지정하고 쓰기 계정을 갖추면 200이다

#### Scenario: 차단 설정을 둔 채 교체

- **WHEN** 노드의 콘센트 매핑을 바꾸거나 강제 차단이 쓰는 PDU의 주소를 바꾼다
- **THEN** 각각 409 `outlets_in_fencing`과 409 `pdu_in_fencing`이다. 매핑을 그대로 둔 다른 하드웨어 설정은 바꿀 수 있다

#### Scenario: 개수

- **WHEN** `{"methods": []}`나 방법 다섯 개를 보낸다
- **THEN** 400이고 메시지는 `give 1-4 fencing methods`다

#### Scenario: Redfish 주소

- **WHEN** `redfish`의 `url`이 `http://`·`https://`로 시작하지 않거나, 사용자 정보(`@`)를 담거나, 경로·쿼리·조각을 담는다
- **THEN** 400이다
- **AND** `https://bmc:8443/`처럼 끝의 `/` 하나는 받는다

#### Scenario: 시스템 id

- **WHEN** `system_id`가 `.`이나 `..`이거나 영문자·숫자·`.`·`_`·`-` 밖의 글자를 담는다
- **THEN** 400이다

#### Scenario: 빈 칸과 공백

- **WHEN** `ipmi`의 `address`·`user`나 `redfish`의 `user`가 비었거나 공백을 담는다, `ipmi`의 `port`가 0이다, 또는 `command`의
  `off`·`status`·`on`이 공백뿐이다
- **THEN** 400이고 메시지에 1부터 센 방법 번호가 있다

### Requirement: 비밀번호는 저장되어 있는지만 보인다

API는 강제 차단 설정을 답할 때 BMC 비밀번호를 빼고 `has_password`만 넣어야 한다(SHALL).

#### Scenario: 저장한 뒤의 답

- **WHEN** `ipmi`와 `redfish` 방법에 `<비밀번호>`를 넣어 저장한다
- **THEN** 두 방법의 `has_password`는 `true`이고 답 어디에도 `<비밀번호>`가 없다

#### Scenario: 로그에 찍는 꼴

- **WHEN** 노드가 비밀번호가 든 방법을 디버그 글로 찍는다
- **THEN** 비밀번호 자리는 `***`다

#### Scenario: watch

- **WHEN** 관리자가 종류 `node-fence`의 watch를 연다
- **THEN** 400 `invalid_request`다(watch로 내보내는 종류가 아니다)

#### Scenario: 감사 기록

- **WHEN** 강제 차단 설정을 저장하거나 지운다
- **THEN** 감사 기록에는 요청한 사용자와 메서드·경로·상태가 남고, 요청 본문은 없으며 `detail`에 방법의 내용을 적지 않는다

#### Scenario: 명령의 글

- **WHEN** `command` 방법이 있는 설정을 읽는다
- **THEN** `off`·`status`·`on`의 글은 가리지 않고 그대로 보인다

#### Scenario: 저장한 비밀번호를 아직 열 수 없다

- **WHEN** IPMI나 Redfish에 쓸 비밀번호가 빈 문자열로 전달된다
- **THEN** 저장된 비밀번호를 열 키가 없다는 오류를 돌려주고 빈 값으로 접속을 시도하지 않는다
- **AND** 비밀번호 필드 자체가 없는 경우에는 이 검사를 통과한다

### Requirement: 뺀 비밀번호는 같은 BMC일 때만 이어 쓴다

API는 `password`를 뺀 방법에 저장된 비밀번호를 보낼 곳이 같을 때만(IPMI는 `address`·`port`·`user`, Redfish는 `url`·`user`·`ca_pem`·`insecure`가
모두 같음) 이어 써야 한다(SHALL).

#### Scenario: 차례를 바꿔 저장한다

- **GIVEN** 저장된 `redfish` 방법에 비밀번호가 있다
- **WHEN** 같은 `url`·`user`의 방법을 다른 자리에 두고 `password` 없이 저장한다
- **THEN** 200이고 저장된 비밀번호가 그대로다

#### Scenario: 보낼 곳을 바꾼다

- **GIVEN** 첫 자리의 `redfish` 방법에 비밀번호가 저장되어 있다
- **WHEN** 같은 자리에서 `url`이나 `user`, `insecure`를 바꾸고 `password` 없이 저장한다
- **THEN** 400이고 메시지에 `password must be given again`이 있다

#### Scenario: 공백과 줄 끝만 다르다

- **GIVEN** 저장된 `redfish` 방법에 비밀번호와 `ca_pem`이 있다
- **WHEN** `url`의 앞뒤에 공백이 있고 `ca_pem`의 줄 끝이 CRLF인 것만 다른 방법을 `password` 없이 저장한다
- **THEN** 앞뒤 공백을 떼고 줄 끝을 LF로 바꾼 뒤 견주므로 200이고 저장된 비밀번호가 그대로다

#### Scenario: 비밀번호를 지운다

- **WHEN** `password`에 빈 글을 준다
- **THEN** 저장된 비밀번호가 지워지고 `has_password`는 `false`다

### Requirement: 강제 차단은 클러스터 관리자만 다룬다

API는 `GET /nodes/{key}/fence`, `PUT /nodes/{key}/fence`, `DELETE /nodes/{key}/fence`, `POST /nodes/{key}/fence-test`에 모두 루트의
`cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 운영자와 보기 전용 사용자

- **WHEN** 역할이 `operator`나 `viewer`인 사용자가 넷 가운데 하나를 부른다
- **THEN** 403이다

### Requirement: 위트니스에는 강제 차단을 두지 않는다

API는 위트니스 노드의 강제 차단을 두려는 요청을 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 위트니스에 저장

- **WHEN** 위트니스 `witness`에 `PUT /nodes/witness/fence`를 부른다
- **THEN** 400이고 메시지에 `witness`가 있다

### Requirement: 옛 노드가 남아 있으면 설정을 쓰지 않는다

API는 기능 `fast-ha`를 알리지 않은 노드가 하나라도 있으면 강제 차단을 두거나 지우는 요청을, `dpm`을 알리지 않은 노드가 하나라도 있으면
`on`이 든 `command` 방법을, `pdu-fence`를 알리지 않은 노드가 하나라도 있으면 `pdu` 방법을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판

- **WHEN** `pdu-fence`를 알리지 않는 노드가 남아 있을 때 `pdu` 방법을 넣는다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: fast-ha를 모르는 노드

- **GIVEN** `fast-ha`를 알리지 않은 노드 `old`가 있다
- **WHEN** 다른 노드 `node1`에 강제 차단을 둔다
- **THEN** 409 `cluster_upgrading`이고 메시지에 `old`가 있으며 아무것도 저장하지 않는다

#### Scenario: 켜기 명령

- **GIVEN** 모든 노드가 `fast-ha`를 알리지만 `dpm`을 알리지 않은 노드가 있다
- **WHEN** `on`이 든 `command` 방법을 저장한다
- **THEN** 409 `cluster_upgrading`이고, `on`이 없는 같은 방법은 200이다

### Requirement: 저장된 설정은 읽은 판에서만 바꾼다

API는 저장된 설정을 다른 내용으로 바꾸거나 지우는 요청의 `If-Match`가 그 설정의 지금 `revision`과 다르면 412로 거절해야 한다(SHALL).

#### Scenario: 그 사이 바뀌었다

- **GIVEN** 저장된 설정의 `revision`이 읽은 뒤 올라갔다
- **WHEN** 읽은 때의 값을 `If-Match`로 넣어 다른 내용을 저장하거나 지운다
- **THEN** 412이고 설정은 그대로다

#### Scenario: 틀린 머리글

- **WHEN** `If-Match`에 숫자가 아닌 글을 준다
- **THEN** 400 `invalid_request`다

### Requirement: 끄기는 꺼진 것을 확인해야 끝난다

노드는 다른 노드를 끌 때 방법을 적힌 차례로 하나씩 해 보고, 끄기를 요청한 뒤 1초씩 쉬며 전원을 거듭 읽어 꺼짐을 확인한 첫 방법에서 멈추되, 끄기
요청이 끝나고 15초가 지나면 새 읽기를 시작하지 않고 다음 방법으로 가야 한다(SHALL).

#### Scenario: 앞 방법이 실패한다

- **GIVEN** 방법이 `ipmi`, `command` 차례이고 `ipmitool`이 실패한다
- **WHEN** 리더가 노드를 끈다
- **THEN** `command`로 끄고, 꺼짐을 확인한 방법은 `command`다

#### Scenario: 끄기는 받았지만 전원이 켜져 있다

- **WHEN** 끄기 요청은 성공했지만 읽을 때마다 전원이 켜져 있다
- **THEN** 그 방법은 `power off not confirmed within 15s (power is on)`으로 실패하고 다음 방법으로 간다

#### Scenario: 전원 읽기가 느리다

- **GIVEN** BMC가 전원 읽기 하나에 10초를 쓴다
- **WHEN** 끄기 요청이 끝난 뒤 첫 읽기(0~10초)는 켜짐, 둘째 읽기(11~21초)는 꺼짐이다
- **THEN** 15초 전에 시작한 둘째 읽기의 답을 기다려 꺼진 것으로 본다

#### Scenario: 이미 꺼진 노드

- **GIVEN** 전원이 이미 꺼져 BMC가 끄기 요청에 409를 준다
- **WHEN** 그 방법의 끄기 요청이 실패한다
- **THEN** 전원을 한 번 읽어 꺼져 있으면 그 방법으로 꺼진 것으로 본다
- **AND** 켜져 있으면 끄기 요청의 오류로 실패하고 다음 방법으로 간다

### Requirement: BMC·명령 호출 하나는 15초까지만 기다린다

노드는 강제 차단의 끄기·켜기·전원 읽기 호출 하나를 15초까지만 기다리고, 넘으면 실패로 하며 명령이면 그 프로세스 그룹을 모두 끝내야
한다(SHALL).

#### Scenario: 끝나지 않는 명령

- **WHEN** 끄기 명령이 자식 프로세스를 띄운 채 제한 시간을 넘긴다
- **THEN** 오류는 `timed out after 15s`이고 자식 프로세스까지 끝난다

#### Scenario: 느린 BMC

- **WHEN** Redfish BMC가 제한 시간 안에 답하지 않는다
- **THEN** 시간 초과 오류로 실패한다

### Requirement: IPMI 방법은 비밀번호를 인자에 넣지 않는다

노드는 `ipmi` 방법을 `ipmitool`의 `chassis power off`·`chassis power status`로 실행하고, 비밀번호는 명령 인자가 아니라 환경 변수
`IPMI_PASSWORD`로만 넘겨야 한다(SHALL).

#### Scenario: 끄고 읽기

- **GIVEN** `address`가 `10.9.9.9`, `lanplus`가 `true`이고 비밀번호가 저장되어 있다
- **WHEN** 노드가 그 방법으로 끈다
- **THEN** 인자는 `-I lanplus -H 10.9.9.9 -p 623 -U admin -E chassis power off`다
- **AND** 전원 읽기의 출력에 `Chassis Power is off`가 있으면 꺼짐, `Chassis Power is on`이 있으면 켜짐, 둘 다 없으면 모름이다

#### Scenario: 비밀번호가 없다

- **WHEN** 비밀번호가 없는 방법을 쓴다
- **THEN** 인자에 `-E`가 없고 `IPMI_PASSWORD`도 넘기지 않는다

#### Scenario: 실행 파일

- **GIVEN** 노드 설정에 `[ha] ipmitool = "/opt/ipmi/bin/ipmitool"`이 있다
- **WHEN** 그 노드가 `ipmi` 방법을 쓴다
- **THEN** 그 경로의 파일을 부른다(적지 않으면 `PATH`의 `ipmitool`이다)

### Requirement: Redfish 방법은 시스템 하나를 강제로 끈다

노드는 `redfish` 방법을 시스템의 `ComputerSystem.Reset`에 `ForceOff`를 보내 끄고 `PowerState`로 전원을 읽되, `system_id`가 없으면 BMC의
시스템이 하나일 때만 그것을 써야 한다(SHALL).

#### Scenario: 시스템이 하나다

- **GIVEN** BMC의 `/redfish/v1/Systems`에 시스템이 `1` 하나다
- **WHEN** `system_id` 없이 끈다
- **THEN** `/redfish/v1/Systems/1/Actions/ComputerSystem.Reset`에 `{"ResetType": "ForceOff"}`를 보내고, `PowerState`가 `Off`면 꺼짐이다

#### Scenario: 시스템이 여럿이다

- **GIVEN** BMC에 시스템이 둘 있다
- **WHEN** `system_id` 없이 끈다
- **THEN** 아무것도 끄지 않고 `the BMC lists 2 systems; set system_id`로 실패한다

#### Scenario: 꺼지는 중이다

- **WHEN** `PowerState`가 `On`, `PoweringOn`, `PoweringOff`, `Paused` 가운데 하나다
- **THEN** 켜짐으로 읽는다(꺼지는 중은 아직 꺼짐이 아니다)
- **AND** `Off`도 이 넷도 아닌 값이거나 칸이 없으면 모름이다

#### Scenario: 읽을 수 없는 답

- **WHEN** 답의 본문이 1 MiB를 넘거나, 전원을 읽는 답이 JSON이 아니다
- **THEN** 그 읽기는 실패다

### Requirement: Redfish 자격 증명은 적은 BMC에만 보낸다

노드는 Redfish 요청에서 리다이렉트와 프록시 환경 변수를 따르지 않고, BMC가 알려 준 시스템의 scheme·호스트·포트가 `url`과 다르면 요청하지
않아야 한다(SHALL).

#### Scenario: 다른 호스트의 시스템

- **WHEN** BMC의 시스템 목록이 다른 호스트의 주소를 가리킨다
- **THEN** `the BMC lists a system on another host`로 실패하고 끄기 요청을 보내지 않는다

#### Scenario: 프록시 환경 변수

- **GIVEN** orbivisord의 환경에 `HTTPS_PROXY`·`HTTP_PROXY`가 있다
- **WHEN** 전원을 읽는다
- **THEN** 프록시를 거치지 않고 BMC에 바로 요청한다

#### Scenario: 인증서 확인

- **WHEN** `ca_pem`이 있는 `https://` BMC에 요청한다
- **THEN** 그 인증서만 루트로 믿고, `insecure`가 `true`일 때만 인증서를 확인하지 않는다

### Requirement: 명령 방법에는 끌 노드만 알린다

노드는 `command` 방법을 `/bin/sh -c`로 돌리되 orbivisord의 환경은 넘기지 않고 `PATH`와 `ORBIVISOR_NODE_NAME`·`ORBIVISOR_NODE_ID`·
`ORBIVISOR_NODE_ADDRESS`만 넘겨야 한다(SHALL).

#### Scenario: 넘기는 값

- **GIVEN** API 주소가 `10.1.2.3:8006`인 노드 `node-b`
- **WHEN** 그 노드의 끄기 명령을 돌린다
- **THEN** `ORBIVISOR_NODE_NAME`은 `node-b`, `ORBIVISOR_NODE_ADDRESS`는 `10.1.2.3`이다

#### Scenario: 명령의 결과

- **WHEN** `status` 명령이 0으로 끝난다
- **THEN** 출력 첫 줄이 공백을 떼고 대소문자 없이 `off`면 꺼짐, `on`이면 켜짐, 그 밖은 모름이다
- **AND** 0이 아닌 종료는 실패다

#### Scenario: 남은 백그라운드 자식

- **WHEN** 명령이 백그라운드 자식을 남기고 끝난다
- **THEN** 자식을 기다리지 않고 명령의 결과를 쓴다

### Requirement: 강제 차단의 오류에는 일반 이유만 담는다

노드는 강제 차단의 실패를 Task·`status.fence_check`·`fence-test`의 답에 적을 때 BMC 주소와 명령의 출력을 빼고 종료 상태·HTTP 상태나 정해진
일반 이유만 담아야 한다(SHALL).

#### Scenario: 명령의 출력

- **WHEN** `command`가 stderr에 글을 찍고 1로 끝난다
- **THEN** 오류는 `command failed (exit status: 1)`이고 그 글은 노드의 경고 로그에만 400자까지 남는다

#### Scenario: BMC에 닿지 못한다

- **WHEN** 전원을 읽을 때 Redfish BMC에 연결하지 못하거나 비밀번호가 틀리다
- **THEN** 오류는 `GET connection failed`나 `GET returned 401 Unauthorized`이고 BMC 주소가 없다
- **AND** `system_id`가 있는 방법으로 끌 때는 첫 요청이 `POST`라 앞말이 `POST`다

### Requirement: fence-test는 전원을 읽기만 한다

API는 `POST /nodes/{key}/fence-test`를 받으면 저장된 방법마다 전원을 읽어 방법 차례의 결과와 읽은 노드 이름을 답하되 끄기를 부르지 않아야
한다(SHALL).

#### Scenario: 다른 노드를 시험한다

- **GIVEN** `node2`의 첫 방법은 켜짐을 읽고 둘째 방법의 `status` 명령은 2로 끝난다
- **WHEN** `node1`의 API로 `POST /nodes/node2/fence-test`를 부른다
- **THEN** 200이고 `checked_by`는 `node1`, `methods`는 `{"kind": "command", "power": "on"}`과 `power`가 `unknown`이고 `error`가
  `command failed (exit status: 2)`인 항목이다
- **AND** 끄기 명령은 돌지 않는다

#### Scenario: 설정이 없는 노드

- **WHEN** 강제 차단이 없는 노드를 시험한다
- **THEN** 404 `not_found`다

### Requirement: 자기 자신의 시험은 이웃 노드가 한다

API는 자기 노드의 `fence-test`를 받으면 온라인이고 위트니스가 아니며 `fast-ha`를 알리는 다른 노드 가운데 id 차례로 다음 노드에게 읽기를
부탁해야 한다(SHALL).

#### Scenario: 이웃이 읽는다

- **GIVEN** 온라인인 이웃 `node2`가 있다
- **WHEN** `node1`의 API로 `node1`을 시험한다
- **THEN** 200이고 `checked_by`는 `node2`, `methods`는 `node2`가 읽은 결과다

#### Scenario: 이웃이 없다

- **GIVEN** 다른 노드가 모두 오프라인이다
- **WHEN** `node1`의 API로 `node1`을 시험한다
- **THEN** 409 `no_fence_checker`다

#### Scenario: 이웃이 답하지 않는다

- **WHEN** 이웃이 20초 안에 답하지 않거나 이 기능을 모른다
- **THEN** 502 `fence_check_failed`다

### Requirement: 노드는 자기 강제 차단이 닿는지 이웃에게 확인시킨다

노드는 등록한 뒤 곧바로, 그 뒤 1시간마다, 그리고 자기 설정이 바뀌면(1분마다 본다) 이웃 노드에게 자기 전원을 읽게 해 결과를 자기
`status.fence_check`(`at`·`by`·`error`)에 적어야 한다(SHALL).

#### Scenario: 모든 방법이 읽지 못한다

- **WHEN** 이웃 `n2`가 모든 방법에서 전원을 읽지 못했거나 모름으로 읽었다
- **THEN** `fence_check.by`는 `n2`이고 `error`는 방법마다의 `<종류>: <이유>`를 `; `로 이은 글이다
- **AND** 하나라도 켜짐이나 꺼짐을 읽었으면 `error`가 없다

#### Scenario: 이웃이 이어 답하지 않는다

- **WHEN** 부탁한 이웃이 답하지 않는다
- **THEN** 지난 결과를 그대로 두고 1분 뒤 다시 한다
- **AND** 세 번째로 이어 실패하면 `error`에 `no neighbour could check the fence: …`를 적고 `by`는 빈 글로 둔다

#### Scenario: 부탁할 이웃이 없다

- **GIVEN** 온라인이고 위트니스가 아니며 `fast-ha`를 알리는 다른 노드가 없다
- **WHEN** 확인할 때가 된다
- **THEN** 확인하지 않고 연속 실패로도 세지 않으며, 1분 뒤 다시 본다

#### Scenario: CLI 노드 목록

- **WHEN** `node list`를 부른다
- **THEN** `FENCE` 칸은 `fence_check`가 없으면 `-`, `error`가 없으면 `ok`, 있으면 `unreachable`이다

#### Scenario: 설정을 지운다

- **WHEN** 자기 노드의 강제 차단이 없어진다
- **THEN** `status.fence_check`를 지운다

#### Scenario: 다시 등록한다

- **WHEN** 노드가 다시 시작해 등록한다
- **THEN** 적혀 있던 `fence_check`는 그대로 남는다

### Requirement: 리더는 리스가 끝난 HA 노드의 전원을 한 번 끈다

리더는 전원 차단을 설정한 다른 HA 가능 노드의 리스가 `fence_after_secs`만큼 끊기고 이중화가 소유권을 정하지 않는 HA VM 중 노드가 보호를 맡은 VM이
켜기로 돼 있으면 노드 전원 끄기를 시작하고, 같은 임기에는 끄기가 끝난 뒤 그 노드가 다시 갱신할 때까지 거듭하지 않아야 한다(SHALL).

#### Scenario: 노드가 끊겼다

- **GIVEN** `fence_after_secs`가 1인 노드 `failed`에 전원 차단 방법이 둘 있고, 이중화가 맡지 않은 켜기로 된 HA VM이 있다
- **WHEN** 리스가 1초 넘게 끊긴다
- **THEN** 방법을 차례로 시도해 노드를 끄고, 같은 임기에는 리스 갱신이 없으면 다시 끄지 않는다
- **AND** 템플릿, `ha.state`가 `ignored`인 VM과 `status.ha.protect_pending`이 남은 VM은 이 판정에서 제외한다

#### Scenario: 새 리더

- **GIVEN** 리더가 막 바뀌어 그 노드의 리스를 받은 적이 없다
- **WHEN** 노드가 계속 끊겨 있다
- **THEN** 새 리더는 자기가 리더임을 처음 본 때부터 `fence_after_secs`를 센다

#### Scenario: 다시 살아난 노드

- **GIVEN** 끄기가 끝난 노드가 그 뒤 리스를 갱신했고, 이 임기에 끌 수 있는 수가 남아 있다
- **WHEN** 리스가 다시 끊긴다
- **THEN** 앞 시도를 잊었으므로 다시 끈다

#### Scenario: 끄는 중에 리스가 돌아온다

- **GIVEN** 노드의 끄기가 아직 돌고 있다
- **WHEN** 그 노드가 리스를 다시 갱신한다
- **THEN** 도는 끄기를 멈추거나 잊지 않고 끝까지 하며, 끝난 뒤에 받은 갱신으로만 시도를 지운다

#### Scenario: 이중화가 맡은 VM만 있다

- **GIVEN** 노드 `failed`에 켜기로 된 HA VM이 둘이고 하나는 `status.ft.state.kind`가 `protected`이며 다른 하나는 `status.ft.overlay`가 남아 있다
- **WHEN** `failed`의 리스가 `fence_after_secs` 이상 끊긴다
- **THEN** 두 VM 모두 리스 만료로 전원 차단을 시작할 근거가 되지 않으므로 리더는 `failed`를 끄지 않는다
- **AND** 같은 노드에 이중화가 맡지 않은 켜기로 된 HA VM도 있으면 그 VM은 따로 판정한다

### Requirement: 끌 까닭이 없거나 끌 수 없는 노드는 끄지 않는다

리더는 강제 차단이 없는 노드, 자기 자신, 얼린 노드, `fence_after_secs`를 알리지 않는 옛 노드, 켜기로 된 보호 중인 HA VM이 없는 노드를 리스가
끝났다는 까닭으로 끄지 않아야 한다(SHALL).

#### Scenario: 끄지 않는 노드들

- **GIVEN** 리스가 끊긴 노드가 강제 차단 없음, 옛 노드, 종료 정책으로 얼림, HA가 아닌 VM이나 꺼진 HA VM만 있음 가운데 하나다
- **WHEN** 리더가 2초 동안 노드를 살핀다
- **THEN** 어느 노드도 끄지 않고 기록 Task도 만들지 않으며 VM은 그 자리에 있다

#### Scenario: HA가 맡지 않은 VM만 있다

- **GIVEN** 리스가 끊긴 노드에 켜진 VM이 둘 있는데 하나는 `ha.state`가 `ignored`이고 하나는 `status.ha.protect_pending`이 남아 있다
- **WHEN** 리스가 `fence_after_secs`를 넘게 끊긴다
- **THEN** 리더는 그 노드를 끄지 않는다

#### Scenario: 리스가 살아 있는 노드를 끄라는 요청

- **GIVEN** HA 검사가 노드 끄기를 요청했다
- **WHEN** 그 노드에 강제 차단이 없거나 그 노드가 리더 자신이다
- **THEN** 끄지 않고, 다른 노드에 강제 차단이 있으면 리스가 살아 있어도 끈다

### Requirement: 리더 쪽 문제로는 노드를 끄지 않는다

리더는 자기 리스가 대상 노드의 `fence_after_secs`보다 새롭지 않으면 리스가 끝났다는 까닭으로 그 노드를 끄지 않아야 한다(SHALL).

#### Scenario: 리더의 갱신이 멈췄다

- **GIVEN** 리더 자신의 리스 갱신이 `fence_after_secs` 넘게 멈췄다
- **WHEN** 다른 노드의 리스도 끝나 보인다
- **THEN** 아무 노드도 끄지 않는다
- **AND** 리더가 다시 갱신하기 시작하면 여전히 끊긴 노드를 끈다

### Requirement: 한 임기에 소수의 노드까지만 끈다

리더는 한 임기에 시작하는 끄기를 HA 가능 노드 수 `n`의 `(n - 1) / 2`번(소수점 아래는 버리고 적어도 1번)까지로 하고, HA 검사가 요청한 끄기와
실패한 끄기, 다시 살아난 노드를 또 끄는 것도 한 번으로 세야 한다(SHALL).

#### Scenario: 노드 둘이 함께 끊겼다

- **GIVEN** HA 가능 노드가 4대이고 강제 차단이 있는 두 노드의 리스가 함께 끊겼다
- **WHEN** 리더가 끄기를 시작한다
- **THEN** 한 대만 끈다
- **AND** 나머지 노드를 끄라는 요청이 와도 끄지 않고, 그 노드는 `recover_after_secs`를 기다린다

#### Scenario: 끄기가 실패했다

- **GIVEN** HA 가능 노드가 5대라 상한이 2번이고, 이 임기에 한 노드는 껐고 한 노드는 끄지 못했다
- **WHEN** 강제 차단이 있는 셋째 노드의 리스가 끊긴다
- **THEN** 셋째 노드를 끄지 않는다

### Requirement: 꺼짐 확인은 그 노드가 다시 갱신할 때까지만 쓴다

리더는 끄기로 확인한 꺼짐을 확인한 때부터 그 노드의 리스 갱신을 받을 때까지만 HA 복구(`ha-recovery`)에 알려야 한다(SHALL).

#### Scenario: 꺼짐을 확인했다

- **GIVEN** `recover_after_secs`가 600인 노드의 리스가 끊겼다
- **WHEN** 리더가 그 노드를 끄고 꺼짐을 확인한다
- **THEN** 600초가 지나기 전에 그 노드를 죽은 노드로 알린다(HA VM을 옮기는 것은 `ha-recovery`)

#### Scenario: 확인한 뒤 살아났다

- **GIVEN** 꺼짐을 확인한 노드
- **WHEN** 확인한 뒤에 그 노드의 리스 갱신을 받는다
- **THEN** 죽은 노드로 알리지 않고 시도를 지운다

### Requirement: 끄지 못하면 watchdog 기다림으로 물러난다

리더는 모든 방법이 실패하면 그 노드를 꺼진 것으로 알리지 않고, 그 노드가 다시 리스를 갱신할 때까지 같은 임기에 다시 끄지 않아야 한다(SHALL).

#### Scenario: BMC에 닿지 못한다

- **GIVEN** `recover_after_secs`가 4인 노드의 두 방법이 모두 실패한다
- **WHEN** 리더가 끄기를 시도한다
- **THEN** 방법마다 한 번씩만 해 보고, HA VM은 리스가 4초 넘게 끊긴 뒤에야 옮겨진다(`ha-recovery`)

### Requirement: 끄기의 결과를 기록 Task로 남긴다

리더는 끄기가 끝나면 모든 노드가 `fast-ha`를 알릴 때 대상 노드의 Task `node-power-off`를 끝난 상태로 만들어야 하고, 실행기는 그 Task를
실행하지 않아야 한다(SHALL).

#### Scenario: 껐다

- **WHEN** 리스가 끝난 노드를 `command`로 껐다
- **THEN** Task의 `op`는 `method`가 `command`, `reason`이 `lease expired`이고 상태는 `succeeded`다

#### Scenario: 끄지 못했다

- **WHEN** 두 `command` 방법이 모두 실패했다
- **THEN** Task에 `method`가 없고 상태는 `failed`이며 오류는 방법마다의 이유를 `; `로 이은 글이다

#### Scenario: 이미 옮긴 뒤 실패했다

- **GIVEN** 끄기가 오래 걸리는 사이 watchdog 기다림으로 HA VM을 모두 옮겼다
- **WHEN** 끄기가 실패로 끝난다
- **THEN** 오류는 `power off failed; the node's VMs were already recovered after the watchdog wait: `로 시작한다

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** `fast-ha`를 알리지 않은 노드가 있다
- **WHEN** 리더가 노드를 껐다
- **THEN** HA VM은 옮기지만 Task를 만들지 않는다

### Requirement: HA 관리자는 과반수에 닿는 리더일 때만 끄기를 시작한다

노드의 HA 관리자는 자기 노드가 리더이고 과반수에 닿으며 복구 보류(되살린 상태의 확인을 기다림) 중이 아닐 때만 다른 노드의 끄기를 시작해야
한다(SHALL).

#### Scenario: 리더 자리를 잃었다

- **GIVEN** 끄기가 도는 중에 리더 자리를 잃었다
- **WHEN** 끄기가 끝난다
- **THEN** 도는 끄기는 끝까지 가지만 결과를 버리고 Task를 남기지 않으며, 새 리더가 처음부터 다시 판단한다

#### Scenario: 과반수를 잃은 리더

- **GIVEN** 자기를 아직 리더로 보지만 과반수에 닿지 못해 읽기 확인이 실패하는 노드
- **WHEN** 다른 노드의 리스가 끝나 보이거나 HA 검사가 요청한 끄기가 기다린다
- **THEN** 그 확인이 성공할 때까지 아무 노드도 끄지 않는다

#### Scenario: 복구 보류

- **GIVEN** 상태 백업에서 되살린 뒤 확인 전이다
- **WHEN** 노드의 리스가 끝나 있다
- **THEN** 리더는 되살린 강제 차단 설정으로 노드를 끄지 않는다

### Requirement: 경보는 꺼진 노드의 전원을 읽기만 한다

리더의 경보 엔진은 `node_offline`이나 `node_power_off` 조건을 쓰는 켜진 규칙이 있으면 유지보수가 아닌 오프라인 노드의 전원을 강제 차단
방법으로 5분마다 읽고, 모든 방법이 꺼짐이라고 답한 노드만 `node_power_off`를 참으로 해야 한다(SHALL).

#### Scenario: 전원이 꺼진 노드

- **GIVEN** 오프라인 노드 `node2`의 방법이 꺼짐을 읽고 `node3`에는 강제 차단이 없다
- **WHEN** `node_power_off` 규칙과 `node_offline` 규칙을 평가한다
- **THEN** `node_power_off`는 `node2`에만 울리고 `detail`은 `power: off (BMC — command)`다
- **AND** `node_offline` 알림의 `detail`은 `node2`가 같은 글, `node3`이 `power: unknown (no power fencing configured)`다
- **AND** 끄기는 부르지 않는다

#### Scenario: 방법들이 엇갈린다

- **WHEN** 한 방법은 켜짐, 다른 방법은 꺼짐이거나, 한 방법은 꺼짐이고 다른 방법은 읽지 못했다
- **THEN** 전원은 모름이고 `node_power_off`는 참도 거짓도 아니다
- **AND** 한 방법이 켜짐이고 다른 방법은 읽지 못했으면 켜짐이다

#### Scenario: 켜진 노드

- **WHEN** 오프라인 노드의 방법이 켜짐을 읽었다
- **THEN** `node_offline`의 `detail`은 `power: on — network or OS problem`이고 `node_power_off`는 거짓이다

#### Scenario: 돌아온 노드와 위트니스

- **WHEN** 오프라인이던 노드가 온라인이 된다
- **THEN** `node_power_off`는 거짓이고 읽어 둔 전원을 잊는다
- **AND** 위트니스는 오프라인이어도 전원을 읽지 않고 `node_power_off`의 대상이 아니다

#### Scenario: 아직 읽는 중이다

- **GIVEN** 강제 차단이 있는 노드가 오프라인이 되었고 첫 읽기가 끝나지 않았다
- **WHEN** `node_offline`이 울린다
- **THEN** `detail`은 `power: unknown (still reading the BMC)`다
- **AND** 5분 뒤 다시 읽는 동안에는 지난 결과를 보인다

#### Scenario: 규칙 미리 평가

- **WHEN** `node_power_off` 규칙을 `POST /alert-rules/-preview`로 평가한다
- **THEN** 200이고 `notes`에 오프라인 노드는 모름으로 보인다는 말이 있다

### Requirement: CLI는 파일로 설정하고 읽은 판을 함께 보낸다

CLI의 `node fence set`은 파일(`-`면 표준 입력)의 방법을 그대로 `PUT`하되 `node fence get`의 JSON 출력도 받아, 읽기 전용 칸을 빼고
`revision`이 있으면 `If-Match`로 보내야 한다(SHALL).

#### Scenario: 읽은 출력을 고쳐 쓴다

- **GIVEN** `node fence get n1 -o json`의 출력에 `"revision": 7`이 있다
- **WHEN** 그 파일로 `node fence set n1 -f fence.json`을 부른다
- **THEN** `If-Match: 7`로 보내고 본문에는 `node`·`revision`·`has_password`가 없다

#### Scenario: 표로 보기

- **WHEN** `node fence get n1`을 부른다
- **THEN** 방법마다 종류·대상·사용자와 비밀번호가 저장되어 있는지(`set`이나 `-`)를 보인다

#### Scenario: 지우기와 시험

- **WHEN** `node fence delete n1`과 `node fence-test n1`을 부른다
- **THEN** 각각 `DELETE /nodes/n1/fence`와 `POST /nodes/n1/fence-test`를 부르고, 시험은 `checked by n2`와 방법마다의 전원·오류를 보인다

### Requirement: 웹은 저장된 설정만 시험한다

웹 화면은 노드 메뉴의 강제 차단 대화상자에서 칸을 고친 뒤 저장하기 전에는 시험 단추를 막고, 저장은 읽은 `revision`을 `If-Match`로 보내야
한다(SHALL).

#### Scenario: 고친 뒤

- **GIVEN** `revision`이 7인 저장된 설정을 연 대화상자
- **WHEN** 시스템 ID를 고친다
- **THEN** 시험 단추가 막히고, 저장하면 `If-Match: 7`과 `password` 없는 방법을 보낸다

#### Scenario: 저장된 비밀번호 지우기

- **WHEN** 저장된 비밀번호를 지우는 칸을 켜고 저장한다
- **THEN** 비밀번호 칸이 막히고 `password`에 빈 글을 보낸다

#### Scenario: 보내기 전에 막는 값

- **WHEN** 주소·사용자나 명령의 `off`·`status`가 비었거나, IPMI 포트가 1~65535 밖이거나, Redfish 주소가 `http://`·`https://`로 시작하지 않은 채 저장한다
- **THEN** 그 칸에 오류를 보이고 요청을 보내지 않는다
- **AND** 방법이 하나도 없으면 저장 단추가 막힌다

#### Scenario: 위트니스

- **WHEN** 위트니스 노드의 메뉴를 연다
- **THEN** 강제 차단 항목이 없다

#### Scenario: 닿지 않는 강제 차단

- **GIVEN** 노드의 `status.fence_check.error`가 `ipmi: connection timed out`이다
- **WHEN** 노드 목록을 연다
- **THEN** 그 노드에 닿지 않는다는 배지와 까닭의 글이 보인다

### Requirement: PDU 차단은 상태를 먼저 읽고 전원별로 확인한다

강제 차단 실행기는 모든 콘센트의 상태를 먼저 읽을 수 있을 때만 끄기를 시작하고 모든 전원이 꺼졌으며 보고된 소비 전력과 모순이 없을 때만 꺼짐으로 판단해야 한다(SHALL).

#### Scenario: 일부 상태가 누락됨

- **WHEN** 사전 조회에서 두 콘센트 중 하나의 켜짐 여부를 알 수 없다
- **THEN** 어느 쪽에도 끄기를 요청하지 않는다

#### Scenario: 끄기 지연

- **WHEN** 한 PDU의 첫 번째 콘센트가 늦게 응답한다
- **THEN** 같은 PDU의 나머지 콘센트에는 15초 기한에서 남은 시간만 쓰고 각 결과를 감사에 남긴다

#### Scenario: 전력과 상태가 모순됨

- **WHEN** 모두 꺼짐을 알리지만 하나가 5 W를 초과하거나 `NaN`을 보고한다
- **THEN** 오류로 처리한다. 전력 값이 없거나 5 W 이하인 경우에는 모두 꺼짐으로 확인할 수 있다

#### Scenario: 전원 일부가 켜져 있음

- **WHEN** 두 콘센트 중 하나만 켜짐을 보고하고 다른 하나는 모른다
- **THEN** 켜짐으로 판단한다. 켜진 것이 없지만 상태가 빠지거나 목록이 비면 모름이다

#### Scenario: 콘센트 매핑 확인 결과가 다르다

- **WHEN** 노드의 `status.power.pdu_check`에 문제가 기록되어 있다
- **THEN** PDU 대상을 정할 때 끄기와 상태 확인을 모두 거절한다

#### Scenario: 차단에 쓰는 PDU의 제어 대상 변경

- **WHEN** 연결된 PDU의 제어 자격을 제거하거나 주소·`protocol`·`vendor`·`rack_pdu` 중 하나를 바꾼다
- **THEN** 409 `pdu_in_fencing`으로 거절한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드마다 끄는 방법을 한 벌 둔다 | `crates/orbivisor-api/src/node_fence.rs::put_node_fence` `crates/orbivisor-api/src/node_fence.rs::get_node_fence` `crates/orbivisor-api/src/node_fence.rs::delete_node_fence` `crates/orbivisor-types/src/fence.rs::NodeFenceSpec` | `crates/orbivisor-api/tests/node_fence.rs::fencing_is_set_read_and_deleted_without_showing_passwords` `crates/orbivisor-types/src/fence.rs::missing_fields_take_their_defaults` | 시험 |
| 방법의 형식을 저장하기 전에 본다 | `crates/orbivisor-types/src/fence.rs::validate` `crates/orbivisor-api/src/node_fence.rs::spec_of` `crates/orbivisor-api/src/error.rs::ApiError` `crates/orbivisor-api/src/node_fence.rs::put_node_fence` `crates/orbivisor-api/src/node_fence.rs::check_pdu` `crates/orbivisor-api/src/pdu/fence.rs::targets` `crates/orbivisor-api/src/node_hardware.rs::check_fenced_outlets` `crates/orbivisor-api/src/pdus.rs::check_not_fencing` | `crates/orbivisor-types/src/fence.rs::validates_methods` `crates/orbivisor-types/src/fence.rs::unknown_fields_and_kinds_are_rejected` `crates/orbivisor-api/tests/node_fence.rs::fencing_is_set_read_and_deleted_without_showing_passwords` `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_needs_every_mapped_outlet_and_keeps_it` | 시험 |
| 비밀번호는 저장되어 있는지만 보인다 | `crates/orbivisor-api/src/node_fence.rs::NodeFenceView` `crates/orbivisor-types/src/fence.rs::IpmiFence` `crates/orbivisor-types/src/fence.rs::RedfishFence` `crates/orbivisor-api/src/watch.rs::parse_kinds` `crates/orbivisor-api/src/audit.rs::layer` `crates/orbivisor-api/src/power_fence.rs::usable_password` | `crates/orbivisor-api/tests/node_fence.rs::fencing_is_set_read_and_deleted_without_showing_passwords` `crates/orbivisor-types/src/fence.rs::debug_hides_passwords` `crates/orbivisor-api/src/power_fence.rs::a_blank_password_is_not_tried` | 시험 |
| 뺀 비밀번호는 같은 BMC일 때만 이어 쓴다 | `crates/orbivisor-api/src/node_fence.rs::spec_of` `crates/orbivisor-api/src/node_fence.rs::same_target` | `crates/orbivisor-api/tests/node_fence.rs::fencing_is_set_read_and_deleted_without_showing_passwords` | 시험 |
| 강제 차단은 클러스터 관리자만 다룬다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz.rs::is_account_kind` | `crates/orbivisor-api/tests/node_fence.rs::only_admins_handle_fencing` | 시험 |
| 위트니스에는 강제 차단을 두지 않는다 | `crates/orbivisor-api/src/node_fence.rs::fenceable` | `crates/orbivisor-api/tests/node_fence.rs::witnesses_and_old_clusters_are_refused` | 시험 |
| 옛 노드가 남아 있으면 설정을 쓰지 않는다 | `crates/orbivisor-api/src/node_fence.rs::put_node_fence` `crates/orbivisor-api/src/node_fence.rs::delete_node_fence` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/node_fence.rs::witnesses_and_old_clusters_are_refused` | 시험 |
| 저장된 설정은 읽은 판에서만 바꾼다 | `crates/orbivisor-api/src/node_fence.rs::put_node_fence` `crates/orbivisor-api/src/node_fence.rs::delete_node_fence` `crates/orbivisor-api/src/resources.rs::if_match` | — | 코드 |
| 끄기는 꺼진 것을 확인해야 끝난다 | `crates/orbivisor-api/src/power_fence.rs::power_off_within` `crates/orbivisor-api/src/power_fence.rs::confirm_off` | `crates/orbivisor-api/tests/power_fence.rs::power_off_falls_back_to_the_next_method` `crates/orbivisor-api/tests/power_fence.rs::power_off_confirms_and_gives_up_when_the_power_stays_on` `crates/orbivisor-api/tests/power_fence.rs::a_refused_reset_of_a_node_that_is_already_off_counts_as_off` | 시험 (실기 미확인) |
| BMC·명령 호출 하나는 15초까지만 기다린다 | `crates/orbivisor-api/src/power_fence.rs::FENCE_CALL_TIMEOUT` `crates/orbivisor-api/src/power_fence.rs::limited` `crates/orbivisor-api/src/power_fence.rs::GroupKill` | `crates/orbivisor-api/tests/power_fence.rs::a_timed_out_command_kills_its_grandchildren` `crates/orbivisor-api/tests/power_fence.rs::a_slow_redfish_times_out` | 시험 |
| IPMI 방법은 비밀번호를 인자에 넣지 않는다 | `crates/orbivisor-api/src/power_fence.rs::ipmi_args` `crates/orbivisor-api/src/power_fence.rs::ipmi_power` `crates/orbivisord/src/config.rs::fencer` | `crates/orbivisor-api/tests/power_fence.rs::ipmi_turns_the_node_off_with_the_password_in_the_environment` `crates/orbivisor-api/src/power_fence.rs::ipmi_args_never_carry_the_password` `crates/orbivisord/src/config.rs::ha_ipmitool_defaults_to_the_path` | 시험 (실기 미확인) |
| Redfish 방법은 시스템 하나를 강제로 끈다 | `crates/orbivisor-api/src/power_fence.rs::redfish_system` `crates/orbivisor-api/src/power_fence.rs::redfish_off` `crates/orbivisor-api/src/power_fence.rs::redfish_status` `crates/orbivisor-api/src/power_fence.rs::redfish_json` | `crates/orbivisor-api/tests/power_fence.rs::redfish_finds_the_only_system_resets_it_and_reads_the_power` `crates/orbivisor-api/tests/power_fence.rs::redfish_needs_a_system_id_when_there_are_several_systems` `crates/orbivisor-api/tests/power_fence.rs::redfish_refuses_huge_or_non_json_bodies` | 시험 (실기 미확인) |
| Redfish 자격 증명은 적은 BMC에만 보낸다 | `crates/orbivisor-api/src/power_fence.rs::redfish_client` `crates/orbivisor-api/src/power_fence.rs::redfish_system` | `crates/orbivisor-api/tests/power_fence.rs::redfish_does_not_follow_a_system_on_another_host` `crates/orbivisor-api/tests/power_fence_proxy.rs::redfish_ignores_proxy_environment_variables` | 시험 (실기 미확인) |
| 명령 방법에는 끌 노드만 알린다 | `crates/orbivisor-api/src/power_fence.rs::run_shell` `crates/orbivisor-api/src/power_fence.rs::command_power` `crates/orbivisor-api/src/power_fence.rs::output` | `crates/orbivisor-api/tests/power_fence.rs::command_gets_the_node_in_its_environment` `crates/orbivisor-api/tests/power_fence.rs::a_command_gets_only_path_and_the_node_variables` `crates/orbivisor-api/tests/power_fence.rs::a_command_leaving_a_background_child_ends_with_the_command` | 시험 |
| 강제 차단의 오류에는 일반 이유만 담는다 | `crates/orbivisor-api/src/power_fence.rs::output` `crates/orbivisor-api/src/power_fence.rs::redfish_json` `crates/orbivisor-api/src/power_fence.rs::OUTPUT_LIMIT` | `crates/orbivisor-api/tests/power_fence.rs::command_gets_the_node_in_its_environment` `crates/orbivisor-api/tests/power_fence.rs::an_unreachable_redfish_fails_without_its_address` `crates/orbivisor-api/tests/power_fence.rs::ipmi_turns_the_node_off_with_the_password_in_the_environment` | 시험 |
| fence-test는 전원을 읽기만 한다 | `crates/orbivisor-api/src/node_fence.rs::test_node_fence` `crates/orbivisor-api/src/power_fence.rs::check` | `crates/orbivisor-api/tests/node_fence.rs::fence_test_reads_the_power_without_touching_it` | 시험 |
| 자기 자신의 시험은 이웃 노드가 한다 | `crates/orbivisor-api/src/node_fence.rs::test_node_fence` `crates/orbivisor-types/src/fence.rs::neighbour` `crates/orbivisor-api/src/power_fence.rs::FenceStatusSource` `crates/orbivisor-peer/src/client.rs::fence_status` | `crates/orbivisor-types/src/fence.rs::the_neighbour_is_the_next_able_node_by_id` `crates/orbivisor-api/tests/node_fence.rs::fence_test_reads_the_power_without_touching_it` `crates/orbivisor-peer/tests/grpc.rs::fence_status_is_read_by_a_member` | 시험 |
| 노드는 자기 강제 차단이 닿는지 이웃에게 확인시킨다 | `crates/orbivisord/src/fence_watch.rs::run` `crates/orbivisord/src/fence_watch.rs::check_counting` `crates/orbivisord/src/fence_watch.rs::fence_check` `crates/orbivisord/src/bootstrap.rs::register_node` `crates/orbivisorctl/src/cli.rs::node_fence_cell` | `crates/orbivisord/src/fence_watch.rs::writes_the_neighbours_answer_and_clears_it_without_fencing` `crates/orbivisord/src/fence_watch.rs::the_check_fails_only_when_no_method_reads_the_power` `crates/orbivisord/src/bootstrap.rs::registration_keeps_the_fence_check_interfaces_and_checks` `crates/orbivisorctl/src/cli.rs::node_list_shows_witnesses_and_fencing` | 시험 |
| 리더는 리스가 끝난 HA 노드의 전원을 한 번 끈다 | `crates/orbivisor-api/src/ha.rs::fence_power` `crates/orbivisor-api/src/ha.rs::power_off_due` `crates/orbivisor-api/src/ha.rs::protected` `crates/orbivisor-api/src/ha.rs::forget_revived` `crates/orbivisor-api/src/ha.rs::runs_ha` `crates/orbivisor-types/src/vm.rs::ha_active` `crates/orbivisor-types/src/ft.rs::ft_decides` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-api/tests/ha.rs::powers_off_a_node_past_fence_after_once_and_recovers_without_waiting` `crates/orbivisor-api/tests/ha.rs::a_new_leader_powers_off_fence_after_from_its_base` `crates/orbivisor-api/src/ha.rs::a_node_is_dead_once_its_power_off_is_confirmed_until_it_renews_again` `crates/orbivisord/tests/ha.rs::a_power_fence_command_recovers_without_waiting_for_recover_after` | 시험 |
| 끌 까닭이 없거나 끌 수 없는 노드는 끄지 않는다 | `crates/orbivisor-api/src/ha.rs::power_off_due` `crates/orbivisor-api/src/ha.rs::runs_ha` `crates/orbivisor-api/src/ha.rs::fence_power` | `crates/orbivisor-api/tests/ha.rs::does_not_power_off_nodes_without_fencing_old_frozen_or_without_ha_vms` `crates/orbivisor-api/tests/ha.rs::a_requested_power_off_recovers_a_node_whose_lease_is_alive` | 시험 |
| 리더 쪽 문제로는 노드를 끄지 않는다 | `crates/orbivisor-api/src/ha.rs::power_off_due` | `crates/orbivisor-api/tests/ha.rs::a_leader_with_a_stale_lease_powers_off_nobody` | 시험 |
| 한 임기에 소수의 노드까지만 끈다 | `crates/orbivisor-api/src/ha.rs::power_off_limit` `crates/orbivisor-api/src/ha.rs::Budget` | `crates/orbivisor-api/tests/ha.rs::powers_off_at_most_a_minority_of_the_nodes_in_a_term` | 시험 |
| 꺼짐 확인은 그 노드가 다시 갱신할 때까지만 쓴다 | `crates/orbivisor-api/src/ha.rs::confirmed_off` `crates/orbivisor-api/src/ha.rs::forget_revived` `crates/orbivisor-api/src/ha.rs::dead` | `crates/orbivisor-api/tests/ha.rs::powers_off_a_node_past_fence_after_once_and_recovers_without_waiting` `crates/orbivisor-api/src/ha.rs::a_node_is_dead_once_its_power_off_is_confirmed_until_it_renews_again` | 시험 |
| 끄지 못하면 watchdog 기다림으로 물러난다 | `crates/orbivisor-api/src/ha.rs::fence_power` `crates/orbivisor-api/src/ha.rs::confirmed_off` | `crates/orbivisor-api/tests/ha.rs::a_failed_power_off_waits_for_recover_after_and_is_not_retried` | 시험 |
| 끄기의 결과를 기록 Task로 남긴다 | `crates/orbivisor-api/src/ha.rs::record_power_off` `crates/orbivisor-types/src/task.rs::NodePowerOff` `crates/orbivisor-api/src/tasks.rs::execute` | `crates/orbivisor-api/tests/ha.rs::powers_off_a_node_past_fence_after_once_and_recovers_without_waiting` `crates/orbivisor-api/tests/ha.rs::a_failed_power_off_waits_for_recover_after_and_is_not_retried` `crates/orbivisor-api/tests/ha.rs::a_power_off_failing_after_the_watchdog_wait_says_the_vms_were_recovered` `crates/orbivisor-api/tests/ha.rs::no_power_off_task_is_recorded_while_an_old_node_remains` | 시험 |
| HA 관리자는 과반수에 닿는 리더일 때만 끄기를 시작한다 | `crates/orbivisor-api/src/ha.rs::tick` `crates/orbivisor-api/src/ha.rs::reset` `crates/orbivisor-api/src/restore_hold.rs::active` | — | 코드 |
| 경보는 꺼진 노드의 전원을 읽기만 한다 | `crates/orbivisor-api/src/alerts/power.rs::refresh` `crates/orbivisor-api/src/alerts/power.rs::summarize` `crates/orbivisor-api/src/alerts/engine.rs::power_findings` `crates/orbivisor-api/src/alerts/preview.rs::PreviewNote` | `crates/orbivisor-api/tests/alerts.rs::offline_nodes_carry_the_power_reading` `crates/orbivisor-api/src/alerts/power.rs::methods_fold_into_one_reading` | 시험 |
| CLI는 파일로 설정하고 읽은 판을 함께 보낸다 | `crates/orbivisorctl/src/cli.rs::node_fence` `crates/orbivisorctl/src/cli.rs::fence_body` `crates/orbivisorctl/src/cli.rs::node_fence_test` | `crates/orbivisorctl/src/cli.rs::node_fence_set_sends_the_revision_of_the_file_as_if_match` `crates/orbivisorctl/src/cli.rs::fence_body_drops_the_read_only_fields_of_get` `crates/orbivisorctl/src/cli.rs::node_fence_puts_the_file_and_shows_methods` `crates/orbivisorctl/src/cli.rs::node_fence_test_shows_the_power_of_each_method` | 시험 |
| 웹은 저장된 설정만 시험한다 | `web/src/nodes/NodeFenceDialog.tsx::NodeFenceDialog` `web/src/nodes/fence.ts::toMethod` `web/src/nodes/fence.ts::fenceErrors` `web/src/nodes/NodeActions.tsx::useNodeActions` `web/src/nodes/NodesPage.tsx::NodesPage` | `web/src/nodes/NodesPage.test.tsx` `web/src/nodes/fence.test.ts` | 시험 |
| PDU 차단은 상태를 먼저 읽고 전원별로 확인한다 | `crates/orbivisor-api/src/pdu/fence.rs::off` `crates/orbivisor-api/src/pdu/fence.rs::switch_off` `crates/orbivisor-api/src/pdu/fence.rs::judge` `crates/orbivisor-api/src/pdu/fence.rs::targets` `crates/orbivisor-api/src/pdus.rs::check_not_fencing` | `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_switches_off_every_supply_and_confirms` `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_cuts_nothing_when_it_cannot_be_sure` `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_finishes_and_audits_a_slow_switch` `crates/orbivisor-api/src/pdu/fence.rs::only_every_outlet_off_and_idle_means_off` | 시험 (실기 미확인) |

## 확인 메모

- **계보**:
  - 계획 154에서 PDU 차단과 매핑 보호를 더했다. `docs/superpowers/plans/2026-12-24-plan154-pdu-fence.md`의 검증은 모의 PDU로 진행했다(U-155).
  - 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §8.1과 계획 51이 종류 `node-fence`, API·CLI·웹, 실행기, 리더의 끄기,
    기록 Task `node-power-off`, 이웃 확인을 만들었다. 설계는 노드 스펙의 `fence` 칸이었으나 옛 노드가 노드 기록을 풀지 못해 따로 둔 종류가 되었다.
  - 설계 `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md` §7.4와 계획 82가 오프라인 노드의 전원 읽기와 경보 `node_power_off`를 더했다.
  - 계획 93이 `command` 방법의 `on` 칸을, 계획 117이 끌 노드의 판단을 장애 미리보기와 함께 쓰게 했다.
- **실기 확인**: 계획 51과 `docs/guide/hardware.md` 한계는 실제 BMC(IPMI·Redfish)로 확인하지 않았다고 적었다. 시험은 가짜 `ipmitool`과 가짜 Redfish
  서버로 한다. 명령 방법은 `crates/orbivisord/tests/ha.rs`가 실제 데몬으로 본다.
- **문서와 코드의 차이**:
  - `docs/guide/hardware.md` 노드가 꺼졌을 때 전원 — 노드가 오프라인이 되면 리더가 전원을 읽는다 — `node_offline`이나 `node_power_off`를 쓰는 켜진
    규칙이 있을 때만 읽고, 유지보수 노드와 위트니스는 읽지 않는다.
  - 같은 절 — "꺼짐이면 참" — 방법이 여럿이면 모두 꺼짐이라고 답해야 참이다. 꺼짐이 있어도 켜짐이나 읽지 못한 방법이 섞이면 모름이고, 켜짐이 있고 꺼짐이
    없으면 읽지 못한 방법이 있어도 거짓이다.
  - 같은 절 — `node_offline` 알림의 `detail`에 읽은 전원이 실린다 — 조건이 하나인 규칙만 그렇다. 여러 조건을 묶은 규칙이 울릴 때의 알림에는 `detail`이
    없다(대장 `D-558`). `crates/orbivisor-api/src/alerts/engine.rs::tree_rule`
  - `docs/guide/ha.md` 전원 끄기 강제 차단 "순서와 실패" — 리스가 다시 살아난 노드는 "다시 장애가 나면 다시 끈다" — 같은 노드를 또 끄는 것도 임기의 상한에
    세므로, 상한이 한 번인 3·4대 클러스터에서는 같은 임기에 다시 끄지 않는다. 상한이 임기마다인 것은 같은 절과 계획 51이 적은 의도다.
  - 같은 절 "설정과 비밀번호"와 `node fence set`의 도움말 — `node fence get --json` — CLI에 `--json`은 없고 `-o json`(`--output json`)이다.
  - 같은 절 — "`fence_after_secs`(기본 10초)", "약 10초 + 끄기·확인 시간" — 클러스터 링크가 하나뿐인 노드의 기본은 `safe`라 30초다(같은 문서의 프로필
    표는 맞다).
  - 같은 절 "이웃 확인과 `fence_unreachable`" — 웹의 "전원 강제 차단 닿지 않음" 배지에 "마우스를 올리면 이유" — 배지의 글은 "전원 강제 차단 장치에 닿지
    않음"이고 까닭은 배지 아래에 글로 늘 보인다.
  - 같은 절 "종류" — `command { off, status }` — 선택 칸 `on`도 받는다(`docs/guide/energy.md`의 기능 `dpm`만 이 칸을 말한다).
  - 설계 2026-12-01 §7.4 — 오프라인이 된 노드의 전원을 한 번 읽는다 — 오프라인인 동안 5분마다 다시 읽는다(안내서는 맞다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 매핑 불일치 시 대상 선택과 연결된 PDU의 변경 제한을 코드에서 대조했다. 실제 전원 장비는 U-155에 남겨 둔다.
  - PDU별 15초 공유 기한과 5 W 경계값, 켜짐이 모름에 앞서는 순서는 코드로 확인했다.
  - 노드마다 끄는 방법을 한 벌 둔다: "같은 내용을 다시 저장한다".
  - 방법의 형식을 저장하기 전에 본다: API 시험은 400과 422를 모두 통과시킨다. 400으로 정해지는 것은 코드로 확인했다.
  - 비밀번호는 저장되어 있는지만 보인다: "watch", "감사 기록".
  - 뺀 비밀번호는 같은 BMC일 때만 이어 쓴다: IPMI의 주소·포트·사용자를 바꾼 때와 Redfish의 `ca_pem`만 바꾼 때, "공백과 줄 끝만 다르다".
  - 옛 노드가 남아 있으면 설정을 쓰지 않는다: "켜기 명령", `DELETE`의 409.
  - 끄기는 꺼진 것을 확인해야 끝난다: 확인 시간 15초(시험은 2초로 줄여 본다), "전원 읽기가 느리다".
  - Redfish 방법은 시스템 하나를 강제로 끈다: "꺼지는 중이다".
  - BMC·명령 호출 하나는 15초까지만 기다린다: 기본값 15초(시험은 짧은 제한 시간으로 본다).
  - Redfish 자격 증명은 적은 BMC에만 보낸다: "인증서 확인"과 리다이렉트를 따르지 않는 것.
  - 강제 차단의 오류에는 일반 이유만 담는다: 경고 로그의 400자 한도와 끌 때의 앞말 `POST`(연결 실패와 401).
  - 자기 자신의 시험은 이웃 노드가 한다: "이웃이 읽는다"(이웃 고르기와 노드 사이 읽기는 따로 시험한다), "이웃이 답하지 않는다"의 502와
    20초.
  - 노드는 자기 강제 차단이 닿는지 이웃에게 확인시킨다: 등록 직후·1시간·1분의 간격, "부탁할 이웃이 없다".
  - 리더는 리스가 끝난 HA 노드의 전원을 한 번 끈다: "다시 살아난 노드"와 "끄는 중에 리스가 돌아온다"(시도를 잊거나 남기는 것만 단위 시험이 있다). "이중화가 맡은 VM만 있다"에서 실제 전원 차단 요청을 생략하는 경로는 코드로 확인했다. `crates/orbivisor-api/src/ha.rs::ha_leaves_ft_vms_alone`은 `runs_ha`의 제외 조건을 단언한다.
  - 끌 까닭이 없거나 끌 수 없는 노드는 끄지 않는다: "HA가 맡지 않은 VM만 있다".
  - 한 임기에 소수의 노드까지만 끈다: "끄기가 실패했다"와 다시 살아난 노드를 또 세는 것.
  - 끄기의 결과를 기록 Task로 남긴다: 실행기가 기록 Task를 실행하지 않는 것.
  - 경보는 꺼진 노드의 전원을 읽기만 한다: 5분 간격, 규칙이 없으면 읽지 않는 것, 유지보수 노드를 빼는 것, "돌아온 노드와 위트니스", "아직 읽는 중이다".
  - CLI는 파일로 설정하고 읽은 판을 함께 보낸다: 표준 입력(`-`).
- **다루지 않는 것**:
  - 리스·watchdog·자기 강제 차단(`[ha] fencing`)과 `fence_after_secs`·`recover_after_secs`의 값, 꺼짐을 확인한 노드의 HA VM을 기다림 없이 옮기는 것과 그 차례·대상, 기능
    `fast-ha` — `ha-recovery`
  - HA 검사의 대응 `fence`와 끄기 요청의 문구 — `ha-checks`, `power_off` 잎 — `ha-check-conditions`, 리스 끊김 기록 `node-lease-lost` — `ha-flap`
  - 장애 미리보기가 끌 노드를 세는 것 — `ha-simulation`, 얼린 노드를 만드는 종료 정책 — `host-shutdown`, HA VM의 켜고 끄기 — `ha-recovery`, `vm-power`
  - 강제 차단의 첫 Redfish·IPMI 방법으로 노드를 켜는 것 — `node-standby`, `dpm`
  - 하드웨어 감시의 `from_fence` — `hardware-health`
  - 두 노드 넘겨받기: 리더가 아닌 대기 노드와 붙잡힌 주 노드가 같은 방법으로 상대를 끄는 것(임기의 상한과 기록 Task가 없다) — `two-node-failover`
  - 노드를 뺄 때 그 설정을 지우는 것 — `cluster-membership`(스스로 떠난 노드는 대장 Q-188, 중간 실패는 Q-192)
  - 경보 규칙과 기능 `hardware-health` 게이트, 알림 보내기 — `alert-rules`, `alerts`(여기서는 전원 읽기와 조건의 참·거짓만 쓴다), 규칙의 미리 보기 — `alert-rule-builder`. `node_offline`의
    울림 — `node-liveness`
  - 설정 변경 이력(비밀번호는 바뀌었다는 표시만 남고 명령의 글은 그대로 남는다)과 되돌리기(`node-fence`는 선언형 문서의 종류가 아니라 되돌리기 요청이
    400이다) — `config-history`
  - 저장된 비밀번호까지 담은 클러스터 상태를 전용 키로 봉인해 백업하는 것 — `state-backup`, 복구 보류의 시작과 풀기 — `cluster-restore`
  - 기록 Task의 보관과 목록 — `tasks`, API 토큰의 울타리(`scope.fence`)는 이름만 같다 — `api-tokens`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(중간): 정상 종료하는 노드의 전원을 강제로 끊을 수 있다. 지금 동작 — 종료 정책이 `failover`(기본 `conditional`의 전원 끄기)나 `migrate`면 얼린
    노드가 아니다. orbivisord가 HA VM을 끄고 끝난 뒤 켜기로 된 HA VM이 그 노드에 남아 있으면 리더는 `fence_after_secs` 뒤 끄기를 시작한다. 까닭 — VM
    스코프와 파일 시스템은 orbivisord가 끝난 뒤에 멈추므로 호스트가 아직 정리하는 중일 수 있다. 안내서의 종료 정책은 "평소처럼 `recover_after_secs`
    뒤" 켠다고 하고 종료 `failover`의 빠른 복구는 없다고 적으며, 플랩 셈은 종료 표시가 있는 노드를 뺀다. 앵커 —
    `crates/orbivisor-api/src/ha.rs::power_off_due`, `crates/orbivisor-api/src/ha.rs::flap_ages`, `crates/orbivisord/src/member.rs::prepare_shutdown`.
  - 결함 의심(중간): 스스로 떠난 노드가 같은 이름으로 다시 합류하면 강제 차단을 둘 수 없다. 지금 동작 — `cluster leave`가 남긴 설정(대장 Q-188)은 옛 id와 같은
    이름으로 있고 합류한 노드는 새 id다. `GET`·`DELETE`는 404, `PUT`은 새로 만들다가 409 `name_taken`이고, 옛 기록을 치우는 API를 찾지 못했다. 까닭 —
    Q-188은 기록이 남는 것만 적었다. 노드 제거의 중간 실패(Q-192) 뒤에도 같다. 앵커 — `crates/orbivisord/src/member.rs::leave`,
    `crates/orbivisor-api/src/node_fence.rs::put_node_fence`, `crates/orbivisor-cluster/src/state_machine.rs::NameTaken`.
  - 결함 의심(낮음): 웹에서 저장하면 `command` 방법의 `on`이 사라진다. 지금 동작 — 대화상자가 `on`을 읽지도 보내지도 않는데 `PUT`은 통째로 바꾼다.
    까닭 — 다른 선택 칸(`system_id`·`ca_pem`)은 지킨다. 지금은 `on`을 쓰는 곳이 없어 잃는 것은 저장된 글뿐이다. 앵커 — `web/src/nodes/fence.ts::fromView`,
    `web/src/nodes/fence.ts::toMethod`.
  - 결함 의심(낮음): `command` 방법의 `on`을 쓰는 곳을 찾지 못했다. 지금 동작 — 깨우기는 강제 차단의 Redfish·IPMI 방법, 하드웨어 감시의 BMC나 전원 관리 설정의
    명령만 쓴다. 까닭 — 칸의 주석은 DPM 깨우기에 쓴다고 한다. 앵커 — `crates/orbivisor-api/src/node_power.rs::bmc_method`,
    `crates/orbivisor-types/src/fence.rs::CommandFence`.
  - 결함 의심(낮음): 방법의 자리와 보낼 곳을 함께 바꾸고 비밀번호를 빼면 400 없이 비밀번호가 지워진다. 지금 동작 — 다시 달라는 판단은 같은 자리의 같은 종류
    방법만 본다. 까닭 — API 설명은 주소나 사용자를 바꾸면 다시 줘야 한다고 한다. 저장된 비밀번호가 다른 곳으로 가지는 않고 답의 `has_password`로 드러난다.
    앵커 — `crates/orbivisor-api/src/node_fence.rs::spec_of`.
  - 결함 의심(낮음): 설정이 없거나 내용이 같으면 `PUT`의 `If-Match`를 비교하지 않는다. 지금 동작 — 남이 지운 설정을 옛 `If-Match`로 다시 만든다. 까닭 — 다른
    내용으로 바꾸거나 지울 때는 비교한다. 하드웨어 설정의 `PUT`도 같다. 앵커 — `crates/orbivisor-api/src/node_fence.rs::put_node_fence`.
  - 결함 의심(낮음): 오프라인 노드에 강제 차단을 두거나 고쳐도 경보는 최대 5분 동안 옛 판정을 쓴다. 지금 동작 — 설정이 없다는 판정도 읽은 때로 적어 5분이 지나야
    다시 본다. 까닭 — 그동안 `detail`은 `no power fencing configured`인데 설정은 있다. HA 검사의 읽기는 5초마다 다시 본다. 앵커 —
    `crates/orbivisor-api/src/alerts/power.rs::refresh`.
  - 결함 의심(낮음): 오프라인 위트니스의 `node_offline` 알림 `detail`이 늘 `power: unknown (still reading the BMC)`다. 지금 동작 — 위트니스의 전원은 읽지
    않는데 읽은 것이 없으면 읽는 중으로 적는다. 까닭 — 위트니스에는 강제 차단을 둘 수 없어 읽기가 시작되지 않는다. 앵커 —
    `crates/orbivisor-api/src/alerts/engine.rs::node_offline`, `crates/orbivisor-api/src/alerts/power.rs::refresh`.
  - 의문(낮음): 유지보수 노드도 리스가 끝나면 전원을 끈다. 켜기로 된 HA VM이 남은 유지보수 노드가 얼리지 않은 채 끊기면 꺼진다. HA 검사의 끄기와 경보의 전원 읽기는
    유지보수 노드를 빼지만, 안내서의 끄지 않는 노드 목록에 유지보수가 없고 리스가 끝난 노드의 복구도 유지보수를 빼지 않는다. 앵커 —
    `crates/orbivisor-api/src/ha.rs::power_off_due`, `crates/orbivisor-api/src/ha_health.rs::power_targets`.
  - 의문(낮음): `ca_pem`이 PEM인지 저장할 때 보지 않아 틀린 값도 200이고 끄거나 읽을 때 실패한다. 이웃 확인에서는 드러난다. AI 도우미 설정은 저장할 때
    본다. 앵커 — `crates/orbivisor-types/src/fence.rs::validate`.
  - 의문(낮음): `url`의 포트가 숫자인지 저장할 때 보지 않아 `https://bmc:abc`도 저장되고 쓸 때 `invalid url`로 실패한다. 앵커 —
    `crates/orbivisor-types/src/fence.rs::validate`, `crates/orbivisor-api/src/power_fence.rs::parse_url`.
  - 의문(낮음): 부탁할 이웃이 없으면 지난 `fence_check`가 기한 없이 남아 `ok`로 보인다(`at`만 오래된다). 설계는 이웃이 없으면 확인하지 않는다고만 적었고, 코드의
    주석은 세 번 실패하면 오류를 쓰는 까닭을 오래된 결과가 남지 않게 하려는 것이라고 한다. 앵커 — `crates/orbivisord/src/fence_watch.rs::check_counting`.
