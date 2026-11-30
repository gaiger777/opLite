# 웹 화면 리뉴얼 (설계) — 계획 80

상위: `2026-11-27-ux-overhaul-design.md`(계획 77 — 2단 사이드바·도움말·오류 보이기)와 그 진단 `2026-11-27-ux-audit.md`. 계획 77이 **무엇을 보여 줄지**(설명·오류·메뉴 묶음)를 고쳤다면, 계획 80은 **어떻게 보이고 어디에 두는지**(정보 구조·대시보드·시각 언어·이전 흐름·설정 흐름)를 다시 짠다. 계획 77의 규칙(설명 칸·ⓘ 패널·옛 주소 넘기기·늦게 받는 문구 조각·첫 화면 묶음 예산)은 그대로 둔다.

시안(정적 HTML, 커밋하지 않음): scratchpad `uxr80/mock/src/{dashboard,vms,migrate,settings}.html`, 스크린샷 `uxr80/mock/*-{1440,390}-{light,dark}.png`, 지금 화면 `uxr80/before/*.png`.

## 사용자 요청 (2026-11-30, 원문)

> 전체 화면 구성 좀 더 쉽게 설정할 수 있고 대시보드도 전체 노드별 현황. VM 별 사용량(할당), cpu, 메모리, 디스크 할당은 고정, 사용량은 변화임. 관리 메뉴는 고정 스크롤 안생기게. 위 메뉴는 스크롤 가능. 그리고 그림이란 단어 대신 다른 좋은 용어로 변경, VMware 특화된 기능 말고 솔루션으로서 VMware 이전 가져오기 등 옵션 형태로 나올 수 있게. 전체적인 화면 대대적으로 리뉴얼 필요함 (최신 트렌드에 맞게 찾아서 바꿔줘)

앞선 고침(홈 팝업·세로 토폴로지·사용량 막대·글자 꺾임) 뒤에도 "대대적 리뉴얼"을 원한다. 기준은 **고객이 쓰는 제품처럼 보이는가**다.

## 지금 화면 진단 (실험실 `https://127.0.0.1:8101`, 2026-11-30, 1440×900, 가짜 큰 자료: 노드 12·VM 240)

| # | 화면 | 본 것 | 근거 |
|---|---|---|---|
| D1 | 사이드바 | 묶음 9 + 관리가 한 스크롤 안. 메뉴 높이 1419px > 창 900px → **관리 묶음(설정·사용자·구독)은 스크롤해야 보인다**. 묶음마다 접기 단추가 있어도 기본은 모두 펼침. | `before/vms-fake-768h.png`, 측정 `navScroll [1419, 900]` |
| D2 | 사이드바 | "VM 만들기"가 메뉴 항목이자 위 "만들기" 단추에도 있다. "VMware 이전(켠 채 복사)"·"가져오기(OVA·ESXi)"가 따로 — **VMware 전용 메뉴**. | `before/vmware.png` |
| D3 | 홈 | 첫 화면 대부분이 2.5D 인프라 지도와 최근 작업. 노드별 할당·사용·상위 VM은 "위젯 더 보기" 아래 접혀 있다. 노드 12개면 지도 블록 글자를 못 읽는다. | `before/dashboard-fake.png` |
| D4 | VM 목록 | vCPU·메모리(할당)만 있고 **사용(CPU·메모리·디스크 I/O)이 없다**. 디스크 할당도 없다. | `before/vms-fake.png` |
| D5 | 설정 | 한 열에 6절이 2200px. 절마다 따로 저장 단추(6개), 기본값·권장이 문장 속에 묻힌다. | `before/settings.png` |
| D6 | 용어 | 보기 전환 "그림 \| 목록", 메뉴 "토폴로지 그림", "그림이 큽니다". | `web/src/i18n/ko.json` `topology.picture`·`nav.item.topology`·`topology.big`·`help.topology.*` |
| D7 | 시각 | 무채색 회색 + 굵은 검정 단추, 카드 그림자·여백이 균일해 위계가 약하다. 브랜드 색은 활성 메뉴 글자에만. | 전 화면 |
| D8 | 휴대폰 390 | 홈 문서 높이 2860px, 메뉴는 햄버거만. | `before/phone-*.png` |

## 목표와 수용 기준

