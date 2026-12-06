# 여러 클러스터 한 화면(fleet) — "흩어진 Orbivisor 클러스터를 한 화면에서 보고 찾고 들어가며, VM을 클러스터 사이로 라이브로 옮긴다" (설계)

상위 설계: 계획 20·21 라이브 마이그레이션·UEFI 변수, 계획 37·38 원격 클러스터·원격 복제(`2026-11-06-enterprise-design.md` §5·§6), 계획 42 로컬 디스크 라이브 마이그레이션(NBD·`blockdev-mirror`),
계획 46·47·48 API 노드·앞단 프록시·투표 멤버 상한·관찰 노드, 계획 55 로컬 디스크 복제, 계획 59 vTPM, 계획 62·83 폴더·권한, 계획 63 CPU 모델·기준, 계획 64 NUMA,
계획 65~67 SDN(OVN)·IPAM, 계획 68 `qemu-nbd` 내보내기, 계획 76 DR(복원 맵 `networks`·`security_groups`), 계획 79 데이터 형식·섞인 판·장애 주입, 계획 80 다른 Orbivisor 원본 이전 마법사,
계획 83-2 인벤토리 메모리 표, 계획 85 화면 틀(T1~T5), 계획 88 `GET /cluster/features`.

주인의 방향(2026-11-25 로드맵, 고정): 남은 작업 문서의 다음 로드맵 "K8s → flow→SG → **fleet** → energy"의 셋째 — vCenter Enhanced Linked Mode·Cross vCenter vMotion,
Proxmox Datacenter Manager·`qm remote-migrate`의 자리. 계획 37 설계의 "넣지 않는 것"에 남긴 **원격 클러스터의 전체 웹 화면·콘솔 중계·클러스터 사이 라이브 마이그레이션**을 이 계획이 한다.
주인은 30대가 넘는 노드가 여러 클러스터에 흩어진 규모를 생각한다. 주인은 물음 없이 권고안으로 끝까지 나아가길 바란다 — 결정은 이 문서에 적고 물음은 §18에 둔다.

목표: (1) 어느 클러스터에서든(허브) 등록한 원격 클러스터들과 자기를 **한 화면**(클러스터 카드·노드 건강 칸·경보·용량)으로 보고, (2) 모든 클러스터의 VM·노드·네트워크·풀을
**한 번에 찾고**(이름·IP·MAC·레이블·id), (3) 원격 클러스터의 **지금 화면을 그대로** 중계로 들어가 보며(VM 상세·모니터·작업·경보 — 실시간 watch 포함), (4) 원격 VM의
**콘솔**을 허브에서 열고, (5) 실행 중인 VM을 다른 클러스터로 **라이브 마이그레이션**하고(디스크 복사 또는 같은 저장소, 네트워크·풀·보안 그룹 맞추기, CPU·QEMU 확인, UEFI 변수·vTPM,
두 Raft 사이 주인 넘기기, 실패하면 원본이 계속 돎), (6) 라이브가 안 되는 VM은 **꺼진 채 옮긴다**. 클러스터들 위에 새 제어부(전역 Raft·전역 스케줄러)는 두지 않는다(§4).

## 1. 지금 있는 것(조사 2026-12-06, main `ca9d055b`)

### 1.1 원격 클러스터(계획 37) — 상태 몇 개·VM 목록·전원만
- 리소스 `Remote`(`crates/orbivisor-types/src/remote.rs`): `RemoteSpec{url, ca_fingerprint, token, ca_pem}`(`deny_unknown_fields`, `Debug`가 토큰을 가림, 응답·watch에 토큰 없음),
  `RemoteStatus{reachable, checked_at, error, cluster_name, version, nodes{total, online}, vms{total, running}, cpus, memory_gib}`(:52~).
- 클라이언트 `orbivisor-api/src/remote_client.rs`: 저장한 원격 CA **하나만** 믿는 rustls(호스트 이름은 보지 않음 — 노드 인증서 이름은 노드마다 다름), 요청마다 새 HTTP/1.1 연결,
  `get_json`(4 MiB 상한)·`request`(흘려 보냄)·`fetch_ca`(등록 때 한 번, 지문 비교). WebSocket·조건부 GET(ETag)은 없다.
- 상태 수집 `RemotePoller`(`remotes.rs:565`, `collect` :509): 리더만, 30초(`[remotes] interval`)마다 원격마다 `GET /cluster`·`/nodes`·`/vms`를 **통째로** 읽어 숫자 몇 개로 접고
  바뀔 때만 `update_status`. VM 1,000대면 회차마다 VM JSON 수 MB를 읽고 버린다. 노드별 건강·경보·용량·VM 목록은 남기지 않는다.
- 중계 `remote_proxy.rs`: `/api/v1/remotes/{key}/api/{*path}` → 원격 `/api/v1/{path}`(저장한 토큰으로, 흘려 보냄). 읽기 허용 목록 `READABLE`(:35, 20개 — `vms`·`volumes`·`storage-pools`·
  `networks`·`nodes`·`tasks`·`cluster`·…)의 GET·HEAD는 `Remote` 읽기(`cluster.read`), 그 밖과 모든 쓰기는 admin. **`watch`와 `vms/<x>/console`은 404 `remote_path_unsupported`**(:171·:333).
  OpenAPI에 넣지 않는다(원격 API를 그대로 비춤). 감사는 `remote.proxy`.
- 웹 `web/src/remotes/`: `/remotes` 카드(숫자들, 10초마다), `/remotes/<이름>` 중계 VM 목록·시작·정지(admin), `/remotes/-manage` 등록. 메뉴는 "복제" 묶음 안(`layout/nav.ts:265`).
  웹의 API 클라이언트는 전역 하나(`web/src/api/client.ts:101` `baseUrl: /api/v1`)이고 원격 화면은 따로 쓴 `proxy<T>()`(`remotes/remotes.ts:45`)만 쓴다 — **지금 화면들을 원격에 다시 쓸 수 없다.**

### 1.2 원격 복제·DR·다른 Orbivisor 원본 이전 — 꺼진 채, 백업 사본으로
- 계획 38·41: 백업 사본을 원격 백업 풀로(`backup-replicate`, 증분 체인), 사본은 원격의 보통 `Backup`(`spec.origin`).
- 계획 76: DR 복구 계획(복구하는 클러스터에 둠), 복원 API의 맵 `networks`·`security_groups`·`cloud_init_networks`(기능 `restore-remap`).
- 계획 80: 이전 마법사의 "다른 Orbivisor" 원본(`web/src/migrate/RemoteFlow.tsx`)은 **DR 계획을 만들어** 백업 복제 → 승격으로 옮긴다(서버 새 API 없음).
  VM은 새 id·새 MAC으로 생기고, 백업 풀이 양쪽에 있어야 하며, 원본 VM은 사람이 지운다. **라이브 경로는 없다.**

### 1.3 클러스터 안 라이브 마이그레이션(계획 20·21·42·55·63·64)
- 원본 노드 S의 Task `vm-migrate`(`orbivisor-api/src/tasks/migrate.rs` `migrate` :71): `mark_migrating`(:313, `status.phase = Migrating`·`status.migration{node, task, disks}`) →
  노드 사이 RPC `MigrateIncoming`(`orbivisor-peer/src/migration.rs:11` — 요청에 `qemu_version`·`disks`, 응답 `port`·`nbd_port`) → 로컬 디스크는 NBD `blockdev-mirror`(`copy_disks` :676) →
  메모리 `migrate`(`pause-before-switchover`에서 미러 끝냄) → `MigrateIncomingWait` → **확정** `commit`(:857, Raft에 `spec.node = T` 한 번 쓰기) → `finish`(:1043)·`stop_source`.
  되돌리기 `roll_back`(:957), 남은 것 정리 `sweep`(:1293)과 마이그레이션 디스크 기록 파일(`migration_disks.rs` — 이 노드에서 볼륨을 지우는 유일한 근거).
- 받는 쪽 `orbivisor-api/src/incoming.rs`(`IncomingMigrations` :53): **Raft의 VM 기록이 `Migrating`이고 `status.migration`이 이 노드·이 Task를 가리킬 때만** 받는다
  (`wait_migrating_here` :458). QEMU 버전이 **정확히 같아야** 한다(:527 `Incompatible`). 받는 QEMU는 `-incoming defer` + `-S`, 확정 뒤 T의 reconciler가 `cont`.
- QEMU 데이터 길은 **노드 인증서(클러스터 CA)** 로 `tls-creds-x509` 양쪽 `verify-peer`, 포트 `[migration] ports`(60000-60099). 다른 클러스터의 노드는 서로의 CA를 모른다.
- 기계 형은 판 없는 별칭(`orbivisor-qemu/src/cmdline.rs:139` `q35`·`virt`) — QEMU 판이 다르면 장치 상태 꼴이 달라질 수 있어 같은 판만 받는 지금 규칙이 맞다.
- CPU(계획 63): VM은 켤 때 해석한 `cpu_resolved`를 기록, 받는 쪽은 그것을 그대로 쓰고 `cpu::can_run(resolved, catalog)`(`orbivisor-types/src/cpu.rs:588`)로 대상 노드를 거른다.
  `host`·`max` VM은 카탈로그가 다르면 경고만. `+invtsc`는 막음. NUMA 배치(계획 64)는 받는 쪽이 고른 `host_placement`.
- UEFI 변수: 라이브는 QEMU가 pflash를 옮기고 확정이 `firmware_node = T`(계획 21), vTPM은 swtpm 상태를 QEMU가 옮김(`migrate.rs:1085` `move_firmware_node`).
  꺼진 채 옮기기는 켤 때 `UefiVars` RPC로 받아 옴.
- 검사 묶음 `vms.rs:2838`~(`migrate_vm` :2867, `start_migration` :3045): 실행 중·바쁨·스냅샷(로컬 디스크)·HVF·핫플러그·NUMA·`+invtsc`·`cdrom_local`·`restart_required`·템플릿·
  HA·배치 규칙(`force`)·오버커밋, `?dry_run=true` → `VmMigratePreview`.

### 1.4 이름과 정체 — 클러스터마다 따로
- id는 UUID(v7)라 클러스터 사이에서도 겹치지 않는다고 본다. 이름은 클러스터 안에서만 유일하다.
- **볼륨 백엔드 이름은 볼륨 id다**: 파일 풀 `{id}.qcow2|raw`(`orbivisor-driver/src/storage.rs:663`), LVM `opl-{id}`(`storage/lvm.rs:376`), ZFS `{dataset}/opl-{id}`, RBD `opl-{id}`(`storage/rbd.rs:491`).
  그래서 **같은 id를 지키면** 두 클러스터가 함께 마운트한 NFS·같은 Ceph 풀에서는 복사 없이 같은 이미지를 가리킬 수 있다.
- NIC는 네트워크를 **이름**으로(`NicSpec.network` — `vm.rs:1027`), 보안 그룹도 이름, MAC은 스펙에(`mac`), SDN NIC 주소는 IPAM `ips`.
  VXLAN VNI는 "클러스터 안에서 겹치지 않음"(`network.rs:77`)이고 VTEP 이웃은 그 클러스터 노드뿐 — 두 클러스터의 같은 VNI는 **같은 L2가 아니다**. SDN(OVN)도 클러스터마다 따로인 OVN이다.
  같은 L2를 두 클러스터가 함께 쓰는 길은 물리 브리지·VLAN(`bridge`+`vlan`, 공급자 네트워크 `sdn.provider.physnet`+`vlan`)뿐이다.

### 1.5 기능·섞인 판
- `FEATURES`(`orbivisor-types/src/node.rs:466`, 끝 `FLOW_SUGGESTIONS`), `require_feature`(`orbivisor-api/src/cluster.rs:511` — 모르는 노드가 있으면 409 `cluster_upgrading`),
  `GET /cluster/features`(:311, 계획 88 — 모든 노드가 아는 기능, 로그인한 누구나). **다른 클러스터의 기능을 묻는 길은 이 끝점을 원격 토큰으로 읽는 것뿐**이다.
- `data-format.txt`(계획 79): 저장 자료형이 바뀌는 단계마다 지문 한 줄 + 판단 주석.

### 1.6 규모
- 한 클러스터는 투표 멤버 상한 5 + 관찰 노드(계획 47·48)로 노드 수백 대까지 시험했다(`scale-it`). **30대가 넘는 노드는 한 클러스터로도 된다** — fleet은 규모 때문이 아니라
  **사이트·장애 영역·관리 경계**(데이터센터마다, 운영·개발, 고객마다) 때문에 나뉜 클러스터들을 묶는 일이다.
