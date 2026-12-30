# prometheus

> 기준 main `a4202cbb` (2026-12-30) · 도메인 observe · 계보 계획 60, 62, 93, 94, 96, 111, 123, 183, 189 · 안내서 `docs/guide/cluster.md#prometheus`

## Purpose

Prometheus 끝점은 노드마다 `GET /api/v1/metrics`로 그 노드와 그 노드의 VM·풀, 클러스터의 지금 값을 Prometheus 텍스트 형식으로 내보낸다. 이미
Prometheus·Grafana를 쓰는 운영자가 모든 노드를 따로 긁어 오래 두거나 자기 경보에 쓴다. 기본은 꺼져 있고 클러스터 설정 하나로 켠다.

## Requirements

### Requirement: 루트에서 모든 VM을 읽는 주체만 긁는다

API는 `GET /metrics`에 인증이 없으면 401 `unauthorized`로, 루트의 `cluster.read`가 없거나 루트에 놓인 VM을 읽는 권한(`system.read`)이 없으면
403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: 인증이 없다

- **WHEN** 토큰도 세션도 없이 `GET /api/v1/metrics`를 부른다
- **THEN** 끝점이 꺼져 있어도 401 `unauthorized`다

#### Scenario: viewer의 토큰

- **GIVEN** 끝점이 켜져 있다
- **WHEN** 전역 역할이 `viewer`인 사용자의 범위 없는 API 토큰을 `Authorization: Bearer`로 보낸다
- **THEN** 200이다

#### Scenario: 폴더 권한만 있다

- **GIVEN** 전역 역할이 `none`인 alice가 폴더 하나에서만 권한을 받았다
- **WHEN** `GET /metrics`를 부른다
- **THEN** 403이다

#### Scenario: 아래로 내려가지 않는 루트 grant

- **GIVEN** alice가 루트에서 `cluster.read` 하나를 `propagate` 거짓으로 받았다
- **WHEN** `GET /metrics`와 `GET /metrics/cluster`를 부른다
- **THEN** `GET /metrics`는 403이고 `GET /metrics/cluster`는 200이다
- **AND** 같은 역할을 `propagate` 참으로 받으면 `GET /metrics`도 이 확인을 지난다

#### Scenario: 폴더로 좁힌 토큰

- **GIVEN** 관리자가 `scope.targets`에 폴더 하나만 넣어 만든 토큰이 있다
- **WHEN** 그 토큰으로 긁는다
- **THEN** 403이다

### Requirement: 끝점은 설정으로 켠 때만 답한다

API는 인증과 권한 확인을 지난 `GET /metrics`를 클러스터 설정 `prometheus.enabled`가 참이 아니면 404 `not_found`로 거절해야 한다(SHALL).

#### Scenario: 새 클러스터

- **GIVEN** 설정에 `prometheus`가 없다
- **WHEN** `viewer` 토큰으로 `GET /metrics`를 부른다
- **THEN** 404 `not_found`이고 메시지는 설정 `prometheus.enabled`를 켜라고 한다

#### Scenario: 거절의 차례

- **GIVEN** 끝점이 꺼져 있다
- **WHEN** 인증 없이, 권한이 모자란 사용자로, `viewer` 토큰으로 차례로 부른다
- **THEN** 차례로 401, 403, 404다

#### Scenario: 방금 긁은 뒤에 끈다

- **GIVEN** 1초 전에 200으로 긁어 노드가 그 답을 가지고 있다
- **WHEN** `prometheus.enabled`를 거짓으로 바꾸고 다시 긁는다
- **THEN** 가지고 있던 답을 쓰지 않고 404다

### Requirement: 설정 `prometheus`는 켠 때만 저장한다

API는 `PATCH /settings`의 `prometheus.enabled`가 참이면 설정에 `{"enabled": true}`를 저장하고, 거짓이면 설정에서 `prometheus`를 지워야 한다(SHALL).

#### Scenario: 켠다

- **WHEN** 관리자가 `{"prometheus": {"enabled": true}}`를 보낸다
- **THEN** 200이고 답의 `spec.prometheus`는 `{"enabled": true}`다
- **AND** 감사 설명은 `settings prometheus on`이다

#### Scenario: 끈다

- **WHEN** 관리자가 `{"prometheus": {"enabled": false}}`를 보낸다
- **THEN** 200이고 답의 `spec`에 `prometheus`가 없다
- **AND** 감사 설명은 `settings prometheus off`다

#### Scenario: 모르는 칸

- **WHEN** `{"prometheus": {"on": true}}`를 보낸다
- **THEN** 400이다

### Requirement: 답은 Prometheus 텍스트 형식 0.0.4다

API는 `GET /metrics`의 답을 `Content-Type: text/plain; version=0.0.4; charset=utf-8`로 내고, 지표 이름마다 `# HELP`와 `# TYPE` 한 줄씩 뒤에
그 이름의 줄을 모아 써야 한다(SHALL).

#### Scenario: 엄격한 파서로 읽는다

- **WHEN** 이름·레이블 규칙, 같은 이름의 흩어진 줄, 같은 레이블의 중복을 거절하는 파서로 본문을 읽는다
- **THEN** 오류 없이 풀린다

#### Scenario: 지표의 종류

- **WHEN** GPU도 스마트 PDU도 포트 미러링 표본도 FC 누계도 없는 클러스터의 본문을 읽는다
- **THEN** 모든 지표의 `# TYPE`은 `gauge`다(초당 값도 이미 나눈 비율이다)

#### Scenario: 레이블 값의 특수 문자

- **GIVEN** 레이블 값이 `web "1"\x`다
- **WHEN** 줄을 쓴다
- **THEN** `"`는 `\"`, `\`는 `\\`, 줄바꿈은 `\n`으로 바꿔 `web \"1\"\\x`로 쓴다

