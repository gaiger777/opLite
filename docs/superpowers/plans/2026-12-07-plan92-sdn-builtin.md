<!-- 상태: 92-1~92-5 구현·92-6 문서 끝, main 합침(2026-12-07) — 탐침 ovn·sdn-multinode·linux-kvm 통과, svc01 일반 시험 통과. 실험실(12/14 뒤) 남음. 주인 물음 14개는 권고안으로 진행(설계 §17) -->
# Orbivisor 계획 92: SDN 내장화(A안) — `cluster init` 기본 켬·들어오는 노드 chassis 자동 설치·중앙 자동 배치 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** `orbivisorctl cluster init`이 기본으로 SDN(OVN)을 켜고(`--no-sdn`으로 끔, 소켓 요청에 칸이 없으면 끔 — 시험·devserver 그대로, 켤 수 없는 첫 노드는 끈 채 만들고 까닭),
리더의 SDN 자동 관리자(`SdnSpec.auto`가 있을 때만)가 첫 중앙을 세우고, 들어오는(아직 chassis가 아닌) Linux 노드마다 `sdn-chassis-install`을 만들어 실패하면 물러서며
(2분·10분·30분·1시간·6시간, 영구 오류는 멈춤) 경보 `sdn_auto_failed`를 내고, 중앙을 홀수로만 목표 수(기본 3)까지 늘리며 30분 넘게 꺼진 중앙은 새 중앙을 먼저 더한 뒤
내쫓는다. 이미 있는 클러스터는 아무것도 바뀌지 않고 미리 보기와 함께 "SDN 켜기"·"자동 관리 켜기"를 권한다. 웹 `SdnSetup` 작성기는 "SDN 켜기"(자동 관리 기본, 직접 고르기 접힘)가 된다.
**설계:** `docs/superpowers/specs/2026-12-07-sdn-builtin-design.md`(§4 기본값·끄기, §5 자동 관리자, §6 chassis 자동 설치, §7 중앙 배치, §8 업그레이드, §9 실패 모드, §10 API·CLI, §11 웹,
§12 권한, §13 판, §14 시험·실험실, §17 주인 물음).
**선행:** 계획 65(Task·`pending`·거절 검사), 66(`sdn-multinode`), 67(잠금 기본 켬·SDN 경보 묶음), 79(RPM·OVN CA·데이터 형식·기본 안전 규칙), 86(새 클러스터에만 기본값),
CX(`SdnSetup` 작성기·처음 설정 도우미). 계획 89(흐름 관측)는 SDN을 전제하지 않으므로 바뀌지 않는다 — SDN이 기본으로 켜진 클러스터에서 SDN NIC가 늘면 OVN ACL 로그 길을 더 쓸 뿐.

## 범위
| 포함 | 제외 |
|---|---|
| `SdnSpec.auto{centrals, replace_after_secs, no_chassis, no_central}`·`SdnStatus.auto`(노드별 시도·`next_at`·`blocked`·대기 까닭·마지막 일), 기능 `sdn-builtin` | 준비된 SDN 끄기·OVN 지우기, 중앙 줄이기 |
| 순수 `auto::plan`(chassis 대상·물러서기·홀수 늘리기·바꾸기·stray 치우기·미리 보기), 리더 `SdnAutoKeeper`, `sdn_ops`(API와 관리자가 함께 쓰는 몸) | 투표 멤버 따라 중앙 옮기기 |
| 실패 나눔(`TaskFailure` 새 코드 넷 + `OvnError` 종류), 경보 `sdn_auto_failed`·기본 안전 규칙, SDN 경보 묶음 자동 한 번, firewalld 감지 경고 | firewalld 바꾸기, 저장소 더하기(NFV release 꾸러미 밖) |
| `cluster init --no-sdn`·소켓 `sdn`·bootstrap이 Sdn + OVN CA, `PUT/DELETE /sdn/auto`(`dry_run` 미리 보기)·`DELETE /sdn`(준비 전), 손 빼기 → `no_central` | 합류 명령 `--no-sdn-chassis`, 기본 SDN 네트워크 |
| CLI `sdn enable\|disable\|auto on\|off\|set`, `sdn status` AUTO 절, `cluster init\|join\|status` 한 줄 | B안 오프라인 꾸러미 번들(자리만) |
| 웹(SDN 켜기 작성기·상태 화면 자동 구획·처음 설정 SDN 줄·제안 카드·노드 칩·중앙 넘기고 지우기), `sdn-it`·`sdn-multinode-it` 자동 판, 안내서, 실험실(12/14 뒤) | deb 꾸러미에 OVN 의존 |

