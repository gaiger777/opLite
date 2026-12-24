<!-- 상태: 완료(105-1~105-4, main 5c58867e + 96d96aa7, 실험실 확인 2026-12-14) -->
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
- [x] 타입·순수 검증 — 105-1
- [x] 노드 사실·quote — 105-2
- [x] 리더 검증·승인·설정·강제·경보·CLI — 105-3
- [x] 웹·안내서·CI ISO — 105-4
- [x] main 합침·CI·실험실

## 주의(앞 계획에서 배운 것)
- 구조체 필드를 더한 뒤 `cargo build --workspace --tests --all-features`, 그리고 Linux 전용 시험 파일의 리터럴을 grep으로 확인.
- 기본 경보 규칙을 더하면 `alerts/engine.rs` `install_defaults`의 `done` 식에 새 조건을 넣는다(104 실험실 버그 3d47f70f).
- utoipa: `Resource<…>` 필드는 `#[schema(inline)]`.
- 프로세스 전역에 `Arc<Cluster>`를 쥐지 않는다.
- 노드 상태 칸은 바뀔 때만 쓴다. 등록(`record_node`)이 새 칸을 지우지 않게.
- `web/tsconfig.tsbuildinfo`·`.dripper` 커밋 금지, `git commit -a` 금지. 디스크: `CARGO_INCREMENTAL=0`, 끝난 작업트리 지움.

## 실행 후 기록

### 105-1 (2026-12-14)
- 타입: `NodeSecurity`에 `tpm`(`TpmInfo{present,version}`)·`measured_boot`·`ima`(`ImaMode` off·measure·appraise_log·
  appraise_enforce)·`kernel_lockdown`(`KernelLockdown` none·integrity·confidentiality)·`module_sig_enforce`·`attest_ready`
  (`orbivisor-types/src/node.rs`, 수집은 105-2 — `security.rs`는 지금 None). 기능 상수 `HOST_TRUST = "host-trust"`는 정의만 하고
  **`FEATURES`에 넣지 않음**(알림은 105-2 — attest 루프가 생길 때).
- `orbivisor-types/src/host_trust.rs`: `HostTrustSettings{mode: HostTrustMode, pcrs}`(`SettingsSpec.host_trust`, 기본 PCR
  `[0..=7]`은 쓰지 않음, `SettingsSpec::host_trust()`가 없으면 off·기본), `check_pcrs`(비지 않음·0~23·겹침 없음·24개까지),
  `NodeAttestation{ak_public, nonce, quote, signature, pcrs, at}`(`NodeStatus.attestation` — 등록 `record_node`가 지우지 않음),
  내부 종류 `NodeTrust = Resource<NodeTrustSpec{approved: Option<TrustApproval>}, NodeTrustStatus{challenge, verdict, reason,
  checked_at, changed_pcrs, last_quote_at}>`(`Kind::NodeTrust` = `node-trust`, `Kind::ALL` 끝, `history_tracked` 거짓 — 선언형·
  Terraform·watch 목록에 넣지 않음). 시각은 모두 유닉스 ms.
- **서명 꼴 고정: `signature`는 base64(r‖s 64바이트)** — ring `ECDSA_P256_SHA256_FIXED`. 노드(105-2)가 tpm2-tools 출력(DER·
  TPMT_SIGNATURE)을 이 꼴로 바꾼다. AK는 PEM `PUBLIC KEY`(P-256 SPKI)만 받는다.
- `orbivisor-types/src/attest.rs`(이미 `ring` 의존 — 새 의존성 없음): `parse_quote`(TPMS_ATTEST, 남는 바이트도 오류),
  `pcr_digest`, `ak_point`·`public_key_pem`, 가짜 노드용 `quote_bytes`(105-3 API 시험이 ring 키로 서명해 쓸 수 있음), `verify(approval,
  challenge, att, selection) -> VerifyOutcome{verdict, reason, changed_pcrs}`. 차례: base64·풀기 → AK 키 → 서명 → nonce(필드와
  `extraData` 둘 다) → PCR 선택(sha256 뱅크 하나) → 알린 PCR 키 = 선택 → 다이제스트 → 승인 없음이면 `unapproved` → AK 다름
  "TPM key changed" → PCR 다름(승인에 없는 번호도 바뀜) `changed_pcrs`. 어긋남은 모두 `untrusted`와 까닭.
  **부르는 쪽(105-3)이 볼 것**: `att.nonce != challenge.nonce`(지난 challenge의 답)는 verify에서 `untrusted`이므로 리더는 그 전에
  `unknown`("no quote for the latest challenge")으로 거른다. `unavailable`도 리더가 `NodeSecurity.tpm`·`attest_ready`로 낸다.
  승인 API의 "검증된 최신 quote"는 `verify(None, …)`가 `unapproved`인지로 본다.
