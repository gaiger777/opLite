# sdn-chassis

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 65, 67, 89, 92, 186 · 안내서 `docs/guide/network.md#설정하기`

## Purpose

SDN chassis는 OVS와 `ovn-controller`를 돌려 SDN 네트워크의 NIC가 있는 VM을 받을 수 있는 노드다. 이 capability는 관리자가 노드에 chassis를
까는 일, 노드가 그 설정과 상태를 유지하는 일, 클러스터 리더가 Raft의 기록을 OVN northbound DB(NB)로 옮기는 방식과 그 이상을 알리는 경보,
중앙에 붙을 때의 신원 확인과 경보용 관찰 읽기를 정한다. NB는 Raft에서 다시 만들 수 있는 파생물이고, 행마다 무엇을 쓰는지는 각 자원의 스펙이 정한다.

## Requirements

### Requirement: 설치 요청은 노드마다 Task 하나를 만든다

API는 `cluster.admin`을 가진 사용자의 `POST /sdn/chassis`에서 `nodes`와 `all` 가운데 정확히 하나를 받아, 고른 노드마다 그 노드를 대상으로 하는
Task `sdn-chassis-install`을 하나씩 만들고 202로 답해야 한다(SHALL).

#### Scenario: 같은 노드를 두 번 적었다

- **WHEN** `{"nodes": ["node1", "node1"]}`로 `POST /sdn/chassis`를 부른다
- **THEN** 202이고 답의 배열에 Task가 하나 있다

#### Scenario: `nodes`와 `all`을 함께 적었다

- **WHEN** `{"all": true, "nodes": ["node1"]}`로 부른다
- **THEN** 400이고 Task를 만들지 않는다

#### Scenario: 둘 다 적지 않았다

- **WHEN** `{}`로 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 읽기만 하는 사용자

- **GIVEN** 역할이 `viewer`인 사용자가 있다
- **WHEN** `{"all": true}`로 부른다
- **THEN** 403이다

#### Scenario: 설치가 끝나지 않은 노드에 다시 요청한다

- **GIVEN** `n1`의 `sdn-chassis-install`이 아직 돌고 있다
- **WHEN** `{"nodes": ["n1"]}`로 부른다
- **THEN** 202이고 `n1`의 Task가 하나 더 생긴다(중앙 작업과 달리 409 `sdn_busy`로 거절하지 않는다)
- **AND** 새 Task는 앞 Task가 끝난 뒤에 돈다

#### Scenario: 감사 기록

- **WHEN** 관리자가 `{"nodes": ["n1", "n2"]}`로 부른다
- **THEN** 감사 기록의 상세는 `sdn chassis install n1,n2`다

### Requirement: 모든 노드에 깔기는 준비된 chassis와 오프라인 노드를 건너뛴다

API는 `all`이 참이면 위트니스, macOS 노드, 상태가 이미 `ready`인 chassis를 빼고 남은 온라인 노드마다 Task를 만들고, 건너뛴 오프라인 노드가 있으면
그 이름을 202 응답의 헤더 `orbivisor-warning`으로 알려야 한다(SHALL).

#### Scenario: 오프라인 노드가 섞여 있다

- **GIVEN** 온라인 노드 `n1`과 오프라인 노드 `n2`가 모두 chassis가 아니다
- **WHEN** `{"all": true}`로 부른다
- **THEN** 202이고 Task는 `n1`의 것 하나다
- **AND** `orbivisor-warning`은 `skipped offline nodes: n2; install them when they are back`이다

#### Scenario: `down`인 chassis

- **GIVEN** 온라인 노드 `n3`의 chassis 상태가 `down`이다
- **WHEN** `{"all": true}`로 부른다
- **THEN** `n3`에도 Task를 만든다

#### Scenario: 깔 노드가 없다

- **GIVEN** 온라인 Linux 노드가 모두 `ready`인 chassis다
- **WHEN** `{"all": true}`로 부른다
- **THEN** 400이고 메시지는 `every online Linux node is already a ready SDN (OVN) chassis`다

#### Scenario: 남은 노드가 모두 오프라인이다

- **GIVEN** 온라인 Linux 노드는 모두 `ready`이고, chassis가 아닌 노드 `n2`는 오프라인이다
- **WHEN** `{"all": true}`로 부른다
- **THEN** 400이고 응답에 `orbivisor-warning`이 없어 `n2`를 건너뛴 것을 알리지 않는다

### Requirement: chassis는 준비된 SDN에만 깐다

API와 설치 Task는 SDN의 단계가 `ready`이고 중앙이 하나 이상 있을 때만 chassis를 깔아야 한다(SHALL).

#### Scenario: SDN을 세우지 않았다

- **WHEN** `Sdn` 리소스가 없거나 단계가 `ready`가 아닐 때 `POST /sdn/chassis`를 부른다
- **THEN** 409 `sdn_not_ready`다

#### Scenario: SDN을 모르는 노드가 있다

- **GIVEN** 롤링 업그레이드 중이라 기능 `sdn`을 알리지 않은 노드가 있다
- **WHEN** `POST /sdn/chassis`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: Task가 돌 때 준비되지 않았다

- **GIVEN** SDN의 첫 세우기가 끝나지 않았다
- **WHEN** `sdn-chassis-install` Task가 실행된다
- **THEN** Task는 `SDN (OVN) is not ready yet`으로 실패하고 노드에 아무것도 깔지 않는다

### Requirement: chassis가 될 수 있는 온라인 노드만 받는다

API는 `nodes`에 적은 노드가 없거나, 위트니스이거나, macOS이거나, underlay 주소가 없으면 400으로, 오프라인이면 409 `node_offline`으로 요청 전체를
거절해야 한다(SHALL).

#### Scenario: 위트니스

- **WHEN** 위트니스 `w1`을 `nodes`에 적는다
- **THEN** 400이고 메시지에 `is a witness and cannot run OVN`이 있다

#### Scenario: underlay 주소가 없는 노드

- **WHEN** `status.underlay`가 없는 노드를 `nodes`에 적는다
- **THEN** 400이고 메시지는 `[network] underlay`를 정하라고 한다

#### Scenario: 유지보수 중인 노드

- **GIVEN** 온라인 노드 `n1`이 유지보수 중이다
- **WHEN** `{"nodes": ["n1"]}`로 부른다
- **THEN** 202다(중앙과 달리 유지보수를 막지 않는다)

### Requirement: 설치 Task는 한 노드에서 차례로, 시간 제한 없이 돈다

노드는 `sdn-chassis-install`을 자기 노드의 다른 SDN Task와 같은 줄에서 차례로 돌리고, 진행률 단계를 `checking`, `installing-packages`, `writing-tls`,
`configuring-chassis` 순으로 알리며, 작업 시간 제한으로 끊지 않아야 한다(SHALL).

#### Scenario: 중앙이 아닌 노드에 깐다

- **GIVEN** 중앙이 `10.0.0.9`와 `10.0.0.10`이고 Debian 계열 노드에 `openvswitch-switch`만 깔려 있다
- **WHEN** 그 노드에서 `sdn-chassis-install`을 돌린다
- **THEN** `ovn-host`를 깔고 `ovn-remote`를 `ssl:10.0.0.9:6642,ssl:10.0.0.10:6642`로 두고 `ovn-host.service`와 `ovn-controller.service`를 켠 뒤 성공한다
- **AND** 배포판의 중앙 단위는 끄거나 가리지 않고, SDN의 중앙 작업 자리(`pending`)도 잡지 않는다

#### Scenario: 노드 둘에 함께 깐다

- **WHEN** 노드 `n1`, `n2`의 Task가 함께 만들어진다
- **THEN** 두 Task는 각자의 노드에서 서로 기다리지 않고 돈다

### Requirement: 다른 OVN이 쓰는 노드는 건드리지 않는다

설치 Task는 노드의 로컬 OVS에 다른 Orbivisor 클러스터의 표시나 표시 없는 `ovn-remote`가 있거나, 이 SDN의 것이 아닌 중앙 DB가 있거나, 배포판 NB DB에
논리 스위치가 들었거나 그 DB가 클러스터 DB이면, 꾸러미를 깔거나 설정을 바꾸기 전에 원인 코드 `sdn_foreign_ovn`으로 실패해야 한다(SHALL).

#### Scenario: 다른 OVN 배포의 chassis

- **GIVEN** 노드의 `external_ids`에 `orbivisor-cluster`가 없고 `ovn-remote`가 `tcp:10.0.0.9:6642`다
- **WHEN** 설치 Task가 확인 단계를 돈다
- **THEN** 메시지에 `another OVN deployment`와 `tcp:10.0.0.9:6642`가 있는 오류로 실패한다

#### Scenario: 다른 Orbivisor 클러스터의 chassis

- **GIVEN** `external_ids:orbivisor-cluster`가 이 클러스터의 태그와 다르다
- **WHEN** 설치 Task가 돈다
- **THEN** 메시지에 `another Orbivisor cluster`가 있는 오류로 실패한다

#### Scenario: 꾸러미가 막 깔린 노드

- **GIVEN** 노드의 `external_ids`에 배포판이 만든 무작위 `system-id`만 있다
- **WHEN** 설치 Task가 확인 단계를 돈다
- **THEN** 거절하지 않고 이어 간다

#### Scenario: 이미 이 클러스터의 chassis

- **GIVEN** `external_ids:orbivisor-cluster`가 이 클러스터의 태그다
- **WHEN** 다시 설치한다
- **THEN** 거절하지 않고 이어 간다

#### Scenario: 배포판 NB DB가 클러스터 DB다

- **GIVEN** 배포판 자리의 NB DB가 혼자 도는 DB가 아니라 클러스터 DB다
- **WHEN** 설치 Task가 확인 단계를 돈다
- **THEN** 논리 스위치의 수와 관계없이 `is a clustered OVN database`가 든 오류로 실패한다

### Requirement: 배포판 저장소에서 빠진 꾸러미만 깐다

