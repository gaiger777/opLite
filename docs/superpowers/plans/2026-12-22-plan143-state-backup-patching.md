<!-- 상태: 끝남(2026-12-22, main 4ebb08b8 + 랩) -->
# Orbivisor 계획 143: 클러스터 상태 백업·복구, QEMU 판 사이 라이브 이동, 취약점 권고 대조 — 실행 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 투표 멤버를 모두 잃어도 암호화된 상태 백업 + 복구 키로 빈 노드에서 클러스터를 되살리고, 업그레이드 전 상태 사본을 저절로
남기고, QEMU 패치를 VM을 끄지 않고 올리고(옛 판 → 새 판 이동), 노드 구성 요소 판을 서명된 권고 파일과 대조해 보인다.

**Architecture:** 상태 백업은 Raft 스냅숏 본문(`snapshot_data`)을 전용 키로 AES-256-GCM 봉인한 `.osb` 파일로 이미 있는 백업 저장소
백엔드에 `put`한다(리더가 일정을 보고, 저장소를 열 수 있는 노드가 Task로 씀). 복구는 데몬 밖 `orbivisord restore-state`가 새
`cluster.redb`에 스냅숏을 설치하고 이 노드 하나만 멤버로 만든 뒤 `restore_hold`를 켠다. QEMU는 판 있는 머신 꼴 이름을 마이그레이션
요청에 실어 대상이 같은 머신 꼴로 받게 한다.

**Tech Stack:** Rust(openraft, redb 4.4, ring AES-GCM, ed25519-dalek — `orbivisor-agent/src/sign.rs`의 것), React/TS(web), bash 시험 도구.

**Spec:** `docs/superpowers/specs/2026-12-22-plan143-state-backup-patching-design.md` (실행자는 설계서와 이 계획을 함께 읽는다)

## Global Constraints

- 가지 `feat/plan143`, 작업 폴더 `~/ai-pjt/opLite-wt/ws143`. 커밋은 경로를 적어 stage(`git commit -a` 금지 — `web/tsconfig.tsbuildinfo`).
- 커밋 메시지 한국어, 몸에 `보안:` 줄(무엇을 지키는지), 끝에 `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- 비밀(상태 백업 키, 복구 키, CA 키)은 `Debug`·로그·API 응답에 나오지 않는다(`***`/`<redacted>`). 새 비밀 칸은 `orbivisor_types::secret::Secret`.
- 새 API는 모두 `cluster.admin`, 쓰기·내려받기·복구 확인은 감사 기록.
- 새 리소스 Kind·타입 칸을 더하면 `orbivisord` `data_format` 시험을 돌리고 고정값을 고친다.
- 옛 노드 호환: 새 직렬화 칸은 `#[serde(default, skip_serializing_if…)]`, 노드 사이 새 동작은 기능 상수가 모든 노드에 있을 때만.
- 화면 문구: 낱말 중간 줄바꿈 없음, 짧은 이름표 한 줄, 새로 지은 말 금지, 동작 단추는 제목 줄 오른쪽(빈 상태에는 단추 없음).
- 상태 백업 기본값: 일정 매일 `02:30` UTC, 보관 14(1~365), 파일 키 `state/<클러스터 id>/<YYYYMMDDTHHMMSSZ>.osb`.
- 업그레이드 전 사본: `cluster.redb.before-upgrade-<옛판>-<unix초>`, 0600, 최근 2개만, 판 기록 파일 `last-version`(cluster 디렉터리).
- 권고 파일 상한 1 MiB, 항목 5000개.
- 시험: 슬라이스마다 svc01에서 `JOBS=1 bash ~/ai-pjt/opLite-wt/tools/svctest-all.sh ~/ai-pjt/opLite-wt/ws143 <ref> p143-<n> "fmt clippy test-rest"`
  (web을 건드린 슬라이스는 `web` 단계 추가). Mac에서는 `cargo test -p <crate> <이름>`로 좁게.

## Review Focus

- **복구를 켜진 데몬 옆에서 실행** — redb 잠금 오류를 "먼저 `systemctl stop orbivisord`"로 바꿔 보이고 아무것도 쓰지 않는다(Task 5 시험).
- **같은 백업 파일을 두 번 복구 / 복구 도중 죽음** — 새 저장소는 옆 임시 파일에 만들고 다 쓴 뒤 rename. 중간에 죽으면 옛 `cluster.redb`가 그대로(Task 5 시험).
- **백업 저장소가 읽기 전용·꽉 참·S3 권한 없음** — Task가 실패로 끝나고 `last_error`에 까닭, 오래된 파일 지우기는 하지 않음(Task 3 시험).
- **QEMU 판 문자열이 배포판 꼬리를 가짐**(`9.2.0 (qemu-9.2.0-3.el10)`, `10.0.50`, `v9.2.0-rc1`) — 못 읽으면 같은 판만(Task 7 시험).
- **복구 보류 중 사용자가 VM을 손으로 켬** — 된다. 그러나 HA·자동 시작·배치·예약 작업은 돌지 않는다(Task 6 시험).

---

### Task 1: 업그레이드 전 사본·redb 판 안전 (143-1)

