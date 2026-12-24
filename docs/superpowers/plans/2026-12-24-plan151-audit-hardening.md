<!-- 상태: 완료 -->
# Orbivisor 계획 151: 감사 기록 강화

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans (Native, 151-4만 따로 동시에). 단계는 `- [ ]`로 센다.

**Goal:** 감사 줄마다 노드 키 서명, 저장 실패를 알리고 고르면 막기, 기간 보존, 감사 전용 역할.

**Architecture:** 서명·확인은 `orbivisor-types`(API와 서버 없는 CLI가 함께 씀), 쓰기·실패·보존은 `orbivisor-api`의 감사 쓰기 스레드 하나, 막기는
`authz_routes::layer`. 클러스터 설정은 닻 지킴이(`audit_anchor`)가 회차마다 읽어 쓰기 스레드에 넘긴다.

**Tech Stack:** Rust(ring ECDSA P-256, x509-parser), axum, React/TS.

**Spec:** [specs/2026-12-24-plan151-audit-hardening-design.md](../specs/2026-12-24-plan151-audit-hardening-design.md)

## Global Constraints

- 기능 이름 `audit-hardening`(`node::AUDIT_HARDENING`). 옛 노드가 있으면 409 `cluster_upgrading`. 줄 서명·다시 쓰기는 기능과 상관없이 한다.
- 기본 `on_failure = continue`. `retention_days` 90~3650, 정한 뒤 `null` 400. 새 클러스터 365, 기존 클러스터는 바꾸지 않음.
- 90일이 안 된 기록은 어떤 길로도 자동으로 지우지 않는다. 디스크 바닥 `max(2 GiB, 5 %)`, `continue`의 쓰기 멈춤 512 MiB.
- 서명 앞말 `orbivisor-audit-v1\n`, 칸 차례 `…,"sig":"<86자>","hash":"<64자>"}`.
- 없는 칸은 직렬화하지 않는다. 옛 확인기가 새 로그를 문제없이 확인해야 한다.
- HA·스케줄러·예약 작업·Task·노드 사이 RPC는 감사 실패로 막히지 않는다.

## Review Focus

1. 노드가 떠났다 다시 합류(같은 id, 새 키, 옛 로그 남음) → 경보 없음, 옛 키는 `trusted: false`로만 → 151-1.
2. 노드 하나인 클러스터에서 `block` + 디스크 바닥 → 로그인하고 `continue`로 되돌릴 수 있음 → 151-2.
3. 보존 중 전원이 나감(`audit.expired` 뒤 삭제 전, 번호 밀기 도중) → 다시 켜도 `missing` 없음, 모든 줄이 읽힘 → 151-3.
4. 시계가 뒤로 감 → 파일을 일찍 지우지 않음(파일의 가장 새 시각과 견줌), 확인은 `seq`로만 차례를 봄 → 151-3.
5. 감사가 꺼진(`enabled = false`) 노드에서 `block` 켜기 → 409 `audit_not_ready`와 노드 이름 → 151-2.

## 단계

### 151-1 서명과 확인

**Files:** Create `crates/orbivisor-types/src/audit_sign.rs`; Modify `orbivisor-types/src/{audit_chain,audit,node}.rs`, `orbivisor-api/src/{audit,audit_anchor}.rs`,
`orbivisor-peer/src/{audit,server,client}.rs`, `orbivisord/src/member.rs`, `orbivisorctl/src/{cli,audit_verify}.rs`.

**Produces:**
- `audit_sign::LineSigner::new(key_pem: &str, cert_pem: &str) -> Result<LineSigner, SignError>`, `.sign(&self, body: &[u8]) -> String`, `.fingerprint() -> &str`(`sha256:<hex>`, SPKI), `.cert_pem()`.
- `audit_sign::KeyCert::parse(pem: &str) -> Result<KeyCert, SignError>`(PEM 16 KiB·인증서 하나·P-256만), `.verify(body, sig) -> bool`, `.trusted(ca_pem, node: Uuid, at_ms) -> Result<(), SignError>`.
- `audit_chain::seal(entry, seq, prev, signer: Option<&LineSigner>)`.
- `audit_chain::Trust { ca_pem: Option<String>, node: Option<Uuid>, fingerprint: Option<String>, every_signature: bool }`, `ChainVerifier::with_trust`.
- `AuditAnchor.key: Option<String>`, `ChainReport.keys: Vec<ChainKey { fingerprint, from_seq, trusted }>`, `ChainProblemKind::{BadSignature, Unsigned, UnknownKey}`.
- `AuditConfig.signer: Option<Arc<LineSigner>>`.