### Requirement: 모르는 값의 줄은 쓰지 않는다

API는 값이 없거나 유한한 수가 아닌 줄을 빼고, 줄이 하나도 없는 지표는 `# HELP`와 `# TYPE`도 쓰지 않아야 한다(SHALL).

#### Scenario: 읽지 못한 디스크 값

- **GIVEN** 노드의 마지막 점에 디스크 읽기 값이 없고 네트워크 보내기 값은 NaN이다
- **WHEN** 본문을 만든다
- **THEN** `orbivisor_node_disk_read_bytes_per_second`와 `orbivisor_node_network_transmit_bytes_per_second`는 HELP·TYPE까지 나오지 않는다
- **AND** 값이 0인 `orbivisor_node_network_receive_bytes_per_second`는 0으로 나온다

### Requirement: 만든 답은 5초 동안 함께 쓴다

API는 노드마다 답을 처음 만들기 시작한 때부터 5초 동안 그 답을 모든 요청에 다시 쓰고, 그동안 함께 온 요청은 한 번 만드는 것을 같이 기다리게 해야 한다(SHALL).

#### Scenario: 셋이 함께 긁는다

- **WHEN** 5초 안에 긁는 요청 셋이 겹친다
- **THEN** 본문은 한 번만 만들고 셋이 같은 답을 받는다

#### Scenario: 5초가 지났다

- **WHEN** 앞 답을 만들기 시작한 때부터 5초가 지나 다시 긁는다
- **THEN** 새로 만든다

#### Scenario: 만들다 실패했다

- **WHEN** 답을 만들다 오류가 난다
- **THEN** 그 요청은 오류로 끝나고, 다음 요청은 5초를 기다리지 않고 다시 만든다
- **AND** 처음 실패하고 4초 뒤에 다시 만들어 성공한 답은 1초 동안만 다시 쓴다(5초는 실패한 요청이 만들기 시작한 때부터 센다)

### Requirement: 노드는 자기 노드의 VM과 풀만 내보낸다

API는 요청을 받은 노드의 마지막 점, `status.node`가 그 노드인 VM, 그 노드에서 준비된 풀만 노드·VM·풀 지표로 내야 한다(SHALL).

#### Scenario: 두 노드

- **GIVEN** VM `web`은 `node1`에, `db`는 `node2`에 있다
- **WHEN** `node1`을 긁는다
- **THEN** `orbivisor_vm_info`에 `web`만 있고 `orbivisor_node_cpu_usage_ratio`의 `node`는 `node1`뿐이다
- **AND** `db`를 보려면 `node2`를 따로 긁어야 한다

#### Scenario: 라이브 마이그레이션

- **GIVEN** VM `web`을 `node1`에서 `node2`로 라이브 마이그레이션하고 있어 `status.node`가 아직 `node1`이다
- **WHEN** 두 노드를 긁는다
- **THEN** `web`의 `orbivisor_vm_info`와 VM 지표는 `node1`만 낸다
- **AND** 확정되어 `status.node`가 `node2`로 바뀐 뒤에 새로 만든 답에서는 `node2`만 내고, `node1`은 15초 안의 점이 남아 있어도 내지 않는다

### Requirement: VM 이름은 `orbivisor_vm_info`에만 붙인다

API는 이 끝점의 지표 가운데 전력·대기·PDU·GPU·게스트·포트 미러링·FC 지표를 뺀 것의 레이블로 `node`(노드 이름)·`vm_id`·`vm`(VM 이름)·`pool`(풀 이름)·`state`·`phase`·`severity`만
쓰고, `vm`은 뺀 것까지 모든 지표 가운데 `orbivisor_vm_info`에만 붙여야 한다(SHALL).

#### Scenario: VM의 사용률

- **WHEN** VM의 `orbivisor_vm_cpu_usage_ratio` 줄을 읽는다
- **THEN** 레이블은 `vm_id` 하나이고, 이름과 노드는 같은 `vm_id`의 `orbivisor_vm_info`에서 얻는다

#### Scenario: 폴더와 사용자

- **WHEN** 이 지표들의 레이블을 모두 모은다
- **THEN** 폴더, 사용자, Task, 디스크 장치는 레이블에 없다

### Requirement: 답을 만들 때 15초 이상 묵은 점은 넣지 않는다

API는 답을 만들 때 노드나 VM의 마지막 점이 잰 지 15초 이상 지났으면 그 점의 값을 답에 넣지 않아야 한다(SHALL).

#### Scenario: 측정이 멈춘 노드

- **GIVEN** 노드의 마지막 점이 20초 전의 것이다
- **WHEN** 그 노드를 긁는다
- **THEN** `orbivisor_node_cpu_*`·`orbivisor_node_memory_*` 같은 점의 줄은 없고 `orbivisor_cluster_nodes`와 `orbivisor_node_is_raft_leader`는 있다

#### Scenario: 꺼진 VM

- **GIVEN** VM을 끈 지 20초가 지났고 그 뒤로 새 점이 없다
- **WHEN** 그 노드를 긁는다
- **THEN** 그 VM의 `orbivisor_vm_info`만 남고 `orbivisor_vm_cpu_usage_ratio` 같은 줄은 없다
- **AND** 마지막 점이 14초 묵었을 때 만든 답은 5초 동안 다시 쓰므로, 그 점이 18초 묵었을 때 긁어도 그 줄이 아직 있을 수 있다

### Requirement: 노드의 마지막 점을 노드 지표로 낸다

