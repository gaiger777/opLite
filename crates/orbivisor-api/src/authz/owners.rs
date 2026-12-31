//! 파생 객체의 주인(계획 62 설계 §7): 볼륨은 붙은 VM 또는 풀, 스냅샷은 VM, 백업은 VM(지워졌으면 `vm_spec.folder`),
//! Task는 op의 대상, 가져오기는 루트에 둔 가져오기 객체, 볼륨 스냅샷(계획 88)은 그 볼륨의 풀이다. 목록 거르기는 상태를 한 번 떠 쓰고, `/watch`는 연결마다
//! 하나를 두고 이벤트로 고친다(이벤트 순서대로라 그 리비전의 주인이다).

use std::collections::HashMap;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::watch::WatchEvent;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::{AuthzTarget, object_target};
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::resource::{Kind, ResourceSpec};
use orbivisor_types::storage::{StoragePoolSpec, VolumeContent, VolumeSnapshotSpec, VolumeSpec};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::VmSpec;
use uuid::Uuid;

use crate::error::ApiError;

/// 확인할 대상과, 그것을 "볼 수 있다"고 하는 권한(대상이 없는 Task는 루트 `cluster.read`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owned {
    pub target: AuthzTarget,
    pub read: Privilege,
}

impl Owned {
    pub fn object(target: AuthzTarget) -> Self {
        Owned {
            target,
            read: Privilege::SystemRead,
        }
    }

    /// 클러스터 객체(노드·Ceph 등)에 딸린 것: 루트 `cluster.read`로 본다.
    pub fn cluster() -> Self {
        Owned {
            target: AuthzTarget::Root,
            read: Privilege::ClusterRead,
        }
    }
}

/// 주인을 찾는 표. 상태 하나(또는 이벤트를 따라 고친 것)를 담는다.
#[derive(Debug, Default, Clone)]
pub struct Owners {
    /// VM id → 폴더
    vms: HashMap<Uuid, Option<Uuid>>,
    /// 볼륨 이름 → 그 볼륨을 디스크로 쓰는 VM id
    vm_of_volume: HashMap<String, Uuid>,
    /// VM id → 그 VM 디스크의 볼륨 이름(VM이 바뀔 때 옛 연결을 지우려고)
    disks: HashMap<Uuid, Vec<String>>,
    /// 풀 이름 → (id, 폴더)
    pools: HashMap<String, (Uuid, Option<Uuid>)>,
    /// 볼륨 id → (이름, 풀 이름, ISO인가)
    volumes: HashMap<Uuid, (String, String, bool)>,
    /// 백업 id → (VM id, 만든 때 VM의 폴더)
    backups: HashMap<Uuid, (Uuid, Option<Uuid>)>,
    /// 가져오기 id
    imports: std::collections::HashSet<Uuid>,
    /// 네트워크 id → 폴더
    networks: HashMap<Uuid, Option<Uuid>>,
    /// 라우터·유동 IP·부하 분산기·네트워크 옮기기·보안 그룹 id → (종류, 폴더) (계획 66·67·102-3 — 네트워크 폴더의 객체)
    routing: HashMap<Uuid, (Kind, Option<Uuid>)>,
    /// 볼륨 스냅샷 id → 볼륨 id(계획 88)
    volume_snapshots: HashMap<Uuid, Uuid>,
    /// 노드·노드 그룹 id → (종류, 폴더) (계획 101 — 호스트 폴더의 객체)
    hosts: HashMap<Uuid, (Kind, Option<Uuid>)>,
}

