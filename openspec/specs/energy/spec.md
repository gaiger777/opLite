# energy

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 observe · 계보 계획 93, 94, 123, 201 · 안내서 `docs/guide/energy.md#전력-읽기-원천과-차례`

## Purpose

노드가 자기 전력(W)을 읽어 5초 표본과 기록에 남기고, 그 기록으로 기간 전력량(kWh)과 탄소(g CO2e)를 셈한다. 관리자와 읽기 권한이 있는
사용자가 노드·클러스터의 지금 전력, 오늘·이번 달 합, VM마다의 추정 몫을 API·CLI·Prometheus·웹에서 보고, 탄소 강도와 PUE를 설정한다. 재지
못한 값은 지어내지 않고 추정·근사·빈 시간을 표시로 드러낸다.

## Requirements

### Requirement: 노드는 차례가 앞선 새 값의 원천을 쓴다

노드는 5초 표본마다 `pdu`, `bmc_redfish`, `bmc_ipmi`, `ipmi_inband`, `hwmon_meter`, `rapl`, `model` 차례에서 0보다 큰 유한한 값이 있고
그 값의 나이가 원천 간격의 세 배를 넘지 않는 첫 원천을 노드 전력으로 써야 한다(SHALL).

#### Scenario: BMC가 답을 멈춘다

- **GIVEN** `bmc_redfish` 값 300 W와 `rapl` 값 100 W가 있고 설정 `rapl_overhead_w`는 40이다
- **WHEN** BMC 값의 나이가 180초(간격 60초의 세 배)를 넘는다
- **THEN** 표본의 원천이 `bmc_redfish`(300 W)에서 `rapl`(140 W)로 바뀐다

#### Scenario: 나이의 한도

- **WHEN** `bmc_redfish` 값의 나이가 180초이거나 `pdu` 값의 나이가 91초다
- **THEN** 180초의 BMC 값은 쓰고, 91초의 PDU 값(간격 30초)은 건너뛰어 다음 원천을 쓴다

#### Scenario: 값이 아닌 읽기

- **WHEN** `bmc_ipmi`가 0 W, `hwmon_meter`가 NaN, `rapl`이 50 W다
- **THEN** 원천은 `rapl`이다

#### Scenario: 쓸 원천이 없다

- **WHEN** 값을 내는 원천이 하나도 없다
- **THEN** 표본에 `power_w`와 `power_source`가 없고 0 W로 적지 않는다

### Requirement: 전력 설정이 쓸 원천을 좁힌다

노드는 하드웨어 감시 설정 `power.source`가 `auto`(기본)면 모든 원천을, `none`이면 아무 원천도, 그 밖이면 그 이름의 원천만(`bmc`는
`bmc_redfish`와 `bmc_ipmi`) 후보로 삼아야 한다(SHALL).

#### Scenario: 고른 원천만 본다

- **GIVEN** `bmc_redfish`, `rapl`, `model` 값이 모두 있다
- **WHEN** `power.source`가 `model`이거나 `hwmon`이거나 `none`이다
- **THEN** `model`이면 모델 값을 쓰고, `hwmon`과 `none`이면 노드 전력이 없다
- **AND** 고르지 않은 원천도 읽기는 계속해 `GET /nodes/{key}/power`의 `live.sources`에 값이 보인다

#### Scenario: BMC를 설정한 노드

- **GIVEN** 하드웨어 감시 설정에 `bmc`가 있다
- **WHEN** 전력을 읽는다
- **THEN** 호스트 안 IPMI(`ipmi_inband`)는 읽지 않는다
- **AND** `bmc`가 없고 `inband_ipmi`가 켜져 있으며 IPMI 장치가 있을 때만 30초마다 읽는다

### Requirement: 노드의 전력 설정은 범위와 짝이 맞아야 받는다

API는 `PUT /nodes/{key}/hardware-settings`의 `power`에서 `idle_w`·`max_w`·`rapl_overhead_w`가 1~20,000을 벗어나거나, `idle_w`가 `max_w`보다
작지 않거나, `source`가 `model`인데 두 값이 모두 있지 않으면 400으로 거절해야 한다(SHALL).

#### Scenario: 유휴가 최대보다 크다

- **WHEN** `idle_w` 500과 `max_w` 400을 보낸다
- **THEN** 400이고 `message`에 `power.idle_w must be below power.max_w`가 있다

#### Scenario: 모델에 값이 모자란다

- **WHEN** `source` `model`과 `idle_w` 100만 보낸다
- **THEN** 400이고 `message`에 `power.source model needs power.idle_w and power.max_w`가 있다

#### Scenario: CLI로 바꾼다

- **GIVEN** 저장된 `power`가 `source` `rapl`, `rapl_overhead_w` 60이다
- **WHEN** `node hardware set svc01 --power-source model --idle-w 90 --max-w 400 --rapl-overhead-w 0`을 부른다
- **THEN** `power`로 `source` `model`, `idle_w` 90, `max_w` 400을 보낸다(0은 덧셈을 지운다)
- **AND** 전력 선택지를 주지 않은 바꾸기는 저장된 `power`를 그대로 보낸다

#### Scenario: 강제 차단이 쓰는 콘센트

- **WHEN** 차단 방법에 `pdu`가 있는 노드의 콘센트 매핑을 바꾼다
- **THEN** 409 `outlets_in_fencing`이다. 같은 목록의 순서만 바꾼 경우에는 이 검사로 막지 않는다

### Requirement: BMC 전력은 시스템 전체 값을 먼저 쓴다

노드는 BMC가 답하는 시스템 전체 전력을 먼저 쓰고, 그 값을 주는 길이 없으면 전원 공급 장치 입력의 합을 써야 한다(SHALL).

#### Scenario: Redfish

- **WHEN** `Chassis/{id}/EnvironmentMetrics`의 `PowerWatts.Reading`이 374다
- **THEN** 374 W다
- **AND** 그 값이 없으면 옛 `Power`의 `PowerControl[0].PowerConsumedWatts`(344)를, 그것도 없거나 0이면 `PowerInputWatts` 180과 170의 합 350 W를 쓴다

#### Scenario: IPMI

- **WHEN** `dcmi power reading`의 답이 `Instantaneous power reading: 220 Watts`다
- **THEN** 220 W다
- **AND** 꺼져 있거나(`deactivated`) 0 W거나 지원하지 않으면 SDR의 W 센서로 가서, `Total_Power` 310 W가 있으면 310 W, 없으면 `PS1 Input Power` 120 W와 `PS2 Input Power` 110 W의 합 230 W를 쓴다

#### Scenario: 값이 없던 길

- **GIVEN** BMC가 `EnvironmentMetrics`에 404나 0보다 큰 값이 없는 답을 한 번 했다
- **WHEN** 다음 회차에 전력을 읽는다
- **THEN** 그 경로를 다시 묻지 않고 옛 `Power`부터 읽으며, BMC 설정이 바뀌어 연결을 새로 만들면 다시 묻는다
- **AND** LAN의 IPMI는 DCMI 명령이 실패로 끝났거나 값을 준 적 없이 값 없는 답을 하면, 그 뒤로 DCMI를 묻지 않고 SDR의 W 센서를 쓴다

#### Scenario: 호스트 안 IPMI

- **WHEN** 호스트 안에서 부른 `dcmi power reading`이 값을 주지 않는다
- **THEN** 하드웨어 감시가 읽어 둔 SDR의 W 값을 쓰고, 30초 뒤 DCMI를 다시 묻는다
- **AND** `ipmitool`이 없으면 원천 `ipmi_inband`의 `error`가 `ipmitool not found: install ipmitool`이다

#### Scenario: BMC에 전력 값이 없다

- **WHEN** 위의 어느 값도 없다
- **THEN** 그 원천의 `error`가 `the BMC reports no system power`다

### Requirement: 파일 원천은 전력계 값과 RAPL 카운터의 차이로 읽는다

노드는 5초마다 hwmon `power_meter`의 µW 값과 RAPL의 패키지·`dram` 영역 `energy_uj` 차이를 W로 바꾸어 두어야 한다(SHALL).

#### Scenario: ACPI 전력계

- **GIVEN** 이름이 `power_meter`인 hwmon 칩이 있다
- **WHEN** `power1_average`가 312000000이다
- **THEN** 312 W이고, 그 파일이 없으면 `power1_input`을 쓴다

#### Scenario: RAPL 영역

- **GIVEN** 패키지 둘, `dram`, `core`, `psys` 영역이 있다
- **WHEN** 5초 동안 패키지가 300 J와 150 J, `dram`이 50 J 늘었다
- **THEN** 100 W다(`core`와 `psys`는 더하지 않는다)

#### Scenario: 카운터가 감긴다

- **WHEN** 카운터가 9 J에서 1 J로 줄고 `max_energy_range_uj`가 10 J이며 1초가 지났다
- **THEN** 2 W다
- **AND** 범위를 모르거나 영역이 바뀐 회차는 새 값을 셈하지 않고, 앞 회차의 값을 나이 15초까지 쓴다

#### Scenario: 카운터를 읽을 권한이 없다