API는 노드의 마지막 점을 레이블 `node`를 붙여 `orbivisor_node_cpu_usage_ratio`, `orbivisor_node_cpu_steal_ratio`, `orbivisor_node_cpu_iowait_ratio`,
`orbivisor_node_memory_used_bytes`, `orbivisor_node_memory_total_bytes`, `orbivisor_node_disk_read_bytes_per_second`,
`orbivisor_node_disk_write_bytes_per_second`, `orbivisor_node_disk_latency_seconds`, `orbivisor_node_network_receive_bytes_per_second`,
`orbivisor_node_network_transmit_bytes_per_second`, `orbivisor_node_fs_used_bytes`, `orbivisor_node_fs_total_bytes`로 내고, 백분율은 0~1의 비율로,
MiB는 바이트로, 밀리초는 초로 바꿔야 한다(SHALL).

#### Scenario: CPU와 메모리

- **GIVEN** 마지막 점의 CPU는 25 %, 메모리는 4096 MiB 가운데 1024 MiB다
- **WHEN** 그 노드를 긁는다
- **THEN** `orbivisor_node_cpu_usage_ratio`는 0.25, `orbivisor_node_memory_used_bytes`는 1073741824, `orbivisor_node_memory_total_bytes`는 4294967296이다

#### Scenario: 기다린 시간

- **GIVEN** 마지막 점의 `cpu_steal`은 5 %, `cpu_iowait`는 10 %, `disk_latency_ms`는 2다
- **WHEN** 그 노드를 긁는다
- **THEN** `orbivisor_node_cpu_steal_ratio`는 0.05, `orbivisor_node_cpu_iowait_ratio`는 0.1, `orbivisor_node_disk_latency_seconds`는 0.002다

### Requirement: VM의 마지막 점을 VM 지표로 낸다

API는 VM의 마지막 점을 레이블 `vm_id`를 붙여 `orbivisor_vm_cpu_usage_ratio`, `orbivisor_vm_cpu_wait_ratio`, `orbivisor_vm_memory_rss_bytes`,
`orbivisor_vm_disk_read_bytes_per_second`, `orbivisor_vm_disk_write_bytes_per_second`, `orbivisor_vm_disk_read_ops_per_second`,
`orbivisor_vm_disk_write_ops_per_second`, `orbivisor_vm_disk_latency_seconds`, `orbivisor_vm_network_receive_bytes_per_second`,
`orbivisor_vm_network_transmit_bytes_per_second`로 내고, 단위를 노드 지표와 같이 바꿔야 한다(SHALL).

#### Scenario: vCPU보다 많이 쓴 VM

- **GIVEN** 마지막 점의 CPU가 150 %이고 QEMU 프로세스의 상주 메모리가 300 MiB다
- **WHEN** 그 VM의 노드를 긁는다
- **THEN** `orbivisor_vm_cpu_usage_ratio`는 1로 자르지 않고 1.5, `orbivisor_vm_memory_rss_bytes`는 314572800이다

#### Scenario: 호스트 CPU를 기다린 VM

- **GIVEN** 마지막 점의 `cpu_wait`가 20 %, `disk_latency_ms`가 3이다
- **WHEN** 그 VM의 노드를 긁는다
- **THEN** `orbivisor_vm_cpu_wait_ratio`는 0.2, `orbivisor_vm_disk_latency_seconds`는 0.003이다

### Requirement: 노드에 놓인 VM마다 `orbivisor_vm_info`를 낸다

API는 `status.node`가 이 노드인 VM마다 단계와 상관없이 레이블 `vm_id`·`vm`·`node`를 붙인 `orbivisor_vm_info`를 1로 내야 한다(SHALL).

#### Scenario: 켜진 VM

- **GIVEN** VM `web`이 `node1`에서 돈다
- **WHEN** `node1`을 긁는다
- **THEN** `vm`이 `web`, `node`가 `node1`인 `orbivisor_vm_info` 줄 하나가 1이다

#### Scenario: 점이 없는 VM

- **GIVEN** `node1`에서 돌다가 꺼진 VM `idle`은 `status.node`가 그대로 `node1`이고 마지막 점이 없다
- **WHEN** `node1`을 긁는다
- **THEN** `idle`의 `orbivisor_vm_info` 줄이 1로 있고 다른 VM 지표의 줄은 없다

### Requirement: 준비된 풀의 쓴 양과 크기를 낸다

API는 이 노드에서 준비된 풀마다 레이블 `pool`을 붙여 `orbivisor_pool_total_bytes`를 노드 기록의 전체 용량으로, `orbivisor_pool_used_bytes`를
전체에서 남은 용량을 뺀 값으로 내야 한다(SHALL).

#### Scenario: 준비된 풀

- **GIVEN** 풀 `local`의 전체는 30바이트, 남은 용량은 20바이트다
- **WHEN** 그 노드를 긁는다
- **THEN** `orbivisor_pool_used_bytes{pool="local"}`은 10, `orbivisor_pool_total_bytes{pool="local"}`은 30이다

#### Scenario: 준비되지 않은 풀

- **GIVEN** 이 노드에서 풀 `nas`의 `ready`가 거짓이다
- **WHEN** 그 노드를 긁는다
- **THEN** `pool`이 `nas`인 줄이 없다

#### Scenario: 여러 노드의 공유 풀

- **GIVEN** 풀 `nas`가 두 노드에서 준비됐다
- **WHEN** 두 노드를 긁는다
- **THEN** 두 답에 모두 `pool="nas"` 줄이 있으므로 더하지 않고 하나로 묶어 읽어야 한다

### Requirement: 클러스터의 노드를 세 상태로 나눠 센다

API는 클러스터의 모든 노드를 `orbivisor_cluster_nodes`의 `state` `online`·`offline`·`maintenance` 가운데 하나로만 세고, 유지보수 중인 노드는
켜졌든 꺼졌든 `maintenance`로 세야 한다(SHALL).

#### Scenario: 유지보수 중에 꺼진 노드

