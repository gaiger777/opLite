# Orbivisor 계획 85: 전체 화면 최적 구성 — 틀 다섯으로 모으기(목록·상세·만들기·모니터·기록)·VM/노드 상세 개요·하드웨어 탭에서 고치기·기록 화면 소음 줄이기·풀/네트워크 상세 서랍 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** 화면마다 다른 틀을 다섯 개(T1 목록·T2 상세·T3 만들기·T4 모니터·T5 기록) + 설정 틀로 모은다. 운영자가 상세 첫 화면에서 "지금 어떤가"를 보고, 구성은 하드웨어 탭에서 바로 고치고, 기록 화면에서 실패를 바로 찾고, 어느 목록이든 같은 자리에서 찾기·거르기·행 동작을 쓴다. 새 서버 기능은 없다.
**설계·진단:** `docs/superpowers/specs/2026-12-02-screen-audit.md`(화면 200장 근거, §2 문제 C1~C15, §3 화면별 제안, §4 틀, §5 누르는 횟수). 그림: scratchpad `audit85/shots/`(커밋 안 함), 찍는 도구 `audit85/{lib,crawl,flows}.mjs`(실험실 읽기 전용 — GET 아닌 요청 막음).
**선행:** 계획 77(도움말·작업 서랍·VM 빌더), 80(정보 구조·시각 언어·설정 줄), 83(폴더·`PermissionsPanel`), 홈 대시보드 가지 `feat/dashboard-cluster`(상태 타일·자원 카드·상대 시간 — 85-1이 공용으로 꺼냄. 그 가지가 main에 들어온 뒤 시작).

## 범위
| 포함 | 제외 |
|---|---|
| 공용 부품: `RowActions`·`FactsLine`·`DetailLayout`·`CreateSheet`·`Section`·`LogFilters`·`UsageBar`(홈에서 꺼냄)·`relTime`·`FilePicker` | 사이드바 묶음·항목·주소 바꾸기(클러스터 탭 합치기와 넘기기 하나만) |
| 표를 직접 짠 화면 46개를 `DataTable`로(T1), 행 동작 규칙, 표 안 스위치 정리 | 새 서버 API·모델(모두 지금 API로) |
| VM 상세 개요·탭 10 → 7·하드웨어 탭에서 고치기·편집 화면 구획 탭 + 저장 막대 | 경보 "잠시 끄기"(서버 필요 — 다음 계획) |
| 노드 목록 사용 열·노드 상세 개요·클러스터 탭 합치기 | 홈 대시보드 배치(다른 가지) |
| 풀·네트워크·백업 저장소 상세 서랍(`?pool=`·`?network=`·`?store=`) | 폴더 화면·VM 목록 틀·VM 빌더·이전 마법사 구조(이미 좋음) |
| 작업·종 서랍·변경 기록·감사 로그의 거르기 막대·묶기·상대 시간 | 색·글꼴 토큰, 다크 재설계 |
| 만들기 그릇 규칙(A 대화상자·B 옆 서랍·C 단계 화면)으로 옮기기 | 새 의존성·WebGL |
| 차트 축 잘림·통계 한 줄·1920 3열, 설정 틀 넓히기(보안·인증서·알림·구독·최적 배치) | Task 이벤트 로그, 서버 사용자 설정 |
| 이름 통일(탭 = 제목 = 이동 경로)·"알림 받을 곳" 한 낱말, ko/en | |

