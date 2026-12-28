# flow-collect

> 기준 main `6f633c4b` (2026-12-24) · 도메인 network · 계보 계획 89 · 안내서 `docs/guide/flows.md#어떻게-모으나`

## Purpose

노드가 관측 NIC의 새 연결을 기록하고, 읽고, 보관하는 부분이다. 막거나 통과시키는 자리(단순 NIC는 nftables, SDN NIC는 OVN ACL)가 새 연결마다 판정과
규칙을 담은 기록을 남기면, 그 노드의 수집기가 두 기록을 같은 꼴로 읽어 상대를 풀고 분 칸으로 묶은 뒤 노드의 파일 `flows.redb`에 시간 칸으로 더한다.
기록은 Raft에 두지 않으므로 노드를 잃으면 그 노드의 흐름도 잃는다.

## Requirements

### Requirement: 수집기는 방화벽이 있는 Linux 노드에서만 돈다

`orbivisord`는 위트니스가 아니고 nftables 방화벽이 있는 Linux 노드에서만 흐름 수집기를 띄우고, NFLOG 그룹에 붙지 못하면 경고를 남긴 채 수집기 없이 계속 돌아야 한다(SHALL).

#### Scenario: NFLOG 그룹에 붙지 못했다

- **WHEN** `[flows] nflog_group`의 그룹에 붙는 것이 실패한다
- **THEN** 로그에 `cannot bind the NFLOG group; flow collection is off on this node`가 남고 데몬은 계속 돈다
- **AND** OVN 로그도 읽지 않으므로 그 노드의 SDN NIC 흐름도 모이지 않는다

#### Scenario: 방화벽이 없는 노드

- **WHEN** 노드에 nftables 방화벽이 없다
- **THEN** 수집기를 띄우지 않고 SDN NIC의 기록도 읽지 않는다

#### Scenario: 수집기가 없는 노드의 지난 기록

- **GIVEN** 전에 모은 `flows.redb`가 있는 노드에서 수집기가 뜨지 않았다
- **WHEN** 다른 노드가 이 노드의 흐름을 묻는다
- **THEN** 파일에 남아 있는 시간 칸으로 답한다

### Requirement: 설정 `[flows]`는 시작할 때 범위를 본다

`orbivisord`는 설정 `[flows]`의 값이 범위를 벗어나거나 모르는 칸이 있으면 시작하지 않고, 적지 않은 칸은 기본값으로 채워야 한다(SHALL).

#### Scenario: 절이 없다

- **WHEN** 설정 파일에 `[flows]`가 없다
- **THEN** `nflog_group` 4211, `rate` 200, `burst` 100, `ovn_log` `/var/log/ovn/ovn-controller.log`, `retention_days` 30, `max_mib` 512다

#### Scenario: 범위를 벗어났다

- **WHEN** `nflog_group = 0`, `rate = 0`, `burst = 10001`, `retention_days = 91`, `max_mib = 8` 가운데 하나를 적는다
- **THEN** `flows.`으로 시작하는 오류로 거절한다
- **AND** 받는 범위는 `nflog_group` 1~65535, `rate`·`burst` 1~10,000, `retention_days` 1~90, `max_mib` 16~65,536이다

#### Scenario: 로그 경로가 상대 경로다

- **WHEN** `ovn_log = "ovn.log"`를 적는다
- **THEN** `flows.ovn_log must be an absolute path`로 거절한다

#### Scenario: 모르는 칸

- **WHEN** `[flows]`에 `nope = 1`을 적는다
- **THEN** 설정을 읽는 데 실패한다

### Requirement: 관측은 단순 NIC의 판정을 바꾸지 않는다

노드는 보안 그룹을 건 관측 단순 NIC의 규칙과 기본 판정 가운데 기록할 것마다 그 앞에 같은 맞춤의 새 연결 기록 줄을 두고, 판정 줄과 관측하지 않는 NIC의 규칙은 그대로 두어야 한다(SHALL).

#### Scenario: 규칙과 기본 판정

- **GIVEN** 들어오기 허용 tcp 22를 첫 규칙으로 가진 그룹을 건 NIC를 허용과 막힘 모두 관측한다
- **WHEN** 노드가 규칙을 넣는다
- **THEN** tcp 22의 허용 줄 앞에 접두사 `ov1:a:<그룹 id 끝 12자>.0 in`의 기록 줄이 있다
- **AND** 기본 들어오기 막기 앞에 `ov1:d:default-in in`, 기본 내보내기 앞에 `ov1:a:default-out out`의 기록 줄이 있다

#### Scenario: 막힘만 기록하는 관측

- **WHEN** 관측의 `log`가 `{"allowed": false, "denied": true}`다
- **THEN** 막는 규칙과 기본 들어오기 막기만 기록하고 `ov1:a:` 기록 줄은 없다

#### Scenario: 기록만 그룹의 규칙

- **WHEN** 관측 NIC에 기록만(`mode: audit`) 그룹이 걸려 있다
- **THEN** 막힐 뻔한 규칙마다 `ov1:w:` 기록 줄이 하나씩만 있다

#### Scenario: 없는 그룹이 낀 NIC

- **WHEN** 막힘을 기록하는 관측 NIC의 그룹 목록에 클러스터에 없는 이름이 있고, 나가는 새 연결이 어느 규칙에도 맞지 않는다
- **THEN** 끝의 나가기 막기 앞에서 `ov1:d:missing out`으로 기록된다

#### Scenario: 규칙에 닿기 전에 끝난 패킷

- **WHEN** 패킷이 MAC·보낸 주소 검사나 `ct state invalid`로 버려지거나, ARP·들어오는 이웃 찾기와 DHCP 응답·맺은 연결이라 규칙보다 먼저 통과한다
- **THEN** 기록되지 않으므로 흐름에도 막힌 수에도 나오지 않는다

#### Scenario: 관측하지 않는 NIC

- **WHEN** 같은 노드에 관측하는 NIC와 관측하지 않는 NIC가 있다
- **THEN** 관측하지 않는 NIC의 규칙 글은 관측이 없을 때와 바이트까지 같고 그 NIC의 기록은 없다

### Requirement: 그룹이 없는 관측 NIC는 거르지 않고 기록한다

노드와 리더는 보안 그룹이 없는 관측 NIC의 새 연결을 두 방향 모두 판정 `observe`로 기록하고, 관측 때문에 막는 판정을 더하지 않아야 한다(SHALL).

#### Scenario: 단순 NIC

- **WHEN** 그룹 없는 단순 NIC를 관측한다
- **THEN** 두 방향의 새 연결이 `ov1:o:observe out`과 `ov1:o:observe in`으로 기록된다
- **AND** 관측 때문에 막는 줄이 생기지 않는다
- **AND** 주소(`ips`)가 있는 NIC의 보낸 주소 검사는 기록 줄 앞에 그대로 있고, 거기서 버린 패킷은 기록되지 않는다

#### Scenario: SDN NIC

- **WHEN** 그룹 없는 SDN NIC를 관측한다
- **THEN** 그 포트가 관측만 하는 Port_Group에 들고, 두 방향의 `allow-related` ACL이 `ov1:o:observe`로 새 연결을 기록한다

#### Scenario: 막힘만 기록하는 관측

- **WHEN** 그룹 없는 NIC를 덮는 관측이 허용을 기록하지 않는다
- **THEN** 단순 NIC에는 기록 줄이, SDN NIC에는 Port_Group이 생기지 않는다

### Requirement: SDN NIC는 관측용 Port_Group의 ACL로 기록한다

리더는 관측하는 SDN NIC를 그룹 목록이 같아도 따로 된 Port_Group에 넣고 그 Port_Group의 ACL에만 기록을 켜야 한다(SHALL).

