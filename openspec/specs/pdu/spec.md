# pdu

> 기준 main `79184548` (2026-12-27) · 도메인 observe · 계보 계획 123 · 안내서 `docs/guide/energy.md#스마트-pdu`

## Purpose

스마트 PDU는 콘센트마다 전력을 재는 랙 전원 장치다. 클러스터 관리자가 PDU를 등록하고 노드에 전원을 주는 콘센트를 짝지으면, 리더가 PDU를
주기적으로 읽어 노드마다 콘센트 합을 보내고 노드는 그것을 자기 전력으로 쓴다. 쓰기 계정을 따로 두면 대기에 들어간 노드의 콘센트를 끄고, 깨울 때
끄고 켠다. 강제 차단에 등록한 콘센트는 모두 끄고 전원이 차단됐는지 확인한다. 언제 재우고 깨우는지는 `node-standby`가,
강제 차단의 설정과 판정은 `node-fencing`이, 노드 전력의 원천 차례와 기록은 `energy`가 다룬다.

## Requirements

### Requirement: PDU는 읽기도 바꾸기도 클러스터 관리자만 한다

API는 `GET /pdus`, `GET /pdus/{key}`, `POST /pdus`, `PUT /pdus/{key}`, `DELETE /pdus/{key}`, `POST /pdus/{key}/test`, `POST /pdus/probe`에
모두 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 운영자

- **GIVEN** 역할이 `operator`인 사용자가 있다
- **WHEN** 그 사용자가 `GET /pdus`나 `POST /pdus`를 부른다
- **THEN** 403이다

#### Scenario: 관리자

- **WHEN** 관리자가 `{"name": "rack1-a", "spec": {"address": "127.0.0.1:16100", "protocol": "snmp", "read": {…}}}`로 `POST /pdus`를 부른다
- **THEN** 201이고 종류 `pdu`의 리소스가 생기며, `spec.auth`는 `sha256`, `spec.vendor`는 `auto`, `spec.poll_secs`는 20이다
- **AND** 등록은 PDU에 연결하지 않으므로 `status.reachable`은 아직 없다

#### Scenario: 이름이 겹친다

- **GIVEN** PDU `rack1-a`가 등록되어 있다
- **WHEN** 관리자가 같은 이름으로 `POST /pdus`를 부른다
- **THEN** 409 `name_taken`이다
- **AND** 이름이 UUID 꼴이거나 리소스 이름 규칙에 어긋나면 400이다

### Requirement: PDU 비밀번호는 저장만 하고 다시 내보내지 않는다

API는 PDU를 보일 때 `read`와 `control`의 비밀번호 대신 `has_password`와 `has_priv_password`만 담고, 감사의 설명에도 비밀번호를 넣지 않아야
한다(SHALL).

#### Scenario: 만든 뒤 읽는다

- **GIVEN** 두 비밀번호를 준 SNMPv3 PDU `rack1-a`를 만들었다
- **WHEN** 만들기의 답과 `GET /pdus`를 본다
- **THEN** `spec.read.has_password`와 `spec.read.has_priv_password`는 `true`이고 어디에도 비밀번호가 없다

#### Scenario: 감사

- **WHEN** 관리자가 감사 로그에서 그 만들기를 본다
- **THEN** 설명은 `pdu create rack1-a (snmp 127.0.0.1:16100 v3 sha256 auto)` 꼴이고 비밀번호가 없다
- **AND** 쓰기 계정이 있으면 `, control on`이, `allow_legacy`면 `, legacy allowed`가 붙는다

#### Scenario: 설정 이력

- **WHEN** PDU의 비밀번호를 바꾼 판이 설정 이력에 남는다
- **THEN** `password`와 `priv_password` 자리에는 값 대신 바뀌었다는 표시만 남는다

### Requirement: 모든 노드가 PDU를 알 때만 등록하고 읽는다

API와 리더는 `pdu-power`를 알리지 않은 노드가 하나라도 있으면 PDU의 등록·바꾸기·시험·지문 재기와 콘센트 매핑을 409 `cluster_upgrading`으로
거절하고 PDU를 읽지 않아야 한다(SHALL).

#### Scenario: 섞인 판에서 등록한다

- **GIVEN** 롤링 업그레이드 중이라 `pdu-power`를 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에 `POST /pdus`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 보기와 지우기

- **GIVEN** 같은 상태에서 등록된 PDU가 있다
- **WHEN** `GET /pdus`나 `DELETE /pdus/{key}`를 부른다
- **THEN** 기능을 까닭으로 거절하지 않는다

### Requirement: 주소는 호스트와 포트만 받는다

API는 PDU의 `address`가 호스트 이름이나 IP에 선택으로 `:포트`를 붙인 253자 이하의 글이 아니면 400 `invalid_pdu`로 거절해야 한다(SHALL).

#### Scenario: URL이나 사용자 정보

- **WHEN** `address`를 `http://10.0.0.1/x`, `user@10.0.0.1`, `10.0.0.1/admin` 가운데 하나로 해 `POST /pdus`를 부른다
- **THEN** 400 `invalid_pdu`다

#### Scenario: 포트를 뺀다

- **WHEN** 포트 없는 주소를 준다
- **THEN** SNMP는 161, Redfish는 443으로 연결한다
- **AND** 포트가 있는 IPv6 주소는 `[fd00::5]:161`처럼 괄호로 적고, 포트 0이나 65535를 넘는 값은 받지 않는다

#### Scenario: 지문 재기의 주소

- **WHEN** `POST /pdus/probe`에 `http://10.0.0.1`을 준다
- **THEN** 같은 검사로 400 `invalid_pdu`다

### Requirement: 약한 SNMP는 동의가 있어야 받는다

API는 `snmp_version`이 `v2c`이거나 SNMPv3의 `auth`가 `sha1`인 PDU를 `allow_legacy`가 `true`가 아니면 400 `invalid_pdu`로 거절해야 한다(SHALL).

#### Scenario: v2c

- **WHEN** `allow_legacy` 없이 `"snmp_version": "v2c"`인 PDU를 만든다
- **THEN** 400이고 까닭에 `allow_legacy`가 있다
- **AND** `"allow_legacy": true`를 더하면 201이다

#### Scenario: SHA-1

- **WHEN** `allow_legacy` 없이 `"auth": "sha1"`인 SNMPv3 PDU를 만든다
- **THEN** 400이고 까닭은 `SHA-1 authentication is weak`로 시작한다

### Requirement: PDU 설정은 프로토콜에 맞는 칸과 범위만 받는다

API는 `poll_secs`가 15~30이 아니거나, 자격 증명이 프로토콜이 요구하는 꼴이 아니거나, SNMP PDU에 `fingerprint`·`rack_pdu`가
있거나, Redfish PDU에 `v2c`·`allow_legacy`·SNMP 제조사가 있거나 `fingerprint`·`rack_pdu`의 꼴이 틀리면 400 `invalid_pdu`로 거절해야 한다(SHALL).

#### Scenario: 읽는 간격

- **WHEN** `poll_secs`를 5나 31로 준다
- **THEN** 400이고 까닭은 `poll_secs must be 15-30`이다

#### Scenario: 자격 증명

- **WHEN** SNMPv3 PDU의 `read.priv_password`를 빼거나 7자로 준다
- **THEN** 400이다(SNMPv3는 1~32자 `user`와 8~128자인 두 비밀번호가 있어야 한다)
- **AND** v2c는 1~64자 커뮤니티를 `password`로만 받고 `user`를 받지 않으며, Redfish는 1~64자 `user`와 1~128자 `password`를 받고
  `priv_password`를 받지 않는다. `control`도 같은 검사를 거친다

#### Scenario: 다른 프로토콜의 칸

- **WHEN** SNMP PDU에 `fingerprint`나 `rack_pdu`를, 또는 `fingerprint`를 준 Redfish PDU에 `"vendor": "apc"`나 `"allow_legacy": true`를 준다
- **THEN** 400이다

#### Scenario: 지문과 랙 PDU id

- **WHEN** Redfish PDU의 `fingerprint`를 콜론이나 공백이 있든 없든 16진수 64자로 준다
- **THEN** `AB:CD:…`처럼 대문자를 콜론으로 나눈 꼴로 저장하고, 64자가 아니거나 16진수가 아니면 400이다
- **AND** `rack_pdu`는 32자까지의 글자·숫자·`.`·`_`·`-`만 받고, 빈 글이면 없는 것으로 본다

### Requirement: Redfish PDU는 확인한 인증서 지문이 있어야 등록하고 읽는다

API는 `fingerprint` 없는 Redfish PDU를 서버 인증서의 SHA-256 지문을 재어 409 `untrusted_certificate`로 거절하고, 노드는 저장된 지문과 다른 인증서를
내미는 PDU를 읽지 않아야 한다(SHALL).

#### Scenario: 지문 없이 등록한다

- **WHEN** `fingerprint` 없이 Redfish PDU를 만든다
- **THEN** 409 `untrusted_certificate`이고 `details.fingerprint`에 잰 지문이 있다
- **AND** PDU에 TLS로 닿지 못하면 502 `pdu_unreachable`이다

#### Scenario: 지문만 잰다

- **WHEN** `{"address": "10.0.9.22"}`로 `POST /pdus/probe`를 부른다
- **THEN** 200이고 답은 `fingerprint` 하나이며, TLS 핸드셰이크에서 끊으므로 자격 증명을 보내지 않는다

#### Scenario: 지문이 다르다

