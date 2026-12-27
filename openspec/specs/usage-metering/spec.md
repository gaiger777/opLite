# usage-metering

> 기준 main `6f633c4b` (2026-12-24) · 도메인 observe · 계보 계획 87, 93, 94 · 안내서 `docs/guide/usage.md#무엇을-재나`

## Purpose

클러스터가 VM과 볼륨의 할당(vCPU·메모리·디스크)이 바뀐 때와 VM이 실제로 쓴 양(CPU·디스크·네트워크·전력·GPU 시간)을 장부에 쌓는다. 장부는
VM을 지워도 남는다. 재지 못한 몫은 채워 넣지 않는다. 루트의 `cluster.read`가 있는 사용자는 구성원의 장부가 서로 같은지 본다. 쌓은 장부를 기간으로
묻고 내보내는 것은 `usage-reports`가 다룬다.

## Requirements

### Requirement: 리더는 계량을 한 번만 저절로 켠다

리더는 모든 노드가 기능 `metering`을 알리고 클러스터 설정에 `metering`이 아직 없을 때만 기본값(켬)을 설정에 써야 한다(SHALL).

#### Scenario: 마지막 노드가 새 판으로 올라온다

- **GIVEN** 노드 하나가 기능 `metering`을 알리지 않아 설정에 `metering`이 없다
- **WHEN** 그 노드가 기능을 알린다
- **THEN** 리더가 다음 정리 주기에 계량을 켠다
- **AND** 이미 있던 VM은 장부에 `baseline` 사건 하나로 들어간다

#### Scenario: 사람이 껐다

- **WHEN** 관리자가 `metering.enabled`를 `false`로 바꾼 뒤 정리 주기가 다시 돈다
- **THEN** 계량은 꺼진 채로 남는다

### Requirement: 계량 설정은 보존 범위를 지킨다

API는 `PATCH /settings`의 `metering`에서 `hourly_retention_days`가 31~1100, `retention_years`가 1~10일 때만 준 칸을 지금 값에 합쳐
저장해야 한다(SHALL).

#### Scenario: 범위를 벗어난 값

- **WHEN** `hourly_retention_days`를 30이나 1101로, 또는 `retention_years`를 0이나 11로 보낸다
- **THEN** 400 `invalid_request`로 거절한다

#### Scenario: 한 칸만 바꾼다

- **GIVEN** 설정이 끔, 500일, 5년이다
- **WHEN** `{"metering": {"enabled": true}}`를 보낸다
- **THEN** 계량이 켜지고 500일과 5년은 그대로다

#### Scenario: 기능을 모르는 노드가 있다

- **WHEN** 노드 하나가 기능 `metering`을 알리지 않는데 `metering`을 바꾼다
- **THEN** 409 `cluster_upgrading`으로 거절한다

#### Scenario: 보존을 정하지 않았다

- **WHEN** 설정 `metering`에 보존 값이 없다
- **THEN** 시간 칸은 400일, 날 합은 5년을 지닌다

### Requirement: 켤 때 지금 모양을 적고 끈 동안은 비워 둔다

장부는 계량을 켜는 순간 그때 있는 모든 VM과 볼륨의 `baseline` 사건을 적고, 끄는 순간 켜진 구간을 닫아 다시 켤 때까지 VM과
볼륨의 바뀜을 적지 않아야 한다(SHALL).

#### Scenario: 처음 켠다

- **GIVEN** 10 GiB 볼륨이 붙은 VM이 있고 계량은 꺼져 있다
- **WHEN** 계량을 켠다
- **THEN** 볼륨의 사건은 `baseline` 하나이고 크기 10 GiB와 풀이 담긴다
- **AND** 켜기 전에 VM이 켜지고 꺼진 일은 장부에 없다

#### Scenario: 끈 뒤 VM이 멈춘다

- **WHEN** 계량을 끈 다음 VM이 꺼진다
- **THEN** 그 VM의 사건은 늘지 않는다
- **AND** 켜진 구간의 끝은 끈 시각이다

### Requirement: 청구 모양이 바뀔 때만 할당 사건을 적는다

장부는 VM이나 볼륨의 vCPU·메모리·디스크·크기·전원·노드·폴더처럼 청구에 쓰는 모양이 실제로 바뀐 쓰기에만 `created`, `changed`, `deleted`
사건을 하나씩 적어야 한다(SHALL).

#### Scenario: 디스크를 붙인다

- **GIVEN** 계량이 켜져 있고 꺼진 VM에 디스크 하나가 붙어 있다
- **WHEN** 볼륨 하나를 더 붙인다
- **THEN** VM 사건이 `changed` 하나 늘고 그 모양의 디스크는 둘이다