**Files:**
- Create: `crates/orbivisord/src/upgrade_copy.rs`
- Modify: `crates/orbivisord/src/main.rs`(플래그 `--skip-upgrade-copy`, `mod upgrade_copy`), `crates/orbivisord/src/member.rs`(Raft를 열기 바로 전 부르기), `crates/orbivisor-cluster/src/store.rs`(redb 판 오류 문구)
- Create: `crates/orbivisor-cluster/tests/fixtures/cluster-v1.redb`, `crates/orbivisor-cluster/tests/fixture.rs`

**Interfaces:**
- Produces: `pub fn before_open(cluster_dir: &Path, version: &str, skip: bool) -> anyhow::Result<Option<PathBuf>>` — 만든 사본 경로. `pub fn mark_opened(cluster_dir: &Path, version: &str) -> io::Result<()>`.
- Produces: `StoreError::FormatTooNew { found: u8 }`(또는 redb 오류를 감싼 같은 뜻의 변형)과 문구 "this cluster store is in redb file format {found}; this orbivisord cannot open it — install the earlier orbivisord again or follow docs/guide/patching.md".

- [ ] **Step 1: 시험** — `upgrade_copy.rs` 단위 시험: `copies_when_version_changes`(last-version "1.0.0", 지금 "1.1.0" → `cluster.redb.before-upgrade-1.0.0-*` 생김, 모드 0600, 내용 같음), `no_copy_when_same_or_first_start`(last-version 없음 → 사본 없음; 같음 → 없음), `keeps_two_newest`(사본 3개 있으면 가장 오래된 것 지움), `refuses_when_copy_fails`(cluster 디렉터리를 읽기 전용으로 → `Err`, 문구에 "--skip-upgrade-copy"), `skip_flag_skips`. `mark_opened` 뒤 `cluster.redb`·`last-version` 모드 0600.
- [ ] **Step 2: 실패 확인** — `cargo test -p orbivisord upgrade_copy` → 컴파일 실패.
- [ ] **Step 3: 구현** — 복사는 임시 이름에 쓰고 `sync_all` 뒤 rename. 판은 `env!("CARGO_PKG_VERSION")`. `cluster.redb`가 없으면(처음) 아무것도 안 함. `member.rs`에서 `Store::open` 전에 `before_open`, 연 뒤 `mark_opened`(그때 `cluster.redb`를 0600으로 `set_permissions`).
- [ ] **Step 4: fixture** — 지금 판으로 작은 클러스터(노드 1, 객체 몇 개: 네트워크 `fx-net` 하나)를 만들어 `cluster-v1.redb`로 넣는 생성 시험(`#[ignore]`, `FIXTURE_REGEN=1`일 때만 씀)과 `opens_committed_fixture`(파일을 임시로 복사해 열고 `fx-net`을 읽음). 파일 크기 64 KiB 미만이어야 한다.
- [ ] **Step 5: redb 오류 문구** — `Database::open`의 `UpgradeRequired`/판 오류를 위 문구로. 시험: 머리 바이트의 판을 망가뜨린 사본을 열면 그 문구.
- [ ] **Step 6: 통과 확인** — `cargo test -p orbivisord upgrade_copy && cargo test -p orbivisor-cluster --test fixture`.
- [ ] **Step 7: 커밋** — `feat(orbivisord): 업그레이드 전 cluster.redb 사본·redb 판 안전 (계획 143-1)`, 보안: 사본·저장소 0600.

### Task 2: 상태 파일 형식·키 (143-2a)

**Files:**
- Create: `crates/orbivisor-store/src/state_file.rs`(+ `lib.rs`에 `pub mod state_file`)
- Modify: `crates/orbivisor-cluster/src/cluster.rs`(공개 `export_state`), `crates/orbivisor-cluster/src/state_machine.rs`(`snapshot_data`를 crate 밖에서 부를 길)
- Create: `crates/orbivisor-types/src/state_backup.rs`(+ `Kind::StateBackup`, `lib.rs`)

**Interfaces:**
- Produces (store): `pub struct StateFileHeader { format: u32 /*=1*/, cluster_id: Uuid, cluster_name: String, created_at: u64, last_log_index: u64, last_log_term: u64, schema_version: u32, orbivisord_version: String, sha256: String /*plain 16진*/, key_fingerprint: String }`; `pub fn encode(h: &StateFileHeader, plain: &[u8], key: &MasterKey) -> Vec<u8>`; `pub fn read_header(bytes: &[u8]) -> Result<StateFileHeader, StateFileError>`; `pub fn decode(bytes: &[u8], key: &MasterKey) -> Result<(StateFileHeader, Vec<u8>), StateFileError>`. `StateFileError::{BadMagic, TooLarge, BadHeader, WrongKey /*태그 틀림*/, Digest}`.
  바이트 꼴: `b"OSB1\n"` ‖ u32 BE 머리 길이(≤ 64 KiB) ‖ 머리 JSON ‖ nonce 12(무작위, `ring::rand::SystemRandom`) ‖ `StoreKeys::new(key).seal(nonce, aad = 앞의 모든 바이트, plain)`.
