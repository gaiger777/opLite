# 계획 193 설계: SAML 로그인과 SCIM 프로비저닝

상태: 설계(2026-12-30). 앞 설계: 계획 35(LDAP 영역), 36(OIDC SSO), 62(폴더·외부 그룹·2단계 인증), 127(로그인 정책), 172(비밀 잠그기).
로드맵(12-26) 7번의 첫 부분이다. CephFS·RGW는 계획 194, RBD 미러링 DR은 계획 195로 나눈다(서로 기대지 않는다).

## 1. 지금과 목표

지금 외부 사용자는 LDAP이나 OIDC로 로그인하고, 역할과 그룹은 **로그인할 때만** 다시 본다. 회사를 떠난 사람의 세션은 최대 12시간, API 토큰은
기한까지 살아 있다. SAML만 되는 IdP(ADFS, 오래된 사내 SSO)는 쓸 수 없다. 처음 로그인하기 전의 사용자에게는 권한을 줄 수 없다.

목표:

1. SAML 2.0 IdP로 로그인한다.
2. IdP가 SCIM 2.0으로 사용자와 그룹을 밀어 넣는다. IdP에서 끄거나 그룹에서 뺀 것이 **그 요청이 끝나는 순간** 모든 노드의 세션·API 토큰·열린
   콘솔에 닿는다.

견줌(2026-12-30 확인: Broadcom KB 416145·419291·424497·443943, Proxmox 로드맵):

| | VCF 9.1 Identity Broker | Proxmox VE 9 | 이 설계 |
|---|---|---|---|
| SAML·SCIM | 있음. 따로 배포하는 구성 요소(VCF Services Runtime), 9.0 → 9.1은 지우고 다시 만듦 | 없음(PAM·PVE·LDAP/AD·OIDC) | 노드에 들어 있음. 배포할 것 없고, 어느 노드나 받는다 |
| 로그인 이름과 프로비저닝한 이름이 다를 때 | "Access Denied" | — | 어느 이름을 받았고 무엇이 다른지 감사 로그에 적고, 프로비저닝되지 않은 사용자의 이름은 영역 화면에도 보인다 |
| 끈 사용자의 세션·토큰 | 문서에 없음 | — | 그 요청에서 끊는다(열린 콘솔은 5초 안) |
| 로그인 전 권한 주기 | SCIM이면 됨 | 안 됨 | 됨 |
| IdP에서 시작한 로그인 | 됨(로그인 CSRF를 스스로 막아야 함) | — | 됨. 받은 응답은 버리고 우리 쪽에서 다시 시작한다 |
| IdP 서명 인증서 만료 | 만료되면 로그인이 안 됨 | — | 30일 전부터 경보, 새 인증서를 미리 함께 등록(최대 4개) |

하지 않는 것: 우리가 IdP가 되기, SAML 로그아웃(SLO), 암호화된 Assertion(응답은 이미 TLS로 온다. 켜져 있으면 무엇을 꺼야 하는지 알린다),
서명한 AuthnRequest, HTTP-Artifact, SCIM `/Bulk`·정렬·비밀번호, 로컬 사용자 끄기, LDAP 영역의 SCIM(디렉터리를 로그인 때 직접 본다).

## 2. 갈래와 고른 것

**SAML 검증.** (가) `samael` — libxml2·xmlsec1·OpenSSL을 노드 패키지에 더한다. (나) `saml-rs`/`bergshamra` — 순수 Rust지만 1.0 전이고
`rsa` 크레이트(RUSTSEC-2023-0071, 고친 판 없음)를 끌어온다. (다) **직접** — 이미 있는 `roxmltree`·`ring`으로 우리가 받는 꼴만. WebAuthn(계획
62)과 JWT(계획 36)도 이렇게 했다. (다)를 고른다. 전체 XML 서명 규격이 아니라 로그인에 쓰이는 한 꼴만 받으므로 코드가 작고, 받지 않는 것은 모두 거절이다.

