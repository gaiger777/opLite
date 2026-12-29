# hardware-health

> 기준 main `79184548` (2026-12-27) · 도메인 observe · 계보 계획 82, 93 · 안내서 `docs/guide/hardware.md#무엇을-읽나`

## Purpose

노드마다 자기 전원 공급 장치(PSU)·팬·온도·전압·메모리 ECC·디스크 SMART·RAID를 호스트 안 원천과 자기 BMC에서 읽어 부품마다 건강 단계를
정하고, 단계만 클러스터 상태에 남긴다. 운영자는 API·CLI·웹으로 단계와 지금 값을 보고, 관리자는 BMC 연결과 무시할 부품을 정하며, 나빠진 부품은
하드웨어 경보 조건(`hw_*`)으로 알린다.

## Requirements

### Requirement: 하드웨어 조회는 요약과 지금 값을 함께 준다

API는 그 노드를 볼 수 있는 사용자의 `GET /nodes/{key}/hardware`에 노드 상태의 요약 `hardware`와 그 노드에 5초 안에 물은 지금 값 `live`를 200으로 주고,
지금 값을 얻지 못하면 `live` 대신 까닭 `live_missing`을 주어야 한다(SHALL).

#### Scenario: 지금 값이 있다

- **GIVEN** 역할이 `viewer`인 사용자가 PSU2의 전원이 끊긴 노드를 본다
- **WHEN** `GET /nodes/{key}/hardware`를 부른다
- **THEN** `hardware.overall`은 `critical`이고 `hardware.components[0]`은 `{"kind":"psu","id":"PSU2","health":"critical",…}`다
- **AND** 온도의 `value`·`unit`은 `live.readings`에만 있고 `hardware.components`에는 없으며, `live_missing`은 없다

#### Scenario: 노드에 묻지 못한다

- **WHEN** 위트니스, 오프라인 노드, 하드웨어를 읽지 않는 노드(macOS·옛 판)를 차례로 조회한다
- **THEN** 모두 200이고 `live_missing`은 `unsupported`, `offline`, `unsupported`다
- **AND** 시간을 넘기거나 연결하지 못한 노드는 `unreachable`이다

#### Scenario: 없는 노드와 로그인하지 않은 요청

- **WHEN** 없는 노드를 조회하거나 인증 없이 조회한다
- **THEN** 각각 404와 401이다

#### Scenario: CLI로 본다

- **WHEN** `node hardware show svc01`을 실행한다
- **THEN** 전체 단계, 원천 줄, 이중화, 메모리 오류 수, 마지막 이벤트와 부품 표를 나쁜 것 먼저 보인다
- **AND** 지금 값이 없으면 요약의 부품을 값 없이 보이고 `live values: offline`처럼 까닭을 적는다

#### Scenario: 읽은 때

- **WHEN** 20분 전에 SMART를 읽은 노드를 조회한다
- **THEN** 새로 읽지 않고 노드가 기억한 값을 주며, `live.at`은 답한 때이고 `live.sources`에서 `smart`의 `read_at`은 20분 전이다

### Requirement: 노드는 자기 하드웨어를 원천마다 정한 간격으로 읽는다

Linux에서 도는 위트니스 아닌 노드는 hwmon을 10초, mdraid를 30초, EDAC와 호스트 안 IPMI 센서를 60초, 호스트 안 IPMI 이벤트 기록을 5분, SMART를 30분마다
읽어야 한다(SHALL).

#### Scenario: SMART 읽기가 느리다

- **WHEN** `smartctl`이 디스크 하나에서 오래 걸린다
- **THEN** 디스크는 한 번에 하나씩 읽고, 그동안에도 hwmon은 10초마다 읽는다

#### Scenario: 없던 명령을 깐다

- **GIVEN** `smartctl`이 없어 원천 `smart`가 `unavailable`이다
- **WHEN** 관리자가 명령을 깐다
- **THEN** 노드는 다시 시작하지 않아도 다음 SMART 차례(30분마다)에 명령을 다시 찾아 읽는다

#### Scenario: SMART를 껐다 켠다

- **WHEN** 감시 설정의 `smart`를 `false`에서 `true`로 바꾼다
- **THEN** 30분을 기다리지 않고 다음 회차(10초)에 읽는다

### Requirement: 없는 원천은 오류가 아니고 읽지 못한 원천은 오류다

노드는 장치·커널 모듈·명령이 없거나 꺼 둔 원천을 `unavailable`로, 있는데 읽지 못하거나 시한을 넘긴 원천을 `error`와 120바이트까지의 일반 이유로 적고,
멈춘 읽기 위에 새 읽기를 쌓지 않아야 한다(SHALL).

#### Scenario: 원천이 하나도 없는 호스트

- **WHEN** 센서도 명령도 없는 VM 노드가 하드웨어를 읽는다
- **THEN** 모든 원천이 `unavailable`이고 부품은 없으며 `overall`은 `unknown`이다

#### Scenario: 명령이 없거나 꺼 두었다

- **WHEN** `smartctl`이 없거나 감시 설정의 `smart`가 `false`다
- **THEN** `smart`는 `unavailable`이고 `error`는 각각 `smartctl not found: install smartmontools`, `turned off`다

#### Scenario: 파일 읽기가 멈췄다

- **GIVEN** hwmon 읽기가 5초를 넘겨 `error`가 되었고 아직 끝나지 않았다
- **WHEN** 다음 차례가 온다
- **THEN** 새로 읽지 않고 `error`에 `an earlier read of hwmon is still stuck`을 적으며, 앞 읽기가 끝나면 다시 읽는다

#### Scenario: 바깥 명령이 시한을 넘긴다

- **WHEN** `ipmitool`이나 `smartctl`이 30초 안에 끝나지 않는다
- **THEN** SIGTERM을 보내고 2초 뒤에도 돌면 SIGKILL을 보낸다
- **AND** 표준 출력은 1 MiB까지만 받는다

### Requirement: 전체 단계는 가장 나쁜 부품을 따른다

노드는 요약의 `overall`을 `ok` < `unknown` < `warning` < `critical` 차례에서 가장 나쁜 부품의 단계로 정하고, 무시 목록의 부품은 단계 `ok`·이유
`ignored`로 적어야 한다(SHALL).

#### Scenario: 무시한 부품

- **GIVEN** `PSU2`와 `PSU3`이 `critical`이고 `ignore`에 `PSU3`이 있다
- **WHEN** 요약을 만든다
- **THEN** `overall`은 `critical`, 첫 부품은 `PSU2`이고, `PSU3`은 `ok`·`ignored`다

#### Scenario: 부품이 모두 정상인데 이중화를 잃었다

- **WHEN** 부품은 모두 `ok`이고 `psu_redundancy`가 `lost`다
- **THEN** `overall`은 `warning`이다

#### Scenario: 읽은 것이 없다

- **WHEN** `ok`인 원천이 하나도 없거나 BMC가 닿지 않음이고, 더 나쁜 부품은 없다
- **THEN** `overall`은 `unknown`이다

#### Scenario: 부품이 128개를 넘는다

- **WHEN** 부품이 201개다
- **THEN** 나쁜 것 먼저 128개만 싣고 `truncated`는 `true`다

### Requirement: 커널이 알리는 문턱과 오류로 부품 단계를 정한다

노드는 hwmon·EDAC·mdraid 부품의 단계를 칩의 문턱·알람, DIMM의 ECC 오류 수, 배열의 상태만으로 정하고, 문턱이 없는 온도는 `ok`로 두어야 한다(SHALL).

#### Scenario: 온도

- **GIVEN** `max`는 80 °C, `crit`은 100 °C다
- **WHEN** 85 °C, 101 °C를 읽는다
- **THEN** 각각 `warning`, `critical`이고 이유에는 문턱만 있다(`at or above the critical threshold 100 °C`)

#### Scenario: 팬

- **WHEN** 팬에 알람이 있거나 최솟값보다 느리다
- **THEN** `critical`이다
- **AND** 알람도 최솟값도 없고 0 RPM인 팬은 꽂히지 않은 것으로 보아 부품으로 싣지 않는다(돌던 팬이면 `absent`로 남는다)

#### Scenario: 메모리 오류

- **WHEN** DIMM에 정정 불가 오류가 있거나, 지난 1시간에 정정 오류만 늘었다
- **THEN** 각각 `critical`, `warning`이다

#### Scenario: 소프트웨어 RAID

- **WHEN** 배열의 장치 둘 가운데 하나가 빠져 다시 짓는 중이거나, 배열이 `broken`·`inactive`다
- **THEN** 각각 `warning`(이유 `degraded (1 of 2 devices missing), rebuilding`), `critical`이다

#### Scenario: 전압과 전력

- **WHEN** 전압 센서에 알람이 있거나, 칩이 전력 값을 준다
- **THEN** 전압은 `critical`(이유 `alarm`)이고, 전력은 종류 `other`의 `ok` 부품으로 값만 싣는다

### Requirement: 디스크는 SMART 판정과 늘어난 섹터로 단계를 정한다

노드는 SMART 전체 판정 실패와 NVMe 마모 100 % 이상을 `critical`로, NVMe 경고 비트와 처음 본 값보다 늘어난 재할당·대기·오프라인 정정 불가 섹터를 `warning`으로
정해야 한다(SHALL).

#### Scenario: 이미 섹터가 재할당된 디스크

- **GIVEN** 처음 읽은 디스크의 재할당 섹터가 3이고 전체 판정은 통과다
- **WHEN** 다음에 읽은 값이 7이다
- **THEN** 처음에는 `ok`, 다음에는 `warning`(이유 `reallocated sectors grew`)이다
- **AND** 기준값은 시리얼(없으면 WWN, 장치 이름)로 노드의 파일에 기억해 orbivisord를 다시 시작하거나 장치 이름이 바뀌어도 잇는다

#### Scenario: 잠든 디스크

- **WHEN** `smartctl -n standby`가 디스크가 잠들어 있다고 답한다
- **THEN** 깨우지 않고 지난 값을 두며, 읽은 적이 없으면 `unknown`·`in standby, not read yet`이다