- 노드 로컬 메모리 표: 인벤토리(`orbivisor-api/src/inventory.rs` — 변경 구독으로 고치는 표, `GET /inventory/search`), 노드에 묻고 합치기 `fan_out::gather`(동시 32).

**결론**: 원격을 등록·인증·중계하는 바탕(신뢰할 CA·토큰·흘려 보내는 중계)은 이미 있다. 모자란 것은 (a) 원격의 많은 것을 **싸게** 모으는 길(지금은 통째 읽기 30초), (b) 지금 화면을
**중계 위에서 다시 쓰는** 웹 구조와 watch·콘솔 중계, (c) 다른 CA·다른 Raft 사이에서 **QEMU 데이터 길을 잇고 VM 기록의 주인을 넘기는** 마이그레이션 규약이다.

## 2. 조사 — 다른 곳은 어떻게 하나 (2026-12-06, 문서 기억 바탕 — 구현 전 90-5 첫 일로 다시 확인)

| | vCenter (ELM·Cross vCenter vMotion) | Proxmox VE·Datacenter Manager | Nutanix Prism Central | OpenStack | Orbivisor 계획 90 |
|---|---|---|---|---|---|
| 여러 클러스터 보기 | Enhanced Linked Mode: SSO 도메인 하나에 vCenter 여럿, 인벤토리·검색 한 화면 | PDM: 따로 둔 관리 기기가 원격(API 토큰)들을 모아 봄, 원격 화면 일부 | Prism Central(따로 둔 VM)이 클러스터들을 모음 | 지역·셀마다 따로, Horizon 지역 고르기 | **어느 클러스터든 허브**가 자기 원격들을 모음(새 기기 없음, §4) |
| 모으는 길 | vCenter 사이 복제(SSO·태그·권한) | 원격 API를 주기로 읽음 | 클러스터가 PC에 보고(push) | — | 회원 쪽 **요약·조밀한 인벤토리 끝점**(ETag) + 허브 리더 수집(§5) |
| 클러스터 사이 라이브 | vMotion이 다른 vCenter로(ELM 없이도 "Advanced Cross vCenter vMotion"), 저장소 vMotion 함께, 네트워크·폴더·풀 맞추기 화면 | `qm remote-migrate`: 대상 API 토큰 + **대상 API를 거치는 WebSocket 통로**(mtunnel)로 메모리·NBD 디스크, `--target-bridge`·`--target-storage` 맞추기(실험 기능) | Prism Central 아래 클러스터 사이 CCLM(동기 복제 VM, AOS 6.x부터 On-Demand CCLM은 복제 없이도 — 같은 CPU 기능 집합 필요) | 없음(셀 안만) | **대상 API를 거치는 통로**(§8.2) + NBD 디스크 복사 또는 같은 저장소 넘기기, 맵 셋, 같은 VM id |
| 주인 넘기기 | 대상 vCenter에 VM 등록 → 원본에서 등록 해제 | 대상에 VM 설정을 먼저 쓰고 잠금, 끝나면 원본 지움(기본은 원본 남김 옵션도) | — | — | 대상 VM 기록 `incoming`(잠금·임대) → **대상 쓰기 한 번이 확정** → 원본 기록 정리(§8.8) |

공통 모양이 이 설계의 모양이다: **(1) 클러스터는 각자 주권을 지키고, (2) 보기는 모아서, (3) 옮기기는 두 클러스터 사이 일대일 규약으로, (4) 데이터 길은 대상의 API 끝점을 거쳐 연다.**
Proxmox의 `qm remote-migrate`가 가장 가까운 선례다(API 토큰 + API 위 통로 + 맞추기 인자).

## 3. 목표·목표 아님

### 3.1 목표
1. **모으기**: 허브가 원격마다 요약(노드별 건강·경보 수·용량·버전·기능)과 조밀한 인벤토리(VM·노드·네트워크·풀 한 줄씩)를 싸게 모으고(ETag 304), 신선함(`fresh|stale|unreachable`)을
   늘 함께 보인다. 목표 규모: 원격 64개, 클러스터마다 노드 64·VM 5,000(§5.5).
2. **한 화면**: `/fleet` — 클러스터 카드, 노드 건강 칸(2D), 경보 합, 용량 막대, 옮기는 중인 VM.
3. **찾기**: `GET /fleet/search` — 모든 클러스터(자기 포함)의 이름·IP·MAC·레이블·id 찾기, 결과에서 그 클러스터 화면으로.
4. **들어가기**: `/fleet/c/<클러스터>/…` — **지금 화면 컴포넌트를 그대로** 중계 위에서(API 범위 갈아 끼우기, §7.3), watch도 중계(실시간).
5. **콘솔 중계**: 허브에서 원격 VM의 VNC 콘솔.
6. **클러스터 사이 라이브 마이그레이션**: `POST /vms/{key}/fleet-migrate` — 같은 판 QEMU·켤 수 있는 CPU 사이, 디스크 복사(NBD 미러) 또는 같은 저장소(NFS·RBD) 넘기기, 네트워크·풀·
   보안 그룹 맵, MAC·IP 유지, UEFI 변수·vTPM, 같은 VM id, 실패하면 원본이 계속 돎, 확정 모호함은 멈춘 채 기다리고 사람이 푼다(§8.9).
7. **꺼진 채 옮기기**: `POST /vms/{key}/fleet-move` — QEMU 판·CPU 벤더가 달라도, 같은 예약·확정 규약과 통로로 디스크·변수 파일 복사.
8. **표면**: API·OpenAPI·CLI `orbivisorctl fleet …`·`vm fleet-migrate|fleet-move|fleet-resolve`, 웹, 감사(양쪽), 기능 둘·권한 하나.
9. 시험: 순수 함수 단위, FakeStorage API(두 `Env`), `fleet-it`(한 호스트 두 클러스터 — 이 Mac TCG·탐침 `linux-kvm`), 실험실 svc01·svc02를 두 클러스터로(§14), fleet 흉내 서버로 규모.

### 3.2 목표 아님
- **전역 제어부**: 클러스터들 위 Raft·전역 스케줄러·전역 이름 공간·전역 할당량·클러스터 사이 HA(자동 재배치). 클러스터는 지금처럼 홀로 선다(§4.2).
- 사용자 정체 연합(허브의 사용자가 원격에서 자기 이름으로 일함). 원격 쪽 권한은 지금처럼 **저장한 토큰 주인**이다. 사용자마다 원격 토큰은 후속(§17).
- 중계로 원격의 **모든** 화면 — 들어가기는 고른 화면만(§7.4), 나머지는 원격 웹을 새 탭으로.
- 사후 복사(post-copy), 마이그레이션 취소(계획 20과 같음 — 시간 제한으로 끝남), 다른 QEMU 판 사이 **라이브**(판 붙은 기계 형 고정은 후속 §17), 다른 아키텍처 사이 옮기기.
- 스냅샷·볼륨 스냅샷·복제본(계획 55)·백업 체인을 함께 옮기기(있으면 막거나 경고 — §8.12).
- 여러 VM 묶음 옮기기·차례(그것은 계획 76 DR 계획의 "계획된 이전"), 옮기며 IP 바꾸기(꺼진 채 옮기기의 새 IPAM 주소만 — §9).
- 통로 없이 노드끼리 바로 잇는 QEMU TLS(다른 CA 서로 믿기) — 후속 최적화(§8.2 거절 a).

## 4. 플릿 모델 (결정 1)

### 4.1 채택 — "주권 클러스터 + 허브 보기 + 일대일 옮기기"

```
         허브 = 아무 클러스터(A)                         원격 클러스터 B, C …(각자 Raft·스케줄러·권한)
  ┌───────────────────────────────┐         HTTPS(원격 CA 고정 + 저장한 토큰)
  │ 리더 FleetCollector ───────────┼──────────▶ GET /fleet/summary · /fleet/inventory (ETag)
  │   메모리 캐시(+ fleet-cache)   │
  │ API 노드: /fleet·/fleet/search │◀── 다른 API 노드는 리더에 ReadFleet
  │ 중계: /remotes/{r}/api/* + WS  ├──────────▶ 지금 API·watch·콘솔(토큰 주인 권한)
  │ VmFleetMigrate Task(원본 노드) ├──────────▶ POST /fleet/incoming(예약) · 통로(Upgrade) · commit
  └───────────────────────────────┘
```

1. **보기는 읽기 모음**: 허브는 원격의 요약·인벤토리를 **캐시로만** 들고(Raft에 쓰지 않음), 원격의 것을 바꾸지 않는다. 바꾸기는 지금 중계(원격 쪽 권한 = 토큰 주인)로.
2. **허브는 정해진 자리가 아니다**: 클러스터마다 자기 `Remote`들 + 자기가 fleet이다. A가 B·C를, B가 A를 등록하면 둘 다 허브. 데이터가 읽기뿐이라 허브가 여럿이어도 어긋날 것이 없다.
3. **옮기기는 두 클러스터의 일대일 규약**: 원본 클러스터의 Task가 대상 클러스터의 공개 API(예약·통로·확정)를 원격 토큰으로 부른다. 제3의 조정자 없음.
4. **전역 이름은 `<클러스터 이름>/<종류>/<id>`**: 화면 주소·검색 결과·감사 대상. 클러스터 이름은 원격의 `cluster_name`(원격 등록 이름이 아님 — 허브마다 다를 수 있음),
   겹치면 화면이 등록 이름을 붙여 가린다.

### 4.2 거절한 것
| 안 | 거절 까닭 |
|---|---|
| (a) 연합 제어부 — 클러스터들 위 전역 Raft(또는 전역 키값 저장소)에 VM·노드를 두고 전역 스케줄러 | 사이트 사이 WAN 지연이 합의에 들어가고, 망이 끊기면 전역 쓰기가 멈추며, 장애 반경이 모든 클러스터로 넓어진다. 판 올리기도 묶인다. 한 클러스터가 이미 수백 노드를 받으므로(§1.6) 큰 하나가 필요하면 한 클러스터를 키우면 된다 |
| (b) 따로 둔 관리 기기(PDM·Prism Central처럼) | 새 설치물·새 HA·새 백업 대상이 생긴다. 허브가 어느 클러스터에나 들어 있으면 그 클러스터의 HA·API 노드·VIP를 그대로 탄다 |
| (c) 회원이 허브에 보고(push) | 회원이 허브를 알아야 하고(역방향 신뢰·토큰), 허브가 여럿이면 여럿에 보내야 한다. 지금 원격 모델(허브가 원격을 등록하고 읽음)과 반대 방향 |
| (d) 원격마다 watch WebSocket을 늘 열어 둠(인포머) | 변경이 바로 오지만 원격 64개 × 장기 연결, watch 이벤트는 자원 통째라 VM이 많으면 오히려 무겁고, 끊김·다시 잇기·`since` 놓침 처리가 든다. 30초 신선함이면 충분(§5.2). 들어가기 화면의 watch 중계(§7.3)는 사람이 보는 동안만 |

### 4.3 이 모델이 뜻하는 것
- 클러스터 하나가 꺼져도 다른 클러스터와 허브 화면은 산다(그 카드만 `unreachable`, 마지막 값 회색).
- 권한은 두 겹: **허브의 권한**(누가 fleet을 보고 중계·옮기기를 하나)과 **원격 쪽 토큰 주인의 권한**(원격에서 무엇이 되나). 원격 관리자는 viewer 토큰을 주면 읽기만 허락한다(지금과 같음).
- 클러스터 사이 HA·자동 재배치·전역 배치 규칙은 없다. "VM을 어느 클러스터에 둘까"는 사람(또는 후속 자동화)이 고른다.

## 5. 모으기 — 요약·인벤토리·캐시·신선함 (결정 2)

### 5.1 회원 쪽 끝점(모든 클러스터 — 기능 `fleet-view`)
- **`GET /fleet/summary`** — 작다(노드 64대에서 ~16 KiB). 이 노드의 로컬 상태로 셈한다(리더에 묻지 않음, 인벤토리 표와 같은 방법):
  `{cluster: {name, id, version, min_version, features[], fleet_protocol: 1}, revision, inventory_etag, nodes: [{id, name, online, maintenance, role: voter|observer|witness,
  cpu_pct, mem_used_mib, mem_total_mib, vms_running, alerts: {critical, warning}}], vms: {total, running, migrating, incoming}, alerts: {critical, warning, info},
  capacity: {vcpus_alloc, vcpus_total, mem_alloc_mib, mem_total_mib, storage_used_bytes, storage_total_bytes}, ha: {state, protected_vms}, upgrading: bool, generated_at}`.
  `inventory_etag` = 인벤토리에 들어가는 종류(VM·노드·네트워크·풀)의 마지막 바뀐 Raft revision 해시 — 인벤토리를 다시 읽을지 이것으로 안다.
