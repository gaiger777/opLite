# 용어집

웹 화면·문서·CLI가 같은 낱말을 쓰도록 정한 용어(계획 80 설계 §2). 영어는 영어 화면의 낱말이다. 화면 문구(`web/src/**/i18n/*.json`)를
고칠 때 이 표를 따른다.

## 표준 용어

한 개념은 한 낱말로 부른다(계획 136). 메뉴·화면 제목에 이미 있는 이름이 이기고, 없으면 업계에서 흔한 한국어를 쓴다. 화면 문구
(`web/src/**/i18n/ko.json`)·안내서·CLI 도움말이 같은 말을 쓰고, 시험 `i18n.test.ts`가 왼쪽 "쓰지 않는 말"이 ko 문구에 없는지 본다.
명령 팔레트(⌘K)의 `…Keywords`에는 옛 낱말을 남겨 옛 이름으로도 찾는다. API·JSON 필드, 코드 이름, i18n 키, URL은 바꾸지 않았다.

| 개념 | 표준 용어 | English | 쓰지 않는 말 |
|---|---|---|---|
| 노드 부하를 보고 VM 옮기기를 추천하거나 스스로 옮기는 기능(VMware DRS) | 최적 배치 | Optimal placement | 균형 조정기, 균형 조정, 자동 부하 균형, 자동 균형, balancer |
| VM 하나를 최적 배치 대상에서 빼는 설정(`placement.pinned`) | 최적 배치에서 제외 | Excluded from optimal placement | 균형 조정기가 옮기지 않음, 자동 옮기기 제외, Balancer pin |
| 켠 채로 다른 노드로 옮기기 | 라이브 마이그레이션(VM 동작 이름은 "마이그레이션") | Live migration | 라이브 이주, 이주 |
| 노드에 새 VM을 놓지 않는 정비 상태 | 유지보수 | Maintenance | 유지 보수 |
| VM 디스크를 두는 곳 | 스토리지 풀 | Storage pool | 저장소 풀(백업을 두는 "백업 저장소"는 다른 개념) |
| VM의 가상 네트워크 장치 | NIC | NIC | 네트워크 카드, (VM의) 네트워크 인터페이스·인터페이스 — 노드의 물리 인터페이스와 라우터 인터페이스는 그대로 "인터페이스" |
| 누가 무엇을 했는지 남는 기록 | 감사 로그 | Audit log | 감사 기록 |
| 표만 던지는 노드 | 위트니스(노드) | Witness | 증인 노드 |
| 죽은 노드가 같은 VM을 돌리지 못하게 끊기(fencing) | 강제 차단. 설명 첫머리는 "장애 노드 강제 차단(펜싱)" | Fencing | 펜싱(단독) |
| 조건이 맞으면 울리는 알림 | 경보 | Alert | 알람 |
| 쓸 수 있는 양의 상한 | 할당량 | Quota | 쿼터 |
| Orbivisor가 VM의 전원을 껐다 켜기(VM 동작 "재시작", 또는 정지 뒤 시작) | 재시작. 문장에서는 "다음 재시작(전원 껐다 켜기) 때 적용", 짧은 칩은 "재시작 뒤 적용" | Power cycle (Reboot, or Stop and Start) | VM을 다시 시작, 다시 켜기, (켜진 VM에) 다음 시작부터 |
| 게스트 OS 안에서 다시 부팅 | 게스트 안 재부팅(보류된 변경이 적용되지 않음) | Reboot inside the guest | — |
| 서비스·데몬(orbivisord·Ceph 데몬) 다시 띄우기 | 재시작 | Restart | 다시 시작 |
| 노드 OS 다시 부팅 | 재부팅 | Reboot | (노드) 재시작 |

**일부러 두 말을 쓰는 곳.** 폴더·디스크를 옮기는 것은 "이동"이고 VM을 다른 노드로 옮기는 동작 이름은 "마이그레이션"이다.
"이전·가져오기"는 다른 제품의 VM을 들여오는 것이다. 버튼은 "시작·정지·재시작"이고, 전원 상태를 말할 때는 "켜짐·꺼짐"도 쓴다.
"노드 비우기"(VM을 다른 노드로 마이그레이션하고 유지보수를 켬)와 "유지보수"(새 VM만 막음)는 다른 동작이다.

## 화면 문구의 말

버튼·메뉴·열 이름·안내 문장은 풀어 쓴 말 대신 관리 콘솔에서 쓰는 용어로 쓴다(2026-12-28 사용자). 버튼·메뉴는 짧은 명사형("수정",
"경보 규칙 생성"), 문장은 "~합니다"체, CLI 도움말은 "~한다"체다. 시험 `i18n.test.ts`가 대표 낱말이 ko 문구에 없는지 본다.

