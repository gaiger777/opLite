# wire-encryption

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 182, 185 · 안내서 `docs/guide/network.md#노드-간-암호화`

## Purpose

운영자는 다른 노드로 가는 VM의 Geneve·VXLAN 터널 통신을 클러스터 단위로 암호화하고 노드별 진행 상황과 막힌 까닭을 확인한다. 리더가 단계를 정하고 각 노드가 WireGuard 장치와 경로를 맞춘다.

## Requirements

### Requirement: 상태 조회와 변경 권한

API는 루트에서 `GET /cluster/wire-encryption`에는 `cluster.read`를, `POST /cluster/wire-encryption`에는 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 읽기만 가능한 사용자

- **WHEN** 루트에 읽기 권한만 있는 사용자가 `dry_run=true`로 켜기를 요청한다
- **THEN** 403으로 거절한다

### Requirement: 설정이 없을 때의 상태

API는 `wire_encryption` 설정이 없으면 꺼진 상태를 나타내고 켜기를 가로막는 노드와 경고를 함께 보여야 한다(SHALL).

#### Scenario: 준비가 끝난 두 노드

- **WHEN** 두 노드 모두 `off`를 보고한 뒤 상태를 읽는다
- **THEN** 200이고 `enabled=false`, `stage=off`, `blocked=[]`이며 `nodes`에 두 노드가 나온다

#### Scenario: 아직 보고가 없다

- **WHEN** 터널 주소가 있는 온라인 일반 노드에 `status.wire`가 없을 때 조회한다
- **THEN** `blocked`에 그 노드와 `reason.kind=not_reported`가 나온다

### Requirement: 단계 판단에 참여하는 노드

리더와 API는 위트니스와 터널 주소가 없는 노드를 빼고 단계 진행을 판단해야 한다(SHALL).

#### Scenario: 네 노드 가운데 둘만 참여한다

- **GIVEN** 두 일반 노드는 서로 연결하고 `keys`를 마쳤고 나머지는 오프라인 위트니스와 터널 주소가 없는 노드다
- **WHEN** 리더가 켜기를 진행한다
- **THEN** `sending`으로 옮긴다

### Requirement: 켜기를 막지 않는 경고

API는 대상 노드가 보고한 물리망 MTU가 1580보다 작거나 클러스터 CA의 키가 잠기지 않은 경우 경고를 따로 실어야 한다(SHALL).

#### Scenario: MTU 경계

- **WHEN** MTU 1500, 1580, 미보고인 노드를 조회한다
- **THEN** `small_mtu`의 `nodes`에는 1500인 노드만 있고 `recommended`는 1580이다

#### Scenario: CA 경고

- **WHEN** 클러스터 정보의 `ca_key_pem`이 비어 있지 않을 때 조회한다
- **THEN** `ca_key_not_locked`가 `warnings`에 들어간다

### Requirement: 예행은 현재 상태를 돌려준다

API는 변경 요청에 `dry_run=true`가 있으면 기능·준비·끄기 확인 검사를 건너뛰고 설정을 바꾸지 않은 채 현재 상태를 돌려줘야 한다(SHALL).

#### Scenario: 켜기 예행

- **WHEN** 꺼진 상태에서 `enabled=true`로 예행한다
- **THEN** 200이고 `enabled=false`다

#### Scenario: 끄기 예행

- **WHEN** 켜진 상태에서 `enabled=false`만 보내 예행한다
- **THEN** `confirm`이 없어도 200이고 `enabled=true`다

### Requirement: 실제 켜기의 기능과 준비 검사

API는 켜기를 저장하기 전에 `wire-encryption` 기능을 확인하고 현재 단계가 `off`이면 참여 노드의 준비도 확인해야 한다(SHALL).

#### Scenario: 기능을 모르는 노드

- **WHEN** 한 노드라도 기능을 알리지 않았을 때 켠다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 준비 보고가 없다

- **WHEN** 참여 노드가 아직 상태를 보고하지 않았을 때 켠다
- **THEN** 409 `wire_not_ready`다

#### Scenario: 지원하지 않는 노드

- **WHEN** 노드 `n2`가 `unsupported=fips`를 보고했을 때 켠다
- **THEN** 409이고 문구에 `n2`와 FIPS 모드가 나온다