#### Scenario: SMART를 지원하지 않는 디스크

- **WHEN** 디스크가 SMART를 지원하지 않는다
- **THEN** `unknown`이고 이유는 `SMART is not supported`다

### Requirement: BMC가 준 부품의 판정을 그대로 따른다

노드는 IPMI 센서의 상태와 사건 글, Redfish 부품의 `Status`를 그대로 단계로 옮기고, 읽기가 없는 센서와 `Absent`인 부품은 싣지 않아야 한다(SHALL).

#### Scenario: IPMI 센서

- **WHEN** 상태가 `nc`, `cr`, `ns`인 센서와 글이 `Presence detected, Power Supply AC lost`인 PSU를 읽는다
- **THEN** `nc`는 `warning`, `cr`은 `critical`, `ns`는 부품이 아니며, 그 PSU는 `critical`이고 이유는 그 글이다

#### Scenario: Redfish 부품

- **WHEN** PSU의 `Status.HealthRollup`(없으면 `Health`)이 `Warning`이거나, 아는 값이 아니거나, `State`가 `Absent`다
- **THEN** 각각 `warning`(이유 `BMC reports Warning`), `unknown`, 부품이 아님이다

#### Scenario: 새 스키마의 BMC

- **WHEN** 섀시의 `Power`가 404다
- **THEN** `PowerSubsystem`·`ThermalSubsystem`으로 읽고, 다음부터 `Power`를 묻지 않는다

#### Scenario: 시스템이 여럿인 BMC

- **WHEN** `system_id`가 없고 BMC가 시스템 둘을 알린다
- **THEN** 어느 것도 고르지 않고 `the BMC lists 2 systems; set system_id`로 실패하며, `system_id`를 주면 그 시스템을 읽는다

#### Scenario: 이름이 같은 IPMI 센서

- **WHEN** 이름이 `Temp`인 센서 둘을 읽는다
- **THEN** 뒤에 읽은 부품의 id는 `Temp (0Fh)`처럼 센서 번호를 붙인 것이고, `ignore`에도 이 id를 쓴다

### Requirement: 있다가 사라진 디스크·팬·PSU를 남긴다

노드는 한 원천에서 본 디스크·팬·PSU가, 상태가 `ok`인 그 원천의 다음 읽기에서 빠지면 `warning`·이유 `absent`로 남겨야 한다(SHALL).

#### Scenario: PSU를 뽑는다

- **GIVEN** `PSU2`를 `ok`로 읽은 적이 있다
- **WHEN** BMC가 `PSU2`를 `Absent`로 알린다
- **THEN** 요약의 `PSU2`는 `warning`·`absent`다

#### Scenario: 처음부터 빈 슬롯과 다시 꽂은 부품

- **WHEN** 본 적 없는 슬롯이 비어 있거나, 사라졌던 디스크가 다시 읽힌다
- **THEN** 빈 슬롯은 부품으로 싣지 않고, 디스크는 새로 읽은 단계가 된다

#### Scenario: 노드를 다시 시작한다

- **WHEN** 부품이 `absent`인 채 orbivisord를 다시 시작한다
- **THEN** 본 부품의 기억이 없어져 그 부품은 목록에서 빠진다

#### Scenario: 원천을 끈다

- **GIVEN** 디스크 `sda`가 `absent`로 남아 있다
- **WHEN** 감시 설정의 `smart`를 `false`로 바꾼다
- **THEN** 본 디스크의 기억을 지워 `sda`가 목록에서 빠지고, 다시 켜도 `absent`로 나오지 않는다

### Requirement: 전원 이중화는 알린 값과 PSU 수로 정한다

노드는 BMC·IPMI가 이중화 상실을 알리거나 PSU 부품이 둘 이상인데 `ok`가 하나 이하이면 `psu_redundancy`를 `lost`로 적어야 한다(SHALL).

#### Scenario: 둘 가운데 하나가 고장이다

- **GIVEN** BMC는 이중화를 `ok`로 알린다
- **WHEN** PSU 둘 가운데 하나가 `critical`이다
- **THEN** `lost`다

#### Scenario: 셋 가운데 하나가 고장이다

- **WHEN** PSU 셋 가운데 하나만 `critical`이고 BMC가 이중화를 알리지 않는다
- **THEN** `ok`다

#### Scenario: PSU가 하나다

- **WHEN** PSU가 하나이고 BMC가 이중화를 알리지 않는다
- **THEN** `psu_redundancy`를 적지 않는다

### Requirement: 요약은 바뀔 때만 클러스터 상태에 쓴다

노드는 메모리 오류 수 말고 요약의 칸(단계·이유·디스크 마모·원천 상태와 오류 글·이중화·BMC 상태·마지막 이벤트)이 바뀌면 바로, 메모리 오류 수만 바뀌면 마지막 쓰기 뒤 1분이
지나서 요약을 쓰고, 요약에 없는 센서 값만 바뀌면 쓰지 않아야 한다(SHALL).

#### Scenario: 온도 값만 바뀐다

- **WHEN** 문턱을 넘은 온도가 101 °C에서 105 °C가 된다
- **THEN** 이유 글에 값이 없어 요약이 같으므로 쓰지 않는다

#### Scenario: 정정 오류 수만 는다

- **WHEN** 마지막 쓰기 뒤 1분 안에 메모리 컨트롤러의 정정 오류만 5 는다
- **THEN** 바로 쓰지 않고, 1분이 지나면 `memory.corrected_1h`를 5로 쓴다

#### Scenario: 팬에 알람이 뜬다

- **WHEN** 팬의 알람이 켜진다
- **THEN** 그 회차에 바로 쓴다

### Requirement: 이벤트 기록은 처음 읽은 뒤의 새 항목만 싣는다

노드는 IPMI SEL이나 Redfish 로그를 처음 읽을 때 이미 있던 항목은 싣지 않고, 그 뒤에 더해진 `warning` 이상 항목을 지금 값의 `events`(나중에 넣은 것부터 20개)와 요약의
`last_event`에 실어야 한다(SHALL).

#### Scenario: 지난 고장 기록이 있는 서버

- **GIVEN** SEL에 1번 `Failure detected`가 있다
- **WHEN** 노드가 처음 읽고, 5분 뒤 2번 `Power Supply AC lost`가 더해진 기록을 읽는다
- **THEN** 1번은 싣지 않고 2번만 `last_event`가 되며 `level`은 `critical`이다

#### Scenario: 가벼운 항목과 해제 항목

- **WHEN** `Deasserted` 항목이나 `Severity`가 `OK`인 항목이 더해진다
- **THEN** 싣지 않는다

#### Scenario: 기록을 비운다

- **WHEN** SEL을 비워 가장 큰 번호가 마지막으로 본 번호보다 작아진다
- **THEN** 남은 항목을 모두 새것으로 본다

### Requirement: 모든 노드가 hardware-health를 알릴 때만 쓴다

클러스터는 기능 `hardware-health`를 알리지 않은 노드가 있으면 노드 상태에 하드웨어 요약을 쓰지 않고, 감시 설정 저장과 하드웨어
조건(`hw_*`, `node_power_off`, `node_metric`의 `temp_max`·`net_errors`, `speed_drop`이 참인 `node_link_down`)의 규칙 저장을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **WHEN** 새 노드가 하드웨어를 읽는다
- **THEN** 지금 값은 캐시에 있지만 노드 상태에는 요약을 쓰지 않는다

#### Scenario: 설정과 규칙을 저장한다

- **WHEN** 옛 노드가 있는데 `PUT /nodes/{key}/hardware-settings`나 `hw_psu_failed` 규칙 만들기를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

### Requirement: 감시 설정은 cluster.admin만 다룬다

API는 `GET /nodes/{key}/hardware-settings`, `PUT /nodes/{key}/hardware-settings`, `DELETE /nodes/{key}/hardware-settings`,
`POST /nodes/{key}/hardware-settings/test`에 루트 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 운영자가 부른다

- **WHEN** 역할이 `operator`나 `viewer`인 사용자가 네 요청을 부른다
- **THEN** 모두 403이고, `GET /nodes/{key}/hardware`는 200이다

### Requirement: 감시 설정은 노드마다 하나이고 없으면 기본값이다

API는 노드마다 종류 `node-hardware` 설정 하나를 `PUT`으로 통째로 바꾸고, 둔 적이 없으면 BMC 없음·`inband_ipmi` 참·`smart` 참·빈 `ignore`를 `revision` 없이 보여야
한다(SHALL).

#### Scenario: 둔 적이 없는 노드

- **WHEN** `GET /nodes/node2/hardware-settings`를 부른다
- **THEN** 200이고 `{"node":"node2","inband_ipmi":true,"smart":true,"ignore":[]}`다

#### Scenario: 겹친 부품 id

- **WHEN** `ignore`에 `PSU3`을 두 번 적어 저장한다
- **THEN** 한 번만 저장한다

#### Scenario: 두 번 지운다

- **WHEN** 설정이 있는 노드에서 `DELETE /nodes/{key}/hardware-settings`를 두 번 부른다
- **THEN** 처음은 204이고 다음은 404다

#### Scenario: 그 사이 바뀐 설정

- **WHEN** 지금과 다른 `If-Match`로 다른 내용을 저장하거나 지운다
- **THEN** 412다

#### Scenario: 같은 내용을 다시 저장한다

- **WHEN** 저장된 것과 같은 내용을 `PUT`한다
- **THEN** 200이고 `revision`은 오르지 않는다

#### Scenario: 감시 설정이 강제 차단에 쓰인다

- **WHEN** `pdu` 강제 차단에 쓰는 콘센트 목록이 든 감시 설정을 지우거나 다른 목록으로 바꾼다
- **THEN** 409 `outlets_in_fencing`이다. 목록을 없애려면 먼저 `pdu` 차단 방법을 제거해야 한다

### Requirement: 틀린 감시 설정을 저장하지 않는다

