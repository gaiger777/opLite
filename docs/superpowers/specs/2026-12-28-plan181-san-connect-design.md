# 계획 181 설계: SAN 연결 — NVMe/TCP, 다중 경로 자동 설정, 화면에서 만드는 공유 볼륨 그룹

상위: 로드맵 2026-12-26의 4번. 앞선 것: 계획 91(iSCSI CHAP·추가 포털·LV 위 qcow2), 계획 52(HA 경로 검사), 계획 172(저장된 비밀 잠그기).

## 1. 왜
지금 공유 LVM 풀을 쓰려면 관리자가 노드마다 셸로 여섯 가지를 한다: lvmlockd 켜기, `host_id` 정하기, `multipath.conf`와 multipathd,
한 노드에서 `vgcreate --shared`, 나머지 노드에서 `vgimportdevices`, SELinux 포트. 순서가 틀리면 풀이 준비 안 됨으로 남는다.
NVMe-oF는 아예 없다(FC처럼 "이미 보이는 LUN"으로만 쓸 수 있고 재부팅하면 연결이 풀린다).

| | Proxmox VE 9 | vSphere 9 | 계획 181 |
|---|---|---|---|
| NVMe/TCP 연결 | 노드마다 `nvme connect`와 서비스 파일 | 호스트마다 어댑터·컨트롤러 추가 | 풀에 한 번 적으면 모든 노드가 붙고 다시 붙음 |
| 인증 | 손으로 | DH-HMAC-CHAP | DH-HMAC-CHAP 양방향, 비밀은 잠가 저장하고 프로세스 인자에 남지 않음 |
| 다중 경로 | 노드마다 `multipath.conf` | 자동(PSA/HPP) | 자동. 경로마다 상태를 보임 |
| 공유 볼륨 만들기 | 셸 `vgcreate` 뒤 등록 | 화면(VMFS) | 화면·CLI·API. 비어 있지 않은 LUN은 거절 |

위 비교의 두 제품 칸은 안내서에 싣기 전에 공식 문서로 다시 확인한다.

## 2. 범위
1. `lvm-shared` 풀의 `nvme` 접속(TCP). `iscsi`와 함께 쓰지 못한다.
2. iSCSI 다중 경로의 자동 설정(multipathd).
3. LUN 훑어보기와 공유 볼륨 그룹 만들기, 나머지 노드의 장치 등록까지.
4. 노드의 잠금 준비(lvmlockd·sanlock·`host_id`) 자동.
5. 경로 상태와 경보.

하지 않음: NVMe/RDMA·NVMe/FC 접속 설정(이미 붙어 보이는 장치는 FC처럼 쓸 수 있음), NVMe TLS, 발견 서비스(CDC·mDNS), 배열 쪽 볼륨 만들기,
LUN 하나를 VM에 통째로 주기, 볼륨 그룹에 LUN 더하기.

## 3. 자료형
`PoolBackend::LvmShared{vg, iscsi, nvme: Option<NvmeTarget>}`(없으면 적지 않음 → 옛 바이트 그대로).
`NvmeTarget{portals: Vec<String>, nqn, auth: Option<NvmeAuth>}`, `NvmeAuth{host_key: Secret, controller_key: Option<Secret>}`.
- 포털은 `호스트[:포트]`(IPv6 대괄호, 기본 4420) 1~8개, 겹침 거절. `nqn`은 `nqn.`로 시작하는 보이는 ASCII 223바이트 이하이고 쉼표를
  받지 않는다(커널 옵션 문자열을 쉼표로 나누므로 끼워 넣기가 된다).
- 키는 `DHHC-1:<00-03>:<base64>:`. base64·길이·CRC32를 저장 전에 검사해 잘못 붙여 넣은 키를 그 자리에서 알린다. `controller_key`는
  `host_key`와 달라야 한다.
- 비밀은 CHAP과 같은 자리 모두에서 가린다(보기·watch·이력·선언형·AI). 계획 172의 잠그는 목록에 더한다.
- 기능 `san-connect`. 섞인 판이면 409 `cluster_upgrading`.
- 상태: `PoolState.nvme{host_nqn, paths[]}`, iSCSI도 `paths[]`. 경로 하나 = `{portal, state: live|connecting|down}`.

## 4. 노드
### 4.1 NVMe/TCP
nvme-cli를 쓰지 않고 `/dev/nvme-fabrics`에 옵션 문자열을 쓴다. 꾸러미가 필요 없고, 비밀이 명령 인자·셸 기록에 보이지 않는다.
- `nvme-tcp` 모듈을 올리고, `/etc/nvme/hostnqn`·`hostid`가 없으면 만든다(있으면 그대로).
- 붙은 것은 `/sys/class/nvme/*/{transport,subsysnqn,address,state}`로 안다. 빠진 포털만 붙인다. 닿지 않는 포털 하나가 준비 확인을
  붙들지 않게 지금의 `repair_iscsi`와 같은 꼴로 뒤에서 한다.
- 다중 경로는 커널의 것(`nvme_core.multipath`). 꺼져 있고 포털이 둘 이상이면 준비 안 됨. 경로 정책은 `queue-depth`(커널이 모르면
  `round-robin`): 커널 기본 `numa`는 한 경로만 쓴다.
- 풀을 지워도 끊지 않는 것은 iSCSI와 같다.

