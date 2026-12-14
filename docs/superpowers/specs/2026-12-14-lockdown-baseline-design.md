# 계획 104 설계: 잠금 모드·보안 기준 점검·강화 VM

상태: 설계(2026-12-14). 보안 로드맵 4번(로드맵 — `../plans/2026-12-04-remaining-work.md`).
주인 지침 "끝까지 추천방식으로 진행" — 물음은 권고안으로 정했다(§9).

## 1. 지금과 목표
- 지금: 노드는 운영체제 그대로다. SSH(비밀번호·root 로그인 포함)·Cockpit(Rocky `cockpit.socket`, 웹 셸)·로컬 콘솔이 모두 열려
  있다. 계획 98·99·103이 만든 격리(seccomp·비root QEMU·SELinux MCS·core scheduling·KSM·디스크 암호화)가 노드마다 켜졌는지는
  노드 상태 여기저기에 흩어져 있고, 무엇이 빠졌는지 한눈에 보는 화면이 없다. "보안을 다 켠 VM"을 한 번에 만드는 방법도 없다.
- 목표(VMware 잠금 모드·Security Configuration Guide·VM 강화 수준):
  1. **잠금 모드**: 클러스터 설정 하나로 모든 노드의 원격 셸(SSH·Cockpit)을 끈다. 관리 길은 API·웹·로컬(비상) 콘솔만.
     예외 사용자는 SSH를 쓸 수 있다. `strict`는 로컬 콘솔 로그인까지 끈다.
  2. **보안 기준 점검**: 노드·VM·클러스터 설정을 정해진 항목으로 견주어 점수와 "고칠 것"을 보이는 화면·API·CLI.
  3. **강화 VM**: VM 스펙 `hardened: true` — 보안 장치 묶음(UEFI Secure Boot·vTPM·디스크 암호화)을 요구하고, 강화된 노드에만
     놓고, 메모리를 다른 VM과 합치지 않는다.
- 막는 것: 탈취한 노드 계정 비밀번호·SSH 키로 원격 셸 얻기, 보안 설정이 조용히 빠진 노드·VM. 막지 않는 것: 노드 root가 된
  공격자(잠금을 풀 수 있음 — 로드맵 5번 호스트 신뢰), 물리 접근(`normal`은 콘솔을 남긴다).

## 2. 잠금 모드
### 2.1 설정
- `SettingsSpec.lockdown: Option<LockdownSettings>` — `{mode: off|normal|strict, exception_users: [String]}`. 없으면 `off`.
  권한 `cluster.admin`(설정 바꾸기와 같음), 감사 기록. 새 권한·새 리소스 없음.
- 모든 노드가 기능 `lockdown`을 알릴 때만 `off`가 아닌 값을 받는다(409 `feature_unavailable` — 옛 노드는 따르지 않으므로).
- `exception_users`: POSIX 사용자 이름(`[a-z_][a-z0-9_-]*`, 32자 이하, 16개까지). `root`는 받지 않는다(400) — root 원격 로그인은
  잠금 모드에서 늘 막는다.

### 2.2 노드가 하는 일(`orbivisord/src/lockdown.rs`, Linux + systemd만)
노드는 설정이 바뀔 때와 60초마다 원하는 상태에 맞춘다(바깥에서 되살린 sshd도 다시 끈다). 맞추기 전 상태를
`{data_dir}/lockdown.json`(0600)에 처음 한 번 적어 `off`로 돌아갈 때 되돌린다.

| 대상 | `off` | `normal` | `strict` |
|---|---|---|---|
| SSH, 예외 사용자 없음 | 처음 상태로 | `sshd.service`·`sshd.socket`(Debian `ssh.*`) disable --now | 같음 |
| SSH, 예외 사용자 있음 | 처음 상태로 | 켜 두고 드롭인 `/etc/ssh/sshd_config.d/00-orbivisor-lockdown.conf`: `AllowUsers …`, `PermitRootLogin no` → `sshd -t` 통과 뒤 reload | 같음 |
| Cockpit(`cockpit.socket`·`cockpit.service`, 있으면) | 처음 상태로 | disable --now | 같음 |
| 로컬 콘솔 로그인(`getty@tty1..6`·`autovt@`·`serial-getty@*`) | 처음 상태로 | 그대로(비상 콘솔) | mask --now |