- **`GET /fleet/inventory`** — 조밀한 줄들(`If-None-Match` → 304). 줄 `{k: vm|node|network|pool, id, name, folder_path?, labels?, state, node?, ips[], macs[], vcpus?, mem_mib?, pool_kind?,
  network_kind?, moving?: {dir: in|out, peer_cluster}}`(줄당 평균 ~200 B, gzip). VM 5,000대면 ~1 MiB(압축 ~150 KiB). 상한 20,000줄·8 MiB, 넘으면 `truncated: true`.
  VM IP는 SDN `ips` + 게스트 에이전트가 마지막으로 알린 주소(있으면 — 인벤토리 표가 이미 든 칸만, 새 수집 없음).
- 둘 다 **로그인한 누구나가 아니라 `cluster.read`**(지금 원격 수집이 읽는 `/nodes`와 같은 무게). 토큰 주인이 볼 수 없는 VM은 빠진다(목록 API와 같은 거르기 —
  원격 관리자가 폴더 범위 토큰을 주면 허브는 그 폴더만 본다).
- 거절: 지금 `GET /vms`·`/nodes`를 그대로 계속 읽기 — 회차마다 수 MB, ETag 없음, 노드별 건강·경보는 다른 끝점 여럿. 새 끝점 둘이 회원 쪽 일을 이 노드 메모리 표 읽기로 줄인다.

### 5.2 허브 쪽 수집 — `FleetCollector`(리더, `RemotePoller`를 넓힘)
- 리더 하나가 원격마다: **요약 15초**(`[fleet] summary_interval`), 요약의 `inventory_etag`가 바뀌었거나 5분이 지났으면 **인벤토리**(`If-None-Match`). 동시 8, 원격마다 10초 제한, 실패는 지수 물러섬(최대 2분).
- `RemoteStatus` 쓰기는 지금처럼(숫자 몇 개, 바뀔 때만) — 기존 `/remotes` 화면·CLI가 그대로 돈다. 요약에서 그 숫자를 셈하므로 `/cluster`·`/nodes`·`/vms` 통째 읽기는 없어진다
  (원격이 `fleet-view`를 모르면 그 길로 돌아감 — §5.6).
- 자기 클러스터도 같은 줄로(로컬 함수 호출, 늘 `fresh`).

### 5.3 캐시·신선함
- 리더 메모리 `FleetCache{clusters: {remote_id → {summary, inventory, etag, fetched_at, inventory_at, error, state}}}`. 상태: `fresh`(요약이 `2 × summary_interval` 안),
  `stale`(그보다 오래됨 — 값은 보이되 회색·"N분 전"), `unreachable`(마지막 시도 실패 — 마지막 값 + 오류), `limited`(옛 원격 — §5.6), `unauthorized`(토큰 401·403).
- 리더가 바뀌면 새 리더는 빈 캐시로 시작해 곧 모은다. 비는 동안 화면이 "모으는 중"이 되지 않게 리더는 1분마다 캐시를 **노드 로컬 파일** `{data_dir}/fleet-cache.json`(0600, 마지막 값)에
  쓰고, 새 리더는 시작할 때 자기 파일(옛 값이면 `stale`)을 읽는다. Raft에는 넣지 않는다(§5.7).
- 화면이 보는 나이는 늘 원격의 `generated_at`이 아니라 허브가 받은 시각(시계 어긋남을 피함).

### 5.4 허브의 다른 API 노드
- `GET /fleet`·`/fleet/search`를 받은 API 노드가 리더가 아니면 새 피어 RPC **`ReadFleet{filter, limit}`**로 리더에 묻는다(답 상한 16 MiB, 거르기는 리더에서). API 노드에서 5초 캐시.
  리더에 닿지 않으면 503 `fleet_unavailable`(화면은 마지막 답 + 띠).

### 5.5 규모 예산
| 항목 | 값 |
|---|---|
| 원격 수 | 64(넘으면 등록 409 `remote_limit` — 지금은 상한 없음) |
| 클러스터마다 | 노드 64, VM 5,000 기준으로 잼(그 위는 `truncated`·검색 불완전 표시) |
| 허브 리더 메모리 | 인벤토리 64 × 5,000줄 × ~300 B(메모리 꼴) ≈ **96 MiB 위쪽**, 보통(원격 4 × VM 1,000) ≈ 1.5 MiB. 상한 128 MiB(`[fleet] cache_mib`), 넘으면 큰 원격부터 인벤토리 버림(요약만) |
| 망 | 요약 64 × 16 KiB / 15초 ≈ 70 KiB/s, 인벤토리는 바뀔 때만(304) |
| 회원 쪽 비용 | 요약·인벤토리는 메모리 표 읽기 — 요청당 VM 5,000대 < 20 ms(단위 시험이 잼) |
| 찾기 | 메모리 줄 32만 개 훑기 < 50 ms(소문자 이름·IP·MAC 미리 만든 칸) |

"30대가 넘는 노드"는 (클러스터 수) × (노드 수)다: 클러스터 8 × 노드 32 = 256 노드 칸도 위 예산 안. 실험실은 노드 둘뿐이라 규모는 **fleet 흉내 서버**(§14.3)로 잰다.

### 5.6 옛 원격(`fleet-view`를 모름)
- `GET /cluster/features`(계획 88)를 처음과 1시간마다 읽어 `fleet-view`가 없으면 `limited`: 지금처럼 `/cluster`·`/nodes`·`/vms`로 요약 숫자와 VM·노드 줄만(30초, VM 2,000대 상한).
  화면에 "이 클러스터를 올리면 건강·경보·찾기가 온전해집니다". `/cluster/features`조차 없으면(계획 88 전) 지금 `RemotePoller` 그대로.

### 5.7 거절한 것
- **Raft에 원격 인벤토리**: 원격 64 × 5,000줄이 스냅샷·합류에 들어간다(계획 87 §1.3의 교훈). 캐시는 잃어도 15초면 다시 찬다.
- **API 노드마다 따로 수집**: 원격에 가는 요청이 API 노드 수만큼 곱해진다. 리더 하나 + `ReadFleet`.
- **브라우저가 원격마다 중계로 직접 모음**: 탭마다 원격 64개 × 요청, 찾기는 브라우저에서 못 함.

## 6. 찾기

- `GET /fleet/search?q=&kind=vm|node|network|pool&cluster=&state=&limit=200` — 리더 캐시(자기 클러스터는 로컬 인벤토리)에서. `q` 꼴: 그냥 낱말(이름 부분·대소문자 무시),
  `ip:10.0.5.`(앞부분), `mac:52:54:00:`, `label:tier=web`, `id:0193…`(앞부분), 여럿은 AND. 결과 줄 = 인벤토리 줄 + `cluster{name, remote?, state}`, 정렬은 (맞음 정도, 클러스터, 이름).
- 같은 VM id가 두 클러스터에 보이면(옮기는 중 — 원본 `migrating`·대상 `incoming`) 한 줄로 합치고 "A → B 옮기는 중".
- 결과에 `incomplete: [{cluster, reason: stale|unreachable|truncated|limited}]`. 권한: `cluster.read`(§12).
- 거절: 원격마다 찾기를 그때 보냄(fan-out) — 원격 64개를 매 글자마다 부르게 되고 느린 원격이 전체를 늦춘다. 캐시 찾기 + 신선함 표시가 낫다.

## 7. 웹 (결정 3)

### 7.1 자리
- 메뉴 항목을 늘리지 않는다(주인: 메뉴 적게). 지금 "복제" 묶음 안의 "원격 클러스터"(`/remotes`)를 **"전체 클러스터"**(`/fleet`, 낱말 Fleet)로 바꾸고 맨 위 "관리" 묶음으로 옮긴다.
  `/remotes` → `/fleet` 넘기기, 등록 관리 `/remotes/-manage`는 `/fleet` 머리의 탭 "연결"(admin). 원격 복제·DR은 지금 자리.
- 탭: **개요**(`/fleet`) · **찾기**(`/fleet/search`) · **옮기기**(`/fleet/moves`) · 연결(admin). 늦게 받는 조각 `web/src/fleet/pages`, 문구 `fleet/i18n`.

### 7.2 개요(T1 목록 + 모니터)
- 클러스터 카드(이름·버전·신선함 칩·노드 online/total·VM running/total·경보 critical/warning·CPU·메모리·저장 막대·업그레이드 중), 카드마다 **노드 건강 칸**(노드 하나 = 작은 칸, 색 = 상태·부하 —
  2D 격자, 계획 70의 2D 방법, 새 그림 라이브러리 없음). 노드 64 × 클러스터 64 = 4,096칸 상한, 넘으면 클러스터 카드만.
- 위 띠: 합(클러스터·노드·VM·경보), 옮기는 중인 VM 수. 칸을 누르면 들어가기(§7.3)의 그 노드 화면.
- 휴대폰: 카드 목록(칸은 접음).

### 7.3 들어가기 — 지금 화면을 중계 위에서
- **API 범위**: `web/src/api/scope.tsx`의 `ApiScopeProvider{remote?}`가 `useApi()`(openapi-fetch 클라이언트 — `baseUrl`이 `/api/v1` 또는 `/api/v1/remotes/<r>/api`)와
  react-query 열쇠 머리(`["remote", r, …]` — 로컬 캐시와 섞이지 않게), `useLive()`(watch — 범위 안이면 중계 watch)를 준다. 들어가기로 쓰는 화면은 전역 `api` 대신 `useApi()`로 바꾼다
  (90-4가 화면 단위로 — 그 밖 화면은 그대로). 범위가 없으면 지금과 바이트까지 같은 요청.
- 주소 `/fleet/c/<원격 이름>/vms`, `/fleet/c/<r>/vms/<id>`(개요·모니터·디스크·스냅샷·백업·작업 탭), `/fleet/c/<r>/nodes[/<id>]`, `/fleet/c/<r>/storage`, `/fleet/c/<r>/networks`,
  `/fleet/c/<r>/tasks`, `/fleet/c/<r>/alerts`, `/fleet/c/<r>/home`(대시보드). 머리에 "원격: B(버전)" 띠와 "B의 웹에서 열기"(원격 URL 새 탭).
- **기능·권한**: 범위 안 화면은 원격의 `GET /cluster/features`·`GET /auth/whoami`(중계)로 단추를 정한다. 허브에서 admin이 아니면 쓰기 단추를 숨긴다(중계 쓰기 = 허브 admin, §12).
- **watch 중계**: 중계가 `watch`를 WebSocket으로 잇는다(§7.5) — 들어가기 화면이 지금처럼 실시간. 연결 상한(허브 노드마다 원격당 32)을 넘으면 화면은 10초 다시 읽기로 물러섬.

### 7.4 들어가기 화면 범위
| 됨(90-4) | 원격 웹으로 넘김 |
|---|---|
| 홈(대시보드), VM 목록·상세(개요·모니터·디스크·스냅샷·백업·작업), 노드 목록·상세, 풀, 네트워크 목록, Task, 경보, 콘솔 | 설정·사용자·영역·토큰·감사·폴더 권한 화면·SDN 편집기·흐름·제안·선언형·AI 도우미·마법사들 |

넘김 쪽은 원격 쪽 토큰으로 할 수 없거나(사용자·감사는 허용 목록 밖) 너무 많은 쓰기 화면이다. 표는 `web/src/fleet/remoteRoutes.ts` 하나에 두고 시험한다.

### 7.5 중계 넓히기(서버)
- **WebSocket 중계**: `/remotes/{key}/api/watch` → 원격 `watch`, `/remotes/{key}/api/vms/{id}/console` → 원격 콘솔. 허브 노드가 브라우저 WebSocket을 받고(axum), 원격에 저장한 CA·토큰으로
  WebSocket을 열어(`tokio-tungstenite` — 워크스페이스에 이미 있음, orbivisor-api에서는 dev 의존 → 일반 의존으로) 프레임을 그대로 잇는다. 원격 404·401·403은 닫는 까닭으로.
  권한: watch는 `Remote` 읽기 + 구독 종류가 허용 목록의 종류일 때(아니면 admin), 콘솔은 허브 **루트 `vm.console`**(§12) + 원격 쪽은 토큰 주인의 `vm.console`.
  콘솔 열기는 허브 감사 `remote.console`(원격 쪽은 토큰 주인으로 `console.open`). 지금 콘솔처럼 2초마다 허브 권한을 다시 본다(`console.rs` RECHECK).
