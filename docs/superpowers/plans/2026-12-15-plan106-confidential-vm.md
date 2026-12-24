<!-- 상태: 완료(main 30aa115e + 1da0c017, 2026-12-15) — 실기 SEV-SNP·TDX 확인은 남음 -->
# Orbivisor 계획 106: 기밀 VM — AMD SEV-SNP·Intel TDX

**Goal:** VM 스펙 `confidential: sev-snp | tdx`로 게스트 메모리를 하이퍼바이저에게서 가린 VM을 QEMU 그대로 켜고, 노드가 SNP·TDX
능력(CPU·KVM·펌웨어·QEMU·자리)을 알려 배치기가 갖춘 노드에만 놓으며, 기밀 VM에서 되지 않는 것(라이브 이주·메모리 스냅샷·풍선·
KSM·hugepages·핫플러그·GPU·호스트 vTPM·Secure Boot)을 분명한 오류로 막고 HA·비우기는 다시 켜기로 보내며, 게스트 증명을 검증하는
쪽이 쓸 예상 launch measurement(SNP)·MRTD(TDX)와 `host_data`·`mrconfigid`를 보인다.

**설계:** `docs/superpowers/specs/2026-12-15-confidential-vm-design.md`. 로드맵: `2026-12-04-remaining-work.md` "보안 로드맵" 6번.

**실기 검증은 미룬다**: 실험실(Rocky 10 aarch64 TCG)·CI 어디에도 SEV-SNP·TDX CPU가 없다. 이 계획은 단위·가짜 sysfs·명령줄 골든·
측정값 골든·API(FakeStorage)·웹 시험으로 끝내고, 진짜 기밀 VM 켜기는 하드웨어를 빌릴 때 설계 §10.2 절차로 한다.

## 단계
순서: 106-1(타입·순수 함수) → 106-2(노드: 능력·명령줄·측정값)와 106-3(API·배치·이동·CLI·Terraform)은 따로 짓고 합친다 →
106-4(웹·안내서) → 실험실(능력 없음 경로) → 실기(미룸).
각 단계 끝에 `CARGO_INCREMENTAL=0 cargo build --workspace --tests --all-features`, clippy `--all-targets --all-features -D warnings`,
바뀐 크레이트 시험, 스키마가 바뀌면 data-format 줄(`cargo test -p orbivisord --bins data_format`이 알려 줌)과 terraform
`TestSchemasMatchTheServer`(`ORBIVISOR_OPENAPI`), 옛 이름 검사 `sh packaging/tests/name-test.sh`. **Linux 전용 시험 파일
(`#![cfg(... target_os = "linux")]`)의 구조체 리터럴도 고친다** — 이 Mac에서는 빌드되지 않는다. `VmSpec`·`VmRuntimeSpec`
리터럴은 둘 다 `hardened` 칸이 있어 `grep -rn "hardened: false" crates`(38파일 40곳 — `orbivisor-driver/tests/qemu_driver.rs`·
`orbivisor-qemu/tests/hotplug.rs`·`orbivisor-reconciler/tests/*` 포함)로, 빠진 `VmRuntimeSpec`은 `grep -rln "VmRuntimeSpec {" crates`
(25파일)로, `NodeStatus`는 `..Default::default()`를 쓰지 않는 곳을 `grep -rn "NodeStatus {"`로.