#### Scenario: 같은 그룹을 건 두 NIC 가운데 하나만 관측한다

- **GIVEN** VM `a`와 `c`의 SDN NIC에 같은 그룹 `web`이 걸려 있다
- **WHEN** `a`의 NIC만 관측한다
- **THEN** `a`의 포트는 다른 Port_Group으로 옮겨 가고, `c`의 포트와 Port_Group은 관측이 없을 때와 같다

#### Scenario: 허용 규칙

- **WHEN** 관측용 Port_Group에 들어오기 허용 tcp 80 규칙을 옮긴다
- **THEN** `ct.new && (…)`에 맞는 `allow-related` ACL이 `ov1:a:<그룹 id 끝 12자>.0`으로 기록한다
- **AND** 우선순위가 하나 낮은 기록 없는 짝이 있어 맺은 연결의 패킷은 기록하지 않고 통과시킨다
- **AND** DHCP 응답을 허용하는 우선순위 32767의 ACL에는 기록이 없다

#### Scenario: 막는 규칙

- **WHEN** 같은 Port_Group에 들어오기 막기 tcp 22 규칙이 있다
- **THEN** 짝 없이 ACL 하나가 `ov1:d:`로 기록하고 막는다

#### Scenario: 관측이 끝났다

- **WHEN** 그 NIC를 덮는 관측이 없어진다
- **THEN** 포트가 원래 Port_Group으로 돌아가고 관측용 Port_Group은 지워진다

### Requirement: 기록에는 상한이 있다

노드는 단순 NIC의 기록 줄마다 초당 `rate`개와 몰림 `burst`개까지만 기록하고, 리더는 SDN NIC의 기록 ACL에 초당 200개와 몰림 100개의 미터를 달아야 한다(SHALL).

#### Scenario: 상한을 넘은 새 연결

- **GIVEN** `rate = 1`, `burst = 1`이다
- **WHEN** 관측하는 단순 NIC로 짧은 연결 8개가 잇따라 온다
- **THEN** 연결은 모두 통과하고 NIC의 카운터는 8이지만 기록은 8보다 적다

#### Scenario: SDN NIC의 상한

- **WHEN** `[flows] rate = 50`인 노드가 있다
- **THEN** SDN NIC의 기록 상한은 그대로 초당 200개, 몰림 100개다(`opl_<태그>_flowlog`, `fair`)

#### Scenario: 미터가 아직 없다

- **WHEN** 미터 쓰기가 되지 않은 채 관측용 Port_Group을 쓰려 한다
- **THEN** 그 쓰기는 통째로 실패하고 상한 없는 기록은 생기지 않는다

#### Scenario: 마지막 관측이 끝났다

- **WHEN** 미터를 가리키는 ACL이 없어진 뒤 리더가 다음 차례에 맞춘다
- **THEN** 미터와 그 띠가 지워진다

### Requirement: SDN 에이전트는 ACL 기록이 로그 파일에 남게 한다

SDN 에이전트는 chassis로 설정된 노드에서 차례마다 `ovn-controller`의 `acl_log` 모듈을 파일 수준 info로 두고 로그 파일을 다시 열게 해야 한다(SHALL).

#### Scenario: 로그가 돌려졌다

- **GIVEN** logrotate가 `ovn-controller.log`를 옮겼지만 `ovn-controller`가 옛 파일에 계속 쓰고 있다
- **WHEN** 에이전트의 다음 차례가 온다
- **THEN** `ovn-appctl -t ovn-controller vlog/set acl_log:file:info` 뒤에 `vlog/reopen`을 불러 새 파일에 쓰게 한다

#### Scenario: 명령이 실패했다

- **WHEN** 두 명령 가운데 하나가 실패한다
- **THEN** 경고 `cannot set the OVN ACL log level`만 남기고 나머지 차례를 이어 간다

### Requirement: 기록은 기록한 NIC 쪽에서 본 흐름이다

수집기는 기록마다 기록한 NIC, 그 NIC에서 본 방향 `in`·`out`, 상대 주소, 프로토콜, 목적지 포트, 판정과 규칙을 읽어야 한다(SHALL).

#### Scenario: 같은 노드의 두 VM

- **GIVEN** 관측하는 VM A와 B가 한 브리지에 있다
- **WHEN** A가 B의 tcp 5432로 연결한다
- **THEN** A의 NIC에 `out`이고 상대가 B인 기록이, B의 NIC에 `in`이고 상대가 A인 기록이 남는다
- **AND** 두 기록의 포트는 모두 5432다

#### Scenario: SDN NIC

- **WHEN** OVN 로그의 `to-lport` 줄을 읽는다
- **THEN** 받는 MAC의 NIC에 `in`으로 남고, `from-lport` 줄은 보낸 MAC의 NIC에 `out`으로 남는다

#### Scenario: 포트가 없는 프로토콜

- **WHEN** ICMP 에코 요청이나 GRE 패킷이 기록된다
- **THEN** 포트 칸은 ICMP·ICMPv6이면 형(에코 요청은 ICMP 8, ICMPv6 128), GRE이면 0이다

#### Scenario: DCCP와 UDP-Lite

- **WHEN** 프로토콜 33이나 136의 새 연결이 기록된다
- **THEN** 단순 NIC의 기록에는 목적지 포트가 남고, SDN NIC의 기록은 포트 0이다

#### Scenario: 포트를 읽을 수 없다

- **WHEN** 단순 NIC의 기록이 첫 조각이 아닌 IP 조각이거나 L4 머리가 잘렸다
- **THEN** 포트 0으로 남는다

### Requirement: 페이로드와 보낸 포트는 남기지 않는다

수집기는 단순 NIC의 패킷에서 앞 128바이트만 받아 머리를 읽은 뒤 버리고, 분 칸과 시간 칸에 정해진 칸만 두어야 한다(SHALL).

#### Scenario: 남는 칸

- **WHEN** 연결 하나가 기록되어 `flows.redb`에 들어간다
- **THEN** 남는 것은 VM·NIC 순번·방향·상대 주소·프로토콜·목적지 포트·판정·규칙·연결 수·처음과 마지막 시각·풀린 상대·`sampled`·`folded`뿐이다
- **AND** 보낸 포트는 되풀이를 견줄 때만 메모리에서 쓰이고 칸에는 없다

#### Scenario: SDN NIC의 기록

- **WHEN** OVN 로그의 기록 줄을 읽는다
- **THEN** 줄에서 시각·꼬리표·방향·MAC·주소·프로토콜·포트만 꺼내고 나머지는 분 칸과 파일에 남기지 않는다
- **AND** 꼬리표가 우리 것인데 읽지 못한 줄은 `debug` 수준의 데몬 로그에 그 줄이 남는다

### Requirement: 읽을 수 없는 기록은 버리고 센다

수집기는 꼴이 깨졌거나 기록한 NIC를 알 수 없는 기록을 버리고, 온전한 OVN 줄의 MAC을 모르는 경우를 뺀 나머지를 노드 상태의 `parse_errors`(시작한 뒤의 합)에 더해야 한다(SHALL).

#### Scenario: NFLOG 기록

- **WHEN** 깨진 netlink 메시지, `ov1:` 꼴이 아닌 접두사, IP가 아닌 머리, VM NIC의 tap이 아닌 장치의 기록이 온다
- **THEN** 분 칸에 들지 않고 `parse_errors`가 하나씩 는다

#### Scenario: 깨진 OVN 줄

- **WHEN** 이름이 `ov<숫자>:`로 시작하는 `acl_log` 줄의 꼴이 깨졌거나 꼬리표·시각·방향·프로토콜·주소·MAC·포트·ICMP 형 가운데 하나를 읽을 수 없다
- **THEN** 그 줄을 버리고 `parse_errors`가 하나 는다
- **AND** 64 KiB를 넘는 줄은 누구의 줄이든 버리고 하나로 센다

