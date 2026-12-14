<!-- 상태: 104-1~104-4 완료, main 합침·실험실 확인(2026-12-14) — 강화 VM 켜기는 Secure Boot 펌웨어 있는 노드에서 남음 -->
# Orbivisor 계획 104: 잠금 모드·보안 기준 점검·강화 VM

**Goal:** 클러스터 설정 하나로 모든 노드의 원격 셸(SSH·Cockpit)을 끄고(예외 사용자·로컬 비상 해제), 노드·VM·클러스터의
보안 설정을 점수와 고칠 것으로 보이고, `hardened` VM이 보안 장치 묶음을 요구하며 강화 노드에서만 돈다.

**설계:** `docs/superpowers/specs/2026-12-14-lockdown-baseline-design.md`. 로드맵: `2026-12-04-remaining-work.md` "보안 로드맵" 4번.

## 단계
순서: 104-1(잠금)과 104-3(강화 VM)은 서로 다른 곳이라 따로 짓고 합친다 → 104-2(사실 수집·점검 — 둘의 상태를 읽음) →
104-4(웹·CLI·안내서) → 실험실.
각 단계 끝에 `CARGO_INCREMENTAL=0 cargo build --workspace --tests --all-features`, clippy `--all-targets --all-features -D warnings`,
바뀐 크레이트 시험, 스키마가 바뀌면 data-format 줄(`cargo test -p orbivisord --bins data_format`이 알려 줌)과 terraform
`TestSchemasMatchTheServer`(`ORBIVISOR_OPENAPI`), 옛 이름 검사 `sh packaging/tests/name-test.sh`.

| 단계 | 내용 | 시험 |
|---|---|---|
| 104-1 | 타입 `LockdownSettings{mode,exception_users}`(`SettingsSpec.lockdown`)·`NodeLockdown`(`NodeStatus.lockdown`), 설정 검증(이름 꼴·16개·root 400, strict는 `confirm:"strict"` 400, 기능 `lockdown`을 모든 Linux 노드가 알리지 않으면 409), `orbivisord/src/lockdown.rs`(맞추기: systemctl·sshd 드롭인·`sshd -t`/`-T`·`lockdown.json` 처음 상태·되돌리기, 60초마다와 설정 바뀔 때 — `checks.rs` 루프에서), 하위 명령 `orbivisord lockdown release|resume`(표시 파일), 노드 상태 쓰기(바뀔 때만), 경보 `node-lockdown-overridden`, 기능 `lockdown` | 단위: 드롭인 글·유닛 표(모드×예외×Debian/Rocky 이름)·되돌리기(가짜 `systemctl`·`sshd` 셸 스크립트를 PATH에, 호출 기록 파일)·`sshd -t` 실패 시 드롭인 지움·release 표시; API: 409·400·감사; 경보 규칙 |
| 104-3 | `VmSpec.hardened`(거짓이면 안 씀), 기능 `hardened-vm`(모든 노드가 알릴 때만 참을 받음 409), API 검증 `hardened_requires`(uefi·secure_boot·tpm·encryption 빠진 목록, gpus 있으면 막음, 강화 VM에서 끄기 400), 배치기·HA·이주·DPM의 노드 자격 "강화 노드"(seccomp·user·error 없음·mcs_error 없음·core_scheduling on/no_smt — 103 KEK 거르기와 같은 자리, 까닭 `not_hardened`), 드라이버 강화 VM `mem-merge=off`(노드 KSM이 켜져 있어도) | API(FakeStorage): 400 목록·409·끄기 거절; 배치 단위(강화 노드만·no_node 까닭); cmdline 단위(mem-merge) |
| 104-2 | `NodeSecurity`(`NodeStatus.security` — selinux·apparmor·secure_boot·ssh_root_login·ssh_password_auth·cpu_vulnerable·time_synced·host_firewall; 5분마다·바뀔 때만, 시험용 sysfs 뿌리 `NetFs`처럼), 타입 `SecurityBaseline{score,items}`·`BaselineItem{check,target,result,weight,detail}`·항목 표(`orbivisor-types/src/baseline.rs`), `GET /security-baseline`(그때그때 셈, 보기 권한 거르기, 템플릿 빼기, unknown은 점수에서 빠짐) | 단위: 사실 읽기(가짜 sysfs·가짜 sshd/timedatectl/systemctl), 항목마다 pass/fail/unknown 표, 점수 셈; API: 권한 거르기(VM 못 보는 사용자) |
| 104-4 | 웹: `/security` 화면(점수 고리·노드/VM/클러스터 탭·칩·고칠 것·이동), 설정 "잠금 모드" 칸(예외 사용자·strict 확인), 노드 머리 잠금 칩, VM 만들기 "강화 VM" 스위치(칸 채우고 잠금)·VM 칩; CLI `security baseline [--failed]`·`settings lockdown`·`vm create/set --hardened`; `pnpm gen:api`; 안내서 `docs/guide/security.md`(잠금·비상 해제·strict 복구 모드·점검 항목·강화 VM), `docs/index.md` 목록 | vitest, CLI 단위 |
| 실험실 | svc02 먼저: `normal` + 예외 `admin`(admin SSH 됨·root·다른 사용자 거절·cockpit 꺼짐), release/resume, `off` 원상 복구(sshd 처음 상태), 기준 점검 점수, 강화 VM 만들기·이주(svc01↔02), strict는 svc02에서 콘솔 확인 없이 유닛 mask만 보고 곧바로 off | 기록을 이 파일에 |

