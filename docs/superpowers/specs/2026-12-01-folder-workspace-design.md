# 폴더·권한 통합 화면 (설계) — 계획 83

상위: `2026-11-18-folders-permissions-quotas-2fa-design.md`(계획 62 — 종류별 폴더 트리·grant 합집합·폴더 할당량), `2026-11-30-ui-renewal-design.md`(계획 80 — 정보 구조·시각 언어). 계획 62가 **서버 모델**(폴더·grant·상속·할당량)을 만들었고 웹은 그것을 목록 화면마다 흩어 붙였다. 계획 83은 **"팀에 자원을 묶어 주고 권한을 한 번에"**를 한 화면에서 하게 한다. 그러려면 화면만으로는 모자라 서버 모델을 조금 넓힌다(§3 결정).

시안(정적 HTML, 커밋하지 않음): scratchpad `uxr83/mock/src/inventory.html`(쿼리 `?dlg=add|grant|check`, `?theme=dark`), 스크린샷 `uxr83/mock/inventory-{1440,1024,390}-*.png`·`inventory-dlg{add,grant,check}-*.png`, 찍는 도구 `uxr83/tools/shoot.cjs`. 시각 언어는 계획 80 토큰(`uxr80/mock/src/shared.css`) 그대로다.

## 사용자 요청 (2026-12-01, 원문)

> 폴더 개념이 VMware처럼 폴더에 자원을 추가하고 권한을 줄 수 통합화면이 필요하네.

읽은 뜻: (1) 폴더를 **한 화면**에서 다룬다(지금은 VM·네트워크·스토리지 화면마다 "폴더 보기"가 따로다). (2) 그 화면에서 폴더에 **자원을 넣는다**(지금은 목록에서 끌어 놓거나 "폴더로 옮기기" — 폴더 쪽에서 "추가"하는 길이 없다). (3) 같은 화면에서 **권한을 준다**(지금도 폴더 상세의 "권한" 탭이 있지만 위임자는 사용자 id를 손으로 넣는다). 기준 흐름: **"팀 A에 VM·네트워크·스토리지를 묶어 주고 권한을 한 번에"**.

## 1. 지금 동작 (main 50a81126, 코드 근거)

### 1.1 서버

| 면 | 지금 | 근거 |
|---|---|---|
| 폴더 모델 | `Folder` = `FolderSpec { name, kind: FolderKind, parent, quota }`. `FolderKind`는 `Vm`·`Network`·`Storage` 셋, **부모는 같은 종류**여야 한다. 깊이 ≤ 16, 클러스터 전체 폴더 ≤ 10 000(`MAX_FOLDERS`), 형제 이름은 대소문자 무시로 하나 | `crates/orbivisor-types/src/folder.rs`, 상태 머신 `crates/orbivisor-cluster/src/folders.rs` 142~190행(`FolderKind::of(kind)` 비교, `p.kind != new.kind`) |
| 무엇이 드나 | VM 트리: `Vm`(템플릿 포함). 네트워크 트리: `Network`·`Router`·`FloatingIp`·`LoadBalancer`·`NetworkMigration`. 스토리지 트리: `StoragePool`. 볼륨·백업·스냅샷은 폴더가 없고 주인(VM·풀)을 따른다 | `FolderKind::member_kinds`, `authz/owners.rs` |
| API | `GET|POST /folders(?kind=)` 평면 목록(볼 수 있는 것만, 부모를 못 보면 맨 위), `GET|PATCH|DELETE /folders/{id}`, `POST /folders/{id}/members {items:[{kind,key}]}`(일괄·항목마다 결과, `root`=트리 맨 위), `GET /folders/{id}/usage` | `crates/orbivisor-api/src/folders.rs` |
| 옮기기 | 항목마다 원본 리소스의 `inventory.move` + 대상 폴더의 `inventory.move`, **다른 트리면 400** `"vm cannot go in a network folder"`, VM은 할당량 사전 확인·전용 CPU면 `vm.dedicated`. `PUT /vms/{key}`로 `folder`를 바꾸면 400 | `folders.rs` `move_one` 420~525행 |
| 권한 | grant = (사용자·그룹, 역할, 대상 루트·폴더·객체, `propagate` 기본 참). 유효 권한 = 전역 역할(루트 암묵 grant) ∪ 닿는 grant의 **합집합**(거부 없음). `propagate` 거짓 폴더 grant는 폴더 자체에만. 위임: 대상의 `permission.modify` + 역할 ⊆ 내 유효 권한 | `orbivisor-types/src/authz_eval.rs` `effective`, `authz.rs` `GrantSpec`, 계획 62 설계 §6 |
| 역할 | 내장 `admin`·`operator`·`viewer`(= 전역 `Role`), 사용자 정의 `AccessRole { privileges }`. 권한 29개(`vm.*`·`backup.*`·`storage.*`·`network.*`·`inventory.*`·`permission.modify`·…) | `authz.rs` `Privilege::ALL` |
| 권한 조회 | `/permissions/mine`(내 색인 층), `/permissions/effective?user=&object=`(권한 + 근거 grant 목록, 남의 것은 대상 `permission.modify`), `/permissions/who?object=`(닿는 grant + 전역 역할 사용자 — 루트 admin에게만) | `crates/orbivisor-api/src/permissions.rs` 1017~1252행 |
| 할당량 | VM 폴더: vCPU·메모리·디스크·VM 수·전용 vCPU·백업 바이트. 네트워크 폴더: 라우터·유동 IP·네트워크·LB. 스토리지 폴더: 없음. 하위 트리 합, 할당량 있는 모든 조상을 지킴, Raft 안 확인(늘릴 때만 거절) | `FolderKind::quota_dimensions`, `orbivisor-types/src/quota.rs`(조상 걷기는 **종류를 보지 않는다**) |
| 감사 | 폴더·grant 쓰기는 `detail`에 `folder move vm web -> /teamA`, `grant add group:team-a operator on /teamA`. `GET /audit`은 루트 `cluster.admin`, 거르기는 `user`·`node`·`action`(동작·경로 부분 문자열)뿐 | `audit.rs` `AuditParams` |

