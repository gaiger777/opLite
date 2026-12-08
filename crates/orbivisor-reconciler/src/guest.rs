//! 게스트 정보 캐시로 보내기(계획 59 §8). 작업자가 도는 VM의 게스트 에이전트에서 모은 정보를 opld의 노드 메모리
//! 캐시(`GuestInfoStore`)에 둔다. Raft에는 쓰지 않는다. 계획 94-6: 통째 넘긴 GPU의 게스트 지표(`nvidia-smi`)도 같은 곳에 둔다.

use std::time::Duration;

use orbivisor_types::gpu::GpuAssignment;
use orbivisor_types::guest::GuestInfo;
use orbivisor_types::metrics::{GpuMetricSource, VmGpuSample};
use uuid::Uuid;

/// 작업자가 모은 게스트 정보를 받는 곳
pub trait GuestInfoSink: Send + Sync {
    /// 이 노드에서 도는 VM `vm`의 에이전트가 답한 정보. 같은 VM의 앞 정보를 바꾼다.
    fn put(&self, vm: Uuid, info: GuestInfo);
    /// VM이 꺼졌거나 이 노드를 떠났거나 새 QEMU로 다시 켰다: 그 정보를 지운다.
    fn remove(&self, vm: Uuid);
    /// 게스트 GPU 지표(계획 94-6 — VM 설정 `gpu_guest_metrics`, 30초마다). 기본은 버린다.
    fn put_gpus(&self, vm: Uuid, gpus: Vec<VmGpuSample>) {
        let _ = (vm, gpus);
    }
}

/// 게스트 GPU 지표를 읽는 간격(설계 §10.1)
pub const GPU_GUEST_INTERVAL: Duration = Duration::from_secs(30);
/// 게스트 `nvidia-smi`를 기다리는 시간(작업자 루프를 오래 잡지 않게)
pub const GPU_GUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// 게스트에서 돌릴 `nvidia-smi`(Windows는 `nvidia-smi.exe` — 둘 다 PATH에서 찾는다)
pub fn nvidia_smi(windows: bool) -> &'static str {
    if windows {
        "nvidia-smi.exe"
    } else {
        "nvidia-smi"
    }
}

/// `nvidia-smi` 인자: 사용률(gpu·메모리 %), 메모리 사용·전체(MiB), 머리 줄·단위 없이
pub fn nvidia_smi_args() -> Vec<String> {
    [
        "--query-gpu=utilization.gpu,utilization.memory,memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ]
    .map(String::from)
    .to_vec()
}

/// `nvidia-smi` 답(`45, 12, 2048, 81920` 줄마다 GPU 하나)을 VM GPU 표본으로. 게스트가 보는 GPU 차례(PCI 순)는 붙인 차례라서
/// 줄 `i`를 통째 넘긴 할당(`vgpu`·`mig` 없는 것) `i`번째의 주소에 붙인다. 할당보다 많은 줄은 버리고, `[N/A]` 같은 칸은 비운다.
pub fn parse_nvidia_smi(stdout: &str, assignments: &[GpuAssignment]) -> Vec<VmGpuSample> {
    let passthrough = assignments
        .iter()
        .filter(|a| a.vgpu.is_none() && a.mig.is_none());
    let lines = stdout.lines().map(str::trim).filter(|l| !l.is_empty());
    passthrough
        .zip(lines)
        .map(|(a, line)| {
            let cells: Vec<&str> = line.split(',').map(str::trim).collect();
            let num = |i: usize| -> Option<f64> {
                cells.get(i)?.parse::<f64>().ok().filter(|v| v.is_finite())
            };
            VmGpuSample {
                address: a.address.clone(),
                source: GpuMetricSource::Guest,
                util: num(0),
                mem_util: num(1),
                fb_used_mib: num(2).map(|v| v as u64),
                fb_total_mib: num(3).map(|v| v as u64),
                ..Default::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(address: &str) -> GpuAssignment {
        GpuAssignment {
            pool: "pt".into(),
            profile: None,
            node: Uuid::nil(),
            address: address.into(),
            vgpu: None,
            mig: None,
        }
    }

    /// 가짜 게스트 에이전트 답(두 GPU, 하나는 `[N/A]`)을 통째 넘긴 할당 차례로 붙인다. vGPU 할당은 건너뛴다.
    #[test]
    fn parses_nvidia_smi_lines_onto_the_passthrough_assignments() {
        let mut vgpu = pt("0000:81:00.0");
        vgpu.vgpu = Some(Default::default());
        let out = parse_nvidia_smi(
            "45, 12, 2048, 81920\r\n[N/A], 0, 10, 81920\n\n7, 7, 7, 7\n",
            &[vgpu, pt("0000:41:00.0"), pt("0000:42:00.0")],
        );
        assert_eq!(
            out,
            vec![
                VmGpuSample {
                    address: "0000:41:00.0".into(),
                    source: GpuMetricSource::Guest,
                    util: Some(45.0),
                    mem_util: Some(12.0),
                    fb_used_mib: Some(2048),
                    fb_total_mib: Some(81920),
                    ..Default::default()
                },
                VmGpuSample {
                    address: "0000:42:00.0".into(),
                    source: GpuMetricSource::Guest,
                    util: None,
                    mem_util: Some(0.0),
                    fb_used_mib: Some(10),
                    fb_total_mib: Some(81920),
                    ..Default::default()
                },
            ]
        );
        assert!(parse_nvidia_smi("garbage", &[]).is_empty());
        assert_eq!(nvidia_smi(true), "nvidia-smi.exe");
        assert_eq!(nvidia_smi_args()[1], "--format=csv,noheader,nounits");
    }
}
