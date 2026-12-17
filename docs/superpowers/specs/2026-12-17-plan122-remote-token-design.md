# 계획 122 설계 — API 토큰 기한·정책·자동 교체, 원격 연결의 아이디·암호로 토큰 받기

2026-12-17. 사용자 요청(코디네이터 전달, 세 번에 걸쳐 범위가 넓어짐):

1. API 토큰에 만료를 누구나 쓸 수 있게 하고(웹 카드·CLI), 원격 연결은 저장한 토큰이 끝나기 전에 알린다.
2. 원격 연결 양식에서 원격 클러스터의 아이디·암호(필요하면 OTP)로 토큰을 받아 오게 한다(암호는 어디에도 남기지 않는다).
3. 보안 요구가 강해짐: 새 토큰은 기본으로 끝이 있고(90일), "기한 없음"은 클러스터 정책이 허락할 때만. 정책은 최대 기한(기본
   1년)·기한 없는 토큰 허용(기본 끔). 원격 연결 토큰은 스스로 교체해 짧은 기한이 사람의 재인증을 뜻하지 않게 한다.
4. 자동 교체는 OAuth refresh token rotation처럼: 교체 가능 토큰만, 같은 계열(family), 교체된 토큰을 유예 뒤 쓰면 계열 전체
   폐기 + 보안 경보, 클러스터 ID 묶기(심층 방어), 계열 전체 최대 기간(기본 365일).
5. 병합 전에 계획 122 전체 차이를 보안 검토한다.

질문 없이 추천 방향으로 끝까지 진행한다. 아래 결정은 모두 Claude의 판단이며 이유를 함께 적는다.

## 지금 상태(조사 결과)

- `POST /tokens`는 이미 `expires_at`(유닉스 초)을 받는다(계획 88). 문서 주석의 "기능 `k8s-integration`"은 **cargo 기능이
  아니라 노드 기능**이다(`require_feature(K8S_INTEGRATION)`). 계획 88 이후의 모든 노드가 알리므로 이미 누구나 쓸 수 있고,
  섞인 판(옛 노드가 만료를 모름) 동안만 막힌다. 막을 까닭이 그대로라 게이트는 두고 주석만 바로잡는다.
- 만료가 지난 토큰은 401 `token_expired`(비밀이 맞을 때만), 리더의 정리 작업이 지운다. 경보 `token_expiring`(이 클러스터의
  토큰)이 있다. 토큰 목록은 이미 "만료" 칸을 보인다.
- 토큰 저장: `ApiTokenSpec.secret_hash` = 비밀의 SHA-256(16진수). 비밀은 저장하지 않는다(원격 쪽도 같은 코드).
- 원격(`RemoteSpec`)은 URL·CA 지문·토큰·검증한 CA PEM을 Raft에 둔다. 토큰은 API 응답·watch·로그(`Debug`)에 나가지 않는다.
  저장은 평문이다 — VMware 비밀번호·iSCSI CHAP·ACME 키와 같은 대우(`/var/lib/orbivisor` 0700, Raft 저장소 암호화 없음).
- 원격 호출(`RemoteClient`)은 저장한 CA 하나만 믿는다(호스트 이름은 보지 않음). CA는 등록할 때 검증 없이 받아 지문과
  견준다(`fetch_ca`).
- 로그인: `POST /auth/login {username, password, realm?}` → 세션 쿠키. 2단계 인증이 있으면 쿠키는 5분짜리 대기 세션이고
  본문 `second_factor {methods, enroll}` → `POST /auth/login/second-factor {totp|recovery|webauthn}`. 패스키는 브라우저의
  WebAuthn이 필요하다(서버 사이에서는 못 씀). LDAP 사용자는 `realm`, OIDC 영역은 비밀번호를 받지 않는다(400). 시도 제한
  (429 `too_many_attempts`)은 서버가 한다. 쿠키 요청은 `Origin`이 없으면 같은 출처로 본다(CLI `login`이 이미 이렇게 쓴다).