### 1.2 웹 — 흩어진 곳

| 화면 | 주소 | 하는 일 | 코드 |
|---|---|---|---|
| VM 목록의 "폴더" 보기 | `/vm-folders?folder=&deep=1` | 왼쪽 트리 + 그 폴더의 VM, 끌어 놓기 옮기기, 새 폴더 | `web/src/folders/FolderPages.tsx` `FolderViewPage` |
| 스토리지 › 풀의 "폴더" 보기 | `/storage-folders` | 같은 틀, 풀만 | 같은 파일 |
| 네트워크의 "폴더" 보기 | `/network-folders` | 같은 틀, 네트워크 + 라우터·유동 IP·LB(따로 읽음 `useNetworkExtras`) | 같은 파일 |
| 폴더 상세 | `/{vm,network,storage}-folders/:id?tab=contents|quota|permissions` | 내용·할당량(VM·네트워크)·권한 탭 | `FolderDetailPage` |
| 객체 권한 | VM 상세 "권한" 탭, 네트워크·풀·라우터·유동 IP·LB 행의 방패 단추 → 서랍 | 내 권한 배지 + 닿는 grant 표 + 더하기 | `permissions/PermissionsPanel.tsx`, `PermissionsSheet.tsx` |
| 모든 grant | 관리 › 사용자·권한 › 권한 `/settings/permissions` | 전체 grant 표(admin) | `permissions/SettingsPermissionsPage.tsx` `GrantsPage` |
| 역할·그룹 | `/settings/roles`·`/settings/groups` | 사용자 정의 역할·그룹 | 같은 파일 |
| 사이드바 | 가상 머신·스토리지·네트워크 항목의 `folder` 모양(목록 오른쪽 위 전환) | — | `web/src/layout/nav.ts` 116·158·173행 |

**문제(진단)**

| # | 본 것 |
|---|---|
| P1 | "팀 A"를 만들려면 VM 폴더·네트워크 폴더·스토리지 폴더를 **세 화면에서 따로** 만들고, grant를 **세 번** 준다(같은 그룹·같은 역할). 계획 62 설계 §5도 "대가로 A팀 VM + A팀 네트워크는 grant 둘"이라고 적었다. 이름이 같아도 서버에는 아무 연결이 없어 하나를 옮기거나 지우면 어긋난다. |
| P2 | 폴더 쪽에서 "자원 추가"가 없다. 넣으려면 목록 화면으로 가서 고르고 끌어 놓거나 "폴더로 옮기기"를 고른다. 옮기면 권한이 바뀐다는 안내도 없다. |
| P3 | 권한 표가 "여기서 준 것"과 "물려받은 것"을 한 표에 섞고 "출처" 열 글자로만 가른다. 전역 역할 사용자가 맨 위에 섞인다. |
| P4 | 위임자(폴더 `permission.modify`만 가진 팀 관리자)는 사용자·그룹 목록을 못 읽어 **UUID를 손으로 넣는다**(`AddGrantDialog` — `typed = !admin`). |
| P5 | "alice가 여기서 뭘 할 수 있나"는 `/permissions/effective?user=alice`가 있는데 화면이 없다(내 권한 배지만 보인다). |
| P6 | 폴더 트리는 종류마다 따로 그려져 "클러스터 전체에 어떤 폴더가 있나"를 볼 곳이 없다. 폴더별 자원 수도 없다. |

### 1.3 VMware vSphere와 견줌 ([F] 쪽을 읽음, [S] 검색 요약, [기억] 확인 못 함)

| | vSphere 8 / VCF 9 Client | Orbivisor 지금 | 계획 83 |
|---|---|---|---|
| 인벤토리 | 보기 넷(호스트·클러스터 / VM·템플릿 / 스토리지 / 네트워킹), 폴더는 **보기마다 종류가 정해진다**(VM 폴더에 데이터스토어를 넣을 수 없다) [기억] | 트리 셋, 화면 셋 | 한 화면, 트리 셋 + **섞는 "공간"** |
| 권한 주기 | 객체 고르기 → Permissions 탭 → Add → 사용자·그룹 찾기 → 역할 → **Propagate to children**(기본 꺼짐) [S] vSphere 8.0 Security 안내서 "Add a Permission to an Inventory Object" 절(검색 요약), 7.0판 https://docs.vmware.com/en/VMware-vSphere/7.0/com.vmware.vsphere.security.doc/GUID-A0F6D9C2-CE72-4FE5-BAFC-309CFC519EC8.html | 같은 순서, `propagate` 기본 **켜짐** | 같은 순서, 기본 켜짐 유지 + 미리 보기 |
| 상속 | 자식은 부모의 propagate 권한을 받고 **자식에 직접 건 것이 부모를 덮는다**(거부 가능) [S] https://knowledge.broadcom.com/external/article/380445 | 합집합(덮지 않음, 거부 없음) | 그대로(계획 62 결정) |
| 표 | Permissions 탭 열: User/Group · Role · Defined in("This object"·"This object and its children"·상위 객체 이름·Global Permission) [기억] | 주체·역할·출처 한 표 | **여기서 준 것 / 물려받은 것 / 전역 역할** 세 묶음 |
| 묶음에 여러 종류 | 폴더는 못 함. 여러 종류를 한 팀에 묶는 것은 VCF Automation·Cloud Director의 Project·Organization VDC(별도 제품) [기억] | 못 함 | **공간**(§3) |
| 견줄 다른 것 | Proxmox VE 리소스 풀: **VM·컨테이너와 스토리지를 한 풀에**, 권한은 `/pool/<이름>` 한 경로, 스토리지를 풀에 넣지 않으면 풀 사용자가 VM을 못 만든다 [S] https://pve.proxmox.com/wiki/User_Management · Nutanix Prism Central Projects: 사용자·그룹 + 역할, VM·서브넷, 프로젝트별 할당량 [S] https://www.nutanix.com/tech-center/blog/nutanix-projects-key-capabilities-and-benefits | | Proxmox 풀·Nutanix 프로젝트 쪽이 사용자 말("폴더에 자원을 추가하고 권한")과 맞다 |