- **WHEN** RAPL 영역은 있는데 `energy_uj`를 읽지 못한다
- **THEN** 원천 `rapl`은 값 없이 `error`에 `cannot read the RAPL energy counters (needs root)`를 둔다

### Requirement: 노드 전체를 재지 않는 원천은 추정으로 표시한다

노드는 원천이 `rapl`이나 `model`이면 전력에 추정 표시(`power_estimated`)를 달고, RAPL에는 설정 `rapl_overhead_w`를, 두 원천 모두에는 읽은
GPU 전력의 합을 더해 표본에 실어야 한다(SHALL).

#### Scenario: 모델

- **GIVEN** 설정이 `source` `model`, `idle_w` 100, `max_w` 300이다
- **WHEN** 표본의 CPU 사용률이 50 %다
- **THEN** 200 W이고 `power_estimated`가 참이다
- **AND** 사용률은 0~100 %로 자르므로 300 W를 넘지 않는다

#### Scenario: GPU가 있는 노드

- **GIVEN** 원천이 `rapl`이고 GPU 전력의 합이 250 W다
- **WHEN** 표본을 만든다
- **THEN** `power_w`는 RAPL 값에 250을 더한 값이고 `power_gpu_w`는 250이며, 탄소율도 더한 값으로 셈한다
- **AND** 원천이 `pdu`·`bmc_redfish`·`bmc_ipmi`·`ipmi_inband`·`hwmon_meter`면 GPU 전력을 더하지 않는다

### Requirement: 유휴 전력은 설정 값이 먼저이고 없으면 잰 기록에서 배운다

노드는 설정 `idle_w`가 있으면 그 값을, 없으면 지난 1주 전력 기록의 30분 칸 MIN 값의 5번째 백분위(AVG 중앙값과 20,000 W로 자름)를 유휴 전력으로
써야 한다(SHALL).

#### Scenario: 배운다

- **GIVEN** 원천이 `hwmon_meter`이고 30분 칸 200개의 MIN이 200~399 W로 고르다
- **WHEN** 유휴를 배운다
- **THEN** 유휴 전력은 210이고 `idle_learned`가 참이다

#### Scenario: 배우지 못한다

- **WHEN** 값 있는 30분 칸이 48개보다 적거나 지금 원천이 `rapl`이나 `model`이다
- **THEN** 새로 배우지 않고, 배운 값이 없으면 유휴 전력은 없다

#### Scenario: 다시 배우는 때

- **WHEN** 유휴를 배우거나 배우지 못한다
- **THEN** 배웠으면 24시간, 못 배웠으면 1시간 뒤의 기록에서 다시 본다

#### Scenario: 원천이 바뀐다

- **GIVEN** `bmc_redfish`로 유휴 전력을 배웠다
- **WHEN** 지금 원천이 `rapl`로 바뀐다
- **THEN** 그 배운 값은 쓰지 않아 유휴 전력이 없다

### Requirement: 전력 요약은 바뀔 때만 노드 상태에 쓴다

노드는 원천·원천 목록·배움 여부·WoL 포트·PDU 매핑 확인이 바뀌었거나 유휴 전력이 생기거나 없어지거나 5 % 넘게 바뀌었고(쓴 적이 없으면 원천이나 유휴
전력이 있고) 모든 노드가 기능 `power-metrics`를 알릴 때만 `NodeStatus.power`를 써야 한다(SHALL).

#### Scenario: 유휴 전력이 조금 바뀐다

- **GIVEN** 저장된 `idle_w`가 100이다
- **WHEN** 유휴 전력이 104가 되거나 106이 된다
- **THEN** 104면 쓰지 않고 106이면 쓴다

#### Scenario: 원천이 없던 노드

- **GIVEN** `NodeStatus.power`가 없는 노드다
- **WHEN** 원천도 유휴 전력도 없이 WoL 포트만 읽힌다
- **THEN** 쓰지 않는다

#### Scenario: 섞인 판

- **GIVEN** `power-metrics`를 알리지 않는 노드가 있다
- **WHEN** 이 노드가 모델 원천으로 190 W를 낸다
- **THEN** 표본에는 값이 있지만 `NodeStatus.power`는 쓰지 않으며, 그 노드가 기능을 알리면 쓴다

### Requirement: 노드는 물리 포트의 Wake-on-LAN을 읽는다

노드는 10분마다 물리 이더넷 포트 16개까지의 `ethtool` 출력에서 매직 패킷 지원과 켜짐, 포트의 고유 MAC을 읽어 `wol`에 두어야 한다(SHALL).

#### Scenario: 지원하지만 꺼진 포트

- **WHEN** `Supports Wake-on`에 `g`가 있고 `Wake-on`이 `d`다
- **THEN** 그 포트는 `supported`가 참, `enabled`가 거짓이다

#### Scenario: 본딩 포트

- **WHEN** 포트가 본딩에 묶여 MAC이 바뀌었다
- **THEN** `mac`은 `perm_hwaddr`의 값이다

#### Scenario: 읽지 못하는 포트

- **WHEN** 출력에 `Supports Wake-on` 줄이 없거나 `ethtool`이 없다
- **THEN** 그 포트는 `wol`에 없고, `ethtool`이 없으면 `wol`이 비어 있다

### Requirement: 노드 하나의 전력은 요약과 지금 값을 함께 답한다

API는 `GET /nodes/{key}/power`에 노드 상태의 요약 `summary`와 그 노드에 물은 지금 값 `live`를 200으로 답하고, 지금 값을 얻지 못하면 그
까닭을 `live_missing`에 담아야 한다(SHALL).

#### Scenario: 지금 값이 있다

- **WHEN** 원천이 `bmc_redfish`인 노드를 부른다
- **THEN** `live`에 `watts` 238, `source` `bmc_redfish`, `age_s` 41, 원천마다의 값 `sources`, `idle_w`, `wol`이 있고 `live_missing`은 없다
- **AND** 고르지 않은 원천의 값(`rapl` 61 W)과 읽지 못한 원천의 `error`도 `sources`에 있다

#### Scenario: 지금 값이 없다

- **WHEN** 노드가 꺼졌거나, 하드웨어나 전력을 읽지 않는 노드거나, 5초 안에 답하지 않는다
- **THEN** 200이고 `live_missing`은 차례로 `offline`, `unsupported`, `unreachable`이다

#### Scenario: 없는 노드와 권한

- **WHEN** 없는 노드 이름으로 부르거나 로그인하지 않고 부른다
- **THEN** 404이거나 401이고, 역할 `viewer`인 사용자는 200을 받는다

### Requirement: 전력을 아는 표본만 따로 둔 파일에 기록한다

노드는 전력이 있는 표본의 `power_w`와 `co2_rate`만 `metrics/power/node.rrd`에 적고, 노드 지표 파일에는 전력 칸을 넣지 않아야 한다(SHALL).

#### Scenario: 원천이 없는 노드

- **WHEN** 전력 없는 표본만 기록한다
- **THEN** `metrics/power/node.rrd`가 생기지 않고, 전력 기록 조회는 빈 칸(`null`)만 답한다

#### Scenario: 다시 시작한다

- **GIVEN** 지난 1시간의 전력이 파일에 있다
- **WHEN** orbivisord를 다시 시작한다
- **THEN** 메모리의 표본에 같은 시각의 `power_w`와 `co2_rate`가 되살아난다

### Requirement: 탄소는 잰 때의 강도로 기록한다

노드는 표본마다 전력(W) × 그 시각의 탄소 강도(g/kWh) ÷ 1000을 `co2_rate`(g/h)로 적고, 탄소 설정이 없으면 적지 않아야 한다(SHALL).

#### Scenario: 일정이 있는 강도

- **GIVEN** 기본 강도 400, 월요일 09:00~11:00 강도 600이다
- **WHEN** 월요일 10:00과 11:00에 500 W를 잰다
- **THEN** `co2_rate`는 300과 200이다

#### Scenario: 강도를 바꾼다

- **GIVEN** 강도 500으로 적은 기록이 있다
- **WHEN** 강도를 1000으로 바꾸고 `GET /energy/history?range=hour`를 부른다
- **THEN** 지난 기록의 탄소는 500으로 셈한 값 그대로다

### Requirement: 전력량은 값이 있는 칸만 더하고 빈 시간을 드러낸다

API는 기간을 덮는 가장 촘촘한 기록 층에서 값이 있는 칸마다 평균 W × 기간과 겹친 시간을 더해 `kwh`를 내고, 그런 칸의 시간이 기간에서 차지하는
비를 `coverage`로 함께 답해야 한다(SHALL).

#### Scenario: 꽉 찬 한 시간

- **WHEN** 1분 칸 60개가 모두 600 W다
- **THEN** `kwh`는 0.6, `coverage`는 1이다
- **AND** 기간이 첫 칸의 30초 뒤에 시작하면 0.6 × 59.5 ÷ 60이다

#### Scenario: 반이 비었다

- **WHEN** 1분 칸 60개 가운데 30개가 비고 나머지는 1000 W다
- **THEN** `kwh`는 0.5, `coverage`는 0.5이며 빈 칸을 0 W나 이웃 값으로 채우지 않는다

#### Scenario: 탄소를 모르는 칸

