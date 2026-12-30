# 계획 194 설계: CephFS와 VM 공유 폴더

상태: 설계(2026-12-30). 로드맵 7. 앞 설계: 계획 56·130·131(Ceph 자동 구성), 계획 187(VM 옆 도우미 유닛), 계획 98(QEMU 격리).
S3 오브젝트 스토리지(RGW)는 계획 195, RBD 미러링 DR은 계획 196으로 나눈다.

## 1. 지금과 목표

관리형 Ceph는 블록(RBD)만 쓴다. 여러 VM이 같은 파일을 보려면 VM 하나를 NFS 서버로 만들어야 하고, 그 VM이 단일 장애점이 된다. ISO와 백업
파일을 둘 공유 풀도 NFS 장비가 있어야 한다.

목표
1. 관리형 Ceph에 파일 시스템(CephFS)을 몇 번의 누름으로 만들고, ISO·백업·디스크 이미지를 두는 공유 풀로 쓴다.
2. 폴더 하나를 여러 VM에 붙인다(**공유 폴더**). 게스트에 스토리지 망도 키도 주지 않고, 붙인 채 실시간 마이그레이션이 된다.

견줌(2026-12-30에 문서로 확인한 것. 확인하지 못한 칸은 "모름"):

| | vSphere(vSAN File Services) | Proxmox VE | 이 설계 |
|---|---|---|---|
| 파일 시스템 만들기 | 켜면 파일 서비스 VM이 뜸 | `pveceph mds create`, `fs create` | 화면·명령 하나로 MDS와 함께 |
| VM에 폴더 주기 | NFS·SMB. 게스트가 스토리지 망에 닿아야 함 | virtiofs 디렉터리 매핑 | virtiofs. 게스트에 망도 키도 없음 |
| 붙인 채 실시간 마이그레이션 | 됨(네트워크 마운트) | 개발 목록에 패치(2026-04). 출시 여부 모름 | 됨 |
| 폴더마다 크기 제한 | 됨 | 없음(손으로 xattr) | 됨 |
| 폴더마다 스냅샷 | 모름 | 없음(손으로 `.snap`) | 됨, 일정·보존. VM 안에서 꺼내 볼 수 있고 VM에서는 지울 수 없음 |
| 누가 어느 폴더를 붙일 수 있나 | 공유마다 네트워크 접근 제한 | `Mapping.Use` | 권한 폴더와 `share.use` |

하지 않는 것: 클러스터 밖의 컴퓨터에 NFS·SMB로 내보내기(vSAN File Services의 본래 쓰임. 주소 이중화와 AD 연동이 필요해 다른 계획), 파일 시스템
여럿, MDS 여럿을 함께 active로 두기(`max_mds` > 1), EC 데이터 풀, 공유 폴더 백업(§8), 일반 격리 컨테이너에 붙이기.

## 2. CephFS

### 2.1 만들기

`orbivisorctl ceph fs create [NAME] [--mds node1,node2]`(기본 이름 `files`). 순서는 웹의 Ceph 작성기와 같다: MDS Task(노드마다) → 파일 시스템 Task(mon 노드).

- **MDS**: `ceph mds add NODE`·`mds remove NODE`. 하나가 active, 나머지가 standby다. 기본은 메모리 여유가 큰 노드 둘. 하나만 두면 "MDS 노드가 꺼지면
  파일 시스템이 멈춘다"고 경고한다. 꾸러미 `ceph-mds`는 이때만 깐다. 이름은 노드 이름, 키는 `profile mds`.
- **풀**: 메타데이터 `{이름}-meta`, 데이터 `{이름}-data`. 복제 수·장치 종류·장애 영역은 [저장 정책](계획 130-4)의 복제 정책을 그대로 쓴다. 메타데이터 풀은
  `bulk`를 끄고 데이터 풀보다 복제 수를 낮추지 않는다.
- 끝나면 스토리지 풀 `{이름}`(백엔드 `cephfs`)을 등록한다. RBD 풀 만들기와 같은 자리다.
- 유지보수(계획 130-3): MDS 노드를 비우기 전에 `ceph mds ok-to-stop`을 함께 묻는다. 차례로 다시 시작은 mon → mgr → OSD → **MDS**(standby 먼저, active 나중) 순서다.
- 상태: `ceph fs status`를 보고서에 더한다. 노드의 Ceph 칸, 상태 화면의 MDS 표(active·standby·응답 없음), 파일 시스템 사용량.

