# 계획 114 — 운영 품질: 지원 정책·하드웨어 호환 목록·설치 ISO 응답 파일·CC/CSAP 준비 자료 (구현 계획)

로드맵 6번(2026-12-16 승인): "Proxmox·VMware보다 나은 것"의 남은 차이는 기능이 아니라 **증거와 운영 신뢰**다. 이 계획은 운영자가 도입
전에 묻는 넷 — 얼마나 오래 고쳐 주나, 우리 하드웨어에서 되나, 서버 여러 대에 어떻게 까나, 인증은 — 에 코드가 실제로 하는 일을 바탕으로
답하고, 답하다 드러난 빈 곳 가운데 작은 것은 메운다. 브랜치 `feat/plan114-ops-quality`.

## 결정

- **정책은 1.0부터 지킬 것으로 쓴다.** 지금은 `0.1.0`이고 릴리스 태그가 없다. 기간을 지금 약속하면 거짓이 되므로 "지금 상태" 표를 따로
  둔다. 판 번호 규칙(수 판은 기능 이름·데이터 형식을 바꾸지 않음)은 지금 코드의 두 장치(`FEATURES`, `DATA_FORMAT`)에 맞춰 정했다.
- **판 건너뛰기는 "시험한 짝만"으로 정한다.** PR마다 도는 `upgrade` 작업은 직전 커밋만 보므로, 건너뛰기를 약속하려면 따로 시험한다.
  CI에 손 실행 입력(`upgrade_from`)을 두고, 이번에 한 번 크게 건너뛰어 본다(계획 100 → 지금).
- **HCL은 `docs/hcl.md`로 따로 둔다.** `docs/guide/hardware.md`는 하드웨어 **감시** 기능 안내라 성격이 달라, 거기에는 링크만 더했다.
  "시험함·기대함·미시험" 세 단계로 적고, 실제 서버로 확인한 것이 없다는 것을 맨 위에 쓴다.
- **ISO의 가장 작은 빈 곳은 운영자 응답 파일**이다(아래 감사). 처음 노드 만들기·합류를 설치에 넣는 일은 비밀(관리자 비밀번호·합류 토큰)을
  ISO에 담게 되어 따로 설계가 필요하다 — 이번에는 문서로 남긴다.
- **인증 문서는 "준비 자료"로만.** 인증을 받았다고 읽힐 문장을 쓰지 않는다. CC는 제품, CSAP는 서비스 사업자를 본다는 차이를 먼저 적는다.

## 114-1 지원·릴리스 정책 — `docs/support-policy.md`

- 지금 상태(0.1.0, 태그 없음, 꾸러미·저장소·CI), 판 번호, 기능 판·LTS와 기간, 채널(`testing`·`stable`·`enterprise`)과 보안 수정은 채널과
  상관없이, 업그레이드 경로 표와 코드가 지키는 규칙(섞인 판 409, `version_too_old`, 데이터 형식 되돌리기 막기, 클러스터 업그레이드 조율),
  CVE 처리(보고 창구, 처리 목표, 조율된 공개, 의존성·배포판 꾸러미), 지원하는 설치 방식, 라이선스와의 관계, 아직 없는 것.

## 114-2 판 건너뛰기 확인

- `.github/workflows/ci.yml`: `workflow_dispatch` 입력 `upgrade_from`(태그·커밋). 주면 `upgrade` 작업의 앞 판이 그것이다(없는 판이면 실패 —
  조용히 직전 커밋으로 바꾸지 않는다). 입력 글은 `${{ }}`로 셸에 끼우지 않고 환경 변수로만 읽는다.
- 손으로: `c29ed812`(계획 100 병합) orbivisord를 빌드해 `ORBIVISOR_UPGRADE_FROM`으로 지금 판까지 올리는 `upgrade-it` 시험.
- 찾은 빈 곳을 고친다(아래 결과 — 섞인 판 단언 둘).

## 114-3 하드웨어 호환 목록 — `docs/hcl.md`

- 확인 환경 셋(실험실 Rocky 10 aarch64 TCG, CI x86_64 중첩 KVM, 개발 Mac), 최소·권장 사양(숫자의 근거를 함께), CPU·가속, 펌웨어·신뢰,
  스토리지, 네트워크, BMC·펜싱·전원(IPMI·Redfish·PDU), GPU(모델 표는 GPU 안내로), 운영체제, 실기로 채울 차례.