- **GIVEN** 실제 인증서와 다른 지문으로 등록한 PDU `rack2`가 있다
- **WHEN** `POST /pdus/rack2/test`를 부른다
- **THEN** 502 `pdu_unreachable`이고 까닭은 인증서가 고정한 지문과 다르다는 것이다
- **AND** 핸드셰이크 안에서 끊으므로 자격 증명을 담은 요청은 나가지 않는다

#### Scenario: 지문을 빼고 바꾼다

- **GIVEN** 지문을 넣어 등록한 Redfish PDU가 있다
- **WHEN** `fingerprint`를 뺀 스펙을 `PUT`한다
- **THEN** 저장된 지문을 쓰지 않는다. 비밀번호도 뺐으면 400 `password_required`이고, 비밀번호를 주었으면 지문을 재어 409
  `untrusted_certificate`다

### Requirement: 빠진 비밀번호는 같은 곳일 때만 저장된 것을 쓴다

API는 `PUT /pdus/{key}`에 비밀번호가 빠졌으면 프로토콜·주소·SNMP 판·인증 방식·지문·그 계정의 사용자가 모두 그대로일 때만 저장된 것을 쓰고,
저장된 것이 있는데 하나라도 바뀌었으면 400 `password_required`로 거절해야 한다(SHALL).

#### Scenario: 간격만 바꾼다

- **WHEN** 비밀번호 없이 같은 주소와 사용자에 `"poll_secs": 30`을 `PUT`한다
- **THEN** 200이고 `spec.poll_secs`는 30, `spec.read.has_password`는 `true`다

#### Scenario: 주소를 바꾼다

- **WHEN** 비밀번호 없이 `address`를 다른 주소로 바꾼다
- **THEN** 400 `password_required`다

#### Scenario: 쓰기 계정의 사용자만 바꾼다

- **WHEN** `control.user`를 바꾸고 `control.password`를 뺀다
- **THEN** 400 `password_required`이고, 바꾸지 않은 `read`의 비밀번호는 저장된 것을 쓸 수 있다

#### Scenario: 빈 글

- **WHEN** 비밀번호를 빈 문자열로 준다
- **THEN** 저장된 것을 쓰지 않고 없는 것으로 보아 형식 검사를 한다

### Requirement: PDU 바꾸기는 스펙 전체를 판을 확인하고 바꾼다

API는 `PUT /pdus/{key}`를 받으면 보낸 `labels`와 `spec`으로 통째로 바꾸고, `If-Match`(없으면 요청이 읽은 판)가 저장할 때의 판과 다르면 412
`revision_mismatch`로 거절해야 한다(SHALL).

#### Scenario: 옛 판

- **GIVEN** 화면이 PDU를 읽은 뒤 다른 관리자가 그 PDU를 바꿨다
- **WHEN** 읽었던 `revision`을 `If-Match`로 보낸다
- **THEN** 412 `revision_mismatch`다

#### Scenario: 쓰기 계정을 뺀다

- **WHEN** `control`이 없는 스펙을 `PUT`한다
- **THEN** 저장된 쓰기 계정이 지워지고 답에 `spec.control`이 없다

#### Scenario: 리더가 상태를 썼다

- **WHEN** 읽은 뒤 리더가 그 PDU의 `status`를 바꿔 썼다
- **THEN** 상태 쓰기도 판을 올리므로 옛 판의 `If-Match`는 412다

#### Scenario: 이 PDU가 강제 차단에 쓰인다

- **WHEN** 노드의 `pdu` 차단 방법이 쓰는 PDU에서 `control`을 없애거나 `address`·`protocol`·`vendor`·`rack_pdu` 중 하나를 바꾼다
- **THEN** 409 `pdu_in_fencing`이다. 해당 차단 방법을 먼저 제거해야 한다

### Requirement: 노드가 콘센트를 쓰는 PDU는 지우지 않는다

API는 `DELETE /pdus/{key}`를 그 PDU의 콘센트를 매핑한 노드가 있으면 409 `pdu_in_use`로 거절하고, 없으면 지우고 204로 답해야 한다(SHALL).

#### Scenario: 매핑한 노드가 있다

- **GIVEN** 노드 `node1`이 `rack1-a`의 콘센트 1과 2를 쓴다
- **WHEN** `DELETE /pdus/rack1-a`를 부른다
- **THEN** 409 `pdu_in_use`이고 까닭에 노드 이름이 있다
- **AND** `GET /pdus/rack1-a`의 `spec.mapped`는 `{"node1": ["1", "2"]}`다

#### Scenario: 매핑이 없다

- **WHEN** 아무 노드도 쓰지 않는 PDU를 지운다
- **THEN** 204다

#### Scenario: 옛 판으로 지운다

- **GIVEN** 아무 노드도 쓰지 않는 PDU를 읽은 뒤 다른 관리자가 바꿨다
- **WHEN** 읽었던 `revision`을 `If-Match`로 `DELETE /pdus/{key}`를 부른다
- **THEN** 412 `revision_mismatch`다
- **AND** 매핑한 노드가 있으면 판이 달라도 409 `pdu_in_use`가 먼저다

### Requirement: 노드에는 있는 PDU의 콘센트를 여덟 개까지 짝짓는다

API는 `PUT /nodes/{key}/hardware-settings`의 `power.outlets`가 없는 PDU를 가리키거나, 8개를 넘거나, 같은 콘센트를 두 번 적었거나, 콘센트 id가
`[A-Za-z0-9._-]` 1~32자가 아니면 400으로 거절해야 한다(SHALL).

#### Scenario: 이중 전원

- **WHEN** `{"power": {"source": "pdu", "outlets": [{"pdu": "rack1-a", "outlet": "1"}, {"pdu": "rack1-a", "outlet": "2"}]}}`를 `PUT`한다
- **THEN** 200이고 그 노드의 콘센트는 둘이다

#### Scenario: 없는 PDU

- **WHEN** `{"pdu": "nope", "outlet": "1"}`을 매핑한다
- **THEN** 400이고 까닭은 `power.outlets: pdu "nope" does not exist`다

#### Scenario: 콘센트 없이 원천만

- **WHEN** `outlets` 없이 `"source": "pdu"`만 둔다
- **THEN** 400이고 까닭은 `power.source pdu needs power.outlets`다

### Requirement: 콘센트 하나는 한 노드에만 짝짓는다

API는 다른 노드가 이미 쓰는 PDU와 콘센트의 짝을 매핑하려 하면 409 `outlet_in_use`로 거절해야 한다(SHALL).

#### Scenario: 다른 노드의 콘센트

- **GIVEN** 노드 `a`가 `rack1-a`의 콘센트 7을 쓴다
- **WHEN** 노드 `b`에 `{"pdu": "rack1-a", "outlet": "7"}`을 매핑한다
- **THEN** 409 `outlet_in_use`이고 까닭은 `outlet rack1-a/7 already powers node "a"`다

### Requirement: 연결 시험은 요청받은 노드가 저장된 설정으로 한 번 읽는다

API는 `POST /pdus/{key}/test`를 받으면 요청받은 노드에서 저장된 읽기 계정으로 모든 콘센트를 한 번 읽어 답하고, 읽지 못하면 502 `pdu_unreachable`로
답해야 한다(SHALL).

#### Scenario: 읽는다

- **GIVEN** 콘센트가 셋인 APC PDU를 등록했다
- **WHEN** 시험을 부른다
- **THEN** 200이고 `tested_from`은 노드 이름, `vendor`는 `apc`이며 `outlets`에 콘센트마다 `id`·`watts`·`energy_wh`·`on`이 있다
- **AND** PDU가 입력 전력을 알리면 `inlet_w`가 있다

#### Scenario: 쓰기 계정이 있다

- **GIVEN** PDU에 `control`이 있다
- **WHEN** 시험을 부른다
- **THEN** 쓰기 계정으로도 읽어 보고 그 결과를 `control_ok`에 담으며, 콘센트는 켜거나 끄지 않는다
- **AND** 쓰기 계정으로만 읽지 못하면 200에 `control_ok`가 `false`다

#### Scenario: 상태는 바꾸지 않는다

- **GIVEN** 리더가 읽지 못해 `status.reachable`이 `false`인 PDU가 있다
- **WHEN** 시험이 200으로 끝난다
- **THEN** `status`는 그대로이고, 리더의 다음 회차가 읽어야 바뀐다

### Requirement: 시험과 지문 재기는 5초에 한 번만 받는다

API는 같은 PDU의 시험이나 같은 `호스트:포트`의 지문 재기를 그 노드에서 5초 안에 다시 받으면 429 `rate_limited`로 거절해야 한다(SHALL).

#### Scenario: 곧바로 다시 시험한다

- **WHEN** 앞 시험을 받은 지 5초가 지나기 전에 같은 PDU를 다시 시험한다
- **THEN** 429 `rate_limited`다

#### Scenario: 지문을 잰 뒤 지문 없이 등록한다

- **WHEN** `POST /pdus/probe` 뒤 5초 안에 같은 주소의 Redfish PDU를 `fingerprint` 없이 만든다
- **THEN** 등록도 지문을 재려 하므로 429 `rate_limited`다

### Requirement: SNMP PDU는 제조사 프로필로 콘센트를 해석한다

노드는 SNMP PDU를 APC·Raritan·Eaton·Vertiv 프로필 가운데 고른 것으로 해석하고, `vendor`가 `auto`면 `sysObjectID`로 프로필을 찾되 찾지 못하면 읽기를
실패로 해야 한다(SHALL).

#### Scenario: 저절로 찾는다

- **WHEN** `sysObjectID`가 `1.3.6.1.4.1.318`로 시작하는 PDU를 읽는다
- **THEN** 프로필은 `apc`다(`13742`는 `raritan`, `534`는 `eaton`, `21239`는 `vertiv`)

#### Scenario: 모르는 제조사

