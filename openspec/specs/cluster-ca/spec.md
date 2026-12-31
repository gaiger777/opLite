# cluster-ca

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 171, 173, 199, 195 · 안내서 `docs/guide/cluster.md#클러스터-ca와-복구-코드`

## Purpose

루트 `cluster.admin`이 있어야 CA 잠금·요청·교체 상태를 읽고 발급과 교체를 관리할 수 있다. 관리자에게 공개되는 키는 잠긴 상태다. 관리자는 복구 코드로 잠근 클러스터 CA 개인 키를 자신의 컴퓨터에서 풀어 새 노드의 합류와 인증서 갱신에 서명한다. CA를 교체할 때는 클러스터 신원을 유지하며 모든 노드가 두 CA를 함께 믿는 단계와 인증서를 다시 발급받는 단계를 거친다.

## Requirements

### Requirement: 새 클러스터의 CA 개인 키는 복구 코드로 잠근다

노드는 `lock_ca=true`로 클러스터를 만들 때 복구 코드를 한 번 돌려주고 클러스터 정보에는 잠근 CA 키만 기록해야 한다(SHALL).

#### Scenario: 기본 CLI로 초기화

- **WHEN** 관리자가 `cluster init --name prod`를 실행한다
- **THEN** 응답에 `recovery_code`가 있고 `join_url`은 없다
- **AND** `cluster ca status`에 복구 코드로 잠겼다고 나온다

### Requirement: 잠근 키는 클러스터와 CA 인증서에 묶인다

CLI는 복구 코드와 클러스터 정보의 id, CA 인증서가 모두 맞을 때만 CA 키를 풀어야 한다(SHALL).

#### Scenario: 다른 클러스터의 기록

- **WHEN** 같은 복구 코드에 다른 클러스터의 `cluster`나 다른 `ca_pem`을 쓴다
- **THEN** `unlock`이 실패한다

#### Scenario: 다른 복구 코드

- **WHEN** 다른 복구 코드로 `cluster join-token --name node2 --address 10.0.0.2`를 실행한다
- **THEN** CLI가 서명한 토큰을 올리지 않는다

### Requirement: 잠금 상태에 따라 조인 토큰 발급 경로를 가른다

API는 `GET /cluster/ca/lock`에서 `locked`가 있으면 미리 서명한 토큰만, 없으면 일반 토큰만 발급받도록 해야 한다(SHALL).

#### Scenario: 잠긴 CA

- **GIVEN** CA를 잠갔고 교체 중이 아니다
- **WHEN** 관리자가 `POST /cluster/join-tokens`를 부른다
- **THEN** 409 `ca_locked`다

#### Scenario: 잠그지 않은 CA

- **GIVEN** 잠금 조회에서 `locked`가 생략된다
- **WHEN** 관리자가 `POST /cluster/join-tokens/signed`를 부른다
- **THEN** 409 `ca_not_locked`다

#### Scenario: 발급 권한 없음

- **WHEN** `operator`가 잠금 정보나 `GET /cluster/join-tokens/node-id`를 읽거나 서명한 토큰을 올린다
- **THEN** 세 요청 모두 403이다

### Requirement: 다시 합류할 노드 id는 이름과 멤버십으로 정한다

API는 조인 토큰의 노드 id를 조회할 때 같은 이름의 기존 노드가 오프라인이고 투표 멤버가 아닐 때만 기존 id를 돌려줘야 한다(SHALL).

#### Scenario: 멈춘 합류 이어 가기

- **GIVEN** `node2`가 오프라인 learner다
- **WHEN** 관리자가 `GET /cluster/join-tokens/node-id?name=node2`를 부른다
- **THEN** 200이고 `node`는 기존 id다

#### Scenario: 이미 온라인인 노드

- **WHEN** `node2`가 온라인일 때 같은 이름으로 id를 묻는다
- **THEN** 409 `name_taken`이다

### Requirement: 서명한 조인 URL의 비밀은 발급 서버에 보내지 않는다

CLI는 새 노드의 인증서와 키를 묶어 감싼 뒤 서버에는 그 묶음과 확인 값의 해시를 보내고 사용자에게는 버전 2 조인 URL을 줘야 한다(SHALL).

#### Scenario: 주소에 포트를 생략한 노드

- **WHEN** 관리자가 `--name node2 --address 10.0.0.2`로 서명한 URL을 만든다
- **THEN** 기본 포트는 API `8006`, 클러스터 링크 `8007`이며 URL 끝에 `&v=2`가 붙는다
- **AND** 서버의 `join.bundle`은 이 토큰으로 풀리고 `check_hash`에는 확인 값의 SHA-256이 들어간다

### Requirement: 서명한 조인 토큰의 등록 형식과 유효 시간

API는 서명한 조인 토큰의 id와 주소, 확인 값의 해시, 묶음 크기와 유효 시간을 검사한 뒤 등록해야 한다(SHALL).

