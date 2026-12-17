# 계획 122 — API 토큰 기한·정책·자동 교체, 원격 연결의 아이디·암호로 토큰 받기 (구현 계획)

설계: [2026-12-17-plan122-remote-token-design.md](../specs/2026-12-17-plan122-remote-token-design.md). 브랜치 `feat/plan122`
(작업 트리 `~/ai-pjt/opLite-wt/ws122`).

## 122-1 형식(orbivisor-types)

- `node.rs`: 기능 상수 `API_TOKEN_POLICY = "api-token-policy"`, `FEATURES`에 넣기(+ orbivisord bootstrap의 네 목록).
- `auth.rs`: `ApiTokenSpec.rotation: Option<TokenRotation>`(`family`, `family_started_at`, `bound_cluster?`, `rotated_to?`,
  `rotated_at?`, `revoked_at?`, `reused_at?`), 상수 `ROTATION_GRACE_SECS = 600`, `REUSE_KEEP_SECS = 30일`, 도움 함수
  (`in_grace`, `reuse_at`, `rotation_name`).
- `settings.rs`: `ApiTokenPolicy {max_days, allow_no_expiry, rotation_max_days}` + `SettingsSpec.api_tokens`, `api_tokens()`.
- `remote.rs`: `RemoteStatus.token: Option<RemoteTokenState>`.
- `alert.rs`: 조건 `RemoteTokenExpiring {days}`·`TokenReuseDetected`, 대상 `SubjectKind::Remote`, `is_token_policy()`, 기본 규칙 둘.
- `baseline.rs`: 클러스터 항목 `api-token-expiry`(입력 `tokens_without_expiry`).
- 단위 시험: 직렬화 왕복, 이름 규칙, 기본값은 쓰지 않음, 경보 분류.

## 122-2 서버(orbivisor-api)

- `users.rs` `create_token`: `no_expiry`·`rotatable`·`bound_cluster`, 정책 검사(`token_expiry_required`·`token_expiry_too_long`),
  기본 90일. `TokenView.rotation`. `whoami`의 `token`·`token_policy`.
- 새 `token_rotation.rs`: `POST /auth/tokens/self/rotate`, 계열 폐기 `revoke_family`.
- `auth.rs` `authenticate`: 폐기·재사용 확인.
- `janitor.rs`: 재사용 표시 토큰 30일 남김.
- `settings.rs`: `api_tokens` 고치기(기능 검사, 범위 검사, 감사).
- 새 `remote_login.rs`: `POST /remotes/token`(고정 CA 로그인·2단계·토큰 만들기·로그아웃). `RemoteClient::anonymous`·
  `send_json`(상태·본문·Set-Cookie를 돌려줌).
- 새 `remote_tokens.rs`: 리더 반복(whoami·교체·Raft 쓰기·물러섬·감사), `fleet_collector::tick`·`remotes::refresh`가 `token` 칸을 보존.
- `alerts`: 두 조건 평가(엔진·트리), 기능 게이트, 대상 권한(`Remote` → 루트).
- `security_baseline`: 입력에 기한 없는 토큰 수.
- `authz_routes.rs`: 두 경로. `lib.rs` 경로.
- 시험(`tests/token_policy.rs`, `tests/remote_token.rs` — FakeStorage 불필요, 원격은 같은 시험 안의 두 번째 서버):
  정책 400들, 기본 90일, 교체(같은 scope·기한 자름), 유예 안 옛 토큰 OK, 유예 뒤 재사용 → 계열 폐기 + 경보, 교체된 토큰으로
  다시 교체 → 폐기, 다른 클러스터 ID 403, 교체 불가 403, 계열 최대 기간 403, `/remotes/token` 성공·OTP 필요·패스키 전용·틀린
  암호·지문 다름, 리더 교체가 spec 토큰을 바꿈, `remote_token_expiring`.

## 122-3 CLI(orbivisorctl)

- `token create --expires <30d|90d|1y|never|RFC3339>`, `--rotatable`. 목록에 EXPIRES 칸.

## 122-4 웹

