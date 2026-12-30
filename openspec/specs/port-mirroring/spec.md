# port-mirroring

> 기준 main `a4202cbb` (2026-12-30) · 도메인 network · 계보 계획 183 · 안내서 `docs/guide/network.md#포트-미러링`

## Purpose

운영자는 VM NIC를 지나는 패킷을 센서 VM이나 외부 수집기로 복사한다. 원본을 고르는 범위와 복사 방향, 노드별 전송 한도와 종료 시각을 정하고 각 노드의 처리 결과를 확인한다.

## Requirements

### Requirement: 미러링의 조회와 변경 권한

API는 `port-mirror`의 목록과 상세 조회에 루트의 `cluster.read`, 생성·교체·삭제에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 관리 권한이 없다

- **WHEN** `operator`가 `POST /port-mirrors`, `PUT /port-mirrors/{key}`, `DELETE /port-mirrors/{key}`를 요청한다
- **THEN** 각각 403이다

#### Scenario: 읽기 권한

- **WHEN** 루트에 `cluster.read`가 있는 사용자가 `GET /port-mirrors`와 `GET /port-mirrors/{key}`로 기존 항목을 읽는다
- **THEN** 각각 200이며 목록에는 `revision`과 `items`, 상세에는 해당 이름이나 id의 한 항목이 나온다

### Requirement: 기능이 섞인 클러스터

API는 생성과 교체에는 `port-mirror` 기능을 요구하고 삭제에는 이 검사를 걸지 않아야 한다(SHALL).

#### Scenario: 지원하지 않는 노드

- **WHEN** 미러링이 32개이고 한 노드가 기능을 알리지 않았을 때 관리자가 하나를 더 만든다
- **THEN** 개수 검사에 앞서 409 `cluster_upgrading`이다
- **AND** 기존 항목은 삭제할 수 있다

#### Scenario: 같은 상태에서 교체

- **WHEN** 관리자가 기존 미러링의 방향을 바꿔 보낸다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 원본 범위의 유효성

API는 원본에 VM 목록·폴더·네트워크·보안 그룹·레이블 중 하나만 받고 존재하지 않는 참조와 범위 한도를 넘는 요청을 거절해야 한다(SHALL).

#### Scenario: 빈 범위와 없는 참조

- **WHEN** `source`가 비었거나 없는 VM·네트워크·폴더를 가리킨다
- **THEN** 400 `invalid_request`다

#### Scenario: 범위의 크기

- **WHEN** VM 1001개, 중복 id, 레이블 9개, 빈 키 중 하나가 원본 범위에 포함된다
- **THEN** 400으로 거절한다

#### Scenario: 폴더와 보안 그룹

- **WHEN** VM·작업공간 이외의 폴더 또는 없는 보안 그룹을 고른다
- **THEN** 400으로 거절한다

### Requirement: 원본과 센서의 NIC

API는 원본 NIC 지정에 VM 하나와 그 MAC을 요구하며 센서에는 템플릿·관리용 VM을 제외한 VM의 NIC를 받아야 한다(SHALL).

#### Scenario: 특정 NIC를 고른다

- **WHEN** `source_mac`을 주면서 VM을 두 개 고르거나 원본 VM에 없는 MAC을 준다
- **THEN** 400으로 거절한다

#### Scenario: 센서가 받을 수 없다

- **WHEN** `destination.kind=vm`에 센서에 없는 MAC을 주거나 특정 원본으로 지정한 VM과 MAC을 그대로 준다
- **THEN** 400으로 거절한다

#### Scenario: 사용자 모드 네트워크

- **WHEN** 원본의 특정 MAC 또는 센서의 MAC이 `user` NIC에만 있다
- **THEN** 400으로 거절한다

### Requirement: 외부 수집기의 주소

API는 수집기에 IPv4 주소를 요구하고 로컬·예약 주소와 노드가 알린 터널·클러스터 주소를 거절해야 한다(SHALL).

#### Scenario: 허용하지 않는 주소

- **WHEN** 수집기에 IPv6, 루프백, 링크 로컬, 멀티캐스트, 0.0.0.0 또는 첫 옥텟이 240 이상인 주소를 준다
- **THEN** 400으로 거절한다

#### Scenario: 노드의 터널 주소

- **WHEN** 노드의 `underlay`인 `192.0.2.1`을 수집기로 준다
- **THEN** 400이며 문구에 노드 주소라고 나온다

#### Scenario: 노드의 연결 주소

- **WHEN** `spec.address`나 `status.cluster_addresses`에서 스킴을 뺀 뒤 소켓 주소로 읽은 IP를 준다
- **THEN** 400으로 거절한다

### Requirement: 수집기의 세션 번호

API는 수집기마다 ERSPAN 두 형식이 같은 세션 번호를 공유하고 GRE는 별도로 쓰도록 저장된 다른 미러링과 대조해야 한다(SHALL).

#### Scenario: 번호 범위

- **WHEN** 프로토콜을 생략하거나 `erspan3` 또는 `gre`로 지정한다
- **THEN** 기본 `erspan`과 `erspan3`은 1~1023, `gre`는 1~4294967295를 받는다

#### Scenario: 같은 수집기에 같은 번호

- **GIVEN** 수집기 `192.0.2.9`에 `erspan` 7이 있다
- **WHEN** 같은 수집기에 `erspan3` 7과 `gre` 7을 따로 추가한다
- **THEN** 앞은 409 `mirror_session_in_use`, 뒤는 201이다

#### Scenario: 자기 세션 변경

