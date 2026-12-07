# SAN 개선 — "공유 LVM(iSCSI·FC·멀티패스) 풀에서 CHAP으로 붙고, 스냅샷을 찍고, 두 클러스터가 같은 VG를 복사 없이 넘겨 쓴다" (설계)

상위 설계: 공유 LVM(iSCSI) 풀(`docs/guide/storage.md` "공유 LVM(iSCSI) 풀", `crates/orbivisor-driver/src/storage/lvm.rs`), 계획 20 라이브 마이그레이션(공유 활성화 넘기기),
계획 40·41 증분 백업·비트맵, 계획 52 HA 상태 검사(multipath 경로 수), 계획 58 템플릿·연결 복제, 계획 68 백업 저장소(fleecing), 계획 73 선언형(비밀 참조 `secretRef`)·설정 이력(`$secret`),
계획 79 데이터 형식·섞인 판, 계획 82 BMC 비밀(대상 바뀌면 비밀 다시), 계획 88 볼륨 스냅샷, 계획 90 fleet(같은 저장소 모드 `pool_identity`).

주인의 방향(2026-12-06, 남은 작업 문서 "다음 로드맵"): "계획 90 끝나고 SAN 개선 계획으로" — 공유 LVM(iSCSI·FC·멀티패스) 풀의 제약 줄이기. iSCSI CHAP 인증, 공유 LVM 스냅샷(LVM 스냅샷 또는
LV 위 qcow2), 공유 LVM을 클러스터 사이 "같은 저장소" 판정(계획 90 `pool_identity`)에 넣기. 함께 볼 것: 씬 프로비저닝(만들 때 0 채우기 대신), raw만인 제약, 백업 보관 위치.
주인은 물음 없이 권고안으로 끝까지 나아가길 바란다 — 결정은 이 문서에 적고 물음은 §19에 둔다.

목표: (1) iSCSI 타깃에 **CHAP**(단방향·선택으로 상호)으로 로그인하고 비밀은 다른 비밀처럼 Raft에만 두며 보기·이력·선언형에서 가리고, 포털 여럿(iSCSI 다중 경로)에 로그인한다.
(2) 공유 LVM 볼륨을 **LV 위 qcow2**로도 만들어(raw만 제약을 없앰) 만들 때 0 채우기 없이 곧바로 쓰고, (3) 그 qcow2 디스크에 **VM 스냅샷·메모리 스냅샷·볼륨 스냅샷·실행 중 풀 백업**이
지금 파일 풀과 같은 길로 된다. (4) 두 클러스터가 같은 공유 VG(sanlock)를 보면 계획 90 클러스터 사이 옮기기가 **복사 없이** 디스크를 넘긴다. (5) 씬은 배열(LUN)의 씬과 게스트 TRIM에 맡기고,
백업은 백업 저장소를 권한다.

## 1. 지금 있는 것(조사 2026-12-07, main `c7e92f67`)

### 1.1 풀 모양과 검사
- `PoolBackend::LvmShared{vg, iscsi: Option<IscsiTarget{portal, target}>}`(`crates/orbivisor-types/src/storage.rs:103`·`:112`). `PoolBackend`·`IscsiTarget` 모두
  `deny_unknown_fields` — 시험 `lvm_shared_pool_round_trips`가 `"chap": "secret"`을 **거절**하는 것을 본다(`:1768~1775`). 즉 옛 노드는 새 칸이 든 풀을 풀지 못한다(§15).
- 검사(`validate`, `:204`): VG 이름은 LVM-thin과 같은 규칙, 포털 `호스트[:포트]`·`[IPv6][:포트]`, 타깃 `iqn.`·`eui.`·`naa.` 223자 이하.
- 늘 공유(`is_shared`, `:334`). 스냅샷 없음(`pool_kind_supports_snapshots` → `false`, `:383~390`), 연결 복제 없음(`pool_supports_linked_clones`, `:574~580`),
  같은 저장소 정체 없음(`pool_identity`, `:346` — 주석 "lvmlockd 잠금 공간을 두 클러스터가 함께 쓰는 것을 보장할 수 없다").
- API 만들기 `create_pool`(`orbivisor-api/src/resources.rs:610`)은 루트 `cluster.admin`, `check_pool_spec`(`:664`)이 늘 공유를 채움. `PATCH`(`:760`)는 `shared`·`backups`·
  `backup_lock_days`만 — iSCSI 칸은 바꿀 수 없다. CLI `pool create --lvm-shared VG --iscsi-portal P --iscsi-target T`(`orbivisorctl/src/cli.rs:1586~1647`).
  웹 `web/src/storage/PoolsPage.tsx:434~700`(iSCSI 체크 → 포털·타깃 칸).

### 1.2 노드 준비 — iSCSI 로그인·잠금 시작
- `orbivisord/src/pools.rs`의 `lvm_shared_check`(`:1043`): 15초마다 `iscsi_login`(있으면) → `vgchange --lockstart` → `vgs`(10초). 잠금 종류 `sanlock|dlm`이면 준비.
  로그인·잠금 시작은 죽이지 않는다(10초 넘으면 `"iscsi login or vg lock start in progress"`).
- `SystemMount::iscsi_login`(`:244`): `iscsiadm -m session`에서 **타깃 이름으로만** 세션을 찾고(`iscsi_session_present`, `:306` — 포털은 보지 않음) 없으면
  `-m discovery -t sendtargets -p P` → `-m node -T T -p P --login` → `udevadm settle`. 종료 코드 15(세션 있음)·21(세션 없음)을 안다.
  **CHAP 없음**(안내서: "CHAP은 지원하지 않는다" — 타깃의 이니시에이터 ACL로만 막음), **포털 하나만**(다중 경로 iSCSI는 관리자가 손으로 로그인하고 iSCSI 옵션 없이 풀을 만듦).
- 경로 수는 HA 상태 검사가 본다(계획 52, `orbivisor-driver/src/hostcheck.rs:945` — PV가 dm(multipath)이면 그 아래 경로 수, `iscsi_logged_in` `:889`).

### 1.3 볼륨의 수명·활성화·0 채우기
- `LvmSharedStorage`(`lvm.rs:1172`): 볼륨마다 두꺼운 LV `opl-{id}`, raw만(`require_shared_raw`, `:1128`), 크기는 1 MiB 배수.
- 만들기(`create_lv`, `:1315`): `lvcreate -an -Zn -Wn` → 이 노드에서 배타 활성화 → **`blkdiscard -z`로 모두 0 채우기**(시간 제한 없음 — 지운 볼륨의 옛 데이터를 내주지 않으려고)
  → 끔. 크기 늘리기도 늘린 부분을 0으로 채우고 태그 `opl-zero-from-…`로 다시 하기를 지킴(`resize_volume`, `:1639`).
- 활성화: VM이 도는 노드에서만 배타(`-aey`, `activate_ready` `:1266`), 라이브 마이그레이션 동안만 양쪽 공유(`-asy`, `share_volume` `:1500`) → 받은 쪽 배타(`exclusive_volume` `:1523`).
  다른 노드가 쥐면 lvmlockd가 거절 → 일시 오류(`held_elsewhere`, `:1160`). 받는 쪽 순서는 `orbivisor-reconciler/src/resolve.rs:112~145`·`:640`.
- 남은 활성화 정리(`orbivisor-api/src/tasks.rs:678` `deactivate_idle_volumes`): **이 노드에서 켜진** LV만 보고, 쓰는 볼륨(`volumes_in_use` `:721` — 이 노드의 실행 중·켜려는 VM,
  끝나지 않은 Task, 받는 마이그레이션)이 아니면 끈다. 리소스가 없는 볼륨도 끈다. **지우지는 않는다** — 공유 LVM에 "모르는 LV 지우기"는 없다.
- 볼륨 작업 노드: 풀이 준비된 온라인 노드 가운데 id가 가장 작은 노드(`orbivisor-api/src/volumes.rs:57` `pool_node`).
- `volume_info`(`lvm.rs:1558`)는 `lvs`만 본다(활성화 없음) — 가상 = 할당 = LV 크기.

### 1.4 막혀 있는 것 — 스냅샷·백업·복제·형식
- VM 스냅샷·예약 스냅샷: 공유 LVM 디스크가 있으면 409 `snapshot_unsupported`(`orbivisor-api/src/snapshots.rs:526` `check_disks`·`:541`). 스냅샷 방식은 둘 —
  파일 풀 qcow2 **내부 스냅샷**(켜졌으면 QMP `snapshot-save`·`blockdev-snapshot-internal-sync` 묶음, 꺼졌으면 `qemu-img snapshot -c|-a|-d`, 메모리 스냅샷 됨 —
  `orbivisor-driver/src/qemu.rs:1294`, `storage.rs:1905~1960`)과 블록 풀(LVM-thin·ZFS·RBD) **블록 스냅샷**(VM을 잠깐 멈추고 저장소 스냅샷, 메모리 안 됨 —
  `orbivisor-api/src/tasks/snapshot.rs:607` `take_tags`). 메모리 상태는 첫 디스크에 들어간다(`qemu.rs:1302` `vmstate = devices.first()`).