impl Owners {
    /// 이 노드의 지금 상태에서 뜬다.
    pub fn load(cluster: &Cluster) -> Result<Self, ApiError> {
        let mut o = Owners::default();
        for vm in cluster.list::<VmSpec>()?.1 {
            o.put_vm(vm.id, &vm.spec);
        }
        for p in cluster.list::<StoragePoolSpec>()?.1 {
            o.pools.insert(p.name, (p.id, p.spec.folder));
        }
        for n in cluster.list::<NetworkSpec>()?.1 {
            o.networks.insert(n.id, n.spec.folder);
        }
        for r in cluster.list::<orbivisor_types::router::RouterSpec>()?.1 {
            o.routing.insert(r.id, (Kind::Router, r.spec.folder));
        }
        for f in cluster
            .list::<orbivisor_types::floating_ip::FloatingIpSpec>()?
            .1
        {
            o.routing.insert(f.id, (Kind::FloatingIp, f.spec.folder));
        }
        for l in cluster
            .list::<orbivisor_types::load_balancer::LoadBalancerSpec>()?
            .1
        {
            o.routing.insert(l.id, (Kind::LoadBalancer, l.spec.folder));
        }
        for m in cluster
            .list::<orbivisor_types::network_migration::NetworkMigrationSpec>()?
            .1
        {
            o.routing
                .insert(m.id, (Kind::NetworkMigration, m.spec.folder));
        }
        for g in cluster
            .list::<orbivisor_types::security_group::SecurityGroupSpec>()?
            .1
        {
            o.routing.insert(g.id, (Kind::SecurityGroup, g.spec.folder));
        }
        for c in cluster
            .list::<orbivisor_types::tls_certificate::TlsCertificateSpec>()?
            .1
        {
            o.routing
                .insert(c.id, (Kind::TlsCertificate, c.spec.folder));
        }
        for s in cluster.list::<orbivisor_types::share::ShareSpec>()?.1 {
            o.routing.insert(s.id, (Kind::SharedFolder, s.spec.folder));
        }
        for b in cluster.list::<orbivisor_types::bucket::BucketSpec>()?.1 {
            o.routing.insert(b.id, (Kind::S3Bucket, b.spec.folder));
        }
        for n in cluster.list::<orbivisor_types::node::NodeSpec>()?.1 {
            o.hosts.insert(n.id, (Kind::Node, n.spec.folder));
        }
        for g in cluster.list::<orbivisor_types::gpu::NodeGroupSpec>()?.1 {
            o.hosts.insert(g.id, (Kind::NodeGroup, g.spec.folder));
        }
        for v in cluster.list::<VolumeSpec>()?.1 {
            let iso = v.spec.content == VolumeContent::Iso;
            o.volumes.insert(v.id, (v.name, v.spec.pool, iso));
        }
        for b in cluster.list::<BackupSpec>()?.1 {
            o.backups.insert(b.id, (b.spec.vm, b.spec.vm_spec.folder));
        }
        for s in cluster.list::<VolumeSnapshotSpec>()?.1 {
            o.volume_snapshots.insert(s.id, s.spec.volume);
        }
        for i in cluster
            .list::<orbivisor_types::vm_import::VmImportSpec>()?
            .1
        {
            o.imports.insert(i.id);
        }
        Ok(o)
    }

    /// 볼륨 하나의 주인(붙은 VM을 찾으려고 VM을 훑는다)
    pub fn around_volume(
        cluster: &Cluster,
        volume: &VolumeSpecRef,
    ) -> Result<AuthzTarget, ApiError> {
        let (name, pool) = (volume.name, volume.pool);
        let mut o = Owners::default();
        if let Some(vm) = cluster
            .list::<VmSpec>()?
            .1
            .into_iter()
            .find(|vm| vm.spec.disks.iter().any(|d| d.volume == name))
        {
            o.put_vm(vm.id, &vm.spec);
        }
        if let Some(p) = cluster.get_by_name::<StoragePoolSpec>(pool)? {
            o.pools.insert(p.name, (p.id, p.spec.folder));
        }
        Ok(o.volume(name, pool, volume.iso))
    }

    /// 볼륨 스냅샷(계획 88)의 주인: 그 볼륨의 풀(볼륨이 붙은 VM이 아니다 — CSI 토큰은 풀의 `storage.allocate`로 찍고 지운다).
    /// 볼륨이나 풀이 없으면 루트
    pub fn around_volume_snapshot(
        cluster: &Cluster,
        volume: Uuid,
    ) -> Result<AuthzTarget, ApiError> {
        let mut o = Owners::default();
        if let Some(v) = cluster.get::<VolumeSpec>(volume)? {
            if let Some(p) = cluster.get_by_name::<StoragePoolSpec>(&v.spec.pool)? {
                o.pools.insert(p.name, (p.id, p.spec.folder));
            }
            let iso = v.spec.content == VolumeContent::Iso;
            o.volumes.insert(v.id, (v.name, v.spec.pool, iso));
        }
        Ok(o.volume_pool(volume))
    }

