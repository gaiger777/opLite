# 홈의 노드별 현황과 자세히 판

> 기준 main `6f633c4b` (2026-12-24) · 도메인 web · 계보 계획 75, 80, 82, 85, 86, 110, 147 · 안내서 `docs/guide/web-ui.md#홈과-첫-걸음`, `docs/guide/web-ui.md#운영자-대시보드`

## Purpose

홈(`/`)의 "노드별 현황"은 클러스터의 노드를 카드·표·인프라 맵 가운데 하나로 놓고, 노드마다 할당과 지금 사용, 문제와 물리 장애를 보인다. 노드·포트·VM·네트워크
레일을 고르거나 "클러스터 정보"를 누르면 자세히 판이 열려 CPU 스레드, 메모리, 풀, 네트워크 사슬과 장애가 닿는 곳을 그린다. 어느 노드를 먼저 살필지 정하려는
운영자가 쓴다. 이 칸은 루트 `cluster.read`가 있는 사용자의 홈에만 있고, `GET /capacity`가 409 `cluster_upgrading`이면 다른 위젯이 대신 들어간다(그 조건은 `home-dashboard`와
`capacity`가 정한다). 다른 까닭으로 용량을 읽지 못하면 칸은 남고 오류를 적는다.

## Requirements

### Requirement: 노드별 현황은 카드·표·맵 가운데 하나로 보인다

웹 홈은 사용자가 고른 보기를 사용자별로 기억해 그대로 열고, 고른 적이 없으면 노드가 13대 이상일 때 표로, 그보다 적으면 카드로 열며, 표가 들지 않는 폭에서는 표 대신
카드를 보여야 한다(SHALL).

#### Scenario: 노드가 13대다

- **GIVEN** 보기를 고른 적이 없고 `GET /capacity`에 노드가 13대 있다
- **WHEN** 홈을 연다
- **THEN** 표가 보이고 열은 노드, VM, CPU, 메모리, 디스크 I/O, 네트워크다

#### Scenario: 노드가 2대다

- **GIVEN** 보기를 고른 적이 없다
- **WHEN** 노드가 2대인 클러스터의 홈을 연다
- **THEN** 노드마다 카드가 있다

#### Scenario: 보기를 바꾼다

- **WHEN** 표에서 "카드"를 누른다
- **THEN** 카드로 바뀌고 브라우저 저장소의 `opl.<사용자>.home.nodesView`가 `cards`가 된다

#### Scenario: 맵을 고른다

- **WHEN** "맵"을 누른다
- **THEN** 같은 자리에 인프라 맵과, 큰 맵을 여는 `/?map=1` 링크가 있다

#### Scenario: 표를 골라 둔 사용자가 좁은 화면을 연다

- **GIVEN** 기억한 보기가 `table`이다
- **WHEN** 휴대폰 폭(767px 이하)이거나 이 칸의 폭이 40rem보다 좁은 창에서 홈을 연다
- **THEN** 카드가 보이고 보기 고르기에 "표"가 없다

#### Scenario: 용량을 읽지 못했다

- **GIVEN** `GET /capacity`의 답을 한 번도 받지 못했고 마지막 요청이 500으로 실패했다
- **WHEN** 홈을 연다
- **THEN** 칸의 제목은 남고 본문에 오류 글이 있다

#### Scenario: 노드가 하나도 없는 답

- **WHEN** `GET /capacity`의 `nodes`가 비어 있다
- **THEN** 본문에 "노드가 없습니다."라고 적는다

### Requirement: 노드가 많으면 살필 노드부터 앞의 몇 대만 보인다

웹 홈은 노드가 카드에서 6대, 표에서 12대를 넘으면 오프라인 노드, 문제가 있는 노드, 나머지의 차례로 그 수만큼만 보이고, "모두 보기"를 누르면 모든 노드를 이름
차례로 보여야 한다(SHALL).

#### Scenario: 표에 13대가 있고 하나가 꺼졌다

- **GIVEN** `node-00`부터 `node-12`까지 있고 `node-05`가 오프라인이다
- **WHEN** 표를 연다
- **THEN** 12줄이고 첫 줄은 `node-05`다

#### Scenario: 모두 펼쳤다가 접는다

- **GIVEN** 같은 표다
- **WHEN** 13대를 모두 보이는 단추를 누른다
- **THEN** 13줄이고 첫 줄은 `node-00`이다
- **AND** 다시 누르면 12줄로 돌아간다

#### Scenario: 카드가 7대다

- **WHEN** 노드 7대를 카드로 본다
- **THEN** 6장만 보이고 모두 보는 단추가 있다

### Requirement: 노드의 문제는 여섯 가지로 가린다

웹 홈은 노드마다 오프라인, 오버커밋, 90 %를 넘은 사용(CPU·메모리·로컬 풀), 준비 안 된 풀, 링크 장애, VM이 붙었는데 노드에 없는 네트워크를 문제로 세어야 한다(SHALL).

#### Scenario: 풀이 95 % 찼고 본딩의 포트 하나가 끊겼다

- **GIVEN** `node-a`의 공유 vCPU 오버커밋은 ×2, 메모리는 ×0.5다
- **WHEN** 문제를 가린다
- **THEN** 90 % 넘음과 링크 장애 둘이고 오버커밋은 없다

#### Scenario: 한도가 없는 클러스터의 오버커밋

- **GIVEN** `GET /capacity`의 노드에 `limits`가 없다
- **WHEN** 공유 vCPU가 ×4를 넘거나 메모리가 ×1을 넘는다
- **THEN** 오버커밋이 문제다

#### Scenario: 한도가 있는 클러스터의 오버커밋

- **GIVEN** 노드에 `limits`가 있다
- **WHEN** 공유 vCPU가 ×4.5인데 `over_cpu`와 `over_memory`가 거짓이다
- **THEN** 문제가 아니다
- **AND** 둘 가운데 하나라도 참이면 배수와 상관없이 문제다

#### Scenario: 같은 본딩의 구성 포트 둘이 끊겼다

- **WHEN** 한 본딩에 든 포트 둘의 장애가 `impact`에 있다
- **THEN** 링크 장애는 하나다

#### Scenario: 꺼진 노드에 마지막으로 본 장애가 있다

- **WHEN** 오프라인 노드의 물리 관계에 장애와 없는 네트워크가 남아 있다
- **THEN** 문제는 오프라인이고 링크 장애와 없는 네트워크는 세지 않는다

### Requirement: 표는 문제를 모두 적고 카드는 한 칩으로 줄인다

웹 홈은 노드 표에는 그 노드의 문제마다 칩을 하나씩, 카드에는 오프라인·유지보수·첫 문제의 차례로 가장 앞의 것 하나만 칩으로 보여야 한다(SHALL).

#### Scenario: 문제가 둘인 노드의 표

- **WHEN** 풀이 95 % 찼고 링크 장애가 하나인 `node-a`를 표로 본다
- **THEN** 이름 아래에 "90 % 넘음"과 "링크 장애 1"이 있다

#### Scenario: 문제가 둘인 노드의 카드

- **WHEN** 같은 노드를 카드로 본다
- **THEN** 칩은 "90 % 넘음 +1"이고 칩의 풍선 글에 두 문제가 모두 있다

#### Scenario: 유지보수 노드

- **WHEN** 유지보수 노드를 카드로 본다
- **THEN** 상태 칩은 "유지보수" 하나다
- **AND** 표에는 "유지보수"와 그 노드의 문제가 함께 있다

#### Scenario: 문제가 없는 노드

- **WHEN** 물리 관계를 읽었고 문제가 없다
- **THEN** 표는 "정상"이라 적고 카드에는 상태 칩이 없다

### Requirement: 노드의 이름 옆에 리더·VM 수·하드웨어 이상을 적는다

웹 홈은 노드 카드와 표에 `GET /cluster`의 리더 표시, 그 노드에서 QEMU가 떠 있는 VM의 수, 하드웨어 단계가 `warning` 이상일 때의 하드웨어 칩을 보여야 한다(SHALL).

#### Scenario: 리더이고 하드웨어가 위험하다

- **GIVEN** `node-a`가 리더이고 `status.hardware.overall`이 `critical`이며 `node-b`는 `ok`다
- **WHEN** 카드를 본다
- **THEN** `node-a`에 "리더"와 하드웨어 위험 칩이 있고 `node-b`에는 하드웨어 칩이 없다

#### Scenario: 여러 단계의 VM