**SCIM 그룹을 어디에.** (가) 로컬 그룹(`Kind::Group`)으로 만든다 — 이름 규칙이 다르고 관리자가 고친 멤버와 부딪친다. (나) 영역 스펙 안에 —
SCIM 요청이 역할 매핑과 같은 기록을 쓴다. (다) **새 종류 `ScimGroup`에 이름만 두고, 누가 들었는지는 사용자 기록에** 둔다. (다)를 고른다.
사용자 기록 하나를 한 번 쓰면 멤버십·역할·외부 그룹·세션 끊기가 함께 바뀌므로 반만 적용된 상태가 없다. 역할 매핑(`roles.groups`)과 로컬 그룹의
"외부 그룹 연결"은 지금 있는 것을 그대로 쓴다.

## 3. 자료

기능 `saml-scim`(모든 노드가 알릴 때만 쓴다 — 옛 노드는 새 칸을 풀지 못한다. 아니면 409 `cluster_upgrading`).

```
RealmBackend::Saml(SamlRealm {
  idp_entity_id: String,          // 1~1024자. Assertion의 Issuer와 글자 그대로 같아야 한다
  sso_url: String,                // https만. HTTP-Redirect로 보낼 곳
  certificates: Vec<String>,      // PEM 1~4개. 이 키로 한 서명만 받는다
  sp_entity_id: Option<String>,   // 없으면 "urn:orbivisor:<영역 id>"
  username_attribute: Option<String>, // 없으면 NameID
  groups_attribute: String,       // 기본 "groups"
})
RealmSpec.scim: Option<ScimAccess { tokens: Vec<ScimToken { id, secret_hash, created_at, expires_at }> }>  // 1~2개, 없으면 꺼짐
RealmStatus.scim_last_request_at: Option<u64>   // 10분에 한 번까지(적을 때마다 영역의 revision이 오른다)
UserSpec.scim: Option<ScimUser {
  active: bool, external_id, display_name, given_name, family_name, email: Option<String>, groups: Vec<Uuid> }>
Kind::ScimGroup { realm: Uuid, display_name: String, external_id: Option<String> }
```

영역 본문에는 저장하지 않는 `metadata_xml`이 있다. 주면 서버가 `idp_entity_id`·`sso_url`·`certificates`를 채운다(함께 준 칸이 이긴다).

**끌어낸 값.** SCIM 사용자의 `external_groups`는 든 그룹의 `display_name`과 `external_id`를 모은 것이고, `role`은 영역의 역할 매핑이 거기서 고른
것이다(맞는 것이 없으면 `none` — 폴더 권한만으로 일할 수 있다). 하나의 함수 `derive(user, groups, realm)`가 셈하고, 다음 때 다시 맞춘다: 멤버십이
바뀔 때, 그룹 이름이 바뀌거나 지워질 때, 영역의 역할 매핑이 바뀔 때, 그리고 리더의 정리 작업(중간에 끊긴 것을 아문다).

그룹의 이름은 영역 안에서 하나뿐이다(대소문자·앞뒤 공백 무시, 겹치면 409 `uniqueness`). Entra ID는 같은 표시 이름의 그룹을 여럿 둘 수 있으므로,
겹침을 받으면 이름이 같은 다른 그룹이 매핑된 역할을 얻는다. 표시 이름과 `externalId`는 한 이름 공간이다(역할 매핑이 둘 다로 가리킬 수 있어서).
리소스 이름은 그룹의 id다(이름을 바꿀 수 있게). 쓰기 전에 겹침을 보고, 동시에 써져 겹친 것은 `derive`가 먼저 만든 그룹에만 그 이름을 준다.

## 4. SAML 로그인

`GET /auth/saml/{realm}/start` → 상태 쿠키 `orbivisor_saml`(서명, 10분, `SameSite=None; Secure` — IdP가 다른 사이트에서 POST로 돌려보낸다)에
요청 id와 ACS 주소를 넣고 IdP로 302(HTTP-Redirect, DEFLATE). NameIDPolicy는 보내지 않는다(IdP 설정을 따른다).

`POST /auth/saml/{realm}/acs` ← IdP의 `SAMLResponse`(HTTP-POST). 성공하면 세션 쿠키와 함께 `/`로, 실패하면 `/login?error=<코드>`로 303.

