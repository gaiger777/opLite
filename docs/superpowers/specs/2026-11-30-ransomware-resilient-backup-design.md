# 랜섬웨어에 강한 백업 — 백업 잠금·S3 객체 잠금 확인·시점 되돌리기·의심 백업 탐지 (설계)

상위 설계: 백업 저장소(계획 68, `docs/superpowers/specs/` 계획 68 설계 — 청크·인덱스·매니페스트 v3, GC, 검증, 넘겨받기), 원격 복제·DR(계획 76).

로드맵(2026-11-25 차별화 분석): "ransomware-resilient backup (immutability, anomaly detection, clean restore point)". Proxmox Backup Server는 스냅숏마다
`protected` 표시가 있지만 관리자가 언제든 풀 수 있고, 이상 탐지가 없다. VMware는 백업을 제3자(Veeam 따위)에 맡긴다 — Veeam은 강화 저장소(리눅스 `chattr +i`)·
S3 객체 잠금 불변 백업·인라인 악성 코드 탐지를 판다. Orbivisor는 백업·저장소·복제가 한 제품 안에 있으니 잠금과 탐지를 따로 사지 않아도 되게 한다.

## 0. 위협 모형(무엇을 막고 무엇은 못 막나)

1. **도둑맞은 관리자 자격 증명(API·웹)** — 공격자가 백업을 지우고, 보존 규칙을 줄이고, 저장소를 지우고, 원본을 지워 원격 사본까지 지운다(계획 76 실험실 시험에서
   "원본을 지우자 DR 사본도 함께 지워졌다"). → **Orbivisor 백업 잠금**이 막는다(§3). 잠금은 누구도(관리자도) 앞당기거나 풀 수 없다.
2. **노드 루트 탈취** — 루트는 Raft 상태와 로컬 풀 파일을 직접 지울 수 있다. Orbivisor 잠금은 여기서 지켜 주지 못한다(정직하게 문서). → **S3 객체 잠금 저장소**
   (버전 관리 + 기본 보존 COMPLIANCE)가 막는다: 공격자가 Orbivisor의 S3 키로 지워도 지우기 표식만 생기고 옛 버전은 남는다. Orbivisor가 버킷의 보호 상태를 확인해
   보이고(§4.1), 공격 앞 시점으로 저장소를 **되돌린다**(§4.2).
3. **게스트 안 랜섬웨어** — 게스트가 디스크를 암호화하면 다음 백업들이 암호문을 담고, 보존 규칙이 깨끗한 옛 백업을 밀어낸다(`keep.last: 7`이면 일주일 뒤 깨끗한
   백업이 없다). → **의심 백업 탐지**(§5): 바뀐 양과 압축률이 평소와 크게 다르면 백업에 의심 표시·경보를 하고, 그 VM의 마지막 깨끗한 백업을 자동으로 잠근다.
4. 범위 밖: 노드 시계 조작, S3 버킷 주인 계정 탈취(COMPLIANCE면 주인도 못 지우지만 계정을 닫으면 끝), 백업 안 파일 단위 악성 코드 검사(바이러스 백신), 두 사람 승인.

## 1. 지금 있는 것(조사 2026-11-30)

- 백업 `Backup{spec: vm, pool|store, job, origin, incremental…; status: phase, created_at, parent, base, store_stats{logical, read, new_chunks, new_bytes, reused,
  zero}, verify, replicas}`(`orbivisor-types/src/backup.rs`). 지우기 `DELETE /backups/{key}?force`(`backups.rs` `delete_backup`·`start_delete`) — 부모·라이브 복원·
  파일 복원 세션만 막는다. `force`는 파일을 두고 리소스만 지울 수도 있다.
- 지우기를 부르는 곳: API, 백업 작업 보존(`backup_jobs.rs` `prune` → `start_backup_delete`), 청소부(받다 멈춘 사본, `janitor.rs`), 지우기 Task가 원격 사본을 지움
  (`tasks/replicate.rs` `delete_copies` — 원격에 `DELETE /backups/{copy}`).
- 저장소 `BackupStore{backend: pool|s3, encryption, read_only, gc, verify, max_streams}`(`backup_store.rs`), PATCH·지우기(백업이 있으면 409)·GC(표시·쓸기, 참조 없는
  청크만 지움)·검증·scan(읽기 전용으로 붙인 저장소의 백업 들여오기)·넘겨받기. S3 백엔드(`orbivisor-store/src/backend/s3.rs` — put·get·head·delete·list·rename(복사+
  지우기)·touch), 가짜 S3(`fake_s3.rs`, 버전 관리 없음). CI `backup-s3`는 SeaweedFS 4.50(버전 관리·객체 잠금을 안다).