1. **관리 영역 고정.** 사이드바 아래 "관리"(설정·사용자·권한·감사 로그·구독)와 사용자 줄은 늘 보이고 스크롤되지 않는다. 위 작업 메뉴만 스크롤된다. 측정: 1440×640에서 `.sb-admin` `scrollHeight == clientHeight`, 관리 항목 4개가 화면 안에 있다. 지금 화면 항목은 위 메뉴 안에서 보이게 스크롤된다.
2. **대시보드가 "노드별 현황 + VM별 사용량".** 1440×900 첫 화면에 요약 숫자 5개와 노드 카드(6개까지)가 들어온다. 노드 카드는 CPU·메모리·디스크마다 **할당 = 고정 막대·숫자**, **사용 = 실시간 스파크라인·현재 값**을 보여 준다. VM별 사용량 표는 할당(vCPU·메모리·디스크) 고정 열과 사용(CPU·메모리·디스크 I/O) 미니 차트 열을 나눈다. 인프라 맵은 보조 카드(축소판 + "열기")다.
3. **화면 구성이 쉽다.** "화면 구성" 단추 → 위젯 켜기/끄기·순서 끌기·프리셋(운영자·용량 계획·최소)·기본값으로. 사용자마다 저장(처음에는 브라우저, 서버 사용자 설정이 생기면 옮김).
4. **VMware는 원본 선택지 하나.** 메뉴 "이전·가져오기" 하나가 이전 목록 + "새 이전" 마법사이고, 마법사 1단계에서 원본(VMware vCenter·ESXi / OVA·OVF / 디스크 이미지 / ESXi 데이터스토어 파일 / 다른 Orbivisor 클러스터 / Proxmox VE·Hyper-V 준비 중)을 고른다. 원본마다 되는 일(켠 채 복사·여러 대·되돌리기)은 배지와 오른쪽 요약에.
5. **"그림"이 화면에 남지 않는다.** ko 문구에서 화면 요소를 가리키는 "그림"은 0개(아래 용어 표). 팔레트는 옛 낱말로도 찾는다.
6. **설정이 쉽다.** 설정은 왼쪽 목차 + 카드 안 "이름·설명·현재 값·바꾸기" 줄. 바꾼 값은 아래 떠 있는 저장 막대 하나로 저장·되돌리기. 기본값·권장 배지. 처음 설정 도우미(진행 막대 + 남은 단계).
7. **최신 시각 언어.** 아래 토큰·타이포·차트 규칙을 지키고 라이트·다크 모두 WCAG AA(본문 4.5:1, 큰 글자·아이콘 3:1).
8. **안 깨짐.** 1024·1280·1440·390에서 문서 가로 넘침 0(계획 77 기준 유지). 390에서는 아래 떠 있는 탭 막대(홈·VM·경보·작업·메뉴).

시험: 단계마다 `uxr80/tools/before.cjs`(실험실, 바꾸는 요청은 막음)·`uxr80/tools/mock.cjs` 본보기로 폭 4 × 언어 2 × 테마 2 판을 찍어 위 측정을 확인, vitest·axe, 첫 화면 묶음 예산(계획 77: 479 KB).

## 최신 트렌드 조사 (2025~2026)

[F] = 쪽을 읽음, [S] = 검색 결과 요약만 봄.

**탐색**
- Vercel 2026: 위 탭을 **크기 조절·숨김 가능한 사이드바**로 바꿈, 팀·프로젝트 같은 항목, 휴대폰은 **아래 떠 있는 막대** [F] https://vercel.com/changelog/new-dashboard-navigation-available , https://vercel.com/changelog/dashboard-navigation-redesign-rollout
- Linear 2026 새 단장: 사이드바를 몇 단계 **어둡게(흐리게)** 해 본문을 앞세움, 경계선 줄이고 "구조는 느껴지게, 보이지는 않게", 탭은 작게·둥글게 [F] https://linear.app/now/behind-the-latest-design-refresh · 2024 개편(LCH 테마 3값·밀도) [F] https://linear.app/now/how-we-redesigned-the-linear-ui
- Cloudflare One 2025-11: 위 메뉴를 **제품 이름이 아니라 할 일 이름**으로, 설정은 관련 리소스 옆으로, 찾기는 **옛 이름으로도** 찾음, 처음 로그인 안내를 다시 볼 수 있음 [F] https://developers.cloudflare.com/changelog/post/new-cloudflare-one-navigation-and-product-experience/ · 2026-05 단축키(`/` 찾기, `g h` 홈, `p .` 고정, `t s` 사이드바) [F] https://developers.cloudflare.com/changelog/post/2026-05-04-keyboard-shortcuts/
- Datadog: 위에 찾기·최근·즐겨찾기, 가운데 제품 묶음, **관리·도움말은 맨 아래 고정** [F] https://datadoghq.com/blog/datadog-navigation-redesign
- shadcn/ui Sidebar: `SidebarHeader`(작업 공간 전환, 고정) · `SidebarContent`(스크롤) · `SidebarFooter`(사용자·설정, 고정), 접기 `icon`, ⌘B, `--sidebar-*` 토큰 [F] https://ui.shadcn.com/docs/components/sidebar
- Grafana: 메뉴 열기·닫기·"붙여 열기" 셋, 북마크로 위에 고정 [S] https://grafana.com/developers/saga/patterns/navigation/ , https://grafana.com/whats-new/2024-08-23-navigation-bookmarks/
- Nutanix Prism Central 7.5: 관리 기능을 "Admin Switcher"로 따로 [F] https://www.nutanix.com/blog/what-is-new-in-nutanix-prism-7-5 · 찾기로 화면·설정·개체(IP까지) 이동, 걸러 본 보기를 별표로 저장 [F] https://next.nutanix.com/blog-40/prism-reimagined-designing-for-scale-and-intent-31593
- vSphere Client(VCF 9.0): 표 한 줄 보기(줄바꿈 끔), 열마다 고급 거르기 [F] https://blogs.vmware.com/cloud-foundation/2025/07/11/vsphere-client-usability/
- Proxmox VE 9.0: 새 휴대폰 화면(Rust/Yew), 데스크톱은 ExtJS 그대로 [F] https://proxmox.com/en/news/press-releases/proxmox-virtual-environment-9-0 · Proxmox Datacenter Manager 1.0: 사용자 정의 보기(원격·종류·태그로 거른) [F] https://forum.proxmox.com/threads/proxmox-datacenter-manager-1-0-stable.177320/

