# 계획 129 — Orbivisor 게스트 에이전트 2단계 (구현 계획)

앞 단계: [계획 96 게스트 도구](2026-12-10-plan96-guest-tools.md)(자동 설치·도구 CD·Orbivisor 에이전트). 브랜치
`feat/plan129-guest-agent-2`(작업 트리 `~/ai-pjt/opLite-wt/ws129`), 한 번에 병합한다. 사용 안내는
[게스트 도구](../../guide/guest-tools.md)·[VM 무중단 유형 변경](../../guide/vms.md#vm-무중단-유형-변경).

계획 96의 빈 곳 셋: Windows의 `auto`·`orbivisor`가 도구 ISO에 MSI가 없어 qemu-ga 길만 됐고, 실행 중에 더한 vCPU·메모리를
게스트가 켜지 않으면(udev 규칙·커널 기본값이 없는 Linux) 쓰지 못하는데 호스트는 그것을 알 길이 없었고, 웹 VM 만들기에서
자동 설치를 사람이 찾아 켜야 했다. 주소 다시 적용(`orbivisor-net-apply`)은 계획 128의 몫이라 여기서 하지 않는다.

## 129-1 도구 ISO에 Windows 에이전트 MSI

- CI `package` 작업이 `guest-agent-windows`를 기다려(`needs`) 그 작업의 `orbivisor-agent-windows` 산출물(MSI 둘)을
  `dist/guest-agents`로 받고 `build.sh --agents`가 `windows/orbivisor-agent-{x64,arm64}.msi`로 넣는다(이름·`SHA256SUMS`·
  `SHA256SUMS.sig` 길은 계획 96 그대로). FreeBSD 바이너리는 여전히 없어 `--allow-missing`을 두고, 빠지면 안 되는 넷(Linux 둘·
  MSI 둘)은 ISO의 `SHA256SUMS`에서 확인한다.
- `install.ps1`은 그대로다: `auto`는 virtio-win CD의 qemu-ga MSI, 없으면 이 CD의 Orbivisor MSI(`SHA256SUMS`와 견줌),
  `orbivisor`는 이 CD의 MSI만.
- **Windows 기본 권장은 `auto`(qemu-ga 먼저)** — Orbivisor 에이전트는 Windows에서 VSS 공급자가 없어 파일 시스템을 얼리지
  못한다(계획 96 한계). `auto`는 둘을 함께 깔지 않는다(둘 다 있으면 호스트가 Orbivisor 포트를 골라 VSS 얼리기를 잃는다).
- Windows 지표의 CPU 수를 프로세스 친화도(`available_parallelism`, 뜰 때 정해짐)에서 켜진 논리 프로세서
  (`GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)`)로 — 핫플러그로 더한 CPU가 곧바로 보인다.

## 129-2 핫플러그로 더한 vCPU·메모리를 게스트 안에서 켜기

- 새 `orbivisor-agent/src/online.rs`(`Watcher`, `summary`): sysfs 뿌리를 받는 순수 로직(가짜 sysfs로 시험).
  - CPU: **새로 나타난** 꺼진 `cpu/cpuN`만 켠다(`online` ← 1). 뜰 때 꺼진 것(`maxcpus=`·`nosmt`·사람)과 알던 것이 꺼진 것
    (떼는 중 커널이 끔)은 두고, 사라졌다 다시 나타나면 새것.
  - 메모리: 꺼진 `memory/memoryN`(`state` = offline)을 켠다(뜰 때 꺼진 것 포함 — 부팅 메모리는 커널이 늘 켬). 옮길 수 있는
    메모리 + 블록 ≤ 커널 메모리 × 3이면 `online_movable`(다시 뗄 수 있음), 아니면 `online`, `online_movable`을 거절하면
    `online`. 영역은 켜진 블록의 `valid_zones`로 센다. 알던 블록이 꺼지면 둠(virtio-mem이 떼는 중), `going-offline`도 둠.
  - 처음 본 꺼진 것은 한 차례 기다린다 — udev 규칙·커널(`auto_online_blocks`)이 먼저 켜게.
- `main.rs`: Linux에서 게스트 포트(`--device`·기본)로 돌고 정책 `auto_online`이면 2초마다 도는 스레드. 켠 것·실패는 표준
  오류(journal). 시험용 `--socket`은 그 기계의 sysfs를 건드리지 않는다.
- `policy.rs`: `auto_online: bool`(없으면 참). 도구 ISO `linux/policy.toml`에 `auto_online = true`와 설명.
- 지표: Linux `orbivisor-metrics`에 `hotplug`(`cpus_online`·`cpus_offline`·`memory_online`·`memory_offline` 바이트).
- vCPU 떼기 전 끄기는 하지 않는다: Linux는 ACPI 꺼내기 요청을 받으면 커널이 CPU를 끄고 내어 준다(`acpi_processor` 꺼내기
  길). 60초를 넘기는 때는 게스트가 그 CPU를 끌 수 없는 때(CPU 0·묶인 일)라 미리 꺼도 같고, 에이전트는 무엇을 뗄지 모르며,
  호스트 핫플러그 Task에 에이전트 부르기를 더하는 것은 득보다 위험(멈춘 에이전트가 떼기를 늦춤)이 크다.

## 129-3 호스트·API·웹: "게스트가 받음"

- types `guest.rs`: `GuestMetrics.hotplug: Option<GuestHotplug>`(옛 에이전트·Windows는 없음, serde 기본 — 노드 사이 RPC는
  JSON이라 옛 노드와 섞여도 됨). `GET /vms/{key}/guest`의 `info.metrics.hotplug`로 그대로 나간다(새 경로 없음).
- 웹 `vms/hotplug.ts` `guestUptake`: 실행 중에 **더한** 것만 — vCPU(켜진 CPU 수, 없으면 `cpus`)와 메모리(켜진 블록, Linux만).
  하드웨어 탭 vCPU·메모리 칸 아래 "게스트가 받음" / "게스트가 아직 못 받음: 켜진 vCPU 2/4". 핫플러그 상한이 있는 실행 중 VM이고
  에이전트 채널이 있을 때만 게스트 정보를 묻는다(게스트 탭과 같은 질의 열쇠).

## 129-4 VM 만들기 기본값

- 빌더 `agentDefault`(state.ts): 빈 VM 바탕에서 cloud-init(Windows cloudbase-init)이 켜져 있으면 "게스트 에이전트 자동 설치"와
  에이전트 채널을 켜고, 꺼지면 설치를 끈다. 사용자가 그 칸(설치·채널)을 직접 고르면(`agentChosen`) 더 따라가지 않고, 템플릿
  바탕은 건드리지 않는다. 클러스터가 받을 수 있을 때만(`guestToolsReady`: 모든 노드가 `guest-tools` + 도구 ISO가 있는 노드)
  — 아니면 서버가 409 `cluster_upgrading`이거나 설치가 실패한다. CPU 모델처럼 화면이 스스로 고른 값이라 되돌리기에 쌓지 않는다.
- API·CLI·선언형 기본값은 그대로 끔(옛 클라이언트·스크립트 호환).
- "에이전트 종류" 아래 설명을 고른 종류마다 한 줄로(자동 / qemu-ga만 / Orbivisor 에이전트 — 지표·앱 일관 훅·핫플러그 자원
  자동 켜기, Windows 얼리기 못 함).

## 시험

- 에이전트: `online.rs` 가짜 sysfs 시험 넷(새 CPU 켜기·뜰 때 꺼진 CPU 두기·다시 꺼진 것 두기·사라졌다 다시 나타남, udev가 먼저
  켠 것, 메모리 movable 비율·going-offline, `summary`), `policy.rs`(`auto_online` 기본 참·false·잘못된 값), Linux 지표의
  `hotplug.cpus_online` = `cpus`.
- types: `GuestMetrics::from_agent`의 `hotplug`(있음·없음·음수 0).
- 웹: `guestUptake`·`guestToolsReady`·`agentDefault` 단위, 빌더 화면(cloud-init을 켜면 설치가 켜짐·종류 설명·끄면 그대로·
  `guest-tools` 없는 클러스터는 끔), 하드웨어 탭("게스트가 아직 못 받음: 2/4", "게스트가 받음").
- CI: `package`가 ISO의 MSI 둘을 확인, `guest-agent-windows`가 Windows 빌드·시험(`GetActiveProcessorCount`).
- 데이터 형식: `GuestHotplug`가 API 스키마에 들어 `data-format.txt` 지문이 바뀌었는데 이 갈래에서 줄을 더하지 않았다(main CI의
  `data_format` 실패 하나에 섞임). 같은 날 뒤 병합들이 합친 지문을 적어 main은 지나간다. 판단은 같은 번호 1이다 — 게스트 지표는
  선택 칸이고 앞 판은 모르는 칸을 무시한다.

## 실험실 확인

실험실(Rocky 10 aarch64 svc01, TCG, QEMU 10.1.2 — 노드 `hotplug.memory` 참·`cpu` 거짓)에서 Ubuntu 24.04 arm64 클라우드 이미지로
본 것이다. 도구 ISO는 이 갈래에서 aarch64 Linux 에이전트만 넣어 만들었다(MSI 없음 — MSI는 CI `package`만 넣는다).

- **자동 설치가 돌지 않던 것을 찾아 고침**: `guest_agent: {install: true, kind: orbivisor}` VM이 20분 뒤 실패했다. 게스트
  `cloud-init.log`에 vendor-data 셸 스크립트 부분을 쓰다 `UnicodeEncodeError: … surrogates not allowed`로 처리기가 실패한
  것이 남았다 — 부분 몸통에 든 한국어 주석(8bit UTF-8)을 cloud-init 24.x가 쓰지 못했다(계획 96부터 있던 문제, 실험실에서
  처음 드러남). 셸 스크립트 부분을 보낼 때 맨 위 주석 줄을 빼 ASCII로 만들고 시험에 `is_ascii`를 더했다. 고친 씨앗으로의
  첫 부팅은 병합·배포 뒤 새 VM(`p129-vm2`, 새 Ubuntu 24.04 디스크, 사람 손 없음)으로 다시 봤다 — 만든 지 약 6분 뒤 설치
  상태 `done`(`agent: orbivisor`), 게스트 정보에 `metrics.hotplug`가 왔다.
- **메모리 켜기(실제)**: 게스트에서 udev 규칙(`40-vm-hotadd.rules`)을 `/dev/null`로 가리고 `auto_online_blocks` = offline인
  채(커널·udev가 켜지 않음)로 에이전트를 도구 CD에서 깐 뒤 메모리를 1024→1536 MiB로 늘렸다(virtio-mem 512 MiB). 에이전트가
  `memory16`~`memory19`를 `online_movable`로 켰고(저널 "onlined hot-added memory block memoryN (online_movable)") `free -m`
  합계가 951→1463 MiB가 됐다.
- **끄기(실제)**: 정책을 `auto_online=false`로 바꿔 에이전트를 다시 띄우고 2048 MiB로 늘리자 `memory20`~`memory23`이 꺼진 채
  남았다(합계 그대로).
- **화면(배포 뒤)**: 끄기를 켠 VM은 하드웨어 탭 메모리에 "게스트가 아직 못 받음: 켜진 메모리 1536 MiB/2 GiB", 기본 udev 규칙이
  있는 `p129-vm2`는 1024→1536 MiB 뒤 "게스트가 받음"이 보였다. 만들기 화면은 cloud-init이 켜진 Linux에서 "게스트 에이전트 자동
  설치"가 켜졌고, 화면이 고른 이 기본값이 "고급 설정에서 고친 칸" 칩에 잡혀 키 이름이 그대로 보이던 것을 고쳤다.
- **vCPU 켜기는 실험실에서 보지 못함**: aarch64 virt 머신은 vCPU 핫플러그가 없다(노드 `hotplug.cpu` 거짓). 가짜 sysfs 시험만
  있다. x86 KVM 게스트는 아직이다.
- Windows MSI·`GetActiveProcessorCount`는 CI(`guest-agent-windows`·`package`)로만 확인한다 — 실험실에 Windows 게스트가 없다.

## 보안

- **에이전트 권한**: 에이전트는 게스트 안 root(Windows SYSTEM)다. 새로 쓰는 곳은 `/sys/devices/system/cpu/cpuN/online`·
  `/sys/devices/system/memory/memoryN/state` 두 갈래뿐이고, 경로는 sysfs 디렉터리 이름에서 숫자만 받아 짓는다(`cpu` + u32 —
  `..`·이름 끼워 넣기 없음). 호스트 명령으로 움직이지 않는다 — 호스트가 게스트 안 자원 상태를 바꾸는 새 명령은 없다(새 QGA 명령
  없음, `allow_exec` 그대로). 켜기만 하고 끄지 않는다.
- **게스트 주인이 정함**: `auto_online = false`로 끈다. 기본이 켬인 까닭: 호스트 관리자가 이미 VM에 준 자원을 게스트가 쓰게 하는
  것이라 권한이 넓어지지 않고, 끄면 virtio-mem이 더 꽂지 못하는 등 기능이 깨진다. 사람이 끈 CPU·`maxcpus=`·`nosmt`(보안 완화로
  끈 SMT 형제)는 다시 켜지 않는다 — 에이전트가 뜰 때 꺼진 CPU, 알던 CPU는 건드리지 않는다. 새로 더한 SMT 형제를 `nosmt`
  커널이 거절하면 실패로 적고 다시 하지 않는다.
- **커널 메모리 고갈**: 옮길 수 있는 메모리를 커널 메모리의 3배까지로 묶어(커널 `auto-movable` 기본과 같은 생각) 큰 핫플러그
  뒤 커널 할당이 모자라 게스트가 불안정해지지 않게 한다.
- **알리는 정보**: 지표에 더한 것은 CPU 수와 메모리 블록 바이트뿐이다(게스트 주인이 이미 VM 하드웨어로 아는 것). 호스트는
  게스트 값을 믿지 않는다 — `from_agent`가 숫자가 아니거나 범위 밖이면 0이고, 웹은 판정에만 쓴다. 읽는 권한은 그대로
  `GET /vms/{key}/guest`(`Read(Vm)`) — 새 API 경로·권한 없음.
- **MSI 무결성**: MSI는 CI의 `guest-agent-windows` 작업이 같은 커밋에서 만든 산출물을 받아 넣고, ISO의 `SHA256SUMS`에 들며
  `ORBIVISOR_TOOLS_KEY`가 있으면 `SHA256SUMS.sig`로 서명된다. `install.ps1`은 깔기 전에 MSI 해시를 `SHA256SUMS`와 견준다.
  **한계**: MSI에 Authenticode 서명이 없고, Windows 설치 스크립트는 `SHA256SUMS.sig`를 확인하지 않는다(같은 CD의 해시는 깨짐만
  막는다 — CD는 노드가 달고 게스트는 노드를 믿는다). Windows 정책 기본값(`allow_exec = ["powershell.exe"]`)은 계획 96 그대로다 —
  이 계획으로 Windows에서 Orbivisor 에이전트가 깔리는 VM이 늘므로(`kind: orbivisor`, 또는 virtio-win이 없는 `auto`) 문서에
  그 뜻(PowerShell 명령 전부)을 다시 적는다.
- **만들기 기본값**: 웹에서 cloud-init을 켤 때 자동 설치가 켜지면 첫 부팅에 도구 CD(SATA 자리 하나)가 붙고 vendor-data에 설치
  스크립트가 더해진다(계획 96 길 그대로 — 사용자 user-data는 그대로). 스위치가 보이게 켜져 있고 끌 수 있다. API 기본값은 끔.

## 보안 검토

병합 전에 갈래 차이 전체(에이전트·types·웹·CI·패키징)를 위 보안 항목으로 다시 읽었다.

- 막을 것 없음. 새 API 경로·권한·QGA 명령이 없고 `allow_exec`는 그대로다. 에이전트가 새로 쓰는 파일은 sysfs 두 갈래뿐이고
  경로 숫자는 `u32` 파싱을 거친다.
- 실패한 켜기(예: `nosmt`가 거절한 SMT 형제, 커널이 거절한 블록)는 알던 것으로 넣어 다시 하지 않는다 — 2초마다 같은 쓰기를
  되풀이하거나 로그를 채우지 않는다.
- 에이전트를 다시 띄우면 그때 꺼진 메모리 블록을 켠다(사람이 `offline`으로 내린 블록이면 되살아남). 사람이 메모리를 내려 두는
  게스트는 `auto_online = false`를 쓴다 — 문서(guest-tools)에 적었다.
- vendor-data 고침은 우리 셸 스크립트 부분만 ASCII로 만든다. 사용자 vendor-data는 그대로 한 부분으로 넣으므로 사용자 내용의
  비 ASCII는 사용자 책임으로 남는다(바꾸지 않음).
- 지표 `hotplug`는 수만 담고 호스트는 범위 밖을 0으로 읽는다. 웹은 판정 글자에만 쓴다.