### 2.2 풀 백엔드 `cephfs`

`PoolBackend::Cephfs { fs, path?, user?, conf? }`(기능 `ceph-fs`). NFS 풀과 같은 **파일 풀**이다: 노드마다 `{mount_root}/{풀 id}`에 커널 클라이언트로
마운트하고, 볼륨 파일·ISO·백업을 둔다. 늘 공유 풀이다. 바깥 Ceph의 CephFS도 `conf`·`user`로 쓴다.

- 마운트: `mount -t ceph -o nosuid,nodev,noexec,recover_session=clean,conf={conf}[,secretfile={비밀 파일}] {user}@.{fs}={path} DIR`. 키는 conf와 같은 폴더의
  `ceph.client.{user}.secret`(키만 든 `0600 root` 파일)이 있으면 거기서, 없으면 `mount.ceph`가 conf의 키링에서 읽는다. 명령 줄에 키가 없다.
- `recover_session=clean`은 늘 붙인다. 네트워크가 끊겨 MDS가 노드를 쫓아내면, 기본 마운트는 다시 이어져도 끝까지 `EACCES`다(§7). 붙이면 곧바로 다시 읽고 쓴다. 쫓겨날 때
  열려 있던 파일은 `EBADF`이고 아직 못 보낸 쓰기는 버려진다: 그 VM은 디스크 오류를 보고 멈추며, 다시 켜면 된다.
- 마운트 확인·뒤로 미루기·멈춘 마운트 다루기는 NFS의 것을 함께 쓴다(mountinfo의 종류에 `ceph`를 더함).
- 사용량은 `statfs`. 풀의 정체(`pool_identity`)는 `cephfs://<fsid>/<fs>/<경로>`.
- VM 디스크도 둘 수 있다(qcow2). 화면은 같은 Ceph의 RBD 풀이 있으면 그것을 먼저 권한다: 파일 시스템 한 겹이 더 있어 느리다.

### 2.3 키

RBD 클라이언트 키(`client.orbivisor`)에 CephFS 권한을 더하지 **않는다**. 그 키는 QEMU가 쥔다. 더하면 QEMU를 빼앗은 공격자가 모든 공유 폴더와 백업 파일을
읽는다. 따로 `client.orbivisor-fs`를 만들고(`mds 'allow rw fsname=…'`, `osd 'allow rw tag cephfs data=…'`) 노드의 root만 읽는 키링에 둔다. QEMU와 virtiofsd에는 주지 않는다.

이 키에는 **스냅샷(`s`)과 할당량·배치(`p`) 권한이 없다**. 그래서 VM이나 QEMU를 빼앗겨도 스냅샷을 지우거나 이름을 바꾸거나 제한을 풀지 못한다(§7). 노드의 root를 통째로 빼앗기면
Raft에 봉인해 둔 관리자 키를 풀 수 있으므로 이 벽이 막지 못한다.
스냅샷과 제한은 mon 노드의 Task가 관리자 키로 한다.

**키를 나누는 것만으로는 모자란다.** 지금 RBD 키의 OSD 권한은 풀을 정하지 않은 `profile rbd`라 모든 풀을 읽고 쓴다. 마운트는 못 해도 `rados`로 CephFS의 데이터·메타데이터
객체에 바로 닿는다(§7에서 확인). 그래서 RBD 키의 권한을 풀마다 준다.

- `mon 'profile rbd'`, `osd`·`mgr`는 `profile rbd pool=<풀>`을 풀 수만큼. 풀은 Ceph에 묻는다: `cephfs`·`rgw`·`mgr` 용도가 아닌 풀 전부(용도 표시가 없는 풀도 넣어 지금 쓰던 것이
  끊기지 않게 한다). 태그 권한(`allow rwx tag rbd *=*`)은 쓰지 않는다: mon이 스냅샷 번호를 줄 때 태그를 보지 않아 스냅샷이 실패한다(§7).