## 단계 (단계마다 리뷰 후 main에)
| 단계 | 내용 | 파일 | 시험 | 완료 기준 | 의존 |
|---|---|---|---|---|---|
| 92-1 | **타입·판단(순수)**: `SdnSpec.auto: Option<SdnAuto>`(없으면 직렬화 안 함 — 옛 바이트 그대로, 검사: `centrals` 1·3·5, `replace_after_secs` 300~86400, 목록 노드 64개 이하 → 400 `invalid_sdn_auto`), `SdnStatus.auto: Option<SdnAutoState{created_with_cluster, nodes: BTreeMap<Uuid, AutoNodeState{role, task, attempts, last_error, last_code, next_at, blocked}>, last_action, waiting, sdn_rules_installed}>`, 보기 `SdnAutoView`(노드 이름 붙임)·`SdnView.auto`, `AutoPreview{init_node, centrals_to_add, chassis_to_install, skipped[{node, reason}]}`. 새 모듈 `orbivisor-types/src/sdn/auto.rs`: `plan(&AutoInputs) -> AutoPlan{actions: Vec<AutoAction>, waiting}`(`AutoAction` = `Init{node}`·`InstallChassis{node}`·`AddCentral{node}`·`RemoveCentral{node}`(꺼진 중앙 내쫓기·온라인 stray 치우기)·`Record{node, …}`), 입력 `AutoInputs{sdn, nodes, unfinished_sdn_tasks, voters, now, offline_since}`, 상수 `BACKOFF = [120, 600, 1800, 3600]`·`BACKOFF_TAIL = 21600`·`MAX_PARALLEL_CHASSIS = 4`, 순수 `backoff(attempts)`·`is_permanent(code)`·`central_candidates`(chassis ready·온라인·유지보수 아님·`no_central` 밖·판 같음, 투표 멤버 → 다른 영역 → 이름)·`target_centrals(target, candidates)`(가장 큰 홀수)·`preview(inputs)`(모두 성공한다고 보고 끝까지 돌림). `TaskFailure` 코드 `sdn_unsupported_host`·`sdn_foreign_ovn`·`sdn_release_mismatch`·`sdn_no_ovn_packages`(`task_failure.rs` — 일시는 기존 `package_install_failed`), 드라이버 `OvnError` 종류(`Unsupported`(있음)·`Foreign`·`ReleaseMismatch`·`NoPackages`)와 `OvnError::failure_code()`. 경보 조건 `SdnAutoFailed`(`sdn_auto_failed`, 대상 노드, `alert/sdn.rs` 평가 — `attempts >= 2 \|\| blocked`, `auto` 없으면 대상 없음), `default_safety_rules`에 `default-sdn-auto-failed`(warning, 0초)와 표지 `status.alerts.sdn_auto_defaults_installed`. 기능 `SDN_BUILTIN`(`FEATURES` 끝, `node.rs` 끝 시험 고침). `data-format.txt` 같은 번호 1 + 판단 주석. **첫 일**: 설계 §2 표를 Proxmox·NSX 문서로 다시 확인(고칠 것만) | `orbivisor-types/src/{sdn,node,task_failure,alert,lib}.rs`, `orbivisor-types/src/sdn/auto.rs`(새 — `sdn.rs`가 커서 하위 모듈로), `orbivisor-types/src/alert/sdn.rs`(+`tests.rs`), `orbivisor-driver/src/ovn/{host,mod}.rs`(오류 종류만), `orbivisord/src/data-format.txt` | 단위: `plan` 표(설계 §14 순수 — chassis 거르기 9가지·동시 4·물러서기 표·영구/일시·홀수 늘리기 노드 1~6 × 목표 1·3·5·후보 순서·줄이지 않음·바꾸기 30분 전/뒤·유지보수·정족수 없음·후보 없음 대기 글·더한 뒤 빼기 두 틱·stray·`no_central`·`pending` 있으면 중앙 일 없음), `preview`가 `plan`과 같은 결과, 직렬화(`auto` 없는 `SdnSpec` 바이트 그대로·새 칸 왕복·`deny_unknown_fields`), 검사 표, 경보 평가(`auto` 없음 → 없음·2번째 실패·`blocked`·오프라인 노드 `None`), `OvnError` → 코드 표 | 자동 관리의 모든 판단이 Raft 입력만으로 순수하게 시험됨 | — |
| 92-2 | **자동 관리자(서버)**: `orbivisor-api/src/sdn.rs`에서 `init_sdn`·`add_central`·`remove_central`·`install_chassis` 몸을 `sdn_ops::{init, add_central, remove_central, install_chassis}`(`Principal` 없음, 감사 설명을 돌려줌)로 나누고 API 처리기는 권한·감사만 더함(응답·409 글 바뀜 0). 새 `orbivisor-api/src/sdn_auto.rs` `SdnAutoKeeper` — 리더에서만(경보 엔진·`VoterKeeper`처럼 띄움), `Sdn`·Node·Task watch 2초 모음 + 30초 틱, `tick_once`(시험용 공개)가 `auto::plan`을 부르고 액션을 `sdn_ops`로 실행·`SdnStatus.auto`를 바뀔 때만(`update_sdn`) 씀, 꺼진 중앙 "꺼진 지 얼마"는 메모리 표. `tasks/sdn.rs` `finished`가 `AutoNodeState.task`와 같으면 시도·코드·`next_at`·`blocked` 기록(성공이면 그 노드 기록 지움), `install`·`check` 단계가 `OvnError` 종류를 코드로(`super::failure::coded`). 손 요청(`POST /sdn`·`/sdn/chassis`·`/sdn/centrals`)은 그 노드 기록을 지움(지금 다시), `DELETE /sdn/centrals/{node}`는 `auto`면 같은 쓰기에서 `no_central`에 더하고 경고 줄, 노드 지우기가 `no_chassis`·`no_central`·`auto.nodes`에서 id를 뺌, `check_node_removal` 409 글에 자동 관리 안내. 자동으로 처음 `ready`가 되면 SDN 경보 묶음(`alert::sdn::default_rules(&[])`)을 한 번(`sdn_rules_installed`), `default-sdn-auto-failed` 설치는 경보 엔진의 기본 규칙 길(`alerts/engine.rs:1216` — 표지로 이미 깔린 클러스터에도 한 번). 드라이버: `check` 단계에 firewalld 감지(`firewall-cmd --state`가 running이면 `--get-zone-of-interface=<underlay 인터페이스>`·`--zone=… --query-port=6081/udp` 따위 — 못 읽으면 조용히 넘어감) → Task 경고 줄. **첫 일**: 백업 일정(`backup_jobs.rs`)이 만든 Task의 감사 기록 방식을 읽고 같은 길을 씀, `ensure_ovn_tls`가 OVN CA 없을 때 기다리는 한도(30초)가 관리자 첫 `sdn-init`에 맞는지 확인 | `orbivisor-api/src/{sdn,sdn_ops,sdn_auto,lib,state,cluster,janitor}.rs`, `orbivisor-api/src/tasks/sdn.rs`, `orbivisor-api/src/alerts/{engine,mod}.rs`, `orbivisor-driver/src/ovn/host.rs`(+`host/tests.rs`), `orbivisor-api/tests/sdn_auto.rs`(새), `orbivisor-api/tests/{sdn,sdn_tasks}.rs` | API(FakeStorage·Mock, `Env` — Task는 돌리지 않고 만든 Task를 손으로 끝냄): Sdn auto bootstrapping → `sdn-init` 하나 → 끝내면 ready·SDN 경보 여덟 한 번, 노드 셋 합류 → chassis 셋(동시 4 넘지 않음) → ready → 중앙 둘 차례로(`pending` 하나씩), 노드 둘이면 중앙 하나 그대로, 실패 코드별 `next_at`·`blocked`·경보 상태, `blocked` 노드의 판이 바뀌면 다시, 손 `POST /sdn/chassis`가 기록 지움·곧바로 Task, 손 중앙 빼기 → `no_central`·다시 넣지 않음, 꺼진 중앙(시험 시계) → 30분 전 아무것도 → 뒤 더하기 → 다음 틱 내쫓기, 후보 없음 대기 글, 정족수 없음 쉼, 온라인 stray 치우기, 노드 지우기가 목록 정리, 리더 바뀜(새 관리자가 `next_at` 이어 감), `auto` 없는 SDN·SDN 없는 클러스터에서 관리자가 Task를 만들지 않음(바이트 그대로), 섞인 판에서 쉼. 기존 `sdn`·`sdn_tasks`·`sdn_routing`·`sdn_services` 시험 바뀜 0. 가짜 실행기로 apt 실패 → `package_install_failed`·`dnf` NFV 실패 → `sdn_no_ovn_packages`·남의 `ovn-remote` → `sdn_foreign_ovn` Task 끝까지. 드라이버: firewalld 출력 고정물(막음·열림·꺼짐·명령 없음) | 손 명령 없이 Raft만으로 SDN이 서고 노드가 chassis가 되며, 실패는 물러서고 경보로 보임 | 92-1 |
| 92-3 | **켜기·끄기 API·`cluster init`·CLI**: `PUT /sdn/auto`(본문 `SdnAutoRequest{centrals?, replace_after_secs?, no_chassis?, no_central?(이름·id), node?, address?}` — Sdn이 없으면 만들고(잠금은 `sdn-services`를 모두 알면 켬, 첫 세우기 노드 검사는 `central_node`), 있으면 `auto`만 통째로; `?dry_run=true` → 200 `AutoPreview`; 기능 `sdn-builtin`·`sdn` 409 `cluster_upgrading`), `DELETE /sdn/auto`(손 관리로), `DELETE /sdn`(phase bootstrapping·중앙 없음·`pending` 없음·끝나지 않은 SDN Task 없음만 — 아니면 409 `sdn_exists`·`sdn_busy`), `GET /sdn`의 `auto`. 소켓 `/v1/init` 본문 `sdn: Option<bool>`(`control.rs` — 없으면 끔), `bootstrap::create_cluster`가 `Some(true)`면 순수 `sdn_init_blocker(os, distro, underlay, packages)`로 보고(꾸러미 안 깜) 되면 같은 묶음에 `Sdn{lockdown: true, auto: default}` + `status.auto.created_with_cluster` + OVN CA(`ensure_ovn_ca` 몸을 나눈 `make_ovn_ca`), 안 되면 까닭을 응답 `sdn: {on: false, reason}`으로. CLI: `cluster init [--no-sdn]`(출력 끝 SDN 한 줄), `cluster join` 출력 끝 줄(그 클러스터 `GET /sdn`의 `auto`가 있을 때), `cluster status`의 "SDN: off — `sdn enable --dry-run`" 줄(모든 노드가 `sdn-builtin`이고 Sdn 없음), `sdn enable [--centrals N] [--node N] [--address IP] [--replace-after DUR] [--dry-run]`, `sdn auto on\|off`, `sdn auto set --centrals N\|--replace-after DUR\|--no-chassis N…\|--allow-chassis N…\|--no-central N…\|--allow-central N…`(GET → 고쳐 PUT), `sdn disable`, `sdn status` AUTO 절(목표·대기 까닭·마지막 일·노드 표 ROLE·ATTEMPTS·NEXT·ERROR, `--json` 그대로). CLI 도움말 "새로 합류한 노드에는 저절로 깔지 않는다"·"apt로"를 고침. OpenAPI·`pnpm gen:api`(`schema.d.ts`) | `orbivisor-api/src/{sdn,sdn_ops,lib}.rs`, `orbivisor-types/src/sdn.rs`(요청 자료형), `orbivisord/src/{control,bootstrap,main,member}.rs`, `orbivisorctl/src/{cli,sdn,fake_api}.rs`, `web/src/api/schema.d.ts`, `orbivisor-api/tests/sdn_auto.rs`, `orbivisord/src/data-format.txt`(바뀌면) | API: `PUT /sdn/auto` 만들기·바꾸기·`dry_run`(쓰지 않음 — 리비전 그대로)·검사 400·operator 403·viewer 보기·섞인 판 409, `DELETE /sdn` 준비 전만·준비 뒤 409, `DELETE /sdn/auto`. orbivisord 단위: `sdn_init_blocker` 표(Linux·Debian·RHEL·`Other`·macOS·underlay 없음·꾸러미 목록 빔), `create_cluster` — `Some(true)` → Sdn·OVN CA·표지, `Some(false)`·`None` → 지금 기록과 같은 바이트, 기능 목록 시험. CLI: `cluster init` 본문(`sdn: true`·`--no-sdn` → `false`)·출력, `sdn enable\|auto\|disable` 본문·`--dry-run` 표, `sdn status` AUTO 절(가짜 API), `cluster status` 한 줄 | `cluster init` 한 번이면 SDN이 켜지고, 이미 있는 클러스터는 미리 보기 뒤에만 켜짐 | 92-1 (92-2와 나란히 — `sdn_ops` 나누기는 92-2가 먼저 합침, 92-3은 그 위에서 `PUT` 처리기) |
| 92-4 | **웹**: `web/src/sdn/create/SdnSetup.tsx` → "SDN 켜기" 작성기(기본 패널 "Orbivisor가 관리" — 중앙 목표 1·3·5·첫 노드(자동/고름)·주소·"자동으로 넣지 않을 노드"(접힘), 요약에 `dry_run` 미리 보기, "켜기" → `PUT /sdn/auto`, 진행 카드는 `GET /sdn` watch의 `auto`·Task 단계를 그림(서랍을 닫아도 계속), "직접 고르기"(접힘)는 지금 패널 셋과 지금 차례 실행 그대로), SDN 상태 화면 "자동 관리" 구획(켬·끔·목표·대기 까닭·마지막 일·빠진 노드, 바꾸기 대화상자·끄기 확인), chassis 표 자동 칸(시도·다음 시각·멈춤 까닭·"지금 다시"), 준비 전 위 띠("자동으로 세우는 중 — 마지막 오류 …")와 "SDN 끄기"(`DELETE /sdn` 확인), 손 관리면 "자동 관리 켜기" 카드(미리 보기 대화상자), 빈 상태의 "SDN 켜기" 제안("나중에" — 사용자 설정), 처음 설정 도우미(`SetupGuide.tsx`) 맨 앞 SDN 상태 줄(세우는 중·준비됨·꺼짐 → 작성기)과 네트워크 단계 종류 기본 SDN(준비됐을 때), 노드 목록 chassis 칩, "노드 추가" 안내 줄, 노드 지우기의 "중앙 넘기고 지우기"(빼기 Task 끝 → 지우기), 옛 서버(`sdn-builtin` 없음) 숨김, i18n ko/en, 도움말(`web/src/help`) | `web/src/sdn/{create/SdnSetup,create/load,sdn,SdnPage,SdnStatusView,AutoCard(새)}.ts(x)`, `web/src/settings/SetupGuide.tsx`, `web/src/components/setupMode.tsx`(필요하면), `web/src/networks/create/NetworkCreate.tsx`, `web/src/nodes/*`(목록 칩·추가·지우기), `web/src/i18n/*`, `web/src/help/i18n/*`, `web/e2e/*`(하나) | vitest(msw): 켜기 보내기 꼴·미리 보기 요약·직접 고르기(**기존 SdnSetup 시험 바뀜 0** — 직접 고르기 모드로 옮겨 그대로 통과), 자동 구획·바꾸기·끄기, chassis 자동 칸·지금 다시, 준비 전 띠·SDN 끄기, 제안 카드·나중에, 처음 설정 SDN 줄 세 상태·네트워크 종류 기본, 노드 칩·추가 안내·중앙 넘기고 지우기 차례, 옛 서버 숨김. e2e 하나(처음 설정 → SDN 줄). 스크린샷 1440·390 × ko/en 넘침 0·axe 0, 첫 화면 묶음 크기 잼 | 운영자가 화면에서 SDN을 켜고 자동 관리 상태·실패를 보고 다시 하거나 끔 | 92-3(API 꼴 — 92-1 타입이 정해지면 msw로 일찍) |
| 92-5 | **실제 시험·CI**: `orbivisord/tests/sdn.rs`(`sdn-it`)에 자동 판 — 새 데이터 디렉터리에서 `cluster init`(CLI 길, 기본 켬) → 손 명령 없이 ready·chassis·SDN 경보 여덟, 실패 흉내(한 호스트라 첫 노드 실패 길 — 시험 전용 환경 변수 `ORBIVISOR_TEST_SDN_APT_PROXY`로 apt를 닿지 않는 프록시에 보냄) → `package_install_failed`·`next_at`·경보 상태 → 변수를 지우고 다시 띄움 → `sdn init`(지금 다시) → ready. `orbivisord/tests/sdn_multinode.rs`(`sdn-multinode-it`)에 자동 판: `cluster init c1` → `join c2,c3` → 손 명령 없이 chassis 셋·중앙 셋(합류에서 준비까지 시간 PROBE 줄), 시험 전용 `ORBIVISOR_TEST_SDN_REPLACE_AFTER_SECS=30`, `docker kill c3` → 후보 없음 대기 글 → c4 컨테이너 합류 → c4 chassis → 중앙 더함 → c3 내쫓김(NB·SB `cluster/status`에 c3 없음), 손 판(지금 시험)은 그대로. `.github/workflows/ci.yml` `ovn`·`sdn-multinode` 작업 시간 한도 확인(넷째 컨테이너). 시험 전용 환경 변수는 `cfg(any(test, feature = "…-it"))` 뒤에만 | `orbivisord/tests/{sdn,sdn_multinode}.rs`, `orbivisord/tests/common/*`, `ci/sdn-node/*`(필요하면), `.github/workflows/ci.yml`, `orbivisor-api/src/sdn_auto.rs`(시험 환경 변수) | GitHub 탐침 `ovn`·`sdn-multinode` 한 번씩 통과(Linux 전용 `*-it` — 이 Mac에서는 컴파일·실행하지 않고 탐침 결과를 실행 기록에) | 실제 OVN에서 기본 켬·자동 chassis·자동 중앙·바꾸기가 됨 | 92-2·92-3 |
| 92-6 | **마무리**: 문서 — `docs/guide/network.md` "설정하기" 다시 씀(기본 켬·자동 관리·끄기 표·노드 빼기·재시도·경보·firewalld 한 줄·"저절로 깔지 않는다" 지움·`release` 섞임·되돌리기 안 됨·B안 후속), `docs/guide/getting-started.md`(`cluster init` SDN 줄·`--no-sdn`·인터넷 필요), `docs/guide/cluster.md`(합류 → chassis 자동, 노드 지우기 중앙 넘기기), `docs/guide/web-ui.md`(SDN 켜기 작성기·자동 구획·처음 설정 SDN 줄), `docs/architecture.md` §11.4(`SdnSpec.auto`·`SdnStatus.auto`·`SdnAutoKeeper`·기능 `sdn-builtin`), 용어집(자동 관리·대상 중앙 수·물러서기), `docs/index.md` 진행 줄, `docs/superpowers/plans/2026-12-04-remaining-work.md`, `data-format.txt` 판단 주석(계획 92 전체), 계획 실행 기록. 실험실(**2026-12-14 뒤** — 설계 §14.1 여섯 단계: 바뀜 없음 → 자동 관리 켜기 미리 보기·켬 → svc02 다시 합류 자동 chassis → NFV 저장소 끔 실패·물러서기·경보 → 켬·지금 다시 → firewalld 경고 → 자동 관리 끔, 치우기), svc01 일반 시험, GitHub 탐침 `linux-kvm` 한 번, main CI | `docs/guide/{network,getting-started,cluster,web-ui,glossary}.md`, `docs/architecture.md`, `docs/index.md`, `docs/superpowers/plans/2026-12-04-remaining-work.md`, `crates/orbivisord/src/data-format.txt` | 실험실 한 번·svc01 일반 시험·탐침·CI | 아래 완료 기준 모두 | 92-1~92-5 |