API는 위트니스의 설정, 형식이 틀린 BMC 연결, 33개 이상이거나 비었거나 64바이트를 넘거나 제어 문자가 든 `ignore` 항목, 강제 차단 설정에 Redfish·IPMI 방법이 없는
`from_fence`를 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 경로가 든 URL

- **WHEN** `bmc.url`이 `https://bmc/redfish/v1`이다
- **THEN** 400이고 문구는 `bmc: url must be only the scheme, host and port (no path, query or fragment)`이다

#### Scenario: 강제 차단 설정에서 가져온다

- **WHEN** 강제 차단 방법이 없는 노드에 `{"bmc":{"kind":"from_fence"}}`를 저장하고, 명령과 IPMI 방법을 차례로 둔 뒤 다시 저장한다
- **THEN** 처음은 400이고, 다음은 200이며 `bmc`는 `{"kind":"from_fence","method":"ipmi"}`다

#### Scenario: 위트니스

- **WHEN** 위트니스에 설정을 저장한다
- **THEN** 400이다

#### Scenario: 저장하기 전에 다듬는다

- **WHEN** `bmc.url`의 앞뒤에 공백이 있고 `ca_pem`의 줄바꿈이 CRLF다
- **THEN** 공백을 떼고 줄바꿈을 LF로 바꾸어 저장한다

### Requirement: 저장한 BMC 비밀번호는 보이지 않고 같은 BMC에만 쓴다

API는 응답에 비밀번호 대신 `has_password`만 두고 감사와 설정 이력에 비밀번호를 남기지 않으며, 비밀번호가 빠진 요청은 종류·주소·포트·사용자(Redfish는 URL·사용자·CA·`insecure`)가
저장된 것과 같을 때만 저장한 비밀번호를 이어 쓰고, 저장한 비밀번호가 있는데 다르면 400으로 거절해야 한다(SHALL).

#### Scenario: 같은 BMC

- **WHEN** 비밀번호를 빼고 같은 URL·사용자·`insecure`로 저장한다
- **THEN** 200이고 `bmc.has_password`는 `true`다

#### Scenario: 다른 주소나 다른 종류

- **GIVEN** 저장된 BMC에 비밀번호가 있다
- **WHEN** 비밀번호를 빼고 URL만 바꾸거나 Redfish를 같은 주소의 IPMI로 바꾼다
- **THEN** 400이고 문구에 `password must be given again`이 있다

#### Scenario: 비밀번호를 지운다

- **WHEN** `password`를 빈 글로 저장한다
- **THEN** `bmc.has_password`는 `false`다

#### Scenario: 변경 구독

- **WHEN** `GET /watch`로 변경을 구독한다
- **THEN** 종류 `node-hardware`의 사건은 오지 않는다

#### Scenario: BMC가 다른 호스트의 링크를 준다

- **WHEN** 노드가 Redfish를 읽는데 BMC가 다른 출처(scheme·호스트·포트)를 가리키는 링크를 준다
- **THEN** 그 링크로 요청을 보내지 않고 `the BMC lists a link on another host`로 실패한다
- **AND** 리다이렉트도 따르지 않는다

### Requirement: BMC가 있으면 호스트 안 IPMI를 읽지 않는다

노드는 설정한 BMC를 자기가 직접 읽는 동안 호스트 안 IPMI를 읽지 않으며, 비밀번호를 상태·지금 값·명령 인자에 두지 않아야 한다(SHALL).

#### Scenario: Redfish BMC를 둔다

- **WHEN** `/dev/ipmi0`가 있는 노드에 Redfish BMC를 둔다
- **THEN** 원천은 `redfish`이고 `ipmi`는 없으며, PSU·팬·온도·저장 장치 컨트롤러·메모리를 BMC에서 읽는다

#### Scenario: 강제 차단 계정으로 읽는다

- **GIVEN** `bmc`는 `from_fence`이고 강제 차단의 첫 BMC 방법은 IPMI다
- **WHEN** 노드가 BMC를 읽는다
- **THEN** 비밀번호는 `ipmitool`의 인자가 아니라 환경 변수 `IPMI_PASSWORD`로 준다
- **AND** 원천 `ipmi`는 `ok`이고 `error`에 강제 차단 계정으로 읽는다고 적는다

#### Scenario: 가져올 방법이 사라졌다

- **WHEN** `from_fence`인데 강제 차단 설정에 Redfish·IPMI 방법이 없다
- **THEN** 원천 `redfish`가 `error`이고 `error`는 `from_fence`로 시작한다
- **AND** 읽을 BMC가 없으므로 `inband_ipmi`가 참이면 호스트 안 IPMI를 읽는다

#### Scenario: 읽는 중에 설정을 바꾸거나 지운다

- **WHEN** BMC를 읽는 중에 BMC 설정이 바뀌거나 지워진다(`from_fence`면 강제 차단 설정이 바뀔 때도)
- **THEN** 도는 읽기를 취소해 옛 BMC의 결과를 쓰지 않고, 다음 회차(10초)에 새 BMC를 읽는다
- **AND** BMC를 지웠으면 `inband_ipmi`가 참일 때 호스트 안 IPMI를 다시 읽는다

### Requirement: BMC 하나에 한 번에 하나씩 시간당 180번까지만 묻는다

노드는 BMC에 동시에 하나씩만 물으며 Redfish의 전체 상태와 IPMI의 센서를 60초, Redfish의 상세를 10분 또는 전체 상태가 바뀔 때, 이벤트 기록을 5분마다 읽고, 이 읽기의 Redfish 요청을
한 시간에 180번 안으로 지켜야 한다(SHALL).

#### Scenario: 전체 상태가 바뀐다

- **WHEN** Redfish의 `HealthRollup`이 `OK`에서 `Critical`이 된다
- **THEN** 10분을 기다리지 않고 상세를 다시 읽는다

#### Scenario: 상한에 가까워진다

- **WHEN** 읽기가 잦아 한 시간의 요청이 상한에 가까워진다
- **THEN** 남은 요청이 30개보다 적으면 전력을, 20개보다 적으면 상세를, 5개보다 적으면 이벤트 기록을 읽지 않으며, 요청은 180번을 넘지 않는다

#### Scenario: 연결 시험과 겹친다

- **WHEN** 읽는 중에 연결 시험을 부른다
- **THEN** 시험은 앞 읽기가 끝난 뒤 BMC에 묻는다

### Requirement: 세 번 이어 실패한 BMC를 닿지 않음으로 적는다

노드는 BMC 읽기가 실패하면 1·2·4·8분, 그 뒤 10분을 기다려 다시 읽고, 세 번 이어 실패하면 `bmc.reachable`을 `false`로, 원천을 `error`로 적으며 마지막 부품을 그대로
두어야 한다(SHALL).

#### Scenario: 비밀번호가 틀렸다

- **GIVEN** 앞서 읽힌 BMC가 있다
- **WHEN** 그 BMC가 401로 세 번 답한다
- **THEN** 두 번째까지 `reachable`은 `true`이고, 세 번째에 `false`이며 `error`는 `GET returned 401 Unauthorized`다
- **AND** 오류에 비밀번호와 주소가 없다

#### Scenario: 상세만 읽지 못한다

- **WHEN** 전체 상태는 읽었지만 상세가 404다
- **THEN** `reachable`은 `true`이고 원천은 `ok`이며, 원천의 `error`에 `details: GET returned 404`로 시작하는 까닭만 적는다

### Requirement: 클러스터와 끊긴 노드는 BMC를 읽지 않는다

노드는 자기 HA 리스가 오래되면 도는 주기 읽기를 취소하고, 리스가 돌아올 때까지 BMC의 주기 읽기를 멈춰야 한다(SHALL).

#### Scenario: 리스가 끊겼다 돌아온다

- **WHEN** 리스가 오래되었다가 다시 새로워진다
- **THEN** 끊긴 동안 요청은 0번이고 원천은 `unavailable`이며 `error`는 `paused: this node's HA lease is stale (cut off from the cluster)`다
- **AND** 돌아오면 곧바로 다시 읽는다

### Requirement: 연결 시험은 그 노드가 저장된 설정으로 읽는다

API는 `POST /nodes/{key}/hardware-settings/test`를 받으면 그 노드가 저장된 BMC 설정으로 한 번 읽은 결과를 200으로 주고, 시험을 맡길 수 없으면 까닭에 맞는 오류로 거절해야
한다(SHALL).

#### Scenario: BMC가 거절한다

- **WHEN** 노드가 BMC에서 401을 받는다
- **THEN** 200이고 `reachable`은 `false`, `error`는 `GET returned 401 Unauthorized`다

#### Scenario: 시험할 수 없다

- **WHEN** BMC 설정이 없거나, 노드가 오프라인이거나, 노드가 하드웨어를 읽지 않거나, 노드가 70초 안에 답하지 않는다
- **THEN** 각각 404, 409 `node_offline`, 409 `hardware_unsupported`, 502 `bmc_test_failed`다

#### Scenario: CLI로 시험한다

- **WHEN** `node hardware test svc01`의 결과가 `reachable: false`다
- **THEN** 명령은 `node svc01: redfish BMC unreachable: GET returned 401 Unauthorized` 오류로 끝난다
- **AND** `--output json`이면 결과를 그대로 내고 정상으로 끝난다

#### Scenario: 위트니스의 다른 요청

- **WHEN** 위트니스에 연결 시험, `GET /nodes/{key}/hardware-settings`를 차례로 부른다
- **THEN** 연결 시험은 400이고 조회는 200에 기본값이다

#### Scenario: 시험 결과의 칸

- **WHEN** 연결 시험이 BMC에 닿는다
- **THEN** `reachable`은 `true`이고, Redfish면 `health`는 시스템의 전체 상태, `power`는 `PowerState`(예: `On`)다
- **AND** IPMI면 `health`는 센서의 가장 나쁜 단계이고 `power`는 없다

### Requirement: 하드웨어 조건은 믿을 수 있는 요약만 본다