- **GIVEN** `status.node`가 같은 VM이 실행 중, 정지 중, 옮기는 중, 실패로 하나씩 있다
- **WHEN** VM 수를 센다
- **THEN** 3이다

#### Scenario: 꺼졌거나 유지보수인 노드

- **WHEN** 노드가 오프라인이거나 유지보수다
- **THEN** 그 노드의 작은 차트를 흐리게 그린다

### Requirement: 노드마다 네 자원의 지금 사용과 지난 사용을 보인다

웹 홈은 노드마다 CPU 사용률, 메모리 사용률, 디스크 읽기와 쓰기의 합, 네트워크 받기와 보내기의 합을 작은 차트와 끝 값으로 보이고, 아는 점이 없으면 값을 "—"로 적어야
한다(SHALL).

#### Scenario: 1시간을 본다

- **GIVEN** 노드의 마지막 5초 점이 CPU 41 %, 메모리 5120/8192 MiB, 받기 2048 바이트/초, 보내기 1024 바이트/초다
- **WHEN** 카드를 본다
- **THEN** CPU는 41 %, 메모리는 63 %, 네트워크는 3 KiB/s이고 받기 2 KiB/s와 보내기 1 KiB/s를 따로도 적는다

#### Scenario: 하루를 본다

- **WHEN** 이 칸의 기간을 1일로 바꾼다
- **THEN** 노드마다 `GET /nodes/{key}/metrics/history?range=day&points=120`을 읽어 그린다

#### Scenario: 세로 눈금

- **WHEN** 카드를 본다
- **THEN** CPU와 메모리 차트의 꼭대기는 100 %이고 디스크 I/O와 네트워크의 꼭대기는 그 차트의 가장 큰 값의 1.1배다
- **AND** 표의 작은 차트에는 눈금 글이 없다

#### Scenario: 5초 점을 읽지 못했다

- **GIVEN** 기간이 1시간이고 카드나 표를 본다
- **WHEN** `GET /metrics/nodes`의 마지막 요청이 실패했다
- **THEN** "5초마다 갱신"이 있던 자리에 "갱신 멈춤"이 있다
- **AND** 맵 보기에는 그 글과 기간 고르기가 없다

### Requirement: 작은 차트는 모르는 구간을 비우고 시각대로 그린다

웹 홈의 작은 차트는 모르는 점에서 선을 끊고, 점을 시각에 비례한 자리에 놓으며, 점이 많으면 시각에 맞춘 묶음의 평균으로 줄여야 한다(SHALL).

#### Scenario: 모르는 점이 있다

- **WHEN** 값이 0, 50, 모름, 100이다
- **THEN** 앞의 둘과 뒤의 하나가 따로 그려진다

#### Scenario: 40분이 빠졌다

- **WHEN** 점이 0분, 10분, 20분, 60분에 있다
- **THEN** 가로 자리는 0, 16.7, 33.3, 100이다

#### Scenario: 1시간의 5초 점 720개

- **GIVEN** 점 사이의 간격이 모두 똑같이 5000 ms다
- **WHEN** 카드의 차트에 그린다
- **THEN** 121개 이하의 묶음이고, 새 점이 하나 와도 처음과 끝이 아닌 묶음의 값은 그대로다

#### Scenario: 차트를 가리킨다

- **WHEN** 작은 차트의 한 자리를 마우스로 가리킨다
- **THEN** 가로로 가장 가까운 점의 시각과 값이 나온다
- **AND** 그 점이 모르는 점이면 나오지 않는다

### Requirement: 카드의 시각 눈금은 기간에 맞는 간격으로 한 줄이다

웹 홈은 노드 카드의 네 차트 아래에 시각 눈금을 한 줄만 두고, 1시간은 15분, 1일은 6시간, 1주는 이틀, 1개월은 이레, 1년은 석 달 간격으로 브라우저 시간대에 맞춰
적어야 한다(SHALL).

#### Scenario: 1시간

- **WHEN** 창이 20:37부터 21:37까지다
- **THEN** 눈금은 `20:45`, `21:00`, `21:15`, `21:30`이다

#### Scenario: 1개월과 1년

- **WHEN** 창이 12월 2일에 끝난다
- **THEN** 1개월의 끝 눈금은 `12-02`이고 이레씩 앞으로 가며, 1년은 `2026-01`, `2026-04`처럼 해와 달이다

#### Scenario: 카드 한 장

- **WHEN** 카드를 본다
- **THEN** 시각 눈금 줄은 하나다

### Requirement: 노드의 할당은 그 노드에 속한 모든 VM을 센 숫자다

오버커밋 한도가 없는 노드에서 웹 홈은 꺼진 VM까지 센 vCPU와 메모리를 노드의 논리 CPU 수와 메모리에 견준 숫자로 적고, 넘으면 배수를 중립으로 붙여야 한다(SHALL).

#### Scenario: 만든 VM이 노드보다 많다

- **GIVEN** 논리 CPU 16개, 메모리 64 GiB인 노드의 `vcpus_defined`가 40, `defined_mib`가 49152다
- **WHEN** 카드를 본다
- **THEN** CPU는 "할당 40 / 16 vCPU ×2.5", 메모리는 "할당 48 GiB / 64 GiB"이고 막대는 없다

#### Scenario: 서버가 만든 VM의 수를 주지 않는다

- **GIVEN** `vcpus_defined`와 `defined_mib`가 없다
- **WHEN** 모든 VM을 볼 수 있는 사용자가 본다
- **THEN** `status.node`가 그 노드인 VM 목록에서 템플릿을 빼고 세어 적는다

#### Scenario: 볼 수 없는 VM이 있을 수 있다

- **GIVEN** 같은 답이고 사용자에게 모든 VM의 `system.read`가 없다
- **WHEN** 본다
- **THEN** 할당은 "—"이고 풍선 글이 까닭을 적는다

### Requirement: 한도가 있으면 할당 가능에 견주어 적는다

오버커밋 한도가 있는 노드에서 웹 홈은 켜기로 된 VM의 몫을 할당 가능에 견주어 적고, 물리 양과 배율을 덧붙이며, 서버가 넘쳤다고 하면 "초과"를 붙여야 한다(SHALL).

#### Scenario: 한도 안이다

- **GIVEN** `limits`가 물리 8 스레드에 배율 4, 할당 가능 32 vCPU, 켜기로 된 VM 3 vCPU, 만든 VM 전체(`vcpus_defined`) 40 vCPU다
- **WHEN** 카드를 본다
- **THEN** "할당 3 / 32 vCPU"와 물리 8 × 4배가 있고, 모두 켜면 넘는다는 만든 VM 전체 40 vCPU가 더 있다

#### Scenario: 노드에 정한 배율로 넘쳤다

- **GIVEN** `limits.source`가 `node`, `cpu_pct`가 800, 할당 가능 64 vCPU, 켜기로 된 VM 70 vCPU, `over_cpu`가 참이다
- **WHEN** 카드를 본다
- **THEN** "할당 70 / 64 vCPU"에 "초과"가 붙고 배율은 이 노드의 8배라고 적는다
- **AND** "초과"의 풍선 글은 새로 켜는 것만 막힌다고 적는다

#### Scenario: 호스트 예약이 있다

- **WHEN** `limits.host_reserve_mib`가 0보다 크다
- **THEN** 메모리의 덧붙임이 물리 메모리에서 호스트 예약을 뺀 식이다

### Requirement: 노드의 스토리지는 디스크마다 한 번 센다

웹 홈은 노드의 로컬 풀이 놓인 디스크마다 한 번 센 전체와 만든 디스크 크기의 합, VM 디스크의 실제 사용과 그 외를 적고, 공유 풀은 노드에 더하지 않고 표 아래에 따로
적어야 한다(SHALL).

#### Scenario: 디스크 하나를 풀 셋이 나눠 쓴다

- **GIVEN** 38.6 GiB 디스크에 풀 셋, 사용 6 GiB, 그 가운데 VM 디스크 1.2 GiB다
- **WHEN** 카드를 본다
- **THEN** 전체는 38.6 GiB(디스크 1개, 풀 3개 공유), VM 디스크 1.2 GiB, 그 외 4.8 GiB다
- **AND** `backups_shared`인 디스크가 있으면 백업이 VM 디스크와 같은 디스크에 있다고 적는다

#### Scenario: 서버가 볼륨의 실제 사용을 주지 않는다

- **GIVEN** 풀 하나가 전체 100 GiB, 할당 150 GiB, 사용 95 GiB이고 `volumes_used_bytes`가 없다
- **WHEN** 본다
- **THEN** 전체 100 GiB, 할당 150 GiB ×1.5, 사용 95 GiB를 적는다

