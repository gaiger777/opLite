<!-- 상태: 구현·main 합침(96-8은 2026-12-24) -->
# Orbivisor 계획 96: 게스트 도구 — 에이전트 자동 설치와 Orbivisor 게스트 에이전트 구현 계획

**Goal:** VM을 만들 때 게스트 에이전트를 운영체제별로 자동으로 깔고(A — 배포판 qemu-guest-agent 또는 도구 CD의 에이전트, 망이 끊겨도),
qemu-ga 규약을 그대로 말하면서 지표·앱 일관 훅·앱 건강을 더한 Rust 게스트 에이전트 `orbivisor-agent`(B — Linux·Windows·FreeBSD)를 낸다.

**설계:** `docs/superpowers/specs/2026-12-10-guest-tools-design.md`(§3 타입, §4 A, §5 B, §6 드라이버, §10 주인 물음).

**선행 계획:** 59(게스트 에이전트), 69(파일 복원 도우미 VM·정적 musl 에이전트), 이미지 라이브러리·템플릿.

## 범위
설계 §1 표. 자동 업데이트·지표 RRD·Windows 무인 설치·Windows 오프라인 넣기·macOS 게스트·virtio-win 재배포는 제외.

## 단계 (가지 `feat/plan96-guest-tools`)
| 단계 | 내용 | 파일 | 시험 | 완료 기준 |
|---|---|---|---|---|
| 96-1 | **조사**. cloudbase-init NoCloud vendor-data 지원 판, qemu-ga 9.x 답 고정물(명령마다 JSON — `linux-kvm` 탐침에서 실제 qemu-ga로 뜸), Windows vioser 포트 경로·VSS 요청자 최소 호출, FreeBSD vtcon 경로, 배포판별 꾸러미 이름(qemu-guest-agent: Debian·Ubuntu·RHEL·SUSE·Alpine·Arch·FreeBSD `qemu-guest-agent`) | 설계 §4.6·§5 고침, `crates/orbivisor-agent/tests/fixtures/qga-9/*.json` | — | 확인 못한 것은 설계에 적고 길을 정함 |
| 96-2 | **타입·기능**. `GuestAgentSpec.kind`·`install`, `VmStatus.guest_tools`, `NodeStatus.guest_tools`(판·SHA-256), 기능 `guest-tools`(점검표 전부), API 검사·섞인 판 409, `data-format.txt` | `orbivisor-types/src/{vm,node}.rs`, `orbivisord/src/data-format.txt`, `orbivisor-api/src/vms.rs`, node·bootstrap·upgrade 시험 목록 | 직렬화(기본값이면 옛 바이트), 섞인 판 | 옛 VM·노드 JSON 그대로 |
| 96-3 | **도구 ISO·꾸러미**. `packaging/guest-tools/{build.sh,install.sh,install.ps1,freebsd-install.sh,units/*}`, 재현 가능 xorriso, Ed25519 서명(CI 비밀 없으면 시험 키), deb·rpm `orbivisor-guest-tools`, CI `package` 잡이 설치해 봄 | `packaging/guest-tools/*`, `packaging/deb/*`, `.github/workflows/ci.yml` | `install.sh`를 컨테이너(debian·rocky·alpine)에서 가짜 CD로 — 망 있음/없음 | ISO 두 번 만들면 바이트 같음 |
| 96-4 | **A: 노드·작업자**. 노드가 도구 ISO를 찾아 알림, vendor-data multipart 합치기(`cloud_init::render`), 런타임 `tools_iso`·cmdline 자리, 상태 전이·20분 시간 초과·사건 `guest_tools_failed`, 처음 답하면 매체 빼기, 마이그레이션 `guest_tools_missing` | `orbivisor-types/src/cloud_init.rs`, `orbivisor-qemu/src/cmdline.rs`, `orbivisor-reconciler/src/worker.rs`, `orbivisor-driver/src/qemu.rs`, `orbivisord/src/*` | 단위(multipart·cmdline·전이), reconciler 시험(가짜 에이전트 답 → done, 답 없음 → failed) | 옛 VM cmdline 그대로 |
| 96-5 | **B: 에이전트 Linux**. 크레이트 `orbivisor-agent`: 포트 열기(둘째 → 첫째 포트), qemu-ga 호환 명령 전부, FIFREEZE, 정책 파일, 확장 `orbivisor-hello`·`-metrics`·`-hooks`·`-health`·`-update`(서명 확인), 정적 musl(C 없음 — CI 확인) | `crates/orbivisor-agent/*`, `Cargo.toml`, `.github/workflows/ci.yml` | 고정물과 답 모양 같음(소켓쌍), 정책·상한·훅 시간 초과, FIFREEZE는 탐침(root, 루프 장치) | x86_64·aarch64 musl 빌드 |
| 96-6 | **B: 드라이버**. 둘째 포트·에이전트 고르기(`orbivisor-hello`), `GuestInfo.agent`·`metrics`, Prometheus 게스트 지표, 얼리기 때 훅 결과 경고, HA `guest_watch` 모드 `app` | `orbivisor-qemu/src/qga.rs`, `orbivisor-driver/src/qemu/agent.rs`, `orbivisor-types/src/guest.rs`, `orbivisor-api/src/prometheus.rs`, HA 감시 | 가짜 에이전트 둘(qemu-ga만·orbivisor) 고르기, Prometheus 고정물 | qemu-ga만 있는 VM 동작 그대로 |
| 96-7 | **B: Windows·FreeBSD**. Windows 서비스·VSS 요청자·`NetUserSetInfo`·MSI(cargo-wix), FreeBSD 빌드·rc.d. CI `windows-latest` 빌드·단위, FreeBSD는 교차 빌드(`x86_64-unknown-freebsd`) | `crates/orbivisor-agent/src/{windows,freebsd}.rs`, `packaging/guest-tools/wix/*` | Windows 러너 단위, FreeBSD 교차 빌드 | MSI가 ISO에 듦 |
| 96-8 | **cloud-init 없는 이미지**. 도우미 VM 에이전트 `inject`(허용 경로 고정·크기 상한), `template convert --guest-tools`·이미지 "받기 → 템플릿" `--guest-tools` | `crates/orbivisor-restore/*`, `orbivisor-api/src/{images,templates}.rs`, CLI | 도우미 규약 단위, 탐침에서 넣은 템플릿 첫 부팅 답함 | ext4·xfs·btrfs |
| 96-9 | **API·CLI·선언형·Terraform·웹**. `POST /vms/{key}/guest/tools`, `GET /guest-tools`, CLI 명령, 선언형·Terraform 칸(문서 다시 만들기), 작성기 칸·게스트 탭(종류·판·상태·지표·손으로 깔기 안내), ko/en, `schema.d.ts` | `orbivisor-api/src/*`, `orbivisorctl/src/*`, `terraform/*`, `web/src/*` | API 시험(FakeStorage), vitest, web-it e2e(가짜 에이전트) | 첫 화면 묶음 예산 안 |
| 96-10 | **e2e·문서**. `linux-kvm` 탐침 e2e(Ubuntu·Rocky·Alpine, 망 끊김 auto → orbivisor, 훅 든 스냅샷, 넣은 템플릿), 안내서 `docs/guide/vms.md` 게스트 에이전트 절 고침·새 `docs/guide/guest-tools.md`(운영체제 표·손으로 깔기·정책 파일·훅·문제 풀기), 용어집·index | `crates/orbivisord/tests/guest_tools.rs`(기능 `guest-tools-it`), `docs/*` | 탐침 통과 | 실험실 손 확인 목록(Windows·FreeBSD) |