## 서버 몫 요약
- **타입**: `SdnAuto`·`SdnAutoState`·`AutoNodeState`·`AutoPreview`·`SdnAutoView`, 순수 `auto::plan`·`preview`·`backoff`·`is_permanent`·`central_candidates`·`target_centrals`,
  `TaskFailure` 새 코드 넷, 경보 조건 `sdn_auto_failed`·기본 안전 규칙 하나, 기능 `sdn-builtin`.
- **API**: `sdn_ops`(API와 관리자가 함께), 리더 `SdnAutoKeeper`, Task 끝 기록, `PUT/DELETE /sdn/auto`·`DELETE /sdn`, 손 빼기 → `no_central`, SDN 경보 묶음 한 번.
- **노드(orbivisord)**: 소켓 `sdn`, bootstrap이 Sdn·OVN CA(켤 수 있을 때만).
- **드라이버**: `OvnError` 종류 → 코드, firewalld 감지.
- **CLI**: `cluster init --no-sdn`, `sdn enable\|disable\|auto`, `sdn status` AUTO, `cluster join|status` 한 줄.

## 첫 화면 묶음 예산
- 늘지 않는다 — SDN 작성기·상태 화면은 늦은 조각, 처음 설정 도우미의 SDN 줄은 `GET /sdn` 하나와 문구 몇 줄(설정 화면 조각 안). 92-4가 `pnpm -C web build` 뒤 진입 조각 크기를 잰다.

## 완료 기준 (계획 92)
- [ ] `cluster init --no-sdn`·소켓 칸 없음·SDN 없는 업그레이드 클러스터·손 관리 SDN은 Raft 바이트·OVN 명령·웹 요청이 계획 92 전과 같음(꾸러미도 찾지 않음) — 92-2·92-3 시험
- [ ] `cluster init`(기본) 한 번으로 첫 노드에 SDN이 ready가 되고, 노드 셋 합류만으로 chassis 셋·중앙 셋이 됨(손 명령 0) — 92-2 API 시험·92-5 `sdn-multinode-it`
- [ ] 노드 둘이면 중앙 하나로 둠(짝수로 가지 않음), 목표보다 많으면 줄이지 않음 — 92-1·92-2
- [x] chassis 설치 실패가 물러서기(2분·10분·30분·1시간·6시간)로 다시 되고 영구 오류는 멈추며, 둘째 실패부터 경보 `sdn_auto_failed`, "지금 다시"가 곧바로 — 92-2·92-5·92-6 실험실
- [ ] 30분 넘게 꺼진 중앙을 후보가 있으면 더한 뒤 내쫓아 바꾸고, 후보·정족수가 없으면 바꾸지 않고 까닭을 보임 — 92-2·92-5
- [ ] 망이 없어도 클러스터는 SDN 없이 정상이고 `sdn disable`로 끌 수 있음 — 92-2·92-3·92-5
- [ ] 업그레이드한 클러스터는 미리 보기 뒤 켤 때만 꾸러미를 깖, 섞인 판은 409 `cluster_upgrading`·관리자 쉼 — 92-3 API 시험·92-6 실험실
- [ ] 웹 SDN 켜기·자동 구획·처음 설정 SDN 줄·노드 칩 — 폭 1440·390 × ko/en 넘침 0, axe 0, 기존 SdnSetup vitest 바뀜 0 — 92-4
- [ ] 이 Mac(fmt·clippy·Rust·웹)·svc01 일반 시험·GitHub 탐침 `ovn`·`sdn-multinode`·`linux-kvm`, main CI, 첫 화면 묶음 예산 — 92-5·92-6

## 알고 받아들인 제한 (설계 §15·§16)
- 꾸러미는 노드의 배포판 저장소에서 받는다 — 망이 끊긴 곳은 SDN이 서지 않는다(클러스터는 정상, 경보와 `sdn disable`). 오프라인 번들은 B안(후속).
- firewalld는 감지해 알리기만 한다(Rocky·Alma 기본 켬 — 안내서의 한 줄로 연다).
- 준비된 SDN을 끄고 OVN을 지우는 길은 없다(자동 관리 끄기만). 중앙은 저절로 줄지 않는다.
- 꺼진 중앙 바꾸기는 30분(바꿀 수 있음) 뒤, 정족수·후보가 있을 때만. 리더가 바뀌면 그 시간을 다시 센다.
- `auto`를 켠 뒤 앞 판으로 되돌리기는 지원하지 않는다(기능 상수 규칙).
- 섞인 배포판에서 OVN 주·부 판이 다르면 그 노드는 chassis가 되지 않는다(`blocked`).
- 실험실은 12/14 뒤, 노드 둘이라 중앙 셋·바꾸기는 CI(`sdn-multinode`, 컨테이너)로만 본다.

## 주인 물음 (설계 §17 — 답이 없으면 권고안으로 진행)
1. `cluster init` 기본: CLI 켬·`--no-sdn`, 소켓 칸 없으면 끔
2. 켤 수 없는 첫 노드: SDN 없이 만들고 까닭을 찍음
3. 중앙 목표 3(1·3·5), 홀수로만 늘림, 줄이지 않음, chassis 준비된 투표 멤버·다른 영역 먼저
4. 꺼진 중앙: 30분 + 정족수 + 후보면 더한 뒤 내쫓음, 유지보수 제외
5. chassis 재시도: 2분·10분·30분·1시간·6시간, 영구 오류 멈춤, 경보는 둘째 실패부터
6. 이미 있는 클러스터: 제안만(미리 보기·나중에), 손 SDN은 그대로
7. firewalld: 감지·경고만
8. SDN 경보 묶음: 자동으로 처음 준비될 때 한 번, `sdn_auto_failed`는 기본 안전 규칙
9. 기본 SDN 네트워크: 만들지 않음, 처음 설정 네트워크 단계가 SDN 종류를 기본
10. SDN 끄기: 준비 전 끄기·자동 관리 끄기만, OVN 지우기는 후속
11. 기능 상수 하나 `sdn-builtin`
12. deb에 OVN 의존 넣지 않음(B안 때 다시)
13. 손으로 뺀 중앙은 `no_central`에(되돌리기 `--allow-central`)
14. 실험실: 12/14 뒤 지금 `lab` 클러스터에서 업그레이드 제안·다시 합류·저장소 끊김·firewalld, 새 클러스터 기본 켬은 CI

