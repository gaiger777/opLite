# 계획 113 설계 — VMware 대량 이전 마무리(이전 보고서·실패 한꺼번에 다시) + 공개 백업 API(VADP 같은 것)

작성일: 2026-12-16
기준 트리: `7afdc053`(계획 110 끝). 로드맵 "113 bulk VMware migration + public backup API (VADP-like)".
상위 문서: `2026-11-25-vmware2-design.md`(계획 72 — vCenter 일괄 이전·따뜻한 이전·전환·되돌리기), `2026-11-23-backup-store2-design.md`(계획 68 — fleecing 읽기, NBD 클라이언트), `2026-11-24-file-restore-design.md`(계획 69 — 노드 메모리 세션 + Task 모양).

## 1. 지금 있는 것 (코드로 확인)

**VMware 대량 이전 — 거의 다 있다(계획 72).**

| 바라는 것 | 있는 곳 |
|---|---|
| vCenter·ESXi 원본 등록(지문 고정, 비밀번호는 보기에서 뺌) | `POST /vmware-sources`, `crates/orbivisor-api/src/vmware_sources.rs` |
| 인벤토리 나무와 VM 여러 대 고르기 | `GET /vmware-sources/{key}/inventory`, 웹 `web/src/migrate/create/vmware.tsx` |
| 네트워크·데이터스토어·폴더·노드 매핑 | `VmwareMigrationSpec` 매핑 규칙(`crates/orbivisor-types/src/vmware.rs`), 미리 확인 `POST /vmware-migrations/{key}/preflight` |
| 물결(계획 하나 ≤ `MAX_MIGRATION_VMS` = 200)과 동시 수(계획·호스트·노드당) | `vmware_scheduler.rs` |
| VM마다 진행률(회차·복사 바이트·예상 델타·다음 동기화) | `VmwareVm.status`, `GET /vmware-vms`, CLI `vmware migration get` |
| 실패 다시 하기(항목 하나) | `POST /vmware-vms/{key}/retry` |
| 따뜻한 이전(CBT)·전환·자동 되돌림·되돌리기·마무리 | `tasks/vmware*.rs`, `/vmware-vms/{key}/{cutover,revert,finalize}` |
| 가짜 vSphere와 vcsim 시험 | `vmware/fake.rs`, `tests/vcsim.rs`(GitHub `vmware-sim` 작업) |

**빈 곳 두 개.**
1. **이전 보고서가 없다.** 물결이 끝나면 운영자는 "몇 대가 끝났고, 몇 대가 실패했고, 각각 얼마나 내렸고(downtime), 얼마를 옮겼나"를 표로 남겨야 한다(변경 관리·감사). 지금은 항목을 하나씩 열어 보거나 JSON을 손으로 모아야 한다.
2. **실패한 항목을 한꺼번에 다시 할 수 없다.** 200대 물결에서 12대가 실패하면 12번 `retry`를 불러야 한다.

**공개 백업 API — 없다.** 안쪽 부품은 있다:
- `Hypervisor::fleece_begin/fleece_end`(계획 68): 실행 중인 VM의 모든 디스크를 한 시점으로 얼려 유닉스 소켓 NBD로 읽기 전용 내보내기, 부모 dirty bitmap이 있으면 "부모 → 지금" 바뀐 곳을 `qemu:dirty-bitmap:` 문맥으로 함께 내보냄, 성공이면 부모 비트맵을 지우고 새 비트맵만 남김.
- `orbivisor_store::nbd::NbdClient`: `read`·`extents`(block status)·`write`·`write_zeroes`·`flush`.
- 꺼진 VM은 `Storage::volume_source` + `nbd_source`(qemu-nbd 읽기 전용), 쓰기는 `nbd_target`(qemu-nbd 쓰기).
- Task 줄(`tasks.rs` `queue`): 같은 대상(VM)의 Task는 한 노드에서 차례로 돈다 — 안쪽 백업·스냅샷·마이그레이션과 겹치지 않는다.

그러나 바깥 백업 소프트웨어(Veeam·Commvault·Bacula 같은 것)가 쓸 **문서화된 안정 REST 계약**이 없다. 안쪽 백업(`POST /vms/{key}/backups`)은 우리 저장소·풀에만 쓴다.

## 2. 범위