**가져올 것**: (1) 왼쪽 트리 · 가운데 내용 · 권한 탭(vSphere 틀), (2) 권한 주기 = 주체 → 역할 → 전파(vSphere 순서), (3) "Defined in"처럼 근거를 보이되 묶음으로 갈라 더 읽기 쉽게, (4) 한 묶음에 여러 종류(Proxmox 풀·Nutanix 프로젝트) — 팀에 권한 한 번.

## 2. 목표와 수용 기준

1. **한 화면.** 사이드바 "개요 › 폴더"(`/inventory`) 하나에서 모든 종류의 폴더 트리를 보고, 고른 폴더의 하위 폴더·자원(종류 섞어)과 권한·할당량·요약·기록을 본다. 옛 `/vm-folders`·`/network-folders`·`/storage-folders`(상세 포함)는 `/inventory?…`로 넘긴다.
2. **팀 하나 = 폴더 하나 = grant 하나.** "새 공간 team-a → 자원 추가(VM 2·네트워크 1·풀 1) → 권한 주기(그룹 team-a-ops, 공간 운영자, 하위 포함)"가 **대화상자 셋, grant 1개**로 끝나고, team-a-ops 사용자가 그 VM을 켜고, 그 네트워크에 NIC를 붙이고, 그 풀에 디스크를 만든다(e2e).
3. **자원 추가.** 폴더 쪽 "자원 추가" 고르기 대화상자(찾기·종류 칩·여러 개·옮길 수 있나 열), 목록 → 트리 끌어 놓기, 키보드 대안. 옮기기 전에 **할당량 전·후**와 **권한이 바뀌는 사람**을 보인다.
4. **권한 탭.** 여기서 준 것 / 물려받은 것(출처 폴더 링크) / 전역 역할(접힘) 세 묶음. 위임자도 이름으로 사용자·그룹을 찾는다(UUID 입력 없음).
5. **미리 보기.** 권한 주기 전에 "누가 · 무엇에(종류별 개수) · 새로 생기는 권한", 그리고 "사용자로 확인"이 그 사용자의 유효 권한을 근거 grant와 함께 보인다.
6. **규모.** 폴더 10 000 · VM 5만 · grant 1만에서 트리 첫 그림 < 1 s, 폴더 열기 < 300 ms(서버 페이지), 브라우저가 전체 VM 목록을 받지 않고도 동작.
7. **안 깨짐.** 계획 80 기준: 1024·1280·1440·390, ko/en, 라이트/다크, 가로 넘침 0, axe 0, 트리 `role="tree"` 키보드.

## 3. 결정 — 종류별 트리 vs 섞는 폴더

| | (A) 종류별 트리 유지 + 통합 화면 | (B) 종류를 섞는 폴더 | (C) 통합 화면 먼저 + 나중에 섞기 |
|---|---|---|---|
| "팀 A에 VM·네트워크·스토리지 + 권한 한 번" | **안 됨** — 폴더 셋·grant 셋. 화면이 "세 폴더를 한 번에 만들고 grant 셋을 보내는" 꾀를 쓸 수 있지만 서버에 연결이 없어 하나만 옮기거나 지우면 어긋나고, 할당량도 셋으로 갈린다 | **됨** — 폴더 하나에 넣고 grant 하나 | 첫 단계는 (A)와 같고, 섞기가 올 때까지 사용자 말을 못 채운다 |
| 서버 변경 | 없음(조회 API만) | `FolderKind`에 값 하나 + 상태 머신·옮기기의 "같은 종류" 검사 너그럽게 + 할당량 차원 합집합 | (A) 다음 (B) — 화면을 두 번 고친다(트리·고르기·폴더 고르기 상자) |
| 권한 의미 | 바뀌지 않음 | **바뀌지 않음** — 평가(`authz_eval::effective`)·색인·할당량 조상 걷기가 이미 폴더 종류를 보지 않는다. 바뀌는 것은 "어느 폴더에 들 수 있나" 검사뿐 | 같음 |
| 옛 노드·자료 | 없음 | 새 기능 상수 뒤(모든 노드가 알 때만 공간 만들기), 있는 폴더는 그대로 | 같음 |

**고른 안: (B)를 이 계획에서 통합 화면과 함께** — 즉 (C)의 "나중"을 당겨 한 계획에 넣는다. 까닭:

1. 사용자 기준 흐름(팀에 묶고 권한 한 번)은 서버에 "여러 종류를 담는 하나의 묶음"이 있어야만 참이 된다. (A)의 화면 꾀는 첫날은 그럴듯하지만 옮기기·지우기·할당량에서 셋이 갈라진다(P1이 그대로 남는다).
2. 서버 변경이 작다. 권한 평가·상속·색인·할당량 계산이 **이미 종류와 무관**하고(§1.1 근거), 종류를 보는 곳은 `orbivisor-cluster/src/folders.rs`의 "리소스의 폴더 종류 = 트리"(155행)·"부모 같은 종류"(187행), API `move_one`의 "같은 트리"(430행), 폴더 만들기의 부모 검사, `FolderSpec::validate`·`quota_dimensions` 정도다.
3. 계획 62가 섞지 않은 까닭(§5 — 영역마다 화면이 따로, 할당량은 VM 트리만)은 계획 80·83으로 약해졌다: 통합 화면이 생기고, 할당량은 계획 66·67에서 네트워크 차원도 얻었다. 종류별 트리를 **없애지 않으므로** VM 영역·네트워크 영역의 기존 화면·CLI·자동화는 그대로 돈다.
4. 화면을 한 번만 짠다. (C)처럼 나누면 트리·자원 고르기·폴더 고르기 상자를 섞기 전·후로 두 번 고친다.

**(B)의 모양 — "공간(Workspace)"**