설치 Task는 Debian·RHEL 계열 노드에서 chassis 꾸러미(`[sdn] host_packages`, 기본 `ovn-host`와 `openvswitch-switch`) 가운데 빠진 것만 배포판 꾸러미 관리자로 깔고, 다른 배포판이거나 깐
OVN이 24.03보다 낮으면 원인 코드 `sdn_unsupported_host`로 실패해야 한다(SHALL).

#### Scenario: 이미 다 깔려 있다

- **GIVEN** Debian 계열 노드에 두 꾸러미와 OVN 24.03.8이 깔려 있다
- **WHEN** 설치 Task가 꾸러미 단계를 돈다
- **THEN** `apt-get`을 부르지 않는다

#### Scenario: RHEL 계열이고 저장소에 OVN이 없다

- **GIVEN** RHEL 계열 노드의 켜진 저장소에 `ovn*` 꾸러미가 없다
- **WHEN** 설치 Task가 꾸러미 단계를 돈다
- **THEN** 먼저 `centos-release-nfv-openvswitch`를 깔아 저장소를 더하고, 판이 든 이름(예: `ovn26.03-host`, `openvswitch3.5`)으로 깐 뒤 `openvswitch.service`를 켠다
- **AND** 저장소를 더하지 못하면 원인 코드 `sdn_no_ovn_packages`로 실패한다

#### Scenario: 지원하지 않는 배포판

- **GIVEN** 노드가 Arch Linux다
- **WHEN** 설치 Task가 꾸러미 단계를 돈다
- **THEN** 꾸러미 명령을 부르지 않고 `Debian/Ubuntu and RHEL-family`가 든 오류로 실패한다

#### Scenario: OVN이 낮다

- **GIVEN** 깔린 OVN이 23.09.1이다
- **WHEN** 설치 Task가 꾸러미 단계를 돈다
- **THEN** `23.09.1 is too old`가 든 오류로 실패한다

#### Scenario: 꾸러미 명령이 실패한다

- **WHEN** `apt-get install`이 실패하거나 `[sdn] install_timeout_secs`(기본 1800초)를 넘긴다
- **THEN** 원인 코드 `package_install_failed`로 실패한다

#### Scenario: RHEL 계열이고 OVN이 이미 깔려 있다

- **GIVEN** RHEL 계열 노드에 `ovn24.03-host`가 깔려 있고 OVS는 없으며, 저장소에 더 새 OVN과 `openvswitch3.5`가 있다
- **WHEN** 설치 Task가 꾸러미 단계를 돈다
- **THEN** OVN은 깔린 24.03을 그대로 쓰고, OVS는 저장소에서 3.3 이상의 가장 새 판인 `openvswitch3.5`를 깐다
- **AND** 3.3 이상의 OVS가 저장소에 없으면 원인 코드 `sdn_no_ovn_packages`로 실패한다

#### Scenario: 이미 중앙인 노드

- **GIVEN** 노드가 SDN의 중앙이다
- **WHEN** 그 노드에 chassis를 설치한다
- **THEN** 중앙 꾸러미(`[sdn] central_packages`, 기본 `ovn-central`, `ovn-host`, `openvswitch-switch`) 가운데 빠진 것을 깔고 배포판 NB DB를 한 번 더 확인한다
- **AND** 배포판의 중앙 단위는 끄거나 가리지 않는다

#### Scenario: 설정 값이 틀렸다

- **WHEN** `[sdn]`의 `install_timeout_secs`나 `refresh_secs`가 0이거나 모르는 칸이 있다
- **THEN** orbivisord는 설정을 거절한다

### Requirement: chassis의 OVN 판은 SDN의 판과 같아야 한다

설치 Task는 노드의 OVN 주·부 판이 SDN의 판과 다르면 원인 코드 `sdn_release_mismatch`로 실패하고 chassis로 구성하지 않아야 한다(SHALL).

#### Scenario: 고침 판만 다르다

- **GIVEN** SDN의 판이 24.03.2다
- **WHEN** OVN 24.03.8이 깔린 노드에 설치한다
- **THEN** 판 확인을 지난다

#### Scenario: 부 판이 다르다

- **GIVEN** SDN의 판이 24.03.8이다
- **WHEN** OVN 24.09.1이 깔린 노드에 설치한다
- **THEN** `has OVN 24.09.1 but the SDN runs OVN 24.03.8`이 든 오류로 실패한다

#### Scenario: RHEL 계열 저장소에 SDN의 판이 없다

- **GIVEN** OVN이 깔리지 않은 RHEL 계열 노드이고 SDN의 판은 24.03.8인데 저장소에는 다른 판만 있다
- **WHEN** 설치한다
- **THEN** 꾸러미를 깔지 않고 실패한다

### Requirement: 막힌 포트와 남의 포트는 경고로만 남긴다

설치 Task는 firewalld가 OVN 포트를 막고 있거나 `br-int`에 Orbivisor가 붙이지 않은 포트가 있으면, 설정을 고치거나 실패하지 않고 성공한 Task의 경고로 알려야 한다(SHALL).

#### Scenario: firewalld가 Geneve를 막는다

- **GIVEN** firewalld가 돌고, underlay 인터페이스 `enp1s0`의 zone `public`이 6081/udp를 받지 않는다
- **WHEN** 중앙이 아닌 노드에 설치한다
- **THEN** 경고에 `6081/udp`와 그 포트를 여는 `firewall-cmd` 명령이 있다
- **AND** 이미 중앙이거나 SDN의 첫 세우기를 맡은 노드면 6641~6645/tcp도 함께 본다

#### Scenario: firewalld가 꺼졌거나 zone이 모두 받는다

- **WHEN** firewalld가 없거나 돌지 않거나, zone의 target이 `ACCEPT`다
- **THEN** 포트 경고가 없다

#### Scenario: `br-int`에 남의 포트가 있다

- **GIVEN** `br-int`에 이 클러스터의 표시가 없는 포트 `vnet7`과 OVN 터널 포트 `ovn-1a2b3c-0`이 있다
- **WHEN** 설치한다
- **THEN** 경고는 `br-int already has ports Orbivisor did not add: vnet7`이고 두 포트는 그대로 남는다

### Requirement: chassis는 노드 id로 등록하고 모든 중앙에 Geneve로 붙는다

설치 Task는 로컬 OVS의 `external_ids`에 `system-id`를 노드의 UUID로, `ovn-remote`를 모든 중앙의 SB 주소로, `ovn-encap-type`을 `geneve`로, `ovn-encap-ip`를 노드의
underlay 주소로, `orbivisor-cluster`를 클러스터 태그로 두고 `ovn-controller`를 켜야 한다(SHALL).

#### Scenario: 새로 깐 노드

- **GIVEN** 중앙이 `10.0.0.1`, `10.0.0.2`이고 노드의 underlay가 `10.1.0.5`다
- **WHEN** chassis를 구성한다
- **THEN** `ovn-remote`는 `ssl:10.0.0.1:6642,ssl:10.0.0.2:6642`, `ovn-encap-ip`는 `10.1.0.5`, `system-id`는 노드 UUID다
- **AND** OVS가 다시 켜져도 같은 id를 쓰도록 `system-id.conf`도 노드 UUID로 바꾼다

#### Scenario: 값이 이미 맞다

- **WHEN** 모든 값이 맞는 노드를 다시 구성한다
- **THEN** `external_ids`를 다시 쓰지 않고 단위만 켠다

#### Scenario: RHEL 계열

- **WHEN** RHEL 계열 노드를 구성한다
- **THEN** `ovn-host.service` 없이 `ovn-controller.service`만 켠다

### Requirement: 노드는 이 클러스터의 chassis인 자기 설정을 맞춘다

노드의 SDN 에이전트는 로컬 OVS에 이 클러스터의 표시가 있을 때만, 중앙 목록이나 underlay 주소가 바뀌면 1초 모아서, 바뀐 것이 없어도 `[sdn] refresh_secs`(기본 60초)마다
새 중앙을 채우는 동안을 제외하고 chassis 설정을 다시 맞추고 단위는 건드리지 않아야 한다(SHALL).

#### Scenario: 중앙이 늘었다

- **GIVEN** chassis의 `ovn-remote`가 `ssl:10.0.0.1:6642`이고 중앙 목록에 `10.0.0.2`가 더해졌다
- **WHEN** 에이전트가 맞춘다
- **THEN** `ovn-remote`가 `ssl:10.0.0.1:6642,ssl:10.0.0.2:6642`가 된다

#### Scenario: 이 클러스터의 chassis가 아니다

- **GIVEN** OVN 프로그램은 있지만 `external_ids`에 이 클러스터의 표시가 없다
- **WHEN** 에이전트가 맞춘다
- **THEN** OVS 설정과 단위를 바꾸지 않고 chassis 상태를 `missing`으로 알린다

#### Scenario: underlay 주소가 없어졌다

- **GIVEN** 이 클러스터의 chassis인 노드에서 `status.underlay`가 없어졌다
- **WHEN** 에이전트가 맞춘다
- **THEN** `ovn-encap-ip`를 비롯한 chassis 설정을 그대로 두고 `status.sdn.error`에 `this node has no underlay address`를 알린다

#### Scenario: 한 단계가 실패했다

- **WHEN** chassis 설정 맞추기가 실패한다
- **THEN** 남은 포트 지우기 같은 나머지 단계는 이어 가고, 실패한 단계마다의 까닭을 `; `로 이어 `status.sdn.error`에 알린다

#### Scenario: SDN을 세우지 않은 클러스터

- **GIVEN** `Sdn` 리소스가 없다
- **WHEN** 에이전트가 돈다
- **THEN** 노드에서 어떤 명령도 부르지 않는다

#### Scenario: OVS를 일시적으로 읽지 못한다

- **WHEN** 이전에 `status.sdn.ovn_tls`를 보고한 노드가 `external_ids`를 읽지 못한다
- **THEN** 중앙 목록에 없더라도 TLS 상태를 계속 맞춘다. OVS 표식을 확인하지 못한 채 일반 chassis 설정을 덮어쓰지는 않는다

