# cluster-membership

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 6, 12, 65, 79, 92, 119, 142, 171, 172, 174, 194, 195 · 안내서 `docs/guide/getting-started.md#실행-linux-kvm`

## Purpose

클러스터 만들기와 노드의 합류·탈퇴·제거를 다룬다. 운영자는 첫 노드에서 클러스터를 만들고, 한 번만 쓰는 조인 URL로 노드를 더하고, 살아 있는
노드는 그 노드에서 떠나게 하고, 죽은 노드는 다른 노드의 API로 뺀다. 만들기·합류·탈퇴는 그 노드의 제어 소켓으로, 조인 토큰·제거·보기는
클러스터 API로 한다.

## Requirements

### Requirement: 클러스터 만들기는 이 노드 하나로 시작하고 첫 자격을 한 번만 보인다

노드는 제어 소켓 `/v1/init`(`cluster init`)을 받으면 이 노드를 단독 투표 멤버로 한 클러스터를 만들고 클러스터 정보(`cluster` 리소스)·이 노드의
Node·사용자 `admin`을 기록한 뒤, 관리자 비밀번호와 CA 지문을 반환하고 기본 CLI 요청에서는 CA 복구 코드를, 잠금이 꺼진 경우에는 조인 URL을 한 번만 보여야 한다(SHALL).

#### Scenario: 첫 노드

- **GIVEN** 클러스터에 속하지 않은 일반 노드 `node1`이 돈다
- **WHEN** `orbivisorctl cluster init --name prod`를 실행한다
- **THEN** 응답에 `cluster`, `node`, `admin_password`, `ca_fingerprint`, `recovery_code`, `api_address`가 있고 조인 URL은 발급하지 않는다
- **AND** CLI는 `cluster prod created`와 `orbivisorctl login --server https://<api_address> --ca-fingerprint <지문>`을 찍는다
- **AND** 관리자 비밀번호는 해시만 저장되고 CLI가 `cluster join-token --name <node> --address <host>`를 안내한다

#### Scenario: 잠금 없는 초기화

- **WHEN** 시험용 `cluster init --name prod --unlocked-ca`로 `lock_ca=false`를 지정한다
- **THEN** 복구 코드 대신 한 시간 동안 한 번만 쓰는 `join_url`을 받는다

#### Scenario: 만들다가 실패한다

- **WHEN** 노드 인증서를 저장하기 전에 만들기가 실패한다
- **THEN** 요청은 400이고 클러스터 저장소를 지워 노드는 `uninitialized`로 남는다

#### Scenario: 이름이나 포트가 맞지 않는다

- **WHEN** `--name Prod_1`로 만들거나, 노드의 API 포트를 다른 프로그램이 쓰는 채로 만든다
- **THEN** 400이고 메시지는 앞이 `invalid name "Prod_1": …`, 뒤가 `cannot listen on …`이다
- **AND** 클러스터 저장소와 노드 인증서를 만들지 않는다

### Requirement: 제어 소켓은 주인만 쓰고 노드의 상태에 맞지 않는 요청을 거절한다

노드는 제어 소켓을 권한 0600으로 열고, 이미 멤버인 노드의 만들기·합류와 멤버가 아닌 노드의 탈퇴와 위트니스의 만들기를 409로 거절해야
한다(SHALL).

#### Scenario: 상태 보기

- **GIVEN** 클러스터에 속하지 않은 노드와, 클러스터 `prod`의 멤버로 뜨기를 마친 노드가 있다
- **WHEN** 각각에서 `GET /v1/status`를 부른다
- **THEN** 둘 다 `node`, `name`, `state`, `cluster`를 답한다
- **AND** 앞은 `state`가 `uninitialized`이고 `cluster`가 null이며, 뒤는 `member`와 `prod`다

#### Scenario: CLI가 여는 소켓

- **WHEN** `--socket` 없이 `cluster init`·`cluster join`·`cluster leave`를 실행한다
- **THEN** 환경 변수 `ORBIVISOR_SOCKET`의 소켓을, 없으면 `/run/orbivisor/orbivisord.sock`을 연다
- **AND** 기본 자리에 소켓이 없고 옛 `/run/opl/opld.sock`이 있으면 옛 소켓을 연다

#### Scenario: 멤버인 노드에서 다시 만든다

- **GIVEN** 노드가 클러스터 `prod`의 멤버다
- **WHEN** `/v1/init`이나 `/v1/join`을 부른다
- **THEN** 409이고 메시지는 `this node is already a member of cluster "prod"`다

#### Scenario: 멤버가 아닌 노드에서 떠난다

- **WHEN** 클러스터에 속하지 않은 노드에서 `cluster leave`를 실행한다
- **THEN** 409이고 메시지는 `this node is not a member of a cluster`다

#### Scenario: 위트니스에서 만든다

- **GIVEN** 설정이 `witness = true`다
- **WHEN** `cluster init`을 실행한다
- **THEN** 409이고 메시지는 `a witness cannot start a cluster; join an existing cluster instead`다

### Requirement: SDN을 켤 수 없어도 클러스터는 만든다

노드는 만들기 요청의 `sdn`이 참이고 이 노드가 OVN을 돌릴 수 있을 때만 SDN을 켠 채 만들고, 돌릴 수 없으면 SDN을 끈 클러스터를 만들어 그 까닭을
답해야 한다(SHALL).

#### Scenario: 기본 만들기와 끄기

- **WHEN** `cluster init --name prod`와 `cluster init --name prod --no-sdn`의 요청 본문을 견준다
- **THEN** 앞은 `{"cluster_name": "prod", "sdn": true, "lock_ca": true}`, 뒤는 `sdn`이 `false`다

#### Scenario: OVN을 돌릴 수 없는 노드

- **GIVEN** 노드가 macOS이거나, 지원하지 않는 배포판이거나, underlay 주소가 없거나, `[sdn] central_packages`가 비었다
- **WHEN** `sdn`이 참인 만들기를 부른다
- **THEN** 클러스터는 만들어지고 응답의 `sdn`은 `{"on": false, "reason": "<까닭>"}`이다

#### Scenario: `sdn` 칸이 없는 요청

- **WHEN** 본문이 `{"cluster_name": "c"}`다
- **THEN** SDN을 만들지 않고 응답에 `sdn`이 없다

#### Scenario: CLI가 SDN의 상태를 알린다

- **WHEN** 만들기 응답의 `sdn`이 `{"on": true}`이거나 `{"on": false, "reason": "<까닭>"}`다
- **THEN** `cluster init`의 끝 줄은 앞이면 `SDN (OVN): setting up in the background on <노드>; …`, 뒤면 `SDN (OVN): off (<까닭>); …`다
- **AND** SDN이 없고 모든 노드가 `sdn-builtin`을 알리면 `cluster status`가 `SDN: off — preview turning it on with …`를 찍는다

#### Scenario: 자동 관리 중인 클러스터에 합류한다

- **GIVEN** 클러스터의 SDN이 자동 관리 중이다
- **WHEN** 새 일반 노드에서 `cluster join`을 실행한다
- **THEN** 제어 소켓의 응답에 `sdn_auto: true`가 있고 CLI가 `SDN (OVN): this node becomes an OVN chassis automatically; …`를 찍는다

### Requirement: 조인 토큰은 관리자만 만들고 유효 시간은 1초에서 7일이다

CA 키가 잠기지 않은 경우 API는 `POST /cluster/join-tokens`(`cluster join-token`)에 루트 `cluster.admin`을 요구하고, `ttl_secs`가 1~604800을 벗어나면 400으로 거절하며,
없으면 3600초로 만들어야 한다(SHALL).

#### Scenario: 관리자가 만든다

- **GIVEN** CA 키가 잠기지 않았다

- **WHEN** 관리자가 `{}`로 부른다
- **THEN** 201이고 `url`은 `opl-join://<받은 노드의 API 주소>?token=<토큰>&ca=sha256:<CA 지문>` 꼴이며 `expires_at`은 유닉스 초다
- **AND** CLI는 URL 한 줄만 찍는다

#### Scenario: 권한이 없거나 시간이 0이다

- **WHEN** 역할 `operator`인 사용자가 부르거나 관리자가 `{"ttl_secs": 0}`으로 부른다
- **THEN** 앞은 403, 뒤는 400이다

#### Scenario: 웹에서 노드를 더한다

- **GIVEN** CA 키가 잠기지 않았고 조인 토큰을 만들 수 있는 사용자가 노드 화면에서 "노드 추가"를 눌렀다
- **WHEN** 유효 시간(1시간·1일·7일)에서 1일을 고른다
- **THEN** `{"ttl_secs": 86400}`으로 부르고 새 노드에서 실행할 `orbivisorctl cluster join '<URL>'`을 보인다
- **AND** 그 뒤 새 노드가 목록에 나타나면 그 이름을 알린다
- **AND** SDN 자동 관리가 켜져 있으면 새 노드에 chassis가 저절로 설치된다는 줄을 보인다
- **AND** 조인 토큰을 만들 수 없는 사용자에게는 "노드 추가" 단추가 없다

