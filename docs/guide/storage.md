# 스토리지

NFS, LVM-thin, ZFS, Ceph 자동 구성과 RBD, 공유 LVM(iSCSI). 처음 보는 사람은 [README](../../README.md)의 빠른 시작부터.
볼륨 암호화(LUKS — 모든 풀 종류, `volume create --encrypt`, 블록 풀로의 복사도 암호화된 채)는 [디스크 암호화](encryption.md)에 있다.

- [스토리지 풀과 NFS](#스토리지-풀과-nfs)
- [디스크 옮기기](#디스크-옮기기)
- [공유 디스크(여러 VM이 함께 쓰기)](#공유-디스크여러-vm이-함께-쓰기)
- [지울 때 데이터 지우기](#지울-때-데이터-지우기)
- [LVM-thin 풀](#lvm-thin-풀)
- [ZFS 풀](#zfs-풀)
- [Ceph 자동 구성](#ceph-자동-구성)
- [Ceph RBD 풀](#ceph-rbd-풀)
- [CephFS](#cephfs계획-194-기능-ceph-fs)
- [VM 공유 폴더](#vm-공유-폴더계획-194-기능-shared-folders)
- [S3 버킷](#s3-버킷계획-195-기능-ceph-s3s3-buckets)
- [공유 LVM(iSCSI·NVMe/TCP) 풀](#공유-lvmiscsinvmetcp-풀)

## 스토리지 풀과 NFS

**어떤 종류를 고를까(계획 116).** 웹 **스토리지 풀 › 종류 안내** 보기(`/storage-pools?tab=guide`)가 세 질문 — 노드 수, 공유 저장
장치(없음·NAS·SAN), HA 필요 — 으로 종류를 권하고(NAS → NFS, SAN → 공유 LVM, 노드 하나·HA 없음 → LVM-thin·ZFS·디렉터리, 공유 장치 없이
HA면 노드 3대부터 Ceph RBD, 2대면 공유 장치가 필요), 종류마다 그림(노드 둘과 디스크가 놓이는 곳)을 단 비교 표(모든 노드가 봄 · HA와
디스크 복사 없는 옮기기 · 스냅샷 · 디스크 형식 · 필요한 것)를 보인다. 같은 그림이 풀 만들기 첫 단계의 종류 카드와 풀 상세 머리에도 있다.

| 종류 | 모든 노드가 봄 | HA·디스크 복사 없이 옮기기 | 스냅샷 | 형식 | 필요한 것 |
|---|---|---|---|---|---|
| 디렉터리 | 공유 마운트로 표시했을 때 | 공유 마운트일 때 | 예 | qcow2 | 노드의 디렉터리 |
| NFS | 예 | 예 | 예 | qcow2 | NFS 서버 |
| LVM-thin | 아니오 | 아니오 | 예 | raw | 노드마다 VG·thin pool |
| ZFS | 아니오 | 아니오 | 예 | raw(zvol) | 노드마다 zpool |
| Ceph RBD | 예 | 예 | 예 | raw | Ceph(노드 3대부터 자동 구성) |
| CephFS | 예 | 예 | 예 | qcow2 | Ceph와 메타데이터 서버(MDS) |
| 공유 LVM | 예 | 예 | qcow2 디스크만 | qcow2·raw | iSCSI SAN LUN |

**OS 이미지.** VM마다 복사해 쓰는 OS 이미지는 볼륨 화면이 아니라 이미지 화면에서 올린다([이미지 라이브러리](vms.md#이미지-라이브러리)) —
이미지는 레이블 `orbivisor.io/role=image`를 단 보통 볼륨이고, 볼륨 화면의 올리기는 "데이터 디스크 업로드"다.

파일 풀은 세 종류다. **디렉터리 풀**(`--path`)은 노드의 디렉터리이고, **NFS 풀**(`--nfs`)은 NFS 서버의 내보내기를, **CephFS 풀**(`--cephfs`)은
Ceph의 파일 시스템을 orbivisord가 노드마다 마운트한 것이다(CephFS의 다른 점은 [아래](#cephfs계획-194-기능-ceph-fs)). 어느 쪽이든 볼륨은 그 안의 qcow2·raw 파일이다. 볼륨이 블록 장치인
**LVM-thin 풀**(`--lvm-thin`)과 **ZFS 풀**(`--zfs`)은 [아래](#lvm-thin-풀)에, 볼륨이 Ceph RBD 이미지인
**Ceph RBD 풀**(`--rbd`)은 [그 뒤](#ceph-rbd-풀)에, 볼륨이 공유 LUN 위의 LV인 **공유 LVM 풀**(`--lvm-shared`)은
[마지막](#공유-lvmiscsinvmetcp-풀)에 있다.
Ceph 클러스터부터 Orbivisor가 노드에 세우는 길은 [Ceph 자동 구성](#ceph-자동-구성)이다.

```bash
sudo apt install nfs-common                          # 노드마다 NFS 클라이언트(mount.nfs)
orbivisorctl pool create nas --nfs nas.lan:/srv/vm   # IPv6 서버는 --nfs '[fd00::5]:/srv/vm'
orbivisorctl pool create nas2 --nfs 10.0.0.5:/srv/vm --nfs-options hard,timeo=600  # mount -o nosuid,nodev,noexec,retry=0 뒤에 붙는다
orbivisorctl pool create shared --path /mnt/vm --shared  # Orbivisor 밖에서 마운트한 공유 디렉터리(모든 노드가 같은 파일을 본다)
orbivisorctl pool set local --shared                 # 디렉터리 풀을 공유로(--no-shared는 노드 로컬로)
orbivisorctl pool list                               # NAME KIND LOCATION NODES READY(준비된 노드/쓸 수 있는 노드)
orbivisorctl pool get nas                            # 노드별 준비·용량·오류(-o json: 풀 리소스 그대로)
                                                     # 꺼진 노드는 node offline, 목록의 없는 노드는 node not found
```

- **NFS는 Linux 노드에서 root인 orbivisord만** 마운트한다. 내보내기는 orbivisord(root)가 쓸 수 있어야 한다(예: `no_root_squash`).
  macOS 노드는 NFS 풀을 마운트하지 않고 "nfs pools are not supported on macOS"로 알린다. 옵션을 주지 않으면 NFS
  4.1로 마운트하고, 서버가 4.1을 모르면(NFSv3만 하는 서버) 서버와 정한 버전을 쓴다. **`vers=4.2`는 VM 디스크를 두는 풀에 쓰지 않는다**: 4.2의 공간 예약·반납 명령은
  권한을 내린 QEMU의 사용자로 서버에 가서 거절되고, 게스트가 디스크 쓰기 오류를 본다. 이미 4.2로 마운트된 노드는 재부팅하거나 풀을 다시 마운트한 뒤 바뀐다
  (`findmnt -t nfs4`의 `vers=`로 본다).
- **마운트 옵션.** orbivisord는 늘 `nosuid,nodev,noexec,retry=0`을 붙이고 `--nfs-options`를 그 뒤에 붙인다(`retry=0`은
  시간 제한으로 `mount`를 끝낸 뒤 mount.nfs가 계속 다시 시도하지 않게 한다. 다시 시도는 orbivisord가 한다). 마운트의 성격을 바꾸는
  옵션(`bind`, `rbind`, `remount`, `move`, `suid`, `dev`, `exec`, `helper`, `bg`, `x-*`·`X-mount.*`)은 **400**으로 받지 않는다.
- **마운트 위치.** `{data_dir}/pools/{풀 id}`. orbivisord가 내려가도 마운트는 그대로 두고, 다시 올라오면 그대로 쓴다.
  풀을 지우면(볼륨이 남아 있으면 지금처럼 409) 각 노드가 언마운트하고 마운트 지점을 지운다. 그 풀의 디스크를 쓰는
  VM이 그 노드에서 돌고 있으면 VM이 멈출 때까지 미룬다(`umount -f`는 쓰지 않는다). 풀을 쓸 노드는 만들 때 `--node`로
  정한다(생략하면 모든 노드).
- **주의: `{data_dir}`를 통째로 지우지 않는다.** 마운트된 NFS 풀이 있는 채로 `rm -rf /var/lib/orbivisor`를 하면 마운트를
  따라 들어가 NFS 내보내기의 볼륨 파일까지 지운다. 노드를 클러스터에서 빼거나 Orbivisor를 지워도 `{data_dir}/pools` 아래의
  NFS 마운트는 그대로 남는다. 먼저 orbivisord를 멈추고 `{data_dir}/pools` 아래를 `umount`한 뒤 지운다.
- **NFS 풀은 늘 공유 풀이다.** API에서 `shared`를 적지 않으면 `true`가 되고, `false`면 **400** `invalid_request`다.
  orbivisord 밖에서(fstab 등) 마운트한 공유 디렉터리는 디렉터리 풀을 공유로 만든다: `orbivisorctl pool create --path ... --shared`
  (API `"shared": true`, 웹은 "공유 스토리지" 체크). `--shared`는 `--nfs`와 함께 쓰지 않는다.
- **공유 여부 바꾸기.** 디렉터리 풀만 `orbivisorctl pool set POOL --shared|--no-shared`(관리자)로 바꾼다(API
  `PATCH /api/v1/storage-pools/{key}` `{"shared": bool}`, `If-Match` 선택. 웹은 풀 상세 서랍 `?pool=<이름>`의 설정 탭
  "공유 스토리지" 스위치와 확인 대화상자 — 계획 85-5부터 목록 줄에는 스위치가 없다). 다른 풀은 같은 값이어도 **400** `invalid_request`다(NFS·RBD·공유 LVM은 늘 공유, LVM-thin·ZFS는
  늘 로컬). 같은 값이면 바꾸지 않고 200이다. 로컬 → 공유는 언제나 된다(그 경로가 풀의 모든 노드에서 같은 공유 파일
  시스템인지는 관리자가 보증한다). 공유 → 로컬은 그 풀의 볼륨을 쓰는 VM이 볼륨을 만든 노드가 아닌 노드에 있거나
  마이그레이션 중이면 **409** `pool_in_use`(VM 이름)다. VM을 볼륨의 노드로 되돌린 뒤 다시 한다. 로컬이 되면 볼륨은
  만든 노드에 있는 것으로 돌아간다.
- **백업 풀과 잠금 정책.** dir·NFS 풀의 `--backups`는 백업을 둘 수 있게 하고([백업과 복원](backup.md#백업과-복원)), 백업 풀의
  `--backup-lock-days N`(계획 78, `pool create`·`pool set`, API `backup_lock_days`, 웹 풀 서랍 설정 탭의 "잠금 정책")은 그 풀의 백업을 만든 뒤
  N일 동안 누구도 지우지 못하게 한다 — 늘리기만 된다(409 `lock_policy_decrease`). 켜거나 늘리기는 루트 `backup.lock`(admin)만 되고
  CLI `pool set`은 `--confirm <풀 이름>`이 있어야 한다. [랜섬웨어 대비](backup.md#잠금-정책저장소백업-풀).
- **노드별 풀 상태.** 노드는 자기가 쓸 수 있는 풀마다 준비 여부·용량·오류를 노드 상태(`status.pools`)에 알린다.
  15초마다(`[pools] refresh_secs`), 그리고 풀을 만들거나 지우면 곧바로 확인한다. 디렉터리 풀은 디렉터리가 있고
  쓸 수 있어야(작은 파일을 만들고 지워 본다) 준비된다. NFS 풀은 마운트(30초 제한)와 쓰기 확인(10초 제한)이 되어야
  준비되고, 실패하면 `mount`의 오류나 "nfs server not responding"을 남긴다. 마운트는 풀마다 따로 돌아(진행 중이면
  "mount in progress") 멈춘 NFS 서버 하나가 다른 풀의 상태를 늦추지 않고, 실패한 마운트는 15초부터 두 배씩(최대 5분)
  기다렸다가 다시 시도한다. 상태에는 어느 풀의 것인지(`pool_id`)가 함께 적혀, 같은 이름으로 다시 만든 풀에 옛 상태를
  쓰지 않는다. orbivisord를 다시 시작해도 적힌 풀 상태는 지우지 않는다. 웹의 스토리지 풀 화면과 노드 목록에서도 보인다
  (꺼진 노드는 "오프라인", 용량은 온라인이고 준비된 노드의 값).
- **배치 규칙.** 자동 배치는 VM의 디스크 풀을 쓸 수 있는 노드만 고른다. NFS 풀은 준비됐다고 알린 노드여야 하고,
  디렉터리 풀은 준비되지 않았다고 알린 노드만 빠진다(상태를 아직 알리지 않은 노드는 쓸 수 있다고 본다. 화면에는
  그 노드가 "보고된 상태 없음"으로 보인다). 공유가
  아닌 풀의 볼륨은 그 파일이 있는 노드(볼륨을 만든 노드)에만 배치된다. 전에는 노드 목록이
  빈 디렉터리 풀이면 파일이 없는 노드를 고를 수 있었다. 공유 풀은 준비된 어느 노드든 된다.
- **볼륨 작업 노드.** 볼륨 만들기는 접속한 노드에서 풀이 준비됐으면 그 노드, 아니면 풀이 준비된 온라인 노드 가운데
  하나에서 한다. 그런 노드가 없으면 **409** `pool_unavailable`이다. 공유가 아닌 풀의 볼륨 지우기·크기 늘리기는
  볼륨이 있는 노드에서 한다. 그 노드가 클러스터에서 빠졌으면 접속한 노드에서 한다(파일이 없으니 지우기는 리소스만
  지운다). 배치된 적 없는 VM의 스냅샷 작업은 첫 디스크가 공유 풀이면 볼륨을 만든 노드가 아니라 풀이 준비된 노드에서 한다. 이미지 가져오기와 복제는 풀이 그 노드의 목록에 없으면 지금처럼 `pool_not_on_node`,
  목록에는 있지만 준비되지 않았으면 `pool_unavailable`(노드가 알린 오류)이다. 웹의 업로드·복제·볼륨 빠른 카드는
  그 노드에서(볼륨 만들기는 어느 온라인 노드에서든) 쓸 수 있는 풀만 보이고, 그중 여유가 가장 큰 풀을 "자동" 칩으로 미리 고른다.
- **VM 시작.** 노드가 준비되지 않았다고 알린 풀이나 이 노드에 실제로 마운트되지 않은 NFS 풀의 디스크가 있으면
  VM은 꺼지지 않고 `starting`에 머물며(`last_error`에 이유) 잠시 뒤 다시 시도한다. 일시 오류라 실패 횟수로 세지
  않으므로 NFS 서버가 돌아오면 시작한다. 드라이버도 마운트되지 않은 NFS 풀(빈 마운트 지점)에는 볼륨을 만들거나
  읽지 않고, 풀의 파일시스템 호출이 30초 안에 끝나지 않으면(멈춘 hard 마운트) 기다리지 않고 일시 오류로 돌려준다.
  NFS를 지원하지 않는 노드(macOS)에 놓인 NFS 풀 디스크의 VM은 기다려도 시작할 수 없으므로 꺼지고 `last_error`에 이유가 남는다.
- **실행 중 디스크 I/O 오류(계획 109).** 풀 아래 장치가 오류를 내면(디스크 장애·끊긴 경로) QEMU는 `ENOSPC`가 아닌 오류를 게스트에
  돌려줄 뿐 VM을 멈추지 않는다. orbivisord는 그 오류(QMP `BLOCK_IO_ERROR`)를 디스크마다 세어, 최근 60초 안에 오류가 있으면 VM 상태
  글(`last_error`, 웹 VM 개요의 경고 띠)에 "disk N (volume V) in storage pool P failed to write: Input/output error (K errors); the
  guest sees the errors and the VM keeps running"을 쓴다(재조정 주기라 몇십 초 걸린다). 오류가 멎으면 60초 뒤 지운다. 게스트가 flush하지
  않는 쓰기의 오류는 호스트 페이지 캐시에 묻혀 보이지 않는다. 디렉터리 풀의 XFS는 로그 쓰기 오류로 스스로 내려가므로 장치가
  돌아와도 풀은 다시 마운트하기 전까지 쓸 수 없다 — VM을 끄고, 다시 마운트하고, 켠다. 실험실 숫자: [신뢰성 › 실험실 장애
  주입](../reliability.md#실험실-장애-주입).
- **올릴 때.** 새 orbivisord는 첫 확인(시작 직후)에서 풀 상태를 채운다. 디렉터리 풀은 그 전에도 쓸 수 있다고 보지만,
  디렉터리가 없는 노드는 첫 확인 뒤 그 풀이 준비되지 않은 것으로 나온다. 공유가 아닌 풀의 VM은 이제 볼륨이 있는
  노드에만 배치된다. 공유 스토리지 위의 디렉터리 풀은 공유여야 VM이 다른 노드로 갈 수 있다. 기존 풀은
  `orbivisorctl pool set POOL --shared`로 바꾼다.

## 디스크 옮기기

계획 121(Storage vMotion·`qm disk move`). 볼륨을 다른 풀로 복사한 뒤 사본으로 갈아탄다. 볼륨의 이름·id·VM 디스크 자리는
그대로이고 원본은 지운다.

```bash
orbivisorctl volume move db-data --pool fast --preview   # 서버 판단만(라이브/꺼서 복사, 노드, 형식, 필요한 공간, 막는 까닭)
orbivisorctl volume move db-data --pool fast             # Task volume-move, 끝날 때까지 진행률
orbivisorctl vm disk move db-1 db-data --pool fast       # VM 디스크(볼륨 이름)로
orbivisorctl vm migrate db-1 n2 --disk-pool db-os=nvme --disk-pool db-data=hdd   # 마이그레이션에서 디스크마다 다른 풀
orbivisorctl task cancel <task id>                       # 복사 중 취소 — 원본 그대로
```

- **켜진 VM의 디스크**는 같은 노드의 새 볼륨으로 QEMU가 미러(`blockdev-mirror`)한 뒤 갈아탄다(VM은 멈추지 않는다). 대상 풀은
  VM 노드에서 쓸 수 있어야 한다. **꺼진 VM·붙지 않은 볼륨**은 원본·대상 풀을 함께 쓸 수 있는 노드가 `qemu-img convert`로 복사한다.
- 형식은 대상 풀이 원본 형식을 담으면 그대로, 아니면 대상 풀의 기본 형식(블록 풀은 raw). 연결 복제는 기반까지 복사해 독립 볼륨이 된다.
- 막는 것(미리보기 `problems`, 옮기기는 409): ISO, 준비되지 않은 볼륨, 연결 복제의 기반, 볼륨·VM 스냅샷이 있음,
  다른 Task(스냅샷·백업·마이그레이션)가 VM에 있음, 공유 볼륨을 공유 풀이 아닌 곳으로, 같은 VG에 있는 두 LVM 풀 사이
  (`same_volume_group`), 대상 풀에 자리가 모자람(`no_capacity`).
- 필요한 공간(`need_bytes`)은 할당된 크기다. 연결 복제, 켜진 채 raw로 옮기는 디스크, raw 암호화 디스크는 가상 크기다(복사가 빈 곳까지 쓴다.
  ZFS로 가는 평문 디스크는 압축이 0을 줄이므로 할당된 크기). 빈 곳이 많은 씬 디스크를 LVM-thin으로 옮길 때는 VM을 끄면 빈 곳을 쓰지 않는다.
- **암호화 볼륨**도 옮긴다(2026-12-23부터 — 전에는 409 `volume_encrypted`). 새 사본은 같은 DEK의 LUKS로 만들고 그것을 거쳐 써서
  대상 풀에 평문이 닿지 않으며, 볼륨 기록의 감싼 DEK는 그대로다([디스크 암호화](encryption.md)). 모든 노드가 기능
  `encrypted-disk-move`를 알아야 한다(섞인 판은 409 `cluster_upgrading` — 옛 실행기는 켜진 디스크의 사본을 평문으로 만든다).
- 켜진 디스크 옮기기는 대상 사본을 원본과 같은 크기로 연다. 블록 풀의 raw 볼륨(특히 LUKS)은 장치가 익스텐트 단위로 커서 크기가
  다르기 때문이다. 그래서 VM을 다음에 켜면 게스트 디스크가 몇 MiB 커 보일 수 있다(꺼진 복사도 같다). 옮긴 뒤 볼륨 기록의 크기는
  새 사본의 실제 크기를 따른다(볼륨을 만들 때·늘릴 때와 같다, 폴더 할당량에 막히지 않음). 커지는 것은 처음 블록 풀에 놓일 때
  한 번(익스텐트 하나 아래)이고, 같은 볼륨을 다시 옮겨도 더 커지지 않는다. 줄이지는 않는다 — 게스트가 이미 본 끝 부분을 자르지 않게.
- 취소(`POST /api/v1/tasks/{id}/cancel`)는 디스크 옮기기 Task와 마이그레이션의 기다림·디스크 복사 단계만(그 밖은 409
  `not_cancellable`). 실패 원인 `task_cancelled`. 옮기는 동안 노드가 죽으면 다음 시작에서 표시 파일(`disk-move.json`)과 정리
  기록으로 어느 쪽이 진짜인지 정해 다른 쪽을 지운다.
- 같은 노드 옮기기는 망을 쓰지 않아 마이그레이션 입장 제어(계획 118)의 줄에 서지 않는다(VM마다 하나씩, 속도 상한만).
  디스크마다 풀을 준 마이그레이션과 그 취소는 입장 제어 그대로다.
- 웹: 볼륨 행 메뉴 "다른 풀로 이동"(풀을 고르면 서버 미리보기를 그대로 보임), 마이그레이션 대화상자의 디스크마다 풀,
  Task 서랍의 "취소". 모든 노드가 기능 `disk-move`를 알아야 한다(섞인 판은 409 `cluster_upgrading`).

## 스토리지 균형(계획 192, 기능 `storage-balance`)

풀이 가득 차기 전에, 서로 대신할 수 있다고 묶어 둔 풀 가운데 여유 있는 곳으로 디스크를 옮긴다. 추천만 할 수도(기본), 스스로
옮길 수도 있다. 묶음이 없으면 아무 일도 하지 않는다.

```sh
orbivisorctl storage-balance group set ssd fast-1 fast-2     # 서로 대신하는 풀의 그룹(둘 이상). 풀 하나는 그룹 하나에만
orbivisorctl storage-balance status                          # 풀마다 사용률·이동 뒤·가득 차기까지, 추천한 이동
orbivisorctl volume move web-data --pool fast-2              # 추천 적용(보통의 디스크 이동)
orbivisorctl storage-balance set --mode auto --threshold 85 --days 30
orbivisorctl storage-balance group delete ssd
```

- **언제.** 리더가 15분마다 본다. 풀의 사용률이 `threshold`(기본 80 %) 이상이거나, 지금 속도로 `days`(기본 14일) 안에 가득 차면
  옮길 디스크를 찾는다. 속도는 지난 28일의 하루 증가의 중앙값이라, 디스크를 한 번 크게 옮기거나 지운 날에 흔들리지 않는다. 자료가
  14일보다 적으면 사용률만 본다.
- **어디까지.** 사용률이 `threshold − 5` %로 내려가고 `days`일 뒤에도 95 % 아래일 만큼 옮긴다. 받는 풀도 옮긴 뒤 같은 조건을 지켜야
  하므로 디스크가 두 풀 사이를 오가지 않는다. 아주 빨리 느는 풀은 다 비워도 `days`일을 채우지 못하므로, 사용률이
  `(threshold − 5) ÷ 2` % 아래로 내려가게 비우지는 않는다.
- **무엇을.** 한 번에 충분한 것 가운데 복사할 양이 가장 적은 것(없으면 가장 큰 것부터)을 옮긴다. 디스크가 여럿인 VM은 함께 옮긴다.
  하나만 옮겨야 풀리면 "VM 디스크 분리"로 표시하고, 자동으로는 옮기지 않는다.
- **받는 풀에서 차지할 크기.** 보통은 할당된 크기다. 켜진 VM의 raw 디스크와 암호화한 raw 디스크는 복사가 빈 곳까지 쓰므로 가상 크기로
  센다. LVM-thin에서도 켜진 채 옮긴 디스크는 가상 크기만큼 차지하니, 빈 곳이 많은 디스크는 VM을 끄고 옮기는 편이 낫다. 연결 복제, 공유
  LVM으로 가는 디스크, ZFS에서 나가는 디스크(압축한 크기만 안다)도 가상 크기로 센다.
- **옮기지 않는 디스크.** 스냅샷이 있음, 연결 복제의 기반, 공유 디스크, ISO, 켜진 컨테이너의 루트, 무중단 이중화·복제를 쓰는 VM, 작업
  중인 것, 24시간 안에 옮겼거나 옮기다 실패한 것. 이 때문에 다 비우지 못하면 풀마다 모자란 크기와 까닭별 수를 보인다.
- **받지 않는 풀.** 원본과 같은 디스크(장치·zpool·볼륨 그룹·Ceph 클러스터)에 있는 풀, 다른 스토리지 폴더의 풀, 지울 때 지우기
  (`wipe_on_delete`)가 원본보다 약한 풀, 디스크 형식이 달라지는 풀, 백업 풀. 붙지 않은 디스크는 풀에 직접 준 권한이 원본과 다른 풀로도
  옮기지 않는다(보는 사람이 바뀐다). 공유 풀의 디스크를 로컬 풀로, 또는 원본 풀을 쓰는 노드 가운데 하나라도(꺼진 노드도) 쓰지 못하는 공유
  풀로 옮기지 않는다. 로컬 풀은 같은 노드 안에서만 옮긴다.
- **자동(`auto`).** VM 둘까지 동시에, 풀 하나(같은 디스크에 있는 풀도)에는 하나씩 옮긴다. 클러스터 업그레이드가 끝나지 않았거나, 노드가
  유지보수 중이거나 꺼지는 중이면 시작하지 않고 추천만 보인다. 옮긴 디스크의 원본을 지우는 동안(`wipe_on_delete`)에는 다시 셈하지 않는다.
- **선언형으로 관리하는 디스크.** 적용 묶음이나 Terraform이 관리하는 볼륨은 자동으로 옮기지 않고 "선언형 관리"로 추천만 한다. 옮긴 뒤에는
  매니페스트의 `pool`도 새 풀로 고친다(그대로 두면 다음 적용이 막힌다. 디스크를 지우고 다시 만들 필요는 없다).
- **기록.** 자동 이동은 감사 로그에 `storage.balance-move`로 남고, 진행 중인 이동은 작업 화면에서 취소할 수 있다(원본이 그대로 남는다).
- 웹: 스토리지 풀 화면의 "균형" 보기. 그룹마다 풀의 사용량과 이동 뒤, 추천 이동의 "이동" 단추, 오른쪽 위 "설정"(모드·기준·그룹,
  클러스터 관리자). 볼 수 없는 디스크의 이동은 수만 보인다.
- API: `GET /storage-balance`(루트 `cluster.read`), 설정은 `PATCH /settings`의 `storage_balance`. 모든 노드가 이 기능을 알아야 한다
  (409 `cluster_upgrading`).

## 공유 디스크(여러 VM이 함께 쓰기)

계획 121(VMware multi-writer·OpenStack multiattach). 공유 볼륨은 여러 VM에 동시에 쓰기로 붙는다 — GFS2·OCFS2 같은 클러스터
파일 시스템이나 공유 디스크 장애 조치 클러스터용이다. 게스트끼리의 잠금은 게스트 소프트웨어의 몫이다.

```bash
orbivisorctl volume create quorum --pool nas --size 10G --shared   # raw로 만든다
orbivisorctl volume share data-1        # 있는 볼륨을 공유로(쓰는 VM은 모두 꺼져 있어야)
orbivisorctl volume share data-1 --off  # 다시 VM 하나만
```

- 공유 풀(NFS·공유 디렉터리·RBD·공유 LVM)의 **raw** 디스크 볼륨만, 암호화·연결 복제 아님. QEMU는 호스트 캐시 없이
  (`cache.direct=on`) `share-rw=on`으로 연다. SELinux 레이블은 VM마다의 범주 없이 공유 레이블이다.
- 공유 디스크가 있는 VM은 VM 스냅샷·백업(작업이 건너뜀)·복제·내보내기·암호화를 할 수 없다(**409** `shared_disk`). 공유 볼륨에는
  볼륨 스냅샷·볼륨 복사도 없다. 크기 늘리기는 쓰는 VM이 모두 꺼져 있을 때만. 마이그레이션·HA는 그대로다(공유 풀이라 복사하지 않음).
- 웹: 볼륨 목록의 "공유" 표시와 쓰는 VM 수, 행 메뉴 "여러 VM에 공유", 디스크 붙이기는 다른 VM이 쓰는 공유 볼륨도 보인다.
  모든 노드가 기능 `shared-disks`를 알아야 한다.
- 권한: 공유 볼륨의 주인은 풀이지만, 다른 VM이 쓰는 공유 볼륨을 붙이기·옮기기·공유 끄기·늘리기·복원 세션으로 쓰려면 풀의
  `storage.allocate`와 함께 그것을 쓰는 **모든 VM**의 `vm.disk`(또는 `vm.config`)가 있어야 한다(다른 폴더·공간의 디스크를 풀 권한만으로
  열지 못하게). 옮기기·취소는 볼륨의 `storage.allocate`와 대상 풀의 `storage.allocate`.
- 하지 않는 것: SCSI 영구 예약(PR), 쿠버네티스 CSI RWX, 암호화 공유 볼륨.

## 지울 때 데이터 지우기

계획 127-5. 풀마다 `wipe_on_delete`(웹: 풀 만들기·풀 서랍 › 설정 "삭제 시 데이터 완전 삭제", CLI `pool create|set --wipe-on-delete
none|zero|discard`)를 정하면 볼륨 지우기 Task가 저장소에서 지우기 **전에** 데이터를 지운다. 기본은 `none`(전과 같음). 진행은 Task의
"데이터 지우는 중 N%"로 보이고, 끝나면 감사 `volume.wiped`(`mode=… bytes=… duration_ms=… pool=…`, 암호화 볼륨이면 `crypto_erase=true`)를
남긴다. 지우기에 실패하면 Task가 실패하고 볼륨은 남는다 — 까닭을 고치고(또는 모드를 바꾸고) 다시 지운다. 모든 노드가 기능
`volume-wipe`를 알아야 `none` 밖을 받는다(섞인 판 409 `cluster_upgrading`).

- **암호화 볼륨**([디스크 암호화](encryption.md))은 모드와 상관없이 LUKS 머리(키 슬롯)를 0으로 덮고 감싼 DEK가 든 볼륨 기록을 지운다
  (암호 지우기). 가장 강한 보장이다 — 남은 블록은 키 없이는 읽을 수 없다. 다만 Raft 로그·스냅샷이 압축되기 전에는 감싼 DEK가 옛
  기록에 남는다(KEK 없이는 풀 수 없다).
- 볼륨 지우기, 암호화 변환 뒤의 옛 평문 볼륨, 디스크 옮기기의 원본 사본에 적용한다(원본 풀의 정책). 스토리지 마이그레이션의 원본
  정리, 실패한 복제·가져오기 정리, 시작 때 고아 정리는 지우지 않는다(남은 일).
- `zero`는 볼륨 크기만큼 쓰므로 큰 볼륨은 오래 걸린다(취소 없음).

| 백엔드 | `zero` | `discard` | 보장하지 못하는 것 |
|---|---|---|---|
| dir·NFS 파일 | 쓰인 구역만 제자리에서 0으로 덮고 fsync(구멍은 그대로) | `PUNCH_HOLE`로 블록을 파일 시스템에 돌려줌(NFS는 v4.2로 마운트한 풀만, 기본인 v4.1과 v3는 실패) | CoW 파일 시스템(btrfs·XFS reflink)·저장소 쪽 스냅샷·저널에 남은 사본 |
| LVM-thin | LV 전체를 0으로 덮음(덮은 뒤 thin pool 사용량이 90%를 넘으면 쓰기 전에 거절) | `BLKDISCARD`로 블록을 돌려줌(다른 LV가 0으로 읽는지는 thin pool의 zero 설정) | thin 스냅샷이 함께 가진 블록 |
| 공유 LVM | 이 노드에서 배타로 켜고 LV 전체를 0으로 덮음 | `BLKDISCARD`(LUN이 모르면 실패) | SAN 쪽 스냅샷·복제 |
| ZFS zvol | `discard`와 같음(CoW라 0을 써도 제자리를 덮지 못하고 볼륨 크기만큼 자리만 차지한다) | `BLKDISCARD`로 블록을 풂 | ZFS 스냅샷, 풀린 블록의 물리 잔존(autotrim에 따름) |
| Ceph RBD | `discard`와 같음(노드에 RBD 장치가 없고 BlueStore는 덮어쓰기도 새 자리에 쓴다) | 데이터 객체를 지움(크기 0으로 줄이기, 모든 복제본) | RBD 스냅샷의 객체, 풀린 블록의 물리 잔존 |

CoW·thin 저장소에서는 최선의 노력이다. 백업·복제본·볼륨 스냅샷·내보낸 사본은 지우지 않는다. SSD의 물리 셀까지 지웠다는 보장은 어느
모드에도 없다(펌웨어의 마모 평준화). 그것이 필요하면 볼륨을 암호화한다.

지우는 동안 볼륨은 붙이기·스냅샷·복사·옮기기·백업을 거절하고, 지운 뒤 저장소에서 지우기 바로 전에 쓰는 VM·스냅샷을 다시 본다. 정책을
낮추기(`zero`·`discard` → `none` 등)는 루트 `cluster.admin`만 한다(풀의 `storage.config`는 올리기만). 지우기에 실패하면 감사
`volume.wipe-failed`.

## 볼륨 스냅샷과 출처 볼륨

계획 88(쿠버네티스 CSI가 기대는 볼륨 단위 API). VM 스냅샷(VM의 디스크 전부)과 따로, 볼륨 **하나**의 스냅샷을 찍고 그
스냅샷이나 다른 볼륨에서 새 볼륨을 만든다.

```bash
orbivisorctl volume snapshot create pvc-1 --name snap-1      # Task volume-snapshot
orbivisorctl volume snapshot list --volume pvc-1
orbivisorctl volume create pvc-2 --from-snapshot snap-1      # 풀·크기·형식은 생략하면 출처의 것
orbivisorctl volume create pvc-3 --from-volume pvc-1 --size 20G
orbivisorctl volume snapshot delete snap-1
```

- API: `POST/GET /api/v1/volume-snapshots`, `GET/DELETE /api/v1/volume-snapshots/{key}`(202 Task), `POST /api/v1/volumes`의
  `"source": {"snapshot": "<이름|id>"}` 또는 `{"volume": "<이름|id>"}`. 상태는 `creating` → `ready`(또는 `failed`와 까닭 —
  지우면 이름을 다시 쓴다). 권한은 볼륨을 볼 수 있고 그 풀에 `storage.allocate`(스냅샷의 주인은 붙은 VM이 아니라 풀이다).
- 충돌 일관이다(게스트를 얼리지 않는다). 켜진 VM의 qcow2 디스크는 그 QEMU가 디스크 하나만 내부 스냅샷으로 찍고, 블록
  풀(LVM-thin·ZFS·RBD)은 켜져 있어도 저장소 스냅샷이다. 저장소 이름은 `vs-<스냅샷 id>`라 VM 스냅샷 목록·정리가 건드리지 않는다.
- 풀이 담지 못하면 **400** `snapshot_unsupported`(공유 LVM raw, 파일 풀의 raw). 공유 LVM qcow2는 담는다(계획 91 — LV 예약은
  [공유 LVM 풀](#공유-lvmiscsinvmetcp-풀)의 "스냅샷" 줄).
- 새 볼륨은 **같은 풀**의 전체 복사다(연결 복제가 아니다 — 출처·스냅샷을 지워도 남는다). 다른 풀이면 400, 크기가 출처보다
  작으면 400(크면 복사 뒤 늘린다). 켜진 VM이 쓰는 볼륨을 출처로 하면 잠깐 스냅샷을 찍어 읽고 지운다(그 풀이 스냅샷을
  못 하면 409 `vm_running`).
- 스냅샷이 남은 볼륨은 지울 수 없다(**409** `volume_has_snapshots`). 볼륨 스냅샷이 있는 노드 로컬 디스크는 스토리지
  마이그레이션으로 옮기지 않는다(409 `migration_unsupported`). ZFS는 가장 최근 스냅샷으로만 되돌리므로 VM 스냅샷보다 나중에 찍은
  볼륨 스냅샷이 있으면 그 VM 스냅샷으로 되돌리기가 거절된다.
- 모든 노드가 기능 `volume-snapshots`를 알아야 한다(섞인 판은 409 `cluster_upgrading`). 선언형(YAML)·Terraform은 볼륨
  스냅샷을 다루지 않는다(쿠버네티스 VolumeSnapshot의 몫).

## 가져오기 폴더

계획 97. 디렉터리·NFS 풀은 루트 아래에 **가져오기 폴더** `import/`를 둔다(노드가 풀을 확인할 때 만든다 — 0750). 큰 이미지를
브라우저로 올리는 대신 노드에 직접(scp·rsync, NFS 서버에서 바로) 넣고 골라 볼륨으로 만든다.

```bash
# 노드에서(디렉터리 풀 /srv/vm): 복사 중에는 .part로 끝나는 이름으로 두었다가 바꾼다
scp noble.qcow2 node1:/srv/vm/import/noble.qcow2.part && ssh node1 mv /srv/vm/import/noble.qcow2.part /srv/vm/import/noble.qcow2

orbivisorctl pool import-files local                                   # 이름·크기·형식·고친 때·노드
orbivisorctl volume import noble --pool local --pool-file local/noble.qcow2      # 같은 풀·같은 형식: 옮기기만
orbivisorctl volume import win --pool fast --pool-file local/win.vmdk            # 다른 풀: 변환하고 폴더에서 지움
orbivisorctl volume import alpine --pool local --pool-file local/alpine.iso --iso # ISO
```

- **목록.** 노드가 풀 확인(`[pools] refresh_secs`, 기본 15초)마다 폴더의 **일반 파일**을 읽어 노드 상태에 싣는다(이름 순 200개까지).
  심볼릭 링크·하위 폴더·`.`으로 시작하는 이름·`.part`로 끝나는 이름은 뺀다. 형식은 머리로 알아본다(qcow2·VMDK·ISO 9660/UDF,
  그 밖은 `.raw`·`.img`면 raw, 아니면 `unknown` — 가져올 때 `--source-format`을 준다). 공유 풀은 모든 노드가 같은 파일을 본다.
  API는 `GET /api/v1/storage-pools/{풀}/import-files`(권한: 그 풀의 `storage.allocate`).
- **가져오기.** `POST /api/v1/volumes/import/pool-file {name, pool, source_pool, file, node?, source_format?, format?, content?}` →
  202 Task `volume-import-pool-file`(그 파일을 보는 노드에서 돈다 — `node`를 생략하면 대상 풀을 쓸 수 있는 첫 노드). 대상이
  원본과 같은 파일 풀이고 형식을 바꾸지 않으면(qcow2 → qcow2, raw → raw, ISO) 파일을 볼륨 자리로 **옮기기만** 하고(복사 없음 —
  qcow2는 `qemu-img check`), 아니면 업로드처럼 변환한 뒤 폴더에서 지운다. Task가 실패하면 옮긴 파일은 폴더의 원래 이름으로
  돌아온다. 권한은 원본 풀과 대상 풀의 `storage.allocate`. 공간은 미리 보지 않는다(모자라면 `pool_out_of_space`). 모든 노드가
  기능 `pool-import-files`를 알려야 한다(아니면 409 `cluster_upgrading`).
- **웹.** "디스크 이미지 더하기"·"ISO 이미지 추가" 카드의 **"또는 풀 가져오기 폴더에서"**(디스크 카드는 ISO가 아닌 파일, ISO
  카드는 ISO만). 고르면 이름은 파일 이름에서, 풀은 파일이 있는 풀(옮기기만), 원본 형식은 파일 머리에서 채운다. 풀 서랍 개요에
  폴더 경로와 파일 수가 보인다.
- **기존 볼륨을 복사해 만들기.** 볼륨 만들기 카드의 **"원본"** 칩으로 준비된 디스크 볼륨(올린 이미지 포함)을 고르면 그 볼륨을 복사해
  만든다([출처 볼륨](#볼륨-스냅샷과-출처-볼륨) — 같은 풀, 크기는 원본 이상, 기본은 원본의 크기·형식).

## LVM-thin 풀

**LVM-thin 풀**(`--lvm-thin VG/THINPOOL`)은 노드의 LVM thin pool이다. 볼륨마다 thin LV `opl-{볼륨 id}`를 만들고
VM에는 블록 장치(`/dev/{VG}/opl-{볼륨 id}`, QEMU `host_device`)로 붙인다.

```bash
# VG와 thin pool은 관리자가 노드마다 같은 이름으로 미리 만든다(Orbivisor는 만들지 않는다).
sudo apt install lvm2 thin-provisioning-tools
sudo vgcreate vg0 /dev/sdb
sudo lvcreate -T -L 500G vg0/tp
orbivisorctl pool create fast --lvm-thin vg0/tp      # --node로 쓸 노드를 정한다(생략하면 모든 노드)
orbivisorctl volume create db --pool fast --size 20G  # --format을 생략하면 raw(디렉터리·NFS 풀은 qcow2)
orbivisorctl pool get fast                           # 노드별 준비·thin pool 크기·남은 공간·오류
```

- **노드 로컬.** LV는 그 노드에만 있으므로 VM은 볼륨이 있는 노드에서만 돈다. `--shared`와 함께 쓸 수 없고 API의
  `"shared": true`는 **400** `invalid_request`다. VG·thin pool 이름은 `A-Za-z0-9+_.-`의 1–127자이고 `-`로 시작하지 않는다. LVM이 받지 않는 이름(`.`·`..`,
  `snapshot`·`pvmove`로 시작, `_tdata`·`_tmeta` 같은 LVM 내부 이름 조각을 담은 것)도 안 된다.
- **raw만.** LVM-thin 풀의 볼륨은 raw다. qcow2 볼륨을 만들거나 가져오면 **400** `invalid_request`("lvm-thin pools
  hold raw volumes"). `orbivisorctl volume create`/`import`와 웹은 풀 종류로 형식을 정한다. API의 가져오기(`/volumes/import`,
  `/volumes/import/check`)도 `format`을 생략하면 풀 종류로 정한다(LVM-thin은 raw, 그 밖은 qcow2). 가져온 이미지는
  raw로 바뀐다.
- **업그레이드 먼저.** LVM-thin(또는 NFS) 풀을 만들기 전에 클러스터의 모든 노드를 이 기능이 있는 버전으로 올린다.
  예전 orbivisord는 모르는 종류의 풀을 읽지 못해 풀 목록부터 실패한다.
- **노드별 상태.** orbivisord는 15초마다(`[pools] refresh_secs`) `lvs`로 thin pool을 확인해(10초 제한) 크기와 사용률로 용량을 알린다. VG나
  thin pool이 없거나 thin pool이 아니면 준비되지 않은 것이고(`"vg0/tp is not a thin pool"`, `lvs`의 오류,
  `"lvs timed out"`), NFS 풀처럼 준비됐다고 알린 노드에만 VM과 볼륨이 간다. LVM 명령은 orbivisord(root)가 부르고 하나에
  60초를 넘으면 실패로 본다. 이때 `lvs` 말고 LV를 바꾸는 명령(`lvcreate`·`lvremove` 등)은 중간에 죽이면 LVM
  메타데이터가 어긋날 수 있으므로 죽이지 않고 뒤에서 끝나게 둔다. 그동안 같은 LV를 바꾸는 명령은 띄우지 않고
  잠시 뒤 다시 시도할 오류로 끝낸다.
- **macOS 미지원.** macOS 노드는 "lvm-thin pools are not supported on macOS"로 알리고, 그 노드에 놓인 LVM 디스크의
  VM은 이유와 함께 꺼진다.
- **VM 시작.** 비활성인 LV(노드를 다시 켠 뒤 등)는 VM을 시작할 때 orbivisord가 활성화한다(`lvchange -ay -K`). 장치는
  `/dev/{VG}/{LV}`, 그 링크가 없으면 `/dev/mapper`의 노드를 쓴다. 활성화나 LVM 명령이 실패해도 VM을 끄지 않고
  잠시 뒤 다시 시도한다(볼륨이 없거나 정의가 틀렸을 때만 이유와 함께 끈다).
- **스냅샷.** VM 스냅샷은 thin 스냅샷 LV(`opl-{볼륨 id}-s-{스냅샷 id}`)다. VM의 디스크가 모두 qcow2(디렉터리·NFS
  풀의 내부 스냅샷)이거나 모두 LVM-thin이어야 하고, 섞이면 **409** `snapshot_unsupported`("disks use different
  snapshot methods")다. LVM-thin 디스크의 VM은 **메모리 스냅샷이 없다**: `memory`를 생략하면 디스크만 찍고, `true`면
  **409** `snapshot_unsupported`다. 예약 스냅샷은 `memory: true`여도 이런 VM은 디스크만 찍는다(웹은 메모리 선택을
  숨긴다).
- **실행 중 스냅샷의 짧은 멈춤.** 실행 중인 VM은 QMP `stop`으로 잠깐 멈춰 블록 I/O를 비운 뒤 디스크마다 `lvcreate`
  하고 `cont`로 다시 돌린다(디스크 수만큼 걸린다. 멈춘 시간은 orbivisord 로그의 `paused_ms`). 하나라도 실패하면 먼저
  VM을 다시 돌리고 만든 스냅샷 LV를 지운다. 디스크 찍기가 시간을 넘겼으면(120초 한도나 LVM 명령의 60초) 찍기가
  끝난 디스크의 스냅샷 LV만 지우고, 아직 만들어지고 있을 수 있는 나머지는 남긴다(Task 오류에 태그가 나오고,
  다시 돌리지 못했으면 "; resuming the VM failed: …"가 붙는다). 남긴 것은 orbivisord가 60초 뒤부터 60초 간격으로 열
  번까지 다시 지워 보고, 그래도 남은 것(스냅샷이 없는 Orbivisor 태그)은 orbivisord가 다시 시작할 때 지운다. 멈춘 채 두지 않는다: 디스크 찍기는 120초를 넘기면 실패로 끝내고,
  `cont`는 일시 오류면 1초 간격으로 세 번까지 해 보며(VM이 꺼졌으면 할 것이 없다), Task가 시간을 넘겨 버려져도
  뒤에서 다시 돌린다. 디스크는 찍었는데 다시 돌리지 못하면 스냅샷은 그대로 두고 Task만 실패로 끝낸다("snapshot
  taken; resuming the VM failed: …"). orbivisord가 멈춘 채 죽었거나 다시 돌리지 못한 VM은 VM 실행 디렉터리의
  표시(`paused-by-opl`)를 보고 다시 붙을 때 이어서 실행한다(디스크를 다시 해석하지 않으므로 LVM이 응답하지 않아도
  된다. 실행 중인 VM에 남은 표시는 상태를 볼 때 지운다).
  하이퍼바이저가 실행 중이라고 알리는 VM만 멈춘다: 일시정지됐거나 QEMU가 스스로 멈춘 VM(`io-error`,
  `guest-panicked` 등)은 멈추지도 다시 돌리지도 않고 디스크만 찍고, QMP로 다룰 수 없는 VM은 디스크를 건드리기
  전에 실패한다.
- **되돌리기·지우기·복제·크기.** 되돌리기는 지금처럼 VM을 강제로 끈 뒤 스냅샷 LV에서 볼륨 LV를 새로 만든다(앞서
  실패한 되돌리기가 남긴 `opl-{볼륨 id}-revert-…` LV는 먼저 지운다. 한 단계가 시간을 넘기면 `lvs`로 다시 보고
  끝났으면 이어서 한다. 새 볼륨 LV는 활성화 건너뛰기 표시를 지운다(`lvchange -kn`)). 시간을 넘긴 이름 바꾸기가
  되돌리기가 실패한 뒤에 끝나 볼륨 LV가 `-revert-` 이름으로만 남으면, orbivisord가 그 LV를 쓸 때(VM 시작, 되돌리기,
  스냅샷, 지우기 등) 이름을 되돌린다. 그 LV의 명령이 아직 돌고 있으면 잠시 뒤 다시 시도하고(VM을 끄지 않는다),
  `-revert-` LV가 여럿이면 어느 것인지 모르므로 손대지 않고 오류로 알린다(관리자가 맞는 것을 `opl-{볼륨 id}`로
  `lvrename`한다). 스냅샷 지우기는 VM이 돌고 있어도 된다. 볼륨을
  지우면 볼륨 LV를 먼저 지우고(쓰고 있으면 실패하고 스냅샷은 남는다) 그 스냅샷 LV와 남은 `-revert-` LV도 함께
  지운다(볼륨 LV가 `-revert-` 이름으로만 남았으면 위처럼 이름을 되돌린 뒤 볼륨으로 지운다). 스냅샷에서 복제하면 대상 풀이 LVM-thin이면 raw, 디렉터리·NFS 풀이면 스냅샷을 담을 수 있게 qcow2로
  만들고, 대상은 스냅샷 때의 크기로 만든다. qcow2 디스크의 스냅샷에서 복제하면 `qemu-img`가 지금 볼륨 크기만큼만
  읽는다(볼륨을 늘린 뒤 찍은 스냅샷을, 그보다 작던 때의 스냅샷으로 되돌린 볼륨에서 복제하면 늘린 부분이 빠진다). 새 LV에 써 넣을 때 thin pool이 새 블록을 0으로 채우면
  (`lv_attr`의 `z`, 기본값) 0인 부분은 쓰지 않고, `lvcreate -Zn`으로 만든 thin pool이면 모두 쓴다. 크기 늘리기는
  실행 중이어도 되고 `lvextend` 뒤 QEMU에 LV의 실제 크기(extent 단위로 올라간다)를 알린다(LV가 이미 그 크기
  이상이면 `lvextend`는 건너뛴다). 기록되는 볼륨 크기도 그 크기다.
- **thin pool이 가득 차면** 게스트의 쓰기가 실패한다. Orbivisor는 thin pool을 늘리지 않으므로 노드별 남은 공간을 보고
  관리자가 늘린다(LVM의 `thin_pool_autoextend_threshold`도 쓸 수 있다).
- **호스트 LVM이 게스트 디스크를 읽지 않게.** 게스트가 디스크에 LVM을 쓰면 호스트의 LVM이 볼륨 LV에서 게스트의
  PV·VG를 찾아 활성화할 수 있다. lvm2 2.03의 기본값 `scan_lvs = 0`이면 LV를 보지 않으므로 그대로 두고, 바꿨다면
  `/etc/lvm/lvm.conf`의 `global_filter`로 `/dev/{VG}/opl-*`를 뺀다([ZFS 풀](#zfs-풀)의 zvol도 같다).

## ZFS 풀

**ZFS 풀**(`--zfs POOL/DATASET`)은 노드의 ZFS 데이터셋이다. 볼륨마다 그 바로 아래에 sparse zvol
`opl-{볼륨 id}`를 만들고(`volmode=dev`, `snapdev=visible`, `com.sun:auto-snapshot=false`) VM에는 블록 장치(`/dev/zvol/{DATASET}/opl-{볼륨 id}`,
QEMU `host_device`)로 붙인다. 블록 장치라는 점, 스냅샷 규칙, 실행 중 스냅샷의 짧은 멈춤은 [LVM-thin 풀](#lvm-thin-풀)과
같다. 다른 점만 적는다.

```bash
# zpool과 데이터셋은 관리자가 노드마다 같은 이름으로 미리 만든다(Orbivisor는 만들지 않는다).
sudo apt install zfsutils-linux
sudo zpool create tank /dev/sdb
sudo zfs create tank/opl
orbivisorctl pool create z --zfs tank/opl            # --node로 쓸 노드를 정한다(생략하면 모든 노드)
orbivisorctl volume create db --pool z --size 20G    # --format을 생략하면 raw
orbivisorctl pool get z                              # 노드별 준비·데이터셋 크기·남은 공간·오류
```

- **노드 로컬, raw만.** zvol은 그 노드에만 있으므로 VM은 볼륨이 있는 노드에서만 돈다. `--shared`와 함께 쓸 수
  없고 API의 `"shared": true`는 **400** `invalid_request`다. 볼륨은 raw이고 qcow2 볼륨을 만들거나 가져오면 **400**
  ("zfs pools hold raw volumes"). `orbivisorctl`·웹·API 가져오기는 형식을 생략하면 raw로 정한다. 데이터셋 이름은 `/`로
  나뉜 구성 요소가 `A-Za-z0-9_.:-`로 되고(비거나 `.`·`..`이거나 `-`로 시작하면 안 된다) 맨 앞(풀 이름)이 영문자로
  시작하는 177자 이하다(zvol 스냅샷 이름 `{DATASET}/opl-{볼륨 id}@{스냅샷 id}`가 ZFS 이름 상한 255자 안에 들게).
  볼륨 크기는 1 MiB 배수로 올린다.
- **업그레이드 먼저.** ZFS 풀을 만들기 전에 클러스터의 모든 노드를 이 기능이 있는 버전으로 올린다(예전 orbivisord는
  모르는 종류의 풀을 읽지 못한다).
- **노드별 상태.** orbivisord는 15초마다 `zfs get -Hp -o value available,used,type`으로 데이터셋을 확인해(10초 제한)
  `available`+`used`를 크기로, `available`을 남은 공간으로 알린다. 데이터셋이 없으면(`zfs`의 오류), zvol이면
  (`"tank/opl is a volume, not a filesystem dataset"`), 시간을 넘기면(`"zfs timed out"`) 준비되지 않은 것이고,
  준비됐다고 알린 노드에만 VM과 볼륨이 간다. ZFS 명령은 orbivisord(root)가 `LC_ALL=C`로 부르고 하나에 60초를 넘으면
  실패로 본다. LVM처럼 읽기(`zfs list`·`zfs get`) 말고 바꾸는 명령은 죽이지 않고 뒤에서 끝나게 두며, 그동안 같은
  zvol을 바꾸는 명령은 띄우지 않고 잠시 뒤 다시 시도할 오류로 끝낸다.
- **macOS 미지원.** macOS 노드는 "zfs pools are not supported on macOS"로 알리고, 그 노드에 놓인 ZFS 디스크의
  VM은 이유와 함께 꺼진다.
- **VM 시작.** zvol은 늘 활성이므로 활성화할 것이 없다. 장치 노드가 아직 없으면(udev) VM을 끄지 않고 잠시 뒤 다시
  시도한다. 새 zvol은 만든 뒤 udev가 장치를 다 다루기를 기다리고(`udevadm settle`, 10초. udev가 없거나 시간을
  넘기면 기록만 하고 장치 노드가 잠시 사라지지 않는지 두 번 본다) 장치 노드를 10초까지 기다리며, 생기지 않으면
  지우고 실패한다. 되돌린 뒤와 스냅샷·볼륨을 지우기 전에도 udev를 기다린다(스냅샷을 찍은 뒤에는 VM이 멈춘 시간을
  늘리지 않게 기다리지 않는다).
- **스냅샷.** VM 스냅샷은 ZFS 스냅샷 `{DATASET}/opl-{볼륨 id}@{스냅샷 id}`다. VM의 디스크는 모두 qcow2이거나 모두
  LVM-thin이거나 모두 ZFS여야 한다(LVM-thin과 ZFS가 섞여도 **409** "disks use different snapshot methods").
  메모리 스냅샷은 없다(`memory: true`면 **409**, 예약은 디스크만). 실행 중인 VM은 LVM-thin처럼 잠깐 멈추고, 같은
  풀의 디스크를 `zfs snapshot` 한 명령으로 함께(원자적으로) 찍는다. 스냅샷 지우기는 VM이 돌고 있어도 된다.
  찍기가 시간을 넘겨 남긴 스냅샷은 LVM-thin처럼 뒤에서 다시 지우고, 남은 것은 orbivisord가 다시 시작할 때 지운다.
  Task 제한 시간에 걸리거나 orbivisord가 다시 시작해 중단된 스냅샷 Task도 같다. 뒤에서 지울 때 그 zvol에 시간을 넘긴
  명령이 아직 돌고 있으면 스냅샷이 곧 생길 수 있으므로 지운 것으로 보지 않고 다음 차례에 다시 해 본다.
- **가장 최근 스냅샷으로만 되돌린다.** `zfs rollback`은 더 나중의 스냅샷을 지워야 하므로 Orbivisor는 그렇게 하지
  않는다. ZFS 디스크가 있는 스냅샷이 VM의 가장 최근 스냅샷(만든 시각, 같으면 id 순, 만드는 중인 것 포함)이
  아니면 **409** `snapshot_unsupported`("zfs disks can only revert to the latest snapshot")로 Task를 만들기 전에
  거절한다. 더 나중의 스냅샷이 같은 ZFS 볼륨을 담지 않았으면(그 뒤에 디스크를 바꿨다) 막지 않는다. Task도 VM을
  끄기 전에 디스크마다 가장 최근 ZFS 스냅샷이 그것인지 다시 보고, 아니면 VM을 그대로 두고 더 최근 스냅샷의
  이름(Orbivisor 밖에서 만든 것이면 그 ZFS 이름, 시간을 넘긴 찍기가 남겨 orbivisord가 뒤에서 지우는 것이면 그렇다고 —
  잠시 뒤 다시 하거나 orbivisord를 다시 시작한다)과 함께 실패한다. 드라이버도 한 번 더 본다. 웹은
  그런 스냅샷의 되돌리기 버튼을 이유와 함께 막는다. 더 오래된 스냅샷으로 가려면 그 뒤의 스냅샷을 먼저 지운다.
  되돌리기는 지금처럼 VM을 강제로 끈 뒤 하고, `zfs rollback` 앞뒤로 zvol 장치의 커널 버퍼를 비운다(`blockdev
  --flushbufs`. 비우지 못하면 옛 내용이 읽힐 수 있으므로 Task가 실패하고, 앞에서 못 비우면 되돌리지 않는다).
- **자동 스냅샷 도구 주의.** opl zvol에 Orbivisor 밖에서 스냅샷이 생기면 그보다 앞의 스냅샷으로는 되돌릴 수 없다.
  zvol에 `com.sun:auto-snapshot=false`를 두므로 이 속성을 따르는 zfs-auto-snapshot은 찍지 않는다. sanoid처럼 이
  속성을 보지 않는 도구는 설정에서 이 데이터셋을 빼거나(`autosnap = no`) 재귀 설정이 opl zvol에 닿지 않게 한다.
- **호스트 LVM이 게스트 디스크를 읽지 않게.** 게스트가 디스크에 LVM을 쓰면 호스트의 LVM이 zvol 장치(`/dev/zd*`)에서
  게스트의 PV·VG를 찾아 활성화할 수 있다. `/etc/lvm/lvm.conf`의 `devices` 절에 `global_filter = [ "r|^/dev/zd.*|" ]`를
  둔다(필터가 이미 있으면 맨 앞에 더한다). LVM-thin 풀의 `/dev/{VG}/opl-*`도 같은 이유로 뺀다([위](#lvm-thin-풀)).
- **지우기·복제·크기.** 볼륨을 지우면 zvol을 스냅샷과 함께 지운다(`zfs destroy -r`, VM이 쓰고 있으면 실패한다.
  방금 닫힌 장치를 udev 등이 아직 열고 있어 "busy"면 1초 간격으로 세 번까지 다시 해 본다. 스냅샷 지우기도 같다).
  시간을 넘긴 만들기가 아직 돌고 있어 zvol이 없으면 볼륨을 지운 것으로 보지 않고 잠시 뒤 다시 해 본다(LVM-thin도 같다).
  스냅샷에서 복제하면 스냅샷 장치(`/dev/zvol/…@{스냅샷 id}`)를 읽어 대상 풀이 블록 풀(ZFS·LVM-thin)이면 raw,
  디렉터리·NFS 풀이면 qcow2로 만들고, 대상은 스냅샷 때의 크기로 만든다(`zfs send`가 아니라 `qemu-img convert`로
  복사한다). 크기 늘리기는 실행 중이어도 되고 `zfs set volsize` 뒤 QEMU에 zvol의 실제 크기(1 MiB 단위로
  올라간다)를 알린다(이미 그 크기 이상이면 건너뛴다).
- **데이터셋이 가득 차면** 게스트의 쓰기가 실패한다(sparse zvol은 미리 자리를 잡지 않는다). 노드별 남은 공간을
  보고 관리자가 zpool을 늘린다.

## Ceph 자동 구성

Orbivisor가 클러스터 노드에 **Ceph를 설치하고 구성한다**: 노드에 Ceph 꾸러미를 apt(RHEL 계열은 dnf)로 깔고 모니터(mon)·매니저(mgr)를 세우고,
노드의 디스크 통째에 OSD(ceph-volume LVM 위의 BlueStore)를 만들고, Ceph 풀을 만들어 [Ceph RBD 풀](#ceph-rbd-풀)로 등록한다
(Proxmox VE의 `pveceph`와 같은 자리). Orbivisor 클러스터 하나에 Orbivisor가 관리하는 Ceph 클러스터 하나다. **이미 있는 바깥
Ceph는 넘겨받지 않는다** — 바깥 Ceph는 지금처럼 `pool create … --rbd`로 쓴다(아래 "파일 위치"의 거절 참고).

```bash
orbivisorctl ceph init node1 --public-network 10.0.0.0/24   # 노드 1에 꾸러미 설치, 첫 mon·mgr (기다림, --no-wait)
# ceph: installing-packages on node1 … ceph: cluster 5f0c… ready (monitor and manager on node1)
orbivisorctl ceph mon add node2 && orbivisorctl ceph mon add node3   # mon은 셋(또는 다섯) 권장, 한 번에 하나, 1개에서 바로 3개로
orbivisorctl ceph mgr add node2                              # standby 매니저
orbivisorctl node disks node2                                # DEVICE BY-ID SIZE TYPE MODEL STATE
# /dev/sdb  wwn-0x5000c500a1b2c3d4  2.0TiB  hdd  ST2000  available
# /dev/sdc  -                        2.0TiB  hdd  -       wipeable: gpt partition table, ext4 filesystem on /dev/sdc1
# /dev/sda  -                        120GiB  ssd  -       in use: system disk (/ is on it)
orbivisorctl ceph osd add node2 /dev/sdb                     # ceph: osd.0 on node2 /dev/sdb is up
orbivisorctl ceph osd add node3 /dev/sdc --wipe              # 터미널이면 장치 이름을 다시 쳐서 확인(--yes면 묻지 않음)
orbivisorctl ceph pool create vms                            # size 기본 min(3, OSD가 up인 호스트 수)
# ceph: storage pool vms (Ceph pool vms, size 3) is ready
orbivisorctl ceph client install --all                       # 데몬이 없는 노드에 ceph-common·qemu-block-extra(선택)
orbivisorctl ceph status                                     # health·검사·mon 정족수·mgr·OSD·PG·사용량·풀(-o json)
orbivisorctl ceph osd list                                   # ID HOST DEVICE CLASS SIZE USED UP IN
```

웹은 인프라 › 스토리지 › **Ceph** 항목이다. Ceph가 없으면 빈 상태 자리에 **Ceph 구성** 작성기 화면이 보인다(만들기 개편 CX-11 —
[첫 노드](메모리 여유 가장 큰 노드)·[네트워크](공용은 첫 노드 주소의 망 자동) 패널과 노드 지도(노드마다 모니터 ✓(기본 셋)·OSD 디스크 여럿 —
지울 디스크는 장치 이름을 쳐야·클라이언트 ✓), [첫 풀](OSD를 고르면 `ceph`, 복제 수 min(3, OSD 노드) 자동). "Ceph 구성"을 누르면 같은 화면이
진행 지도가 되어 예전 마법사와 같은 요청을 같은 차례로 보내고(실패하면 멈추고 "다시" — 끝난 단계는 건너뜀), 있으면 상태(health 배지와 검사, mon 정족수, mgr, 호스트별 OSD, PG 상태 막대, 사용량, 풀 표와
Orbivisor 풀 링크, admin의 동작 단추 — 모니터·매니저·OSD·풀·클라이언트는 단추에 붙은 빠른 카드)를 10초마다 새로 읽어 보인다. 풀 화면은 관리 Ceph의 RBD 풀에 "Orbivisor Ceph"
표시를, 노드 화면은 "Ceph" 칸(mon·mgr·osd)과 메뉴 "디스크…"를 둔다.

- **요구.** Linux 노드(위트니스 빼고), Ceph를 받을 수 있는 저장소: Ubuntu 24.04 = ceph 19.2(squid), Debian 13 = 18.2(reef),
  Rocky·Alma 10(과 9) = CentOS Storage SIG의 19.2(squid, 계획 130-1 — 아래 "RHEL 계열"). 18 미만은 거절("ceph 17.2.7 quincy is too old;
  Orbivisor sets up Ceph 18 (reef) or newer"). 그 밖의 배포판은 거절한다("Ceph setup supports Debian/Ubuntu and the RHEL family (Rocky,
  Alma) only"). mon·mgr·OSD 노드는 **모두 같은 판**이어야
  한다("node \"node2\" has ceph 18.2.7 reef but the cluster runs 19.2.3 squid; upgrade the packages first"). 노드 시계를 맞추고(NTP — mon
  정족수가 시계 차이에 민감하고, 한 번에 하나인 Ceph Task의 자리도 노드 시계로 60초 유예를 잰다) 노드 사이에 **3300·6789·6800-7300/tcp**를 연다
  (firewalld는 Orbivisor가 연다 — 아래 "방화벽"). OSD 디스크는 통째로 쓰고 5 GiB 이상이어야 한다.
  모든 노드가 이 버전이어야 한다(노드가 알리는 기능 `ceph-setup` — 없으면 바꾸는 요청이 **409** `cluster_upgrading`).
- **흐름.** `ceph init`(첫 mon·mgr) → mon 더하기(셋 권장, 다섯까지 — 여섯째는 **409** `ceph_limit`, 짝수면 CLI·웹이 "an odd
  number of monitors (3 or 5) keeps quorum best"로 경고) → OSD → 풀 → (선택) 클라이언트 꾸러미. 일은 모두 그 노드의 Task(`ceph-init`·
  `ceph-mon-add`·`ceph-mgr-add`·`ceph-osd-add`·`ceph-pool-create`·`ceph-client-install`)가 하고 진행률에 단계 이름(`installing-packages`,
  `waiting-for-quorum`, `preparing-osd` …)을 적는다. mon·mgr Task는 클러스터 전체에서 한 번에 하나(**409** `ceph_busy` — Raft의 Ceph
  리소스에 자리를 잡으므로 다른 노드의 API로 함께 보내도 하나만 지나간다), OSD는 노드마다 차례로(OSD Task는 새 OSD가 Ceph에서 up이 된
  뒤에 끝난다). mon을 더하기 전에 Ceph의 monmap을 보고 Orbivisor가 모르는 mon(앞서 실패한 더하기가 남긴 것 등)이나 정족수 밖의 mon이
  있으면 **409** `ceph_busy`로 거절하며 그 이름과 손으로 치우는 명령(`ceph mon remove NAME`)을 알린다. **둘째 mon이 위험하다**: mon
  둘의 정족수는 둘 다 있어야 하므로 새 mon이 다른 mon에 닿지 못하면(포트 3300·6789가 막힘 등) Ceph 전체가 멈춘다 — 더하기 전에 포트를
  확인하고 1개에서 바로 3개로 늘린다(상태 503 문구에도 이 힌트가 붙는다). 끝나지 않은 mon·mgr Task의 노드가 꺼져 있으면 `ceph_busy`가
  "node X is offline; bring it back or remove it with `cluster remove-node`"를 덧붙인다 — 노드를 되살리거나 빼면(빠진 노드의 Task는
  정리 작업이 실패로 끝낸다) 다음 Task를 보낼 수 있다. 꾸러미 설치(`[ceph] packages` —
  기본 `ceph-mon ceph-mgr ceph-osd ceph-volume ceph-common lvm2 qemu-block-extra`, 클라이언트는 `client_packages`)는 빠진 것만
  `apt-get install`(설치 하나 30분 한도)이다. apt가 한도를 넘기거나 Task가 끊겨 dpkg가 중간에 멈췄으면(다음 apt가 "dpkg was
  interrupted"로 실패) 그 노드에서 `dpkg --configure -a`를 한다.
- **RHEL 계열(계획 130-1).** Rocky·Alma는 dnf로 깐다. `[ceph] packages`의 Debian 이름은 그대로 쓰고 `qemu-block-extra`만
  `qemu-kvm-block-rbd`로 바꿔 `rpm -q`로 빠진 것을 찾는다. 빠진 것이 있으면 먼저 저장소를 갖춘다: 기본은 `[ceph] repo_packages`
  (`epel-release centos-release-ceph-squid` — 둘 다 Rocky·Alma extras에 있다. Ceph는 Storage SIG에, 그 의존성(tcmalloc·liboath·thrift·arrow)은
  EPEL에 있다) 가운데 빠진 것을 깔고, 빈 목록이면 저장소를 건드리지 않는다. 다른 저장소(사내 미러, el9의 download.ceph.com)는
  `repo_url`(https만, `user:pass@` 없이)과 `repo_gpgkey`(https·`file:///`)를 함께 적으면 `/etc/yum.repos.d/orbivisor-ceph.repo`를
  `gpgcheck=1`·`sslverify=1`로 쓴다(키 없는 주소는 orbivisord가 시작하지 않는다). 깐 EPEL·Storage SIG 저장소는 그 뒤로도 켜져 있다. EPEL이 CRB를 요구하면 노드에서 `dnf config-manager --set-enabled crb`를 한다. 실험실(Rocky 10.3
  aarch64)에서 19.2.7 squid가 깔린다. Storage SIG의 `ceph-volume` 19.2.8·19.2.9(EL10)는 Python 3.12에서 `'EntryPoints' object has no
  attribute 'get'`으로 시작하자마자 죽는다. Orbivisor 꾸러미(0.1.55부터)가 없는 그 함수만 채우는 `/usr/share/orbivisor/ceph-volume/`과,
  부팅할 때 OSD를 켜는 `ceph-volume@.service`에 같은 환경을 주는 덧붙임을 깐다. 노드에서 `ceph-volume`을 손으로 부를 때는
  `PYTHONPATH=/usr/share/orbivisor/ceph-volume ceph-volume lvm list`로 부른다. Ceph 꾸러미의 파일은 고치지 않는다.
- **방화벽.** firewalld가 돌면 데몬 Task(`ceph init`·mon·mgr·OSD 더하기)가 그 노드의 public 망 주소가 있는 인터페이스의 영역(없으면 기본
  영역)에 firewalld 서비스 `ceph-mon`(mon 노드, 3300·6789/tcp)·`ceph`(mgr·OSD, 6800-7300/tcp)를 영구로, 그리고 지금 연다(단계
  `opening-firewall` — cephadm과 같다). 영역이 `trusted`이거나 모두 받으면 건드리지 않고, 다른 규칙은 바꾸지 않는다. 노드에 public 망
  주소가 없으면(OSD만 있는 노드 등) 엉뚱한 바깥 영역을 열지 않도록 아무것도 하지 않는다. 출발지 주소로 영역을 나눈 설정(`--add-source`)은
  보지 않으며, 연 서비스는 데몬을 빼도 닫지 않는다(같은 노드에 다른 데몬이 남을 수 있다 — 필요하면 `firewall-cmd --remove-service`).
  ufw(Debian·Ubuntu)는 건드리지 않으므로 포트는 사람이 연다.
- **디스크 안전.** 노드가 `lsblk`·`pvs`·`ceph-volume lvm list`로 디스크마다 정한다(API의 확인 뒤 Task가 노드에서 다시 본다).
  **쓰는 중**(지우기로도 못 씀 — **409** `disk_in_use`): 읽기 전용·이동식, 5 GiB 미만, 자기나 파티션·LV에 마운트(`/`·`/boot`면
  "system disk"), 스왑, ZFS 풀 멤버, 소프트웨어 RAID 멤버, Orbivisor LVM 풀의 VG, 이 Ceph의 OSD, 열린 LV가 있는 VG(돌고 있는 남의 OSD
  등 — "in use by a running Ceph OSD or another device"). **초기화 필요**(`--wipe`가 있어야 —
  없으면 **409** `disk_not_empty`, 이유를 모두 적음): 파티션 표·파티션, 마운트되지 않은 파일 시스템, 풀이 아닌 VG의 PV, 다른 Ceph의
  흔적. 다른 디스크에 걸친 VG는 `ceph-` VG여도 쓰는 중이다. `ceph-volume raw` 모드로 만든 남의 OSD(LVM 없음)는 열린 LV로 보이지
  않아 "다른 Ceph의 흔적"(지워야 함)으로 보이므로 돌고 있는 OSD가 아닌지 확인한 뒤 지운다. 지우기(`ceph-volume lvm zap --destroy`)는 명시하고 확인해야 하며(CLI는 장치 이름을 다시 치거나 `--yes`, 웹은 장치 이름 입력),
  루트·마운트·스왑·ZFS·RAID·풀 VG 디스크는 어떤 경우에도 지우지 않는다(CLI `--wipe`는 노드의 디스크 목록에 있는 디스크만 묻고, CLI·웹은
  확인한 디스크를 by-id 경로로 보낸다). Task에는 `/dev/disk/by-id/…`가 있으면 그것을 적는다(재부팅으로
  이름이 바뀌어도 같은 디스크). 루프 장치는 `[ceph] allow_loop_devices = true`(시험용)일 때만 보인다.
- **풀 크기.** `--size`가 없으면 min(3, OSD가 up인 호스트 수)이다. 호스트가 하나면 **400** "only one host has OSDs; pass size 1 to
  keep a single copy (no redundancy)"이라 `--size 1`을 적어야 하고(웹은 확인 상자), 호스트보다 큰 size는 **400**. size 2는 받되 "size 2
  can lose data when one copy is down; 3 is recommended"로 경고한다. 호스트가 적은 클러스터가 HEALTH_WARN에 머물지 않게 `.mgr` 풀의
  size를 호스트 수로 낮춘다(1로는 size 1을 적었을 때만). size 1은 `mon_allow_pool_size_one`을 **클러스터 전체**(`ceph config set
  global`)에 켠다 — 그 뒤로는 손으로 만드는 다른 풀도 size 1로 둘 수 있다. 만든 Ceph 풀에는 rbd application의 표시
  `orbivisor-pool = {Orbivisor 풀 이름}`을 단다. Ceph에 같은 이름의 풀이 이미 있으면, application이 없거나 그 표시가 같은 이름이면 앞 풀
  Task가 만들다 멈춘 풀로 보고 이어서 하고(size 다시 맞춤·PG 기다림·`rbd pool init`·등록), 그 밖(cephfs·rgw 등, 표시 없는 rbd 풀, 다른
  Orbivisor 풀의 것)은 쓰는 풀의 복제 수를 바꾸지 않도록 실패한다("…already exists for …; Orbivisor does not change it — choose another Ceph
  pool name"). 어느 Orbivisor RBD 풀이든(바깥 conf여도) 이미 그 Ceph 풀 이름을 쓰면 **409** `pool_exists`다.
- **저장 정책(계획 130-4).** 풀을 만들 때 방식·장치 종류·장애 영역을 고른다(vSAN 저장 정책 같은). 노드가 알리는 기능
  `ceph-pool-policy`가 모든 노드에 있어야 한다(없으면 **409** `cluster_upgrading`).

  ```bash
  orbivisorctl ceph pool create big --ec 4+2                      # 이레이저 코딩: 데이터 풀 big-data(4+2), RBD 메타는 big(복제)
  orbivisorctl ceph pool create fast --device-class ssd           # ssd OSD에만(CRUSH 규칙 opl-rep-ssd-host)
  orbivisorctl ceph pool create lab --ec 2+1 --failure-domain osd # 시험용: 노드가 적을 때 OSD 단위로 나눠 둠
  ```

  - **이레이저 코딩 K+M.** 데이터를 K조각과 패리티 M조각으로 나눠 서로 다른 K+M개 자리에 두고(Ceph 풀 `{풀}-data`, 프로필
    `opl-ec-K-M-{영역}[-{종류}]`, `allow_ec_overwrites`), Ceph 풀 `{풀}`(복제, size min(3, 자리 수))에는 RBD 메타데이터만 둔다. 메타 풀에
    `rbd config pool set {풀} rbd_default_data_pool {풀}-data`를 걸어 Orbivisor가 만드는 이미지의 데이터가 저절로 EC 풀로 간다(볼륨 쪽은
    바꿀 것이 없다). K는 2~10, M은 1~4, `--size`와 함께 쓰지 않는다. 노드 M대를 잃어도 데이터가 남고, 읽기·쓰기는 M-1대까지 계속된다
    (Ceph 기본 min_size K+1). 공간은 데이터의 (K+M)/K배(4+2는 1.5배, 복제 3은 3배)지만 작은 쓰기가 느리고 CPU를 더 쓴다.
  - **장치 종류.** `--device-class hdd|ssd|nvme`면 그 종류의 OSD에만 둔다(복제는 CRUSH 규칙 `opl-rep-{종류}-{영역}`, EC는 프로필의
    `crush-device-class`). 같은 규칙·프로필은 다시 쓴다.
  - **장애 영역.** 기본 `host`(사본·조각이 서로 다른 노드에), `osd`는 시험용이다 — 한 노드에 다 둘 수 있어 노드 하나를 잃으면 데이터를 잃을 수
    있다.
  - 자리 수는 장치 종류가 맞는 up OSD의 호스트 수(`osd`면 OSD 수)다. 복제 수나 K+M보다 적으면 **400**, 그 종류의 up OSD가 없으면 **409**
    `ceph_not_ready`, 데이터 풀 이름을 다른 Orbivisor 풀이 쓰면 **409** `pool_exists`.
  - 웹 풀 카드(Ceph 화면 "풀 생성")는 방식·장치 종류·장애 영역 칩과 함께 지금 OSD로 센 **쓸 수 있는 용량**(원래 용량 ÷ 복제 수, EC는
    × K/(K+M) — Ceph 가득 참 비율 전)과 **견디는 노드 장애 수**를 보인다. 자리가 모자라면 만들기를 막는다.
  - 이미 있는 풀의 정책은 아래 "정책 변경"(계획 131-1)로 바꾼다.
- **이미 있는 풀의 정책 바꾸기(계획 131-1).** Orbivisor 스토리지 풀의 Ceph 풀(복제)의 사본 수(size)·최소 사본(min_size)·장치 종류·장애
  영역을 바꾼다. 노드가 알리는 기능 `ceph-pool-change`가 모든 노드에 있어야 한다(없으면 **409** `cluster_upgrading`).

  ```bash
  orbivisorctl ceph pool policy vms --size 3 --preview          # 무엇이 일어나는지만 본다
  orbivisorctl ceph pool policy vms --device-class ssd          # ssd OSD로 옮긴다(장애 영역은 host) — 풀 이름을 쳐서 확인
  orbivisorctl ceph pool policy lab --size 2 --allow-min-size-one --yes
  ```

  - 먼저 미리 보기(`POST /api/v1/ceph/pools/{pool}/preview` — 읽기 권한, 바꾸지 않음)가 지금·바뀐 값, 자리 수(장치 종류가 맞는 up·in OSD의
    장애 영역 수), 데이터 옮김(규칙이 바뀌면 풀의 거의 모든 데이터 — 사본 수만큼 다시 씀, size를 늘리면 늘어난 사본, 줄이면 비는 양 —
    쓴 양 기준 어림), 장애 영역 하나를 잃을 때 읽기·쓰기가 멈추는지(`size - 1 < min_size`), 다시 채울 자리가 있는지(`자리 수 > size`)를
    보인다. 웹: Ceph 화면 풀 표의 행 ⋯ "정책 변경"(값을 고르면 미리 보기, 풀 이름을 쳐서 확인). 풀 표에 min_size·장애 영역 칸이 있다.
  - 바꾸기(`POST /api/v1/ceph/pools/{pool}/policy`, admin)는 같은 확인 뒤 mon 노드의 Task `ceph-pool-change`가 한다: 자리가 바뀌면 규칙
    (`opl-rep-{종류}-{영역}`, 기본은 Ceph의 `replicated_rule` — 사람이 바꾼 같은 이름의 규칙은 쓰지 않음)을 걸고, size, min_size 차례로 건다
    (Ceph는 size를 바꿀 때 min_size를 기본 셈으로 다시 맞추므로 min_size는 늘 나중). size만 주면 min_size는 Ceph 기본 셈(`size - size/2` —
    3이면 2, 2면 1)이다. 재조정은 기다리지 않는다 — 상태 화면의 복구 진행으로 본다.
  - 거절: Orbivisor 스토리지 풀이 아닌 Ceph 풀 **409** `ceph_pool_foreign`, 이레이저 코딩 풀(데이터 풀, 또는 EC 풀의 자리 바꾸기 — 메타 풀의
    size·min_size는 바꿀 수 있다) **409** `ceph_pool_erasure`, 바꿀 것이 없음·size 1~3 밖·min_size 1~size 밖·size가 자리 수보다 큼 **400**,
    그 장치 종류의 up OSD 없음 **409** `ceph_not_ready`, 같은 풀의 바꾸기가 돌고 있음 **409** `ceph_busy`. min_size가 새로 1이 되면(size 2의
    기본 셈 포함) `allow_min_size_one`(CLI `--allow-min-size-one`, 웹 확인 상자)이 있어야 한다(**409** `ceph_min_size_one`) — 사본 하나만
    남아도 쓰기를 받아 그 사본을 잃으면 데이터를 잃는다.
- **비밀.** Ceph 키(mon·admin·bootstrap-osd·클라이언트)는 API가 만들어 **Raft에 둔다**(강제 차단 BMC 비밀번호와 같다 — Raft 저장소와 그
  백업에 키가 있다). API 응답·watch에는 나가지 않는다. 노드의 클라이언트 키 `client.orbivisor`는 `profile rbd`(mon·osd·mgr)뿐이고
  admin 키는 mon·mgr 노드에만 둔다. Ceph 설정을 쓰는 것은 admin뿐이고 상태 읽기는 모든 역할이다.
- **파일 위치.** 모든 비위트니스 노드에 클라이언트 설정 `/etc/orbivisor/ceph/ceph.conf`와 `ceph.client.orbivisor.keyring`(0600,
  `[ceph] client_dir`)을 쓰고 mon이 바뀌면 고친다. 등록하는 RBD 풀은 사용자 `orbivisor`, conf `/etc/orbivisor/ceph/ceph.conf`라 **`/etc/ceph`를
  쓰는 바깥 Ceph RBD 풀과 같은 노드에서 함께 쓸 수 있다.** 풀의 conf 경로는 풀 Task를 돈 노드의 `{client_dir}/ceph.conf`이고 모든 노드가
  그 경로로 붙으므로 **`[ceph] client_dir`은 모든 노드에서 같아야 한다.** `/etc/ceph/ceph.conf`(첫 줄 `# managed by orbivisord; edits are
  overwritten`)는 mon·mgr·OSD 노드에만, admin 키링은 mon·mgr 노드에만 쓴다(OSD만 있는 노드는 OSD가 up인지를 `client.orbivisor`로 본다).
  표시 없는 `/etc/ceph/ceph.conf`가 이미 있거나 `/var/lib/ceph/{mon,mgr,osd}`에 다른 fsid의 데몬이, `/var/lib/ceph/{fsid}/`(cephadm)가
  있으면 그 노드의 Ceph Task는 아무것도 바꾸기 전에 실패한다("…not written by Orbivisor (another Ceph cluster?);
  Orbivisor does not adopt an existing Ceph — use it as an rbd storage pool instead, or move the file away").
- **상태 보기.** `ceph status`·웹·`GET /api/v1/ceph/status`는 Raft가 아니라 mon 노드에서 그때그때 읽는다(이 노드가 mon이면 직접,
  아니면 온라인 mon 노드에 함께 노드 사이 RPC로 물어 먼저 온 답, `[ceph] status_cache_secs` 5초 캐시 — 읽지 못한 것도 그동안 두어 닿지
  않는 mon을 요청마다 기다리지 않음, `?refresh=true`). 읽지 못하면 마지막 보고서를 `stale`과
  오류로 보이고(CLI "warning: Ceph status from 40s ago: …", 웹 경고 띠), 그것도 없으면 **503** `ceph_unreachable`이다. Raft의 Ceph
  리소스(`GET /api/v1/ceph`)는 fsid·망·mon·mgr·OSD 노드·판·부트스트랩 오류만 담는다.
- **HA 검사와의 관계.** 관리 RBD 풀의 [HA 상태 검사](ha.md#ha-상태-검사) 풀 경로 검사는 다른 RBD 풀처럼 `client.orbivisor`·관리 conf로
  `rados stat`을 한다. Ceph 전체가 멈추면 모든 노드의 검사가 함께 실패하고 과반 보호가 VM을 옮기지 않는다. 상태 화면은 HA 검사를
  대신하지 않는다.
- **실패 뒤 다시 하기.** 단계마다 지금 상태를 보고 건너뛰므로(설치됨·설정 같음·mon 저장소 있음·유닛 active·정족수에 듦) 같은 명령을
  다시 부르면 이어서 한다. 부트스트랩이 실패하면 `ceph status`·웹이 마지막 오류를 보이고, **같은 노드로** `ceph init`을 다시 부른다(다른
  노드는 **409** `ceph_exists` "Ceph is being set up on node \"node1\"; retry there"). 부트스트랩 노드가 지워졌거나 꺼져 있고 아직 mon이
  서지 않았으면 다른 노드로 `ceph init`을 부르면 그 노드로 옮겨(같은 fsid·키) 다시 한다(웹 상태 화면의 "재시도"도 그때 온라인 노드를
  고르게 한다). 옛 노드의 끝나지 않은 Ceph Task는 실패로 끝나고, 이미 돌던 부트스트랩 Task는 옮겨 간 것을 보고 mon을 만들기 전에(또는
  Raft에 쓰기 전에) 멈춘다. 옛 노드가 돌아오면 그 노드의 `ceph-mon@…`을 멈추고 `/var/lib/ceph/mon/ceph-…`와 `/etc/ceph/ceph.conf`를 치운다
  — 그 노드에 나중에 mon을 더하면 남은 부트스트랩 저장소를 쓰지 않고 "…abandoned Ceph bootstrap…; systemctl disable --now ceph-mon@X; mv
  …"로 실패한다. 첫 mon이 선 뒤 아직 준비(`ready`)되기 전에 부트스트랩 노드를 영영 잃었으면 그 노드를 `cluster remove-node`로 빼서(Raft의
  mon 기록이 빈다) 다른 노드로 `ceph init`을 다시 부른다. **준비된 클러스터의 mon 노드를 모두 잃으면 Orbivisor는 다시 세우지 않는다**
  (**409** `ceph_exists` — mon을 손으로 되살리거나 Raft의 Ceph 기록을 손으로 지워야 한다). `lvm create`가 도중에 멈춰 켤 수 없는 OSD는
  오류가 손으로 치우는 명령(`ceph osd purge N --yes-i-really-mean-it; ceph-volume lvm zap --destroy DEV`)을 알린다. orbivisord가 다시 시작해 끊긴 Task도 다시
  부르면 이어진다.
- **노드 빼기.** mon·mgr·OSD가 있던 노드를 `cluster remove-node`(웹 "클러스터에서 빼기")로 빼면 Orbivisor의 Ceph 기록(mon·mgr·OSD 노드)
  에서도 빠진다. Ceph 쪽은 바꾸지 않으므로 응답(CLI는 stderr의 `warning:`, 웹은 알림)이 알리는 대로 손으로 치운다: `ceph mon remove
  NAME`, `ceph osd purge ID --yes-i-really-mean-it`, `ceph auth del mgr.NAME`.
- **빼기와 디스크 바꾸기(계획 130-2).** 모두 admin만, 그 노드의 Task로 돌고 다시 불러도 이어진다(이미 된 단계는 건너뜀). 노드가 알리는
  기능 `ceph-lifecycle`이 모든 노드에 있어야 한다(없으면 **409** `cluster_upgrading`).

  ```bash
  orbivisorctl ceph osd remove 3            # out → 데이터가 다 옮겨질 때까지(safe-to-destroy) → 멈춤 → purge. 터미널이면 osd.3을 쳐서 확인
  orbivisorctl ceph osd remove 3 --zap      # 뺀 뒤 그 OSD의 LV를 지운다(디스크를 다시 쓸 때)
  orbivisorctl ceph osd replace 3 /dev/sdd  # 데이터를 옮긴 뒤 destroy(번호 유지) → 옛 LV 지움 → 새 디스크에 osd.3으로 다시 만듦
  orbivisorctl ceph mon remove node3        # 남는 mon으로 정족수가 서는지 Ceph(mon ok-to-rm)가 본 뒤 뺀다
  orbivisorctl ceph mgr remove node2        # 마지막 mgr은 --force
  ```

  - OSD는 지금 읽은 Ceph 상태에서 찾고(없으면 **404**) 그 노드는 CRUSH 호스트 이름이 노드 이름이거나 OSD 주소가 노드 주소인 것이다(아니면,
    또는 둘이 다른 노드를 가리키거나 그 주소를 여러 노드가 가지면 **409** `ceph_unknown_host`). 바꾸기는 옛 OSD를 빼기 전에 새 디스크를
    다시 본다. 그 OSD가 호스트의 마지막 up OSD이고 남는 호스트 수가 어느 풀의 복제 수보다 적으면 데이터가 영영 옮겨지지
    않으므로 **409** `ceph_not_safe`다. 데이터가 30분(기다림 한도의 여섯 배) 동안 더 옮겨지지 않으면 Task가 실패하고 다시 부르면 이어서
    기다린다. out·purge 같은 관리 일은 admin 키가 있는 mon 노드가 한다(OSD 노드는 노드 사이 RPC `CephAdmin`으로 부탁한다 — 정해진 일만 받고
    admin 키는 mon·mgr 노드를 떠나지 않는다). 지우기는 그 OSD의 id·fsid로만 한다(`ceph-volume lvm zap --destroy --osd-id N --osd-fsid F`).
    바꾸기의 새 디스크는 OSD 더하기와 같은 규칙이다(비어 있지 않으면 `--wipe`, 터미널이면 확인).
  - mon: 마지막 mon은 빼지 않는다(**409** `ceph_limit`). 셋 이상에서 셋 아래로 줄이면 `--force`가 있어야 하고(**409** `ceph_limit`), 남는 mon
    가운데 정족수 밖의 것이 있으면 **409** `ceph_not_safe`다. 뺀 mon의 저장소는 지우지 않고 `/var/lib/ceph/mon/ceph-NAME.removed-초`로 옮긴다.
  - mgr: 키(`mgr.NAME`)를 지우고 디렉터리를 `.removed-초`로 옮긴다. mon도 mgr도 남지 않은 노드는 admin 키링을 지운다.
  - 웹: Ceph 상태의 OSD·모니터 표와 매니저 목록 행의 ⋯ 메뉴(디스크 바꾸기·빼기). 이름을 다시 쳐서 확인한다.
- **유지보수와 Ceph(계획 130-3).** 노드가 알리는 기능 `ceph-maintenance`가 모든 노드에 있을 때 켜진다.
  - Ceph 데몬(mon·OSD·MDS)이 있는 노드를 유지보수로 바꾸거나 비우기 전에 Ceph에 묻는다(`ceph osd ok-to-stop 그 노드의 OSD`,
    `ceph mon ok-to-stop 그 mon`, `ceph mds ok-to-stop 그 MDS`). 지금 멈추면 PG나 파일 시스템이 멈추거나 정족수를 잃는다고 하면 **409** `ceph_not_ok_to_stop`(Ceph의 까닭 그대로)이다.
    Ceph 상태를 읽지 못해도 같은 409다. 복구가 끝나기를 기다리거나 그래도 하려면 `--force`(웹은 대화상자의 "그래도 하기" 상자, 감사
    기록에 `(force)`). 이미 유지보수 중인 노드의 OSD도 함께 묻는다(둘이 따로는 괜찮아도 함께는 안 될 수 있다). DPM도 묻는다(안 된다고
    하면 그 노드를 재우지 않는다). 호스트 종료 정책(노드가 어차피 꺼질 때)은 묻지 않는다. `PUT /nodes/{key}?force=true`의 `force`는 호스트
    자원 확인과 Ceph 확인을 함께 넘긴다.

    ```bash
    orbivisorctl node maintenance node2 on           # Ceph가 안 된다고 하면 409 ceph_not_ok_to_stop
    orbivisorctl node maintenance node2 on --force   # 그래도 들어간다
    orbivisorctl node drain node2 --force
    ```

  - 유지보수 중인 OSD 노드의 CRUSH 호스트에는 `noout`이 걸린다(`ceph osd set-group noout HOST` — 그 노드의 OSD가 잠시 꺼져도 out 되어
    데이터를 옮기기 시작하지 않게). 온라인 mon 노드 가운데 하나(id가 가장 작은 것)가 20초마다와 노드가 바뀔 때 맞추고, 유지보수가
    끝나면 푼다. 들어가는 길(비우기·DPM·클러스터 업그레이드)이 어디든 같다. Orbivisor가 건 것만 `Ceph` 상태(`GET /ceph`의 `noout`)에
    적고 그것만 푼다 — 사람이 건 noout은 건드리지 않는다. 유지보수가 길어지면 그동안 그 노드의 데이터는 사본이 모자란 채다.
  - **차례로 다시 시작·올리기.** `orbivisorctl ceph restart [--upgrade]`(웹: Ceph 화면 머리의 "차례로 다시 시작"). mon 노드의 Task 하나가
    모니터 노드마다(정족수가 다 설 때까지) → 매니저 노드마다 → OSD 노드마다(PG가 모두 active+clean일 때 `noout`을 걸고 그 노드의 OSD를
    하나씩 다시 켜 up을 기다리고 풀고, 다시 active+clean을 기다림) → CephFS가 있으면 MDS 노드마다(standby부터, active는 맨 뒤) 한 노드씩 한다. 다른 노드의 일은 그 노드의 하위 Task
    `ceph-node-restart`가 한다. `--upgrade`면 노드마다 처음 다시 켜기 전에 Ceph 꾸러미(이름이 `ceph`로 시작하는 것 — QEMU·LVM은 올리지
    않음)를 저장소의 새 판으로 올리고(`apt-get install --only-upgrade`, RHEL은 `dnf upgrade`) 끝나면 `Ceph`의 판을 적는다. 시작할 때
    HEALTH_ERR이면 **409** `ceph_not_healthy`, 데몬 노드가 꺼져 있으면 **409**, mon·mgr Task와 한 번에 하나(**409** `ceph_busy`). 실패하면
    그 자리에서 멈추고 걸었던 noout은 푼다. 다시 하면 처음부터 한다(이미 다시 켠 노드도 다시). Task를 돌리던 노드가 그 사이에 죽으면
    noout이 남을 수 있다 — `ceph osd dump | grep noout`으로 보고 `ceph osd unset-group noout HOST`로 푼다. CLI는 `ceph`를 쳐서
    확인한다(`--yes`).
  - mon이 하나뿐이면 그 mon을 다시 켜는 동안 Ceph가 잠시 멈춘다(VM I/O도 잠시 멈춤). 큰 판(예: 18 → 19) 올리기는 저장소 주소부터
    바꿔야 하고, 끝난 뒤의 `ceph osd require-osd-release`는 사람이 한다. [노드 업그레이드](getting-started.md#업데이트)의
    `apt-get dist-upgrade`도 Ceph 꾸러미를 올리지만 데몬은 다시 켜지 않는다 — 그 뒤 `orbivisorctl ceph restart`로 다시 켠다.
- **복구와 노드 장애 대비(계획 130-5).** 상태(웹·`orbivisorctl ceph status`)는 다음을 함께 보인다.
  - **복구.** 사본이 모자라거나 자리를 옮길 객체가 있으면 "복구" 막대와 사본 모자람·자리 옮김 비율, 잃은 객체(unfound), 지금 속도,
    **남은 시간**(남은 객체 ÷ 지금 초당 객체 — 속도가 바뀌면 달라지는 어림)을 보인다. CLI는 `recovery: 5.0% degraded (300/6000),
    1.0% misplaced, 4.0MiB/s, about 3m left` 줄이다.
  - **OSD 지연·사용률.** OSD 표의 "지연"은 `ceph osd perf`의 commit 지연(ms), 사용 칸에 비율(%)을 붙인다. `osd perf`를 못 읽으면 지연만
    "—"이고 상태는 그대로 보인다. CLI `ceph osd list`의 `LATENCY` 칸.
  - **노드 하나를 잃으면.** 웹 health 아래 한 줄: 원래 용량이 가장 큰 노드를 잃었을 때 다시 맞춘 뒤의 사용률(지금 쓴 양 ÷ 남은 up·in
    OSD 용량)과, 사본·조각 수(풀 size, EC는 k+m)가 남은 노드 수보다 커서 다시 만들 자리가 없는 풀을 적는다. 사용률이 85%(Ceph 가득 참
    경고) 이상이거나 그런 풀이 있으면 경고색, 아니면 "다시 맞출 자리가 있습니다"다. 장애 영역 host 기준의 어림이다(장애 영역 osd 풀은
    남은 노드의 OSD로 다시 맞출 수 있다).
- **랙·줄·방 장애 영역(계획 131-2).** 노드 레이블 `room`·`row`·`rack`(클러스터 맵이 쓰는 그 레이블 — `orbivisorctl node label NODE rack=r1`)으로
  CRUSH 계층 `default → room → row → rack → host`를 짓는다(레이블이 있는 층만). 노드가 알리는 기능 `ceph-crush-topology`가 모든 노드에 있어야 한다.

  ```bash
  orbivisorctl node label node1 rack=r1
  orbivisorctl ceph crush               # 호스트마다 지금 자리 → 레이블이 원하는 자리, 짓지 못하는 까닭
  orbivisorctl ceph crush apply         # 맞추기(확인) — Task ceph-crush-sync
  orbivisorctl ceph pool create db --failure-domain rack
  ```

  - `GET /api/v1/ceph/crush`(읽기): OSD가 있는 CRUSH 호스트마다 노드, 지금 자리(`osd tree`의 조상), 원하는 자리, 옮길지, 그리고 짓지 못하는
    까닭(레이블 값이 Ceph 버킷 이름 규칙 `[A-Za-z0-9._-]` 1~64자 밖, 같은 이름이 다른 층이나 CRUSH 호스트 이름과 겹침, 같은 버킷이 다른 부모 아래).
    Orbivisor 노드로 찾지 못한 호스트는 그대로 둔다.
  - `POST /api/v1/ceph/crush`(admin): 까닭이 하나라도 있으면 **409** `ceph_crush_invalid`(하나도 바꾸지 않음), 옮길 것이 없으면 **409**
    `ceph_crush_in_sync`, 아니면 mon 노드의 Task `ceph-crush-sync`가 버킷을 만들고(`ceph osd crush add-bucket NAME TYPE`) 위에서 아래로 바로 위
    부모 밑에 둔 뒤(`ceph osd crush move NAME TYPE=PARENT`, 맨 위는 `root=default`) 호스트를 옮긴다. 레이블을 지운 호스트는 `root=default`로
    돌아간다. 빈 버킷은 지우지 않는다. 호스트를 옮기면 그 위 층을 장애 영역으로 쓰는 풀의 데이터가 다시 놓인다.
  - 장애 영역 `rack`·`row`·`room`은 풀 만들기(`--failure-domain rack`)와 정책 바꾸기에 쓸 수 있다. 자리 수는 장치 종류가 맞는 up·in OSD가 있는 그
    층 버킷 수다(그 층 아래에 있지 않은 호스트의 OSD는 세지 않는다). 섞인 판에서는 409 `cluster_upgrading`.
  - 웹: Ceph 화면 "랙 배치" 칸(호스트마다 지금 → 레이블, 까닭, "레이블에 맞추기"), 풀 만들기·정책 바꾸기의 장애 영역에 랙·줄·방.
  - OSD를 더할 때 Ceph(`osd_crush_update_on_start`)는 새 호스트를 `root=default`에 둔다. 상태가 어긋남은 "랙 배치"에 보이고 맞추기로 옮긴다.
- **클라이언트 키 교체(계획 131-3).** 노드가 RBD 풀에 붙는 Orbivisor 클라이언트 키를 바꾼다. 한 Ceph 이름에는 키가 하나뿐이고 켜져 있는 QEMU는
  켤 때 읽은 키를 메모리에 두므로, 세대마다 새 이름을 쓴다: `client.orbivisor`(처음) → `client.orbivisor-1` → … (같은 caps `profile rbd`).
  노드가 알리는 기능 `ceph-key-rotation`이 모든 노드에 있어야 한다.

  ```bash
  orbivisorctl ceph key rotate          # 새 이름·키로 바꾼다(확인)
  orbivisorctl ceph key                 # client: client.orbivisor-1, old: client.orbivisor (not revoked)
  orbivisorctl ceph key revoke          # 옛 이름으로 붙은 세션이 없으면 옛 키를 지운다
  ```

  - `POST /api/v1/ceph/keys/rotate`(admin) → mon 노드의 Task `ceph-key-rotate`: ① 새 키를 만들어 Raft에 적고 Ceph에 넣는다(`ceph auth import -i`
    0600 임시 파일 — 명령 줄에 키가 없다) ② 모든 노드의 에이전트가 키링(`/etc/orbivisor/ceph/ceph.client.orbivisor.keyring` — 지금·새·옛 키가
    모두 들어 있고 conf는 `[client]` 칸 하나)에 새 키를 쓰고 노드 상태 `ceph_key_gen`으로 알릴 때까지 기다린다(온라인 비위트니스 노드, 10분 —
    넘으면 그 노드를 알리고 실패, 다시 부르면 같은 키로 이어서 한다) ③ 지금 키를 새 키로 바꾸고 옛 키를 "옛 키"로 남기며, 관리 conf를 쓰는 RBD
    풀의 사용자(옛 이름)를 새 이름으로 바꾼다. 이 뒤로 켜는 VM·라이브 마이그레이션의 받는 쪽·볼륨 명령은 새 이름을 쓴다. 이미 켜진 VM은 옛 이름으로
    그대로 돈다.
  - `POST /api/v1/ceph/keys/revoke {force}`(admin) → Task `ceph-key-revoke`: mon마다 `ceph tell mon.NAME sessions`로 옛 이름으로 붙은 클라이언트가
    있는지 보고, 있으면 그 주소를 담아 실패한다(그 VM을 다시 켜거나 다른 노드로 옮긴 뒤 다시). 없으면 `ceph auth del`로 지우고 노드 키링에서도
    뺀다. `force`는 세션 확인을 넘긴다(감사 기록에 남음 — 옛 이름으로 도는 VM은 다음 mon 다시 붙기에서 디스크를 잃는다). 옛 키가 없으면 **409**
    `ceph_no_old_key`, 키 Task가 돌고 있으면 **409** `ceph_busy`.
  - 옛 키는 지우기 전까지 유효하다(노드 키링에도 있다) — 키가 샜다면 VM을 옮기거나 다시 켠 뒤 바로 지운다. `GET /ceph`는 키 없이 지금 이름·세대와
    옛 이름·바꾼 시각만 보인다. 웹: Ceph 화면 "클라이언트 키" 줄(키 바꾸기, 옛 키 지우기).
  - admin·mon·bootstrap-osd 키는 바꾸지 않는다.
- **넣지 않은 것.** RGW, RBD 미러링 DR, 바깥 Ceph 넘겨받기, admin·mon 키 교체, 빈 CRUSH 버킷 지우기, 이레이저 코딩 풀의 k+m·자리 바꾸기, Orbivisor 풀을 지울 때
  Ceph 풀 지우기, Ceph 클러스터 지우기. 지금은 `ceph` 명령으로 손으로 한다(mon 노드의 `/etc/ceph`에 admin 키링이 있다).

## Ceph RBD 풀

**Ceph RBD 풀**(`--rbd POOL[/NAMESPACE]`)은 Ceph 클러스터의 풀(과 그 안의 RBD 네임스페이스)이다. 볼륨마다 raw RBD
이미지 `opl-{볼륨 id}`를 만들고(`--image-format 2`) QEMU가 `rbd` 블록 드라이버로 Ceph에 직접 붙는다(커널 매핑
`rbd map`을 하지 않으므로 노드에 블록 장치가 생기지 않는다). 모든 노드가 같은 이미지를 보는 **공유 풀**이다. 스냅샷
규칙과 실행 중 스냅샷의 짧은 멈춤은 [LVM-thin 풀](#lvm-thin-풀)과 같다. 다른 점만 적는다.
Ceph 클러스터를 Orbivisor가 노드에 설치·구성하고 풀까지 등록하게 하려면 [Ceph 자동 구성](#ceph-자동-구성)을 쓴다(이 절은
관리자가 이미 운영하는 바깥 Ceph를 쓰는 길이다).

```bash
# Ceph 클러스터와 풀은 관리자가 미리 만든다(Orbivisor는 만들지 않는다).
ceph osd pool create rbd && rbd pool init rbd
# 노드마다: rbd·ceph 명령과 QEMU의 rbd 블록 드라이버, ceph.conf와 키링
sudo apt install ceph-common qemu-block-extra
sudo cp ceph.conf ceph.client.admin.keyring /etc/ceph/
orbivisorctl pool create ceph --rbd rbd              # client.admin, /etc/ceph/ceph.conf
orbivisorctl pool create vms --rbd rbd/opl --rbd-user opl --rbd-conf /etc/ceph/opl.conf  # 네임스페이스·사용자·conf
orbivisorctl volume create db --pool ceph --size 20G  # --format을 생략하면 raw
orbivisorctl pool get ceph                           # 노드별 준비·Ceph 풀 크기·남은 공간·오류, user·conf
```

- **공유, raw만.** VM은 풀이 준비된 어느 노드에서나 돈다(볼륨을 만든 노드에 묶이지 않는다). `--shared`는 필요 없고
  함께 쓸 수 없으며 API의 `"shared": false`는 **400** `invalid_request`("rbd pools are always shared")다. 쓸 노드는
  `--node`로 정한다(생략하면 모든 노드). 볼륨은 raw이고 qcow2 볼륨을 만들거나 가져오면 **400**("rbd pools hold raw
  volumes"). `orbivisorctl`·웹·API 가져오기는 형식을 생략하면 raw로 정한다. 볼륨 크기는 1 MiB 배수로 올린다.
- **이름과 접속.** Ceph 풀·네임스페이스·사용자는 `A-Za-z0-9_.-`의 1–63자이고 `-`로 시작하지 않는다. 사용자는
  `client.` 없이 적는다(`client.opl`이 아니라 `opl`. 생략하면 `admin`. `client.`로 시작하면 **400** "write the Ceph user
  without client."). `--rbd-conf`는 노드의 ceph.conf 절대
  경로이고(제어 문자·`,`·`:`·`=` 없이, 생략하면 Ceph 기본 `/etc/ceph/ceph.conf`) 키링은 그 conf가 가리키는 곳(기본
  `/etc/ceph/ceph.client.{사용자}.keyring`)에 노드마다 둔다. orbivisord와 orbivisord가 띄우는 QEMU가 같은 사용자로 읽는다. 사용자는
  그 풀의 이미지를 만들고 지우고 스냅샷할 수 있어야 하고 `ceph df`를 읽을 수 있어야 한다. `admin`이 아닌 사용자는
  `ceph auth get-or-create client.opl mon 'profile rbd' osd 'profile rbd pool=rbd' mgr 'profile rbd pool=rbd'`로
  만든다(CI가 이 caps의 사용자로 네임스페이스와 명시적 conf를 써서 시험한다).
- **업그레이드 먼저.** RBD 풀을 만들기 전에 클러스터의 모든 노드를 이 기능이 있는 버전으로 올린다(예전 orbivisord는
  모르는 종류의 풀을 읽지 못한다).
- **노드별 상태.** orbivisord는 먼저 VM을 띄우는 QEMU에 rbd 블록 드라이버가 있는지 한 번 본다(없으면 `"qemu has no rbd
  block driver"` — Ubuntu는 `qemu-block-extra`). 그다음 15초마다 `rbd ls`로 풀(네임스페이스)에 닿는지 보고
  `ceph df detail`에서 그 풀의 `max_avail`+`stored`를 크기로, `max_avail`을 남은 공간으로 알린다(Ceph 풀에 바이트
  할당량이 있으면 남은 공간은 할당량에서 `stored`를 뺀 것까지다. 같은 Ceph 풀을 네임스페이스만 달리해 여러 Orbivisor 풀이
  나눠 쓰면 각 풀이 Ceph 풀 전체의 크기·남은 공간을 보인다. 합쳐 10초 제한,
  넘으면 `"rbd timed out"`). 실패하면 `rbd`·`ceph`의 오류 첫 줄이 이유로 남고, 준비됐다고 알린 노드에만 VM과
  볼륨 작업이 간다. RBD 명령은 `LC_ALL=C`로 부르고 하나에 60초(이미지를 지우는 `rbd snap purge`·`rbd rm`과 되돌리는
  `rbd snap rollback`은 이미지 크기에 따라 오래 걸리므로 600초)를 넘으면 실패로 본다. LVM처럼 읽기 말고 바꾸는 명령은
  죽이지 않고 뒤에서 끝나게 두며, 그동안 이 노드에서 같은 이미지를 바꾸는 명령은 띄우지 않고 잠시 뒤 다시 시도할
  오류로 끝낸다. 이 표시는 노드마다 따로이므로 RBD 볼륨의 만들기·지우기·크기 늘리기(쓰는 VM이 없을 때) Task는 요청을
  받은 노드가 아니라 늘 풀이 준비된 온라인 노드 가운데 id가 가장 작은 노드가 한다.
- **macOS 미지원.** Homebrew QEMU에는 rbd 드라이버가 없다. macOS 노드는 "rbd pools are not supported on macOS"로
  알리고, 그 노드에 놓인 RBD 디스크의 VM은 이유와 함께 꺼진다.
- **VM 시작.** 활성화할 것이 없고 이미지가 있는지(`rbd info`)만 본다. 이미지가 없으면 VM을 이유와 함께 끄고,
  Ceph에 닿지 않는 등 `rbd`가 실패하면 끄지 않고 잠시 뒤 다시 시도한다. 이 노드에서 그 이미지를 바꾸는 명령(시간을
  넘긴 되돌리기 등)이 아직 돌고 있어도 잠시 뒤 다시 시도한다.
- **스냅샷.** VM 스냅샷은 RBD 스냅샷 `opl-{볼륨 id}@{스냅샷 id}`다. VM의 디스크는 모두 qcow2이거나 모두
  LVM-thin이거나 모두 ZFS이거나 모두 RBD여야 한다(블록 풀끼리 섞여도 **409** "disks use different snapshot
  methods"). 메모리 스냅샷은 없다(`memory: true`면 **409**, 예약은 디스크만). 실행 중인 VM은 LVM-thin처럼 잠깐
  멈추고 디스크를 하나씩 찍는다(RBD에는 여러 이미지의 원자적 스냅샷이 없지만 VM이 멈춘 동안 찍으므로 VM에게는
  한 시점이다). 스냅샷 지우기는 VM이 돌고 있어도 된다. 찍기가 시간을 넘겨 남긴 스냅샷은 LVM-thin처럼 뒤에서 다시
  지우고, 남은 것은 orbivisord가 시작할 때와 그 뒤 30분마다 지운다. 공유 풀이므로 이 정리는 풀을 쓸 수 있는 온라인 노드
  가운데 id가 가장 작은 노드 하나가 맡고, 다른 노드가 막 찍은 스냅샷을 건드리지 않게 만든 지 30분이 지난 것만
  지운다.
- **아무 스냅샷으로나 되돌린다.** ZFS와 달리 더 오래된 스냅샷으로도 되돌릴 수 있고 그 뒤의 스냅샷은 남는다(다시
  더 최근 스냅샷으로 갈 수 있다). 되돌리기는 지금처럼 VM을 강제로 끈 뒤 `rbd snap rollback`을 한다. 이미지를 연
  클라이언트(다른 노드의 QEMU 등)가 있으면 잠시 뒤 다시 해 볼 오류로 끝난다.
- **지우기·복제·크기.** 볼륨을 지우면 이미지를 스냅샷과 함께 지운다(`rbd snap purge`, `rbd rm`). 이미지를 연
  클라이언트가 있으면(`rbd status`) 스냅샷도 지우지 않고 잠시 뒤 다시 해 볼 오류로 끝난다. 시간을 넘긴 만들기가 아직 돌고 있어 이미지가 없으면 볼륨을 지운 것으로 보지 않고 잠시 뒤 다시 해 본다.
  풀을 지워도 Orbivisor 리소스만 지우고 Ceph 풀과 그 안의 다른 이미지는 그대로 둔다. 복제·복사는 `rbd clone`이 아니라
  `qemu-img convert`로 하는 전체 복사다(QEMU의 rbd 드라이버로 사용자·conf·네임스페이스를 넘긴다). 스냅샷에서
  복제하면 그 RBD 스냅샷을 읽어 대상 풀이 블록 풀(RBD·LVM-thin·ZFS)이면 raw, 디렉터리·NFS 풀이면 qcow2로 만들고,
  대상은 스냅샷 때의 크기로 만든다. 크기 늘리기는 실행 중이어도 되고 `rbd resize` 뒤 QEMU에 새 크기를 알린다(이미
  그 크기 이상이면 건너뛴다).
- **Ceph 풀이 가득 차면** 게스트의 쓰기가 실패한다(이미지는 thin이다). `orbivisorctl pool get`의 남은 공간을 보고
  관리자가 Ceph 클러스터를 늘린다.

## CephFS(계획 194, 기능 `ceph-fs`)

**CephFS 풀**(`--cephfs FS[:/폴더]`)은 Ceph의 파일 시스템을 노드마다 커널 클라이언트로 마운트한 **공유 파일 풀**이다. NFS 풀처럼 qcow2·raw
디스크, ISO 이미지, 백업, 내보내기, 가져오기 폴더를 둔다. NFS 장비가 따로 없어도 된다. VM 디스크만 둘 거라면 같은 Ceph의
[RBD 풀](#ceph-rbd-풀)이 낫다(파일 시스템 한 겹이 없어 빠르다).

**Orbivisor가 관리하는 Ceph**라면 한 번에 만든다. 메타데이터 서버(MDS), 파일 시스템, 마운트 키, 스토리지 풀까지 Task 하나다.

```bash
orbivisorctl ceph fs create                         # 이름 files, MDS는 여유 메모리가 많은 노드 둘(하나 active, 하나 standby)
orbivisorctl ceph fs create docs --mds node1 --mds node2 --size 3 --device-class ssd
orbivisorctl ceph mds add node3                     # standby를 하나 더
orbivisorctl ceph mds remove node3                  # 마지막 standby면 --force, 이어받을 MDS가 없으면 Ceph가 거절한다
orbivisorctl ceph status                            # fs: 줄에 active·standby·붙은 클라이언트·사용량
```

웹은 Ceph 화면의 **파일 시스템 생성**과 **MDS 추가**다. 같은 화면의 파일 시스템 칸이 상태, 사용량, MDS마다의 상태(활성·대기·응답 없음)를
보인다.

- **MDS가 둘 이상이어야 한다.** 하나뿐이면 그 노드가 꺼질 때 파일 시스템이 멈춘다. 대기 MDS가 없으면 화면과 경보
  `default-ceph-fs-no-standby`가, 활성 MDS가 없으면 `default-ceph-fs-down`이 알린다([기본 규칙](cluster.md)). MDS 노드의 유지보수·비우기는
  이어받을 MDS가 없으면 거절하고, 차례로 다시 시작은 대기 MDS부터 한다.
- **사본.** 메타데이터 풀 `{이름}-meta`와 데이터 풀 `{이름}-data`를 복제로 만든다(복제 수·장치 종류·장애 영역은 RBD 풀 만들기와 같다). 이레이저
  코딩은 되지 않는다(**400** `ceph_fs_policy`). 파일 시스템은 Ceph 클러스터에 하나다(**409** `ceph_fs_exists`). 도중에 실패하면 같은 이름으로 다시
  부른다 — 멈춘 단계부터 이어서 한다.
- **키.** 마운트에는 따로 만든 `client.orbivisor-fs`를 쓴다. 노드의 root만 읽고 QEMU에는 주지 않는다. 스냅샷과 할당량을 바꿀 권한은 없다.
  키는 명령 줄·로그·API 응답에 나오지 않는다.
- **RBD 키의 권한이 좁아진다.** 파일 시스템을 만들기 전에 `client.orbivisor`의 권한을 "모든 풀"에서 "RBD 풀마다"로 바꾼다. 그러지 않으면 QEMU가
  쥔 키로 파일 시스템의 객체를 바로 읽을 수 있다. 좁히지 못하면 파일 시스템을 만들지 않는다. Ceph는 이미 붙은 연결에는 붙을 때의 권한을 계속
  주므로, **그 전부터 켜져 있던 VM은 실시간 마이그레이션하거나 껐다 켤 때까지 옛 권한을 쥔다.** Ceph 화면과 `ceph status`가 그런 VM을
  알린다.
- **키 교체.** [클라이언트 키 교체](#ceph-자동-구성)는 마운트 키도 함께 바꾼다. 커널은 마운트한 채로 사용자를 바꾸지 못하므로 노드가 유지보수에
  들어갈 때 새 키로 다시 마운트한다. 옛 이름으로 붙은 노드가 남아 있으면 옛 키 지우기를 거절한다.
- **마운트.** 늘 `nosuid,nodev,noexec,recover_session=clean`이 붙는다. 네트워크가 오래 끊겨 MDS가 노드를 쫓아내면 다시 이어질 때 저절로
  되살아난다. 그 노드에서 아직 못 보낸 쓰기는 버려지고, 그 풀의 디스크를 쓰던 VM은 디스크 오류로 멈추므로 다시 켠다.
- **커널.** Ceph 19.2.9부터 새 클러스터는 키 형식 `aes256k`만 받는다. 커널이 모르면 그 노드의 풀 상태가 "this node's kernel does not know the Ceph
  key type aes256k; update the kernel"로 알리고, 배치가 그 노드를 뺀다(Rocky 10의 6.12는 안다).

**바깥 Ceph**의 파일 시스템은 스토리지 풀로 바로 등록한다. 파일 시스템과 사용자는 관리자가 미리 만든다.

```bash
ceph fs authorize files client.opl / rw                     # Ceph에서: 사용자와 권한
sudo dnf install ceph-common                                # 노드마다: mount.ceph
sudo cp ceph.conf ceph.client.opl.keyring /etc/ceph/        # 노드마다
orbivisorctl pool create files --cephfs files:/orbivisor --cephfs-user opl    # 폴더는 미리 만들어 둔다
```

사용자를 생략하면 `admin`, `--cephfs-conf`를 생략하면 `/etc/ceph/ceph.conf`다. conf와 같은 폴더에 키만 든 `ceph.client.{사용자}.secret`(0600)이 있으면 그것을
쓰고, 없으면 키링에서 읽는다. 바깥 Ceph의 MDS와 권한은 Orbivisor가 보지 않는다.

## VM 공유 폴더(계획 194, 기능 `shared-folders`)

CephFS나 NFS 풀에 만든 폴더 하나를 **여러 VM에 동시에** 붙인다(virtiofs). 게스트에 NFS 클라이언트나 네트워크 설정이 필요 없고, 파일을 쓰는 동안에도
VM을 다른 노드로 실시간 마이그레이션할 수 있다.

```bash
orbivisorctl share create docs --pool files --quota 100G --snapshot-every 6 --snapshot-keep 28
orbivisorctl vm share add web docs                 # 태그는 폴더 이름. 켜진 VM은 껐다 켜면 붙는다
orbivisorctl vm share add db docs --read-only      # 이 VM에서는 읽기만
orbivisorctl share snapshot create docs before-cleanup
```

웹은 **스토리지 › 공유 폴더**와 VM의 **하드웨어 › 공유 폴더**다. 게스트에서 쓰는 마운트 명령은 하드웨어 탭이 태그에 맞춰 보여 준다.

| 게스트 | 마운트 |
|---|---|
| Linux | `mount -t virtiofs docs /mnt/docs`, `/etc/fstab`에는 `docs /mnt/docs virtiofs nofail 0 0` |
| Windows | virtio-win의 VioFS 드라이버와 WinFsp를 깔고 `virtiofs.exe -t docs -m Z:`(이 명령은 실제 Windows 게스트에서 확인하지 않았다) |

**풀마다 되는 일**

| | Orbivisor가 만든 CephFS | 바깥 CephFS | NFS |
|---|---|---|---|
| 여러 VM에 붙이기·실시간 마이그레이션 | 예 | 예 | 예 |
| 크기 제한 | 예 | 아니요 | 아니요 |
| 스냅샷(손으로·일정), 게스트의 `.snap` | 예 | 아니요 | 아니요 |
| 게스트의 파일 주인 | 사용자마다 그대로 | 사용자마다 그대로 | 하나로 보임(기본 0:0, `--owner UID:GID`) |

- **스냅샷은 게스트가 스스로 꺼낸다.** 폴더의 `.snap/_<이름>_<번호>/`에 읽기 전용으로 보인다(번호는 Ceph가 붙인다. `ls .snap`으로 찾는다). 게스트의 root도 지우거나 바꾸지 못하므로 랜섬웨어가 파일을
  망가뜨려도 남는다. 일정은 1~168시간마다, 1~99개를 유지하고, 손으로 만든 스냅샷은 지우지 않는다. 한 폴더에 100개까지다.
- **VM 백업에는 들지 않는다.** 백업·복제·VM 스냅샷은 디스크만 담는다. 공유 폴더가 없는 클러스터에 되돌릴 때는 `--no-shares`로 빼고 되돌린다.
- **복제한 VM도 같은 폴더를 쓴다.** 그래서 복제하는 사람에게도 그 폴더의 `share.use`가 있어야 한다. 격리한 복구 시험의 VM은 폴더를 떼고 켠다.
- **setuid·setgid 비트는 켤 수 없다.** 게스트의 root가 `chmod u+s`나 `chmod g+s`를 해도 `Operation not permitted`다. 장치 파일도 만들 수 없다.
- **제한.** VM마다 4개까지. 강화 VM·기밀 VM·FT VM·컨테이너에는 붙일 수 없다. 메모리를 담는 스냅샷은 **409** `share_state_not_savable`, 다른
  클러스터로 옮기기는 **409** `share_attached`다. 붙인 VM이 있는 폴더는 지우지 못한다(**409** `share_in_use`).
- **권한.** 만들기·수정·지우기는 `storage.allocate`, 붙이기는 VM의 설정 권한과 그 폴더의 `share.use`다. 디스크 할당량이 있는 폴더에서는 크기
  제한이 꼭 있어야 한다(**409** `share_limit_required`).
- **같은 폴더를 붙인 VM끼리는 서로의 파일을 바꾸고 지울 수 있다.** 붙이는 화면이 이미 붙은 VM을 보인다. 서로 믿지 않는 VM에는 폴더를 따로 만든다.
- **크기 제한은 바이트만 센다.** 빈 파일을 끝없이 만드는 것은 막지 못한다. 믿지 않는 게스트에 붙였으면 Ceph의 메타데이터 풀 사용량을 함께 본다.
- **경보.** 크기 제한의 90 %를 넘으면 `default-share-nearly-full`, 폴더를 잇는 서비스가 끝나면 `default-share-failed`가 울린다. 뒤의 것은 VM을 껐다
  켜야 돌아온다(VM은 계속 돌고 그 폴더만 오류가 난다).

**노드에 필요한 것.** `virtiofsd` 1.13 이상(`dnf install virtiofsd`, Debian 계열은 `apt install virtiofsd`). 없거나 낮은 노드에는 공유 폴더가 있는 VM을
놓지 않고 까닭을 보인다. 꾸러미가 사용자 `orbivisor-share`를 만들고 `/etc/subuid`·`/etc/subgid`에 `orbivisor-share:2000000000:65536`을 더한다. 이 줄은
모든 노드에서 같아야 한다.

**노드를 어떻게 지키나.** 폴더마다 유닛 `opl-fs-<vm>-<n>.service` 하나가 `orbivisor-share`로 돈다. 네트워크가 없고 그 폴더만 본다. 게스트의 사용자
0~65535는 노드의 2000000000번부터로 옮겨지므로, 게스트의 root가 만든 파일도 노드의 root 것이 아니고 장치 파일은 만들 수 없다. QEMU는 그 소켓 경로에
닿지 않는다. CephFS와 NFS는 파일마다 SELinux 라벨을 두지 않으므로 폴더 사이의 벽은 SELinux가 아니라 이 이름공간이다. 마이그레이션 때 다시 열지 못한
파일의 이름은 그 노드의 저널에 남는다.

## S3 버킷(계획 195, 기능 `ceph-s3`·`s3-buckets`)

Orbivisor가 관리하는 Ceph 위에 **S3 호환 저장소**를 연다. 프로그램이 HTTPS와 접근 키만으로 파일(객체)을 넣고 꺼낸다. 버킷마다 크기 제한, 버전 관리,
객체 잠금, 자동 삭제를 정하고, 프로그램마다 접근 키를 따로 준다.

```bash
# 1. 관리자: S3를 켠다. 객체 풀과 게이트웨이(여유 메모리가 많은 노드 둘)를 만든다. VM은 계속 돈다.
orbivisorctl ceph s3 enable --host s3.example.com --address 10.0.0.50/24 --address 10.0.0.51/24
orbivisorctl ceph s3 status                                    # 게이트웨이마다의 상태, 주소마다 답하는 노드, 인증서
# 2. 버킷과 키
orbivisorctl bucket create photos --quota 500G --versioning --old-versions-days 30
orbivisorctl bucket key create photos web --out web.credentials        # 비밀은 이때 한 번뿐. --out이 없으면 화면에 한 번
orbivisorctl bucket key create photos thumbs --access read-only --source 10.0.0.0/24 --expires-in 90
orbivisorctl bucket connection photos --ca-file orbivisor-ca.pem       # 클라이언트에 적을 주소·리전·CA
# 3. 쓰는 쪽
AWS_SHARED_CREDENTIALS_FILE=web.credentials AWS_CA_BUNDLE=orbivisor-ca.pem \
  aws --endpoint-url https://s3.example.com s3 cp photo.jpg s3://photos/
```

웹은 Ceph 화면의 **S3 게이트웨이**와 **스토리지 › 버킷**이다. 버킷 화면이 `aws`·`rclone`·환경 변수로 붙여 넣을 설정을 보인다.

**이름과 주소.** DNS에 `s3.example.com`과 `*.s3.example.com`을 S3 주소로 적는다(뒤의 것은 `버킷.s3.example.com`으로 부르는 클라이언트에 필요하다).
S3 주소는 게이트웨이가 답하는 노드에만 붙고, 답하지 않으면 몇 초 안에 다른 노드로 간다. 주소를 게이트웨이 수만큼 두면 부하가 나뉜다. 앞에 부하
분산기를 두었으면 주소를 비운다. 인증서를 주지 않으면 클러스터 CA가 내고 저절로 갱신하므로, 클라이언트에 CA 인증서를 깔아야 한다. 올린 인증서와 ACME
인증서도 쓸 수 있다(`--certificate`).

**접근 키**

- 키 하나는 **버킷 하나**에만 닿는다. 권한은 읽기·쓰기, 읽기 전용, 쓰기 전용 가운데 하나고, 만료와 허용 주소(CIDR 8개까지)를 둘 수 있다. 한 버킷에
  50개까지다.
- **비밀 키는 만들거나 교체한 직후 한 번만 보인다.** Orbivisor는 비밀을 저장하지 않는다. 잃으면 교체한다.
- **교체.** `bucket key rotate photos web`은 새 비밀을 주고, 옛 키는 `web-old`로 24시간(`--overlap`, 0~168) 더 듣다가 저절로 없어진다(옛 키의 만료가 더 이르면
  그때까지 — 답의 `old_expires_at`). 그 안에 프로그램의 설정을 바꾼다.
- 만료·허용 주소·비활성화는 게이트웨이가 스스로 지킨다. Orbivisor가 멈춰 있어도 만료된 키는 거절된다. 만료 7일 전에 경보
  `default-bucket-key-expiring`이 울린다.
- **접근 키를 추가할 수 있는 사람은 그 버킷의 내용을 읽을 수 있다.** 키의 권한은 `bucket.keys`, 버킷 만들기·수정·지우기는 `storage.allocate`(버킷이 든
  스토리지 폴더), S3 켜기·끄기는 클러스터 관리자다.
- 읽기·쓰기 키는 **옛 버전도 지울 수 있다**. 덮어쓰기와 삭제에서 되돌릴 자료를 지키려면 객체 잠금을 켜거나, 올리는 프로그램에 쓰기 전용 키를 준다.
- 한 버킷의 읽기 권한이 있는 키는 다른 키가 올린 객체도 읽는다. 객체 ACL로 넘겨주는 것과 익명 접근은 모두 막는다.

**데이터 보호**

- **버전 관리**는 덮어쓰거나 지운 객체의 앞 버전을 남긴다. 앞 버전도 사용량에 든다. `--old-versions-days`로 오래된 것을 지운다.
- **객체 잠금**(`--lock-days`)은 새 객체를 그 기간 동안 **아무도** 지우거나 바꾸지 못하게 한다. 관리자도 못 푼다. 버킷을 만들 때만 켤 수 있고 끌 수 없다.
  기간을 바꾸면 그 뒤에 올린 객체부터 듣는다. 기간은 **기본값**이다: 올리는 프로그램이 `x-amz-object-lock-*` 헤더로 객체마다 기간을 정하면 그것을 따른다.
  그래서 쓰기 권한이 있는 키는 더 짧게 잠그거나, 반대로 아주 길게(해제할 수 없게) 잠가 공간을 차지할 수 있다. 백업 프로그램이 기간을 정한다면 두 값을 맞춘다. 이런 버킷은 비어 있을 때만 지울 수 있다(**409** `bucket_locked`). 노드의 root가 Ceph의 풀째로 지우는 것은 막지
  못한다.
- **자동 삭제**는 하루에 한 번 돈다. 끝나지 않은 나눠 올리기는 늘 7일 뒤 지운다.
- **이 클러스터의 백업을 이 클러스터의 버킷에 두지 않는다.** VM 디스크와 같은 Ceph라 Ceph를 잃으면 함께 잃는다. **다른 클러스터**의
  [백업 저장소](backup.md)로는 알맞다.

**크기 제한은 넘을 수 있다.** 게이트웨이는 다른 게이트웨이로 방금 들어온 양을 바로 알지 못해, 게이트웨이마다 제한까지 남은 양만큼 받는다. 게이트웨이가 둘이면 짧은 시간에 남은
양의 두 배까지 들어갈 수 있다. 시험에서 둘에 번갈아 쓰면 40 MiB 제한이 76 MiB에서 멈췄다. 제한에 가까우면(90 %) 경보 `default-bucket-nearly-full`이 울린다. 사용량은 5분마다 읽는다.

**손으로 바꾼 것은 되돌린다.** 답하는 게이트웨이 노드 하나가 10분마다 버킷의 정책·제한·버전 관리·자동 삭제가 Orbivisor에 적힌 것과 같은지 보고, 다르면
되돌리고 감사에 `bucket.put-back`으로 남긴다.

**보안에서 알아 둘 것**

- 게이트웨이 하나를 빼앗기면 **모든 버킷**의 내용이 읽힌다. 같은 데몬이 모든 버킷을 맡기 때문이다. VM 디스크와 공유 폴더에는 닿지 못한다(게이트웨이의 키는 객체
  풀에만 듣고, S3를 켤 때 VM의 RBD 키도 RBD 풀마다로 좁힌다. 그 전부터 켜져 있던 VM은 실시간 마이그레이션하거나 껐다 켜야 좁아진다).
- 게이트웨이의 기록(`/var/log/ceph/ceph-client.rgw.*.log`)에는 요청마다 주소·키·경로가 남는다. **미리 서명한 주소(presigned URL)는 서명까지 남아** 만료 전에는
  기록을 읽는 사람이 쓸 수 있다. 이런 주소의 유효 시간은 짧게 둔다. 기록은 노드의 root와 `ceph` 사용자만 읽는다.
- HTTPS만 듣고(TLS 1.2 이상) Ceph의 관리 API와 Swift는 끈다. 방화벽은 S3 주소가 있는 인터페이스의 존에만 연다.
- 허용 주소는 게이트웨이에 닿은 주소로 본다. 앞에 프록시나 부하 분산기를 두면 그 주소로 보인다(`X-Forwarded-For`는 믿지 않는다).

**게이트웨이 돌보기.** `orbivisorctl ceph rgw add node3`·`ceph rgw remove node3`으로 더하고 뺀다. 하나만 남거나 주소를 맡을 노드가 없어지면 `--force`가 있어야
한다. 유지보수로 비우는 노드의 주소는 먼저 다른 노드로 옮긴다. 그 노드만 닿는 서브넷의 S3 주소가 있으면 유지보수는 409 `ceph_not_ok_to_stop`이다. 설정을 바꾸면(`ceph s3 set`) 한 노드씩 다시 켜고, 첫 노드에서 실패하면(예: 새 포트를 다른
프로그램이 쓴다) 옛 설정으로 되돌린다. 답하는 게이트웨이가 없으면 `default-s3-down`, 하나가 답하지 않으면 `default-s3-gateway-down`이 울린다.

**하지 않는 것.** 공개(익명) 버킷과 정적 웹 사이트, 버킷 정책·CORS·이벤트 알림을 사용자가 정하기, STS·IAM 역할, Swift, 사이트 사이 복제.

## 공유 LVM(iSCSI·NVMe/TCP) 풀

**공유 LVM 풀**(`--lvm-shared VG`)은 모든 노드가 보는 LUN(iSCSI 타깃, NVMe/TCP 서브시스템, FC·멀티패스 SAN) 위의 **공유 VG**다.
관리자가 큰 LUN 하나에 공유 VG를 한 번 만들면 Orbivisor가 그 안에 볼륨마다 두꺼운 LV `opl-{볼륨 id}`를 만들고, VM에는
[LVM-thin 풀](#lvm-thin-풀)처럼 블록 장치(`/dev/{VG}/opl-{볼륨 id}`, QEMU `host_device`)로 붙인다. 여러 노드가 같은
VG를 바꾸므로 노드 사이 잠금은 LVM의 **lvmlockd**(sanlock 또는 dlm)가 맡고, LV는 쓰는 노드 하나에서만 켠다(배타
활성화). `--iscsi-portal`·`--iscsi-target`을 주면 orbivisord가 노드마다 그 타깃에 로그인한다(계획 91부터 CHAP·상호 CHAP·
추가 포털도). 모든 노드가 같은 LV를 보는 **공유 풀**이다. 볼륨은 계획 91부터 기본이 **LV 위 qcow2**(스냅샷 됨, 0 채우기 없이
곧바로 만듦)이고 raw도 고를 수 있다(raw는 스냅샷이 없다).

### 배열에서 풀까지(계획 181, 기능 `san-connect`)

셸 없이 웹이나 `orbivisorctl`로 한다. 모두 루트 `cluster.admin`이고, 모든 노드가 기능 `san-connect`를 알 때만 된다(아니면 **409**
`cluster_upgrading`).

```bash
# 1. 노드마다 잠금 데몬(lvmlockd·sanlock)을 준비한다. VM은 계속 돌고 orbivisord만 잠깐 다시 시작한다.
orbivisorctl san prepare node-a node-b node-c
# 2. 모든 노드가 배열에 붙어 어떤 LUN이 보이는지 본다(LUN에는 아무것도 쓰지 않는다).
orbivisorctl san scan --nvme-portal 10.0.0.5 --nvme-portal 10.0.1.5 --nvme-nqn nqn.2014-08.org.example:s1 \
  --nvme-key-file /root/host.key --nvme-mutual-key-file /root/array.key
orbivisorctl san scan --iscsi-portal 10.0.0.9 --iscsi-target iqn.2003-01.org.example:storage   # iSCSI
orbivisorctl san scan                                                                          # 이미 보이는 LUN(FC — 아래 "FC SAN")
# 3. 비어 있는 LUN에 공유 볼륨 그룹을 만든다(이미 공유 볼륨 그룹이 있으면 건너뛴다).
orbivisorctl san create-vg san --lun uuid.1b4e28ba-2fa1-11d2-883f-0016d3cca427 --node node-a
# 4. 풀을 만든다. 다른 노드는 그 LUN을 LVM에 스스로 등록한다.
orbivisorctl pool create san --lvm-shared san --nvme-portal 10.0.0.5 --nvme-portal 10.0.1.5 \
  --nvme-nqn nqn.2014-08.org.example:s1 --nvme-key-file /root/host.key --nvme-mutual-key-file /root/array.key
```

웹은 풀 만들기의 공유 LVM에서 LUN에 붙는 방법을 고르고 **LUN 검색**을 누른다. 표에서 있는 볼륨 그룹을 고르거나 빈 LUN에 만들고, 노드 표에서
배열의 허용 목록에 넣을 이름을 복사하고 잠금을 준비한다.

- **잠금 준비.** `lvmlocal.conf`에 `use_lvmlockd = 1`과 노드마다 다른 `host_id`를 적고 `wdmd`·`sanlock`·`lvmlockd`를 켠다. 관리자가 이미
  정한 값은 바꾸지 않는다. 두 클러스터가 같은 볼륨 그룹을 나눠 쓰면 번호가 겹치지 않게 `--host-id`로 준다. wdmd와 orbivisord가 같은
  감시 장치를 쓰므로 HA나 이중화 VM이 있는 노드는 **409** `ha_vms_running`이다: 먼저 비운다. 이 노드가 멈춘 동안 과반수를 잃는데 다른 노드에 그런
  VM이 있어도 거절한다(**409** `quorum_margin`). 노드를 여럿 주면 하나씩 한다. 패키지
  (`lvm2-lockd`, `sanlock`)는 RPM이 권장 패키지로 함께 설치한다.
- **훑어보기.** LUN마다 크기, 제품, 경로 수, 담긴 것, 보이는 노드를, 노드마다 붙지 못한 까닭을 알린다. 한 노드가 실패해도 나머지 결과가
  나온다. 디스크를 복제해 설치한 노드들이 같은 이니시에이터 이름을 쓰면 그것도 알린다(노드마다 다르게 고친다). 붙은 연결은 그대로 두어 풀이 이어 쓴다. 키와 비밀은 클러스터에 저장하지 않고 감사 기록에는 주소만 남는다(CHAP 비밀은 노드의
  `iscsiadm` 기록에 남는다). 풀이 이미 쓰는 타깃이면 **409** `target_in_use`다: 접속을 주지 않고 훑어본다.
- **비어 있지 않은 LUN은 언제나 거절한다.** 만들기 바로 앞에 다시 읽고, 지우고 만드는 옵션은 없다. 정말 지우려면 배열이나 셸에서 한다.
  알려진 서명이 없으면 앞 1 MiB와 맨 끝까지 고르게 나눈 256곳(64 KiB씩)을 읽어 0이 아닌 값이 있으면 비어 있지 않다고 본다. 큰 LUN을 다
  읽지는 않으므로 그 사이에만 있는 작은 자료는 놓칠 수 있다: 배열에서 새로 만든 LUN을 쓴다.
- **다른 노드의 등록.** 다른 노드가 알린 볼륨 그룹 UUID와 같을 때만 LVM 장치 파일에 넣는다(`vgimportdevices`). 아직 아무도 알리지 않았으면
  그 이름의 공유 볼륨 그룹이 하나뿐일 때만 넣는다.
- **NVMe/TCP.** 포털은 1~8개(기본 포트 4420)이고 노드는 모두에 붙는다. 다중 경로는 커널이 하므로 multipathd가 필요 없다. 빠진 포털은 다음
  확인에서 다시 붙인다. 인증은 DH-HMAC-CHAP(`DHHC-1:…` 키 전체, 배열의 키는 노드의 키와 달라야 함)이고 키는 CHAP 비밀처럼 쓰기만 한다.
  바꾸기는 `pool set --nvme-key-file`·`--no-nvme-auth`·`--nvme-portal`이고 있는 연결은 끊지 않는다. **TLS는 없다**: 자료가 평문으로 흐르므로
  SAN 전용 망을 쓰거나 볼륨 암호화를 켠다. 인증이 없으면 그 망에서 배열에 닿는 누구나 붙을 수 있다.
- **확인한 범위.** NVMe/TCP는 Linux 커널 타깃(`nvmet-tcp`, 포털 둘, 양방향 인증)으로 확인했다. **실제 배열로는 확인하지 않았고**,
  iSCSI의 multipathd 자동 설정도 실기로 확인하지 않았다.
- **경보.** 경로가 일부 끊긴 노드가 있으면 기본 규칙 `default-pool-path-down`이 울린다(iSCSI의 빠진 세션도). 모두 끊기면 풀이 준비 안 됨이다.

### FC SAN(계획 189, 기능 `fc-san`)

FC LUN은 접속 정보 없이 쓴다: 스위치의 조닝과 배열의 호스트 매핑을 하면 노드가 LUN을 스스로 본다. 나머지는 위의 순서와 같다.

```bash
orbivisorctl san ports                               # 모든 노드의 FC 포트: WWPN, 상태, 속도, 보이는 배열 포트 수(--node, --json)
orbivisorctl san scan                                # 새 LUN까지 다시 훑는다
orbivisorctl san create-vg fcvg --lun naa.600a0980… --node node-a
orbivisorctl pool create fc --lvm-shared fcvg
```

- **WWPN.** 웹은 풀 만들기에서 **파이버 채널(FC) 또는 이미 표시된 LUN**을 고르고 LUN을 검색하면 노드마다 보인다(하나씩, 또는 모든 노드를 노드
  이름과 함께 복사). 노드 상세의 하드웨어 탭에는 포트마다 링크 상태·속도·보이는 배열 포트 수가 있다.
- **빠진 곳 짚기.** 검색 결과에서 노드끼리 견준다. 다른 노드에는 보이는 배열 포트가 보이지 않으면 조닝을, 배열 포트는 다 보이는데 LUN만 없으면
  배열의 호스트 매핑을 확인하라고 알린다. 노드마다 다른 배열 포트를 쓰도록 일부러 나눈 조닝이면 이 글을 넘겨도 된다.
- **다시 훑기.** 배열에서 나중에 매핑한 LUN과 키운 크기를 셸이나 재부팅 없이 찾는다. 링크를 다시 맺게 하는 LIP은 보내지 않는다(도는 VM의
  입출력을 끊는다).
- **다중 경로.** 이 풀의 LUN이 경로가 둘 이상인데 묶여 있지 않으면 볼륨 그룹을 만들거나 풀을 준비할 때 multipathd를 켜고 묶는다. 관리자가 끈
  multipathd는 켜지 않고 까닭을 알린다. 묶지 못해도 경로 하나로는 쓸 수 있으므로 풀은 준비됨으로 두지만, 쓰지 못하는 경로를 끊긴 것으로 세고
  까닭을 풀 상태에 적는다: 쓰는 경로가 끊기면 풀이 멈춘다. 패키지는 `device-mapper-multipath`(Debian·Ubuntu `multipath-tools`)다.
- **NVMe/FC.** 커널과 `nvme-cli`의 udev 규칙이 붙인다. 노드마다 `nvme-cli`가 있어야 한다. 배열은 호스트를 WWPN이 아니라 호스트 NQN으로
  등록하므로, NVMe를 말하는 배열 포트가 보이는 노드는 검색 결과에 호스트 NQN도 보인다(`/etc/nvme/hostnqn`, 없으면 검색이 만든다). 커널이
  sysfs에 누구나 읽게 두는 인증 키는 root만 읽게 바꾼다.
- **경로와 경보.** 풀 서랍에 노드마다 산 경로 수와 끊긴 경로(노드의 WWPN → 배열의 WWPN)가 보이고, 일부가 끊기면 `default-pool-path-down`이
  울린다. 커널이 오래 끊긴 경로를 지우거나 HBA가 고장 나 사라져도 앞에 본 경로를 기억해 끊긴 것으로 센다. 새 경로가 생겨도 잊지 않으므로,
  케이블을 옮기거나 컨트롤러·HBA를 바꾼 뒤에는 아래처럼 옛 경로를 처리한다.
- **경로를 일부러 줄이거나 바꿨을 때.** 끊긴 경로를 정상으로 처리하면 경로 수에서 빠지고 경보가 풀린다. 풀 서랍의 노드 줄에서 하거나 아래 명령을
  쓴다. 처리한 경로가 살아났다가 다시 끊기거나 다른 경로가 끊기면 다시 울리므로, 규칙을 무음으로 두는 것보다 낫다. 배열이나 스위치에서
  줄이기를 끝낸 뒤에 한다. 웹은 확인 창에 보인 경로만, 명령은 실행한 때에 끊겨 있던 경로만 처리한다. 풀의 다른 LUN이 아직 쓰는 경로는
  처리하지 않고 몇 개가 남았는지 알린다: 그것까지 끊겨도 모르게 된다. 명령은 노드마다 처리한 경로를 보이고, 감사 기록(길면 앞의 몇 개와
  수)과 노드의 로그에도 남는다.

  ```sh
  orbivisorctl san accept-paths fc --node node-a     # --node를 빼면 끊긴 경로가 있는 모든 노드
  ```
- **포트 경보.** 링크가 있던 포트가 1분 넘게 끊기면 `default-node-fc-port-down`이 울린다. 케이블을 꽂은 적 없는 포트는 울리지 않는다. 일부러
  뽑은 포트는 규칙을 무음으로 둔다.
- **보안.** FC에는 접속 인증이 없어 조닝과 LUN 마스킹이 전부다. 배열에는 이 클러스터 노드의 WWPN만 허용한다. 훑어보기에 다른 클러스터의
  볼륨 그룹이 보이면 마스킹이 새는 것이다. 자료는 평문으로 흐르므로 필요하면 볼륨 암호화를 켠다.
- **확인한 범위.** 실제 FC HBA·스위치·배열로는 확인하지 않았다. 포트와 SCSI 경로 읽기는 가짜 sysfs로 시험했다. NVMe/FC는 Rocky 10.3의 커널
  루프(`nvme-fcloop`)로 자동 연결, 경로 둘의 상태, 쓰는 도중의 경로 끊김과 복귀를 확인했다.
- **하지 않는 것.** NPIV(VM마다 가상 WWPN), FCoE, 스위치와 배열의 설정.

### 스냅샷 공간 회수(계획 190, 기능 `volume-reclaim`)

공유 LVM 풀의 qcow2 디스크는 스냅샷을 찍을 때 LV를 늘려 둔다. 스냅샷을 지운 뒤 VM이 꺼져 있으면 남는 몫만큼 LV를 줄여
볼륨 그룹에 돌려준다. 디스크 크기와 자료, 남은 스냅샷은 그대로다. 남은 스냅샷의 몫과, 게스트가 디스크를 끝까지 쓰는 데 필요한 공간은 남긴다.

- **저절로.** 꺼진 VM의 스냅샷이나 볼륨 스냅샷을 지우면 디스크마다 Task `volume-reclaim`이 뒤따른다. 이 Task가 실패해도 스냅샷 삭제는 끝난
  것이고, 까닭은 Task에 남는다. 풀의 `wipe_on_delete`가 `zero`면 저절로 하지 않는다: 돌려줄 크기만큼 0을 쓰는 동안 VM을 켤 수 없기 때문이다.
- **직접.** VM이 켜진 채 지웠거나 실행 중 백업 풀로 백업한 뒤에는 VM을 끄고 청한다. 웹은 볼륨 ⋯ 메뉴의 **스냅샷 공간 회수**다.

  ```sh
  orbivisorctl volume reclaim db      # POST /volumes/{key}/reclaim → 202 Task volume-reclaim
  ```
- **하지 않는 때.** 예약 스냅샷의 자동 정리 뒤에는 저절로 하지 않는다: 다음 스냅샷이 같은 공간을 다시 쓴다. 돌려줄 것이 64 MiB보다 적으면
  **409** `nothing_to_reclaim`이다. 많이 찬 디스크는 자료가 LV 뒤쪽까지 흩어져 있어 조금만 줄거나 전혀 줄지 않을 수 있고, 그러면 Task가 알린다.
  그때는 디스크를 다른 풀로 옮기면(`volume move`) 빈 곳 없이 다시 쓴다.
- **안전.** 줄이기 전에 `qemu-img check`로 이미지 전체를 확인하고, 깨진 곳이 있거나 자료의 끝을 알 수 없으면 줄이지 않는다. 그동안 LV를 이
  노드에 배타로 켜 두므로 다른 노드가 쓰지 못하고, 그 VM은 Task가 끝날 때까지 켜지 않는다. Task는 취소할 수 없고, `zero`로 덮는 풀에서는
  돌려줄 크기만큼 걸린다. 켜진 VM의 디스크는 **409** `vm_running`이다.
- **지우기.** 풀의 `wipe_on_delete`가 켜져 있으면 돌려줄 부분을 먼저 지우고 감사 `volume.wiped`(`part=reclaimed`)를 남긴다. 지우지 못하면
  줄이지 않는다. 꺼져 있으면 볼륨을 지울 때처럼 옛 자료가 볼륨 그룹의 빈 곳에 남는다. 권한은 그 볼륨의 `storage.allocate`다.
- 클러스터의 모든 노드가 이 기능을 알 때까지는 **409** `cluster_upgrading`이고 저절로 하지도 않는다.

### 공유 LVM 풀의 용량 늘리기(계획 189, 기능 `fc-san`)

iSCSI·NVMe/TCP·FC 모두 된다. VM은 계속 돈다. 루트 `cluster.admin`이고, 웹은 풀 서랍 설정 탭의 **용량**이다.

```bash
orbivisorctl san grow san                            # 배열에서 LUN을 키운 뒤
orbivisorctl san add-lun san --lun naa.600a0980…     # 비어 있는 새 LUN을 더할 때
```

- **LUN을 키웠을 때.** 온라인 노드가 LUN의 크기를 다시 읽고, 그 LUN을 보는 노드가 모두 새 크기를 본 뒤에만 볼륨 그룹을 늘린다. 옛 크기로 보는
  노드가 하나라도 있으면 늘리지 않고 그 노드를 알린다(그 노드가 새 자리의 볼륨을 켜면 입출력 오류가 난다).
- **LUN을 더할 때.** 풀이 준비된 온라인 노드 모두에 같은 크기로 보이는 빈 LUN만 된다. 더하기 바로 앞에 다시 읽고, 비어 있지 않으면 언제나
  거절한다. iSCSI·NVMe/TCP 풀이면 풀이 접속하는 타깃의 LUN이어야 한다(다른 타깃의 LUN은 노드를 재부팅하면 보이지 않는다).
- **그때 끊겨 있던 노드.** 돌아와 풀을 확인할 때 새 LUN을 스스로 등록하고 새 크기를 읽는다. LUN이 끝내 보이지 않으면 풀에 까닭이 보이고
  `default-pool-path-down`이 울린다. 그 노드에서는 그 LUN의 볼륨이 켜지지 않는다.
- 줄이기와 LUN 빼기는 하지 않는다. LUN을 더하면 풀이 그 LUN 모두에 기대므로, 같은 배열의 LUN을 더하는 것을 권한다.
- 이미 바꾸는 중이면 **409** `san_busy`, 준비된 노드가 없으면 **409** `pool_not_ready`다.

### 손으로 준비하기

위의 길을 쓰지 않거나(dlm, 다른 도구로 만든 볼륨 그룹) 무엇을 하는지 알고 싶을 때 노드마다 하는 일:

```bash
# 1. 스토리지: LUN 하나를 모든 노드에 내보낸다. iSCSI면 타깃의 이니시에이터 ACL로 노드만 들이고(이니시에이터 이름은
#    풀 서랍 개요·`pool get`에 노드마다 보인다), 되도록 CHAP과 상호 CHAP을 켠다(타깃에 같은 자격).
# 2. 노드마다: 잠금 데몬과 iSCSI 이니시에이터. sanlock은 watchdog이 필요하다(하드웨어가 없으면 softdog).
sudo apt install lvm2-lockd sanlock open-iscsi
# RHEL·Rocky: sudo dnf install lvm2-lockd sanlock iscsi-initiator-utils && sudo systemctl start iscsi-init   # 이니시에이터 이름을 만든다
sudo modprobe softdog                                # 하드웨어 watchdog이 없을 때만(부팅 때 올라오게 둔다)
sudo sed -i 's/^\s*#\?\s*use_lvmlockd = .*/\tuse_lvmlockd = 1/' /etc/lvm/lvm.conf   # global 절의 use_lvmlockd = 1
printf 'local {\n\thost_id = 1\n}\n' | sudo tee /etc/lvm/lvmlocal.conf   # host_id는 노드마다 달라야 한다(1–2000)
sudo systemctl enable --now wdmd sanlock lvmlockd
# 3. 한 노드에서 한 번: LUN에 로그인해 공유 VG를 만든다(잠금 시작까지 수십 초 걸릴 수 있다).
sudo iscsiadm -m discovery -t sendtargets -p san.lan
sudo iscsiadm -m node -T iqn.2003-01.org.example:storage -p san.lan --login
sudo vgcreate --shared san /dev/disk/by-path/ip-10.0.0.9:3260-iscsi-iqn.2003-01.org.example:storage-lun-0
# 그다음은 Orbivisor가 한다: 노드마다 로그인하고 잠금을 시작한다(vgchange --lockstart).
# RHEL·Rocky(LVM 장치 파일 use_devicesfile = 1)는 목록에 없는 LUN의 PV를 보지 않는다 — 다른 노드는 Orbivisor가 로그인한 뒤
# 한 번 `sudo vgimportdevices san`(풀 상태 글이 "Volume group … not found; … vgimportdevices"이면 이것).
orbivisorctl pool create san --lvm-shared san --iscsi-portal san.lan:3260 --iscsi-target iqn.2003-01.org.example:storage
orbivisorctl pool create san2 --lvm-shared san2 --iscsi-portal 10.20.0.5:3260 --iscsi-extra-portal 10.21.0.5:3260 \
  --iscsi-target iqn.2003-01.org.example:array2 \
  --chap-user orbivisor --chap-secret-file /root/chap.secret \
  --mutual-chap-user array2 --mutual-chap-secret-file /root/chap-target.secret   # CHAP·상호 CHAP·포털 둘(다중 경로)
orbivisorctl pool create fc --lvm-shared fcvg        # 노드가 이미 LUN을 보면(FC 등) iSCSI 옵션 없이
orbivisorctl volume create db --pool san --size 20G  # --format을 생략하면 qcow2(모든 노드가 lvm-shared-qcow2를 알 때 — 아니면 raw)
orbivisorctl pool list                               # LOCATION: san @ san.lan:3260 iqn.2003-01.org.example:storage
orbivisorctl pool get san                            # 노드별 준비·VG 크기·남은 공간·오류, INITIATOR·SESSIONS, VG UUID·LOCK·HOST_ID
orbivisorctl pool set san --chap-user orbivisor --chap-secret-stdin < /root/chap.secret   # 자격 통째 바꾸기(세션은 그대로)
orbivisorctl pool set san --no-chap                  # CHAP 끄기(세션은 끊지 않는다)
```

- **공유, qcow2(기본)·raw.** VM은 풀이 준비된 어느 노드에서나 돈다. `--shared`는 필요 없고 함께 쓸 수 없으며
  API의 `"shared": false`는 **400** `invalid_request`("lvm-shared pools are always shared")다. 볼륨은 LV 위 **qcow2**
  (계획 91 — `cluster_size=128k,extended_l2=on,preallocation=off`, LV 크기 = qcow2를 다 채운 크기 + 여유 max(64 MiB, 0.5 %),
  가상 크기는 LV 태그 `opl-vsize-<바이트>`)나 **raw**다. `orbivisorctl`·웹·API는 형식을 생략하면 모든 노드가 기능
  `lvm-shared-qcow2`를 알 때 qcow2, 아니면 raw로 정한다(섞인 판에서 qcow2를 청하면 **409** `cluster_upgrading`, 배치는
  qcow2 공유 LVM 디스크를 모르는 노드에 VM을 놓지 않는다). 웹 빈 볼륨 빠른 카드는 공유 LVM 풀이면 형식 칩에서 qcow2(기본, "스냅샷 됨·0 채우기 없이
  곧바로")·raw("스냅샷 없음·조금 빠름")를 고르고, VM 빌더의 새 디스크도 같은 기본 형식으로 만든다. 공유 LVM 디스크는 QEMU에 `discard=unmap`으로 붙어 게스트 TRIM이 qcow2를
  거쳐 LV(배열 씬 LUN이면 배열)까지 간다. 실제 확인(2026-12-23, Rocky 10 랩, LIO fileio LUN): 게스트에서 500 MiB를 쓰고 지운 뒤
  `fstrim`하면 qcow2 할당이 쓰기 전으로 돌아오고, LUN이 UNMAP을 알리면 LUN 쪽 파일도 그만큼(약 500 MiB) 줄었다. 배열에서 UNMAP을
  **나중에** 켰다면(LIO `emulate_tpu=1` 등) 노드마다 `echo 1 > /sys/block/sdX/device/rescan`으로 LUN을 다시 읽고, 이미 켜진 LV는
  장치 제한이 켤 때 정해지므로 같은 표를 다시 올리며(`lvchange --refresh`로는 안 바뀌었다 — `N=VG-LV; dmsetup table $N |
  dmsetup reload $N && dmsetup resume $N`), 그동안 TRIM이 "지원 안 함"을 한 번 받은
  QEMU는 그 디스크의 discard를 끈 채로 두므로 역시 VM을 껐다 켠다. 배열 UNMAP이 꺼져 있어도 qcow2 안의 공간은 반환된다(VG 공간은
  LV가 두꺼워 그대로).
- **스냅샷(qcow2만).** 공유 LVM qcow2 디스크는 파일 풀처럼 qcow2 **내부 스냅샷**이다 — VM 스냅샷(메모리 포함)·예약 스냅샷·
  되돌리기·지우기·볼륨 스냅샷·실행 중 풀 백업이 되고, 디렉터리·NFS qcow2 디스크와 섞어도 된다(블록 풀과는 안 된다). 스냅샷이
  디스크 쓰기를 막지 않게 찍기 전에 LV를 **최악 몫**(스냅샷마다 디스크 한 벌 + 메모리 상태)까지 `lvextend`로 미리 늘린다.
  지운 자리는 qcow2 안에서 다시 쓰고, 늘린 LV는 [스냅샷 공간 회수](#스냅샷-공간-회수계획-190-기능-volume-reclaim)로 줄인다. VG의 남은 공간이 모자라면 스냅샷·볼륨 스냅샷·실행 중 풀 백업이
  미리 **507** `insufficient_storage`("snapshot needs N GiB more in volume group V …")다. `POST /vms/{key}/snapshots?dry_run=true`는
  200 `{memory, reserve_bytes, disks[]}`로 더 잡을 몫을 알리고, 웹 스냅샷 카드("스냅샷 찍기" 단추)가 "이 스냅샷은 볼륨 그룹에서 N GiB를 더
  잡습니다"(모자라면 507 글)를 보인다. **raw 디스크**는 지금처럼 스냅샷이 없어 **409** `snapshot_unsupported`("raw disks in
  storage pool … have no snapshots; copy the volume to a qcow2 …")이고 예약 스냅샷도 실패한다(웹은 스냅샷 버튼 대신 "qcow2로
  복사해 사본을 붙이세요"를 보이고 예약을 켜면 알린다).
- **쓸 자리가 모자랄 때(계획 191).** 거의 찬 qcow2 디스크에서 지운 자리가 작게 흩어져 있으면, 게스트에는 빈 곳이 있어도 큰 쓰기 하나가 LV
  안에서 이어진 자리를 찾지 못한다. 그러면 QEMU가 VM을 멈추고, 그 노드가 곧바로 LV를 늘려 VM을 이어서 실행한다. 게스트는 오류를 보지
  않고 잠깐 멈췄다 이어진다. 한 번에 필요한 크기의 1/8(적어도 256 MiB)씩, 필요한 크기의 두 배까지 늘린다. "필요한 크기"는 디스크와 남은
  스냅샷을 끝까지 쓸 때의 LV 크기다. 늘린 몫에는 곧 자료가 들어가므로 스냅샷 공간 회수로는 거의 돌려받지 못한다. VM을 끄고 디스크를 다른
  풀로 옮기면(`volume move`) 빈 곳 없이 다시 써서 돌아온다.
  - 볼륨 그룹이 가득 찼으면 VM은 멈춘 채 상태 글이 "disk N (volume V) ran out of space in volume group G"다. 자리가 생기면 30초 안에
    저절로 이어진다.
  - 두 배까지 늘렸는데도 모자라면 "… may not grow any further"다. 이때도 디스크를 다른 풀로 옮긴다.
  - 무중단 이중화로 보호 중인 VM과 라이브 복원 중인 VM은 저절로 늘리지 않고 상태 글만 남긴다. 마이그레이션 중이면 끝난 뒤 VM이 있는 노드가
    늘리고, 백업이 디스크의 시점을 잡는 중이면 잠깐 기다렸다 이어서 실행한다.
- **raw → qcow2.** 자리에서 바꾸지 않고 복사한다: VM을 끄고 `orbivisorctl volume create db-q --from-volume db --format qcow2`
  (같은 풀 전체 복사 — 웹은 볼륨 ⋯ 메뉴의 "qcow2로 복사"가 같은 요청을 보낸다, 켜진 VM의 디스크면 까닭과 함께 막힘) → VM
  디스크 바꿔 끼우기(`vm disk detach|attach`) → 옛 볼륨 지우기.
- **백업.** 백업 저장소(계획 68)를 권한다 — fleecing이라 두 형식 모두 실행 중에도 백업된다. 백업 풀(디렉터리·NFS)은 qcow2
  디스크면 실행 중에도(임시 내부 스냅샷), raw면 꺼서만(실행 중이면 409 `vm_running` "… use a backup store"; 웹 "지금 백업" 카드도
  백업 풀을 고르면 그렇게 알린다).
- **이름과 접속.** VG 이름은 [LVM-thin 풀](#lvm-thin-풀)과 같은 규칙이다(틀리면 **400** "invalid lvm name …"). 포털은
  `호스트[:포트]`이고 IPv6 주소는 대괄호로 감싼다(`[fd00::5]:3260`, 포트 1–65535). 타깃은 `iqn.`·`eui.`·`naa.`로
  시작하고 소문자·숫자·`.`·`:`·`-`로 된 223자 이하다. 틀리면 **400**("invalid iscsi portal …", "invalid iscsi
  target …"). `--iscsi-portal`과 `--iscsi-target`은 함께 쓴다.
- **CHAP·상호 CHAP·추가 포털(계획 91, 기능 `iscsi-chap`).** `iscsi.chap{user, secret, mutual?{user, secret}}`(사용자 1~255,
  비밀 12~255 보이는 ASCII, 상호 비밀은 단방향 비밀과 달라야 함 — 틀리면 400)과 `iscsi.portals`(더 로그인할 포털, 최대 7, 겹침·
  주 포털과 같음 400). 모든 노드가 같은 자격을 쓴다. **비밀은 쓰기만** 한다: 풀 보기·목록·watch·설정 기록(`$secret`)·선언형
  내보내기(`secretRef`)·AI 도구 어디에도 나오지 않고, CLI는 파일·표준 입력으로만 받으며, 웹은 보이지 않는 칸(`type=password`,
  자동 채우기 끔 — 풀 작성기 연결 창, 모든 노드가 `iscsi-chap`을 알 때만)에서만 받고 요청 보기는 가리며 "비슷하게 만들기"는 사용자만
  베끼고, 바꿀 때 다시 넣게 한다. 바꾸기는 `PATCH /storage-pools/{key}`의 `iscsi_chap`(통째, `null`이면 끄기)·
  `iscsi_portals`(목록 통째)이고 루트 `cluster.admin`이다(웹: 풀 서랍 설정 탭 "CHAP 인증 — 바꾸기·끄기", "추가 포털 — 고치기").
  **자격을 바꾸거나 끄거나 포털을 빼도 세션은 끊지 않는다** — 노드는 다음 다시 로그인부터 새 자격을 쓴다(타깃이 옛·새 비밀을 함께
  받지 못하면 노드를 하나씩 유지보수로; 뺀 포털은 손으로 `iscsiadm -m node -T T -p P --logout`). CHAP이나 추가 포털이 있으면
  노드는 발견(sendtargets) 없이 포털마다 정적 노드 기록(`-m node -o new`)을 만들고, 자격의 SHA-256이 `{data_dir}/iscsi/{풀 id}.applied`
  (0600)와 다를 때만 인증 칸을 쓰며(`-o update` — 비밀이 그 짧은 동안 그 노드의 `iscsiadm` 인자에 보인다), 세션이 포털보다 적으면
  포털마다 `--login`한다. 인증 실패(종료 코드 24)는 `"iscsi login to P failed: CHAP authentication rejected (check the chap user and
  secret on the target)"`. 세션이 둘 이상인데 VG의 PV가 multipath 장치가 아니면 준비 안 됨(`"… configure multipathd"`). 칸이 없는
  풀은 계획 91 전과 같은 길(발견 → 로그인)이고 저장 바이트도 같다. 섞인 판에서 새 칸은 **409** `cluster_upgrading`이고, 웹은 모든
  노드가 기능을 알 때만 CHAP·추가 포털 칸을 보인다(옛 서버면 숨김, 바꾸기 단추 없이 상태만).
- **추가 포털(다중 경로) 준비.** 포털이 둘이면 노드마다 같은 LUN이 세션마다 장치 하나씩(`sdb`·`sdc`) 보이므로
  **multipathd**가 먼저 있어야 한다. 없으면 LVM이 같은 PV를 두 번 보고 VG를 쓰지 않아, 상태 글이 `"Volume group … not found;
  with 2 iscsi sessions … configure multipathd, then add the multipath device with vgimportdevices …"`다. 노드마다:

  ```bash
  sudo dnf install device-mapper-multipath            # Debian·Ubuntu: sudo apt install multipath-tools
  sudo mpathconf --enable --with_multipathd y --find_multipaths yes   # Debian·Ubuntu는 /etc/multipath.conf + systemctl enable --now multipathd
  # SELinux(RHEL·Rocky): 3260이 아닌 포트의 포털이면 iscsid가 그 포트로 붙지 못한다(로그인이 "connection timed out")
  sudo semanage port -a -t iscsi_port_t -p tcp 3261
  # 한 노드에서 한 번: 두 포털에 로그인한 뒤 다중 경로 장치 위에 VG를 만든다
  sudo vgcreate --shared san2 /dev/mapper/mpatha
  # 다른 노드: Orbivisor가 두 포털에 로그인하면 multipathd가 mpatha를 만든다 → 장치 파일에 더한다
  sudo vgimportdevices san2
  ```

  노드는 포털 **하나라도** 붙으면 준비됨이다(경로 하나로도 디스크는 쓸 수 있다). 빠진 포털의 다시 로그인은 풀마다 하나만 뒤에서
  돌아 준비 확인을 붙들지 않는다(닿지 않는 포털이면 iscsiadm이 2분까지 기다린다 — 그 전에는 그동안 풀이 준비 안 됨과 준비됨을
  오갔다). 빠진 경로는 세션 수로만 보인다 —
  `pool get`의 SESSIONS가 `1/2`, 웹 풀 서랍 노드 줄이 경고 색으로 "세션 1/2개 — 빠진 경로가 있습니다"다. 실제 확인(Rocky 10,
  LIO 타깃 포털 3260·3261, 2026-12-23): 두 노드 세션 2·다중 경로 위 준비, 한 경로를 끊은 채 쓴 64 MiB가 남은 경로로 끝나고
  (18초) 다시 읽은 내용이 같았으며, 경로를 되살리자 multipathd가 스스로 다시 붙였다.
- **노드마다 보이는 것.** `PoolState.iscsi{initiator, sessions}`(이니시에이터 이름 — 타깃 ACL에 넣는다, 그 타깃의 세션 수)와
  `PoolState.shared_vg{uuid, lock_type, host_id}`(`vgs -o vg_uuid,vg_lock_type`·`lvmconfig local/host_id`). 웹 풀 서랍 개요의 노드
  줄이 이니시에이터(복사 단추)·세션 수·VG UUID·잠금·host_id를 보이고, 같은 VG에서 host_id가 겹친 노드가 있으면 경고 띠를 보인다
  (경보 조건 `pool_lock_host_conflict`, 기본 규칙 `default-pool-lock-host-conflict`와 같은 판단 — host_id는 VG를 보는 모든 호스트에서
  달라야 한다).
- **두 클러스터가 같은 VG(계획 91-4, 기능 `lvm-shared-identity`).** sanlock 공유 VG는 정체 `lvm-shared://<VG UUID>`를 가져, 같은 VG를
  보는 다른 클러스터로 [옮기기](vms.md)가 디스크를 복사하지 않고 활성화만 넘긴다(어떤 길에서도 LV를 지우지 않음). 양쪽 호스트의
  host_id가 겹치면 **409** `lock_host_conflict`, 같은 VG인데 넘길 수 없으면(dlm 잠금·host_id 모름) **409** `same_volume_group`, 원격이
  기능을 모르면 409 `remote_upgrading`. 웹 옮기기 대화상자는 "같은 스토리지 — 복사 없음" 칩과 두 409의 글을 보인다.
- **업그레이드 먼저.** 공유 LVM 풀을 만들기 전에 클러스터의 모든 노드를 이 기능이 있는 버전으로 올린다(예전 orbivisord는
  모르는 종류의 풀을 읽지 못한다).
- **노드별 상태.** orbivisord(root)는 15초마다 풀을 준비한다: iSCSI 타깃이 있으면 그 타깃의 세션이 없을 때 `iscsiadm`으로
  찾아 로그인하고(`-m discovery -t sendtargets`, `-m node --login`, 그 뒤 `udevadm settle`. 세션은 타깃 이름으로 찾는다),
  `vgchange --lockstart`로 VG 잠금을 시작한 뒤(이미 시작했으면 곧바로 끝난다) `vgs`(10초 제한)로 VG를 본다. 잠금
  종류가 `sanlock`·`dlm`이면 준비되고 VG의 크기·남은 공간을 알린다. 잠금이 없는 VG는 `"volume group san is not a
  shared (lvmlockd) VG"`, 그 밖의 실패는 명령의 오류 첫 줄이다(`vgs`가 시간을 넘기면 `"vgs timed out"`). 로그인과
  처음 잠금 시작은 sanlock 임대 때문에 오래 걸릴 수 있으므로 죽이지 않는다: 10초 안에 끝나지 않으면 `"iscsi login or
  vg lock start in progress"`로 알리고 다음 확인에서 결과를 거둔다. 풀을 지워도 로그아웃하거나 잠금을 멈추지 않는다.
  iSCSI 세션이 sanlock 임대 만료(약 80초)보다 오래 끊긴 노드는 잠금 공간을 잃는다(`vgchange --lockstart`는 그래도 성공하고
  "storage errors for sanlock leases"라고만 말한다). 그 노드에서 이 VG의 LV가 켜져 있지 않으면 `lvmlockctl --drop`으로 버려
  다음 확인이 다시 시작하고("… lost its lease storage …; dropped it, starting it again"), 켜져 있으면 준비되지 않은 채 "stop the
  VMs using them, then run `lvmlockctl --drop san`"으로 알린다.
- **macOS 미지원.** macOS 노드는 "lvm-shared pools are not supported on macOS"로 알리고, 그 노드에 놓인 공유 LVM
  디스크의 VM은 이유와 함께 꺼진다.
- **볼륨 만들기.** qcow2 볼륨은 `qemu-img measure`로 LV 크기를 정해 켜지 않고 만든 뒤 배타 활성화해 `qemu-img create`하고 태그를
  붙여 끈다 — **0 채우기가 없어** 크기와 상관없이 곧바로다(쓰지 않은 곳은 qcow2가 0으로 읽으므로 옛 데이터가 보이지 않는다,
  실패하면 LV를 지운다). raw 볼륨은 LV를 켜지 않고 만든 뒤(`lvcreate -an -Zn -Wn`, 크기는 1 MiB 배수로 올린다) 이 노드에서 배타
  활성화해 `blkdiscard -z`로 모두 0으로 채우고 끈다. 0 채우기는 크기에 비례해 걸리므로 시간 제한이 없다(SAN이 WRITE
  SAME·UNMAP 오프로드를 하면 빠르다). 켜거나 채우지 못하면 LV를 지운다. 두꺼운 LV는 만들 때 자리를 잡으므로 VG가
  모자라면 만들기가 실패하고 게스트의 쓰기가 나중에 실패하지는 않는다. 가져오기·복사의 대상도 이렇게 만든 뒤
  `qemu-img convert -n --target-is-zero`로 써 넣고 끈다.
- **활성화의 수명.** LV는 쓰는 동안만 그 노드에서 켜져 있다. VM을 시작할 때 orbivisord가 디스크 LV를 배타 활성화하고
  (`lvchange -aey`), QEMU가 끝나면(멈춤·충돌·포기) 그리고 시작이 실패하면 끈다(`-an`. 끄지 못하면 경고만 남긴다).
  켜진 채 남은 LV(orbivisord가 그 전에 내려갔을 때 등)는 orbivisord가 시작할 때와 그 뒤 30분마다 끈다. 이때 이 노드에서
  실행 중이거나 시작하려는 VM의 디스크, 이 노드에서 끝나지 않은 작업의 볼륨, 만드는 중인 볼륨은 그대로 둔다.
- **다른 노드가 쓰는 중.** 다른 노드가 켜 둔 LV를 켜거나 지우거나 늘리려 하면 lvmlockd가 거절하고, Orbivisor는 잠시
  뒤 다시 해 볼 오류로 끝낸다("timed out waiting for another node to stop using the lv", VG 잠금이면 "… to release
  the shared vg lock"). VM은 꺼지지 않고 `starting`에서 다시 시도한다. **노드가 죽으면** 그 노드가 켜 둔 LV는 sanlock
  임대가 끝날 때까지(기본 수 분) 다른 노드에서 쓸 수 없다. 한 노드에서 **끄기가 실패하면**(경고만 남긴다) 그
  노드의 정리(orbivisord 시작 때와 30분마다)가 끌 때까지 다른 노드에서 그 볼륨을 켜거나 늘리거나 지울 수 없다(같은 일시
  오류).
- **볼륨 작업 노드.** LVM 명령은 LVM-thin처럼 하나에 60초를 넘으면 실패로 보되 LV를 바꾸는 명령은 죽이지 않고, 그
  표시가 노드마다 따로이므로 공유 LVM 볼륨의 만들기·지우기·크기 늘리기(쓰는 VM이 없을 때) 작업은 [Ceph RBD
  풀](#ceph-rbd-풀)처럼 풀이 준비된 온라인 노드 가운데 id가 가장 작은 노드가 한다. 가져오기는 올린 파일이 있는 노드,
  실행 중인 VM의 디스크 크기 늘리기는 VM의 노드에서 한다.
- **지우기·복제·크기.** 볼륨을 지우면 LV를 지운다(`lvremove`). 시간을 넘긴 만들기가 아직 돌고 있어 LV가 없으면 지운
  것으로 보지 않고 잠시 뒤 다시 해 본다. 풀을 지워도 Orbivisor 리소스만 지우고 VG와 그 안의 다른 LV는 그대로 둔다.
  복제·복사는 원본 LV를 켜서 읽고 끝나면 끈다. 대상 풀이 블록 풀이면 raw, 디렉터리·NFS 풀이면 qcow2로 만든다.
  크기 늘리기는 실행 중이어도 된다. `lvextend` 뒤 늘린 부분을 `blkdiscard -z`로 0으로 채우고(새 익스텐트에 지운
  볼륨의 옛 데이터가 남아 있을 수 있다. 시간 제한 없음) 실행 중이면 QEMU에 새 크기를 알린다. 꺼진 볼륨은 채우는
  동안만 배타 활성화한다. 늘리기 전 크기를 LV 태그(`opl-zero-from-…`)로 적어 두고 다 채우면 뗀다. 0 채우기가
  실패하면 작업이 실패하므로 **크기 늘리기가 실패하면 다시 한다**: LV가 이미 그 크기여도 남은 부분을 다시 채운다.
  다시 하기 전에 VM을 시작하거나 그 볼륨을 복제·복사하면 LV를 켤 때 남은 부분을 먼저 마저 채우고 태그를 뗀다(옛
  데이터를 내주지 않는다). 이 0 채우기도 남은 크기에 비례하므로 **0 채우기가 실패한 볼륨의 VM은 다음 시작이 오래
  걸릴 수 있다**. 크기 늘리기 작업이 실행 중인(`running`) 디스크의 VM은 켜지 않고 `starting`에서 기다리고(아직
  시작하지 않은(`pending`) 작업은 막지 않는다), VM이 켜지거나
  꺼지는 중이면 그 디스크의 크기 늘리기는 409 `vm_busy`다(모든 풀이 같다). 크기 늘리기 작업을 하던 **노드가
  죽으면** 그 작업은 그 노드가 돌아오거나 클러스터에서 빠질 때까지 끝나지 않으므로, 그동안 그 디스크의 VM은
  시작하지 않고 `starting`에서 기다린다(오프라인 노드의 아직 시작하지 않은 작업은 약 1분 뒤 실패로 정리된다).
- **호스트 LVM이 게스트 디스크를 읽지 않게.** [LVM-thin 풀](#lvm-thin-풀)과 같다(lvm2 기본값 `scan_lvs = 0`이면
  그대로 둔다).
