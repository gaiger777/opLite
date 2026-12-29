# metrics

> 기준 main `0ae8cf42` (2026-12-29) · 도메인 observe · 계보 계획 44, 60, 75, 80, 82, 111 · 안내서 `docs/guide/cluster.md#측정`

## Purpose

실시간 지표는 노드마다 5초 간격으로 그 노드와 거기서 도는 VM의 CPU·메모리·디스크·네트워크 사용을 재어 메모리에 1시간 두고, 어느 노드에 물어도
모든 노드의 점을 모아 보여 준다. 운영자와 VM 사용자가 지금 무엇이 바쁜지 API·CLI·웹에서 볼 때 쓰며, 답하지 못한 노드가 있어도 읽은 값은 그대로
받고 어느 노드가 빠졌는지 안다.

## Requirements

### Requirement: 노드는 5초마다 재어 메모리에 1시간만 둔다

노드는 5초마다 자신과 자신에서 도는 VM을 재어 시리즈마다 마지막 720점만 메모리에 두고, 마지막 점이 1시간 넘게 지난 VM 시리즈는 지워야 한다(SHALL).

#### Scenario: 측정 간격

- **WHEN** 노드의 측정기를 띄운다
- **THEN** 첫 측정은 바로 하고 기준만 잡으며, 5초 뒤 첫 노드 점이, 10초 뒤 둘째 점이 생긴다
- **AND** 측정기를 멈추면 점이 더 생기지 않고 이미 있는 점은 남는다

#### Scenario: 720점을 넘는다

- **GIVEN** 노드와 VM 시리즈에 점 725개가 들어왔다
- **WHEN** 그 노드의 점을 읽는다
- **THEN** 앞의 5개가 버려지고 720개가 온다

#### Scenario: 이 노드를 떠난 VM

- **GIVEN** VM 시리즈의 마지막 점이 3,600,000 ms보다 오래되었다
- **WHEN** 노드가 다음 측정을 한다
- **THEN** 그 VM 시리즈는 메모리에서 없어지고, 노드 자신의 시리즈는 나이로 지우지 않는다

#### Scenario: 기록을 끈 노드

- **GIVEN** 노드 설정이 `[metrics] history = false`다
- **WHEN** 노드가 다시 시작한다
- **THEN** 되살릴 기록이 없어 메모리의 지표는 빈 채로 시작한다

### Requirement: 실행 중이거나 일시정지된 VM만 잰다

노드는 하이퍼바이저가 실행 중이나 일시정지로 알린 VM만 재고, 그 목록에서 빠진 VM은 직전 카운터를 버려야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** 재던 VM이 꺼졌다
- **WHEN** 다음 측정이 돈다
- **THEN** 그 VM의 새 점은 없고, 꺼지기 전의 점은 1시간 동안 남는다

#### Scenario: QMP를 오래 붙잡는 작업이 도는 VM

- **GIVEN** 메모리 스냅샷을 저장하는 중이라 하이퍼바이저가 VM을 바쁨으로 알린다
- **WHEN** 그동안 측정이 돈다
- **THEN** 그 VM의 점은 비고, 작업이 끝난 뒤 첫 측정은 기준만 다시 잡는다
- **AND** 하이퍼바이저가 응답 없음으로 알린 VM도 재지 않는다

#### Scenario: VM 목록을 읽지 못한다

- **WHEN** 하이퍼바이저의 목록 조회가 실패한다
- **THEN** 이번 측정에는 VM 점이 없고 노드 점은 남으며, 경고 로그는 10분에 한 번만 남는다

### Requirement: 비율은 직전 측정과의 차이이고 기준만 잡는 측정은 점을 만들지 않는다

노드는 비율을 직전 측정과의 차이를 단조 시계로 잰 시간으로 나눠 셈하고, 직전 측정이 없거나 QEMU의 pid가 바뀌었거나 사용률·바이트·IOPS를 세는 카운터가
줄었으면 이번 점을 만들지 않고 기준만 다시 잡아야 한다(SHALL).

#### Scenario: 둘째 측정에서 첫 점

- **GIVEN** 첫 측정에서 디스크 읽기 누적이 0바이트, 5초 뒤 5,000바이트다
- **WHEN** 둘째 측정이 끝난다
- **THEN** 첫 점이 생기고 `disk_read_bps`는 1000.0이다

#### Scenario: VM을 다시 켰다

- **GIVEN** VM을 끄고 다시 켜 QEMU의 pid가 바뀌었고 카운터는 줄지 않았다
- **WHEN** 다음 측정이 돈다
- **THEN** 그 측정의 VM 점은 없고 그다음 측정부터 점이 있다

#### Scenario: 노드 NIC 카운터가 줄었다

- **WHEN** NIC의 받은 바이트 누적이 6,000에서 10으로 줄어든다
- **THEN** 이번 노드 점이 통째로 없고, 5초 뒤 누적이 5,010이면 다음 점의 `net_rx_bps`는 1000.0이다

### Requirement: 읽지 못한 값은 그 칸만 비운다

노드는 값 하나를 읽지 못해도 점을 버리지 않고, 기본 칸이면 `null`로, 뒤에 더한 선택 칸이면 칸을 빼고 나머지를 담아야 한다(SHALL).

#### Scenario: 디스크 통계가 오지 않는다

- **WHEN** VM 하나의 `query-blockstats`가 실패하거나 1초 안에 답하지 않는다
- **THEN** 그 점의 `disk_read_bps`·`disk_write_bps`·`disk_read_iops`·`disk_write_iops`만 `null`이고 `disk_latency_ms` 칸이 없으며, `cpu`·`mem_rss_mib`·`net_rx_bps`는 값이 있다
- **AND** 통계가 다시 오면 그 첫 측정은 디스크의 기준만 잡고 그다음 점부터 디스크 값이 있다
- **AND** 경고 로그는 VM마다 10분에 한 번만 남는다

#### Scenario: 스펙을 모르는 VM

- **GIVEN** QEMU는 돌지만 클러스터에 그 VM이 없다
- **WHEN** 노드가 그 VM을 잰다
- **THEN** vCPU 수와 NIC를 모르므로 `cpu`·`net_rx_bps`·`net_tx_bps`는 `null`이고 `mem_rss_mib`와 디스크 값은 있다

#### Scenario: 선택 칸

- **WHEN** 노드에 온도 센서가 없고 인터페이스 표본도 없다
- **THEN** 점의 JSON에 `temp_max_c`와 `interfaces` 칸이 없다

### Requirement: 늦게 답하는 하이퍼바이저가 다른 값을 흔들지 않는다

노드는 VM 측정의 마감 4초를 VM 목록을 받은 때부터 세고, CPU·네트워크 비율은 측정을 시작한 시각의 차이로, 디스크 비율은 디스크 통계가 답한 시각의 차이로
나눠야 한다(SHALL).

#### Scenario: VM 목록이 5초 걸린다

- **GIVEN** 앞선 측정에서 기준을 잡은 VM이 있고, 이번에는 VM 목록 조회가 5초 걸리며 디스크 통계는 10 ms 안에 온다
- **WHEN** 측정이 끝난다
- **THEN** 그 VM의 점이 생긴다

#### Scenario: 디스크 통계가 0.9초 늦다

- **GIVEN** 앞 측정의 디스크 통계는 바로, 이번 것은 0.9초 뒤에 왔고 그 사이 5,900바이트를 읽었다
- **WHEN** 비율을 셈한다
- **THEN** `disk_read_bps`는 5.9초로 나눈 약 1000이고, 5초 동안 vCPU 2개 가운데 하나가 바빴던 `cpu`는 50.0 그대로다

#### Scenario: 마감을 넘긴 VM

- **WHEN** VM 하나를 재는 일이 4초를 넘는다
- **THEN** 그 VM만 이번 점이 없고 직전 카운터는 남아 다음 측정이 이어서 셈한다

#### Scenario: 노드 점과 VM 점의 시각

- **GIVEN** VM 목록 조회가 200 ms 걸린다
- **WHEN** 노드가 한 번 잰다
- **THEN** 노드 점의 `t`는 측정을 시작한 시각이고 VM 점의 `t`는 목록을 받은 뒤의 시각이라 200 이상 크다

### Requirement: 노드 점은 실제 장치의 사용만 센다

노드는 노드 점에 모든 코어를 합해 100인 CPU 사용률, 쓰는 메모리와 전체, 실제 디스크와 실제 NIC의 초당 바이트, 데이터 디렉터리가 있는 파일 시스템의 사용과
전체를 담아야 한다(SHALL).

#### Scenario: CPU와 메모리

- **GIVEN** Linux 노드에서 두 측정 사이 `/proc/stat`의 전체가 1000, 쉼과 `iowait`를 뺀 바쁜 시간이 500 늘었고, `MemTotal`은 16384000 kB, `MemAvailable`은 8192000 kB다
- **WHEN** 노드를 잰다
- **THEN** `cpu`는 50.0, `mem_used_mib`는 8000, `mem_total_mib`는 16000이다