## 완료 기준 (계획 96)
- [ ] `install: false`·`kind: auto`(옛 기본)인 VM의 JSON·QEMU 인자가 계획 96 전과 같음 — 96-2·96-4
- [ ] Ubuntu·Rocky·Alpine 클라우드 이미지 VM이 `install: true`로 만들면 첫 부팅에 에이전트가 답하고 `guest_tools.state = done` — 96-4·96-10
- [ ] 망이 끊긴 VM도 `auto`면 `orbivisor-agent`가 깔려 답함 — 96-3·96-5·96-10
- [ ] `orbivisor-agent`가 qemu-ga 호환 명령으로 지금 기능(정보·얼리기·끄기·비밀번호·파일 복원)을 모두 돌림 — 96-5·96-6
- [ ] 확장 지표·훅·건강이 보이고 쓰임 — 96-6·96-9
- [ ] Windows x64·ARM64 MSI와 FreeBSD 바이너리가 도구 ISO에 듦(실기는 실험실) — 96-7
- [x] cloud-init 없는 Linux 템플릿에 넣은 에이전트가 첫 부팅에 답함 — [96-8](2026-12-24-plan96-8-inject.md)
- [ ] fmt·clippy·전체 Rust·웹 tsc·lint·vitest·svc01 일반 시험·탐침 `linux-kvm`·main CI