- **WHEN** 네 제조사가 아닌 PDU를 `auto`로 읽는다
- **THEN** 까닭이 `unknown vendor (sysObjectID …); set the vendor`인 실패다

#### Scenario: 장치가 여럿인 PDU

- **WHEN** Raritan의 둘째 PDU나 Eaton의 둘째 장치에 있는 콘센트를 읽는다
- **THEN** 콘센트 id는 `2.3`, `1.1`처럼 장치 번호를 앞에 붙이고, 첫 장치의 것은 콘센트 번호만 쓴다

#### Scenario: 지원하지 않는 값

- **WHEN** 콘센트의 W가 음수이거나 100,000을 넘는다
- **THEN** 그 콘센트의 `watts`는 없음이다

#### Scenario: Raritan 전원 상태

- **WHEN** Raritan의 전원 값으로 7, 8, -1을 읽는다
- **THEN** `on`은 차례로 참, 거짓, 모름이다

#### Scenario: APC 번호가 겹친다

- **WHEN** APC의 계량 표나 스위치 표 한 곳에서 같은 콘센트 번호를 두 번 읽는다
- **THEN** 해당 번호의 전원 상태는 모름이다

### Requirement: SNMPv3는 늘 인증하고 암호화하며 확인한 답만 읽는다

노드는 SNMPv3로 값을 묻거나 쓰는 요청을 고른 인증 방식과 AES-128로 서명하고 암호화해 보내고, 서명이 맞지 않거나 메시지 id나 요청 id가 다른 답은 값으로 쓰지 않아야
한다(SHALL).

#### Scenario: 비밀번호가 틀렸다

- **WHEN** 틀린 인증 비밀번호로 PDU를 읽는다
- **THEN** 까닭이 `authentication failed (wrong digest)`인 실패이고 까닭에 비밀번호나 주소가 없다

#### Scenario: 답이 없다

- **WHEN** PDU가 답하지 않는다
- **THEN** 요청 하나를 3초씩 모두 세 번 보내고 까닭 `timed out`으로 실패한다
- **AND** 한 회차 전체는 15초를 넘지 않고, 모든 열을 함께 걷는 요청은 32개까지이며 넘으면 `the SNMP table is too large`로 실패한다

#### Scenario: PDU의 SNMP 엔진이 다시 켜졌다

- **GIVEN** 리더가 읽어 온 PDU의 엔진이 다시 켜져 엔진 시각이나 엔진 id가 달라졌다
- **WHEN** 다음 회차에 PDU가 시각이 맞지 않는다거나 모르는 엔진이라고 답한다
- **THEN** 시각을 맞추거나 엔진을 다시 찾아 같은 요청을 한 번 더 보낸다

### Requirement: Redfish PDU는 콘센트를 한 번에 읽고 안 되면 하나씩 읽는다

노드는 Redfish PDU의 `RackPDUs/{rack_pdu}/Outlets`(`rack_pdu`가 없으면 첫 멤버)를 확장 요청 한 번으로 읽고, 답에 콘센트 리소스가 담겨 오지
않으면 매핑한 콘센트를 32개까지 하나씩 읽어야 한다(SHALL).

#### Scenario: 확장을 아는 PDU

- **WHEN** 콘센트 `A3`이 188.5 W, 12.25 kWh인 PDU를 시험한다
- **THEN** `vendor`는 `redfish`, `outlets[0].id`는 `A3`, `energy_wh`는 12250이고 `model`은 PDU가 알린 모델이다

#### Scenario: 확장을 모르는 PDU

- **WHEN** 확장 요청에 2xx로 답하되 콘센트 리소스를 담아 주지 않는 PDU를 리더가 읽는다
- **THEN** 노드에 매핑한 콘센트만 하나씩 읽는다
- **AND** 매핑한 콘센트가 없거나 연결 시험이면 앞의 32개를 읽는다

#### Scenario: 받지 않는 답

- **WHEN** 랙 PDU나 콘센트를 묻는 요청에 PDU가 리다이렉트나 1 MiB를 넘는 답을 주거나 10초 넘게 답하지 않는다
- **THEN** 따라가거나 기다리지 않고 그 회차는 실패다
- **AND** 입력 전력(`Mains`)만 읽지 못했으면 회차는 성공이고 `inlet_w`가 없다

#### Scenario: 쓸 수 없는 콘센트 id

- **WHEN** 확장 답의 콘센트 하나가 `Id`로 `a b`처럼 `[A-Za-z0-9._-]` 1~32자가 아닌 글을 준다
- **THEN** 그 콘센트만 빼고 나머지 콘센트를 읽는다

### Requirement: 리더만 PDU를 정한 간격으로 읽는다

리더는 PDU마다 `poll_secs`에 PDU마다 정해진 0~2초를 더한 간격으로 모든 콘센트를 읽고, 읽지 못하면 30초부터 두 배씩 300초까지 간격을 늘려야
한다(SHALL).

#### Scenario: 읽힌다

- **GIVEN** `poll_secs`가 20인 PDU가 읽힌다
- **WHEN** 한 회차를 시작했다
- **THEN** 다음 회차는 그 시작부터 20~22초가 지난 뒤에 한다(때가 되었는지는 2초마다 본다)
- **AND** 같은 때에 읽기 시작한 다른 PDU가 늦으면 그것이 끝날 때까지 밀린다

#### Scenario: 계속 읽지 못한다

- **WHEN** PDU가 잇달아 실패한다
- **THEN** 다음 회차는 실패한 회차의 시작부터 30, 60, 120, 240초 뒤이고 그 뒤로는 300초마다다
- **AND** 한 번 읽히면 `poll_secs` 간격으로 돌아온다

#### Scenario: 리더가 바뀌었다

- **WHEN** 다른 노드가 리더가 된다
- **THEN** 옛 리더는 읽기를 멈추고 기억한 값을 버리며, 새 리더가 처음부터 센다

### Requirement: 리더는 회차의 결과를 PDU 상태에 적는다

리더는 회차마다 `status`의 `reachable`·`vendor`·`model`·`outlets`·`error`를 셈해 저장된 것과 다를 때만 쓰고 W 값은 쓰지 않아야 한다(SHALL).

#### Scenario: 읽었다

- **WHEN** 콘센트가 셋인 APC PDU를 읽었다
- **THEN** `status.reachable`은 `true`, `status.vendor`는 `apc`, `status.outlets`는 3이고 `status.error`는 없다

#### Scenario: 읽지 못했다

- **GIVEN** 앞서 읽힌 PDU의 비밀번호를 틀린 것으로 바꿨다
- **WHEN** 리더가 다시 읽는다
- **THEN** `status.reachable`은 `false`이고 `status.error`에 200자까지의 까닭이 있으며 비밀번호는 없다
- **AND** `vendor`·`model`·`outlets`는 마지막으로 읽은 값 그대로다

### Requirement: 리더는 노드의 모든 콘센트 값이 있을 때만 합을 보낸다

리더는 노드에 매핑한 콘센트가 모두 그 PDU의 `poll_secs`의 2.5배 안에 읽은 W를 가졌을 때만 그 합을 그 노드에 보내야 한다(SHALL).

#### Scenario: 이중 전원

- **GIVEN** `node1`의 콘센트 둘이 120 W와 95 W다
- **WHEN** 리더가 PDU를 읽는다
- **THEN** `node1`은 콘센트 수가 2인 215 W를 받는다

#### Scenario: 한쪽 PDU를 읽지 못한다

- **GIVEN** 두 PDU에 콘센트 하나씩을 둔 노드가 있고 `poll_secs`는 둘 다 20이다
- **WHEN** 한쪽 PDU를 50초 넘게 읽지 못했다
- **THEN** 반쪽 합을 보내지 않으므로, 노드는 마지막 PDU 값이 90초를 넘기면 다음 전력 원천을 쓴다

#### Scenario: 받을 수 없는 노드

- **WHEN** 콘센트를 매핑한 노드가 오프라인이거나 위트니스다
- **THEN** 합을 보내지 않는다
- **AND** 온라인 노드가 2초 안에 받지 못하면 그 회차의 값은 다시 보내지 않는다

### Requirement: 보내는 전력은 PDU의 누적 카운터에 맞춘다

리더는 노드의 콘센트가 모두 누적 전력량을 알리면, 보낸 전력의 합이 카운터와 어긋난 만큼을 15분에 걸쳐 갚도록 보내는 W를 순간값의 ±10 %까지 고쳐야
한다(SHALL).

#### Scenario: 순간값이 낮다

- **GIVEN** 순간값이 실제보다 5 % 낮은 PDU가 있다
- **WHEN** 오랫동안 읽는다
- **THEN** 노드에 보낸 전력량과 카운터의 차이는 더 자라지 않는다

#### Scenario: 눈금보다 작은 차이

- **WHEN** 어긋남이 카운터 한 눈금(APC는 100 Wh) 안이다
- **THEN** W를 고치지 않는다

#### Scenario: 카운터가 감기거나 초기화된다

- **WHEN** 카운터가 줄었다
- **THEN** 앞 값이 감기는 값의 90 %를 넘었으면 감긴 것으로 이어 세고, 아니면 초기화로 보아 그 회차의 차이를 버린다
- **AND** 그동안 20 kW로 쓸 수 있는 것과 카운터 두 눈금 가운데 큰 것보다 더 늘었어도 초기화로 본다(20초 회차면 111 Wh, APC는 200 Wh)

### Requirement: 노드는 콘센트가 있을 때 리더가 보낸 값만 받는다

노드는 자기에게 매핑한 콘센트가 없거나, 보낸 쪽이 지금 리더가 아니거나, 값이 받을 범위를 벗어난 PDU 전력을 받지 않아야 한다(SHALL).