- Produces (cluster): `Cluster::export_state(&self) -> Result<(SnapshotMeta, Vec<u8>), ClusterError>` — 이 노드 상태 기계에서 `snapshot_data`, `SnapshotMeta`는 openraft 스냅숏 meta(마지막 로그 id·멤버십).
- Produces (types): `StateBackupSpec { store: Option<String>, schedule: JobSchedule /*기본 02:30*/, keep: u32 /*14*/, key: Option<Secret> /*복구 키 문자열이 아니라 32바이트 16진*/, key_fingerprint: Option<String> }`, `StateBackupStatus { last_ok: Option<u64>, last_error: Option<String>, last_file: Option<String>, next_run: Option<u64> }`. 이름 `default` 하나뿐. `validate()`: keep 1..=365, schedule 검사. `Debug`는 key를 가림.

- [ ] **Step 1: 시험**(state_file) — `round_trip`, `tampered_header_fails`(머리 JSON 한 바이트 바꾸면 `WrongKey`), `other_key_fails`, `truncated_fails`, `header_readable_without_key`(`read_header`가 키 없이 cluster_id를 읽음), `digest_checked`.
- [ ] **Step 2: 실패 확인** → **Step 3: 구현** → **Step 4: 통과** — `cargo test -p orbivisor-store state_file`.
- [ ] **Step 5: 시험**(types) — `state_backup_defaults`(`{}`를 읽으면 02:30·14), `keep_range`(0·366 거절), `debug_hides_key`. Kind 더함 → `cargo test -p orbivisord data_format`의 고정값 갱신.
- [ ] **Step 6: 시험**(cluster) — `export_state_matches_installed`(`TestCluster` 1노드에 객체 쓰고 `export_state` → 새 db에 `install` → 같은 객체).
- [ ] **Step 7: 커밋** — `feat(store,types,cluster): 계획 143-2a — 상태 백업 파일 형식(AES-GCM, 머리 AD)·설정 타입·상태 내보내기`.

### Task 3: 상태 백업 API·일정·Task·CLI (143-2b)

**Files:**
- Create: `crates/orbivisor-api/src/state_backup.rs`(핸들러·일정 틱·Task 실행)
- Modify: `crates/orbivisor-types/src/task.rs`(`TaskOp::StateBackup`), `crates/orbivisor-api/src/tasks.rs`(분기), `crates/orbivisor-api/src/backup_jobs.rs`(`tick` 끝에 `state_backup::tick`), 라우터·OpenAPI, `crates/orbivisor-api/src/cluster_upgrades/mod.rs`(`classify`에 `state_backup` 경고), `crates/orbivisorctl/src/…`(`state-backup get|set|run|list|download`)
- Test: `crates/orbivisor-api/tests/state_backup.rs`(FakeStorage·메모리 백엔드 — CI check에 qemu-img 없음)

**Interfaces:**
- Consumes: Task 2 전부, `stores::open_backend`, `stores::task_node`, `tasks::create_task`, `backup_job::next_run`.
- Produces: `GET/PUT /api/v1/cluster/state-backup`(PUT 몸 `{store, schedule, keep}` — key는 받지도 돌려주지도 않음, 응답 `{…, key_fingerprint, status}`), `POST /api/v1/cluster/state-backup/key`(키 만들기·돌리기 → `{recovery_key}` 한 번만), `POST …/state-backup/run` → Task, `GET …/state-backup/files` → `[{name, size, created_at, last_log_index, orbivisord_version}]`(머리는 `read_header`), `GET …/state-backup/files/{name}` → 암호화된 바이트(`application/octet-stream`). 이름은 `^[0-9TZ]{16}\.osb$`만(경로 넘김 막기).
- Produces: `pub async fn tick(state: &AppState, now: u64)`(리더만; `next_run` 지나면 Task, 끝나지 않은 `StateBackup` Task가 있으면 안 만듦).

- [ ] **Step 1: 시험** — `run_writes_encrypted_file_and_prunes`(keep=2로 세 번 → 파일 2개, 풀면 export와 같은 객체), `no_key_is_409`, `no_store_is_409`, `scheduler_only_on_leader`, `key_never_in_get`(GET 응답 JSON에 키 16진이 없음), `rotate_key_changes_fingerprint`, `file_name_validated`(`../x` 400), `non_admin_403`, `audit_on_set_run_download`, `backend_failure_sets_last_error_and_keeps_files`(쓰기 실패 백엔드 → Task 실패, `last_error`, 지우기 안 함), `upgrade_precheck_warns_without_recent_backup`.
- [ ] **Step 2: 실패 확인** → **Step 3: 구현** — Task는 저장소를 열 수 있는 노드(`task_node`)에서: `read_barrier` 뒤 `export_state`, 머리 채워 `encode`, `put`, 그 다음 `list("state/<id>/")`로 keep 넘는 오래된 것 `delete`, status 갱신. 키 만들기는 `MasterKey::generate()`, 응답 `mk.recovery_key()`.
- [ ] **Step 4: 통과** — `cargo test -p orbivisor-api --test state_backup`.
- [ ] **Step 5: CLI** — `orbivisorctl state-backup download <name> -o <file>`는 0600으로 씀. CLI 시험은 기존 orbivisorctl 시험 꼴로 `set`·`run`·`list`.
- [ ] **Step 6: 커밋** — `feat(api): 계획 143-2b — 클러스터 상태 백업 API·일정·Task·CLI`, 보안: 키는 응답에 없음, 복구 키 한 번만, 이름 검사, cluster.admin·감사.

