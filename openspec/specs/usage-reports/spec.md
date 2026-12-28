# usage-reports

> 기준 main `6f633c4b` (2026-12-24) · 도메인 observe · 계보 계획 87, 93, 94 · 안내서 `docs/guide/usage.md#쓸-수-있는-때와-권한`

## Purpose

`usage-metering`이 쌓은 장부를 기간으로 묻고 보이고 내보낸다. 관리자와 읽기 권한이 있는 사용자가 기간을 골라 VM별·폴더별·볼륨별 합을 API·CLI·웹에서
보고, 청구에 쓸 CSV·JSON으로 내보낸다. 재지 못한 몫은 채워 넣지 않고 덮음과 품질 표시로 드러낸다.

## Requirements

### Requirement: 사용량 질의는 모든 노드가 계량을 알 때만 답한다

API는 기능 `metering`을 알리지 않는 노드가 하나라도 있으면 `GET /usage/vms`, `GET /usage/vms/{key}`, `GET /usage/folders`,
`GET /usage/volumes`, `GET /usage/export`를 404 `metering_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 업그레이드 중이다

- **WHEN** 세 노드 가운데 하나가 옛 판이고 사용자가 다섯 끝점을 올바른 조건으로 부른다
- **THEN** 다섯 끝점 모두 404 `metering_unavailable`이다

### Requirement: 질의는 빈 구간이 없는 장부로 답한다

API는 요청받은 노드의 장부에 빈 구간이 있거나 그 노드가 구성원이 아니면 빈 구간이 없는 다른 구성원의 장부를 읽어 답해야 한다(SHALL).

#### Scenario: 방금 합류한 노드에 묻는다

- **GIVEN** 노드 B의 장부에는 VM `far`가 없고 빈 구간이 있으며 노드 A의 장부에는 있다
- **WHEN** 사용자가 노드 B에 `GET /usage/vms?period=1d`를 부른다
- **THEN** 답에 `far`가 있다

#### Scenario: 온전한 장부가 없다

- **WHEN** 답할 수 있는 구성원의 장부에 모두 빈 구간이 있다
- **THEN** 503 `metering_unavailable`이다

### Requirement: 기간은 요청한 시간대로 자른다

API는 `period`(기본 `this_month`)나 `from`·`until`을 요청의 `tz`(기본 `UTC`)로 풀고, 끝을 지금보다 뒤로 두지 않으며, 풀 수 없는 기간은
400으로 거절해야 한다(SHALL).

#### Scenario: 서울의 이번 달

- **WHEN** `period=this_month&tz=Asia/Seoul`로 묻는다
- **THEN** 시작은 UTC 전날 15시이고 끝은 지금이다

#### Scenario: 지금부터 한 달 앞

- **GIVEN** 요청한 시간대로 지금이 2027-03-15 10:00이다
- **WHEN** `period=1mo`로, 이어서 `period=1y`로 묻는다
- **THEN** 시작은 앞달 같은 날인 2027-02-15 10:00과 앞해 같은 날인 2026-03-15 10:00이다

#### Scenario: 사용자 지정 기간

- **WHEN** `from`만 주거나 `period=custom`과 `from`을 준다
- **THEN** 그때부터 지금까지를 답한다

#### Scenario: 막대 단위

- **WHEN** 닷새 창에서 VM 하나를 `step=day`로 묻는다
- **THEN** 요청한 시간대의 날마다 막대 다섯 개를 준다

#### Scenario: 막대 단위를 주지 않는다

- **WHEN** VM 하나를 `step` 없이 하루, 30일, 1년, 3년 창으로 묻는다
- **THEN** 막대는 차례로 시간, 날, 달, 해 단위다

#### Scenario: 풀 수 없는 기간

- **WHEN** 모르는 시간대나 기간 이름, 읽을 수 없는 시각, 빈 기간, 10년보다 긴 기간, 막대가 1000개를 넘는 `step`을 보낸다
- **THEN** 400으로 거절한다

#### Scenario: 짝이 맞지 않는 조건

- **WHEN** `custom`이 아닌 `period`에 `from`이나 `until`을 함께 주거나, `from` 없이 `until`이나 `period=custom`만 주거나, 모르는 질의 이름을 준다
- **THEN** 400으로 거절한다

### Requirement: 사용은 기간 안에 시작한 UTC 정시 칸만 센다

API는 CPU·디스크·네트워크·전력·GPU 사용을 시작이 기간 안에 든 UTC 정시 칸으로만 더하고, 센 범위를 `window`로, 기간과 막대의 경계가 칸과 맞는지를
`hour_aligned`로 알려야 한다(SHALL).

#### Scenario: 지금까지 한 시간

- **GIVEN** 지금이 13:47 UTC다
- **WHEN** `period=1h`로 묻는다
- **THEN** 할당과 실행은 12:47부터 세고 사용은 13시 칸만 센다
- **AND** `window`는 13:00부터 13:47까지다

#### Scenario: 30분 어긋난 시간대

- **WHEN** `tz=Asia/Kolkata`의 날 막대로 묻는다
- **THEN** 막대의 경계는 그 시간대의 자정이고 `hour_aligned`는 `false`다

#### Scenario: 한 시간 안에 폴더를 옮겼다

- **GIVEN** VM이 10:30 UTC에 `/a`에서 `/b`로 옮겨졌다
- **WHEN** 그날의 사용을 본다
- **THEN** 10시 칸은 통째로 `/a`의 몫이고 11시 칸부터 `/b`의 몫이다

#### Scenario: 날 합으로 접힌 기간

- **WHEN** 날 합으로 접힌 날의 중간에서 끝나는 기간을 묻는다
- **THEN** 그 날의 합이 통째로 들고 `hour_aligned`는 `false`다

### Requirement: 지금 시간은 노드의 열린 칸으로 채우고 확정을 알린다

API는 마지막 시간 칸이 끝나고 2분이 지나지 않은 기간에는 노드들의 열린 칸을 더해 `open`을 `true`로, 그렇지 않고 끝에서 7일이 지난 기간에는
`final`을 `true`로 답해야 한다(SHALL).

#### Scenario: 오늘을 본다

- **GIVEN** 장부에 받은 패킷 100개가 있고 노드의 열린 칸에 7개가 있다
- **WHEN** 지금까지의 기간을 묻는다
- **THEN** 받은 패킷은 107개이고 `open`은 `true`, `final`은 `false`다

#### Scenario: 지난 기간

- **WHEN** 끝난 지 7일이 안 된 기간과 7일이 지난 기간을 묻는다
- **THEN** 둘 다 `open`은 `false`이고 `final`은 뒤의 것만 `true`다

#### Scenario: 답하지 않는 노드

- **WHEN** 노드 하나가 5초 안에 열린 칸을 주지 않는다
- **THEN** 그 노드의 열린 칸 없이 답한다

### Requirement: 그때 폴더를 볼 수 있는 구간만 보인다

API는 VM의 구간마다 VM이 그 구간의 폴더에 있다고 보고 그 VM의 `system.read`를 확인해, 볼 수 없는 구간은 합에서 빼고 그 수를
`hidden_segments`로 알려야 한다(SHALL).

#### Scenario: VM이 폴더를 옮겨 다녔다

- **GIVEN** VM이 `/a`, `/b`, 지운 폴더에 하루씩 있었다
- **WHEN** `/a`만 볼 수 있는 사용자가 사흘을 묻는다
- **THEN** 실행 시간은 24시간이고 `hidden_segments`는 2다

#### Scenario: VM에 직접 준 권한

- **GIVEN** 사용자의 권한은 VM 하나에 직접 준 `viewer`뿐이고 그 VM은 `/a`에서 `/b`로 옮겨졌다
- **WHEN** 두 폴더에 있던 기간을 묻는다
- **THEN** 두 구간이 모두 나온다
- **AND** 그 가운데 한 폴더를 지웠으면 그 폴더에 있던 구간은 루트의 `system.read`가 있어야 보인다

#### Scenario: 볼 수 없는 VM

- **WHEN** 같은 사용자가 다른 폴더에만 있던 VM을 id로 묻는다
- **THEN** 404로 답한다

#### Scenario: 볼륨

- **WHEN** 사용자가 `GET /usage/volumes`를 부른다
- **THEN** 사건에 적힌 풀을 볼 수 있는 볼륨만 나온다

### Requirement: 할당·실행·사용을 따로 셈하고 마지막에 한 번 반올림한다

API는 vCPU·시간과 메모리 GiB·시간을 VM이 있던 동안(`…_allocated`)과 돌던 동안(`…_running`)으로, 디스크 GiB·시간을 붙어 있던 동안으로
정수로 셈한 뒤 소수 셋째 자리까지 한 번만 반올림해야 한다(SHALL).

#### Scenario: vCPU를 늘린다

- **GIVEN** VM이 닷새 동안 쉬지 않고 돌았다
- **WHEN** 이틀 뒤 1 vCPU에서 2 vCPU로 늘었다
- **THEN** `vcpu_hours_allocated`와 `vcpu_hours_running`은 192다

#### Scenario: 볼륨을 늘리고 뗀다

- **GIVEN** 10 GiB 볼륨이 하루 동안 붙어 있었다
- **WHEN** 20 GiB로 늘려 하루를 더 쓰고 뗀다
- **THEN** 이 볼륨의 몫은 720 GiB·시간이고 VM이 꺼져 있던 때도 센다

#### Scenario: 나누어떨어지지 않는 합

- **WHEN** 20분씩 세 구간을 더한다
- **THEN** 합은 0.999가 아니라 1.000시간이다

#### Scenario: 반올림하지 않은 합

- **WHEN** 할당이 192 vCPU·시간인 VM을 묻는다
- **THEN** `vcpu_hours_allocated` 192와 함께 정수 합 `vcpu_ms_allocated`를 글 `"691200000"`으로 준다

#### Scenario: 끈 동안이 낀 기간

- **GIVEN** 내내 있던 2 vCPU VM이 있고, 나흘 가운데 첫날과 마지막 날만 계량이 켜져 있었다
- **WHEN** 그 나흘을 묻는다
- **THEN** 할당은 켜져 있던 이틀 치인 96 vCPU·시간이다

### Requirement: 재지 못한 몫을 덮음과 품질로 알린다

API는 합마다 사용을 세는 범위에서 돌던 시간 가운데 잰 시간의 비율(많아야 1)인 `coverage`와 품질 이름의 목록을 주고, 0.99보다 낮으면 `partial`을
달아야 한다(SHALL).

#### Scenario: 한 시간을 재지 못했다

- **WHEN** 10시간 돈 VM의 사용이 9시간만 재졌다
- **THEN** `coverage`는 0.9이고 품질에 `partial`이 있다
- **AND** 할당과 실행 시간은 10시간 그대로다

#### Scenario: 계량을 시작하기 전이 낀 기간

- **WHEN** 기간의 시작이 계량을 처음 켠 때보다 앞이다
- **THEN** 품질에 `before_start`가 있다

#### Scenario: 돌지 않은 VM

- **WHEN** 기간 내내 꺼져 있던 VM을 묻는다
- **THEN** `coverage`는 1이고 `partial`은 없다

#### Scenario: 켠 적이 없다

- **WHEN** 계량을 한 번도 켜지 않은 클러스터에서 VM 목록을 묻는다
- **THEN** 줄이 없고 `started_ms`가 빠진 답을 주며 합의 품질에 `before_start`가 있다

### Requirement: VM 목록은 지운 VM과 템플릿을 요청할 때만 넣는다

API의 `GET /usage/vms`는 기간에 있던 VM마다 한 줄을 주되, 지금 지워진 VM은 `include=deleted`를, 템플릿이던 구간은 `include=templates`를 줄 때만
넣어야 한다(SHALL).

#### Scenario: 지운 VM

- **GIVEN** 하루 돈 VM을 지웠다
- **WHEN** 그 기간을 그냥 묻고, 다시 `include=deleted`로 묻는다
- **THEN** 처음에는 줄이 없고 다음에는 `deleted: true`에 24시간인 줄이 있다

#### Scenario: 쪽과 합계

- **WHEN** VM 1200대를 `per_page=1000`으로 묻는다
- **THEN** 줄은 1000개이고 `total_rows`는 1200이며 `totals`는 모든 줄의 합이다

#### Scenario: 정렬과 틀린 값

- **WHEN** `sort=vcpu_hours_running`으로 묻고, 이어서 모르는 `sort`나 `per_page=1001`로 묻는다
- **THEN** 처음은 큰 값부터 늘어놓고 뒤의 둘은 400이다

#### Scenario: 이름과 폴더로 거른다

- **GIVEN** 기간 안의 마지막 이름이 `web-01`인 VM이 있다
- **WHEN** `q=WEB`으로, 이어서 `folder`에 폴더 id를 주어 묻는다
- **THEN** 처음 답에 `web-01`이 있고, 다음 답은 그 폴더나 지금 그 아래인 폴더에 있던 구간만 센다
- **AND** 없는 폴더의 id를 주면 404다

### Requirement: VM 하나는 구간과 막대로 답한다

API의 `GET /usage/vms/{key}`는 지운 VM을 포함해 id나 이름으로 찾은 VM의 할당 구간, 디스크, 단계별 막대, 합을 답해야 한다(SHALL).

#### Scenario: 누가 바꿨는지

- **GIVEN** 관리자가 웹에서 vCPU를 1에서 2로 바꿨다
- **WHEN** 그 VM을 묻는다
- **THEN** 둘째 구간의 `vcpus`는 2이고 `changed_by`의 `source`는 `web`, `actor`는 `admin`이다

#### Scenario: 지운 VM을 id로 찾는다

- **WHEN** 지운 VM의 id로 묻는다
- **THEN** `deleted: true`와 지우기 전의 구간을 준다

#### Scenario: 장부에 없는 VM

- **WHEN** 장부에 없는 id로 묻는다
- **THEN** 404로 답한다

### Requirement: 폴더별 합은 그때 폴더와 그 위에 더한다

API의 `GET /usage/folders`는 구간의 몫을 그때 VM이 있던 폴더와 지금 트리에서 그 위에 있는 폴더, 루트 `/`에 더해야 한다(SHALL).

#### Scenario: 하루씩 옮겨 다닌 VM

- **GIVEN** VM이 `/a`에 하루, `/b`에 하루, 지운 폴더 `/old`에 하루 있었다
- **WHEN** 관리자가 사흘을 묻는다
- **THEN** `/a`와 `/b`는 24시간씩, `/`는 72시간이다
- **AND** `/old`는 제 줄에 `deleted: true`로 나온다

#### Scenario: 한 폴더 아래만

- **WHEN** `folder`에 `/a`의 id를 준다
- **THEN** 그 폴더와 아래의 줄만 나온다

#### Scenario: 한 폴더만 볼 수 있는 사용자

- **GIVEN** 같은 VM이 `/a`에 하루, `/b`에 하루 있었다
- **WHEN** `/a`만 볼 수 있는 사용자가 묻는다
- **THEN** `/a`와 `/` 줄이 나오고 두 줄 모두 볼 수 있는 24시간만 더한다

### Requirement: 볼륨별 합은 붙은 동안과 뗀 동안을 가른다

API의 `GET /usage/volumes`는 볼륨마다 GiB·시간을 주고, `attached=false`면 어느 VM에도 붙지 않은 동안만, `true`면 붙은 동안만 세야
한다(SHALL).

#### Scenario: 떼어 둔 볼륨

- **GIVEN** 20 GiB 볼륨을 이틀 전에 뗐다
- **WHEN** `attached=false`로 묻는다
- **THEN** 그 볼륨의 몫은 960 GiB·시간이다

#### Scenario: 지운 볼륨

- **WHEN** `include=deleted` 없이 묻는다
- **THEN** 지운 볼륨은 나오지 않는다

### Requirement: 내보내기는 같은 장부에 같은 본문을 낸다

API의 `GET /usage/export`는 끝난 기간이고 장부와 질의와 볼 수 있는 구간이 같으면 바이트까지 같은 CSV나 JSON 본문을 내고, 만든 시각과 장부 위치는
응답 머리에만 두어야 한다(SHALL).

#### Scenario: 두 번 받는다

- **WHEN** 지난 기간의 `kind=vms`를 두 번 내려받는다
- **THEN** 두 본문이 같다
- **AND** 응답 머리에 `Orbivisor-Generated-At`과 `Orbivisor-Metering-Index`가 있다

#### Scenario: 감사

- **WHEN** 사용자가 표를 내려받는다
- **THEN** 본문을 보내기 전에 감사 로그에 동작 `GET /usage/export`의 줄이 남는다
- **AND** 그 설명은 `usage.export`로 시작하고 종류·형식·기간·시간대·폴더·줄 수를 담는다

#### Scenario: 쪽과 정렬을 준다

- **GIVEN** 기간에 VM 1200대가 있었다
- **WHEN** `kind=vms`에 `per_page=100`과 `sort=vcpu_hours_running`을 함께 준다
- **THEN** 1200줄이 모두 폴더 경로, 이름, id의 차례로 나온다

#### Scenario: VM 없이 `kind=vm`

- **WHEN** `kind=vm`에 `vm`을 주지 않는다
- **THEN** 400으로 거절한다

### Requirement: 내보내기의 열은 고정이고 전력과 GPU는 청할 때만 붙는다

API는 내보내기 표의 열 이름과 차례를 고정하고, `include=energy`면 `energy_kwh`·`co2_kg`를, `include=gpu`면 표에 나온 풀과 프로필마다
`gpu_hours_…` 열을 합 열의 끝에만 붙여야 한다(SHALL).

#### Scenario: 전력량을 청하지 않는다

- **GIVEN** 장부에 1.2 kWh와 0.509 kg이 쌓였다
- **WHEN** `include` 없이 내보내고, 다시 `include=energy`로 내보낸다
- **THEN** 처음 본문은 전력이 쌓이기 전과 같고, 다음 본문의 줄은 `1.200,0.509`로 끝난다

#### Scenario: 볼륨 내보내기

- **WHEN** `kind=volumes`를 `include=energy`로 내보낸다
- **THEN** 전력 열을 붙이지 않는다

#### Scenario: 수식처럼 시작하는 이름

- **WHEN** 이름이 `=`로 시작하는 VM을 CSV와 JSON으로 내보낸다
- **THEN** CSV에는 이름 앞에 `'`를 붙이고 JSON에는 붙이지 않는다