## 완료 기준
- [x] 잠금 모드 normal·strict·off, 예외 사용자, 비상 해제·재개, 경보 — 104-1
- [x] 강화 VM 검증·강화 노드 배치·mem-merge=off — 104-3
- [x] 노드 보안 사실·기준 점검 API — 104-2
- [x] 웹·CLI·안내서, fmt·clippy·전체 Rust·웹 — 104-4
- [x] main 합침(357e96a6)·실험실 배포 — 실험실 단계(main CI는 합친 뒤 지켜봄)

## 주의(앞 계획에서 배운 것)
- 구조체 필드를 더한 뒤 `cargo build --workspace --tests --all-features`(시험의 구조체 리터럴).
- utoipa: `Resource<…>` 필드는 `#[schema(inline)]`.
- 프로세스 전역에 `Arc<Cluster>`를 쥐지 않는다(member 재시작 시험 — 103의 `ClusterVolumeKeys` 사고).
- 실험실은 SSH로 다룬다: 잠금 시험은 늘 예외 `admin`을 넣고, svc02 먼저, 끝나면 `off`.
- `web/tsconfig.tsbuildinfo`·`.dripper` 커밋 금지, `git commit -a` 금지. 디스크: `CARGO_INCREMENTAL=0`, 끝난 작업트리 지움.

## 실행 후 기록

### 104-1 (2026-12-14)
- 타입: `orbivisor-types/src/lockdown.rs` — `LockdownMode`·`LockdownSettings`(`SettingsSpec.lockdown`, off는 쓰지 않음)·
  `NodeLockdown{mode,ssh,cockpit,console,missing_users,overridden,error}`(`NodeStatus.lockdown`)·`check_exception_users`.
- API: `PATCH /settings`의 `lockdown: {mode, exception_users, confirm}`(값 전체로 바꿈). **strict 확인은 `lockdown` 객체 안의
  `confirm: "strict"`**(설정 바꾸기가 PUT이 아니라 PATCH 본문이고, 다른 확인(`acknowledge_memory_risk`)처럼 맨 위에 두면 다른 칸과
  섞여서 그 칸 옆에 둠 — 400 `confirmation_required`, strict를 보낼 때마다). 예외 사용자 오류는 400 `invalid_request`. 감사
  `settings lockdown mode=… except=[…]`. 선언형(매니페스트) 설정 칸에는 넣지 않음(strict 확인을 실을 자리가 없음 — `energy`처럼 빠짐).
- **설계와 다름 — 기능 `lockdown`은 이 빌드의 모든 노드가 알림(`FEATURES`)**: 설계는 "macOS·systemd 없는 노드는 알리지 않고 기능
  검사에서 뺀다"였으나, `SettingsSpec`이 `deny_unknown_fields`라 기능의 참뜻은 "설정을 풀 수 있음"이고, 옛 macOS 노드(`qemu-hvf`)를
  검사에서 빼면 그 노드가 설정을 못 푼다. 그래서 모든 노드가 알리고 409 `feature_unavailable`은 기능이 없는 모든 노드(위트니스 포함)로
  셈. 맞추기는 Linux 노드만(macOS는 `NodeStatus.lockdown` 없음 = 모름). systemd가 없는 Linux 노드는 off가 아니면 오류로 알림(경보).
