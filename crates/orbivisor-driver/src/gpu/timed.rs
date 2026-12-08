//! NVML 호출 시간 제한(계획 94-6, 설계 §17 "NVML 호출이 막힘"): 모든 호출을 따로 둔 스레드 하나에서 돌리고 [`CALL_LIMIT`]
//! (2초)까지만 기다린다. 넘으면 그 호출은 오류이고, 막힌 호출이 끝날 때까지 다음 호출도
//! 곧바로 같은 오류다(글 "NVML did not answer within 2000 ms")(스레드를 쌓지 않는다). 노드 루프는 그 오류를 `gpus.error`로 쓰고, 측정기는 그 표본을 버린다.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orbivisor_types::gpu::MigState;

use super::nvidia::{Nvml, NvmlGpu, NvmlSample, VgpuSample, XidEvent};

/// NVML 호출 하나를 기다리는 시간
pub const CALL_LIMIT: Duration = Duration::from_secs(2);

type Job = Box<dyn FnOnce(&dyn Nvml) + Send>;

/// 시간 제한을 둔 NVML. 안의 NVML은 일 스레드만 부른다.
pub struct TimedNvml {
    available: bool,
    jobs: Mutex<Sender<Job>>,
    /// 앞 호출이 제한을 넘겨 아직 끝나지 않음
    stuck: Arc<AtomicBool>,
    limit: Duration,
}

impl TimedNvml {
    pub fn new(inner: Arc<dyn Nvml>) -> Self {
        Self::with_limit(inner, CALL_LIMIT)
    }

    /// 제한을 정해 만든다(시험).
    pub fn with_limit(inner: Arc<dyn Nvml>, limit: Duration) -> Self {
        let available = inner.available();
        let (tx, rx): (Sender<Job>, Receiver<Job>) = channel();
        let stuck = Arc::new(AtomicBool::new(false));
        let done = stuck.clone();
        std::thread::Builder::new()
            .name("nvml".into())
            .spawn(move || {
                for job in rx {
                    job(&*inner);
                    done.store(false, Ordering::SeqCst);
                }
            })
            .expect("spawn the NVML thread");
        Self {
            available,
            jobs: Mutex::new(tx),
            stuck,
            limit,
        }
    }

    fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Nvml) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let late = || format!("NVML did not answer within {} ms", self.limit.as_millis());
        if self.stuck.load(Ordering::SeqCst) {
            return Err(late());
        }
        let (tx, rx) = channel();
        let job: Job = Box::new(move |nvml| {
            let _ = tx.send(f(nvml));
        });
        if self.jobs.lock().unwrap().send(job).is_err() {
            return Err("the NVML thread has stopped".into());
        }
        match rx.recv_timeout(self.limit) {
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => {
                self.stuck.store(true, Ordering::SeqCst);
                Err(late())
            }
            Err(RecvTimeoutError::Disconnected) => Err("the NVML call panicked".into()),
        }
    }
}

impl Nvml for TimedNvml {
    fn available(&self) -> bool {
        self.available
    }
    fn gpus(&self) -> Result<Vec<NvmlGpu>, String> {
        self.call(|n| n.gpus())
    }
    fn mig(&self, index: u32) -> Result<Option<MigState>, String> {
        self.call(move |n| n.mig(index))
    }
    fn sample(&self, index: u32) -> Result<NvmlSample, String> {
        self.call(move |n| n.sample(index))
    }
    fn vgpu_samples(&self, index: u32) -> Result<Vec<VgpuSample>, String> {
        self.call(move |n| n.vgpu_samples(index))
    }
    fn xid_events(&self, wait_ms: u32) -> Result<Vec<XidEvent>, String> {
        self.call(move |n| n.xid_events(wait_ms))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::gpu::FakeNvml;

    /// 막힌 호출은 제한에서 오류이고, 끝날 때까지 다음 호출은 기다리지 않고 오류다. 끝나면 다시 답한다.
    #[test]
    fn a_stuck_call_is_cut_at_the_limit() {
        let fake = FakeNvml {
            gpus: vec![NvmlGpu {
                index: 0,
                address: "0000:41:00.0".into(),
                ..Default::default()
            }],
            samples: [(0, NvmlSample::default())].into(),
            stall: Some(Duration::from_millis(400)),
            ..Default::default()
        };
        let nvml = TimedNvml::with_limit(Arc::new(fake), Duration::from_millis(100));
        assert!(nvml.available());
        let at = Instant::now();
        assert_eq!(
            nvml.sample(0).unwrap_err(),
            "NVML did not answer within 100 ms"
        );
        assert!(at.elapsed() < Duration::from_millis(300));
        // 막힌 동안은 곧바로 오류
        let at = Instant::now();
        assert!(nvml.gpus().is_err());
        assert!(at.elapsed() < Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(nvml.gpus().unwrap().len(), 1);
    }
}