- **허용 목록 넓히기**: `READABLE`에 `alerts`·`metrics`·`metrics-history`·`folders`(목록·개수 — 권한 grant 경로는 빼고)·`capacity`·`topology`·`fleet`·`guest`(`vms/<x>/guest`는 `vms`에 이미 듦)를 더한다.
  표는 90-3이 들어가기 화면이 부르는 경로를 vitest 기록에서 모아 정하고 시험이 지킨다.
- **누가 보냈나**: 중계 요청에 `X-Orbivisor-On-Behalf-Of: <허브 클러스터>/<사용자>`를 붙인다. 원격은 **권한에 쓰지 않고** 감사 줄 `detail`에만 남긴다(원격 쪽 주체는 여전히 토큰 주인).

### 7.6 옮기기 화면
- VM 상세 "마이그레이션" 대화상자(`web/src/vms/VmMigrateDialog.tsx`)에 대상 고르기 첫 칸 "이 클러스터 / 다른 클러스터(원격)" — 다른 클러스터면: 원격 → 노드(자동 기본) → 폴더 →
  풀 맵(디스크마다, "같은 이름" 기본, 같은 저장소면 "복사 없음" 칩) → 네트워크 맵(NIC마다, L2 이어짐 판정 칩 — §8.5) → 보안 그룹 맵 → 미리 보기(`dry_run` — 막힘·경고 목록) → 시작.
  라이브가 안 되는 까닭(QEMU 판·CPU)이면 "꺼서 옮기기"를 권함.
- `/fleet/moves`: 들고 나는 옮기기(진행률 단계 `reserving|copying-disks|migrating-memory|committing|finalizing`, 바이트, 대역폭), 끝난 것 30일(감사·Task에서), `in_doubt`는 빨간 띠와 "풀기".
- 이전 마법사 "다른 Orbivisor" 원본(`migrate/RemoteFlow.tsx`)의 첫 단계에 "라이브로 옮기기 / 꺼서 옮기기(같은 id) / DR 계획으로(여러 VM·차례·IP 바꾸기)" 고르기.

## 8. 클러스터 사이 라이브 마이그레이션 (결정 4)

원본 클러스터 A(원본 노드 S), 대상 클러스터 B(대상 노드 T). A에는 B를 가리키는 `Remote`(토큰 주인이 B에서 §8.10의 권한)가 있다. Task `vm-fleet-migrate`는 S에서 돈다.

### 8.1 흐름

```
 A: S의 VmFleetMigrate Task                          B: API 노드(아무것) / T
 1 검사(A 쪽)·잠금(Migrating, fleet_move)
 2 ── POST /fleet/incoming {vm 스펙·디스크·맵·cpu_resolved·qemu} ─▶ 검사(B 쪽) → VM 기록 phase incoming(임대) → T에 MigrateIncoming(통로 모드)
   ◀─ {ticket, endpoints[], disks: copy|shared, nbd: yes} ───────── T: -incoming defer(unix 소켓), 볼륨 만들기·NBD 내보내기(unix)
 3 통로 열기: S의 유닉스 소켓 ⇄ HTTPS Upgrade ⇄ (B API 노드 ⇄ 피어 스트림) ⇄ T의 유닉스 소켓
 4 디스크: blockdev-mirror → NBD(통로)  /  같은 저장소면 건너뜀
 5 메모리: migrate unix:(통로), pause-before-switchover → 미러 끝 → continue
 6 ── POST /fleet/incoming/{vm}/wait ─▶ T의 QEMU completed 확인
 7 ── POST /fleet/incoming/{vm}/commit ─▶ VM 기록 incoming → running (revision 확인 한 번) ◀ 확정
 8 원본 정리: QEMU quit, 복사한 원본 볼륨 지움(같은 저장소면 기록만), A의 VM·볼륨 기록 지움
                                                       9 T의 reconciler가 넘겨받아 cont, GARP
```

1. **A 쪽 검사**(`POST /vms/{key}/fleet-migrate` — §11): 지금 `start_migration`의 VM 쪽 검사(실행 중·바쁨·템플릿·`+invtsc`·`cdrom_local`·`restart_required`·핫플러그 진행·HVF)
   + 클러스터 사이 검사: 스냅샷·볼륨 스냅샷 있음 409 `migration_unsupported`(복사하지 않음 — §8.12), 복제 대상(계획 55) 있음 409 `vm_replicated`(먼저 끄라는 문구),
   원격 `fleet-migrate` 기능 없음 409 `remote_upgrading`, 로컬 `fleet-migrate` 없음 409 `cluster_upgrading`. 그다음 **B에 미리 보기**(`POST /fleet/incoming?dry_run=true`)를 불러
   B 쪽 막힘을 그대로 돌려준다(409 `remote_rejected{code, message}`). `dry_run`이면 여기서 200 `FleetMigratePreview{target_node, disks: [{volume, mode: copy|shared, pool, format, bytes}],
   nics: [{index, network, l2: same|unknown|different, ip_kept}], warnings[], blocked[]}`.
2. **잠금**: S가 `mark_migrating`과 같은 쓰기로 `phase = Migrating` + `status.fleet_move = {remote, cluster, task, state: reserving, target_node?, started_at}`(§8.8 — 기존 `status.migration`은 쓰지 않음).
   지금 `check_not_busy`가 `Migrating`을 보고 다른 동작을 409 `vm_busy`로 막는다.
3. **예약**(B — §8.3) → 통로(§8.2) → 디스크(§8.4) → 메모리 → 기다림 → **확정**(§8.8) → 원본 정리. 단계마다 `fleet_move.state`와 Task 진행률(계획 42 `TaskProgress`)을 쓴다.

### 8.2 통로 (결정 4-1)
- **채택: 대상 API 끝점을 거치는 HTTPS Upgrade 통로.** S의 orbivisord가 채널마다 유닉스 소켓을 연다(`{run_dir}/fleet/<task>/<채널>.sock`, 0600). QEMU는 그 소켓에 붙는다
  (`migrate uri=unix:…/migration.sock`, NBD 미러 대상 `blockdev-add {driver: nbd, server: {type: unix, path: …/nbd.sock}, export: disk<i>}`). 소켓에 연결이 오면 orbivisord가
  B에 `GET /api/v1/fleet/incoming/{vm}/tunnel/{채널}`(`Connection: Upgrade`, `Upgrade: orbivisor-tunnel/1`, `Authorization: Bearer <원격 토큰>`, `X-Orbivisor-Ticket: <표>`)를 보내
  101을 받으면 두 바이트 흐름을 잇는다.
- B 쪽: 요청을 받은 API 노드가 T면 바로 T의 유닉스 소켓(`{run_dir}/fleet-in/<vm>/<채널>.sock` — 받는 QEMU의 `migrate-incoming unix:`·NBD 서버 `nbd-server-start {addr: unix}`)에 잇고,
  T가 아니면 새 피어 RPC **`FleetTunnel{vm, channel, ticket}`**(양방향 바이트 흐름 — 콘솔 중계 `ConsoleStream`과 같은 꼴)으로 T에 넘긴다.
- **먼저 T에 바로**: 예약 응답 `endpoints`에 T의 API 주소(`members().addr`의 API 포트)를 앞에, 원격 URL을 뒤에 둔다. S는 앞에서부터 3초 연결 시도 — 사이트 사이에서 노드가 보이면 한 단계 줄고,
  아니면 VIP·앞단 프록시(계획 46)를 거친다. 앞단이 L7이면 Upgrade를 넘겨야 한다(안내서에 HAProxy·nginx 설정, 넘기지 못하면 오류 "the API endpoint does not pass HTTP upgrade").
- **보안**: S → B는 원격 CA 고정 TLS(지금 `RemoteClient`) + 토큰(원격 쪽 권한 §8.10) + **표**(ticket — 예약이 만든 일회용 값, HMAC(클러스터 CA 키에서 HKDF로 뽑은 키 — 계획 72 내려받기 링크와 같은 방법)
  `vm·task·채널 접두·만료 30분`, 채널마다 여러 번 쓸 수 있으나 그 예약이 끝나면 무효). B 안 넘김은 피어 mTLS. 두 끝 QEMU는 같은 기계의 유닉스 소켓이라 **QEMU TLS는 끈다**
  (모든 망 구간이 TLS — 통로 TLS 또는 피어 mTLS).
- 채널: `migration`(하나), `nbd`(NBD 연결마다 하나 — 디스크마다 `blockdev-add`가 따로 연결), `file:<이름>`(꺼진 채 옮기기 §9). 채널마다 바이트 수를 세어 진행률·대역폭(`[fleet] bandwidth_mib`,
  통로에서 토큰 버킷 — QEMU `max-bandwidth`와 함께).
- 끊김: 통로가 끊기면 QEMU 쪽 소켓도 닫혀 미러·마이그레이션이 실패 → 되돌리기(§8.9). 다시 잇기는 없다(계획 20처럼 처음부터).
- **거절**:

| 안 | 거절 까닭 |
|---|---|
| (a) 노드끼리 바로 QEMU TLS(서로의 CA를 `ca-cert.pem`에 함께) | 사이트 사이에서 노드 주소가 보이고 포트 범위가 열려야 하며, 두 클러스터가 서로를 등록해 CA를 주고받아야 한다(역방향 신뢰). 같은 LAN의 클러스터에는 더 빠르므로 **후속**(`transport: direct`, §17) |
| (b) 원격 중계(`/remotes/{key}/api/*`)를 통로로 | 중계는 허브 API 노드를 한 번 더 거치고(브라우저 요청용), 원본 노드 S가 아니라 허브 노드에서 돈다 |
| (c) SSH 통로(Proxmox 클러스터 안 방식) | 새 비밀(SSH 키)·새 포트, 감사·권한이 API 밖으로 샌다 |
| (d) WireGuard 등 사이트 사이 VPN을 Orbivisor가 만듦 | 망 구성은 운영자 몫, 커널 모듈·키 관리 |
| (e) WebSocket 통로(Proxmox mtunnel) | 같은 일을 하지만 프레이밍·마스킹이 붙는다. HTTP/1.1 Upgrade 뒤 날 바이트가 더 단순하고, 앞단 프록시 대부분이 둘 다 넘긴다 |

### 8.3 받는 쪽 예약 — VM 기록 `incoming` (결정 4-2)
- `POST /fleet/incoming` 본문 `FleetIncomingRequest{protocol: 1, from: {cluster, cluster_id, ca_fingerprint, vm, task, user}, vm: {id, name, spec, labels}, node?, folder?,
  disks: [{volume, index, size_bytes, format, pool_identity?, target_pool}], networks: {원본: 대상}, security_groups: {…}, cpu_resolved, host_placement_hint?, qemu_version, accel, tpm, uefi}`
  (스펙은 A의 `VmSpec` 그대로 — 맵을 B가 적용). 받은 API 노드가 검사한다:
  1. 기능 `fleet-migrate`(409 `cluster_upgrading`), 규약 판 `protocol`(모르면 409 `fleet_protocol_unsupported`), 권한(§8.10).
  2. id·이름: 같은 VM id가 B에 있으면 409 `vm_exists`(옮겨 왔다 되돌아가는 VM이면 A 쪽 정리가 끝난 뒤), 이름이 있으면 409 `name_conflict`(`--name`으로 바꿈). 볼륨 id 겹침도 409.
  3. 맵 적용: NIC마다 대상 네트워크(없으면 409 `network_not_found`), 보안 그룹(없으면 409 `security_group_not_found`), MAC 겹침(B의 다른 VM NIC) 409 `mac_conflict`(라이브는 MAC을 바꿀 수 없음),
     SDN NIC는 같은 주소가 대상 서브넷 안이고 IPAM에서 비어 있어야(409 `ip_conflict`·`ip_out_of_subnet`) — 예약 때 IPAM에 그 MAC으로 잡음.
  4. 노드: `node`가 없으면 배치(지금 비우기와 같은 규칙 — `scheduler::node_fits_with` + 메모리·오버커밋·배치 규칙), 있으면 그 노드 판정. CPU는 받은 `cpu_resolved`로 `can_run`(§8.6), NUMA는 계획 64 판정,
     가속기(`accel`)가 다르면(KVM ↔ TCG) 409 `migration_unsupported`. QEMU 판은 T의 `qemu --version`과 같아야(409 `migration_incompatible`).
  5. 디스크: 디스크마다 `target_pool`이 T에서 쓸 수 있는 풀인지, 같은 저장소 판정(§8.4), 복사면 크기 같음(계획 42 §3.2 — 올림으로 크기가 바뀌면 409), 남은 공간.
  6. 폴더·할당량(계획 62): 대상 폴더의 할당량에 vCPU·메모리·디스크가 들어가야(409 `quota_exceeded`).