| 쓰지 않는 말 | 쓰는 말 |
|---|---|
| 고치기·고치다 | 수정 (장애·문제를 고치는 것은 "해결"·"복구") |
| 만들기·만들다 | 생성 |
| 더하기·더하다 | 추가 |
| 지우기·지우다·지움 | 삭제 (칸을 비우는 것은 "지우기" 대신 "초기화"·"비우기") |
| 빼기·빼다·뺌 | 제거 (대상에서 빼는 것은 "제외") |
| 넣기·넣다 | 추가·등록·포함, 값을 넣는 것은 "입력" |
| 바꾸기·바꾸다·바꿈·바뀜 | 변경 (A로 바꾸는 것은 "전환"·"변환", 물건을 새것으로는 "교체") |
| 옮기기·옮기다 | 이동 (VM을 다른 노드로는 "마이그레이션") |
| 붙이기·붙이다 / 떼기·떼다 | 연결 / 분리 (텍스트는 "붙여넣기") |
| 고르기·고르다 | 선택 |
| 쓰세요·적으세요·넣으세요(입력) | 입력하세요 |
| 쓰다·씀·쓰는·쓸 수(사용) | 사용 |
| 올리기 / 내려받기·받기(파일) | 업로드 / 다운로드 |
| 찾기 | 검색 |
| 거르기 | 필터 |
| 멈추기·멈춤·멈추다 | 중지 (VM은 "정지", 잠깐은 "일시 중지") |
| 돌리기·돌다·도는·돎 | 실행 (실행 중, 동작 중) |
| 끝·끝남·끝나다 / 끝내기 | 완료·종료·만료 (문맥대로) |
| 켜기·끄기(기능·설정) | 활성화·비활성화 (상태는 "사용"·"사용 안 함"도 됨) |
| 켜기·끄기(VM·노드·전원) | 시작·정지, 전원 켜기·전원 끄기. 상태 "켜짐·꺼짐"은 전원에 그대로 |
| 껐다 켜기 | 재시작 |
| 잠그기·풀기 | 잠금·잠금 해제, 그 밖의 풀기는 "해제" |
| 되돌리기 | 복원·롤백·실행 취소 (문맥대로) |
| 다시 하기·다시 해 보기 | 재시도·다시 시도 |
| 나누기·나눔 | 분산·분할 |
| 묻기·물어보다 | 질문·확인·문의 |
| 견주다 | 비교 |
| 셈·세다 | 계산·집계 |
| 보임·보이다 | 표시 |
| 줌·받음 | 할당·수신·제공 (문맥대로) |
| 막기·막다·막힘 | 차단·차단됨·불가 |
| 까닭 | 원인·사유 |
| 건강 / 건강 검사 | 상태 / 상태 검사 |
| 살아 있음 / 죽음 / 검사 없음 / 닿지 않음 (LB 대상·노드) | 정상 / 비정상 / 검사 안 함 / 연결 불가 |
| 닿다·닿지 않다 | 연결·연결할 수 없음·응답 없음 |
| 바깥·밖 | 외부 |
| 안(안쪽) | 내부 |
| 옛·옛것 | 이전·기존 |
| 새(새 연결 수) | 신규 연결. "새 VM"처럼 자연스러운 "새 X"는 그대로 |
| 저절로·스스로 | 자동으로 |
| 통째로 | 전체 |
| 조각 | 청크 |
| 자리(여유) | 여유 공간·슬롯·용량 |
| 뒷정리 | 정리 |
| 꾸러미 | 패키지·번들 |
| 둘·셋·여럿 | 2개·3개·여러 개 |
| 부하 분산기 / 부하 분산 | 로드 밸런서 / 로드 밸런싱 |
| 모자람·모자라다 | 부족 |
| 넘음·넘침 | 초과 |
| 남음 | 남은·잔여 |
| 기다림·기다리다 | 대기 |
| 어림 | 추정 |
| 손으로 | 수동으로 |
| 칸 | 필드·항목·열 |
| 이름 붙이기 | 이름 지정 |
| 물려받음 | 상속됨 |
| 울리다(경보) | 발생 |
| 망 | 네트워크 |
| 알림 받을 곳 | 알림 수신처 |
| 시험(기능 이름) | 테스트(연결 테스트·복구 테스트·테스트 장애 조치) |
| 자원 / 자료 | 리소스 / 데이터 |
| 쿼럼 | 정족수 |
| (배치 규칙) 반드시·되도록 | 필수·권장 |
| 쿠버네티스·리눅스 | Kubernetes·Linux |
| 얼리기 | 동결 |
| 새로 고침 / 미리보기 / 아니오 | 새로고침 / 미리 보기 / 아니요 |