### Requirement: 조인 토큰은 검증을 통과한 합류 한 번에만 쓴다

API는 `POST /cluster/join`에서 토큰의 형식과 유효 기간, `join-token`에 저장한 SHA-256(일반 토큰은 비밀, 미리 서명한 토큰은 확인 값)을 먼저 검사하고 합류 검증 뒤 토큰을 지운 요청 하나만 받아들여야 한다(SHALL).

#### Scenario: 쓴 토큰을 다시 쓴다

- **GIVEN** 토큰 하나로 `node2`가 합류했다
- **WHEN** 같은 토큰으로 `node3`이 `POST /cluster/join`을 부른다
- **THEN** 401 `invalid_token`이다

#### Scenario: 거절된 합류는 토큰을 쓰지 않는다

- **GIVEN** 이름이 겹치거나, 판이 낮거나, 주소가 틀리거나, CSR이 깨진 합류가 거절됐다
- **WHEN** 고친 요청을 같은 토큰으로 다시 보낸다
- **THEN** 200이다

#### Scenario: 두 노드가 한 토큰을 동시에 쓴다

- **WHEN** 두 합류가 함께 검증을 지나 토큰을 지우려 한다
- **THEN** 토큰의 revision을 건 지우기에 진 쪽은 401 `invalid_token`이다

#### Scenario: 토큰을 지운 뒤 실패한다

- **WHEN** 검증을 지나 토큰을 지운 뒤 Node 기록이나 learner 더하기가 실패한다
- **THEN** 합류는 오류로 끝나고 그 토큰은 다시 쓸 수 없다
- **AND** 같은 노드는 새 토큰으로 다시 합류할 수 있다

#### Scenario: 틀린 토큰과 만료된 토큰

- **WHEN** 빈 토큰, 없는 id의 토큰, 비밀 값이 틀린 토큰, 만료된 토큰으로 각각 부른다
- **THEN** 모두 401 `invalid_token`이고 메시지는 `invalid or expired join token`이다

### Requirement: 클러스터보다 낮은 판의 노드는 합류하지 못한다

API는 판을 적은 다른 노드(위트니스와 오프라인 노드 포함)가 있을 때, 합류하는 노드의 판이 그 가운데 가장 낮은 것보다 낮거나 판을 보내지 않으면
409 `version_too_old`로 거절해야 한다(SHALL).

#### Scenario: 낮은 판

- **GIVEN** 일반 노드는 `1.2.0`, 위트니스는 `1.1.0`이다
- **WHEN** 판 `1.0.5`인 노드가 합류한다
- **THEN** 409 `version_too_old`이고 메시지는 `this node runs 1.0.5; the cluster runs 1.1.0 or newer; upgrade it first`다
- **AND** `1.1.0`인 노드는 합류한다

#### Scenario: 판을 보내지 않는 노드

- **WHEN** `version` 없이 합류를 부른다
- **THEN** 판을 적은 노드가 있으면 409 `version_too_old`이고, 하나도 없으면 받는다

#### Scenario: 다시 합류하는 노드의 옛 기록

- **GIVEN** 다시 합류하는 노드 자신의 옛 기록이 `0.1.0`이다
- **WHEN** 판 `1.1.0`으로 다시 합류한다
- **THEN** 자기 기록은 세지 않아 받는다

### Requirement: 라이선스 유예가 지나면 새 일반 노드를 받지 않는다

API는 라이선스 부족의 유예가 지난 클러스터에서 위트니스가 아닌 새 노드의 합류를 409 `license_exceeded`로 거절해야 한다(SHALL).

#### Scenario: 유예가 지났다

- **GIVEN** 라이선스 상태의 `join_blocked`가 참이다
- **WHEN** 새 일반 노드와 새 위트니스가 합류한다
- **THEN** 일반 노드는 409 `license_exceeded`이고 위트니스는 200이다

#### Scenario: 같은 노드가 다시 합류한다

- **GIVEN** `join_blocked`가 참이고 그 id의 Node가 이미 있다
- **WHEN** 그 노드가 다시 합류한다
- **THEN** 라이선스로 막지 않는다

### Requirement: 합류하는 노드의 이름과 주소는 정해진 꼴이어야 한다

API는 노드의 이름이 이름 규칙에 맞지 않거나, 노드 id가 nil이거나, `address`·`cluster_address`·`cluster_addresses`가 IP나 호스트 이름의
`host:port`가 아니거나, `cluster_addresses`의 첫 것이 `cluster_address`가 아니거나, 링크가 겹치면 400 `invalid_request`로 거절해야
한다(SHALL).

#### Scenario: 쓸 수 없는 이름과 id

- **WHEN** 이름이 `Node_2`이거나 UUID 꼴이거나, 노드 id가 모두 0인 UUID다
- **THEN** 400 `invalid_request`이고 토큰은 쓰이지 않는다

#### Scenario: 쓸 수 없는 호스트

- **WHEN** `address`가 `*.corp.example:8006`이거나 `0.0.0.0:8006`이거나 링크에 포트가 없다
- **THEN** 400 `invalid_request`다

#### Scenario: 겹치는 링크

- **WHEN** 링크가 `[fd00::7]:8007`과 `[fd00:0::7]:8007`, 또는 `node2.lan:8007`과 `NODE2.lan:8007`이다
- **THEN** 표기가 달라도 같은 주소로 보아 400이다

### Requirement: 다른 노드의 링크로는 합류하지 못한다

API는 합류하는 노드의 링크가 다른 멤버·관찰 노드의 링크이거나 다른 노드의 Node 기록에 적힌 링크이면 400 `invalid_request`로 거절해야
한다(SHALL).

#### Scenario: 이미 쓰는 링크

- **GIVEN** `node2`의 링크가 `[fd00::7]:8007`이다
- **WHEN** `node3`이 `cluster_address`를 `[fd00:0::7]:8007`로 합류한다
- **THEN** 400이고 메시지는 `cluster link … is already a link of node …`다

#### Scenario: 아직 멤버십에 없는 링크

- **GIVEN** 다른 노드의 `status.cluster_addresses`에 `10.9.0.1:8007`이 있지만 멤버십에는 없다
- **WHEN** 그 링크로 합류한다
- **THEN** 400이고 멤버십은 바뀌지 않는다

### Requirement: 링크가 둘 이상인 합류는 모든 노드가 알 때만 받는다

API는 링크가 둘 이상인 합류를 `multi-link`를 알리지 않은 다른 노드가 있으면 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남았다

- **GIVEN** `multi-link`를 알리지 않은 노드가 있다
- **WHEN** `cluster_addresses`에 링크 둘을 적어 합류한다
- **THEN** 409 `cluster_upgrading`이고 멤버십은 바뀌지 않는다

#### Scenario: 링크가 하나다

- **WHEN** `cluster_addresses`가 없거나 링크 하나다
- **THEN** 이 기능을 보지 않는다

#### Scenario: 합류를 받는 노드가 옛 판이다

- **GIVEN** 조인 URL의 노드가 `cluster_addresses`를 모르는 옛 판이다
- **WHEN** 링크가 둘인 새 노드에서 `cluster join`을 실행한다
- **THEN** `… runs an older version that does not know several cluster links; upgrade every node first …`로 실패한다
- **AND** 링크가 하나인 새 노드는 `cluster_addresses`를 보내지 않는다

### Requirement: 다시 합류할 수 있는 것은 같은 이름의 오프라인 예비 멤버뿐이다

API는 투표 멤버의 id로 온 합류와, 온라인이거나 이름이 다른 learner·관찰 노드의 id로 온 합류를 409 `already_member`로, 다른 노드가 쓰는 이름의
합류를 409 `name_taken`으로 거절해야 한다(SHALL).

#### Scenario: 살아 있는 노드의 id

- **GIVEN** `node2`가 온라인 learner다
- **WHEN** 새 토큰으로 `node2`의 id와 이름을 적어 합류한다
- **THEN** 409 `already_member`다

#### Scenario: 멈춘 노드가 새 주소로 돌아온다

- **GIVEN** `node2`가 오프라인 learner이거나 오프라인 관찰 노드다
- **WHEN** 새 토큰과 새 주소로 같은 이름·id로 합류한다
- **THEN** 200이고 멤버십의 링크가 새 주소로 바뀌며 관찰 노드 목록에서 빠져 learner가 된다

#### Scenario: 쓰이는 이름

- **WHEN** 새 id로 `node1`이라는 있는 이름을 적어 합류한다
- **THEN** 409 `name_taken`이다