- 맞추는 때: RBD 풀을 만들고 지울 때, 키를 교체할 때, 등록된 RBD 스토리지 풀이 바뀔 때(대표 mon 노드의 에이전트), 그리고 **파일 시스템의 풀을 만들기
  전에**. 좁히지 못하면 파일 시스템을 만들지 않는다.
- 이미 켜져 있던 VM의 OSD 연결은 붙을 때의 넓은 권한을 계속 쥔다(§7). 새 QEMU 프로세스부터 좁다. 그래서 좁히기 전부터 켜진 VM을 상태에 보이고, 실시간 마이그레이션 한 번이면
  풀린다고 알린다. 저절로 옮기지는 않는다.

### 2.4 키 형식(aes256k)

Ceph 19.2.9(2026-12-29에 CentOS Storage SIG에 나옴)의 새 클러스터는 `aes256k` 키만 받는다. Orbivisor가 만드는 키는 옛 형식(`aes`)이라 **지금의 `ceph init`은 이 버전에서
실패한다**(§7: mon은 뜨지만 관리자 키가 `EACCES`). CephFS보다 먼저 고친다.

- 첫 mon을 만드는 노드가 꾸러미를 깐 뒤 `ceph-authtool`이 `--key-type`을 아는지 본다. 알면 저장된 키를 `aes256k`(종류 2, 비밀 32바이트)로 바꿔 적고 나서 mon 저장소를 만든다.
  mon이 하나라도 있으면 바꾸지 않는다. 모르면(Ubuntu 24.04의 19.2.3, Debian 13의 18.2.7) 지금 그대로다. 옛 형식을 허용하게 Ceph를 푸는 길은 고르지 않는다.
- `aes256k`를 쓰는 클러스터에 그것을 모르는 노드를 더하면 꾸러미를 올리라고 거절한다(지금은 주 버전만 본다).
- 옛 클러스터에서 키를 교체할 때: 모든 노드가 새 형식을 알면 새 형식으로 만든다. 그러면 Ceph의 `AUTH_INSECURE_CLIENT_KEY_TYPE` 경고도 사라진다.
- 커널 마운트에는 커널도 새 형식을 알아야 한다. Rocky 10의 6.12는 안다(`libceph`가 `krb5`에 기댐). 모르는 커널은 마운트가 오류 524로 실패하므로, 까닭을 "이 노드의 커널이 Ceph 키
  형식 aes256k를 모릅니다"로 알리고 배치가 그 노드를 뺀다.

키 교체(계획 131-3)는 두 키를 함께 바꾼다. 마운트는 붙을 때 읽은 키를 계속 쓰므로, 옛 키는 그 이름의 세션이 없을 때만 지운다(지금의 확인을 그대로 씀). 풀을
다시 마운트해야 새 키로 옮겨지므로, 옛 이름으로 마운트된 노드를 상태에 보인다.

## 3. 공유 폴더

### 3.1 자료형(기능 `shared-folders`)

새 종류 `SharedFolder`:

| 칸 | 뜻 |
|---|---|
| `pool` | 파일을 둘 풀. `cephfs`나 `nfs`(모든 노드가 같은 파일을 보는 파일 풀만). 만든 뒤 못 바꿈 |
| `quota_bytes` | 크기 제한. `cephfs`에서만(NFS는 노드가 강제할 길이 없어 400) |
| `snapshots` | `{every_hours, keep}`. `cephfs`에서만 |
| `folder` | 권한 폴더. 다른 리소스와 같다 |

상태: 사용량(`ceph.dir.rbytes`. NFS는 없음), 스냅샷 목록, 오류.

`VmSpec.shares[]`(최대 4): `{share, tag, read_only, owner}`. `tag`는 게스트가 마운트할 때 쓰는 이름(`[a-z0-9-]` 1~36자, VM 안에서 겹치지 않음).

