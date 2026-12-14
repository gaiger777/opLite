//! 기밀 VM(계획 106 — AMD SEV-SNP·Intel TDX): 기술, 노드 능력([`NodeConfidential`]), 드라이버에 넘기는 값([`RuntimeCvm`]),
//! VM 상태의 증명 재료([`VmConfidentialStatus`])와 VM을 가리키는 값(SNP `host_data`·TDX `mrconfigid`)을 셈하는 순수 함수.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::digest::{SHA256, SHA384, digest};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 기밀 VM 기술(설계 §2). JSON은 `sev-snp`·`tdx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CvmTech {
    /// AMD SEV-SNP
    SevSnp,
    /// Intel TDX
    Tdx,
}

impl CvmTech {
    /// 모든 기술(차례 고정)
    pub const ALL: [CvmTech; 2] = [CvmTech::SevSnp, CvmTech::Tdx];

    /// JSON·CLI 이름(`sev-snp`·`tdx`)
    pub fn as_str(self) -> &'static str {
        match self {
            CvmTech::SevSnp => "sev-snp",
            CvmTech::Tdx => "tdx",
        }
    }

    /// 사람이 읽는 이름(`SEV-SNP`·`TDX`) — 오류·점검 문구에 쓴다.
    pub fn label(self) -> &'static str {
        match self {
            CvmTech::SevSnp => "SEV-SNP",
            CvmTech::Tdx => "TDX",
        }
    }
}

/// 노드가 한 기술을 할 수 있는지(설계 §3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CvmState {
    /// CPU·KVM·장치·QEMU·펌웨어가 모두 갖춰졌다.
    Ready,
    /// CPU는 되지만 하나가 빠졌다(`reason`).
    Disabled,
    /// CPU가 이 기술을 모른다.
    Unsupported,
}

/// 노드의 한 기술 능력(설계 §3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CvmSupport {
    pub state: CvmState,
    /// `disabled`의 까닭(빠진 것 가운데 차례대로 처음 것)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
    /// 동시에 켤 수 있는 VM 수(misc cgroup `misc.capacity`). 모르면 없다(제한 없음으로 본다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub slots: Option<u32>,
    /// 쓸 펌웨어 경로(`-bios`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub firmware: Option<String>,
    /// 그 펌웨어 파일의 SHA-256(16진 소문자) — 측정값이 노드마다 같을지 보는 데 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub firmware_sha256: Option<String>,
    /// TDX만: 호스트 quote 생성 서비스(QGS) 소켓이 설정됐다(설계 §5.3). 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub qgs: bool,
}

/// 노드의 기밀 컴퓨팅 능력(`NodeStatus.confidential`, 설계 §3). x86_64 Linux KVM 노드만 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeConfidential {
    pub sev_snp: CvmSupport,
    pub tdx: CvmSupport,
}

impl NodeConfidential {
    /// 한 기술의 능력
    pub fn get(&self, tech: CvmTech) -> &CvmSupport {
        match tech {
            CvmTech::SevSnp => &self.sev_snp,
            CvmTech::Tdx => &self.tdx,
        }
    }

    /// 그 기술이 `ready`인지
    pub fn ready(&self, tech: CvmTech) -> bool {
        self.get(tech).state == CvmState::Ready
    }
}

/// 드라이버에 넘기는 기밀 VM 값(`VmRuntimeSpec.confidential`, 설계 §4). 노드 쪽 값(펌웨어·cbitpos)은 `HostProfile`에서 온다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCvm {
    pub tech: CvmTech,
    /// VM을 가리키는 값의 base64: SNP는 [`host_data`](32바이트, `sev-snp-guest,host-data=`), TDX는 [`mrconfigid`](48바이트,
    /// `tdx-guest,mrconfigid=`)
    pub host_data: String,
}

impl RuntimeCvm {
    /// VM id로 셈한 값
    pub fn new(tech: CvmTech, vm_id: Uuid) -> Self {
        RuntimeCvm {
            tech,
            host_data: binding_base64(tech, vm_id),
        }
    }
}

/// 켠 기밀 VM의 증명 재료(`VmStatus.confidential`, 설계 §5.2). VM을 켠 노드가 셈하고 reconciler가 바뀔 때만 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmConfidentialStatus {
    pub tech: CvmTech,
    /// 켠 노드
    pub node: Uuid,
    /// 켠 시각(유닉스 ms)
    pub started_at: u64,
    /// 예상 launch measurement(SNP launch digest·TDX MRTD, 48바이트 hex). 셈하지 못했으면 빈 문자열.
    pub measurement: String,
    /// VM을 가리키는 값의 hex(SNP `host_data`·TDX `mrconfigid`)
    pub host_data: String,
    /// 켤 때 쓴 펌웨어의 SHA-256(hex)
    pub firmware_sha256: String,
    /// 켤 때 vCPU 수(SNP measurement는 vCPU마다 VMSA를 잰다)
    pub vcpus: u32,
    /// SNP만: 측정에 쓴 CPUID(1).EAX(hex)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub cpu_sig: Option<String>,
    /// SNP만: 게스트 정책(hex, `0x30000`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub policy: Option<String>,
    /// SNP: QMP `query-sev`가 `sev-snp`·`running`이었는지. TDX는 확인 수단이 없어 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub verified: Option<bool>,
}

/// `host_data`·`mrconfigid`의 앞에 붙이는 이름(판이 바뀌면 값을 바꾼다)
pub const CVM_DOMAIN: &[u8] = b"orbivisor/cvm/v1";