- `FolderKind::Workspace`(직렬화 `"workspace"`, 화면 이름 ko **공간** / en **Workspace**, 아이콘 격자). 종류 셋은 그대로 둔다(**종류 넷**).
- 담는 것: 세 트리의 `member_kinds` 합집합(VM·템플릿, 네트워크·라우터·유동 IP·LB·네트워크 옮기기, 스토리지 풀). 리소스는 **자기 트리 종류의 폴더 또는 공간**에 든다.
- 부모 규칙: 공간의 부모는 공간 또는 없음(루트). 종류 폴더의 부모는 **같은 종류 또는 공간**(공간 `team-a` 아래 VM 폴더 `legacy`를 둘 수 있다 — 팀 안에서 VM만 다시 나눌 때). 공간이 종류 폴더 아래에 들 수는 없다(종류 트리가 섞이지 않게).
- 바꾸기: 종류 폴더를 공간으로 바꾸는 `PATCH {kind:"workspace"}`는 **부모가 루트나 공간일 때만**(위에서부터 하나씩 바꾸면 새 부모 규칙을 늘 지킨다). 담긴 리소스·하위 폴더·grant·할당량은 그대로 유효하다(공간은 모든 종류를 받고, 할당량 차원은 상위 집합). 공간 → 종류 폴더 되돌리기는 담긴 것이 그 종류뿐이고 자식이 공간이 아닐 때만.
- 할당량 차원: VM 차원 ∪ 네트워크 차원(`QuotaDimension` 10개). 계산은 지금 그대로(하위 트리 합, 할당량 있는 모든 조상).
- 루트: 공간 트리에도 보이지 않는 루트가 있고 `GrantTarget::Root`가 모든 트리의 조상인 것은 그대로다.
- 이름: 리소스 이름 표가 종류 전체에서 하나인 것은 그대로(공간 이름도 화면 이름이 `spec.name`, 리소스 이름은 id). 형제 키 `sibling_key`의 루트 부분은 `root-workspace`.
- 바꾸지 않는 것: 거부 규칙 없음(합집합), 볼륨·백업·보안 그룹 폴더 없음(주인을 따름 — 보안 그룹은 루트 종류로 남는다, §12 위험).

## 4. 정보 구조

```
┌ 사이드바 ─┐┌ 폴더 ───────────────────────────────────────────────────── [새 공간] ┐
│ 개요       ││┌ 트리 264px ──────┐┌ 내용 ───────────────────────────┐┌ 옆 칸 372px ───────┐│
│  대시보드   │││[🔍 폴더·자원 찾기 /]││ 공간 › team-a                    ││ 요약│권한│할당량│기록 ││
│ ▶폴더 38   │││[모두|공간|VM|네트|스토]││ team-a  [공간] [+자원 추가][새 폴더]⋯││[👁 사용자로 확인…]   ││
│  경보·작업 │││ ▾ 클러스터(루트)    ││ 38 VM · 8 네트워크 · 1 라우터 · 2 풀││ 여기서 준 권한 2 [+권한 주기]│
│ 가상 머신  │││ 공간               ││ · 3 하위 폴더 · 4 권한             ││ ┌ team-a-ops 그룹  공간 운영자┐│
│ …         │││ ▾ ▦ team-a     54  ││[모두54|VM38|템플릿3|네트8|스토2] [하위 포함]││ │이 폴더와 하위 · VM 38…에 닿음││
│           │││    ▸ ▦ prod    31  ││[✓ 2개 고름  옮기기… 권한 보기 ⋯]   ││ └──────────────────────┘│
│           │││    ▸ ▦ dev     17  ││ □ 이름↑        종류      상태·요약   ││ 물려받은 권한 1          │
│           │││      🗀 legacy  6  ││ □ ▦ prod       공간      VM 24…     ││ ┆ auditors 그룹  보기    ┆│
│           │││ ▸ ▦ team-b     42  ││ □ 🗀 legacy     VM 폴더   VM 6       ││ ┆ 루트에서 · 클러스터(루트)┆│
│           │││ VM·템플릿          ││ ■ 🖥 a-gateway  VM       ●실행 svc02 ││ 전역 역할 3명 ▸          │
│           │││ ▸ 🗀 infra      22  ││ □ ⧉ a-rocky10   템플릿    40 GiB     ││ 할당량  vCPU 92/128 ▬▬▬▭ │
│           │││ 네트워크 · 스토리지 풀││ □ ⛓ a-lan      네트워크   OVN …      ││        유동 IP 4/4 ▬▬▬▬(주의)│
│           ││└──────────────────┘└────────────────────────────────┘└──────────────────┘│
└───────────┘└──────────────────────────────────────────────────────────────────────────┘
```
(시안 `inventory-1440-light.png`. 1024~1279는 옆 칸이 내용 아래로, 390은 트리가 "폴더 고르기" 서랍이 되고 내용 → 옆 칸 차례 — `inventory-1024-light.png`·`inventory-390-light.png`)

### 4.1 사이드바·주소

- "개요" 묶음에 **폴더**(`/inventory`, 아이콘 folder, 개수 = 볼 수 있는 폴더 수)를 대시보드 다음에 둔다. 폴더는 VM·인프라를 가로지르므로 어느 한 영역 아래가 아니다. 권한: 어떤 폴더든 하나 볼 수 있거나 루트 `system.read`.
- 주소: `/inventory?folder=<id>&kind=<거르기>&deep=1&tab=permissions&q=`. 상세 주소를 따로 두지 않고 고른 폴더가 주소에 남는다(뒤로 가기·링크 공유). 루트는 `folder` 없음.
- 넘기기(`LEGACY_REDIRECTS`): `/vm-folders` → `/inventory?kind=vm`, `/vm-folders/:id?tab=x` → `/inventory?folder=:id&tab=x`, 네트워크·스토리지 같음. VM·스토리지·네트워크 목록 오른쪽 위의 "폴더" 전환(`nav.ts` `folder`)은 그 거르기로 `/inventory`를 연다. ⌘K: "폴더", "공간", 옛 낱말 "VM 폴더·네트워크 폴더·인벤토리·Permissions".

### 4.2 왼쪽 트리

