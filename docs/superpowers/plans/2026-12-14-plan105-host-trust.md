<!-- 상태: 계획(2026-12-14) -->
# Orbivisor 계획 105: 호스트 신뢰 — 측정 부팅·TPM 원격 증명·IMA·서명 체인

**Goal:** 노드 TPM quote를 리더가 검증해 관리자가 승인한 PCR과 견주고(trusted·untrusted·unapproved·unavailable·unknown), 설정
`host_trust.mode`가 enforce면 신뢰되지 않은 노드는 VM을 새로 받지 않으며, 커널 무결성 사실(TPM·측정 부팅·IMA·lockdown·모듈 서명)을
보안 기준 점검에 넣고, 설치 ISO의 Secure Boot 체인을 CI가 확인한다.

**설계:** `docs/superpowers/specs/2026-12-14-host-trust-design.md`. 로드맵: `2026-12-04-remaining-work.md` "보안 로드맵" 5번.

## 단계
순서: 105-1(타입·순수 함수) → 105-2(노드: 사실·attest)와 105-3(API·리더·CLI)은 따로 짓고 합친다 → 105-4(웹·안내서·CI ISO) → 실험실.
각 단계 끝에 `CARGO_INCREMENTAL=0 cargo build --workspace --tests --all-features`, clippy `--all-targets --all-features -D warnings`,
바뀐 크레이트 시험, 스키마가 바뀌면 data-format 줄(`cargo test -p orbivisord --bins data_format`이 알려 줌)과 terraform
`TestSchemasMatchTheServer`(`ORBIVISOR_OPENAPI`), 옛 이름 검사 `sh packaging/tests/name-test.sh`. **Linux 전용 시험 파일
(`#![cfg(... target_os = "linux")]`)의 구조체 리터럴도 고친다** — 이 Mac에서는 빌드되지 않는다(`grep -rn "NodeSecurity {"`로 찾기).

