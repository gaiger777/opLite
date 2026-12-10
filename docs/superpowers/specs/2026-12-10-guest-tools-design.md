# 계획 96 설계: 게스트 도구 — 에이전트 자동 설치(A)와 Orbivisor 게스트 에이전트(B)

> 주인 요청(2026-12-10): "이미지에서 VM 만들 때 qemu-guest-agent 말고 직접 만들어서 배포할 수 있는 기능… 운영체제 별 다 지원할 수 있도록",
> "1, 2번 둘 다 가능하게 해줘. 설계에 반영해줘" — 1 = VM을 만들 때 에이전트를 자동으로 깔기, 2 = qemu-guest-agent를 대신할 자체 에이전트.
> 선행: 계획 59(vTPM·Secure Boot·게스트 에이전트, `2026-11-18-vtpm-secure-boot-guest-agent-design.md`), 계획 69(파일 복원 도우미 VM —
> 정적 musl 게스트 에이전트 `orbivisor-restore-agent`·virtio-serial 규약·`orbivisor-restore-image` 꾸러미), 이미지 라이브러리·템플릿.

## 1. 목표와 범위

지금은 게스트 에이전트가 **사용자 몫**이다. 안내서는 "cloud-init이면 `vendor_data`의 `packages: [qemu-guest-agent]`, Windows는 VirtIO 드라이버
ISO의 guest agent"라고만 말한다. 이 계획은 두 가지를 더한다.

- **A. 자동 설치**: VM을 만들 때(이미지·템플릿·작성기·CLI·Terraform·선언형) 고르면 Orbivisor가 게스트 안에 에이전트를 깐다. 운영체제별 길이
  다르다(§4). 망이 끊긴 사이트에서도 깔린다(도구 CD에 든 Orbivisor 에이전트).
- **B. Orbivisor 게스트 에이전트**(`orbivisor-agent`): Rust로 만든 게스트 에이전트다. qemu-ga 규약을 그대로 말하므로(§5.2) 드라이버의 기존 기능이
  그대로 돌고, Orbivisor 확장 명령(지표·앱 일관 훅·앱 건강·자기 판 알리기)을 더한다. Linux(x86_64·aarch64)·Windows(x64·ARM64)·FreeBSD(amd64)를 낸다.

| 포함 | 제외(나중·§11) |
|---|---|
| VM 스펙 `guest_agent.install`·`guest_agent.kind`, 기능 `guest-tools` | macOS·Solaris 게스트 |
| 게스트 도구 ISO(`orbivisor-guest-tools-<판>.iso`) 만들기·꾸러미(`orbivisor-guest-tools` deb)·노드에 두기 | virtio-win 드라이버 재배포(§10 물음 3) |
| cloud-init vendor-data 합치기(MIME multipart), 도구 CD 붙이기·설치 확인·떼기 | Windows 무인 설치(autounattend) 만들기 |
| Linux 설치 스크립트(apt·dnf·yum·zypper·apk·pacman), Windows `install.ps1`, FreeBSD `pkg` | 게스트 OS 패키지 저장소 미러 운영 |
| `orbivisor-agent`: qemu-ga 호환 명령, 확장 명령, 정책 파일, Linux·Windows(VSS)·FreeBSD | 게스트 안 자동 업데이트(기본 꺼짐 — 수동 명령만) |
| 드라이버: 둘째 포트 `io.orbivisor.agent.0`, 에이전트 고르기, 확장 명령 | 지표 RRD 저장(이번은 노드 메모리·Prometheus까지) |
| cloud-init 없는 Linux 이미지에 넣기(템플릿 만들 때, 도우미 VM — §4.4) | Windows 이미지 오프라인 넣기 |
| API·CLI·Terraform·선언형·웹, 안내서 | |

## 2. 지금 모양(2026-12-10 main)

- VM 스펙 `guest_agent: { freeze_fs, shutdown }`(`orbivisor-types/src/vm.rs` `GuestAgentSpec`). 있으면 QEMU에 `virtio-serial-pci,id=qgaser` +
  `virtserialport,name=org.qemu.guest_agent.0`(`orbivisor-qemu/src/cmdline.rs`). 호스트 쪽은 유닉스 소켓, 클라이언트는 `orbivisor-qemu/src/qga.rs`
  `Session`(`guest-sync-delimited` 0xFF, 답 1 MiB 상한, 명령 5초).