#### Scenario: 남의 줄

- **WHEN** 64 KiB 안인 다른 모듈의 줄이나 이름이 `ov<숫자>:`로 시작하지 않는 ACL의 줄을 읽는다
- **THEN** 건너뛰고 `parse_errors`는 늘지 않는다

#### Scenario: OVN 줄의 MAC을 모른다

- **WHEN** 우리 꼬리표의 온전한 줄인데 기록한 MAC의 NIC가 클러스터에 없다
- **THEN** 그 줄을 버리지만 `parse_errors`에는 들지 않는다

### Requirement: OVN 로그는 새로 쓰인 줄만 읽는다

수집기는 `[flows] ovn_log`를 1초마다 이어 읽되 시작할 때 이미 있던 줄은 세지 않고, 파일이 새것으로 바뀌거나 그 자리에서 비워진 것을 알아채면 처음부터 읽어야 한다(SHALL).

#### Scenario: 데몬이 시작할 때 있던 파일

- **WHEN** 줄이 이미 있는 로그로 수집기가 처음 읽는다
- **THEN** 아무 줄도 읽지 않고 끝에서 시작하며, 그 뒤에 쓰인 줄부터 읽는다

#### Scenario: 시작한 뒤에 생긴 파일

- **WHEN** 처음 읽을 때 없던 파일이 나중에 생긴다
- **THEN** 그 파일을 처음부터 읽는다
- **AND** 파일이 없는 동안은 경고 없이 빈 채로 돈다

#### Scenario: 파일이 돌려졌다

- **WHEN** 로그가 옮겨지고 같은 이름의 새 파일이 생긴다
- **THEN** 그때까지 옛 파일에 쓰인 줄을 다 읽은 뒤 옛 파일을 놓고 새 파일을 처음부터 읽는다

#### Scenario: 그 자리에서 비워졌다

- **WHEN** 파일의 크기가 읽던 자리보다 작아진다
- **THEN** 처음부터 다시 읽는다

#### Scenario: 줄이 아직 끝나지 않았다

- **WHEN** 마지막 줄에 줄바꿈이 없다
- **THEN** 다음 차례에 줄이 끝난 뒤 한 줄로 읽는다

#### Scenario: 파일이 있는데 읽지 못한다

- **WHEN** 권한이 없는 것처럼 파일을 열거나 읽는 데 실패한다
- **THEN** 다시 읽힐 때까지 경고 `cannot read the OVN ACL log`를 한 번만 남기고 1초마다 다시 해 본다
- **AND** 단순 NIC의 기록은 계속 모은다

### Requirement: 같은 연결의 1초 안 되풀이는 하나로 센다

수집기는 NIC·방향·상대·프로토콜·보낸 포트·받는 포트·꼬리표가 모두 같은 기록이 처음 센 기록에서 1초 안에 다시 오면 세지 않아야 한다(SHALL).

#### Scenario: 다시 보낸 SYN

- **WHEN** 같은 연결의 기록이 0 ms와 508 ms에 온다
- **THEN** 연결 수는 1이다

#### Scenario: 1초가 지났다

- **WHEN** 같은 연결의 기록이 0 ms와 1,000 ms에 온다
- **THEN** 연결 수는 2다

#### Scenario: 막힌 연결을 되풀이해 시도한다

- **WHEN** 막힌 연결 하나의 재시도가 0 ms, 1,000 ms, 3,000 ms에 기록된다
- **THEN** 재시도마다 새 연결로 기록되므로 막힌 수는 3이다

#### Scenario: 다른 연결

- **WHEN** 1초 안의 두 기록에서 보낸 포트나 판정이 다르다
- **THEN** 따로 센다

### Requirement: 상대는 기록한 때의 클러스터로 푼다

수집기는 상대를 기록할 때 같은 L2의 VM MAC, SDN NIC의 주소, 부하 분산기와 유동 IP, 라우터와 노드의 차례로 풀고, 아무것도 아니면 `external`이나 `external_private`로 남겨야 한다(SHALL).

#### Scenario: 클러스터 안의 상대

- **WHEN** 상대 MAC이 VM NIC의 MAC이거나 상대 주소가 SDN NIC의 `ips`에 있다
- **THEN** `vm`이고 VM id와 NIC 순번이 붙는다
- **AND** 유동 IP의 주소는 그 유동 IP가 가리키는 VM NIC로 풀린다

#### Scenario: 부하 분산기·라우터·노드

- **WHEN** 상대 주소가 부하 분산기의 VIP나 바깥 주소, 검사 주소, 라우터의 외부 주소나 라우터가 잇는 네트워크의 게이트웨이, 노드 주소나 언더레이 주소다
- **THEN** 차례로 `lb`, `lb_monitor`, `router`, `node`이고 그 id가 붙는다

#### Scenario: 바깥 주소

- **WHEN** 어디에도 없는 `8.8.8.8`과 `100.64.1.1`이 상대다
- **THEN** 앞은 `external`, 뒤는 `external_private`다(사설·링크 로컬·루프백·`100.64.0.0/10`·`fc00::/7`은 `external_private`)

#### Scenario: 단순 NIC에 적힌 주소

- **WHEN** 상대 주소가 단순 NIC의 `ips`에만 있고 MAC으로 풀리지 않는다
- **THEN** 그 VM으로 풀지 않는다

#### Scenario: 클러스터가 바뀌었다

- **WHEN** VM·네트워크·부하 분산기·유동 IP·라우터가 바뀐다
- **THEN** 0.5초 모아 표를 다시 만들고, 노드 주소의 변경은 60초마다 다시 만들 때 따라온다
- **AND** 이미 기록한 분 칸의 상대는 바뀌지 않는다

### Requirement: 상한으로 놓친 기록이 있으면 표시한다

수집기는 상한 때문에 기록하지 못한 새 연결이 있으면 지난번 읽은 때부터 지금까지 그 NIC의 분 칸에 `sampled`를 표시해야 한다(SHALL).

#### Scenario: 단순 NIC

- **GIVEN** 10초마다 읽는 NIC 카운터가 지난번보다 10 늘었고 그 사이 받은 기록은 6개다
- **WHEN** 카운터를 읽는다
- **THEN** 놓친 수는 4이고 그 NIC의 칸만 `sampled`다

#### Scenario: 규칙을 다시 넣어 카운터가 0부터 센다

- **WHEN** 카운터가 지난번 값보다 작다
- **THEN** 읽은 값 자체를 그 사이의 새 연결 수로 본다

#### Scenario: 처음 읽었다

- **WHEN** 수집기가 시작한 뒤 카운터나 미터를 처음 읽는다
- **THEN** 기준만 잡고 놓친 것으로 치지 않는다

#### Scenario: SDN NIC

- **WHEN** 60초마다 읽는 미터의 버린 수가 늘었다
- **THEN** 어느 NIC의 것인지 알 수 없으므로 그 사이 OVN 기록이 있던 NIC 모두의 칸이 `sampled`다

### Requirement: 분 칸은 최근 60분만 메모리에 둔다

수집기는 기록을 분마다 같은 NIC·방향·상대·프로토콜·포트·판정·규칙끼리 묶어 수와 처음·마지막 시각을 두고, 새 칸을 더할 때마다 가장 새 분보다 60분 이상 앞선 분을 지워야 한다(SHALL).

#### Scenario: 같은 분의 같은 흐름

- **WHEN** 60,000 ms와 60,500 ms에 같은 흐름이 기록된다
- **THEN** 칸 하나에 수 2, 처음 60,000, 마지막 60,500이다

#### Scenario: 60분이 지났다