경보 엔진은 `hw_*` 조건을 노드 상태의 하드웨어 요약만으로 판정하고, 오프라인·유지보수 노드와 요약이 없는 노드는 참도 거짓도 아닌 모름으로 두어야 한다(SHALL).

#### Scenario: 유지보수 노드

- **GIVEN** `PSU1`이 `critical`인 노드가 유지보수 중이다
- **WHEN** `hw_psu_failed`를 판정한다
- **THEN** 모름이고, 이미 울린 경보는 풀지도 되풀이해 알리지도 않는다

#### Scenario: 부품이 없는 노드

- **WHEN** 원천이 없어 부품이 없는 온라인 노드를 판정한다
- **THEN** 거짓이다

### Requirement: 하드웨어 조건마다 정한 부품과 단계로 판정한다

경보 엔진은 `hw_psu_failed`·`hw_fan_failed`를 `critical`에서, `hw_raid_degraded`를 `warning` 이상에서, `hw_temperature`·`hw_disk_failing`·`hw_sensor`를 규칙의 `level`(기본
`critical`) 이상에서 참으로 보고, 단계 `unknown`은 어느 `level`도 넘지 않은 것으로 보아야 한다(SHALL).

#### Scenario: 온도와 팬

- **WHEN** 온도 `CPU1`이 `warning`, `CPU2`가 `unknown`, 팬 `Fan1`이 `warning`이다
- **THEN** `level`이 `warning`인 `hw_temperature`는 `CPU1`만으로 참이고, 기본 `hw_temperature`와 `hw_fan_failed`는 거짓이다

#### Scenario: 디스크의 마모

- **WHEN** 단계가 `ok`인 `nvme0n1`의 마모가 93 %이고 `wear_percent`는 기본 90이다
- **THEN** `hw_disk_failing`은 참이고 설명은 `nvme0n1: wear 93%`다

#### Scenario: 메모리 오류

- **WHEN** 메모리 부품이 `critical`이거나(BMC의 판정 포함), 누적 정정 불가 오류가 0보다 크거나, 지난 1시간 정정 오류가 `corrected_per_hour`(기본 10) 이상이다
- **THEN** `hw_memory_errors`는 참이고, `corrected_per_hour`가 0이면 정정 오류 수를 보지 않는다

#### Scenario: 이중화와 BMC

- **WHEN** PSU 둘 가운데 하나가 고장이거나, BMC가 세 번 이어 닿지 않았다
- **THEN** 각각 `hw_psu_redundancy_lost`(`PSU redundancy lost (1 of 2 PSUs ok): PSU2: no input power`)와 `hw_bmc_unreachable`(`BMC unreachable: GET timed out`)이 참이다

#### Scenario: 그 밖의 센서

- **WHEN** `hw_sensor`의 `kinds`가 비어 있다
- **THEN** 전압·프로세서·섀시·그 밖의 센서만 본다

#### Scenario: 틀린 칸

- **WHEN** `wear_percent`가 0이거나, `corrected_per_hour`가 100001이거나, `kinds`에 같은 종류가 두 번 있다
- **THEN** 규칙을 저장하지 않고 400 `invalid_request`다

### Requirement: 조건 하나짜리 하드웨어 규칙은 부품마다 경보를 낸다

리더는 조건이 `hw_*` 상태 조건 하나인 규칙에서 맞은 부품마다 `subject.component`가 그 부품인 경보를 하나씩 내고, 이중화·BMC처럼 부품이 없는 발견은 노드에 하나로 내야
한다(SHALL).

#### Scenario: PSU 하나가 고장 났다가 낫는다

- **GIVEN** 이름이 `psu`인 `hw_psu_failed` 규칙과 `hw_psu_redundancy_lost` 규칙이 있다
- **WHEN** `svc01`의 `PSU2`가 `critical`이 된다
- **THEN** 앞의 경보는 제목이 `psu on svc01/PSU2`로 끝나고 `component`가 `PSU2`이며, 뒤의 경보에는 `component`가 없다
- **AND** `PSU2`가 `ok`로 돌아오면 60초 뒤 두 경보가 풀린다

#### Scenario: 조건 트리 안의 하드웨어 조건

- **WHEN** `hw_fan_failed`와 `hw_temperature`를 `any`로 묶은 규칙이 `Fan3`으로 참이 된다
- **THEN** 노드에 경보 하나이고 `matched[0].text`가 `hw.fan_failed: Fan3 critical`이다

#### Scenario: 한 대상에 발견이 둘이다

- **WHEN** DIMM 이름이 없는 정정 불가 오류가 2이고 지난 1시간의 정정 오류가 30(기준 10)이다
- **THEN** 노드에 경보 하나이고 설명은 `2 uncorrected ECC errors; 30 corrected ECC errors in the last hour (limit 10)`이다

### Requirement: hw_event는 새 이벤트를 한 번 알린다

리더는 `hw_event` 규칙에서 노드 요약의 `last_event`가 `level`(기본 `critical`) 이상이고 앞서 본 것보다 뒤의 것이면, 같은 글을 되풀이 간격 안에 보내지
않은 한 그 항목 글로 한 번 알려야 한다(SHALL).

#### Scenario: PSU의 전원이 끊긴다

- **WHEN** 온라인 노드의 `last_event`가 `critical`인 `PSU2 lost AC input`으로 바뀐다
- **THEN** 그 노드를 대상으로 상태가 `event`인 알림이 한 번 가고 `detail`은 그 글이다

#### Scenario: 리더가 바뀐다

- **WHEN** 리더가 그 노드에서 처음 보는 `last_event`가 60초보다 오래되었다
- **THEN** 알리지 않는다

### Requirement: CLI는 읽은 설정을 고쳐 판과 함께 저장한다

CLI의 `node hardware set`과 `node hardware ignore`는 지금 설정을 읽어 옵션을 준 칸만(BMC는 연결 한 덩어리로) 바꾸고 읽은 `revision`을 `If-Match`로 보내며, 비밀번호는 `--password-stdin`으로만
받아야 한다(SHALL).

#### Scenario: 무시할 부품을 더한다

- **GIVEN** 판 7의 설정에 Redfish BMC와 `ignore: ["PSU3"]`이 있다
- **WHEN** `node hardware ignore svc01 Fan9`를 실행한다
- **THEN** `ignore`는 `["PSU3","Fan9"]`이고 BMC는 비밀번호 없이 그대로 보낸다

#### Scenario: BMC를 바꾼다

- **WHEN** `node hardware set svc01 --ipmi 10.0.9.12 --user ro --port 624 --password-stdin`을 실행한다
- **THEN** 비밀번호를 담은 IPMI 설정을 `If-Match: 7`로 보내고 `ignore`·`inband_ipmi`·`smart`는 그대로다
- **AND** BMC 칸은 새로 만들므로 `--redfish`에 `--insecure`·`--ca-file`·`--system-id`를 주지 않으면 앞 설정의 그 값은 남지 않는다

#### Scenario: 비밀번호를 쓸 곳이 없다

- **WHEN** `--no-bmc`와 `--password-stdin`을 함께 준다
- **THEN** 저장하지 않고 `--password-stdin needs --redfish or --ipmi`로 끝난다

#### Scenario: 빼기와 옵션 검사

- **WHEN** `node hardware ignore svc01 PSU3 --remove`를 실행한다
- **THEN** `ignore`에서 `PSU3`만 뺀다
- **AND** `--redfish`·`--ipmi`에 `--user`가 없거나 `--redfish`·`--ipmi`·`--from-fence`·`--no-bmc` 가운데 둘을 주면 요청을 보내지 않고 끝난다

### Requirement: 선언형 문서도 저장한 비밀번호를 같은 BMC에만 쓴다

선언 적용은 `NodeHardware` 문서의 `bmc.password`가 `secretRef`이면 BMC의 종류·주소·포트·사용자·CA·`insecure`가 저장된 것과 같을 때만 저장한 비밀번호로 채우고, 다르면
`secret_target_changed`로 막아야 한다(SHALL).

#### Scenario: 주소를 바꾼 문서

- **WHEN** `secretRef`를 둔 채 `bmc.url`만 바꾼 문서로 계획을 세운다
- **THEN** 그 단계가 막히고 문제의 코드는 `secret_target_changed`다

#### Scenario: CA의 끝 줄바꿈만 다르다

- **WHEN** `ca_pem`의 줄바꿈이 CRLF이거나 끝에 빈 줄이 있다
- **THEN** 같은 BMC로 보아 막지 않는다

#### Scenario: Terraform

- **WHEN** Terraform `orbivisor_node_hardware`로 설정을 둔다
- **THEN** 비밀번호는 상태에 남지 않는 `bmc_password_wo`로 준다

### Requirement: 웹의 하드웨어 탭은 보일 때만 다시 묻는다

웹은 모든 노드가 `hardware-health`를 알릴 때 노드 상세의 하드웨어 탭에서 부품을 묶어 보이고, 탭이 열려 있고 문서가 보일 때만 10초마다 다시 읽어야 한다(SHALL).

#### Scenario: 탭을 옮긴다

- **WHEN** 사용자가 하드웨어 탭을 열었다가 VM 탭으로 옮긴다
- **THEN** 열기 전에는 묻지 않고, 옮긴 뒤에는 멈춘다

#### Scenario: 옛 노드나 위트니스

- **WHEN** 옛 노드가 있거나 그 노드가 위트니스다
- **THEN** 묻지 않고 까닭을 보이며, 옛 노드면 그 이름을 적는다

#### Scenario: 노드가 오프라인이다

- **WHEN** `live_missing`이 `offline`이다
- **THEN** 마지막 요약의 단계를 값 없이 보이고 지금 값이 없는 까닭을 적는다

#### Scenario: 탭이 보이는 것