    /// 내보내기(계획 72)의 주인: 내보낸 VM(지워졌으면 루트에 있는 VM으로 본다)
    pub fn around_export(cluster: &Cluster, vm: Uuid) -> Result<AuthzTarget, ApiError> {
        let mut o = Owners::default();
        if let Some(v) = cluster.get::<VmSpec>(vm)? {
            o.put_vm(v.id, &v.spec);
        }
        Ok(o.vm(vm))
    }

    /// Task 하나의 주인을 찾는 데 드는 것만 뜬다.
    pub fn around_task(cluster: &Cluster, task: &TaskSpec) -> Result<Self, ApiError> {
        let mut o = Owners::default();
        let t = task.target;
        let mut vms = vec![t];
        let mut volume = t;
        if let Some(s) = cluster.get::<VolumeSnapshotSpec>(t)? {
            o.volume_snapshots.insert(s.id, s.spec.volume);
            volume = s.spec.volume;
        }
        if let Some(v) = cluster.get::<VolumeSpec>(volume)? {
            if let Some(vm) = cluster
                .list::<VmSpec>()?
                .1
                .into_iter()
                .find(|vm| vm.spec.disks.iter().any(|d| d.volume == v.name))
            {
                o.put_vm(vm.id, &vm.spec);
            }
            if let Some(p) = cluster.get_by_name::<StoragePoolSpec>(&v.spec.pool)? {
                o.pools.insert(p.name, (p.id, p.spec.folder));
            }
            let iso = v.spec.content == VolumeContent::Iso;
            o.volumes.insert(v.id, (v.name, v.spec.pool, iso));
        }
        let mut backups = vec![t];
        if let TaskOp::BackupRestore { backup, .. } | TaskOp::FileRestoreSession { backup } =
            &task.op
        {
            backups.push(*backup);
        }
        for id in backups {
            if let Some(b) = cluster.get::<BackupSpec>(id)? {
                vms.push(b.spec.vm);
                o.backups.insert(b.id, (b.spec.vm, b.spec.vm_spec.folder));
            }
        }
        for id in vms {
            if let Some(vm) = cluster.get::<VmSpec>(id)? {
                o.put_vm(vm.id, &vm.spec);
            }
        }
        if task.op.is_share()
            && let Some(s) = cluster.get::<orbivisor_types::share::ShareSpec>(t)?
        {
            o.routing.insert(t, (Kind::SharedFolder, s.spec.folder));
        }
        if task.op.is_bucket()
            && let Some(b) = cluster.get::<orbivisor_types::bucket::BucketSpec>(t)?
        {
            o.routing.insert(t, (Kind::S3Bucket, b.spec.folder));
        }
        Ok(o)
    }

    fn put_vm(&mut self, id: Uuid, spec: &VmSpec) {
        self.remove_vm(id);
        self.vms.insert(id, spec.folder);
        // 공유 디스크(계획 121)는 여러 VM이 쓰므로 VM을 따르지 않고 풀을 따른다.
        let names: Vec<String> = spec
            .disks
            .iter()
            .filter(|d| !d.shared)
            .map(|d| d.volume.clone())
            .collect();
        for n in &names {
            self.vm_of_volume.insert(n.clone(), id);
        }
        self.disks.insert(id, names);
    }

    fn remove_vm(&mut self, id: Uuid) {
        self.vms.remove(&id);
        for n in self.disks.remove(&id).unwrap_or_default() {
            if self.vm_of_volume.get(&n) == Some(&id) {
                self.vm_of_volume.remove(&n);
            }
        }
    }