#### Scenario: 새 SB가 비었다

- **WHEN** 중앙이 바뀌었지만 `status.filling`이 참이다
- **THEN** 에이전트는 새 중앙으로 `ovn-remote`를 바꾸지 않는다

### Requirement: 노드는 SB 연결과 등록으로 chassis 상태를 정한다

노드는 OVN이 깔리지 않았거나 읽은 로컬 OVS 설정에 이 클러스터의 표시가 없으면 chassis 상태를 `missing`으로, 표시가 있으면 `ovn-controller`가 SB에 붙지 않았을 때 `down`,
붙었지만 SB에 자기 `Chassis` 행이 없을 때 `configuring`, 그 밖에는 `ready`로 알려야 한다(SHALL).

#### Scenario: 준비된 chassis

- **GIVEN** `ovn-controller`가 SB에 `connected`이고 SB에 노드 UUID 이름의 `Chassis` 행이 있다
- **WHEN** 에이전트가 상태를 읽는다
- **THEN** `chassis`는 `ready`이고 `encap_ip`와 OVN·OVS 판도 알린다

#### Scenario: SB에 붙지 못했다

- **WHEN** `ovn-controller`의 연결 상태가 `connected`가 아니다
- **THEN** `chassis`는 `down`이다(프로세스가 도는지는 가리지 않는다)

#### Scenario: 아직 등록되지 않았다

- **WHEN** SB에 붙었지만 자기 `Chassis` 행이 없다
- **THEN** `chassis`는 `configuring`이다

#### Scenario: SB의 행을 읽지 못했다

- **WHEN** `ovn-controller`는 `connected`인데 SB의 `Chassis` 행 조회가 실패한다
- **THEN** 연결만 보고 `chassis`를 `ready`로 알린다

#### Scenario: OVN이 깔리지 않은 노드

- **WHEN** 노드에 `ovn-controller`나 `ovs-vsctl`이 없다
- **THEN** `chassis`는 `missing`이고 오류가 없다

### Requirement: SDN 상태는 모든 노드가 알 때만 기록한다

노드는 다른 모든 노드가 기능 `sdn`을 알릴 때만, 그리고 값이 달라졌을 때만 `status.sdn`을 써야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 기능 `sdn`을 알리지 않는 노드 `n2`가 있다
- **WHEN** 에이전트가 읽은 상태가 `ready`다
- **THEN** 자기 노드의 `status.sdn`을 쓰지 않는다
- **AND** `n2`가 `sdn`을 알리면 다음 검사에서 쓴다

#### Scenario: 값이 같다

- **WHEN** 읽은 상태가 저장된 값과 같다
- **THEN** 노드 기록의 revision이 오르지 않는다

#### Scenario: 뒤에 더해진 칸을 모르는 노드가 있다

- **GIVEN** 모든 노드가 `sdn`을 알리지만 `n2`는 `sdn-routing`을 알리지 않는다
- **WHEN** 에이전트가 읽은 상태를 쓴다
- **THEN** `status.sdn`에서 `physnets`를 비우고 `gateway`를 거짓으로 두고 나머지 칸은 쓴다
- **AND** `sdn-services`를 알리지 않는 노드가 있으면 `lockdown`과 중앙의 상대 주소(`peers`, `raft_peers`)를 뺀다

#### Scenario: 터널 보고 기능이 없는 노드

- **WHEN** 다른 노드 하나가 `sdn`은 알리고 `sdn-failover`는 알리지 않는다
- **THEN** `status.sdn`에 `tunnels_down`과 `tunnels_up`을 싣지 않는다

### Requirement: 장치가 없는 자기 포트만 지운다

에이전트는 이 클러스터의 표시가 있고 장치가 없는(`ofport`가 음수) OVS 포트 가운데, 이 노드에 배정된 VM의 tap과 physnet 연결이 아닌 것만 `br-int`에서 지워야 한다(SHALL).

#### Scenario: 재부팅 뒤에 남은 포트

- **GIVEN** 이 클러스터 표시가 있는 포트 `optap0`의 장치가 없고 그 VM은 이 노드에 없다
- **WHEN** 에이전트가 맞춘다
- **THEN** `br-int`에서 `optap0`을 지운다

#### Scenario: 이 노드에 배정된 VM의 포트

- **GIVEN** 같은 포트가 이 노드에 배정된 VM의 tap이다
- **WHEN** 에이전트가 맞춘다
- **THEN** 포트를 남긴다

#### Scenario: 표시가 없는 포트

- **WHEN** 관리자가 붙인 포트에 이 클러스터 표시가 없다
- **THEN** 장치가 없어도 지우지 않는다

### Requirement: 지운 노드의 SB chassis 행을 지운다

이름이 UUID인데 Raft의 노드 목록에 없는 SB `Chassis`·`Chassis_Private` 행은, 누가 붙였는지와 관계없이, 모든 노드가 기능 `sdn-services`를 알리면 SB가 Raft 리더인 중앙 노드의
에이전트가, 모르는 노드가 있으면 동기화하는 리더가 지워야 한다(SHALL).

#### Scenario: 모든 노드가 `sdn-services`를 안다

- **GIVEN** 지운 노드의 `Chassis` 행이 SB에 남아 있고 중앙 `n1`의 SB가 리더다
- **WHEN** `n1`의 에이전트가 돈다
- **THEN** 그 행을 로컬 소켓으로 지우고 남은 노드의 행은 둔다
- **AND** 동기화하는 리더는 SB에 쓰지 않는다

#### Scenario: 섞인 판

- **GIVEN** `sdn-services`를 알리지 않는 노드가 있다
- **WHEN** 리더가 동기화한다
- **THEN** 리더가 지운 노드의 두 행을 지우고, 중앙의 에이전트는 지우지 않는다

#### Scenario: 관리자가 붙인 chassis

- **GIVEN** SB에 이름이 UUID가 아닌 `admin-chassis` 행이 있다
- **WHEN** 청소가 돈다
- **THEN** 그 행은 남는다

### Requirement: SDN NIC가 있는 VM은 준비된 chassis에만 놓는다

스케줄러는 SDN 네트워크의 NIC가 하나라도 있는 VM을 chassis 상태가 `ready`인 노드에만 놓아야 한다(SHALL).

#### Scenario: 준비된 노드가 가장 작다

- **GIVEN** 메모리가 많은 순서로 chassis가 아닌 노드, `configuring`, `down`, `ready`인 노드가 있다
- **WHEN** SDN 네트워크 `tenant`의 NIC가 있는 VM을 놓는다
- **THEN** 가장 작은 `ready` 노드에 놓는다

#### Scenario: 준비된 노드가 없다

- **WHEN** `ready`인 노드가 없다
- **THEN** 놓을 노드가 없고, 까닭은 `is not a ready SDN (OVN) chassis for the VM's SDN networks`다

#### Scenario: SDN NIC가 없는 VM

- **WHEN** 단순 네트워크의 NIC만 있는 VM을 놓는다
- **THEN** chassis 상태를 보지 않는다

### Requirement: 온라인 chassis가 준비되지 않으면 `sdn_chassis_down`이 참이다

리더는 경보 조건 `sdn_chassis_down`을 준비된 SDN의 chassis 노드마다 보아, 온라인 노드의 상태가 `down`이나 `configuring`이면 참으로, 오프라인 노드면 모름으로
판정해야 한다(SHALL).

#### Scenario: 상태마다의 판정

- **GIVEN** 온라인 노드 `n1`은 `ready`, `n2`는 `down`, `n3`은 `configuring`, `n5`는 `missing`이고 오프라인 노드 `n4`의 마지막 상태는 `down`이다
- **WHEN** 리더가 조건을 본다
- **THEN** `n1`은 거짓, `n2`와 `n3`은 참, `n4`는 모름이고 `n5`는 대상이 아니다

#### Scenario: SDN이 준비되지 않았다

- **WHEN** `Sdn`의 단계가 `ready`가 아니다
- **THEN** 대상이 없다

### Requirement: NB에는 준비된 SDN의 지금 리더만 쓴다

클러스터 리더는 SDN의 단계가 `ready`일 때만 NB에 쓰고, 쓰기마다 자기 Raft 임기를 담은 토큰을 `NB_Global`에 남기며, NB에 더 큰 임기의 토큰이 있으면 아무것도 쓰지
않아야 한다(SHALL).

#### Scenario: SDN이 준비되지 않았다

- **GIVEN** `Sdn`이 없거나 단계가 `bootstrapping`이다
- **WHEN** 리더의 차례가 온다
- **THEN** NB에 트랜잭션을 보내지 않는다

#### Scenario: 더 새 임기의 토큰

- **GIVEN** 이 리더의 임기보다 1 큰 임기의 토큰이 NB에 있다
- **WHEN** 리더의 차례가 온다
- **THEN** NB의 행과 토큰을 바꾸지 않고 동기화 기록도 쓰지 않는다

#### Scenario: 읽은 뒤에 새 리더가 썼다

- **GIVEN** 옛 리더가 NB를 읽은 뒤 새 리더가 토큰을 바꿨다
- **WHEN** 옛 리더가 쓰기를 보낸다
- **THEN** 트랜잭션이 통째로 실패하고 NB는 바뀌지 않는다

#### Scenario: Raft를 읽지 못했다

- **WHEN** 리더가 Raft의 최신 상태를 확인하지 못한다
- **THEN** 그 차례를 건너뛰고 NB에서 아무것도 지우지 않는다

### Requirement: 리더는 변경을 0.5초 모으고 평소 60초마다 맞춘다

리더는 리더가 된 직후, NB의 내용에 쓰이는 리소스가 바뀌면 0.5초 기다렸다 그때까지의 변경을 함께, 바뀐 것이 없어도 평소 60초마다(새 중앙을 채우는 동안은 2초마다) NB를 맞추고,
논리 포트와 라우터 행에 쓰는 칸이 그대로인 VM·노드 쓰기로는 맞추지 않아야 한다(SHALL).

