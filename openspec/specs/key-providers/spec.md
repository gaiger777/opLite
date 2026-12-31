# key-providers

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 103, 181, 201 · 안내서 `docs/guide/encryption.md#키-공급자-내장과-kmip`, `docs/guide/encryption.md#복구-키`, `docs/guide/encryption.md#키-바꾸기회전`

## Purpose

키 공급자는 암호화 볼륨·VM의 디스크 키(DEK)를 감싸는 키 암호화 키(KEK)를 가진다. 내장(builtin) 공급자는 KEK를 노드의 키 파일에 두고 종이
복구 키를 주며, KMIP 공급자는 KEK를 외부 KMS에 두고 노드 메모리로만 받는다. 클러스터 관리자가 API·CLI·웹에서 공급자를 만들고 기본을 정하고
KEK를 바꾸며, 노드는 필요한 KEK를 스스로 받아 두고 받지 못하면 상태와 경보로 알린다.

## Requirements

### Requirement: 기본 공급자는 하나다

API는 첫 공급자를 늘 기본으로 만들고, 만들기나 바꾸기로 다른 공급자를 기본으로 정하면 앞의 기본을 기본이 아니게 하며, 기본인 공급자를 기본이
아니게 하라는 요청은 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 첫 공급자와 둘째 공급자

- **GIVEN** 공급자가 없다
- **WHEN** `default` 없이 `POST /key-providers`로 내장 공급자 `a`와 `b`를 차례로 만든다
- **THEN** 둘 다 201이고 `a`의 답은 `provider.spec.default`가 `true`다
- **AND** `b`의 답에는 `default` 칸이 없다(거짓이면 쓰지 않는다)

#### Scenario: 기본을 옮긴다

- **GIVEN** `a`가 기본이다
- **WHEN** `{"default": true}`로 `PUT /key-providers/{key}`(`b`)를 부른다
- **THEN** 200이고 목록에서 `spec.default`가 `true`인 공급자는 `b`뿐이다

#### Scenario: 기본을 내려놓는다

- **GIVEN** `b`가 기본이다
- **WHEN** `{"default": false}`로 `PUT /key-providers/{key}`(`b`)를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 이미 그 값이다

- **WHEN** 기본이 아닌 `a`에 `{"default": false}`를 보낸다
- **THEN** 200이고 아무것도 바꾸지 않는다

### Requirement: 만들기는 틀린 입력을 키를 만들기 전에 거절한다

API는 `POST /key-providers`의 이름 꼴이 틀리거나, 모르는 칸이 있거나, KMIP 설정의 칸이 비었거나 PEM·`host:port` 꼴이 아니면 KEK를
만들지 않고 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 이름 꼴

- **WHEN** 이름을 `Bad_Name`으로 보낸다
- **THEN** 400이다
- **AND** 이름은 소문자·숫자·`-`로 1~63자이고 `-`로 시작하거나 끝날 수 없으며, UUID 꼴도 받지 않는다

#### Scenario: 서버가 채우는 칸

- **WHEN** KMIP 공급자 본문의 `kind.kmip.keys`에 값을 넣는다
- **THEN** 400 `invalid_request`이고 KMS에 연결하지 않는다

#### Scenario: KMIP 설정이 틀렸다

- **WHEN** `ca_pem`이 PEM이 아니거나, `addresses`가 비었거나, `client_key`가 비었거나, 주소의 포트가 숫자가 아니다
- **THEN** 400 `invalid_request`이고 메시지가 틀린 칸이나 주소를 말한다

#### Scenario: 이름이 겹친다

- **GIVEN** 공급자 `kms`가 있다
- **WHEN** 같은 이름으로 KMIP 공급자를 만든다
- **THEN** KMS에 요청을 보내지 않고 409 `name_taken`이다
- **AND** 내장 공급자도 이름이 겹치면 409 `name_taken`이다

### Requirement: 만든 뒤에는 기본 여부만 바꾼다

API는 `PUT /key-providers/{key}`의 본문으로 `default`만 받고, 이름·라벨·KMIP 설정 같은 다른 칸이 있으면 400 `invalid_request`로 거절해야
한다(SHALL).

#### Scenario: KMIP 인증서를 바꾸려 한다

- **WHEN** `default`와 함께 `kind`를 넣은 본문으로 `PUT /key-providers/kms`를 부른다
- **THEN** 400 `invalid_request`이고 공급자는 그대로다
- **AND** `default`가 없는 본문도 400이다

### Requirement: 모든 노드가 디스크 암호화를 알 때만 KEK를 만들거나 되살린다

API는 `disk-encryption`을 알리지 않은 노드가 하나라도 있으면 공급자 만들기·회전·복원을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만들기

- **GIVEN** 롤링 업그레이드 중이라 `disk-encryption`을 알리지 않은 노드가 남아 있다
- **WHEN** 관리자가 `POST /key-providers`로 내장 공급자를 만든다
- **THEN** 409 `cluster_upgrading`이고 메시지에 그 노드의 이름이 있다

#### Scenario: 섞인 판에서 회전과 복원

- **WHEN** 같은 상태에서 `POST /key-providers/{key}/rotate`나 `POST /key-providers/restore`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 기본 바꾸기와 지우기는 기능을 보지 않는다

### Requirement: 보기는 클러스터 읽기, 바꾸기는 클러스터 관리 권한이 있어야 한다

API는 공급자 목록·조회에 루트의 `cluster.read`를, 만들기·기본 바꾸기·회전·복원·지우기에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **GIVEN** 역할이 `viewer`인 사용자
- **WHEN** `GET /key-providers`와 `POST /key-providers`를 부른다
- **THEN** 앞은 200이고 뒤는 403 `forbidden`이다

#### Scenario: 공급자 하나 보기

- **WHEN** `cluster.read`가 있는 사용자가 이름이나 id로 `GET /key-providers/{key}`를 부른다
- **THEN** 200이고, 없는 공급자면 404 `not_found`다

#### Scenario: 없는 공급자를 바꾼다

- **WHEN** 관리자가 없는 이름으로 `PUT /key-providers/{key}`, `POST /key-providers/{key}/rotate`, `DELETE /key-providers/{key}`나
  `POST /key-providers/restore`를 부른다
- **THEN** 404 `not_found`다
- **AND** 복원 본문의 `name`은 공급자의 이름과 id를 모두 받는다

### Requirement: 내장 공급자의 KEK는 노드의 키 파일에만 둔다

노드는 내장 공급자의 KEK를 먼저 데이터 디렉터리의 `keys/<kek_id>.key`에 날 32바이트로 쓰고(디렉터리 0700, 파일 0600), 클러스터 저장소에는 KEK의
지문인 `kek_id`만 두어야 한다(SHALL).

#### Scenario: 만든 노드의 키 파일

- **WHEN** `{"name": "main", "kind": {"builtin": {}}}`로 공급자를 만든다
- **THEN** 요청을 받은 노드의 `keys/<kek_id>.key`에 KEK가 있고, 공급자의 `spec.kek_id`가 그 파일 이름과 같다
- **AND** 공급자의 목록·조회·이력 어디에도 KEK가 없다

#### Scenario: 노드를 다시 켠다

- **WHEN** orbivisord가 시작한다
- **THEN** 키 디렉터리의 유효한 `.key` 파일을 메모리로 읽고 `.cred` 파일은 TPM으로 풀기를 시도한다

#### Scenario: 다른 곳에서 되찾을 수 있는 키

- **WHEN** TPM을 쓸 수 있는 노드가 키를 맞출 때 다른 온라인 노드의 `ready_keks`나 상태 백업의 `secret_keys`에 해당 id가 있다
- **THEN** 봉인한 키를 다시 풀어 확인하고 `keys/<kek_id>.cred`에 쓴 뒤에만 평문 `.key` 파일을 지운다

#### Scenario: 다른 사본이나 TPM을 쓸 수 없다

- **WHEN** 다른 사본이 확인되지 않거나 TPM으로 봉인한 키를 풀어 확인하지 못한다
- **THEN** 평문 키 파일을 지우지 않는다

### Requirement: 복구 키는 만들기와 회전의 답에만 나온다

API는 내장 공급자를 만들거나 회전한 답의 `recovery_key`에만 지금 KEK의 복구 키(`OPK1-…`)를 싣고, 그 밖의 보기에는 싣지 않으며, KMIP 공급자의
답에는 그 칸을 두지 않아야 한다(SHALL).

#### Scenario: 만들 때 한 번