    /// VM `id`(지워졌으면 루트에 있는 VM으로 본다)
    pub fn vm(&self, id: Uuid) -> AuthzTarget {
        AuthzTarget::Object {
            kind: Kind::Vm,
            id,
            folder: self.vms.get(&id).copied().flatten(),
        }
    }

    pub fn pool(&self, name: &str) -> AuthzTarget {
        match self.pools.get(name) {
            Some((id, folder)) => AuthzTarget::Object {
                kind: Kind::StoragePool,
                id: *id,
                folder: *folder,
            },
            None => AuthzTarget::Root,
        }
    }

    /// 볼륨: 디스크로 붙은 VM, 아니면 풀. 공용 풀(폴더 없음)의 ISO는 공용 풀 자체처럼 공간 구성원이 본다(계획 102 —
    /// CD-ROM에 넣는다). 공용 풀의 다른 볼륨은 그렇지 않다(남이 뗀 디스크를 보지 못하게).
    pub fn volume(&self, name: &str, pool: &str, iso: bool) -> AuthzTarget {
        match self.vm_of_volume.get(name) {
            Some(vm) => self.vm(*vm),
            None => match (iso, self.pools.get(pool)) {
                (true, Some((id, None))) => AuthzTarget::Shared {
                    kind: Kind::StoragePool,
                    id: *id,
                },
                _ => self.pool(pool),
            },
        }
    }

    /// 백업: VM이 있으면 지금 VM, 지워졌으면 만든 때 VM의 폴더
    pub fn backup(&self, vm: Uuid, folder: Option<Uuid>) -> AuthzTarget {
        AuthzTarget::Object {
            kind: Kind::Vm,
            id: vm,
            folder: match self.vms.get(&vm) {
                Some(f) => *f,
                None => folder,
            },
        }
    }

    /// 볼륨 `id`의 풀(모르는 볼륨은 루트)
    pub fn volume_pool(&self, id: Uuid) -> AuthzTarget {
        match self.volumes.get(&id) {
            Some((_, pool, _)) => self.pool(pool),
            None => AuthzTarget::Root,
        }
    }

    /// 볼륨 스냅샷 `id`의 주인(그 볼륨의 풀, 모르면 루트)
    pub fn volume_snapshot(&self, id: Uuid) -> AuthzTarget {
        match self.volume_snapshots.get(&id) {
            Some(volume) => self.volume_pool(*volume),
            None => AuthzTarget::Root,
        }
    }

    fn backup_id(&self, id: Uuid) -> Option<AuthzTarget> {
        self.backups.get(&id).map(|(vm, f)| self.backup(*vm, *f))
    }

    fn volume_id(&self, id: Uuid) -> Option<AuthzTarget> {
        self.volumes
            .get(&id)
            .map(|(name, pool, iso)| self.volume(name, pool, *iso))
    }

    /// 가져오기 객체(폴더 없음 — 루트의 `vm.create`·`system.read`로 다룬다)
    pub fn import(id: Uuid) -> AuthzTarget {
        AuthzTarget::Object {
            kind: Kind::VmImport,
            id,
            folder: None,
        }
    }