#### Scenario: 기본 시간

- **WHEN** 관리자가 올바른 토큰을 `ttl_secs` 없이 등록한다
- **THEN** 201이며 `expires_at`은 지금부터 3600초 뒤다

#### Scenario: 등록 범위 초과

- **WHEN** `ttl_secs`가 0 또는 604801이거나 `join.bundle.sealed`가 65536바이트를 넘는다
- **THEN** 400이고 토큰을 만들지 않는다

#### Scenario: 필수 정보 불량

- **WHEN** 토큰 또는 노드 id가 nil이거나 링크 목록이 비었거나 `check_hash`가 64자리 16진수가 아니다
- **THEN** 400이다

### Requirement: 서명한 조인 토큰은 지정한 노드만 쓴다

API는 서명한 토큰의 이름·위트니스 여부와 API 주소·순서가 있는 클러스터 링크가 합류 요청에 맞지 않으면 토큰을 소비하지 않고 거절해야 한다(SHALL).

#### Scenario: 역할 또는 이름 불일치

- **WHEN** `node2`용 일반 노드 토큰으로 `witness=true` 또는 `name=node3`를 보낸다
- **THEN** 409 `join_token_mismatch`다

#### Scenario: 다른 포트

- **WHEN** `10.0.0.7:8006`용 토큰에 `10.0.0.7:9006`을 보낸다
- **THEN** 409 `join_address_mismatch`이며 주소를 고쳐 같은 토큰으로 합류하면 200이다

### Requirement: 서명한 토큰의 묶음은 한 번만 내준다

API는 `POST /cluster/join`에서 유효한 서명 토큰의 확인 값을 검증하고 토큰을 지운 뒤 토큰이 정한 노드 id로 합류시켜야 한다(SHALL).

#### Scenario: 합류 성공과 재사용

- **WHEN** 새 노드가 유효한 확인 값을 보내 합류한다
- **THEN** 첫 응답은 200이고 `cert_pem`은 빈 문자열이며 `bundle`에 감싼 노드 묶음이 있다
- **AND** 같은 토큰으로 다시 요청하면 401 `invalid_token`이다

#### Scenario: 만료되었거나 확인 값 대신 원래 비밀을 보냄

- **WHEN** 만료된 토큰이나 확인 값이 틀린 토큰을 쓴다
- **THEN** 401 `invalid_token`이다

### Requirement: 노드의 갱신 요청은 필요한 용도로 한정한다

노드는 스스로 서명할 수 없을 때 발급 CA가 바뀌거나 이름이 빠졌거나 만료까지 60일 미만 남은 인증서를 다시 요청해야 한다(SHALL).

#### Scenario: 추가 API 이름

- **GIVEN** 노드는 자체 API 인증서를 관리하고 기존 인증서에 이 이름이 없다
- **WHEN** `api_names`에 `api.example.org`를 추가한다
- **THEN** 노드가 추가 이름을 담은 `api` 인증서를 요청한다

#### Scenario: 만료 문턱

- **WHEN** 이름과 발급 CA가 같은 노드 인증서의 남은 기간이 59일이다
- **THEN** `node` 용도로 갱신을 요청한다

### Requirement: 클러스터 CA가 발급하는 S3 인증서는 게이트웨이별로 요청한다

노드는 CA 서명이 필요할 때 자신이 관리 Ceph의 `status.rgw`에 있고 별도 인증서를 지정하지 않은 S3가 켜져 있으면 `s3` 용도의 서버 인증서를 따로 요청해야 한다(SHALL).

#### Scenario: 게이트웨이 이름과 주소를 등록한다

- **GIVEN** CA가 잠겨 있고 게이트웨이의 호스트는 `s3.example.com`, 주소는 `10.0.0.50/24`다
- **WHEN** 이 노드에 S3 인증서가 없어 서명을 요청한다
- **THEN** `GET /cluster/ca/requests`의 `s3_names`와 이 노드의 요청에는 호스트, `*.s3.example.com`, 접두 길이를 뺀 `10.0.0.50`이 들어간다
- **AND** 관리자가 서명한 인증서가 발급 CA와 대기 키에 맞으면 노드가 저장한다. S3 게이트웨이 파일 반영은 `s3-gateway`에서 다룬다

#### Scenario: 설정에서 주소나 게이트웨이를 뺀다

- **WHEN** 주소 하나를 빼서 기존 인증서에만 그 주소가 남았다
- **THEN** 발급 CA 변경이나 만료 임박 때처럼 새 인증서를 요청하고 받기 전에는 기존 것을 둔다
- **AND** 노드를 게이트웨이 목록에서 빼거나 올린 인증서나 ACME 인증서를 지정하면 그 노드의 다음 동기화에서 S3 요청을 거둔다

#### Scenario: CLI가 S3 이름을 대조한다

