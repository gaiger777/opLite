//! 진짜 NVML(계획 94-6, 기능 `gpu-nvml`): `libnvidia-ml.so.1`을 실행 때 dlopen한다(`nvml-wrapper` — 빌드에 NVIDIA가 필요
//! 없고, 라이브러리가 없으면 [`open`]이 `None`). 호출 시간 제한은 [`super::timed::TimedNvml`]이 둘레에서 건다.
//!
//! - GPU 표본: 사용률(gpu·mem), 프레임버퍼, 온도·최대 동작 온도, 전력(mW → W), SM 클럭, ECC volatile 정정·비정정. 읽지 못한
//!   칸(`NotSupported` 등)은 비운다.
//! - vGPU: `nvmlDeviceGetActiveVgpus` 번호마다 mdev UUID·VM id(KVM은 QEMU `-uuid` = VM id)·FB 사용, 사용률은
//!   `nvmlDeviceGetVgpuUtilization`(래퍼에 없어 같은 라이브러리 핸들로 부름 — 인스턴스마다 가장 늦은 표본).
//! - MIG: 모드(지금·다음)와 MIG 장치마다 GI 번호·이름 끝의 프로필(`… MIG 3g.20gb`). 자리(placement)는 읽지 않는다(0).
//! - Xid: 처음 부를 때 모든 GPU를 `CRITICAL_XID_ERROR` 이벤트 집합에 넣고, 부를 때마다 `wait_ms`까지 기다려 받는다.

use std::collections::HashMap;
use std::ffi::OsStr;
#[cfg(target_os = "linux")]
use std::sync::Mutex;

use nvml_wrapper::Device;
#[cfg(target_os = "linux")]
use nvml_wrapper::EventSet;
use nvml_wrapper::Nvml as Lib;
#[cfg(target_os = "linux")]
use nvml_wrapper::bitmasks::event::EventTypes;
use nvml_wrapper::enum_wrappers::device::{
    Clock, EccCounter, MemoryError, TemperatureSensor, TemperatureThreshold,
};
#[cfg(target_os = "linux")]
use nvml_wrapper::enums::event::XidError;
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::vgpu::VgpuInstance;
use nvml_wrapper_sys::bindings::{
    nvmlValue_t, nvmlValueType_t, nvmlVgpuInstance_t, nvmlVgpuInstanceUtilizationSample_t,
};
use orbivisor_types::gpu::{MigInstance, MigState};

use super::nvidia::{Nvml, NvmlGpu, NvmlSample, VgpuSample, XidEvent};

/// 여는 라이브러리 이름(드라이버 꾸러미가 까는 것)
pub const LIB: &str = "libnvidia-ml.so.1";

/// 열린 NVML. 핸들은 프로세스 끝까지 둔다(이벤트 집합이 빌려 씀).
pub struct RealNvml {
    lib: &'static Lib,
    /// Xid 이벤트 집합(처음 `xid_events`에서 만든다). 만들지 못하면 오류 글을 둔다.
    #[cfg(target_os = "linux")]
    events: Mutex<Option<Result<EventSet<'static>, String>>>,
}

/// NVML을 연다. 라이브러리가 없거나 초기화가 실패하면(NVIDIA 드라이버 없음) `None`이다.
pub fn open() -> Option<RealNvml> {
    match Lib::builder().lib_path(OsStr::new(LIB)).init() {
        Ok(lib) => Some(RealNvml {
            lib: Box::leak(Box::new(lib)),
            #[cfg(target_os = "linux")]
            events: Mutex::new(None),
        }),
        Err(e) => {
            tracing::debug!(error = %e, "NVML is not available");
            None
        }
    }
}

fn text(e: NvmlError) -> String {
    format!("NVML: {e}")
}

/// NVML 버스 id(`00000000:41:00.0`)를 sysfs 주소(`0000:41:00.0`, 소문자)로
pub fn pci_address(bus_id: &str) -> String {
    let lower = bus_id.trim().to_ascii_lowercase();
    match lower.split_once(':') {
        Some((domain, rest)) if domain.len() > 4 => {
            format!("{}:{rest}", &domain[domain.len() - 4..])
        }
        _ => lower,
    }
}