- **WHEN** 내장 공급자 `main`을 만든다
- **THEN** 201이고 `recovery_key`는 `OPK1-`로 시작하며 `rewrapped`는 0이다
- **AND** `GET /key-providers`, `GET /key-providers/main`, `GET /history/key-provider/main`에는 그 값이 없다

#### Scenario: 회전하면 새 복구 키

- **WHEN** 내장 공급자를 회전한다
- **THEN** 답의 `recovery_key`가 만들 때의 것과 다르다

#### Scenario: KMIP 공급자

- **WHEN** KMIP 공급자를 만들거나 회전한다
- **THEN** 답에 `recovery_key` 칸이 없다

### Requirement: KMIP 클라이언트 키는 쓰기 전용이다

API는 KMIP 공급자의 `client_key`를 목록·조회·만들기와 회전의 답·변경 구독에서 빼고 설정 이력에서는 가려야 한다(SHALL).

#### Scenario: 보기

- **GIVEN** `client_key`를 넣어 만든 KMIP 공급자 `kms`
- **WHEN** 만들기의 답과 `GET /key-providers/kms`를 본다
- **THEN** `spec.kind.kmip`에 `client_key` 칸이 없다
- **AND** `addresses`·`ca_pem`·`client_cert_pem`·`username`·`keys`는 보인다

#### Scenario: 변경 구독

- **WHEN** 루트의 `cluster.read`가 있는 사용자가 종류 `key-provider`를 구독한다
- **THEN** 이벤트의 스펙에서 `kind.kmip.client_key`가 빠져 있다

### Requirement: KMIP 공급자의 KEK는 KMS에 만들고 노드 메모리에만 둔다

API는 KMIP 공급자를 만들면 KMS에 AES-256 키를 `Create`·`Activate`·`Get` 차례로 만들어 받고, 받은 키의 지문과 KMS의 고유 식별자를
`kind.kmip.keys`에 적으며, KEK는 노드 메모리에만 두어야 한다(SHALL).

#### Scenario: 만들기

- **WHEN** 사용자 이름 `orbivisor`를 넣어 KMIP 공급자 `kms`를 만든다
- **THEN** KMS는 `Create`, `Activate`, `Get`을 차례로 받고 요청마다 그 사용자 이름이 암호 없이 실린다
- **AND** KMS 키의 이름은 `orbivisor-<클러스터 id 앞 8자>-kms-1`이다
- **AND** `spec.kek_id`는 받은 키의 지문이고 `kind.kmip.keys`는 `[{"kek_id": <지문>, "key_id": <KMS 식별자>}]`다

#### Scenario: 디스크에 남기지 않는다

- **WHEN** 만들기가 끝난 노드의 키 디렉터리를 본다
- **THEN** 그 KEK의 `.key` 파일이 없다

### Requirement: KMS에는 상호 TLS로 주소를 차례로 시도한다

노드는 설정한 CA가 서명했고 이름이 주소의 호스트(또는 IP)와 맞는 인증서를 낸 KMS 서버만 믿고 클라이언트 인증서로 TLS 1.2 이상을 맺으며,
연결이나 TLS 맺기에 실패할 때만 다음 주소로 넘어가야 한다(SHALL).

#### Scenario: 앞 주소가 닫혀 있다

- **GIVEN** `addresses`의 첫 주소는 연결을 거절하고 둘째는 정상이다
- **WHEN** 공급자를 만든다
- **THEN** 둘째 주소로 만들어져 201이다

#### Scenario: 다른 CA의 서버

- **GIVEN** `ca_pem`이 서명하지 않은 인증서를 쓰는 KMS
- **WHEN** 공급자를 만든다
- **THEN** 502이고 KMS는 KMIP 요청을 하나도 받지 않는다

#### Scenario: 포트와 시간 제한

- **WHEN** 주소에 포트가 없다
- **THEN** 5696으로 연결한다(`kms`, `[::1]`, `fe80::1` 모두)
- **AND** 주소마다 연결과 TLS 맺기를 합해 10초, 요청마다 10초를 넘기면 닿지 못한 것으로 본다

### Requirement: KMS에 새 키를 만들지 못하면 502로 알리고 공급자를 바꾸지 않는다

API는 공급자를 만들거나 회전하려고 KMS에 새 키를 만들 때, KMS에 닿지 못하거나 KMIP 메시지가 아닌 답을 받으면 502 `kms_unreachable`로,
KMS가 거절하거나 KMIP 답의 내용을 쓸 수 없으면 502 `kms_error`로 답하고 공급자 기록을 바꾸지 않아야 한다(SHALL).

#### Scenario: 어느 주소에도 닿지 않는다

- **WHEN** 닫힌 주소 하나만 적어 KMIP 공급자를 만든다
- **THEN** 502 `kms_unreachable`이고 메시지에 `cannot reach the KMS`와 그 주소가 있다
- **AND** `GET /key-providers`는 비어 있다

#### Scenario: KMS가 거절한다

- **WHEN** KMS가 `Create`에 실패로 답한다
- **THEN** 502 `kms_error`이고 메시지에 KMS의 상태와 까닭이 있다(`the KMS refused Create: …`)
- **AND** `Get`의 답에 든 키가 16바이트면 502 `kms_error`이고 메시지는 `unexpected KMS reply: …`다

#### Scenario: KMIP가 아닌 서버

- **WHEN** 주소가 HTTP로 답하는 TLS 서버를 가리킨다
- **THEN** 502 `kms_unreachable`이고 메시지에 `not a KMIP message`가 있다

### Requirement: 지문이 맞는 32바이트 키만 KEK로 쓴다

노드는 키 파일·다른 노드·KMS에서 받은 키가 32바이트이고 그 지문이 찾는 `kek_id`와 같을 때만 KEK로 써야 한다(SHALL).

#### Scenario: 이름과 내용이 다른 키 파일

- **GIVEN** 키 디렉터리에 지문과 이름이 다른 32바이트 파일과 3바이트 파일이 있다
- **WHEN** 노드가 키 디렉터리를 읽는다
- **THEN** 두 파일을 건너뛰고 나머지 KEK는 읽는다

#### Scenario: KMS가 쓸 수 없는 키를 준다

- **WHEN** `Get`의 답이 16바이트 키거나 감싼 키다
- **THEN** 그 답을 오류로 보고 KEK로 쓰지 않는다

#### Scenario: KMS의 키가 바뀌었다

- **WHEN** KMS가 준 키의 지문이 `kind.kmip.keys`에 적힌 것과 다르다
- **THEN** 받지 않고 `provider_errors`에 `(it was replaced?)`로 끝나는 까닭을 적는다

#### Scenario: 다른 노드가 틀린 키를 준다

- **WHEN** 한 노드가 준 내장 KEK의 지문이 다르다
- **THEN** 경고를 남기고 다음 노드에게 묻는다

### Requirement: 노드는 없는 KEK를 스스로 받아 온다

위트니스가 아닌 노드는 시작할 때와 그 뒤 10초마다 공급자마다 지금 `kek_id`의 KEK가 있는지 보고, 없으면 내장은 온라인인 다른 노드에게, KMIP는
KMS에서 받아야 한다(SHALL).

#### Scenario: KMIP 노드를 다시 켰다

- **GIVEN** 메모리에 KEK가 없는 노드와 KMS에 활성 키가 있는 KMIP 공급자
- **WHEN** 노드가 KEK를 맞춘다
- **THEN** KMS에서 받아 메모리에 두고 키 파일은 쓰지 않는다

#### Scenario: 새 노드가 합류했다

- **GIVEN** 내장 공급자가 있고 새 노드의 키 디렉터리는 비어 있다
- **WHEN** 새 노드가 KEK를 맞춘다
- **THEN** 위트니스가 아닌 온라인 노드에게 차례로(노드마다 10초까지) 물어 받은 KEK를 자기 키 디렉터리에 쓴다

#### Scenario: TPM이 바뀌었다

- **WHEN** 노드가 봉인 파일을 풀지 못해 해당 KEK가 메모리에 없는 채로 키를 맞춘다
- **THEN** 지금 쓰는 공급자가 없는 키도 다른 노드에서 다시 받으려 한다. 구하지 못하면 봉인 파일을 남긴다

### Requirement: 내장 KEK는 클러스터 멤버에게만 준다

노드는 노드 사이 RPC `KekFetch`를 클라이언트 인증서로 확인한 현재 멤버 중 위트니스가 아닌 노드 기록이 있는 상대에게만 허용하고, 메모리에만 둔 KMIP KEK는 주지 않아야
한다(SHALL).