### Task 4: 상태 백업 화면 (143-2c)

**Files:**
- Create: `web/src/settings/StateBackupSection.tsx`, `StateBackupSection.test.tsx`, i18n 키 `stateBackup.*`(ko·en)
- Modify: `web/src/settings/SettingsLayout.tsx`(고가용성 장 옆 "상태 백업"), API 타입(`pnpm gen` 또는 손 타입 — 기존 꼴)

**Interfaces:** Consumes Task 3 API.

- [ ] **Step 1: 시험** — 저장소 고르기(클러스터 안 풀이면 "클러스터 밖 저장소(NFS·S3)를 권장" 안내), 키 없으면 "키 만들기" → 복구 키 대화상자(복사·"보관했습니다" 확인 뒤에만 닫힘), 파일 목록·내려받기 링크, "지금 백업" 단추는 제목 줄 오른쪽, 마지막 실패 문구.
- [ ] **Step 2: 실패 확인** → **Step 3: 구현** → **Step 4: 통과** — `cd web && pnpm vitest run src/settings/StateBackupSection.test.tsx && pnpm tsc -b`.
- [ ] **Step 5: 커밋** — `feat(web): 계획 143-2c — 클러스터 상태 백업 카드`.

### Task 5: 복구 명령 (143-3a)

**Files:**
- Create: `crates/orbivisor-cluster/src/restore.rs`(+ `lib.rs`), `crates/orbivisord/src/restore_state.rs`
- Modify: `crates/orbivisord/src/main.rs`(`Command::RestoreState`), `crates/orbivisor-types/src/cluster.rs`(`ClusterSpec.restore_hold: Option<RestoreHold>`)
- Test: `crates/orbivisor-cluster/tests/restore.rs`, `crates/orbivisord/src/restore_state.rs` 단위 시험

**Interfaces:**
- Consumes: `state_file::decode`, `SnapshotData` 꼴.
- Produces (cluster): `pub fn restore_fresh(path: &Path, meta: &SnapshotMeta, data: Vec<u8>, me: NodeId, hold: RestoreHold) -> Result<(), StoreError>` — `path`가 이미 있으면 거절. 옆 `path.tmp`에 새 db, `install`, 멤버십을 `{me}` 하나(투표·노드)로 바꾼 meta로 저장, 로그 비움·`last_purged = meta.last_log_id`, 투표 `Vote::new(term+1, me)`, `ClusterSpec.restore_hold = Some(hold)`를 객체에 써 넣고 rename.
- Produces (types): `RestoreHold { file: String, created_at: u64, restored_at: u64, as_node: Option<String> }`(serde default·skip).
- Produces (cli): `orbivisord restore-state --file <f> [--recovery-key-file <f>] [--as <노드 이름>] [--force] [--yes] [--list --s3 … --bucket …]`. S3 읽기는 `orbivisor_store` S3 백엔드(자격 환경 변수 `AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY` 또는 `--s3-credentials <파일>`).

- [ ] **Step 1: 시험**(cluster) — `restored_store_opens_as_single_member_leader`(3노드 `TestCluster`에서 export → `restore_fresh` → 그 파일로 1노드 열면 리더, 객체 같음, 멤버십 노드 하나), `refuses_existing_path`, `schema_mismatch_is_clear_error`(`schema_version` 다르면 "install orbivisord {머리 판}" 문구).
- [ ] **Step 2: 시험**(orbivisord) — `refuses_while_daemon_holds_lock`(다른 핸들이 db를 연 채 → 문구 "stop orbivisord first", 파일 그대로), `force_moves_current_aside`, `other_cluster_needs_yes`(머리 cluster_id가 이 노드 `pki`의 클러스터와 다름 → `--yes` 없으면 거절), `as_rewrites_node_id_and_clears_status`(`--as`면 `node-id` 파일 바꿈, 그 노드 `NodeStatus` 기본값, 호스트 신뢰 증명 기록 지움, 노드 인증서를 백업 CA로 새로 냄), `warns_about_encrypted_disks`(KEK가 필요한 디스크가 있으면 출력에 키 공급자 복구 안내), `crash_midway_leaves_old_store`(임시 파일만 남고 `cluster.redb` 없음/옛것 그대로).
- [ ] **Step 3: 실패 확인** → **Step 4: 구현** → **Step 5: 통과** — `cargo test -p orbivisor-cluster --test restore && cargo test -p orbivisord restore_state`.
- [ ] **Step 6: 커밋** — `feat(orbivisord): 계획 143-3a — orbivisord restore-state`, 보안: 다른 클러스터 파일 확인, 복구 키는 파일·표준 입력(인자 아님), KEK 미포함.

### Task 6: 복구 보류 (143-3b)