#### Scenario: 네트워크를 만들고 지운다

- **WHEN** SDN 네트워크 `a`를 만들었다가 지운다
- **THEN** 60초를 기다리지 않고 논리 스위치 `opl-<네트워크 id>`가 생겼다가 사라진다

#### Scenario: 상관없는 VM 기록

- **GIVEN** SDN NIC가 있는 VM이 있다
- **WHEN** 그 VM의 `status.last_error`만 세 번 바뀐다
- **THEN** 리더는 NB를 다시 읽지 않는다

#### Scenario: 라우터 행에 쓰이는 노드의 칸

- **WHEN** 노드의 게이트웨이 우선순위, 유지보수, 준비된 physnet, `online`, `tunnels_down` 가운데 하나가 바뀌거나 노드를 지운다
- **THEN** 리더는 0.5초 뒤 NB를 맞춘다
- **AND** 5초마다의 검사 결과처럼 그 밖의 칸만 바뀐 노드 쓰기로는 맞추지 않는다

### Requirement: 리더는 자기 표시가 있는 행만 Raft대로 되돌린다

리더는 `external_ids`에 `orbivisor:cluster=<클러스터 태그>`가 있는 NB 행만 읽어, 빠지거나 달라진 것은 Raft대로 되돌리고 Raft에 없는 것은 지우며, 표시가 없는
행은 바꾸거나 지우지 않아야 한다(SHALL).

#### Scenario: 누가 스위치를 지웠다

- **GIVEN** 네트워크 `a`, `b`의 스위치가 NB에 있다
- **WHEN** NB가 다시 뜨고 `a`의 스위치가 지워진 뒤 리더의 차례가 온다
- **THEN** 트랜잭션 하나로 `a`의 스위치를 다시 만든다

#### Scenario: 관리자가 만든 스위치

- **GIVEN** 관리자가 표시 없이 만든 스위치 `admin`이 있다
- **WHEN** 네트워크 `a`를 지우고 리더가 맞춘다
- **THEN** `a`의 스위치는 사라지고 `admin`은 남는다

#### Scenario: 우리 스위치 안의 관리자 포트

- **GIVEN** 관리자가 네트워크 `a`의 스위치 안에 표시 없는 포트를 넣었다
- **WHEN** 네트워크 `a`가 그대로인 채 리더가 맞춘다
- **THEN** 그 포트를 빼지 않는다

#### Scenario: 이미 맞다

- **WHEN** NB의 자기 행이 모두 Raft와 같다
- **THEN** 트랜잭션을 보내지 않는다

### Requirement: 한 묶음이 실패해도 나머지는 쓴다

리더는 네트워크·라우터·부하 분산기·보안 그룹 목록마다, 그리고 함께 쓰는 행(원격 그룹의 주소 집합, 기록 상한, 주인 없는 DHCP 행)의 종류마다 트랜잭션을
나누어, NB가 한 묶음을 거절해도 다른 묶음을 쓰고 거절된 묶음의 이름과 까닭을 `sync.error`에 남겨야 한다(SHALL).

#### Scenario: 포트 이름이 겹친 네트워크

- **GIVEN** 관리자의 포트가 네트워크 `n1`이 쓸 포트 이름을 이미 쓰고 있다
- **WHEN** 네트워크 `n1`과 `n2`를 함께 옮긴다
- **THEN** `n1`의 묶음은 실패하고 `n2`의 스위치는 만들어진다

#### Scenario: 실패가 넷 이상이다

- **WHEN** NB가 묶음 다섯을 거절한다
- **THEN** `sync.error`에는 앞의 셋과 `and 2 more`가 있다

#### Scenario: 쓰는 도중 NB의 토큰이 바뀌었다

- **WHEN** 묶음을 쓰는 도중 다른 쓰기가 `NB_Global`의 `external_ids`를 바꾼다
- **THEN** 남은 묶음은 쓰지 않고 다음 차례에 NB를 다시 읽어 맞춘다
- **AND** `sync.error`에는 막힌 묶음의 이름과 `the northbound DB changed while syncing`이 있다
- **AND** `nb_cfg`나 `hv_cfg`만 바뀐 것은 쓰기를 막지 않는다

#### Scenario: 쓰는 도중 연결이 끊겼다

- **WHEN** 묶음 셋 가운데 둘째를 쓰다가 NB 연결이 끊긴다
- **THEN** 셋째는 쓰지 않고, `sync.error`에는 둘째 묶음의 이름만 있다

### Requirement: `nb_cfg`는 트랜잭션마다가 아니라 맞춰 쓸 때마다 1 오른다

리더는 NB에 쓴 차례마다 트랜잭션 수와 관계없이 `NB_Global.nb_cfg`를 1 올리되, 새 부하 분산기를 함께 생긴 새 스위치나 라우터에 붙이느라 같은 차례에 한 번 더
맞춰 쓰면 그 차례에는 2 올려야 한다(SHALL).

#### Scenario: 네트워크 셋을 함께 옮긴다

- **GIVEN** `nb_cfg`가 0이다
- **WHEN** 한 차례에 네트워크 셋을 세 트랜잭션으로 쓴다
- **THEN** `nb_cfg`는 1이고 `sync.nb_cfg`도 1이다

#### Scenario: 새 부하 분산기와 새 스위치·라우터가 함께 생겼다

- **GIVEN** `nb_cfg`가 0이고 NB에 우리 행이 없는데, 네트워크 `t1`과 이를 잇는 라우터 `r1`, `t1`의 부하 분산기 `web`이 있다
- **WHEN** 리더가 한 차례 맞춘다
- **THEN** 행을 만든 뒤 같은 차례에 NB를 다시 읽어 `web`을 스위치와 라우터에 붙이고, `nb_cfg`는 2다
- **AND** 첫 쓰기에 실패한 묶음이 있으면 같은 차례에 다시 맞추지 않는다

#### Scenario: 쓸 것이 없는 차례

- **WHEN** NB의 자기 행이 이미 모두 맞다
- **THEN** `nb_cfg`는 오르지 않는다

### Requirement: 동기화 결과는 달라졌을 때와 60초마다만 기록한다

리더는 차례의 결과(임기, Raft 인덱스, 시각, 오류, `nb_cfg`, `hv_cfg`)를 `Sdn`의 `status.sync`에 남기되, 시각 말고 달라진 것이 없으면 마지막 기록에서 60초가
지났을 때만 써야 한다(SHALL).

#### Scenario: 처음 맞춘 뒤 바뀐 것이 없다

- **GIVEN** 첫 차례가 네트워크 하나를 쓰고 `sync`를 남겼다
- **WHEN** 곧바로 다시 맞춘다
- **THEN** `Sdn`의 revision이 오르지 않는다

#### Scenario: 60초가 지났다

- **GIVEN** 마지막 기록에서 60초가 지났고 결과는 같다
- **WHEN** 리더가 맞춘다
- **THEN** `sync.at`만 지금 시각으로 바꿔 쓴다

#### Scenario: 방금 쓴 차례

- **GIVEN** `nb_cfg`와 `hv_cfg`가 모두 4다
- **WHEN** 리더가 네트워크 하나를 쓴다
- **THEN** `sync.nb_cfg`는 5이고 `sync.hv_cfg`는 쓰기 전에 읽은 4다
- **AND** chassis가 따라잡으면 그 뒤의 차례가 읽은 값으로 바뀐다

### Requirement: NB 리더에 닿지 못하면 아무것도 지우지 않고 오류를 남긴다

리더는 NB의 Raft 리더에 붙지 못하면 NB를 바꾸지 않고 까닭을 `sync.error`에 남기고, 다시 맞추면 그 오류를 지워야 한다(SHALL).

#### Scenario: 듣는 서버가 없다

- **WHEN** 중앙의 NB 포트에 아무도 듣지 않는다
- **THEN** `sync.error`에 `no OVSDB server`가 있다

#### Scenario: 팔로어만 있다

- **WHEN** 닿는 NB 서버가 모두 팔로어다
- **THEN** 팔로어에 쓰지 않고 `not the cluster leader`를 오류로 남긴다

#### Scenario: 리더가 돌아왔다

- **GIVEN** `sync.error`가 있다
- **WHEN** NB 리더가 돌아와 한 차례가 성공한다
- **THEN** `sync.error`가 없어진다

### Requirement: 중앙에는 신원을 확인한 뒤에만 붙는다

리더와 API 노드는 OVN 중앙의 NB·SB에 붙을 때 그 중앙의 고정 인증서를 대조해야 한다(SHALL). 고정본과 맞지 않으면 기존 CA 검증 경로가 남은 동안에만 클러스터 CA나 OVN 전용 CA가 발급했고 이름이 중앙 주소나 노드 주소의 호스트 이름과 맞는 인증서를 받아야 한다(SHALL).

#### Scenario: CA 검증에서 노드 주소가 이름인 중앙

- **GIVEN** 중앙 주소는 `10.1.1.1`이고 그 노드의 주소는 `node1.lan:8006`이며, 서버 인증서의 이름에는 `node1.lan`이 있고 `10.1.1.1`은 없다
- **WHEN** 리더가 그 중앙의 NB에 붙는다
- **THEN** 붙는다

#### Scenario: 이름이 맞지 않는다

- **WHEN** 고정본과 일치하지 않고 서버 인증서에 중앙 주소도 그 노드 주소의 호스트 이름도 없다
- **THEN** TLS 오류로 그 서버를 쓰지 않고 다음 중앙을 본다

#### Scenario: 다른 CA의 서버

- **WHEN** 서버가 고정본과 다르고 두 CA 중 어느 쪽도 발급하지 않은 인증서를 내민다
- **THEN** 이름이 맞아도 붙지 않는다

#### Scenario: 고정한 중앙 인증서

- **WHEN** 해당 중앙에 대해 신뢰한 인증서와 서버가 내민 인증서가 바이트 단위로 일치한다
- **THEN** 자체 서명 인증서여도 받아들인다

#### Scenario: 고정으로 전환을 마쳤다