- **GIVEN** PSU 셋 가운데 `PSU2`가 `critical`, `PSU3`이 무시한 부품이고, BMC가 이중화 상실을 알렸다
- **WHEN** 하드웨어 탭을 연다
- **THEN** 전원 묶음의 띠는 `1 of 2 OK`와 `redundancy lost`이고, 차례는 `PSU2`, `PSU1`, 흐리게 보이는 `PSU3`이다
- **AND** 원천 줄, 메모리 ECC 줄, 디스크의 SMART 요약, 최근 이벤트를 보이고, 부품이 128개를 넘으면 가장 나쁜 128개만 보인다고 적는다

#### Scenario: 이 부품 경보 만들기

- **WHEN** 경보 규칙을 쓸 수 있는 사용자가 `node-a`의 `PSU2` 줄에서 경보 만들기를 누른다
- **THEN** 조건 `hw.psu_failed`, 노드 `node-a`, 이름 `hw-node-a-psu2`(63자까지)를 채운 새 규칙 화면이 열린다
- **AND** 규칙을 쓸 권한이 없으면 이 단추가 없다

### Requirement: 웹의 BMC 설정은 저장된 연결만 시험한다

웹의 BMC 설정 대화상자는 고친 것이 없고 저장된 BMC가 있을 때만 연결 시험을 열고, 저장은 고치기 시작한 판을 `If-Match`로 보내야 한다(SHALL).

#### Scenario: 비밀번호 칸을 비운다

- **WHEN** 비밀번호를 비운 채 무시할 부품만 고쳐 저장한다
- **THEN** 본문에 `password`가 없다

#### Scenario: BMC의 사용자나 주소를 바꾼다

- **WHEN** 저장된 비밀번호가 있는 BMC의 사용자나 주소를 비밀번호 없이 바꾼다
- **THEN** 보내지 않고 비밀번호를 다시 넣으라고 한다

#### Scenario: 강제 차단 설정을 고른다

- **WHEN** 연결 방법이 강제 차단 설정이다(고르거나 이미 저장돼 있다)
- **THEN** 전원 권한이 있는 계정으로 센서를 읽는다고 경고한다

#### Scenario: 여는 권한과 지우기

- **WHEN** 루트 `cluster.admin`이 있는 사용자가 판 7의 설정을 대화상자에서 지운다
- **THEN** `If-Match: 7`로 지운다
- **AND** 루트 `cluster.admin`이 없으면 대화상자를 여는 단추가 없다

#### Scenario: 고치지 않는 전력 설정

- **GIVEN** 설정의 `power`가 `{"source":"rapl","rapl_overhead_w":60}`이다
- **WHEN** 대화상자에서 무시할 부품만 고쳐 저장한다
- **THEN** 통째로 바꾸는 `PUT`의 본문에 `power`를 받은 그대로 다시 싣는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 하드웨어 조회는 요약과 지금 값을 함께 준다 | `crates/orbivisor-api/src/node_hardware.rs::get_node_hardware` `crates/orbivisor-api/src/node_hardware.rs::read_live` `crates/orbivisorctl/src/hardware.rs::print_hardware` | `crates/orbivisor-api/tests/node_hardware.rs::node_hardware_shows_the_summary_and_the_live_values` `crates/orbivisor-api/tests/node_hardware.rs::live_values_are_missing_for_offline_witness_and_unsupported_nodes` `crates/orbivisor-peer/tests/grpc.rs::the_live_hardware_is_read_from_another_node` `crates/orbivisorctl/src/hardware.rs::shows_the_summary_and_live_values` `crates/orbivisorctl/src/hardware.rs::a_node_without_a_summary_says_so` | 시험 |
| 노드는 자기 하드웨어를 원천마다 정한 간격으로 읽는다 | `crates/orbivisord/src/hardware/mod.rs::round` `crates/orbivisord/src/hardware/mod.rs::start_smart` `crates/orbivisord/src/hardware/mod.rs::load_settings` `crates/orbivisord/src/config.rs::hardware_config` `crates/orbivisord/src/member.rs::start_witness` | — | 코드 |
| 없는 원천은 오류가 아니고 읽지 못한 원천은 오류다 | `crates/orbivisord/src/hardware/mod.rs::blocking` `crates/orbivisord/src/hardware/mod.rs::start_ipmi` `crates/orbivisord/src/hardware/command.rs::run` | `crates/orbivisord/src/hardware/mod.rs::a_bare_host_has_no_sources_and_no_errors` `crates/orbivisord/src/hardware/mod.rs::a_stuck_file_read_is_not_stacked` `crates/orbivisord/src/hardware/command.rs::runs_with_a_limit_and_keeps_non_zero_output` `crates/orbivisord/src/hardware/command.rs::output_is_capped` | 시험 |
| 전체 단계는 가장 나쁜 부품을 따른다 | `crates/orbivisor-types/src/hardware.rs::summarize` `crates/orbivisor-types/src/hardware.rs::effective` | `crates/orbivisor-types/src/hardware.rs::summary_puts_the_worst_first_and_drops_values` `crates/orbivisor-types/src/hardware.rs::nothing_read_is_unknown_and_lost_redundancy_warns` `crates/orbivisor-types/src/hardware.rs::components_are_capped` | 시험 |
| 커널이 알리는 문턱과 오류로 부품 단계를 정한다 | `crates/orbivisord/src/hardware/sysfs.rs::temp_health` `crates/orbivisord/src/hardware/sysfs.rs::fan_health` `crates/orbivisord/src/hardware/sysfs.rs::dimm_health` `crates/orbivisord/src/hardware/sysfs.rs::md_health` | `crates/orbivisord/src/hardware/sysfs.rs::temperature_follows_the_chip_thresholds` `crates/orbivisord/src/hardware/sysfs.rs::fans_without_a_minimum_at_zero_are_not_parts` `crates/orbivisord/src/hardware/sysfs.rs::reads_edac_counts` `crates/orbivisord/src/hardware/sysfs.rs::reads_md_arrays` `crates/orbivisord/src/hardware/sysfs.rs::reads_hwmon_chips` | 시험 (실기 미확인) |
| 디스크는 SMART 판정과 늘어난 섹터로 단계를 정한다 | `crates/orbivisord/src/hardware/smart.rs::judge` `crates/orbivisord/src/hardware/smart.rs::baseline_key` `crates/orbivisord/src/hardware/mod.rs::take_smart` | `crates/orbivisord/src/hardware/mod.rs::smart_sectors_warn_when_they_grow_past_the_remembered_value` `crates/orbivisord/src/hardware/smart.rs::nvme_wear_and_failures` `crates/orbivisord/src/hardware/smart.rs::standby_and_unsupported` | 시험 (실기 미확인) |
| BMC가 준 부품의 판정을 그대로 따른다 | `crates/orbivisord/src/hardware/ipmi.rs::parse_sdr` `crates/orbivisord/src/hardware/redfish.rs::status_health` `crates/orbivisord/src/hardware/redfish.rs::detail` | `crates/orbivisord/src/hardware/ipmi.rs::sensors_take_their_kind_health_and_value` `crates/orbivisord/src/hardware/redfish.rs::old_power_and_thermal` `crates/orbivisord/src/hardware/redfish.rs::new_schema_members_and_metrics` `crates/orbivisord/src/hardware/mod.rs::the_new_redfish_schema_is_read` | 시험 (실기 미확인) |
| 있다가 사라진 디스크·팬·PSU를 남긴다 | `crates/orbivisord/src/hardware/mod.rs::keep_absent` | `crates/orbivisord/src/hardware/mod.rs::vanished_disks_and_fans_stay_as_absent` `crates/orbivisord/src/hardware/mod.rs::the_redfish_bmc_is_read_without_leaking_the_password` | 시험 (실기 미확인) |
| 전원 이중화는 알린 값과 PSU 수로 정한다 | `crates/orbivisord/src/hardware/mod.rs::psu_redundancy` | `crates/orbivisord/src/hardware/mod.rs::psu_redundancy_follows_the_psu_count` | 시험 (실기 미확인) |
| 요약은 바뀔 때만 클러스터 상태에 쓴다 | `crates/orbivisor-types/src/hardware.rs::write_decision` `crates/orbivisord/src/hardware/mod.rs::write` | `crates/orbivisord/src/hardware/mod.rs::writes_the_summary_only_when_it_changes` `crates/orbivisord/src/hardware/mod.rs::a_value_only_change_writes_nothing` `crates/orbivisor-types/src/hardware.rs::writes_only_on_change_and_batches_error_counts` | 시험 |
| 이벤트 기록은 처음 읽은 뒤의 새 항목만 싣는다 | `crates/orbivisord/src/hardware/ipmi.rs::new_entries` `crates/orbivisord/src/hardware/redfish.rs::fresh_entries` `crates/orbivisord/src/hardware/mod.rs::take_ipmi` | `crates/orbivisord/src/hardware/ipmi.rs::sel_reports_only_new_entries` `crates/orbivisord/src/hardware/redfish.rs::seen_entries_forget_the_oldest_first` `crates/orbivisord/src/hardware/mod.rs::writes_the_summary_only_when_it_changes` | 시험 (실기 미확인) |
| 모든 노드가 hardware-health를 알릴 때만 쓴다 | `crates/orbivisord/src/hardware/mod.rs::ready` `crates/orbivisor-api/src/node_hardware.rs::put_hardware_settings` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisord/src/hardware/mod.rs::nothing_is_written_until_every_node_knows_hardware_health` `crates/orbivisor-api/tests/node_hardware.rs::witnesses_and_old_clusters_are_refused_settings` `crates/orbivisor-api/tests/alerts.rs::hardware_defaults_wait_for_every_node` | 시험 |
| 감시 설정은 cluster.admin만 다룬다 | `crates/orbivisor-api/src/node_hardware.rs::get_hardware_settings` `crates/orbivisor-api/src/node_hardware.rs::test_hardware_settings` | `crates/orbivisor-api/tests/node_hardware.rs::only_admins_handle_hardware_settings` | 시험 |
| 감시 설정은 노드마다 하나이고 없으면 기본값이다 | `crates/orbivisor-api/src/node_hardware.rs::put_hardware_settings` `crates/orbivisor-api/src/node_hardware.rs::delete_hardware_settings` `crates/orbivisor-api/src/node_hardware.rs::settings_view` `crates/orbivisor-api/src/node_hardware.rs::check_fenced_outlets` `crates/orbivisor-api/src/node_fence.rs::uses_pdu` | `crates/orbivisor-api/tests/node_hardware.rs::settings_never_show_the_bmc_password` `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_needs_every_mapped_outlet_and_keeps_it` | 시험 |
| 틀린 감시 설정을 저장하지 않는다 | `crates/orbivisor-types/src/node_hardware.rs::validate` `crates/orbivisor-api/src/node_hardware.rs::watched` `crates/orbivisor-api/src/node_hardware.rs::put_hardware_settings` | `crates/orbivisor-types/src/node_hardware.rs::validates_like_fencing` `crates/orbivisor-api/tests/node_hardware.rs::from_fence_needs_a_bmc_fencing_method` `crates/orbivisor-api/tests/node_hardware.rs::witnesses_and_old_clusters_are_refused_settings` | 시험 |
| 저장한 BMC 비밀번호는 보이지 않고 같은 BMC에만 쓴다 | `crates/orbivisor-api/src/node_hardware.rs::settings_of` `crates/orbivisor-api/src/node_fence.rs::same_target` `crates/orbivisord/src/hardware/redfish.rs::url` | `crates/orbivisor-api/tests/node_hardware.rs::settings_never_show_the_bmc_password` | 시험 |
| BMC가 있으면 호스트 안 IPMI를 읽지 않는다 | `crates/orbivisord/src/hardware/mod.rs::load_settings` `crates/orbivisord/src/hardware/mod.rs::step_bmc` `crates/orbivisor-types/src/node_hardware.rs::resolve` | `crates/orbivisord/src/hardware/mod.rs::the_redfish_bmc_is_read_without_leaking_the_password` `crates/orbivisord/src/hardware/mod.rs::from_fence_reads_ipmi_over_lan_with_the_password_in_the_environment` | 시험 (실기 미확인) |
| BMC 하나에 한 번에 하나씩 시간당 180번까지만 묻는다 | `crates/orbivisord/src/hardware/bmc.rs::step` `crates/orbivisord/src/hardware/bmc.rs::round` `crates/orbivisord/src/hardware/redfish.rs::Budget` | `crates/orbivisord/src/hardware/mod.rs::bmc_requests_stay_under_the_hourly_cap` `crates/orbivisord/src/hardware/mod.rs::power_reads_stay_in_the_budget_and_do_not_starve_the_details` `crates/orbivisord/src/hardware/mod.rs::the_redfish_bmc_is_read_without_leaking_the_password` | 시험 (실기 미확인) |
| 세 번 이어 실패한 BMC를 닿지 않음으로 적는다 | `crates/orbivisord/src/hardware/bmc.rs::take` `crates/orbivisord/src/hardware/mod.rs::step_bmc` | `crates/orbivisord/src/hardware/mod.rs::a_refusing_bmc_becomes_unreachable_after_three_failures` `crates/orbivisord/src/hardware/mod.rs::a_failing_detail_does_not_make_the_bmc_unreachable` | 시험 (실기 미확인) |
| 클러스터와 끊긴 노드는 BMC를 읽지 않는다 | `crates/orbivisord/src/hardware/mod.rs::step_bmc` `crates/orbivisord/src/hardware/bmc.rs::pause` | `crates/orbivisord/src/hardware/mod.rs::a_stale_lease_pauses_the_bmc` | 시험 |
| 연결 시험은 그 노드가 저장된 설정으로 읽는다 | `crates/orbivisor-api/src/node_hardware.rs::test_hardware_settings` `crates/orbivisord/src/hardware/bmc.rs::test` `crates/orbivisorctl/src/hardware.rs::node_hardware_test` | `crates/orbivisor-api/tests/node_hardware.rs::the_bmc_test_runs_on_the_node_itself` `crates/orbivisorctl/src/hardware.rs::set_ignore_and_test_keep_the_rest` | 시험 (실기 미확인) |
| 하드웨어 조건은 믿을 수 있는 요약만 본다 | `crates/orbivisor-types/src/alert/hw.rs::status` `crates/orbivisor-api/src/alerts/engine.rs::hw_rule_findings` | `crates/orbivisor-types/src/alert/hw.rs::unknown_without_a_fresh_summary_and_false_without_parts` | 시험 |
| 하드웨어 조건마다 정한 부품과 단계로 판정한다 | `crates/orbivisor-types/src/alert/hw.rs::raw_findings` `crates/orbivisor-types/src/alert.rs::met_by` | `crates/orbivisor-types/src/alert/hw.rs::parts_per_component_and_levels` `crates/orbivisor-types/src/alert/hw.rs::disks_by_level_or_wear` `crates/orbivisor-types/src/alert/hw.rs::memory_errors_uncorrected_or_corrected_rate` `crates/orbivisor-types/src/alert/hw.rs::psu_redundancy_from_the_bmc_or_the_count` `crates/orbivisor-types/src/alert.rs::hardware_conditions` `crates/orbivisor-types/src/alert/hw.rs::bmc_and_events` | 시험 |
| 조건 하나짜리 하드웨어 규칙은 부품마다 경보를 낸다 | `crates/orbivisor-api/src/alerts/engine.rs::hw_rule_findings` `crates/orbivisor-api/src/alerts/trees.rs::hw_leaf` | `crates/orbivisor-api/tests/alerts.rs::hardware_alerts_fire_per_component_and_resolve` | 시험 |
| hw_event는 새 이벤트를 한 번 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::hw_event_findings` `crates/orbivisor-types/src/alert/hw.rs::last_event` | — | 코드 |
| CLI는 읽은 설정을 고쳐 판과 함께 저장한다 | `crates/orbivisorctl/src/hardware.rs::put_settings` `crates/orbivisorctl/src/hardware.rs::node_hardware_set` `crates/orbivisorctl/src/hardware.rs::node_hardware_ignore` | `crates/orbivisorctl/src/hardware.rs::set_ignore_and_test_keep_the_rest` | 시험 |
| 선언형 문서도 저장한 비밀번호를 같은 BMC에만 쓴다 | `crates/orbivisor-api/src/declarative/kinds/node_hardware.rs::keep_server_fields` `crates/orbivisor-api/src/node_hardware.rs::tidy_bmc` `terraform/internal/resources/kinds.go::KindByType` | `crates/orbivisor-api/tests/node_hardware.rs::a_declared_secret_ref_keeps_the_password_only_for_the_same_bmc` | 시험 |
| 웹의 하드웨어 탭은 보일 때만 다시 묻는다 | `web/src/hardware/HardwareTab.tsx::HardwareTab` `web/src/hardware/model.ts::pollInterval` `web/src/hardware/model.ts::ruleLink` | `web/src/hardware/HardwareTab.test.tsx` `web/src/hardware/surfaces.test.tsx` | 시험 |
| 웹의 BMC 설정은 저장된 연결만 시험한다 | `web/src/hardware/BmcDialog.tsx::BmcDialog` `web/src/hardware/BmcDialog.tsx::formErrors` `web/src/hardware/BmcDialog.tsx::specOf` | `web/src/hardware/BmcDialog.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md` 7절(계획 82 — 원천, 요약의 쓰기 규칙, BMC 연결, `hw_*` 조건)과 그 뒤 리뷰 1·2의
  고침(이유 글에서 값 빼기, 사라진 부품, 리스가 오래된 노드의 멈춤, 빈 PSU 슬롯). 계획 93은 전력 읽기를 더하며 시간당 요청 상한을 180으로 올렸다.