#### Scenario: 멤버가 아닌 상대

- **WHEN** 클러스터에서 빠진 노드의 인증서로 `KekFetch`를 부른다
- **THEN** `permission_denied`로 거절한다

#### Scenario: KMIP의 KEK를 묻는다

- **GIVEN** 노드가 KMIP KEK를 메모리에 갖고 있다
- **WHEN** 다른 노드가 그 `kek_id`를 묻는다
- **THEN** 키가 없다고 답한다(`not_found`)

#### Scenario: 키를 받을 수 없는 노드

- **WHEN** 위트니스 또는 합류 목록에만 있고 아직 멤버가 아닌 노드의 인증서로 `KekFetch`를 부른다
- **THEN** `permission_denied`이고 키가 없다

### Requirement: 실패한 KMS에는 간격을 늘려 다시 묻는다

노드는 KEK를 맞추다 KMS에서 받지 못하면 그 KEK를 다시 묻기까지 기다리는 시간을 10초에서 시작해 실패할 때마다 두 배로, 300초까지 늘리고
그동안 마지막 오류를 계속 알려야 한다(SHALL).

#### Scenario: 곧바로 다시 맞춘다

- **GIVEN** 방금 KMS가 거절한 공급자
- **WHEN** 10초가 지나기 전에 노드가 KEK를 다시 맞춘다
- **THEN** KMS에 요청을 보내지 않고, 노드 상태의 `provider_errors`에는 앞의 오류가 그대로 있다

#### Scenario: 오래 닿지 않는다

- **WHEN** 여섯 번 이상 잇달아 실패한다
- **THEN** 300초가 지난 뒤의 맞추기에서 다시 묻는다(그 앞은 10·20·40·80·160초)

### Requirement: 노드는 가진 KEK와 받지 못한 공급자를 상태로 알린다

공급자가 있거나 노드에 키가 남아 있는 클러스터에서 위트니스가 아닌 노드는 KEK를 맞출 때마다 가진 모든 KEK의 id를 `status.crypto.ready_keks`에, 지금 KEK를 갖지 못한
공급자의 이름과 까닭을 `status.crypto.provider_errors`에 적어야 한다(SHALL).

#### Scenario: 모두 받았다

- **WHEN** 다른 키가 없고 노드가 공급자 하나의 KEK만 봉인하지 않은 채 갖고 있다
- **THEN** `status.crypto`는 `{"ready_keks": [<kek_id>]}`이고 `provider_errors` 칸은 없다

#### Scenario: KMS에 문제가 있다

- **GIVEN** 공급자 `gone`의 키는 KMS에 없고 `down`의 KMS는 연결을 거절한다
- **WHEN** 노드가 KEK를 맞춘다
- **THEN** `provider_errors`에 `gone`은 `Item Not Found`가 든 까닭으로, `down`은 `cannot reach the KMS`와 주소가 든 까닭으로 있다

#### Scenario: 내장 KEK가 어디에도 없다

- **WHEN** 온라인인 어느 노드도 내장 공급자의 KEK를 주지 못한다
- **THEN** `provider_errors`의 까닭은 `no online node has key <kek_id> yet`이다

#### Scenario: KEK를 가진 채로 KMS가 멈춘다

- **GIVEN** KMIP 공급자의 지금 KEK를 메모리에 가진 노드
- **WHEN** KMS가 멈춘다
- **THEN** 노드는 KMS에 묻지 않아 `ready_keks`가 그대로이고 `provider_errors`도 생기지 않는다
- **AND** 노드를 다시 켜면 KEK를 받지 못해 그때 `provider_errors`에 나온다

#### Scenario: 방금 만들거나 회전했다

- **WHEN** 공급자를 만들거나 회전한 답을 받은 직후 노드 상태를 본다
- **THEN** 그 일을 맡은 노드도 다음 맞추기(10초 간격)까지는 `ready_keks`에 새 `kek_id`가 없다

#### Scenario: 봉인한 파일이 있다

- **WHEN** 내장 공급자의 KEK를 메모리에 가지고 있고 같은 id의 파일을 TPM으로 봉인했다
- **THEN** `ready_keks`와 `tpm_keks`에 그 id가 함께 나타난다. `tpm_keks`는 빈 목록이면 생략한다

### Requirement: KEK를 받지 못한 노드에 경보가 울린다

리더는 `key_provider_unreachable` 규칙을 위트니스가 아닌 노드(규칙에 `nodes`가 있으면 그 가운데 적힌 노드)마다 평가해, 온라인이고
`provider_errors`가 비지 않은 노드에 대해 참으로 보아야 한다(SHALL).

#### Scenario: 울리고 풀린다

- **GIVEN** 조건이 `key_provider_unreachable`인 규칙과 `provider_errors`에 `kms`가 있는 온라인 노드
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 그 노드를 대상으로 경보가 울리고 알림 글에 공급자 이름과 까닭이 있다
- **AND** `provider_errors`가 비면 풀리기 시작한다

#### Scenario: 노드가 꺼졌다

- **WHEN** `provider_errors`가 남은 노드가 오프라인이 된다
- **THEN** 이 조건은 거짓이다

#### Scenario: 섞인 판에서 규칙 만들기

- **GIVEN** `disk-encryption`을 알리지 않은 노드가 있다
- **WHEN** 이 조건(조건 트리 안이어도)으로 경보 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 회전은 디스크 데이터를 두고 감싼 키만 바꾼다

API는 `POST /key-providers/{key}/rotate`를 받으면 새 KEK를 만들어 이 공급자를 쓰는 모든 볼륨·VM·백업 기록의 감싼 DEK를 같은 DEK 그대로 다시
감싼 뒤 공급자의 `kek_id`를 바꾸고, 다시 감싼 수를 `rewrapped`로 답해야 한다(SHALL).

#### Scenario: 볼륨이 쓰는 내장 공급자

- **GIVEN** 공급자 `main`으로 암호화한 볼륨 하나
- **WHEN** `POST /key-providers/main/rotate`를 부른다
- **THEN** 200이고 `rewrapped`는 1, `provider.spec.kek_id`는 전과 다르다
- **AND** 볼륨의 `encryption.kek_id`는 새 KEK이고 새 KEK로 풀면 전과 같은 DEK가 나온다

#### Scenario: KMIP 공급자

- **WHEN** KMIP 공급자 `kms`를 회전한다
- **THEN** KMS에 새 키를 만들어 `kind.kmip.keys`의 끝에 더하고, 감싼 DEK는 새 키로 감싸인다
- **AND** 새 키는 다시 감싸기를 시작하기 전에 공급자 기록에 적힌다

#### Scenario: 백업 기록

- **GIVEN** 공급자 `main`으로 감싼 DEK 사본이 있는 백업
- **WHEN** `main`을 회전한다
- **THEN** 백업의 디스크마다 둔 사본과 담긴 VM 스펙의 vTPM 키 사본도 다시 감싸고 `rewrapped`에 하나씩 센다

### Requirement: 회전과 지우기는 옛 KEK를 남긴다

API는 공급자를 회전하거나 지워도 노드의 옛 키 파일과 KMS의 옛 키를 지우지 않아야 한다(SHALL).

#### Scenario: 회전한 뒤

- **WHEN** 내장 공급자를 회전한다
- **THEN** 회전을 맡은 노드는 옛 KEK를 그대로 갖고 있다
- **AND** KMIP 공급자면 옛 키의 항목이 `kind.kmip.keys`에 남는다

#### Scenario: 지운 뒤

- **WHEN** 공급자를 지운다
- **THEN** 노드의 키 파일은 남고 KMS에는 아무 요청도 보내지 않는다
- **AND** 지우기는 백업 기록을 세지 않으므로 백업만 쓰던 내장 공급자도 204로 지워지고, 그 백업의 KEK는 남은 키 파일에 있다

### Requirement: 옛 KEK로 DEK를 풀지 못하면 회전을 거절한다

API는 다시 감쌀 DEK의 KEK가 이 노드에 없고 KMIP면 KMS에서, 내장이면 온라인인 다른 노드에게서도 받지 못하거나, 얻은 KEK로 DEK가 풀리지
않으면 회전을 409 `kek_unavailable`로 끝내고 공급자의 `kek_id`를 바꾸지 않아야 한다(SHALL).

#### Scenario: 모든 노드가 KEK를 잃었다