## 단계 (이 차례로 — 사용자 영향 큰 것부터, 단계마다 리뷰·스크린샷 뒤 main에)
| 단계 | 내용 | 주 파일 | 시험 | 의존 |
|---|---|---|---|---|
| 85-1 | **공용 틀·부품**(화면은 본보기 둘만 옮김). `components/RowActions.tsx`(주 동작 1 + ⋯, 못 하는 까닭), `FactsLine.tsx`(`ResourceHeader`의 `summary` 카드 줄 대신 한 줄 — `summary`는 남기되 새 `facts` 키), `DetailLayout.tsx`(2/3 + 1/3, 본문 최대 1440px, 1280 아래 1열), `CreateSheet.tsx`(560px 옆 서랍·구획·붙은 단추 줄 — `FormDialog`와 같은 props), `Section.tsx`, `data-table/LogFilters.tsx`, `UsageBar`(홈 자원 카드의 할당/사용 막대를 `components/`로), `lib/format.ts` `formatRelative`(홈 가지의 것을 옮김), `FilePicker.tsx`(`storage/UploadDialog`에서 꺼냄), `StatusChip`으로 상태 `<Badge>` 바꾸기(백업·ISO·디스크·알림), `DataTable`: 찾기는 8줄 넘을 때·쪽 줄 수 창 높이 맞춤·쪽 넘기기 위아래. 이름 규칙: `nav.ts` `key` 하나에서 탭·제목·이동 경로 끝(같은 낱말 두 번이면 한 번), "알림 받을 곳" 통일, 화면 단추 "<대상> 만들기". 머리줄 전역 "＋ 만들기" 중립 아이콘 단추, "실시간" 점은 끊겼을 때만. 차트: `charts/TimeChart.tsx` 세로축 폭을 눈금 글자에 맞춤(지금 72 고정 — 976.6이 "76.6"으로 잘림)·눈금 3개 이상, `MetricChart` 통계 표 → 머리 한 줄 + "표로 보기". 본보기: 네트워크 목록·경보 규칙 목록을 T1로 | `components/*`, `components/data-table/*`, `layout/{nav.ts,Breadcrumbs.tsx,HeaderTools.tsx}`, `charts/*`, `networks/NetworksPage.tsx`, `alerts/AlertRulesTab.tsx`, `i18n/{ko,en}.json` | 부품 단위(vitest + axe), 이름 규칙 시험(모든 `NavPage`: 탭 글 = h1 = 이동 경로 끝), 축 폭 시험(가장 긴 눈금이 축 안), `routes.test.tsx` 그대로 통과 | 홈 가지 |
| 85-2 | **VM 상세·편집**(진단 §3.2). 머리 사실 한 줄·상태별 주 동작·시작/정지 묶음 단추. "개요" 탭(사용 타일 4 = 홈 자원 카드, 하드웨어 요약, 설정 표, 고급 접기 / 옆 칸: 콘솔 축소판·최근 작업·보호). 탭 10 → 7(모니터 / 스냅샷·백업 / 기록, JSON은 ⋯ 서랍, `?tab=` 옛 값은 새 탭으로 넘김). 하드웨어 탭: 구획마다 "고치기"·"+ 디스크"·"+ 네트워크 카드" → `CreateSheet` 안에 지금 `vms/form/*` 구획 부품, "곧바로 적용/재시작 뒤 적용" 칩. `/vms/:name/edit`: 구획 탭 + 붙은 저장 막대("바뀐 것 n개" 펼침), "검토" 구획 없앰. VM 목록: 실행 중 행 주 동작 "콘솔", 1440 가로 스크롤 없앰, 빈 "주소" 열 접기 | `vms/VmDetailPage.tsx`(1256줄 — 탭별 파일로 나눔), `vms/VmFormPage.tsx`, `vms/form/*`, `vms/VmListPage.tsx`, `vms/VmMetrics.tsx` | 탭 넘기기 표 시험, 하드웨어 서랍 저장이 편집 폼과 같은 PATCH(본문 견줌), 저장 막대, web-it `vm.spec.ts` 갱신(디스크 더하기 흐름), 1440×900 개요 문서 높이 ≤ 900 | 85-1 |
| 85-3 | **기록**(§3.3). `/tasks`: 상태 칩(모두·진행 중·실패 n·내 것), `LogFilters`(찾기·종류·노드·요청자·기간), 상태 맨 앞·"걸림" 열·상대 시각, 같은 작업 묶기(`tasks/group.ts` — 같은 종류·요청자·1분 안, 웹에서만), 제목 "작업". 종 서랍: 진행 중 → 실패 → 최근(묶어 5줄). `/history`·`/audit`·경보 "보낸 알림": 같은 거르기 막대, 변경 기록 1줄 + 펼침, 감사는 절대 시각. 휴대폰 카드 2줄 | `tasks/{TasksPage,NotificationCenter}.tsx`, `tasks/group.ts`(새), `history/*`, `audit/AuditPage.tsx`, `alerts/AlertsPage.tsx` | 묶기 단위 시험(경계 1분·종류 섞임·실패는 묶지 않음), 거르기 → 질의 인자, 가짜 작업 1300개로 1440 문서 높이 ≤ 1100·390 ≤ 2000 | 85-1 |
| 85-4 | **노드·클러스터**(§3.4). 노드 목록: 사용 열(CPU·메모리 `UsageBar`, `/metrics/nodes` 재사용)·역할·펜싱 장치·클러스터 주소 열, 주 단추 "노드 추가"(조인 토큰 대화상자), 행 주 동작 "유지보수" + ⋯, 표 아래 문장 없앰. `/cluster` → `/nodes` 넘김(`LEGACY_REDIRECTS`), CA 내려받기 → 설정 › 인증서, 과반 도식 → ⓘ. 노드 상세: 탭 차례(개요·모니터·하드웨어·CPU·NUMA·네트워크·VM·기록), 개요 탭(사용 타일·할당 막대·"이 노드가 죽으면"·풀 사용 / 옆 칸: 상위 VM 5·최근 작업·하드웨어 한 줄), 모니터 T4(1920 3열). 용량 계획: 머리 차례 맞춤 | `nodes/{NodesPage,NodeDetailPage,NodeHeader}.tsx`, `cluster/ClusterPage.tsx`, `certs/CertificatesPage.tsx`, `layout/nav.ts`, `capacity/*` | 넘기기 시험, 사용 열(가짜 지표), 개요 1440×900 높이 ≤ 900, `NodesPage.test.tsx`·`NodeDetailPage.test.tsx` 갱신 | 85-1 |
| 85-5 | **스토리지·네트워크 목록과 상세 서랍**(§3.5). 풀 목록: 범위·사용 막대·쓰임 칩(스위치 뺌)·주 동작 "열기". 풀 서랍 `?pool=`(개요·디스크·설정(공유·백업 스위치 + 설명)·권한 — `PermissionsPanel`). 디스크 목록 행 동작 정리. 네트워크 서랍 `?network=`(개요·연결된 VM·권한), `user` 고정 줄, 탭 차례(구성도 둘째)·"SDN 상태". 라우터·유동 IP·LB·보안 그룹·이미지·ISO·템플릿 T1. SDN 화면 구획 통일 + 상태 타일 | `storage/{PoolsPage,VolumesPage}.tsx`, `storage/PoolSheet.tsx`(새), `networks/NetworksPage.tsx`, `networks/NetworkSheet.tsx`(새), `routing/*`, `lb/*`, `security-groups/*`, `images/*`, `isos/*`, `templates/*`, `sdn/SdnPage.tsx`, `layout/nav.ts` | 서랍 주소(뒤로 가기·바로 열기), 스위치가 서랍에서만 바뀜, 화면마다 휴대폰 카드, `PoolsPage.test.tsx` 갱신 | 85-1 |
| 85-6 | **만들기 그릇**(§4.3). B 옆 서랍으로: 풀·백업 일정·백업 저장소(3단계 → 구획 3)·경보 규칙(`/alerts/rules/-new` 주소 그대로)·HA 그룹·HA 검사·배치 규칙·알림 받을 곳. C 단계 화면으로: DR 계획(기본 → VM·차례 → 네트워크 맞추기 → 확인 + 오른쪽 요약, `migrate/WizardSteps` 재사용). A는 그대로(칸 4 이하인지 표로 점검). OVA 올리기 `FilePicker`. 규칙 "그릇 안 스크롤 금지"를 시험으로 | `storage/PoolsPage.tsx`, `backups/BackupJobsPage.tsx`, `backupStores/*`, `alerts/AlertRulesTab.tsx`(1208줄 — 폼을 `RuleForm.tsx`로 나눔), `ha-groups/*`, `ha-checks/*`, `placement/*`, `alerts/NotificationTargetsPage.tsx`, `dr/*`, `migrate/OvaFlow.tsx` | 화면마다 1440×900에서 그릇 `scrollHeight == clientHeight`(본보기 값), 저장 단추가 칸을 덮지 않음, 기존 폼 시험 통과(보내는 본문 그대로), web-it `ha-checks.spec.ts` 갱신 | 85-1 |
| 85-7 | **보호·가용성·관리 화면**(§3.6·3.7·3.9·3.10). 백업: 주 단추 "지금 백업"(VM 고르기 → 지금 `BackupSheet`)·"랜섬웨어 대비"는 ⋯로, 백업 일정 행 스위치·다음 실행 상대 시각·브라우저 시간대 입력, 백업 저장소 T1 + 서랍 `?store=`. 최적 배치 T4(상태 타일·`UsageBar`·설정 서랍). 경보: 밑줄 탭, 활성 빈 상태에 "규칙 n개 중 m개 켜짐", 규칙 표(사람 말 이름·묶음 접기·행 스위치). 설정 틀: 보안·인증서·알림 받을 곳·구독을 줄 + 저장 막대로, 1920 도움말 칸(본문 880px). 사용자·그룹·권한·로그인 방식·토큰·원격·DR·이전·내보내기 T1 | `backups/*`, `backupStores/*`, `placement/PlacementPage.tsx`, `alerts/*`, `settings/*`, `certs/*`, `accounts/*`, `permissions/*`, `realms/*`, `remotes/*`, `dr/*`, `migrate/MigrationsPage.tsx`, `exports/*` | 설정 저장(절마다 PATCH 차례 — `settings/save.ts` 시험 넓힘), 규칙 스위치 PATCH·되돌리기 토스트, 시간대 변환(03:00 KST ↔ 18:00 UTC), `BackupJobsPage.test.tsx`·`AlertsPage.test.tsx` 갱신 | 85-1·85-6 |
| 85-8 | **마무리**. 남은 `<Table>` 직접 쓰기 0(상세 안 작은 표 제외 — 목록표로 명시), 휴대폰: 상세 탭 5 + 더 보기, e2e(VM 디스크 더하기·실패 작업 찾기·풀 서랍·경보 규칙 끄기), 스크린샷 전 경로(폭 1920·1440·1024·390 × ko/en × 라이트, 다크는 본보기 10) 가로 넘침 0·표 안 가로 스크롤 0·글자 잘림 0·axe 0, 진단 §5 누르는 횟수 표 다시 셈, 문서(`docs/guide/web-ui.md` 틀 절·바뀐 화면, 용어집 "알림 받을 곳", `docs/index.md`), 첫 화면 묶음 | `web/e2e/*`, `docs/guide/web-ui.md`, `docs/index.md`, scratchpad `audit85/` 도구 | 아래 완료 기준 전부 | 85-1~85-7 |