- 맨 위 "클러스터 (루트)"(루트 grant·전역 역할을 보는 자리), 그 아래 묶음 이름표 **공간 · VM·템플릿 · 네트워크 · 스토리지 풀**(계획 80 사이드바 이름표 모양). 비어 있는 묶음은 감춘다.
- 거르기 칩 `모두 | 공간 | VM | 네트워크 | 스토리지`: VM을 고르면 VM 트리 + VM을 담은 공간만(공간은 하위 VM 수가 0이면 흐리게).
- 찾기(`/`): 폴더 경로·이름 부분 일치(대소문자 무시) → 맞는 폴더와 조상만 펼쳐 보임. 자원 이름을 넣으면 "자원: a-db-01 → /team-a/prod" 줄을 아래에 보여 누르면 그 폴더를 열고 줄을 강조(§8 `GET /inventory/search`).
- 노드 줄: 펼침 ▸ · 아이콘(공간=격자·브랜드 색, 종류 폴더=폴더) · 이름 · 오른쪽 **하위 포함 자원 수**(§8 `counts`). 할당량 초과면 주의 점, grant가 직접 걸린 폴더는 작은 방패(누가 어디에 권한을 받았는지 트리에서 보인다).
- 키보드: 계획 62 `FolderTree`(`role="tree"`, 화살표·Home·End·타자 찾기) 그대로. 1000개 넘으면 가상화(지금 구현 재사용), 처음에는 맨 위 두 단계만 펼침.
- 끌어 놓기 대상(점선 강조 + 안 되는 까닭 툴팁: "VM은 네트워크 폴더에 들 수 없습니다", "team-b의 옮기기 권한이 없습니다").
- 우클릭·⋯ 메뉴: 새 하위 폴더 · 이름 바꾸기 · 옮기기 · 공간으로 바꾸기 · 권한 주기 · 할당량 · 지우기(비었을 때).

### 4.3 가운데 내용

- 머리: 이동 경로(공간 › team-a), 이름, 종류 배지, 단추 **자원 추가**(`inventory.move`가 있을 때) · **새 폴더**(`inventory.folder`) · ⋯(VM 만들기 여기서 · 이름 바꾸기 · 옮기기 · 공간으로 바꾸기 · 지우기).
- 요약 줄: 종류별 수(하위 포함) · 하위 폴더 수 · 권한 수.
- 종류 칩(개수 붙음) + "하위 포함" 전환 + 찾기. 표: **하위 폴더가 먼저**(굵게, 누르면 그 폴더로), 그다음 자원. 열: 고르기 · 이름(종류 아이콘) · 종류 · 상태·요약(VM: 상태 칩·노드·vCPU·메모리 / 네트워크: 종류·CIDR / 풀: 종류·사용) · ⋯. "하위 포함"이면 "폴더" 열이 붙는다. 이름을 누르면 그 자원 상세(지금 주소), 상세가 없는 종류는 권한 서랍(지금 `PermissionsSheet`).
- 여러 개 고르면 계획 80 일괄 막대: **옮기기…**(폴더 고르기 대화상자, 지금 `MoveDialog` 확장), **권한 보기**(고른 것의 유효 권한 비교 — 하나면 그 자원 권한 서랍), VM만 골랐으면 켜기·끄기도.
- 페이지: 서버 페이지(§8 `contents`, 100줄씩, 끝까지 스크롤하면 다음). 빈 폴더: "아직 자원이 없습니다 — 자원 추가 · VM 만들기 · 하위 폴더".

### 4.4 옆 칸 탭

| 탭 | 내용 |
|---|---|
| 요약 | 경로, 종류, 만든 때, 종류별 수, 할당량 막대(있으면), 직접 건 grant 수, 최근 변경 3줄(admin) |
| **권한** | §6. 기본 탭(폴더를 처음 열 때 `permission.modify`가 있으면 권한, 없으면 요약) |
| 할당량 | 공간·VM·네트워크 폴더. 차원마다 사용/상한 막대(계획 80 할당 색) + "묶는 조상"(부모가 더 빡빡하면 "/team-a가 묶음"), 바꾸기는 부모의 `inventory.quota`(지금 `QuotaDialog`·`NetworkQuotaDialog`를 공간에서는 한 대화상자로) |
| 기록 | §7 |

## 5. 자원 추가

**흐름 1 — 고르기 대화상자** (`inventory-dlgadd-1440-light.png`)

1. 폴더 머리 "자원 추가" → 대화상자 "team-a에 자원 추가". 찾기(이름·IP·태그), 종류 칩(이 폴더가 받는 종류만: 공간이면 전부, VM 폴더면 VM·템플릿), "폴더: 어디든 | 루트만 | 고른 폴더" 거르기.
2. 표: 고르기 · 이름 · 종류 · **지금 폴더** · **옮길 수 있나**(가능 / 권한 없음 — 원본 `inventory.move` / 다른 종류 / 이미 여기). 안 되는 줄은 고를 수 없고 까닭 툴팁. 결과는 서버 찾기(§8 `search`, `movable_to=` 붙여 서버가 판정) — 브라우저가 전체 목록을 받지 않는다.
3. 아래 미리 보기: "3개 고름 — VM 2 · 네트워크 1", **할당량 전·후**(넘으면 빨강·옮기기 막음 — 서버 사전 확인과 같은 셈, §8 `dry_run`), **권한이 바뀌는 사람**("a-db-02를 보던 infra-ops 그룹은 더 이상 이 VM을 보지 못합니다" — 원본 쪽에서 닿던 grant 중 대상 쪽에 없는 주체).
4. "3개 옮기기" → `POST /folders/{id}/members`(지금 API, 항목마다 결과) → 계획 61 묶음 알림(성공 n · 실패 m, 실패 줄 까닭).

**흐름 2 — 끌어 놓기**: 가운데 표(여러 개 고른 채로)나 다른 화면의 목록 행을 왼쪽 트리 노드에 놓는다(지금 HTML5 DnD 재사용). 놓으면 바로 옮기지 않고 **이동 확인**(흐름 1의 3번 미리 보기만 담은 작은 대화상자, "다시 묻지 않기"는 두지 않는다 — 권한이 바뀌는 일이라서). 같은 폴더 안 끌기는 무시.