- [x] 시험 먼저(`audit_sign`, `audit_chain`): `old_verifier_accepts_a_signed_line`(지금 `classify`의 바이트 규칙 복사본으로 `intact`), `an_edited_signed_line_with_a_new_hash_is_bad_signature`, `a_line_signed_by_another_nodes_key_is_unknown_key`, `an_expired_cert_is_fine_for_lines_written_while_valid`, `a_rejoined_node_with_a_new_key_and_ca_has_no_problem_and_an_untrusted_old_key`, `unsigned_middle_lines_are_covered_but_an_unsigned_tail_is_unsigned`, `a_key_notice_with_a_bad_certificate_is_refused`.
- [x] 쓰기 시험(`audit.rs`): `each_file_starts_with_a_key_notice`(회전 둘 뒤 파일 하나씩 `verify_files`로 확인), `the_key_notice_is_not_repeated_on_restart_with_the_same_cert`.
- [x] 구현 → `cargo test -p orbivisor-types audit`, `cargo test -p orbivisor-api --lib audit`, `cargo test -p orbivisorctl audit` 통과 → 커밋.

### 151-2 실패 상태와 막기

**Files:** Modify `orbivisor-api/src/{audit,audit_anchor,authz_routes,settings,error}.rs`, `orbivisor-api/src/alerts/{trees,engine}.rs`, `orbivisor-types/src/{settings,alert,audit_chain}.rs`, `orbivisord/tests/upgrade.rs`; Test `orbivisor-api/tests/audit.rs`.

**Produces:**
- `settings::AuditSettings { on_failure: AuditOnFailure, retention_days: Option<u32> }`(`SettingsSpec.audit: Option<AuditSettings>`), `AuditOnFailure::{Continue, Block}`.
- `AuditLog::failing(&self) -> Option<AuditFailing { since: u64, reason: AuditFailReason }>`, 까닭 `write|sync|stopped|overflow|disk|disabled`; `AuditAnchor.failing`.
- `AuditLog::set_policy(&self, AuditPolicy { on_failure, retention_days })`.
- `authz_routes::audited(method, template) -> bool` — 미들웨어 목록과 따로 적는 `GET` 모두. 경보 조건 `audit_write_failed`.

- [x] 쓰기 시험: 파일을 `Sink` 트레이트로 갈라 `write_all`·`sync_data` 실패를 넣는다. `lines_since_the_last_sync_are_rewritten_byte_for_byte`, `recovery_is_recorded_with_reason_and_counts`, `an_overflow_clears_below_half`.
- [x] API 시험: `block_refuses_audited_requests_with_503`(`Retry-After: 5`, 코드 `audit_unavailable`), `block_lets_reads_login_and_logout_through`, `anonymous_requests_still_get_401`, `only_on_failure_continue_passes_while_blocked`(다른 칸을 함께 보내면 503), `block_is_refused_while_a_node_is_failing_or_disabled`.
- [x] `every_recorded_get_is_in_audited`: `record_action`·`record_stream`을 부르는 경로가 `audited`에 모두 있다.
- [x] 구현 → 위 시험과 `cargo test -p orbivisor-types settings alert` 통과 → 커밋.

### 151-3 기간 보존

**Files:** Modify `orbivisor-api/src/{audit,audit_anchor,settings}.rs`, `orbivisor-types/src/{audit_chain,settings,alert}.rs`, 클러스터를 만드는 곳(`orbivisord/src/bootstrap.rs`).

**Produces:** `audit.retention`(`{days, since_seq}`)·`audit.expired`(`{from_seq, to_seq, from, to, reason: age|disk}`) 항목, `NodeStatus.audit.retention { oldest_at, bytes, days_left }`, 경보 조건 `audit_retention_short`.

- [x] 시험(시각·빈 자리를 넣음): `expires_only_files_older_than_the_days`, `nothing_under_90_days_goes_even_below_the_floor`, `continue_stops_writing_at_512_mib_and_block_fails_at_the_floor`, `a_crash_between_expired_and_removal_verifies_clean`, `a_gap_in_file_numbers_is_read_through`, `a_removed_file_without_expired_is_missing`, `expiry_does_not_trip_the_old_verifier`, `opening_removes_nothing_before_the_policy_is_known`, `an_idle_file_rotates_after_30_days`, `reading_skips_files_outside_the_range`.
- [x] 설정 시험: 89·3651·정한 뒤 `null` 400, 새 클러스터 365, 업그레이드한 클러스터는 없음.
- [x] 증분 확인(매시간 새 부분, 하루 한 번 전체), `/audit/verify` 노드 제한 10분, 24시간 넘는 범위 읽기 30초.
- [x] 구현 → 통과 → 커밋.

### 151-4 감사 역할(동시에)

**Files:** Modify `orbivisor-types/src/{authz,auth,realm,node}.rs`, `orbivisor-api/src/{authz_routes,permissions,users,auth}.rs`·`declarative/kinds/grant.rs`, 도우미·진단의 감사 읽기, `orbivisorctl/src/cli.rs`.

**Produces:** `node::AUDIT_HARDENING`, `Privilege::AuditRead = "audit.read"`(맨 끝), `Role::Auditor`(`auditor`).

- [x] 시험: `auditor_is_viewer_plus_audit_read`, `auditor_reads_audit_but_not_accounts_or_grants_and_changes_nothing`(경로표 전부), `operator_and_viewer_do_not_have_audit_read`, `mapping_prefers_operator_over_auditor_over_viewer`, `auditor_needs_every_node_to_know_the_feature`(만들기·바꾸기·매핑·grant·2단계 정책), `a_custom_role_named_auditor_blocks_the_builtin`(409 `role_name_taken`).
- [x] 구현 → 통과 → 커밋.

