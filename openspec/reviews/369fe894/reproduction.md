# 시험 조건과 재현 방법

`369fe894` · 2026-12-30 · macOS arm64 · Cargo 1.100.0 · Node.js 24.12.0 · QEMU 도구 11.1.3

`git archive`로 `07e2fcaf`와 `369fe894`를 별도 디렉터리에 풀었다. 두 빌드의 `CARGO_TARGET_DIR`을 분리하고 `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`, `CARGO_INCREMENTAL=0`, `RUST_TEST_THREADS=3`으로 실행했다. 로컬 모의 서버, 가상 노드와 저장소에 포함된 시험 자료만 사용했다. 설계 193의 Keycloak 실험과 두 노드의 12ms 관측값은 집계에서 제외했다.

## Q-2025

**웹 요청** · `web/src/rules/RuleBuilder.test.tsx`를 격리본에서 복사했다. `TREE_RULE`의 조건을 `realm_credential_expiring` 두 개의 `any`로 바꾸고 `days`를 30과 15로 두었다. 편집 화면에서 첫 조건을 366으로 변경하고 포커스를 옮긴 후 시트의 Save를 눌렀다. 모의 PUT 처리기에 한 번 도착한 요청의 `spec.condition`은 다음과 같았다.

```json
{"kind":"any","of":[{"kind":"realm_credential_expiring","days":366},{"kind":"realm_credential_expiring","days":15}]}
```

**서버 경계** · `crates/orbivisor-api/tests/alerts.rs`의 `Rig`에서 Slack 모의 대상을 만들었다. 단일 조건과 위의 OR 조건을 각각 0·1·365·366일로 바꿔 서로 다른 이름으로 `POST /alert-rules`에 전송했다. 단일·OR 양쪽에서 0일과 366일은 400 `invalid_request`, 1일과 365일은 201이었다.

웹은 편집 요청, API는 생성 요청을 각각 확인했다. 배포 서버와 실제 브라우저를 연결한 시험은 하지 않았다.

## Q-1502

`expiring_realm_credentials_raise_alerts`의 세 영역을 사용했다. 각각 5일 1시간 뒤 만료, 그 시각과 300일 1시간 뒤 만료의 토큰 두 개, 토큰 없음으로 설정했다. 단일 조건 규칙에 `nodes: ["absent-node"]`를 추가했다. 201로 규칙이 저장됐다. 모의 수신기에 `credentials on ending`과 5일 남음이 도착했다. 다른 두 영역은 그 알림에 없었다. 존재하지 않는 노드를 지정해도 해당 영역의 발송을 막지 않았다.

## D-1466과 D-1467

`tests/scim.rs`와 같은 모의 환경에서 SAML 영역을 등록하고 `api_tokens.max_days=7`, `rotation_max_days=0`으로 설정했다. `POST /realms/corp/scim-tokens`에 8일 1시간 뒤, 7일 12시간 뒤, 기한 생략 순서로 요청했다. 첫 요청은 400 `token_expiry_too_long`이었다. 두 번째는 201로 지정한 시각을 그대로 저장했다. 마지막은 201이고 기한은 발급 시각에서 604,800초 뒤였다.

토큰의 실제 값과 계정 정보는 기록하지 않았다.

## D-135

`default_safety_rules()`를 호출하니 57개 중 `warning` 35개, `critical` 22개였다. `default-realm-credential-expiring`은 `warning`, `for_secs=0`이었다. 안내서의 표는 규칙 2개를 묶어 적은 행을 포함한다. 표의 34행에 있는 이름 35개와 구현을 대조했다.

## Q-1991

`07e2fcaf`에서 `orbivisord`와 `orbivisorctl`을 빌드했다. `ORBIVISOR_UPGRADE_FROM`을 앞 판의 바이너리 디렉터리로 지정하고 신판의 `upgrade-it`을 실행했다. `saml-scim` 하나만 새 기능이고 `MIXED_CHECKED`에 포함된다. 세 노드의 순차 교체와 더 높은 빌드에서 작성한 자료 디렉터리 거절이 모두 통과했다. 교체 단계에서는 `realm add-saml`을 신판 노드에 요청하고 CLI 오류 코드가 `cluster_upgrading`인지 확인한다. HTTP 409는 `tests/saml_login.rs`에서 해당 기능 하나를 제외한 별도 시험으로 확인한다.

실제 앞 판에 SCIM 그룹을 저장해 읽게 하는 시험이나 배포 환경의 롤백은 수행하지 않았다. 위트니스 인계 시험의 구형 노드 동작은 `LeaderBridge`를 멈춘 모의 조건이다.

## 실행 범위

```sh
cargo test --locked --offline -j5 --no-fail-fast -p orbivisor-api -p orbivisor-types -p orbivisor-cluster -p orbivisord -p orbivisorctl -p orbivisor-peer --lib --bin orbivisord --bin orbivisorctl --test saml_login --test scim --test two_factor --test two_nodes --test ldap --test oidc --test oidc_login --test permissions --test alerts --test replication --test diagnose --test ai_diagnose_tools --test declarative_kinds_a --test witness --test voters --test three_nodes --test two_node
cargo test --locked --offline -j2 -p orbivisord --features metrics-it --test alerts -- --test-threads=1
cargo test --locked --offline -j4 -p orbivisord --features upgrade-it --test upgrade -- --nocapture --test-threads=1
```

`web`에서 오프라인 의존성을 설치한 뒤 다음 범위로 시험했다.

```sh
pnpm typecheck
node node_modules/vitest/vitest.mjs run --maxWorkers=2 src/{App.test.tsx,accounts/UsersPage.test.tsx,components/data-table/calm.test.ts,components/tables.test.ts,diagnose/DiagnosePage.test.tsx,i18n/i18n.test.ts,layout/AppLayout.test.tsx,realms/RealmsPage.test.tsx,pages/LoginPage.test.tsx,alerts,rules,accounts/create,realms/create,tasks,auth}
```

보조 시험은 위 격리본에만 추가했다. 기본 시험 건수와 겹치지 않게 [시험 집계](tests.tsv)에 분리했다.

## 시험 중 관찰한 변동

`crates/orbivisor-api/src/key_ring.rs`의 `key_files_are_sealed_with_the_tpm_and_replaced_after_a_tpm_reset` 시험은 첫 실행에서 예상한 `.cred` 파일 대신 기존 `.key` 파일이 남았다. 같은 실행 파일에서 `--exact`로 세 차례 반복한 결과 통과, 실패, 통과였다. 두 번째 실패는 약 5초가 걸렸다. 모의 명령의 제한 시간은 5초이지만 이 자료만으로 원인을 확정할 수 없다. 이 파일은 직전 제품 기준에서 변경되지 않았다. 실제 TPM은 사용하지 않았다.

API 단위 시험 실행 파일을 `--test-threads=2`로 다시 실행해 1,141개가 통과했고 규모·시뮬레이션 시험 3개는 제외됐다. 처음과 반복 결과를 [시험 집계](tests.tsv)에 따로 기록했다. macOS 링커는 일부 바이너리에서 큰 `__eh_frame`에 관한 경고를 냈다.