- **WHEN** 다른 항목과 겹치지 않게 기존 항목의 `erspan`을 같은 번호의 `erspan3`으로 바꾼다
- **THEN** 자기 id를 제외하고 검사하므로 200이다

### Requirement: 복사 한도와 기본 방향

API는 복사 한도를 1~100000 Mbit/s로 제한하고 한도와 방향의 기본값을 각각 1000과 양방향으로 정해야 한다(SHALL).

#### Scenario: 생략

- **WHEN** `limit_mbps`와 `direction` 없이 만든다
- **THEN** `limit_mbps=1000`, `direction=both`다

#### Scenario: 한도 밖

- **WHEN** 0 또는 100001을 준다
- **THEN** 400으로 거절한다

### Requirement: 종료 시각과 만료

API는 `until`에 미래 유닉스 초만 받고 그 시각에 이른 항목은 저장해 두되 원본과 제외 대상 계산에서 빼야 한다(SHALL).

#### Scenario: 이미 지난 시각

- **WHEN** 현재보다 작은 `until`을 보낸다
- **THEN** 400이며 문구에 `future`가 나온다

#### Scenario: 경계

- **WHEN** 수집기를 쓰는 미러링의 `until=50`이고 현재가 50초다
- **THEN** 원본을 계산하는 목록에서 빠지고 이 수집기 때문에 제외되던 NIC도 다시 후보가 된다

#### Scenario: 만료된 항목의 조회

- **WHEN** 만료된 항목을 삭제하지 않고 조회한다
- **THEN** `expired=true`, `nics=0`이다
- **AND** 기한을 생략한 항목은 자동 만료되지 않는다

### Requirement: 저장 개수의 상한

API는 생성할 때 이미 저장한 포트 미러링이 32개 이상이면 더 만들지 않아야 한다(SHALL).

#### Scenario: 33번째 요청

- **WHEN** 저장된 항목 32개가 있을 때 유효한 요청을 보낸다
- **THEN** 409 `port_mirror_limit`이다

#### Scenario: 만료된 항목도 남아 있다

- **WHEN** 32개 중 1개가 만료됐지만 지우지 않았다
- **THEN** 여전히 409 `port_mirror_limit`이다

### Requirement: 네트워크와 공유하는 VNI

API는 생성 시 요청의 `vni` 대신 네트워크와 모든 저장 미러링이 쓰지 않는 가장 큰 VNI를 고르고 저장소는 두 종류 사이의 중복을 막아야 한다(SHALL).

#### Scenario: 첫 항목

- **WHEN** `vni=5`로 만들고 16777215는 비어 있다
- **THEN** 201이고 `spec.vni=16777215`다
- **AND** 이후 그 번호의 VXLAN 네트워크 만들기는 409 `vni_in_use`다

#### Scenario: 이미 쓴 값

- **WHEN** 네트워크가 16777215를, 미러링이 16777214를 쓴다
- **THEN** 다음은 16777213이다

#### Scenario: 반대 방향 충돌

- **WHEN** VNI 101인 네트워크가 있는데 같은 번호의 미러링 저장 명령이 온다
- **THEN** 저장소가 `vni` 충돌로 거절한다

### Requirement: 교체와 삭제의 버전 검사

API는 스펙 전체를 교체해도 VNI를 유지하고 교체·삭제 요청의 `If-Match`가 있으면 해당 revision에만 적용해야 한다(SHALL).

#### Scenario: 다른 revision

- **WHEN** 다른 revision을 지정해 교체한다
- **THEN** 412다

#### Scenario: 조건 없는 교체

- **WHEN** 센서 VM 대상을 수집기로 바꾸고 `If-Match`를 생략한다
- **THEN** 서버가 읽은 revision을 조건으로 교체하여 성공하면 200이고 VNI가 그대로다

#### Scenario: 삭제

- **WHEN** 기존 항목을 조건 없이 삭제한다
- **THEN** 204이고 뒤의 상세 조회는 404다

#### Scenario: 조건부 삭제

- **WHEN** 오래된 revision으로 삭제한다
- **THEN** 412다

### Requirement: 감사 상세

API는 생성·교체 시 미러 이름과 원본 범위 및 대상을 감사 상세에 적어야 한다(SHALL).

#### Scenario: 센서와 수집기

- **WHEN** 센서로 보내던 `ids`를 수집기로 바꾼다
- **THEN** 처음 생성에는 원본 범위와 센서 VM id·MAC을, 교체에는 새 원본 범위와 수집기 주소를 담는다

### Requirement: 범위와 노드별 보고의 구분

API는 현재 범위에 든 NIC의 수와 제외 사유를 다시 계산하고 해당 미러 id의 노드별 보고를 따로 보여야 한다(SHALL).

#### Scenario: 선택된 NIC와 복사 중인 NIC

- **WHEN** 같은 네트워크의 일반 VM 둘과 센서 하나가 각각 NIC 하나를 갖고 있고 노드는 센서 정지를 보고한다
- **THEN** 전체 `nics=2`, `skipped`에는 센서 NIC가 나오며 노드 보고에는 `nics=0`과 `destination_stopped`가 나온다

#### Scenario: 레이블의 변경

- **WHEN** VM에 범위의 레이블을 모두 붙인 뒤 조회한다
- **THEN** 다른 제외 사유가 없으면 템플릿이 아닌 VM의 `user` 이외 NIC가 새로 잡힌다

### Requirement: 다시 복사하지 않을 NIC

