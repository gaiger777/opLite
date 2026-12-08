//! NVIDIA 쪽: NVML 트레이트([`Nvml`] — 진짜 구현은 [`super::nvml`](기능 `gpu-nvml`), 여기는 [`NoNvml`]·[`FakeNvml`]), 드라이버 판·vGPU 형식 글 풀기,
//! MIG 배치 맞추기([`apply_mig_layout`], `nvidia-smi`를 [`CommandRunner`]로 돌려 시험은 가짜 실행기를 씀).
//!
//! 명령 규칙(NVIDIA MIG 안내서 "Getting Started with MIG", 2026-12-08 확인): 켜기 `nvidia-smi -i N -mig 1`(쓰는 중이거나 리셋이
//! 필요하면 `Warning: MIG mode is in pending enable state …`), 만들기 `nvidia-smi mig -i N -cgi a,b -C`, 지우기 CI 먼저 `-dci` 다음
//! GI `-dgi`.

use std::collections::BTreeMap;

use orbivisor_types::gpu::{GpuDevice, MigState};

use crate::ceph::{Cmd, CommandRunner};

/// NVML이 본 GPU 하나
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NvmlGpu {
    /// NVML 장치 번호(`nvidia-smi -i`)
    pub index: u32,
    /// PCI 주소(`0000:41:00.0`, 소문자)
    pub address: String,
    /// 모델 이름(`NVIDIA A100 80GB PCIe`)
    pub name: String,
    pub memory_mib: u64,
}

/// GPU 하나의 표본(94-6). 읽지 못한 값(드라이버·GPU가 모르는 것)은 없다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NvmlSample {
    pub util_percent: Option<f64>,
    pub mem_util_percent: Option<f64>,
    pub fb_used_mib: Option<u64>,
    pub fb_total_mib: Option<u64>,
    pub temp_c: Option<f64>,
    /// 최대 동작 온도(`NVML_TEMPERATURE_THRESHOLD_GPU_MAX`)
    pub max_temp_c: Option<f64>,
    pub power_w: Option<f64>,
    pub sm_clock_mhz: Option<f64>,
    /// ECC 정정·비정정 오류(volatile — 드라이버를 올린 뒤)
    pub ecc_corrected: Option<u64>,
    pub ecc_uncorrected: Option<u64>,
}

/// vGPU 인스턴스 하나의 표본(94-6)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VgpuSample {
    /// mdev UUID(소문자) 또는 VF 주소(mdev가 아니면 NVML 인스턴스 번호)
    pub instance: String,
    /// NVML이 아는 VM id(KVM은 QEMU `-uuid` — 소문자 UUID)
    pub vm: Option<String>,
    pub util_percent: Option<f64>,
    pub mem_util_percent: Option<f64>,
    pub enc_util_percent: Option<f64>,
    pub dec_util_percent: Option<f64>,
    pub fb_used_mib: Option<u64>,
}

/// Xid 사건 하나(94-6)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XidEvent {
    /// NVML 장치 번호
    pub index: u32,
    pub xid: u64,
}

/// NVML(`libnvidia-ml.so.1`). 오류는 글이다(노드 `gpus.error`에 그대로 보임).
pub trait Nvml: Send + Sync {
    /// NVML을 열었는지
    fn available(&self) -> bool;
    fn gpus(&self) -> Result<Vec<NvmlGpu>, String>;
    /// MIG를 할 수 있는 GPU면 그 상태, 아니면 None
    fn mig(&self, index: u32) -> Result<Option<MigState>, String>;
    fn sample(&self, index: u32) -> Result<NvmlSample, String>;
    fn vgpu_samples(&self, index: u32) -> Result<Vec<VgpuSample>, String>;
    /// `wait_ms`까지 기다려 Xid 사건을 받는다.
    fn xid_events(&self, wait_ms: u32) -> Result<Vec<XidEvent>, String>;
}

/// NVML이 없음(NVIDIA 드라이버 없는 노드, 기능 `gpu-nvml`을 끈 빌드)
#[derive(Debug, Clone, Copy, Default)]
pub struct NoNvml;

impl Nvml for NoNvml {
    fn available(&self) -> bool {
        false
    }
    fn gpus(&self) -> Result<Vec<NvmlGpu>, String> {
        Ok(Vec::new())
    }
    fn mig(&self, _index: u32) -> Result<Option<MigState>, String> {
        Ok(None)
    }
    fn sample(&self, _index: u32) -> Result<NvmlSample, String> {
        Err("NVML is not available".into())
    }
    fn vgpu_samples(&self, _index: u32) -> Result<Vec<VgpuSample>, String> {
        Ok(Vec::new())
    }
    fn xid_events(&self, _wait_ms: u32) -> Result<Vec<XidEvent>, String> {
        Ok(Vec::new())
    }
}

