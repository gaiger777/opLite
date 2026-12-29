# evpn-zones

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 185 · 안내서 `docs/guide/network.md#evpn-영역`

## Purpose

운영자는 한 EVPN 영역에 외부 이웃과 터널 종단점, 허용할 VNI 범위를 정한다. 범위 안의 네트워크는 클러스터 밖과 같은 L2를 쓰고 노드 사이는 고정 전달 목록으로 잇는다.

## Requirements

### Requirement: EVPN 영역과 기능 확인

API는 `POST /network-zones`와 `PUT /network-zones/{key}`에서 루트 `cluster.admin`과 공통 영역 조건을 확인하고 모든 노드가 `evpn-zone` 기능을 알릴 때만 EVPN 설정을 받아야 한다(SHALL).

#### Scenario: 기능을 알리지 않은 노드

- **WHEN** 관리자가 정상적인 EVPN 영역을 만들지만 기능을 모르는 노드가 있다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 영역 생성 이후의 변경

- **WHEN** 기능을 모르는 노드가 들어온 뒤 기존 EVPN 설정을 바꾼다
- **THEN** 같은 이유로 거절한다. 지우기는 공통 영역 조건만 본다

### Requirement: 뒷받침과 설정은 한 쌍이다

API와 저장소는 EVPN을 별도 뒷받침으로 구별하고 클러스터에 같은 뒷받침의 영역을 하나만 두어야 한다(SHALL).

#### Scenario: 설정 누락

- **WHEN** `spec.backing.kind=evpn`이면서 `spec.evpn` 또는 `tags`를 빠뜨리거나 다른 종류에 `spec.evpn`을 보낸다
- **THEN** 400으로 거절한다

#### Scenario: 같은 뒷받침

- **WHEN** EVPN과 일반 VXLAN의 독점 키를 구한다
- **THEN** `evpn`과 `vxlan`으로 나뉜다. 이름을 달리해도 EVPN을 둘 만들면 409 `zone_backing_in_use`다

### Requirement: 노드와 이웃의 AS 번호

API는 노드의 AS와 IPv4 이웃 1~4개의 AS를 검사하고, 같은 AS의 이웃만 두거나 다른 AS의 이웃만 두어야 한다(SHALL).

#### Scenario: 내부와 외부를 혼합했다

- **WHEN** 노드 AS가 65010인데 이웃으로 AS 65010과 65000을 함께 둔다
- **THEN** iBGP와 eBGP 혼합으로 거절한다. 이웃이 하나도 없어도 거절한다

#### Scenario: 예약 번호와 같은 주소

- **WHEN** 노드나 이웃의 AS에 0·23456·65535·4294967295 중 하나를 쓰거나 이웃 주소를 거듭 쓴다
- **THEN** 해당 설정을 받지 않는다

#### Scenario: 이웃의 추가 칸

- **WHEN** `bfd=true`를 보내거나 200자를 넘는 설명을 보낸다
- **THEN** 거절한다. 비밀번호를 주면 공백 없는 인쇄 가능 ASCII 1~80자만 받는다

### Requirement: 터널 상대와 이웃 주소

API는 이웃과 외부 터널 종단점(VTEP)의 주소를 IPv4로 제한하고 중복 없는 VTEP 1~64개를 받아야 한다(SHALL).

#### Scenario: 쓸 수 없는 주소

- **WHEN** 이웃에 IPv6를 쓰거나 VTEP에 `0.0.0.0`을 쓴다
- **THEN** 거절한다. 이웃과 VTEP 모두 미지정·루프백·멀티캐스트·전체 브로드캐스트·링크 로컬을 허용하지 않는다

#### Scenario: 같은 장비가 두 역할을 맡는다

- **WHEN** 이웃 하나와 VTEP 하나를 같은 `10.0.0.3`으로 둔다
- **THEN** 허용한다. VTEP 목록 안에서 같은 주소를 두 번 쓰거나 목록을 비우면 거절한다

### Requirement: 클러스터 주소는 외부 종단점에서 뺀다

API는 VTEP과 노드의 터널 주소가 겹치면 거절하고 노드는 나중에 겹친 주소를 제외해야 한다(SHALL).

#### Scenario: 생성 시 충돌

- **WHEN** 노드의 `status.underlay`와 VTEP이 `10.0.0.3`으로 같다
- **THEN** 400이고 메시지에 충돌한 VTEP이 나온다

#### Scenario: 나중에 주소가 바뀐다