### Requirement: CLI는 표로 보이고 CSV는 서버 본문 그대로 낸다

CLI의 `usage`, `usage folders`, `usage volumes`, `usage vm`은 고른 기간을 연도가 든 시각과 시간대로 머리에 적은 표를 내고, `-o csv`면 서버의
내보내기 본문을 바꾸지 않고 내야 한다(SHALL).

#### Scenario: 지난달 표

- **WHEN** `usage --period prev-month --tz Asia/Seoul --deleted`를 부른다
- **THEN** 서버에 `period=prev_month`와 `include=deleted`로 묻는다
- **AND** 첫 줄에 기간과 시간대, 확정 여부가 있고(가려진 구간이 있으면 그 수도) 끝에 합계 줄이 있다

#### Scenario: 전력과 GPU 열

- **WHEN** `usage --include energy,gpu`를 부른다
- **THEN** 표에 `KWH`, `CO2_KG`, `GPU_H` 열이 더해지고 없는 값은 `-`다

#### Scenario: 줄이 많다

- **WHEN** VM이 1200대인 기간을 `usage`로 부른다
- **THEN** 서버에 1000줄씩 이어 물어 1200줄을 한 표로 낸다

#### Scenario: 루트 폴더를 준다

- **WHEN** `usage --folder /`를 부른다
- **THEN** 서버에 사용량을 묻지 않고 `--folder / is every VM; leave --folder out`으로 거절한다