| 단계 | 내용 | 시험 |
|---|---|---|
| 106-1 | `orbivisor-types`: `CvmTech`(`sev-snp`·`tdx`), `VmSpec.confidential: Option<CvmTech>`(없으면 안 씀), `VmSpec::confidential_conflicts()`(설계 §2 표 — `machine`·`firmware`·`secure_boot`·`tpm`·`gpus`·`hugepages`·`max_memory_mib`·`max_vcpus`·`cpu`·`numa_memory` 차례 고정), `hardened_missing`이 기밀이면 `secure_boot`·`tpm`을 빼게; `NodeStatus.confidential: Option<NodeConfidential{sev_snp, tdx: CvmSupport{state: ready·disabled·unsupported, reason, slots, firmware, firmware_sha256, qgs}}>`; `VmRuntimeSpec.confidential: Option<RuntimeCvm{tech, host_data}>`; `VmStatus.confidential: Option<VmConfidentialStatus{tech, node, started_at, measurement, host_data, firmware_sha256, vcpus, cpu_sig, policy, verified}>`; 순수 `cvm.rs` — `host_data(vm_id)`(SHA-256)·`mrconfigid(vm_id)`(SHA-384, 접두 `orbivisor/cvm/v1`)·base64/hex 꼴; 기준 점검 3(`cvm-support`·`cvm-firmware-same`·`vm-confidential`, 28 → 31)과 기밀 VM의 `vm-secure-boot`·`vm-tpm` 통과+detail; 기능 상수 `CONFIDENTIAL_VM = "confidential-vm"`(**`FEATURES`에 넣지 않음** — 106-2); 모든 `VmSpec`·`VmRuntimeSpec` 리터럴에 `confidential: None` | 단위: 직렬화(없으면 칸 없음·`"sev-snp"` 왕복·모르는 값 거절), 충돌 표(칸마다 하나씩·모두·없음, `cpu.model`이 `host`가 아니거나 플래그가 있음, `numa`가 모양만이면 통과), 강화+기밀 `hardened_missing`, `host_data`·`mrconfigid` 고정 벡터(정한 id → 정한 hex), 점검 표(ready·disabled·unsupported·None, 펌웨어 해시 하나·둘, 기밀 VM·가능 노드의 보통 VM·가능 노드 없음) |
| 106-2 | 노드: `orbivisor-qemu` — firmware descriptor에서 `amd-sev-snp`·`intel-tdx`(`mapping.device: memory`) 펌웨어 찾기(`firmware.rs`, 설정이 이김), `HostProfile.confidential{snp: Option<{firmware, cbitpos, reduced_phys_bits}>, tdx: Option<{firmware, qgs}>}`, `build`의 SNP·TDX 인자(설계 §4 — `-machine …,smm=off,mem-merge=off[,kernel-irqchip=split],confidential-guest-support=cvm0,memory-backend=ram0`, `memory-backend-memfd`, `sev-snp-guest`/`tdx-guest`(QGS면 JSON `-object`), `-bios`, pflash·TPM·balloon·virtio-mem 없음, virtio-pci `iommu_platform=on`, vNUMA면 노드마다 memfd), `check_compat` 거절(`ConfidentialUnavailable`·충돌); 순수 `cvm_measure.rs` — `snp_launch_digest`·`tdx_mrtd`(OVMF GUID 표·TDVF 표 풀기); 드라이버 `Hypervisor::confidential_caps()`(`CvmEnv` 뿌리 — `/proc/cpuinfo`·`/sys/module/kvm_{amd,intel}/parameters`·`/dev/sev`·`misc.capacity`·`qemu -object help`, SNP `query-sev-capabilities`는 CPU 카탈로그 탐색 QEMU에서), 기밀 VM은 UEFI 변수 사본을 만들지 않음, 켤 때 측정값 계산·SNP QMP `query-sev` 확인 → 켜기 결과; reconciler `resolve.rs`가 `RuntimeCvm`(host_data)를 채우고 `VmStatus.confidential`을 씀(바뀔 때만); `orbivisord` 설정 `[confidential] snp_firmware·tdx_firmware·tdx_qgs`(예시 파일·`docs/architecture.md`), 검사 루프가 `NodeStatus.confidential`을 바뀔 때만 씀(`firmware_caps` 자리), 기능 `confidential-vm`을 `FEATURES` 끝에, `upgrade.rs` `MIXED_CHECKED`; 실험실 svc01에서 측정값 골든 기댓값 뽑기(아래 주의) | 단위: 능력 표(가짜 sysfs·procfs·cgroup·`/dev/sev`·가짜 QEMU 스크립트 — SNP ready·`sev_snp=N` disabled·펌웨어 없음 disabled·QEMU에 객체 없음 disabled·CPU 플래그 없음 unsupported·TDX 같은 표·`misc.capacity` 줄 없음 → slots None·aarch64 → None), descriptor 고르기(SNP·TDX·flash 매핑은 안 고름·설정 우선·빈 파일 가림), 명령줄 골든(SNP 전체 줄·TDX 전체 줄·TDX+QGS JSON·vNUMA memfd·`iommu_platform`이 virtio 장치마다·기밀 아님은 지금과 바이트까지 같음), `check_compat`(노드 능력 없음·secure_boot·tpm·gpus·hugepages·virtio-mem 배치), 측정값 골든(시험이 합성 OVMF(GUID 표·SEV 메타데이터·reset block)·합성 TDVF를 만들고 참조 도구로 뽑은 hex와 견줌, vCPU 1·4, 표 깨짐 → 오류), 켜기 결과 → `VmStatus.confidential`(가짜 QMP `query-sev` sev-snp/running → verified 참, 다른 답 → 거짓), UEFI 변수 파일을 만들지 않음, `data_format` |
| 106-3 | API: `prepare`에서 `confidential`이면 기능(409 `cluster_upgrading`, 검증보다 먼저) → 400 `confidential_conflicts`(`details.conflicts`) → 409 `confidential_unavailable`(위트니스 아닌 `ready` 노드 없음), 실행 중 바꾸기 409 `vm_running`, 강화 검증과의 차례(설계 §2); 배치 `scheduler::not_confidential`(`base_fits` — `not_hardened` 옆, 까닭 `not_confidential_capable`·`confidential_slots_full`, `starts_on`·`--node`·fleet 받기·복원 포함), 자리 셈(노드에 켜기로 된 같은 기술 VM 수); `gpu_vm` → `cold_only(vm) -> Option<&str>`로 넓혀 `check_migration`·fleet 옮기기(409 `confidential_live_migration_unsupported`)·`balance::movable`(DPM 포함)·`tasks/drain.rs`(정책 `gpu_policy` 그대로, 막는 문구에 기밀 VM)·`ha.rs` 되돌리기(restart면 찬 옮기기); 스냅샷 `has_gpus` 자리에 기밀(409 `confidential_state_not_savable`, 예약은 디스크만); CLI `vm create --confidential`, `vm set --confidential sev-snp\|tdx\|off`, `vm show` 기밀 묶음, `vm attestation <vm> [-o json]`, `node show` 기밀 줄; Terraform `kinds.go` VM 속성 `confidential` | API(FakeStorage — 시험이 노드 상태에 `confidential`·기능을 씀): 기능 409, 충돌 400 목록, `confidential_unavailable`, 실행 중 409, 강화+기밀 통과·강화 단독은 그대로, 배치 까닭 둘(자리 찬 노드 건너뜀·`--node` 거절), 라이브 이주·fleet 409, 비우기 block·restart·stop(기밀 VM이 라이브로 가지 않음), 균형 `movable` 까닭, HA 되살리기가 `ready` 노드만, 메모리 스냅샷·되돌리기 409·예약은 디스크만; 단위: CLI 꼴(`vm show` 묶음·`attestation` JSON·`node show` 줄), terraform `TestSchemasMatchTheServer` |
| 106-4 | 웹: `pnpm gen:api`; 공용 `vms/confidential.ts`(기능·기술 이름·`readyTechs(nodes)`·잠그는 칸); 빌더 고급 서랍 "펌웨어·보안"에 "기밀 VM" 선택(설계 §7 — 잠금·암호화 기본 켬·한 줄 안내, 강화 스위치가 TPM·SB를 채우지 않게 `HARDENED_FIELDS` 분기), VM 고치기 `FirmwareSection` 같은 선택(실행 중 잠금), VM 칩, VM 상세 "기밀 VM" 카드(measurement 복사·host_data·펌웨어 해시·확인·"계산값 — 실기 검증 전" 배지·안내서 링크), 옮기기 대화상자 라이브 막음·스냅샷 대화상자 메모리 막음, 노드 개요 "기밀 컴퓨팅" 줄(상태 칩·자리·펌웨어·까닭·QGS 경고), 오류 번역(새 코드 넷·`no_node` 두 까닭 덧붙임·`details.conflicts` 칸 이름), 보안 점검 문구 3·기밀 VM의 SB·TPM detail; 안내서 `docs/guide/security.md` "기밀 VM(SEV-SNP·TDX)" 절과 CLI·API 표, `docs/guide/ha.md`에 다시 켜기 한 줄, `docs/index.md` 설계·계획 줄, `2026-12-04-remaining-work.md` 로드맵 6번 줄 | vitest: 빌더 선택(기술 없음 숨김·하나만 ready·켜면 잠금·끄면 풀림·강화와 함께), 고치기 실행 중 잠금, 상세 카드(값·꺼짐·복사), 옮기기·스냅샷 막음, 노드 줄(ready·disabled 까닭·unsupported·QGS), 오류 번역(i18n 두 언어), 점검 문구; `pnpm lint`·`pnpm build`, 안내서 링크 |
| 실험실 | svc01·svc02 배포(aarch64 TCG — 능력 없음 경로): 노드 `confidential` 없음·기능 알림, `vm create --confidential sev-snp` 409 `confidential_unavailable`, 충돌 400 목록(`--tpm`·`--secure-boot`와 함께), 웹 빌더에 선택이 없음·보안 점검 새 항목 unknown, 기존 VM 켜기·이주가 그대로(명령줄 바이트 그대로) | 기록을 이 파일에 |
| 실기(미룸) | 설계 §10.2: SNP·TDX 노드 둘씩, 기밀 VM 켜기·게스트 보고서의 measurement/MRTD·host_data/mrconfigid가 `VmStatus.confidential`과 같은지·호스트에서 게스트 메모리 안 보임·이주/메모리 스냅샷 거절·비우기·HA 다시 켜기·비root+SELinux·자리 한도, 통합 시험 `cvm-it`, 설계 §10.3의 열한 가지를 정해 명령줄·셈을 고침 | 하드웨어를 빌릴 때 |

