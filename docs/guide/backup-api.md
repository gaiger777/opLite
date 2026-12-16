# 공개 백업 API (계획 113)

바깥 백업 소프트웨어(Veeam·Commvault·Bacula 같은 것, 또는 직접 짠 스크립트)가 Orbivisor VM 디스크를 **스냅샷 시점으로 전체·증분 읽고**, 볼륨에 **되돌려 쓰는** REST 계약이다. VMware VADP의 꼴(스냅샷 → 바뀐 블록 묻기 → 읽기 → changeId)을 따른다.

| VADP | Orbivisor |
|---|---|
| VM 스냅샷 만들기 | 읽기 세션 열기 `POST /vms/{vm}/backup-sessions` |
| `QueryChangedDiskAreas(changeId)` | `GET …/disks/{i}/extents?kind=changed` (세션을 `since`로 열었을 때) |
| NBD/HotAdd 읽기 | `GET …/disks/{i}` + `Range` |
| 새 `changeId` | 세션을 commit하면 남는 체크포인트(= 세션 id) |
| 스냅샷 지우기 | `POST …/finish` |
| 복원(NBD 쓰기) | 복원 세션 `POST /volumes/{vol}/restore-sessions` + `PUT` |

예제 클라이언트: [`scripts/backup-api-client.py`](../../scripts/backup-api-client.py)(표준 라이브러리만). 설계: [계획 113 설계](../superpowers/specs/2026-12-16-plan113-migrate-backup-api-design.md).

## 두 평면

- **제어 평면**: 클러스터 어느 노드든(VIP), 평소 인증(API 토큰 `Authorization: Bearer …` 또는 세션 쿠키). 세션을 열고, 보고, abort한다.
- **데이터 평면**: 세션 노드 하나, 헤더 `X-Backup-Ticket: <ticket>`. 세션을 열 때 받은 `data_url`(`https://<세션 노드 주소>/api/v1/backup-data/<id>`)로 바로 간다. 다른 노드로 보내면 421 `wrong_node`와 `details.data_url`이 온다. 티켓은 연 답에서 **한 번만** 보이고 Raft에는 해시만 남는다.

권한: 읽기 세션은 그 VM의 `backup.create`, 복원 세션은 그 볼륨의 `storage.allocate`. 세션 보기·abort는 연 사용자(남의 것은 루트 `cluster.admin`). 모든 노드가 기능 `backup-api`를 알아야 연다(아니면 409 `cluster_upgrading`).

## 백업 한 번 (전체 → 증분)

```sh
# 1. 연다 (since가 없으면 전체)
curl -sX POST $URL/api/v1/vms/web01/backup-sessions -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{}'
# → 202 {"id":"019…","mode":"read","target":"…","node":"…","data_url":"https://10.0.0.2:8006/api/v1/backup-data/019…",
#        "ticket":"5f0c…","lease_s":600}

# 2. 준비를 기다린다 (state: starting → ready)
curl -s $URL/api/v1/backup-sessions/$ID -H "authorization: Bearer $TOKEN"

# 3. 세션 정보 (데이터 평면)
curl -s $DATA -H "x-backup-ticket: $TICKET"
# → {"incremental":false,"checkpoint":"019…","disks":[{"index":0,"volume":"web01-root","size":21474836480},…],
#    "expires_in_s":600, …}

# 4. 읽을 구역 — 전체 백업은 allocated(0이 아닌 곳), 증분은 changed
curl -s "$DATA/disks/0/extents?kind=allocated&offset=0" -H "x-backup-ticket: $TICKET"
# → {"extents":[{"offset":0,"length":1048576},…],"next":1073741824}   (한 쪽 = 1 GiB, next로 이어 묻기)

# 5. 바이트 (Range 필수, 한 번에 64 MiB까지 → 206)
curl -s "$DATA/disks/0" -H "x-backup-ticket: $TICKET" -H 'range: bytes=0-1048575' -o part

# 6. 끝낸다 — commit이면 체크포인트를 남긴다
curl -sX POST "$DATA/finish" -H "x-backup-ticket: $TICKET" -H 'content-type: application/json' -d '{"commit":true}'
# 제어 평면 state가 committed가 되면 끝, checkpoint = 다음 세션의 since
```

다음 백업은 `{"since":"<앞 checkpoint>"}`로 열고 `kind=changed` 구역만 읽어 앞 사본에 덮어쓴다. 세션 정보의 `incremental`이 `false`면 체크포인트가 없어진 것이니(`full_reason`이 까닭) 전체로 받는다.

## 체크포인트 규칙

- 실행 중인 VM의 읽기 세션을 **commit**하면 그 시점부터 바뀐 곳을 따라가는 dirty bitmap(`opl-ext-<세션 id>`)이 디스크에 남는다. 앞 체크포인트는 지운다 — **VM마다 마지막 하나만** 유효하다.
- 체크포인트가 없어지는 때: 스냅샷으로 되돌리기, 로컬 디스크를 옮긴 라이브 마이그레이션, QEMU 비정상 종료(inconsistent 비트맵), 디스크 바꾸기·늘리기, 다른 바깥 세션의 commit. 그다음 세션은 전체가 되고 `full_reason`이 알린다.
- Orbivisor 안쪽 백업(`POST /vms/{vm}/backups`, 백업 작업)은 바깥 체크포인트를 지우지 않는다. 두 사슬이 함께 산다.
- **꺼진 VM**: 디스크를 읽기 전용으로 연다. 바뀐 구역도 체크포인트도 없다(commit해도 `checkpoint` 없음 — 다음은 전체).
- abort·리스 만료·실패면 체크포인트는 남지 않고 앞 체크포인트가 그대로 유효하다.