- 설정 › 보안(`/settings/security`)은 2단계 인증 정책 화면, 보안 점검(`/security`, 계획 104)은 클러스터 항목 표가 있다.
- 클러스터 ID(계획 119) = 클러스터 CA 인증서 SHA-256 16진수 64자.

## 1. 토큰 정책(설정 `api_tokens`)

`SettingsSpec.api_tokens: Option<ApiTokenPolicy>`(없으면 기본값, 기본값이면 쓰지 않는다 — 옛 노드가 설정을 계속 푼다).

| 칸 | 기본 | 범위 | 뜻 |
|---|---|---|---|
| `max_days` | 365 | 1~3650 | 새 토큰의 최대 기한(만들 때부터) |
| `allow_no_expiry` | false | | 기한 없는 새 토큰 허용 |
| `rotation_max_days` | 365 | 0~3650 | 자동 교체 계열이 처음 발급부터 살 수 있는 기간. 0 = 제한 없음 |

- `PATCH /settings {api_tokens}`(admin, 모든 노드가 새 기능 `api-token-policy`를 알아야 함 — 409 `feature_unavailable`).
- 읽기: `GET /settings`(클러스터 읽기)와 `GET /auth/whoami`의 `token_policy`(누구나 — 토큰 카드가 "없음"을 보일지 정한다).
- 설정 이력·감사 detail은 세 값을 그대로 적는다(비밀 아님).

### 만들기 규칙(`POST /tokens`)

새 칸: `no_expiry: bool`, `rotatable: bool`, `bound_cluster: string?`(클러스터 ID — 교체 묶기, §3).

- `expires_at`과 `no_expiry`를 함께 주면 400.
- `no_expiry: true` — 정책이 허락하지 않으면 400 **`token_expiry_required`**. 교체 가능 토큰은 기한 없이 만들 수 없다(400).
- `expires_at` — 지금보다 뒤(옛 규칙 400), `now + max_days일 + 1일`(날짜 고르기의 하루 끝 여유)보다 뒤면 400
  **`token_expiry_too_long`**(메시지에 최대 일수).
- 둘 다 없으면(옛 클라이언트·옛 CLI의 `login`·devserver) **기본 90일**(정책 최대가 더 짧으면 그것). 모든 노드가
  `k8s-integration`을 알 때만 — 아니면 옛 동작(기한 없음). *왜 400이 아니라 기본값인가*: 옛 CLI 바이너리의 `login`과 자동화가
  업그레이드 뒤에 깨지지 않게 하면서 "기본으로 끝이 있다"를 지킨다. 명시적인 "없음"만 정책으로 막는다.
- `rotatable`·`bound_cluster`는 모든 노드가 `api-token-policy`를 알아야 한다(새 칸이 토큰 spec에 들어간다).
- 기존 기한 없는 토큰은 그대로 쓴다(업그레이드를 깨지 않는다). 목록에 "기한 없음" 경고 칩, 보안 점검에 항목(§6).

### 계획 88 k8s 구성 요소 토큰

`orbivisorctl k8s credentials`는 이미 늘 `expires_at`을 준다(`--expires`, 기본 365d)이고, 다시 부르면 같은 이름의 토큰을 지우고
새로 만든다(= 사람이 하는 교체). 그래서 **면제도 자동 교체도 두지 않는다**: 정책 최대 기한(기본 365일)이 그대로 걸리고,
`--expires`가 정책보다 길면 서버의 400 `token_expiry_too_long`이 그대로 보인다. 자동 교체를 넣으려면 구성 요소가 Secret을
고쳐 써야 해 이 계획의 범위 밖이다(후속 거리로 적는다). 만료 경보는 기존 `token_expiring`(기본 30일)이 맡는다.

## 2. 토큰 기한이 이 클러스터에 닿는 길

`GET /auth/whoami`(누구나, 토큰·세션)가 새 칸 `token`을 돌려준다 — 토큰으로 부른 때만:
`{id, expires_at?, rotatable, rotation_ends_at?}`(`rotation_ends_at` = 계열 시작 + `rotation_max_days`, 0이면 없음).