- **GIVEN** 노드 넷 가운데 둘은 켜졌고, 하나는 꺼졌고, 하나는 유지보수 중인 채 꺼졌다
- **WHEN** 아무 노드나 긁는다
- **THEN** `online` 2, `offline` 1, `maintenance` 1이다

### Requirement: 클러스터의 VM을 단계마다 센다

API는 클러스터의 VM 수를 `orbivisor_cluster_vms`의 `phase` `stopped`·`starting`·`running`·`stopping`·`failed`·`migrating`마다, 0인 단계도 빠짐없이
내야 한다(SHALL).

#### Scenario: 두 단계에만 VM이 있다

- **GIVEN** 꺼진 VM 셋과 도는 VM 하나가 있다
- **WHEN** 아무 노드나 긁는다
- **THEN** `stopped` 3, `running` 1이고 나머지 네 단계는 0이다

#### Scenario: 다른 클러스터에서 옮겨 오는 VM

- **GIVEN** 단계가 `incoming`인 VM이 하나 있다
- **WHEN** 아무 노드나 긁는다
- **THEN** 그 VM은 어느 단계에도 세지 않고 `incoming` 줄도 없다

### Requirement: 리더를 아는지와 자기가 리더인지를 낸다

API는 노드가 리더를 모르거나, 자기가 리더인데 과반수의 답이 5초 넘게 없거나, 관찰 노드인데 붙은 노드의 진행이 5초 넘게 오지 않으면
`orbivisor_cluster_leader_present`를 0으로, 리더와 이어진 동안은(자기가 리더면 과반수의 답이 5초 안에 있는 동안은) 1로 내고, `orbivisor_node_is_raft_leader`를
자기가 아는 리더가 자기면 1로, 아니면 0으로 내야 한다(SHALL).

#### Scenario: 혼자인 노드

- **WHEN** 노드가 하나인 클러스터에서 그 노드를 긁는다
- **THEN** 둘 다 1이다

#### Scenario: 과반수를 잃은 리더

- **GIVEN** 리더가 다른 투표 멤버와 끊겨 과반수의 마지막 답에서 5초가 넘게 지났고 아직 자기를 리더로 안다
- **WHEN** 그 노드를 긁는다
- **THEN** `orbivisor_cluster_leader_present`는 0이고 `orbivisor_node_is_raft_leader`는 1이다

#### Scenario: 리더를 모르는 노드

- **GIVEN** 노드가 아는 리더가 없다
- **WHEN** 켜진 끝점을 `viewer` 토큰으로 긁는다
- **THEN** 오류가 아니라 200이고 `orbivisor_cluster_leader_present`와 `orbivisor_node_is_raft_leader`가 모두 0이다
- **AND** `orbivisor_cluster_nodes`와 `orbivisor_cluster_vms`는 그 노드가 가진 사본으로 센 값이다

### Requirement: 울리는 경보 수는 그것을 가진 노드가 낸다

API는 이 노드가 가진 울리는(`firing`) 노드 경보에, 이 노드가 리더면 리더 경보를 더한 수를 `orbivisor_alerts_firing`의 `severity`
`info`·`warning`·`critical`마다 0도 빠짐없이 내야 한다(SHALL).

#### Scenario: 울리는 경보가 없다

- **WHEN** 경보가 없는 노드를 긁는다
- **THEN** 세 `severity`가 모두 0으로 나온다

#### Scenario: 리더의 경보

- **GIVEN** 심각도 `critical`인 리더 경보 하나가 울리고 다른 하나는 아직 `pending`이다
- **WHEN** 리더와 다른 노드를 긁는다
- **THEN** 리더는 `critical` 1이고, 노드 경보가 없는 다른 노드는 0이다
- **AND** 그래서 자기를 리더로 아는 노드가 하나뿐인 동안에는 모든 노드의 값을 더하면 클러스터의 울리는 경보 수가 된다

#### Scenario: 무음 중인 경보

- **GIVEN** 심각도 `warning`인 노드 경보 하나가 `firing`이고 켜진 무음이 그 알림을 막고 있다
- **WHEN** 그 노드를 긁는다
- **THEN** `warning`은 1이다(무음은 알림만 막고 이 수에서 빼지 않는다)

#### Scenario: 울리는 동안 규칙이 바뀐다

- **GIVEN** 심각도 `warning`인 규칙의 경보가 `firing`이다
- **WHEN** 규칙의 심각도를 `critical`로 바꾼 뒤 경보가 `firing`인 채로 새로 만든 답을 읽는다
- **THEN** 그 경보는 `critical`에 센다
- **AND** 규칙이 지워졌으면 그 경보는 어느 심각도에도 세지 않는다

### Requirement: 노드마다 겹치면 안 되는 값은 리더만 낸다

API는 `orbivisor_cluster_power_watts`·`orbivisor_node_standby`·`orbivisor_pdu_*`·`orbivisor_gpu_pool_*`를 이 노드가 Raft 리더일 때만 내야 한다(SHALL).

#### Scenario: 리더가 아닌 노드

- **GIVEN** 전원 관리 설정을 둔 노드와 GPU 풀이 있다
- **WHEN** 리더가 아닌 노드를 긁는다
- **THEN** 리더로 넘기지 않고 200으로 답하며 위 지표의 줄이 없다
- **AND** `orbivisor_cluster_nodes`·`orbivisor_cluster_vms`는 리더와 같이 낸다

### Requirement: CLI로 끝점을 켜고 끄고 긁을 주소를 본다

CLI `prometheus enable`·`prometheus disable`은 `PATCH /settings`로 `{"prometheus": {"enabled": <참·거짓>}}`를 보내고 `prometheus show`는 `GET /settings`만 읽어,
셋 다 끝점이 켜졌는지를 보이고 켜졌으면 접속한 서버의 긁을 주소도 보여야 한다(SHALL).