- **GIVEN** 공급자 `main`을 쓰는 볼륨이 있고 어느 노드에도 그 KEK가 없다
- **WHEN** `main`을 회전한다
- **THEN** 409 `kek_unavailable`이고 메시지가 먼저 되살리라고 알린다(`restore it first`)
- **AND** `main`의 `kek_id`는 그대로다

#### Scenario: 회전을 맡은 노드에 옛 KEK가 없다

- **GIVEN** 회전을 맡은 노드의 메모리에 KMIP 공급자의 옛 KEK가 없고 KMS에는 활성 키로 남아 있다
- **WHEN** 그 KEK로 감싼 볼륨이 있는 공급자를 회전한다
- **THEN** `kind.kmip.keys`의 식별자로 KMS에서 받아 다시 감싸고 200이다
- **AND** 맞추기가 실패해 다시 묻기를 미루는 중이어도 기다리지 않고 묻는다

#### Scenario: KMS가 옛 키를 주지 않는다

- **WHEN** KMS가 새 키는 만들었지만 이 노드에 없는 옛 키의 `Get`은 거절한다
- **THEN** 502가 아니라 409 `kek_unavailable`이다
- **AND** `kek_id`는 그대로이고 `kind.kmip.keys`에는 새 키의 항목이 남는다

#### Scenario: 감싼 DEK가 손상됐다

- **WHEN** KEK는 있지만 볼륨의 감싼 DEK가 그 KEK로 풀리지 않는다
- **THEN** 409 `kek_unavailable`이고 메시지는 볼륨의 id로 시작한다

### Requirement: 복원은 지금 KEK의 복구 키만 받는다

API는 `POST /key-providers/restore`의 `recovery_key`가 내장 공급자의 지금 `kek_id`와 맞을 때만 요청을 받은 노드의 키 파일을 되살려야
한다(SHALL).

#### Scenario: 키 파일을 잃은 노드

- **GIVEN** 노드의 키 디렉터리가 비었다
- **WHEN** 만들 때 받은 복구 키로 `{"name": "main", "recovery_key": …}`를 보낸다
- **THEN** 200이고 키 디렉터리에 `spec.kek_id`의 KEK가 다시 생긴다

#### Scenario: 회전 전의 복구 키

- **GIVEN** 공급자를 회전했다
- **WHEN** 회전하기 전의 복구 키를 보낸다
- **THEN** 400 `recovery_key_mismatch`다

#### Scenario: 꼴이 틀린 복구 키

- **WHEN** `OPK1-AAAA`처럼 길이나 체크섬이 맞지 않는 글을 보낸다
- **THEN** 400 `invalid_request`다
- **AND** 앞뒤 빈칸을 뺀 글이 `OPK1-`(대소문자 무시)로 시작해야 하고, 그 뒤의 대소문자·빈칸·`-`는 가리지 않는다

#### Scenario: KMIP 공급자

- **WHEN** KMIP 공급자의 이름으로 복원을 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 쓰는 공급자와 기본 공급자는 지우지 않는다

API는 `DELETE /key-providers/{key}`의 공급자를 쓰는 볼륨이나 VM이 있으면 409 `key_provider_in_use`로, 다른 공급자가 있는데 기본 공급자이면
409 `key_provider_default`로 거절해야 한다(SHALL).

#### Scenario: 볼륨이 쓴다

- **GIVEN** 공급자 `main`으로 암호화한 볼륨 `secret-disk`
- **WHEN** `main`을 지운다
- **THEN** 409 `key_provider_in_use`이고 `details.users`는 `["volume/secret-disk"]`다(VM은 `vm/<이름>`)

#### Scenario: 기본 공급자

- **GIVEN** 공급자 `a`와 기본인 `b`가 있고 쓰는 볼륨·VM이 없다
- **WHEN** `b`, `a`, `b`를 차례로 지운다
- **THEN** 처음은 409 `key_provider_default`, 그다음 `a`와 혼자 남은 `b`는 204다

### Requirement: 공급자를 바꾼 일은 감사 로그에 남는다

API는 공급자를 만들거나, 기본을 다른 공급자로 바꾸거나, 회전·복원·지우기에 성공하면 감사 로그의 설명에 동작과 공급자 이름을 적고, KEK는
id로만 적어야 한다(SHALL).

#### Scenario: 만들기와 회전

- **WHEN** 공급자 `main`을 만들고 회전한다
- **THEN** 설명은 `key_provider.create main kek <kek_id>`와 `key_provider.rotate main kek <옛 id> -> <새 id> rewrapped <수>`다

#### Scenario: 나머지 동작

- **WHEN** 기본 바꾸기·복원·지우기가 성공한다
- **THEN** 설명은 `key_provider.default <이름>`, `key_provider.restore <이름> kek <kek_id>`, `key_provider.delete <이름>`이다
- **AND** 이미 기본인 공급자에 `{"default": true}`를 보내면 200이지만 바꾼 것이 없어 설명이 비어 있다

### Requirement: CLI는 복구 키를 경고와 함께 한 번 찍는다

CLI는 `--output json`이 아닌 `key-provider create`와 `key-provider rotate`의 답에 복구 키가 있으면 `recovery key: …`와 다시 볼 수 없다는
경고를 표준 출력에 찍어야 한다(SHALL).

#### Scenario: 내장 공급자 만들기

- **WHEN** `orbivisorctl key-provider create builtin local`을 실행한다
- **THEN** `key provider local created (kek …)` 다음 줄에 `recovery key: OPK1-…`가 나오고, 클러스터와 떨어진 곳에 보관하라는 줄이 잇는다

#### Scenario: 회전

- **WHEN** `orbivisorctl key-provider rotate local`을 실행한다
- **THEN** `key provider local: new kek …, re-wrapped 4 keys`와 새 복구 키를 찍는다

#### Scenario: JSON 출력

- **WHEN** `orbivisorctl --output json key-provider create builtin local`을 실행한다
- **THEN** 서버의 답을 JSON 그대로 찍어 복구 키는 `recovery_key` 칸에만 있고 `recovery key:` 줄과 경고는 없다
- **AND** `key-provider rotate`도 같다

#### Scenario: KMIP 공급자 만들기

- **WHEN** `orbivisorctl key-provider create kmip kms --address a:5696 --address b --ca F --cert F --key F`를 실행한다
- **THEN** 세 파일의 PEM을 읽어 주소 순서 그대로 보낸다
- **AND** 파일에 `-----BEGIN `이 없으면 요청을 보내지 않고 `is not a PEM file`로 끝나며, `--address`·`--ca`·`--cert`·`--key`는 빠질 수 없다

#### Scenario: 복원과 나머지 명령

- **WHEN** `orbivisorctl key-provider restore local --recovery-key-file F`를 실행한다
- **THEN** 파일에서 `OPK1-`로 시작하는 줄을 찾아 보낸다(다른 글이 섞인 `.txt`도 된다)
- **AND** 그런 줄이 없으면 비지 않은 첫 줄을 보내고, 빈 파일이면 요청을 보내지 않고 `is empty`로 끝난다
- **AND** `orbivisorctl key-provider default local`은 기본을 바꾸고 `orbivisorctl key-provider delete kms`는 공급자를 지운다

### Requirement: CLI 목록은 KEK를 가진 노드 수를 보인다

CLI는 `key-provider list`에서 공급자마다 지금 KEK를 `ready_keks`로 알린 노드 수를 위트니스를 뺀 노드 수와 함께 보여야 한다(SHALL).

#### Scenario: 노드 둘과 위트니스 하나

- **GIVEN** 두 노드가 내장 `local`의 KEK를, 한 노드만 KMIP `kms`의 KEK를 가졌고 위트니스가 하나 있다
- **WHEN** `orbivisorctl key-provider list`를 실행한다
- **THEN** 칸은 `NAME KIND DEFAULT KEK READY ADDRESSES`이고 READY는 `local`이 `2/2`, `kms`가 `1/2`다

#### Scenario: 공급자 하나

- **WHEN** `orbivisorctl key-provider show kms`를 실행한다
- **THEN** `client_key`가 빠진 공급자를 JSON으로 찍는다

### Requirement: 웹은 복구 키를 보관했다고 할 때까지 창을 닫지 않는다

웹 화면은 내장 공급자를 만들거나 회전한 뒤 복구 키 창을 띄우고, "보관했습니다"를 고르기 전에는 닫지 않아야 한다(SHALL).

#### Scenario: Esc를 누른다