- **WHEN** 관리자가 `cluster ca sign`으로 S3 요청을 확인한다
- **THEN** 요청한 이름이 전부 `s3_names`에 있어야 한다. 있어도 루프백, 공용 API 이름, 요청자 자신을 포함한 노드의 등록 주소는 허용하지 않는다. 이전 판의 응답에 이 목록이 없으면 빈 목록으로 본다
- **AND** S3 요청에는 맨 앞 레이블 하나를 대신하는 와일드카드를 허용한다. 유효한 S3 이름은 새 이름 확인 목록에 넣지 않으며 서명한 인증서는 노드 간 인증에 쓰지 못한다

#### Scenario: CA 교체 중 다시 발급한다

- **WHEN** 재발급 단계에서 새 CA로 서명한 S3 인증서를 받는다
- **THEN** `s3-next.pem`에 두고 기존 것을 유지한다. 노드 인증서 교체를 확정할 때 대기 중인 S3 인증서도 채택하고, 되돌리면 대기 인증서와 대기 키를 지우고 기존 것을 유지한다

### Requirement: 노드는 자기 용도별로 한 건씩만 요청한다

서버는 `SyncCerts`에서 호출 노드 자신의 서명이 유효한 요청만 용도별 한 건씩 받아야 한다(SHALL).

#### Scenario: 다른 노드 또는 중복 용도

- **WHEN** `node1`이 `node2`의 요청을 보내거나 `node` 용도를 두 번 보낸다
- **THEN** 호출이 실패하며 `ca-request`를 새로 기록하지 않는다

### Requirement: 달라진 요청에 옛 답을 내주지 않는다

서버는 같은 노드·용도의 키나 이름이 바뀌면 기존 요청을 바꾸고 더는 요청하지 않는 용도는 지워야 한다(SHALL).

#### Scenario: 이름 변경과 요청 철회

- **WHEN** `10.0.0.9`로 서명받은 노드가 `10.0.0.10`을 요청한다
- **THEN** 옛 인증서를 돌려주지 않고 `GET /cluster/ca/requests`의 새 요청은 `signed=false`다
- **AND** 이 노드가 빈 목록으로 동기화하면 남은 요청은 0건이다

### Requirement: 노드와 API의 관리자 서명은 루프백과 공용 API 이름을 제외하고 다른 노드의 주소를 거절한다

CLI는 `cluster ca sign`에서 요청의 서명과 이름을 검사한 뒤 허용할 수 있는 미서명 요청만 관리자가 승인하거나 `--yes`를 준 경우에 서명해야 한다(SHALL).

#### Scenario: 다른 노드만 쓰는 주소

- **WHEN** `node1`이 루프백도 공용 API 이름도 아닌 `node2`의 링크 호스트를 자기 인증서 이름으로 요청한다
- **THEN** CLI가 해당 요청에 인증서를 올리지 않는다

#### Scenario: 확인 취소

- **WHEN** 관리자가 표시된 요청을 보고 서명을 거절한다
- **THEN** 인증서를 0건 올린다

#### Scenario: 주소 검사에서 제외하는 이름

- **WHEN** 루프백을 요청하거나 API 인증서에 `api_names`에 등록된 이름을 요청한다
- **THEN** 다른 노드가 그 주소를 써도 이 검사에서 거절하지 않는다

#### Scenario: 일부만 서명할 수 있는 요청

- **WHEN** 거절할 요청과 적격 요청이 함께 있고 관리자가 `--yes`로 잠금 해제에 성공한다
- **THEN** 적격 요청에 인증서를 올린 뒤 거절한 수를 알리고 오류로 끝난다

#### Scenario: CA 교체 중의 일반 서명

- **WHEN** 응답에 `old_ca_pem`이 있는 상태에서 `cluster ca sign`을 실행한다
- **THEN** 일반 서명을 중단하고 `cluster ca rotate`를 안내한다

### Requirement: 서명한 인증서는 요청과 일치해야 한다

API는 `POST /cluster/ca/requests/{id}/certificate`에서 발급 CA와 용도, 공개 키와 이름 목록이 현재 요청에 맞는 인증서만 받아야 한다(SHALL).

#### Scenario: 일치하는 인증서

- **WHEN** 관리자가 요청과 일치하는 `cert_pem`을 올린다
- **THEN** 204이며 같은 요청으로 다시 `SyncCerts`를 호출한 노드가 그 인증서를 받는다

#### Scenario: 다른 CA 또는 다른 이름

- **WHEN** 관리자가 다른 CA로 발급했거나 이름이 다른 인증서를 올린다
- **THEN** 409 `ca_request_changed`다

#### Scenario: 관리 권한 없음

- **WHEN** `operator`가 요청을 열람하거나 답을 올린다
- **THEN** 각각 403이다

### Requirement: 서명 대기는 노드별 경보 조건이다

리더는 규칙이 적용되는 노드에 서명되지 않은 요청이 하나라도 있으면 `ca_request_waiting` 조건을 참으로 평가해야 한다(SHALL).