원본을 계산할 때는 만료되지 않은 모든 미러링의 도착 NIC와 관리용 VM의 NIC, 물리망에서 수집기 주소를 가진 NIC를 제외해야 한다(SHALL).

#### Scenario: 여러 미러링이 같은 범위에 있다

- **WHEN** 센서 NIC, 관리용 VM, 수집기의 IP를 가진 브리지 NIC가 범위에 든다
- **THEN** 각각 `destination`, `managed`, `collector`로 빠진다

#### Scenario: 테넌트 네트워크

- **WHEN** 같은 수집기 IP를 VXLAN·SDN 오버레이·공급자 네트워크에 쓴다
- **THEN** 이 가운데 공급자 네트워크의 NIC만 `collector`로 빠진다

### Requirement: 제거 대기 중인 NIC의 순번

노드는 실행 중인 VM의 실제 NIC 순서가 스펙과 달라지면 보고된 하드웨어 순번을 우선하여 원본과 센서의 tap을 골라야 한다(SHALL).

#### Scenario: 앞 NIC를 제거했다

- **WHEN** 실제 NIC 두 개 중 첫째를 스펙에서만 뺐다
- **THEN** 실행 중에는 원본 0번과 1번을 계속 세고 정지하면 스펙의 0번만 센다

#### Scenario: 센서의 첫째 NIC가 제거 대기다

- **WHEN** 둘째 MAC을 센서로 골랐다
- **THEN** 여전히 1번 tap으로 보낸다

### Requirement: NIC와 미러링의 수 제한

원본을 계산할 때는 미러링 id 순서로 NIC 하나에 최대 4개, 미러링 하나에 최대 256개 NIC를 배정하고 초과 사유를 알려야 한다(SHALL).

#### Scenario: 같은 NIC에 다섯 개

- **WHEN** 미러링 다섯 개가 한 NIC를 고른다
- **THEN** 앞 네 개는 자리 0~3을 쓰고 다섯째에서 `nic_limit`으로 빠진다

#### Scenario: 한 범위에 257개

- **WHEN** 한 미러링에 다른 제외 사유가 없는 NIC 257개가 든다
- **THEN** 256개를 고르고 하나를 `mirror_limit`으로 알린다

### Requirement: VM에서 보이는 미러링

API는 해당 VM을 읽을 수 있는 사용자에게 `GET /vms/{key}/port-mirrors`로 그 VM의 원본 NIC별 미러 이름과 순번·방향만 알려야 한다(SHALL).

#### Scenario: 원본과 센서

- **WHEN** 미러링 관리 권한이 없는 운영자가 원본 VM과 도착 전용 VM을 각각 조회한다
- **THEN** 원본에는 `mirror=m`, `nic=0`, `direction=in`이 있고 대상은 노출되지 않는다
- **AND** 도착 전용 VM에는 빈 배열이 나온다
- **AND** 기능을 지원하고 스펙과 실제 NIC 순서가 같으면 웹의 VM 하드웨어 탭은 원본 NIC에 미러링 표시를 붙이고 툴팁에 이름을 보인다

### Requirement: 센서의 위치에 따른 복사

노드는 실행 중인 원본과 센서가 같은 노드에 있으면 veth 쌍으로, 다른 노드에 있으면 전용 VNI의 VXLAN으로 복사해야 한다(SHALL).

#### Scenario: 원본은 두 노드, 센서는 두 번째 노드

- **WHEN** VNI 77로 양쪽 원본을 둘째 노드의 센서에 보낸다
- **THEN** 첫 노드는 UDP 4789로 보내고 둘째 노드는 VXLAN 수신 장치와 로컬 veth 쌍을 둔다
- **AND** 실행 중인 원본도 센서도 없는 셋째 노드는 둘 것이 없다

#### Scenario: 실행 위치가 바뀐다

- **WHEN** `starting`·`running`·`migrating`·`stopping` 단계의 VM이 다른 `status.node`를 보고한다
- **THEN** 다음 계산에서 바뀐 실행 노드에 맞춰 장치와 필터를 정한다

### Requirement: 복사할 수 없는 대상

노드는 실행 중인 원본에서 대상이나 전송에 필요한 IPv4 터널 주소가 없으면 그 경로의 복사를 생략하고 실패 사유를 보고해야 한다(SHALL).

#### Scenario: 센서가 사라졌다

- **WHEN** 센서 VM 또는 지정한 MAC이 없거나 센서가 멈췄다
- **THEN** 원본 노드는 복사 수 0과 함께 센서나 MAC이 없으면 `destination_missing`, 센서가 멈췄으면 `destination_stopped`를 보고한다

#### Scenario: IPv6 터널 주소

- **WHEN** 외부 수집기 송신 노드 또는 서로 다른 노드의 센서 경로에 IPv4 터널 주소가 없다
- **THEN** `no_tunnel_address`이며 해당 경로의 송신 노드는 복사 수 0을 보고한다
- **AND** IPv4 터널 주소가 없는 센서 노드에 별도의 로컬 원본 NIC가 하나 있으면 이 노드는 오류와 함께 `nics=1`을 보고하며 로컬 veth 쌍을 둔다

### Requirement: 외부 수집기로 보내는 형식

노드는 외부 수집기에 지정한 ERSPAN 또는 GRE 형식으로 복사본을 암호화 없이 보내야 한다(SHALL).

#### Scenario: 프로토콜별 장치