- **GIVEN** `/settings/key-providers`에서 내장 공급자를 만들어 복구 키 창이 떠 있다
- **WHEN** 보관 확인을 고르지 않고 Esc를 누른다
- **THEN** 창은 그대로이고 먼저 보관했다고 확인하라는 알림이 뜨며, 닫는 단추는 꺼져 있다
- **AND** 확인을 고르면 닫을 수 있다

#### Scenario: 보관할 길

- **WHEN** 내장 공급자 `local`의 복구 키 창이 뜬다
- **THEN** 복구 키 글과 함께 복사·인쇄·`.txt` 내려받기가 있고 파일 이름은 `orbivisor-key-provider-local-recovery-key.txt`다

### Requirement: 웹은 권한이 없는 동작을 숨기고 섞인 판에서는 더하기를 막는다

웹은 루트 `cluster.admin`이 없으면 키 공급자 화면에 들어갈 수 없다고 알리고, 화면을 열어도 `cluster.read`가 없으면 목록을 읽지 않으며,
`disk-encryption`을 모르는 노드가 있으면 더하기를 막고 까닭을 보여야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **GIVEN** `cluster.read`만 있는 사용자
- **WHEN** `/settings/key-providers`를 연다
- **THEN** 권한 안내를 보이고 공급자 목록과 동작 단추를 보이지 않는다

#### Scenario: 읽을 수 없는 사용자

- **WHEN** 루트 `cluster.admin`은 있고 `cluster.read`가 없는 사용자가 `/settings/key-providers`를 연다
- **THEN** 권한이 없다는 글만 보이고 `GET /key-providers`를 부르지 않는다

#### Scenario: 섞인 판

- **WHEN** 관리자가 `disk-encryption`을 모르는 노드가 있는 클러스터에서 화면을 연다
- **THEN** 더하기 단추가 꺼져 있고 먼저 모든 노드를 업그레이드하라는 글이 보인다
- **AND** 행 메뉴의 키 바꾸기와 되살리기는 막지 않으며, 고르면 서버가 409 `cluster_upgrading`으로 거절한다

#### Scenario: KMIP 공급자의 행 메뉴

- **WHEN** 관리자가 KMIP 공급자의 행 메뉴를 연다
- **THEN** 복구 키로 되살리기가 없다

### Requirement: 웹은 틀린 입력을 보내지 않고 거절의 까닭을 창에 보인다

웹 화면은 더하기의 이름·KMIP 칸이 틀리거나 되살리기의 복구 키가 비었으면 요청을 보내지 않고 그 칸에 오류를 보이며, 서버가 거절하면 창을
닫지 않고 까닭을 보여야 한다(SHALL).

#### Scenario: KMIP 칸이 비었다

- **WHEN** 관리자가 KMIP를 고르고 이름만 넣어 보낸다
- **THEN** 주소와 PEM 칸 셋에 오류가 보이고 요청을 보내지 않는다

#### Scenario: 이름

- **WHEN** 이름의 꼴이 틀리거나 목록에 있는 이름을 넣어 보낸다
- **THEN** 이름 칸에 오류가 보이고 요청을 보내지 않는다

#### Scenario: 첫 공급자를 더한다

- **GIVEN** 공급자가 없다
- **WHEN** 내장 공급자 `local`을 더한다
- **THEN** "기본으로" 칸이 없고 본문은 `{"name": "local", "kind": {"builtin": {}}}`다

#### Scenario: 복구 키로 되살린다

- **WHEN** 내려받은 `.txt`의 글을 붙이거나 파일을 불러와 보낸다
- **THEN** `OPK1-`로 시작하는 줄만 `recovery_key`로 보낸다
- **AND** 칸이 비었으면 오류를 보이고 요청을 보내지 않는다

#### Scenario: 쓰는 공급자를 지운다