## 완료 기준
- [x] 타입·충돌 표·host_data·기준 점검 — 106-1
- [x] 노드 능력·명령줄·측정값·VM 상태 — 106-2
- [x] API 검증·배치·이동 막기·스냅샷·CLI·Terraform — 106-3
- [x] 웹·안내서 — 106-4
- [x] main 합침·CI·실험실(능력 없음 경로)
- [ ] 실기 검증(SEV-SNP·TDX 하드웨어 — 미룸)

## 주의(앞 계획에서 배운 것)
- 구조체 필드를 더한 뒤 `cargo build --workspace --tests --all-features`, 그리고 Linux 전용 시험 파일의 리터럴을 grep으로 확인(위
  "단계"의 grep 셋). `VmSpec`은 40곳이라 106-1이 한 번에 고치고, 106-2·106-3은 새 리터럴을 만들 때만.
- 이 계획은 기본 경보 규칙을 더하지 않는다(설계 §12-9). 더하게 되면 `alerts/engine.rs` `install_defaults`의 `eligible`과 **`done`**
  식에 새 조건을 넣는다(104 실험실 버그 3d47f70f) — 기존 기본 규칙 개수 시험도 함께.
- 106-2가 `FEATURES`에 `confidential-vm`을 넣으면 106-3 시험이 노드에 기능을 직접 더하던 것과 합친 뒤에도 맞는지 본다(105 합침에서
  `tests/alerts.rs` 목록이 깨졌던 것과 같은 꼴 — 기능 수·기본 목록을 세는 시험).
- 측정값 골든 기댓값: 시험이 만드는 합성 펌웨어를 파일로 떨군 뒤 실험실 svc01에서 `python3 -m venv /tmp/m && /tmp/m/bin/pip install
  sev-snp-measure`(TDX는 같은 셈의 참조 도구)로 한 번 뽑아 시험에 박는다(어떤 판·명령인지 실행 기록에). 순수 셈이라 CPU가 필요 없다.
  기댓값을 우리 코드로 뽑지 않는다(제 답을 제가 맞히는 시험이 됨).
- 명령줄을 바꾸는 곳은 기밀 VM에서만 — 보통 VM의 명령줄은 바이트까지 같아야 이주 양쪽이 맞는다(기존 골든 시험이 지킴).
- utoipa: `Resource<…>` 필드는 `#[schema(inline)]`. 새 enum은 `openapi` 기능 아래 `ToSchema`.
- 프로세스 전역에 `Arc<Cluster>`를 쥐지 않는다.
- 노드 상태 칸은 바뀔 때만 쓴다. 등록(`record_node`)이 새 칸(`confidential`)을 지우지 않게.
- 웹: 새 오류 코드는 `errors.*` 두 언어 모두(i18n 시험이 요구), 새 바꾸는 라우트는 없으므로 감사 문구는 그대로.
- `web/tsconfig.tsbuildinfo`·`.dripper` 커밋 금지, `git commit -a` 금지(경로를 하나씩 stage). 디스크: `CARGO_INCREMENTAL=0`, 끝난
  작업트리 지움(`*-target` 포함).

## 실행 후 기록

### 106-1 (2026-12-15)
- 주인 결정(기록): SNP launch measurement·TDX MRTD를 Rust로 다시 짜는 것을 받아들임 — 계획대로 106-2(`orbivisor-qemu::cvm_measure`)
  몫이라 106-1에는 넣지 않음. 라이브로 못 옮길 때의 정책은 **`gpu_policy`를 기밀 VM에도 그대로 씀**(두 번째 설정 없음 — 106-3).
- 새 모듈 `orbivisor-types/src/cvm.rs`: `CvmTech`(`sev-snp`·`tdx`, `ALL`·`as_str()`·`label()` "SEV-SNP"·"TDX"), `CvmState`(`ready`·
  `disabled`·`unsupported`), `CvmSupport{state, reason, slots, firmware, firmware_sha256, qgs}`(빈 칸·`qgs: false`는 쓰지 않음),
  `NodeConfidential{sev_snp, tdx}`(`get(tech)`·`ready(tech)`), `RuntimeCvm{tech, host_data(base64)}`(`RuntimeCvm::new(tech, vm_id)`),
  `VmConfidentialStatus{tech, node, started_at(유닉스 ms), measurement(hex, 못 셈 = 빈 문자열), host_data(hex — TDX는 mrconfigid),
  firmware_sha256, vcpus: u32, cpu_sig?, policy?, verified?}`. 순수 함수 `CVM_DOMAIN = b"orbivisor/cvm/v1"`, `host_data(vm_id) ->
  [u8;32]`(SHA-256(도메인 ‖ `Uuid::as_bytes` 16바이트)), `mrconfigid(vm_id) -> [u8;48]`(SHA-384, 같은 입력), `binding(tech, id)`·
  `binding_base64`(QEMU 인자)·`binding_hex`(상태·보고서). 고정 벡터 기댓값은 Python `hashlib`로 뽑음(우리 코드가 아님).
- `VmSpec.confidential: Option<CvmTech>`(`hardened` 뒤, 없으면 쓰지 않음 — 모르는 값은 풀기 거절), `VmSpec::confidential_conflicts()
  -> Vec<&'static str>` — 차례 `machine`(q35 아님)·`firmware`(UEFI 아님)·`secure_boot`·`tpm`·`gpus`·`hugepages`·`max_memory_mib`
  (`memory_mib`와 다름)·`max_vcpus`(`cpu.vcpus()`와 다름)·`cpu`(모델 `host` 아님 — `cluster`·`max`도 — 또는 플래그 있음)·
  `numa_memory`(`numa.memory` 있음; vNUMA 모양·전용 vCPU는 통과). `confidential`과 상관없이 센다(부르는 쪽이 `is_some()`을 봄).
  `hardened_missing()`은 `confidential`이 있으면 `secure_boot`·`tpm`을 빼고 `firmware`·`encryption`·`gpus`는 그대로.
- `VmRuntimeSpec.confidential: Option<RuntimeCvm>`(없으면 안 씀). reconciler `resolve.rs`는 지금 `None` — **106-2가
  `vm.spec.confidential.map(|t| RuntimeCvm::new(t, vm.id))`로 채운다**.
- `VmStatus.confidential: Option<VmConfidentialStatus>` — 문서로 "켤 때 `running`과 함께 바뀔 때만 쓰고 QEMU가 없어지면 지운다"로
  정함(웹 "꺼지면 켜면 계산됨"과 맞춤). worker `write_power_off`의 `VmStatus` 리터럴은 `confidential: None`(꺼질 때 지움) —
  106-2는 켜는 길(`running` 쓰기)에서 채우면 된다.