    /// Task: op의 대상. 노드·Ceph·HA 기록처럼 객체가 없는 Task는 루트 `cluster.read`다.
    pub fn task(&self, spec: &TaskSpec) -> Owned {
        let t = spec.target;
        let object = match &spec.op {
            TaskOp::VmStart
            | TaskOp::VmStop
            | TaskOp::VmForceStop
            | TaskOp::VmReboot
            | TaskOp::SnapshotCreate { .. }
            | TaskOp::SnapshotRevert { .. }
            | TaskOp::SnapshotDelete { .. }
            | TaskOp::VmClone { .. }
            | TaskOp::VmMigrate { .. }
            | TaskOp::VmHaRecover { .. }
            | TaskOp::VmBackup { .. }
            | TaskOp::VmHotplug
            | TaskOp::VmReplicate { .. }
            | TaskOp::VmUntemplate
            | TaskOp::VmTemplateTools
            | TaskOp::VmFtProtect
            | TaskOp::VmFtDisable
            | TaskOp::VmFtTestFailover
            | TaskOp::VmFirmwareReset { .. }
            | TaskOp::VmOsPatchCheck { .. }
            | TaskOp::VmOsPatch { .. }
            | TaskOp::VmExport { .. } => Some(self.vm(t)),
            TaskOp::VolumeCreate
            | TaskOp::VolumeImport { .. }
            | TaskOp::VolumeImportPoolFile { .. }
            | TaskOp::VolumeDownload { .. }
            | TaskOp::VolumeDelete
            | TaskOp::VolumeFlatten
            | TaskOp::VolumeReclaim { .. }
            | TaskOp::VolumeResize { .. } => {
                Some(self.volume_id(t).unwrap_or(AuthzTarget::Object {
                    kind: Kind::Volume,
                    id: t,
                    folder: None,
                }))
            }
            // 볼륨 스냅샷(계획 88): 찍고 지우기는 스냅샷의 주인(풀), 복사는 새 볼륨
            TaskOp::VolumeSnapshot | TaskOp::VolumeSnapshotDelete => Some(self.volume_snapshot(t)),
            TaskOp::VolumeCopy { .. } => Some(self.volume_id(t).unwrap_or(AuthzTarget::Object {
                kind: Kind::Volume,
                id: t,
                folder: None,
            })),
            TaskOp::BackupDelete | TaskOp::BackupReplicate { .. } => self.backup_id(t),
            TaskOp::ContainerCreate { draft } => Some(if self.vms.contains_key(&t) {
                self.vm(t)
            } else {
                AuthzTarget::Object {
                    kind: Kind::Vm,
                    id: t,
                    folder: draft.spec.folder,
                }
            }),
            TaskOp::ReplicaRecover { folder, .. } => Some(if self.vms.contains_key(&t) {
                self.vm(t)
            } else {
                AuthzTarget::Object {
                    kind: Kind::Vm,
                    id: t,
                    folder: *folder,
                }
            }),
            // 새 VM이 아직 없으면 되살리는 백업이 주인이다.
            TaskOp::BackupRestore { backup, .. } => Some(if self.vms.contains_key(&t) {
                self.vm(t)
            } else {
                self.backup_id(*backup).unwrap_or_else(|| self.vm(t))
            }),
            TaskOp::VmImport { import, .. } => Some(if self.vms.contains_key(&t) {
                self.vm(t)
            } else {
                Self::import(*import)
            }),
            TaskOp::VmImportDelete => Some(Self::import(t)),
            op if op.is_share() => Some(self.stored(Kind::SharedFolder, t).unwrap_or(
                AuthzTarget::Object {
                    kind: Kind::SharedFolder,
                    id: t,
                    folder: None,
                },
            )),
            op if op.is_bucket() => Some(self.stored(Kind::S3Bucket, t).unwrap_or(
                AuthzTarget::Object {
                    kind: Kind::S3Bucket,
                    id: t,
                    folder: None,
                },
            )),
            // 세션 Task의 대상은 세션 id라 백업이, 되돌려 쓰기는 쓰는 VM이 주인이다(폴더 권한으로 따라갈 수 있게).
            TaskOp::FileRestoreSession { backup } => self.backup_id(*backup),
            TaskOp::FileRestoreToGuest { .. } => Some(self.vm(t)),
            _ => None,
        };
        match object {
            Some(target) => Owned::object(target),
            None => Owned::cluster(),
        }
    }

    /// 이 표가 아는 VM·네트워크·풀·라우터·유동 IP 자체의 대상(이벤트 앞의 폴더). 모르면 None
    pub fn stored(&self, kind: Kind, id: Uuid) -> Option<AuthzTarget> {
        let folder = match kind {
            Kind::Vm => *self.vms.get(&id)?,
            Kind::Network => *self.networks.get(&id)?,
            Kind::StoragePool => self.pools.values().find(|(p, _)| *p == id)?.1,
            Kind::Router
            | Kind::FloatingIp
            | Kind::LoadBalancer
            | Kind::NetworkMigration
            | Kind::TlsCertificate
            | Kind::SharedFolder
            | Kind::S3Bucket
            | Kind::SecurityGroup => self.routing.get(&id).filter(|(k, _)| *k == kind)?.1,
            Kind::Node | Kind::NodeGroup => self.hosts.get(&id).filter(|(k, _)| *k == kind)?.1,
            _ => return None,
        };
        // 루트의 네트워크·풀·보안 그룹은 공용(계획 102). 템플릿인지는 이 표가 모른다.
        Some(object_target(kind, id, folder, false))
    }

