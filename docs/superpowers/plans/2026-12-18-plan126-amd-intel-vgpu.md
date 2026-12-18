# 계획 126 — AMD·Intel 시분할 vGPU(MxGPU·SR-IOV) (구현 계획)

설계: [2026-12-18-plan126-amd-intel-vgpu-design.md](../specs/2026-12-18-plan126-amd-intel-vgpu-design.md). 브랜치 `feat/plan126-amd-intel-vgpu`
(작업 트리 `~/ai-pjt/opLite-wt/ws126`), 한 번에 병합한다.

## 126-1 타입(순수 판단)

- `gpu/node.rs`: `VgpuType.vfs: Option<u16>`(몫 형식의 VF 수), `GpuDevice.vf_schedule: Option<VfSchedule{exec_quantum_ms, preempt_timeout_us}>` —
  없으면 쓰지 않음.
- `gpu/models.rs`: `KnownModel.share: Option<(앞말, 메모리 GiB)>`, AMD MxGPU 모델(MI210·V710·MI300X·MI308X·MI325X·MI350X·MI355X·MI350P, VF 이름
  V710·MI350X·MI355X)과 Intel Flex·Max·Arc Pro B50/B60/B65/B70을 표에 더함(`sr()`).
- 새 `gpu/share.rs`: `ShareDriver{Gim, Xe, I915Iov}`, `share_driver`, `share_prefix`, `share_counts`(GIM = 켜진 수 하나, Intel = 1·2·4·8… ≤ 허용 수 +
  지금 수), `share_types`, `share_current`.
- `gpu/pool.rs`: `owner_on`(vgpu 풀 PF의 VF는 주인 없음) — `fit`·`check`·API 풀 상태·`/gpus`·미리 보기·노드 루프가 씀.
- `gpu/check.rs`: vgpu 풀의 AMD·Intel 장치 줄(`share_line` — ok·GIM·xe·i915·GVT-g 까닭과 고칠 명령), `<주소> time slice` 경고, 노드 설정 VF 수 줄(vgpu
  풀이 정함 warn·GIM fail).
- 시험: 단위(드라이버 판정, 형식 수·이름·framebuffer, 지금 형식, VF 주인, 점검 줄).

## 126-2 노드(찾기·켜기·루프)

- driver `discover.rs`: PF가 몫 드라이버면 `share_types`·`vf_schedule`(xe `sriov_admin/vf1/profile`, i915 `prelim_iov/vf1/gt[0]`), i915 backports 판정
  `drm/card*/prelim_iov`, GVT-g mdev 형식(`name` 없음 → id에서 이름·자리, `low_gm_size + high_gm_size`), NVIDIA mdev 판정은 NVIDIA 장치만.
- driver `vgpu.rs`: `virtfns`, `numvfs`, `set_share_vfs`(autoprobe 0 → `set_numvfs`), `bind_vf`(vfio 변형이면 그대로), `has_iommu_group`.
- reconciler `gpu_alloc.rs`: 몫 형식이면 `share_vf`(VF 수가 다르면 PF의 VF를 쓰는 할당이 없을 때만 바꿈, GIM은 거절, 안 쓰는 VF·IOMMU 그룹·vfio 묶기),
  벤더 VFIO 길은 NVIDIA 장치만, `used_vfs`에 passthrough 할당 주소도.
- orbivisord `keeper.rs`: 몫 PF의 `current_vgpu_type` = `share_current`, 노드 설정 VF 수는 GIM PF·vgpu 풀이 가진 AMD·Intel PF에 쓰지 않음.
- API `gpu_status.rs`: vgpu `ready`는 장치마다(NVIDIA 관리자, AMD·Intel 몫 형식). `inventory.rs` 노드 칩 "vGPU"와 `Data Center GPU` 앞말 떼기.
- 고정물: `sysfs-flex170-xe`·`sysfs-mi300x-gim`·`sysfs-gvt-igpu`(+ Flex 이름이 생긴 `sysfs-flex-vf` 기대값). `data-format.txt` 같은 번호 줄.
- 시험: 찾기 고정물, reconciler(Intel VF 수 바꾸기·묶기·둘째 VM 다음 VF, GIM 그대로·수 다르면 거절), 노드 루프(풀이 VF 수를 정함·지금 형식), API
  (볼륨을 만들지 않는 배치 시험 — CI check에 qemu-img 없음: 풀 상태 자리·준비, 배치·꽉 참 409·다른 형식 409·허용 밖 400, 점검 줄, VF 풀 밖).

## 126-3 CLI·웹·문서

- CLI: `--mode vgpu` 도움말(새 옵션 없음 — `--vendor 1002|8086`).
- 웹: 풀 서랍 방식 설명·AMD/Intel 형식 뜻 한 줄·형식 수 순 정렬, 노드 칩 vGPU, `schema.d.ts`. vitest: 풀 만들기(Flex 형식), VM 만들기 GPU 칸(Flex 프로필
  남은 자리), 노드 칩.
- 문서: `docs/guide/gpu.md`(머리, SR-IOV, 점검 표, 풀 표·예, 새 절 "AMD·Intel vGPU", NPU 표의 AMD 줄, 한계), 설계, 이 계획, `docs/index.md`.

## 보안