- **WHEN** 설정한 두 주소 중 하나를 노드가 쓰게 된다
- **THEN** 남은 주소만 외부 종단점으로 쓴다. 모두 겹치면 EVPN 구성을 만들지 못한 까닭을 남긴다

### Requirement: 비밀번호 가림과 다시 쓰기

API는 이웃의 비밀번호를 `********`로 바꾸어 보이고 그 표시를 돌려받으면 같은 주소와 AS에 저장한 값으로만 채워야 한다(SHALL).

#### Scenario: 일반 응답과 변경 알림

- **WHEN** 비밀번호를 둔 영역의 생성 응답, 목록, 상세 또는 변경 이벤트를 본다
- **THEN** 원문은 없다. 상세와 이벤트에서 비밀번호 칸은 가린 표시다

#### Scenario: VTEP만 교체

- **WHEN** 같은 이웃의 표시를 두고 VTEP을 늘린다
- **THEN** 200이고 기존 비밀번호가 유지된다

#### Scenario: 다른 이웃

- **WHEN** 이전 표시를 새 주소나 AS에 돌려보냈는데 그 조합에 저장한 비밀번호가 없다
- **THEN** 400이며 기존 값은 그대로다

### Requirement: 이력과 저장소의 비밀

저장소는 `network-zone`의 중첩된 `password`를 봉인 대상에 넣고 이력에서는 그 값을 가려야 한다(SHALL).

#### Scenario: 비밀 봉인

- **WHEN** 봉인 기능이 켜진 저장소에서 EVPN 설정을 봉인한 뒤 다시 연다
- **THEN** 봉인한 형태에 이웃 비밀번호 원문이 없고 열면 원래 설정이다

#### Scenario: 설정 이력

- **WHEN** 비밀번호가 있는 영역이 이력에 남는다
- **THEN** 이력에는 비밀 표시가 남는다

### Requirement: 선언 문서의 비밀번호 참조

선언 적용은 `NetworkZone`의 `evpn.neighbors` 처음 네 자리의 비밀번호 참조를 같은 순번·주소·AS의 현재 값으로만 채워야 한다(SHALL).

#### Scenario: 이웃 순서가 달라졌다

- **WHEN** 같은 순번의 주소나 AS가 달라졌는데 `secretRef`를 쓴다
- **THEN** `secret_target_changed`로 막는다. 같은 상대라도 채울 비밀번호가 없으면 `secret_missing`이다

#### Scenario: 영역과 네트워크를 같은 요청에 넣는다

- **WHEN** 네트워크 사전 검사 시 해당 EVPN 영역이 아직 없다
- **THEN** `zone_not_found`만으로 이 단계를 막지 않고 실제 만들 때 다시 확인한다

### Requirement: VNI는 영역 안에서 고른다

API는 `POST /networks`에서 EVPN 영역을 고르거나 `spec.vxlan.evpn=true`를 직접 보냈을 때 EVPN 영역이 있고 그 범위에 드는 VNI만 받아야 한다(SHALL).

#### Scenario: 없는 영역

- **WHEN** 영역이 없는 상태에서 `vxlan`에 `evpn=true`와 VNI 100을 직접 적는다
- **THEN** 404 `zone_not_found`다
- **AND** 네트워크를 만들려면 해당 폴더의 `network.config`와 모든 노드의 `evpn-zone` 기능이 필요하다. 영역 이름으로 만들면 `network-zones` 기능도 확인한다

#### Scenario: 빈 번호

- **WHEN** 범위가 100~101인 `fabric`에 `tag` 없이 첫 네트워크를 만든다
- **THEN** 201이고 `spec.vxlan`은 `{"vni":100,"evpn":true}`다
- **AND** 일반 VXLAN·EVPN·포트 미러링의 사용 번호를 빼고 가장 작은 번호를 고른다. 남는 번호가 없으면 409 `vni_in_use`다

#### Scenario: 상한 밖

- **WHEN** 같은 범위에 `tag=500` 또는 직접 적은 `vxlan.vni=500`과 `evpn=true`를 보낸다
- **THEN** 두 요청 모두 400 `vni_not_allowed`다

### Requirement: 범위 변경과 삭제

API는 EVPN 네트워크가 남은 영역을 지우거나 기존 VNI를 범위 밖으로 밀어내는 변경을 거절해야 한다(SHALL).

#### Scenario: 범위의 첫 번호를 쓰고 있다