- **WHEN** 기간의 어느 칸에도 탄소율이 없다
- **THEN** `co2_g`는 `null`이고 0이 아니다

#### Scenario: 탄소를 일부만 안다

- **GIVEN** 1분 칸 60개가 모두 600 W인데, 강도를 중간에 설정해 뒤 30칸에만 탄소율 300 g/h가 있다
- **WHEN** 그 한 시간을 셈한다
- **THEN** `kwh`는 0.6이고 `co2_g`는 탄소율을 아는 칸만 더한 150이다

#### Scenario: 아직 닫히지 않은 칸

- **GIVEN** 이번 달이 1주를 넘어 6시간 층으로 셈한다
- **WHEN** 지금의 6시간 칸이 아직 닫히지 않았다
- **THEN** 그 칸은 빈 칸으로 세어 `month`의 `kwh`에 없고 `coverage`가 준다

### Requirement: 대기 시간의 전력량은 합에 넣지 않고 따로 낸다

API는 노드의 전원 관리 기록이 대기로 적은 시간을 `standby_s`로, 그 시간 × 설정 `standby_w`(없으면 0)를 `standby_kwh`로 내되 `standby_kwh`를
`kwh`에 더하지 않고, 대기 시간을 `coverage`의 분모에서 빼야 한다(SHALL).

#### Scenario: 반 시간 대기

- **GIVEN** 1분 칸으로 셈하는 한 시간의 앞 30분이 대기라 비었고 뒤 30분이 400 W, `standby_w`는 10, PUE는 1.5다
- **WHEN** 그 시간을 셈한다
- **THEN** `standby_s`는 1800, `standby_kwh`는 0.0075, `kwh`는 0.3, `coverage`는 1이다

#### Scenario: 깬 때가 아직 적히지 않았다

- **GIVEN** 답하는 노드 `node1`의 전원 관리 기록에 30초 전에 대기에 들어간 구간이 있고 깬 때가 없다
- **WHEN** `GET /energy/history?range=hour&node=node1`을 부른다
- **THEN** 그 구간은 지금까지로 센다

### Requirement: PUE는 답의 전력량과 탄소에만 곱한다

API는 탄소 설정의 `pue`(없으면 1.0)를 `kwh`, `co2_g`, `standby_kwh`에 곱하고, `power_w`와 `co2_rate` 열과 기록에는 곱하지 않아야 한다(SHALL).

#### Scenario: PUE 1.5

- **GIVEN** 노드가 한 시간 내내 600 W이고 기록된 탄소율은 300 g/h다
- **WHEN** `pue`를 1.5로 두고 `GET /energy/history?range=hour`를 부른다
- **THEN** `totals.kwh`는 0.9, `totals.co2_g`는 450, `pue`는 1.5이고 `power_w`의 점은 600이다

### Requirement: 합의 추정과 근사를 표시로 알린다

API는 합에 든 노드 가운데 노드 상태의 지금 원천이 `rapl`이나 `model`인 것이 있으면 `estimated`를, 6시간 층으로 셈했으면 `approx`를 참으로
답해야 한다(SHALL).

#### Scenario: 추정 노드가 섞였다

- **WHEN** 1 kWh(추정 아님, `coverage` 1)인 노드와 2 kWh(추정, `coverage` 0.5, 탄소 모름)인 노드를 더한다
- **THEN** `kwh`는 3, `estimated`는 참, `coverage`는 평균 0.75, `co2_g`는 아는 노드의 몫만이다

#### Scenario: 오래된 기간

- **WHEN** 기간이 1주를 넘거나 시작이 1주보다 오래되어 6시간 층을 쓴다
- **THEN** `approx`가 참이고, 5초·1분·30분 층이면 거짓이다

### Requirement: 클러스터 요약은 지금 전력과 오늘·이번 달 합을 낸다

API는 `GET /energy`에 위트니스를 뺀 노드(이름 순)의 지난 15초 안 마지막 표본을 더한 `power_w`와, 탄소 설정 시간대의 오늘 자정과 이달 1일
자정부터 지금까지의 합 `today`와 `month`를 답해야 한다(SHALL).

#### Scenario: 탄소 설정이 없다

- **WHEN** 600 W인 노드 하나가 있는 클러스터에서 부른다
- **THEN** 200이고 `power_w`는 600, `intensity_g_per_kwh`는 `null`, `pue`는 1, `timezone`은 `UTC`다
- **AND** `nodes`의 줄에 `source`, `estimated`, `phase`(전원 관리 설정이 없으면 `null`), `today`, `month`가 있다

#### Scenario: 시간대가 있다

- **GIVEN** 탄소 설정의 `timezone`이 `Asia/Seoul`이다
- **WHEN** 2026-12-07T10:00Z에 부른다
- **THEN** 오늘은 2026-12-06T15:00Z, 이번 달은 2026-11-30T15:00Z부터다

#### Scenario: 전력을 아는 노드가 없다

- **WHEN** 답한 노드 가운데 지난 15초의 전력을 아는 것이 없다
- **THEN** `power_w`는 `null`이다

#### Scenario: 대기 노드

- **WHEN** 전원 관리 단계가 `standby`인 노드가 하나 있다
- **THEN** `standby_nodes`는 1이고 그 노드 줄의 `phase`는 `standby`다

### Requirement: 읽지 못한 노드는 합에서 빼고 까닭을 알린다

API는 클러스터 합에서 `power-metrics`를 알리지 않는 노드를 `unsupported`에, 답하지 않은 노드를 `unreachable`에, `GET /energy/history`라면
다른 층이나 칸으로 답한 노드를 `skewed`에도 이름으로 담고, 노드 하나를 물으면 그 까닭의 오류로 거절해야 한다(SHALL).

#### Scenario: 클러스터 합

- **GIVEN** 옛 노드 `old`와 꺼진 노드 `off`가 있다
- **WHEN** `GET /energy`나 `GET /energy/history?range=day`를 부른다
- **THEN** 200이고 `unsupported`는 `["old"]`, `unreachable`은 `["off"]`이며 나머지 노드의 합을 답한다
- **AND** `GET /energy`의 `nodes`에는 두 노드의 줄도 있고 그 줄의 `power_w`·`today`·`month`는 `null`이다

#### Scenario: 노드 하나

- **WHEN** `GET /energy/history?node=`에 위트니스, 옛 노드, 꺼진 노드, 없는 노드를 준다
- **THEN** 차례로 409 `node_unavailable`, 409 `cluster_upgrading`, 503 `node_unreachable`, 404다

#### Scenario: 시계가 어긋난 노드

- **WHEN** 한 노드가 요청을 받은 노드(그 노드의 답이 없으면 처음 답한 노드)와 다른 층이나 첫 칸, 칸 수로 답한다
- **THEN** `GET /energy/history`는 그 노드를 `skewed`에 담고 열과 합에서 뺀다

### Requirement: 기간 조회는 범위와 점 수를 검사하고 열만 줄인다

API는 `GET /energy/history`의 `range`(`hour`·`day`·`week`·`month`·`year`)와 `from`·`until`, `points`(1~1000, 기본 300)를 검사해 맞지 않으면
400으로 거절하고, 답의 열은 `points` 안으로 묶되 기간 합은 묶기 전 칸으로 셈해야 한다(SHALL).

#### Scenario: 한 시간을 300점 안으로

- **WHEN** `range=hour`로 부른다
- **THEN** `tier`는 `raw5s`, `step_ms`는 15000(5초 칸 셋)이고 `totals.kwh`는 묶기 전 칸으로 셈한 값이다

#### Scenario: 범위를 주지 않는다

- **WHEN** `range`와 `from`을 모두 빼고 부른다
- **THEN** 지난 1시간이다
- **AND** `from`만 주면 그때부터 지금까지이고, `until`만 주면 400이다

#### Scenario: 맞지 않는 조건

- **WHEN** `range=day&from=1`, `points=0`, `recompute=later`, 모르는 칸 `since=1` 가운데 하나로 부른다
- **THEN** 400이다

### Requirement: 다시 셈하기는 지금 탄소 설정을 쓴다

API는 `recompute=current`를 받으면 기록된 탄소율 대신 지금 설정의 강도로 탄소 열(칸의 가운데 시각)과 `co2_g`(칸이 기간과 겹친 부분의 가운데
시각)를 셈하고 `recomputed`를 참으로 답하며, 탄소 설정이 없으면 400으로 거절해야 한다(SHALL).

#### Scenario: 강도 1000으로 다시 본다

- **GIVEN** 600 W로 한 시간을 적었고 지금 강도는 1000, PUE는 1.5다
- **WHEN** `GET /energy/history?range=hour&recompute=current&node=node1`을 부른다
- **THEN** `totals.co2_g`는 900, `co2_rate`의 점은 600, `recomputed`는 참이다

#### Scenario: 탄소 설정이 없다

- **WHEN** 탄소 설정 없이 `recompute=current`로 부른다
- **THEN** 400이다

### Requirement: 클러스터 전력은 루트의 cluster.read로 읽는다

API는 `GET /energy`와 `GET /energy/history`에 루트의 `cluster.read`를, `GET /nodes/{key}/power`에 그 노드의 읽기 권한을 요구해야 한다(SHALL).