`owner`(`{uid, gid}`, 비울 수 있음)는 **주인 하나로 보이기**다. 폴더의 모든 파일이 게스트에서 그 번호의 것으로 보이고, 누가 만들어도 주인이 같다(virtiofsd의 `squash-guest`·`squash-host`).
- CephFS: 비우면 게스트의 주인 번호가 그대로 남는다. 여러 사용자가 쓰는 폴더에 맞다.
- NFS: 늘 주인 하나이고 비우면 `0:0`이다. NFS는 권한을 서버가 판단해서, 번호를 그대로 두면 게스트의 일반 사용자가 자기 파일의 권한도 못 바꾼다(§7).

자리
- 관리형 CephFS: 폴더마다 subvolume 하나(`ceph fs subvolume create {fs} {id} --group_name orbivisor --size …`). mon 노드의 Task가 만든다. 제한과 스냅샷은 Ceph의 것을 그대로 쓴다.
- 바깥 CephFS와 NFS: `{풀}/shares/{id}/`. 관리자 키가 없으므로 제한과 스냅샷은 없다. root로 만들고 주인을 2000000000으로 바꾼다. 서버가 막으면(`root_squash`·`all_squash`)
  `shares`를 `1777`로 두고 그 사용자로 만든다. 그 사용자로 쓸 수 있으면 된 것이다(`all_squash`에서는 주인이 서버의 익명 번호로 보인다). 지울 때도 그 사용자로 비운다.

지우면 붙인 VM이 없을 때만 지운다(409 `share_in_use`). 내용이 있으면 이름을 다시 쳐서 확인한다.

### 3.2 붙이기

    게스트(virtiofs) ─ vhost-user-fs-pci ─ 유닉스 소켓 ─ virtiofsd(폴더 하나만 봄) ─ {풀}/shares/{id}

- 관리형 CephFS의 폴더는 풀의 마운트를 지나지 않고 **그 폴더만 따로 마운트**한다(`{mount_root}/shares/{id}`, 그 노드에서 첫 VM이 쓸 때 붙이고 마지막 VM이 끝나면 뗀다). 게스트의
  `df`에 제한이 디스크 크기로 보이고, virtiofsd가 폴더 밖을 볼 길이 마운트부터 없다.
- 공유 폴더마다 `virtiofsd` 유닛 하나(`opl-fs-<vm>-<n>`). QEMU보다 먼저 뜨고 QEMU가 끝나면 끝난다. 데몬이 다시 시작해도 그대로다.
- 게스트 메모리를 나눠 봐야 하므로 그 VM은 `memory-backend-memfd,share=on`으로 켠다. 공유 폴더가 없는 VM의 명령 줄은 바뀌지 않는다. 그래서 켜진 VM에 더한
  공유 폴더는 **다음에 껐다 켤 때** 붙고, 화면이 그렇게 알린다. 빼기도 같다.
- 꾸러미 `virtiofsd`(RPM `Recommends`). 없거나 1.13보다 낮은 노드는 기능 상태에 까닭을 알리고, 배치가 그 노드를 뺀다.
- 배치: 디스크의 풀과 똑같이 그 풀이 준비된 노드에만 놓는다.
- 게스트에서: Linux는 `mount -t virtiofs <tag> /mnt/…`. cloud-init을 쓰는 VM은 만들 때 마운트 자리를 주면 `mounts`에 넣는다. Windows는 virtio-win의 드라이버와
  WinFsp가 필요하다. 화면이 게스트 OS에 맞는 명령을 보인다.

### 3.3 실시간 마이그레이션

virtiofsd 1.11부터 상태를 옮길 수 있고 두 방식이 있다. `find-paths`(경로로 다시 엶)를 쓴다. `file-handles`는 `CAP_DAC_READ_SEARCH`가 필요하고, Proxmox 개발 목록의
시험에서 CephFS로는 실패했다.

- 두 노드의 같은 폴더이므로 경로가 같다. 옮기는 순간 게스트가 **열어 둔** 파일 가운데 다른 VM이 이름을 바꿨거나 이미 지워진 것은 다시 열지 못한다(게스트에서 다시 열면 된다. 닫힌 파일은 상관없다). `--migration-on-error guest-error`로 그 파일만 게스트에
  오류를 내고 이동은 이어 간다. 이동 전체를 실패시키지 않는다. 어느 파일인지는 원본·대상 노드의 저널(`opl-fs-*` 유닛)에 남는다. **줄인 것:** 몇 개가 그랬는지 이동 기록에 남기는 일은 하지 않는다 — virtiofsd는 그 수를 로그 문장으로만 알린다.