## 알고 받아들인 제한
- Windows·FreeBSD 게스트 e2e는 CI에 없음(실험실 손 확인). Windows 서명 인증서가 없으면 서명 없는 MSI.
- 사용자가 vendor-data를 끄면 자동 설치가 돌지 않음(실패로 알리고 손으로 깔기 안내).
- 도구 ISO 판 = Orbivisor 판: 판이 섞인 클러스터에서 도구 CD를 단 VM은 같은 판 노드로만 옮김.

## 주인 물음 (설계 §10 — 권고안으로 진행)
1. 기본 종류 `auto` 2. 자동 설치 기본: 작성기 켬·API 끔 3. virtio-win 넣지 않음(카탈로그로 받기) 4. Windows·FreeBSD e2e는 실험실 손 확인
5. 시간 초과 20분 상수 6. 오프라인 넣기는 계획 69 도우미 VM 7. 릴리스 서명 키는 Actions 비밀 8. Windows 서명은 인증서 생길 때 9. 둘 다 깔리면 orbivisor 먼저

## 실행 후 기록
### 96-1~96-6·96-9(일부)·96-10(안내서) (2026-12-10, 가지 `feat/plan96-guest-tools`)
- **한 것**: 96-2 타입·기능 `guest-tools`(섞인 판 409)·포트 `io.orbivisor.agent.0`(하드웨어 기록 `agent_port`·보류·명령줄, 소켓 `oga.sock`)·CLI
  `--guest-agent-install/--guest-agent-kind`. 96-3 도구 ISO(`packaging/guest-tools` — Linux·FreeBSD·Windows 설치 스크립트, 재현 빌드, 가짜 apt·systemctl
  시험, CI `shell`), 꾸러미 `orbivisor-guest-tools`·`build-agents.sh`·CI `package`. 96-4 켤 때 도구 CD `tools-dev`(하드웨어 `tools_cd`, q35 SATA 자리 검사)·씨앗
  설치 부분·상태 `installing→done/failed`(20분, ISO 없음)·매체 빼기·노드 ISO 찾기(`[guest_tools] dir`, `NodeStatus.guest_tools`)·설치 중 마이그레이션 409·
  API 다시 깔기·`GET /guest-tools`·CLI `vm guest reinstall`·`vm get` 줄. 96-5 에이전트 크레이트(하위 작업 — qemu-ga 규약·확장 명령·정책·musl). 96-6 드라이버의
  포트 고르기(Orbivisor 포트에 먼저 묻고 5분마다 다시)·`GuestInfo.agent_kind`·`metrics`. 96-9 웹 VM 폼 자동 설치·종류, 게스트 탭 설치 상태·다시 깔기·
  지표, Prometheus `orbivisor_vm_guest_*`. 96-10 안내서 `docs/guide/guest-tools.md`.