85-2·85-3·85-4·85-5는 85-1 뒤 서로 기대지 않는다(파일이 겹치지 않음 — `layout/nav.ts`만 85-4·85-5가 함께 만지므로 85-4 먼저).

### 85-6 기록 — 만들기 그릇
- **B 옆 서랍**(`CreateSheet`, 단추 줄은 본문 밖에 붙음): 풀(구획 기본·연결 정보·노드, `xl`), 백업 일정(기본(시각·요일 포함)·보관·복사, `xl`), 백업 저장소(단계 셋 → 같은 서랍의 구획 셋 + 백업 잠금, `full`에서 세 칸 나란히 — 만든 뒤 복구 키도 같은 서랍. S3의 리전·접두사·경로 방식·CA는 "더 보기"로 접음 — 리뷰 1 뒤 S3 서랍 안 스크롤은 1920에서 0, 1440에서 17px(ko)·33px(en), 알고 받아들임. 바뀐 폼을 Esc·바깥·×로 닫으면 버릴지 묻는다), 백업 저장소 설정(고치기 = 만들기 그릇), 경보 규칙(`alerts/RuleForm.tsx`로 나눔, `/alerts/rules/-new` 그대로, 구획 규칙·알림, `xl` — 조건 빌더가 펴지면 `full` 두 칸: 왼쪽 조건, 오른쪽 기간·범위와 알림), HA 그룹(`lg`), HA 검사(`xl`), 배치 규칙(`lg`), 알림 받을 곳(`xl`). 폭은 `ui/sizes.ts` 단계만 쓴다.
- **C 단계 화면**: DR 새 계획 — 기본 → VM·차례 → 네트워크 맞추기 → 확인(주소 `?step=`, 뒤로·앞으로 가기, 고친 초안을 두고 떠나면 묻기, 단계가 바뀌면 단계 제목에 포커스), 오른쪽 고정 요약, `migrate/WizardSteps`(단계 이름을 받게 넓힘)·`WizardActions` 재사용. 계획 탭 편집은 그대로(`PlanEditor`의 `only`로 구획 하나씩).
- **OVA 올리기**는 `FilePicker`.
- **규칙 시험**: `components/containers.test.ts`(B로 옮긴 폼은 `CreateSheet`, 대화상자는 칸 4개 이하 — 아래 "넘음"만 예외 목록, 옮긴 폼 안 고정 높이 스크롤 상자 0), `components/createSheets.test.tsx`(서랍·단추 줄 위치·구획·axe), web-it `ha-checks.spec.ts`(1440×900에서 서랍 본문 `scrollHeight − clientHeight ≤ 0`, 단추 줄이 본문 아래).
- **A 대화상자 칸 수**(원본의 `Field`·체크·칸 부품 수 — 함께 보이지 않는 갈래 칸도 센다):