### 4.2 iSCSI 다중 경로
포털이 둘 이상일 때만. multipathd가 돌고 있으면 아무것도 바꾸지 않는다. 돌지 않고 `/etc/multipath.conf`도 없으면 `find_multipaths yes`만
담은 파일을 만들고 켠다(경로가 둘인 LUN만 잡으므로 노드의 로컬 디스크는 건드리지 않음). 파일은 있는데 꺼져 있으면 관리자가 끈 것으로 보고
켜지 않고 까닭을 알린다. 꾸러미가 없으면 설치할 이름을 알린다. RPM `Recommends`에 `device-mapper-multipath`를 더한다.

### 4.3 잠금 준비
풀이 `lvm-shared`인 노드에서: `use_lvmlockd`가 꺼져 있으면 `/etc/lvm/lvm.conf`를 고치지 않고 `lvmlocal.conf`에 `global/use_lvmlockd=1`과
`local/host_id`를 둔다. 이미 있는 `host_id`는 바꾸지 않는다. 새 번호는 클러스터가 노드마다 하나씩 정한다(노드가 알린 번호와 겹치지 않게).
그다음 `sanlock`·`lvmlockd`를 켠다. wdmd와 Orbivisor의 감시 장치 나눠 쓰기는 계획 159 그대로다.

### 4.4 LUN 훑어보기와 만들기
- `POST /san/scan {node, iscsi|nvme|없음}` → 그 노드가 붙어 LUN 목록을 돌려준다: 이름(WWID), 크기, 제조사, 경로 수, 담긴 것(비어 있음 /
  공유 볼륨 그룹 이름 / 그 밖의 서명), 다른 온라인 노드 가운데 어디에서 같은 WWID가 보이는지.
- `POST /san/volume-groups {node, wwid, vg}` → Task: LUN을 다시 읽어 비어 있는지 확인 → `vgcreate --shared --lock-type sanlock` →
  다른 노드의 장치 등록은 각 노드의 풀 준비가 `vgimportdevices`로 한다(VG 이름만이 아니라 LUN의 WWID까지 맞을 때만).
- **비어 있지 않은 LUN은 언제나 거절한다.** 지우고 만들기 옵션을 두지 않는다. 다른 클러스터가 쓰는 LUN을 날리는 일이 SAN에서 가장 비싼
  실수이고, 정말 지울 사람은 배열이나 셸에서 할 수 있다.
- 이미 있는 공유 볼륨 그룹이면 만들지 않고 그대로 풀로 쓴다.

## 5. 화면·CLI
- 풀 만들기의 공유 LVM: ① 접속(iSCSI / NVMe/TCP / 이미 보임) ② LUN 고르기(표) ③ 이름. 셸 안내 글은 접이식으로 내린다.
- 풀 서랍: 노드마다 경로 표(포털·상태). 이니시에이터 이름처럼 호스트 NQN에도 복사 단추(배열의 허용 목록에 넣는 값).
- `orbivisorctl san scan`, `san create-vg`, `pool create --nvme-portal … --nvme-nqn … --nvme-host-key-file …`.

## 6. 경보
경로가 일부 빠짐 = 경고, 모두 빠짐 = 지금의 풀 준비 안 됨. HA 경로 검사(계획 52)는 NVMe 경로도 센다.

## 7. 보안
- 훑어보기·만들기·접속 바꾸기는 루트 `cluster.admin`. 훑어보기는 노드가 임의 주소로 접속하게 하는 일이므로 감사에 주소를 남기고,
  오류 글은 접속 결과의 종류만 알린다(내부 포트 떠보기로 쓰이지 않게).
- 커널 옵션 문자열에 들어가는 값은 모두 자료형 검사를 지난 것만(쉼표·줄바꿈·제어 문자 없음). 노드에서도 한 번 더 본다.
- LUN의 이름·제조사·볼륨 그룹 이름은 배열이 준 글이다: 제어 문자를 지우고 길이를 자른다. 명령 인자로는 WWID에서 찾은 `/dev` 경로만 쓴다.
- 인증이 없는 NVMe/TCP는 되지만 화면에 "망을 볼 수 있는 누구나 붙을 수 있음"을 알린다. TLS가 없으므로 자료는 평문으로 흐른다:
  안내서에 SAN 전용 망이나 볼륨 암호화(계획 103)를 권한다.
- 만들기 직전 다시 읽기와 `vgcreate` 사이의 틈은 `vgcreate`가 서명을 스스로 확인하는 것으로 막는다(`--yes`를 주지 않음).

## 8. 시험
- 자료형: 되돌아오기, 옛 바이트, 잘못된 NQN·키(CRC), 쉼표 끼워 넣기.
- 노드: 가짜 sysfs와 가짜 fabrics 파일로 빠진 포털만 붙이기, 비밀이 오류·기록에 없음, multipathd 네 경우, `host_id` 유지.
- API: 권한, 섞인 판, 비어 있지 않은 LUN 거절, 비밀 가리기(`pools_chap.rs`와 같은 표).
- 실험실: svc01의 커널 `nvmet-tcp` 타깃(포털 둘, DH-HMAC-CHAP)에 두 노드가 붙어 볼륨 그룹 만들기 → VM 켜기 → 경로 하나 끊기 → 라이브
  마이그레이션. iSCSI의 새 로그인은 사용자에게 묻고 한다. 실제 배열은 없으므로 "실제 배열로는 확인하지 않음"을 안내서에 적는다.

## 9. 일 나누기
1. 자료형·검사·가리기·기능 표시
2. 노드 NVMe 접속과 경로 상태
3. 다중 경로와 잠금 준비
4. 훑어보기·만들기(노드 RPC·Task·API)
5. CLI
6. 화면
7. 경보·HA 검사·안내서, 실험실, 검토, 합치기
