//! FT 보조(계획 177)가 이 노드에서 쓸 자리: 볼륨, 호스트의 CPU·메모리 배치, 방화벽 규칙. 마이그레이션을 받는 것과 같은 저장소·포트·할당기를 쓴다.

use std::ops::RangeInclusive;

use async_trait::async_trait;
use orbivisor_driver::qemu::ft::FtSeat;
use orbivisor_reconciler::resolve::secondary_spec;
use orbivisor_types::ft::FtReason;
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec};
use orbivisor_types::vm::Vm;
use uuid::Uuid;

use crate::IncomingMigrations;

#[async_trait]
pub trait FtRoom: Send + Sync {
    /// 보조 QEMU가 들을 IP와 포트 범위
    fn listen(&self) -> (String, RangeInclusive<u16>);
    /// `vm`의 회차 `epoch`의 보조를 `volumes`(`spec.disks` 순)로 띄울 자리를 잡는다. 실패하면 아무것도 잡지 않는다.
    async fn take(&self, vm: &Vm, epoch: u64, volumes: &[Uuid]) -> Result<FtSeat, FtReason>;
    /// 끝난 보조의 자리를 놓는다.
    async fn give_back(&self, vm: Uuid, volumes: &[Uuid]);
}

#[async_trait]
impl FtRoom for IncomingMigrations {
    fn listen(&self) -> (String, RangeInclusive<u16>) {
        (self.config.listen_host.clone(), self.config.ports.clone())
    }

    async fn take(&self, vm: &Vm, epoch: u64, volumes: &[Uuid]) -> Result<FtSeat, FtReason> {
        let c = &self.config;
        self.sync_firewall(vm).await.map_err(FtReason::failed)?;
        let keys = c.keys.as_deref();
        let resolved = secondary_spec(
            &self.cluster,
            vm,
            volumes,
            c.node,
            &c.mount_root,
            &*c.storage,
            keys,
        );
        let mut spec = resolved.await.map_err(FtReason::failed)?;
        if let Err(why) = self.place(vm, &mut spec) {
            tracing::warn!(vm = %vm.id, error = %why, "no room for the secondary of a fault tolerant VM");
            self.give_back(vm.id, volumes).await;
            return Err(FtReason::NoRoom);
        }
        Ok(FtSeat {
            epoch,
            volumes: volumes.to_vec(),
            spec,
        })
    }

    async fn give_back(&self, vm: Uuid, volumes: &[Uuid]) {
        self.host_alloc.release(vm);
        for id in volumes {
            let found = self.cluster.get::<VolumeSpec>(*id).and_then(|v| {
                let Some(v) = v else { return Ok(None) };
                let pool = self.cluster.get_by_name::<StoragePoolSpec>(&v.spec.pool)?;
                Ok(pool.map(|pool| (pool, v.spec.format)))
            });
            // 끄지 못해도 볼륨은 남을 뿐이고, Task 실행기의 정리가 다시 끈다.
            let off = match found {
                Ok(Some((pool, format))) => {
                    let off = self.config.storage.deactivate_volume(&pool, *id, format);
                    off.await.map_err(|e| e.to_string())
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e.to_string()),
            };
            if let Err(e) = off {
                tracing::warn!(%vm, volume = %id, error = %e, "cannot deactivate a volume of a secondary");
            }
        }
    }
}