- **WHEN** 고정 기능이 켜져 있고 OVN 전용 CA가 사라진 상태에서 서버가 고정본과 다른 인증서를 내민다
- **THEN** 이전 CA로 이름이 맞는 인증서도 받지 않는다

### Requirement: 경보용 관찰은 맞추기와 따로 읽는다

리더는 게이트웨이의 지금 주인(NB)과 부하 분산기 건강 검사(SB `Service_Monitor`)를 NB 맞추기와 따로 10초마다, 그리고 맞추기 한 차례가 끝날 때마다 읽어 메모리에만
두고, 둘 가운데 하나라도 읽지 못하면 앞 관찰을 그대로 두어야 한다(SHALL).

#### Scenario: 답하지 않는 SB

- **GIVEN** SB가 연결만 받고 답하지 않아 경보용 관찰 읽기가 막혀 있다
- **WHEN** SDN 네트워크를 만든다
- **THEN** 관찰을 기다리지 않고 NB에 스위치를 쓴다

#### Scenario: 읽던 중앙이 클러스터에서 떨어졌다

- **GIVEN** 관찰을 읽던 SB 서버가 자기 Raft 클러스터에서 떨어졌다고 알린다
- **WHEN** 다음 관찰을 읽는다
- **THEN** 그 연결을 버리고 다른 중앙에 붙으며, 붙을 중앙이 없으면 새 관찰을 적지 않는다
- **AND** 중앙이 다시 클러스터에 붙으면 관찰이 이어진다

#### Scenario: 첫 중앙이 답하지 않는다

- **GIVEN** 관찰 연결이 없고 목록의 첫 중앙이 답하지 않는다
- **WHEN** 관찰을 읽는다
- **THEN** 그 중앙의 연결과 요청을 저마다 2초까지만 기다리고 다음 중앙을 본다

#### Scenario: 읽는 동안 임기가 바뀌었다

- **WHEN** 관찰을 읽는 동안 이 노드의 Raft 임기가 바뀐다
- **THEN** 읽은 것을 적지 않는다

### Requirement: 동기화가 실패하거나 멈추면 `sdn_sync_failed`가 참이다

리더는 준비된 SDN의 `status.sync`에 오류가 있거나 오류 없이 300초 넘게 갱신되지 않았으면 경보 조건 `sdn_sync_failed`를 참으로, `sync`가 아예 없으면 동기화 때문에는 참이 아닌
것으로 판정해야 한다(SHALL).

#### Scenario: 마지막 차례가 실패했다

- **GIVEN** `sync.error`가 `NB unreachable`이다
- **WHEN** 리더가 조건을 본다
- **THEN** 참이고 까닭에 `the last sync failed: NB unreachable`이 있다

#### Scenario: 305초 동안 맞추지 못했다

- **GIVEN** 오류는 없고 `sync.at`이 305초 전이다
- **WHEN** 리더가 조건을 본다
- **THEN** 참이고 까닭에 `no sync for 305 s`가 있다

#### Scenario: 한 번도 맞춘 적이 없다

- **GIVEN** `status.sync`가 없다
- **WHEN** 리더가 조건을 본다
- **THEN** 동기화 때문에는 참이 되지 않는다

### Requirement: CLI는 노드의 Task를 차례로 기다리고 경고를 보인다

`orbivisorctl sdn chassis install`은 노드 이름들이나 `--all`을 받아 만들어진 Task를 하나씩 두 시간까지 기다리며 단계를 stderr에 알리고, 요청과 Task의 경고를
`warning:` 줄로 보이고, 한 Task가 실패하면 그 자리에서 오류로 끝나야 한다(SHALL).

#### Scenario: Task가 경고와 함께 성공했다

- **GIVEN** `n2`의 Task가 `firewalld zone "public" does not allow OVN port(s) 6081/udp` 경고로 성공한다
- **WHEN** `orbivisorctl sdn chassis install n2`를 부른다
- **THEN** stderr에 `warning: firewalld zone "public" does not allow OVN port(s) 6081/udp`가 나온다

#### Scenario: 기다리지 않는다

- **WHEN** `--no-wait`를 준다
- **THEN** 만든 Task마다 한 줄을 알리고 끝난다

#### Scenario: 노드도 `--all`도 없다

- **WHEN** `orbivisorctl sdn chassis install`만 부른다
- **THEN** 요청을 보내지 않고 사용법 오류로 끝난다

#### Scenario: 앞 노드의 설치가 실패했다

- **GIVEN** `n1`과 `n2`의 Task가 만들어졌다
- **WHEN** `n1`의 Task가 실패한다
- **THEN** `task … failed:`가 든 오류로 끝나고 `n2`의 결과는 보이지 않는다
- **AND** `n2`의 Task는 서버에서 이어 돈다

#### Scenario: 두 시간이 지나도 끝나지 않는다

- **WHEN** Task가 두 시간 안에 끝나지 않는다
- **THEN** `stopped waiting for task`가 든 오류로 끝나고 Task는 서버에서 이어 돈다

### Requirement: 웹의 chassis 표는 될 수 없는 노드의 설치를 막는다

웹의 `/sdn` chassis 표는 설정이 끝난 SDN에서 관리자에게만 설치 단추를 보이고, 위트니스·macOS·underlay 없음·오프라인 노드의 단추를 막으며, 깔 수 있는 노드가 남지 않으면
"모든 노드에" 단추도 막아야 한다(SHALL).

#### Scenario: macOS 노드만 남았다

- **GIVEN** `node-a`는 `ready`이고 `node-b`는 macOS다
- **WHEN** 관리자가 `/sdn`을 연다
- **THEN** "모든 노드에" 설치 단추가 막혀 있다

#### Scenario: 상태와 까닭

- **GIVEN** `node-c`의 상태가 `down`이고 오류가 `connection refused`다
- **WHEN** 관리자가 `/sdn`을 연다
- **THEN** `node-c` 줄에 `Down`과 `connection refused`가 보인다

#### Scenario: 읽기만 하는 사용자

- **WHEN** `viewer`가 `/sdn`을 연다
- **THEN** 설치 단추가 없다

#### Scenario: 건너뛴 오프라인 노드와 거절

- **WHEN** 관리자가 "모든 노드에"를 눌렀고 서버가 건너뛴 오프라인 노드를 `orbivisor-warning`으로 알린다
- **THEN** 그 경고를 알림으로 띄우고 만들어진 Task를 노드마다 따라간다
- **AND** 요청이 거절되면 표 위에 까닭을 보인다

### Requirement: 웹의 노드 목록과 상세는 SDN 상태를 보인다

웹의 노드 목록과 노드 상세의 머리는 노드의 chassis 상태를, 중앙이면 NB 역할을 함께 보이고, SDN 상태도 자동 설치 기록도 없는 노드는
목록에 `—`로 보이고, SDN 상태를 알리지 않은 노드의 상세 머리에는 SDN 칸을 두지 않아야 한다(SHALL).

#### Scenario: 노드 목록

- **GIVEN** `node-b`는 `ready`인 chassis이자 NB 리더 중앙이고, `node-c`는 `configuring`, `node-a`는 SDN 상태가 없다
- **WHEN** 노드 목록을 연다
- **THEN** SDN 칸은 `node-b`에 `Ready`와 `central (leader)`, `node-c`에 `Configuring`, `node-a`에 `—`다

#### Scenario: 중앙 목록 밖의 중앙 DB