#### Scenario: 쌓인 블록 장치

- **GIVEN** `/proc/diskstats`에 `sda`, 파티션 `sda1`, `nvme0n1`, `dm-0`, `md0`, `loop0`, `rbd0`가 있다
- **WHEN** 디스크 바이트를 더한다
- **THEN** `sda`와 `nvme0n1`만 세고 나머지는 세지 않는다

#### Scenario: 가상 NIC

- **GIVEN** `eth0`에는 `/sys/class/net/eth0/device`가 있고 브리지 `br0`과 tap에는 없다
- **WHEN** 노드의 네트워크 바이트를 더한다
- **THEN** `net_rx_bps`·`net_tx_bps`는 `eth0`만 센 값이다

#### Scenario: macOS 노드

- **WHEN** macOS 노드를 잰다
- **THEN** `disk_read_bps`·`disk_write_bps`는 `null`이고, 네트워크는 이름이 `en`으로 시작하는 장치의 합이다

### Requirement: 노드 온도는 CPU·보드 센서의 최댓값이다

노드는 하드웨어 수집기가 마지막으로 읽은 hwmon 온도 가운데 NVMe와 드라이브 온도를 뺀 최댓값(°C)을 노드 점의 `temp_max_c`에 싣고, 그런 값이 없으면 칸을 빼야 한다(SHALL).

#### Scenario: 여러 센서

- **GIVEN** `coretemp` 칩 둘이 45 °C와 101 °C, `nvme` 칩이 120 °C다
- **WHEN** 노드를 잰다
- **THEN** `temp_max_c`는 101.0이다

#### Scenario: 5초보다 드물게 읽는다

- **GIVEN** 하드웨어 수집기는 hwmon을 10초마다 읽는다
- **WHEN** 그 사이 노드를 두 번 잰다
- **THEN** 두 점은 마지막으로 읽은 같은 값을 싣는다

#### Scenario: 온도를 모른다

- **WHEN** hwmon 칩이 없거나, hwmon 읽기가 5초를 넘겨 실패했거나, 하드웨어 수집기가 돌지 않는 노드(macOS)를 잰다
- **THEN** 점의 JSON에 `temp_max_c` 칸이 없고 나머지 값은 그대로 있다

### Requirement: VM 점은 QEMU 프로세스와 게스트 기준의 장치 사용이다

노드는 VM 점의 `cpu`를 QEMU 프로세스의 CPU 시간을 지금 클러스터 스펙의 vCPU 수(`sockets × cores`)로 나눈 백분율로 자르지 않고 담고, `mem_rss_mib`는 QEMU의 RSS,
디스크는 모든 디스크의 합, 네트워크는 모든 tap NIC의 합을 게스트 쪽 방향으로 담아야 한다(SHALL).

#### Scenario: VM 회수 표본을 구별한다

- **WHEN** 같은 프로세스의 후속 표본에서 벌룬 관측은 있으나 되읽기 증가량을 알 수 없다
- **THEN** `memory`에 압축 전 크기·디스크 스왑·벌룬을 MiB 단위로 기록하고 되읽기 속도는 생략한다

#### Scenario: vCPU 2개 가운데 하나가 바쁘다

- **GIVEN** `sockets × cores`가 2이고 QEMU가 5초 동안 CPU 5초를 썼다
- **WHEN** VM을 잰다
- **THEN** `cpu`는 50.0이다(QEMU의 다른 스레드 때문에 100을 넘을 수 있다)

#### Scenario: 네트워크 방향

- **GIVEN** NIC 둘의 tap마다 5초 동안 호스트가 1,000바이트를 받고 3,000바이트를 보냈다
- **WHEN** VM을 잰다
- **THEN** `net_rx_bps`는 1200.0이고 `net_tx_bps`는 400.0이다

#### Scenario: 사용자 모드 NIC

- **GIVEN** NIC 하나는 네트워크 `lan`, 다른 하나는 사용자 모드 `user`다
- **WHEN** VM을 잰다
- **THEN** `lan`의 tap만 세고, tap NIC가 하나도 없는 VM이면 네트워크 칸이 `null`이다

#### Scenario: 다시 켜야 적용되는 변경을 기다린다

- **GIVEN** vCPU 2개로 도는 VM의 스펙을 `sockets × cores` 4로 바꾸고 NIC를 하나 더했지만, 아직 다시 켜지 않아 새 NIC의 tap이 없다
- **WHEN** QEMU가 5초 동안 CPU 5초를 쓴 뒤 VM을 잰다
- **THEN** `cpu`는 50.0이 아니라 25.0이다
- **AND** tap 하나라도 읽지 못하면 합을 모르므로 `net_rx_bps`와 `net_tx_bps`가 모두 `null`이다

### Requirement: 인터페이스별 값은 마지막 점에만 있다

노드는 상태에 적힌 이더넷·본딩·VLAN·브리지마다 64개까지 초당 바이트와 직전 측정 뒤 늘어난 오류·버림 수를 `interfaces`에 담고, 새 점이 들어오면 앞 점의
`interfaces`를 지워야 한다(SHALL).

#### Scenario: 대상 고르기

- **GIVEN** 노드에 `eno1`, `veth1`, `bond0`, `dummy0`, `bond0.100`(VLAN), `vmbr0`이 있다
- **WHEN** 노드를 잰다
- **THEN** 표본은 `eno1`, `bond0`, `bond0.100`, `vmbr0`뿐이다

#### Scenario: 새 점이 들어온다

- **GIVEN** 앞 점에 `eno1`의 값이 있다
- **WHEN** 다음 점이 들어온 뒤 노드의 점을 모두 읽는다
- **THEN** `interfaces`는 마지막 점에만 있다

#### Scenario: 카운터 하나가 되감겼다

- **WHEN** `bond0`의 받은 바이트 카운터만 줄었다
- **THEN** 그 인터페이스의 `rx_bps`만 `null`이고 `tx_bps`와 `rx_errors`는 값이 있으며 노드 점도 남는다

#### Scenario: 처음 보거나 읽지 못한 인터페이스

- **GIVEN** `new0`은 이번에 처음 읽었고, `gone`은 직전에는 읽었지만 이번에는 읽지 못했으며, `never`는 두 번 다 읽지 못했다
- **WHEN** 노드를 잰다
- **THEN** `new0`과 `gone`은 이름만 있고 값이 모두 `null`이며, `never`는 `interfaces`에 없다

#### Scenario: 물리 포트의 오류 합

- **GIVEN** 5초 동안 오류가 `eno1`에 5개, `eno2`에 5개, 둘을 묶은 `bond0`에 10개 늘었다
- **WHEN** 노드를 잰다
- **THEN** `net_errors`는 이더넷 포트만 더한 초당 2.0이다

### Requirement: 기다림 값은 실시간 점에만 싣는다

Linux 노드는 노드 점에 `cpu_steal`·`cpu_iowait`·`disk_latency_ms`를, VM 점에 `cpu_wait`·`disk_latency_ms`를 실시간 점에만 싣고, 그 사이 I/O가 없는 지연과 읽을 수 없는
값은 칸을 빼야 한다(SHALL).

#### Scenario: 노드의 기다림

- **GIVEN** 두 측정 사이 `/proc/stat`의 전체가 1000, steal이 30, iowait가 50 늘었고 실제 디스크의 I/O 40개에 200 ms가 걸렸다
- **WHEN** 노드를 잰다
- **THEN** `cpu_steal`은 3.0, `cpu_iowait`는 5.0, `disk_latency_ms`는 5.0이다

#### Scenario: VM의 기다림

- **GIVEN** vCPU 2개인 VM의 QEMU 스레드들이 5초 동안 CPU를 2.5초 기다렸고 I/O 150개에 300 ms가 걸렸다
- **WHEN** VM을 잰다
- **THEN** `cpu_wait`는 25.0, `disk_latency_ms`는 2.0이다

#### Scenario: I/O가 없었다

- **WHEN** 두 측정 사이에 끝난 I/O가 하나도 없다
- **THEN** 점에 `disk_latency_ms` 칸이 없다

#### Scenario: 기록하지 않는 칸

- **GIVEN** 노드가 다시 시작해 지난 1시간의 점을 기록에서 되살렸다
- **WHEN** 되살린 노드 점과 VM 점을 읽는다
- **THEN** 노드 점의 `cpu`·메모리·디스크·네트워크·파일 시스템 값은 있고 `interfaces`·`temp_max_c`·`net_errors`·`cpu_steal`·`cpu_iowait`·`disk_latency_ms`는 없다
- **AND** VM 점에는 `cpu_wait`와 `disk_latency_ms`가 없다

#### Scenario: 웹의 지금 값