- 기준 점검(`baseline.rs`, 항목 21 → 28): 노드 `host-tpm`(1, warn — TPM 2.0이면 통과, 1.2·없음 실패, 판 모름 unknown)·
  `measured-boot`(1, warn)·`ima`(1 — appraise_enforce 통과, measure·appraise_log 경고, off 실패)·`kernel-lockdown`(2)·`module-sig`(2)·
  `node-trust`(3 — trusted 통과, untrusted·unapproved·unavailable 실패, 모드 off·판정 없음은 unknown), 클러스터 `host-trust`(2 —
  enforce 통과·audit 경고·off 실패). 입력 `BaselineInput.trust: &BTreeMap<Uuid, TrustVerdict>`(API는 지금 빈 표 — 105-3이 채움).
  항목 판단 꼴을 `(BaselineResult, detail)`로 바꿔 항목이 직접 `warn`을 낼 수 있게 함(기존 항목 결과는 그대로).
- 경보 조건 `node_untrusted`·`node_trust_unapproved`(리더·대상 노드·`is_host_trust`) 타입만. 엔진은 `_ => continue`라 평가하지
  않음, 기본 규칙은 105-3. 규칙 만들기는 기능 `host-trust` 검사(409)를 붙여 둠 — 지금은 아무 노드도 알리지 않아 만들 수 없다.
- **설계와 다름**: 점검 id는 설계의 `node.tpm` 꼴이 아니라 계획 104 표의 kebab id(`host-tpm`·`measured-boot`·`ima`·`kernel-lockdown`·
  `module-sig`·`node-trust`·클러스터 `host-trust`). `node.ima`의 "warn 항목"은 measure를 경고, off를 실패로 읽었다.
- data-format 줄 하나(같은 번호). OpenAPI 바뀜(노드 상태·설정 칸) — terraform `TestSchemasMatchTheServer` 통과(설정·노드는 리소스
  종류가 아님). 웹 API 타입은 105-4에서 다시 만든다.

### 105-2 (2026-12-14)
- 노드 사실(`orbivisord/src/security.rs`): `SecurityEnv`에 `proc` 뿌리와 `attest: Option<AttestEnv>`를 더함(`SecurityEnv::new(&NetFs, …)`).
  `tpm`(sysfs 뿌리가 없으면 None, `class/tpm/tpm0` 없으면 `present: false`, `tpm_version_major` 2 → "2.0"·1 → "1.2"),
  `measured_boot`(securityfs `tpm0/binary_bios_measurements` 한 바이트 읽기 — securityfs 파일은 크기가 0으로 보임), `ima`(`ima_appraise`
  인자 → enforce·log|fix·off, 없으면 `ima_policy=…appraise_tcb…`나 `ima/policy`의 `appraise` 줄이면 enforce, 평가가 없으면
  `ascii_runtime_measurements`가 있을 때 measure, IMA 디렉터리가 없으면 off, securityfs·`cmdline`이 없으면 None), `kernel_lockdown`(괄호 값,
  파일 없으면 none), `module_sig_enforce`(`Y`, 파일 없으면 거짓), `attest_ready`(장치 TCTI의 장치 + tpm2-tools 여섯이 있는지 — TPM에
  닿지 않음; 모드가 off가 아니면 아래 감시가 실제 AK·quote 결과로 덮어씀).
