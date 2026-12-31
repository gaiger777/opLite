# host-trust

> 기준 main `1100a375` (2026-12-31) · 도메인 access · 계보 계획 105, 168, 170, 179 · 안내서 `docs/guide/security.md#호스트-신뢰tpm-원격-증명`

## Purpose

호스트 신뢰는 노드가 무엇으로 부팅했는지를 클러스터가 확인하는 기능이다. 리더가 노드마다 난수(challenge)를 내면 노드는 TPM이 서명한 답(quote)을
돌려주고, 리더는 그 답을 관리자가 승인한 TPM 키와 PCR 값에 견주어 노드마다 신뢰 판정을 정한다. 보안을 맡은 관리자가 판정을 보고 노드를 승인하거나
승인을 거두며, 강제 모드에서는 스케줄러가 신뢰되지 않은 노드를 VM을 켤 노드에서 뺀다. 이 거르기를 지나지 않는 켜기는 확인 메모에 적었다.

노드 승인에는 TPM 키 증명이 필요하다. 실행 파일 감시는 별도로 켜며 부팅 신뢰 판정이나 VM 배치를 직접 바꾸지 않는다.

## Requirements

### Requirement: PCR 선택은 0~23의 겹치지 않는 번호이고 빼면 지금 값을 둔다

API는 설정 `host_trust`의 `pcrs`가 비었거나 23보다 큰 번호나 겹친 번호를 담으면 400 `invalid_request`로 거절하고, `pcrs`를 빼면 저장된 선택(없으면
0~7)을 그대로 두어야 한다(SHALL).

#### Scenario: 맞지 않는 선택

- **WHEN** `PATCH /settings`로 `{"host_trust": {"mode": "audit", "pcrs": []}}`를, 이어서 `pcrs`를 `[24]`와 `[4, 4]`로 바꿔 보낸다
- **THEN** 셋 다 400 `invalid_request`다

#### Scenario: 모드만 바꾼다

- **GIVEN** 저장된 `host_trust`가 `{"mode": "off", "pcrs": [0, 7]}`이다
- **WHEN** `{"host_trust": {"mode": "audit"}}`를 보낸다
- **THEN** 200이고 `spec.host_trust`는 `{"mode": "audit", "pcrs": [0, 7]}`이다

#### Scenario: 정한 적이 없다

- **WHEN** 설정에 `host_trust`가 없다
- **THEN** 모드는 `off`이고 PCR은 0, 1, 2, 3, 4, 5, 6, 7이다

### Requirement: 위트니스가 아닌 모든 노드가 기능을 알려야 켠다

API는 `off`가 아닌 호스트 신뢰 모드를 켤 때 일반 노드의 `host-trust` 지원을 확인하고, 제조사 정책이나 실행 감시를 저장할 때 필요한 추가 기능은
위트니스를 포함한 모든 노드와 진행 중인 롤백의 대상 판까지 확인해 하나라도 지원하지 않으면 409 `feature_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 일반 노드 하나가 `host-trust`를 알리지 않는다
- **WHEN** 모드를 `audit`로 바꾼다
- **THEN** 409 `feature_unavailable`이고 메시지에 그 노드의 이름이 있다
- **AND** 같은 때 `{"mode": "off", "pcrs": [0, 7]}`은 200이다

#### Scenario: 위트니스만 알리지 않는다

- **GIVEN** 일반 노드는 모두 `host-trust`를 알리고 위트니스만 알리지 않는다
- **WHEN** 모드를 `audit`로 바꾼다
- **THEN** 이 규칙으로는 막지 않는다

#### Scenario: 제조사 정책을 저장한다

- **WHEN** `tpm_ca_pem`에 64 KiB 초과, CA 64개 초과, 개인 키나 CA가 아닌 인증서를 넣거나 CA 없이 `require_tpm_cert`를 참으로 한다
- **THEN** 400으로 거절한다
- **AND** CA를 생략하면 유지하고 빈 문자열로 지운다. 저장 뒤 남는 CA 또는 필수 정책이 있으면 `tpm-identity` 지원을 다시 확인한다

#### Scenario: 감시를 켜고 끈다

- **WHEN** `exec_watch_keys`에 소문자 16진수 40자리인 RPM 키 지문을 서로 다르게 1~16개 보낸다
- **THEN** 지원하는 클러스터에서는 모드가 `off`여도 감시를 켠다. 중복·형식 오류·개수 초과는 400이다
- **AND** 생략하면 유지하고 빈 배열로 감시를 끈다

#### Scenario: 추가 기능이 없는 위트니스

- **WHEN** 제조사 CA 정책 또는 비어 있지 않은 실행 감시 키 목록을 저장하려는데 위트니스가 각각 `tpm-identity` 또는 `exec-watch`를 알리지 않는다
- **THEN** 409 `feature_unavailable`이다

#### Scenario: 되돌릴 판에 제조사 정책이나 실행 감시 기능이 없다

- **GIVEN** 위트니스를 포함한 모든 노드가 `tpm-identity`와 `exec-watch`를 알리지만 롤백할 판은 둘 다 지원하지 않는다
- **WHEN** 유효한 제조사 CA를 추가하거나, 이와 별도로 `mode: off`에서 비어 있지 않은 유효한 `exec_watch_keys`를 저장한다
- **THEN** 두 요청 모두 409 `feature_unavailable`이다
- **AND** 제조사 정책과 실행 감시 설정 없이 일반 모드만 켤 때의 `host-trust` 검사는 위트니스를 제외한 노드의 공지로 판단한다

### Requirement: 신뢰되지 않은 노드에 VM이 돌면 강제로 바꾸지 않는다

API는 `mode`가 `enforce`이고 `force`가 참이 아닌 요청을 받았을 때 판정이 `trusted`가 아닌 노드(위트니스 빼고)에 `running`, `starting`, `migrating`인 VM이
있으면 400 `untrusted_nodes`로 거절하고 그 노드를 `details.nodes`에 담아야 한다(SHALL).

#### Scenario: 승인하지 않은 노드에 VM이 돈다

- **GIVEN** 판정이 아직 `unknown`인 `node1`에서 VM `web`이 돈다
- **WHEN** 모드를 `enforce`로 바꾼다
- **THEN** 400 `untrusted_nodes`이고 `details.nodes[0]`의 `name`은 `node1`, `reason`은 `unknown`으로 시작한다

#### Scenario: 그래도 강제한다

- **GIVEN** 같은 상태다
- **WHEN** `{"host_trust": {"mode": "enforce", "force": true}}`를 보낸다
- **THEN** 200이고 `web`은 그대로 돈다
- **AND** 감사 설명은 `settings host-trust mode=enforce pcrs=[…] tpm_cas=0 require_tpm_cert=false exec_watch_keys=[] (force)` 꼴이다

#### Scenario: 강제 중에 PCR만 바꾼다

- **GIVEN** 모드가 이미 `enforce`이고 신뢰되지 않은 노드에서 VM이 돈다
- **WHEN** `mode`는 `enforce` 그대로 두고 `pcrs`만 바꿔 `force` 없이 보낸다
- **THEN** 같은 검사를 다시 해 400 `untrusted_nodes`다

#### Scenario: 선언형으로 강제한다

- **GIVEN** 같은 상태다
- **WHEN** `host_trust.mode`가 `enforce`인 설정 문서를 적용한다
- **THEN** 적용은 모드와 PCR 전체, `tpm_ca_pem`, `require_tpm_cert`, `exec_watch_keys`를 모두 보내고 `force`를 싣지 않으므로 같은 400으로 거절된다

### Requirement: 리더는 10분마다 challenge를 내고 바뀐 신뢰 상태만 쓴다

리더는 모드가 `off`가 아니고 일반 노드 모두가 `host-trust`를 알리면 15초마다 일반 노드를 살펴 처음과 그 뒤 10분마다 32바이트 난수로 challenge를 내고, challenge·키 증명·판정 상태가 달라질 때만 `node-trust`에 변경 이력 없이 써야 한다(SHALL).

#### Scenario: 처음 켠다

- **GIVEN** 신뢰 기록이 없고 TPM 2.0으로 quote할 수 있다고 알린 노드가 있으며 모드가 `audit`다
- **WHEN** 리더가 노드를 돌아본다
- **THEN** 노드와 id·이름이 같은 `node-trust` 기록이 생기고 판정은 `unknown`, challenge의 `nonce`는 hex 64자다

#### Scenario: 10분이 지났다

- **WHEN** 마지막 challenge를 낸 지 10분이 된다
- **THEN** 앞과 다른 `nonce`로 새 challenge를 쓴다

#### Scenario: 꺼져 있다

- **GIVEN** 모드가 `off`다
- **WHEN** 마지막 challenge에서 한 시간쯤 지난다
- **THEN** 새 challenge도 판정도 쓰지 않는다

#### Scenario: 위트니스

- **WHEN** 클러스터에 위트니스가 있다
- **THEN** 위트니스에는 challenge를 내지 않는다

#### Scenario: 달라진 것이 없다

- **GIVEN** 판정이 `unapproved`이고 노드의 답이 그대로다
- **WHEN** 1분 뒤 리더가 다시 돌아본다
- **THEN** 아무것도 쓰지 않는다

#### Scenario: 승인과 겹친다

- **GIVEN** 리더가 기록을 읽은 뒤 관리자가 그 노드를 승인했다
- **WHEN** 리더가 판정을 쓴다
- **THEN** 읽은 리비전이 달라져 쓰지 않고 다음 차례에 다시 본다

### Requirement: 노드는 TPM에 닿는 길을 설정으로 정한다

노드는 `orbivisord.toml`의 `[attest] tcti`로 TPM에 닿되 그 값이 없으면 `device:/dev/tpmrm0`을 쓰고, 장치가 아닌 TCTI면 TPM 2.0이 있는 것으로 알려야
한다(SHALL).

#### Scenario: 설정이 없다

- **WHEN** 설정 파일에 `[attest]`가 없다
- **THEN** `device:/dev/tpmrm0`으로 닿는다

#### Scenario: 소프트웨어 TPM

- **WHEN** `tcti`가 `swtpm:port=2321`처럼 장치가 아니다
- **THEN** 노드의 보안 사실은 `tpm.present`가 참, `tpm.version`이 `2.0`이다

#### Scenario: 장치나 도구가 없다

- **GIVEN** TCTI가 장치를 가리킨다
- **WHEN** 그 장치가 없거나 `tpm2-tools` 명령 하나라도 없다
- **THEN** 노드의 보안 사실 `attest_ready`는 거짓이다

### Requirement: 증명 키는 TPM에 한 번 만들어 다시 쓴다

노드는 TPM의 영구 핸들 `0x81010002`에서 증명 키(AK, ECC P-256)의 공개 키를 읽고, 읽지 못할 때만 새로 만들어 그 핸들에 두어야 한다(SHALL).

#### Scenario: 처음 답한다

- **GIVEN** 핸들에 키가 없다
- **WHEN** 노드가 첫 quote를 만든다
- **THEN** EK를 만들고 그 아래에 AK를 만들어 AK만 핸들에 두고 PEM 공개 키를 얻는다

#### Scenario: 그 뒤

- **WHEN** 노드가 다시 키를 찾는다
- **THEN** 키를 만들지 않고 같은 공개 키를 읽는다

### Requirement: 노드는 새 challenge나 새 키 증명 요청에 답한다

노드는 모드가 `off`가 아니고 자기 신뢰 기록에 아직 답하지 않은 challenge가 있으면 그 `nonce`와 설정의 PCR 선택으로 quote를 만들어 노드 상태
`attestation`에 써야 하고, 같은 `nonce`에는 새 `credential`을 받았을 때만 다시 답해야 한다(SHALL).

#### Scenario: 새 challenge

- **GIVEN** 모드가 `audit`, PCR 선택이 `[0, 7]`이다
- **WHEN** 신뢰 기록에 새 `nonce`가 보인다
- **THEN** `attestation`에 그 `nonce`, AK 공개 키, 서명, PCR 0과 7의 값이 적히고 `attest_ready`는 참이다

#### Scenario: 다시 시작했다

- **GIVEN** 노드가 지금 `nonce`에 대한 답을 `attestation`에 이미 기록했고 새 `credential`이 없다
- **WHEN** `orbivisord`가 다시 시작한다
- **THEN** 새로 답하지 않고 다음 challenge를 기다린다

#### Scenario: quote를 만들지 못했다

- **WHEN** 키를 만들거나 quote하는 명령이 실패하거나(명령마다 20초까지), 키 읽기부터 모두 합쳐 60초 안에 끝나지 않는다
- **THEN** `attest_ready`가 거짓이 되고 약 60초(5초 회차 12번) 뒤에 다시 한다

#### Scenario: 꺼져 있다

- **GIVEN** 모드가 `off`이고 답하지 않은 challenge가 남아 있다
- **WHEN** 노드가 회차를 돈다
- **THEN** quote를 만들지 않는다

#### Scenario: 같은 난수에 키 증명 요청이 붙었다

- **WHEN** 리더가 같은 challenge에 새 `credential`을 보낸다
- **THEN** 노드는 TPM으로 이를 열고 `attestation.activation`에 답을 붙인다
- **AND** 열지 못해도 quote 자체는 보낼 수 있다

### Requirement: 리더는 quote를 만들 수 없는 노드와 답이 늦는 노드를 구분한다

리더는 노드가 TPM 없음, TPM 판이 `2.0`이 아님 또는 `attest_ready` 거짓을 알리면 곧바로 `unavailable`로 정하고, 그 밖에 답이 없으면 challenge 뒤 2분과 직전 `trusted` 판정 뒤 15분의 유예가 모두 끝난 뒤 `unknown`으로 바꿔야 한다(SHALL).

#### Scenario: 까닭마다

- **WHEN** 노드가 TPM 없음, TPM 1.2, TPM 2.0이지만 `attest_ready` 거짓을 알린다
- **THEN** 까닭은 차례로 `the node has no TPM`, `the node's TPM is not a TPM 2.0`, `the node cannot make TPM quotes (no attestation key)`이다