- **WHEN** 서버가 지우기를 409 `key_provider_in_use`로 거절한다
- **THEN** 확인 창이 열린 채 쓰는 볼륨과 VM(예: `volume/web-0, vm/web`)을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 기본 공급자는 하나다 | `crates/orbivisor-api/src/key_providers.rs::create_key_provider` `crates/orbivisor-api/src/key_providers.rs::update_key_provider` `crates/orbivisor-api/src/key_providers.rs::clear_other_defaults` | `crates/orbivisor-api/tests/key_providers.rs::exactly_one_default` | 시험 |
| 만들기는 틀린 입력을 키를 만들기 전에 거절한다 | `crates/orbivisor-api/src/key_providers.rs::create_key_provider` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-api/src/kmip.rs::Client` `crates/orbivisor-api/src/kmip.rs::split_address` | `crates/orbivisor-api/tests/key_providers.rs::names_are_checked` `crates/orbivisor-api/tests/key_providers.rs::kmip_create_reports_unreachable_and_bad_settings` `crates/orbivisor-api/tests/key_providers.rs::kmip_provider_keeps_the_kek_in_memory_and_rotates` | 시험 |
| 만든 뒤에는 기본 여부만 바꾼다 | `crates/orbivisor-api/src/key_providers.rs::UpdateKeyProviderRequest` `crates/orbivisor-api/src/key_providers.rs::update_key_provider` `crates/orbivisor-api/src/error.rs::ApiError` | — | 코드 |
| 모든 노드가 디스크 암호화를 알 때만 KEK를 만들거나 되살린다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::DISK_ENCRYPTION` `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider` `crates/orbivisor-api/src/key_providers.rs::restore_key_provider` | `crates/orbivisor-api/tests/key_providers.rs::mixed_versions_and_non_admins_are_refused` | 시험 |
| 보기는 클러스터 읽기, 바꾸기는 클러스터 관리 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::lookup` | `crates/orbivisor-api/tests/key_providers.rs::mixed_versions_and_non_admins_are_refused` | 시험 |
| 내장 공급자의 KEK는 노드의 키 파일에만 둔다 | `crates/orbivisor-api/src/key_ring.rs::KeyRing` `crates/orbivisor-api/src/key_ring.rs::store` `crates/orbivisor-api/src/key_providers.rs::new_kek` `crates/orbivisor-types/src/disk_key.rs::Kek` `crates/orbivisor-api/src/key_ring.rs::kept_elsewhere` `crates/orbivisor-api/src/key_ring.rs::seal` `crates/orbivisor-api/src/key_ring.rs::unseal` | `crates/orbivisor-api/tests/key_providers.rs::create_returns_the_recovery_key_once_and_writes_the_kek_locally` `crates/orbivisor-api/src/key_ring.rs::stores_with_private_modes_and_reopens` `crates/orbivisor-api/src/key_ring.rs::key_files_are_sealed_with_the_tpm_and_replaced_after_a_tpm_reset` | 시험 |
| 복구 키는 만들기와 회전의 답에만 나온다 | `crates/orbivisor-api/src/key_providers.rs::KeyProviderWithRecovery` `crates/orbivisor-api/src/key_providers.rs::recovery_key` | `crates/orbivisor-api/tests/key_providers.rs::create_returns_the_recovery_key_once_and_writes_the_kek_locally` `crates/orbivisor-api/tests/key_providers.rs::rotate_rewraps_volume_keys_and_delete_waits_for_users` `crates/orbivisor-api/tests/key_providers.rs::kmip_provider_keeps_the_kek_in_memory_and_rotates` | 시험 |
| KMIP 클라이언트 키는 쓰기 전용이다 | `crates/orbivisor-types/src/key_provider.rs::redact` `crates/orbivisor-api/src/resources.rs::list_key_providers` `crates/orbivisor-api/src/key_providers.rs::public` `crates/orbivisor-api/src/watch.rs::redact` `crates/orbivisor-types/src/key_provider.rs::redact_provider_json` `crates/orbivisor-types/src/history.rs::history_mask` | `crates/orbivisor-api/tests/key_providers.rs::kmip_provider_keeps_the_kek_in_memory_and_rotates` `crates/orbivisor-types/src/key_provider.rs::redaction_drops_secrets_only` `crates/orbivisor-types/src/history.rs::view_redaction_is_covered_by_history_mask` | 시험 |
| KMIP 공급자의 KEK는 KMS에 만들고 노드 메모리에만 둔다 | `crates/orbivisor-api/src/key_providers.rs::new_kmip_kek` `crates/orbivisor-api/src/kmip.rs::create_key` `crates/orbivisor-api/src/key_ring.rs::keep_in_memory` | `crates/orbivisor-api/tests/key_providers.rs::kmip_provider_keeps_the_kek_in_memory_and_rotates` | 시험 |
| KMS에는 상호 TLS로 주소를 차례로 시도한다 | `crates/orbivisor-api/src/kmip.rs::connect` `crates/orbivisor-api/src/kmip.rs::call` `crates/orbivisor-api/src/kmip.rs::DEFAULT_PORT` `crates/orbivisor-api/src/kmip.rs::TIMEOUT` | `crates/orbivisor-api/tests/key_providers.rs::kmip_provider_keeps_the_kek_in_memory_and_rotates` `crates/orbivisor-api/tests/key_providers.rs::kmip_create_reports_unreachable_and_bad_settings` `crates/orbivisor-api/src/kmip.rs::addresses_default_to_port_5696` | 시험 |
| KMS에 새 키를 만들지 못하면 502로 알리고 공급자를 바꾸지 않는다 | `crates/orbivisor-api/src/key_providers.rs::new_kmip_kek` `crates/orbivisor-api/src/key_providers.rs::kmip_error` `crates/orbivisor-api/src/kmip.rs::KmipError` `crates/orbivisor-api/src/kmip.rs::read_message` | `crates/orbivisor-api/tests/key_providers.rs::kmip_create_reports_unreachable_and_bad_settings` | 시험 |
| 지문이 맞는 32바이트 키만 KEK로 쓴다 | `crates/orbivisor-api/src/key_ring.rs::read_kek` `crates/orbivisor-api/src/key_ring.rs::kmip_fetch` `crates/orbivisor-api/src/key_ring.rs::kek` `crates/orbivisor-api/src/kmip.rs::key_from_get` | `crates/orbivisor-api/src/key_ring.rs::stores_with_private_modes_and_reopens` `crates/orbivisor-api/src/kmip.rs::replies_give_the_payload_or_a_readable_failure` | 시험 |
| 노드는 없는 KEK를 스스로 받아 온다 | `crates/orbivisor-api/src/key_ring.rs::KeyRingKeeper` `crates/orbivisor-api/src/key_ring.rs::sync_once` `crates/orbivisor-api/src/key_ring.rs::kek` `crates/orbivisor-api/src/key_ring.rs::FETCH_TIMEOUT` `crates/orbivisor-api/src/key_ring.rs::unseal` | `crates/orbivisor-api/tests/key_providers.rs::keeper_gets_kmip_keys_and_reports_provider_errors` `crates/orbivisor-api/src/key_ring.rs::key_files_are_sealed_with_the_tpm_and_replaced_after_a_tpm_reset` | 시험 |
| 내장 KEK는 클러스터 멤버에게만 준다 | `crates/orbivisor-peer/src/server.rs::kek_fetch` `crates/orbivisor-peer/src/server.rs::authorize` `crates/orbivisor-api/src/key_ring.rs::stored` `crates/orbivisor-peer/src/keys.rs::KekSource` `crates/orbivisor-peer/src/server.rs::authorize_keys` `crates/orbivisor-peer/src/server.rs::authorize_raft` | — | 코드 |
| 실패한 KMS에는 간격을 늘려 다시 묻는다 | `crates/orbivisor-api/src/key_ring.rs::retry_due` `crates/orbivisor-api/src/key_ring.rs::failed` `crates/orbivisor-api/src/key_ring.rs::KMIP_RETRY_MIN` `crates/orbivisor-api/src/key_ring.rs::KMIP_RETRY_MAX` | — | 코드 |
| 노드는 가진 KEK와 받지 못한 공급자를 상태로 알린다 | `crates/orbivisor-api/src/key_ring.rs::sync_once` `crates/orbivisor-api/src/key_ring.rs::write_crypto` `crates/orbivisor-types/src/node.rs::NodeCrypto` | `crates/orbivisor-api/tests/key_providers.rs::keeper_gets_kmip_keys_and_reports_provider_errors` `crates/orbivisor-api/tests/key_providers.rs::kmip_provider_keeps_the_kek_in_memory_and_rotates` | 시험 |
| KEK를 받지 못한 노드에 경보가 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::key_provider_findings` `crates/orbivisor-types/src/alert.rs::applies_to_node` `crates/orbivisor-types/src/alert.rs::is_disk_encryption` `crates/orbivisor-types/src/alert.rs::KeyProviderUnreachable` | `crates/orbivisor-api/tests/alerts.rs::a_node_without_a_provider_key_raises_key_provider_unreachable` `crates/orbivisor-types/src/alert.rs::key_provider_unreachable_condition` | 시험 |
| 회전은 디스크 데이터를 두고 감싼 키만 바꾼다 | `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider` `crates/orbivisor-api/src/key_providers.rs::rewrap` | `crates/orbivisor-api/tests/key_providers.rs::rotate_rewraps_volume_keys_and_delete_waits_for_users` `crates/orbivisor-api/tests/key_providers.rs::kmip_provider_keeps_the_kek_in_memory_and_rotates` | 시험 |
| 회전과 지우기는 옛 KEK를 남긴다 | `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider` `crates/orbivisor-api/src/key_providers.rs::delete_key_provider` | — | 코드 |
| 옛 KEK로 DEK를 풀지 못하면 회전을 거절한다 | `crates/orbivisor-api/src/key_providers.rs::rewrap` `crates/orbivisor-api/src/key_ring.rs::kek` `crates/orbivisor-api/src/key_ring.rs::kmip_config_for` | — | 코드 |
| 복원은 지금 KEK의 복구 키만 받는다 | `crates/orbivisor-api/src/key_providers.rs::restore_key_provider` `crates/orbivisor-api/src/key_providers.rs::builtin_only` `crates/orbivisor-store/src/crypto.rs::from_recovery_key` | `crates/orbivisor-api/tests/key_providers.rs::restore_rewrites_a_lost_key_file` `crates/orbivisor-api/tests/key_providers.rs::rotate_rewraps_volume_keys_and_delete_waits_for_users` `crates/orbivisor-store/src/crypto.rs::recovery_key_roundtrip_and_checksum` | 시험 |
| 쓰는 공급자와 기본 공급자는 지우지 않는다 | `crates/orbivisor-api/src/key_providers.rs::delete_key_provider` | `crates/orbivisor-api/tests/key_providers.rs::rotate_rewraps_volume_keys_and_delete_waits_for_users` `crates/orbivisor-api/tests/key_providers.rs::exactly_one_default` | 시험 |
| 공급자를 바꾼 일은 감사 로그에 남는다 | `crates/orbivisor-api/src/key_providers.rs::create_key_provider` `crates/orbivisor-api/src/key_providers.rs::update_key_provider` `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider` `crates/orbivisor-api/src/key_providers.rs::restore_key_provider` `crates/orbivisor-api/src/key_providers.rs::delete_key_provider` | — | 코드 |
| CLI는 복구 키를 경고와 함께 한 번 찍는다 | `crates/orbivisorctl/src/key_provider.rs::key_provider` `crates/orbivisorctl/src/key_provider.rs::print_recovery` `crates/orbivisorctl/src/key_provider.rs::create_body` `crates/orbivisorctl/src/key_provider.rs::recovery_key` | `crates/orbivisorctl/src/key_provider.rs::list_and_requests` `crates/orbivisorctl/src/key_provider.rs::create_bodies` | 시험 |
| CLI 목록은 KEK를 가진 노드 수를 보인다 | `crates/orbivisorctl/src/key_provider.rs::row` `crates/orbivisorctl/src/key_provider.rs::HEADERS` | `crates/orbivisorctl/src/key_provider.rs::list_and_requests` | 시험 |
| 웹은 복구 키를 보관했다고 할 때까지 창을 닫지 않는다 | `web/src/encryption/KeyProvidersPage.tsx::RecoveryDialog` `web/src/backupStores/RecoveryKey.tsx::RecoveryKeyView` | `web/src/encryption/KeyProvidersPage.test.tsx` | 시험 (실기 미확인) |
| 웹은 권한이 없는 동작을 숨기고 섞인 판에서는 더하기를 막는다 | `web/src/encryption/KeyProvidersPage.tsx::KeyProvidersPage` `web/src/encryption/KeyProvidersPage.tsx::ProviderRow` `web/src/encryption/model.ts::encryptionReady` `web/src/encryption/model.ts::useKeyProviders` `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/encryption/KeyProvidersPage.test.tsx` `web/src/layout/nav.test.ts` | 시험 (실기 미확인) |
| 웹은 틀린 입력을 보내지 않고 거절의 까닭을 창에 보인다 | `web/src/encryption/KeyProvidersPage.tsx::draftErrors` `web/src/encryption/KeyProvidersPage.tsx::createBody` `web/src/encryption/KeyProvidersPage.tsx::RestoreDialog` `web/src/components/ConfirmDialog.tsx::ConfirmDialog` `web/src/components/FormDialog.tsx::FormDialog` | `web/src/encryption/KeyProvidersPage.test.tsx` | 시험 (실기 미확인) |