## 화면 요소

"그림"은 화면 요소를 가리키는 말로 쓰지 않는다(시험 `i18n.test.ts`가 ko 문구를 검사한다). "지도"는 지리 지도로 읽혀 "맵"으로 바꿨다.
명령 팔레트(⌘K)는 옛 낱말 — 그림·지도·토폴로지 그림·VMware 이전·가져오기(OVA·ESXi)·작업 기록 — 로도 새 화면을 찾는다.

| 한국어 | English | 뜻·쓰는 곳 | 예전 낱말 |
|---|---|---|---|
| 다이어그램 | Diagram | 관계를 선·상자로 보는 보기. 보기 전환은 "다이어그램 \| 목록" | 그림 |
| 네트워크 구성도 | Network diagram | 네트워크 토폴로지 화면(인프라 › 네트워크의 화면 안 탭) | 토폴로지 그림 |
| 인프라 맵 | Infrastructure map | 노드·랙·VM의 2.5D 보기(대시보드 노드별 현황의 맵 보기, 크게 보기는 홈의 넓은 서랍 `/?map=1`) | 인프라 지도, 클러스터 지도 |
| 시각화 | Visualize | 맵·다이어그램 묶음 이름 | — |
| 예시 다이어그램 | Example diagram | 도움말(ⓘ) 패널의 설명 그림 | 도움말 그림 |
| VM 구성도 | VM diagram | VM 만들기 화면에서 부품이 붙는 VM 틀 | VM 그림 |

## 메뉴

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| 관리 | Administration | 사이드바 아래 고정 영역(설정·사용자·권한·감사 로그·구독) |
| 경보 / 작업 | Alerts / Tasks | 개요 묶음의 항목 |
| 가용성·배치 | Availability & placement | HA 그룹·검사·배치 규칙·최적 배치 |
| 복제·재해 복구 | Replication & DR | 원격 복제·DR 계획 |
| 이전·가져오기 | Migrate & import | 다른 곳의 VM을 이 클러스터로(VMware는 원본 선택지 하나) |
| 화면 안 탭 | Page tabs | 메뉴 항목 하나에 화면이 여럿일 때 목록 위의 탭 |
| 폴더 | Folders | 개요 묶음의 항목(`/inventory`) — 모든 종류의 폴더 트리·내용·권한 한 화면 |

## 폴더와 권한

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| 폴더 | Folder | 자원을 묶는 곳. 종류 폴더와 공간 |
| 공간 | Workspace | VM·네트워크·스토리지를 함께 담는 폴더(팀·프로젝트) |
| VM 폴더 · 네트워크 폴더 · 스토리지 폴더 | VM / Network / Storage folder | 한 종류만 담는 폴더 |
| 리소스 추가 | Add resources | 다른 곳의 자원을 이 폴더로 옮기기 |
| 이동 | Move | 폴더 바꾸기(권한·할당량이 따라 바뀐다) |
| 권한 부여 | Grant access | 주체 · 역할 · 범위로 grant 만들기 |
| 여기서 부여한 권한 / 상속된 권한 | Granted here / Inherited | grant 대상이 이 폴더 / 조상 |
| 이 폴더와 하위 / 이 폴더만 | This folder and below / This folder only | propagate 참 / 거짓 |
| 전역 역할 | Global role | 사용자의 `role`(루트에 건 암묵 grant) |
| 사용자로 확인 | Check access as… | 한 사용자의 유효 권한과 근거 |
| 공간 운영자 / 공간 관리자 | Workspace operator / admin | 추천 사용자 정의 역할 `space-operator` / `space-admin` |
| 공간으로 전환 | Convert to workspace | 종류 폴더 → 공간 |