#### Scenario: 켠다

- **WHEN** `orbivisorctl prometheus enable`을 부른다
- **THEN** 첫 줄은 `prometheus: enabled`, 둘째 줄은 `scrape: <서버>/api/v1/metrics (bearer token of a viewer or higher)`다

#### Scenario: 별칭으로 끈다

- **WHEN** `orbivisorctl prometheus off`를 부른다
- **THEN** `prometheus disable`과 같이 끄고 `prometheus: disabled` 한 줄만 보인다(`on`은 `enable`의 별칭이다)

#### Scenario: JSON 출력

- **WHEN** `orbivisorctl prometheus show --output json`을 부른다
- **THEN** `prometheus` 칸만이 아니라 설정 리소스 전체를 그대로 낸다

### Requirement: 웹은 모니터링 카드에서 끝점을 켜고 끈다

웹의 `/settings` 모니터링 카드는 끝점이 켜졌는지를 스위치로 보이고, 설정을 쓸 권한이 있을 때만 스위치를 열어 저장할 때
`{"prometheus": {"enabled": <참·거짓>}}`를 읽은 revision의 `If-Match`와 함께 보내야 한다(SHALL).

#### Scenario: 켜고 끈다

- **GIVEN** 설정의 revision이 3이고 `prometheus`가 없다
- **WHEN** 관리자가 스위치를 켜고 저장한 뒤, 다시 끄고 저장한다
- **THEN** `If-Match: 3`과 `enabled` 참, `If-Match: 4`와 `enabled` 거짓이 차례로 간다

#### Scenario: 설정 예

- **WHEN** 카드를 연다
- **THEN** 브라우저가 연 서버의 `/api/v1/metrics` 주소와, 그 서버 하나를 대상으로 채운 `scrape_configs` 예가 복사 단추와 함께 보인다

#### Scenario: 옛 노드가 남아 있다

- **WHEN** 저장이 409 `cluster_upgrading`으로 거절된다
- **THEN** 카드 안에 그 까닭이 오류로 보인다

#### Scenario: viewer

- **WHEN** `viewer`가 카드를 연다
- **THEN** 스위치가 잠겨 있다

### Requirement: 포트 미러링 누적값을 노드와 미러 이름으로 내보낸다

노드는 미러를 설치한 뒤 보낸 바이트와 제한으로 버린 패킷의 누적값에 `node`와 `mirror` 라벨을 붙여야 한다(SHALL).

#### Scenario: 두 계수가 모두 있다

- **WHEN** `node1`의 `ids`가 1500바이트를 보내고 7패킷을 버린 표본을 출력한다
- **THEN** `orbivisor_port_mirror_sent_bytes_total`은 1500, `orbivisor_port_mirror_dropped_packets_total`은 7이다. 두 값은 같은 라벨을 가진다

### Requirement: VM의 메모리 회수 지표

Prometheus는 압축 전 용량과 스왑·벌룬의 양을 바이트로 바꾸고 되읽기는 초당 바이트로 내야 한다(SHALL).

#### Scenario: 속도만 빠진 표본

- **WHEN** VM에 압축 3 MiB, 스왑 1 MiB, 벌룬 0, 되읽기 속도 미상의 표본이 있다
- **THEN** `vm_id`별로 3145728, 1048576, 0을 내고 속도 줄만 생략한다. `memory`가 없으면 네 줄을 생략한다

### Requirement: FC 포트 연결 상태와 누계

노드는 제한 시간 안에 WWPN과 상태를 읽은 FC 포트마다 `node`와 `wwpn`을 붙여 링크 상태와 읽은 오류 누계를 내보내야 한다(SHALL).

#### Scenario: 수집 한도에 이른다

- **WHEN** FC 수집이 3초를 넘긴다
- **THEN** 이 응답에 FC 표본을 넣지 않는다. 정상 수집 때도 포트 수는 최대 16개다

#### Scenario: 포트에서 일부 누계만 제공한다