- 드롭인은 `00-`이라 sshd가 먼저 읽는다(sshd는 처음 값이 이긴다). 적용 뒤 `sshd -T`로 `permitrootlogin no`·`allowusers`를 확인한다.
  `sshd -t`가 실패하면 드롭인을 지우고 오류로 알린다(sshd를 깨뜨리지 않는다).
- 예외 사용자가 노드에 없어도(`getent passwd`) 드롭인은 쓰고 상태에 `missing_users`로 알린다(그 사용자는 들어오지 못함).
- `off`로 돌아가면: 드롭인을 지우고, `lockdown.json`에 enabled·active였던 유닛만 enable --now / unmask한다. 파일을 지운다.
- macOS·systemd 없는 노드는 기능 `lockdown`을 알리지 않는다(설정을 막지 않게 기능 검사에서 빼고, 점검에서 unknown).
  위트니스도 Linux면 따른다(원격 셸은 위트니스에도 있다).

### 2.3 상태
`NodeStatus.lockdown: Option<NodeLockdown>` — `{mode, ssh: off|restricted|on, cockpit: off|on|absent, console: on|off,
missing_users: [..], overridden: bool, error: Option<String>}`. 바뀔 때만 쓴다.

### 2.4 비상 해제(잠금에 갇히지 않기)
- `normal`: 로컬 콘솔에서 root로 `orbivisord lockdown release`(새 하위 명령) — `{data_dir}/lockdown-release` 표시 파일을 만들고
  곧바로 처음 상태로 되돌린다. 표시가 있으면 노드는 설정을 따르지 않고 `overridden: true`로 알린다(경보·점검 실패).
  `orbivisord lockdown resume`이 표시를 지운다. Raft 정족수가 없어도 된다(API가 없어도 노드 혼자 푼다).
- `strict`: 로컬 로그인도 막혀 있으므로 부트 로더의 복구 모드(`systemd.unit=rescue.target`)에서 같은 명령. 안내서와 설정 화면에
  경고로 적는다. API는 `strict`로 바꿀 때 본문 `confirm: "strict"`를 요구한다(400).
- 경보 `node-lockdown-overridden`(warn): 설정이 off가 아닌데 노드가 `overridden`이거나 `error`인 동안.

## 3. 보안 사실 수집(노드)
기준 점검에 필요한데 아직 노드 상태에 없는 것만 모은다. `NodeStatus.security: Option<NodeSecurity>`, 5분마다·바뀔 때만 쓴다
(검사 루프 `checks.rs`에 붙임). 모든 값은 못 읽으면 None(모름 — 점검은 "모름"으로 보인다).

| 필드 | 읽는 곳 |
|---|---|
| `selinux`: enforcing/permissive/disabled | `/sys/fs/selinux/enforce` 유무·값 |
| `apparmor`: bool | `/sys/module/apparmor/parameters/enabled` |
| `secure_boot`: bool | `/sys/firmware/efi/efivars/SecureBoot-8be4df61-…` 마지막 바이트 |
| `ssh_root_login`·`ssh_password_auth`: bool | `sshd -T`(sshd가 없으면 None — 잠금으로 꺼졌으면 SSH 항목은 통과) |
| `cpu_vulnerable`: [이름] | `/sys/devices/system/cpu/vulnerabilities/*`에서 `Vulnerable`로 시작하는 것 |
| `time_synced`: bool | `timedatectl show -p NTPSynchronized --value` |
| `host_firewall`: bool | `systemctl is-active firewalld` 또는 `nftables` |

## 4. 보안 기준 점검
### 4.1 API
`GET /api/v1/security-baseline` → `SecurityBaseline {score: u8, items: [BaselineItem]}`. 저장하지 않고 API 노드가 Raft 상태로
그때그때 셈한다(계획 71 `vm-checks`와 같은 꼴). 권한: 보기 권한이 있는 대상만 넣는다(노드·클러스터 항목은 `cluster.read`,
VM 항목은 그 VM의 보기 권한). `BaselineItem = {check, target: {kind: cluster|node|vm, name}, result: pass|fail|warn|unknown,
weight, detail: Option<String>}`. 글은 웹이 `check` id로 번역한다(API는 id와 짧은 영어 detail만).
`score` = 통과 무게 ÷ (unknown 뺀) 전체 무게 × 100. 경보 없음(화면·CLI만 — 점수 낮다고 깨우지 않는다).