- 드라이버가 보내는 명령: `guest-ping`·`guest-info`·`guest-get-osinfo`·`guest-get-host-name`·`guest-network-get-interfaces`·`guest-get-fsinfo`·
  `guest-fsfreeze-freeze/thaw`·`guest-shutdown`·`guest-set-user-password`·`guest-file-open/write/flush/close`·`guest-exec`/`guest-exec-status`
  (파일 복원·GPU 게스트 지표에만 — 일반 API로는 열지 않음).
- cloud-init: `CloudInit{user, password, ssh_keys, networks, dns, user_data, vendor_data, instance_id}` → `render()`가 NoCloud 씨앗을 VM 실행 디렉터리의
  `cidata`로 만들고 읽기 전용 CD로 단다. cloudbase-init(Windows)도 같은 씨앗을 읽는다.
- 계획 69 선례: `orbivisor-restore-agent`는 정적 musl(rust-lld, C 의존성 없음 — CI가 확인), virtio-serial 포트 `org.orbivisor.restore.0`,
  `orbivisor-restore-image` deb 꾸러미로 노드에 깔린다. B는 이 길을 따른다.

## 3. 타입과 기능

### 3.1 VM 스펙
```text
GuestAgentSpec {
  freeze_fs: bool,                  // 그대로
  shutdown: AgentShutdown,          // 그대로
  kind: AgentKind,                  // 새: auto(기본) | qemu_ga | orbivisor — 어느 에이전트를 깔고 먼저 쓸지
  install: bool,                    // 새: 기본 false. true면 만들 때(그리고 install_state가 done이 아니면 켤 때) 깔기(§4)
}
```
- 둘 다 기본값이면 지금처럼 직렬화하지 않는다(옛 VM JSON 바이트 그대로 — 데이터 형식 규칙).
- `kind`의 뜻:
  - `qemu_ga`: 배포판 `qemu-guest-agent`(Windows는 virtio-win ISO의 MSI)만 깐다. 저장소에 못 닿으면 실패로 알린다.
  - `orbivisor`: 도구 CD의 `orbivisor-agent`를 깐다(망 필요 없음).
  - `auto`(권고 기본, §10 물음 1): 배포판 `qemu-guest-agent`를 먼저 해 보고, 저장소에 못 닿거나 꾸러미가 없으면 `orbivisor-agent`로 넘어간다.
    Windows는 virtio-win ISO가 붙어 있으면 그 MSI, 아니면 `orbivisor-agent`.
- QEMU 장치: `install` 또는 `kind != qemu_ga`면 같은 `qgaser`에 둘째 포트 `virtserialport,name=io.orbivisor.agent.0`(소켓 `orbagent.sock`)을 더 단다.
  `install: false, kind: auto`(옛 VM의 기본값)는 장치를 바꾸지 않는다 — 기존 VM에 보류가 생기지 않는다.

### 3.2 VM 상태(Raft)
```text
VmStatus.guest_tools: Option<GuestToolsStatus> {
  state: pending | installing | done | failed,
  kind: Option<qemu_ga | orbivisor>,   // 답한 에이전트
  version: Option<String>,             // 에이전트가 알린 판(게스트 값 — 64바이트로 자름)
  since: u64, error: Option<String>,   // failed 까닭(§4.5)
}
```
- `done`이 된 뒤에는 다시 켜도 깔지 않고 도구 CD를 달지 않는다. 사용자가 `vm guest tools install`(§7)로 다시 할 수 있다.

### 3.3 기능·섞인 판
- 새 노드 기능 `guest-tools`. 모든 노드에 있어야 `install: true`·`kind != auto`인 VM 스펙 쓰기·받기·복원(아니면 409 `cluster_upgrading`).
  FEATURES 목록 점검표(node.rs 시험 목록·FEATURES.last, bootstrap 4 목록, upgrade `MIXED_CHECKED`, `data-format.txt`)를 따른다.
- 마이그레이션: 받는 노드는 같은 장치(Orbivisor 포트·빈 도구 드라이브)를 단다. 설치 중에는 막는다(§4.3).