- **WHEN** VNI 100인 EVPN 네트워크가 하나인데 범위를 101~199로 바꾼다
- **THEN** 409 `zone_in_use`이고 원래 네트워크가 남는다

#### Scenario: 삭제

- **WHEN** 같은 영역을 `DELETE /network-zones/{key}`로 지운다
- **THEN** 같은 오류와 함께 `details.networks`에 사용 개수가 담긴다

### Requirement: 영역 준비 수와 세션은 다르다

API는 EVPN 영역에서 위트니스를 제외한 노드의 터널 주소 유무로 `nodes_ready`를 세고 세션이 없어도 영역을 사용 가능으로 보여야 한다(SHALL).

#### Scenario: 주소만 있는 노드

- **WHEN** IPv6 터널 주소만 있거나 FRR이 없는 노드에 터널 주소가 있다
- **THEN** 준비 수에는 들지만 외부 연결 성공을 뜻하지 않는다. 오프라인 여부도 이 수에서는 보지 않는다

### Requirement: 물리망으로 잇는 네트워크

노드는 EVPN 표시가 있고 현재 영역 범위에 드는 VXLAN 네트워크만 외부로 잇고 나머지 VNI와 미러링의 VNI를 별도 목록에 두어야 한다(SHALL).

#### Scenario: 범위를 줄인 직후

- **WHEN** 범위는 1~399이고 EVPN의 VNI가 200·100·400, 일반 VXLAN은 300이다
- **THEN** 외부 연결 목록은 100·200, 다른 목록은 300·400이다

#### Scenario: 터널 주소 조건

- **WHEN** 자기 노드의 터널 주소가 IPv6뿐이거나 쓸 외부 종단점이 없다
- **THEN** 해당 노드의 EVPN 설정은 오류다

### Requirement: 고정 전달과 외부 전달

노드는 다른 클러스터 구성원으로 향하는 고정 전달 항목과 FRR이 관리하는 외부 항목을 나누어야 한다(SHALL).

#### Scenario: 같은 노드에서 두 방식의 VXLAN을 쓴다

- **WHEN** 일반 VNI 100과 EVPN VNI 200에 대한 장치를 계산한다
- **THEN** 고정 상대는 모두 유지하며 VTEP `10.0.0.8`은 200의 외부 목록에만 넣는다
- **AND** 장치의 0 MAC 전달 목록을 맞출 때 외부 목록의 주소는 직접 추가하거나 제거하지 않는다

### Requirement: 노드의 EVPN 처리

데몬은 위트니스가 아닌 Linux 노드에서 영역 설정이 있으면 라우터 BGP와 같은 FRR에 EVPN을 적용해야 한다(SHALL).

#### Scenario: 라우터가 없다

- **WHEN** EVPN 영역만 있고 라우터 BGP 설정이 없다
- **THEN** 5초 간격으로 확인하고 감시 변경 뒤에는 300밀리초 동안 모아 다시 계산한다. 라우터 VRF가 없어도 EVPN을 구성한다

#### Scenario: 지원하지 않는 환경

- **WHEN** FRR을 찾지 못하거나 별도 `frr.service`가 실행 중이다
- **THEN** 이 노드의 관리 대상 FRR을 내리도록 요청하고 미지원 사유를 보고한다

#### Scenario: 필터와 적용 차례

- **WHEN** EVPN 구성을 추가하거나 제거한다
- **THEN** 추가할 때 필터 적용 뒤 FRR을 갱신한다. 제거할 때는 FRR을 갱신한 뒤 필터 제거를 시도한다

### Requirement: EVPN 세션 설정

노드는 자기 IPv4 터널 주소를 식별자와 출발지로 쓰고 L2VPN EVPN 주소 계열로 이웃마다 세션을 구성해야 한다(SHALL).

#### Scenario: 다른 AS의 이웃

- **WHEN** 노드 AS 65010, 주소 `10.0.0.1`과 이웃 `10.0.0.3`의 AS 65000을 적용한다
- **THEN** 타이머는 3·9초, 연결 타이머는 5초이고 `ebgp-multihop 8`을 둔다. 같은 AS에는 이 마지막 설정을 넣지 않는다
- **AND** `graceful-restart`의 `restart-time`은 15초이고 `preserve-fw-state`를 켠다

#### Scenario: 받는 경로 수

- **WHEN** 이웃을 활성화한다
- **THEN** `maximum-prefix 10000 restart 10`을 붙이고 기본 IPv4 유니캐스트는 끈다