**대시보드·용량**
- Grafana 12 동적 대시보드(2026-04 GA): 자동 격자, 탭, 목차(Outline), 자료 없으면 패널 숨김, 고른 것의 설정 옆 패널 [F] https://grafana.com/blog/dynamic-dashboards-grafana-12/
- VCF Operations 9 용량: **할당(allocation) 모델 ↔ 수요(demand) 모델** 전환, 남은 시간·가장 모자란 자원 배지, 사용 가능·사용·오버커밋 나란히, 히트맵 [F] https://blogs.vmware.com/cloud-foundation/2025/08/06/whats-new-in-capacity-management-for-vmware-cloud-foundation-9/
- OpenShift Virtualization 개요: "Top consumers"(CPU·메모리·스토리지, 기간·상위 5/10 고르기) [S] https://docs.openshift.com/container-platform/4.15/virt/getting_started/virt-web-console-overview.html
- Harvester(SUSE Virtualization) 1.6: 클러스터 지표 + 상위 10 VM [S] https://documentation.suse.com/cloudnative/virtualization/v1.6/en/observability/monitoring.html

**이전·가져오기**
- OpenShift MTV: Migration › **Providers** › 만들기 › 종류(VMware vSphere·oVirt·OpenStack·OVA), 개요의 공급자별 단추 [S] https://docs.redhat.com/en/documentation/migration_toolkit_for_virtualization/2.6/ , https://issues.redhat.com/browse/MTV-3635
- Proxmox VE 8+: ESXi를 **"가져오기 원본 저장소"**로 추가 → VM 고르기 → 가져오기 마법사(일반·고급·결과 설정 미리 보기), 켠 채 가져오기 [F] https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE
- Nutanix Move: "Environment" 추가(종류 고르기) → 이전 계획 [S] https://next.nutanix.com/ahv-virtualization-27/end-to-end-migration-workflow-esxi-to-ahv-45993
- Harvester vm-import-controller: `VmwareSource`·`OpenstackSource`·OVA [S] https://documentation.suse.com/cloudnative/virtualization/v1.5/en/add-ons/vm-import-controller.html
- 공통 용어: Provider(OpenShift)·Source(Harvester)·Environment(Nutanix)·Import source(Proxmox) → 우리는 **원본(Source)**.

**보기 전환 용어**
- OpenShift Topology: **List / Graph** 전환, 돌아가는 단추 이름을 "Graph view"로 [S] https://issues.redhat.com/browse/ODC-5355 , https://docs.redhat.com/ko/documentation/openshift_container_platform/4.18/html/building_applications/odc-viewing-application-composition-using-topology-view
- 인프라 콘솔에서 "Map"·"Diagram" 전환 이름의 근거는 찾지 못함(확인 못 함).

**시각**
- Vercel Geist(Sans·Mono, 굵기 400~600) [S] https://vercel.com/font · Radix Themes: accent·gray·radius·scaling 몇 값으로 테마 [F] https://www.radix-ui.com/themes/docs/theme/overview · Linear 2026: 덜 채도 높은·따뜻한 회색, 아이콘 수·크기 줄임 [F] 위 링크.

**가져올 것**: (1) 사이드바 = 고정 머리 + 스크롤 본문 + 고정 꼬리(관리·사용자), (2) 묶음은 할 일 이름, (3) ⌘K·`/`·`g` 단축키·옛 이름 찾기, (4) 할당과 사용을 나란히(VCF), 상위 N VM(OpenShift·Harvester), (5) 이전은 "원본 고르기"부터(MTV·Proxmox·Nutanix), (6) 흐린 사이드바·적은 경계선·차분한 회색 + 브랜드 한 색, (7) 휴대폰 아래 막대.

## 결정

### 1. 정보 구조 — 사이드바

```
┌ 사이드바 248px ─────────┐
│ [O] lab ▾ 클러스터·노드6  │  머리(고정): 클러스터 전환 · 찾기·명령 ⌘K
│ [🔍 찾기·명령      ⌘K]   │
├────────────────────────┤
│ 개요                    │  ↑ 작업 메뉴: 이 칸만 스크롤(overflow-y:auto)
│  대시보드 · 경보② · 작업 │    지금 화면 항목은 보이게 스크롤(scrollIntoView nearest)
│ 가상 머신               │
│  가상 머신 240 · 템플릿 · 이미지·ISO
│ 인프라                  │
│  노드·클러스터 · 스토리지 · 네트워크 · 방화벽 · 가용성·배치
│ 보호                    │
│  백업 · 복제·재해 복구    │
│ 이전                    │
│  이전·가져오기 · 내보내기 │
│ 기록                    │
│  변경 기록 · 코드로 관리   │ ↓
├────────────────────────┤
│ 관리                    │  꼬리(고정, 스크롤 없음): 항목 4개로 묶음 —
│  설정 · 사용자·권한 ·     │  높이 = 4 × 32 + 머리 ≈ 170px
│  감사 로그 · 구독         │
├────────────────────────┤
│ (AD) admin · 클러스터 관리자 ☀ │  사용자 줄(내 2단계 인증·API 토큰·언어·테마·로그아웃 메뉴)
└────────────────────────┘
```

