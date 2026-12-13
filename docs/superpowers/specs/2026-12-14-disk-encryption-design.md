# 계획 103 설계: VM 디스크 암호화와 키 공급자

상태: 설계(2026-12-14). 보안 로드맵 3번(로드맵 — `../plans/2026-12-04-remaining-work.md`).
주인 지침 "끝까지 추천방식으로 진행" — 물음은 권고안으로 정했다(§12).

## 1. 지금과 목표
- 지금: 볼륨은 평문이다(qcow2·raw, 파일 풀·LVM·ZFS·RBD). 노드 디스크·NFS 공유·SAN LUN·풀 백업 파일을 가져가면 VM 디스크를
  그대로 읽는다. vTPM 상태 `tpm2-00.permall`도 평문이다. 키 저장소·KMS는 없다(백업 저장소 마스터 키만 Raft에 base64).
- 목표(VMware VM 암호화 수준): VM(과 그 볼륨·vTPM·스냅샷·메모리 상태)을 암호화로 만들거나 바꿀 수 있고, 키는
  ① 클러스터 내장 키 공급자나 ② 외부 KMS(KMIP)에서 온다. 평문 디스크 키는 노드 메모리(과 QEMU 메모리)에만 있다.
  암호화 VM도 켜기·라이브 이주·HA·스냅샷·복제·백업·복원·클론이 그대로 된다.
- 막는 것: 저장 매체(디스크·공유 스토리지·백업 파일·Raft DB 사본)를 가져간 사람이 VM 데이터를 읽기. 막지 않는 것: 켜진
  노드의 root(메모리를 읽음 — 로드맵 6번 기밀 VM), 게스트 안 공격.

## 2. 키 계층(봉투 암호화)
- **DEK**(데이터 키): 볼륨마다 무작위 32바이트. QEMU LUKS의 암호문 문구(passphrase)로 쓴다 — QEMU는 문구가 UTF-8이어야 해서 DEK의 base64 글자열을 문구로 넘긴다(실험실 QEMU 10.1에서 날 바이트는
  "not valid UTF-8"로 거절됨 확인). LUKS가 그 안에서 진짜 마스터 키를
  감싼다 — 나중에 키 슬롯을 바꿔도 데이터를 다시 쓰지 않음). vTPM도 VM마다 DEK 하나.
- **KEK**(키 암호화 키): 키 공급자가 가진 AES-256 키 하나. DEK는 KEK로 AES-256-GCM 감싸서(`ring`, 붙는 자료 = 볼륨 id·용도)
  Raft의 볼륨 스펙에 둔다: `VolumeSpec.encryption = {provider, kek_id, wrapped: base64, nonce}`. 평문 DEK는 Raft에 없다.
- 노드는 KEK를 메모리에 두고(opld 수명, `zeroize`) 필요할 때 DEK를 푼다. 풀린 DEK도 메모리 안 캐시(VM이 이 노드에 있는 동안).
- KEK 바꾸기(회전): 새 KEK를 받아 모든 DEK를 다시 감싼다(Raft 쓰기만, 디스크 데이터는 그대로). DEK 자체 바꾸기(LUKS 키 슬롯
  다시 쓰기, `qemu-img amend`)는 이번 범위 밖(§11).

## 3. 키 공급자
- 클러스터 객체 `KeyProvider`(Raft, 여럿 둘 수 있음, 하나가 기본): `{name, kind: builtin|kmip, default, kek_id, ...}`.
  권한은 새로 두지 않고 `cluster.admin`(공급자 만들기·바꾸기·KEK 회전·복구 키), 감사 기록.
- **builtin**(VMware Native Key Provider에 해당):
  - 만들 때 KEK를 만들고 **복구 키**(`OPK1-…` 형식 재사용, 백업 저장소와 같은 종이 키)를 한 번 보여 준다(다시 볼 수 없음).
  - KEK는 Raft에 두지 않는다. 각 노드의 `{state_dir}/keys/<kek_id>.key`(0600 root)에 둔다 — Raft DB나 백업 사본만으로는 못
    푼다. 노드 사이에는 피어 gRPC(mTLS, 멤버 확인)의 새 RPC `KekFetch{kek_id}`로 나눈다. 새 노드는 합류 뒤 아무 멤버에게 받는다.
  - 모든 노드가 KEK를 잃으면(예: 모든 노드 다시 설치) 복구 키로 `key-provider restore`.
  - 한계(문서에 적음): 노드 디스크 하나를 통째로 가져가면 KEK와 감싼 DEK가 함께 있다. TPM에 봉인하기는 로드맵 5번(호스트
    신뢰)에서. 그 전까지 이 공급자는 "공유 스토리지·백업·떨어진 디스크"를 지킨다.