## 4. A — 자동 설치

### 4.1 도구 ISO
- 이름 `orbivisor-guest-tools-<Orbivisor 판>.iso`, 볼륨 이름표 `OBVTOOLS`. 꾸러미 `orbivisor-guest-tools`(deb·rpm, 아키텍처 all)가
  `/usr/share/orbivisor/guest-tools/`에 둔다. 노드는 판과 SHA-256을 `NodeStatus.guest_tools`로 알린다(없으면 이 노드에서는 도구 CD를 달 수 없음).
- 내용:
  ```text
  /VERSION                         판, 만든 커밋
  /SHA256SUMS, /SHA256SUMS.sig     Ed25519 서명(§9.2)
  /linux/install.sh                POSIX sh(§4.2)
  /linux/orbivisor-agent.{x86_64,aarch64}   정적 musl
  /linux/orbivisor-agent.service, orbivisor-agent.openrc, orbivisor-agent.sysv
  /windows/install.ps1, orbivisor-agent-{x64,arm64}.msi
  /freebsd/install.sh, orbivisor-agent.amd64, orbivisor_agent.rc
  /README.txt                      손으로 까는 법(망 끊김·cloud-init 없는 VM)
  ```
- 만들기: `packaging/guest-tools/build.sh`(xorriso, 재현 가능 — 고정 시각·정렬). CI가 만들고 `package` 잡이 꾸러미를 설치해 본다.

### 4.2 Linux·BSD — cloud-init 길
- `install: true`이고 `cloud_init`이 있으면 씨앗을 만든 뒤 `add_guest_tools()`가 **vendor-data를 MIME multipart로 합친다**: 사용자의
  `vendor_data`(있으면 그대로 한 부분) + Orbivisor **셸 스크립트 부분**(`text/x-shellscript` — cloud-init `scripts_vendor`). cloud-config
  `runcmd`는 쓰지 않는다: vendor-data cloud-config는 사용자 user-data의 같은 키에 덮인다(96-4에서 바꿈). instance-id는 바꾸지 않는다.
  - 사용자가 user-data에서 `vendor_data: {enabled: false}`로 끄면 설치가 돌지 않는다 → 시간 초과 뒤 `failed`(§4.5)와 까닭 안내.
- Orbivisor 부분: `OBVTOOLS` CD를 찾아 마운트(`blkid -L OBVTOOLS` → `/run/orbivisor-tools`)하고 `install.sh --kind <kind>`를 돈다.
- `install.sh`:
  1. 배포판 알기(`/etc/os-release` `ID`·`ID_LIKE`, FreeBSD는 `uname`).
  2. `kind`가 `qemu_ga`·`auto`면 꾸러미 관리자로 `qemu-guest-agent`를 깐다(apt·dnf·yum·zypper·apk·pacman, 명령마다 300초 제한). RHEL 계열의
     `/etc/sysconfig/qemu-ga`(`guest-exec`·`guest-file-*` 막음)는 **고치지 않는다** — 게스트 보안 정책을 도구가 몰래 넓히지 않는다(96-3에서
     바꿈. 파일 복원 쓰기가 막힌 VM은 지금처럼 웹이 까닭을 보이고, Orbivisor 에이전트는 §5.4 정책 파일로 정함).
  3. 실패하면 `auto`는 `orbivisor-agent`로 넘어간다: 바이너리 복사(`/usr/local/sbin`), 서비스 파일(systemd → OpenRC → SysV 차례), 켜기.
  4. 결과를 `/var/log/orbivisor-tools.log`에 남기고 종료 코드로 알린다. 확인은 호스트가 한다(§4.5) — 스크립트 결과를 믿지 않는다.
- 이미 에이전트가 돌면(`systemctl is-active qemu-guest-agent` 등) 깔지 않고 끝낸다.

### 4.3 도구 CD 달기·떼기
- 켤 때 `install: true`이고 `guest_tools.state != done`이면 노드가 자기 `/usr/share/orbivisor/guest-tools/<판>.iso`를 **읽기 전용 CD**로 단다
  (씨앗 `cidata` 다음 자리, 사용자의 CD 순서·부팅 순서는 바꾸지 않음). 스펙의 `cdroms`에 넣지 않는다(실행 시 장치 — 런타임 스펙만).