#### Scenario: 콘센트가 없다

- **WHEN** 매핑한 콘센트가 없는 노드에 PDU 전력이 온다
- **THEN** 받지 않는다

#### Scenario: 매핑을 지웠다

- **GIVEN** PDU 값을 쓰던 노드에 BMC 값도 있다
- **WHEN** 콘센트 매핑을 지운다
- **THEN** 노드가 설정을 다시 읽은(10초 틱) 다음 표본에서 PDU 값을 버리고 BMC 값을 쓴다

#### Scenario: 리더가 아닌 구성원

- **WHEN** 리더가 아닌 구성원이 PDU 전력을 보낸다
- **THEN** 권한 없음으로 거절한다
- **AND** 리더가 보냈어도 음수, 800,000 W 초과, 5분보다 오래된 값, 콘센트 수가 1~8이 아닌 값은 거절한다

### Requirement: 콘센트 값이 다른 원천과 5분 어긋나면 노드 상태에 알린다

노드는 받은 PDU 전력이 자기의 다른 측정 원천과 크게 다른 상태가 300초 이어지면 `status.power.pdu_check`에 `pdu_w`·`other`·`other_w`·`since`를 적고,
맞는 상태가 300초 이어지면 지워야 한다(SHALL).

#### Scenario: BMC와 다르다

- **WHEN** PDU는 300 W인데 BMC는 150 W다
- **THEN** 어긋남이다(BMC·호스트 안 IPMI·전력계와의 차이가 40 W와 큰 값의 30 % 가운데 큰 것을 넘을 때)
- **AND** 300 W와 280 W는 맞음이다

#### Scenario: RAPL만 있다

- **WHEN** 벽 전력을 재는 원천이 없고 PDU는 80 W, RAPL은 150 W다
- **THEN** PDU 값이 RAPL보다 20 W 넘게 작으므로 어긋남이다

#### Scenario: 빈 콘센트

- **WHEN** 켜진 노드의 PDU 값이 5 W보다 작다
- **THEN** 견줄 원천이 없어도 어긋남이고 `other`는 없다

#### Scenario: 매핑을 지우거나 바꾼다

- **GIVEN** `pdu_check`가 있는 노드가 있다
- **WHEN** 콘센트 매핑을 모두 지운다
- **THEN** PDU 값을 버리는 표본에서 300초를 기다리지 않고 `pdu_check`도 지운다
- **AND** 다른 콘센트로 바꾸기만 했으면 맞는 상태가 300초 이어져야 지운다

### Requirement: 콘센트는 꺼진 노드의 것만 잠금 확인 뒤에 켜고 끈다

콘센트를 다루는 노드는 대상 노드가 온라인이거나, 그 PDU 가운데 `control`이 없는 것이 있거나, 새로 읽은 콘센트 W의 합이 대기 전력(`standby_w`)의 두
배(40 W보다 작으면 40 W, 100 W보다 크면 100 W)를 넘으면 어느 콘센트도 끄거나 켜지 않아야 한다(SHALL).

#### Scenario: 온라인 노드

- **WHEN** 온라인인 노드를 콘센트로 깨우려 한다
- **THEN** 까닭이 `node node1 is online — not switching its outlets`인 실패이고 콘센트는 그대로다

#### Scenario: 아직 전력을 쓴다

- **GIVEN** 오프라인으로 보이는 노드의 콘센트가 모두 302 W를 쓰고 `standby_w`는 없다
- **WHEN** 콘센트로 깨우려 한다
- **THEN** 까닭에 `302 W`와 문턱 `40 W`가 있는 실패이고 콘센트는 그대로다

#### Scenario: 문턱

- **WHEN** `standby_w`가 30이다
- **THEN** 문턱은 60 W이고, 80이면 100 W다

#### Scenario: 읽지 못한다

- **WHEN** 콘센트가 있는 PDU를 읽지 못하거나 콘센트 하나의 W가 없다
- **THEN** 콘센트를 건드리지 않고 실패한다

#### Scenario: 같은 노드가 그 PDU를 쓰고 있다

- **WHEN** 콘센트를 다루려는 노드에서 그 PDU의 읽기·시험이나 다른 콘센트 제어가 돌고 있다
- **THEN** 끝나기를 기다렸다가 새로 읽어 잠금 확인을 한다
- **AND** 60초 안에 차례가 오지 않으면 까닭이 `PDU rack1-a is busy`인 실패이고 콘센트는 그대로다

### Requirement: 대기·깨우기·강제 차단에서 쓰기 계정으로 콘센트를 제어한다

콘센트를 다루는 노드는 대기에서는 매핑한 콘센트를 모두 끄고, 깨우기에서는 모두 끈 뒤 5초를 기다려 모두 켜고, 강제 차단에서는 모든 전원을 끄고 확인해야 한다(SHALL). 켜고 끄기에는 PDU의 `control` 계정을
쓰고 시도마다 감사 `pdu.outlet`을 남겨야 한다(SHALL).

#### Scenario: 깨우기

- **GIVEN** 꺼진 노드 `node1`이 `rack1-a`의 콘센트 1과 2를 쓰고 잠금 확인을 지난다
- **WHEN** 관리자가 콘센트로 깨운다
- **THEN** 1 끄기, 2 끄기, 1 켜기, 2 켜기 차례로 보낸다
- **AND** 감사에 `manual: rack1-a/1 off (node node1)`부터 `manual: rack1-a/2 on (node node1)`까지 넷이 남는다

#### Scenario: PDU가 거절한다

- **WHEN** PDU가 끄기를 거절한다
- **THEN** 감사에 `off failed (…)`가 남고 깨우기 시도는 실패다
- **AND** Redfish 콘센트의 `PowerControlLocked`가 `true`면 끄거나 켜는 요청을 보내지 않고 실패로 한다

#### Scenario: 직접 켜고 끄기

- **WHEN** 관리자가 콘센트 하나를 손으로 켜거나 끄려 한다
- **THEN** API와 CLI에는 그 길이 없다

#### Scenario: 끄고 켤 수 없는 콘센트

- **GIVEN** 계량만 하고 제어 표에 콘센트 3이 없는 APC PDU가 있다
- **WHEN** 콘센트 3을 쓰는 노드를 콘센트로 깨운다
- **THEN** PDU에 쓰기를 보내지 않고 까닭에 `outlet 3 has no switch on the PDU`가 있는 실패다

#### Scenario: 강제 차단

- **WHEN** `pdu` 방법으로 노드의 전원을 차단한다
- **THEN** 매핑을 검증하고 모든 전원을 읽은 뒤 각 콘센트를 끄고 모두 꺼졌는지 확인한다. 시도는 `pdu.outlet`에 기록한다

#### Scenario: APC 제어 표에서 같은 번호가 여러 번 나온다

- **WHEN** 콘센트 번호만으로 제어할 행을 하나로 고를 수 없다
- **THEN** 노드는 임의의 행에 쓰지 않고 실패한다

### Requirement: Prometheus에는 리더만 PDU 지표를 낸다

리더는 `GET /metrics`에 등록되어 있고 한 회차라도 읽어 본 PDU마다 `orbivisor_pdu_up`과 `orbivisor_pdu_outlets`를, 누적 카운터로 전력량을 센
노드마다 `orbivisor_pdu_node_energy_kwh_total`을 내야 한다(SHALL).

#### Scenario: 읽히는 PDU

- **GIVEN** 콘센트가 24개인 `rack1-a`를 마지막 회차에 읽었다
- **WHEN** 리더의 지표를 읽는다
- **THEN** `orbivisor_pdu_up{pdu="rack1-a"} 1`과 `orbivisor_pdu_outlets{pdu="rack1-a"} 24`가 있다
- **AND** 마지막 회차를 읽지 못했으면 `orbivisor_pdu_up`은 0이다

#### Scenario: 노드의 전력량

- **WHEN** 지금 리더가 카운터로 센 `node2`의 전력량이 1.5 kWh다
- **THEN** `orbivisor_pdu_node_energy_kwh_total{node="node2"} 1.5`가 counter로 나오고, 리더가 바뀌면 0부터 다시 센다

#### Scenario: 리더가 아닌 노드

- **WHEN** 리더가 아닌 노드의 지표를 읽는다
- **THEN** 이 세 지표의 줄이 없다

### Requirement: CLI는 비밀번호를 명령줄에 받지 않고 PDU를 다룬다

CLI는 `pdu add`·`pdu set`의 비밀번호를 `--secrets-file`의 `키=값` 줄에서만 읽고 `pdu add`에 파일이 없으면 터미널에서 물으며, `pdu` 명령에 비밀번호
옵션을 두지 않아야 한다(SHALL).

#### Scenario: 비밀번호 파일

- **WHEN** `password`·`priv_password`·`control_password`·`control_priv_password`가 아닌 키가 파일에 있다
- **THEN** 요청을 보내지 않고 실패한다
- **AND** 값은 첫 `=` 뒤 전부이고 `#`으로 시작하는 줄은 건너뛴다

#### Scenario: 일부만 바꾼다

- **WHEN** `pdu set rack1-a --poll-secs 30`을 돌린다
- **THEN** 지금 설정을 읽어 준 칸만 바꾸고 비밀번호는 뺀 채 읽은 판의 `If-Match`로 보낸다

#### Scenario: Redfish의 지문

- **WHEN** `--fingerprint` 없이 Redfish PDU로 `pdu add`를 돌린다
- **THEN** 등록하지 않고 잰 지문과 그것을 넣어 다시 돌리라는 글로 실패한다
- **AND** `pdu probe 10.0.9.22`는 지문만 보인다