### Requirement: 받아들인 노드는 인증서를 받고 온라인 learner로 기록된다

API는 합류를 받아들이면 일반 토큰에는 CSR에 서명한 인증서를, 미리 서명한 토큰에는 감싼 묶음을 준비하고, 보낸 이름(같은 id의 Node가 남아 있으면 그 이름)·주소·역할·판을 담은 온라인 Node를
기록하고, 노드를 learner로 더한 뒤 200으로 답해야 한다(SHALL).

#### Scenario: 새 노드

- **WHEN** `node2`가 유효한 일반 토큰으로 `POST /cluster/join`을 부른다
- **THEN** 200이고 `cluster`, `ca_pem`, `cert_pem`, `via`, `members`를 답한다
- **AND** 인증서의 주체는 노드 id이고 이름에는 API 주소와 모든 링크의 호스트, `localhost`, `127.0.0.1`, `::1`이 있다
- **AND** `via`는 투표 멤버의 노드 간 주소이고, `members`는 지금 투표 멤버와 learner 가운데 `node2` 자신을 뺀 id다(관찰 노드는 없다)
- **AND** 감사 설명은 `node join node2 (<id>)`이고 위트니스면 뒤에 ` witness`가 붙는다

#### Scenario: 서명한 URL로 합류한다

- **WHEN** `node2`가 `v=2`인 조인 URL로 합류한다
- **THEN** `cert_pem`은 빈 문자열이고 `bundle`에 인증서와 키가 들며 토큰에 지정한 id로 learner가 된다

### Requirement: 역할은 합류할 때 정해진다

노드는 합류할 때 보낸 `witness`로 정해진 역할이 설정의 `witness`와 다르면 시작하지 않아야 한다(SHALL).

#### Scenario: 설정만 바꾼다

- **GIVEN** 위트니스로 합류한 노드의 설정을 `witness = false`로 바꿨다
- **WHEN** orbivisord를 다시 시작한다
- **THEN** `this node joined as a witness but orbivisord.toml says witness = false; …`로 시작을 거절한다

#### Scenario: API로 역할을 바꾸려 한다

- **WHEN** 관리자가 위트니스의 Node를 `witness: false`로 고친다
- **THEN** 200이지만 `spec.witness`는 그대로 `true`다

### Requirement: 새 노드는 토큰을 보내기 전에 상대와 자기 포트를 확인한다

노드는 제어 소켓 `/v1/join`(`cluster join`)을 받으면 자기 포트가 비었는지와 받은 CA의 지문이 조인 URL의 `ca`와 같은지를 먼저 확인하고, 하나라도
틀리면 토큰을 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 포트가 쓰이고 있다

- **GIVEN** 노드의 API 포트를 다른 프로그램이 쓴다
- **WHEN** `cluster join '<URL>'`을 실행한다
- **THEN** `cannot listen on …`으로 실패하고 같은 URL로 뒤에 합류할 수 있다

#### Scenario: 지문이 다르다

- **WHEN** URL의 노드가 준 CA의 지문이 `ca`와 다르다
- **THEN** `the cluster CA of … does not match the join URL; check the URL`로 실패하고 토큰과 CSR을 보내지 않는다

#### Scenario: 키는 노드를 떠나지 않는다

- **WHEN** 일반 조인 URL의 지문이 맞는다
- **THEN** 노드는 그 CA만 믿는 연결로 토큰과 CSR을 보내고 개인키는 보내지 않는다

#### Scenario: URL이나 CA 응답이 틀리다

- **WHEN** 조인 URL에 `ca`가 없거나 모르는 쿼리 칸이 있다
- **THEN** 연결하지 않고 `invalid join URL …`로 실패한다
- **AND** URL이 맞아도 CA 응답이 64 KiB를 넘으면 토큰을 보내지 않고 실패한다

### Requirement: 멤버십을 받기 전에는 합류를 받은 클러스터의 멤버만 노드를 부른다

노드는 멤버십이 아직 없는 동안 합류 응답의 `members`에 있는 노드의 노드 간 호출만 받되, 응답에 `members`가 없으면 클러스터 CA가 서명한
노드 인증서의 호출을 받아야 한다(SHALL).

#### Scenario: 목록 밖의 노드

- **GIVEN** 새 노드가 합류 때 받은 멤버 목록을 적어 두었고 멤버십은 아직 없다
- **WHEN** 같은 CA의 인증서를 가진 목록 밖의 노드가 부른다
- **THEN** `PermissionDenied`로 거절하고, 목록의 노드는 받아 learner로 채워진다

#### Scenario: 옛 판의 노드가 받아 준 합류

- **GIVEN** 합류를 받은 노드가 `members`를 보내지 않는 옛 판이다
- **WHEN** 멤버십을 받기 전에 같은 CA의 노드 인증서를 가진 노드가 부른다
- **THEN** 누구든 받고, 멤버십을 받은 뒤에는 그 멤버십의 노드만 받는다

### Requirement: 합류 도중 멈춘 노드는 멤버로 다시 뜬다

노드는 합류가 받아들여져 인증서를 저장한 뒤에 실패하거나 죽으면 클러스터 저장소를 지우지 않고 다시 뜰 때 멤버로 시작해야 한다(SHALL).

#### Scenario: 합류 직후 죽는다

- **GIVEN** 노드 셋이 될 클러스터에 합류하던 `node2`가 인증서를 저장하자마자 죽었다
- **WHEN** `node2`를 다시 시작한다
- **THEN** 새 토큰 없이 멤버로 뜨고 투표 멤버가 된다

#### Scenario: 인증서를 저장한 뒤 승격이나 등록이 실패한다

- **WHEN** 인증서를 저장한 뒤 투표 멤버 승격이나 노드 등록이 실패한다
- **THEN** `cluster join`은 400이고 메시지는 `this node joined as a non-voting member and keeps asking to become a voting member: …`다
- **AND** orbivisord를 다시 켜지 않아도 노드가 멤버로 다시 뜬다

#### Scenario: 인증서를 저장하기 전에 실패한다

- **WHEN** 합류 요청이 거절되거나 저장 전에 실패한다
- **THEN** 노드는 `uninitialized`로 남고, 앞선 시도가 남긴 클러스터 저장소는 다음 만들기·합류에서 지운다

### Requirement: 합류는 한 시간 동안 경보로 알린다

리더는 합류를 받은 API가 노드의 레이블 `orbivisor.io/joined-at`에 남긴 시각부터 3600초 동안 조건 `node_joined`를 참으로 보아야 한다(SHALL).

#### Scenario: 방금 합류한 노드

- **GIVEN** 조건이 `node_joined`인 경보 규칙이 있다
- **WHEN** `n2`가 1초 전에 합류했다
- **THEN** 대상이 노드 `n2`인 경보가 울리고 설명에 `n2 joined the cluster`가 있다
- **AND** 1시간이 지나면 조건이 거짓이 되어 풀린다

#### Scenario: 레이블이 없는 노드

- **WHEN** 클러스터를 만든 첫 노드를 본다
- **THEN** 레이블이 없어 울리지 않는다

### Requirement: 배정된 VM이 있는 노드는 떠나지 못한다

노드는 `/v1/leave`(`cluster leave`)를 받았을 때 `spec.node`나 `status.node`가 이 노드인 VM이 있으면 아무것도 바꾸지 않고 400으로 거절해야
한다(SHALL).

#### Scenario: 꺼진 VM이 배정돼 있다

- **GIVEN** 꺼진 VM `web`이 이 노드에 배정돼 있다
- **WHEN** `cluster leave`를 실행한다
- **THEN** `VM "web" is still assigned to this node; delete it or move it to another node first`로 거절한다

### Requirement: 떠난 뒤에도 리더가 될 투표 멤버가 남아야 한다

노드는 떠난 뒤 남는 투표 멤버가 없거나 모두 위트니스이면 탈퇴를 거절하되, 자신이 단독 투표 멤버이고 learner가 일반 노드 하나뿐이면 그 learner가
따라잡기를 기다려 투표 자리를 넘기고 떠나야 한다(SHALL).

#### Scenario: 유일한 노드

- **GIVEN** 클러스터에 이 노드뿐이다
- **WHEN** `cluster leave`를 실행한다
- **THEN** 400이고 메시지는 `this node is the only voting member; …`다

#### Scenario: 위트니스만 남는다

- **GIVEN** 투표 멤버가 이 노드와 위트니스 하나다
- **WHEN** `cluster leave`를 실행한다
- **THEN** `the remaining voting members are all witnesses, which cannot lead; …`로 거절한다
- **AND** 위트니스 자신은 떠날 수 있다

#### Scenario: 노드 2대의 주 노드

