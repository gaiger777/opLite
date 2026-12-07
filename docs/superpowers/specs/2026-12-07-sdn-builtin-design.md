# SDN 내장화(A안) — "클러스터를 만들면 SDN이 켜져 있고, 들어오는 노드는 저절로 chassis가 되며, 중앙은 Orbivisor가 맞춘다" (설계)

상위 설계: 계획 65 SDN(`2026-11-20-sdn-ovn-design.md` — 중앙·chassis Task, §7.4 거절 검사, 중앙을 투표 멤버에 따라 움직이지 않는 까닭 :125),
계획 66(`2026-11-20-sdn-ovn-plan66-design.md` — physnet·게이트웨이, `sdn-multinode` 시험), 계획 67(`2026-11-21-sdn-ovn-plan67-design.md` — 잠금·SDN 경보,
새 `sdn init`은 잠금 켬), 계획 79(RPM·OVN 전용 CA·데이터 형식·안전망 기본 규칙), 계획 86(새 클러스터에만 기본값 — `install_new_cluster_overcommit`),
계획 89(흐름 관측 — OVN ACL 로그 길), 만들기 개편 CX(`2026-12-06-create-ux-design.md` — SDN 설정 작성기 `web/src/sdn/create/SdnSetup.tsx`).

주인의 결정(2026-12-06, 남은 작업 문서 "다음 로드맵"): **A안 먼저** — 처음 설정·`cluster init`에서 SDN을 기본으로 켜고(끌 수 있음), 노드가 들어오면 chassis를
저절로 깐다(지금은 관리자가 `sdn init`·`sdn chassis install`). **B안(오프라인 OVN·OVS 꾸러미 번들)은 망 끊긴 사이트가 실제로 필요할 때** — 이 계획 밖(§16).
OVN 직접 빌드·Rust 데이터 평면은 하지 않는다. 주인은 물음 없이 권고안으로 끝까지 나아가길 바란다 — 결정은 이 문서에 적고 물음은 §17에 둔다.

목표: (1) `orbivisorctl cluster init`이 기본으로 SDN을 켠다(`--no-sdn`으로 끔) — 첫 노드에 OVN 중앙·chassis를 뒤에서 세운다. (2) 리더의 **SDN 자동 관리자**가
들어오는(또는 아직 chassis가 아닌) Linux 노드마다 `sdn-chassis-install`을 만들고, 실패하면 물러서며 다시 하고 경보를 낸다. (3) 같은 관리자가 중앙을 **홀수로만**
목표 수(기본 3)까지 늘리고, 오래 꺼진 중앙은 새 중앙을 먼저 더한 뒤 내쫓아 바꾼다. (4) 이미 있는 클러스터에는 **권하기만** 한다 — SDN이 없는 클러스터는
판을 올려도 아무것도 깔지 않고, 손으로 세운 SDN은 지금처럼 손으로 둔다. (5) 꾸러미를 못 받는 곳(망 끊김·저장소 없음·지원 안 되는 배포판)에서도
클러스터 자체는 SDN 없이 그대로 돌고, 까닭이 화면·CLI·경보에 보이며 SDN을 다시 끌 수 있다.

## 1. 지금 있는 것(조사 2026-12-07, main `5acdf7fd`)

### 1.1 클러스터 만들기·합류
- `cluster init`은 `--name`·`--socket`만 받는다(`crates/orbivisorctl/src/cli.rs:448~454`). CLI가 소켓 `/v1/init`에 `{cluster_name}`을 보내고
  (`cli.rs:9408`, `crates/orbivisord/src/control.rs:24`·`:123~131`) admin 비밀번호·CA 지문·합류 URL을 찍는다. 데몬은 위트니스면 거절하고
  (`orbivisord/src/main.rs:361`) 클러스터 CA·노드 인증서를 만든 뒤 `bootstrap::create_cluster`(`orbivisord/src/bootstrap.rs:54~90`)가 `ClusterSpec`(OVN CA 없음)·
  Node·`admin`과 **새 클러스터에만** 오버커밋 기본값(`install_new_cluster_overcommit`, `orbivisor-api/src/overcommit_api.rs:372` — 표지
  `status.created_with_overcommit_defaults`)을 쓴다. "새 클러스터만 켜고 업그레이드한 클러스터는 건드리지 않는" 선례다.
- 합류(`orbivisor-api/src/cluster.rs:577~`): 토큰 검사 → `check_version`(`:455` — 클러스터의 가장 낮은 판보다 낮은 노드는 409 `version_too_old`.
  **옛 판 노드는 새 클러스터에 들어올 수 없다**) → CSR 서명 → `NodeSpec{sdn: None}` 기록 → learner. 들어온 노드가 `register_node`로 기능·underlay·판을 적는다
  (`bootstrap.rs:243`·`:277`·`:338~359`). 합류 뒤 저절로 도는 망 일은 VXLAN `OverlayAgent`뿐(`orbivisord/src/overlay.rs`) — 새 노드가 이미 있는 VXLAN에 스스로 붙는다.
- underlay는 `[network] underlay`, 없으면 `address`의 IP(`orbivisord/src/config.rs:2290~2360`) — 보통 노드마다 따로 정할 것이 없다.

### 1.2 SDN 세우기(계획 65~67)
- API(`orbivisor-api/src/sdn.rs`): `POST /sdn`(`init_sdn` `:548` — 첫 중앙, 노드 하나), `POST /sdn/centrals`(`add_central` `:701`), `DELETE /sdn/centrals/{node}`
  (`remove_central` `:756` — 온라인이면 떠나기, 꺼졌으면 다른 중앙의 `sdn-central-kick`), `POST /sdn/chassis`(`install_chassis` `:1007` — `nodes`나 `all`), 모두
  `Kind::Sdn` 쓰기(루트 `cluster.admin`)와 `require_feature(SDN)`. 중앙 Task는 `SdnStatus.pending`을 리비전 확인 쓰기로 잡아 클러스터에서 하나(409 `sdn_busy`),
  chassis Task는 노드마다 함께. 노드 고르기 검사(`ovn_node` `:248`·`central_node` `:272`): 위트니스·macOS(`qemu-hvf`)·underlay 없음 400, 오프라인 409, 중앙은 유지보수 400.
- Task(`orbivisor-api/src/tasks/sdn.rs`): 단계 `checking`(`check_platform`·`check_foreign`) → `installing-packages`(`ensure_packages`, 실패는 `TaskFailure`
  `package_install_failed` `:741~768`) → 판 검사(`check_release` `:408` — 주·부 판이 `SdnStatus.release`와 같아야) → `writing-tls`(`ensure_ovn_tls`, OVN CA가 아직 없으면
  2초씩 15번 기다림 `:770~799`) → 중앙이면 DB·단위 → `configuring-chassis`. 모두 멱등 — 같은 요청을 다시 하면 이어서 한다. 실패한 첫 세우기는 `SdnStatus.last_error`.