- `accounts/create/token.tsx`: 만료 고르기·날짜·자동 교체 칩, `whoami.token_policy`.
- `TokensPage.tsx`: 칩들. `TwoFactorPages` 보안 화면에 "API 토큰" 카드.
- `remotes/create/remote.tsx`·`RemotesManagePage.tsx`: "아이디·암호로 토큰 받기"(공용 조각 `RemoteLoginFields.tsx`), 상태 칩.
- `RemotesPage.tsx` 카드 띠, `i18n` 경보 이름·오류 코드·`remote_unauthorized` 문구, 규칙 트리 목록.
- vitest·tsc·eslint·prettier.

## 122-5 문서·실험실

- `docs/guide/backup.md` "원격 클러스터", `docs/guide/access.md` 토큰, `docs/index.md`, README 계획 수.
- svc01 시험, 실험실 배포, 원격 흐름(두 번째 클러스터 — 아래 "실험실" 참고), 스크린숏 `shots-p122/`.

## 보안 검토

병합 전 따로 읽은 검토(코드만 보고 — 비밀·권한·재사용·CA 고정·암호·속도 제한·CSRF). 높음은 없었다.

| # | 찾은 것 | 고침 |
|---|---|---|
| M1 | 계열 폐기가 목록을 한 번만 훑어(판 확인 없이 씀) 그 사이 교체가 만든 새 토큰이 폐기를 빠져나갈 수 있음 | 폐기는 바꿀 것이 없을 때까지 다시 훑고(최대 3번), 교체는 끝에 계열이 폐기됐는지 다시 읽어 그렇면 새 토큰을 지우고 401 `token_revoked` |
| M2 | 폐기·유예가 지난 토큰이 지우지 않고 남아(재사용 감지) 인증 밖의 권한 색인·AI 차례 확인이 그대로 권한을 줌 | `ApiTokenSpec::usable(now)`(만료·폐기·유예) — 권한 색인은 빈 색인, AI 차례는 401 |
| M3 | 교체가 사용자 토큰 수 한도를 보지 않아 교체를 되풀이해 저장소를 불릴 수 있음 | 교체도 `MAX_USER_TOKENS`(100) 한도 — 넘으면 409 `too_many_tokens` |
| M4 | 리더의 교체가 20초 시간 제한 안에서 새 토큰 쓰기(최대 63초 물러섬)까지 해, 끊기면 새 토큰을 잃고 다음 차례가 교체된 토큰으로 다시 교체해 계열 폐기 | 시간 제한은 whoami에만. whoami가 `rotated`(이미 교체됨)를 알려 리더는 다시 교체하지 않고 `error`로 경보 |
| L1 | 암호·OTP 본문을 지우는 것이 요청이 끝난 뒤라 시간 제한으로 끊기면 지우지 않음 | 본문을 `Drop`에서 지우는 감싸개(`SecretBody`)로. 직렬화한 요청 버퍼는 남는다(할 수 없음 — 알려진 잔여 위험) |
| L2 | 원격의 오류 문구가 상태 `error`·감사에 들어감 | 그대로(고정 CA의 원격 문구, 비밀 없음, 웹은 글로만 보임) |

문제없음으로 본 것: 비밀이 로그·감사·응답·`Debug`에 없음, 교체는 요청에 쓴 토큰만(주인·범위·울타리·레이블 복사, 기한은 정책·계열 끝으로
자름), `/remotes/token`은 루트 `cluster.admin` + 핸들러 권한, 동시 교체는 하나만 성공(판 확인), 폐기를 되돌리는 길 없음, 비밀이 맞은
뒤에만 재사용으로 봄(인증 없이 남의 계열을 폐기 못 함), 모든 원격 호출이 저장한·확인한 CA 하나만 믿음(시스템 루트 없음, 지문을
견주기 전에 암호를 보내지 않음), 401에 다시 하지 않음(잠금은 원격), 쿠키 요청은 기존 출처 확인, 웹은 암호를 저장하지 않음
(`autoComplete="new-password"`).

남는 것: 새 토큰을 잃으면(원격 응답이 끊김 등) 옛 토큰은 유예 뒤 상태 수집이 쓰면서 재사용으로 보여 계열이 폐기되고
`token_reuse_detected`가 울린다 — 사람이 고치기에서 다시 받는다(드묾, 감사에 남음).