- `NodeStatus.confidential: Option<NodeConfidential>`(맨 끝 칸). 등록 `record_node`(`bootstrap.rs`)는 **지우지 않고 그대로 둠**
  (`status.confidential.take()`) — 106-2가 `firmware_caps`처럼 시작 때 값을 쓰도록 바꾼다.
- 기능 상수 `node::CONFIDENTIAL_VM = "confidential-vm"`(정의만, **`FEATURES`에 넣지 않음** — 106-2가 끝에 넣고 `FEATURES.last()`
  시험을 고침).
- 기준 점검(`baseline.rs`, 28 → 31, 무게 합 48 → 51, 셋 다 무게 1·warn): 클러스터 `cvm-firmware-same`(`host-trust` 뒤 — 기술마다
  `ready` 노드의 `firmware_sha256` 가짓수가 하나면 통과, 여럿이면 "SEV-SNP firmware differs: a, b, c"(이름 순, 둘 다면 `; `로
  이음), `ready` 노드가 없으면 unknown "no node can run confidential VMs"; 해시를 알리지 않은 ready 노드는 세지 않음), 노드
  `cvm-support`(`node-trust` 뒤 — ready가 있으면 통과, disabled만이면 warn "SEV-SNP: <reason>[; TDX: <reason>]", 둘 다 unsupported면
  unknown, 값 없음 unknown "not reported by the node"), VM `vm-confidential`(`vm-hardened` 뒤 — 기밀 VM 통과, 놓인 노드(없으면 아무
  노드)가 어느 기술이든 ready면 warn "could run as a confidential VM", 아니면 unknown). 기밀 VM의 `vm-secure-boot`·`vm-tpm`은 통과 +
  detail "confidential VM: the launch measurement covers firmware".
- 리터럴: `confidential: None`을 `hardened: false` 40곳(38파일 — Linux 전용 `orbivisor-driver/tests/qemu_*.rs`·
  `orbivisor-qemu/tests/*.rs`·`orbivisor-reconciler/tests/*` 포함)에, `NodeStatus` 리터럴 8곳(`attestation: None` 옆 — API 시험
  7·`scheduler.rs` 1)에, `VmStatus` 리터럴 2곳(`worker.rs`·`reconciler/tests/reconcile.rs`)에 더함. 괄호 짝 맞추는 스크립트로
  `VmRuntimeSpec`·`NodeStatus`·`VmSpec`·`VmStatus` 리터럴 가운데 `..` 없이 `confidential`이 빠진 곳이 없음을 확인.
- **설계와 다름**: ① 충돌 칸 이름은 설계 표의 `cpu.max_vcpus`·`cpu.model`·`numa.memory`가 아니라 계획 106-1 줄의 `max_vcpus`·`cpu`·
  `numa_memory`(웹이 `details.conflicts`를 번역할 키). ② Terraform `kinds.go` VM 속성 `confidential`(String)을 106-3에서 **당겨 옴** —
  `VmSpec`에 칸이 생기면 `TestSchemasMatchTheServer`가 바로 깨지므로(104는 칸과 속성을 한 단계에 넣음). 106-3은 Terraform을 다시
  하지 않아도 된다.
- data-format 줄 하나(같은 번호 — 새 칸은 모두 `Option`·`skip_serializing_if`). OpenAPI 바뀜(`VmSpec`·`VmStatus`·`NodeStatus`와 새
  스키마 `CvmTech`·`CvmState`·`CvmSupport`·`NodeConfidential`·`VmConfidentialStatus`) — 웹 API 타입은 106-4에서 다시 만든다.
- 106-2·106-3이 알 것: 106-3의 `prepare` 검증은 `spec.confidential.is_some()`일 때 `confidential_conflicts()`가 비지 않으면 400
  `confidential_conflicts`(`details.conflicts` = 그 목록 그대로), 기술 ready 노드 확인은 `n.status.confidential.as_ref().is_some_and(|c|
  c.ready(tech))`, 자리는 `c.get(tech).slots`. 강화+기밀은 `hardened_missing()`이 이미 맞춰 줌. 사람 이름은 `tech.label()`.

### 106-2 (2026-12-15)
- **측정값(`orbivisor-qemu::cvm_measure`, 순수)**: `snp_launch_digest(firmware, vcpus, cpu_sig)`(OVMF GUID 표 — 꼬리
  `96b582de…`, SEV-ES reset block, "ASEV" 메타데이터 — 펌웨어 4 GiB 아래 끝 → 섹션 SNP_SEC_MEM·SVSM_CAA·커널 해시 0 페이지,
  SECRETS·CPUID 한 쪽 → vCPU마다 VMSA(BSP eip `0xfffffff0`, AP는 reset block, `rdx = cpu_sig`, `sev_features = 0x1`),
  SNP `PAGE_INFO` SHA-384 잇기), `tdx_mrtd(firmware)`("TDVF" 표, 섹션 차례로 **페이지마다** `MEM.PAGE.ADD`(`PAGE_AUG`면 없음) 뒤
  `MR_EXTEND`면 그 페이지의 `MR.EXTEND` 16번 — QEMU 9+·KVM `KVM_TDX_INIT_MEM_REGION` 차례), `cpu_sig(family, model, stepping)`,
  `SNP_POLICY = 0x30000`. 표가 깨지면 `MeasureError`(섹션 64·페이지 0x10000 상한).
- **골든 기댓값(우리 코드로 뽑지 않음)**: 시험이 합성 OVMF(16쪽, 섹션 다섯 — 모든 종류)·합성 TDVF(16쪽, CFV·BFV(`MR_EXTEND`)·
  TD_HOB·TempMem·`PAGE_AUG` TempMem)를 만들고 `ORBIVISOR_CVM_DUMP=<dir>`면 파일로 떨군다(`snp-ovmf.fd` SHA-256 `ca0e2900…`,
  `tdvf.fd` `520abb1a…`). SNP는 IBM/virtee **`sev-snp-measure` 0.0.13**(PyPI, 이 Mac의 Python 3.14 venv — 실험실까지 갈 필요 없음,
  순수 셈)으로 `--mode snp --vcpus {1,4} --vcpu-family 25 --vcpu-model 17 --vcpu-stepping 1`과 `--vcpus 2 --vcpu-sig 0x00830f10`
  (기본 `--vmm-type QEMU`·`--guest-features 0x1`) 세 값, `cpu_sig` 넷도 그 도구의 `vcpu_types.cpu_sig`로. TDX는 PyPI·Intel에 쓸 만한
  참조 도구가 없어(`tdx-measure`·`tdx-tools` 패키지 없음, `intel/tdx-tools` 저장소 없음) 실기 TDX quote로 맞춘 Phala/dstack
  **`dstack-mr` 0.6.8**(github.com/Dstack-TEE/dstack `3e057829`)의 `Tdvf::parse(..).mrtd_single_pass()`를 시험 하나로 불러 뽑음
  (같은 도구의 `mrtd_two_pass` — QEMU 8.x Intel 트리 — 은 다른 값 `1bebb6e8…`이라 시험 주석에 적음). 두 셈 모두 첫 실행에 맞음.