- **실기 미확인**(`docs/guide/hardware.md` "한계" — 실제 BMC를 확인하지 않았고, 실험실은 VM이라 hwmon·EDAC·SMART·IPMI가 모두 가짜다):
  - 실제 BMC(Redfish·IPMI)의 센서·이벤트 기록·이중화 읽기와 BMC가 요청 수를 견디는지. `docs/hcl.md` "BMC·펜싱·전원"도 미시험이라고 적는다.
  - 실제 디스크의 SMART와 메모리의 EDAC 읽기. `docs/hcl.md`의 디스크 줄도 가짜 `smartctl`로 시험했다고 적는다.
  - 실제 hwmon 센서는 대장 U-117과 같은 근거다.
- **문서와 코드의 차이**:
  - `docs/guide/hardware.md` "BMC 연결"의 연결 시험 — 읽지 못하면 502 `bmc_test_failed` — BMC가 거절하거나 답하지 않으면 200에 `reachable: false`와 `error`다. 502는 노드가
    답하지 않거나, 노드와 이어지지 않거나, `from_fence`를 풀지 못할 때다.
  - 같은 문서 "버전이 섞인 클러스터" — `GET /nodes/{key}/hardware`도 모든 노드가 기능을 알아야 쓰고 아니면 409 — 조회는 기능을 보지 않고 200이다. 설정의 조회·지우기·연결
    시험도 기능을 보지 않는다.
  - 같은 문서 "무엇을 읽나" — mdraid는 `/proc/mdstat`도 읽는다 — `/sys/block/md*/md`만 읽는다.
  - 같은 문서 "BMC 연결" — Redfish 요청은 시간당 180개 상한 — 연결 시험은 새 세션이라 이 수에 들지 않는다.
  - 설계 7.1 — 메모리는 `Systems/{id}/Memory`, 저장 장치는 드라이브 상태 — 메모리는 시스템의 `MemorySummary` 하나, 저장 장치는
    `Storage` 항목의 상태만 종류 `raid`로 읽고 드라이브마다 읽지 않는다.
  - `crates/orbivisor-types/src/hardware.rs`의 `Redundancy` 주석 — BMC·IPMI가 알릴 때만 있다 — PSU가 둘 이상이면 수로도 정한다.
  - `docs/guide/hardware.md` "하드웨어 경보" — `hw_sensor`의 `kinds`는 `voltage`·`processor`·`chassis`·`other` 넷 — `fan` 같은 다른 부품 종류도 받는다. 비웠을 때만 이 넷이다.
  - 같은 문서 "무엇을 읽나" — 바깥 명령은 `PATH`가 아니라 찾은 절대 경로로 부른다 — `PATH`에서 먼저 찾고 없으면 `/usr/sbin` 같은 곳을 본다. 부르는 것은 찾은 절대 경로다.
  - 설계 7.2 — SMART의 섹터 수는 마지막 값에서 늘었는지로 본다 — 처음 본 값과 견준다(안내서와 같다).
  - 설계 7.4 — `hw_memory_errors`는 정정 불가 오류가 1시간 안에 늘면 참 — 부팅 뒤 누적이 0보다 크면 참이다(안내서 "한계"와 같다).
  - 설계 7.1·7.3·7.6 — "지금 읽기"로 읽기를 앞당긴다 — 그런 API·CLI·단추가 없다. 조회는 노드가 기억한 값을 준다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 하드웨어 조회…: `unreachable`, "읽은 때", "CLI로 본다"에서 지금 값이 없을 때 요약의 부품을 값 없이 보이는 것(시험은 요약도 없는 노드만 본다).
  - 없는 원천은…: "명령이 없거나 꺼 두었다", 5초를 넘긴 첫 읽기, 2초 뒤의 SIGKILL, 30초라는 시한(시험은 짧은 시한을 준다).
  - 전체 단계는…: BMC가 닿지 않을 때의 `unknown`.
  - 디스크는…: 잠든 디스크의 지난 값과 `in standby, not read yet`, 대기·오프라인 정정 불가 섹터가 느는 것(시험은 재할당 섹터만 본다), 지원하지 않는 디스크를 `unknown`으로 적는 것(시험은 이유 글까지 본다).
  - 있다가 사라진…: "노드를 다시 시작한다", "원천을 끈다", 사라진 팬(시험은 디스크와 PSU만 본다). 감시 설정은 노드마다…: "그 사이 바뀐 설정", "같은 내용을 다시 저장한다".
  - 저장한 BMC 비밀번호…: "변경 구독", "BMC가 다른 호스트의 링크를 준다", 사용자·포트·CA·`insecure`만 다를 때(이 설정의 시험은 URL과 종류만 바꾼다). 연결 시험…: `hardware_unsupported`와 502, 70초, "위트니스의 다른 요청", Redfish에 닿은 시험 결과의 `health`·`power`, IPMI 시험 결과에 `power`가 없는 것(닿음과 단계는 `from_fence_reads_ipmi_over_lan_with_the_password_in_the_environment`가 본다), CLI의 `--output json` 종료.
  - 틀린 감시 설정…: URL의 공백을 떼는 것, 64바이트를 넘거나 제어 문자가 든 `ignore` 항목.
  - BMC가 있으면…: "읽는 중에 설정을 바꾸거나 지운다"(늦게 온 호스트 안 IPMI 결과를 버리는 것만 시험이 있다), 풀 수 없는 `from_fence`에서 호스트 안 IPMI를 읽는 것.
  - BMC가 준 부품…: "시스템이 여럿인 BMC", "이름이 같은 IPMI 센서", "Redfish 부품"에서 `HealthRollup`을 `Health`보다 먼저 보는 것과 이유 글. 커널이 알리는…: "전압과 전력"의 전압 알람(전력 부품이 `ok`이고 값이 있는 것은 시험이 있다), 배열의 `broken`(시험은 `inactive`만 본다).
  - 클러스터와 끊긴 노드…: 도는 읽기를 취소하는 것(시험은 처음부터 끊긴 상태로 시작한다).
  - 이벤트 기록은…: "가벼운 항목과 해제 항목"을 싣지 않는 것(시험은 항목의 단계까지 본다), 지금 값의 `events`가 나중 것부터 20개까지인 것.
  - BMC 하나에…: 60초·10분·5분의 간격, 동시에 하나씩 묻는 것, "연결 시험과 겹친다", "상한에 가까워진다"의 남은 수 문턱(시험은 상한을 넘지 않는 것과 전력을 거른 뒤에도 상세를 읽는 것만 본다). 세 번 이어…: 기다리는 시간의 값, 마지막 부품을 두는 것, 앞서 읽힌 BMC가 실패하기 시작하는 것(시험은 한 번도 읽지 않은 BMC로 시작한다).
  - 하드웨어 조건은…: 유지보수 노드의 울린 경보를 풀지도 되풀이하지도 않는 것. 하드웨어 조건마다…: 틀린 칸의 상태 코드(시험은 검증 함수만 본다).
  - 근거가 `코드`인 hw_event…에는 부분 시험만 있다: `crates/orbivisor-types/src/alert/hw.rs::bmc_and_events`(`level` 거르기),
    `crates/orbivisor-api/src/alerts/trees.rs::hw_event_without_a_summary_is_unknown`(요약이 없으면 모름).
  - CLI는…: `--password-stdin`이 한 줄을 읽는 것(시험은 읽은 뒤의 함수만 본다), "빼기와 옵션 검사", "비밀번호를 쓸 곳이 없다"의 문구(시험은 실패하는 것까지 본다), "BMC를 바꾼다"에서 앞 설정의 `insecure`·CA·시스템 id가 남지 않는 것. 선언형 문서도…: "Terraform".
  - 웹의 하드웨어 탭…: 규칙을 쓸 권한이 없을 때 단추가 없는 것. 웹의 BMC 설정…: 주소를 바꿀 때(시험은 사용자를 바꾼다), 고치는 사이 설정을 다시 받았을 때의 판, 관리자가 아닐 때 단추가 없는 것, 저장된 BMC가 없을 때 연결 시험이 막히는 것, 강제 차단 설정을 새로 고르는 것(시험은 이미 저장된 것을 연다).