- 묶음 머리는 접기 단추가 아니라 **작은 이름표**(11.5px, muted)다. 항목 수를 2단 17개 → 1단 17개로 두되, 화면 안 탭이 여럿인 항목(스토리지·네트워크·노드·가용성·백업·사용자·권한)으로 접어 메뉴 높이를 1419px → 약 770px로 줄인다(시안 측정 `sb-scroll 768`). 900px 창에서는 스크롤이 거의 없고, 640px에서도 관리는 고정이다(`mock/sidebar-1440x640-light.png`).
- 접은 사이드바(⌘B)는 아이콘 레일(계획 77 그대로), 관리 4개 아이콘도 레일 아래 고정.
- 휴대폰(<768): 사이드바는 서랍, 아래 떠 있는 탭 막대(홈·VM·경보·작업·메뉴)가 한 손 이동.
- "VM 만들기" 메뉴 항목은 없앤다 — 위 "+ 만들기"(VM·네트워크·풀…)와 VM 목록 단추·⌘K "VM 만들기"로 간다.

**옛 → 새 항목 표** (주소는 그대로, `nav.ts` 표만 바꾼다. 화면 안 탭 = `pages` 둘 이상)

| 새 묶음 · 항목 | 화면 안 탭(주소) | 옛 항목 |
|---|---|---|
| 개요 · 대시보드 | `/` (+ `/cluster/map` 큰 맵) | 대시보드 |
| 개요 · 경보 | `/alerts` | 경보 |
| 개요 · 작업 | `/tasks` | 기록 › 작업 기록 |
| 가상 머신 · 가상 머신 | `/vms` (목록 \| 폴더) | 모든 VM |
| 가상 머신 · 템플릿 | `/templates` | 템플릿 |
| 가상 머신 · 이미지·ISO | `/images` \| `/isos` | 이미지·이전 › OS 이미지, ISO 파일 |
| 인프라 · 노드·클러스터 | `/nodes` \| `/cluster` | 클러스터·가용성 › 노드, 클러스터 |
| 인프라 · 스토리지 | `/storage-pools` \| `/volumes` \| `/ceph` | 스토리지 묶음 3항목 |
| 인프라 · 네트워크 | `/networks` \| `/routers` \| `/floating-ips` \| `/load-balancers` \| `/sdn` \| `/networks/topology` | 네트워크 묶음 5항목 |
| 인프라 · 방화벽 | `/security-groups` | 방화벽(보안 그룹) |
| 인프라 · 가용성·배치 | `/ha-groups` \| `/ha-checks` \| `/placement-rules` \| `/placement` | 자동 복구·장애 감지·배치 |
| 보호 · 백업 | `/backups` \| `/backup-jobs` \| `/backup-stores` | 백업·복구 3항목 |
| 보호 · 복제·재해 복구 | `/remotes` \| `/remotes/-manage` \| `/dr-plans` | 원격 클러스터·복제, DR |
| 이전 · 이전·가져오기 | `/migrations`(새, 모든 원본의 이전 목록) · `/migrations/-new`(마법사) · 원본 연결 `/migrations/sources` | 가져오기(OVA·ESXi), VMware 이전·VMware 원본 |
| 이전 · 내보내기 | `/vm-exports` | 내보내기 |
| 기록 · 변경 기록 | `/history` | 변경 기록 |
| 기록 · 코드로 관리 | `/apply-sets` | 코드로 관리(YAML) |
| **관리** · 설정 | `/settings`(일반·업데이트·고가용성·CPU) · 알림 `/settings/notifications` · 보안 `/settings/security` · 인증서 `/settings/certificates` — 설정 화면의 왼쪽 목차 | 일반·업데이트, 보안·인증서, 알림 보낼 곳 |
| **관리** · 사용자·권한 | `/settings/users` \| `/settings/groups` \| `/settings/roles` \| `/settings/permissions` \| `/settings/realms` | 사용자·그룹, 역할·권한, 로그인 방식 |
| **관리** · 감사 로그 | `/audit` | 기록 › 감사 로그 |
| **관리** · 구독 | `/settings/subscription` | 구독 |

옛 주소 `/imports`·`/vmware-migrations`·`/vmware-sources`는 `/migrations?source=…`·`/migrations/sources`로 넘긴다(`LEGACY_REDIRECTS`). 상세 주소(`/vmware-migrations/<id>`, `/imports/<id>`)는 그대로 열리고 이동 경로는 "이전 › 이전·가져오기 › <이름>"이다.

### 2. 용어

**"그림" 바꾸기** (화면마다)