`GET /auth/saml/{realm}/metadata` → IdP에 넣을 SP 메타데이터(entityID, ACS). 비밀이 없고, 없는 영역과 SAML이 아닌 영역은 같은 404다.

**응답 확인.** 순서대로, 하나라도 어긋나면 거절한다.

1. 본문 256 KiB, XML 노드 1만 개, 이름공간 접두사 64가지, 한 요소의 속성 128개까지. 접두사와 속성은 파싱하기 전에 원본 글에서 센다(파서가 요소마다
   서로 견주어 제곱으로 느려진다). DTD가 있으면 거절. 루트는 `samlp:Response` 2.0, 상태 `Success`.
2. Assertion은 정확히 하나. `EncryptedAssertion`이 있으면 거절(까닭을 적는다).
3. 서명은 Response의 바로 아래나 그 Assertion의 바로 아래에 하나. `Reference`는 하나이고 `URI`는 그 부모의 `ID`이며, 그 `ID`는 문서에서 한 번만
   나온다. 변환은 enveloped-signature와 exclusive C14N 둘만, 정규화는 exclusive C14N(주석 없음)만, 해시는 SHA-256·384·512, 서명은
   RSA(2048비트 이상)·ECDSA(P-256·P-384)와 그 해시만. SHA-1은 거절. 키는 영역에 등록한 인증서의 것만 쓰고 `KeyInfo`는 보지 않는다.
4. **확인한 바이트만 읽는다.** 서명 확인에 쓴 정규화 바이트를 다시 파싱하고, 이름·그룹·조건은 그 결과에서만 읽는다. 서명 밖의 조각을 읽을 길이
   없으므로 서명 감싸기(XSW), 주석으로 이름 자르기, 파서 차이가 통하지 않는다. `SignedInfo`도 정규화한 바이트를 다시 파싱해 읽는다.
   서명을 확인하기 전에 정규화하는 `SignedInfo`는 노드 100개, `PrefixList`는 64개까지다.
5. `Issuer` = `idp_entity_id`. `AudienceRestriction`이 있어야 하고 SP entityID가 들어 있다. bearer 확인의 `Recipient` = 쿠키의 ACS 주소,
   `InResponseTo` = 쿠키의 요청 id, `NotOnOrAfter`가 있고 지나지 않았다. `Conditions`의 앞뒤 시각(시계 차 3분). 모르는 조건은 거절.
   `AuthnStatement`가 있어야 한다. `SessionNotOnOrAfter`가 있으면 세션이 그보다 오래 살지 않는다.
6. 한 번만 쓴다: 요청 id의 해시를 이름으로 만료된 세션 표시를 저장소에 만든다. 이미 있으면 되풀이다. 정족수가 없으면 노드 메모리로만 본다
   (장애 때 관리자가 들어오는 길은 OIDC와 같이 남긴다).

**이름.** `username_attribute`(Name이나 FriendlyName) 또는 NameID → OIDC와 같은 규칙의 `<이름>@<영역>`. 사용자는 `"<IdP entityID> <NameID>"`에
묶는다(OIDC의 `subject`와 같다). `transient` NameID는 로그인마다 바뀌므로 거절하고 까닭을 적는다.

**IdP에서 시작한 로그인.** `InResponseTo`가 없는 응답은 내용을 믿지 않고 버린 뒤 `/auth/saml/{realm}/start`로 보낸다. IdP에 이미 로그인되어
있으므로 사용자에게는 한 번에 들어가는 것으로 보이고, 남의 응답으로 로그인시키는 공격은 통하지 않는다. `InResponseTo`가 있는데 쿠키가 없으면
되돌리지 않고 실패다(쿠키가 막힌 브라우저에서 돌지 않게). 다시 시작했다는 표시를 쿠키에 두어, 다시 시작한 로그인의 응답에도 `InResponseTo`가 없으면
실패로 끝낸다(늘 적지 않는 IdP에서 돌지 않게).

## 5. SCIM

경로는 `/api/v1/scim/v2/{realm}/…`: `ServiceProviderConfig`, `ResourceTypes`, `Schemas`, `Users[/{id}]`, `Groups[/{id}]`. OIDC·SAML 영역에만 켠다.