- 에이전트가 처음 답하면(§4.5 `done`) QMP로 매체를 뺀다(`blockdev-remove-medium` — 장치는 남고 빈 CD). 다음 시작부터는 달지 않는다.
- 라이브 마이그레이션: **설치 중(`installing`)에는 409 `vm_busy`로 막는다**(96-4에서 바꿈 — 받는 쪽은 도구 드라이브를 빈 채로 단다. 설치가 끝나면
  매체를 빼므로 양쪽이 같다). 꺼서 옮기기·HA 다시 켜기는 새 노드의 ISO로 단다.

### 4.4 cloud-init 없는 Linux 이미지 — 템플릿 만들 때 넣기
- 이미지 라이브러리 "받기 → 템플릿"과 `template convert`에 `--guest-tools`(기본 꺼짐)를 더한다. 켜면 템플릿 디스크에 `orbivisor-agent`를
  **오프라인으로 넣는다**: 계획 69 도우미 VM이 디스크를 쓰기로 붙여(ext4·xfs·btrfs 루트만) 바이너리·서비스 파일·`multi-user.target.wants`
  링크를 쓴다. 도우미 에이전트에 쓰기 명령 `inject`(경로 허용 목록 고정, 크기 상한)를 더한다.
- 다른 길(libguestfs `virt-customize`)은 노드에 큰 의존성을 들이므로 쓰지 않는다(§10 물음 6).
- Windows 이미지는 오프라인 넣기를 하지 않는다(서비스 등록이 레지스트리 하이브 편집이라 — 제외).

### 4.5 설치 확인과 상태
- 노드 작업자가 이미 60초마다 에이전트에 묻는다(게스트 정보). `install: true`인 VM은 켠 뒤:
  - 도구 CD를 달면 `installing`(since = 켠 시각), 에이전트가 처음 답하면 `done{kind, version}`(Raft에 한 번 씀).
  - 첫 부팅 뒤 **20분**(VM 설정 `guest_agent.install_timeout_secs`가 아니라 클러스터 상수 — §10 물음 5) 안에 답이 없으면 `failed{error}`와
    사건(`guest_tools_failed`) — VM은 그대로 돈다. 까닭 짐작: cloud-init 없음(씨앗을 읽은 흔적 없음 — 콘솔 로그 `cloud-init` 줄), vendor-data 꺼짐,
    망 없음 + `qemu_ga`. 웹은 "도구 CD를 붙여 손으로 깔기" 안내를 보인다.
- 경보 규칙 조건 종류 `guest_tools_failed`(기본 규칙 없음 — 사용자가 켬).

### 4.6 Windows
- **cloudbase-init 이미지**: 96-1 조사(2026-12-10, cloudbase-init master `nocloudservice.py`·`base.py`·`plugins/common/userdata.py`):
  NoCloud **vendor-data를 읽지 않는다**(`userdata_file`·`metadata_file`뿐). multipart user-data의 부분은 `Content-Type`으로 고르고
  (`text/x-shellscript` → `ShellScriptPlugin`, 파일 이름이 없으면 건너뜀), 첫 줄 `#ps1_sysnative`가 PowerShell이다. 그래서 Windows는
  **user-data를 multipart로 감싸** 사용자(또는 만든) user-data를 한 부분, `text/x-shellscript`·`filename="orbivisor-guest-tools.ps1"`·
  `#ps1_sysnative` 부분을 더한다(instance-id는 그대로).
- `install.ps1`: `OBVTOOLS` 드라이브를 찾아 vioserial 드라이버(`vioser`)가 있는지 보고 — 없으면 virtio-win ISO가 붙어 있으면 거기서 `pnputil`로 깔고,
  아니면 실패로 알린다(드라이버가 없으면 어떤 에이전트도 못 씀). 그다음 `kind`대로 qemu-ga MSI(virtio-win ISO의 것) 또는 `orbivisor-agent` MSI를
  `msiexec /qn`으로.
- cloudbase-init이 없는 Windows(설치 ISO로 깐 것): 도구 CD만 달고 웹·CLI에 "VM 안에서 `D:\windows\install.ps1`(또는 `setup.exe`) 실행" 안내.
  상태는 `installing`에서 사용자가 깔면 `done`.