- **GIVEN** 지난 1분의 마지막 노드 점에 `cpu_steal` 3.25와 `disk_latency_ms` 12.4가 있고 `cpu_iowait`는 없다
- **WHEN** 웹에서 노드의 지표 화면을 연다
- **THEN** 한 줄에 `3.3 %`와 `12 ms`만 보이고 I/O 대기 칸은 없다
- **AND** 노드 값은 15초, VM 값(`cpu_wait`·`disk_latency_ms`)은 5초마다 다시 읽으며, 아는 값이 하나도 없으면 줄이 없다

### Requirement: 노드 목록은 위트니스를 뺀 멤버의 점을 이름 순으로 준다

API는 `GET /metrics/nodes`에 이 노드의 메모리와 다른 노드에서 읽은 점을 모아, 위트니스를 뺀 클러스터 멤버마다 `node`와 `samples`를 노드 이름 순으로 답해야 한다(SHALL).

#### Scenario: 두 노드

- **GIVEN** id는 `node1`이 앞서지만 둘째 노드의 이름을 `node0`으로 바꿨다
- **WHEN** 첫 노드에 `GET /metrics/nodes`를 부른다
- **THEN** 200이고 `nodes`는 `node0`, `node1` 차례다

#### Scenario: 위트니스와 멤버가 아닌 노드

- **GIVEN** 멤버 하나가 위트니스이고, 노드 리소스 `ghost`는 클러스터 멤버가 아니다
- **WHEN** `GET /metrics/nodes`를 부른다
- **THEN** 둘은 `nodes`에도 `unreachable`·`unsupported`에도 없다

### Requirement: 답하지 못한 노드는 이름으로 알리고 읽은 값은 준다

API는 `GET /metrics/nodes`와 `GET /vms/{key}/metrics`에서 답하지 못한 노드가 있어도 나머지 노드의 점으로 200을 답하고, 루트의 `cluster.read`가 있는 사용자에게는 꺼진 것으로
기록되었거나 3초 안에 답하지 않은 다른 노드의 이름을 `unreachable`에, 지표를 읽어 주지 못하는 노드의 이름을 `unsupported`에 정렬해 담아야 한다(SHALL).

#### Scenario: 닿지 않는 노드

- **GIVEN** `node2`의 노드 사이 서버가 멈췄다
- **WHEN** 관리자가 `GET /metrics/nodes`와 `GET /vms/web/metrics`를 부른다
- **THEN** 둘 다 200이고 `node1`의 점과 `"unreachable": ["node2"]`가 온다

#### Scenario: 꺼진 것으로 기록된 노드

- **GIVEN** `node2`의 상태가 `online: false`다
- **WHEN** `GET /metrics/nodes`를 부른다
- **THEN** `node2`에 묻지 않고 `unreachable`에 담는다

#### Scenario: 접속한 노드가 꺼진 것으로 기록되어 있다

- **GIVEN** `node1`의 상태가 아직 `online: false`다
- **WHEN** `node1`에 `GET /metrics/nodes`를 부른다
- **THEN** 자기 메모리의 점을 바로 읽어 `nodes`에 담고, `unreachable`에는 `node1`이 없다

#### Scenario: 지표를 모르는 노드

- **GIVEN** `node2`가 노드 사이 지표 읽기를 모른다고 답한다
- **WHEN** `GET /metrics/nodes`를 부른다
- **THEN** `unsupported`가 `["node2"]`이고 `unreachable`은 비어 있다
- **AND** API는 노드가 기능 `metrics`를 알렸는지는 보지 않고 답으로만 가린다

### Requirement: 노드 하나를 읽지 못하면 까닭에 맞는 오류로 답한다

API는 `GET /nodes/{key}/metrics`에 그 노드의 `node`와 `samples`를 답하고, 읽을 수 없으면 위트니스는 409 `node_unavailable`, 꺼진 것으로 기록된 다른 노드와 닿지 않거나 멤버가 아닌 노드는
503 `node_unreachable`, 지표를 모르는 노드는 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 이름이나 id로 읽는다

- **WHEN** `GET /nodes/node1/metrics`와 `GET /nodes/{node1의 id}/metrics`를 부른다
- **THEN** 둘 다 200이고 같은 노드의 점이다

#### Scenario: 읽을 수 없는 노드

- **WHEN** 위트니스 `w1`, 꺼진 `node2`, 멤버가 아닌 `ghost`를 차례로 읽는다
- **THEN** 409 `node_unavailable`, 503 `node_unreachable`(`node "node2" is offline`), 503 `node_unreachable`(`node "ghost" did not answer: not a cluster member`)이다

#### Scenario: 지표를 모르는 노드

- **WHEN** 지표를 읽어 주지 못하는 `node2`를 읽는다
- **THEN** 409 `cluster_upgrading`이고 글은 `node "node2" does not report metrics yet`이다

### Requirement: VM 하나의 점은 모든 노드에서 모아 시각 순으로 잇는다

API는 `GET /vms/{key}/metrics`에 위트니스를 뺀 모든 멤버에게 그 VM의 점을 물어 시각 순으로 합치고, 같은 시각의 점이 둘이면 둘 다 담아 답해야 한다(SHALL).

#### Scenario: 노드를 옮긴 VM

- **GIVEN** VM `web`의 점이 `node1`에 `t` 1000·3000, `node2`에 2000으로 있다
- **WHEN** `GET /vms/web/metrics`를 부른다
- **THEN** 200이고 `samples`의 `t`는 1000, 2000, 3000 차례다

#### Scenario: 꺼진 VM

- **GIVEN** 20분 전에 끈 VM이 있다
- **WHEN** 그 VM의 지표를 읽는다
- **THEN** 200이고 끄기 전의 점 가운데 메모리에 남은 것이 온다

### Requirement: `since`는 잰 노드의 시계로 그보다 뒤의 점만 고른다

API는 `since`를 주면 `t`가 그 값보다 큰 점만, 주지 않으면 그 끝점이 주는 점을 모두 답해야 하며 `t`는 잰 노드 벽시계의 유닉스 밀리초 그대로여야 한다(SHALL).

#### Scenario: 경계의 점

- **GIVEN** 노드의 점이 `t` 1000과 2000이다
- **WHEN** `GET /metrics/nodes?since=1000`을 부른다
- **THEN** `t`가 2000인 점만 온다

#### Scenario: 새 점이 없다

- **WHEN** 마지막 점의 `t`를 `since`로 준다
- **THEN** 200이고 그 노드의 `samples`는 빈 배열이다

### Requirement: 틀린 조건은 400으로 거절한다

API는 지표 읽기의 `since`가 정수가 아니거나, 모르는 쿼리가 붙었거나, `GET /metrics/vms`의 `limit`이 1~100 밖이거나 `sort`가 정해진 값이 아니거나 `vms`가 200개를 넘으면
400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 노드와 VM 지표

- **WHEN** `GET /metrics/nodes?since=yesterday`, `GET /nodes/node1/metrics?since=1.5`, `GET /metrics/nodes?until=5`를 부른다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: VM 사용 목록

- **WHEN** `limit=0`, `limit=101`, `sort=size`, 쉼표로 나눈 이름 201개를 준 `vms`로 `GET /metrics/vms`를 부른다
- **THEN** 모두 400 `invalid_request`다

### Requirement: 지표는 그 대상을 읽을 수 있는 사람만 본다

API는 `GET /metrics/nodes`에 루트의 `cluster.read`를, `GET /nodes/{key}/metrics`에 그 노드의 읽기 권한을, `GET /vms/{key}/metrics`에 그 VM의 읽기 권한을 요구해야 한다(SHALL).

#### Scenario: 폴더 하나만 받은 사용자

- **GIVEN** 사용자가 폴더 `a`의 권한만 있고 VM `b1`은 다른 폴더에 있다
- **WHEN** `GET /metrics/nodes`, `GET /nodes/{key}/metrics`, `GET /vms/b1/metrics`를 부른다
- **THEN** 차례로 403, 404, 404다

#### Scenario: 전역 역할 viewer

- **WHEN** 역할이 `viewer`인 사용자가 `GET /metrics/nodes`와 `GET /nodes/node1/metrics`를 부른다
- **THEN** 둘 다 200이다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 `GET /metrics/nodes`나 `GET /metrics/vms`를 부른다
- **THEN** 401이다

### Requirement: VM 사용 목록은 읽을 수 있는 VM만 센다

API는 `GET /metrics/vms`의 줄과 `total`에 부른 사람이 읽을 수 있는 VM만 넣고, `vms`에 적은 이름이나 id 가운데 없거나 읽을 수 없는 것은 오류 없이 빼야 한다(SHALL).

#### Scenario: 남의 VM을 이름으로 고른다

- **GIVEN** 사용자가 `mine`이 있는 폴더만 읽을 수 있고 `theirs`는 볼 수 없다
- **WHEN** `GET /metrics/vms?vms=theirs,mine`을 부른다
- **THEN** 200이고 줄은 `mine` 하나다

#### Scenario: 볼 수 있는 VM이 없다