| 지금(ko) | 위치(키) | 제안(ko) | en | 다른 후보·까닭 |
|---|---|---|---|---|
| 그림 \| 목록 (보기 전환) | `topology.picture` — 네트워크 토폴로지·홈 인프라 맵 카드 | **다이어그램 \| 목록** | Diagram \| List | "구성도"는 국내 IT에서 익숙하지만 전환 단추로는 길고 무거움. OpenShift는 Graph \| List. |
| 토폴로지 그림 (메뉴) | `nav.item.topology` | **네트워크 구성도** (네트워크 항목의 화면 안 탭 "구성도") | Network diagram | "네트워크 토폴로지"도 가능 — 팔레트 낱말에 둘 다 |
| 그림이 큽니다. … | `topology.big` | **표시할 항목이 많습니다.** 네트워크 폴더를 고르거나 VM을 감추면 읽기 쉽습니다. | There are many items to show. … | |
| 한 그림으로 봅니다 | `help.topology.intro` | **한 화면의 구성도로** 봅니다 | in one diagram | |
| 이 폴더의 네트워크만 그립니다. 그림이 클 때… | `help.topology.folder` | 이 폴더의 네트워크만 **표시합니다. 항목이 많을 때** 좁혀 보세요. | Shows only … when there are many items | |
| 여기에 그려집니다 | `topology.empty.description`(4977행) | 여기에 **표시됩니다** | will appear here | |
| 인프라 지도 / 지도 | `nav.item.map`·`nav.clusterMap`·`palette.bigMap`·`shortcuts.group.map` | **인프라 맵** / 맵 (큰 화면 "인프라 맵 크게 보기") | Infrastructure map | "지도"는 지리 지도로 읽힘. 화면 묶음 이름으로는 **시각화**(Visualize)를 쓴다(홈 카드 "인프라 맵 · 시각화") |
| 도움말 그림(계획 77 `help/diagrams`) | 개발 용어 | 화면 문구에서는 **도해**가 아니라 "예시 다이어그램" | Example diagram | 코드 이름 `Diagram`은 그대로 |

팔레트(⌘K)는 옛 낱말 "그림·지도·토폴로지 그림·VMware 이전·가져오기(OVA·ESXi)"로도 새 화면을 찾는다(Cloudflare 방식).

**용어 사전 (ko/en)** — `docs/guide/`의 용어집과 i18n에 같이 쓴다.

| ko | en | 뜻·쓰는 곳 |
|---|---|---|
| 할당 | Allocated | VM 설정값(vCPU·메모리·디스크 크기). 설정을 바꾸기 전에는 **고정** |
| 사용 | Used / Usage | 지금 실제로 쓰는 양. 5초마다 **변함** |
| 용량 | Capacity | 노드·풀이 가진 전체(코어·GiB·TiB) |
| 오버커밋 | Overcommit (×) | 할당 ÷ 용량. 1.0× 넘으면 주의 |
| 실시간 | Live | 5초 지표, 오른쪽 위 점 |
| 노드별 현황 | Nodes overview | 대시보드 노드 카드 묶음 |
| VM별 사용량 | VM usage | 대시보드 상위 N 표 |
| 화면 구성 | Customize | 대시보드 위젯 켜기·순서 |
| 위젯 | Widget | 대시보드 카드 하나 |
| 프리셋 | Preset | 위젯 묶음(운영자·용량 계획·최소) |
| 보기 저장 | Save view | 목록 거르기·열을 이름 붙여 저장 |
| 다이어그램 | Diagram | 관계를 선·상자로 보는 보기 |
| 네트워크 구성도 | Network diagram | 네트워크 토폴로지 화면 |
| 인프라 맵 | Infrastructure map | 노드·랙·VM 2.5D 보기 |
| 시각화 | Visualize | 맵·다이어그램 묶음 이름 |
| 이전·가져오기 | Migrate & import | 메뉴. 다른 곳의 VM을 이 클러스터로 |
| 원본 | Source | 이전해 올 곳(VMware·OVA·디스크 이미지·다른 클러스터) |
| 원본 연결 | Source connection | 저장한 vCenter·ESXi·원격 주소와 자격 증명 |
| 대상 맞추기 | Mapping | 원본 네트워크·데이터스토어 → 이쪽 네트워크·풀 |
| 켠 채 복사 | Warm migration | VM을 켠 채 디스크를 미리 복사 |
| 끈 채 가져오기 | Cold import | VM을 끄고 복사 |
| 전환 | Cutover | 마지막 동기화 후 이쪽에서 켜기 |
| 되돌리기 | Roll back | 전환 뒤 원본으로 돌아가기 |
| 내보내기 | Export | 이 클러스터의 VM을 OVA·OVF·VMDK로 |
| 처음 설정 도우미 | Setup guide | 설정 화면 위 진행 카드 |
| 기본값 / 권장 | Default / Recommended | 설정 값 옆 배지 |
| 저장 막대 | Save bar | 바뀐 설정을 한꺼번에 저장하는 아래 막대 |
| 관리 | Administration | 사이드바 아래 고정 영역 |
| 경보 / 작업 | Alerts / Tasks | 계획 77 그대로 |
| 유지보수 | Maintenance | 노드 비운 상태 |
| 가용성·배치 | Availability & placement | HA 그룹·검사·배치 규칙·자동 균형 |
| 복제·재해 복구 | Replication & DR | 원격 복제·DR 계획 |

### 3. 대시보드

전(`before/dashboard-fake.png`) → 후(`mock/dashboard-1440-light.png`, 다크·390·편집 `mock/dashboard-*`)