- 꾸러미(`orbivisor-driver/src/ovn/host.rs`): Debian·Ubuntu는 `apt-get`(빠진 것만, `DPkg::Lock::Timeout=600`), RHEL 계열은 `dnf` — 저장소에 `ovn*`이 없으면
  `centos-release-nfv-openvswitch`(Rocky·Alma extras)를 깔고 다시 보며(`rpm_available` `:596~628`), 판 이름(`ovn26.03-host`·`openvswitch3.5`)을 SDN 판에 맞춰 고른다
  (`pick_ovn`·`pick_ovs`, `rpm_packages` `:1963`). 그 밖의 배포판은 "SDN (OVN) setup supports Debian/Ubuntu and RHEL-family …". OVN 24.03 미만 거절. 한도
  `[sdn] install_timeout_secs`(기본 1800).
- 노드 에이전트(`orbivisord/src/sdn.rs`): `Sdn` 리소스가 있을 때만 일하고 **꾸러미를 찾지도 않는다**(`:1~2`). 이 클러스터 chassis면 `ovn-remote`·`encap-ip`·TLS·
  physnet·잠금 허용 목록을 맞추고 `NodeStatus.sdn`(`ChassisState` `missing`·`configuring`·`ready`·`down`)을 알린다.
- 자리 지키기: 노드 지우기·`cluster leave`는 중앙이면 409 `sdn_central_on_node`(`check_node_removal` `sdn.rs:1081`), 반쯤 합류한 멤버는 지운 뒤 `departed`에 적고
  살아 있는 중앙이 내쫓는다(`kick_departed` `:1111`). 스케줄러는 SDN NIC VM을 준비된 chassis에만 놓는다(`orbivisor-api/src/scheduler.rs:251~263`).
- **글로 적힌 반대 결정**: "새로 합류한 노드에는 저절로 깔지 않는다 — 꾸러미 설치는 늘 명시적"(`docs/guide/network.md:405`, CLI 도움말 `orbivisorctl/src/sdn.rs:85~86`),
  계획 65 완료 기준 "`sdn init` 전에는 꾸러미를 찾지도 않음"(plan65 :67), "새 노드 자동 설치·중앙 자동 교체·SDN 끄기"는 계획 65·66·67 모두 후속 목록. 이 계획이
  앞의 둘을 뒤집는다(§3). "SDN을 쓰지 않는 클러스터는 바이트까지 같음"은 `--no-sdn`과 업그레이드한 클러스터에서 그대로 지킨다.
- 중앙 수: 1·3·5 권함, 최대 5(`MAX_CENTRALS`), 짝수면 응답 경고. 계획 65는 중앙을 **투표 멤버에 따라 움직이지 않기로** 했다 — OVN Raft 멤버 바꾸기는 DB 복사·
  따라잡기가 있어 `VoterKeeper`의 1초 승격·강등을 따르면 NB 정족수를 잃을 수 있다(spec65 :125). 이 계획은 그 까닭을 지키며 "드물게, 하나씩, 정족수 확인 뒤"만 바꾼다(§7).

### 1.3 웹
- 처음 설정 도우미는 `SETUP_STEPS = ["pool","network","backup","notify"]`(`web/src/components/setupMode.tsx:8`), 완료는 목록에서 셈(`web/src/settings/SetupGuide.tsx:35~67`),
  대시보드 `FirstSteps`(`web/src/dashboard/FirstSteps.tsx`)는 풀 → 매체 → VM. **SDN 단계가 없다.** 클러스터 만들기는 웹에 없다(CLI·설치 뒤 콘솔).
- SDN 설정은 작성기 서랍 `SdnSetup.tsx`(CX-11): 패널 셋 — 중앙(막히지 않은 투표 멤버 셋 자동, `suggestCentrals` `web/src/sdn/sdn.ts:81`)·첫 노드 주소·연결할 노드
  (기본 "다른 노드 모두"). "설치"를 누르면 **화면이** `POST /sdn` → 중앙 하나씩 `POST /sdn/centrals` → `POST /sdn/chassis`를 차례로 부르고 진행 카드를 그린다.
  SDN 상태 화면(`SdnPage.tsx`·`SdnStatusView.tsx`)은 중앙 표·chassis 표("설치"·"모든 노드에 설치")·남은 중앙 DB·잠금·경보 카드.
- 네트워크 작성기는 SDN이 준비되지 않았으면 SDN·공급자 종류를 막고 `/sdn`으로 잇는다(`web/src/networks/create/NetworkCreate.tsx:370~391`·`:523`).

### 1.4 실험실·시험
- 실험실 svc01·svc02(Rocky 10.3 aarch64, TCG)의 SDN은 손으로 세운 것 — OVN **26.03.4**(NFV SIG `ovn26.03-*`), OVS 3.5.3(계획 89 실험실). CI `ovn`(`sdn-it`, 한 노드)과
  `sdn-multinode`(`sdn-multinode-it`, 컨테이너 셋 — `cluster init c1`, `join c2,c3`, `sdn init c1`, `central add c2,c3`, `chassis install --all`)은 Ubuntu 24.04 = OVN 24.03.
- API 시험 `orbivisor-api/tests/{sdn,sdn_tasks,sdn_routing,sdn_services}.rs`는 가짜 실행기(`OvnOptions.any_os` + 기록 `CommandRunner`)로 Task 단계를 본다.

## 2. 다른 곳은 어떻게 하나 (2026-12-07, 문서 기억 바탕 — 92-1 첫 일로 다시 확인)

| 제품 | SDN이 언제 깔리나 | 새 노드 | 제어 평면 자리 |
|---|---|---|---|
| Proxmox VE 8.1+ | SDN 꾸러미가 기본 설치(데이터 평면은 Linux 브리지·VXLAN·EVPN/FRR) | 클러스터 파일 시스템으로 설정이 퍼지고 노드가 적용 | 없음(설정 배포), EVPN은 FRR |
| OpenStack(kolla·charm) | 배포 도구가 처음부터 OVN 중앙·컴퓨트에 깖 | 배포 도구가 새 컴퓨트에 깖 | 배포 도구가 정한 컨트롤러 셋(보통 3) |
| Nutanix AHV(Flow) | 기본 내장 | 저절로 | 제어 평면 VM(Prism Central) |
| VMware NSX | 따로 설치(Manager 3대 + 호스트 준비) | 전송 노드 프로필로 저절로 준비 | NSX Manager 셋 |

배울 것: (1) 새 노드 준비는 "프로필대로 저절로"가 표준이고 실패는 노드별 상태·재시도로 보인다(NSX 호스트 준비 상태). (2) 제어 평면은 셋이 기본이고 사람이 드물게 바꾼다.
(3) Proxmox처럼 꾸러미를 Orbivisor 꾸러미 의존으로 넣는 길도 있다 — 이 계획은 넣지 않는다(§17 물음 12).

## 3. 목표·목표 아님