- **GIVEN** 이 노드가 단독 투표 멤버이고 learner가 일반 노드 하나다
- **WHEN** `cluster leave`를 실행한다
- **THEN** 남은 노드가 단독 투표 멤버이자 리더가 되어 쓰기를 받는다

#### Scenario: 대기 노드가 따라잡지 못한다

- **WHEN** learner가 60초 안에 따라잡지 못한다
- **THEN** 아무것도 지우기 전에 거절한다

### Requirement: 떠난 노드는 멤버 자료를 지우고 미초기화로 돌아간다

노드는 떠나기에 성공하면 클러스터 저장소와 노드 인증서 디렉터리(`pki`)를 지우고 다시 만들기·합류를 기다려야 한다(SHALL).

#### Scenario: 떠났다가 돌아온다

- **WHEN** learner 노드가 `cluster leave` 뒤 새 토큰으로 `cluster join`을 실행한다
- **THEN** 떠난 직후 `pki` 디렉터리가 없고, 다시 합류하면 그동안의 기록을 받는다
- **AND** 노드 id 파일은 지우지 않아 다시 합류해도 노드 id가 같다

#### Scenario: 호스트의 네트워크 설정을 치운다

- **GIVEN** 노드에 Orbivisor의 방화벽 테이블, VXLAN 장치, OVN chassis 설정이 있다
- **WHEN** `cluster leave`가 성공한다
- **THEN** 방화벽 테이블과 VXLAN 장치를 지우고, chassis 설정에서 이 클러스터의 칸을 지우고 ovn-controller를 멈춘다
- **AND** 이 가운데 하나를 치우지 못하면 경고만 로그에 남기고 떠나기는 이어 간다

### Requirement: OVN 중앙인 노드는 떠나거나 빠지지 않는다

노드와 API는 OVN 중앙 목록에 있는 노드의 탈퇴와 제거를 409 `sdn_central_on_node`로 거절해야 한다(SHALL).

#### Scenario: 중앙 노드의 탈퇴와 제거

- **GIVEN** `node2`가 OVN 중앙이다
- **WHEN** `node2`에서 `cluster leave`를, 꺼진 `node2`에 `DELETE /nodes/node2`를 부른다
- **THEN** 둘 다 409 `sdn_central_on_node`이고 메시지가 `orbivisorctl sdn central remove node2`를 알린다
- **AND** SDN 자동 관리가 켜져 있으면 제거의 메시지는 오래 꺼진 중앙을 바꾼 뒤 저절로 뺀다는 것도 알린다

#### Scenario: 목록 밖의 중앙 DB

- **GIVEN** 노드가 중앙 목록에는 없지만 이 SDN의 OVN DB를 알린다
- **WHEN** 탈퇴와 (꺼진 뒤) 제거를 부른다
- **THEN** 탈퇴는 409 `sdn_central_on_node`이고, 제거는 200이며 `warnings`가 OVN 클러스터에서 내쫓기를 알린다

### Requirement: 클러스터에서 빼는 것은 오프라인인 다른 노드뿐이다

API는 `DELETE /nodes/{key}`에 루트 `cluster.admin`을 요구하고, 대상이 온라인이거나 요청을 받은 노드 자신이면 409 `node_online`으로 거절하며,
아니면 멤버십과 Node 기록에서 빼야 한다(SHALL).

#### Scenario: 살아 있는 노드

- **WHEN** 관리자가 온라인 노드 `node2`나 요청을 받은 `node1`을 지운다
- **THEN** 409 `node_online`이고 메시지가 `orbivisorctl cluster leave`를 알린다

#### Scenario: 죽은 노드

- **GIVEN** `node2`가 오프라인이고 딸린 할 일이 없다
- **WHEN** 관리자가 `DELETE /nodes/node2`를 부른다
- **THEN** 204이고 `node2`는 멤버십에 없으며 `GET /nodes/node2`는 404다
- **AND** 역할 `operator`인 사용자가 부르면 403이다

#### Scenario: 배정된 VM

- **WHEN** VM이 배정된 오프라인 노드를 뺀다
- **THEN** 막지 않으며 VM 기록의 노드 배정은 그대로 남는다

### Requirement: 뺀 노드는 남은 데이터로 돌아오지 못한다

멤버십을 가진 노드는 클러스터 CA가 서명한 인증서라도 지금 멤버십과 관찰 노드 목록에 없는 노드의 노드 간 호출을 `PermissionDenied`로 거절해야
한다(SHALL).

#### Scenario: 뺀 노드가 다시 켜진다

- **GIVEN** 꺼진 `node2`를 뺐고 `node2`의 데이터 디렉터리는 그대로다
- **WHEN** `node2`의 orbivisord를 다시 켠다
- **THEN** 다른 노드가 그 호출을 `node <id> is not a member of this cluster`로 거절한다
- **AND** 다른 노드의 `GET /cluster`와 `GET /nodes`에 `node2`가 다시 나타나지 않는다

#### Scenario: 뺀 노드를 다시 쓴다

- **GIVEN** 뺀 `node2`가 남은 인증서로 멤버로 떠 있다
- **WHEN** `node2`에서 새 조인 URL로 `cluster join`을 실행한다
- **THEN** 409 `this node is already a member of cluster "prod"`로 거절한다
- **AND** 데이터 디렉터리를 비우고 orbivisord를 다시 켜면 새 노드로 합류한다

### Requirement: 노드를 빼면 그 노드에 딸린 설정도 지운다

API는 노드를 빼면 그 노드의 인증서 서명 요청, 강제 차단·하드웨어·전원 관리 설정과 호스트 신뢰 기록, 오버커밋 덮어쓰기, SDN 자동 관리의 제외 목록 항목과 기록을 지우고, 모든 VM의 복제
대상과 복제 상태에서 그 노드를 빼야 한다(SHALL).

#### Scenario: 제거할 노드에 USB 장치가 남은 경우

- **WHEN** 다른 삭제 조건을 만족하고 멈춘 VM에도 해당 참조가 있다
- **THEN** USB 참조만으로 삭제를 거부하지 않고 VM 이름과 `orbivisorctl vm usb remove` 안내를 포함한다

#### Scenario: 강제 차단 설정과 복제 대상

- **GIVEN** 꺼진 `node3`에 강제 차단 설정이 있고 VM `web`의 복제 대상이 `node2`와 `node3`이다
- **WHEN** `DELETE /nodes/node3`을 부른다
- **THEN** 강제 차단 설정(BMC 비밀번호 포함)이 지워진다
- **AND** `web`의 `spec.replication`과 `status.replication`에는 `node2`만 남는다

#### Scenario: 네트워크 옮기기의 다리 노드

- **GIVEN** 끝나지 않은 네트워크 옮기기의 다리 노드가 이 노드다
- **WHEN** 노드를 뺀다
- **THEN** 200이고 그 옮기기는 `paused`가 되며 `warnings`가 다른 다리 노드로 이어 가라고 알린다

### Requirement: 뺀 노드는 Ceph 기록에서 지우고 손으로 치울 명령을 알린다

API는 Ceph 데몬이 있던 노드를 빼면 Orbivisor의 Ceph 기록(`mons`·`mgrs`·`osd_nodes`·`mds`·`rgw`·`rgw_down`)에서 그 노드를 지우되 Ceph 자체는 바꾸지 않고, 손으로 치울
명령을 200의 `warnings`로 답해야 한다(SHALL).

#### Scenario: 숫자로 시작하는 MDS 노드 이름

- **WHEN** MDS가 있던 노드 `3host`를 클러스터에서 뺀다
- **THEN** MDS 목록에서 빼고 `ceph auth del mds.mds-3host`를 수동 정리 명령으로 알린다

#### Scenario: mon·OSD·mgr가 모두 있던 노드

- **GIVEN** 꺼진 노드 `dead`가 Ceph 기록의 mon·mgr·OSD·MDS 노드이자 응답 없음으로 기록된 S3 게이트웨이다
- **WHEN** `DELETE /nodes/dead`를 부른다
- **THEN** 200이고 `warnings`는 차례로 `ceph mon remove dead`, `ceph osd purge ID --yes-i-really-mean-it`, `ceph auth del mgr.dead`, `ceph auth del mds.dead`, `ceph auth del client.rgw.dead`를 알린다
- **AND** Ceph 기록의 여섯 목록에 `dead`가 없고 다른 노드의 기록은 그대로다

#### Scenario: Ceph와 상관없는 노드

- **WHEN** Ceph 기록에 없는 오프라인 노드를 뺀다
- **THEN** Ceph 기록을 쓰지 않고 204다

### Requirement: CLI와 웹은 노드를 빼기 전에 확인받고 남은 일을 보인다

CLI의 `cluster remove-node`는 `--force`가 없으면 요청을 보내지 않고, 웹은 노드 이름을 입력해야 빼기 단추를 열며, 둘 다 응답의 `warnings`를 모두
보여야 한다(SHALL).