#### Scenario: 모르는 것은 막지 않는다

- **WHEN** 노드가 보안 사실을 알리지 않았거나, TPM은 있는데 판을 알리지 않았고 `attest_ready`가 거짓이 아니다
- **THEN** `unavailable`이 아니라 최신 challenge의 답으로 판정한다

#### Scenario: 아직 기다린다

- **WHEN** challenge를 낸 지 1분이 지났고 답이 없다
- **THEN** 앞 판정이 그대로다

#### Scenario: 답이 오지 않는다

- **GIVEN** 앞 판정이 `trusted`가 아니다
- **WHEN** 2분이 지난다
- **THEN** `unknown`이고 까닭은 `no quote for the latest challenge`다

#### Scenario: 신뢰된 노드가 답하지 않는다

- **GIVEN** 승인으로 `trusted`가 된 노드가 10분 뒤의 새 challenge에 답하지 않는다
- **WHEN** 승인한 때부터 13분과 16분에 리더가 돌아본다
- **THEN** 13분에는 `trusted` 그대로이고 16분에는 `unknown`이다

### Requirement: 맞지 않는 quote는 untrusted다

리더는 `unavailable`이 아닌 노드가 최신 challenge에 답한 quote의 꼴, 서명, 난수, PCR 선택, PCR 값 가운데 하나라도 맞지 않으면 승인이 있든 없든 판정을
`untrusted`로 정해야 한다(SHALL).

#### Scenario: 서명이 틀렸다

- **WHEN** quote의 서명이 노드가 알린 AK로 검증되지 않는다
- **THEN** `untrusted`이고 까닭은 `the quote signature does not verify with the AK`다

#### Scenario: 서명한 난수가 다르다

- **GIVEN** 노드가 알린 `nonce` 칸은 최신 challenge와 같다
- **WHEN** 서명된 quote 속의 난수가 옛것이다
- **THEN** `untrusted`이고 까닭은 `the quote does not answer the latest challenge`다

#### Scenario: PCR 선택이 정책과 다르다

- **GIVEN** 정책의 선택이 0~8이다
- **WHEN** quote가 0~7만 담는다
- **THEN** `untrusted`이고 까닭에 `the policy wants [0, 1, 2, 3, 4, 5, 6, 7, 8]`이 있다

#### Scenario: 알린 값이 서명과 다르다

- **WHEN** 노드가 알린 PCR 값의 다이제스트가 서명된 다이제스트와 다르다
- **THEN** `untrusted`이고 까닭은 `the reported PCR values do not match the quote digest`다

#### Scenario: 꼴이 틀렸다

- **WHEN** quote가 base64가 아니거나, 풀리지 않는 구조이거나, AK 공개 키를 읽을 수 없다
- **THEN** `untrusted`이고 까닭은 차례로 `the quote is not base64`, `malformed quote`로 시작하는 글, AK 공개 키가 잘못됐다는 글이다

### Requirement: 맞는 quote는 승인한 키와 PCR 값에 견준다

리더는 quote가 맞으면 승인이 없을 때 `unapproved`, 승인한 AK와 다르거나 정책의 PCR 가운데 승인한 값과 다르거나 승인에 없는 것이 있을 때 `untrusted`,
모두 같아도 승인한 키의 증명이 없는 채로 24시간이 지났으면 `untrusted`, 그 외에는 `trusted`로 판정해야 한다(SHALL).

#### Scenario: 승인 전

- **WHEN** 승인이 없는 노드가 맞는 quote로 답한다
- **THEN** `unapproved`이고 까닭은 `the node is not approved`다

#### Scenario: PCR이 바뀌었다

- **GIVEN** 노드가 승인됐다
- **WHEN** PCR 4의 값만 다른 맞는 quote로 답한다
- **THEN** `untrusted`이고 `changed_pcrs`는 `[4]`, 까닭은 `PCR 4 changed since approval`이다
- **AND** 그 뒤 승인한 값으로 돌아온 quote를 내면 다시 `trusted`다

#### Scenario: TPM 키가 바뀌었다

- **WHEN** 다른 AK로 서명하고 PCR 값은 승인한 것과 같은 quote로 답한다
- **THEN** `untrusted`이고 까닭은 `TPM key changed`다

#### Scenario: 키 증명 도입 전에 승인한 노드

- **WHEN** 키를 증명하지 못한 시점 `unproven_since`에서 24시간 뒤에 승인한 키와 PCR에 맞는 quote가 온다
- **THEN** `trusted`에서 `untrusted`로 바뀌고 키가 증명되지 않았다는 까닭을 보인다
- **AND** 승인 당시 EK가 없으면 AK만 일치해도 키 증명을 인정한다

### Requirement: 노드의 신뢰 뷰는 판정과 PCR 비교 표를 준다

API는 `GET /nodes/{key}/trust`에 노드의 `node`(이름), `id`, `mode`, `verdict`, `reason`, `checked_at`, `last_quote_at`, `changed_pcrs`, 노드가 알린 AK의
`ak_fingerprint`와 승인 `approved`(`ak_fingerprint`, `approved_at`, `approved_by`), 정책·승인·노드가 알린 PCR 번호마다의 승인 값과 지금 값을 담아 답해야
한다(SHALL).

#### Scenario: PCR이 바뀐 노드

- **GIVEN** PCR 4가 바뀌어 `untrusted`인 `node1`이 있다
- **WHEN** `GET /nodes/node1/trust`를 부른다
- **THEN** 200이고 `pcrs`의 4번 줄은 `approved`와 `current`가 다르고 `changed`가 참이며 3번 줄은 거짓이다

#### Scenario: 아직 확인한 적이 없다

- **WHEN** 신뢰 기록이 없는 노드를 조회한다
- **THEN** 200이고 `verdict`는 `unknown`이며 `approved`는 없다

#### Scenario: 없는 노드

- **WHEN** 지운 노드를 조회한다
- **THEN** 404다

### Requirement: 신뢰 목록은 볼 수 있는 노드만 준다

API는 `GET /node-trust`에 클러스터의 `mode`와, 요청한 사용자가 볼 수 있고 위트니스가 아닌 노드의 신뢰 뷰를 이름 순으로 담아 답해야 한다(SHALL).

#### Scenario: 목록

- **GIVEN** 모드가 `audit`이고 `node1`이 `untrusted`다
- **WHEN** 관리자가 `GET /node-trust`를 부른다
- **THEN** 200이고 `mode`는 `audit`, `items[0].verdict`는 `untrusted`다

#### Scenario: 위트니스

- **WHEN** 클러스터에 위트니스가 있다
- **THEN** `items`에 위트니스가 없다

### Requirement: 승인과 승인 취소는 루트의 클러스터 관리자만 한다

API는 `POST /nodes/{key}/trust/approve`와 `DELETE /nodes/{key}/trust/approve`를 루트에 `cluster.admin`이 없는 사용자에게 403으로 거절하고, 신뢰 뷰
읽기에는 그 권한을 요구하지 않아야 한다(SHALL).

#### Scenario: 운영자

- **GIVEN** 역할이 `operator`인 사용자가 있다
- **WHEN** `node1`을 승인하고, 승인을 거두고, 신뢰 뷰를 읽는다
- **THEN** 앞의 둘은 403이고 읽기는 200이다

### Requirement: 승인은 노드 이름과 최신 challenge에 맞는 quote를 요구한다

API는 승인 요청의 `confirm`이 노드 이름과 다르면 400 `confirm_mismatch`로, 마지막 challenge 발급 후 12분을 넘겼거나 올바른 답이 없으면 409
`no_fresh_quote`로 거절해야 한다(SHALL).

#### Scenario: 이름이 다르다

- **WHEN** `node1`에 `{"confirm": "node2"}`를 보낸다
- **THEN** 400 `confirm_mismatch`다

#### Scenario: 아직 답하지 않았다

- **GIVEN** 리더가 challenge를 냈고 노드가 답하지 않았다
- **WHEN** `{"confirm": "node1"}`을 보낸다
- **THEN** 409 `no_fresh_quote`이고 승인은 생기지 않는다

#### Scenario: 답이 맞지 않는다

- **WHEN** 노드의 답이 서명이나 PCR 선택에서 어긋난다
- **THEN** 409 `no_fresh_quote`이고 메시지에 어긋난 까닭이 있다

#### Scenario: 그사이 신뢰 기록이 바뀌었다

- **GIVEN** 승인이나 승인 취소가 신뢰 기록을 읽은 뒤 리더가 그 기록을 썼다
- **WHEN** API가 승인이나 승인 취소를 저장한다
- **THEN** 412 `revision_mismatch`이고 승인은 바뀌지 않는다

#### Scenario: 마지막 challenge가 오래됐다

- **WHEN** 13분 전 발급한 challenge에 맞는 답으로 노드를 승인한다
- **THEN** 난수와 서명이 맞아도 409 `no_fresh_quote`다

### Requirement: 승인과 취소 직후 신뢰 판정을 갱신한다

API는 승인 때 AK 공개 키·EK 지문·PCR 기준값 및 승인자·시각을 저장하고 취소 때 그 기준을 지우며, 곧바로 판정을 갱신해 승인에는 200과 신뢰 뷰로, 취소에는 204로 답해야 한다(SHALL).

#### Scenario: 첫 승인

