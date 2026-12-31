//! Orbivisor 명령줄 클라이언트. `oplctl` 바이너리와 E2E 테스트가 함께 쓴다.

mod access;
mod advisories;
mod alerts;
mod ask;
mod audit_verify;
mod backup_store;
mod bucket;
mod ca;
mod ca_rotate;
mod ceph;
mod ceph_s3;
mod cert;
mod cli;
mod client;
mod config;
mod console;
mod cpu;
mod declarative;
mod disk_move;
mod dpm;
mod dr;
mod energy;
#[cfg(test)]
mod fake_api;
mod file_restore;
mod firmware;
mod fleet;
mod fleet_move;
mod flow;
mod ft;
mod gpu;
mod hardware;
mod history;
mod host_trust;
mod k8s;
mod key_provider;
mod lb;
mod license;
mod media;
mod metrics;
mod migration;
mod node_group;
mod numa;
mod output;
mod patch;
mod pdu;
mod port_mirror;
mod power;
mod ransomware;
mod recovery_check;
mod recovery_proof;
mod rehearse;
mod remediation;
mod routing;
mod san;
mod sdn;
mod secrets;
mod security;
mod share;
mod simulate;
mod state_backup;
mod storage_balance;
mod template;
mod two_factor;
mod upgrade;
mod usage;
mod usb;
mod vm_export;
mod vmware;
mod volume;
#[cfg(test)]
mod web_cross;
mod wire;
mod zone;

pub use cli::run;
pub use client::Client;
pub use declarative::Exit;

/// 출력을 읽는 쪽이 먼저 닫았다(`… | head`): 오류 사슬에 깨진 파이프(EPIPE)가 있다. `main`은 오류 줄 없이 끝 코드 141(SIGPIPE로
/// 끝난 프로세스의 관례 — `cat`·`yes`와 같다)로 끝낸다.
pub fn broken_pipe(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::BrokenPipe)
    })
}