| 포함 | 제외(§9) |
|---|---|
| `GET /vmware-migrations/{key}/report`(JSON·CSV) + CLI `vmware migration report` + 웹 "보고서 내려받기" | 보고서 PDF, 예약 메일 |
| `POST /vmware-migrations/{key}/actions/retry-failed` + CLI `vmware migration retry-failed` | 자동 다시 하기 정책 |
| 백업 세션(읽기): 스냅샷(fleecing) 시점의 전체·증분(바뀐 블록) 읽기, 체크포인트, 리스(유휴 만료)·연장, 바뀐 구역·할당 구역 질의, HTTP Range 읽기 | 바깥에 TCP NBD 열기(§8) |
| 복원 세션(쓰기): 볼륨에 HTTP `PUT`(Content-Range)·0 쓰기·flush | 실행 중 VM 디스크에 쓰기 |
| 예제 클라이언트 `scripts/backup-api-client.py`(표준 라이브러리만), 안내서 `docs/guide/backup-api.md` | 언어별 SDK |

## 3. 이전 보고서와 실패 한꺼번에 다시

### 3.1 `GET /vmware-migrations/{key}/report?format=json|csv`

권한: 이전 읽기와 같다(루트 `system.read` — 경로표 `/vmware-migrations/{key}`와 같은 줄). 계획 하나의 항목(`VmwareVm`, `spec.migration` = 계획)을 모아 셈한다. 서버가 같은 셈을 하므로 웹·CLI·스크립트가 같은 숫자를 본다.

```json
{
  "migration": "wave-3", "mode": "warm", "phase": "running", "generated_at": 1797400000,
  "summary": { "vms": 42, "by_state": { "done": 30, "failed": 2, "syncing": 10 },
               "copied_bytes": 812345678901, "capacity_bytes": 990000000000,
               "downtime_s": { "count": 30, "avg": 74, "max": 252 } },
  "vms": [ { "name": "web01", "source": "DC1/vm/web01", "state": "done", "rounds": 5,
             "capacity_bytes": 42949672960, "copied_bytes": 43980465111, "last_delta_bytes": 52428800,
             "started_at": 1797300000, "downtime_s": 61, "target_vm": "web01", "warnings": 0, "error": null } ]
}
```

- `copied_bytes`는 디스크마다의 `VmwareSyncDisk.copied_bytes`(지금 회차에서 복사한 바이트 — 회차 체크포인트) 합, `last_delta_bytes`는 마지막 델타의 합이다. 둘 다 있는 칸을 더할 뿐 새로 세지 않는다(보고서 칸 설명에 그대로 적는다).
- `downtime_s`의 평균·최대는 그 값이 있는 항목만(`done`·`finalized`).
- CSV: 머리줄 `name,source,state,rounds,capacity_bytes,copied_bytes,last_delta_bytes,started_at,downtime_s,target_vm,warnings,error` + 항목마다 한 줄(RFC 4180 — 쉼표·따옴표·줄바꿈이 든 칸은 따옴표로 감싸고 따옴표는 두 번). `Content-Disposition: attachment; filename="<계획 이름>-report.csv"`. 스프레드시트 수식 주입을 막으려고 `= + - @`로 시작하는 글 칸 앞에 `'`를 붙인다.
- 줄 차례는 대상 이름순(같으면 id).

### 3.2 `POST /vmware-migrations/{key}/actions/retry-failed`

계획의 `failed` 항목마다 지금의 항목 다시 하기(`retry_item`과 같은 검사·같은 감사)를 부른다. 답: `{ "retried": [이름…], "skipped": [{ "name", "code", "message" }] }`. 하나가 409여도 나머지를 계속한다(물결은 부분 성공이 정상). 계획이 `cancelled`면 409 `migration_cancelled`. 권한은 항목 다시 하기와 같다(`vm.create`).

## 4. 공개 백업 API — 개념

VMware VADP의 꼴을 따른다: **스냅샷을 잡고(세션), 바뀐 블록을 묻고(QueryChangedDiskAreas ↔ 바뀐 구역), 데이터를 읽고(NBD/HTTP), 끝내며 다음 시작점(changeId ↔ 체크포인트)을 받는다.**

