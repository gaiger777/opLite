# 계획 112 — 데몬 규모 시험: orbivisord 32~64개와 VM 수천 대 (설계)

주인 요청 2026-12-16(로드맵 "Proxmox VE·vSphere를 넘는다" 4번): 노드 32~64대·VM 수천 대에서도 Orbivisor가 제대로 도는지 숫자로
보인다. x86 장비는 아직 없다(가짜 하이퍼바이저로 잰다).

## 1. 지금 있는 것(조사 2026-12-16)

- **Raft만의 규모 시험**(계획 47·48, `crates/orbivisor-cluster/tests/scale.rs`, `scale-it`): 한 프로세스에 `Cluster` 300개를 memnet으로
  띄워 쓰기 p99·관찰 노드 뒤처짐·리더 RPC·장애 조치를 잰다. API·reconciler·스케줄러·gRPC·TLS·VM은 없다. CI는 노드 100.
- **VM 1만 개의 Raft 적용 비용**(`folders.rs` `quota_apply_cost_with_10k_vms`): 상태 기계 한 곳만 잰다.
- **장시간 측정**(계획 79, `tests/soak.rs`, `soak-it`): orbivisord 셋, 가짜 하이퍼바이저(`[test] fake_hypervisor` — `MockHypervisor`,
  VM이 프로세스 없이 켜짐), 가짜 qemu-img. RSS·FD·작업 수·Raft 파일·API p99의 기울기를 본다. 노드 셋, VM은 한 번에 몇 대뿐이다.
- 노드마다 실행기 스레드(`[runtime] api_threads`·`work_threads`)와 저장소 캐시(`store_cache_mib`)를 줄일 수 있다.

빠진 것: **실제 orbivisord 프로세스 수십 개**(합류·gRPC·TLS·리스·관찰 노드)가 **VM 수천 대**를 만들고 켜고 읽고 지켜볼 때의 숫자.

## 2. 고른 것

- **실행 형태: 한 기계에 orbivisord N개(채택).** `tests/common` 하네스(`Daemon`)를 그대로 쓰고 `[test] fake_hypervisor`로 QEMU를
  뺀다. 대안 "한 프로세스에 노드 여럿"은 `scale.rs`가 이미 하며 API·reconciler를 빼야 한다. 대안 "VM 수십 대를 실험실에"는 실험실
  메모리(8 GB 둘)로 불가능하다.
- **기능 `fleet-it`(= `soak-it`)**, 시험 `crates/orbivisord/tests/fleet.rs` 하나. 무거워서 CI에서 자동으로 돌리지 않는다(컴파일은
  clippy `--all-features`가 본다). 배포 빌드에는 없다.
- **데몬 설정**: `api_threads = 2`, `work_threads = 2`, `store_cache_mib = 16`, `fake_hypervisor = true`. 64개가 한 기계의 코어를
  나눠 쓰므로 스레드를 줄인다(기본은 CPU 절반씩 — 64 × 10 스레드).
- **VM 꼴**: 디스크·NIC 없는 VM(vCPU 1, 64 MiB, `power = running`, 노드는 스케줄러가 고름). 볼륨까지 만들면 가짜 qemu-img 프로세스가
  수천 번 떠서 잴 것을 가린다. 디스크·볼륨 경로는 장시간 측정(계획 79)이 본다.
- **환경 변수**: `FLEET_NODES`(기본 32), `FLEET_VMS`(기본 2000), `FLEET_WATCHERS`(기본 64), `FLEET_CONCURRENCY`(기본 32 — 동시
  만들기 요청), `FLEET_REPORT`(JSON 경로). `cargo test --release -p orbivisord --features fleet-it --test fleet -- --nocapture`.

## 3. 단계와 재는 것

1. **합류**: 노드 1이 `cluster init`, 나머지가 차례로 합류. 노드마다 합류에 걸린 시간, 모두 `online`이 되기까지, 역할(투표 5·대기
   learner 2·관찰 노드) 분포.
2. **만들기**: VM N대를 동시 `FLEET_CONCURRENCY`로 모든 노드의 API에 고르게 나눠 `POST /vms`. 초당 만들기, 요청 지연 p50·p99,
   실패 수.
3. **켜지기(reconcile 지연)**: 만든 뒤 `status.state = running`이 되기까지. 1초마다 목록을 읽어 VM마다 처음 `running`으로 본 시각 −
   201을 받은 시각. p50·p99·최대, 모두 켜지기까지. 노드별 VM 수(스케줄러가 고르게 놓는가).
4. **지켜보기(watch fan-out)**: 모든 노드에 고르게 `FLEET_WATCHERS`개의 `/watch?kinds=vm` WebSocket을 연 채로 VM 200대의 레이블을
   바꾼다(`PUT`). 사건 하나가 모든 구독자에 닿기까지 지연 p50·p99, 빠진 사건 수.
5. **읽기**: VM 수천 대에서 리더·투표 멤버·관찰 노드의 `GET /vms`(전체 목록)와 `GET /vms/{name}` p50·p99(각 50번).
6. **멈춤 상태**: 모든 VM이 켜진 채 60초. 리더와 노드들의 CPU 시간(초당), RSS, Raft 파일 크기와 로그 창.
7. **일괄 끄기·지우기**: 모든 VM을 끄고 지우기(동시 `FLEET_CONCURRENCY`) — 초당 처리, 모두 사라지기까지.

판정(회귀만 잡는 느슨한 기준, 첫 측정 뒤 정함 — §5): 모든 노드 합류·online, 모든 VM 만들기 성공·켜짐, 지켜보기에서 빠진 사건 0,
읽기 실패 0.

## 4. 병목을 찾으면

잰 뒤 손이 닿는 것만 고친다(예: VM 만들기마다 모든 VM을 읽는 `Inventory::load`, 노드 하나의 `vm_lock`으로 만들기가 줄 서는 것).
고친 것은 같은 시험의 앞뒤 숫자로 보인다.

## 5. 정직하게 적을 것

- 한 기계(개발 Mac, Apple Silicon 10코어·64 GB)의 데몬 N개가 CPU를 나눠 쓴다: 실제 클러스터보다 CPU는 나쁘고 네트워크(루프백)는
  좋다. 배포 빌드(`--release`)로 잰다.
- 측정하며 정함: 데몬 여럿의 `F_FULLFSYNC`(이 Mac에서 한 번 약 7 ms)가 한 SSD에서 줄을 서 숫자를 차지해(노드 4에서 만들기 초당 18 대
  RAM 디스크 242), 큰 규모는 데이터 디렉터리를 RAM 디스크에 둔다(`ORBIVISOR_TEST_TMPDIR`, 하네스 `Daemon`이 읽음). 결과 문서에
  디스크 쪽 숫자를 따로 적는다. 오버커밋 기본(vCPU ×4)으로는 노드마다 VM 40대가 한도라 시험은 ×16으로 올린다.
- 가짜 하이퍼바이저: QEMU 띄우기·QMP·cgroup 비용은 없다. 재는 것은 제어부(Raft·API·스케줄러·reconciler·watch)다.
- x86 실제 장비에서 다시 잰다(로드맵의 x86 항목과 함께).