#### Scenario: 할당 대비 사용

- **GIVEN** 할당이 150 GiB, 사용이 95 GiB다
- **WHEN** 스토리지 글에 마우스를 올린다
- **THEN** "할당 대비 사용: 63 %"가 나온다
- **AND** 사용이 할당보다 많으면 백분율 대신 "할당보다 많음"이다

#### Scenario: 공유 풀이 있다

- **WHEN** 노드 3대 가운데 2대에서 준비된 공유 풀 `ceph`가 있는 클러스터의 표를 본다
- **THEN** 표 아래에 `ceph`의 사용, 전체, 디스크 할당과 "노드 2/3"이 있다

#### Scenario: 로컬 풀이 없다

- **WHEN** 노드에 로컬 풀이 없다
- **THEN** 로컬 풀이 없다고 적는다

### Requirement: 장착한 메모리와 쓸 수 있는 메모리의 차이를 보인다

웹 홈은 노드가 알린 장착 메모리가 쓸 수 있는 메모리보다 클 때만 메모리 할당 옆 단추와 노드 판에 장착, kdump 예약, 커널·펌웨어의 몫을 보여야 한다(SHALL).

#### Scenario: 장착 17 GiB, 쓸 수 있는 16 GiB

- **GIVEN** `memory_installed_mib`가 17408, `memory_mib`가 16384, `memory_kdump_mib`가 320이다
- **WHEN** 카드의 단추를 누른다
- **THEN** 장착 17 GiB, kdump 예약 320 MiB, 커널·펌웨어 704 MiB이고 할당은 16 GiB에 대해 센다고 적는다
- **AND** 노드 판의 메모리 칸에도 같은 줄이 있다

#### Scenario: 장착 용량을 모른다

- **WHEN** `memory_installed_mib`가 없거나 쓸 수 있는 메모리와 같다
- **THEN** 단추가 없다

### Requirement: 휴대폰의 노드 카드는 접힌 한 줄로 시작한다

휴대폰 폭에서 웹 홈은 노드 카드를 이름과 상태, 리더 표시와 VM 수, CPU와 메모리의 지금 값만 있는 한 줄로 보이고, 누르면 네 자원을 펼쳐야 한다(SHALL).

#### Scenario: 카드를 펼친다

- **GIVEN** 휴대폰에서 `node-b`의 카드가 접혀 있다
- **WHEN** 펼치는 단추를 누른다
- **THEN** 네 자원의 줄이 나오고 CPU 줄에 할당이 있다

#### Scenario: 하드웨어가 위험한 노드

- **WHEN** 하드웨어 단계가 `critical`인 노드의 카드가 접혀 있다
- **THEN** 하드웨어 칩은 이름 줄 아래에 따로 있다

### Requirement: 물리 장애 배지는 지금의 장애를 접어 센다

웹 홈은 온라인 노드의 포트·본딩 장애와, VM이 붙었는데 노드에 없는 네트워크를 세어 "물리 장애 n"으로 보이고, 같은 본딩의 구성 포트 장애는 하나로 세며, 읽은 답에 장애가
없으면 배지를 두지 않아야 한다(SHALL).

#### Scenario: 본딩의 포트가 둘 다 나갔다

- **GIVEN** `bond0`의 `eno1`은 끊겼고 `eno2`는 사라졌다
- **WHEN** 장애를 센다
- **THEN** `bond0` 하나이고 무게는 끊김, 구성 포트로 `eno1`과 사라진 `eno2`가 남는다

#### Scenario: 노드에 없는 네트워크 하나에 VM이 셋이다

- **GIVEN** 온라인 노드의 `unreachable`에 `lan` 하나가 있고 그 `vms`가 3이다
- **WHEN** 다른 장애가 없다
- **THEN** 배지는 "물리 장애 1"이다

#### Scenario: 오프라인 노드의 장애

- **WHEN** 장애가 오프라인 노드에만 있다
- **THEN** 배지에는 세지 않는다

#### Scenario: 유지보수 노드의 장애

- **WHEN** 장애 가운데 하나가 유지보수 노드에 있다
- **THEN** 배지의 수에 들고 "유지보수 1"이 덧붙는다

### Requirement: 장애를 누르면 그 포트를 고른다

웹 홈은 배지를 누르면 첫 장애를, 장애 목록의 줄을 누르면 그 장애를 고르되, 본딩으로 접은 장애는 처음 끊긴 구성 포트를, 브리지나 없는 네트워크의 장애는 노드를 골라야
한다(SHALL).

#### Scenario: 본딩의 저하

- **GIVEN** `node-a`의 `eno1`이 끊겨 `bond0`이 저하다
- **WHEN** 맵 보기에서 배지를 누른다
- **THEN** `node-a`의 `eno1` 판이 열리고 맵의 초점은 `port:<노드 id>/eno1`이다

#### Scenario: 관리자가 내린 브리지

- **WHEN** 장애가 난 인터페이스의 종류가 `bridge`다
- **THEN** 그 노드가 골라진다

#### Scenario: 같은 장애를 다시 고른다

- **GIVEN** 맵 보기에서 배지를 눌러 연 판을 닫고 맵을 다른 곳으로 옮겼다
- **WHEN** 배지를 다시 누른다
- **THEN** 맵이 그 포트로 다시 맞춰진다

### Requirement: 자세히 판은 고른 것과 함께 열리고 닫힌다

웹 홈은 노드·포트·VM·레일을 고르거나 "클러스터 정보"를 누르면 자세히 판을 대화상자로, 휴대폰에서는 아래 서랍으로 열고, 닫으면 고른 것을 풀고 초점을 연 곳으로
돌려야 한다(SHALL).

#### Scenario: 클러스터 정보를 열고 닫는다

- **WHEN** "클러스터 정보"를 눌러 연 판을 Esc로 닫는다
- **THEN** 초점이 그 단추로 돌아간다

#### Scenario: 맵에서 고른 VM

- **GIVEN** 맵에서 VM `db`를 골라 판이 열렸다
- **WHEN** 판을 닫는다
- **THEN** 맵의 고름도 풀린다

#### Scenario: 휴대폰

- **WHEN** 휴대폰에서 노드 이름을 누른다
- **THEN** 판이 화면 아래에서 올라온다

### Requirement: 고른 것이 사라지면 클러스터 정보로 갈 길을 준다

웹 홈은 고른 VM·노드·레일이 자료에 없으면 없어졌다고 적고, 판을 닫지 않은 채 클러스터 정보로 바꾸는 단추를 주어야 한다(SHALL).

#### Scenario: 지워진 VM을 골랐다

- **GIVEN** 맵에서 고른 VM이 목록에 없다
- **WHEN** "클러스터 보기"를 누른다
- **THEN** 같은 판이 클러스터 정보로 바뀌고 맵의 고름은 풀린다

#### Scenario: VM 목록을 기다린다

- **WHEN** VM 목록을 아직 받지 못했다
- **THEN** 없어졌다고 하지 않고 불러오는 중이라고 적는다

### Requirement: 클러스터 정보는 멤버마다 Orbivisor의 상태를 적는다

웹 홈의 클러스터 정보는 `GET /cluster`로 클러스터 이름과 리더, 투표 멤버의 응답 수와 과반을 적고, 멤버마다 응답, 역할, 버전, HA 강제 차단 방식을 한 줄로 적어야
한다(SHALL).

#### Scenario: 투표 멤버 셋 가운데 위트니스가 답하지 않는다

- **GIVEN** 버전은 `node-a`와 `wit`가 0.9.0, `node-b`가 0.8.0이고 `node-b`의 `fencing`은 `null`이다
- **WHEN** 클러스터 정보를 연다
- **THEN** "투표 2/3 응답"과 "과반 유지"가 있다
- **AND** `node-b`의 버전에는 다르다는 표시가, 차단 방식에는 "꺼짐"이 있다
- **AND** `wit`는 응답 없음이고 역할에 위트니스가 있다

#### Scenario: 어느 버전이 다른 것인가

- **GIVEN** 가장 많은 멤버가 돌리는 버전이 둘이고 그 하나를 리더가 돌린다
- **WHEN** 버전을 견준다
- **THEN** 리더의 버전과 다른 멤버에 표시한다

#### Scenario: 노드 이름을 누른다

- **WHEN** `GET /capacity`에 있는 노드의 이름을 누른다
- **THEN** 판이 그 노드의 것으로 바뀐다