### Requirement: 경로를 받는 조건

노드는 EVPN 경로에 같은 클러스터에서 EVPN으로 내보내지 않는 VNI의 라우트 타깃이 있으면 먼저 거절하고 지정한 VTEP이 다음 홉이면서 영역 네트워크의 타깃이 있는 경로만 허용하도록 설정해야 한다(SHALL).

#### Scenario: 두 타깃

- **WHEN** EVPN VNI 100과 일반 VNI 300이 함께 있는 구성의 수신 정책을 만든다
- **THEN** 300을 담은 `opl-other` 거절 규칙이 100을 담은 `opl-vni` 허용 규칙보다 앞선다

#### Scenario: 다음 홉과 타깃

- **WHEN** 두 VTEP과 VNI 100·200이 있다
- **THEN** VTEP별로 다음 홉 주소와 허용 타깃을 함께 대조한다. 타깃의 AS 부분은 숫자이고 VNI는 끝까지 일치해야 한다

### Requirement: 경로를 내보내는 조건

노드는 AS 경로가 비어 있고 영역 네트워크의 라우트 타깃이 붙은 경로만 EVPN 이웃에게 내보내도록 설정해야 한다(SHALL).

#### Scenario: 내보내는 목록

- **WHEN** `advertise-all-vni`를 설정한다
- **THEN** 각 이웃에 `opl-out`을 걸어 빈 AS 경로와 `opl-vni`를 동시에 요구한다

### Requirement: 이웃 필터 교체

노드는 VTEP 목록이 달라지면 새 필터를 이웃에 연결하고 나서 옛 필터를 제거해야 한다(SHALL).

#### Scenario: 두 종단점 중 하나만 남긴다

- **WHEN** 외부 주소가 둘에서 하나로 줄고 VNI 200 대신 300을 쓴다
- **THEN** 새 수신 규칙을 만든 뒤 이웃을 바꾸고, 옛 규칙과 더는 쓰지 않는 목록 줄을 지운다

#### Scenario: 라우터만 남긴다

- **WHEN** 라우터와 EVPN이 같은 AS를 쓰다가 EVPN만 없어진다
- **THEN** EVPN 인스턴스와 전용 목록은 없애되 같은 AS를 쓰는 라우터의 VRF는 지우지 않는다

### Requirement: 외부 VXLAN과 노드 암호화의 경계

노드는 지정된 외부 VTEP과 주고받는 UDP 4789 패킷에 영역 네트워크의 VNI가 있을 때만 노드 간 암호화의 평문 예외 표시를 붙여야 한다(SHALL).

#### Scenario: 두 방향의 확인

- **WHEN** VTEP 둘과 VNI 100·200으로 필터를 만든다
- **THEN** 입력과 출력에서 이전 표시를 먼저 지우고, 해당 VTEP과 100·200의 조합에만 `EVPN_MARK`를 붙인다. 해당 VTEP의 다른 VNI는 버린다
- **AND** 암호화 강제 단계에서도 표시가 붙은 외부 구간은 평문이다

#### Scenario: 네트워크가 없다

- **WHEN** 영역만 있고 VNI가 없다
- **THEN** 지정 VTEP 쪽에는 두 방향의 버리기 규칙만 남긴다. EVPN 설정까지 없으면 표 제거만 요청한다

### Requirement: 세션 수신 제한

노드는 EVPN 필터에서 라우터용 인터페이스를 제외한 TCP 179 입력을 IPv4 이웃 주소로 제한해야 한다(SHALL).

#### Scenario: 한 이웃

- **WHEN** 유일한 이웃이 `10.0.0.3`이다
- **THEN** `oplb*`·`oplr*`는 이 제한에서 제외하고 그 외 인터페이스에서 들어온 다른 IPv4 출발지와 IPv6의 TCP 179 입력은 버리도록 한다

### Requirement: 세션의 상태와 경로 수

노드는 `status.evpn`에 이웃별 연결 여부, 상태가 시작된 시각과 받은 경로·보낸 경로 수 또는 오류를 보고해야 한다(SHALL).

#### Scenario: 요약과 상태 변화

- **WHEN** 요약에서 이웃 상태가 `Established`이고 `pfxRcd`·`pfxSnt`가 3·2다
- **THEN** `established=true`와 `received=3`, `sent=2`이며 같은 이웃의 연결 상태가 유지되면 `since`도 지킨다

#### Scenario: 경로 수만 달라졌다

