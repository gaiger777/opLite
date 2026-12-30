# 시험 조건과 관찰 기록

`a4202cbb` · 2026-12-30 · macOS arm64 · Cargo 1.100.0 · QEMU 도구 11.1.3. 세 커밋을 각각 별도 디렉터리에 꺼내고 빌드 결과를 분리했다. 기본 제품 시험과 추가 관찰용 모의 시험을 구분한다. 실제 클러스터·고객 데이터·SAN 장치에는 접속하지 않았다.

## Q-2022 · 추천에 다른 대상의 이동 작업이 붙는다

`crates/orbivisor-api/tests/storage_balance.rs`의 `a_recommended_move_is_applied_by_the_volume_api`를 기반으로 격리본에 관찰용 시험을 만들었다. 실행 전에 원본 풀과 대상 풀을 각각 비교했다.

1. `setup`으로 풀 `a`·`b`·`c` 사용량을 90·10·10 GiB로 두고 `a`에 `boot` 12 GiB, `data` 4 GiB, `spare` 30 GiB를 둔다.
2. `group()`으로 `a`와 `b`를 묶고 `spare`의 `a → b` 추천을 기다린다. `GET /placement`에 `storage`가 없는 것도 확인한다.
3. 모의 실행기를 `env.stop_runner().await`로 멈춘다. 볼륨이 `a`에 남아 있는 동안 `POST /volumes/spare/move`에 `{"pool":"c"}`를 보내 202와 Task를 받는다.
4. `GET /storage-balance`에서 첫 추천의 `to_pool`과 `disks[0].task`를 읽고 접수한 Task의 `spec.op.pool` 및 `id`와 대조한다.

```text
intent={"kind":"volume-move","pool":"c"} shown="b" same_task=true
```

`crates/orbivisor-api/src/storage_balancer.rs::get_storage_balance`는 볼륨 id·미종료·이동 종류를 검사하고 목적지를 대조하지 않는다. 대상이 다른 작업이 추천에 표시되는 것까지 확인했다. 디스크 데이터는 옮기지 않았다.

## Q-2023 · 중복 일련번호가 추가된 뒤의 포트 등록

`crates/orbivisor-api/tests/two_nodes.rs`의 `a_twin_usb_device_does_not_pull_the_one_in_use`를 기반으로 만들었다. 모의 노드와 가상 USB 스트림만 사용했다.

1. `vm_with_two_usb_devices`로 `web`을 시작하고 `0529:0001`의 `1-2` 포트 장치를 일련번호 `X`로 연결한다.
2. 같은 모델의 `1-2`와 `1-5`를 모두 `X`로 보고한다. 기존 시험처럼 연결을 다시 조정하고 에이전트를 다시 만든 뒤에도 첫 VM의 0번 스트림이 있음을 확인한다.
3. 같은 노드의 두 번째 VM에 같은 모델의 포트 `1-2` 참조를 넣어 생성한다. 응답 상태와 기존 스트림을 확인하고 두 번째 VM을 이름으로 다시 읽어 `spec.usb` 항목 한 개가 저장됐는지 검사한다.

```text
second_status=201 Created code=null first_stream=true
```

이미 연결된 장치는 소유자와 일치하는 포트로 유지된다. 기존 일련번호가 두 포트에 해당하면 새 요청의 검사에서 하나를 특정하지 못하고 일련번호와 포트의 독점 키도 다르다. `Q-1992`에서 보완된 유일한 일련번호를 가진 장치의 포트 입력 거절과 다른 조건이다. 두 번째 VM은 시작하지 않았다.

## Q-1991 · 혼합 판 업그레이드

시작 판을 명시해 시험의 기본 앞 판 선택에 기대지 않았다. 각 시작 판에서 `orbivisord`와 `orbivisorctl`을 빌드하고 두 파일이 있는 디렉터리를 `ORBIVISOR_UPGRADE_FROM`으로 지정했다.

```sh
cargo build --locked --offline -p orbivisord -p orbivisorctl --bin orbivisord --bin orbivisorctl
# 대상 판에서 시작 판의 바이너리 디렉터리를 지정한 뒤 실행
cargo test --locked --offline -p orbivisord --features upgrade-it --test upgrade -- --nocapture --test-threads=1
```

| 시작 판 | 새 기능 차집합 | 검증 대상 |
|---|---|---|
| `93aabc94` | `usb-redirect`, `memory-reclaim`, `fc-san`, `volume-reclaim`, `storage-balance` | 이전에 누락된 USB·메모리 회수까지 검사 |
| `0ae8cf42` | `fc-san`, `volume-reclaim`, `storage-balance` | 직전 제품 이후 추가된 기능 검사 |