- **WHEN** `erspan`, `erspan3`, `gre`로 보낸다
- **THEN** 차례로 ERSPAN 버전 1과 2, `gretap`을 쓰고 `nopmtudisc ignore-df`로 조각내기를 허용한다

### Requirement: 미러 장치의 준비 순서

드라이버는 미러 장치를 올리기 전에 송신 쪽에는 속도 제한과 수신 차단을, 센서 쪽에는 tap으로 넘기는 필터를 먼저 달아야 한다(SHALL).

#### Scenario: 노드별 50 Mbit/s

- **WHEN** VXLAN 전송 장치를 만든다
- **THEN** MTU 9216, ARP 끔, 자동 주소 생성 끔으로 두고 `tbf`에 50 Mbit/s, burst 262144바이트, 지연 50ms를 지정한다
- **AND** 들어오는 패킷을 버리는 필터를 붙인 뒤 올린다

#### Scenario: 센서 tap 변경

- **WHEN** 센서가 다시 켜져 같은 이름의 tap 번호가 9에서 10이 됐다
- **THEN** 수신 장치를 다시 만들고 `redirect`를 건 뒤 올린다
- **AND** tap이 아직 없으면 기다린다

### Requirement: 복사 필터와 기존 속도 제한

드라이버는 VM 기준 방향에 맞춰 tap의 우선순위 49100~49103에서 달라진 필터만 고치고 복사 후 다음 필터로 넘어가야 한다(SHALL).

#### Scenario: 방향과 순서

- **WHEN** VM의 `out`과 `in`을 각각 고른다
- **THEN** `out`은 tap의 ingress, `in`은 egress에 걸고 `both`는 양쪽에 건다
- **AND** 복사 동작을 `continue`로 끝내 우선순위 49152의 기존 제한도 동작한다

#### Scenario: 정리

- **WHEN** 더 이상 필요 없는 미러 필터를 뺀다
- **THEN** 기존 49152 제한은 남는다

### Requirement: 노드의 재계산과 정리

데몬은 네트워크 드라이버가 있는 위트니스 아닌 노드에서 변경과 만료에 맞춰 미러링을 재계산하고 탈퇴 시 정리해야 한다(SHALL).

#### Scenario: 주기와 재시도

- **WHEN** 미러링·VM·노드·폴더·네트워크·보안 그룹 변경이 들어온다
- **THEN** 1초 동안 변경을 모으고 계획과 로컬 VM의 실행 정보가 같으며 직전 적용이 정상이고 60초가 지나지 않았으면 재적용을 건너뛴다
- **AND** 기본 대기는 정상 적용 후 60초, 장치·필터 오류 후 5초이며 가장 가까운 만료 시각이 더 이르면 최소 1초로 줄인다

#### Scenario: 종료

- **WHEN** 데몬이 일반 종료하거나 클러스터를 탈퇴한다
- **THEN** 일반 종료 때는 두고 탈퇴하면 빈 계획을 적용해 정리를 시도한다

### Requirement: 장치·필터·방화벽 문제 보고

데몬은 기존 계획 오류가 없는 항목에 관련 장치·tap·수신 포트의 문제를 연결해 노드별로 보고해야 한다(SHALL).

#### Scenario: 서로 다른 항목의 오류

- **WHEN** 장치 실패, tap 실패, 수신 포트 차단이 따로 발생한다
- **THEN** 각각 해당 미러링에만 `failed`와 메시지가 붙고 수신 포트 차단은 VXLAN 수신 항목에만 붙는다

#### Scenario: 암호화 경로

- **WHEN** 수신 장치가 있고 노드 간 암호화가 `sending` 또는 `enforced`다
- **THEN** 물리 장치 대신 `oplwg0`의 UDP 4789를 검사한다

#### Scenario: 보고 저장

- **WHEN** 모든 노드가 기능을 알리고 이전과 다른 결과가 나왔다
- **THEN** `status.mirrors`에 미러 id와 NIC 수, 오류를 적는다

### Requirement: 노드별 전송량과 폐기량

노드는 미러 장치의 속도 제한이 센 바이트와 버린 패킷을 미러링별로 합쳐 Prometheus에 노출해야 한다(SHALL).

#### Scenario: 지표 이름과 레이블

- **WHEN** `node1`의 `ids` 전송량이 1500바이트이고 폐기량은 7개다
- **THEN** `orbivisor_port_mirror_sent_bytes_total`은 1500, `orbivisor_port_mirror_dropped_packets_total`은 7이다
- **AND** 두 지표의 레이블은 `node`와 `mirror`다

#### Scenario: 집계 대상

- **WHEN** 일반 장치와 미러 장치의 큐가 섞여 있다
- **THEN** 미러 장치 이름을 가진 `tbf` 큐의 값만 고른다

### Requirement: 노드 단위 미러링 실패 경보

리더는 온라인인 규칙 대상 노드에서 만료되지 않은 미러링의 보고에 오류가 있으면 `port_mirror_failed` 조건을 참으로 판단해야 한다(SHALL).

#### Scenario: 센서가 멈췄다

- **WHEN** 노드가 `destination_stopped`를 보고한다
- **THEN** 노드별 경보에 해당 미러링의 이름과 사유가 나오고 미러링을 지우면 해제 대기에 들어간다

#### Scenario: 기본 규칙의 시간

- **WHEN** 기본 `default-port-mirror-failed`의 조건이 300초 이어진다
- **THEN** `warning`으로 판단한다
- **AND** 오프라인 노드와 이미 만료된 항목의 오류는 세지 않는다

### Requirement: CLI의 원본·대상과 변경 범위

