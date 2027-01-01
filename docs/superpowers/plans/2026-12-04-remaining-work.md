# 남은 작업 (2027-01-01 갱신)

## 2027-01-01 현재 — 남은 것은 이 절만 본다

아래 절들은 그때의 기록이다(끝난 항목이 "남음"으로 적혀 있을 수 있다). 12-24 뒤 끝난 계획: 160~205와 openspec 0.1.63·8c7a58b3 검토. 12-26 로드맵은
모두 끝났다.

**날짜가 정해진 것**
- 2027-01-14 뒤 실험실 백업 `r203a-20261231-214303` 지움(그때까지 삭제 잠금).

**사용자의 결정·준비가 먼저인 것**
- M4 맥 미니에 Apple 가상화 Rocky 10 VM — FT(계획 177), 강한 격리(계획 176), 메모리 회수(계획 188)를 KVM에서 재기.
- 정식 서명 키: RPM(계획 169), Windows 에이전트 MSI의 Authenticode(계획 96-7).
- Windows 장애 조치 클러스터용 공유 디스크(SCSI PR) — 지금 안 됨. 만들지부터 정한다.
- 검증필 암호 모듈·보증 문서 — 모듈 선택과 인증 일정이 먼저.

**장비·환경이 있어야 하는 확인**
- x86 서버: KVM 성능, SEV-SNP·TDX(계획 106), SMT 쿠키(계획 99), 강화 VM 켜기(계획 104), x86_64 RPM·deb 설치(계획 152).
- GPU·NPU(계획 94·95·126), FC·iSCSI 배열(계획 181·189), 실제 Ceph 디스크(계획 130·131·194·195), BMC(계획 82), 스마트 PDU(계획 123·154), 실제 TPM(계획 168·205),
  USB 장치(계획 187), 실제 S3(계획 143), Entra ID·Okta(계획 193), Windows 게스트 일부(계획 128·160).

**설계가 먼저인 것(장비 없이 할 수 있다)**
- FT를 켠 채 CPU·메모리 바꾸기 — COLO는 켠 뒤의 핫플러그를 다루지 못한다. 잠시 풀고 바꾼 뒤 다시 짓는 순서가 필요하다.
- FT의 드문 이중 고장: 켤 때 볼륨을 찾지 못하는 것, 멈췄다(SIGSTOP) 깨어난 노드의 옛 박동, 보조 QEMU가 죽은 직후의 덧씌움.
- FT를 켜는 요청과 라이브 마이그레이션 시작이 두 노드의 API로 같은 순간에 들어오면 둘 다 통과할 수 있다. 그러면 옮긴 노드가 도는 VM을 진 쪽으로 보고
  끝낸다(디스크는 온전하고 다시 켜면 된다). `ft.rs`의 `go_on`이 `give_up` 대신 `Rehome`을 적게 하면 닫히지만, 두 벌을 막는 자리라 따로 검토한다.
- 네트워크의 브리지가 10초 넘게 생기지 않으면 일반 격리 컨테이너는 다시 시도하지 않고 꺼진다(VM과 강한 격리는 다시 시도한다).
- NFS에 둔 컨테이너 루트를 두 노드가 함께 마운트하지 못하게 하는 잠금.
- 변경 미리 보기가 다루지 않는 것: 할당량·플러그인 권한, 부하 분산기와 유동 IP를 함께 바꾸기, 게이트웨이 응답, 볼 권한이 없는 NIC의 수.
- Ceph: admin·mon 키 교체, EC 풀의 k+m 바꾸기, 빈 CRUSH 버킷 지우기.
- openspec에서 까닭을 적고 남긴 Q-2037, Q-2049, Q-2051, Q-2052.

**필요할 때 하는 후속**
- 불변 OS 이미지, 망 끊긴 사이트용 OVN·OVS 꾸러미 묶음(계획 92 B안).

**알고 두는 한계**
- 로컬 LLM(qwen3)이 용량 예측의 뒤쪽 날짜를 가끔 틀림(가장 이른 날짜는 맞음).
- RHEL 계열의 `qemu-ga`로는 SELinux가 실행 중 IP 바꾸기를 막음(안내서에 적음 — Orbivisor 에이전트는 됨).
- FT의 자동 넘어감은 감사 기록이 아니라 이벤트·알림·마지막 장애 조치에 남는다(HA 재시작과 같다).

**0.1.70에서 닫은 것**(계획 175~180에서 미뤄 둔 작은 결함. 모두 실패하는 시험을 먼저 썼다)
- FT: 끈 VM을 다른 노드로 라이브 마이그레이션한 뒤 다시 켜면 도는 VM이 죽던 것(보안 검토에서 찾음), 보조 디스크 이름 자르기, 옛 주 노드의 늦은 정리, 30초 넘는 합치기, 끄기가 옛 주 노드로 가던 것, 끈 VM이 과반 없이는 켜지지 않던 것, 유지보수로 넘긴 까닭.
- 컨테이너: 주소를 못 받을 때의 2분 대기, 강한 격리로 올린 뒤의 멀티패스 실패, 64 KiB 넘는 붙여넣기(두 격리 모두), 얼리기 경고 글.
- 네트워크를 만든 직후 켠 VM·컨테이너가 꺼지던 것, 이중화를 끈 VM의 옛 기록이 SAN 준비를 막던 것, CLI 표의 제어 문자, 웹 YAML의 점이 든 웹훅 헤더(Q-2050), 정책 시뮬레이션이 일부만 관측한 NIC를 알리지 않던 것.

## 2026-12-24 현재

12-21 뒤 끝난 계획: 140~159(에이전트 업데이트·다시 깔기, 두 노드 넘겨받기,
상태 백업·패치 안내, 블록 풀 암호화 복사, 암호화 볼륨 옮기기, AI 근거 표, 호스트 예약, 여러 VM 옮기기, 동시 콜드 마이그레이션, 옮긴 볼륨 크기,
감사 기록 강화, 업데이트 파일로 업그레이드, 패키지 안의 SBOM, PDU 콘센트 강제 차단, 설치 ISO의 클러스터 만들기·합류, 부하 분산 자동 확장, 스냅샷 복제, HA 앱 감시,
wdmd 연결 넘기기).