#### Scenario: 용량에 없는 멤버

- **WHEN** 멤버가 `GET /capacity`에 없다(위트니스)
- **THEN** 이름은 누를 수 없는 글이다

#### Scenario: 클러스터를 읽지 못했다

- **WHEN** `GET /cluster`를 한 번도 받지 못하고 실패했다
- **THEN** 상태 표 대신 오류 글이 있다
- **AND** 받은 뒤에 다시 읽다 실패하면 과반의 칩이 중립 색이 되고 "다시 읽지 못해 마지막 답을 보입니다."가 붙는다

#### Scenario: 과반을 잃고 리더가 없다

- **WHEN** 받은 답에서 투표 멤버 3대 가운데 1대만 답하고 `leader`가 없다
- **THEN** "리더 없음", "투표 1/3 응답", "× 과반 잃음"이 있다

### Requirement: 클러스터 정보의 장애 목록은 배지에서 뺀 것도 적는다

웹 홈의 클러스터 정보는 장애마다 무게와 노드·포트를 적고, 오프라인 노드의 장애에는 마지막으로 본 값이라고, 유지보수 노드의 장애에는 유지보수라고 덧붙여야 한다(SHALL).

#### Scenario: 본딩의 구성 포트가 끊겼다

- **WHEN** `node-a`의 `bond0`이 `eno1` 때문에 저하다
- **THEN** 줄은 `node-a`의 `bond0`이고 `eno1`이 끊겼다고 덧붙인다

#### Scenario: 오프라인인 유지보수 노드

- **WHEN** 오프라인이고 유지보수인 노드에 장애가 남아 있다
- **THEN** 배지에는 없지만 목록에는 있고 두 표시가 모두 붙는다

#### Scenario: 주소만 가진 포트

- **GIVEN** 클러스터 링크로 쓰는 `ens1f0`이 끊겼고 영향받는 VM이 0이다
- **WHEN** 목록을 본다
- **THEN** VM 수 대신 쓰임과 주소를 적는다

#### Scenario: 노드에 없는 네트워크에 VM이 붙어 있다

- **GIVEN** `node-a`의 `unreachable`에 `lan`이 있고 그 `vms`가 1이다
- **WHEN** 목록을 본다
- **THEN** 끊김 칩, `node-a`에 네트워크 `lan`이 없다는 글, VM 1개가 있다
- **AND** 그 글을 누르면 `node-a`의 판이 된다

#### Scenario: 네트워크의 수

- **GIVEN** 네트워크 3개 가운데 둘은 한 노드에서 저하이고, 하나는 `node-b`에 없을 뿐 다른 노드에서 정상이다
- **WHEN** 클러스터 정보를 본다
- **THEN** 목록 아래에 "네트워크 3개, 저하·끊긴 노드가 있는 것 2개."라고 적는다

### Requirement: 레일을 고르면 네트워크마다 노드의 상태를 적는다

웹 홈은 레일을 고르면 같은 운반자(브리지, physnet, underlay)를 쓰는 네트워크마다 노드와 그 상태를 적고, 노드를 누르면 그 노드의 판으로 가야 한다(SHALL).

#### Scenario: 브리지 vmbr0

- **GIVEN** `vmbr0` 위의 네트워크 `lan`이 `node-a`에서 저하, `node-b`에서 정상이다
- **WHEN** 맵에서 그 레일을 고른다
- **THEN** `lan` 아래에 `node-a` 저하, `node-b` 정상이 있다
- **AND** `node-b`를 누르면 판이 `node-b`의 것이 된다

#### Scenario: underlay를 쓰는 VXLAN 네트워크

- **GIVEN** VXLAN 네트워크 `overlay`가 `node-a`에서 정상이고 `node-b`에는 없다
- **WHEN** 그 레일을 고른다
- **THEN** 레일의 이름은 "underlay(VXLAN·Geneve)"이고 `overlay`의 종류를 VXLAN이라고 적는다
- **AND** `node-b`는 "없음"이다

#### Scenario: VLAN 네트워크

- **WHEN** 고른 레일의 네트워크에 VLAN 100이 있다
- **THEN** 종류 옆에 "VLAN 100"을 적는다

### Requirement: 노드 판은 네 칸이고 포트를 고르면 네트워크만 보인다

웹 홈은 노드를 고르면 CPU, 메모리, 스토리지, 네트워크 칸을 한 판에 보이고, 포트를 고르면 그 노드의 네트워크 칸만 그 포트를 강조해 보여야 한다(SHALL).

#### Scenario: 온라인 노드

- **WHEN** 표에서 `node-a`를 누른다
- **THEN** 네 칸이 있고 CPU와 메모리 칸에는 지난 1시간의 사용 차트가 있다
- **AND** 표에서 `node-a`의 줄이 지금 고른 줄로 표시된다

#### Scenario: 포트

- **WHEN** `node-a`의 `eno1`을 고른다
- **THEN** 네트워크 칸만 있고 사슬도와 포트 표에서 `eno1`이 강조된다
- **AND** "노드 전체"를 누르면 네 칸이 된다

#### Scenario: 오프라인 노드의 네트워크

- **WHEN** 오프라인 노드를 고른다
- **THEN** 네트워크 칸은 오프라인이고 마지막으로 본 값이라고 적는다

#### Scenario: 옛 판 노드

- **WHEN** `GET /topology/physical`에서 그 노드의 `legacy`가 참이다
- **THEN** 네트워크 칸에 옛 판이라 일부 정보가 없다고 적는다

### Requirement: CPU 칸은 스레드마다 쓰임을 격자로 그린다

웹 홈의 노드 판은 논리 CPU마다 칸 하나를 예약·전용·공유로 나눠 그리고, 용량이 NUMA 노드를 주면 NUMA 노드마다 묶으며, 전용 칸에는 고정된 VM을 표시해야 한다(SHALL).

#### Scenario: NUMA 노드가 둘이다

- **GIVEN** 스레드 16개 가운데 0이 예약, 8-15가 전용이고 VM `db`가 8과 9에 고정됐다
- **WHEN** `node-a`의 판을 연다
- **THEN** 8칸씩 두 묶음이고 0은 예약, 1은 공유, 8은 `db`가 쓰는 전용이다

#### Scenario: NUMA를 모르는 노드

- **WHEN** 용량에 `numa`가 없는 8 스레드 노드를 연다
- **THEN** 한 묶음이고, 토폴로지의 집합도 없으면 8칸이 모두 공유다

#### Scenario: VM을 가리킨다

- **WHEN** VM 목록에서 `db`를 가리킨다
- **THEN** 8과 9만 밝아진다
- **AND** 고정되지 않은 VM을 가리키면 공유 칸이 모두 밝아진다

#### Scenario: VM이 많은 노드

- **WHEN** 그 노드에 QEMU가 떠 있는 VM이 8개를 넘는다
- **THEN** CPU 칸은 vCPU가 많은 8개만 적는다

#### Scenario: 공유 vCPU의 오버커밋

- **GIVEN** 공유 스레드가 7개이고 공유 vCPU가 14개다
- **WHEN** CPU 칸을 본다
- **THEN** "공유 vCPU 14개 / 용량 7 vCPU — 오버커밋 ×2.0"이라고 적는다

### Requirement: 메모리 칸은 NUMA의 묶임과 hugepages를 적는다

웹 홈의 노드 판은 NUMA 노드마다 묶인 메모리를, 전용 CPU가 있으면 잡힌 전용 CPU도 막대로 보이고, hugepages는 크기마다 쓴 수와 전체를 적어야 한다(SHALL).

#### Scenario: hugepages를 둔 노드

- **GIVEN** 2 MiB hugepages 1024개 가운데 128개를 쓴다
- **WHEN** 메모리 칸을 본다
- **THEN** `2M 128/1024`가 있고 NUMA 노드 1의 묶인 메모리 막대가 있다

#### Scenario: 메모리가 큰 VM

- **WHEN** 그 노드에 QEMU가 떠 있는 VM이 5개를 넘는다
- **THEN** 메모리가 큰 5개만 적는다

### Requirement: 할당이 호스트 예약까지 들어오면 경고한다

웹 홈의 노드 판은 서버가 호스트 예약을 주면 예약과 VM에 줄 수 있는 메모리를 적고, 자리 잡은 VM의 보통 메모리가 그 몫을 넘으면 경고해야 한다(SHALL).

#### Scenario: 예약을 넘었다

