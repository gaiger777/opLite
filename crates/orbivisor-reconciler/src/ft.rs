//! 무중단 이중화(FT, 계획 177) VM을 켜기 직전의 확인. 판정은 opld의 관리자가 [`FtGuard`]로 넣는다(reconciler는 짝과 심장 박동을 모른다).

use async_trait::async_trait;
use orbivisor_types::runtime::VmRuntimeSpec;
use uuid::Uuid;

#[async_trait]
pub trait FtGuard: Send + Sync {
    /// 이 노드가 `vm`을 켜도 되는지. 앞선 넘어감이 남긴 쓰기가 있으면 디스크에 합친 뒤 돌려준다. 안 되면 그 이유(켜지 않고 나중에 다시 묻는다).
    async fn before_start(&self, vm: &VmRuntimeSpec) -> Result<(), String>;
    /// 이 노드에서 `vm`이 돈다(방금 켰거나 다시 붙었다). 이때부터 관리자가 맡는다.
    fn running(&self, vm: &VmRuntimeSpec);
    /// 이미 맡고 있는지
    fn knows(&self, vm: Uuid) -> bool;
}