**날짜가 정해진 것**
- 2026-12-29 뒤 실험실 백업 `rcsrc-clean-3` 지움.

**장비 없이 할 수 있는 것**
- 검증필 암호 모듈·보증 문서는 모듈 선택과 인증 일정이 먼저(같은 문서 빈 곳 1·6).

**장비·환경이 있어야 하는 확인**
- x86 서버: KVM 성능 비교, SEV-SNP·TDX(계획 106 설계 §10.2), SMT 쿠키(계획 99), 강화 VM 켜기(Secure Boot 펌웨어 — 계획 104).
- GPU·NPU: NVIDIA·AMD·Intel vGPU, MIG, 모델별 호환, 로컬 디스크 GPU VM 콜드 마이그레이션·`--numa auto`의 GPU NUMA(계획 94·95·126).
- 암호화 VM의 HA 노드 죽이기(계획 103), 실제 Ceph(계획 130·131 — 지금은 CI만), 실제 BMC(계획 82), Windows 게스트의 실행 중 IP 바꾸기(계획 128),
  실제 S3에서 상태 백업 되살리기(계획 143 — 지금은 가짜 S3).
- x86_64 RPM과 deb를 업데이트 파일로 실제 설치(계획 152 — aarch64 RPM만 확인).

**필요할 때 하는 후속**
- 호스트 신뢰(계획 105 뒤): ~~EK 인증서·credential activation~~(계획 168, 2026-12-26), ~~서명 패키지~~(계획 169, 2026-12-26 — 정식 키는
  사용자가 정함), ~~IMA 실행 파일 감시~~(계획 170, 2026-12-26 — 경보만, 막지 않음), 불변 OS 이미지.
- Windows 에이전트 MSI의 Authenticode 서명(계획 96-7).
- 망 끊긴 사이트용 OVN·OVS 꾸러미 묶음(계획 92 B안 — 그런 사이트가 생기면).

**알고 두는 한계**
- 로컬 LLM(qwen3)이 용량 예측의 뒤쪽 날짜를 가끔 틀림(가장 이른 날짜는 맞음).
- RHEL 계열의 `qemu-ga`로는 SELinux가 실행 중 IP 바꾸기를 막음(안내서에 적음 — Orbivisor 에이전트는 됨).

**2026-12-25에 닫은 것**
- 업그레이드 전 저장소 사본(계획 143-1)이 만들어지지 않음: `last-version`에 제품 판이 아니라 크레이트 버전(늘 0.1.0)을 적었다 → 빌드 판. 상태
  백업의 `orbivisord_version`도 같다. 새 판이 켜지다 죽기를 되풀이하면 사본이 밀려나던 것도 고침(업그레이드마다 하나).
- 게스트 에이전트가 알리는 판과 노드가 도구 ISO를 고르는 판 → 빌드 판. 같은 판이 없으면 가장 높은 판(글자 순이면 0.1.10 < 0.1.9).
- 도는지 알 수 없는 HA VM의 드문 경우 둘(계획 159 재검토): 끄기 요청(`evict`)·리스 잃음 단계의 `inspect` 오류도 도는 것으로 guard에 알리고,
  `full_sync`는 꺼진 것을 확인한 VM만 도는 목록에서 뺀다.
- 이 판 문제는 `ORBIVISOR_VERSION`을 준 빌드에서만 보인다 → `scripts/test-all.sh`에 `version` 단계.
- 용량 예측의 헛경보(25 %만 찬 풀이 "6일 뒤 가득"): 풀·데이터 파일 시스템의 하루 값이 6시간 칸 MAX라 빌드가 몇 분 채운 순간이 지금 값이 됐다 →
  칸 AVG의 최대. 할당·프로비전은 MAX 그대로.

**이번에 다시 보고 닫은 것(2026-12-24)**
- 에이전트를 다시 깐 뒤 완료 표시까지 5분 → 부팅 뒤 5분은 10초마다 다시 물음(9e923640).
- `overcommit.rs growing_a_running_vm_…`의 409 `revision_mismatch` → 다시 읽어 보냄(4043abe5).
- `web.rs browser_creates_from_the_launcher_…` → 원인 셋 고침(77c446ad·ebce8964·055a6a12).
- `file_restore sweep_stops_leftover_helpers_…` → `spawn`이 돌아온 직후 `/proc/<pid>/cmdline`이 비어 있는 때(svc01에서 3,000번에 22번) 치우기가
  시험 도우미를 남의 프로세스로 봄. 제품은 오래전에 뜬 도우미만 치우므로 시험만 고침(보일 때까지 기다림). 전체 driver 시험과 함께 200/200 통과.
- 지도 범례의 HA 옮기기 화살표 → 이미 있음(계획 133의 실시간 작업 색 셋). 네트워크 용어 그림의 어두운 테마 → 12개 주제 눈으로 확인, 고칠 것 없음.
- 판 건너뛰기 업그레이드(계획 114): 12-16판(ebae5756)·12-09판(edf4b214) → 지금, 노드 셋 롤링 업그레이드 둘 다 통과(Mac). 제품 문제는 없고
  시험의 빈틈 넷을 고침 — `ai-log-tools`·`restore-running-on`의 섞인 판 단언 없음, `voters` 1의 답이 낡음(142-4부터 400), 다시 깔기 단언이
  게스트 도구 없는 앞 판을 생각하지 않음. 이 단언들은 그 기능이 새것인 앞 판에서만 돌아 바로 앞 판 시험으로는 보이지 않는다.