| 대화상자(파일) | 제목 키 | 칸 | 판정 |
|---|---|---|---|
| `templates/DeployDialog.tsx` | `templates.deployTitle` | 12 | 넘음 → 85-8 |
| `images/ImageDownloadDialog.tsx` | `images.downloadTitle` | 11 | 넘음 → 85-8 |
| `realms/RealmsPage.tsx` | `realms.editTitle` | 10 | 넘음 → 85-8 |
| `networks/NetworksPage.tsx` | `networks.createTitle` | 9 | 넘음 → 85-8 |
| `lb/LoadBalancersPage.tsx` | `lb.editTitle` | 8 | 넘음 → 85-8 |
| `certs/dialogs.tsx` | `certs.cert.title` | 8 | 넘음 → 85-8 |
| `certs/dialogs.tsx` | `certs.account.title` | 7 | 넘음 → 85-8 |
| `storage/UploadDialog.tsx` | `uploads.isoTitle` | 6 | 넘음 → 85-8 |
| `isos/DownloadDialog.tsx` | `downloads.isoTitle` | 6 | 넘음 → 85-8 |
| `routing/RoutersPage.tsx` | `router.createTitle` | 5 | 넘음 → 85-8 |
| `permissions/PermissionsPanel.tsx` | `permissions.addTitle` | 5 | 넘음 → 85-8 |
| `numa/NodeTopologySection.tsx` | `numa.resources.title` | 5 | 넘음 → 85-8 |
| `exports/ExportDialog.tsx` | `vmExports.dialog.title` | 5 | 넘음 → 85-8 |
| 10개: `AddImageDialog`(addTitle), `BackupTable`(restoreTitle), `CreateCephPoolDialog`(createTitle), `FloatingIpsPage`(createTitle), `NodeSdnSection`(editTitle), `RemotesManagePage`(editTitle), `VmBackups`(createTitle), `VmCloneDialog`(title), `VolumesPage`(createTitle), `dialogs`(title) | — | 4 | A 그대로 |
| 8개: `BmcDialog`(title), `NodeOvercommitDialog`(title), `SettingsPermissionsPage`(editTitle), `SettingsPermissionsPage`(editTitle), `UsersPage`(createTitle), `VmGuest`(passwordTitle), `VmMigrateDialog`(title), `VmSnapshots`(createTitle) | — | 3 | A 그대로 |
| 8개: `AddOsdDialog`(addTitle), `ChangePasswordDialog`(changePassword), `FolderDialogs`(createTitle), `RestoreToVmDialog`(toVmTitle), `SecurityGroupsPage`(createTitle), `StoreSheet`(escrowTitle), `TwoFactorPages`(proofHint), `dialogs`(title) | — | 2 | A 그대로 |
| 26개: `AddMonDialog`(addTitle), `AddResourcesDialog`(title), `AlertRulesTab`(attach), `BackupTable`(convert), `BackupTable`(replicateNamed), `FolderActions`(convertTitle), `FolderActions`(moveFolderTitle), `FolderDialogs`(quotaTitle), `FolderDialogs`(quotaTitle), `FolderDialogs`(renameTitle), `InstallClientsDialog`(title), `JoinDialogs`(issueTitle), `LinkAlertsCard`(enable), `MoveDialog`(moveTitle), `NodeActions`(labelsTitle), `PermissionsPanel`(changeTitle), `PoolSheet`(lockTitle), `RestoreDialog`(recreateTitle), `SdnAlertsCard`(dialogTitle), `SdnStatusView`(addTitle), `SourceDialog`(editTitle), `TokensPage`(createTitle), `UsersPage`(passwordTitle), `UsersPage`(roleTitle), `VmPickerDialog`(title), `VolumesPage`(resizeTitle) | — | 1 | A 그대로 |
| 6개: `EsxiImportDialog`(—), `FloatingIpsPage`(attachTitle), `GrantDialog`(title), `PointInTimeDialog`(title), `TelemetrySection`(previewTitle), `dialogs`(title) | — | 0 | A 그대로 |