**흐름 3 — 키보드·휴대폰**: 일괄 막대 "옮기기…" → 폴더 고르기(트리 + 찾기) → 같은 확인.

**만들 때 바로 넣기**: 폴더에서 "VM 만들기 여기서"(지금 `/vms/-new?folder=`), 공간에서는 네트워크·풀 만들기도 `?folder=`를 받게 한다(만들기 API는 이미 `spec.folder`를 받는다). VM 만들기의 네트워크·풀 고르기는 **같은 공간의 것을 먼저**(묶음 "team-a의 네트워크").

## 6. 권한 주기와 미리 보기

### 6.1 권한 탭 (`inventory-1440-light.png` 오른쪽)

- **사용자로 확인…** 줄(§6.3).
- **여기서 준 권한 n** — 이 폴더가 대상인 grant. 카드: 주체(사용자 원형·그룹 각진 아바타 + "그룹"), 역할, 아래 줄 "이 폴더와 하위 · VM 38 · 네트워크 8 · 풀 2에 닿음" 또는 "이 폴더 자체만". 그룹은 펼쳐 구성원(admin) · 연결된 외부 그룹. ⋯: 역할 바꾸기(= 새 grant 더하고 옛 것 빼기, 한 확인), 빼기(자기 근거면 이름 쳐서 확인 — 지금 `revokesSelf`).
- **물려받은 권한 n** — 조상에 propagate로 건 것. 점선 카드, "루트에서 · /team-a에서" 링크(누르면 그 폴더의 권한 탭). 여기서는 빼지 않는다(출처로 가서).
- **전역 역할 n명** — 접힘(admin에게만, 지금 `who.users`).
- 맨 위 단추 **권한 주기**(`permission.modify`). 자원 하나(VM 등)의 권한 탭·서랍도 같은 부품을 쓴다(그때 "물려받은"에 폴더 경로가 보인다).

### 6.2 권한 주기 대화상자 (`inventory-dlggrant-*.png`)

한 화면 세 칸(단계 넘기기 없이 위에서 아래로):

1. **누구에게** — 사용자·그룹 찾기 상자(2자 이상, 이름·표시 이름, 그룹이 위). 여러 명 칩. 위임자도 찾는다(§8 `GET /principals`). 외부(LDAP·OIDC) 그룹은 "그룹에 연결된 외부 그룹" 표시.
2. **어떤 역할** — 역할 카드(이름 + 한 줄 요약 = 권한 묶음을 말로). 내가 이 대상에서 줄 수 없는 역할은 흐림 + "내가 가진 권한보다 넓어 줄 수 없음"(지금 `grantable`). "역할 비교 ▸" = 권한 × 역할 체크 표 서랍. "+ 새 역할"(admin).
   - **추천 역할 둘**: 공간을 쓰는 흐름이 내장 셋(admin·operator·viewer)만으로는 어긋난다(operator는 네트워크 붙이기·풀 할당은 되지만 폴더 정리·위임이 없고, admin은 클러스터 전체). 그래서 웹이 처음 공간을 만들 때 admin에게 "추천 역할 만들기"를 제안해 **사용자 정의 역할**로 만든다(서버 내장 역할은 늘리지 않음 — 전역 `Role`과 동치 시험을 건드리지 않게):
     - **공간 운영자** `space-operator`: `system.read`·`alert.read`·`vm.create`·`vm.delete`·`vm.config`·`vm.power`·`vm.console`·`vm.snapshot`·`vm.clone`·`vm.migrate`·`backup.create`·`backup.restore`·`storage.allocate`·`network.assign`
     - **공간 관리자** `space-admin`: 운영자 + `inventory.folder`·`inventory.move`·`permission.modify`·`network.config`·`backup.delete`(할당량 `inventory.quota`는 넣지 않는다 — 자기 상한을 올리지 못하게, 계획 62 §6.5)
3. **어디까지** — 라디오 "team-a와 그 아래 전부(하위 폴더 3, 나중에 추가하는 자원 포함, 권장)" / "team-a 폴더 자체만(폴더 이름·권한 보기에만)". 자원 하나가 대상이면 이 칸이 없다.

아래 **미리 보기**: "team-a-devs(4명)·mlee가 VM 38 · 템플릿 3 · 네트워크 8 · 라우터 1 · 풀 2에 공간 운영자를 받습니다. mlee에게 새로 생기는 권한: …(이미 있는 것은 괄호)". 숫자는 §8 `counts`, 새로 생기는 권한은 주체마다 `/permissions/effective` 지금 값과의 차(주체가 5명 이하일 때만 개인별, 넘으면 생략). 서버 `dry_run`으로 위임 거절을 미리 받아 단추 옆에 보인다.

"권한 n개 주기" → 주체마다 `POST /grants`(지금 API). 일부 실패는 묶음 알림.

### 6.3 사용자로 확인 (`inventory-dlgcheck-1440-light.png`)

- 사용자 하나 고르기 → "alice가 team-a에서 할 수 있는 것". 대상 전환 칩: **team-a 안 자원**(기본) / **폴더 자체**(propagate 거짓 grant가 여기만 닿는 차이).
- 권한을 사람 말로 묶어(보기 · VM 켜기·끄기 · 콘솔 · 스냅샷 · 만들기 · 지우기 · 설정 · 네트워크 붙이기 · 풀에 디스크 · 옮기기 · 폴더 · 권한 주기 · 할당량) ✓/– 로, ✓ 옆에 근거("team-a-ops(그룹) · 공간 운영자", "전역 역할 operator", "/ 루트에서"). 아래 한 줄 풀이: "alice의 전역 역할은 없음입니다. 위 권한은 모두 그룹 team-a-ops에서 옵니다."
- 권한: 자기 자신은 누구나, 남은 그 폴더의 `permission.modify`(지금 `/permissions/effective` 규칙). 자원 행의 ⋯ "사용자로 확인"도 같은 대화상자.
- 서버 몫: 권한마다 근거 grant(§8). 지금 응답은 권한 목록과 닿는 grant 목록을 따로 준다 — 웹이 역할 권한으로 짝을 맞출 수 있지만 사용자 정의 역할을 위임자가 다 읽을 수 있는지와 전역 역할 근거를 같이 주려면 서버가 짝을 주는 것이 맞다.