- **GIVEN** 노드 메모리 16384 MiB, hugepages 풀 1024 MiB, 이 노드에 정한 예약 2048 MiB다
- **AND** 자리 잡은 VM이 14000 MiB이고 그 가운데 512 MiB가 hugepages다
- **WHEN** 셈한다
- **THEN** VM에 줄 수 있는 메모리는 13312 MiB, 할당은 13488 MiB라 넘쳤다

#### Scenario: 예약이 자동이고 넘지 않았다

- **WHEN** 같은 노드의 예약이 자동 1843 MiB다
- **THEN** 줄 수 있는 메모리는 13517 MiB이고 경고가 없다

#### Scenario: 서버가 예약을 주지 않는다

- **WHEN** `host_reserve_mib`가 없다
- **THEN** 예약 줄과 경고가 없다

### Requirement: 스토리지 칸은 풀마다 준비와 할당·사용을 적는다

웹 홈의 노드 판은 로컬 풀과 공유 풀마다 준비 여부, 전체와 할당을 숫자로, 사용을 막대로 보이고, 할당을 전체로 나눈 씬 비율을 적어야 한다(SHALL).

#### Scenario: 할당이 전체를 넘은 풀

- **GIVEN** 로컬 풀 `fast`가 전체 100 GiB, 할당 150 GiB, 사용 95 GiB다
- **WHEN** 스토리지 칸을 본다
- **THEN** 할당은 중립 ×1.5이고 위험 표시가 없으며 씬 ×1.50이고, 막대는 사용 하나다

#### Scenario: 공유 풀

- **WHEN** 공유 풀이 노드 3대 가운데 2대에서 준비됐다
- **THEN** 준비됨과 "노드 2/3"을 적는다
- **AND** 준비된 노드가 하나도 없으면 준비 안 됨이다

#### Scenario: 한 디스크를 나눠 쓰는 풀

- **GIVEN** 38.6 GiB 디스크 하나에 로컬 풀 셋이 있다
- **WHEN** 스토리지 칸을 본다
- **THEN** 풀 셋이 디스크 하나를 나눠 쓴다는 줄에 그 디스크의 사용, 전체, VM 디스크의 사용이 있다
- **AND** 풀에 `data_bytes`가 있으면 그 풀의 줄에 "풀 자료"로 적는다

#### Scenario: 풀이 없다

- **WHEN** 노드에 로컬 풀이 없고 클러스터에 공유 풀도 없다
- **THEN** "풀이 없습니다."라고 적는다

### Requirement: 사슬도는 포트에서 네트워크까지 이어 그린다

웹 홈의 네트워크 칸은 물리 포트, 본딩, VLAN, 브리지, underlay, 네트워크를 왼쪽부터 열로 놓고 이어진 것끼리 선으로 이으며, 쓰지 않는 포트는 그리지 않고 수만 적어야
한다(SHALL).

#### Scenario: 본딩과 VLAN 위의 네트워크

- **GIVEN** `eno1`·`eno2`가 `bond0`에, `bond0`이 `vmbr0`과 `bond0.100`에, `bond0.100`이 `vmbr100`에 이어졌다
- **WHEN** 사슬도를 그린다
- **THEN** `vmbr0`은 `lan`에, `vmbr100`은 `tenant`에 이어지고 `eno4`는 쓰지 않는 포트 1개로만 적는다

#### Scenario: 이더넷이 아닌 장치

- **WHEN** 본딩의 구성 포트 종류가 `other`(dummy)다
- **THEN** 물리 포트의 열에 놓는다
- **AND** 종류와 역할이 모두 `other`인 장치(`ovs-system`)는 그리지 않는다

#### Scenario: underlay 주소의 인터페이스

- **WHEN** underlay 주소를 가진 인터페이스의 이름을 모른다
- **THEN** underlay는 정상이 아니라 "모름"이다
- **AND** 이름은 있는데 포트 목록에 없으면 끊김이다

#### Scenario: 네트워크의 덧말

- **WHEN** VLAN 100을 쓰는 네트워크 `tenant`와, `physnet1`의 SDN 공급자 네트워크가 그려진다
- **THEN** 앞의 칸에는 "VLAN 100", 뒤의 칸에는 "physnet physnet1"이 덧붙는다
- **AND** 이 노드에서 이어지는 것이 없는 네트워크는 칸이 없다

#### Scenario: 그릴 것이 없다

- **WHEN** 노드가 알린 업링크와 브리지, underlay가 없다
- **THEN** 그림 대신 이 노드가 알린 업링크·브리지가 없다고 적는다

### Requirement: 장애가 난 포트에서 닿는 곳을 모두 칠한다

웹 홈의 사슬도는 장애가 난 포트에서 네트워크 쪽으로 이어진 칸과 선에 그 장애의 무게를 표시하고, 두 장애가 닿으면 끊김을 앞세우며, 색과 함께 × 표시나 빗금과 글로도 알려야
한다(SHALL).

#### Scenario: 본딩의 포트 하나가 끊겼다

- **GIVEN** `eno1`의 장애가 본딩 `bond0`의 저하다
- **WHEN** 사슬도를 그린다
- **THEN** `eno1`, `bond0`, `bond0.100`, `vmbr0`, `vmbr100`, `lan`, `tenant`이 저하이고 `eno2`와 underlay 쪽은 그대로다
- **AND** `eno1`의 칸에는 ×가 있고 그림의 이름이 저하된 원소를 읽어 준다

#### Scenario: 끊김과 저하가 함께 닿는다

- **WHEN** `bond0`의 끊김이 더해진다
- **THEN** `lan`은 끊김이고 `eno1`은 저하 그대로다

### Requirement: 포트 표는 스위치·속도·지금 오류율을 적는다

웹 홈의 사슬도 아래 포트 표는 포트마다 상태와 속도, carrier 없음, LLDP 이웃, 마지막 표본의 받기·보내기와 초당 오류·버림을 적고, 기억한 가장 높은 속도보다 낮게 붙었으면
알려야 한다(SHALL).

#### Scenario: 오류가 느는 포트

- **GIVEN** 5초 표본에 `eno2`의 받기 오류가 3, 받기 2048 바이트/초, 보내기 1024 바이트/초다
- **WHEN** 포트 표를 본다
- **THEN** 받기 2 KiB/s, 보내기 1 KiB/s, 초당 오류 0.6이다

#### Scenario: 끊긴 포트

- **WHEN** `eno1`에 carrier가 없고 LLDP 이웃이 `tor-1`의 `Gi1/0/1`이다
- **THEN** 두 가지를 모두 적는다

#### Scenario: 속도가 낮아졌다

- **GIVEN** 노드가 25000 Mb/s로 붙었던 포트를 기억한다
- **WHEN** 지금 10000 Mb/s로 붙었다
- **THEN** 25G에서 10G로 낮아졌다고 적는다

#### Scenario: LLDP 이웃이 하나도 없다

- **WHEN** 이더넷 포트가 있는데 이웃을 알린 포트가 없다
- **THEN** 노드에 lldpd를 설치하라고 권한다

#### Scenario: 저하된 본딩의 줄

- **GIVEN** 802.3ad 본딩 `bond0`의 구성 포트 `eno2`가 `lacp_mismatch`이고 `bond0`에 주소가 있다
- **WHEN** 포트 표를 본다
- **THEN** `bond0`의 줄에 802.3ad, `eno2`의 LACP가 어긋났다는 글, 주소가 있다

#### Scenario: 표본이 없는 포트

- **WHEN** 노드가 오프라인이거나 마지막 표본에 그 포트가 없다
- **THEN** 트래픽은 "—"다
- **AND** 오프라인 노드에는 `GET /nodes/{key}/metrics`를 보내지 않는다

### Requirement: VM 판은 VM이 닿는 물리 자원의 길을 적는다

웹 홈은 VM을 고르면 미리 보기와 함께 vCPU가 고정된 CPU, 묶인 NUMA 노드와 hugepages, 디스크마다의 풀, NIC마다의 네트워크와 운반자와 물리 포트의 상태를 적어야
한다(SHALL).

#### Scenario: 고정된 VM

- **GIVEN** `db`가 CPU 8과 9, NUMA 1에 있고 디스크 `db-root`가 풀 `fast`에, NIC가 `tenant`에 있다
- **WHEN** `db`를 고른다
- **THEN** vCPU 2개가 8, 9에 고정됐고 `db-root`는 `fast`에 있다
- **AND** NIC 줄은 `tenant`, `vmbr100`, 끊긴 `eno1`과 정상인 `eno2`의 차례이고 저하라고 적는다

#### Scenario: 디스크의 볼륨