## 5. B — Orbivisor 게스트 에이전트

### 5.1 꼴
- 새 크레이트 `crates/orbivisor-agent`(바이너리 `orbivisor-agent`). 계획 69처럼 C 의존성 없이(정적 musl, Windows는 `windows` 크레이트 — MSVC 대상).
  tokio 없이 동기 루프 하나(포트 하나·한 번에 한 명령 — qemu-ga와 같음). 메모리 상주 < 10 MiB 목표.
- 포트: Linux `/dev/virtio-ports/io.orbivisor.agent.0`, Windows `\\.\Global\io.orbivisor.agent.0`(vioser), FreeBSD `/dev/vtcon/io.orbivisor.agent.0`.
  포트가 없으면(장치를 안 단 VM) 같은 이름 대신 `org.qemu.guest_agent.0`을 연다 — 그 VM에서 qemu-ga를 대신한다(둘 다 깔렸으면 qemu-ga가 먼저 연 쪽이 씀).
- 서비스: systemd(`Restart=always`), OpenRC, SysV, Windows 서비스(SCM, 실패 시 다시 시작), FreeBSD rc.d.

### 5.2 qemu-ga 호환 명령
같은 JSON 줄 규약(`{"execute":…}`·`guest-sync-delimited` 0xFF)과 같은 답 모양. 드라이버가 쓰는 명령(§2)을 모두 낸다:
`guest-sync-delimited`, `guest-ping`, `guest-info`(명령 목록·판), `guest-get-osinfo`, `guest-get-host-name`, `guest-network-get-interfaces`,
`guest-get-fsinfo`, `guest-fsfreeze-freeze`/`-thaw`/`-status`, `guest-shutdown`, `guest-set-user-password`, `guest-file-open/read/write/flush/close`,
`guest-exec`/`guest-exec-status`. 호환은 **qemu-ga 9.x 답과 같은지 고정물 시험**으로 본다(§8).
- fs 얼리기: Linux `FIFREEZE`/`FITHAW`(마운트 차례 거꾸로, 읽기 전용·네트워크 fs 건너뜀), Windows **VSS 요청자**(`IVssBackupComponents` —
  시스템 공급자를 써서 Orbivisor 쪽 공급자는 만들지 않음), FreeBSD `fsfreeze` 없음 → `guest-fsfreeze-freeze`는 "unsupported"(드라이버는 이미
  얼리지 못하면 crash-consistent 경고로 넘어감).
- 비밀번호: Linux `chpasswd -e`(해시로), Windows `NetUserSetInfo`, FreeBSD `pw usermod -H 0`.

### 5.3 Orbivisor 확장 명령(`orbivisor-` 앞붙이)
| 명령 | 내용 |
|---|---|
| `orbivisor-hello` | 에이전트 판·OS·기능 목록·정책 지문. 드라이버가 세션마다 처음 보냄(qemu-ga는 모름 → 그 VM은 qemu-ga로 봄) |
| `orbivisor-metrics` | CPU %(전체·코어 수), 메모리(total·available·cached·swap), 부하, fs마다 사용, 상위 프로세스 10(이름·CPU·RSS), NVIDIA GPU(있으면 `nvidia-smi` 대신 NVML dlopen — 실패하면 빈 칸) |
| `orbivisor-hooks` | 얼리기 앞뒤 훅: `/etc/orbivisor-agent/hooks.d/{pre-freeze,post-thaw}/*`(Windows `%ProgramData%\Orbivisor\hooks\*.ps1`), 훅마다 60초 제한, 결과 요약 |
| `orbivisor-health` | `/etc/orbivisor-agent/health.d/*` 검사(종료 0 = 건강), 결과 목록. HA 게스트 감시(`ha.guest_watch`)의 새 모드 `app`가 씀 |
| `orbivisor-update` | 붙은 도구 CD에서 새 판을 서명 확인 뒤 깔고 서비스를 다시 시작(사용자가 `vm guest tools update`로만 — 자동 아님) |

- `guest-fsfreeze-freeze`는 `orbivisor` 에이전트면 훅을 자동으로 앞뒤에 돈다(qemu-ga `fsfreeze-hook`과 같은 자리) — 앱 일관 스냅샷·백업.