- FT VM에는 붙일 수 없다(409). 메모리를 담는 스냅샷도 막는다(USB와 같은 까닭: 되돌린 메모리와 지금의 파일이 다르다).

### 3.4 스냅샷

만들기·지우기·일정은 mon 노드의 Task가 한다(`ceph fs subvolume snapshot create|rm`).

게스트에는 `<마운트 자리>/.snap/`이 **읽기 전용으로 보인다**. VM 안에서 옛 파일을 스스로 꺼낼 수 있고 관리자를 부르지 않아도 된다. 만들기·지우기·이름 바꾸기는 노드 키에 권한이 없어
게스트의 root도 못 한다. 랜섬웨어가 폴더의 파일을 모두 망가뜨려도 스냅샷은 남는다. 화면이 게스트에서 꺼내는 명령을 보인다. 쓰는 중인 폴더를 통째로 되돌리는 기능은 두지 않는다.

## 4. 권한

새 권한은 `share.use` 하나다. 만들기·수정·지우기·스냅샷은 볼륨과 같은 `storage.allocate`다. 붙이려면 VM의 `vm.config`와 그 공유 폴더의 `share.use`가 함께 있어야 한다. 기본 역할은 디스크와
같게 준다. 폴더의 스토리지 할당량은 `quota_bytes`를 센다. 할당량이 있는 폴더에서는 `quota_bytes`가 꼭 있어야 한다.

## 5. 보안

- **RBD 키는 RBD 풀에만 닿는다**(§2.3). 지금은 모든 풀에 닿으므로 계획 195의 S3 풀에도 같은 벽이 필요하다.
- **virtiofsd는 폴더 하나만 본다.** 유닛은 일회용 사용자(`DynamicUser` 아님 — 파일 주인을 정해야 한다)를 쓰지 않고 `orbivisor-share` 사용자로 사용자 이름공간에서 돌며
  게스트의 모든 uid·gid를 그 이름공간 안으로 옮긴다. 호스트의 root 파일을 만들 수 없다. 네트워크 없음(`PrivateNetwork`), 마운트는 그 폴더만(`--sandbox`), seccomp 켬,
  메모리·작업 수 상한. 유닛 속성 넷(`NoNewPrivileges`·`ProtectKernelLogs`·`ProtectKernelTunables`·`ProtectHostname`)은 virtiofsd가 뜨지 않아 쓸 수 없다(§7). 대신
  `CapabilityBoundingSet=CAP_SETUID CAP_SETGID`로 `newuidmap`이 쓰는 둘만 남긴다.
- **유닛에는 폴더만 `/mnt`로 붙인다**(`BindPaths`, 읽기 전용이면 `BindReadOnlyPaths`). 데이터 디렉터리는 root만 들어갈 수 있어(0700) `orbivisor-share`는 풀의 경로를
  지나지 못한다. 경로를 열어 주는 대신 systemd가 그 폴더만 보여 준다.
- **저장소 서버에 심은 링크를 따라가지 않는다.** NFS 내보내기에 쓸 수 있는 다른 사용자가 폴더 자리에 심볼릭 링크를 먼저 만들어 두어도, 만들 때는 `O_NOFOLLOW`로 열어 주인과
  권한을 바꾸고, 켤 때는 디렉터리가 아니면 거절한다.
- **QEMU는 virtiofsd의 소켓 파일에 닿지 않는다.** 소켓은 유닛의 `0700` 실행 디렉터리에 있고, 데몬이 이은 뒤 연결된 fd를 QEMU에 넘긴다(USB와 같다). VM마다 다른 QEMU 사용자에게 폴더 쪽 권한을 줄 일이 없다.
- 마운트는 `nosuid,nodev,noexec`다. 게스트가 만든 setuid 파일이나 장치 파일이 노드에서 힘을 갖지 않는다.
- 게스트의 root는 호스트의 2000000000번부터로 옮겨진다(실험은 100000으로 했다. 그 근처는 `useradd`가 다른 사용자에게 주는 번호라 겹치지 않는 자리로 옮겼다). 게스트가 만든 파일의 주인은 노드의 root가 아니고, 장치 파일은 만들 수 없다(§7).
- 게스트가 심볼릭 링크로 폴더 밖을 가리켜도 게스트 안에서 풀린다. virtiofsd는 링크를 따라가지 않는다.
- SELinux: virtiofsd와 QEMU 사이 소켓은 그 VM의 범주로 붙인다. CephFS·NFS는 파일마다 라벨을 두지 않으므로 폴더 사이의 벽은 SELinux가 아니라 위의 이름공간이다.
  안내서에 적는다.
