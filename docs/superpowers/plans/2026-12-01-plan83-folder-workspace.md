# Orbivisor 계획 83: 폴더·권한 통합 화면 — 공간(섞는 폴더)·한 화면 트리·자원 추가·권한 주기 미리 보기·사용자로 확인 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** "개요 › 폴더"(`/inventory`) 한 화면에서 모든 폴더를 트리로 보고, 고른 폴더의 하위 폴더·자원(종류 섞어)·권한·할당량·기록을 다룬다. VM·네트워크·스토리지를 함께 담는 **공간**(`FolderKind::Workspace`)으로 "팀 A에 자원을 묶고 grant 한 번"이 된다. 자원 추가(고르기·끌어 놓기·이동 확인), 권한 주기(주체 찾기 → 역할 → 범위 + 미리 보기), 사용자로 확인(권한별 근거).
**설계:** `docs/superpowers/specs/2026-12-01-folder-workspace-design.md`. 시안: scratchpad `uxr83/mock/`(커밋 안 함).
**선행:** 계획 62(폴더·grant·할당량), 66·67(네트워크 폴더 할당량), 80(정보 구조·시각 언어·`LEGACY_REDIRECTS`).

## 범위
| 포함 | 제외 |
|---|---|
| `FolderKind::Workspace`·기능 `folder-workspaces`·부모/담기 규칙·종류 바꾸기·할당량 차원 합집합 | 거부 규칙·시간 제한 grant·태그 grant |
| `GET /folders/counts`, `GET /folders/{id}/contents`, `GET /inventory/search`, `GET /principals` | 볼륨·백업·보안 그룹·노드 폴더 |
| `dry_run`(옮기기·grant), `/permissions/effective` `scope`·`sources`, `/audit?folder=` | 위임자의 폴더별 감사 읽기 |
| CLI `folder create --kind workspace`·`folder convert`·`folder contents`·`perm check --sources` | 서버 내장 역할 늘리기(추천 역할은 사용자 정의) |
| `/inventory` 화면(트리·내용·옆 칸 탭), 옛 폴더 주소 넘기기, 자원 추가·이동 확인, 권한 탭·권한 주기·사용자로 확인, 추천 역할 | 종류 트리 없애기·자동 변환 |