- 볼륨 스냅샷(계획 88): 400 `snapshot_unsupported`. 연결 복제: 안 됨.
- 백업: **백업 저장소**(계획 68)는 fleecing이라 실행 중 공유 LVM VM도 된다(`orbivisor-api/src/backups.rs:500`). **백업 풀**(dir·NFS)은 실행 중이면 임시 스냅샷이 필요해
  409 `vm_running`("stop it to back it up", `:522`). 증분 비트맵은 raw라 QEMU 안에만 있어 VM을 다시 켜면 사라진다(첫 백업 전체 — `docs/guide/backup.md:99`).
- 형식: "블록 풀 = raw" 가정이 API 곳곳에 있다 — `block_pool_kind`·`check_pool_format`·`default_format`(`volumes.rs:150~190`)을 부르는 곳이 13파일 30곳
  (`volumes.rs` 12, `images.rs` 3, `tasks/clone.rs` 3, `scheduler.rs`·`tasks.rs`·`tasks/volume_snapshot.rs` 2씩, `declarative/kinds/volume.rs`·`tasks/backup_store.rs`·`tasks/import.rs`·
  `tasks/vmware.rs`·`tasks/vmware/cutover.rs`·`vmware_migrations.rs` 1씩), 드라이버 `disk_location_in`(`orbivisor-driver/src/storage.rs:609~655`).
  QEMU 쪽은 이미 두 층(`disk{i}-file` 위에 형식 노드 `disk{i}`, `qemu.rs:2560~2605`)이라 `host_device` 위 qcow2가 그대로 열린다. 게스트 TRIM(`discard`)은 어떤 디스크에도 켜지 않는다.

### 1.5 마이그레이션·fleet
- 클러스터 안 라이브 마이그레이션은 공유 활성화 넘기기로 된다(안내서 `docs/guide/vms.md:1216`).
- 계획 90 같은 저장소 모드: `pool_identity`가 NFS·RBD만, 대상 `fleet_incoming.rs:490~505`가 원본의 정체와 자기 정체가 같고 서로 등록했으면 `FleetDiskMode::Shared`, 아니면 복사.
  공유 LVM은 늘 복사다. **같은 VG를 두 클러스터가 보는데 복사로 가면** 대상이 같은 이름 `opl-{같은 볼륨 id}`를 만들려다 `VolumeExists`로 실패한다(안전하게 실패하지만 까닭이 모호).

### 1.6 비밀을 다루는 선례
- 저장: Raft의 spec에 평문(원격 토큰 `Remote.token`, VMware 비밀번호 `vmware::Secret` `orbivisor-types/src/vmware.rs:45` — `Debug`는 `<redacted>`, BMC 비밀번호,
  백업 저장소 S3 비밀·암호 키). 노드는 Raft에서 읽는다.
- 가리기: API 보기 함수가 칸을 뺀다(`backup_stores::redact_json` `orbivisor-api/src/backup_stores.rs:110`, `vmware::redact_source_json` `vmware.rs:317`), watch 사건도
  (`orbivisor-api/src/watch.rs:208` `redact`), 설정 이력은 `{"$secret": "set|same|changed|cleared"}`(`orbivisor-types/src/history.rs:333` `secret_paths` — "보기 가림 함수가 빼는 칸을 모두
  담는다(시험이 본다)"), 선언형은 `secret_fields`(`orbivisor-types/src/manifest.rs:322`)·`secretRef` 그대로 둠·대상이 바뀌면 비밀을 다시 달라(`MOVED`,
  `orbivisor-api/src/declarative/kinds/secret.rs`), CLI는 비밀을 인자로 받지 않음(`--password-file`·`--password-stdin`·`--token-file`), OpenAPI `write_only`.
- 명령에 넘기기: IPMI는 인자 대신 환경 변수 `IPMI_PASSWORD`(`orbivisor-types/src/fence.rs:78`).

### 1.7 시험·실험실
- 실제 공유 LVM: `orbivisor-driver/tests/lvm_shared_storage.rs`, `orbivisord/tests/lvm_shared.rs`(기능 `lvm-shared-it`). GitHub 탐침 `linux-kvm`이 targetcli(LIO) 파일 백스토어
  루프백 타깃(**인증 없음** `authentication=0`)·open-iscsi·lvmlockd·sanlock(softdog, host_id 1)으로 공유 VG `oplshared`를 만들어 돌린다(`.github/workflows/ci.yml:441~494`).
- 실험실: svc01·svc02(Rocky 10 aarch64, TCG) — 공유 LUN·lvmlockd 없음. `test-vm`·`sus78`·`s78-*`·`lk78`은 2026-12-14까지 건드리지 않는다.
  계획 90-10의 실험실 나누기(`lab-split.sh`·`lab-join.sh`)는 아직이다(main은 90-1~90-9까지).

## 2. 조사 — 다른 곳은 어떻게 하나 (2026-12-07, 문서 기억 바탕 — 91-1·91-3 첫 일로 다시 확인)

| | vSphere(VMFS) | Proxmox VE 9 | oVirt(블록 도메인) | XCP-ng(LVMoISCSI) | Orbivisor 계획 91 |
|---|---|---|---|---|---|
| 공유 블록 위 자리 | 클러스터 파일 시스템 VMFS(디스크 위 잠금 ATS) | 공유 VG 위 두꺼운 LV(잠금은 PVE 클러스터 잠금, lvmlockd 아님) | VG 위 LV, 잠금 sanlock(SPM·볼륨 임대) | VG 위 LV에 VHD(LVHD) | 공유 VG(lvmlockd + sanlock/dlm) 위 LV — **그대로** |
| CHAP | 단방향·양방향, 어댑터·타깃마다 | 화면 없음 — `iscsid.conf`를 손으로 | 연결마다 CHAP 사용자·비밀(엔진 DB) → VDSM이 노드 기록에 씀 | SR 설정 `chapuser`·`chappassword`(xapi 비밀) | **풀 spec에 CHAP(단방향 + 선택 상호)**, Raft에 두고 노드가 `iscsiadm` 노드 기록에 씀(§4·§5) |
| 스냅샷 | VMDK 델타(sesparse) 사슬 | **9.0 "snapshot-as-volume-chain"(기술 미리 보기)**: 스냅샷마다 LV 하나에 qcow2 겹층, 지금 LV 이름을 스냅샷 이름으로 바꾸고 새 겹층 LV를 만듦, 지우기는 block-commit·stream, 겹층 LV는 가상 크기만큼 미리 잡음 | 외부 qcow2 사슬(LV마다 한 층) | VHD 사슬(쓰지 않는 LV는 실제 크기로 줄임) | **LV 하나 안의 qcow2 내부 스냅샷**, 스냅샷마다 자리를 미리 늘림(§7) |
| 씬 | VMFS 씬 VMDK | 두꺼움만(씬은 LVM-thin — 노드 로컬) | qcow2 LV를 작게 만들고 쓰기 문턱(`block-threshold`) 사건마다 SPM이 늘림 | LVHD 부풀리기·줄이기 | **배열(LUN) 씬 + 게스트 TRIM에 맡김**, VG 과다 할당은 후속(§8) |
| 클러스터 사이 같은 저장소 | 같은 데이터스토어를 두 vCenter가 보면 vMotion이 저장소를 옮기지 않음 | `qm remote-migrate`는 늘 디스크를 옮김 | 저장소 도메인은 한 데이터 센터 것 | 풀(SR)은 한 풀 것 | **같은 VG UUID + sanlock + host_id 겹치지 않음**이면 넘김(§9) |

공통으로 배울 것: (1) CHAP 비밀은 제어부 DB에 두고 노드 기록으로 밀어 넣는다(oVirt·XCP-ng). (2) 공유 블록 위 스냅샷은 모두 **이미지 형식(qcow2·VHD)의 층**으로 한다 —
LVM 자체 스냅샷을 쓰는 곳은 없다(§7.1). (3) 두꺼운 LV 위 이미지 형식은 스냅샷마다 자리를 미리 잡거나(Proxmox) 늘리기 감시를 둔다(oVirt) — 둘 다 값이 있다.

## 3. 목표·목표 아님