- 풀 `StoragePool{backups: bool}` — 백업이 있으면 풀 지우기 409(`check_no_backups`).
- 경보 조건(`alert.rs` `AlertCondition`), 백업 경보 `backup_verify_failed`·`backup_store_unavailable`·`backup_job_failed`.
- 잠금·이상 탐지·버전 관리 확인·되돌리기는 없다.

## 2. 고른 것과 견준 길

- **잠금 모양: 백업마다 절대 시각 `locked_until`(채택) vs 저장소의 "보존 기간"만.** 절대 시각은 앞당길 수 없다 — 정책을 0으로 바꿔도 이미 찍힌 잠금은 그대로다.
  잠금의 근원은 둘: (a) **대상 정책** — 저장소 `immutability.days`·풀 `backup_lock_days`. 그 대상의 `ready` 백업은 `created_at + days`까지 잠긴다. 정책은 **늘리기만**
  된다(줄이기·끄기 409 `lock_policy_decrease`) — 그래서 정책에서 그때그때 셈해도(지연 계산) 앞당겨지지 않고, 정책을 켜면 이미 있는 백업도 곧바로 잠긴다(사고 대응에
  쓸모 있다). (b) **손 잠금·자동 잠금** — `status.locked_until`(늘리기만). 실제 잠금 = 둘 중 늦은 것. `ready`가 아닌 백업(만드는 중·실패)은 잠그지 않는다.
- **줄이기 금지(채택) vs 거버넌스 모드(관리자가 2FA로 풀기).** Orbivisor에서 관리자가 가장 센 역할이라 "관리자는 풀 수 있음"이면 위협 1을 막지 못한다. 한 종류(S3의
  COMPLIANCE와 같은 뜻)만 둔다. 실수로 길게 잠그는 것을 막으려 한도(3650일)와 확인 문구를 둔다(웹·CLI `--confirm`). 공간 고갈 공격(모두 길게 잠금)은 정직하게
  문서한다 — 할당량·경보로 본다.
- **원격 사본 보호: 받는 쪽 대상 정책(채택) vs 원본이 사본 지우기를 멈춤.** DR 클러스터의 받는 풀·저장소에 정책을 두면 그 사본은 받는 클러스터의 규칙으로 잠긴다.
  원본이 지우면 원격이 409 `backup_locked`로 거절하고 원본의 지우기 Task는 지금처럼 "지우지 못한 사본" 줄을 남긴 채 원본만 지운다. 원본 쪽 클러스터를 통째로
  빼앗겨도 DR 사본이 남는다 — 계획 76의 발견을 고친다.
- **저장소 쪽 강제: S3 객체 잠금을 확인만(채택) vs Orbivisor가 객체마다 보존 머리글을 씀.** 객체마다 `x-amz-object-lock-retain-until-date`를 쓰면 청크를 다시 쓸 때마다
  (중복 제거로 몇 년 쓰이는 청크) 보존을 늘려야 하고(백업마다 청크 수만큼 `PutObjectRetention`), Content-MD5가 필요하다. 대신 **버킷의 기본 보존**(운영자가 만듦)과
  **Orbivisor 키에 `s3:DeleteObjectVersion`·`s3:PutBucket*`·`s3:BypassGovernanceRetention`이 없음**에 기댄다: Orbivisor는 버전 없이 지우므로(지우기 표식만) 키를 빼앗겨도
  옛 버전은 수명 주기 규칙(운영자가 정함, "이전 버전 N일 뒤 지움")까지 남는다. Orbivisor는 버킷 버전 관리·객체 잠금 설정을 읽어 보이고 약하면 경고한다(§4.1).
  권하는 버킷·IAM 정책은 안내서에 둔다.
- **되돌리기: 버전을 현재로 복사(채택) vs 지우기 표식을 지움.** 표식 지우기는 `DeleteObjectVersion`이 들어 위 권고와 맞지 않다. `CopyObject`(`x-amz-copy-source:
  key?versionId=v`)는 `GetObjectVersion`·`PutObject`만 든다. 되살린 만큼 공간을 더 쓰지만 공격 뒤에는 받아들인다.
- **로컬 풀 강제(`chattr +i`): 안 함.** orbivisord가 루트로 돌고 공격자도 루트면 `chattr -i` 한 줄이다. 로컬 풀 잠금은 위협 1만 막는다고 문서하고, 위협 2는 S3
  객체 잠금 저장소나 다른 클러스터(자기 정책을 가진 DR)를 권한다.