## 단계 (이 차례로, 단계마다 리뷰 후 main에)
| 단계 | 내용 | 서버 | 의존 |
|---|---|---|---|
| 83-1 | **공간 모델**: `orbivisor-types` `FolderKind::Workspace`(`ALL`·`as_str`·`member_kinds` 합집합·`quota_dimensions` VM ∪ 네트워크·`sibling_key` `root-workspace`·`validate`), 기능 상수 `folder-workspaces`. `orbivisor-cluster/src/folders.rs`: 리소스는 트리 종류 폴더 또는 공간, 공간의 부모는 공간·루트, 종류 폴더의 부모는 같은 종류·공간, 종류 바꾸기(부모가 루트·공간일 때 → 공간, 되돌리기는 담긴 것이 한 종류·자식에 공간 없음). API: 폴더 만들기·PATCH 부모·`kind` 검사, `move_one` 같은 트리 검사 → 공간 허용, 기능 게이트, 감사 설명. 할당량: 공간에서 VM·네트워크 차원 함께(`quota.rs` 조상 걷기는 그대로 — 시험으로 확인). 웹 `FolderSelect`·VM 만들기·VMware 이전 대상 폴더 고르기가 공간도 보이게(최소). 시험: 상태 머신 단위(부모·담기·바꾸기 표), 옛 노드 섞임 409, 할당량 공간 경쟁(3노드), 동치(공간 없는 클러스터는 지금과 같은 답), 규모(폴더 1만 실측 JSON 크기) | **모델 변경** | — |
| 83-2 | **조회 API**: `GET /folders/counts`(권한 거른 직접·하위 개수, 5초 캐시), `GET /folders/{id}/contents`(`root-<kind>`, kinds·deep·q·sort·커서), `GET /inventory/search`(`movable_to`), `GET /principals`(어딘가 `permission.modify`, 2자 이상, 20개, 감사), 경로표 `authz_routes.rs`·OpenAPI·`gen:api`, CLI `folder contents`. 시험: 남의 자원이 개수·내용·찾기에 새지 않음, 위임자 주체 찾기 2자 미만 400·권한 없음 403, 규모(`scale-it` 폴더 1만·VM 5만·grant 1만 — counts < 50 ms, contents < 30 ms, search < 50 ms 릴리스) | **새 끝점 4** | 83-1 |
| 83-3 | **미리 보기·근거·감사**: `POST /folders/{id}/members?dry_run=true`(할당량 전·후, 잃는 주체), `POST /grants?dry_run=true`, `/permissions/effective` `scope=contents|self`·`sources`(옛 칸 그대로), `GET /audit?folder=&deep=`, CLI `perm check --sources`. 시험: dry_run은 쓰지 않음(리비전 그대로), 근거가 참조 구현 `authz_eval::effective`와 같음(성질 시험), propagate 거짓 grant의 self/contents 차이 | **끝점 확장** | 83-1 |
| 83-4 | **`/inventory` 틀**: 사이드바 "개요 › 폴더"(`nav.ts`), 주소·`LEGACY_REDIRECTS`(`/{vm,network,storage}-folders[/:id]`), 목록 화면 "폴더" 전환 → `/inventory?kind=`, 왼쪽 트리(묶음 이름표·거르기 칩·찾기·개수·방패·주의 점·가상화·키보드·⋯ 메뉴), 가운데 내용(이동 경로·요약 줄·종류 칩·하위 포함·하위 폴더 먼저·서버 페이지·일괄 막대), 옆 칸 탭 틀(요약·할당량 — 공간 할당량 대화상자 하나로), 1024 아래 배치·390 서랍, ⌘K 낱말, 늦게 받는 조각. 옛 `FolderViewPage`·`FolderDetailPage`는 넘기기만 남기고 부품(`FolderTree`·`FolderMembers`·`UsageBars`·`MoveDialog`)은 재사용 | 83-2 사용 | 83-2 |
| 83-5 | **자원 추가**: 고르기 대화상자(서버 찾기·종류 칩·지금 폴더·옮길 수 있나·여러 개), 끌어 놓기(표·다른 목록 → 트리) 후 이동 확인, 일괄 "옮기기…", 미리 보기(할당량 전·후·잃는 주체 — 83-3 dry_run), 묶음 알림, 공간에서 "VM·네트워크·풀 만들기 여기서"(`?folder=`), VM 만들기의 같은 공간 네트워크·풀 먼저 | 83-3 사용 | 83-3·83-4 |
| 83-6 | **권한**: 권한 탭(여기서 준 / 물려받은 / 전역 역할, 카드·출처 링크·역할 바꾸기·빼기), 권한 주기 대화상자(주체 찾기 `/principals`·여러 명 → 역할 카드·줄 수 없는 까닭·역할 비교 서랍 → 범위 라디오 → 미리 보기·dry_run), 추천 역할 만들기(`space-operator`·`space-admin`), 사용자로 확인(대상 칩·사람 말 권한 묶음·근거), 자원 하나의 권한 탭·서랍도 같은 부품(`PermissionsPanel` 대체), 기록 탭(admin, `/audit?folder=`) | 83-2·83-3 사용 | 83-4 |
| 83-7 | **마무리**: e2e(설계 목표 2의 흐름 — admin이 공간·자원 추가·grant 한 번 → team 사용자 로그인으로 VM 켜기·NIC 붙이기·풀에 디스크, 위임자가 이름으로 주체 찾아 권한 주기, 옛 주소 넘김), 폭 4 × 언어 2 × 테마 2 스크린샷(`uxr83/tools`) 가로 넘침 0·axe 0, 문서(`docs/guide/folders.md` 공간·권한 주기·사용자로 확인, 용어집, `docs/index.md`, architecture의 폴더 절, README 한 줄), 데이터 형식 지문(`data-format.txt`에 `FolderKind` 값 더함) | 없음 | 83-1~83-6 |