- **GIVEN** 분 0과 분 59의 칸이 있다
- **WHEN** 분 60의 기록이 와 새 칸이 생긴다
- **THEN** 분 0의 칸이 지워지고, 그 뒤에 온 분 0의 기록은 버린다

#### Scenario: IPv4에 대응한 IPv6 주소

- **WHEN** 상대가 `::ffff:10.0.0.6`과 `10.0.0.6`으로 온다
- **THEN** 같은 칸에 든다

### Requirement: 흐름이 많은 VM은 상대를 접는다

수집기는 한 VM의 한 분이나 한 시간에 칸이 2,000개를 넘으면 새 흐름의 상대를 /24(IPv6은 /64)로 접고, 2,500개를 넘으면 상대 없이 묶어야 한다(SHALL).

#### Scenario: 2,000개를 넘었다

- **GIVEN** VM 하나의 한 분에 칸이 2,000개 있다
- **WHEN** 새 상대 `192.168.7.9`와 `192.168.7.10`이 같은 포트로 온다
- **THEN** 상대가 `192.168.7.0/24`인 칸 하나에 수 2로 들고 `folded`이며 풀린 상대는 없다

#### Scenario: 2,500개를 넘었다

- **WHEN** 접은 칸까지 2,500개인 분에 새 상대 둘이 443 포트로 온다
- **THEN** 상대가 없는 칸 하나에 수 2로 들고, 방향·프로토콜·포트·판정·규칙은 남는다

#### Scenario: 이미 있는 흐름과 다른 VM

- **WHEN** 2,000개를 넘긴 뒤 이미 칸이 있는 흐름이나 다른 VM의 흐름이 온다
- **THEN** 접지 않는다

#### Scenario: 시간 칸

- **WHEN** 분 칸을 더하는 시간 칸이 2,000개나 2,500개를 넘는다
- **THEN** 같은 규칙으로 접는다

### Requirement: 분 칸의 합은 200,000개를 넘지 않는다

수집기는 메모리의 분 칸이 모두 200,000개이면 새 칸이 필요한 기록을 버리고 버린 수를 세야 한다(SHALL).

#### Scenario: 가득 찼다

- **GIVEN** 분 칸이 200,000개다
- **WHEN** 칸이 없는 흐름의 기록이 온다
- **THEN** 칸의 수는 그대로이고 버린 수가 1 는다

#### Scenario: 이미 있는 칸

- **WHEN** 가득 찬 채로 이미 칸이 있는 흐름이 같은 분에 다시 온다
- **THEN** 그 칸의 수를 더한다

### Requirement: 수집기는 60초마다 노드 상태를 쓴다

수집기는 노드 상태 `flows`에 초당 기록 수 `records_per_s`, `parse_errors`, `overloaded`, 마지막 기록 시각 `last_record_ms`, 놓친 몫 `sampled_pct`를 60초마다 바뀐 때만 써야 한다(SHALL).

#### Scenario: 놓친 몫

- **WHEN** 지난 1분에 카운터와 견준 기록이 6개이고 놓친 것이 4개다
- **THEN** `sampled_pct`는 40이다(올림한 백분율, 되풀이 기록도 받은 수에 든다)

#### Scenario: 관측 NIC는 있지만 기록이 없다

- **WHEN** 이 노드에서 도는 VM의 관측 NIC가 있고 지난 1분에 기록도 카운터 읽기도 없다
- **THEN** `records_per_s`는 0이고 `sampled_pct`는 없다

#### Scenario: 관측이 없는 노드

- **WHEN** 관측 NIC가 없고 지난 1분에 받은 기록도 없다
- **THEN** 노드 상태의 `flows`를 비운다

#### Scenario: 섞인 판

- **WHEN** `flow-observe`를 알리지 않는 노드가 하나라도 있다
- **THEN** 노드 상태를 쓰지 않는다

### Requirement: 감당하지 못하면 `overloaded`를 알린다

수집기는 지난 1분의 기록이 초당 10,000개를 넘었거나, 분 칸 상한으로 버린 기록이 있거나, NFLOG 받기가 넘쳤으면 노드 상태의 `overloaded`를 켜야 한다(SHALL).

#### Scenario: 받기가 넘쳤다

- **WHEN** 커널의 받기 버퍼가 넘치거나, 넘겨받을 데이터그램이 4,096개까지 밀려 새 것을 버린다
- **THEN** 10초마다 넘침을 옮겨 적은 뒤에 쓰는 노드 상태의 `overloaded`가 `true`다

#### Scenario: 다시 여유가 생겼다

- **WHEN** 다음 1분에 넘침도 버린 기록도 없고 초당 10,000개를 넘지 않는다
- **THEN** `overloaded`가 꺼진다(JSON에서 칸이 빠진다)

### Requirement: 닫힌 분은 2분 늦게 파일에 더한다

수집기는 60초마다 두 분 앞까지의 분 칸을 `{data_dir}/flows.redb`에 한 번씩만 더하고, 정상으로 멈출 때는 열린 분까지 모두 더해야 한다(SHALL).

#### Scenario: 지금이 4분이다

- **GIVEN** 분 0부터 4까지 연결이 하나씩 기록되었다
- **WHEN** 4분에 파일로 옮긴다
- **THEN** 분 2까지 옮기고, 다시 불러도 분 2까지를 두 번 더하지 않는다

#### Scenario: 데몬을 멈췄다

- **WHEN** 데몬이 정상으로 멈췄다가 다시 뜬다
- **THEN** 메모리의 분 칸은 없지만 멈추기 전의 5개가 모두 파일에 있다

#### Scenario: 늦게 온 기록

- **WHEN** 이미 파일로 옮긴 분의 기록이 뒤늦게 온다
- **THEN** 메모리의 분 칸에는 들지만 파일에는 들지 않는다

#### Scenario: 데몬이 죽었다

- **WHEN** 데몬이 정상으로 멈추지 못하고 죽거나 노드가 꺼진다
- **THEN** 아직 파일로 옮기지 않은 분(길어야 약 3분)을 잃고, 다시 뜬 노드의 분 칸은 빈 채로 시작한다

#### Scenario: 파일에 더하지 못했다

- **WHEN** 파일에 더하는 일이 실패한다
- **THEN** 경고 `cannot write the flow store`를 남기고 옮긴 것으로 치지 않아, 60초 뒤 같은 분부터 다시 더한다
- **AND** 실패가 이어지는 동안 메모리에서 지워진 60분 앞의 분은 잃는다

### Requirement: 시간 칸은 VM과 시간마다 하나로 합친다

노드는 분 칸을 UTC 시간과 VM마다 합쳐 같은 흐름의 수를 더하고 처음·마지막 시각을 넓히며, 그룹 규칙마다 허용·막음·막힐 뻔함 수를 시간마다 따로 더해야 한다(SHALL).

#### Scenario: 같은 흐름이 두 분에 나왔다

- **WHEN** 같은 시간의 두 분에 같은 흐름이 1개씩 있다
- **THEN** 시간 칸은 하나이고 수 2, 처음은 앞 분의 시각, 마지막은 뒤 분의 시각이다

#### Scenario: 규칙 맞은 수

- **WHEN** 그룹의 규칙 0이 허용한 연결 4개와 규칙 1이 막을 뻔한 연결 1개가 더해졌다
- **THEN** 그 그룹의 규칙 0은 `allowed` 4, 규칙 1은 `would_deny` 1이다

#### Scenario: 한 시간 안에 주소의 주인이 바뀌었다

- **WHEN** 같은 상대 주소가 앞 분에는 VM A로, 뒤 분에는 VM B로 풀렸다
- **THEN** 시간 칸의 상대는 뒤의 VM B다

### Requirement: 보존 기간이 지난 시간 칸은 하루 한 번 지운다