- **GIVEN** 역할이 `none`이고 받은 권한이 없는 사용자다
- **WHEN** `GET /metrics/vms`를 부른다
- **THEN** 403이 아니라 200이고 `vms`는 비었으며 `total`은 0이다

#### Scenario: 빈 `vms`

- **WHEN** 관리자가 `GET /metrics/vms?vms=`를 부른다
- **THEN** 모든 VM이 아니라 빈 목록이 오고 `total`은 0이다

### Requirement: VM 사용 목록은 할당과 최근 10분의 사용을 함께 준다

API는 `GET /metrics/vms`의 줄마다 스펙에서 읽은 할당(`vcpus`, `memory_mib`, 디스크 볼륨 크기의 합 `disk_bytes`)과 VM이 도는 노드 하나에서 읽은 점을 끝에서 120개까지
담아야 한다(SHALL).

#### Scenario: 꺼진 VM의 할당

- **GIVEN** 꺼진 VM `db`가 2소켓 × 2코어, 메모리 2048 MiB, 볼륨 10 GiB와 5 GiB다
- **WHEN** `GET /metrics/vms`를 부른다
- **THEN** `db`의 `alloc`은 `vcpus` 4, `memory_mib` 2048, `disk_bytes` 16106127360이다

#### Scenario: 도는 노드에만 묻는다

- **GIVEN** VM `web`이 `node2`에서 돌고 `node1`의 메모리에도 그 VM의 점이 있다
- **WHEN** `node1`에 `GET /metrics/vms`를 부른다
- **THEN** `web`의 `samples`에는 `node2`가 잰 점만 있다(옮기기 전 노드의 점은 `GET /vms/{key}/metrics`가 준다)

#### Scenario: 찾지 못한 볼륨

- **WHEN** 디스크가 가리키는 볼륨이 클러스터에 없다
- **THEN** 그 디스크는 `disk_bytes`에 0으로 센다

### Requirement: 사용을 읽지 못한 VM은 까닭을 `usage`로 알린다

API는 `GET /metrics/vms`의 줄마다 `usage`를 읽었으면 `ok`, QEMU가 없는 단계면 `stopped`, 도는 노드가 꺼진 것으로 기록된 다른 노드이거나 답하지 않거나 멤버가 아니면
`unavailable`, 그 노드가 이 읽기를 모르면 `unsupported`로 적고 `ok`가 아니면 `samples`를 비워야 한다(SHALL).

#### Scenario: 노드마다 다른 까닭

- **GIVEN** `off`는 꺼졌고 `web`은 노드 사이 서버가 멈춘 `node2`에서 돈다
- **WHEN** 관리자가 `GET /metrics/vms`를 부른다
- **THEN** 200이고 `off`는 `stopped`, `web`은 `unavailable`이며 `unreachable`은 `["node2"]`다

#### Scenario: 켜지거나 꺼지는 중인 VM

- **GIVEN** VM의 `phase`가 `starting`, `stopping`, `migrating` 가운데 하나이고 상태에 노드가 있다
- **WHEN** `GET /metrics/vms`를 부른다
- **THEN** 도는 VM처럼 그 노드에 묻고 `ok`로 답하며, 아직 잰 점이 없으면 `samples`만 빈다

### Requirement: VM 여럿 읽기는 `vm-metrics-list`를 알린 노드에만 묻는다

API는 VM 사용 목록을 모을 때 기능 `vm-metrics-list`를 알리지 않은 다른 노드에는 묻지 않고 그 노드의 VM을 `unsupported`로 담으며, 루트의 `cluster.read`가 있는 사용자에게는 그
노드의 이름을 `unsupported`에 담아야 한다(SHALL).

#### Scenario: 섞인 판의 클러스터

- **GIVEN** `node2`가 `vm-metrics-list`를 알리지 않고 VM `web`이 거기서 돈다
- **WHEN** 관리자가 `node1`에 `GET /metrics/vms`를 부른다
- **THEN** 409가 아니라 200이고 `web`의 `usage`는 `unsupported`, `unsupported`는 `["node2"]`다

### Requirement: 값 정렬은 가장 최근 점으로 매기고 자른 뒤에도 전체 수를 준다

API는 `GET /metrics/vms`를 `sort`(`name` 기본, `cpu`, `memory`, `disk_io`, `network`)로 줄 세워 `limit`(기본 25)개까지 주되, 값 정렬은 `since`와 상관없이 VM마다 마지막 점으로 큰 것부터
매기고 값이 없는 VM은 뒤에 이름 순으로 두며 `total`에는 자르기 전 수를 담아야 한다(SHALL).

#### Scenario: 값으로 자른다

- **GIVEN** 도는 VM `a`, `b`, `c`의 마지막 CPU가 10, 90, 40이다
- **WHEN** `GET /metrics/vms?sort=cpu&limit=2`를 부른다
- **THEN** 줄은 `b`, `c`이고 `total`은 3이다

#### Scenario: `since`가 모든 점보다 뒤다

- **WHEN** 같은 VM들에 `sort=cpu&since=5000`을 주는데 점은 `t` 1000과 2000뿐이다
- **THEN** 줄은 `b`, `c`, `a` 차례 그대로이고 `samples`만 비어 있다

#### Scenario: 합으로 매기는 정렬

- **WHEN** `sort=network`로 부른다
- **THEN** 받기와 보내기의 합으로 매기고, 한쪽만 알면 모르는 쪽을 0으로 세며, 둘 다 모르는 VM은 뒤로 간다

### Requirement: `node stats`는 노드마다 마지막 점을 보인다

CLI `node stats`는 NODE도 범위도 없으면 `GET /metrics/nodes`의 노드마다 마지막 점을 이름과 함께 한 줄로 보이고, 점이 없는 칸은 `-`로, 읽지 못한 노드는 표 뒤 stderr로 알려야 한다(SHALL).

#### Scenario: 점이 없는 노드와 닿지 않는 노드

- **GIVEN** `node-a`에는 점이 있고 `node-b`는 비었으며 `node-c`는 `unreachable`, `node-d`는 `unsupported`다
- **WHEN** `orbivisorctl node stats`를 부른다
- **THEN** 표에는 `node-a`의 마지막 점과 모두 `-`인 `node-b`가 있다
- **AND** stderr에 `warning: no metrics from: node-c`와 `note: these nodes do not report metrics yet: node-d`가 나온다

#### Scenario: JSON 출력

- **WHEN** `orbivisorctl -o json node stats`를 부른다
- **THEN** 모든 점이 든 응답을 그대로 찍고 stderr에는 쓰지 않으며 노드 목록은 읽지 않는다

#### Scenario: NODE나 범위를 준다

- **WHEN** `node stats node1`이나 `node stats --range day`를 부른다
- **THEN** 마지막 점 대신 그 노드의 지난 1시간 기록 요약이나 클러스터의 하루 요약을 보인다

### Requirement: `vm stats`는 VM의 마지막 점을 보인다

CLI `vm stats`는 범위를 주지 않으면 `GET /vms/{key}/metrics`의 마지막 점 한 줄을 보이고, 점이 하나도 없으면 머리만 찍고 stderr에 까닭을 알려야 한다(SHALL).

#### Scenario: 점이 없는 VM

- **WHEN** 점이 없는 VM에 `orbivisorctl vm stats web`을 부른다
- **THEN** 표의 머리만 나오고 stderr에 `note: no metrics yet; the VM is off or started less than 10 seconds ago`가 나온다

#### Scenario: 범위를 준다

- **WHEN** `orbivisorctl vm stats web --range week`를 부른다
- **THEN** 마지막 점 대신 그 VM의 기록 요약을 보인다

#### Scenario: 답하지 못한 노드와 JSON 출력

- **GIVEN** 응답의 `unreachable`이 `["node-c"]`다
- **WHEN** `orbivisorctl vm stats web`을 부른다
- **THEN** 표 뒤 stderr에 `warning: no metrics from: node-c`가 나온다
- **AND** `-o json`이면 모든 점이 든 응답을 그대로 찍고 stderr에는 쓰지 않는다

### Requirement: `--watch`는 새 점만 다시 묻고 일시 오류를 견딘다

CLI는 `node stats`와 `vm stats`의 `--watch`에서 5초마다 받은 마지막 점을 `since`로 보내 다시 읽고, 지표 요청의 401·403·404가 아닌 오류는 stderr에 찍고 이어 가야 한다(SHALL).

#### Scenario: 노드마다 끝이 다르다

- **GIVEN** 첫 읽기의 마지막 `t`가 `id-a`는 1762387205000, `id-b`는 1762387210000이다
- **WHEN** 다음 회차가 돈다
- **THEN** `since=1762387205000`을 보내고, 새 점이 없는 노드는 전에 받은 마지막 점을 보인다

#### Scenario: 빠졌던 노드가 돌아온다

- **GIVEN** 두 회차 동안 응답에 없던 노드가 다시 나왔다
- **WHEN** 그다음 회차가 돈다
- **THEN** 그 한 번만 `since`를 보내지 않는다