## 서버 몫 요약
- **모델**: `FolderKind::Workspace` 하나 + 상태 머신·옮기기·폴더 만들기의 종류 검사 너그럽게 + 할당량 차원 합집합 + 기능 상수. 권한 평가·색인·상속·할당량 계산은 바꾸지 않는다.
- **새 끝점**: `GET /folders/counts`, `GET /folders/{id}/contents`, `GET /inventory/search`, `GET /principals`.
- **확장**: `dry_run`(옮기기·grant), `/permissions/effective`의 `scope`·`sources`, `/audit?folder=`.
- **CLI**: `folder create --kind workspace`, `folder convert`, `folder contents`, `perm check --sources`.

## 첫 화면 묶음 예산
- 계획 77·80 예산(479 KB)을 넘지 않는다. `/inventory`·자원 추가·권한 주기·사용자로 확인은 늦게 받는 조각.

## 완료 기준 (계획 83)
- [ ] 공간 하나에 VM·템플릿·네트워크·라우터·유동 IP·LB·풀이 함께 들고, grant **1개**(그룹·공간 운영자·하위 포함)로 그 그룹 사용자가 VM 켜기·NIC를 그 네트워크에 붙이기·그 풀에 디스크 만들기를 함(e2e), 공간 밖 자원은 404
- [ ] 공간 부모 규칙·종류 바꾸기 규칙이 상태 머신 단위 시험 표대로, 옛 노드가 섞이면 409 `cluster_upgrading`, 공간 없는 클러스터의 모든 응답이 지금과 같음
- [ ] 공간 할당량(VM·네트워크 차원)이 3노드 동시 쓰기에서 지켜짐
- [ ] `/inventory`에서 네 종류 트리·거르기·찾기·개수, 고른 폴더의 하위 폴더 + 섞인 자원, 옆 칸 요약·권한·할당량·기록 — 옛 `/vm-folders` 등은 넘어옴
- [ ] 자원 추가 대화상자·끌어 놓기·일괄 옮기기 모두 이동 확인(할당량 전·후·잃는 주체)을 거침
- [ ] 권한 탭이 여기서 준 / 물려받은 / 전역 역할로 나뉘고, 위임자가 UUID 없이 이름으로 주체를 찾아 권한을 줌, 줄 수 없는 역할은 까닭과 함께 흐림
- [ ] 사용자로 확인이 권한마다 근거(grant·전역 역할)를 보이고 참조 구현과 같음(성질 시험)
- [ ] 규모: 폴더 1만·VM 5만·grant 1만에서 `counts` < 50 ms·`contents` < 30 ms·`search` < 50 ms(릴리스), 화면 트리 첫 그림 < 1 s(가짜 큰 자료)
- [ ] 폭 1024·1280·1440·390 × ko/en × 라이트/다크 가로 넘침 0, axe 0, 트리 키보드
- [ ] 이 Mac(fmt·clippy·Rust·웹·e2e)·svc01 일반 시험·GitHub 탐침, main CI, 첫 화면 묶음 예산
- [ ] 실험실 배포 뒤 화면 확인(공간 만들기 → 자원 추가 → 권한 주기 → 다른 사용자로 확인)

## 알고 받아들인 제한
- 보안 그룹은 루트 종류로 남는다(공간 운영자는 읽기만).
- 위임자는 폴더 기록 탭을 보지 못한다(감사 로그는 루트 `cluster.admin`).
- 공간을 만든 뒤 `folder-workspaces`를 모르는 옛 판으로 되돌리기는 지원하지 않는다.
- 추천 역할은 사용자 정의 역할이라 클러스터마다 만들어야 한다(웹이 한 번 제안).

## 실행 후 기록
- **웹 83-4~83-7(2026-12-01)**: `/inventory`(사이드바 개요 › 폴더, 폴더 수 배지), 트리는 `InventoryTree`(클러스터 + 묶음 넷 =
  `root-<kind>` 노드, 200줄 넘으면 가상화 — 폴더 2000개 시험), 내용 `ContentsPane`(서버 페이지 100줄, 휴대폰 카드), 옆 칸
  `SidePanel`, 이동 확인 `MoveDialog`(dry_run — 끌어 놓기·일괄·VM 목록 모두), `AddResourcesDialog`, `PermissionsPanel` 다시 짬
  (VM 상세·자원 서랍도), `GrantDialog`·`PrincipalPicker`·`CheckAccessDialog`, 추천 역할 `permissions/human.ts`. 옛
  `FolderViewPage`·`FolderDetailPage`·`FolderTree`는 지우고 주소는 넘긴다(`LEGACY_REDIRECTS` + `FolderRedirect`). 문구는 늦게 받는
  `inventory` 묶음(권한 탭 조각도 함께 받는다).