#### Scenario: 끄는 도중 다시 켠다

- **WHEN** 기능이 갖춰져 있고 단계가 `sending`일 때 다시 켠다
- **THEN** 처음 켤 때의 준비 검사를 거치지 않고 `enabled=true`로 저장한다

### Requirement: 끄기 확인과 단계 보존

API는 실제로 끌 때 `confirm`이 `disable`일 때만 요청을 받아 현재 단계를 유지하며 목표를 바꿔야 한다(SHALL).

#### Scenario: 확인 누락

- **WHEN** `enabled=false`만 보낸다
- **THEN** 400 `confirmation_required`다

#### Scenario: 확인한 끄기

- **WHEN** `enforced`에서 `{"enabled":false,"confirm":"disable"}`을 보낸다
- **THEN** 200이고 리더가 단계를 내리기 전까지 목표만 꺼진다
- **AND** 저장이 끝나면 감사 상세에 `wire encryption off`를 적는다

### Requirement: 리더는 한 단계씩 옮긴다

리더는 목표에 이르기까지 진행을 막는 노드가 없으면 `off`·`keys`·`sending`·`enforced` 순서나 그 역순으로 한 단계만 옮겨야 한다(SHALL).

#### Scenario: 켜기

- **WHEN** 두 노드가 준비됐을 때 켜고 차례로 같은 단계를 마쳤다고 보고한다
- **THEN** `keys`에서 보고를 기다린 뒤 `sending`, `enforced`로 간다

#### Scenario: 도중에 방향을 바꾼다

- **WHEN** 목표가 꺼짐이고 현재 `sending`에서 두 노드가 각각 `sending`과 `keys`를 보고한다
- **THEN** 다음 단계가 `keys`다

#### Scenario: 끄기 완료

- **WHEN** `keys`에서 두 노드가 `keys`를 보고한 뒤 끄기를 한 단계 진행한다
- **THEN** `off`로 내리고 설정에서 `wire_encryption`을 뺀다

### Requirement: 진행 직전 다시 확인

리더는 진행할 단계가 있으면 읽기 장벽 뒤에 상태를 다시 판단하고 저장할 때도 목표와 단계가 같은 경우에만 옮겨야 한다(SHALL).

#### Scenario: 목표가 도중에 바뀐다

- **WHEN** 2초 주기의 리더가 다시 판단한 뒤 저장하기 전에 사용자가 끈다
- **THEN** 앞서 판단한 켜기 단계로 덮어쓰지 않는다

#### Scenario: 팔로워 차례

- **WHEN** 리더가 아닌 노드에서 단계 이동을 호출한다
- **THEN** 옮긴 단계 없이 끝난다

### Requirement: 진행을 막는 보고

리더는 양방향에서 오프라인·미보고와 진행 방향으로 뒤처진 노드를 기다리고 켜는 중에는 미지원·오류와 상대 연결 문제도 기다려야 한다(SHALL).

#### Scenario: 오프라인과 미보고

- **WHEN** `sending`에서 한 노드는 오프라인이고 다른 노드에는 보고가 없다
- **THEN** 어느 쪽으로도 옮기지 않고 `offline`과 `not_reported`가 나온다

#### Scenario: 뒤처진 노드

- **WHEN** `sending`에서 켜는 중 한 노드가 `keys`와 오류를 보고한다
- **THEN** `behind`에 그 오류를 실어 기다린다

#### Scenario: 상대가 늘었다

- **WHEN** `keys`에서 켜는 중 새 노드가 생겨 기존 노드의 상대 목록에 없다
- **THEN** `missing_peers`에 빠진 상대 id를 담는다

#### Scenario: 끊긴 상대

- **WHEN** `keys`에서 온라인 상대의 `lost_since`가 있다
- **THEN** 켤 때는 `unreachable`이고 끌 때 다른 문제가 없으면 `off`로 간다

#### Scenario: 미지원인 채 끈다

- **WHEN** 온라인 노드가 `off`와 `fips`를 보고하고 `keys`에서 끈다
- **THEN** 그 보고는 내려가는 단계를 막지 않는다

### Requirement: 노드의 보고와 재시도