CLI는 `network mirror`에서 NIC 순번을 MAC으로 바꿔 생성하고 수정 때는 방향·한도·종료만 바꿀 수 있게 해야 한다(SHALL).

#### Scenario: 센서 만들기

- **WHEN** `network mirror create ids --vm web --nic 0 --to-vm sensor --to-nic 1`을 실행한다
- **THEN** 원본 0번과 센서 1번의 MAC을 읽어 보낸다
- **AND** 원본 VM이 정확히 하나가 아니면 `--nic`을 거절하고 수집기로 보낼 때는 `--session-id`가 필요하다

#### Scenario: 수정과 삭제

- **WHEN** `network mirror update ids --hours 2` 후 `network mirror update ids --no-end`를 실행한다
- **THEN** 현재 시각에 7200초를 더했다가 종료 시각을 비운다
- **AND** 두 옵션은 함께 쓰지 못하며 `network mirror delete ids`로 지운다

### Requirement: CLI의 결과 표시

CLI는 목록에 미러별 상태를 보이고 상세에는 노드별 문제와 제외 사유를 표시해야 한다(SHALL).

#### Scenario: 실패한 노드

- **WHEN** `network mirror show ids`로 장치 오류와 도착 NIC 제외가 있는 항목을 본다
- **THEN** `failed`와 장치 오류 문구, 도착 NIC가 제외된 사유가 나온다

#### Scenario: 목록

- **WHEN** `network mirror list`를 JSON 출력으로 요청한다
- **THEN** 응답의 `items`를 배열로 출력한다

### Requirement: 웹의 상태 판정과 변경 권한

웹은 `/port-mirrors`에서 만료·실패·복사 중·대기 순서로 상태를 판정하고 관리자에게만 변경 동작을 제공해야 한다(SHALL).

#### Scenario: 목록에 항목이 없다

- **WHEN** 빈 목록 화면이 열린다
- **THEN** 제목 옆에는 `mirrors` 도움말이 있고 빈 목록에는 `portMirror` 그림과 `mirrors.page` 설명이 표시된다

#### Scenario: 노드 보고

- **WHEN** 미러링 목록을 확인한다
- **THEN** 만료면 `expired`, 그 외에는 오류가 하나라도 있으면 `failed`, 오류 없이 양수인 NIC 보고가 있으면 `active`, 나머지는 `idle`이다

#### Scenario: 기능과 권한

- **WHEN** 기능 미지원이 확인됐거나 읽기 전용으로 연다
- **THEN** 미지원이면 목록 조회 대신 안내를 보이며 읽기 전용이면 추가·수정·삭제를 제공하지 않는다
- **AND** 지원 시 목록을 10초 간격으로 갱신한다

### Requirement: 웹의 편집과 버전 조건

웹은 추가 시 원본과 대상을 검증하고 수정 시에는 원본·대상을 유지하며 수정과 삭제에 읽은 revision을 보내야 한다(SHALL).

#### Scenario: 센서 선택과 수집기 검증

- **WHEN** 원본을 비워 둔 채 추가하거나 센서 NIC를 고른다
- **THEN** 빈 원본은 오류이고 MAC이 있는 `user` 이외의 NIC만 고를 수 있다
- **AND** 수집기에 `192.0.2.256`, ERSPAN 번호 1024, 한도 0을 쓰면 오류가 세 개다. 주소를 `192.0.2.9`, 프로토콜을 GRE, 한도를 10으로 바꾸면 번호 1024를 받아들인다

#### Scenario: 한도만 수정

- **WHEN** 한도만 고치고 시간을 비웠다
- **THEN** 원본·대상과 기존 `until`은 유지하고 `If-Match`에 읽은 revision을 담아 교체한다

#### Scenario: 시간과 삭제