#### Scenario: CLI에서 확인 없이

- **WHEN** `orbivisorctl cluster remove-node node3`을 실행한다
- **THEN** `removing a node cannot be undone; pass --force to confirm`으로 끝난다
- **AND** `--force`를 주면 `node node3 removed from the cluster`를 찍고 경고마다 stderr에 `warning: …`을 찍는다

#### Scenario: 웹에서 살아 있는 노드

- **WHEN** 온라인 노드나 접속한 노드의 작업 메뉴를 연다
- **THEN** "클러스터에서 제거"는 까닭과 함께 꺼져 있다

### Requirement: 클러스터 보기는 이름·CA 지문·리더와 모든 멤버를 보인다

API는 `GET /cluster`에 루트 `cluster.read`를 요구하고, 투표 멤버·learner·관찰 노드를 모두 `members`에 담아 역할과 상태를 답해야 한다(SHALL).

#### Scenario: 읽기 권한이 있는 사용자

- **WHEN** 역할 `viewer`인 사용자가 `GET /cluster`를 부른다
- **THEN** 200이고 `name`, `ca_fingerprint`, `leader`, `node`(답한 노드의 id), `members`가 있다
- **AND** 멤버마다 `role`(`voter`·`learner`·`observer`), `voter`, `online`, `witness`, `cluster_addresses`, `fencing`, `version`이 있다
- **AND** 인증 없이 부르면 401이다

#### Scenario: 있을 때만 채우는 칸

- **WHEN** OVN 전용 CA가 있는 클러스터에서 Node 기록이 아직 없는 멤버가 있을 때 `GET /cluster`를 부른다
- **THEN** `ovn_ca_fingerprint`가 있고 그 멤버의 `name`과 `address`는 null이다
- **AND** OVN 전용 CA가 없는 클러스터의 응답에는 `ovn_ca_fingerprint`가 없다

### Requirement: CA 인증서는 인증 없이 받는다

API는 `GET /cluster/ca`에 인증을 요구하지 않고 클러스터 CA 인증서만 PEM으로 답해야 한다(SHALL).

#### Scenario: CA 받기

- **WHEN** 로그인하지 않고 `GET /api/v1/cluster/ca`를 부른다
- **THEN** 200, `content-type: application/x-pem-file`이고 지문이 `GET /cluster`의 `ca_fingerprint`와 같다
- **AND** `orbivisorctl cluster ca`는 그 PEM을 줄바꿈 하나로 끝나게 찍는다

#### Scenario: 클러스터 기록이 아직 없는 노드

- **WHEN** API는 열렸지만 클러스터 정보를 아직 받지 못한 노드에 `GET /cluster/ca`를 부른다
- **THEN** 503 `cluster_not_initialized`다

### Requirement: `cluster status`는 멤버 구성의 위험을 경고한다

CLI의 `cluster status`는 멤버 표 뒤에 투표 멤버가 둘일 때, 투표 멤버가 셋 이상인데 위트니스가 아닌 투표 멤버가 둘 미만일 때, 멤버의 판이 섞였을 때
경고를 찍어야 한다(SHALL).

#### Scenario: 투표 멤버가 둘이다

- **WHEN** 투표 멤버가 일반 노드 하나와 위트니스 하나다
- **THEN** `warning: a two-node cluster stops accepting changes when either node fails; add a third node`를 찍는다

#### Scenario: 일반 노드가 하나뿐이다

- **WHEN** 투표 멤버가 일반 노드 하나와 위트니스 둘이다
- **THEN** `warning: HA needs at least two non-witness nodes`를 찍는다

#### Scenario: 판이 섞였다

- **WHEN** 멤버의 판이 `0.10.0`, `0.9.0`이고 하나는 판을 모른다
- **THEN** 낮은 것부터 `(0.9.0, 0.10.0)`을 적어 경고하고 모르는 멤버는 세지 않는다

### Requirement: 클러스터의 표시 이름만 바꾼다

API는 루트 `cluster.admin` 권한과 모든 노드의 `cluster-rename` 지원을 확인한 뒤 `PUT /cluster/name`으로 최초 이름을 유지하면서 표시 이름만 바꿔야 한다(SHALL).

#### Scenario: 표시 이름을 바꾸고 되돌림

- **GIVEN** 처음 이름은 `test`다
- **WHEN** 관리자가 `name=seoul`을 보낸다
- **THEN** 204이고 `GET /cluster`는 `name=seoul`, `GET /cluster/features`의 쿠버네티스 region은 `name=test`를 유지한다
- **AND** 다시 `test`로 바꾸면 204이고 `display_name`이 사라진다

#### Scenario: 권한과 이름 검사

- **WHEN** `operator`가 `seoul`을 보내거나 관리자가 `Seoul`, `-x` 또는 64자 이름을 보낸다
- **THEN** 권한이 없으면 403, 이름이 잘못되면 400이다

#### Scenario: 판이 섞이거나 쓰기가 겹침

- **WHEN** 위트니스가 기능을 알리지 않거나 읽은 뒤 다른 쓰기가 먼저 클러스터 정보를 바꾼다
- **THEN** 앞은 409 `cluster_upgrading`, 뒤는 409 `cluster_changed`다

#### Scenario: 같은 표시 이름을 재요청한다