## 114-4 설치 ISO 감사와 응답 파일

**감사**(계획 31·57·105의 ISO, `packaging/iso/`):

| 운영자가 필요한 것 | 지금 | 판단 |
|---|---|---|
| 화면으로 설치(네트워크·디스크·호스트 이름·root 비밀번호) | 됨 — Debian 설치기가 묻는다 | 충분 |
| 디스크·네트워크 고르기 | 설치기 화면(디스크가 여럿이면 GRUB 디스크도) | 충분 |
| **사람 없이 여러 대 설치(응답 파일)** | CI 전용 `--unattended`뿐 — 평문 시험 비밀번호·고정 디스크 `/dev/vda`·첫 부팅 `cluster init` | **빈 곳 — 이번에 메움** |
| 처음 노드 만들기 / 합류를 설치에 | 없음 — 설치 뒤 콘솔에서 `cluster init`·`join`(콘솔 안내문이 알려 줌) | 빈 곳 — 비밀(관리자 비밀번호 한 번 보이기, 1시간짜리 합류 토큰)을 ISO에 담지 않게 설계가 필요. 문서로 남김 |
| 오프라인 설치 | 없음 — 미러 필요 | 빈 곳(꾸러미 전부를 담은 ISO). 문서에 이미 있음 |
| arm64 ISO·꾸러미 | 없음 | 빈 곳. 실험실(aarch64)은 소스 빌드 |
| ZFS·mdraid 루트 | 없음 — LVM 하나 | 빈 곳 |
| 파일 복원 도우미 이미지 | ISO에 없음(설치 뒤 `apt install orbivisor-restore-image`) | 작은 빈 곳 |
| 설치한 시스템의 시계 맞춤 | Debian 기본에 맡김 | 문서에 적음(보안 기준 점검 `time-sync`) |
| Secure Boot | 설치기 체인은 CI가 확인, 설치한 시스템의 Secure Boot 부팅은 미시험 | 실기로 확인 |

**구현**: `build-iso.sh --answer-file <파일>`.

- 운영자 파일 + 끝에 `d-i preseed/include string orbivisor.cfg`를 `/preseed/answer.cfg`로 넣고, 부트 항목을 `auto=true priority=critical
  preseed/file=/cdrom/preseed/answer.cfg`로. 같은 키면 include한 `orbivisor.cfg`가 이긴다(파티션 방식·late_command를 바꿀 수 없음).
- 검사(어기면 ISO를 만들지 않고 1): 설치 디스크 `partman-auto/disk`·GRUB 디스크 `grub-installer/bootdev`(`/dev/…` 값)와 root crypt 해시
  `passwd/root-password-crypted`(`$id$…`)가 있어야 하고, 평문 `passwd/{root,user}-password[-again]`, `preseed/include`·`include_command`·`run`·
  `late_command`, `orbivisor.cfg`가 정하는 키(같은 키면 include한 쪽이 조용히 이기므로), 줄 잇기, 견본 자리표시 `CHANGE.ME`(주석 밖)는 안 된다.
  CRLF는 받는다. `--unattended`와 함께면 2.
