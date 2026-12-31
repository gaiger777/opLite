# 게스트 도구 — 에이전트 자동 설치와 Orbivisor 게스트 에이전트

게스트 에이전트가 있으면 Orbivisor가 게스트의 OS·주소·파일 시스템을 보이고, 에이전트로 깔끔하게 끄고, 스냅샷·백업 때 파일 시스템을
얼리고, 비밀번호를 바꾸고, 백업 파일을 게스트 안으로 되돌려 쓴다([VM › 게스트 에이전트](vms.md#게스트-에이전트)). 계획 96은 두 가지를 더한다.

- **자동 설치**: VM을 만들 때 "게스트 에이전트 자동 설치"(`guest_agent.install`)를 켜면 처음 켤 때 **게스트 도구 CD**(`OBVTOOLS`)를 달고
  cloud-init(Windows는 cloudbase-init)으로 에이전트를 깐다. 망이 끊겨도 CD의 Orbivisor 에이전트가 깔린다. 에이전트가 처음 답하면 CD를 뺀다.
- **Orbivisor 게스트 에이전트**(`orbivisor-agent`): qemu-guest-agent와 같은 규약을 말하는 Rust 에이전트다. 지금 기능이 그대로 돌고, 게스트 안
  지표(메모리·CPU·부하·상위 프로세스), 얼리기 앞뒤 훅(앱 일관 백업), 앱 건강 검사, 서명을 확인하는 업데이트를 더한다.

계획 129는 Windows용 Orbivisor 에이전트 MSI를 도구 ISO에 넣고, 핫플러그로 더한 vCPU·메모리를 게스트 안에서 켜며(VM 상세에
"게스트에 적용됨"), 웹 VM 만들기에서 cloud-init을 쓰면 자동 설치를 켜 둔다.

설계는 [게스트 도구 설계](../superpowers/specs/2026-12-10-guest-tools-design.md), 계획은 [계획 96](../superpowers/plans/2026-12-10-plan96-guest-tools.md)·
[계획 129](../superpowers/plans/2026-12-18-plan129-guest-agent-2.md).

- [쓸 수 있는 때](#쓸-수-있는-때)
- [자동 설치 켜기](#자동-설치-켜기)
- [운영체제별로 무엇을 하나](#운영체제별로-무엇을-하나)
- [설치 상태와 문제 풀기](#설치-상태와-문제-풀기)
- [손으로 깔기](#손으로-깔기)
- [Orbivisor 게스트 에이전트](#orbivisor-게스트-에이전트)
- [에이전트 업데이트](#에이전트-업데이트)
- [노드의 도구 ISO](#노드의-도구-iso)
- [한계](#한계)

## 쓸 수 있는 때

- 모든 노드가 기능 `guest-tools`를 알려야 `guest_agent.install`·`guest_agent.kind`가 든 VM 스펙을 받는다(아니면 **409** `cluster_upgrading`).
  기본값(`install` 끔, `kind: auto`)은 스펙에 쓰지 않으므로 옛 VM과 옛 노드는 그대로다.
- 노드에 꾸러미 `orbivisor-guest-tools`(도구 ISO)가 깔려 있어야 그 노드에서 도구 CD를 단다. 없으면 설치 상태가 `failed`(`this node has no guest
  tools ISO …`)이고 VM은 그대로 켜진다.
- q35 VM은 도구 CD가 SATA 자리 하나를 쓴다(디스크·CD·씨앗과 합쳐 6개 — 넘으면 **400** `… and the guest tools drive do not fit`).

## 자동 설치 켜기

```bash
orbivisorctl vm create web --memory 2048 --disk root --ci-user ops --ci-ssh-key @~/.ssh/id_ed25519.pub \
  --guest-agent-install                      # 종류는 기본 auto
orbivisorctl vm create db ... --guest-agent-install --guest-agent-kind orbivisor
orbivisorctl vm set web --guest-agent-install off
orbivisorctl vm get web                      # guest agent: on (freeze fs, shutdown agent, install)
                                             # guest tools: done (qemu_ga 9.2.0)
```

- API: `guest_agent: { install: true, kind: "auto" | "qemu_ga" | "orbivisor" }`. 선언형 `VirtualMachine.spec.guest_agent`, Terraform
  `orbivisor_vm.guest_agent`도 같은 칸이다.
- 웹: VM 만들기·고치기의 **보안 › 게스트 에이전트**에서 "게스트 에이전트 자동 설치"와 "에이전트 종류"(고른 종류의 한 줄 설명이
  아래에 보인다). 웹 VM 만들기는 cloud-init(Windows는 cloudbase-init)을 켜면 자동 설치와 에이전트 채널을 **켜 둔다** — 모든
  노드가 `guest-tools`를 알고 도구 ISO가 있는 노드가 있을 때만, 사용자가 그 칸을 직접 고르기 전까지다. API·CLI·선언형의
  기본값은 그대로 끔이다(옛 클라이언트·스크립트가 바뀌지 않게).
- 종류:

  | `kind` | 깔기 | 쓰기 |
  |---|---|---|
  | `auto`(기본) | 배포판 `qemu-guest-agent`를 깔아 보고, 저장소에 못 닿거나 꾸러미가 없으면 CD의 Orbivisor 에이전트(Windows: virtio-win CD의 qemu-ga MSI, 없으면 CD의 Orbivisor 에이전트 MSI) | 둘 다 있으면 Orbivisor 에이전트 |
  | `qemu_ga` | 배포판 `qemu-guest-agent`만(Windows는 virtio-win CD의 MSI) — 못 깔면 실패 | qemu-ga |
  | `orbivisor` | CD의 Orbivisor 에이전트(망 필요 없음, Windows는 CD의 MSI) | Orbivisor 에이전트 — 이미지에 미리 깔린 qemu-ga(Rocky·RHEL 클라우드 이미지)가 먼저 답해도 Orbivisor 에이전트가 답할 때까지 설치 중이다 |

  무엇을 고르나: qemu-ga는 주소·OS 보기, 깔끔한 끄기, 스냅샷 때 파일 시스템 얼리기, 비밀번호, 파일 복원을 한다. Orbivisor
  에이전트는 그 위에 게스트 안 지표, 앱 일관 훅·건강 검사, 핫플러그한 vCPU·메모리 자동 켜기(Linux)를 더한다. **Windows는
  `auto`(= virtio-win을 붙였으면 qemu-ga)를 권한다** — Orbivisor 에이전트는 Windows에서 파일 시스템을 얼리지 못한다(아래 한계).
  지표·훅이 더 중요하고 스냅샷이 crash-consistent여도 되면 `orbivisor`다. Windows `auto`는 둘을 함께 깔지 않는다(둘 다 있으면
  호스트가 Orbivisor 포트를 써서 VSS 얼리기를 잃는다).

- 자동 설치나 `orbivisor` 종류는 QEMU에 둘째 virtio-serial 포트 `io.orbivisor.agent.0`을 단다(같은 컨트롤러 — PCI 장치는 늘지 않음). 장치라
  실행 중에 켜거나 끄면 다음 재시작 때 적용된다(보류 `agent_port`).

## 운영체제별로 무엇을 하나

| 게스트 | 길 |
|---|---|
| Linux(cloud-init) | 씨앗의 **vendor-data**를 MIME multipart로 바꿔 사용자 vendor-data(있으면 그대로) 옆에 셸 스크립트 부분을 더한다. cloud-init의 `scripts_vendor`가 첫 부팅에 한 번 돌려 `OBVTOOLS` CD를 붙이고 `linux/install.sh`를 돈다(apt·dnf·yum·zypper·apk·pacman, systemd·OpenRC·SysV). 사용자 user-data는 건드리지 않는다 |
| FreeBSD(cloud-init) | 같은 스크립트가 `/dev/iso9660/OBVTOOLS`를 붙이고 `freebsd/install.sh`(`pkg install qemu-guest-agent`, 안 되면 CD의 에이전트) |
| Windows(cloudbase-init) | cloudbase-init은 vendor-data를 읽지 않으므로 **user-data를 multipart로 감싸** `#ps1_sysnative` 부분(`orbivisor-guest-tools.ps1`)을 더한다. `windows\install.ps1`이 VirtIO Serial 드라이버를 확인하고(없으면 virtio-win CD가 붙어 있을 때 거기서 깖) MSI를 조용히 깐다. VM 스펙 `guest_os: windows`여야 이 길을 쓴다 |
| cloud-init 없는 VM | 도구 CD만 단다 — [손으로 깔기](#손으로-깔기), Linux 템플릿은 [디스크에 넣기](#cloud-init-없는-linux-템플릿에-넣기) |

- instance-id는 바꾸지 않는다: 설치가 끝나 이 부분을 빼도 cloud-init이 인스턴스 일(SSH 호스트 키 등)을 다시 하지 않는다.
- 사용자가 user-data에서 `vendor_data: {enabled: false}`로 vendor-data를 끄면 설치가 돌지 않는다(→ `failed`).
- RHEL 계열 qemu-ga의 기본 정책(`/etc/sysconfig/qemu-ga` — `guest-exec`·`guest-file-*` 막음)은 고치지 않는다. 파일 복원 쓰기가 막힌 까닭은 웹이
  지금처럼 보인다.

## 설치 상태와 문제 풀기

VM 상태 `guest_tools`: `pending`(다음 시작 때 깖) → `installing`(CD를 달고 켬) → `done`(에이전트 종류·판) 또는 `failed`(까닭). VM 상세의
**게스트** 탭 위 띠와 `vm get`의 `guest tools:` 줄에 보인다.

- 에이전트가 처음 답하면 `done`이고 CD 매체를 뺀다(드라이브는 그 QEMU가 꺼질 때까지 빈 채 남음). 다음 시작부터는 CD도 설치 부분도 없다.
- 켠 뒤 **20분** 안에 답이 없으면 `failed`다(VM은 그대로 돌고 CD는 남겨 손으로 깔 수 있음). 게스트 안 기록은 `/var/log/orbivisor-tools.log`
  (Windows `%ProgramData%\Orbivisor\tools.log`).
- **다시 설치**: 웹 게스트 탭의 "다시 설치", `orbivisorctl vm guest reinstall web`, `POST /vms/{key}/guest/tools/reinstall` — 상태를 `pending`으로
  되돌리고 다음 시작 때 다시 단다. 켜져 있으면 VM을 다시 시작해야 한다.
  - Linux·FreeBSD(cloud-init)는 같은 인스턴스라 첫 설치 부분(`scripts_vendor`)이 다시 돌지 않으므로, 다시 깔기는 새 **다시 깔기 표**
    (16자 16진, 상태 `guest_tools.reinstall`)를 함께 쓰고 노드가 vendor-data에 첫 설치 부분 대신 부팅마다 도는 boothook 부분
    (`text/cloud-boothook`, `orbivisor-tools-reinstall.sh`)을 넣는다(계획 141). 게스트의 `/var/lib/orbivisor-agent/reinstall`이 이 표가
    아니면 같은 설치를 떼어 돌리고(systemd면 `systemd-run --unit=orbivisor-tools-reinstall`, 아니면 `nohup` — cloud-init을 막지 않음),
    성공한 뒤에만 표를 적는다 — 실패하면 다음 부팅(게스트 안 다시 시작 포함)에 다시 한다. instance-id는 그대로라 SSH 호스트 키·비밀번호·
    사용자 `runcmd` 같은 인스턴스 일은 다시 돌지 않는다. 사용자 user-data의 `bootcmd`·`runcmd`에 덮이지 않는다(cloud-config가 아님).
  - 옛 에이전트가 먼저 답하면 `done`이 옛 판으로 잠깐 보이고, 다시 돈 설치가 에이전트를 바꾸면 판이 따라 바뀐다. 이 켜기에서는 `done`이
    되어도 도구 CD를 빼지 않는다(설치가 읽는 중일 수 있음 — VM이 꺼질 때 빠지고 다음 시작부터는 달지 않음).
  - 모든 노드가 기능 `guest-tools-rerun`을 알아야 표를 쓴다. 옛 노드가 섞여 있으면 표 없이 예전처럼(cloud-init 게스트는
    [손으로 깔기](#손으로-깔기) 또는 [에이전트 업데이트](#에이전트-업데이트)).
- **이미 깔린 Orbivisor 에이전트**: Linux `install.sh`는 깔린 바이너리가 CD의 것과 SHA-256이 다르면(CD의 `SHA256SUMS`로 확인한 뒤)
  바이너리만 원자적으로 바꾸고 서비스를 다시 시작한다(기록 `updated orbivisor-agent`). 정책·훅·서비스 파일은 덮지 않는다. 같으면 아무것도
  하지 않는다(`orbivisor-agent is already installed`). 도는 VM을 다시 켜지 않고 바꾸려면 [에이전트 업데이트](#에이전트-업데이트).
- 설치 중(`installing`)에는 라이브 마이그레이션이 **409** `vm_busy`다(받는 쪽은 도구 드라이브를 빈 채로 단다). 끝나거나 실패하면 옮길 수 있다.

## cloud-init 없는 Linux 템플릿에 넣기

cloud-init이 없는 이미지는 첫 부팅에 에이전트를 깔 길이 없다. 템플릿을 만들 때 꺼진 디스크에 넣어 두면 거기서 배포한 VM이 첫 부팅부터
답한다.

```bash
orbivisorctl template convert alpine-base --guest-tools
orbivisorctl image get alpine-3.20 --pool local --template alpine --network lan --guest-tools
```

웹은 "템플릿으로 변환" 확인 창과 이미지 받기의 템플릿 칸에 **디스크에 게스트 에이전트 추가**가 있다(처음에는 꺼짐).

- **되는 디스크**: ext4·XFS·Btrfs 볼륨(파티션, 통째 디스크, LVM)에 Linux 루트가 하나뿐이고 systemd·OpenRC·SysV로 뜨는 게스트. 루트가 없거나
  둘이거나, `/usr`·`/etc`를 따로 떼었거나, CPU 종류가 다르거나, init을 모르면 아무것도 쓰지 않고 Task가 까닭과 함께 실패한다. VM은 그대로다.
- **넣는 것**: 도구 ISO의 정적 에이전트(`/usr/local/sbin/orbivisor-agent`), 정책(`/etc/orbivisor-agent/policy.toml` — 있으면 두고 간다),
  서비스 파일과 켜는 링크. 꾸러미는 깔지 않는다. VM의 `guest_agent`는 `orbivisor`가 된다.
- **필요한 것**: VM(받기는 받는 노드)의 노드에 파일 복원 도우미 이미지(`orbivisor-restore` — 없으면 409 `file_restore_unavailable`)와 게스트 도구
  ISO(없으면 409 `guest_tools_missing`). 도우미는 파일 복원과 같은 세션 상한을 나눠 쓴다. 모든 노드가 기능 `guest-tools-inject`를 알아야 한다.
- **보안**: 호스트는 게스트 파일시스템을 마운트하지 않는다. 망이 없는 일회용 도우미 VM이 디스크를 열고, 넣는 파일의 자리는 도우미 안에 고정이며
  이미지의 심볼릭 링크는 그 루트 안에서만 푼다. ISO의 파일은 `SHA256SUMS`와 맞아야 한다.
- 이미지를 받아 넣다가 실패하면 받은 볼륨은 남는다.

## 손으로 깔기

도구 CD가 붙어 있으면(자동 설치가 `failed`였거나 cloud-init이 없는 VM):

```bash
# Linux
sudo mount /dev/disk/by-label/OBVTOOLS /mnt && sudo sh /mnt/linux/install.sh --kind auto
# FreeBSD
mount_cd9660 /dev/iso9660/OBVTOOLS /mnt && sh /mnt/freebsd/install.sh
# Windows(관리자 PowerShell)
powershell -ExecutionPolicy Bypass -File D:\windows\install.ps1 -Kind auto
```

CD가 없으면 VM에 `/usr/share/orbivisor/guest-tools/orbivisor-guest-tools-<판>.iso`를 CD로 넣어도 된다(그 경로를 가진 ISO 풀이 있을 때).

## 데이터베이스 VM

VM 스냅샷·백업은 **모든 디스크의 같은 시점**이다. 데이터·로그·ASM 디스크가 여러 볼륨·여러 풀에 나뉘어 있어도 같다. 그래서 아무것도 하지 않아도
PostgreSQL·InnoDB·Oracle·SQL Server는 전원이 끊긴 뒤처럼 자기 로그로 복구해 열린다. 훅은 그 위에서 복구를 짧게 하고(체크포인트), 로그
복구가 없는 표(MyISAM)까지 맞춘다. DB 자체의 백업(RMAN·`pg_basebackup`·덤프)과 시점 복구(PITR)를 대신하지는 않는다.

Orbivisor 에이전트를 깔면 훅이 `/usr/local/share/orbivisor-agent/hooks`에 있다. **기본은 꺼짐**이고 링크로 켠다(게스트 안에서 root로).
템플릿에 넣은 에이전트(오프라인 넣기)에는 훅이 없으므로 도구 CD의 `linux/hooks`에서 복사한다.

```sh
H=/usr/local/share/orbivisor-agent/hooks; D=/etc/orbivisor-agent/hooks.d
ln -s $H/postgresql $D/pre-freeze/50-postgresql
ln -s $H/mysql $D/pre-freeze/50-mysql && ln -s $H/mysql $D/post-thaw/50-mysql     # 두 곳 모두
ln -s $H/oracle $D/pre-freeze/50-oracle
$D/pre-freeze/50-postgresql freeze; echo $?                                       # 0이면 됨
```

| DB | 훅이 하는 일 | 접속 |
| --- | --- | --- |
| PostgreSQL | `CHECKPOINT`(포트가 여럿이면 `/etc/orbivisor-agent/postgresql.conf`에 `PGPORTS="5432 5433"`) | `postgres` 계정의 peer 인증 |
| MySQL·MariaDB | 찍는 동안만 `FLUSH TABLES WITH READ LOCK`. 20초 안에 잠그지 못하면 실패, 녹이기가 오지 않아도 3분 뒤 풀림 | root 소켓 인증, 아니면 `/etc/orbivisor-agent/mysql.cnf`(root만 읽게 0600) |
| Oracle(파일 시스템·ASM) | 도는 인스턴스마다 `ALTER SYSTEM CHECKPOINT`, ARCHIVELOG면 `ARCHIVE LOG CURRENT` | 인스턴스 주인의 OS 인증, `ORACLE_HOME`은 `/etc/oratab` |
| SQL Server | 훅 대신 virtio-win의 qemu-ga(`kind: qemu_ga`)가 VSS로 얼린다 | — |

- **Oracle을 `BEGIN BACKUP`에 넣지 않는다.** 백업 모드는 파일마다 시점이 다른 사본을 위한 것이다. 그 상태로 찍은 사본은 `ALTER DATABASE END
  BACKUP`을 해야 열리고, 훅이 도중에 죽으면 운영 DB가 백업 모드에 남는다. ASM 디스크 그룹도 모든 디스크가 이 VM의 것이면 시점이 같다. 여러 VM이
  나눠 쓰는 디스크(RAC)는 스냅샷·백업을 거절한다(409 `shared_disk`) — RMAN을 쓴다.
- 도구를 다시 깔거나 올리면 `share/orbivisor-agent/hooks`의 파일은 새 판으로 바뀐다. 고쳐 쓰려면 링크 대신 `hooks.d`에 복사해 고친다.
- 훅이 실패하면 스냅샷·백업은 성공하고 `consistency`가 `crash`, 경고에 훅 이름이 남는다. 훅의 출력은 호스트로 보내지 않는다.
- HA 게스트 감시는 훅이 도는 동안을 무응답으로 세지 않는다.

## Orbivisor 게스트 에이전트

- 바이너리 하나(`/usr/local/sbin/orbivisor-agent`, 정적 — glibc 판과 상관없음). 포트 `io.orbivisor.agent.0`이 있으면 그것을, 없으면
  `org.qemu.guest_agent.0`을 연다. 끊기면 다시 연다.
- 호스트는 VM마다 Orbivisor 포트에 먼저 묻고, 답하면 모든 에이전트 호출(정보·얼리기·끄기·비밀번호·파일)을 그 포트로 보낸다. 답이 없으면 qemu-ga
  포트를 쓰고 5분 뒤 다시 묻는다. 게스트 정보의 `agent_kind`가 어느 쪽인지 알린다.
- **게스트 내부 지표**(`orbivisor-metrics`): CPU 사용률·CPU 수, 메모리(전체·쓸 수 있음·캐시·스왑), 부하 평균, CPU를 많이 쓰는 프로세스 10개.
  웹 게스트 탭 "게스트 내부 지표", `GET /vms/{key}/guest`의 `info.metrics`, Prometheus `orbivisor_vm_guest_memory_available_bytes`·
  `orbivisor_vm_guest_memory_total_bytes`·`orbivisor_vm_guest_cpu_ratio`(레이블 `vm_id`, 그 VM이 도는 노드가 냄).
- **얼리기 훅**: `/etc/orbivisor-agent/hooks.d/pre-freeze/*`(얼리기 전)와 `post-thaw/*`(녹인 뒤)를 이름 순으로 돈다(단계마다 훅 모두 합쳐
  60초, 넘으면 실패 — 호스트는 75초 기다린다. post-thaw는 앞의 훅이 시간을 다 써도 저마다 5초는 돈다). 모든 풀에서 돈다(계획 160). 인자는 `freeze`·`thaw`다. pre-freeze가
  실패하면 얼리지 않고(그 스냅샷·백업은 crash-consistent 경고) post-thaw를 돈다. PostgreSQL·MySQL·Oracle 훅은
  깔려 있고 켜기만 하면 된다([데이터베이스 VM](#데이터베이스-vm)). 로컬 디스크 복제는 회차마다 훅을 돈다.
- **상태 검사**: `/etc/orbivisor-agent/health.d/*`(종료 0 = 건강, 30초) — `orbivisor-health`.
- **정책 파일** `/etc/orbivisor-agent/policy.toml`(게스트 주인이 고침, 도구를 다시 깔아도 덮지 않음):

  ```toml
  deny = ["guest-set-user-password"]          # 거절할 명령
  allow_exec = ["/bin/mkdir", "/bin/mv", "/bin/rm", "/usr/bin/mkdir", "/usr/bin/mv", "/usr/bin/rm"]
  allow_file_paths = []                       # guest-file-open 경로 앞부분(비면 모두)
  auto_online = true                          # 핫플러그한 vCPU·메모리 켜기(Linux, 없으면 켬)
  ```

  기본은 `guest-exec`를 파일 복원이 쓰는 프로그램만 연다. `guest-sync*`·`guest-ping`·`guest-info`·`orbivisor-hello`는 막을 수 없다(호스트가
  에이전트를 찾는 명령). 정책 파일을 읽지 못하면 에이전트가 켜지지 않는다(오타로 막은 명령이 열리지 않게).
- **OS 보안 패치**(`orbivisor-patch-check`·`orbivisor-patch-apply`·`orbivisor-patch-status`, 계획 199): 보안 공지를 확인하고 패치를 설치한다. 호스트가
  보내는 것은 범위(보안만·모두)와 원본(게스트의 저장소·연결한 패치 디스크)뿐이고, 에이전트는 정해진 dnf·apt 명령만 셸 없이 돈다. 서명은 게스트에 이미 있는
  배포판 키로 확인한다. 막으려면 정책에 `deny = ["orbivisor-patch-apply"]`(확인도 막으려면 `orbivisor-patch-check`)를 적는다. 쓰는 법은
  [패치와 업그레이드](patching.md#os-보안-패치호스트와-게스트-계획-199-기능-os-patching).
- **미끼 파일**(`orbivisor-canary`, 계획 203): [랜섬웨어 대응](backup.md#랜섬웨어-대응) 정책이 켜면 사용자 폴더(Linux `/home/*`·`/srv`, Windows 사용자의 문서와
  바탕 화면, 32개까지, 네트워크 파일 시스템은 빼고)에 숨김 파일 `.!accounts.docx`·`.~records.xlsx`를 두고, 호스트가 물을 때마다(10초) 바뀌었는지 답한다. 파일의 첫 줄에 에이전트가
  두었다고 적혀 있다. 이미 있는 파일은 덮어쓰지 않고, 정책을 끄면 내용이 그대로인 것만 지운다. 백업 프로그램이나 바이러스 검사가 읽는 것은 신호가 아니다. 막으려면
  정책에 `deny = ["orbivisor-canary"]`를 적는다.
- **NIC 주소 다시 올리기**(`orbivisor-net-apply`, 계획 128): 켜진 VM의 NIC 주소를 바꾼 뒤 웹의 "에이전트로 적용"·`orbivisorctl vm guest
  net-apply`가 부른다. 호스트가 보내는 것은 MAC·DHCP 여부·주소/접두사·게이트웨이·DNS뿐이고(IPAM이 정한 값, 사용자 글 없음), 에이전트는
  다시 검사한 뒤 **MAC으로만** 인터페이스를 찾아 셸 없이 정해진 프로그램을 돈다(단계마다 30초):

  | 게스트 | DHCP | 고정 주소 |
  | --- | --- | --- |
  | Linux, NetworkManager가 그 장치를 다룸 | `nmcli device up` | `nmcli device modify`(지금만 — 다시 켜면 연결 설정) |
  | Linux, systemd-networkd | `networkctl reconfigure`(DHCP를 처음부터 다시) | `ip addr`·`ip route`(지금만) |
  | Linux, 그 밖 | `dhclient -r` 뒤 `dhclient` | `ip addr`·`ip route`(지금만) |
  | Windows | `ipconfig /release`·`/renew` | `netsh interface ipv4 set address`·`set dnsservers`(남음) |

  "지금만"인 것은 게스트를 다시 켜면 게스트 설정(cloud-init이면 새 주소)을 따른다. 기본으로 열려 있고, 막으려면 `deny =
  ["orbivisor-net-apply"]`. 막으면 `guest-info`가 `enabled: false`로 알리고 호스트는 콘솔 안내로 돌아간다.
  주의: 고정 주소 적용은 그 NIC의 IPv4 주소를 **통째로 바꾼다** — 게스트가 손으로 더 올린 주소(VIP 등)도 지워진다. 그런 게스트는
  `orbivisor-net-apply`를 막고 게스트 안에서 바꾼다. 같은 MAC의 장치가 여럿이면(본딩·VLAN 하위 장치) 실제 장치(`/sys/class/net/<이름>/device`가
  있는 것) 하나만 고르고, 그래도 여럿이면 거절한다.
- **qemu-ga로 "에이전트로 적용"**: `orbivisor-net-apply`가 없는 에이전트(qemu-ga, 옛 Orbivisor 에이전트)에는 `guest-exec`가 열려 있을 때만
  정해진 명령을 보낸다(기본 정책은 열지 않는다 — 기본을 넓히지 않는다). 게스트 관리자가 고르면 연다 — qemu-ga는 `/etc/sysconfig/qemu-ga`의
  `--allow-rpcs`(RHEL·Rocky)나 `--block-rpcs`에서 `guest-exec`·`guest-exec-status`를, 옛 Orbivisor 에이전트면 `allow_exec`에 프로그램을:

  ```toml
  allow_exec = ["/usr/bin/networkctl", "/usr/bin/nmcli", "/usr/sbin/dhclient"]      # Linux — 쓰는 것만
  # allow_exec = ['C:\Windows\System32\ipconfig.exe', 'C:\Windows\System32\netsh.exe']   # Windows(정확히 같은 경로)
  ```

  호스트가 보내는 argv는 [네트워크 — 켜진 VM의 주소 바꾸기](network.md#켜진-vm의-주소-바꾸기)에 있다.
  RHEL·Rocky(SELinux 강제)에서는 이 길로 NetworkManager를 다룰 수 없다 — qemu-ga 영역(`virt_qemu_ga_t`)이 NetworkManager에
  D-Bus 메시지를 보내는 것을 정책이 막아 `nmcli`가 "NetworkManager is not running"(8)으로 끝난다(`virt_qemu_ga_run_unconfined`로도
  풀리지 않음, 2026-12-23 Rocky 10.3에서 확인). 그런 게스트는 Orbivisor 에이전트(종류 `orbivisor`)를 쓰거나 콘솔에서 `nmcli device up`.
- **핫플러그 자원 켜기**(계획 129, Linux): 실행 중에 더한 vCPU(ACPI)·메모리(virtio-mem)를 커널은 만들기만 하고 켜는 일은 udev
  규칙이나 커널 기본값(`/sys/devices/system/memory/auto_online_blocks`)에 맡긴다 — 둘 다 없는 게스트는 받은 자원을 쓰지 못하고,
  virtio-mem은 켜지 않은 블록이 있으면 더 꽂지도 않는다. 에이전트는 2초마다 sysfs를 보고:
  - **새로 나타난** 꺼진 CPU(`cpuN/online` = 0)를 켠다. 에이전트가 뜰 때 이미 꺼진 CPU(`maxcpus=`·`nosmt`·사람이 끈 것)와 알던
    CPU가 꺼진 것(호스트가 떼는 중이면 커널이 끈다)은 두고, 사라졌다 다시 나타나면 새것이다.
  - 꺼진 메모리 블록(`memoryN/state` = offline)을 켠다 — 부팅 메모리는 커널이 늘 켜므로 꺼진 블록은 핫플러그로 들어온 것이다.
    `online_movable`(다시 뗄 수 있게)로 켜되 옮길 수 있는 메모리가 커널 메모리의 3배를 넘으면(커널 `auto-movable` 비율과 같은
    생각) `online`이다. 알던 블록이 꺼지면(virtio-mem이 떼는 중) 둔다.
  - 처음 본 꺼진 것은 한 차례(2초) 기다린다 — udev 규칙·커널이 있으면 그것이 먼저 켜고, 에이전트는 이미 켜진 것을 건드리지 않는다.
  - 켠 것과 실패는 journal(`orbivisor-agent: onlined hot-added cpu5`)에 남는다. 정책 `auto_online = false`면 하지 않는다.
  - 게스트가 보는 것은 지표 `hotplug`(켜진·꺼진 CPU 수, 켜진·꺼진 메모리 블록 바이트 — `GET /vms/{key}/guest`의
    `info.metrics.hotplug`)로 알린다. VM 상세 **하드웨어** 탭의 vCPU·메모리 칸이 실행 중에 더한 뒤 "게스트에 적용됨" 또는 "게스트가
    아직 못 받음: 켜진 vCPU 2/4"를 보인다(메모리는 Linux만 — Windows는 펌웨어·커널 몫이 빠진 전체 메모리라 견주지 않는다).
  - Windows는 켜기가 필요 없다(받는 판이면 OS가 더한 CPU·메모리를 곧바로 쓴다 — CPU 핫플러그는 Windows Server 판만 받는다).
    지표의 CPU 수는 켜진 논리 프로세서 수다.
  - vCPU **분리**는 에이전트가 미리 끄지 않는다: Linux는 ACPI 꺼내기 요청을 받으면 커널이 스스로 CPU를 끄고 내어 준다. 시간 안에
    끝나지 않는 것은 게스트가 그 CPU를 끌 수 없는 때(CPU 0, 묶인 일)라 미리 꺼도 같고, 에이전트는 호스트가 무엇을 뗄지 모른다.
- **업데이트**(`orbivisor-update`): 붙은 도구 CD의 `SHA256SUMS`를 박힌 Ed25519 공개 키로 확인하고 바이너리를 바꿔 다시 시작한다. 자동으로 하지는
  않는다 — 호스트에서 부르는 길은 [에이전트 업데이트](#에이전트-업데이트).

## 에이전트 업데이트

켜진 Linux VM의 Orbivisor 에이전트를 **다시 켜지 않고** VM이 도는 노드의 도구 ISO 판으로 바꾼다(계획 140).

- 웹: VM의 **게스트** 탭 "Orbivisor 에이전트 업데이트" 줄 — 노드 도구 ISO의 판이 에이전트가 알린 판과 다르면 "새 버전 있음 <버전>", 쓰기 권한이면
  "에이전트 업데이트"(확인 창). CLI `orbivisorctl vm guest update web`, API `POST /vms/{key}/guest/tools/update`(202, Task
  `vm-guest-agent-update`).
- 하는 일: VM이 도는 노드가 자기 도구 ISO에서 `VERSION`·`SHA256SUMS`·`SHA256SUMS.sig`·`linux/orbivisor-agent.<arch>`를 읽어
  (바이너리 체크섬은 `SHA256SUMS`와 견줌, 64 MiB 상한) 게스트 파일 API로 고정 경로 `/var/lib/orbivisor-agent/update/`에 같은 배치로
  쓰고 `orbivisor-update`를 부른다. 에이전트가 **박힌 릴리스 키로 서명과 체크섬을 확인**한 뒤 바이너리를 바꾸고 다시 시작한다. 노드는
  새 에이전트의 첫 답(2분 안)을 기다리고 쓴 파일을 지운다. Task 결과는 `guest agent <옛 판> → <새 판>`이고, 자동 설치 상태의 판도 고친다.
  감사 기록 `vm guest tools update <vm> <옛 판> → <새 판>`.
- 먼저 할 수 있는지 보고 안 되면 Task 없이 409로 알린다: 노드에 도구 ISO가 없으면 `guest_tools_missing`, `SHA256SUMS.sig`가 없으면
  `guest_tools_unsigned`, qemu-ga·키 없이 빌드한 에이전트·`deny = ["orbivisor-update"]` 정책·Linux가 아닌 게스트는
  `agent_update_unsupported`(그때는 [다시 깔기](#설치-상태와-문제-풀기) + 다시 시작). 모든 노드가 기능 `guest-agent-update`를 알아야
  한다(아니면 409 `cluster_upgrading`). 권한은 다시 깔기와 같은 VM 설정 쓰기.
- 게스트 정책의 `allow_exec`(`/bin/mkdir`·`/bin/rm`)·`allow_file_paths`가 그 경로를 막으면 Task가 그 까닭으로 실패한다(에이전트는 그대로).

## 노드의 도구 ISO

- 꾸러미 `orbivisor-guest-tools`가 `/usr/share/orbivisor/guest-tools/orbivisor-guest-tools-<판>.iso`를 둔다(설정 `[guest_tools] dir`로 바꿈,
  macOS 개발은 `{data_dir}/guest-tools`). 이 빌드의 판과 같은 ISO, 없으면 가장 높은 판을 쓴다.
- 노드는 판과 SHA-256을 `NodeStatus.guest_tools`로 알린다 — `GET /guest-tools`(`cluster.read`)가 노드마다 보인다.
- ISO 만들기: `packaging/guest-tools/build-agents.sh --out dist/agents` 뒤 `packaging/guest-tools/build.sh --out dist --version <판> --agents
  dist/agents`(xorriso, 같은 입력이면 같은 바이트, `ORBIVISOR_TOOLS_KEY`가 있으면 `SHA256SUMS.sig`).

## 한계

- Windows 에이전트(서비스 `OrbivisorAgent`, `%ProgramFiles%\Orbivisor\orbivisor-agent.exe`, 정책·훅·건강 검사는 `%ProgramData%\Orbivisor`
  아래 `policy.toml`·`hooks\{pre-freeze,post-thaw}\*.ps1`·`health\*.ps1`)의 MSI(`windows/orbivisor-agent-{x64,arm64}.msi`)는 계획
  129부터 도구 ISO에 든다. **MSI는 코드 서명(Authenticode)이 없다** — `install.ps1`이 CD의 `SHA256SUMS`와 견준 뒤 깔고,
  `SHA256SUMS`는 릴리스 키로 서명(`SHA256SUMS.sig`)되지만 Windows 설치 스크립트는 서명을 확인하지 않는다(CD는 노드가 단다).
  Windows SmartScreen·AppLocker가 서명 없는 MSI를 막는 게스트는 `qemu_ga`를 쓴다. FreeBSD 에이전트(`/usr/local/etc/orbivisor-agent`)는
  링크할 FreeBSD sysroot가 없어 빌드 확인만 한다 — FreeBSD의 `auto`는 qemu-ga 길만 된다.
- 핫플러그 메모리 켜기는 가짜 sysfs 시험과 실험실의 aarch64 Ubuntu 24.04 게스트(virtio-mem)로 확인했다. vCPU 켜기는 가짜 sysfs
  시험뿐이다 — 실험실 aarch64에는 vCPU 핫플러그가 없고 x86 KVM 게스트로는 아직 보지 않았다. 에이전트를 다시 띄우면 그때 꺼진
  메모리 블록을 켜므로, 메모리를 일부러 내려 두는 게스트는 `auto_online = false`를 쓴다. 에이전트가 뜨기 전(첫 부팅 설치 중)에
  더한 CPU는 다음 재시작까지 꺼진 채일 수 있다.
- **Windows에서 Orbivisor 에이전트는 파일 시스템을 얼리지 못한다.** qemu-ga는 자체 VSS 공급자로 스냅샷 동안 쓰기를 붙잡지만, 이 에이전트는
  공급자 없이 볼륨 캐시만 비우고(`FlushFileBuffers`) "얼리지 못함"으로 답한다 — 훅은 돌지만 스냅샷·백업은 crash-consistent 경고가 붙는다.
  앱 일관 스냅샷이 필요한 Windows VM은 virtio-win의 qemu-ga를 쓴다(`kind: qemu_ga`). FreeBSD는 커널에 fsfreeze가 없어 늘 crash-consistent다.
- Windows 기본 정책은 파일 복원이 보내는 `powershell.exe`를 `allow_exec`로 연다(사실상 모든 PowerShell 명령). 막으려면 빈 목록으로
  고친다(그러면 파일 복원의 새 폴더 만들기·덮어쓰기가 실패한다). `orbivisor-update`는 Windows·FreeBSD에 없다(MSI·CD로 다시 깐다).
- 꺼진 디스크에 넣기는 Windows, LUKS 위의 루트, 따로 뗀 `/usr`, 최대 절전한 게스트, systemd·OpenRC·SysV가 아닌 init에는 되지 않는다(까닭을 적고 쓰지 않음).
- 에이전트 업데이트·다시 깔기의 바이너리 바꾸기는 Linux만이다. FreeBSD 에이전트는 ISO에 없고, Windows는 MSI로 다시 깐다. "새 판 있음"은
  판 번호만 견주므로 판 번호가 같은 개발 빌드는 표시하지 못한다(업데이트 단추는 그래도 쓸 수 있다). 쓴 디렉터리
  `/var/lib/orbivisor-agent/update/linux`는 빈 채 남는다.
- cloud-init 게스트의 [다시 깔기](#설치-상태와-문제-풀기)는 vendor-data의 boothook에 기댄다(계획 141): 사용자가 user-data에서
  vendor-data를 끄거나(`vendor_data: {enabled: false}`) `vendor_data: {disabled_handlers: [...]}`에 boothook을 넣으면 다시 돌지 않는다.
  실험실에서는 Debian 12(cloud-init 22.4.2) aarch64로 확인했다(바이너리 바꿈, instance-id·SSH 호스트 키 그대로, 게스트 안 다시 시작은 다시 깔지 않음) — FreeBSD(`nohup` 길)와 다른 배포판은 확인하지 않았다.
- Windows(cloudbase-init)의 다시 깔기는 다시 돌지 않는다 — user-data 스크립트가 인스턴스마다 한 번이다. 도구 CD의
  `windows\install.ps1`을 손으로 돌린다([손으로 깔기](#손으로-깔기)).
- Windows·FreeBSD 게스트의 실제 설치는 CI가 아니라 실험실에서 확인한다.
- 게스트 지표는 기록(RRD)·차트가 없다 — 지금 값만(게스트 정보 60초마다).