- 재현되지 않은 가끔 실패(원인을 찾은 것은 아님 — 다시 나오면 로그부터): `the_leader_restarts_an_ha_vm_of_a_dead_node_on_another_node` 부하 속 6/6
  통과, macOS `a_tree_check_fences_only_when_every_condition_of_a_branch_fails` 여섯씩 동시에 48/48 통과.

## 2026-12-21 현재
- 12-15 뒤 끝난 계획: 108 복구 점검, 109~114(실험실 장애·UX·부채·규모·이주·백업 API·운영 품질), 115~124(홈·메뉴·HA 경우·업그레이드·라이선스·미리 보기·디스크 옮기기·원격 토큰·스마트 PDU·VM 여러 대 만들기),
  125~139(로컬 LLM·MCP, AMD·Intel vGPU, 규정 빈틈, 실행 중 NIC IP, 게스트 에이전트 2, Ceph 2·3, 위상 규모, 실시간 운영 지도, 지도 네트워크, HA 실시간 켜기, 용어, 목록 빠른 동작, 로그·진단, NFV). 각 계획 문서에 기록.
- 실험실 확인(12-21): 위조 트래픽(OVN 포트 보안·허용 주소) 막힘·허용·다시 막힘 확인, 91-6 풀 백업·복원(바이트 같음), 107 게스트 MTU 1442·이주 뒤 tap DHCP, 128 새 에이전트 능력 표·웹 IP 바꾸기.
- 실험실에서 찾아 고친 것(12-21): 에이전트 네트워크 적용이 `networkctl renew`(새 DHCP 안 보냄) → `reconfigure`, 용량 예측이 로컬 풀을 한 노드만 봄 → 노드마다 줄,
  업그레이드 계획의 "갈 곳 없음" 까닭이 영어 → 코드·번역, 활동 메뉴 숫자 뜻 툴팁·누르면 실패한 작업만, qga 다시 맞추기, 게스트 탭 설치 중 표시.
- 못 한 것: 암호화 VM의 HA 노드 죽이기(실험실 투표 노드 둘·위트니스 없음 → 하나 죽이면 정족수 잃음), iSCSI 포털 둘(대상 하나), TRIM은 설정만 확인.
- 제품 빈틈: 실행 중 게스트 에이전트를 호스트에서 업데이트시킬 길 없음(설치 스크립트는 에이전트가 돌면 건너뜀, `orbivisor-update`는 릴리스 공개 키 없는 빌드면 거절 — 실험실 빌드가 그럼).
- 확인 안 한 안내: 웹 NIC IP의 NetworkManager 안내 `nmcli device reapply`, Windows `ipconfig /renew`도 새 DHCP를 안 보낼 수 있음(실험실에 그 게스트 없음).
- 남은 작은 것: 스케줄러 CPU·NUMA·오버커밋 까닭 영어, ~~`metering_digest` API~~(2026-12-23 `GET /usage/ledger`), 로컬 디스크 GPU VM 꺼서 옮기기·`--numa auto` GPU NUMA·할당량 `gpus` 상태 머신(진짜 GPU 없음), ~~블록 풀로 암호화 복사~~(2026-12-23 계획 144).
  "NVML 없이 MIG 읽기"는 하지 않음(주인 결정, 계획 94).
- 실험실 정리: 2026-12-29 뒤 백업 `rcsrc-clean-3` 지움.

## 2026-12-05 기록

main은 `76e71122`(계획 85·87, 화면 고도화 1 모두 합침). 실험실 svc01·svc02에는 아직 `e5f3804e`(85-7까지)가 배포되어 있다.

## 끝난 것 (2026-12-04~05)
- 계획 85 화면 최적화 85-8까지 끝, main `87e0a0a0`.
- 화면 고도화 1(인프라 지도, 12/3~12/7 일정) 1~3일차 + 리뷰 1, main `c0a33b85`. 보고 `2026-12-04-infra-map-upgrade.md`.
- 계획 87 과금용 계량 87-1~87-7 끝, main `76e71122`. svc01 일반 시험 13단계 모두 통과(87-7 `29c0fd80`).

## 계획 87·화면 고도화 뒤 남은 것
- ~~실험실 확인(87-7)~~ 끝(2026-12-05, main `0bb16555`): 패킷·바이트 장부 합이 게스트 카운터와 0.01 % 안(ping·iperf3 TCP·UDP), 마이그레이션 중 원본+대상 합 정확·`partial` 없음, 데몬 멈춤은 체크포인트로 되찾음(정시 넘으면 `estimated`, 두 시간 합 정확), 두 노드 내보내기 바이트 같음. 기록 `2026-12-03-plan87-metering.md` "실험실 확인 결과". 남은 작은 것: 장부 요약(`metering_digest`)을 API로 볼 길 없음, 절차의 `lan`은 노드 안 브리지라 VXLAN으로 시험.
- GitHub 탐침(linux-kvm·ldap·package)과 main CI 결과 확인.
- ~~CLI로 바꾼 것이 사용량 "무엇으로"에 "API"로 적힘~~ — 2026-12-09 고침(`orbivisorctl` 모든 요청에 `Orbivisor-Client: cli/{판}`). `--reason`은 아직 선언형 명령만.
- 하루 두 번 켜고 끄는 VM 1,000대면 5년 사건 ≈ 0.8 GiB(예산 0.5 GiB) — 긴 soak 뒤 이진 부호화 판단.
- ~~첫 화면 묶음 ko 506 KB(예산 479 KB)~~ — 2026-12-09: 잼 방법은 계획 77과 같음(index.html 모듈 + modulepreload + 가장 큰 ko 조각, gzip -9).
  519,172 B(진입 421,617 + ko 97,555) → **475,159 B**(진입 377,564 + ko 97,595). VM 목록·작업 화면을 경로 조각으로(공용 `vcpus`·`tasks/TaskTable`을 떼어 냄),
  VM ⋯ 메뉴의 스냅샷·지우기·복제·비밀번호 바꾸기·⌘K 팔레트를 열 때 받음, 로그인 화면 경로 조각, `validName`을 `lib/validName`으로(스냅샷 검사가 VM 폼·NUMA·cloud-init을 끌고 옴).
  뺀 화면·팔레트는 첫 그림 뒤 쉬는 틈에 미리 받는다(`usePrefetchCommonScreens`). 남은 큰 것: ko 문구 97.6 KB, `DataTable` 5 KB, 홈 위젯.