**토큰.** `opl_scim_<영역 id>_<토큰 id>_<비밀>`. 해시만 저장하고 한 번만 보인다. 기한은 기본 365일(API 토큰 정책의 최대를 넘지 못한다),
둘까지 겹쳐 둘 수 있어 끊지 않고 바꾼다. 이 토큰은 그 영역의 SCIM 경로에만 통하고, 다른 API에서는 401이다. API 토큰은 SCIM 경로에서 401이다.

**사용자.**

- `POST /Users`: `userName` → `<이름>@<영역>`. 이미 로그인한 적이 있어 사용자가 있으면(SCIM 표시 없이) 그 사용자를 이어받는다(id·권한·토큰이 남는다).
  SCIM 사용자가 있으면 409 `uniqueness`.
- `active: false`: 사용자 기록 한 번의 쓰기로 `active`를 내리고 세션 세대를 올린다. 모든 노드가 요청마다 이 기록을 읽으므로 세션과 API 토큰이
  곧바로 401이고, 권한 색인에서도 빠져 열린 콘솔이 다음 확인(5초)에 닫힌다. 토큰은 지우지 않는다: 휴직처럼 잠시 끈 사람은 다시 켜면 그대로다.
- `DELETE`: 관리자의 사용자 삭제와 같은 길(토큰·2단계 인증·grant·화면 설정·세션까지).
- 바꾸는 이름(`userName`)은 받지 않는다: 409 `mutability`. 이름이 곧 리소스 이름이라 감사 기록과 권한의 뜻이 바뀐다. IdP에서는 뺐다가 다시 넣는다.

- **이름을 다시 쓴 다른 사람.** 꺼진 사용자의 `externalId`를 다른 값으로 바꾸는 요청은 409 `uniqueness`다. 앞사람의 API 토큰과 권한이 새 사람에게 이어지지
  않게, 관리자가 옛 사용자를 지운 뒤 다시 넣는다. `externalId`를 빼고 보내면 꺼진 채로 두는 요청에는 옛 값을 남기고, 켜는 요청은 거절한다. 켜진 사용자의 `externalId`는 바꿀 수 있다(IdP에서 속성 매핑을 바꾸면 모두의 값이 바뀐다).

**그룹.** 만들기·이름 바꾸기·지우기·멤버 넣고 빼기. 멤버는 이 영역의 SCIM 사용자만. 그룹 1,000개, 한 사용자의 그룹 200개까지. 사용자는 영역마다 10,000명까지.

**필터**는 `속성 eq "값"`을 `and`로 이은 것(`userName`·`externalId`·`displayName`·`id`·`active`·`members`). 다른 것은 400 `invalidFilter`. 쪽 나누기는
`startIndex`·`count`(최대 200). `excludedAttributes=members`를 안다. PATCH는 Entra의 버릇(대문자 `Replace`, 글로 적은 `"False"`, `path` 없는
값 묶음)을 받고, 우리가 두지 않는 속성은 버리고 성공으로 답한다(그 밖의 바꾸기가 막히지 않게).

**SCIM을 켠 영역의 로그인.** 그룹과 역할은 SCIM이 정하고 로그인 때 온 그룹은 보지 않는다. 프로비저닝되지 않은 사람은 로그인하지 못한다(403
`not_provisioned`), 꺼진 사람도 같다. 켜기 전부터 있던 사용자의 세션과 토큰은 그대로 두고, 아직 프로비저닝되지 않은 사용자의 수와 이름을
영역 화면에 보인다(한꺼번에 끊으면 IdP의 첫 동기화가 끝나기 전에 모두가 멈춘다).

## 6. API·CLI·웹

- `POST /realms`·`PUT /realms/{key}`: `backend.kind = "saml"`. PUT은 SCIM 설정을 바꾸지 않는다.
- `POST /realms/{key}/scim-tokens`(처음 만들면 SCIM이 켜진다. 비밀은 이 응답에만), `DELETE /realms/{key}/scim-tokens/{id}`(마지막이면 꺼진다),
  `GET /realms/{key}/scim`(토큰 기한, 마지막 요청, 사용자·꺼진 사용자·프로비저닝되지 않은 사용자·그룹과 저마다의 역할).