- **세션(session)**: VM 하나의 모든 디스크를 한 시점으로 얼린 읽기. Task `backup-api-session`(대상 = VM, VM이 도는 노드)이 열고 닫는다. 세션 id = Task id.
- **체크포인트(checkpoint)**: 세션이 **성공으로 끝나면**(commit) 그 시점부터 바뀐 곳을 따라가는 dirty bitmap `opl-ext-<세션 id simple>`이 VM 디스크에 남는다. 다음 세션에 `since: <그 세션 id>`를 주면 증분이다. 체크포인트는 **VM마다 마지막 하나만** 유효하다(commit이 부모 비트맵을 지운다 — VADP의 changeId 사슬과 달리 옛 것에서 다시 묻지 못한다).
- **체크포인트가 사라지는 때**(다음 세션은 전체가 되고 `full_reason`이 까닭을 말한다): 스냅샷으로 되돌리기(모든 `opl-` 비트맵을 지움), 로컬 디스크를 미러로 옮긴 라이브 마이그레이션, 비정상 종료로 inconsistent가 된 비트맵, 디스크 바꾸기·늘리기, 다른 바깥 세션이 그 뒤 commit함. 안쪽 백업(우리 저장소·풀)은 바깥 체크포인트를 지우지 않는다(`is_backup_bitmap`이 `opl-ext-`를 고르지 않는다) — 두 사슬이 함께 산다.
- **꺼진 VM**: qemu-nbd로 디스크를 읽기 전용으로 연다. 바뀐 구역은 없고(`incremental: false`, `full_reason: "VM is stopped"`), commit해도 체크포인트는 생기지 않는다(`checkpoint: null`). 안쪽 백업의 꺼진 VM 비트맵 길(`set_backup_bitmap`)은 안쪽 비트맵을 지우므로 쓰지 않는다.
- **리스**: 세션은 마지막 데이터 요청(또는 `keepalive`) 뒤 `lease_s`(기본 600, 60~3600) 동안 요청이 없으면 만료되어 abort된다. 최대 길이 24시간(`[backup] api_session_max_h`가 아니라 상수 — 설정 칸을 늘리지 않는다).
- **줄**: 대상이 VM이므로 그 VM의 다른 Task(켜기·끄기·백업·마이그레이션)는 세션이 끝날 때까지 기다린다. 클라이언트는 다 읽으면 곧바로 끝내야 한다(안내서가 강조).

## 5. 공개 백업 API — 계약

API 버전은 경로 접두사 `/api/v1`(다른 API와 같음). 두 평면:

**제어 평면**(어느 노드든, 평소 인증 — 세션 쿠키나 API 토큰):

| 요청 | 뜻 |
|---|---|
| `POST /vms/{key}/backup-sessions` `{ since?: uuid, quiesce?: bool = true, lease_s?: u32 = 600 }` | 세션을 연다. 202 `{ id, vm, node, data_url, ticket, lease_s }`. 권한 = 그 VM의 `backup.create`(안쪽 백업 만들기와 같은 줄). `ticket`은 이 답에서 한 번만 보인다. |
| `GET /backup-sessions?vm=` | 열린·끝난 세션(Task에서 — 자기 것, 루트 `cluster.admin`은 모두) |
| `GET /backup-sessions/{id}` | `{ id, vm, node, data_url, state: starting\|ready\|committed\|aborted\|failed, checkpoint?, error? }` |
| `DELETE /backup-sessions/{id}` | abort(체크포인트 없이 닫음). 끝난 세션도 204. |
| `POST /volumes/{key}/restore-sessions` `{ lease_s? }` | 복원(쓰기) 세션. 볼륨을 쓰는 VM이 모두 꺼져 있어야 한다(409 `volume_in_use`). 권한 = 그 볼륨의 `storage.allocate`(볼륨 늘리기·지우기와 같은 줄). |

**데이터 평면**(세션 노드만, `data_url` = `https://<세션 노드 주소>/api/v1/backup-data/{id}`, 헤더 `X-Backup-Ticket: <ticket>`):

| 요청 | 뜻 |
|---|---|
| `GET …/backup-data/{id}` | 세션 정보: `{ state, mode: read\|write, incremental, full_reason?, since?, disks: [{ index, volume, size }] , expires_in_s }` |
| `POST …/backup-data/{id}/keepalive` | 리스 연장(204) |
| `GET …/backup-data/{id}/disks/{i}/extents?kind=changed\|allocated&offset=&length=` | 구역 목록 `{ extents: [{ offset, length, zero? }] , next? }`. `changed`는 증분 세션만(아니면 409 `not_incremental`). `allocated`는 0이 아닌(데이터 있는) 구역 — 전체 백업이 빈 곳을 건너뛰게. 한 답에 디스크 1 GiB 단위까지, `next`가 이어 갈 오프셋. |
| `GET …/backup-data/{id}/disks/{i}` + `Range: bytes=a-b` | 바이트(206). 한 요청 최대 64 MiB. Range 없으면 416. |
| `PUT …/backup-data/{id}/disks/{i}` + `Content-Range: bytes a-b/*` | 쓰기(복원 세션만, 최대 64 MiB) |
| `POST …/backup-data/{id}/disks/{i}/zero` `{ offset, length }` | 0 쓰기(복원 세션만) |
| `POST …/backup-data/{id}/finish` `{ commit: bool }` | 끝냄. 읽기: commit이면 체크포인트를 남긴다. 쓰기: flush 뒤 닫는다(commit false면 flush 없이). 202 — 세션 Task가 닫고, 제어 평면 `GET`이 `committed`가 되면 끝. |