#### Scenario: 점이 하나도 없는 노드가 있다

- **GIVEN** `node stats --watch`의 응답에 있는 노드 하나가 아직 점이 없다
- **WHEN** 다음 회차가 돈다
- **THEN** 그 노드에 점이 생길 때까지 `since` 없이 읽어 모든 노드의 남은 점을 받는다

#### Scenario: 일시 오류와 끝내는 오류

- **WHEN** 한 회차가 503으로 실패한다
- **THEN** stderr에 `error: …`를 찍고 다음 회차에 다시 읽으며, 404면 명령이 오류로 끝난다

#### Scenario: JSON과 범위

- **WHEN** `-o json node stats --watch`를 부른다
- **THEN** 회차마다 응답을 한 줄로 찍는다
- **AND** `--watch`를 `--range`와 함께 주면 인자 오류이고, NODE와 함께 주면 `--watch shows every node; leave out NODE`로 끝난다

### Requirement: `metrics vms`는 VM마다 할당과 마지막 사용을 한 줄로 보인다

CLI `metrics`의 하위 명령 `metrics vms`는 `--sort`·`--limit`·VM 이름을 `GET /metrics/vms`의 쿼리로 보내 할당과 마지막 점을 한 줄씩 보이고, 사용을 읽지 못한 VM은 상태 칸에 까닭을 붙이며,
잘렸으면 stderr에 알려야 한다(SHALL).

#### Scenario: 읽지 못한 VM과 잘린 목록

- **GIVEN** 응답의 줄이 셋이고 `total`이 5이며 `web`의 `usage`가 `unavailable`이다
- **WHEN** `orbivisorctl metrics vms db web --sort disk-io --limit 3`을 부른다
- **THEN** 보낸 쿼리는 `sort=disk_io&limit=3&vms=db%2Cweb`이고 `web`의 STATE는 `running (unavailable)`이다
- **AND** stderr에 `note: showing 3 of 5 VMs; use --limit or name the VMs`가 나온다
- **AND** 응답의 `unreachable`이 `["n2"]`면 stderr에 `warning: no metrics from: n2`도 나오고, `-o json`이면 응답을 그대로 찍고 stderr에는 쓰지 않는다

#### Scenario: 꺼진 VM과 합친 칸

- **GIVEN** `db`의 마지막 점은 디스크 읽기 1024·쓰기 512, 받기 `null`·보내기 2048바이트/초이고, `old`는 꺼졌다
- **WHEN** `orbivisorctl metrics vms`를 부른다
- **THEN** `db`의 DISK I/O는 `1.5KiB/s`, NET은 `2.0KiB/s`다
- **AND** `old`는 할당 칸만 값이 있고 CPU·MEM USED·DISK I/O·NET은 모두 `-`다

#### Scenario: `--limit`의 범위

- **WHEN** `--limit 0`이나 `--limit 101`을 준다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 25대 넘게 이름을 준다

- **WHEN** `--limit` 없이 VM 이름 30개를 준다
- **THEN** 서버의 기본 한도 25대만 보이고 stderr에 `showing 25 of 30 VMs`가 나온다

### Requirement: 웹은 접속한 노드가 `vm-metrics-list`를 알릴 때만 VM 사용을 묻는다

웹 화면은 접속한 노드가 기능 `vm-metrics-list`를 알리지 않으면 `GET /metrics/vms`를 부르지 않아야 한다(SHALL).

#### Scenario: 업그레이드가 남은 노드에 접속했다

- **GIVEN** 접속한 노드의 `status.features`에 `vm-metrics-list`가 없다
- **WHEN** 홈의 VM 사용량 카드를 연다
- **THEN** 요청을 보내지 않고 할당만 보이며 사용 칸에 노드를 업그레이드해야 한다고 적는다
- **AND** VM 목록에는 실시간 사용량 스위치와 사용 열이 없다

#### Scenario: 노드를 읽을 수 없는 사용자

- **GIVEN** 루트의 `cluster.read`가 없어 접속한 노드의 기능을 볼 수 없다
- **WHEN** VM 목록에서 실시간 사용량을 켠다
- **THEN** 아는 것으로 보고 `GET /metrics/vms`를 부른다

### Requirement: 웹 VM 목록은 켠 때만 보이는 VM의 사용을 묻는다

웹 VM 목록 화면은 사용자가 실시간 사용량을 켰거나 사용 열로 정렬한 때에만 사용 열을 보이고, 지금 쪽(50대)에 있는 `running` VM의 새 점만 5초마다 `GET /metrics/vms`로 물어야 한다(SHALL).

#### Scenario: 스위치

- **GIVEN** 스위치를 켠 적이 없는 사용자다
- **WHEN** VM 목록을 연다
- **THEN** 사용 열이 없고 `GET /metrics/vms`를 부르지 않는다
- **AND** 스위치를 켜면 사용 열이 생기고 다음에 열 때도 켜져 있으며, 사용 열로 정렬한 채 끄면 그 정렬도 지워 만든 시각 차례로 돌아간다

#### Scenario: 꺼진 VM이 섞인 쪽

- **GIVEN** 지금 쪽에 `running`인 `web`·`big`과 꺼진 `db`가 있고 스위치가 켜져 있다
- **WHEN** 사용을 묻는다
- **THEN** `vms`에는 `web`과 `big`의 id만 있고 `db`의 사용 칸은 `—`다
- **AND** `db`를 켜면 다음 회차부터 함께 묻고, 보이지 않는 탭에서는 묻지 않으며, `usage`가 `unavailable`이나 `unsupported`인 VM은 값 대신 까닭을 보인다

#### Scenario: 사용 열로 정렬한 주소로 연다

- **GIVEN** 스위치가 꺼져 있고 도는 VM이 `a`, `b`, `c`다
- **WHEN** `/vms?sort=-use_cpu`를 열고 `sort=cpu&limit=100`의 답이 `c`, `a` 차례로 온다
- **THEN** 사용 열이 보이고 줄은 순위에 든 `c`, `a` 다음에 순위 밖의 `b`다
- **AND** 순위는 5초가 아니라 1분마다 다시 받는다

### Requirement: 웹은 지난번에 읽힌 대상의 끝 시각 뒤만 다시 묻는다

홈과 VM 목록 화면은 이미 받은 대상의 새 점을 5초마다 물을 때 지난 답에서 읽힌 노드나 VM의 마지막 `t` 가운데 가장 이른 것을 `since`로 보내고, 답하지 못한 대상의 옛 시각은 셈에서 빼야 한다(SHALL).

#### Scenario: 노드 하나가 답을 멈췄다

- **GIVEN** 첫 답에서 `n1`의 끝은 10, `n2`의 끝은 5였고 둘째 답에는 `n1`(끝 20)만 있다
- **WHEN** 셋째로 묻는다
- **THEN** `since`는 5가 아니라 20이다

#### Scenario: 읽을 수 없는 VM이 섞인 쪽

- **GIVEN** 목록의 VM `u`는 `usage`가 `unsupported`이고 `a`는 1초 전 점까지 받았다
- **WHEN** 다시 묻는다
- **THEN** 두 VM을 한 번에 묻고 `since`는 `a`의 마지막 `t`다

#### Scenario: 처음 보거나 껐다 켠 VM

- **GIVEN** VM 목록에서 `a`는 1초 전 점까지 받았고, `b`는 처음 보거나 마지막 점이 5분보다 오래되었다
- **WHEN** 다시 묻는다
- **THEN** 요청을 둘로 나눠 `a`는 자기 마지막 `t`를, `b`는 지금에서 300,000 ms를 뺀 값을 `since`로 보낸다

#### Scenario: 홈의 VM 순위

- **GIVEN** 홈의 VM 사용량 카드가 `sort=cpu&limit=8`로 `b`(끝 1), `a`(끝 2)의 차례를 받았다
- **WHEN** 5초 뒤 다시 묻는다
- **THEN** `vms=b,a&limit=8&since=1`로 묻고 답의 차례와 상관없이 `b`, `a` 차례를 지킨다
- **AND** 순위를 받은 지 60초가 되면 `sort=cpu&limit=8`로 다시 매긴다

### Requirement: 웹의 VM 회수량

VM 메모리 화면은 표본의 압축·스왑·벌룬 값을 구별하여 보여야 한다(SHALL).

#### Scenario: 압축·스왑·벌룬을 따로 읽는다