데몬은 Linux의 위트니스 아닌 노드에 터널 주소가 있으면 설정 단계에 맞춰 동작하고 모든 노드가 기능을 알린 때에만 바뀐 보고를 기록해야 한다(SHALL).

#### Scenario: 꺼진 상태

- **WHEN** `off`에서 노드가 정리를 마친다
- **THEN** 물리망 MTU를 확인하고 미지원 사유가 있으면 FIPS 모드, 모듈 없음, 도구 없음 순서로 첫 사유를 `fips`, `no_module`, `no_tool` 가운데 하나로 보고한다

#### Scenario: 다시 맞추는 간격

- **WHEN** 설정과 키가 그대로이고 직전 맞추기에 성공했다
- **THEN** 꺼져 있으면 60초, 다른 단계면 5초를 기다려 다시 확인한다
- **AND** 새 키나 감시 대상 변경으로 깨면 1초 동안 변경을 모은다

#### Scenario: 맞추기 실패

- **GIVEN** 모든 노드가 기능을 알렸다
- **WHEN** 장치를 준비하지 못했다
- **THEN** 다시 적용할 수 있게 적용 기록을 비우고 `status.wire.error`에 까닭을 적는다

### Requirement: 노드 패키지의 터널 장치 설정

Debian과 RPM 노드 패키지는 `wireguard-tools`를 권장하고 `oplwg0`에 느슨한 역방향 경로 검사를 지정하는 파일을 포함해야 한다(SHALL).

#### Scenario: 노드 패키지를 조립한다

- **WHEN** Debian 또는 RPM 노드 패키지에 시스템 설정 파일을 넣는다
- **THEN** 두 빌드 모두 `/usr/lib/sysctl.d/60-orbivisor.conf`에 `-net.ipv4.conf.oplwg0.rp_filter = 2`를 포함한다

### Requirement: 장치와 키의 수명

노드는 `oplwg0`에 남은 키를 이어 쓰고 새 키가 필요할 때만 만들어 장치에 넣어야 한다(SHALL).

#### Scenario: 장치가 남았다

- **WHEN** 같은 클러스터에서 장치를 다시 준비한다
- **THEN** 같은 공개 키를 돌려주고 다른 클러스터의 별칭을 가진 장치는 거절한다

#### Scenario: 장치를 다시 만든다

- **WHEN** 장치를 잃은 뒤 다시 준비한다
- **THEN** 공개 키가 달라지고 상대가 새 키를 적용한 뒤 통신이 이어진다

#### Scenario: 처음 만든다

- **WHEN** 터널 주소가 놓인 장치의 MTU가 1500이다
- **THEN** 개인 키를 표준 입력으로 전달하고 UDP 51820을 쓰며 `oplwg0`의 MTU는 1500이다

### Requirement: 공개 키를 알리는 상대

노드는 공개 키와 터널 주소를 온라인 상대에게 직접 알리고 수신 시에는 인증된 현 구성원 중 위트니스가 아닌 노드의 기록에만 연결해야 한다(SHALL).

#### Scenario: 알릴 상대

- **WHEN** 알려 줄 키가 바뀌었고 온라인 상대의 구성원 주소가 있다
- **THEN** 상대별 3초 제한으로 알리고 상대 키를 모르거나 연결이 끊어졌으면 `need=true`도 보낸다

#### Scenario: 위트니스가 보낸 요청

- **WHEN** 위트니스가 키를 알린다
- **THEN** `permission_denied`로 거절한다

### Requirement: 키를 다시 요청한 상대

노드는 유효한 공개 키와 함께 `need=true`를 받으면 그 상대에게 자기 키를 이미 알렸다는 표시를 지워야 한다(SHALL).

#### Scenario: 이미 알린 상대

- **WHEN** 상대가 키를 다시 요청한다
- **THEN** 해당 노드의 `told` 기록이 빠진다

#### Scenario: 잘못된 형식

- **WHEN** 공개 키 모양이 아닌 값이 도착한다
- **THEN** 알림을 거절한다

### Requirement: 키와 터널 주소의 일치

노드는 상대가 알린 키와 터널 주소를 노드 기록과 대조하여 겹치거나 쓸 수 없는 상대를 적용 대상에서 빼야 한다(SHALL).

#### Scenario: 터널 주소 중복