- `orbivisord/src/attest.rs`(모듈은 모든 플랫폼에서 빌드 — 명령만 부르므로; 만드는 것은 `member.rs`가 Linux에서만): `AttestEnv{tcti, tools:
  Option<PathBuf>(None=PATH), work = {data_dir}/attest}`, 설정 `orbivisord.toml [attest] tcti`(기본 `device:/dev/tpmrm0`,
  `packaging/deb/orbivisord.toml.example`·`docs/architecture.md`에 적음). `ensure_ak`(readpublic `0x81010002 -f pem` → 없으면 createek·
  createak·evictcontrol, 단계마다 `tpm2_flushcontext -t`·`-s`, PEM은 `attest::ak_point`로 확인), `quote(nonce, selection)`(선택을 정렬·
  중복 제거, `tpm2_quote … -F values -g sha256`, `TPMT_SIGNATURE` → r‖s 64바이트 — 앞 0 버리고 짧으면 앞 0 채움, 남는 바이트 오류),
  `wanted(cluster, node)`.
- **노트와 다름**: tpm2-tools 5.7 `tpm2_quote -o`의 기본 꼴은 `serialized`(8 PCR에 668바이트)라 **`-F values`**를 붙여야 값만 256바이트다
  (svc01 실제 시험에서 찾음).
- 검사 루프(`checks.rs` `AttestWatch`): 회차(5초)마다 `attest::wanted` — 설정 `host_trust` 모드가 off가 아니고 이 노드의 `NodeTrust`
  (`cluster.get::<NodeTrustSpec>(node id)`, 로컬 Raft 상태)의 `status.challenge.nonce`가 마지막으로 답한 nonce와 다르면 quote를 따로 돌림
  (30초 한도). 끝난 다음 회차에 `NodeStatus.attestation`을 씀(같으면 안 씀). 실패하면 `attest_ready` 거짓·같은 오류는 한 번만 경고·12회차
  (60초) 뒤 다시. 다시 시작하면 저장된 `attestation.nonce`를 답한 것으로 봄. 모드 off면 하지 않고 덮어쓰기도 버림. 위트니스는 하지 않음.
- **105-3이 알 것**: 리더가 `NodeTrust.status.challenge`를 쓰면 노드는 길어야 5초(회차) + quote 시간(swtpm 1~2초, 첫 AK 만들기 몇 초) 뒤
  답한다 — 실패 시 60초 뒤 다시 하므로 2분 기다림 안에 한 번 더 기회가 있다. PCR 선택은 노드가 설정 `host_trust().pcrs`를 그때 읽어 쓴다
  (리더도 같은 설정으로 검증). `attestation.nonce`는 challenge nonce 문자열을 그대로 돌려준다(대소문자 그대로). 모드를 off로 바꾸면 노드는
  `attestation`을 지우지 않는다.
- 기능 `host-trust`를 `FEATURES` 끝에 넣음(TPM 없는 노드·macOS도 알림 — 판정은 리더가 `unavailable`). `upgrade.rs` `MIXED_CHECKED`에
  더하고 섞인 판 단언: 새 노드가 `node_untrusted` 경보 규칙 만들기를 409 `cluster_upgrading`으로 거절.
- 시험: 단위(Mac·svc01) — 가짜 sysfs·procfs 표(IMA 모드 표, TPM 판, lockdown, 모듈 서명, 못 읽는 것), 가짜 `tpm2_*` 셸 스크립트(AK 처음
  만들기·다시 읽기의 호출 차례, quote 인자·서명 바꾸기·PCR 값, 실패), `checks` 회차 시험 둘(nonce마다 한 번·다시 시작·새 nonce, 실패 뒤 다시).
  통합 `tpm-it`(`attest.rs`의 `real` 모듈 — `orbivisord`는 bin 크레이트라 `tests/`에서 모듈을 못 써서 numa-it처럼 안에 둠,
  `cargo test -p orbivisord --features tpm-it --bins attest::real`): `swtpm socket` → AK → quote → `verify` unapproved·trusted →
  `tpm2_pcrextend 4` → untrusted `changed_pcrs [4]`, 옛 nonce untrusted, AK 다시 읽기 같음. **svc01(Rocky 10 aarch64, tpm2-tools 5.7,
  swtpm 0.9)에서 통과**(그 밖의 attest·security·checks 단위 시험도). CI `linux-kvm`: FEATURES에 `orbivisord/tpm-it`, apt에 `tpm2-tools`
  (swtpm은 이미 있음).
