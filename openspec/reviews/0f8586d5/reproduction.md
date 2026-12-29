# 모의 시험 재현 조건

기준은 main `0f8586d5`다. 아래 추가 시험 10건은 저장소 밖 복사본에서 실행했다. 본문에 인용한 자료는 시험용 값이며 제품 바이너리와 실제 장비는 변경하지 않았다.
[전체 실행 내역](tests.tsv)에서 기존 시험과 따로 집계했다. 같은 시험을 반복한 경우 마지막 결과만 센다.

## Q-1962

`crates/orbivisor-driver/src/luns.rs`의 기존 `tests` 모듈에서 `host()`와 `FakeRunner`를 사용했다. 모의 장치 `naa.bb`에 대응하는 파일은 임시 폴더 안에 있다. 서명 조회는 빈 결과로 고정했다.
아래 시험에서 마지막 바이트 위치는 0부터 센다. 파일을 제외한 시스템 장치를 읽거나 쓰지 않았다.

| 2 MiB 파일에서 값 1인 유일한 바이트 | 판정 | 모의 VG 생성 호출 |
|---|---|---|
| 오프셋 1,048,575 | 알려진 서명이 없는 데이터 | 없음 |
| 오프셋 1,048,576 | `empty` | 있음 |

두 경우 모두 모의 명령 후 원본 바이트가 그대로였다. 첫 1 MiB의 유한한 검사 범위와 명령 호출 여부를 확인했다. 실제 배열의 동작이나 데이터 손실 여부는 이 결과에서 알 수 없다.

```rust
    #[tokio::test]
    async fn review_signature_free_data_boundary() {
        for (at, expected_call) in [(1_048_575usize, false), (1_048_576, true)] {
            let h = host();
            holds(&h, "/dev/sdd", "");
            let mut data = vec![0u8; 2 * 1_048_576];
            data[at] = 1;
            std::fs::write(h.dir.path().join("dev/sdd"), &data).unwrap();
            let result = h.san.create_vg("naa.bb", "san").await;
            assert_eq!(created(&h), expected_call, "offset {at}: {result:?}");
            assert_eq!(result.is_ok(), expected_call);
            assert_eq!(std::fs::read(h.dir.path().join("dev/sdd")).unwrap(), data);
        }
    }
```

## Q-890

`crates/orbivisor-api/tests/alerts.rs`의 `Rig`에서 `defaults_of_a_late_feature_are_still_added`와 같은 방식으로 기능을 늦게 알렸다.
`vm-ft`와 `san-connect`만 뺀 노드를 추가해 기본 규칙 44개가 설치된 뒤 엔진을 유지했다. FT를 알리자 47개, SAN까지 알리자 48개가 됐다. 마지막 규칙 이름도 확인했다. 이 시험은 이전의 다섯 기능 동시 지연 조합을 전부 반복하지 않았다.

```rust
#[tokio::test]
async fn review_late_ft_and_san() {
    use orbivisor_types::node::{VM_FT, SAN_CONNECT};
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let all: Vec<String> = FEATURES.iter().map(|f| f.to_string()).collect();
    let mut status = NodeStatus {
        online: true,
        features: all.iter().filter(|f| *f != VM_FT && *f != SAN_CONNECT).cloned().collect(),
        ..NodeStatus::default()
    };
    let late = add_node(&rig.env, "late1", status.clone()).await;
    let _engine = rig.engine();
    until("defaults", || defaults_marked(&rig.env)).await;
    settle().await;
    assert_eq!(default_rules(&rig.env).len(), 44);
    status.features.push(VM_FT.to_string());
    rig.env.cluster.update_status::<NodeSpec>(late, &status).await.unwrap();
    until("FT defaults", || default_rules(&rig.env).len() == 47).await;
    status.features = all;
    rig.env.cluster.update_status::<NodeSpec>(late, &status).await.unwrap();
    until("SAN default", || default_rules(&rig.env).len() == 48).await;
    assert!(default_rules(&rig.env).iter().any(|r| r.name == "default-pool-path-down"));
}
```