## 자원과 사용량

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| 할당 | Allocated | VM 설정값(vCPU·메모리·디스크 크기). 설정을 바꾸기 전에는 **고정** |
| 사용 | Used / Usage | 지금 실제로 쓰는 양. 5초마다 **변함** |
| 용량 | Capacity | 노드·풀이 가진 전체(코어·GiB·TiB) |
| 오버커밋 | Overcommit (×) | 할당 ÷ 물리 용량. 한도가 없으면 vCPU 4× 넘으면 주의(옛 선) |
| 할당 배율 | Allocation ratio | 오버커밋 한도(계획 86): 물리 하나에 얼마까지 내주나 — CPU ×1.0~×16.0, 메모리 ×0.5~×1.5. 클러스터 값 + 노드별 덮어쓰기(노드 배율) |
| 할당 가능 | Allocatable | 물리 × 할당 배율. 한도가 있으면 홈의 "할당 n / m"의 m |
| 할당(한도 줄) | Allocated | 한도가 있으면 켜기로 된 VM의 몫 ÷ 할당 가능. 꺼진 VM까지는 "만든 VM 전체" |
| 메모리 위험 확인 | Memory risk acknowledgement | 메모리 배율 ×1.0 초과에 필요한 명시 확인(누가·언제·몇 %) |
| 비상 천장 | Failover ceiling | HA 복구가 쓰는 넓은 한도: CPU ×16.0, 메모리 max(설정, ×1.0) |
| 초과 | Over | 켜기로 된 VM이 할당 가능을 넘은 노드(비율을 낮춘 뒤·HA 비상 뒤) — 새 켜기만 막힘 |
| 실시간 | Live | 5초 지표, 오른쪽 위 점 |
| 노드별 현황 | Nodes overview | 대시보드 노드 카드 묶음 |
| VM별 사용량 | VM usage | 대시보드 상위 N 표 |
| 사용량 | Usage | 기간별 계량 합 화면(`/usage`, 가상 머신 묶음)과 VM 모니터 › 사용량 보기(계획 87) — [사용량](usage.md) |
| 계량 | Metering | 할당 구간과 사용 카운터를 원장(곁 장부)에 쌓는 일. VM을 지워도 남음 |
| 할당 구간 | Allocation segment | 같은 청구 모양(전원·vCPU·메모리·붙은 볼륨·폴더)이 이어진 동안. 바뀔 때마다 새 구간 — 누가·무엇으로 바꿨나와 함께 |
| 실효 / 보류 | Effective / Pending | 지금 QEMU가 가진 값 / 설정만 바뀌어 다음 재시작 때 될 값(◇ "다음 재시작 때"). 장부는 실효로 셈 |
| 기준 실행 / 할당 | Basis running / allocated | vCPU·메모리를 돌던 동안만 셈 / 있는 동안 셈. 디스크는 늘 붙어 있던 동안 |
| vCPU·시간, GiB·시간 | vCPU-hours, GiB-hours | 값 × 시간의 합. GiB = 1024 MiB, 반올림은 마지막 한 번 |
| 측정률 | Coverage | 측정이 덮은 시간 ÷ 돌던 시간. 99 % 아래면 ⚠ |
| 품질 | Quality | 칸마다의 표시(`partial`·`counter_reset`·`estimated`·`late`·`clock_skew`·`no_tap`·`no_blockstats`·`before_start`) |
| 확정 | Final | 기간 끝 + 7일이 지났고 모든 시간이 닫힘 — 숫자가 더 바뀌지 않음. 반대는 "지금 시간 포함 — 확정 아님" |
| 연결되지 않은 볼륨 | Unattached volumes | 어느 VM에도 붙지 않은 동안의 볼륨 GiB·시간(사용량 화면의 탭) |
| 유지보수 | Maintenance | 노드 비운 상태 |

## 쿠버네티스

계획 88 — [쿠버네티스](kubernetes.md). 화면 문구는 `web/src/kubernetes/i18n`.

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| k8s 클러스터 | k8s cluster | Orbivisor VM 위의 쿠버네티스 클러스터. Orbivisor에는 따로 된 리소스가 없고 레이블 `k8s.orbivisor.io/cluster`와 폴더 `/k8s/<클러스터>`로 묶음 |
| 관리 클러스터 / 작업 클러스터 | Management / workload cluster | Cluster API가 도는 클러스터(kind·k3s…) / Orbivisor VM으로 만든 클러스터 |
| 컨트롤 플레인 / 워커 노드 | Control plane / Workers | 노드 VM의 역할(레이블 `k8s.orbivisor.io/role`) |
| 영구 볼륨(PV) | Persistent volume (PV) | CSI 드라이버가 만든 Orbivisor 볼륨(레이블 `csi.orbivisor.io/pvc`) |
| 서비스 로드 밸런서 | Service load balancer | CCM이 `type: LoadBalancer` 서비스마다 만든 Orbivisor LB |
| 쿠버네티스가 관리 | Managed by Kubernetes | 클러스터 레이블이 붙은 VM·볼륨·LB의 칩. 여기서 지우지 말고 쿠버네티스에서 |
| 자격 꾸러미 | Credentials bundle | `orbivisorctl k8s credentials create`가 만드는 폴더·사용자 셋·grant·울타리 토큰과 Secret YAML |
| 범위 제한 | Fence | 토큰 범위의 레이블(`scope.fence`): 그 레이블이 있는 객체만 바꾸고, 만드는 것에 그 레이블을 붙임. 어기면 403 `fence_violation` |
| 디스크 붙이기·떼기 | Attach / detach disk | 실행 중 VM에 볼륨을 virtio-scsi LUN(또는 virtio-blk)으로. 권한 `vm.disk` |
| 볼륨 스냅샷 | Volume snapshot | VM이 아닌 볼륨 하나의 스냅샷(`/volume-snapshots`) — CSI `VolumeSnapshot` |