**Files:**
- Create: `crates/orbivisor-api/src/restore_hold.rs`(`pub fn active(cluster: &Cluster) -> bool`, 확인 핸들러)
- Modify: 보류를 지켜야 할 곳 — HA 다시 켜기, 자동 시작 reconciler, 자동 배치·균형, `backup_jobs::tick`(VM 백업·스냅숏 일정·상태 백업 모두). 실행자는 `git grep -n "fn tick\|autostart\|rebalance\|restart_on" crates/orbivisor-api/src crates/orbivisord/src`로 찾아 하나씩 막는다.
- Modify: 라우터(`POST /api/v1/cluster/restore-confirm`), `orbivisorctl cluster restore-confirm`, web 화면 머리 경고 띠(`web/src/layout/` 기존 띠 꼴) + 확인 대화상자(`as_node`가 있으면 "새 하드웨어로 맡은 노드: 펜싱·PDU 설정을 확인" 줄).

**Interfaces:** Consumes `ClusterSpec.restore_hold`(Task 5).

- 리더가 `restore_hold`를 처음 볼 때 감사 `cluster.restore`(머리의 파일·시각·as_node)를 한 번 남긴다(`RestoreHold.audited: bool`).

- [ ] **Step 1: 시험** — `audits_restore_once`, `hold_blocks_ha_restart`, `hold_blocks_autostart`, `hold_blocks_scheduled_jobs`(VM 백업 작업·상태 백업 모두 Task 안 생김), `manual_start_allowed`, `confirm_clears_and_resumes`(확인 뒤 다음 틱에 돎), `confirm_requires_admin_and_audits`. 웹: 띠 보임·확인 뒤 사라짐.
- [ ] **Step 2: 실패 확인** → **Step 3: 구현** → **Step 4: 통과** — `cargo test -p orbivisor-api restore_hold` + web vitest.
- [ ] **Step 5: 커밋** — `feat: 계획 143-3b — 복구 보류(HA·자동 시작·예약 작업 멈춤)와 확인`, 보안: 옛 상태로 한 디스크를 두 노드에서 돌리지 않음.

### Task 7: QEMU 판 사이 라이브 이동 (143-4)

**Files:**
- Create: `crates/orbivisor-types/src/qemu_version.rs`(공용 판 비교)
- Modify: `crates/orbivisor-driver/src/hypervisor.rs`(`running_machine(id) -> Result<Option<String>>`, `start_incoming`에 `machine: Option<&str>`), `crates/orbivisor-driver/src/qemu.rs`(켠 뒤 QMP `query-machines`로 별칭의 실제 이름을 VM 핸들에; `-incoming` 때 받은 이름을 `-machine`에; `-machine help`에 없으면 오류), `mock.rs`, `crates/orbivisor-peer/src/migration.rs`(`MigrateIncomingRequest.machine: Option<String>`, serde default·skip), `crates/orbivisor-api/src/tasks/migrate.rs`(보냄), `crates/orbivisor-api/src/incoming.rs`(검사), `crates/orbivisor-types/src/node.rs`(`MIGRATE_MACHINE_PIN = "migrate-machine-pin"`, 기능 목록), `crates/orbivisor-api/src/scheduler.rs`(`blocks_every_move`·대상 고르기에 `qemu_version` 까닭)

**Interfaces:**
- Produces: `pub fn parse(v: &str) -> Option<(u32,u32,u32)>`(앞 `v` 허용, 처음 `a.b.c` 또는 `a.b`만, 꼬리 무시); `pub fn may_receive(source: &str, target: &str, machine_known: bool, pin_everywhere: bool) -> Result<(), String>` — 같으면 Ok; 다르면 `pin_everywhere && machine_known && parse(target) >= parse(source)`일 때만 Ok, 둘 중 하나라도 못 읽으면 같은 판만.
- 클러스터 사이(fleet, `Transport::Tunnel`)는 지금처럼 같은 판만 — `incoming.rs`에서 `Tunnel`이면 옛 검사.

- [ ] **Step 1: 시험** — `parse`: `"9.2.0"`, `"9.2.0 (qemu-9.2.0-3.el10)"`, `"v9.2.0-rc1"`→(9,2,0), `"10.0.50"`, `"x.y"`→None. `may_receive`: 같음 Ok, 새 대상 Ok, 옛 대상 Err, 머신 모름 Err, pin 없음 Err, 못 읽음 Err.
- [ ] **Step 2: 시험**(api) — `incoming_accepts_newer_target_with_machine`(mock 대상 9.2.3, 소스 9.2.0, machine `pc-q35-9.2`), `incoming_rejects_older_target`, `old_source_without_machine_needs_same_version`, `fleet_tunnel_keeps_exact_check`, `scheduler_skips_older_qemu_nodes`(VM의 `running_qemu_version` 9.2.3, 대상 노드 9.2.0 → 까닭 `qemu_version`).
- [ ] **Step 3: 시험**(driver) — 가짜 QMP `query-machines`(`{"name":"pc-q35-9.2","alias":"q35"}` 등)로 `running_machine` = `pc-q35-9.2`, 들어오는 명령줄에 `-machine pc-q35-9.2`.
- [ ] **Step 4: 실패 확인** → **Step 5: 구현** → **Step 6: 통과** — `cargo test -p orbivisor-types qemu_version && cargo test -p orbivisor-api --test incoming --test migrate && cargo test -p orbivisor-driver machine`.
- [ ] **Step 7: 커밋** — `feat: 계획 143-4 — 판 있는 머신 꼴을 넘겨 새 QEMU로의 라이브 이동 허용`, 보안: 옛 판으로의 이동은 그대로 거절, 클러스터 사이 이동 불변.