### 3.1 목표
1. **CHAP**: `iscsi.chap{user, secret, mutual?{user, secret}}`(쓰기만), 노드가 정적 노드 기록 + 인증 갱신 + 로그인, 인증 실패를 알아볼 글로. 비밀은 보기·watch·이력·선언형·감사·로그에 없다.
2. **여러 포털**: `iscsi.portals`(더 로그인할 포털 목록) — 포털마다 세션, 세션이 둘 이상인데 VG가 multipath 장치 위가 아니면 준비 안 됨. 노드마다 이니시에이터 이름을 보임(타깃 ACL 맞추기).
3. **LV 위 qcow2**: 공유 LVM 볼륨 형식 qcow2(새 볼륨 기본), 만들 때 0 채우기 없음(qcow2는 쓰지 않은 곳을 0으로 읽음), 가져오기·복사·크기 늘리기·마이그레이션·HA 그대로.
4. **스냅샷**: qcow2 공유 LVM 디스크의 VM 스냅샷(메모리 포함)·예약 스냅샷·되돌리기·지우기·스냅샷 트리·볼륨 스냅샷(계획 88)·실행 중 풀 백업·영속 비트맵.
5. **같은 저장소**: 공유 LVM 정체 `lvm-shared://<VG UUID>`(sanlock만), 클러스터 사이 host_id 겹침 검사, fleet 라이브·꺼진 채 옮기기의 활성화 넘기기, 같은 VG로 복사는 409.
6. **씬·TRIM**: 공유 LVM 디스크에 게스트 TRIM 통과(`discard: unmap`), 안내서에 배열 씬 LUN·`issue_discards`.
7. **백업 자리**: 실행 중 공유 LVM VM은 백업 저장소(권함)·qcow2면 백업 풀도. raw의 409 글이 저장소를 가리킴.
8. 표면: API·OpenAPI·CLI·웹(풀 만들기·서랍, 볼륨 형식, 스냅샷 단추)·기능 상수 셋·시험(FakeStorage API, 탐침 `linux-kvm` CHAP·qcow2·스냅샷, 실험실 2노드 + 두 클러스터).

### 3.2 목표 아님
- LVM 자체 스냅샷(두꺼운 COW 스냅샷 LV·공유 VG 안 thin pool) — §7.1에서 거절.
- VG 안 과다 할당(LV를 작게 만들고 쓰는 만큼 늘리기 — oVirt 방식) — 후속(§8.3·§18).
- 공유 LVM 위 연결 복제(겹층 LV + 공유 활성화한 기반 LV), 스냅샷을 지운 뒤 LV 줄이기, raw → qcow2 자리에서 바꾸기 Task — 후속(§11·§18).
- iSCSI 발견 인증(discovery CHAP)·iSNS·iSER·NVMe-oF·FC 존 설정 — 타깃·LUN·VG·잠금 데몬은 지금처럼 관리자가 준비한다.
- dlm 잠금 VG를 두 클러스터가 함께 쓰기(잠금 공간이 corosync 클러스터마다 따로라 안전하지 않음 — §9.2).
- 백업 파일을 공유 LVM 풀에 두기(파일 시스템이 없음 — §10).

## 4. iSCSI 로그인 — CHAP·상호 CHAP·여러 포털 (결정 1)

### 4.1 모양
```jsonc
"backend": {
  "kind": "lvm-shared", "vg": "san",
  "iscsi": {
    "portal": "san-a.lan:3260",                 // 지금과 같음
    "portals": ["10.0.2.9:3260"],               // 새: 더 로그인할 포털(다중 경로), 선택, 최대 7, 겹침 없음
    "target": "iqn.2003-01.org.example:storage",
    "chap": {                                   // 새: 선택
      "user": "node",                           // 1~255바이트, 보이는 ASCII
      "secret": "…",                            // 12~255바이트, 보이는 ASCII(0x21~0x7e) — 쓰기만
      "mutual": { "user": "san", "secret": "…" } // 선택: 타깃이 노드에 자기를 증명(상호 CHAP), 비밀은 단방향 비밀과 달라야 함(RFC 3720)
    }
  }
}
```
- 사용자 이름은 비밀이 아니다(보기에 남음). 비밀 길이 하한 12바이트는 RFC 3720의 권고(96비트)이고 Windows·여러 배열의 하한과 같다. 넘거나 모자라면 400 `invalid_request`.
- 모든 노드가 같은 CHAP 자격을 쓴다(노드마다 다른 자격은 받지 않음 — 타깃 쪽에서 이니시에이터 ACL + 같은 CHAP 사용자가 흔한 모양, oVirt·XCP-ng도 연결마다 하나).

### 4.2 노드 쪽 순서(`orbivisord/src/pools.rs` `iscsi_login` 넓힘)
1. **옛 길 그대로**: `chap`·`portals`가 없으면 지금과 같다(발견 → 로그인, 시험 고정물 그대로).
2. **새 길**(`chap`이나 `portals`가 있으면): 발견(sendtargets) 없이 포털마다 **정적 노드 기록**을 만든다 — `iscsiadm -m node -T T -p P -o new`(있으면 그대로).
   발견을 거르는 까닭: 발견 인증(discovery CHAP)이 따로인 배열이 많고, sendtargets가 닿지 않는 망의 포털까지 돌려주어 로그인이 매번 시간을 넘긴다.
3. **인증 쓰기**: 포털마다 `-o update -n node.session.auth.authmethod -v CHAP`, `…username`·`…password`, 상호면 `…username_in`·`…password_in`(CHAP이 없어지면 `authmethod None`과 칸 비우기).
   노드는 쓴 자격의 SHA-256을 `{data_dir}/iscsi/{풀 id}.applied`(0600)에 적어, 바뀌었을 때만 다시 쓴다(세션이 있어도 — 다음 다시 로그인부터 새 자격).
   **세션을 끊어 새 자격을 강제하지 않는다**(도는 VM의 I/O가 끊긴다). 안내서: 타깃에서 옛·새 비밀을 함께 받을 수 없으면 VM을 옮긴 노드부터 하나씩 `orbivisorctl node maintenance`.
4. **로그인**: 타깃의 세션 수 < 포털 수면 포털마다 `-m node -T T -p P --login`(종료 코드 15 "세션 있음"은 성공). 그 뒤 `udevadm settle`.
   종료 코드 24(`ISCSI_ERR_LOGIN_AUTH_FAILED`)는 `"iscsi login to P failed: CHAP authentication rejected (check the chap user and secret on the target)"`.
5. **다중 경로 지킴**: 타깃 세션이 둘 이상인데 VG의 PV가 dm 장치가 아니면(계획 52 `pv_paths` 재사용 — multipathd가 없거나 그 LUN을 묶지 않음) 준비 안 됨
   `"multiple iscsi sessions to T but volume group V is not on a multipath device; configure multipathd"` — 같은 PV를 두 경로로 따로 보면 LVM이 장치를 섞어 쓸 수 있어서.
6. **상태**: `PoolState.iscsi: Option<IscsiState{initiator, sessions}>` — 이니시에이터 이름(`/etc/iscsi/initiatorname.iscsi`의 `InitiatorName=`)과 그 타깃의 세션 수.
   웹 풀 서랍·`pool get`이 노드마다 보인다(타깃 ACL을 맞출 때 쓰고, 경로가 빠지면 보인다 — 경로 경보는 계획 52 HA 검사가 이미 한다).

### 4.3 비밀을 명령에 넘기기
- open-iscsi는 노드 기록의 비밀을 인자(`-v`)로만 받는다(환경 변수·표준 입력 길이 없음). libvirt iSCSI 풀도 같은 길(`iscsiadm --op update -n node.session.auth.password -v`)이다.
  그래서 비밀이 `iscsiadm`이 도는 짧은 동안 그 노드의 `/proc/<pid>/cmdline`에 보인다 — 하이퍼바이저 노드의 로컬 계정이 볼 수 있는 창이다. 받아들인다(§17), 대신:
  - 쓰기는 자격이 바뀌었을 때만(3번 — 15초마다 쓰지 않음), 명령의 오류 글은 stderr 첫 줄만이고 **인자를 글에 넣지 않는다**(지금 `failure()` `pools.rs:422`와 같음 — 시험이 비밀이 글·로그에 없음을 본다).
  - 노드 기록 파일(`/etc/iscsi/nodes/…`)은 open-iscsi가 root 0600으로 둔다(우리가 바꾸지 않음). `iscsiadm -m node -o show`는 비밀을 `********`로 가린다.
- 거절: 전역 `iscsid.conf`에 비밀 쓰기(Proxmox 손 설정 길) — 타깃마다 다른 자격을 담지 못하고 다른 풀·관리자 설정을 덮는다.

### 4.4 바꾸기
- `PATCH /storage-pools/{key}`에 `iscsi_chap`(통째 바꾸기 — 비밀 포함, 또는 `null`로 끄기)·`iscsi_portals`(목록 바꾸기). 포털(`portal`)·타깃·VG는 지금처럼 바꾸지 않는다(다른 LUN이 됨).
  권한은 풀 만들기와 같은 루트 `cluster.admin`(노드가 그 자격으로 외부 장치에 붙는다 — `require_host_admin`).
- 포털을 목록에서 빼도 그 세션을 끊지 않는다(로그아웃은 하지 않는 지금 규칙과 같음 — 안내서에 손으로 `iscsiadm -m node -T T -p P --logout`).

## 5. 비밀 다루기 (결정 2)
- **자리**: 풀 spec 안(`IscsiChap.secret: Secret`, `mutual.secret: Secret`) — Raft에 평문, 다른 모든 비밀과 같다. 따로 둔 비밀 저장소나 노드 로컬 파일로 나누지 않는다
  (노드가 늘 읽어야 하고, 새 노드가 들어오면 Raft에서 받아야 한다 — 선례 §1.6). `Secret`(`vmware.rs:45`)을 `orbivisor-types`의 공용 자리(`secret.rs`)로 옮겨 함께 쓴다(옛 경로는 다시 내보냄).