/// MIG 장치 이름의 프로필(`NVIDIA A100-SXM4-40GB MIG 3g.20gb` → `3g.20gb`)
pub fn mig_profile_of_name(name: &str) -> Option<String> {
    let (_, tail) = name.rsplit_once(" MIG ")?;
    let p = tail.trim();
    (!p.is_empty()).then(|| p.to_string())
}

/// NVML 값 하나를 f64로
fn value(kind: nvmlValueType_t, v: nvmlValue_t) -> f64 {
    // SAFETY: 유니언의 어느 칸을 읽을지는 NVML이 돌려준 형식이 정한다.
    unsafe {
        match kind {
            0 => v.dVal,
            1 => f64::from(v.uiVal),
            2 => v.ulVal as f64,
            3 => v.ullVal as f64,
            4 => v.sllVal as f64,
            5 => f64::from(v.siVal),
            6 => f64::from(v.usVal),
            _ => f64::NAN,
        }
    }
}

impl RealNvml {
    fn device(&self, index: u32) -> Result<Device<'static>, String> {
        self.lib.device_by_index(index).map_err(text)
    }

    /// 활성 vGPU 인스턴스 번호
    fn active_vgpus(&self, dev: &Device<'static>) -> Result<Vec<nvmlVgpuInstance_t>, String> {
        let sym =
            (self.lib.lib().nvmlDeviceGetActiveVgpus.as_ref()).map_err(|e| format!("NVML: {e}"))?;
        let mut count: u32 = 0;
        // SAFETY: 장치 핸들은 살아 있고, 처음은 수만 묻는다(배열 없음).
        let first = unsafe { sym(dev.handle(), &mut count, std::ptr::null_mut()) };
        // 0(SUCCESS)이면 인스턴스가 없고, 7(INSUFFICIENT_SIZE)이면 수를 받았다.
        if first == 0 || count == 0 {
            return Ok(Vec::new());
        }
        if first != 7 {
            return Err(format!("NVML: nvmlDeviceGetActiveVgpus returned {first}"));
        }
        let mut ids = vec![0; count as usize];
        // SAFETY: `ids`는 `count`칸이다.
        let r = unsafe { sym(dev.handle(), &mut count, ids.as_mut_ptr()) };
        if r != 0 {
            return Err(format!("NVML: nvmlDeviceGetActiveVgpus returned {r}"));
        }
        ids.truncate(count as usize);
        Ok(ids)
    }

    /// vGPU 인스턴스마다 가장 늦은 사용률 표본(sm, mem, enc, dec %). 읽지 못하면 비었다.
    fn vgpu_utilization(
        &self,
        dev: &Device<'static>,
        capacity: usize,
    ) -> HashMap<nvmlVgpuInstance_t, (u64, [f64; 4])> {
        let mut out = HashMap::new();
        let Ok(sym) = self.lib.lib().nvmlDeviceGetVgpuUtilization.as_ref() else {
            return out;
        };
        // 인스턴스마다 표본이 여럿일 수 있어 넉넉히 받는다.
        let mut count = (capacity * 8).max(8) as u32;
        // SAFETY: 표본 구조체는 C 구조체이고 0으로 채운 것이 올바른 값이다.
        let mut samples: Vec<nvmlVgpuInstanceUtilizationSample_t> =
            vec![unsafe { std::mem::zeroed() }; count as usize];
        let mut kind: nvmlValueType_t = 0;
        // SAFETY: `samples`는 `count`칸이다.
        let r = unsafe { sym(dev.handle(), 0, &mut kind, &mut count, samples.as_mut_ptr()) };
        if r != 0 {
            return out;
        }
        for s in samples.iter().take(count as usize) {
            let v = [
                value(kind, s.smUtil),
                value(kind, s.memUtil),
                value(kind, s.encUtil),
                value(kind, s.decUtil),
            ];
            let newer = out
                .get(&s.vgpuInstance)
                .is_none_or(|(t, _): &(u64, _)| s.timeStamp >= *t);
            if newer {
                out.insert(s.vgpuInstance, (s.timeStamp, v));
            }
        }
        out
    }

    /// MIG 장치의 GI 번호
    fn gpu_instance_id(&self, dev: &Device<'static>) -> Option<u32> {
        let sym = self.lib.lib().nvmlDeviceGetGpuInstanceId.as_ref().ok()?;
        let mut id = 0;
        // SAFETY: MIG 장치 핸들은 살아 있다.
        (unsafe { sym(dev.handle(), &mut id) } == 0).then_some(id)
    }
}