- data-format: 스키마 바뀜 없음(105-1에서 칸을 이미 더함) — `data_format` 시험 통과.

### 105-3 (2026-12-14)
- 리더 `orbivisor-api/src/host_trust.rs`: `HostTrustKeeper`(15초 틱, `orbivisord/src/member.rs`에서 띄움)·한 틱 `HostTrustTicker::tick_at(now_ms)`
  (시험이 시각을 줌, 문턱 `TrustTiming{challenge_every_ms 10분, answer_wait_ms 2분, trusted_grace_ms 15분}`). 모드가 off가 아니고
  **위트니스 아닌** 모든 노드가 `host-trust`를 알릴 때만 일한다. 노드마다 challenge(32바이트 hex)를 쓰고 `NodeTrust`가 없으면 만든다(id·이름 =
  노드). 판정(`evaluate`): `NodeSecurity.tpm` 없음·1.2·`attest_ready: false` → `unavailable`, 답의 nonce = 현재 challenge면
  `attest::verify`, 아니면 2분까지 앞 판정, 그 뒤 `unknown`("no quote for the latest challenge") — 앞이 trusted면 `checked_at`부터 15분
  유예. **쓰기 조건은 (판정·까닭·changed_pcrs·last_quote_at)이 바뀔 때와 challenge를 낼 때** — 설계의 셋에 `last_quote_at`을 더함
  (유예 기준 `checked_at`이 quote마다 새로워지게; trusted 노드는 10분에 두 번 씀). 리더 쓰기는 `update_status_checked`(승인 API와 경합하면 다음 틱).
- API: `GET /nodes/{key}/trust`(노드 읽기) → `NodeTrustView{node, id, mode, verdict, reason?, checked_at?, last_quote_at?, changed_pcrs,
  approved?{ak_fingerprint, approved_at, approved_by}, ak_fingerprint?, pcrs:[{index, approved?, current?, changed}]}`(PCR 줄은 정책
  선택 ∪ 승인 ∪ 알린 번호, `current`는 노드가 마지막으로 알린 값). AK 지문 = 비압축 P-256 점의 sha256 hex.
  **설계에 더함**: `GET /node-trust`(List — 볼 수 있는 위트니스 아닌 노드) → `NodeTrustList{mode, items: [NodeTrustView]}` — CLI `TRUST`
  열과 105-4 노드 목록 칩이 노드마다 부르지 않게.
  `POST /nodes/{key}/trust/approve {confirm}`(루트 `cluster.admin`): 이름이 다르면 400 `confirm_mismatch`, `NodeTrust`·challenge가 없거나
  최신 attestation이 현재 challenge에 답하지 않거나 `verify(None, …)`가 unapproved가 아니면 409 `no_fresh_quote`; 승인(AK PEM·PCR·
  때·사람)을 쓰고(revision 확인) 곧바로 판정 → 200 `NodeTrustView`. 감사 `node trust approve <node> ak=<지문> pcrs=[…]`.
  `DELETE /nodes/{key}/trust/approve`(루트 `cluster.admin`) → 204(승인이 없어도), 판정은 unapproved(답이 낡았으면 trusted만 unapproved로
  바꿈), 감사 `node trust revoke <node>`. `DELETE /nodes/{key}`가 `NodeTrust`도 지운다.
- 설정 `PATCH /settings` `host_trust{mode, pcrs?, force?}`: `pcrs`를 빼면 지금 값, `check_pcrs` 400 `invalid_request`, off가 아니면 위트니스
  아닌 노드의 기능 409 `feature_unavailable`, `enforce`(force 없음)면 VM(Running·Starting·Migrating)이 도는 신뢰되지 않은 노드가 있으면
  400 `untrusted_nodes`, `details.nodes: [{name, reason}]`(`reason` = "판정 (까닭)"). 감사 `settings host-trust mode=… pcrs=[…]( (force))`.
  off·기본 PCR이면 설정에서 지운다. 선언형 설정 `PATCHABLE`에 `host_trust`(본문 `{mode, pcrs}` — force 없음: enforce에 신뢰 안 된
  노드가 있으면 적용이 400, 먼저 승인하거나 CLI `--force`).