### 5.4 정책 파일(게스트 주인이 정함)
- `/etc/orbivisor-agent/policy.toml`(Windows `%ProgramData%\Orbivisor\policy.toml`): `allow`/`deny` 명령 목록. 기본은 **`guest-exec`와 `guest-file-*`는
  파일 복원이 쓰는 경로·명령만**(지금 RHEL qemu-ga 기본과 같은 생각 — 게스트 안 root 명령을 API 권한만으로 열지 않음), 나머지 허용.
- `orbivisor-hello`가 정책 지문을 알려 웹이 "이 VM은 파일 쓰기 복원이 막혀 있음"을 미리 보인다(지금 `restore-caps`와 같은 자리).

## 6. 드라이버·작업자

- `qga.rs` `Session`은 소켓 경로만 다르게 연다. 작업자는 VM마다 **에이전트 고르기**: 둘째 포트가 있으면 먼저 `orbivisor-hello` — 답하면 그 소켓으로
  모든 명령, 아니면 `org.qemu.guest_agent.0`. 고른 결과는 노드 메모리(세션 끊기면 다시 고름).
- 게스트 정보(`GuestInfo`)에 `agent: {kind, version, policy}`와 확장 지표(`metrics`) — Raft에 쓰지 않음(지금과 같음). Prometheus
  `orbivisor_vm_guest_mem_available_bytes`·`orbivisor_vm_guest_cpu_percent`·`orbivisor_vm_guest_fs_used_bytes{mountpoint}`(에이전트가 orbivisor인
  VM만). 메모리 회수·동적 배율(기술 부채)은 이 값을 나중에 쓴다.
- 도구 CD: 런타임 스펙 `tools_iso: Option<PathBuf>`(cmdline이 `cidata` 다음에 단다), 떼기는 QMP `blockdev-remove-medium`.

## 7. API·CLI·웹·선언형·Terraform

- VM 만들기·고치기·템플릿 배포·이미지 "받기 → 템플릿": `guest_agent.install`·`guest_agent.kind`. 템플릿에서 배포하면 템플릿 값을 물려받고 배포 요청이 덮는다.
- `POST /vms/{key}/guest/tools {action: install|update|eject}`(`Write` Vm): install = 상태를 `pending`으로 되돌리고 다음 시작 때 CD 달기(실행 중이면
  지금 QMP로 CD 넣기), update = 실행 중 VM에 CD 넣고 `orbivisor-update`, eject = 매체 빼기. 409 `vm_not_running`·`guest_agent_unavailable`.
- `GET /guest-tools`: 노드마다 도구 ISO 판·SHA-256·내용 목록(`cluster.read`).
- CLI: `vm create … --guest-agent-install [--guest-agent-kind auto|qemu-ga|orbivisor]`, `vm guest tools install|update|eject VM`, `guest-tools info`,
  `image get … --template … --guest-tools`, `template convert --guest-tools`.
- 웹: 작성기·빠른 카드의 "게스트 에이전트 자동 설치"(cloud-init 켠 Linux·Windows 이미지면 기본 켬 — §10 물음 2) + 종류 고르기(고급), VM "게스트" 탭에
  에이전트 종류·판·설치 상태(`installing` 진행 띠, `failed` 까닭·손으로 깔기 안내·"다시 깔기"), orbivisor 에이전트면 지표 카드(메모리 available·CPU·
  fs·상위 프로세스).
- 선언형 `VirtualMachine.spec.guestAgent.{install, kind}`, Terraform `orbivisor_vm.guest_agent.{install, kind}`(+ 문서 다시 만들기).

## 8. 시험
- **단위**: 스펙 직렬화(기본값이면 옛 바이트), vendor-data multipart 합치기(사용자 vendor-data 있음/없음, cloud-config·스크립트·이미 multipart),
  cmdline(둘째 포트·도구 CD 자리·옛 VM 그대로), 상태 전이(pending → installing → done/failed), 섞인 판 409.