## 화면 꾸미기와 설정

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| 편집(대시보드) | Edit | 대시보드에서 바로 위젯 켜기·끄기·순서·열 바꾸기(옛 "화면 구성") |
| 위젯 | Widget | 대시보드 카드 하나 |
| 프리셋 | Preset | 위젯 묶음(운영자·용량 계획·최소) |
| 보기 저장 | Save view | 목록 거르기·열을 이름 붙여 저장 |
| 초기 설정 도우미 | Setup guide | 설정 화면 위 진행 카드 |
| 기본값 / 권장 | Default / Recommended | 설정 값 옆 배지 |
| 저장 표시줄 | Save bar | 바뀐 설정을 한꺼번에 저장하는 아래 막대 |
| 알림 수신처 | Notification targets | 경보 알림을 보낼 메일·웹훅·Slack 등(설정 › 알림 받을 곳, 경보 규칙의 "알림" 구획). 한 낱말로 쓴다 — 예전 "알림 대상"(계획 85) |

## 이전·가져오기

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| 원본 | Source | 이전해 올 곳(VMware·OVA·디스크 이미지·다른 클러스터) |
| 원본 연결 | Source connection | 저장한 vCenter·ESXi·원격 주소와 자격 증명 |
| 대상 매핑 | Mapping | 원본 네트워크·데이터스토어 → 이쪽 네트워크·풀 |
| 웜 복사 | Warm migration | VM을 켠 채 디스크를 미리 복사 |
| 콜드 가져오기 | Cold import | VM을 끄고 복사 |
| 전환 | Cutover | 마지막 동기화 후 이쪽에서 켜기 |
| 되돌리기 | Roll back | 전환 뒤 원본으로 돌아가기 |
| 내보내기 | Export | 이 클러스터의 VM을 OVA·OVF·VMDK로 |

## 규칙과 하드웨어

계획 82. 경보 규칙·HA 검사 편집기와 하드웨어 탭의 낱말.

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| 조건 | Condition | 카드 하나 — 지표 비교나 상태 하나 |
| 그룹 | Group | 조건을 "그리고"(모두 맞으면)나 "또는"(하나라도 맞으면)로 묶은 상자 |
| 아님 | Not | 안의 조건이 맞지 않을 때 참. 빨간 칩 |
| 지속 시간 | Duration (for) | 조건이 이만큼 이어서 참이어야 함("5분 동안") |
| 조회 기간 | Within | 이벤트가 이 기간 안에 있었음("지난 10분 안에") |
| 식 | Expression | CLI `--when`과 같은 한 줄 글(`node.cpu > 90 for 5m and …`) |
| 문장으로 | In words | 규칙을 사람 말로 푼 미리 보기 |
| 지금 평가 | Evaluate now | 저장하지 않고 지금 값으로 참·거짓·모름 보기 |
| 알 수 없음 | Unknown | 값을 몰라 참도 거짓도 아님. 거짓으로 세지 않는다 |
| 호스트 노드 | Host node | VM 규칙에서 그 VM이 도는 노드 |
| 관찰 모드 | Observe mode | HA 검사가 대응하지 않고 "했을 일"만 기록 |
| 예상 대응 | Would have acted | 관찰 모드에서 대응했을 횟수(지난 7일) |
| 직접 증거 | Direct evidence | 링크·핑·풀·클러스터 링크 실패나 전원 꺼짐 — 위험 대응에 필요 |
| 부품 | Part (component) | 하드웨어 탭의 PSU·팬·온도 센서·DIMM·디스크 하나 |
| 정상 / 주의 / 위험 | OK / Warning / Critical | 부품 건강 단계 |
| 활성 노드 / 대기 노드 | Active / Standby node | 무중단 이중화(FT)에서 VM을 실행하는 노드와 이어받을 노드(0.1.62 전에는 Primary/Secondary) |
| 이중화 상실 | Redundancy lost | PSU가 하나만 남음 |
| 소스 | Sources | hwmon·EDAC·SMART·mdraid·IPMI·BMC Redfish |
| 무시됨 | Ignored | 무시 목록의 부품(정상으로 셈, 경보 없음) |

## 흐름과 보안 그룹 제안