- `read_only`는 게스트의 마운트 옵션이 아니라 virtiofsd의 `--readonly`로 강제한다.
- **줄인 것:** 파일 수 상한(`ceph.quota.max_files`)은 걸지 않는다. Ceph의 subvolume 명령에 없고, 걸려면 노드 키에 할당량을 바꿀 권한(`p`)을 주어야 해서 §2.3의 벽이 약해진다. 안내서에 한계로 적는다.
- 같은 폴더를 붙인 VM끼리는 서로의 파일을 바꿀 수 있다. 붙이기 화면이 이미 붙은 VM을 보인다.
- 강화 VM(계획 104)과 기밀 VM(계획 106)에는 붙일 수 없다. 기밀 VM의 메모리는 호스트와 나눌 수 없고, 강화 VM은 장치 표면을 줄이는 것이 목적이다.
- 키: §2.3. API 응답·watch·감사 기록에 키가 없다.
- 합치기 전에 보안 검토를 한다.

## 6. API·CLI·화면

- `POST /ceph/mds`, `DELETE /ceph/mds/{node}`, `POST /ceph/fs`. 관리자만. mon·mgr Task와 한 번에 하나(409 `ceph_busy`).
- `GET·POST /shares`, `GET·PATCH·DELETE /shares/{key}`, `POST /shares/{key}/snapshots`, `DELETE /shares/{key}/snapshots/{name}`. 선언형(적용 묶음)에도 종류를 더한다.
- `orbivisorctl ceph fs create|status`, `ceph mds add|remove`, `pool create --cephfs FS[:/경로]`, `share create|list|get|set|delete|snapshot`, `vm share add|remove`.
- 화면: Ceph에 파일 시스템 칸(없으면 "파일 시스템 생성"), 스토리지 아래 **공유 폴더** 목록, VM 하드웨어 › 공유 폴더 추가. VM 만들기 화면에는 넣지 않는다(USB와 같다. API·CLI·선언형은 만들 때 붙일 수 있다).
- 경보: `ceph_fs_down`(active MDS 없음 — critical), `ceph_fs_no_standby`(warning), `share_nearly_full`(크기 제한의 90 %를 넘음, 문턱 고정 — warning), `share_failed`(virtiofsd가 끝남 — critical).

## 7. 실험으로 확인한 것

Docker(커널 6.1.30)의 Rocky 10 컨테이너에 진짜 Ceph 19.2.9: mon·mgr 하나, OSD 셋, MDS 둘. 스크립트와 출력은 `opLite-wt/deploy/p194/lab`.