합계 71개 — A(칸 4 이하) 58개, 넘음 13개

### 85-7 기록 — 보호·가용성·관리 화면
- **백업**: 머리 주 단추 "지금 백업"(VM 고르기 + 대상·이름·증분 — `CreateBackupDialog`에 VM 칸, 시작·정지·라이브 복원 중인 VM은 흐리게), "랜섬웨어
  대비"는 머리 ⋯ 메뉴. **백업 일정** T1: 켬/끔 줄 스위치(`PATCH {enabled}` + 되돌리기 알림), 주 동작 "지금 실행"(못 하면 까닭), 다음 실행은 정확한 시각
  (해까지 — 사용자 결정: 늘 절대 시각, 풍선에 "4시간 후"와 UTC). 일정 칸·입력은 브라우저 시간대(`UTC+9` — 옮기는 값과 같은 이름), 서버에는 UTC
  (`shiftSchedule` — 서울 월 03:00 = 일 18:00 UTC). **백업 저장소** T1 + 서랍 `?store=<이름>`(옛 `?open=<id>`도 그 주소로).
- **최적 배치** T4: 상태 타일(모드·정책·노드 간 차이 / 기준·다음 실행) → 노드 부하(`UsageBar`, 메모리 사용·할당 묶음 띠) → 추천, 설정은 머리 "설정" 서랍.
- **경보**: 밑줄 탭, 활성 빈 상태에 "규칙 n개 중 m개 켜짐"(0이면 "아무것도 지켜보지 않습니다" + "규칙 보기"), 규칙 표 첫 열은 조건의 사람 말·id는 아래,
  묶음 여덟(노드 / VM / 스토리지·백업 / 고가용성·용량 / DR / SDN / 하드웨어 / 작업·기타 — `alerts/rules.ts` `RULE_GROUPS`, `DataTable rowGroups`, 처음엔 켜진 규칙이 있는 묶음만 펴고 찾는 동안은 모두 편다),
  켬/끔 줄 스위치(규칙 API에 PATCH가 없어 읽은 revision으로 규칙 통째 PUT — `enabled`만 바뀜, 되돌리기는 새 revision으로).
  리뷰 1: 실패하면 늘 목록을 다시 읽고(412·409 → "다른 곳에서 바뀌어 새로 읽었습니다 — 다시 켜거나 끄세요"), 지운 알림 받을 곳(400)은 그 이름과
  "고치기" 단추, 올리는 중(409 `cluster_upgrading`)은 그 문구. 보내는 중인 줄은 줄마다 따로(일정 스위치도). 일정 스위치는 도는 동안에도
  같은 자리에 막힌 채 "실행 중" + 까닭, 서머타임이 있는 시간대면 일정 풍선·시각 칸에 "현지 시각은 서머타임에 따라 바뀝니다". "지금 백업"은
  고를 VM이 없거나 고른 VM이 바빠지면 고르지 않은 채 까닭을 말한다. 1920 칸의 미디어 질의는 격자와 같은 `120rem`.
- **설정 틀**: 구독(목차 클러스터 묶음에 더함, 줄 + 저장 막대 — 키는 `own` 저장 단위), 로그인·2단계 인증(줄 + 저장 막대, 본문 그대로), 알림 받을
  곳·인증서(카드 안 줄 — 바로 하는 동작뿐이라 저장 막대 없음). 1920은 본문 880px + 오른쪽 도움말 칸(고른 줄·ⓘ 도움말이 떠 있는 패널 대신 그 자리 —
  대화상자 안의 ⓘ는 그대로 뜬다). 목차는 제 화면이 있는 것만(일반·구독 / 알림 받을 곳·AI / 로그인·2단계 인증·인증서), 오버커밋 카드(계획 86)는 그대로.
- **T1**: 사용자(주 "권한 보기" → `/settings/permissions?q=`, 2단계 인증 칩)·그룹·권한·로그인 방식·토큰·원격 관리·DR 계획·이전·내보내기.
- **시험**: `settings/save.test.tsx`(If-Match·절마다 PATCH 차례), 시간대 옮기기(`jobs.test.ts`·`BackupJobsPage.test.tsx` 03:00 KST ↔ 18:00 UTC),
  일정·규칙 스위치와 되돌리기, 저장소 서랍 주소, 1920 도움말 칸, 경보 묶음·빈 상태.