- **티켓**: 32바이트 무작위(base64url). Raft에는 SHA-256만 Task op에 넣는다(`ticket_sha256`). 데이터 평면 경로는 미들웨어 인증을 하지 않고(`Public`) 핸들러가 티켓을 일정 시간 비교로 본다. 티켓이 틀리면 404(세션이 있는지 알리지 않음).
- **잘못된 노드**: 데이터 평면 요청이 세션 노드가 아닌 곳에 오면 421 `wrong_node` + `data_url`. (앞단 VIP는 아무 노드로나 보내므로 클라이언트는 `data_url`로 바로 간다 — VADP가 ESXi 호스트에 NBD로 붙는 것과 같다.)
- **오류 코드**: 409 `session_not_ready`(아직 `starting`), 409 `session_closed`, 409 `not_incremental`, 400 `range_too_large`, 416 `range_not_satisfiable`, 409 `read_only_session`/`write_only_session`, 503 `fleece_lost`(fleecing 지킴이가 공간 부족으로 뗌 — 세션은 실패로 닫힌다).
- 제어 평면의 상태는 Raft(Task)에서 읽는다: `starting`(Task pending·running인데 진행 단계가 `ready`가 아님), `ready`(진행 단계 `ready`), 끝나면 Task의 레이블 `backup-api.result`(`committed`·`aborted`)와 `backup-api.checkpoint`(있으면 uuid)를 세션 Task가 끝내기 직전에 적는다. 실패한 Task는 `failed` + 오류.
- abort 신호: 제어 평면 `DELETE`는 Task 레이블 `backup-api.close=abort`를 적는다. 세션 Task는 1초마다 자기 Task 레코드(로컬 Raft 읽기)를 보고 닫는다. 노드 사이 RPC를 늘리지 않는다.

## 6. 세션 Task(`backup-api-session`)

`TaskOp::BackupApiSession { mode: read|write, since: Option<Uuid>, quiesce: bool, lease_s: u32, ticket_sha256: String }`, 대상 = VM(읽기) 또는 볼륨(쓰기), 노드 = 읽기는 `backups::backup_node`와 같은 규칙(실행 중이면 그 노드, 꺼졌으면 `spec.node`, 없으면 디스크를 모두 읽을 수 있는 첫 온라인 노드), 쓰기는 볼륨을 쓸 수 있는 노드(로컬 풀은 볼륨 노드, 공유는 첫 온라인 노드). 기능 표시 `backup-api`(옛 노드가 풀지 못하는 Task — `require_feature`).

읽기 걸음:
1. 등록부(`AppState.backup_api`, 노드 메모리)에 세션을 `starting`으로 넣는다(드롭되면 뺀다).
2. VM이 실행 중이면: `since`가 있으면 `hv.backup_bitmaps(vm)`으로 모든 디스크에 `opl-ext-<since>`가 있는지 본다 — 없으면 `full_reason = "checkpoint … is gone"`. `fleece_begin(FleeceRequest { run: 세션 id, parent, bitmap: opl-ext-<세션 id>, quiesce, reserve_min, min_free })`. 꺼졌으면 디스크마다 `volume_source` + `nbd_source`.
3. 등록부에 디스크(소켓·내보내기 이름·크기·dirty 문맥)를 넣고 `ready`, Task 진행 단계 `ready`.
4. 기다림: 데이터 평면 `finish`, 제어 평면 abort 레이블, 리스 만료, 최대 24시간, fleecing 지킴이 실패(읽기 오류로 드러남 — 다음 읽기가 503).
5. 닫기: 도는 데이터 요청이 끝나기를 30초까지 기다린 뒤 실행 중 VM이면 `fleece_end(success = commit)`, 꺼진 VM이면 qemu-nbd를 닫고 `release_source`. 레이블을 적고 끝. commit은 성공, abort는 성공 + 경고("aborted — no checkpoint"), 리스 만료는 실패.