- ~~인프라 지도 묶음 gzip 26.1 kB(예산 24 KiB)~~ — 2026-12-07 `fix/map-chunk`로 25.43 kB, 예산을 26 KiB로 올림(남은 것은 첫 화면 도구 띠·그림).
- 계획 85: S3 백업 저장소 폼 1440에서 17~33 px 안쪽 스크롤(알고 둠), svc01 전체 시험·실험실 배포 확인 안 함.

## 만들기 개편(CX) — 가지 `feat/create-ux`
- CX-1~CX-13 끝(2026-12-07) — 계획 `2026-12-06-create-ux.md`, 설계 `../specs/2026-12-06-create-ux-design.md`. 만들기 흐름을 작성기·빠른 카드·
  만들기 판(머리 "+"·`c`)으로, 도우미 초안은 작성기 채움. 안내서 `docs/guide/web-ui.md` "만들기" 절. 첫 화면 묶음 ko 510,341 → 493,687 B(main 대비
  −16.7 KB). e2e 14개(spec 32개) 통과, vitest 3,939개 통과. 아직 main에 합치지 않음.
- 남은 것: ~~Ceph·SDN 설정은 만들기 판 줄이 없음(설정 화면에서만)~~(2026-12-10 — 판의 "Ceph 스토리지"·"SDN" 줄이 세우기 작성기·서랍을 엶, Ceph 화면도 `?create=1`), DR 계획 탭의 고치기는 작성기가 아님, VMware 이전의 막힌 VM 빼기·
  가져오기 실행 폼(`RunSection`)은 옛 화면, VM 초안(도우미)은 아직 없음, ~~권한을 읽기 전에 온 `?create=1`은 버려짐~~(2026-12-09 고침 — 내 권한을 읽을 때까지 기다림), ~~390 시각표 칸 좁음~~(2026-12-09 — 휴대폰 폭에서 표를 돌려 요일이 열, 칸 ≈44×24px)·
  ~~1280×720 넓은 창이 낮게 열림~~(2026-12-09 — `wide="xl"` 창은 화면 맨 위 가운데에 붙여 화면 높이만큼)·~~역할 표 대비·Ceph 상태 표 390 axe~~(2026-12-09 고침 — 브라우저 axe 0, 역할 6장·Ceph 30장)(앞 단계 기록), ~~작성기 서랍의 처음 설정 도우미 배너(`?setup=`) e2e 확인 안 함~~(2026-12-10 — 확인하다 찾음: 작성기가 `?setup=`을 몰라 띠도 없고 만든 뒤 도우미로 돌아가지 않았음(풀·네트워크·백업·알림 네 단계 모두 CX 뒤 작성기) — 작성기가 `useSetupMode`를 받음, vitest·`create.spec.ts` 도우미 단계).

## 계획 84 — AI 운영 남은 것
- 84-9 마무리(가지 `feat/plan84-finish`)로 휴대폰·다크·영어 넘침(0·axe 0), 지표 아닌 근거 칩 web-it, 3노드 시험, 카드 문구 code화를 끝냄 — 합친 뒤 GitHub 탐침·main CI. 남은 것: 진짜 키 확인(선택), 스케줄러가 지은 CPU·NUMA·오버커밋 까닭은 영어, 용량 화면 비우기 까닭도 새 `code`로 그릴 수 있음.

## 기술 부채
- CI 가짜 soak의 설명 안 된 RSS ~2 MiB/분, 스냅숏 안의 기록, Raft joint membership 멈춤, 마이그레이션 TLS 권한, steal·디스크 지연 지표, 경보 묵음, 메모리 회수·동적 배율, `tasks.test.tsx` sonner 타이머 오류, IP 일괄 조회, 12시간 soak 다시.
- macOS `ha.rs a_tree_check_fences_only_when_every_condition_of_a_branch_fails` 가끔 실패.
- linux-kvm `orbivisord/tests/ha.rs the_leader_restarts_an_ha_vm_of_a_dead_node_on_another_node` 한 번 실패(2026-12-09 CI 48270750972): A를 다시 켠 뒤
  B가 HA 리스를 잃어(시험의 2초 펜싱) 되살린 VM을 스스로 끔 — 부하 탓으로 보이나 원인은 못 찾음.
- svc01 `overcommit.rs growing_a_running_vm_for_the_next_restart_stays_within_the_limits` 가끔 409 `revision_mismatch`(84-9에서 봄, 세 번에 한 번).

## 실험실·후속
- 계획 82 실제 BMC 확인, 계획 83 화면 흐름·규모 수치.
- 실험실 정리(2026-12-14): se-a·se-b VM·볼륨·스냅샷·백업 지움, `sus78`·`lk78`·`s78-*` VM은 이미 없음. 남음: 백업 `s78-4`(잠금 2026-12-14 18:11 KST까지 — 그 뒤 지움), `test-vm`·`san-vm`(91-6 확인용)은 둠.
- 실험실 오버커밋 설정: 사용자가 CPU ×4로 켜 둠.