#### Scenario: 청구와 무관한 쓰기

- **WHEN** 같은 값을 다시 쓰거나 볼륨의 상태만 바뀌거나 쓰기가 거절된다
- **THEN** 사건을 적지 않는다

#### Scenario: 설정만 바뀌고 도는 값은 그대로다

- **GIVEN** 1 vCPU로 도는 VM이 있다
- **WHEN** 다음 재시작 때 적용될 2 vCPU로 스펙을 바꾼다
- **THEN** 사건의 `vcpus`는 도는 값인 1이고 `configured_vcpus`는 2다
- **AND** 실제로 2 vCPU가 되면 `vcpus` 2에 `configured_vcpus`가 없는 사건이 이어진다

#### Scenario: 도는 값과 스펙이 다르다

- **GIVEN** 3 vCPU·3072 MiB로 도는 VM의 스펙이 4 vCPU·2048 MiB다
- **WHEN** 이 VM의 사건을 적는다
- **THEN** `vcpus`는 3, 메모리는 3072 MiB이고 스펙의 4 vCPU와 2048 MiB는 다음 재시작을 기다리는 값으로 함께 적는다

#### Scenario: 꺼진 VM

- **WHEN** 스펙이 2 vCPU·2048 MiB인 VM이 꺼져 있다
- **THEN** 사건은 스펙 값인 2 vCPU와 2048 MiB를 담는다

### Requirement: 사건 시각은 리더가 찍고 뒤로 가지 않는다

장부는 사건에 리더의 시각을 적고, 같은 VM이나 볼륨의 앞 사건보다 이른 시각은 앞 사건의 시각으로 올려야 한다(SHALL).

#### Scenario: 새 리더의 시계가 느리다

- **WHEN** 리더가 바뀌어 다음 쓰기의 시각이 앞 사건보다 이르다
- **THEN** 새 사건의 시각은 앞 사건의 시각과 같다

#### Scenario: 시각이 없는 쓰기

- **WHEN** 노드 하나가 기능을 몰라 리더가 VM 상태 쓰기에 시각을 붙이지 못한다
- **THEN** 사건은 앞서 본 리더 시각을 쓰고 `approx_time`이 `true`다

### Requirement: 노드는 카운터의 늘어난 몫을 게스트 기준으로 센다

노드의 계량기는 지표와 같은 5초 읽기마다 QEMU의 CPU 시간, 디스크별 읽기·쓰기, NIC별 바이트·패킷이 앞 읽기보다 늘어난 몫을 게스트가 받고 보낸
방향으로 더해야 한다(SHALL).

#### Scenario: 방향

- **GIVEN** 계량을 켠 뒤 시작한 VM이 있다
- **WHEN** 호스트 tap의 보낸 패킷이 50, 받은 패킷이 9가 된다
- **THEN** VM의 받은 패킷은 50, 보낸 패킷은 9다

#### Scenario: 계량을 켜기 전부터 돌던 VM

- **WHEN** 계량기가 그 QEMU를 처음 읽는다
- **THEN** 그 값은 기준으로만 삼고 그때까지 쓴 양은 더하지 않는다

#### Scenario: 카운터가 되돌아갔다

- **WHEN** tap이 다시 만들어져 카운터가 0부터 다시 시작한다
- **THEN** 새 카운터의 값 전부를 더하고 품질에 `counter_reset`을 단다

#### Scenario: 읽을 수 없는 장치

- **WHEN** 사용자 모드 NIC가 있거나 디스크 통계를 읽지 못한다
- **THEN** 나머지 카운터는 계속 세고 품질에 `no_tap`이나 `no_blockstats`를 단다

### Requirement: 노드는 사용을 시간 칸으로 나눠 커밋될 때까지 보낸다

노드의 계량기는 사용을 UTC 정시로 나눈 칸에 시간 비율로 담고, 그 시간이 끝나고 2분 뒤 닫은 칸을 대기열 파일에 두었다가 Raft에 커밋된 뒤에만
지워야 한다(SHALL).

#### Scenario: 정시를 걸친 읽기

- **WHEN** 5초 간격 하나가 정시 앞 3초와 뒤 2초에 걸치고 그 사이 패킷 500개를 받았다
- **THEN** 앞 칸에 300, 뒤 칸에 200을 더한다

#### Scenario: 리더가 없다

- **WHEN** 닫은 칸을 보낼 때 리더가 없고 그사이 데몬도 다시 시작한다
- **THEN** 칸은 대기열에 남고 다음 주기에 다시 보낸다
- **AND** 커밋되면 대기열이 빈다

#### Scenario: VM이 많다