- **WHEN** 권한·기능·이름 검사를 통과하고 요청 이름이 지금 보이는 이름과 같다
- **THEN** 204로 끝내며 설정을 다시 쓰거나 이름 변경 감사 상세를 추가하지 않는다
- **AND** 실제로 이름이 바뀌면 변경 전후 표시 이름을 감사 상세에 남긴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 클러스터 만들기는 이 노드 하나로 시작하고 첫 자격을 한 번만 보인다 | `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisorctl/src/cli.rs::cluster_local` `crates/orbivisord/src/bootstrap.rs::write_new_cluster` `crates/orbivisord/src/main.rs::become_member` `crates/orbivisord/src/main.rs::new_cluster_tls` | `crates/orbivisord/tests/smoke.rs::single_node_cluster_serves_cli_over_https_and_survives_restarts` `crates/orbivisord/tests/ca_rotation.rs::a_new_cluster_keeps_its_ca_key_locked` | 시험 |
| 제어 소켓은 주인만 쓰고 노드의 상태에 맞지 않는 요청을 거절한다 | `crates/orbivisord/src/control.rs::serve` `crates/orbivisord/src/main.rs::run` `crates/orbivisord/src/main.rs::become_member` `crates/orbivisorctl/src/cli.rs::default_socket` | `crates/orbivisord/tests/smoke.rs::single_node_cluster_serves_cli_over_https_and_survives_restarts` `crates/orbivisord/src/main.rs::a_witness_refuses_to_start_a_cluster` `crates/orbivisorctl/src/cli.rs::control_socket_falls_back_to_the_old_path` | 시험 |
| SDN을 켤 수 없어도 클러스터는 만든다 | `crates/orbivisord/src/bootstrap.rs::create_cluster` `crates/orbivisord/src/bootstrap.rs::sdn_init_blocker` `crates/orbivisord/src/main.rs::sdn_auto` `crates/orbivisorctl/src/cli.rs::init_sdn_line` `crates/orbivisorctl/src/cli.rs::sdn_off_line` | `crates/orbivisord/src/bootstrap.rs::sdn_init_blockers` `crates/orbivisord/src/bootstrap.rs::init_without_the_sdn_field_keeps_sdn_off` `crates/orbivisorctl/src/cli.rs::cluster_init_and_status_sdn_lines` | 시험 |
| 조인 토큰은 관리자만 만들고 유효 시간은 1초에서 7일이다 | `crates/orbivisor-api/src/cluster.rs::create_join_token` `web/src/nodes/JoinDialogs.tsx` | `crates/orbivisor-api/tests/cluster.rs::join_tokens_are_for_admins` `web/src/nodes/JoinDialogs.test.tsx` | 시험 |
| 조인 토큰은 검증을 통과한 합류 한 번에만 쓴다 | `crates/orbivisor-api/src/cluster.rs::issue_join_token` `crates/orbivisor-api/src/cluster.rs::join` | `crates/orbivisor-api/tests/cluster.rs::a_node_joins_once_per_token` `crates/orbivisor-api/tests/cluster.rs::bad_or_expired_tokens_are_refused` | 시험 |
| 클러스터보다 낮은 판의 노드는 합류하지 못한다 | `crates/orbivisor-api/src/cluster.rs::check_version` | `crates/orbivisor-api/tests/cluster.rs::a_node_older_than_the_cluster_is_refused` `crates/orbivisor-api/tests/cluster.rs::a_cluster_without_versions_takes_a_node_without_one` | 시험 |
| 라이선스 유예가 지나면 새 일반 노드를 받지 않는다 | `crates/orbivisor-api/src/subscription.rs::check_join` | `crates/orbivisor-api/tests/license.rs::joins_are_blocked_after_the_grace_period` | 시험 |
| 합류하는 노드의 이름과 주소는 정해진 꼴이어야 한다 | `crates/orbivisor-api/src/cluster.rs::join` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/host.rs::valid_host` | `crates/orbivisor-api/tests/cluster.rs::hosts_must_be_ips_or_host_names` `crates/orbivisor-api/tests/cluster.rs::links_must_start_with_the_cluster_address` | 시험 |
| 다른 노드의 링크로는 합류하지 못한다 | `crates/orbivisor-api/src/cluster.rs::join` `crates/orbivisor-types/src/host.rs::same_link` | `crates/orbivisor-api/tests/cluster.rs::a_link_of_another_node_is_refused` `crates/orbivisor-api/tests/cluster.rs::a_link_another_node_wants_is_refused` | 시험 |
| 링크가 둘 이상인 합류는 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/cluster.rs::join` `crates/orbivisor-api/src/cluster.rs::lacking_feature` `crates/orbivisord/src/join.rs::refusal` | `crates/orbivisor-api/tests/cluster.rs::a_node_joins_with_several_links` `crates/orbivisord/src/join.rs::an_old_api_node_refusing_the_links_asks_to_upgrade` | 시험 |
| 다시 합류할 수 있는 것은 같은 이름의 오프라인 예비 멤버뿐이다 | `crates/orbivisor-api/src/cluster.rs::join` | `crates/orbivisor-api/tests/cluster.rs::only_the_same_offline_node_rejoins` `crates/orbivisor-api/tests/cluster.rs::a_rejoining_learner_gets_its_new_cluster_address` `crates/orbivisor-api/tests/cluster.rs::a_rejoining_observer_is_treated_like_a_learner` | 시험 |
| 받아들인 노드는 인증서를 받고 온라인 learner로 기록된다 | `crates/orbivisor-api/src/cluster.rs::join` `crates/orbivisor-api/src/cluster.rs::via_voter` | `crates/orbivisor-api/tests/cluster.rs::a_node_joins_once_per_token` `crates/orbivisor-api/tests/cluster.rs::a_node_joins_with_several_links` `crates/orbivisor-api/tests/signed_join.rs::a_node_joins_with_a_presigned_bundle_once` | 시험 |
| 역할은 합류할 때 정해진다 | `crates/orbivisord/src/bootstrap.rs::check_role` `crates/orbivisor-api/src/resources.rs::update_node` | `crates/orbivisord/src/bootstrap.rs::a_role_change_in_the_config_is_refused` `crates/orbivisor-api/tests/cluster.rs::a_witness_joins_as_a_witness` | 시험 |
| 새 노드는 토큰을 보내기 전에 상대와 자기 포트를 확인한다 | `crates/orbivisord/src/join.rs::request` `crates/orbivisord/src/main.rs::check_ports` `crates/orbivisor-api/src/cluster.rs::JoinUrl` | `crates/orbivisord/tests/smoke.rs::a_node_killed_right_after_joining_becomes_a_voter_when_restarted` `crates/orbivisor-api/src/cluster.rs::join_url_round_trips` | 시험 |
| 멤버십을 받기 전에는 합류를 받은 클러스터의 멤버만 노드를 부른다 | `crates/orbivisor-peer/src/server.rs::authorize` `crates/orbivisor-cluster/src/cluster.rs::admits_before_membership` `crates/orbivisord/src/member.rs::start_inner` | `crates/orbivisor-peer/tests/grpc.rs::a_node_without_membership_admits_only_the_voters_it_joined` | 시험 |
| 합류 도중 멈춘 노드는 멤버로 다시 뜬다 | `crates/orbivisord/src/main.rs::become_member` `crates/orbivisord/src/main.rs::run` `crates/orbivisord/src/member.rs::promote_until_voter` | `crates/orbivisord/tests/smoke.rs::a_node_killed_right_after_joining_becomes_a_voter_when_restarted` | 시험 |
| 합류는 한 시간 동안 경보로 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::joined_findings` `crates/orbivisor-api/src/cluster.rs::join` | `crates/orbivisor-api/tests/alerts.rs::node_joined_fires_once_and_clears_after_the_window` `crates/orbivisor-api/tests/cluster.rs::a_node_joins_once_per_token` | 시험 |
| 배정된 VM이 있는 노드는 떠나지 못한다 | `crates/orbivisord/src/member.rs::leave` | — | 코드 |
| 떠난 뒤에도 리더가 될 투표 멤버가 남아야 한다 | `crates/orbivisord/src/member.rs::check_leave` `crates/orbivisor-cluster/src/cluster.rs::hand_over_voter` | `crates/orbivisord/src/member.rs::leaving_keeps_a_voter_that_can_lead` `crates/orbivisord/tests/cluster.rs::three_processes_form_a_cluster_that_survives_losing_a_node` | 시험 |
| 떠난 노드는 멤버 자료를 지우고 미초기화로 돌아간다 | `crates/orbivisord/src/member.rs::close` `crates/orbivisord/src/bootstrap.rs::node_id` | `crates/orbivisord/tests/cluster.rs::three_processes_form_a_cluster_that_survives_losing_a_node` | 시험 |
| OVN 중앙인 노드는 떠나거나 빠지지 않는다 | `crates/orbivisord/src/member.rs::check_sdn_leave` `crates/orbivisor-api/src/sdn.rs::check_node_removal` | `crates/orbivisord/src/member.rs::ovn_centrals_do_not_leave` `crates/orbivisor-api/tests/sdn.rs::dead_centrals_are_kicked_out_by_a_live_one` `crates/orbivisor-api/tests/sdn_auto.rs::manual_central_removal_is_respected` | 시험 |
| 클러스터에서 빼는 것은 오프라인인 다른 노드뿐이다 | `crates/orbivisor-api/src/cluster.rs::delete_node` | `crates/orbivisor-api/tests/cluster.rs::only_offline_nodes_are_removed` | 시험 |
| 뺀 노드는 남은 데이터로 돌아오지 못한다 | `crates/orbivisor-peer/src/server.rs::authorize` `crates/orbivisord/src/main.rs::run` | `crates/orbivisor-peer/tests/grpc.rs::strangers_and_non_members_are_refused` | 시험 |
| 노드를 빼면 그 노드에 딸린 설정도 지운다 | `crates/orbivisor-api/src/cluster.rs::delete_node` `crates/orbivisor-api/src/usb.rs::left_with_node` `crates/orbivisor-api/src/ca_requests.rs::delete_with_node` `crates/orbivisor-api/src/cluster.rs::delete_node` `crates/orbivisor-api/src/cluster.rs::drop_replication_target` `crates/orbivisor-api/src/sdn.rs::forget_auto_node` | `crates/orbivisor-api/tests/node_fence.rs::removing_a_node_removes_its_fencing` `crates/orbivisor-api/tests/vms.rs::a_removed_target_node_does_not_block_vm_changes` `crates/orbivisor-api/tests/host_trust.rs::deleting_a_node_deletes_its_trust` `crates/orbivisor-api/tests/sdn_auto.rs::deleting_a_node_cleans_the_lists` `crates/orbivisor-api/tests/network_migrate.rs::a_removed_bridge_node_pauses_the_migration` | 시험 |
| 뺀 노드는 Ceph 기록에서 지우고 손으로 치울 명령을 알린다 | `crates/orbivisor-api/src/ceph.rs::forget_node` `crates/orbivisor-types/src/ceph.rs::mds_name` `crates/orbivisor-types/src/s3.rs::rgw_name` | `crates/orbivisor-api/tests/ceph.rs::removing_a_ceph_node_forgets_its_daemons` | 시험 |
| CLI와 웹은 노드를 빼기 전에 확인받고 남은 일을 보인다 | `crates/orbivisorctl/src/cli.rs::cluster` `crates/orbivisorctl/src/cli.rs::removal_warnings` `web/src/nodes/NodeActions.tsx` | `crates/orbivisord/tests/cluster.rs::three_processes_form_a_cluster_that_survives_losing_a_node` `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 클러스터 보기는 이름·CA 지문·리더와 모든 멤버를 보인다 | `crates/orbivisor-api/src/cluster.rs::get_cluster` | `crates/orbivisor-api/tests/cluster.rs::cluster_view_and_ca` `crates/orbivisor-api/tests/cluster.rs::the_ovn_ca_is_made_once_and_dropped_when_nodes_pin_each_other` | 시험 |
| CA 인증서는 인증 없이 받는다 | `crates/orbivisor-api/src/cluster.rs::get_ca` `crates/orbivisor-api/src/cluster.rs::cluster_info` | `crates/orbivisor-api/tests/cluster.rs::cluster_view_and_ca` `crates/orbivisorctl/src/cli.rs::cluster_ca_prints_the_pem` | 시험 |
| `cluster status`는 멤버 구성의 위험을 경고한다 | `crates/orbivisorctl/src/cli.rs::print_cluster_status` | `crates/orbivisorctl/src/cli.rs::cluster_status_shows_witnesses_and_warns` `crates/orbivisorctl/src/cli.rs::cluster_status_warns_about_mixed_versions` | 시험 |
| 클러스터의 표시 이름만 바꾼다 | `crates/orbivisor-api/src/cluster.rs::rename_cluster` `crates/orbivisor-api/src/cluster.rs::get_cluster` `crates/orbivisor-types/src/cluster.rs::shown_name` | `crates/orbivisor-api/tests/cluster.rs::an_admin_renames_the_cluster_and_the_region_stays` | 시험 |