### Requirement: 웹은 고른 기간의 사용량과 그 상태를 함께 보인다

웹의 `/usage` 화면은 VM별·폴더별·붙지 않은 볼륨 보기에 고른 기간의 절대 시각과 시간대, 지금 시간이 들었는지, 가려진 구간이 있으면 그 수를
함께 보여야 한다(SHALL).

#### Scenario: 기본 기간

- **WHEN** 사용자가 화면을 연다
- **THEN** 브라우저 시간대의 이번 달을 묻고 기간을 연도가 든 시각으로 보인다

#### Scenario: 내보내기

- **WHEN** 지난달, 찾기 `web`, 지운 VM 포함으로 거른 채 내보내기를 고른다
- **THEN** CSV와 JSON 링크가 화면과 같은 조건을 담는다

#### Scenario: 섞인 판

- **WHEN** 기능 `metering`을 모르는 노드가 있다
- **THEN** 메뉴에서 사용량을 감추고, 주소로 열면 모든 노드를 올리면 계량이 시작된다고 알린다

#### Scenario: 기준을 바꾼다

- **WHEN** 기준을 실행에서 할당으로 바꾼다
- **THEN** vCPU·시간과 메모리 열이 돌던 동안의 값에서 있던 동안의 값으로 바뀐다
- **AND** 모든 VM이 기간 내내 돌았으면 두 기준의 값이 같다고 알린다