- **가리기 — 빠짐없이**:
  - API 보기(`GET /storage-pools`·`/{key}`·만들기·바꾸기 응답): `backend.iscsi.chap.secret`·`…mutual.secret`을 뺀 보기(`pools::redact_json` — 백업 저장소 보기와 같은 꼴).
    `chap`이 있으면 비밀이 있다는 뜻(만들 때 비밀이 필수)이라 `has_secret` 같은 칸을 따로 두지 않는다.
  - watch 사건(`watch.rs:208` `redact`의 종류별 가지에 `StoragePool`), 설정 이력 `secret_paths(Kind::StoragePool)`(`$secret` 표시 — "보기 가림 함수가 빼는 칸 = 이력의 비밀 칸" 시험이 본다),
    선언형 `secret_fields(StoragePool)` = `backend.iscsi.chap.secret`·`backend.iscsi.chap.mutual.secret` + `secretRef` 그대로 둠 + **포털·타깃이 바뀌면 비밀을 다시 달라**(계획 82 리뷰 1 B1 규칙,
    `restore_kept_if`), CLI `secretFrom` 허용 칸, AI 도우미 가리기 규칙(`orbivisor-api/src/ai/redact.rs` — 도구가 풀 보기를 읽으므로 보기 가림으로 충분한지 시험), 감사(요청 본문은 남기지 않음 — 그대로),
    `Debug`(`Secret`), OpenAPI `write_only`, `schema.d.ts`.
  - fleet 인벤토리·중계: 원격 쪽 API 보기를 거치므로 원격이 가린다(바뀜 없음). Raft 스냅샷·클러스터 백업 파일은 지금 비밀들과 같은 취급(바뀜 없음).
- 거절: 비밀을 Raft에 암호화해 두기(키를 어디에 둘지가 같은 문제 — 클러스터 전체 비밀 봉인은 따로 할 일이고 CHAP만 다르게 하지 않음). 거절: 노드마다 손으로 넣는 비밀 파일(새 노드가 들어올 때 빠짐).

## 6. LV 위 qcow2 — 형식 넓힘 (결정 3)

### 6.1 모양
- 공유 LVM 볼륨이 `format: qcow2`도 된다. LV 이름은 그대로 `opl-{id}`, QEMU는 `host_device` 위 `qcow2`(두 층 — 지금 구조 그대로).
- **만들기**: 크기 = `qemu-img measure -O qcow2 --size <가상> -o cluster_size=128k,extended_l2=on`의 "fully allocated" + 여유(max(64 MiB, 0.5 %))를 1 MiB로 올림 →
  `lvcreate -an -Zn -Wn` → 이 노드 배타 활성화 → `qemu-img create -f qcow2 -o cluster_size=128k,extended_l2=on,preallocation=off <장치> <가상>` → 끔.
  **0 채우기 없음**: qcow2는 L2가 가리키지 않는 곳(과 extended L2의 쓰지 않은 subcluster)을 늘 0으로 읽으므로 LV에 남은 옛 데이터를 게스트가 볼 수 없다.
  `preallocation=metadata`는 쓰지 않는다 — 블록 장치에서 미리 잡은 데이터 클러스터가 0 표시 없이 옛 내용을 가리킬 수 있어서(91-2 첫 일: 옛 무늬를 LV에 쓴 뒤 만들어 0만 읽힘을 실제로 확인).
  가상 크기는 LV 태그 `opl-vsize-<바이트>`에도 적는다(`volume_info`가 활성화 없이 답하게 — `opl-zero-from-`과 같은 꼴).
- `cluster_size=128k,extended_l2=on`(subcluster 4 KiB): 큰 클러스터로 메타데이터를 줄이고 작은 쓰기의 COW 증폭을 subcluster로 막는다(Proxmox 9의 qcow2-on-LVM 기본값과 같은 생각).
- 가져오기·복사 대상: 위처럼 만든 뒤 `qemu-img convert -n -O qcow2 --target-is-zero`. 복사 원본: 배타 활성화한 장치를 `qcow2`로 읽음(`volume_source`).
- 크기 늘리기: LV를 새 크기 몫으로 `lvextend`(0 채우기 없음 — qcow2는 새 자리를 0으로 읽음) → 꺼졌으면 `qemu-img resize`, 켜졌으면 VM 노드에서 QMP `block_resize`(형식 노드).
  늘린 LV 몫은 §7.3의 예약 셈을 따른다.
- **raw는 그대로**(0 채우기·태그 다시 하기 포함). 성능이 가장 중요하거나 스냅샷이 필요 없는 디스크용.
- **기본 형식**: 공유 LVM 풀에서 형식을 생략하면 **qcow2**(모든 노드가 `lvm-shared-qcow2`를 알 때 — 아니면 지금처럼 raw). 주인 물음 2.

### 6.2 "블록 풀 = raw" 가정 걷어내기
- 순수 함수 `pool_formats(backend) -> &[ImageFormat]`·`default_pool_format(backend, features)`(`orbivisor-types/src/storage.rs`)로 모으고, §1.4의 30곳이 이것을 쓴다.
  "블록 장치인가"(`DiskKind::Block`·`host_device`)와 "raw만인가"를 나눈다 — 공유 LVM은 블록 장치 + 두 형식.
- 드라이버: `disk_location_in`의 공유 LVM 가지에서 `require_shared_raw` 대신 형식을 받음, `LvmSharedStorage::target`이 두 형식, `volumes_in_use`의 형식 기본값(raw)은 기록의 형식.
- VM 디스크 장치: 공유 LVM 디스크(두 형식)에 `discard: unmap`(§8.2). 다른 풀은 바뀌지 않는다(고정물 그대로).

### 6.3 활성화·마이그레이션·HA는 그대로
- qcow2든 raw든 LV 하나를 켜고 끄는 규칙은 같다. 라이브 마이그레이션은 NFS 위 qcow2처럼 QEMU가 받는 쪽 이미지를 비활성으로 열고 넘겨받을 때 연다 — 공유 활성화 동안 두 QEMU가
  함께 쓰지 않는다(계획 20 §3). HA로 다른 노드에서 켜면 qcow2의 영속 비트맵이 inconsistent일 수 있어 지금 qcow2 규칙대로 지운다(다음 백업 전체).
- 노드가 죽으면 sanlock 임대가 끝날 때까지 그 LV를 다른 노드가 켜지 못하는 것도 같다.

## 7. 공유 LVM 스냅샷 (결정 4)

### 7.1 후보
| 안 | 어떻게 | 막히는 것 | 판단 |
|---|---|---|---|
| (a) LVM 두꺼운 스냅샷 | `lvcreate -s -L <COW 크기>` | lvmlockd 공유 VG에서 원본과 스냅샷은 **배타 활성화로만** 켤 수 있다 — 라이브 마이그레이션의 공유 활성화(`-asy`)가 안 되어 스냅샷이 있는 VM은 옮기지 못함. COW 자리가 차면 스냅샷이 깨짐(무효), 원본 쓰기마다 복사(느려짐), 되돌리기는 `lvconvert --merge`(원본을 끌 때까지 미뤄짐), 메모리 상태 없음 | 거절 |
| (b) 공유 VG 안 thin pool | `lvcreate -T` 공유 VG | lvmlockd는 thin pool과 그 안 thin LV를 **한 노드에서만** 켬 — 풀 전체가 한 노드에 묶여 공유 풀이 아니게 됨 | 거절 |
| (c) qcow2 외부 사슬(LV마다 한 층) — Proxmox 9 "snapshot-as-volume-chain"·oVirt | 스냅샷마다 지금 LV 이름을 바꾸고 그 위 겹층 LV(qcow2, backing)를 새로 만듦, 켜졌으면 QMP `blockdev-snapshot`, 지우기는 `block-commit`/`block-stream`, 되돌리기는 윗층 버리고 새 겹층 | 디스크 하나가 LV 여럿 — 활성화·공유 넘기기·정리·HA·fleet 넘기기가 모두 사슬 단위로 바뀜. Orbivisor에 없는 새 사슬 모델(연결 복제도 1단뿐), 가운데 스냅샷 지우기는 데이터를 옮기는 긴 작업. 장점: 지운 스냅샷 LV의 자리가 VG로 돌아감 | 후속 후보 |
| (d) **qcow2 내부 스냅샷(LV 하나)** | LV 위 qcow2(§6) 안의 내부 스냅샷 — 파일 풀 qcow2와 **같은 코드 길**(켜졌으면 QMP, 꺼졌으면 `qemu-img snapshot`), 스냅샷 전에 LV를 예약만큼 늘림 | 내부 스냅샷이 쓰는 자리를 LV가 미리 가져야 함(§7.3), 지운 스냅샷 자리는 qcow2 안에서 다시 쓰이지만 LV는 줄지 않음 | **채택** |
| (e) 배열 스냅샷(공급자 API) | 배열마다 다른 API | 공급자마다 따로, LUN 통째(VM 단위 아님) | 거절 |