- **GIVEN** `node1`은 `unapproved`이고 키 증명과 제조사 확인을 마쳤다
- **WHEN** 관리자 `admin`이 승인한다
- **THEN** 200이고 `verdict`는 `trusted`, `approved.approved_by`는 `admin`이며 `approved.ak_fingerprint`는 `ak_fingerprint`와 같다
- **AND** `pcrs`의 모든 줄에서 `changed`가 거짓이다
- **AND** 감사 설명은 `node trust approve node1 ak=<지문> ek=<지문> tpm=verified pcrs=[0,1,2,3,4,5,6,7]`이다

#### Scenario: 다시 승인

- **GIVEN** 펌웨어를 바꿔 `untrusted`가 된 노드가 있다
- **WHEN** 관리자가 다시 승인한다
- **THEN** 새 값이 앞 기준을 대신하고 `trusted`가 된다

#### Scenario: 신뢰된 노드

- **GIVEN** `node1`이 `trusted`다
- **WHEN** 승인을 거둔다
- **THEN** 204이고 판정은 곧바로 `unapproved`이며 승인 기록이 없다
- **AND** 감사 설명은 `node trust revoke node1`이다

#### Scenario: 새 challenge에 아직 답하지 않았다

- **GIVEN** 판정한 지 15분이 안 된 `trusted` 노드가 최신 challenge에 답하지 않았다
- **WHEN** 승인을 거둔다
- **THEN** 노드의 답을 기다리지 않고 `unapproved`가 된다

#### Scenario: 승인이 없다

- **WHEN** 승인이 없는 노드의 승인을 거둔다
- **THEN** 204이고 바뀌는 것이 없다

### Requirement: 강제 모드의 스케줄러는 신뢰되지 않은 노드를 켤 노드에서 뺀다

스케줄러는 모드가 `enforce`면 VM을 켜진 채 만들거나 켤 때 판정이 `trusted`가 아닌 노드(위트니스 빼고)를 켤 노드에서 빼고, 이미 그 노드에서 도는 VM은 그대로
두어야 한다(SHALL).

#### Scenario: 노드를 정하지 않고 켜진 채 만든다

- **GIVEN** 모드가 `enforce`이고 하나뿐인 `node1`이 `unknown`이다
- **WHEN** `power`가 `running`인 VM을 만든다
- **THEN** 409 `no_node`이고 `details.nodes.node1`은 `node "node1" is not trusted: unknown`으로 시작하고 `node_untrusted`를 담는다
- **AND** 꺼진 VM은 201로 만들어진다

#### Scenario: 노드를 정하고 켜진 채 만든다

- **GIVEN** 같은 상태다
- **WHEN** `node`를 `node1`로 주어 켜진 VM을 만든다
- **THEN** 409 `no_node`이고 메시지에 `node_untrusted`가 있다

#### Scenario: 승인한 뒤

- **WHEN** `node1`을 승인하고 같은 두 VM을 만든다
- **THEN** 둘 다 201이다

#### Scenario: 감사 모드

- **GIVEN** 모드가 `audit`이고 `node1`의 승인이 없다
- **WHEN** 켜진 VM을 만든다
- **THEN** 201이다

#### Scenario: 고정된 노드에서 켠다

- **GIVEN** 모드가 `enforce`이고 꺼진 VM이 신뢰되지 않은 노드에 고정돼 있다
- **WHEN** VM을 켠다
- **THEN** 받을 수 있는 다른 노드가 있으면 그 노드에서 켠다
- **AND** 없으면 409 `no_capacity`이고 메시지는 신뢰되지 않은 까닭이다

#### Scenario: 고치기로 켠다

- **GIVEN** 같은 상태다
- **WHEN** VM을 고치는 요청으로 `power`를 `running`으로 바꾼다
- **THEN** 다른 노드를 찾지 않고 409 `no_node`다

#### Scenario: 이미 도는 VM을 고친다

- **GIVEN** VM이 돌고 있는 노드가 신뢰를 잃었다
- **WHEN** 노드와 `power`를 그대로 두고 VM을 고친다
- **THEN** 이 까닭으로는 막지 않는다

#### Scenario: 보통 복원 뒤 켠다

- **GIVEN** 모드가 `enforce`이고 보통 복원이 VM을 꺼진 채, 노드 없이 만들었다
- **WHEN** 사용자나 복구 시험이 그 VM을 켠다
- **THEN** 신뢰되지 않은 노드는 고르지 않고, 켤 노드가 없으면 409 `no_node`다

### Requirement: 강제 모드의 거르기는 옮기기, 복구, DPM, 배포, 받기에도 걸린다

스케줄러는 모드가 `enforce`면 신뢰되지 않은 노드를 라이브 마이그레이션, 꺼서 옮기기, HA 복구와 되돌아가기, 노드 비우기, 최적 배치, DPM의 비우기 판단, 복제와
템플릿 배포 뒤 켜기, 다른 클러스터에서 받기의 대상에서도 빼야 한다(SHALL).

#### Scenario: 신뢰되지 않은 노드로 옮긴다

- **WHEN** 도는 VM을 신뢰되지 않은 노드로 라이브 마이그레이션한다
- **THEN** 앞선 다른 검사에 걸리지 않으면 409 `no_capacity`이고 메시지에 `node_untrusted`가 있다

#### Scenario: HA 복구

- **GIVEN** HA VM이 돌던 노드가 죽었다
- **WHEN** 리더가 옮겨 켤 노드를 고른다
- **THEN** 신뢰되지 않은 노드는 고르지 않는다

#### Scenario: 꺼진 VM을 옮긴다

- **WHEN** 꺼진 VM을 신뢰되지 않은 노드로 꺼서 옮기기 한다
- **THEN** 앞선 다른 검사에 걸리지 않으면 409 `no_capacity`다

#### Scenario: DPM

- **GIVEN** 끌 후보 노드의 VM을 받을 수 있는 다른 노드가 모두 신뢰되지 않았다
- **WHEN** DPM이 그 노드를 비우고 끌 수 있는지 셈한다
- **THEN** 앞선 다른 검사(HA 판정이 모자라면 `ha_readiness`)에 걸리지 않으면 까닭 `unmovable_vm`으로 끄지 않는다

#### Scenario: 켜 달라고 한 배포

- **WHEN** 켜 달라고 한 복제나 템플릿 배포의 노드가 신뢰되지 않았거나, 노드를 정하지 않았는데 받을 노드가 없다
- **THEN** VM은 꺼진 채 만들어지고 작업의 경고에 그 까닭과 나중에 켜라는 글이 남는다

#### Scenario: 다른 클러스터에서 받는다

- **WHEN** 다른 클러스터의 VM을 켜진 채로든 꺼진 채로든 받는다
- **THEN** 켜질 VM으로 셈해 신뢰되지 않은 노드는 고르지 않는다

### Requirement: 신뢰되지 않은 노드와 승인 전 노드는 경보를 울린다

리더는 모드가 `off`가 아니면 위트니스가 아닌 노드의 판정이 `untrusted`일 때 조건 `node_untrusted`를, `unapproved`일 때 조건 `node_trust_unapproved`를 그
노드에 대해 울리고, 판정이 바뀌면 풀어야 한다(SHALL).

#### Scenario: PCR이 바뀐 노드

- **GIVEN** 조건이 `node_untrusted`인 규칙이 있다
- **WHEN** `node1`의 판정이 `untrusted`가 된다
- **THEN** 알림이 가고 글에 판정 까닭과 `orbivisorctl node trust approve node1`이 있다
- **AND** 판정이 `trusted`가 되면 풀리기 시작한다

#### Scenario: 승인 전 노드

- **WHEN** 판정이 `unapproved`다
- **THEN** `node_trust_unapproved`만 울리고 `node_untrusted`는 울리지 않는다

#### Scenario: 답하지 못하는 노드

- **WHEN** 판정이 `unknown`이거나 `unavailable`이다
- **THEN** 두 조건 모두 울리지 않고, `untrusted`였다가 `unknown`이 되면 `node_untrusted`가 풀린다

#### Scenario: 꺼져 있다

- **WHEN** 모드가 `off`다
- **THEN** 남은 판정이 무엇이든 두 조건 모두 거짓이다

### Requirement: 호스트 신뢰와 실행 파일 경보는 각각의 기능을 모든 노드가 알려야 쓴다

API는 위트니스를 넣어 `host-trust`를 알리지 않은 노드가 하나라도 있으면 두 조건을 쓰는 경보 규칙을 409 `cluster_upgrading`으로 거절하고, 리더는 위트니스까지 모든
노드가 알린 뒤에 기본 규칙 `default-node-untrusted`(critical)와 `default-node-trust-unapproved`(warning)를 깔고, 실행 파일 경보 두 조건에는 같은 방식으로 `exec-watch` 지원을 요구해야 한다(SHALL).

#### Scenario: 섞인 판

- **GIVEN** 옛 판 노드가 남아 있다
- **WHEN** 새 노드에 조건 `node_untrusted`인 규칙을 만들어 달라고 한다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 위트니스만 옛 판이다

- **GIVEN** 일반 노드는 모두 `host-trust`를 알리고 위트니스만 알리지 않는다
- **WHEN** 조건 `node_untrusted`인 규칙을 만든다
- **THEN** 모드는 켤 수 있어도 규칙은 409 `cluster_upgrading`이다

#### Scenario: 마지막 노드가 올라왔다

- **GIVEN** 다른 기본 규칙은 이미 깔렸고 한 노드만 `host-trust`를 알리지 않았다
- **WHEN** 그 노드가 `host-trust`를 알린다
- **THEN** 두 기본 규칙이 더 깔린다

#### Scenario: 미승인 실행 파일 또는 감시 중단

- **WHEN** 감시 키가 있고 미확인 파일이 있거나 노드가 `blocked`·`error`·`off`를 알린다
- **THEN** `node_unknown_executable`의 기본 규칙은 300초 지속 뒤 warning으로 알린다
- **AND** 미확인 파일 없이 `unsupported`인 것만으로는 울리지 않는다

#### Scenario: 실행 기록 검사 실패

- **WHEN** 리더의 실행 기록 검사가 `mismatch` 또는 `unanswered`다
- **THEN** `node_exec_log_tampered`의 기본 규칙은 대기 없이 critical로 알린다

### Requirement: CLI는 신뢰 판정을 표와 목록 열로 보인다

CLI는 `node trust <NODE>`로 판정, 까닭, 시각, TPM 키 지문, 승인과 PCR 비교 표를 찍고, 모드가 `off`가 아니면 `node list` 끝에 `TRUST` 열을 더해야
한다(SHALL).

#### Scenario: 바뀐 노드

- **WHEN** PCR 4가 바뀐 노드에 `orbivisorctl node trust`를 실행한다
- **THEN** `verdict:     untrusted`와 까닭 줄이 나오고, 표의 4번 줄은 `CHANGED`가 `yes`다

#### Scenario: 꺼져 있거나 읽지 못한다

- **WHEN** 모드가 `off`이거나 `GET /node-trust`가 실패한 채 `node list`를 실행한다
- **THEN** `TRUST` 열이 없고 나머지 목록은 그대로다

### Requirement: CLI 승인은 노드 이름을 다시 받는다

CLI는 `node trust approve`에 `--yes`가 없으면 터미널에서 노드 이름을 다시 치게 해 같을 때만 승인하고, 터미널이 아니면 승인하지 않고 끝내야 한다(SHALL).

#### Scenario: 이름을 친다

- **WHEN** `orbivisorctl node trust approve svc02`를 실행하고 `svc02`를 친다
- **THEN** 승인을 보내고 새 신뢰 뷰를 찍는다
- **AND** 다른 글을 치면 `cancelled`로 끝난다

#### Scenario: 스크립트

- **WHEN** 표준 입력이 터미널이 아닌 채 `--yes` 없이 실행한다
- **THEN** 승인을 보내지 않고 `--yes`를 주라는 오류로 끝난다

#### Scenario: 승인을 거둔다