### 3.1 목표
- 새 클러스터: `cluster init` 한 번이면 SDN이 뒤에서 서고(첫 노드 = 중앙 + chassis), 노드가 들어올 때마다 chassis가 되고, 셋째 노드가 준비되면 중앙이 셋이 된다.
- 관리자가 하는 일 없이도 실패가 보인다 — 노드별 자동 설치 상태(시도 수·마지막 까닭·다음 시도 시각·멈춤), 경보 `sdn_auto_failed`, `sdn status`.
- 끄기: 만들 때 `--no-sdn`, 준비 전이면 `sdn disable`(Sdn 리소스 지움), 준비 뒤에는 "자동 관리 끄기"(손으로 관리로 돌아감). 노드별로 chassis·중앙에서 뺄 수 있다.
- 업그레이드한 클러스터는 아무것도 바뀌지 않고, 모든 노드가 새 판이면 화면·CLI가 "SDN 켜기" 또는 "자동 관리 켜기"를 **미리 보기와 함께** 권한다.
- 지금의 손 길(`sdn init`·`central add/remove`·`chassis install`)은 그대로 있고, 자동 관리가 켜져 있으면 "지금 다시 하기"로도 쓰인다.

### 3.2 목표 아님
- 오프라인 꾸러미 번들(B안), OVN·OVS 직접 빌드, Rust 데이터 평면.
- 준비된 SDN 끄기와 OVN 지우기(꾸러미·DB·단위 치우기) — 계획 65부터의 후속 그대로.
- firewalld·SELinux 설정 바꾸기(감지와 안내만, §9), 저장소 켜기(지금처럼 NFV SIG release 꾸러미까지만).
- 기본 SDN 네트워크·라우터를 저절로 만들기(주소 계획은 사이트마다 — §17 물음 9).
- 중앙 수를 저절로 줄이기, 중앙을 투표 멤버 바뀜에 따라 옮기기.

## 4. 켜는 곳 — 기본값과 끄기 (결정 1)

### 4.1 `SdnSpec.auto` — 자동 관리의 뜻
`SdnSpec`(`orbivisor-types/src/sdn.rs:298`, `deny_unknown_fields`)에 선택 칸을 더한다:

```rust
pub struct SdnSpec {
    pub lockdown: bool,
    /// 자동 관리(계획 92). 없으면 지금처럼 손으로 관리한다(직렬화하지 않음 — 옛 바이트 그대로).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<SdnAuto>,
}

pub struct SdnAuto {
    /// 중앙 목표 수: 1·3·5(기본 3). 홀수로만 늘리고 저절로 줄이지 않는다(§7).
    pub centrals: u8,
    /// 꺼진 중앙을 바꾸기까지 기다리는 초(기본 1800, 300~86400). 유지보수 노드는 바꾸지 않는다.
    pub replace_after_secs: u32,
    /// 자동으로 chassis를 깔지 않을 노드(손으로 `sdn chassis install`은 된다)
    pub no_chassis: BTreeSet<Uuid>,
    /// 자동으로 중앙에 넣지 않을 노드(손으로 중앙에서 뺀 노드가 저절로 들어간다)
    pub no_central: BTreeSet<Uuid>,
}
```

- `auto`가 있으면 리더의 자동 관리자(§5)가 일한다. 없으면 계획 65~67과 같다. `auto`는 기능 `sdn-builtin`을 모든 노드가 알 때만 쓴다(§13 — 옛 노드는 풀지 못한다).
- 노드를 지우면 두 목록에서 그 id를 뺀다(같은 쓰기 안에서 — 노드 지우기 경로가 이미 `Sdn`을 읽는다).

### 4.2 `cluster init` (CLI 기본 켬)
- CLI: `cluster init --name prod [--no-sdn]`. 소켓 요청 `InitBody{cluster_name, sdn: Option<bool>}` — **칸이 없으면 끔**: 옛 CLI·소켓을 직접 부르는 시험·`orbivisor-devserver`는
  지금과 바이트까지 같다. 새 CLI는 늘 `sdn: true|false`를 보낸다.
- 데몬(`bootstrap::create_cluster`)이 `sdn == Some(true)`면 첫 노드가 OVN을 돌릴 수 있는지 **꾸러미를 깔지 않고** 본다: Linux, 배포판 계열이 Debian·RHEL(`distro.rs`),
  underlay 있음, `[sdn]` 꾸러미 목록이 비지 않음. 되면 같은 쓰기 묶음에서 `Sdn{spec: {lockdown: true, auto: Some(SdnAuto::default())}, status: Bootstrapping}`을 만들고
  **OVN CA도 곧바로** 만든다(`ensure_ovn_ca`와 같은 몸 — 첫 `sdn-init`이 `writing-tls`에서 리더 청소 틱을 기다리지 않게). 안 되면 SDN 없이 만들고 까닭을 돌려준다.
- 응답·CLI 출력에 한 줄: `SDN (OVN): setting up in the background on n1 — orbivisorctl sdn status` 또는 `SDN (OVN): off (this node runs macOS; …)`·`off (--no-sdn)`.
  `cluster init`은 꾸러미 설치를 기다리지 않는다(apt가 몇 분 걸릴 수 있고 망이 없으면 끝나지 않는다).
- 새 클러스터 표지 `SdnStatus.auto.created_with_cluster = true`(화면 문구 "클러스터를 만들 때 켬"과 경보 기본 규칙 설치 판단 — §6.4).

### 4.3 끄기
| 언제 | 어떻게 | 무엇이 남나 |
|---|---|---|
| 만들 때 | `cluster init --no-sdn` | 아무것도(지금과 같음) |
| 준비 전(설치가 실패 중) | `sdn disable` = `DELETE /sdn` — `phase == bootstrapping`이고 중앙·`pending`·끝나지 않은 SDN Task가 없을 때만(아니면 409 `sdn_busy`·`sdn_exists`) | 첫 노드에 반쯤 깔린 꾸러미(지우지 않음 — 다음 켜기에서 이어 씀) |
| 준비 뒤 | `sdn auto off` = `DELETE /sdn/auto` | SDN 그대로, 손 관리로 돌아감 |
| 노드 하나 | `sdn auto set --no-chassis n4` / `--no-central n2` | 그 노드의 이미 깐 chassis·중앙은 그대로 |

준비된 SDN 자체를 끄고 OVN을 지우는 것은 후속(§16).

## 5. 자동 관리자 — 구조 (결정 2)

- 리더에서만 도는 `SdnAutoKeeper`(`orbivisor-api/src/sdn_auto.rs`, 새): `Sdn`·Node·Task watch(2초 모음) + 30초 틱. `VoterKeeper`·경보 엔진처럼 리더가 바뀌면 새 리더가
  Raft만 보고 이어서 한다. **판단은 순수 함수** `orbivisor_types::sdn::auto::plan(inputs) -> Vec<AutoAction>`(입력: `Sdn`, 노드 목록, 끝나지 않은 SDN Task, 지금 시각,
  메모리의 "꺼진 지 얼마" 표)이고 관리자는 그 결과를 API와 **같은 함수**로 실행한다 — `sdn.rs`의 `init_sdn`·`add_central`·`remove_central`·`install_chassis` 몸을
  `Principal` 없는 `sdn_ops::{init, add_central, remove_central, install_chassis}`로 나누고 API 처리기와 관리자가 함께 부른다(검사·409·`pending` 잡기가 한 곳).