- **firmware descriptor**(`firmware.rs`): `cvm_firmware(desc, tech)`·`discover_cvm(dirs, tech)` — `uefi`·`mapping.device: memory`
  (`filename`)·x86_64 q35·기능 `amd-sev-snp`/`intel-tdx`, flash 매핑은 고르지 않음. 디렉터리 차례(가림·빈 파일·이름 순)는
  Secure Boot와 공용 `find`로 뽑음(동작 그대로).
- **`HostProfile.confidential: HostCvm{snp: Option<SnpHost{firmware, cbitpos, reduced_phys_bits, cpu_sig}>, tdx:
  Option<TdxHost{firmware, qgs: Option<PathBuf>}>}`** — 리터럴 8곳(Linux 전용 `qemu_boot`·`cdrom`·`hotplug`·`qemu_driver` 포함).
- **명령줄**(`cmdline.rs`): 설계 §4 그대로 — `-machine q35,smm=off,mem-merge=off[,kernel-irqchip=split],confidential-guest-support=
  cvm0[,memory-backend=ram0],accel=kvm`, `-object memory-backend-memfd,id=ram0`(vNUMA면 노드마다 `ram-node<i>` memfd, `host-nodes`
  없음), `-object sev-snp-guest,id=cvm0,cbitpos=…,reduced-phys-bits=…,policy=0x30000,host-data=…`·`tdx-guest,id=cvm0,
  sept-ve-disable=on,mrconfigid=…`(QGS면 JSON `quote-generation-socket {type: unix}`), pflash 대신 `-bios`, 풍선 없음,
  virtio-blk·virtio-net·virtio-scsi·virtio-serial에 `,iommu_platform=on`. `check_compat`: 런타임 충돌(`cvm_conflicts` — 106-1과 같은
  이름·차례, 핫플러그 루트 포트만 있는 배치는 통과) → `ConfidentialConflicts("…")`(`confidential_conflicts:`), 노드에 그 기술 값이
  없거나 KVM 아님 → `ConfidentialUnavailable(label)`(`confidential_unavailable:`). 골든: insta 새 스냅숏 둘(`sev_snp_vm`·`tdx_vm`),
  기존 스냅숏·골든 시험은 손대지 않고 통과(보통 VM 명령줄 바이트 그대로).
- **드라이버**: 새 `orbivisor-driver::cvm` — `CvmEnv{proc, sys, dev, cgroup}`(`under(root)`로 가짜 뿌리), `CvmSettings{env,
  snp_firmware, tdx_firmware, tdx_qgs, descriptor_dirs}`(`QemuConfig.confidential`, 리터럴 10곳 — Linux 전용 driver 시험 파일 포함),
  순수 `detect(settings, arch, accel, object_help, cbitpos) -> Option<CvmCaps{node, host}>`(설계 §3 차례: CPU 플래그 → KVM
  (`kvm_amd sev_snp`·`kvm_intel tdx`, KVM 아니면 그 까닭) → `/dev/sev` → `-object help` → 펌웨어(설정이 이김, 읽어 SHA-256) → C 비트;
  `misc.capacity` `sev_es`·`tdx` 줄이 자리, 없으면 None; `tdx_host_platform`이 없으면 KVM 값만; aarch64 None; disabled여도 자리·
  펌웨어는 알림). `Hypervisor::confidential_caps()`(기본 None, QEMU는 `-object help` 5초 → `detect` → 노드 쪽 값을 `cvm` 잠금에
  기억)·`confidential_launch(id)`(기본 None, QEMU는 실행 디렉터리 `confidential.json`). 켤 때: 기밀 VM은 UEFI 변수 준비·복사를
  하지 않고, 기억한 노드 값을 얹은 `HostProfile`로 명령줄을 만들고, `cont` 뒤 `record_cvm`이 펌웨어를 읽어 `launch_status`
  (measurement — 못 셈 빈 값+경고, host_data hex, 펌웨어 해시, vCPU, SNP cpu_sig·policy) + SNP QMP `query-sev`(`snp_running`:
  `sev-type: sev-snp`·`state: running`)를 `confidential.json`에 씀. 실행 중 붙이는 virtio 디스크·NIC도 그 파일이 있으면
  `iommu_platform: true`. Mock: `set_confidential_caps`, 켠 기밀 VM에 `MockHypervisor::mock_cvm_launch`.
- **reconciler**: `resolve.rs`가 `RuntimeCvm::new(t, vm.id)`, 실행 중 분기에서 기밀 VM(또는 값이 남은 VM)은
  `confidential_launch`에 `node`를 이 노드로 채워 `VmStatus.confidential`에 씀(상태 쓰기가 바뀔 때만), QEMU가 없거나 끄는 길
  다섯 곳(`started_at = None` 자리)에서 지움. 기밀 VM은 UEFI 변수를 받아 오지 않고 `firmware_node`를 옮기지 않음.
- **orbivisord**: 설정 `[confidential] snp_firmware·tdx_firmware·tdx_qgs`(`unix:/path` 또는 경로 — 다른 꼴은 시작 때 거절),
  예시 파일·`docs/architecture.md` 절 목록. `member.rs`가 등록 전에 `confidential_caps()`를 읽어 `Host.confidential`, **`record_node`는
  106-1의 "지우지 않음"을 `firmware_caps`처럼 노드 값 쓰기로 바꿈**(위트니스·aarch64는 None), 검사 루프 `CheckerConfig.confidential`
  (다르면 다시 씀, None이면 건드리지 않음). 기능 `confidential-vm`을 `FEATURES` 끝에(`FEATURES.last()` 시험·기능 목록 시험·
  `bootstrap.rs` 기대 목록 넷 고침), `upgrade.rs` `MIXED_CHECKED` + 섞인 판 단언(새 노드가 `confidential: sev-snp` VM 만들기를
  409 `cluster_upgrading`).
- **설계와 다름**: ① SNP C 비트는 QMP `query-sev-capabilities`(CPU 탐침 QEMU)가 아니라 CPUID 0x8000001F EBX[5:0]을 직접 읽음
  (`cvm::host_cbitpos`, x86_64만) — QEMU가 같은 CPUID에서 그 값을 내고 `reduced-phys-bits`는 늘 1로 알리므로 같은 값, CPU 탐침
  고정물·`CpuProbe` 모양을 바꾸지 않음. ② "켜기 결과"는 `Hypervisor::start`의 반환을 바꾸지 않고 실행 디렉터리 기록 +
  `confidential_launch(id)`(옛 `saved_hardware`와 같은 길 — opld 재시작 뒤에도 읽힘). ③ `SnpHost.cpu_sig`(호스트
  `/proc/cpuinfo`)를 노드 값에 둠. ④ 실행 중 붙이는 virtio 장치의 `iommu_platform`(설계 §4에는 명령줄만).