- **WHEN** 두 노드의 터널 주소가 같다
- **THEN** 둘 다 빼고 오류를 남긴다

#### Scenario: 주소 체계가 다르다

- **WHEN** IPv4 노드에 IPv4와 IPv6 상대가 하나씩 있다
- **THEN** IPv6 상대만 빼고 오류를 남긴다

#### Scenario: 재시작 직후

- **WHEN** 상대에게서 아직 알림을 받지 않았고 기존 장치에는 기록과 일치하는 주소의 키가 있다
- **THEN** 충돌이 없으면 장치에 남은 키를 이어 쓴다

### Requirement: 마지막 연결과 끊긴 시각

노드는 마지막 핸드셰이크에서 190초를 넘긴 상대에 대해 처음 끊김을 확인한 유닉스 초를 연결 회복까지 유지해야 한다(SHALL).

#### Scenario: 190초 경계

- **WHEN** 마지막 연결이 1010초이고 1200초와 1201초에 확인한다
- **THEN** 1200초에는 `lost_since`가 없고 1201초에는 1201이다

#### Scenario: 아직 연결된 적이 없다

- **WHEN** 마지막 연결이 0이고 1000초와 1005초에 확인한다
- **THEN** 두 번째에도 `lost_since=1000`이다

### Requirement: 방화벽 영역의 차이

노드는 firewalld에서 터널 포트가 장치 변경으로 막히는 것을 감지하면 오류를 보고하고 `keys`에서 통신 전환을 기다려야 한다(SHALL).

#### Scenario: 옮겨 갈 영역에서 막힌다

- **GIVEN** firewalld가 실행 중이고 출발지 영역으로 처리되지 않는 상대가 있다
- **WHEN** 기존 영역에 열려 있는 UDP 6081이 다른 영역인 `oplwg0`에서 막힌 채 `keys`를 적용한다
- **THEN** 노드는 `off`와 오류를 보고하며 방화벽을 바꾸지 않는다

#### Scenario: 영역이 같다

- **WHEN** 물리망 장치와 `oplwg0`가 같은 영역이다
- **THEN** 이 비교로 오류를 만들지 않는다

### Requirement: 터널을 보내는 경로

노드는 `keys`에서 상대와 경로를 준비하고 `sending`부터 자신이 보내는 Geneve·VXLAN 패킷에 터널 경로 규칙을 적용해야 한다(SHALL).

#### Scenario: 상대를 준비한다

- **WHEN** IPv4와 IPv6 물리망에서 각각 상대를 등록한다
- **THEN** 상대별 허용 주소는 각각 /32와 /128이고 유지 간격은 25초다

#### Scenario: 송신을 옮긴다

- **WHEN** `keys`에서 `sending`으로 옮긴다
- **THEN** 로컬 송신 UDP 6081·4789가 표 6081을 조회하고 WireGuard 표시가 있는 패킷은 우선순위 6080에서 기본 경로 표 `main`을 조회한다
- **AND** 아직 평문 수신을 막지 않는다

### Requirement: 강제 단계의 양방향 차단

노드는 `enforced`에서 `oplwg0`를 거치지 않는 UDP 6081·4789 송수신 중 EVPN 예외 표시가 없는 것을 막아야 한다(SHALL).

#### Scenario: 상대를 잃었다

- **WHEN** `enforced`에서 상대 키나 경로가 사라진다
- **THEN** 해당 터널의 통신이 실패하고 물리망에 평문 터널 패킷을 내보내지 않는다

#### Scenario: EVPN 영역의 외부 스위치

- **WHEN** 노드가 등록한 외부 VTEP과 영역 네트워크의 VNI로 UDP 4789를 주고받는다
- **THEN** EVPN 필터가 `EVPN_MARK`를 붙이고 노드의 차단 표는 표시가 있는 패킷을 받아들인다
- **AND** 이 외부 구간은 평문이며 다른 클러스터 구성원으로 가는 터널에는 이 예외를 적용하지 않는다

#### Scenario: 장치보다 먼저 막는다

- **WHEN** `enforced`에서 노드가 처음 맞추거나 차단 표가 사라졌다
- **THEN** 장치를 맞추기 전에 `inet opl_wire_<태그>` 차단 표부터 적용한다