- 한 틱에 하는 일: 중앙 Task(`init`·중앙 더하기·빼기·내쫓기)는 많아야 하나(지금 규칙 — `pending`이 있으면 쉰다), chassis 설치는 동시에 많아야 4개(저장소 몰림 막기).
- 관리자가 만든 Task는 백업 일정(`backup_jobs.rs`)이 만든 Task처럼 사람 없이 생긴다. 감사 기록은 그 선례를 따르고(92-2 첫 일에서 확인) 설명에 `sdn auto: …`를 붙인다.
- 기능 `sdn-builtin`을 모든 노드가 알지 않으면 아무것도 하지 않는다(새 클러스터는 처음부터 앎, 옛 노드는 들어올 수 없음 — §1.1).
- 관리자 상태는 `SdnStatus.auto: Option<SdnAutoState>`에 쓴다(바뀔 때만):

```rust
pub struct SdnAutoState {
    pub created_with_cluster: bool,
    /// 노드마다 자동 설치 기록(chassis·중앙 역할 따로)
    pub nodes: BTreeMap<Uuid, AutoNodeState>,
    /// 마지막으로 한 일(화면 한 줄): "added central n3", "installing chassis on n4 (attempt 2)" …
    pub last_action: Option<String>,
    /// 지금 왜 더 못 하나: "1 central: 2 more ready chassis needed for 3", "no quorum: …" …
    pub waiting: Option<String>,
    pub sdn_rules_installed: bool,
}
pub struct AutoNodeState {
    pub role: AutoRole,            // chassis | central | init
    pub task: Option<Uuid>,        // 관리자가 만든 끝나지 않은(마지막) Task
    pub attempts: u32,
    pub last_error: Option<String>,
    pub last_code: Option<String>, // TaskFailure 코드
    pub next_at: Option<u64>,      // 유닉스 초 — 이 전에는 다시 하지 않음
    pub blocked: bool,             // 영구 오류 — 노드 상태가 바뀌거나 손으로 다시 할 때까지 멈춤
}
```

`next_at`을 Raft에 두므로 리더가 바뀌어도 물러서기가 이어진다. "꺼진 지 얼마"(중앙 바꾸기)만 리더 메모리 — 리더가 바뀌면 다시 셈(늦게 바꾸는 쪽이라 안전).

## 6. chassis 자동 설치 (결정 3)

### 6.1 누가 대상인가
`auto`가 있고 `phase == ready`(중앙이 있어야 chassis가 붙는다 — 첫 세우기 노드는 `sdn-init`이 chassis까지 함)일 때, 노드마다:
위트니스 아님 · `qemu-hvf` 아님 · underlay 있음 · 온라인 · `no_chassis`에 없음 · `status.sdn`이 없거나 `chassis == missing` · 그 노드의 끝나지 않은 `sdn-chassis-install`이
없음 · `blocked` 아님 · `next_at` 지남 → `sdn_ops::install_chassis([node])`. 유지보수 노드도 된다(지금 손 길과 같음 — VM이 없어 깔기에 좋은 때).
`down`·`configuring`은 에이전트가 맞추는 일이라 다시 깔지 않는다(경보 `sdn_chassis_down`이 알림).

### 6.2 합류와 이어지는 모습
노드가 들어오면 `register_node`가 기능·underlay를 쓰는 즉시 관리자 watch가 깨어 Task를 만든다(보통 합류 뒤 몇 초). 합류 자체는 기다리지 않는다.
CLI `cluster join` 출력 끝 줄 "SDN (OVN): this node becomes a chassis automatically — orbivisorctl sdn status", 웹 "노드 추가" 대화상자에 같은 안내,
노드 목록에 chassis 칩(설치 중·준비됨·실패 — 다음 시도 시각). 준비 전 노드에는 스케줄러가 SDN NIC VM을 놓지 않는다(지금 규칙 그대로).

### 6.3 실패와 물러서기
관리자는 Task를 만들 때 `AutoNodeState.task`(Task id)를 적고, Task 끝(`tasks/sdn.rs` `finished`)이 그 id와 같으면 `AutoNodeState`를 고친다
(Task 칸을 늘리지 않음 — 손으로 만든 Task는 기록을 지우기만 함, §10). 실패를 둘로 나눈다(`TaskFailure` 코드):

| 종류 | 코드 | 예 | 다음 |
|---|---|---|---|
| 일시 | `package_install_failed`(망·미러·dpkg 잠금·디스크), `node_offline`, 그 밖의 모르는 오류 | 망 끊김, 미러 5xx, 디스크 가득 | 2분 → 10분 → 30분 → 1시간 → 그 뒤 6시간마다 |
| 영구 | 새 `sdn_unsupported_host`(배포판·플랫폼), 새 `sdn_foreign_ovn`(`check_foreign` 거절), 새 `sdn_release_mismatch`(`check_release`), 새 `sdn_no_ovn_packages`(NFV 저장소를 켤 수 없음·판 없음) | RHEL 본판에 NFV 저장소 없음, 다른 OpenStack OVN, Ubuntu·Debian이 섞여 OVN 판이 다름 | `blocked = true` — 그 노드의 판·기능·`status.sdn`·underlay가 바뀌거나 손으로 `sdn chassis install` 하면 풂 |

- 드라이버 `OvnError`에 종류를 붙이고(`Unsupported`·`Foreign`·`ReleaseMismatch`·`NoPackages`·나머지) Task가 코드로 옮긴다. 메시지는 지금 글 그대로(까닭이 이미 담김).
- 손으로 `POST /sdn/chassis`(그 노드나 `all`)는 `attempts`·`next_at`·`blocked`를 지우고 곧바로 깐다("지금 다시").

### 6.4 경보
- 새 조건 `sdn_auto_failed`(대상 노드, 리더): 그 노드 `attempts >= 2`이거나 `blocked`. 글 "SDN (OVN) automatic setup on n4 keeps failing (attempt 3, next try 12:40): <까닭>"
  · "… stopped: <까닭>; fix it and run `orbivisorctl sdn chassis install n4`". 첫 세우기(`init`)와 중앙 더하기 실패도 같은 조건(대상은 그 노드).
- 기본 안전 규칙(계획 79 `default_safety_rules`)에 `default-sdn-auto-failed`(warning, 0초)를 더한다 — 이미 깔린 클러스터에도 한 번(용량 조건처럼 표지
  `status.alerts.sdn_auto_defaults_installed`, 모든 노드가 `sdn-builtin`을 알 때). 조건이 `auto`가 없으면 대상을 내지 않으므로 손 관리 클러스터에서는 울리지 않는다.
- SDN 경보 묶음(계획 67 "SDN 경보 켜기" 여덟): 자동 관리로 SDN이 **처음** `ready`가 될 때 리더가 대상 없이 한 번 깐다(`sdn_rules_installed`, 같은 이름이 있으면 둠).
  손으로 세운 SDN은 지금처럼 버튼.