#### Scenario: 마지막 요청에 서명

- **WHEN** 노드의 마지막 미서명 요청에 `cert_pem`을 채운다
- **THEN** 인증서를 가져가기 전에도 서명 대기 조건은 거짓이 된다

### Requirement: 교체를 시작할 수 없는 이유를 알린다

API는 `GET /cluster/ca/rotation`에 교체 전 차단 사유를 `waiting`으로 돌려주고 하나라도 남으면 `POST /cluster/ca/rotation`을 거절해야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 예약만으로는 교체를 막지 않는다. 진행 중인 업그레이드나 미완료 노드 OS 패치 설치 작업은 교체 차단 사유다

#### Scenario: 꺼진 노드나 진행 중인 이동

- **GIVEN** 모든 노드가 `ca-lock`을 지원한다
- **WHEN** 노드 하나가 오프라인이거나 끝나지 않은 VM 이동이 있는 상태에서 시작을 요청한다
- **THEN** 409 `ca_rotation_blocked`다

#### Scenario: OVN이 클러스터 CA에 의존함

- **WHEN** 한 노드의 OVN이 클러스터 CA를 믿는 동안 교체를 요청한다
- **THEN** 409 `ca_rotation_blocked`다

#### Scenario: 섞인 판

- **WHEN** 위트니스가 `ca-lock`을 알리지 않은 상태에서 시작을 요청한다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 교체할 CA는 독립된 이름과 키를 갖는다

API는 기존 CA와 이름과 공개 키가 모두 다른 자체 서명 P-256 CA 인증서 한 장만 새 CA로 허용해야 한다(SHALL).

#### Scenario: 현재 CA 재사용

- **WHEN** 관리자가 `new_ca_pem`에 현재 인증서를 보낸다
- **THEN** 400이고 교체가 시작되지 않는다

### Requirement: 노드는 새 CA의 서명 또는 현장 확인을 요구한다

노드는 기존 CA가 새 CA에 한 서명을 확인하거나 서명이 없으면 해당 노드가 직접 확인한 지문과 대조한 뒤에만 새 CA를 믿어야 한다(SHALL).

#### Scenario: 옛 키가 평문인 클러스터

- **WHEN** 관리자가 `signature`와 `confirm_on_nodes` 없이 교체를 시작한다
- **THEN** 서버가 옛 CA로 서명하고 200 `rotation.step=trust`를 돌려준다

#### Scenario: 다른 CA의 서명

- **WHEN** `confirm_on_nodes=false`일 때 관리자가 다른 CA의 서명을 `signature`로 보낸다
- **THEN** 400이다

#### Scenario: 노드에서 지문 확인

- **WHEN** `confirm_on_nodes=true`로 시작하면서 `signature`도 보낸다
- **THEN** 제출한 서명을 무시해 교체 상태에 서명이 없고 노드는 `orbivisord trust-ca`로 같은 새 지문을 확인하기 전에는 신뢰를 추가하지 않는다

### Requirement: 교체 시작은 클러스터 신원을 고정한다

API는 교체를 시작할 때 현재 신원과 태그를 보존하고 별도 공유 키가 없으면 새로 마련해야 한다(SHALL).

#### Scenario: 처음 교체하는 클러스터

- **WHEN** 기존 CA에서 신원과 태그를 구하던 클러스터의 교체가 `trust`에 들어간다
- **THEN** `identity`와 `tag`가 교체 전 값으로 고정되고 `shared_key`가 생긴다

### Requirement: 교체 중에는 조인 토큰을 새로 발급하지 않는다

API는 교체 시작 후 남은 조인 토큰과 인증서 요청을 비우고 교체 중에는 일반 토큰과 미리 서명한 토큰 모두 발급을 거절해야 한다(SHALL).

#### Scenario: 교체 시작 직후

- **WHEN** 남은 토큰이 1개인 상태에서 교체 시작에 성공한 뒤 일반 조인 토큰을 요청한다
- **THEN** 기존 토큰은 0개이고 새 요청은 409 `ca_rotation_running`이다

#### Scenario: 서명한 토큰 등록

- **WHEN** `reissue` 중 올바른 서명 토큰을 등록한다
- **THEN** 409 `ca_rotation_running`이다

### Requirement: 교체할 인증서는 별도로 배포한다

API는 교체 중에만 `GET /cluster/ca/next`에서 새 CA를 인증 없이 PEM으로 돌려주고 교체 완료까지 `GET /cluster/ca`에는 기존 CA를 유지해야 한다(SHALL).

#### Scenario: 두 CA를 함께 배포하는 기간

- **WHEN** `reissue` 중 다음 CA를 요청한다
- **THEN** 200 `application/x-pem-file`로 새 CA 하나를 받는다

#### Scenario: 교체 기록이 없음

- **WHEN** 교체 시작 전에 다음 CA를 요청한다
- **THEN** 404다