이 클러스터의 리더(원격 상태 수집기와 같은 반복 — `fleet_collector::tick` 뒤에 `remote_tokens::tick`)가 원격마다 **10분에
한 번**(실패하면 물러섬, 저장한 토큰이 바뀌면 곧바로) 원격의 `whoami`를 읽어 `RemoteStatus.token`에 적는다:

```text
RemoteStatus.token = { expires_at?, rotatable, rotation_ends_at?, rotated_at?, error? }
```

- 30초 상태 수집은 `token` 칸을 건드리지 않는다(읽은 레코드의 값을 그대로 옮겨 적는다). 쓰기는 모두 revision 확인
  (`update_status_checked`) — 겹치면 다음 차례에 다시.
- *왜 30초 수집에 넣지 않았나*: 수집은 요약·인벤토리 판에 맞춰 짜여 있고(`Outcome`), 기한은 하루 단위로 바뀐다. 따로 두면
  수집 경로를 건드리지 않고, 교체(쓰기)와 물러섬을 한곳에 둔다.

## 3. 자동 교체(원격 연결 토큰)

### 3.1 원격 쪽 — `POST /auth/tokens/self/rotate`

본문 `{cluster_id}`, 답 `CreatedToken {token, secret}`. 인증은 **지금 쓰는 토큰 그 자체**(Bearer)뿐이다 — 세션·저장된 암호
없음. 원격은 고정 CA로만 부른다(§3.3).

1. 토큰으로 부른 것이 아니면 400 `token_required`. 모든 노드가 `api-token-policy`를 알아야 한다(409).
2. 그 토큰에 `rotation`이 없으면 403 **`token_not_rotatable`**(보통 토큰은 교체하지 못한다).
3. 이미 교체된 토큰(`rotation.rotated_to`가 있음)으로 다시 교체하면 **재사용**: 계열 전체를 폐기하고(§3.4) 401 `token_revoked`.
4. `bound_cluster`가 있고 `cluster_id`와 다르면 403 **`token_cluster_mismatch`**(감사에 남김, 폐기는 하지 않음 — 잘못 설정한
   다른 클러스터가 계열을 끊지 못하게). 없으면 이번 값으로 묶는다(처음 교체 때 묶기 — 웹에서 손으로 만든 교체 가능 토큰).
5. 계열 최대 기간: `rotation_max_days > 0`이고 `now ≥ family_started_at + max`면 403 **`token_rotation_ended`** — 사람이 다시
   인증해야 한다(아이디·암호+OTP 또는 새 토큰 붙여 넣기).
6. 새 기한 = `now + min(옛 토큰의 수명, max_days일)`, 계열 끝을 넘지 않게 자른다. 옛 수명 = `expires_at − 발급 시각`(id UUIDv7의
   시각). 옛 토큰에 기한이 없으면 90일.
7. 새 토큰: 같은 주인·같은 `scope`(울타리 포함) **그대로**(넓어질 수 없다 — 요청 본문에 범위 칸이 없다), `rotation`은 같은
   `family`·`family_started_at`·`bound_cluster`. 이름 = 옛 이름에서 끝의 `-r<10자리>`를 떼고 `-r<YYMMDDHHMM>`(63자에 맞게 앞을 자름).
8. 옛 토큰에 `rotated_to = 새 id`, `rotated_at = now`를 쓴다(revision 확인). 실패하면 새 토큰을 지우고 409 `busy`. 토큰 수
   상한(`MAX_USER_TOKENS`)은 교체에 걸지 않는다(교체는 한 계열 안에서 바꿔 끼우기이고, 유예가 지난 옛 토큰은 기한에 지워진다).
9. 감사: `POST /auth/tokens/self/rotate`에 detail `token <옛 이름> rotated to <새 이름> (family <id>)` — 비밀·해시는 적지 않는다.

교체된 옛 토큰은 **유예 10분** 동안 그대로 쓰인다(다른 노드의 진행 중인 요청). 유예가 지나 쓰이면 재사용이다(§3.4).
옛 토큰 레코드는 원래 기한까지 남아 재사용을 알아챈다(그 뒤에는 정리 작업이 지운다 — 그때는 그냥 401).