## 7. 중앙 자동 배치 (결정 4)

### 7.1 늘리기 — 홀수로만
- 후보: chassis `ready`(꾸러미가 깔리는 노드임이 증명됨)·온라인·유지보수 아님·`no_central`에 없음·이미 중앙 아님·이 SDN DB를 가진 남은 멤버 아님·OVN 주·부 판이 `release`와 같음.
- 순서: Raft 투표 멤버 먼저 → 지금 중앙과 다른 영역(`ZONE_LABEL`) 먼저 → 이름 순. (투표 멤버를 따르되 투표 멤버가 바뀐다고 옮기지는 않는다 — spec65 :125의 까닭.)
- 몇 개로: `want = min(auto.centrals, 1 + 후보 수)`를 넘지 않는 **가장 큰 홀수**. 지금 수가 그보다 작으면 하나 더한다(다음 틱에 또 하나). 즉 1 → 3은 후보가 둘일 때만
  시작하고, 노드가 둘인 클러스터는 중앙 하나로 둔다(둘은 하나보다 덜 견딤). 중간의 2는 잠깐뿐(짝수 경고 헤더는 관리자가 무시, 화면 `waiting`에 "adding central 2 of 3").
- 목표보다 많으면(손으로 더함) 줄이지 않는다.

### 7.2 바꾸기 — 꺼진 중앙
- 중앙 노드가 `online == false`로 `replace_after_secs`(기본 30분) 넘게 이어지고, 유지보수가 아니고, **살아 있는 중앙이 NB·SB 정족수**(알린 `CentralHealth`로 셈)이고,
  후보가 있으면: ① 후보를 중앙으로 더하고(`sdn-central-add` — 정족수가 있으므로 커밋됨) ② 다음 틱에 꺼진 중앙을 `sdn_ops::remove_central`(꺼졌으므로 `sdn-central-kick`)로 뺀다.
  더한 뒤 빼므로 바꾸는 동안 견딜 수 있는 장애가 줄지 않는다.
- 후보가 없으면 바꾸지 않는다(빼기만 하면 견디는 수가 늘지 않음) — `waiting`에 "central n2 offline for 41m; no node can replace it"와 기존 `sdn_central_down` 경보.
- 정족수가 없으면(셋 중 둘이 죽음) 아무것도 하지 않는다 — `sdn_quorum_lost`(critical)와 안내서의 손 복구.
- 꺼진 중앙이 나중에 돌아오면 "남은 중앙 DB"(stray)로 보인다. 자동 관리는 **온라인 stray를 저절로 치운다**(`sdn-central-remove` — DB 이름만 바꿈), 그 노드는 chassis로 남는다.

### 7.3 손으로 바꾼 것과 함께
- `DELETE /sdn/centrals/{node}`(손 빼기)는 `auto`가 있으면 그 노드를 `no_central`에 더한다(같은 리비전 확인 쓰기) — 관리자가 곧바로 다시 넣지 않게. 응답 경고 줄에
  "automatic management will not make n2 a central again; `sdn auto set --allow-central n2` to undo". 목표보다 적어지면 다른 후보로 채운다.
- 노드 지우기·`cluster leave`의 409 `sdn_central_on_node` 글에 자동 관리면 "run `orbivisorctl sdn central remove n2` first; automatic management adds another central"를 더한다.
  웹 노드 지우기 대화상자는 그 노드가 중앙이면 "중앙 넘기고 지우기"(빼기 Task 끝 → 지우기)를 한 단추로.
- 손 `POST /sdn/centrals`는 그대로(관리자가 바쁘면 409 `sdn_busy` — 같은 `pending`).

## 8. 이미 있는 클러스터·업그레이드 (결정 5)

| 지금 | 판을 올리면 | 권하는 것 |
|---|---|---|
| SDN 없음 | 아무것도 깔지 않고 바이트 그대로(Sdn 리소스 없음 → 관리자·에이전트 쉼) | 모든 노드가 `sdn-builtin`이면 SDN 화면·처음 설정 도우미에 "SDN 켜기" 제안 카드(미리 보기 → 켜기), CLI `cluster status`의 한 줄 "SDN: off — `orbivisorctl sdn enable --dry-run`" |
| 손으로 세운 SDN(`auto` 없음) | 그대로 손 관리 | SDN 화면 "자동 관리 켜기" 카드(미리 보기: chassis를 깔 노드, 더할 중앙, 못 하는 노드와 까닭) |
| 섞인 판(일부만 올림) | `PUT /sdn/auto`·`sdn enable` 409 `cluster_upgrading`, 관리자 쉼 | 제안 카드를 숨김 |

- 켜기 API는 하나: `PUT /sdn/auto`(본문 `SdnAuto` + 선택 `node`·`address` — Sdn이 없을 때 첫 세우기 노드·주소). Sdn이 없으면 만들고(잠금은 `sdn-services`를 모두 알면 켬 —
  지금 `sdn init` 규칙), 있으면 `auto`만 쓴다. `?dry_run=true`는 쓰지 않고 `AutoPreview{init_node, centrals_to_add, chassis_to_install, skipped: [{node, reason}]}`
  (같은 순수 `plan`을 "모두 성공한다면"으로 끝까지 돌린 결과)를 돌려준다.
- 제안 카드는 "나중에"로 닫을 수 있다(사용자 설정 `web.dismissed`에 — 서버 상태를 바꾸지 않음). 강제로 켜는 길은 없다.

## 9. 실패 모드