- 검증: `CARGO_INCREMENTAL=0 cargo build --workspace --tests --all-features`·`cargo fmt --check`·`cargo clippy --workspace
  --all-targets --all-features -D warnings` 깨끗, 시험 types 1219+2, qemu 176, driver 635+8+5(비기능), reconciler 모두(firmware 9 포함),
  orbivisord `--bins` 514(data_format 포함 — 스키마 그대로라 새 줄 없음), api `--test alerts` 53, `name-test.sh` 통과.
- 106-3·합칠 때 알 것: `FEATURES`에 `confidential-vm`이 생겼다 — 106-3 시험이 노드 기능에 직접 더하던 것과 겹치지 않는지,
  `upgrade-it`의 새 단언은 106-3의 `prepare` 기능 검사(409 `cluster_upgrading`)가 있어야 통과한다(이 가지 홀로는 실패). 노드는
  `NodeStatus.confidential`을 x86_64 KVM 노드에서만 쓰고 aarch64 실험실은 None. 106-4(웹): `VmStatus.confidential.measurement`가 빈
  문자열이면 "셈하지 못함", TDX `verified`는 늘 없음.


### 106-3 (2026-12-15)
- `vms.rs` `prepare`: `confidential`이면 `require_feature(CONFIDENTIAL_VM)`(강화 기능 확인 바로 뒤 — 검증보다 먼저, 409
  `cluster_upgrading`) → `check_confidential`(`check_hardened` 바로 앞): 충돌이 있으면 400 `confidential_conflicts`(`details.conflicts` =
  `confidential_conflicts()` 그대로, 메시지 끝 "fix a, b"), 그다음 **새로 켜거나 기술을 바꿀 때만**(저장된 VM과 같은 기술이면 보지
  않음 — 능력을 잃은 노드가 있어도 이름 바꾸기 같은 고치기를 막지 않게) 위트니스 아닌 노드 가운데 그 기술 `ready`가 없으면 409
  `confidential_unavailable`("no node can run SEV-SNP VMs; see `orbivisorctl node get` …" — CLI 명령 이름은 `node get`).
  `update_vm`: 실행 중(`!is_stopped`)에 `confidential`이 바뀌면 409 `vm_running`(끄면서 바꾸기도). 강화+기밀은 106-1의
  `hardened_missing`으로 Secure Boot·TPM 없이 통과(시험). `update_vm`·`migrate_vm`·스냅샷 핸들러 설명에 새 코드.
- 배치 `scheduler::not_confidential(spec, inv, node, skip, assign)`(`base_fits`의 `not_hardened` 뒤 — 배치·HA·옮기기 대상·DPM·균형·
  fleet 받기·복원·찬 옮기기가 지남, `starts_on`·노드를 준 만들기/고치기의 409 `no_node`에도): 값 없음 `node "X" cannot run SEV-SNP
  VMs: not reported by the node (not_confidential_capable)`, unsupported "the CPU does not support it", disabled는 노드의 `reason`;
  `slots`가 있으면 그 노드에 켜기로 된(`placement::occupied` — `spec.power` running·마이그레이션 대상 포함, `skip` 빼고) 같은 기술 VM
  수가 차면 `node "X" has no free SEV-SNP slot (1 of 1 in use) (confidential_slots_full)`. 다른 기술·꺼진 VM은 세지 않음.
- `scheduler::cold_only(vm) -> Option<&'static str>`("has GPUs" — `gpu_vm` 그대로, "confidential VM" — `spec`이나 `status.confidential`).
  `gpu_vm`은 GPU 자리 셈에 남김. 넓힌 곳: `check_migration`·fleet `check_source_vm`(409 `confidential_live_migration_unsupported`,
  "stop it and start it on another node, or use `vm move --cold`"/"fleet-move" — 공용 `vms::confidential_live_migration`),
  `balance::movable`(Err "confidential VM" — DPM도 이 길), 비우기(`tasks/drain.rs` — 정책 `gpu_policy` 그대로, block이면 **까닭은
  GPU와 같은 문구**, 머리는 "N confidential VM(s) block the drain"으로 GPU("N GPU VM(s) …")와 따로 묶음; 비우기 대상 고르기·미리
  보기 `Blocked` 코드 `confidential_live_migration_unsupported`), `ha.rs` `pick_live`("confidential VMs cannot be migrated live")·
  되돌아가기(restart면 `start_cold_move`, 대상은 켤 때 조건 `vm_fits`).
- 스냅샷: `has_gpus` 자리를 `state_not_savable(spec, vm, instead)`로 — GPU 먼저 `gpu_state_not_savable`, 기밀(스펙·지금 스펙·
  `status.confidential`)은 409 `confidential_state_not_savable`(만들기 `memory: true`·메모리 스냅샷 되돌리기), 메모리를 말하지 않으면
  디스크만. **설계와 다름(고침)**: 예약 스냅샷은 `schedule.rs` `plan`이 `cold_only`면 메모리를 끔 — GPU VM도 그동안 메모리 예약이면
  만들기마다 409로 거절됐다(설계 §6 "GPU와 같음"은 실제로는 아니었음).
- 더함: fleet 꺼서 옮기기 대상 확인(`check_remote_features`)에 `confidential`이면 원격이 `confidential-vm`을 알아야 함(409
  `remote_upgrading`, GPU 줄 옆).
- CLI(`orbivisorctl/src/firmware.rs` `FirmwareArgs.confidential: sev-snp|tdx|off` — `vm create|set` 공용, `vm set` 바꿀 칸 무리에
  `confidential`): 만들기·고치기 본문에 넣고 `off`는 칸을 뺌, 완료 줄 "confidential sev-snp|off". `vm get`(계획의 `vm show`) stderr 묶음
  `confidential: SEV-SNP on node cvm2 (verified yes|no|unknown)` + `  measurement:`(빈 값 "not computed")·`  host data:`·
  `  firmware sha256:`, 꺼져 있으면 `confidential: TDX (values are computed when it starts)`. 새 `vm attestation <vm>`(텍스트: tech·node·
  started·measurement·host data·firmware sha256·vcpus·cpu signature·policy·verified, `-o json`은 `status.confidential` 그대로; 기밀이
  아니거나 아직 값이 없으면 오류). `node get`(계획의 `node show`) `confidential: SEV-SNP ready (slots 509) · TDX unsupported`(disabled 까닭,
  TDX ready에 QGS 없으면 "no quote service"). Terraform은 106-1에서 끝남.