- enforce: `scheduler::Inventory.untrusted`(노드 id → 까닭, `Inventory::load`가 enforce일 때만 채움) → `base_fits`(배치·HA·옮기기·
  DPM·균형·fleet 받기·복원은 모두 이 길) + `starts_on`(고정 노드 켜기) + 노드를 준 만들기/고치기(409 `no_node`). 까닭 글
  `node "X" is not trusted: <판정 (까닭)> (node_untrusted: host trust is enforced)`. 이미 도는 VM은 그대로.
- 경보: 엔진이 `node_untrusted`·`node_trust_unapproved`를 평가(`trust_findings` — 모드 off면 늘 거짓, 위트니스 빼고, 값 글에 까닭과
  `orbivisorctl node trust approve <node>`). 기본 규칙 `default-node-untrusted`(critical)·`default-node-trust-unapproved`(warning, 둘 다 곧바로,
  `orbivisor-types` `default_safety_rules` 32개), `install_defaults`의 `eligible`과 **`done`에 `host_trust`**. 시험
  `host_trust_defaults_wait_for_the_last_node`. 기존 기본 규칙 개수 시험은 `host_trust_defaults()`(FEATURES에 `host-trust`가 있으면 2)를
  더해 105-2 합친 뒤에도 맞다.
- 보안 기준 점검 입력 `trust`를 `NodeTrust` 판정으로 채움.
- CLI(`orbivisorctl/src/host_trust.rs`): `node trust <node>`(판정·까닭·시각·승인·PCR 표), `node trust approve <node> [--yes]`(터미널에서 이름을
  다시 치게 함, 아니면 `--yes` 필요), `node trust revoke <node>`, `settings host-trust --mode off|audit|enforce [--pcrs 0,4,7] [--force]`, `node list`의
  `TRUST` 열(`GET /node-trust`의 모드가 off거나 읽지 못하면 열이 없음), 경보 `--condition node_untrusted|node_trust_unapproved`.
- 시험: `tests/host_trust.rs` 6개(가짜 TPM — ring P-256 키·`quote_bytes`, 노드 상태에 attestation을 씀; 기능은 시험이 노드에 더함),
  `tests/alerts.rs` 둘 더함, 단위(판정 문턱·CLI 꼴·선언형 본문). data-format 줄 하나(API 스키마만 — 같은 번호), terraform
  `TestSchemasMatchTheServer` 통과. 웹 API 타입은 105-4.

### 105-4 (2026-12-14)
- `pnpm gen:api`(`schema.d.ts` — `/node-trust`·`/nodes/{key}/trust`·`…/approve`, `NodeTrustView`·`PcrRow`·`HostTrustPatch`·
  `NodeSecurity` 새 칸·`AlertCondition` 둘·`Kind` `node-trust`). `rules/tree.ts` `subjectOf`에 두 조건(노드) — 빠지면 타입 검사가 깨진다.
- 웹 공용 `nodes/trust.ts`: `HOST_TRUST_FEATURE`, `trustCapable`(위트니스 빼고 `clusterHas` — 서버 기능 검사와 같음), 판정 색,
  `useNodeTrust`·`useNodeTrustList`(1분마다), `parsePcrs`·`pcrsError`(서버 `check_pcrs`와 같은 규칙), `shortHex`.
- 노드 개요 옆 칸 "호스트 신뢰" 카드(`NodeTrustCard.tsx`, 노드가 `host-trust`를 알고 위트니스가 아닐 때): 판정 칩·까닭·마지막 검사·
  마지막 quote·AK 지문(앞뒤 8자, 풍선에 전체)·승인(누가·언제), 노드 사실 한 줄(TPM·측정 부팅·IMA·커널 lockdown·모듈 서명), 모드
  off면 뜻과 설정 링크(`/settings#card-host-trust`). "PCR 비교" 서랍(`Sheet` lg — 번호·승인 값·지금 값, 바뀐 줄 `bg-danger-soft`와
  "바뀜" 칩). 승인·다시 승인·거두기는 루트 `cluster.admin`만(`usePermissions().has("cluster.admin")` — 키 공급자 화면과 같은 길).
  승인 대화상자는 `ConfirmDialog typeToConfirm={노드 이름}`(지문을 보임), 오류는 `errors.confirm_mismatch`·`errors.no_fresh_quote`
  번역(+서버 detail). 성공하면 받은 뷰를 캐시에 넣고 목록 키만 `exact`로 무효화(접두가 같은 노드 키를 다시 읽으면 낡은 값이 옴 —
  시험에서 찾음).