수집기는 마지막으로 정리한 UTC 시간에서 24시간 뒤의 시간이 되면 `[flows] retention_days`일보다 앞선 시간 칸과 규칙 맞은 수를 지워야 한다(SHALL).

#### Scenario: 31일 치가 있다

- **GIVEN** `retention_days`가 30이고 31일 치 시간 칸이 있다
- **WHEN** 정리가 돈다
- **THEN** 앞의 24시간이 지워지고 뒤의 30일은 남는다

#### Scenario: 한 시간 뒤에 다시 불렀다

- **WHEN** 정리한 지 1시간 뒤에 다시 차례가 온다
- **THEN** 아무것도 하지 않는다

#### Scenario: 보존 일수를 줄이고 다시 띄웠다

- **GIVEN** 10:59(UTC)에 정리한 노드가 `retention_days`를 30에서 7로 줄이고 11:30에 다시 떴다
- **WHEN** 다음 차례가 온다
- **THEN** 마지막으로 정리한 시간이 파일에 남아 있어 지우지 않고, 다음 날 10시대의 첫 차례에 7일보다 앞선 칸을 지운다

### Requirement: 지운 VM의 시간 칸은 정리할 때 지운다

수집기는 하루 한 번의 정리에서 클러스터에 없는 VM의 시간 칸을 보존 기간과 상관없이 지우되, VM 목록을 읽지 못했거나 비어 있으면 이 정리를 건너뛰어야 한다(SHALL).

#### Scenario: VM을 지웠다

- **GIVEN** VM 1은 있고 VM 2는 지워졌다
- **WHEN** 정리가 돈다
- **THEN** VM 2의 시간 칸은 모두 없어지고 VM 1의 것은 남는다
- **AND** 그룹 규칙의 맞은 수에 이미 더한 VM 2의 몫은 보존 기간이 지날 때까지 남는다

#### Scenario: VM 목록이 비었다

- **WHEN** 정리할 때 클러스터의 VM 목록이 비어 있다
- **THEN** 보존 기간이 지난 칸만 지운다

#### Scenario: 다른 노드로 옮겨 간 VM

- **WHEN** VM이 다른 노드로 옮겨 갔지만 클러스터에 있다
- **THEN** 이 노드에 남긴 시간 칸은 보존 기간까지 그대로 둔다

### Requirement: 파일 상한을 넘으면 오래된 시간부터 지운다

노드는 `flows.redb`가 쓰는 크기가 `[flows] max_mib`를 넘으면 상한의 90 % 아래가 될 때까지 가장 오래된 시간부터 지우고 지운 경계를 남겨야 한다(SHALL).

#### Scenario: 여러 달 되풀이했다

- **GIVEN** 시험이 상한을 8 MiB로 두었다(설정 `max_mib`는 16부터 받는다)
- **WHEN** 31일 치를 넣고 정리하기를 세 번 되풀이한다
- **THEN** 정리할 때마다 쓰는 크기는 상한 안이고 파일은 상한의 1.25배인 10 MiB를 넘지 않는다

#### Scenario: 경계가 남는다

- **WHEN** 상한 때문에 오래된 시간 칸을 지운다
- **THEN** 마지막으로 지운 시간의 다음 정시가 경계로 남는다

#### Scenario: 한 번에 다 줄이지 못했다

- **WHEN** 48시간 치를 지워도 90 %를 넘는다
- **THEN** 이번 차례는 멈추고 다음 차례에 상한을 넘었으면 이어서 지운다

### Requirement: 열 수 없는 보관은 데몬을 멈추지 않는다

`orbivisord`는 모르는 판의 `flows.redb`를 옆으로 옮기고 새로 만들며, 파일을 열지 못하면 보관 없이 메모리의 분 칸만으로 돌아야 한다(SHALL).

#### Scenario: 모르는 판

- **WHEN** 판이 9인 `flows.redb`로 데몬이 뜬다
- **THEN** 옛 파일은 `flows.redb.v9-<밀리초>`로 옮겨지고 빈 파일로 시작한다

#### Scenario: 파일을 열지 못했다