- **kmip**(VMware Standard Key Provider에 해당):
  - 설정: 주소(여럿 — 차례로 시도), 서버 CA, 클라이언트 인증서·키(비밀은 기존 `Secret` 경로로 가리기), 사용자 이름(선택).
  - KMIP 1.4 이상의 작은 부분만: `Create`(AES-256 대칭 키, 이름 `orbivisor-<cluster>-<n>`)·`Activate`·`Get`. KEK id = KMIP 고유
    식별자. 노드는 켤 때와 KEK가 처음 필요할 때 `Get`해서 메모리에만 둔다. 디스크에 쓰지 않는다.
  - KMS에 닿지 않으면: 메모리에 KEK가 있는 노드는 계속 일한다(재시작 전까지). 없는 노드에서는 암호화 VM을 켤 수 없다 —
    배치기는 그 노드를 거른다(노드 상태 `crypto.ready_keks`).
  - 구현: 의존성 없이 TTLV 부호화와 위 세 동작만(`orbivisor-peer`가 아닌 새 모듈 `orbivisor-api/src/kmip.rs`, rustls). 실험실은
    PyKMIP 서버, 단위 시험은 시험 안의 가짜 TTLV 서버.

## 4. 볼륨 형식
- 파일 풀(dir·NFS)과 공유 LVM의 qcow2: **qcow2 + LUKS 암호화**(`encrypt.format=luks,encrypt.key-secret=`). qcow2 기능(내부
  스냅샷·링크드 클론·비트맵·얇은 할당)이 그대로다.
- raw 볼륨(LVM-thin·ZFS·RBD·공유 LVM raw·파일 raw): **LUKS 형식 드라이버**(`driver=luks,file=…,key-secret=`). 블록 장치 크기
  = 가상 크기 + LUKS 머리(`qemu-img measure`로 셈 — 실험실에서 64 MiB 볼륨이 2 068 480바이트 더). 블록 풀의 원래 스냅샷·클론은 그대로(장치 단위).
- 만들기: `qemu-img create -f qcow2 -o encrypt.format=luks,encrypt.key-secret=sec0`(raw는 `-f luks`) `--object secret,...`.
- 볼륨 스펙 `encryption`이 있으면 모든 길(명령줄·qemu-img·qemu-nbd·QMP `blockdev-add`)이 키를 붙인다. 없으면 지금과 바이트까지
  같다.

## 5. 비밀을 QEMU에 넘기기
- 평문 DEK는 명령줄에 두지 않는다(`/proc/<pid>/cmdline`은 누구나 읽음). libvirt 방식:
  - 켤 때마다 무작위 32바이트 **실행 마스터 키**를 만들어 tmpfs `/run/orbivisor/vm/<id>/master.key`(0600, VM uid, SELinux 꼬리표는
    VM의 MCS)에 쓰고 `-object secret,id=master0,format=raw,file=…`. QMP가 준비되면 파일을 지운다(QEMU 메모리에만 남음).
  - 디스크마다 `-object secret,id=disk{n}-sec,data=<DEK를 master0로 AES-256-CBC 암호화>,keyid=master0,iv=<base64>,format=base64`.
  - 실행 중 붙이기(`vm.disk` 핫플러그)는 QMP `object-add`로 같은 꼴(master0는 QEMU 안에 있음).
- qemu-img·qemu-nbd(opld가 root로 띄움)도 같은 꼴: tmpfs `/run/orbivisor/secrets/<무작위>`에 마스터 키, 프로세스가 끝나면 지움.
- 링크드 클론 사슬(파일 풀): `disk_fds`가 이미 사슬을 노드마다 명시하므로 층마다 그 볼륨의 secret을 붙인다(층마다 다른 DEK).
- 이주 받는 QEMU·라이브 복원·복제 받는 QEMU(`-machine none`)·파일 복원 도우미도 같은 함수로.

## 6. vTPM
- 암호화 VM의 swtpm은 `--key fd=<N>,mode=aes-256-cbc,format=binary,remove=true`로 상태를 암호화한다(키 = VM의 TPM DEK,
  파이프로 넘김). `tpm2-00.permall`은 노드 사이 복사·백업에도 암호문 그대로 간다.
- 평문 VM은 지금과 같다. 암호화로 바꿀 때 swtpm `--key` 첫 실행이 평문 상태를 읽어 암호화해 다시 쓰는지(swtpm은 평문 상태를
  키와 함께 읽으면 실패) — 구현 시 확인, 안 되면 바꾸기 작업에서 `swtpm_ioctl`로 한 번 다시 쓴다(103-3 시험).