#### Scenario: 루트 권한이 없는 사용자

- **GIVEN** 폴더 하나의 역할만 가진 사용자다
- **WHEN** `GET /energy`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 탄소 설정은 범위를 벗어나면 받지 않는다

API는 `PATCH /settings`의 `energy.carbon`에서 `intensity_g_per_kwh`가 0~2000, 시간대가 아는 IANA 이름이나 빈 값, 일정이 64줄까지이고 줄마다
서로 다른 요일 1~7개와 서로 다른 `HH:MM` 시각(`until`은 `24:00`까지)과 강도 0~2000, `pue`가 1.0~3.0이 아니면 400으로 거절해야 한다(SHALL).

#### Scenario: 맞지 않는 값

- **WHEN** 강도 2001, PUE 3.5, 시간대 `Mars/Base`, 요일이 빈 줄, `from`과 `until`이 같은 줄 가운데 하나를 보낸다
- **THEN** 400이고 설정이 바뀌지 않는다

#### Scenario: 경계의 값

- **WHEN** 강도 0이나 2000, PUE 1.0이나 3.0, 일정 64줄, `22:00`부터 `06:00`까지인 줄을 보낸다
- **THEN** 받는다

### Requirement: 탄소 설정은 통째로 바꾸고 null로 지운다

API는 `energy.carbon`을 받으면 앞의 탄소 설정을 통째로 바꾸고 `null`이면 지우며, 감사 설명에 바꾼 값을 남겨야 한다(SHALL).

#### Scenario: 둔다

- **WHEN** 강도 424, 시간대 `Asia/Seoul`, 일정 한 줄, PUE 1.4를 보낸다
- **THEN** 200이고 `spec.energy.carbon`이 보낸 값 그대로다
- **AND** 감사 설명은 `settings energy carbon 424 g/kWh tz=Asia/Seoul schedule=1 pue=1.4`다

#### Scenario: 지운다

- **GIVEN** DPM 설정이 없다
- **WHEN** `{"energy": {"carbon": null}}`을 보낸다
- **THEN** 200이고 `spec`에 `energy`가 없으며, 감사 설명은 `settings energy carbon off`다

### Requirement: 강도 일정은 설정 시간대의 지역 시각으로 본다

탄소 강도를 셈하는 노드와 API는 일정 줄을 설정 시간대의 지역 시각(일광 절약 포함)으로 보고, 겹치면 뒤 줄을, 맞는 줄이 없으면 기본 강도를
써야 한다(SHALL).

#### Scenario: 겹치는 줄

- **GIVEN** 월요일 00:00~24:00은 100, 그 뒤 줄 월요일 12:00~13:00은 200이다
- **WHEN** 월요일 12:30과 13:00의 강도를 셈한다
- **THEN** 200과 100이다(끝 시각은 들지 않는다)

#### Scenario: 자정을 넘는 줄

- **GIVEN** 기본 강도 400, 월요일 `22:00`~`06:00`은 300이다
- **WHEN** 화요일 05:59와 화요일 23:00의 강도를 셈한다
- **THEN** 300과 400이다

#### Scenario: 이 판이 모르는 시간대

- **WHEN** 저장된 시간대 이름을 이 노드가 모른다
- **THEN** UTC로 본다

### Requirement: 전력 기능은 모든 노드가 알릴 때만 설정한다

API는 `power-metrics`를 알리지 않는 노드가 하나라도 있으면 `energy.carbon` 설정, 하드웨어 감시 설정의 `power`, 지표가 `power_w`인 경보
규칙을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있는 클러스터

- **GIVEN** `power-metrics`를 알리지 않는 노드 `old`가 있다
- **WHEN** 강도 9999를 담은 탄소 설정이나 탄소 설정을 지우는 `null`을 보낸다
- **THEN** 값 검사보다 먼저 409 `cluster_upgrading`이다

#### Scenario: 다른 두 설정

- **GIVEN** `power-metrics`만 알리지 않는 노드가 있다
- **WHEN** 맞는 값의 `power`를 담은 `PUT /nodes/{key}/hardware-settings`와 조건이 `node_metric` `power_w`인 `POST /alert-rules`를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이고, `power`를 뺀 하드웨어 감시 설정은 이 기능으로 막지 않는다
- **AND** `power`의 값이 틀렸으면 기능 검사보다 먼저 400이다

### Requirement: VM 전력은 노드 전력을 나눈 추정 몫이다

노드는 5초 표본마다 노드 전력(GPU를 더하기 전)에서 유휴 몫을 할당 메모리 비로, 나머지를 CPU 시간 비로 VM에 나누어 `VmSample.power_w`에
싣고, VM 몫의 합이 노드 전력을 넘지 않게 해야 한다(SHALL).

#### Scenario: VM 둘

- **GIVEN** 노드 300 W, 유휴 100 W, 호스트의 바쁜 CPU 시간 10초, 메모리 64 GiB다
- **WHEN** VM 둘이 CPU를 4초와 1초 쓰고 메모리를 16 GiB씩 할당받았다
- **THEN** 몫은 105 W와 45 W이고, 나누지 않은 150 W는 VM에 싣지 않는다

#### Scenario: 유휴 전력을 모른다

- **WHEN** 같은 노드에 유휴 전력이 없다
- **THEN** 유휴를 0으로 보고 모두 CPU 시간 비로 나눈다(120 W와 30 W)

#### Scenario: 막 켜진 VM

- **WHEN** 이 간격의 CPU 시간 기준이 없는 VM이 있거나 노드 전력을 모른다
- **THEN** 그 VM(노드 전력을 모르면 모든 VM)에는 `power_w`가 없다

### Requirement: Prometheus는 원천을 레이블로 전력을 낸다

노드는 `GET /metrics`에 `orbivisor_node_power_watts`를 `source` 레이블과 함께, `orbivisor_node_power_estimated`를 1(추정)이나 0으로,
`orbivisor_vm_power_watts`를 VM마다 내고, `orbivisor_cluster_power_watts`는 Raft 리더만 내야 한다(SHALL).

#### Scenario: 추정 원천

- **WHEN** 원천이 `rapl`, 노드 312.5 W, VM 41.25 W, 클러스터 900 W다
- **THEN** `orbivisor_node_power_watts{node="node1",source="rapl"} 312.5`, `orbivisor_node_power_estimated{node="node1"} 1`, `orbivisor_cluster_power_watts 900`, 그 VM의 `orbivisor_vm_power_watts` 41.25가 나온다
- **AND** GPU 전력을 더한 값이면 `source`는 `rapl+gpu`다

#### Scenario: 전력을 모르는 노드

- **WHEN** 긁은 노드의 표본에 전력이 없다
- **THEN** 그 노드와 VM의 전력 줄이 없다
- **AND** 그 노드가 리더이고 다른 노드가 전력을 알면 `orbivisor_cluster_power_watts`는 내며, 아는 노드가 하나도 없으면 그 줄도 없다

### Requirement: CLI는 합과 표시를 그대로 보인다

CLI는 `energy`, `energy history`, `node power`로 전력량을 kWh 소수 셋째 자리와 CO2e kg으로 보이고, 탄소를 모르거나 값이 빠졌으면 그 까닭을
함께 출력하며, `energy carbon set`(`energy carbon` 아래)으로 탄소 설정을 통째로 보내야 한다(SHALL).

#### Scenario: 요약

- **GIVEN** 912.4 W, 오늘 12.3456 kWh와 5200 g, 이번 달의 탄소는 모름, 추정 노드와 옛 노드 `old`가 있다
- **WHEN** `energy`를 부른다
- **THEN** `power: 912 W (partly estimated) · 424 g/kWh now · PUE 1.4`로 시작하고, 오늘은 `12.346 kWh · 5.200 kg CO2e · coverage 98%`다
- **AND** 이번 달은 `carbon unknown (set it with energy carbon set)`, 마지막 줄은 `not upgraded: old`다
- **AND** `coverage`가 0인 기간은 `carbon unknown (no data yet)`다

#### Scenario: 기간

- **WHEN** `energy history --node "node 1" --range week --recompute`를 부른다
- **THEN** `/energy/history?range=week&node=node%201&recompute=current`를 부르고 `carbon at the current intensity`를 붙인다
- **AND** `--range`를 빼면 `day`이고, 노드를 빼면 노드마다의 줄도 보인다

#### Scenario: 탄소 설정

- **WHEN** `energy carbon set --intensity 424`를 부른다
- **THEN** 주지 않은 시간대·일정·PUE는 보내지 않아 앞의 값이 지워진다
- **AND** `--schedule-file`을 주면 일정 줄의 JSON 배열을 그 파일에서, `-`면 표준 입력에서 읽어 보낸다

#### Scenario: 노드 전력

- **WHEN** `node power svc01`을 부른다
- **THEN** 지금 W·원천·나이, 유휴 전력과 `learned`나 `set`, 원천마다의 값이나 오류, WoL 포트를 보인다
- **AND** 지금 값이 없으면 `live power unsupported (source unknown)`처럼 까닭을 보인다

### Requirement: 웹은 전력을 읽는 클러스터에서만 전력 화면을 보인다