계획 89. 방화벽 탭(보안 그룹·흐름·제안)·VM 모니터 › 흐름의 낱말([흐름 관측과 보안 그룹 제안](flows.md)).

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| 흐름 | Flow | VM NIC의 새 연결 기록(방향·상대·프로토콜·포트·판정·규칙). 바이트·지속 시간은 없음 |
| 관측 | Watch (flow watch) | 어느 NIC의 새 연결을 언제까지 기록하나(`FlowWatch`). 기본 꺼짐 |
| 허용 / 차단됨 / 차단 예상 / 관측 | Allowed / Denied / Would deny / Observed | 흐름의 판정. 막힐 뻔함은 기록만 그룹이 통과시킨 것, 관측은 그룹 없는 NIC |
| 기록 전용 | Audit | 그룹 모드: 막을 것을 기록하고 통과(`mode: audit`). 반대는 집행 |
| 집행 | Enforce | 그룹 모드: 규칙대로 막음(기본). 제안의 마지막 단계 |
| 원격 그룹 | Remote group | 규칙의 원격을 CIDR 대신 다른 그룹(그 그룹을 건 SDN NIC 주소)으로 |
| 적중 수 | Hits | 규칙마다 허용·막음·막힐 뻔함 수(관측된 NIC에서만) |
| 제안 | Suggestion | 흐름에서 셈한 묶음·규칙·고치기(`FlowSuggestion`) |
| 그룹 | Group (tier) | 제안이 같은 그룹을 줄 VM 모임(레이블·폴더·행동 닮음) |
| 신뢰도 | Confidence | 규칙 하나를 믿을 만한 정도(높음·보통·낮음 — 본 날 수·연결 수) |
| 근거 | Evidence | 규칙을 만든 흐름 줄(20줄까지) |
| 돌려 보기 | Simulate | 바뀐 규칙을 기록된 흐름에 맞춰 막힐 흐름·풀릴 흐름을 셈(아무것도 바꾸지 않음) |
| 지켜보기 | Monitoring | 적용 뒤 그 VM의 막힘만 관측하는 기간(기본 14일) |
| 일부 누락 | Sampled | 상한에 걸려 기록하지 못한 연결이 섞인 칸(≈) |
| 묶인 상대 | Folded | 상대가 많아 /24·/64로 접은 칸(/) |

## SDN 자동 관리

