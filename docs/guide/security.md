# 보안: 잠금 모드·보안 기준 점검·강화 VM·호스트 신뢰

클러스터 설정 하나로 모든 노드의 원격 셸(SSH·Cockpit)을 끄고(**잠금 모드**), 노드·VM·클러스터 설정을 정해진 항목으로 견주어
점수와 고칠 것을 보이고(**보안 기준 점검**), 보안 장치를 모두 갖춘 VM만 강화된 노드에서 돌린다(**강화 VM**) — 계획 104. 노드 TPM이 서명한 부팅 측정값을 리더가 검증해
관리자가 승인한 값과 견주고, 신뢰되지 않은 노드에는 새 VM을 놓지 않는다(**호스트 신뢰**) — 계획 105.
처음 보는 사람은 [README](../../README.md)의 빠른 시작부터. 설계는
[잠금 모드·보안 기준 점검·강화 VM 설계](../superpowers/specs/2026-12-14-lockdown-baseline-design.md). 디스크 암호화는
[디스크 암호화](encryption.md)에 있다.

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
- [CLI·API 요약](#cliapi-요약)
- [웹](#웹)

```bash
orbivisorctl settings lockdown normal --except admin      # SSH는 admin만(root 로그인 꺼짐), Cockpit 꺼짐
orbivisorctl security baseline --failed                   # 점수와 실패·경고 항목
orbivisorctl vm create web --disk web-disk0 --nic lan --hardened   # UEFI·Secure Boot·TPM·암호화를 갖춘 강화 VM
orbivisorctl settings lockdown off                        # 노드를 처음 상태로
```

## 무엇을 막고 무엇을 막지 않나

- **막는다**: 노드 계정의 비밀번호·SSH 키를 훔쳐 원격 셸을 얻기(잠금 모드), 노드·VM의 보안 설정이 조용히 빠진 채로 두기(점검),
  보안 장치 없는 VM이나 격리가 약한 노드에서 민감한 VM 돌리기(강화 VM).
- **막지 않는다**: 이미 노드 root가 된 공격자(잠금을 풀 수 있다 — 보안 로드맵 5번 호스트 신뢰), 물리 접근(`normal`은 로컬
  콘솔을 남긴다), 노드의 sudo 정책·커널 lockdown LSM·IMA(범위 밖).
- 관리 길은 잠금 중에도 API·웹·`orbivisorctl`이다. 노드 OS 업데이트·진단도 웹(노드 › 업데이트)과 API로 한다.

## 잠금 모드

설정은 클러스터에 하나(`SettingsSpec.lockdown`)다 — 새 노드가 합류하면 저절로 잠긴다. 바꾸기는 `cluster.admin`이고 감사 기록에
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
  error}`. 설정이 `off`이고 비상 해제·오류가 없으면 없다. 웹: 노드 화면 머리 칩("잠김"·"풀림(비상)"·"잠금 오류"), 설정 › 잠금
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
| `cpu-vulnerabilities` | 노드 | 커널이 `Vulnerable`로 알리는 CPU 취약점 없음 | 2 | 커널·마이크로코드 업데이트 |
| `host-secure-boot` | 노드 | 펌웨어 Secure Boot로 부팅 | 1 (warn) | 펌웨어(UEFI) 설정 |
| `time-sync` | 노드 | NTP로 시계 맞춤 | 1 | chronyd 켜기·NTP 서버 |
| `host-firewall` | 노드 | firewalld 또는 nftables가 돎 | 1 (warn) | `systemctl enable --now firewalld` |
| `updates` | 노드 | 밀린 패키지 없음 | 1 (warn) | 노드 › 업데이트 |
| `vm-secure-boot` | VM | UEFI + Secure Boot | 1 | VM 고치기 › 보안(꺼진 VM) · `vm set VM --secure-boot on` |
| `vm-tpm` | VM | vTPM | 1 (warn) | `vm set VM --tpm on` |
| `vm-encryption` | VM | 암호화 VM | 1 | `vm encrypt VM` · VM 메뉴 › 암호화 |
| `vm-hardened` | VM | 강화 VM | 1 (warn) | `vm set VM --hardened` · VM 고치기 › 보안 |

- 노드 잠금 상태가 `ssh: off`면 SSH 두 항목은 통과, `restricted`(드롭인을 `sshd -T`로 확인함)면 `ssh-root-login`도 통과다.
- `node-lockdown`은 상태가 없으면 설정이 `off`일 때 통과, 아니면 모름이다. `updates`는 아직 확인 전이거나 확인 오류면 모름.
- `vm-secure-boot`는 VM의 노드(없으면 모든 노드)가 Secure Boot 펌웨어를 못 하면(예: Arm `virt`) 모름이다.

## 강화 VM

VM 스펙 `hardened: true`(거짓이면 쓰지 않는다 — 옛 노드도 VM을 푼다). 모든 노드가 기능 `hardened-vm`을 알 때만 받는다(409
`cluster_upgrading`). 정책은 코드의 표로 고정이다(사용자 정의 프로필 없음).

- **요구**(만들기·바꾸기 모두, 400 `hardened_requires`, `details.missing`에 고칠 칸 모두): `firmware: uefi`·`secure_boot`·`tpm`·
  `encryption`(암호화 VM — 디스크는 모두 암호화 볼륨). **막음**: GPU 통과(`gpus` — 장치를 통째로 넘기고 이주가 안 됨). 강화 VM에서
  이 칸을 끄는 바꾸기도 400이다 — 먼저 `hardened`를 끈다. `vm decrypt`도 400.
- **배치**: 강화 노드에만 놓는다 — QEMU seccomp 켜짐, QEMU 사용자가 있고 오류 없음, SELinux 라벨 오류 없음, core scheduling
  `on`·`no_smt`. 스케줄러·HA·이주·DPM·균형 조정기·노드를 정한 켜기가 모두 같다. 맞는 노드가 없으면 409 `no_node`(까닭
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
  못함), 옛 quote 되풀이(리더의 난수).
- **막지 않는다**(첫 판의 한계): 켜진 채 root가 된 공격자의 실행 중 변조(IMA 런타임 허용 목록 검증은 아직 없음 — IMA는 노드 사실과
  점검으로만), 승인하는 순간 이미 변조된 노드(첫 승인을 믿는다 — 노드를 설치한 직후에 승인한다), EK 인증서 체인 검증, 물리 TPM 공격.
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
- `enforce`: 그리고 `trusted`가 아닌 노드는 **새 VM을 받지 않는다** — 만들기·켜기·옮기기·HA 되살리기·DPM·균형 조정·fleet 받기·
  복원이 모두 그 노드를 거른다(409 `no_node`, 까닭 `node … is not trusted: … (node_untrusted: host trust is enforced)`). 이미 도는
  VM은 그대로 둔다(갑작스런 대량 이주를 피함) — 옮겨 내기는 관리자가 경보를 보고 한다. 합류 자체는 막지 않는다(합류 토큰이 이미
  관리자 승인) — 합류한 노드는 승인할 때까지 VM을 받지 않는다.
- `enforce`로 바꿀 때 VM이 도는 신뢰되지 않은 노드가 있으면 400 `untrusted_nodes`(`details.nodes: [{name, reason}]`) — 먼저
  승인하거나 `--force`.
- PCR: `pcrs`(0~23, 겹침 없이, 24개까지). 기본 0~7. 부트 로더가 커널과 커널 인자를 8·9에 재는 배포판이면 더한다. 목록을 바꾸면
  노드는 다시 승인할 때까지 `untrusted`다.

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

### 승인·다시 승인·거두기

1. 노드를 설치하고(가능하면 Secure Boot를 켜고) 합류시킨다. 모드가 `audit`·`enforce`면 리더가 challenge를 보내고, 노드가 답하면
   판정은 `unapproved`, 경보 `node_trust_unapproved`(warning)가 울린다.
2. 노드가 기대한 펌웨어·부트 로더·커널로 부팅했음을 확인하고 승인한다 — `orbivisorctl node trust approve <노드>`(노드 이름을
   다시 친다, 스크립트는 `--yes`) 또는 웹 노드 › 개요 › 호스트 신뢰 › "승인…". 승인은 루트 `cluster.admin`, 노드가 **최신
   challenge에 맞는 검증된 quote**로 답했어야 한다(아니면 409 `no_fresh_quote` — 몇 분 뒤 다시). 감사 `node trust approve <노드>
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
| `node trust approve NODE [--yes]` | `POST /nodes/{key}/trust/approve` `{confirm: "<노드 이름>"}`(400 `confirm_mismatch`, 409 `no_fresh_quote`) |
| `node trust revoke NODE` | `DELETE /nodes/{key}/trust/approve` → 204 |
| `node list`(`TRUST` 열 — 모드가 off면 없음) | `GET /node-trust` → `{mode, items: [NodeTrustView]}` |
| `settings host-trust --mode off\|audit\|enforce [--pcrs 0,4,7] [--force]` | `PATCH /settings` `{host_trust: {mode, pcrs?, force?}}` |

## 웹

- **설정 › 보안 점검**(`/security`, 설정 목차의 보안 묶음): 점수 고리와 실패·경고·모름·통과 수, 탭 "노드 / VM / 클러스터"(괄호는
  문제 있는 대상 수)의 표 — 줄마다 대상과 항목별 칩. 실패·경고 칩을 누르면 찾은 것(서버 detail)과 고치는 법, 이동 단추(잠금 모드
  설정·2단계 인증·키 공급자·VM 보안 고치기·VM 암호화 대화상자·노드 화면). "문제만" 스위치. 1분마다 다시 읽는다.
- **설정 › 일반 › 잠금 모드** 카드(모든 노드가 `lockdown`을 알 때): 모드(끔·보통·엄격 — 엄격은 확인 대화상자), 예외 사용자(서버와
  같은 검사), 비상 해제 명령과 엄격 복구 경고, 노드마다 맞춘 결과(SSH·Cockpit·콘솔·없는 사용자·풀림(비상)·오류). 저장 막대로 저장.
- **노드 화면 머리**: 잠금 칩 — "잠김"(초록), "풀림(비상)"(노랑), "잠금 오류"(빨강, 풍선에 까닭).
- **VM 만들기**: 머리 줄의 "강화 VM" 스위치(빈 VM 바탕, 모든 노드가 `hardened-vm`을 알 때) — 켜면 UEFI·Secure Boot·TPM과 암호화
  칸을 채우고 잠근다(끄면 풀림). 빠진 것(예: GPU)은 미리 확인이 "강화 VM에는 …" 문제로 알린다.
- **VM 고치기 › 보안**: "강화 VM" 스위치(암호화 VM만 켤 수 있음 — 아니면 까닭), 켜면 TPM·Secure Boot를 켜고 잠근다(펌웨어 칸도).
- **VM 칩**: VM 목록·VM 머리에 "강화"(풍선에 뜻).
- **경보 규칙**: 조건 `node_lockdown_overridden`(대상 노드), 작업·경보 실패 글에 까닭과 고치는 법.
- **노드 › 개요 › 호스트 신뢰** 카드(노드가 `host-trust`를 알 때): 판정 칩과 까닭, 마지막 검사·마지막 quote, TPM 키(AK) 지문,
  승인(누가·언제), 노드 사실(TPM·측정 부팅·IMA·커널 lockdown·모듈 서명). "PCR 비교" 서랍(번호·승인 값·지금 값, 바뀐 줄은 빨강과
  "바뀜"). 루트 `cluster.admin`에게만 "승인…"(노드 이름을 다시 침)·"다시 승인…"·"승인 거두기…". 모드가 off면 그 뜻과 설정 링크.
- **노드 목록**: "호스트 신뢰" 칩 열(모드가 off면 없음, 풍선에 까닭).
- **설정 › 일반 › 호스트 신뢰** 카드(위트니스 아닌 모든 노드가 `host-trust`를 알 때): 모드(끔·감사·강제 — 강제 경고), PCR 목록(서버와
  같은 검사). 강제로 바꿀 때 400 `untrusted_nodes`면 노드와 까닭을 보이고 "그래도 강제"를 묻는다. 보안 점검의 `host-trust` 칩이 이
  카드로 간다.
- **오류**: 강제로 걸러진 `no_node`에는 "노드 화면에서 승인하거나 까닭을 본다"를 덧붙인다. 경보 조건 `node_untrusted`·
  `node_trust_unapproved`의 까닭·고치는 법.