웹 화면은 전력 원천이 있는 노드가 있고 사용자에게 루트 `cluster.read`가 있을 때만 홈의 에너지 위젯을, 원천이 있는 노드에만 개요의 전력
구획을, 설정에 들어갈 수 있는 관리자에게 모든 노드가 `power-metrics`를 알릴 때만 탄소 카드를 보여야 한다(SHALL).

#### Scenario: 탄소 값이 아직 집계되지 않았다

- **WHEN** 강도를 설정했어도 해당 기간의 `co2_g`가 null이다
- **THEN** 위젯은 강도 미설정과 구별하지 않고 관리자 권한에 따라 같은 안내를 표시한다(Q-1492)

#### Scenario: 홈 위젯

- **GIVEN** 추정 노드가 섞여 412.4 W이고 PUE는 1.4, 옛 노드 `node-c`가 있다
- **WHEN** 홈을 연다
- **THEN** `412 W`, "일부 추정" 표시, `× PUE 1.4`, 오늘과 이번 달, 전력 자료가 없는 노드 `node-c`를 보인다

#### Scenario: 탄소 강도를 설정한 적이 없는 클러스터의 위젯

- **GIVEN** 전력을 읽는 노드가 있고 탄소 강도를 설정한 적이 없다
- **WHEN** 홈을 연다
- **THEN** 탄소 값이 없는 기간에 관리자는 탄소 카드(`/settings#card-energy-carbon`) 링크를 보고 나머지 사용자는 설명만 본다

#### Scenario: 노드 전력 구획

- **WHEN** 원천이 `rapl`인 노드의 개요를 연다
- **THEN** 지금 W와 추정 표시, 유휴 전력, 24시간이나 7일의 선과 그 기간의 kWh를 보이고, `coverage`가 0.99보다 작으면 그 비율도 보인다

#### Scenario: VM 개요

- **WHEN** 표본에 `power_w`가 있는 VM의 개요를 연다
- **THEN** 추정 표시와 함께 W를 보이고, 값이 없으면 줄이 없다

#### Scenario: 탄소 카드

- **WHEN** 시간대에 `Mars/Base`를 넣고 저장한다
- **THEN** 오류를 보이고 `PATCH /settings`를 보내지 않으며, 고친 뒤에는 탄소 설정 전체를 한 번에 보낸다

### Requirement: 웹의 전력 원천 대화상자는 감시 설정의 `power`만 바꾼다

웹 화면은 노드의 하드웨어 탭에서 위트니스가 아닌 노드이고 사용자에게 `cluster.admin`이 있으며 모든 노드가 `hardware-health`와 `power-metrics`를
알릴 때만 전력 원천 대화상자를 열게 하고, 저장하면 하드웨어 감시 설정의 `power` 칸만 바꿔 보내야 한다(SHALL).

#### Scenario: 맞지 않는 어림 값

- **WHEN** 유휴·최대·RAPL 덧셈에 0, 20001, 정수가 아닌 값 가운데 하나를 넣거나, 유휴 500과 최대 400을 넣거나, 원천 `model`에 유휴나 최대를 비우고 저장한다
- **THEN** 그 칸에 오류를 보이고 `PUT /nodes/{key}/hardware-settings`를 보내지 않는다

#### Scenario: 원천을 바꿔 저장한다

- **GIVEN** BMC와 `ignore`가 저장된 노드다
- **WHEN** 원천을 `rapl`, RAPL 덧셈을 60으로 바꿔 저장한다
- **THEN** `power`에 `source` `rapl`과 `rapl_overhead_w` 60을, 나머지 칸에 저장된 값을 담고 BMC 비밀번호는 뺀 `PUT`을 고치기 시작한 리비전의 `If-Match`와 함께 보낸다
- **AND** 원천이 `auto`이고 다른 칸이 모두 비었으면 `power`를 빼고 보낸다

#### Scenario: 원천마다 지금 값