- 시험: API `tests/confidential.rs` 9개(FakeStorage·볼륨 없음 — node1을 x86_64로 바꾸고 저장소에만 있는 plain·cvm2·죽는 cvm9, 가짜
  reconciler; 기능 `confidential-vm`은 시험이 노드에 직접 씀 — `FEATURES`에 이미 있으면 더하지 않음, 106-2 합친 뒤에도 같음): 기능 409
  (충돌보다 먼저), 충돌 400 목록·미리 확인·bios 하나·기밀 아니면 통과, `confidential_unavailable`(disabled 노드는 세지 않음·바꾸기
  409·끄기 통과), 실행 중 409, 강화+기밀 미리 확인 통과·강화 단독은 secure_boot·tpm, 배치 까닭 둘(`details.nodes`)·노드를 준 켜기
  거절, 라이브 이주·fleet 409·찬 옮기기는 ready 노드만(plain 409 `no_capacity` 까닭 `not_confidential_capable`), 비우기 block·restart(→
  cvm2, plain 건너뜀)·stop, HA 되살리기가 ready 노드(cvm2)에만. `tests/snapshots.rs` `confidential_vms_keep_no_memory_state`.
  단위: `scheduler`(ready·disabled·unsupported·값 없음 까닭, 자리 — 꺼진 VM·다른 기술은 세지 않음, 자기 빼기), `cold_only`,
  `balance::movable`, `schedule` 예약 디스크만(기밀·GPU), CLI(인자·본문·완료 줄·`vm get` 묶음·`attestation` 줄·`node get` 줄).
- 검증: `cargo build --workspace --tests --all-features`·fmt·clippy `-D warnings` 통과, `orbivisor-api --lib` 902 통과·1 실패
  (`inventory::tests::scale_counts_contents_search` 시간 문턱 — counts 68~70ms > 50ms, 다른 작업트리 빌드로 load 78, 이 단계가 건드리지
  않은 코드), 통합 confidential 9·snapshots 23·openapi 1·permissions 21·alerts 53·declarative 13·cluster 20·drain 20·ha 73·migrate 17·
  gpu_moves 8·hardened 5·host_trust 6·fleet_move 9·placement 16·dpm 14 통과, `orbivisorctl` 483 통과, `data_format` 통과(스키마 바뀌지
  않음 — 핸들러 설명만 → data-format 줄·terraform 시험 필요 없음).
- 106-2와 합칠 때: `FEATURES`에 `confidential-vm`이 들어가도 시험은 맞음(중복 넣지 않음). 시험은 node1(Mock)에 `status.confidential`을
  손으로 쓴다 — 106-2의 검사 루프·등록이 시험 Env의 노드 상태를 덮으면 비우기 시험(node1 ready)이 깨질 수 있으니 합친 뒤
  `--test confidential`을 다시 돌린다. Mock 드라이버·reconciler가 기밀 VM 켜기를 노드 능력으로 거절하게 되면 같은 시험이 영향받는다.
- 106-4(웹)가 쓸 것: 오류 코드 400 `confidential_conflicts`(`details.conflicts` — `machine`·`firmware`·`secure_boot`·`tpm`·`gpus`·
  `hugepages`·`max_memory_mib`·`max_vcpus`·`cpu`·`numa_memory`), 409 `confidential_unavailable`·`confidential_live_migration_unsupported`·
  `confidential_state_not_savable`·`vm_running`·`cluster_upgrading`, `no_node`/`no_capacity` 까닭 글에 `(not_confidential_capable)`·
  `(confidential_slots_full)`, 비우기 실패 문구 "N confidential VM(s) block the drain: …"와 비우기 미리 보기 `Blocked` 코드
  `confidential_live_migration_unsupported`(값 없음), 균형 `movable` 까닭 "confidential VM". 새 라우트 없음.

### 106-4 (2026-12-15)
- `pnpm gen:api`(스키마 `CvmTech`·`CvmState`·`CvmSupport`·`NodeConfidential`·`VmConfidentialStatus`, `VmSpec`·`VmStatus`·
  `NodeStatus`의 `confidential`, 핸들러 설명). 새 라우트 없음 → 감사 문구 그대로.
- 공용 `web/src/vms/confidential.ts`: `CONFIDENTIAL_VM`, `techLabel`, `techSupport`, `readyTechs(nodes)`(위트니스 아닌 `ready` 노드 —
  서버 409 `confidential_unavailable`과 같은 셈), `isConfidential(vm)`(스펙이나 `status.confidential` — 서버 `cold_only`),
  `confidentialConflicts(values, gpus)`(서버 `details.conflicts`와 같은 이름·차례, 자동 머신 `""`은 세지 않음),
  `confidentialFields(values, tech)`(q35·UEFI·`host` 모델·플래그 없음·Secure Boot·TPM·상한·hugepages·NUMA 메모리 끔 — vNUMA 모양·
  전용 vCPU는 둠), `shortHex`. 폼 값 `confidential: CvmTech | ""`(`toSpec`은 비면 보내지 않음), 빌더 `DRAWN_KEYS`·CLI
  `--confidential <tech>`, 고치기 구획 `security`.
- **보안 카드(`SecuritySection` — VM 만들기 고급 서랍과 VM 고치기가 같은 카드)**에 "기밀 VM" 고르기(끔·SEV-SNP·TDX): 모든 노드가
  `confidential-vm`을 알거나 이미 기밀일 때만 보임, `ready` 노드 없는 기술은 "— no ready node"로 막힘(하나도 없으면 한 줄 까닭),
  실행 중이면 잠금 "Stop the VM to change this.", GPU VM(고치기)은 "Remove the GPUs first". 고르면 `confidentialFields`로 맞추고
  "Changed for the confidential VM: TPM, vCPU hotplug limit." 한 줄, 라이브 이주 없음·디스크 암호화 권장 한 줄. 기밀이면 TPM·
  Secure Boot 스위치, 펌웨어·머신·최대 vCPU·최대 메모리·CPU 모델·CPU 플래그·hugepages·NUMA 메모리 묶기를 잠그고 풍선에 까닭
  (`NumaSection`에 `confidential` 칸). 끄면 풀리고, 강화 VM이면 TPM·Secure Boot를 다시 켬. 강화 스위치(빌더 머리·고치기)는
  `hardenedFields(values)` — 기밀이면 TPM·Secure Boot를 채우지 않음. 새 VM 기본 CPU 모델 `cluster` 고르기 효과는 기밀이면 건너뜀.
- 빌더: 고급 서랍이 기밀을 처음 고를 때 되돌리기에 쌓고 GPU 청구를 비우며 암호화 칸을 켬(`encryptionReady` + 키 공급자가 있을 때);
  그림의 GPU 칸은 기밀이면 숨김, 보안 칸에 "Confidential SEV-SNP". 서버 미리 확인 문제 `confidential_conflicts`·
  `confidential_unavailable`은 번역 + 서버 설명.