## 함께 할 수 있는 것
- **첫**: 92-1(타입·순수 판단 — 다른 계획과 겹치는 곳은 `FEATURES` 끝·`task_failure.rs`·`alert.rs` 기본 규칙 목록·`data-format.txt`·`schema.d.ts`(합친 뒤 다시 만듦)).
  계획 91(SAN)도 `FEATURES` 끝에 셋을 붙이므로 합치는 차례대로 끝을 맞추고 `orbivisord` bootstrap 시험의 기능 목록을 고친다.
- **둘째**: 92-2(서버)와 92-3(API·init·CLI)을 나란히 — 92-2가 `sdn_ops` 나누기를 첫 커밋으로 먼저 내고, 92-3은 그 위에서. 닿는 파일: 92-2는 `sdn_auto.rs`·`tasks/sdn.rs`·`alerts/*`·
  드라이버, 92-3은 `orbivisord/src/{control,bootstrap}.rs`·`orbivisorctl/*`·`PUT/DELETE` 처리기(`sdn.rs`의 다른 함수).
- **셋째**: 92-4(웹 — 92-1 타입이 정해지면 msw 흉내로 92-2·92-3과 나란히 시작, API 꼴이 바뀌면 맞춤).
- **넷째**: 92-5(실제 시험 — 92-2·92-3 뒤), 92-6은 마지막(실험실은 12/14 뒤 — 그 전에 다른 단계가 끝나면 문서·탐침만 먼저 하고 실험실 줄을 남김).

```
92-1 ──▶ 92-2 (sdn_ops 먼저) ──┬─▶ 92-5 ──▶ 92-6 (실험실 12/14 뒤)
     └─▶ 92-3 ─────────────────┤
     └─▶ 92-4 (msw로 일찍) ────┘
```

## 실행 후 기록
(단계마다 커밋·한 것·설계와 달라진 점·시험 숫자를 여기에 덧붙인다.)

### 92-1 (2026-12-07) — 타입·순수 판단
- **한 것**: `orbivisor-types/src/sdn/auto.rs`(새, 시험 `sdn/auto/tests.rs`) — `SdnAuto`(1·3·5·300~86400초·목록 64개 검사, `deny_unknown_fields`),
  `SdnAutoState`·`AutoNodeState`·`AutoRole`, 보기 `SdnAutoView`·`SdnAutoNodeView`(`SdnView.auto`), `AutoPreview`·`AutoSkipped`, 순수 `plan`·`preview`·
  `backoff`·`is_permanent`·`central_candidates`·`target_centrals`·`record_outcome`(Task 끝 기록 — 관리자와 Task 끝이 함께 불러도 한 번만)·`node_shape`.
  `SdnSpec.auto`·`SdnStatus.auto`(없으면 빠짐). `TaskFailure` 코드 넷(영구, 값 `node`) + 웹 사전 ko·en. 경보 조건 `sdn_auto_failed`(`is_sdn` 안 —
  엔진·트리가 SDN 평가 길을 그대로 탐, 준비 전에도 평가, `is_sdn_auto`로 규칙 만들기는 `sdn-builtin` 요구) + 런북 문구, 기본 안전 규칙
  `default-sdn-auto-failed`(warning 0초, 엔진은 모든 노드가 `sdn-builtin`일 때만 깖). 기능 `sdn-builtin`(끝). 드라이버 `OvnError::{ReleaseMismatch,NoPackages}`·
  `failure_code()`(dnf 판 고르기: SDN 판이 없고 다른 판만 있으면 판 다름, 아무것도 없으면·NFV 저장소 실패·OVS 없음은 꾸러미 없음). CLI 조건 목록,
  웹 `rules/tree.ts` 대상 한 줄, `schema.d.ts`. `data-format.txt` 같은 번호 1.
- **첫 일(§2 다시 확인)**: Proxmox 위키 — 8.1부터 SDN 꾸러미 기본 설치, 설정은 `/etc/pve/sdn`(클러스터 파일 시스템)로 퍼지고 노드가 적용(데이터 평면
  브리지·VLAN·QinQ·VXLAN·EVPN/FRR). Broadcom NSX 4.2 설치 안내 — Manager 셋 권장. 표 그대로(고칠 것 없음). NSX 전송 노드 프로필 쪽 문서는 주소가 바뀌어
  읽지 못했다(기억 그대로 둠).
- **설계와 다른 점**: ① `AutoNodeState.blocked_on`(멈출 때 노드 모양 해시)을 더함 — "판·기능·`status.sdn`·underlay가 바뀌면 풂"을 순수하게 보려면
  멈출 때의 모양이 있어야 한다. ② 표지 `status.alerts.sdn_auto_defaults_installed`를 두지 않음 — 계획 82의 깐 이름 목록(`status.alerts.defaults`)이
  "뒤 판이 더한 기본 규칙만 한 번 더"를 이미 하고, `sdn-builtin` 노드는 모두 `rule-builder`를 알므로 표지가 하는 일이 없다(`AlertsStatus`는
  `deny_unknown_fields`라 칸을 늘리면 데이터 형식만 바뀜). ③ 첫 세우기 노드가 꺼지면 `replace_after_secs`가 지난 뒤에만 다른 노드로 옮김(재부팅 중
  옮기지 않게). ④ 꺼진 중앙 바꾸기는 중앙이 이미 다섯(상한)이면 먼저 빼고 다음에 더함(더하기가 409 `sdn_limit`). ⑤ 빼기 판단은 온라인 중앙 수로 셈
  (막 붙은 중앙은 아직 팔로워가 아닐 수 있음). ⑥ `SdnSpec`에 칸이 늘어 기존 시험의 구조체 리터럴 여덟 곳에 `auto: None`만 더함(시험 뜻 바뀜 0),
  드라이버 시험 둘은 바뀐 오류 종류(`ReleaseMismatch`·`NoPackages`)로 고침(문구 그대로), `tests/alerts.rs`의 기본 규칙 수·이름 목록 기대값에
  `default-sdn-auto-failed` 하나를 더함(시험 노드가 모두 `sdn-builtin`을 앎). ⑦ 웹 사전(ko·en `taskErrors` 넷·`alertRunbook.sdn_auto_failed`)과
  `rules/tree.ts` 대상 한 줄은 92-4가 아니라 여기서 — 새 코드·조건이 생기면 웹 시험(failures.test.ts)과 `tsc`가 바로 요구한다(화면은 바꾸지 않음).
- **시험**: fmt·clippy(`--workspace --all-targets -D warnings`) 통과. orbivisor-types 1044(새 `sdn::auto` 18, `alert::sdn` `auto_failed_per_node`),
  orbivisor-driver lib 574(새 2), orbivisor-cluster 244, orbivisor-api lib 854(3 무시), 통합 alerts 46·sdn 17·sdn_tasks 18·sdn_services 7·
  sdn_routing 9·openapi 1·permissions 21·tasks 8·declarative_kinds_b 3, orbivisord `--bin` 428(1 무시, data_format 포함), orbivisorctl 426. 웹
  `tsc --noEmit` 통과, vitest(tasks/failures·rules·alerts·sdn) 17 파일 148 통과.

### 92-2 (2026-12-07) — sdn_ops 나눔·리더의 SdnAutoKeeper
- **한 것**: `orbivisor-api/src/sdn_ops.rs`(새) — `init`·`add_central`·`remove_central`·`install_chassis` 몸(`Principal` 없음, 검사·409 글 그대로)과
  그것만 쓰는 도우미(`moved_init`·`abandon_tasks`·`even_warning`·`removal_target`)를 옮김. `sdn.rs` 처리기는 권한·요청 검사·감사·응답 헤더만
  (응답·409 글 바뀜 0 — 기존 `sdn`·`sdn_tasks`·`sdn_routing`·`sdn_services` 시험 그대로 통과), 손 요청은 Task를 만든 뒤 그 노드의 자동 기록을 지움,
  `DELETE /sdn/centrals/{node}`는 `auto`면 `no_central`에 더하고 경고 줄(짝수 경고와 `; `로 이음), 노드 지우기(`cluster.rs`)가 `forget_auto_node`로
  `no_chassis`·`no_central`·`auto.nodes`를 치움, `check_node_removal` 409 글에 자동 관리 안내(`auto`일 때만). `sdn_auto.rs`(새) `SdnAutoKeeper`
  (리더만, 2초 revision 모음 + 30초 틱, 새 리더는 read barrier 뒤) + 시험용 `SdnAutoTicker::tick_once(now)`: 끝난 Task 기록 → `auto::plan` →
  `sdn_ops`로 실행 → `waiting`·`last_action`을 바뀔 때만 쓰기 → 자동으로 처음 준비되면 SDN 경보 여덟 한 번(`sdn_rules_installed`, 같은 이름은 둠).
  `orbivisord/src/member.rs`에서 `DriftChecker`처럼 띄움. `tasks.rs`가 원인 코드를 `cleanup` → `tasks::sdn::finished`로 넘기고 `finished`가
  `record_outcome`(성공 지움·실패 시도·물러서기·영구 멈춤과 노드 모양). `check`·`install` 단계가 `OvnError::failure_code()`를 `coded`로(판 다름·꾸러미
  없음·지원 안 함·남의 OVN), 설치 뒤 판 검사(`check_release`)도 `sdn_release_mismatch`. 드라이버 `OvnHost::firewall_warnings`(firewalld 감지 →
  `check` 경고 줄, 중앙이면 6641~6645/tcp도).