### Task 8: 노드 구성 요소 판 (143-5a)

**Files:**
- Modify: `crates/orbivisor-types/src/node.rs`(`NodeStatus.components: BTreeMap<String, String>`, default·skip), `crates/orbivisord/src/host.rs` 또는 노드 상태를 알리는 곳(켤 때·24시간마다 잼), `crates/orbivisorctl`(`node get`에 보임), web 노드 상세(구성 요소 표)
- Create: `crates/orbivisord/src/components.rs`

**Interfaces:**
- Produces: 키 `qemu`(`qemu_version()`), `kernel`(uname release), `ovs`(`ovs-vswitchd --version` 첫 줄의 판), `ovn`(`ovn-controller --version`), `swtpm`(`swtpm --version`), `redb`(빌드 때 `Cargo.lock`에서 — `build.rs`로 `REDB_VERSION`), `orbivisord`. 명령이 없으면 그 키를 뺀다. 각 명령 5초 제한.
- [ ] **Step 1: 시험** — 출력 파서 단위 시험(각 도구 실제 출력 예), 없는 명령은 빠짐, `data_format` 갱신.
- [ ] **Step 2: 실패 확인** → **Step 3: 구현** → **Step 4: 통과** — `cargo test -p orbivisord components`.
- [ ] **Step 5: 커밋** — `feat: 계획 143-5a — 노드가 구성 요소 판(QEMU·커널·OVS·OVN·swtpm·redb)을 알림`.

### Task 9: 권고 파일 대조 (143-5b)

**Files:**
- Create: `crates/orbivisor-types/src/advisory.rs`(`Kind::Advisories`, 이름 `default`), `crates/orbivisor-api/src/advisories.rs`, `scripts/advisories-sign.sh`, `web/src/security/AdvisoriesCard.tsx`(+test)
- Modify: `crates/orbivisord/src/config.rs`(`[security] advisory_public_key`), orbivisord가 `option_env!("ORBIVISOR_TOOLS_PUBKEY")`를 읽는 곳(같은 상수를 `orbivisor-types` 또는 공용 위치로 옮겨 agent와 함께 쓴다), 경보 규칙 `security_advisory`(`crates/orbivisor-types/src/alert.rs` 기존 노드 경보 꼴), 보안 점검 화면

**Interfaces:**
- Produces: `Advisory { id: String, component: String, affected: String /*"<9.2.3" | ">=9.0.0,<9.2.3"*/, fixed: Option<String>, severity: Severity /*low|medium|high|critical*/, summary: String }`; `AdvisoriesSpec { json: String, signature: String /*16진 64바이트*/, imported_at: u64, count: u32 }`; `pub fn verify_and_parse(json: &[u8], sig_hex: &str, pubkey: &[u8;32]) -> Result<Vec<Advisory>, AdvisoryError>`; `pub fn findings(advisories: &[Advisory], nodes: &[Node]) -> Vec<Finding>`(`Finding { node, component, current, fixed, id, severity }`, 판 비교는 Task 7 `qemu_version::parse`를 일반 판에도 씀, 못 읽는 판은 대조하지 않음).
- Produces: `POST /api/v1/advisories`(몸 `{json, signature}`, 크기·개수 상한, 서명 틀리면 400, 키 없으면 409 "no advisory public key"), `GET /api/v1/advisories`(요약), `GET /api/v1/advisories/findings`. CLI `orbivisorctl advisories import <json> <sig>|list|findings`.
- [ ] **Step 1: 시험** — `verify_ok`, `verify_bad_sig`, `too_large`, `too_many`, `range_match`(`<9.2.3`에 9.2.0 걸림·9.2.3 안 걸림, `>=9.0.0,<9.2.3`), `findings_per_node`, `alert_once_per_node_for_high`, `import_requires_admin_and_audits`, `no_key_409`. 웹: 카드에 노드별 줄과 "올리기 방법" 링크(`docs/guide/patching.md` 안내서 경로), 파일 올리기.
- [ ] **Step 2: 실패 확인** → **Step 3: 구현** → **Step 4: 통과** — `cargo test -p orbivisor-api advisories && cd web && pnpm vitest run src/security`.
- [ ] **Step 5: 커밋** — `feat: 계획 143-5b — 서명된 취약점 권고 파일 가져오기·노드 판 대조·경보·보안 점검 카드`, 보안: 서명 확인 전에는 쓰지 않음, 상한.

### Task 10: 절차서·개발 점검·보안 검토·랩 (143-6)

**Files:**
- Create: `docs/guide/patching.md`
- Modify: `scripts/test-all.sh`(`web` 단계에 `pnpm audit --prod --audit-level high`), `docs/index.md`(계획 목록), `docs/guide/` 백업 안내서(상태 백업·복구 절), 설계서 상태 줄