- 메뉴는 보통 ISO처럼 기다린다(시한 없음, Enter 한 번) — 꽂아 둔 매체로 다시 부팅해도 저절로 디스크를 지우지 않는다.
- 견본 `packaging/iso/preseed/answer.example.cfg`, 안내 [시작하기 › 응답 파일](../../guide/getting-started.md#응답-파일로-묻지-않고-설치).
- 시험: `packaging/tests/iso-test.sh`(CI `shell`) — 인자, 검사 스무 가지, 쓰기, 가짜 xorriso로 main(파일·메뉴 인자·md5sum.txt·시험 파일 빠짐,
  거절이면 xorriso를 부르지 않음). 실제 KVM 설치는 `iso.yml`이 도는 `--unattended`와 같은 길(같은 `priority=critical`·include 꼴)이고
  다른 것은 해시 비밀번호와 직렬 콘솔뿐이라 따로 E2E를 더하지 않았다 — 실기 첫 설치에서 확인한다([HCL](../../hcl.md#실기로-채울-것)).

## 114-5 CC·CSAP 준비 자료 — `docs/compliance/cc-csap-readiness.md`

- 맨 위에 "준비 자료, 인증 아님". 두 제도의 대상 차이, 보안 기능 목록(링크), CC 보안 기능 요구 클래스(FAU·FCS·FDP·FIA·FMT·FPT·FTA·FTP와
  보증)별 대응과 상태, CSAP 관리 영역별 대응(사업자 몫은 사업자로), 빈 곳 일곱(검증필 암호 모듈, 감사 기록 보호, 식별·인증 정책, 잔여
  데이터, 제품 무결성, 보증 문서, 실기 시험), 준비할 때 할 일.

## 114-6 문서·병합

- `docs/index.md`(진행 내역·계획 목록·운영 문서 링크), `docs/reliability.md`(판 건너뛰기 결과), `docs/guide/getting-started.md`(응답 파일),
  `docs/guide/hardware.md`(HCL 링크). README는 그대로(짧게).
- origin/main 위 임시 worktree에서 `--no-ff` 병합.

## 보안

- **응답 파일의 비밀.** 평문 비밀번호를 받지 않고 SHA-512 crypt 해시만 받는다. 해시도 ISO를 가진 사람은 읽어 오프라인으로 맞혀 볼 수
  있으므로 안내가 긴 비밀번호·설치 뒤 바꾸기·ISO 지우기를 적는다. 견본의 자리표시 해시는 거절한다(그대로 두면 아무도 로그인 못 하는 노드
  — 안전하지만 고장).
- **지울 디스크를 적게 한다.** `priority=critical`에서는 묻지 않으므로 디스크를 적지 않으면 설치기가 디스크를 고르거나(지움) 멈출 수 있다 —
  설치·GRUB 디스크를 `/dev/…` 값으로 필수로 했다.
- **저절로 다시 설치하지 않는다.** 응답 파일 ISO도 메뉴 시한을 두지 않는다. 시한을 두면 USB를 꽂아 둔 채 다시 부팅했을 때 디스크를 다시
  지운다. 사람 없는 BMC 가상 매체 설치를 원하면 한 번 Enter가 남는다 — 안전한 쪽을 기본으로 둔다.
- **Orbivisor 설치 단계를 바꾸지 못하게.** `preseed/include`·`include_command`·`run`·`late_command`를 받지 않고 `orbivisor.cfg`를 마지막에
  include한다. `preseed/early_command`·`partman/early_command`는 막지 않는다(운영자 사이트 고유 준비 — 운영자가 만든 ISO는 운영자의 코드다).
- **CI 입력.** `upgrade_from`은 저장소 쓰기 권한자만 줄 수 있는 `workflow_dispatch` 입력이지만, 그래도 `${{ inputs… }}`를 `run:`에 끼우지
  않고 `env`로만 읽고(스크립트 주입 막기), `git rev-parse --verify --end-of-options`로 판만 받는다(옵션 꼴 글 거절). 다음 단계에는 그 결과
  커밋 해시만 넘긴다.
- **시험 단언.** 새 잠금 단언은 잠금 **설정**이 아니라 잠금 **경보 규칙**으로 409를 본다 — 회귀로 설정이 받아들여지면 시험 호스트의 sshd를
  건드릴 수 있기 때문이다.
- **문서의 약속.** 보안 수정은 구독과 상관없이 낸다, 취약점은 공개 이슈가 아닌 비공개 보고로 받는다. 저장소의 비공개 취약점 보고는
  지금 꺼져 있어 켜야 한다(저장소 설정 — 이 계획은 바꾸지 않았다).

## 보안 검토(병합 전, 전체 diff 손으로 훑음)

| 본 것 | 결과 |
|---|---|
| `build-iso.sh` 응답 파일 경로·이름을 셸에 쓰는 곳 | 모두 따옴표, `basename` 결과는 주석 줄에만 들어감. `${ANSWER:+"$ANSWER"}`로 빈 값 처리 |
| 검사 우회(주석 뒤 키, 들여쓰기) | `awk`가 `#`로 시작하는 첫 칸을 빼고 둘째 칸을 키로 본다. 들여쓴 줄도 같은 칸으로 잡힌다 |
| 따로 맡긴 리뷰(병합 전) — 고친 것 | (1) 값 없는 `partman-auto/disk`·해시 줄이 "있음"으로 통과 → `/dev/…`·`$id$…` 값을 본다. (2) `orbivisor.cfg`의 같은 키(`netcfg/choose_interface` 등)가 운영자 값을 조용히 덮음 — 견본이 `choose_interface`를 권하고 있었다 → 겹치는 키를 거절하고 견본에서 뺌. (3) `include_command`·`run`이 금지 목록에 없음 → 더함. (4) 줄 잇기·CRLF → 줄 잇기 거절, CR 뗌. (5) 디스크가 여럿인 BIOS 설치가 GRUB 디스크 질문에서 멈출 수 있음 → `grub-installer/bootdev` 필수. 리뷰 전 손으로 찾은 것: 견본 **주석**의 `CHANGE.ME` 때문에 해시를 바꿔도 거절됨 → 주석 밖만 본다(시험이 해시 줄만 바꿈) |
| 평문 비밀번호 검사의 범위 | `passwd/root-password`·`-again`, `passwd/user-password`·`-again`. 그 밖의 비밀(`netcfg/wireless_wpa`, `mirror/http/proxy`의 자격 증명)은 운영자가 넣으면 그대로 ISO에 든다 — 안내에 "ISO를 비밀처럼" |
| ISO 안 파일·설치한 시스템 | 응답 파일은 ISO(`/cdrom/preseed`)에만 있고 `orbivisor-setup.sh`는 대상에 복사하지 않는다. 설치기가 대상에 남기는 기록(`/var/log/installer`)에 무엇이 남는지는 Debian 설치기를 따른다 — 실기 첫 설치에서 해시가 남는지 본다 |
| CI 입력 주입 | 위 "CI 입력" — 고침 없음 |
| `upgrade.rs` 새 단언 | 시험 코드만, 잠금 설정을 바꾸지 않음 |

남은 위험: 응답 파일의 해시는 ISO를 가진 사람에게 보인다(Debian preseed의 본질). 설치 뒤 비밀번호 바꾸기를 강제하지는 않는다.

## 결과 (2026-12-18)

- **판 건너뛰기**(이 Mac): 앞 판 `c29ed812`(계획 100 병합, 2026-12-13) → 지금 판(`78c39d59` + 이 계획), 새 기능 23개. 첫 실행 실패 —
  `lockdown`(계획 104)·`backup-api`(계획 113)에 섞인 판 단언이 없었다. 계획 104 병합 `357e96a6`의 CI `upgrade`도 같은 까닭으로 실패했고
  (계획 113 병합 `ff2ce8d1`도 `upgrade` 실패), 다음 push에서 앞 판이 그 기능을 알게 되어 초록으로 가려졌다. 단언 둘(잠금 경보 규칙·백업
  세션 열기 → 섞인 판 409 `cluster_upgrading`)을 더한 뒤 2/2 통과(53초).
- **ISO**: `iso-test.sh` 70/70 통과(새 응답 파일 시험 포함), shellcheck 깨끗. 검사를 빼거나 부트 인자를 되돌리거나 줄 잇기 검사를 끄면 새
  시험이 실패하는 것을 확인했다.
- **Rust**: `cargo fmt`·`clippy`(orbivisord 시험, `upgrade-it`) 깨끗.
- 실험실 배포는 하지 않았다(서버 코드 바뀜 없음 — 시험·문서·CI·ISO 스크립트만).

## 미룬 것

- 처음 노드 만들기·합류를 설치에 넣기(비밀을 ISO에 두지 않는 설계 — 예: 설치 뒤 첫 부팅에 일회 코드를 콘솔에 보이고 웹에서 받기).
- 응답 파일 경로의 실제 KVM 설치 E2E(`iso.yml`에 `sendkey ret`으로 메뉴를 고르는 셋째 갈래).
- PR마다 도는 건너뛰기 시험(릴리스 태그가 생기면 마지막 태그도 앞 판으로), 빨간 CI를 막는 병합 규칙.
- 비공개 취약점 보고 켜기, `cargo-deny` 정기 실행, SBOM.
- [준비 자료의 빈 곳](../../compliance/cc-csap-readiness.md#빈-곳) 1~4를 계획으로.
- 실제 x86 서버로 HCL 채우기.