- **WHEN** 디스크가 둘인 VM의 판을 연다
- **THEN** 경로의 풀은 디스크마다 `GET /volumes/{key}`를 읽어 적는다

#### Scenario: 준비 안 된 풀과 없는 네트워크

- **GIVEN** VM의 디스크가 이 노드에서 준비 안 된 로컬 풀에 있고, NIC의 네트워크가 이 노드에 없다
- **WHEN** 그 VM을 고른다
- **THEN** 디스크 줄에 "(준비 안 됨)"이, NIC 줄에 "× 없음"이 붙는다
- **AND** 공유 풀은 준비된 노드가 하나라도 있으면 준비 안 됨이라고 적지 않는다

#### Scenario: 놓인 노드가 없는 VM

- **WHEN** `status.node`가 없는 VM을 고른다
- **THEN** 어느 노드에서도 돌지 않는다고 적는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드별 현황은 카드·표·맵 가운데 하나로 보인다 | `web/src/dashboard/NodesOverview.tsx::NodesOverview` `web/src/dashboard/NodesOverview.tsx::TABLE_FROM` `web/src/dashboard/useNarrow.ts::useNarrow` `web/src/dashboard/HomeMap.tsx::HomeMap` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 노드가 많으면 살필 노드부터 앞의 몇 대만 보인다 | `web/src/dashboard/NodesOverview.tsx::SHOW_FIRST` `web/src/dashboard/NodesOverview.tsx::attention` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 노드의 문제는 여섯 가지로 가린다 | `web/src/physical/capacity.ts::capacityRow` `web/src/physical/capacity.ts::HOT_PERCENT` `web/src/physical/capacity.ts::LEGACY_CPU_WARN_RATIO` | `web/src/physical/physical.test.ts` | 시험 |
| 표는 문제를 모두 적고 카드는 한 칩으로 줄인다 | `web/src/dashboard/NodesOverview.tsx::NodeStateChip` `web/src/dashboard/NodesOverview.tsx::Problems` | — | 코드 |
| 노드의 이름 옆에 리더·VM 수·하드웨어 이상을 적는다 | `web/src/dashboard/NodesOverview.tsx::NodeCard` `web/src/dashboard/NodesOverview.tsx::NodeRow` `web/src/dashboard/CapacityWidget.tsx::usage` `web/src/hardware/HardwareChip.tsx::HardwareChip` | `web/src/dashboard/Home.test.tsx` `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 노드마다 네 자원의 지금 사용과 지난 사용을 보인다 | `web/src/dashboard/NodesOverview.tsx::useTrend` `web/src/dashboard/NodesOverview.tsx::ResourceLine` `web/src/dashboard/usage.ts::nodeTrend` `web/src/dashboard/usage.ts::useNodeTrendHistory` `web/src/dashboard/Sparkline.tsx::Sparkline` `web/src/dashboard/ChartRange.tsx::RefreshNote` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/usage.test.ts` | 시험 |
| 작은 차트는 모르는 구간을 비우고 시각대로 그린다 | `web/src/dashboard/Sparkline.tsx::sparkPath` `web/src/dashboard/Sparkline.tsx::sparkXs` `web/src/dashboard/Sparkline.tsx::bucketize` `web/src/dashboard/Sparkline.tsx::Sparkline` | `web/src/dashboard/usage.test.ts` | 시험 |
| 카드의 시각 눈금은 기간에 맞는 간격으로 한 줄이다 | `web/src/dashboard/Sparkline.tsx::timeTicks` `web/src/dashboard/Sparkline.tsx::TimeAxis` | `web/src/dashboard/usage.test.ts` `web/src/dashboard/Home.test.tsx` | 시험 |
| 노드의 할당은 그 노드에 속한 모든 VM을 센 숫자다 | `web/src/dashboard/NodesOverview.tsx::useNodeFacts` `web/src/dashboard/ResourcesWidget.tsx::definedOf` `web/src/dashboard/MeterFacts.tsx::AllocValue` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 한도가 있으면 할당 가능에 견주어 적는다 | `web/src/dashboard/NodesOverview.tsx::useNodeFacts` `web/src/dashboard/MeterFacts.tsx::LimitValue` `web/src/dashboard/texts.ts::cpuLimitSub` `web/src/dashboard/texts.ts::memoryLimitSub` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/texts.test.ts` | 시험 (실기 미확인) |
| 노드의 스토리지는 디스크마다 한 번 센다 | `web/src/dashboard/NodesOverview.tsx::storageFacts` `web/src/dashboard/NodesOverview.tsx::NodeTable` `web/src/physical/disks.ts::nodeDisks` `web/src/physical/disks.ts::otherUsed` `web/src/dashboard/ResourcesWidget.tsx::fillText` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/NodesOverview.test.tsx` `web/src/dashboard/usage.test.ts` | 시험 |
| 장착한 메모리와 쓸 수 있는 메모리의 차이를 보인다 | `web/src/dashboard/MemoryInstalled.tsx::memoryBreakdown` `web/src/dashboard/MemoryInstalled.tsx::MemoryInstalled` `web/src/dashboard/NodeDetail.tsx::MemorySection` | `web/src/dashboard/MemoryInstalled.test.ts` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 휴대폰의 노드 카드는 접힌 한 줄로 시작한다 | `web/src/dashboard/NodesOverview.tsx::NodeCard` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 물리 장애 배지는 지금의 장애를 접어 센다 | `web/src/dashboard/NodesOverview.tsx::NodesOverview` `web/src/physical/chain.ts::faultList` | `web/src/physical/physical.test.ts` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 장애를 누르면 그 포트를 고른다 | `web/src/dashboard/pick.ts::pickFault` `web/src/dashboard/selection.ts::focusOf` `web/src/physical/chain.ts::faultList` `web/src/clusterMap/InfraMap.tsx::InfraMap` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 자세히 판은 고른 것과 함께 열리고 닫힌다 | `web/src/dashboard/NodesOverview.tsx::NodesOverview` `web/src/components/focusBack.ts::focusBack` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 고른 것이 사라지면 클러스터 정보로 갈 길을 준다 | `web/src/dashboard/DetailPanel.tsx::DetailPanel` `web/src/dashboard/NodesOverview.tsx::NodesOverview` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 클러스터 정보는 멤버마다 Orbivisor의 상태를 적는다 | `web/src/dashboard/DetailPanel.tsx::OrbivisorHealth` `web/src/dashboard/DetailPanel.tsx::commonVersion` `web/src/dashboard/HealthStrip.tsx::quorumOf` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 클러스터 정보의 장애 목록은 배지에서 뺀 것도 적는다 | `web/src/dashboard/DetailPanel.tsx::ClusterSummary` `web/src/physical/chain.ts::faultList` | — | 코드 |
| 레일을 고르면 네트워크마다 노드의 상태를 적는다 | `web/src/dashboard/DetailPanel.tsx::RailDetail` `web/src/dashboard/DetailPanel.tsx::DetailPanel` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 노드 판은 네 칸이고 포트를 고르면 네트워크만 보인다 | `web/src/dashboard/NodeDetail.tsx::NodeDetail` `web/src/dashboard/NodeDetail.tsx::NetworkSection` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| CPU 칸은 스레드마다 쓰임을 격자로 그린다 | `web/src/dashboard/NodeDetail.tsx::CpuSection` `web/src/physical/threads.ts::threadGroups` `web/src/physical/threads.ts::threadsOf` | `web/src/dashboard/NodesOverview.test.tsx` `web/src/physical/physical.test.ts` | 시험 |
| 메모리 칸은 NUMA의 묶임과 hugepages를 적는다 | `web/src/dashboard/NodeDetail.tsx::MemorySection` `web/src/dashboard/NodeDetail.tsx::hugepageText` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 할당이 호스트 예약까지 들어오면 경고한다 | `web/src/dashboard/NodeDetail.tsx::MemorySection` `web/src/dashboard/texts.ts::hostReserveFacts` | — | 코드 |
| 스토리지 칸은 풀마다 준비와 할당·사용을 적는다 | `web/src/dashboard/NodeDetail.tsx::StorageSection` `web/src/dashboard/NodeDetail.tsx::PoolBars` `web/src/dashboard/texts.ts::storageMeter` `web/src/physical/BackupsShared.tsx::BackupsShared` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 사슬도는 포트에서 네트워크까지 이어 그린다 | `web/src/physical/chain.ts::buildChain` `web/src/physical/chain.ts::CHAIN_COLUMNS` `web/src/dashboard/ChainDiagram.tsx::ChainDiagram` | `web/src/physical/physical.test.ts` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 장애가 난 포트에서 닿는 곳을 모두 칠한다 | `web/src/physical/chain.ts::markFaults` `web/src/dashboard/ChainDiagram.tsx::ChainDiagram` | `web/src/physical/physical.test.ts` `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| 포트 표는 스위치·속도·지금 오류율을 적는다 | `web/src/dashboard/ChainDiagram.tsx::ChainDiagram` `web/src/physical/portHealth.ts::portRates` `web/src/physical/portHealth.ts::speedDrop` `web/src/physical/api.ts::useNodeSample` | `web/src/dashboard/NodesOverview.test.tsx` `web/src/hardware/surfaces.test.tsx` | 시험 |
| VM 판은 VM이 닿는 물리 자원의 길을 적는다 | `web/src/dashboard/DetailPanel.tsx::VmDetail` `web/src/physical/vmPath.ts::vmPath` `web/src/physical/chain.ts::lowerPorts` | `web/src/dashboard/NodesOverview.test.tsx` `web/src/physical/physical.test.ts` | 시험 |

## 확인 메모

- **계보**: 계획 75(설계 `2026-11-26-operator-dashboard-design.md` §4.1)가 자세히 판, 사슬도, VM 경로, 물리 장애 배지와 할당 표를 만들었다. 계획 80(설계
  `2026-11-30-ui-renewal-design.md` §3)이 카드·표·맵과 13대 문턱을, 82가 하드웨어 칩과 포트의 오류율·속도 낮아짐을, 85가 대화상자의 크기를, 86이 한도와 "초과"를,
  110-6이 카드의 문제 칩을, 147이 호스트 예약을 더했다. 계획 번호 없이 들어온 것 — 대시보드 2차(할당은 숫자, 눈금 있는 차트), 디스크마다 한 번 세기, 장착 메모리,
  클러스터 정보를 Orbivisor 상태로 바꾼 것(`cbce0219`). 본딩 장애의 판정은 계획 75의 실험실 기록에 있다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` 운영자 대시보드 "노드별 할당·사용 표" — 열이 CPU·메모리·스토리지이고 막대로 할당과 사용을 보이며 머리로 정렬하고 "문제만"으로 거른다 — 열은 노드·VM·CPU·
    메모리·디스크 I/O·네트워크이고 할당은 숫자, 사용은 작은 차트이며 정렬과 거르기가 없다. 앵커 — `web/src/dashboard/NodesOverview.tsx::NodeTable`.
  - 같은 표와 "노드별 현황" — 행이나 카드를 누르면 그 노드의 판이 열린다 — 이름 단추만 연다. 앵커 — `web/src/dashboard/NodesOverview.tsx::NodeRow`,
    `web/src/dashboard/NodesOverview.tsx::NodeCard`.
  - 같은 문서 "자세히 팝업"의 "클러스터 정보" — CPU·메모리·스토리지 막대와 사용 기록 차트, 기간 고르기가 있다 — 없고 Orbivisor 상태 표가 있다. 앵커 —
    `web/src/dashboard/DetailPanel.tsx::ClusterSummary`.
  - 같은 문서 "자세히 팝업"의 "노드" — CPU 칸은 이 노드의 VM마다 적는다 — vCPU가 많은 8개만 적는다. 앵커 — `web/src/dashboard/NodeDetail.tsx::CpuSection`.
  - 같은 문서 "네트워크 사슬도" — 브리지·physnet·underlay가 한 열이다 — physnet은 칸이 아니라 네트워크 칸의 덧말이다. 앵커 — `web/src/physical/chain.ts::buildChain`.
  - 같은 문단과 `web/src/dashboard/DetailPanel.tsx::VmDetail`의 주석 — VM 판은 볼륨 목록 전체를 받지 않는다 — 같은 판의 미리 보기가 볼륨 목록을 읽는다. 앵커 —
    `web/src/vms/VmPeek.tsx::VmPeek`.
  - `web/src/dashboard/NodesOverview.tsx`의 머리와 `NodeRow`의 주석 — 할당은 고정 막대다 — 숫자다. 앵커 — `web/src/dashboard/NodesOverview.tsx::NodeRow`.
  - `web/src/dashboard/usage.ts::fetchNodeLive`의 주석 — 답하지 않은 노드는 카드가 따로 "닿지 않음"을 보인다 — 그런 표시가 없다. 앵커 — `web/src/dashboard/NodesOverview.tsx::NodeCard`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 노드별 현황은…: "용량을 읽지 못했다", "노드가 하나도 없는 답", 40rem보다 좁은 창(시험은 휴대폰만 본다), 좁은 화면의 보기 고르기에 "표"가 없는 것.
  - 노드가 많으면…: "카드가 7대다".
  - 노드의 문제는…: 없는 네트워크에 붙은 VM, 같은 본딩의 포트 둘을 문제 하나로 세는 것, 오프라인 노드에 남은 장애를 빼는 것(시험은 장애가 없는 오프라인 노드만 본다).
  - 노드의 이름 옆에…: "꺼졌거나 유지보수인 노드".
  - 노드마다 네 자원의…: 아는 점이 없을 때의 "—", 1.1배(시험은 꼭대기 글의 단위만 본다), "5초 점을 읽지 못했다"(`web/src/dashboard/ClusterDashboard.test.tsx`는
    "갱신 멈춤" 글만 본다).
  - 작은 차트는…: "차트를 가리킨다".
  - 노드의 할당은…: "볼 수 없는 VM이 있을 수 있다"(시험 `web/src/dashboard/ClusterDashboard.test.tsx`는 자원 카드만 본다), 템플릿을 빼는 것.
  - 노드의 스토리지는…: "로컬 풀이 없다".
  - 휴대폰의 노드 카드는…: "하드웨어가 위험한 노드".
  - 물리 장애 배지는…: 배지가 오프라인 노드의 것을 빼고 유지보수의 수를 덧붙이는 것(시험은 셈의 표시만 본다).
  - 장애를 누르면…: "관리자가 내린 브리지", "같은 장애를 다시 고른다".
  - 고른 것이 사라지면…: "VM 목록을 기다린다".
  - 클러스터 정보는 멤버마다…: "어느 버전이 다른 것인가", "노드 이름을 누른다"(시험은 단추가 있는지만 본다), "용량에 없는 멤버", "클러스터를 읽지 못했다", "과반을 잃고 리더가 없다".
  - 레일을 고르면…: "underlay를 쓰는 VXLAN 네트워크", "VLAN 네트워크".
  - 노드 판은…: "오프라인 노드의 네트워크", "옛 판 노드".
  - CPU 칸은…: "VM이 많은 노드". 메모리 칸은…: "메모리가 큰 VM"의 5개. 스토리지 칸은…: 공유 풀의 "준비됨"과 준비된 노드가 없는 공유 풀,
    "한 디스크를 나눠 쓰는 풀", "풀이 없다".
  - 사슬도는…: physnet의 덧말, "그릴 것이 없다".
  - 포트 표는…: "LLDP 이웃이 하나도 없다", "저하된 본딩의 줄", "표본이 없는 포트". VM 판은…: "준비 안 된 풀과 없는 네트워크", "놓인 노드가 없는 VM"(시험은 길의 셈만 본다).