| 상황 | 무엇이 보이나 | 클러스터는 | 고치는 길 |
|---|---|---|---|
| 첫 노드 인터넷 없음(`cluster init` 뒤) | `sdn status` 단계 bootstrapping·`last_error`·자동 상태 "attempt 3, next 13:10", 경보 `sdn_auto_failed` | 단순 네트워크·VM 모두 됨. SDN 네트워크 만들기 409 `sdn_not_ready`(글에 "being set up automatically; last error: …") | 망을 고치면 다음 시도에 이어짐, 급하면 `sdn init n1`(지금 다시), 포기하면 `sdn disable` |
| 새 노드만 미러를 못 봄 | 그 노드 chassis 실패 기록·경보 | 그 노드에 SDN VM을 놓지 않음 | 위와 같음 |
| RHEL 본판(NFV release 꾸러미 없음)·지원 안 되는 배포판 | `blocked`, 까닭 글(지금 글 — "enable the NFV SIG repository") | 같음 | 저장소를 켜고 `sdn chassis install NODE` |
| 섞인 배포판의 OVN 판 다름(Ubuntu 24.04 24.03 + Debian 13 다른 판 등) | `blocked` `sdn_release_mismatch`(지금 글) | 그 노드만 SDN 없음 | 같은 판을 깔 수 있게 하고 다시, 또는 `--no-chassis` |
| 노드에 다른 OVN·OpenStack | `blocked` `sdn_foreign_ovn` | 그 노드만 | 그 OVN을 치우고 다시, 또는 `--no-chassis` |
| firewalld가 Geneve·6641~6645를 막음(Rocky 기본) | chassis `configuring`에 머묾 → 기존 `sdn_chassis_down`. **새**: chassis Task의 `checking` 단계가 firewalld가 돌고 underlay 인터페이스의 영역이 그 포트를 받지 않으면 경고 줄(Task 경고·`NodeSdn.error`에 "firewalld zone public does not allow 6081/udp, 6641-6645/tcp") | 같음 | 안내서의 `firewall-cmd` 한 줄. Orbivisor는 firewalld를 바꾸지 않는다(§17 물음 7) |
| 첫 노드가 macOS·위트니스·underlay 없음 | `cluster init` 출력 "SDN (OVN): off (…)" | SDN 없이 만들어짐 | Linux 노드가 들어온 뒤 `sdn enable` |
| 중앙 하나가 30분 넘게 꺼짐 | `sdn_central_down` → 후보 있으면 바꿈(`last_action`) | VM 흐름은 남음, 제어는 정족수로 계속 | 저절로 |
| 중앙 정족수 잃음 | `sdn_quorum_lost` critical, 관리자 쉼 | 새 포트·바꿈이 OVN에 안 감 | 안내서 손 복구(노드 되살리기) |
| 중앙 더하기 중 실패 | 그 노드 `central` 기록 실패·물러서기, 지금 정리(떠나기·DB 이름 바꾸기) | 그대로 | 저절로 다시, 세 번 뒤 경보 |
| 리더가 바뀜 | 없음(Task는 Raft, `next_at`도 Raft) | 그대로 | — |
| 관리자 Task와 손 Task가 겹침 | 관리자는 `pending`이 있으면 쉼, 손 요청은 지금처럼 409 `sdn_busy` | — | — |

## 10. API·CLI 요약

| 무엇 | API | CLI | 권한 |
|---|---|---|---|
| 켜기(없으면 만들고 자동 관리) | `PUT /sdn/auto`(`{centrals?, replace_after_secs?, no_chassis?, no_central?, node?, address?}`, `?dry_run=true` → `AutoPreview`) | `sdn enable [--centrals 3] [--node n1] [--address …] [--dry-run]`, `sdn auto on [--dry-run]`(Sdn이 있을 때) | 루트 `cluster.admin` |
| 바꾸기 | 같은 `PUT`(통째) | `sdn auto set --centrals 5 \| --replace-after 1h \| --no-chassis n4 \| --allow-chassis n4 \| --no-central n2 \| --allow-central n2` | 같음 |
| 자동 관리 끄기 | `DELETE /sdn/auto` | `sdn auto off` | 같음 |
| 준비 전 SDN 끄기 | `DELETE /sdn`(bootstrapping·중앙 없음·Task 없음만) | `sdn disable` | 같음 |
| 보기 | `GET /sdn` — `SdnView.auto: Option<SdnAutoView>`(뜻 + 상태 + 노드 이름) | `sdn status`에 "AUTO" 절(목표·대기 까닭·마지막 일·노드 표 ROLE·ATTEMPTS·NEXT·ERROR) | `cluster.read` |
| 만들기 | 소켓 `/v1/init` `sdn` | `cluster init [--no-sdn]` | 노드 root |

- 손 길(`POST /sdn`·`/sdn/centrals`·`DELETE /sdn/centrals/{node}`·`POST /sdn/chassis`)은 그대로이고 그 노드의 자동 기록을 지운다(지금 다시). `POST /sdn`은 Sdn이
  `auto`로 이미 만들어져 bootstrapping이면 "그 노드로 지금 세우기"다(지금 `moved_init` 규칙 그대로).
- 선언형(계획 73): `Sdn`은 선언형 종류가 아니다 — 바꾸지 않는다. 설정 이력은 `Sdn` 리소스 쓰기를 지금처럼 적는다(`auto` 칸이 보임, 비밀 없음).
- OpenAPI·`schema.d.ts`를 다시 만든다.

## 11. 웹 (결정 6)