- **설계와 다른 점**: ① 96-1 조사 — cloudbase-init은 NoCloud vendor-data를 읽지 않음 → Windows는 user-data를 multipart로 감쌈(`#ps1_sysnative`,
  `text/x-shellscript`, 파일 이름 `.ps1`). ② Linux는 vendor-data cloud-config `runcmd` 대신 **셸 스크립트 부분**(사용자 user-data의 `runcmd`가 vendor의
  같은 키를 덮으므로). ③ RHEL `/etc/sysconfig/qemu-ga`는 고치지 않음(게스트 정책을 몰래 넓히지 않음). ④ 마이그레이션은 받는 쪽 ISO 판 확인 대신 **설치 중
  409 `vm_busy`**(받는 쪽은 빈 도구 드라이브). ⑤ 에이전트 요청 줄 상한 2 MiB(파일 복원 1 MiB 조각의 base64), 서명 공개 키는 빌드 때 `ORBIVISOR_TOOLS_PUBKEY`.
  ⑥ 게스트 지표는 `GuestInfo`가 `Eq`라 정수(반올림 %·부하×100). ⑦ 작성기의 "cloud-init 이미지면 자동 설치 기본 켬"은 아직(폼 기본 끔).
- **남은 것**: 탐침 `linux-kvm` e2e(실제 qemu-ga·에이전트·FIFREEZE),
  HA `guest_watch` 모드 `app`(설계 §5.3), 작성기 기본값, svc01 일반 시험·main 합치기.

### 96-7 (2026-12-10, 가지 `feat/plan96-win` → 합침 93942180)
- **한 것**: 에이전트 Windows 포트(서비스 `OrbivisorAgent`, `\\.\Global\io.orbivisor.agent.0` → qemu-ga 포트, 정보·종료·비밀번호·지표·훅 `.ps1`,
  `%ProgramData%\Orbivisor`), FreeBSD 포트(`/dev/vtcon`, `getmntinfo`·`sysctl`, `pw usermod`), 공통 Unix 코드 `sys/unix.rs`. WiX 5 MSI
  (`packaging/guest-tools/wix/orbivisor-agent.wxs` — 자동 시작·실패 시 5초 뒤 재시작, 정책 파일은 없을 때만, 폴더 권한 SYSTEM·Administrators).
  CI `guest-agent-windows`(clippy·테스트·x64/arm64 릴리스·MSI 둘·x64 설치/제거 시험), `check`에 FreeBSD clippy·C 의존 검사.
- **설계와 다른 점**: ⑧ Windows **VSS 얼리기 안 함** — 요청자만으로는 쓰기를 붙잡을 수 없다(qemu-ga는 자체 VSS 공급자 DLL). 얼리기는 앞 훅·볼륨
  `FlushFileBuffers` 뒤 오류로 답하고 호스트는 충돌 일관 스냅숏으로 이어간다. 앱 일관이 필요하면 virtio-win qemu-ga. ⑨ FreeBSD 얼리기는 지원 안 함.
- **남은 것(96-7)**: MSI를 도구 ISO에 넣기(꾸러미 잡), FreeBSD 바이너리(시스루트 필요 — 지금은 check만), Authenticode 서명, Windows 서비스 로그 파일,
  실기(Windows vioser·FreeBSD vtcon) 실험실 시험, 호스트 파일 복원이 FreeBSD에 `mv -T`를 보냄(FreeBSD `mv`에 없음).

### 확인과 합치기 (2026-12-10)
- svc01 일반 시험(c4836d13): 3820 통과, 실패 = 데이터 형식 지문(c9f22724에서 적음 — GuestInfo.agent_kind·metrics, 같은 번호).
  `orbivisor-api` 시험은 svc01 메모리(7 GB)에서 컴파일이 죽어 `-j 1`로 다시(ed38356f 전): 실패 1 = 감사 줄 경합
  `config_history`(계획 96과 무관, ed38356f에서 고침).
- 탐침: upgrade·shell(설치 스크립트 shellcheck 고침 67d90361)·package·file-restore 통과, `guest-agent-windows`(Windows 체크아웃이
  `:` 든 드라이버 고정물에서 실패 → `core.protectNTFS` 끄고 그 폴더를 빼고 받음 eb9d742f, 시험의 Windows 경로 JSON 9af51e6a)
  통과 — clippy·시험·x64/arm64 릴리스·MSI 둘·x64 설치/제거, `linux-kvm`·`web`(빌더 칸·감사 경로 이름 c8c49242) 통과.