### Requirement: CLI는 신뢰 단계에서 각 일반 노드의 실제 응답을 확인한다

CLI는 `cluster ca rotate`를 실행할 때 현재 CA가 로그인 때 고정한 CA에 들어 있는지 확인하고 `trust`에서 넘어가기 전에 위트니스를 제외한 각 노드에 `GET /cluster/ca/trust`를 직접 보내야 한다(SHALL).

#### Scenario: 다른 노드 또는 누락된 지문

- **WHEN** 직접 물은 `node`가 기대한 id와 다르거나 `trusted`가 옛 지문과 새 지문 순의 두 항목과 다르다
- **THEN** CLI가 `trust` 단계에서 진행을 멈춘다

### Requirement: 진행과 되돌리기는 같은 교체의 같은 단계에만 적용한다

API는 진행과 되돌리기 요청의 `step`과 `new_ca`가 현재 단계와 새 CA 지문에 모두 맞을 때만 상태를 바꿔야 한다(SHALL).

#### Scenario: 지난 단계 재요청

- **WHEN** `reissue`로 넘어간 뒤 `step=trust`를 다시 보내거나 다른 `new_ca`를 보낸다
- **THEN** 409 `ca_rotation_changed`다

#### Scenario: 이미 끝난 교체

- **WHEN** 현재 교체가 없을 때 진행을 요청한다
- **THEN** 409 `ca_rotation_missing`이다

### Requirement: 모든 노드의 진행 보고를 기다린다

API는 `POST /cluster/ca/rotation/advance`에서 모든 노드가 온라인이고 `ca.done`과 `ca.next`가 해당 단계와 지문에 맞을 때만 진행해야 한다(SHALL).

#### Scenario: 한 노드의 보고가 없거나 옛 지문

- **WHEN** `trust`에서 한 노드의 완료 보고가 없거나 다른 교체의 지문으로 보고했다
- **THEN** 409 `ca_rotation_waiting`이다

#### Scenario: 신뢰 완료

- **WHEN** 모든 노드가 새 지문으로 `done=trust`를 보고한 뒤 진행한다
- **THEN** 200이고 `rotation.step=reissue`이며 그때의 노드 키 지문을 남긴다

### Requirement: 교체 뒤 남을 CA로 OVN 인증서를 보증한다

API는 교체 완료와 되돌리기 완료 시 노드가 올린 모든 OVN 인증서 보증이 마지막에 남을 CA로 검증될 때까지 기다려야 한다(SHALL).

#### Scenario: 새 CA로 마무리

- **WHEN** `reissue` 완료 보고 뒤에도 옛 CA로만 검증되는 `ovn_pins`가 있다
- **THEN** 409 `ca_rotation_waiting`이며 새 CA로 다시 보증하면 진행할 수 있다

#### Scenario: 옛 CA로 되돌림

- **WHEN** `abort`에서 새 CA로만 검증되는 보증이 남아 있다
- **THEN** 409이며 옛 CA로 검증되는 보증으로 바꾼 뒤에는 200이다

### Requirement: 마지막 진행에서만 새 CA로 확정한다

API는 `reissue`에서 진행에 성공하면 기존 CA와 노드 키 지문을 이력으로 남기고 새 인증서와 잠근 키를 채택해야 한다(SHALL).

#### Scenario: 준비 후 명시적으로 끝내기

- **WHEN** 관리자가 준비를 마친 뒤 `cluster ca rotate --finish`를 실행한다
- **THEN** `ca_rotation`이 사라지고 `ca_key_pem`은 비며 새 복구 코드로 `ca_key_locked`를 풀 수 있다
- **AND** `ca_history`에 옛 인증서와 노드 키 지문, 종료 시각을 남긴다

### Requirement: 되돌리기도 모든 노드가 복귀한 뒤에 끝낸다

API는 `POST /cluster/ca/rotation/abort`로 `abort` 단계에 들어가고 노드 복귀 후 다음 진행에서 기존 CA와 키를 유지한 채 교체를 끝내야 한다(SHALL).

#### Scenario: 신뢰 단계에서 취소

- **WHEN** 관리자가 `trust` 단계에서 되돌리기를 요청한다
- **THEN** 200 `rotation.step=abort`이며 `done=trust`만 보고한 노드가 남으면 진행 요청은 409 `ca_rotation_waiting`이다
- **AND** 전부 `done=abort`로 돌아오면 진행 요청이 200이고 기존 CA가 남는다

### Requirement: 현장 확인 방식의 재발급은 노드별 키를 대조한다

CLI는 현장 확인 방식에서 `--node-key`가 해당 노드의 요청 키와 일치하거나 관리자가 현장에서 확인한 키라고 승인한 경우에만 재발급해야 한다(SHALL).

#### Scenario: 자동 진행에 필요한 키