- 통과하면(`dry_run`이 아니면): **VM 기록을 만든다** — `spec` = 맵을 적용한 스펙(`node = T`, `power = running`), `status{phase: incoming, incoming: {from, task, lease_until, ticket_id,
  disks: [{volume, mode}], state: preparing}}`, 볼륨 기록(같은 id, `status.node = T`, 대상 풀, `status.incoming = true`). 그다음 T에 `MigrateIncoming`(요청에 `transport: tunnel`
  — `migration.rs`에 `#[serde(default)]` 칸, T는 유닉스 소켓으로 듣고 TLS 없이, `wait_migrating_here`가 `incoming` 기록도 받음)으로 받는 QEMU·볼륨·NBD를 준비하고 `state: ready`.
  응답 `{ticket, endpoints, disks: [{volume, mode}], lease_secs: 120}`.
- **잠금(hold)**: reconciler·HA·배치·비우기·균형 조정·백업 작업·예약 스냅샷은 `phase: incoming` VM을 건드리지 않는다(reconciler는 지금 `begin_migration` 보류처럼 건너뜀,
  나머지는 `incoming`을 "아직 이 클러스터 것이 아님"으로). API는 `incoming` VM의 모든 동작을 409 `vm_busy`. 목록·화면에는 "옮겨 오는 중(A에서)"으로 보인다.
- **임대**: `lease_until`(120초) — S가 30초마다 `POST /fleet/incoming/{vm}/renew`(통로가 일하는 동안 저절로도). 임대가 지났는데 확정 전이면 B의 리더 정리(janitor)가 **되돌림**:
  T에 `MigrateIncomingAbort`(받는 QEMU 끔), 만든 볼륨 지움(복사 모드만 — 같은 저장소 모드는 기록만), IPAM 풀기, VM·볼륨 기록 지움. 되돌림의 첫 쓰기는 VM 기록의
  `incoming.state: aborting`(revision 확인) — 확정 쓰기(§8.8)와 같은 기록을 다투므로 **둘 중 하나만** 이긴다.
- 거절: 따로 된 Kind `FleetIncoming` — 예약과 VM 기록을 따로 두면 확정이 두 기록 쓰기가 된다(Raft에 여러 기록 트랜잭션이 없음 — `orbivisor-cluster` `Command`는 기록 하나씩).
  VM 기록 하나가 예약·잠금·확정의 유일한 근거다.

### 8.4 디스크 — 복사 vs 같은 저장소 (결정 4-3)
- **복사(기본)**: 계획 42 그대로 — T가 대상 풀에 같은 id로 볼륨을 만들고 NBD로 내보내며(유닉스 소켓), S가 `blockdev-mirror`(sync full, background)로 통로 채널 `nbd`에 쓰고,
  `pause-before-switchover`에서 미러를 끝낸다. 형식은 대상 백엔드가 받는 것(qcow2 → raw 바뀜만), 0 영역은 `WRITE_ZEROES`로 흐르지 않음, dirty bitmap은 같은 형식일 때 따라감.
  기록 파일: T는 `migration-disks/{task}.json` 역할 `target`, S는 `source`(계획 42 §3.6 — 이 노드에서 볼륨을 지우는 유일한 근거)에 `fleet: {remote}`를 더함.
- **같은 저장소(빠른 길)**: 원본 디스크의 풀과 대상 풀이 **같은 백엔드**면 복사하지 않는다. 풀 정체 `pool_identity`(순수 함수, `orbivisor-types/src/storage.rs`):
  NFS `nfs://<server>/<export>`(server는 소문자·IPv6 괄호 정규화), RBD `rbd://<ceph fsid>/<pool>`(fsid는 풀을 켤 때 노드가 `ceph fsid`로 읽어 `PoolStatus.ceph_fsid`에 — 90-5).
  dir·LVM-thin·ZFS·공유 LVM(iSCSI)은 정체 없음 = 늘 복사(공유 LVM은 lvmlockd 잠금 공간을 두 클러스터가 함께 쓰는 것을 보장할 수 없어서). 같은 정체 + 같은 볼륨 id라
  T는 같은 파일·이미지를 연다(파일은 QEMU가 받는 쪽에서 비활성으로 열고 확정 때 잠금을 넘김 — 계획 20 §3, RBD는 배타 잠금 기능을 쓰지 않음). B는 예약 때 그 이미지가 **있는지**
  (`volume_info`) 확인하고(없으면 409 `shared_volume_missing` — 정체가 같아도 마운트가 다른 곳일 수 있음), 볼륨 기록을 `mode: shared`로.
- **같은 저장소 모드의 지우기 금지**: 확정 뒤 A는 그 볼륨의 **기록만** 지운다(백엔드 이미지를 지우지 않음 — 기록 파일 역할 `handed_over`). 되돌리기에서 B도 기록만 지운다.
  이 규칙을 고정물 시험으로 지킨다(§15 — "shared 모드 어떤 길에서도 `delete_volume`이 불리지 않음").
- 거절: 늘 복사 — 같은 Ceph·NFS를 두 클러스터가 쓰는 곳(흔한 캠퍼스 구성)에서 몇 TB를 쓸데없이 옮긴다. 거절: 같은 저장소면 볼륨 id를 새로 매기고 이름 바꾸기 — 백엔드 이름 바꾸기가
  확정과 따로 된 단계가 되어 실패 창이 넓어진다.

### 8.5 네트워크 맞추기
- 맵 `networks: {원본 이름: 대상 이름}`, 없는 이름은 같은 이름(계획 76 복원 맵과 같은 꼴·같은 CLI `--network old=new`). `security_groups`도 같다(대상 그룹의 규칙이 원본과 다르면 경고
  "rules differ: A has 5 rules, B has 3" — 규칙 해시 비교).
- **L2 이어짐 판정**(경고만, 막지 않음 — 망 바깥을 알 수 없음): 두 네트워크 모두 브리지(+VLAN)이고 VLAN이 같으면 `same?`("같은 VLAN 7 — 물리 망이 이어졌다면 주소 유지"),
  SDN 공급자 네트워크 둘이 같은 VLAN이면 같음, **오버레이(VXLAN·SDN Geneve)는 늘 `different`**(클러스터마다 따로인 L2 — §1.4) → 경고 "the guest keeps 10.0.5.7 but network
  app-net in B is a separate L2; peers in A will not reach it without routing". 화면이 칩(같음·모름·다름)으로, CLI가 경고 줄로, `dry_run`이 목록으로.
- 게스트는 MAC·IP를 그대로 쓴다(라이브). 대상 QEMU가 재개 때 GARP를 보낸다(지금 `announce-*`). SDN NIC의 주소는 B IPAM에 그 MAC으로 잡고(§8.3-3), 확정 뒤 A IPAM에서 푼다.
- QoS(`NicSpec.qos`)·방화벽은 대상 노드 에이전트가 VM 스펙대로 다시 만든다(NIC 그룹은 맵 적용 뒤 이름).

### 8.6 CPU·QEMU·기계 형
- **QEMU 판**: 정확히 같아야(지금 `Incompatible` 규칙을 그대로 — 판 없는 기계 형 `q35`·`virt` 때문, §1.3). 다르면 409 `migration_incompatible`과 "꺼서 옮기기(fleet-move)를 쓰세요".
- **CPU**: S가 원본 VM의 `cpu_resolved`를 보내고 B가 T의 카탈로그로 `cpu::can_run`(명명 모델·수준). `cluster` 모델 VM은 A의 기준으로 해석된 것이 그대로 간다 — B의 기준은 상관없음
  (다음 전원 껐다 켜기 때 B 기준으로, 보류 `cpu`가 보임 — 계획 63 §9와 같은 뜻).
- **`host`·`max` VM**: 클러스터 안에서는 경고만이지만 클러스터 사이는 노드 세대가 다를 가능성이 커 **막는다**(409 `cpu_incompatible`) — 단 원본·대상 노드의 카탈로그 해시가 같으면 통과,
  admin은 `force: true`로 넘김(감사 detail `force cpu`). TCG(`max`)끼리는 같은 QEMU 판이면 같음으로 본다(실험실).
- 가속기가 다르면(KVM ↔ TCG ↔ HVF) 막음. 아키텍처가 다르면 막음(`machine_arch_mismatch`).

### 8.7 UEFI 변수·vTPM
- 라이브: 클러스터 안과 같다 — QEMU가 pflash 내용과 swtpm 상태를 이동 흐름에 담아 T에서 재개 때 T의 파일에 쓴다. B는 확정 쓰기와 함께 `firmware_node = T`(`move_firmware_node`)를 적는다.
  A의 변수·TPM 파일은 원본 정리에서 지운다(VM이 이 클러스터를 떠남 — 클러스터 안에서는 남기던 것과 다름).
- 펌웨어 빌드(변수 템플릿 크기)가 다르면 QEMU가 pflash 크기 다름으로 실패 → 예약 때 T의 변수 템플릿 크기를 원본 크기와 견주어 미리 409 `firmware_mismatch`.
- Secure Boot·vTPM VM: 대상 노드에 swtpm·같은 SMM 설정이 있어야(지금 노드 판정 그대로).

### 8.8 정체와 주인 넘기기 (결정 4-4)
- **같은 id**: VM id·볼륨 id·MAC을 지킨다. 그래야 (a) 같은 저장소 모드가 이름 바꾸기 없이 되고(§8.4), (b) 계량(계획 87)·감사·외부 CMDB·Terraform이 클러스터를 넘어 같은 VM을 이어 볼 수 있으며,
  (c) 찾기가 옮기는 중인 두 기록을 하나로 합친다(§6). UUID v7은 클러스터 사이에서 겹치지 않는다고 보고, 겹치면 409 `vm_exists`(손으로 고침).
- **확정점은 B의 쓰기 하나**: `POST /fleet/incoming/{vm}/commit {task}` → B가 VM 기록을 `incoming.state == ready`·임대 안·같은 task일 때만 revision 확인 쓰기로
  `phase: running`(`incoming` 지움, `firmware_node = T`, `spec.node = T` 그대로)·볼륨 기록 `incoming` 지움(볼륨은 VM 확정 뒤 멱등 고치기 — 계획 42 §3.5의 `apply_disk_moves`처럼 T의 워커도 함).
  이 쓰기가 성공한 순간 VM은 B의 것이다. T의 reconciler가 `spec.node == T`인 VM을 맡아 받는 중 표시가 있는 멈춘 QEMU를 `cont`(지금 경로).
- **두 QEMU가 함께 도는 일은 없다**: T의 QEMU는 `-S`로 떠 확정 뒤에만 `cont`, S의 QEMU는 메모리를 보낸 뒤 `postmigrate`로 멈춰 있고 **확정되지 않았다고 확인한 뒤에만** `cont`(§8.9).
- **원본 정리**(확정 응답을 받은 뒤, S): `fleet_move.state: finalizing` → 원본 QEMU `quit`·탭 지움 → 복사한 원본 볼륨 `delete_volume`(기록 파일 `source`) / 같은 저장소는 기록만 →
  UEFI·TPM 파일 지움 → SDN IPAM 풀기 → **볼륨 기록과 VM 기록을 Raft에서 지움**(VM 지우기 Task를 쓰지 않음 — 그것은 디스크를 지운다). 지우기 전에 감사 `vm.fleet_migrate.out`
  (`detail: to=<B>/<T> task=… mode=copy|shared bytes=…`)과 설정 이력에 "다른 클러스터로 옮김"(출처 `task`) 한 줄. A의 계량 장부는 지움 사건을 "moved"로 닫는다(계획 87 장부에 지움 사유 칸이
  있으면 그 값, 없으면 지움과 같게 — 90-7이 확인).
- 원본 정리가 중간에 죽어도(확정 뒤) **확정은 되돌리지 않는다**: S가 다시 뜨면 Task는 "interrupted", S의 워커는 `fleet_move.state ∈ {committing, finalizing}`인 VM을 보면 **B에 묻고**
  (§8.9) 확정이면 정리를 이어 한다(멱등 — 이미 지운 것은 건너뜀).