- 영역 시험: SAML은 인증서와 그 기한을 보인다. 노드는 IdP에 연결하지 않으므로(브라우저만 간다) 주소에 닿는지는 보지 않는다.
- CLI `realm add-saml`·`set-saml`(`--metadata-file` 또는 칸 하나씩), `realm scim status|create-token|delete-token`.
- 웹: 영역 만들기에 SAML 종류(IdP 메타데이터 붙여 넣기, 우리 쪽 entityID·ACS 주소 복사, 메타데이터 받기), 영역 행의 "프로비저닝"(토큰 만들기,
  SCIM 주소, 동기화 상태, 그룹마다의 역할). 사용자 목록에 "비활성(IdP)" 표시.
- 선언형(`Realm`): SAML 칸은 그대로 선언하고, SCIM 토큰은 서버 칸이라 내보내지도 바꾸지도 않는다. `metadata_xml`은 받지 않는다(저장하지 않아 드리프트를
  볼 수 없다).
- 경보 `realm_credential_expiring`(warning, 30일): SAML 인증서가 모두 그 안에 만료되거나 SCIM 토큰이 모두 만료되는 영역.

## 7. 보안

지킬 것: 관리자 역할을 포함한 모든 외부 사용자의 신원.

| 위협 | 막는 것 |
|---|---|
| 응답 위조·서명 감싸기·주석 자르기 | §4의 3·4. 확인한 바이트만 읽는다 |
| 약한 알고리즘, 응답이 들고 온 키 | 허용 목록, `KeyInfo`를 보지 않음 |
| 응답 되풀이·훔쳐 쓰기 | 쿠키에 묶인 `InResponseTo`, `Recipient`, 짧은 `NotOnOrAfter`, 클러스터에서 한 번만 |
| 남의 계정으로 로그인시키기(로그인 CSRF) | 요청하지 않은 응답은 쓰지 않음 |
| 다른 서비스에 준 응답 | `Audience`. SP entityID의 기본값이 영역마다 다름 |
| XML 폭탄·큰 본문·CPU 묶기 | DTD 거절, 크기·노드 수·깊이·접두사·속성 제한, 확인은 API 실행기 밖(`spawn_blocking`)에서 |
| 열린 리디렉트 | `RelayState`를 쓰지 않는다. 늘 `/`로 간다 |
| SCIM 토큰이 샘 | 그 영역의 외부 사용자와 그룹에만 닿는다. 로컬 사용자, 다른 영역, 역할 매핑은 바꾸지 못한다. 다만 **매핑된 역할까지는 줄 수 있다** — 화면에 그 역할을 적는다. 해시만 저장, 기한, 경보, 감사 |
| SCIM 토큰 맞혀 보기 | 비밀 256비트, 같은 시간 비교. 실패를 IP마다 세지는 않는다(맞혀 볼 수 없는 길이이고, 세면 같은 주소의 사람 로그인까지 막힌다) |
| IdP가 관리자를 모두 끔 | SCIM을 켤 때 로컬 관리자가 하나는 있어야 하고, 켜져 있는 동안 마지막 로컬 관리자는 지우거나 내릴 수 없다(409 `local_admin_required`). 끈 관리자는 남은 관리자로 세지 않는다 |
| SCIM이 정한 역할을 관리자가 내려도 말없이 되돌아감 | 역할 바꾸기를 409 `role_from_scim`으로 거절한다 |
| 이름이 같은 그룹으로 역할 얻기 | 영역 안에서 그룹 이름은 하나 |
| 개인 정보 | 이름·메일·표시 이름만. 사용자 목록처럼 루트 `cluster.admin`만 읽고, watch로 내보내지 않는다 |

감사: SCIM 요청의 주체는 `scim:<영역>`(`:`이 있어 사용자 이름과 겹치지 않는다)이고, 무엇을 바꿨는지(끔, 그룹, 역할 앞 → 뒤)를
한 줄로 적는다. SAML 실패는 까닭을 감사와 로그에, 화면에는 코드만 보인다.