- **첫 일**: ① 백업 일정(`backup_jobs.rs`)은 Task를 만들 뿐 감사 기록을 남기지 않는다 — 사람 없이 일하는 반복 작업의 감사 길은 자리 옮기기
  (`balancer.rs` `system_entry("placement.move", …)`)뿐이라 그 길(`system_entry("sdn.auto", AuditTarget{kind: "sdn", key: "sdn"}, "sdn auto: …")`)을 씀.
  Task에는 요청자 레이블이 없다(백업 일정과 같음). ② `ensure_ovn_tls`의 30초(2초×15)는 막 합류한 노드에 클러스터 정보가 아직 없을 때만 기다린다.
  OVN CA가 아직 없으면 기다리지 않고 클러스터 CA로 내고(`ovn_tls_plan`) CA가 생기면 옮긴다 — CA는 리더 청소 틱(10초)이 만든다. 관리자 첫
  `sdn-init`에 그대로 맞음(고칠 것 없음; 92-3의 `cluster init`은 CA를 같은 묶음에 만든다).
- **설계와 다른 점**: ① `sdn_ops`는 감사 설명을 돌려주는 대신 받는 곳(`note`)에 넘김 — 처리기는 지금처럼 검사 전에 설명을 적어 두므로(뒤에서
  409가 나도 감사 항목에 남음) 돌려받으면 실패한 요청의 감사 설명이 사라진다. ② `no_central` 더하기는 "같은 쓰기"가 아니라 Task를 만든 뒤 따로
  쓰는 리비전 확인 spec 쓰기 — `pending`은 status, `auto`는 spec이라 한 쓰기로 묶을 수 없다(실패해도 중앙 빼기는 됨, 로그만). ③ Task 끝 기록은
  `finished` 말고 관리자 틱도 한다(같은 `record_outcome`이라 한 번만 적힘) — 노드가 꺼져 청소 작업이 실패로 끝낸 Task·없어진 Task는 `finished`를
  거치지 않는다. ④ 관리자가 Task를 만들지 못하면(그새 409·400) 시도 수를 세지 않고 까닭과 2분 뒤 시각만 적음. ⑤ firewalld는 `--query-port`만 본다
  (서비스로 연 포트는 못 봄 — 그때는 경고가 하나 더 날 뿐), zone `trusted`·target ACCEPT는 열린 것으로 봄. ⑥ 띄우는 곳 `orbivisord/src/member.rs`는
  계획의 파일 목록 밖(다른 리더 작업과 같은 자리), `state.rs`·`janitor.rs`는 바꿀 것이 없었다. ⑦ `sdn_tasks.rs` 시험 틀에 `Host::with_options`·
  `Sdn::start_on`(RHEL 호스트용)을 더함 — 기존 시험의 뜻은 그대로.
- **시험**: fmt·clippy(`--workspace --all-targets -D warnings`) 통과. 새 `tests/sdn_auto.rs` 8(첫 중앙 → 경보 여덟 한 번·지운 규칙 다시 안 깖 → chassis
  셋 → 중앙 둘 하나씩·셋에서 멈춤·쓰기 0, 노드 둘이면 중앙 하나, 물러서기·멈춤·모양 바뀌면 다시·새 관리자가 `next_at` 이음·경보 붙잡음·손 chassis가
  기록 지움, 손 중앙 빼기 → `no_central`·경고·409 안내, 꺼진 중앙 30분 전 없음·후보 없음 글·더한 뒤 내쫓기·정족수 없음 쉼, 온라인 stray, 노드 지우기
  정리, `auto` 없음·SDN 없음 쓰기 0·섞인 판 쉼), `sdn_tasks.rs` 19(새 `auto_records_get_the_failure_codes` — 가짜 실행기로 apt 실패
  `package_install_failed`·남의 `ovn-remote` `sdn_foreign_ovn`·RHEL NFV 실패 `sdn_no_ovn_packages`를 Task 끝까지·성공이면 기록 지움). orbivisor-api lib
  855(3 무시), 통합 alerts 46·sdn 17·sdn_routing 9·sdn_services 7·openapi 1·permissions 21·tasks 8·declarative_kinds_b 3·ceph 9·cluster 20·
  node_hardware 8·network_migrate 16·node_fence 6·vms 40, orbivisor-driver lib 575(새 firewalld 고정물 — 막음·열림·trusted·꺼짐·명령 없음·기본 zone),
  orbivisor-types 1044, orbivisord `--bin` 428(1 무시), orbivisorctl 426. `schema.d.ts`(처리기 설명 한 줄)·웹 `tsc` 통과.
- **확인하지 못한 것**: 실제 firewalld·실제 OVN 위의 자동 판(92-5 `*-it`), 실제 다중 노드의 리더 바뀜.

### 92-3 (2026-12-07) — 켜기·끄기 API·`cluster init` 기본 켬·CLI
- **한 것**: 요청 자료형 `SdnAutoRequest{centrals?, replace_after_secs?, no_chassis[], no_central[](이름·id), node?, address?}`(`orbivisor-types/src/sdn.rs`).
  API(`orbivisor-api/src/sdn.rs`) `PUT /sdn/auto` — 기능 `sdn`·`sdn-builtin`(409 `cluster_upgrading`, 미리 보기도), 값 검사 400 `invalid_sdn_auto`,
  Sdn이 없으면 `sdn_ops::auto_sdn`(잠금은 `sdn-services`를 모두 알면 켬, `node`는 `central_node`·`central_ip`로 검사해 `init_node`·`init_address`에)을
  만들고 있으면 `auto`만 통째로(같은 값이면 쓰지 않음), `?dry_run=true`는 같은 모양을 순수 `auto::preview`에 넣어 200 `AutoPreview`(리비전 그대로·감사
  `dry_run`). `DELETE /sdn/auto`(손 관리로, 이미 꺼졌으면 그대로 200), `DELETE /sdn`(준비 전·중앙 없음·`pending` Task 끝남·끝나지 않은 SDN Task
  없음만 204, 아니면 409 `sdn_exists`·`sdn_busy`, 없으면 404, `sdn-builtin` 요구). 경로표(`authz_routes.rs`) 셋 모두 루트 `cluster.admin`, 감사 설명
  `sdn enable; sdn auto on (…)`·`sdn auto off`·`sdn disable`. orbivisord: 소켓 `/v1/init` 본문 `sdn: Option<bool>`(없으면 끔) → `Bootstrap::Init.sdn` →
  `bootstrap::create_cluster(…, sdn)`이 `Some(true)`면 순수 `sdn_init_blocker(os, distro, underlay, central_packages)`로 보고 되면 `write_new_cluster`가
  첫 `ClusterSpec`에 OVN CA(`make_ovn_ca` — `ensure_ovn_ca`에서 나눔)를 넣고 마지막에 `install_new_cluster_sdn`(잠금·`auto` 기본값·`init_node` 이 노드·
  `created_with_cluster`), 응답 `sdn: {on, reason?}`(칸이 없던 요청이면 응답에도 없음). 합류 응답에 SDN 자동 관리면 `sdn_auto: true`. CLI:
  `cluster init [--no-sdn]`(늘 `sdn`을 보냄, 끝 줄 "SDN (OVN): setting up in the background on n1 …"/"off (까닭) …"), `cluster join` 끝 줄,
  `cluster status`의 "SDN: off — … `sdn enable --dry-run`"(모든 노드가 `sdn-builtin`이고 SDN 없음 — `/nodes`·`/sdn`을 읽지 못하면 줄 없음),
  `sdn enable [--centrals N] [--node N [--address IP]] [--replace-after DUR] [--dry-run]`, `sdn disable`, `sdn auto on [--dry-run]|off|set --centrals N
  --replace-after DUR --no-chassis/--allow-chassis/--no-central/--allow-central N…`(GET → 고쳐 PUT, 이름은 id로), `sdn status` AUTO 절(뜻·빠진 노드
  이름·대기 까닭·마지막 일·NODE·ROLE·ATTEMPTS·NEXT·ERROR, `--json` 그대로), 도움말 "저절로 깔지 않는다"·"apt로" 고침. `schema.d.ts`, `data-format.txt`
  같은 번호 1.
- **설계와 다른 점**: ① `cluster join`의 끝 줄은 CLI의 `GET /sdn`이 아니라 합류한 데몬의 응답 `sdn_auto`(그 노드 로컬 Raft의 `Sdn.spec.auto`) — `cluster
  join`은 로그인 없는 소켓 명령이라 API를 부를 수 없다. ② OVN CA는 같은 쓰기 묶음이 아니라 첫 `ClusterSpec` 만들기에 넣고, `Sdn`은 오버커밋 기본값 뒤
  따로 만든다(`create_cluster`가 원래 차례대로 쓰는 몸 — 같은 init 안). ③ 막는 까닭의 OS는 `std::env::consts::OS`, underlay는 등록과 같은
  `config.underlay()`, 꾸러미 목록은 첫 노드가 중앙이므로 `central_packages`만(위트니스는 그 전에 거절). ④ 응답 꼴: `PUT /sdn/auto`·`DELETE /sdn/auto`는
  200 `SdnView`, `DELETE /sdn`은 204(없으면 404). SDN이 있는데 `node`·`address`를 주거나 `node` 없이 `address`면 400. `DELETE /sdn/auto`는 기능을 요구하지
  않음(`auto`를 지운 바이트는 옛 판도 읽음). ⑤ `sdn auto on`은 이미 켰으면 바꾸지 않고(미리 보기는 지금 값으로), SDN이 없으면 `sdn enable`을 권하는
  오류. NEXT 칸은 도는 Task면 `running`, 멈췄으면 `stopped`. ⑥ 기존 시험·스크립트가 바뀌지 않게 `cluster init` 호출에 `--no-sdn`을 붙임:
  `orbivisord/tests/common/mod.rs`·`tests/sdn_multinode.rs`(92-5가 기본 켬 판을 따로 더함), `k8s/test/e2e/kvm-host.sh`, ISO 시험 첫 부팅 유닛
  `packaging/iso/preseed/orbivisor-ci-init.service`(계획 파일 목록 밖). `orbivisorctl/src/alerts.rs`의 `parse_secs`를 `pub(crate)`로(`--replace-after`).
  ⑦ `fake_api.rs`는 고칠 것이 없었다(있는 `fake_api`로 시험). ⑧ `data-format.txt` 지문이 바뀐 것은 OpenAPI 스키마 전체를 보는 지문에 요청 자료형이
  더해졌기 때문(저장 자료형 바뀜 없음).