- 노드: `orbivisord/src/lockdown.rs` `reconcile`(경로·명령은 `LockdownEnv` — etc·data_dir·systemctl·sshd·getent·
  `/run/systemd/system`). 처음 상태 `lockdown.json`(0600): SSH·Cockpit 유닛의 enabled/active, mask 안 된 getty 템플릿, 돌던 getty
  인스턴스. Debian은 `ssh.service`가 있으면 `ssh.*`, 아니면 `sshd.*`. 예외가 있으면 SSH 유닛을 처음 상태로 켜 두고 드롭인 → `sshd -t`
  (실패 시 지우고 오류) → 도는 `.service` reload → `sshd -T`로 `permitrootlogin no`·`allowusers` 확인. strict 콘솔은 템플릿
  `getty@`·`autovt@`·`serial-getty@`를 mask(`{etc}/systemd/system/<템플릿>` → `/dev/null`로 판단)하고 `stop getty@* …`.
  off·비상 해제는 기록대로 unmask·enable·start, 드롭인을 지웠으면 reload, 오류 없을 때 기록 지움. off이고 비상 해제·오류가 없으면
  상태 None.
- 검사 루프(`checks.rs` `LockdownWatch`): 회차(5초)마다 설정·비상 해제 표시를 보고 바뀌면 곧바로, 아니면 12회차(60초)마다 맞춤.
  맞추기는 따로 띄운 작업(검사 회차를 막지 않음), 결과는 `write_status`가 바뀔 때만 씀. 등록(`record_node`)은 `lockdown`을 지우지 않음.
  위트니스(Linux)는 등록 루프(60초)에서 `witness_pass` — 설정 바뀜이 60초까지 늦음.
- `orbivisord lockdown release|resume`: 설정 파일만 읽고(API·Raft 없음) 표시 파일 `{data_dir}/lockdown-release`·처음 상태 되돌리기.
- 경보 `node_lockdown_overridden`(기본 규칙 `default-node-lockdown-overridden`, warning, 곧바로, 기능 `lockdown`): 리더가 설정 모드가
  off가 아니고 온라인 노드의 `overridden`·`error`로 평가. orbivisorctl 조건 목록에 더함. 웹(규칙 트리·실패 글)은 104-4.
- data-format 줄 하나. terraform: 설정은 리소스 종류가 아님(`TestSchemasMatchTheServer` 그대로 통과). 웹 API 타입은 다시 만들지 않음.

### 104-3 (2026-12-14)
- `VmSpec.hardened`(거짓이면 안 씀)과 빠진 칸 표 `VmSpec::hardened_missing()`(늘 `firmware`·`secure_boot`·`tpm`·`encryption`·`gpus`
  순서 — 104-2 기준 점검·웹·CLI가 같은 표를 쓸 수 있다). `QemuIsolation::hardened()`가 강화 노드 판정.
- API: `prepare`에서 `hardened`면 기능 `hardened-vm`(409, 검증보다 먼저) → 저장된 `encryption`을 둔 뒤 400 `hardened_requires`
  (`details.missing`에 고칠 칸 모두). 같은 검사라 강화 VM에서 칸을 끄는 바꾸기도 400이고 `POST /vm-checks`도 같은 문제를 낸다.
  `POST /vms/{key}/decrypt`도 강화 VM이면 400 `hardened_requires`(`missing: ["encryption"]`).
- 배치: 103 KEK 거르기 자리(`base_fits` — 스케줄러·HA·이주·DPM·균형 조정기가 모두 지남)에 `not_hardened` 까닭. KEK 검사보다
  앞에 둔다(노드의 고정 성질이라 먼저 보이는 것이 맞고, 시험 노드에는 KEK가 없다). 더해 103에 없던 두 곳: 고정 노드로 켜기
  (`starts_on` — 강화 노드가 아니면 다른 노드를 고름)와 켜진 채 노드를 준 만들기·바꾸기(409 `no_node`, 이미 그 노드에서 도는
  VM은 막지 않음).