### 7.2 채택 — (d) "LV 하나 안의 qcow2 내부 스냅샷"
- **지금 길을 그대로 탄다**: `pool_kind_supports_snapshots(LvmShared, Qcow2) = true`, `block_snapshot_kind`는 `None`(블록 스냅샷이 아니라 qcow2 내부 스냅샷 방식) —
  그래서 dir·NFS qcow2 디스크와 공유 LVM qcow2 디스크가 섞인 VM도 한 스냅샷이 된다. 메모리 스냅샷(`snapshot-save`), 디스크만 스냅샷(`blockdev-snapshot-internal-sync` 묶음 + 게스트 얼리기),
  예약 스냅샷, 스냅샷 트리(부모), 되돌리기(`qemu-img snapshot -a`·메모리면 `snapshot-load`), 지우기(켜졌으면 QMP `snapshot-delete`), 볼륨 스냅샷(계획 88 — 켜진 VM 디스크 하나 내부 스냅샷),
  스냅샷에서 볼륨 만들기(`convert -l snapshot.name=`), 실행 중 **풀 백업**의 임시 스냅샷이 모두 같은 함수다.
- 공유 LVM raw 디스크는 지금처럼 409 `snapshot_unsupported` — 글에 "qcow2 디스크로 바꾸면 스냅샷이 된다(§11)"를 더함.
- 드라이버 몫(`LvmSharedStorage`): `supports_snapshots(_, Qcow2) = true`, `snapshot_create|revert|delete|tags`(꺼진 볼륨 — 작업 노드가 배타 활성화 → `qemu-img snapshot` → 끔;
  다른 노드가 켜 두었으면 지금처럼 일시 오류), `volume_source(tag)`(스냅샷에서 읽기). 파일 풀의 `qemu-img snapshot` 몸(`storage.rs:1905~1960`)을 경로 대신 장치로 부르게 나눈다.
- 거절 (c)의 까닭 요약: 이득(스냅샷 지우면 자리 돌려받음)에 비해 활성화·마이그레이션·HA·fleet·정리의 단위가 모두 바뀌고, Proxmox도 아직 기술 미리 보기다. (d)로 시작하고 자리 돌려받기는
  꺼진 VM의 "다시 쓰기(줄이기)" Task로 메운다(후속 §18).

### 7.3 자리 예약 — 스냅샷이 쓰기를 막지 않게
- 두꺼운 LV는 스스로 자라지 않는다. 내부 스냅샷 뒤 게스트가 모든 블록을 다시 쓰면 qcow2는 가상 크기만큼 새 클러스터를 더 쓴다. 자리가 없으면 쓰기가 `ENOSPC`로 실패하고
  QEMU는 VM을 멈춘다(`werror` 기본 `enospc`→멈춤 — 데이터는 깨지지 않지만 VM이 멈춤). 그래서 **스냅샷 전에 최악 몫을 LV에 미리 더한다**:
  `LV 크기 ≥ M × (1 + n) + V + 여유` — M = 위의 "fully allocated"(가상 크기 + 메타데이터), n = 만들고 나서의 내부 스냅샷 수(VM 스냅샷 + 볼륨 스냅샷 + 백업 임시 스냅샷),
  V = 메모리 스냅샷이면 메모리 크기(첫 디스크에만 — `vmstate`는 첫 디스크에 든다), 여유 = max(64 MiB, 0.5 %). 순수 함수 `snapshot_reserve(…)`(`orbivisor-types/src/storage.rs`).
- **늘리기만 한다**: 스냅샷을 지워도 LV를 줄이지 않는다(qcow2 안에서 그 자리를 다시 씀). 다음 스냅샷은 공식이 지금 LV보다 크면 그 차이만 늘린다.
- **어디서**: 켜진 VM이면 스냅샷 Task가 도는 VM 노드(배타 활성화를 쥔 노드만 `lvextend`가 된다 — 실행 중 크기 늘리기와 같은 자리), 꺼졌으면 작업 노드.
  `lvextend` 뒤 도는 QEMU가 처음 연 길이를 넘어 쓰는지는 **91-2 첫 일의 QEMU 탐침**으로 확인한다(oVirt가 기대는 동작 — qcow2가 파일 노드 끝 너머에 쓰고 장치가 그만큼 있으면 됨).
  안 되면 켜진 VM의 예약 늘리기 뒤 파일 노드를 `blockdev-reopen`으로 다시 열고, 그것도 안 되면 켜진 VM의 스냅샷은 "예약이 이미 있으면만"(꺼진 채 늘림)으로 줄인다.
- **미리 막기**: API가 스냅샷 요청 때 VG 남은 공간(노드 상태 `available_bytes`) < 늘릴 몫 합이면 507 `insufficient_storage`("snapshot needs N GiB more in volume group V"),
  미리 보기·웹 대화상자에 "이 스냅샷은 VG에서 N GiB를 더 잡습니다"를 보인다. 예약 스냅샷은 실패를 기록하고 경보(지금 예약 실패 길).
- 비용을 숨기지 않는다: 100 GiB 디스크에 스냅샷 셋이면 LV ≈ 400 GiB+. Proxmox 9 사슬(층마다 가상 크기 LV)과 같은 값이다. 배열이 씬 LUN이면 실제 배열 자리는 쓴 만큼만 든다(§8).
- 안전망: 셈이 틀려 `ENOSPC`로 멈춘 VM은 지금 "스스로 멈춘 VM"으로 보이고(`snapshot.rs:637` 규칙), 경보 `vm_io_error`가 있으면 그것, 없으면 VM 상태 글
  "disk N ran out of space in volume group V"로 알린다(91-3이 QMP `BLOCK_IO_ERROR`의 `nospace`를 읽음). 자동으로 늘려 이어 돌리기는 후속(씬과 같은 기구 §18).

### 7.4 백업·비트맵과 함께
- 실행 중 **백업 풀** 백업: qcow2 공유 LVM 디스크는 임시 내부 스냅샷 길이 그대로 된다(예약도 같은 공식 — 임시 스냅샷 하나 몫). raw 디스크는 지금처럼 409 `vm_running` + 글 "use a backup store".
- **백업 저장소**: 바뀜 없음(fleecing). qcow2면 영속 비트맵이 qcow2 안에 남아 VM을 다시 켜도 증분이 이어진다(raw보다 나음).
- 복원 대상이 공유 LVM이면 기본 형식(§6.1).

### 7.5 마이그레이션·fleet·HA와 스냅샷
- 내부 스냅샷은 이미지 안에 있으므로 공유 LVM 디스크의 라이브 마이그레이션(클러스터 안)은 스냅샷이 있어도 된다(지금 NFS qcow2와 같음).
- 계획 90 fleet은 스냅샷이 있는 VM을 막는다(§8.12 그대로). 같은 저장소 모드(§9)에서 스냅샷을 함께 넘기는 것은 후속(스냅샷 기록·메모리 파일·TPM 사본을 함께 옮겨야 함).

## 8. 씬·0 채우기·TRIM (결정 5)

### 8.1 판단
- "씬"에는 두 층이 있다: **배열(LUN)의 씬**(배열이 쓴 블록만 잡음)과 **VG 안 과다 할당**(LV를 작게 만들고 쓰는 만큼 늘림).
- 지금 raw 만들기의 `blkdiscard -z`는 WRITE ZEROES로 내려가 배열이 씬 LUN이면 대개 UNMAP으로 처리되지만, 오프로드가 없는 배열에서는 크기만큼 0을 실제로 쓴다 — 그러면 배열 씬이 깨지고 오래 걸린다.
- **채택**: qcow2(새 기본)는 0 채우기가 없고 쓴 만큼만 배열에 닿는다 → 배열 씬 LUN이면 실제 자리는 게스트가 쓴 만큼. LV(VG 자리)는 두껍게 잡는다 — VG가 넘치는 새 실패 모드를 만들지 않는다.

### 8.2 게스트 TRIM 통과
- 공유 LVM 디스크(두 형식)의 형식·파일 노드에 `discard: unmap` — 게스트 TRIM이 qcow2 안 클러스터를 비우고(다시 쓸 자리) LV에 BLKDISCARD로 내려가 배열이 UNMAP한다.
  `detect-zeroes`는 켜지 않는다(CPU 값).
- 안내서: 배열 씬 LUN 권장, `lvm.conf`의 `issue_discards = 1`(LV를 지울 때 배열에 돌려줌 — 관리자 선택), 게스트 `fstrim` 타이머.

