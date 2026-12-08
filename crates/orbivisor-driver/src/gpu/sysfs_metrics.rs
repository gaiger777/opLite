//! AMD·Intel GPU 지표(계획 94-6, 설계 §10.1): 값싼 sysfs 파일만 읽는다(`amd-smi`·i915 PMU는 쓰지 않음).
//!
//! - AMD(amdgpu): `gpu_busy_percent`(%), `mem_info_vram_{used,total}`(바이트), hwmon `temp1_input`(m°C)·`power1_average`(µW).
//! - Intel(i915): hwmon 온도·전력(있으면), `drm/card*/gt_act_freq_mhz`(지금 클럭). 사용률은 PMU라 읽지 않는다(없음).
//! - NPU(계획 95): 장치 아래 hwmon의 온도·전력만(Gaudi `habanalabs`·Tenstorrent `tt-kmd`는 hwmon을 등록함). 사용률·메모리는
//!   제조사 CLI(`hl-smi`·`furiosa-smi`·`rbln-smi`·`npu-smi`)에만 있어 읽지 않는다.
//!
//! 장치 디렉터리는 `{root}/sys/bus/pci/devices/<주소>`이고 시험은 가짜 트리를 쓴다.

use std::path::{Path, PathBuf};

use super::nvidia::NvmlSample;

fn read_u64(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// 이름 순으로 첫 하위 디렉터리 가운데 `file`이 있는 것의 그 파일
fn first_with(dir: &Path, file: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs.into_iter().map(|d| d.join(file)).find(|p| p.exists())
}

/// 장치 `address`의 sysfs 지표. 읽은 값이 하나도 없으면 `None`이다.
pub fn read(root: &Path, address: &str) -> Option<NvmlSample> {
    let dev = root.join("sys/bus/pci/devices").join(address);
    let hwmon = dev.join("hwmon");
    let s = NvmlSample {
        util_percent: read_u64(&dev.join("gpu_busy_percent")).map(|v| v as f64),
        fb_used_mib: read_u64(&dev.join("mem_info_vram_used")).map(|b| b >> 20),
        fb_total_mib: read_u64(&dev.join("mem_info_vram_total")).map(|b| b >> 20),
        temp_c: first_with(&hwmon, "temp1_input")
            .and_then(|p| read_u64(&p))
            .map(|m| m as f64 / 1000.0),
        power_w: first_with(&hwmon, "power1_average")
            .and_then(|p| read_u64(&p))
            .map(|uw| uw as f64 / 1_000_000.0),
        sm_clock_mhz: first_with(&dev.join("drm"), "gt_act_freq_mhz")
            .and_then(|p| read_u64(&p))
            .map(|v| v as f64),
        ..NvmlSample::default()
    };
    (s != NvmlSample::default()).then_some(s)
}