/// 시험의 NVML: 정해 둔 GPU·MIG 상태를 돌려준다.
#[derive(Debug, Clone, Default)]
pub struct FakeNvml {
    pub gpus: Vec<NvmlGpu>,
    /// 장치 번호 → MIG 상태
    pub mig: BTreeMap<u32, MigState>,
    pub samples: BTreeMap<u32, NvmlSample>,
    pub vgpus: BTreeMap<u32, Vec<VgpuSample>>,
    pub xids: Vec<XidEvent>,
    /// 있으면 `gpus`가 이 오류를 낸다.
    pub error: Option<String>,
    /// 있으면 `sample`이 이만큼 막힌다(2초 제한 시험 — 94-6).
    pub stall: Option<std::time::Duration>,
}

impl Nvml for FakeNvml {
    fn available(&self) -> bool {
        true
    }
    fn gpus(&self) -> Result<Vec<NvmlGpu>, String> {
        match &self.error {
            Some(e) => Err(e.clone()),
            None => Ok(self.gpus.clone()),
        }
    }
    fn mig(&self, index: u32) -> Result<Option<MigState>, String> {
        Ok(self.mig.get(&index).cloned())
    }
    fn sample(&self, index: u32) -> Result<NvmlSample, String> {
        if let Some(d) = self.stall {
            std::thread::sleep(d);
        }
        self.samples
            .get(&index)
            .cloned()
            .ok_or_else(|| format!("no GPU {index}"))
    }
    fn vgpu_samples(&self, index: u32) -> Result<Vec<VgpuSample>, String> {
        Ok(self.vgpus.get(&index).cloned().unwrap_or_default())
    }
    fn xid_events(&self, _wait_ms: u32) -> Result<Vec<XidEvent>, String> {
        Ok(self.xids.clone())
    }
}

/// `/proc/driver/nvidia/version`의 드라이버 판(`NVRM version: NVIDIA UNIX x86_64 Kernel Module  550.90.05  …` → `550.90.05`)
pub fn parse_driver_version(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.starts_with("NVRM version"))?;
    line.split_whitespace()
        .find(|w| {
            w.contains('.')
                && w.split('.')
                    .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_string)
}

/// vGPU 형식 이름의 앞말(`GRID `·`NVIDIA `)을 뗀다(`GRID T4-1B` → `T4-1B`).
pub fn type_name(raw: &str) -> String {
    let raw = raw.trim();
    raw.strip_prefix("GRID ")
        .or_else(|| raw.strip_prefix("NVIDIA "))
        .unwrap_or(raw)
        .to_string()
}

/// mdev `description`(`num_heads=4, frl_config=60, framebuffer=2048M, max_resolution=4096x2160, max_instance=4`)의
/// (framebuffer MiB, max_instance)
pub fn parse_mdev_description(text: &str) -> (u64, u32) {
    let mut fb = 0;
    let mut max = 0;
    for part in text.split(',') {
        let Some((k, v)) = part.trim().split_once('=') else {
            continue;
        };
        match k {
            "framebuffer" => fb = v.trim_end_matches('M').parse().unwrap_or(0),
            "max_instance" => max = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    (fb, max)
}

/// 벤더 VFIO `creatable_vgpu_types`(머리 줄 `ID : vGPU Name` 아래 `1155 : NVIDIA L40S-4Q`)의 (번호, 이름) 목록
pub fn parse_creatable(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let (id, name) = l.split_once(':')?;
            let id = id.trim();
            (!id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
                .then(|| (id.to_string(), type_name(name)))
        })
        .collect()
}

/// MIG-backed 형식 이름의 바탕 프로필(`A100-3-20C` → `3g.20gb`, `A100D-1-10C` → `1g.10gb`, 미디어 엔진 `H100-1-10CME` →
/// `1g.10gb+me`, `B300X-7-269C` → `7g.269gb` — NVIDIA vGPU 안내서의 `<보드>-<조각>-<GB>C[ME]`). 시분할 형식이면 None.
pub fn mig_profile_of(name: &str) -> Option<String> {
    let mut parts = name.rsplitn(3, '-');
    let last = parts.next()?;
    let (mem, me) = match last.strip_suffix("CME") {
        Some(mem) => (mem, "+me"),
        None => (last.strip_suffix('C')?, ""),
    };
    let slices = parts.next()?;
    parts.next()?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    (digits(mem) && digits(slices)).then(|| format!("{slices}g.{mem}gb{me}"))
}

/// 시분할 형식 이름의 framebuffer(`L40S-12Q` → 12288 MiB). 끝 글자 앞이 숫자(GB)가 아니면 0.
pub fn framebuffer_of(name: &str) -> u64 {
    let Some((_, tail)) = name.rsplit_once('-') else {
        return 0;
    };
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<u64>().map(|g| g * 1024).unwrap_or(0)
}

/// MIG 배치 맞추기의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigOutcome {
    /// 이미 같음
    Unchanged,
    /// 지우고 다시 만듦(또는 처음 만듦)
    Applied,
    /// MIG 모드를 켰으나 GPU 리셋이 필요함(`pending enable state`)
    ResetRequired,
    /// 배치가 다르나 쓰는 VM이 있어 바꾸지 않음
    LayoutPending,
}