- 노드 목록 "호스트 신뢰" 칩 열(priority 2, 풍선에 까닭): `trustCapable`일 때만 `GET /node-trust`를 묻고 `mode`가 off면 열이 없다 —
  기존 시험의 노드는 기능이 없어 요청도 없다.
- 설정 › 일반 "호스트 신뢰" 카드(`HostTrustSection.tsx`, order 10, `trustCapable`일 때): 모드 선택 카드(끔·감사·강제, 강제 경고 줄),
  PCR 입력(기본이면 "기본" 배지, 입력 오류는 저장 전 막음). 저장 막대가 `PATCH /settings {host_trust: {mode, pcrs}}`; 400
  `untrusted_nodes`면 `details.nodes`를 영향 목록으로 보인 확인 대화상자 "그래도 강제" → `force: true`로 다시(그때의 설정 revision).
  409 `feature_unavailable`은 카드 위 오류. 설정 찾기 항목은 더하지 않음(잠금 모드 카드와 같음).
- 보안 점검 문구 7(`host-tpm`·`measured-boot`·`ima`·`kernel-lockdown`·`module-sig`·`node-trust`·클러스터 `host-trust`), 클러스터
  `host-trust` 칩의 이동 단추 → 설정 카드(`node-trust`는 기본 "노드 열기"). 경보 문구: `alertRunbook` 둘(시험이 모든 조건을 요구),
  `alerts.condition` 이름 둘. 오류: `errorMessage`가 `no_node`의 설명에 `node_untrusted`가 있으면 `errors.noNodeUntrusted`(승인하라는
  안내)를 덧붙인다. 감사 화면 문구 둘(`POST`·`DELETE /nodes/{key}/trust/approve` — `audit/describe.test.ts`가 모든 바꾸는 라우트를
  요구). 경보 규칙 트리(`TREE_KINDS`)·간단 폼(`CONDITION_KINDS`)에는 넣지 않음 — 계획 103·104 조건과 같음(기본 규칙만).
- 시험(vitest): `NodeTrustCard.test.tsx` 6(PCR 검사 표, 카드 값·사실, 서랍 바뀐 줄, 이름 입력 → 409 `no_fresh_quote` 글 → 다시 성공,
  거두기, viewer에게 단추 없음·모드 off), `HostTrustSection.test.tsx` 2(모드·PCR 보내기·겹침 오류·`untrusted_nodes` → 강제,
  `feature_unavailable`·위트니스·옛 노드 숨김), `NodesPage.test.tsx` 1(칩 열·off면 없음), `SecurityPage.test.tsx` 1(새 항목 이름·설정
  링크), `i18n.test.ts` 1(`no_node` 덧붙임·새 오류 코드 두 언어). 전체 `pnpm test` 4169개 중 4168 통과 — 하나는 부하 속 시간 문턱
  시험 `ClusterMapScene.perf`(따로 돌리면 8/8 통과, 첫 전체 실행의 다른 간헐 실패 6개도 따로 돌리면 통과). `pnpm lint`(eslint·
  prettier)·`pnpm build`(tsc + vite) 통과. `bash packaging/tests/iso-test.sh` 통과, iso.yml 새 단계 셸은 shellcheck 통과.
- 안내서 `docs/guide/security.md` "호스트 신뢰(TPM 원격 증명)" 절(막는 것·한계, 판정 표, 모드·enforce 영향·`untrusted_nodes`, TPM
  준비·`[attest] tcti`·swtpm, 승인·다시 승인·거두기 순서, IMA 평가·lockdown·서명 체인·저장소 서명, 점검 7항목·경보), CLI·API 표 5줄,
  웹 절. `docs/index.md` 설계·계획 줄과 진행 줄.