## 확인 메모

- **계보**:
  - 계획 201은 설정의 키 공급자 화면 진입에 루트 `cluster.admin`을 요구한다. 공급자 조회 자체는 `cluster.read`를 확인한다.
  - 설계 `docs/superpowers/specs/2026-12-14-disk-encryption-design.md`가 봉투 암호화와 공급자 두 종류를 정했다.
  - 계획 103의 103-1이 내장 공급자·`KekFetch`·복구 키·회전·API를, 103-4가 KMIP·`provider_errors`·경보를, 103-5가 CLI·웹·안내서를 만들었다.
    103-3은 회전이 백업 기록의 감싼 키도 다시 감싸게 했다.
- **실기 확인**: 계획 103의 "실험실" 절이 내장 공급자(노드 둘이 10초 안에 KEK를 받음)·PyKMIP 공급자·KMS를 멈춘 뒤의 경보·회전·복원·지우기 거절을
  실험실에서 확인했다고 적었다. 같은 절이 "웹 화면 실물"은 확인하지 못했다고 밝혀 웹 요구사항 셋에만 `(실기 미확인)`을 붙였다.
- **문서와 코드의 차이**:
  - `docs/guide/encryption.md` 키 바꾸기 — KMIP 회전이 "도중에 멈춰도 노드가 새 키를 받는다" — 노드가 10초마다 받는 것은 공급자의 지금 `kek_id`
    하나뿐이다. 멈춘 회전의 새 키는 API가 그 KEK를 찾을 때만 받고, VM을 켜는 길은 이미 가진 KEK만 본다.
  - 같은 안내서 머리의 명령 예 — 목록의 칸이 `NAME KIND DEFAULT KEK READY`다 — 코드는 `ADDRESSES`도 보인다.
  - 설계 §3 — KMIP의 KEK id는 KMIP 고유 식별자이고 KMS 키 이름은 `orbivisor-<cluster>-<n>`이다 — 코드의 `kek_id`는 받은 키의 지문이고 이름에
    공급자 이름이 더 들어간다(계획 103-4가 바꾼 까닭을 적었다).
  - `crates/orbivisor-api/src/key_providers.rs::KeyProviderWithRecovery`의 주석(API 설명) — `rewrapped`는 "다시 감싼 볼륨·VM 수" — 코드는 백업
    기록의 사본도 하나씩 센다. `rotate_key_provider`의 주석도 "모든 볼륨·VM의 DEK"만 말한다.
  - `create_key_provider`·`rotate_key_provider`의 API 문서 선언 — 실패는 `4XX`뿐이다 — 코드는 502 `kms_unreachable`·`kms_error`로도 답한다(같은
    크레이트의 `pdus.rs`는 502를 선언한다).
  - `docs/guide/encryption.md` 키 공급자 절 — 모든 노드가 `disk-encryption`을 알 때만 "만들 수 있다" — 코드는 회전과 복원도 막는다.
  - `docs/guide/encryption.md` 노드 준비와 경보 — 경보는 "KMIP에 닿지 않음·어느 노드에도 KEK 없음"이다 — 코드는 KMS의 거절과 지문이 다른 키에도
    울리고, KEK를 이미 가진 노드에서는 KMS가 멈춰도 울리지 않는다.
  - `docs/guide/cluster.md` 기본 안전 규칙 — 본문은 29개라고 하고 규칙 33개를 실은 표에 `default-key-provider-unreachable`이 없다 — `default_safety_rules`에는 있다(critical,
    60초). 구현 55개 중 표에 없는 기본 규칙은 이를 포함해 22개다(`alert-defaults`, `D-135`).
  - 계획 103의 103-4 기록 — "KMS 거절·이상한 답은 502 `kms_error`" — KMIP 메시지가 아닌 답은 502 `kms_unreachable`이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 기본 공급자는 하나다: "이미 그 값이다". 기본을 거짓으로 하기의 시험은 상태 400만 본다.
  - 만들기는 틀린 입력을 키를 만들기 전에 거절한다: UUID 꼴 이름, 모르는 칸, 빈 `addresses`·`client_key`, 내장 공급자의 이름 겹침. 겹친 이름의
    시험은 409와 KMS 요청 수만 보고 코드 `name_taken`은 보지 않는다.
  - 모든 노드가 디스크 암호화를 알 때만 …: "섞인 판에서 회전과 복원".
  - 보기는 클러스터 읽기 …: "공급자 하나 보기"의 404, "없는 공급자를 바꾼다".
  - KMIP 클라이언트 키는 쓰기 전용이다: "변경 구독"(가리는 함수만 단위 시험이 있다).
  - KMS에는 상호 TLS로 …: 10초 제한, 이름이 주소와 다른 인증서(rustls의 기본 검증기가 거절한다).
  - KMS에 새 키를 만들지 못하면 …: "KMS가 거절한다"의 502 `kms_error`(오류 글만 단위 시험이 있다), "KMIP가 아닌 서버", 회전에서의 502.
  - 지문이 맞는 32바이트 키만 …: "KMS의 키가 바뀌었다", "다른 노드가 틀린 키를 준다".
  - 노드는 없는 KEK를 스스로 받아 온다: "새 노드가 합류했다"(내장 KEK를 다른 노드에게 받는 길)와 시작할 때·10초 간격(시험은 KMIP 공급자로
    맞추기를 직접 한 번 부른다).
  - 노드는 가진 KEK와 …: "내장 KEK가 어디에도 없다", "KEK를 가진 채로 KMS가 멈춘다", "방금 만들거나 회전했다".
  - KEK를 받지 못한 노드에 …: "노드가 꺼졌다", "섞인 판에서 규칙 만들기", `nodes`가 있는 규칙.
  - 회전은 디스크 데이터를 두고 …: "백업 기록", VM의 vTPM 키, KMIP의 새 키를 먼저 적는 순서.
  - CLI는 복구 키를 …: "JSON 출력", `key-provider restore`가 보내는 요청과 `OPK1-` 줄이 없는 파일(줄을 찾는 것만 시험이 있다).
  - CLI 목록은 …: "공급자 하나".
  - 웹은 복구 키를 …: "보관할 길"(내려받기 단추가 있는지만 시험이 본다).
  - 웹은 권한이 없는 동작을 …: "읽을 수 없는 사용자", 섞인 판의 행 메뉴. `KeyProvidersPage.test.tsx`의 운영자가 목록만 보는 시험은 화면만 따로 연 경우다. 공통 메뉴와 직접 주소의 권한 판정은 `nav.test.ts`에서 확인했다.
  - 웹은 틀린 입력을 …: "이름"(검사 함수만 시험이 있다), 파일 불러오기와 빈 복구 키.
  - 근거를 `코드`로 둔 요구사항 가운데 일부만 시험이 있는 것: "실패한 KMS에는 …"는 곧바로 다시 맞출 때만, "회전과 지우기는 …"은 회전 뒤 메모리의
    옛 KEK와 `kind.kmip.keys`의 옛 항목만 시험이 본다.