#### Scenario: 덜 잰 VM

- **WHEN** 한 VM의 덮음이 95 %이고 다른 VM은 100 %다
- **THEN** 앞 VM의 줄에만 주의를 달고, 올려 보면 잰 비율과 품질 표시의 뜻이 나온다

#### Scenario: VM을 연다

- **WHEN** 지난주를 보다가 살아 있는 VM의 이름을, 이어서 지운 VM의 이름을 고른다
- **THEN** 살아 있는 VM은 모니터 탭의 사용량 보기를 1주 범위로 연다
- **AND** 지운 VM은 주소에 `vm=<id>`를 더하고 같은 사용량 보기를 서랍으로 연다

### Requirement: 웹의 VM 사용량 보기는 할당의 바뀜과 사용을 함께 그린다

웹의 VM 모니터 탭은 사용량 보기에서 그 VM의 할당을 계단으로, 사용을 고른 단위의 막대로 그리고, 할당이 바뀐 곳마다 누가 언제 무엇으로 바꿨는지
보여야 한다(SHALL).

#### Scenario: VM의 모니터 탭

- **GIVEN** VM이 사흘째에 1 vCPU에서 2 vCPU로 바뀌고 닷새째에 꺼졌다
- **WHEN** VM의 모니터 탭에서 사용량 보기로 바꾼다
- **THEN** 주소에 `view=usage`가 더해지고, vCPU는 1, 2, 꺼진 2의 세 계단이며 꺼진 구간은 빗금이다
- **AND** 바뀐 곳을 누르면 `vCPU 1 → 2`와 바꾼 때, 사람, 방법이 보인다