쓰기 걸음: 볼륨을 쓰는 VM이 모두 꺼져 있고 settled인지 Task 안에서 다시 본다 → `volume_source` + `nbd_target` → `ready` → 기다림 → finish(commit이면 `flush`) → 닫기·`release_source`.

opld가 다시 뜨면 세션은 이어 가지 않는다(실패로 남음). 남은 fleecing은 다음 `fleece_begin`이나 VM의 다른 백업이 먼저 치운다(`fleece_begin`이 앞선 읽기의 남은 것을 치운다). 세션 노드가 죽으면 클라이언트는 실패를 보고 다시 연다(체크포인트는 commit 전이라 그대로).

## 7. 시험

- 형식 단위: 보고서 셈(상태별 수·downtime 평균·최대)과 CSV 따옴표·수식 막기, 티켓 해시·비교, Range·Content-Range 읽기, 구역 나누기(1 GiB 쪽).
- API 시험(`tests/backup_api.rs`, 가짜 하이퍼바이저 — `MockHypervisor`의 fleece 디스크 이미지·바뀐 범위가 있다): 세션 열기 → `ready` → 정보 → 구역(allocated·changed) → Range 읽기 내용이 이미지와 같음 → commit → 상태 `committed`, 체크포인트 = 세션 id → 두 번째 세션 `since` = 그것 → `incremental: true`·changed 구역이 가짜의 바뀐 범위와 같음; 틀린 티켓 404, 다른 노드 421, 리스 만료 → `failed`, `DELETE` → `aborted`; 없는 체크포인트 → 전체 + `full_reason`; 꺼진 VM은 FakeStorage로 읽기 전용; 복원 세션 PUT·zero·finish 뒤 볼륨 내용; VM이 켜진 볼륨에 복원 세션 409.
- 이전 보고서·retry-failed: `tests/vmware_api.rs` 모양으로 항목 상태를 꾸며 셈과 CSV, 실패만 다시.
- 예제 클라이언트: 위 API 시험 서버에 대고 돌리는 Python 시험은 두지 않는다(CI에 Python 서버 띄우기 부담) — 대신 `scripts/backup-api-client.py --self-test`가 Range·구역 합치기 순수 함수를 시험하고, 안내서에 손 확인 절차를 적는다. 실험실에서 실행 중 VM 하나로 전체 → 쓰기 → 증분 → 복원 왕복을 한 번 확인한다(배포는 부모와 맞춘 뒤).

## 8. 견준 길

- **TCP NBD를 바깥에 열기**(VADP의 NBD/NBDSSL 꼴): 바깥 도구가 libnbd·qemu-img로 바로 읽을 수 있어 빠르지만, 포트·방화벽·TLS 인증서·인증을 새로 열어야 한다. 1차는 HTTP Range로 하고, NBD over TLS(PSK = 티켓)는 나중 할 일.
- **세션 상태를 새 Raft 리소스로**: 목록·감사가 깔끔하지만 리소스 종류를 늘리면 store·declarative·web 모두 손대야 한다. Task + 레이블로 충분하다(파일 복원 세션과 같은 꼴).
- **노드 사이 RPC로 abort·정보 전달**: proto를 늘려야 한다. 레이블 + 1초 읽기로 충분하다.

## 9. 나중 할 일

- 체크포인트 여러 개 유지(옛 changeId에서 묻기), 꺼진 VM 체크포인트(안쪽 비트맵과 함께 사는 qcow2 비트맵 길).
- TLS NBD 데이터 평면, 세션 하나에 여러 VM(일관성 그룹), 복원 세션의 "새 VM 만들기"(지금은 볼륨 만들기 → 복원 세션 → VM 만들기 세 걸음).
- 이전 보고서 PDF·메일, 실제 vCenter 손 확인 결과 반영(계획 72 §14 그대로 남음).

## 10. 스테이지

- 113-1 이전 보고서 + retry-failed(API·CLI·웹 단추·안내서 vmware 절)
- 113-2 백업 세션 읽기(타입·Task·등록부·제어/데이터 평면·OpenAPI·시험)
- 113-3 복원 세션 쓰기
- 113-4 예제 클라이언트·안내서 `backup-api.md`·`docs/index.md`
- 113-5 실험실 확인(부모와 배포 맞춘 뒤)

## 11. 스테이지 보고