## 7. 암호화 VM의 생애
- **만들기**: VM 만들기·볼륨 만들기에 `encryption: {provider?}`(없으면 기본 공급자). 암호화 VM은 모든 디스크·vTPM이 암호화
  (VM 스펙 `encryption` — vTPM DEK를 감싼 것, 있으면 암호화 VM. 새 디스크도 암호화로 만들어진다). ISO·도구 CD는 평문(읽기 전용 매체).
- **평문 VM ↔ 암호화**: 꺼진 VM에 `vm encrypt` / `vm decrypt` 작업 — 디스크마다 새 볼륨으로 `qemu-img convert -n`(같은 풀)
  뒤 바꿔 끼우고 옛 볼륨 지움. 스냅샷이 있으면 거부(VMware와 같음 — 먼저 지우기). 진행률·취소는 기존 복사 작업과 같다.
- **스냅샷**: qcow2 내부 스냅샷(메모리 상태 포함)은 암호화된 이미지 안에 들어가므로 그대로. 블록 풀 원래 스냅샷도 그대로.
- **링크드 클론**: 파일 풀은 새 층이 자기 DEK(사슬 층마다 secret). 블록 풀 원래 클론은 바탕의 LUKS 머리를 함께 쓰므로 클론
  볼륨이 바탕의 키를 그대로 가리킨다(`encryption.shared_from`). 평문 템플릿에서 암호화 클론은 링크드 불가 → 전체 복사.
- **라이브 이주·HA·로컬 디스크 이주**: 받는 노드가 스스로 DEK를 푼다(KEK 있음). 로컬 디스크 이주의 받는 볼륨은 같은
  `encryption`(같은 DEK — 볼륨 id가 같음)으로 만든다. NBD·메모리 흐름은 이미 TLS. 배치기·HA는 KEK가 준비되지 않은 노드를 거른다.
- **복제(로컬 디스크 HA·DR)**: 받는 쪽 볼륨이 같은 DEK(같은 볼륨 스펙). 원격 클러스터 복제는 받는 클러스터의 공급자로 새
  DEK(받는 쪽 결정), 흐름은 TLS.
- **풀 백업**: 내보낸 qcow2(`qemu-img convert -c -O qcow2`)를 같은 DEK로 암호화된 qcow2로 쓴다(`-o encrypt.*`). 백업 기록에
  `encryption`(감싼 DEK 사본)을 둔다 — VM을 지워도 백업을 풀 수 있다. 복원은 새 볼륨에 새 DEK. 증분(비트맵) 대상도 같은 꼴.
- **백업 저장소 백업**: 저장소가 이미 청크를 암호화한다. 원본은 QEMU가 푼 평문을 NBD(unix 소켓)로 읽으므로 변경 없음. 백업
  기록에 "원래 암호화 VM"을 적고 복원은 기본으로 암호화 VM으로(새 DEK). 암호화하지 않은 저장소에 암호화 VM을 백업하면 경고
  (막지는 않음 — 정책 점검은 로드맵 4번).
- **파일 복원**: 백업 저장소 원본은 평문 NBD — 변경 없음. 풀 백업 원본은 도우미에 secret을 붙인다.
- **내보내기(OVF/VMDK)·fleet 옮기기**: 내보내기는 평문을 만든다 — `vm.export`가 이미 admin만이라 권한은 그대로, 감사 기록에 "암호화 VM 평문 내보내기"를 적는다.
  fleet 옮기기는 받는 클러스터가 자기 공급자로 새 DEK.
- **볼륨 늘리기**: qcow2·luks 모두 `block_resize`/`qemu-img resize`(키 붙임). 블록 장치는 머리만큼 더.
- **볼륨 지우기**: 감싼 DEK가 함께 사라진다(암호학적 지우기). KMIP KEK는 공급자를 지울 때만 KMS에서 `Revoke`하지 않고 남긴다
  (백업이 가리킬 수 있음 — 사람이 KMS에서 지움).

## 8. 섞인 판(업그레이드)
- 새 기능 `disk-encryption`. 모든 노드가 알릴 때만 공급자 만들기·암호화 볼륨 만들기·`vm encrypt`를 받는다(옛 노드는 키를 모름).
  계획 54·99와 같이 따로 배치 거르기는 두지 않는다(암호화 볼륨이 생길 때 옛 노드가 없음).
- 볼륨 스펙·백업 기록에 칸이 늘어 `data-format.txt` 지문이 바뀐다. 형식 번호는 그대로(옛 기록은 칸 없음 = 평문).

## 9. 보이기
- API: `/key-providers`(목록·만들기·기본 정하기·KEK 회전·복구 키 복원·상태), 볼륨·VM 보기에 `encryption {provider, kek_id}`
  (감싼 DEK는 보기·watch·이력·감사에서 뺌 — `secret_paths`). 노드 상태 `crypto {ready_keks, provider_errors}`.