### 4.2 항목(처음 목록 — `orbivisor-types/src/baseline.rs`의 상수 표)
| check | 대상 | 통과 | 무게 | 고치는 길 |
|---|---|---|---|---|
| `lockdown` | 클러스터 | mode ≠ off | 3 | 설정 → 잠금 모드 |
| `node-lockdown` | 노드 | 설정을 따름(`overridden`·`error` 없음) | 3 | 노드 비상 해제 풀기 |
| `ssh-root-login` | 노드 | sshd 없음 또는 root 로그인 꺼짐 | 3 | 잠금 모드(드롭인이 끔) |
| `ssh-password-auth` | 노드 | sshd 없음 또는 비밀번호 꺼짐 | 1 (warn) | 노드에서 직접 |
| `selinux` | 노드 | enforcing(또는 AppArmor 켜짐) | 2 | 노드에서 |
| `qemu-seccomp` | 노드 | `qemu_isolation.seccomp` | 3 | `[hypervisor]` 설정 |
| `qemu-user` | 노드 | `qemu_isolation.user` 있고 `error` 없음 | 3 | 98-5 |
| `qemu-mcs` | 노드 | SELinux enforcing이면 `mcs` 참·`mcs_error` 없음(아니면 pass) | 2 | 98-6 |
| `core-scheduling` | 노드 | `on` 또는 `no_smt` | 2 | 99 |
| `ksm-shared` | 노드 | `ksm` 거짓 | 1 (warn) | 99 |
| `cpu-vulnerabilities` | 노드 | 목록이 빔 | 2 | 커널·마이크로코드 |
| `host-secure-boot` | 노드 | 참 | 1 (warn) | 펌웨어 |
| `time-sync` | 노드 | 참 | 1 | chrony |
| `host-firewall` | 노드 | 참 | 1 (warn) | firewalld |
| `updates` | 노드 | 밀린 패키지 없음(`updates.packages` 빔) | 1 (warn) | 업데이트 |
| `two-factor` | 클러스터 | `two_factor` 정책이 있고 `roles`나 `realms`가 비지 않음 | 2 | 설정 → 2단계 인증 |
| `default-key-provider` | 클러스터 | 기본 키 공급자 있음 | 1 | 키 공급자 |
| `vm-secure-boot` | VM | UEFI + Secure Boot | 1 | VM 편집 |
| `vm-tpm` | VM | vTPM | 1 (warn) | VM 편집 |
| `vm-encryption` | VM | 암호화 VM | 1 | VM 암호화 |
| `vm-hardened` | VM | `hardened` | 1 (warn) | 강화 켜기 |

- 템플릿 VM은 VM 항목에서 뺀다. Arm `virt`이고 노드가 Secure Boot 펌웨어를 못 하면 `vm-secure-boot`는 unknown.
- macOS·옛 노드(값 없음)는 그 항목이 unknown(점수에서 빠짐).

### 4.3 웹
새 화면 `/security`(왼쪽 메뉴 "보안", 설정 묶음 아래 — 메뉴를 늘리지 않게 기존 "설정" 묶음 안). 위: 점수 고리와
실패·경고 수. 아래: 탭 "노드 / VM / 클러스터" 표 — 줄마다 대상과 항목별 칩(통과·실패·경고·모름), 실패 칩을 누르면 고칠 것
글과 이동 단추(잠금 모드 설정·VM 편집·VM 암호화 대화상자·키 공급자 화면). 설정 화면에 "잠금 모드" 칸(모드·예외 사용자,
strict 확인 대화상자). 노드 화면 머리에 잠금 칩(잠김·풀림(비상)·오류).

### 4.4 CLI
`orbivisorctl security baseline [--failed] [-o json]`, `orbivisorctl settings lockdown <off|normal|strict> [--except u1,u2]
[--yes-strict]`.