- **113-1**: 설계 그대로. 보고서의 CSV 칸 규칙은 사용량 내보내기의 것(`usage::export::csv_text`)을 함께 쓴다. retry-failed는 항목마다 `retry_item`을 그대로 부르고 감사는 요청 하나에 남긴다(`AuditNote::none`). 웹 이전 화면 머리에 "보고서 (CSV)"(읽기 권한만 있어도)와 실패가 있을 때 "실패 N대 다시".
- **113-2·113-3**: 설계 그대로이되 다음을 정했다.
  - 세션 Task 결과: commit = 성공(레이블 `backup-api.result=committed`, 읽기면 `backup-api.checkpoint`), abort = 성공 + 경고("… no checkpoint was kept", 레이블 `aborted`), 리스 만료 = 실패. 제어 평면 상태는 Task 상태 + 레이블 + 진행 단계(`ready`·`closing`)로 셈한다.
  - 줄: 읽기 세션 = VM 줄, 쓰기 세션 = 볼륨 줄(쓰는 VM이 있으면 그 VM). 시간 제한 없음(스스로 리스·24시간으로 끝남).
  - 실행 중 VM의 얼리기는 안쪽 저장소 백업과 같이 VM의 게스트 에이전트 `freeze_fs`가 켜져 있을 때만(요청 `quiesce: false`면 끔).
  - 꺼진 VM·쓰기 세션의 암호화 볼륨은 이 노드의 KEK로 푼 LUKS 문구를 qemu-nbd에 넘긴다(`volume_secret`).
  - `kind=allocated`는 NBD `base:allocation`의 0 표시가 아닌 곳이다. 내보내기가 할당 문맥을 모르면 묻는 범위 전체를 데이터로 돌려준다.
  - 0 쓰기는 NBD `WRITE_ZEROES`(서버가 모르면 클라이언트가 0 바이트를 써 보냄).
  - 핸들러 이름은 파일 복원과 operationId가 겹치지 않게 `list_backup_sessions`·`get_backup_session`·`abort_backup_session`.
  - 기능 `backup-api`는 `FEATURES` 끝(계획 108 시험의 "끝" 단언을 "들어 있음"으로 바꿈, 107 시험의 끝에서 셋째 자리 단언을 한 칸 옮김).
- **시험**: `tests/backup_api.rs` 5개(전체 → commit → 증분 바뀐 구역 → 옛 체크포인트 전체·abort·목록, 리스 만료·남의 세션 404, 다른 노드 421, 복원 쓰기·0 쓰기 내용·켜진 VM 볼륨 409, 기능 없는 노드 409), `tests/vmware_report.rs` 3개, 타입 단위 시험 7개, 보고서 단위 시험 3개, 웹 `MigrationPage.test.tsx` 2개. 꺼진 VM 읽기(진짜 qemu-nbd)는 자동 시험이 없다 — 실험실에서 봤다(아래).
- **113-5 실험실(12-17, main ff2ce8d1을 svc01·svc02에 배포)**: 두 노드 모두 `backup-api` 기능을 알림. 64 MiB qcow2 볼륨 하나로 `scripts/backup-api-client.py`를 svc01에서 돌림.
  - 복원 세션으로 원본 raw(데이터 3 MiB + 5 MiB + 64 KiB, 나머지 0)를 볼륨에 씀 → VM을 꺼진 채 만들어 백업(qemu-nbd 읽기): 할당 8,454,144바이트만 받고 sha256이 원본과 같음.
  - VM을 켜고(UEFI, TCG) 백업(fleecing): 전체 8,454,144바이트, sha256 같음, 체크포인트 남음 → 곧바로 증분: 바뀐 0바이트.
  - VM을 끄고 복원 세션으로 40 MiB 자리에 1 MiB만 씀 → 다시 켜고 증분: 바뀐 1,048,576바이트(qemu-nbd 쓰기도 영구 비트맵에 잡힘), 결과 sha256이 바뀐 원본과 같음.
  - 다른 노드(svc02)로 데이터 요청 → 421 `wrong_node`와 `details.data_url`, 틀린 티켓 → 404, `DELETE /backup-sessions/{id}` → aborted, `lease_s: 60`에 요청 없음 → 59초 뒤 failed("the lease expired"), 그 뒤 증분은 앞 체크포인트에서 바뀐 0바이트(실패한 세션이 체크포인트를 지우지 않음).
  - VMware 이전 보고서·실패 한꺼번에 다시는 실험실에 vCenter가 없어 자동 시험(fake-vsphere, svc01 `vmware` 단계 통과)으로만 봄.
  - 시험 VM·볼륨·토큰·파일은 지움.