- 드라이버: `VmRuntimeSpec.hardened`(거짓이면 안 씀, `resolve`가 스펙에서 채움) → 명령줄 `mem-merge=off`. 메모리 합치기는 장치가
  아니라 `apply_hardware`(이주 대상)로 덮지 않는다.
- 섞인 판 시험(`upgrade.rs`): 새 노드가 강화 VM 만들기를 409 `cluster_upgrading`으로 거절.
- 남은 것(104-4): `POST /vm-checks`는 계획 103부터 `encryption: {}` 요청을 받지 않는다("encryption can be asked for only when
  creating…") — 웹 "강화 VM" 스위치가 미리 확인을 쓰려면 미리 확인에서 요청 꼴을 받게 해야 한다.

### 104-2 (2026-12-14)
- 타입: `NodeStatus.security: Option<NodeSecurity>`(`orbivisor-types/src/node.rs` — `selinux`(`SelinuxMode`)·`apparmor`·
  `secure_boot`·`ssh_root_login`·`ssh_password_auth`·`cpu_vulnerable`·`time_synced`·`host_firewall`, 칸마다 None=모름).
  `orbivisor-types/src/baseline.rs`: `SecurityBaseline{score,items}`·`BaselineItem{check,target{kind,name},result,weight,detail}`,
  항목 표 `CHECKS`(21개, 설계 §4.2 그대로 — id·대상·무게·`warn`), 순수 함수 `evaluate(&BaselineInput)`·`score`.
- 노드: `orbivisord/src/security.rs` `collect(&SecurityEnv)`(sysfs 뿌리는 검사기 `NetFs.sys`, `sshd`·`systemctl`은
  `LockdownEnv`의 것, `timedatectl`). **sshd가 설치되지 않았으면(`PATH`에 없음) `sshd -T`를 부르지 않고 두 SSH 칸을 거짓**
  (원격 로그인이 없음 → 점검 통과; 설계의 "sshd 없음이면 통과"를 사실 쪽에서 담음). 설치됐는데 `-T`가 실패하면 None.
  `permitrootlogin`이 `no`가 아니면(`prohibit-password` 포함) root 로그인 참, 비밀번호는 `passwordauthentication yes`만 본다.
  SELinux 파일이 없으면 `disabled`, AppArmor 파일이 없으면 거짓, `/sys/firmware/efi`가 없으면 Secure Boot 거짓, 취약점
  디렉터리가 없으면 None. 방화벽은 `systemctl is-active firewalld nftables`의 줄 하나라도 `active`.
- 검사 루프(`checks.rs` `SecurityWatch`): 첫 회차와 60회차(5분)마다 따로 띄운 작업으로 읽고 `write_status`가 바뀔 때만 쓴다.
  Linux 노드만(`member.rs` — 잠금 env와 함께). 등록(`record_node`)은 `security`를 지우지 않는다. **위트니스는 모으지 않는다**
  (검사 루프가 없음 — 위트니스의 사실 항목은 unknown, SSH 항목은 잠금이 SSH를 끄면 통과).
- 판단(설계 §4.2 + 지시): SSH 두 항목은 노드 잠금 상태 `ssh: off`면 통과, `ssh-root-login`은 `restricted`(드롭인을 `sshd -T`로
  확인함)도 통과. `node-lockdown`: `error`면 실패, `overridden`은 설정이 off가 아닐 때만 실패, 상태가 없으면 설정 off면 통과·아니면
  unknown. `selinux`: enforcing 또는 AppArmor면 통과, 둘 다 알고 둘 다 아니면 실패. `qemu-mcs`: SELinux가 enforcing이 아니면 통과.
  `updates`: `updates` 없음·확인 전(`checked_at` 없음)·확인 오류면 unknown. `default-key-provider`: `disk-encryption`을 모르는 노드가
  있으면 unknown. `vm-secure-boot`: UEFI+SB면 통과, 아니면 VM의 노드(`status.node` → `spec.node`, 없으면 모든 노드)에 SB 펌웨어가
  없을 때 unknown. 점수 = round(통과 ÷ 센 무게 × 100), `warn`은 센 무게에 들고 통과는 아님, 센 것이 없으면 100.
- API `GET /security-baseline`(`security_baseline.rs`, 경로표 `List`, 태그 settings): 클러스터·노드 항목은 루트 `cluster.read`
  (`authz.allows`), VM 항목은 `resources::visible`로 볼 수 있는 VM만, 템플릿 뺌. 기능 게이트 없음(읽기만, 옛 노드는 unknown).
  클러스터 대상 이름은 `cluster`. 순서: 클러스터 → 노드 이름 순 → VM 이름 순, 대상 안은 표 순서.
- 시험: 사실 읽기 3(가짜 sysfs·셸 스크립트, sshd 없으면 부르지 않음), 검사 루프 1(5분·바뀔 때만), 표·항목별 fail/warn·unknown·
  엮인 규칙·클러스터·VM·점수 반올림(types 8), API 통합 1(관리자/폴더 operator/권한 없음 — VM 거르기·템플릿 빼기·노드 사실 반영).
- data-format 줄 하나. terraform: 노드 상태는 매니페스트 종류가 아님(그대로). 웹 API 타입은 104-4에서 다시 만든다.

### 104-4 (2026-12-14)
- 서버: `POST /vm-checks`가 암호화 요청(`{}`·`{provider}`)을 받는다 — `prepare`는 미리 확인(`Planned.preview`)이면 요청 꼴을 그대로
  두고(키를 만들지 않음), 미리 확인이 만들기처럼 기능 `disk-encryption`과 공급자(`encryption::provider`)를 본다(자리 `spec`).
  API 시험 `hardened.rs` `vm_check_accepts_an_encryption_request`(강화 VM 본문이 문제 없이 통과·없는 공급자는 문제).
- 웹(`pnpm gen:api`): `/security`(`security/SecurityPage` — 늦게 받는 조각, 문구 `securityBaseline.*`): 점수 고리·결과 수·탭
  노드/VM/클러스터(괄호는 문제 있는 대상 수)·"문제만"·항목 칩(실패·경고는 눌러 찾은 것·고치는 법·이동: 잠금 모드
  `/settings#card-lockdown`·2단계 인증·키 공급자·`/vms/<이름>/edit?section=security`·VM 암호화 대화상자·노드 화면). **설계와 다름 —
  주소 `/security`는 설정 틀(`SettingsLayout`) 안 화면**이고 메뉴 표는 설정 묶음의 한 화면(`kind: settings`), 목차는 보안 묶음의
  "보안 점검"(새 사이드바 항목 없음). 설정 › 일반의 "잠금 모드" 카드(`settings/LockdownSection` — 모든 노드가 `lockdown`을 알 때,
  저장 막대, 엄격은 고를 때 확인 대화상자·보낼 때마다 `confirm: "strict"`, 예외 사용자는 서버와 같은 검사·겹침은 하나로, 비상
  해제·rescue.target 경고, 노드마다 SSH·Cockpit·콘솔·없는 사용자·풀림·오류). 노드 머리 잠금 칩(`LockdownChip`). VM 만들기 머리
  줄 "강화 VM" 스위치(`vmBuilder/HardenedSwitch` — 빈 VM 바탕·모든 노드가 `hardened-vm`을 알 때, 켜면 `HARDENED_FIELDS` + 암호화 칸,
  암호화 칸 체크·펌웨어 칸·TPM·Secure Boot를 잠금), 미리 확인 문제 `hardened_requires`는 번역 + 서버 설명. VM 목록·머리 칩 "강화".
  경보 조건 `node_lockdown_overridden`(규칙 트리 대상 노드, 실패 글). 오류 문구 `hardened_requires`·`confirmation_required`·
  `feature_unavailable`.
- **더한 것 — VM 고치기 폼이 `hardened`를 들고 다닌다**(`VmFormValues.hardened`, `toSpec`·`fromVm`): 없으면 웹에서 강화 VM을 고칠
  때마다 `hardened`가 빠져 조용히 강화가 풀렸다. 고치기 › 보안에 "강화 VM" 스위치(암호화 VM만 — 아니면 까닭, 켜면 TPM·Secure
  Boot·UEFI를 켜고 잠금) — 점검 `vm-hardened`·`vm-secure-boot`·`vm-tpm`의 이동 곳.
- CLI: `security baseline [--failed]`(`security.rs` — 점수 줄과 TARGET·CHECK·RESULT·WEIGHT·DETAIL 표, `-o json`은 답 그대로),
  `settings lockdown <off|normal|strict> [--except u1,u2] [--yes-strict]`(strict는 `--yes-strict` 없으면 거절, 비상 해제 안내),
  `--hardened[=true|false]`(`FirmwareArgs` — `vm create`·`vm set` 함께: 켜면 주지 않은 TPM·Secure Boot를 켜고 암호화 요청이 없으면
  `{}`를 얹음, 있는 VM의 수정은 서버가 암호화를 두므로 평문 VM은 400 `hardened_requires`). 웹의 CLI 미리 보기도 `--hardened`.
- 안내서 `docs/guide/security.md`(잠금 모드·예외 사용자·비상 해제·strict 복구 모드·점검 항목 표와 고치는 법·강화 VM·CLI/API·웹),
  `docs/index.md`의 상태 줄·설계·계획 목록. README는 그대로.

### 실험실 (2026-12-14, svc01·svc02 Rocky 10 aarch64, 357e96a6 + 3d47f70f 전 빌드)
- 노드 보안 사실: 두 노드 모두 selinux enforcing·firewall·time_synced 참, secure_boot 거짓, `cpu_vulnerable: [spec_store_bypass]`,
  Rocky 기본 `PermitRootLogin prohibit-password`는 root 로그인 허용으로 셈. 잠금 전 점수 60(39항목: 통과 19·실패 8·경고 8·모름 4).
- `normal` + 예외 `admin`: 두 노드 `ssh: restricted`, 드롭인 `AllowUsers admin`·`PermitRootLogin no`, `sshd -T` 확인. admin SSH
  그대로, 시험 사용자 `lktest`(같은 키)는 "not listed in AllowUsers"로 거절. Cockpit은 없음(`absent`).
- svc02 `orbivisord lockdown release`: 드롭인 지움·`permitrootlogin without-password`로 돌아감, 상태 `overridden: true`.
  **찾은 버그**: 경보 `default-node-lockdown-overridden` 규칙이 깔리지 않았다 — 기본 규칙 설치가 끝 판정(`done`)에
  `disk-encryption`·`lockdown`을 넣지 않아, 노드를 차례로 올리는 동안(옛 노드가 `lockdown`을 모름) 리더가 "다 깔았다"며 멈췄다.
  3d47f70f에서 고침(시험 `lockdown_default_waits_for_the_last_node` — 고치기 전 실패 확인). `resume` 뒤 다시 `restricted`.
- `strict`: `confirm` 없으면 400 `confirmation_required`, 있으면 `console: off`, getty@·serial-getty@·autovt@ 모두 masked. 점수 74.
- `off`: 두 노드 상태 None, sshd enabled·active, getty@tty1 enabled·active, serial-getty 처음대로(disabled·active), 드롭인 없음.
- 강화 VM: 빠진 칸 400 `hardened_requires` `missing: [firmware, secure_boot, tpm, encryption]`, 다 채우면(암호화 raw 볼륨 on
  `labsan`) 만들기 됨, `tpm` 끄기 400 `missing: [tpm]`. 켜기는 `no_node` — 실험실 노드에 Secure Boot 펌웨어가 없음(aarch64 Rocky는
  `qemuvars` 방식뿐이라 펌웨어 감지가 잡지 않음). 두 노드는 강화 노드(seccomp·`orbivisor-qemu`·mcs·`no_smt`)라 `not_hardened`는
  나오지 않음. mem-merge=off는 단위 시험으로만. 뒷정리: hv1·hv-root 지움, 잠금 off, lktest 지움.

- 3d47f70f 다시 배포 뒤: `default-node-lockdown-overridden` 규칙이 깔림. normal → svc02 release → 경보 firing(svc02) → resume →
  off 뒤 경보 사라짐(resume 직후 45초에는 아직 firing — 경보 평가 주기). 잠금 off로 끝냄.