### 8.3 거절·후속 — VG 안 과다 할당(oVirt 방식)
- LV를 작게 만들고 QEMU 쓰기 문턱 사건(`block-set-write-threshold`)마다 VM 노드가 `lvextend`. VG가 차면 VM이 멈추는 새 실패 모드, 감시·경보·마이그레이션 중 늘리기 경합,
  배타 활성화를 쥔 노드만 늘릴 수 있는 제약(노드가 바쁘거나 Raft와 끊기면 못 늘림)이 든다. 배열 씬으로 실제 자리 절약은 대부분 얻으므로 후속으로 둔다(§18 — 같은 기구가 §7.3 안전망의
  "멈춘 VM 늘려 이어 돌리기"도 준다).

## 9. 클러스터 사이 같은 저장소 (결정 6)

### 9.1 지금 잠금의 성질
- lvmlockd + **sanlock**: 잠금 공간이 **VG 안**(`lvmlock` LV의 임대)에 있다. 같은 VG를 보는 모든 호스트가 같은 잠금 공간에 든다 — 어느 Orbivisor 클러스터 소속인지와 상관없다.
  LV 배타 활성화·VG 메타데이터 잠금이 두 클러스터 사이에서도 그대로 지켜진다. 조건은 **host_id(1~2000)가 같은 VG를 보는 모든 호스트에서 서로 다른 것**.
  sanlock은 delta lease로 같은 host_id의 두 번째 참여를 알아채 거절한다(잠금 시작 실패) — 91-4 첫 일로 탐침·실험실에서 확인한다.
- lvmlockd + **dlm**: 잠금 공간이 corosync 클러스터마다 따로다. 두 corosync 클러스터가 같은 VG를 보면 서로의 잠금을 모른다 — **함께 쓰면 안 된다**.

### 9.2 정체 규칙
- 노드가 풀을 확인할 때 `vgs -o vg_uuid,vg_lock_type`과 `lvmconfig --typeconfig current local/host_id`를 읽어 `PoolState.shared_vg{uuid, lock_type, host_id}`에 적는다(선택 칸).
- `pool_identity(LvmShared, …)` = `lvm-shared://<VG UUID>` — **잠금 종류가 `sanlock`일 때만**(dlm·모름이면 정체 없음 = 늘 복사). UUID는 LVM 꼴 그대로(대소문자 구분 — 바꾸지 않음).
- IQN·LUN·WWN은 정체로 쓰지 않는다: 같은 LUN이 포털·경로마다 다른 이름으로 보이고 FC에는 IQN이 없으며, 한 LUN을 다시 만들면(같은 WWN에 새 VG) 다른 내용이 된다. VG UUID가 내용(LVM 메타데이터)의 정체다.

### 9.3 안전 조건(대상 `fleet_incoming.rs` 예약 검사 5번을 넓힘)
1. 정체가 같다 + 서로 등록한 클러스터(계획 90 §13 그대로).
2. **host_id 겹침 없음**: 원본이 예약 요청의 디스크마다 `lock_host_ids`(그 풀을 준비한 원본 노드들의 host_id)를 보내고, 대상은 자기 노드들의 host_id와 겹치면
   409 `lock_host_conflict`("host_id 3 is used by nodes in both clusters; give every host that sees volume group V its own host_id"). 원본도 미리 보기에서 같은 검사.
3. 두 클러스터 모두 기능 `lvm-shared-identity`(로컬 `require_feature`, 원격은 `GET /cluster/features` — 없으면 계획 90의 409 `remote_upgrading`).
4. **같은 VG로 복사 막기**: 정체는 같은데 1~3 가운데 하나가 안 되어 복사가 되려 하면(같은 VG에 같은 이름 LV를 만들게 됨) 409 `same_volume_group`
   ("both clusters see volume group V; copying into it would collide — fix: …"). 지금의 모호한 `VolumeExists` 실패를 미리 보기의 분명한 까닭으로 바꾼다.
   원본이 91 전 판이라 `lock_host_ids`가 없으면 대상은 2를 확인할 수 없으므로 같은 409.

### 9.4 활성화 넘기기(라이브)
- 클러스터 안 라이브 마이그레이션과 같은 순서를 fleet Task에 넣는다: S가 `share_volume`(배타 → 공유) → T가 받는 QEMU를 띄우기 전에 `share_volume`(공유로 켬) → 메모리·확정 →
  T reconciler가 `exclusive_volume`(다른 쪽이 끌 때까지 일시 오류로 다시) / S 정리가 `deactivate_volume`(**지우지 않음** — 계획 90 `handed_over` 규칙 그대로).
  되돌리기: T가 끄고 S가 `exclusive_volume`.
- 파일: `orbivisor-api/src/tasks/fleet_migrate.rs`(S 순서·정리·되돌리기), `orbivisor-api/src/incoming.rs`·`tasks/fleet_receive.rs`(T 통로 모드의 공유 켜기), `fleet_commit.rs`(확정 뒤 배타).
- 꺼진 채 옮기기(`vm-fleet-move`): 디스크가 꺼져 있으므로 넘길 활성화가 없다 — 기록만 넘기고 B가 켤 때 배타 활성화.
- 남은 활성화 정리(`volumes_in_use`)가 `incoming` VM의 디스크를 쓰는 중으로 셈(T에서 확정 전 공유로 켠 LV를 끄지 않게) — 시험으로 고정.

### 9.5 두 클러스터가 같은 VG를 쓸 때 지킬 것
- 어느 쪽도 "모르는 `opl-` LV"를 지우지 않는다(§1.3 — 지금 그런 길이 없음, 고정 시험으로 지킴: `LvmSharedStorage`가 기록 없는 LV에 `lvremove`를 부르는 길이 없음).
- 남은 활성화 정리는 **이 호스트에서 켜진** LV만 보므로 다른 클러스터의 LV를 건드리지 않는다.
- 용량: 두 클러스터가 같은 VG 남은 공간을 각자 본다(fleet 개요에서 두 번 셈 — 풀 줄에 "같은 저장소" 표시로 알림).

### 9.6 클러스터 안 host_id 겹침
- 한 클러스터 안 두 노드가 같은 풀에 같은 host_id를 알리면 풀 서랍·`pool get`에 경고, 경보 조건 `pool_lock_host_conflict`(안전망 기본 규칙 — 계획 79). 준비 판정은 sanlock 자체 거절(§9.1)에 맡긴다
  (91-4 첫 일에서 sanlock이 거절하지 않음이 보이면 두 번째 노드를 준비 안 됨으로 — 그때 이 문서를 고침).

## 10. 백업 보관 위치 (결정 7)
- **권함: 백업 저장소**(계획 68 — 노드 로컬 디렉터리·NFS·S3). fleecing이라 공유 LVM VM(두 형식)이 실행 중에도 멈추지 않고 백업된다.
- **백업 풀**(dir·NFS): qcow2 공유 LVM 디스크는 실행 중에도(임시 내부 스냅샷), raw는 꺼서만(지금 409 글에 저장소 안내를 더함).
- 공유 LVM 풀 자체를 백업 풀로 쓰지 않는다(`backups`는 dir·NFS만 — 파일 시스템이 필요, 그대로). 같은 SAN에 백업을 두면 같은 장애에 함께 잃는다는 안내.
- fleece 파일은 VM 상태 디렉터리(노드 로컬 디스크)에 쌓인다 — 공유 LVM만 큰 노드는 `{data_dir}`를 넉넉한 곳에 두라는 안내(fleece를 VG의 임시 LV에 두기는 후속 §18).

## 11. raw → qcow2 바꾸기
- 새 Task 없이 지금 기능으로: 꺼진 VM에서 `orbivisorctl volume create db-q --from-volume db --format qcow2`(같은 풀 전체 복사 — 계획 88) → 디스크 바꿔 끼우기(`vm disk detach|attach`) →
  옛 볼륨 지우기. 안내서에 순서 그대로. 웹은 볼륨 서랍의 "qcow2로 복사" 단추가 같은 요청을 보낸다(91-5).
- 자리에서 바꾸기(같은 LV 이름·VM 손대지 않음)는 후속(§18).

## 12. API·CLI 요약
| 바뀜 | 내용 |
|---|---|
| `StoragePoolSpec.backend` `lvm-shared.iscsi` | `portals[]`·`chap{user, secret(쓰기만), mutual?{user, secret}}` — 기능 `iscsi-chap` |
| `PATCH /storage-pools/{key}` | `iscsi_chap`(통째·`null`)·`iscsi_portals` — 루트 `cluster.admin` |
| `PoolState` | `iscsi{initiator, sessions}`·`shared_vg{uuid, lock_type, host_id}`(선택 칸) |
| 볼륨 | 공유 LVM `format: qcow2`(기본 — 기능 `lvm-shared-qcow2`), 409 `snapshot_unsupported` 글 바뀜 |
| 스냅샷 | 공유 LVM qcow2 디스크 됨, 507 `insufficient_storage`(예약 모자람), 미리 보기의 `reserve_bytes` |
| fleet | `FleetIncomingRequest.disks[].lock_host_ids`(선택), 409 `lock_host_conflict`·`same_volume_group`, 기능 `lvm-shared-identity` |
| 경보 조건 | `pool_lock_host_conflict`(안전망) |
| CLI | `pool create … --iscsi-portal P [--iscsi-extra-portal P2 …] --iscsi-target T [--chap-user U --chap-secret-file F\|--chap-secret-stdin] [--mutual-chap-user U --mutual-chap-secret-file F]`, `pool set POOL --chap-user … \| --no-chap \| --iscsi-extra-portal …`, `pool get`에 노드별 이니시에이터·세션·VG UUID·잠금·host_id, `volume create --format qcow2`(공유 LVM 기본) |