- **WHEN** 파일이 깨졌거나 권한이 없어 열지 못한다
- **THEN** 경고 `cannot open the flow store; flows are kept in memory for 60 minutes only`가 남고 데몬은 계속 돈다
- **AND** 흐름과 맞은 수는 메모리의 분 칸으로만 답한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 수집기는 방화벽이 있는 Linux 노드에서만 돈다 | `crates/orbivisord/src/flows/agent.rs::spawn` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisord/src/firewall.rs::FirewallRules` `crates/orbivisord/src/flows/query.rs::FlowNode` `crates/orbivisor-driver/src/nflog.rs::NflogSocket` | — | 코드 |
| 설정 `[flows]`는 시작할 때 범위를 본다 | `crates/orbivisord/src/config.rs::FlowsSection` | `crates/orbivisord/src/config.rs::flows_section` | 시험 |
| 관측은 단순 NIC의 판정을 바꾸지 않는다 | `crates/orbivisor-driver/src/firewall.rs::ruleset_with` `crates/orbivisor-driver/src/firewall.rs::rule_lines` `crates/orbivisord/src/firewall.rs::firewall_nics` `crates/orbivisor-types/src/security_group.rs::nic_policy` | `crates/orbivisor-driver/src/firewall.rs::observed_nics_log_every_verdict_line` `crates/orbivisor-driver/src/firewall.rs::observed_audit_rules_log_once` `crates/orbivisor-driver/tests/firewall.rs::observed_nics_log_new_connections_to_nflog` | 시험 |
| 그룹이 없는 관측 NIC는 거르지 않고 기록한다 | `crates/orbivisor-driver/src/firewall.rs::only_chains` `crates/orbivisor-driver/src/firewall.rs::port_lines` `crates/orbivisor-api/src/ovn_sync/acl.rs::observe_only_group` `crates/orbivisord/src/firewall.rs::firewall_nics` | `crates/orbivisor-driver/src/firewall.rs::observe_only_nics_log_new_connections_and_pass` `crates/orbivisor-driver/src/firewall.rs::port_only_nics_check_and_pass` `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::groupless_observed_nics_only_observe` `crates/orbivisord/src/firewall.rs::observed_nics_carry_their_log_policy` | 시험 |
| SDN NIC는 관측용 Port_Group의 ACL로 기록한다 | `crates/orbivisor-api/src/ovn_sync/acl.rs::port_group` `crates/orbivisor-api/src/ovn_sync/acl.rs::observed_key` `crates/orbivisor-api/src/ovn_sync/acl.rs::push_logged` `crates/orbivisor-api/src/ovn_sync/nb.rs::desired_observed` | `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::observed_nics_get_their_own_logged_port_group` `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::observation_reaches_the_nb_and_goes_away` | 시험 |
| 기록에는 상한이 있다 | `crates/orbivisor-driver/src/firewall.rs::log_statement` `crates/orbivisor-api/src/ovn_sync/acl.rs::meter_rows` `crates/orbivisor-api/src/ovn_sync/acl.rs::plan_meters` `crates/orbivisor-api/src/ovn_sync/acl.rs::delete_meters` | `crates/orbivisor-driver/tests/firewall.rs::observed_nics_log_new_connections_to_nflog` `crates/orbivisor-driver/src/firewall.rs::observed_nics_log_every_verdict_line` `crates/orbivisor-api/src/ovn_sync/acl_tests.rs::observation_reaches_the_nb_and_goes_away` | 시험 |
| SDN 에이전트는 ACL 기록이 로그 파일에 남게 한다 | `crates/orbivisor-driver/src/ovn/flowlog.rs::ensure_acl_log` `crates/orbivisord/src/sdn.rs::tick` | `crates/orbivisor-driver/src/ovn/host/tests.rs::acl_log_is_switched_on_and_the_log_file_reopened` | 시험 |
| 기록은 기록한 NIC 쪽에서 본 흐름이다 | `crates/orbivisord/src/flows/mod.rs::from_nflog` `crates/orbivisord/src/flows/ovn_log.rs::observation` `crates/orbivisor-driver/src/nflog.rs::parse_headers` `crates/orbivisor-driver/src/nflog.rs::with_ports` `crates/orbivisord/src/flows/ovn_log.rs::parse_line` | `crates/orbivisord/src/flows/tests.rs::nflog_packets_become_observations_on_the_logging_nic` `crates/orbivisord/src/flows/ovn_log.rs::observations_follow_the_nic_side` `crates/orbivisor-driver/src/nflog.rs::bridged_packets_are_parsed` `crates/orbivisor-driver/src/nflog.rs::ipv6_headers_follow_extension_headers` `crates/orbivisor-driver/src/nflog.rs::broken_input_is_refused` | 시험 |
| 페이로드와 보낸 포트는 남기지 않는다 | `crates/orbivisor-driver/src/firewall.rs::LOG_SNAPLEN` `crates/orbivisord/src/flows/mod.rs::from_nflog` `crates/orbivisor-types/src/flow.rs::FlowRecord` `crates/orbivisord/src/flows/store.rs::encode_cells` | — | 코드 |
| 읽을 수 없는 기록은 버리고 센다 | `crates/orbivisord/src/flows/mod.rs::unusable` `crates/orbivisord/src/flows/ovn_log.rs::parse_line` `crates/orbivisord/src/flows/ovn_log.rs::poll` | `crates/orbivisord/src/flows/tests.rs::nflog_packets_become_observations_on_the_logging_nic` `crates/orbivisord/src/flows/tests.rs::collector_fills_minutes_and_reports_status` `crates/orbivisord/src/flows/ovn_log.rs::other_lines_and_broken_lines` `crates/orbivisord/src/flows/ovn_log.rs::source_reads_records_and_counts` `crates/orbivisord/src/flows/ovn_log.rs::overlong_lines_are_dropped_and_counted` | 시험 |
| OVN 로그는 새로 쓰인 줄만 읽는다 | `crates/orbivisord/src/flows/ovn_log.rs::LogTail` `crates/orbivisord/src/flows/agent.rs::OVN_LOG_EVERY` `crates/orbivisord/src/flows/agent.rs::run` | `crates/orbivisord/src/flows/ovn_log.rs::tail_starts_at_the_end_and_follows_rotation_and_truncation` | 시험 |
| 같은 연결의 1초 안 되풀이는 하나로 센다 | `crates/orbivisord/src/flows/mod.rs::Dedup` `crates/orbivisord/src/flows/mod.rs::observe` | `crates/orbivisord/src/flows/tests.rs::repeats_within_a_second_count_once` `crates/orbivisord/src/flows/tests.rs::ovn_log_records_join_the_collector` | 시험 |
| 상대는 기록한 때의 클러스터로 푼다 | `crates/orbivisord/src/flows/resolve.rs::Table` `crates/orbivisord/src/flows/resolve.rs::is_private` `crates/orbivisord/src/flows/agent.rs::changed` `crates/orbivisord/src/flows/agent.rs::REBUILD_EVERY` | `crates/orbivisord/src/flows/resolve.rs::peers_resolve_in_design_order` | 시험 |
| 상한으로 놓친 기록이 있으면 표시한다 | `crates/orbivisord/src/flows/mod.rs::Sampling` `crates/orbivisord/src/flows/mod.rs::counters` `crates/orbivisord/src/flows/mod.rs::meter_drops` `crates/orbivisord/src/flows/aggregate.rs::mark_sampled` | `crates/orbivisord/src/flows/tests.rs::sampling_compares_counters_with_records` `crates/orbivisord/src/flows/tests.rs::collector_fills_minutes_and_reports_status` `crates/orbivisord/src/flows/tests.rs::ovn_log_records_join_the_collector` `crates/orbivisord/src/flows/aggregate.rs::sampled_marks_only_that_nic_and_range` | 시험 |
| 분 칸은 최근 60분만 메모리에 둔다 | `crates/orbivisord/src/flows/aggregate.rs::record` `crates/orbivisord/src/flows/aggregate.rs::prune` `crates/orbivisord/src/flows/aggregate.rs::MINUTES` | `crates/orbivisord/src/flows/aggregate.rs::same_keys_add_up_within_a_minute` `crates/orbivisord/src/flows/aggregate.rs::old_minutes_are_pruned_and_the_total_is_capped` | 시험 |
| 흐름이 많은 VM은 상대를 접는다 | `crates/orbivisord/src/flows/aggregate.rs::MAX_KEYS_PER_VM` `crates/orbivisord/src/flows/aggregate.rs::MAX_FOLDED_PER_VM` `crates/orbivisord/src/flows/store.rs::merge_cell` | `crates/orbivisord/src/flows/aggregate.rs::keys_fold_past_the_per_vm_limit` `crates/orbivisord/src/flows/store_tests.rs::hour_rows_fold_past_the_key_limit` | 시험 |
| 분 칸의 합은 200,000개를 넘지 않는다 | `crates/orbivisord/src/flows/aggregate.rs::MAX_KEYS` `crates/orbivisord/src/flows/aggregate.rs::take_dropped` | `crates/orbivisord/src/flows/aggregate.rs::old_minutes_are_pruned_and_the_total_is_capped` | 시험 |
| 수집기는 60초마다 노드 상태를 쓴다 | `crates/orbivisord/src/flows/mod.rs::status` `crates/orbivisord/src/flows/agent.rs::write_status` `crates/orbivisord/src/flows/mod.rs::observed_here` `crates/orbivisor-types/src/flow.rs::NodeFlows` | `crates/orbivisord/src/flows/tests.rs::collector_fills_minutes_and_reports_status` `crates/orbivisord/src/flows/tests.rs::observed_here_lists_taps_of_vms_running_on_this_node` | 시험 |
| 감당하지 못하면 `overloaded`를 알린다 | `crates/orbivisord/src/flows/mod.rs::BUDGET_PER_S` `crates/orbivisord/src/flows/mod.rs::overflowed` `crates/orbivisord/src/flows/agent.rs::read_loop` `crates/orbivisord/src/flows/mod.rs::status` | — | 코드 (실기 미확인) |
| 닫힌 분은 2분 늦게 파일에 더한다 | `crates/orbivisord/src/flows/query.rs::flush` `crates/orbivisord/src/flows/query.rs::FLUSH_LAG` `crates/orbivisord/src/flows/agent.rs::shutdown` `crates/orbivisord/src/flows/agent.rs::store` | `crates/orbivisord/src/flows/query.rs::flushed_and_unflushed_minutes_are_counted_once` | 시험 |
| 시간 칸은 VM과 시간마다 하나로 합친다 | `crates/orbivisord/src/flows/store.rs::add` `crates/orbivisord/src/flows/store.rs::merge_cell` | `crates/orbivisord/src/flows/store_tests.rs::added_cells_are_merged_and_queried` | 시험 |
| 보존 기간이 지난 시간 칸은 하루 한 번 지운다 | `crates/orbivisord/src/flows/store.rs::prune` `crates/orbivisord/src/flows/store.rs::KEY_PRUNED_HOUR` `crates/orbivisord/src/flows/agent.rs::store` | `crates/orbivisord/src/flows/store_tests.rs::prune_drops_expired_hours_and_deleted_vms` | 시험 (실기 미확인) |
| 지운 VM의 시간 칸은 정리할 때 지운다 | `crates/orbivisord/src/flows/store.rs::prune` `crates/orbivisord/src/flows/agent.rs::store` | `crates/orbivisord/src/flows/store_tests.rs::prune_drops_expired_hours_and_deleted_vms` | 시험 (실기 미확인) |
| 파일 상한을 넘으면 오래된 시간부터 지운다 | `crates/orbivisord/src/flows/store.rs::enforce_cap` `crates/orbivisord/src/flows/store.rs::truncated_before` | `crates/orbivisord/src/flows/store_tests.rs::the_file_stays_within_its_cap_over_repeated_months` | 시험 (실기 미확인) |
| 열 수 없는 보관은 데몬을 멈추지 않는다 | `crates/orbivisord/src/flows/store.rs::open` `crates/orbivisord/src/flows/query.rs::open` | `crates/orbivisord/src/flows/store_tests.rs::unknown_versions_are_moved_aside` `crates/orbivisord/src/flows/query.rs::hits_merge_the_store_and_the_minutes` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-06-flow-sg-design.md` 4절(수집 길)·6절(모으기와 보관)·13절(사생활)이 틀을 정했고, 계획 89의 단계 89-3이
  단순 NIC의 기록 줄과 수집기를, 89-4가 OVN ACL 기록과 로그 읽기를, 89-5가 `flows.redb`를 만들었다. 89-4의 실험이 허용 ACL을 새 연결 행과 기록 없는 짝으로
  나누게 했고, 89-9의 실험실 확인이 차례마다 로그 파일을 다시 열게 했다.