#### Scenario: 보고 시험하고 지운다

- **WHEN** `pdu list`, `pdu show rack1-a`, `pdu test rack1-a`, `pdu remove rack1-a`를 돌린다
- **THEN** 차례로 읽힘·콘센트 수·제어·오류의 표, 저장된 비밀번호가 있는지와 매핑한 노드, 콘센트마다의 W·kWh·켜짐, 지웠다는 줄을 보인다

#### Scenario: 등록에 빠진 옵션과 레거시 경고

- **WHEN** `--address`나 `--protocol` 없이 `pdu add rack1-a`를 돌린다
- **THEN** 요청을 보내지 않고 `pdu add needs --address and --protocol`로 실패한다
- **AND** `--allow-legacy true`로 등록되면 등록했다는 줄 뒤에 `warning: legacy SNMP`로 시작하는 줄을 더 보인다

#### Scenario: 쓰기 계정을 지우고 프로토콜을 바꾼다

- **WHEN** `pdu set rack1-a --no-control`을 돌린다
- **THEN** `control`을 뺀 스펙을 보내 쓰기 계정을 지우며, `--control-user`와는 함께 쓸 수 없다
- **AND** `--protocol redfish`로 바꾸면 `vendor`·`snmp_version`·`auth`·`allow_legacy`를, `snmp`로 바꾸면 `fingerprint`·`rack_pdu`를 빼고 보낸다

### Requirement: 웹의 PDU 대화상자는 잘못된 입력을 보내기 전에 막는다

웹의 스마트 PDU 대화상자는 URL 꼴의 주소, 15~30이 아닌 간격, 동의 없는 v2c·SHA-1, 지문 없는 Redfish, 새 PDU의 빈 비밀번호와 SNMPv3의 8자보다 짧은
비밀번호를 칸의 오류로 보이고 보내지 않아야 한다(SHALL).

#### Scenario: 새 PDU

- **WHEN** 비밀번호를 비우고 SNMPv3 PDU를 저장한다
- **THEN** 두 비밀번호 칸에 오류가 보이고 요청이 나가지 않는다

#### Scenario: 저장된 PDU를 고친다

- **GIVEN** 저장된 SNMP PDU가 있다
- **WHEN** 비밀번호를 비운 채 간격만 바꿔 저장한다
- **THEN** 비밀번호 칸을 뺀 스펙을 읽은 판의 `If-Match`와 함께 보낸다

#### Scenario: 지문을 잰다

- **WHEN** Redfish PDU의 주소를 넣고 지문 재기 단추를 누른다
- **THEN** 잰 지문을 지문 칸에 채우기만 하고 저장은 따로 눌러야 한다
- **AND** 재지 못하면 그 까닭이 지문 칸의 오류로 보인다

### Requirement: 웹의 스마트 PDU 카드는 PDU의 상태와 시험 결과를 보인다

웹의 스마트 PDU 카드는 PDU마다 읽힘·읽지 못함·아직 읽지 않음 가운데 하나와 제조사·모델·콘센트 수·오류·매핑한 노드를 보이고, 시험한 결과를 콘센트마다
보여야 한다(SHALL).

#### Scenario: 상태

- **WHEN** `status.reachable`이 `true`, `false`, 없음인 PDU가 있다
- **THEN** 차례로 "읽힘", "읽지 못함", "아직 읽지 않음"이 보인다
- **AND** v2c나 SHA-1이면 "레거시 SNMP"가, `control`이 있으면 "콘센트 제어 켜짐"이 더 보인다

#### Scenario: 시험

- **WHEN** 시험 단추를 누른다
- **THEN** 콘센트마다 id·이름·W·kWh·켜짐의 표가 보이고 모르는 값은 `—`이며, `control_ok`가 있으면 제어 계정으로 읽혔는지가 보인다
- **AND** 시험이 실패하면 PDU 이름과 까닭이 카드에 보인다

#### Scenario: 지우기

- **WHEN** 지우기 단추를 누른다
- **THEN** 확인을 받은 뒤에만 `DELETE /pdus/{key}`를 보낸다

### Requirement: CLI와 웹에서 노드에 콘센트를 짝짓고 어긋남을 본다

CLI와 웹 화면은 노드의 콘센트 목록을 준 것으로 통째로 바꾸거나 비우고, 노드 상태에 `pdu_check`가 있으면 콘센트 매핑을 확인하라고 알려야 한다(SHALL).

#### Scenario: CLI로 짝짓는다

- **WHEN** `node hardware set svc01 --pdu-outlet rack1-a/1 --pdu-outlet rack1-b/1`을 돌린다
- **THEN** 앞의 목록은 이 둘로 바뀌고 다른 감시 설정은 그대로다
- **AND** `--no-pdu-outlets`는 목록을 지우며 `--pdu-outlet`과 함께 쓸 수 없다

#### Scenario: 웹으로 짝짓는다

- **WHEN** 전력 원천 대화상자에서 PDU를 고르지 않았거나, 콘센트 id의 꼴이 틀렸거나, 같은 콘센트를 두 번 넣었거나, 콘센트 없이 원천 `pdu`를 고른다
- **THEN** 그 칸에 오류가 보이고 보내지 않는다
- **AND** 콘센트가 8개면 더하기 단추가 없다

#### Scenario: 어긋난다