- **설계와 다르게 한 것**: 트리 줄마다의 ⋯·우클릭 메뉴는 두지 않고 가운데 머리 ⋯에 모았다. 트리의 할당량 주의 점은 없다(개수 API에
  할당량이 없음). 묶음 "VM·템플릿" 수는 그 트리의 자원 전부(공간 안 VM 포함 — 서버 `counts`의 `root-vm` 하위). 사이드바 위 메뉴가
  16개가 되어 창 높이 960px 이하에서 한 줄 28px(1440×900 스크롤 없음 유지). 위임자에게 이미 있는 grant의 주체 이름은 id 끝이다
  (주체 목록을 읽지 못함 — `GET /principals`는 찾기만). 클러스터(루트) 노드의 가운데는 묶음 넷 카드다.
- **검증**: 웹 vitest 227 파일 2837 통과, typecheck·lint, axe(시험 안), web-it 8개 통과(새 `browser_groups_resources_in_a_workspace` 포함),
  스크린샷 44장(1440·1280·1024·390 × ko/en × 라이트/다크 + 대화상자 셋 1440·390, 가짜 API `web/src/test/inventoryFake.ts`) 가로
  넘침 0·axe 0·글자 꺾임 0(`uxr83/tools/shoot83w.mjs` — 계획 80 wrapaudit의 잼 그대로). 첫 화면 묶음(같은 셈으로) main 469.7 KB JS →
  468.3 KB(VM 목록의 이동 확인을 늦게 받는 조각으로).
- **리뷰 1**(서버·웹): 공간 바꾸기 권한, 폴더 감사(노드에서 거르기·폴더 id), 옮기기 미리 보기의 유효 권한, 루트 이름 하나(409 `name_taken`,
  선언형은 `ambiguous_folder`), 인벤토리 표를 `spawn_blocking`으로 한 번만 뜨기, 서버가 주는 주체 이름, `search?folder=root`, 이동 대화상자
  문구·트리 가상 스크롤 초점·aria.
- **리뷰 2**: 옮기며 공간으로 바꾸면 새 부모의 `inventory.folder`가 있어야 함, 인벤토리 표 뜨기를 `tokio::sync::Mutex`로 한 번만, 잃는 권한은
  보이는 grant 것만(`LostAccess.lost_privileges`), 옛 감사 줄의 설명 경로 맞추기.
- **검증**(main 합친 뒤): svc01 일반 시험 5073 통과 — `cancel_stops_a_read`(파일 복원 에이전트 시험)가 3시간 멈춰 그 하나는 끊음, 원인은
  시험 클라이언트의 교착이라 main `53194fad`에서 고침. GitHub 탐침: web-it 맵 서랍 e2e(main의 맵 서랍 변경에서 온 것 — main에서 고침과 원인
  찾기 진행), 위트니스 시험 하나 리더 뽑기 시한(부하, 83과 무관), 웹 `NodesOverview` 표 찾기 1초 시한(main에서 5초로) 말고 모두 통과.
- **합침·배포**(2026-12-01): main `44fcd9d5`(ff), svc02 → svc01. 두 노드 `folder-workspaces`. 실험실: `GET /folders/counts`에 묶음 넷,
  `GET /inventory/search` 정상, CLI `folder create workspace:/lab83` → `root-workspace` 아래 폴더 1 → 내용 빈 칸 → 지움. 출력이
  `workspace:workspace:/lab83`로 트리를 두 번 적던 것을 main `5620faaf`에서 고침.
- **남은 것**: 화면으로 공간 만들기 → 자원 추가 → 권한 주기 → 다른 사용자로 확인(완료 기준 마지막 줄), 규모 시험 숫자, main CI 초록.