| 단계 | 내용 | 시험 |
|---|---|---|
| 105-1 | `NodeSecurity`에 `tpm{present,version}`·`measured_boot`·`ima`(`ImaMode`)·`kernel_lockdown`(`KernelLockdown`)·`module_sig_enforce`·`attest_ready`; `NodeStatus.attestation: NodeAttestation`; 내부 종류 `NodeTrust{spec: approved, status: challenge·verdict·reason·checked_at·changed_pcrs·last_quote_at}`(`TrustVerdict`); `SettingsSpec.host_trust{mode, pcrs}`(off·기본 PCR이면 안 씀); 순수 `orbivisor-types::attest` — TPMS_ATTEST 풀기·PCR 다이제스트·ECDSA P-256(`ring`) 검증·`verify(...)`; 기준 점검 항목 6+1(`baseline.rs`); 경보 종류 `node_untrusted`·`node_trust_unapproved`; 기능 `host-trust` | 단위: ring으로 만든 키로 서명한 가짜 quote(맞음·nonce 다름·PCR 다이제스트 다름·서명 깨짐·AK 다름·PCR 바뀜 → changed_pcrs·승인 없음 → unapproved), 바이트 풀기 경계(짧음·magic·type), 점검 표 |
| 105-2 | 노드: `security.rs`가 새 사실을 읽음(`/sys/class/tpm`, `/sys/kernel/security/{tpm0/binary_bios_measurements,ima/…,lockdown}`, `/sys/module/module/parameters/sig_enforce`, `proc` 뿌리의 `cmdline`); `orbivisord/src/attest.rs`(`AttestEnv` — tpm2 명령 경로·TCTI, 설정 `[attest] tcti`): AK 만들기·영구 핸들 `0x81010002`·PEM 공개 키, challenge를 보면 `tpm2_quote`, `NodeStatus.attestation` 쓰기(새 nonce일 때만); 검사 루프에 붙임; 기능 `host-trust` 알림 | 단위: 가짜 sysfs·cmdline 표, 가짜 `tpm2_*` 셸 스크립트(호출 기록·출력 파일 만들기); 통합 `tpm-it`(Linux, `swtpm socket` + tpm2-tools — AK 만들기·quote → `attest::verify`가 통과, PCR extend 뒤 changed_pcrs), CI `linux-kvm` FEATURES와 apt `swtpm tpm2-tools`(이미 있으면 그대로) |
| 105-3 | API: `NodeTrust` 저장·노드 지우기 때 지움, 리더 루프(`host_trust.rs` — 10분 challenge, 2분 기다림, 검증·판정 바뀔 때만 쓰기, trusted 15분 유예), `GET /nodes/{name}/trust`(PCR 비교 표), `POST/DELETE /nodes/{name}/trust/approve`(cluster.admin, `confirm` 이름, 409 `no_fresh_quote`, 감사), `PATCH /settings` `host_trust`(기능 409, enforce 400 `untrusted_nodes`·`force`), enforce 거르기(`base_fits` 자리 — 까닭 `node_untrusted`, 고정 노드 켜기·`--node`·fleet 받기 포함), 경보 평가 둘 + 기본 규칙 둘(`install_defaults`의 `done`에 넣기!), 기준 점검 입력에 NodeTrust; CLI `node trust`·`node trust approve|revoke`·`settings host-trust`·노드 목록 `TRUST` 열; 선언형 설정 `host_trust` | API(FakeStorage, 가짜 attestation을 시험이 노드 상태로 씀 — ring 키): challenge → quote → trusted/unapproved/untrusted, approve 409·200, 권한 403, 설정 409·400·force, enforce 배치 거절 까닭, 경보 규칙 설치(옛 노드 섞임 시험 — 계획 104 `lockdown_default_waits_for_the_last_node`처럼), 점검 항목 |
| 105-4 | 웹: 노드 개요 "호스트 신뢰" 카드·PCR 비교 서랍·승인 대화상자, 노드 목록 신뢰 칩 열(모드 off면 숨김), 설정 "호스트 신뢰" 칸, 보안 점검 새 항목 문구, 경보 규칙 트리 두 조건; `pnpm gen:api`; 안내서 `docs/guide/security.md` "호스트 신뢰" 절·`docs/index.md`; CI `install-media`에 Secure Boot OVMF(MS 키) 부팅 확인 | vitest(카드·서랍·승인·설정·칩), 안내서 링크 |
| 실험실 | 두 노드에 `swtpm`(systemd 단위 임시, `[attest] tcti = "swtpm:…"`), 배포 → `attest_ready`·unapproved 경보 → 승인 → trusted → audit → svc02 swtpm PCR 4 extend → untrusted·경보·차이 표 → enforce에서 svc02로 VM 배치·옮기기 거절 → 다시 승인 → off, swtpm 지움 | 기록을 이 파일에 |

## 완료 기준
- [ ] 타입·순수 검증 — 105-1
- [ ] 노드 사실·quote — 105-2
- [ ] 리더 검증·승인·설정·강제·경보·CLI — 105-3
- [ ] 웹·안내서·CI ISO — 105-4
- [ ] main 합침·CI·실험실

## 주의(앞 계획에서 배운 것)
- 구조체 필드를 더한 뒤 `cargo build --workspace --tests --all-features`, 그리고 Linux 전용 시험 파일의 리터럴을 grep으로 확인.
- 기본 경보 규칙을 더하면 `alerts/engine.rs` `install_defaults`의 `done` 식에 새 조건을 넣는다(104 실험실 버그 3d47f70f).
- utoipa: `Resource<…>` 필드는 `#[schema(inline)]`.
- 프로세스 전역에 `Arc<Cluster>`를 쥐지 않는다.
- 노드 상태 칸은 바뀔 때만 쓴다. 등록(`record_node`)이 새 칸을 지우지 않게.
- `web/tsconfig.tsbuildinfo`·`.dripper` 커밋 금지, `git commit -a` 금지. 디스크: `CARGO_INCREMENTAL=0`, 끝난 작업트리 지움.

## 실행 후 기록