### Requirement: 재부팅을 위한 차단

드라이버는 호스트에서 평문을 차단할 때 부팅용 규칙과 서비스를 두고 차단을 풀 때 거둬야 한다(SHALL).

#### Scenario: 부팅 순서

- **WHEN** `enforced`에서 호스트에 차단을 설정한다
- **THEN** `orbivisor-wire-block.service`를 활성화하고 OVS·OVN과 `orbivisord.service`보다 앞에 실행되도록 지정한다

#### Scenario: 끄기 시작

- **WHEN** `sending`으로 내린다
- **THEN** 서비스를 비활성화하고 서비스 파일과 `/etc/orbivisor/wire-block.nft`를 지운다

### Requirement: 꺼진 노드의 정리

노드는 `off`에서 자기 장치와 터널 경로 규칙 및 평문 차단 표를 정리해야 한다(SHALL).

#### Scenario: 정리가 끝났다

- **WHEN** 두 노드가 끄기를 마쳤다
- **THEN** `oplwg0`와 IPv4·IPv6의 터널 규칙, 차단 표가 없고 통신이 이어진다

#### Scenario: 클러스터 탈퇴

- **WHEN** 데몬이 탈퇴로 종료한다
- **THEN** 정리를 시도하며 일반 종료 때는 장치를 남긴다

### Requirement: 노드별 암호화 실패 경보

리더는 암호화 설정이 기본값과 다를 때 규칙 대상인 온라인 노드가 단계를 막는지에 따라 `wire_encryption_failed`를 판단해야 한다(SHALL).

#### Scenario: 단계 오류와 회복

- **WHEN** 목표 단계가 `enforced`인데 온라인 노드가 `sending`과 오류를 보고한다
- **THEN** 경보 사유에 오류가 나오며 `enforced`를 오류 없이 마치면 해제 대기에 들어간다

#### Scenario: 기본 규칙

- **WHEN** 온라인 노드에서 연결 끊김 판정이 계속된다
- **THEN** 기본 `default-wire-encryption-failed`는 조건 지속 180초에 `critical`로 판단한다

#### Scenario: 오프라인

- **WHEN** 꺼진 노드가 진행을 막는다
- **THEN** 해당 노드의 이 경보 조건은 거짓이다

### Requirement: CLI 상태와 확인

CLI는 `network encryption`에서 상태를 표시하고 실제 끄기 전에 사용자의 확인을 받아야 한다(SHALL).

#### Scenario: 상대 연결 실패

- **WHEN** `network encryption show`로 `keys`에서 연결되지 않는 상대를 본다
- **THEN** 켜는 중이라는 표시와 단계, 상대 이름과 UDP 51820 안내를 보인다

#### Scenario: 예행과 끄기

- **WHEN** `network encryption enable --dry-run` 뒤 `network encryption disable`을 실행한다
- **THEN** 예행에는 `dry_run=true`를 붙이고 끄기는 `--yes`가 없으면 묻는다
- **AND** 거절하면 요청하지 않고 `nothing was changed`로 끝낸다

### Requirement: 웹의 켜기와 끄기

SDN 화면은 기능을 지원할 때 상태 카드를 보이고 관리자만 확인 대화상자를 거쳐 목표를 바꿀 수 있게 해야 한다(SHALL).

#### Scenario: 켜기를 막는 노드

- **WHEN** 꺼진 상태에서 `unsupported` 사유가 `no_tool`이다
- **THEN** 도구 설치 안내를 보이고 켜기 단추를 비활성화한다
- **AND** 읽기 전용 사용자에게는 변경 단추를 보이지 않는다

#### Scenario: 관리자가 확인한다

- **WHEN** 관리자가 켜기 또는 끄기 대화상자에서 확인한다
- **THEN** 켜기는 `enabled=true`, 끄기는 `enabled=false`와 `confirm=disable`을 보내고 상태를 다시 읽는다

#### Scenario: 단계 확인