#### Scenario: 재시작을 기다리는 값

- **WHEN** 메모리 4 GiB가 다음 재시작을 기다린다
- **THEN** 메모리 줄에 다음 재시작 때 4 GiB가 된다고 표시한다

#### Scenario: 막대를 바꾼다

- **WHEN** 네트워크를 패킷에서 바이트로, 막대 단위를 시간으로 바꾼다
- **THEN** 막대를 바이트로 다시 그리고 서버에 `step=hour`로 다시 묻는다
- **AND** 1년을 볼 때는 막대가 너무 많아지는 시간 단위를 고를 수 없다

#### Scenario: 표와 CSV

- **WHEN** 표로 보기를 펴거나 CSV를 고른다
- **THEN** 할당 구간과 막대마다의 사용을 표로 보이고, CSV는 `kind=vm`으로 그 VM·기간·막대 단위를 그대로 담는다

#### Scenario: 지표 보기의 기간 합

- **WHEN** 계량이 시작된 클러스터에서 VM의 지표 보기를 연다
- **THEN** 네트워크 차트 머리에 고른 기간에 받고 보낸 패킷과 바이트의 합을 장부에서 읽어 보인다

#### Scenario: 계량을 모르는 서버

- **WHEN** 서버가 사용량 질의에 404 `metering_unavailable`로 답하거나 그 끝점이 없다
- **THEN** 모니터 탭에서 사용량 보기와 기간 합을 감춘다
- **AND** 장부에 아직 없는 VM이면 보기는 남기고 이 기간의 사용량이 없다고 알린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 사용량 질의는 모든 노드가 계량을 알 때만 답한다 | `crates/orbivisor-api/src/usage.rs::gate` | `crates/orbivisor-api/tests/usage.rs::usage_needs_every_node_to_meter` | 시험 |
| 질의는 빈 구간이 없는 장부로 답한다 | `crates/orbivisor-api/src/usage/source.rs::open` `crates/orbivisor-api/src/usage/source.rs::unavailable` | `crates/orbivisor-api/tests/two_nodes.rs::usage_reads_a_complete_ledger_and_gathers_open_hours` | 시험 |
| 기간은 요청한 시간대로 자른다 | `crates/orbivisor-api/src/usage.rs::range_of` `crates/orbivisor-api/src/usage.rs::parse_step` `crates/orbivisor-types/src/metering.rs::NamedPeriod` | `crates/orbivisor-api/src/usage/tests.rs::periods_resolve_in_the_time_zone` `crates/orbivisor-api/tests/usage.rs::calendar_periods_follow_the_time_zone` `crates/orbivisor-api/tests/usage.rs::vcpu_and_memory_changes_split_segments_and_sum` `crates/orbivisor-types/src/metering/tests.rs::named_periods_resolve_in_the_zone` | 시험 |
| 사용은 기간 안에 시작한 UTC 정시 칸만 센다 | `crates/orbivisor-api/src/usage/calc.rs::Window` `crates/orbivisor-api/src/usage/calc.rs::seg_of_hour` `crates/orbivisor-api/src/usage.rs::UsagePeriod` | `crates/orbivisor-api/src/usage/tests.rs::usage_window_takes_the_hours_that_start_inside` `crates/orbivisor-api/src/usage/tests.rs::an_hour_lands_in_the_segment_it_started_in` `crates/orbivisor-api/tests/usage.rs::calendar_periods_follow_the_time_zone` `crates/orbivisor-types/src/metering/tests.rs::half_hour_offsets_are_not_hour_aligned` | 시험 |
| 지금 시간은 노드의 열린 칸으로 채우고 확정을 알린다 | `crates/orbivisor-api/src/usage.rs::add_usage` `crates/orbivisor-api/src/usage/source.rs::open_usage` `crates/orbivisor-api/src/usage.rs::prepared` | `crates/orbivisor-api/tests/usage.rs::the_open_hour_comes_from_the_node_meters` `crates/orbivisor-api/tests/two_nodes.rs::usage_reads_a_complete_ledger_and_gathers_open_hours` | 시험 |
| 그때 폴더를 볼 수 있는 구간만 보인다 | `crates/orbivisor-api/src/usage.rs::Viewer` `crates/orbivisor-api/src/usage.rs::SegFilter` `crates/orbivisor-types/src/authz_eval.rs::reaches` | `crates/orbivisor-api/tests/usage.rs::folders_split_by_the_folder_at_the_time_and_users_see_their_part` | 시험 |
| 할당·실행·사용을 따로 셈하고 마지막에 한 번 반올림한다 | `crates/orbivisor-types/src/metering.rs::alloc_totals` `crates/orbivisor-types/src/metering.rs::round_div3` `crates/orbivisor-types/src/metering.rs::attach_join` `crates/orbivisor-api/src/usage/calc.rs::cut` | `crates/orbivisor-api/tests/usage.rs::vcpu_and_memory_changes_split_segments_and_sum` `crates/orbivisor-types/src/metering/tests.rs::disk_hours_join_attachment_and_size` `crates/orbivisor-types/src/metering/tests.rs::rounding_happens_once_at_the_end` `crates/orbivisor-api/tests/usage.rs::volume_grow_replace_and_detach_count_disk_hours` `crates/orbivisor-api/src/usage/tests.rs::segments_are_cut_by_the_metering_on_ranges` | 시험 |
| 재지 못한 몫을 덮음과 품질로 알린다 | `crates/orbivisor-api/src/usage/calc.rs::coverage_milli` `crates/orbivisor-api/src/usage/calc.rs::quality` `crates/orbivisor-types/src/metering.rs::Quality` | `crates/orbivisor-api/src/usage/tests.rs::lost_hours_show_as_coverage` `crates/orbivisor-types/src/metering/tests.rs::coverage_is_measured_over_running_time` | 시험 |
| VM 목록은 지운 VM과 템플릿을 요청할 때만 넣는다 | `crates/orbivisor-api/src/usage.rs::list_vms` `crates/orbivisor-api/src/usage.rs::parse_include` `crates/orbivisor-api/src/usage.rs::sort_rows` | `crates/orbivisor-api/tests/usage.rs::deleted_vms_stay_in_the_ledger` | 시험 |
| VM 하나는 구간과 막대로 답한다 | `crates/orbivisor-api/src/usage.rs::vm_detail` `crates/orbivisor-api/src/usage.rs::resolve_vm` | `crates/orbivisor-api/tests/usage.rs::vcpu_and_memory_changes_split_segments_and_sum` `crates/orbivisor-api/tests/usage.rs::deleted_vms_stay_in_the_ledger` | 시험 |
| 폴더별 합은 그때 폴더와 그 위에 더한다 | `crates/orbivisor-api/src/usage.rs::list_folders` | `crates/orbivisor-api/tests/usage.rs::folders_split_by_the_folder_at_the_time_and_users_see_their_part` | 시험 |
| 볼륨별 합은 붙은 동안과 뗀 동안을 가른다 | `crates/orbivisor-api/src/usage.rs::list_volumes` `crates/orbivisor-api/src/usage/calc.rs::split_by` | `crates/orbivisor-api/tests/usage.rs::volume_grow_replace_and_detach_count_disk_hours` `crates/orbivisor-api/src/usage/tests.rs::volume_pieces_split_by_attachment` | 시험 |
| 내보내기는 같은 장부에 같은 본문을 낸다 | `crates/orbivisor-api/src/usage.rs::usage_export` `crates/orbivisor-api/src/usage/export.rs::stream` `crates/orbivisor-api/src/audit.rs::record_stream` `crates/orbivisor-api/src/usage.rs::list_vms` | `crates/orbivisor-api/tests/usage.rs::export_is_deterministic_and_audited` | 시험 |
| 내보내기의 열은 고정이고 전력과 GPU는 청할 때만 붙는다 | `crates/orbivisor-api/src/usage/export.rs::table` `crates/orbivisor-api/src/usage/export.rs::gpu_columns` `crates/orbivisor-api/src/usage/export.rs::csv_text` | `crates/orbivisor-api/tests/usage.rs::energy_totals_and_export_columns_only_with_include` `crates/orbivisor-api/tests/usage.rs::gpu_hours_export_columns_only_with_include` `crates/orbivisor-api/src/usage/tests.rs::export_renders_fixed_columns_and_decimals` | 시험 |
| CLI는 표로 보이고 CSV는 서버 본문 그대로 낸다 | `crates/orbivisorctl/src/usage.rs::usage` `crates/orbivisorctl/src/usage.rs::period_line` `crates/orbivisorctl/src/usage.rs::export_csv` `crates/orbivisorctl/src/usage.rs::folder_id` | `crates/orbivisorctl/src/usage.rs::the_vm_table_shows_absolute_times_and_a_total` `crates/orbivisorctl/src/usage.rs::csv_is_the_server_export_verbatim` `crates/orbivisorctl/src/usage.rs::include_energy_adds_kwh_and_carbon_columns` `crates/orbivisorctl/src/usage.rs::include_gpu_adds_gpu_hours_column` `crates/orbivisorctl/src/usage.rs::one_vm_shows_segments_and_bars` | 시험 |
| 웹은 고른 기간의 사용량과 그 상태를 함께 보인다 | `web/src/usage/UsagePage.tsx::UsagePage` `web/src/usage/tables.tsx::VmsTable` `web/src/usage/columns.tsx::Coverage` `web/src/usage/VmUsageDrawer.tsx::VmUsageDrawer` `web/src/layout/menuGate.ts::useMenuGate` | `web/src/usage/UsagePage.test.tsx` `web/src/usage/VmUsageView.test.tsx` | 시험 |
| 웹의 VM 사용량 보기는 할당의 바뀜과 사용을 함께 그린다 | `web/src/usage/VmUsageView.tsx::VmUsageView` `web/src/usage/model.ts::stairs` `web/src/usage/model.ts::changes` `web/src/vms/VmMetrics.tsx::VmMetrics` `web/src/usage/NetworkTotals.tsx::NetworkTotals` | `web/src/usage/VmUsageView.test.tsx` `web/src/usage/model.test.ts` | 시험 |