- **WHEN** `orbivisorctl node trust revoke svc02`를 실행한다
- **THEN** 묻지 않고 거둔 뒤 `node svc02: trust approval revoked`를 찍는다

#### Scenario: 제조사 미확인 TPM을 수락한다

- **WHEN** `node trust approve`에 `--yes`만 준다
- **THEN** 이름 확인만 건너뛴다. 제조사 미확인 TPM을 받아들이려면 `--accept-unverified-tpm`도 줘야 한다

### Requirement: CLI로 모드와 PCR을 바꾼다

CLI는 `settings host-trust --mode <off|audit|enforce>`를 받아 준 것만 `PATCH /settings`의 `host_trust`에 담아 보내야 한다(SHALL).

#### Scenario: 모드만 준다

- **WHEN** `--mode audit`만 준다
- **THEN** 본문은 `{"host_trust": {"mode": "audit"}}`이고, 끝나면 모드와 적용된 PCR, 다음에 할 일(노드 승인)을 찍는다

#### Scenario: 강제한다

- **WHEN** `--mode enforce --pcrs 0,7,8 --force`를 준다
- **THEN** 본문은 `{"host_trust": {"mode": "enforce", "pcrs": [0, 7, 8], "force": true}}`다

#### Scenario: 제조사와 실행 감시 설정

- **WHEN** `--tpm-ca`와 `--require-tpm-cert true`, `--exec-watch-keys`를 함께 준다
- **THEN** CA 파일 내용과 필수 여부, 키 목록을 보낸다
- **AND** `--clear-tpm-ca`와 `--no-exec-watch`는 각각 빈 문자열과 빈 배열을 보낸다

### Requirement: 웹은 관리자에게만 승인 단추를 보이고 노드 이름을 다시 받는다

웹 화면은 노드 보안 탭의 호스트 신뢰 카드에 판정과 PCR 비교를 보이되 승인·다시 승인·거두기 단추는 `cluster.admin`이 있는 사용자에게만 보이고, 승인은 노드
이름을 쳐야 보내게 해야 한다(SHALL).

#### Scenario: 조회만 하는 사용자

- **GIVEN** 역할이 `viewer`인 사용자가 카드를 연다
- **WHEN** 노드의 판정이 `untrusted`다
- **THEN** 판정은 보이고 승인과 거두기 단추는 없다

#### Scenario: 승인한다

- **WHEN** 관리자가 승인 대화상자를 연다
- **THEN** TPM 키 지문이 보이고, 노드 이름을 치기 전에는 승인 단추를 누를 수 없다
- **AND** 서버가 409 `no_fresh_quote`로 답하면 대화상자에 까닭이 나온다

#### Scenario: 꺼져 있다

- **WHEN** 모드가 `off`다
- **THEN** 카드는 판정, 승인 정보, 승인 단추 대신 꺼져 있다는 글을 보이고, 설정으로 가는 링크는 `cluster.admin`이 있는 사용자에게만 보인다
- **AND** "PCR 비교" 단추는 그대로 보인다

#### Scenario: 제조사를 확인하지 못했다

- **WHEN** 키가 증명됐으나 제조사를 확인하지 못한 노드의 이름을 친다
- **THEN** 미확인 TPM을 받아들인다는 항목을 추가로 선택해야 승인을 보낼 수 있다

### Requirement: 웹 신뢰 카드는 모드와 상관없이 노드의 무결성 사실을 보인다

웹 화면은 위트니스가 아니고 `host-trust`를 알리는 노드의 보안 탭에 호스트 신뢰 카드를 두고, 모드와 상관없이 그 노드가 알린 TPM, 측정 부팅, IMA, 커널 lockdown,
모듈 서명 강제 사실을 한 줄로 보여야 한다(SHALL).

#### Scenario: 사실을 모두 알린 노드

- **GIVEN** 노드가 TPM 2.0, 측정 부팅 참, IMA `measure`, 커널 lockdown `integrity`, 모듈 서명 강제 거짓을 알린다
- **WHEN** 카드를 연다
- **THEN** TPM은 `2.0`, 측정 부팅은 `예`, IMA는 `측정`, 커널 lockdown은 `integrity`, 모듈 서명 강제는 `아니요`로 보인다

#### Scenario: 알리지 않은 사실

- **WHEN** 노드가 일부 사실을 알리지 않았다
- **THEN** 그 항목은 빠지고, 하나도 알리지 않았으면 줄이 없다
- **AND** TPM이 없다고 알렸으면 `아니요`, TPM은 있는데 판을 모르면 `?`로 보인다

#### Scenario: 꺼져 있거나 뷰를 읽지 못했다

- **WHEN** 모드가 `off`이거나 `GET /nodes/{key}/trust`가 실패한다
- **THEN** 판정 자리에는 꺼져 있다거나 읽지 못했다는 글이 나오고 무결성 사실은 그대로 보인다

#### Scenario: 컨테이너를 켤 수 없는 까닭

- **WHEN** 노드가 `status.containers.reason`에 `crun is not installed`를, `isolation.reason`에 KVM이 없다는 글을 알린다
- **THEN** 카드에는 crun 1.8 이상이 필요하다는 일반 격리 안내와 강한 격리의 하드웨어 가상화 안내가 따로 보인다
- **AND** 두 까닭은 각각 값이 있을 때만 표시하며 `containers`의 만들기 화면과 같은 방식으로 번역한다

#### Scenario: 카드가 보이는 노드

- **WHEN** 위트니스가 아닌 노드가 `host-trust`를 알린다
- **THEN** 다른 노드가 알리지 않아도 그 노드의 보안 탭에 카드가 있고, 위트니스나 알리지 않은 노드에는 없다

### Requirement: 웹 설정 카드는 서버와 같은 규칙으로 모드를 바꾼다

웹 화면은 설정의 호스트 신뢰 카드에서 PCR 입력을 서버와 같은 규칙으로 먼저 검사하고, 저장이 400 `untrusted_nodes`로 거절되면 노드와 까닭을 보이고 확인을 받은
뒤에만 `force`를 붙여 다시 보내야 한다(SHALL).

#### Scenario: 겹친 번호

- **WHEN** PCR에 `0, 4, 4`를 친다
- **THEN** 겹쳤다는 오류가 나오고 저장을 보내지 않는다

#### Scenario: 신뢰되지 않은 노드가 있다

- **GIVEN** `node-b`가 `unapproved`이고 VM이 돈다
- **WHEN** 강제로 바꿔 저장한다
- **THEN** 대화상자에 `node-b: unapproved`가 나오고, 확인하면 같은 본문에 `force: true`를 더해 보낸다

#### Scenario: 꺼진 모드에서 감시를 켠다

- **WHEN** 모드가 `off`인 채로 RPM 키를 골라 저장한다
- **THEN** 모드를 바꾸지 않고 `exec_watch_keys`에 선택한 지문을 보낸다

### Requirement: 웹 노드 목록은 호스트 신뢰가 켜져 있을 때만 판정 열을 보인다

웹 화면은 위트니스가 아닌 모든 노드가 `host-trust`를 알리고 모드가 `off`가 아닐 때만 노드 목록에 노드마다의 판정 칩 열을 보여야 한다(SHALL).

#### Scenario: 켜져 있다

- **GIVEN** 모드가 `audit`이고 `node-b`가 `untrusted`다
- **WHEN** 노드 목록을 연다
- **THEN** 호스트 신뢰 열에 판정 칩이 있고 `node-b`의 칩 풍선에 까닭이 나온다

#### Scenario: 꺼져 있다

- **WHEN** 모드가 `off`다
- **THEN** 그 열이 없다

### Requirement: 승인하려면 키를 증명하고 제조사를 확인하거나 미확인을 명시적으로 수락한다

API는 모든 노드가 `tpm-identity`를 지원하고 다른 승인에 쓰이지 않은 EK에 대해 AK가 같은 TPM에 있음을 확인한 뒤, 제조사 검증 또는 정책상 허용된 명시적 수락을 거쳐야 승인해야 한다(SHALL).

#### Scenario: 같은 TPM의 키를 증명한다

- **WHEN** 노드가 quote의 AK와 일치하는 제한된 P-256 서명 키와 P-256 EK를 보내고 리더의 `credential`을 열어 답한다
- **THEN** 리더가 그 쌍을 `proven`으로 기록하고 신뢰 뷰에 `key_proven` 참과 `ek_fingerprint`를 보인다

#### Scenario: 증명이 없거나 다른 승인과 겹친다

- **WHEN** 키를 증명하지 않은 노드에 `accept_unverified_tpm: true`를 주거나 다른 승인 노드의 EK를 쓴다
- **THEN** 앞은 409 `key_not_proven`, 뒤는 409 `tpm_in_use`다
- **AND** 위트니스를 포함해 기능을 모르는 노드가 있으면 키 검사 전에 409 `feature_unavailable`이다

#### Scenario: 제조사를 확인한다

- **WHEN** 현재 유효한 EK 인증서가 증명한 EK에 맞고 설정한 CA로 이어진다
- **THEN** `tpm_verified`가 참이고 추가 수락 없이 승인할 수 있다

#### Scenario: 인증서를 확인하지 못한다

- **WHEN** 신뢰 뷰에 `tpm_unverified_reason`이 있는 증명된 키를 승인한다
- **THEN** 기본은 409 `tpm_unverified`이고 `accept_unverified_tpm: true`면 200으로 승인해 감사 설명에 `tpm=unverified(accepted)`를 남긴다
- **AND** `require_tpm_cert`가 참이면 명시적으로 수락해도 409 `tpm_cert_required`다

### Requirement: 노드는 신뢰한 RPM과 승인한 해시 밖의 실행 파일을 보고한다

노드는 실행 감시가 켜지면 IMA 기록과 실행 중인 파일의 SHA-256을 신뢰한 RPM의 파일 및 승인 목록에 견주고, 미확인 파일의 실행을 막지 않고 보고해야 한다(SHALL).

#### Scenario: 감시를 켤 수 없다

- **WHEN** 키 설정이 없거나, RPM·IMA를 지원하지 않거나, 별도 IMA 정책이 있거나, 설정한 키를 하나도 신뢰할 수 없다
- **THEN** 각각 `off`, `unsupported`, `blocked`, `error`를 보고한다. 기존 정책은 덮어쓰지 않는다

#### Scenario: 목록이 길다

- **WHEN** 미확인 파일이 101개다
- **THEN** `unknown_total`에는 101을 쓰고 폴더별로 돌아가며 한 개씩 최대 100개를 담는다. 같은 폴더 안에서는 최초 관측 시각과 경로 순이다

#### Scenario: 임시 폴더의 파일이 대부분이다

- **WHEN** `/tmp`에 하위 폴더마다 하나씩 300개, `/home/admin/app/bin`에 150개, 다른 세 묶음에 하나씩 있다
- **THEN** 많은 묶음부터 하위로 나누되 전체가 20묶음을 넘게 되는 분할은 하지 않는다. 묶음은 수 내림차순, 동수는 경로순이다
- **AND** `folders`는 각각의 수를 담고 `unknown`은 앞 두 곳에서 49개와 48개, 다른 세 곳에서 한 개씩 담는다. 전체는 453개다

#### Scenario: 패키지가 바뀐다

- **WHEN** 업데이트 전에 실행된 패키지의 파일이 기록에 남았다
- **THEN** 저장한 서명 헤더로 예전 파일도 확인하고 재시작 때 근거를 다시 검증한다

### Requirement: 루트 관리자는 노드별 실행 파일을 해시로 승인하고 거둔다

API는 루트의 `cluster.admin`에게만 `POST /nodes/{key}/trust/files`와 `DELETE /nodes/{key}/trust/files/{sha256}`을 허용하며 TPM 승인과 별도로 노드마다 고유한 SHA-256을 4096개까지 저장해야 한다(SHALL).