- **WHEN** 한 시간에 닫을 칸이 600개다
- **THEN** 256개, 256개, 88개로 나눠 보낸다

#### Scenario: 기능을 모르는 노드가 있다

- **WHEN** 기능 `metering`을 알리지 않는 노드가 있다
- **THEN** 칸을 커밋하지 않고 대기열에 둔다

### Requirement: 장부는 같은 칸 가운데 새 판 하나만 센다

장부는 VM·시간·노드·QEMU 인스턴스가 같은 칸 가운데 판(`rev`)이 가장 높은 것만 남기고, 넷 중 하나라도 다른 칸은 따로 남겨 질의에서 더해야
한다(SHALL).

#### Scenario: 닫은 시간에 몫이 더 온다

- **GIVEN** 받은 패킷 10개로 닫아 보낸 칸이 있다
- **WHEN** 그 시간의 몫 3개가 늦게 온다
- **THEN** 노드가 13개를 담은 칸 전체를 판을 올려 다시 보내고 품질에 `late`를 단다
- **AND** 장부의 합은 23이 아니라 13이다

#### Scenario: 너무 늦은 몫

- **WHEN** 노드가 마지막으로 닫은 시간보다 6시간 이상 앞선 시간의 몫이 그 노드에 온다
- **THEN** 노드가 그 몫을 버리고 그 시간의 덮음이 그만큼 낮아진다

#### Scenario: VM이 다른 노드로 옮겨 갔다

- **GIVEN** 같은 시간에 원본 노드가 20초, 대상 노드가 15초를 쟀다
- **WHEN** 그 시간의 사용을 본다
- **THEN** 두 노드의 칸이 따로 있고 합은 두 노드가 센 몫의 합이다

#### Scenario: 노드의 시계가 어긋났다

- **WHEN** 노드가 보낸 시각이 리더 시각과 60초보다 많이 다르다
- **THEN** 칸은 받아들이고 품질에 `clock_skew`를 단다

### Requirement: 데몬을 다시 켜도 이어서 센다

노드의 계량기는 1분마다 쓴 체크포인트로 열린 칸과 카운터 기준을 되살려, 데몬이 멈춘 사이 같은 QEMU가 쓴 양까지 세야 한다(SHALL).

#### Scenario: 같은 시간 안에 다시 켠다

- **WHEN** 데몬이 멈췄다가 같은 정시 구간 안에 다시 뜨고 VM은 그대로 돌고 있었다
- **THEN** 멈춘 동안 늘어난 몫 전부를 그 칸에 더하고 `estimated`는 달지 않는다

#### Scenario: 정시를 넘겨 다시 켠다

- **WHEN** 데몬이 멈춘 사이 정시가 지났고 앞 읽기와의 간격이 1분보다 길다
- **THEN** 늘어난 몫을 두 칸에 시간 비율로 나누고 두 칸에 `estimated`를 단다
- **AND** 간격이 1분 이하면 나누기만 하고 `estimated`는 달지 않는다

#### Scenario: 쓸 수 없는 체크포인트

- **WHEN** 체크포인트가 다른 노드의 것이거나 깨져 있다
- **THEN** 버리고 지금부터 센다

### Requirement: QEMU를 끄기 직전에 한 번 더 읽는다

노드는 VM을 멈추거나 마이그레이션 원본을 정리하며 QEMU를 끄기 직전에 계량기를 마지막으로 읽어 끝까지의 사용을 세야 한다(SHALL).

#### Scenario: 5초 읽기 사이에 끈다

- **WHEN** 앞 읽기에서 4초가 지난 때 VM을 끈다
- **THEN** 그 4초의 사용이 더해진다
- **AND** 그보다 앞 시각의 늦은 표본은 버려 두 번 세지 않는다

#### Scenario: 마이그레이션이 끝난다

- **WHEN** 실행 중인 VM이 다른 노드로 옮겨졌다
- **THEN** 원본 노드는 멈춘 QEMU를 정리하기 전에 계량기를 한 번 읽는다

### Requirement: VM의 전력량과 탄소를 장부에 쌓는다

노드의 계량기는 모든 노드가 기능 `usage-energy`를 알릴 때 표본의 VM 전력 몫에 간격을 곱한 전력량과, 그 표본 시각의 탄소 강도를 곱한 탄소를 시간
칸에 쌓아야 한다(SHALL).

#### Scenario: 강도가 중간에 바뀐다

- **GIVEN** 앞 30분의 강도는 400 g/kWh, 뒤 30분은 800 g/kWh다
- **WHEN** 앞 구간에서 1 Wh, 뒤 구간에서 1 Wh를 쓴다
- **THEN** 탄소는 0.4 g과 0.8 g을 더한 값이다