- **WHEN** VM에 회수 표본이 있다
- **THEN** 압축·스왑·벌룬 중 양수인 값만 각 항목에 MiB로 표시한다. 되읽기 속도는 이 표시에서 제외한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드는 5초마다 재어 메모리에 1시간만 둔다 | `crates/orbivisord/src/metrics/sampler.rs::run_sampler` `crates/orbivisord/src/metrics/store.rs::prune` | `crates/orbivisord/src/metrics/sampler.rs::spawned_sampler_samples_every_five_seconds_until_shut_down` `crates/orbivisord/src/metrics/store.rs::series_keep_the_last_720_samples` `crates/orbivisord/src/metrics/store.rs::prune_drops_vm_series_older_than_an_hour` | 시험 |
| 실행 중이거나 일시정지된 VM만 잰다 | `crates/orbivisord/src/metrics/sampler.rs::sample_vms` | — | 코드 |
| 비율은 직전 측정과의 차이이고 기준만 잡는 측정은 점을 만들지 않는다 | `crates/orbivisord/src/metrics/sampler.rs::node_sample` `crates/orbivisord/src/metrics/sampler.rs::vm_sample` `crates/orbivisord/src/metrics/sampler.rs::rate` | `crates/orbivisord/src/metrics/sampler.rs::node_rates_start_on_the_second_tick` `crates/orbivisord/src/metrics/sampler.rs::vm_baseline_is_taken_again_when_the_pid_changes_or_a_counter_drops` | 시험 |
| 읽지 못한 값은 그 칸만 비운다 | `crates/orbivisord/src/metrics/sampler.rs::measure_vm` `crates/orbivisor-types/src/metrics.rs::VmSample` | `crates/orbivisord/src/metrics/sampler.rs::a_disk_stats_failure_nulls_only_the_disk_fields` `crates/orbivisord/src/metrics/sampler.rs::a_vm_without_a_spec_has_no_cpu_or_network` `crates/orbivisor-types/src/metrics.rs::missing_values_are_null` | 시험 |
| 늦게 답하는 하이퍼바이저가 다른 값을 흔들지 않는다 | `crates/orbivisord/src/metrics/sampler.rs::sample_vms` `crates/orbivisord/src/metrics/sampler.rs::read_vm` | `crates/orbivisord/src/metrics/sampler.rs::a_slow_list_does_not_use_up_the_vm_deadline` `crates/orbivisord/src/metrics/sampler.rs::a_slow_disk_stats_answer_does_not_skew_the_rates` `crates/orbivisord/src/metrics/sampler.rs::disk_rates_use_the_disk_answer_times` `crates/orbivisord/src/metrics/sampler.rs::vm_sample_time_is_taken_after_the_list` | 시험 |
| 노드 점은 실제 장치의 사용만 센다 | `crates/orbivisord/src/metrics/host.rs::LinuxProbe` `crates/orbivisord/src/metrics/host.rs::MacProbe` | `crates/orbivisord/src/metrics/host.rs::proc_stat_counts_busy_without_idle_and_iowait` `crates/orbivisord/src/metrics/host.rs::meminfo_uses_available_memory` `crates/orbivisord/src/metrics/host.rs::diskstats_counts_only_real_disks` `crates/orbivisord/src/metrics/host.rs::linux_probe_reads_a_proc_and_sys_tree` | 시험 |
| 노드 온도는 CPU·보드 센서의 최댓값이다 | `crates/orbivisord/src/hardware/sysfs.rs::read_hwmon` `crates/orbivisord/src/hardware/mod.rs::temp_max_c` `crates/orbivisord/src/metrics/sampler.rs::sample_node` | `crates/orbivisord/src/hardware/sysfs.rs::reads_hwmon_chips` `crates/orbivisord/src/hardware/mod.rs::a_bare_host_has_no_sources_and_no_errors` | 시험 (실기 미확인) |
| VM 점은 QEMU 프로세스와 게스트 기준의 장치 사용이다 | `crates/orbivisord/src/metrics/sampler.rs::vm_sample` `crates/orbivisor-types/src/metrics.rs::VmReclaimSample` `crates/orbivisord/src/metrics/sampler.rs::vm_sample` `crates/orbivisord/src/metrics/sampler.rs::nic_taps` `crates/orbivisord/src/metrics/sampler.rs::sample_vms` `crates/orbivisord/src/metrics/sampler.rs::measure_vm` | `crates/orbivisord/src/metrics/sampler.rs::vm_rates_start_on_the_second_tick` `crates/orbivisord/src/metrics/sampler.rs::user_mode_nics_are_left_out_of_the_network_rates` | 시험 |
| 인터페이스별 값은 마지막 점에만 있다 | `crates/orbivisord/src/metrics/sampler.rs::iface_samples` `crates/orbivisord/src/metrics/sampler.rs::physical_errors` `crates/orbivisord/src/metrics/store.rs::push_node` | `crates/orbivisord/src/metrics/store.rs::interface_samples_stay_only_on_the_last_point` `crates/orbivisord/src/metrics/sampler.rs::iface_targets_are_physical_bond_vlan_and_bridge` `crates/orbivisord/src/metrics/sampler.rs::iface_samples_are_deltas` `crates/orbivisord/src/metrics/sampler.rs::net_errors_count_ethernet_ports_only` | 시험 |
| 기다림 값은 실시간 점에만 싣는다 | `crates/orbivisord/src/metrics/sampler.rs::latency` `crates/orbivisord/src/metrics/host.rs::parse_disk_io_time` `crates/orbivisord/src/metrics/host.rs::run_delay_ns` `crates/orbivisor-types/src/metrics.rs::from_values` `web/src/charts/Pressure.tsx::NodePressure` `web/src/charts/Pressure.tsx::VmPressure` | `crates/orbivisord/src/metrics/sampler.rs::node_rates_start_on_the_second_tick` `crates/orbivisord/src/metrics/sampler.rs::vm_rates_start_on_the_second_tick` `web/src/charts/Pressure.test.tsx` | 시험 |
| 노드 목록은 위트니스를 뺀 멤버의 점을 이름 순으로 준다 | `crates/orbivisor-api/src/metrics.rs::list_node_metrics` `crates/orbivisor-api/src/metrics.rs::read_all` | `crates/orbivisor-api/tests/two_nodes.rs::node_metrics_are_sorted_by_name_and_witnesses_are_left_out` `crates/orbivisor-api/tests/metrics.rs::witness_and_non_member_nodes_are_not_read` | 시험 |
| 답하지 못한 노드는 이름으로 알리고 읽은 값은 준다 | `crates/orbivisor-api/src/metrics.rs::read_all` `crates/orbivisor-api/src/metrics.rs::read_node` `crates/orbivisor-api/src/metrics.rs::sort_out` `crates/orbivisor-peer/src/client.rs::read_metrics` | `crates/orbivisor-api/tests/two_nodes.rs::metrics_of_the_other_node_are_read_over_rpc` `crates/orbivisor-api/tests/two_nodes.rs::an_offline_node_is_unreachable_without_being_asked` `crates/orbivisor-api/tests/two_nodes.rs::a_node_without_metrics_is_unsupported_not_unreachable` | 시험 |
| 노드 하나를 읽지 못하면 까닭에 맞는 오류로 답한다 | `crates/orbivisor-api/src/metrics.rs::get_node_metrics` | `crates/orbivisor-api/tests/metrics.rs::witness_and_non_member_nodes_are_not_read` `crates/orbivisor-api/tests/metrics.rs::a_node_without_metrics_is_unsupported` `crates/orbivisor-api/tests/two_nodes.rs::an_offline_node_is_unreachable_without_being_asked` | 시험 |
| VM 하나의 점은 모든 노드에서 모아 시각 순으로 잇는다 | `crates/orbivisor-api/src/metrics.rs::get_vm_metrics` | `crates/orbivisor-api/tests/two_nodes.rs::metrics_of_the_other_node_are_read_over_rpc` | 시험 |
| `since`는 잰 노드의 시계로 그보다 뒤의 점만 고른다 | `crates/orbivisord/src/metrics/store.rs::read` `crates/orbivisor-api/src/metrics.rs::MetricsParams` | `crates/orbivisord/src/metrics/store.rs::read_returns_samples_after_since` `crates/orbivisor-api/tests/metrics.rs::a_viewer_reads_node_metrics` | 시험 |
| 틀린 조건은 400으로 거절한다 | `crates/orbivisor-api/src/metrics.rs::MetricsParams` `crates/orbivisor-api/src/metrics.rs::VmUsageParams` `crates/orbivisor-api/src/metrics.rs::list_vm_metrics` | `crates/orbivisor-api/tests/metrics.rs::bad_requests_and_missing_resources_are_rejected` `crates/orbivisor-api/tests/metrics.rs::vm_usage_lists_allocation_and_recent_usage` | 시험 |
| 지표는 그 대상을 읽을 수 있는 사람만 본다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/permissions.rs::metrics_follow_objects_and_the_root` `crates/orbivisor-api/tests/permissions.rs::every_list_shows_only_the_folders_of_a_folder_user` `crates/orbivisor-api/tests/permissions.rs::objects_out_of_view_are_404_and_missing_privileges_are_403` `crates/orbivisor-api/tests/metrics.rs::a_viewer_reads_node_metrics` | 시험 |
| VM 사용 목록은 읽을 수 있는 VM만 센다 | `crates/orbivisor-api/src/metrics.rs::list_vm_metrics` | `crates/orbivisor-api/tests/metrics.rs::vm_usage_shows_only_readable_vms` | 시험 |
| VM 사용 목록은 할당과 최근 10분의 사용을 함께 준다 | `crates/orbivisor-api/src/metrics.rs::usage_row` `crates/orbivisor-types/src/metrics.rs::VM_USAGE_POINTS` | `crates/orbivisor-api/tests/metrics.rs::vm_usage_lists_allocation_and_recent_usage` `crates/orbivisor-api/tests/two_nodes.rs::vm_usage_is_read_from_the_node_running_the_vm` `crates/orbivisord/src/metrics/store.rs::many_vms_are_read_at_once_with_the_last_points` | 시험 |
| 사용을 읽지 못한 VM은 까닭을 `usage`로 알린다 | `crates/orbivisor-api/src/metrics.rs::read_vm_usage` `crates/orbivisor-api/src/metrics.rs::has_qemu` | `crates/orbivisor-api/tests/metrics.rs::vm_usage_marks_vms_on_nodes_that_cannot_answer` `crates/orbivisor-api/tests/two_nodes.rs::vm_usage_is_read_from_the_node_running_the_vm` | 시험 |
| VM 여럿 읽기는 `vm-metrics-list`를 알린 노드에만 묻는다 | `crates/orbivisor-api/src/metrics.rs::read_vm_usage` `crates/orbivisor-types/src/node.rs::VM_METRICS_LIST` | `crates/orbivisor-api/tests/two_nodes.rs::vm_usage_is_read_from_the_node_running_the_vm` | 시험 |
| 값 정렬은 가장 최근 점으로 매기고 자른 뒤에도 전체 수를 준다 | `crates/orbivisor-api/src/metrics.rs::list_vm_metrics` `crates/orbivisor-types/src/metrics.rs::sort_vm_usage` | `crates/orbivisor-api/tests/metrics.rs::vm_usage_ranks_by_latest_value_regardless_of_since` `crates/orbivisor-types/src/metrics.rs::usage_sorts_by_the_last_value_then_name` | 시험 |
| `node stats`는 노드마다 마지막 점을 보인다 | `crates/orbivisorctl/src/cli.rs::node_stats_round` `crates/orbivisorctl/src/cli.rs::metrics_warnings` | `crates/orbivisorctl/src/cli.rs::node_stats_shows_the_last_sample_of_each_node` | 시험 |
| `vm stats`는 VM의 마지막 점을 보인다 | `crates/orbivisorctl/src/cli.rs::vm_stats_round` | `crates/orbivisorctl/src/cli.rs::vm_stats_shows_the_last_sample` | 시험 |
| `--watch`는 새 점만 다시 묻고 일시 오류를 견딘다 | `crates/orbivisorctl/src/cli.rs::node_stats_round` `crates/orbivisorctl/src/cli.rs::send_stats_request` | `crates/orbivisorctl/src/cli.rs::node_stats_watch_asks_only_for_new_samples` `crates/orbivisorctl/src/cli.rs::node_stats_watch_drops_since_once_after_a_missing_node_returns` `crates/orbivisorctl/src/cli.rs::stats_watch_survives_transient_errors` `crates/orbivisorctl/src/cli.rs::stats_json_watch_prints_one_line_per_round` | 시험 |
| `metrics vms`는 VM마다 할당과 마지막 사용을 한 줄로 보인다 | `crates/orbivisorctl/src/cli.rs::metrics_vms` `crates/orbivisorctl/src/cli.rs::metrics_vms_row` | `crates/orbivisorctl/src/cli.rs::metrics_vms_shows_allocation_and_the_last_sample` | 시험 |
| 웹은 접속한 노드가 `vm-metrics-list`를 알릴 때만 VM 사용을 묻는다 | `web/src/dashboard/usage.ts::useVmUsageSupport` `web/src/vms/VmListPage.tsx::VmListPage` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 웹 VM 목록은 켠 때만 보이는 VM의 사용을 묻는다 | `web/src/vms/VmListPage.tsx::VmListPage` `web/src/vms/listUsage.ts::useListUsage` `web/src/vms/listUsage.ts::useUsageRank` `web/src/vms/UsageCell.tsx::UsageCell` | `web/src/vms/VmListPage.test.tsx` | 시험 |
| 웹은 지난번에 읽힌 대상의 끝 시각 뒤만 다시 묻는다 | `web/src/dashboard/usage.ts::fetchNodeLive` `web/src/dashboard/usage.ts::fetchVmUsage` `web/src/vms/listUsage.ts::fetchListUsage` | `web/src/dashboard/usage.test.ts` `web/src/vms/listUsage.test.ts` | 시험 |
| 웹의 VM 회수량 | `web/src/charts/Pressure.tsx::VmPressure` `web/src/charts/Pressure.tsx::PressureLine` | `web/src/charts/Pressure.test.tsx` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-11-monitoring-ui-design.md` §3~§6과 계획 44가 측정기, 메모리 1시간, 노드 사이 읽기, 세 끝점, 기능 `metrics`, CLI `node stats`·`vm stats`를
  넣었다. 계획 60(설계 `docs/superpowers/specs/2026-11-18-dashboard-metrics-notifications-design.md`)이 기록 파일을 더하면서 재시작 뒤 1시간을 되살리고 CLI에 범위 인자를 붙였다. 계획 75가
  인터페이스별 값, 계획 82가 `temp_max_c`와 `net_errors`, 계획 111-3(설계 `docs/superpowers/specs/2026-12-16-plan111-tech-debt.md`)이
  기다림 값을 더했다. 계획 80(설계 `docs/superpowers/specs/2026-11-30-ui-renewal-design.md`)이 `GET /metrics/vms`, 기능 `vm-metrics-list`,
  CLI `metrics vms`와 웹의 실시간 사용 열을 더했다.