- **WHEN** 원천이 `bmc_redfish`이고 RAPL도 읽는 노드에서 연다
- **THEN** 두 원천의 지금 W를 보이고 `bmc_redfish`에 쓰는 중 표시를 붙이며, 읽지 못한 원천에는 그 `error`를 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드는 차례가 앞선 새 값의 원천을 쓴다 | `crates/orbivisor-types/src/power.rs::pick_source` `crates/orbivisor-types/src/power.rs::PowerSource` `crates/orbivisord/src/hardware/power.rs::PowerCache` | `crates/orbivisor-types/src/power.rs::pick_source_table` `crates/orbivisord/src/hardware/power.rs::the_cache_falls_back_when_the_bmc_goes_quiet` `crates/orbivisord/src/hardware/power.rs::pdu_readings_come_first_and_need_mapped_outlets` | 시험 |
| 전력 설정이 쓸 원천을 좁힌다 | `crates/orbivisor-types/src/power.rs::PowerSourceSetting` `crates/orbivisord/src/hardware/power.rs::PowerCache` `crates/orbivisord/src/hardware/power.rs::PowerReader` `crates/orbivisord/src/hardware/mod.rs::load_settings` | `crates/orbivisor-types/src/power.rs::pick_source_table` | 시험 |
| 노드의 전력 설정은 범위와 짝이 맞아야 받는다 | `crates/orbivisor-types/src/power.rs::PowerMeterConfig` `crates/orbivisor-api/src/node_hardware.rs::put_hardware_settings` `crates/orbivisorctl/src/hardware.rs::node_hardware_set` `crates/orbivisor-api/src/node_hardware.rs::check_fenced_outlets` `crates/orbivisor-api/src/node_fence.rs::uses_pdu` | `crates/orbivisor-types/src/power.rs::config_checks` `crates/orbivisor-api/tests/node_hardware.rs::power_settings_are_checked_and_need_every_node` `crates/orbivisorctl/src/hardware.rs::set_power_fields_keep_the_rest` `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_needs_every_mapped_outlet_and_keeps_it` | 시험 |
| BMC 전력은 시스템 전체 값을 먼저 쓴다 | `crates/orbivisord/src/hardware/redfish.rs::power` `crates/orbivisord/src/hardware/redfish.rs::old_power_watts` `crates/orbivisord/src/hardware/ipmi.rs::parse_dcmi` `crates/orbivisord/src/hardware/ipmi.rs::sdr_watts` `crates/orbivisord/src/hardware/bmc.rs::round` `crates/orbivisord/src/hardware/power.rs::PowerReader` | `crates/orbivisord/src/hardware/redfish.rs::system_power_from_new_old_and_psus` `crates/orbivisord/src/hardware/mod.rs::the_bmc_reads_the_system_power` `crates/orbivisord/src/hardware/ipmi.rs::dcmi_power_reading` `crates/orbivisord/src/hardware/ipmi.rs::sdr_watts_prefers_the_total` | 시험 (실기 미확인) |
| 파일 원천은 전력계 값과 RAPL 카운터의 차이로 읽는다 | `crates/orbivisord/src/hardware/power.rs::read_power_meter` `crates/orbivisord/src/hardware/power.rs::read_rapl` `crates/orbivisord/src/hardware/power.rs::rapl_watts` `crates/orbivisord/src/hardware/power.rs::PowerReader` | `crates/orbivisord/src/hardware/power.rs::the_acpi_power_meter_is_read_in_microwatts` `crates/orbivisord/src/hardware/power.rs::rapl_takes_packages_and_dram_and_survives_the_wrap` | 시험 (실기 미확인) |
| 노드 전체를 재지 않는 원천은 추정으로 표시한다 | `crates/orbivisor-types/src/power.rs::estimated` `crates/orbivisor-types/src/power.rs::model_watts` `crates/orbivisord/src/hardware/power.rs::PowerCache` `crates/orbivisord/src/metrics/sampler.rs::attach_gpus` | `crates/orbivisor-types/src/power.rs::model_is_a_line_between_idle_and_max` `crates/orbivisord/src/hardware/power.rs::the_cache_falls_back_when_the_bmc_goes_quiet` | 시험 (실기 미확인) |
| 유휴 전력은 설정 값이 먼저이고 없으면 잰 기록에서 배운다 | `crates/orbivisor-types/src/power.rs::learn_idle` `crates/orbivisord/src/hardware/power.rs::PowerCache` `crates/orbivisord/src/metrics/history.rs::learn_idle` | `crates/orbivisor-types/src/power.rs::learn_idle_table` `crates/orbivisord/src/hardware/power.rs::idle_is_learned_from_the_power_history` `crates/orbivisord/src/metrics/history.rs::idle_learning_reads_the_power_history_daily` | 시험 |
| 전력 요약은 바뀔 때만 노드 상태에 쓴다 | `crates/orbivisord/src/hardware/power.rs::changed` `crates/orbivisord/src/hardware/mod.rs::write_power` `crates/orbivisord/src/hardware/mod.rs::ready` | `crates/orbivisord/src/hardware/power.rs::status_rewrites_only_on_real_changes` `crates/orbivisord/src/hardware/mod.rs::power_status_is_written_only_with_a_source_and_the_feature` | 시험 |
| 노드는 물리 포트의 Wake-on-LAN을 읽는다 | `crates/orbivisord/src/hardware/power.rs::parse_ethtool_wol` `crates/orbivisord/src/hardware/power.rs::port_mac` `crates/orbivisord/src/hardware/power.rs::PowerReader` | `crates/orbivisord/src/hardware/power.rs::ethtool_wake_on_lan` | 시험 (실기 미확인) |
| 노드 하나의 전력은 요약과 지금 값을 함께 답한다 | `crates/orbivisor-api/src/node_hardware.rs::get_node_power` `crates/orbivisor-api/src/node_hardware.rs::read_live` `crates/orbivisor-api/src/node_hardware.rs::LiveMissing` | `crates/orbivisor-api/tests/node_hardware.rs::node_power_shows_the_summary_and_the_live_values` `crates/orbivisor-api/tests/node_hardware.rs::node_power_is_unsupported_on_old_and_missing_nodes` | 시험 |
| 전력을 아는 표본만 따로 둔 파일에 기록한다 | `crates/orbivisor-types/src/metrics.rs::power_values` `crates/orbivisor-types/src/metrics.rs::POWER_FIELDS` `crates/orbivisord/src/metrics/history.rs::power` | `crates/orbivisord/src/metrics/history.rs::power_is_written_apart_and_read_whole` `crates/orbivisor-types/src/metrics.rs::power_values_need_a_power_reading` | 시험 |
| 탄소는 잰 때의 강도로 기록한다 | `crates/orbivisord/src/metrics/sampler.rs::co2_rate` `crates/orbivisor-types/src/energy.rs::intensity_at` | `crates/orbivisord/src/metrics/sampler.rs::co2_rate_uses_the_intensity_at_the_sample_time` `crates/orbivisor-api/tests/energy.rs::history_integrates_with_coverage_pue_and_recompute` | 시험 |
| 전력량은 값이 있는 칸만 더하고 빈 시간을 드러낸다 | `crates/orbivisor-types/src/energy.rs::integrate` `crates/orbivisor-api/src/energy.rs::totals_of` `crates/orbivisor-types/src/metrics_math.rs::choose_tier` | `crates/orbivisor-types/src/energy.rs::integrate_sums_avg_times_cell_length` `crates/orbivisor-types/src/energy.rs::integrate_leaves_unknown_cells_to_coverage` `crates/orbivisor-api/tests/energy.rs::history_integrates_with_coverage_pue_and_recompute` | 시험 |
| 대기 시간의 전력량은 합에 넣지 않고 따로 낸다 | `crates/orbivisor-types/src/energy.rs::integrate` `crates/orbivisor-api/src/energy.rs::standby_spans` `crates/orbivisor-api/src/energy.rs::standby_w` `crates/orbivisor-types/src/dpm.rs::standby_spans` | `crates/orbivisor-types/src/energy.rs::integrate_counts_standby_apart_and_applies_pue` `crates/orbivisor-api/tests/energy.rs::energy_reports_standby_seconds_from_the_power_cycles` | 시험 |
| PUE는 답의 전력량과 탄소에만 곱한다 | `crates/orbivisor-types/src/energy.rs::integrate` `crates/orbivisor-api/src/energy.rs::get_energy_history` | `crates/orbivisor-types/src/energy.rs::integrate_counts_standby_apart_and_applies_pue` `crates/orbivisor-api/tests/energy.rs::history_integrates_with_coverage_pue_and_recompute` | 시험 |
| 합의 추정과 근사를 표시로 알린다 | `crates/orbivisor-types/src/energy.rs::EnergyTotals` `crates/orbivisor-types/src/energy.rs::integrate` `crates/orbivisor-api/src/energy.rs::estimated` | `crates/orbivisor-types/src/energy.rs::totals_add_up_over_nodes` `crates/orbivisor-types/src/energy.rs::integrate_on_six_hour_cells_is_approximate` | 시험 |
| 클러스터 요약은 지금 전력과 오늘·이번 달 합을 낸다 | `crates/orbivisor-api/src/energy.rs::get_energy` `crates/orbivisor-api/src/energy.rs::live` `crates/orbivisor-api/src/energy.rs::powered_nodes` `crates/orbivisor-types/src/energy.rs::period_starts` | `crates/orbivisor-api/tests/energy.rs::energy_sums_nodes_and_marks_old_and_unreachable_ones` `crates/orbivisor-types/src/energy.rs::periods_follow_the_time_zone` `crates/orbivisor-api/tests/energy.rs::energy_reports_standby_seconds_from_the_power_cycles` | 시험 |
| 읽지 못한 노드는 합에서 빼고 까닭을 알린다 | `crates/orbivisor-api/src/energy.rs::sort_out` `crates/orbivisor-api/src/energy.rs::ask` `crates/orbivisor-api/src/energy.rs::get_energy_history` `crates/orbivisor-api/src/metrics_history.rs::history_error` | `crates/orbivisor-api/tests/energy.rs::energy_sums_nodes_and_marks_old_and_unreachable_ones` `crates/orbivisor-api/tests/energy.rs::history_of_one_node_says_why_it_cannot_answer` `crates/orbivisor-api/src/metrics_history.rs::history_errors_map_to_api_errors` | 시험 |
| 기간 조회는 범위와 점 수를 검사하고 열만 줄인다 | `crates/orbivisor-api/src/energy.rs::EnergyHistoryParams` `crates/orbivisor-api/src/energy.rs::get_energy_history` `crates/orbivisor-api/src/metrics_history.rs::HistoryParams` `crates/orbivisor-types/src/metrics_math.rs::group_size` | `crates/orbivisor-api/tests/energy.rs::history_integrates_with_coverage_pue_and_recompute` `crates/orbivisor-api/src/metrics_history.rs::params_make_a_window_or_say_why_not` | 시험 |
| 다시 셈하기는 지금 탄소 설정을 쓴다 | `crates/orbivisor-api/src/energy.rs::Recompute` `crates/orbivisor-api/src/energy.rs::get_energy_history` `crates/orbivisor-types/src/energy.rs::integrate` | `crates/orbivisor-api/tests/energy.rs::history_integrates_with_coverage_pue_and_recompute` `crates/orbivisor-types/src/energy.rs::integrate_recomputes_with_the_current_schedule` | 시험 |
| 클러스터 전력은 루트의 cluster.read로 읽는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/energy.rs::get_energy` `crates/orbivisor-api/src/energy.rs::get_energy_history` | — | 코드 |
| 탄소 설정은 범위를 벗어나면 받지 않는다 | `crates/orbivisor-types/src/energy.rs::CarbonSettings` `crates/orbivisor-types/src/energy.rs::CarbonSettingsError` `crates/orbivisor-api/src/settings.rs::EnergyPatch` | `crates/orbivisor-types/src/energy.rs::carbon_validation` `crates/orbivisor-api/tests/energy.rs::carbon_settings_are_checked_gated_and_cleared` | 시험 |
| 탄소 설정은 통째로 바꾸고 null로 지운다 | `crates/orbivisor-api/src/settings.rs::EnergyPatch` `crates/orbivisor-api/src/settings.rs::carbon_note` `crates/orbivisor-types/src/energy.rs::EnergySettings` | `crates/orbivisor-api/tests/energy.rs::carbon_settings_are_checked_gated_and_cleared` | 시험 |
| 강도 일정은 설정 시간대의 지역 시각으로 본다 | `crates/orbivisor-types/src/energy.rs::intensity_at` `crates/orbivisor-types/src/energy.rs::zone` | `crates/orbivisor-types/src/energy.rs::intensity_at_table` `crates/orbivisor-types/src/energy.rs::intensity_at_midnight_overlap_and_dst` | 시험 |
| 전력 기능은 모든 노드가 알릴 때만 설정한다 | `crates/orbivisor-types/src/node.rs::POWER_METRICS` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/node_hardware.rs::put_hardware_settings` `crates/orbivisor-types/src/alert.rs::is_power` | `crates/orbivisor-api/tests/energy.rs::carbon_settings_are_checked_gated_and_cleared` `crates/orbivisor-api/tests/energy.rs::the_power_alert_metric_needs_every_node_to_know_it` `crates/orbivisor-api/tests/node_hardware.rs::power_settings_are_checked_and_need_every_node` | 시험 |
| VM 전력은 노드 전력을 나눈 추정 몫이다 | `crates/orbivisor-types/src/power.rs::vm_shares` `crates/orbivisord/src/metrics/sampler.rs::apply_shares` `crates/orbivisord/src/metrics/sampler.rs::ShareBase` | `crates/orbivisor-types/src/power.rs::vm_shares_table` `crates/orbivisord/src/metrics/sampler.rs::vm_samples_carry_their_power_share` | 시험 |
| Prometheus는 원천을 레이블로 전력을 낸다 | `crates/orbivisor-api/src/prometheus.rs::render` `crates/orbivisor-api/src/prometheus.rs::Snapshot` `crates/orbivisor-api/src/energy.rs::cluster_power_now` | `crates/orbivisor-api/src/prometheus.rs::renders_power_lines` `crates/orbivisor-api/src/prometheus.rs::renders_gpu_lines` | 시험 |
| CLI는 합과 표시를 그대로 보인다 | `crates/orbivisorctl/src/energy.rs::energy` `crates/orbivisorctl/src/energy.rs::summary` `crates/orbivisorctl/src/energy.rs::totals_text` `crates/orbivisorctl/src/hardware.rs::node_power_show` `crates/orbivisorctl/src/hardware.rs::print_power` | `crates/orbivisorctl/src/energy.rs::summary_shows_power_totals_and_nodes` `crates/orbivisorctl/src/energy.rs::history_asks_with_the_range_node_and_recompute` `crates/orbivisorctl/src/energy.rs::carbon_set_patches_the_whole_carbon_settings` `crates/orbivisorctl/src/hardware.rs::power_shows_the_source_idle_and_ports` `crates/orbivisorctl/src/energy.rs::totals_without_data_do_not_ask_for_a_carbon_setting` | 시험 |
| 웹은 전력을 읽는 클러스터에서만 전력 화면을 보인다 | `web/src/energy/gate.ts::hasPower` `web/src/pages/DashboardPage.tsx::DashboardPage` `web/src/dashboard/EnergyWidget.tsx::EnergyWidget` `web/src/nodes/power.tsx::NodePowerSection` `web/src/nodes/NodeOverview.tsx::NodeOverview` `web/src/vms/detail/OverviewTab.tsx::PowerLine` `web/src/settings/SettingsPage.tsx::EnergySlot` `web/src/energy/settings.ts::carbonErrors` `web/src/dashboard/EnergyWidget.tsx::Period` | `web/src/dashboard/EnergyWidget.test.tsx` `web/src/nodes/power.test.tsx` `web/src/settings/EnergySection.test.tsx` | 시험 |
| 웹의 전력 원천 대화상자는 감시 설정의 `power`만 바꾼다 | `web/src/nodes/PowerMeterDialog.tsx::PowerMeterDialog` `web/src/nodes/PowerMeterDialog.tsx::meterErrors` `web/src/nodes/PowerMeterDialog.tsx::meterOf` `web/src/hardware/BmcDialog.tsx::specOf` `web/src/hardware/HardwareTab.tsx::HardwareTab` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — 탄소 값이 없는 경우 관리자 링크와 일반 사용자 설명을 분리했다. 집계 지연과 강도 미설정의 표시 차이는 여전히 없다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-07-energy-design.md` §4~§7과 계획 93(`docs/superpowers/plans/2026-12-07-plan93-energy.md`)이 원천 차례,
    기록 파일, kWh·탄소, VM 몫, 탄소 설정, 기능 `power-metrics`를 만들었다.
  - 계획 94가 추정 원천에 GPU 전력을 더했고, 계획 123이 원천 `pdu`를 차례의 맨 앞에 넣었다.
- **실기 확인**: 아래 넷은 문서가 실제 장비로 확인하지 않았다고 밝힌 것이고, 그 흐름이 든 요구사항 넷에만 `(실기 미확인)`을 붙였다.
  - BMC의 전력 경로와 `ipmitool dcmi` — `docs/guide/energy.md` "한계"
  - `acpi_power_meter`와 RAPL — 같은 곳
  - `ethtool`로 WoL을 지원하는 포트와 본딩 포트를 읽는 것 — 같은 곳. 계획 93의 실험실 기록은 virtio 포트의 출력에 `Supports Wake-on` 줄이 없는 것만 봤다.
  - 진짜 GPU의 전력을 추정 원천에 더하는 것 — `docs/guide/gpu.md`의 한계 목록. 같은 요구사항의 모델 원천은 계획 93의 실험실에서 확인했다.
- **문서와 코드의 차이**:
  - `docs/guide/energy.md` "쓸 수 있는 때와 권한" — 기능 `power-metrics`가 드는 것에 `GET /energy*`를 넣고 모든 노드가 이 판이 아니면 409라고
    했다 — 코드는 섞인 판에서도 200으로 답하고 옛 노드를 `unsupported`에 담으며, 409는 옛 노드 하나를 `node`로 물을 때만이다(같은 문서의
    "기록과 kWh"는 코드와 같다).
  - `docs/guide/energy.md` "쓸 수 있는 때와 권한"과 `docs/guide/access.md` — `GET /nodes/{key}/power`도 루트 `cluster.read`다 — 그 노드의 읽기 권한만 보므로
    노드의 폴더를 맡은 사용자도 읽는다(`crates/orbivisor-api/src/authz_routes.rs::ROUTES`).
  - `docs/guide/energy.md` "전력 읽기" — 호스트 안 DCMI는 한 번 값이 없으면 지원 안 함으로 보고 SDR로 간다 — 호스트 안 IPMI는 30초마다
    DCMI를 다시 묻고 그때마다 SDR 값으로 대신한다. 기억하고 다시 묻지 않는 것은 LAN의 IPMI다
    (`crates/orbivisord/src/hardware/power.rs::PowerReader`, `crates/orbivisord/src/hardware/bmc.rs::round`).
  - `docs/guide/energy.md` "전력 읽기" — 원천이 하나도 없는 노드는 노드 상태에 쓰지 않는다 — 요약을 쓴 적이 있는 노드가 원천을 잃으면 원천을
    뺀 요약을 쓴다(`crates/orbivisord/src/hardware/power.rs::changed`).
  - `docs/guide/energy.md` "전력 읽기" — `none`은 읽지 않는다 — 고르지 않을 뿐 BMC·RAPL 같은 원천은 계속 읽고 `live.sources`에 보인다
    (`crates/orbivisord/src/hardware/power.rs::PowerReader`).
  - `docs/guide/energy.md` "기록과 kWh"·"CLI·API 요약"과 설계 §13 — `orbivisorctl energy [--json]` — 그런 옵션은 없고 전역 `--output json`이다
    (`crates/orbivisorctl/src/cli.rs::Output`).
  - `docs/guide/web-ui.md` 에너지 화면의 노드 개요 — 오늘·이번 달 kWh·탄소를 보인다 — 화면은 고른 24시간이나 7일의 합만 보인다
    (`web/src/nodes/power.tsx::NodePowerSection`).
  - `docs/guide/hardware.md` "전력 원천" — 대화상자가 배운 유휴 W를 보인다 — 빈 유휴 칸에 "배운 값"이라는 자리 글만 있고 W는 없다
    (`web/src/nodes/PowerMeterDialog.tsx::PowerMeterDialog`).
  - `docs/guide/gpu.md`의 노드 전력 — Prometheus와 화면의 원천이 `rapl+gpu`·`model+gpu`다 — Prometheus의 레이블만 그렇고 웹에는 그 표시가 없다.
  - 원천의 차례나 목록에 PDU가 빠진 글: `GET /nodes/{key}/power`와 `PUT /nodes/{key}/hardware-settings`의 API 설명, `orbivisor_node_power_watts`의 도움말,
    `docs/guide/glossary.md`의 "전력 원천", `docs/guide/web-ui.md`의 전력 원천 대화상자, `terraform/docs/resources/node_hardware.md` — `pdu`가 차례의 맨 앞이고
    설정 `source`로도 고를 수 있다(`crates/orbivisor-types/src/power.rs::PowerSource`).
  - 설계 §4.3 — `wol`의 `enabled`가 `"g"` 같은 글이고 `idle_w`가 소수다 — 참·거짓과 정수다.
  - 설계 §6.2 — 유휴 전력은 측정 원천의 칸만으로 배운다 — 기록 칸에 원천이 없어, 지금 원천이 측정 원천이면 지난 1주에 섞인 RAPL·모델 칸도 재료가
    된다(`crates/orbivisor-types/src/power.rs::learn_idle`).
  - 설계 §13 — `GET /energy`에 아낀 kWh가 있다 — 대기 노드 수만 있고 아낀 전력량은 `GET /dpm`에 있다(`crates/orbivisor-types/src/energy.rs::EnergySummary`).
  - D-397(유휴 전력을 모를 때의 아낀 Wh)은 이미 대장에 있다. 셈의 주인은 `node-standby`다.
- **시험이 없는 시나리오**:
  - "전력 설정이 쓸 원천을 좁힌다"의 "BMC를 설정한 노드"와 고르지 않은 원천도 읽는 것
  - "BMC 전력은 시스템 전체 값을 먼저 쓴다"의 "값이 없던 길", "호스트 안 IPMI", "BMC에 전력 값이 없다"
  - "파일 원천은 …"에서 새 값을 셈하지 못한 회차에 앞 값을 쓰는 것(시험은 셈 함수만 본다), "카운터를 읽을 권한이 없다"의 `error` 글(시험은 읽지 못한 것으로 가르는 데까지 보고, root로 돌면 그 단언을 건너뛴다)
  - "노드 전체를 재지 않는 원천은 추정으로 표시한다"의 "GPU가 있는 노드"(레이블 `rapl+gpu`를 그리는 것만 시험이 본다)
  - "유휴 전력은 …"의 "원천이 바뀐다", "전력 요약은 …"에서 유휴 전력이 생기거나 없어질 때와 원천 목록·배움 여부·WoL 포트·PDU 매핑 확인만 바뀔 때, "노드는 물리 포트의 …"의 "읽지 못하는 포트" 가운데 `ethtool`이 없을 때, 포트를 16개까지만 읽는 것
  - "노드 하나의 전력은 …"의 `live_missing` `unreachable`
  - "전력량은 값이 있는 칸만 …"의 "탄소를 일부만 안다"와 "아직 닫히지 않은 칸"(기록 쪽 시험은 닫히지 않은 30분 칸이 비는 것만 본다. 6시간 칸은 계획 93의 실험실
    기록이 봤다)
  - "클러스터 요약은 …"의 "전력을 아는 노드가 없다", "읽지 못한 노드는 …"의 "시계가 어긋난 노드"
  - "탄소 설정은 통째로 바꾸고 …"의 앞 설정에 있던 칸을 빼면 지워지는 것과 감사 설명
  - "전력 기능은 …"에서 `null`의 409와, `power`의 값 검사가 기능 검사보다 먼저인 것
  - "Prometheus는 …"에서 리더만 클러스터 전력을 내는 것과, 자기 전력을 모르는 리더가 클러스터 줄을 내는 것
  - "CLI는 …"의 `energy carbon set`이 빠진 칸을 지우는 것과 `--schedule-file -`, `energy history`에서 `--range`를 뺀 `day`와 노드를 뺀 때의 노드 줄
  - "웹은 …"의 "VM 개요", 홈 위젯의 `cluster.read` 조건, 원천이 없는 노드의 개요에 전력 구획이 없는 것
- **다루지 않는 것**:
  - PDU 장치·읽기·kWh 맞춤, 콘센트 매핑(`power.outlets`·`--pdu-outlet`·대화상자의 콘센트 줄)과 그 검사(원천 `pdu`에 콘센트가 없을 때의 400 포함), 매핑한 콘센트가
    없는 노드가 PDU 값을 받지 않거나 버리는 것, 어긋남(`pdu_check`), 콘센트 제어 — `pdu`
  - `PUT /nodes/{key}/hardware-settings`의 권한·통째 바꾸기·`power` 말고 다른 칸과 기능 `hardware-health`의 409, BMC 연결과 Redfish 요청 예산 — `hardware-health`
  - VM·폴더의 사용량 장부에 쌓는 kWh·탄소(PUE를 곱하지 않는다)와 기능 `usage-energy` — `usage-metering`, 그 합의 질의와 내보내기 열(`include=energy`) — `usage-reports`
  - 대기·깨우기·아낀 Wh와 `orbivisor_node_standby` — `node-standby`, 깨우기 방법과 `standby_w`의 검사 — `node-power-settings`
  - `energy.dpm`과 DPM 카드, 탄소 시간대를 쓰는 끄기 허용 창 — `dpm`
  - `PATCH /settings`의 권한·리비전·감사 덮어쓰기(Q-566) — `cluster-settings`, 저장 막대와 카드의 공통 규칙 — `settings-ui`
  - 기록의 층·보존·범위 상한과 거친 칸이 값을 가지는 조건(절반 이상을 앎) — `metrics-history`, 5초 표본 — `metrics`, `GET /metrics` 끝점의 권한과 켜기 — `prometheus`
  - `node_metric` 조건의 평가 — `alert-rules`, GPU 전력 읽기와 GPU 지표 — `gpu-monitoring`, 권한 계산 — `effective-permissions`
- **남은 의문**:
  - 결함 의심: 거친 칸이 빈 시간과 대기 시간까지 전력량에 넣는다. 지금 동작 — 30분·6시간 칸은 아는 1분 칸이 절반 이상이면 값을 가지고, 합은 그 평균에 칸 전체
    길이를 곱한다. 6시간 칸에서 2시간 대기하고 4시간 400 W면 1.6이 아니라 2.4 kWh이고, 대기 2시간은 `standby_s`에도 들며 `coverage`는 1이다. 의심하는 까닭 —
    안내서와 설계 §5.3은 빈 시간을 지어내지 않고 `coverage`로 드러낸다고 하고, `EnergyTotals`의 설명은 `kwh`에서 대기 몫을 뺀다고 한다. `approx`는 6시간 칸에만 붙고
    그 설명도 이 경우를 들지 않는다. 앵커 `crates/orbivisor-types/src/energy.rs::integrate`, `crates/orbivisor-types/src/metrics_math.rs::consolidate_aggs`. 코드로만 확인,
    재현하지 않음.
  - 결함 의심: 대기 중인 노드가 이번 달 합에서 통째로 빠진다. 지금 동작 — 대기 노드는 꺼져 있어 `unreachable`이 되고, 그 달에 이미 쓴 전력량과 `standby_s`·`standby_kwh`까지
    합에서 빠졌다가 깨어나면 돌아온다. `coverage`는 답한 노드의 평균이라 줄지 않는다. 의심하는 까닭 — DPM이 노드를 재우면 이번 달 합이 줄었다가 늘고, 대기
    전력량은 정작 대기 중에 보이지 않으며, 뜻한 대기가 CLI에 `did not answer`, 웹에 자료 없음으로 나온다. 앵커 `crates/orbivisor-api/src/energy.rs::get_energy`,
    `crates/orbivisor-api/src/metrics_history.rs::read_history`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 추정 원천인 GPU 노드의 지금 전력이 두 곳에서 다르다. 지금 동작 — `GET /energy`, 기록, Prometheus는 GPU 전력을 더한 표본을 쓰지만
    `GET /nodes/{key}/power`의 `live.watts`와 웹 노드 개요의 지금 W, `node power`는 더하지 않은 값이다. 의심하는 까닭 — 같은 화면의 선은 GPU를
    더한 기록이라 지금 W와 어긋나고, `docs/guide/gpu.md`는 화면에도 더한다고 적었다. 앵커 `crates/orbivisord/src/hardware/power.rs::PowerCache`,
    `crates/orbivisord/src/metrics/sampler.rs::attach_gpus`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 웹이 탄소 강도를 설정한 클러스터에도 "강도 설정" 안내를 보일 수 있다. 지금 동작 — 홈 위젯과 노드 구획은 `co2_g`가 `null`이면 늘
    강도가 없다고 안내한다. 의심하는 까닭 — 기록이 아직 없는 기간(이번 달을 6시간 칸으로 셈하는데 닫힌 칸이 없을 때)이나 강도를 막 설정한 때도
    `co2_g`가 `null`이다. 계획 93의 실험실 기록은 CLI의 같은 증상을 결함으로 보고 `coverage`가 0이면 자료 없음이라고 말하게 고쳤는데 웹은 그대로다. 앵커
    `web/src/dashboard/EnergyWidget.tsx::EnergyWidget`, `web/src/nodes/power.tsx::NodePowerSection`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 전원 공급 장치 입력의 합이 실제보다 새 값으로 보인다. 지금 동작 — `EnvironmentMetrics`의 값도 옛 `Power`도 없는 Redfish BMC에서는 10분마다 읽는 상세의
    PSU 값을 더하면서 회차마다 지금 읽은 것으로 적어, 10분쯤 된 값도 `age_s`가 60초 안이고 180초 한도에 걸리지 않는다. 의심하는 까닭 — 안내서는 이 원천을 60초
    간격이라고 하고 오래된 값은 다음 원천으로 넘긴다고 한다. 앵커 `crates/orbivisord/src/hardware/redfish.rs::power`, `crates/orbivisord/src/hardware/bmc.rs::take`. 코드로만 확인,
    재현하지 않음.
  - 결함 의심: BMC의 종류를 바꾸면 옛 종류의 값이 남는다. 지금 동작 — Redfish와 IPMI 사이를 바꿔도 옛 원천의 값을 지우지 않아 나이 180초까지 전력으로 뽑힐 수 있고,
    `live.sources`에는 BMC 설정을 지우거나 데몬을 다시 시작할 때까지 남는다. 의심하는 까닭 — BMC 설정을 지우면 두 원천을 비우고, 같은 종류의 다른 BMC로 바꾸면 앞 값이 곧
    사라진다. 앵커 `crates/orbivisord/src/hardware/mod.rs::load_settings`. 코드로만 확인, 재현하지 않음.
  - 의문: 섞인 판에서는 노드 상태의 요약을 새로 쓰지 않으므로, 요약이 없는 추정 원천 노드의 줄은 `estimated`가 참이어도 그 노드의 `today`·`month`
    합은 거짓으로 나온다(`crates/orbivisor-api/src/energy.rs::estimated`). 의도인지 확인하지 못했다.
  - 의문: 다시 시작한 뒤 처음 유휴 전력을 배우려 할 때 원천이 아직 없거나 추정 원천이면 실패로 보고 1시간 뒤에야 다시 봐, 그동안 유휴 전력이 없을 수 있다
    (`crates/orbivisord/src/metrics/history.rs::learn_idle`). 첫 기록과 첫 BMC 회차 가운데 무엇이 먼저인지는 확정하지 못했다.
  - 의문: `GET /energy`의 `standby_nodes`는 단계 `standby`만 세는데, 안내서가 대기 노드 수라고 한 `sum(orbivisor_node_standby)`는 깨우기에 실패한 노드도 센다
    (`crates/orbivisor-api/src/energy.rs::get_energy`). 의도인지 확인하지 못했다.