### 85-8 기록 — 마무리
- **휴대폰 상세 탭**: `components/DetailTabsList.tsx`(VM 탭 7·노드 탭 8) — 휴대폰은 앞의 탭 5개까지 + "더 보기" 메뉴(탭 글 폭을 재어 폭에
  다 들지 않으면 그보다 적게, 지금 탭이 메뉴 쪽이면 보이는 마지막 자리에). "더 보기" 단추는 `tablist` 밖 바로 옆(안에 두면 axe
  `aria-required-children`). 넓은 화면은 탭 전부.
- **휴대폰 표 "열"**: 카드에는 "열" 메뉴가 없다(카드 몸통을 그리므로 눌러도 거의 바뀌지 않았다) — 넓은 화면에서 숨긴 열의 값도 카드에 보인다.
- **아래 탭 막대**: 다시 재니 끝까지 내리면 내용이 막대 위에서 끝난다(VM·작업·노드·풀·VM 상세·설정·VM 편집, 본문 아래 여백 `pb-24`).
  앞서 "카드를 가림"으로 본 것은 전체 페이지 스크린샷에 떠 있는 막대가 문서 가운데 찍힌 것이라 바꾸지 않았다.
- **칸 5개 넘는 대화상자 13개**: 12개를 B 옆 서랍(`CreateSheet`, 보내는 본문 그대로 — 그릇만)으로 — 템플릿 배포·이미지 받기·로그인 방식·
  네트워크 만들기·부하 분산·인증서·ACME 계정(+ DNS 공급자)·디스크/ISO 올리기(올리는 중 진행도 같은 서랍)·ISO 받기·라우터·NUMA 자원·
  내보내기. 권한 주기(`PermissionsPanel`)는 대화상자로 둔다: 풀·네트워크·저장소 서랍과 폴더·VM 권한 탭 안에서 열어 서랍 위에 서랍을
  겹치게 되고, 함께 보이는 칸은 넷 이하다. `containers.test.ts` 예외 목록 13 → 1. 1440×900 서랍 본문 안 스크롤: 네트워크·라우터·
  ISO 올리기·이미지 받기·ACME 계정 0, **로그인 방식(LDAP) 613px·부하 분산 287px** — 칸 10·8개에 긴 도움말 글(두 칸으로 나누려면 폼을
  다시 짜야 해 알고 둠, S3 저장소처럼). 템플릿 배포 서랍은 VM ⋯ 메뉴에서 늦게 받는다(VM 목록이 첫 화면 — `CreateSheet`가 첫 화면 묶음에
  들어갔던 것).
- **남은 `<Table>` 직접 쓰기**: `components/tables.test.ts` — 목록 화면(HA 그룹·HA 검사·배치 규칙·원격 클러스터·원격 VM·VMware 원본 연결·
  YAML 묶음)을 `DataTable`로(행 동작 `ConfigRowActions` — 주 "고치기" + ⋯ 변경 기록·YAML·지우기), 남은 것은 허용 목록(상세·탭·서랍·
  대화상자 안의 작은 표, 차트 "표로 보기", 홈)뿐이고 새 목록 화면이 `<Table>`을 쓰면 시험이 막는다.
- **인프라 맵 도구 띠** 한 줄(묶기·판·레이어·꺼진 VM 감추기·문제만 — 이름은 칸 안, `components/InlineField.tsx`로 용량 계획과 함께 씀).
  홈의 "보기 설정" 서랍은 이름표 위 칸 그대로.
- **스크린샷으로 찾아 고친 것**: 용량 계획 예측 표(휴대폰 표 안 가로 스크롤 — 하루 증가·주의·범위·R²는 휴대폰에서 빼고 칸 글 접음, 그 값은
  위 카드에 있다), VM 모니터 탭 제목(h1 → 차트 h3, 읽어 주기용 h2 — axe `heading-order`), 홈 넘침 2(별도 커밋), **경보 규칙 기본값**(서버가
  `enabled`·`send_resolved`·`for_secs` 기본값을 적지 않아 켜진 규칙이 모두 꺼짐으로 보였다 — 별도 커밋).
- **e2e**: web-it `screens.spec.ts`(+ `browser_finds_a_failed_task_opens_a_pool_and_turns_off_a_rule`, QEMU 없음) — 실패 작업 찾기(작업 →
  "실패 1" 칩, 원인 한 줄이 줄에)·풀 서랍(스토리지 → "local 열기", 디스크 탭·뒤로 가기·주소로 바로)·경보 규칙 줄 스위치 끄기(다시 읽어도
  꺼짐, Rust가 꺼진 규칙 1개 확인). VM 디스크 더하기는 85-2의 `vm.spec.ts`. `builder.spec.ts` 휴대폰 변경 기록: 줄이 `DataTable` 카드라
  "만듦" 칩이 있는 카드의 대상 단추("VM b1")로 찾음. 이 Mac에서 web-it 12개 모두 통과(`cargo test -p orbivisord --features web-it --test web`).