## 다음 로드맵
- K8s → flow→SG → fleet → **SAN 개선** → **SDN 내장화** → energy (번호는 이어서 — 계획 90 fleet, 91 SAN 개선, 92 SDN 내장화, 93 energy).
- 계획 91 SAN 개선(2026-12-06 사용자 요청 "계획 90 끝나고 SAN 개선 계획으로"): 공유 LVM(iSCSI·FC·멀티패스) 풀의 제약 줄이기 — iSCSI CHAP 인증, 공유 LVM 스냅샷(LVM 스냅샷 또는 LV 위 qcow2), 공유 LVM을 클러스터 사이 "같은 저장소" 판정(계획 90 `pool_identity`)에 넣기. 함께 볼 것: 씬 프로비저닝(만들 때 0 채우기 대신), raw만인 제약, 백업 보관 위치. 계획 90 다음에 설계부터. → 설계·계획 작성(2026-12-07, 가지 `feat/plan91-san`) — `2026-12-07-plan91-san.md`: 단계 91-1 iSCSI CHAP·상호 CHAP·여러 포털, 91-2 LV 위 qcow2(새 기본·0 채우기 없음·TRIM), 91-3 qcow2 내부 스냅샷(스냅샷마다 LV 예약), 91-4 같은 저장소 정체(VG UUID·sanlock·host_id), 91-5 웹, 91-6 마무리(실험실은 12/14 뒤). 주인 물음 12개는 권고안으로 진행.
  - 2026-12-07: 설계·계획(`specs/2026-12-07-san-design.md`, `plans/2026-12-07-plan91-san.md`), 91-1 CHAP·91-2 공유 LVM qcow2·91-3 스냅샷(공간 미리 잡기·507)·91-4 VG 판정·91-5 웹 구현, main 합침(6f47ced7)·svc01 일반 시험 통과·실험실 배포. 같이 고친 것: 디스크 시리얼·WWN을 UUIDv7 뒤쪽에서(같은 ms 볼륨 충돌 — CSI 이름 규칙도). 남음: 91-6 실험실(12/14 뒤 — iSCSI·CHAP·lvextend 탐침·sanlock host_id), `RUNNING_SNAPSHOT_RESERVE`는 탐침 결과 따라 바꿈.
- 계획 92 SDN 내장화(2026-12-06 사용자 결정): **A안 먼저** — 처음 설정 마법사·`cluster init`에서 SDN을 기본으로 켬(끌 수 있음), 노드가 들어오면 chassis 자동 설치(지금은 관리자가 `sdn init`·`sdn chassis install`). **B안(오프라인 OVN·OVS 꾸러미 번들)은 망 끊긴 사이트가 실제로 필요할 때** — 그때는 배포판 원본 꾸러미를 재빌드 없이 넣고(서명 그대로, OS 업데이트가 덮음), 처음 설치용으로만, CI가 번들 판의 알려진 CVE를 검사(보안 업데이트 책임 줄이기). 직접 빌드·Rust 데이터 평면은 하지 않음.
  설계·계획 작성(2026-12-07, 가지 `feat/plan92-sdn`) — 설계 `../specs/2026-12-07-sdn-builtin-design.md`, 계획 `2026-12-07-plan92-sdn-builtin.md`(단계 92-1~92-6: 타입·순수 판단 → 리더 자동 관리자 → 켜기·끄기 API·`cluster init --no-sdn`·CLI → 웹 SDN 켜기 → 실제 시험 → 문서·실험실 12/14 뒤). 주인 물음 14개는 권고안으로 진행.
  - 2026-12-07: 92-1~92-5 구현(가지 `feat/plan92-sdn`, 아직 main에 합치지 않음) — 타입·순수 판단(`SdnSpec.auto`·`auto::plan`·실패 코드 넷·경보 `sdn_auto_failed`·기능 `sdn-builtin`), 리더 `SdnAutoKeeper`·`sdn_ops`, `PUT/DELETE /sdn/auto`·`DELETE /sdn`·`cluster init` 기본 켬(`--no-sdn`)·CLI `sdn enable|disable|auto`, 웹 SDN 켜기·자동 관리 구획·처음 설정 SDN 줄(첫 화면 +124 B), `sdn-it`·`sdn-multinode-it` 자동 판(`#[ignore]`, CI matrix `auto`). 92-6 문서 끝(안내서 network·getting-started·cluster·web-ui·glossary·development, architecture §11.4, index, data-format 주석).
    탐침 `ovn`·`sdn-multinode`(auto·manual) 통과, 탐침 `linux-kvm`은 qemu-img `-f` 시험 고침 앞 판이라 그 하나만 짐(main에서 고침), svc01 일반 시험 통과(파일 복원 `sweep_stops_leftover_helpers…` 한 번 짐 — 혼자 5번 통과, 부하 때의 들쭉날쭉), main 합침(2026-12-07). 남음: 92-6 실험실(**12/14 뒤** — 계획 92-6 실행 기록의 체크리스트).