- VM 칩 "Confidential (SEV-SNP)"/"기밀(SEV-SNP)"(목록·머리). VM 개요 "기밀 VM" 카드(`vms/detail/ConfidentialCard.tsx` — 기술,
  "계산값 — 실기 검증 전" 배지, 켠 노드·시각, measurement·HOST_DATA(TDX는 MRCONFIGID)·펌웨어 SHA-256 앞뒤 8자 + 복사, vCPU·정책,
  QEMU 확인(TDX는 "호스트에서 확인할 수단 없음"), 빈 measurement는 "셈하지 못함", 꺼짐은 "켜면 계산됩니다", ⓘ 도움말
  `helpInfo.vms.confidential` — 게스트에서 확인하는 법).
- 옮기기: `availability(vm, "migrate")`가 기밀 VM에 `vms.reason.confidential`(대화상자·지도 끌기·메뉴가 같은 길) → 다른 클러스터로
  옮길 수 있으면 대화상자가 그쪽으로 열리고 fleet 서랍은 라이브를 막고 "A confidential VM cannot move live." 스냅샷 카드 메모리
  까닭 `memoryConfidential`, 예약 스냅샷 칸은 기밀이면 "디스크만" 안내.
- 노드 개요 "기밀 컴퓨팅" 카드(`nodes/NodeConfidentialCard.tsx`, `status.confidential`이 있을 때 — 하드웨어 줄 아래 옆 칸): 기술마다
  상태 칩·자리·펌웨어 경로와 해시·disabled 까닭·TDX ready에 QGS 없으면 경고.
- 오류(`errors.ts`): `confidential_conflicts`는 `details.conflicts`를 칸 이름(`vmForm.confidentialField.*`)으로, `no_node`·`no_capacity`
  까닭의 `(not_confidential_capable)`·`(confidential_slots_full)`에 할 일 덧붙임, 새 코드 넷 두 언어. 비우기 미리 보기 `Blocked`
  코드 `confidential_live_migration_unsupported`의 문구(`assistant.drainBlocked` — 시험이 서버 코드에서 모음). 보안 점검 문구
  `cvm-support`·`cvm-firmware-same`·`vm-confidential`과 `vm-confidential`의 "VM 보안 고치기" 링크. GPU 화면 정책 제목을 "라이브로
  옮길 수 없을 때"(설명에 기밀 VM).
- 시험(vitest): `vms/confidential.test.ts` 5, `vmBuilder/Confidential.test.tsx` 5(기능 없으면 숨김·ready 기술만·켜면 맞춤과 잠금·
  암호화 켬·본문·끄면 풀림·강화와 함께), `vms/form/SecuritySection.test.tsx` 3(실행 중 잠금·GPU·강화가 기밀을 끄면 TPM·SB),
  `vms/detail/ConfidentialCard.test.tsx` 3, `nodes/NodeConfidentialCard.test.tsx` 2, `backups/create/SnapshotCard.test.ts` 1,
  옮기기(fleet 서랍 1·`actions` 1), 요청·CLI 1, i18n 오류 1, 보안 점검 1. e2e는 바꾸지 않음(기존 흐름이 그대로 — 기밀 고르기는
  기능이 있는 노드에서만 보이고 GPU 정책 콤보 이름 "Cluster default"는 그대로).
- 검증: `pnpm test` 354파일 4193 통과, `pnpm lint`·`pnpm typecheck`·`pnpm build` 통과.
- 안내서: `docs/guide/security.md` "기밀 VM(SEV-SNP·TDX)" 절(막는 것·막지 않는 것, SEV-SNP와 TDX, 노드 준비 표 — BIOS·커널·QEMU·
  펌웨어·QGS, 제약 표와 까닭, 배치·이동·HA·스냅샷, 증명 재료와 `host_data`·`mrconfigid`의 뜻·게스트에서 확인하는 법, 점검·CLI,
  실기 검증 전 상태), 점검 표 세 줄·CLI·API 표·웹 목록; `docs/guide/ha.md` 다시 켜기 한 줄, `docs/index.md` 설계·계획 줄과 요약,
  `2026-12-04-remaining-work.md` 로드맵 6번 줄.
- **설계와 다름**: ① 노드의 기밀 컴퓨팅은 하드웨어 줄 안의 한 줄이 아니라 그 아래 따로 둔 작은 카드(값이 기술마다 여러 줄). ② "검증하는
  법" 안내서 링크는 웹에 문서 링크가 없어(앱 안 도움말 패널이 길) ⓘ 도움말과 안내서 경로 글로. ③ 옮기기 대화상자는 "라이브 선택"이
  따로 없어(이 클러스터로는 라이브만) 이 클러스터 옮기기 자체를 까닭과 함께 막고 다른 클러스터 쪽은 꺼서 옮기기만.
- 실험실에서 볼 것(웹): aarch64 노드라 `confidential` 없음 → VM 만들기 고급 서랍·VM 고치기 보안 카드에 "기밀 VM" 고르기가 보이되
  (기능 `confidential-vm`은 알림) 두 기술 모두 "— no ready node"로 막히고 "No node can run confidential VMs yet" 한 줄, 노드 개요에
  "기밀 컴퓨팅" 카드 없음, 보안 점검 노드 `cvm-support`·클러스터 `cvm-firmware-same`·VM `vm-confidential`이 unknown(회색) 칩과 새
  제목, GPU 화면 정책 제목. CLI로 만든 409 `confidential_unavailable`·400 `confidential_conflicts`가 웹 토스트에서 번역되는지는 API로
  만든 기밀 VM이 없으니 볼 수 없음(시험이 대신).

### 합침·실험실 (2026-12-15)
- 106-2·106-3을 `plan106-cvm`에 합침(충돌은 이 파일뿐) → 워크스페이스 빌드·clippy·fmt·시험 모두 통과(106-3에서 부하로 실패한
  `inventory::tests::scale_counts_contents_search`도 통과) → 106-4 합침 → main 30aa115e.
- 실험실(svc01·svc02, Rocky 10 aarch64 TCG, 30aa115e): 두 노드 `confidential-vm` 기능을 알리고 `status.confidential`은 없음(aarch64).
  `confidential: sev-snp`(q35·uefi·host) 만들기 → 409 `confidential_unavailable`("no node can run SEV-SNP VMs…"), `tdx` + virt·bios →
  400 `confidential_conflicts` `details.conflicts ["machine","firmware"]`. 보안 기준 점검에 `cvm-support`(노드 둘)·`vm-confidential`
  (VM 둘)·`cvm-firmware-same`(클러스터) 나옴. 기존 VM(test-vm·san-vm)은 업그레이드 뒤 그대로 running.
- main CI(30aa115e) 실패: `vmware_cutover` 시험 둘이 디버그 빌드 2 MiB 시험 스레드 스택을 넘음(`tasks::perform` poll 프레임 약
  1,047 KB, 필요 약 2.2 MB — Mac에서도 재현). 남은 상자 없는 팔을 `Box::pin`(1da0c017, 필요 1.9 MB 안쪽). linux-kvm의 HA·NUMA
  시간 초과는 106과 무관한 흔들림(재실행·다음 실행에서 통과). 1da0c017 main CI 통과.