- **문서와 코드의 차이**:
  - 설계 `2026-11-11-monitoring-ui-design.md` §6 — 재시작하면 그 노드의 1시간이 빈다 — 기록을 켜 둔 노드는 기록 파일에서 되살린다(계획 60이 바꿨다).
  - `crates/orbivisor-types/src/metrics.rs`의 `VmUsageState::Stopped` 주석 — 꺼지는 중인 VM도 `stopped`다 — `phase`가 `stopping`이면 도는 VM처럼 노드에 묻고 `ok`로 답한다
    (`crates/orbivisor-api/src/metrics.rs::has_qemu`).
  - `docs/guide/cluster.md#측정` — 마지막 점 API로 세 끝점만 적는다 — `GET /metrics/vms`와 CLI `metrics vms`는 코드에만 있고 이 절에 없다(`docs/guide/web-ui.md`가 웹이 부르는 것으로만 적는다).
  - `docs/guide/cluster.md#측정` "마지막 점 API" — 노드 읽기는 모두 노드 읽기 권한이다 — `GET /metrics/nodes`는 루트 `cluster.read`이고 `GET /nodes/{key}/metrics`만 그 노드의 읽기 권한이라, 호스트
    폴더만 받은 사용자는 뒤의 것만 된다(`crates/orbivisor-api/src/authz_routes.rs::ROUTES`).
  - `docs/guide/web-ui.md` "실시간 사용량(VM 목록)" — 사용 열의 서버 순위는 `sort=cpu|memory|disk_io`다 — 네트워크 열은 `sort=network`로 묻는다(`web/src/vms/listUsage.ts::USAGE_SORT`).
  - `docs/guide/folders.md`의 노드 지표 권한은 대장 `D-537`에 있다.
