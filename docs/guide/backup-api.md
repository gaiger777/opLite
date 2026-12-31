# 공개 백업 API (계획 113·196)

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

읽기 세션을 **commit**하면 그 시점이 체크포인트로 남고, 다음 세션이 거기서부터 바뀐 구역을 알려 준다. 체크포인트를 두는 방식은 VM의 디스크에 따라 정해진다. 부르는 방법은 같다.

| | dirty bitmap | RBD 스냅샷 |
|---|---|---|
| 쓰는 VM | 아래에 들지 않는 VM | 디스크가 모두 암호화하지 않은 Ceph RBD인 VM |
| 꺼진 VM | 전체만(체크포인트가 남지 않음) | 증분 |
| VM을 껐다 켠 뒤 | qcow2는 증분, raw 디스크는 전체 | 증분 |
| 라이브 마이그레이션 뒤 | 공유 풀이면 증분, 로컬 디스크를 옮겼으면 전체 | 증분 |
| QEMU 비정상 종료 뒤 | 전체 | 증분 |
| 스냅샷으로 되돌린 뒤 | 전체 | 증분(되돌리며 바뀐 구역도 들어 있음) |
| 디스크를 늘린 뒤 | 전체 | 증분(늘어난 곳은 쓴 만큼) |
| 디스크를 더한 뒤 | 전체 | 전체 |
| 세션이 열려 있는 동안 VM의 다른 작업 | 기다림 | 기다리지 않음 |