- **스크린샷 전 경로**(`audit85` 경로 60개, 이 가지의 vite → 실험실 읽기 전용, GET 아닌 요청 막음): 1920·1440·1024·390 × ko/en 480장 +
  다크 본보기 10장 = 490장. 문서 가로 넘침 0, axe 위반 0(첫 돌림 18 — VM 모니터 `heading-order` 8·용량 계획 표 2, 나머지 8은 새 이전 화면을 다 그리기 전에 잰 것), 표 안 가로 스크롤 0(첫 돌림 용량 계획 390 → 0).
  남은 "옆으로 미는 것"은 표가 아니다 — 390의 화면 안 탭 줄(46장)·VM 편집 구획 탭·홈 건강 띠(홈 가지)·설정의 Prometheus 예시 `<pre>`.
  "칸 밖 글" 검사에 VM 목록 고르기 칸(체크 상자의 누름 자리 3px)이 걸리나 글이 아니다. 다크 10장: 대비 위반 0(axe `color-contrast`).
- **누르는 횟수 다시 셈**(진단 §5, 출발은 홈):

| 일 | 진단의 "뒤" | 85-8 셈 | 근거 |
|---|---|---|---|
| VM 찾아 콘솔 열기 | 2 | 2 | 사이드바 가상 머신 → 줄의 "콘솔"(실험실 손 확인) |
| 왜 실패했는지 보기 | 2 | 2 | e2e `screens.spec.ts`(작업 → "실패 n" 칩, 원인 한 줄이 줄에) |
| VM에 디스크 더하기 | 4 | 4 | e2e `vm.spec.ts`(하드웨어 → + 디스크 → 볼륨 → 저장, VM에서 출발) |
| 지금 백업 | 3 | 3 | VM 개요 보호 칸 "지금 백업" → 확인(실험실 손 확인 — 읽기 전용이라 확인 단추는 누르지 않음) |
| 노드가 바쁜지 보기 | 1 | 1 | 노드 목록 CPU·메모리 사용 열(실험실) |
| 풀을 누가 쓰나·얼마나 찼나 | 2 | 2 | e2e `screens.spec.ts`(스토리지 → 줄 "열기") |
| 경보 규칙 끄기 | 3 | 3 | e2e `screens.spec.ts`(경보 → 규칙 → 줄 스위치) |
| VM 만들기·마이그레이션·네트워크 추가·백업 복원·권한 주기·설정 하나 | 그대로 | 다시 세지 않음 | 85에서 바꾸지 않은 흐름 |

- **첫 화면 묶음**(index.html의 module script + modulepreload, gzip -9): JS 397.0 KB(main `e5f3804e` 402.3 KB — 템플릿 배포를 늦게 받아
  `CreateSheet`·`DeployDialog`·`CloudInitSection`이 빠짐). 언어 문구 조각 `i18n/ko.json`은 110.0 KB(main도 같음)라 합치면 507.0 KB(main
  512.3 KB)로 계획 77·80 셈의 예산 479 KB를 이미 넘어 있다 — 85-8이 만든 것이 아니고 85-8은 5.3 KB 줄였다. 문구 조각 나누기는 다음 계획에서.
- **남은 것**: svc01 일반 시험·GitHub 탐침·main CI·실험실 배포 뒤 화면 확인(이 단계에서 하지 않음 — 합친 뒤), 로그인 방식·부하 분산 서랍
  안 스크롤(위), VM 편집 구획 탭은 휴대폰에서 옆으로 민다(상세 탭이 아니라 "더 보기"로 바꾸지 않음).

### 거르기 줄을 옮길 화면 (규칙 "한 줄·이름은 칸 안" — 진단 §4.7, 본보기: 네트워크 구성도 85-1)
이름표가 칸 위에 있는 거르기 줄이 남은 화면. 그 화면을 맡은 단계에서 `DataTable` 도구 줄이나 `LogFilters`로 옮긴다.

| 화면 | 지금 | 단계 |
|---|---|---|
| 변경 기록 `/history` (`history/HistoryPage.tsx`) | 이름표 위 칸 5개 + 적용 | 85-3 |
| 감사 로그 `/audit` (`audit/AuditPage.tsx`) | 이름표 위 칸 3개 + 적용 | 85-3 |
| 경보 › 보낸 알림 (`alerts/AlertsPage.tsx`) | "기간" 이름표 + 고르는 칸 | 85-3 |
| 용량 계획 예측·시뮬레이션 (`capacity/ForecastTab.tsx`·`SimulateTab.tsx`) | 이름표 위 고르는 칸 | 85-4 |
| 인프라 지도 서랍 (`clusterMap/InfraMap.tsx`) | 이름표가 붙은 보기·거름 | 85-8(홈 배치는 건드리지 않음 — 도구 줄만) — 됨: 도구 띠 한 줄 `InlineField` |