- **실기 확인**: `docs/superpowers/plans/2026-12-06-plan89-flow-sg.md`의 완료 기준과 "89-9 실험실 확인"은 두 기록 길, 상한과 `sampled`, 다시 시작해도 파일에
  남는 것을 실험실 통과로 적었다. 아래는 실제 장비로 확인하지 않았다.
  - 보존 정리, 지운 VM의 정리, 파일 상한: 실험실 표의 "보관" 줄이 "실행 안 함"이라고 적었다(단위 시험으로만 확인). 세 요구사항에 `(실기 미확인)`을 붙였다(대장 `U-105`).
  - `overloaded`: 수집기의 초당 10,000개 예산은 "잰 적 없음"이다. 그 글은 CPU와 메모리의 예산을 말한 것이지만, 예산을 넘는 흐름을 넣어 본 적이 없으므로 넘었을 때의 표시도
    실물로 본 기록이 없다. 시험은 받기 넘침 표시 하나만 단언하므로 근거는 `코드`다.
  - OVN 24.03의 로그 줄: 그 판의 줄로 만든 고정물이 없다(실험실은 26.03.4).
- **문서와 코드의 차이**:
  - 설계 4.1절 — NIC 카운터를 1분마다 읽고 미터 이름이 `orbivisor_flowlog`다 — 코드는 10초마다 읽고 이름은 `opl_<태그>_flowlog`다.
  - 설계 4.1절 — 꼬리표가 그룹 id의 앞 12자다 — 코드는 끝 12자다(안내서는 코드와 같다).
  - 설계 4.1절 — 그룹 없는 관측 NIC의 체인이 맺은 연결과 `ct state invalid`를 먼저 돌려보낸다 — 코드는 그 줄 없이 새 연결 기록 줄과 통과 줄만 둔다. 모두 통과한다는
    뜻은 같다.
  - 설계 4.3절 — 상한을 클러스터 설정 `flows.log_rate`로 덮는다 — 그런 클러스터 설정은 코드에서 찾지 못했다. 노드 설정 `[flows]`뿐이다.
  - 설계 4.3절 — 분 칸이 20만 열쇠를 넘으면 상대 IP를 접는다 — 코드는 접지 않고 새 칸이 필요한 기록을 버린다. 접기는 VM마다의 2,000·2,500개에서만 한다.
  - 설계 6.2절 — 열린 시간 칸을 1분마다 덮어쓰고 데몬이 죽으면 1분까지 잃는다 — 코드는 닫힌 분을 2분 늦게 더하고 덮어쓰지 않는다(안내서는 약 3분을 잃는다고 적었다).
  - 설계 6.3절 — 노드가 바뀌어도 0.5초 모아 상대 표를 다시 만든다 — 코드는 노드의 변경을 구독하지 않고 60초마다 다시 만들 때 따라간다.
  - 설계 6.4절 — 시간 표의 열쇠가 (VM, 시간)과 (그룹, 시간)이다 — 코드는 시간이 앞이다(안내서는 코드와 같다).
  - `docs/guide/flows.md` 한계 — 수집기가 꺼진 노드에는 `status.flows`가 없다 — 앞서 쓴 값이 있으면 그대로 남는다(남은 의문을 본다).
  - `docs/guide/flows.md` 흐름 보기 — `rule`의 값으로 그룹 규칙, `default-in`, `default-out`, `observe`만 든다 — 코드에는 없는 그룹의 나가기 막기인 `missing`도 있다(대장 `D-987`).
  - API 스키마 `NodeFlows.parse_errors`의 설명 — 모르는 NIC의 기록도 센다 — 단순 NIC만 그렇다. OVN 줄의 모르는 MAC은 따로 세고 어디에도 내보이지 않는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 설정 `[flows]`는 시작할 때 범위를 본다: "절이 없다"의 숫자(시험은 같은 상수로 만든 기본값과 견준다. 글자로 단언하는 것은 `ovn_log`뿐이다).
  - 관측은 단순 NIC의 판정을 바꾸지 않는다: "없는 그룹이 낀 NIC"의 기록 줄(꼬리표의 판정은 `nic_policy`의 시험이 단언한다), "규칙에 닿기 전에 끝난 패킷"은 규칙 글의
    차례만 단언한다.
  - 기록에는 상한이 있다: "SDN NIC의 상한"에서 노드 설정과 상관없다는 것(미터의 200·100은 단언한다).
  - SDN 에이전트는 ACL 기록이 로그 파일에 남게 한다: 차례마다 부른다는 것, "명령이 실패했다". 시험은 두 명령과 순서만 단언한다.
  - 기록은 기록한 NIC 쪽에서 본 흐름이다: "DCCP와 UDP-Lite". GRE의 포트 0은 OVN 줄로만 단언한다.
  - 읽을 수 없는 기록은 버리고 센다: "NFLOG 기록"에서 `parse_errors`가 느는 것은 깨진 접두사로만 단언한다. 나머지 셋은 오류로 읽히는 것까지만 단언한다.
  - OVN 로그는 새로 쓰인 줄만 읽는다: 1초 간격, "파일이 있는데 읽지 못한다".
  - 같은 연결의 1초 안 되풀이는 하나로 센다: "막힌 연결을 되풀이해 시도한다"에서 재시도마다 기록이 온다는 것(1초가 지나면 다시 세는 것은 막힌 기록으로 단언한다).
  - 상대는 기록한 때의 클러스터로 푼다: "클러스터가 바뀌었다", 라우터의 외부 주소, 노드의 언더레이 주소, 부하 분산기의 바깥 주소.
  - 분 칸의 합은 200,000개를 넘지 않는다: "이미 있는 칸".
  - 수집기는 60초마다 노드 상태를 쓴다: 60초 간격과 바뀐 때만 쓰는 것, "섞인 판", "관측이 없는 노드"에서 저장된 칸을 비우는 것(셈의 결과가 없음인 것만 단언한다).
  - 닫힌 분은 2분 늦게 파일에 더한다: 60초 간격, 멈출 때 부르는 자리, "늦게 온 기록", "데몬이 죽었다", "파일에 더하지 못했다".
  - 시간 칸은 VM과 시간마다 하나로 합친다: "한 시간 안에 주소의 주인이 바뀌었다".
  - 보존 기간이 지난 시간 칸은 하루 한 번 지운다: "보존 일수를 줄이고 다시 띄웠다".
  - 지운 VM의 시간 칸은 정리할 때 지운다: "VM 목록이 비었다", "다른 노드로 옮겨 간 VM".
  - 파일 상한을 넘으면 오래된 시간부터 지운다: 90 %라는 문턱, "한 번에 다 줄이지 못했다".
  - 열 수 없는 보관은 데몬을 멈추지 않는다: "파일을 열지 못했다"의 경고(보관 없이 맞은 수를 답하는 것은 단언한다).