## 8. 시험

- 정규화·서명: `xmlsec1`로 만든 시험 자료(RSA·ECDSA, Response 서명·Assertion 서명, Keycloak·Entra·Okta·ADFS 꼴의 이름공간)와, 손으로 만든 공격:
  XSW 8가지, 주석 끼우기, `ID` 겹침, `Reference` 둘, 모르는 변환, SHA-1, `KeyInfo`의 다른 키, DTD.
- 흐름: 되풀이, 다른 요청의 쿠키, 다른 영역, 만료, `Audience` 없음, 요청하지 않은 응답, 섞인 판(409).
- SCIM: Entra·Okta가 보내는 요청 꼴 그대로, 끄면 다른 노드의 세션·토큰·콘솔이 끊기는지(두 노드 시험), 정리 작업이 아무는지.
- 실제 IdP: Keycloak(컨테이너)을 이 Mac에 띄우고 실험실 클러스터에 SAML로 로그인. SCIM은 Keycloak에 없으므로 `curl`로 Entra의 순서를 따라 한다.
  Entra·Okta 실물은 계정이 없어 확인하지 못한다(문서에 적는다).

## 9. 작업

1. 형식: `SamlRealm`·`ScimAccess`·`ScimUser`·`ScimGroup`, 기능 `saml-scim`, 새 종류 등록.
2. `saml_xml.rs`: exclusive C14N, 서명 확인.
3. `saml.rs`·`saml_login.rs`: 메타데이터, 요청, 응답 확인, 끝점 셋.
4. 로그인 뒤의 공통 길(`external_login`): SCIM 영역과 아닌 영역, 꺼진 사용자(`principal_for`·`session_login`·권한 색인).
5. `scim.rs`·`scim_sync.rs`: 끝점, 토큰, 끌어내기와 정리 작업.
6. 경보, 감사 이름, 시험 동작, CLI.
7. 웹과 문구(ko·en).
8. 안내서(`docs/guide/access.md`), 이 문서의 결과, 보안 검토, 두 노드 시험, 실험실 확인.

## 10. 결과

**Keycloak 26(2026-12-30, Mac의 개발 서버 한 노드).** Keycloak의 메타데이터를 그대로 넣어 만든 영역과 브라우저처럼 따라가는 스크립트로 확인.

- 로그인: SP에서 시작, IdP에서 시작(받은 응답을 버리고 우리 쪽에서 다시 시작 → 비밀번호를 다시 묻지 않고 들어감). `groups` 속성에서 운영자 역할을 받음.
  역할 매핑이 없는 사용자는 `no_role`.
- 거절: 같은 브라우저에서 되풀이한 응답, 쿠키 없는 브라우저의 응답, SHA-1 서명, 두 번 이어 온 `InResponseTo` 없는 응답.
- 서명 꼴: RSA-SHA256·SHA512, Response만·Assertion만·둘 다. 주석을 남기는 exclusive C14N(`#WithComments`)은 거절(§4의 3).
- SCIM: 토큰을 만들자 프로비저닝되지 않은 사용자는 `not_provisioned`, 넣은 사용자는 SCIM 그룹의 역할로 들어감. Entra 꼴(`Replace`, `"False"`)로 끄자
  세션이 곧바로 401이고 다시 로그인하지 못함.
- 받아들이는 가장 무거운 XML(시험 `the_worst_accepted_xml_is_cheap`, 최적화하지 않은 빌드): 파싱 0.28초, 정규화 1.16초.

**실험실 0.1.53(2026-12-30, 노드 둘 + 같은 Keycloak).** 위의 확인이 그대로 모두 통과했고, 노드 사이를 더 봤다.

- 노드 1에서 로그인하고 만든 API 토큰이 노드 2에서도 됨. SCIM으로 노드 2에서 끄자 12ms 뒤 두 노드의 세션과 토큰이 모두 401.
- 확인에 쓴 영역·사용자·토큰은 지웠고, 업그레이드 뒤 FT VM은 다시 보호됨.
- 확인하지 못한 것: Entra ID·Okta·ADFS 실물(계정이 없음).
