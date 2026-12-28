//! 이 노드가 강한 격리 컨테이너(계획 176)를 켤 수 있는지(`NodeContainers.isolation`).

use std::sync::Arc;

use orbivisor_qemu::Accel;
use orbivisor_types::container::NodeIsolation;

use crate::file_restore::{CheckedImage, FileRestoreState};

pub(crate) const NO_VIRTUALIZATION: &str = "this node has no hardware virtualization (KVM)";

/// 살피는 데 드는 것. 이미지 검사는 파일 복원의 것을 함께 쓴다(manifest가 바뀔 때만 해시를 다시 센다).
#[derive(Debug, Clone)]
pub struct IsolationEnv {
    pub accel: Accel,
    pub image: Arc<FileRestoreState>,
    /// 하드웨어 가상화 없이도 켜는 시험용 노드(`[containers] allow_emulated_isolation`)
    pub allow_emulated: bool,
}

impl IsolationEnv {
    pub(super) async fn probe(&self) -> NodeIsolation {
        self.image.refresh_image().await;
        let image = self.image.image().ok_or_else(|| {
            let error = self.image.image_error();
            error.unwrap_or_else(|| "the helper image is not checked yet".into())
        });
        probe(self.accel, image.as_ref(), self.allow_emulated)
    }
}

fn probe(
    accel: Accel,
    image: Result<&CheckedImage, &String>,
    allow_emulated: bool,
) -> NodeIsolation {
    let emulated = accel == Accel::Tcg;
    let reason = match image {
        _ if emulated && !allow_emulated => Some(NO_VIRTUALIZATION.into()),
        Err(e) => Some(e.clone()),
        Ok(i) if !i.boxed => Some(
            "the helper image cannot start containers; install the image of this version".into(),
        ),
        Ok(_) => None,
    };
    NodeIsolation {
        ready: reason.is_none(),
        emulated: emulated && reason.is_none(),
        image: image.ok().map(|i| i.image_version.clone()),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::vm::Arch;

    use super::*;

    #[test]
    fn a_node_needs_virtualization_and_a_checked_image() {
        let image = |boxed| CheckedImage {
            boxed,
            proxy: None,
            arch: Arch::X86_64,
            kernel: "/img/vmlinuz".into(),
            initrd: "/img/initrd.img".into(),
            image_version: "orbivisor 0.1.0 lock-1".into(),
            kernel_release: "6.12".into(),
        };
        let bad = "vmlinuz does not match its hash in the manifest".to_string();
        let cases = [
            (Accel::Kvm, Ok(image(true)), false, None),
            (Accel::Tcg, Ok(image(true)), true, None),
            (
                Accel::Tcg,
                Ok(image(true)),
                false,
                Some("no hardware virtualization"),
            ),
            (
                Accel::Kvm,
                Ok(image(false)),
                false,
                Some("cannot start containers"),
            ),
            (
                Accel::Kvm,
                Err(bad.clone()),
                true,
                Some("does not match its hash"),
            ),
        ];
        for (accel, image, allow, want) in cases {
            let got = probe(accel, image.as_ref(), allow);
            assert_eq!(got.ready, want.is_none(), "{got:?}");
            assert_eq!(got.emulated, got.ready && accel == Accel::Tcg);
            assert_eq!(got.image.is_some(), image.is_ok());
            match want {
                Some(want) => assert!(got.reason.unwrap().contains(want)),
                None => assert_eq!(got.reason, None),
            }
        }
    }
}