#### Scenario: 추정한 전력

- **WHEN** 노드 전력이 추정 원천에서 왔다
- **THEN** 칸의 품질에 `power_estimated`를 단다

#### Scenario: 강도를 모른다

- **WHEN** 클러스터 설정에 탄소 강도가 없다
- **THEN** 전력량만 쌓고 탄소는 0이다

#### Scenario: PUE를 정해 두었다

- **GIVEN** 탄소 설정의 강도가 400 g/kWh, `pue`가 1.5다
- **WHEN** VM이 1 Wh를 쓴다
- **THEN** 칸에는 `pue`를 곱하지 않은 전력량 1 Wh와 탄소 0.4 g을 더한다

#### Scenario: 기능을 모르는 노드가 있다

- **WHEN** 노드 하나가 `usage-energy`를 알리지 않는다
- **THEN** 보내는 칸에서 전력량과 탄소를 빼고 다른 사용은 그대로 보낸다

#### Scenario: 1 mWh보다 작은 나머지

- **GIVEN** VM의 전력 몫이 2 W로 그대로다
- **WHEN** 5초를 재고 데몬을 다시 켠 뒤 5초를 더 잰다
- **THEN** 전력량은 처음 2 mWh, 다음 5 mWh다(나머지를 버리지 않고 넘긴다)

#### Scenario: 새로 켠 QEMU

- **WHEN** 계량기가 새로 켠 QEMU를 처음 읽는다
- **THEN** 그 첫 구간에는 전력량을 더하지 않는다

### Requirement: GPU 할당 시간을 풀과 프로필마다 쌓는다

노드의 계량기는 도는 VM의 GPU 할당 하나마다 (풀, 프로필)별 초를 시간 칸에 쌓고, 모든 노드가 기능 `gpu`를 알릴 때만 장부로 보내야 한다(SHALL).

#### Scenario: 두 할당이 정시를 걸친다

- **GIVEN** VM이 통째 GPU 하나와 `1g.10gb` 하나를 받았다
- **WHEN** 정시 뒤로 5초를 더 돈다
- **THEN** 뒤 칸에는 두 줄이 각각 5초로 남는다

#### Scenario: 기능을 모르는 노드가 있다

- **WHEN** 노드 하나가 `gpu`를 알리지 않는다
- **THEN** 장부로 보내는 칸에서 GPU 줄을 빼고 다른 사용은 그대로 보낸다

### Requirement: 구성원은 빠진 구간을 다른 구성원에게서 메운다

Raft 구성원은 스냅샷이나 새 장부 파일로 건너뛴 로그 구간을 빈 구간으로 적고, 다른 구성원의 장부에서 받아 메우며, 모든 구성원이 답했는데도 없는
부분만 잃은 구간(`lost`)으로 옮겨야 한다(SHALL).

#### Scenario: 스냅샷으로 따라잡은 구성원

- **GIVEN** 계량을 켠 뒤 합류한 구성원이 스냅샷으로 따라잡았고, 이웃의 장부에 날 합으로 접은 날이 아직 없다
- **WHEN** 이웃의 장부로 빈 구간을 메운다
- **THEN** 두 장부의 요약이 같아지고 빈 구간이 없다

#### Scenario: 답하지 않은 구성원이 있다

- **WHEN** 구성원 하나가 일부만 주고 다른 하나는 답하지 않는다
- **THEN** 받지 못한 부분은 빈 구간으로 남아 다음 주기에 다시 묻는다

#### Scenario: 아무에게도 없다

- **WHEN** 모든 구성원이 답했지만 1~49 구간을 가진 구성원이 없다
- **THEN** 그 구간이 `lost`로 옮겨지고 다시 묻지 않는다

#### Scenario: 모르는 판의 장부 파일

- **WHEN** 데몬이 모르는 판의 `metering.redb`를 연다
- **THEN** 그 파일을 `metering.redb.v<판>-<시각>`으로 옮겨 두고 빈 장부로 시작한다
- **AND** 그때까지의 로그 전체를 빈 구간으로 적어 다른 구성원에게서 메운다

### Requirement: 오래된 기록은 날 합으로 접은 뒤 지운다

구성원은 하루에 한 번 `hourly_retention_days`가 지난 시간 칸을 합이 같은 날 합으로 접고, `retention_years`가 지난 날 합과 할당 사건을 지워야
한다(SHALL).

#### Scenario: 시간 칸을 접는다

- **GIVEN** 보존 400일보다 오래된 날에 두 시간의 칸이 있고 받은 패킷이 모두 30개다
- **WHEN** 정리가 돈다
- **THEN** 그 날의 시간 칸은 없어지고 날 합의 받은 패킷은 30개다