- 계획 93 energy(로드맵 마지막): 노드 전력 지표(BMC Redfish·IPMI DCMI → in-band IPMI → hwmon 전력계 → RAPL → 모델, 5초 표본·따로 둔 RRD `metrics/power/`·기간 kWh·`coverage`), VM 추정 몫(동적 = CPU 시간, 유휴 = 할당 메모리)·계량 장부 kWh·탄소, 탄소 강도(고정 + 주간 일정·PUE, 잰 때의 강도), DPM(리더 `PowerManager` off·recommend·auto — 45/81 %·40분/5분·시간대 내다보기, 투표 멤버·리더·위트니스·SDN 중앙·Ceph·로컬 디스크 VM·복제 대상은 끄지 않음, 끈 뒤 N+1 ok, 깨우기 시험을 지난 노드만 auto, OS 정상 종료로 대기·WoL·BMC·명령으로 깨우기, `node_wake_failed`). → 설계·계획 작성(2026-12-07, 가지 `feat/plan93-energy`) — `2026-12-07-plan93-energy.md`: 93-1 전력 읽기, 93-2 기록·kWh·탄소·`/energy`, 93-3 VM 몫·계량, 93-4 DPM 타입·순수 판단, 93-5 끄기·깨우기 실행(수동·가짜 BMC), 93-6 리더 관리자, 93-7 웹, 93-8 `dpm-it`(여러 데몬 + 가짜 BMC·WoL), 93-9 마무리(실험실은 12/14 뒤). 주인 물음 15개는 권고안으로 진행.
  - 2026-12-07: 93-1~93-8 구현(가지 `feat/plan93-energy`, 아직 main에 합치지 않음) — 전력 읽기·기록·kWh·탄소·`/energy`, VM 몫·계량 kWh·탄소(곁 장부 날 줄 판 2),
    DPM 순수 판단·대기·깨우기 실행·리더 `PowerManager`, 웹, `dpm-it`(이 Mac 147 s, CI `linux-kvm` FEATURES에 더함). 93-9 문서(안내서 `docs/guide/energy.md` 새, hardware·capacity·usage·
    cluster·web-ui·access·용어집·아키텍처). 설계와 달라진 것: 규칙 3 남는 비투표 구성원 1, 모드 off는 DPM이 넣은 대기만 깨움, 비우는 중 리더 kill은 새 리더가 되돌림.
  - 2026-12-08: svc01 일반 시험(13/13)·탐침 `linux-kvm` 통과, main 합침 bc9d27eb, 실험실 배포 9e5c3dd6. main CI 고침(전력 설정 서랍, 표 허용 목록, terraform `power`,
    upgrade 섞인 판 단언) c9de9ef8 — CI 전부 통과(macOS check는 GitHub 러너 부족으로 한 번 다시 돌림).
  - 2026-12-08 실험실(앞당김 — 93-9·92-6·91-6·90-10, 가지 `fix/sdn-auto-settle`): 기록은 각 계획 문서. 실험실에서 찾아 고친 것 여덟 — SDN 자동 chassis 2초마다 다시 설치,
    CLI가 Task 경고를 안 찍음, 다시 합류한 노드 등록이 사라짐, 탄소 "unknown" 글, DPM 건너뛴 노드가 UUID, 공유 LVM `vgimportdevices` 안내, qcow2 공유 LVM 되돌리기 경합,
    iSCSI가 오래 끊긴 뒤 sanlock 잠금 공간 잃음. 남음: ~~fleet 안내서 `docs/guide/fleet.md`~~(2026-12-09), 90-10 웹·게스트·장애 주입, 91-6 풀 백업·TRIM·포털 둘.
    작은 것: ~~`node wake --all`~~(2026-12-09)·~~대기 노드 업그레이드 안내~~(2026-12-09 — 노드 업그레이드 확인 창)·
    ~~`orbivisor_node_standby` 게이지 없음(설계에만)~~(2026-12-09 — 리더가 냄), ~~위젯 도움말 "10초마다"(실제 5초)~~(이미 "5초마다"), ~~식 `node.power_w`가 단위 종류 Rate라 `MiB/s` 같은 단위도 받음~~(2026-12-09 — `W`·`kW`만, 웹 식 해석기는 `power_w`를 아예 몰랐음 — 같이 고침), ~~BMC 깨우기가
    하드웨어 감시의 (읽기 전용일 수 있는) 계정을 먼저 씀~~(2026-12-10 — 펜싱 계정 먼저, 없을 때만 하드웨어 감시).
- 계획 94 GPU(passthrough·vGPU·MIG, GPU 풀, 노드 그룹·아끼기, GPU 노드로만 가는 모든 이동 길·이동 정책·`vm move --cold`, NVML·sysfs 지표·Prometheus·경보 다섯, 할당량·계량·`gpu.use`, CLI·선언형·Terraform·웹): 설계·계획 작성(2026-12-08, 가지 `feat/plan94-gpu`) — `2026-12-08-plan94-gpu.md`. 주인 물음 8개는 권고안으로 진행(진짜 GPU 없음, 정책 기본 `block`, 아끼기 soft·80, MIG 정적).
  - 2026-12-09: 94-1~94-9 모두 main(`6bc09a5b`)에 합침, CI·svc01 일반 시험·탐침 `linux-kvm`(`vfio-it`) 통과, 실험실 배포·GPU 없는 점검 통과(`7014307b`). 남음: 진짜 NVIDIA·AMD·Intel 하드웨어 확인.
    작은 것: ~~클러스터 기본 이동 정책 설정(`PATCH /settings`)~~(2026-12-09 — 설정 `gpu_policy`·기능 `gpu-default-policy`·CLI `gpu policy`·선언형·웹 GPU 화면 이동 정책 칸), 노드 로컬 디스크 GPU VM의 꺼서 옮기기(오프라인 디스크 복사), NVML 없을 때 `nvidia-smi mig -lgi`로 MIG 읽기·모델 이름, MIG-backed vGPU의 GI 지정·~~맨 MIG 프로필 청구 거절을 API에서~~(2026-12-10 — 거절 대신 받음: 자리 고르기가 그 프로필 위의 MIG-backed 형식을 고름, 형식 없는 GPU는 자리 없음), ~~VM vNUMA와 GPU NUMA 맞추기(`prefer_numa`)~~(2026-12-10 — 켤 때 NUMA 배치 뒤 첫 게스트 노드의 호스트 노드를 GPU 고르기에 넘김; 남음: 설계의 `--numa auto`면 GPU 쪽 NUMA에 vCPU 놓기), 할당량 `gpus`의 상태 머신 세기,
    ~~사용량 목록 JSON·CLI `usage --include gpu`~~(2026-12-09 — 합의 `gpu: [{pool, profile, hours}]`, 표 `GPU_H`)·폴더 할당량 ~~CLI~~(2026-12-09 — `folder quota set --gpu POOL=N`·`folder usage`의 풀마다 줄)/~~웹~~(2026-12-09 — 할당량 창의 풀마다 칸)의 GPU 칸, ~~`ha-group`·`placement-rule`·`dr plan` CLI의 `--node-group`·`gpu_pools`~~(2026-12-09 — `--node-group`, `dr plan get`의 `gpu pools` 줄; DR 맵은 계획 파일로), ~~`gpu pool create`의 손 장치·`allowed_folders`·`vf`~~(2026-12-09 — `--pci`·`--allowed-folder`·`--vf`, `set`의 `--pci`·`--allowed-folder`·`--no-allowed-folders`), ~~노드 GPU 기록 CLI~~(2026-12-09 — `node gpu history NODE ADDRESS`), ~~Terraform 문서 생성기로 다시 만들기~~(2026-12-09 — OpenTofu로 다시 만듦: 바뀜 없음, `ha_check` 예시를 `examples/`로),
    웹: ~~VM GPU 청구 고치기~~(2026-12-09 — VM GPU 탭 "고치기": 풀·프로필·개수·이동 정책·GPU 빼기, 같은 풀이면 고정 장치 그대로, 청구 둘 이상은 고치지 않음)·~~풀 `allowed_folders`~~(2026-12-09 — 풀 대화상자의 VM 폴더 고르기)/~~손 장치 편집~~(2026-12-09 — 모델로·장치 하나하나 고르기)·~~`gpu.use`를 `PRIVILEGES`·역할 편집에~~(2026-12-09)·~~HA `waiting` 표시·경보 `gpu_pool` 링크 `/gpu`~~(2026-12-09 — VM 개요 경고 띠 + GPU 화면 링크, 경보는 `/gpu`로)·~~fleet 찾기 GPU 열(인벤토리 프로토콜)~~(2026-12-09 — 인벤토리 줄 `gpu` 글, CLI `GPU` 열, 웹 찾기 GPU 열)·~~용량 화면 풀 남은 프로필~~(2026-12-10 — 예측 탭 클러스터 범위에 "GPU 남은 자리" 표: 풀·프로필·남음, GPU 노드 없으면 묻지 않음)·~~템플릿 배포 GPU 칸~~(2026-12-09 — API `clone`의 `gpus`·CLI `template deploy --gpu/--no-gpu`·배포 작성기 GPU 패널)·~~휴대폰 VM 카드 GPU 글~~(2026-12-09)·~~e2e(`web-it`에 가짜 GPU 노드 장치)~~(2026-12-10 — `[test] gpu_root`·`gpu.spec.ts`: GPU 화면 장치·vGPU 풀·클러스터 기본 정책·빌더 GPU 칸), ~~받는 쪽 `gpu` 없음 409 시험~~(2026-12-09 — `fleet_move.rs` `a_gpu_vm_waits_for_a_receiver_that_knows_gpus`), VM 전력 몫의 GPU 몫·Intel PMU·MIG 인스턴스별 메모리·GPM.
