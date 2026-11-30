# Orbivisor 계획 78: 랜섬웨어에 강한 백업 — 백업 잠금·S3 객체 잠금 확인·시점 되돌리기·의심 백업 탐지 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 도둑맞은 관리자 자격 증명으로도 지울 수 없는 백업 잠금(대상 정책·손 잠금, 줄이기 금지, 원격 사본도 받는 쪽 정책으로), S3 객체 잠금 버킷의 보호 상태 확인과
공격 앞 시점으로 저장소 되돌리기, 게스트 랜섬웨어를 백업의 바뀐 양·압축률로 잡아 경보하고 마지막 깨끗한 백업을 자동으로 잠그기.

**Architecture:** `orbivisor-types::backup_lock`·`backup_suspicion`·`store_recover` 순수 함수 → API 강제(`backups.rs` 지우기·`backup_jobs.rs` 보존·저장소/풀 PATCH·선언형),
잠금 뷰는 응답에서 셈(Raft에는 손·자동 잠금만). 저장소 백엔드 트레이트에 `protection`·`list_versions`·`copy_version`(S3·가짜 S3), Task `backup-store-recover`.
저장소 백업 Task가 `new_raw_bytes`를 세고 `ready` 때 판정. 경보 `backup_suspicious`. 기능 `backup-locks`·`backup-suspicion`·`store-recover`.

**Tech Stack:** Rust(orbivisor-types·orbivisor-store·orbivisor-api·orbivisorctl, utoipa), Go(Terraform), React 19·TypeScript·TanStack Query, vitest·msw. 새 의존성 없음.

**설계 문서:** `docs/superpowers/specs/2026-11-30-ransomware-resilient-backup-design.md`
**선행 계획:** 계획 1~77 (완료)

---

## 범위

| 포함 | 제외 |
|---|---|
| 백업 잠금(저장소·풀 정책, 손 잠금, 자동 잠금), 줄이기 금지, 지우기·보존·원격 지우기 강제 | 거버넌스 모드·두 사람 승인 |
| S3 버전 관리·객체 잠금 상태 읽기·경고, 시점 되돌리기(미리 보기·되돌림·Backup 맞추기) | 객체마다 보존 머리글, 로컬 `chattr +i` |
| 저장소 백업 의심 판정·자동 잠금·경보·오탐 표시 | 풀 백업 탐지, 파일 단위 악성 코드 검사 |
| CLI·선언형·Terraform·웹·안내서 | 노드 시계 조작 방어 |

## 실행 환경
- **이 Mac:** Rust 전부, 웹 전부, web-it.
- **svc01:** 일반 시험 묶음 전체.
- **GitHub 탐침:** 모든 작업(SeaweedFS `backup-s3` 포함).
- **실험실:** 배포 뒤 백업 풀 정책·지우기 거절, 게스트 디스크 덮어쓰기로 의심 판정·자동 잠금. S3 되돌리기는 실험실에 SeaweedFS 바이너리를 임시로(안 되면 API·CI 시험이 맡고 기록).

## Task

| 단계 | 내용 | 의존 |
|---|---|---|
| 1 | 타입·순수 함수: 잠금(`effective_lock`·`check_policy_change`·`extend`), 저장소 `immutability`·풀 `backup_lock_days`·백업 `locked_until`·`lock_reason`·`suspicion`·`store_stats.new_raw_bytes`, `assess`, 버전 되돌리기 고르기, `StoreProtection`, 경보 `backup_suspicious`, Task `backup-store-recover`, 기능 상수 셋 | — |
| 2 | 잠금 API: 뷰의 `status.lock`, `POST /backups/{key}/actions/lock`, 지우기(force 포함)·보존(`kept_locked`)·원격 사본 지우기 409, 정책 만들기·PATCH·선언형 검사, 원본 지우기 Task의 원격 잠김 문구, 권한 `backup.lock` | 1 |
| 3 | 저장소 쪽: 백엔드 `protection`·`list_versions`·`copy_version`(S3·가짜 S3 버전 관리), 저장소 보호 상태(연결 확인·하루 한 번), 되돌리기 Task·API(dry_run), 주인 저장소 scan 맞추기 | 1 |
| 4 | 탐지: 저장소 백업 Task가 `new_raw_bytes`를 세고 `ready` 때 판정·자동 잠금, 경보 엔진 `backup_suspicious`, `dismiss-suspicion` | 1·2 |
| 5 | CLI(`backup lock`·`dismiss-suspicion`·`backup-store recover`·정책 칸·목록 열), 선언형·Terraform 칸 | 2~4 |
| 6 | 웹: 자물쇠·의심 표시·거르기, 백업 상세 잠금·의심 칸, 복원 경고, 저장소 불변·보호 상태·되돌리기, 풀 잠금 날 수, 도움말, `gen:api` | 2~4 |
| 7 | 문서(`backup.md` 랜섬웨어 대비 절·버킷·IAM 예·되돌리기 순서·한계), CI SeaweedFS 되돌리기 시험, index·architecture | 3~6 |

## 완료 기준 (계획 78)
- [x] 이 Mac 전부, svc01 전부, GitHub 탐침 전부
- [x] 리뷰 두 번 고침
- [x] 실험실: 정책으로 지우기 거절, 의심 판정·마지막 깨끗한 백업 잠금·경보
- [x] main CI 통과

## 알고 받아들인 제한
설계 §0 4번, §2(로컬 풀은 위협 1만, 풀 백업 탐지 없음, 문턱 고정).

## 실행 후 기록