- **WHEN** 현재 데몬이 보고를 마지막으로 쓴 뒤 60초가 지나지 않았고 다른 보고 차이가 없다
- **THEN** 경로 수 변화만으로 다시 쓰지 않는다. 라우터와 EVPN의 보고를 함께 비교한다

#### Scenario: 조회 오류

- **WHEN** 세션을 읽는 호출이 실패한다
- **THEN** `sessions`는 비고 `error`에 이유가 남는다

### Requirement: 영역의 세션 경보

리더는 `evpn_down`을 적용하는 온라인 일반 노드에서 EVPN 영역이 있는데 보고가 없거나 오류가 있거나 맺어진 세션이 하나도 없으면 경보 조건을 참으로 보아야 한다(SHALL).

#### Scenario: 한 이웃이 다시 연결된다

- **WHEN** 세션을 맺지 못했던 노드가 오류 없이 한 이웃과 연결된다
- **THEN** 노드 단위 경보의 해제 대기가 시작된다. 세션 보고의 이웃 주소가 현재 설정에도 있는지는 대조하지 않는다

#### Scenario: 영역이 없거나 노드가 오프라인이다

- **WHEN** 영역이 없어졌거나 해당 노드가 오프라인이다
- **THEN** 조건은 거짓이다. 영역 목록을 읽지 못하면 그 평가를 건너뛰며 위트니스는 대상에서 뺀다

#### Scenario: 기본 규칙

- **WHEN** 모든 노드가 기능을 알리고 기본 규칙 설치 조건을 갖춘다
- **THEN** `default-evpn-down`은 `critical`, 60초다. 사용자 규칙에도 같은 기능을 요구한다

### Requirement: CLI의 영역 만들기와 변경

CLI는 `zone create`에서 `--evpn-asn`을 주면 이웃·VTEP·범위를 함께 요구하고 `zone update`에서는 명시한 목록 전체를 교체해야 한다(SHALL).

#### Scenario: 필수 인자

- **WHEN** `--evpn-asn 65010 --neighbor 10.0.0.3,asn=65000 --vtep 10.0.0.3 --tags 100-199`로 만든다
- **THEN** EVPN 설정에 AS 번호와 두 주소 목록이 담긴다. 이웃을 빠뜨리거나 일반 VXLAN에 VTEP을 주면 실패한다

#### Scenario: 값을 이어 쓰거나 뺀다

- **WHEN** 같은 주소와 AS로 이웃을 다시 주고 `--vtep`에 새 주소 하나를 준다
- **THEN** 이전 비밀번호 표시는 유지하고 VTEP은 새 주소 하나만 남긴다. `password=none`이면 비밀번호를 빼며 `--no-tags`는 실패한다

### Requirement: 웹의 영역 만들기

웹은 EVPN을 고르면 노드 AS와 이웃·VTEP 및 VNI 범위를 입력받고 외부 구간의 평문 통신을 알려야 한다(SHALL).

#### Scenario: 유효하지 않은 종단점

- **WHEN** `/networks`의 영역 만들기에서 EVPN을 고르고 IPv6 VTEP을 섞어 쓴다
- **THEN** IPv4 주소 1~64개를 요구하며 BFD 체크 상자는 보이지 않는다

#### Scenario: 두 종단점

- **WHEN** 이웃 하나와 VTEP 둘, 범위 10000~10999를 넣고 만든다
- **THEN** `backing.kind=evpn`, `tags`, `evpn.asn`·`neighbors`·`vteps`를 보낸다

### Requirement: 웹의 이웃별 상태

웹은 EVPN 영역 상세에서 위트니스를 뺀 각 노드와 이웃 조합별로 상태를 표시해야 한다(SHALL).

#### Scenario: 한 노드만 연결했다

- **WHEN** 첫째 노드는 연결되어 수신 12·송신 4이고 둘째 노드에는 FRR 오류가 있다
- **THEN** 첫째 행에는 이웃 주소·AS와 연결 상태·시각·12·4가 나오고 둘째에는 대기와 빈 값이 나온다. 둘째 노드의 오류도 보인다

#### Scenario: 오프라인 노드