## 7. 감사·기록

- 쓰기는 지금처럼 감사 로그에 남는다. 새 감사 설명: `folder create workspace /team-a`, `folder convert /team-a -> workspace`, `grant add group:team-a-ops space-operator on /team-a (propagate)`, 옮기기는 지금 형식(`folder move vm a-db-01, network a-backend -> /team-a`).
- **기록 탭**(admin — 감사 로그 읽기는 루트 `cluster.admin` 그대로): 이 폴더(와 하위)에 관한 감사 줄 — 폴더 쓰기, 이 폴더가 대상인 grant, 이 폴더로/에서 옮기기. 서버에 `GET /audit?folder=<id>` 거르기를 더한다(§8). 위임자에게는 탭이 없다(폴더별 감사 읽기 권한은 계획 62 §16 그대로 나중).
- 변경 기록(`/history`, Raft 리비전)에서 폴더·grant 종류를 고르면 같은 내용을 리비전 단위로 본다(지금 그대로).

## 8. 서버 API (필요분)

| 필요 | 지금 | 결정 |
|---|---|---|
| 섞는 폴더 | 없음 | **`FolderKind::Workspace`** + 기능 상수 `folder-workspaces`(`FEATURES` 끝, 옛 노드가 섞이면 만들기·바꾸기 409 `cluster_upgrading`). 상태 머신 `folders.rs`: 리소스는 트리 종류 폴더 또는 공간, 부모 규칙(§3), 종류 바꾸기 규칙. API `move_one` 같은 트리 검사, 폴더 만들기·PATCH 부모 검사, `FolderSpec::validate` 할당량 차원, `quota_dimensions(Workspace)` = VM ∪ 네트워크. `FolderKind::ALL`에 더하고 `?kind=workspace`. OpenAPI·CLI `folder create --kind workspace`, `folder convert PATH` |
| 폴더별 개수 | 없음(웹이 전체 목록을 받아 셈) | **`GET /folders/counts`** → `{revision, items: {<folder id>|root-<kind>: {direct: {vm, template, network, router, floating_ip, load_balancer, storage_pool, folder}, subtree: {…}}}}`. 부르는 사람이 볼 수 있는 자원만 센다(권한 거르기 뒤에 셈 — 남의 VM 수가 새지 않게). 노드 로컬 상태로 셈, 주체 색인 세대 + 저장소 리비전으로 5초 캐시. 폴더 1만·VM 5만에서 < 50 ms(규모 시험) |
| 교차 종류 내용 | 종류마다 목록(`/vms`·`/networks`·…)을 받아 웹이 거름 | **`GET /folders/{id}/contents?kinds=vm,network&deep=false&q=&sort=name&limit=100&after=`**(`id`=`root-<kind>`이면 그 트리 맨 위) → `{revision, folders: [Folder], items: [{kind, id, name, folder, summary}], next}`. `summary`는 종류마다 표에 쓰는 몇 칸(VM: phase·node·vcpus·memory_mib·template, 네트워크: type·cidr, 풀: type·used·capacity, 라우터·유동 IP·LB: 주 칸). 볼 수 없는 것은 빠지고, 페이지는 (이름, id) 커서 |
| 자원 찾기·옮길 수 있나 | 없음 | **`GET /inventory/search?q=&kinds=&movable_to=<folder id>&limit=50`** → 위와 같은 줄 + `folder_path` + `movable: true | {code, message}`(대상 `inventory.move`·원본 `inventory.move`·종류·이미 여기). 트리 찾기의 "자원:" 줄과 자원 추가 대화상자가 쓴다 |
| 옮기기 미리 보기 | 사전 확인은 실제 옮기기 안에서만 | `POST /folders/{id}/members?dry_run=true` → 같은 응답 모양 + `quota: {folder, before, after, limits}` + `access: [{item, loses: [principal]}]`(원본에서 닿던 grant의 주체 가운데 대상에서 닿지 않는 것 — 부르는 사람이 그 grant를 볼 수 있을 때만, 아니면 개수만). 쓰지 않는다 |
| 위임자의 주체 찾기 | 사용자·그룹 목록은 `cluster.admin`만 | **`GET /principals?q=&limit=20`** — 어딘가에 `permission.modify`가 있는 사람만, `q` 2자 이상 필수, 이름 앞부분·부분 일치, `[{type: user|group, id, name, display_name?}]`만(역할·이메일·구성원 없음). 사용자 이름 열거를 막으려고 2자 미만·전체 나열을 받지 않고, 감사에 남긴다. 그룹은 위 + 그룹의 구성원 수 |
| grant 미리 보기 | 실제 `POST /grants`의 403으로만 앎 | `POST /grants?dry_run=true` → 위임 검사 결과(통과/403 이유)만, 쓰지 않음. 여러 주체는 웹이 차례로(주체 수가 작음) |
| 유효 권한 근거 | `/permissions/effective` = `privileges` + 닿는 `grants` | 같은 끝점에 `scope=contents|self`(폴더 대상일 때 "안 자원" vs "폴더 자체", 기본 contents — 지금 응답은 폴더 자체) 그리고 응답에 **`sources: {<privilege>: [{type: grant, id} | {type: global_role, role}]}`**를 더함(옛 칸 그대로, 더하기만) |
| 권한 탭 묶음 | `/permissions/who`의 `grants`가 직접·상속 섞임 | 서버 변경 없음 — 웹이 `grant.target == 이 대상`이면 "여기서 준 것", 아니면 "물려받은 것"으로 가른다. 출처 폴더 경로는 `useFolderPaths` |
| 폴더 감사 | `action`(경로 부분 문자열)만 | `GET /audit?folder=<id>&deep=true` — 대상(`AuditTarget`)이 그 폴더·그 하위 폴더이거나 `detail`에 그 경로가 든 줄. 루트 `cluster.admin` 그대로 |
| 추천 역할 | 없음 | 서버 없음 — 웹이 `POST /access-roles`로 만든다(이름이 있으면 건너뜀) |