## 확인 메모

- **계보** — 계획 195에서 오프라인 노드를 뺄 때 게이트웨이와 응답 없음 기록까지 제거한다. 이 경로는 수동 정리 명령을 알린다. 온라인 노드의 게이트웨이만 제거하는 작업은 `s3-gateway`에서 다룬다.
- **419a61f6 대조** — `dead`의 네 역할 정리는 API 시험으로 대조했다. 숫자로 시작하는 이름의 수동 정리 문구는 코드 근거다.

- **계보**: 설계 `docs/superpowers/specs/2026-10-20-opl-node-core-design.md`(조인 토큰, CA 복제, 만들기·합류·탈퇴·제거의 차례)와
  `docs/superpowers/specs/2026-10-27-robustness-design.md`(제거된 노드의 뜻, 조건부 삭제를 성공으로 보지 않기)를 해당 절만 검색해 읽었다. 계획
  6(클러스터 부트스트랩), 12(견고성), 65(OVN 중앙인 노드의 탈퇴·제거 거절), 79(합류 경보), 92(SDN을 켠 만들기), 119(라이선스 유예 뒤의 합류
  거절), 142(단독 투표 노드의 탈퇴, `join-peers`)는 코드 주석과 관련 줄 검색으로 짝을 맞췄고 본문을 통독하지 않았다. 계획 5(API와 데몬)는 범위
  표가 합류·탈퇴를 계획 6으로 미뤄 계보에서 뺐다. 계획 171은 기본 CA 잠금, 172는 저장 비밀의 키를 더했다. `docs/superpowers/specs/2026-12-26-plan174-cluster-name-design.md`는 표시 이름과 최초 이름을 구분한다.