- 계획 95 가속기 호환(A100·H100·H200·B300 모델 표·모델별 MIG 점검·HGX NVLink 패브릭 안내·큰 BAR(q35 pci-hole64·OVMF MMIO·phys-bits, aarch64 highmem 창)·NPU를 GPU 풀의 `kind: npu`로):
  설계 `specs/2026-12-09-accel-compat-design.md`, 계획 `2026-12-09-plan95-accel.md`, 안내서 `docs/guide/gpu.md` "모델별 호환". 2026-12-09 main(`edf4b214`)에 합침·배포. 남음: 실기 확인(가짜 sysfs·NVML·인자 시험뿐),
  확인 못한 장치 id(Huawei Ascend 등 — 클래스 0x1200으로는 찾음), NPU 지표는 hwmon 온도·전력만, aarch64 8장은 QEMU 10.0 이상.
- 2차 고도화(사용자 일정 "[2차] Orbivisor 고도화", 2026-12-09 main `edf4b214`·배포): 1일차 용도 카드 "바로 만들기"(최신 Linux 템플릿으로 곧바로)·VM 빌더 "여기서 만들기"(화면 이동 없이 네트워크·풀·보안 그룹·ISO),
  2일차 "이전" 묶음을 가상 머신 묶음으로·⌘K 동사만 입력(`스냅샷`·`옮기`·`start` → VM 고르기), 3일차 파일 풀 qcow2 → qcow2 업로드를 풀에 바로 쓰기(사본·변환 없음, `qemu-img check`, 암호화 qcow2 거절 — 실험실에서 바이트 같음 확인).
  메뉴 묶음·⌘K·조각 업로드(단계·속도·남은 시간)는 이미 있어 차이만 넣음. 남음: Windows·ISO·빈 VM의 바로 만들기(일부러 뺌), vmdk 등 다른 원본은 여전히 업로드 디렉터리에서 변환.
- 계획 96 게스트 도구(2026-12-10 주인 요청 "1, 2번 둘 다"): A 자동 설치(`guest_agent.install`·`kind auto|qemu_ga|orbivisor`, cloud-init vendor-data multipart + 도구 CD `OBVTOOLS`, 망 끊기면 도구 CD의 에이전트,
  Windows `install.ps1`, cloud-init 없는 Linux 템플릿은 도우미 VM으로 넣기) + B `orbivisor-agent`(Rust, qemu-ga 호환 + `orbivisor-hello/metrics/hooks/health/update`, 정책 파일, Linux·Windows VSS·FreeBSD).
  설계 `../specs/2026-12-10-guest-tools-design.md`, 계획 `2026-12-10-plan96-guest-tools.md`(96-1~96-10). 주인 물음 9개는 권고안으로 진행.