- **WHEN** 시간을 87601로 쓰거나 기존 미러링의 삭제를 확인한다
- **THEN** 시간은 1~87600 정수만 받고 삭제에도 `If-Match`를 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 미러링의 조회와 변경 권한 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/port_mirrors.rs::list_port_mirrors` `crates/orbivisor-api/src/port_mirrors.rs::get_port_mirror` `crates/orbivisor-api/src/port_mirrors.rs::create_port_mirror` `crates/orbivisor-api/src/port_mirrors.rs::put_port_mirror` `crates/orbivisor-api/src/port_mirrors.rs::delete_port_mirror` | `crates/orbivisor-api/tests/port_mirrors.rs::only_administrators_copy_traffic` | 시험 |
| 기능이 섞인 클러스터 | `crates/orbivisor-api/src/port_mirrors.rs::create_port_mirror` `crates/orbivisor-api/src/port_mirrors.rs::put_port_mirror` `crates/orbivisor-api/src/port_mirrors.rs::delete_port_mirror` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/port_mirrors.rs::bad_requests_and_limits` | 시험 |
| 원본 범위의 유효성 | `crates/orbivisor-api/src/port_mirrors.rs::check` `crates/orbivisor-types/src/port_mirror.rs::PortMirrorSpec::validate` `crates/orbivisor-types/src/flow_watch.rs::FlowWatchScope::validate` `crates/orbivisor-types/src/flow_watch.rs::FlowWatchScope::kind` `crates/orbivisor-api/src/error.rs::ApiError::bad_request` | `crates/orbivisor-types/src/port_mirror/tests.rs::bad_specs_are_refused` `crates/orbivisor-api/tests/port_mirrors.rs::bad_requests_and_limits` | 시험 |
| 원본과 센서의 NIC | `crates/orbivisor-api/src/port_mirrors.rs::check` `crates/orbivisor-types/src/port_mirror.rs::PortMirrorSpec::validate` | `crates/orbivisor-types/src/port_mirror/tests.rs::bad_specs_are_refused` `crates/orbivisor-api/tests/port_mirrors.rs::bad_requests_and_limits` | 시험 |
| 외부 수집기의 주소 | `crates/orbivisor-api/src/port_mirrors.rs::check` `crates/orbivisor-api/src/port_mirrors.rs::node_addresses` `crates/orbivisor-types/src/port_mirror.rs::usable_collector` | `crates/orbivisor-api/tests/port_mirrors.rs::bad_requests_and_limits` `crates/orbivisor-types/src/port_mirror/tests.rs::bad_specs_are_refused` | 시험 |
| 수집기의 세션 번호 | `crates/orbivisor-api/src/port_mirrors.rs::check_session` `crates/orbivisor-types/src/port_mirror.rs::PortMirrorSpec::validate` `crates/orbivisor-types/src/port_mirror.rs::MirrorProtocol` | `crates/orbivisor-types/src/port_mirror/tests.rs::bad_specs_are_refused` `crates/orbivisor-types/src/port_mirror/tests.rs::storage_format_and_defaults` `crates/orbivisor-api/tests/port_mirrors.rs::bad_requests_and_limits` | 시험 |
| 복사 한도와 기본 방향 | `crates/orbivisor-types/src/port_mirror.rs::PortMirrorSpec` `crates/orbivisor-types/src/port_mirror.rs::PortMirrorSpec::validate` `crates/orbivisor-types/src/port_mirror.rs::MirrorDirection` | `crates/orbivisor-types/src/port_mirror/tests.rs::storage_format_and_defaults` `crates/orbivisor-types/src/port_mirror/tests.rs::bad_specs_are_refused` | 시험 |
| 종료 시각과 만료 | `crates/orbivisor-api/src/port_mirrors.rs::check` `crates/orbivisor-api/src/port_mirrors.rs::Loaded::view` `crates/orbivisor-types/src/port_mirror.rs::PortMirrorSpec::expired` `crates/orbivisor-types/src/port_mirror.rs::mirror_sources` | `crates/orbivisor-api/tests/port_mirrors.rs::bad_requests_and_limits` `crates/orbivisor-types/src/port_mirror/tests.rs::a_mirrored_copy_is_never_mirrored_again` `crates/orbivisor-types/src/port_mirror/tests.rs::storage_format_and_defaults` | 시험 |
| 저장 개수의 상한 | `crates/orbivisor-api/src/port_mirrors.rs::create_port_mirror` `crates/orbivisor-types/src/port_mirror.rs::MAX_PORT_MIRRORS` | `crates/orbivisor-api/tests/port_mirrors.rs::bad_requests_and_limits` | 시험 |
| 네트워크와 공유하는 VNI | `crates/orbivisor-api/src/port_mirrors.rs::create_port_mirror` `crates/orbivisor-types/src/port_mirror.rs::free_vni` `crates/orbivisor-cluster/src/exclusive.rs::SHARED_VNI_KINDS` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` `crates/orbivisor-cluster/src/state_machine.rs::check_exclusive` | `crates/orbivisor-api/tests/port_mirrors.rs::a_mirror_is_created_changed_and_deleted` `crates/orbivisor-types/src/port_mirror/tests.rs::vnis_avoid_networks_and_other_mirrors` `crates/orbivisor-cluster/src/folders.rs::zone_backings_and_vnis_are_exclusive` | 시험 |
| 교체와 삭제의 버전 검사 | `crates/orbivisor-api/src/port_mirrors.rs::put_port_mirror` `crates/orbivisor-api/src/port_mirrors.rs::delete_port_mirror` `crates/orbivisor-api/src/resources.rs::if_match` | `crates/orbivisor-api/tests/port_mirrors.rs::a_mirror_is_created_changed_and_deleted` | 시험 |
| 감사 상세 | `crates/orbivisor-api/src/port_mirrors.rs::summary` `crates/orbivisor-api/src/port_mirrors.rs::create_port_mirror` `crates/orbivisor-api/src/port_mirrors.rs::put_port_mirror` | — | 코드 |
| 범위와 노드별 보고의 구분 | `crates/orbivisor-api/src/port_mirrors.rs::Loaded::new` `crates/orbivisor-api/src/port_mirrors.rs::Loaded::view` `crates/orbivisor-types/src/port_mirror.rs::mirror_sources` `crates/orbivisor-types/src/flow_watch.rs::scope_nics` | `crates/orbivisor-api/tests/port_mirrors.rs::a_mirror_is_created_changed_and_deleted` | 시험 |
| 다시 복사하지 않을 NIC | `crates/orbivisor-types/src/port_mirror.rs::mirror_sources` `crates/orbivisor-types/src/flow_watch.rs::scope_nics` | `crates/orbivisor-types/src/port_mirror/tests.rs::a_mirrored_copy_is_never_mirrored_again` `crates/orbivisor-types/src/port_mirror/tests.rs::tenant_addresses_do_not_hide_a_nic` | 시험 |
| 제거 대기 중인 NIC의 순번 | `crates/orbivisor-types/src/port_mirror.rs::live_nics` `crates/orbivisor-types/src/port_mirror.rs::mirror_sources` `crates/orbivisor-types/src/port_mirror.rs::node_plan` | `crates/orbivisor-types/src/port_mirror/tests.rs::a_nic_still_plugged_in_stays_mirrored` | 시험 |
| NIC와 미러링의 수 제한 | `crates/orbivisor-types/src/port_mirror.rs::mirror_sources` | `crates/orbivisor-types/src/port_mirror/tests.rs::limits_report_what_they_leave_out` | 시험 |
| VM에서 보이는 미러링 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/port_mirrors.rs::list_vm_mirrors` `crates/orbivisor-types/src/port_mirror.rs::mirror_sources` `web/src/sdn/mirrors/vm.ts::useVmMirrors` `web/src/vms/detail/HardwareTab.tsx::HardwareTab` | `crates/orbivisor-api/tests/port_mirrors.rs::only_administrators_copy_traffic` | 시험 |
| 센서의 위치에 따른 복사 | `crates/orbivisor-types/src/port_mirror.rs::running_on` `crates/orbivisor-types/src/port_mirror.rs::node_plan` `crates/orbivisor-driver/src/port_mirror.rs::create` | `crates/orbivisor-types/src/port_mirror/tests.rs::each_node_gets_its_part` `crates/orbivisor-driver/tests/port_mirror.rs::copies_reach_a_sensor_on_the_same_node` `crates/orbivisor-driver/tests/port_mirror.rs::copies_reach_a_sensor_on_another_node` | 시험 |
| 복사할 수 없는 대상 | `crates/orbivisor-types/src/port_mirror.rs::running_on` `crates/orbivisor-types/src/port_mirror.rs::node_plan` | `crates/orbivisor-types/src/port_mirror/tests.rs::problems_are_reported_where_the_source_runs` `crates/orbivisor-types/src/port_mirror/tests.rs::copies_do_not_use_an_ipv6_underlay` | 시험 |
| 외부 수집기로 보내는 형식 | `crates/orbivisor-types/src/port_mirror.rs::node_plan` `crates/orbivisor-driver/src/port_mirror.rs::create` | `crates/orbivisor-driver/src/port_mirror.rs::collectors_may_fragment` `crates/orbivisor-driver/tests/port_mirror.rs::copies_leave_for_a_collector` | 시험 |
| 미러 장치의 준비 순서 | `crates/orbivisor-driver/src/port_mirror.rs::create` `crates/orbivisor-driver/src/port_mirror.rs::device_plan` | `crates/orbivisor-driver/src/port_mirror.rs::a_sender_is_limited_before_it_goes_up` `crates/orbivisor-driver/src/port_mirror.rs::a_receiver_redirects_before_it_goes_up` `crates/orbivisor-driver/src/port_mirror.rs::a_pair_keeps_both_ends` | 시험 |
| 복사 필터와 기존 속도 제한 | `crates/orbivisor-driver/src/port_mirror.rs::tap_commands` `crates/orbivisor-driver/src/port_mirror.rs::parse_filters` `crates/orbivisor-driver/src/net.rs::IpRoute::sync_mirrors` `crates/orbivisor-types/src/port_mirror.rs::node_plan` | `crates/orbivisor-driver/src/port_mirror.rs::taps_change_only_where_they_differ` `crates/orbivisor-driver/src/port_mirror.rs::reads_only_mirror_filters` `crates/orbivisor-driver/tests/port_mirror.rs::copies_reach_a_sensor_on_another_node` | 시험 |
| 노드의 재계산과 정리 | `crates/orbivisord/src/port_mirror.rs::MirrorAgent::spawn` `crates/orbivisord/src/port_mirror.rs::Agent::run` `crates/orbivisord/src/port_mirror.rs::Agent::tick` `crates/orbivisord/src/port_mirror.rs::changed` `crates/orbivisord/src/port_mirror.rs::MirrorAgent::shutdown` | — | 코드 |
| 장치·필터·방화벽 문제 보고 | `crates/orbivisord/src/port_mirror.rs::report` `crates/orbivisord/src/port_mirror.rs::Agent::closed_port` `crates/orbivisord/src/port_mirror.rs::Agent::write` `crates/orbivisor-driver/src/net.rs::IpRoute::sync_mirrors` | `crates/orbivisord/src/port_mirror.rs::problems_land_on_their_mirror` | 시험 |
| 노드별 전송량과 폐기량 | `crates/orbivisor-driver/src/port_mirror.rs::mirror_traffic` `crates/orbivisord/src/port_mirror.rs::Agent::count` `crates/orbivisor-api/src/prometheus.rs::render` | `crates/orbivisor-driver/src/port_mirror.rs::traffic_counts_only_the_limit_of_mirror_devices` `crates/orbivisor-api/src/prometheus.rs::renders_standby_lines` | 시험 |
| 노드 단위 미러링 실패 경보 | `crates/orbivisor-api/src/alerts/engine.rs::mirror_findings` `crates/orbivisor-types/src/alert.rs::default_safety_rules` | `crates/orbivisor-api/tests/alerts.rs::a_node_that_cannot_copy_raises_port_mirror_failed` `crates/orbivisor-types/src/alert.rs::port_mirror_condition` | 시험 |
| CLI의 원본·대상과 변경 범위 | `crates/orbivisorctl/src/port_mirror.rs::CreateArgs` `crates/orbivisorctl/src/port_mirror.rs::UpdateArgs` `crates/orbivisorctl/src/port_mirror.rs::create_body` `crates/orbivisorctl/src/port_mirror.rs::nic_of` `crates/orbivisorctl/src/port_mirror.rs::run` | — | 코드 |
| CLI의 결과 표시 | `crates/orbivisorctl/src/port_mirror.rs::run` `crates/orbivisorctl/src/port_mirror.rs::row` `crates/orbivisorctl/src/port_mirror.rs::print_one` `crates/orbivisorctl/src/port_mirror.rs::problem` | `crates/orbivisorctl/src/port_mirror.rs::a_mirror_shows_what_is_wrong_and_what_is_left_out` | 시험 |
| 웹의 상태 판정과 변경 권한 | `web/src/sdn/mirrors/PortMirrorsPage.tsx::PortMirrorsPage` `web/src/sdn/mirrors/api.ts::mirrorState` `web/src/sdn/mirrors/api.ts::useMirrors` `web/src/help/diagramIds.ts` `web/src/help/diagrams/index.tsx` | `web/src/sdn/mirrors/PortMirrorsPage.test.tsx` | 시험 |
| 웹의 편집과 버전 조건 | `web/src/sdn/mirrors/PortMirrorsPage.tsx::MirrorSheet` `web/src/sdn/mirrors/PortMirrorsPage.tsx::PortMirrorsPage` `web/src/sdn/mirrors/api.ts::mirrorErrors` `web/src/sdn/mirrors/api.ts::mirrorSpec` `web/src/sdn/mirrors/api.ts::mirrorNics` | `web/src/sdn/mirrors/PortMirrorsPage.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 183의 `docs/superpowers/specs/2026-12-29-plan183-port-mirror-design.md` §2~8과 `docs/guide/network.md#포트-미러링`을 대조했다. 원본은 계획 89의 범위를 공유한다.
- **문서와 코드의 차이**:
  - 안내서와 달리 삭제의 감사 상세에는 이름만 붙는다(대장 `D-1425`). 설계 §3의 `nic`은 API에서 `source_mac`이며 CLI가 순번을 바꾼다(대장 `D-1426`).
  - 설계 §4의 한 수집기 한 번호는 GRE와 ERSPAN을 나눠 적용한다(대장 `D-1427`). §6의 경보 대상은 미러링이 아니라 노드 단위다(대장 `D-1428`).
  - 안내서의 수집기 주소 제외는 물리망에 닿는 쪽에 적용한다. 설계 §4와 같이 테넌트 네트워크에서는 같은 주소도 원본에 남는다(대장 `D-1429`).