### 3.2 이 클러스터 쪽 — 언제, 어떻게

- 교체할 때: `rotatable`이고, `발급 + 수명×2/3 ≤ now` 또는 남은 기간 ≤ 14일 가운데 먼저 오는 때.
- `POST /auth/tokens/self/rotate {cluster_id: 이 클러스터 ID}`를 지금 토큰으로. 성공하면 새 토큰을 **`RemoteSpec.token`에 Raft로
  한 번에** 쓴다(revision 확인 `update_spec`, 겹치면 다시 읽어 최대 6번, 1·2·4·8·16·32초 물러섬 — 유예 10분 안). 그 사이 사람이
  토큰을 바꿨으면(저장된 토큰이 옛 토큰이 아님) 쓰지 않는다(사람이 이긴다, 새 토큰은 원격에서 기한에 사라진다).
- 저장하지 못하면 옛 토큰을 계속 쓰게 되고 유예 뒤 원격이 재사용으로 보고 계열을 폐기한다 → `remote_unauthorized`·원격의
  보안 경보. **이것은 의도한 동작이다**: 원격은 "저장 실패"와 "훔친 토큰"을 가리지 못한다. 그래서 Raft 쓰기를 유예 안에서
  끈질기게 다시 하고, 실패는 로그·상태(`token.error`)에 남긴다.
- 401을 받으면 다시 하지 않는다(시도 제한·잠금은 원격의 일).
- 감사(이 클러스터): `remote.token_rotated`(대상 remotes/<이름>, detail `token <옛 id> → <새 id>`), 실패는
  `remote.token_rotation_failed`(까닭). 토큰 값은 어디에도 적지 않는다.
- 옛 원격(끝점 없음 404, 기능 없음 409)·교체 불가 토큰(403)은 `token.error`에 까닭을 남기고 하루에 한 번만 다시 본다.

### 3.3 고정 CA

원격 호출은 모두 `RemoteClient`(저장한 CA 하나만 믿음)로 한다: whoami·교체·아이디·암호 로그인(§4)도. 로그인은 등록 전이라
CA가 저장돼 있지 않으므로, 요청의 `ca_fingerprint`(사람이 확인한 지문)로 CA를 받아 견준 뒤 그 CA로만 연결한다 — 지문이
다르면 400 `remote_fingerprint_mismatch`이고 암호는 보내지 않는다.

### 3.4 재사용 알아채기와 계열 폐기(원격 쪽)

토큰 인증(`authenticate`)에서 비밀이 맞은 뒤:

- `rotation.revoked_at`이 있으면 401 **`token_revoked`**.
- `rotation.rotated_to`가 있고 `now > rotated_at + 600`이면 재사용: 같은 `family`의 모든 토큰에 `revoked_at = now`, 내민 토큰에
  `reused_at = now`를 쓰고, 감사 `api_token.reuse_detected`(대상 토큰 이름, detail 계열 id·토큰 수), 401 `token_revoked`.
- 폐기된 토큰은 쓸 수 없고 기한에 정리 작업이 지운다. 재사용 표시(`reused_at`)가 있는 토큰은 기한과 관계없이 30일 남긴다
  (경보 대상). 사람이 목록에서 지우면 경보가 풀린다.
- 새 경보 **`token_reuse_detected`**("API 토큰 재사용 감지", critical, 리더, 대상 API 토큰): `reused_at`이 있는 토큰마다.

*심층 방어이지 인증이 아니다*: 클러스터 ID 묶기는 비밀이 아니다(CA 지문은 공개 값). 훔친 토큰을 가진 사람이 ID까지 알면
교체할 수 있다 — 그래도 그 순간 진짜 클러스터의 다음 교체·사용이 재사용으로 잡혀 계열이 끊기고 경보가 울린다.

## 4. 아이디·암호로 토큰 받기 — `POST /remotes/token`

본문 `{url, ca_fingerprint, username, password, otp?, expires_at? | no_expiry?}` → `{token, expires_at?, name}`(admin).