- **WHEN** `--yes`를 주고 노드 키를 하나도 주지 않는다
- **THEN** CLI가 진행을 중단한다

#### Scenario: 지정한 키와 다른 요청

- **WHEN** 다른 키는 지정했지만 이 요청의 노드와 키가 목록에 없다
- **THEN** `--yes`이면 해당 요청을 서명하지 않고 대화형이면 확인을 받는다

#### Scenario: 키는 일치하지만 확인할 이름이 남았다

- **WHEN** `new_names`에 새 이름이 남는다
- **THEN** `--yes`이면 오류로 중단하고 대화형이면 그 이름의 승인을 별도로 받는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 새 클러스터의 CA 개인 키는 복구 코드로 잠근다 | `crates/orbivisorctl/src/cli.rs::cluster_local` `crates/orbivisord/src/bootstrap.rs::write_new_cluster` | `crates/orbivisord/tests/ca_rotation.rs::a_new_cluster_keeps_its_ca_key_locked` `crates/orbivisorctl/src/cli.rs::cluster_init_and_status_sdn_lines` `crates/orbivisor-pki/src/lock.rs::the_locked_key_has_no_plain_key_bytes` | 시험 |
| 잠근 키는 클러스터와 CA 인증서에 묶인다 | `crates/orbivisor-pki/src/lock.rs::unlock` `crates/orbivisor-pki/src/lock.rs::aad` `crates/orbivisorctl/src/ca.rs::signed_join_url` | `crates/orbivisor-pki/src/lock.rs::a_swapped_certificate_or_cluster_does_not_unlock` `crates/orbivisorctl/src/ca.rs::a_wrong_code_sends_nothing` | 시험 |
| 잠금 상태에 따라 조인 토큰 발급 경로를 가른다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/cluster.rs::get_ca_lock` `crates/orbivisor-api/src/cluster.rs::issue_join_token` `crates/orbivisor-api/src/cluster.rs::create_signed_token` | `crates/orbivisor-api/tests/signed_join.rs::locked_and_unlocked_clusters_take_their_own_tokens` | 시험 |
| 다시 합류할 노드 id는 이름과 멤버십으로 정한다 | `crates/orbivisor-api/src/cluster.rs::join_node_id` `crates/orbivisor-api/src/cluster.rs::check_rejoin` | `crates/orbivisor-api/tests/signed_join.rs::a_node_joins_with_a_presigned_bundle_once` | 시험 |
| 서명한 조인 URL의 비밀은 발급 서버에 보내지 않는다 | `crates/orbivisorctl/src/ca.rs::signed_join_url` `crates/orbivisor-api/src/cluster.rs::create_signed_token` | `crates/orbivisorctl/src/ca.rs::the_url_opens_the_bundle_the_server_keeps` `crates/orbivisorctl/src/ca.rs::addresses_take_a_default_port` `crates/orbivisor-api/tests/signed_join.rs::a_signed_url_has_a_field_old_nodes_refuse` | 시험 |
| 서명한 조인 토큰의 등록 형식과 유효 시간 | `crates/orbivisor-api/src/cluster.rs::create_signed_token` `crates/orbivisor-api/src/cluster.rs::join_ttl` | — | 코드 |
| 서명한 조인 토큰은 지정한 노드만 쓴다 | `crates/orbivisor-api/src/cluster.rs::check_signed` `crates/orbivisor-api/src/cluster.rs::join` | `crates/orbivisor-api/tests/signed_join.rs::a_token_is_only_for_the_node_it_was_made_for` | 시험 |
| 서명한 토큰의 묶음은 한 번만 내준다 | `crates/orbivisor-api/src/cluster.rs::join` `crates/orbivisor-api/src/cluster.rs::invalid_token` | `crates/orbivisor-api/tests/signed_join.rs::a_node_joins_with_a_presigned_bundle_once` `crates/orbivisor-api/tests/signed_join.rs::expired_signed_tokens_are_refused` `crates/orbivisor-api/tests/signed_join.rs::a_token_is_only_for_the_node_it_was_made_for` | 시험 |
| 노드의 갱신 요청은 필요한 용도로 한정한다 | `crates/orbivisor-api/src/cert_keeper.rs::asks` `crates/orbivisor-api/src/cert_keeper.rs::wants` `crates/orbivisor-api/src/cert_keeper.rs::reason` `crates/orbivisor-pki/src/lib.rs::needs_renewal` | — | 코드 |
| 클러스터 CA가 발급하는 S3 인증서는 게이트웨이별로 요청한다 | `crates/orbivisor-api/src/cert_keeper.rs::wants` `crates/orbivisor-api/src/cert_keeper.rs::install` `crates/orbivisor-api/src/s3_agent.rs::ca_names` `crates/orbivisor-api/src/ca_requests.rs::list_requests` `crates/orbivisor-api/src/ca_requests.rs::sync` `crates/orbivisorctl/src/ca.rs::Requests` `crates/orbivisor-pki/src/request.rs::check_names` `crates/orbivisor-pki/src/request.rs::new_names` `crates/orbivisor-pki/src/rotation.rs::settle` `crates/orbivisor-pki/src/rotation.rs::restore_old` | `crates/orbivisor-api/tests/ca_requests.rs::a_gateway_node_asks_for_the_s3_certificate` `crates/orbivisor-pki/src/request.rs::an_s3_request_may_only_name_the_s3_host_and_addresses` `crates/orbivisor-pki/src/rotation.rs::the_s3_certificate_changes_only_when_the_rotation_ends` | 시험 |
| 노드는 자기 용도별로 한 건씩만 요청한다 | `crates/orbivisor-api/src/ca_requests.rs::sync` `crates/orbivisor-pki/src/request.rs::check` | `crates/orbivisor-api/tests/ca_requests.rs::a_node_cannot_ask_for_another_node` | 시험 |
| 달라진 요청에 옛 답을 내주지 않는다 | `crates/orbivisor-api/src/ca_requests.rs::sync` `crates/orbivisor-api/src/ca_requests.rs::put` `crates/orbivisor-pki/src/request.rs::same_wish` | `crates/orbivisor-api/tests/ca_requests.rs::a_node_gets_the_certificate_an_admin_signed` | 시험 |
| 노드와 API의 관리자 서명은 루프백과 공용 API 이름을 제외하고 다른 노드의 주소를 거절한다 | `crates/orbivisorctl/src/ca.rs::sign` `crates/orbivisorctl/src/ca.rs::refusal` `crates/orbivisor-pki/src/request.rs::check_names` `crates/orbivisor-pki/src/request.rs::is_api_name` | `crates/orbivisorctl/src/ca.rs::another_nodes_address_is_never_signed` `crates/orbivisorctl/src/ca.rs::a_certificate_is_signed_only_after_it_is_shown_and_approved` | 시험 |
| 서명한 인증서는 요청과 일치해야 한다 | `crates/orbivisor-api/src/ca_requests.rs::list_requests` `crates/orbivisor-api/src/ca_requests.rs::answer_request` `crates/orbivisor-pki/src/request.rs::answers` | `crates/orbivisor-api/tests/ca_requests.rs::a_node_gets_the_certificate_an_admin_signed` `crates/orbivisor-pki/src/request.rs::a_request_is_signed_and_the_certificate_answers_it` | 시험 |
| 서명 대기는 노드별 경보 조건이다 | `crates/orbivisor-api/src/alerts/engine.rs::ca_request_findings` | `crates/orbivisor-api/tests/alerts.rs::a_waiting_certificate_request_raises_an_alert` | 시험 |
| 교체를 시작할 수 없는 이유를 알린다 | `crates/orbivisor-api/src/ca_rotation.rs::blockers` `crates/orbivisor-api/src/ca_rotation.rs::view` `crates/orbivisor-api/src/ca_rotation.rs::start_rotation` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/task.rs::is_node_upgrade` `crates/orbivisor-types/src/upgrade.rs::is_active` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_waits_for_the_ovn_certificates` | 시험 |
| 교체할 CA는 독립된 이름과 키를 갖는다 | `crates/orbivisor-pki/src/rotation.rs::check_next_ca` `crates/orbivisor-api/src/ca_rotation.rs::start_rotation` | `crates/orbivisor-pki/src/rotation.rs::the_next_ca_has_its_own_name_and_key` `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` | 시험 |
| 노드는 새 CA의 서명 또는 현장 확인을 요구한다 | `crates/orbivisor-api/src/ca_rotation.rs::start_rotation` `crates/orbivisor-api/src/cert_keeper.rs::rotation_step` `crates/orbivisor-pki/src/rotation.rs::may_trust` | `crates/orbivisor-pki/src/rotation.rs::only_a_signed_or_confirmed_ca_is_trusted` `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_can_be_undone_before_it_ends` | 시험 |
| 교체 시작은 클러스터 신원을 고정한다 | `crates/orbivisor-api/src/ca_rotation.rs::start_rotation` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` | 시험 |
| 교체 중에는 조인 토큰을 새로 발급하지 않는다 | `crates/orbivisor-api/src/ca_rotation.rs::start_rotation` `crates/orbivisor-api/src/ca_rotation.rs::clear` `crates/orbivisor-api/src/cluster.rs::issue_join_token` `crates/orbivisor-api/src/cluster.rs::create_signed_token` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` | 시험 |
| 교체할 인증서는 별도로 배포한다 | `crates/orbivisor-api/src/ca_rotation.rs::get_next_ca` `crates/orbivisor-api/src/cluster.rs::get_ca` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` | 시험 |
| CLI는 신뢰 단계에서 각 일반 노드의 실제 응답을 확인한다 | `crates/orbivisorctl/src/ca_rotate.rs::run` `crates/orbivisorctl/src/ca_rotate.rs::ask_every_node` `crates/orbivisor-api/src/ca_rotation.rs::get_ca_trust` | — | 코드 |
| 진행과 되돌리기는 같은 교체의 같은 단계에만 적용한다 | `crates/orbivisor-api/src/ca_rotation.rs::running` `crates/orbivisor-api/src/ca_rotation.rs::advance_rotation` `crates/orbivisor-api/src/ca_rotation.rs::abort_rotation` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` | 시험 |
| 모든 노드의 진행 보고를 기다린다 | `crates/orbivisor-api/src/ca_rotation.rs::done` `crates/orbivisor-api/src/ca_rotation.rs::waiting` `crates/orbivisor-api/src/ca_rotation.rs::advance_rotation` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` | 시험 |
| 교체 뒤 남을 CA로 OVN 인증서를 보증한다 | `crates/orbivisor-api/src/ca_rotation.rs::waiting` `crates/orbivisor-pki/src/ovn_pin.rs::check_pin` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_waits_for_the_ovn_certificates` | 시험 |
| 마지막 진행에서만 새 CA로 확정한다 | `crates/orbivisor-api/src/ca_rotation.rs::advance_rotation` `crates/orbivisorctl/src/ca_rotate.rs::finish` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_goes_on_only_when_every_node_is_done` `crates/orbivisord/tests/ca_rotation.rs::a_cluster_replaces_its_ca_while_it_runs` | 시험 |
| 되돌리기도 모든 노드가 복귀한 뒤에 끝낸다 | `crates/orbivisor-api/src/ca_rotation.rs::abort_rotation` `crates/orbivisor-api/src/ca_rotation.rs::advance_rotation` `crates/orbivisor-api/src/cert_keeper.rs::rotation_step` | `crates/orbivisor-api/tests/ca_rotation.rs::a_rotation_can_be_undone_before_it_ends` | 시험 |
| 현장 확인 방식의 재발급은 노드별 키를 대조한다 | `crates/orbivisorctl/src/ca_rotate.rs::run` `crates/orbivisorctl/src/ca.rs::approve` `crates/orbivisorctl/src/ca.rs::ask` `crates/orbivisor-pki/src/request.rs::new_names` | `crates/orbivisorctl/src/ca.rs::only_keys_seen_on_the_node_are_signed` | 시험 |