- **시험**: fmt·clippy(`--workspace --all-targets -D warnings`) 통과. `tests/sdn_auto.rs` 11(새 3 — `enable_api_previews_creates_and_changes`: 미리 보기
  쓰기 0·검사 400 다섯·operator 403·만들기(잠금·첫 노드·주소·이름 → id)·SDN 있으면 `node` 400·통째로 바꾸기·같은 값 쓰기 0·viewer 보기·삭제 403·섞인 판
  409(미리 보기도)·`DELETE /sdn/auto` 두 번; `disable_only_before_ready`: 없음 404·도는 첫 세우기 409 `sdn_busy`·실패로 끝나면 204·관리자 일 0·준비된
  SDN 409 `sdn_exists`; `new_cluster_sdn_is_set_up_by_the_keeper`). orbivisor-api lib 855(3 무시), 통합 sdn 17·sdn_tasks 19·sdn_routing 9·
  sdn_services 7·cluster 20·alerts 46·openapi 1·permissions 21·tasks 8·declarative 13·declarative_kinds_a 4·declarative_kinds_b 3·overcommit 18.
  orbivisor-types 1044, orbivisor-cluster lib 170(+통합 모두 통과), orbivisord `--bin` 432(1 무시 — 새 `sdn_init_blockers`·`new_cluster_with_and_without_sdn`·
  `init_without_the_sdn_field_keeps_sdn_off`·`control::init_body_sdn_is_optional`, data_format 포함), `--features qemu-it` 시험 컴파일, orbivisorctl 429
  (lib 425 — 새 `enable_disable_and_auto_requests`·`status_auto_section`·`cluster_init_and_status_sdn_lines`). 웹 `pnpm gen:api`, `tsc --noEmit` 통과,
  vitest(`src/sdn`·`src/alerts`·`src/api`·`src/tasks/failures`·`src/rules`) 22 파일 173 통과.
- **확인하지 못한 것**: 실제 Linux에서 `cluster init`(기본 켬) → 첫 `sdn-init`까지(92-5 `sdn-it`), 실제 합류의 `sdn_auto` 줄(합류 직후 로컬 저장소가
  `Sdn`을 이미 적용했다고 봄), 새 CLI와 옛 orbivisord(소켓 본문 `deny_unknown_fields`라 `sdn` 칸을 거절 — 같은 꾸러미로 함께 올리므로 받아들임).

### 92-4 (2026-12-07) — 웹
- **한 것**: `sdn/create/SdnSetup.tsx` — 모든 노드가 `sdn-builtin`을 알면 "SDN(OVN) 켜기": 맨 위 [관리 방식](기본 "Orbivisor가 관리"·"직접 고르기")
  아래 [중앙 노드](1·3·5, 기본 3)·[첫 노드](자동/고름)·[첫 노드 주소](고를 때만)·[빠질 노드](chassis·중앙 두 목록)·[할 일](`PUT /sdn/auto?dry_run=true`
  미리 보기 — `useServerCheck`로 값이 바뀔 때마다), "켜기" → `PUT /sdn/auto`(빈 칸은 보내지 않음) 뒤 서랍을 닫고 상태 화면이 진행을 그린다. "직접
  고르기"는 지금 패널 셋·차례 실행 그대로, 옛 노드가 남았으면 관리 방식 패널 없이 지금 그대로(기존 SdnSetup 시험 바뀜 0). 새 `sdn/AutoCard.tsx` —
  준비 전 위 띠(첫 세우기 Task 단계·대기 까닭, "SDN 끄기" → `DELETE /sdn` 확인, 도는 Task가 있으면 막음), "자동 관리" 구획(켬·목표·바꾸기 시간·빠진
  노드·대기 까닭·마지막 일, 첫 세우기·중앙 기록과 "지금 다시"(`POST /sdn`·`/sdn/centrals`), admin "바꾸기"(대화상자 — 목표·바꾸기 시간 두 칸 +
  빠질 노드 체크 두 묶음, 통째 `PUT`)·"끄기"(`DELETE /sdn/auto` 확인)), 손으로 세운 준비된 SDN의 "자동 관리 켜기" 카드(미리 보기 대화상자 → `PUT {}`),
  chassis 표 줄의 자동 기록(설치 중·실패 n번째·다음 시각·멈춤 까닭)과 실패한 줄의 "지금 다시"(같은 `POST /sdn/chassis`). 자동 관리면 멈춘 세우기의
  옛 "다시" 단추는 숨김(옮기기는 그대로). SDN 화면 빈 상태 "SDN 켜기"(설명 바뀜)·`?create=1`이면 서랍을 엶. 처음 설정 도우미 맨 앞 SDN 줄
  (`settings/SetupSdnLine.tsx` — 꺼짐 "SDN 켜기 →"·"나중에"(사용자 설정 `settings.setupGuide.sdn`), 세우는 중·마지막 오류, 준비됨 ✓), 네트워크 단계
  (`?setup=network`)는 SDN이 준비됐으면 종류 기본값 SDN. 노드 목록 SDN 칸에 자동 설치 칩(설치 중·실패 n번째·멈춤 — 모든 노드가 `sdn-builtin`이면
  `GET /sdn`을 읽음), 노드 지우기가 409 `sdn_central_on_node`면 "중앙 역할 넘기고 지우기"(빼기 Task를 기다린 뒤 `DELETE /nodes`), 노드 추가(합류 명령)
  대화상자에 자동 관리면 chassis가 저절로 깔린다는 줄. 새 요청은 모두 `useApi()`. 문구는 늦은 묶음 `sdn/auto/i18n`(`sdnAuto.*` — SDN 경로와 세우기
  조각이 받음), 도우미 줄은 `settingsUi.guide.sdn.*`, 첫 화면 사전에는 노드 칩 셋·`nodes.sdnHandoff`·`cluster.joinSdnAuto`·`errors.invalid_sdn_auto`만.
  도움말 `helpInfo.sdn.auto`. 감사 화면 문구 — `DELETE /sdn`·`PUT/DELETE /sdn/auto` 경로와 `system_entry("sdn.auto")`(92-2·92-3이 더한 것 — 웹
  `audit/describe.test`가 요구). e2e `vm.spec.ts` SDN 시험: 도우미(`/settings?guide=1`) SDN 줄 → "SDN 켜기 →" → 서랍, 빈 상태 단추 "Turn on SDN".
- **설계와 다른 점**: ① 미리 보기는 서랍 오른쪽 따로 칸이 아니라 패널 [할 일](요약 한 줄 + 펼친 목록) — 작성기에 요약 자리가 패널뿐. ② "직접 고르기"는
  접힌 칸이 아니라 [관리 방식] 패널의 둘째 카드(고르면 패널 셋이 나옴). ③ 업그레이드 제안 카드는 SDN 화면 빈 상태(설명·단추가 "SDN 켜기")와 도우미
  SDN 줄 — "나중에"는 도우미에만(SDN 화면에서 닫을 것이 없음). 도우미가 숨었으면(네 단계를 다 함) 제안도 안 보임. ④ "중앙 넘기고 지우기"는 이름을 쳐서
  지우기를 누른 뒤 409가 오면(확인을 건너뛰지 않게), 옛 클러스터는 지금의 "SDN에서 빼기"만. ⑤ "자동 관리 켜기" 미리 보기는 확인(빨간 단추) 대화상자가
  아니라 보통 대화상자. ⑥ 서버 글(`waiting`·`last_action`·빠진 까닭·`last_error`)은 번역하지 않고 그대로. ⑦ 머리 "+" 만들기 판에 SDN은 넣지 않음(목록이
  정적이라 이미 켠 클러스터에도 보임 — 도우미 줄과 빈 상태가 대신). ⑧ 노드 상세 머리 SDN 칸에는 자동 칩을 넣지 않음(목록만).
- **첫 화면 묶음**: 29751b16 420,996 B → 421,120 B(+124 B, 진입 + modulepreload + index CSS gzip -9). 처음엔 +2,579 B였다 — 도우미 SDN 줄이 대시보드가
  받는 `SetupGuide`에 들어가 `sdn.ts`가 끌려옴(줄을 설정 화면 조각의 `SetupSdnLine`으로, `SetupGuide`는 `children`만), `NetworkCreate`가 `useSetupMode`를
  가져와 `setupMode`가 따로 조각이 됨(주소 `?setup=network`를 바로 봄).
- **시험**: `tsc`·`pnpm lint` 통과, 새 `src/sdn/SdnAuto.test.tsx` 13(켜기 미리 보기·본문, 직접 고르기, 준비 전 띠·끄기, 자동 구획·지금 다시·바꾸기·끄기,
  켜기 카드, 옛 노드 숨김, 도우미 SDN 줄 넷, 네트워크 단계 SDN 기본, 노드 칩, 중앙 넘기고 지우기 — axe 포함), 전체 vitest 317 파일 3952 통과(같은
  때 스크린샷을 함께 돌린 첫 판의 `Home.test`·`VmMetrics.test` 시간 초과는 따로 돌려 통과, 마지막 판은 모두 통과). `pnpm build` 통과. 스크린샷
  `/Users/mskim/ai-pjt/opLite-wt/shots-p92/`(가짜 API, 11 화면 × 1440·1280×720·390 × ko·en = 66장) 넘침 0·axe 0. e2e는 돌리지 않음.
- **확인하지 못한 것**: e2e(`web-it`) 실제 실행, 실제 서버의 미리 보기·자동 기록 문장 모양(92-5·실험실).