- 체크포인트가 없어졌으면 세션은 전체가 되고 `full_reason`이 까닭을 알린다. abort·리스 만료·실패면 체크포인트는 남지 않고 앞 체크포인트가 그대로 유효하다.
- Orbivisor 안쪽 백업(`POST /vms/{vm}/backups`, 백업 작업)과 바깥 체크포인트는 서로 지우지 않는다.
- **RBD 스냅샷은 풀의 공간을 쓴다**: 체크포인트 뒤에 바뀐 블록의 옛 내용을 붙잡는다. 7일 동안 쓰지 않은 체크포인트는 지운다(다음 세션은 전체). 백업 간격이 7일보다 길면 [해시](#체크포인트를-잃었을-때-다른-조각만-받기)로 다른 조각만 받을 수 있다.
- RBD 스냅샷 방식은 모든 노드가 기능 `dr-replication`을 알 때 쓴다. 업그레이드하는 동안에는 dirty bitmap을 쓴다.

### 백업 제품을 둘 이상 쓸 때 (사슬)

체크포인트는 **사슬마다 하나**다. commit하면 같은 사슬의 앞 체크포인트를 지운다. 백업 제품마다 다른 사슬 이름을 주면 서로의 체크포인트를 지우지 않는다.

```sh
curl -sX POST $URL/api/v1/vms/web01/backup-sessions -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"chain":"offsite","since":"019…"}'
```

이름은 `[a-z0-9-]` 1~32자, VM마다 4개까지다(넘으면 세션이 실패하며 쓰고 있는 이름을 알린다). 주지 않으면 기본 사슬이다.

한 사슬에는 세션을 하나만 연다. 백업 도구가 읽다가 죽으면 그 세션은 리스(기본 10분)가 끝날 때까지 열려 있다. 다시 시작한 도구는 `GET /backup-sessions?target=<VM id>&open=true`로 자기 사슬의 열린 세션을 찾아 `DELETE`로 닫고 새로 연다.

## 체크포인트를 잃었을 때 다른 조각만 받기

`GET …/disks/{i}/hashes?offset=&length=`는 디스크를 1 MiB씩 셈한 SHA-256을 준다. 앞 사본의 해시와 견주어 다른 조각만 받으면, 체크포인트가 없어도 네트워크로는 바뀐 만큼만 보낸다. 노드는 데이터가 있는 구역을 모두 읽는다.

```sh
curl -s "$DATA/disks/0/hashes?offset=0" -H "x-backup-ticket: $TICKET"
# → {"offset":0,"chunk":1048576,"sha256":["9f86…",…],"next":268435456}   (한 쪽 = 256 MiB, next로 이어 묻기)
```

`offset`은 1 MiB의 배수여야 한다. 디스크 끝의 조각은 남은 길이만 셈한다.

## 펌웨어 상태(UEFI 변수, TPM)와 VM 설정

디스크만으로는 부팅 항목·Secure Boot 키와 TPM에 봉인한 비밀(BitLocker·LUKS 키)이 빠진다. 세션을 `{"firmware":true}`로 열면 디스크와 같은 때의 상태를 함께 받는다.

```sh
curl -s "$DATA/firmware/uefi-vars" -H "x-backup-ticket: $TICKET" -o uefi-vars.fd
curl -s "$DATA/firmware/tpm" -H "x-backup-ticket: $TICKET" -o tpm2-00.permall
```

- `vm-spec`은 그 시점의 VM 설정(JSON)이다. `GET /vms`와 달리 cloud-init의 비밀번호 해시와 user-data를 `********`로 가리지 않는다: 가린 값으로 되살리면 게스트의 비밀번호가 그 글자로 바뀐다. 비밀로 다룬다.
- 세션 정보의 `firmware`가 받을 수 있는 것의 이름이다. VM에 없거나 `firmware` 없이 연 세션이면 404 `no_firmware`다.
- **TPM 상태는 비밀이다.** 이 파일과 디스크 사본을 함께 가진 사람은 게스트의 디스크 암호화를 풀 수 있다. 읽을 수 있는 사람만 보게 두고(0600), 디스크 사본과 다른 곳에 두거나 암호화한다. 노드는 달라고 한 세션에서만 읽어 메모리에 두고 세션이 끝나면 지운다. 읽을 때마다 감사 로그에 남는다.
- 암호화 VM(`spec.encryption`)의 TPM 상태는 이 클러스터의 키로 잠겨 있어 다른 곳에서 열 수 없으므로 주지 않는다(409 `tpm_encrypted`).
- 상태를 읽지 못하면(상태를 가진 노드가 꺼짐) 세션이 실패한다. 빠진 채로 성공하지 않는다.

## 리스와 줄

- 데이터 요청(또는 `POST …/keepalive`)이 `lease_s`(기본 600초, 60~3600) 동안 없으면 세션이 만료되어 실패로 닫힌다. 세션은 최대 24시간.
- dirty bitmap을 쓰는 세션은 그 VM의 Task 줄에 선다: 세션이 열려 있는 동안 그 VM의 다른 백업·스냅샷·마이그레이션은 기다린다. **다 읽으면 곧바로 finish**한다. VM 전원 끄기는 줄을 서지 않는다 — 읽는 중에 VM을 끄면 읽기가 실패(503 `disk_unavailable`)하고 세션을 abort해야 한다.
- 그런 VM의 시점은 fleecing으로 잡는다: 읽는 동안 게스트가 쓴 블록의 옛 내용을 VM 상태 디렉터리에 둔다(공간이 모자라면 읽기가 실패 — 안쪽 저장소 백업과 같은 `[backup] fleece_*` 설정).
- RBD 스냅샷을 쓰는 세션은 스냅샷을 찍는 동안만 줄에 선다. 읽는 동안 VM을 끄거나 옮겨도 된다. 디스크를 지우거나 옮기는 작업은 세션을 닫고 이어 간다.
- 게스트 에이전트가 있고 `freeze_fs`가 켜져 있으면 시점을 잡을 때 파일 시스템을 얼린다(`quiesce: false`로 끔). 얼리지 못하면 세션 정보 `warning`. 시점의 일관성은 세션 정보의 `consistency`(`crash`·`file-system`·`app`)이고, 꺼진 VM이면 없다. 디스크 정보의 `encrypted: true`는 원본 볼륨이 암호화되어 있다는 뜻이다. 데이터는 평문으로 나가므로 받는 쪽도 암호화해 둔다.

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
| 400 `unaligned` | 해시의 `offset`이 1 MiB의 배수가 아님 |
| 404 `no_firmware` | VM에 없거나 `firmware` 없이 연 세션 |
| 409 `tpm_encrypted` | 암호화 VM의 TPM 상태는 주지 않음 |
| 503 `disk_unavailable` | NBD 읽기·쓰기 실패(VM이 꺼짐, fleecing 공간 부족) |

## 예제 클라이언트

```sh
export ORBIVISOR_URL=https://vip:8006 ORBIVISOR_TOKEN=… ORBIVISOR_CA=/etc/orbivisor/ca.pem
scripts/backup-api-client.py backup web01 ./bk/web01      # 처음은 전체, 다음부터 증분
scripts/backup-api-client.py backup web01 ./bk/web01 --chain offsite --resync --firmware
scripts/backup-api-client.py restore ./bk/web01/disk0.raw web01-root-restored
scripts/backup-api-client.py --self-test
```

`./bk/web01`에는 `disk<i>.raw`(희소 파일)와 `state.json`(마지막 체크포인트)이 남는다. `--chain`은 사슬 이름, `--resync`는 증분이 되지 않을 때 앞 사본과 해시를 견주어 다른 조각만 받기, `--firmware`는 UEFI 변수와 TPM 상태도 받기(0600)다. 실제 백업 제품은 받은 구역을 자기 저장소 형식에 담는다 — 이 스크립트는 계약을 보이려는 예다.

## 확인한 것과 아직인 것

- 자동 시험(`crates/orbivisor-api/tests/backup_api.rs`, 가짜 하이퍼바이저의 fleecing NBD와 가짜 저장 장치): 전체 → commit → 증분(바뀐 구역이 가짜가 알린 것과 같음) → 옛 체크포인트는 전체, Range 읽기 내용, abort, 리스 만료, 남의 세션 404, 다른 노드 421, 복원 세션 쓰기·0 쓰기 내용, 기능 없는 노드 409.
- 실제 QEMU fleecing·qemu-nbd로의 왕복(복원 → 꺼진 VM 전체 → 실행 중 전체 → 1 MiB 쓰기 → 증분, 내용 sha256 비교)은 실험실 2노드에서 확인했다([설계 §11](../superpowers/specs/2026-12-16-plan113-migrate-backup-api-design.md#11-스테이지-보고)에 결과).
- 진짜 Ceph 19.2(컨테이너 노드 셋, 2026-12-31): 두 디스크에 계속 쓰는 VM을 세션 20번으로 받아(19번 증분, 회차마다 122~164 MB, 7~11초) 매번 사본과
  체크포인트 스냅샷의 SHA-256이 같고 두 디스크가 한 시점이었다. 템플릿에서 만든 VM을 되돌리기를 되풀이하며, 껐다 켠 뒤, 라이브 마이그레이션한 뒤에도
  같았다. 세션 중에 `orbivisord`를 강제로 끝내면 끝맺지 못한 스냅샷이 남지만 증분은 그 앞 체크포인트에서 이어졌고, 남은 것은 그 사슬의
  다음 세션이 끝날 때 지워졌다(세션이 더 없으면 30분이 지난 것을 정리가 지운다). 8 GiB 디스크에서 바뀐 64 MiB는 3.5초였다.
- 상용 백업 제품과의 연동은 확인하지 않았다(그 제품들이 이 API용 플러그인을 만들어야 한다).
- 나중 할 일: 꺼진 VM의 체크포인트(RBD가 아닌 디스크), TLS NBD 데이터 평면, 여러 VM 일관성 그룹.