```
┌ 안녕하세요, admin  lab · 노드 6 · VM 240        [1시간|6시간|24시간|7일] [화면 구성] ┐
├ 노드 5/6 정상 ┬ VM 231/240 실행 ┬ CPU 39% 사용 ┬ 메모리 58% 사용 ┬ 경보 2 ┤  요약(KPI) 5
│ 주의1 유지보수1 │ 정지8 실패1     │ ▬▬▬▭ 할당 368 vCPU/240코어 1.5× │ ▬▬▬▭ 할당 1.34/1.92 TiB │
├ 노드별 현황   ▭할당(고정) ━사용(실시간)                     [카드|표|맵] ┤
│ ● svc01 리더          VM 48 │ ● svc02   VM 44 │ ● svc03 주의   VM 52 │
│ CPU    ∿∿∿∿∿∿∿∿∿∿  41%       │ …               │ …                    │
│        할당 ▬▬▬▬▭ 64 vCPU/32코어·2.0×                                    │
│ 메모리 ∿∿∿∿∿∿∿∿∿∿  61%  할당 ▬▬▬▬▭ 214/256 GiB                          │
│ 디스크 ∿∿∿∿∿∿∿∿∿∿  34 MB/s 용량 ▬▭▭ 3.1/7.68 TiB                         │
├ VM별 사용량  CPU 높은 순·상위 8  [CPU|메모리|디스크 I/O]  모두 보기 ┬ 경보 ② ┤
│ 이름 상태 │ 할당·고정: vCPU 메모리 디스크 │ 사용·실시간: CPU∿ 메모리∿ 디스크I/O∿ │ 최근 작업 │
│ db-prod-01 ●실행 │ 16  64 GiB  500 GiB │ ∿92%  ∿58 GiB  ∿41 MB/s │ 인프라 맵(축소판·열기) │
└──────────────────────────────────────────────────────────────┴──────┘
```

- **할당 = 고정**: 막대(중립 회색 `--alloc`)와 숫자. 오버커밋 배수(×)를 붙이고 1.0× 넘으면 숫자를 주의 색. 메모리 할당이 용량의 90% 넘으면 막대 끝을 위험 색.
- **사용 = 변화**: 스파크라인(최근 기간, 선 1.5px + 12% 면) + 끝점 + 현재 값. 색은 자원마다 하나(CPU 남색 264°, 메모리 청록 185°, 디스크 I/O 주황 60°) — 노드 카드·VM 표·VM 상세 차트 모두 같은 색.
- 노드 카드 7개 이상이면 격자가 늘어나고(3열 1440, 2열 1024, 1열 390), 13개 이상이면 기본 보기를 **표**(노드 한 줄: 상태·VM 수·CPU/메모리/디스크 할당 막대 + 사용 스파크라인)로. **맵**은 같은 자리의 인프라 맵(2.5D).
- 노드 카드를 누르면 노드 상세, 스파크라인에 올리면 툴팁(시각·값). 유지보수·꺼짐 노드는 사용 선을 흐리게.
- VM별 사용량은 상위 8(정렬 CPU·메모리·디스크 I/O 전환), "모두 보기" → VM 목록이 같은 정렬로 열림. 휴대폰은 카드(이름·할당 한 줄 + 미니 차트 셋).
- 오른쪽 기둥: 경보(위험 먼저 2~5개), 최근 작업(실패·진행 먼저), 인프라 맵 축소판("열기" → `/cluster/map`). 첫 걸음 카드(계획 77 `FirstSteps`)는 VM 0개일 때 노드 현황 위.
- **화면 구성**(`?edit` 상태, `mock/dashboard-edit1-*`): 카드마다 점선 테두리·끌기 손잡이, 오른쪽 서랍에 위젯 목록(켜기 스위치·설명·끌어 순서)과 프리셋(운영자·용량 계획·최소·기본값으로). 위젯: 요약 숫자, 노드별 현황, VM별 사용량, 경보, 최근 작업, 인프라 맵, 스토리지 풀 사용, 클러스터 부하 차트, 즐겨찾기, 백업 상태. 기존 `HomeMore`의 위젯(`CapacityWidget`·`TopVmsWidget`·`PoolUsageWidget`·`ClusterChartsWidget`·`FavoritesWidget`·`ActiveAlertsWidget`)을 이 목록에 옮긴다. 저장: `{user}.home.layout`(`writePref`, 계획 77 `nav.open`과 같은 방식) — 서버 사용자 설정은 범위 밖.
- 기간 고르기(1시간·6시간·24시간·7일)는 스파크라인 기간이다. 1시간은 5초 지표(`/metrics/nodes`), 그 밖은 기록(`/nodes/{key}/metrics/history`).

### 4. VM 목록

전(`before/vms-fake.png`) → 후(`mock/vms-1440-light.png`)

- 위 탭 = 저장한 보기(모두·실행·정지·문제·내 즐겨찾기 + "보기 저장"), 아래 찾기 + 거르기 칩(노드·OS·태그·폴더), 열 고르기, 밀도(편안·촘촘).
- 열 머리 위에 묶음 띠 "할당 · 고정"(회색 밑줄)과 "사용 · 실시간"(남색 밑줄). 할당 열은 오른쪽 맞춤·고정폭 숫자, 사용 열은 56px 미니 차트 + 값.
- 여러 개 고르면 표 위에 브랜드 색 일괄 막대(켜기·끄기·스냅샷·백업·옮기기·⋯).
- 상태 칩: 실행(초록)·정지(회색)·이전 중(브랜드)·문제(빨강).
- 휴대폰: 카드(이름·노드·IP / 할당 한 줄 / CPU·메모리 미니 차트).

### 5. 이전·가져오기

전(`before/vmware.png`, `before/imports.png`) → 후(`mock/migrate-1440-*.png`)