- **GIVEN** `node-c`가 중앙 목록에 없는데 중앙 DB를 가졌다고 `GET /sdn`의 `strays`에 있다
- **WHEN** 노드 목록을 연다
- **THEN** 역할 대신 `leftover central DB`를 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 설치 요청은 노드마다 Task 하나를 만든다 | `crates/orbivisor-api/src/sdn.rs::install_chassis` `crates/orbivisor-api/src/sdn_ops.rs::install_chassis` `crates/orbivisor-types/src/sdn.rs::SdnChassisRequest` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/tasks/sdn.rs::queue` | `crates/orbivisor-api/tests/sdn.rs::centrals_and_chassis` | 시험 |
| 모든 노드에 깔기는 준비된 chassis와 오프라인 노드를 건너뛴다 | `crates/orbivisor-api/src/sdn_ops.rs::install_chassis` `crates/orbivisor-api/src/sdn.rs::warning_header` | — | 코드 |
| chassis는 준비된 SDN에만 깐다 | `crates/orbivisor-api/src/sdn_ops.rs::install_chassis` `crates/orbivisor-api/src/sdn.rs::require_ready` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/tasks/sdn.rs::require_ready` | `crates/orbivisor-api/tests/sdn_tasks.rs::chassis_install` | 시험 |
| chassis가 될 수 있는 온라인 노드만 받는다 | `crates/orbivisor-api/src/sdn.rs::ovn_node` `crates/orbivisor-api/src/sdn.rs::request_node` | — | 코드 |
| 설치 Task는 한 노드에서 차례로, 시간 제한 없이 돈다 | `crates/orbivisor-api/src/tasks/sdn.rs::install_chassis` `crates/orbivisor-api/src/tasks/sdn.rs::queue` `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-types/src/task.rs::is_sdn` `crates/orbivisor-api/src/tasks.rs::execute` | — | 코드 |
| 다른 OVN이 쓰는 노드는 건드리지 않는다 | `crates/orbivisor-driver/src/ovn/host.rs::check_foreign` `crates/orbivisor-driver/src/ovn/host.rs::check_distro_db` `crates/orbivisor-driver/src/ovn/host.rs::failure_code` | `crates/orbivisor-driver/src/ovn/host/tests.rs::foreign_chassis_configs_are_refused` `crates/orbivisor-driver/src/ovn/host/tests.rs::central_databases_must_be_ours` `crates/orbivisor-driver/src/ovn/host/tests.rs::distro_databases_with_switches_are_refused` | 시험 |
| 배포판 저장소에서 빠진 꾸러미만 깐다 | `crates/orbivisor-driver/src/ovn/host.rs::ensure_packages` `crates/orbivisor-driver/src/ovn/host.rs::dnf_install` `crates/orbivisor-api/src/tasks/sdn.rs::install` `crates/orbivisord/src/config.rs::SdnSection` `crates/orbivisor-driver/src/ovn/host.rs::pick_ovs` `crates/orbivisord/src/config.rs::validate` | `crates/orbivisor-driver/src/ovn/host/tests.rs::packages` `crates/orbivisor-driver/src/ovn/host/tests.rs::rhel_packages_enable_the_nfv_repository` `crates/orbivisor-driver/src/ovn/host/tests.rs::other_distributions_are_refused` `crates/orbivisor-driver/src/ovn/host/tests.rs::error_kinds_map_to_failure_codes` `crates/orbivisor-driver/src/ovn/host/tests.rs::rhel_packages_follow_the_installed_release` `crates/orbivisor-driver/src/ovn/host/tests.rs::rhel_package_choice` `crates/orbivisord/src/config.rs::sdn_section_defaults_and_overrides` | 시험 |
| chassis의 OVN 판은 SDN의 판과 같아야 한다 | `crates/orbivisor-api/src/tasks/sdn.rs::check_release` `crates/orbivisor-api/src/tasks/sdn.rs::install` | `crates/orbivisor-api/src/tasks/sdn.rs::releases_must_match_by_major_and_minor` `crates/orbivisor-driver/src/ovn/host/tests.rs::rhel_packages_fresh_node` | 시험 |
| 막힌 포트와 남의 포트는 경고로만 남긴다 | `crates/orbivisor-driver/src/ovn/host.rs::firewall_warnings` `crates/orbivisor-driver/src/ovn/host.rs::br_int_warning` `crates/orbivisor-api/src/tasks/sdn.rs::check` | `crates/orbivisor-driver/src/ovn/host/tests.rs::firewalld_blocking_ovn_ports_is_a_warning` `crates/orbivisor-driver/src/ovn/host/tests.rs::untagged_br_int_ports_warn` | 시험 |
| chassis는 노드 id로 등록하고 모든 중앙에 Geneve로 붙는다 | `crates/orbivisor-driver/src/ovn/host.rs::configure_chassis` `crates/orbivisor-driver/src/ovn/host.rs::chassis_ids` | `crates/orbivisor-driver/src/ovn/host/tests.rs::chassis_configuration` `crates/orbivisor-driver/src/ovn/host/tests.rs::rhel_units` | 시험 |
| 노드는 이 클러스터의 chassis인 자기 설정을 맞춘다 | `crates/orbivisord/src/sdn.rs::tick` `crates/orbivisord/src/sdn.rs::run` `crates/orbivisor-driver/src/ovn/host.rs::reconcile_chassis` | `crates/orbivisord/src/sdn.rs::keeps_a_central_chassis` `crates/orbivisord/src/sdn.rs::a_node_that_is_not_a_chassis` `crates/orbivisord/src/sdn.rs::does_nothing_before_sdn_init` `crates/orbivisor-driver/src/ovn/host/tests.rs::chassis_configuration` `crates/orbivisord/src/sdn.rs::a_sole_central_does_not_start_at_boot` | 시험 |
| 노드는 SB 연결과 등록으로 chassis 상태를 정한다 | `crates/orbivisord/src/sdn.rs::tick` `crates/orbivisor-driver/src/ovn/host.rs::chassis_probe` | — | 코드 |
| SDN 상태는 모든 노드가 알 때만 기록한다 | `crates/orbivisord/src/sdn.rs::sdn_ready` `crates/orbivisord/src/checks.rs` `crates/orbivisord/src/sdn.rs::routing_ready` `crates/orbivisord/src/sdn.rs::services_ready` `crates/orbivisord/src/sdn.rs::failover_ready` | `crates/orbivisord/src/checks.rs::the_sdn_report_waits_for_the_feature` `crates/orbivisord/src/sdn.rs::the_report_waits_for_the_feature` `crates/orbivisord/src/checks.rs::physnets_wait_for_sdn_routing` | 시험 |
| 장치가 없는 자기 포트만 지운다 | `crates/orbivisor-driver/src/ovn/host.rs::remove_stale_ports` `crates/orbivisor-driver/src/ovn/host.rs::stale_ports` `crates/orbivisord/src/sdn.rs::running_taps` | `crates/orbivisor-driver/src/ovn/host/tests.rs::stale_ports_are_removed` | 시험 |
| 지운 노드의 SB chassis 행을 지운다 | `crates/orbivisord/src/sdn.rs::tick` `crates/orbivisor-driver/src/ovn/host.rs::clean_chassis` `crates/orbivisor-api/src/ovn_sync/mod.rs::clean_chassis` | `crates/orbivisord/src/sdn.rs::the_central_agent_cleans_chassis_when_its_sb_leads` `crates/orbivisor-api/tests/ovn_sync.rs::removes_the_sb_chassis_of_nodes_that_left` `crates/orbivisor-driver/src/ovn/host/tests.rs::cleans_chassis_of_removed_nodes_over_the_local_socket` | 시험 |
| SDN NIC가 있는 VM은 준비된 chassis에만 놓는다 | `crates/orbivisor-api/src/scheduler.rs::has_sdn` | `crates/orbivisor-api/src/scheduler.rs::sdn_vms_need_a_ready_chassis` | 시험 |
| 온라인 chassis가 준비되지 않으면 `sdn_chassis_down`이 참이다 | `crates/orbivisor-types/src/alert/sdn.rs::chassis_down` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` | `crates/orbivisor-types/src/alert/sdn/tests.rs::chassis_down_per_node` `crates/orbivisor-types/src/alert/sdn/tests.rs::nothing_before_the_sdn_is_ready` | 시험 |
| NB에는 준비된 SDN의 지금 리더만 쓴다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::sync` `crates/orbivisor-api/src/ovn_sync/mod.rs::write_nb` `crates/orbivisor-api/src/ovn_sync/nb.rs::fence` | `crates/orbivisor-api/tests/ovn_sync.rs::idles_until_sdn_is_ready` `crates/orbivisor-api/tests/ovn_sync.rs::a_newer_term_in_the_nb_fences_this_leader` `crates/orbivisor-api/src/ovn_sync/tests.rs::fencing_refuses_a_writer_that_read_an_older_token` | 시험 |
| 리더는 변경을 0.5초 모으고 평소 60초마다 맞춘다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::run` `crates/orbivisor-api/src/ovn_sync/mod.rs::changed` `crates/orbivisor-api/src/ovn_sync/mod.rs::OvnSyncConfig` `crates/orbivisor-api/src/ovn_sync/nb.rs::VmInputs` `crates/orbivisor-api/src/ovn_sync/nb.rs::NodeInputs` | `crates/orbivisor-api/tests/ovn_sync.rs::the_loop_follows_network_changes` `crates/orbivisor-api/tests/ovn_sync.rs::the_loop_ignores_vm_writes_that_do_not_touch_ports` | 시험 |
| 리더는 자기 표시가 있는 행만 Raft대로 되돌린다 | `crates/orbivisor-api/src/ovn_sync/nb.rs::read_ops` `crates/orbivisor-api/src/ovn_sync/nb.rs::plan` `crates/orbivisor-api/src/ovn_sync/nb.rs::CLUSTER_KEY` | `crates/orbivisor-api/tests/ovn_sync.rs::restores_rows_after_a_restart_or_an_emptied_nb` `crates/orbivisor-api/tests/ovn_sync.rs::syncs_switches_records_the_token_and_writes_status_only_on_change` | 시험 |
| 한 묶음이 실패해도 나머지는 쓴다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::write_nb` `crates/orbivisor-api/src/ovn_sync/nb.rs::Batch` `crates/orbivisor-api/src/ovn_sync/nb.rs::plan` `crates/orbivisor-api/src/ovn_sync/nb.rs::fence` | — | 코드 |
| `nb_cfg`는 트랜잭션마다가 아니라 맞춰 쓸 때마다 1 오른다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::write_nb` `crates/orbivisor-api/src/ovn_sync/nb.rs::fence` `crates/orbivisor-api/src/ovn_sync/mod.rs::sync` `crates/orbivisor-api/src/ovn_sync/lb.rs::deferred` | `crates/orbivisor-api/tests/ovn_sync.rs::nb_cfg_rises_once_per_round` | 시험 |
| 동기화 결과는 달라졌을 때와 60초마다만 기록한다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::report` `crates/orbivisor-api/src/ovn_sync/mod.rs::SYNC_AT_REFRESH` `crates/orbivisor-types/src/sdn.rs::SdnSync` | `crates/orbivisor-api/tests/ovn_sync.rs::syncs_switches_records_the_token_and_writes_status_only_on_change` | 시험 |
| NB 리더에 닿지 못하면 아무것도 지우지 않고 오류를 남긴다 | `crates/orbivisor-api/src/ovn_sync/mod.rs::leader` `crates/orbivisor-api/src/ovn_sync/mod.rs::sync` | `crates/orbivisor-api/tests/ovn_sync.rs::an_unreachable_nb_records_the_error_and_deletes_nothing` | 시험 |
| 중앙에는 신원을 확인한 뒤에만 붙는다 | `crates/orbivisor-driver/src/ovn/ovsdb.rs::verify_server_cert` `crates/orbivisor-api/src/ovn_sync/mod.rs::client_tls` `crates/orbivisor-api/src/ovn_sync/mod.rs::endpoints` `crates/orbivisor-api/src/ovn_sync/mod.rs::central_hosts` `crates/orbivisor-api/src/ovn_pins.rs::trusted_pins` `crates/orbivisor-api/src/ovn_pins.rs::enabled` | `crates/orbivisor-driver/src/ovn/ovsdb/tests.rs::mutual_tls_checks_the_ca_and_the_server_name` | 시험 |
| 경보용 관찰은 맞추기와 따로 읽는다 | `crates/orbivisor-api/src/ovn_sync/observe.rs::observe` `crates/orbivisor-api/src/ovn_sync/observe.rs::client` `crates/orbivisor-api/src/ovn_sync/observe.rs::run` `crates/orbivisor-api/src/ovn_sync/observe.rs::OBSERVE_TIMEOUT` `crates/orbivisor-api/src/ovn_sync/mod.rs::OBSERVE_EVERY` | `crates/orbivisor-api/tests/ovn_sync.rs::a_silent_sb_does_not_delay_nb_writes` `crates/orbivisor-api/tests/ovn_sync.rs::observations_are_read_over_kept_connections` `crates/orbivisor-api/tests/ovn_sync.rs::observations_stop_when_the_central_leaves_its_cluster` | 시험 |
| 동기화가 실패하거나 멈추면 `sdn_sync_failed`가 참이다 | `crates/orbivisor-types/src/alert/sdn.rs::sync_failed` `crates/orbivisor-types/src/alert/sdn.rs::SYNC_STALE_SECS` | `crates/orbivisor-types/src/alert/sdn/tests.rs::sync_failed_reasons` | 시험 |
| CLI는 노드의 Task를 차례로 기다리고 경고를 보인다 | `crates/orbivisorctl/src/sdn.rs::ChassisCmd` `crates/orbivisorctl/src/sdn.rs::wait` `crates/orbivisorctl/src/client.rs::wait_task_watch` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | `crates/orbivisorctl/src/sdn.rs::chassis_install_prints_the_task_warning` | 시험 |
| 웹의 chassis 표는 될 수 없는 노드의 설치를 막는다 | `web/src/sdn/SdnStatusView.tsx::ChassisTable` `web/src/sdn/sdn.ts::nodeBlocker` | `web/src/sdn/SdnPage.test.tsx` | 시험 |
| 웹의 노드 목록과 상세는 SDN 상태를 보인다 | `web/src/sdn/chips.tsx::NodeSdnCell` `web/src/nodes/NodesPage.tsx::NodesPage` `web/src/nodes/NodeHeader.tsx::NodeHeader` | `web/src/sdn/nodes.test.tsx` | 시험 |