## 리스와 줄

- 데이터 요청(또는 `POST …/keepalive`)이 `lease_s`(기본 600초, 60~3600) 동안 없으면 세션이 만료되어 실패로 닫힌다. 세션은 최대 24시간.
- 세션은 그 VM의 Task 줄에 선다: 세션이 열려 있는 동안 그 VM의 다른 백업·스냅샷·마이그레이션은 기다린다. **다 읽으면 곧바로 finish**한다.
- VM 전원 끄기는 줄을 서지 않는다 — 읽는 중에 VM을 끄면 읽기가 실패(503 `disk_unavailable`)하고 세션을 abort해야 한다.
- 실행 중인 VM의 시점은 fleecing으로 잡는다: 읽는 동안 게스트가 쓴 블록의 옛 내용을 VM 상태 디렉터리에 둔다(공간이 모자라면 읽기가 실패 — 안쪽 저장소 백업과 같은 `[backup] fleece_*` 설정).
- 게스트 에이전트가 있고 `freeze_fs`가 켜져 있으면 시점을 잡을 때 파일 시스템을 얼린다(`quiesce: false`로 끔). 얼리지 못하면 세션 정보 `warning`.

## 복원

```sh
curl -sX POST $URL/api/v1/volumes/web01-root-restored/restore-sessions -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{}'
# ready가 되면
curl -sX PUT "$DATA/disks/0" -H "x-backup-ticket: $TICKET" -H 'content-range: bytes 0-1048575/*' \
  -H 'content-type: application/octet-stream' --data-binary @part
curl -sX POST "$DATA/disks/0/zero" -H "x-backup-ticket: $TICKET" -H 'content-type: application/json' \
  -d '{"offset":1048576,"length":1073741824}'
curl -sX POST "$DATA/finish" -H "x-backup-ticket: $TICKET" -H 'content-type: application/json' -d '{"commit":true}'
```

- 볼륨을 쓰는 VM이 모두 꺼져 있어야 한다(409 `volume_in_use`). 새 VM으로 되살리려면 볼륨 만들기 → 복원 세션 → 그 볼륨으로 VM 만들기.
- 쓰기는 연결 하나로 차례로 간다(한 세션 안에서 병렬로 보내도 차례로 처리). commit이면 flush한 뒤 닫는다.

## 오류 코드

| 코드 | 뜻 |
|---|---|
| 409 `session_not_ready` | 아직 디스크를 여는 중 — 잠시 뒤 다시 |
| 409 `session_closed` | 닫히는 중이거나 닫힌 세션 |
| 409 `not_incremental` | 전체 세션에 `kind=changed`를 물음 |
| 409 `read_only_session` / `write_only_session` | 읽기 세션에 쓰기, 복원 세션에서 읽기 |
| 421 `wrong_node` | 데이터 평면 요청을 세션 노드가 아닌 곳에 보냄 — `details.data_url`로 |
| 404 `session_not_found` | 없는 세션이거나 티켓이 틀림(어느 쪽인지 알리지 않는다) |
| 416 `range_not_satisfiable` | `Range`가 없거나 디스크 밖 |
| 400 `range_too_large` | 한 요청이 64 MiB를 넘음 |
| 503 `disk_unavailable` | NBD 읽기·쓰기 실패(VM이 꺼짐, fleecing 공간 부족) |

## 예제 클라이언트

```sh
export ORBIVISOR_URL=https://vip:8006 ORBIVISOR_TOKEN=… ORBIVISOR_CA=/etc/orbivisor/ca.pem
scripts/backup-api-client.py backup web01 ./bk/web01      # 처음은 전체, 다음부터 증분
scripts/backup-api-client.py restore ./bk/web01/disk0.raw web01-root-restored
scripts/backup-api-client.py --self-test
```

`./bk/web01`에는 `disk<i>.raw`(희소 파일)와 `state.json`(마지막 체크포인트)이 남는다. 실제 백업 제품은 받은 구역을 자기 저장소 형식에 담는다 — 이 스크립트는 계약을 보이려는 예다.

## 확인한 것과 아직인 것

- 자동 시험(`crates/orbivisor-api/tests/backup_api.rs`, 가짜 하이퍼바이저의 fleecing NBD와 가짜 저장 장치): 전체 → commit → 증분(바뀐 구역이 가짜가 알린 것과 같음) → 옛 체크포인트는 전체, Range 읽기 내용, abort, 리스 만료, 남의 세션 404, 다른 노드 421, 복원 세션 쓰기·0 쓰기 내용, 기능 없는 노드 409.
- 실제 QEMU fleecing·qemu-nbd로의 왕복(복원 → 꺼진 VM 전체 → 실행 중 전체 → 1 MiB 쓰기 → 증분, 내용 sha256 비교)은 실험실 2노드에서 확인했다([설계 §11](../superpowers/specs/2026-12-16-plan113-migrate-backup-api-design.md#11-스테이지-보고)에 결과).
- 상용 백업 제품과의 연동은 확인하지 않았다(그 제품들이 이 API용 플러그인을 만들어야 한다).
- 나중 할 일: 체크포인트 여러 개, 꺼진 VM 체크포인트, TLS NBD 데이터 평면, 여러 VM 일관성 그룹.