#### Scenario: 살아 있는 VM의 옛 사건

- **WHEN** VM의 사건이 모두 5년보다 오래되었다
- **THEN** 기한 앞의 마지막 사건 하나는 남겨 지금 모양의 근거로 쓴다

#### Scenario: 오래전에 지운 VM

- **WHEN** 지우기 사건까지 5년이 지났다
- **THEN** 그 VM의 사건을 모두 지운다

### Requirement: 장부 요약은 구성원의 장부가 같은지 보인다

API의 `GET /usage/ledger`는 루트 `cluster.read`가 있는 사용자에게 구성원마다의 장부 위치, 요약값, 빈 구간, 잃은 구간과 요약이 모두 같은지(`agree`)를
답해야 한다(SHALL).

#### Scenario: 모두 같다

- **WHEN** 모든 구성원이 빈 구간 없이 같은 요약을 준다
- **THEN** `agree`는 `true`이고 요약값은 16자리 16진수다

#### Scenario: 답하지 않는 구성원

- **WHEN** 구성원 하나가 10초 안에 답하지 않거나, 옛 판이라 요약을 모르거나, 오류로 답한다
- **THEN** 그 줄의 `error`에 까닭이 있고(시간이 지났으면 `no answer in time`) `agree`는 `false`다

#### Scenario: 장부 요약은 막지 않는다

- **WHEN** 세 노드 가운데 하나가 옛 판인 클러스터에서 관리자가 `GET /usage/ledger`를 부른다
- **THEN** 구성원의 요약을 답한다

#### Scenario: 아직 메우지 못한 구성원

- **WHEN** 모든 구성원이 답했지만 하나에 빈 구간이 있다
- **THEN** 그 줄의 `gaps`에 구간이 있고 `agree`는 `false`다

#### Scenario: 폴더 권한만 있다

- **WHEN** 폴더의 `viewer`가 부른다
- **THEN** 403으로 거절한다

#### Scenario: 장부가 다르다