## 확인 메모

- **계보** — 계획 195에서 게이트웨이용 요청과 CA 교체 파일을 추가했다. 이전 판의 목록 생략과 외부 인증서 지정 시 철회는 코드로 확인했다. 실제 서비스의 인증서 전환 시간은 확인하지 않았다.
- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **계보**: `docs/superpowers/specs/2026-12-26-plan171-ca-key-design.md`와 `docs/superpowers/plans/2026-12-26-plan171-ca-key.md`의 키 잠금·합류·갱신·교체를 대조했다. 계획 173에서 노드가 보증하는 OVN 인증서가 완료 조건에 더해졌다.
- **문서와 코드의 차이**: `D-1334` 설계 171 §5는 만료 60일 전으로 적는다. `crates/orbivisor-pki/src/lib.rs::needs_renewal`의 비교는 남은 초가 60일보다 작을 때다. 안내서의 새 클러스터 기본 잠금은 현재 CLI 기준이다. `--unlocked-ca`와 `lock_ca`를 생략하는 제어 소켓 요청은 예외다.
- **시험이 없는 시나리오**: 일반 서명의 부분 성공과 교체 중 중단, 현장 확인 시 제출 서명 무시와 자동 진행 중단 조건은 코드로 확인했다. 섞인 판의 `cluster_upgrading`, 교체 중 서명 토큰 거절, `/cluster/ca/next`의 성공 응답 형식, 교체가 없을 때의 `ca_rotation_missing`은 코드로 확인했다. 서명한 토큰 재사용·만료 시험은 401을 단언하며 `invalid_token`은 코드로 확인했다.
- **다루지 않는 것**: 멤버 등록·삭제와 일반 토큰은 `cluster-membership`, OVN 보증은 `sdn-lockdown`, 감사 이력 검증은 `audit-chain`, 라이선스 id는 `license`, 비밀의 저장 키는 `stored-secrets`, 상태 복구는 `cluster-restore`가 다룬다.
- **남은 의문**: 결함 의심(`Q-1874`). 안내서는 교체 중 합류할 수 없다고 한다. `crates/orbivisor-api/src/ca_rotation.rs::start_rotation`은 교체 상태를 쓴 뒤 토큰을 따로 지우며 `crates/orbivisor-api/src/cluster.rs::join`은 교체 상태를 재확인하지 않는다. 격리된 통합 시험에서 교체 상태 저장은 리비전 13, 기존 토큰 삭제는 14였다. 두 쓰기가 분리된 것은 확인했으며 동시에 요청한 노드가 실제로 합류하는지는 미확인이다.