- **GIVEN** `pdu_check`가 `pdu_w` 300, `other` `bmc_redfish`, `other_w` 150이다
- **WHEN** `node power svc01`을 돌리거나 전력 원천 대화상자를 연다
- **THEN** CLI는 `pdu check: outlets read 300 W but bmc_redfish 150 W disagrees — check the outlet mapping`을, 웹은 두 값을 든 경고를 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| PDU는 읽기도 바꾸기도 클러스터 관리자만 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/pdus.rs::create_pdu` `crates/orbivisor-api/src/resources.rs::check_name` | `crates/orbivisor-api/tests/pdu.rs::the_registry_hides_secrets_and_is_admin_only` | 시험 |
| PDU 비밀번호는 저장만 하고 다시 내보내지 않는다 | `crates/orbivisor-api/src/pdus.rs::view` `crates/orbivisor-api/src/pdus.rs::summary` `crates/orbivisor-types/src/history.rs::secret_paths` | `crates/orbivisor-api/tests/pdu.rs::the_registry_hides_secrets_and_is_admin_only` `crates/orbivisor-api/src/pdus.rs::summaries_carry_no_secrets` | 시험 |
| 모든 노드가 PDU를 알 때만 등록하고 읽는다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/pdus.rs::create_pdu` `crates/orbivisor-api/src/pdus.rs::test_pdu` `crates/orbivisor-api/src/pdus.rs::probe_pdu` `crates/orbivisor-api/src/node_hardware.rs::check_outlets` `crates/orbivisor-api/src/pdu/poller.rs::run` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 주소는 호스트와 포트만 받는다 | `crates/orbivisor-types/src/pdu.rs::split_address` `crates/orbivisor-types/src/pdu.rs::host_port` | `crates/orbivisor-api/tests/pdu.rs::the_registry_hides_secrets_and_is_admin_only` `crates/orbivisor-types/src/pdu.rs::addresses_have_no_scheme_or_path` | 시험 |
| 약한 SNMP는 동의가 있어야 받는다 | `crates/orbivisor-types/src/pdu.rs::validate` | `crates/orbivisor-api/tests/pdu.rs::the_registry_hides_secrets_and_is_admin_only` `crates/orbivisor-types/src/pdu.rs::secure_defaults_need_an_explicit_opt_in_for_legacy` | 시험 |
| PDU 설정은 프로토콜에 맞는 칸과 범위만 받는다 | `crates/orbivisor-types/src/pdu.rs::validate` `crates/orbivisor-types/src/pdu.rs::credential` `crates/orbivisor-types/src/pdu.rs::tidy` `crates/orbivisor-types/src/pdu.rs::normalize_fingerprint` | `crates/orbivisor-types/src/pdu.rs::secure_defaults_need_an_explicit_opt_in_for_legacy` `crates/orbivisor-types/src/pdu.rs::defaults_stay_out_of_the_bytes` | 시험 |
| Redfish PDU는 확인한 인증서 지문이 있어야 등록하고 읽는다 | `crates/orbivisor-api/src/pdus.rs::require_fingerprint` `crates/orbivisor-api/src/pdus.rs::put_pdu` `crates/orbivisor-api/src/pdus.rs::probe_pdu` `crates/orbivisor-api/src/vmware/http.rs::probe` `crates/orbivisor-api/src/vmware/http.rs::connect` `crates/orbivisor-api/src/pdu/redfish.rs::http_error` | `crates/orbivisor-api/tests/pdu.rs::redfish_needs_a_pinned_fingerprint` | 시험 (실기 미확인) |
| 빠진 비밀번호는 같은 곳일 때만 저장된 것을 쓴다 | `crates/orbivisor-api/src/pdus.rs::merge_secrets` `crates/orbivisor-types/src/pdu.rs::same_target` | `crates/orbivisor-api/tests/pdu.rs::the_registry_hides_secrets_and_is_admin_only` `crates/orbivisor-api/src/pdus.rs::keeps_secrets_only_for_the_same_target` `crates/orbivisor-types/src/pdu.rs::same_target_follows_address_user_and_protocol` | 시험 |
| PDU 바꾸기는 스펙 전체를 판을 확인하고 바꾼다 | `crates/orbivisor-api/src/pdus.rs::put_pdu` `crates/orbivisor-api/src/resources.rs::if_match` `crates/orbivisor-cluster/src/state_machine.rs::apply_command_keeping` `crates/orbivisor-api/src/pdus.rs::check_not_fencing` | `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_needs_every_mapped_outlet_and_keeps_it` | 코드 |
| 노드가 콘센트를 쓰는 PDU는 지우지 않는다 | `crates/orbivisor-api/src/pdus.rs::delete_pdu` `crates/orbivisor-api/src/pdus.rs::mapped` | `crates/orbivisor-api/tests/pdu.rs::the_leader_reads_snmp_outlets_and_feeds_the_node` | 시험 |
| 노드에는 있는 PDU의 콘센트를 여덟 개까지 짝짓는다 | `crates/orbivisor-api/src/node_hardware.rs::check_outlets` `crates/orbivisor-types/src/pdu.rs::validate_outlets` `crates/orbivisor-types/src/power.rs::PowerMeterConfig` | `crates/orbivisor-api/tests/pdu.rs::the_leader_reads_snmp_outlets_and_feeds_the_node` `crates/orbivisor-types/src/pdu.rs::outlets_are_checked` `crates/orbivisor-types/src/power.rs::config_checks` | 시험 |
| 콘센트 하나는 한 노드에만 짝짓는다 | `crates/orbivisor-api/src/node_hardware.rs::check_outlets` | — | 코드 |
| 연결 시험은 요청받은 노드가 저장된 설정으로 한 번 읽는다 | `crates/orbivisor-api/src/pdus.rs::test_pdu` | `crates/orbivisor-api/tests/pdu.rs::the_leader_reads_snmp_outlets_and_feeds_the_node` `crates/orbivisor-api/tests/pdu.rs::redfish_needs_a_pinned_fingerprint` | 시험 (실기 미확인) |
| 시험과 지문 재기는 5초에 한 번만 받는다 | `crates/orbivisor-api/src/pdu/mod.rs::allow` `crates/orbivisor-api/src/pdus.rs::test_pdu` `crates/orbivisor-api/src/pdus.rs::probe_pdu` | `crates/orbivisor-api/tests/pdu.rs::the_leader_reads_snmp_outlets_and_feeds_the_node` | 시험 |
| SNMP PDU는 제조사 프로필로 콘센트를 해석한다 | `crates/orbivisor-api/src/pdu/vendors.rs::detect` `crates/orbivisor-api/src/pdu/vendors.rs::parse` `crates/orbivisor-api/src/pdu/mod.rs::read_inner` | `crates/orbivisor-api/src/pdu/vendors.rs::detects_vendors` `crates/orbivisor-api/src/pdu/vendors.rs::parses_apc` `crates/orbivisor-api/src/pdu/vendors.rs::parses_raritan_with_decimal_digits` `crates/orbivisor-api/src/pdu/vendors.rs::parses_eaton_and_vertiv` | 시험 (실기 미확인) |
| SNMPv3는 늘 인증하고 암호화하며 확인한 답만 읽는다 | `crates/orbivisor-api/src/pdu/snmp.rs::request_v3_once` `crates/orbivisor-api/src/pdu/snmp.rs::request_v3` `crates/orbivisor-api/src/pdu/snmp.rs::request` `crates/orbivisor-api/src/pdu/snmp.rs::walk` `crates/orbivisor-api/src/pdu/snmp.rs::report_reason` | — | 코드 (실기 미확인) |
| Redfish PDU는 콘센트를 한 번에 읽고 안 되면 하나씩 읽는다 | `crates/orbivisor-api/src/pdu/redfish.rs::read` `crates/orbivisor-api/src/pdu/redfish.rs::outlet_of` `crates/orbivisor-api/src/pdu/redfish.rs::rack` `crates/orbivisor-api/src/pdu/redfish.rs::call` | — | 코드 (실기 미확인) |
| 리더만 PDU를 정한 간격으로 읽는다 | `crates/orbivisor-api/src/pdu/poller.rs::run` `crates/orbivisor-api/src/pdu/poller.rs::poll_once` `crates/orbivisor-api/src/pdu/poller.rs::jitter` `crates/orbivisord/src/config.rs::pdu_tick` | — | 코드 |
| 리더는 회차의 결과를 PDU 상태에 적는다 | `crates/orbivisor-api/src/pdu/poller.rs::poll_once` `crates/orbivisor-types/src/pdu.rs::PduStatus` | `crates/orbivisor-api/tests/pdu.rs::the_leader_reads_snmp_outlets_and_feeds_the_node` | 시험 |
| 리더는 노드의 모든 콘센트 값이 있을 때만 합을 보낸다 | `crates/orbivisor-api/src/pdu/poller.rs::node_sum` `crates/orbivisor-api/src/pdu/poller.rs::deliver` | — | 코드 |
| 보내는 전력은 PDU의 누적 카운터에 맞춘다 | `crates/orbivisor-api/src/pdu/poller.rs::remember` `crates/orbivisor-types/src/pdu.rs::counter_delta` `crates/orbivisor-types/src/pdu.rs::EnergyTrack` `crates/orbivisor-api/src/pdu/vendors.rs::energy_wrap_wh` | `crates/orbivisor-types/src/pdu.rs::correction_follows_the_counter` `crates/orbivisor-types/src/pdu.rs::counters_handle_wrap_reset_and_jumps` | 시험 |
| 노드는 콘센트가 있을 때 리더가 보낸 값만 받는다 | `crates/orbivisord/src/hardware/power.rs::pdu` `crates/orbivisord/src/hardware/power.rs::sample` `crates/orbivisor-peer/src/server.rs::pdu_power` `crates/orbivisor-types/src/pdu.rs::plausible` | `crates/orbivisord/src/hardware/power.rs::pdu_readings_come_first_and_need_mapped_outlets` | 시험 |
| 콘센트 값이 다른 원천과 5분 어긋나면 노드 상태에 알린다 | `crates/orbivisor-types/src/pdu.rs::judge_pdu` `crates/orbivisor-types/src/pdu.rs::MismatchWatch` `crates/orbivisord/src/hardware/power.rs::pdu` `crates/orbivisord/src/hardware/power.rs::sample` | `crates/orbivisor-types/src/pdu.rs::judges_a_wrong_outlet` `crates/orbivisor-types/src/pdu.rs::mismatch_needs_five_minutes_both_ways` | 시험 |
| 콘센트는 꺼진 노드의 것만 잠금 확인 뒤에 켜고 끈다 | `crates/orbivisor-api/src/pdu/mod.rs::switch_node` `crates/orbivisor-api/src/pdu/mod.rs::lock` `crates/orbivisor-api/src/pdu/mod.rs::INTERLOCK_MIN_W` `crates/orbivisor-api/src/pdu/mod.rs::INTERLOCK_MAX_W` | `crates/orbivisor-api/tests/pdu.rs::pdu_wake_checks_the_interlock_and_cycles_the_outlets` | 시험 (실기 미확인) |
| 대기·깨우기·강제 차단에서 쓰기 계정으로 콘센트를 제어한다 | `crates/orbivisor-api/src/pdu/mod.rs::switch_node` `crates/orbivisor-api/src/pdu/mod.rs::switch_inner` `crates/orbivisor-api/src/pdu/redfish.rs::switch` `crates/orbivisor-api/src/pdu/vendors.rs::switch_target` `crates/orbivisor-api/src/pdu/vendors.rs::apc_control_row` `crates/orbivisor-api/src/pdu/fence.rs::PduFencer` | `crates/orbivisor-api/tests/pdu.rs::pdu_wake_checks_the_interlock_and_cycles_the_outlets` `crates/orbivisor-api/tests/pdu.rs::pdu_fencing_switches_off_every_supply_and_confirms` | 시험 (실기 미확인) |
| Prometheus에는 리더만 PDU 지표를 낸다 | `crates/orbivisor-api/src/prometheus.rs::render` `crates/orbivisor-api/src/prometheus.rs::get_prometheus` `crates/orbivisor-api/src/pdu/mod.rs::Board` | `crates/orbivisor-api/src/prometheus.rs::renders_standby_lines` | 시험 |
| CLI는 비밀번호를 명령줄에 받지 않고 PDU를 다룬다 | `crates/orbivisorctl/src/pdu.rs::read_secrets` `crates/orbivisorctl/src/pdu.rs::prompt_missing` `crates/orbivisorctl/src/pdu.rs::apply` `crates/orbivisorctl/src/pdu.rs::PduArgs` `crates/orbivisorctl/src/pdu.rs::pdu` | `crates/orbivisorctl/src/pdu.rs::reads_secret_files` `crates/orbivisorctl/src/pdu.rs::set_keeps_the_view_without_secrets` `crates/orbivisorctl/src/pdu.rs::add_and_test_print_outlets` | 시험 |
| 웹의 PDU 대화상자는 잘못된 입력을 보내기 전에 막는다 | `web/src/settings/pdu.ts::pduErrors` `web/src/settings/pdu.ts::pduSpecOf` `web/src/settings/PduSection.tsx::PduDialog` | `web/src/settings/pdu.test.ts` | 시험 |
| 웹의 스마트 PDU 카드는 PDU의 상태와 시험 결과를 보인다 | `web/src/settings/PduSection.tsx::PduSection` `web/src/settings/PduSection.tsx::TestDialog` `web/src/settings/pdu.ts::isLegacy` | — | 코드 |
| CLI와 웹에서 노드에 콘센트를 짝짓고 어긋남을 본다 | `crates/orbivisorctl/src/hardware.rs::edit_power` `crates/orbivisorctl/src/hardware.rs::print_power` `web/src/nodes/PowerMeterDialog.tsx::meterErrors` `web/src/nodes/PowerMeterDialog.tsx::PowerMeterDialog` | — | 코드 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-17-plan123-smart-pdu-design.md`와 계획 `docs/superpowers/plans/2026-12-17-plan123-smart-pdu.md`(계획 123)가 종류
    `pdu`, 기능 `pdu-power`, SNMP·Redfish 클라이언트, 리더의 읽기, 콘센트 매핑, 깨우기 방법 `pdu`를 한꺼번에 더했다. 뒤에 고친 계획은 찾지 못했다.
  - `docs/guide/energy.md#한계`가 스마트 PDU는 가짜와 net-snmp로만 시험했다고 적었다(`docs/hcl.md`와 설계 §12도 같다). 콘센트로 깨우는 것은 대장 U-28이고,
    실제 PDU를 읽는 것(SNMP 프로필 넷·SNMPv3·Redfish)은 U-28이 덮지 않는다. SNMPv3는 실험실의 net-snmp와 주고받았다고 적었다. "(실기 미확인)"은 PDU와
    직접 주고받는 요구사항에만 붙였고, 리더 안의 셈(간격·상태·합·카운터 맞춤)에는 붙이지 않았다.