- **탐지 신호: 저장소 백업의 새 데이터 비율·압축률(채택) vs 엔트로피 표본 vs 게스트 파일 목록.** 암호화된 데이터는 거의 압축되지 않고 한꺼번에 많이 바뀐다. 저장소
  백업은 이미 청크마다 zstd로 누르므로 원래 바이트 수만 더 세면 거의 공짜다. 엔트로피 표본은 압축률과 겹치고, 파일 목록은 게스트 에이전트·파일 시스템 해석이
  든다(범위 밖). **풀 백업(qcow2)은 탐지하지 않는다** — 문서에 "저장소 백업만".
- **탐지 뒤: 표시·경보·마지막 깨끗한 백업 자동 잠금(채택) vs 백업 작업 멈춤.** 멈추면 오탐 때 보호가 끊긴다. 백업은 계속 뜨고, 깨끗한 지점이 보존 규칙에 밀려 사라지지
  않게 잠근다.

## 3. 백업 잠금

### 3.1 타입

- `BackupStatus.locked_until: Option<u64>`(손·자동 잠금, 유닉스 초). `BackupStatus.lock_reason: Option<String>`(`"manual by <user>"`, `"last clean backup before
  suspicious <backup>"`).
- `BackupStoreSpec.immutability: Option<Immutability{days: u32}>`(1~3650). `StoragePoolSpec.backup_lock_days: Option<u32>`(1~3650, `backups: true`인 풀만 — 아니면 400).
- 순수 함수(`orbivisor-types::backup_lock`):
  - `effective_lock(backup, policy_days: Option<u32>) -> Option<u64>` — `phase == ready`일 때만, `max(status.locked_until, created_at + days·86400)`.
  - `is_locked(backup, policy, now) -> bool`.
  - `check_policy_change(old: Option<u32>, new: Option<u32>) -> Result<(), LockPolicyError>` — 줄이기·끄기는 오류, 늘리기·켜기는 됨.
  - `extend(current: Option<u64>, until: u64, now) -> Result<u64, ..>` — 지금보다 앞이거나 지금 잠금보다 앞이면 오류, `now + 3650일` 넘으면 오류.
- 백업 뷰(API 응답)에 셈한 값을 넣는다: `status.lock: {until, source: policy|manual|auto, reason?}`(읽기 전용, Raft에는 쓰지 않음 — 뷰에서 셈).

### 3.2 강제(모두 409 `backup_locked`, 문구에 언제까지·왜)

- `DELETE /backups/{key}`(`force` 포함 — 리소스만 잊기도 막음).
- 백업 작업 보존: `prune`이 고른 것 가운데 잠긴 백업은 지우지 않고 건너뛴다(오류로 세지 않음, 작업 상태에 `kept_locked: n`).
- 청소부의 받다 멈춘 사본은 `ready`가 아니라 잠기지 않는다 — 그대로.
- 원격에서 온 사본 지우기(`DELETE /backups/{copy}` — 원본의 지우기 Task가 부름)도 같은 409. 원본 쪽 Task는 지우지 못한 사본 줄에 "locked on remote until …"을 남긴다.
- 저장소 `PATCH`·풀 `PATCH`·선언형 적용·Terraform: 정책 줄이기·끄기 409 `lock_policy_decrease`. 저장소·풀 지우기는 백업이 있으면 이미 409.
- 저장소 `read_only` 켜기·넘겨주기는 그대로(지우지 않음). 넘겨받은 클러스터는 정책을 그대로 받는다(스펙에 있음).
- 잠긴 백업의 GC: 백업이 있으니 청크가 남는다(바꿀 것 없음).
- 증분 체인: 부모는 자식이 있는 한 못 지우므로 잠긴 자식이 체인을 지킨다(바꿀 것 없음, 시험으로 못 박음).

### 3.3 API

- `POST /backups/{key}/actions/lock {"days": n}` 또는 `{"until": t}` — 관리자(`backup.lock` = admin 권한, 폴더 상속 없음), 늘리기만. 200 백업 뷰. 감사에 남김.
- 풀기 API는 없다.
- 기능 상수 `backup-locks`(모든 노드가 알아야 정책·잠금을 받음 — 409 `cluster_upgrading`).

## 4. S3 객체 잠금 확인과 시점 되돌리기

### 4.1 보호 상태

