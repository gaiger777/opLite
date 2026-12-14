<!-- 상태: 계획(2026-12-14) -->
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
- [ ] 잠금 모드 normal·strict·off, 예외 사용자, 비상 해제·재개, 경보 — 104-1
- [ ] 강화 VM 검증·강화 노드 배치·mem-merge=off — 104-3
- [ ] 노드 보안 사실·기준 점검 API — 104-2
- [ ] 웹·CLI·안내서, fmt·clippy·전체 Rust·웹·main CI·실험실 배포 — 104-4

## 주의(앞 계획에서 배운 것)
- 구조체 필드를 더한 뒤 `cargo build --workspace --tests --all-features`(시험의 구조체 리터럴).
- utoipa: `Resource<…>` 필드는 `#[schema(inline)]`.
- 프로세스 전역에 `Arc<Cluster>`를 쥐지 않는다(member 재시작 시험 — 103의 `ClusterVolumeKeys` 사고).
- 실험실은 SSH로 다룬다: 잠금 시험은 늘 예외 `admin`을 넣고, svc02 먼저, 끝나면 `off`.
- `web/tsconfig.tsbuildinfo`·`.dripper` 커밋 금지, `git commit -a` 금지. 디스크: `CARGO_INCREMENTAL=0`, 끝난 작업트리 지움.

## 실행 후 기록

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