    /// 커밋 이벤트로 표를 고친다(그 리비전의 주인). 다른 객체의 주인이 바뀔 수 있으면(VM의 폴더·디스크, 풀의 폴더,
    /// VM·풀 지우기) 참이다.
    pub fn apply(&mut self, event: &WatchEvent) -> bool {
        match event {
            WatchEvent::Put { kind, resource } => {
                let id = resource.id;
                match kind {
                    Kind::Vm => {
                        if let Ok(spec) = serde_json::from_value::<VmSpec>(resource.spec.clone()) {
                            let disks: Vec<String> =
                                spec.disks.iter().map(|d| d.volume.clone()).collect();
                            let changed = self.vms.get(&id) != Some(&spec.folder)
                                || self.disks.get(&id) != Some(&disks);
                            self.put_vm(id, &spec);
                            return changed;
                        }
                    }
                    Kind::Network => {
                        self.networks.insert(id, folder_of(&resource.spec));
                    }
                    Kind::Router
                    | Kind::FloatingIp
                    | Kind::LoadBalancer
                    | Kind::NetworkMigration
                    | Kind::TlsCertificate
                    | Kind::SharedFolder
                    | Kind::S3Bucket
                    | Kind::SecurityGroup => {
                        self.routing.insert(id, (*kind, folder_of(&resource.spec)));
                    }
                    Kind::Node | Kind::NodeGroup => {
                        self.hosts.insert(id, (*kind, folder_of(&resource.spec)));
                    }
                    Kind::StoragePool => {
                        let folder = folder_of(&resource.spec);
                        let old = self.pools.insert(resource.name.clone(), (id, folder));
                        return old.map(|(_, f)| f) != Some(folder);
                    }
                    Kind::Volume => {
                        if let Some(pool) = resource.spec.get("pool").and_then(|p| p.as_str()) {
                            let iso = resource.spec.get("content").and_then(|c| c.as_str())
                                == Some("iso");
                            self.volumes
                                .insert(id, (resource.name.clone(), pool.to_string(), iso));
                        }
                    }
                    Kind::Backup => {
                        if let Some(vm) = resource
                            .spec
                            .get("vm")
                            .and_then(|v| v.as_str())
                            .and_then(|v| Uuid::try_parse(v).ok())
                        {
                            let folder = resource.spec.get("vm_spec").and_then(folder_of);
                            self.backups.insert(id, (vm, folder));
                        }
                    }
                    Kind::VmImport => {
                        self.imports.insert(id);
                    }
                    Kind::VolumeSnapshot => {
                        if let Some(volume) = uuid_at(&resource.spec, "volume") {
                            self.volume_snapshots.insert(id, volume);
                        }
                    }
                    _ => {}
                }
            }
            WatchEvent::Deleted { kind, resource, .. } => {
                let id = resource.id;
                match kind {
                    Kind::Vm => {
                        self.remove_vm(id);
                        return true;
                    }
                    Kind::Network => {
                        self.networks.remove(&id);
                    }
                    Kind::Router
                    | Kind::FloatingIp
                    | Kind::LoadBalancer
                    | Kind::NetworkMigration
                    | Kind::TlsCertificate
                    | Kind::SharedFolder
                    | Kind::S3Bucket
                    | Kind::SecurityGroup => {
                        self.routing.remove(&id);
                    }
                    Kind::Node | Kind::NodeGroup => {
                        self.hosts.remove(&id);
                    }
                    Kind::StoragePool => {
                        self.pools.remove(&resource.name);
                        return true;
                    }
                    Kind::Volume => {
                        self.volumes.remove(&id);
                    }
                    Kind::Backup => {
                        self.backups.remove(&id);
                    }
                    Kind::VmImport => {
                        self.imports.remove(&id);
                    }
                    Kind::VolumeSnapshot => {
                        self.volume_snapshots.remove(&id);
                    }
                    _ => {}
                }
            }
            WatchEvent::Reset { .. } => {}
        }
        false
    }