## 5. 강화 VM
- `VmSpec.hardened: bool`(기본 거짓, 거짓이면 쓰지 않음 — 옛 노드도 푼다). 모든 노드가 기능 `hardened-vm`을 알릴 때만 참을 받는다.
- 참이면 API가 만들기·바꾸기에서 요구한다(400 `hardened_requires`, 빠진 것 목록): `firmware: uefi`, `secure_boot`, `tpm`,
  `encryption`(암호화 VM — 디스크 모두 암호화). 그리고 막는다: GPU 통과(`gpus` — 장치를 통째로 넘기고 이주가 안 됨; VM
  스펙의 호스트 장치 통과는 GPU뿐이고 CD-ROM은 ISO만이다). 강화 VM에서 이 칸들을 끄는 바꾸기는 400(먼저 `hardened`를 끈다).
- 배치기·HA·이주·DPM: 강화 VM은 **강화 노드**에만 — `qemu_isolation.seccomp` 참, `user` 있음·`error` 없음, `mcs_error` 없음,
  `core_scheduling`이 `on`·`no_smt`. 맞는 노드가 없으면 `no_node`(까닭 `not_hardened`).
- 드라이버: 노드가 KSM을 켰어도 강화 VM은 `mem-merge=off`(다른 VM과 같은 페이지를 나누지 않음 — 99 §3의 부채널).
- 웹 VM 만들기: 용도 다음 "강화 VM" 스위치 — 켜면 UEFI·Secure Boot·TPM·암호화 칸을 채우고 잠근다(끄면 풀림). VM 칩 "강화".
- CLI: `vm create --hardened`, `vm set --hardened[=false]`.

## 6. 이음새·기존 것 재사용
- 설정 저장·감사·권한: 기존 `PUT /settings` 길. 노드 기능 문자열: 기존 `features`. 경보: 기존 경보 규칙 표.
- 노드 검사 루프(`checks.rs`)가 lockdown 맞추기와 보안 사실 수집을 부른다(새 태스크 없음).
- 배치 걸러내기: 계획 103의 KEK 걸러내기와 같은 자리(`placer`의 노드 자격).

## 7. 시험
- 단위: sshd 드롭인 글, `lockdown.json` 되돌리기(가짜 `systemctl`·`sshd` — 시험 PATH의 셸 스크립트, 계획 98의 가짜 swtpm과 같음),
  기준 점검 점수·항목(가짜 클러스터 상태), 강화 VM 검증 표·배치 걸러내기, 드라이버 `mem-merge=off`.
- API 통합: 설정 바꾸기 409(기능 없음)·400(root·strict 확인), `security-baseline` 권한 거르기, 강화 VM 400 목록.
- 웹: 화면·대화상자 vitest. 실험실: svc02에 `normal` + 예외 `admin`(SSH 그대로 들어가는지·root·다른 사용자 거절), cockpit 꺼짐,
  비상 해제·재개, `off`로 원상 복구, 강화 VM 만들기·이주, 기준 점검 점수.

## 8. 범위 밖
- 잠금 중 opld 자신의 로컬 소켓 제한(root면 어차피 우회), 노드 sudo 정책, 커널 lockdown LSM·IMA(로드맵 5번).
- 점검 항목 사용자 정의·점수 이력·보고서 내보내기.
- 강화 VM의 CPU 완화 플래그(md-clear 등) 강제 — 이주 호환을 깨므로 CPU 모델(계획 63)에 맡긴다.

## 9. 정한 것(권고안)
- 잠금은 노드별이 아닌 **클러스터 설정 하나**: 새 노드가 합류하면 저절로 잠긴다(노드별 예외는 비상 해제로).
- 예외는 사용자 이름(VMware Exception Users). SSH 키·주소 제한은 노드 운영체제에 맡긴다.
- 점검은 저장·경보 없이 **그때그때 셈** — 상태가 이미 Raft에 있고, 경보는 진짜 위험(잠금 풀림)만.
- 강화 VM은 "프로필 객체"가 아닌 **VM 스펙의 참거짓 하나** — 정책은 코드의 표로 고정(사용자 정의 프로필은 YAGNI).