- `/migrations`: 모든 원본의 이전·가져오기 목록(원본 아이콘·이름·VM 수·진행·상태·전환 예정). 빈 상태: "아직 이전한 VM이 없습니다 — VMware·OVA·디스크 이미지·다른 클러스터에서 가져옵니다" + "새 이전".
- `/migrations/-new` 마법사 6단계: **원본 → 연결 → VM 고르기 → 대상 맞추기 → 방식·일정 → 확인**. 원본마다 건너뛰는 단계가 있다(파일 원본은 "연결" 대신 "파일 올리기", 방식은 끈 채 가져오기만).
- 1단계 원본 카드(묶음: 가상화 플랫폼 / 파일 / Orbivisor). 오른쪽 고정 요약 = 고른 원본이 할 수 있는 일 + 저장된 연결(상태 점) + 새 연결.

| 원본 | 지금 있는 것(재사용) | 마법사 단계 | 서버 |
|---|---|---|---|
| VMware vCenter·ESXi | 계획 72 `vmware/MigrationWizard`·`SourcesPage`·`SourceDialog` | 연결(원본 연결 고르기·만들기) → VM 고르기(`VmPicker`) → 대상 맞추기·검사(`PreflightTable`) → 방식(켠 채·끈 채)·전환 일정 → 확인 | 없음 |
| OVA·OVF | `imports/ImportPage`·`ova.ts`, 조각 업로드 `/uploads` | 파일 올리기·URL → 대상 맞추기 → 확인 | 없음 |
| ESXi 데이터스토어 파일 | `imports/EsxiImportDialog`(`ImportSource::Esxi`) | 연결(호스트·자격 증명) → VM 고르기 → 대상 → 확인 | 없음 |
| 디스크 이미지(qcow2·vmdk·raw) | `/uploads`·`/volumes/import` → VM 만들기(디스크 붙여) | 파일 올리기 → VM 사양(vCPU·메모리·NIC, 기본값 채움) → 확인 | 없음(웹이 볼륨 가져오기 뒤 VM 만들기를 잇는다). vhdx는 `qemu-img` 변환 지원 확인 필요 |
| 다른 Orbivisor 클러스터 | 계획 76 원격·복제·DR(`remotes`) | 원격 고르기 → VM 고르기 → 복제 시작 → 전환(승격) | 없음(복제·승격 API 재사용) |
| Proxmox VE / Hyper-V | — | 카드만 "준비 중"(흐림·점선), 누르면 안내 | 나중 계획 |

- 원본 등록은 웹 표(`migrate/sources.ts`: id·아이콘·묶음·배지·단계·권한 `kind`)로 — 새 원본은 표 한 줄 + 단계 부품.
- 권한: 원본 카드는 그 원본의 `kind`(`vmware-migration`·`vm-import`·`remote`…)를 쓸 수 있을 때만 고를 수 있다(못 쓰면 흐림 + 까닭).

### 6. 설정 쉽게

전(`before/settings.png`) → 후(`mock/settings-1440-*.png`)

- 설정 화면 = 왼쪽 목차(클러스터: 일반·업데이트·고가용성·CPU·호환성 / 연결: 알림 받을 곳·모니터링 연동 / 보안: 로그인·2단계 인증·인증서) + 카드. 카드 안은 **줄**: 이름(굵게) · 한 줄 설명 · 오른쪽 현재 값 + 배지(기본값·권장) + "바꾸기"(그 자리 펼침) 또는 스위치. 고를 것이 3개 이하면 **선택 카드**(업데이트 채널: 안정·시험·엔터프라이즈).
- 절마다 저장 단추 6개 → **아래 떠 있는 저장 막대 하나**("바뀐 항목 n개 — 이름…" · 되돌리기 · 저장). 바뀐 카드에 "저장 안 함" 배지. 서버는 지금처럼 절마다 PATCH(`settings/save.ts`)를 차례로 보낸다 — 하나가 실패하면 그 카드에 오류, 나머지는 저장됨을 알린다.
- 설정 찾기(`/` 단축키)는 칸 이름·설명·옛 이름으로 찾아 그 줄로 스크롤·강조.
- **처음 설정 도우미**: 설정 화면 위 카드(진행 막대 n/6 + 단계 칩: 클러스터 이름·시간 / 관리 네트워크 / 스토리지 풀 / VM 네트워크 / 백업 저장소·일정 / 알림 받을 곳). 완료 판정은 이미 받는 목록으로(계획 77 `FirstSteps` 방식, 저장 안 함). 남은 단계 "시작 →"은 그 화면의 만들기 대화상자를 마법사 모드로 연다(기본값 채움·한 단계 한 화면). 모두 끝나거나 "숨기기"면 사라지고, 대시보드 ⋯ 메뉴 "처음 설정 다시 보기"로 다시 연다.
- 시안의 "클러스터 이름 바꾸기·시간대·자동 업데이트(일요일 03:00)"는 **지금 서버에 없는 설정**이다(`SettingsSpec`: updates·subscription·telemetry·web_origins·api_names·voters). 계획 80에서는 그 줄을 넣지 않고, 서버 계획으로 넘긴다(아래 "다음 계획").

### 7. 시각 언어 (Tailwind v4 토큰 `web/src/index.css` 위에서, 이름은 그대로 값만)