- 백엔드 트레이트에 `protection() -> Result<Option<BucketProtection>, StoreError>`(로컬은 `None`). S3: `GET ?versioning`(`Enabled`|`Suspended`|없음),
  `GET ?object-lock`(`ObjectLockEnabled`, 기본 보존 `Mode`·`Days`|`Years`; 404 `ObjectLockConfigurationNotFoundError`면 없음). 403이면 "알 수 없음"(키에 읽기 권한
  없음 — 권장 정책에 `s3:GetBucketVersioning`·`s3:GetBucketObjectLockConfiguration`을 넣음).
- `BackupStoreStatus.protection: Option<StoreProtection{versioning, object_lock_mode?, object_lock_days?, checked_at, warning?}>` — 저장소 연결 확인 때와 하루 한 번
  (저장소 Task 노드가 씀). 경고: 버전 관리 꺼짐("deletes are final"), 객체 잠금 없음("versions can be deleted by anyone with the key"), GOVERNANCE("can be bypassed"),
  기본 보존이 `immutability.days`보다 짧음.
- 웹 저장소 화면에 "저장소가 강제하는 불변성: 예/아니오"와 경고.

### 4.2 시점 되돌리기 Task `backup-store-recover`

- `POST /backup-stores/{key}/actions/recover {"before": t, "dry_run": bool}` — 관리자, S3 저장소, 버전 관리 `Enabled`(아니면 409 `store_not_versioned`), 이 클러스터가
  주인(`read_only`이면 409 — 넘겨받은 뒤 되돌림), 다른 저장소 Task 없음(쓰기 잠금을 쥠 — 백업·GC와 겹치지 않음).
- 걸음: `ListObjectVersions`(접두사 전체, 쪽마다) → 키마다 `before` 이하의 가장 새 진짜 버전 V와 지금 버전 L. (a) L이 지우기 표식이거나 L이 `before` 뒤 버전이고
  V가 있으면 V를 현재로 복사(`CopyObject ?versionId`). (b) V가 없으면(그 뒤에 생긴 키) `snapshots/`·`keys/`·`store.json` 아래만 지우기 표식을 남기고(공격자가 쓴
  가짜 매니페스트 따위), `chunks/`는 GC에 맡긴다. 진행을 Task 진행률로(키 수).
- 끝나면 저장소의 Backup 리소스를 맞춘다: 되살린 매니페스트마다 Backup 리소스가 없으면 만들고(scan과 같은 길 — 지금 scan은 읽기 전용 저장소만이라 주인 저장소에도
  쓰게 나눔), 매니페스트가 없어진 Backup은 `failed`("not in the store after recover to <t>")로 둔다. 그 뒤 메타데이터 검증을 권한다(결과 문구).
- `dry_run`: 바꾸지 않고 `{restore: n, hide: m, keys: n, sample: [..20]}`를 Task 결과에.
- 가짜 S3에 버전 관리(버전 id, 지우기 표식, `?versions` 나열, `?versionId` 읽기·복사, `?versioning`·`?object-lock` 읽기 — 시험 손잡이로 설정)를 더한다. CI `backup-s3`
  (SeaweedFS)에 버전 관리 버킷으로 "지우고 되돌리고 복원" 시험 하나.
- 클러스터를 통째로 잃었을 때: 새 클러스터에 저장소를 붙이고(키 필요 — 지금처럼) 넘겨받은 뒤 되돌린다(안내서).

## 5. 의심 백업 탐지

### 5.1 신호

- `StoreBackupStats.new_raw_bytes`(새로 올린 청크의 누르기 전 바이트)를 더한다. 백업 하나의
  - 바뀐 비율 `change = new_raw_bytes / logical_bytes`(이미 저장소에 있던 청크는 바뀌지 않은 것 — 전체·증분 모두 같은 식).
  - 압축률 `ratio = new_bytes / new_raw_bytes`(암호화 저장소도 압축이 먼저라 같다). 새 청크가 1 MiB 미만이면 압축률을 보지 않는다.
- 기준: 같은 VM·같은 저장소의 앞선 `ready` 백업 가운데 의심이 아닌 최근 10개(최소 3개 — 모자라면 판정 안 함, `assessment: insufficient_history`)의 `change`·`ratio`
  중앙값.
- 판정(순수 함수 `assess(history, current) -> Assessment`): **의심** = `change ≥ max(3 × 기준 change, 0.10)` **그리고** `ratio ≥ 0.90` **그리고** 기준 ratio ≤ 0.80
  (원래 잘 안 눌리는 VM — 미디어·암호화된 DB — 은 판정 안 함). 문턱은 상수(설정 없음 — 첫판). 이유 문구: `"62% of the disk changed (usual 3%) and new data does not
  compress (0.99, usual 0.41)"`.