- **문서와 코드의 차이**:
  - `D-1333` 초기화 도움말은 조인 URL을 안내하지만 기본 CLI 요청은 CA를 잠그므로 복구 코드를 받는다. `crates/orbivisorctl/src/cli.rs::init_body`와 `crates/orbivisord/src/member.rs::start_inner`에서 확인했다.
  - 설계 `2026-12-07-sdn-builtin-design.md` §7.3 — 자동 관리면 노드 지우기와 `cluster leave`의 409 글에 모두 안내를 더한다 — 떠나기의 글에는 없다(대장 `D-1017`).
  - 설계 `2026-10-20-opl-node-core-design.md`의 합류·탈퇴와 `docs/architecture.md` 3.6 — 유일한 투표 멤버면 탈퇴를 거부한다고 적었다 — learner가
    꼭 하나면 투표 자리를 넘기고 떠난다(`crates/orbivisord/src/member.rs::check_leave`). 안내서 `docs/guide/cluster.md`의 "떠나기"는 코드와 같다.
  - 같은 설계 — 합류한 노드는 로그를 따라잡은 뒤 투표 멤버로 승격한다고 적었다 — 모든 노드가 `voter-limit`를 알면 위트니스만 스스로 요청하고
    나머지는 리더가 고를 때까지 learner로 남는다(`crates/orbivisord/src/member.rs::leader_picks_voters`).
  - `crates/orbivisor-api/src/cluster.rs::drop_replication_target`의 주석 — 없는 노드가 복제 대상으로 남으면 그 VM의 수정이 모두 400이라고 한다 —
    저장된 대상은 다시 보지 않아 다른 수정은 된다(시험 `a_removed_target_node_does_not_block_vm_changes`).
  - 안내서 `docs/guide/cluster.md`의 기본 경보 규칙(꺼진 노드도 센다)과 `docs/guide/storage.md`의 "노드 빼기" — 웹 단추를 "클러스터에서 빼기"라고
    적었다 — 메뉴와 확인 단추의 문구는 "클러스터에서 제거"다(`web/src/i18n/ko.json`의 `nodes.remove`, `web/src/nodes/NodeActions.tsx`).
  - 안내서 `docs/guide/backup.md`의 노드 합류 토큰 — 감사 로그의 `cluster join`을 경보로 보라고 적었다 — 감사 기록에는 경로 `/cluster/join`과 설명
    `node join <이름> (<id>)`이 남아 `cluster join`이라는 글자로는 찾지 못한다(`crates/orbivisor-api/src/cluster.rs::join`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 같은 표시 이름으로 요청했을 때의 쓰기와 감사 상세 생략은 코드로 확인했다.
  - 표시 이름의 섞인 판과 동시 쓰기, 노드 제거 때 `ca-request`를 지우는 처리는 코드로 확인했다.
  - 클러스터 만들기는 이 노드 하나로 시작하고…: "만들다가 실패한다", "이름이나 포트가 맞지 않는다", 비밀번호를 해시로만 저장하는 것.
  - 제어 소켓은 주인만 쓰고…: "상태 보기"의 칸(시험 도구가 `state`를 읽을 뿐 단언하지 않는다), 멤버인 노드의 `/v1/join`, 멤버의 다시 만들기와
    비멤버의 탈퇴가 409인 것(시험은 메시지만 본다. 위트니스의 만들기는 409까지 단언한다), 환경 변수 `ORBIVISOR_SOCKET`.
  - SDN을 켤 수 없어도…: 돌릴 수 없는 노드에서 `create_cluster`를 끝까지 부르는 것(까닭 셈과 끈 만들기만 따로 단언한다), "자동 관리 중인
    클러스터에 합류한다".
  - 조인 토큰은 관리자만 만들고…: 604800을 넘는 값, CLI의 출력 꼴, 권한이 없는 사용자에게 웹 단추가 없는 것, 웹의 SDN 자동 설치 줄.
  - 조인 토큰은 검증을 통과한…: "두 노드가 한 토큰을 동시에 쓴다", "토큰을 지운 뒤 실패한다".
  - 합류하는 노드의 이름과 주소는…: "쓸 수 없는 이름과 id".
  - 라이선스 유예가 지나면…: "같은 노드가 다시 합류한다".
  - 받아들인 노드는…: 감사 설명, 남아 있던 Node의 이름을 그대로 두는 것.
  - 새 노드는 토큰을 보내기 전에…: "지문이 다르다", "키는 노드를 떠나지 않는다", CA 응답의 크기 제한.
  - 멤버십을 받기 전에는…: 합류 응답의 `members`를 데몬이 적어 두는 것(시험은 목록을 직접 쓴다), "옛 판의 노드가 받아 준 합류"(단위 시험은 목록
    파일이 없으면 없다고 읽는 것만 본다).
  - 합류 도중 멈춘 노드는…: "인증서를 저장하기 전에 실패한다", "인증서를 저장한 뒤 승격이나 등록이 실패한다".
  - 떠난 뒤에도 리더가 될…: "대기 노드가 따라잡지 못한다".
  - 떠난 노드는 멤버 자료를…: 클러스터 저장소를 지우는 것(시험은 `pki`만 본다), 같은 노드 id로 돌아오는 것, "호스트의 네트워크 설정을 치운다".
  - 클러스터에서 빼는 것은…: "배정된 VM".
  - 뺀 노드는 남은 데이터로…: "뺀 노드를 다시 쓴다", 실제로 뺀 노드를 다시 켜는 것(시험은 멤버가 된 적 없는 노드의 호출을 거절하는 것을 본다).
  - 노드를 빼면…: 전원 관리 설정. 하드웨어 설정과 오버커밋 덮어쓰기는 시험이 있지만 표에는 싣지 않았다
    (`crates/orbivisor-api/tests/node_hardware.rs`, `crates/orbivisor-api/tests/overcommit.rs`).
  - 클러스터 보기는…: 관찰 노드와 learner의 `role` 값(CLI와 웹의 시험은 서버 응답을 흉내 낸다), Node 기록이 없는 멤버의 null.
  - CA 인증서는…: "클러스터 기록이 아직 없는 노드".
  - CLI와 웹은…: CLI가 경고를 stderr에 찍는 것(값을 뽑는 함수만 시험이 있다).
- **다루지 않는 것**:
  - 잠근 CA와 서명한 조인 URL의 발급 조건은 `cluster-ca`, 초기 비밀 키의 배포는 `stored-secrets`가 다룬다.
  - 투표 멤버 수와 리더의 승격·강등, 관찰 노드 — `raft-voters`, 링크 넘어가기와 링크를 더한 뒤 인증서 다시 서명 — `multi-link`
  - 노드 2대 넘겨받기와 손으로 올리기(`cluster failover`·`cluster promote`) — `two-node-failover`
  - 웹 노드 목록과 상세의 나머지 — `nodes`, 도는 노드의 VXLAN 장치·방화벽 테이블·chassis 맞추기 — `vxlan-devices`·`security-group-enforcement`·`sdn-chassis`
  - 온라인·오프라인 판정 — `node-liveness`, API 노드 목록과 인증서 — `api-availability`, 기능 협상과 `GET /cluster/features` — `version-compat`
  - 상태 백업에서 되살린 클러스터의 복구 보류(`restore_hold`) — `cluster-restore`
  - Ceph 데몬의 빼기 — `ceph-lifecycle`·`ceph-osds`, 옮겨 간 부트스트랩 — `ceph-setup`
  - SDN 자동 관리와 `cluster init` 뒤의 OVN 세우기 — `sdn-auto`, 중앙 빼기·내쫓기 — `sdn-setup`, 네트워크 옮기기의 이어 가기 — `network-migration-steps`
  - 맡은 노드가 빠진 Task를 끝내는 공통 규칙 — `tasks`, 라이선스 부족과 유예의 셈 — `license`, 새 클러스터의 오버커밋 기본값 — `overcommit`
  - 경보 규칙과 기본 규칙 `default-node-joined` — `alert-rules`·`alert-defaults`, API 토큰 — `api-tokens`, 제어 소켓의 `/v1/unlock-user` —
    `login-policy`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 의문(대장 `Q-1045`, 함께 볼 것 `backup-locks`): 노드를 지우거나 노드가 떠날 때 그 노드의 로컬 백업 풀에 잠긴 백업이 있는지 보지 않고 알리지도 않는다. 앵커 — `crates/orbivisor-api/src/cluster.rs::delete_node`, `crates/orbivisord/src/member.rs::leave`.
  - 결함 의심: 스스로 떠난 노드의 딸린 기록이 남는다. 지금 동작 — `cluster leave`는 Node 기록과 멤버십만 지운다. Ceph 기록, VM의
    `spec.replication`, 강제 차단 설정(BMC 비밀번호), 하드웨어·전원 관리 설정, 호스트 신뢰, SDN 자동 관리의 제외 목록은 그대로다. Ceph 데몬이 있던
    노드여도 손으로 치울 명령을 알리지 않고, 끝나지 않은 네트워크 옮기기의 다리 노드여도 제거처럼 그 옮기기를 `paused`로 바꾸지 않는다. Node가 없어 뒤늦게
    `DELETE /nodes/{key}`를 불러도 404다. 나중에 저절로 치워지는 것으로는 `status.replication`(리더의 복제 스케줄러)과 오버커밋 덮어쓰기(다음에
    오버커밋 설정을 고칠 때)를 찾았다. 의심하는 까닭 — 노드 제거는 같은 기록을 모두 치우고, 주석은 BMC 비밀번호도 남기지 않는다고 한다. 앵커 —
    `crates/orbivisord/src/member.rs::leave`, `crates/orbivisor-api/src/cluster.rs::delete_node`, `crates/orbivisor-api/src/ceph.rs::forget_node`,
    `crates/orbivisor-api/src/tasks/network_migrate.rs::drop_bridge_node`.
  - 결함 의심: 떠난 노드에 노드 인증서와 개인키의 사본이 남는다. 지금 동작 — 일반 노드는 멤버로 뜰 때 노드 인증서와 개인키를
    `{data_dir}/migration-tls`에 베끼는데, 떠날 때는 `pki`와 `cluster`만 지운다. 이 디렉터리를 지우는 코드는 없고 다시 합류하면 새 것으로 덮는다.
    의심하는 까닭 — 설계와 `close`의 주석은 떠날 때 노드 인증서를 지운다고 하고, 사본을 남긴다는 근거를 코드·주석·설계·안내서에서 찾지 못했다.
    노드 간 호출은 멤버십으로 막지만, 안내서 `docs/guide/network.md`는 QEMU 마이그레이션과 NBD가 클러스터 CA만 본다고 적었다. 앵커 —
    `crates/orbivisord/src/member.rs::close`, `crates/orbivisor-driver/src/migration.rs::write_migration_tls`.
  - 결함 의심: 하나뿐인 learner가 위트니스여도 투표 자리를 넘긴다. 지금 동작 — 단독 투표 노드가 떠날 때 learner가 하나면 그 역할을 보지 않고
    투표 자리를 넘긴다. 의심하는 까닭 — 같은 함수의 주석은 위트니스만 남으면 리더가 영영 생기지 않는다며 거절한다. 위트니스는 합류 직후 투표
    멤버로 올라가므로 이 틈은 짧다. 앵커 — `crates/orbivisord/src/member.rs::check_leave`.
  - 결함 의심: 떠나기가 멤버십 변경에서 실패하면 Node 기록 없이 멤버로 남는다. 지금 동작 — Node를 먼저 지우고 멤버십을 바꾸므로 뒤가 시간 초과로
    실패하면 400을 답하고 노드는 멤버로 계속 돈다. `register_node_if_lost`는 Node가 없으면 다시 만들지 않는다. 다시 떠나면 이어지고, 다시 시작하면
    등록된다. 의심하는 까닭 — 따라잡기 실패는 "아무것도 지우기 전에 멈춘다"고 주석이 밝히는데 이 길에는 되돌리기가 없다. 앵커 —
    `crates/orbivisord/src/member.rs::leave`, `crates/orbivisord/src/bootstrap.rs::register_node_if_lost`.
  - 결함 의심: 노드 제거가 도중에 실패하면 남은 뒷정리를 다시 할 수 없다. 지금 동작 — Node를 지운 뒤의 강제 차단 설정·복제 대상 지우기가 실패하면
    오류로 끝나고, 다시 부르면 노드가 없어 404다. 의심하는 까닭 — Ceph 기록을 먼저 지우는 까닭으로 주석이 바로 이 상황을 든다. 앵커 —
    `crates/orbivisor-api/src/cluster.rs::delete_node`.
  - 결함 의심: Ceph 기록을 지운 뒤 멤버십 변경이 실패하면 경고를 잃는다. 지금 동작 — 다시 부르면 기록에 노드가 없어 `forget_node`가 빈 목록을
    돌려주고, 다른 경고가 없으면 204로 끝난다. 의심하는 까닭 — 손으로 치울 명령은 이 응답에만 나온다. 앵커 — `crates/orbivisor-api/src/ceph.rs::forget_node`,
    `crates/orbivisor-api/src/cluster.rs::delete_node`.
  - 빠진 노드가 맡던 Task는 리더가 Task만 끝내고 볼륨 쪽을 되돌리지 않는다(차이 대장 Q-32·Q-90과 같은 뿌리). 앵커 —
    `crates/orbivisor-api/src/janitor.rs::decide`.
  - 다시 합류하면 Node의 스펙을 새로 써 유지보수·역할(`roles`)·폴더·GPU·호스트 자원·SDN(`sdn`) 설정이 처음 값으로 돌아간다. 합류하다 멈춘 노드만 생각한
    것인지, 오래 쓰던 learner·관찰 노드까지 생각한 것인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/cluster.rs::join`.
  - 쓰지 않고 만료된 조인 토큰의 기록을 지우는 곳을 찾지 못했다. 앵커 — `crates/orbivisor-api/src/cluster.rs::issue_join_token`.
  - 탈퇴와 제거는 그 노드의 로컬 풀에 있는 볼륨을 보지 않는다. 볼륨 기록이 그 뒤 어떻게 되는지는 따라가지 않았다. 앵커 —
    `crates/orbivisord/src/member.rs::leave`, `crates/orbivisor-api/src/cluster.rs::delete_node`.
  - 멤버인 노드도 orbivisord가 다시 시작해 멤버로 뜨기를 마칠 때까지는 제어 소켓의 `GET /v1/status`가 `uninitialized`와 `cluster: null`을 답한다.
    제어 소켓을 먼저 열기 때문인데, 일부러 그렇게 답하는지는 정하지 못했다. 앵커 — `crates/orbivisord/src/main.rs::run`.
  - 대장 `Q-1773`(`telemetry`): 새 노드가 `[telemetry] ca_file`을 받는 쪽의 200 뒤에 읽어, 그 파일이 틀리면 토큰이 쓰이고 learner로 더해진 뒤에 합류가 실패한다.