/// `nvidia-smi` 프로그램 이름
pub const NVIDIA_SMI: &str = "nvidia-smi";

/// GPU `index`(장치 `device`의 NVML 번호)의 MIG 배치를 `layout`(프로필 목록)에 맞춘다(설계 §5.3). 쓰는 VM이 있으면 바꾸지 않고
/// `LayoutPending`이다. MIG가 꺼져 있으면 켜고, 리셋이 필요하면 거기서 멈춘다. 배치 비교는 프로필 여러 집합(차례 무시)이다.
/// 명령이 실패하면 그 글이 오류다.
pub async fn apply_mig_layout(
    runner: &dyn CommandRunner,
    index: u32,
    device: &GpuDevice,
    layout: &[String],
) -> Result<MigOutcome, String> {
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let want = sorted(layout.to_vec());
    let mig = device.mig.clone().unwrap_or_default();
    let have = sorted(mig.instances.iter().map(|i| i.profile.clone()).collect());
    if mig.enabled && !mig.reset_required && have == want {
        return Ok(MigOutcome::Unchanged);
    }
    if !device.in_use_by.is_empty() {
        return Ok(MigOutcome::LayoutPending);
    }
    let i = index.to_string();
    let run = |args: Vec<&str>| {
        let cmd = Cmd::new(NVIDIA_SMI, &args);
        async move {
            let out = runner.run(&cmd).await.map_err(|e| e.to_string())?;
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if out.success() {
                Ok(text)
            } else {
                Err(format!("{} failed: {}", cmd.line(), text.trim()))
            }
        }
    };
    if !mig.enabled || mig.reset_required {
        let text = run(vec!["-i", &i, "-mig", "1"]).await?;
        if text.contains("pending") {
            return Ok(MigOutcome::ResetRequired);
        }
    }
    if !have.is_empty() {
        run(vec!["mig", "-i", &i, "-dci"]).await?;
        run(vec!["mig", "-i", &i, "-dgi"]).await?;
    }
    if !want.is_empty() {
        let profiles = layout.join(",");
        run(vec!["mig", "-i", &i, "-cgi", &profiles, "-C"]).await?;
    }
    Ok(MigOutcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ceph::{CmdOutput, FakeRunner};
    use orbivisor_types::gpu::MigInstance;
    use uuid::Uuid;

    #[test]
    fn parses_driver_and_types() {
        assert_eq!(
            parse_driver_version(
                "NVRM version: NVIDIA UNIX x86_64 Kernel Module  550.90.05  Thu May 30 12:34:56 UTC 2024\nGCC version: 13.2\n"
            )
            .as_deref(),
            Some("550.90.05")
        );
        assert_eq!(parse_driver_version("garbage"), None);
        assert_eq!(type_name("GRID T4-1B\n"), "T4-1B");
        assert_eq!(type_name("NVIDIA L40S-4Q"), "L40S-4Q");
        assert_eq!(
            parse_mdev_description(
                "num_heads=4, frl_config=60, framebuffer=2048M, max_resolution=4096x2160, max_instance=4"
            ),
            (2048, 4)
        );
        assert_eq!(
            parse_creatable("ID    : vGPU Name\n1155  : NVIDIA L40S-4Q\n1157  : NVIDIA L40S-12Q\n"),
            vec![
                ("1155".to_string(), "L40S-4Q".to_string()),
                ("1157".to_string(), "L40S-12Q".to_string())
            ]
        );
        assert_eq!(mig_profile_of("A100-3-20C").as_deref(), Some("3g.20gb"));
        assert_eq!(mig_profile_of("A100D-1-10C").as_deref(), Some("1g.10gb"));
        assert_eq!(mig_profile_of("L40S-4Q"), None);
        assert_eq!(mig_profile_of("A100-40C"), None);
        // 계획 95: 모델마다의 MIG-backed 형식 이름(NVIDIA AI Enterprise vGPU 안내서의 보드 앞말)
        for (name, profile) in [
            ("A100-1-5CME", "1g.5gb+me"),
            ("A100X-3-20C", "3g.20gb"),
            ("A100DX-7-80C", "7g.80gb"),
            ("H100-1-10CME", "1g.10gb+me"),
            ("H100XM-1-10C", "1g.10gb"),
            ("H100L-7-94C", "7g.94gb"),
            ("H100XL-3-47C", "3g.47gb"),
            ("H200-1-18CME", "1g.18gb+me"),
            ("H200X-7-141C", "7g.141gb"),
            ("B200X-1-23C", "1g.23gb"),
            ("B300X-7-269C", "7g.269gb"),
            ("B300X-1-34CME", "1g.34gb+me"),
            ("DC-4-96C", "4g.96gb"),
        ] {
            assert_eq!(mig_profile_of(name).as_deref(), Some(profile), "{name}");
            assert!(orbivisor_types::gpu::is_mig_profile(profile));
        }
        assert_eq!(mig_profile_of("H100-80C"), None);
        assert_eq!(mig_profile_of("A100-1-5CMX"), None);
        assert_eq!(framebuffer_of("L40S-12Q"), 12288);
        assert_eq!(framebuffer_of("T4-1B"), 1024);
    }

    fn a100(mig: Option<MigState>) -> GpuDevice {
        GpuDevice {
            address: "0000:41:00.0".into(),
            mig,
            ..Default::default()
        }
    }

    fn layout(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    fn instances(p: &[&str]) -> Vec<MigInstance> {
        p.iter()
            .enumerate()
            .map(|(n, p)| MigInstance {
                gi: n as u32 + 1,
                profile: p.to_string(),
                placement: 0,
            })
            .collect()
    }

    #[tokio::test]
    async fn mig_layout_commands() {
        let want = layout(&["3g.40gb", "2g.20gb", "2g.20gb"]);

        // MIG 꺼짐 → 켜고 만든다.
        let r = FakeRunner::new();
        r.reply(
            "nvidia-smi -i 0 -mig 1",
            CmdOutput::ok("Enabled MIG Mode for GPU 00000000:41:00.0\nAll done.\n"),
        );
        let off = a100(Some(MigState::default()));
        assert_eq!(
            apply_mig_layout(&r, 0, &off, &want).await,
            Ok(MigOutcome::Applied)
        );
        assert_eq!(
            r.calls(),
            [
                "nvidia-smi -i 0 -mig 1",
                "nvidia-smi mig -i 0 -cgi 3g.40gb,2g.20gb,2g.20gb -C"
            ]
        );

        // 켰으나 리셋이 필요함 → 거기서 멈춘다.
        let r = FakeRunner::new();
        r.reply(
            "nvidia-smi -i 2 -mig 1",
            CmdOutput::ok("Warning: MIG mode is in pending enable state for GPU 00000000:41:00.0:In use by another client\nAll done.\n"),
        );
        assert_eq!(
            apply_mig_layout(&r, 2, &off, &want).await,
            Ok(MigOutcome::ResetRequired)
        );
        assert_eq!(r.calls(), ["nvidia-smi -i 2 -mig 1"]);

        // 배치가 다름 → CI·GI를 지우고 다시 만든다.
        let r = FakeRunner::new();
        let other = a100(Some(MigState {
            enabled: true,
            instances: instances(&["7g.80gb"]),
            ..Default::default()
        }));
        assert_eq!(
            apply_mig_layout(&r, 1, &other, &want).await,
            Ok(MigOutcome::Applied)
        );
        assert_eq!(
            r.calls(),
            [
                "nvidia-smi mig -i 1 -dci",
                "nvidia-smi mig -i 1 -dgi",
                "nvidia-smi mig -i 1 -cgi 3g.40gb,2g.20gb,2g.20gb -C"
            ]
        );

        // 같은 배치(차례만 다름) → 명령 없음.
        let r = FakeRunner::new();
        let same = a100(Some(MigState {
            enabled: true,
            instances: instances(&["2g.20gb", "3g.40gb", "2g.20gb"]),
            ..Default::default()
        }));
        assert_eq!(
            apply_mig_layout(&r, 1, &same, &want).await,
            Ok(MigOutcome::Unchanged)
        );
        assert!(r.calls().is_empty());

        // VM이 씀 → 바꾸지 않고 layout_pending.
        let r = FakeRunner::new();
        let mut busy = other.clone();
        busy.in_use_by = vec![Uuid::from_u128(9)];
        assert_eq!(
            apply_mig_layout(&r, 1, &busy, &want).await,
            Ok(MigOutcome::LayoutPending)
        );
        assert!(r.calls().is_empty());

        // 명령 실패는 오류 글이다.
        let r = FakeRunner::new();
        r.reply(
            "nvidia-smi mig -i 1 -dci",
            CmdOutput::fail(6, "Unable to destroy compute instance"),
        );
        let err = apply_mig_layout(&r, 1, &other, &want).await.unwrap_err();
        assert_eq!(
            err,
            "nvidia-smi mig -i 1 -dci failed: Unable to destroy compute instance"
        );
    }
}