### 5.2 결과

- `BackupStatus.suspicion: Option<Suspicion{at, change, ratio, baseline_change, baseline_ratio, reason, dismissed_by?, dismissed_at?}>` — 저장소 백업 Task가 `ready`로
  쓸 때 함께.
- 의심이면: (1) 경보 조건 `backup_suspicious`(리더가 평가, 대상 백업 — 무시하거나 백업을 지우면 풀림, 심각도 critical 기본), (2) 그 VM의 마지막 깨끗한 `ready`
  백업(같은 저장소, 의심 아님)에 `locked_until = max(지금 값, now + 14일)`, `lock_reason`. 손으로 늘릴 수 있다.
- `POST /backups/{key}/actions/dismiss-suspicion` — 관리자, 오탐으로 표시(경보 풀림, 기준에 다시 들어감). 감사.
- 기능 상수 `backup-suspicion`.

## 6. 웹

- 백업 목록: 자물쇠 표시(마우스 올리면 "잠김 ~ 2026-12-30, 저장소 정책 30일"), 의심 표시(빨간 방패). 지우기 단추는 잠기면 끄고 까닭을 보임. 거르기 "잠긴 것"·"의심".
- 백업 상세: 잠금 칸(늘리기 대화상자 — 날 수, 확인 문구는 백업 이름), 의심 칸(신호 그림 — 바뀐 비율·압축률 막대와 평소 값, "오탐으로 표시").
- 복원 대화상자: 의심 백업을 고르면 경고와 "마지막 깨끗한 백업으로" 단추.
- 저장소 만들기·설정: 불변 날 수(줄일 수 없다는 경고), S3 보호 상태, "시점으로 되돌리기"(먼저 미리 보기 → 결과 → 확인 문구 저장소 이름).
- 풀 설정(백업 풀): 백업 잠금 날 수.
- 도움말 판(계획 77 방식) — 위협 모형 세 줄과 권하는 구성(S3 객체 잠금 + 정책 + DR 받는 쪽 정책).

## 7. CLI·선언형·Terraform·문서

- `orbivisorctl backup lock <name> --days N --confirm <name>`, `backup dismiss-suspicion <name>`, `backup-store recover <name> --before <RFC3339> [--dry-run]
  --confirm <name>`, `backup-store create/update --immutable-days N`, `pool update --backup-lock-days N`. 목록에 LOCKED·SUSPECT 열.
- 선언형 `backup_store`·`storage_pool`에 칸(줄이기는 계획 단계에서 오류). Terraform 자원도 칸(줄이기는 apply 오류 그대로 보임).
- `docs/guide/backup.md` "랜섬웨어 대비" 절: 위협 모형, 권하는 버킷(버전 관리 + 객체 잠금 COMPLIANCE + 수명 주기) 만들기 예(aws·mc·SeaweedFS), 최소 IAM 정책,
  되돌리기 순서, 한계.

## 8. 시험

- 타입: `effective_lock`·`check_policy_change`·`extend`·`assess`(경계 — 기록 부족, 원래 안 눌리는 VM, 문턱 바로 아래·위), 버전 되돌리기 계획(키마다 고름) 순수 함수.
- API: 잠긴 백업 지우기·force 409, 보존이 잠긴 것 건너뜀, 정책 줄이기 409(저장소·풀·선언형), 손 잠금 늘리기만, 받는 쪽 정책으로 원격 사본 지우기 409 — 원본은 지워지고
  사본 남음, 의심 판정·자동 잠금·경보·무시, 되돌리기(가짜 S3 — 백업 둘 → 공격자가 지우고 덮어씀 → dry_run 수 → 되돌림 → 복원 성공 → 공격 뒤 백업은 failed).
- 웹: vitest(자물쇠·의심·대화상자·지우기 꺼짐), e2e 하나(잠근 백업 지우기 거절 문구).
- CI SeaweedFS: 버전 관리 버킷 보호 상태 읽기 + 되돌리기.
- 실험실: 백업 풀 정책 → 지우기 거절, 게스트 안에서 디스크를 무작위로 덮어써(`dd if=/dev/urandom`) 다음 저장소 백업이 의심으로 잡히고 앞 백업이 잠기는지, 로컬
  가짜 S3가 아닌 실험실 S3(SeaweedFS를 svc02에 컨테이너 없이 바이너리로 — 안 되면 API 시험이 맡고 기록)로 되돌리기.