| 물은 것 | 결과 |
|---|---|
| 지금 제품의 순서와 `aes` 키로 새 mon | `ceph mon stat`이 `errno 13`. `aes256k` 키면 정족수까지 됨 |
| 풀을 정하지 않은 `profile rbd` 키로 CephFS 풀 | 데이터 풀 목록 읽기 **됨**, 메타데이터 풀 쓰기 **됨**. 마운트는 거절 |
| `profile rbd pool=…` 키 | CephFS 풀은 읽기·쓰기·스냅샷 번호 모두 거절. RBD는 만들기·쓰기·스냅샷·보호·복제(다른 풀로도)·flatten·크기·내보내기·잠금·지우기 모두 됨 |
| 태그 키(`allow rwx tag rbd *=*`) | 스냅샷 만들기가 `EPERM` |
| 권한을 좁힌 뒤 전부터 붙어 있던 연결 | 5초 뒤에도 CephFS 풀을 읽음. 새 연결은 거절 |
| 새 마운트 문법과 `nosuid,nodev,noexec` | 됨. `/proc/self/mountinfo`의 종류는 `ceph`, 키는 `<hidden>` |
| 100 MiB 제한에 200 MiB 쓰기(상위 폴더를 마운트) | 101 MiB에서 멈춤 |
| `df`(상위 폴더를 마운트) | 폴더의 제한이 아니라 파일 시스템 전체 크기가 보임 |
| `.snap` | 만들기·읽기 전용·지우기 됨 |
| `conf=`과 `secretfile=`로 마운트 | 됨. 키가 틀리거나 없을 때와 파일 시스템 이름이 틀릴 때 모두 `no mds (Metadata Server) is up`(rc 32), 없는 경로는 `mount error 2` |
| MDS가 클라이언트를 쫓아냄 | 기본 마운트는 계속 `EACCES`. `recover_session=clean`은 새로 연 파일을 곧바로 읽고 씀. 쫓겨나기 전에 연 파일은 `EBADF`. `umount`는 둘 다 됨 |
| active MDS 정상 종료 | 쓰기가 3.1초 멈춤 |
| active MDS 강제 종료 | 쓰기가 14~15초 멈춤(`mds_beacon_grace` 15초). `allow_standby_replay`를 켜도 비슷함 → 켜지 않음. 한 번은 45초(재현 안 됨, 까닭 모름) |

같은 CephFS를 `noshare`로 두 번 마운트해(서로 다른 클라이언트) virtiofsd 1.13.2와 QEMU 10.0.13(TCG)으로 VM을 옮겼다. 게스트는 0.05초마다 한 줄씩 썼다. `opLite-wt/deploy/p194/vfs`.

| 물은 것 | 결과 |
|---|---|
| `find-paths`로 실시간 마이그레이션 | 됨. 멈춤 4~6 ms, 빠지거나 겹친 줄 없음 |
| 열어 둔 파일 | 그대로인 파일은 읽고 씀. 다른 클라이언트가 이름을 바꾼 파일과 지운 파일만 `EIO` |
| `file-handles` | 이동은 되지만 열어 둔 파일이 **모두** `EIO`(`open_by_handle_at`이 `EPERM`) |
| 비특권 사용자 + `--uid-map :0:100000:65536:` | 이동까지 됨. 파일 주인은 100000, 장치 파일은 못 만듦 |
| subvolume을 따로 마운트, 제한 64 MiB | 게스트의 `df`가 64 MiB로 보이고 62 MiB에서 멈춤 |
| 노드 키(`rw`)로 `.snap` | 읽기 됨. 만들기·지우기·이름 바꾸기와 제한·배치 바꾸기는 모두 `EACCES` |

systemd 257(Rocky 10 컨테이너)에서 virtiofsd 1.13.3을 `User=orbivisor-share` 유닛으로 띄웠다. `opLite-wt/deploy/p194/share`.

| 물은 것 | 결과 |
|---|---|
| `NoNewPrivileges=yes` | 뜨지 않음(`newuidmap`의 파일 권한이 듣지 않음) |
| `ProtectKernelLogs`·`ProtectKernelTunables` | 뜨지 않음(이름공간 안에서 `/proc`을 새로 마운트하지 못함). `ProtectHostname`은 혼자서는 되고 `ProtectSystem=strict` 등과 함께면 같은 까닭으로 뜨지 않음 |
| 나머지 21개(`CapabilityBoundingSet=CAP_SETUID CAP_SETGID`, `PrivateNetwork`, `ProtectSystem=strict`, `DevicePolicy=closed`, `RestrictNamespaces=user mnt pid net`, `SystemCallFilter=@system-service @mount @setuid`, `MemoryDenyWriteExecute` 등)를 함께 | 뜸. 호스트에서 본 사용자는 100000이고 seccomp 켜짐 |
| 위의 속성으로 **CephFS** 폴더 위에 띄우기 | 뜨지 않음. 파일 핸들이 있는 파일 시스템에서는 virtiofsd가 시작할 때 `open_by_handle_at`을 불러 보고, 필터가 프로세스를 죽인다(SIGSYS). `SystemCallErrorNumber=EPERM`을 더하면 뜸(앞의 실험은 overlay 위라 놓침) |
| 게스트에서 본 `.snap` | 이름은 `_<이름>_<번호>`. 읽기는 되고 지우기·덮어쓰기·만들기·이름 바꾸기·`chmod`는 모두 거절. `chmod g+s`도 `EPERM`(`RestrictSUIDSGID`) |
| root가 이은 연결된 fd를 다른 사용자의 QEMU에 `-chardev socket,fd=`로 | vhost-user 협상까지 됨. QEMU가 끝나면 virtiofsd도 끝남 |

