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
- [ ] 이 Mac 전부, svc01 전부, GitHub 탐침 전부
- [ ] 리뷰 두 번 고침
- [ ] 실험실: 정책으로 지우기 거절, 의심 판정·마지막 깨끗한 백업 잠금·경보
- [ ] main CI 통과

## 알고 받아들인 제한
설계 §0 4번, §2(로컬 풀은 위협 1만, 풀 백업 탐지 없음, 문턱 고정).

## 실행 후 기록