- **다루지 않는 것**:
  - 어느 NIC를 언제까지 기록하나, 관측마다 옮겨 적는 노드 줄 — `flow-watches`
  - 흐름과 분 칸의 질의(파일과 메모리를 한 번씩만 세어 읽기, 지운 경계를 답에 알리기), 노드의 답 합치기와 답 상한, 볼 수 없는 상대 가리기, 기능 `flow-observe`, 경보 `flow_denied` — `flow-observe`
  - 규칙 맞은 수의 API, 그룹과 규칙 — `security-groups`
  - 규칙과 기록만 모드의 판정, 규칙을 다시 넣는 때, Port_Group과 포트를 쓰는 순서 — `security-group-enforcement`
  - 단순 NIC와 SDN NIC의 보낸 MAC·주소 검사 — `vm-nics`
  - 관측 흐름에서 규칙을 제안하기 — `flow-suggestions`
  - chassis의 설정과 준비 — `sdn-chassis`, 노드의 기능 표시와 섞인 판 — `version-compat`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 분 칸의 합이 한 번 200,000개에 닿으면 데몬을 다시 띄울 때까지 새 분의 흐름이 모이지 않는 것으로 보인다. 지금 동작 — 60분이 지난 분을 지우는
    일은 새 칸을 넣은 뒤에만 불리는데, 가득 차면 그 앞에서 돌아가므로 오래된 분이 지워지지 않고 합도 줄지 않는다. 기록이 오는 동안 `overloaded`는 켜져 있지만 흐름 조회와
    규칙 맞은 수에 새 연결이 들지 않고, 수집기는 도는 것으로 표시되어 있어 `flow_denied`는 값을 모른다고 하지 않고 0으로 셈한다. 의심하는 까닭 — 분 칸은 60분만 남긴다는
    설계 6.2절과 어긋나고, 되살아나지 않는 것을 뜻으로 적은 곳이 없으며, 시험은 가득 찬 뒤 하나를 버리는 것까지만 본다. 앵커 —
    `crates/orbivisord/src/flows/aggregate.rs::record`, `crates/orbivisord/src/flows/aggregate.rs::prune`, `crates/orbivisord/src/flows/query.rs::recent`.
  - 결함 의심: 수집기가 뜨지 않은 노드에서는 보존 정리가 돌지 않는다. 지금 동작 — 정리는 수집기의 60초 차례에서만 불리므로, 전에 모은 `flows.redb`가 있는 노드에서
    수집기가 꺼지면 보존 기간이 지난 칸이 남아 읽히고 지운 VM의 칸도 파일에 남는다. 의심하는 까닭 — 안내서의 보관·상한·성능 절과 설계 13절은 조건 없이 지운다고 적었다.
    앵커 — `crates/orbivisord/src/flows/agent.rs::store`, `crates/orbivisord/src/flows/query.rs::prune`.
  - 결함 의심(확신 중간, 대장 `Q-1359`): 파일에 더하기가 실패하는 동안 파일 상한과 보존 정리도 멈춘다. 지금 동작 — 더하기의 오류가 그 차례를 끝내므로 뒤의 상한 지키기와 하루 정리에 닿지
    않는다. 의심하는 까닭 — 두 정리는 더하기의 결과를 쓰지 않고, 디스크가 모자라 더하지 못한 때가 오래된 칸을 지워야 할 때이기도 하다. 앵커 —
    `crates/orbivisord/src/flows/agent.rs::store`, `crates/orbivisord/src/flows/query.rs::flush`.
  - 의문: 놓친 기록이 없어도 `sampled`가 붙을 수 있다. 카운터가 는 수에서 그때까지 처리한 기록 수만 빼므로, 아직 오지 않았거나 줄에 밀린 기록도 놓친 것으로 치고 다음 읽기에서
    되돌리지 않는다. 소켓을 붙일 때 커널이 기록을 모아 보내는 시간과 개수를 정하지 않는데, 그 기본값은 저장소에서 확인되지 않아 실제로 생기는지는 모른다. 계획 89의 실험실
    기록에는 까닭을 찾지 못한 `sampled_pct` 50이 한 번 있다. 앵커 — `crates/orbivisord/src/flows/mod.rs::Sampling`, `crates/orbivisor-driver/src/nflog.rs::bind`.
  - 의문: `ovn_log`의 경로가 틀렸거나 파일이 없으면 데몬 로그에도 노드 상태에도 표시가 없다. SDN NIC의 흐름만 비어 연결이 없는 것과 구별되지 않는다. 앵커 —
    `crates/orbivisord/src/flows/ovn_log.rs::LogTail`.
  - 의문: 로그가 돌려지거나 비워지는 때의 줄을 잃을 수 있다. 옛 파일을 놓은 뒤 `ovn-controller`가 그 파일에 더 쓴 줄, 마지막으로 읽은 뒤 비워지기 전에 쓰인 줄은 읽지 않고,
    비워진 파일이 다음 읽기 전에 읽던 자리 이상으로 자라면 비워진 것을 모른다. 잃은 수는 어디에도 나오지 않는다. 앵커 — `crates/orbivisord/src/flows/ovn_log.rs::LogTail`.
  - 의문: 한 시간 치가 파일 상한보다 크면 지금 시간의 칸까지 지운다. 이미 옮긴 분은 다시 더하지 않으므로 방금 모은 기록이 파일에서 사라진다. 상한이 작고 흐름이 많은
    노드에서만 생긴다. 앵커 — `crates/orbivisord/src/flows/store.rs::enforce_cap`.
  - 의문: 수집기가 뜨지 못하면 노드 상태의 `flows`에 앞서 쓴 값이 남는다. 시작할 때의 노드 등록은 이 칸을 지우지 않고, 비우는 일은 수집기만 한다. 앵커 —
    `crates/orbivisord/src/bootstrap.rs::record_node`, `crates/orbivisord/src/flows/agent.rs::write_status`.
  - 의문: 접기는 상대만 접고 포트는 접지 않으므로 2,500개는 단단한 상한이 아니다. 한 VM의 한 시간 칸이 얼마나 커질 수 있는지를 묶는 값은 찾지 못했다. 앵커 —
    `crates/orbivisord/src/flows/store.rs::merge_cell`.
  - 의문: 노드의 시계가 뒤로 맞춰지면 기록이 빠진다. 이미 옮긴 분(지금보다 2분 앞까지)으로 돌아간 기록은 메모리의 분 칸에만 들고 파일에는 끝내 들지 않으며, 파일에 더하기는
    시계가 옮긴 분을 다시 지날 때까지 멈춘다. 가장 새 분보다 60분 이상 앞으로 돌아가면 메모리에서도 버린다. 앵커 — `crates/orbivisord/src/flows/query.rs::flush`,
    `crates/orbivisord/src/flows/aggregate.rs::record`.
  - 의문: 규칙을 다시 넣으면 카운터가 0부터 세므로, 마지막 읽기와 다시 넣기 사이에 놓친 기록은 `sampled`로 드러나지 않는다(코드의 주석이 이 한계를 적었다). 앵커 —
    `crates/orbivisord/src/flows/mod.rs::Sampling`.