계획 92. SDN 켜기 작성기·SDN 상태의 자동 관리 구획·처음 설정 도우미 SDN 줄의 낱말([SDN 자동 관리](network.md#자동-관리-계획-92)).

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| SDN 활성화 | Turn on SDN | SDN이 없는 클러스터에 SDN을 켬(`sdn enable`, `PUT /sdn/auto`). 새 클러스터는 `cluster init`이 켬 |
| 자동 관리 | Automatic management | 리더가 첫 중앙·chassis·중앙 늘리기·꺼진 중앙 바꾸기를 손 명령 없이 함(`SdnSpec.auto`). 반대는 직접 고르기(손 관리) |
| Orbivisor가 관리 / 직접 선택 | Orbivisor manages it / Choose manually | SDN 켜기 작성기의 관리 방식 두 카드 |
| 목표 중앙 노드 수 | Target central nodes | 자동 관리가 맞추는 중앙 수(1·3·5, 기본 3). 홀수로만 늘리고 줄이지 않음 |
| 연결 프로그램(chassis) | Connector (chassis) | VM을 SDN에 잇는 노드의 ovn-controller·OVS. 화면 문구는 "연결 프로그램", 표·CLI는 chassis |
| 제외할 노드 | Nodes left out | 자동으로 chassis를 깔지 않거나(`no_chassis`) 중앙에 넣지 않을(`no_central`) 노드. 손으로는 할 수 있음 |
| 물러서기 | Back-off | 실패한 자동 일을 다시 하기까지 늘어나는 간격(2분·10분·30분·1시간, 그 뒤 6시간마다) |
| 멈춤 | Stopped (blocked) | 영구 오류로 자동 일을 다시 하지 않는 상태. 노드가 바뀌거나 "지금 다시"까지 |
| 지금 재시도 | Retry now | 물러서기·멈춤을 지우고 그 노드의 일을 곧바로 다시(손 명령과 같음) |
| 대기 사유 | Waiting | 자동 관리자가 지금 하지 못하는 까닭(정족수 없음·후보 없음·꺼진 첫 노드 등 — 서버 글 그대로) |
| 꺼진 중앙 바꾸기 | Replace an offline central node | `replace_after_secs`(기본 30분) 넘게 꺼진 중앙을 새 중앙을 더한 뒤 내쫓음 |

## AI 도우미

계획 84. 도우미 서랍·계획 카드·설정 › AI 도우미의 낱말.

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| AI 도우미 | AI assistant | 사람 말로 묻고 근거로 답을 받는 서랍(`⌘J`). 바꾸기는 제안만 한다 |
| AI에 질문 | Ask AI | 팔레트·상세 화면에서 그 객체를 맥락으로 도우미를 여는 항목 |
| 맥락 | Context | 질문이 가리키는 "지금 보는 객체"(VM·노드·경보) |
| 근거 | Evidence | 도우미가 읽은 자료 하나(`e3`). 답의 칩을 누르면 그 화면으로 |
| 근거 없음 | No evidence | 근거를 하나도 인용하지 않은 답에 붙는 띠 |
| 제안 / 계획 카드 | Proposal / plan card | 도우미가 낸 바꾸기 — 서버가 계산한 미리 보기를 보이는 카드 |
| 미리 보기 | Preview | 적용하면 무엇이 바뀌는지 서버가 지금 상태로 계산한 것(dry run) |
| 승인 / 거절 | Approve / Reject | 사람이 카드를 보고 적용하게 함 / 버림. 대화의 주인만 |
| 바뀜 | Changed (stale) | 승인 직전 미리 보기가 달라진 제안 — 새 카드를 다시 확인 |
| 승인 전 확인 사항 | Know this before approving | 서버가 카드에 단 경고(강제 정지·물려받는 권한 …) |
| 외부로 전송되는 데이터 | What leaves the cluster | 무엇이 어디로 나가는지 밝히는 공개 대화상자 |
| 전송한 데이터 보기 | See what was sent | 그 대화에서 공급자에 실제로 보낸 요청 |
| 도구 그룹 | Tool group | 도우미가 읽을 수 있는 자료의 단위(지표·경보·작업 …) — 켜고 끈다 |
| 마스킹 / 가명 | Redaction / pseudonym | IP·MAC·사용자 이름을 `IP_1` 같은 이름으로 바꿔 보냄 |
| 공급자 | Provider | 모델을 주는 바깥 API(Anthropic 또는 사내 게이트웨이) |
| 바깥에 연결하는 노드 | Nodes that connect out | 공급자에 연결해도 되는 노드(egress) |
| 대체 모델 | Fallback model | 모델이 거절했을 때 공급자가 대신 쓰는 모델 |
| 집 노드 | Home node | 대화 파일이 있는 노드(질문을 처음 받은 노드) |

## 에너지와 전원 관리

계획 93. 홈 에너지 위젯·노드 전력 구획·전원 관리 대화상자·설정 › 탄소·전원 관리(DPM) 카드·용량 계획 › 전원 탭의 낱말([에너지와 전원 관리](energy.md)).

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| DPM(전원 관리) | DPM (Power management) | 분산 전원 관리 — 한가한 클러스터에서 안전한 노드 하나를 비워 대기로 끄고 필요하면 깨움. 모드 끔·추천·자동(`off`·`recommend`·`auto`) |
| 대기 | Standby | DPM이나 `node standby`가 비워 OS로 끈 노드의 단계(`standby`). 유지보수 그대로, 멤버십에 남음. 오프라인(뜻밖에 꺼짐)과 다르다 — 맵은 흐리게 + ☾ |
| 비우는 중 / 끄는 중 / 깨우는 중 | Emptying / Powering off / Waking | 대기로 가는·돌아오는 단계(`evacuating`·`powering_off`·`waking`) |
| 깨우기 | Wake | 대기 노드를 Wake-on-LAN·BMC 켜기·명령으로 켬. 방법마다 5분, 모두 15분 |
| 깨우기 실패 | Wake failed | 15분 안에 깨우지 못한 단계(`wake_failed`) — 경보 `node_wake_failed`, 손으로 다시 깨울 때까지 DPM이 고르지 않음 |
| 깨우기 테스트 | Wake test | 노드를 지금 대기에 넣고 정해진 초 뒤 깨워 깨우기 방법을 증명(`power-test`, 기록 `wake_verified`). 자동 모드는 이것을 지난 노드만 끈다 |
| 깨우기 방법 | Wake method | 노드마다 1~3개, 앞에서부터: Wake-on-LAN·BMC 켜기·명령 |
| 전력 소스 | Power source | 노드 W를 읽는 곳 — BMC(Redfish·IPMI)·호스트 안 IPMI·전력계(hwmon)·RAPL·모델. RAPL·모델은 추정 |
| 추정 | Estimated | 잰 값이 아닌 전력(RAPL·모델 원천, VM 몫). 계량 품질 표시 `power_estimated` |
| 유휴 전력 | Idle power | 노드가 놀 때 쓰는 W — 설정하거나 1주 기록에서 배움("배운 값"). VM 몫의 유휴 부분과 아낀 Wh의 기준 |
| 대기 전력 | Standby power | 대기 중 노드가 쓰는 W(`standby_w`, 설정값 — 재지 못함, 기본 0) |
| 전력량 | Energy | kWh. 화면 열 이름 |
| 탄소 강도 | Carbon intensity | 전기 1 kWh의 탄소(g CO₂e/kWh). 기본 강도 + 주간 일정, 잰 때의 강도로 기록 |
| 탄소 | Carbon | 전력량 × 탄소 강도(kg CO₂e) |
| PUE | PUE | 시설 전력 ÷ IT 전력(1.0~3.0). kWh·탄소 합에 곱함(기록·VM 사용량에는 곱하지 않음) |
| 측정 비율 | Measured | 기간 가운데 전력 값이 있는 시간의 비율(`coverage` — 대기 시간은 분모에서 뺌) |
| 절감 | Saved | 대기 동안 아낀 전력량의 근사 — 대기 시간 × (유휴 W − 대기 W) |
| 추천 / 적용 | Recommendations / Apply | 추천 모드에서 리더가 게시한 끄기·깨우기·되돌리기. 적용하면 리더가 다시 확인한 뒤 실행 |
| 끄기 허용 창 | Power-off windows | DPM이 끌 수 있는 요일·시각(비면 아무 때나) |
| 내다보기 | Lookahead | 어제·지난주 같은 시각의 부하로 곧 바빠질지 봄 |

## GPU와 노드 그룹

계획 94. GPU 화면·노드/VM GPU 탭·VM 만들기 GPU 칸·노드 그룹 화면의 낱말([GPU](gpu.md)).

| 한국어 | English | 뜻·쓰는 곳 |
|---|---|---|
| GPU 풀 | GPU pool | 같은 종류 GPU를 한 방식으로 쓰는 모음(`GpuPool`). VM은 노드 주소가 아니라 풀 이름(과 프로필)으로 청함 |
| 패스스루 | Passthrough | GPU(또는 SR-IOV VF) 하나를 `vfio-pci`로 VM에 통째로 줌(`passthrough`). 만들기 칸은 "GPU 통째로" |
| vGPU | vGPU | NVIDIA vGPU 관리자가 GPU를 시분할로 나눠 줌. GPU마다 한 형식 |
| vGPU 형식 | vGPU type | vGPU의 크기·종류 이름(`L40S-4Q`). vgpu·mig 풀의 프로필 |
| MIG | MIG | Multi-Instance GPU — GPU를 하드웨어 인스턴스로 쪼갬. 풀은 정적 **MIG 배치**(`mig_layout`, 예 `3g.40gb,2g.20gb,2g.20gb`), VM은 MIG 바탕 vGPU 형식(`A100D-3-40C`)을 받음 |
| 프로필 | Profile | 청구의 크기: vGPU·MIG 형식 이름. passthrough는 없음(장치 통째) |
| 요청 / 할당 | Request / Assignment | VM이 청한 GPU(`spec.gpus` — 풀·프로필·개수·장치) / 켠 노드가 준 장치(`status.gpus` — 노드·주소·mdev UUID·VF·MIG 인스턴스) |
| 준비 점검 | Readiness check | 노드 GPU 점검 — IOMMU·인터럽트 재매핑·vfio·NVIDIA·장치마다 격리·VF, 줄마다 정상·주의·실패와 고칠 명령 |
| IOMMU 격리 / 그룹 공유 | IOMMU isolated / group shared | 장치의 IOMMU 그룹에 다른 장치가 없음(패스스루 됨) / 있음(패스스루 안 됨) |
| 노드 그룹 | Node group | 이름 있는 노드 집합(`NodeGroup`) — 손 목록 ∪ 레이블 ∪ GPU 자동. 배치 규칙·HA 그룹·GPU 풀·VM 배치가 가리킴 |
| 예약 대상 | Reserve | 그룹 노드를 GPU VM(또는 레이블 VM) 몫으로 남김 — 느슨하게(soft, 벌점)·엄격하게(hard, 못 들어감) |
| 이동 정책 | Move policy | 노드를 비울 때 GPU VM에 할 일(`gpu_policy`): 비우기를 멈춤(`block`, 기본)·다른 GPU 노드에서 다시 켬(`restart`)·VM을 끔(`stop`) |
| 콜드 마이그레이션 | Cold move | VM을 끄고 다른 노드로 옮겨 다시 켬, 꺼진 VM은 노드만 바꿈(웹 옮기기 대화상자의 "콜드", `vm move --cold`, Task `vm-move-cold`) — GPU·기밀 VM의 옮기는 길. 공유 풀 디스크만 |
| 게스트 지표 | Guest metrics | 패스스루 GPU의 사용률을 게스트 에이전트(`nvidia-smi`)로 읽음(`gpu_guest_metrics`, 기본 꺼짐) |
