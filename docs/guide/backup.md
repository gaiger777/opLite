# 백업·복제·가져오기

백업과 복원, 백업 저장소(중복 제거·암호화·S3·검증·라이브 복원), 랜섬웨어 대비(백업 잠금·S3 객체 잠금·시점 되돌리기·의심 백업 탐지), 파일 단위 복원, 원격 클러스터, 원격 복제(DR), DR 계획(복구 계획),
VMware에서 가져오기. 처음 보는 사람은 [README](../../README.md)의 빠른 시작부터.
암호화 VM의 백업(풀 백업은 같은 키로 암호화·압축 없이 늘 전체, 라이브 복원 안 됨)은 [디스크 암호화 › 백업과 복원](encryption.md#백업과-복원)에 있다.

- [백업과 복원](#백업과-복원)
- [백업 저장소(중복 제거·암호화·S3)](#백업-저장소중복-제거암호화s3)
- [랜섬웨어 대비](#랜섬웨어-대비)
- [파일 단위 복원](#파일-단위-복원)
- [원격 클러스터](#원격-클러스터)
- [원격 복제(DR)](#원격-복제dr)
- [DR 계획(복구 계획)](#dr-계획복구-계획)
- [VMware에서 가져오기](#vmware에서-가져오기)
- [클러스터 상태 백업](#클러스터-상태-백업)

## 백업과 복원

백업은 VM 전체(디스크, UEFI 변수, VM 스펙)를 다른 저장소에 떠 둔 것이다. 스냅샷과 달리 VM 디스크의 저장소를
잃거나 VM을 지워도 남고, 언제든 **새 VM**으로 되살린다. 백업은 `backups`를 켠 **디렉터리·NFS 풀**(백업 풀)에 두거나,
중복 제거·암호화·S3를 쓰는 **백업 저장소**(계획 68, 아래 [백업 저장소](#백업-저장소중복-제거암호화s3))에 둔다. 이 절은 백업 풀의 백업이다.
노드 사이 로컬 디스크 복제(위 "로컬 디스크 복제와 HA")와 함께 쓸 수 있다 — 복제 비트맵과 증분 백업 비트맵은 따로다.
CD-ROM 매체와 cloud-init 씨앗은 담지 않는다 — 복원은 없는 ISO의 드라이브를 비우고 경고한다("설치 매체와 cloud-init").

```bash
orbivisorctl pool create bk --nfs nas.lan:/srv/backup --backups  # 백업 풀(디렉터리 풀이면 --path /srv/backup)
orbivisorctl pool set local --backups true                   # 있는 dir·NFS 풀을 백업 풀로(false는 끄기)
orbivisorctl backup create web --pool bk                     # 이름은 web-20261104-030000(UTC)처럼 정해진다
orbivisorctl backup create web --pool bk --name before-upgrade
orbivisorctl backup create web --pool bk --incremental       # 할 수 있으면 증분(아래 "증분 백업")
# backup web-20261105-030000 of vm web created (incremental)     할 수 없었으면 (full: <이유>)
orbivisorctl backup list                                     # --vm web이면 지금 web인 VM과 web이라는 이름으로 남은(지운 VM) 백업
# NAME                 VM   TARGET  PHASE  CREATED               SIZE      TYPE  ORIGIN  REPLICAS  VERIFIED
# before-upgrade       web  bk      ready  2026-11-04 03:00 UTC  412.5MiB  full  -       -         -
# web-20261105-030000  web  bk      ready  2026-11-05 03:00 UTC  18.2MiB   incr  -       -         -
orbivisorctl backup get before-upgrade                       # 디스크별 크기, UEFI 변수, 오류, 증분이면 부모와 체인(JSON)
orbivisorctl backup restore before-upgrade --name web2 --pool local  # 새 VM web2(꺼진 채), --node로 노드를 정할 수 있다
orbivisorctl backup restore web-20261107-030000 --name web --pool local \
  --network lan=dr-lan --security-group web=dr-web --ip 0=10.20.0.7/24,gw=10.20.0.1,dns=10.20.0.2   # 복원 맵(아래)
orbivisorctl backup delete before-upgrade                    # 파일과 리소스를 지운다(실패한 백업도)
```

웹은 보호 › 백업 화면(모든 백업, VM이 지워진 백업 포함)과 VM 상세의 "백업" 탭(지금 백업, 복원)에서 하고,
스토리지 풀 화면의 "백업 저장" 스위치로 백업 풀을 정한다. API는 `POST /api/v1/vms/{name}/backups`
(`{"pool": …, "name": …, "incremental": …}` — `incremental`은 기본 false), `GET /api/v1/backups[?vm=]`,
`GET`·`DELETE /api/v1/backups/{name}`, `POST /api/v1/backups/{name}/restore`(`{"name": …, "pool": …, "node": …}`)이고
만들기·지우기·복원은 작업(Task)을 돌려준다.
`DELETE /api/v1/backups/{name}?force=true`(`orbivisorctl backup delete NAME --force`)는 파일을 지울 노드가 없을 때 리소스만
지우고 200(`{"message": …}`)이다.

- **백업 풀.** dir·NFS 풀만 백업을 담는다(다른 풀은 400). 백업 풀에도 지금처럼 VM 디스크를 둘 수 있다. 백업이 남은
  풀은 지울 수 없고 `backups`를 끄거나 `shared`를 바꿀 수도 없다(409 `pool_in_use`, "holds backups"). 백업 디렉터리를
  다른 서버에 두려면 NFS 풀을 쓴다 — 공유가 아닌 디렉터리 풀은 노드 로컬이라 그 노드의 디스크를 잃으면 함께 잃는다.
  공유가 아닌 풀의 백업은 쓴 노드를 기억하고(`status.node`) 그 노드에서만 복원하고 지운다: 복원에서 다른 `node`를
  주면 409 `backup_on_other_node`, 그 노드가 오프라인이면 409 `node_offline`, 대상 풀을 그 노드에서 쓸 수 없으면 409
  `pool_not_on_node`다. 그 노드를 잃었으면 `orbivisorctl backup delete NAME --force`(`DELETE …?force=true`)로 리소스만
  지운다(파일은 남는다). 풀째 지워진
  백업(저장소에서 풀이 사라짐)은 보통의 지우기가 리소스만 지운다.
- **실행 중·꺼진 VM.** 실행 중인 VM은 디스크마다 메모리 없는 임시 스냅샷(이름은 하이픈 없는 백업 id)을 찍어 그때의
  내용을 복사하고 끝나면 지운다. VM은 계속 돈다(블록 풀 디스크는 스냅샷을 찍는 동안만 잠깐 멈춘다). 그래서 실행
  중인 VM의 디스크는 모두 스냅샷을 지원해야 한다 — dir·NFS 풀의 raw 디스크나 공유 LVM 풀 디스크가 있으면 409
  `vm_running`("stop it to back it up")이고, VM을 끄면 된다. 스냅샷처럼 방식이 다른 디스크(qcow2와 블록 풀, 서로 다른
  블록 백엔드)가 섞여도 409 `snapshot_unsupported`다. 블록 풀 디스크를 위해 멈춘 VM을 이어서 실행하지 못하면 한 번 더
  해 보고, 그래도 안 되면 디스크를 읽지 않고 백업이 실패한다. 백업 작업이 도는 동안 그 VM의 시작·정지·수정·지우기와
  마이그레이션은 409 `vm_busy`다(강제 정지는 된다). 작업은 VM의 노드에서 돈다. 배치된 적 없는 꺼진 VM은 백업 풀과
  디스크를 모두 읽을 수 있는 온라인 노드에서 한다(없으면 409 `no_node`).
- **일관성.** 켜진 VM의 백업은 모든 디스크의 같은 시점이다. 게스트 에이전트가 있고 `freeze_fs`가 켜져 있으면(기본) 그 시점에 게스트의
  얼리기 훅을 돌고 파일 시스템을 얼린다([fs-freeze](vms.md#게스트-에이전트)). 얼리지 못하면 그 순간에 전원을 뽑은 것과 같은
  crash-consistent다 — 파일 시스템 저널과 데이터베이스의 로그로 되살아난다. 어느 쪽이었는지는 백업의 `consistency`(웹은 만든 시각 옆
  배지)에 있다. 데이터베이스는 [데이터베이스 VM](guest-tools.md#데이터베이스-vm)을 본다. 꺼진 VM의 백업은 일관적이다. 디스크 파일은 `qemu-img`가 닫을 때 디스크에 내려
  쓰고(`-t writeback`), `vars.fd`와 `manifest.json`은 fsync한 뒤 이름을 바꾸고 백업 디렉터리도 fsync한 다음에야
  `ready`가 된다.
- **복원.** 늘 새 VM이다(기존 VM을 덮어쓰지 않는다). 디스크마다 대상 풀에 새 볼륨 `{새 이름}-disk0`, `-disk1`…을
  만든다(블록 풀이면 raw, 아니면 qcow2). 새 VM은 백업 때의 VM 스펙(CPU·메모리·NIC·펌웨어 등)과 UEFI 변수를 받고, 새
  MAC, 꺼진 채, 노드·예약 스냅샷 없음, HA 끔이다. VM 스펙은 클러스터의 백업 기록에서 가져오고 `manifest.json`이
  그 기록(VM 스펙, 디스크 수)과 다르면 실패한다. 백업 디렉터리의 디스크·`vars.fd`는 일반 파일이어야 한다(심볼릭
  링크는 거절). 스펙의 네트워크와 보안 그룹이 지금 있어야 한다(400) — 다른 이름이면 아래 복원 맵으로 바꾼다. 복원은 백업
  풀과 대상 풀을 함께 쓸 수 있는 노드에서 돈다. 실패하면 만든 볼륨을 지운다. 이름을 원래대로 돌리려면 원본을
  지운 뒤 그 이름으로 복원한다.
- **복원 맵(계획 76).** 복원할 때 NIC의 네트워크·보안 그룹과 게스트 주소를 바꾼다: `--network OLD=NEW`·`--security-group OLD=NEW`(여러
  번, API `networks`·`security_groups` 맵 — 맵에 없는 이름은 그대로), `--ip N=dhcp|ADDR/PFX[,gw=GW][,dns=IP]`(NIC 번호마다, 여러 번).
  `--ip`는 백업의 cloud-init 주소 설정과 합쳐(준 NIC·주소 체계만 바꿈) API `cloud_init_networks`·`cloud_init_dns`로 보내고, cloud-init이
  없던 백업이면 씨앗을 새로 붙인다 — 게스트에 cloud-init이 있어야 주소가 바뀐다. SDN 네트워크로 가는 NIC의 고정 주소는 IPAM 주소로
  잡고(다른 VM이 쓰거나 서브넷 밖이면 복원 Task 실패), 게이트웨이는 서브넷의 것이다. 맵의 원본 이름이 백업한 VM의 NIC가 쓰는 것이
  아니거나, 대상 네트워크·보안 그룹이 없거나 쓸 권한이 없거나, 주소 설정이 NIC 수를 넘으면 **400**이다. 모든 노드가 기능
  `restore-remap`을 알아야 한다(아니면 **409** `cluster_upgrading`). 웹 복원 대화상자는 백업의 네트워크마다 이 클러스터의 네트워크를
  고르게 한다(기본은 같은 이름, 바꾼 것만 보낸다). DR 계획(아래 [DR 계획](#dr-계획복구-계획))은 계획의 맵과 IP 규칙으로 이것을 쓴다.
- **권한.** 읽기는 모든 사용자, 만들기·지우기·복원은 operator 이상이다(VM이 지워진 백업도 operator가 지운다).
- **오래 걸린다.** 진행률은 없고 작업에 시간 제한이 없다. `orbivisorctl backup create`·`restore`는 24시간까지 기다리고,
  그 뒤에도 작업은 돈다(`orbivisorctl task get`). 전체 백업 하나는 디스크 크기만큼 읽고 압축해 쓴다(증분 백업은 바뀐
  블록만 — 아래).

**증분 백업.** 실행 중인 VM은 QEMU dirty bitmap으로 디스크마다 바뀐 블록을 따라간다. `incremental`(`backup create
--incremental`, 웹 "지금 백업"의 "증분(가능하면)", 백업 작업의 `full_every`)로 청하면 같은 풀에 있는 그 VM의 바로
앞 백업을 **부모**로, 그 뒤로 바뀐 블록만 담은 백업을 만든다. 청하지 않으면 지금처럼 전체 백업이다.

- **비트맵 규칙.** 백업이 성공할 때마다(전체든 증분이든, 청하지 않은 백업도) 디스크마다 비트맵 `opl-<백업 id(하이픈
  없음)>`을 그 백업의 시점에 만들고 다른 `opl-` 비트맵을 지운다. 그래서 VM마다 "마지막으로 성공한 백업 뒤로 바뀐 블록"
  하나만 있고, 그 백업만 다음 증분의 부모가 된다. 비트맵을 만들지 못해도(경고) 백업은 성공하고 다음은 전체다. 실패한
  백업은 새 비트맵을 지우고 앞 비트맵을 남긴다(다음 시도도 같은 부모에서 증분). 증분 대상 파일을 닫지 못하면(QEMU가 닫을
  때 파일의 메타데이터를 쓴다) 그 증분은 실패다. qcow2 디스크(dir·NFS 풀)의 비트맵은 qcow2 파일에 저장돼 VM을 다시 켜도
  남는다(QEMU가 정상으로 끝날 때 저장한다). 블록 풀 디스크(raw — LVM-thin·ZFS·RBD·공유 LVM(iSCSI))의 비트맵은 QEMU
  안에만 있어 VM을 다시 켜면 사라지므로 다시 켠 뒤 첫 백업은 전체다. 라이브 마이그레이션은 비트맵을 함께 옮긴다(qcow2의
  것은 공유 이미지로, raw 디스크의 것은 마이그레이션 스트림으로 — raw 디스크에 비트맵이 있을 때만 QEMU의 `dirty-bitmaps`
  능력을 켠다). 꺼진 VM을 백업하면 qcow2 디스크에만 비트맵을 둔다. QEMU가 비정상으로 끝나면(SIGKILL, 호스트 장애 — HA
  복구 포함) qcow2 파일의 비트맵은 inconsistent로 남는다. 그런 비트맵은 쓸 수 없고 마이그레이션·디스크 크기 늘리기를
  막으므로 orbivisord가 VM을 켤 때(그리고 마이그레이션·실행 중 크기 늘리기 전에) 지운다 — 다음 백업은 전체(`no dirty bitmap on
  disk{i}`)다. 꺼진 qcow2 디스크의 크기를 늘리면 비트맵도 지운다(크기가 바뀌면 어차피 전체).
- **꺼진 VM은 늘 전체다.** 증분은 실행 중인 VM만 한다. 그 밖에 증분을 할 수 없으면 오류 없이 전체로 하고 이유를
  `status.full_reason`(`backup get`, 웹 "전체로 한 이유")에 적는다: `VM is stopped`, `no earlier backup of this VM in
  pool "P"`, `no dirty bitmap on disk{i}`(그 디스크에 비트맵이 없음 — 블록 풀 VM을 다시 켰거나 디스크를 더함),
  `dirty bitmap on disk{i} is inconsistent`(비트맵이 기록하지 않거나, 비정상 종료 뒤 지우지 못함 — 비정상 종료·HA
  복구 뒤에는 VM을 켤 때 지우므로 보통 `no dirty bitmap on disk{i}`가 보인다), `dirty bitmaps do not match a ready
  backup in pool "P"`(마지막 백업이 다른 풀이거나 지워짐 — 같은 VM을 두 풀에 번갈아 백업하면 늘 전체다), `disks
  changed since backup "B"`(디스크를 바꾸거나 크기를 늘림), `chain already has N incremental backup(s)`(백업 작업의
  `full_every`), `some nodes do not support incremental backups yet`(아래 업그레이드), `backup "P" is stored on another
  node`·`files of backup "P" are missing on this node`(아래 다른 노드의 부모), `backup "P" is being deleted`(부모를 지우는
  작업이 이미 돌고 있음). 스냅샷 되돌리기는 디스크를 되돌리기 전에 비트맵을 지우므로 그 뒤 첫 백업은 전체다. 증분을
  만드는 사이 부모가 지워지면 그 증분은 실패하고("parent backup "P" was deleted during the backup") 비트맵을 지워
  다음은 전체다.
- **다른 노드의 부모.** 공유가 아닌(디렉터리) 백업 풀의 백업은 쓴 노드에만 있다(`status.node`). VM이 다른 노드로
  옮겨졌으면 비트맵은 맞아도 부모 파일이 그 노드에 없어 체인을 복원할 수 없으므로 전체로 한다(위 이유). 백업 풀이
  NFS(공유)면 어느 노드에서나 이어서 증분한다.
- **체인.** 증분 백업은 부모 없이는 복원할 수 없다. 부모를 거슬러 전체 백업까지가 그 백업의 **체인**이다. 목록의
  `TYPE`은 `full`·`incr`(웹 "종류" 배지와 "부모:" 링크)이고, 증분의 `SIZE`는 자기 파일 크기다. `backup get`은 증분
  백업에 `chain: {"backups": [전체부터 이것까지 이름], "stored_bytes": 체인 파일 크기의 합}`을 더하고(다 만들지 않은
  백업이 체인에 있거나 목록에 없는 조상이 있으면 `stored_bytes`는 없다 — 목록에 없는 조상은 id로 적는다), 웹은 크기
  아래 "체인 <크기>"를 보인다(같은 경우 보이지 않는다). 복원은 체인의 모든 백업이 같은 풀에 `ready`로 있고 디스크
  수·크기가 맞아야 한다(아니면 작업 실패 "backup chain is broken: …"). 체인 중간에서도 복원한다(그 시점의 디스크).
  체인을 원격으로 복제했으면 `chain.replicas`에 원격 사본마다 원격에 있는 체인 백업 수가 붙는다
  (아래 "증분 백업 복제"의 "진행").
- **지우기는 자식부터.** 다른 백업의 부모인 백업을 지우면 **409** `backup_in_use`("backup "B" is the parent of N
  incremental backup(s); delete them first", `--force`여도)다. 가장 새 증분부터 지운다. 만드는 중인 증분도 부모를
  막고, 실패한 증분은 막지 않는다. 병합(체인 줄이기)은 없다.
- **Orbivisor 밖에서 디스크를 고쳤으면**(VM을 끄고 `qemu-img`·`qemu-io`·`guestfish`로 쓰기, 볼륨 파일 바꾸기) 비트맵이
  그 쓰기를 모르므로 다음 백업을 `incremental` 없이(전체로) 한다. 그 뒤로는 다시 증분이 맞다. qcow2 디스크에 비트맵이
  있으면 `qemu-img snapshot -a`(되돌리기)가 "Device has active dirty bitmaps"로 실패한다 — Orbivisor의 스냅샷 되돌리기를
  쓰거나 먼저 `qemu-img bitmap --remove <파일> opl-<id>`로 지운다(그 뒤 첫 백업은 전체).
- **업그레이드 중.** 클러스터의 모든 노드(위트니스 포함)에 증분 백업 기능이 있어야 `incremental`을 받는다(아니면
  **409** `cluster_upgrading`). 기능이 없는 노드가 하나라도 있으면 백업은 비트맵을 만들지 않고 증분 요청은 전체로 한다
  (옛 노드는 되돌리기 전에 비트맵을 지우지 못하므로). 증분 백업의 복원은 복원하는 노드에 그 기능이 있어야 한다(**409**
  `cluster_upgrading` "node "X" does not support incremental backups yet; upgrade it first").
- **원격 복제.** 증분 백업도 원격으로 복제한다. 복제는 체인을 전체 백업부터 차례로 보내고(prod에 `ready`로 적힌 앞
  백업은 건너뛴다) 원격의 사본도 같은 부모 링크의 체인이 된다. 백업 작업에 `full_every`와 `replicate`를 함께 둘 수 있다.
  원격의 모든 노드에 증분 복제 기능이 있어야 한다(아래 "원격 복제(DR)"의 "증분 백업 복제").

**파일 형식과 Orbivisor 없이 열기.** 백업 하나는 백업 풀 루트의 `backups/{백업 id}/` 디렉터리다(id는 `orbivisorctl backup
get NAME`의 `id`; NFS 풀이면 NFS 서버의 내보내기 아래 같은 경로). 그 안에 디스크마다 압축 qcow2 `disk0.qcow2`,
`disk1.qcow2`…(backing file 없음, 스냅샷 없음), UEFI VM이면 변수 파일 `vars.fd`, TPM VM이면 TPM 상태
`tpm2-00.permall`(매니페스트 `tpm_state: true`, swtpm `--tpmstate dir=`로 연다 — [vTPM과 Secure Boot](vms.md#vtpm과-secure-boot)), 그리고 `manifest.json`(형식 버전
`version: 1`, 백업 id, VM id·이름, VM 스펙 전체, 디스크 목록과 크기, 만든 시각)이 있다. 증분 백업의 매니페스트는
`version: 2`이고 부모 백업 id `parent`가 더 있다. 표준 qcow2라 Orbivisor 없이도 연다:

```bash
qemu-img info backups/<id>/disk0.qcow2                                  # 크기 확인
qemu-img convert -O raw backups/<id>/disk0.qcow2 disk0.raw              # raw 이미지로(dd로 디스크에 써도 된다)
qemu-system-x86_64 -m 2048 -drive file=backups/<id>/disk0.qcow2,snapshot=on   # 원본을 바꾸지 않고 켜 보기
jq .vm_spec backups/<id>/manifest.json                                 # CPU·메모리·NIC 등 VM 설정
```

UEFI VM은 OVMF(arm64는 AAVMF) 코드 파일과 함께 `vars.fd`의 사본을 `-drive if=pflash`로 준다. 형식 버전 1·2가 아닌
매니페스트는 복원하지 않는다(작업이 실패한다).

증분 백업의 디스크 파일은 바뀐 블록만 담고 헤더에 부모(backing file)가 **없다** — 혼자 열면 바뀌지 않은 곳이 0으로
보인다. 체인은 `manifest.json`의 `parent`로만 이어지므로, 열 때 `json:` 이미지 옵션으로 부모를 직접 적는다(자식이
바깥, 맨 끝 전체 백업은 `"backing": null`). 증분이 여럿이면 `backing` 안에 차례로 겹친다:

```bash
jq -r .parent backups/<증분 id>/manifest.json          # 부모 id(전체 백업이면 null)
CHAIN='json:{"driver":"qcow2","file":{"driver":"file","filename":"backups/<증분 id>/disk0.qcow2"},
  "backing":{"driver":"qcow2","file":{"driver":"file","filename":"backups/<전체 id>/disk0.qcow2"},"backing":null}}'
qemu-img convert -O qcow2 "$CHAIN" disk0-full.qcow2   # 체인을 이미지 하나로(이것을 위처럼 연다)
qemu-img compare "$CHAIN" disk0-full.qcow2            # Images are identical.
```

**백업 작업(예약 백업과 보존).** 백업 작업은 정한 VM들을 정한 시각에 백업 풀로 백업하고, 보존 규칙에 맞지 않는
오래된 백업을 지운다.

```bash
orbivisorctl backup-job create nightly --pool bk --all --at 03:00 --keep-daily 7 --keep-weekly 4  # 모든 VM, 매일 03:00 UTC
orbivisorctl backup-job create prod --pool bk --label tier=prod --at 01:30 --days mon,thu --keep-last 3
orbivisorctl backup-job create db --pool bk --vm db --vm db2 --at 02:00 --keep-last 2 --keep-monthly 6 --disabled
orbivisorctl backup-job create weekly-full --pool bk --all --at 03:00 --keep-daily 14 --full-every 6  # 매일 증분, 증분 6개마다 전체
orbivisorctl backup-job list
# NAME         POOL  VMS  SCHEDULE                       KEEP              ENABLED  NEXT                  LAST
# nightly      bk    all  daily 03:00 UTC                daily=7,weekly=4  true     2026-11-05 03:00 UTC  2026-11-04 03:00 UTC (12 ok, 1 failed)
# weekly-full  bk    all  daily 03:00 UTC, full every 6  daily=14          true     2026-11-05 03:00 UTC  -
orbivisorctl backup-job get nightly            # 일정·보존·다음 실행·마지막 실행 결과와 VM별 오류(JSON)
orbivisorctl backup-job set prod --at 04:00 --keep-last 5 --enabled true  # 준 값만 바꾼다(보존은 준 단위만, 나머지는 그대로)
orbivisorctl backup-job set prod --full-every 0  # 늘 전체 백업으로
orbivisorctl backup-job run nightly            # 지금 실행(스케줄러의 다음 확인 때 시작한다)
orbivisorctl backup-job delete nightly         # 작업만 지운다. 만든 백업은 남는다
```

- **대상.** `--all`(모든 VM), `--vm NAME`(여러 번), `--label KEY=VALUE`(여러 번이면 모두 맞는 VM) 중 하나다. VM은
  실행할 때마다 다시 고르므로 나중에 만든 VM과 라벨을 붙인 VM도 들어간다.
- **일정은 UTC다.** `--at HH:MM`(UTC)에, `--days`(`mon`…`sun`)를 주면 그 요일에만 돈다(없으면 매일). 리더 노드가
  1분마다 확인하므로 정한 시각에서 1분쯤 늦게 시작할 수 있다. 리더가 꺼져 있던 사이 놓친 실행은 여러 번이어도 한
  번만 하고, 리더가 바뀌면 새 리더가 진행 중인 실행을 이어 간다. 작업을 끄면(`--disabled`, `set --enabled false`)
  예약 실행도 지금 실행도 하지 않는다(진행 중인 실행은 이미 요청한 백업만 끝까지 기다린다).
- **한 번에 하나씩.** 실행은 대상 VM을 이름 순으로 하나씩 백업 작업(Task)으로 요청한다. 한 노드에서 동시에 도는
  백업은 orbivisord 설정 `[backup] max_concurrent`(기본 2, 손으로 만든 백업도 센다)까지이고 나머지는 차례를 기다린다.
  이미 백업 중인 VM, 실행 중이라 백업할 수 없는 VM(위의 409와 같은 이유), `--vm`으로 골랐는데 없는 VM은 건너뛰고
  작업의 `errors`에 남긴다. 실행 도중 지운 VM은 그냥 빠진다. 작업이 만든 백업의 이름은 보통처럼
  `{VM 이름}-{UTC 시각}`(겹치면 `-2`…, 63자를 넘지 않게 VM 이름 부분을 줄인다)이고, 백업의
  `spec.job`(`orbivisorctl backup get`)과 웹 백업 목록의 작업 열에 작업이 보인다.
- **마지막 실행.** 큐가 비고 이번에 만든 백업이 모두 끝나면 `last_run`에 시작·끝 시각과 성공(`ok`)·실패(`failed`,
  실패한 백업과 백업하지 못한 VM) 수를 적는다. 백업하던 노드가 죽어 백업 작업(Task)이 끝나지 못한 백업도 실패로
  센다. 실행 중에 `backup-job run`은 409 `job_running`이다. 일정을 바꿔도 이미 요청한 지금 실행은 그대로 돈다.
- **보존 규칙(Proxmox와 같다).** 실행이 끝나면 VM마다 그 작업이 만든 `ready` 백업을 최신부터 보며 `--keep-last N`개를
  먼저 남기고, 그다음 `--keep-daily`(UTC 날짜)·`--keep-weekly`(ISO 주)·`--keep-monthly`(달)마다 그 기간의 가장 새
  백업을 하나씩 N개 기간까지 남긴다(어느 것이 더 새 것인지는 만든 순서로 정하고, 기간은 만든 시각으로 나눈다).
  남지 않은 백업은 지운다. 예: `--keep-last 2 --keep-daily 7`이면 가장 새 백업 둘과, 지난 7일(백업이 있는 날
  기준) 각각의 마지막 백업이 남는다. 보존 값을 모두 0으로 두면(기본) 지우지 않는다.
  그 작업의 실패한 백업은 같은 VM의 더 새 성공한 백업이 생기면 지운다. 손으로 만든 백업과 다른 작업의 백업은
  건드리지 않는다. 실행이 끝난 뒤에는 스케줄러가 확인할 때마다 보존 규칙을 다시 보므로, 그때 지우지 못한
  백업(복제·복원 중이라 `backup_busy`)은 그 일이 끝나면 지우고, 실행 뒤에 보존 값을 줄이면 다음 확인 때 지운다.
  지우기 Task가 실패한 백업은 다음 실행이 끝날 때 다시 지운다.
  남는 백업(실패하지 않은 모든 백업 — 다른 작업·손으로 만든 증분도)의 조상은 보존 규칙이 지울 것이어도 남긴다(그
  체인으로 복원해야 하므로). 지울 것은 자식부터 지우고, 자식이 남아 `backup_in_use`인 부모는 다음 확인 때 지운다.
  그래서 증분을 쓰면 보존 값보다 백업이 더 남을 수 있다 — 작업이 만든 체인은 `full_every`가 상한이다(수동
  `--incremental`은 상한 없음).
- **증분 작업(`full_every`).** `--full-every N`(API `full_every`, 웹 "전체 백업 사이의 증분 백업 수")이 0보다 크면
  작업은 백업을 증분으로 청하고(위 "증분 백업"), 체인에 증분이 N개 쌓이면 다음은 전체로 해 새 체인을 시작한다(이유
  `chain already has N incremental backup(s)`). 예: 매일 + `--full-every 6`이면 주마다 전체 하나와 증분 여섯이다. 할 수
  없으면(꺼진 VM 등) 그 백업만 전체다. 0(기본)이면 늘 전체다. 모든 노드에 증분 백업 기능이 있어야 하고(409
  `cluster_upgrading`), `--replicate`와 함께 두면 증분 백업도 체인 순서로 원격에 보낸다(아래 "원격 복제(DR)").
  `backup-job list`의 `SCHEDULE` 칸에는 `, full every N`, 웹 작업 표의 일정 칸에는 "증분, 증분 n개마다 전체"가 보인다.
- **작업을 지워도 백업은 남는다.** 그 백업은 더는 보존 규칙으로 지워지지 않으니 `orbivisorctl backup delete`로 지운다.
- 웹은 보호 › 백업 › 백업 일정 탭(만들기·편집·지우기·지금 실행, 줄의 켬/끔 스위치와 되돌리기 알림)에서 한다. 웹의 시각은
  **이 브라우저의 시간대**로 넣고 보인다 — 서울에서 넣은 월 03:00은 서버에 일 18:00 UTC로 저장되고(입력 칸 아래에 UTC 값을 보인다),
  일정 칸의 풍선은 UTC, 다음 실행은 정확한 시각(해까지, 풍선에 "4시간 후"와 UTC)이다. 백업 목록의 머리 **"지금 백업"**은 VM을 고르고
  바로 백업한다(VM 상세의 백업 탭과 같은 대화상자 — 시작·정지·라이브 복원 중인 VM은 흐리게). API는 `GET`·`POST /api/v1/backup-jobs`, `GET`·`PATCH`·`DELETE /api/v1/backup-jobs/{name}`,
  `POST /api/v1/backup-jobs/{name}/run`이고, 읽기는 모든 사용자, 쓰기는 operator 이상이다. 스케줄러의 확인 간격은
  `[backup] tick_secs`(기본 60초)다.
- **보관 미리보기**(계획 120). 백업 일정 만들기·고치기 서랍의 오른쪽 요약 아래 "미리 보기"는 지금 넣은 일정·보존·증분(`full_every`)·복사본 보존으로
  **앞으로 90일**을 모의로 돌린 달력(주 × 요일, 이 브라우저 날짜 — 끝까지 남는 날은 진하게, 만들었다 보존 규칙이 지우는 날은 흐리게, 증분 작업이면
  전체 백업 날에 테두리)과 문장("앞으로 90일 동안 VM 하나에 백업 90개를 만들고, 끝에 11개가 남습니다(가장 오래된 것은 약 84일 전 것).")을 보인다.
  모의는 리더가 실행 뒤에 쓰는 **같은 보존 정리 함수**로 한다(증분 체인의 부모 남기기도 같다). VM을 고르면 지금 고르는 VM 수와, 그 VM들의 최근
  `ready` 백업 크기(전체·증분 평균)로 끝에 남는 저장 공간을 어림한다("VM 3대 → 남는 백업 33개, 예상 저장 공간 41.2 GiB"). 아직 백업이 없으면
  크기는 말하지 않는다. 이름·풀을 비워 두어도 시각·보존 칸이 바르면 묻는다. API는 `POST /api/v1/backup-jobs/-preview` — 몸 `{schedule, keep,
  full_every?, copy_to?, vms?, days?}`(날 7~366, 기본 90, 저장하지 않음, 권한은 작업 만들기와 같음) → `{from, to, runs: [{at, full, deleted_at?}],
  copies?, kept, vms?, estimate?: {bytes, sized_vms}}`. 날 셈은 UTC 기준이고 실제 실행은 리더 확인 간격만큼 늦을 수 있다. 읽기만 하는 끝점이라 기능
  상수가 없다(옛 노드는 404 — 웹은 확인하지 못했다고 보인다).

- **한계.** 백업 풀의 백업에는 중복 제거·암호화(TPM 상태 `tpm2-00.permall`도 그대로 담긴다)·검증·S3가 없다 — 그것은 아래
  [백업 저장소](#백업-저장소중복-제거암호화s3)가 한다(옛 풀 백업은 `backup convert`로 옮긴다). 파일 단위 복원, 기존 VM 덮어쓰기는 없다.
  다른 Orbivisor 클러스터로 사본을 보내는 것은 아래 "원격 복제(DR)"다. 증분 백업은: 꺼진 VM은 늘 전체(매일 백업하는
  꺼진 VM은 매일 전체를 쓴다), 블록 풀 VM은 다시 켠 뒤 첫 백업이 전체, VM마다 비트맵이 하나라 두 풀에 번갈아 백업하면
  늘 전체, 체인 병합과 중간 백업 지우기 없음, 증분 파일만으로는 복원할 수 없음(Orbivisor 밖에서는 위처럼 체인을 적어
  연다).
- **남을 수 있는 것.** 작업을 만들기 전에 실패하거나 작업이 사라져 `pending`에 머문 백업은 저절로 치워지지 않는다 —
  `orbivisorctl backup delete`로 지운다. 실행 중 백업이 임시 스냅샷을 지우지 못하면 qcow2 디스크에 그 태그가 남을 수 있다
  (블록 풀 디스크는 orbivisord가 나중에 지운다; qcow2는 VM을 끄고 `qemu-img snapshot -d <태그> <파일>`). 복원이 볼륨을
  다 만든 뒤 VM을 만들기 전에 orbivisord가 죽으면 `{새 이름}-disk{i}` 볼륨이 남는다(복제도 같다) — `orbivisorctl volume delete`로
  지운다. 백업 디렉터리의 파일 작업에는 시간 제한이 없어, NFS 서버가 멈추면(hard 마운트) 백업·지우기·복원 작업이
  서버가 돌아올 때까지 멈춘다.

## 백업 저장소(중복 제거·암호화·S3)

**백업 저장소**(`BackupStore`, 계획 68)는 백업 풀의 디렉터리 하나나 S3 호환 객체 저장소의 버킷(접두사)에 둔 **중복 제거 청크
저장소**다. 디스크를 고정 4 MiB 청크로 나눠 청크마다 한 번만 저장하고(같은 VM의 다음 백업, 같은 템플릿의 클론, 다른 VM의 같은
블록이 모두 나눠 쓴다), 백업마다 **완전한 인덱스**(청크 id의 차례 — 1 TiB 디스크에 8 MiB)를 둔다. 그래서 증분 백업에도 체인이
없다: 아무 백업이나 지우고, 아무 백업이나 혼자 복원한다. 그 위에 노드에서 하는 **AES-256-GCM 암호화**, 청크를 다시 읽어 보는
**검증**, 쓰지 않는 청크를 거두는 **가비지 수집(GC)**, 디스크를 다 받기 전에 VM을 켜는 **라이브 복원**, 저장소 사이 **복사**(계층),
다른 클러스터의 **읽기 전용 붙이기**(DR)가 있다.

위의 백업 풀 백업(qcow2 파일, 증분 체인)은 그대로 남고 그대로 동작한다. 저장소를 만들지 않은 클러스터는 계획 67과 바이트까지
같다. 저장소·저장소 백업·라이브 복원은 클러스터의 모든 노드(위트니스 포함)에 기능 `backup-store`가 있어야 하고, 아니면 **409**
`cluster_upgrading`이다.

- [저장소 만들기](#저장소-만들기)
- [저장소로 백업과 복원](#저장소로-백업과-복원)
- [암호화와 복구 키](#암호화와-복구-키)
- [S3 호환 저장소](#s3-호환-저장소)
- [검증](#검증)
- [가비지 수집(GC)과 보존](#가비지-수집gc과-보존)
- [라이브 복원](#라이브-복원)
- [옛 백업 옮기기와 저장소 사이 복사](#옛-백업-옮기기와-저장소-사이-복사)
- [저장소 백업의 원격 복제](#저장소-백업의-원격-복제)
- [S3로 DR — 읽기 전용 붙이기와 넘겨받기](#s3로-dr--읽기-전용-붙이기와-넘겨받기)
- [권한·할당량·경보](#권한할당량경보)
- [PBS·Veeam과 견주기](#pbsveeam과-견주기)
- [한계와 계획 68이 아직 하지 않는 것](#한계와-계획-68이-아직-하지-않는-것)

### 저장소 만들기

```bash
# 백업 풀(--backups를 켠 dir·NFS 풀) 안 저장소: {풀 루트}/store/{저장소 id}/
orbivisorctl backup-store create local --pool bk
# S3 저장소, 새 키로 암호화하고 키를 암호 문구로 감싸 저장소 안에도 둔다(escrow — 아래 "암호화와 복구 키")
orbivisorctl backup-store create offsite --s3-endpoint https://s3.eu-central-1.amazonaws.com --region eu-central-1 \
  --bucket acme-backup --prefix orbivisor --access-key-id AKIA… --secret-key-file /root/s3-secret \
  --encrypt --escrow-passphrase-file /root/escrow-pass --verify-at 06:00 --verify-days sun
# recovery key: OPK1-ABCD-EFGH-…
# store it now; backups in this store cannot be recovered without it
# backup store offsite created
orbivisorctl backup-store list
# NAME     BACKEND                   ENCRYPTED    SNAPSHOTS  STORED   DEDUP  LAST-GC               LAST-VERIFY           PHASE
# local    pool:bk                   no           42         61.3GiB  5.8x   2026-11-23 05:00 UTC  -                     ready
# offsite  s3:acme-backup/orbivisor  3f:9a:1c:07  42         58.9GiB  6.0x   2026-11-23 05:01 UTC  2026-11-22 06:14 UTC  ready
orbivisorctl backup-store get offsite          # 스펙·상태(JSON, 비밀 키·암호화 키는 빠진다)
orbivisorctl backup-store check offsite        # 이 노드에서 지금 열어 보기 + 노드마다 보고한 닿음
orbivisorctl backup-store set offsite --gc-at 04:30 --verify-new true   # 일정·동시 요청 수·S3 자격 증명·CA만 바꾼다
orbivisorctl backup-store delete local         # 리소스만 지운다(백업이 남아 있으면 409 store_in_use)
```

- **만들기는 Task를 기다린다.** API(`POST /api/v1/backup-stores`)는 201 `{store, recovery_key?, task}`를 주고 초기화 Task
  (`backup-store-init`)가 저장소에 `store.json`(형식·청크 크기·키 지문)과 주인 표식 `owner.json`을 쓴다. 그동안 저장소는
  `initializing`, 끝나면 `ready`, 실패하면 `failed`와 까닭이다. 로컬 저장소는 초기화가 `chunks/0000`~`ffff` 디렉터리 65,536개를
  미리 만든다(몇 초~수십 초). 만들기 전에 API 노드가 그 저장소에 닿으면 미리 읽어 보고 400 `store_key_required`(암호화 저장소인데
  키 없음)·`store_key_mismatch`(키 지문이 다름)·409 `store_owned_elsewhere`(다른 클러스터가 쓰는 저장소)를 곧바로 준다. 같은 풀의
  저장소·같은 버킷/접두사를 두 번 만들면 409 `store_target_in_use`다.
- **풀 안 저장소.** 풀은 `backups`가 켜진 dir·NFS 풀이어야 한다. 저장소가 든 풀은 지우기·`backups` 끄기·`shared` 바꾸기가
  409 `pool_in_use`다. **공유가 아닌 dir 풀의 저장소는 초기화한 노드에만 있다**(`status.node`) — 그 노드의 VM만 거기로 백업하고
  (다른 노드면 409 `store_not_on_node`), 그 노드를 잃으면 저장소도 잃는다. 여러 노드가 쓰려면 NFS 풀이나 S3를 쓴다.
- **일정.** GC는 기본 매일 05:00 UTC(`--gc-at`·`--gc-days`), 예약 검증은 `--verify-at`을 줄 때만 켜진다(`--verify-days`,
  `--reverify-days N` 기본 30, `--verify-mode full|metadata`, `--verify-new`). 웹 저장소 작성기는 GC 매일 05:00, 검증 일요일 06:00을
  기본으로 채운다. 리더의 백업 작업 스케줄러가 시각이 되면 Task를 만든다(놓친 실행은 한 번).
- **지우기.** 저장소 리소스를 지워도 **저장소 안 데이터는 그대로다**(버킷·디렉터리를 지우는 API는 없다). 그 저장소의 백업을
  먼저 모두 지워야 한다. 데이터까지 지우려면 리소스를 지운 뒤 손으로: 로컬은 `rm -rf {풀 루트}/store/{저장소 id}`(id는
  `backup-store get`의 `status.store_id`), S3는 `aws s3 rm --recursive s3://<버킷>/<접두사>/`.
- **노드마다 닿음.** 노드마다 60초에 한 번 쓸 수 있는 저장소의 `store.json`을 읽어 닿는지 `NodeStatus.backup_stores`에 적는다
  (바뀔 때만). `backup-store check`(API `POST …/actions/check` — 늘 200 `{ok, checked_here, error?, nodes}`)와 웹 서랍의 "연결
  확인"이 그것을 보인다. 온라인 노드 가운데 하나라도 닿지 않으면 경보 `backup_store_unavailable`이 참이다.
- **웹.** 보호 › 백업 › **백업 저장소** 항목(`/backup-stores`): 목록, 만들기 작성기 서랍([백엔드] → [저장 위치](여유 큰 백업 풀 자동, 없으면 창 안 백업 풀 빠른 카드)·[이름]·[암호화]·[백업 잠금]·[정리]·[검증] 패널 → 만들기 → 새 키면 같은 서랍에 복구 키, 줄 ⋯ "비슷하게 만들기" — S3 비밀은 비움), 서랍(설정,
  키 카드, 노드별 닿음, GC·검증 지금, 읽기 전용이면 scan·넘겨받기). [웹 화면](web-ui.md#백업-저장소-화면).

**저장소 안 모습.** 만들기 뒤 바뀌지 않는 `store.json`, 주인 표식 `owner.json`, 감싼 키 `keys/<지문>.json`(escrow를 쓸 때),
청크 `chunks/<id 앞 4자>/<id>`, 백업마다 `snapshots/<VM id>/<백업 id>/`(매니페스트 `index.json`, 디스크 인덱스
`disk{i}.fidx`, VM 설정 블롭 `config`, `vars.fd`·`tpm2-00.permall` 블롭), GC 기준 시각 표식 `gc/`, 검증이 옆으로 옮긴 깨진 청크
`bad/`. 청크는 lz4로 압축하고(줄지 않으면 그대로) 암호화 저장소면 암호화한다. 이 형식은 Orbivisor 고유라 **Orbivisor 없이
qcow2처럼 열 도구는 없다** — 꺼내려면 어느 Orbivisor 클러스터에서든 읽기 전용으로 붙여 복원한다(아래 "S3로 DR").

### 저장소로 백업과 복원

```bash
orbivisorctl backup create web --store offsite                  # 이름은 풀 백업과 같은 규칙
orbivisorctl backup create web --store offsite --incremental    # 할 수 있으면 바뀐 청크만 읽는다
# backup web-20261123-030000 of vm web created (incremental): new 14.0MiB of 40.0GiB
orbivisorctl backup list --vm web
# NAME                 VM   TARGET         PHASE  CREATED               SIZE     TYPE  ORIGIN  REPLICAS  VERIFIED
# web-20261122-030000  web  store:offsite  ready  2026-11-22 03:00 UTC  6.1GiB   full  -       -         ok
# web-20261123-030000  web  store:offsite  ready  2026-11-23 03:00 UTC  14.0MiB  incr  -       -         never
orbivisorctl backup restore web-20261122-030000 --name web2 --pool local   # 보통 복원(꺼진 새 VM)
orbivisorctl backup delete web-20261122-030000                  # 순서 제약 없음 — 청크는 다음 GC가 거둔다
orbivisorctl backup-job create nightly --store offsite --all --at 03:00 --keep-daily 14 --full-every 6
```

웹은 VM 상세 "백업" 탭과 보호 › 백업의 "지금 백업"에서 대상(백업 풀 | 저장소)을 고른다. API는 `POST /api/v1/vms/{key}/backups`에
`{"store": …}`(`pool`과 둘 중 하나).

- **실행 중인 VM은 fleecing으로 읽는다.** 디스크 스냅샷을 찍지 않는다: 게스트를 잠깐 멈춘 사이 디스크 위에 copy-before-write
  필터를 끼워 그 시점의 내용을 VM 상태 디렉터리의 성긴 파일(`fleece-{i}.img`)에 붙잡고, QEMU가 유닉스 소켓 NBD로 시점 내용을
  내보내면 orbivisord가 4 MiB씩 읽어 해시·압축·암호화해 올린다. 백업하는 동안 게스트가 덮어쓴 블록의 옛 내용만 fleece 파일에
  쌓이고, 백업이 끝나면 지운다. 그래서 **모든 풀(dir·NFS qcow2, LVM-thin·ZFS·RBD, 공유 LVM)에서 실행 중 백업이 된다** — 풀
  백업의 409 `vm_running`·`snapshot_unsupported`가 저장소 백업에는 없고, 블록 풀 VM도 멈추지 않으며 qcow2에 임시 스냅샷 태그가
  남지 않는다.
- **fleece 공간.** 시작 전 VM 상태 디렉터리의 파일시스템에 `max([backup] fleece_reserve_min_mib(기본 2048), 디스크 크기 합의
  10%)`가 비어 있어야 하고(아니면 백업이 곧바로 실패), 백업하는 동안 1초마다 남은 공간이 `fleece_min_free_mib`(기본 1024)
  아래로 내려가면 내보내기와 fleecing을 떼고 백업을 실패시킨다. fleece가 차도 **게스트 쓰기는 실패하지 않는다**(QEMU가 시점
  내보내기를 깨뜨리고 그 뒤 읽기만 실패 — 계획 68 탐침). RHEL 계열의 `qemu-kvm`에서는 fleece가 차면 VM이 잠깐 멈추고, 지킴이가
  1초 안에 fleecing을 떼고 이어서 실행한다(게스트는 멈춘 쓰기를 다시 하므로 오류를 보지 않는다). 쓰기가 아주 많은 VM은 상태 디렉터리(`{data_dir}`)를 넉넉한 곳에 둔다.
- **꺼진 VM은 `qemu-nbd`로 디스크 전체를 읽는다**(`qemu-img` 옆의 `qemu-nbd` — Debian `qemu-utils`, macOS Homebrew `qemu`). 읽는
  시간만 들고 공간·전송은 바뀐 청크만이다(나머지는 "있음 확인"으로 건너뜀). qcow2 디스크에는 끝에 비트맵을 둬 다음 실행 중
  백업이 증분이 된다.
- **증분(`incremental`).** 풀 백업과 같은 비트맵 규칙으로 같은 VM·같은 저장소의 마지막 백업을 **base**로 골라
  (`status.base`), QEMU dirty bitmap이 바뀌었다고 알린 청크만 읽고 나머지는 base 인덱스의 id를 옮긴다. 결과 인덱스는 늘 완전하다.
  할 수 없으면 전체를 읽고 `status.full_reason`에 까닭을 적는다(풀 백업의 까닭들에 더해 `a chunk of the base backup failed
  verification` — base의 청크가 검증에서 깨졌으면 다음은 전체 읽기). 백업 작업의 `full_every N`은 base를 따라 연속으로 비트맵으로
  읽은 수가 N이면 다음을 전체 읽기로 한다(Veeam의 active full처럼 비트맵을 씻을 뿐 공간은 늘지 않는다). 목록의 `TYPE`은 base가
  있으면 `incr`이지만 혼자 복원된다. VM의 비트맵은 마지막 백업 것 하나만 남으므로 한 VM을 두 작업(다른 저장소나 풀)이 번갈아
  백업하면 서로의 비트맵을 지워 둘 다 늘 전체 읽기다 — 한 VM의 증분 백업은 작업 하나로 하고 다른 곳에는 `copy_to`·복제로 보낸다.
- **크기.** `status.store_stats`에 논리 크기(`logical_bytes`), 읽은 바이트(`read_bytes`), 새 청크 수(`new_chunks`)와 새로 쓴
  바이트(`new_bytes` — 목록의 `SIZE`), 이미 있던 청크(`reused_chunks`), 0 청크(`zero_chunks`)가 있다. 웹 백업 표는 "새 데이터 / 논리"를 보인다. 저장소 전체의 쓴
  공간·dedup 배율은 GC가 잰다(`backup-store list`의 `STORED`·`DEDUP`).
- **커밋.** 청크 → 블롭 → 인덱스 → 매니페스트 차례로 쓰고 매니페스트가 있어야 백업이 완전하다(`ready`). 실패하면 그 백업의
  객체를 지우고 `failed`다(올린 청크는 다음 GC가 거둔다).
- **복원.** 풀 백업과 같다(늘 새 VM, 백업 때의 스펙·UEFI 변수·TPM 상태). orbivisord가 백업을 노드 안 NBD로 내보내고 `qemu-img
  convert`가 대상 풀의 새 볼륨에 쓴다(0 청크는 쓰지 않는다). 복원 노드는 저장소와 대상 풀을 함께 쓸 수 있는 온라인 노드다(`--node`가
  그렇지 않으면 409 `store_not_on_node`, 저장소가 `ready`가 아니면 409 `store_not_ready`). 백업 노드를 잃어도 S3·NFS 저장소의 백업은
  다른 노드가 복원한다.
- **지우기.** 체인이 없으므로 **아무 백업이나 지운다**. 만드는 중인 백업의 base만 409 `backup_in_use`다. 읽기 전용 저장소의
  백업은 409 `store_read_only`(`--force`는 리소스만 지운다), 저장소 리소스가 없어졌으면 리소스만 지운다.
- **백업 작업.** `--store S`로 만들고, `backup-job set J --store S`로 풀 작업을 저장소로 바꾼다(그 뒤의 백업만 — 그 작업의 풀
  백업은 보존 규칙대로 줄어든다, 몰래 옮기거나 지우지 않는다). `backup-job list`의 `POOL` 칸은 저장소 작업이면 `-`다(`backup-job
  get`의 `spec.store`).
- **설정**(`[backup]`): `fleece_reserve_min_mib = 2048`, `fleece_min_free_mib = 1024`, `serve_cache_mib = 256`(복원·라이브 복원이
  쓰는 풀린 청크 캐시, 8~1048576).

### 암호화와 복구 키

암호화는 만들 때만 고른다(나중에 켜거나 끄거나 키를 바꾸지 못한다). 노드가 청크를 올리기 전에 암호화하므로 저장소(S3 업체,
NFS 관리자, 훔친 백업 디스크)는 내용을 보지 못한다.

- **키.** 저장소마다 무작위 주 키(32바이트)에서 HKDF로 데이터 키(AES-256-GCM)·청크 id 키·nonce 키·매니페스트 인증 키를 나눈다.
  청크 id는 평문 해시가 아니라 HMAC이라 "알려진 파일의 해시"로 내용을 맞혀 볼 수 없고, nonce는 청크 id에서 정해져(결정적) 같은
  청크는 같은 바이트다 — 중복 제거가 그대로 되고 키 하나에 쓸 수 있는 청크 수에 실용 한계가 없다. 매니페스트는 HMAC으로 인증해
  고친 매니페스트를 거절한다. 키 **지문**(`3f:9a:…`, 키를 알려 주지 않음)은 리소스·`store.json`에 평문으로 있다.
- **키는 클러스터(Raft)에 있다**(원격 토큰·S3 비밀 키와 같은 자리). API 응답·watch·감사 로그·로그에서 뺀다. 노드는 어차피 VM의
  평문을 가지므로 위협 모델은 저장소 쪽이다.
- **복구 키(종이 키).** 새 키로 만들면 응답에 한 번 `OPK1-…`(73자, 네 자씩 묶음, 체크섬 포함)를 준다. CLI는 찍은 뒤 경고하고, 웹
  저장소 작성기는 글·QR·복사·인쇄 창을 보이고 "보관했습니다"를 누르기 전에는 닫히지 않는다. 다시 보기는 루트 `cluster.admin`의
  `orbivisorctl backup-store key export S`(API `POST …/key/export`, 감사에 남음).
- **저장소 안 escrow(선택).** `--escrow-passphrase-file F`(만들 때) 또는 `backup-store key escrow S --passphrase-file F`(나중에,
  `cluster.admin`, 8자 이상)는 주 키를 암호 문구로 감싸(argon2id) 저장소의 `keys/<지문>.json`에 둔다. 암호 문구는 어디에도
  저장하지 않는다. 클러스터를 통째로 잃어도 **저장소와 암호 문구만으로** 다른 클러스터가 연다.
- **가져오기.** 이미 있는 암호화 저장소를 붙일 때는 `--recovery-key-file F` 또는 `--escrow-unlock-file F`(escrow 암호 문구)로
  키를 준다. 지문이 다르면 400 `store_key_mismatch`.

> **키를 잃으면 백업을 되살릴 길이 없다.** 클러스터가 살아 있는 동안은 키가 Raft에 있지만, 클러스터를 잃는 날(DR)에는 복구 키나
> escrow 암호 문구가 유일한 열쇠다. 복구 키를 인쇄해 클러스터 밖(금고, 비밀번호 관리자)에 두고, escrow를 쓰면 암호 문구도 따로 둔다.

**암호화 저장소에서 평문으로 남는 것.**

| 저장소를 가진 사람이 볼 수 있는 것 | 볼 수 없는 것 |
|---|---|
| `store.json`(형식·청크 크기·키 지문), `owner.json`(주인 클러스터 이름·CA 지문·하트비트) | 청크 내용(디스크 데이터) |
| 스냅샷 경로(VM id·백업 id), 매니페스트의 시각·디스크 수·가상 크기·청크 수·0 청크 수 | VM 이름·스펙·cloud-init user-data(`config` 블롭) |
| 인덱스(키가 든 청크 id의 차례 — 디스크 안 어느 청크끼리 같은지) | UEFI 변수(`vars.fd`), TPM 상태 |
| 청크 객체 크기(압축률의 힌트), 객체를 쓴 시각, 같은 저장소 안 같은 청크라는 사실 | 다른 키 저장소의 청크와 같은지 |

평문 저장소도 VM 이름이 경로에 들어가지 않는다(id만). TPM 상태가 평문 파일로 남는 풀 백업(`tpm2-00.permall`)보다 나아진 점이다.

### S3 호환 저장소

- **끝점.** `--s3-endpoint https://host[:port]`(경로·질의 없이), `--bucket`, `--prefix`(버킷 안 자리, 한 버킷에 여러 저장소),
  `--region`(기본 `us-east-1`), `--path-style`(경로 방식 `https://host/버킷/…` — 대개 MinIO·SeaweedFS·Ceph RGW; 없으면 가상 호스트
  `버킷.host`), `--ca-file`(사설 CA PEM — 없으면 시스템 루트), `--max-streams N`(동시 요청, 기본 8, 1~64).
  `--insecure-http`는 시험용이다(자격 증명과 데이터가 평문으로 오간다 — 웹 저장소 작성기는 `https://`만 받는다).
- **자격 증명.** `--access-key-id`와 비밀 키 파일(`--secret-key-file` — 명령줄·환경에 비밀을 두지 않는다). 바꾸기는
  `backup-store set S --access-key-id … --secret-key-file …`, CA는 `--ca-file`·`--no-ca`. 버킷은 미리 만든다. 필요한 권한은
  그 접두사에 대한 `s3:PutObject`·`GetObject`·`DeleteObject`와 버킷의 `s3:ListBucket`(`HeadObject`·`CopyObject`는 그 안에 든다).
- **요구 사항.** 읽은-뒤-쓰기 강한 일관성(AWS S3, MinIO, SeaweedFS, Ceph RGW, Wasabi는 그렇다). 없을 때만 쓰기는
  `If-None-Match: *`를 쓰고, 모르는 구현이면 쓴 뒤 다시 읽어 견준다. 서명은 SigV4(직접 구현 — AWS 공개 벡터로 시험).
- **다시 하기.** 5xx·429·연결 끊김·시간 넘김(요청 120초)은 지수 대기로 60초 동안 다시 한다. 인증서 검증 실패와 4xx는 곧바로
  실패한다(403은 자격 증명이나 버킷 정책). 그래서 짧은 S3 장애 동안 백업·복원은 멈췄다 이어 간다.
- **비용 메모.** 새 청크마다 `HEAD` + `PUT`, GC는 청크 1000개마다 `LIST` 하나와 지울 청크마다 `DELETE`(하나씩, 병렬), 검증 `full`은
  모든 청크를 `GET`(내보내기 요금) — `metadata`는 `HEAD`만이다.
- **확인한 구현.** GitHub CI의 `backup-s3` 작업은 **SeaweedFS**(S3 게이트웨이)로 HTTP·사설 CA HTTPS를 시험한다(MinIO는 2025년
  가을부터 이미지·바이너리를 내지 않는다). AWS·Wasabi·Ceph RGW는 CI가 아니다 — 쓰기 전에 손으로 확인한다: 저장소를 만들고
  `backup-store check`가 모든 노드에서 ok인지, 작은 VM을 백업 → `backup verify --wait` → 복원 → `backup-store gc --wait`가 되는지.

### 검증

```bash
orbivisorctl backup verify web-20261123-030000 --wait     # 백업 하나를 지금
# backup web-20261123-030000 verified: ok
orbivisorctl backup-store verify offsite --wait           # 일정의 규칙대로 고른 백업(오래 검증하지 않은 것부터)
orbivisorctl backup-store verify offsite --backup a --backup b
```

- **무엇을 보나.** 매니페스트 인증(암호화 저장소)·`config` 블롭·인덱스 해시·디스크 수와 크기, 그리고 `full`이면 모든 청크를 읽어
  AEAD 태그·압축 풀기·id 다시 계산(한 실행에서 같은 청크는 한 번), `metadata`면 청크가 있고 크기가 맞는지만(`HEAD`).
- **깨진 청크.** 지우지 않고 `bad/<id>.<시각>`으로 옮긴다. 그 청크를 가리키는 모든 백업이 `status.verify.state = failed`이고 경보
  `backup_verify_failed`가 참이다. 다음 백업이 같은 내용을 만나면 청크가 없다고 보고 다시 올려 **스스로 낫는다**(base의 청크가
  깨졌으면 다음 백업은 전체 읽기). 나은 뒤 다시 검증하면 `ok`가 되고 경보가 풀린다. 읽기 전용 저장소는 옮기지 않고 결과만 적는다.
- **기록.** 백업마다 `status.verify {at, state, bad_chunks, error}`(목록 `VERIFIED` — `ok`·`failed`·`never`, 웹 "검증" 배지), 저장소
  `last_verify`·`bad_chunks`. 저장소에 닿지 못하면 Task가 실패하고 `last_verify.error`.
- **일정.** 예약 검증은 `reverify_days`(기본 30)보다 오래전에 검증한 백업을 고른다. 예약 검증을 켜지 않은 저장소에서 "지금 검증"하면 30일을 쓴다. `verify_new`면 새 백업이 `ready`가 되자마자
  하나의 Task로 검증한다.
- **풀 백업은 검증하지 않는다**(`backup verify`가 400 — 저장소로 옮긴 뒤 검증한다).

### 가비지 수집(GC)과 보존

```bash
orbivisorctl backup-store gc offsite --wait
# GC of backup store offsite done
orbivisorctl backup-store get offsite | jq '.status.last_gc, .status.usage'
```

- **표시·쓸기.** GC(`backup-store-gc` Task)는 저장소 시계로 기준 시각 T0를 잡고, 모든 인덱스가 가리키는 청크를 표시하고, 시작 때
  돌던 백업이 끝나기를 기다린 뒤, 짧은 쓰기 잠금 안에서 늦게 끝난 백업까지 표시하고, 표시되지 않았고 T0 − 5분보다 오래된 청크를
  지운다. 백업과 **동시에** 돈다 — 백업의 커밋 구간과 쓸기만 서로 기다리고, 쓸기 뒤에 커밋하는 백업은 건너뛴 청크가 아직 있는지 다시
  보고 없으면 다시 올린다. (이 규칙은 백업·GC 걸음을 무작위로 섞는 모형 시험과, CI에서 백업 다섯과 GC 셋을 함께 돌린 뒤 모든 백업의
  검증으로 확인했다.)
- **결과.** `last_gc`(시각, 지운 청크·바이트 `removed_chunks`·`removed_bytes`, 젊어서 남긴 청크 `kept_young`, 오류)와 `usage`(스냅샷 수,
  청크 수, 논리 바이트, 저장 바이트 — `DEDUP` = 논리 ÷ 저장). 표시 집합은 Bloom 필터라 1% 안팎의 쓰레기가 다음 GC까지 남을 수 있다(지우면 안 되는 것을 지우는 쪽으로는
  틀리지 않는다).
- **기다림 한도.** 시작 때 돌던 백업을 24시간까지 기다리고, 넘으면 아무것도 지우지 않고 실패한다. 같은 저장소의 GC·검증은 한
  노드 안에서는 차례로 돌지만 다른 노드에서는 함께 돌 수 있다(GC는 가리키지 않는 청크만, 검증은 가리키는 청크만 건드려 서로 엇갈리지
  않는다). 읽기 전용 저장소와 넘겨받힌 저장소(주인 표식이 이 클러스터가 아님 — 저장소를 `failed`, "store was taken over by cluster
  X")에서는 돌지 않는다.
- **보존.** 백업 작업의 보존 규칙은 VM과 **대상(풀·저장소)마다** 따로 고른다. 저장소 백업은 체인이 없으므로 조상 보호 없이 규칙대로
  지운다(풀 백업은 지금처럼 조상 보호). 지운 백업의 공간은 다음 GC가 거둔다.

### 라이브 복원

```bash
orbivisorctl backup restore web-20261123-030000 --name web-dr --pool local --live   # 곧바로 켠다
orbivisorctl vm live-restore status web-dr
# vm web-dr: copying 37% (14.8GiB of 40.0GiB)
orbivisorctl backup restore web-20261123-030000 --name web-dr --pool local --live --wait   # 갈아탈 때까지 기다림
orbivisorctl vm live-restore cancel web-dr --discard     # VM·새 디스크·게스트가 쓴 것을 버린다
```

라이브 복원은 디스크를 다 옮기기 전에 새 VM을 켠다. 디스크마다 노드 로컬 오버레이(qcow2) 아래에 백업을 NBD로 두고(저장소 백업은
`orbivisord backup-serve` 헬퍼, Linux systemd면 `orbivisor-bkserve-<id>` scope라 orbivisord가 다시 떠도 산다), QEMU의 `blockdev-mirror`
(`write-blocking`)가 뒤에서 대상 풀의 새 볼륨으로 옮긴다. 게스트가 아직 옮기지 않은 블록을 읽으면 그 청크를 저장소에서 곧바로
읽는다. 다 옮기면 대상 볼륨으로 갈아타고(`job-complete`) 오버레이·헬퍼를 걷는다 — 그 뒤 VM은 보통 VM과 같다(스냅샷·마이그레이션·
백업·HA).

- **단계**(`status.live_restore.phase`, 웹 VM 머리의 띠): `starting`(볼륨·헬퍼·오버레이·켜기) → `copying`(진행
  `done_bytes`/`total_bytes`, 30초마다) → `pivoting` → 끝. `paused`는 백업을 읽지 못해 VM이 멈춘 것(헬퍼·저장소가 돌아오면 Task가
  `cont`), `stopped`는 강제 정지(`vm start`가 이어 감), `failed`는 Task가 실패한 것(취소하거나 새 Task로 이음).
- **API.** `POST /api/v1/backups/{key}/restore`에 `"live": true`(202 Task `backup-live-restore`). 보통 복원의 권한에 더해 새 VM 폴더의
  `vm.power`가 필요하다. 웹은 복원 대화상자의 "라이브 복원(즉시 시작)" 스위치. 노드는 서버가 저장소와 대상 풀에 닿는 노드로 고른다.
- **끝날 때까지 막히는 것.** 마이그레이션·스냅샷·백업·디스크 핫플러그·볼륨 크기 바꾸기·템플릿으로 바꾸기·노드 사이 복제·`vm stop`·
  지우기·PATCH의 디스크·노드 바꾸기는 **409** `vm_restoring`("wait for the live restore or cancel it")이다. 강제 정지와 CPU·메모리·NIC
  핫플러그는 된다. HA 관리자는 라이브 복원 VM을 되살리지·옮기지 않는다.
- **죽거나 끊기면.** Task는 이어 가는 Task다(시간 제한 없음, orbivisord가 다시 떠도 이어 감):

  | 무엇이 | 일어나는 일 |
  |---|---|
  | orbivisord가 다시 뜸 | 헬퍼·QEMU·mirror는 그대로 돌고 새 orbivisord가 Task를 잇는다 |
  | 헬퍼가 죽음 | QEMU가 NBD 요청을 붙잡고(`reconnect-delay` 300초) Task가 같은 소켓으로 헬퍼를 다시 띄운다 — 게스트는 몇 초 멈칫할 뿐 |
  | 저장소가 끊김 | 헬퍼가 60초 다시 한 뒤 읽기 오류 → VM `paused` → 돌아오면 Task가 `cont` |
  | QEMU가 죽음 | 같은 오버레이·헬퍼로 다시 켜고 mirror를 처음부터(재시작 정책과 관계없이) |
  | 노드가 죽음 | 오버레이가 그 노드에 있어 HA로 되살리지 않는다. 노드가 돌아오면 이어 간다. 노드를 영영 잃으면 취소하고 다시 복원한다(그사이 게스트가 쓴 것은 잃음) |

- **취소.** `vm live-restore cancel VM --discard`(API `POST /vms/{key}/live-restore/cancel {"discard": true}`, 새 VM의 `vm.delete`)는
  VM을 끄고 VM·대상 볼륨·오버레이·헬퍼를 남김없이 지운다. `discard` 없이는 400, 라이브 복원 중이 아니면 409 `vm_not_restoring`.
- **옛 풀 백업도** 라이브 복원한다(헬퍼 없이 QEMU가 qcow2 체인을 곧바로 읽는다 — 공유가 아닌 풀은 그 노드에서만).
- **자리.** 오버레이는 VM 상태 디렉터리의 `lr-disk{i}.qcow2`(게스트가 쓴 블록만 — 그만큼 공간이 든다), 헬퍼 소켓·로그는
  `{data_dir}/backup-run/`.

### 옛 백업 옮기기와 저장소 사이 복사

```bash
orbivisorctl backup convert web-20261105-030000 --store local     # 옛 풀 백업(증분이면 체인째 읽음) → 새 저장소 백업 web-20261105-030000-st
orbivisorctl backup convert --all-in-pool bk --store local         # 풀의 ready 백업을 만든 차례로 하나씩(옮긴 것은 건너뜀)
orbivisorctl backup copy web-20261123-030000 --store offsite --wait   # 다른 저장소로(대상에 없는 청크만) → web-20261123-030000-offsite
orbivisorctl backup-job create nightly --store local --all --at 03:00 --keep-daily 7 \
  --copy-to offsite --copy-keep-daily 30 --copy-keep-monthly 12  # 빠른 로컬 7일 + S3 사본 30일·12달
orbivisorctl backup-job set nightly --no-copy                      # 사본 보내기 끔(만든 사본은 남는다)
```

- **옮기기**(`backup-convert` Task)는 원본을 지우지 않는다(확인한 뒤 손으로 지운다). 새 백업의 VM·스펙·작업·레이블·만든 시각은
  원본 그대로이고 `spec.source = {backup, kind: convert}`다. 원본 파일이 있는 노드가 저장소를 써야 하고(409 `store_not_on_node`),
  같은 원본을 같은 저장소로 두 번은 409 `backup_exists`. 웹은 백업 표 동작 "저장소로 이동".
- **복사**(`backup-copy` Task)는 원본을 노드 안 NBD로 내보내 대상 저장소에 백업처럼 쓴다: 대상에 있는 청크는 올리지 않고, 키가
  다르면 대상 키로 다시 암호화한다. 이름 `{원본}-{저장소}`, `spec.source = {backup, kind: copy}`. 작업의 `copy_to`는 작업
  저장소의 `ready` 백업 가운데 사본이 없는 것을 스케줄러가 줄 세우고(`[backup] max_concurrent` 안, 실패한 복사는 실행마다 한 번
  다시), 사본은 `copy_to.keep`(없으면 작업의 보존)으로 사본 저장소 안에서 따로 고른다. 웹은 백업 표 "저장소로 복사"와 작업 폼의
  "다른 저장소로 복사".

### 저장소 백업의 원격 복제

저장소 백업도 [원격 복제(DR)](#원격-복제dr)로 원격 클러스터에 보낸다. 대상 자리에 원격의 **백업 저장소 이름**을 준다
(`orbivisorctl backup replicate B --remote dr --pool <dr의 저장소>`, 작업 `--replicate dr/<dr의 저장소>`). 보내는 쪽은 인덱스의 청크
id를 4096개씩 물어 **원격에 없는 청크만** 보낸다 — 체인이 없어도 증분 복제가 저절로 된다. 받는 쪽은 청크를 자기 키로 풀어 id를
맞춰 본 뒤 쓰므로 **두 저장소가 같은 키(지문)이거나 둘 다 평문**이어야 한다(dr 저장소를 prod 저장소의 복구 키로 만든다 — 웹의 복제
대화상자·작업 폼은 키가 다른 원격 저장소를 "(다른 키)"로 보이고 고르지 못하게 한다). 원격의 모든
노드에 `backup-store`가 있어야 한다. 지우기 전파·사본 상태(`REPLICAS`)는 풀 백업과 같다.

### S3로 DR — 읽기 전용 붙이기와 넘겨받기

원격 복제 없이도, 주 클러스터(prod)가 쓰는 S3 저장소를 DR 클러스터(dr)가 **읽기 전용으로 붙여** 복원할 수 있다. prod를 통째로
잃어도 S3와 키(복구 키 또는 escrow 암호 문구)만 있으면 된다.

```bash
# dr에서: 같은 버킷·접두사를 읽기 전용으로, escrow 암호 문구로 키를 연다
orbivisorctl backup-store create prod-s3 --read-only --s3-endpoint https://s3.eu-central-1.amazonaws.com \
  --region eu-central-1 --bucket acme-backup --prefix orbivisor --access-key-id AKIA… --secret-key-file /root/s3-secret \
  --escrow-unlock-file /root/escrow-pass
orbivisorctl backup-store scan prod-s3 --wait        # 저장소의 백업을 dr의 백업 리소스로(다시 하면 새것만)
orbivisorctl backup list                             # ORIGIN이 prod/…인 백업
orbivisorctl backup restore <백업> --name web --pool local --live   # 곧바로 켠다
# prod를 영영 잃었으면 저장소의 주인이 된다(옛 주인의 하트비트가 24시간보다 오래됐을 때, 아니면 --force)
orbivisorctl backup-store take-over prod-s3
```

- **주인 표식.** 저장소를 만든 클러스터가 `owner.json`(클러스터 이름·CA 지문·하트비트)을 쓴다. 다른 클러스터가 같은 자리를 쓰기
  모드로 만들면 409 `store_owned_elsewhere`다. 한 저장소에 두 클러스터가 쓰면 GC가 서로의 진행 중 백업을 보지 못하므로 막는다.
- **읽기 전용 저장소**에서는 복원·라이브 복원·검증(옮기지 않음)·scan이 되고, 백업·지우기·GC는 409 `store_read_only`다. 풀 안 저장소를
  읽기 전용으로 붙이려면 디렉터리 이름을 알아야 하므로 `--store-id <id>`를 준다.
- **scan**(`backup-store-scan` Task)은 저장소의 매니페스트마다 `ready` 백업 리소스를 만든다: 리소스 id = 저장소의 백업 id, 이름
  `{VM 이름}-{만든 시각}`, 루트 폴더, `spec.origin`은 `owner.json`의 클러스터·CA 지문. 저장소에서 사라진 백업은 `failed`("snapshot is
  gone from the store")로 표시만 한다.
- **소유권 가져오기**(`cluster.admin`, API `POST …/actions/take-over`)는 Task 없이 곧바로 주인 표식을 이 클러스터로 바꾸고 `read_only`를 끈다.
  옛 주인의 하트비트(리더가 한 시간마다, GC도 끝날 때 — 아직 주인일 때만 씀)가 24시간 안이면 `--force` 없이는 409
  `store_owned_elsewhere`다. 옛 주인이 살아 있으면 다음 GC(시작할 때, 쓸기 잠금을 쥔 뒤, 쓸기를 마친 뒤 — 돌고 있던 GC도)에서 표식이
  바뀐 것을 보고 그 저장소를 `failed`("store was taken over by cluster X")로 멈춘다. GC는 넘겨받은 표식을 덮어쓰지 않는다.
- **DR 시험.** 계획 68의 GitHub `backup-s3` 작업은 두 클러스터로 이 차례(prod 암호화 저장소·escrow → dr 읽기 전용 붙이기·scan·라이브
  복원이 원본과 같음 → 읽기 전용 백업 거절 → 넘겨받기 거절 뒤 `--force` → prod GC가 "taken over"로 멈춤)를 돈다.

### 권한·할당량·경보

| 일 | 필요한 것 |
|---|---|
| 저장소 보기(비밀 뺀 보기) | 루트 `system.read` |
| 저장소 만들기·바꾸기·지우기, GC·검증 지금, 연결 확인, scan | 루트 `storage.config` |
| 키 내보내기·escrow 쓰기, 넘겨받기 | 루트 `cluster.admin` |
| 저장소로 백업 | VM `backup.create`(+ 할당량 `backup_bytes`) — 풀처럼 저장소 자체 권한은 보지 않는다 |
| 백업 검증·옮기기·복사 | 백업 `backup.create` |
| 복원 / 라이브 복원 | 지금 복원 그대로 / + 새 VM 폴더 `vm.power` |
| 라이브 복원 취소 | 새 VM `vm.delete` |
| 백업 작업의 `store`·`copy_to` | 루트 `backup.job` |
| 시점 되돌리기(계획 78) | 루트 `storage.config` |
| 백업 손 잠금·오탐 표시(계획 78), 랜섬웨어 인시던트의 VM 격리·해제·종료(계획 203) | 루트 `backup.lock` — 내장 admin만(operator에 없음, 폴더로 물려받지 않음) |

웹은 저장소 목록(루트 `system.read`)을 읽을 수 있을 때만 저장소를 대상으로 보인다. 그래서 폴더에서만 `backup.create`를 가진 운영자는
웹의 "지금 백업"·옮기기·복사에서 백업 풀만 고르게 된다(서버는 저장소도 받는다) — 그런 운영자는 `orbivisorctl backup create --store`나
저장소를 정한 백업 작업을 쓴다.

- **할당량 `backup_bytes`**(`orbivisorctl folder quota set /teamA --backup-bytes 2T`, 웹 폴더 할당량 "백업(GiB)"): VM 폴더 하위 트리 VM들의
  백업이 차지한다고 보는 바이트 — 저장소 백업은 **그 백업이 처음 쓴 바이트**(`new_bytes`), 풀 백업은 파일 크기 합. 중복 제거된 고유
  공간과 다르고(지우면 줄어듦), 미리 알 수 없어 **만들 때 이미 넘었으면** 409 `quota_exceeded`다(진행 중인 백업 하나는 넘길 수 있다).
  VM을 옮기면 백업 몫도 따라가고, 지운 VM의 백업은 백업 때의 폴더 몫이다.
- **경보**(리더가 평가, 노드·VM 거르기 없음): `backup_verify_failed`(백업마다 — 다시 검증해 ok이거나 지우면 풀림),
  `backup_store_unavailable`(저장소마다 — 온라인 노드 하나라도 닿지 않으면, 상세에 노드와 까닭), `backup_suspicious`(계획 78 —
  [의심 백업 탐지](#의심-백업-탐지)).
  `orbivisorctl alert rule create bk-verify --condition backup_verify_failed --target ops-mail`, 웹 경보 규칙의 "백업 저장소" 묶음.
- **감사.** `backup-store create offsite (s3 https://…/acme-backup/orbivisor, encrypted 3f:9a:…)`, `key export`, `take-over … (from prod)`,
  `backup create web → store offsite`, `backup restore … (live)`, `vm live-restore cancel … (discard)` 따위 — 비밀은 남기지 않는다.

### PBS·Veeam과 견주기

| | Orbivisor 백업 저장소 | Proxmox Backup Server | Veeam |
|---|---|---|---|
| 중복 제거 | 고정 4 MiB 청크, 클러스터의 모든 VM 사이 | 같은 방식(VM 이미지 고정 4 MiB) | 작업·저장소 단위 블록 dedup |
| 증분 | dirty bitmap, 백업마다 완전한 인덱스(체인 없음) | 같음 | 체인(forever forward·synthetic full) |
| 암호화 | 노드에서 AES-256-GCM, 복구 키 + 저장소 안 escrow | 클라이언트 AES-256-GCM, 키 파일 + 종이 키 | 작업 암호(+ Enterprise Manager 복구) |
| 저장 자리 | 백업 풀(dir·NFS)·S3 호환 직접 | 데이터스토어(로컬 디스크), S3는 근래 기술 미리보기 | 저장소·SOBR 용량 계층(S3) |
| 검증 | 예약·새 백업 검증, 깨진 청크 격리·스스로 낫기, 부팅·앱 검증([요청할 때](#깨끗한-복구-지점-찾기와-복구-시험), [예약과 서명한 보고서](#정기-복구-테스트와-서명한-보고서)) | 예약 검증 | SureBackup(부팅 검증), 상태 검사 |
| 라이브 복원 | 모든 풀, 이어 가는 Task(헬퍼·데몬·QEMU 죽음) | 있음 | Instant Recovery |
| 따로 둘 서버 | 없음(클러스터 노드가 함) | PBS 서버 | 백업 서버·프록시·저장소 |
| 없는 것 | 화면 갈무리, 테이프(불변 백업은 계획 78 — [랜섬웨어 대비](#랜섬웨어-대비)) | — | — |

PBS·Veeam 칸은 공개 문서의 일반적인 값이고 이 저장소에서 확인한 것이 아니다.

### 한계와 계획 68이 아직 하지 않는 것

- **불변 백업 없음**(S3 Object Lock·`chattr +i`) — 계획 78이 백업 잠금·S3 객체 잠금 확인·시점 되돌리기를 더했다:
  [랜섬웨어 대비](#랜섬웨어-대비).
- **키를 바꾸지 못하고**(새 키 저장소로 `backup copy`), 외부 KMS·HSM·백업마다 다른 키·복구 키 여럿이 없다. 저장소의 암호화를
  나중에 켜거나 끄지 못한다.
- **꺼진 VM은 늘 디스크 전체를 읽는다**(공간·전송은 새 청크만). 같은 VM을 풀과 저장소에 번갈아 백업하면 비트맵이 하나라 늘 전체
  읽기다(저장소 공간은 늘지 않는다).
- **fleece**: 지킴이는 1초마다 보므로 1초에 1 GiB보다 빨리 쓰는 게스트는 앞지를 수 있다 — 그래도 게스트 쓰기는 실패하지 않고 그
  백업만 실패한다(계획 68 탐침). 상태 디렉터리 공간을 넉넉히 둔다.
- **라이브 복원**: 오버레이가 노드 로컬이라 끝날 때까지 HA가 없고, 노드를 영영 잃으면 라이브 복원 뒤 게스트가 쓴 것을 잃는다. 첫
  읽기는 4 MiB 청크 단위라 S3 지연만큼 느리다. 끝나기 전 막히는 동작은 위 목록.
- **풀 백업 검증 없음**(옮긴 뒤 검증). 깨진 청크를 다른 사본에서 자동으로 고치지 않는다(다음 백업이 같은 내용을 다시 올릴 때만 낫는다).
- **한 저장소에 한 클러스터만 쓴다**(다른 클러스터는 읽기 전용). 테이프, PBS 형식 내보내기, Azure·GCS 네이티브 API 없음.
- **S3**: 강한 일관성 구현만, 지우기는 하나씩(`DeleteObjects` 없음), multipart 없음(인덱스는 1 GiB 안 — 128 TiB 디스크까지), 대역폭
  제한 없음. CI는 SeaweedFS만 — AWS·Wasabi·Ceph RGW는 위 손 확인.
- **용량**: GC는 청크 수만큼 나열하고 Bloom 필터(청크마다 약 10비트)를 메모리에 둔다. 아주 큰 저장소(청크 수억 개)의 GC 시간은 재지
  않았다.
- **로컬 저장소**(공유 아닌 dir 풀)는 그 노드에 묶인다. 백업 데이터를 지키려면 NFS나 S3를 쓴다.
- 부팅 검증의 화면 갈무리, 꺼진 VM의 증분 읽기, zstd 압축, 노드 백업 대역폭 제한은 다음 계획이다. 요청할
  때의 부팅 검증은 계획 108([깨끗한 복구 지점 찾기와 복구 시험](#깨끗한-복구-지점-찾기와-복구-시험)), 파일 단위 복원은 계획 69
  ([파일 단위 복원](#파일-단위-복원)).

## 랜섬웨어 대비

계획 78은 백업을 지우려는 공격에 세 겹을 더한다: **백업 잠금**(대상 정책·손 잠금 — 누구도 앞당기거나 풀 수 없음), **S3 객체 잠금
버킷의 보호 상태 확인과 시점 되돌리기**, **의심 백업 탐지**(게스트 안 암호화를 백업의 바뀐 양·압축률로 잡음). 셋 다 따로 사는 제품이
아니라 백업·저장소·복제 안에 있다. 기능은 `backup-locks`·`store-recover`·`backup-suspicion`이고, 모르는 노드(위트니스 포함)가 있으면
정책·잠금·되돌리기·오탐 표시가 409 `cluster_upgrading`이다. 계획 108은 그 위에 깨끗한 복구 지점 찾기·부팅 검증·격리 복원을 더했다
(기능 `recovery-check`).

- [위협 모형 — 무엇이 막고 무엇은 못 막나](#위협-모형--무엇이-막고-무엇은-못-막나)
- [잠금 정책(저장소·백업 풀)](#잠금-정책저장소백업-풀)
- [손 잠금](#손-잠금)
- [DR 사본 지키기 — 받는 쪽 정책](#dr-사본-지키기--받는-쪽-정책)
- [의심 백업 탐지](#의심-백업-탐지)
- [깨끗한 복구 지점 찾기와 복구 시험](#깨끗한-복구-지점-찾기와-복구-시험)
- [랜섬웨어 대응](#랜섬웨어-대응)
- [정기 복구 테스트와 서명한 보고서](#정기-복구-테스트와-서명한-보고서)
- [S3 객체 잠금 버킷 만들기](#s3-객체-잠금-버킷-만들기)
- [Orbivisor 키의 최소 IAM 정책](#orbivisor-키의-최소-iam-정책)
- [시점 되돌리기](#시점-되돌리기)
- [웹 화면](#웹-화면)
- [랜섬웨어 대비의 한계](#랜섬웨어-대비의-한계)

### 위협 모형 — 무엇이 막고 무엇은 못 막나

| 공격 | 공격자가 하는 일 | 막는 것 |
|---|---|---|
| **① 도둑맞은 관리자 자격 증명**(웹·API·토큰) | 백업·보존 규칙·저장소를 지우고, 원본을 지워 원격 사본까지 지운다 | **백업 잠금**: 잠긴 백업은 관리자도 지우지 못하고(`force`도), 정책은 줄일 수 없고, 받는 쪽 정책이 DR 사본을 지킨다 |
| **② 노드 루트 탈취** | Raft 상태와 로컬 풀의 파일을 직접 지운다, Orbivisor의 S3 키로 객체를 지운다 | **S3 객체 잠금 저장소**(버전 관리 + COMPLIANCE 기본 보존 + `DeleteObjectVersion` 없는 키): 지워도 지우기 표식만 생기고 옛 버전이 남는다 → **시점 복원**. 또는 자기 정책을 가진 **다른 클러스터**(DR) |
| **③ 게스트 안 랜섬웨어** | 게스트 디스크를 암호화한다 — 다음 백업들이 암호문을 담고 보존 규칙이 깨끗한 옛 백업을 밀어낸다 | **의심 백업 탐지**: 경보 `backup_suspicious`, 그 VM의 마지막 깨끗한 백업을 14일 자동 잠금 |

**정직하게: 백업 풀(로컬 dir·NFS)의 잠금은 ①만 막는다.** orbivisord가 루트로 돌고, 노드 루트를 가진 공격자는 Raft 상태와 풀의
파일을 직접 지울 수 있다(`chattr +i`도 루트에게는 한 줄이라 쓰지 않는다). ②까지 막으려면 백업을 S3 객체 잠금 저장소나 다른 클러스터에도
둔다. 범위 밖: 노드 시계 조작, S3 버킷 주인 계정 탈취(COMPLIANCE면 주인도 못 지우지만 계정을 닫으면 끝), 백업 안 파일 단위 악성 코드
검사, 두 사람 승인.

①에도 남는 틈(리뷰 1 — 알고 운영한다):

- **노드 합류 토큰은 노드 루트와 같다.** 관리자는 루트 `cluster.admin`으로 토큰을 만들어(CA 키를 잠갔으면 복구 코드도 있어야 한다) 자기 기계를 노드로
  붙일 수 있고, 노드는 믿는 구성원이라 잠금 검사를 뺀 빌드로 Raft에 직접 쓸 수 있다 — ①이 ②가 된다. 그래서 ①에도 **S3 객체 잠금
  저장소나 다른 관리자 자격 증명의 DR 클러스터**를 함께 둔다. 노드 목록·감사 로그의 `cluster join`을 경보로 본다.
- **escrow는 덮어쓸 수 있다.** `backup-store key escrow`는 `keys/<지문>.json`을 확인 없이 새 암호 문구로 바꾼다. 관리자 자격 증명을
  빼앗기면 공격자만 아는 문구로 바뀔 수 있고, 클러스터를 잃은 뒤 원래 문구로는 붙이지 못한다(버전 관리 버킷이면 옛 버전이 남지만
  되돌리려면 먼저 붙여야 한다). **복구 키(`backup-store key export`)를 클러스터 밖에 보관한다** — escrow에만 기대지 않는다.
- **DR 원격 토큰은 최소 권한으로.** 원본 관리자는 원격 중계(`/remotes/<원격>/api/…`)로 그 토큰이 가진 모든 권한을 쓴다. 복제에 쓰는 DR
  쪽 토큰은 받기(`backup.create`)와 읽기만 가진 역할로 만들고 `storage.config`·`backup.lock`·admin은 주지 않는다 — 그래야 원본을 빼앗겨도
  DR의 정책·되돌리기에 손대지 못한다. (원본이 원본 백업을 지울 때 사본도 지우게 하려면 `backup.delete`를 더하되, 그 사본은 DR의 정책이
  지킨다.)
- **노드 시계.** 잠금이 끝났는지는 요청을 받은 노드(지우기 API)와 지우기 Task 노드의 시계로 본다. 시계가 앞선 노드가 있으면 그 노드로
  보낸 지우기가 일찍 통과한다. 모든 노드에 NTP를 두고 노드 시계 어긋남을 경보로 본다(조작은 범위 밖이지만 있는 어긋남을 고르는 것은 쉽다).
- **오탐 표시는 탐지를 끌 수 있는 힘이다.** `dismiss-suspicion`(루트 `backup.lock`)으로 무시한 의심 백업은 다음 판정의 기준과 "마지막
  깨끗한 백업"에 든다. 게스트 안 랜섬웨어와 빼앗긴 admin을 함께 쓰면 암호문 백업이 깨끗한 것으로 자동 잠금되고 기준 압축률이 올라 판정이
  꺼질 수 있다. 오탐 표시는 감사에 남으니 그것을 경보로 본다.

### 잠금 정책(저장소·백업 풀)

```bash
orbivisorctl backup-store create offsite … --immutable-days 30 --confirm offsite   # 만들 때
orbivisorctl backup-store set offsite --immutable-days 45 --confirm offsite        # 늘리기만
orbivisorctl pool create bk --path /srv/backup --backups --backup-lock-days 14
orbivisorctl pool set bk --backup-lock-days 30 --confirm bk                        # 백업 풀만(--backups), 늘리기만
orbivisorctl backup list
# NAME                 VM   TARGET         PHASE  CREATED               …  VERIFIED  LOCKED      SUSPECT
# web-20261130-030000  web  store:offsite  ready  2026-11-30 03:00 UTC  …  ok        2026-12-30  -
```

- **뜻.** 정책이 있는 대상(저장소 `spec.immutability.days`, 풀 `spec.backup_lock_days`, 1~3650)의 `ready` 백업은 **만든 때 + 날 수**까지
  잠긴다(원격에서 받은 사본은 받은 때가 더 늦으면 **받은 때 + 날 수** — 늦게 복제한 옛 백업도 받자마자 잠긴다). 실제 잠금은 정책과
  손·자동 잠금(`status.locked_until`) 가운데 늦은 것이고, 응답에 셈해 넣는다: `status.lock {until, source:
  policy|manual|auto, reason?}`(Raft에는 쓰지 않음). 만드는 중·실패한 백업은 잠그지 않는다.
- **켜기·늘리기는 admin만, 확인을 받는다.** 정책을 켜거나 늘리면 그 대상의 백업이 모두 곧바로 잠기고 되돌릴 수 없으므로(공간 고갈) 루트
  `backup.lock`이 더 든다 — 폴더에서 물려받은 `storage.config`로는 403(API·선언형·Terraform 모두 같은 처리기). CLI는 켜거나 늘릴 때
  `--confirm <대상 이름>`이 있어야 한다(같은 값이나 다른 칸만 바꾸면 묻지 않는다). 웹은 대상 이름을 치게 한다.
- **줄이기 금지.** 정책은 켜기·늘리기만 된다 — 줄이거나 끄면(`null`) 409 `lock_policy_decrease`(API `PATCH`, 선언형 계획 단계,
  Terraform apply 모두). 관리자가 가장 센 역할이라 "관리자는 풀 수 있음"이면 ①을 막지 못하므로 거버넌스 모드는 없다.
- **정책을 켜면 이미 있는 백업도 곧바로 잠긴다**(정책에서 그때그때 세므로). 사고가 의심될 때 정책부터 켜는 것이 쓸모 있다.
- **잠긴 백업에 막히는 것**(모두 409 `backup_locked`, 문구에 언제까지·왜, `details {until, source, reason}`): 지우기(`--force` 포함 —
  리소스만 잊기도), 원격에서 온 사본 지우기. 백업 작업의 보존은 잠긴 백업을 오류 없이 건너뛰고 실행 결과에 `kept_locked: n`을 남긴다.
  증분 체인의 부모는 자식이 있는 한 지우지 못하므로 잠긴 자식이 체인을 지킨다. 백업이 남아 있으니 GC도 그 청크를 남긴다.
- **한도와 공간.** 3650일(10년)이 한도다(웹은 줄일 수 없다는 경고를 보이고, 손 잠금은 백업 이름으로 확인을 받는다). **잠긴 백업의 공간은 잠금이 끝날 때까지 돌아오지 않는다** —
  공격자가 모든 것을 길게 잠가 공간을 채우는 공격(또는 실수)은 막지 못한다. 폴더 할당량 `backup_bytes`와 풀·저장소 공간 경보로 본다.
  정책은 대개 보존 기간과 같게(예: 매일 백업·`keep.daily 30`이면 30일) 둔다.
- **백업 풀 안 저장소**의 백업에는 풀의 `backup_lock_days`가 걸리지 않는다 — 그 저장소의 `immutability`가 정책이다. "이 풀의
  백업은 다 잠긴다"는 풀 백업(qcow2)만의 이야기다.
- `backup-store list`의 IMMUTABLE 열은 저장소 정책 날 수, PROTECTION 열은 S3 버킷이 스스로 강제하는 보호(아래)다.

### 손 잠금

```bash
orbivisorctl backup lock before-upgrade --days 90 --confirm before-upgrade
# backup before-upgrade is locked until 2027-02-28 12:00 UTC (manual by admin); nobody can delete it or shorten the lock before then
orbivisorctl backup lock before-upgrade --until 2027-06-30T00:00:00Z --confirm before-upgrade
```

- API `POST /backups/{key}/actions/lock {"days": n}` 또는 `{"until": 유닉스 초}`(정확히 하나), 200 백업 보기. 권한은 루트
  `backup.lock` — **내장 admin만**(operator에 없고 폴더로 물려받지 않는다). `ready` 백업만(409 `backup_not_ready`). 감사에 남는다.
- **늘리기만.** 지금 잠금보다 앞이면 400이고, 지금부터 3650일을 넘을 수 없다. **풀기 API는 없다.** 이유는 `lock_reason`
  (`manual by <사용자>`).

### DR 사본 지키기 — 받는 쪽 정책

원격 복제(DR)의 사본은 **받는 클러스터의 규칙**으로 잠긴다. DR 클러스터의 받는 백업 풀이나 저장소에 잠금 정책을 두면, 원본이
백업을 지울 때 원격이 사본 지우기를 409 `backup_locked`로 거절하고, 원본의 지우기 Task는 원본만 지운 채 "지우지 못한 사본" 줄에
`locked on remote … until …`을 남긴다. 그래서 원본 클러스터(prod)의 관리자 권한을 통째로 빼앗겨도 DR 사본이 남는다(계획 76 실험실
시험의 "원본을 지우자 DR 사본도 함께 지워졌다"를 고친다). DR 클러스터는 prod와 **다른 관리자 자격 증명**으로 운영한다.

```bash
# dr에서(dr의 admin)
orbivisorctl pool set dr-bk --backup-lock-days 30 --confirm dr-bk
orbivisorctl backup-store set dr-store --immutable-days 30 --confirm dr-store
```

받는 쪽 정책은 사본을 **받은 때**(받기를 마친 시각)부터 센다(만든 때가 더 늦지 않으면). prod가 원격 등록에 쓰는 DR 토큰은 위
[위협 모형](#위협-모형--무엇이-막고-무엇은-못-막나)대로 최소 권한(`storage.config`·`backup.lock`·admin 없음)으로 만든다.

### 의심 백업 탐지

게스트가 디스크를 암호화하면 다음 저장소 백업은 한꺼번에 많이 바뀌고 새 데이터가 거의 압축되지 않는다. 저장소 백업 Task가 `ready`로
쓸 때 백업 하나를 판정한다.

- **신호.** 바뀐 비율 `change = new_raw_bytes / logical_bytes`(새로 올린 청크의 누르기 전 바이트 ÷ 디스크 크기 — 저장소에 이미 있던
  청크는 바뀌지 않은 것), 압축률 `ratio = new_bytes / new_raw_bytes`(새 청크가 1 MiB 미만이면 보지 않음).
- **기준.** 같은 VM·같은 저장소의 앞선 `ready` 백업 가운데 의심이 아닌 최근 10개의 중앙값. **3개가 안 되면 판정하지 않는다**
  (새 VM, 새 저장소 — 처음 셋은 판정 없음).
- **문턱**(상수, 설정 없음): `change ≥ max(3 × 기준 change, 0.10)` **그리고** `ratio ≥ 0.90` **그리고** 기준 `ratio ≤ 0.80`. 원래 잘
  눌리지 않는 VM(미디어·암호화된 DB — 기준 압축률 0.80 넘음)은 판정하지 않는다.
- **저장소 백업만.** 풀 백업(qcow2)은 탐지하지 않는다(압축 통계가 없다). 탐지를 원하면 VM을 저장소로 백업한다.
- **의심이면** `status.suspicion {at, change, ratio, baseline_change, baseline_ratio, reason}`(예: `62% of the disk changed (usual 3%) and
  new data does not compress (0.99, usual 0.41)`), 목록 SUSPECT `yes`. 백업은 계속 뜨고(멈추면 오탐 때 보호가 끊긴다) 그 VM의 **마지막
  깨끗한 백업**(같은 저장소, 의심 아님)이 `max(지금 잠금, 지금 + 14일)`까지 자동으로 잠긴다(`source: auto`, 이유 `last clean backup before
  suspicious <백업>`). 더 길게는 손 잠금으로 늘린다.
- **오탐 표시.** `orbivisorctl backup dismiss-suspicion <백업>`(API `POST /backups/{key}/actions/dismiss-suspicion`, 루트 `backup.lock`):
  경보가 풀리고 다음 판정의 기준에 다시 든다(SUSPECT `dismissed`). 자동으로 건 잠금은 그대로다. 게스트 안에서 정말 큰 변경(디스크
  다시 쓰기·디스크 암호화 켜기)을 했을 때만 표시한다.
- **경보.** 조건 `backup_suspicious`(리더가 평가, 대상 백업 — 오탐으로 표시하거나 백업을 지우면 풀림)는 규칙을 만들어야 알린다:

```bash
orbivisorctl alert rule create bk-suspicious --condition backup_suspicious --severity critical --target ops-mail
```

복원할 때 의심 백업을 고르면 웹 복원 대화상자가 경고하고 "마지막 깨끗한 백업으로 바꾸기"를 보인다.

### 깨끗한 복구 지점 찾기와 복구 시험

계획 108은 탐지 위에 셋을 더한다: VM 하나의 백업을 모두 판정해 **깨끗한 복구 지점**을 권하기, 백업을 밖과 끊긴 **거품 네트워크**에 새
VM으로 복원해 켜 보는 **부팅 검증**(결과를 백업에 남김), 부팅한 VM을 켜 둔 채 살펴보고 운영으로 넘기는 **격리 복원**. 뒤의 둘은 같은
리소스 **복구 테스트**(`RecoveryCheck`)이다. 기능은 `recovery-check`다.

**의심 뒤의 백업은 믿지 않는다.** 게스트가 암호화를 마치면 다음 백업들은 다시 조금만 바뀌어 탐지가 깨끗하다고 본다 — 의심 백업보다 뒤의
백업이 오히려 암호문을 담는다. 그래서 찾기는 시각으로 자른다:

- **자르는 시각**은 오탐으로 표시하지 않은 의심 백업 가운데 **가장 이른 것**의 만든 시각이다(둘째 의심은 첫 공격이 이어진 것이거나 새
  공격 — 어느 쪽이든 첫 의심 앞이 안전하다). 공격 시각을 알면 `before`(CLI `--before` RFC 3339, API 유닉스 초)를 주고, 둘 가운데 이른
  것으로 자른다. 의심과 `before`가 같으면 의심을 까닭으로 적는다.
- 자르는 시각과 **같거나 뒤**에 만든 백업은 모두 `after-suspicion`이다(의심 백업 자신은 `suspicious`). 풀 백업(qcow2)은 의심 판정이
  없지만 같은 VM의 저장소 백업으로 정한 시각으로 똑같이 자른다.
- 대상은 그 VM(id — 지운 VM도 백업에 남은 이름으로 찾는다)의 `ready` 백업 모두다(풀·저장소·원격에서 받은 사본). 부르는 사람이 볼 수
  있는 백업만 센다.

| 판정(앞의 것이 이긴다) | 뜻(까닭 예) |
|---|---|
| `suspicious` | 오탐 표시가 없는 의심 백업(까닭은 의심 판정 문구) |
| `after-suspicion` | 자르는 시각과 같거나 뒤(`made at or after suspicious backup web-20261129-030000`, `made at or after the given time`) |
| `verify-failed` | 청크 검증 실패(`verification failed: 3 bad chunks`) |
| `boot-failed` | 마지막 부팅 검증 실패(`boot check failed: VM stopped after 12s`) |
| `broken-chain` | 증분 체인의 조상이 없거나 `ready`가 아니거나 검증에 실패함(`parent backup … is missing`) |
| `dismissed` | 의심이었지만 오탐으로 표시함 — 깨끗한 것으로 본다(`suspicion dismissed by admin`) |
| `clean` | 위 어느 것도 아님(`no suspicion; verified`, 풀 백업은 `pool backup, not assessed for suspicion`) |

- **신뢰도**(줄마다): `boot-checked`(마지막 부팅 검증 통과) > `verified`(청크 검증 ok) > `unchecked`.
- **권하는 지점**은 자르는 시각 앞의 `clean`·`dismissed` 가운데 **가장 새것**이다. 신뢰도는 보이기만 하고 고르는 차례를 바꾸지 않는다
  — 새것일수록 잃는 데이터가 적고, 확인은 "후보 차례로 검증"(`--check`)이 한다. 없으면 권함이 없다.

```bash
orbivisorctl backup recovery-points web
# recommended: web-20261128-030000 (verified)
# cut at 2026-11-29 03:00 UTC: suspicious backup web-20261129-030000
# NAME                 CREATED               TARGET         VERDICT          CONFIDENCE    REASON
# web-20261130-030000  2026-11-30 03:00 UTC  store:offsite  after-suspicion  unchecked     made at or after suspicious backup web-20261129-030000
# web-20261129-030000  2026-11-29 03:00 UTC  store:offsite  suspicious       unchecked     62% of the disk changed (usual 3%) and new data does not compress (0.99, usual 0.41)
# web-20261128-030000  2026-11-28 03:00 UTC  store:offsite  clean            verified      no suspicion; verified
# web-20261127-030000  2026-11-27 03:00 UTC  store:offsite  clean            boot-checked  no suspicion; boot check passed
# before-upgrade       2026-11-04 03:00 UTC  bk             clean            unchecked     pool backup, not assessed for suspicion
orbivisorctl backup recovery-points web --before 2026-11-28T00:00:00Z    # 공격 시각을 알 때
# recommended: web-20261127-030000 (boot-checked)
# cut at 2026-11-28 00:00 UTC: the given time
# …
```

API `GET /api/v1/backups/recovery-points?vm=<이름|id>[&before=<유닉스 초>]` → `{points: [{backup, name, created_at, target ("bk"·
"store:offsite"), verdict, confidence, reason}], recommended?: <백업 id>, cutoff?: {at, reason: {kind: "suspicion", backup, name} |
{kind: "before"}}}`(새것부터). 이름이 지금 VM과 지운 VM 둘에 맞으면 지금 VM이고, VM도 그 이름의 백업도 없으면 404 `vm_not_found`다.
로그인한 누구나 부르고, 볼 수 있는 백업만 판정한다.

**복구 시험.** 시험 하나는 같은 VM의 백업 후보 1~5개를 **차례대로** 시험해 **처음 통과한 것에서 멈춘다**(부팅 검증은 후보 하나인
시험). 리더가 5초마다 진행하고, 리더가 바뀌어도 상태에서 이어 간다. 후보마다(시도):

1. **네트워크** — 백업한 VM의 NIC 네트워크 가운데 `networks` 맵에 없는 것마다 거품 `rc-<시험 id 끝 8자>-<n>`을 만든다. 시도들은 거품을
   함께 쓰고 시험이 끝날 때 지운다.
2. **복원** — 시험 VM `<vm>-chk`(이미 쓰인 이름이면 `<vm>-chk-2`…, 63자를 넘으면 줄이고 해시를 끼움)를 `pool`(`node`가 있으면 그 노드)에
   복원한다. NIC는 거품이나 맵의 네트워크로 가고, 보안 그룹·주소는 백업 그대로, 폴더 없이, 라벨 `orbivisor.io/recovery-check=<시험 id>`를
   만들 때부터 단다. 라이브 복원이 아니라 디스크 전체를 복사한다.
3. **켜기.**
4. **기다림** — 아래 표. 실행이 끊기면(꺼짐·크래시) 곧 실패(`VM stopped after 12s`), 켠 뒤 `timeout_secs`가 지나면 실패.
5. **기록** — VM이 켜졌던 시도만 결과를 백업 `status.boot_check {at, state: ok|failed, wait, detail, check: <시험 id>, os?}`에 쓴다(늘
   마지막 것 하나). 거품·복원·켜기 실패(`restore failed: …`·`cannot start: …`·`cannot create isolated network …`)는 환경 탓일 수 있어
   백업을 `boot-failed`로 만들지 않는다 — 시도의 까닭에만 남는다.
6. **정리** — 시험 VM을 강제로 끄고 지우고 디스크를 지운다. 통과면 시험 `passed`, 실패면 다음 후보, 후보가 끝나면 `failed`. 마지막에
   거품을 지운다. `keep`이고 통과면 VM·거품을 남긴다(`kept` — 아래 격리 복원).

| `wait` | 통과 | 기본으로 고르는 때 |
|---|---|---|
| `running` | VM이 `settle_secs` 동안 계속 켜져 있음(`VM kept running for 1m`) | 후보 가운데 게스트 에이전트 채널이 없는 VM이 있으면 |
| `agent` | 그 위에 게스트 에이전트가 답함(`guest agent answered (Rocky Linux 10)`) | 후보 모두에 채널이 있으면 |
| `ip` | 그 위에 게스트가 전역 주소를 하나 이상 알림(`guest reported address 10.0.0.5`) | — |

- **한도.** `timeout_secs` 60~3600(기본 900, CLI `--timeout 15m`)는 켠 때부터 센다. `settle_secs` 0~600(기본 60, `timeout_secs`보다
  작게, CLI `--settle 60s`)은 부팅 고리·커널 패닉 뒤 꺼짐을 잡는다. 채널 없는 VM에 `agent`·`ip`를 청하면 400이다. 하드웨어 가속이 없는
  노드(TCG)는 부팅이 느리다 — `--timeout 30m`. 실패 까닭: `guest agent did not answer within 15m`, `guest reported no global address
  within 15m`, `VM did not keep running for 1m within 15m`.
- **결과 보기.** `backup list`의 BOOT 열(`ok`·`failed`·`-`), 찾기의 신뢰도 `boot-checked`와 판정 `boot-failed`, 백업의
  `status.boot_check`. 시험 기록을 지워도 백업의 결과는 남는다.

```bash
# 찾기 + 차례로 검증: 권하는 지점부터 깨끗한 후보 3개(--count 1~5)
orbivisorctl backup recovery-points web --check --pool local --count 3 --wait-done
# recommended: web-20261128-030000 (verified)                                   (stderr)
# cut at 2026-11-29 03:00 UTC: suspicious backup web-20261129-030000
# recovery check web-20261215-101500 started (backups web-20261128-030000, web-20261127-030000, before-upgrade)
# web-20261128-030000: networks                                                 (단계가 바뀔 때마다 한 줄)
# web-20261128-030000: restoring web-chk
# web-20261128-030000: starting web-chk
# web-20261128-030000: waiting (guest agent)
# web-20261128-030000: failed: VM stopped after 12s
# web-20261128-030000: cleaned
# web-20261127-030000: restoring web-chk
# …
# web-20261127-030000: passed: guest agent answered (Rocky Linux 10)
# web-20261127-030000: cleaned
# recovery check web-20261215-101500 passed: backup web-20261127-030000 booted (guest agent answered (Rocky Linux 10))
# 부팅 검증(후보 하나)
orbivisorctl backup check before-upgrade --pool local --wait running --wait-done
# …
# recovery check web-20261215-104000 passed: backup before-upgrade booted (VM kept running for 1m)
orbivisorctl backup list
# NAME                 VM   TARGET         PHASE  CREATED               …  SUSPECT  BOOT
# web-20261127-030000  web  store:offsite  ready  2026-11-27 03:00 UTC  …  -        ok
# web-20261128-030000  web  store:offsite  ready  2026-11-28 03:00 UTC  …  -        failed
```

`backup check`·`--check`는 `--node`, `--network SOURCE=ISOLATED`(여러 번), `--wait running|agent|ip`, `--timeout`, `--settle`,
`--allow-routed-networks`도 받는다. `--wait-done`이 없으면 시작만 알리고, 통과하지 못하면 끝 코드 1이다.

**거품과 격리.**

- 거품은 SDN(OVN) 네트워크다: 라우터·업링크가 없어 밖과 L3로 끊기고, 서브넷은 원본 네트워크의 것을 본뜬다(유동 IP 풀·IPv6 알리기
  뺌, MTU 같음) — CIDR·DHCP가 같아 시험 VM이 운영 때 주소로 뜨지만 운영과 부딪치지 않는다. 원본이 사용자 모드 NAT(`user`)면 서브넷 없는
  거품이다. DR [시험 장애 조치](#시험-장애-조치)의 거품과 같은 코드다.
- **SDN이 없는 클러스터**에서 거품이 필요하면 400 `recovery_check_network_required`(문구에 원본 네트워크). 밖으로 나가는 길이 없는
  네트워크를 미리 만들어 원본마다 `networks` 맵(CLI `--network lan=iso-lan`)으로 준다 — 맵으로 모두 주면 SDN이 없어도 된다.
- **맵 대상은 격리여야 한다.** 브리지(물리망) 네트워크, 공급자(업링크) SDN 네트워크, 라우터에 붙은 네트워크, 사용자 모드 NAT(`user`)는
  400 `recovery_check_not_isolated`(`details.networks`)다. 시험 VM은 운영과 같은 주소·호스트 이름으로 뜨고 게스트 서비스도 그대로 돈다
  — 백업 안에 숨은 악성 코드도. 알고 진행하려면 `allow_routed_networks`(CLI `--allow-routed-networks`, 웹에는 없음).

**격리 복원과 운영으로 넘기기.** 격리 복원은 `keep: true`인 후보 하나 시험이다. 통과하면 시험이 `kept`이고 VM이 거품 안에서 켜진 채
남는다 — 콘솔로 들어가 데이터를 확인한다(실패면 보통 시험처럼 치우고 `failed`).

```bash
orbivisorctl backup restore web-20261127-030000 --pool local --isolated
# recovery check web-20261215-110000 started (backups web-20261127-030000); follow it with `orbivisorctl recovery-check get web-20261215-110000`
orbivisorctl recovery-check get web-20261215-110000                         # 몇 분 뒤
# web-20261215-110000 kept (wait guest agent, pool local, keep)
# isolated networks: lan→rc-9c4e1f2a-1
# BACKUP               PHASE   RESULT  VM       GUEST                    DETAIL
# web-20261127-030000  passed  ok      web-chk  Rocky Linux 10 10.0.0.5  guest agent answered (Rocky Linux 10)
# 살펴본 뒤: 운영으로 넘기기(원본 web을 먼저 끄거나 지운다)
orbivisorctl recovery-check promote web-20261215-110000 --wait-done
# recovery check web-20261215-110000 promoted: VM web-chk is back on its networks, stopped — start it when the original is off
# 또는 뒷정리
orbivisorctl recovery-check cleanup web-20261215-110000
# recovery check web-20261215-110000: removing the kept VM and isolated networks
orbivisorctl recovery-check list
# NAME                 STATE     CANDIDATES  PASSED               STARTED               TOOK
# web-20261215-110000  promoted  1           web-20261127-030000  2026-12-15 11:00 UTC  9m
# web-20261215-104000  passed    1           before-upgrade       2026-12-15 10:40 UTC  3m
# web-20261215-101500  passed    3           web-20261127-030000  2026-12-15 10:15 UTC  21m
```

- `backup restore --isolated`(웹 복원 대화상자의 "격리된 네트워크에서 켜 보기")는 `--network` 맵만 받는다 — `--name`·`--live`와 함께 쓸
  수 없고 보안 그룹·주소·GPU 맵은 오류다(시험 VM 이름은 서버가 정한다).
- **넘기기**(`recovery-check promote [--network 원본=대상]…`, API `POST /recovery-checks/{key}/actions/promote {"networks"?: {원본: 대상}}`):
  VM을 강제로 끄고, NIC를 원본 네트워크로 되돌리고(거품 → 그것이 맡은 원본, 고른 격리 네트워크 → 그것을 쓴 원본이 하나뿐이면 그 원본,
  맵에 그 원본이 있으면 그 대상), 시험 라벨을 떼고, 거품을 지운 뒤 `promoted`로 끝낸다. **VM은 꺼진 채 남고 이름은 시험 VM 이름(`web-chk`)
  그대로다** — 클러스터에 이름 바꾸기가 없다. 원본이 아직 같은 주소로 돌 수 있으니 확인한 뒤 손으로 켠다.
- NIC 바꾸기는 VM 고치기와 같은 검사·주소 배정을 거친다. 원본 VM이 아직 그 고정 주소를 쥐고 있으면(`ip_in_use`) 넘기기를 거두고
  `status.error`에 `cannot promote: …`를 적고 시험은 `kept`로 남는다 — 원본을 정리하거나 다른 네트워크로 맵해 다시 청한다. 맵의 원본이 이
  시험의 네트워크가 아니거나 대상이 없으면 400, 대상에 `network.assign`이 없으면 403이다.
- **정리**(`recovery-check cleanup`)는 VM·거품을 지우고 `passed`로 끝낸다(결과는 이미 백업에 있다). `kept`가 아니면(넘기기를 청한 뒤
  포함) 409 `recovery_check_not_kept`.

**취소·지우기.** `recovery-check cancel`은 도는 시험의 지금 시도를 치우고 `cancelled`로, `kept` 시험은 VM·거품을 치우고 `cancelled`로
끝낸다. 이미 끝난 시험이면 그대로 200이다. `recovery-check delete`는 끝났고 이 시험 라벨의 VM·네트워크가 남지 않았을 때만 지운다 — 아니면
409 `recovery_check_leftovers`(`details.vms`·`details.networks`, 끝나지 않았으면 "cancel it … first"). 끝났고 남은 것이 없는 시험은 50개만
남기고 오래된 것부터 저절로 지운다.

**API.** `POST /api/v1/recovery-checks {backups?: [이름|id], backup?, pool, node?, networks?: {원본: 격리}, wait?, timeout_secs?,
settle_secs?, keep?, allow_routed_networks?}` → 202 시험(이름 `<vm>-<YYYYMMDD-HHMMSS>`, 같은 초면 `-2`, `spec.backups`는 id, `spec.wait`는
채움, `backup`은 `backups` 뒤에 붙음). `GET /recovery-checks`(새것부터)·`GET /recovery-checks/{key}`(이름·id), `POST
…/{key}/actions/cancel|cleanup|promote` → 200 시험, `DELETE /recovery-checks/{key}` → 204. 상태: `state`(`pending`·`running`·`passed`·
`failed`·`kept`·`promoted`·`cancelled`), `attempts[{backup, backup_name, phase (networks·restoring·starting·waiting·passed·failed·cleaning·
cleaned), result?, vm?, networks, started_at, booted_at?, guest?{os?, hostname?, ips}, detail, …}]`, `bubbles {원본: 거품}`, `passed?`,
`promote?`, `error?`.

| 상태 | 코드 | 언제 |
|---|---|---|
| 400 | `recovery_check_invalid` | 후보 0개·6개 넘음·겹침·다른 VM·`ready` 아님, 채널 없는 VM에 `agent`·`ip`, 한도 밖, 없는 맵 대상 |
| 400 | `recovery_check_network_required` | 거품이 필요한데 SDN이 없음 |
| 400 | `recovery_check_not_isolated` | 맵 대상이 밖과 닿음(`details.networks`, `allow_routed_networks`) |
| 404 | `vm_not_found` | 찾기: VM도 그 이름의 백업도 없음 |
| 409 | `recovery_check_busy` | 도는 시험이 2개, 또는 같은 백업을 시험하는 시험이 돎 |
| 409 | `recovery_check_not_kept` | 뒷정리·넘기기인데 `kept`가 아님 |
| 409 | `recovery_check_leftovers` | 지우기인데 끝나지 않았거나 VM·거품이 남음(`details`) |
| 409 | `cluster_upgrading` | `recovery-check`를 모르는 노드가 있음(만들기) |

**한도·권한·경보.**

- 도는(`pending`·`running`) 시험은 클러스터에 **2개까지**(시험 VM이 풀 공간·메모리를 먹는다)이고 한 백업을 시험하는 도는 시험은 하나다 —
  409 `recovery_check_busy`. `kept` 시험은 세지 않지만 VM이 자원을 쥐고 있다.
- 읽기(목록·하나)는 루트 `system.read`(viewer), 만들기·취소·뒷정리·넘기기·지우기는 루트 `backup.restore`(operator 이상)이고, 만들기는
  복원처럼 풀 `storage.allocate`·맵 대상 `network.assign`, 넘기기는 대상 `network.assign`도 본다. 복원·켜기·지우기는 리더가 하므로 시험
  VM의 폴더 권한은 보지 않는다. 감사에 `recovery-check create <이름> (backups …)`·`cancel`·`cleanup`·`promote`·`delete`가 남는다.
- 경보 조건 `recovery_check_failed`(시험이 `failed`로 끝남, 대상 시험 — 시험을 지우면 풀림, 자세히는 후보마다 까닭)는 기본 규칙이 없어
  만들어야 알린다:

```bash
orbivisorctl alert rule create rc-failed --condition recovery_check_failed --severity warning --target ops-mail
```

웹은 아래 [웹 화면](#웹-화면).

### 랜섬웨어 대응

[의심 백업 판정](#랜섬웨어-대비)은 백업할 때 한다. 하루 한 번 백업하는 VM이면 암호화가 시작되고 하루가 지나서야 안다. **랜섬웨어 대응**(계획 203,
기능 `ransomware-guard`)은 켜진 VM을 분 단위로 보고, 의심되면 복구 지점을 지키고, 고른 VM은 네트워크에서 떼어 놓는다. VM에 따로 깔 것은 없다
(미끼 파일만 Orbivisor 게스트 에이전트가 있어야 한다).

```bash
# 모든 VM을 감시. 의심되면 알리고, 마지막 정상 백업을 잠그고, 보호 스냅샷을 만든다. 격리는 하지 않는다
orbivisorctl ransomware policy create all-vms --all --decoys true
# 파일 서버는 공격으로 판정되면 네트워크까지 끊는다
orbivisorctl ransomware policy create a-files --label role=files --decoys true --isolate true
orbivisorctl ransomware watch                       # VM마다 감시 상태와, 감시하지 못하는 까닭
orbivisorctl ransomware list                        # 열린 인시던트
orbivisorctl ransomware get files-1798700000        # 신호, 대응 결과, 시간 순서의 기록
orbivisorctl ransomware contain files-1798700000 --isolate      # 손으로 격리하거나 승인
orbivisorctl ransomware release files-1798700000
orbivisorctl ransomware close files-1798700000 --false-alarm --note "nightly re-encode"
```

**무엇을 보나.**

- **디스크 쓰기**(에이전트 없음). 노드가 1분마다 쓰기 양을 보고, 32 MiB를 넘으면 새로 쓴 조각 32개(2 MiB)를 읽어 눌러 본다. 암호화한 데이터는
  눌리지 않는다. 기준은 그 VM 자신의 평소다 — 켜져 있던 60분을 배운 뒤부터 판정한다. 3분을 이어서 평소의 4배와 256 MiB를 넘게 다시 쓰고, 그만큼
  읽기도 했고, 90% 넘게 눌리지 않으면 **의심**이다. 내려받기나 복원처럼 읽지 않고 쓰기만 하는 일은 의심하지 않는다. 표본의 내용은 남기지 않는다.
- **미끼 파일**(`--decoys true`). 에이전트가 사용자 폴더(Linux `/home/*`와 `/srv`, Windows 사용자의 문서와 바탕 화면, 32개까지)에 숨김 파일 두 개씩을
  두고, 호스트가 10초마다 본다. 내용이나 이름이 바뀌면 **공격**이다. 사라지기만 하면 청소나 동기화가 지웠을 수 있어 의심이다. 사용자를 지우거나
  마운트를 풀어 폴더째 없어진 것은 신호가 아니다. 네트워크 파일 시스템(NFS, SMB, virtiofs 등)에는 두지 않는다. 정책을 끄면 자기가 둔 파일만 지운다.
- 의심되는 쓰기 도중에 미끼가 사라지거나 게스트 에이전트가 꺼지면 공격으로 올린다.

**무엇을 하나.**

| 대응 | 언제 | 기본 |
|---|---|---|
| 의심 활동 앞의 마지막 정상 백업을 14일 잠금(둔 곳마다 하나) | 의심부터 | 늘 |
| 보존 규칙이 의심 활동 앞에 만든 백업과 그 VM의 스냅샷을 지우지 않음, 예약 스냅샷을 쉼(새 스냅샷이 정상 지점을 밀어내지 않게) | 종료할 때까지 | 늘 |
| [연속 복제](#연속-복제)의 받는 쪽이 의심 활동 앞의 마지막 시점을 7일 붙잡음 | 의심부터 | 늘 |
| 경보 `ransomware_suspected`(critical, 기본 규칙) | 의심부터 | 늘 |
| 보호 스냅샷 `ransomware-<시각>`. 이미 스냅샷을 만든 다른 인시던트의 VM들까지 데이터를 모두 다시 써도 풀에 10%가 남을 때만 | 의심부터 | 켬(`--snapshot`) |
| 네트워크 격리: 모든 NIC의 링크를 내림. 콘솔은 그대로 | 공격부터(`--contain-at suspected`면 의심부터) | 끔(`--isolate`) |
| 디스크 쓰기를 초당 1 MiB로 늦춤 | 위와 같음 | 끔(`--limit-writes`) |

- 격리는 VM을 다시 켜거나 다른 노드로 옮겨도 남는다. 사람이 풀거나 인시던트를 종료해야 풀린다. 푼 인시던트는 다시 스스로 격리하지 않는다.
- 격리한 VM은 복제하거나 다른 클러스터로 옮길 수 없다(409 `vm_contained`). 새 VM에는 격리가 따라가지 않기 때문이다. 의심 활동 앞의 스냅샷에서는
  복제할 수 있다. 백업을 새 VM으로 복원하거나 디스크를 떼어 다른 VM에 붙이는 일은 막지 않으므로, 의심 활동 뒤의 백업과 디스크는 격리된 네트워크에서만
  켠다. virtiofs로 붙인 공유 폴더는 NIC도 디스크도 아니어서 격리와 쓰기 제한이 닿지 않는다. 공유 폴더를 쓰는 VM이면 폴더도 뗀다.
- **한꺼번에 내려가지 않게.** 스스로 격리하는 VM은 정책마다, 폴더마다 한 시간에 `--max-contained`(기본 3)대까지다. 폴더마다 세므로 한 폴더의 VM이 다른
  폴더의 몫을 쓰지 못하고, 사람이 격리한 것은 세지 않는다. 넘으면 격리하지 않고 관리자의 승인을 기다린다. 처음에는 격리를 끈 채 두고, 오탐이 없는 것을
  본 뒤 켠다.
- **라벨로 고른 정책**은 VM을 수정할 수 있는 사람(`vm.config`)이 라벨을 바꿔 벗어날 수 있다. 꼭 지켜야 하는 VM은 이름으로 고르거나 `--all`을 쓴다.
- **오탐**으로 종료하면 그 VM의 같은 양(1.5배까지)의 쓰기를 30일 동안 의심하지 않고, 보호 스냅샷은 하루 뒤에 지운다. 자동으로 잠긴 백업은 잠금이 끝날
  때까지 남는다.

**복구 순서.** 인시던트를 열면 화면이 차례대로 안내한다. ① 격리되어 있는지 본다. ② [복구 지점 찾기](#깨끗한-복구-지점-찾기와-복구-시험)에서 권하는
지점을 격리된 네트워크에서 켜 본다 — 열린 인시던트가 있는 VM이면 의심 활동 10분 앞보다 뒤에 만든 지점은 권하지 않는다. ③ 복원하고, 새어 나갔을 수
있는 비밀번호와 키를 바꾸고, 종료한다.

**감시하지 못하는 VM.** 컨테이너(노드의 파일 시스템에 바로 씀), FT를 켠 VM의 디스크 쓰기(미끼는 됨), 평소에도 눌리지 않는 데이터를 쓰는 VM의 디스크
쓰기(미디어·이미 암호화한 데이터 — 미끼를 켠다), 꺼진 VM. 백업이 도는 1분은 디스크 쓰기를 판정하지 않고 지나가고, 마이그레이션 중에는 미끼도 보지
않는다(격리는 그동안에도 한다). `ransomware watch`와 화면이 VM마다 까닭을
보인다.

> 백신을 대신하지 않는다. 천천히 하는 암호화와 파일의 일부만 하는 암호화는 디스크 쓰기로 잡지 못할 수 있다. [백업 잠금](#랜섬웨어-대비)과
> [정기 복구 테스트](#정기-복구-테스트와-서명한-보고서)를 함께 쓴다. 게스트의 관리자는 자기 VM의 격리를 부를 수 있다(다른 VM에는 닿지 않는다).

**API·권한.** 정책 `GET·POST /api/v1/ransomware-policies`, `GET·PUT·DELETE …/{key}`는 루트 `cluster.read`·`cluster.admin`이다. VM 하나에 여럿이 맞으면
활성화된 것 가운데 이름순 첫째다. `GET /ransomware-watch`와 `GET /ransomware-incidents`·`…/{key}`는 볼 수 있는 VM의 것만 보인다.
`POST /ransomware-incidents/{key}/actions/contain {isolate?, limit_writes?}`·`release`·`close {false_alarm, note?}`는 루트 `backup.lock`이다. 종료한
인시던트면 409 `incident_closed`, 격리하지 않은 것을 풀면 409 `not_contained`, 모르는 노드가 있으면 409 `cluster_upgrading`이다. 종료한 인시던트는
90일 또는 200개까지 남는다. 사람의 동작과 자동 격리(`ransomware.contain`)는 감사에 남는다.

### 정기 복구 테스트와 서명한 보고서

백업이 있다는 것과 복구된다는 것은 다르다. **정기 복구 테스트**(계획 202, 기능 `recovery-proof`)는 정한 시각마다 클러스터가 스스로 백업을
[복구 시험](#깨끗한-복구-지점-찾기와-복구-시험)으로 켜 보고, 무엇이 언제 몇 분 만에 복구됐는지 노드 키로 서명한 보고서를 남긴다. 따로 둘 서버나
손으로 만들 랩은 없다.

```bash
# 매주 일요일 18:00 UTC에 오래 확인하지 않은 VM부터 10대씩, 30일 안에 모두 확인. 시험 디스크는 fast 풀에
orbivisorctl recovery-proof create weekly --all --at 18:00 --days sun --pool fast --per-run 10 --max-age-days 30 --target-rto 600
orbivisorctl recovery-proof run weekly              # 지금(차례대로)
orbivisorctl recovery-proof run weekly --vm db1     # 이 VM을 먼저
orbivisorctl recovery-proof get weekly              # VM마다 마지막 증명과 까닭
orbivisorctl recovery-proof reports weekly
orbivisorctl recovery-proof report weekly 3 --out weekly-3.json
orbivisorctl recovery-proof verify weekly-*.json    # 클러스터에 닿지 않고 서명과 이어짐을 확인
```

- **차례.** 오래 증명하지 않은 VM부터 `per_run`(1~100)대를 고르고 **하나씩** 시험한다. `--vm`으로 고른 VM은 수와 상관없이 모두 한다. 사람이 부른 복구 시험이 먼저고 자리가 차면 기다린다.
  회차가 6시간을 넘으면 남은 VM은 건너뛰고 다음 회차가 그 VM부터 한다. 도는 시험이 끝나지 않으면 12시간에 실패로 적고 넘어간다. 켜 볼 백업은 깨끗한 복구 지점 찾기가 권하는 것 하나다. 템플릿과 시험이
  잠깐 만든 VM은 맡지 않는다(그 표시인 라벨 `orbivisor.io/recovery-check`·`orbivisor.io/dr-test`는 클러스터만 붙인다). 계량을 켰으면 시험 VM이 도는 몇
  분은 사용량에 잡힌다.
- **확인 단계**(`--level`): `auto`(기본)는 VM마다 할 수 있는 데까지다 — 게스트의 앱 상태 검사(`health.d`,
  [게스트 도구](guest-tools.md)), 검사가 없으면 게스트 에이전트의 답, 채널이 없으면 계속 켜져 있는지. 검사가 없었다는 사실도 보고서에 적는다.
  `app`은 검사 하나 이상이 있고 모두 통과해야 한다. `agent`·`running`은 거기까지만 본다.
- **결과**는 `proven`(증명됨), `failed`(켰지만 통과하지 못함), `no-point`(믿을 백업이 없음), `skipped`(시간·풀 여유가 모자라거나, 일정을 끄거나, 사람이
  시험을 취소함)다. 복원한 뒤 풀에 10%가 남지 않으면 그 VM은 건너뛴다 — 복원할 크기는 원본 디스크가 지금 차지한 양으로 본다. `target_rto_secs`를 넘으면 실패가 아니라 `slow`로 적는다.
- **기한.** `max_age_days`(기본 30) 안에 증명하지 못한 VM은 기한이 지난 것이다. 새로 만든 VM은 만든 때부터 센다.
- **네트워크.** 운영 주소로 켜지므로 밖과 닿는 네트워크는 쓸 수 없다(사람이 부르는 시험의 `allow_routed_networks`가 없다). 맵에 없는 것은 회차가
  거품 네트워크를 만들고 치운다.

**보고서.** 회차마다 하나다. 고른 VM은 결과가 무엇이든 모두 들어가고, 본문에 앞 보고서의 SHA-256이 있어 한 장을 고치거나 빼면 다음 장과 맞지
않는다. 일정마다 36개를 남기고, 일정을 지우면 그 보고서도 지운다 — 남길 것은 먼저 받아 둔다. `verify`는 서버 없이 서명·인증서·해시 사슬·회차
번호의 빈틈을 본다. `--ca ca.pem`이 없으면 파일 안 CA의 지문을 보이므로 `orbivisorctl cluster info`의 지문과 견준다(파일만으로는 다른 CA로 새로
지어낸 보고서를 가려내지 못한다).

> 서명은 관리자가 아닌 사람의 고침, 옮기는 동안의 고침, 나중에 한 장만 바꾸는 일을 드러낸다. **클러스터 관리자는 노드 키를 쥐므로 보고서를
> 처음부터 새로 지어낼 수 있다.** 감사에 쓸 보고서는 나올 때마다 클러스터 밖에 두고, [감사 기록](security.md)을 밖으로 보내 둔다 — 보고서를 만들
> 때마다 그 해시가 감사 기록(`recovery-proof.report`)에 남아 뒤늦은 바꿔치기가 드러난다.

**API.** `GET·POST /api/v1/recovery-proofs`, `GET·PUT·DELETE /recovery-proofs/{key}`, `POST …/{key}/actions/run {vms?}`, `GET …/{key}/coverage`(VM마다
마지막 증명·마지막 결과·기한), `GET …/{key}/reports`, `GET …/{key}/reports/{number}`(서명한 파일). 읽기는 루트 `cluster.read`, 쓰기는 루트
`cluster.admin`이다 — 회차는 만든 사람이 아니라 클러스터가 하므로 폴더 권한만으로는 볼 수도 만들 수도 없다. 도는 회차가 있으면 409
`recovery_proof_running`, 꺼 둔 일정이면 409 `recovery_proof_disabled`, 모르는 노드가 있으면 409 `cluster_upgrading`이다.

경보 `recovery_proof_failed`(마지막 시험에 실패한 VM이 있음)·`recovery_proof_overdue`(기한이 지난 VM이 있음)는 기본 규칙으로 깔린다. 둘 다 일정마다
하나이고 문구에 VM과 까닭이 있다. 꺼 둔 일정은 울리지 않는다.

한계: 화면 갈무리와 여러 VM을 묶은 시험은 없다(묶음은 [DR 계획](#dr-계획복구-계획)의 시험).

### S3 객체 잠금 버킷 만들기

②를 막는 권장 구성은 **버전 관리 + 객체 잠금 COMPLIANCE 기본 보존 + 이전 버전 수명 주기**인 버킷과, 옛 버전을 지울 권한이 없는
Orbivisor 키다. Orbivisor는 객체마다 보존 머리글을 쓰지 않고 버킷의 기본 보존에 기댄다. Orbivisor의 지우기(GC·백업 지우기)는 버전 없는
지우기라 지우기 표식만 남기고, 옛 버전은 수명 주기 규칙이 지울 때까지 남는다 — 그 날 수가 **되돌릴 수 있는 기간**이다.

아래는 표준 S3 API(aws CLI)다. 다른 S3 호환 구현은 `--endpoint-url https://…`를 더한다. 객체 잠금은 **버킷을 만들 때만** 켤 수 있다
(있는 버킷에 켜는 것은 구현마다 다르다).

```bash
B=acme-backup R=eu-central-1
# 1. 객체 잠금 버킷(버전 관리가 함께 켜진다)
aws s3api create-bucket --bucket $B --region $R --create-bucket-configuration LocationConstraint=$R \
  --object-lock-enabled-for-bucket
# 2. 기본 보존: COMPLIANCE(보존 동안 버킷 주인도 그 버전을 지우지 못함). 날 수는 Orbivisor 잠금 정책 이상
aws s3api put-object-lock-configuration --bucket $B --object-lock-configuration \
  '{"ObjectLockEnabled":"Enabled","Rule":{"DefaultRetention":{"Mode":"COMPLIANCE","Days":30}}}'
# 3. 이전 버전은 45일 뒤 지움(되돌릴 수 있는 기간), 혼자 남은 지우기 표식 정리
aws s3api put-bucket-lifecycle-configuration --bucket $B --lifecycle-configuration \
  '{"Rules":[{"ID":"orbivisor-old-versions","Status":"Enabled","Filter":{"Prefix":"orbivisor/"},
    "NoncurrentVersionExpiration":{"NoncurrentDays":45},"Expiration":{"ExpiredObjectDeleteMarker":true}}]}'
# 확인
aws s3api get-bucket-versioning --bucket $B                 # "Status": "Enabled"
aws s3api get-object-lock-configuration --bucket $B         # COMPLIANCE, 30 days
```

- **날 수 고르기.** 수명 주기의 `NoncurrentDays`는 공격을 알아채고 되돌리기까지 걸릴 시간보다 넉넉히(예: 45일). 기본 보존은
  Orbivisor 저장소의 `--immutable-days` 이상이어야 경고가 없다. 보존은 버전을 **쓴 때부터** 세므로 몇 년째 쓰이는 청크(중복 제거)의
  보존은 이미 끝났을 수 있다 — 그 청크를 지켜 주는 것은 키에 `DeleteObjectVersion`이 없다는 것과 수명 주기 기간이다. 그래서 키 권한(아래)이
  핵심이다.
- **공간.** GC가 지운 청크도 이전 버전으로 `NoncurrentDays` 동안 남고, 되돌린 만큼 새 버전이 생긴다. 버킷 크기가 저장소의 STORED보다
  커진다 — 요금에 넣는다.
- **GOVERNANCE**는 `s3:BypassGovernanceRetention`이 있는 사람이 풀 수 있어 Orbivisor가 경고한다. 쓰지 않는다.
- **`Content-MD5`.** 기본 보존이 있는 버킷은 올리기에 `Content-MD5`(또는 체크섬 머리글)를 요구한다(AWS 문서). Orbivisor는 모든 올리기에
  `Content-MD5`를 담는다.
- **SeaweedFS**(GitHub CI `backup-s3`, 4.50)는 위 1·2(`create-bucket --object-lock-enabled-for-bucket`, `put-object-lock-configuration`)를
  같은 aws CLI로 받는다 — CI가 이 버킷으로 보호 상태 읽기와 되돌리기를 시험한다. 수명 주기 규칙(이전 버전 만료)을 SeaweedFS·MinIO·Ceph
  RGW가 지원하는지는 그 구현의 문서로 확인한다. AWS·Wasabi·Ceph RGW는 CI가 아니다 — 위 "S3 호환 저장소"의 손 확인에 아래 되돌리기
  미리 보기(`--dry-run`)를 더한다.

**보호 상태.** 저장소를 만들 때·`backup-store check`·하루 한 번 저장소가 버킷의 `GetBucketVersioning`·`GetBucketObjectLockConfiguration`을
읽어 `status.protection {versioning: enabled|suspended|disabled|unknown, object_lock_mode?: governance|compliance|unknown,
object_lock_days?, checked_at, warning?, warnings?}`에 둔다(로컬 저장소는 없음). `warnings`는 약한 곳의 코드
(`versioning_off`·`versioning_suspended`·`no_object_lock`·`governance`·`retention_shorter`·`unknown` — 웹이 번역한다), `warning`은 같은
차례의 영어 문구다. 경고: `bucket versioning is off: deletes are final`(멈춤이면 `suspended`),
`no default object lock retention: versions can be deleted by anyone with the key`, `object lock is in GOVERNANCE mode: it can be bypassed`,
기본 보존이 저장소 잠금 정책보다 짧음, 키에 읽기 권한이 없어 읽지 못함(`unknown`).

```bash
orbivisorctl backup-store check offsite
# …
# bucket protection: versioning enabled, object lock compliance 30 days
orbivisorctl backup-store list        # PROTECTION: compliance 30d · governance 30d · versioned · unversioned, 경고가 있으면 끝에 (!)
```

### Orbivisor 키의 최소 IAM 정책

Orbivisor 저장소 키에는 객체 읽기·쓰기·버전 없는 지우기와 보호 상태·버전 읽기만 준다. **`s3:DeleteObjectVersion`·`s3:PutBucket*`·
`s3:PutLifecycleConfiguration`·`s3:BypassGovernanceRetention`이 없어야** 키를 빼앗겨도 옛 버전이 남는다. 아래 `Deny`는 다른 정책이 실수로
더 주어도 막는다. 버킷 설정은 Orbivisor 키가 아닌 운영자 계정으로 한다.

```json
{
  "Version": "2012-10-17",
  "Statement": [
    {
      "Sid": "OrbivisorObjects",
      "Effect": "Allow",
      "Action": ["s3:GetObject", "s3:GetObjectVersion", "s3:PutObject", "s3:DeleteObject"],
      "Resource": "arn:aws:s3:::acme-backup/orbivisor/*"
    },
    {
      "Sid": "OrbivisorList",
      "Effect": "Allow",
      "Action": ["s3:ListBucket", "s3:ListBucketVersions"],
      "Resource": "arn:aws:s3:::acme-backup",
      "Condition": { "StringLike": { "s3:prefix": ["orbivisor/*"] } }
    },
    {
      "Sid": "OrbivisorReadProtection",
      "Effect": "Allow",
      "Action": ["s3:GetBucketVersioning", "s3:GetBucketObjectLockConfiguration"],
      "Resource": "arn:aws:s3:::acme-backup"
    },
    {
      "Sid": "NeverDeleteVersionsOrChangeTheBucket",
      "Effect": "Deny",
      "Action": [
        "s3:DeleteObjectVersion", "s3:BypassGovernanceRetention", "s3:PutObjectRetention", "s3:PutObjectLegalHold",
        "s3:PutBucket*", "s3:PutLifecycleConfiguration", "s3:DeleteBucket*"
      ],
      "Resource": ["arn:aws:s3:::acme-backup", "arn:aws:s3:::acme-backup/*"]
    }
  ]
}
```

`acme-backup`·`orbivisor/`는 저장소의 `--bucket`·`--prefix`다(접두사 없는 저장소면 `OrbivisorList`의 `Condition`을 빼고 객체 자원을
`acme-backup/*`로). `CopyObject`(되돌리기의 옛 버전 복사)는 `GetObjectVersion` + `PutObject`로
되고, `HeadObject`는 `GetObject`에 든다. `ListBucketVersions`·`GetObjectVersion`이 없으면 되돌리기만 못 하고, 보호 읽기 둘이 없으면
보호 상태가 `unknown`이고 되돌리기는 409 `store_not_versioned`(`grant s3:GetBucketVersioning to the store key`)다.

### 시점 되돌리기

누군가 Orbivisor의 S3 키로 저장소 객체를 지우거나 덮어썼을 때(②), 버전 관리 버킷의 옛 버전으로 저장소 전체를 공격 앞 시점의 상태로
돌린다(Task `backup-store-recover`). 키마다 그 시점에 있던 버전을 현재로 복사하고(`CopyObject ?versionId` — `DeleteObjectVersion`이
들지 않는다), 그 뒤에 생긴 메타데이터 키(`snapshots/`·`store.json` — 공격자가 쓴 가짜 매니페스트 따위)는 지우기 표식으로 가린다.
청크(`chunks/`)는 가리지 않고 GC에 맡긴다.

- **이 클러스터의 Backup은 가리지 않는다.** `snapshots/<vm>/<backup id>/…`의 backup id가 이 클러스터의 Backup 리소스(어떤 상태든,
  어느 저장소 이름이든)면 그 키는 되살리기만 하고 가리지 않는다(결과의 `skipped_owned`). 가리는 것은 어떤 Backup에도 속하지 않는 키
  (공격자의 쓰레기)뿐이다. 그래서 이른 시점으로 되돌려도 그 뒤의 정상 백업·잠긴 백업을 잃지 않는다. 공격 뒤에 만든 백업이 암호문을
  담았을 수 있으면 의심 표시를 보고 손으로 지운다.
- **`keys/`(escrow)는 되살리기만**(그 뒤에 더한 escrow를 지우지 않는다), **`owner.json`·`gc/`는 건드리지 않는다** — 주인은 지금의
  사실이라, 넘겨받은 뒤 되돌려도 옛 주인으로 돌아가 GC가 멈추지 않는다.
- **멱등.** 지금 버전이 그 시점의 버전과 같은 버전이거나 내용(ETag)이 같으면 그대로 둔다. 실패 뒤 같은 시점으로 다시 하거나 확인 삼아
  한 번 더 해도 다시 복사하지 않는다(COMPLIANCE 보존으로 공간이 겹겹이 묶이지 않는다). 청크도 ETag로 본다 — 공격자가 같은 키에 암호문을
  덮어쓴 청크(제자리 암호화)는 내용이 달라 되살린다. ETag가 MD5가 아닌 버킷(SSE-KMS·SSE-C)은 청크를 다시 복사할 뿐이다.

```bash
# 0. 더 망가지지 않게: 키를 바꾸고(운영자 계정에서 새 키 → Orbivisor에) 백업 작업을 멈춘다
orbivisorctl backup-store set offsite --access-key-id AKIA… --secret-key-file /root/s3-new-secret
orbivisorctl backup job set nightly --enabled false
# 1. 미리 보기(바꾸지 않고 셈) — 공격 바로 앞 시각
orbivisorctl backup-store recover offsite --before 2026-11-29T02:00:00Z --dry-run
# dry run: recovering backup store offsite to 2026-11-29T02:00:00Z would restore 1873 and hide 4 of 1877 keys
# kept 18 key(s) of backups this cluster still has
# would be missing from the store: web-20261128-030000
#   restore snapshots/…/index.json
#   …
# recover with `orbivisorctl backup-store recover offsite --before 2026-11-29T02:00:00Z --confirm offsite`
# 2. 되돌리기(확인 문구는 저장소 이름)
orbivisorctl backup-store recover offsite --before 2026-11-29T02:00:00Z --confirm offsite
# backup store offsite recovered to 2026-11-29T02:00:00Z: restored 1873 and hid 4 of 1877 keys; 12 backup(s) came back, 0 are no longer in the store
# kept 18 key(s) of backups this cluster still has
# missing from the store (locked ones stay ready): web-20261128-030000
# verify the backups now: `orbivisorctl backup-store verify offsite --wait`
# 3. 검증
orbivisorctl backup-store verify offsite --wait
orbivisorctl backup job set nightly --enabled true
```

- **조건.** admin(루트 `backup.lock` — 되돌리기는 잠금을 거두는 것과 같은 힘이라 미리 보기도 같다), S3 저장소(아니면 409
  `store_not_s3`), 버킷 버전 관리 `Enabled`(요청 때 다시 읽음 — 아니면 409 `store_not_versioned`), 이 클러스터가 주인(읽기 전용이면 409
  `store_read_only` — 넘겨받은 뒤 되돌림), 그 저장소를 쓰는 일이 없음(409 `store_busy`: 저장소 Task — GC·검증·scan·다른 되돌리기, 이
  저장소의 백업을 만들거나 지우거나 복사하는 Task, 이 저장소로 옮기거나 복사하는 Task, 만드는 중·받는 중인 백업 — 미리 보기는 읽기만
  하므로 보지 않는다), `--before`는 지난 시각. 되돌리기 둘을 함께 내면 서로를 바쁨으로 보아 뒤의 것이 409다.
- **잠금.** 나열·고르기는 잠금 없이 하고, 적용할 때만 저장소의 쓰기 잠금을 쥔다(저장소 칩 "롤백 중" — `status.gc.purpose:
  recover`). 쥔 뒤 저장소를 쓰는 일을 다시 보고 있으면 Task가 실패한다. **적용하는 동안 그 저장소의 백업 커밋과 원격 받기는 멈춘다** —
  백업 작업을 멈추고 한다. 나열하는 사이 GC가 쓸고 끝났거나(`sweep_epoch`가 오름) 검증이 청크를 `bad/`로 옮겼으면, 고른 결과가 낡아
  (있다고 본 청크가 이미 없다) 적용하지 않고 "… while recover was listing it; recover again"으로 실패한다. 다시 하면 되고, 키가 아주 많은
  저장소라 되풀이되면 그 저장소의 GC·검증 일정을 잠시 멈춘다.
- **끝나면 Backup 리소스를 맞춘다.** 되살린 매니페스트마다 Backup이 없으면 만들고, `failed`였던 Backup은 매니페스트가 돌아왔으면 `ready`로
  되살린다(잠금·의심·복제 기록 그대로 — `backups_revived`, 지난 검증 결과는 공격 뒤 내용을 말하지 않으므로 비운다 — 다시 검증한다).
  잠겨 `ready`로 남았던 Backup의 매니페스트가 돌아오면 남긴 오류 문구를 지운다. 매니페스트가 없는 `ready` Backup(`backups_missing` — 미리 보기도 센다)은
  잠기지 않았으면 `failed`("not in the store after recover to <시각>"), **잠겼으면 `failed`로 만들지 않고** `status.error`에 "missing from
  the store after recover to …"만 적는다(잠금이 그대로라 지우지 못한다 — 검증하고 더 앞이나 뒤의 시점으로 다시 되돌려 본다). 되살린
  매니페스트로 새로 만든 Backup에는 백업 작업(`job`)이 없어 보존 규칙이 지우지 않는다(손으로 지운다). 결과는 저장소 `status.last_recover`
  (웹·CLI가 보임).
- **시각.** `--before`는 이 기계의 시계로 친 시각이고 비교는 S3 서버의 `LastModified`(초 단위)다. 경계에서 몇 초 어긋날 수 있으니 공격
  바로 앞보다 조금 더 앞을 고른다.
- **클러스터를 통째로 잃었을 때.** 새 클러스터에 같은 버킷·접두사를 읽기 전용으로 붙이고(복구 키나 escrow 암호 문구 — 위
  [S3로 DR](#s3로-dr--읽기-전용-붙이기와-넘겨받기)), **넘겨받은 뒤**(`backup-store take-over` — 옛 주인의 하트비트가 24시간 안이면
  `--force`) 되돌린다. 되돌리기 끝의 맞추기가 저장소의 매니페스트마다 Backup 리소스를 만들므로 scan을 먼저 하지 않아도 된다. 그다음 검증·
  복원한다:

```bash
orbivisorctl backup-store create offsite --read-only --s3-endpoint https://s3.eu-central-1.amazonaws.com --region eu-central-1 \
  --bucket acme-backup --prefix orbivisor --access-key-id AKIA… --secret-key-file /root/s3-secret --escrow-unlock-file /root/escrow-pass
orbivisorctl backup-store take-over offsite --force
orbivisorctl backup-store recover offsite --before 2026-11-29T02:00:00Z --dry-run
orbivisorctl backup-store recover offsite --before 2026-11-29T02:00:00Z --confirm offsite
orbivisorctl backup-store verify offsite --wait
```

  공격자가 `keys/`(escrow)까지 지웠어도 그 시점의 버전으로 되살아나지만, 저장소를 붙이려면 그 전에 키가 필요하다 — 복구 키를 클러스터
  밖에 보관한다(위 [암호화와 복구 키](#암호화와-복구-키)).

### 웹 화면

- **보호 › 백업**: 행의 자물쇠(마우스를 올리면 "잠김 ~ 날짜 · 까닭")·"랜섬웨어 의심" 표시, 거르기 "보호 상태"("삭제 잠금"·"랜섬웨어 의심" — 고르면 뜻이 표 위에 보이고 ⓘ에 그림이 있다), 잠긴 백업의 ⋯ "지우기"는
  꺼지고 까닭이 보인다. 행의 **상세 서랍**: 잠금 칸("잠금"·"잠금 연장" — 날 수나 끝나는 날짜, 확인 문구는 백업 이름), 의심 칸(바뀐
  비율·압축률 막대와 평소 값, "오탐으로 표시"). 복원 대화상자는 의심 백업에 경고와 "마지막 깨끗한 백업으로 바꾸기".
- **보호 › 백업 › 백업 저장소**: 저장소 작성기의 [백업 잠금] 패널과 설정의 "불변 기간(백업 잠금)", 저장소 서랍의 **"랜섬웨어 보호" 카드**(저장소가 강제하는
  불변성 예/아니오, 버킷 버전 관리·객체 잠금 모드·기본 보존, 약한 곳, "시점 복구…" — 미리 보기 → 결과 → 저장소 이름 확인).
- **보호 › 백업 — 복구 지점·복구 시험**(계획 108): 머리의 **"복구 지점 검색"**(VM 상세 › 스냅샷·백업에도 — 그 VM으로) — VM·"공격 시각
  이전만"(이 브라우저의 시간대), 새것부터 판정 배지·신뢰도·까닭, 자르는 곳에 "여기부터 위는 의심 뒤" 띠, "권함" 표시, 줄마다 "복원"·
  "격리 복원"·"부팅 검증", 머리에 "후보 차례로 검증(N개)"(권함부터 깨끗한 것 3개). 검증 대화상자는 풀·노드·기다릴 것·기다림 한도(분,
  1~60)·격리 네트워크(원본마다 "버블(자동)"이나 고른 네트워크)·"부팅한 VM을 실행 상태로 유지"다(안정 시간·`allow_routed_networks`는
  서버 기본). **"복구 테스트" 탭**(`?tab=checks`, 루트 `system.read`): 목록(상태·후보·통과한 백업·시작·걸린 시간), 서랍에 시도마다 단계
  막대·시험 VM·게스트 OS·주소·까닭과 "테스트 취소"·"정리"·"운영으로 전환"(네트워크 맵, 확인 문구는 시험 이름)·"콘솔 열기"·지우기.
  백업 표의 "부팅" 칸(마우스를 올리면 시각·까닭), 백업 서랍의 "부팅 검증" 칸(마지막 결과·게스트 OS·"테스트 보기"·"부팅 검증" 단추), 복원
  대화상자의 "격리된 네트워크에서 시작(격리 복원)" 스위치(켜면 이름·보안 그룹·라이브 복원 대신 거품으로 켜 두는 시험). 경보 규칙 조건
  "복구 테스트 실패"(경보에서 그 시험 서랍으로).
- **보호 › 백업 › 정기 복구 테스트**(계획 202, 루트 `cluster.read`): 일정 목록(확인된 VM / 모두, 기한 초과, 다음 실행), "일정 추가"(관리자 — 모든
  VM을 기한 안에 확인할 수 없는 값이면 저장 전에 알림), 서랍에 VM마다 마지막 결과·까닭·"지금 테스트"와 보고서(보기·인쇄·서명된 파일 다운로드).
- **보호 › 백업 › 랜섬웨어 대응**(계획 203): 인시던트(볼 수 있는 VM의 것 — 위험 수준, 격리 상태, 사유. 이름을 누르면 자동 대응의 결과, 복구 순서 세 단계,
  시간 순서의 기록, "VM 격리"·"격리 승인"·"격리 해제"·"인시던트 종료"), VM별 감시 상태(감시하지 못하면 까닭과 할 일), 정책(루트 `cluster.read`, 추가·수정은
  관리자). 열린 인시던트가 있는 VM은 상세 화면 위에도 알린다.
- **스토리지 풀**: 백업 풀의 "잠금 정책"(줄일 수 없다는 경고). 경보 규칙 조건 "의심 백업(랜섬웨어 징후)". "랜섬웨어 보호" 도움말 판에
  위협 세 줄과 권하는 구성.

### 랜섬웨어 대비의 한계

- 로컬 풀 잠금은 ①만 막는다(위). 노드 합류 토큰을 가진 admin은 노드를 더해 ①을 ②로 만들 수 있다(위). 잠금은 노드 시계를 믿는다 —
  시계를 조작하는 공격은 막지 않는다.
- 잠금은 풀 수 없다 — 실수로 길게 잠그면 그 공간은 끝날 때까지 돌아오지 않는다(한도 3650일, 확인 문구).
- 탐지는 저장소 백업만, 문턱은 상수, 기록 3개 전에는 판정 없음. 천천히(백업마다 조금씩) 암호화하는 랜섬웨어나 원래 압축되지 않는 VM은
  잡지 못한다. 백업 안 파일 단위 악성 코드 검사는 하지 않는다.
- 되돌리기는 버전 관리 S3 저장소만. 키에 `DeleteObjectVersion`이 있거나 수명 주기 기간이 지났으면 옛 버전이 없다. Orbivisor는 버킷
  설정을 읽어 보이기만 하고 바꾸지 않는다.
- CI는 SeaweedFS만 — AWS·Wasabi·Ceph RGW의 객체 잠금·되돌리기는 손으로 확인한다.
- 찾기의 자르기는 탐지에 기댄다 — 탐지가 놓친 공격(천천히 암호화, 풀 백업만 있는 VM)은 자르지 못하므로 공격 시각을 알면 `before`를 준다.
- 부팅 검증은 요청할 때만이다. 백업 작업마다 저절로 하는 예약 부팅 검증, 콘솔 화면 갈무리, 게스트 안 스크립트·포트 검사는 없다 —
  "부팅됨"은 OS가 뜨고(에이전트가 답하고) 계속 돌았다는 것이지 앱 데이터가 온전하다는 뜻이 아니다. 격리 복원으로 안을 본다.
- 자동 거품은 SDN(OVN)이 있어야 한다. 없으면 격리 네트워크를 미리 만들어 맵으로 준다. 맵 대상의 격리는 브리지·공급자·라우터·`user`만
  본다.
- 시험 VM은 디스크 전체를 복사하는 보통 복원이다 — 큰 VM은 오래 걸리고 풀 공간을 그만큼 쓴다. 도는 시험은 2개까지, VM 하나씩이다(여러
  VM을 묶은 시험은 DR [시험 장애 조치](#시험-장애-조치)). 원격에 사본만 있는 백업은 그 클러스터에서 시험한다.
- 넘기기는 이름을 바꾸지 않는다(`<vm>-chk` 그대로) — VM은 꺼진 채 남고, 켜기와 원본 정리는 사람이 한다.

## 파일 단위 복원

**파일 단위 복원**(계획 69)은 VM을 통째로 되살리지 않고 백업 안의 파일을 꺼낸다(Proxmox Backup Server의 file restore, Veeam의
FLR과 같은 자리). 백업 하나를 **일회용 도우미 마이크로 VM**에 읽기 전용으로 붙여 디스크 → 파티션(MBR·GPT)·LVM 논리 볼륨 →
파일시스템 → 디렉터리를 웹·CLI·API로 찾아보고, 파일 하나는 그대로, 여러 항목·디렉터리는 **zip**이나 **tar.gz**로 흘려 내려받는다.
고르면 실행 중인 VM 안으로 **게스트 에이전트**를 거쳐 되돌려 쓴다. 디스크를 복원하지 않는다 — 필요한 블록만 백업에서 읽는다.

모든 백업에서 된다: 저장소 백업(평문·암호화, 로컬·S3), 백업 풀의 옛 풀 백업(증분이면 체인 전체를 붙여 그 시점을 봄), 원격에서 받은
사본, 읽기 전용으로 붙인 저장소의 백업(DR 클러스터에서 원본 없이 파일 꺼내기). 백업은 **읽기만** 한다 — 백업 데이터·매니페스트는
바뀌지 않고, 도우미 VM에는 쓰기 가능한 백업 장치가 없다. 이 기능을 쓰지 않는 클러스터·백업은 계획 68과 바이트까지 같다.

클러스터의 모든 노드(위트니스·관찰 노드 포함)에 기능 `file-restore`가 있어야 하고, 아니면 **409** `cluster_upgrading`이다. 기능과
따로, 세션을 여는 노드에는 **도우미 이미지**가 있어야 한다(아래 [도우미 이미지 설치](#도우미-이미지-설치)) — 이미지가 있는 노드가
없으면 **409** `file_restore_unavailable`("install orbivisor-restore-image").

- [찾아보기와 내려받기](#찾아보기와-내려받기)
- [지원하는 디스크와 파일시스템](#지원하는-디스크와-파일시스템)
- [VM으로 되돌려 쓰기](#vm으로-되돌려-쓰기)
- [RHEL·Rocky 게스트 에이전트 설정](#rhelrocky-게스트-에이전트-설정)
- [도우미 이미지 설치](#도우미-이미지-설치)
- [노드 설정 `[file_restore]`](#노드-설정-file_restore)
- [보안 모형](#보안-모형)
- [권한·감사·다른 기능과의 관계](#권한감사다른-기능과의-관계)
- [시간과 속도](#시간과-속도)
- [PBS·Veeam과 견주기 (파일 단위 복원)](#pbsveeam과-견주기-파일-단위-복원)
- [한계와 계획 69가 아직 하지 않는 것](#한계와-계획-69가-아직-하지-않는-것)

### 찾아보기와 내려받기

**세션**은 백업 하나를 붙인 도우미 VM이다. 처음 열면 도우미가 부팅해 디스크를 탐지하고(하드웨어 가속 노드 1~2초, TCG 노드 몇 초 —
[시간과 속도](#시간과-속도)), 같은 사용자가 같은 백업을 다시 열면 열린 세션을 그대로 쓴다. 나열·내려받기·되돌려 쓰기가
**15분** 없으면 닫히고, 열린 지 **8시간**이면 닫힌다(진행 중 내려받기는 끊김). 화면을 떠나도 세션은 열려 있어 돌아와서 다시 쓴다.

**웹**: 보호 › 백업 표(또는 VM 상세의 "백업" 탭)의 행 동작 **"파일 찾아보기"** → 화면 `/backups/<백업 id>/files`. 머리에 상태
칩("시작 중 0:03" → "준비됨", 하드웨어 가속이 없는 노드면 "느린 노드: 1분까지")과 닫힐 때까지 남은 시간, 닫기 단추가 있다. 왼쪽은
디스크마다 묶은 **볼륨 나무**(파일시스템·레이블·크기, 찾아볼 수 없는 볼륨은 흐리게 까닭을 글로), 오른쪽은 **파일 표**(이름·크기·
수정 시각·모드·uid:gid, 심볼릭 링크 대상, 체크 상자, 끝까지 내리면 다음 쪽). **다운로드**는 고른 것이 없으면 지금 폴더 전체를 zip,
일반 파일 하나면 그대로, 여럿·폴더면 zip이고, 메뉴에서 tar.gz(권한·소유자·링크 보존)를 고른다. 화면 구성은
[웹 화면 둘러보기](web-ui.md#파일-찾아보기-화면).

```bash
orbivisorctl backup files open web-20261123-030000 --wait     # 세션을 열고 준비될 때까지(없어도 아래 명령이 열고 기다린다)
# opening a file restore session for backup web-20261123-030000 (the helper VM is booting; this can take a minute)
# file restore session 0190a5b2-… (ready)
orbivisorctl backup files volumes web-20261123-030000
# VOLUME       DISK  KIND            FS           LABEL  SIZE      STATE      NOTE
# disk0p1      0     partition       vfat         -      600.0MiB  unmounted  -
# disk0p2      0     partition       xfs          -      1.0GiB    unmounted  -
# disk0p3      0     partition       LVM2_member  -      38.4GiB   unmounted  LVM physical volume
# lvm/rl/root  0     logical_volume  xfs          -      34.4GiB   unmounted  -
orbivisorctl backup files ls web-20261123-030000 lvm/rl/root:/etc/nginx        # 디렉터리는 끝에 /, 링크는 -> 대상
orbivisorctl backup files ls web-20261123-030000 lvm/rl/root:/etc/nginx -l     # MODE OWNER SIZE MODIFIED NAME
orbivisorctl backup files get web-20261123-030000 lvm/rl/root:/etc/nginx/nginx.conf             # 파일 하나 그대로 → ./nginx.conf
orbivisorctl backup files get web-20261123-030000 lvm/rl/root:/etc/nginx lvm/rl/root:/etc/hosts  # 여럿·디렉터리 → zip
orbivisorctl backup files get web-20261123-030000 lvm/rl/root:/home/app --format tar.gz -O app.tar.gz
orbivisorctl backup files get web-20261123-030000 lvm/rl/root:/var/log/app.log -O - | tail      # -O -는 표준 출력
orbivisorctl backup files sessions                          # 내 열린 세션(--all은 모두 — admin)
orbivisorctl backup files close web-20261123-030000         # 백업 이름(그 백업의 내 세션)이나 세션 id
```

- 경로는 `VOLUME:/경로`이고 볼륨만 주면 그 루트다. 한 번에 고르는 경로는 같은 볼륨이어야 한다. 볼륨 id는 `disk{i}`(파티션 표 없이
  디스크 전체), `disk{i}p{n}`(파티션 번호 — MBR 논리 파티션은 5부터), `lvm/{vg}/{lv}`이고 세션 안에서만 뜻이 있다.
- **`get`의 출력 파일은 `-O`(`--out-file`)다**(`-o`는 전역 출력 형식 `-o json`). 없으면 서버가 정한 이름으로 지금 디렉터리에 쓴다:
  파일 하나는 그 이름, zip·tar.gz는 `<백업>-<마지막 조각>.zip`(여럿·루트면 볼륨 id). 진행은 표준 오류에.
- **형식**: `auto`(기본 — 일반 파일 하나면 `raw`, 아니면 `zip`), `raw`(일반 파일 하나만), `zip`, `tar.gz`. **zip**은 Windows 탐색기가 바로
  열고, 심볼릭 링크·장치·FIFO는 넣지 않는다(풀 때 링크가 대상 밖을 가리키지 않게) — 빠진 것과 읽기 오류 난 파일, 이름을 바꾼 항목
  (UTF-8이 아닌 바이트·`\`·제어 문자는 `%XX`)은 아카이브 끝의 `ORBIVISOR-RESTORE-REPORT.txt`에 적는다. **tar.gz**(pax)는 모드·uid·
  gid·나노초 시각·심볼릭 링크·하드 링크를 그대로 둔다(장치·FIFO는 빼고 보고서) — **권한까지 되살리려면 tar.gz를 받아 root로 푼다.**
- 한 번에 내려받는 항목 수는 `download_max_entries`(기본 100만, 도우미가 건너뛴 항목도 셈)까지, 경로 이름의 합은 256 MiB까지이고
  바이트 한도는 없다(흐름). 한도에 닿으면 받은 데까지로 아카이브를 맺고 보고서 첫 줄에 `stopped: more than …`을 적는다 — 더 작은
  폴더로 나눠 받는다. zip은 한 항목의 이름(경로)이 65,535바이트를 넘으면(깊은 나무) 그 항목과 그 아래를 빼고 보고서에 적는다(tar.gz는
  담는다). 보고서는 처음 1000줄(256 KiB)까지 적고 나머지는 `… and N more line(s)`로 센다. 한 파일의 읽기 오류(S3 끊김·깨진
  블록)는 그 파일만 오류 항목으로 끝내고 보고서에 적는다 — 처음부터 다시 받는다. `raw`는 흐름을 끊는다(`the download was cut off`).
- **멈춘 내려받기는 그 흐름만 기다린다.** 도우미는 흐름마다 4 MiB까지만 앞서 보내고 orbivisord가 받아 쓴 만큼 더 보낸다(통신 규약 판 2).
  그래서 브라우저가 내려받기를 멈추거나 게스트 쓰기가 느려도 같은 세션의 나열·다른 내려받기는 막히지 않고, 멈춘 흐름은 이어 받으면
  계속된다(세션이 열려 있는 동안 — 도는 흐름이 있으면 유휴로 닫지 않는다).
- **API**(태그 `file-restore`, `/api/v1` 아래): `POST /backups/{key}/file-restore` → 202(새로)·200(다시 씀) `{session, task}`,
  `GET /file-restore/sessions[?all=true][&backup=]`, `GET`·`DELETE /file-restore/sessions/{id}`, `GET /file-restore/sessions/{id}/volumes/{volume}/entries?path=…|path_b64=…&cursor=&limit=`
  (볼륨 id의 `/`는 `%2F`, 쪽 크기 기본 200·상한 1000), `…/volumes/{volume}/stat?path=`, `POST /file-restore/sessions/{id}/download-link
  {volume, paths, format, name?}` → `{url, expires_in: 60}`, 그 `url`(`/api/v1` 기준)을 **같은 사용자의 인증으로 60초 안에 한 번** GET.
  두 걸음인 까닭은 큰 zip을 브라우저 메모리에 담지 않고 브라우저 내려받기 관리자에 맡기기 위해서다. 이름이 UTF-8이 아니면 `EntryView.raw`
  (조각의 base64)를 쓰고, 경로 조각은 `{"b64": …}`, 디렉터리는 `path_b64`(조각 바이트를 `/`로 이은 것의 URL-safe base64)로 보낸다.
- **세션 단계**는 Task(`file-restore-session`, 대상 = 세션 id)의 `status.progress.stage`(`booting`·`ready`·`closing`)이고, 보기의
  `phase`는 `booting`·`ready`·`failed`·`closed`다. 실패·닫힘의 까닭(예 `closed after 15 min without use`, `the helper VM exited …`)은
  `error`에 있다. 세션 노드가 아닌 노드의 API로도 나열·내려받기가 된다(노드 사이 RPC로 넘김, 끊으면 도우미 쪽 흐름도 취소).
- **오류 코드**: 400 `invalid_path`(경로 0개·1000개 넘음·잘못된 경로 — 링크를 만들기 전에 본다, `raw`에 일반 파일 아님), 404 `session_not_found`·`volume_not_found`·
  `entry_not_found`, 409 `backup_not_ready`·`backup_busy`·`store_not_ready`·`file_restore_unavailable`·`session_not_ready`·`session_closed`·
  `volume_not_mountable`, 410 `link_expired`, 429 `file_restore_busy`(노드 세션이 꽉 참·세션당 동시 흐름 4), 502 `file_restore_io`
  (백업을 읽지 못함), 413 `file_restore_too_large`(걷기 한도 — 위), 503 `node_unreachable`, 504 `file_restore_timeout`(도우미가 60초 안에
  답하지 않음).
- **세션 목록**(`GET /file-restore/sessions`)도 다른 세션 경로처럼 백업의 `backup.file_restore`를 다시 본다 — 권한을 빼면 목록에서도
  사라진다. `?backup=`에 없는(또는 볼 수 없는) 백업을 주면 404가 아니라 빈 목록이다.

### 지원하는 디스크와 파일시스템

| 종류 | 붙이는 법(늘 `ro,nodev,nosuid,noexec`) | 비고 |
|---|---|---|
| ext2·ext3·ext4 | 저널 재생 → 안 되면 `noload` | |
| XFS(v4·v5) | `nouuid` → 안 되면 `norecovery,nouuid` | 같은 UUID의 XFS 둘(복제한 VM)도 함께 붙음 |
| Btrfs | `subvolid=5` → 안 되면 `rescue=nologreplay` | 최상위를 붙여 모든 하위 볼륨이 디렉터리(`@`, `root` …)로 보임 |
| NTFS | `ntfs3`, `iocharset=utf8` | 빠른 시작·최대 절전으로 더러운 볼륨도 읽기 전용으로 붙음. 압축·스파스 파일 읽음 |
| FAT12/16/32(vfat) | `utf8,shortname=mixed` | EFI 시스템 파티션 포함 |
| exFAT | `iocharset=utf8` | |
| 파티션 | MBR(확장·논리 파티션 포함)·GPT, 파티션 표 없는 디스크 | |
| LVM2 | 선형·줄무늬·미러·thin LV가 따로 볼륨 | PV 자체는 "LVM physical volume" |
| LUKS·BitLocker | 붙이지 않음 | "encrypted (LUKS) — not supported" |
| swap·ZFS·mdraid·ReFS·HFS+·F2FS·Windows 동적 디스크 | 붙이지 않음 | "<종류> — not supported" |

**저널은 재생한다.** 백업은 crash-consistent라(게스트 에이전트 얼리기가 없으면) 저널에 커밋만 된 변경이 있을 수 있다. 원본은 읽기
전용으로 두고 디스크마다 **버리는 qcow2 덮개** 위에 붙여 저널을 재생하므로 최근 파일이 빠지지 않고 백업은 바뀌지 않는다. 재생이
실패하면 재생 없이 붙이고 볼륨에 "journal not replayed — recent changes may be missing"을 단다(웹은 경고 표시). 덮개 합이
`overlay_max_mib`(기본 2 GiB)를 넘으면 세션을 닫는다("the disk overlays grew past N MiB …") — 보통 재생은 수십 MiB다(실측 9.2 MiB). 덮개는 2초마다, 부팅 중(에이전트 인사
전 — 파티션 표·저널은 그때 이미 읽힌다)에도 본다. 파일시스템 고치기(`fsck`)는 하지 않는다.

### VM으로 되돌려 쓰기

고른 파일·디렉터리를 **실행 중인 VM** 안으로 QEMU 게스트 에이전트(`guest-file-open`·`-write`·`-flush`·`-close`)를 거쳐 쓴다(Veeam의
"Restore to original location"과 같은 자리). 대상은 원래 VM이 기본이고 다른 VM도 된다. VM에 게스트 에이전트 채널이 있고
(`orbivisorctl vm set web --guest-agent on` — [게스트 에이전트](vms.md#게스트-에이전트)) 게스트 안에 `qemu-guest-agent`가 돌아야 한다.
자격 증명도 네트워크도 필요 없다.

```bash
orbivisorctl backup files restore web-20261123-030000 lvm/rl/root:/etc/nginx --vm web --to /etc --wait
# restored 3 file(s) (4198 bytes) and 1 directory into VM web:/etc; kept existing files, wrote nginx.conf.restored-20261124-101500; owners, modes and times were not restored
orbivisorctl backup files restore web-20261123-030000 lvm/rl/root:/etc/hosts --vm web --to /etc --conflict overwrite
orbivisorctl backup files restore win-20261123-030000 disk0p2:/Users/kim/Documents/report.docx --vm win --to 'C:\restored'
```

- **충돌**(`--conflict`, 기본 `keep`): `keep` — 있는 파일은 그대로 두고 `<이름>.restored-YYYYMMDD-HHMMSS`(UTC, 그것도 있으면 `-2` …)로
  옆에 쓴다. `skip` — 있는 파일은 건너뛴다. `overwrite` — 임시 `<이름>.orbivisor-<task>`에 다 쓴 뒤 `mv -f`로 바꿔 넣는다(쓰다 끊겨도
  원래 파일은 그대로). 대상이 있는지는 게스트 에이전트로 읽기로 열어 본다 — **없다고 확실할 때만**(Linux `No such file or directory`·
  `Not a directory`, Windows 오류 2·3) 없는 것으로 보고, 읽기로 열 수 없으면(SELinux·Windows 공유 잠금 …) 어느 정책이든 그 파일을
  `cannot tell whether it exists in the guest: …`로 실패로 적고 쓰지 않는다(있는 파일을 비우지 않게).
- **디렉터리 만들기와 `overwrite`는 `guest-exec`도 있어야 한다**(Linux `/bin/mkdir -p --`·`/bin/mv -f -T --`·`/bin/rm -f --`를 argv로 —
  셸 없음, Windows는 PowerShell `-EncodedCommand`에 경로를 작은따옴표 글자로). 에이전트가 `guest-exec`를 막으면 이미 있는 대상 디렉터리
  바로 아래에 파일만 쓸 수 있다 — 디렉터리를 고르면 **400** `guest_mkdir_unavailable`, `overwrite`면 **400** `guest_overwrite_unavailable`.
  파일 쓰기(`guest-file-*`)를 막으면 **409** `guest_agent_restricted`(RHEL·Rocky의 기본 — [다음 절](#rhelrocky-게스트-에이전트-설정)).
- **대상 디렉터리**(`--to`): Linux는 `/`로 시작하는 절대 경로, Windows는 `C:\…`(UNC 없음). `.`·`..`·빈 조각은 받지 않고 Windows는 금지
  문자·예약 이름(`CON`·`NUL`·`COM1` …)과 260자 넘는 경로를 거절한다(**400** `invalid_target_dir`, 항목이면 건너뛰고 결과에). 심볼릭 링크·
  장치는 건너뛰고, UTF-8이 아닌 이름도 건너뛴다(그런 파일은 tar.gz로 받는다).
- **소유자·모드·시각·ACL·xattr은 되돌리지 않는다.** 만든 파일은 에이전트의 사용자(Linux root, umask 따름) 것이다 — 결과 문구에
  "owners, modes and times were not restored"가 붙는다. 권한이 중요하면 tar.gz로 받아 푼다.
- **한도**: 한 번에 `guest_max_files`(1만 개)·`guest_max_bytes`(4 GiB) — 미리 알 수 없어 넘는 순간 멈추고 실패한다(이미 쓴 파일은 남고
  결과에 목록). 한 파일이 실패하면(거절된 열기·쓰기, 백업 읽기 오류) 다 쓰지 못한 그 파일을 지우고(`guest-exec`가 없으면 남기고 결과에)
  이어 가며, 하나라도 실패하면 Task는 실패다. 속도는 초당 1~3 MB 안팎이다(1 MiB마다 에이전트 잠금을 쥐고 놓아 게스트 정보 수집·
  얼리기를 오래 막지 않음).
- **Task**는 `file-restore-to-guest`(대상 = VM, 세션 노드에서 돎)이고 `status.progress.stage = writing`·`done_bytes`로 진행을 본다.
  성공해도 결과 문구는 `status.error`(경고)에 있다 — 웹은 작업 알림, CLI는 `--wait`로 보인다. 지금은 Task를 취소하는 API가 없다.
  세션이 닫히거나 Task가 버려지면 지금 쓰던 파일을 닫고 지운다.
- **API**: `GET /vms/{key}/guest/restore-caps` → `{os, file_write, exec, reason?}`(VM `system.read`, 꺼진 VM 409 `vm_not_running`, 에이전트
  없음 409 `guest_agent_unavailable`), `POST /file-restore/sessions/{id}/restore-to-vm {volume, paths, vm, target_dir, conflict}` → 202 Task.
  웹의 "VM으로 복원" 대화상자는 VM을 고를 때마다 restore-caps를 물어 막힌 선택을 까닭과 함께 끈다.
- **Windows 게스트**는 CI에 Windows 이미지가 없어 손으로 확인한다: VirtIO 드라이버 ISO의 guest agent를 설치하고 VM의 게스트 에이전트를
  켠 뒤, (1) restore-caps가 `{"os": "windows", "file_write": true, "exec": true}`인지, (2) 폴더 하나를 `--to 'C:\restored'`로 되돌려
  쓰고 탐색기에서 내용을 보는지, (3) 같은 파일을 `keep`으로 다시 써 `.restored-…` 파일이 생기는지, (4) `overwrite`로 바꾼 뒤
  `C:\restored`에 `.orbivisor-` 임시 파일이 남지 않았는지 본다.

### RHEL·Rocky 게스트 에이전트 설정

RHEL·Rocky·AlmaLinux의 `qemu-guest-agent`는 **기본으로 파일 읽기·쓰기와 `guest-exec`를 막는다**. 막혀 있으면 웹 대화상자가
"the guest agent blocks guest-file-* (the default on RHEL/Rocky: allow them in /etc/sysconfig/qemu-ga)"를 보이고 API는 409
`guest_agent_restricted`다. **게스트 안에서** `/etc/sysconfig/qemu-ga`의 설정을 바꾸고 에이전트를 다시 시작한다. 설정 줄은 판마다
다르다 — 파일을 열어 어느 꼴인지 본다.

```bash
# 게스트 안(root). 지금 허락 목록·막는 목록 보기
grep -E '^(FILTER_RPC_ARGS|BLOCK_RPCS|BLACKLIST_RPC)' /etc/sysconfig/qemu-ga
# (1) RHEL·Rocky 9·10 꼴 — FILTER_RPC_ARGS="--allow-rpcs=guest-sync-delimited,…"(허락 목록): 쓰기 넷과 exec 둘을 더한다
sed -i '/^FILTER_RPC_ARGS=.*--allow-rpcs=/ s/"$/,guest-file-open,guest-file-write,guest-file-flush,guest-file-close,guest-exec,guest-exec-status"/' /etc/sysconfig/qemu-ga
# (2) 옛 꼴 — BLACKLIST_RPC=guest-file-open,…(또는 BLOCK_RPCS, 막는 목록): 그 줄에서 위 여섯 이름을 지운다
systemctl restart qemu-guest-agent
```

- 파일만 되돌려 쓸 것이면 `guest-file-open`·`-write`·`-flush`·`-close` 넷이면 된다. 디렉터리 만들기와 `overwrite`는 `guest-exec`·
  `guest-exec-status`도 필요하다. **`guest-exec`는 게스트 안 root로 아무 명령이나 돌리는 권한이다** — Orbivisor는 `mkdir`·`mv`·`rm`만
  argv로 부르지만, 에이전트 채널에 닿는 쪽(VM의 `vm.config`를 가진 사람·노드 root)을 믿을 때만 연다.
- 바꾼 뒤 확인: `GET /api/v1/vms/web/guest/restore-caps`가 `"file_write": true`(와 `"exec": true`). 에이전트 정보는 1분마다 다시 묻고
  restore-caps는 요청할 때 묻는다.
- SELinux가 에이전트의 쓰기를 막으면 그 파일 열기가 거절로 끝나 Task 결과에 남는다(`ausearch -m avc -c qemu-ga`로 확인). 이 절의 설정
  줄은 RHEL 계열 꾸러미의 일반적인 모양이고 실제 RHEL 게스트로 시험하지 않았다(막힘은 가짜 에이전트의 `supported_commands`로 시험).

### 도우미 이미지 설치

도우미 이미지는 Debian 13 커널(잠금 파일로 해시를 못 박은 꾸러미)과 우리 initramfs(정적 Rust 에이전트가 PID 1, Debian의 `lvm`·
`blkid`, 고른 커널 모듈)다. 셸·busybox·네트워크는 없다. 노드마다 `[file_restore] image_dir`(기본 Linux `/usr/share/orbivisor/restore`,
macOS `{data_dir}/restore-image`) 아래 `<arch>/`에 커널(x86_64 `vmlinuz`, aarch64 `Image`)·`initrd.img`·`manifest.json`이 있어야 한다.
orbivisord는 시작할 때와 그 뒤 1분마다 `manifest.json`이 바뀌었으면 파일 해시와 통신 규약 판, **이미지 판이 이 orbivisord의 판과 같은지**를 보고,
지나면 노드 상태에 알린다(`NodeStatus.file_restore` — 이미지 판·아키텍처·가속·세션 수). 지나지 못하면 로그에 한 줄(`file restore
disabled: no helper image in /usr/share/orbivisor/restore/x86_64` 따위)을 남기고 그 노드는 세션을 받지 않는다 —
다른 노드에 이미지가 있으면 거기서 연다. 다시 시작할 필요는 없다.

- **Debian·Ubuntu(deb, amd64)**: `orbivisor-restore-image` 꾸러미(약 20 MB — 커널 12 MB·initrd 7 MB, `/usr/share/orbivisor/restore/x86_64/`)를 `orbivisor`가
  `Recommends:`로 둔다 — apt 기본 설정이면 함께 깔린다. 아니면 `apt install orbivisor-restore-image`. `Depends: orbivisor (= 판)`이라
  업그레이드 때 함께 올라간다. GPL 바이너리의 출처는 `/usr/share/doc/orbivisor-restore-image/debian.lock`(snapshot.debian.org의 같은 판).
- **Rocky(RPM, 업데이트 묶음)**: 0.1.65부터 `orbivisor` RPM 안에 있다. 업그레이드하면 이미지도 함께 바뀌므로 할 일이 없다. GPL 바이너리의 출처는
  `/usr/share/doc/orbivisor/restore-image/debian.lock`이다.
- **소스 빌드 노드(aarch64 포함)**: 노드의 소스 트리(orbivisord를 빌드한 것과 **같은 판**)에서 빌드해 기본 자리에 둔다. bsdtar·zstd·
  python3·curl과 musl 타깃이 필요하다(에이전트는 `rust-lld`로 C 툴체인 없이 빌드됨). 받은 deb은 `~/.cache/orbivisor-restore-image`에
  두고(아키텍처마다 약 115 MB) 다음 빌드에 다시 쓴다.

  ```bash
  sudo dnf install bsdtar zstd python3 curl
  rustup target add aarch64-unknown-linux-musl                 # x86_64 노드면 x86_64-unknown-linux-musl
  sudo install -d -o "$USER" /usr/share/orbivisor/restore/aarch64
  packaging/restore-image/build.sh --arch aarch64 --out /usr/share/orbivisor/restore/aarch64
  # build-restore-image: /usr/share/orbivisor/restore/aarch64: Image … bytes, initrd.img … bytes
  orbivisorctl node get svc01 | jq .status.file_restore      # {"image_version": "orbivisor 0.1.0 lock-…", "arch": "aarch64", "accel": "tcg", …}
  ```

  orbivisord를 `ORBIVISOR_VERSION`을 주고 빌드했으면 같은 값을 `--version`으로 준다(이미지 판 `orbivisor <판> lock-<debian.lock 해시 앞 12자>`가
  orbivisord 판으로 시작해야 한다). **orbivisord를 올릴 때마다 이미지도 다시 빌드한다** — 판이 다르면 그 노드는 알리지 않는다(굴려 올리는 동안은
  올린 노드에서만 세션이 열린다). 빌드 결과는 같은 입력이면 바이트까지 같다(zstd 판이 같을 때).
- **macOS(개발)**: 같은 스크립트를 `--out <data_dir>/restore-image/aarch64`로. HVF로 돈다(권한 내림·sandbox는 없다 — 개발용).
- **설치 ISO**는 아직 이미지 꾸러미를 넣지 않는다(설치 뒤 `apt install orbivisor-restore-image`). arm64 deb은 없다.

### 노드 설정 `[file_restore]`

`orbivisord.toml`의 `[file_restore]`(모두 생략 가능, 모르는 키는 시작 실패):

| 키 | 기본 | 뜻 |
|---|---|---|
| `image_dir` | Linux `/usr/share/orbivisor/restore`, macOS `{data_dir}/restore-image` | 도우미 이미지(`<arch>/manifest.json` …) |
| `max_sessions` | 4 | 노드당 세션(0이면 이 노드는 세션을 받지 않음, 64까지) |
| `memory_mib` · `vcpus` | 512 · 2 | 도우미 VM(128~16384 MiB · 1~16). systemd scope의 `MemoryMax`는 메모리 + 256 MiB |
| `boot_timeout_secs` | 300 | 에이전트 인사까지(10~3600 — TCG 노드를 생각해 넉넉히) |
| `idle_minutes` · `max_hours` | 15 · 8 | 쓰지 않으면 닫음(1~10080) · 세션 최대 시간(1~168) |
| `overlay_max_mib` | 2048 | 디스크 덮개 합(저널 재생이 쓰는 곳, 64 이상) |
| `run_as` | `nobody` | 도우미 QEMU가 디스크·소켓을 연 뒤 내려갈 사용자(Linux, orbivisord가 root일 때). `""`이면 내리지 않음 |
| `guest_max_bytes` · `guest_max_files` | 4 GiB · 10000 | VM으로 되돌려 쓰기 한 번의 상한 |
| `download_max_entries` | 1000000 | zip·tar.gz 내려받기와 VM으로 되돌려 쓰기 한 번의 항목 수 상한(건너뛴 항목도 셈) |

모든 키의 주석 달린 예시는 `/usr/share/orbivisor/orbivisord.toml.example`의 `[file_restore]`에 있다.

```toml
[file_restore]
max_sessions = 2       # 작은 노드
memory_mib = 1024      # 큰 Btrfs·XFS 메타데이터
```

### 보안 모형

백업 안 파일시스템은 **믿을 수 없는 입력**이다(테넌트가 만든 디스크, 랜섬웨어가 망가뜨린 디스크). 그래서 호스트 커널도 orbivisord도 그것을
해석하지 않는다 — 해석은 세션마다 새로 띄우고 버리는 도우미 VM의 커널이 한다(PBS의 restore VM과 같은 길). 그 커널이 뚫려도 공격자는
**그 세션의 백업 디스크만 읽을 수 있는 네트워크 없는 VM** 안에 있고, 그 뒤에 벽이 차례로 있다:

| 벽 | 무엇을 막나 |
|---|---|
| 게스트 커널·에이전트 | 마운트는 늘 `ro,nodev,nosuid,noexec`. 에이전트가 PID 1(셸 없음)이라 게스트 안에 다른 프로그램이 돌지 않고, `lvm`·`blkid`는 argv로만 부른다. 경로는 조각마다 `O_NOFOLLOW`로 따라가 심볼릭 링크로 볼륨 밖에 나가지 못한다 |
| QEMU 장치 면 | virtio-blk(디스크)·virtio-serial 하나(통신)·직렬 콘솔(로그 파일)·virtio-rng만. **네트워크·화면·USB·9p·virtiofs 없음**(`-nodefaults -no-user-config -net none -display none`) |
| QEMU 프로세스 | Linux systemd면 `orbivisor-fr-<id>.scope`(`MemoryMax`·`TasksMax=64`·`CPUQuota` vCPU × 100%), orbivisord가 root면 디스크·소켓을 연 뒤 `-run-with user=nobody`(옛 QEMU `-runas`)로 내려감 — 내릴 수 없는 QEMU면 세션이 실패한다(몰래 root로 돌리지 않음). seccomp를 넣어 빌드한 QEMU면 `-sandbox on,obsolete=deny,spawn=deny,resourcecontrol=deny`(내리지 않을 때는 `elevateprivileges=deny`까지 — 내릴 때 그것을 걸면 QEMU 자신의 setuid가 막힌다). svc01 Rocky `qemu-kvm`에서 Uid 65534·Seccomp 2를 확인했다. upstream QEMU를 seccomp 없이 빌드했으면 sandbox는 없다 |
| 백업 원본 | QEMU `read-only=on`. 저장소 백업은 orbivisord 안 NBD 서버(쓰기는 `EPERM`)를 세션 디렉터리의 0600 유닉스 소켓으로, 옛 풀 백업은 qcow2를 읽기로 연다. 도우미가 덮개를 아무리 써도 백업은 그대로다 |
| orbivisord 쪽 통신 규약 | 프레임·이름(1024바이트)·경로 깊이(256)·링크 대상(4096)·볼륨 수(256)·쪽 항목(1000)·걷기 항목(건너뜀 포함)·걷기 경로 바이트(256 MiB)에 상한, 흐름마다 받을 몫 4 MiB(넘겨 보내면 위반 — orbivisord가 흐름마다 쌓는 메모리가 이것으로 묶인다), 선언한 크기와 데이터가 다르면 그 흐름 오류, 첫 답·데이터 사이 60초(세 번 이어지면 세션 닫음). 어긋나면 세션을 닫는다(`agent protocol violation: …` — 걷기 한도는 그 흐름만 끝낸다). 보고서·결과 문구는 처음 몇 줄만 들고 나머지는 센다. 게스트가 보낸 글은 로그·감사에서 제어 문자를 이스케이프하고 자른다 |
| 아카이브 | zip·tar.gz 작성기가 깊이 우선 차례를 다시 본다 — 부모는 앞서 받은 디렉터리, 같은 경로는 한 번, 절대 경로·`..` 없음, zip 이름은 65,535바이트까지. zip에는 링크를 넣지 않는다. 그래서 받은 아카이브를 풀어도 대상 디렉터리 밖에 아무것도 생기지 않는다. zip은 끝에 쓸 이름 목록(중앙 디렉터리)을 들고 있으므로 바꾼 이름(`%XX`) 기준 이름 장부가 256 MiB에 닿으면 거기서 맺는다(보고서 맨 앞 `stopped: the zip's list of names reached …` — tar.gz로 받거나 나누어 받는다). 노드 사이로 흘리는 조각은 256 KiB 이하 |
| 게스트로 되돌려 쓰기 | 이름은 백업에서 온 믿을 수 없는 값이라 셸을 거치지 않고(argv, Windows는 인코딩한 스크립트와 작은따옴표 글자), 조각마다 OS 규칙으로 거른다. 덮어쓰기는 임시 파일 뒤 이름 바꾸기 |

- **암호화 저장소의 키는 orbivisord를 떠나지 않는다.** orbivisord가 청크를 받아 풀고 평문 블록을 NBD로 도우미에 준다(`backup-serve` 헬퍼를 쓰지
  않음 — 세션은 orbivisord와 생애를 같이한다). 도우미는 평문을 보지만 그것은 사용자가 지금 열람하려는 바로 그 데이터다.
- **내려받기 링크**는 32바이트 무작위 토큰, 60초·한 번만, 그리고 GET 때 **같은 사용자의 인증을 다시 본다** — 링크가 새어도 남이 쓰지
  못한다(다른 사용자 403, 쓴·지난 링크 410). 응답은 `Cache-Control: no-store`.
- **열린 세션의 요청마다 권한을 다시 본다** — 권한을 빼면 다음 요청부터 403이고 세션은 유휴로 닫힌다. 다른 사용자의 세션은 보이지
  않는다(루트 `cluster.admin`만 `--all`로 보고 닫음).
- **남은 것 치우기**: 세션을 닫거나 도우미가 죽으면 QEMU(Shutdown → SIGTERM → SIGKILL)·scope·세션 디렉터리 둘(`{run_dir}/file-restore/<id>`,
  `{data_dir}/file-restore/<id>` — 덮개·콘솔 로그)을 지운다. orbivisord가 죽었다 뜨면 시작할 때 제 두 디렉터리에 남은 세션의 도우미(명령줄에
  `orbivisor-fr-<id>`가 있는 프로세스만)·그 세션의 `orbivisor-fr-<id>.scope`·두 디렉터리를 치운다 — 같은 호스트의 다른 orbivisord(다른 `run_dir`)의
  도우미는 건드리지 않는다.
- **도우미는 모두 같은 사용자(`run_as`, 기본 `nobody`)로 돈다.** 한 도우미의 커널을 뚫고 QEMU 프로세스까지 빠져나오면 같은 노드의
  다른 도우미(와 `nobody`로 도는 다른 데몬)에 신호를 보낼 수 있다(다른 세션의 덮개·소켓은 root의 0700 디렉터리 안이라
  열지 못한다). `nobody`로 도는 다른 데몬과 떼려면 `run_as`를 도우미 전용 시스템 사용자(`useradd -r -s /usr/sbin/nologin
  orbivisor-fr`)로 바꾼다. 세션끼리 떼는 세션마다의 uid는 아직 없다(다음 계획).
- **되돌려 쓰기 Task의 결과 문구에는 파일 이름이 있다.** 되돌려 쓴·건너뛴·실패한 경로를 처음 10개까지 적고(`… and N more`), 그
  Task의 주인은 대상 VM이다. 그래서 그 VM(폴더)에 `system.read`만 있는 사용자도 `backup.file_restore` 없이 그 이름들을 Task 목록에서
  본다. 그 파일은 이미 VM 안에 있으므로 받아들인 것이지만, 이름 자체가 민감한 백업이면 되돌려 쓸 VM의 읽기 권한을 함께 따져 본다.
- **macOS 노드**는 HVF 자식 프로세스로 돌고 권한 내림·sandbox·scope가 없다 — 개발용이다.

### 권한·감사·다른 기능과의 관계

| 일 | 필요한 것 |
|---|---|
| 세션 열기·나열·내려받기·닫기(자기 세션) | 백업 `backup.file_restore`(백업의 주인 = VM, 지운 VM이면 백업 때 폴더) |
| 세션 Task·되돌려 쓰기 Task 보기(`GET /tasks/{id}`, `--wait`) | 세션 Task는 백업, 되돌려 쓰기 Task는 대상 VM의 `system.read` — 폴더에만 권한이 있어도 따라간다 |
| 남의 세션 보기(`--all`)·닫기 | 루트 `cluster.admin` |
| VM으로 되돌려 쓰기 | 백업 `backup.file_restore` + 대상 VM `vm.config` |
| restore-caps 보기 | 대상 VM `system.read` |

**`backup.file_restore`는 새 권한이고 내장 `operator`에 들어 있지 않다**(통째 복원 `backup.restore`와 따로 — 파일 꺼내기는 폴더·풀·할당량
문이 없는 데이터 읽기다). `admin`은 가진다. 헬프데스크에게 파일 꺼내기만 맡기려면 사용자 정의 역할을 만든다
([공간과 권한](folders.md#사용자-정의-역할)):

```bash
orbivisorctl role create helpdesk-files --privileges system.read,backup.file_restore --description "백업에서 파일 꺼내기"
orbivisorctl grant add --group helpdesk --role helpdesk-files --on /teamA
```

역할·토큰 범위에 `backup.file_restore`를 쓰는 것도 모든 노드에 기능 `file-restore`가 있어야 한다(아니면 409 `cluster_upgrading` — 옛 노드는
이 이름을 몰라 권한 판단이 노드마다 달라지므로).

- **감사**: `backup file-restore open web-20261123-030000 (session 0190a5b2, node node1)`, `… download-link … disk0p1:/etc/hostname (auto)`,
  `backup file-restore download web-… lvm/rl/root:/etc (zip, 12 entries, 3.1 MiB)`(흐름이 끝날 때 — 끊기면 `interrupted after …`, 실패면
  `failed after …`), `backup file-restore to-vm web-… disk0p1:/etc → vm web:/srv (keep)`, `… close …`. 경로는 처음 5개 + `and N more`,
  이름은 제어 문자 이스케이프·200자. 유휴·최대 시간·도우미 죽음으로 스스로 닫힌 것은 요청이 아니라 감사가 아니고 Task 결과에 남는다.
- **백업 지우기**: 세션이 열린 백업은 **409** `backup_in_use`("a file restore session is open …"). `orbivisorctl backup delete B --force`는
  그 백업의 세션을 모두(누가 열었든) 닫고 지운다(증분의 부모라 거절할 지우기는 세션을 닫지 않는다). 여는 요청과 지우기가 엇갈리면
  세션 Task가 시작할 때 지우는 중인 백업을 다시 보고 실패한다. **보존**(백업 작업)은 세션이 열린 백업을 그 틱에 건너뛰고 세션이 닫힌 뒤 다음 틱에 지운다.
  저장소 GC는 세션과 무관하다(지우지 않은 백업의 청크는 표시됨).
- **할당량**: 세션은 폴더 할당량에 세지 않는다 — 볼륨·VM·백업을 만들지 않고, 노드 자원(메모리·덮개)은 노드 한도가 지킨다.
- **노드 선택**: 이미지가 있고 온라인이고 자리가 있으며 백업을 읽을 수 있는 노드(저장소 백업은 저장소에 닿는 노드, 풀 백업은 그
  풀을 읽는 노드 — 공유가 아닌 dir 풀이면 백업을 쓴 노드) 가운데 **API를 받은 노드** → 세션이 적은 노드 → 가속(KVM·HVF)이 TCG보다 →
  이름 차례. 유지보수 노드는 뺀다. **노드 비우기**(drain)는 그 노드의 세션을 닫는다.
- **라이브 복원 중인 백업**도 열 수 있다(둘 다 읽기만). 세션은 VM이 아니라 HA·마이그레이션 대상이 아니다. 노드가 죽거나 orbivisord가 다시
  뜨면 세션은 실패로 끝나고(이어 가지 않는 Task) 다시 연다. 위트니스는 세션을 받지 않는다.

### 시간과 속도

계획 69에서 잰 값(도우미 QEMU 시작 → 에이전트 인사, 흘리기는 받기만):

| 곳 | 부팅 | 흘리기 |
|---|---|---|
| Apple Silicon Mac(HVF, Homebrew QEMU) | 1.2~1.3초(고정물 디스크 11개) | 227 MB/s |
| svc01(Rocky 10 aarch64, TCG, QEMU 10.1) | 2.9~3.1초 | 88 MB/s(upstream QEMU)·109 MB/s(Rocky `qemu-kvm`) |
| x86_64 TCG(이 Mac, 탐침) | 7.0초 | — |
| x86_64 KVM(GitHub `file-restore`) | 1.7초(디스크 1개)·2.1초(13개) | 481 MB/s |
| x86_64 강제 TCG(GitHub `file-restore`) | 8.4초(1개)·8.9초(13개) | 35 MB/s |

웹·CLI에서 세션 열기는 이 부팅에 탐지(0.2~0.9초)와 Task 시작이 더해진다. 흘리기는 virtio-serial이라 TCG에서는 CPU에 묶인다.
VM으로 되돌려 쓰기는 게스트 에이전트의 1 MiB 쓰기마다 왕복이 있어 **초당 1.5~2.5 MB**(svc01 TCG·이 Mac HVF, 3 MiB 파일)이고, 작은
파일 하나는 0.5~0.8초다 — 큰 것은 내려받아 다른 길로 옮긴다.

### PBS·Veeam과 견주기 (파일 단위 복원)

| | Orbivisor | Proxmox VE + PBS | Veeam B&R |
|---|---|---|---|
| 격리 | 세션마다 네트워크 없는 도우미 마이크로 VM(Debian 커널, 정적 Rust 에이전트), scope·권한 내림·sandbox | restore VM(같은 길) | Windows 마운트 서버 / Linux 도우미 어플라이언스 |
| 파일시스템 | ext2/3/4·XFS·Btrfs·NTFS·FAT·exFAT, MBR·GPT·LVM(thin 포함), 저널 재생(버리는 덮개) | 비슷한 범위 | 넓음(ReFS 등) |
| 백업 종류 | 저장소 백업(암호화·S3 포함)·옛 풀 백업 체인·받은 사본·읽기 전용 저장소 | PBS 백업 | Veeam 백업 |
| 내려받기 | 파일 그대로·zip·tar.gz(pax, 권한·링크), 흘려 보냄, 일회용 링크 | zip·tar.zst | 탐색기 복사·내려받기 |
| VM으로 되돌리기 | 게스트 에이전트(자격 증명 없음, keep·skip·overwrite) | 없음(내려받기) | 게스트 자격 증명으로 원래 자리(Windows·Linux) |
| 따로 둘 서버 | 없음(클러스터 노드가 함, 이미지 꾸러미 하나) | PBS | 백업 서버·마운트 서버 |
| 없는 것 | 카탈로그·이름 검색, LUKS·BitLocker, 권한 되돌리기 | — | — |

PBS·Veeam 칸은 공개 문서의 일반적인 값이고 이 저장소에서 확인한 것이 아니다.

### 한계와 계획 69가 아직 하지 않는 것

- **카탈로그·이름 검색이 없다** — 백업마다 열어 디렉터리로 찾는다. 백업 사이 차이, 파일 미리 보기(텍스트·이미지)도 없다.
- **LUKS·BitLocker·ZFS·ReFS·HFS+·F2FS·mdraid·Windows 동적 디스크·저장소 공간**은 알아보기만 하고 열지 않는다. 같은 VG UUID를 가진 LVM
  디스크 둘(복제한 VM의 디스크를 한 백업에)은 확인하지 않았다.
- **첫 세션은 부팅을 기다린다**(TCG 노드 몇 초 — 세션 다시 쓰기·유휴 15분으로 덜어 냄). TCG에서 흘리기는 CPU에 묶인다.
- **되돌려 쓰기**는 권한·소유자·시각·ACL을 되돌리지 않고, 실행 중인 VM만, 게스트 에이전트가 허락할 때만(RHEL·Rocky는 설정 필요),
  `guest-exec` 없으면 있는 디렉터리 바로 아래 파일만 된다. 속도는 초당 몇 MB다. Task 취소 API가 없다. 꺼진 VM 디스크에 직접 쓰기,
  ISO로 묶어 꽂기는 없다. Windows 게스트는 손 확인만.
- **zip**은 심볼릭 링크·장치·FIFO를 넣지 않는다(보고서 항목). 읽기 오류 난 파일은 오류 항목으로 남는다.
- **이미지 배포**: deb는 amd64만, Rocky·소스 노드·macOS는 빌드 스크립트, 설치 ISO에는 아직 없다. orbivisord를 올릴 때 이미지도 같은 판이어야 한다.
- **macOS 노드**는 권한 내림·sandbox·scope가 없다(개발용).
- 실행 중인 VM의 디스크·스냅샷·복제본 찾아보기, 세션 공유, 내려받기 대역폭 제한, 더 빠른 부팅(따뜻한 도우미)은 다음 계획이다.

## 원격 클러스터

다른 Orbivisor 클러스터를 원격(`Remote`)으로 등록하면 이 클러스터에서 그 클러스터의 상태(노드·VM 수, 버전, CPU·메모리)를
보고, 그 클러스터의 API를 이 클러스터를 거쳐 부를 수 있다(VM 목록, 시작·정지 등). 두 클러스터는 대등하다: 어느 쪽도
다른 쪽의 멤버가 아니고 Raft를 함께 쓰지 않는다. 서로 보려면 양쪽에서 따로 등록한다.

- **권한은 두 번.** 원격은 이 클러스터의 리소스라 로그인한 누구나(viewer 이상) 보고, admin만 등록·고치기·지우기·새로
  모으기를 한다(operator도 **403**). 원격 클러스터 쪽에서 할 수 있는 일은 등록할 때 넣은 그 클러스터의 API 토큰 주인의
  역할이 다시 정한다. 원격 클러스터에서 viewer 사용자로 만든 토큰을 등록하면 이 클러스터의 admin도 그곳에서는 읽기만
  한다(바꾸는 요청은 원격의 **403**이 그대로 온다). API 토큰은 만든 사용자의 역할을 그대로 가지므로, 원격에 필요한 만큼의
  역할(VM을 시작·정지하려면 보통 operator — admin 토큰은 쓰지 않는다)로 사용자를 따로 만들고 그 사용자로 토큰을 만든다.
- **지문으로 믿기.** 원격과의 TLS는 원격 클러스터의 CA 하나만 믿는다(시스템 루트는 쓰지 않는다). 그 CA는 등록할 때
  원격의 `GET /api/v1/cluster/ca`에서 받아 준 지문(`sha256:…`)과 같고 정확히 인증서 하나인지 확인한 뒤 원격과 함께
  저장한다(덧붙인 다른 CA를 믿게 되지 않게 둘 이상이면 받지 않는다). 그 뒤로 노드는 연결할 때 CA를 다시 받지 않고 저장한
  것만 믿는다(재시작한 노드도). 지문은 원격 클러스터 노드의 `orbivisorctl cluster status`(`CA fingerprint:` 줄)나 웹 클러스터
  화면, `cluster init` 출력에서 확인한다. 호스트 이름은 확인하지 않는다(노드 인증서의 이름은 노드마다 다르므로 그 CA가
  서명했는지와 기간만 본다). 원격 클러스터의 CA가 바뀌면(클러스터를 새로 만듦) `orbivisorctl remote set <이름> --ca-fingerprint
  <새 지문> --token-file <파일>`로 고칠 때까지 닿지 않는다.
- **등록할 때의 확인**(이 순서, 하나라도 실패하면 저장하지 않는다): 입력 검사 **400**(`url`은 `https://<호스트>[:포트]` —
  경로·쿼리·조각·사용자 정보가 없고 끝 `/`는 뗀다, 지문은 대소문자와 `AB:CD:…` 꼴도 받아 `sha256:<소문자 64자>`로, 토큰은
  `opl_<id>_<비밀>` 모양, 이름은 리소스 이름 규칙이고 `probe`는 쓸 수 없다) → 롤링 업그레이드 중이면 **409**
  `cluster_upgrading` → 원격의 CA를 받지 못하면 **502** `remote_unreachable` → 지문이 다르면 **400**
  `remote_fingerprint_mismatch`(메시지에 받은 지문) → 받은 CA가 이 클러스터의 CA면 **400** `remote_is_local` → 그 CA로
  연결해 토큰으로 원격의 `GET /api/v1/auth/whoami`를 읽어 **401**이면 **400** `remote_unauthorized`(그 밖의 실패는 **502**
  `remote_unreachable`) → 저장하고 곧 상태를 한 번 모아(10초 제한) 응답에 넣는다. CA 받기부터 whoami까지 모두 30초 안에
  끝나야 한다(넘으면 **502** `remote_unreachable` "timed out checking the remote cluster" — `probe`의 CA 받기도 같다).
  검증 없이 CA를 받는 것(등록·`probe`)은 아무 주소에나 닿으므로 오류에 원격이 준 말을 옮기지 않는다: 2xx가 아니면 HTTP
  상태 코드만(`HTTP 404: Not Found`), 연결 실패는 `cannot connect`, TLS 실패는 `TLS handshake failed`, 2xx지만 PEM
  인증서가 아니면 `not an Orbivisor cluster`.
- **토큰은 나가지 않는다.** 응답에는 토큰 대신 토큰의 id(`token_id` — 원격의 `orbivisorctl token list`·API 토큰 화면에서 어느
  토큰인지 알아보게)만 있고, 원격은 watch로도 내보내지 않는다(웹은 10초마다 다시 읽는다). 바꾸기(`PUT`)에서 `token`을 빼면
  `url`·`ca_fingerprint`(정규화한 값)가 모두 그대로일 때만 저장된 토큰을 두고, 하나라도 바뀌면 **400** "token must be given
  again when url or ca_fingerprint changes"다(저장된 토큰을 다른 곳으로 보내지 않는다). `url`이나 `ca_fingerprint`가 바뀌면
  등록 때와 같은 확인(CA를 다시 받아 저장)을 하고, 토큰만 바뀌면 저장한 CA로 토큰만 확인한다. 이름은 바꿀 수 없다.
  `If-Match`가 다르면 **412**지만, 확인하는 사이에 상태만 바뀌었으면(상태 수집이 revision을 올림) 다시 확인하지 않고 새
  revision에 쓴다 — **412**는 그 사이 spec(주소·지문·토큰)이 바뀐 때만이다. 원격을 지워도 원격 클러스터의 토큰은 남으므로
  그곳에서 따로 지운다.
- **로그인해 토큰 발급**(계획 122, admin). 원격 등록 카드와 연결의 고치기에서 "로그인해 토큰 발급"을 고르면
  원격 아이디·암호·2단계 인증 코드(있으면)·만료(기본 90일)를 받아 `POST /api/v1/remotes/token`을 부른다. 서버는 먼저 원격 CA를
  받아 준 지문과 비교하고(다르면 암호를 보내기 전에 **400** `remote_fingerprint_mismatch`), 그 CA로 원격에 로그인해
  (`이름@영역`이면 그 영역) 2단계 인증이 있으면 코드를 내고, 원격에 이 클러스터 이름의 토큰(`remote-<이 클러스터>`, 있으면
  `-2`…)을 만들고(원격이 계획 122면 자동 교체 토큰으로 이 클러스터 ID에 묶음) 로그아웃한 뒤 토큰만 돌려준다 — 원격 등록은 따로
  `POST /remotes`·`PUT`이다(받기와 저장을 나눠 실패해도 반쯤 저장된 원격이 없고, 같은 토큰으로 등록 확인을 그대로 거친다).
  암호·코드는 저장·로그·감사·응답 어디에도 없고(감사는 "token obtained for remote URL as user NAME"), 메모리에서 지운다. 틀린
  암호 **400** `remote_login_failed`(다시 시도하지 않음 — 잠금은 원격이 한다), 원격이 막음 **429** `remote_too_many_attempts`,
  코드 없음 **400** `remote_otp_required`, 패스키만 있는 계정 **400** `remote_passkey_only`("원격 클러스터에서 API 토큰
  만들기"로 붙여 넣기), 등록이 남은 계정 **400** `remote_second_factor_enroll`. 30초 제한.
- **토큰 기한과 자동 교체**(계획 122). 리더가 10분마다 원격의 `GET /auth/whoami`로 토큰의 기한을 읽어 상태 `token`(`expires_at`,
  `rotatable`, `rotation_ends_at`, `rotated_at`, `error`)에 적는다. 자동 교체 토큰은 수명의 2/3이 지났거나 14일 이하 남으면(먼저
  오는 것, 수명 28일 미만은 절반에서) 저장된 토큰으로 원격의 `POST /auth/tokens/self/rotate`를 불러 새 토큰을 받아 Raft로 원격
  spec에 쓴다(판 번호를 확인하며 1·2·4…32초 다시 — 옛 토큰의 10분 유예 안). 교체·실패는 감사(`remote.token_rotated`·
  `remote.token_rotation_failed`)에 남고 토큰 값은 남지 않는다. 경보 `remote_token_expiring`("원격 토큰 만료 임박", 기본 14일,
  대상 `remote`)은 교체가 안 될 때만(교체할 수 없는 토큰·교체 실패) 울리고, 자동 교체 최대 기간 30일 전에도 울린다. 웹은 연결
  목록에 "토큰 N일 남음"·"재로그인 N일 전" 칩, 원격 카드와 고치기에 띠를 보인다. 원격이 토큰을 거절하면(`remote_unauthorized`)
  고치기에서 아이디·암호로 새 토큰을 받는다. 계획 122 전 원격은 기한을 알려 주지 않아 상태 `error`에 그렇게 적는다. 원격
  토큰(`RemoteSpec.token`)은 다른 연결 비밀(VMware·CHAP·ACME)처럼 Raft에 평문으로 있다 — Raft 저장 암호화는 따로 할 일이다.
- **노드에서 원격으로.** 원격에 연결하는 것은 브라우저가 아니라 이 클러스터의 노드다(상태는 리더가, 중계는 요청을 받은
  노드가). 모든 노드가 원격 URL에 닿아야 한다. 연결은 요청마다 새로 열고(HTTP/1.1), 연결·TLS 10초, 요청을 다 보낸 뒤
  응답 헤더 10초, 본문 조각 사이 60초 제한이며 리다이렉트는 따르지 않는다. CA는 등록 때 저장한 것을 쓴다.

```bash
# 원격 클러스터(dr)에서: 이 클러스터가 쓸 사용자(읽기만 시키려면 --role viewer)
orbivisorctl user create prod-link --role operator
# 그 사용자로 로그인해 API 토큰을 만든다(웹이면 그 사용자로 로그인해 API 토큰 화면에서). 토큰은 다시 볼 수 없다.
orbivisorctl login --server https://10.0.1.11:8006 --ca-fingerprint sha256:… --user prod-link
orbivisorctl token create prod > /root/dr-token  # 이 파일을 prod 쪽으로 옮긴다
orbivisorctl cluster status                    # CA fingerprint: sha256:… — 아래에서 보이는 지문과 비교한다

# 이 클러스터(prod)에서(admin)
orbivisorctl remote add dr --url https://10.0.1.11:8006 --token-file /root/dr-token
# the remote cluster CA fingerprint is sha256:3f9a…
# Is this the CA of the remote cluster? [y/N] y
# remote dr added (reachable)
orbivisorctl remote add dr --url https://10.0.1.11:8006 --ca-fingerprint sha256:3f9a… --token-file -  # 지문을 미리 알면
orbivisorctl remote list
# NAME  CLUSTER  VERSION  NODES  VMS    STATUS
# dr    dr       0.37.0   3/3    12/15  reachable
orbivisorctl remote show dr  # url·ca fingerprint·token id·status·changed at·cluster·version·nodes·vms·cpus·memory
orbivisorctl remote refresh dr  # 곧 다시 모아 show처럼 보인다(admin)
orbivisorctl remote vms dr  # 원격의 VM 목록(vm list와 같은 표)
orbivisorctl remote vm dr start web    # 시작
orbivisorctl remote vm dr stop web     # ACPI 종료(로컬 vm stop과 같음)
orbivisorctl remote vm dr stop web --force  # 곧바로 끄기(로컬 vm stop --force와 같음)
orbivisorctl remote set dr --url https://10.0.1.12:8006 --token-file /root/dr-token  # 주소·지문을 바꾸면 토큰도 다시
orbivisorctl remote set dr --token-file /root/new-token  # 새 토큰만(주지 않은 것은 그대로, 읽은 revision으로 — 그 사이 다른 admin이 바꿨으면 412)
orbivisorctl remote remove dr
```

- **orbivisorctl.** `remote add`에 `--ca-fingerprint`가 없으면 orbivisorctl이 직접(인증서를 검증하지 않고) 원격의 CA를 받아 지문을 보이고,
  `--yes`면 그대로 믿고, 터미널이면 `[y/N]`로 묻고(`y`·`yes`만 계속), 터미널이 아니면(스크립트) "check the fingerprint
  (`orbivisorctl cluster status` on a node of the remote cluster) and run again with --ca-fingerprint sha256:…"로 끝난다(종료 1).
  `--token-file -`이면 표준 입력에서 읽고 앞뒤 공백을 뗀다 — 그때는 표준 입력으로 지문 확인을 물을 수 없으므로
  `--ca-fingerprint`나 `--yes`가 없으면 토큰을 읽거나 원격에 연결하기 전에 "reading the token from stdin needs
  --ca-fingerprint or --yes"로 끝난다. `remote vm`은 원격의 Task를 기다리지 않고 "vm web on remote dr: stop requested (task
  <id>)"(`--force`면 `force stop requested`)만 보인다(결과는 `remote vms`로). `-o json`이면 API 응답 그대로다.
- **상태 수집.** 리더가 5초마다(`tick`) 모을 때가 된 원격을 찾아, 원격마다 30초마다(`interval`) 원격의 `GET /cluster`,
  `/nodes`, `/vms`를 읽는다(원격들을 동시에, 각각 10초 제한 — 그래서 원격 토큰은 적어도 viewer여야 한다). 상태는
  `cluster_name`, `version`(위트니스를 포함한 노드 버전 가운데 가장 낮은 것), `nodes{total, online}`·`cpus`·`memory_gib`
  (위트니스를 뺀 노드), `vms{total, running}`이다. 읽지 못하면 `reachable: false`와 `error`(이유)만 남고 나머지는 비운다.
  모은 것이 저장된 것과 같으면 쓰지 않는다(Raft 부하) — 그래서 `checked_at`은 마지막 확인 시각이 아니라 상태가 마지막으로
  **바뀐** 시각이다(orbivisorctl `changed at`). 리더가 바뀌면 새 리더가 곧 모은다. `orbivisorctl remote refresh`(웹 "새로고침", API
  `POST /remotes/{key}/actions/refresh`)는 기다리지 않고 지금 모은다(10초 제한). 모은 상태를 적지 못하면(그 사이 수집기가
  먼저 적음) 모은 것 대신 저장된 원격을 돌려준다(등록·바꾸기의 응답도 같다).
- **중계.** `/api/v1/remotes/{key}/api/{*path}`(모든 메서드)는 그 원격의 `/api/v1/{path}`로 메서드·쿼리·본문을 저장한
  토큰(`Authorization: Bearer`)으로 보내고, 상태와 본문을 그대로 흘려 돌려준다(본문 한도 없음 — 업로드·내려받기도 된다).
  - 권한: 읽기를 포함해 이 클러스터의 admin만이다(0.1.62 — 중계는 관리자 전용인 전체 클러스터 화면의 것이다). 그다음 원격이 토큰
    주인의 역할로 다시 확인한다.
  - 보내는 헤더는 `Content-Type`·`Content-Length`·`If-Match`·`Accept`뿐이다(쿠키·`Origin`·원래 `Authorization` 등은 보내지
    않고 `Host`는 원격 주소). 돌려주는 헤더는 `Content-Type`·`Content-Length`·`ETag`·`Retry-After`·`Content-Disposition`뿐이고,
    원격이 보낸 HTML·SVG 따위가 이 클러스터 출처의 페이지로 실행되지 않게 `Content-Type`은 `application/json`(매개변수
    허용)일 때만 그대로, 그 밖(없음 포함)은 `application/octet-stream`으로 하며 늘 `X-Content-Type-Options: nosniff`와
    `Content-Security-Policy: default-src 'none'; sandbox`를 붙인다.
  - 경로 조각에 `.`·`..`·빈 조각이 있으면(퍼센트 인코딩 `%2e` 등도) **400** `invalid_request`, 원격에 닿지 못하면(연결·TLS·시간 제한) **502**
    `remote_unreachable`이다. 원격이 저장된 토큰을 거절하면(**401** — 원격에서 토큰을 지움 등) 본문을 버리고 **502**
    `remote_unauthorized` "the remote cluster refused the stored token; update it with `orbivisorctl remote set --token-file`"다
    (이 클러스터의 로그인 문제로 보이지 않게 — orbivisorctl은 이 메시지를 그대로 보이고 웹은 로그아웃하지 않는다). 원격의 그 밖의
    오류 응답(**403** 포함 **4xx**·**5xx**)은 그대로 온다.
  - 감사: 중계한 바꾸는 요청은 이 클러스터의 감사 로그에 `action` `"<METHOD> /remotes/{key}/api/{*path}"`, `target`
    `remotes/<키>`, `detail` `remote=<이름> <METHOD> /<경로>`로 남고, 원격 클러스터의 감사 로그에는 토큰 주인의 요청으로 남는다.
  - 누가 보냈나(계획 90-3): 모든 중계 요청에 `X-Orbivisor-On-Behalf-Of: <이 클러스터>/<사용자>`(보이는 ASCII 밖은 퍼센트
    인코딩)를 붙인다. 받는 클러스터는 권한에 쓰지 않고 감사 줄 `detail` 끝에 `on-behalf-of=<값>`으로만 남긴다(주체는 여전히 토큰 주인).
  - WebSocket 중계(계획 90-3): `GET watch?kinds=…&since=…`와 `GET vms/<VM>/console`은 원격의 watch·콘솔에 WebSocket으로
    잇는다(저장한 CA·토큰). 둘 다 이 클러스터의 admin만 열 수 있고, 열린 뒤 2초마다 다시 보아 admin이 아니게 되면 닫는
    까닭 `4403 forbidden`으로 닫는다. 콘솔 열기는 감사 `action` `remote.console`(`target` `remotes/<키>`, `detail`
    `remote=<키> vm=<VM>`, 상태는 원격이 답한 것)로 남는다. 원격이 거절하면 연결을 받은 뒤 닫는 까닭 `4000 + 상태`와 원격
    오류 `code`(예: `4403 forbidden`)로 닫고, 저장한 토큰 거절은 `4502 remote_unauthorized`, 닿지 못하면 `4502
    remote_unreachable`이다. WebSocket 요청이 아니면 **400** `invalid_request`. 노드마다 원격 하나에 32개까지 열고 넘으면
    **429** `too_many_connections`(`Retry-After: 10`)다.
  - 중계는 API 문서(OpenAPI)에 넣지 않는다(원격 API가 그대로 보이므로). 원격 쪽 API는 원격의 `openapi.json`을 본다.
- **웹.** "원격 클러스터" 메뉴(모두에게): 원격마다 카드(이름, 연결됨·연결 안 됨, URL, 클러스터 이름, 버전, 노드
  online/total, VM running/total, CPU, 메모리, 닿지 않으면 오류 문구), 10초마다 다시 읽는다. admin은 추가(이름, URL을 넣고
  "CA 가져오기" — 브라우저는 다른 출처를 읽지 못하므로 노드가 받은 지문을 보인다, 지문 확인 체크, API 토큰), 고치기(토큰을
  비우면 그대로, URL·CA가 바뀌면 다시 넣으라고 알림), 지우기, 새로고침을 한다. admin이 카드의 이름을 누르면 그 원격의 VM 목록
  (중계 `GET /vms`, 10초마다)이고, VM마다 시작·정지(ACPI)·강제 정지(확인 뒤)를 요청한다(orbivisorctl `remote vm
  start|stop [--force]`와 같은 이름, 원격 쪽 Task는 지켜보지 않고 요청했다고만 알린다). 중계의 **401**은 이 클러스터의
  세션이 끝난 것이므로 다른 화면처럼 로그인으로 돌아간다.
- **API.** `GET`·`POST /api/v1/remotes`, `GET`·`PUT`(`If-Match` 선택)·`DELETE /api/v1/remotes/{key}`(본문
  `{"name","url","ca_fingerprint","token"}` — `PUT`의 `name`은 생략하거나 지금 이름), `POST /api/v1/remotes/probe {"url"}`
  (admin — 인증서를 검증하지 않고 CA를 받아 정규화한 `url`과 `ca_fingerprint`를 돌려준다, 받지 못하거나 30초를 넘으면
  **502** `remote_unreachable`),
  `POST /api/v1/remotes/{key}/actions/refresh`(admin), 그리고 위의 중계. 응답은 `{"id","name","revision","url",
  "ca_fingerprint","token_id","status":{"reachable","checked_at","error","cluster_name","version","nodes":{"total","online"},
  "vms":{"total","running"},"cpus","memory_gib"}}`이다.

설정(노드마다, 생략하면 아래 기본값 — 리더인 노드의 값을 쓴다):

```toml
[remotes]
interval = "30s"   # 원격마다 상태를 모으는 간격
tick = "5s"        # 모을 때가 된 원격을 찾는 간격
```

- **한계.**
  - 원격 토큰은 Raft에 평문으로 있다(구독 키·LDAP 서비스 계정 비밀번호·OIDC 클라이언트 비밀과 같음 — Raft 데이터는 노드의
    root만 읽는다). 위트니스 노드와 데이터 디렉터리 백업에도 그대로 있다. 이 클러스터의 노드 하나(위트니스 포함)나 그
    백업을 가진 사람은 원격 클러스터를 그 토큰의 역할로 다룰 수 있으므로, 원격에는 필요한 만큼의 역할(보통 operator)
    사용자의 토큰을 등록한다.
  - watch(실시간 갱신)와 VM 콘솔은 중계하지 않는다. 원격 VM은 10초마다 다시 읽어 보이고, 콘솔은 원격 클러스터에 직접 연다.
  - 원격 URL은 노드 하나의 주소다. 그 노드가 꺼지면 원격의 다른 노드가 살아 있어도 `reachable: false`이므로 주소를 바꾼다
    (`remote set --url` — 토큰도 다시).
  - 원격 클러스터의 CA가 바뀌면(클러스터를 새로 만듦) `remote set --ca-fingerprint <새 지문> --token-file`로 고칠 때까지
    닿지 않는다(노드는 저장한 CA만 믿는다).
  - `checked_at`은 상태가 바뀐 시각이라 "마지막 확인"을 알 수 없다(`reachable`·`error`만 믿는다). 원격 Task(시작·정지의
    결과)는 지켜보지 않는다. 원격 쪽 감사 로그는 토큰 주인으로 남아 이 클러스터의 누가 요청했는지는 이 클러스터의 감사
    로그에만 있다.
  - 웹의 고치기는 `If-Match` 없이 보낸다(상태 수집이 revision을 올리므로) — 두 admin이 동시에 고치면 나중 것이 남는다.
  - 중계는 원격의 **401**을 모두 **502** `remote_unauthorized`로 바꾸므로, 토큰 거절이 아닌 401(중계한 `auth/login`에 틀린
    비밀번호 따위)도 그렇게 보인다. `auth/login`은 허용 목록 밖이라 이 클러스터의 admin만 닿으므로 받아들인 한계다.

## 원격 복제(DR)

백업을 등록한 원격 클러스터(위 "원격 클러스터")의 백업 풀로 복사해 두면, 주 사이트(클러스터 prod)를 통째로 잃어도
DR 사이트(클러스터 dr)에서 그 사본을 복원해 VM을 되살린다. 사본은 dr의 **보통 백업**이다: dr의 `orbivisorctl backup
list`·웹 백업 화면에 보이고, dr에서 복원하고 지운다. 백업 작업이 만든 백업은 저절로(`replicate`), 아무 백업이나 손으로
(`backup replicate`) 보낸다. prod에서 원본을 지우면(사용자나 보존 규칙) dr의 사본도 지운다. 손으로 보내기와 백업 작업의 원격
대상은 루트 `cluster.admin`이다(dr은 폴더를 버리고 루트에 두므로 dr의 모든 읽기 사용자에게 보인다, [공간과 권한](folders.md)).

- **보내는 길.** 복제는 prod의 Task(`backup-replicate`)가 한다. 백업 파일이 있는 노드(공유가 아닌 풀은 백업을 쓴
  노드, NFS면 그 풀을 쓸 수 있는 노드 — 지우기와 같다)가 원격 등록의 URL·CA·토큰으로 dr의 받기 API를 부른다:
  `POST /backups/receive`(매니페스트와 출처)로 dr에 `receiving` 백업을 만들고, 디스크 파일(`disk0.qcow2`…)과
  `vars.fd`(UEFI)를 파일마다 읽으면서 SHA-256을 계산해 `PUT /backups/{id}/files/{file}`로 흘려 보내고(본문을
  메모리에 모으지 않는다), dr이 받은 내용의 SHA-256과 크기를 돌려주면 보낸 것과 비교해 다르면 실패한다. 다 보내면
  `POST /backups/{id}/actions/complete`로 dr이 `manifest.json`을 써 사본이 `ready`가 된다. 원본이 `ready`여야
  보낸다(**409** `backup_not_ready`). Task에 시간 제한은 없고(디스크 크기만큼 걸린다), 원격 연결의 본문 조각 사이
  60초 제한만 있다. dr은 받는 동안 128 MiB마다 디스크에 내려 쓰고 끝에 한 번 더 내려 쓴 뒤 답하므로, prod는 파일을 다
  보낸 뒤 그 응답을 120초까지 기다린다(다른 요청은 10초). dr은 파일마다 받은 SHA-256을 사본의 디스크
  (`status.disks[].sha256`)에, 마지막으로 받은 시각을 `status.received_at`에 적고, prod는 맞게 보낸 파일의 SHA-256을
  원본의 디스크(`status.disks[].sha256`)에 적는다. dr은 본문 조각이 60초 넘게 오지 않으면 그 파일을 버린다(멈춘
  업로드 — 복제 Task는 실패하고 다시 보낼 수 있다). 진행률은 없다(증분 백업은 체인의 몇 백업을 보냈는지만 — 아래
  "증분 백업 복제").
- **dr 쪽 준비.**
  - **백업 풀.** 사본을 둘 dr의 백업 풀(`backups`를 켠 dir·NFS 풀). 백업 풀이 아니거나 없으면 dr이 **400**이고,
    남은 공간이 원본 디스크 파일 크기의 합보다 작으면 **507** `insufficient_storage`다.
  - **operator 토큰.** prod에 dr을 등록할 때 쓴 토큰의 주인이 dr에서 operator 이상이어야 한다(받기와 원격 사본 지우기가
    백업 쓰기). viewer 토큰이면 dr의 **403**이 복제 Task의 오류와 사본 기록에 남는다. admin 토큰은 쓰지 않는다. 이
    토큰은 dr의 백업을 지울 수 있다(아래 "한계").
  - **같은 버전.** 두 클러스터는 같은 Orbivisor 버전이어야 한다. prod가 보내는 매니페스트·출처에 dr이 모르는 필드가
    있으면 dr이 **400**으로 거절한다(업그레이드는 dr부터).
  - **파일을 받는 노드.** dr에서 파일을 쓰는 것은 받기 요청을 받은 노드, 곧 prod에 등록한 원격 URL의 노드다. 그래서
    백업 풀이 NFS면 아무 노드나 되지만, 공유가 아닌 디렉터리 풀이면 그 풀이 있는 노드의 주소로 원격을 등록해야
    한다(아니면 **409** `pool_not_on_node` — "register this cluster as a remote with the URL of a node holding the
    pool, or use a shared (NFS) backup pool"). 그 노드를 잃으면 사본도 잃으므로 DR에는 NFS 백업 풀이 낫다. 받은 사본은
    dir 풀이면 그 노드의 것이라(`status.node`) 그 노드에서 복원한다.
  - **복원할 곳.** VM 디스크를 둘 풀, 그리고 prod VM의 NIC가 쓰는 **네트워크와 보안 그룹**을 미리 만들어 둔다. 같은
    이름이 아니면 복원 맵(`backup restore --network`·`--security-group`, 위 "백업과 복원")이나 DR 계획의 맵으로 바꾸고, 그대로
    복원하면 없는 이름은 **400**이다.
- **사본의 이름과 출처.** 사본의 이름은 원본 이름이고 dr에 이미 있으면 `-2`, `-3`…을 붙인다. `spec.origin`에 보낸
  클러스터 이름(`cluster`), 그 CA 지문(`ca_fingerprint`), 원본 id(`backup`), 원본을 만든 백업 작업 이름(`job`, 손으로
  만든 백업이면 없음)이 있다. dr의 `orbivisorctl backup list`는 `ORIGIN` 열에 `<보낸 클러스터>/<원본 id 앞 8자>`, 웹은 이름
  옆에 "<클러스터>에서 받음" 배지(툴팁과 화면 읽기에 원본 id·작업)를 보인다. 사본에는 `spec.job`이 없으므로 dr의 백업
  작업 보존 규칙은 사본을 지우지 않는다(사본은 prod의 보존 규칙이 원본을 지울 때 함께 지워진다). 같은 원본(CA 지문과
  원본 id)의 사본은 dr의 백업 풀마다 하나뿐이다(같은 원본을 dr의 다른 풀로 보내면 다른 사본이다).
- **사본 상태.** prod의 원본 `status.replicas`에 (원격, 풀)마다 `{remote, pool, backup(dr의 사본 id), state, error, at}`이
  있다. `state`는 `copying`(보내는 중) → `ready` 또는 `failed`(`error`에 이유)다. `orbivisorctl backup list`의 `REPLICAS` 열은
  `<원격>:<상태>`(쉼표로), 웹 백업 표의 "원격 사본" 열은 사본마다 상태 아이콘과 원격 이름(툴팁에 원격/풀·상태·오류,
  화면 읽기에 원격/풀·상태)이고 실패한 사본은 그 아래에 "원격 / 풀: 오류"를 글로 보인다. `orbivisorctl backup get`(JSON)에서
  전체를 본다. 이미 `ready`인 사본을 다시 확인하는 동안(아래 "재시도") 기록은 `ready` 그대로다: 확인이 성공하면
  `at`만 고치고, dr에 닿지 못하면 `ready`로 둔 채 `error`에 이유를 적는다(복제 Task는 실패, 다음 실행이 다시
  확인한다). dr에 없으면(404) `copying`으로 바꿔 다시 보내고, 다른 사본이거나 해시가 다르면 `failed`다.
- **다시 하기.** 같은 백업을 같은 원격·풀로 다시 보내면 dr의 사본으로 이어 간다. 복제 Task는 먼저 사본 기록의 id를 dr에
  묻고(`GET /backups/{id}` — **404**면 dr에서 지운 것이므로 새로 받기부터 한다), 기록이 없으면 받기를 시작해 dr이
  **409** `replica_exists`로 알려 주는 사본을 읽는다. 그 사본이 이 백업의 사본인지 — 출처의 원본 id, 요청한 풀, 부모
  사본(증분이면 dr의 부모 사본 id, 전체면 없음), VM 스펙, 디스크 이름과 크기, UEFI 변수 — 확인하고, 다르면 "a different
  backup claims to be the copy of <원본 id> on remote …; delete it there"로 실패한다(dr에서 그 백업을 지운다). 사본이
  `ready`면 원본에 적힌 디스크 해시(보낼 때 적은 것 — 해시가 없는 옛 백업만 원본 파일을 읽어 계산해 적는다)와 dr이 받은
  해시를 비교해 모두 같을 때만 보내지 않고 성공하고, 해시가 없거나 다르면 "… is ready but its files do not match …;
  delete it there and replicate again"으로 실패한다(ready 사본은 파일을 다시 받지 않는다). 아직 `receiving`이면 파일을
  모두 다시 보낸다(같은 파일·반쯤 받은 `.part`는 덮는다). 보내다 멈춘 사본(`receiving`)은 dr의 정리 작업이 만든 지,
  그리고 마지막으로 파일을 받은 지 24시간이 지나면 파일과 함께 지운다. 백업 작업은 실행마다 한 번 실패한 사본을 다시
  보내고 ready 사본도 dr에 있는지 확인한다(아래).

```bash
# dr에서: 백업 풀(dir 풀이면 prod에 등록한 URL의 노드에), 같은 이름의 네트워크·보안 그룹, operator 토큰(위 "원격 클러스터")
orbivisorctl pool create dr-bk --nfs nas2.lan:/srv/dr-backup --backups

# prod에서: dr을 원격으로 등록한 뒤
orbivisorctl backup replicate before-upgrade --remote dr --pool dr-bk    # Task id와 따라가는 방법을 보이고 끝난다
orbivisorctl backup replicate before-upgrade --remote dr --pool dr-bk --wait  # 끝날 때까지(24시간까지) 기다린다
orbivisorctl backup-job create nightly --pool bk --all --at 03:00 --keep-daily 7 --replicate dr/dr-bk
orbivisorctl backup-job set db --replicate dr/dr-bk  # 있는 작업에 켜기(대상 바꾸기도 같다)
orbivisorctl backup-job set db --no-replicate       # 끄기(이미 보낸 사본은 남는다)
orbivisorctl backup list
# NAME                 VM   TARGET  PHASE  CREATED               SIZE      TYPE  ORIGIN  REPLICAS  VERIFIED
# web-20261107-030000  web  bk      ready  2026-11-07 03:00 UTC  412.5MiB  full  -       dr:ready  -
orbivisorctl backup delete web-20261107-030000      # dr의 사본도 지운다

# dr에서
orbivisorctl backup list
# NAME                 VM   TARGET  PHASE  CREATED               SIZE      TYPE  ORIGIN         REPLICAS  VERIFIED
# web-20261107-030000  web  dr-bk   ready  2026-11-07 03:00 UTC  412.5MiB  full  prod/019a5b1c  -         -
```

- **수동 복제.** `orbivisorctl backup replicate <백업> --remote <원격> --pool <원격의 백업 풀> [--wait]`(API `POST
  /api/v1/backups/{key}/actions/replicate {"remote", "pool"}`, 루트 `cluster.admin`, **202** Task). 원격이 등록되지 않았으면
  **404**, 원본이 `ready`가 아니면 **409** `backup_not_ready`, 지우는 중이거나 같은 전체 백업에서 시작한 체인의 어느
  백업이든(이 백업, 조상, 자식, 형제 — 전체 백업이면 그 증분들) 같은 원격으로 보내는 Task가 끝나지 않았으면 **409**
  `backup_busy`(복제 중인 그 백업의 이름), 파일이 있는 노드가 오프라인이면 **409**
  `node_offline`이다. 웹은 백업 표(백업 화면·VM 상세의 백업 탭)의 "원격으로 복제" 버튼(ready 백업, `cluster.admin`):
  원격을 고르면 그 원격의 백업 풀을 중계(`GET /storage-pools`)로 읽어 고르게 하고, 보낸 뒤 Task를 따라간다. 복제 중인
  백업을 지우면 **409** `backup_busy`("being replicated")다(보내는 동안 파일을 지우지 않게).
- **작업 복제.** 백업 작업에 `replicate: {"remote", "pool"}`(`backup-job create|set --replicate <원격>/<풀>`, 웹 백업
  작업의 "원격 클러스터로 복제")을 주면, 리더의 스케줄러가 확인할 때마다(`[backup] tick_secs`) 그 작업이 만든 `ready`
  백업 가운데 그 (원격, 풀) 사본 기록이 없는 것을 만든 순서로 복제 Task로 보낸다 — 켜기 전에 만든 그 작업의 백업도
  보낸다. 기록이 마지막 실행을 시작하기 전의 것이면 상태와 관계없이 다시 보내므로, `failed`(또는 복제 Task 없이
  `copying`으로 남은) 사본은 실행마다 한 번 다시 보내고, `ready` 사본도 실행마다 한 번 복제 Task가 dr에 물어 같은
  파일이 있으면 기록 시각만 고치고 dr에서 지웠으면 다시 보낸다(dr에 묻고 적힌 해시를 비교할 뿐 원본 파일을 다시 읽지
  않는다). 복제 Task는
  노드마다 하나씩, 그 노드의 백업 Task와 합쳐 `[backup] max_concurrent`(손으로 만든 백업·복제도 센다)까지이고, 백업
  Task도 복제 Task를 센다. 꺼 둔 작업은 보내지 않는다. 그 작업의 보존 규칙이 지울 백업은 확인·복제하지 않고, 실행이
  끝날 때 지울 백업이 복제 중이라 지우지 못하면(`backup_busy`) 확인할 때마다 다시 해서 복제 Task가 끝나면 지운다.
  `PATCH /api/v1/backup-jobs/{name}`의 `replicate`는 객체면 바꾸고 `null`이면 끄고 없으면 그대로다
  (`--no-replicate`가 `null`). 등록되지 않은 원격은 **400**이고 원격의 풀은 보낼 때 dr이 확인한다(틀리면 Task 실패).
  `full_every`가 있는 작업의 증분 백업도 보낸다(아래 "증분 백업 복제" — 만든 순서로 보내므로 증분의 Task는 보통 앞
  백업이 이미 `ready`라 그 증분 파일만 보낸다).
- **증분 백업 복제.** 증분 백업 X를 보내면 복제 Task가 X의 체인(위 "백업과 복원"의 "증분 백업" — 전체 백업부터
  X까지)을 앞에서부터 차례로 본다. X가 아닌 백업은 그 (원격, 풀) 사본 기록이 `ready`이고 사본 id가 있으면 dr에 묻지
  않고 건너뛰고, 아니면 위와 같이 보낸다. 앞 백업이 끝나야 다음을 보내고, X는 늘 보낸다(이미 `ready`면 위 "다시
  하기"처럼 확인만). 그래서 체인을 처음 보낼 때는 전체 백업부터 모두, 그 뒤에는 새 증분 파일만 간다. 증분은 dr에 있는
  부모 사본의 id와 함께 보내고(받기 요청의 `parent`), dr의 사본은 그 부모 사본을 `status.parent`로 가리킨다 — dr에서도
  보통 증분 백업처럼 체인으로 복원하고(`TYPE`이 `incr`), 부모 사본은 자식 사본이 있는 동안 지울 수 없다(**409**
  `backup_in_use`). dr이 쓰는 매니페스트는 버전 2이고 `backup`·`parent`가 dr의 id다.
  - **원격 기능.** 체인에 증분이 있으면 보내기 전에 dr의 `GET /nodes`로 모든 노드(위트니스 포함)에 증분 복제 기능
    (`incremental-replication`)이 있는지 보고, 없으면(노드 목록이 비어도) Task가 `remote cluster "dr" does not support
    incremental backups; upgrade it`로 실패한다(dr부터 업그레이드). 계획 40 노드는 증분 백업을 알아도 증분 받기
    (`parent`가 있는 받기 요청)를 모르므로 업그레이드해야 한다. 전체 백업만 보낼 때는 보지 않는다.
  - **부모 사본이 없으면 다시 보낸다.** dr에서 부모 사본을 지웠거나 맞지 않으면(같은 풀에 `ready`가 아님, 다른 원본·CA
    지문, 공유가 아닌 풀의 다른 노드, 지우는 중) dr이 **409** `replica_parent_missing`으로 거절한다(받기 요청, 드물게
    완료 요청 — 받는 동안 없어짐). Task는 그 부모의 사본 기록을 `failed`로 바꾸고(사본 id는 둔다 — 다음에 dr에 물어 보고
    없으면 새로 받는다) 체인을 처음부터 한 번 더 본다. 이번에는 `ready`로 적힌 앞 백업도 건너뛰지 않고 위 "다시
    하기"처럼 dr에 물어 확인하므로(없으면 다시 보낸다) 조상의 사본까지 지웠어도 한 Task가 체인 끝까지 다시 보낸다. 한
    Task에서 한 번만 하고, 또 거절되면 실패한다.
  - **실패.** 체인의 백업이 없거나 `ready`가 아니면 "backup chain is broken: …", 앞 백업을 보내지 못하면 `cannot
    replicate backup "<이름>" of the chain: <이유>`로 실패하고 그 백업과 X의 사본 기록이 `failed`와 이유가 된다(기록이
    `ready`였으면 — 위 "재시도"의 확인 — `ready`로 두고 `error`만 적는다; 다시 복제하면 이미 `ready`인 앞 백업은
    건너뛴다). 체인 중간 백업이 마지막 `replica_parent_missing`으로 끝나도 그 기록은 `copying`으로 남지 않고 `failed`와
    이유다. orbivisord가 다시 시작해 Task가 중단되면(`interrupted: …`) 정리가 X와 함께 체인에서 `copying`으로 적힌 앞 백업의
    기록도 `failed`와 그 이유로 바꾼다(`ready`·`failed` 기록은 그대로). 체인은 같은 풀의 같은 노드에 있으므로(공유가
    아닌 풀) Task는 X의 노드에서 돈다.
  - **진행.** Task에 진행 메시지는 없다(orbivisord 로그에 체인 백업마다 한 줄). 대신 체인 백업들의 사본 기록으로 계산한
    상태를 보인다 — 체인의 어느 백업이든 그 (원격, 풀) 사본 기록이 있으면 복제 중이 아니어도 보인다: `orbivisorctl backup
    get <증분>`의 `chain.replicas`에 (원격, 풀)마다 `{"remote", "pool", "progress": "k of n copied"}`(체인 n개 가운데
    원격에 있는 백업 k개 — 그 사본 기록이 `ready`이고 사본 id가 있는 것; 체인을 전체 백업까지 따라갈 수 있을 때만),
    웹 백업 표의 "원격 사본" 열에 증분이면 "<원격> / <풀>: 체인 n개 중 k개가 원격에 있음"(다 있으면 숨긴다).
- **지우기 전파.** prod에서 원본을 지우는 Task(`backup delete`, 백업 작업의 보존 규칙)는 원본 파일을 먼저 지우고(지우지
  못하면 Task가 실패하고 dr은 건드리지 않는다), 그다음 `replicas`의 사본 id가 있는 사본마다(`failed`도 — 받다 만 사본이
  dr에 있다) dr의 `DELETE /backups/{id}`를 부른다(dr이 지우기 Task를 시작한다 — 끝나기를 기다리지 않는다, **404**는 이미
  지운 것으로 성공). dr에 닿지 못하거나 거절하면 원본은 그대로 지우고, Task는 성공하되 `error`에 "backup deleted, but
  remote copies may be left: …" 경고를 남긴다(`orbivisorctl backup delete`는 `warning: …` 줄로, 웹은 닫을 때까지 남는 경고
  알림으로 보인다). 그 사본은 dr에서 `ORIGIN`으로 찾아 지운다. 원본은 자식부터 지우므로 dr의 사본도 자식부터 지워진다.
  dr이 부모 사본 지우기를 **409** `backup_in_use`로 거절하면(자식 사본의 dr 지우기 Task가 아직 끝나지 않았다) 다시
  요청하며 60초까지 기다리고, 그래도 거절되면(자식 사본을 지우지 못했다) 같은 경고다 — dr에서 자식부터 지운다. `backup
  delete --force`(파일을 지울 노드가 없어 리소스만 지움)는 원격을 건드리지 않는다. dr에서 사본을 지우면 백업 작업이 다음
  실행에 다시 보낸다(위).
- **업그레이드 중.** 복제·받기·`replicate`가 있는 작업 만들기·고치기는 모든 노드가 이 버전이어야 하고(아니면 **409**
  `cluster_upgrading`), 스케줄러는 모두 올라올 때까지 보내지 않는다. 받는 dr도 이 버전이어야 한다(모르는 필드는
  **400**, 증분 백업은 위 "원격 기능").
- **받기 API(dr 쪽, 백업 쓰기 — operator 이상).** 보통은 prod의 복제 Task만 부른다.
  - `POST /api/v1/backups/receive {"name"?, "pool", "manifest", "origin", "parent"?}` → **201** `{"id", "name"}`.
    `parent`는 증분 백업일 때 이 클러스터에 있는 부모 사본의 id다(전체 백업이면 뺀다). 풀이 없거나 백업 풀이 아니거나
    매니페스트가 올바르지 않으면(형식 버전 — `parent`가 없으면 버전 1에 매니페스트 `parent` 없음, 있으면 버전 2에
    매니페스트 `parent` 있음 —, VM 이름·스펙, 디스크 수가 스펙과 같고 디스크 i가 `disk{i}`·`disk{i}.qcow2`) **400**, 이
    노드에서 풀을 쓸 수 없으면 **409** `pool_not_on_node`·`pool_unavailable`, 같은 원본의 사본이 같은 풀에 있으면
    **409** `replica_exists`(`details.backup`이 그 id), `parent`의 사본이 같은 풀에 `ready`가 아니거나 출처(CA 지문,
    원본 id가 매니페스트의 `parent`)가 맞지 않거나 공유가 아닌 풀이면 이 노드의 것이 아니거나 지우는 중이면 **409**
    `replica_parent_missing`(`details.parent`가 그 id), `parent`가 있는데 증분 복제 기능(`incremental-replication`)이
    없는 노드가 있으면 **409** `cluster_upgrading`, 풀의 남은 공간이 디스크 파일 크기의 합보다 작으면 **507**
    `insufficient_storage`.
  - `PUT /api/v1/backups/{key}/files/{file}`(본문은 파일 그대로, `Content-Length` 필수 — 없으면 **411**) → **200**
    `{"sha256", "size"}`. `file`은 매니페스트의 디스크 파일이나 UEFI면 `vars.fd`뿐(그 밖은 **400**)이고,
    `Content-Length`는 디스크 파일이면 매니페스트의 `stored_bytes`와 같아야, `vars.fd`면 64 MiB까지다(아니면 본문을
    읽기 전에 **400**). `{file}.part`에 받으며 128 MiB마다 내려 쓰고, 끝에 fsync한 뒤 이름을 바꾸고, 디스크 파일의 해시와
    받은 시각을 사본 상태에 적는다. 본문 조각이 60초 넘게 오지 않으면 받던 `.part`를 지우고 **400** `invalid_request`
    ("the upload stalled")다(그 파일을 곧바로 다시 보낼 수 있다). 받는 중이 아니면 **409** `backup_not_receiving`, 다른 노드가 받는 백업이면
    **409** `backup_on_other_node`, 같은 파일을 이 노드가 받고 있으면 **409** `backup_busy`.
  - `POST /api/v1/backups/{key}/actions/complete` → **200** 백업. 디스크 파일의 크기가 매니페스트와 같고 `vars.fd`가
    있어야 한다(아니면 **409** `backup_incomplete`, `details.files`). 지우는 Task가 걸려 있으면 **409** `backup_busy`.
    증분 사본이면 부모 사본을 다시 보고 없어졌거나 `ready`가 아니거나 지우는 중이면 받기와 같은 **409**
    `replica_parent_missing`이다. `manifest.json`의 `backup`은 dr의 사본 id로 쓴다(증분이면 버전 2에 `parent`도 dr의 부모
    사본 id).
  - dr의 감사 로그에는 이 요청들이 토큰 주인의 것으로 남는다. `receiving` 백업은 복원할 수 없고, 지우면 받은 파일도
    지운다.

**DR 절차.**

1. dr에 백업 풀(NFS가 좋다), VM 디스크 풀, prod와 같은 이름의 네트워크·보안 그룹, prod가 쓸 operator 사용자와 그 API
   토큰을 만든다.
2. prod에 dr을 원격으로 등록하고(`orbivisorctl remote add dr …` — dir 백업 풀이면 그 노드의 URL), 백업 작업에
   `--replicate dr/<풀>`을 준다. `orbivisorctl backup list`의 `REPLICAS`가 `dr:ready`인지, 실패면 `error`를 본다.
3. prod를 잃으면 dr에서 `orbivisorctl backup list`(웹 백업 화면)로 `ORIGIN`이 `prod/…`인 사본을 골라 `orbivisorctl backup restore
   <사본> --name <VM> --pool <풀>`로 복원하고 시작한다. VM이 여럿이면 순서·네트워크·IP를 [DR 계획](#dr-계획복구-계획)으로 묶어
   미리 시험하고 한 번에 장애 조치한다. 새 VM은 새 MAC이다(MAC으로 묶은 DHCP 예약·라이선스는 다시
   맞춘다). 사본이 원본의 마지막 백업 시각까지의 데이터다(RPO는 백업 주기).
4. dr에서 돌린 VM을 prod로 되돌리려면 같은 방법을 거꾸로(dr에 prod를 원격으로 등록하고 백업을 복제해 prod에서
   복원) 한다. prod를 새로 만들었으면 옛 원본이 없어 dr의 옛 사본은 보존 규칙으로 지워지지 않으므로 dr에서 지운다.

- **한계.**
  - 풀 백업은 백업 파일을 그대로 보낸다(전체 백업은 디스크 전체, 증분 백업은 바뀐 블록만 — 중복 제거·압축 추가 없음). 저장소
    백업은 원격 저장소에 없는 청크만 보낸다(위 [저장소 백업의 원격 복제](#저장소-백업의-원격-복제)). 증분
    체인을 처음 보내면 전체 백업부터 모두 간다. 대역폭 제한이 없어 큰 백업은 링크를 채운다(스케줄러는 노드마다 복제
    하나). 진행률이 없다(증분 체인은 원격에 있는 백업 수만).
  - 증분 복제의 건너뛰기는 prod의 사본 기록만 믿는다: 앞 백업의 기록이 `ready`면 dr에 묻지 않으므로, dr에서 (자식
    사본이 없는) 부모 사본을 지웠으면 다음 증분을 보낼 때 dr의 `replica_parent_missing`을 받고서야 알고 체인을 처음부터
    확인하며 다시 보낸다(한 Task에서 한 번).
  - 보내는 동안 멈추면 처음부터 다시 보낸다(파일 단위로 다시 쓴다 — 이어 보내기 없음). 파일 하나를 24시간 넘게
    보내면(마지막으로 받은 파일 뒤 24시간) dr이 그 `receiving` 사본을 지우므로 그런 복제는 끝나지 못한다.
  - 원본을 지울 때 dr에 닿지 못하거나(꺼짐·토큰 거절) `force`로 지우면 사본이 dr에 남는다. dr에서 사본을 지우면 prod는
    다음 작업 실행(손으로 만든 백업이면 다음 `orbivisorctl backup replicate`)에서야 알고 다시 보낸다.
  - 원본을 지울 때 dr이 부모 사본 지우기를 `backup_in_use`로 거절하면 사본마다 60초까지 기다리므로, 원격 사본이 많은
    백업의 지우기 Task는 시간 제한(600초)을 넘을 수 있다(다시 지우면 된다).
  - **prod 쪽 권한이 dr의 백업에 닿는다.** prod에 등록한 operator 토큰은 dr의 모든 백업을 지울 수 있고, prod에서
    원본을 지우면(사용자·보존 규칙) dr의 사본도 곧바로 지워진다 — prod를 빼앗긴 사람이나 실수가 DR 사본까지 없앨 수
    있다. 계획 78부터는 dr의 받는 풀·저장소에 잠금 정책을 두면 잠긴 사본의 지우기를 dr이 409 `backup_locked`로 거절한다
    ([DR 사본 지키기](#dr-사본-지키기--받는-쪽-정책)). 정책이 없으면 오래 지켜야 할 것은 dr 쪽에서 따로 보관한다(예: 사본을 복원한
    VM을 dr의 백업 작업으로 백업). 반대로 dr의 operator는 출처를 꾸민 사본을 만들 수 있다(받는 쪽은 출처를 확인하지 않는다). prod는
    사본의 원본 id·풀·스펙·디스크를 확인하고 ready 사본은 해시를 비교하므로 다른 내용의 사본에 붙지는 않지만, 그런
    사본이 있으면 복제가 실패하므로 dr에서 지워야 한다.
  - 원격 토큰이 Raft에 평문인 것, 원격 URL이 노드 하나인 것 등 "원격 클러스터"의 한계를 그대로 가진다. 복원은 VM
    스펙을 그대로 쓰므로 네트워크·보안 그룹 이름을 dr에 맞춰 두거나 복원 맵으로 바꾼다. 복구 계획 실행(순서·시험·장애
    조치)은 [DR 계획](#dr-계획복구-계획)에, 분 단위로 디스크를 잇는 복제는 [연속 복제](#연속-복제)에 있다. 자동 장애 조치는 없다.

## DR 계획(복구 계획)

위 "원격 복제(DR)"까지는 장애 때 사람이 dr에서 사본을 하나씩 골라 복원하고 켠다. **복구 계획**(계획 76)은 그 일을 dr 쪽 리소스
하나로 묶는다: 지킬 VM과 그 복구 지점이 얼마나 오래됐는지(RPO)를 늘 보고, 운영을 건드리지 않고 격리망에서 **테스트 장애 조치**를
단추 하나로 돌려 실제 복구 시간(RTO)을 잰 뒤 뒷정리하며, 실제 장애 때 같은 계획을 **장애 조치**로 돌려 그룹 차례대로 복원·시작하고
네트워크·IP를 dr에 맞춘다. 운영 쪽이 살아 있으면 운영 VM을 끄고 마지막 백업을 받아 넘기는 **계획된 이전**도 한다
([설계 문서](../superpowers/specs/2026-11-27-dr-orchestration-design.md)).

- **계획은 dr 쪽에 있다.** 진짜 장애 때 운영 클러스터는 없으므로 계획과 실행 기록은 **복구하는 클러스터**(dr)의 Raft에 있고, 운영
  쪽은 dr에 등록한 원격(`source`)으로만 가리킨다. 그래서 dr에도 prod를 원격으로 등록한다(위 "원격 클러스터" — dr에서 `orbivisorctl
  remote add prod …`). 시험·재해 장애 조치는 prod에 묻지 않으므로 viewer 토큰이면 되고, 계획된 이전은 prod의 VM을 끄고 백업·복제하므로
  prod의 **admin** 토큰이 있어야 한다(복제가 루트 `cluster.admin`이다 — 위 "DR 절차"가 prod→dr 복제에 권하는 operator 토큰과는 다른,
  dr에 등록하는 prod 원격의 토큰이다). 계획된 이전은 시작할 때 이것을 검사한다(아래). 재해 뒤 돌아온 prod의 VM을 멈추는
  `fence-source`는 operator 이상이다.
- **복구 지점 = dr에 있는 사본.** 계획의 VM은 prod의 VM 이름이다. 그 VM의 복구 지점은 dr의 `ready` 사본(위 "사본의 이름과 출처")
  가운데 출처의 CA 지문(`origin.ca_fingerprint`)이 `source` 원격의 CA 지문이고 백업한 때의 VM 이름이 같은 가장 새 것이다(증분 사본은
  부모 사슬이 모두 `ready`여야 한다). 클러스터 이름이 아니라 CA 지문으로 맞추므로 prod의 이름이 바뀌거나 다른 클러스터와 겹쳐도 된다.
  S3 읽기 전용 붙이기·`backup-store scan`이 만든 사본(위 "S3로 DR")도 출처가 있어 복구 지점이 된다.
- **RPO = 복제 간격.** 사본을 쓰면 RPO는 prod 백업 작업의 주기다(증분이면 짧게 할 수 있다). 복구 지점의 나이는 원본 백업을 만든 때부터
  센다. 분 단위 RPO가 필요하면 계획에 [연속 복제](#연속-복제)를 켠다.

### 연속 복제

계획에 `replication`을 두면 dr이 정한 간격(1분~24시간)마다 prod VM의 디스크에서 **바뀐 곳만** 받아 dr의 볼륨에 쓰고, 그때의 상태를
**복구 지점**으로 남긴다(계획 196). 백업 작업·백업 풀·prod→dr 원격 등록이 필요 없고, dr에 prod를 원격으로 등록하면 된다.

```yaml
replication:
  interval_secs: 60        # 60~86400(기본 300). 한 번이 이보다 오래 걸리면 끝나는 대로 다음을 시작한다
  keep: { last: 6, hourly: 24, daily: 0 }   # 새것 6개, 그 앞은 시간마다 하나씩 24개, 그 앞은 날마다 하나씩
  bandwidth_mib: 100       # VM 하나를 받는 속도 상한(MiB/s, 없으면 막지 않음)
  quiesce: true            # 게스트 에이전트가 있으면 시점을 잡을 때 파일 시스템을 얼린다(기본)
# groups[].vms[]의 replicate: false — 그 VM은 복제하지 않는다
```

```bash
orbivisorctl dr plan create small --source prod --pool dr-local --group web=web1,web2 --replicate-every 1m --keep-last 6 --bandwidth 100
orbivisorctl dr replica list
# NAME           VM    NODE  STATE  POINTS  NEWEST                LAST           ERROR
# web1-1f0c2a9b  web1  dr1   ready  30      2026-12-31T09:41:00Z  12.3MiB in 2s
orbivisorctl dr replica show web1-1f0c2a9b      # 복구 지점마다 때·일관성·바뀐 양·표시
orbivisorctl dr replica pause|resume|sync-now web1-1f0c2a9b
```

- **토큰.** 복제에는 prod 원격의 토큰이 그 VM들에 `backup.create`만 가지면 된다. 토큰의 대상은 VM 하나보다 그 VM들이 든 폴더로 한다:
  되돌리기로 돌아온 VM은 이름은 같아도 id가 새것이라, VM 하나를 대상으로 한 토큰은 그 뒤로 그 VM을 보지 못한다. 계획된 이전도 하려면 `vm.power`(VM 정지)를, 원격 화면에서
  prod의 상태를 보려면 `cluster.read`를 더한다. 디스크 내용을 모두 읽을 수 있는 토큰이므로 다른 데 쓰지 않는다.
- **네트워크.** dr의 노드가 prod **노드마다**의 API 주소(8006)에 닿아야 한다. 데이터는 VM이 있는 노드가 바로 준다. 등록할 때 고정한 CA의
  인증서가 아니면 아무것도 보내지 않는다.
- **풀.** dr의 풀은 스냅샷을 지원해야 한다. prod의 풀과 종류가 달라도 된다(Ceph → 로컬 qcow2). 공유 풀이면 받던 노드가 5분 넘게
  오프라인일 때 다른 노드가 이어받고, 로컬 풀이면 그 노드가 돌아올 때까지 기다린다.
- **얼마나 받나.** 처음에는 쓰인 곳을 모두 받는다. 그 뒤로는 바뀐 곳만 받는다. prod의 풀이 Ceph면 VM을 껐다 켜거나 옮겨도 이어진다. 다른
  풀이면 VM을 껐다 켠 다음 한 번은 1 MiB마다의 해시를 견주어 다른 조각만 받는다(prod 노드가 디스크를 한 번 읽는다). 꺼진 채 그대로인
  VM은 적어도 10분에 한 번만 견준다.
- **시점은 온전하다.** 받다가 끊기거나 노드가 죽어도 앞의 복구 지점은 바뀌지 않는다. 다음 회차가 같은 구역을 다시 받는다.
- **펌웨어.** UEFI 변수(부팅 항목)와 vTPM 상태도 같은 시점으로 남는다. prod에서 암호화한 vTPM은 옮기지 못하므로 `warning`으로 알린다 —
  게스트 디스크 암호화(BitLocker·LUKS)의 복구 키를 따로 둔다.
- **암호화.** prod의 디스크가 암호화되어 있으면 dr의 볼륨도 dr의 기본 키 공급자로 암호화한다. 키 공급자가 없으면 시작하지 않는다.
  prod에서 나중에 암호화한 디스크는 암호화한 새 볼륨에 처음부터 받는다(앞의 복구 지점은 옛 볼륨과 함께 보관 기간까지 남는다).
- **갑자기 많이 바뀌면.** 한 회차에 디스크의 30% 넘게 바뀌면 그 복구 지점에 `suspicious`를 달고 바로 앞 복구 지점을 7일 동안 지우지
  않는다(랜섬웨어가 암호화한 내용이 복제되어도 돌아갈 곳이 남는다). prod가 디스크를 새 볼륨으로 바꾼 것도 바뀐 양에 든다. 바로 앞 지점도
  `suspicious`면 지키지 않고, 한 시간에 하나까지만 지키므로 늘 많이 바뀌는 VM의 복구 지점이 끝없이 쌓이지 않는다.
- **풀이 차면.** 85%부터는 디스크만 맞추고 새 복구 지점을 만들지 않으며, 95%부터는 복제를 멈춘다(받는 도중에 차도 멈춘다). 공유 LVM
  풀은 볼륨이 크기만큼 자리를 잡으므로 만들기 전에 여유를 본다. 가득 차서 이미 있는 복구 지점까지 망가지는 일을 막는다.
- **멈추는 때.** prod에 그 VM이 없거나, 같은 이름의 **다른** VM으로 바뀌었거나, 토큰에 권한이 없으면 `failed`가 되고 까닭을 보인다.
  서로 다른 VM 설정이 4 MiB 넘게 쌓였을 때도 그렇다(prod가 설정을 계속 바꿈).
  복구 지점은 그대로 남는다. 닿지 않는 동안은 30초부터 최대 10분 간격으로 다시 시도한다. 회차 중에 dr의 노드가 죽으면 다음 회차가 prod에
  열린 채 남은 세션을 닫고 잇는다.
- **지우기.** 계획에서 VM을 빼거나, 풀을 바꾸거나, 복제를 끄거나, 계획을 지우면 복구 지점도 없어지므로 409 `dr_replicas_remain`으로 먼저
  알린다. 지우려면 `delete_replicas=true`(`--delete-replicas`)로 다시 보낸다. dr의 복제 볼륨은 직접 붙이거나 지울 수 없다(409
  `replica_volume`).
- **경보.** 회차가 3번 잇달아 실패하거나 `failed`로 멈추면 기본 규칙 `default-dr-replica-failed`(`dr_replica_failed`)가 계획마다 하나씩
  알린다. 일시 중지한 복제와 장애 조치한 복제는 뺀다. 복구 지점의 나이는 그대로 `dr_rpo_exceeded`가 본다.
- **API.** `GET /api/v1/dr-replicas[/{key}]`(`cluster.read`), `POST …/actions/pause|resume|sync`(`cluster.admin`). 모든 노드가 기능
  `dr-replication`을 알아야 한다(아니면 409 `cluster_upgrading`). VM 설정(cloud-init 포함)은 목록에도 watch에도 나오지 않는다.

복제하는 VM의 시험과 장애 조치는 이렇게 다르다:

- **시험**은 복구 지점을 새 볼륨으로 **복사**해 격리망에서 시작한다. 디스크 크기만큼 걸리고 그만큼 풀에 자리가 있어야 한다. 그동안에도
  복제는 이어진다.
- **재해 장애 조치**는 복사하지 않는다. 복제 디스크를 고른 복구 지점으로 되돌려 그대로 VM의 디스크로 쓰므로 크기와 무관하게 곧 시작한다.
  고른 것보다 앞의 복구 지점은 새것 5개와 `suspicious` 때문에 지키던 것이 그 VM의 스냅샷으로 남는다 — 이미 상한 데이터였으면 더 앞으로
  되돌린다. 디스크가 다른 지점은 스냅샷이 될 수 없어 남지 않는다: prod에서 디스크를 더하거나 뺀 뒤라면 시험으로 먼저 확인하고 지점을 고른다.
  VM을 만들지 못하고 실패하면 앞의 복구 지점은 하나도 지우지 않으므로 다시 하면 된다. 그 복제는
  `recovered`가 되어 더 받지 않는다.
- **계획된 이전**은 백업하지 않는다. prod의 VM을 끄고 마지막 바뀐 곳만 받은 뒤 시작한다. 복제가 돌고 있지 않으면
  `replica_not_running`, 토큰이 그 VM을 끌 수 없으면 `token_privilege`로 시작 전에 거절한다.
- **장애 조치를 없던 일로.** dr의 VM을 버리고 다시 prod에서 받으려면 `orbivisorctl dr replica resume <이름> --overwrite`(웹은 "복제 재개"와
  VM 이름 입력)다. 되살린 VM을 **지우고** 그 디스크에 이어 받으므로 달라진 조각만 온다. `--overwrite` 없이 부르면 409 `dr_recovered`다.

**확인한 것**(2026-12-31, 컨테이너로 만든 두 클러스터: prod는 Ceph 19.2 노드 셋, dr은 Rocky Linux의 배포판 QEMU와 로컬 qcow2 풀 노드 하나.
모두 가상화 가속이 없는 QEMU라 게스트가 부팅하는 시간은 길다):

- 두 디스크에 번호를 차례로 쓰는 VM을 1분 간격으로 30회차 복제하며, 회차마다 prod 스냅샷과 복구 지점의 SHA-256이 같고 두 디스크가 한 시점임을
  견주었다. 바뀐 120~170 MB를 받는 회차는 8~12초, 2 GiB 디스크에서 바뀐 64 MiB를 받는 회차는 3초였다.
- prod VM을 껐다 켜고, 라이브 마이그레이션하고, 회차 중에 양쪽의 `orbivisord`를 강제로 끝내고, 5분 동안 연결을 끊은 뒤에도 스스로 이어졌고 내용이 같았다.
- 시험의 RTO는 11초(디스크 셋을 복사하는 시간 포함), 재해 장애 조치는 12초였고 앞의 복구 지점은 내용이 그대로 VM의 스냅샷으로 남았다.
- 되돌리기의 첫 회차는 758 MiB 가운데 달라진 152~156 MB만 받았고(14~34초), 계획된 이전으로 돌아와 잃은 쓰기가 없었다(RTO 51~80초,
  대부분 VM을 끄고 마지막 바뀐 곳을 받는 준비 시간).

실제 사이트 사이의 느린 회선과 하드웨어 가속이 있는 노드에서는 재지 않았다.

### 계획 만들기

```yaml
# web-tier.yaml — spec 그대로(또는 {labels, spec}; `dr plan get web-tier -o json`의 출력도 된다)
source: prod                 # dr에 등록한 운영 클러스터(원격 이름)
rpo_target_secs: 86400       # 복구 지점이 이보다 오래되면 경보 dr_rpo_exceeded(0 = 끔, 기본 1일)
pool: dr-local               # 기본 복원 풀(VM마다 덮어씀)
folder: /dr/prod             # 장애 조치로 만든 VM의 폴더(id나 경로, 없으면 복원 기본)
networks:                    # prod 네트워크 → dr 네트워크(없는 이름은 같은 이름)
  lan: dr-lan
security_groups:             # prod 보안 그룹 → dr 보안 그룹
  web: dr-web
test_networks: {}            # 시험 때 prod 네트워크 → dr 네트워크(없는 것은 거품 SDN 네트워크)
on_timeout: continue         # VM이 실패하거나 시간을 넘기면 continue(기본) | stop
groups:                      # 차례대로(1~32개, VM은 모두 1~500)
  - name: db
    wait: ip                 # running(기본) | guest | ip
    timeout_secs: 900        # 시작 Task가 끝난 뒤 이만큼 준비되지 않으면 timed_out(10~86400, 기본 600)
    delay_secs: 60           # 이 그룹이 끝난 뒤 다음 그룹 앞 쉼(0~3600)
    vms:
      - vm: db1
        node: dr1            # 없으면 복원이 고른다
        ip:
          - { nic: 0, address: 10.20.0.5/24, gateway: 10.20.0.1, dns: [10.20.0.2] }
  - name: web
    vms:
      - vm: web1
        pool: dr-ceph
        ip: [{ nic: 0, dhcp: true }]
        source_backup_pool: prod-bk  # 계획된 이전: prod에 이 VM의 지난 백업이 없을 때 마지막 백업을 뜰 prod 풀
      - vm: web2
        live: true           # 라이브 복원(저장소 백업만 — 디스크를 다 받기 전에 켬)
# source_backup_pool: prod-bk  # (계획 전체의 기본값도 된다)
```

```bash
# dr에서(admin)
orbivisorctl dr plan create web-tier -f web-tier.yaml          # -f -는 표준 입력
# dr-plan web-tier created (3 VMs)
orbivisorctl dr plan create small --source prod --pool dr-local --group db=db1 --group web=web1,web2 [--folder /dr/prod]
orbivisorctl dr plan list
# NAME      SOURCE  VMS  RPO-OK  LAST-TEST-RTO  STATE
# web-tier  prod    3    2/3     14m            idle
orbivisorctl dr plan get web-tier                              # 머리 줄·맵 줄·그룹/VM 표, -o json은 리소스 그대로
# dr-plan web-tier: source prod, pool dr-local, RPO target 24h, on timeout continue
# folder: /dr/prod
# networks: lan=dr-lan
# security groups: web=dr-web
# GROUP  WAIT     TIMEOUT  DELAY  VM    POOL     NODE  IP
# db     ip       15m      60s    db1   -        dr1   0=10.20.0.5/24 gw 10.20.0.1 dns 10.20.0.2
# web    running  10m      0s     web1  dr-ceph  -     0=dhcp
#                                 web2  -        -     -
orbivisorctl dr plan get web-tier -o json > web-tier.json      # 고쳐서
orbivisorctl dr plan set web-tier -f web-tier.json             # 통째로 바꾼다(If-Match는 파일의 revision)
orbivisorctl dr plan delete web-tier                           # 실행 기록도 지운다(장애 조치가 만든 VM은 그대로)
```

- **검사.** 형식이 틀리면 **400**(그룹·VM 겹침, 빈 그룹, 범위, 이름 모양, IP 규칙 — 고정 주소와 `dhcp` 중 하나, DHCP에 게이트웨이 없음,
  NIC·주소 체계마다 하나, NIC 0~15, DNS는 VM마다 모아 셋까지). 이 클러스터의 풀·노드·네트워크(`networks`·`test_networks`의 값)·보안
  그룹이 없으면 **400**, `source` 원격이 없으면 **409** `dr_source_missing`. 폴더는 장애 조치 때 본다(없으면 경고 로그를 남기고 복원
  기본 — 백업한 VM의 폴더가 이 클러스터에 있으면 그것, 아니면 루트 — 에 둔다). IP 규칙의 NIC가 사본에 없으면 그 규칙은 버린다.
- **바꾸기.** `PUT /api/v1/dr-plans/{key}`(`plan set`)는 계획을 통째로 바꾸고 `If-Match`를 받는다(어긋나면 **412**
  `revision_mismatch` — 다시 읽어 고친다). 계획의 revision은 status(보호 상태·지금 실행)를 쓸 때도 오르므로 저장 사이에 새 사본이
  오면 어긋날 수 있다 — spec이 그대로면 다시 읽은 revision으로 다시 보낸다. 도는 실행은 시작한 때의 계획 그대로 간다.
- **지우기.** 도는 실행이 있으면 **409** `dr_run_active`, 지난 시험이 남긴 시험 VM·거품 네트워크가 있으면 **409**
  `dr_cleanup_required`(먼저 `dr cleanup` — 실행 기록을 지우면 남은 것을 다시 찾지 못한다).
- **웹.** 보호 › 복제·재해 복구 › DR(재해 복구) 화면(아래 "웹").

### 보호 상태와 RPO 경보

리더가 5초마다 계획·백업·원격 표시를 보고 바뀌었으면 곧, 아니면 1분마다 계획의 `status.protection`(VM마다 복구 지점·만든 때·나이·
`ok`·까닭 `no-recovery-point`|`over-rpo`|`verify-failed`)을 다시 센다(나이만 바뀐 것은 쓰지 않는다). dr 쪽 자료만 쓰므로 prod에 닿지
않아도 센다. `source` 원격을 지웠으면 모든 VM이 복구 지점 없음이다. **검증에 실패한 사본**(`backup verify` — 그 사본이나 증분 부모의
어느 것이든)은 복구 지점으로 쓰지 않는다. 가장 새 사본이 검증에 실패했으면 복구 지점은 그 앞의 사본이고 까닭은 `verify-failed`(`ok`가
아님 — 손상이 복제됐을 수 있으니 본다)다.
**`ok`는 "사본이 있다"이지 "복원할 수 있다"가 아니다.** 공유하지 않는 dir 백업 풀의 사본은 그 파일을 쓴 노드에서만 복원하므로 그
노드가 죽으면 복원이 "backup is stored on node …"로 실패한다 — dr의 받는 백업 풀은 공유(NFS 등) 풀로 둔다. 실제 장애 조치가 쓸 네트워크
맵·보안 그룹·풀·노드는 보고의 `failover_readiness`(아래 "테스트 장애 조치")가 본다.

```bash
orbivisorctl dr report web-tier       # 지금 다시 센 보호 상태, 최근 시험 셋, 지난 장애 조치, 도는 실행(-o json도)
# dr-plan web-tier (source prod): 2 of 3 VMs within RPO target 24h, at 2026-11-27 09:00 UTC
# VM    BACKUP               POINT                 AGE  STATUS
# db1   db1-20261127-030000  2026-11-27 03:00 UTC  6h   ok
# web1  web1-20261127-030000 2026-11-27 03:00 UTC  6h   ok
# web2  web2-20261125-030000 2026-11-25 03:00 UTC  2d   over RPO
#
# tests:
# RUN                       STATE      STARTED               RTO  FAILED
# web-tier-test-1764205200  succeeded  2026-11-27 01:00 UTC  14m  -
# last failover: web-tier-failover-1763600000 (failover-disaster) succeeded, RTO 66m
orbivisorctl alert rule add-dr-defaults --target ops-mail
# alert rule dr-rpo-exceeded created
# alert rule dr-run-failed created
# alert rule dr-source-returned created
```

- **`dr_rpo_exceeded {plans?}`**(리더, 계획마다 경보 하나, `plans`가 비면 모든 계획): 보호 상태에 `ok`가 아닌 VM이 있으면 firing,
  모두 돌아오면 해소. `rpo_target_secs: 0`인 계획은 나이로는 울리지 않지만 복구 지점이 없거나 검증에 실패한 VM은 울린다(`plan off: 1 of
  3 VMs unprotected (db1 no recovery point)` — 목표를 끈 것과 보호가 없는 것은 다르다). 본문은 `plan web-tier: 1 of 3 VMs over RPO 24h
  (web2 2d)`(이름은 다섯까지)와 `Plan: /dr-plans/web-tier`(웹 계획 화면의 경로)다. 재해 장애 조치 뒤에는 죽은 prod를 기준으로 세므로
  계속 울린다 — 되돌리기(아래)가 끝날 때까지 그 계획을 규칙의 `plans`에서 빼거나 규칙을 잠시 끈다.
- **`dr_run_failed {plans?}`**(리더, 이벤트): 실행(시험·장애 조치·뒷정리)이 `failed`·`partial`로 끝나면 한 번. 본문에 실패한 VM과
  까닭(다섯까지), 그리고 경고 줄 — `source VM left stopped: db1 (…)`(계획된 이전이 prod VM을 다시 켜지 못함), `restored from an older
  recovery point: web2 (1440 min older)`, `live restore did not finish copying the disks: …` — 과 `Plan: /dr-plans/<계획>`,
  `Run: /dr-runs/<실행 id>`. prod VM을 꺼진 채 남긴 **취소한** 계획된 이전도 알린다. 도는 실행이 **30분 넘게 나아가지 않으면**
  `DR run … stalled: no progress for N min`과 단계의 마지막 일시 오류로 한 번 더 알린다(같은 멈춤에는 한 번, 다시 나아갔다 멈추면 또).
  나아감(`progress_at`)은 단계·그룹·거품이 바뀐 것과 함께, **도는 Task**(복원·시작·라이브 복원의 디스크 옮기기 — 복원 Task는 진행률을
  알리지 않으므로 Task가 `running`이면 나아가는 것으로 본다)와 **상한이 있는 기다림**(그룹의 `wait` — `timeout_secs`, 그룹 사이
  `delay_secs`, 일시 오류 없이 도는 계획된 이전 준비 — 단계 상한)이다. 그런 기다림은 제 상한이 끝낸다. 그래서 큰 복원이 몇 시간 걸려도
  울리지 않고, 일시 오류를 다시 하는 동안(계획된 이전 중 prod가 죽음 등)이나 Task가 줄만 서 있을 때 운다.
- **`dr_source_returned {plans?}`**(리더, critical 권함): 재해 장애 조치로 dr에 되살린 VM이 prod에서 아직 멈추지 않았는데
  (`status.source_fence_pending`) prod 원격이 다시 닿으면 firing — 같은 VM이 두 벌 돌 수 있다(아래 "재해 뒤 prod가 돌아올 때").
  `fence-source`(그 VM을 멈춤)나 `clear-fence`(운영자가 확인함)로 목록을 비우면 해소.
- **경보 묶음.** `alert rule add-dr-defaults --target T`(여러 번, API `POST /api/v1/alert-rules/dr-defaults {"targets": [...]}` →
  `{created, existing}`)가 앞의 둘을 warning, `dr-source-returned`를 critical로(모두 `for 0`) 만든다. 같은 이름이 있으면 그대로 둔다. 계획을 거르려면 API로 만든다:
  `{"condition": {"kind": "dr_rpo_exceeded", "plans": ["web-tier"]}, …}`. 홈의 경보 목록과 알림 센터에 그대로 보이고 대상 링크는 그
  계획 화면이다.

### 시험 장애 조치

```bash
orbivisorctl dr test web-tier --wait          # --wait 없으면 시작만 알리고 끝난다
# dr-run web-tier-test-1764205200 started (test)                       (stderr, 단계가 바뀔 때마다 한 줄)
# dr-run web-tier-test-1764205200: db1 restoring
# dr-run web-tier-test-1764205200: db1 waiting
# dr-run web-tier-test-1764205200: db1 ready
# dr-run web-tier-test-1764205200: web1 restoring
# …
# dr-run web-tier-test-1764205200 (test of plan web-tier): succeeded, started 2026-11-27 01:00 UTC, finished 2026-11-27 01:14 UTC, RTO 14m
# network drt-web-tier-1 (for lan): ready
# GROUP  VM    BACKUP               PHASE  NEW-VM    NODE  TASK        ERROR
# db     db1   db1-20261127-030000  ready  db1-drt   dr1   0190b2c4-…
# web    web1  web1-20261127-030000 ready  web1-drt  dr2   0190b2c9-…
# web    web2  web2-20261125-030000 ready  web2-drt  dr1   0190b2ca-…
orbivisorctl dr cleanup web-tier --wait       # 시험 VM을 끄고 지우고 거품 네트워크를 지운다
```

- **운영을 건드리지 않는다.** prod에 묻지 않는다.
- **복구 지점이 없는 VM.** 하나라도 있으면 **400** `dr_missing_recovery_points`(`details.vms`)로 거절한다. 알고 진행하려면 그 VM을
  고른다: `--skip-vm db1`(여러 번, API `{"skip_vms": ["db1"]}`) — 고른 VM만 `skipped`("no recovery point")이고 실패가 아니라
  `on_timeout`에 들지 않으며, 실행은 다른 VM이 모두 되어도 `partial`이다. 고르지 않은 VM에 복구 지점이 없으면 여전히 400이고, 계획에 없는
  이름은 400이다. 옛 `--allow-missing`(API `allow_missing: true`)은 복구 지점이 없는 VM을 **모두** 건너뛴다 — 본 목록과 다른 VM까지
  빠질 수 있어 권하지 않는다. `--point-in-time 2026-11-26T00:00:00Z`(API `point_in_time`, 유닉스 초)는 그 시각 이전의 가장 새 복구
  지점으로 시험한다(거품 네트워크가 필요한지도 그 사본으로 센다). 누르기 전에 `dr report --point-in-time …`(API `GET
  /dr-plans/{key}/report?point_in_time=`)이 그 시각 기준의 복구 지점·장애 조치 준비를 보인다.
- **시험망은 밖과 끊겨 있어야 한다.** 시험 VM은 IP 규칙 그대로(운영과 같은 주소)·같은 호스트 이름으로 뜨고 게스트 서비스도 그대로
  돈다. **`test_networks`의 대상이 브리지(물리망) 네트워크, 공급자(업링크) SDN 네트워크, 라우터에 붙은 네트워크면 400
  `dr_test_network_not_isolated`**(`details.networks`)다. dr LAN이 prod와 L2로 이어져 있으면 IP 충돌과 운영 클라이언트가 시험 DB에 붙는
  일이 생긴다. 그래도 진행하려면 `--allow-routed-test-networks`(API `allow_routed_test_networks`). 거품 네트워크(아래)는 늘 격리다.
- **이름·폴더·라벨.** 시험 VM은 `<vm>-drt`(63자를 넘으면 줄이고 해시를 끼움), 폴더 `dr-test/<계획>`(없으면 만듦 — 뒷정리는 빈 폴더를
  지우지 않는다), 라벨 `orbivisor.io/dr-test=<계획>`이다. 이름이 이미 쓰인 VM은 그 VM만 실패하고, 그 VM은 이 시험이 만든 것이 아니므로
  새 VM·뒷정리 대상이 아니다. **한 VM은 한 계획에만 넣는다**: 같은 원격(같은 CA 지문)의 같은 VM을 다른 계획에 넣으면 계획 만들기·바꾸기가
  **409** `dr_vm_in_other_plan`(`details: {vm, plan}`)이다 — 두 계획이 같은 VM을 되살리면 복원·라벨·시험 VM 이름을 다툰다. 엔진은 복원
  Task를 실행 라벨 `orbivisor.io/dr-run=<실행 id>`로 찾으므로 다른 실행의 Task를 제 것으로 집지 않는다. 라벨(`orbivisor.io/dr`·
  `orbivisor.io/dr-test`, 실행 라벨)은 복원 Task가 VM을 만들 때 함께 단다.
- **장애 조치 준비.** 시험은 거품·시험망으로 가므로 실제 장애 조치의 네트워크 맵은 쓰지 않는다. 그래서 시험을 시작할 때 VM마다 실제
  장애 조치가 쓸 것 — 복구 지점, 그 복구 지점이 쓰는 prod 네트워크의 dr 대상(`networks` 맵, 없으면 같은 이름)과 보안 그룹 대상, 복원
  풀, 노드 — 이 dr에 있는지 보고 실행의 `failover_readiness`(`[{vm, ok, issues: [{kind: recovery-point|network|security-group|pool|node,
  name}]}]`)에 적는다. 시험 결과는 그대로(`succeeded`여도) 두고 계획 `last_test.readiness_issues`에 문제 VM 수를 적는다 — 녹색 시험이
  장애 조치를 보증하지 않는다. `dr report`·`GET /dr-plans/{key}/report`도 지금 다시 센 `failover_readiness`를 보인다(`failover not ready:
  web1: network lan missing`).
- **거품 네트워크.** `test_networks`에 없는 prod 네트워크마다 SDN 네트워크 `drt-<계획>-<n>`을 만든다: 라우터·업링크가 없어 밖과 L3로
  끊기고, 서브넷은 그 prod 네트워크가 장애 조치 때 갈 dr 네트워크(`networks` 맵 값, 없으면 같은 이름)의 서브넷을 본뜬다(유동 IP
  풀·IPv6 알리기는 뺌 — CIDR이 운영과 같아 시험 VM들이 운영 때 주소로 서로 닿는다). 그 dr 네트워크가 없으면 그 prod 네트워크에 붙는
  NIC의 IP 규칙 주소의 망(`10.20.0.5/24` → `10.20.0.0/24`), 그것도 없으면 서브넷 없이 L2만이다. 시험 VM의 NIC는 거품 네트워크(또는
  `test_networks`의 dr 네트워크)로 간다. SDN이 세워지지 않은 클러스터에서 거품이 필요하면(복구 지점이 쓰는 네트워크 가운데
  `test_networks`에 없는 것이 있으면) **400** `dr_test_network_required` — 시험용 dr 네트워크를 미리 만들어 모두 맵에 넣는다. 거품
  이름의 네트워크가 이 계획의 시험 라벨 없이 이미 있으면(남의 네트워크 — 격리를 알 수 없다) 그 거품은 `failed`이고 시험은 멈춘다.
  되살릴 VM이 하나도 없으면 거품을 만들지 않는다.
- **뒷정리.** `dr cleanup`(API `POST /dr-plans/{key}/actions/cleanup`)은 시험 실행이 **만든** VM — 실행 기록에 적은 VM id(복원 Task의
  대상)이면서 시험 라벨이 이 계획인 것 — 을 강제로 끄고 지우며 디스크 볼륨도 지우고, 시험 라벨이 이 계획인 거품 네트워크를 지운다.
  이름만 같은 VM, 라벨만 단 VM(사람이 단 라벨, 시험 VM을 복제·내보내기 해 따라간 라벨)은 지우지 않는다. 엔진은 되살린 VM에 라벨이 붙을
  때까지 틱마다 다시 달고 실행은 그 뒤에 끝난다. 남은 것이 있는 시험 기록은 20개 정리에서 빠진다. 보고의 `leftovers`(`{run, vms, vm_ids,
  networks}`)가 지금 남은 것이다. 남은 것이 없으면
  **409** `dr_nothing_to_clean`. 뒷정리하지 않은 채 다시 시험하면 **409** `dr_cleanup_required`다. 장애 조치로 만든 VM은 뒷정리가
  지우지 않는다(실패한 장애 조치의 반쯤 만든 VM도 사람이 고른다).
- **결과.** 끝나면 계획 `status.last_test`(실행·시각·RTO·결과·`readiness_issues`)에 남는다. `dr plan list`의 `LAST-TEST-RTO`가
  그것이다.
- **시험 도중 진짜 장애.** 시험이 도는 중에 장애 조치를 누르면 그 시험을 곧 끊고(`cancelled`, `preempted: true` — 진행 중인 복원 Task는
  그대로 끝까지 가고 그 VM에도 시험 라벨이 붙는다) 장애 조치를 시작한다(장애 조치 실행의 `preempted_test`). 끊은 시험의 자동 뒷정리는
  장애 조치가 끝난 뒤에 시작한다 — 그동안 시험 VM이 dr의 풀·메모리를 쥐므로 여유가 빠듯하면 장애 조치의 복원·시작이 공간·자리
  부족으로 실패할 수 있다. 뒷정리를 먼저 하려면 장애 조치를 누르기 전에 `dr cancel` 뒤 `dr cleanup`을 한다. 그 사이 리더가 바뀌면 미룬
  뒷정리가 빠진다 — 다음 시험의 `dr_cleanup_required`가 알려 준다.

### 장애 조치(disaster·planned)

```bash
orbivisorctl dr failover web-tier --mode disaster --confirm web-tier --wait   # prod를 잃었을 때
orbivisorctl dr failover web-tier --mode planned --confirm web-tier --wait    # prod가 살아 있을 때(점검·이전)
```

- **확인.** `--confirm`(API `{"mode", "confirm"}`)은 계획 이름이어야 한다(아니면 **400** `dr_confirm_mismatch`). 웹은 계획 이름을
  쳐야 단추가 켜진다. 누르기 전에 `dr report`로 VM마다 복구 지점의 나이와 `failover_readiness`를 본다.
- **되살린 VM.** prod의 VM 이름 그대로, 계획의 맵으로 바꾼 네트워크·보안 그룹, IP 규칙을 합친 cloud-init, 폴더 `folder`, 라벨
  `orbivisor.io/dr=<계획>`. 이름이 이미 쓰인 VM은 그 VM만 `failed`(`dr_name_taken`)이고 있던 VM은 건드리지 않는다(실행은
  `partial`). 복원이 늘 그렇듯 새 MAC이고 **HA는 꺼져 있다** — 장애 조치 뒤 켠다.
- **disaster.** dr에 지금 있는 가장 새 복구 지점으로 곧장 한다. 마지막 복제 뒤에 prod에서 쓴 것은 잃는다. prod가 아직 돌고 있으면
  두 벌이 함께 도니(같은 IP) 먼저 끈다. 복구 지점이 없는 VM이 있으면 **400** `dr_missing_recovery_points` — 시험과 같이 `--skip-vm <VM>`(API
  `skip_vms`)으로 고른 VM만 `skipped`(실패가 아니라 `on_timeout: stop`이 나머지를 막지 않는다). 랜섬웨어·논리 손상이 복제됐으면
  `--point-in-time <RFC 3339>`(API `point_in_time`)로 그 시각 이전의 가장 새 사본을 고른다(VM마다 따로 고르려면 손으로 `backup restore` —
  `dr report --point-in-time`으로 그 시각에 빠지는 VM을 먼저 본다). 복원 Task가 실패하면:
  일시 오류(자리·할당량·노드가 꺼짐·닿지 않음·시간 초과)면 **같은 사본으로 한 번 더** 하고, 그 밖(깨진 사본일 수 있다)이면 **다음
  오래된 사본**으로 다시 한다 — 써 본 사본과 같은 전체 백업을 바탕으로 한 증분 사슬은 건너뛴다(깨진 바탕을 다시 읽지 않는다). 써 본 것은
  단계의 `tried`, 까닭은 `notes`, 사본은 셋까지, 검증 실패 사본은 처음부터 쓰지 않는다. **더 오래된 사본으로 되살린 VM은 RPO보다 많은
  데이터를 잃는다**: 단계의 `lost_secs`(처음 고른 사본과 쓴 사본의 시각 차)에 적고, 실행은 다른 VM이 모두 되어도 `partial`이며
  `dr_run_failed`가 운다(그룹 사이에 데이터 시점이 어긋날 수 있다 — 앱에서 확인한다). 실패한 복원이 VM을 남겼으면(라이브 복원은 VM을
  먼저 만든다) 다시 하기 전에 그 VM(이 실행이 만든 id)을 지운다. 끝나면 이 실행이 만들거나 이어 받은 dr의 VM 모두를 운영 쪽 VM id와
  함께 계획 `status.source_fence_pending`에 적는다(아래 "재해 뒤 prod가 돌아올 때").
- **planned 사전 검사.** 시작할 때 prod에 닿아야 하고(저장한 CA·토큰으로 `GET /cluster`, 10초 — 아니면 **409**
  `dr_source_unreachable`, disaster를 쓴다), **prod의 VM을 하나라도 끄기 전에** 끝까지 갈 수 있는지 본다. 하나라도 어긋나면 **409**
  `dr_planned_preflight`(`details.problems: [{code, vm?, message}]`)로 거절하고 아무것도 끄지 않는다: `token_role`(prod 원격 토큰이 admin이
  아님), `no_remote_here`(prod에 이 클러스터 — 같은 CA 지문 — 의 원격이 없음, prod에서 `remote add dr …`), `vm_missing`(계획의 VM이
  prod에 없음), `no_backup_pool`(prod에 그 VM의 지난 백업이 없고 `source_backup_pool`도 없음), `no_receiving_pool`(dr에 사본을 받을 백업
  풀이 없음), `unreadable`(prod 목록을 읽지 못함), **dr 쪽** `dr_readiness`(prod VM의 지금 NIC로 본 네트워크 맵 대상·보안 그룹 대상,
  복원 풀, 노드가 dr에 없음 — 복구 지점은 보지 않는다: 새 사본을 받는다), `dr_name_taken`(dr에 같은 이름의, 이 계획이 되살리지 않은 VM이
  있음). 준비가 끝난 뒤 dr 복원이 거절되면 prod와 dr 둘 다 꺼지므로 이것을 먼저 본다. 계획된 이전에 `point_in_time`·`skip_vms`·
  `allow_missing`을 주면 **400**이다(모든 VM의 새 사본을 쓴다).
- **planned.** VM마다 먼저 prod 쪽을 준비한다(단계 `preparing`, `dr run`의 PHASE에 `preparing (shutdown)`처럼): (1) 그룹
  **역순**으로(뒤 그룹이 모두 꺼진 뒤 앞 그룹) `POST /vms/{vm}/actions/stop`(ACPI), 5분 뒤에도 켜져 있으면 `?mode=force`, (2) 꺼지면
  새 백업 `POST /vms/{vm}/backups` — 그 VM의 가장 새 prod 백업과 같은 풀·저장소에 증분으로(없으면 `source_backup_pool`에), 이름은
  실행마다 정해 다시 불러도 둘을 만들지 않는다, (3) 그 백업을 이 클러스터로 `POST /backups/{b}/actions/replicate` — 받는 원격은 prod에 등록된 원격 가운데 CA 지문이
  이 클러스터의 것(이름이 달라도 찾는다 — 없으면 그 VM은 "the source cluster has no remote for this cluster"로 실패), 풀은 그 VM의
지금 복구 지점이 든 이곳의 백업 풀(없거나 저장소 사본이면 이곳 백업 풀 가운데 이름이 가장 앞선 것), (4) 사본이 `ready`로 오면 그
  사본으로 복원한다. **모든 VM의 준비가 끝난 뒤에** 첫 그룹의 복원을 시작한다(prod 쪽 백업은 VM마다 한꺼번에 낸다 — `dr_max_parallel`은
  dr 쪽 복원·시작에만 든다). 준비 시간은 실행의 `prepare_secs`에 따로 적고 RTO에 든다. prod 쪽은 지금 있는 API만 부르므로 옛 판이어도 된다.
- **planned의 오류와 되돌림.** prod에 닿지 않거나 시간 초과·5xx면 일시 오류다: 기다리며 60초마다 다시 부르고 단계의 `last_error`·
  `retrying_since`에 적는다(`dr run`에 `db1: retrying since …: cannot read the source cluster: …`, 30분 넘게 나아가지 않으면 경보
  "stalled"). prod를 읽지 못하는 동안은 단계 상한을 세지 않는다(그동안 prod 쪽 상태를 모른다) — 그래서 오래 닿지 않으면 사람이 취소한다.
  읽기·부름의 401·403(토큰 만료·취소)·404와 그 밖의 4xx는 그 VM의 실패다. 단계마다 상한이 있다: 처음 shutdown부터 15분 안에 꺼지지
  않으면, 백업·복제가 하루 안에 끝나지 않으면 그 VM은 `failed`.
  **준비는 전부 아니면 전무다**: 어느 VM이든 준비(정지·백업·복제)가 실패하면 **`on_timeout`과 상관없이** 하나도 복원하지 않고, 아직 끄지
  않은 VM에는 shutdown을 보내지 않으며, 실행은 `failed`다(`error`에 "a planned failover recovers all VMs or none"). prod가 살아 있는
  이전에서는 앱을 두 사이트로 가르지 않는 것이 안전하다. 복원은 모든 VM의 준비가 끝난 뒤에만 시작한다.
  **이 실행이 끄고 되살리지 못한 VM — 준비에서 실패했거나 그 때문에·취소로 복원 전에 건너뛴 것 — 은 prod에서 다시 켠다**(`POST
  /vms/{vm}/actions/start`). 닿지 않음·5xx·409 `vm_busy`(이 실행이 낸 prod 백업이 아직 돎)면 물러서며(1~5분) **30분까지** 다시 하고,
  실행은 다시 켜기가 끝나거나 실패가 적힐 때까지 끝나지 않는다. 켜면 단계의 `notes`에 "restarted the source VM …", 켜지 못하면(4xx·
  상한) 단계의 `prepare.restart_error`와 `notes`에 적고 경보 본문에 `source VM left stopped: …`이다 — prod에서 손으로 켠다.
  준비가 끝나 dr에서 복원하다 실패한 VM은 다시 켜지 않는다(사본은 왔고 앞 그룹이 이미 dr에서 돌 수 있다) — 그 VM은 dr에서 손으로
  복원하거나 prod에서 켠다(사전 검사가 dr 쪽 준비를 보므로 드물다).
  5분 뒤의 강제 정지는 전원을 뽑는 것과 같아(crash-consistent) 그 VM의 마지막 백업도 그 수준이다. 계획된 이전은 끝나면 prod VM이
  모두 꺼진 상태다(원하는 상태 `stopped` — prod 노드가 다시 켜도 VM은 켜지지 않는다).
  **planned 중에 prod와 끊기면** 먼저 prod가 죽었는지, **사이트 사이 링크만 끊겼는지** 확인한다. 역순으로 끄므로 아직 끄지 않은 앞 그룹
  (대개 db)은 prod에서 아직 돈다 — 링크만 끊긴 채 disaster로 넘기면 그 VM이 두 벌이 된다(다시 이어지면 `dr_source_returned`가 알리지만
  끊긴 동안은 막을 길이 없다). prod가 죽었으면 `dr cancel` 뒤 disaster로 간다(취소한 실행은 prod에 닿지 않으면 끈 VM을 한 번만 다시 켜
  보고 기다리지 않는다 — `vm_busy`처럼 prod가 답하면 다시 한다).
- **라이브 복원**(`live: true`): 복원 Task가 VM을 켜면(Task는 아직 디스크를 옮긴다) 곧 그룹의 기다림으로 넘어가고, RTO도 VM이 켜진
  때로 센다. 디스크 옮기기도 동시성(`dr_max_parallel`·노드당 둘)에 든다 — VM이 켜진 뒤에도 옮기기가 끝나야 다음 복원이 그 자리를 쓴다.
  디스크 옮기기가 실패하면 단계의 `copy_error`·`notes`에 적고(VM은 디스크를 다 받지 못했다 — 확인한다) 실행은 `partial`이며
  `dr_run_failed`가 운다. 실행은 옮기기가 끝나야 끝난다.
- **다시 돌리기.** 부분 실패 뒤 같은 장애 조치를 다시 돌리면 이 계획이 지난번에 되살린 VM(그 이름, 라벨 `orbivisor.io/dr=<계획>`)은
  다시 만들지 않는다: 지난 실행에서 **`ready`였던** VM은 `skipped`("already recovered by this plan")로 지나고 되살린 것으로 센다(다른 VM이
  모두 되면 실행은 `succeeded`). 복원만 되고 켜지 못했거나 기다림에서 실패한 VM은 **이어 받아** 켜고 그룹의 기다림부터 한다(`notes`에
  "took over VM …"). 잘 되살아난 VM을 지우지 않아도 된다. 라벨이 없는 같은 이름의 VM은 여전히 그 VM만 `dr_name_taken`이다.
- **동시성.** 그룹 안의 VM은 함께 되살린다: 실행마다 복원·시작·지우기 Task를 `dr_max_parallel`(아래)개까지, 노드마다 둘까지. 그룹의
  모든 VM이 `ready`·`failed`·`timed_out`이 되면 `delay_secs` 뒤 다음 그룹이다.
- **기다림.** 복원 Task → `vm-start` Task → 그룹의 `wait`: `running`(QEMU가 돔), `guest`(게스트 에이전트가 답함), `ip`(게스트 에이전트가
  기대 IP를 보고함 — IP 규칙의 고정 주소, 없으면 아무 전역 주소). 시작 Task가 끝난 뒤 `timeout_secs`가 지나면 그 VM은 `timed_out`.
  `on_timeout: stop`이면 실패·시간 초과가 하나라도 나오면 남은 VM은 `skipped`이고(진행 중인 것은 끝까지) 실행은 `partial`(준비된 VM이
  없으면 `failed`)이다.

### 취소·실행 기록·RTO

```bash
orbivisorctl dr cancel web-tier               # 지금 단계 뒤에 멈춘다(진행 중인 Task는 끝까지)
# dr-run web-tier-test-1764205200: cancel requested
orbivisorctl dr runs web-tier                 # 새것부터, 계획마다 최근 20개
# NAME                          KIND               STATE      STARTED               RTO  READY  ERROR
# web-tier-cleanup-1764206400   cleanup            succeeded  2026-11-27 01:20 UTC  -    3/3
# web-tier-test-1764205200      test               succeeded  2026-11-27 01:00 UTC  14m  3/3
# web-tier-failover-1763600000  failover-disaster  succeeded  2026-11-20 00:53 UTC  66m  3/3
orbivisorctl dr run web-tier-test-1764205200 --watch     # 이름이나 id, 바뀔 때마다 다시 찍음(-o json이면 JSON Lines)
```

- **취소.** `POST /dr-plans/{key}/actions/cancel`. 도는 실행이 없으면 **409** `dr_no_active_run`. 아직 시작하지 않은 VM과 기다리던 VM은
  `skipped`, 실행은 `cancelled`다. 취소한 시험은 끝난 상태를 저장한 뒤 뒷정리 실행을 저절로 시작한다(손으로 `dr cleanup`을 누를 필요가
  없다 — 누르면 그 뒷정리가 도는 동안 **409** `dr_run_active`). 취소한 장애 조치가 이미 만든 VM은 남는다(지우지 않음). 취소한 계획된
  이전은 이 실행이 끄고 아직 되살리지 않은 prod VM을 다시 켠다(위).
- **실행 기록.** 실행은 리소스 `DrRun`(Raft)이다: `{plan, plan_name, kind, plan_spec(시작한 때의 계획), max_parallel}`과 상태
  `{state, started_at, finished_at, rto_secs, prepare_secs, group, error, bubbles, steps, progress_at, preempted, preempted_by,
  preempted_test, failover_readiness}`(실행 spec에는 `skip_vms`·`allow_missing`·`point_in_time`도). `kind`는 `test`·`failover-planned`·
  `failover-disaster`·`cleanup`, `state`는 `running`·`succeeded`·`partial`·`failed`·`cancelled`, VM마다의 `phase`는 `pending`·`preparing`·
  `restoring`·`starting`·`waiting`·`ready`·`failed`·`timed_out`·`skipped`(뒷정리는 `deleting`·`deleted`)이고 그 단계의 Task·새 VM·노드·
  오류가 함께 있다. 단계에는 이 실행이 만든 VM id(`vm_id`), 라이브 복원의 디스크 옮기기(`copy_task`), 써 본 복구 지점(`tried`), 기록
  (`notes`), 다시 해 보는 일시 오류(`last_error`·`retrying_since`), 실패한 단계(`failed_in` — `preparing`·`restoring`·`starting`·
  `waiting`), 더 오래된 사본으로 잃은 시간(`lost_secs`), 라이브 복원의 옮기기 실패(`copy_error`), 다시 복원하기 전에 지울 VM
  (`discard_vm`), prod에서 다시 켜지 못한 까닭(`prepare.restart_error`)도 있다. 이름은 `<계획>-<test|failover|cleanup>-<시작 유닉스 초>`. 계획마다 끝난 실행을 20개만 남긴다. `GET
  /api/v1/dr-plans/{key}/runs`, `GET /api/v1/dr-runs/{key}`, watch 종류 `recovery-plan`·`dr-run`.
- **RTO.** 실행 시작부터 마지막 VM이 `ready`가 될 때까지(`ready`가 없으면 없음). 계획된 이전은 prod 준비 시간(`prepare_secs`)을 포함한다.
  `succeeded`가 아닌 실행의 RTO는 되살린 VM만으로 센 값이라 실제보다 짧다 — CLI는 `>=14m`으로 보인다.
  시험의 RTO는 실제 장애 때의 어림이다(거품 네트워크를 만드는 시간이 들고 prod 준비는 없다).
- **계획에 실행 하나.** 계획마다 도는 실행은 하나다(상태 머신의 독점 값 `dr-run` — 다른 실행이 돌면 **409** `dr_run_active`, 장애
  조치만은 도는 시험을 끊는다). 리더가 바뀌면 새 리더가 실행 기록에서 이어 가고, 이미 낸 복원·시작·정지 Task(이 실행의 라벨
  `orbivisor.io/dr-run`이 달린 같은 이름·복구 지점의 복원, 이 실행이 만든 VM의 시작 — 저장하지 못한 걸음도)와 prod 쪽 백업·복제를 찾아
  다시 내지 않는다. 다른 계획·실행의 Task는 집지 않는다(한 VM은 한 계획에만 — 위).

### 되돌리기(failback)와 reprotect

자동 되돌리기는 없다. **연속 복제를 쓰면** 백업을 거치지 않고 돌아온다:

1. prod가 돌아오면 dr에서 `dr fence-source`로 prod의 옛 VM을 멈춘다(지우지 않는다).
2. prod에 dr을 원격으로 등록하고(그 VM들에 `backup.create`와 `vm.power`) 거꾸로 된 계획을 만들면서 옛 VM의 디스크를 쓰게 한다:

   ```bash
   # prod에서(admin). web1·web2의 옛 VM은 지워지고 그 디스크를 dr의 내용으로 맞춘다
   orbivisorctl dr plan create web-back --source dr --pool local --group web=web1,web2 --replicate-every 1m --overwrite-vms web1,web2
   ```

   웹은 "새 DR 계획"의 **기존 VM 디스크 사용**이다. 첫 회차는 1 MiB마다의 해시를 견주어 달라진 조각만 받는다. 켜져 있는 VM, 사용자가 만든
   스냅샷이 있는 등 지울 수 없는 VM, 풀이 다른 VM은 거절한다(장애 조치가 남긴 시점의 스냅샷은 VM과 함께 지운다)(409 `dr_overwrite_refused`와 VM 삭제의 오류들). 옛 VM은 dr과의 세션이 열린 **뒤에**
   지우므로 dr에 닿지 않으면 그대로 남는다. 그 전에 옛 VM을 켜면 새로 쓴 것이 있으므로 지우지 않고 복제를 일시 중지한 뒤 까닭을 알린다. 크기나 암호화 여부가 맞는 디스크가 없으면 VM을 두고 처음부터 받으며 `warning`으로 알린다.
3. 복구 지점이 생기면 `dr failover web-back --mode planned --confirm web-back`으로 돌아온다: dr의 VM을 끄고 마지막 바뀐 곳을 받아 시작한다.
4. dr의 원래 계획은 `dr replica resume <이름> --overwrite`로 다시 prod에서 받게 한다(dr의 꺼진 VM과 장애 조치가 남긴
   스냅샷을 지우고 그 디스크를 이어 쓴다. 사용자가 만든 스냅샷이 있으면 409 `vm_has_snapshots`다).

**백업 사본을 쓰는 계획**은 이 순서다:

1. **prod를 되살린다 — 먼저 막는다.** 아래 "재해 뒤 prod가 돌아올 때"대로 **먼저 `dr fence-source`로** prod의 옛 VM을 멈춘다(목록이
   빈다). 되돌리기는 원래 이름으로 복원하므로 그다음 그 VM들을 지우거나(데이터는 dr의 것이 새것이다) 이름을 비운다. fence 없이 옛 VM을
   손으로 지웠거나 prod를 새로 만들었으면(dr에 다시 원격으로 등록 — `remote set`·`remote add`) 확인한 뒤 **`dr clear-fence`로** 목록을
   비운다 — 목록이 남으면 `dr_source_returned`가 계속 운다. fence는 장애 조치 때의 prod VM(id)만 끄므로 4단계에서 같은 이름으로 새로
   만든 운영 VM은 끄지 않는다(`different_vm`).
2. **dr에서 다시 보호한다.** `orbivisorctl dr reprotect web-tier --remote prod --pool bk --at 03:00 --keep-daily 7`(API `POST
   /dr-plans/{key}/actions/reprotect {"remote", "pool", "backup_pool"?, "schedule", "keep"}`)가 되살린 VM(라벨 `orbivisor.io/dr=<계획>`)을
   라벨로 고르는 백업 작업 `dr-reprotect-<계획>`을 만들고(이미 있으면 이 값으로 바꾼다 — **200**) 그 백업을 prod의 백업 풀 `pool`로
   복제하게 한다. 백업은 이곳의 `backup_pool`(없으면 계획의 `pool` — 백업 풀이어야 한다)에 쓴다. 되살린 VM이 없으면 **409**
   `dr_no_recovered_vms`. 다시 부를 때 주지 않은 칸(`schedule`·`keep`·`backup_pool`)은 이미 있는 작업의 것 그대로다(백업 작업 화면에서
   고친 보존·요일을 지우지 않는다 — CLI는 `--at`·`--keep-*`를 생략하면 보내지 않는다). 처음 만들 때는 `schedule`이 있어야 하고(**400**)
   보존 규칙을 주지 않으면 모두 둔다(풀이 찬다 — `--keep-daily` 등을 준다). 출력: `backup-job dr-reprotect-web-tier set: recovered VMs of
   plan web-tier replicate to prod/bk`. 원격·풀
   검사는 백업 작업과 같다(**400**). prod에 dr이 원격으로 등록돼 있어야 사본이 prod에서 복구 지점이 된다(`backup list`의 `ORIGIN`).
3. **prod에 거꾸로 된 계획을 만든다.** prod에서 `source: dr`인 계획(같은 VM 이름, prod의 풀·네트워크 맵)을 만들고 `dr report`로 복구
   지점이 왔는지 본다. 원하면 prod에서 시험 장애 조치를 먼저 돌려 본다.
4. **점검 창에 planned로 돌아온다.** prod에서 `dr failover <거꾸로 된 계획> --mode planned --confirm …`: dr의 VM을 그룹 역순으로 끄고
   마지막 백업을 prod로 보낸 뒤 prod에서 그룹 차례로 되살린다. prod에 등록한 dr 원격의 토큰은 dr의 **admin**이어야 하고 dr에 prod의
   원격이 있어야 한다(사전 검사 `dr_planned_preflight`).
5. **정리.** dr에서 꺼진 VM과 백업 작업 `dr-reprotect-<계획>`을 지우고(작업을 지워도 사본은 남는다), prod의 백업 작업에 다시 `--replicate
   dr/<풀>`을 걸어 원래 방향의 보호로 돌아간다. dr의 계획은 그대로 다시 쓴다.

### 재해 뒤 prod가 돌아올 때(두 벌 막기)

재해로 꺼진 prod VM은 원하는 상태가 `running`인 채 죽었다. prod 노드가 다시 켜지면 **VM이 스스로 다시 켜지고**(HA가 없어도) dr에서
같은 이름·같은 IP로 돌던 VM과 두 벌이 함께 돈다. prod의 백업 작업도 다시 dr로 복제를 보내 dr 계획의 보호 상태가 낡은 prod 쪽 사본으로
`ok`가 되고, 실수로 다시 누르면 그 사본이 복구 지점이 된다.

- **prod를 망에 다시 잇기 전에** 격리한 채(관리망만) 그 VM들을 멈추고, 백업 작업의 `replicate`를 끈다.
- 재해 장애 조치가 끝나면 dr은 되살린 VM을 계획 `status.source_fence_pending`에 적는다(`dr report`가 경고로 보인다). prod 원격이 다시
  닿으면 경보 **`dr_source_returned`**(critical)가 울린다. 자동으로는 아무것도 하지 않는다.
- 목록은 `[{vm, source_id, ca_fingerprint}]`이다 — 장애 조치 때의 prod VM id(복구 지점 백업의 `spec.vm`)와 prod 원격의 CA 지문.
  재해 장애 조치가 이 실행으로 만들거나 이어 받은 dr의 VM 모두가 든다(켜지 못한 VM도 — 사람이 켤 수 있다).
- **`orbivisorctl dr fence-source web-tier`**(API `POST /dr-plans/{key}/actions/fence-source` → `{results: [{vm, ok, result, error?}],
  pending}`)가 prod에서 **그 id의 VM만** `POST /vms/{id}/actions/stop?mode=force`로 끄고 원하는 상태를 `stopped`로 둔다(prod 노드가 켜도
  다시 켜지지 않는다). `result`는 `stopped`, `not_found`(prod에 없음), `different_vm`(같은 이름이지만 다른 VM — 되돌리기로 새로 만든 운영
  VM 등, 끄지 않음), `different_cluster`(prod 원격이 장애 조치 때와 다른 클러스터를 가리킴 — 끄지 않고 목록에 둠), `failed`다. 앞의 셋은
  목록에서 빠지고, 목록이 비면 경보가 풀린다. 옛 기록(이름만)은 이름으로 끈다.
- **`orbivisorctl dr clear-fence web-tier`**(API `POST /dr-plans/{key}/actions/clear-fence` → 계획, admin, 감사 `dr-plan clear-fence …`)는
  prod에 아무것도 하지 않고 목록을 비운다 — 옛 VM이 멈췄거나 없음을 스스로 확인했을 때(fence 없이 지움, 원격을 새 클러스터로 바꿈,
  `different_cluster`) 쓴다. 사전 검사: 목록이 비면 **409** `dr_nothing_to_fence`,
  prod에 닿지 않으면 **409** `dr_source_unreachable`, 토큰이 viewer면 **409** `dr_fence_preflight`. 일부가 실패하면 그것만 남고 CLI는 끝
  코드 1이다.

### 설정·권한·기능·오류

- **`dr_max_parallel`**(클러스터 설정, 1~32, 기본 4): 실행 하나가 동시에 진행하는 복원·시작·지우기 Task 수다(노드마다는 둘로 고정).
  `orbivisorctl settings set dr_max_parallel=8`(API `PATCH /api/v1/settings {"dr_max_parallel": 8}`, admin)로 바꾸고, 새로 시작하는
  실행부터 쓴다(실행 spec의 `max_parallel`). 범위 밖이면 **400**, 모든 노드가 `dr-plans`를 알아야 한다(**409** `cluster_upgrading`).
- **권한.** 계획·실행·보고 읽기는 루트 `cluster.read`(viewer 이상), 계획 만들기·바꾸기·지우기와 시험·장애 조치·뒷정리·취소·reprotect는
  루트 `cluster.admin`이다(fence-source·clear-fence도). 실행이 내는 복원·시작·지우기는 엔진이 하므로 폴더 권한을 따로 보지 않는다. 감사 로그에
  `dr-plan create|update|delete|test|failover … <mode>|cleanup|cancel|reprotect|fence-source|clear-fence`가 남는다.
- **기능.** 모든 온라인 노드가 기능 `dr-plans`를 알아야 계획을 쓰고 실행을 시작한다(아니면 **409** `cluster_upgrading` — 이름·형식
  검사보다 먼저, 읽기는 된다). 복원 맵(위 "백업과 복원")은 기능 `restore-remap`이다. 웹은 모르는 노드가 있으면 띠로 알리고 쓰기·실행을
  막는다.
- **오류 코드.**

| 상태 | 코드 | 언제 |
|---|---|---|
| 400 | `invalid_request` | 계획 형식, 없는 풀·노드·네트워크·보안 그룹, reprotect의 풀·일정 |
| 400 | `dr_confirm_mismatch` | 장애 조치의 `confirm`이 계획 이름이 아님 |
| 400 | `dr_test_network_required` | 시험에 거품이 필요한데 SDN이 없음 |
| 400 | `dr_test_network_not_isolated` | 시험망이 브리지·공급자·라우터 네트워크(`details.networks`, `allow_routed_test_networks`) |
| 400 | `dr_missing_recovery_points` | 복구 지점이 없는 VM(`details.vms` — `skip_vms`로 고름) |
| 400 | `invalid_request` | `skip_vms`에 계획에 없는 VM, 계획된 이전에 `point_in_time`·`skip_vms`·`allow_missing` |
| 404 | `not_found` | 계획·실행이 없음 |
| 409 | `cluster_upgrading` | `dr-plans`를 모르는 노드가 있음 |
| 409 | `name_taken` | 같은 이름의 계획이 있음 |
| 409 | `dr_vm_in_other_plan` | 같은 원격의 같은 VM이 다른 계획에 있음(`details: {vm, plan}`) |
| 409 | `dr_source_missing` | `source` 원격이 등록돼 있지 않음 |
| 409 | `dr_run_active` | 그 계획의 실행이 돎(시작·계획 지우기 — 장애 조치는 시험을 끊는다) |
| 409 | `dr_cleanup_required` | 지난 시험의 VM·네트워크가 남음(시험·계획 지우기 — 먼저 `cleanup`) |
| 409 | `dr_planned_preflight` | 계획된 이전의 사전 검사 실패(`details.problems`) — 아무것도 끄지 않음 |
| 409 | `dr_nothing_to_fence` | fence-source할 VM이 없음 |
| 409 | `dr_fence_preflight` | fence-source의 prod 토큰이 VM을 끌 수 없음 |
| 409 | `dr_nothing_to_clean` | 뒷정리할 것이 없음 |
| 409 | `dr_no_active_run` | 취소할 실행이 없음 |
| 409 | `dr_source_unreachable` | planned·fence-source인데 prod에 닿지 않음 |
| 409 | `dr_no_recovered_vms` | reprotect할 되살린 VM이 없음 |
| 409 | `dr_replicas_remain` | 계획을 바꾸거나 지우면 복구 지점을 잃는 VM이 있음(`details.vms` — `delete_replicas=true`) |
| 409 | `dr_recovered` | 복제를 재개하려는 VM이 장애 조치로 되살린 VM을 갖고 있거나 되살리는 중(`overwrite=true`) |
| 409 | `dr_overwrite_refused` | `overwrite_vms`의 VM의 디스크를 넘겨받을 수 없음(풀이 다르거나 노드가 오프라인) |
| 412 | `revision_mismatch` | `plan set`의 `If-Match`가 어긋남 |

  VM 하나의 실패는 실행의 그 단계 `error`에 적는다: `no recovery point`, `dr_name_taken: …`, 복원·시작 Task의 오류, `timed out`, planned의
  `VM … is not on the source cluster`·`source backup …: …`·`the source VM … did not stop within 900 s`·`stopping the source VM …: …`(401·
  403·404)·`cannot read the source cluster: … HTTP 401 …`(토큰 거절), 다시 복원하기 전 `cannot delete VM … left by the failed restore` 등.

### 웹

보호 › 복제·재해 복구 › **DR(재해 복구)** 항목(`/dr-plans`, 실행 화면 `/dr-runs/<id>`도 이 항목)이다. 계획 목록은 운영 클러스터·VM
수·RPO 지킴 막대·마지막 시험 RTO·도는 실행이고, 계획 화면은 개요(보호 상태 표·연속 복제 표·최근 시험·지난 장애 조치)·계획(편집)·실행(기록) 탭과
"테스트"·"장애 조치"·"정리"·"실행 취소"·"다시 보호"·"계획 삭제" 단추다. 자세한 것은 [웹 화면 둘러보기](web-ui.md#dr-화면).

### 한계와 계획 76이 아직 하지 않는 것

- 동기 복제(RPO 0)와 스토리지 배열 복제 연동이 없다. RPO는 [연속 복제](#연속-복제)의 간격(1분부터)이나 백업 복제 간격이다.
- 자동 장애 조치(사이트 감시로 스스로 넘김)가 없다 — 분할 위험 때문에 사람이 누른다. 자동 되돌리기도 없다(위 순서).
- 게스트 안 스크립트(복구 뒤 명령), DNS 바꾸기, 외부 로드밸런서 연동, 보고서 PDF가 없다.
- **IP 바꾸기는 cloud-init이 있는 게스트만이다.** cloud-init이 없는 게스트(Windows 등)는 IP가 그대로이고, 지금은 경고도 남기지 않는다
  (설계의 "IP not changed — no cloud-init" 경고는 아직 없다). 원본에 cloud-init이 없었으면 씨앗을 새로 붙인다.
- **되살린 VM은 cloud-init에게 "새 인스턴스"다.** 씨앗의 instance-id는 VM id와 씨앗 내용의 해시이고(`iid-…`) 복원한 VM은 늘 새 id이므로
  IP 규칙이 없어도 instance-id가 바뀐다 — 원본 instance-id를 지킬 칸은 없다. 그리고 cloud-init(NoCloud)은 기본으로 network-config를 새
  인스턴스일 때만 적용하므로 instance-id를 지키면 IP가 바뀌지 않는다. 그래서 게스트는 첫 부팅 모듈(per-instance)을 다시 돈다: **SSH 호스트
  키를 새로 만들고**(클라이언트가 키가 바뀌었다고 경고), user-data의 `users`·`chpasswd`·`runcmd`·`bootcmd` 등을 다시 돈다(초기 설치
  스크립트가 디스크를 만지거나 비밀번호를 되돌릴 수 있다). 원본에 cloud-init이 없던 VM에 씨앗을 새로 붙이면 이것이 처음 부팅처럼 돈다.
  user-data는 여러 번 돌아도 되게 쓰고, 시험 장애 조치로 먼저 확인한다.
- **규칙이 없는 NIC는 DHCP가 된다.** network-config가 있으면(규칙·DNS·SDN NIC가 하나라도) cloud-init에 모든 NIC를 적고, 규칙도 백업의
  cloud-init 항목도 없는 NIC는 IPv4 DHCP로 적는다(빈 항목). 2-NIC VM에서 NIC 1에만 규칙을 주면 게스트 안에서 고정으로 둔 NIC 0이 DHCP로
  덮일 수 있다 — 고정 주소 NIC에는 그 주소 그대로의 규칙도 준다.
- **SDN 네트워크로 가는 NIC.** 고정 주소 규칙은 cloud-init이 아니라 IPAM 주소로 잡고(다른 VM·라우터가 쓰거나 서브넷 밖이면 그 VM의
  복원이 실패), 그 NIC의 cloud-init 항목은 비운다 — 게이트웨이는 규칙의 것이 아니라 서브넷의 것이다. `dhcp` 규칙은 IPAM이 새 주소를
  준다.
- **리더가 바뀌는 순간의 틈.** 취소한 시험의 끝난 상태를 저장한 뒤 뒷정리 실행을 만들기 전에 리더가 바뀌면 자동 뒷정리가 빠진다 —
  `dr cleanup`을 손으로 한다(다음 시험이 `dr_cleanup_required`로 알려 준다). 뒷정리가 VM을 지운 뒤 디스크 볼륨 지우기를 내기 전에 리더가
  바뀌거나 볼륨 지우기가 거절되면 그 볼륨이 풀에 남는다(경고 로그 — `orbivisorctl volume list`로 찾아 지운다).
- 장애 조치가 반쯤 만든 VM은 지우지 않는다. 다시 돌리면 이 계획이 되살린 VM은 건너뛴다(위 "다시 돌리기").
- 계획된 이전의 prod 쪽 관찰은 준비 중인 VM마다 `GET /backups/{name}`을 차례로 부른다(10초 제한) — VM 수백 대면 한 틱이 길어진다.
- 시험 VM 폴더 `dr-test/<계획>`는 뒷정리가 지우지 않는다(빈 폴더가 남는다).
- 계획된 이전은 사본을 이곳의 백업 풀로만 받는다. 백업 풀이 없거나 prod에 그 VM의 백업도 `source_backup_pool`도 없으면 사전 검사가
  거절한다(`no_receiving_pool`·`no_backup_pool`).

## VMware에서 가져오기

VMware VM을 OVA 파일로 내보내거나 ESXi·vCenter 데이터스토어에서 바로 읽어 Orbivisor로 가져온다. 가져오기(`vm-import`)는
세 단계다: OVA를 올리거나 ESXi의 VM을 고르면 orbivisord가 OVF(또는 `.vmx`와 디스크 디스크립터)를 읽어 원본 VM(CPU, 메모리,
펌웨어, 디스크, NIC)과 Orbivisor VM 제안을 보이고, 사용자가 이름·풀·네트워크 매핑과 고칠 값을 정해 실행하면 디스크를
볼륨으로 옮겨 **꺼진** 새 VM을 만든다. 실행이 실패하면 원본이 남으므로 값을 바꿔 다시 실행한다.
VM 여러 대를 한 번에, 켜진 VM을 짧은 중단으로 옮기려면 아래 [vCenter 일괄 이전과 따뜻한 이전](#vcenter-일괄-이전과-따뜻한-이전)을
쓴다(계획 72). Orbivisor VM을 VMware로 가져가는 OVA 내보내기는 [VM 안내](vms.md#ova로-내보내기)에 있다.

**OVA 만들기.** VMware에서 VM을 먼저 끈다(스냅샷이 있으면 통합하거나 지운다).

- vSphere Client의 "Export OVF Template"은 `.ovf`·`.mf`·`.vmdk` 파일들을 내려받는다(OVA 하나가 아니다). 그 폴더를
  `ovftool`로 OVA 하나로 묶는다: `ovftool web01/web01.ovf web01.ova`. `ovftool`로 바로 내보내도 된다:
  `ovftool vi://user@vcenter/DC/vm/web01 web01.ova`.
- VMware Workstation·Fusion은 "File → Export to OVF…"에서 파일 이름을 `.ova`로 정한다.
- 디스크는 VMDK(streamOptimized·monolithicSparse)여야 한다. 압축(`ovf:compression`)·분할(`ovf:chunkSize`) 디스크,
  VM 여럿이 든 OVA, 디스크가 32개 또는 NIC가 16개를 넘는 VM은 받지 않는다(400 `invalid_ova`).

```bash
orbivisorctl import ova web01.ova --name web01  # 먼저 받을 수 있는지 묻고 올린다(이 노드에 원본이 남는다)
orbivisorctl import list
# NAME   NODE   SOURCE  PHASE  VM
# web01  node1  web01   ready  -
orbivisorctl import get web01                   # 원본 VM, 제안, 디스크와 NIC, 경고
# proposal: 1 sockets x 2 cores, 1024 MiB, uefi, virtio-blk disks, virtio NICs
orbivisorctl import run web01 --name web --pool local --net "VM Network=lan"  # 디스크를 볼륨으로 옮겨 꺼진 VM web을 만든다
orbivisorctl import run web01 --name web --pool local --net lan --disk-bus sata --nic-model e1000e --memory 4096 --new-macs
orbivisorctl vm start web
orbivisorctl import delete web01                # 가져오기와 남은 원본 파일을 지운다(만든 VM은 남는다)
```

**ESXi·vCenter에서 바로 가져오기.** 내보내기 없이 orbivisord가 ESXi(또는 vCenter)의 데이터스토어 브라우저
(`https://호스트/folder`)에서 `.vmx`와 디스크를 HTTPS로 읽는다. VMware에서 VM을 **끄고**, 스냅샷이 있으면 통합하거나
지운다(스냅샷 디스크는 400 "the VM has snapshots; consolidate or delete them in VMware first", RDM도 400). 디스크는
VMFS·flat VMDK(디스크립터 + `-flat.vmdk`)여야 한다. 아래의 제안·네트워크 매핑·MAC·상태 등은 OVA와 같다.

```bash
export ORBIVISOR_ESXI_PASSWORD='…'                    # 또는 --password-file, 둘 다 없으면 터미널에서 묻는다(인자로는 받지 않는다)
orbivisorctl import esxi-browse --host esx1.example.com --user root
# error: the ESXi certificate fingerprint is AB:CD:…; check it and rerun with --fingerprint AB:CD:…
orbivisorctl import esxi-browse --host esx1.example.com --user root --fingerprint AB:CD:…
# DATASTORE   VMX              NAME   GUEST      CPU  MEMORY  DISKS  LOCKED
# datastore1  web01/web01.vmx  web01  ubuntu-64  2    1.0GiB  1      false
orbivisorctl import esxi web01 --host esx1.example.com --user root --fingerprint AB:CD:… \
  --datastore datastore1 --vmx web01/web01.vmx
orbivisorctl import get web01                   # SOURCE: esxi://esx1.example.com/datastore1/web01/web01.vmx
orbivisorctl import run web01 --name web --pool local --net lan  # 디스크를 내려받아 볼륨으로 옮긴다
```

- **인증서 지문.** ESXi 인증서는 대개 자체 서명이라 시스템 CA로 검증하지 않고 SHA-256 지문을 고정한다. 지문 없이
  연결하면 orbivisord가 서버 인증서의 지문을 알려 준다(409 `untrusted_certificate`). ESXi 호스트에서 직접 얻은 지문
  (예: ESXi 셸의 `openssl x509 -in /etc/vmware/ssl/rui.crt -noout -fingerprint -sha256`)과 같은지 확인한 뒤
  `--fingerprint`로 다시 한다. 지문이 다르면 비밀번호를 보내기 전에 끊는다(409 `fingerprint_mismatch`). 사용자
  이름·비밀번호가 틀리면 400 `esxi_auth`, 연결할 수 없으면 502 `esxi_unreachable`, 지문 모양이 틀리면(SHA-256 16진 64자가
  아니면) 연결하기 전에 400이다.
- **찾기.** `esxi-browse`는 데이터스토어마다 맨 위 디렉터리의 첫 `.vmx`를 읽어(500개까지) 보인다. 읽지 못한 VM은 NAME
  자리에 이유가 나온다. `LOCKED`가 `true`면 VM 디렉터리에 잠금 파일(`.lck`로 끝나는 항목, NFS의 `.lck-…`)이나 켜진
  VM만 가지는 스왑 파일(`.vswp`)이 있다 — 켜져 있을 수 있으니 끈다(만들 때도 경고한다). 이 파일들로 짐작할 뿐이므로
  켜진 VM을 가져오지 않게 직접 확인한다. **일시 중단된 VM**(디렉터리에 `.vmss`)도 `LOCKED`가 `true`이고 만들 때 경고한다
  ("the VM is suspended; power it off in VMware before importing (its memory state is not imported)") — 메모리
  상태는 가져오지 않으므로 VMware에서 다시 켠 뒤 게스트를 정상 종료한다. 목록을 읽지 못한 데이터스토어·폴더는 오류 없이
  건너뛴다 — 보여야 할 VM이 없으면 orbivisord 로그를 본다. ESXi `/folder` 페이지의 모양은 문서와 화면을 보고 가짜 ESXi로
  흉내 내 시험했을 뿐 실제 ESXi에서는 시험하지 않았다.
- **씬 디스크와 여유.** `/folder`는 디스크를 통째로 주므로 씬 디스크도 **전체 크기로** 내려받는다. 실행 노드의 업로드
  디렉터리(`{data_dir}/uploads`)에 가장 큰 디스크 용량 + 1 GiB의 여유가 필요하고(아니면 507; 작업도 디스크마다 다시
  본다), 시간도 전체 크기만큼 걸린다. 디스크마다 `disk.raw`로 받아 볼륨으로 옮기고 지운다(풀에는 0이 아닌 부분만
  남는다). 받은 길이가 디스크립터와 다르면 실패한다. 내려받기는 취소할 수 없고, 실패하면 처음부터 다시 받는다. 전체
  시간 제한은 없어(응답·조각마다 60초만 기다린다) ESXi가 바이트를 아주 느리게 보내면 작업이 오래 붙잡힌다.
- **비밀번호는 받은 노드의 메모리에만.** 비밀번호는 클러스터 상태·작업·로그에 남지 않고 `import esxi`를 받은 노드의
  메모리에만 있다. 실행 작업도 그 노드에서 돌며(실행 요청은 어느 노드로 보내도 된다) 끝나거나 가져오기를 지우면 잊는다.
  그 노드의 **orbivisord를 다시 시작하면** 끝나지 않은 ESXi 가져오기는 `failed`("the ESXi credentials are no longer on
  this node (opld restarted or the request was interrupted); create the import again")가 된다 — 지우고 다시 만든다.
  그 노드가 꺼져 있을 때 `--force`로 지운 가져오기의 비밀번호는 그 orbivisord가 다시 시작할 때까지 메모리에 남는다(쓰이지는
  않는다). ESXi 비밀번호를 바꾸면 남은 가져오기는 옛 비밀번호를 쓰므로 지우고 다시 만든다.
- **vCenter.** `--host`에 vCenter 주소, `--datacenter`에 데이터센터 이름(ESXi 단독 호스트는 기본값 `ha-datacenter`)을 준다.
  vCenter의 `/folder` 페이지는 ESXi의 것과 같은 모양이라고 보고 만들었고 실제 vCenter에서는 아직 시험하지 않았다.
- **분산 스위치·NSX.** vCenter 분산 스위치(VDS)의 NIC는 원본 네트워크가 포트 그룹 이름으로, `.vmx`에 이름이 없으면(보통은
  없다) `dvs:{포트 그룹 id}`로 보이고, NSX 네트워크의 NIC는 `nsx:{id}`로 보인다. 둘 다 경고가 나오고, 실행 때
  `--net "dvs:dvportgroup-1001=lan"`처럼 매핑한다.
- **권한과 연결.** 가져오기 쓰기 권한(operator 이상)이 있으면 orbivisord 노드에서 아무 호스트:포트로 TLS 연결을 시도하게 할 수
  있다(지문을 믿기 전에도 인증서를 받으려고 연결한다). 관리자는 operator 권한을 그만큼 믿어야 한다(연결할 곳의 허용
  목록은 아직 없다).
- `ova`·`esxi`는 예약 이름이라 예약 전에 그 이름으로 만든 옛 가져오기는 이름이 아니라 id로 다룬다
  (`orbivisorctl import get <id>`).
- CD-ROM·플로피·USB·사운드는 경고로 보이고 가져오지 않는다.

- **제안.** 게스트 OS(`vmw:osType`)가 Windows(`win…`)면 디스크 `sata`·NIC `e1000e`(Windows가 드라이버를 갖고 있다),
  그 밖은 `virtio-blk`·`virtio`다. vCPU는 원본의 소켓당 코어로 나누고(나누어떨어지지 않으면 소켓 하나), 메모리는
  그대로(최소값보다 작으면 최소값), 펌웨어는 원본의 `efi`면 `uefi`, 아니면 `bios`, 머신은 `q35`, CPU 모델은 `host`다.
  첫 디스크로 켠다(디스크가 여러 컨트롤러에 걸쳐 있으면 첫 디스크가 부트 디스크인지 확인하라는 경고가 나온다). SATA
  디스크가 6개를 넘으면 `virtio-blk`를 제안한다(AHCI 포트 수, 실행 때 `--disk-bus sata`로 6개를 넘기면 400).
  CD-ROM·플로피·USB 같은 장치는 가져오지 않고 경고로 보인다. `import run`의 `--disk-bus`·`--nic-model`·`--firmware`·`--sockets`·`--cores`·`--memory`가
  제안을 바꾼다.
- **네트워크 매핑.** 원본 NIC의 네트워크마다 Orbivisor 네트워크를 정해야 한다(`--net "원본=Orbivisor"`, 원본 네트워크가
  하나면 `--net lan`만). 이름이 같은 Orbivisor 네트워크가 있으면 제안에 들어 있고, 실행 때 그 원본 네트워크를 주지
  않으면 제안대로 매핑한다. 매핑도 제안도 없거나 없는 네트워크면 400이다.
- **MAC과 원본 끄기.** 게스트의 고정 IP·라이선스가 MAC에 묶인 경우가 많아 원본 MAC을 그대로 쓴다. **VMware의 원본
  VM을 끈 뒤에** 가져온 VM을 켠다(같은 네트워크에 같은 MAC이 둘이면 안 된다). 새 MAC을 받으려면 `--new-macs`다.
  다른 Orbivisor VM이 같은 MAC을 쓰면 409 `mac_in_use`다(실행 작업도 디스크를 옮기기 전에 다시 본다).
- **Windows.** 처음에는 제안대로 `sata`·`e1000e`로 켠다. virtio로 바꾸려면 게스트에
  [virtio-win](https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/stable-virtio/) 드라이버를 먼저 넣고(VM에
  작은 `virtio-blk` 볼륨을 하나 더 붙여 켜면 Windows가 드라이버를 붙인다), VM을 끄고 웹의 VM 편집(또는 API
  `PUT /api/v1/vms/{name}`)으로 디스크 버스·NIC 모델을 바꾼다. 드라이버 없이 부트 디스크를 `virtio-blk`로 바꾸면 Windows가 켜지지 않는다
  (`INACCESSIBLE_BOOT_DEVICE`).
- **VMware Tools.** 게스트 안에서 지운다(Windows: 앱 및 기능, Linux: `open-vm-tools` 패키지). Linux 게스트는 virtio
  드라이버를 커널에 갖고 있지만, 네트워크 장치 이름이 바뀌어(`ens192` → `enp1s0` 등) 네트워크 설정을 고쳐야 할 수 있다.
- **UEFI 부트 항목.** UEFI 변수(NVRAM)는 옮기지 않는다. 대부분 OS 기본 경로(`\EFI\BOOT\BOOTX64.EFI` 등)로 켜지지만,
  켜지지 않으면 콘솔에서 펌웨어 메뉴(켤 때 Esc)의 Boot Manager로 OS 부트 로더를 고른다.
- **원본은 올린 노드에 남는다.** OVA는 접속한 노드의 `{data_dir}/uploads/imports/{가져오기 id}/source.ova`에 두고(올리기에
  파일 크기 + 1 GiB, 실행에 가장 큰 디스크 파일 + 1 GiB의 여유가 필요하다, 아니면 507; 실행 작업도 디스크를 꺼내기
  전마다 다시 보고 모자라면 실패한다), 실행도 그 노드에서 한다. 그래서
  풀은 그 노드에서 쓸 수 있어야 하고(409 `pool_not_on_node`), 그 노드가 꺼져 있으면 실행할 수 없다(409
  `node_offline`). 위트니스 노드에는 올릴 수 없다(400). 실행이 끝나면 원본을 지운다. 원본 노드가 클러스터에서 빠졌거나
  꺼진 채 돌아오지 않으면 `orbivisorctl import delete web01 --force`로 기록만 지운다(원본 파일은 그 노드에 남는다). ESXi
  가져오기도 `import esxi`를 받은 노드에서 실행한다.
- **볼륨.** 디스크마다 OVA에서 꺼내(`.mf`가 있으면 SHA-1·SHA-256·SHA-384·SHA-512를 확인한다; 모르는 알고리즘이거나
  `.mf`에 없는 디스크는 확인하지 않고 경고한다) 볼륨 `{VM 이름}-disk{i}`(풀의 기본 형식:
  dir·NFS는 qcow2, 블록 풀은 raw)로 옮긴다. 해시가 다르면 실행이 실패하고("checksum mismatch for …") 그때까지 만든
  볼륨을 지운다. 실행은 디스크 크기만큼 걸리므로 작업(Task) 시간 제한이 없고, `orbivisorctl import run`은 24시간까지 기다린다.
- **상태.** `ready`(실행할 수 있다; 실패한 실행의 이유는 `error`), `importing`(실행 중, 지울 수 없다 — 409
  `import_busy`), `done`(만든 VM이 `vm`에), `failed`(원본을 쓸 수 없다, 예: orbivisord가 다시 시작할 때 원본 파일이 없음 —
  지우고 다시 올린다). 실행 중에 orbivisord가 멈추면 다시 시작할 때 `ready`로 돌아간다(VM을 이미 만들었으면 `done`;
  그렇게 끝나지 못한 가져오기는 다시 실행하면 `done`이 되고 409 `import_done`이다).
  원본 노드가 클러스터에서 빠져 실행 작업이 실패로 끝나면 `importing`에 남지만, 끝나지 않은 작업이 없으면 다시
  실행하거나 지울 수 있다(노드가 없으면 `--force`). 웹의 지우기 단추는 `importing`에서도 누를 수 있고, 아직 실행 중이면
  서버가 `import_busy`로 거절한다.
- **아키텍처.** 가져온 VM은 x86 `q35`다. aarch64(macOS) 노드에도 가져올 수는 있지만 켜려면 x86_64 노드가 필요하다.
- 웹은 이전 › 이전·가져오기 화면에서 한다(목록, "OVA 올리기" — 진행률, 이름은 파일 이름에서; "ESXi에서 가져오기" —
  호스트·포트·사용자·비밀번호·데이터센터로 연결 → 처음 보는 인증서면 지문을 보이고 "이 지문을 믿고 계속" → VM 고르기
  (잠금 경고, 읽지 못한 VM은 고를 수 없음) → 가져오기 이름 → 만들기, 비밀번호는 브라우저에 저장하지 않는다; 항목 화면 —
  원본 요약·경고, 이름·풀·CPU·메모리·펌웨어·디스크 버스·NIC 모델·네트워크 매핑·MAC 유지, 실행과 진행, 만든 VM 링크,
  지우기). 강제 지우기는 `orbivisorctl`로 한다. API는 `POST /api/v1/vm-imports/ova/check?name=&size=`,
  `POST /api/v1/vm-imports/ova?name=`(본문 OVA, 201), `POST /api/v1/vm-imports/esxi/browse`(본문 연결
  `{"host", "port", "user", "password", "datacenter", "fingerprint"}`), `POST /api/v1/vm-imports/esxi`(`{"name", "connection",
  "datastore", "vmx"}`, 201), `GET /api/v1/vm-imports`, `GET`·`DELETE /api/v1/vm-imports/{name}`(`?force=true`),
  `POST /api/v1/vm-imports/{name}/run`(`{"name": …, "pool": …, "networks": {…}, …}`, 202 작업)이고, 읽기는 모든 사용자,
  올리기·ESXi 연결·실행·지우기는 operator 이상이다.
- **한계.** 실행 중인 VMware VM 옮기기, 증분 동기화, VMware 스냅샷 체인, VMware Tools 제거·virtio 드라이버 넣기(게스트에서
  한다), OVA 서명(`.cert`, 확인하지 않고 경고), 압축·분할 디스크, 여러 VM이 든 OVA, VM 일괄 가져오기, VDDK·NFC, 내려받기
  이어 받기·취소·전체 시간 제한은 없다. ESXi에서는 디스크립터가 따로 없는 VMDK·여러 extent·RDM을 받지 않는다.
- **남을 수 있는 것.** 실행이 볼륨을 다 만든 뒤 VM을 만들기 전에 orbivisord가 죽으면 `{VM 이름}-disk{i}` 볼륨이 남는다(복제·복원과
  같다) — `orbivisorctl volume delete`로 지운다.

### vCenter 일괄 이전과 따뜻한 이전

계획 72. 저장한 vCenter·ESXi **원본 연결**(`vmware-source`)의 인벤토리에서 VM을 여러 대(한 계획에 200대까지) 고르고, 매핑 규칙
한 번(네트워크·데이터스토어 → 풀·폴더·노드·장치 종류·MAC)으로 **이전 계획**(`vmware-migration`)을 만든다. 계획의 VM마다
항목(`vmware-vm`)이 생기고, 리더의 스케줄러가 한도를 지키며 VM마다 이어 가는 Task로 옮긴다. 원본 VM은 **어떤 경우에도 지우지
않는다** — 원본에 하는 일은 우리 스냅샷 만들기·지우기, CBT 켜기·끄기, 전환 때 끄기와 보호 설정뿐이다.

- **차가운 이전(`--cold`)**: 꺼진 VM의 디스크를 한 번 통째로 복사한다(켜진 VM은 미리 확인이 막는다). 전환은 VM 만들기·켜기만이다.
- **따뜻한 이전(`--warm`)**: 원본이 **켜진 채** 우리 스냅샷 위에서 전체 복사하고, 그 뒤 주기(`--sync-every`, 기본 60분)마다
  CBT(`QueryChangedDiskAreas`)가 알려 준 바뀐 블록만 다시 옮긴다. 회차마다 "새 스냅샷 만들기 → 앞 스냅샷 지우기(합치기)"를 해서
  기반 flat 파일이 늘 지난 회차의 모습이 되고, 바뀐 구역을 그 파일에서 범위 읽기로 읽는다(VDDK가 필요 없다). **전환** 때만 원본을
  끄고(게스트 종료 또는 전원 끄기) 마지막 델타를 옮긴 뒤 VM을 만들어 켠다 — 내리는 시간은 마지막 델타 크기 ÷ 잰 속도다.

```bash
# 1. 원본 연결(admin). 지문 없이 주면 서버 인증서 지문을 알려 준다(비밀번호는 보내지 않는다).
export ORBIVISOR_VMWARE_PASSWORD='…'                          # 또는 --password-file, 둘 다 없으면 터미널에서 묻는다
orbivisorctl vmware source add vc1 --host vcenter.example.com --user migr@vsphere.local
# error: … fingerprint AB:CD:…; check it and rerun with --fingerprint AB:CD:…
orbivisorctl vmware source add vc1 --host vcenter.example.com --user migr@vsphere.local --fingerprint AB:CD:…
# vmware-source vc1 added (vcenter 8.0.2)
orbivisorctl vmware source browse vc1 --path DC1/vm/Prod  # PATH NAME POWER OS CPU MEMORY DISKS SNAPSHOTS CBT

# 2. 계획(초안) → VM마다 미리 확인 → 시작
orbivisorctl vmware migration create wave1 --source vc1 --warm \
  --vm DC1/vm/Prod/web01 --vm DC1/vm/Prod/db01 \
  --net "VM Network=lan" --net dvpg-web=web --datastore ds1=fast --pool slow \
  --folders mirror --folder /prod --sync-every 30m
orbivisorctl vmware migration preflight wave1            # VM LEVEL PROBLEMS — 막힌 VM이 있으면 끝 코드 1
orbivisorctl vmware migration start wave1                # 막힌 VM은 failed로 남고 나머지가 시작한다
orbivisorctl vmware migration get wave1                  # VM STATE ROUND COPIED LAST-DELTA ESTIMATE NEXT-SYNC

# 3. 전환(점검 창에) → 확인 → 마무리 또는 되돌리기
orbivisorctl vmware vm cutover wave1-web01 --wait        # vmware-vm wave1-web01 is done (downtime 252s)
orbivisorctl vmware vm finalize wave1-web01 --wait       # 우리 스냅샷·CBT를 치운다(되돌릴 수 없게 됨)
orbivisorctl vmware vm revert wave1-db01 --confirm db01 --wait   # 대상 VM을 끄고 원본을 다시 켠다
```

- **상태.** 항목은 `draft`(시작 전) → `pending` → `copying`(전체 복사) → `syncing`(따뜻한 — 델타 회차를 돈다) 또는 `ready`(차가운 —
  복사 끝) → `cutting-over`(걸음 `preparing`·`stopping-source`·`final-sync`·`creating-vm`·`starting-vm`) → `done` → `finalized`나
  `reverted`. 실패는 `failed`(이유는 `error`, `vmware vm retry`가 체크포인트부터 다시 한다), 전환 중 실패해 원본을 되살렸으면
  `rolled-back`(다시 전환할 수 있다), 취소는 `cancelled`(우리 스냅샷·CBT·대상 볼륨을 치운다). **계획을 취소해도 전환한(`done`)
  VM과 전환 중인 VM은 건드리지 않는다** — 대상 VM은 돌고 원본은 꺼진 채 남아 `finalize`나 `revert`로 끝낸다(전환 중이던 VM이
  되돌려지면 그때 치운다). 취소 정리가 세 번 실패하면 스케줄러가 멈추고(동기화 실패 수와 따로 센다) `vmware vm cancel`이 다시
  한다. 다른 노드의 로컬 풀에 있는 대상 볼륨은 그 노드가 다시 시작할 때 지운다(기록을 남긴다). 회차·전체 복사·전환은 끊기거나
  orbivisord가 다시 떠도 Raft에 적힌 체크포인트·걸음부터 잇는다. 리더가 바뀌어도 새 리더의 스케줄러가 다음 틱(15초)에 잇는다.
- **한도.** 계획의 `--parallel`(동시 동기화·전환, 기본 4), `--per-host`(ESXi 호스트마다 2), `--per-node`(대상 노드마다 2)와
  대역(`limits.bandwidth_mib_s`, API·웹)을 지킨다. 델타·전환이 새 전체 복사보다 먼저 돈다. 사용자 스냅샷이 있는 VM은 따뜻한
  이전에서 그 회차를 건너뛰고 경고한다(스냅샷을 지우면 다음 주기에 잇는다). 회차는 읽기 직전에 스냅샷 나무를 다시 봐서, 검사 뒤에
  생긴 스냅샷이 있어도 건너뛴다(전환의 마지막 델타면 되돌린다 — 놓친 쓰기로 `done`이 되지 않게). 이미 내용이 있는 대상에 전체로
  다시 복사하면(CBT 초기화·디스크 늘림·`full`) 원본에서 쓰이지 않은 곳을 0으로 쓴다. 14일(`stop_after_days`) 동안 전환하지 않으면 원본에
  스냅샷이 오래 남지 않게 동기화를 멈춘다(`retry`가 다시 시작).
- **미리 확인.** VM마다 계획 71의 만들기 검사(대상 폴더 권한 먼저, 할당량·풀 공간·네트워크·노드 — 숨은 풀·네트워크는 새지
  않는다)와 VMware 쪽 표(`vmware_snapshots`·`vmware_ft`·`vmware_template`·`vmware_rdm`·`vmware_independent_disk`·`vmware_multi_writer`·
  `vmware_needs_vddk`(vSAN·vVols)·`vmware_powered_on`(차가운)·`vmware_no_tools`(따뜻한 + 게스트 종료, 경고)·`vmware_restricted`(무료
  ESXi) …)를 칸(`source`·`disks.N`·`nics.N`·`guest` …)과 함께 준다. 매핑되지 않은 네트워크는 막힘이다(`network_unmapped`).
- **multi-writer 디스크(계획 121).** 차가운 이전에서 같은 계획의 VM들이 함께 쓰는 vmdk는 [공유 볼륨](storage.md#공유-디스크여러-vm이-함께-쓰기)
  하나(raw)가 된다: 끝나지 않은 같은 디스크 항목 가운데 이름이 앞인 항목이 복사하고, 나머지는 복사하지 않고 그 볼륨이 준비되면 붙인다
  (먼저 전환하면 "shared disk … is not copied yet"로 멈추고 원본은 그대로 — 다시 전환). 대상 풀이 공유 풀이 아니면
  `vmware_multi_writer_pool`, 계획 밖 VM도 쓰면 `vmware_multi_writer_outside`, 따뜻한 이전은 그대로 `vmware_multi_writer`로 막는다.
  정리는 다른 VM이 붙인 공유 볼륨을 지우지 않는다.

**전환 점검표.**

1. 계획 상세의 "예상 내릴 시간"(마지막 델타 ÷ 잰 속도)을 본다. `cutover.max_final_delta_gib`를 주면 끄기 직전 델타가 그보다 클 때
   원본을 끄지 않고 멈춘다(`final_delta_too_large`).
2. 게스트 맞추기를 **원본에서 미리** 한다(아래) — 다음 델타가 그 바뀐 파일을 옮긴다.
3. 전환: 원본 보호(`protect_source`, 기본 켬)면 원본 NIC의 "켤 때 연결"을 끄고 설명에 "Migrated to Orbivisor VM …"을 붙인 뒤, 켜진
   채 델타 한 번 → 게스트 종료(VMware Tools, `shutdown_timeout_s` 기본 600초 — 넘기면 원본은 켜진 채 멈춤; 그 뒤 최대 120초 더
   지켜보다 느린 게스트가 꺼지면 다시 켠다. 그 뒤에 꺼지면 6시간 안의 다음 동기화(5분 안에 당겨짐)가 다시 켜고 기록·감사에 남긴다)
   또는 전원 끄기 → 마지막
   델타 → VM 만들기(원본 MAC 그대로, `--new-macs`면 새 MAC) → 켜기(`--no-start`면 꺼진 채). 걸음마다 Raft에 먼저 적는다.
4. **자동 되돌림**: `final-sync` 뒤 어느 걸음에서든 실패하면 대상 VM을 지우고(볼륨은 남김) NIC·설명을 되돌린 뒤 원본을 다시 켠다 →
   `rolled-back`(이유는 `error`). 되돌림까지 실패하면 `failed`와 손으로 할 일("stop and delete Orbivisor VM …, then turn "Connect At
   Power On" back on …, then power on … in vCenter")을 남기고, `retry`가 되돌림을 다시 한다(전환과 같은 권한, 겹친 다시 하기는
   409 `migration_busy`). 할당량·용량을 넘으면 VM 만들기에서 막혀 같은 되돌림을 한다. 대상 VM을 **켠 뒤**(`starting-vm`) 되돌린
   따뜻한 이전은 그 게스트가 대상 디스크에 썼을 수 있어 대상 내용을 버리고 `copying`(처음부터 전체 복사)으로 돌아간다. 이 자동
   되돌림은 전환 Task가 처음 켜다 `running`을 보기 전에 실패했을 때만이다: 대상 VM이 켜졌거나 켜졌을 수 있으면(orbivisord가 다시 떠
   `starting-vm`부터 잇는 등) 절대 자동으로 되돌리지 않고 — 이때는 vCenter에 연결하지도 않는다 — 켜지 못해도 `done`에 오류를 남기고
   VM·디스크를 둔다. 그 뒤 돌아갈 길은 `revert`뿐이다.
5. 새 VM이 잘 돌면 `finalize`(우리 스냅샷·우리가 켠 CBT를 지움, 원본 보호는 남김 — 실패하면 `done`에 오류를 남기고 다시
   마무리한다). 안 되면 `revert --confirm <Orbivisor VM 이름>`:
   대상 VM을 끄고(지우지 않음) NIC·설명을 되돌리고 원본을 켠다 → `reverted`. **전환 뒤 대상 VM에서 쓴 데이터는 원본으로 가지
   않는다.** 내린 시간은 항목 `downtime_s`·기록 "cut over; downtime 4m12s"·감사 로그에 남는다.
6. **예약 전환**: `--cutover-at 2026-12-01T02:00:00Z`면 그 시각이 지난 뒤 스케줄러가 `ready`·`syncing`(회차 ≥ 1) 항목을 같은 한도
   안에서 한 번씩 전환한다(실패해 되돌린 항목을 다시 끄지 않는다).

**게스트 맞추기.** Orbivisor는 게스트 안에서 명령을 돌리지 않는다(virt-v2v도 없다).

- **RHEL·Rocky·CentOS**: initramfs에 virtio 드라이버가 없을 수 있다(미리 확인 `guest_initramfs`). 원본에서
  `dracut -f --add-drivers 'virtio_blk virtio_net virtio_pci'`(또는 `--no-hostonly`)를 돌린 뒤 다음 회차를 기다린다.
- **Windows**: 제안은 SATA·e1000e다(드라이버가 있음). `--driver-iso virtio-win`을 주면 그 ISO 볼륨을 CD로 붙여 만든다 — 켠 뒤
  드라이버를 넣고 virtio로 바꾼다([위](#vmware에서-가져오기)의 Windows 항목). pvscsi·vmxnet3 흉내 장치는 없다.
- **네트워크**: NIC 이름이 바뀔 수 있다(`ens192` → `enp1s0`, 미리 확인 `guest_nic_renamed`). MAC은 그대로라 DHCP 예약은 산다.
  `reserve_ips`(웹 "Reserve guest IPs")면 SDN 네트워크의 NIC마다 VMware Tools가 알린 IP를 IPAM에 예약한다(그새 쓰였으면 다른
  주소와 경고).
- VMware Tools는 켠 뒤 게스트에서 지운다.

**원본 안전.** 원본 VM·디스크·사용자 스냅샷을 지우거나 바꾸는 호출은 없다. 우리 스냅샷 이름은 `orbivisor-migration-…`이고 Raft에
적힌 moref만 지운다. 전환 뒤 원본은 꺼진 채 "켤 때 연결"이 꺼져 있어 누가 켜도 같은 MAC·IP가 둘이 되지 않는다. 회차마다 원본
데이터스토어에 델타 크기만큼 합치기 I/O가 생긴다(VMware 백업 작업과 겹치면 그 회차를 건너뛴다).

**디스크 읽는 길.** 기본은 데이터스토어 `/folder` 범위 읽기다. vCenter면 VM이 있는 ESXi 호스트에 호스트 티켓
(`AcquireGenericServiceTicket`)으로 바로 붙고(호스트 인증서는 vCenter가 알려 준 것으로 고정), 안 되면 vCenter `/folder`로 내려간다.
vSAN·vVols 데이터스토어는 `/folder`로 읽을 수 없어 **VDDK** 길이 필요하다(`vmware source add … --vddk [--vddk-libdir DIR]`).
VDDK는 VMware 독점 라이브러리라 Orbivisor가 넣지 않는다: 운영자가 노드마다 `nbdkit`과 `nbdkit-vddk-plugin`(배포판 꾸러미)을 깔고
Broadcom 사이트에서 받은 VDDK를 `/opt/vmware-vix-disklib-distrib`에 풀어 노드 설정에 적는다.

```toml
# /etc/orbivisor/orbivisord.toml
[vmware]
nbdkit = "/usr/sbin/nbdkit"
vddk_libdir = "/opt/vmware-vix-disklib-distrib"   # 원본의 --vddk-libdir가 먼저
```

**실제 vCenter에서 손으로 확인하기.** 실험실에 vCenter·ESXi가 없어 아래는 가짜 vSphere(의미)와 govmomi vcsim(SOAP 꼴)으로만
시험했다. 처음 쓰는 vSphere에서는 버려도 되는 작은 Linux VM(디스크 둘, Tools 켜짐)으로 먼저 본다:

1. `vmware source add`·`check`·`browse` — 종류·판, 폴더·클러스터·호스트·분산 포트 그룹 이름이 vSphere Client와 같은지.
2. 따뜻한 계획(`--sync-every 5m`)을 시작하고 vSphere Client의 그 VM "Snapshots"에 `orbivisor-migration-…` 하나만 보이는지, 회차마다
   바뀌고 합치기가 끝나는지(Tasks 창), 게스트에서 파일을 쓴 뒤 다음 회차의 `LAST-DELTA`가 작게 늘어나는지.
3. 전환 → 원본이 꺼지고 NIC "Connect At Power On"이 꺼지고 설명이 붙었는지, 새 VM이 켜지는지(게스트 부팅), 쓴 파일이 있는지.
4. `revert` → 원본이 연결된 채 다시 켜지는지. 다시 전환 → `finalize` → 원본에 우리 스냅샷이 없고 CBT가 꺼졌는지(우리가 켰을 때).
5. 무료 ESXi는 API가 읽기 전용이라 차가운 이전만 된다(`vmware_restricted`) — 그 거절 문구를 확인한다.

호스트 티켓 한 번 쓰기, 켜진 VM 기반 flat의 `/folder` 범위 읽기, 합치기 시간, vSAN·VDDK 처리량은 이 손 확인이 처음 보는 것이다.

**웹.** 이전 › 이전·가져오기(계획 80 — 합친 목록과 새 이전 작성기의 VMware 원본, 가져오기는 계획 29·30) · **VMware 이전**(계획 목록·상세 — VM별 상태 칩·회차·복사
막대·마지막 델타·예상/실제 내릴 시간·다음 동기화, 고른 VM 일괄 전환·취소, 서랍의 디스크별 진행·기록·되돌리기·마무리·다시 하기 — 같은 항목의 화면 안 탭
**VMware 원본**(연결·지문 확인·다시 확인)과 함께) · **내보내기**. 새 계획은 작성기다(만들기 개편 CX-10): [원본 연결](없으면 창 안
"새 연결") · [VM](인벤토리 나무 "VM과 폴더" | "호스트와 클러스터", 찾기·전원 거르기, 이미 다른 계획에 든 VM은 고를 수 없음) · [네트워크]·[데이터스토어]
(고른 VM이 쓰는 것만) · [대상 기본값] · [계획 이름](자동) · [방식·일정] · [확인]. 필수가 다 차면 rail의 서버 확인이 초안 계획을 만들고 미리
확인한다(VM마다 칩, "이전 시작"은 막힌 VM을 빼고 시작).

**권한.** 원본 보기 `cluster.read`, 원본 만들기·바꾸기·지우기 `cluster.admin`(비밀번호는 Raft에만 — API·watch·감사·로그·`Debug`에
없다; 호스트·포트·사용자를 바꾸면 비밀번호도 다시 줘야 한다, 아니면 400 `password_required`). 계획·항목 보기 루트 `system.read`,
만들기·시작·멈춤·취소·다시 하기 루트 `vm.create`, 전환·되돌리기·마무리와 원본 전원을 다루는 다시 하기·취소(전환 중이거나 되돌림이
실패한 VM)는 **대상 폴더의** `vm.create` + `vm.power`. 기능 `vmware-migrate`가 없는 노드가 있으면 409 `cluster_upgrading`.

**한계.** 실제 vCenter·ESXi·VDDK에서 시험하지 않았다(위 손 확인). 사용자 스냅샷·독립 디스크·RDM·FT·멀티라이터 디스크 VM은
따뜻한 이전을 받지 않는다(차가운 이전은 꺼진 VM의 일부만). 게스트를 고치지 않고, 실제 게스트 부팅은 실험실에서 확인하지 못했다
(aarch64 TCG, VMware 게스트 없음 — 시험은 바이트 같음만). 시험 부팅, 앱 그룹 전환·전환 훅, 원본 포트 그룹 바꾸기, 태그·리소스 풀·
DRS 규칙 옮기기는 없다. 속도는 가짜 vSphere 루프백 수치(디버그 빌드 전체 복사 107 MiB/s)뿐이다.

## 클러스터 상태 백업

VM 백업과 따로, 클러스터 설정 전체(VM 정의·네트워크·사용자·CA·백업 키 — Raft 상태)를 다른 저장소에 암호화해 떠 둔다(계획 143).
투표 멤버를 모두 잃어도 이 파일과 **복구 키**만 있으면 빈 노드 하나에서 클러스터를 되살린다([패치와 업그레이드 › 상태 백업에서 클러스터
되살리기](patching.md#상태-백업에서-클러스터-되살리기)).

```bash
orbivisorctl state-backup set --store offsite --at 02:30 --keep 14   # 백업 저장소·시각(UTC)·남길 수(1–365), --day mon 여러 번이면 그 요일만
orbivisorctl state-backup key        # 봉인 키를 만들거나 돌린다 — 복구 키를 한 번만 찍는다. 클러스터 밖에 둔다
orbivisorctl state-backup run        # 지금 백업(Task를 기다린다)
orbivisorctl state-backup list       # 저장소의 파일(로그 위치가 큰 것부터): 시각·크기·로그 위치·판
orbivisorctl state-backup download 20261222T023000Z.osb -O /safe/place/20261222T023000Z.osb   # 암호화된 그대로(0600)
orbivisorctl state-backup get        # 설정과 지난 결과(키는 지문만)
```

- **무엇을.** 리더의 Raft 스냅숏(한 시점의 일관된 상태)을 머리(형식 판·클러스터 id·스키마 판·로그 위치·orbivisord 판·SHA-256)와 함께
  저장소의 `state/<클러스터 id>/<시각>.osb`에 쓴다(같은 초의 이름이 있으면 `<시각>-1.osb` … — 덮어쓰지 않는다). redb 파일이 아니므로 redb 판과 무관하다. 노드마다 따로인 `metering.redb`(사용량 장부)는
  담지 않는다.
- **어디에.** 있는 [백업 저장소](#백업-저장소중복-제거암호화s3)(풀 또는 S3) 가운데 하나. 클러스터 안 풀은 클러스터와 함께 잃을 수 있으므로
  **클러스터 밖 NFS·S3를 권한다**.
- **암호화.** 상태 백업 전용 키(저장소 마스터 키가 아니다 — 그 키는 상태 안에 있다)로 AES-GCM, 머리는 연관 데이터라 바꾸면 풀리지 않는다.
  키는 Raft에 있어 정해진 시각에 혼자 돈다. 키를 돌리면 새 복구 키가 나오고 옛 파일은 옛 복구 키로만 풀린다.
  [저장된 비밀 잠그기](cluster.md#저장된-비밀-잠그기)를 켰으면 그 키도 암호화된 본문에 담는다(`restore-state`가 되살린다). 내장 키 공급자의 KEK는 담지 않는다.
- **언제.** 리더가 정한 시각(기본 매일 02:30 UTC)에 Task `state.backup`으로 돌고, 남길 수를 넘는 오래된 파일을 지운다 — 차례는
  이름(쓴 노드의 시계)이 아니라 머리의 로그 위치다. 머리를 읽지 못하는 파일은 세지도 지우지도 않는다. 복구 보류 동안은 돌지 않는다.
  클러스터 업그레이드 사전 점검은 24시간 안에 성공한 상태 백업이 없으면 `state_backup` 주의를 낸다.
- **웹·API.** 설정 › 클러스터 상태 백업(저장소·일정·남길 수·지난 결과·파일 내려받기·지금 백업·복구 키 다시 만들기 — 복구 키 창은 "보관했습니다"를
  고르기 전에 닫히지 않는다). API `GET|PUT /api/v1/cluster/state-backup`, `POST …/state-backup/key`, `POST …/state-backup/run`,
  `GET …/state-backup/files`, `GET …/state-backup/files/{name}` — 모두 `cluster.admin`, 설정·키·실행·내려받기는 감사 기록.
- **어느 노드에서나.** 저장소가 한 노드의 로컬(공유가 아닌) 백업 풀에 있어도 파일 목록·내려받기는 어느 노드의 화면·API에서나 된다 — 그
  노드에 노드 사이 연결로 묻는다(그 노드가 꺼졌으면 503 `node_unreachable`, 노드 이름을 알린다).