| 범주 | 지금 | 제안 |
|---|---|---|
| 중립 | 무채색 `oklch(L 0 0)` | 아주 옅은 남색 기운 `oklch(L 0.002~0.012 264)` — 바탕 0.985, 카드 1, 사이드바 0.97(본문보다 **흐리게**), 경계 0.925. 다크: 바탕 0.155, 사이드바 0.135, 카드 0.195, 경계 `1 0 0 / 8%` |
| 브랜드 | 264° 활성 글자만 | 264° 하나를 **기본 단추·활성 탭 밑줄·선택·포커스·진행·일괄 막대**에. 기본 단추는 브랜드(지금 검정 중립 → 브랜드). 보조 단추는 카드 + 경계 |
| 상태 | 145°·70°·27°·240° | 그대로(초록 150°로 약간), 칩은 soft 바탕 + fg 글자 |
| 차트 | chart-1~5 | 자원 고정 색: `--chart-cpu` 264°, `--chart-mem` 185°, `--chart-io` 60°, `--alloc` 중립 회색(할당 막대), `--alloc-track` |
| 글꼴 | Geist | Geist Variable(라틴·숫자) + 한글 대체 `"Pretendard Variable", "Apple SD Gothic Neo", "Noto Sans KR"`(Pretendard는 **묶음에 넣지 않음** — 설치돼 있으면 씀. 첫 화면 예산). 숫자 `tabular-nums` |
| 글자 크기 | 14 본문 | 제목 22/650/-0.015em, 카드 제목 14/600, 본문 14, 보조 12.5, 이름표 11.5/550. KPI 숫자 26/650 |
| 간격 | `--gap` 16 | 본문 여백 24~28, 카드 안 14~16, 카드 사이 12, 절 사이 20~24 |
| 둥글기 | `--radius` 0.5rem | 카드 10px, 컨트롤 7px, 칩·스위치 99px |
| 그림자 | sm·md·lg | 카드 `0 1px 2px / 6%` + 1px 경계, 떠 있는 것(서랍·저장 막대) md. 다크는 그림자 없이 밝은 표면 |
| 아이콘 | lucide | lucide 16px·선 1.8, 메뉴 항목마다 하나. 색 없는 단색 |
| 밀도 | 편안·촘촘 | 그대로, 표 머리에 밀도 전환 |
| 움직임 | 120/200ms | 그대로 + 스파크라인 새 점은 움직이지 않고 끝점만 바뀜, 서랍 200ms 밀기, 움직임 줄이기면 0 |
| 접근성 | axe | 할당/사용을 **색만으로** 구분하지 않음(띠 이름·범례·숫자), 스파크라인 `aria-label`("CPU 최근 6시간, 지금 41%"), 키보드로 위젯 순서(위·아래 단추) |

### 8. 서버 API

| 필요 | 지금 | 결정 |
|---|---|---|
| 노드별 할당 | `GET /capacity`(계획 75 — vCPU·메모리 할당·오버커밋·풀) | 그대로 |
| 노드별 실시간 사용 | `GET /metrics/nodes?since=`(5초) · `GET /nodes/{key}/metrics/history` | 그대로 |
| **VM별 실시간 사용 목록** | `GET /vms/{key}/metrics`(VM 하나씩), `GET /metrics/cluster`의 `top`(범위 평균 CPU 상위 10, 메모리 RSS만) | **새 끝점 필요**: `GET /metrics/vms?since=&vms=` — 노드마다 그 노드 VM들의 `VmSample`을 한 번에(`fan_out::gather`, `/metrics/nodes`와 같은 모양), 읽을 수 있는 VM만(권한 거르기), 기능 상수 `vm-metrics-list`(모르는 옛 노드는 `unsupported`). 웹은 보이는 줄의 VM만 묻는다(240개 → 페이지 25개) |
| 위젯 배치 저장 | 없음 | 브라우저(`writePref`) — 서버 사용자 설정은 범위 밖 |
| 이전·가져오기 목록 하나 | `vmware-migration`·`vm-import` 목록 따로 | 웹이 두 목록을 합쳐 보인다(서버 없음) |
| 설정 묶어 저장 | 절마다 PATCH | 웹이 차례로 보냄(서버 없음) |

## 범위 밖

- 서버 사용자 설정(위젯 배치를 기기 사이에 같이), 클러스터 이름 바꾸기·시간대·자동 업데이트 설정, Proxmox VE·Hyper-V 원본 구현, 사용자 정의 위젯(질의로 만드는 패널), 테마 여러 개(Grafana식).
- 2.5D 인프라 맵·네트워크 구성도의 그리기 방식 자체(계획 70·75·세로 토폴로지 그대로, 이름·자리만 바뀜).

## 위험

- 메뉴 자리 이동: 계획 77에 익숙해진 사용자 — 옛 주소 넘기기·팔레트 옛 이름·바뀐 곳 한 번 알림("메뉴가 바뀌었습니다 — 관리는 아래에").
- 실시간 미니 차트 240줄: 보이는 줄만 묻고 5초 폴링, 화면 밖 줄은 멈춤. SVG 한 줄 경로(uPlot 아님)로 그려 묶음을 늘리지 않음.
- 첫 화면 묶음 예산(479 KB): 대시보드 위젯·마법사 단계는 늦게 받는 조각.