### 92-5 (2026-12-07) — 실제 시험·CI
- **한 것**: `orbivisord/tests/sdn.rs`(`sdn-it`)에 자동 판 `cluster_init_sets_up_sdn_automatically` — 깨끗한 호스트에서 `cluster init`(CLI 기본 켬,
  끝 줄 "SDN (OVN): setting up in the background on node1") → `auto.created_with_cluster`·목표 3 → 관리자가 만든 `sdn-init`이 시험 전용
  `ORBIVISOR_TEST_SDN_APT_PROXY=http://127.0.0.1:9`(닿지 않는 프록시)로 apt에서 실패 → 기록 `role: init`·`last_code: package_install_failed`·
  `next_at`(지금 ~ +120초)·대기 글 "failed (attempt 1)"·꾸러미 없음·경보 아직 없음 → 2분 뒤 둘째 실패 → `GET /alerts`에 `sdn_auto_failed` firing →
  변수를 지우고 다시 띄움 → `sdn init node1`(지금 다시) → ready·중앙 하나·chassis ready·기록 지움·`sdn_rules_installed`·`/alert-rules`에 SDN 경보
  여덟·경보 풀림(PROBE 두 줄 — 첫 실패까지, 지금 다시). `orbivisord/tests/sdn_multinode.rs`(`sdn-multinode-it`)에 자동 판
  `joining_nodes_get_sdn_automatically` — 컨테이너 넷(c4 172.30.66.14), 모든 orbivisord에 시험 전용 `ORBIVISOR_TEST_SDN_REPLACE_AFTER_SECS=30`
  (`systemd-run --setenv`), `cluster init c1`(기본 켬) → c2·c3 합류 → 손 명령 없이 ready·중앙 셋·chassis 셋(PROBE "join of c2 and c3 to three
  chassis and three centrals"), c1 NB·SB `cluster/status` 서버 셋·SB `Chassis` 셋·`sdn_rules_installed`·대기 글 없음 → `docker kill c3` → 대기 글
  "central c3 offline …; no node can replace it"(PROBE) → c4 합류 → c4 chassis ready → 중앙 c1·c2·c4(c3 없음, PROBE "c4 join to c3 replaced") →
  c1·c2·c4의 NB·SB `cluster/status` 서버 셋에 c3 없음·c4 있음 → `sdn-central-kick` succeeded. 손 판(`orbivisord_sets_up_ovn`·
  `three_container_nodes_run_ovn`)은 뜻 그대로(하네스만 고침 — `Node::start(env)`·`init(cluster, sdn)`·`join`이 출력을 돌려줌·`Fleet::up(image,
  nodes, env)`, `clean`은 넷째 컨테이너·`oplv4`까지 지움). `tests/common/mod.rs` `Daemon.env`(다음 `start`부터 주는 환경 변수)·`init_sdn`
  (`init`은 `--no-sdn` 그대로).
  시험 전용 환경 변수: `ORBIVISOR_TEST_SDN_APT_PROXY`는 `orbivisord/src/config.rs` `SdnSection::host`가 `cfg(any(test, feature = "sdn-it"))`에서만 읽어
  드라이버 `OvnOptions.apt_proxy`(새 칸, 기본 None — apt `update`·`install`의 하위 명령 바로 뒤에 `-o Acquire::http::Proxy=… -o
  Acquire::https::Proxy=…`, 새 단위 시험 `apt_proxy_goes_to_both_apt_commands`)로. `ORBIVISOR_TEST_SDN_REPLACE_AFTER_SECS`는 `orbivisor-api/src/sdn_auto.rs`
  `test_replace_after`가 `cfg(any(test, feature = "sdn-multinode-it"))`에서만 — 판단에 넘기는 `Sdn`의 `auto.replace_after_secs`만 바꿈(Raft spec 그대로,
  검사 하한 300 아래도). orbivisor-api에 기능 `sdn-multinode-it`를 새로 두고 orbivisord `sdn-multinode-it`가 켬. 배포 빌드에는 둘 다 없다.
  CI(`.github/workflows/ci.yml`): `ovn`·`sdn-multinode`에 `strategy.matrix.case: [manual, auto]`(`fail-fast: false`) — `manual`은 지금 명령 그대로,
  `auto`는 같은 명령 끝에 `--ignored`(`ovn` auto는 클라우드 이미지를 받지 않음). 시간 한도는 그대로(50분·60분 — 자동 판은 손 판보다 짧다: `ovn`
  auto는 빌드 + 실패 둘(2분 물러서기) + 설치 한 번, `sdn-multinode` auto는 빌드 + apt 셋 + 중앙 더하기 둘 + c4 apt·더하기·내쫓기). actionlint 통과.
- **설계와 다른 점**: ① 자동 판 둘은 `#[ignore]`로 두고 CI가 `--ignored`로 다른 러너에서 돌린다 — `sdn-it`는 한 호스트에 OVN 하나(손 판이
  `/etc/orbivisor/ovn`이 없기를 요구)이고, `sdn-multinode-it`는 컨테이너·도커 망·호스트 브리지 이름이 같다. 기본 `cargo test`는 계획 92 전과 같다.
  ② `sdn-it` 차례: 계획 줄은 "ready → 실패 흉내"지만 실패를 먼저 본다 — 드라이버는 빠진 꾸러미가 있을 때만 apt를 부르므로 한 번 깔린 뒤에는 프록시로
  실패를 만들 수 없다. 손 명령 없이 ready가 되는 길은 `sdn-multinode-it` 자동 판이 본다(c1 첫 세우기·c2·c3 chassis·중앙 둘). ③ 경보는 둘째 실패부터라
  (설계 §6.4) 2분 물러서기를 기다려 firing을 본다. ④ `cluster join`의 "SDN (OVN): this node becomes an OVN chassis automatically" 줄은 출력만
  찍고 확인하지 않는다(합류 직후 로컬 저장소 반영 시점에 달림 — 92-3 확인하지 못한 것). ⑤ `ci/sdn-node/*`는 바꿀 것이 없었다.
- **시험**: 이 Mac — fmt, clippy `--workspace --all-targets -D warnings`, `-p orbivisord --all-targets --all-features`, `-p orbivisor-api --all-targets
  --features sdn-multinode-it` 통과. 두 시험 파일은 `cfg(target_os = "linux")`를 잠시 빼고 `clippy -p orbivisord --tests --features sdn-it,sdn-multinode-it
  -D warnings` 통과(뺀 것은 되돌림, 실행은 안 함). orbivisord `--bin` 432(1 무시), orbivisor-api 통합 `sdn_auto` 11·`sdn_tasks` 19, lib `sdn_auto` 1,
  orbivisor-driver `ovn::host` 42(새 `apt_proxy_goes_to_both_apt_commands`). svc01(Rocky 10 aarch64): `cargo test -p orbivisord --features
  sdn-it,sdn-multinode-it --no-run` 컴파일 통과(실행 안 함, 대상·소스 지움). `ci.yml` actionlint 통과.
- **GitHub에서 돌리는 법**: `ci.yml`의 `on`은 main push·`pull_request`·`workflow_dispatch`다 — **`feat/plan92-sdn`에 push만 해서는 돌지 않는다**.
  ① 탐침(권장, 지금까지의 방식): 가지 끝에서 `ci-probe/plan92`를 만들고 `ci.yml`의 `jobs:`를 `ovn`·`sdn-multinode`만 남긴 커밋을 얹어 push →
  `gh workflow run ci.yml --ref ci-probe/plan92`(작업 넷 — `ovn (manual)`·`ovn (auto)`·`sdn-multinode (manual)`·`sdn-multinode (auto)`) →
  `gh run watch`, PROBE 줄은 `gh run view --log | grep PROBE`. 끝나면 탐침 가지를 지운다. ② 줄이지 않고 `gh workflow run ci.yml --ref feat/plan92-sdn`도
  되지만 모든 작업(`linux-kvm`·`ceph`… — `k8s-kvm`만 빠짐)이 돈다. ③ PR을 열면 `pull_request`로 모든 작업이 돈다. 자동 판만 보려면 탐침의 matrix를
  `case: [auto]`로 줄인다.
- **확인하지 못한 것**: 실제 실행(Linux root·OVN·docker가 있는 깨끗한 러너 — 이 Mac·svc01은 컴파일만), 탐침 결과(PROBE 숫자)는 탐침 뒤 여기에.
  실험실 노드(svc01·svc02)에서는 돌리지 않는다(살아 있는 OVN·orbivisord).

### 92-6 (2026-12-07) — 마무리: 문서 끝, 실험실은 12/14 뒤
- **한 것(문서)**: `docs/guide/network.md` — SDN 머리글(계획 92부터 기본 켬, 켜지 않은 클러스터는 지금처럼 아무것도 깔지 않음), "설정하기"
  첫머리에 두 길(자동 관리·손으로 세우기), firewalld 줄(켜기 전에 열기, 확인 단계의 경고 줄 문구·`trusted`·서비스로 연 포트), 손 판 예에
  `cluster init --no-sdn`, 웹 "SDN 켜기"(관리 방식·직접 고르기), "새 노드에는 저절로 깔지 않는다"를 "새 노드"(자동 관리면 저절로, 손 관리면
  `sdn chassis install`·`sdn auto on`)로, 노드 지우기(409 안내·중앙 넘기고 지우기·`no_central`·지우면 목록 정리). 새 절 **"자동 관리 (계획 92)"** —
  `cluster init` 기본 켬·끝 줄, 인터넷 필요·`--no-sdn`·켤 수 없는 첫 노드·소켓 칸 없음, 합류 줄, 자동 관리자가 하는 일 표(첫 중앙·경보 여덟 한 번·
  chassis 동시 4·홀수로 늘리기·꺼진 중앙 더한 뒤 빼기·stray), 실패(물러서기 표·영구 코드 넷·지금 다시·경보 문구·기본 안전 규칙), CLI(`sdn enable
  [--dry-run]`·`sdn auto on|off|set`·`sdn disable`·`sdn status` AUTO 절·`cluster status` 줄)와 API, 웹, 업그레이드 길(바뀜 없음 → 미리 보기 → 켬,
  섞인 판 409·쉼, 되돌리기 안 됨), 한계(줄이지 않음·OVN 지우기 없음·firewalld 안 바꿈·B안 후속·`release` 섞임). SDN 경보 표에 `sdn_auto_failed`·
  자동 설치 묶음·`--node` 넷, 잠금 "새 클러스터는 켜진 채로"에 `sdn enable`·`cluster init`, 버전이 섞인 클러스터에 `sdn-builtin` 문단.
  `getting-started.md`(Linux 빠른 시작·설치 뒤 `cluster init`의 SDN 줄, "SDN(OVN)은 기본으로 켜진다" 문단 — 인터넷·`--no-sdn`·`sdn disable`·firewalld),
  `cluster.md`(경보 표 `sdn_auto_failed`·`--node` 넷, 기본 안전 규칙 21개 표 — `default-sdn-auto-failed`와 빠져 있던 `default-overcommit-exceeded`(계획 86)
  줄, SDN 경보 묶음 자동 한 번, 유지보수 절에 "SDN 자동 관리와 노드 더하기·빼기"), `web-ui.md`(SDN 화면 표: SDN 켜기 빈 상태·관리 방식 작성기·자동으로
  세우는 중 띠·자동 관리 구획·켜기 카드·chassis 자동 기록·노드 칩·중앙 넘기고 지우기, 처음 설정 도우미 SDN 줄, 합류 대화상자 줄), `glossary.md`(새 절
  "SDN 자동 관리" 열한 낱말), `development.md`(`sdn-it`·`sdn-multinode-it` 자동 판·CI matrix), `architecture.md`(§11.4 첫머리와 "자동 관리(계획 92)"
  항목, 리더 작업 표 `SdnAutoKeeper`, §12.5 조건, §14 기능 목록 `sdn-builtin`), `docs/index.md`(진행 줄·설계·계획 링크), `2026-12-04-remaining-work.md`,
  `data-format.txt` 계획 92 전체 판단 주석(지문 줄은 그대로 — 번호 1). README는 바꾸지 않음(빠른 시작은 macOS — SDN은 까닭과 함께 꺼진 채).
- **설계와 다른 점**: ① 계획 줄의 `docs/guide/{network,getting-started,cluster,web-ui,glossary}.md` 밖으로 `development.md`(시험 설명)를 고침.
  ② `cluster.md` 기본 안전 규칙 수는 19 → 21(계획 86의 `default-overcommit-exceeded`가 표에 빠져 있었음 — 코드의 `default_safety_rules`와 맞춤).
  ③ CLI 참조 문서는 따로 없다(안내서의 명령 예가 그 자리).
- **시험**: 문서만 — 링크 검사 도구·문서 시험은 저장소에 없어(`tools/`·`scripts/`·`web/` 시험에 `docs/` 검사 없음) 새 앵커
  `#자동-관리-계획-92`가 가리키는 제목이 있는지와 `data-format.txt`의 주석만 더했는지(마지막 지문 줄 그대로)를 손으로 확인했다. cargo는 돌리지 않음.
- **남은 것 — 실험실(2026-12-14 뒤, 설계 §14.1)**: `lab` 클러스터(svc01·svc02, Rocky 10 aarch64, 손으로 세운 SDN, OVN 26.03.4)를 그대로 쓴다.
  `test-vm`·`sus78`·`s78-*`·`lk78`은 건드리지 않는다. 단계마다 시각·출력을 여기에 적는다.
  - [x] 0. 가지 빌드를 svc01·svc02에 배포(RPM), 두 노드 `sdn-builtin` 확인(`node get`의 기능), `systemctl status orbivisord`.
  - [x] 1. **바뀜 없음**: `orbivisorctl sdn status --json`에 `auto` 없음, OVN 꾸러미·단위·`/etc/orbivisor/ovn` 그대로(배포 전후 `rpm -qa 'ovn*'`·
        `systemctl list-units 'orbivisor-ovn*'` 비교), 자동 관리자가 만든 Task 0(`task list`에 `sdn-*` 새 것 없음), 감사에 `sdn.auto` 없음.
  - [x] 2. **미리 보기 → 켬**: `orbivisorctl sdn auto on --dry-run`(기대: 첫 중앙 없음, 더할 중앙 없음 — 노드 둘이라 중앙 하나 그대로, chassis 할 일 없음)
        → 웹 SDN 상태의 "자동 관리 켜기" 카드 미리 보기와 같은지 → `sdn auto on` → `sdn status` AUTO 절("auto: on (centrals 3, …)"), 대기 까닭 없음,
        Task 0, SDN 경보 여덟이 대상 없이 한 번 깔림(이미 있는 같은 이름은 그대로 — `/alert-rules`·`status.auto.sdn_rules_installed`).
  - [x] 3. **다시 합류 자동 chassis**: svc02의 VM을 svc01로 옮기거나 끔 → svc02 `cluster leave` → 데이터 디렉터리 비우고 다시 `cluster join`(끝 줄
        "SDN (OVN): this node becomes an OVN chassis automatically" 확인) → 손 명령 없이 `sdn-chassis-install` Task·chassis `ready`(합류에서 준비까지 시간),
        노드 목록 칩·`sdn status` 표.
  - [x] 4. **저장소 끊김 실패·물러서기·경보**: svc02에서 `dnf config-manager --disable centos-nfv-openvswitch`, OVN 꾸러미 지움(`dnf remove 'ovn26.03*'`),
        `cluster leave` → 다시 합류 → 첫 실패 코드(`sdn_no_ovn_packages`면 멈춤, `package_install_failed`면 `next_at` +2분) 확인 → 둘째 실패(또는 멈춤)에
        `alert list`의 `sdn_auto_failed` firing·문구 → 저장소 켬(`--enable`) → 웹 chassis 줄 "지금 다시"(또는 `sdn chassis install svc02`) → `ready`·
        기록 지움·경보 풀림.
  - [x] 5. **firewalld 경고**: svc02 `firewall-cmd --zone=public --remove-port=6081/udp`(영구 아님) → `sdn chassis install svc02`(이미 ready여도 확인 단계가
        돎) → Task 경고·CLI `warning:` 줄 "firewalld zone \"public\" … does not allow OVN port(s) 6081/udp" → `--add-port=6081/udp`로 되돌림.
  - [x] 6. **자동 관리 끔**: `sdn auto off` → `sdn status`에 AUTO 절 없음, `GET /sdn` `auto` 없음, 웹 "자동 관리 켜기" 카드가 다시 보임.
  - [x] 치우기: 저장소·firewalld 되돌림 확인, `sdn auto` 상태를 시작 때(끔)로, 실험실 기록 `2026-12-04-remaining-work.md`에 한 줄.
  - [ ] svc01 일반 시험(`tests-on-deploy-server` 방식), GitHub 탐침 `linux-kvm` 한 번, 92-5 탐침 `ovn`·`sdn-multinode` 결과를 92-5 기록에, main 합치기·CI.

### 92-6 실험실 (2026-12-08, 앞당김 — 주인: "테스트니까 다 지워도 되고 12/14일까지 기다리지 말고")

`lab`(svc01·svc02, Rocky 10 aarch64 TCG, 손으로 세운 SDN·OVN 26.03.4). 처음엔 main c9de9ef8 판, 버그를 고친 뒤 `fix/sdn-auto-settle` 판을 RPM 대신 바이너리로 올림.
- **0·1 바뀜 없음**: 배포 뒤 `sdn status -o json`(계획 글의 `--json`은 없음 — `-o json`)에 `auto` 없음, `sdn-*` Task 0, 감사 `sdn.auto` 0.
- **2 미리 보기 → 켬**: `sdn auto on --dry-run` 할 일 없음 → 켬. `sdn status` "auto: on (centrals 3 …) waiting: 1 central: 1 more ready chassis needed for 3"
  (노드 둘 — 맞음). SDN 경보 여덟이 한 번 깔림(경보 규칙 24 → 32).
- **3 다시 합류 자동 chassis**: svc02 `cluster leave` 11:27:05 → `cluster join` 11:27:30 → 손 명령 없이 chassis ready 11:28:49(79초).
  **버그 1**: 자동 관리자가 chassis 설치를 2초마다 냄 — Task 33개·감사 33줄(설치 Task는 1초에 끝나는데 노드가 chassis를 알리는 건 ~80초 뒤).
  → **고침**(3ebb8ace): 설치가 성공하면 정착 기록(`next_at` +2분)을 두고 노드가 chassis를 알리면 지움. 고친 판으로 다시 합류 → Task 정확히 1개, ready ~75초.
  **버그 3**: 두 번째 떠남·다시 합류 뒤 svc02 노드 상태가 cpus 0·hypervisor 빈칸·underlay 없음(등록 쓰기가 사라짐 — 노드가 아직 로컬에 안 보이면
  `update_node_status`가 조용히 Ok) → SDN 자동 관리가 "no underlay"로 chassis를 건너뛰고 배치도 0 vCPU로 실패. → **고침**(ee7b8214): 상태 보고에서
  자기 노드가 없으면 다시 등록. 배포 뒤 svc02 상태 정상.
- **4 저장소 끊김**: svc02 `dnf config-manager --disable centos-nfv-openvswitch`·`dnf remove 'ovn26.03*'`, 떠남·다시 합류 → Task 01a253b7 실패
  `sdn_no_ovn_packages` "the SDN runs OVN 26.03 but the enabled repositories have no ovn26.03-* packages (found: none)"(영구 — 멈춤), `sdn status` AUTO 표
  NEXT=stopped, 경보 `default-sdn-auto-failed node/svc02` firing(03:34:38Z) → `--enable` → `sdn chassis install svc02`(12:35:22) → ready, 자동 기록 지움,
  경보 12:36에 풀림. 물러서기(`package_install_failed` +2분)는 이 실험실에서 나오지 않음(시험이 맡음).
- **5 firewalld 경고**: `--remove-port=6081/udp` → `sdn chassis install svc02` → Task는 경고와 함께 성공(`status.error`)했으나 **버그 2**: CLI에 `warning:` 줄이 없음
  → **고침**(62803828): CLI가 끝난 Task의 경고를 찍음. 고친 판에서 `warning: firewalld zone "public" (interface enp0s1) does not allow OVN port(s) 6081/udp; open them with …` 확인,
  포트 되돌림(public: 6641-6645/tcp 8006/tcp 6081/udp).
- **6 자동 관리 끔**: `sdn auto off` → "automatic management is off…", `sdn status`에 AUTO 절 없음, `GET /sdn`에 `auto` 없음. 웹 카드는 보지 않음(브라우저 없음 — vitest가 맡음).
- **치우기**: 저장소 켬, firewalld 그대로, `sdn auto` 끔(시작 때와 같음).
- **남은 것**: svc01 일반 시험·main CI는 `fix/sdn-auto-settle` 합칠 때. GitHub 탐침 `linux-kvm`은 따로.