- **다루지 않는 것**:
  - 감시 설정의 `power` 칸과 CLI의 `--power-source`·`--idle-w`·`--max-w`·`--rapl-overhead-w`, 지금 값의 `power`, `GET /nodes/{key}/power`, 기능 `power-metrics`, 웹의 전력 원천 대화상자 — `energy`. 콘센트 매핑
    (`outlets`·`--pdu-outlet`)과 어긋남 표시(`pdu_check`), 409 `outlet_in_use`, 기능 `pdu-power` — `pdu`
  - 경보 규칙의 만들기·조건 트리·`within`, 규칙 저장의 공통 규칙("모든 노드가 규칙을 풀 수 있을 때만 저장한다") — `alert-rules`, 주소로 채운 규칙 작성기 — `alert-rule-builder`, 평가 주기·대기·해제·되풀이와 같은 글의 이벤트 억제(`repeat_secs`) — `alerts`, 기본 하드웨어 규칙 넷 — `alert-defaults`, 보내기 — `notification-targets`
  - 노드 최고 온도(`temp_max_c`)와 포트 오류의 표본 — `metrics`, 포트의 속도 낮아짐(`speed_drop`)과 링크 — `physical-network`
  - 강제 차단의 방법과 BMC 칸의 형식, 오프라인 노드의 전원 읽기와 `node_power_off` — `node-fencing`. HA 검사의 하드웨어 잎 — `ha-check-conditions`
  - 하드웨어 단계가 `critical`인 노드를 끄지 않는 것 — `dpm`, 이 설정의 BMC로 노드를 켜는 것과 전원 관리 대화상자의 깨우기 시험 — `node-standby`, 그 대화상자의 설정 저장 — `node-power-settings`. 배치 점수는 하드웨어 요약을 읽지 않는다.
  - 노드를 뺄 때 이 설정을 지우는 것 — `cluster-membership`, 노드 상세의 틀과 다른 탭 — `nodes`, 홈 상태 띠의 하드웨어 칩 — `home-attention`, 노드 카드·표의 칩 — `home-nodes`, 인프라 맵의 이상 꼬리표 — `infra-map`, 맵 카드·서랍의 하드웨어 표 — `infra-map-controls`
  - 선언 적용의 공통 규칙 — `declarative-apply`, 설정 이력에서 비밀번호를 가리는 규칙 — `config-history`, 구독 — `watch-stream`, 역할의 권한 — `permissions`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 BMC 비밀번호를 보낼 곳만 바꾸면 막히지 않는다. 비밀을 넣기 전의 줄로 되돌릴 때의 같은 뿌리는 `Q-1697`(`config-history`)이다.
  - 설정이 없거나 내용이 같으면 `PUT`이 `If-Match`를 보지 않는 것은 대장 Q-349에 있다.
  - 결함 의심: 비어 있던 SEL의 첫 이벤트를 알리지 않는다. 지금 동작 — 항목이 없는 SEL을 읽으면 마지막 번호가 정해지지 않아, 그 뒤 처음 생긴 항목들을 "처음 읽은 것"으로 보고
    싣지 않는다. 의심하는 까닭 — Redfish 로그는 빈 기록도 읽은 것으로 보아 다음 항목을 싣고, 안내서는 새 항목을 알린다고 한다. 앵커 —
    `crates/orbivisord/src/hardware/ipmi.rs::new_entries`, `crates/orbivisord/src/hardware/redfish.rs::fresh_entries`.
  - 결함 의심: IPMI 기록의 위험 문턱 항목을 가벼운 것으로 본다. 지금 동작 — 항목의 글에 `non-critical`이 있으면 `warning`으로 싣지만, `Upper Critical going high`처럼 위험 문턱을 넘은 글은 아는
    말 목록에 없어 `ok`로 보고 싣지 않는다. 의심하는 까닭 — 더 가벼운 문턱은 알리고 더 중한 문턱은 알리지 않는다. 앵커 — `crates/orbivisord/src/hardware/ipmi.rs::discrete_health`,
    `crates/orbivisord/src/hardware/ipmi.rs::parse_sel`.
  - 결함 의심: 무시한 부품도 경보를 울릴 수 있다. 지금 동작 — 무시한 디스크는 단계만 `ok`이고 마모 값은 남아 `wear_percent` 이상이면 `hw_disk_failing`이 참이다. 무시한 DIMM의 정정 불가
    오류는 노드 합계로 `hw_memory_errors`를 참으로 만들고, BMC가 알린 이중화 상실도 무시한 PSU와 관계없이 남는다. 의심하는 까닭 — Terraform `ignore`의 설명은 무시한 부품이 경보를 내지 않는다고 한다. 앵커 —
    `crates/orbivisor-types/src/hardware.rs::effective`, `crates/orbivisor-types/src/alert/hw.rs::raw_findings`.
  - 결함 의심: 한 번에 여러 이벤트가 들어오면 `hw_event`가 중한 것을 놓칠 수 있다. 지금 동작 — 요약에는 마지막으로 넣은 항목 하나만 있고 규칙은 그것만 본다. `critical` 뒤에 `warning`이
    함께 읽히면 기본 `level`의 규칙은 울리지 않는다. Redfish가 새것 먼저 주는 BMC면 가장 오래된 것이 `last_event`가 된다. 앞서 본 것과 같은 초에 생긴 둘째 이벤트도 뒤의 것으로 보지 않는다. 의심하는 까닭 — 안내서는 `level` 이상 새 항목이면 참이라고
    한다. 앵커 — `crates/orbivisord/src/hardware/mod.rs::step_bmc`, `crates/orbivisor-types/src/alert/hw.rs::last_event`.
  - 결함 의심(대장 `Q-1513`): 읽기가 한 번 실패하면 고장 난 부품이 요약에서 사라진다. 지금 동작 — hwmon·mdraid·SMART·호스트 안 IPMI가 `error`이면 부품 없이 바꿔 적어, 울리던 `hw_*` 경보가 거짓이
    되어 60초 뒤 풀리고 `overall`이 `ok`가 될 수 있다(SMART는 다음 읽기가 30분 뒤다). EDAC는 DIMM 부품만 빠지고 오류 수는 남아, 정정 불가 오류의 경보가 DIMM에서 노드로 옮겨 간다. 디스크 하나의
    `smartctl`이 시한을 넘기거나 장치를 열지 못하면 그 디스크가 `unknown`이 된다. BMC가 닿지 않거나 읽기를 멈춘 동안에는 `absent`로 남긴 부품이 빠진다. 의심하는 까닭 — BMC는 닿지 않아도 지난 부품을
    두고, 사라진 부품을 정상으로 풀지 않는다는 주석이 있다. 앵커 — `crates/orbivisord/src/hardware/mod.rs::take_smart`, `crates/orbivisord/src/hardware/mod.rs::take_ipmi`,
    `crates/orbivisord/src/hardware/mod.rs::read_hwmon`, `crates/orbivisord/src/hardware/mod.rs::read_edac`, `crates/orbivisord/src/hardware/mod.rs::step_bmc`.
  - 결함 의심: Redfish의 시스템 전체 상태가 요약에 나타나지 않는다. 지금 동작 — `HealthRollup`은 상세를 앞당기는 데만 쓴다. `Critical`이어도 읽은 부품이 모두 정상이면 `overall`은 `ok`다.
    새 스키마의 온도는 늘 `ok`다. 의심하는 까닭 — `thermal_metrics`의 주석은 온도의 단계를 전체 상태가 맡는다고 한다. 앵커 — `crates/orbivisord/src/hardware/bmc.rs::take`,
    `crates/orbivisord/src/hardware/redfish.rs::thermal_metrics`.
  - 결함 의심: IPMI에서 PSU 수를 센서 수로 센다. 지금 동작 — PSU 엔티티의 W·A·% 센서도 종류가 `psu`라, 상태와 입력 전력 센서를 가진 PSU 둘 가운데 하나가 고장 나면 넷 가운데 셋이
    정상이 되어 수로는 이중화 상실이 아니다(이중화 센서가 있는 서버는 그 값으로 안다). 의심하는 까닭 — 안내서와 규칙은 PSU의 수를 말한다. 앵커 —
    `crates/orbivisord/src/hardware/ipmi.rs::parse_sdr`, `crates/orbivisord/src/hardware/mod.rs::psu_redundancy`.
  - 결함 의심: 부품이 128개를 넘으면 닳은 디스크의 경보가 빠질 수 있다. 지금 동작 — 단계가 `ok`인 부품은 종류 차례로 잘리는데 디스크는 온도·전압·메모리 뒤라, 마모가 `wear_percent`
    이상이고 단계는 `ok`인 디스크가 요약에서 빠지면 `hw_disk_failing`이 보지 못한다. 앵커 — `crates/orbivisor-types/src/hardware.rs::summarize`,
    `crates/orbivisor-types/src/alert/hw.rs::raw_findings`.
  - 결함 의심: 원천의 부품이 모두 사라지면 `absent`로 남지 않는다. 지금 동작 — SMART가 디스크를 하나도 찾지 못하면 원천을 `unavailable`로 보아 본 부품을 잊는다. 그래서 하나뿐인
    디스크가 사라지면 경보 없이 목록에서 빠진다. mdraid 배열은 기억하는 종류(디스크·팬·PSU)가 아니어서 여럿 가운데 하나만 사라져도 남지 않는다. 의심하는 까닭 — 여럿 가운데 하나가 사라지면 `warning`으로 남기는데 모두 사라진 것은 알리지 않는다. 앵커 —
    `crates/orbivisord/src/hardware/mod.rs::take_smart`, `crates/orbivisord/src/hardware/mod.rs::read_md`, `crates/orbivisord/src/hardware/mod.rs::set`,
    `crates/orbivisord/src/hardware/mod.rs::keep_absent`.
  - 결함 의심: IPMI over LAN은 `ipmitool`을 한 번만 찾는다. 지금 동작 — BMC 설정을 읽어 들일 때 `ipmitool`이 없으면 뒤에 설치해도 설정을 바꾸거나 orbivisord를 다시 시작할 때까지 찾지 못하고, 그 실패를
    BMC의 실패로 세어 세 번이면 `reachable`이 `false`가 된다. 의심하는 까닭 — 닿는 BMC에 `hw_bmc_unreachable`이 울리고, 다른 원천은 명령이 없으면 `unavailable`이다. 앵커 —
    `crates/orbivisord/src/hardware/bmc.rs::session`.
  - 결함 의심: Redfish BMC의 첫 읽기가 실패하거나 취소되면 부품이 10분 늦게 나온다. 지금 동작 — 상세와 이벤트 기록의 다음 때를 읽기를 띄울 때 미리 미뤄, 다음 전체 상태가 성공해도 상세를 읽지 않는다. 그동안
    원천은 `ok`이고 부품은 없다. 의심하는 까닭 — 읽지 않은 것을 정상으로 보인다. 앵커 — `crates/orbivisord/src/hardware/bmc.rs::step`.
  - 결함 의심: 시간당 요청을 다 쓰면 닿는 BMC를 닿지 않는 것으로 본다. 지금 동작 — 요청 상한에 막힌 전체 상태 읽기도 BMC의 실패로 센다. 상세 한 번에 14개를 묻고 전력도 읽는 BMC라면 셈으로는 첫 시간의
    끝(56·57·59분)에 세 번 이어 실패한다(12개면 실패가 없다). 의심하는 까닭 — BMC에 묻지 않은 것이 `hw_bmc_unreachable`을 울린다. 앵커 — `crates/orbivisord/src/hardware/bmc.rs::take`,
    `crates/orbivisord/src/hardware/redfish.rs::take`.
  - 의문: 무시한 빈 슬롯을 정상 PSU로 센다(시험이 단언하므로 의도로 보인다). PSU 둘에 무시한 슬롯 하나가 있으면 하나가 고장 나도 상실이 아니다. 웹은 무시한 것을 빼고 세어 서버와 답이
    다르다. 앵커 — `crates/orbivisord/src/hardware/mod.rs::psu_redundancy`, `web/src/hardware/model.ts::psuState`.
  - 의문: BMC가 PSU의 상태를 주지 않아 모두 `unknown`이면 `ok`가 0개라 이중화 상실로 본다. 앵커 — `crates/orbivisord/src/hardware/mod.rs::psu_redundancy`.
  - 의문: 새 스키마의 상세는 PSU·팬·저장 장치 컨트롤러를 합쳐 8개까지만 따라가고, 이벤트 기록은 첫 쪽만 읽는다. 넘친 것을 알리지 않는다. 앵커 —
    `crates/orbivisord/src/hardware/redfish.rs::detail`, `crates/orbivisord/src/hardware/redfish.rs::logs`.
  - 의문: orbivisord를 다시 시작하면 첫 회차의 요약에 아직 읽지 않은 SMART·IPMI 부품과 지난 1시간의 정정 오류 수가 없다. 다시 읽는 데 60초가 넘으면 울리던 경보가 풀렸다 다시 울릴 수
    있다. 앵커 — `crates/orbivisord/src/hardware/mod.rs::summary`.
  - 의문: CLI `node hardware set`에서 BMC 종류 없이 준 `--insecure`·`--ca-file`·`--port` 같은 옵션은 말없이 버려지고 저장했다고 나온다. 앵커 —
    `crates/orbivisorctl/src/hardware.rs::node_hardware_set`.
  - 의문(대장 `Q-1526`): 한 번도 읽지 않은 BMC의 `reachable`이 `true`다. 첫 읽기가 실패해도 세 번째 실패까지 그대로다. 앵커 — `crates/orbivisord/src/hardware/bmc.rs::new`.
  - 의문: 연결 시험은 노드의 HA 리스를 보지 않는다. 주기 읽기를 멈춘 노드도 시험 요청이 닿으면 BMC에 묻는다. 앵커 — `crates/orbivisord/src/hardware/mod.rs::test_bmc`.
  - 의문: IPMI의 이벤트 기록(SEL)을 읽지 못한 것은 호스트 안 IPMI와 IPMI over LAN 모두 원천 상태에도 로그에도 남지 않는다. 앵커 — `crates/orbivisord/src/hardware/mod.rs::start_ipmi`, `crates/orbivisord/src/hardware/bmc.rs::round`.