## 13. 웹
- 풀 만들기(`PoolsPage.tsx`): iSCSI 아래 "추가 포털"(칩 목록), "CHAP 인증" 접기(사용자·비밀 — 비밀 칸은 보이지 않게·복사 안 됨, "상호 CHAP" 체크).
- 풀 서랍 설정 탭: CHAP "설정됨/없음" + 바꾸기·끄기(확인 대화상자 — "세션은 끊지 않습니다"), 추가 포털 고치기. 노드 탭: 노드마다 이니시에이터 이름(복사 단추)·세션 수·VG UUID·잠금·host_id,
  host_id 겹침 띠.
- 볼륨 만들기: 공유 LVM이면 형식 고르기(qcow2 기본 + "스냅샷 됨·만들기 곧바로", raw "스냅샷 없음·조금 빠름"). 볼륨 서랍 "qcow2로 복사"(§11).
- 스냅샷(`web/src/vms/VmSnapshots.tsx`): qcow2 공유 LVM이면 단추가 열리고 대화상자가 "VG에서 N GiB 더 잡음"(서버 미리 보기)을 보임. raw면 지금 이유 + "qcow2로 바꾸면 됨".
- fleet 옮기기 대화상자: 공유 LVM도 "같은 저장소 — 복사 없음" 칩(계획 90-9 그대로), `lock_host_conflict`·`same_volume_group` 글.
- 첫 화면 묶음: 늘지 않는다(풀·볼륨·스냅샷 화면 조각 안).

## 14. 권한·보안
- 새 권한 없음. 풀 만들기·CHAP 바꾸기 루트 `cluster.admin`, 스냅샷은 지금 VM 권한, fleet은 계획 90 그대로.
- CHAP 비밀: §5. 상호 CHAP은 노드가 가짜 타깃에 붙는 것(가짜 LUN — VG 메타데이터·sanlock 임대를 속일 수 있음)을 막는다 — 안내서가 권함.
- qcow2 0 채우기 없음의 안전: §6.1(쓰지 않은 곳은 0으로 읽음, `preallocation=off`) — 시험이 옛 무늬를 쓴 LV에서 0만 읽힘을 본다.
- 두 클러스터가 같은 VG: §9.3·§9.5.

## 15. 판·호환·업그레이드

### 15.1 기능 상수(`FEATURES` 끝, 이 차례)
- **`iscsi-chap`**: `iscsi.chap`·`iscsi.portals`, PATCH 두 칸. `PoolBackend`·`IscsiTarget`이 `deny_unknown_fields`라 옛 노드는 새 칸이 든 풀을 풀지 못한다 —
  모든 노드가 알 때만 받음(409 `cluster_upgrading`). 새 칸은 `skip_serializing_if`로 없을 때 지금 바이트 그대로.
- **`lvm-shared-qcow2`**: 공유 LVM qcow2 볼륨 만들기·가져오기·복사 대상·기본 형식, 그 디스크의 스냅샷. 옛 노드는 그런 디스크를 `require_shared_raw`로 거절해 VM을 켜지 못한다
  (깨뜨리지는 않음) — 모든 노드가 알 때만 만든다.
- **`lvm-shared-identity`**: `PoolState.shared_vg`·`pool_identity` 공유 LVM·fleet `lock_host_ids`·409 둘·경보 조건. 노드 상태의 선택 칸은 옛 노드가 버린다.
  fleet 같은 저장소 모드는 두 클러스터 모두 알아야 한다(§9.3).

### 15.2 data-format
- `data-format.txt`: 91-1(풀 spec 새 칸 — 기능 `iscsi-chap` 뒤, 섞인 판에서 쓰이지 않음, 쓴 뒤 옛 판으로 되돌리기는 지원하지 않음 → 같은 번호 1), 91-2(저장 자료형 바뀜 없음 —
  형식 값은 있던 `qcow2`, 응답·미리 보기만), 91-4(`PoolState` 선택 칸·fleet 요청 선택 칸·경보 조건 — 같은 번호 1). 단계마다 지문 한 줄 + 판단 주석.

### 15.3 업그레이드 중
- 롤링 업그레이드 동안 새 칸은 409, 공유 LVM 기본 형식은 raw로 남는다(기능이 모일 때까지). 옛 노드가 있는 동안 qcow2 공유 LVM VM을 그 노드로 옮기기·HA는 배치가 걸러낸다
  (`pool_usable_on`에 "그 노드가 `lvm-shared-qcow2`를 앎"을 더함 — 섞인 판 시험).

## 16. 시험

| 층 | 무엇 | 어디서 |
|---|---|---|
| Rust 단위 | 풀 칸 검사 표(CHAP 길이·문자·상호 비밀 같음 400·포털 겹침·8개 넘음), `deny_unknown_fields` 왕복(옛 모양 바이트 그대로), 비밀 가림(보기·watch·이력 `$secret`·선언형 KEEP/MOVED·`Debug`), `iscsiadm` 인자 고정물(옛 길 그대로·정적 기록·인증 쓰기·로그인·종료 코드 15·24), 비밀이 오류 글·로그에 없음, 적용 해시 바뀔 때만 쓰기, 다중 세션 + dm 아님 → 준비 안 됨, `pool_formats`·기본 형식 표, `snapshot_reserve` 표(메모리·첫 디스크만·늘리기만), 가짜 `LvmOps` 차례(qcow2 만들기에 0 채우기 없음·`opl-vsize` 태그·스냅샷 전 `lvextend`·지운 뒤 줄이지 않음), `pool_identity` 공유 LVM(sanlock만·dlm 없음), host_id 겹침 판정, 같은 VG 복사 막기, `volumes_in_use`에 `incoming`, **기록 없는 LV를 지우는 길 없음** | 이 Mac·svc01 |
| Rust API(FakeStorage — CI `check`에 qemu-img 없음) | CHAP 풀 만들기·viewer 보기에 비밀 없음·watch·이력·PATCH 통째/끄기·권한(operator 403)·섞인 판 409, 공유 LVM qcow2 볼륨 기본 형식(기능 있음/없음), 스냅샷 허용(qcow2)·409(raw)·507 예약 모자람·미리 보기 `reserve_bytes`, 실행 중 풀 백업 qcow2 됨·raw 409 글, fleet 두 `Env`(가짜 정체 같음 → Shared, host_id 겹침 409, dlm → 복사 → `same_volume_group` 409, 옛 원본(칸 없음) 409, 활성화 넘기기 차례 — 가짜 저장소 기록), 경보 조건 | 이 Mac·svc01 일반 시험 |
| 드라이버·노드 실제(`lvm-shared-it`) | LIO 타깃에 **CHAP + 상호 CHAP**(targetcli `set auth userid/password/mutual_userid/mutual_password`, `authentication=1`) → orbivisord 로그인·틀린 비밀 → 인증 실패 글 → 고치면 준비, 포털 둘(루프백 두 주소) + multipathd 없음 → 준비 안 됨, qcow2 볼륨: 옛 무늬를 쓴 LV에서 만들어 0만 읽힘, VM(UEFI 표식) 스냅샷 디스크만·메모리·되돌리기·지우기·예약 늘어남, `lvextend` 뒤 도는 QEMU가 늘린 곳에 씀(91-2 첫 일 탐침), 실행 중 풀 백업·저장소 백업·증분 이어짐(다시 켠 뒤), TRIM이 LV에 내려감(`qemu-io discard` 뒤 qcow2 `map`) | GitHub 탐침 `linux-kvm`(x86, root) |
| `fleet-it`(계획 90 틀) | 한 호스트 두 클러스터가 같은 공유 VG(같은 lvmlockd — 시험용 host_id 검사 덮어쓰기 `ORBIVISOR_TEST_LOCK_HOST_IDS`)에서 qcow2 VM 라이브 옮기기 → 복사 바이트 0, 원본 LV 지워지지 않음, 활성화가 대상 노드로 | 탐침 `linux-kvm` |
| 웹 vitest | CHAP 칸(비밀 칸 type password·보내기 꼴·보기에 비밀 없음), 추가 포털, 서랍 노드 표·host_id 겹침 띠, 볼륨 형식 기본, 스냅샷 단추(qcow2 열림·raw 막힘 + 안내)·예약 글, fleet 글. 스크린샷 1440·390 × ko/en 넘침 0·axe 0 | 이 Mac |
| 실험실 | §16.1 | svc01·svc02 |

- 탐침은 `linux-kvm`만 바뀐다(CHAP 타깃 설정·두 포털 줄·`fleet-it` 공유 LVM 경우). `ldap`·`package` 바뀜 없음. 일반 시험은 svc01.