impl Nvml for RealNvml {
    fn available(&self) -> bool {
        true
    }

    fn gpus(&self) -> Result<Vec<NvmlGpu>, String> {
        let n = self.lib.device_count().map_err(text)?;
        (0..n)
            .map(|index| {
                let dev = self.device(index)?;
                let pci = dev.pci_info().map_err(text)?;
                Ok(NvmlGpu {
                    index,
                    address: pci_address(&pci.bus_id),
                    name: dev.name().unwrap_or_default(),
                    memory_mib: dev.memory_info().map_or(0, |m| m.total >> 20),
                })
            })
            .collect()
    }

    fn mig(&self, index: u32) -> Result<Option<MigState>, String> {
        let dev = self.device(index)?;
        let mode = match dev.mig_mode() {
            Ok(m) => m,
            Err(NvmlError::NotSupported) => return Ok(None),
            Err(e) => return Err(text(e)),
        };
        let enabled = mode.current == 1;
        let mut instances = Vec::new();
        if enabled {
            let n = dev.mig_device_count().map_err(text)?;
            for i in 0..n {
                let Ok(mig) = dev.mig_device_by_index(i) else {
                    continue;
                };
                let Some(profile) = mig.name().ok().as_deref().and_then(mig_profile_of_name) else {
                    continue;
                };
                instances.push(MigInstance {
                    gi: self.gpu_instance_id(&mig).unwrap_or(i + 1),
                    profile,
                    placement: 0,
                });
            }
            instances.sort_by_key(|i| i.gi);
        }
        Ok(Some(MigState {
            enabled,
            reset_required: mode.pending != mode.current,
            instances,
            ..Default::default()
        }))
    }

    fn sample(&self, index: u32) -> Result<NvmlSample, String> {
        let dev = self.device(index)?;
        let util = dev.utilization_rates().ok();
        let mem = dev.memory_info().ok();
        Ok(NvmlSample {
            util_percent: util.as_ref().map(|u| f64::from(u.gpu)),
            mem_util_percent: util.as_ref().map(|u| f64::from(u.memory)),
            fb_used_mib: mem.as_ref().map(|m| m.used >> 20),
            fb_total_mib: mem.as_ref().map(|m| m.total >> 20),
            temp_c: dev.temperature(TemperatureSensor::Gpu).ok().map(f64::from),
            max_temp_c: (dev.temperature_threshold(TemperatureThreshold::GpuMax).ok())
                .map(f64::from),
            power_w: dev.power_usage().ok().map(|mw| f64::from(mw) / 1000.0),
            sm_clock_mhz: dev.clock_info(Clock::SM).ok().map(f64::from),
            ecc_corrected: (dev.total_ecc_errors(MemoryError::Corrected, EccCounter::Volatile))
                .ok(),
            ecc_uncorrected: (dev.total_ecc_errors(MemoryError::Uncorrected, EccCounter::Volatile))
                .ok(),
        })
    }