- **WHEN** `usage ledger`의 답에서 구성원의 요약이 다르다
- **THEN** 구성원의 줄 뒤에 `ledgers differ (or a member did not answer)`를 적고 종료 코드는 0이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 리더는 계량을 한 번만 저절로 켠다 | `crates/orbivisor-api/src/metering.rs::ensure_enabled` | `crates/orbivisor-api/tests/janitor.rs::the_leader_turns_metering_on_once_every_node_can_meter` | 시험 |
| 계량 설정은 보존 범위를 지킨다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/metering.rs::MeteringSettings` | `crates/orbivisor-api/tests/settings.rs::metering_settings_are_checked_and_stored` `crates/orbivisor-types/src/metering/tests.rs::settings_ranges_and_defaults` | 시험 |
| 켤 때 지금 모양을 적고 끈 동안은 비워 둔다 | `crates/orbivisor-cluster/src/metering.rs::Batch` `crates/orbivisor-cluster/src/metering.rs::toggle` | `crates/orbivisor-cluster/src/metering/tests.rs::turning_metering_on_writes_a_baseline_of_what_exists` `crates/orbivisor-cluster/src/metering/tests.rs::nothing_is_recorded_while_metering_is_off` `crates/orbivisor-cluster/src/metering/tests.rs::baseline_covers_every_vm_and_volume_in_one_entry` | 시험 |
| 청구 모양이 바뀔 때만 할당 사건을 적는다 | `crates/orbivisor-types/src/metering.rs::shape_of` `crates/orbivisor-types/src/metering.rs::diff` `crates/orbivisor-cluster/src/metering.rs::emit` | `crates/orbivisor-cluster/src/metering/tests.rs::vm_writes_make_exactly_the_billing_events` `crates/orbivisor-cluster/src/metering/tests.rs::rejected_writes_and_volume_status_writes_make_no_event` `crates/orbivisor-api/tests/vm_disks.rs::an_attach_is_one_metering_event` `crates/orbivisor-types/src/metering/tests.rs::running_vm_bills_the_running_hardware_and_marks_pending_values` `crates/orbivisor-types/src/metering/tests.rs::stopped_vm_bills_its_spec` | 시험 |
| 사건 시각은 리더가 찍고 뒤로 가지 않는다 | `crates/orbivisor-cluster/src/metering.rs::emit` `crates/orbivisor-cluster/src/metering.rs::metered_status` | `crates/orbivisor-cluster/src/metering/tests.rs::event_times_never_go_back_per_subject` `crates/orbivisor-cluster/tests/metering.rs::members_keep_the_same_ledger_with_leader_stamped_status_writes` `crates/orbivisor-cluster/tests/metering.rs::status_writes_are_not_wrapped_until_every_node_has_the_feature` | 시험 |
| 노드는 카운터의 늘어난 몫을 게스트 기준으로 센다 | `crates/orbivisord/src/metering/collector.rs::observe` `crates/orbivisord/src/metering/collector.rs::diff_or_all` | `crates/orbivisord/src/metering/collector_tests.rs::a_fresh_qemu_counts_from_zero_and_flips_tap_direction` `crates/orbivisord/src/metering/collector_tests.rs::a_qemu_older_than_the_meter_only_sets_a_baseline` `crates/orbivisord/src/metering/collector_tests.rs::a_tap_counter_reset_counts_the_new_value_whole` `crates/orbivisord/src/metering/collector_tests.rs::nic_hotplug_and_user_mode_nics` `crates/orbivisord/src/metering/collector_tests.rs::disk_detach_and_attach_and_failed_blockstats` | 시험 |
| 노드는 사용을 시간 칸으로 나눠 커밋될 때까지 보낸다 | `crates/orbivisord/src/metering/collector.rs::spread` `crates/orbivisord/src/metering/collector.rs::seal` `crates/orbivisord/src/metering/collector.rs::flush` | `crates/orbivisord/src/metering/collector_tests.rs::an_interval_across_the_hour_is_split_by_time` `crates/orbivisord/src/metering/collector_tests.rs::the_outbox_is_resent_until_committed` `crates/orbivisord/src/metering/collector_tests.rs::a_big_hour_is_split_into_meter_batches` `crates/orbivisor-cluster/tests/metering.rs::meter_waits_until_every_node_has_the_feature` | 시험 |
| 장부는 같은 칸 가운데 새 판 하나만 센다 | `crates/orbivisor-cluster/src/metering.rs::merge_day` `crates/orbivisor-cluster/src/metering.rs::put_usage` `crates/orbivisor-types/src/metering.rs::UsageSlot` `crates/orbivisord/src/metering/collector.rs::slot_mut` | `crates/orbivisor-cluster/src/metering/tests.rs::meter_commands_land_once_and_late_revisions_win` `crates/orbivisor-cluster/src/metering/tests.rs::usage_slots_merge_by_key_and_rev` `crates/orbivisord/src/metering/collector_tests.rs::sealing_writes_the_outbox_and_late_usage_bumps_the_revision` `crates/orbivisord/src/metering/collector_tests.rs::a_migration_leaves_separate_source_and_target_slots` `crates/orbivisor-cluster/tests/metering.rs::meter_is_leader_stamped_and_lands_on_every_member` | 시험 |
| 데몬을 다시 켜도 이어서 센다 | `crates/orbivisord/src/metering/collector.rs::checkpoint` `crates/orbivisord/src/metering/collector.rs::read_checkpoint` `crates/orbivisord/src/metering/collector.rs::spread` | `crates/orbivisord/src/metering/collector_tests.rs::a_daemon_restart_recovers_from_the_checkpoint` `crates/orbivisord/src/metering/collector_tests.rs::a_foreign_or_broken_checkpoint_is_ignored` | 시험 |
| QEMU를 끄기 직전에 한 번 더 읽는다 | `crates/orbivisor-reconciler/src/worker.rs::final_read` `crates/orbivisor-api/src/tasks/migrate.rs` `crates/orbivisord/src/metering.rs::Meter` | `crates/orbivisord/src/metering/collector_tests.rs::the_last_read_covers_the_end_and_a_late_tick_is_ignored` `crates/orbivisor-api/tests/two_nodes.rs::running_vm_migrates_to_the_other_node` `crates/orbivisor-reconciler/tests/reconcile.rs::stopping_reads_the_meter_one_last_time_before_the_qemu_goes` | 시험 |
| VM의 전력량과 탄소를 장부에 쌓는다 | `crates/orbivisord/src/metering/collector.rs::add_energy` `crates/orbivisord/src/metering/collector.rs::strip_energy` `crates/orbivisord/src/metering.rs::energy_in` | `crates/orbivisord/src/metering/collector_tests.rs::power_is_integrated_over_the_interval_with_the_samples_intensity` `crates/orbivisord/src/metering/collector_tests.rs::a_new_instance_starts_without_power_and_estimates_are_marked` `crates/orbivisord/src/metering/collector_tests.rs::without_the_feature_slots_stay_as_before` `crates/orbivisord/src/metering.rs::energy_follows_the_feature_and_the_carbon_settings` `crates/orbivisord/src/metering/collector_tests.rs::the_remainder_survives_a_restart` | 시험 |
| GPU 할당 시간을 풀과 프로필마다 쌓는다 | `crates/orbivisord/src/metering/collector.rs::set_gpu` `crates/orbivisor-types/src/metering.rs::add_gpu` `crates/orbivisord/src/metering/collector.rs::flush` | `crates/orbivisord/src/metering/collector_tests.rs::gpu_seconds_follow_the_hour_split_and_need_the_feature` `crates/orbivisord/src/metering/collector_tests.rs::gpu_seconds_are_sent_with_the_feature` | 시험 (실기 미확인) |
| 구성원은 빠진 구간을 다른 구성원에게서 메운다 | `crates/orbivisor-api/src/metering.rs::fill` `crates/orbivisor-api/src/metering.rs::settle` `crates/orbivisor-cluster/src/metering.rs::settle_gap` `crates/orbivisor-cluster/src/metering.rs::Ledger` | `crates/orbivisor-cluster/tests/metering.rs::a_member_that_caught_up_by_snapshot_fills_its_gap_from_a_peer` `crates/orbivisor-api/src/metering.rs::a_member_that_did_not_answer_keeps_the_rest_a_gap` `crates/orbivisor-api/src/metering.rs::a_range_no_member_has_is_lost_once_every_member_answered` `crates/orbivisor-cluster/src/metering/tests.rs::settling_a_gap_keeps_what_is_still_missing_and_records_what_is_lost` `crates/orbivisor-cluster/src/metering/tests.rs::a_new_ledger_file_is_one_big_gap_and_an_unknown_version_is_moved_aside` | 시험 |
| 오래된 기록은 날 합으로 접은 뒤 지운다 | `crates/orbivisor-cluster/src/metering.rs::prune` `crates/orbivisor-api/src/metering.rs::upkeep` | `crates/orbivisor-cluster/src/metering/tests.rs::retention_folds_hours_and_keeps_the_last_event_before_the_cutoff` `crates/orbivisor-cluster/src/metering/tests.rs::retention_is_not_stuck_behind_many_kept_events` | 시험 |
| 장부 요약은 구성원의 장부가 같은지 보인다 | `crates/orbivisor-api/src/usage/ledger.rs::usage_ledger` `crates/orbivisor-api/src/usage/ledger.rs::ask_all` `crates/orbivisor-cluster/src/metering.rs::digest_at` `crates/orbivisor-api/src/usage/ledger.rs::read_peer` `crates/orbivisorctl/src/usage.rs::usage` | `crates/orbivisor-api/tests/usage.rs::the_ledger_digest_shows_each_member` `crates/orbivisorctl/src/usage.rs::ledger_lists_members_and_whether_they_agree` | 시험 |

## 확인 메모

- **계보**: 계획 87(장부, 사건, 시간 칸), 93(전력량·탄소와 기능 `usage-energy`), 94(GPU 시간). 설계는
  `docs/superpowers/specs/2026-12-03-metering-design.md`와 `docs/superpowers/specs/2026-12-07-energy-design.md` §12다. 설계 §13은 사건 열쇠와
  날 줄의 차례를 구현하며 바꾼 것으로 적었고 코드는 §13과 같다. `docs/guide/gpu.md`의 한계 절은 진짜 GPU로 확인하지 않았다고 적었다. 그 할당을
  세는 GPU 시간 요구사항에만 `(실기 미확인)`을 붙였다. 2026-12-26에 질의·내보내기·CLI·웹을 `usage-reports`로 나눴다.
- **문서와 코드의 차이**:
  - 리더가 계량을 처음 켜는 것의 감사 줄 — 대장 `D-710`.
  - `docs/guide/usage.md` 덮음 절과 한계 절, 설계 §5.4 — 노드가 죽으면 그 시간의 닫지 않은 칸을 잃는다 — 디스크를 지닌 채 돌아온 노드는 1분마다 쓴
    체크포인트의 칸을 되살려 마지막 1분쯤만 잃는다. 앵커 `crates/orbivisord/src/metering/collector.rs::read_checkpoint`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 장부의 칸: "너무 늦은 몫". 재시작: 다시 켠 뒤의 간격이 1분 이하일 때 `estimated`를 달지 않는 것(도는 동안의 간격은 `an_interval_across_the_hour_is_split_by_time`이 단언한다).
  - 보내기: "기능을 모르는 노드가 있다"에서 몫을 대기열에 두는 것(시험은 계량기가 없는 것만 본다).
  - VM의 전력량과 탄소: "PUE를 정해 두었다"(시험의 강도는 계량기에 바로 준 값이라 `pue`가 없다).
  - 장부 요약: "장부 요약은 막지 않는다", "답하지 않는 구성원"(CLI 시험은 그 글을 그리는 것만 본다), "아직 메우지 못한 구성원",
    "장부가 다르다"의 종료 코드.
- **다루지 않는 것**:
  - 장부를 기간으로 묻고 내보내고 보이는 것(`GET /usage/vms`·`/usage/vms/{key}`·`/usage/folders`·`/usage/volumes`·`/usage/export`, CLI `usage`와
    `usage vm`·`usage folders`·`usage volumes`, 웹 `/usage`와 VM 모니터 탭의 사용량 보기) — `usage-reports`. 기능 `metering`을 모르는 노드가 있을 때
    질의를 막는 것, 켜진 구간 밖의 할당을 셈에서 빼는 것("할당·실행·사용을 따로 셈하고 마지막에 한 번 반올림한다"), 덮음과 품질 `partial`·`before_start`, 열린 칸을 더하는 것과 `open`·`final`, 접힌 날을 날
    단위로 답하는 것도 거기서 다룬다
  - 노드 전력을 읽는 원천, VM 몫을 나누는 셈(바쁜 몫과 유휴 몫), 탄소 강도 설정, 노드·클러스터의 전력량과 탄소 — `energy`. 이 스펙은 나눠진 값을 VM
    장부에 쌓는 쪽만 다룬다
  - GPU 풀 — `gpu-pools`, VM의 GPU 할당 — `vm-gpus`, GPU 지표 — `gpu-monitoring`, VM 지표와 그 기록 — `metrics`·`metrics-history`
  - 설정 문서의 판 비교와 감사 설명의 일반 규칙 — `cluster-settings`, 매니페스트로 바꾸기 — `declarative-apply`, 감사 줄의 형식 — `audit-recording`
  - VM을 끄는 흐름 — `vm-power`, 마이그레이션 — `live-migration`, 디스크 붙이기 — `vm-disks`, 두 노드 넘겨받기 — `two-node-failover`
  - 클러스터 사이로 옮긴 VM의 장부를 닫는 것 — `fleet-move`(대장 `D-427`), 상태 백업에 장부가 드는지 — `state-backup`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(확신 높음, 대장 `Q-1558`): 계량을 끈 동안 지운 VM이나 볼륨이 다시 켠 뒤에도 있는 것으로 셈해진다. 지금 동작 — 끈 동안의 지우기는 사건이 되지 않고, 다시
    켤 때의 `baseline`은 지금 있는 것에만 적는다. 지운 VM의 마지막 사건이 끝나지 않아 다시 켠 구간까지 할당(돌던 VM이면 실행도)이 이어지고 `deleted`도
    `false`다. 의심하는 까닭 — 설계 §8.2와 안내서는 끈 동안을 빈 구간, 다시 켜기를 새 시작으로 적는다. 시험은 끈 동안의 바뀜만 보고 지우기는 보지 않는다.
    앵커 `crates/orbivisor-cluster/src/metering.rs::toggle`, `crates/orbivisor-api/src/usage/calc.rs::vm_segments`.
  - 결함 의심(확신 높음, 대장 `Q-1559`): 늦게 합류했거나 장부 파일을 새로 만든 구성원에게는 날 합으로 접힌 날의 사용이 없다. 지금 동작 — 빈 구간을 메우는 답은 사건과 시간
    칸만 담고, 접은 날은 시간 칸과 그 차례 줄이 지워져 답에서 빠지는데 빠졌다고 알리지도 않아 빈 구간이 닫힌다. 의심하는 까닭 — 온전한 장부로 여겨져 접힌
    날의 사용이 빠진 합을 답할 수 있고, 요약에는 날 합이 들어 `GET /usage/ledger`의 `agree`가 계속 `false`일 수 있다. 설계 §4.4는 처음부터 모두
    받는다고만 적는다. 앵커 `crates/orbivisor-cluster/src/metering.rs::MeteringPage`, `crates/orbivisor-cluster/src/metering.rs::prune`.
  - 의문: 계량을 끄면 노드가 아직 닫지 않은 칸(길어야 한 시간 남짓)도 버려 끄기 직전의 사용이 빠진다. 안내서는 끈 동안만 빈다고 적는다. 의도인지 적은 곳을 찾지
    못했다. 앵커 `crates/orbivisord/src/metering/collector.rs::set_enabled`.
  - 의문: 보존 정리가 구성원마다 자기 시계로 하루 한 번 돌아, 접는 때가 어긋난 동안 `GET /usage/ledger`가 장부가 다르다고 답할 수 있다. 설계 §4.3은 정리를
    노드마다의 일로 정했지만 요약이 잠시 달라지는 것은 적지 않았다. 앵커 `crates/orbivisor-api/src/metering.rs::upkeep`.