`MIXED_CHECKED`의 누락 여부와 새 노드에 보낸 요청의 거부를 구분한다. 앞 판도 지원한 기능은 혼합 판 거부 분기를 타지 않는다. 첫 실행에는 시스템 QEMU·swtpm·파일 복원 도우미를 찾지 못했다는 경고가 있었다. 이미지 도구와 시스템 에뮬레이터는 별개이며 이 실행으로 메모리 핫플러그·TPM·파일 복원을 검증하지 않았다. 각 실행의 두 시험은 노드 세 대의 순차 교체와 상위 빌드 데이터 디렉터리 거부다. [실행별 집계](tests.tsv)에서 각각 확인할 수 있다.

## Q-1957 · 기간 입력

`orbivisorctl rehearse node-off demo --window <값> --help`로 인자 해석까지만 확인했다. `0ae8cf42`의 `1일`은 UTF-8 문자 내부에서 자르다가 101로 종료됐다.

| 현재 입력 | 종료 코드 |
|---|---:|
| `1일`, `1x`, `0h`, `2161h` | 2 |
| `1d`, `90d`, `2160h` | 0 |

## 웹 화면과 시간축

`web`에서 `pnpm install --offline --frozen-lockfile`와 `pnpm typecheck`를 수행했다. 전체 시험과 재시도 결과는 [시험 표](tests.tsv)에 따로 적었다.

- `Q-1951`의 `src/charts/TimeChart.test.ts`는 `0ae8cf42`와 `a4202cbb` 모두 Node 22.23.2·ICU 78.2에서 `오후 1:40` 대신 `PM 1:40`이 나왔다. 현재 판은 Node 24.12.0·ICU 77.1에서 같은 파일 29건이 통과했다.
- Node 24의 작업자 5개 실행은 `VmListPage`와 `RuleHardware`가 5초를 넘겼고 `Home`은 3초 안에 `node-a`를 찾지 못했다. 작업자 1개로 세 파일을 재실행하자 앞선 세 단언은 통과했지만 홈의 키보드 순서 변경 시험이 두 차례 다른 이동 안내를 읽었다. `Home.test.tsx` 단독 실행과 해당 사례만 선택한 실행은 이전·현재 판 모두 통과했다. 이 조건을 제품 결함으로 단정하지 않았다.

작업자 3개의 최종 전체 실행은 4,765건 통과, 1건 실패였다. 전체 실행에서 EVPN 세션 표를 찾지 못했다. `src/networks/NetworksPage.test.tsx` 단독 실행은 44건 통과, 0건 실패였다.

## 실행 범위

- Rust 시험은 `cargo test --locked --offline --no-fail-fast`를 공통으로 사용했다. `RUST_TEST_THREADS=3`이며 업그레이드는 한 스레드로 돌렸다. macOS 링커의 큰 `__eh_frame` 경고가 있었지만 빌드는 완료됐다.
- API 통합 대상은 `alerts backup_tasks cluster_upgrades declarative diagnose disk_move disk_usage ft ft_api metrics migrate openapi placement prometheus san schedules settings snapshot_disks snapshot_tasks snapshots storage_balance two_nodes usb volume_reclaim volume_snapshots volumes`이다. 기본 실행에서 0건인 `backup_tasks`·`snapshot_disks`·`volumes`는 `--features storage-it`로 분리했다.
- 라이브러리 8개는 API·클러스터·드라이버·피어·QEMU·재조정기·타입·CLI다. 데몬 단위 시험, 피어 `grpc`(루프백 mTLS), 재조정기 `migration`·`resolve`·`reconcile`은 별도다. 모의 시험 두 건은 관찰이 일어날 때 성공하는 단언이다. 제품 정상 동작의 통과 수에 더하지 않는다.
- 계약은 해당 판의 `orbivisorctl`과 `orbivisor-api-openapi` 결과를 사용해 추출하고 `--check`로 다시 비교했다. `python3 openspec/tools/check.py`와 `openspec validate --all --strict`는 문서 및 계약 구조를 검사한다.
- 기본적으로 제외된 7건은 자원 사용량·대규모 시뮬레이션·검색·저장 비용 관련 시험이다.
- 실제 FC 장비·공유 VG 변경, Linux 루트가 필요한 공유 LVM 실험, KVM 게스트, 실제 USB, 외부 시험 환경은 실행 범위에 포함하지 않았다.