## 확인 메모

- **이번 반영**: 계획 186의 터널 보고와 새 중앙으로의 이동 시점을 반영했다.
- **계보**:
  - 계획 65(`docs/superpowers/plans/2026-11-20-plan65-sdn.md`, 설계 `docs/superpowers/specs/2026-11-20-sdn-ovn-design.md`)가 chassis 설치, 노드 에이전트, 리더의 NB
    동기화를 만들었다.
  - 계획 67(설계 `docs/superpowers/specs/2026-11-21-sdn-ovn-plan67-design.md`)이 두 경보와, SB의 지운 chassis 청소를 리더에서 중앙 노드의 에이전트로 옮기는 일을 더했다.
  - 원인 코드와 firewalld 경고는 계획 92, 흐름 관측 기록을 동기화가 따라가는 일은 계획 89가 더했다(코드 주석이 밝힌 번호이고 계획 본문은 통독하지 않았다).
- **문서와 코드의 차이**:
  - `docs/guide/network.md#설정하기`, 계획 65 설계 7.4절 — 지원하지 않는 배포판, NFV 저장소를 켤 수 없는 노드, 다른 OVN이 쓰는 노드는 400이라고 한다 — API는 노드의
    배포판·꾸러미·OVN 설정을 보지 않는다. 요청은 202로 받고 Task가 `sdn_unsupported_host`·`sdn_no_ovn_packages`·`sdn_foreign_ovn`으로 실패한다
    (`crates/orbivisor-api/src/sdn.rs::ovn_node`, `crates/orbivisor-api/src/tasks/sdn.rs::check`, `crates/orbivisor-driver/src/ovn/host.rs::ensure_packages`).
  - 같은 절의 firewalld 항목 — 포트가 막힌 채면 chassis가 `configuring`에 머문다고 한다 — 코드의 `configuring`은 SB에 붙었는데 `Chassis` 행이 없을 때다. SB에 붙지 못하면
    `down`이고, Geneve 포트가 막힌 것은 상태에 들어가지 않는다(`crates/orbivisord/src/sdn.rs::tick`).
  - `crates/orbivisor-types/src/sdn.rs::ChassisState`의 주석 — `configuring`을 "SB에 붙지 않았거나 행이 없다", `down`을 "ovn-controller가 돌지 않는다"고 한다 — 위와 같이 붙지
    않은 것은 `down`이다.
  - `docs/guide/network.md#ovnsync-raft에서-ovn으로` — 동기화를 부르는 리소스 목록에 흐름 관측(`FlowWatch`)이 없다 — 코드는 그 변경에도 맞춘다
    (`crates/orbivisor-api/src/ovn_sync/mod.rs::changed`).
  - `sdn chassis install --all`의 CLI 설명 — "아직 chassis가 아닌" 노드라고 한다 — 코드는 `ready`가 아닌 노드라 `down`·`configuring`인 chassis에도 다시 깐다.
  - `docs/guide/network.md#ovnsync-raft에서-ovn으로` — 리소스가 바뀌면 0.5초 모아 한 번 돈다고 한다 — 모으는 동안 온 변경이 구독에 남아, VM·노드 말고는 변경마다
    0.5초 뒤 차례가 하나씩 더 돈다. 첫 차례가 이미 옮겼으므로 NB에는 쓰지 않는다(`crates/orbivisor-api/src/ovn_sync/mod.rs::run`).
  - `crates/orbivisor-types/src/sdn.rs::SdnSync`의 `at` 주석("마지막으로 맞춘 시각")과 `docs/guide/web-ui.md#sdn-화면`의 "마지막 동기화 시각" — 실패한 차례도 `at`을 지금
    시각으로 바꾼다. 오류가 있을 때의 `at`은 마지막으로 성공한 시각이 아니다(`crates/orbivisor-api/src/ovn_sync/mod.rs::sync`).
  - 계획 65 설계의 리뷰 2 m-2와 `crates/orbivisor-api/src/ovn_sync/mod.rs::write_nb`의 주석 — `nb_cfg`는 한 차례에 한 번만 오른다고 한다 — 새 부하 분산기를 새
    스위치·라우터에 붙이는 차례는 두 번 맞춰 써 2 오른다(`crates/orbivisor-api/src/ovn_sync/mod.rs::sync`).
  - `docs/guide/network.md`의 SDN "보안" 절 — OVN 연결이 노드 인증서의 사본(0600 root)을 쓴다고 한다 — 노드 신원과 다른 OVN 전용 키와 인증서를 쓰고, RHEL 계열은
    `openvswitch` 그룹이 읽는 0640이다. 같은 안내서의 "설정하기" 절은 코드와 같다. 인증서의 규칙은 `sdn-lockdown`이 다룬다
    (`crates/orbivisor-api/src/tasks/sdn.rs::ensure_ovn_tls`, `crates/orbivisor-driver/src/ovn/host.rs::write_tls`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 터널 보고 기능이 없는 노드, 라우터 행에 쓰이는 노드의 칸 중 `online`과 `tunnels_down`이 변했을 때의 주기.
  - 설치 요청은 노드마다 Task 하나를 만든다: "둘 다 적지 않았다"(시험은 둘을 함께 준 것만 본다), "설치가 끝나지 않은 노드에 다시 요청한다", "감사 기록".
  - chassis는 준비된 SDN에만 깐다: "SDN을 세우지 않았다", "SDN을 모르는 노드가 있다"(시험은 Task의 실패만 본다).
  - 다른 OVN이 쓰는 노드는 건드리지 않는다: 확인이 꾸러미보다 먼저라는 차례.
  - 배포판 저장소에서 빠진 꾸러미만 깐다: "꾸러미 명령이 실패한다"의 원인 코드, "RHEL 계열이고 OVN이 이미 깔려 있다"에서 OVS만 새로 고르는 것(시험은 판을 고르는 함수와
    둘 다 깔린 노드를 따로 본다), "이미 중앙인 노드".
  - chassis의 OVN 판은 SDN의 판과 같아야 한다: 원인 코드가 Task에 남는 것.
  - 막힌 포트와 남의 포트는 경고로만 남긴다: 이미 중앙인 노드에 chassis를 다시 깔 때 중앙 포트까지 보는 것, 첫 세우기를 맡은 노드, 두 경고가 Task에 함께 남는 것.
  - 노드는 이 클러스터의 chassis인 자기 설정을 맞춘다: 1초 모으기와 60초 간격, "underlay 주소가 없어졌다", "한 단계가 실패했다".
  - SDN 상태는 모든 노드가 알 때만 기록한다: `sdn-services`를 모르는 노드가 있을 때 빼는 칸.
  - 장치가 없는 자기 포트만 지운다: 배정된 VM의 tap을 고르는 것, physnet 연결을 빼는 것.
  - 지운 노드의 SB chassis 행을 지운다: SB가 리더가 아닌 중앙은 지우지 않는 것.
  - NB에는 준비된 SDN의 지금 리더만 쓴다: "Raft를 읽지 못했다".
  - 리더는 변경을 0.5초 모으고 평소 60초마다 맞춘다: 0.5초와 60초의 값(시험은 짧은 값을 넣는다), 리더가 된 직후의 차례, "라우터 행에 쓰이는 노드의 칸".
  - 리더는 자기 표시가 있는 행만 Raft대로 되돌린다: "우리 스위치 안의 관리자 포트".
  - `nb_cfg`는 트랜잭션마다가 아니라 맞춰 쓸 때마다 1 오른다: "새 부하 분산기와 새 스위치·라우터가 함께 생겼다"의 `nb_cfg` 값(시험 `a_new_load_balancer_is_attached_in_the_same_round_and_wakes_the_loop`는
    붙는 것만 본다), "쓸 것이 없는 차례".
  - 동기화 결과는 달라졌을 때와 60초마다만 기록한다: "60초가 지났다", "방금 쓴 차례".
  - 중앙에는 신원을 확인한 뒤에만 붙는다: 두 CA를 함께 믿는 것, 중앙과 노드 주소에서 이름을 모으는 것, 다음 중앙으로 넘어가는 것(시험은 이름과 CA를 직접 준다).
  - 경보용 관찰은 맞추기와 따로 읽는다: 10초의 값(시험은 짧은 값을 넣는다), 차례 뒤에 곧바로 읽는 것, 다른 중앙으로 넘어가는 것, "첫 중앙이 답하지 않는다", "읽는 동안 임기가 바뀌었다".
  - 동기화가 실패하거나 멈추면 `sdn_sync_failed`가 참이다: "한 번도 맞춘 적이 없다".
  - CLI는 노드의 Task를 차례로 기다리고 경고를 보인다: 단계 줄, "기다리지 않는다", "노드도 `--all`도 없다", "앞 노드의 설치가 실패했다", "두 시간이 지나도 끝나지 않는다".
  - 웹의 chassis 표는 될 수 없는 노드의 설치를 막는다: 위트니스·underlay 없음·오프라인 노드의 단추, "건너뛴 오프라인 노드와 거절"(경고 알림은 설정 작성기에서만 시험한다).
  - 웹의 노드 목록과 상세는 SDN 상태를 보인다: SDN 상태가 없는 노드의 상세 머리에 칸이 없는 것.
- **실기 확인**: `(실기 미확인)`을 붙일 문서 기록은 찾지 못했다(계획 65·67의 실행 기록은 검색으로만 보았다).
- **다루지 않는 것**:
  - 터널 상태의 기억과 단일 중앙 재구성의 `filling` 해제 조건 — `sdn-two-node`.
  - 중앙(NB·SB·northd)의 설치, 더하기, 빼기, 내쫓기와 중앙 노드의 단위, `GET /sdn`과 `sdn status`, 웹 `/sdn`의 나머지, 경보 `sdn_quorum_lost`·`sdn_central_down` — `sdn-setup`
  - 새로 합류한 노드에 저절로 깔기, 자동 시도 기록과 노드 목록의 자동 설치 칩, 손으로 설치하면 그 기록을 지우는 것 — `sdn-auto`
  - OVN 접근 잠금과 허용 목록, OVN 전용 CA와 TLS의 옮기기, 중앙에 붙을 때 내미는 인증서, `sdn_sync_failed`의 "잠금 표가 맞지 않는 노드" 조건 — `sdn-lockdown`
  - 노드의 physnet과 게이트웨이 표시, 게이트웨이·physnet 경보와 낡은 관찰의 처리 — `sdn-gateway-nodes`. 라우터 행의 내용 — `sdn-routers`. 유동 IP 행 — `floating-ips`.
    부하 분산기 행과 멤버 상태 경보 — `load-balancers`
  - 논리 스위치와 서브넷 — `networks`. DHCP 행의 내용 — `ipam-dhcp`. NIC의 포트와 속도 제한, 포트를 노드에 묶는 `requested-chassis` — `vm-nics`. 켜진 NIC의 주소 바꾸기 —
    `live-nic-ip`. 보안 그룹의 행 — `security-group-enforcement`. 옮기기 다리 — `network-migration`. 흐름 기록의 행 — `flow-collect`
  - 떠나거나 지운 노드가 자기 chassis 설정을 치우는 것과 중앙 노드의 탈퇴를 막는 것 — `cluster-membership`
  - 배치의 다른 조건 — `placement-rules`. 노드 목록의 나머지 칸 — `nodes`
  - 경보 규칙의 공통 규칙(지속 시간, 모름의 처리, 알림) — `alert-rules`·`alerts`. 권하는 SDN 규칙 묶음 — `alert-defaults`
  - Task의 줄과 재시도의 공통 규칙 — `tasks`. 기능 표시의 틀 — `version-compat`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - Q-1981 결함 의심 — `crates/orbivisor-types/src/sdn.rs::dead_gateways`는 chassis 상태와 `encap_ip`를 보지만 `crates/orbivisor-api/src/ovn_sync/nb.rs::NodeInputs`에 두 칸은 없다. 두 칸만 바뀌면 `crates/orbivisor-api/src/ovn_sync/mod.rs::changed`가 변화를 놓쳐 다음 정기 동기화까지 복귀 반영이 늦어질 수 있다. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `all` 설치는 온라인 Linux 노드 하나에 underlay 주소가 없으면 전체가 400이다. 지금 동작 — 위트니스·macOS·오프라인은 건너뛰면서 underlay가 없는 노드는
    요청을 거절해 다른 노드에도 깔지 못한다. 의심하는 까닭 — 웹의 주석은 서버의 `all`도 underlay가 없는 노드를 건너뛴다고 하고, 웹은 그런 노드를 깔 수 있는 노드로 세지
    않아 단추는 눌리지만 요청이 실패한다. 앵커 — `crates/orbivisor-api/src/sdn_ops.rs::install_chassis`, `crates/orbivisor-api/src/sdn.rs::ovn_node`,
    `web/src/sdn/SdnStatusView.tsx::ChassisTable`.
  - 결함 의심: `SdnSync.failed`를 채우는 곳이 없다. 지금 동작 — 실패한 묶음의 이름은 `sync.error`에 앞의 셋만 남고, `sdn_sync_failed`의 `failed batches:` 문구는 나오지
    않는다. 의심하는 까닭 — 칸의 주석과 계획 67 설계(6절의 칸 설명, 11절의 경보 표)는 실패한 묶음을 이 칸에 담아 경보 문구에 쓴다고 하고,
    경보 시험은 값을 직접 넣어 통과한다. 넷째부터의 묶음 이름은 어디에도 남지 않는다. 앵커 —
    `crates/orbivisor-api/src/ovn_sync/mod.rs::sync`, `crates/orbivisor-types/src/sdn.rs::SdnSync`, `crates/orbivisor-types/src/alert/sdn.rs::sync_failed`.
  - 결함 의심: `sdn_chassis_down`의 문구가 원인을 잘못 가리킨다. 지금 동작 — `down`이면 늘 `ovn-controller is not running`이라고 하지만 `down`은 프로세스가 돌아도 SB에 붙지
    못한 때다. `configuring`이면 `the chassis is not connected to the southbound DB`라고 하지만 `configuring`은 SB에 붙었는데 `Chassis` 행이 없는 때다. 의심하는 까닭 — 상태를 정하는
    노드는 연결과 행만 보고 프로세스를 보지 않으며, 안내서의 문제 풀기 절은 `down`을 SB에 붙지 않은 것이라고 바르게 적었다. 앵커 —
    `crates/orbivisor-types/src/alert/sdn.rs::chassis_down`, `crates/orbivisord/src/sdn.rs::tick`.
  - 결함 의심: 로컬 OVS 설정을 읽지 못한 chassis를 `missing`으로 알려 경보에서 빠진다. 지금 동작 — 노드는 `ovs-vsctl`의 실패를 "chassis로 구성하지 않음"과 같게 다루어 오류 없이
    `missing`을 알린다(OVN 판을 읽는 명령이 실패한 때도 `missing`이고 이때는 오류가 남는다). `sdn_chassis_down`은 `missing`인 노드를 대상에서 빼므로 울리지 않고, 울리던 경보는
    대상이 사라져 해제된다. 화면에는 설치하지 않은 노드로 보이고, 자동 관리는 중앙이 아닌 그 노드에 설치 Task를 다시 만든다. 잠금을 켠 클러스터면 중앙이 아닌 그 노드의 허용 목록도
    걷힌다(`sdn-lockdown`). 의심하는 까닭 — `ovn-controller`만 SB에서 끊긴 노드는 경보가 나는데 로컬 OVS를 읽지 못하는 노드는 나지 않는다. OVS가 멈췄을 때 명령이 곧바로
    실패하는지는 보지 않았다. 앵커 — `crates/orbivisor-driver/src/ovn/host.rs::chassis_probe`, `crates/orbivisord/src/sdn.rs::tick`,
    `crates/orbivisor-types/src/alert/sdn.rs::chassis_down`, `crates/orbivisor-types/src/sdn/auto.rs::chassis_skip`.
  - 결함 의심: VM 목록을 읽지 못한 차례에는 배정된 VM의 포트를 지키지 못한다. 지금 동작 — 에이전트는 목록 읽기가 실패하면 지킬 tap이 없는 것으로 보고 장치 없는 포트를 지운다.
    의심하는 까닭 — 같은 차례의 노드 목록은 읽지 못하면 빈 목록으로 지우지 않으려고 청소를 건너뛴다. 장치가 없는 포트에만 해당하고 로컬 저장소의 읽기라 드물다. 앵커 —
    `crates/orbivisord/src/sdn.rs::running_taps`, `crates/orbivisord/src/sdn.rs::tick`.
  - 의문: 한 번도 맞춘 적이 없는 리더가 더 큰 임기의 토큰에 막히면 로그만 남는다. `status.sync`가 없어 `sdn_sync_failed`도 참이 되지 않는다. 앞서 맞춘 적이 있으면 300초 뒤
    `no sync for`로 참이 된다. 계획 65 설계는 막힌 리더가 기록을 쓰지 않는 것을, 계획 67 설계는 기록이 없으면 멈춤을 보지 않는 것을 저마다 의도로 적었지만 둘이 겹칠
    때는 적지 않았다. 같은 클러스터 태그로 Raft만 새로 선 때에 이렇게 되는지는 끝까지 따라가지 않았다. 앵커 — `crates/orbivisor-api/src/ovn_sync/mod.rs::sync`,
    `crates/orbivisor-types/src/alert/sdn.rs::sync_failed`.
  - 의문: Debian 계열은 판이 다른지를 꾸러미를 깐 뒤에 본다. 저장소의 판이 SDN과 다르면 새로 깐 OVN 꾸러미가 남은 채 실패한다(RHEL 계열은 깔기 전에 저장소를 본다). 받아들인
    차이인지 문서에 없다. 앵커 — `crates/orbivisor-driver/src/ovn/host.rs::apt_install`, `crates/orbivisor-api/src/tasks/sdn.rs::install`.