#### Scenario: 승인과 중복

- **WHEN** 관리자가 `files`에 16진수 64자리인 `sha256`과 표시할 경로를 보내고 같은 해시를 다시 보낸다
- **THEN** 200으로 소문자 해시와 기존 승인자·시각을 돌려준다. 같은 경로에서 내용이 바뀌면 새 승인이 필요하다

#### Scenario: 한도를 넘는다

- **WHEN** 요청 목록이 1~4096개 밖이거나 유효하지 않은 해시를 보낸다
- **THEN** 400이다. 중복을 제외한 저장 건수가 4096을 넘으면 400 `too_many_files`다
- **AND** `all_nodes`가 참이면 현재 위트니스 이외의 모든 노드에서 한도를 먼저 확인한 뒤 쓴다

#### Scenario: 권한과 취소

- **WHEN** 운영자가 승인·취소를 요청하고 이어서 관리자가 같은 해시를 두 번 거둔다
- **THEN** 운영자는 403이고 관리자는 대소문자와 관계없이 두 번 다 204를 받는다. TPM 승인은 남는다

#### Scenario: 명령과 화면

- **WHEN** `node trust files`에서 미확인 파일을 보고 `node trust approve-files`를 실행한다
- **THEN** `--sha256`을 반복하거나 `--all-unknown`으로 표시된 파일을 선택하고 `--all-nodes`로 대상을 넓힐 수 있다. `node trust revoke-file`은 해시 하나를 거둔다
- **AND** 웹의 조회 전용 사용자는 승인할 수 없고 관리자는 파일과 모든 노드 적용 여부를 선택할 수 있다

#### Scenario: 여러 노드에 승인 정보를 저장하다 실패한다

- **WHEN** `all_nodes=true`로 대상별 한도 검사를 통과하고 일부 노드에 쓴 뒤 다음 노드에서 저장이 실패한다
- **THEN** 요청은 실패하며 앞서 저장한 노드의 변경은 되돌리지 않는다

#### Scenario: 여러 파일을 승인한 감사 상세

- **WHEN** 파일 12개를 한 요청으로 승인하는 데 성공한다
- **THEN** 감사 상세에는 전체 건수 12와 앞 열 개의 경로·해시를 넣으며 공통 감사 필드 길이 제한을 적용한다

#### Scenario: 보안 탭에서 고른 파일을 승인한다

- **WHEN** 관리자가 보안 탭의 실행 파일 감시에서 폴더를 고른다
- **THEN** 받은 목록에서 이미 승인한 해시를 빼고 가장 긴 폴더 경로에 따라 묶는다. 폴더 정보가 없으면 `/` 아래에 둔다
- **AND** 미승인 목록이 10개 이하면 처음부터 펼친다. 검색은 앞뒤 공백과 대소문자를 정리해 경로 일부 또는 해시 앞부분과 맞는 파일을 펼친다
- **AND** 폴더 선택은 그때 표시할 파일만 바꾼다. 검색 전에 고른 다른 파일도 승인 대상에 남는다. 확인 창은 경로와 처음에 꺼진 모든 노드 선택을 보이고 승인하면 경로와 해시 및 `all_nodes`를 보낸다
- **AND** 승인 목록은 접어 두며 관리자만 승인을 거둘 수 있다. 조회만 가능한 사용자에게는 선택과 승인 동작이 없다

#### Scenario: 받은 미승인 목록에서 전체를 선택한다

- **GIVEN** 관리자에게 모르는 파일 8,001개 중 미승인 파일 13개가 도착했고 한 폴더의 1개만 선택돼 있다
- **WHEN** 일부 선택 상태인 "전체 선택"을 누른다
- **THEN** 접힌 폴더까지 13개를 모두 선택하고 승인 단추에도 13개를 표시한다. 한 번에 100개까지 표시한다고 안내하고 남은 건수는 7,988개로 적는다
- **AND** 다시 누르면 13개가 모두 해제되고 선택한 파일이 없어 승인 단추를 비활성화한다

#### Scenario: 검색 결과를 전체 선택하거나 해제한다

- **GIVEN** 관리자가 `/opt/qemu/bin/qemu`를 골라 두고 `build-11`로 검색하니 `/tmp/build-11/tool` 하나만 맞는다
- **WHEN** "전체 선택"을 누른다
- **THEN** 검색 결과는 1개 중 1개 선택으로 표시하고 승인 단추와 확인 창의 대상은 두 파일이다
- **AND** 검색 결과의 전체 선택을 풀면 먼저 고른 파일만 남는다. 검색에 맞는 파일이 없거나 조회 전용이면 전체 선택을 표시하지 않는다

#### Scenario: 감시 상태와 실행 기록

- **WHEN** 노드 신뢰 응답에 감시 정보가 있다
- **THEN** 노드 자체 보고보다 먼저 쓴다. `off`이고 실행 기록 판정도 없으면 감시 카드를 생략한다. 항목이 100,000개 이상이면 알린다
- **AND** `#exec-watch`로 들어오면 신뢰 조회 대기가 끝난 뒤 감시 구역으로 이동한다

### Requirement: 리더는 승인한 TPM으로 실행 기록을 대조한다

리더는 감시 키가 있고 모드가 `off`가 아니면 승인한 온라인 노드의 실행 기록을 승인 AK가 서명한 PCR 10에 견주어 부팅 신뢰와 별개로 판정해야 한다(SHALL).

#### Scenario: 증분 검사

- **WHEN** 감시가 활성 상태이거나 이미 검사하던 노드의 10분 주기가 됐다
- **THEN** 앞서 확인한 지점부터 이어서 대조하며 맞지 않으면 처음부터 다시 읽는다. 일치하면 `verified`다

#### Scenario: 기록 또는 서명이 맞지 않는다

- **WHEN** 난수나 승인 키가 다르거나 다시 읽은 기록도 PCR과 맞지 않는다
- **THEN** `mismatch`를 보고한다. 이미 측정했던 노드에서 측정이 사라진 경우에도 마찬가지다

#### Scenario: 답을 받지 못한다

- **WHEN** 검사가 120초 안에 끝나지 않거나 기록이 64 MiB 또는 헤더가 256 MiB를 넘는다
- **THEN** 실패한 검사 시작 시각부터 1분이 지난 회차에 다시 시도한다. 120초 시간 초과 뒤라면 다음 회차에 곧바로 시도할 수 있다
- **AND** 최초 무응답과 마지막 성공 가운데 늦은 시점부터 15분 이상 지나면 `unanswered`, 다시 일치하면 `verified`다

#### Scenario: 노드가 보고하지 않은 파일

