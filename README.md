# Orbivisor

Rust로 작성하는 온프레미스 가상화·클라우드 플랫폼 (Proxmox VE / VMware vSphere 대안).

- 아키텍처: 대칭형 노드 + 내장 Raft, QEMU/KVM을 QMP로 직접 제어
- 라이선스: Apache-2.0
- 상태: 계획 1~122 완료. 진행 내역과 설계·계획 문서는 [docs/index.md](docs/index.md)

## 주요 기능

| 영역 | 기능 |
|---|---|
| 가상 머신 | 스냅샷·복제·예약 스냅샷, 설치 ISO와 cloud-init, 템플릿·링크드 클론·이미지 라이브러리, vTPM·Secure Boot·게스트 에이전트, 게스트 CPU 모델·플래그 숨기기, NUMA·전용 CPU 고정·hugepages, 무중단 유형 변경(CPU·메모리·디스크·NIC), 라이브 마이그레이션(로컬 디스크 포함) |
| 스토리지 | 디렉터리, NFS, LVM-thin, ZFS, Ceph RBD(자동 구성 포함), 공유 LVM(iSCSI) |
| 네트워크 | 브리지·VLAN, VXLAN 오버레이, VM 방화벽(보안 그룹), SDN(OVN 자동 설치, 논리 스위치·서브넷·IPAM·DHCP, 외부 네트워크·분산 라우터·게이트웨이 HA·SNAT·유동 IP·IPv6 RA/DHCPv6·SDN 보안 그룹, 부하 분산·NIC QoS·세로 층 토폴로지·단순 → SDN 옮기기·OVN 접근 잠금·SDN 경보) |
| 고가용성 | HA VM과 watchdog·전원 강제 차단, 위트니스 노드, 배치 규칙·HA 정책, 상태 검사, 최적 배치, 로컬 디스크 복제 HA |
| 클러스터 | 제어부 가용성, 헬스 체크·내장 VIP, 수백 노드 규모, 다중 링크, 노드 유지보수, 클러스터 CPU 기준(EVC), 지표 기록·대시보드·알림·Prometheus |
| 백업·DR | 전체·증분 백업, 백업 작업, 백업 저장소(중복 제거·암호화·S3·검증·라이브 복원·읽기 전용 DR 붙이기), 파일 단위 복원(도우미 VM으로 찾아보기·zip·tar.gz·게스트로 되돌려 쓰기), 원격 클러스터·원격 복제, VMware 가져오기와 vCenter 일괄 이전(CBT 따뜻한 이전·전환·자동 되돌림)·OVA 내보내기 |
| 웹 UI | 묶음 9개+관리의 2단 사이드바(좁은 화면은 아이콘 레일, 휴대폰은 서랍), ⌘K 명령 팔레트(이름·IP·동작), 저장 보기·일괄 동작 목록, 작업·알림 센터, 단축키, 휴대폰 당직 보기, 2.5D 클러스터 지도(zone·rack 판, 부하 색, 라이브 마이그레이션 화살표, VM 끌어 옮기기), 끌어 놓기 VM 빌더(서버 미리 확인, JSON·CLI 미리 보기) |
| 접근과 보안 | VM·네트워크·풀 폴더와 아래로 내려가는 권한(사용자 정의 역할·그룹·범위 토큰), 폴더 할당량, 2단계 인증(TOTP·패스키), LDAP·OIDC, 감사 로그 |
| 배포 | Debian 패키지와 설치 ISO, 업데이트 채널, 구독과 텔레메트리 |

## 빠른 시작 (macOS, Apple Silicon)

```bash
brew install qemu
mkdir -p /tmp/opl
cat > /tmp/opl/node1.toml <<'TOML'
name = "node1"
address = "127.0.0.1"
data_dir = "/tmp/opl/node1"
run_dir = "/tmp/opl/run1"
TOML
cargo run -p orbivisord -- --config /tmp/opl/node1.toml &
cargo run -p orbivisorctl -- cluster init --name dev --socket /tmp/opl/run1/orbivisord.sock
# 출력된 admin 비밀번호와 CA 지문으로 로그인한다(API·웹: https://127.0.0.1:8006).
cargo run -p orbivisorctl -- login --server https://127.0.0.1:8006 --ca-fingerprint sha256:...
```

풀·볼륨·VM 만들기, 여러 노드 클러스터, Linux(KVM) 노드와 설치 ISO는 [시작하기](docs/guide/getting-started.md)에 있다.

## 사용 안내