    /// 커밋 이벤트의 리소스(JSON)가 무엇에 딸렸는지. 폴더를 따르지 않는 종류는 None이다(종류 단위로 본다).
    pub fn of_event(
        &self,
        kind: Kind,
        resource: &orbivisor_cluster::types::RawResource,
    ) -> Option<Owned> {
        let spec = &resource.spec;
        let target = match kind {
            Kind::Vm | Kind::Network | Kind::StoragePool | Kind::SecurityGroup => object_target(
                kind,
                resource.id,
                folder_of(spec),
                spec.get("template").and_then(|t| t.as_bool()) == Some(true),
            ),
            Kind::Router
            | Kind::FloatingIp
            | Kind::LoadBalancer
            | Kind::NetworkMigration
            | Kind::TlsCertificate
            | Kind::SharedFolder
            | Kind::S3Bucket
            | Kind::Node
            | Kind::NodeGroup => AuthzTarget::Object {
                kind,
                id: resource.id,
                folder: folder_of(spec),
            },
            Kind::Volume => {
                let pool = spec
                    .get("pool")
                    .and_then(|p| p.as_str())
                    .unwrap_or_default();
                let iso = spec.get("content").and_then(|c| c.as_str()) == Some("iso");
                self.volume(&resource.name, pool, iso)
            }
            Kind::Snapshot => match uuid_at(spec, "vm") {
                Some(vm) => self.vm(vm),
                None => AuthzTarget::Root,
            },
            Kind::Backup => match uuid_at(spec, "vm") {
                Some(vm) => self.backup(vm, spec.get("vm_spec").and_then(folder_of)),
                None => AuthzTarget::Root,
            },
            Kind::VmImport => Self::import(resource.id),
            Kind::VolumeSnapshot => match uuid_at(spec, "volume") {
                Some(volume) => self.volume_pool(volume),
                None => AuthzTarget::Root,
            },
            Kind::Task => {
                return Some(match serde_json::from_value::<TaskSpec>(spec.clone()) {
                    Ok(task) => self.task(&task),
                    Err(_) => Owned::cluster(),
                });
            }
            Kind::Folder => AuthzTarget::Folder(resource.id),
            _ => return None,
        };
        Some(Owned::object(target))
    }
}

fn uuid_at(spec: &serde_json::Value, field: &str) -> Option<Uuid> {
    spec.get(field)
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::try_parse(v).ok())
}

fn folder_of(spec: &serde_json::Value) -> Option<Uuid> {
    uuid_at(spec, "folder")
}

/// 네트워크 이름의 대상(없는 네트워크는 루트)
pub fn network_target(cluster: &Cluster, name: &str) -> Result<AuthzTarget, ApiError> {
    Ok(match cluster.get_by_name::<NetworkSpec>(name)? {
        Some(n) => object_target(Kind::Network, n.id, n.spec.folder, false),
        None => AuthzTarget::Root,
    })
}

/// 풀 이름의 대상(없는 풀은 루트)
pub fn pool_target(cluster: &Cluster, name: &str) -> Result<AuthzTarget, ApiError> {
    Ok(match cluster.get_by_name::<StoragePoolSpec>(name)? {
        Some(p) => object_target(StoragePoolSpec::KIND, p.id, p.spec.folder, false),
        None => AuthzTarget::Root,
    })
}

/// [`Owners::around_volume`]에 넘기는 볼륨의 이름·풀·ISO인가
pub struct VolumeSpecRef<'a> {
    pub name: &'a str,
    pub pool: &'a str,
    pub iso: bool,
}

impl<'a> VolumeSpecRef<'a> {
    pub fn of(name: &'a str, spec: &'a VolumeSpec) -> Self {
        VolumeSpecRef {
            name,
            pool: &spec.pool,
            iso: spec.content == VolumeContent::Iso,
        }
    }
}