### 16.1 실험실 확인(91-6, **2026-12-14 뒤**)
- 까닭: sanlock은 watchdog(하드웨어가 없으면 softdog)을 쓴다. 잠금 공간이 놓인 저장소가 끊기면(타깃 노드 재시작·망 끊김) 그 노드를 **스스로 재부팅**한다 — 그 노드의
  `test-vm`·`sus78`·`s78-*`·`lk78`까지 함께 꺼진다. 그래서 공유 LVM 실험실은 보호 기간이 끝난 뒤에 한다(그 전에는 패키지 설치도 하지 않음).
- 차림: svc01에 LIO 타깃(targetcli, 파일 백스토어 20 GiB — `/var/lib/orbivisor` 밖, 디스크 39 GB의 여유 확인), CHAP + 상호 CHAP, 두 노드 open-iscsi·lvm2-lockd·sanlock·softdog,
  host_id svc01=1·svc02=2, 공유 VG `labsan`. Rocky 10 aarch64 꾸러미 이름·SELinux(타깃 포트 3260 firewalld·`iscsid` 문맥)를 91-6 첫 일에 확인.
- 순서: 풀 만들기(CHAP) → 두 노드 준비·이니시에이터 보임 → 틀린 비밀 바꿈 → 인증 실패 글 → 되돌림 → qcow2 VM(Alpine, UEFI) 만들기(곧바로) → 스냅샷(메모리)·예약 늘어남·
  되돌리기·지우기 → 클러스터 안 라이브 마이그레이션(스냅샷 있음) → 백업 저장소·풀 백업 → svc02 orbivisord 멈춤 동안 LV 잠금 그대로 확인 → raw → qcow2 복사 길 →
  (계획 90-10의 `lab-split.sh`가 있으면) 두 클러스터로 나눠 fleet 같은 저장소 라이브 옮기기(복사 0) → 합침 → 치우기(VG·타깃·꾸러미는 남길지 주인 물음 10).
- TCG라 시간·처리량 숫자는 참고만. 숫자는 x86 탐침.

## 17. 위험
| 위험 | 대응 |
|---|---|
| CHAP 비밀이 `iscsiadm` 인자로 잠깐 보임 | 바뀔 때만 씀, root만 있는 하이퍼바이저 노드 전제를 안내서에 적음, 오류 글·로그에 인자 없음 시험, libvirt와 같은 길 — 받아들임 |
| 자격 바꿈이 세션을 끊지 않아 새 자격이 다음 다시 로그인까지 안 쓰임(그때 실패하면 경로가 끊김) | 상태에 적용 시각, 타깃에서 두 비밀 겹쳐 받기 권함, 노드 유지 보수로 하나씩 다시 로그인하는 순서 안내 |
| 여러 포털인데 multipath가 없어 같은 PV를 두 장치로 봄 | 준비 안 됨 판정(§4.2 5번) |
| 스냅샷 예약이 VG를 빨리 먹음(스냅샷 셋 = 디스크 넷 몫) | 미리 보기·대화상자에 늘 몫, 507로 미리 막기, 안내서가 배열 씬 LUN·스냅샷 수 줄이기·백업 저장소를 권함, 줄이기 Task 후속 |
| 예약 셈이 틀려 `ENOSPC`로 VM이 멈춤 | 공식에 메타데이터 여유, 실제 탐침에서 스냅샷 뒤 전체 다시 쓰기 시험, 멈춤 알림, 늘려 이어 돌리기 후속 |
| `lvextend` 뒤 도는 QEMU가 늘린 곳을 못 씀 | 91-2 첫 일 탐침, 대안 `blockdev-reopen`, 마지막 대안은 켜진 VM 스냅샷을 "예약 있음"으로 한정(§7.3) |
| qcow2 성능(raw보다 느림) | 128k 클러스터·extended L2, raw도 그대로 고를 수 있음, 탐침 PROBE 줄로 fio 견줌(참고) |
| 두 클러스터 host_id 겹침 → sanlock 보호가 깨짐 | sanlock 자체 거절 확인(첫 일), 예약 검사 409, 클러스터 안 경보, 안내서 "VG를 보는 모든 호스트의 host_id는 다르게" |
| dlm VG를 두 클러스터가 봄(Orbivisor 밖 잘못된 구성) | 정체 없음 → 복사 → 409 `same_volume_group`(같은 VG에 쓰지 않음), 안내서 경고 |
| 옛 노드가 qcow2 공유 LVM VM을 받음 | 기능 상수 + 배치가 옛 노드 거름(§15.3) |
| sanlock watchdog이 실험실 노드를 재부팅해 보호 VM이 꺼짐 | 실험실 단계는 12/14 뒤(§16.1) |
| "블록 풀 = raw" 가정 30곳 중 빠뜨림 | 한 순수 함수로 모으고 grep 시험(옛 함수 이름이 남지 않음), API 시험에 공유 LVM qcow2 경우를 더함 |

## 18. 범위 밖·후속
- VG 안 과다 할당(쓰기 문턱 사건마다 VM 노드가 `lvextend`)과 같은 기구의 `ENOSPC` 멈춤 늘려 이어 돌리기.
- 꺼진 VM 디스크 "다시 쓰기"(스냅샷을 지운 뒤 LV 줄이기 — 새 LV에 `convert` 후 이름 바꾸기), raw → qcow2 자리에서 바꾸기.
- qcow2 외부 사슬(§7.1 c — 스냅샷 지우면 VG 자리 돌려받음) — (d)의 예약 비용이 문제로 드러나면.
- 공유 LVM 위 연결 복제(겹층 LV + 기반 LV 공유 활성화), fleet 같은 저장소 모드에서 스냅샷 함께 넘기기, fleece를 VG의 임시 LV에.
- iSCSI 발견 인증·iSNS, 노드마다 다른 CHAP, NVMe-oF(TCP) 공유 VG.

## 19. 주인에게 물을 것 (권고 기본값과 함께)
1. **스냅샷 방식** — LV 하나 안 qcow2 내부 스냅샷(파일 풀과 같은 길). 대안: LVM 두꺼운 스냅샷(마이그레이션 막힘), qcow2 외부 사슬(Proxmox 9). 권고: **내부 스냅샷**(§7).
2. **공유 LVM 새 볼륨 기본 형식** — qcow2(스냅샷·곧바로 만들기). 대안: raw 유지(지금 스크립트와 같음). 권고: **qcow2**, raw는 고를 수 있음(§6.1).
3. **스냅샷 자리 예약** — 스냅샷마다 디스크 한 벌 몫(+메모리)을 LV에 미리 늘리고 줄이지 않음. 대안: 예약 없이 넘치면 늘리기(씬 기구). 권고: **미리 예약**(§7.3).
4. **CHAP 모양** — 단방향 + 선택 상호 CHAP, 노드 모두 같은 자격, 발견 인증 없이 정적 노드 기록. 권고: **그대로**(§4).
5. **CHAP 비밀 자리** — Raft의 풀 spec(다른 비밀과 같음)·보기·이력·선언형에서 가림, 노드는 `iscsiadm` 인자로 넘김(잠깐 보임 받아들임). 권고: **그대로**(§5·§4.3).
6. **여러 포털(iSCSI 다중 경로)** — 이 계획에 넣음(포털마다 세션, multipath 아니면 준비 안 됨). 대안: 관리자 손 로그인 그대로. 권고: **넣음**(§4.2).
7. **같은 저장소 정체** — VG UUID + sanlock + host_id 겹침 없음(dlm은 정체 없음), 같은 VG 복사는 409. 대안: IQN·WWN 정체, 공유 LVM은 늘 복사. 권고: **VG UUID 규칙**(§9).
8. **씬** — qcow2로 0 채우기 없앰 + 게스트 TRIM + 배열 씬 LUN에 맡김, VG 과다 할당은 후속. 권고: **그대로**(§8).
9. **raw → qcow2** — 새 Task 없이 `--from-volume --format qcow2` + 디스크 바꿔 끼우기 안내·웹 단추. 권고: **그대로**, 자리에서 바꾸기는 후속(§11).
10. **실험실** — 12/14 뒤, svc01 LIO 타깃(파일 백스토어) + 두 노드 sanlock(softdog). 끝나면 VG·타깃은 남겨 다음 계획의 SAN 시험에 씀(꾸러미 그대로). 권고: **그대로**(§16.1).
11. **클러스터 안 host_id 겹침** — 경고 + 경보, 준비 판정은 sanlock 거절에 맡김(첫 일에서 거절 안 하면 준비 안 됨으로). 권고: **그대로**(§9.6).
12. **기능 상수** — `iscsi-chap`·`lvm-shared-qcow2`·`lvm-shared-identity` 셋(단계마다 하나 — 나란히 할 수 있게). 대안: 하나로 묶음. 권고: **셋**(§15.1).

**결정(추천안 채택, 2026-12-07)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 91 단계의 기준). 답이 오면 해당 단계 앞에서 바꾼다.