- **시험이 없는 시나리오**: 조회 권한의 경계, 섞인 판에서 교체, 범위 크기와 폴더 종류, 사용자 모드 NIC, 노드 연결 주소, 만료 뒤 조회와 저장 수, 조건부 삭제, 레이블 변경, 웹의 하드웨어 탭 표시, 실행 위치 변경, 센서 노드에 로컬 원본도 있을 때 IPv4 주소 누락, 수신 포트의 장치 선택, 보고 저장 조건, 지표의 장치별 합산, 기본 경보 시간과 오프라인·만료 제외, CLI 목록, 웹의 권한·간격·시간 상한·삭제 조건은 코드로 확인했다.
- **시험 범위**: `crates/orbivisor-driver/tests/port_mirror.rs`는 Linux의 `net-it` 기능과 root 권한이 필요한 이름공간 시험이다. 웹 시험은 `serve`와 `MIRROR`로 준비하고 별도의 `it`에서 표시와 요청 본문을 단언한다. 실제 노드 사이의 이동과 암호화를 결합한 전송은 이 검토에서 재현하지 않았다.
- **다루지 않는 것**: 범위를 고르는 공통 규칙은 `flow-watches`, VXLAN 네트워크의 VNI 선택은 `networks`, 노드 간 터널의 암호화는 `wire-encryption`, 감사 저장은 `audit-recording`, 기본 경보 규칙은 `alert-defaults`가 다룬다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(대장 `Q-1984`): 다른 클러스터의 장치를 보존한다는 주석과 달리 만들 이름이 같으면 다른 별칭도 삭제 후보에 든다. `crates/orbivisor-driver/src/port_mirror.rs::device_plan`, `crates/orbivisor-driver/src/net.rs::IpRoute::sync_mirrors`.
  - 결함 의심(대장 `Q-1985`): CLI는 읽은 스펙을 수정해 통째로 보내지만 웹과 달리 읽은 revision을 보내지 않아 그 사이의 변경을 덮을 수 있다. `crates/orbivisorctl/src/port_mirror.rs::run`, `crates/orbivisorctl/src/client.rs::Client::put`, `crates/orbivisor-api/src/port_mirrors.rs::put_port_mirror`.
  - 결함 의심(대장 `Q-1986`): 다른 미러링 둘을 동시에 교체하면 양쪽의 세션 검사가 모두 먼저 끝날 수 있다. 저장소에서 VNI만 독점 검사하므로 같은 수집기의 같은 번호가 겹칠 여지가 있다. `crates/orbivisor-api/src/port_mirrors.rs::check_session`, `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values`.
  - 결함 의심(대장 `Q-1987`): 제거 대기 중에는 실제 순번으로 계산한 원본을 웹이 스펙 순번에 표시해 다른 NIC에 표시하거나 빠뜨릴 수 있다. `crates/orbivisor-types/src/port_mirror.rs::live_nics`, `web/src/sdn/mirrors/vm.ts::useVmMirrors`, `web/src/vms/detail/HardwareTab.tsx::HardwareTab`.

- **시험이 없는 시나리오** — 빈 목록의 그림·도움말 연결은 웹 구현에서 확인했다.