| 문서 | 내용 |
|---|---|
| [시작하기](docs/guide/getting-started.md) | macOS·Linux에서 실행, 설치 ISO와 패키지, 업데이트, 이름 바꾸기 |
| [가상 머신](docs/guide/vms.md) | 설치 매체·cloud-init, 템플릿·링크드 클론, 이미지, vTPM·Secure Boot, 게스트 에이전트, 무중단 유형 변경, CPU 모델과 플래그, NUMA·전용 CPU·hugepages, 라이브 마이그레이션, 만들기 전 미리 확인 |
| [컨테이너](docs/guide/containers.md) | 노드의 커널을 함께 쓰는 가벼운 리눅스 서버: 노드 준비, 만들기, VM과 다른 점, 격리와 남는 위험 |
| [게스트 도구](docs/guide/guest-tools.md) | VM을 만들 때 게스트 에이전트 자동 설치(운영체제별·망 끊김), Orbivisor 게스트 에이전트(게스트 안 지표·얼리기 훅·정책) |
| [스토리지](docs/guide/storage.md) | NFS, LVM-thin, ZFS, Ceph 자동 구성과 RBD, 공유 LVM(iSCSI) |
| [디스크 암호화](docs/guide/encryption.md) | 키 공급자(내장·KMIP), 암호화 VM·볼륨, 복구 키, 키 바꾸기 |
| [네트워크](docs/guide/network.md) | VXLAN 네트워크, VM 방화벽, SDN(OVN) — 라우터·유동 IP·게이트웨이 HA, 부하 분산·QoS·옮기기·OVN 잠금 |
| [고가용성(HA)](docs/guide/ha.md) | HA VM과 강제 차단, 위트니스, 배치 규칙, 상태 검사, 최적 배치, 로컬 디스크 복제 |
| [무중단 이중화(FT)](docs/guide/ft.md) | 같은 VM을 두 노드에서 함께 돌려 재부팅 없이 이어 가기(미검증 시험 기능): 켜기, 상태의 뜻, 안 되는 것, 보안에서 남는 것 |
| [용량 계획](docs/guide/capacity.md) | 용량 예측(언제 가득 차나), HA 대비(N+1, 노드가 죽으면), 시뮬레이션(노드·VM 더하기, 비우기, 장애) |
| [클러스터 운영](docs/guide/cluster.md) | 제어부 가용성, 앞단 프록시·VIP, 대규모 클러스터, 다중 링크, 노드 유지보수, 클러스터 CPU 기준, 호스트 준비(예약·전용 CPU와 hugepages), 지표 기록·대시보드, 알림(메일·webhook, 여러 조건 규칙), Prometheus |
| [로그와 원인 찾기](docs/guide/logs.md) | 노드 로그(journald)·VM 로그(QEMU·직렬 콘솔) 화면, 장애 원인 찾기(증상별 점검·앞뒤 15분 시간표), AI 요약 |
| [하드웨어 감시](docs/guide/hardware.md) | PSU·팬·온도·메모리 ECC·디스크 SMART·RAID·BMC(Redfish·IPMI) 읽기, 하드웨어 경보, 꺼진 노드의 전원 확인 |
| [AI 운영 도우미](docs/guide/assistant.md) | 사람 말로 묻고 근거로 답 받기(`orbivisorctl ask`·웹 서랍), 서버 미리 보기 계획 카드와 사람 승인, 밖으로 나가는 자료·가리기·예산 |
| [백업·복제·가져오기](docs/guide/backup.md) | 백업과 복원, 백업 저장소(중복 제거·암호화·S3·검증·라이브 복원), 파일 단위 복원, 원격 클러스터, 원격 복제(DR), VMware 가져오기 |
| [여러 클러스터(fleet)](docs/guide/fleet.md) | 허브 한 화면·신선함, 모든 클러스터 찾기, 원격 화면 들어가기, 클러스터 사이 라이브·꺼서 옮기기, `in_doubt` 풀기, 토큰 구성·앞단 프록시 |
| [웹 화면 둘러보기](docs/guide/web-ui.md) | 2단 사이드바 메뉴, 명령 팔레트, 목록·일괄 동작, 알림 센터, 단축키, 휴대폰 보기, 클러스터 지도, VM 빌더 |
| [용어집](docs/guide/glossary.md) | 표준 용어(한 개념 한 낱말)와 화면 낱말(다이어그램·구성도·인프라 맵, 할당·사용, 원본·전환 …)의 한국어·영어 |
| [접근과 보안](docs/guide/access.md) | 웹 UI, 로그인과 세션, LDAP, SSO(OIDC), 감사 로그 |
| [폴더와 권한](docs/guide/folders.md) | 폴더·공간(팀에 VM·네트워크·스토리지를 묶고 권한 한 번), 권한·역할·그룹·위임, 토큰 범위, 할당량, 2단계 인증 |
| [선언형 운영](docs/guide/declarative.md) | YAML 매니페스트 apply·diff·plan·export, 적용 묶음·가지치기, 설정 기록과 되돌리기, 드리프트, Terraform/OpenTofu 공급자 |
| [라이선스와 텔레메트리](docs/guide/subscription.md) | 라이선스 키(노드·코어, 구독형·영구형) 발급·적용과 텔레메트리 |
| [개발](docs/guide/development.md) | 빌드와 시험 명령 |
| [신뢰성](docs/reliability.md) | 장애 주입·장시간 측정·롤링 업그레이드·간헐 실패를 어떻게 재는지와 최근 숫자, 알려진 한계 |
| [아키텍처](docs/architecture.md) | 구성 요소, Raft 투표·리더 역할, 노드 간 통신, 웹·API, reconciler, 지표 수집, 보안, 규모 |
| [설계와 계획](docs/index.md) | 하위 프로젝트 설계와 계획 1~122, 진행 내역 |