- [ ] **Step 1: patching.md** — 설계서 143-6의 목록 그대로: 구성 요소별 VM 멈춤 여부 표, 롤링 업그레이드 순서(노드 비우기 → QEMU 패키지(apt·dnf·손 빌드) → 되돌리기), 판 사이 이동은 143이 깔린 다음 업그레이드부터, 업그레이드 전 확인(상태 백업·사본), 되돌리기, redb 5 옮기기 방법, 스키마 판 규칙, 상태 복구 절차(복구 보류·키 공급자 복구 포함).
- [ ] **Step 2: test-all** — `bash scripts/test-all.sh web`가 svc01에서 통과(audit 실패하면 높음 이상만 고치거나 기록).
- [ ] **Step 3: 보안 검토** — 새 에이전트(설계서 보안 절 + 가지 diff `git diff origin/main...feat/plan143`)로 검토, 고친 것을 계획 끝 "보안 검토 뒤 고친 것"에 적음.
- [ ] **Step 4: 전체 시험** — svc01 `svctest-all.sh … p143-all "fmt clippy test-rest web"` 녹색, `data_format` 시험 녹색.
- [ ] **Step 5: 머지·랩** — main ff, 랩 배포(인계 메모의 배포 순서). 랩 시험: 상태 백업 저장소를 bk 풀로 → 지금 백업 → svc02에서 `restore-state --config <시험 설정>`(data_dir이 옆 시험 디렉터리 — 데몬은 그대로) → 객체 수 확인, 권고 파일 가짜 키로 가져오기·대조, 화면 사진 `~/ai-pjt/opLite-wt/shots-p143/`.
- [ ] **Step 6: 커밋** — `docs: 계획 143-6 — 패치 절차서·실행 후 기록`.

## 실행 후 기록(143-6, 2026-12-22)

- **시험.** svc01 `svctest-all.sh … p143 "fmt clippy test-rest web"` 녹색(4ebb08b8). Mac에서 `orbivisor-cluster --test three_nodes`의
  `concurrent_creates_on_two_nodes_keep_the_folder_quota`가 부하(평균 10–20) 아래 Timeout으로 떨어짐 — main 1c119006에서도 같아 143과 무관,
  svc01에선 통과.
- **main.** ff 4ebb08b8, 랩 svc01·svc02 배포.
- **상태 백업.** 랩 백업 저장소 `lab-store`(bk 풀) → 키 만들기 → 지금 백업: Task 성공, `20261222T033843Z.osb` 94.8 MiB(로그 위치 1590977),
  설정 화면에 지난 성공·다음 실행(02:30 UTC)·파일 목록. 클러스터 안 풀이라 "클러스터 밖 저장소 권장" 띠가 보임.
- **복구.** 받은 파일을 svc02에서 옆 설정(`data_dir=/var/tmp/rs143/data`, 데몬은 그대로)으로 `restore-state`: `--as` 없이는 "이 노드는 백업
  노드 목록에 없음" 거절, `--as svc02`(복구 키 표준 입력)로 성공 — 이 노드 하나 투표 멤버, 펜싱·PDU 확인 안내. 다시 돌리면 `--force` 없이
  거절. `cluster` 0700·`cluster.redb` 0600·`pki` 0700. `recover-quorum`(보기만)으로 마지막 로그 1590977·투표 멤버 svc02 하나 확인, redb
  180M(원본 183M). 복구한 상태로 데몬을 띄워 객체 수를 견주지는 않음(옆 데몬이 랩 VM·OVS를 건드릴 수 있어서).
- **권고.** 두 노드 설정에 시험 키 `[security] advisory_public_key`(백업 `orbivisord.toml.pre143adv`), qemu `<10.1.3` 높음 + swtpm
  `<0.8.0` 낮음 파일: 가져오기 성공, 대조는 두 노드 qemu 10.1.2만, 경보 `security_advisory` 노드마다 한 건. 하루 이른 파일 409
  `advisories_older`, 바꾼 파일 400 `bad_signature`. 끝에 빈 권고(더 새 파일)를 가져와 경보를 풀어 둠.
- **화면.** `~/ai-pjt/opLite-wt/shots-p143/`: 01 알려진 취약점 카드, 02 설정 › 상태 백업, 03 노드 구성 요소 판.

## 보안 검토 뒤 고친 것

검토 두 번(갈래 모음 `feat/plan143-m` 하나, 복구 보류 T6 하나). 높음은 T6 검토의 "보류 중 되살린 Task 실행" 하나, 나머지는 중간·낮음.

**1차 검토(상태 백업·복구·권고·QEMU, cef741a5)**