- **단계**(2026-11-30): 1 타입·순수 함수 → 2 잠금 API·3 S3 보호 상태·시점 되돌리기(동시) → 4 탐지 → 5 CLI·Terraform·6 웹(동시) → 7 문서·CI(SeaweedFS 객체 잠금 버킷)·web-it 연결.
  설계와 다르게 한 것: 되돌리기는 "그 시점의 상태"(지우기 표식 포함 — 보존·GC가 그 전에 지운 것은 되살리지 않음), 결과는 저장소 `status.last_recover`, 정책 잠금 시작은 받은 사본이면 받은 때, 탐지 기준에서 옮김·복사·받은 백업을 뺌, 권한 `backup.lock`(루트·admin만).
- **리뷰 1**(잠금 우회·정확성·웹): 심각 — 되돌리기로 잠긴 백업을 failed로 만들어 지움(API만으로), 쓰는 중인 백업 파일 가림·`owner.json` 되돌림. 중요 — 멱등 아님, failed 백업 안 되살림, 버전 나열 차례, Content-MD5, 나열 내내 잠금, 별칭 저장소, 정책 권한이 폴더 상속, 정책 확인 없음, S3 경고 영어, 미리 보기로 판단 어려움, days를 until로 보냄.
  고침: Raft에 있는 Backup의 키는 가리지 않음·잠긴 Backup은 failed 안 됨·돌아오면 ready, store_busy 넓힘·적용 때만 잠금, owner.json·gc/ 안 건드림, ETag 멱등, 쪽 경계 모으기, Content-MD5(직접 구현), store_duplicate, 정책·되돌리기는 루트 backup.lock + 이름 확인(웹·CLI), 경고 코드, 미리 보기에 되살아날·없어질 백업.
- **리뷰 2**: 심각 — 청크를 제자리에서 암호화하면 멱등 고침이 Keep으로 봄(→ 청크도 ETag 같을 때만). 중요 — 나열 중 GC·검증이 돌면 청크 없이 ready(→ sweep_epoch·bad/ 다시 보고 실패·다시 하기). 웹 — e2e가 지운 지도 메뉴를 누름, 문서 낡음.
- **함께 들어간 사용자 요청**(같은 가지): 인프라 지도 메뉴 뺌·확대 24배·휠·끌기 속도, 사용자 메뉴 폭, 홈 클러스터 정보 팝업 + CPU·메모리 사용 차트(백분율 y축 0~100%), 세로 층 네트워크 토폴로지(아이소 그림 지움), 화면 전체 글자 꺾임 401건(서랍 폭 덮어쓰기·드롭다운 폭이 원인).
- **이 Mac**: fmt·clippy·Rust 전부, 웹 2712, web-it 7. **svc01**: 13단계 4947개 통과. **GitHub 탐침**: 첫 판 check(rust 1.100 clippy `chunks_exact_to_as_chunks`)·linux-kvm(드라이버 시험 리터럴) 실패 → 고침, 둘째 판 web(gen:api 주석)·linux-kvm `running_vm_snapshot_clone_starts`(QMP query-jobs 무응답, 처음 본 간헐) → 셋째 판 20/21, 남은 check ubuntu `failed_start_fails_the_task`("VM was stopped" — reconciler가 power와 last_error를 따로 쓰는 사이를 Task가 읽음, 계획 78과 무관한 간헐) — 계획 79로.
  SeaweedFS 4.50 객체 잠금 버킷에서 보호 상태 COMPLIANCE 1일·시점 되돌리기 시험이 처음 돌아 통과.
- **main CI**: 972ca5fc 18작업 통과.
- **배포**: svc02 → svc01(업그레이드 길), 두 노드 `backup-locks`·`backup-suspicion`·`store-recover` 알림, test-vm 그대로.
- **실험실**(2026-11-30): 임시 백업 풀 `lk78`(svc01 `/var/lib/orbivisor/lk78`) + 저장소 `lk78`(불변 1일), 꺼진 VM `sus78`(64 MiB). 디스크에 압축 잘 되는 무늬를 4 MiB씩 바꿔 가며 백업 4개(정책 잠금 1일) →
  qemu-io로 56 MiB 무작위 덮어씀 → 백업 s78-5가 의심("88% of the disk changed (usual 6%) and new data does not compress (1.00, usual 0.00)"), 앞 백업 s78-4가 14일 auto 잠금, 지우기·force 지우기 409 `backup_locked`,
  경보 `backup_suspicious` critical 울림 → 오탐 표시 뒤 1~2분에 풀림, 정책 끄기 409 `lock_policy_decrease`, 풀 저장소 되돌리기 409 `store_not_s3`. 웹 백업 목록 자물쇠·상세 서랍(잠금·의심 막대·오탐 기록) 눈으로 확인.
  - 남긴 것: s78-1~3·5는 2026-12-01 18:11(KST) 뒤, s78-4는 12-14 뒤에 지울 수 있다 — 그 뒤 백업 → 저장소 `lk78` → 풀 `lk78` → VM·볼륨 `sus78`, 경보 규칙 `lab78-suspicious`·대상 `lab78-null` 지움.
  - 실험실 S3 되돌리기는 하지 않음(CI SeaweedFS가 맡음).

## 다음 계획으로 넘길 사항

- 간헐 실패 둘(위) — 계획 79(신뢰성).
- A I1(노드 합류 = 노드 루트)·A I3(escrow 덮어쓰기 막기)는 문서만. 합류 경보·escrow put_if_absent 검토.
- 되살린 Backup의 job 없음(보존이 지우지 않음), 여러 라우터에 붙은 네트워크의 둘째 라우터 선(세로 토폴로지).
- 실제 AWS·Ceph RGW·MinIO에서 Content-MD5·객체 잠금 동작 손 확인.