- **문서와 코드의 차이**:
  - 설계 §8 — 깨우기는 콘센트를 켜고, 모두 이미 켜져 있을 때만 끄고 10초 뒤 켠다 — 늘 끄고 5초 뒤 켠다(안내서는 코드와 같다).
  - 설계 §3.1·§7·§9 — `status.control_ready`가 있고 `GET /pdus/{key}`의 노드 줄에 `mismatch`가 있다 — 둘 다 없다. 쓰기 계정의 확인은 시험의 `control_ok`,
    어긋남은 노드의 `status.power.pdu_check`에만 있다.
  - 설계 §3.1 — Redfish면 `vendor`를 무시한다 — `auto`와 `redfish`가 아니면 400이다.
  - 설계 §5 — 확장 답의 콘센트에 `PowerWatts`가 없으면 하나씩 읽는다 — 콘센트 `Id`가 하나라도 담겨 오면 W가 없어도 하나씩 읽지 않는다.
  - 설계 §4.1 — Raritan의 켜짐은 센서 14로 읽는다 — 읽지 않아 `on`이 없다.
  - 설계 §9 — CLI는 `--snmp`·`--redfish`·`--v2c`와 표준 입력, `--pdu-outlet rack3-a:7`·`none`을 쓴다 — `--protocol`·`--snmp-version`, `--secrets-file`이나
    터미널, `rack3-a/7`·`--no-pdu-outlets`다(안내서는 코드와 같다).
  - 안내서 스마트 PDU 절의 보안 줄, 설계 §9 — 시험·지문 재기는 PDU·주소마다 5초에 한 번이고 시험과 리더의 읽기는 같은 자물쇠를 쓴다 — 둘 다 노드의 메모리에 있어
    한 노드 안에서만 지켜진다. 리더가 아닌 노드의 시험과, 요청받은 노드가 하는 깨우기의 첫 시도(대장 D-390)는 리더의 읽기와 겹칠 수 있다(`crates/orbivisor-api/src/pdu/mod.rs::PduMemory`).
  - 안내서 스마트 PDU 절의 읽기 줄 — 콘센트가 모두 새 값일 때만 합을 보낸다 — 앞 회차의 값도 `poll_secs`의 2.5배 안이면 쓴다.
  - 안내서 스마트 PDU 절의 프로토콜 줄 — `$expand`가 되면 한 번에, 아니면 하나씩 읽는다 — 확장 요청이 성공했는데 콘센트가 담겨 오지 않을 때만 하나씩 읽는다
    (`crates/orbivisor-api/src/pdu/redfish.rs::read`).
  - 안내서 같은 절의 콘센트 id 줄 — SNMP는 장치가 여럿이면 `장치.콘센트`다 — APC는 장치 번호를 붙이지 않는다(`crates/orbivisor-api/src/pdu/vendors.rs::parse`).
  - 안내서 스마트 PDU 절의 누적 kWh 줄, 설계 §6.1 — 카운터가 20 kW로 그동안 쓸 수 있는 것보다 크게 늘면 버린다 — 카운터 두 눈금이 더 크면 그만큼까지 받는다
    (`crates/orbivisor-api/src/pdu/poller.rs::remember`).
  - 설계 §8 — 대기에 들어갈 때 문턱을 넘어 끄지 않으면 `last_error`와 감사에 남긴다 — 감사에만 남긴다(`crates/orbivisor-api/src/node_power.rs::power_sequence_with`).
  - 설계 §7 — 어긋나면 로그 한 줄을 남기고 PDU 카드에도 알린다 — 둘 다 없고 전력 원천 대화상자와 `node power`에만 보인다
    (`crates/orbivisord/src/hardware/power.rs::pdu`).
  - `PUT /nodes/{key}/hardware-settings`의 API 설명 — 원천 목록에 `pdu`가 없고 `outlets`를 적지 않는다 — 둘 다 받는다
    (`crates/orbivisor-api/src/node_hardware.rs::put_hardware_settings`).
  - 깨우기 방법을 늘어놓는 문서가 `pdu`를 빠뜨린 것은 대장 D-398이다.
- **시험이 없는 시나리오**:
  - Prometheus에는 리더만…: "리더가 아닌 노드", 읽지 못한 회차의 0, 리더가 바뀌면 0부터 세는 것(시험은 줄을 그리는 것만 본다).
  - PDU는 읽기도…: "이름이 겹친다", "관리자"의 `vendor`·`poll_secs` 기본값과 `status.reachable`이 없는 것. 비밀번호는 저장만…: "설정 이력"(이력 가림의 시험은 다른 종류로 한다), "감사" 설명의 `, legacy allowed`.
  - 모든 노드가 PDU를…: "보기와 지우기", 시험·지문 재기·매핑의 409와 리더가 읽지 않는 것. 등록의 409도 앞 판에
    `pdu-power`가 없을 때만 도는 단언이다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의 시험 근거는 이 단언뿐이다(대장 `Q-1791`).
  - 주소는…: "지문 재기의 주소", 포트 없는 Redfish의 443, 253자를 넘는 글, 코드 `invalid_pdu`(시험은 400만 본다). PDU 설정은…: "다른 프로토콜의 칸", v2c와 Redfish 자격 증명의 나머지 한도,
    빈 `rack_pdu`.
  - Redfish PDU는 확인한…: "지문만 잰다", "지문을 빼고 바꾼다", 502, 자격 증명이 나가지 않는 것(시험은 읽기가 실패하는 것까지 본다).
  - 노드가 콘센트를 쓰는…: 까닭의 노드 이름, "옛 판으로 지운다". 연결 시험은…: "쓰기 계정이 있다", "상태는 바꾸지 않는다". 시험과 지문 재기는…: "지문을 잰 뒤 지문 없이 등록한다".
  - SNMP PDU는…: "모르는 제조사"의 까닭 글, 100,000을 넘는 W(시험은 음수만 본다).
  - 리더는 회차의 결과를…: 다를 때만 쓰는 것, "읽지 못했다"에서 `vendor`·`model`·`outlets`가 남는 것과 오류의 200자. 보내는 전력은…: 20 kW와 두 눈금의 한도를 정하는 것(시험은 한도를 받아 견주는 함수만 본다). 콘센트 값이
    다른…: "매핑을 지우거나 바꾼다"에서 노드가 판정을 지우는 자리. 노드는 콘센트가…: "리더가 아닌 구성원"과 받을 범위.
  - 콘센트는 꺼진 노드의…: "문턱", "읽지 못한다", "같은 노드가 그 PDU를 쓰고 있다", `control`이 없는 PDU가 섞였을 때 멈추는 것(시험은 설정의 400만 본다). 대기·깨우기·강제 차단에서…: 5초를 기다리는 것, "PDU가 거절한다", "끄고 켤 수 없는
    콘센트"에서 쓰기가 나가지 않는 것, 대기에서 끄기, 쓰기 계정을
    쓰는 것(시험의 두 계정이 같다).
  - CLI는…: 파일이 없을 때 터미널에서 묻는 것, "Redfish의 지문", "등록에 빠진 옵션과 레거시 경고", "쓰기 계정을 지우고 프로토콜을 바꾼다", `pdu set`의 `If-Match`, `pdu list`·`pdu show`·`pdu remove`의 출력.
  - 웹의 PDU 대화상자는…: "지문을 잰다", 15~30이 아닌 간격, 요청이 나가지 않는 것과 `If-Match`(시험은 폼 모델만 본다).
  - 빠진 비밀번호는…: SNMP 판이나 지문만 바꿀 때.
  - 근거가 `코드`인 요구사항에는 부분 시험만 있다: SNMPv3는…의 "비밀번호가 틀렸다"와 리더는 노드의 모든 콘센트…의 "이중 전원"(`crates/orbivisor-api/tests/pdu.rs::the_leader_reads_snmp_outlets_and_feeds_the_node`),
    Redfish PDU는 콘센트를…의 "확장을 아는 PDU"(`crates/orbivisor-api/tests/pdu.rs::redfish_needs_a_pinned_fingerprint`), CLI와 웹에서…의 "웹으로 짝짓는다" 가운데 칸 검사(`web/src/settings/pdu.test.ts`).