*왜 만들기·고치기 안이 아니라 따로인가*: (1) 웹 양식의 토큰 칸이 그대로 남고(받은 토큰이 그 칸에 들어감), 만들기·고치기의
확인·저장 길(토큰 검증, `If-Match`, 이름 규칙)을 그대로 쓴다. (2) 암호를 다루는 코드가 작은 처리기 하나에만 있다 —
`RemoteRequest`(deny_unknown_fields)는 암호 칸을 모르므로 실수로 저장될 길이 없다. (3) 고치기 대화상자에서도 같은 단추로
새 토큰을 받는다("고치기 → 새 토큰").

처리:

1. URL·지문 정규화, 이 클러스터 자신이면 400 `remote_is_local`. CA를 받아 지문과 견줌(§3.3).
2. 고정 CA로 `POST /auth/login`(이름에 `@`가 있으면 마지막 `@` 뒤를 `realm`으로 — LDAP 사용자 `alice@corp`).
   - 401 → 400 **`remote_login_failed`**(원격의 말), 429 → 429 `remote_too_many_attempts`(원격의 말). 다시 하지 않는다.
   - OIDC 영역(원격 400) → 400 `remote_login_failed`(그 말 그대로 — "IdP로 로그인").
3. `second_factor`가 있으면:
   - `enroll` → 400 `remote_second_factor_enroll`(원격에서 2단계 인증 등록을 먼저).
   - `methods`에 `totp`가 있고 `otp`가 있으면 `POST /auth/login/second-factor {totp}`(틀리면 400 `remote_login_failed`).
   - `totp`가 있는데 `otp`가 없으면 400 **`remote_otp_required`**(웹이 OTP 칸을 보인다).
   - `totp`가 없으면(패스키만) 400 **`remote_passkey_only`** — "원격 클러스터에서 API 토큰 만들기" 링크로 안내.
4. 같은 세션으로 `GET /cluster/features`: 원격이 `api-token-policy`를 알면 `POST /tokens {name, expires_at|no_expiry, rotatable:
   true, bound_cluster: 이 클러스터 ID}`, 모르면 `{name, expires_at}`(자동 교체 없음 — 기한 경보가 맡는다). 이름
   `remote-<이 클러스터 이름>`, 겹치면(409) `-2`…`-9`.
5. `POST /auth/logout`(실패 무시). 답에 토큰을 돌려준다 — 브라우저는 그것을 토큰 칸에 넣어 만들기·고치기로 보낸다.
6. 시간 제한 30초 전체.

암호·OTP: 요청 타입의 `Debug`가 가리고(`***`), `Zeroizing<String>`으로 받아 처리 뒤 지운다. 로그·감사·오류 메시지·응답에
넣지 않는다(원격 오류 메시지는 원격이 만든 것 — 암호를 담지 않는다). 감사는 `POST /remotes/token` 줄에 detail
`token obtained from <url> as <username>`만.

## 5. 경보 `remote_token_expiring`

"원격 토큰 만료 임박"(warning, 리더, 대상 새 종류 `remote`, 기능 `api-token-policy`, 칸 `days` 기본 14·1~365). 원격마다
`RemoteStatus.token`으로:

- 남은 기간 ≤ `days`이고 (교체 불가 토큰이거나 `token.error`가 있음 — 교체가 안 되거나 실패 중), 또는
- 계열 끝(`rotation_ends_at`)까지 30일 이하(사람이 다시 인증해야 함).

교체가 잘 되면 울리지 않는다. 이미 끝났거나 거절된 토큰은 상태 수집의 `remote_unauthorized` 길이 맡는다 — 그 메시지를
"고치기에서 새 토큰을 받거나 붙여 넣으세요"로 바꾼다.

## 6. 화면

- **설정 › 내 API 토큰 카드**: 이름 + "만료" 고르기: 30일·90일(기본)·1년·날짜 직접 고르기·없음(정책이 허락할 때만). 정책 최대를
  넘는 고르기는 숨긴다. "원격 연결용(자동 교체)" 칩(끄기 기본).