- CLI: `key-provider create builtin|kmip …`, `key-provider rotate`, `vm create --encrypt`, `vm encrypt|decrypt`, `volume create --encrypt`.
- 웹: 설정 › 보안 › 키 공급자 카드(만들기 대화상자, 복구 키 한 번 보여 주기·내려받기), VM 만들기 "암호화" 칸, VM 개요·볼륨
  목록의 자물쇠 칩, 꺼진 VM 메뉴의 "암호화"/"암호화 풀기".
- 경보: `key_provider_unreachable`(KMIP에 닿지 않음·노드에 KEK 없음).
- 문서: `docs/guide/encryption.md` 새로(공급자·위협 모델·복구 키·KMIP 설정 예), `vms.md`·`backup.md`·`storage.md`에 한 줄씩.

## 10. 시험
- 단위: DEK 감싸기/풀기(붙는 자료 틀리면 실패), TTLV 부호화(KMIP 명세 예문), 명령줄(secret 객체·`encrypt.format`·평문 VM은
  바이트까지 같음·사슬 층마다 secret), swtpm 인자.
- API(FakeStorage): 공급자 만들기·기능 게이트·권한·가리기, 암호화 VM 만들기, KEK 없는 노드 거르기, 백업 기록 `encryption`.
- `qemu-it`(진짜 qemu-img·QEMU): 암호화 qcow2/luks 만들기·켜기·쓰고 읽기·스냅샷·늘리기·풀 백업 복원, 파일에 평문 문자열이 없음.
- `upgrade.rs` 섞인 판 확인 + `MIXED_CHECKED`, 기능 목록들.
- 실험실(svc01·svc02): builtin 공급자, 암호화 VM 켜기·이주·HA(노드 죽이기)·스냅샷·풀 백업/복원·`vm encrypt`, 노드 디스크에
  평문이 없음(`strings`), PyKMIP 공급자로 같은 것 일부, KMS 끊고 재시작한 노드가 거르기 되는지.

## 11. 범위 밖
- DEK 자체 바꾸기(LUKS 키 슬롯 다시 쓰기)·볼륨 데이터 다시 암호화.
- 노드 디스크(OS·Raft DB) 암호화, KEK TPM 봉인(로드맵 5번), 메모리 암호화(6번).
- 게스트 안 BitLocker·LUKS와의 연동, KMIP 2.x 전용 기능·HSM 직접 연결(PKCS#11).
- 기본 정책("모든 새 VM 암호화")은 로드맵 4번 보안 기준 점검과 함께.

## 12. 정한 것(권고안)
1. 볼륨마다 DEK, 공급자 KEK로 봉투 암호화(공급자 둘이 같은 길을 씀, 회전이 메타데이터만).
2. qcow2는 qcow2 내장 LUKS, raw는 QEMU luks 드라이버 — 모든 풀 종류를 덮는다(dm-crypt를 노드에 두지 않음).
3. builtin KEK는 노드 로컬 파일 + 피어 RPC로 나눔 + 종이 복구 키. Raft에 두지 않음.
4. KMIP은 Create·Activate·Get만, 의존성 없는 작은 TTLV 구현.
5. 비밀 넘기기는 tmpfs 마스터 키 + 암호화된 secret 객체(libvirt 방식), 켜진 뒤 파일 지움.
6. 암호화 VM은 vTPM까지 암호화, ISO는 평문.
7. 평문 ↔ 암호화 바꾸기는 꺼진 VM만, 스냅샷 있으면 거부.
8. 백업 저장소 백업은 저장소 암호화에 맡기고 풀 백업은 같은 DEK로 암호화.
9. 기능 게이트 `disk-encryption`으로 섞인 판 보호.

## 13. 단계
- 103-1 키 계층: 타입(`KeyProvider`·`VolumeEncryption`)·감싸기·builtin 공급자(로컬 KEK·피어 `KekFetch`·복구 키)·노드 키 캐시·
  기능·API `/key-providers`.
- 103-2 드라이버: secret 넘기기(tmpfs 마스터 키)·암호화 볼륨 만들기(모든 풀)·명령줄·qemu-img/qemu-nbd·QMP 핫플러그·swtpm `--key`.
- 103-3 생애: 암호화 VM 만들기·이주·HA·복제·스냅샷·클론·늘리기·풀 백업/복원·백업 저장소 기록·파일 복원·`vm encrypt|decrypt`·
  내보내기 권한.
- 103-4 KMIP 공급자: TTLV·Create/Activate/Get·mTLS·여러 주소·경보·노드 거르기.
- 103-5 웹·CLI·문서·실험실.