- 계획 88 쿠버네티스 연동(CSI 드라이버·CCM·Cluster API 공급자 + 서버의 디스크 serial·virtio-scsi·붙이기 끝점·볼륨 스냅샷·토큰 레이블 울타리, `k8s/` Go 모듈): 설계·계획 작성(2026-12-05, 가지 `feat/plan88-k8s`), 단계 88-1~88-11 구현(2026-12-06) — `2026-12-05-plan88-kubernetes.md`. 주인 물음 9개는 권고안으로 진행. 실험실 e2e 한 번 통과(aarch64 TCG, 작업 클러스터 서기·PVC·스냅샷·블록·다시 붙이기·LB·늘리기/줄이기·울타리·지우기, 32분, 남은 것 0). 남음: 탐침 `k8s-kvm`(x86) 한 번, main 합치기·CI, 실험실에 88-11 CLI 고침 배포.
- 계획 89 흐름 관측 → 보안 그룹 제안(집행 평면의 새 연결 기록 — nftables NFLOG·OVN ACL 로그, 노드 로컬 `flows.redb` 30일, 원격 그룹 `Rule.remote_group`·기록만 모드 `mode: audit`, 제안 `FlowSuggestion`·돌려 보기·승인 적용·집행, 권한 `network.flows`, 웹 방화벽 탭): 설계·계획 작성(2026-12-06, 가지 `feat/plan89-flow-sg`), 단계 89-1~89-9 구현(2026-12-06) — `2026-12-06-plan89-flow-sg.md`. 주인 물음 9개는 권고안으로 진행. 실험실 확인 통과(svc01·svc02, VXLAN + SDN, VM 다섯, 옮기기 중 관측, 제안 → 돌려 보기 → 기록만 → 막힐 뻔함·경보 → 집행 → 막힘·경보, 몰림의 `sampled`) — 실험실에서 찾은 OVN 로그 다시 열기·다이어그램 선 가림 고침. 실험실 OVN은 26.03.4(설계의 24.03.8이 아님). 남음: 탐침 `ovn`·`sdn-multinode`·`linux-kvm` 한 번(24.03 acl_log 고정물은 탐침 PROBE 줄에서), main 합치기·CI, 적용 중 실패 되돌림의 실험실 확인(경합을 못 만듦 — 단위·API 시험만).
- **보안 로드맵 — VMware 수준 보안 강화**(2026-12-10 주인 요청 "로드맵에 올리고 순서대로 계속 진행"; QEMU는 그대로, VMM을 바꾸지 않음):
  1. 계획 98 QEMU 격리 — 98-1 seccomp(`-daemonize` 대신 새 세션) → 98-2~98-5 root 내리기·fd 넘기기(디스크·ISO·tap·RBD secret·vfio)·상태·웹 →
     98-6 SELinux MCS, 보강: VM마다 다른 uid(SELinux 없는 노드도 VM끼리 갈림). 설계 `../specs/2026-12-10-qemu-hardening-design.md`.
  2. ~~부채널 — Linux core scheduling(VM마다 쿠키), VM 사이 KSM 기본 끔~~ — 계획 99로 끝남(2026-12-14, 빈 메모리 돌려주기·TCG 캐시 함께, `2026-12-14-plan99-side-channel-memory.md`).
  3. ~~VM 디스크 암호화 — qcow2/LUKS, 키는 노드 메모리에만, 외부 KMS(KMIP)·클러스터 내장 키 공급자, 암호화 VM의 이주·복제·스냅샷·백업~~ — 계획 103으로 끝남(2026-12-14, `2026-12-14-plan103-disk-encryption.md`; 남음: HA 노드 죽이기 실험실, 블록 풀로 암호화 복사).
  4. 잠금 모드(SSH·셸 끄기, API·웹·비상 콘솔만)·보안 기준 점검 화면(노드·VM 설정 점수와 고칠 것)·"강화 VM" 하드웨어 프로필. — 계획 104로 끝남(2026-12-14)
  5. ~~호스트 신뢰 — 설치 ISO Secure Boot 서명 체인, TPM 측정 부팅·원격 증명으로 VM 받기 조건~~ — 계획 105로 끝남(2026-12-14,
     `2026-12-14-plan105-host-trust.md`; 내장 검증기·TOFU 승인·enforce는 새 배치만 막음. EK 인증서·credential activation은 계획 168(2026-12-26),
     서명 패키지는 계획 169. 남음: IMA 실행 허용 목록, 불변 OS 이미지).
  6. ~~기밀 VM — AMD SEV-SNP·Intel TDX(실험실에 CPU 없음 — CI·실기)~~ — 계획 106 구현(2026-12-15,
     `2026-12-15-plan106-confidential-vm.md`, main 1da0c017·실험실 능력 없음 경로 확인; 남음: 실기 SEV-SNP·TDX 검증(설계 §10.2)).
  - ~~메모리 오버헤드 줄이기(계획 99)~~ — 2번과 함께 끝남(qcow2 L2 캐시는 QEMU 기본 그대로).
  - 2026-12-10: 98-1 구현(가지 `feat/plan98-qemu-harden`) — 실험실 QEMU 10.1에서 `spawn=deny`·`elevateprivileges=deny`가 `-daemonize`를 막는 것을 확인하고 새 세션으로 띄우게 바꿈.
- ~~계획 107 네트워크 영역~~ — 끝남(2026-12-15, `2026-12-15-plan107-network-zones.md`, main 4944d0c0·실험실 실제 dhcpcd로 내장 DHCP·포트 보안·DHCP 가드 확인). 남음: 실제 게스트 OS로 MTU 적용·RENEW·이주 뒤 tap 다시 붙기, 웹 화면 눈 확인, 커널 SNAT·라우팅·EVPN·커널 IPv6 DHCP(범위 밖).
- 네트워크 용어 다이어그램 설명(2026-12-15 주인 요청, main 84a08b03 + 107-4 영역 주제) — 남음: 어두운 테마 눈 확인.
- 간헐 실패(2026-12-10): linux-kvm `web.rs browser_creates_from_the_launcher_in_few_clicks`(create.spec 3번째, `/`에서 `/login`으로 안 감) 두 번째 —
  결과물에 화면이 안 남던 것(spec마다 출력 폴더) 고침, 다음에 나면 trace로 원인. 실험실(aarch64 TCG) `qemu_driver` 넷(디스크 떼기 5초·펌웨어 60초)이 main에서도 늘 실패 — 시간 한도.