## 확인 메모

- **계보**: 계획 87(질의, 내보내기, CLI, 웹), 93(전력량·탄소 열), 94(GPU 시간 열). 설계는
  `docs/superpowers/specs/2026-12-03-metering-design.md`와 `docs/superpowers/specs/2026-12-07-energy-design.md` §12다. 볼륨의 권한이 사건에 적힌
  풀의 폴더를 따르고, 풀의 폴더를 옮긴 것이 그 볼륨의 다음 사건에야 반영되는 것은 앞 설계의 §13이 정한 것이다. 2026-12-26에 `usage-metering`에서 나눴다.
- **문서와 코드의 차이**:
  - 폴더별 사용량의 "지운 폴더" 꼬리표 — 대장 `Q-805`.
  - `docs/guide/usage.md` "확정" — 확정된 기간의 숫자는 더 바뀌지 않는다 — `final`은 끝난 뒤 7일이 지났는지만 본다. 노드의 대기열에 7일 넘게 남았던
    칸이 그 뒤에 커밋되면 숫자가 바뀐다. 앵커 `crates/orbivisor-api/src/usage.rs::period`.
  - 안내서와 API 설명은 404 `metering_unavailable`만 적고, 온전한 장부가 없을 때의 503 `metering_unavailable`은 적지 않는다. 앵커
    `crates/orbivisor-api/src/usage/source.rs::unavailable`.
  - `docs/guide/usage.md` 기간 절 — `1mo`는 30일, `1y`는 365일이다 — 지역 달력으로 한 달 앞, 한 해 앞의 같은 날과 시각부터다. 앵커
    `crates/orbivisor-types/src/metering.rs::NamedPeriod`.
  - `docs/guide/usage.md` CSV 절 — `=`, `+`, `-`, `@`로 시작하는 글 앞에 `'`를 붙인다 — 탭과 캐리지 리턴으로 시작하는 글에도 붙인다. 앵커
    `crates/orbivisor-api/src/usage/export.rs::csv_text`.
  - `docs/guide/usage.md` CLI 예시 — 지운 VM은 id로 본다 — 장부에 그 이름이 하나뿐이면 이름으로도 찾는다. 앵커
    `crates/orbivisor-api/src/usage.rs::resolve_vm`.
  - `docs/guide/gpu.md` 계량 항목 — 사용량 목록 JSON에는 GPU 시간 칸이 없다 — VM·폴더 질의의 합에 `gpu`가 든다. 같은 항목의 앞 문장은 코드와 같게
    적었다. 앵커 `crates/orbivisor-api/src/usage.rs::UsageAmounts`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 질의 막기: "업그레이드 중이다"의 `GET /usage/vms/{key}`(시험은 나머지 넷만 부른다). 온전한 장부: "온전한 장부가 없다".
  - 기간: "지금부터 한 달 앞", "막대 단위를 주지 않는다"의 날·달·해, "사용자 지정 기간"의 `custom`, "짝이 맞지 않는 조건"의 `from` 없는
    요청과 모르는 질의 이름.
  - 정시 칸: "날 합으로 접힌 기간". 열린 칸: "답하지 않는 노드". 그때 폴더: "볼륨", "VM에 직접 준 권한".
  - 덮음: "켠 적이 없다"(웹 시험은 그 답을 받아 그리는 것만 본다), "계량을 시작하기 전이 낀 기간"에서 기간의 시작과 처음 켠 때를 견주는 것(시험은 깃발을 준 품질 이름만 본다).
  - VM 목록: "쪽과 합계"(시험은 1000대 한 쪽만 본다), "정렬과 틀린 값", "이름과 폴더로 거른다"의 `q`와 없는 폴더, 템플릿 거르기.
  - 폴더별: "한 폴더 아래만"의 아래 폴더(시험의 폴더에는 아래가 없다), "한 폴더만 볼 수 있는 사용자"의 시간(시험은 나온 줄만 본다). 볼륨별: "지운 볼륨".
  - 내보내기: "쪽과 정렬을 준다", "감사"에서 본문보다 먼저 남는 것과 설명의 기간·시간대·폴더·줄 수.
  - CLI: "줄이 많다", "루트 폴더를 준다".