- **WHEN** 포트의 온라인 여부와 일부 카운터만 읽었다
- **THEN** `orbivisor_node_fc_port_up`은 온라인이면 1, 아니면 0이다. `orbivisor_node_fc_link_failures_total`, `orbivisor_node_fc_crc_errors_total`, `orbivisor_node_fc_signal_losses_total`은 값이 있는 표본만 낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 루트에서 모든 VM을 읽는 주체만 긁는다 | `crates/orbivisor-api/src/prometheus.rs::get_prometheus` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/auth.rs::authorize` `crates/orbivisor-api/src/authz/index.rs::get` | `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` `crates/orbivisor-api/tests/permissions.rs::permission_views_do_not_leak` `crates/orbivisor-api/tests/permissions.rs::metrics_follow_objects_and_the_root` | 시험 |
| 끝점은 설정으로 켠 때만 답한다 | `crates/orbivisor-api/src/prometheus.rs::get_prometheus` `crates/orbivisor-types/src/settings.rs::prometheus_enabled` | `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` `crates/orbivisord/tests/metrics_history.rs::prometheus_scrapes_parse_with_the_strict_parser` | 시험 |
| 설정 `prometheus`는 켠 때만 저장한다 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/settings.rs::PrometheusPatch` `crates/orbivisor-types/src/settings.rs::PrometheusSettings` | `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` `crates/orbivisor-api/tests/prometheus.rs::turning_it_on_needs_every_node_to_know_metrics_history` `crates/orbivisor-types/src/settings.rs::prometheus_is_written_only_when_set` | 시험 |
| 답은 Prometheus 텍스트 형식 0.0.4다 | `crates/orbivisor-api/src/prometheus.rs::CONTENT_TYPE_TEXT` `crates/orbivisor-api/src/prometheus.rs::Family` `crates/orbivisor-api/src/prometheus.rs::escape` | `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` `crates/orbivisor-api/src/prometheus.rs::renders_text_format_with_low_cardinality_labels` `crates/orbivisord/tests/metrics_history.rs::prometheus_scrapes_parse_with_the_strict_parser` | 시험 |
| 모르는 값의 줄은 쓰지 않는다 | `crates/orbivisor-api/src/prometheus.rs::Family` | `crates/orbivisor-api/src/prometheus.rs::renders_text_format_with_low_cardinality_labels` | 시험 |
| 만든 답은 5초 동안 함께 쓴다 | `crates/orbivisor-api/src/prometheus.rs::PrometheusCache` `crates/orbivisor-api/src/prometheus.rs::PROMETHEUS_CACHE_TTL` | `crates/orbivisor-api/src/prometheus.rs::concurrent_scrapes_render_once_per_ttl` | 시험 |
| 노드는 자기 노드의 VM과 풀만 내보낸다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-api/src/tasks/migrate.rs::finish` | — | 코드 |
| VM 이름은 `orbivisor_vm_info`에만 붙인다 | `crates/orbivisor-api/src/prometheus.rs::render` | `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` `crates/orbivisor-api/tests/prometheus.rs::vms_and_pools_of_this_node_are_exported` | 시험 |
| 답을 만들 때 15초 이상 묵은 점은 넣지 않는다 | `crates/orbivisor-api/src/prometheus.rs::FRESH_MS` `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-api/src/prometheus.rs::PrometheusCache` `crates/orbivisord/src/metrics/store.rs::read` | — | 코드 |
| 노드의 마지막 점을 노드 지표로 낸다 | `crates/orbivisor-api/src/prometheus.rs::render` `crates/orbivisor-api/src/prometheus.rs::ratio` `crates/orbivisor-api/src/prometheus.rs::mib` | `crates/orbivisor-api/src/prometheus.rs::renders_text_format_with_low_cardinality_labels` `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` | 시험 |
| VM의 마지막 점을 VM 지표로 낸다 | `crates/orbivisor-api/src/prometheus.rs::render` | `crates/orbivisor-api/src/prometheus.rs::renders_text_format_with_low_cardinality_labels` `crates/orbivisor-api/tests/prometheus.rs::vms_and_pools_of_this_node_are_exported` | 시험 |
| 노드에 놓인 VM마다 `orbivisor_vm_info`를 낸다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-api/src/prometheus.rs::render` `crates/orbivisor-reconciler/src/worker.rs::write_power_off` | `crates/orbivisor-api/tests/prometheus.rs::vms_and_pools_of_this_node_are_exported` `crates/orbivisor-api/src/prometheus.rs::renders_text_format_with_low_cardinality_labels` | 시험 |
| 준비된 풀의 쓴 양과 크기를 낸다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-api/src/prometheus.rs::render` | `crates/orbivisor-api/tests/prometheus.rs::vms_and_pools_of_this_node_are_exported` `crates/orbivisor-api/src/prometheus.rs::renders_text_format_with_low_cardinality_labels` | 시험 |
| 클러스터의 노드를 세 상태로 나눠 센다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` | — | 코드 |
| 클러스터의 VM을 단계마다 센다 | `crates/orbivisor-api/src/prometheus.rs::PHASES` `crates/orbivisor-api/src/prometheus.rs::snapshot` | `crates/orbivisor-api/src/prometheus.rs::renders_text_format_with_low_cardinality_labels` `crates/orbivisor-api/tests/prometheus.rs::vms_and_pools_of_this_node_are_exported` | 시험 |
| 리더를 아는지와 자기가 리더인지를 낸다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-cluster/src/cluster.rs::health` `crates/orbivisor-cluster/src/health.rs::QUORUM_ACK_MAX` | `crates/orbivisor-api/tests/prometheus.rs::the_endpoint_is_off_until_turned_on_and_needs_a_token` `crates/orbivisor-api/src/prometheus.rs::a_node_without_samples_exports_cluster_values_only` `crates/orbivisor-cluster/tests/health.rs::an_isolated_leader_loses_quorum` `crates/orbivisor-api/tests/health.rs::an_observer_is_ready_while_it_follows_a_voter` | 시험 |
| 울리는 경보 수는 그것을 가진 노드가 낸다 | `crates/orbivisor-api/src/alerts/engine.rs::firing_counts` `crates/orbivisor-api/src/alerts/book.rs::firing` `crates/orbivisor-api/src/prometheus.rs::render` | — | 코드 |
| 노드마다 겹치면 안 되는 값은 리더만 낸다 | `crates/orbivisor-api/src/prometheus.rs::get_prometheus` `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-api/src/prometheus.rs::standby_nodes` | — | 코드 |
| CLI로 끝점을 켜고 끄고 긁을 주소를 본다 | `crates/orbivisorctl/src/metrics.rs::prometheus` `crates/orbivisorctl/src/metrics.rs::PrometheusCmd` | `crates/orbivisorctl/src/metrics.rs::prometheus_switches_the_setting` `crates/orbivisord/tests/metrics_history.rs::prometheus_scrapes_parse_with_the_strict_parser` | 시험 |
| 웹은 모니터링 카드에서 끝점을 켜고 끈다 | `web/src/settings/PrometheusSection.tsx::PrometheusSection` `web/src/settings/PrometheusSection.tsx::scrapeConfig` `web/src/settings/SettingsPage.tsx::SettingsPage` | `web/src/settings/PrometheusSection.test.tsx` | 시험 |
| 포트 미러링 누적값을 노드와 미러 이름으로 내보낸다 | `crates/orbivisor-api/src/prometheus.rs::snapshot` `crates/orbivisor-api/src/prometheus.rs::render` | `crates/orbivisor-api/src/prometheus.rs::renders_standby_lines` | 시험 |
| VM의 메모리 회수 지표 | `crates/orbivisor-api/src/prometheus.rs::render` | — | 코드 |
| FC 포트 연결 상태와 누계 | `crates/orbivisor-api/src/prometheus.rs::fc_families` `crates/orbivisor-driver/src/fc.rs::counters` `crates/orbivisor-driver/src/fc.rs::fc_counters` | `crates/orbivisor-api/src/prometheus.rs::renders_fc_port_lines` `crates/orbivisor-driver/src/fc.rs::counters_the_driver_does_not_keep_are_absent` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-18-dashboard-metrics-notifications-design.md` §10과 계획 60이 끝점, 설정 `prometheus`, CLI, 웹 카드, 5초 캐시를
    만들었다. 만료 뒤 몰린 요청이 한 번만 만들게 한 것은 같은 계획의 리뷰 2다.
  - 계획 60은 역할의 노드·VM 읽기를 봤다. 계획 62가 폴더 권한을 만들며 루트의 `cluster.read`와 루트에 놓인 VM의 읽기로 바꿨다.
  - 계획 111이 기다림 지표 다섯(`steal`·`iowait`·`wait`·지연 둘)을 더했다. 계획 93·94·96·123은 같은 끝점에 전력·대기, GPU, 게스트 안 지표, 스마트 PDU의
    줄을 더했고 그 값은 아래 "다루지 않는 것"의 주인이 적는다.
