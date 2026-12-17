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

(병합 전에 채운다)