**규모(목표 6)** — 브라우저는 폴더 목록 전체(최대 1만, 지금도 `useList("folder")` watch로 받는다, 1만 개면 대략 2 MB JSON — 어림, 측정은 83-1)와 `counts`, 연 폴더의 `contents` 한 페이지만 받는다. VM 5만 개를 받는 목록 watch는 `/inventory`에서 쓰지 않는다. `counts`·`contents`·`search`는 Raft 로컬 상태에서 주체 색인(`EffectiveIndex`)으로 거르므로 리더 짐이 없다. 규모 시험: `orbivisor-api` `--features scale-it`에 폴더 1만(깊이 6)·VM 5만·grant 1만, 위임 사용자로 `counts` < 50 ms·`contents` 100줄 < 30 ms·`search` < 50 ms(릴리스, 이 Mac). 넘으면 폴더별 직접 개수 파생 표를 둔다(계획 62 `folder_usage`처럼 나중).

## 9. 시각 언어

계획 80 토큰 그대로. 더하는 것만:

| 요소 | 규칙 |
|---|---|
| 공간 아이콘 | lucide `layout-grid` 16px, 색 `--brand`(트리·표·이동 경로). 종류 폴더는 `folder`, 무채색 |
| 트리 선택 | 계획 80 활성 메뉴와 같은 `--brand-soft` 바탕·`--brand-fg` 글자, 끌어 놓기 대상은 2px 점선 `--brand` |
| 권한 카드 | 카드 8px·1px 경계, 물려받은 것은 **점선** 경계 + 출처 링크(색만으로 가르지 않음 — 묶음 이름표가 있다) |
| 주체 아바타 | 사용자 원형 `--muted`, 그룹 6px 각진 `--brand-soft` + "그룹" 글자 |
| 역할 카드 | 계획 80 "선택 카드"(고른 것 2px `--brand`), 줄 수 없는 것 점선·흐림 + 까닭 글자 |
| 미리 보기 | `--muted` 바탕 9px 상자, 넘침·잃는 권한은 `--danger-fg`/`--warning-fg` 글자 + 아이콘 |
| 할당량 막대 | 계획 80 `.bar`(할당 회색 트랙), 80% 넘으면 `--warning`, 넘침 `--danger` |

## 10. 용어 (ko/en, i18n·`docs/guide` 용어집)

| ko | en | 뜻 |
|---|---|---|
| 폴더 | Folders (메뉴) / Folder | 자원을 묶는 곳. 종류 폴더와 공간 |
| 공간 | Workspace | VM·네트워크·스토리지를 함께 담는 폴더(팀·프로젝트) |
| VM 폴더 · 네트워크 폴더 · 스토리지 폴더 | VM / Network / Storage folder | 한 종류만 담는 폴더(계획 62) |
| 자원 추가 | Add resources | 다른 곳의 자원을 이 폴더로 옮기기 |
| 옮기기 | Move | 폴더 바꾸기(권한·할당량이 따라 바뀜) |
| 권한 주기 | Grant access | 주체 · 역할 · 범위로 grant 만들기 |
| 여기서 준 권한 / 물려받은 권한 | Granted here / Inherited | grant 대상이 이 폴더 / 조상 |
| 이 폴더와 하위 / 이 폴더 자체만 | This folder and below / This folder only | propagate 참 / 거짓 |
| 전역 역할 | Global role | 사용자의 `role`(루트 암묵 grant) |
| 사용자로 확인 | Check access as… | 한 사용자의 유효 권한·근거 |
| 공간 운영자 / 공간 관리자 | Workspace operator / admin | 추천 사용자 정의 역할 |
| 공간으로 바꾸기 | Convert to workspace | 종류 폴더 → 공간 |

## 11. 범위 밖

- 거부 규칙·"No Access"(계획 62 결정 유지), 시간 제한 grant, 태그 기반 grant.
- 볼륨·백업·보안 그룹·노드 폴더(주인을 따름). 보안 그룹을 공간에 넣기는 다음 계획 후보(§12).
- 위임자의 폴더별 감사 읽기, 폴더별 대시보드·지표.
- 종류 트리 없애기·자동 변환(있는 폴더는 사용자가 "공간으로 바꾸기"를 고를 때만).
- 서버 내장 역할 늘리기(추천 역할은 사용자 정의 역할).

## 12. 위험

- **권한 상승 경로**: 공간에 네트워크·풀이 같이 드니 "VM만 주려던" grant가 네트워크·풀에도 닿는다. 완화: 미리 보기가 종류별 개수를 늘 보이고, 역할 이름·요약이 무엇에 닿는지 말한다. 합집합 모델이라 기존 grant가 넓어지지는 않는다(옮긴 자원만 새 grant를 받는다 — 이동 확인이 보인다).
- **보안 그룹이 루트 종류**: 공간 운영자가 VM NIC에 보안 그룹을 고를 때 읽기는 되지만 쓰기(`network.config`가 루트)는 안 된다. 팀이 자기 방화벽 규칙을 원하면 다음 계획. 안내 문구로 알린다.
- **주체 찾기의 정보 노출**: 위임자가 사용자 이름을 알게 된다. 2자 이상·20개·감사로 줄이고, 설정에 "위임자의 주체 찾기 끄기"는 두지 않는다(필요해지면).
- **옛 노드**: `workspace` 종류를 옛 노드가 풀지 못한다 → 기능 상수 뒤. 공간이 생긴 뒤 옛 판으로 되돌리기는 지원하지 않는다(계획 62 `folders`와 같은 규칙, 릴리스 노트).
- **목록 화면의 폴더 열**: 공간에 든 VM의 "폴더" 열·거르기 칩이 공간 경로를 보여야 한다(`useFolderPaths`가 종류를 가리지 않게).
- **첫 화면 묶음 예산(479 KB)**: `/inventory`는 늦게 받는 조각, 권한 대화상자·사용자로 확인도 조각.