/// SNP `host_data`: `SHA-256("orbivisor/cvm/v1" ‖ vm_id 16바이트)`(설계 §4)
pub fn host_data(vm_id: Uuid) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(digest(&SHA256, &input(vm_id)).as_ref());
    out
}

/// TDX `mrconfigid`: `SHA-384("orbivisor/cvm/v1" ‖ vm_id 16바이트)`(설계 §4)
pub fn mrconfigid(vm_id: Uuid) -> [u8; 48] {
    let mut out = [0u8; 48];
    out.copy_from_slice(digest(&SHA384, &input(vm_id)).as_ref());
    out
}

fn input(vm_id: Uuid) -> Vec<u8> {
    [CVM_DOMAIN, vm_id.as_bytes()].concat()
}

/// 기술에 맞는 VM 값(SNP [`host_data`]·TDX [`mrconfigid`])
pub fn binding(tech: CvmTech, vm_id: Uuid) -> Vec<u8> {
    match tech {
        CvmTech::SevSnp => host_data(vm_id).to_vec(),
        CvmTech::Tdx => mrconfigid(vm_id).to_vec(),
    }
}

/// [`binding`]의 base64(QEMU 인자 꼴)
pub fn binding_base64(tech: CvmTech, vm_id: Uuid) -> String {
    STANDARD.encode(binding(tech, vm_id))
}

/// [`binding`]의 hex(보고서·`VmConfidentialStatus.host_data` 꼴)
pub fn binding_hex(tech: CvmTech, vm_id: Uuid) -> String {
    crate::attest::hex(&binding(tech, vm_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> Uuid {
        "00112233-4455-6677-8899-aabbccddeeff".parse().unwrap()
    }

    /// 고정 벡터: 기댓값은 Python `hashlib`로 뽑았다(`sha256(b"orbivisor/cvm/v1" + uuid.UUID(..).bytes)`).
    #[test]
    fn host_data_and_mrconfigid_match_fixed_vectors() {
        assert_eq!(
            crate::attest::hex(&host_data(id())),
            "b6c015c8fbb2bffff70f9a275f932223b4f1ac8eb6ae847de515b4528b8a31db"
        );
        assert_eq!(
            crate::attest::hex(&mrconfigid(id())),
            "05d775a269af5e37a4adab32d2e899028b22179ef0bec7836f5357d2dea2592053c5ec4c291a6916ce764b9c837e0fbd"
        );
        let other: Uuid = "6f9619ff-8b86-d011-b42d-00c04fc964ff".parse().unwrap();
        assert_eq!(
            binding_hex(CvmTech::SevSnp, other),
            "5bb0b42ffda6e68fe3eaf555f6699734f7a0cad287283e0b16858798b55ab368"
        );
        assert_eq!(
            binding_hex(CvmTech::Tdx, other),
            "5a2bf9a3da6ba23a1181619a58b10ac1106550cb42702991f88145fd37f6451f1b40da122e51a905f019148549db2a55"
        );
    }

    #[test]
    fn binding_encodings() {
        assert_eq!(
            binding_base64(CvmTech::SevSnp, id()),
            "tsAVyPuyv//3D5onX5MiI7TxrI62roR95RW0UouKMds="
        );
        assert_eq!(
            binding_base64(CvmTech::Tdx, id()),
            "Bdd1ommvXjekrasy0uiZAosiF57wvseDb1NX0t6iWSBTxexMKRppFs52S5yDfg+9"
        );
        assert_eq!(binding(CvmTech::SevSnp, id()).len(), 32);
        assert_eq!(binding(CvmTech::Tdx, id()).len(), 48);
        assert_eq!(
            RuntimeCvm::new(CvmTech::Tdx, id()),
            RuntimeCvm {
                tech: CvmTech::Tdx,
                host_data: binding_base64(CvmTech::Tdx, id()),
            }
        );
    }

    #[test]
    fn tech_names() {
        assert_eq!(serde_json::to_value(CvmTech::SevSnp).unwrap(), "sev-snp");
        assert_eq!(serde_json::to_value(CvmTech::Tdx).unwrap(), "tdx");
        for t in CvmTech::ALL {
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        assert!(serde_json::from_value::<CvmTech>("sev".into()).is_err());
        assert_eq!(CvmTech::SevSnp.label(), "SEV-SNP");
    }

    /// 빈 칸은 쓰지 않는다(옛 노드·웹이 보는 꼴).
    #[test]
    fn node_support_serializes_compactly() {
        let ready = CvmSupport {
            state: CvmState::Ready,
            reason: None,
            slots: Some(509),
            firmware: Some("/usr/share/edk2/ovmf/OVMF.amdsev.fd".into()),
            firmware_sha256: Some("ab".into()),
            qgs: false,
        };
        let off = CvmSupport {
            state: CvmState::Unsupported,
            reason: None,
            slots: None,
            firmware: None,
            firmware_sha256: None,
            qgs: false,
        };
        let node = NodeConfidential {
            sev_snp: ready,
            tdx: off,
        };
        let json = serde_json::to_value(&node).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "sev_snp": {
                    "state": "ready", "slots": 509,
                    "firmware": "/usr/share/edk2/ovmf/OVMF.amdsev.fd", "firmware_sha256": "ab"
                },
                "tdx": { "state": "unsupported" }
            })
        );
        assert_eq!(
            serde_json::from_value::<NodeConfidential>(json).unwrap(),
            node
        );
        assert!(node.ready(CvmTech::SevSnp));
        assert!(!node.ready(CvmTech::Tdx));
        assert_eq!(node.get(CvmTech::Tdx).state, CvmState::Unsupported);
    }
}