커널 NFS 서버(4.2)의 내보내기 셋을 `nosharecache`로 두 번씩 마운트해 같은 시험을 했다. `opLite-wt/deploy/p194/share/{nfs,own,one-mig}.sh`.

| 물은 것 | CephFS | NFS `no_root_squash` | NFS `root_squash` | NFS `all_squash` |
|---|---|---|---|---|
| root가 폴더 주인을 100000으로 | 됨 | 됨 | `EPERM`. `1777` 아래에 100000 사용자로 만들면 됨 | `EPERM`. 주인은 65534이지만 쓰기는 됨 |
| 게스트 root의 `chown` | 됨 | `EPERM` | `EPERM` | `EPERM` |
| 게스트 일반 사용자가 자기 폴더를 `0700`으로 | 됨 | **`EPERM`** | **`EPERM`** | **`EPERM`** |
| 주인 하나로 보이기: 일반 사용자의 만들기·`chmod`·읽기, root의 읽기·지우기 | 됨 | 됨 | 됨 | 됨 |
| 실시간 마이그레이션(두 방식 모두) | 됨 | 됨. 멈춤 4~12 ms | 됨. 3~8 ms | 됨. 4~6 ms |

마이그레이션에서 빠지거나 겹친 줄은 없었다. 주인 하나로 보이면 게스트 안의 사용자끼리는 서로의 `0600` 파일을 막지 못한다(주인이 같음).

## 8. 한계

- NFS의 공유 폴더는 주인이 하나다. 게스트 안의 사용자마다 주인을 나누려면 CephFS를 쓴다. 붙이기 화면과 안내서가 그렇게 알린다.
- 공유 폴더는 VM 백업에 들어가지 않는다. VM을 되돌려도 폴더는 그대로다. 화면의 VM 백업 칸이 그렇게 알린다. CephFS면 스냅샷 일정을 권한다. 스냅샷은 같은 Ceph에 있으므로 Ceph를
  잃으면 함께 잃는다.
- 실험실에는 Ceph가 없다. 관리형 Ceph는 systemd 컨테이너 셋(각각 진짜 `orbivisord`)에서 시험한다. 진짜 디스크와 네트워크의 속도는 재지 않는다.

## 9. 시험

- 단위: 명령 글(`FakeRunner`), 마운트 인자, conf·키링, 보고서 읽기(실험에서 얻은 진짜 출력), 자료형의 옛 바이트.
- 컨테이너 셋: 관리형 Ceph 만들기부터 MDS 장애, 유지보수, 키 교체까지 진짜 Ceph로.
- 실험실: NFS 풀의 공유 폴더로 두 노드 사이 마이그레이션 왕복, 게스트가 쓰는 중에. SELinux Enforcing.
- 보안: 게스트가 폴더 밖을 읽고 쓰려는 시도(링크, `..`, `.snap`, 장치 파일, setuid), 크기 제한 넘기기.

## 10. 나눠 하기

0. 194-0 키 형식 aes256k(지금의 `ceph init` 고침)와 풀마다 주는 RBD 권한.
1. 194-1 자료형과 기능 상수, MDS·파일 시스템 Task, 상태 보고서.
2. 194-2 `cephfs` 풀 백엔드와 키.
3. 194-3 공유 폴더 종류, 폴더 만들기·크기 제한·스냅샷.
4. 194-4 virtiofsd 유닛, QEMU 명령, 배치, 마이그레이션.
5. 194-5 권한·감사·경보·CLI·선언형.
6. 194-6 화면·안내서·꾸러미.
7. 194-7 보안 검토, 컨테이너 셋 전체 시험, 실험실.