- **`SdnSetup` 작성기 → "SDN 켜기"**: 기본 패널 하나 "Orbivisor가 관리"(켬) — 중앙 목표(1·3·5, 기본 3)·첫 노드(자동 = 서버가 고름, 고를 수 있음)·주소(선택)·
  "자동으로 넣지 않을 노드"(접힘). 단추 "켜기" → `PUT /sdn/auto`. 보내기 전 미리 보기(`?dry_run=true`)를 서랍 오른쪽 요약에 그린다("n1에 중앙·chassis, n2·n3 chassis 뒤
  중앙, n4는 macOS라 빠짐"). 진행 카드는 **화면이 요청을 차례로 부르지 않고** `GET /sdn` watch의 `auto`(마지막 일·대기 까닭·노드 표)와 Task 단계를 그린다 — 서랍을
  닫아도 계속된다. "직접 고르기"(접힘)를 켜면 지금 패널 셋과 지금 차례 실행(손 관리 — `auto` 없음)이 그대로 나온다.
- **SDN 상태 화면**: "자동 관리" 구획(켬·끔, 목표, 대기 까닭, 마지막 일, 빠진 노드, 끄기·바꾸기), chassis 표 줄마다 자동 칸(시도·다음 시각·멈춤 까닭 + "지금 다시"),
  준비 전이면 위 띠 "자동으로 세우는 중 — 마지막 오류 …"와 "SDN 끄기"(`DELETE /sdn`). 손 관리면 "자동 관리 켜기" 카드(미리 보기 대화상자).
- **처음 설정 도우미**(`SetupGuide.tsx`): 맨 앞에 SDN 줄 — 켜져 세우는 중(진행·실패 까닭), 준비됨(✓), 꺼짐("SDN 켜기" → 작성기). 단계 목록 `SETUP_STEPS`에 넣지 않고
  상태 줄로 둔다(만들 일이 아니라 켜짐 상태). 네트워크 단계는 SDN이 준비되면 작성기의 종류 기본값을 "SDN(OVN)"으로(아니면 지금 기본).
- **업그레이드 제안**: SDN 화면 빈 상태와 처음 설정 도우미에 "SDN 켜기" 제안(§8), "나중에"로 닫음.
- **노드**: 목록에 chassis 칩, "노드 추가" 대화상자 안내 한 줄, 노드 지우기의 "중앙 넘기고 지우기"(§7.3).
- 옛 서버(`sdn-builtin` 없음)면 자동 관리 칸·제안을 숨기고 지금 화면 그대로. i18n ko/en, 도움말.
- 첫 화면 묶음은 늘지 않는다 — SDN 작성기·상태는 늦은 조각, 처음 설정 도우미의 SDN 줄은 `GET /sdn` 하나와 문구 몇 줄.

## 12. 권한·보안

- 켜기·바꾸기·끄기·준비 전 지우기는 `Kind::Sdn` 쓰기(루트 `cluster.admin`) — 지금 SDN 쓰기와 같다. 보기 `cluster.read`. 폴더 위임자는 SDN 화면을 보지 않는다(지금과 같음).
- 자동 설치는 **사람이 이미 켠 뜻**(`cluster init`의 기본 또는 `PUT /sdn/auto`) 아래에서만 꾸러미를 깐다 — 업그레이드만으로는 어떤 노드에도 꾸러미를 깔지 않는다.
- 꾸러미는 노드에 켜진 배포판 저장소에서만(지금 길 — 서명 검사는 apt·dnf). 새 저장소를 더하는 것은 지금처럼 NFV SIG release 꾸러미뿐.
- 들어오는 노드는 합류 토큰(1시간·한 번)을 가진 사람만 넣을 수 있으므로 "노드가 들어오면 깐다"가 새 권한 길을 만들지 않는다. 합류 경보 `node_joined`(warning)는 그대로.
- 잠금(계획 67)은 새 Sdn에서 켬 — 허용 목록이 노드 들고 남을 1초 안에 따른다(지금 그대로).

## 13. 판·호환·데이터 형식

- 기능 `sdn-builtin`(`FEATURES` 끝, `AI_CREATE_DRAFT` 뒤 — `node.rs:1606`의 끝 시험 고침): `SdnSpec.auto`·`SdnStatus.auto`·소켓 `sdn`·`PUT/DELETE /sdn/auto`·`DELETE /sdn`·
  `TaskFailure` 새 코드 넷·경보 조건 `sdn_auto_failed`·`status.alerts.sdn_auto_defaults_installed`. 모든 노드가 알 때만 쓴다(409 `cluster_upgrading`), 관리자도 그때만 돈다.
- 새 클러스터는 첫 노드만 있으므로 처음부터 앎. 옛 판 노드는 `version_too_old`로 들어오지 못한다 — 그래서 새 클러스터에 옛 노드가 `SdnSpec.auto`를 못 푸는 일은 없다.
- `data-format.txt`: 저장 자료형이 바뀌지만 기능 상수로 막혀 섞인 판에서 쓰이지 않음 → **같은 번호 1**에 판단 주석(계획 81·83과 같은 규칙). `auto`를 켠 뒤 앞 판으로
  되돌리기는 지원하지 않는다(계획 62 `folders`와 같음 — 안내서에 적음).
- 웹은 `features`를 보고 칸을 숨긴다(§11).

## 14. 시험

- **순수(types)**: `auto::plan` 표 — chassis 대상 거르기(위트니스·macOS·underlay·오프라인·`no_chassis`·이미 준비·도는 Task·`blocked`·`next_at`), 동시 4개, 물러서기 표
  (2m·10m·30m·1h·6h), 영구/일시 나눔, 중앙 홀수 늘리기(노드 1·2·3·4·5·6, 목표 1·3·5, 후보 순서 투표 멤버·영역·이름), 줄이지 않음, 바꾸기(30분 전·뒤, 유지보수, 정족수
  없음, 후보 없음 → 대기 글, 더한 뒤 빼기 두 틱), stray 치우기, `no_central`, `pending` 있으면 중앙 일 없음, 미리 보기가 같은 함수. 직렬화: `auto` 없으면 옛 바이트 그대로.
- **API(FakeStorage·Mock — `orbivisor-api/tests/sdn_auto.rs` 새, 기존 `Env`)**: 관리자 틱을 시험에서 직접 부르는 `SdnAutoKeeper::tick_once`. Task는 돌리지 않고
  (시험 노드의 `config.sdn` 없음) 만든 Task를 보고 상태를 손으로 끝내 다음 틱을 본다 — 새 클러스터 흉내(Sdn auto bootstrapping → `sdn-init` 하나), 노드 셋 합류 →
  chassis 셋 → 준비 → 중앙 둘 차례로, 실패 코드별 `next_at`·`blocked`·경보 조건, 손 `POST /sdn/chassis`가 기록을 지움, 손 중앙 빼기 → `no_central`, `PUT /sdn/auto`
  (만들기·바꾸기·`dry_run` 미리 보기·operator 403·섞인 판 409), `DELETE /sdn`(준비 전만), `DELETE /sdn/auto`, 노드 지우기가 목록에서 id를 뺌, SDN 경보 묶음 한 번.
  가짜 실행기(`sdn_tasks.rs`의 것)로 꾸러미 실패 → 코드 분류 Task 끝까지 한 경우.
- **orbivisord**: `bootstrap` 단위 — `sdn: Some(true)` + 가짜 호스트(Linux·Debian·underlay) → Sdn·OVN CA를 만든다, macOS·`Other` 배포판 → 만들지 않고 까닭, `None` → 지금과 같은
  기록(바이트). 기능 목록 시험.
- **CLI**: `cluster init --no-sdn` 요청 본문, `sdn enable|auto|disable` 본문·`--dry-run` 표, `sdn status` AUTO 절(가짜 API `fake_api.rs`).
- **실제(Linux 전용 `*-it`, CI)**: `sdn-it`(한 노드, Ubuntu 24.04): `cluster init`(기본 켬) → 자동 `sdn-init` → ready·chassis·SDN 경보 묶음, 망 끊김 흉내(시험 전용
  `ORBIVISOR_TEST_SDN_APT_PROXY`로 apt를 닿지 않는 프록시에) → 실패·`next_at`·경보 → 고침 → "지금 다시" → ready. `sdn-multinode-it`: 둘로 나눔 — 지금 손 길 한 판은
  그대로 두고 **자동 판**을 더함(`cluster init c1` → join c2·c3 → 손 명령 없이 chassis 셋·중앙 셋, c3 `docker kill` + 시험용 `replace_after_secs`(300 최소를 시험만
  `ORBIVISOR_TEST_SDN_REPLACE_AFTER_SECS`로 30초) → 후보 없음 대기 글, 넷째 컨테이너 c4 합류 → c4가 중앙으로 더해지고 c3 내쫓김). 컨테이너 넷은 자동 판에서만.
- **웹(vitest·msw)**: 켜기 작성기 보내기 꼴·미리 보기·직접 고르기(지금 시험 그대로 통과), 상태 화면 자동 구획·chassis 자동 칸·지금 다시·준비 전 끄기, 처음 설정 SDN 줄 세 상태,
  네트워크 단계 종류 기본, 제안 카드·나중에, 노드 칩·추가 안내·중앙 넘기고 지우기, 옛 서버 숨김. 스크린샷 1440·390 × ko/en 넘침 0·axe 0. e2e 하나(처음 설정 → SDN 줄 준비됨 —
  devserver는 SDN을 돌리지 못하므로 msw 흉내).

### 14.1 실험실 확인(92-6, **2026-12-14 뒤**)
실험실 `lab` 클러스터(svc01·svc02, Rocky 10 aarch64, 손으로 세운 SDN, OVN 26.03.4)를 그대로 쓴다 — 새 클러스터 기본 켬은 CI가 본다(실험실 노드는 둘뿐이고 지금 클러스터를
깨지 않는다). ① 배포 뒤 아무것도 바뀌지 않음(`auto` 없음, 꾸러미·단위 그대로) ② "자동 관리 켜기" 미리 보기(노드 둘 — 중앙 1 그대로, chassis 할 일 없음) → 켬
③ svc02 `cluster leave` → 다시 합류 → 손 명령 없이 chassis 준비(합류에서 준비까지 걸린 시간) ④ svc02에서 NFV 저장소를 끄고(`dnf config-manager --disable`) OVN 꾸러미를 지운 뒤
다시 합류 → 실패·물러서기·경보 → 저장소 켬 → "지금 다시" → 준비 ⑤ firewalld 경고 줄(일부러 public 영역에서 6081을 뺐다가 되돌림) ⑥ 자동 관리 끄기 → 손 관리로 돌아감.
치우기: 바꾼 저장소·firewalld를 되돌린다. 실험실의 `test-vm`·`sus78`·`s78-*`·`lk78`은 건드리지 않는다.

## 15. 위험

| 위험 | 대응 |
|---|---|
| 기본 켬이 시험·개발 클러스터마다 apt를 부름 | 소켓 칸이 없으면 끔(시험·devserver 그대로), CLI만 기본 켬, macOS·`Other`는 끈 채 만듦 |
| 망 없는 사이트의 첫 경험이 "실패 경보" | `cluster init` 출력과 안내서가 "인터넷이 필요, 아니면 `--no-sdn`"을 먼저 말함, 실패해도 클러스터는 정상, `sdn disable` 한 줄, B안은 후속 |
| 자동 설치가 원치 않는 노드(저장 전용·다른 OVN)에 꾸러미를 깖 | `check_foreign`이 남의 OVN은 거절(지금), `no_chassis`, 웹 노드 추가 안내 |
| 중앙 자동 바꾸기가 잠깐 꺼진 노드를 내쫓음 | 30분 기본·유지보수 제외·리더 바뀌면 다시 셈, 돌아온 노드는 stray로 자동 치움(chassis로 남음) |
| OVN Raft 바꾸기 중 정족수 잃음 | 한 번에 하나(`pending`), 정족수 확인 뒤만, 더한 뒤 빼기 |
| 섞인 배포판의 OVN 판 다름 | `blocked`로 멈추고 까닭, 클러스터 판 `release`는 첫 중앙이 정함(지금 규칙) |
| 저장소 몰림(노드 여럿이 함께 합류) | 동시 4개 |
| firewalld가 조용히 막음 | 감지 경고 + 기존 chassis 경보, 안내서 한 줄 |
| 관리자와 사람이 같은 것을 바꿈 | 같은 `pending`·같은 `sdn_ops` 검사, 손 빼기는 `no_central`로 남음 |
| 기존 글("저절로 깔지 않는다")을 믿던 운영자 | 업그레이드는 아무것도 바꾸지 않음, 안내서·출시 글에 바뀐 기본 |

## 16. 범위 밖·후속
- **B안 — 오프라인 OVN·OVS 꾸러미 번들**: 망 끊긴 사이트가 실제로 필요할 때. 배포판 원본 꾸러미를 재빌드 없이(서명 그대로, OS 업데이트가 덮음) 처음 설치용으로만 넣고,
  CI가 번들 판의 알려진 CVE를 검사. 이 계획의 `ensure_packages`에 "로컬 꾸러미 디렉터리 먼저" 한 단계를 더하는 자리만 남긴다(§6.3의 `sdn_no_ovn_packages` 글이 번들을 가리킬 수 있게).
- 준비된 SDN 끄기와 OVN 지우기, 중앙 줄이기, 투표 멤버 따라 중앙 옮기기.
- firewalld 포트 저절로 열기, 합류 명령의 `--no-sdn-chassis`(합류할 때 `no_chassis`에 넣기), 기본 SDN 네트워크·라우터 만들기, OVN 판 올리기 자동(지금 `release` 고정).

## 17. 주인에게 물을 것 (권고 기본값과 함께)
1. **`cluster init` 기본** — CLI는 켬(`--no-sdn`으로 끔), 소켓 요청에 칸이 없으면 끔(시험·devserver·옛 스크립트 그대로). 권고: **그대로**(§4.2).
2. **켤 수 없는 첫 노드**(macOS·지원 안 되는 배포판·underlay 없음) — 실패시키지 않고 SDN 없이 만들고 까닭을 찍음. 권고: **그대로**.
3. **중앙 목표 수** — 3(1·3·5 고름), 홀수로만 늘림, 저절로 줄이지 않음, 후보는 chassis가 준비된 노드·투표 멤버·다른 영역 먼저. 권고: **그대로**(§7.1).
4. **꺼진 중앙 바꾸기** — 30분(`replace_after_secs`, 5분~24시간) 꺼짐 + 정족수 + 후보가 있을 때 더한 뒤 내쫓음, 유지보수 노드 제외. 대안: 바꾸지 않고 경보만(계획 65~67). 권고: **바꿈**(§7.2).
5. **chassis 재시도** — 2분·10분·30분·1시간 뒤 6시간마다, 영구 오류는 멈춤(노드가 바뀌거나 손으로 다시 할 때까지), 경보는 두 번째 실패부터. 권고: **그대로**(§6.3·§6.4).
6. **이미 있는 클러스터** — 강제하지 않고 제안(미리 보기·나중에), 손으로 세운 SDN은 `auto` 없이 그대로. 권고: **그대로**(§8).
7. **firewalld** — 바꾸지 않고 감지해 경고(Task 경고·노드 오류 글). 대안: Orbivisor가 underlay 영역에 포트를 엶. 권고: **감지만**(§9).
8. **SDN 경보 묶음 자동 설치** — 자동 관리로 처음 준비될 때 대상 없이 한 번, `sdn_auto_failed`는 기본 안전 규칙에. 권고: **그대로**(§6.4).
9. **기본 SDN 네트워크** — 만들지 않음(주소 계획은 사이트마다). 처음 설정의 네트워크 단계가 SDN 종류를 기본으로 고름. 권고: **그대로**(§11).
10. **SDN 끄기** — 준비 전 끄기(`DELETE /sdn`)와 자동 관리 끄기만, 준비된 SDN 끄기·OVN 지우기는 후속. 권고: **그대로**(§4.3).
11. **기능 상수** — 하나 `sdn-builtin`. 권고: **하나**(§13).
12. **Orbivisor deb에 OVN 의존** — 넣지 않음(끈 클러스터에도 ovs-vswitchd·ovn-controller가 돌게 되고 RHEL 길과 갈림). B안 때 다시. 권고: **넣지 않음**(§2).
13. **손으로 뺀 중앙** — `no_central`에 넣어 자동이 다시 넣지 않음(되돌리기 `--allow-central`). 권고: **그대로**(§7.3).
14. **실험실** — 12/14 뒤 지금 `lab` 클러스터에서 업그레이드 제안·다시 합류 자동 chassis·저장소 끊김 실패와 회복·firewalld 경고. 새 클러스터 기본 켬은 CI. 권고: **그대로**(§14.1).

**결정(추천안 채택, 2026-12-07)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 92 단계의 기준). 답이 오면 해당 단계 앞에서 바꾼다.
