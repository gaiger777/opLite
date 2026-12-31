# 여러 클러스터(fleet)

사이트·장애 영역·관리 경계(데이터센터마다, 운영·개발, 고객마다)로 나뉜 Orbivisor 클러스터들을 **어느 클러스터에서든**(허브) 한 화면으로 보고,
모든 클러스터의 VM·노드·네트워크·풀을 한 번에 찾고, 원격 클러스터의 화면에 그대로 들어가며, VM을 다른 클러스터로 **라이브로** 또는 **콜드**로 옮긴다(계획 90).
클러스터들 위에 새 제어부는 없다: 각 클러스터는 따로 돌고(주권 클러스터), 허브는 자기가 등록한 원격들을 모아 볼 뿐이며, 옮기기는 두 클러스터 사이의 일대일이다.
처음 보는 사람은 [README](../../README.md)의 빠른 시작부터. 원격 등록의 바탕(토큰·CA 지문·중계)은 [백업·복제·가져오기의 원격 클러스터](backup.md#원격-클러스터),
클러스터 안 마이그레이션은 [가상 머신](vms.md), GPU VM의 fleet 옮기기는 [GPU](gpu.md#복원drfleet)에 있다. 설계는 [fleet 설계](../superpowers/specs/2026-12-06-fleet-design.md).

- [쓸 수 있는 때와 권한](#쓸-수-있는-때와-권한)
- [원격 잇기와 토큰 구성](#원격-잇기와-토큰-구성)
- [한 화면으로 보기](#한-화면으로-보기)
- [찾기](#찾기)
- [원격 화면에 들어가기](#원격-화면에-들어가기)
- [라이브로 옮기기](#라이브로-옮기기)
- [콜드 마이그레이션](#콜드-마이그레이션)
- [모르는 확정 풀기(in_doubt)](#모르는-확정-풀기in_doubt)
- [앞단 프록시](#앞단-프록시)
- [설정](#설정)
- [한계](#한계)

## 쓸 수 있는 때와 권한

- **기능.** 한 화면·찾기는 노드 기능 `fleet-view`, 옮기기는 `fleet-migrate`다. 허브 쪽 끝점(`/fleet`·찾기·중계 WebSocket)과 옮기기는 그 클러스터의 모든 노드가
  기능을 알릴 때만 받는다(아니면 **409** `cluster_upgrading`). 원격이 `fleet-view`를 모르는 옛 판이면 허브는 그 원격을 `limited`로 보이고 숫자 몇 개와 VM·노드 줄만 모은다
  (화면에 "이 클러스터를 올리면 건강·경보·찾기가 온전해집니다").
- **보기·찾기·옮기기 목록**: 허브의 `cluster.read`(viewer 이상). 볼 수 없는 VM은 빠진다.
- **원격 등록·고치기·지우기, 중계로 바꾸는 요청**: 허브 admin.
- **원격 콘솔**: 허브의 **루트** `vm.console`(원격 VM은 허브에 객체가 없어 폴더 grant는 세지 않는다) + 원격 쪽 토큰 주인의 `vm.console`. operator 내장 역할은 루트 `vm.console`을 가진다.
- **옮기기**: 원본 VM의 **`vm.fleet_move`**. VM 디스크 전체와 소유가 클러스터 밖으로 나가므로 operator에 넣지 않았다 — 내장 admin만 가지고, 그 밖에는 grant로 준다.
  `--force-cpu`는 admin. 받는 쪽은 원격 토큰 주인에게 대상 폴더의 `vm.fleet_move`·`vm.create`, 대상 풀의 `storage.allocate`, 대상 네트워크의 `network.assign`이 있어야 한다.
- **감사**: 원본 `vm.fleet_migrate.start`·`.out`·`.rollback`·`.in_doubt`·`.resolve`, 대상(토큰 주인 + 허브 사용자 이름은 detail) `vm.fleet_migrate.in`·`.commit`·`.abort`,
  원격 콘솔 `remote.console`. 설정 이력은 원본에서 "다른 클러스터로 옮김"으로 끝나고 대상에서 "다른 클러스터에서 옴"으로 시작한다.

## 원격 잇기와 토큰 구성

원격 등록은 [원격 클러스터](backup.md#원격-클러스터)와 같다(`orbivisorctl remote add`, 웹 **전체 클러스터 → 연결**, admin). 원격은 64개까지(**409** `remote_limit`).
원격 쪽에서 허브가 할 수 있는 일은 **등록한 토큰 주인의 권한**이 정한다 — 허브의 사용자 이름은 감사 detail에만 남고 권한에는 쓰이지 않는다. 그래서 쓰임에 맞춰 토큰을 나눈다.

- **보기만(허브용)**: 원격에 viewer 사용자를 만들고 그 사용자의 토큰을 등록한다. 콘솔까지 열려면 그 사용자에게 `vm.console`을 더 준다.
- **옮겨 받기**: 받을 폴더에만 `vm.fleet_move`·`vm.create`를 준 사용자의 토큰, 또는 범위 토큰(`token create --scope`, [공간과 권한](folders.md))을 등록한다.
  admin 토큰은 쓰지 않는다. 토큰 권한이 모자라면 옮기기가 **409** `remote_rejected`("remote cluster "lab" refused (forbidden)")로 막힌다.
- 옮기기는 **원본 클러스터가 대상 클러스터를 원격으로 등록**하고 있어야 한다. 대상이 원본을 등록할 필요는 없다(같은 저장소 옮기기는 예외 — [라이브로 옮기기](#라이브로-옮기기)).
- 진행 중 옮기기가 있는 원격은 지울 수 없다(**409** `remote_in_use`). 토큰을 바꾸거나 원격을 지우면 진행 중 옮기기는 다음 호출에서 실패해 되돌린다.

```bash
# 원격(dc2)에서: 허브가 읽기·콘솔에 쓸 사용자와 옮겨 받기용 범위 토큰
orbivisorctl user create hub-view --role viewer
orbivisorctl login --server https://10.0.2.11:8006 --ca-fingerprint sha256:… --user hub-view
orbivisorctl token create hub > /root/dc2-hub-token
orbivisorctl token create move-in --scope vm.fleet_move,vm.create@/landing > /root/dc2-move-token   # admin으로 로그인해 만든다

# 허브(dc1)에서(admin)
orbivisorctl remote add dc2 --url https://10.0.2.11:8006 --ca-fingerprint sha256:… --token-file /root/dc2-hub-token
orbivisorctl remote set dc2 --token-file /root/dc2-move-token   # 옮길 때만 바꿔 끼울 수도 있다
```

## 한 화면으로 보기

허브의 리더가 원격마다 요약(`GET /fleet/summary`, 15초마다)과 조밀한 인벤토리(`GET /fleet/inventory`, 바뀐 때만 — ETag)를 모아 메모리에 둔다.
리더가 바뀌어도 빈 화면이 되지 않게 1분마다 `{data_dir}/fleet-cache.json`에 마지막 값을 쓰고, 새 리더는 그것으로 시작한다. 허브의 다른 노드로 들어온 요청은 리더에 묻는다
(리더에 닿지 않으면 **503** `fleet_unavailable`).

- **신선함**: `fresh`(요약이 15초 × 2 안), `stale`(성공한 값이 그보다 오래됨 — 값은 보이되 회색과 "N분 전"), `unreachable`(마지막 시도 실패 — 마지막 값 + 오류),
  `limited`(옛 원격), `unauthorized`(토큰 401·403). 시도가 실패하면 곧바로 `unreachable`이라 원격이 꺼지면 `stale`이 아니라 `unreachable`로 바뀐다. 나이는 허브가 받은 시각으로 센다.
- **웹**: 사이드바 아래 **전체 클러스터 → 개요**. 클러스터 카드(버전·신선함·노드·VM·경보·CPU·메모리)와 노드 건강 칸. 허브 자신이 맨 앞이다.

```bash
orbivisorctl fleet status            # 이름·원격·버전·신선함(받은 지)·노드 online/total·VM running/total·경보·CPU·메모리
orbivisorctl fleet nodes --cluster dc2   # 노드 건강 칸: 클러스터·노드·역할·상태·CPU·메모리·VM·경보
```

## 찾기

모든 클러스터(허브 포함)의 VM·노드·네트워크·풀을 허브의 메모리 표에서 찾는다. 낱말은 이름의 부분, `ip:`·`mac:`·`id:`는 앞부분, `label:열쇠[=값]`이며 여럿이면 AND다.
옮기는 중인 VM은 두 클러스터의 기록을 한 줄로 합친다(같은 id). 옮긴 직후 약 20초는 대상에서 `incoming`으로 보이다가 다음 수집에서 `running`이 된다.
GPU 열(CLI `GPU`, 웹은 GPU가 있는 줄이 있을 때만)은 VM 목록 GPU 열·노드 목록 GPU 칩과 같은 글이다 — VM `2× L40S-4Q`, 노드 `2× A100 80GB · MIG`.
원격이 이 칸을 모르는 판이면 비어 있다.

```bash
orbivisorctl fleet search web                       # 이름에 web
orbivisorctl fleet search ip:10.0.5 --kind vm       # IP 앞부분
orbivisorctl fleet search label:team=pay --cluster dc2 --state running --limit 50
```

웹은 **전체 클러스터 → 찾기**.

## 원격 화면에 들어가기

웹 **전체 클러스터 → 개요**에서 클러스터 카드를 누르면 `/fleet/c/<원격>/…`로 그 클러스터의 화면을 허브 안에서 그대로 본다(허브가 중계 — 브라우저가 원격에 직접 닿지 않아도 된다).
머리에 "원격 클러스터: 이름" 띠와 "이름의 웹에서 열기"가 있다. 실시간 갱신(watch)과 콘솔도 중계한다.

- **들어가는 화면**: 홈(대시보드), VM 목록·상세(개요·모니터·디스크·스냅샷·백업·작업), 노드 목록·상세, 풀, 네트워크 목록, 작업(Task), 경보, 콘솔.
- **원격 웹으로 넘기는 화면**: 설정·사용자·영역·토큰·감사·폴더 권한·SDN 편집기·흐름·제안·선언형·AI 도우미·마법사.
- 단추는 원격의 기능과 토큰 주인의 권한으로 정하고, 허브에서 admin이 아니면 쓰기 단추를 숨긴다. 중계 WebSocket(watch·콘솔)은 허브 노드마다 원격 하나에 32개까지다.

## 라이브로 옮기기

켜진 VM을 다른 클러스터로 옮긴다. VM id·볼륨 id·MAC을 그대로 지키므로 계량·감사·외부 CMDB가 같은 VM으로 이어 본다.
원본 노드가 대상 API 끝점에 HTTPS Upgrade 통로를 열고(원격 CA 고정 TLS + 토큰 + 일회용 표), 그 위로 디스크(NBD 미러)와 메모리를 보낸다. 사이트 사이 노드 포트를 열 필요가 없다.

1. **미리 보기**(`--dry-run`): 막힘과 경고 목록 — 디스크마다 `copy`(복사) 또는 `shared`(같은 저장소, 복사 없음), 네트워크 L2 이어짐, 원본에 남는 백업 등.
2. **예약**: 대상이 VM 기록을 `incoming`으로 잡고 노드·볼륨을 준비한다(진행 중 예약은 대상마다 8개, 넘으면 **409** `fleet_busy`).
3. **복사·메모리 이동**: 단계 `reserving → copying-disks → migrating-memory → committing → finalizing`.
4. **확정**: 대상의 쓰기 하나가 확정점이다. 그 뒤 원본 정리 — 원본 QEMU·복사한 디스크·UEFI 변수·TPM 상태·IPAM 주소를 지우고 원본 클러스터의 VM·볼륨 기록을 지운다.

```bash
orbivisorctl vm fleet-migrate web --remote dc2 --dry-run
orbivisorctl vm fleet-migrate web --remote dc2 --node n3 --folder <대상 폴더 id> \
  --pool local=fast --network app=app-dc2 --security-group web=web --bandwidth 200 --wait
orbivisorctl fleet moves                # 들고 나는 옮기기(진행 중 + 30일): VM·방향·상대·상태·단계·바이트·Task
```

- **맵**: `--pool`·`--network`·`--security-group`은 `원본=대상`(여럿), 없는 이름은 같은 이름이다. 대상 보안 그룹의 규칙이 다르면 경고("rules differ").
- **네트워크**: 게스트는 MAC·IP를 그대로 쓴다. 두 네트워크가 같은 VLAN의 브리지(또는 SDN 공급자 네트워크)면 이어질 수 있고, **오버레이(VXLAN·SDN)는 클러스터마다 다른 L2**라 늘
  "separate L2" 경고다(막지는 않는다 — 망 바깥은 모른다). 라우팅을 따로 잇지 않으면 원본 쪽 이웃과 통신이 끊긴다.
- **같은 저장소**: 두 클러스터가 함께 쓰는 NFS·Ceph RBD·공유 LVM 풀(같은 저장소 판정 — 계획 91-4)이면 디스크를 복사하지 않는다. 서로를 원격으로 등록한 클러스터 사이에서만
  허락한다(아니면 늘 복사).
- **QEMU·CPU**: QEMU 판이 정확히 같아야 한다(다르면 **409** `migration_incompatible` — 콜드 마이그레이션). 가속기(KVM·TCG·HVF)·아키텍처가 같아야 한다. 이름 있는 CPU 모델은 대상 노드에서
  돌 수 있는지 보고, `host`·`max` CPU VM은 두 노드의 CPU 카탈로그가 같을 때만(**409** `cpu_incompatible`, admin `--force-cpu`). UEFI 변수 템플릿 크기가 다르면 **409** `firmware_mismatch`.
- **막히는 VM**: 스냅샷이 있음(**409** `migration_unsupported` "delete snapshots first"), 복제 중(**409** `vm_replicated`), 호스트 장치 패스스루, GPU VM
  (**409** `gpu_live_migration_unsupported` — 콜드 마이그레이션). 대상에 같은 id·이름·MAC·IP가 있으면 `vm_exists`·`name_conflict`·`mac_conflict`·`ip_conflict`.
- **함께 가지 않는 것**: 백업과 백업 사본(원본에 남음 — 경고), 백업 작업·배치 규칙·HA 그룹·DR 보호의 구성원(원본에서 빠짐), 계량 장부(원본에서 "옮김"으로 닫고 대상에서 새로).
- **실패**: 확정 전이면 원본이 계속 돈다(대상은 받던 것을 지운다). 원본이 죽었다 살아나도 확정이 아님을 확인한 뒤에만 원본을 다시 돌린다. 두 QEMU가 함께 도는 일은 없다.
- **WAN**: 링크 대역폭이 게스트의 메모리 쓰기 속도보다 느리면 수렴하지 않는다(`auto-converge`가 게스트를 늦추고 시간 제한 30분이 끝낸다). 그때는 콜드 마이그레이션한다.

## 콜드 마이그레이션

라이브가 안 되는 VM(QEMU 판·CPU 세대·가속기가 다름, GPU VM, 느린 WAN)은 콜드 마이그레이션한다. 같은 예약·통로·확정을 쓰고 데이터 길만 다르다:
대상이 새 볼륨을 `qemu-nbd`로 내보내고 원본이 디스크를 그 위로 쓴다(0 영역은 건너뜀). UEFI 변수·TPM 상태 파일도 통로로 보낸다. 같은 id를 지킨다.

```bash
orbivisorctl vm fleet-move web --remote dc2 --dry-run
orbivisorctl vm fleet-move web --remote dc2 --shutdown --start --new-ips --bandwidth-mib 100
orbivisorctl vm fleet-move train --remote dc2 --gpu-pool a100=b-a100   # GPU 풀 맵(계획 94)
```

- 켜져 있으면 **409** `vm_running` — `--shutdown`이면 ACPI로 먼저 끈다. `--start`면 확정 뒤 대상에서 켠다(켜지 못해도 옮기기는 성공, 경고).
- `--new-ips`면 SDN NIC 주소를 대상 IPAM에서 새로 받는다(라이브에서는 안 됨). 게스트 안 IP 바꾸기(cloud-init)는 [DR 계획](backup.md#원격-복제dr) 길이다.
- CPU 해석(`cpu_resolved`)은 지우고 대상이 다음 켤 때 새로 해석한다.
- 여러 VM을 차례로, IP를 바꿔 옮길 때는 DR 계획(백업 → 복제 → 복원)이 맞다 — 이전 마법사의 "다른 Orbivisor" 원본에서 고른다(그 길은 새 id·새 MAC).

웹은 VM 상세 **마이그레이션** 창의 첫 칸에서 "다른 클러스터(원격)"를 고르면 원격 → 노드 → 폴더 → 풀·네트워크·보안 그룹 맵 → 미리 보기 차례이고, 라이브가 안 되는 까닭이면
"콜드 마이그레이션"을 권한다. 진행과 기록은 **전체 클러스터 → 옮기기**.

## 모르는 확정 풀기(in_doubt)

확정 요청의 응답이 모호하면(시간 초과·연결 끊김·5xx) 원본은 VM을 멈춘 채 대상에 결과를 다시 묻는다(`[fleet] commit_timeout`, 기본 10분). 확정이면 원본을 정리하고, 아니면 원본을
다시 돌린다. 끝내 모르면 옮기기가 `in_doubt`(Task 실패 `fleet_commit_unknown`)로 남고, 원본 VM은 멈춘 채로 남는다 — 대상이 확정했다면 대상에서 돌고, 아니면 어디서도 돌지 않는다. 사람이 원본을 다시 켜지 않는 한 두 벌이 도는 일은 없다.

```bash
orbivisorctl vm fleet-resolve web                      # 대상에 다시 물어 같은 판정(확정 → 정리, 아님 → 원본 다시 켬)
orbivisorctl vm fleet-resolve web --force-keep-source  # admin: 대상에 묻지 않고 원본을 다시 돌린다
```

`--force-keep-source`는 대상에 끝내 닿지 않을 때만 쓴다 — 대상이 실제로 확정했다면 **VM이 두 클러스터에서 함께 돈다.** 대상에서 그 VM을 먼저 확인하고 지운다.
`vm fleet-migrate --wait`는 `in_doubt`면 종료 코드 3과 `vm fleet-resolve` 안내를 낸다. 웹 **옮기기** 목록에는 빨간 띠와 "풀기"가 있다.

## 앞단 프록시

통로는 대상 노드의 API 주소에 먼저 바로 붙어 보고(3초), 안 되면 등록한 원격 URL(VIP·앞단 프록시 — [클러스터 운영](cluster.md))로 간다. 앞단이 L7 프록시면 HTTP Upgrade를
넘겨야 한다. 넘기지 못하면 옮기기가 "the API endpoint does not pass HTTP upgrade; … forward the Connection and Upgrade headers"로 실패한다. 웹 중계의 watch·콘솔(WebSocket)도 같다.

```nginx
location / {
    proxy_pass https://orbivisor_api;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_read_timeout 1h;   # 통로는 디스크 복사 동안 길게 열려 있다
}
```

HAProxy는 `mode tcp`(TLS를 노드에서 끝냄)면 따로 할 것이 없고, `mode http`면 `timeout tunnel 1h`을 둔다(Upgrade는 기본으로 넘긴다).

## 설정

노드 설정 파일의 `[fleet]`(모든 노드에 같게):

| 키 | 기본 | 뜻 |
|---|---|---|
| `summary_interval` | `"15s"` | 원격 요약을 읽는 간격 |
| `cache_mib` | `128` | 허브 리더의 fleet 캐시 상한. 넘으면 큰 원격부터 인벤토리를 버리고 요약만 둔다 |
| `bandwidth_mib` | `0` | 옮기기 통로의 기본 대역폭 상한(MiB/s, 0 = 없음). 요청마다 `--bandwidth`(라이브)·`--bandwidth-mib`(콜드)로 덮는다 |
| `commit_timeout` | `"10m"` | 확정 응답이 모호할 때 대상에 다시 묻는 시간. 넘으면 `in_doubt` |

원격 연결 자체의 간격·시간 제한은 `[remotes]`([원격 클러스터](backup.md#원격-클러스터)), 디스크·메모리 시간 제한은 `[migration]`(디스크 12시간·정체 10분, 메모리 30분)이다. 콜드 마이그레이션은 대상이 볼륨을 만드는 동안(공유 LVM의 raw는 디스크
전체를 0으로 채운다) 두 시간까지 기다린다.

## 한계

- 라이브는 같은 QEMU 판·같은 가속기·같은 아키텍처 사이만 된다. 다르면 콜드 마이그레이션한다. 클러스터 사이의 `host`·`max` CPU VM은 카탈로그가 같을 때만(`--force-cpu`는 admin).
- 오버레이 네트워크(VXLAN·SDN)는 클러스터마다 다른 L2다 — 주소는 지키지만 이어짐은 경고뿐이다.
- 스냅샷·복제본·백업 체인은 함께 가지 않는다(스냅샷·복제가 있으면 막음, 백업은 원본에 남음).
- 원격 쪽 신원은 토큰 주인 하나다. 허브 사용자마다 원격 권한을 나눌 수 없다.
- 같은 저장소 옮기기는 NFS·RBD·공유 LVM이고 서로 등록한 클러스터 사이만이다. 등록하지 않아 복사로 정한 꺼진 VM은, 대상 풀에 같은 디스크의 이미지가 이미 보이면
  지우지 않고 거절한다. 두 클러스터가 그 저장소를 함께 쓰면 그 이미지가 원본 VM의 디스크이므로 **지우지 말고** 서로 등록한 뒤 다시 옮긴다. 저장소가 서로 다르고
  앞선 옮기기가 남긴 것이 분명할 때만(받는 중에 데몬이 다시 켜진 때) 그 이미지를 지우고 다시 옮긴다.
- 통로는 사용자 공간 복사라 아주 빠른 LAN에서는 노드끼리 바로 잇기보다 느릴 수 있다(바로 잇기는 후속).
- 들어가기는 고른 화면만이고 나머지는 원격 웹으로 넘긴다.
- 실험실(aarch64 TCG, 2노드를 두 클러스터로 나눔)에서 같은 저장소 라이브 4초·복사 라이브·콜드 마이그레이션·찾기·신선함을 확인했다. 디스크가 비어 처리량·다운타임은 재지 않았고(숫자는
  CI `linux-kvm`의 `fleet-it`), 웹 들어가기·콘솔 중계, 복사 중 대상 죽이기·`in_doubt` 풀기, 많은 원격의 규모는 실험실에서 확인하지 않았다.