- **WHEN** 리더가 3분 이상 지나 재확인한 미승인 해시가 노드 목록에 없다
- **THEN** 리더 목록을 먼저 두고 노드 목록의 나머지 해시를 더해 최대 100개를 보인다
- **AND** `unknown_total`은 노드·리더의 총수와 합친 표시 건수 중 최댓값이다. 리더도 폴더별로 고르고 폴더 정보가 있으며 그 총수가 노드 이상이면 리더의 폴더 표를 쓴다. 부팅 판정은 바뀌지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| PCR 선택은 0~23의 겹치지 않는 번호이고 빼면 지금 값을 둔다 | `crates/orbivisor-types/src/host_trust.rs::check_pcrs` `crates/orbivisor-types/src/host_trust.rs::HostTrustSettings` `crates/orbivisor-api/src/settings.rs::check_host_trust` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/settings.rs::host_trust` | `crates/orbivisor-api/tests/host_trust.rs::settings_are_checked` `crates/orbivisor-types/src/host_trust.rs::pcr_selection_is_checked` `crates/orbivisor-types/src/settings.rs::host_trust_is_written_only_when_set` | 시험 |
| 위트니스가 아닌 모든 노드가 기능을 알려야 켠다 | `crates/orbivisor-api/src/settings.rs::check_host_trust` `crates/orbivisor-types/src/node.rs::HOST_TRUST` `crates/orbivisor-api/src/settings.rs::check_tpm_policy` `crates/orbivisor-api/src/tpm_cert.rs::parse_ca_pem` `crates/orbivisor-types/src/host_trust.rs::check_exec_keys` `crates/orbivisor-api/src/host_trust.rs::require_everywhere` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/cluster.rs::rollback_features` | `crates/orbivisor-api/tests/host_trust.rs::settings_are_checked` `crates/orbivisor-api/src/tpm_cert.rs::ca_bundles_are_checked` `crates/orbivisor-types/src/host_trust.rs::exec_watch_keys_are_checked` `crates/orbivisor-api/tests/host_trust.rs::manufacturer_certificates_are_checked_against_the_settings` `crates/orbivisor-api/tests/host_trust.rs::executables_are_approved_by_hash` | 시험 |
| 신뢰되지 않은 노드에 VM이 돌면 강제로 바꾸지 않는다 | `crates/orbivisor-api/src/settings.rs::check_host_trust` `crates/orbivisor-api/src/host_trust.rs::untrusted_nodes` `crates/orbivisor-api/src/declarative/kinds/settings.rs::patch_body` `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/host_trust.rs::settings_are_checked` `crates/orbivisor-api/src/declarative/kinds/settings.rs::host_trust_bodies_spell_out_mode_and_pcrs` | 시험 |
| 리더는 10분마다 challenge를 내고 바뀐 신뢰 상태만 쓴다 | `crates/orbivisor-api/src/host_trust.rs::tick_at` `crates/orbivisor-api/src/host_trust.rs::TrustTiming` `crates/orbivisor-api/src/host_trust.rs::HostTrustKeeperConfig` `crates/orbivisor-api/src/host_trust.rs::new_challenge` `crates/orbivisor-api/src/host_trust.rs::evaluate` `crates/orbivisor-types/src/resource.rs::history_tracked` | `crates/orbivisor-api/tests/host_trust.rs::challenge_quote_approve_and_revoke` `crates/orbivisor-api/tests/host_trust.rs::stale_answers_become_unknown_after_the_grace` `crates/orbivisor-types/src/host_trust.rs::node_trust_round_trips` | 시험 |
| 노드는 TPM에 닿는 길을 설정으로 정한다 | `crates/orbivisord/src/config.rs::AttestSection` `crates/orbivisord/src/attest.rs::AttestEnv` `crates/orbivisord/src/attest.rs::tcp_tpm` `crates/orbivisord/src/attest.rs::available` `crates/orbivisord/src/security.rs::collect` | `crates/orbivisord/src/config.rs::attest_section` `crates/orbivisord/src/security.rs::a_tcp_tpm_counts_as_tpm2` `crates/orbivisord/src/security.rs::attest_ready_follows_the_device_and_tools` | 시험 (실기 미확인) |
| 증명 키는 TPM에 한 번 만들어 다시 쓴다 | `crates/orbivisord/src/attest.rs::ensure_ak` `crates/orbivisord/src/attest.rs::ensure_ak_in` `crates/orbivisord/src/attest.rs::AK_HANDLE` | `crates/orbivisord/src/attest.rs::the_ak_is_created_once_and_then_read_back` `crates/orbivisord/src/attest.rs::quotes_from_swtpm_verify` | 시험 (실기 미확인) |
| 노드는 새 challenge나 새 키 증명 요청에 답한다 | `crates/orbivisord/src/attest.rs::wanted` `crates/orbivisord/src/attest.rs::quote` `crates/orbivisord/src/checks.rs::AttestWatch` `crates/orbivisord/src/checks.rs::ATTEST_RETRY` `crates/orbivisord/src/checks.rs::ATTEST_TIMEOUT` `crates/orbivisord/src/attest.rs::identity` | `crates/orbivisord/src/checks.rs::challenges_are_answered_once_per_nonce` `crates/orbivisord/src/checks.rs::a_failed_quote_is_retried_later` `crates/orbivisord/src/attest.rs::a_quote_answers_the_nonce` `crates/orbivisord/src/attest.rs::a_quote_carries_the_identity_and_the_activation` `crates/orbivisord/src/attest.rs::swtpm_opens_our_credential_only_for_its_ak` | 시험 (실기 미확인) |
| 리더는 quote를 만들 수 없는 노드와 답이 늦는 노드를 구분한다 | `crates/orbivisor-api/src/host_trust.rs::tpm_unavailable` `crates/orbivisor-api/src/host_trust.rs::evaluate` `crates/orbivisor-api/src/host_trust.rs::TrustTiming` | `crates/orbivisor-api/src/host_trust.rs::tpm_absence_is_unavailable` `crates/orbivisor-api/tests/host_trust.rs::stale_answers_become_unknown_after_the_grace` `crates/orbivisor-api/src/host_trust.rs::missing_answers_wait_then_become_unknown` | 시험 |
| 맞지 않는 quote는 untrusted다 | `crates/orbivisor-types/src/attest.rs::verify` `crates/orbivisor-types/src/attest.rs::parse_quote` `crates/orbivisor-types/src/attest.rs::pcr_digest` | `crates/orbivisor-types/src/attest.rs::a_corrupted_signature_is_untrusted` `crates/orbivisor-types/src/attest.rs::a_quote_for_another_nonce_is_untrusted` `crates/orbivisor-types/src/attest.rs::a_quote_with_another_selection_is_untrusted` `crates/orbivisor-types/src/attest.rs::reported_values_must_match_the_signed_digest` `crates/orbivisor-types/src/attest.rs::bad_bytes_are_untrusted` | 시험 |
| 맞는 quote는 승인한 키와 PCR 값에 견준다 | `crates/orbivisor-types/src/attest.rs::verify` `crates/orbivisor-api/src/host_trust.rs::prove` `crates/orbivisor-api/src/host_trust.rs::proves` | `crates/orbivisor-types/src/attest.rs::a_good_quote_is_trusted_with_approval_and_unapproved_without` `crates/orbivisor-types/src/attest.rs::changed_pcrs_are_listed` `crates/orbivisor-types/src/attest.rs::another_ak_is_a_changed_tpm_key` `crates/orbivisor-api/tests/host_trust.rs::challenge_quote_approve_and_revoke` `crates/orbivisor-api/tests/host_trust.rs::nodes_approved_before_must_prove_their_key_within_a_day` | 시험 |
| 노드의 신뢰 뷰는 판정과 PCR 비교 표를 준다 | `crates/orbivisor-api/src/host_trust.rs::get_node_trust` `crates/orbivisor-api/src/host_trust.rs::view` `crates/orbivisor-api/src/host_trust.rs::NodeTrustView` | `crates/orbivisor-api/tests/host_trust.rs::challenge_quote_approve_and_revoke` `crates/orbivisor-api/tests/host_trust.rs::deleting_a_node_deletes_its_trust` | 시험 |
| 신뢰 목록은 볼 수 있는 노드만 준다 | `crates/orbivisor-api/src/host_trust.rs::list_node_trust` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | — | 코드 |
| 승인과 승인 취소는 루트의 클러스터 관리자만 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/host_trust.rs::challenge_quote_approve_and_revoke` | 시험 |
| 승인은 노드 이름과 최신 challenge에 맞는 quote를 요구한다 | `crates/orbivisor-api/src/host_trust.rs::approve_node_trust` `crates/orbivisor-api/src/host_trust.rs::revoke_node_trust` `crates/orbivisor-api/src/error.rs::ApiError` | `crates/orbivisor-api/tests/host_trust.rs::challenge_quote_approve_and_revoke` `crates/orbivisor-api/tests/host_trust.rs::an_old_quote_is_not_approved` | 시험 |
| 승인과 취소 직후 신뢰 판정을 갱신한다 | `crates/orbivisor-api/src/host_trust.rs::approve_node_trust` `crates/orbivisor-api/src/host_trust.rs::ak_fingerprint` `crates/orbivisor-api/src/host_trust.rs::revoke_node_trust` | `crates/orbivisor-api/tests/host_trust.rs::challenge_quote_approve_and_revoke` | 시험 |
| 강제 모드의 스케줄러는 신뢰되지 않은 노드를 켤 노드에서 뺀다 | `crates/orbivisor-api/src/host_trust.rs::untrusted_nodes` `crates/orbivisor-api/src/scheduler.rs::not_trusted` `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::start_spec` `crates/orbivisor-api/src/vms.rs::starts_on` `crates/orbivisor-api/src/dr/scheduler.rs::power_task` `crates/orbivisor-api/src/vms.rs::no_node_error` | `crates/orbivisor-api/tests/host_trust.rs::enforce_keeps_vms_off_untrusted_nodes` `crates/orbivisor-api/tests/host_trust.rs::settings_are_checked` | 시험 |
| 강제 모드의 거르기는 옮기기, 복구, DPM, 배포, 받기에도 걸린다 | `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/placement.rs::candidates_with` `crates/orbivisor-api/src/vms.rs::check_migration` `crates/orbivisor-api/src/vms.rs::cold_move_fits` `crates/orbivisor-api/src/ha.rs::pick` `crates/orbivisor-api/src/tasks/drain.rs::target` `crates/orbivisor-api/src/balance.rs::target_ok` `crates/orbivisor-api/src/simulate_api.rs::simulate_off` `crates/orbivisor-api/src/tasks/clone.rs::start_node` `crates/orbivisor-api/src/fleet_incoming.rs::plan` | — | 코드 (실기 미확인) |
| 신뢰되지 않은 노드와 승인 전 노드는 경보를 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::trust_findings` `crates/orbivisor-types/src/alert.rs::AlertCondition` | `crates/orbivisor-api/tests/alerts.rs::an_untrusted_node_raises_node_untrusted` | 시험 |
| 호스트 신뢰와 실행 파일 경보는 각각의 기능을 모든 노드가 알려야 쓴다 | `crates/orbivisor-types/src/alert.rs::is_host_trust` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/alerts/engine.rs::exec_findings` `crates/orbivisor-api/src/alerts/engine.rs::exec_log_findings` `crates/orbivisor-api/src/alerts/engine.rs::exec_subjects` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | `crates/orbivisor-api/tests/alerts.rs::host_trust_defaults_wait_for_the_last_node` `crates/orbivisor-types/src/alert.rs::host_trust_conditions` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` `crates/orbivisor-api/tests/alerts.rs::an_unknown_executable_raises_an_alert` `crates/orbivisor-types/src/alert.rs::exec_watch_condition` | 시험 |
| CLI는 신뢰 판정을 표와 목록 열로 보인다 | `crates/orbivisorctl/src/host_trust.rs::write_view` `crates/orbivisorctl/src/host_trust.rs::trust_column` `crates/orbivisorctl/src/cli.rs::node_list` | `crates/orbivisorctl/src/host_trust.rs::the_view_shows_the_verdict_and_pcr_table` `crates/orbivisorctl/src/host_trust.rs::the_trust_column_is_hidden_when_off` | 시험 |
| CLI 승인은 노드 이름을 다시 받는다 | `crates/orbivisorctl/src/host_trust.rs::node_trust` `crates/orbivisorctl/src/host_trust.rs::ask_name` | `crates/orbivisorctl/src/host_trust.rs::the_name_must_be_typed_again` | 시험 |
| CLI로 모드와 PCR을 바꾼다 | `crates/orbivisorctl/src/host_trust.rs::host_trust_body` `crates/orbivisorctl/src/host_trust.rs::set_host_trust` | `crates/orbivisorctl/src/host_trust.rs::host_trust_bodies` `crates/orbivisorctl/src/cli.rs::host_trust_commands_parse` | 시험 |
| 웹은 관리자에게만 승인 단추를 보이고 노드 이름을 다시 받는다 | `web/src/nodes/NodeTrustCard.tsx::NodeTrustCard` `web/src/nodes/NodeTrustCard.tsx::PcrDrawer` | `web/src/nodes/NodeTrustCard.test.tsx` | 시험 |
| 웹 신뢰 카드는 모드와 상관없이 노드의 무결성 사실을 보인다 | `web/src/nodes/NodeTrustCard.tsx::IntegrityFacts` `web/src/vms/container.ts::containerReason` `web/src/nodes/NodeTrustCard.tsx::NodeTrustCard` `web/src/nodes/NodeOverview.tsx::NodeOverview` `web/src/nodes/NodeSecurity.tsx::NodeSecurityTab` | `web/src/nodes/NodeTrustCard.test.tsx` | 시험 |
| 웹 설정 카드는 서버와 같은 규칙으로 모드를 바꾼다 | `web/src/settings/HostTrustSection.tsx::HostTrustSection` `web/src/settings/HostTrustSection.tsx::untrustedNodes` `web/src/nodes/trust.ts::pcrsError` | `web/src/settings/HostTrustSection.test.tsx` `web/src/nodes/NodeTrustCard.test.tsx` | 시험 |
| 웹 노드 목록은 호스트 신뢰가 켜져 있을 때만 판정 열을 보인다 | `web/src/nodes/NodesPage.tsx::NodesPage` `web/src/nodes/trust.ts::trustCapable` `web/src/nodes/trust.ts::useNodeTrustList` | `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 승인하려면 키를 증명하고 제조사를 확인하거나 미확인을 명시적으로 수락한다 | `crates/orbivisor-api/src/host_trust.rs::prove` `crates/orbivisor-api/src/host_trust.rs::approvable_tpm` `crates/orbivisor-api/src/host_trust.rs::check_manufacturer` `crates/orbivisor-api/src/host_trust.rs::view` `crates/orbivisor-types/src/tpm_identity.rs::check_identity` `crates/orbivisor-api/src/tpm_cert.rs::verify_ek_cert` | `crates/orbivisor-api/tests/host_trust.rs::approval_needs_a_proven_key_and_an_accepted_tpm` `crates/orbivisor-api/tests/host_trust.rs::a_tpm_serves_one_node_and_old_nodes_block_approval` `crates/orbivisor-api/tests/host_trust.rs::manufacturer_certificates_are_checked_against_the_settings` `crates/orbivisor-types/src/tpm_identity.rs::only_restricted_tpm_signing_keys_are_accepted` `crates/orbivisor-api/src/tpm_cert.rs::usage_and_validity_are_checked` | 시험 (실기 미확인) |
| 노드는 신뢰한 RPM과 승인한 해시 밖의 실행 파일을 보고한다 | `crates/orbivisord/src/exec_watch.rs::pass` `crates/orbivisord/src/exec_watch.rs::pass_in` `crates/orbivisord/src/exec_watch.rs::passes` `crates/orbivisord/src/exec_watch.rs::ensure_policy` `crates/orbivisord/src/exec_watch.rs::load_evidence` `crates/orbivisor-types/src/host_trust.rs::spread` `crates/orbivisor-types/src/host_trust.rs::by_folder` | `crates/orbivisord/src/exec_watch.rs::off_only_reports_the_keys` `crates/orbivisord/src/exec_watch.rs::files_outside_trusted_packages_are_reported` `crates/orbivisord/src/exec_watch.rs::an_update_does_not_make_old_files_unknown` `crates/orbivisord/src/exec_watch.rs::evidence_is_verified_again` `crates/orbivisord/src/exec_watch.rs::another_policy_is_left_alone` `crates/orbivisord/src/exec_watch.rs::containers_are_left_out_first_or_not_at_all` `crates/orbivisord/src/exec_watch.rs::unknown_files_are_grouped_by_folder` | 시험 (실기 미확인) |
| 루트 관리자는 노드별 실행 파일을 해시로 승인하고 거둔다 | `crates/orbivisor-api/src/host_trust.rs::approve_node_files` `crates/orbivisor-api/src/host_trust.rs::revoke_node_file` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisorctl/src/host_trust.rs::node_trust` `crates/orbivisorctl/src/host_trust.rs::files_to_approve` `crates/orbivisorctl/src/host_trust.rs::TrustCmd` `web/src/nodes/ExecWatchCard.tsx::ExecWatchCard` `web/src/nodes/ExecWatchCard.tsx::pick` `web/src/i18n/ko.json` `web/src/nodes/ExecWatchCard.tsx::FolderRow` `web/src/nodes/trust.ts::fileGroups` `web/src/nodes/trust.ts::useExecWatch` | `crates/orbivisor-api/tests/host_trust.rs::executables_are_approved_by_hash` `crates/orbivisorctl/src/host_trust.rs::exec_watch_bodies_and_output` `web/src/nodes/ExecWatchCard.test.tsx` | 시험 |
| 리더는 승인한 TPM으로 실행 기록을 대조한다 | `crates/orbivisor-api/src/exec_log.rs::tick_at` `crates/orbivisor-api/src/exec_log.rs::check` `crates/orbivisor-api/src/exec_log.rs::read` `crates/orbivisor-api/src/exec_log.rs::judge` `crates/orbivisor-api/src/host_trust.rs::exec_watch` `crates/orbivisor-api/src/host_trust.rs::exec_watch` `crates/orbivisor-api/src/exec_log.rs::watch` | `crates/orbivisor-api/tests/host_trust.rs::the_leader_checks_the_execution_log` `crates/orbivisor-api/tests/host_trust.rs::a_changed_execution_log_is_reported` `crates/orbivisor-api/tests/host_trust.rs::a_silent_node_is_reported_after_the_grace` `crates/orbivisor-api/tests/host_trust.rs::a_rooted_node_cannot_hide_a_measured_file` | 시험 (실기 미확인) |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-14-host-trust-design.md`와 계획 105(`docs/superpowers/plans/2026-12-14-plan105-host-trust.md`)가
  타입·검증, 노드의 quote, 리더 판정·승인·강제·경보·CLI, 웹을 차례로 만들었다. `GET /node-trust`는 설계에 없던 것을 105-3이 더했다. 실험실에서 찾은
  결함(TCP로 닿는 TPM이 늘 `unavailable`)도 같은 계획이 고쳤다.
- **전체 선택의 범위** — `ef3f05a8`의 `web/src/nodes/ExecWatchCard.tsx::ExecWatchCard`와 `docs/guide/security.md`의 ‘실행 파일 감시’를 대조했다. 전체 선택은 미승인 목록 중 검색에 맞는 파일의 선택 상태를 해시별로 바꾼다. 잔여 수는 검색과 무관하게 보정한 전체 건수에서 받은 미승인 건수를 뺀 값이다. 확인 창의 "모든 노드"는 별도로 적용 대상을 정한다.
- **증분 실기 미확인** — 계획 168의 실제 TPM 키 증명·제조사 인증서 확인(`U-156`), 계획 170의 실제 RPM 갱신과 TPM 실행 기록 대조(`U-157`)는 코드와 시험 원문으로 확인했다.
- **실기 확인**:
  - `docs/hcl.md` 호스트 표의 "호스트 TPM 2.0(원격 증명)" 줄이 실험실은 swtpm을 노드 TPM으로 붙여 확인했고 실제 dTPM·fTPM은 시험하지 않았다고 적었다.
    노드가 TPM에 닿아 키를 만들고 quote하는 요구사항 셋에 `(실기 미확인)`을 붙였다.
  - 계획 105의 "합침·실험실" 절이 강제 모드의 옮기기 거절을 실험실에서 확인하지 못했고 직접 보는 시험도 없다고 적었다. 그래서 옮기기를 담은 요구사항에
    붙였다. HA 복구, 비우기, 최적 배치, DPM, 배포, 받기, 고정된 노드에서 켜기는 그 기록에 확인했다는 말도 못 했다는 말도 없다.
  - 판정, 승인, 경보, 강제의 만들기 거절은 같은 절이 swtpm으로 확인했다고 적어 붙이지 않았다. 그때의 "PCR 바뀜"은 소프트웨어 TPM의 PCR을 손으로 바꾼 것이라, 실제
    펌웨어나 커널 업데이트 뒤의 다시 승인을 확인했다는 기록은 없다.
- **설계가 밝힌 한계**(결함 아님): 첫 승인은 그때의 상태를 그대로 믿는다. 제조사 확인과 실행 기록 검사는 계획 168과 170에서 추가했다. 기준값은 노드마다다.
- **문서와 코드의 차이**:
  - `D-1340` `docs/guide/security.md`는 신뢰된 노드의 실행 기록을 확인한다고 설명한다. `crates/orbivisor-api/src/exec_log.rs::tick_at`은 `spec.approved`를 보고 현재 판정 `trusted`를 요구하지 않는다.
  - `docs/guide/security.md` 호스트 신뢰 › 모드 — PCR 목록을 바꾸면 다시 승인할 때까지 `untrusted`다 — 목록을 줄이면 다음 challenge에 답한 뒤 승인 없이
    `trusted`로 돌아온다(남은 번호의 값만 견준다). `crates/orbivisor-types/src/attest.rs::verify`
  - 같은 절 — 만들기·켜기·옮기기 모두 409 `no_node` — 옮기기와, 다른 노드도 없는 고정 노드 켜기는 409 `no_capacity`다.
    `crates/orbivisor-api/src/vms.rs::check_migration`, `crates/orbivisor-api/src/vms.rs::start_spec`
  - `docs/guide/security.md` 승인·다시 승인·거두기 4번, `node trust revoke`의 도움말, `revoke_node_trust`의 설명 — 거두면 판정은 `unapproved` — 최신 답이
    없으면 `trusted`만 `unapproved`로 바꾼다. `untrusted`는 challenge 뒤 2분까지 그대로이고 그 뒤면 `unknown`이 되며 `unknown`은 그대로다. TPM이 없거나 quote를 만들
    수 없는 노드는 최신 답이 있어도 `unavailable` 그대로다. `crates/orbivisor-api/src/host_trust.rs::revoke_node_trust`, `crates/orbivisor-api/src/host_trust.rs::evaluate`
  - `docs/guide/security.md` 웹 절 — 카드가 설정 › 일반에 있다 — 카드는 "잠금·호스트 신뢰" 장(`/settings/hardening`)에 있다.
    `web/src/settings/SettingsPage.tsx`
  - 설계 §3.3 — `host-trust`를 알리지 않는 노드는 `unknown` — 그런 노드(위트니스 빼고)가 하나라도 있으면 리더는 모든 노드의 판정을 멈춘다.
    `crates/orbivisor-api/src/host_trust.rs::tick_at`
  - `docs/guide/security.md` 호스트 신뢰 › 모드의 `enforce`와 설계 §3.5 — 복원도 신뢰되지 않은 노드를 거른다 — 라이브 복원은 판정을 보지 않고 복원을 맡은 노드에서
    켠다. 보통 복원은 노드 없이 꺼진 VM을 만들고 켤 때 걸린다. `crates/orbivisor-api/src/tasks/live_restore.rs::begin`
  - `docs/guide/security.md` 승인·다시 승인·거두기 3번 — PCR을 바꾼 노드는 다시 켠 뒤 `untrusted`가 된다 — 재부팅은 새 challenge를 부르지 않아, 다음 challenge(길면
    10분)에 답할 때까지 앞 판정 그대로다. `crates/orbivisord/src/checks.rs::AttestWatch`, `crates/orbivisor-api/src/host_trust.rs::tick_at`
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 전체 선택의 일부 선택 표시, 13개 선택·해제, 잔여 수와 검색 결과 한 건 선택은 화면 시험이 확인한다. 검색 전에 고른 파일이 있을 때 두 건을 함께 확인하는 과정과 해제 뒤 유지, 빈 결과에서 전체 선택이 사라지는 조건, 승인 후 다음 목록이 오는 시점은 코드로만 대조했다.
  - 여러 노드에 쓸 때의 부분 성공과 승인 감사 상세의 열 개 제한은 코드로 확인했다.
  - 폴더 수 경계와 리더 폴더 선택, 화면 열림의 10개 경계, 선택 유지와 자동 스크롤은 코드로 확인했다.
  - 증분에서는 위트니스 단독 미지원, 전체 노드 파일 승인 한도 선검사, 실행 기록 크기와 시간 상한, 감시 중단 경보의 모든 분기와 기본 대기 시간, CLI 승인 옵션의 실제 전송을 코드로만 확인했다.
  - 위트니스가 아닌 모든 노드가 기능을 알려야 켠다: "위트니스만 알리지 않는다"와 메시지의 노드 이름.
  - 신뢰되지 않은 노드에 VM이 돌면 강제로 바꾸지 않는다: 감사 설명, "강제 중에 PCR만 바꾼다", "선언형으로 강제한다"의 400(본문에 `force`가 없는 것은
    `crates/orbivisor-api/src/declarative/kinds/settings.rs::host_trust_bodies_spell_out_mode_and_pcrs`가 단언).
  - 리더는 10분마다 challenge를 내고 바뀐 신뢰 상태만 쓴다: "위트니스". 15초 간격은 기본값만 읽었다.
  - 리더는 10분마다 challenge를 내고 바뀐 신뢰 상태만 쓴다: "승인과 겹친다".
  - 노드의 신뢰 뷰는 판정과 PCR 비교 표를 준다: "아직 확인한 적이 없다".
  - 노드는 새 challenge나 새 키 증명 요청에 답한다: "quote를 만들지 못했다"의 시간 한도(실패와 60초 뒤 다시 하기는 시험이 단언).
  - 리더는 quote를 만들 수 없는 노드와 답이 늦는 노드를 구분한다: "모르는 것은 막지 않는다"의 보안 사실이 없는 노드.
  - 승인은 노드 이름과 최신 challenge에 맞는 quote를 요구한다: "답이 맞지 않는다", "그사이 신뢰 기록이 바뀌었다".
  - 승인과 취소 직후 신뢰 판정을 갱신한다: "다시 승인"(계획 105가 실험실에서 확인했다고 적음)과 감사 설명.
  - 승인과 취소 직후 신뢰 판정을 갱신한다: 감사 설명, "새 challenge에 아직 답하지 않았다".
  - 강제 모드의 스케줄러는 신뢰되지 않은 노드를 켤 노드에서 뺀다: "고정된 노드에서 켠다", "고치기로 켠다", "이미 도는 VM을 고친다", "보통 복원 뒤 켠다".
  - 신뢰되지 않은 노드와 승인 전 노드는 경보를 울린다: "답하지 못하는 노드", "꺼져 있다".
  - 호스트 신뢰와 실행 파일 경보는 각각의 기능을 모든 노드가 알려야 쓴다: "위트니스만 옛 판이다". "섞인 판"은 앞 판이 `host-trust`를 모를 때만 도는 단언이다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 함께 든 두 시험은 규칙 만들기의 409를 보지 않는다.
  - CLI 승인은 노드 이름을 다시 받는다: "스크립트"와 "승인을 거둔다"의 출력.
  - CLI로 모드와 PCR을 바꾼다: 끝난 뒤의 출력.
  - 웹은 관리자에게만 승인 단추를 보이고 노드 이름을 다시 받는다: "꺼져 있다"의 "PCR 비교" 단추와 관리자가 아닌 사용자의 링크.
  - 웹 신뢰 카드는 모드와 상관없이 노드의 무결성 사실을 보인다: "사실을 모두 알린 노드"는 모드 `audit`만, "컨테이너를 켤 수 없는 까닭"은 일반 격리의 crun 안내만 직접 시험한다. 강한 격리 안내와 두 까닭의 동시 표시, 그 밖의 시나리오는 코드로 확인했다.
  - “되돌릴 판에 제조사 정책이나 실행 감시 기능이 없다”의 409와 일반 모드 검사 범위는 코드로 확인했다.
- **다루지 않는 것**:
  - `PATCH /settings`의 권한, 리비전, 기본값인 절을 빼는 공통 규칙 — `cluster-settings`. 카드가 보이는 조건과 설정 화면의 틀 — `settings-ui`.
  - 노드가 TPM·측정 부팅·IMA·커널 lockdown·모듈 서명 사실을 읽는 법과 그것을 보는 보안 점검 항목(`node-trust`, `host-trust`, `host-tpm` 등)의 판정 — `security-baseline`.
    장치가 아닌 TCTI를 TPM 2.0으로 알리는 것은 `[attest] tcti`의 뜻이라 이 스펙이 갖는다.
  - 노드 조건의 나머지와 배치 규칙 — `placement-rules`. 옮기기, 복구, 비우기, 최적 배치의 절차 — `live-migration`, `cold-move`, `ha-recovery`, `node-maintenance`,
    `optimal-placement`. 켜기의 노드 고르기 — `vm-power`. DPM의 끄기·깨우기 규칙 — `dpm`.
  - 거르기가 걸리지 않는 켜기의 절차 — `live-restore`, `vm-snapshots`, `vmware-cutover`, `vm-power`. 받기 — `fleet-receive`. 복제와 배포 — `templates-clones`. 복구 시험 —
    `recovery-checks`.
  - 노드를 지울 때 신뢰 기록을 지우고 스스로 떠날 때 남기는 것 — `cluster-membership`(`Q-188`). 상태 백업 복원에서 신뢰 기록을 비우는 것 — `cluster-restore`.
  - 경보 규칙의 만들기 — `alert-rules`, 기본 규칙을 까는 때 — `alert-defaults`, 지속 시간과 울림·풀림 — `alerts`. 강화 노드 — `hardened-vm`. 기밀 VM의 증명 — `confidential-vm`. 잠금 모드 — `lockdown`.
  - `GET /watch`가 종류 `node-trust`를 받지 않는 것(400) — `watch-stream`. 웹은 신뢰 뷰와 목록을 1분마다 다시 읽는다.
  - 원격 클러스터 화면의 신뢰 카드와 목록 열이 허브를 부르는 것 — `fleet-remote-screens`(`Q-624`).
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 강제 모드에서 라이브 복원이 신뢰되지 않은 노드에 VM을 켠다. 지금 동작 — 모드가 `enforce`이고 복원을 맡은 노드가 신뢰되지 않았으면 그 노드에 새 VM이 놓여
    돈다. 복원할 노드는 풀과 저장소에 닿는지, 온라인인지로만 정한다. 의심하는 까닭 — 설계 §3.5와 안내서가 복원 대상도 거른다고 적었다. 대장
    `Q-851`이고, 기밀 기술을 보지 않는 `Q-881`과 자리가 같다. 같은 자리가 할당 한도도 보지 않는다(`Q-2`). 앵커 —
    `crates/orbivisor-api/src/tasks/live_restore.rs::begin`, `crates/orbivisor-api/src/backups.rs::start_restore`.
  - 결함 의심: 느린 quote 한 번에 `trusted` 유예가 걸리지 않는다. 지금 동작 — quote가 실패하거나 60초를 넘기면 노드가 `attest_ready`를 거짓으로 알리고, 리더는
    유예를 보기 전에 `unavailable`로 정한다. 강제 모드면 다시 성공할 때까지 그 노드는 VM을 받지 않는다. 의심하는 까닭 — 설계 §3.3은 15분 유예의 까닭으로 느린 TPM을
    들었다. 다만 안내서의 판정 표는 quote를 만들지 못하면(`attest_ready: false`) `unavailable`이라고 적었다. 앵커 —
    `crates/orbivisor-api/src/host_trust.rs::evaluate`, `crates/orbivisord/src/checks.rs::AttestWatch`.
  - 결함 의심: 켠 뒤 `host-trust`를 알리지 않는 일반 노드가 생기면 모든 노드의 판정이 멈춘다. 지금 동작 — 리더가 challenge도 판정도 쓰지 않고, 강제 모드는 멈추기 전의
    판정으로 계속되어 `trusted`가 15분 유예를 넘겨도 남는다. 의심하는 까닭 — 설계 §3.3은 그 노드만 `unknown`이라고 했고, 확인하지 못하는 동안 믿는 쪽으로 남는다. 앵커 —
    `crates/orbivisor-api/src/host_trust.rs::tick_at`, `crates/orbivisor-api/src/host_trust.rs::untrusted_nodes`.
  - 결함 의심: PCR 비교 표가 판정과 어긋난다. 지금 동작 — 선택을 줄인 뒤에는 `trusted`인 노드도 빠진 번호가 `changed` 참(승인 값만 있음)이라 화면에 바뀐 줄로 보이고,
    선택을 늘린 뒤에는 `changed_pcrs`에 든 번호의 줄이 `changed` 거짓이다. 의심하는 까닭 — 같은 답의 두 칸이 서로 다른 말을 한다. 앵커 —
    `crates/orbivisor-api/src/host_trust.rs::view`, `crates/orbivisor-types/src/attest.rs::verify`.
  - 결함 의심: 강제 모드에서 DPM이 대기 노드를 필요보다 많이 깨울 수 있다. 지금 동작 — HA 판정이 모자라 깨울 때, 오래 꺼진 대기 노드는 답하지 못해 `unknown`이고, 깨우기 셈은 노드를 켜진 것으로
    바꾸면서 신뢰되지 않은 노드 목록은 그대로 두므로 깨울 노드를 더해도 HA 판정이 나아지지 않아 남은 대기 노드를 모두 고른다. 의심하는 까닭 — 깨우기는 HA 판정이
    채워질 때까지만 더하는 규칙이다(`dpm`). 앵커 — `crates/orbivisor-api/src/simulate_api.rs::simulate_on`, `crates/orbivisor-types/src/dpm.rs::plan`.
  - 의문: VMware 전환 뒤 켜기와 메모리 스냅샷으로 되돌리기가 강제 모드를 보지 않는 것이 의도인지. 이전 계획의 미리 확인은 신뢰를 보지만 전환은 다시 보지 않고, 꺼진 VM의
    보통 켜기는 같은 상태에서 다른 노드로 가거나 거절된다. 안내서는 켜기를 통틀어 거른다고 했지만 두 길을 따로 적지는 않았다
    (대장 `Q-856`. 강화 노드를 보지 않는 `Q-915`와 꼴이 같다). 앵커 — `crates/orbivisor-api/src/tasks/vmware/cutover.rs::start_target`,
    `crates/orbivisor-api/src/snapshots.rs::revert_snapshot`.
  - 의문: "도는 VM은 그대로 둔다"에 다시 켜기도 드는지. `vm reboot`은 끄기 전에 CPU·NUMA·한도는 보면서 신뢰는 보지 않고, 노드가 재부팅한 뒤나 게스트가
    죽은 뒤(HA VM 포함) 같은 노드에서 VM을 다시 켜는 `orbivisor-reconciler`에도 신뢰를 보는 곳이 없다. 네트워크 옮기기가 VM을 껐다 켜는 것과, 라이브 복원 중에
    강제로 끈 VM을 켜는 것도 같은 노드에서 신뢰를 보지 않고 켠다(대장 `Q-857`). 앵커 — `crates/orbivisor-api/src/vms.rs::act_on_vm`,
    `crates/orbivisor-reconciler/src/worker.rs::on_event`, `crates/orbivisor-api/src/tasks/network_migrate.rs::restart`.
  - 이미 대장에 있는 것: 신뢰되지 않은 노드를 정해 켜는 요청의 409 `no_node`가 노드를 볼 수 없는 사용자에게도 노드 이름과 신뢰 판정의 까닭을 주는 것은 `Q-553`이다.
  - 의문: PCR이 바뀐 채 재부팅한 노드가 다음 challenge(길면 10분)까지, 답하지 않으면 마지막 판정부터 15분까지 `trusted`로 남아 강제 모드에서도 VM을 받는 것을 알고 둔
    것인지. 설계 §3.3은 노드 재시작 때문에 유예를 두었지만 이 틈을 밝힌 곳은 찾지 못했다. 앵커 — `crates/orbivisor-api/src/host_trust.rs::tick_at`,
    `crates/orbivisord/src/checks.rs::AttestWatch`.
  - 의문: PCR 선택을 바꾸면 지금 challenge에 답한 노드가 모두 다음 challenge(길면 10분)까지 `untrusted`이고(TPM이 없는 노드는 `unavailable` 그대로) 그동안 승인도 409 `no_fresh_quote`다. `untrusted`가 되는 것은 안내서가 적었지만
    승인도 기다려야 하는 것은 적지 않았다. 앵커 — `crates/orbivisor-api/src/host_trust.rs::tick_at`, `crates/orbivisor-types/src/attest.rs::verify`.
  - 의문: 승인은 challenge 나이에 12분 제한을 두지만 모드가 `off`인지 직접 검사하지 않는다. 끈 동안의 판정이 남아 `enforce`로 바꿀 때 옛 판정을 보는 문제도 남아 있다(`Q-860`). 앵커 — `crates/orbivisor-api/src/host_trust.rs::approve_node_trust`, `crates/orbivisor-api/src/settings.rs::check_host_trust`.
  - 의문: 승인과 승인 취소의 판정 쓰기는 리비전을 보지 않는다. 둘이 겹치면 승인 없는 `trusted`가 리더의 다음 차례(15초)까지 남을 수 있다. 앵커 —
    `crates/orbivisor-api/src/host_trust.rs::approve_node_trust`, `crates/orbivisor-api/src/host_trust.rs::revoke_node_trust`.
  - 의문: `unknown`과 `unavailable`에는 경보가 없다. 강제 모드에서 VM을 받지 못하는 노드인데 알림이 없고, `untrusted`인 노드가 답을 멈추면 다음 challenge(길면 10분)를 받고 2분이 지나 `unknown`이 되면서 critical 경보가 풀린다.
    설계는 `untrusted`와 `unapproved`의 경보만 정했다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::trust_findings`.
  - 의문: HA 용량 예약은 신뢰되지 않은 노드의 메모리도 받을 자리로 센다. 강제 모드에서 예약은 지켜진다고 나오는데 복구할 노드가 모자랄 수 있다. 예약은 메모리 합만 보는
    셈이라 의도일 수 있다. 앵커 — `crates/orbivisor-api/src/scheduler.rs::ha_room`.
  - 의문: 클러스터 업그레이드는 판정을 보지 않고 노드의 유지보수를 끝내고 다음 노드로 넘어간다. 안내서는 강제 모드에서 다시 승인한 뒤 유지보수를 끝내라고 한다. 앵커 —
    `crates/orbivisor-types/src/upgrade.rs::next`, `crates/orbivisor-api/src/cluster_upgrades/manager.rs::act`.
  - 의문: 웹 오류 문구는 `no_node`에만 할 일을 덧붙이고, 옮기기와 고정 노드 켜기의 `no_capacity`에는 덧붙이지 않는다. 앵커 — `web/src/i18n/errors.ts::errorMessage`.
  - 의문: CLI `node trust approve`는 친 글을 그대로 `confirm`으로 보내므로 노드 id로 부르면 400 `confirm_mismatch`다. `node trust`는 이름과 id를 모두 받는다.
    앵커 — `crates/orbivisorctl/src/host_trust.rs::node_trust`.
- **확인하지 못한 것**: 영구 핸들에 키가 있는데 읽기만 실패했을 때 새 키를 그 핸들에 두는 명령(`tpm2_evictcontrol`)이 어떻게 끝나는지(도구의 동작이라 코드로는 알 수 없다).