### 8.9 실패와 되돌리기
| 언제 | 무엇이 | 결과 |
|---|---|---|
| 1~2 A 쪽 검사·B 미리 보기 | 409 | 아무것도 안 바뀜 |
| 3 예약 실패(B 검사·T 준비) | B가 만든 것 스스로 지움(예약 처리 안에서 보상) | S 되돌림: `phase = Running`, `fleet_move` 지움, Task 실패 `remote_rejected{code}` |
| 3~5 통로·디스크·메모리 실패, 시간 제한, 정체(10분 복사량 0) | S: 미러·마이그레이션 취소, `POST …/abort`(B가 받는 QEMU·볼륨·IPAM·기록 지움), 원본 `cont` | 원본이 계속 돎. abort가 닿지 않으면 B의 임대가 끝나 B 정리가 지움 |
| 6 기다림 실패(T QEMU가 completed 못 함) | 위와 같음 | 원본 계속 |
| 7 commit 응답 확정 실패(4xx `incoming_aborted`·`lease_expired`) | B가 이미 되돌렸거나 되돌리는 중 | 원본 `cont`(확정 안 됨이 확실) |
| 7 **commit 응답 모호**(시간 초과·연결 끊김·5xx) | S는 원본을 멈춘 채 `GET /fleet/incoming/{vm}`을 되풀이(`[fleet] commit_timeout` 10분) | `committed` → 원본 정리 / `aborted`·없음(그 task로) → 원본 `cont` / 끝내 모름 → **`in_doubt`** |
| `in_doubt` | VM은 어디서도 돌지 않음(S `postmigrate`, T `-S`이고 B 임대는 commit 요청이 왔다면 이미 확정, 아니면 임대 끝에 B가 되돌림) | `fleet_move.state: in_doubt`, 경보(기본 규칙 — 계획 79 안전망에 `fleet_move_in_doubt`), Task 실패 `fleet_commit_unknown`. `POST /vms/{key}/fleet-migrate/resolve`가 B에 다시 묻고 같은 판정. B에 끝내 닿지 않으면 admin이 `{force: "keep-source"}`(확인 글 입력) — **B가 확정했다면 두 벌이 돔**: 화면·CLI가 이 위험을 적고, B가 다시 보이면 찾기·개요가 "두 클러스터에 같은 VM id 실행 중" 빨간 띠 |
| 8 원본 정리 중 실패 | 확정은 그대로 | 다음 S 워커·`sweep`이 B에 확정을 확인하고 이어 정리 |
| S의 orbivisord가 3~6 중 죽음 | Task interrupted | S 워커가 `fleet_move`를 보고 B에 abort(닿지 않으면 임대에 맡김) 뒤 원본 `cont` — **지금 규칙의 "확정 전이면 cont"를 fleet에서는 "B에 확정이 아님을 확인했거나 commit을 보낸 적이 없을 때만"으로** (commit 전송 사실은 보내기 직전 `state: committing`으로 Raft에 남김) |
| T 또는 B가 죽음 | 통로 끊김 → 위 3~5 | 원본 계속, B가 다시 뜨면 임대 끝난 `incoming`을 지움 |

- 이 규약의 막힘(blocking) 창은 **commit 요청 하나**뿐이다(2단계 확정의 알려진 성질). 그동안 VM은 멈춰 있다 — 다운타임이 늘 뿐 두 벌이 도는 일은 없다(`force`를 쓰지 않는 한).
- 거절: A가 확정점(원본 기록에 "B로 넘김"을 쓰고 B가 그것을 확인한 뒤 켬) — B가 A에게 물을 토큰이 없다(역방향 신뢰). 거절: 제3의 조정자 — §4.2.

### 8.10 인증 — 원격 토큰·TLS (결정 4-5)
- A → B 모든 호출(예약·통로·renew·wait·commit·abort·상태)은 A의 `Remote`의 **저장한 토큰**과 **고정한 B CA**(`spec.ca_pem`)로. B가 A를 등록할 필요는 없다(역방향 신뢰 없음).
- B 쪽 토큰 주인에게 필요한 것: 대상 폴더의 **`vm.fleet_move`**(새 권한 — §12)와 `vm.create`, 대상 풀의 `storage.allocate`, 대상 네트워크의 `network.assign`. 범위 토큰(계획 62·88)이면 그 범위 안만.
  모자라면 예약이 403 → A에 409 `remote_rejected{code: forbidden}`.
- 통로는 토큰 + 표(ticket) 둘 다 맞아야 101(§8.2). 표만 훔쳐서는(토큰 없이) 안 되고 토큰만으로는 다른 VM의 통로를 열 수 없다.
- 데이터 길 TLS: S ↔ B API는 원격 CA 고정(rustls), B API ↔ T는 피어 mTLS. QEMU TLS는 끈다(§8.2).
- 원격 토큰이 바뀌거나(PUT) 원격이 지워지면 진행 중 옮기기는 다음 호출에서 실패 → 되돌리기. `Remote` 지우기는 진행 중 옮기기가 있으면 409 `remote_in_use`.

### 8.11 권한·감사
- A: VM의 **`vm.fleet_move`**(VM이 클러스터를 떠나므로 `vm.migrate`와 따로 — `vm.export`처럼 operator에 넣지 않음), + 그 원격 읽기. `force`(CPU)는 admin.
- 감사: A `vm.fleet_migrate.start`(요청자·대상·맵)·`.out`(확정)·`.rollback`·`.in_doubt`·`.resolve`, B(토큰 주인 주체 + `X-Orbivisor-On-Behalf-Of`) `vm.fleet_migrate.in`(예약)·
  `.commit`·`.abort`. 설정 이력은 A에 "옮김"으로 끝나고 B에 "다른 클러스터에서 옴"(출처 `task`, detail `from=<A>`)으로 시작.

### 8.12 VM에 딸린 것
| 딸린 것 | 처리 |
|---|---|
| 스냅샷(VM·디스크 내부), 볼륨 스냅샷(계획 88) | 막음 409 `migration_unsupported` "delete snapshots first"(복사하지 않음) |
| 복제 대상(계획 55 `status.replication`) | 막음 409 `vm_replicated`(복제를 끄고 옮김 — 복제본은 A에 남음) |
| CSI가 붙인 디스크(계획 88, 다른 VM에서 온 볼륨) | 그대로 디스크로 옮김(볼륨 하나), 경고 "attached by Kubernetes CSI in A" |
| 백업·백업 사본 | A에 남음(지운 VM의 백업 — 지금과 같음). 경고 "N backups stay in A" |
| 백업 작업·배치 규칙·HA 그룹·DR 보호·관측(`FlowWatch`) 구성원 | A에서 빠짐(VM id 참조). 미리 보기 경고 목록. HA 설정(`spec.ha`)은 B에 같은 이름 그룹이 없으면 빼고 경고 |
| 폴더·레이블·주석 | 폴더는 B의 대상 폴더(요청 `folder`, 없으면 토큰 주인이 만들 수 있는 루트), 레이블은 그대로 |
| 계량 장부·설정 이력·감사 | A에 남음(옮김으로 닫힘), B에서 새로 시작 — 같은 id로 이어 봄 |
| cloud-init seed | 스펙 그대로(`instance_id` 같음 — 게스트가 다시 적용하지 않음) |

### 8.13 시간 제한·진행률·대역폭
- 디스크 `[migration] disk_timeout`(12시간)·정체 10분, 메모리 `[migration] timeout`(30분) — 지금 값 그대로. 예약 120초, commit 모호 10분(`[fleet] commit_timeout`).
- 진행률 `TaskProgress{stage: reserving|copying-disks|migrating-memory|committing|finalizing, done_bytes, total_bytes}`, `/fleet/moves`와 CLI가 보임. 대역폭 `[fleet] bandwidth_mib`
  (0 = 제한 없음)·요청마다 `bandwidth_mib`. WAN에서 수렴하지 않으면 `auto-converge`(지금 켜짐)가 게스트를 늦추고 시간 제한이 끝낸다 — 안내서에 "링크 대역폭 < 게스트 쓰기 속도면 꺼서 옮기기".

## 9. 꺼진 채 옮기기 (결정 5)

- `POST /vms/{key}/fleet-move {remote, node?, folder?, name?, pools, networks, security_groups, new_ips: false, start: false}` → Task `vm-fleet-move`(꺼진 VM — 켜져 있으면 409 `vm_running`,
  `?shutdown=true`면 ACPI 끄기 뒤). **라이브가 막히는 경우의 길**: QEMU 판 다름, CPU 벤더·세대 다름(`cpu_resolved`를 지우고 B가 다음 켤 때 새로 해석), 가속기 다름, WAN이 느림.
- 같은 예약(§8.3 — `power: stopped`, QEMU·CPU 검사 없음)·같은 통로·같은 확정(§8.8)·같은 정리. 다른 점은 데이터 길뿐:
  - 디스크: T가 대상 볼륨을 만들고 `qemu-nbd`(쓰기, 유닉스 소켓 — 계획 68의 내보내기를 쓰기로 넓힘)로 내보냄, S가 `volume_source`로 연 원본을 `qemu-img convert -n -O raw --target-image-opts
    driver=nbd,server.type=unix,…`(통로 채널 `nbd`)로 씀. 0 영역은 `--target-is-zero`(새 볼륨)로 건너뜀. 같은 저장소면 복사 없음(§8.4).
  - UEFI 변수·TPM 상태 파일: 통로 채널 `file:uefi-vars`·`file:tpm`으로 보내고 T가 임시 파일 → fsync → 이름 바꾸기(계획 21 `UefiVars` 받기와 같은 규칙, 크기 상한 256 MiB, 템플릿 크기 다르면 버리고 경고).
  - `new_ips: true`면 SDN NIC 주소를 B IPAM에서 새로 받음(라이브에서는 안 됨). 다른 IP 바꾸기(cloud-init)는 계획 76 DR 계획 길.
- `start: true`면 확정 뒤 B에서 켬(B의 켜기 Task). 실패해도 옮기기는 성공(경고).
- 거절: 계획 80의 DR 계획 길(백업 → 복제 → 복원)을 꺼진 채 옮기기로 — 백업 풀이 양쪽에 필요하고 디스크를 세 번 쓰며(백업·사본·복원) VM이 새 id·새 MAC이 되고 원본을 사람이 지운다.
  그 길은 **여러 VM·차례·IP 바꾸기**용으로 남기고 마법사에서 고르게 한다(§7.6).

## 10. 판·호환·업그레이드

### 10.1 기능 상수(`FEATURES` 끝)
- **`fleet-view`**: `GET /fleet/summary`·`/fleet/inventory`(회원 쪽), `GET /fleet`·`/fleet/search`·`ReadFleet` 피어 RPC·`FleetCollector`(허브 쪽), 중계 WebSocket(watch·콘솔), 허용 목록 넓힘.
  허브 쪽 끝점은 허브의 모든 노드가 알릴 때만(409 `cluster_upgrading`), 회원 쪽은 그 노드가 알면 답함(요약은 로컬 셈이라 섞인 판에서도 됨 — 옛 노드의 숫자는 그 노드 상태에서).
- **`fleet-migrate`**: VM 단계 `incoming`·`VmStatus.incoming`·`VmStatus.fleet_move`·`TaskOp::VmFleetMigrate`·`VmFleetMove`·권한 `vm.fleet_move`·`/fleet/incoming*`·통로·피어 RPC
  `FleetTunnel`·`MigrateIncomingRequest.transport`·`PoolStatus.ceph_fsid`. **양쪽 클러스터의 모든 노드**가 알아야 한다: 로컬은 `require_feature`(409 `cluster_upgrading`),
  원격은 `GET /cluster/features`(원격 토큰)에 없으면 409 **`remote_upgrading`**(`details{remote, feature}` — 원격 쪽 이야기라 코드를 나눔, 화면 문구 "B를 먼저 올리세요").
- 옛 노드는 `VmPhase::Incoming`·새 칸을 풀지 못한다(`VmPhase`에 모르는 값 받기가 없음) — 기능 게이트 뒤에서만 쓰므로 섞인 판에서 생기지 않는다(계획 88-4·89-1과 같은 판단).
- 규약 판 `fleet_protocol: 1`(요약·예약 본문). 두 클러스터 판이 달라도 규약 판이 같으면 옮긴다(Orbivisor 판을 같게 요구하지 않음 — QEMU 판만).