| 주제 | 정한 것 |
|---|---|
| VF 사이 테넌트 격리 | 격리는 하드웨어·호스트 드라이버(xe LMTT·GuC, AMD GIM) 몫. VF만 vfio-pci로 넘기고 PF·호스트 드라이버는 VM에 주지 않는다. 서로 믿지 못하는 테넌트는 풀 `allowed_folders`로 GPU 묶음을 나누거나 passthrough(문서). AMD-SB-6027(VF 사이 공유 레지스터)은 GIM 8.2.0.K 이상(문서). |
| 곁채널(계획 99) | 같은 GPU의 VF는 캐시·메모리 대역·엔진을 시간으로 나눈다 — 계획 99의 "물리 자원을 나누는 VM" 부류로 안내. 곁채널 막기 설정(CPU 쪽)과는 따로이며 GPU 쪽 완화는 없다(한계). |
| 시간 독점(DoS) | Intel VF 시간 조각 0(제한 없음)이면 점검 경고. 값을 쓰지 않는다(xe custom 배정 전환이 더 위험 — 설계 §5). |
| VF 재사용 | 다음 VM은 vfio FLR 뒤 같은 VF를 받는다. VF 수를 바꾸면 드라이버가 VF를 지우고 새로 배정. 호스트가 VF 메모리를 따로 지우지 않음(한계로 적음). |
| vfio 안전 | IOMMU 그룹 없는 VF는 주지 않음, 새 VF는 `sriov_drivers_autoprobe=0`으로 호스트 드라이버가 잡지 않게, vfio 드라이버(또는 그 변형)만 넘김, vgpu 풀 PF의 VF는 다른 풀이 못 가짐(같은 VF 두 번 주기 막음), VF 수 바꾸기는 그 PF의 VF를 쓰는 할당(vGPU·passthrough)이 없을 때만. |
| 누가 VF 배치를 바꾸나 | 풀·허용 형식은 루트 `cluster.admin`, 청구는 `gpu.use` + `allowed_folders`. VF 수는 빈 GPU에서만 노드 할당기가 노드 GPU 잠금 안에서 바꾸고 sysfs 쓰기는 노드 로그에 남는다. AMD VF 수는 사람(GIM·amd-smi)만. |
| 안전한 기본값 | 커널 인자·모듈은 바꾸지 않음(점검이 명령만), 노드 설정 VF 수는 vgpu 풀·GIM PF에 쓰지 않음, NPU·MIG 길은 그대로 막음, 새 칸은 비면 안 씀. |

## 보안 검토

병합 전, 전체 diff를 손으로 훑음(아래는 찾은 것과 처리).

| 찾은 것 | 처리 |
|---|---|
| 앞 판 `select.vf` passthrough 풀이 vgpu 풀 PF의 VF를 함께 가지면 같은 VF가 두 VM에 갈 수 있다 | `owner_on` — vgpu 풀 PF의 VF는 어느 풀에도 들지 않음(NVIDIA 벤더 VFIO VF도) |
| VF 수 바꾸기가 passthrough로 VF를 쓰는 VM의 VF를 없앨 수 있다(쓰임 집합이 vGPU VF만 봄) | `used_vfs`에 passthrough 할당 주소를 더해 바쁘면 거절 |
| 새 VF를 호스트 xe가 잡아 호스트 커널이 테넌트 VF를 만짐 | VF 수 바꾸기 전 `sriov_drivers_autoprobe=0`, 묶인 VF는 vfio-pci로 옮김 |
| 노드 GPU 루프의 노드 설정 VF 수가 VM 켜기와 다투어 VF를 지울 수 있다 | vgpu 풀이 가진 AMD·Intel PF와 GIM PF에는 노드 설정 VF 수를 쓰지 않음(점검이 알림) |
| NVIDIA 벤더 VFIO 노드의 Intel GVT-g iGPU가 벤더 VFIO 길로 가 엉뚱한 sysfs에 쓸 수 있다 | 벤더 VFIO 길은 NVIDIA 장치만, NVIDIA mdev 판정도 NVIDIA 장치만 |
| 점검 고칠 명령이 커널 인자를 바꿈 | 사람이 돌리는 글일 뿐 노드는 돌리지 않음(앞 계획과 같음), 값은 장치 id(4자리 16진)만 끼움 |
| IOMMU 없는 노드에서 VF를 넘기면 DMA 격리가 없다 | IOMMU 그룹 없는 VF는 거절 |

독립 리뷰(따로 띄운 검토자, diff만 읽음): 높음 없음. 같은 VF 두 번 주기·쓰는 VF 없애기는 없음(노드 GPU 잠금 + 예약 + sysfs 다시 읽기), sysfs 경로·고칠
명령에 사용자 글이 들어가지 않음(형식 id·주소는 노드가 찾은 값). 고친 것:

| 찾은 것 | 처리 |
|---|---|
| (중간) 몫 길이 노드 설정 `exclude`의 VF를 주거나 VF 수를 바꿔 없앨 수 있다 | `exclude`를 쓰는 VF로 셈 |
| (중간) GVT-g만 있는 풀은 `ready`가 늘 거짓(몫 형식만 봄), 노드 칩도 | AMD·Intel은 형식(몫·GVT-g)이 있으면 준비 |
| (낮음) VF IOMMU 그룹은 있는지만 봄 | 노드가 알린 VF가 `shared`면 거절, 나머지는 vfio·QEMU가 거절(문서 고침) |
| (낮음) `sriov_drivers_autoprobe` 0을 되돌리지 않음 | 문서에 적음 |
| (낮음) NVIDIA vgpu 풀 PF의 VF를 `select.vf` 풀이 잡던 설정이 VF를 잃음 | 의도(두 번 주기 막음) — 설계에 적음 |
| (낮음) 옛 passthrough VF가 바쁜 PF에 다른 형식 VM은 기다리지 않고 실패 | 안전한 쪽 — 그대로 |
