# 보안: 잠금 모드·보안 기준 점검·강화 VM·호스트 신뢰·기밀 VM

클러스터 설정 하나로 모든 노드의 원격 셸(SSH·Cockpit)을 끄고(**잠금 모드**), 노드·VM·클러스터 설정을 정해진 항목으로 견주어
점수와 고칠 것을 보이고(**보안 기준 점검**), 보안 장치를 모두 갖춘 VM만 강화된 노드에서 돌린다(**강화 VM**) — 계획 104. 노드 TPM이 서명한 부팅 측정값을 리더가 검증해
관리자가 승인한 값과 견주고, 신뢰되지 않은 노드에는 새 VM을 놓지 않는다(**호스트 신뢰**) — 계획 105. CPU가 게스트 메모리를
암호화해 노드 root·하이퍼바이저도 읽지 못하는 VM을 켠다(**기밀 VM**, AMD SEV-SNP·Intel TDX) — 계획 106.
처음 보는 사람은 [README](../../README.md)의 빠른 시작부터. 설계는
[잠금 모드·보안 기준 점검·강화 VM 설계](../superpowers/specs/2026-12-14-lockdown-baseline-design.md). 디스크 암호화는
[디스크 암호화](encryption.md)에 있다.

- [클러스터 CA와 복구 코드](cluster.md#클러스터-ca와-복구-코드)
- [무엇을 막고 무엇을 막지 않나](#무엇을-막고-무엇을-막지-않나)
- [잠금 모드](#잠금-모드)
- [예외 사용자](#예외-사용자)
- [비상 해제와 재개](#비상-해제와-재개)
- [strict에서 되살리기(복구 모드)](#strict에서-되살리기복구-모드)
- [노드 상태와 경보](#노드-상태와-경보)
- [보안 기준 점검](#보안-기준-점검)
- [점검 항목과 고치는 법](#점검-항목과-고치는-법)
- [강화 VM](#강화-vm)
- [호스트 신뢰(TPM 원격 증명)](#호스트-신뢰tpm-원격-증명)
- [기밀 VM(SEV-SNP·TDX)](#기밀-vmsev-snptdx)
- [CLI·API 요약](#cliapi-요약)
- [웹](#웹)
- [노드의 로그인 경고문](#노드의-로그인-경고문)
- [SBOM(소프트웨어 구성 목록)](#sbom소프트웨어-구성-목록)

```bash
orbivisorctl settings lockdown normal --except admin      # SSH는 admin만(root 로그인 꺼짐), Cockpit 꺼짐
orbivisorctl security baseline --failed                   # 점수와 실패·경고 항목
orbivisorctl vm create web --disk web-disk0 --nic lan --hardened   # UEFI·Secure Boot·TPM·암호화를 갖춘 강화 VM
orbivisorctl settings lockdown off                        # 노드를 처음 상태로
```

## 무엇을 막고 무엇을 막지 않나

- **막는다**: 노드 하나의 root나 상태 백업으로 다른 노드의 인증서 만들기(복구 코드로 잠근
  [클러스터 CA](cluster.md#클러스터-ca와-복구-코드)), 노드 계정의 비밀번호·SSH 키를 훔쳐 원격 셸을 얻기(잠금 모드), 노드·VM의 보안 설정이 조용히 빠진 채로 두기(점검),
  보안 장치 없는 VM이나 격리가 약한 노드에서 민감한 VM 돌리기(강화 VM), 위트니스나 옛 디스크로 저장된 비밀번호 읽기([저장된 비밀 잠그기](cluster.md#저장된-비밀-잠그기)).
- **막지 않는다**: 이미 노드 root가 된 공격자(잠금을 풀 수 있다 — 보안 로드맵 5번 호스트 신뢰), 물리 접근(`normal`은 로컬
  콘솔을 남긴다), 노드의 sudo 정책·커널 lockdown LSM·IMA(범위 밖).
- 관리 길은 잠금 중에도 API·웹·`orbivisorctl`이다. 노드 OS 업데이트·진단도 웹(노드 › 업데이트)과 API로 한다.

## 잠금 모드

설정은 클러스터에 하나(`SettingsSpec.lockdown`)다 — 새 노드가 합류하면 저절로 잠긴다. 바꾸기는 `cluster.admin`이고 감사 로그에
`settings lockdown mode=… except=[…]`로 남는다. 모든 노드(위트니스 포함)가 기능 `lockdown`을 알 때만 `off`가 아닌 값을 받는다
(409 `feature_unavailable`).

| 대상 | `off` | `normal` | `strict` |
|---|---|---|---|
| SSH, 예외 사용자 없음 | 처음 상태로 | `sshd.service`·`sshd.socket`(Debian `ssh.*`) 끄기(disable --now) | 같음 |
| SSH, 예외 사용자 있음 | 처음 상태로 | 켜 두고 드롭인 `/etc/ssh/sshd_config.d/00-orbivisor-lockdown.conf`(`AllowUsers …`·`PermitRootLogin no`) | 같음 |
| Cockpit(`cockpit.socket`·`cockpit.service`, 있으면) | 처음 상태로 | 끄기 | 같음 |
| 로컬 콘솔 로그인(`getty@`·`autovt@`·`serial-getty@`) | 처음 상태로 | 그대로(비상 콘솔) | mask --now |

- 노드는 설정이 바뀌면 곧바로, 그 밖에는 60초마다 맞춘다 — 누가 sshd를 바깥에서 다시 켜도 다시 끈다. 위트니스(Linux)는
  등록 주기(60초)에 맞추므로 바뀜이 60초까지 늦다.
- 처음 맞추기 전 상태(유닛의 enabled·active, mask 안 된 getty)를 `{data_dir}/lockdown.json`(0600)에 한 번 적고, `off`로 돌아가면
  그대로 되돌린 뒤 지운다. 드롭인도 지운다.
- 드롭인을 쓰면 `sshd -t`로 검사하고(실패하면 드롭인을 지우고 오류로 알림 — sshd를 깨뜨리지 않는다), 도는 sshd를 reload한 뒤
  `sshd -T`로 `permitrootlogin no`·`allowusers`를 확인한다.
- macOS 노드는 맞추지 않는다(상태 없음 = 모름). systemd가 없는 Linux 노드는 `off`가 아니면 오류로 알린다.
- `strict`로 바꿀 때마다 확인이 필요하다: API는 `lockdown` 안의 `confirm: "strict"`(없으면 400 `confirmation_required`),
  CLI는 `--yes-strict`, 웹은 확인 대화상자.

## 예외 사용자

- VMware의 Exception Users와 같다: SSH로 들어올 수 있는 노드 사용자 이름. POSIX 이름(`[a-z_][a-z0-9_-]*`, 32자 이하), 16명까지,
  같은 이름 두 번은 400. **`root`는 넣을 수 없다**(400) — 잠금 모드는 원격 root 로그인을 늘 막는다.
- 예외 사용자가 노드에 없어도(`getent passwd`) 드롭인은 쓴다. 노드 상태 `missing_users`로 알리고 그 사용자는 들어오지 못한다.
- SSH 키·주소 제한은 노드 OS(`authorized_keys`·방화벽)에 맡긴다.
- 실험실·원격 운영에서는 **늘 예외 사용자(예: `admin`)를 넣고** 잠근다 — 콘솔이 없는 노드에서 SSH를 잃지 않게.

## 비상 해제와 재개

API·Raft 정족수가 없어도 노드 혼자 풀 수 있다. 노드의 로컬 콘솔에서 root로:

```bash
orbivisord lockdown release   # 표시 파일 {data_dir}/lockdown-release를 만들고 SSH·Cockpit·콘솔을 처음 상태로
# … 작업 …
orbivisord lockdown resume    # 표시를 지운다 — 몇 초 안에 클러스터 설정대로 다시 잠긴다
```

- 표시가 있는 동안 노드는 설정을 따르지 않고 `overridden: true`로 알린다 — 경보 `node_lockdown_overridden`이 뜨고 점검
  `node-lockdown`이 실패한다. 설정 파일이 기본 자리가 아니면 `orbivisord --config FILE lockdown release`.

## strict에서 되살리기(복구 모드)

`strict`는 로컬 콘솔 로그인도 막으므로, API가 없을 때(정족수 잃음·인증서 문제) 노드에 들어갈 길은 부트 로더의 복구 모드뿐이다.

1. 노드를 다시 켜고 GRUB 메뉴에서 항목을 고른 채 `e`를 누른다.
2. `linux …` 줄 끝에 `systemd.unit=rescue.target`을 더하고 `Ctrl-x`로 부팅한다(root 비밀번호를 묻는다 — 잠긴 getty와 상관없다).
3. `orbivisord lockdown release`로 풀고 `systemctl default`(또는 다시 시작)로 보통 부팅을 잇는다.
4. 문제를 고친 뒤 `orbivisord lockdown resume`, 또는 클러스터 설정을 `normal`·`off`로.

root 비밀번호를 모르면 설치 매체의 복구로 들어가 `{data_dir}/lockdown-release`를 만든다. 이 때문에 `strict`는 BMC·원격 콘솔이
있는 노드에서만 권한다.

## 노드 상태와 경보

- `NodeStatus.lockdown`: `{mode, ssh: off|restricted|on, cockpit: off|on|absent, console: on|off, missing_users, overridden,
  error}`. 설정이 `off`이고 비상 해제·오류가 없으면 없다. 웹: 노드 화면 머리 칩("잠김"·"해제됨(비상)"·"잠금 오류"), 설정 › 잠금
  모드의 노드 줄.
- 경보 `node_lockdown_overridden`(기본 규칙 `default-node-lockdown-overridden`, warning, 곧바로): 설정이 `off`가 아닌데 온라인
  노드가 `overridden`이거나 `error`인 동안.

## 보안 기준 점검

`GET /security-baseline`은 저장하지 않고 그때그때 Raft 상태로 셈한다(`vm-checks`와 같은 꼴). 경보는 없다 — 점수가 낮다고 깨우지
않는다(진짜 위험인 잠금 풀림만 경보).

- 결과: `pass`·`fail`·`warn`(가벼운 항목의 실패)·`unknown`(옛 노드·macOS·위트니스처럼 값이 없음).
- **점수** = 통과 무게 ÷ (`unknown`을 뺀) 전체 무게 × 100, 반올림. `warn`은 통과가 아니다. 센 항목이 없으면 100.
- 권한: 클러스터·노드 항목은 루트 `cluster.read`가 있을 때만, VM 항목은 볼 수 있는 VM만. 템플릿은 빠진다.
- 순서: 클러스터 → 노드 이름 순 → VM 이름 순, 대상 안은 아래 표 순서.
- 노드 사실(`NodeStatus.security` — SELinux·AppArmor·Secure Boot·sshd·CPU 취약점·시간 맞춤·방화벽)은 Linux 노드가 5분마다 읽어
  바뀔 때만 쓴다. 고친 뒤 점검에 보이기까지 5분까지 걸린다.

## 점검 항목과 고치는 법

| 항목 | 대상 | 통과 | 무게 | 고치는 법 |
|---|---|---|---|---|
| `lockdown` | 클러스터 | 잠금 모드가 `off`가 아님 | 3 | `settings lockdown normal --except admin` · 웹 설정 › 잠금 모드 |
| `two-factor` | 클러스터 | 2단계 인증을 요구하는 역할이나 로그인 방식이 있음 | 2 | `settings set two_factor.roles=admin` · 설정 › 로그인·2단계 인증 |
| `default-key-provider` | 클러스터 | 기본 키 공급자가 있음 | 1 | `key-provider create builtin local` — [디스크 암호화](encryption.md) |
| `node-lockdown` | 노드 | 설정을 따름(`overridden`·`error` 없음) | 3 | 노드에서 `orbivisord lockdown resume`, 오류는 노드 화면 |
| `ssh-root-login` | 노드 | sshd 없음·잠금으로 꺼짐·root 로그인 꺼짐 | 3 | 잠금 모드(드롭인이 `PermitRootLogin no`) |
| `ssh-password-auth` | 노드 | sshd 없음·꺼짐·비밀번호 로그인 꺼짐 | 1 (warn) | 노드 sshd에 `PasswordAuthentication no`, 또는 예외 없이 잠금 |
| `selinux` | 노드 | SELinux enforcing 또는 AppArmor 켜짐 | 2 | `/etc/selinux/config`의 `SELINUX=enforcing` 뒤 다시 시작 |
| `qemu-seccomp` | 노드 | QEMU seccomp 샌드박스 | 3 | 노드 설정 `[hypervisor]`에서 다시 켜고 orbivisord 다시 시작 |
| `qemu-user` | 노드 | QEMU가 root 아닌 사용자로 돌고 오류 없음 | 3 | `[hypervisor]` user, 노드 화면의 오류 |
| `qemu-mcs` | 노드 | SELinux enforcing이면 VM마다 MCS 라벨(아니면 통과) | 2 | Orbivisor SELinux 정책 패키지 |
| `core-scheduling` | 노드 | core scheduling `on` 또는 SMT 없음 | 2 | core scheduling 커널(5.14+) 또는 SMT 끄기 |
| `ksm-shared` | 노드 | KSM 꺼짐 | 1 (warn) | 노드에서 KSM 끄기(강화 VM은 켜져 있어도 합치지 않음) |
| `swap-encryption` | 노드 | 스왑 없음·zram·dm-crypt(스왑 파일은 모름) | 1 (warn) | 스왑을 dm-crypt로 암호화하거나 zram 쓰기([메모리 회수](capacity.md#메모리-회수)) |
| `cpu-vulnerabilities` | 노드 | 커널이 `Vulnerable`로 알리는 CPU 취약점 없음 | 2 | 커널·마이크로코드 업데이트 |
| `host-secure-boot` | 노드 | 펌웨어 Secure Boot로 부팅 | 1 (warn) | 펌웨어(UEFI) 설정 |
| `time-sync` | 노드 | NTP로 시계 맞춤 | 1 | chronyd 켜기·NTP 서버 |
| `host-firewall` | 노드 | firewalld 또는 nftables가 돎 | 1 (warn) | `systemctl enable --now firewalld` |
| `updates` | 노드 | 설치하지 않은 보안 패치가 없고 재부팅을 기다리지 않음 | 1 (warn) | 보안 패치 › 노드 패치 |
| `vm-secure-boot` | VM | UEFI + Secure Boot | 1 | VM 고치기 › 보안(꺼진 VM) · `vm set VM --secure-boot on` |
| `vm-tpm` | VM | vTPM | 1 (warn) | `vm set VM --tpm on` |
| `vm-encryption` | VM | 암호화 VM | 1 | `vm encrypt VM` · VM 메뉴 › 암호화 |
| `vm-hardened` | VM | 강화 VM | 1 (warn) | `vm set VM --hardened` · VM 고치기 › 보안 |
| `cvm-support` | 노드 | SEV-SNP나 TDX가 `ready` | 1 (warn) | BIOS·커널·펌웨어 — [기밀 VM › 노드 준비](#노드-준비) |
| `cvm-firmware-same` | 클러스터 | 기술마다 `ready` 노드의 펌웨어가 같음 | 1 (warn) | 같은 OVMF/TDVF 패키지 |
| `vm-confidential` | VM | 기밀 VM | 1 (warn) | `vm set VM --confidential sev-snp` · VM 고치기 › 보안(꺼진 VM) |

- 노드 잠금 상태가 `ssh: off`면 SSH 두 항목은 통과, `restricted`(드롭인을 `sshd -T`로 확인함)면 `ssh-root-login`도 통과다.
- `node-lockdown`은 상태가 없으면 설정이 `off`일 때 통과, 아니면 모름이다. `updates`는 아직 확인 전이거나, 확인 오류이거나, 원본에 보안 공지가 없거나, 만든 지 30일이 지난 패치 파일로 확인했으면 모름이다. 폐쇄망에서는 [OS 패치 파일](patching.md#폐쇄망-패치-파일)을 올려야 답이 나온다.
- `vm-secure-boot`는 VM의 노드(없으면 모든 노드)가 Secure Boot 펌웨어를 못 하면(예: Arm `virt`) 모름이다.

## 강화 VM

VM 스펙 `hardened: true`(거짓이면 쓰지 않는다 — 옛 노드도 VM을 푼다). 모든 노드가 기능 `hardened-vm`을 알 때만 받는다(409
`cluster_upgrading`). 정책은 코드의 표로 고정이다(사용자 정의 프로필 없음).

- **요구**(만들기·바꾸기 모두, 400 `hardened_requires`, `details.missing`에 고칠 칸 모두): `firmware: uefi`·`secure_boot`·`tpm`·
  `encryption`(암호화 VM — 디스크는 모두 암호화 볼륨). **차단**: GPU 통과(`gpus` — 장치를 통째로 넘기고 마이그레이션이 안 됨). 강화 VM에서
  이 칸을 끄는 바꾸기도 400이다 — 먼저 `hardened`를 끈다. `vm decrypt`도 400.
- **배치**: 강화 노드에만 놓는다 — QEMU seccomp 켜짐, QEMU 사용자가 있고 오류 없음, SELinux 라벨 오류 없음, core scheduling
  `on`·`no_smt`. 스케줄러·HA·마이그레이션·DPM·최적 배치·노드를 정한 켜기가 모두 같다. 맞는 노드가 없으면 409 `no_node`(까닭
  `not_hardened`). 이미 그 노드에서 도는 VM은 막지 않는다.
- **메모리**: 노드가 KSM을 켰어도 강화 VM은 `mem-merge=off` — 다른 VM과 같은 페이지를 나누지 않는다(계획 99의 부채널).
- 만들기: `vm create … --hardened`는 주지 않은 `--tpm`·`--secure-boot`을 켜고, `--encrypt`가 없으면 기본 키 공급자로 암호화한다
  (`--disk`는 `volume create --encrypt`로 만든 볼륨). 웹 VM 만들기의 "강화 VM" 스위치도 같다.
- 있는 VM: 먼저 `vm encrypt VM`(꺼진 VM), 그다음 `vm set VM --hardened`(TPM·Secure Boot를 함께 켠다 — UEFI 변수가 이미 있는
  VM의 Secure Boot는 `--reset-uefi-vars`). 끄기는 `vm set VM --hardened=false`.

## 호스트 신뢰(TPM 원격 증명)

노드가 무엇으로 부팅했는지를 클러스터가 확인한다. 리더가 10분마다 노드마다 난수(challenge)를 보내면, 노드는 TPM의 증명 키(AK)로
그 난수와 PCR 값(기본 0~7 — 펌웨어·부트 로더·Secure Boot 정책)을 서명한 quote로 답한다. 리더는 서명·난수·PCR 다이제스트를 검증하고
관리자가 **승인한** AK·PCR 값과 견준다. 설계는
[호스트 신뢰 설계](../superpowers/specs/2026-12-14-host-trust-design.md).

- **막는다**: 부트 로더·커널·펌웨어·Secure Boot 정책을 바꾸고 다시 켠 노드(PCR이 바뀜), TPM 없이 흉내 낸 노드(승인한 AK로 서명하지
  못하고, 새 키는 TPM 안에 있음을 증명해야 승인됨), 옛 quote 되풀이(리더의 난수).
- **막지 않는다**(첫 판의 한계): 켜진 채 root가 된 공격자의 실행 중 변조(IMA 런타임 허용 목록 검증은 아직 없음 — IMA는 노드 사실과
  점검으로만), 승인하는 순간 이미 변조된 노드(첫 승인을 믿는다 — 노드를 설치한 직후에 승인한다), 제조사를
  확인하지 않은 소프트웨어 TPM([TPM 신원 확인](#tpm-신원-확인)), 물리 TPM 공격.
  승인 값은 노드마다다.

### 판정

| 판정 | 뜻 |
|---|---|
| `trusted` | 최신 challenge에 맞는 quote가 검증되고 승인한 AK·PCR과 같다 |
| `untrusted` | 서명·난수·다이제스트가 틀리거나, TPM 키(AK)가 바뀌었거나, PCR이 승인 값과 다르다(`changed_pcrs`) |
| `unapproved` | quote는 맞지만 아직 승인하지 않았다(새 노드, 승인을 거둠) |
| `unavailable` | TPM이 없거나 1.2이거나 노드가 quote를 만들지 못한다(`attest_ready: false`) |
| `unknown` | 최신 challenge의 답이 2분 안에 오지 않았다(앞이 `trusted`면 15분 유예) |

### 모드

설정 `host_trust.mode`(클러스터에 하나, `cluster.admin`, 감사 `settings host-trust mode=… pcrs=[…]`). 위트니스 아닌 모든 노드가
기능 `host-trust`를 알 때만 `off`가 아닌 값을 받는다(409 `feature_unavailable`).

- `off`(기본): 확인하지 않는다. 노드의 TPM 사실은 보안 점검에 그대로 나온다.
- `audit`: 확인하고 경보·점검만 한다. 배치는 바뀌지 않는다.
- `enforce`: 그리고 `trusted`가 아닌 노드는 **새 VM을 받지 않는다** — 만들기·켜기·옮기기·HA 되살리기·DPM·최적 배치·fleet 받기·
  복원이 모두 그 노드를 거른다(409 `no_node`, 까닭 `node … is not trusted: … (node_untrusted: host trust is enforced)`). 이미 도는
  VM은 그대로 둔다(갑작스런 대량 마이그레이션을 피함) — 옮겨 내기는 관리자가 경보를 보고 한다. 합류 자체는 막지 않는다(합류 토큰이 이미
  관리자 승인) — 합류한 노드는 승인할 때까지 VM을 받지 않는다.
- `enforce`로 바꿀 때 VM이 도는 신뢰되지 않은 노드가 있으면 400 `untrusted_nodes`(`details.nodes: [{name, reason}]`) — 먼저
  승인하거나 `--force`.
- PCR: `pcrs`(0~23, 겹침 없이, 24개까지). 기본 0~7. 부트 로더가 커널과 커널 인자를 8·9에 재는 배포판이면 더한다. 목록을 바꾸면
  노드는 다시 승인할 때까지 `untrusted`다.

### 신뢰된 호스트에서만 켤 VM

`enforce`는 모든 VM에 걸린다. 중요한 VM에만 걸려면 **VM이나 공간마다** 신뢰된 호스트를 요구한다(계획 205, 기능 `trust-placement`). 모드가
`audit`이어도 듣는다. 설계는 [신뢰 기반 배치](../superpowers/specs/2027-01-01-plan205-trust-placement-design.md).

```bash
orbivisorctl vm set db --trusted-host true          # VM 하나(vm create --trusted-host도). false로 끈다
orbivisorctl folder trusted-hosts /team-a true      # 공간과 그 하위의 모든 VM(folder create --trusted-hosts도)
orbivisorctl vm get db                              # "trusted host: required by folder team-a, met"
```

- **켜기**: 요구가 있는 VM은 `trusted`인 노드에서만 켜지고, 그런 노드로만 옮겨 간다(만들기·HA 복구·비우기·균형 조정·복원 모두). 갈 곳이 없으면
  켜지 않고 까닭을 말한다(409 `no_node`). 공간의 요구는 VM에서 끌 수 없다. VM이나 폴더를 공간 밖으로 옮기면 없어지며, 옮기기 창과 감사 로그가 알린다.
- **사본도 요구를 가진다**: 요구가 있는 VM의 백업·DR 복제본·복제한 VM·다른 클러스터로 옮긴 VM은 공간 밖에 놓여도 제 것으로 요구를 가진다. 끄려면
  그 VM에 `--trusted-host false`. 받는 클러스터의 호스트 신뢰가 꺼져 있으면 옮기기는 409 `host_trust_off`이고, 복원한 VM은 켜지지 않는다.
- **다시 부팅한 노드**: 노드는 **이번 부팅의** quote를 리더가 확인한 뒤에야 요구가 있는 VM을 켠다(`waiting for a trusted host`). 정상 노드면
  부팅하고 1분 안에 끝난다. `enforce`면 모든 VM이 그렇다. 데몬만 다시 시작하면 도는 VM은 그대로다.
  확인은 리더가 쓰므로 **과반수가 없으면** 다시 부팅한 노드가 이 VM들을 켜지 못한다(두 노드 가운데 하나가 죽은 채 남은 노드를 다시 부팅한 때).
  부팅의 id는 그대로인데 TPM이 서명한 재시작 횟수가 바뀌면 `untrusted`다. 까닭을 확인하고 다시 승인하면 풀린다.
- **꺼졌다 켜지는 일**: 신뢰되지 않은 노드에서 도는 VM은 재부팅·메모리 스냅샷 되돌리기를 거절한다(409 `host_untrusted` — 그 노드가 다시 켜지 않는다).
  비정상 종료나 노드 재부팅으로 꺼진 채 기다리는 VM은 HA면 신뢰된 노드로 옮겨 켜고, 아니면 정지했다 시작하면 신뢰된 노드를 고른다.
- **신뢰를 잃으면**: 요구가 있는 도는 VM은 신뢰된 노드로 라이브 마이그레이션한다. 노드마다 한 번에 하나, 이름순이다. `untrusted`와 `unapproved`(승인
  취소)는 바로, `unavailable`과 `unknown`은 10분 뒤에 옮긴다. 갈 곳이 없거나 라이브로 옮길 수 없으면 **멈추지 않고** 그대로 돌리며 경보
  `vm_trust_violated`(기본 규칙 `default-vm-trust-violated`, critical)가 울린다.
- **요구를 켤 때 VM이 이미 신뢰되지 않은 노드에서 돌면** 그 VM도 바로 옮긴다. 공간에서 켤 때는 화면이 옮겨질 VM을 먼저 보인다.
- **모드 끄기**: 요구가 있는 VM이 있으면 `off`로 바꾸지 못한다(409 `trust_required`, `details.vms`). `--force`로 끄면 그 VM은 한 번 멈춘 뒤 다시
  켜지지 않는다. 모드가 `off`면 요구를 새로 켤 수도 없다(409 `host_trust_off`).
- **이중화(FT)**: 보조가 도는 노드가 신뢰를 잃으면 보조를 신뢰된 노드에 다시 만들고, 활성 쪽이면 보조로 넘긴다.
- **암호화 키**: `enforce`면 신뢰되지 않은 노드에 디스크 암호화 키(KEK)를 주지 않는다. 이미 받은 키는 거두지 못한다. KMIP 키는
  노드가 KMS에서 직접 받으므로 이 검사는 그 노드의 orbivisord가 한다 — KMS에서도 그 노드의 접근을 막는다.
- **권한**: VM의 요구는 `vm.config`, 공간의 요구는 **부모** 쪽의 `inventory.folder`다(공간 관리자가 위에서 정한 요구를 끄지 못하게).
- **감사**: 위반의 시작과 끝 `vm.trust_violated`·`vm.trust_restored`, 옮기기 `vm.trust_move`. VM이 언제 신뢰되지 않은 노드에서 돌았는지 남는다.
- 신뢰된 노드는 두 대 이상 둔다. 한 대뿐이면 그 노드가 죽을 때 요구가 있는 VM을 켤 곳이 없다.

**막지 못하는 것**: 노드의 검사는 그 노드의 orbivisord가 한다. 켜진 채 root가 된 공격자는 이 검사를 건너뛰고 이미 가진 디스크를 열 수 있고,
옮겨 온 VM의 메모리도 이미 손댔을 수 있다. 호스트에서 메모리까지 지키려면 [기밀 VM](#기밀-vm)을 쓴다. 구성원 노드의
root는 클러스터 상태에 직접 쓸 수 있어 판정을 스스로 고칠 수도 있다([실행 파일 감시](#실행-파일-감시)의 "막지 못하는 것"과 같다).

### TPM 준비

- 노드에 TPM 2.0(칩이나 펌웨어 TPM)과 `tpm2-tools`가 있어야 한다(`apt install tpm2-tools` · `dnf install tpm2-tools`). orbivisord가
  `tpm2_createek`·`tpm2_createak`·`tpm2_evictcontrol`로 AK를 만들어 영구 핸들 `0x81010002`에 두고, 그 뒤로는 `tpm2_quote`만 부른다.
  첫 AK 만들기는 몇 초 걸린다.
- 접근 경로는 노드 설정 `orbivisord.toml`의 `[attest] tcti`(tpm2-tools TCTI, 기본 `device:/dev/tpmrm0`). 물리 TPM이 없는
  시험 노드는 [swtpm](https://github.com/stefanberger/swtpm)을 쓴다:

  ```bash
  mkdir -p /var/lib/swtpm-host
  swtpm socket --tpm2 --tpmstate dir=/var/lib/swtpm-host \
    --server type=tcp,port=2321 --ctrl type=tcp,port=2322 --flags not-need-init,startup-clear --daemon
  ```

  ```toml
  [attest]
  tcti = "swtpm:host=127.0.0.1,port=2321"
  ```

  swtpm은 부팅을 재지 않으므로 PCR이 비어 있다 — 흐름(승인·바뀜·enforce)을 시험하는 데만 쓴다.
- 노드 사실(`NodeStatus.security`): `tpm{present, version}`, `measured_boot`(이벤트 로그 `/sys/kernel/security/tpm0/
  binary_bios_measurements`), `ima`(off·measure·appraise_log·appraise_enforce), `kernel_lockdown`(none·integrity·confidentiality),
  `module_sig_enforce`, `attest_ready`. 5분마다 읽어 바뀔 때만 쓴다.

### TPM 신원 확인

승인하기 전에 리더가 두 가지를 본다(계획 168).

- **키 확인**(필수): 노드가 서명에 쓰는 키(AK)가 정말 그 노드의 TPM 안에 있는지. 리더가 그 TPM만 풀 수 있게 잠근 난수를 보내고 답을 견준다.
  노드가 답한 뒤 1분 안에 끝나고, 키가 바뀌지 않으면 다시 하지 않는다. 끝나지 않으면 승인은 409 `key_not_proven`.
- **제조사 확인**: TPM의 인증서(EK 인증서)가 설정에 넣은 **TPM 제조사 CA**로 이어지는지. 이어지지 않으면 화면에 "제조사 미확인"으로 보이고,
  승인할 때 확인란(`--accept-unverified-tpm`)을 켜야 한다. **키 확인만으로는 소프트웨어 TPM(swtpm)을 가려내지 못한다** — 진짜 칩인지는
  제조사 확인으로만 안다.

제조사 CA는 제품에 들어 있지 않다. TPM 제조사(Infineon·STMicroelectronics·Nuvoton·AMD·Intel 등)가 공개한 루트나 중간 인증서를 PEM으로 모아
넣는다 — `orbivisorctl settings host-trust --mode audit --tpm-ca tpm-ca.pem`, 또는 설정 › 호스트 신뢰 › "TPM 제조사 CA". 64KiB·64개까지.
넣은 인증서는 저마다 신뢰 뿌리가 된다. `--require-tpm-cert true`("제조사 확인 필수")면 확인되지 않은 TPM은 승인할 수 없다(409
`tpm_cert_required`). 이미 승인한 노드는 그대로 둔다.

- 노드의 인증서는 TPM NV `0x01c0000a`(ECC P-256)에서 읽는다. RSA·P-384 인증서만 있거나 인증서를 인터넷에서 받아야 하는 TPM(일부 펌웨어
  TPM)은 "제조사 미확인"이다. 인증서 폐기 목록은 보지 않는다.
- TPM 하나로 두 노드가 답하면 뒤의 노드는 승인하지 않는다(409 `tpm_in_use`).
- **이 기능 앞에 승인한 노드**는 업그레이드 뒤 자동으로 키를 확인한다. 할 일은 없다. 24시간 안에 확인하지 못하면 `untrusted`("the TPM key is
  not proven")와 경보가 된다.
- 위트니스까지 모든 노드가 새 판이어야 승인하고 CA를 넣을 수 있다(409 `feature_unavailable`) — 롤링 업그레이드 동안은 기다린다.

### 승인·다시 승인·거두기

1. 노드를 설치하고(가능하면 Secure Boot를 켜고) 합류시킨다. 모드가 `audit`·`enforce`면 리더가 challenge를 보내고, 노드가 답하면
   판정은 `unapproved`, 경보 `node_trust_unapproved`(warning)가 울린다.
2. 노드가 기대한 펌웨어·부트 로더·커널로 부팅했음을 확인하고 승인한다 — `orbivisorctl node trust approve <노드>`(노드 이름을
   다시 친다, 스크립트는 `--yes`) 또는 웹 노드 › 보안 › 호스트 신뢰 › "승인…". 승인은 루트 `cluster.admin`, 노드가 **최신
   challenge(12분 안의 것)에 맞는 검증된 quote**로 답했어야 한다(아니면 409 `no_fresh_quote` — 몇 분 뒤 다시). 감사 `node trust approve <노드>
   ak=<지문> pcrs=[…]`.
3. 펌웨어·커널 업데이트처럼 PCR을 바꾸는 일을 하면 노드는 다시 켠 뒤 `untrusted`(경보 `node_untrusted`, critical)가 된다. PCR
   비교(`node trust <노드>`·웹 "PCR 비교")로 바뀐 번호를 보고, 예상한 바뀜이면 **다시 승인**한다. 예상하지 못했으면 노드를 빼고
   살핀다. enforce에서는 업데이트 전에 노드를 유지보수로 비우고, 다시 승인한 뒤 유지보수를 끝낸다.
4. 거두기: `orbivisorctl node trust revoke <노드>`(`DELETE /nodes/{key}/trust/approve`) — 판정은 `unapproved`. 노드를 지우면 신뢰
   기록도 지워진다.

### IMA 평가와 서명 체인

- 노드의 IMA를 평가 강제로 켜려면 커널 인자 `ima_policy=tcb ima_appraise=enforce`로 부팅하고 실행 파일에 `evmctl ima_sign`으로
  서명한다(배포판마다 다름 — RHEL·Rocky는 `ima-evm-utils`와 서명된 패키지, Debian은 손으로). 처음에는 `ima_appraise=log`로
  무엇이 막힐지 본다. 보안 점검 `ima`는 `appraise_enforce`면 통과, measure·log면 경고, off면 실패다.
- 커널 lockdown·모듈 서명 강제는 Secure Boot로 부팅하면 대부분 배포판이 켠다(아니면 `lockdown=integrity`·`module.sig_enforce=1`).
- 설치 ISO: Debian netinst의 서명된 부트 체인(shim → GRUB → 커널)을 그대로 둔다 — 리마스터는 EFI 부트 이미지를 바꾸지 않는다.
  CI(`ISO` 작업의 UEFI 경로)가 Secure Boot를 켠 OVMF(Microsoft 키)로 설치기까지 켜 본다.
- 패키지 저장소: Orbivisor apt 저장소는 서명된 `InRelease`·`Release.gpg`를 낸다(`packaging/repo/build-repo.sh`). 노드의 apt 소스는
  `signed-by=/usr/share/keyrings/<키>.gpg`로 그 저장소 키만 믿게 두고, `[trusted=yes]`는 쓰지 않는다.

### 실행 파일 감시

노드에서 **믿는 서명의 꾸러미에도 없고 승인한 적도 없는 파일**이 실행되면 알린다(계획 170). **실행을 막지 않는다.** 기본은 꺼짐이고 TPM이나
호스트 신뢰 모드와 상관없이 켤 수 있다.

1. 믿을 꾸러미 서명 키를 고른다: 설정 › 호스트 신뢰 › "실행 파일 감시", 또는 `orbivisorctl node trust files <노드>`가 보이는 지문으로
   `orbivisorctl settings host-trust --mode <지금 모드> --exec-watch-keys <지문>,<지문>`. 배포판의 키(와 쓰는 저장소의 키)에 **이 제품의
   키**까지 함께 고른다 — 빠뜨린 키의 꾸러미는 모두 모르는 파일이 된다. 이름은 키를 만든 쪽이 쓴 글이니 **지문**을 배포판이 공개한 것과 맞춰 본다.
2. 1분쯤 뒤 노드 › 보안 › "실행 파일 감시"에 모르는 파일이 폴더로 묶여 나온다. 꾸러미 없이 직접 설치한 프로그램은 확인하고 승인한다(고른
   것만, 폴더째로 고를 수 있음, 원하면 모든 노드에). 승인은 **해시**로 한다: 파일이 바뀌면 다시 알린다. "모든 노드"는 지금 있는 노드에만 쓴다 — 뒤에 합류한 노드는 다시 승인한다.
3. 모르는 파일이 5분 넘게 있으면 경보 `node_unknown_executable`(`default-node-unknown-executable`, warning)이 울린다. 켰는데 노드가
   감시하지 못할 때도 울린다.

- 켜면 노드 커널에 IMA 측정 규칙(`BPRM_CHECK`·`MMAP_CHECK`·`MODULE_CHECK`)을 쓴다. 노드를 다시 켤 필요는 없지만, **쓴 규칙은 감시를 꺼도 노드를
  다시 켤 때까지 남고** 실행된 파일마다 기록이 커널 메모리에 쌓인다. 노드에서 프로그램을 빌드하면 빨리 는다(10만 줄이 넘으면 화면이 알린다).
- 노드에 이미 다른 IMA 정책(`ima_policy=tcb` 등)이 있으면 건드리지 않고 "감시 안 됨"과 까닭을 보인다.
- 실행 기록은 커널에 있어 **파일을 지워도 목록과 경보에 남는다**. 빌드나 설치 중에 생긴 임시 파일(`/tmp`·`/var/tmp`)은 승인하지 말고, 유지보수
  시간에 노드를 다시 켜서 비운다.
- 노드는 모르는 파일을 폴더로 묶은 수(20개까지)와, 폴더마다 고르게 고른 파일 100개를 알린다. 보이는 것을 승인하면 다음 것이 나온다.
- `dnf update`로 파일이 바뀌어도 다시 승인할 것은 없다. 업데이트 앞에 실행한 파일의 서명된 헤더는 `<데이터 디렉터리>/exec-watch`에 둔다.
- 알아채지 못하는 것: `sh 파일`·`python 파일`처럼 믿는 해석기로 돌린 스크립트(직접 실행한 `#!` 스크립트는 알아챔), 파일 없이 메모리에서만 도는
  코드, 서명된 도구의 악용.
- **TPM으로 확인**: 호스트 신뢰 모드가 켜져 있고 노드의 TPM을 승인했으면(`trusted`), 리더가 10분마다 커널의 실행 기록을 PCR 10 quote와 함께
  받아 다시 계산해 맞춰 보고 꾸러미 서명도 직접 확인한다. 노드의 root를 빼앗아 데몬을 속여도 **이미 기록된 실행을 지우거나 고치면**
  들키고, 노드가 알리지 않은 모르는 파일도 목록에 나온다. 맞지 않거나 확인하던 노드가 15분 넘게 기록을 보내지 않으면 경보
  `node_exec_log_tampered`(`default-node-exec-log-tampered`, critical)가 울린다.
  - 화면과 `orbivisorctl node trust files <노드>`에 확인 결과가 나온다. TPM을 승인하지 않은 노드는 "TPM으로 확인하지 않음"이고 노드가 스스로 한
    판정만 쓴다 — 그 노드의 root를 빼앗은 공격자는 판정을 속일 수 있다.
  - 다른 해시로 재게 하거나(`security.ima` 속성) 쓰는 도중에 실행한 파일도 까닭과 함께 모르는 파일로 나온다.
  - **막지 못하는 것**: 클러스터 구성원 노드는 클러스터 상태에 직접 쓸 수 있고, 모든 노드가 클러스터 CA의 비밀 키를 갖고 있다. 그래서 노드
    하나의 root를 빼앗아 이 제품의 통로를 흉내 내는 공격자는 승인이나 확인 결과를 스스로 고칠 수 있다. 감사 로그를 클러스터 밖으로
    보내 두면(syslog) 이미 나간 기록은 고치지 못한다.
  - 증명하지 못하는 것: 감시를 켜기 전에(노드를 다시 켠 뒤 데몬이 뜨기 전을 포함) 실행된 파일. 기록은 노드를 다시 켜면 비워진다.
  - `kexec`로 커널만 바꾸면 기록과 TPM이 어긋나 경보가 난다. 노드는 다시 켜서 커널을 바꾼다.
- RPM 노드만 된다. Debian 노드는 "지원하지 않음"이다(dpkg는 꾸러미의 서명을 남기지 않는다). 키는 OpenPGP v4 RSA만 읽는다.
- 위트니스까지 모든 노드가 새 판이어야 켜고 승인할 수 있다(409 `feature_unavailable`).

### 점검 항목·경보

| 항목 | 대상 | 통과 | 무게 |
|---|---|---|---|
| `host-trust` | 클러스터 | `enforce`(audit는 경고, off는 실패) | 2 |
| `host-tpm` | 노드 | TPM 2.0(1.2·없음 실패, 판 모름은 모름) | 1 (warn) |
| `measured-boot` | 노드 | 측정 부팅 이벤트 로그가 있음 | 1 (warn) |
| `ima` | 노드 | IMA 평가 강제(measure·log는 경고) | 1 |
| `kernel-lockdown` | 노드 | lockdown integrity 이상 | 2 |
| `module-sig` | 노드 | 모듈 서명 강제 | 2 |
| `node-trust` | 노드 | `trusted`(모드 off·판정 없음은 모름) | 3 |

- 경보(기본 규칙, 모드가 `off`면 울리지 않음, 위트니스 빼고): `node_untrusted`(`default-node-untrusted`, critical)·
  `node_trust_unapproved`(`default-node-trust-unapproved`, warning). 값 글에 까닭과 `orbivisorctl node trust approve <노드>`.

## 기밀 VM(SEV-SNP·TDX)

VM 스펙 `confidential: sev-snp | tdx`(계획 106). CPU가 게스트 메모리를 VM마다 다른 키로 암호화하고 무결성을 지켜(SEV-SNP의 RMP,
TDX의 Secure EPT) 노드 root·하이퍼바이저가 게스트 메모리를 읽거나 몰래 바꾸지 못한다. VMM은 QEMU 그대로다. 설계는
[기밀 VM 설계](../superpowers/specs/2026-12-15-confidential-vm-design.md).

> **실기 검증 전**: 실험실·CI에 SEV-SNP·TDX CPU가 없어 단위·명령줄 골든·측정값 골든(참조 도구 `sev-snp-measure` 0.0.13·
> `dstack-mr` 0.6.8로 뽑은 값)·API 시험으로만 확인했다. 진짜 하드웨어에서 기밀 VM을 켜 게스트 보고서와 맞춰 보는 일은 하드웨어를
> 빌릴 때 한다(설계 §10.2). 그 전까지 웹은 측정값에 "계산값 — 실제 하드웨어 검증 전" 배지를 단다.

- **막는다**: 노드 root·탈취된 QEMU·`/proc/<pid>/mem`·메모리 덤프·DMA로 게스트 메모리 읽기·바꾸기, 게스트 페이지를 다른 곳에
  다시 매핑하기. 디스크 암호화(103)의 키처럼 게스트 메모리 안에 있는 비밀도 함께 가려진다.
- **막지 않는다**: 디스크·네트워크(호스트가 본다 — 디스크는 [암호화](encryption.md)를 켜고, 네트워크는 게스트가 TLS 등으로),
  서비스 거부(호스트는 VM을 끌 수 있다), 부채널 일부, 호스트가 주는 가상 장치(디스크·NIC·콘솔)를 통한 공격, 검증 서비스(relying
  party)와 키 내주기 — 게스트·사용자 몫이다.
- **SEV-SNP와 TDX**: SEV-SNP는 AMD EPYC 7003(Milan)·9004(Genoa)·9005(Turin), 펌웨어는 상태 없는 OVMF(`OVMF.amdsev.fd`), 게스트가
  PSP에 직접 보고서를 묻는다(VCEK 인증서는 AMD KDS에서). TDX는 Intel Xeon 5세대(Emerald Rapids)·6세대(Granite Rapids), 펌웨어는
  TDVF(`OVMF.inteltdx.fd`), 게스트의 quote는 호스트의 quote 생성 서비스(Intel DCAP QGS)가 서명한다. 기술은 VM이 고른다(`auto`
  없음) — 측정값·펌웨어·검증 길이 기술마다 달라서 HA로 다른 기술 노드에서 켜지면 검증이 깨진다.

### 노드 준비

| | SEV-SNP | TDX |
|---|---|---|
| BIOS | SMEE·SEV-SNP 켬, SNP 메모리 범위·SEV-ES ASID 한도, IOMMU 켬 | TME-MT·TDX·SEAM loader 켬, TDX 모듈 적재 |
| 커널 | 6.11+ (`/sys/module/kvm_amd/parameters/sev_snp` = `Y`, `/dev/sev`) | 6.16+ 와 커널 인자 `kvm_intel.tdx=1`(`/sys/module/kvm_intel/parameters/tdx` = `Y`) |
| QEMU | 9.1+ (`-object help`에 `sev-snp-guest`) | 10.1+ (`tdx-guest`) |
| 펌웨어 | `[confidential] snp_firmware` 또는 firmware descriptor 기능 `amd-sev-snp`(`mapping.device: memory`) | `tdx_firmware` 또는 descriptor 기능 `intel-tdx` |
| 그 밖 | — | quote가 필요하면 DCAP QGS·PCCS를 깔고 `[confidential] tdx_qgs = "unix:/var/run/tdx-qgs/qgs.socket"` |

노드는 시작할 때와 검사 루프가 바뀌었다고 볼 때 `NodeStatus.confidential`에 기술마다 `state`(`ready`·`disabled` — CPU는 되지만
위 가운데 빠진 것이 있음, `reason`이 처음 빠진 것·`unsupported`), `slots`(misc cgroup `misc.capacity`의 `sev_es`·`tdx` — 동시에
켤 수 있는 수, 없으면 제한 없음으로 봄), 펌웨어 경로·SHA-256, TDX `qgs`를 쓴다. x86_64 Linux KVM 노드만 쓴다(aarch64·macOS·
위트니스는 없음). `orbivisorctl node get`의 `confidential:` 줄과 웹 노드 개요의 "기밀 컴퓨팅" 카드가 그 값이다.
같은 기술의 노드에는 **같은 펌웨어**를 둔다 — measurement가 펌웨어에 달려 있다(점검 `cvm-firmware-same`).

### 제약

모든 노드(위트니스 빼고)가 기능 `confidential-vm`을 알 때만 받는다(409 `cluster_upgrading`). 함께 쓸 수 없는 칸이 있으면 400
`confidential_conflicts`(`details.conflicts`에 아래 이름이 이 차례로), 켜거나 기술을 바꿀 때 그 기술이 `ready`인 노드가 없으면 409
`confidential_unavailable`, 실행 중인 VM에서 켜고 끄거나 바꾸면 409 `vm_running`(꺼진 VM은 바꿀 수 있다 — 디스크는 그대로).

| 칸(`details.conflicts`) | 조건 | 까닭 |
|---|---|---|
| `machine` | `q35`만 | x86_64 기술(Arm CCA는 범위 밖) |
| `firmware` | `uefi`만 | OVMF·TDVF만 기밀 부팅을 안다 |
| `secure_boot` | 꺼짐 | 펌웨어를 `-bios`(상태 없음)로 올려 변수 저장소가 없다 — launch measurement가 펌웨어를 잰다 |
| `tpm` | 꺼짐 | swtpm 상태는 호스트 파일이라 기밀 경계 밖이다 |
| `gpus` | 없음 | TDISP 없는 장치 통과는 게스트 메모리를 호스트 장치에 연다 |
| `hugepages` | 없음 | 비공개 메모리(`guest_memfd`)는 4 KiB 페이지 |
| `max_memory_mib` | 없거나 `memory_mib`와 같음 | 기밀 게스트는 virtio-mem을 못 쓴다 |
| `max_vcpus` | 없거나 켤 때 vCPU 수와 같음 | QEMU가 기밀 vCPU 핫플러그를 하지 않는다 |
| `cpu` | 모델 `host`, 플래그 없음 | SNP CPUID 페이지·TDX CPUID 제약 |
| `numa_memory` | 없음(vNUMA 모양·전용 vCPU는 됨) | `guest_memfd`에 호스트 NUMA 묶기가 아직 없다 |

- 드라이버가 저절로 붙인다: KSM 끔(`mem-merge=off`), 풍선·빈 메모리 돌려주기 없음, virtio 장치 `iommu_platform=on`, SMM 끔.
- **강화 VM**과 함께 쓸 수 있다: `hardened` + `confidential`이면 Secure Boot·TPM을 요구하지 않는다(launch measurement가 대신함).
  암호화·GPU 없음·강화 노드는 그대로.
- **디스크 암호화는 권장**(막지 않음): 평문 디스크는 호스트가 읽는다. 웹 VM 만들기는 기밀을 고르면 암호화를 켜 둔다(키 공급자가
  있을 때), 점검 `vm-encryption`이 그대로 실패로 보인다.
- **게스트 OS**: SEV-SNP 5.19+·TDX 6.2+ 커널의 Linux(Ubuntu 24.04·RHEL 9.4+·Rocky 10). Windows는 paravisor 없이 SNP·TDX를 받지
  않는다(막지는 않는다 — 켜지지 않을 뿐).

### 배치·이동·HA·스냅샷

- **배치**: 그 기술이 `ready`이고 자리가 남은 노드에만 놓는다(처음 놓기·HA·옮기기 대상·DPM·균형·fleet 받기·복원·노드를 정한
  켜기가 모두 같다). 맞는 노드가 없으면 409 `no_node`·`no_capacity`의 까닭 끝에 `(not_confidential_capable)`(능력 없음 — 노드의
  `reason`) 또는 `(confidential_slots_full)`(자리가 참).
- **라이브 마이그레이션 없음**: `vm migrate`·fleet 라이브 옮기기는 409 `confidential_live_migration_unsupported` — 끄고 다른 노드에서 켜거나
  `vm move --cold`·fleet 콜드 마이그레이션을 쓴다. 최적 배치·DPM은 기밀 VM을 옮기지 않는다.
- **비우기·HA 되돌아가기**: GPU VM과 같은 정책 칸 `gpu_policy`(웹 이름 "라이브 마이그레이션할 수 없을 때")를 쓴다 — `block`(비우기가 "N
  confidential VM(s) block the drain"으로 멈춤), `restart`(정상 종료 뒤 다른 `ready` 노드에서 켬), `stop`(끔). VM마다의 정책이 먼저.
- **HA**: 노드가 죽으면 다른 `ready` 노드에서 **다시 켠다**(기존 길 — 배치만 거른다). HA 옮기기는 기밀 VM을 건너뛴다.
- **스냅샷**: 디스크 스냅샷은 된다. 메모리 스냅샷과 메모리 스냅샷 되돌리기는 409 `confidential_state_not_savable`, 예약 스냅샷은
  메모리를 조용히 끄고 디스크만 담는다. 백업·복제·내보내기는 디스크라 그대로.
- 오버커밋: 기밀 VM 메모리는 스왑·풍선으로 돌려받지 못한다. 기밀 VM이 도는 노드는 메모리 배율 ×1.0 이하를 권한다.

### 증명 재료(attestation)

검증은 게스트 주인의 검증 서비스(Intel Trust Authority, virtee `snpguest verify`, Keylime·Veraison 등)가 한다. 플랫폼은 **견줄
기준값만** 보인다 — 플랫폼이 검증하면 플랫폼을 믿어야 해 기밀 VM의 뜻이 줄어든다.

- VM을 켤 때(시작·HA 되살리기·찬 옮기기) 켠 노드가 펌웨어로 셈해 `VmStatus.confidential`에 쓴다: `measurement`(SEV-SNP launch
  digest·TDX MRTD, 48바이트 hex — 셈하지 못하면 빈 값이고 VM은 그대로 켠다), `host_data`(SNP `HOST_DATA`·TDX `MRCONFIGID`),
  `firmware_sha256`, `vcpus`, SNP `cpu_sig`·`policy`(`0x30000` — SMT 허용, DEBUG·마이그레이션 에이전트 끔), `verified`(SNP: QMP `query-sev`가
  `sev-snp`·`running`이었는지, TDX는 확인 수단이 없어 늘 없음). VM이 꺼지면 지운다.
- **`host_data`·`mrconfigid`의 뜻**: `SHA-256("orbivisor/cvm/v1" ‖ VM id 16바이트)`(SNP 32바이트)·같은 입력의 `SHA-384`(TDX
  48바이트). PSP·TDX 모듈이 보고서에 넣어 주므로 검증하는 쪽이 "이 보고서가 그 VM의 것"인지 본다. 복제·배포한 VM은 id가 새로워
  값도 다르다.
- measurement는 노드의 펌웨어·vCPU 수(SNP는 vCPU마다 VMSA를 잰다)에 달렸다. 같은 펌웨어의 노드에서는 같은 값이다.
- 게스트에서 확인하기:

```bash
# 호스트(관리 PC): 견줄 값
orbivisorctl vm attestation web -o json      # status.confidential 그대로(검증 서비스에 넣기 좋게)
# SEV-SNP 게스트 안
snpguest report report.bin request.bin --random   # 또는 configfs-tsm: /sys/kernel/config/tsm/report
snpguest display report report.bin                # MEASUREMENT·HOST_DATA를 위 값과 견줌
snpguest fetch vcek pem . report.bin && snpguest verify attestation . report.bin
# TDX 게스트 안(호스트에 QGS가 있어야 quote가 나옴)
trustauthority-cli quote                          # 또는 configfs-tsm — MRTD·MRCONFIGID를 위 값과 견줌
```

- 측정된 직접 커널 부팅·SNP ID block·SVSM vTPM·키 내주기(KBS)는 아직 없다(설계 §11).

### 점검·CLI

보안 기준 점검에 셋(무게 1·warn): `cvm-support`(노드 — 기술 가운데 `ready`가 있으면 통과, `disabled`만이면 경고와 까닭),
`cvm-firmware-same`(클러스터 — 기술마다 `ready` 노드의 펌웨어 해시가 하나), `vm-confidential`(VM — 기밀 VM이면 통과, 노드가 할 수
있는데 보통 VM이면 경고). 기밀 VM의 `vm-secure-boot`·`vm-tpm`은 통과로 센다("confidential VM: the launch measurement covers
firmware").

```bash
orbivisorctl node get svc01            # confidential: SEV-SNP ready (slots 509) · TDX unsupported
orbivisorctl vm create web --disk web-disk0 --nic lan --confidential sev-snp --encrypt
orbivisorctl vm set web --confidential off        # 꺼진 VM만(sev-snp|tdx|off)
orbivisorctl vm get web                # confidential: SEV-SNP on node svc01 (verified yes) + measurement·host data·firmware sha256
orbivisorctl vm attestation web        # tech·node·started·measurement·host data·firmware sha256·vcpus·cpu signature·policy·verified
```

## CLI·API 요약

| CLI | API |
|---|---|
| `settings lockdown off\|normal\|strict [--except u1,u2] [--yes-strict]` | `PATCH /settings` `{lockdown: {mode, exception_users, confirm?}}` |
| `settings get` | `GET /settings` → `spec.lockdown` |
| (노드 콘솔) `orbivisord lockdown release\|resume` | — (API 없이 노드 혼자) |
| `security baseline [--failed] [-o json]` | `GET /security-baseline` → `{score, items: [{check, target: {kind, name}, result, weight, detail?}]}` |
| `vm create … --hardened` | `POST /vms` `spec.hardened: true`(+ `firmware`·`secure_boot`·`tpm`·`encryption`) |
| `vm set VM --hardened[=false]` | `PUT /vms/{key}` `spec.hardened` |
| `vm create … --hardened --dry-run` | `POST /vm-checks`(암호화 요청 `{}`·`{provider}`도 받는다) |
| `node get NODE` | `GET /nodes/{key}` → `status.lockdown`·`status.security` |
| `node trust NODE [-o json]` | `GET /nodes/{key}/trust` → `{node, mode, verdict, reason?, checked_at?, last_quote_at?, changed_pcrs, approved?, ak_fingerprint?, pcrs: [{index, approved?, current?, changed}]}` |
| `node trust approve NODE [--yes] [--accept-unverified-tpm]` | `POST /nodes/{key}/trust/approve` `{confirm: "<노드 이름>", accept_unverified_tpm?}`(400 `confirm_mismatch`, 409 `no_fresh_quote`·`key_not_proven`·`tpm_unverified`·`tpm_cert_required`·`tpm_in_use`) |
| `node trust revoke NODE` | `DELETE /nodes/{key}/trust/approve` → 204 |
| `node trust files NODE [-o json]` | `GET /nodes/{key}/trust` → `exec_watch: {state, reason?, entries, unknown_total, unknown, keys}`, `approved_files` |
| `node trust approve-files NODE --sha256 H…\|--all-unknown [--all-nodes]` | `POST /nodes/{key}/trust/files` `{files: [{sha256, path}], all_nodes?}`(400 `too_many_files`, 409 `feature_unavailable`) |
| `node trust revoke-file NODE SHA256` | `DELETE /nodes/{key}/trust/files/{sha256}` → 204 |
| `node list`(`TRUST` 열 — 모드가 off면 없음) | `GET /node-trust` → `{mode, items: [NodeTrustView]}` |
| `settings host-trust --mode off\|audit\|enforce [--pcrs 0,4,7] [--tpm-ca FILE\|--clear-tpm-ca] [--require-tpm-cert true\|false] [--exec-watch-keys F,…\|--no-exec-watch] [--force]` | `PATCH /settings` `{host_trust: {mode, pcrs?, tpm_ca_pem?, require_tpm_cert?, exec_watch_keys?, force?}}` |
| `vm create … --confidential sev-snp\|tdx` | `POST /vms` `spec.confidential`(400 `confidential_conflicts`, 409 `confidential_unavailable`·`cluster_upgrading`) |
| `vm set VM --confidential sev-snp\|tdx\|off` | `PUT /vms/{key}` `spec.confidential`(실행 중이면 409 `vm_running`) |
| `vm get VM`·`vm attestation VM [-o json]` | `GET /vms/{key}` → `status.confidential` |
| `node get NODE`(`confidential:` 줄) | `GET /nodes/{key}` → `status.confidential` |

## 웹

- **보안 점검·패치 › 보안 점검**(`/security`): 점수 고리와 실패·경고·모름·통과 수, 탭 "노드 / VM / 클러스터"(괄호는
  문제 있는 대상 수)의 표 — 줄마다 대상과 항목별 칩. 실패·경고·모름 칩을 누르면 찾은 것(서버 detail)과 고치는 법, 이동 단추(잠금 모드
  설정·2단계 인증·키 공급자·보안 패치·VM 보안 고치기·VM 암호화 대화상자·노드 화면). "문제만" 스위치. 1분마다 다시 읽는다.
- **설정 › 일반 › 잠금 모드** 카드(모든 노드가 `lockdown`을 알 때): 모드(끔·보통·엄격 — 엄격은 확인 대화상자), 예외 사용자(서버와
  같은 검사), 비상 해제 명령과 엄격 복구 경고, 노드마다 맞춘 결과(SSH·Cockpit·콘솔·없는 사용자·풀림(비상)·오류). 저장 막대로 저장.
- **노드 화면 머리**: 잠금 칩 — "잠김"(초록), "해제됨(비상)"(노랑), "잠금 오류"(빨강, 풍선에 까닭).
- **VM 생성**: 머리 줄의 "강화 VM" 스위치(빈 VM 바탕, 모든 노드가 `hardened-vm`을 알 때) — 켜면 UEFI·Secure Boot·TPM과 암호화
  칸을 채우고 잠근다(끄면 풀림). 빠진 것(예: GPU)은 미리 확인이 "강화 VM에는 …" 문제로 알린다.
- **VM 고치기 › 보안**: "강화 VM" 스위치(암호화 VM만 켤 수 있음 — 아니면 까닭), 켜면 TPM·Secure Boot를 켜고 잠근다(펌웨어 칸도).
- **VM 칩**: VM 목록·VM 머리에 "강화"(풍선에 뜻).
- **경보 규칙**: 조건 `node_lockdown_overridden`(대상 노드), 작업·경보 실패 글에 까닭과 고치는 법.
- **노드 › 보안 › 호스트 신뢰** 카드(노드가 `host-trust`를 알 때, 개요에는 상태만): 판정 칩과 까닭, 마지막 검사·마지막 quote, TPM 키(AK) 지문,
  승인(누가·언제), 노드 사실(TPM·측정 부팅·IMA·커널 lockdown·모듈 서명). "PCR 비교" 서랍(번호·승인 값·지금 값, 바뀐 줄은 빨강과
  "바뀜"). 루트 `cluster.admin`에게만 "승인…"(노드 이름을 다시 침)·"재승인…"·"승인 취소…". 모드가 off면 그 뜻과 설정 링크.
- **노드 › 보안 › 실행 파일 감시** 카드(감시가 켜진 노드): 폴더로 묶은 모르는 파일(찾기, 폴더째로 고르기, "N개 승인…", 모든 노드 확인란),
  승인한 파일(거두기).
  신뢰된 호스트를 요구하는 VM이 있으면 "승인 취소…" 창이 옮겨질 수를 보인다.
- **VM 생성·고치기 › "신뢰된 호스트에서만 시작"**, **VM 개요 › 설정 › 신뢰된 호스트**(요구가 있을 때만): 충족·대기 중·위반, 요구가 온 곳, 까닭,
  옮기지 못하는 까닭. **인벤토리의 공간 메뉴 › "신뢰된 호스트만 사용"**.
- **노드 목록**: "호스트 신뢰" 칩 열(모드가 off면 없음, 풍선에 까닭).
- **설정 › 일반 › 호스트 신뢰** 카드(위트니스 아닌 모든 노드가 `host-trust`를 알 때): 모드(끔·감사·강제 — 강제 경고), PCR 목록(서버와
  같은 검사). 강제로 바꿀 때 400 `untrusted_nodes`면 노드와 까닭을 보이고 "그래도 강제"를 묻는다. 보안 점검의 `host-trust` 칩이 이
  카드로 간다.
- **오류**: 강제로 걸러진 `no_node`에는 "노드 화면에서 승인하거나 까닭을 본다"를 덧붙인다. 경보 조건 `node_untrusted`·
  `node_trust_unapproved`의 까닭·고치는 법.
- **VM 생성 › 고급 설정 › 보안**(모든 노드가 `confidential-vm`을 알 때): "기밀 VM" 고르기(끔·SEV-SNP·TDX — `ready` 노드가 없는
  기술은 "준비된 노드 없음"으로 막힘). 고르면 함께 쓸 수 없는 칸을 맞추고("기밀 VM에 맞춰 바꿈: TPM, …") 펌웨어·머신·CPU 모델·
  플래그·핫플러그 상한·hugepages·NUMA 메모리 묶기·TPM·Secure Boot를 잠근다(끄면 풀림). GPU 칸을 빼고 청구를 비우며, 암호화 칸을
  켜 둔다(키 공급자가 있을 때). "라이브로 옮기지 않음 — HA·비우기는 다시 켜기" 한 줄. 그림의 보안 칸에 "기밀 SEV-SNP". 강화 스위치와
  함께면 TPM·Secure Boot를 채우지 않는다.
- **VM 고치기 › 보안**: 같은 고르기(꺼진 VM만 — 실행 중이면 잠금과 까닭, GPU VM은 "먼저 GPU를 뺀다"). 강화 VM이 기밀을 끄면
  TPM·Secure Boot를 다시 켠다. 예약 스냅샷 칸은 기밀 VM이면 메모리 대신 "디스크만" 안내.
- **VM 칩**: 목록·머리에 "기밀(SEV-SNP)"·"기밀(TDX)". **VM 개요 › 기밀 VM** 카드: 기술과 "계산값 — 실제 하드웨어 검증 전" 배지, 켠 노드·
  시각, measurement·HOST_DATA(TDX는 MRCONFIGID)·펌웨어 SHA-256(앞뒤 8자, 복사 단추로 전체), vCPU·정책, QEMU 확인. 꺼져 있으면
  "켜면 계산됩니다". ⓘ는 게스트에서 확인하는 법.
- **옮기기**: 기밀 VM은 이 클러스터로의 라이브 옮기기가 막히고 까닭을 보이며, 다른 클러스터로는 콜드 마이그레이션만. 스냅샷 카드는 메모리
  칸 대신 "기밀 VM의 메모리는 저장할 수 없음".
- **노드 › 개요 › 기밀 컴퓨팅** 카드(능력을 알린 노드): SEV-SNP·TDX마다 상태 칩(준비됨·설정 안 됨·지원 안 함), 자리 수, 펌웨어 경로와
  해시, 설정 안 됨의 까닭, TDX가 준비됐는데 QGS가 없으면 경고.
- **GPU › 라이브 마이그레이션할 수 없을 때**: 클러스터 기본 정책(`gpu_policy`) — GPU VM과 기밀 VM에 함께 쓴다.
- **오류**: `confidential_conflicts`는 칸 이름 목록으로, `no_node`·`no_capacity`의 `not_confidential_capable`·`confidential_slots_full`
  까닭에는 할 일을 덧붙인다.

## 노드의 로그인 경고문

계획 127. 로그인 경고문(관리 › 보안 › 로그인 경고문, 설정 `login_notice` — [접근 › 로그인과 세션](access.md#로그인과-세션))에서
"노드에도 표시"(`nodes: true`)를 켜면 노드마다 orbivisord가 잠금 모드와 같은 길로 글을 놓는다: `/etc/issue`(로컬 콘솔 — `\`는
agetty가 풀지 않게 두 번 적음), `/etc/issue.net`, sshd 드롭인 `/etc/ssh/sshd_config.d/00-orbivisor-banner.conf`(`Banner /etc/issue.net`).
처음 파일은 `{data_dir}/banner-originals/`에 한 번만 두고, 끄거나 경고문을 지우면 되돌리고 드롭인을 지운다. 드롭인을 쓴 뒤
`sshd -t`가 실패하면 드롭인을 지우고 sshd를 다시 읽지 않는다. Cockpit 로그인 화면은 `/etc/issue.net`을 따로 보이지 않는다(Cockpit의
`[Session] Banner`는 범위 밖). 잠금 모드처럼 위트니스에도 놓는다.

## RPM과 실행 파일 서명

업데이트 묶음의 서명(Ed25519)과 따로, RPM 자체와 그 안의 파일마다 서명한다(계획 169). RPM은 GPG, 파일은 IMA 서명(ECDSA P-256)이고 공개 키는
꾸러미가 `/usr/share/orbivisor/keys/`에 싣는다(`RPM-GPG-KEY-orbivisor`, `ima-orbivisor.der`).

```bash
# 손으로 깔기 전에: 이 키만 든 빈 rpm DB로 확인한다(노드가 하는 것과 같다)
db=$(mktemp -d)
rpmkeys --dbpath "$db" --import RPM-GPG-KEY-orbivisor
rpmkeys --dbpath "$db" --define '_pkgverify_level all' -Kv orbivisor-<판>-1.el10.<arch>.rpm && echo 맞음
rpm -qi orbivisor | grep Signature                           # 깔린 꾸러미에 서명이 있는지(누구 것인지는 확인하지 않음)
rpm -q orbivisor --qf '[%{FILENAMES} %{FILESIGNATURES}\n]'   # 파일마다의 IMA 서명
```

`--define` 없이 `rpmkeys -K`만 쓰면 안 된다: el10의 기본값은 서명 없는 RPM도 통과시킨다. `dnf install ./….rpm`도 기본값에서는 서명을 보지 않는다.
공개 키는 RPM과 다른 믿는 길로 받는다.

- **업그레이드 때 확인.** 노드는 지금 깔린 판이 실어 온 공개 키로만 다음 판의 RPM을 확인한다. 노드의 rpm DB에 있는 다른 키(배포판·EPEL)로
  서명한 것은 받지 않고, RPM이 아닌 꾸러미도 받지 않는다. 키를 싣지 않은 옛 판에서 올릴 때는 묶음 서명만 본다 — 키를 실은 판을 한 번 깔면 그 뒤로 강제된다.
- **파일 서명으로 실행을 막지는 않는다.** 서명은 rpm DB에 남고, 커널의 IMA 정책은 바꾸지 않는다. deb에는 파일 서명이 없다(apt 색인 서명만).
- 이 노드의 root는 막지 못한다: root는 키 파일과 rpm DB를 고칠 수 있다.

**서명하는 쪽.** 빌드할 때 공개 키 둘이 든 폴더를 `ORBIVISOR_RPM_KEYS_DIR`로 준다(정식 빌드에는 꼭 필요). 서명은 비밀 키가 있는 다른 기계에서
한 뒤 묶는다. 묶음 키와 RPM 키를 다른 곳에 두면 하나가 새도 RPM 노드에는 깔 수 없다. **deb 노드에는 이 이득이 없다**: 묶음 서명만 보므로 묶음 키 하나로 깔린다.
스크립트는 꾸러미가 실은 공개 키가 서명 키와 맞지 않으면 거절한다(그 판을 깐 노드가 다음 판을 모두 거절하게 되므로).

```bash
ORBIVISOR_RPM_GPG_KEY_ID=<키> ORBIVISOR_IMA_KEY=ima.pem packaging/rpm/sign-rpm.sh orbivisor-<판>-1.el10.<arch>.rpm
```

**키 바꾸기.** ① 옛 키로 서명한 판 N에 옛 공개 키와 새 공개 키를 함께 싣는다(`RPM-GPG-KEY-orbivisor`에 이어 붙임). ② N+1부터 새 키로 서명한다.
③ 그 뒤 판에서 옛 공개 키를 뺀다. N을 건너뛴 노드는 N+1을 거절하므로 N을 먼저 깐다.
옛 키가 샜을 때도 같은 차례이고, N과 새 공개 키만 실은 N+1을 잇달아 낸다. N+1을 깔 때까지 노드는 옛 키를 받는다.

## SBOM(소프트웨어 구성 목록)

계획 127. 패키지(deb·RPM)는 자기 SBOM을 `/usr/share/orbivisor/sbom/`에 싣는다(계획 153) — `orbivisord`·`orbivisorctl`·
`orbivisor-agent`(게스트 도구)·`orbivisor-restore`(파일 복원 도우미)·`web`의 `<이름>.cdx.json`. 다른 파일처럼 패키지 해시에 들어 있어
`dpkg --verify orbivisor`·`rpm -V orbivisor`로 바뀌지 않았는지 보고, 업데이트 파일(`.orbu`)의 서명도 이것까지 덮는다. 망이 끊긴 곳에서도
취약점 검사기에 바로 넣는다(예: `grype sbom:/usr/share/orbivisor/sbom/orbivisord.cdx.json`). Rust 목록은 모든 대상 플랫폼과 빌드
의존성을, 웹 목록은 개발 도구까지 담으므로 노드에서 실제로 도는 것보다 넓다. 복원 이미지에 든 Debian 바이너리는
`/usr/share/doc/orbivisor-restore-image/debian.lock`에, QEMU 같은 OS 패키지는 배포판의 목록에 있다.

패키지를 만들 때는 `scripts/sbom.sh dist/sbom <판>`으로 만들어 `ORBIVISOR_SBOM_DIR=dist/sbom`을 `build-deb.sh`·`build-rpm.sh`에 준다. 파일에
적힌 판과 잠금 파일(`Cargo.lock`·`pnpm-lock.yaml`) 해시가 그 패키지와 다르면 멈춘다. 정식 빌드(`ORBIVISOR_LICENSE_KEYS`)는 SBOM 없이는
만들지 않고, 개발 패키지는 없으면 빼고 만든다.

CI의 `sbom` 작업이 커밋마다 CycloneDX 1.5 JSON을 만들어 아티팩트 `orbivisor-sbom`으로 올린다: 크레이트마다
`<크레이트>.cdx.json`(`cargo cyclonedx --all-features --target all`, Cargo.lock의 판 그대로)과 웹의 `web.cdx.json`(cdxgen이 `pnpm-lock.yaml`만
읽는다 — 설치·스크립트 없음). 손으로 만들려면 `cargo install cargo-cyclonedx` 뒤 `scripts/sbom.sh <출력 디렉터리> [판]`(Node 22가 있으면
cdxgen은 npx로 받는다). 권고 검사는 따로 `cargo deny`(CI `deny`)가 한다.