- **WHEN** 기능이 있는 클러스터에서 `/sdn` 카드가 열려 있다
- **THEN** 5초 간격으로 다시 조회한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 상태 조회와 변경 권한 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/wire_encryption.rs::get_wire_encryption` `crates/orbivisor-api/src/wire_encryption.rs::set_wire_encryption` | — | 코드 |
| 설정이 없을 때의 상태 | `crates/orbivisor-api/src/wire_encryption.rs::current` `crates/orbivisor-api/src/wire_encryption.rs::view` `crates/orbivisor-types/src/wire.rs::wire_blocked` | `crates/orbivisor-api/tests/wire_encryption.rs::it_is_turned_on_and_off_one_stage_at_a_time` | 시험 |
| 단계 판단에 참여하는 노드 | `crates/orbivisor-types/src/wire.rs::wire_nodes` `crates/orbivisor-types/src/wire.rs::wire_step` `crates/orbivisor-api/src/wire_encryption.rs::view` | `crates/orbivisor-types/src/wire.rs::witnesses_and_nodes_without_a_tunnel_address_do_not_count` | 시험 |
| 켜기를 막지 않는 경고 | `crates/orbivisor-types/src/wire.rs::small_mtu_nodes` `crates/orbivisor-api/src/wire_encryption.rs::view` | `crates/orbivisor-types/src/wire.rs::small_underlay_mtu_is_reported` `crates/orbivisor-api/tests/wire_encryption.rs::it_is_turned_on_and_off_one_stage_at_a_time` | 시험 |
| 예행은 현재 상태를 돌려준다 | `crates/orbivisor-api/src/wire_encryption.rs::set_wire_encryption` `crates/orbivisor-api/src/wire_encryption.rs::view` | `crates/orbivisor-api/tests/wire_encryption.rs::it_is_turned_on_and_off_one_stage_at_a_time` | 시험 |
| 실제 켜기의 기능과 준비 검사 | `crates/orbivisor-api/src/wire_encryption.rs::set_wire_encryption` `crates/orbivisor-api/src/wire_encryption.rs::check_ready` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-types/src/wire.rs::blocked_by` | `crates/orbivisor-api/tests/wire_encryption.rs::nodes_that_cannot_encrypt_refuse_it` `crates/orbivisor-api/tests/wire_encryption.rs::it_is_turned_on_and_off_one_stage_at_a_time` | 시험 |
| 끄기 확인과 단계 보존 | `crates/orbivisor-api/src/wire_encryption.rs::set_wire_encryption` `crates/orbivisor-api/src/wire_encryption.rs::keep` | `crates/orbivisor-api/tests/wire_encryption.rs::it_is_turned_on_and_off_one_stage_at_a_time` | 시험 |
| 리더는 한 단계씩 옮긴다 | `crates/orbivisor-api/src/wire_encryption.rs::advance_wire_encryption` `crates/orbivisor-api/src/wire_encryption.rs::keep` `crates/orbivisor-types/src/wire.rs::wire_step` | `crates/orbivisor-api/tests/wire_encryption.rs::it_is_turned_on_and_off_one_stage_at_a_time` `crates/orbivisor-types/src/wire.rs::turning_around_midway_keeps_neighbouring_stages` | 시험 |
| 진행 직전 다시 확인 | `crates/orbivisor-api/src/wire_encryption.rs::advance_wire_encryption` `crates/orbivisor-api/src/wire_encryption.rs::WireKeeper::spawn` `crates/orbivisor-api/src/wire_encryption.rs::WIRE_KEEPER_INTERVAL` | — | 코드 |
| 진행을 막는 보고 | `crates/orbivisor-types/src/wire.rs::blocked_by` `crates/orbivisor-types/src/wire.rs::wire_blocked` | `crates/orbivisor-types/src/wire.rs::offline_and_silent_nodes_block_both_ways` `crates/orbivisor-types/src/wire.rs::one_slow_node_holds_the_stage_and_is_named` `crates/orbivisor-types/src/wire.rs::a_node_that_joined_after_the_keys_were_shared_is_waited_for` `crates/orbivisor-types/src/wire.rs::an_unreachable_peer_stops_the_move_before_traffic_uses_the_tunnel` `crates/orbivisor-types/src/wire.rs::an_unsupported_node_blocks_only_turning_on` | 시험 |
| 노드의 보고와 재시도 | `crates/orbivisord/src/wire.rs::WireAgent::spawn` `crates/orbivisord/src/wire.rs::Agent::run` `crates/orbivisord/src/wire.rs::Agent::tick` `crates/orbivisord/src/wire.rs::Agent::write` `crates/orbivisord/src/wire.rs::Agent::turn_off` `crates/orbivisor-driver/src/wire.rs::Wire::unsupported` | — | 코드 |
| 노드 패키지의 터널 장치 설정 | `packaging/deb/control.in`, `packaging/deb/build-deb.sh`, `packaging/deb/orbivisor-sysctl.conf`, `packaging/rpm/orbivisor.spec`, `packaging/rpm/build-rpm.sh` | — | 코드 |
| 장치와 키의 수명 | `crates/orbivisor-driver/src/wire.rs::Wire::ensure_device` `crates/orbivisord/src/wire.rs::Agent::turn_on` | `crates/orbivisor-driver/tests/wire.rs::keys_survive_a_daemon_restart_and_follow_a_node_reboot` | 시험 |
| 공개 키를 알리는 상대 | `crates/orbivisord/src/wire.rs::Agent::announce` `crates/orbivisor-peer/src/server.rs::PeerService::announce_wire_key` `crates/orbivisor-peer/src/server.rs::PeerService::authorize_keys` `crates/orbivisord/src/wire.rs::KeyBook::announced` | — | 코드 |
| 키를 다시 요청한 상대 | `crates/orbivisord/src/wire.rs::KeyBook::announced` `crates/orbivisord/src/wire.rs::Agent::announce` | `crates/orbivisord/src/wire.rs::an_announcement_that_needs_our_key_makes_us_tell_it_again` | 시험 |
| 키와 터널 주소의 일치 | `crates/orbivisord/src/wire.rs::usable` `crates/orbivisord/src/wire.rs::Agent::turn_on` | `crates/orbivisord/src/wire.rs::only_keys_that_match_the_node_record_are_used` `crates/orbivisord/src/wire.rs::a_tunnel_address_claimed_twice_belongs_to_nobody` `crates/orbivisord/src/wire.rs::an_address_this_node_cannot_use_only_drops_that_peer` `crates/orbivisord/src/wire.rs::peers_on_the_device_are_kept_until_their_node_announces_a_key` | 시험 |
| 마지막 연결과 끊긴 시각 | `crates/orbivisord/src/wire.rs::lost_since` `crates/orbivisord/src/wire.rs::Agent::turn_on` `crates/orbivisor-driver/src/wire.rs::Wire::handshakes` | `crates/orbivisord/src/wire.rs::a_lost_peer_keeps_the_time_it_was_lost` | 시험 |
| 방화벽 영역의 차이 | `crates/orbivisor-driver/src/wire.rs::Wire::firewall_problem` `crates/orbivisord/src/wire.rs::Agent::turn_on` | — | 코드 |
| 터널을 보내는 경로 | `crates/orbivisor-driver/src/wire.rs::Wire::apply` `crates/orbivisor-driver/src/wire.rs::Wire::sync_peers` `crates/orbivisor-driver/src/wire.rs::Wire::sync_routes` `crates/orbivisor-driver/src/wire.rs::Wire::set_rules` `crates/orbivisor-driver/src/wire.rs::Wire::set_mark_rule` | — | 코드 |
| 강제 단계의 양방향 차단 | `crates/orbivisor-driver/src/wire.rs::ruleset` `crates/orbivisor-driver/src/wire.rs::Wire::block_plaintext` `crates/orbivisord/src/wire.rs::Agent::turn_on` `crates/orbivisor-driver/src/wire.rs::Wire::apply` `crates/orbivisor-driver/src/bgp/mod.rs::evpn_filter` `crates/orbivisor-driver/src/wire.rs::EVPN_MARK` | `crates/orbivisor-driver/src/wire.rs::plaintext_is_refused_in_both_directions` `crates/orbivisor-driver/tests/wire.rs::turning_it_on_and_off_loses_nothing_and_leaves_no_plaintext` `crates/orbivisor-driver/tests/wire.rs::it_works_over_an_ipv6_underlay` `crates/orbivisor-driver/src/bgp/mod.rs::only_evpn_vnis_pass_to_outside_vteps` | 시험 |
| 재부팅을 위한 차단 | `crates/orbivisor-driver/src/wire.rs::Wire::block_plaintext` `crates/orbivisor-driver/src/wire.rs::boot_unit` `crates/orbivisor-driver/src/wire.rs::Wire::accept_plaintext` | — | 코드 |
| 꺼진 노드의 정리 | `crates/orbivisord/src/wire.rs::Agent::turn_off` `crates/orbivisor-driver/src/wire.rs::Wire::remove` `crates/orbivisord/src/wire.rs::WireAgent::shutdown` | `crates/orbivisor-driver/tests/wire.rs::turning_it_on_and_off_loses_nothing_and_leaves_no_plaintext` `crates/orbivisor-driver/tests/wire.rs::it_works_over_an_ipv6_underlay` `crates/orbivisor-driver/tests/wire.rs::keys_survive_a_daemon_restart_and_follow_a_node_reboot` | 시험 |
| 노드별 암호화 실패 경보 | `crates/orbivisor-api/src/alerts/engine.rs::wire_findings` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/wire.rs::wire_blocked` | `crates/orbivisor-api/tests/alerts.rs::a_node_that_cannot_encrypt_tunnels_raises_wire_encryption_failed` `crates/orbivisor-types/src/alert.rs::wire_encryption_condition` | 시험 |
| CLI 상태와 확인 | `crates/orbivisorctl/src/wire.rs::run` `crates/orbivisorctl/src/wire.rs::print_view` `crates/orbivisorctl/src/wire.rs::reason` | `crates/orbivisorctl/src/wire.rs::the_view_names_the_node_that_holds_it_up` | 시험 |
| 웹의 켜기와 끄기 | `web/src/sdn/SdnPage.tsx::SdnPage` `web/src/sdn/WireCard.tsx::WireCard` | `web/src/sdn/WireCard.test.tsx` | 시험 |

## 확인 메모

- **배포 검토** — 패키지의 권장 항목과 설정 파일 복사를 대조했다. 설치 뒤 배포판별 최종 값과 실제 패킷 전달은 확인하지 않았다.

- **EVPN 영역**: 계획 185가 외부 VXLAN의 예외 표시를 더했다. 시험은 표시를 붙이는 입력·출력 규칙을 단언하고 차단 표가 표시를 받아들이는 부분은 코드로 확인했다. VTEP과 VNI의 선정은 `evpn-zones`가 다룬다.

- **계보**: 계획 182의 `docs/superpowers/specs/2026-12-29-plan182-wire-encryption-design.md` §4~6, §10과 `docs/guide/network.md#노드-간-암호화`를 대조했다.
- **문서와 코드의 차이**: 설계 §5의 연결 끊김 3분과 달리 `lost_since`는 190초 초과에서 시작한다. 기본 경보의 180초는 별도로 센다(대장 `D-1423`). §6의 노드별 마지막 연결 시각은 웹 카드가 표시하지 않는다(대장 `D-1424`).
- **시험이 없는 시나리오**: 아직 보고가 없을 때의 GET, CA 경고 생성, 끄기 예행과 예행의 검사 생략, 끄는 도중 다시 켜는 API, 감사 상세, 최초 장치의 입력·포트·MTU, 장치보다 먼저 막는 순서, 탈퇴, 기본 경보의 시간·오프라인 제외, CLI의 예행과 끄기, 카드 표시 조건과 5초 간격은 코드로 확인했다.
- **시험 범위**: API 시험은 노드 보고를 직접 쓴다. `crates/orbivisor-driver/tests/wire.rs`는 Linux의 `net-it` 기능과 root 권한이 필요한 이름공간 시험이다. 웹 시험은 `show`로 응답을 준비한 뒤 카드의 단추와 요청 본문을 단언한다.
- **다루지 않는 것**: 기능과 롤백 판 비교는 `version-compat`, CA 키 잠금은 `cluster-ca`, 기본 규칙 생성과 경보 전송은 `alert-defaults`·`alerts`, 센서로 가는 복사본은 `port-mirroring`이 다룬다.
- **남은 의문**: 두 노드의 실제 재부팅 순서와 전환 중 패킷 손실은 이 검토에서 재현하지 않았다. 서비스 선후 관계와 이름공간 시험의 단언 범위까지만 확인했다.