- **다루지 않는 것**:
  - 언제 콘센트를 끄고 켜는지(대기에 들어간 뒤, 깨우기 시도와 기록 Task `node-wake`), 끄지 못했을 때의 단계 — `node-standby`
  - 깨우기 방법 `pdu`를 두는 설정과 그 400·403·409, `standby_w` — `node-power-settings`, 노드를 고르는 DPM — `dpm`
  - 강제 차단(펜싱)의 방법과 순서, PDU 콘센트의 차단 성공 판정 — `node-fencing`
  - 전력 원천의 차례와 오래된 값, kWh 기록, `GET /nodes/{key}/power`와 `node power`의 표시 — `energy`
  - `power`의 `source`·`idle_w`·`max_w`·`rapl_overhead_w`와 웹 전력 원천 대화상자의 나머지 — `energy`, `/nodes/{key}/hardware-settings`의 공통 규칙과
    나머지 칸, `node hardware set`의 나머지 — `hardware-health`
  - 보안 점검 `pdu-legacy` — `security-baseline`(이름이 보이는 것은 대장 Q-872), 설정 화면에 카드가 보이는 조건 — `settings-ui`
  - `GET /metrics`의 켜기·권한·캐시 — `prometheus`, 설정 이력의 읽기 — `config-history`, watch로 구독할 수 있는 종류 — `watch-stream`
  - 감사 줄의 공통 꼴 — `audit-recording`, 권한 계산 — `effective-permissions`(권한 플러그인을 쓸 때 PDU 경로는 대장 Q-777)
- **남은 의문**:
  - 결함 의심(중간): 웹에서 Redfish PDU를 고치면 `rack_pdu`가 지워진다. 지금 동작 — 폼에 그 칸이 없고 `PUT`은 스펙 전체를 바꾸므로, 간격만 고쳐 저장해도
    `rack_pdu`가 빠지고 그 뒤로는 첫 멤버의 콘센트를 읽고 켜고 끈다. 비밀번호도 다시 묻지 않는다. 의심하는 까닭 — 저장된 것이 첫 멤버가 아니고 같은 콘센트 id가 첫 멤버에도
    있으면 다른 콘센트의 W를 노드 전력으로 쓰는데 화면은 아무것도 알리지 않는다. 깨우기 방법 `pdu`가 있으면 그 콘센트가 꺼질 수 있다. 잠금 확인도 같은 틀린 콘센트를 읽으므로
    문턱(40~100 W)보다 많이 쓰는 장치만 막고 적게 쓰는 장치의 전원은 막지 못한다. CLI의 `pdu set`은 그 칸을 지킨다. 앵커 — `web/src/settings/pdu.ts::pduFormOf`,
    `web/src/settings/pdu.ts::pduSpecOf`, `crates/orbivisor-api/src/pdu/redfish.rs::rack`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(중간): 깨우기에서 콘센트를 끄다 실패하면 앞서 끈 콘센트를 다시 켜지 않는다. 지금 동작 — 콘센트가 둘인 노드에서 첫 콘센트를 끈 뒤 둘째가 실패하면 첫 콘센트가
    꺼진 채 시도가 끝나고, 켜다 실패해도 남은 콘센트를 켜 보지 않는다. 뒤에 `pdu`로 다시 깨워 끝까지 가면 모두 켜진다. 의심하는 까닭 — 다음 방법(Wake-on-LAN 등)이 성공해도
    이중 전원 노드가 한쪽 전원으로 돌거나 전원이 없어 깨어나지 못하고, 설계 §8은 이렇게 남는 상태를 적지 않았다. 앵커 —
    `crates/orbivisor-api/src/pdu/mod.rs::switch_node`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음, 대장 `Q-1445`): 마지막 PDU를 지우면 지표가 남는다. 지금 동작 — 읽을 PDU가 없으면 게시판을 치우기 전에 돌아가므로 지운 PDU의 `orbivisor_pdu_up`과
    `orbivisor_pdu_outlets`가 리더가 바뀌거나 다른 PDU를 읽을 때까지 마지막 값으로 나온다. 매핑을 지운 노드의 `orbivisor_pdu_node_energy_kwh_total`은 리더가 바뀔
    때까지 남는다. 의심하는 까닭 — 다른 PDU가 남아 있으면 지운 PDU의 줄은 다음 회차에 빠진다. 앵커 — `crates/orbivisor-api/src/pdu/poller.rs::poll_once`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): `rack_pdu`와 콘센트 id의 검사가 점만 있는 글(`.`, `..`)을 받는다. 의심하는 까닭 — 주석은 경로에 그대로 넣어도 안전한 글자만이라고 하고 이 값은
    Redfish 경로 조각이 된다. 관리자만 넣을 수 있다. 앵커 — `crates/orbivisor-types/src/pdu.rs::safe_id`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): PDU 지우기와 매핑이 겹치면 없는 PDU를 가리키는 매핑이 남고, 두 노드의 매핑이 겹치면 한 콘센트를 둘이 쓸 수 있다. 지금 동작 — 두 검사 모두 읽은 뒤
    따로 쓰고 저장소가 다시 보지 않는다. 앵커 — `crates/orbivisor-api/src/pdus.rs::delete_pdu`, `crates/orbivisor-api/src/node_hardware.rs::check_outlets`. 코드로만
    확인, 재현하지 않음.
  - 결함 의심(중간): Redfish PDU가 확장 요청을 오류 상태로 거절하면 하나씩 읽지 않고 회차가 늘 실패한다. 의심하는 까닭 — 하나씩 읽는 길은 확장을 모르는 PDU를 위한
    것이고 안내서도 그렇게 적었다. 앵커 — `crates/orbivisor-api/src/pdu/redfish.rs::read`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(중간): 저장된 SNMPv3 PDU를 웹에서 v2c나 Redfish로 바꿔 저장할 수 없다. 지금 동작 — 새 비밀번호를 넣어도 `priv_password`가 빠졌다는 400
    `password_required`이고 웹은 그 칸을 보이지 않는다. 쓰기 계정(`control`)도 같다. 의심하는 까닭 — 새 프로토콜은 그 칸을 받지 않아 API에
    빈 글로 보내야만 한다. 웹에서는 지우고 다시 등록해야 한다. 앵커 —
    `crates/orbivisor-api/src/pdus.rs::merge_secrets`, `web/src/settings/pdu.ts::pduSpecOf`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): APC 장치 여럿의 콘센트 번호가 겹치면 잠금 확인이 본 콘센트와 켜고 끄는 콘센트가 다를 수 있다. 지금 동작 — 읽기는 번호가 같은 마지막 행, 제어는 첫
    행을 쓴다. 그러면 전력 합도 다른 콘센트의 값이고 켜진 장치의 전원을 잠금 확인이 막지 못할 수 있다. 의심하는 까닭 — Raritan·Eaton은 장치 번호로 가르고 안내서도 장치가 여럿이면
    `장치.콘센트`라고 적으며, 같은 코드가 APC의 입력 전력은 장치 여럿의 합으로 센다. 실제로 번호가 겹치는지는 저장소에서 확인하지 못했다. 앵커 —
    `crates/orbivisor-api/src/pdu/vendors.rs::parse`, `crates/orbivisor-api/src/pdu/mod.rs::switch_inner`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 형식 검사가 두 칸을 놓친다. 지금 동작 — SNMP PDU의 `"vendor": "redfish"`를 받아 콘센트 0개를 읽힘으로 적고, Redfish PDU의 `auth`를 그대로
    저장한다. 의심하는 까닭 — 다른 프로토콜의 나머지 칸은 거절한다. 앵커 — `crates/orbivisor-types/src/pdu.rs::validate`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 확장을 모르는 Redfish PDU에서 매핑한 콘센트 하나가 없으면 회차 전체가 실패해 그 PDU의 다른 노드도 값을 받지 못한다. 의심하는 까닭 — 다른 읽기
    길에서는 그 노드만 값이 없다. 앵커 — `crates/orbivisor-api/src/pdu/redfish.rs::read`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음): 웹에서 v2c·SHA-1을 v3·SHA-256으로 바꾸면 레거시 허용 칸이 사라진 채 `allow_legacy`가 `true`로 저장된다. 의심하는 까닭 — 보안 점검의 고침 글은 바꾼
    뒤 그 칸을 끄라고 한다. 앵커 — `web/src/settings/PduSection.tsx::PduDialog`, `web/src/settings/pdu.ts::pduSpecOf`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(낮음, 대장 `Q-1454`): 누적 카운터가 없는 콘센트의 노드도 `orbivisor_pdu_node_energy_kwh_total`이 0으로 나온다. 의심하는 까닭 — 같은 본문은 모르는 값의 줄을 뺀다.
    앵커 — `crates/orbivisor-api/src/pdu/poller.rs::poll_once`. 코드로만 확인, 재현하지 않음.
  - 의문: 꺼진 콘센트의 W를 값 없음으로 알리는 PDU면 콘센트를 끈 뒤의 깨우기가 잠금 확인에 늘 걸린다. 그런 장치가 있는지는 확인하지 못했다
    (`crates/orbivisor-api/src/pdu/mod.rs::switch_node`).
  - 의문: 깨우기 방법에 `pdu`가 있는 노드가 쓰는 PDU에서 쓰기 계정을 지워도 거절하거나 알리지 않는다. 다음 대기와 깨우기가 실패한다
    (`crates/orbivisor-api/src/pdus.rs::put_pdu`).
  - 의문: 틀린 설정을 고쳐도 물러난 간격이 그대로라 리더가 다시 읽기까지 5분까지 걸릴 수 있다(`crates/orbivisor-api/src/pdu/poller.rs::PollMemory`).
  - 의문: PDU를 읽지 못하게 되면 노드가 새 판정을 하지 않아 앞서 적은 `pdu_check`가 그대로 남는다(`crates/orbivisord/src/hardware/power.rs::pdu`).
  - 이미 대장에 있는 것: 꺼지기 전에 `standby`가 된 노드의 콘센트가 켜진 채 남는 것은 Q-467, 콘센트로
    깨운 Task에 요청자가 없는 것은 Q-184다.