## NVMe

`crates/orbivisor-api/tests/pools_nvme.rs::declarative_keeps_nvme_keys_by_reference`에서 이미 내보낸 양방향 인증 풀의 두 키 참조를 유지했다.
각각 독립적인 `POST /apply?dry_run=true` 응답을 직렬화하고 아래 코드 이름의 출현 횟수를 확인했다. 기존 시험이 확인하는 대표 오류 외에 함께 반환되는 오류를 판단하기 위한 추가 관찰이다.

| 변경 | `secret_target_changed` | `immutable` |
|---|---:|---:|
| 없음 | 0 | 0 |
| 포털만 | 2 | 0 |
| NQN만 | 2 | 1 |

`crates/orbivisor-api/src/declarative/kinds/storage_pool.rs`에서 두 키가 모두 포털과 NQN에 묶이며, `fixed_backend`가 NVMe 인증과 포털을 제거하되 NQN을 유지하는 것을 확인했다.

## Q-1506

`web/src/rules/expr.ts`의 출력과 재해석을 같은 환경에서 비교했다. 분류 함수는 풀로 판단하지만 조건 선택 목록과 입력 문법은 이 값을 받지 않는다.

```ts
import { it, expect } from 'vitest'
import { parse, printRule } from '@/rules/expr'
import { subjectOf, TREE_KINDS, LEAF_KINDS } from '@/rules/tree'
it('Q1506 storage condition round-trip', () => {
  const kind = 'pool_path_down'
  expect(subjectOf(kind)).toBe('pool')
  expect(TREE_KINDS).not.toContain(kind)
  expect(LEAF_KINDS).not.toContain(kind)
  const expression = printRule({ kind }, 0)
  expect(expression).toBe(kind)
  expect(() => parse(expression)).toThrow(/unknown condition/)
})
```

## 웹 화면과 요청

`web`의 Vitest와 jsdom을 사용했다. 실제 브라우저에서 서버로 요청하거나 화면을 측정하지 않았다.

| 항목 | 입력과 관찰 방법 | 결과 |
|---|---|---|
| Q-1961 · LAB-03 | 같은 VM에 할당 2 GiB, 사용 3 GiB를 설정해 `VmUsageWidget`의 표와 휴대폰 보기 비교. [후속 시험](../dd3d6195/reproduction.md)에서 노드 머리 줄과 VM 상세로 넓혔다. 표에서 2 GiB 사용도 대조 | 표 3/2에서는 비율 없음, 카드 3/2에서는 150%, 표 2/2에서는 100%. 세 시험 |
| Q-1960 | `ResourcesWidget`의 한국어 디스크 도움말에 같은 초과 조건 입력 | 제목에 “할당의 할당보다 많음”이 남음 |
| Q-1875 | 5초 간격인 0~20초에 CPU 1·2·3·4·6 입력. `smoothLive`와 `liveSeries` 비교 | 평균은 2·5로 같지만 시각은 10·20초와 0·15초 |
| Q-236 · Q-1963 | 정지 VM의 SCSI 디스크 두 개에 서로 다른 WWN 지정. 첫 디스크를 뺀 뒤 `updateVm`의 PUT 본문 수집. 남은 디스크 버스만 SATA로 전환해 다시 수집 | `gpu_policy=restart`, `gpu_guest_metrics=true`, 두 번째 볼륨의 WWN과 새 부팅 순서 1이 남음. SATA로 바꿔도 WWN이 남음 |

`orbivisor-types`의 `disk_ids_are_validated`도 SATA와 WWN 조합을 `SataWwn`으로 거절한다. 이 조합의 API 오류 변환은 `crates/orbivisor-api/src/cpu.rs::validation_error`를 대조했다. 식별자를 지우거나 버스 변경을 막아야 하는지는 제품 정책 확인이 필요하다.