    fn vgpu_samples(&self, index: u32) -> Result<Vec<VgpuSample>, String> {
        let dev = self.device(index)?;
        let ids = self.active_vgpus(&dev)?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let util = self.vgpu_utilization(&dev, ids.len());
        Ok(ids
            .into_iter()
            .map(|id| {
                let inst = VgpuInstance::new(id, &dev);
                let mdev = inst
                    .mdev_uuid()
                    .ok()
                    .map(|u| u.trim().to_ascii_lowercase())
                    .filter(|u| !u.is_empty());
                let vm = match inst.vm_id() {
                    Ok(nvml_wrapper::enum_wrappers::vgpu::VmId::Uuid(u)) => {
                        Some(u.trim().to_ascii_lowercase())
                    }
                    _ => None,
                };
                let u = util.get(&id).map(|(_, v)| *v);
                VgpuSample {
                    instance: mdev.unwrap_or_else(|| id.to_string()),
                    vm,
                    util_percent: u.map(|v| v[0]),
                    mem_util_percent: u.map(|v| v[1]),
                    enc_util_percent: u.map(|v| v[2]),
                    dec_util_percent: u.map(|v| v[3]),
                    fb_used_mib: inst.fb_usage().ok().map(|b| b >> 20),
                }
            })
            .collect())
    }

    #[cfg(not(target_os = "linux"))]
    fn xid_events(&self, _wait_ms: u32) -> Result<Vec<XidEvent>, String> {
        Ok(Vec::new())
    }

    #[cfg(target_os = "linux")]
    fn xid_events(&self, wait_ms: u32) -> Result<Vec<XidEvent>, String> {
        let mut events = self.events.lock().unwrap();
        if events.is_none() {
            *events = Some(self.event_set());
        }
        let set = match events.as_ref().unwrap() {
            Ok(set) => set,
            Err(e) => return Err(e.clone()),
        };
        let mut out = Vec::new();
        let mut wait = wait_ms;
        // 쌓인 사건을 모두 받는다(첫 번째만 기다린다).
        loop {
            match set.wait(wait) {
                Ok(data) => {
                    if let Some(XidError::Value(xid)) = data.event_data {
                        out.push(XidEvent {
                            index: data.device.index().unwrap_or(u32::MAX),
                            xid,
                        });
                    }
                    wait = 0;
                }
                Err(NvmlError::Timeout) => return Ok(out),
                Err(e) => {
                    return if out.is_empty() {
                        Err(text(e))
                    } else {
                        Ok(out)
                    };
                }
            }
        }
    }
}

impl RealNvml {
    /// 모든 GPU를 Xid 이벤트 집합에 넣는다(Linux만). 이벤트를 받지 못하는 GPU(`NotSupported`)는 뺀다.
    #[cfg(target_os = "linux")]
    fn event_set(&self) -> Result<EventSet<'static>, String> {
        let n = self.lib.device_count().map_err(text)?;
        // 넣기가 실패하면 넘겨준 집합을 돌려받지 못하므로 받는 GPU만으로 다시 만든다.
        let build = |list: &[u32]| -> Result<EventSet<'static>, (u32, NvmlError)> {
            let mut set = self.lib.create_event_set().map_err(|e| (u32::MAX, e))?;
            for &index in list {
                let dev = self.lib.device_by_index(index).map_err(|e| (index, e))?;
                set = dev
                    .register_events(EventTypes::CRITICAL_XID_ERROR, set)
                    .map_err(|e| (index, e.error))?;
            }
            Ok(set)
        };
        let mut list: Vec<u32> = (0..n).collect();
        loop {
            match build(&list) {
                Ok(set) => return Ok(set),
                Err((index, NvmlError::NotSupported)) if list.contains(&index) => {
                    list.retain(|i| *i != index);
                }
                Err((_, e)) => return Err(text(e)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bus_ids_and_mig_names() {
        assert_eq!(pci_address("00000000:41:00.0"), "0000:41:00.0");
        assert_eq!(pci_address("0000:3B:00.0"), "0000:3b:00.0");
        assert_eq!(
            mig_profile_of_name("NVIDIA A100-SXM4-40GB MIG 3g.20gb").as_deref(),
            Some("3g.20gb")
        );
        assert_eq!(mig_profile_of_name("NVIDIA L40S"), None);
    }

    /// 라이브러리가 없는 곳(CI·macOS)에서는 열지 못하고 막히지 않는다.
    #[test]
    fn opening_without_the_driver_is_none() {
        if std::path::Path::new("/proc/driver/nvidia/version").exists() {
            return;
        }
        assert!(open().is_none());
    }
}