- **실기 확인**: 계획 60의 배포 기록은 기본 꺼짐(404)을, 계획 93의 실험실 기록은 켠 끝점에서 전력 줄을 확인했다(이 스펙의 지표 값을 봤다는 기록은 아니다). 이 끝점을 실제 장비에서 확인하지 못했다고 적은 문서는
  찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` Prometheus의 카디널리티, 설계 §10·§11, `crates/orbivisor-api/src/prometheus.rs` 머리 주석 — 위트니스는 클러스터 값(과
    `orbivisor_node_is_raft_leader`)만 내보낸다 — 위트니스는 HTTPS API를 열지 않아 긁을 수 없다
    (`crates/orbivisord/src/main.rs::check_ports`, `crates/orbivisord/src/member.rs::start_witness`). `docs/guide/ha.md`와 `docs/guide/access.md`는 코드와 같다.
  - 같은 절의 이름 표 — `orbivisor_vm_info`는 이 노드에서 도는 VM마다 1이다 — 꺼진 VM도 `status.node`가 이 노드면 낸다. 설계의 스테이지 4 보고는 코드와 같다.
  - 같은 표 — `orbivisor_cluster_leader_present`가 1이면 정족수가 있다 — 과반수의 답은 리더 자신만 본다. 리더가 아닌 투표 멤버와 learner는 리더를 알기만 하면 1이다.
  - 같은 절의 값·카디널리티 — GPU의 오류 수 둘을 빼면 모두 gauge이고 레이블은 여섯뿐이다 — 같은 끝점의 `orbivisor_pdu_node_energy_kwh_total`과 포트 미러링 누적값 두 개도 counter이고,
    전력 지표에는 `source`, PDU 지표에는 `pdu`, 포트 미러링에는 `mirror` 레이블이 있다. 이 절의 두 문장만 뒤처졌고 `docs/guide/energy.md`의 "경보·감사·Prometheus"에는 맞게 적혀 있다.
  - 같은 절의 인증, 설계 §10, `crates/orbivisor-api/src/settings.rs::PrometheusPatch`의 설명 — 노드 읽기와 VM 읽기 권한이 있으면 된다 — 루트의 `cluster.read`와 루트에 놓인 VM의
    읽기를 본다. 폴더에서만 VM을 읽는 사용자는 루트 `cluster.read`가 있어도 403이다. `docs/guide/folders.md`의 지표 줄은 코드와 같다
    (`crates/orbivisor-api/src/prometheus.rs::get_prometheus`).
  - 같은 절의 첫 문단과 쿼리 예 — 클러스터 값은 모든 노드가 같은 것을 낸다 — `orbivisor_cluster_power_watts`는 리더만 내고 `orbivisor_cluster_leader_present`는 노드마다 자기가 본
    값이다(`crates/orbivisor-api/src/prometheus.rs::get_prometheus`, `crates/orbivisor-cluster/src/cluster.rs::health`).
  - 같은 절의 이름 표 — 계획 111의 다섯이 없다 — `orbivisor_node_cpu_steal_ratio`·`orbivisor_node_cpu_iowait_ratio`·`orbivisor_node_disk_latency_seconds`·
    `orbivisor_vm_cpu_wait_ratio`·`orbivisor_vm_disk_latency_seconds`도 낸다. 같은 안내서의 측정 절에는 있다(`crates/orbivisor-api/src/prometheus.rs::render`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 루트에서 모든 VM을 읽는 주체만 긁는다: `propagate` 참인 루트 grant, "폴더로 좁힌 토큰".
  - 끝점은 설정으로 켠 때만 답한다: 404 메시지의 글.
  - 답은 Prometheus 텍스트 형식 0.0.4다: 레이블 값의 줄바꿈 바꾸기.
  - 만든 답은 5초 동안 함께 쓴다: 시험은 캐시 자체를 보고 HTTP 요청으로는 보지 않는다. 실패한 뒤 다시 만든 답을 남은 시간만 쓰는 것도 코드로만 봤다.
  - 노드의 마지막 점을 노드 지표로 낸다: "기다린 시간". VM의 마지막 점을 VM 지표로 낸다: "호스트 CPU를 기다린 VM"과 디스크 쓰기·네트워크 받기 줄.
  - 노드에 놓인 VM마다 `orbivisor_vm_info`를 낸다: 꺼진 VM의 `status.node`가 남는 것(시험은 점이 없는 VM의 줄 모양만 본다).
  - 준비된 풀의 쓴 양과 크기를 낸다: "준비되지 않은 풀", "여러 노드의 공유 풀", 전체에서 남은 용량을 빼는 셈.
  - 클러스터의 VM을 단계마다 센다: "다른 클러스터에서 옮겨 오는 VM".
  - 리더를 아는지와 자기가 리더인지를 낸다: "리더를 모르는 노드"의 200과 사본의 값. "과반수를 잃은 리더"와 끊긴 관찰 노드는 시험이 `health`의 판정까지 보고, 그 판정이 지표 줄로
    나가는 것과 관찰 노드의 5초는 코드로만 봤다.
  - CLI로 끝점을 켜고 끄고 긁을 주소를 본다: "JSON 출력", 별칭 `on`. 웹은 모니터링 카드에서 끝점을 켜고 끈다: "설정 예"의 대상이 연 서버인 것.
- **다루지 않는 것**:
  - 설정 `prometheus`를 바꿀 권한, 기능 `metrics-history`를 모르는 노드가 있을 때의 409, 빈 절, 감사 설명의 공통 규칙 — `cluster-settings`, 설정 화면의 저장 막대와
    검색 — `settings-ui`
  - 토큰의 범위·기한·폐기 — `api-tokens`, 세션 — `login-sessions`, grant가 아래로 내려가는 셈 — `effective-permissions`
  - 점을 재는 법과 값의 뜻, `GET /metrics/nodes`·`GET /metrics/vms` — `metrics`, 기록과 `GET /metrics/cluster` — `metrics-history`, 준비된 풀의 용량을 재고 1 GiB보다
    적은 변화를 적지 않는 것 — `storage-pools`
  - 같은 끝점의 다른 줄의 값과 레이블: `orbivisor_node_power_*`·`orbivisor_cluster_power_watts`·`orbivisor_vm_power_watts` — `energy`, `orbivisor_node_standby` —
    `node-standby`, `orbivisor_pdu_*` — `pdu`, `orbivisor_gpu_pool_*` — `gpu-pools`, `orbivisor_gpu_assigned` — `vm-gpus`, 나머지 `orbivisor_gpu_*`와 `orbivisor_vm_gpu_*` —
    `gpu-monitoring`, `orbivisor_vm_guest_*` — `guest-agent`(대장 `D-252`, `Q-290`)
  - 경보가 울리고 풀리는 규칙, 노드 경보·리더 경보의 나눔, 무음 — `alerts`, 과반수와 진행의 5초 문턱 — `api-availability`, 위트니스가 API를 열지 않는 것 — `raft-voters`
  - 원격 클러스터의 이 끝점을 중계로 읽는 것 — `remote-proxy`
- **남은 의문**:
  - 의문: 템플릿도 `orbivisor_cluster_vms`의 `stopped`로 센다. fleet 요약의 VM 수는 템플릿을 뺀다(`crates/orbivisor-api/src/fleet_collector.rs`). 의도인지는 문서에서 찾지
    못했다. 앵커 — `crates/orbivisor-api/src/prometheus.rs::snapshot`.
  - 결함 의심: 리더와 끊긴 learner가 `orbivisor_cluster_leader_present`를 계속 1로 낸다. 지금 동작 — learner는 선거를 하지 않아 마지막으로 안 리더를 그대로 두고, `health`는 리더가 남이면
    시간을 보지 않고 과반수가 있다고 한다. 헬스 체크의 `quorum`도 같은 값이다. 의심하는 까닭 — 끊긴 투표 멤버는 선거를 시작하며 리더를 모르게 되고, 리더 자신과 관찰 노드에는 5초 문턱이 있는데
    learner에만 없다. 대기 learner는 둘까지 늘 남고 노드가 둘인 클러스터의 대기 노드도 learner다. 앵커 — `crates/orbivisor-cluster/src/cluster.rs::health`. 코드로만 확인, 재현하지 않음.
    대장 `Q-1415`이고 헬스 체크 쪽은 `api-availability`의 같은 의문이다.
  - 결함 의심: 과반수를 잃은 옛 리더가 리더 전용 줄과 리더 경보를 계속 낸다. 지금 동작 — 두 곳 모두 자기가 아는 리더가 자기인지만 보고 과반수는 보지 않아, 나뉜 양쪽을 모두 긁으면 새 리더의
    값과 겹친다. 의심하는 까닭 — 안내서는 겹쳐 더하지 않게 리더만 낸다고 하고 `sum by(severity)`를 클러스터의 경보 수로 적는다. 앵커 — `crates/orbivisor-api/src/prometheus.rs::snapshot`,
    `crates/orbivisor-api/src/alerts/engine.rs::firing_counts`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: macOS 노드의 `orbivisor_node_cpu_steal_ratio`와 `orbivisor_node_cpu_iowait_ratio`가 빠지지 않고 0으로 나온다. 지금 동작 — macOS의 측정이 두 누적값을 채우지 않아 점에 0이 실리고
    이 끝점은 그 값을 그대로 낸다. 의심하는 까닭 — 다른 모르는 값은 줄을 뺀다. 뿌리는 `metrics`의 같은 의문(대장 `Q-1429`)이다. 앵커 — `crates/orbivisor-api/src/prometheus.rs::render`,
    `crates/orbivisord/src/metrics/host.rs::MacProbe`. 코드로만 확인, 재현하지 않음.

- **추가 대조** — 한도 초과는 코드 분기로만 대조했다. FC 포트의 `wwpn` 레이블과 누적 카운터도 일반 지표의 예외다.