- **실기 미확인의 근거**: `docs/guide/hardware.md` "한계" — 실험실은 VM이라 hwmon이 가짜다(`temp_max_c`에만 해당한다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 노드는 5초마다 재어 메모리에 1시간만 둔다: "기록을 끈 노드".
  - 읽지 못한 값은 그 칸만 비운다: "선택 칸"의 `temp_max_c`. 디스크 통계의 1초 초과(시험은 실패만 본다), `disk_latency_ms`가 빠지는 것, 다시 온 첫 측정이 기준만 잡는 것.
  - 늦게 답하는 하이퍼바이저가 다른 값을 흔들지 않는다: "마감을 넘긴 VM".
  - 노드 점은 실제 장치의 사용만 센다: "macOS 노드"의 `en` 장치 고르기(디스크가 없는 것은 macOS에서만 도는 `mac_probe_reads_this_host`가 본다).
  - VM 점은 QEMU 프로세스와 게스트 기준의 장치 사용이다: "사용자 모드 NIC"의 tap NIC가 하나도 없는 VM, "다시 켜야 적용되는 변경을 기다린다".
  - 노드 온도는 CPU·보드 센서의 최댓값이다: 수집기의 값을 노드 점에 싣는 것(시험은 수집기가 둔 값까지만 본다), "5초보다 드물게 읽는다", "온도를 모른다"의 읽기 실패와 macOS.
  - 기다림 값은 실시간 점에만 싣는다: "I/O가 없었다", "기록하지 않는 칸", "웹의 지금 값"의 다시 읽는 간격.
  - 답하지 못한 노드는 이름으로 알리고 읽은 값은 준다: 3초 제한, "접속한 노드가 꺼진 것으로 기록되어 있다", "지표를 모르는 노드"에서 기능 `metrics`를 보지 않는 것.
  - VM 하나의 점은 모든 노드에서 모아 시각 순으로 잇는다: 같은 시각의 점 둘, "꺼진 VM".
  - VM 사용 목록은 읽을 수 있는 VM만 센다: "빈 `vms`".
  - VM 사용 목록은 할당과 최근 10분의 사용을 함께 준다: "찾지 못한 볼륨". 120개라는 수는 시험이 직접 보지 않는다(끝에서 몇 개만 주는 것은 저장소 시험이 본다).
  - 사용을 읽지 못한 VM은 까닭을 `usage`로 알린다: "켜지거나 꺼지는 중인 VM".
  - `node stats`는 노드마다 마지막 점을 보인다: "NODE나 범위를 준다"(인자 풀기만 `parses_stats_commands`가 본다). `vm stats`의 "범위를 준다"도 같다.
  - `--watch`는 새 점만 다시 묻고 일시 오류를 견딘다: 5초 간격, "점이 하나도 없는 노드가 있다", NODE와 함께 준 `--watch`의 오류 글(`--range`와 함께 쓰지 못하는 것은 `parses_stats_commands`가 본다).
  - `metrics vms`는 VM마다 할당과 마지막 사용을 한 줄로 보인다: "25대 넘게 이름을 준다", "`--limit`의 범위", `-o json` 출력.
  - 웹은 접속한 노드가 `vm-metrics-list`를 알릴 때만 VM 사용을 묻는다: "노드를 읽을 수 없는 사용자", VM 목록에 스위치와 사용 열이 없는 것.
  - 웹 VM 목록은 켠 때만 보이는 VM의 사용을 묻는다: 한 쪽 50대, 5초와 1분의 간격, 보이지 않는 탭, 읽지 못한 VM의 까닭.
- **다루지 않는 것**:
  - 지표 기록 파일과 범위 조회, 다시 시작한 노드가 지난 1시간을 기록에서 되살리는 것과 기록을 끈 노드의 범위 조회, `node stats NODE`와 범위를 준 `node stats`·`vm stats`의 답 — `metrics-history`
  - 점을 밀어 주는 `GET /watch`의 `metrics` 구독과 기능 `metrics-stream` — `watch-stream`
  - Prometheus 글 꼴 — `prometheus`, 지표로 거는 경보 — `alert-rules`
  - 점의 전력·탄소 칸(`power_w`, `co2_rate` 들) — `energy`, GPU 칸(`gpus`) — `gpu-monitoring`, 센서마다의 값과 단계, 하드웨어 경보 — `hardware-health`
  - 게스트 안에서 에이전트가 잰 값 — `guest-agent`, VM 사용량 장부 — `usage-metering`
  - 측정한 값으로 만드는 노드 부하 요약과 그 신선도 — `placement-scoring`, 노드 목록의 사용 열 — `nodes`
  - 포트·본딩의 상태와 링크 경보 — `physical-network`, AI 도우미의 지표 도구 — `ai-tools`, 홈 화면의 배치 — `home-dashboard`, 자원 줄·VM별 사용량 — `home-usage`, 노드별 현황 — `home-nodes`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 노드를 볼 수 없는 사용자에게 노드 이름이 나간다. 지금 동작 — 루트 `cluster.read` 없이 VM 하나만 읽을 수 있는 사용자도 `GET /vms/{key}/metrics`에서 위트니스를 뺀 답하지 못한 모든
    노드의 이름을, `GET /metrics/vms`에서 돌려받은 줄의 VM이 도는 노드 가운데 답하지 못한 것의 이름을 `unreachable`·`unsupported`로 받는다. 의심하는 까닭 — `sees_node_names`의 주석은 VM 응답의
    노드마다 내용도 루트 `cluster.read`를 따른다고 하고 마이그레이션은 그렇게 한다. 대장 `Q-1428`이고 같은 종류의 드러남이 `Q-1480`(`alerts`)과 `Q-259`·`Q-542`에 있다. 앵커 —
    `crates/orbivisor-api/src/metrics.rs::get_vm_metrics`, `crates/orbivisor-api/src/metrics.rs::list_vm_metrics`, `crates/orbivisor-api/src/cpu.rs::sees_node_names`,
    `crates/orbivisor-api/src/vms.rs::migrate_vm`.
  - 결함 의심: macOS 노드의 CPU steal과 I/O 대기가 모름이 아니라 0으로 나온다. 지금 동작 — macOS의 측정은 두 누적값을 채우지 않아 늘 0이고, 노드 점은 그 차이로 `cpu_steal`·`cpu_iowait`를
    0.0으로 싣는다. 의심하는 까닭 — `docs/guide/cluster.md#측정`과 `NodeSample`의 주석, 웹 기다림 줄의 주석이 모두 macOS에는 칸이 없다고 하고, 재지 못한 값이 "기다림 없음"으로 보인다. 앵커 —
    `crates/orbivisord/src/metrics/sampler.rs::node_sample`, `crates/orbivisord/src/metrics/host.rs::MacProbe`.
  - 결함 의심: 값 정렬에서 잘린 VM의 노드가 답하지 못한 것을 알리지 않는다. 지금 동작 — `GET /metrics/vms`의 값 정렬은 먼저 도는 VM 모두의 마지막 점을 읽지만 그때 답하지 못한 노드의 이름은 버린다.
    그 노드의 VM은 값이 없어 뒤로 가고, `limit`에서 모두 잘리면 `unreachable`·`unsupported`가 비어 CLI의 경고와 홈 카드의 안내도 나오지 않는다. 의심하는 까닭 — 순위에서 빠진 VM이 있는데 상위
    목록이 온전해 보이고, 의도라고 적은 문서를 찾지 못했다(이름 정렬은 값과 상관없이 자르므로 해당하지 않는다). 앵커 — `crates/orbivisor-api/src/metrics.rs::list_vm_metrics`,
    `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`.
  - 결함 의심: 브라우저 시계가 노드보다 1분쯤 앞서면 웹의 "지금" 기다림 값과 포트 트래픽이 빈다. 지금 동작 — 두 화면은 브라우저 시각에서 60초를 뺀 값을 `since`로 보내므로, 앞선 정도가 55~60초를
    넘으면 그 뒤의 점이 없다. 의심하는 까닭 — 설계 `2026-11-11-monitoring-ui-design.md` §3.3·§3.6은 `since`가 노드 시계 기준이고 웹은 받은 마지막 `t`를 보낸다고 하며, VM 순위는 브라우저 시계가
    앞서도 무너지지 않게 고쳤다. 앵커 — `web/src/charts/Pressure.tsx::VmPressure`, `web/src/physical/api.ts::useNodeSample`.
  - 결함 의심: `node stats --watch`가 처음의 일시 오류에는 끝난다. 지금 동작 — 표로 볼 때는 첫 회차 앞에 `GET /nodes`로 이름을 읽는데, 이 요청이 503 같은 일시 오류로 실패하면 `--watch`여도 명령이
    끝난다. 의심하는 까닭 — 같은 명령의 `-o json`과 `vm stats --watch`는 첫 요청의 같은 오류를 stderr에 찍고 이어 간다. 앵커 — `crates/orbivisorctl/src/cli.rs::node_stats`,
    `crates/orbivisorctl/src/cli.rs::send_stats_request`.
  - 의문: 시계가 늦은 노드로 옮긴 VM의 새 점이 한동안 보이지 않는다. `vm stats`와 웹의 기다림 줄은 시각 순으로 합친 끝 점을 마지막 값으로 보고, `vm stats --watch`와 홈·VM 목록은 받은 마지막 `t`
    뒤의 점만 잇는다. 그래서 새 노드의 시계가 따라잡을 때까지 옛 노드의 점이 남는다. 같은 설계의 §3.5와 "벽시계 `t`의 한계"는 노드 사이 시계 차이를 그대로 두고 NTP를 전제하며 시계가 뒤로 가면 이어
    받기가 빈다고 적었지만, 옮긴 VM은 말하지 않는다. 앵커 — `crates/orbivisorctl/src/cli.rs::vm_stats_round`, `web/src/dashboard/usage.ts::mergeSamples`.
  - 구독한 대상이 볼 수 없는 곳으로 옮겨져도 지표가 이어지는 것은 대장 `Q-643`에 있다(이 스펙의 끝점은 부를 때마다 권한을 본다).
  - 의문: `phase`가 `running`인데 상태에 노드가 없는 VM은 `usage`가 `stopped`로 나온다. 실제로 그런 상태가 생기는지는 확인하지 못했다. 앵커 — `crates/orbivisor-api/src/metrics.rs::running_by_node`.