### 10.2 data-format
- `data-format.txt`: 저장 자료형이 바뀌는 단계(90-1 요약 응답만 — 같은 번호, 90-5 VM·볼륨·Task·권한·풀 status)마다 **같은 번호 1**로 지문 한 줄 + 판단 주석("앞 판이 풀지 못하지만 기능 상수
  `fleet-migrate` 뒤에서만 쓰므로 섞인 판에서 생기지 않음, 쓴 뒤 옛 판으로 되돌리기는 지원하지 않음"). `fleet-cache.json`은 `cluster.redb` 밖 노드 로컬 캐시(자체 판 1, 모르면 버림).

### 10.3 업그레이드 중
- 허브가 롤링 업그레이드 중이면 `/fleet`은 409지만 `/remotes`(지금 화면)는 그대로. 원격이 업그레이드 중(`summary.upgrading`)이면 카드에 표시하고 그 원격으로 옮기기는 409 `remote_upgrading`.
- 진행 중 옮기기가 있는 동안 S·T의 노드 비우기(계획 39)는 그 VM을 기다린다(지금 마이그레이션과 같은 바쁨).

## 11. API·CLI 요약

| 끝점 | 어디 | 무엇 | 권한 |
|---|---|---|---|
| `GET /fleet/summary`, `GET /fleet/inventory`(ETag) | 회원 | 요약·조밀한 인벤토리 | `cluster.read`(볼 수 없는 VM 빠짐) |
| `GET /fleet` | 허브 | 클러스터들(자기 포함) 요약 + 신선함 | `cluster.read` |
| `GET /fleet/clusters/{cluster}` | 허브 | 한 클러스터 요약·노드 칸·인벤토리 쪽(페이지) | `cluster.read` |
| `GET /fleet/search?q&kind&cluster&state&limit` | 허브 | 찾기 | `cluster.read` |
| `GET /fleet/moves` | 허브 | 들고 나는 옮기기(진행 중 + 30일) | `cluster.read`(VM 줄은 VM 읽기로 거름) |
| `/remotes/{key}/api/watch`, `/remotes/{key}/api/vms/{id}/console`(WebSocket) | 허브 | 중계 watch·콘솔 | `Remote` 읽기 / 루트 `vm.console` |
| `POST /vms/{key}/fleet-migrate`(`?dry_run=true`) | 원본 | 라이브 옮기기 → 202 Task / 200 미리 보기 | `vm.fleet_move`(+ `force` admin) |
| `POST /vms/{key}/fleet-move`(`?dry_run=true`) | 원본 | 꺼진 채 옮기기 | `vm.fleet_move` |
| `POST /vms/{key}/fleet-migrate/resolve {force?}` | 원본 | `in_doubt` 풀기 | `vm.fleet_move`, `force`는 admin |
| `POST /fleet/incoming`(`?dry_run=true`) | 대상 | 예약·미리 보기 | 토큰 주인 §8.10 |
| `GET /fleet/incoming/{vm}`, `POST /fleet/incoming/{vm}/{renew\|wait\|commit\|abort}` | 대상 | 상태·임대·기다림·확정·되돌림 | 같은 토큰 + 그 예약의 task |
| `GET /fleet/incoming/{vm}/tunnel/{channel}`(Upgrade) | 대상 | 통로 | 토큰 + 표. **OpenAPI 밖**(중계처럼 날 바이트) |

- OpenAPI: 위(통로·중계 WebSocket 빼고) 모두, 스키마 `FleetSummary`·`FleetInventory`·`InventoryRow`·`FleetCluster`·`FleetSearchResult`·`FleetMove`·`FleetMigrateRequest`·
  `FleetMigratePreview`·`FleetIncomingRequest`·`FleetIncomingStatus`, 오류 코드 `remote_upgrading`·`remote_rejected`·`fleet_protocol_unsupported`·`vm_exists`·`name_conflict`·`mac_conflict`·
  `ip_conflict`·`cpu_incompatible`·`firmware_mismatch`·`shared_volume_missing`·`incoming_aborted`·`lease_expired`·`fleet_commit_unknown`·`remote_in_use`·`remote_limit`·`fleet_unavailable`·`vm_replicated`.
  `web/src/api/schema.d.ts` 다시 만듦. Terraform은 바꾸지 않는다(옮기기는 동작이지 선언 상태가 아님 — 리소스 `orbivisor_vm`의 클러스터 바뀜은 공급자 범위 밖, 안내서에 적음).
- CLI(`orbivisorctl`):
  `fleet status`(클러스터 표 — 이름·버전·신선함·노드·VM·경보·CPU·메모리), `fleet nodes [--cluster]`(노드 칸 표), `fleet search <q> [--kind] [--cluster] [-o json]`, `fleet moves`,
  `vm fleet-migrate VM --remote B [--node N] [--folder F] [--name X] [--pool P | --pool src=dst …] [--network a=b …] [--security-group a=b …] [--bandwidth MIB] [--force-cpu] [--dry-run] [--wait]`
  (기다리며 단계·바이트, 경고 줄, `in_doubt`면 종료 코드 3과 `vm fleet-resolve` 안내), `vm fleet-move VM --remote B … [--new-ips] [--start] [--shutdown]`, `vm fleet-resolve VM [--force-keep-source]`.
  `remote …`는 그대로(`remote list`가 신선함 열을 더함).

## 12. 권한 (결정 6)
- 새 권한 **`vm.fleet_move`**(33번째): "VM을 다른 클러스터로 내보내기·다른 클러스터에서 받기". VM 객체(원본)·폴더(대상 — 받기)에 걸림, 폴더 상속. **operator에 넣지 않는다**
  (VM 디스크 전체와 소유가 클러스터 밖으로 나감 — `vm.export`·`backup.file_restore`와 같은 판단). 내장 admin만, 그 밖에는 grant로.
- fleet 보기·찾기·옮기기 목록: `cluster.read`(지금 원격 읽기와 같은 무게 — 원격의 숫자·VM 목록은 이미 viewer가 중계로 읽음). 중계 쓰기는 지금처럼 허브 admin.
- 콘솔 중계: 허브 **루트 `vm.console`**(원격 VM은 허브에 객체가 없어 폴더 grant를 걸 자리가 없음 — 루트 grant만 셈) + 원격 쪽 토큰 주인의 `vm.console`. operator 내장은 루트 `vm.console`을 가짐.
- 허브 사용자의 원격 쪽 신원은 토큰 주인 하나다(§3.2). 원격 관리자는 토큰의 역할·범위로 허브가 할 수 있는 일을 정한다 — 안내서에 "허브용 토큰은 viewer + 콘솔만, 옮기기 받기용은
  `vm.fleet_move`를 받은 폴더 범위 토큰" 권장 구성.

## 13. 보안
- 원격 토큰은 지금처럼 Raft의 `RemoteSpec.token`(응답·watch에 없음). 이 계획으로 그 토큰의 쓰임이 늘어난다(콘솔·옮기기 받기) — 원격 쪽 최소 권한 토큰이 방어선(§12).
- 통로: 원격 CA 고정 TLS + 토큰 + HMAC 표(30분, 그 예약에 묶임). B는 통로 요청의 VM이 `incoming`이고 표의 task가 그 기록의 task일 때만 101. 통로 연결 수 상한(예약마다 채널 16).
- QEMU 데이터는 모든 망 구간에서 TLS(통로 TLS·피어 mTLS). 유닉스 소켓은 0600·orbivisord 실행 디렉터리.
- 받는 쪽이 받은 스펙을 믿지 않는다: B는 `VmSpec` 검증(지금 만들기 검사 — 장치·경로·이름 규칙, 호스트 경로 패스스루(PCI·USB) 있는 VM은 막음 409 `migration_unsupported`)을 그대로.
- 같은 저장소 모드는 B가 A의 디스크 이미지 이름(볼륨 id)을 가리키게 된다 — B 토큰 주인이 그 풀의 `storage.allocate`를 가져야 하고, 이미지가 그 풀에 이미 있어야(§8.4). 남의 볼륨 id를
  찍어 넣는 공격은 "B에 그 id 기록이 없음 + 그 풀에 이미지 있음"이면 성립하므로, **같은 저장소 모드는 A가 그 볼륨을 `Migrating` VM의 디스크로 가진 동안만**: B가 예약 때 A에게 묻지는 못하므로
  표 대신 `pool_identity` + A의 `from.ca_fingerprint`가 B에 등록된 `Remote`의 지문과 같을 때만 같은 저장소 모드를 허락한다(서로 등록한 클러스터 사이만 — 아니면 늘 복사). 결정 §18 물음 6.
- 서비스 거부: 예약 상한(B마다 진행 중 `incoming` 8개, 409 `fleet_busy`), 중계 WebSocket 상한, 수집 동시 8.

## 14. 실험실 (결정 7)

### 14.1 안
| 안 | 내용 | 판단 |
|---|---|---|
| **(A) 실험실 둘을 한 노드 클러스터 둘로 나눔(채택)** | svc02를 클러스터에서 빼고 새 클러스터 `lab-b`로 띄움 → A=`lab`(svc01), B=`lab-b`(svc02). 90-10 끝에 svc02를 다시 `lab`에 합침 | 실제 두 호스트 사이 통로·TCG 마이그레이션·서로 다른 Raft·CA. 같은 `/opt/qemu` 판. 비용: 그동안 2노드 클러스터 실험(HA·클러스터 안 마이그레이션)을 못 함 |
| (B) 둘째 클러스터를 VM 안에 | svc01의 VM(메모리 3 GiB)에 orbivisord를 깔아 B로 | 실험실은 이미 TCG라 VM 안의 게스트는 **TCG 안의 TCG**(중첩 KVM 없음) — 게스트 하나 켜는 데 수십 분, 라이브 마이그레이션은 사실상 불가. 노드 7.6 GB에 A의 VM과 B의 VM·그 안 게스트가 겹침. **물러설 길**로만(나누기를 못 하는 날 fleet 보기·꺼진 채 옮기기 확인) |
| (C) 한 호스트에 orbivisord 둘 | `migration-it`처럼 데이터 디렉터리·포트를 나눠 클러스터 둘 | systemd 스코프·탭 이름·nft 테이블·OVN이 겹쳐 NIC 있는 VM을 못 돌림. **자동 시험(`fleet-it`)용**으로 씀(NIC·스코프 없이) |

### 14.2 순서(90-10)
- 준비: `lab-split.sh`(svc02 `node remove` → svc02 데이터 디렉터리 치움 → `orbivisord init --cluster lab-b`) — 두 클러스터 다 한 노드라 투표 멤버 1. 서로 원격 등록(A에 B: admin 토큰,
  B에 A: viewer 토큰 — 허브 둘, 같은 저장소 모드는 안 씀(실험실에 NFS·Ceph 없음 — 단위·API·`fleet-it`의 NFS 흉내로만)).
- 각 클러스터에 같은 이름 네트워크 `lan`(브리지)과 SDN 네트워크 `app`(같은 CIDR), dir 풀 `local`. VM 둘(Debian 12 arm64 클라우드 이미지, 512 MiB, 디스크 4 GiB): `mv-1`(UEFI — aarch64 virt는 늘 UEFI,
  게스트에서 `efivar`로 변수 하나 씀, 게스트 안 1초마다 카운터 파일 쓰기·`/proc/uptime` 기록), `mv-2`(vTPM, SDN `app`에 IPAM 주소).
- 보기: A에서 `/fleet` 카드 둘·노드 칸·경보(B에서 일부러 경보 하나), `fleet search mv-` · `ip:<mv-2 주소>`가 B의 줄, 들어가기 `/fleet/c/lab-b/vms/<id>` 모니터가 watch 중계로 움직임,
  콘솔 중계(로그인 화면 문자열), B의 orbivisord를 멈춰 카드 `stale → unreachable` → 다시 켜 `fresh`.
- 라이브: `vm fleet-migrate mv-1 --remote lab-b --network lan=lan --dry-run`(경고: `lan` L2 모름) → 실제(디스크 복사 4 GiB TCG — 시간·다운타임 잼) → 게스트 카운터 끊김 없음·`uptime` 이어짐·
  변수 그대로(B에서 재부팅 뒤에도), A에 VM·볼륨 기록 없음·A 풀 파일 지워짐, B에 같은 id, 감사 양쪽, `/fleet/moves` 기록. `mv-2`를 SDN `app`으로(IP 그대로, B IPAM 잡힘, A IPAM 풀림, vTPM 유지 — 게스트 `tpm2_pcrread` 같음).
- 실패: 복사 중 B orbivisord 죽이기 → A 되돌림·원본 계속·B 다시 뜨면 `incoming` 치움. 장애 주입(계획 79 `fault-it` 빌드)으로 commit 응답 버리기 → B 확정 + A `committing` → A가 상태 물어 정리.
  commit 전 망 끊기 → `in_doubt` → 망 되살려 `resolve`.
- 꺼서 옮기기: `vm fleet-move mv-1 --remote lab --start`(B → A로 되돌림, 같은 id).
- 잴 것: 통로 처리량(TCG 게스트라도 통로 자체는 `fleet-it` 흉내 흐름으로 MB/s), 수집기 CPU·메모리, 마이그레이션 시간·다운타임(`query-migrate` `downtime`).
- 치우기 → `lab-join.sh`(svc02 데이터 치움 → `lab`에 다시 합류) → 2노드 상태 확인(계획 89 실험실 전 상태와 같음).
- **한계**: aarch64 TCG라 처리량·다운타임 숫자는 참고만, x86 숫자는 탐침 `linux-kvm`의 `fleet-it` "PROBE" 줄. 같은 저장소 모드는 실험실에서 못 봄(NFS·Ceph 없음).

### 14.3 fleet 흉내 서버(규모)
- 시험 도구 `crates/orbivisor-api/tests/common/fleet_sim.rs`(+ 실험실용 작은 바이너리 기능 `fleet-sim`): 가짜 회원 N개가 `/cluster/ca`·`/auth/whoami`·`/cluster/features`·`/fleet/summary`·
  `/fleet/inventory`를 답함(노드 수·VM 수·바뀜 빈도 인자). 허브 `Env`가 원격 64 × 노드 64 × VM 5,000을 등록하고 수집기 메모리·한 바퀴 시간·찾기 시간을 잰다(기준 넘으면 실패 — §5.5).
  실험실 svc01에서 실제 orbivisord 허브로 한 번(원격 8 × 노드 32 × VM 2,000).

## 15. 시험

| 층 | 무엇 | 어디서 |
|---|---|---|
| Rust 단위 | 요약·인벤토리 셈(메모리 표 → 줄, ETag 바뀜), 찾기 질의 파서·맞춤·합치기(옮기는 중 한 줄), 신선함 상태 전이, 캐시 상한 버림, `pool_identity` 표(NFS 정규화·RBD fsid·정체 없음), 맵 적용·L2 판정 표, `host` CPU 막기·카탈로그 해시 같음, 예약 검사 순서, 확정·되돌림 경합(같은 revision — 하나만 이김), `in_doubt` 판정 표, 표 HMAC 왕복·만료, 통로 바이트 잇기(메모리 파이프), **같은 저장소 모드는 어떤 길에서도 `delete_volume`이 없음**(가짜 저장소 기록), 원본 정리 멱등 | 이 Mac·svc01 |
| Rust API(FakeStorage, 두 `Env` — 계획 37의 `serve_tls`) | 회원 끝점 권한·ETag 304·볼 수 없는 VM 빠짐, 허브 수집(원격 둘·하나 꺼짐 → `unreachable`·옛 원격 `limited`)·`ReadFleet`(비리더 API 노드)·찾기, 중계 WebSocket(watch 사건 지나감·권한·원격 403 닫힘, 콘솔은 가짜 VNC 바이트 왕복), `fleet-migrate` 검사 409 표(스냅샷·복제·`remote_upgrading`·`cluster_upgrading`·`remote_rejected` 그대로), 예약(맵·MAC·IP·이름·id·할당량·노드 판정), 임대 끝 되돌림, commit/abort 경합, MockHypervisor로 두 클러스터 라이브 흐름(성공·디스크 실패·commit 모호 → 상태 물음 → 정리·`in_doubt` → resolve), 꺼진 채 옮기기, 감사 양쪽, OpenAPI 경로표 | 이 Mac·svc01 일반 시험 |
| 웹 vitest | 메뉴 넘기기 `/remotes` → `/fleet`, 개요 카드·신선함 칩·노드 칸 상한, 찾기·옮기는 중 한 줄, `ApiScopeProvider`(범위 없으면 요청 그대로 — 기존 시험 바뀜 0, 범위면 중계 주소·열쇠 머리), 들어가기 화면 표(`remoteRoutes`), 콘솔 중계 주소, 옮기기 대화상자(원격 고르기·맵·L2 칩·미리 보기 막힘·꺼서 옮기기 권함), `/fleet/moves`·`in_doubt` 풀기, 옛 서버·권한 없음. 스크린샷 1440·390 × ko/en 넘침 0·axe 0 | 이 Mac |
| `fleet-it`(orbivisord, Linux root 또는 이 Mac TCG) | 한 호스트 orbivisord 둘 = 클러스터 둘(NIC·스코프 없이 — `migration-it`과 같은 틀): 원격 등록 → 공유 아닌 dir 풀 qcow2 VM 라이브 옮기기(디스크 복사·UEFI 변수 표식) → 원본 기록·파일 없음, 대상 `running`, 통로 처리량 PROBE, 통로 끊어 되돌림, 꺼진 채 옮기기, 같은 저장소 모드(두 클러스터가 같은 디렉터리를 NFS 대신 같은 경로 dir 풀 + 시험용 정체 덮어쓰기)에서 지우기 없음 | 이 Mac, GitHub 탐침 `linux-kvm` |
| 실험실 | §14.2 | svc01·svc02 |

- GitHub 탐침은 `linux-kvm`·`ldap`·`package`만 쓴다 — 이 계획은 `linux-kvm`에 `fleet-it` 하나를 더한다(`ldap`·`package`는 바뀜 없음, 탐침에서 `check` 작업은 빠짐 — 새 API 시험은 FakeStorage).
  일반 시험은 svc01.

## 16. 위험
| 위험 | 대응 |
|---|---|
| commit 응답 모호 → VM이 멈춘 채 기다림, 사람이 `force`를 잘못 쓰면 두 벌 | 막힘 창은 commit 하나(§8.9), 10분 다시 묻기, `in_doubt` 경보, `force`는 admin·확인 글·두 벌 탐지 띠. 장애 주입 시험 |
| 같은 저장소 모드에서 잘못 지움(원본이 B 것이 된 이미지를 지움, 또는 정체가 같아 보이나 다른 저장소) | 역할 `handed_over` 기록 파일, 지우기 금지 고정물 시험, B가 이미지 있음 확인, 서로 등록한 클러스터만(§13), NFS·RBD만 |
| 통로 처리량(사용자 공간 복사·TLS·피어 한 번 더) | T 바로 잇기 먼저, 채널마다 큰 버퍼·`splice` 없이도 1 GB/s 목표를 x86 탐침 PROBE로 잼, 못 미치면 후속 `transport: direct`(§17) |
| WAN에서 수렴 안 함·긴 다운타임 | auto-converge·대역폭·시간 제한, 미리 보기에 "예상 복사 시간"(디스크 바이트/대역폭), 안내서가 꺼서 옮기기를 권함 |
| 오버레이 네트워크(L2 아님)로 옮긴 VM이 조용히 끊김 | L2 판정 칩·경고·미리 보기(막지는 않음 — 라우팅이 있을 수 있음) |
| QEMU 판이 다른 클러스터 사이(흔함 — 클러스터마다 업그레이드 시점이 다름) | 라이브는 같은 판만, 꺼서 옮기기를 권함, 판 붙은 기계 형 고정은 후속 |
| `host` CPU VM이 다른 세대로 가 게스트가 멈춤 | 클러스터 사이는 막음(카탈로그 해시 같을 때만), `force`는 admin |
| 원격 토큰의 힘이 커짐(콘솔·받기) | `vm.fleet_move` 따로, 원격 쪽 최소 권한 토큰 안내, 감사 `On-Behalf-Of` |
| 앞단 프록시가 Upgrade를 안 넘김 | T 바로 잇기 먼저, 안내서 설정, 분명한 오류 |
| 수집기·캐시가 커짐(원격 64 × VM 5,000) | 128 MiB 상한, 큰 원격부터 인벤토리 버림, 흉내 서버 시험 |
| 낡은 화면을 믿고 잘못 판단 | 모든 카드·줄에 나이·신선함 칩, 찾기 결과 `incomplete` |
| VM에 딸린 참조(백업 작업·규칙·DR·관측)가 A에 남거나 빠짐 | 미리 보기 경고 목록, A에서 정리(§8.12) |
| 실험실 나누기가 2노드 실험을 멈춤 | 90-10 한 번에 나누고 합치는 스크립트, 합친 뒤 2노드 확인. 못 나누는 날은 (B) VM 안 클러스터로 보기·꺼서 옮기기만 |
| 웹 화면을 범위 클라이언트로 바꾸다 지금 화면이 깨짐 | 범위가 없으면 요청 바이트 그대로(시험), 들어가기 화면만 바꿈, 기존 vitest 바뀜 0 |

## 17. 범위 밖·후속
- `transport: direct`(노드끼리 QEMU TLS, 서로 등록한 클러스터의 CA 묶음), 판 붙은 기계 형 고정(`pc-q35-11.1`을 켤 때 기록해 새 판 QEMU로 라이브), 사후 복사.
- 사용자마다 원격 토큰(같은 OIDC 영역이면 토큰 교환), 원격 화면 전부, 클러스터 사이 HA·자동 배치·용량 균형, 여러 VM 묶어 옮기기(DR 계획과 합치기).
- 스냅샷·복제본 함께 옮기기, 같은 저장소 모드의 공유 LVM, 옮기며 IP 바꾸기(cloud-init) — 지금은 DR 계획 길.
- fleet 경보(원격 경보를 허브 알림 대상으로 보내기), fleet 단위 보고서(계량 합치기 — 같은 VM id로 이을 수 있음).

## 18. 주인에게 물을 것 (권고 기본값과 함께)
1. **플릿 모델** — 주권 클러스터 + 허브 보기(읽기 모음) + 일대일 옮기기. 대안: 전역 제어부(연합 Raft), 따로 둔 관리 기기. 권고: **주권 + 허브**(§4).
2. **모으는 길** — 회원 쪽 새 요약·조밀한 인벤토리 끝점(ETag) + 허브 리더 수집 15초 + 노드 로컬 캐시 파일. 대안: 지금 통째 읽기 유지, 원격 watch 상시. 권고: **새 끝점**(§5).
3. **들어가기** — 지금 화면을 API 범위 갈아 끼우기로 중계 위에서(고른 화면만) + watch·콘솔 WebSocket 중계. 대안: 원격 웹을 새 탭으로만. 권고: **범위 갈아 끼우기**(§7.3).
4. **데이터 길** — 대상 API를 거치는 HTTPS Upgrade 통로(QEMU는 유닉스 소켓, TLS는 통로). 대안: 노드끼리 바로 QEMU TLS(서로의 CA). 권고: **통로**, 바로 잇기는 후속(§8.2).
5. **확정점** — 대상 VM 기록 쓰기 한 번, 모호하면 멈춘 채 다시 묻고 `in_doubt`는 사람이 풂. 권고: **그대로**(§8.8·§8.9).
6. **같은 저장소 모드** — NFS·RBD 정체가 같고 두 클러스터가 서로 등록했을 때만 복사 없이 넘김. 대안: 늘 복사. 권고: **그대로**(§8.4·§13).
7. **같은 id** — VM·볼륨 id·MAC 유지. 대안: 대상에서 새 id. 권고: **같은 id**(§8.8).
8. **`host` CPU VM** — 클러스터 사이는 카탈로그 해시가 같을 때만, `force`는 admin. 권고: **그대로**(§8.6).
9. **권한** — 새 `vm.fleet_move`(operator에 넣지 않음), fleet 보기 `cluster.read`, 콘솔 중계 루트 `vm.console`, 중계 쓰기는 허브 admin 그대로. 권고: **그대로**(§12).
10. **원격 기능 없음 코드** — 409 `remote_upgrading`(로컬은 `cluster_upgrading`). 권고: **코드 나눔**(§10.1).
11. **웹 자리** — "원격 클러스터"를 "전체 클러스터"(`/fleet`)로 바꿔 관리 묶음으로, 탭 넷. 권고: **그대로**(§7.1).
12. **실험실** — svc01·svc02를 한 노드 클러스터 둘로 잠깐 나눔(끝에 다시 합침). 대안: VM 안 둘째 클러스터(TCG 안 TCG). 권고: **나눔**(§14).
13. **꺼진 채 옮기기** — 같은 예약·통로·확정으로 새로(같은 id). DR 계획 길은 여러 VM·IP 바꾸기용으로 남김. 권고: **새로**(§9).

**결정(추천안 채택, 2026-12-06)** — 주인의 답이 없어 위 권고를 그대로 따른다(계획 90 단계의 기준). 답이 오면 해당 단계 앞에서 바꾼다.