- **설계와 다름(CI)**: Secure Boot 부팅 확인을 `ci.yml` `install-media`가 아니라 **`iso.yml`의 UEFI 경로**에 넣었다 — `install-media`가
  켜는 ISO는 Alpine virt(shim 없음, Secure Boot 서명 체인이 없어 MS 키 펌웨어에서 켜지지 않음)이고, Orbivisor 설치 ISO(Debian netinst
  리마스터 — shim(MS 서명) → GRUB → 커널)는 `iso.yml`만 만든다. 새 단계: `OVMF_CODE_4M.secboot.fd` + `OVMF_VARS_4M.ms.fd` 복사본,
  `-machine q35,smm=on -global driver=cfi.pflash01,property=secure,value=on`(제품의 Secure Boot VM과 같은 인자·파일), 설치기 init이
  직렬 콘솔에 쓰는 "Starting system log daemon"(지난 UEFI 실행의 `install.log` 아티팩트에서 확인한 줄 — 커널 인자에 `quiet`가 있어
  커널의 Secure Boot 줄은 나오지 않음)이 5분 안에 나오면 통과, 로그 `secboot.log`를 아티팩트에. `iso-test.sh`에 "EFI 부트 이미지
  그대로"(고치는 파일에 EFI 경로 없음·`-boot_image any replay`). `iso.yml`은 PR마다 돌지 않는다(주 1회·수동·`ci-probe/**`·태그).
- Rust는 고치지 않음(웹·문서·CI·셸 시험만).

### 합침·실험실 (2026-12-14)
- 105-2·105-3을 `plan105-host-trust`에 합침(충돌은 이 파일뿐). 합친 뒤 `tests/alerts.rs` 기본 규칙 목록 셋이 깨짐 — 105-2가
  `FEATURES`에 `host-trust`를 넣어 호스트 신뢰 기본 규칙 둘이 늘 깔리므로 목록에 넣음(7f0e0e0c). 워크스페이스 시험 모두 통과 → main 5c58867e.
- CI `iso.yml`(프로브 `ci-probe/p105-iso`): UEFI 쪽 새 단계 "Secure Boot chain (OVMF with Microsoft keys)" 통과 — Ubuntu 24.04
  `OVMF_VARS_4M.ms.fd`로 Debian shim → GRUB → 커널이 뜸.
- **실험실에서 찾은 결함**: swtpm(TCP TCTI) 노드는 `/sys/class/tpm`이 없어 `tpm.present: false`로 알려 리더가 늘 `unavailable`을 냄 →
  장치가 아닌 TCTI는 TPM 2.0으로 알림(`attest::tcp_tpm`, 96d96aa7).
- 실험실(svc01·svc02, Rocky 10 aarch64, 96d96aa7): swtpm은 systemd-run 임시 단위로는 SELinux가 실행을 막아(`/bin/swtpm` 203/EXEC)
  root 셸에서 `--daemon`으로 띄움(포트 2321), `[attest] tcti = "swtpm:host=127.0.0.1,port=2321"`. 두 노드 TPM 2.0·`attest_ready`.
  audit → 첫 quote 뒤 둘 다 `unapproved`, `default-node-trust-unapproved` 경보 둘 → 이름 틀린 승인 400 `confirm_mismatch` → 승인 둘
  `trusted`(곧 unapproved 경보 풀림) → svc02 `tpm2_pcrextend 4` → 다음 challenge에서 `untrusted`("PCR 4 changed since approval",
  `changed_pcrs [4]`, PCR 표 4번 승인 0…·현재 9ef8…), `default-node-untrusted` 경보 svc02 → enforce(force 없이) 400 `untrusted_nodes`
  (svc02에서 san-vm이 돎) → force로 enforce → svc02를 정한 VM 만들기 409 `no_node`(`node_untrusted`), 노드를 정하지 않은 VM은 svc01에 놓임
  (옮기기는 test-vm에 노드 로컬 CD가 있어 `cdrom_local`이 먼저 나 실험실에서 확인 못 함 — 코드로는 `check_migration` →
  `migration_fits` → `base_fits`의 `not_trusted`라 409 `no_capacity`로 거절, 이를 직접 보는 시험은 없음) → svc02 다시 승인 바로
  `trusted` → off → swtpm·설정 줄 지움, 두 노드 active.