| 지적 | 고침 |
|---|---|
| 상태 백업 설정 PUT과 키 돌리기가 리비전 없이 써서 서로 되돌림(아무도 모르는 키로 봉인) | 둘 다 다시 읽고 리비전 걸어 씀, 계속 부딪히면 409 `state_backup_busy` |
| `--force` 복구 뒤 옛 생존 노드가 같은 CA로 다시 붙음 | 복구 보류 중 Raft RPC는 지금 멤버십만 받음(eba859f7, 아래) |
| 백업 목록이 파일 전체를 내려받음 | `Backend::get_prefix`(로컬 앞부분, S3 Range)로 머리만 |
| 복구가 pki를 먼저 바꿔 실패하면 옛 저장소+새 인증서 | `pki.restoring`에 다 쓰고, 저장소 이름 바꾸기를 마지막으로, 그 앞 실패는 되돌림 |
| QEMU 판 비교가 배포판 릴리스(-3.el10)를 무시 | a.b.c 같으면 릴리스 견줌, 못 읽으면 같은 글만 |
| 권고 파일 재전송(옛 파일로 새 권고 숨기기)·서명 영역 구분 없음 | `{"generated_at","items"}`, 서명 앞붙임 `orbivisor-advisories-v1\n`, 옛 파일 409 `advisories_older` |
| 같은 초 파일 이름 덮어씀, 보관 정리가 이름(노드 시계) 차례 | `-1`, `-2` 붙임, 정리·목록은 머리의 로그 위치 차례, 방금 쓴 파일은 안 지움 |
| 키·풀린 상태가 메모리에 남음 | `Zeroizing`(serde 안 사본은 남음) |
| 복구 임시 저장소가 잠시 0644 | redb가 열기 전에 0600, 클러스터 디렉터리 0700 |
| 복구 점검이 열린 쪽으로 실패 | 인증서 못 읽으면 `--yes`, 저장소 여는 뜻밖의 오류는 멈춤(망가진 것만 `--force`) |

**2차 검토(복구 보류, eba859f7)**

| 지적 | 고침 |
|---|---|
| 높음: 실행기가 되살린 Task를 보류 중 실행 | 복구보다 앞선 Task는 시작·재개 안 함, 리더 회차·확인이 상태만 실패로(정리 없이), 못 끝내면 409 `restore_tasks_busy` |
| 정리기·실행기 정리(고아 볼륨·스냅숏, 예약 되돌리기, 잠금 풀기)가 옛 상태로 지움 | 보류 중 멈춤(끝난 Task·세션·토큰 지우기만) |
| 업그레이드 관리자·VMware 이전 스케줄러·두 노드 넘겨받기 펜싱이 안 멈춤 | 보류 중 멈춤 |
| 손으로 켜기는 `vm.power`만 있으면 됨 | 보류 중 루트 `cluster.admin`만, 다른 사용자 409 `restore_hold` |
| reconciler가 멈춘 QEMU를 이어서 실행 | 보류로 막음 |
| 감사 `cluster.restore`가 표시 뒤라 잃을 수 있음 | 표시보다 먼저 |
| 옛 생존 노드의 Raft RPC가 되살린 로그를 덮음 | 보류 중 지금 멤버십의 다른 노드만(비운 노드의 합류는 그대로) |

**남은 빈틈**(2026-12-22 브랜치 fix/plan143-gaps에서 다룸)
- ~~reconciler 이어서 실행 막기(2차 6번)는 따로 시험 없음~~ → `reconciler/tests/restore_hold.rs`(켜기·opld가 멈춘 채 둔 QEMU 이어서
  실행 막기, 손으로 켠 VM만 켬, 확인 뒤 이어짐; 보류 검사를 끄면 실패함을 확인).
- ~~clippy를 `fake-vsphere` 기능으로는 돌리지 않음~~ → `scripts/test-all.sh`의 clippy 단계가 이미 `--all-features`(fake-vsphere
  포함)로 돈다. Mac에서 `orbivisor-api/fake-vsphere,orbivisord/fake-vsphere`로 따로 돌려도 경고 없음. 고칠 것 없음.
- ~~`restore-state --s3`·`--list`는 인자 시험만~~ → 가짜 S3 서버(HTTP)로 `run` 그대로 시험(`restores_from_an_s3_bucket`: 접두사·경로
  방식·목록·복구). 이때 찾음: 사설 CA·http 끝점을 줄 수 없어 그런 저장소에서는 복구하지 못했다 → `--s3-ca-file`·`--insecure-http`.
  랩에는 S3가 없어 실제 MinIO·RGW로는 아직 안 함.
- ~~생존 노드에서 돌던 VM이 복구된 상태에선 다른 노드에 배정된 경우~~ → 노드가 보류의 `running_on`에 적고(`started`와 같은 기록을
  리비전 걸어 고쳐 둘 중 하나만), 손으로 켜기는 409 `vm_running_elsewhere`, 확인이 그 노드에 켜진 채 배정(기능 `restore-running-on`).
- `ClusterSpec`이 `deny_unknown_fields`라 보류 중엔 옛 orbivisord가 상태를 못 읽음 → 판단: 고치지 않음. 같은 판끼리만 복구하고
  보류 중엔 업그레이드가 멈추며, 새 칸(`running_on`)은 모든 노드가 기능을 알릴 때만 쓴다(옛 칸 더하기의 기존 규칙과 같음).
- 보안 검토 뒤 고친 것: 두 노드가 같은 VM을 서로 덮어 쓰기가 끝없이 오감(높음) → 덮지 않고 오류 로그. 확인 도중 새로 적힌 항목이 보류와
  함께 사라짐(중) → 배정한 목록과 같을 때만 보류를 지우고 아니면 다시. 기능 검사가 되살린 상태의 사라진 노드까지 셈(중) → 지금 멤버만,
  꺼지면 한 번 알림. 꺼진 VM의 오래된 항목(중) → 노드가 지우고, 없는 노드는 건너뜀, 감사에 VM→노드. 남은 한계: 관리자가 생존 노드가
  붙기 전에 손으로 켜면 두 곳에서 돌 수 있다(문서에 "모두 붙인 뒤").