- **근거가 `코드`인데 일부만 보는 시험이 있는 것**: 문제 칩은 표의 칩만(`web/src/dashboard/NodesOverview.test.tsx`), 장애 목록은 접은 줄과 사라진 포트의 글, 오프라인·유지보수
  표시가 붙는 셈만(`web/src/dashboard/NodesOverview.test.tsx`, `web/src/physical/physical.test.ts`), 호스트 예약은 셈만(`web/src/dashboard/texts.test.ts`) 단언하고 경고 글은 보지 않는다.
- **실기 미확인**: 한도가 있을 때의 화면은 계획 86의 실험실 확인이 남아 있다(대장 `U-1`). 실행 기록 `docs/superpowers/plans/2026-12-03-plan86-overcommit.md`의 실험실 확인 칸이 비어 있고,
  설계 §8의 둘째 단계가 배율을 저장하고 대시보드의 분모가 바뀌는 것을 보는 일이다.
- **다루지 않는 것**:
  - 용량의 셈, 자리 잡은 VM과 만든 VM, 디스크 묶기 — `capacity`, 한도와 배율 — `overcommit`, 호스트 예약의 값 — `host-reserve`, 노드의 장착 메모리 알리기 — `nodes`
  - 포트·본딩의 상태, 장애의 영향, 물리 관계를 읽지 못했을 때의 배지·판·표, 사라진 포트 "잊기" — `physical-network`, 링크 경보 카드 — `alert-defaults`
  - 하드웨어 단계 — `hardware-health`, 스레드 집합과 고정의 자료 — `node-topology`·`numa-pinning`, 5초 점과 `since` — `metrics`, 기록 — `metrics-history`
  - 인프라 맵 자체와 `/?map=1` 서랍이 열리는 조건 — `infra-map`, 맵의 포트 줄과 레일 그림 — `infra-map-layers`, `?focus=`와 Esc의 차례 — `infra-map-controls`, 상태 띠의 노드·쿼럼 타일 — `home-attention`, 이 칸이 끼고 빠지는 조건과 자리 — `home-dashboard`
  - 기간을 차트마다 기억하는 법, 갱신 간격의 글, VM별 사용량의 노드 머리 줄 — `home-usage`, 노드 상세 화면 — `nodes`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 물리 관계를 받지 못했거나 기다리는 동안에도 클러스터 정보가 "네트워크 0개, 저하·끊긴 노드가 있는 것 0개"라고 적는다. 의심하는 까닭 — 같은 판의 장애 목록은 모른다고
    적는다. 앵커 — `web/src/dashboard/DetailPanel.tsx::ClusterSummary`.
  - 결함 의심: 노드의 토폴로지를 읽지 못하거나 기다리는 동안 고정된 VM도 "공유 CPU 위", "NUMA 노드에 묶지 않음"으로 적는다. 의심하는 까닭 — 읽지 못한 것과 고정하지 않은 것을 가르지
    않는다. 앵커 — `web/src/dashboard/NodeDetail.tsx::CpuSection`, `web/src/dashboard/DetailPanel.tsx::VmDetail`.
  - 결함 의심: 지표에 답하지 않은 온라인 노드의 마지막 점을 1시간까지 지금 값으로 보인다. 의심하는 까닭 — `usage.ts`의 주석은 카드가 따로 알린다고 하고, 노드 목록은 이번에 답한
    노드에만 값을 보인다(`nodes`). 앵커 — `web/src/dashboard/NodesOverview.tsx::useTrend`, `web/src/dashboard/usage.ts::fetchNodeLive`.
  - 결함 의심: `GET /metrics/nodes`의 `nodes`가 비면 옛 점을 버리지 않고 그대로 보이면서 "5초마다 갱신"이라 한다. 의심하는 까닭 — 새 점이 하나도 오지 않았는데 요청이 200이라 멈춤을
    알리지 않는다. 물은 노드가 스스로 답하므로 위트니스에 물었고 다른 노드가 모두 답하지 않는 때다. 앵커 — `web/src/dashboard/usage.ts::fetchNodeLive`,
    `crates/orbivisor-api/src/metrics.rs::list_node_metrics`.
  - 결함 의심: `GET /cluster`를 다시 읽지 못해도 카드·표의 "리더"가 남고 알리지 않는다. 의심하는 까닭 — 홈의 머리와 상태 띠는 리더를 모른다고 하고(`home-attention`), 클러스터 정보에는
    마지막 답이라는 글이 함께 있다. 앵커 — `web/src/dashboard/NodesOverview.tsx::useLeader`.
  - 결함 의심: 5초 점의 간격이 몇 ms라도 흔들리면 새 점마다 1시간 차트의 모든 묶음이 다시 묶인다. 의심하는 까닭 — 묶음의 폭이 점의 평균 간격에서 나와 조금만 달라져도 시각의 경계가
    모두 옮겨 간다. 시험과 주석은 지난 묶음이 그대로라고 하지만 시험의 점은 간격이 똑같다. 앵커 — `web/src/dashboard/Sparkline.tsx::bucketize`,
    `crates/orbivisord/src/metrics/sampler.rs::now_ms`.
  - 결함 의심: 돌다 꺼진 VM의 판이 마지막으로 돈 노드의 경로를 지금 것처럼 그리고 vCPU는 "공유 CPU 위"라고 한다. 의심하는 까닭 — 꺼진 VM에도 `status.node`가 남는데 판은 단계를 보지
    않는다. 놓인 노드가 없을 때만 "어느 노드에서도 돌지 않습니다."다. 앵커 — `web/src/dashboard/DetailPanel.tsx::VmDetail`, `crates/orbivisor-types/src/capacity.rs::placed_node`.
  - 결함 의심: VM 목록을 읽지 못하거나 기다리는 동안 카드와 표가 "VM 0"이라고 적고, 용량에 `vcpus_defined`가 없는 옛 서버면 할당도 0이다. 의심하는 까닭 — 모르는 것과 없는 것을 가르지
    않는다. 앵커 — `web/src/dashboard/NodesOverview.tsx::NodesOverview`, `web/src/dashboard/NodesOverview.tsx::useNodeFacts`.
  - 결함 의심: 물리 관계를 읽지 못하거나 기다리는 동안 노드 판의 네트워크 칸이 "이 노드의 물리 네트워크 정보가 없습니다."라고 적는다. 의심하는 까닭 — 클러스터 정보는 같은 때에 모른다고
    하고 다시 시도하는 단추를 준다. 앵커 — `web/src/dashboard/NodeDetail.tsx::NodeDetail`.
  - 결함 의심: 사슬도의 브리지 칸은 VM의 수가 아니라 붙은 NIC의 수를 "VM n개"로 적는다. 의심하는 까닭 — 서버의 `vm_nics`는 NIC를 세므로 같은 브리지에 NIC 둘을 붙인 VM 하나가
    "VM 2개"가 된다. 앵커 — `web/src/physical/chain.ts::buildChain`, `web/src/dashboard/ChainDiagram.tsx::ChainDiagram`.
  - 의문: `GET /cluster`의 멤버가 비면 클러스터 정보는 "과반 잃음"이라 하고 상태 띠는 알 수 없다고 한다. 앵커 — `web/src/dashboard/DetailPanel.tsx::OrbivisorHealth`.
  - 의문: 물리 관계나 볼륨을 읽지 못하면 VM의 경로가 네트워크 이름과 "—"에서 끝나고 까닭을 적지 않는다. 앵커 — `web/src/dashboard/DetailPanel.tsx::VmDetail`.
  - 의문: 오프라인 노드의 판은 사용 기록을 묻지 않으면서 차트 자리를 읽는 중의 모양으로 두고, VM 목록을 읽지 못한 VM 판도 불러오는 중에 머문다. 앵커 —
    `web/src/dashboard/NodeDetail.tsx::NodeDetail`, `web/src/charts/MetricChart.tsx::MetricChart`.
  - 의문: 물리 관계를 기다리거나 읽지 못한 것을 표는 "링크 확인 중"과 "링크 상태 모름"으로 적는데 카드는 적지 않는다. 앵커 — `web/src/dashboard/NodesOverview.tsx::NodeStateChip`.
  - 의문: NUMA와 스레드 집합을 모르는 노드에 예약 스레드가 있으면 격자의 요약에서 예약과 공유의 합이 스레드 수를 넘는다. 앵커 — `web/src/dashboard/NodeDetail.tsx::CpuSection`.
  - 의문: 준비되지 않아 크기가 0이고 볼륨도 없는 로컬 풀만 있으면 스토리지는 "로컬 풀 없음"인데 문제는 "준비 안 된 풀 1"이다. 앵커 —
    `web/src/dashboard/NodesOverview.tsx::storageFacts`, `web/src/physical/capacity.ts::capacityRow`.
- **이웃의 대장 줄에 드는 것**(이 화면에서도 보이지만 여기서 따로 내지 않는다):
  - `home-usage`가 낸 대장 줄: 용량을 다시 읽지 못해도 옛 온라인 여부와 문제를 그대로 보이는 것, 1일 이상의 기록을 읽지 못해도 "1분마다 갱신"이라 하는 것, 한도가 있어도 제목 옆 ⓘ가 할당을
    있는 모든 VM이라고 하는 것.
  - 대장 `Q-582`: 카드의 VM 수와 사슬도 네트워크 칸의 VM 수는 볼 수 있는 VM만 센 것인데 그렇다고 적지 않는다. 장애 목록과 브리지 칸의 수는 서버가 모두 센 것이라 서로 다를 수 있다.
  - `node-topology`: `GET /nodes/{key}/topology`의 `vms`에 든 VM 이름이 스레드 칸의 풍선 글에 나온다. 목록은 볼 수 있는 VM만 적는다.