### 151-5 웹·CLI·안내서

**Files:** Create `web/src/settings/AuditSection.tsx`(+시험); Modify `web/src/audit/*`, 역할 고르기, `web/src/rules/tree.ts`, i18n, `orbivisorctl/src/{cli,alerts}.rs`, `docs/guide/{access,folders}.md`, `docs/compliance/cc-csap-readiness.md`, `docs/index.md`.

- [x] 웹 시험: 저장·범위 오류, `막기`를 고르면 뜻을 보임, 노드 실패 줄, 확인 창의 키 지문, 감사자에게 감사 메뉴가 보이고 설정은 고치지 못함.
- [x] 안내서: root를 막지 못함, 남는 틈, `block`의 뜻과 되돌리기, 옛 판으로 내리기 전 복사.
- [x] `pnpm gen:api`, `npx tsc -b`, `pnpm lint`, `pnpm vitest run` 통과 → 커밋.

### 마무리

- [x] `data_format`, `upgrade.rs`(바로 앞 판과 더 오래된 판), svc01 전체 시험.
- [x] 독립 보안 검토 → 고치기 → 병합·푸시 → 실험실 배포, 작은 파일 시스템을 채워 막기·풀림 확인, 화면 그림.

## 실행 기록

- **12-24 구현:** 151-1(6c187bb1) · 151-2(e76c7706) · 151-4(4ec9b85d, 병합 dabf0075) · 151-3(6ab4c139) · 151-5(839f1343).
  보안 검토(높음 1·중간 7·낮음 5) 고침 0dea8e14, 재검토(중간 1·낮음 4) 고침 14ceb7e3. 고친 것은 설계 §9. 마지막 고침 14ceb7e3은
  만든 쪽이 다시 읽고 시험했을 뿐 독립 검토는 받지 않았다. main 14ceb7e3으로 푸시.
- **시험 이름이 계획과 다른 것:** 막기 API 시험 넷(503·읽기와 로그인·익명 401·되돌리기만)은 `block_refuses_audited_requests_until_the_log_is_written_again`
  하나로 묶었다. 켜기 거절은 `block_is_refused_while_a_node_is_failing`. `every_recorded_get_is_in_audited`는 시험 대신 적는 자리의
  `debug_assert`다 — 목록에 없는 읽기를 적는 시험이 하나라도 돌면 실패한다.
- **승인 뒤 더한 것:** 막힌 노드도 본문이 정확히 `{"audit":{"on_failure":"continue"}}`인 `PATCH /settings`는 받는다. `cluster.admin`이
  든 기존 사용자 정의 역할은 `audit.read` 없이도 감사 로그를 읽는다.
- **시험:** 14ceb7e3에서 svc02 fmt·clippy·test-rest·starve·metrics, svc01 test-api·vsphere·scale·storage·web·shell·deny 12단계 모두 ok.
  업그레이드 시험 62727e74 → 가지, c66361e8 → 가지 통과. GitHub CI는 돌리지 않음(수동 전용).
- **실험실(14ceb7e3, 두 노드):**
  - 서명: 해시만 있던 줄(svc01 188,369줄·svc02 241줄) 뒤에 키 알림이 하나씩 적히고 확인은 문제 0, 키 `trusted`. 서버 없는 CLI
    (`--ca --every-signature`)도 통과하고, 마지막 줄의 `status`를 고친 사본은 `modified`·끝 코드 1.
  - 막기(svc02의 감사 폴더를 3 GiB 파일 시스템에 두고 빈 자리를 1.7 GiB로): 바꾸기와 따로 적는 읽기(`GET /principals`)는 503
    `audit_unavailable`·`Retry-After: 5`, 익명 401, 보통 읽기와 로그인 200, svc01은 그대로. 경보 `audit_write_failed`·`audit_retention_short`.
  - 풀림: 막힌 노드에서 `continue`로 되돌리면 바로, `block`인 채 디스크를 비우면 2초. `audit.recovered`에 까닭과 거절 수(4·5), 확인 문제 0.
  - 설정 89일과 `null`은 400. 실험실은 365일·`continue`로 두었다.
  - 감사자 계정: 감사 로그와 무결성 확인은 되고 `/users`·`/realms`·`/principals`·`/cluster/state-backup`과 VM·설정 바꾸기·콘솔은 403.
    실험실에는 grant가 없어 목록이 가려지는 것은 통합 시험으로만 봤다. 계정은 지웠다.
- **실험실에서 안 것(안내서에 적음):** 보존 기간과 디스크 바닥은 노드마다 1분에 한 번 설정을 읽어 최대 1분 뒤에 움직인다(거절할지는
  요청마다 바로 읽는다). 디스크 바닥은 기간을 정한 클러스터에만 있다 — 정하지 않은 곳은 파일 수로 크기가 묶여 있고, `block`은 실제 쓰기 실패에서만 막는다.