- **에이전트**: 명령마다 qemu-ga 9.x 답 고정물과 같은 모양(가짜 포트 = 유닉스 소켓쌍), 정책 거절, 답 상한, 훅 시간 초과, Linux FIFREEZE는 루프 장치
  시험(`linux-kvm` 탐침, root), Windows VSS·서비스는 `windows-latest` 러너에서 빌드·단위(실제 VSS 호출은 러너에서 1회 — 가능하면).
- **e2e(`linux-kvm` 탐침, KVM)**: Ubuntu·Rocky·Alpine 클라우드 이미지(고정 해시)로 `install: true` VM → `done`과 `kind` 확인(qemu_ga),
  망 끊은 VM → `auto`가 orbivisor로 넘어감, `kind: orbivisor` → 확장 지표·훅이 든 스냅샷, cloud-init 없는 이미지 + 템플릿 넣기 → 첫 부팅에 답함.
- **Windows·FreeBSD 게스트 e2e**: CI 없음(라이선스·시간) — 실험실 손 확인 목록(§10 물음 4).
- 데이터 형식: `data-format.txt` 줄, 섞인 판 업그레이드 시험.

## 9. 보안·배포 책임
### 9.1 신뢰 경계
- 게스트가 보낸 값은 믿지 않는다(지금 규칙 그대로: 자르기·상한). 확장 지표도 같은 상한(프로세스 10, 문자열 256바이트, 답 1 MiB).
- 에이전트는 게스트 root/SYSTEM으로 돈다 — 포트는 호스트만 연다. 게스트 안 다른 프로세스가 포트를 가로채는 것은 게스트 root 문제로 본다(qemu-ga와 같음).

### 9.2 서명·공급망
- 도구 ISO의 `SHA256SUMS`는 릴리스 Ed25519 키로 서명하고, `orbivisor-update`·`install.sh`는 박힌 공개 키로 확인한다. 키 보관은 §10 물음 7.
- Windows MSI·exe는 Authenticode 서명이 있어야 기업 정책(AppLocker·SmartScreen)을 넘는다 — 인증서는 §10 물음 8. 없으면 서명 없이 내고 안내서에 적는다.
- `cargo deny`·SBOM(CycloneDX)을 에이전트 크레이트에도. 보안 고침은 Orbivisor 판과 함께 나간다(도구 ISO 판 = Orbivisor 판).

## 10. 주인 물음(권고안으로 진행)
1. **기본 에이전트 종류** — 권고 `auto`(배포판 qemu-ga 먼저, 안 되면 orbivisor). 까닭: 배포판 보안 업데이트를 그대로 받음.
2. **자동 설치 기본값** — 권고: 새 VM 작성기에서 cloud-init 켠 이미지면 켬, API·CLI 기본은 끔(옛 자동화 그대로).
3. **virtio-win 재배포** — 권고: 도구 ISO에 넣지 않음. 이미지 라이브러리에 virtio-win ISO 항목(Fedora 배포 URL·체크섬)을 두어 받게 함.
4. **Windows·FreeBSD e2e** — 권고: CI는 빌드·단위만, 실기는 실험실 손 확인(aarch64 TCG에서는 Windows ARM64가 느림 — x86 KVM 실험실이 생기면 자동화).
5. **설치 시간 초과** — 권고 20분 상수(느린 TCG 실험실 고려), 설정으로 빼지 않음.
6. **오프라인 넣기 수단** — 권고 계획 69 도우미 VM 재사용(libguestfs 의존 안 함), Linux ext4·xfs·btrfs만.
7. **서명 키** — 권고: 릴리스 키를 GitHub Actions 비밀에 두고 공개 키를 소스에 박음(지금 꾸러미 저장소 키와 같은 관리).
8. **Windows 코드 서명 인증서** — 권고: 처음 판은 서명 없이, 인증서는 주인이 구하면 CI에 넣음.
9. **둘 다 깔린 VM** — 권고: orbivisor를 먼저 씀(확장 명령 때문), qemu-ga는 그대로 둠(지우지 않음).

## 11. 나중
게스트 안 자동 업데이트, 지표 RRD·차트 기록, 메모리 회수·동적 배율에 지표 쓰기, Windows 무인 설치 응답 파일 만들기, Windows 이미지 오프라인 넣기,
macOS 게스트, 게스트 OS 패키지 미러, `guest-fstrim`.