- **토큰 목록**: 만료 칸에 "기한 없음" 경고 칩, 이름 옆에 "자동 교체"·"교체됨"·"폐기됨" 칩.
- **설정 › 보안**: "API 토큰" 카드(최대 기한, 기한 없는 토큰 허용, 자동 교체 최대 기간).
- **보안 점검**: 클러스터 항목 `api-token-expiry`(무게 2, 경고형): 정책이 기한 없음을 허락하거나 기한 없는 토큰이 있으면 경고
  (수를 detail에).
- **연결(관리 › 전체 클러스터 › 연결)**: 빠른 카드·고치기 대화상자에 "아이디·암호로 토큰 받기" 펼침(아이디·암호·OTP·만료, "토큰
  받기" 단추). CA 지문을 확인해야 단추가 켜진다. 패스키 전용이면 링크 안내. 목록 상태 칸에 "토큰 만료 임박"·"토큰 교체
  실패" 칩, 원격 상태 카드에 띠.

## 7. 섞인 판

새 기능 상수 `api-token-policy`(bootstrap의 네 목록에 넣는다). 없는 노드가 있으면: 정책 설정·교체 가능 토큰 만들기·교체
끝점은 409, 새 경보 조건 규칙 만들기는 409, 기본 규칙은 모두 알 때 깐다. 만들기 기본 90일은 `k8s-integration` 기준(위).
`RemoteStatus.token`·`WhoAmI.token`은 옛 노드가 모르는 칸이지만 둘 다 `default`로 읽혀 무시된다. 데이터 형식 지문이 바뀐다.

## 8. 보안

| 위험 | 막는 것 |
|---|---|
| 비밀(토큰·암호·OTP)이 로그·감사·오류에 | `RemoteRequest`·`RemoteTokenRequest`·`RemoteSpec`·`RemoteClient` `Debug` 가림, `Authorization` 헤더 sensitive, 감사 detail은 이름·id만, 원격 오류 메시지는 원격 문구만(암호 없음) |
| 남의 토큰 교체 | 교체 끝점은 요청에 쓴 토큰만 다룬다(경로·본문에 대상 없음) |
| 교체로 권한 넓히기 | 같은 주인·같은 scope 복사, 본문에 범위 없음, 기한은 정책·계열 끝으로 자름 |
| 훔친 토큰의 끝없는 교체 | 교체된 토큰 재사용 = 계열 폐기 + critical 경보, 계열 최대 기간, 클러스터 ID 묶기(심층 방어) |
| 가짜 원격(중간자) | 모든 원격 호출은 사람이 확인한 지문의 CA 하나만 믿음, 지문이 다르면 암호를 보내기 전에 거절 |
| 암호 저장 | 요청에서만 쓰고 저장하지 않음 — `RemoteTokenRequest`의 `Drop`과 보낸 JSON 본문을 0으로 지움(zeroize), 응답 없음, `RemoteRequest`에 칸 없음 |
| 무차별 대입 | 원격의 시도 제한·잠금을 그대로(401에 다시 하지 않음), 이 클러스터 쪽은 admin 전용 + 30초 제한 |
| CSRF | 새 웹 끝점은 기존 쿠키 규칙(같은 출처·`Sec-Fetch-Site`)을 그대로 받는다. 원격 로그인 쿠키는 이 서버 메모리에만, 끝나면 로그아웃 |
| 저장 암호화 | `RemoteSpec.token`은 Raft에 평문(다른 연결 비밀과 같음). 기한·자동 교체·재사용 폐기로 새어도 오래 못 쓰게 한다. Raft 저장소 암호화는 후속 |

병합 전 보안 검토 결과는 구현 계획 문서 끝 "보안 검토"에 적는다.

## 범위 밖

- k8s 구성 요소 토큰의 자동 교체, Raft 저장소 암호화, 패스키로 원격 로그인(서버 사이 WebAuthn 불가), OIDC 영역 사용자의 원격
  토큰 받기(원격 웹에서 토큰을 만든다).