- **WHEN** 오프라인 노드에 마지막 세션 보고가 남았다
- **THEN** 세션은 대기로 보이고 시각·경로 수는 `—`다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| EVPN 영역과 기능 확인 | `crates/orbivisor-api/src/network_zones.rs::require_writer` `crates/orbivisor-api/src/network_zones.rs::check_fabric` `crates/orbivisor-api/src/network_zones.rs::create_network_zone` `crates/orbivisor-api/src/network_zones.rs::update_network_zone` `crates/orbivisor-api/src/network_zones.rs::delete_network_zone` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::EVPN_ZONE` | `crates/orbivisor-api/tests/evpn_zone.rs::evpn_needs_every_node` | 시험 |
| 뒷받침과 설정은 한 쌍이다 | `crates/orbivisor-types/src/network_zone.rs::NetworkZoneSpec::validate` `crates/orbivisor-types/src/network_zone.rs::ZoneBacking::key` `crates/orbivisor-api/src/network_zones.rs::create_network_zone` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` | `crates/orbivisor-cluster/src/exclusive.rs::extracts_zone_backings_and_vnis` `crates/orbivisor-api/tests/evpn_zone.rs::networks_stay_inside_the_vni_range` | 시험 |
| 노드와 이웃의 AS 번호 | `crates/orbivisor-types/src/evpn.rs::EvpnFabric::validate` `crates/orbivisor-types/src/router/bgp.rs::check_asn` `crates/orbivisor-types/src/router/bgp.rs::check_neighbors` | `crates/orbivisor-types/src/evpn.rs::only_ipv4_unicast_neighbors_and_vteps_pass` `crates/orbivisor-types/src/router/bgp.rs::validates` | 시험 |
| 터널 상대와 이웃 주소 | `crates/orbivisor-types/src/evpn.rs::EvpnFabric::validate` `crates/orbivisor-types/src/evpn.rs::unicast` | `crates/orbivisor-types/src/evpn.rs::only_ipv4_unicast_neighbors_and_vteps_pass` | 시험 |
| 클러스터 주소는 외부 종단점에서 뺀다 | `crates/orbivisor-api/src/network_zones.rs::check_fabric` `crates/orbivisor-types/src/evpn.rs::EvpnFabric::outside` `crates/orbivisord/src/overlay.rs::fabric` `crates/orbivisord/src/router_bgp.rs::evpn` | `crates/orbivisor-api/tests/evpn_zone.rs::a_vtep_is_never_a_node_of_the_cluster` `crates/orbivisord/src/overlay.rs::desired_overlays_cover_vxlan_networks_with_the_other_nodes_as_peers` | 시험 |
| 비밀번호 가림과 다시 쓰기 | `crates/orbivisor-api/src/network_zones.rs::view` `crates/orbivisor-api/src/network_zones.rs::check_fabric` `crates/orbivisor-types/src/evpn.rs::EvpnFabric::keep_passwords` `crates/orbivisor-types/src/router/bgp.rs::keep_passwords` `crates/orbivisor-api/src/watch.rs::Filter::redact` `crates/orbivisor-types/src/router/bgp.rs::redact_json` | `crates/orbivisor-api/tests/evpn_zone.rs::the_password_stays_hidden_and_with_its_neighbor` `crates/orbivisor-types/src/evpn.rs::a_stored_password_stays_with_its_address_and_as` | 시험 |
| 이력과 저장소의 비밀 | `crates/orbivisor-types/src/sealed.rs::fields` `crates/orbivisor-types/src/sealed.rs::seal` `crates/orbivisor-types/src/history.rs::secret_paths` `crates/orbivisor-types/src/history.rs::history_mask` | `crates/orbivisor-types/src/sealed.rs::every_secret_is_sealed_and_opens_again` | 시험 |
| 선언 문서의 비밀번호 참조 | `crates/orbivisor-types/src/manifest.rs::secret_fields` `crates/orbivisor-api/src/declarative/kinds/network_zone.rs::to_store` `crates/orbivisor-api/src/declarative/kinds/network_zone.rs::keep_server_fields` `crates/orbivisor-api/src/declarative/kinds/network_zone.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/network.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/secret.rs::restore_kept_if` `crates/orbivisor-api/src/declarative/kinds/secret.rs::missing` | — | 코드 |
| VNI는 영역 안에서 고른다 | `crates/orbivisor-api/src/network_zones.rs::expand` `crates/orbivisor-api/src/network_zones.rs::next_free_vni` `crates/orbivisor-api/src/network_zones.rs::check_evpn_network` `crates/orbivisor-api/src/resources.rs::create_network` `crates/orbivisor-types/src/network_zone.rs::ZoneBacking::expand` `crates/orbivisor-types/src/network_zone.rs::TagRange::contains` | `crates/orbivisor-api/tests/evpn_zone.rs::networks_stay_inside_the_vni_range` `crates/orbivisor-api/src/network_zones.rs::picks_the_lowest_free_vni_in_the_range` | 시험 |
| 범위 변경과 삭제 | `crates/orbivisor-api/src/network_zones.rs::check_fabric` `crates/orbivisor-api/src/network_zones.rs::update_network_zone` `crates/orbivisor-api/src/network_zones.rs::delete_network_zone` `crates/orbivisor-types/src/network_zone.rs::zone_backing` | `crates/orbivisor-api/tests/evpn_zone.rs::networks_stay_inside_the_vni_range` | 시험 |
| 영역 준비 수와 세션은 다르다 | `crates/orbivisor-api/src/network_zones.rs::view` `crates/orbivisor-api/src/network_zones.rs::load_view` | — | 코드 |
| 물리망으로 잇는 네트워크 | `crates/orbivisord/src/router_bgp.rs::evpn` `crates/orbivisord/src/overlay.rs::fabric` `crates/orbivisord/src/overlay.rs::desired_overlays` | `crates/orbivisord/src/router_bgp.rs::evpn_carries_only_the_networks_of_its_zone` | 시험 |
| 고정 전달과 외부 전달 | `crates/orbivisord/src/overlay.rs::desired_overlays` `crates/orbivisor-driver/src/net.rs::IpRoute::sync_overlay` `crates/orbivisor-driver/src/net.rs::parse_fdb_dsts` | `crates/orbivisord/src/overlay.rs::desired_overlays_cover_vxlan_networks_with_the_other_nodes_as_peers` | 시험 |
| 노드의 EVPN 처리 | `crates/orbivisord/src/router_bgp.rs::BgpAgent::spawn` `crates/orbivisord/src/router_bgp.rs::Agent::run` `crates/orbivisord/src/router_bgp.rs::Agent::tick` `crates/orbivisord/src/router_bgp.rs::changed` `crates/orbivisor-driver/src/bgp/mod.rs::Bgp::unsupported` `crates/orbivisor-driver/src/bgp/mod.rs::Bgp::sync` | — | 코드 |
| EVPN 세션 설정 | `crates/orbivisor-driver/src/bgp/config.rs::fabric` `crates/orbivisor-driver/src/bgp/config.rs::neighbor` `crates/orbivisor-driver/src/bgp/config.rs::EVPN_RESTART_TIME` `crates/orbivisor-driver/src/bgp/config.rs::MAX_EVPN_PREFIXES` | `crates/orbivisor-driver/src/bgp/config.rs::evpn_takes_and_tells_only_its_vnis` | 시험 |
| 경로를 받는 조건 | `crates/orbivisor-driver/src/bgp/config.rs::fabric` `crates/orbivisord/src/router_bgp.rs::evpn` | `crates/orbivisor-driver/src/bgp/config.rs::evpn_takes_and_tells_only_its_vnis` | 시험 |
| 경로를 내보내는 조건 | `crates/orbivisor-driver/src/bgp/config.rs::fabric` | `crates/orbivisor-driver/src/bgp/config.rs::evpn_takes_and_tells_only_its_vnis` | 시험 |
| 이웃 필터 교체 | `crates/orbivisor-driver/src/bgp/config.rs::fabric` `crates/orbivisor-driver/src/bgp/config.rs::changes` | `crates/orbivisor-driver/src/bgp/config.rs::evpn_changes_touch_only_what_changed` | 시험 |
| 외부 VXLAN과 노드 암호화의 경계 | `crates/orbivisor-driver/src/bgp/mod.rs::evpn_filter` `crates/orbivisor-driver/src/wire.rs::ruleset` `crates/orbivisor-driver/src/wire.rs::EVPN_MARK` | `crates/orbivisor-driver/src/bgp/mod.rs::only_evpn_vnis_pass_to_outside_vteps` | 시험 |
| 세션 수신 제한 | `crates/orbivisor-driver/src/bgp/mod.rs::evpn_filter` | `crates/orbivisor-driver/src/bgp/mod.rs::only_evpn_vnis_pass_to_outside_vteps` | 시험 |
| 세션의 상태와 경로 수 | `crates/orbivisord/src/router_bgp.rs::Agent::report` `crates/orbivisord/src/router_bgp.rs::keep_since` `crates/orbivisord/src/router_bgp.rs::differs` `crates/orbivisor-driver/src/bgp/mod.rs::Bgp::evpn_sessions` `crates/orbivisor-driver/src/bgp/mod.rs::parse_sessions` `crates/orbivisor-types/src/evpn.rs::NodeEvpn` | `crates/orbivisor-driver/src/bgp/mod.rs::sessions_are_read_from_the_summary` `crates/orbivisord/src/router_bgp.rs::a_session_keeps_its_time_until_it_changes` | 시험 |
| 영역의 세션 경보 | `crates/orbivisor-api/src/alerts/engine.rs::evpn_findings` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/alerts/trees.rs::from_bools` | `crates/orbivisor-api/tests/alerts.rs::a_node_without_an_evpn_session_raises_evpn_down` `crates/orbivisor-types/src/alert.rs::evpn_condition` | 시험 |
| CLI의 영역 만들기와 변경 | `crates/orbivisorctl/src/zone.rs::create_spec` `crates/orbivisorctl/src/zone.rs::fabric` `crates/orbivisorctl/src/zone.rs::update_spec` `crates/orbivisorctl/src/routing.rs::parse_neighbor` `crates/orbivisorctl/src/routing.rs::with_kept` | `crates/orbivisorctl/src/zone.rs::create_parsing_and_spec` `crates/orbivisorctl/src/zone.rs::evpn_zones_take_a_fabric` | 시험 |
| 웹의 영역 만들기 | `web/src/networks/zones/ZoneCreate.tsx::EvpnForm` `web/src/networks/zones/ZoneCreate.tsx::zoneErrors` `web/src/networks/zones/ZoneCreate.tsx::zoneRequest` `web/src/routing/bgp/form.ts::peeringErrors` `web/src/routing/bgp/form.ts::toNeighbors` | `web/src/networks/NetworksPage.test.tsx` | 시험 |
| 웹의 이웃별 상태 | `web/src/networks/zones/ZonesTab.tsx::EvpnSection` `web/src/networks/zones/EvpnSection.tsx::EvpnSection` | `web/src/networks/NetworksPage.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 185 §3~6과 안내서의 EVPN 영역을 대조했다. EVPN 영역은 커널 VXLAN을 물리망까지 확장한다. OVN 논리 스위치 확장과 L3 EVPN은 제외한다.
- **문서와 코드의 차이**: 설계 §4에는 노드가 받은 VTEP 수를 보고한다고 적혀 있지만 실제 `NodeEvpn`에는 세션별 경로 수와 오류가 있다(대장 `D-1432`). 설계 §3은 BFD의 기본값을 끔으로 적었지만 API는 켜기를 거절한다(대장 `D-1433`).
- **시험이 없는 시나리오**: 변경 시 기능 확인, 다른 종류의 EVPN 설정, 이력·이벤트 가림, 폴더 권한, 선언 비교·사전 검사, 삭제와 준비 수, 미러링 VNI 분리, 실제 FDB 정리 분기, 에이전트의 재계산과 실패, iBGP의 여러 홉 설정 생략, 라우터 인터페이스·IPv6 제외, 평문 예외 적용, 보고 조회 실패, 기본 경보 시간·제외 조건·이웃 변경 직후 판정, 웹 안내와 오프라인 표시는 코드로 확인했다.
- **시험 범위**: 경로 정책과 패킷 필터 시험은 생성한 설정 글을 단언한다. 보고 시험은 공통 세션 해석과 갱신 비교를, 경보 시험은 직접 쓴 상태에 따른 반응을 확인한다. 설계 §2.1의 이름공간 실험을 이 검토에서 재현하지 않았다. 실제 스위치와의 상호 운용, 장애·이주 중 유실과 복구 시간은 판단하지 않는다.
- **다루지 않는 것**: 영역 공통 권한과 삭제는 `network-zones`, VNI 독점은 `networks`, 노드 사이 장치는 `vxlan-devices`, 라우터 VRF와 공통 FRR 관리는 `router-bgp`, 노드 사이 암호화 단계는 `wire-encryption`에서 다룬다.
- **남은 의문**(대장 `Q-1990`): 이웃을 교체한 직후에는 옛 이웃의 세션만 맺어졌다는 보고로 경보가 꺼져 있는데 영역 상세에서는 새 이웃이 대기로 보일 수 있다. `crates/orbivisor-api/src/alerts/engine.rs::evpn_findings`와 `web/src/networks/zones/EvpnSection.tsx::EvpnSection`을 대조했다. 코드로만 확인했고 재현하지 않았다.