## 단계마다 같은 완료 조건
- 바꾼 화면을 **1920·1440·1024·390** × ko·en으로 찍어(가짜 API `web/src/test/*` 또는 실험실 읽기 전용 `audit85/crawl.mjs`): 문서 가로 넘침 0, 표 안 가로 스크롤 0(`inner` 측정), 글자 잘림·겹침 0, 진단의 "지금" 그림과 나란히 붙여 리뷰에 낸다.
- vitest·typecheck·lint·axe(시험 안), 옛 주소·옛 `?tab=` 넘기기 시험, ko/en 문구 키 짝.
- 화면에 파란 단추 하나, 탭 = 제목 = 이동 경로 끝(85-1 시험이 지킴).

## 첫 화면 묶음 예산
- 계획 77·80 예산(479 KB)을 넘지 않는다. 새 부품 가운데 `CreateSheet`·상세 서랍·`LogFilters`·`FilePicker`·VM 상세 탭 파일은 늦게 받는 조각. 첫 화면(홈·VM 목록)에 들어가는 것은 `RowActions`·`UsageBar`·`formatRelative`뿐(홈 가지가 이미 싣는 것).

## 완료 기준 (계획 85)
- [x] 목록 화면이 모두 `DataTable`(T1): 찾기·정렬·열·휴대폰 카드·"주 동작 1 + ⋯", 표 위아래 틀 없는 문장 0, 표 안 스위치는 경보 규칙·백업 일정 켬/끔뿐
- [ ] VM 상세 개요가 1440×900 한 화면에 사용 4·하드웨어 요약·최근 작업·보호·콘솔 축소판을 보이고 탭은 7개, 요약 카드 반복 없음
- [x] VM에 디스크 더하기가 하드웨어 탭에서 4번 누름(e2e), 편집 화면 저장 단추가 늘 보임
- [ ] 작업 화면: 실패 수가 칩에 보이고 실패 줄에 원인 한 줄, 같은 작업 묶기, 가짜 1300줄에서 1440 문서 높이 ≤ 1100·390 ≤ 2000(지금 2312·8545)
- [ ] 노드 목록에 CPU·메모리 사용 열, 노드 상세 개요, `/cluster`는 `/nodes`로 넘어감, CA 내려받기는 설정 › 인증서
- [ ] 풀·네트워크·백업 저장소가 서랍 상세(주소로 바로 열림·뒤로 가기)를 갖고 풀의 공유·백업 스위치는 그 안에만
- [ ] 만들기·고치기 그릇 안 스크롤 0(1440×900) — 남음: 로그인 방식 613px·부하 분산 287px·S3 저장소 17~33px(85-6·85-8 기록), 경보 규칙 만들기에서 "알림 받을 곳"이 단추 줄에 가리지 않음
- [ ] 차트 세로축 글자 잘림 0, 통계 표는 눌렀을 때만, 노드·VM 모니터가 1440×900 한 화면(차트 4)
- [ ] 이름: 모든 화면에서 탭 = 제목 = 이동 경로 끝(시험), "알림 받을 곳" 한 낱말, 화면마다 파란 단추 하나
- [ ] 시각: 목록 상대(올리면 절대)·상세와 감사 절대, 백업 일정은 브라우저 시간대로 입력
- [x] 폭 1920·1440·1024·390 × ko/en 가로 넘침 0·표 안 가로 스크롤 0·axe 0, 다크 본보기 10장 대비 통과(85-8 기록)
- [x] 진단 §5 표의 "뒤" 횟수가 e2e·손 확인으로 맞음(85-8 기록)
- [ ] 이 Mac(웹 vitest·typecheck·lint·e2e)·svc01 일반 시험·GitHub 탐침, main CI, 첫 화면 묶음 예산
- [ ] 실험실 배포 뒤 화면 확인(VM 개요 → 디스크 더하기 → 작업에서 그 작업 찾기 → 노드 목록 사용 → 풀 서랍)

## 사용자 결정 (진단 §7 — 기본값으로 진행하고, 다르면 해당 단계 전에 바꿈)
| # | 결정 | 기본값 | 걸리는 단계 |
|---|---|---|---|
| 1 | VM 구성을 하드웨어 탭에서 구획별로 고침 | 예 | 85-2 |
| 2 | 풀·네트워크·백업 저장소 상세는 넓은 서랍(`?pool=` …) | 서랍 | 85-5·85-7 |
| 3 | 클러스터(멤버·CA) 탭을 노드 목록·설정으로 합침 | 합침 | 85-4 |
| 4 | 머리줄 전역 "＋ 만들기"를 중립 아이콘 단추로 | 낮춤 | 85-1 |
| 5 | 작업 "같은 작업 묶기" 기본 켬 | 켬 | 85-3 |
| 6 | 경보 "잠시 끄기"는 다음 계획(서버) | 넘김 | — |
| 7 | 시각은 브라우저 시간대로 입력·표시 | 예 | 85-7 |

## 알고 받아들이는 제한
- 실패 작업·활성 경보·HA·라우터·원격이 실험실에 없어 그 화면의 찬 모습은 가짜 API 그림으로 확인한다.
- 묶기는 웹에서 한 쪽(서버가 준 줄) 안에서만 한다 — 쪽 경계에서 묶음이 갈릴 수 있다.
- 풀·네트워크 상세는 서랍이라 한 번에 한 대상만 본다(나란히 견주기는 목록 열로).
- 노드 목록 사용 열은 5초 지표(`/metrics/nodes`)라 꺼진 노드는 "—".