- **다루지 않는 것**:
  - 장부에 쌓는 쪽 — `usage-metering`: 계량의 켜기·끄기와 설정 `metering`, 할당 사건, 카운터 읽기와 시간 칸, 늦은 몫과 시간이 끝나고 2분 뒤 닫기, 전력량·탄소·GPU
    시간 쌓기, 품질 표시 가운데 `partial`·`before_start` 말고 나머지, 빈 구간 메우기, 날 합으로 접기와 보존. 기능 `metering`·`usage-energy`도 거기 것이다
  - 구성원의 장부가 같은지 보는 `GET /usage/ledger`와 `usage ledger` — `usage-metering`. 이 끝점은 기능 `metering`을 보지 않고 루트의 `cluster.read`로 연다
  - 계량을 끈 동안 지운 VM·볼륨이 계속 세어지는 결함 의심(대장 `Q-1558`)과 접힌 날의 사용이 없는 구성원의 결함 의심(대장 `Q-1559`)은 질의의 답에 드러나지만 장부 쪽의
    것이라 `usage-metering`의 메모에 있다
  - 노드·클러스터의 전력량과 탄소 — `energy`, VM 지표와 그 기록 — `metrics`·`metrics-history`, GPU 지표 — `gpu-monitoring`, 감사 줄의 형식 — `audit-recording`
  - 폴더 할당량이 세는 사용량(`folder usage`) — `folder-quotas`, 종류 폴더를 공간으로 바꾸기 — `folder-spaces`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 중간): 볼 수 없는 VM의 존재가 드러날 수 있다. 조건 — 같은 이름으로 지운 VM이 장부에 둘 이상이고 그 이름으로 `GET /usage/vms/{key}`를 묻는다.
    결과 — 권한을 보기 전에 400으로 답해, 없는 이름의 404와 갈린다. 앵커 `crates/orbivisor-api/src/usage.rs::resolve_vm`.
  - 결함 의심(확신 중간): 볼 수 없는 위 폴더의 이름이 폴더별 사용량에 드러난다. 조건 — 권한이 아래 폴더에만 있는 사용자가 `GET /usage/folders`를 부른다. 결과 —
    그 폴더와 루트 사이의 폴더도 이름과 경로가 든 줄로 나온다(더한 몫은 볼 수 있는 것뿐이다). 폴더 목록은 볼 수 없는 폴더를 빼는 것과 다르다. 앵커
    `crates/orbivisor-api/src/usage.rs::list_folders`.
  - 결함 의심(확신 낮음): 날 합으로 접은 첫날이 통째로 빠져도 알리지 않을 수 있다. 지금 동작 — 날 합을 UTC 0시 칸으로 다룬다. 시작이 접힌 날의 중간이면
    그 날이 빠지는데, 그 창에 다른 날 합이 없으면 `hour_aligned`는 `true`로 남는다. 의심하는 까닭 — 안내서는 접힌 기간이 날 단위라고 적고 API 설명은 접은
    날 합이면 `hour_aligned`가 거짓이라고 적는데, 이때는 `coverage`로만 드러난다. 앵커 `crates/orbivisor-api/src/usage.rs::add_usage`.