- **다루지 않는 것**:
  - DEK 만들기와 감싸기, LUKS, 암호화 볼륨·VM 만들기, `vm encrypt`·`vm decrypt`, 공급자를 고르는 규칙(`no_key_provider`), 기능
    `disk-encryption` 자체 — `disk-encryption`
  - KEK가 없는 노드를 암호화 VM의 배치에서 거르기 — `disk-encryption`
  - 기본 규칙 `default-key-provider-unreachable`을 까는 일 — `alert-defaults`, 규칙과 알림의 공통 동작 — `alert-rules`·`alerts`
  - 기본 공급자가 있는지 보는 점검 — `security-baseline`
  - 암호화 백업의 복원 — `backup-restore`, 저장소의 복구 키 — `backup-stores`
  - 클러스터 상태를 되돌린 뒤 내장 공급자의 암호화 디스크 수를 알리는 일 — `cluster-restore`
  - 이력과 변경 구독의 공통 규칙 — `config-history`·`watch-stream`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 회전이 도중에 실패하면 새 KEK로 감싼 볼륨이 남는데 새 복구 키는 나오지 않는다. 지금 동작 — 회전은 시작할 때 읽은 목록의 revision으로
    기록을 하나씩 고친다. 그사이 볼륨·VM의 상태가 바뀌면(상태 쓰기도 revision을 올린다) 412 `revision_mismatch`로 끝나고 되돌리지 않는다.
    내장 공급자면 새 KEK는 회전을 맡은 노드의 파일에만 있고 복구 키는 답에 실리지 않는다. 공급자의 `kek_id`는 옛것이라 다른 노드는 새 KEK를
    받아 두지 않고, 그 노드에서는 이미 다시 감싼 디스크를 열지 못한다. 다시 회전하면 풀릴 수 있지만, 그 전에 회전을 맡은 노드의 디스크를
    잃으면 다시 감싼 볼륨의 KEK가 어디에도 없다. 의심하는 까닭 — KMIP 갈래의 주석과 안내서는
    도중에 멈춰도 노드가 새 키를 받는다고 한다. 앵커 — `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider`,
    `crates/orbivisor-api/src/key_ring.rs::sync_once`, `crates/orbivisor-reconciler/src/resolve.rs::unwrap_key`.
  - 결함 의심: 회전 도중 만든 볼륨은 옛 KEK로 남을 수 있다. 지금 동작 — 볼륨 목록을 읽은 뒤 `kek_id`를 바꾸기 전에 만든 볼륨은 옛 KEK로 감싸이고
    다시 감싸지 않는다. 맞추기는 지금 KEK만 받으므로 그 뒤 합류한 노드와 다시 켠 KMIP 노드는 그 디스크를 열지 못할 수 있다(내장은 노드가
    키 디렉터리의 옛 KEK도 읽어, 갖고 있던 노드는 다시 켜도 연다). 의심하는 까닭 — 회전은 이 공급자를 쓰는 모든 볼륨을 다시 감싼다고 한다. 앵커 —
    `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider`, `crates/orbivisor-api/src/encryption.rs::fresh`.
  - 결함 의심: 같은 이름의 공급자가 감싼 남의 백업 기록이 회전을 막을 수 있다. 지금 동작 — 회전은 공급자를 이름으로만 견준다. 다른 클러스터의 백업
    저장소를 붙이면 담긴 VM 스펙의 `encryption`(그 클러스터의 공급자 이름과 `kek_id`)이 기록에 그대로 들어오고, 이름이 같으면(안내서의 예는
    `local`) 그 KEK를 찾지 못해 409 `kek_unavailable`로 끝난다. 같은 클러스터에서도 KMIP 공급자를 지우고 같은 이름으로 다시 만들면 옛 백업이 같은
    일을 일으킨다. 의심하는 까닭 — 이 클러스터의 키와 무관한 기록이고, 앞의 볼륨은 이미 다시
    감싼 뒤다. 앵커 — `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider`,
    `crates/orbivisor-api/src/tasks/store_tasks.rs::reconcile_backups`.
  - 결함 의심: KMIP 공급자를 지우면 그 KEK로 감싼 백업을 열 길이 없어진다. 지금 동작 — 지우기는 볼륨과 VM만 보고 백업 기록은 보지 않는다. KMS의
    주소·인증서와 키 식별자는 공급자 기록에만 있으므로, 복원을 맡은 노드의 메모리에 그 KEK가 없으면 KMS에 키가 남아 있어도 받지 못한다(KMIP
    KEK는 노드끼리 주지 않는다). `keys`는 서버만 채우므로 공급자를 다시 만들어도 이어지지 않는다.
    의심하는 까닭 — 옛 키를 남기는 까닭이 옛 백업이라고 안내서와 주석이 말한다. 앵커 —
    `crates/orbivisor-api/src/key_providers.rs::delete_key_provider`, `crates/orbivisor-api/src/key_ring.rs::kmip_config_for`.
  - 결함 의심: 마지막 공급자를 지워도 경보가 풀리지 않는 노드가 있다. 지금 동작 — 공급자가 하나도 없고 노드가 가진 KEK도 없으면 맞추기가 상태를
    쓰지 않고 끝나, 앞서 적은 `provider_errors`가 남는다. KMS에 닿지 못한 노드가 이 상태가 된다. 의심하는 까닭 — 경보는 이 칸만 본다. 앵커 —
    `crates/orbivisor-api/src/key_ring.rs::sync_once`, `crates/orbivisor-api/src/alerts/engine.rs::key_provider_findings`.
  - 결함 의심: 만들기가 KEK를 만든 뒤 실패하면 쓰이지 않는 KEK가 남거나 복구 키를 잃는다. 지금 동작 — 내장 공급자는 이름 겹침을 KEK 파일을 쓴
    뒤에야 알아 파일과 `ready_keks`의 항목이 남는다. 공급자를 만든 뒤 앞의 기본을 내려놓다가 실패하면 오류로 답해 복구 키가 나오지 않는다(회전으로
    새로 받을 수 있다). 앵커 — `crates/orbivisor-api/src/key_providers.rs::create_key_provider`.
  - 결함 의심: 같은 공급자를 동시에 두 번 회전하면 볼륨과 공급자의 KEK가 어긋날 수 있다. 지금 동작 — 회전을 하나로 묶는 잠금이 없다. 뒤 회전이
    앞 회전이 감싼 볼륨을 다시 감싼 뒤 앞 회전이 `kek_id`를 나중에 쓰면, 둘 다 200이고 볼륨은 뒤 회전의 KEK로 감싸였는데 공급자는 앞 회전의
    KEK를 가리킨다. 의심하는 까닭 — 마지막 쓰기가 공급자를 새로 읽은 revision으로 써서 앞선 읽기와의 경쟁을 잡지 못한다. 앵커 —
    `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider`.
  - 결함 의심: 받은 내장 KEK를 파일에 쓰지 못하면 아무 데도 알리지 않는다. 지금 동작 — 파일 쓰기에 실패하면 메모리에도 넣지 않는데, KEK를 찾는
    함수는 경고 로그만 남기고 KEK를 돌려주고 맞추기는 이를 성공으로 본다. 디스크가 찼거나 읽기 전용인 노드는 `ready_keks`에도
    `provider_errors`에도 나오지 않는다. 의심하는 까닭 — 상태와 경보는 KEK를 갖지 못한 노드를 알리려고 둔 것이다. 앵커 —
    `crates/orbivisor-api/src/key_ring.rs::store`, `crates/orbivisor-api/src/key_ring.rs::kek`, `crates/orbivisor-api/src/key_ring.rs::sync_once`.
  - 결함 의심: KMS 키 이름이 다시 쓰일 수 있다. 지금 동작 — 이름의 번호는 `keys`의 개수 더하기 1이다. 공급자를 지우고 같은 이름으로 다시 만들거나
    `Create` 뒤의 단계가 실패해 다시 시도하면 KMS에 이미 있는 이름을 또 보낸다. 의심하는 까닭 — 계획 103-4는 이름이 겹치지 않게 공급자 이름을
    더했다고 한다. 겹친 이름을 거절하는 KMS라면 502 `kms_error`가 되풀이된다(실제로 거절하는지는 확인하지 않았다). 앵커 —
    `crates/orbivisor-api/src/key_providers.rs::new_kmip_kek`.
  - 결함 의심: 요청 연결이 끊기면 회전이 도중에 멈춘다. 지금 동작 — 회전은 Task가 아니라 HTTP 핸들러 안에서 끝까지 돌고, 서버 라이브러리(hyper의
    HTTP/1)는 답을 보내기 전에 연결이 끊기면 핸들러를 버린다. 첫 의심과 같은 상태가 되고 감사 설명도 남지 않는다. 의심하는 까닭 — 여러 기록을
    고치는 동작인데 되돌리거나 이어서 할 길이 없다. 앵커 — `crates/orbivisor-api/src/key_providers.rs::rotate_key_provider`.
  - 결함 의심: 서버 이름으로 읽히지 않는 호스트가 설정 검사를 지난다. 지금 동작 — `https://kms.lab:5696`은 콜론이 둘이라 글 전체가 호스트가 되고
    연결할 때에야 틀린 것을 안다. 주소가 그것뿐이면 502 `kms_unreachable`이고, 뒤에 정상 주소가 있으면 틀린 주소를 담은 채 201이다. 의심하는
    까닭 — API 설명은 설정이 틀리면 400이라고 한다. 앵커 — `crates/orbivisor-api/src/kmip.rs::split_address`,
    `crates/orbivisor-api/src/kmip.rs::connect`.
