//! 무중단 이중화(FT, 계획 177) VM을 켜기 직전의 확인. 판정은 opld의 관리자가 [`FtGuard`]로 넣는다(reconciler는 짝과 심장 박동을 모른다).

use async_trait::async_trait;
use orbivisor_types::runtime::VmRuntimeSpec;
use uuid::Uuid;

#[async_trait]
pub trait FtGuard: Send + Sync {
    /// 이 노드가 `vm`을 켜도 되는지. 앞선 넘어감이 남긴 쓰기가 있으면 디스크에 합친 뒤 돌려준다. 안 되면 그 이유(켜지 않고 나중에 다시 묻는다).
    async fn before_start(&self, vm: &VmRuntimeSpec) -> Result<(), String>;
    /// 짝으로 돌거나 짝짓는 중인 `vm`을 이 노드가 끄기 전에 부른다. 돌려주면 짝이 풀렸거나 상대가 이미 이어 갔고, 이 노드의 저장소에 그
    /// 기록이 있다. 안 되면 그 이유(끄지 않고 나중에 다시 부른다).
    async fn before_stop(&self, vm: Uuid) -> Result<(), String>;
    /// 이 노드에서 `vm`이 돈다(방금 켰거나 다시 붙었다). 이때부터 관리자가 맡는다.
    fn running(&self, vm: &VmRuntimeSpec);
    /// `vm`의 짝과 이어져 있고, 이어 가겠다고 쓰기 시작하지 않았는지. 쓰기 시작했으면 그 기록이 이미 이겼는데 이 노드만 모를 수 있다.
    fn in_touch(&self, vm: Uuid) -> bool;
    /// `vm`의 손님이 밖으로 말하지 못하게 막아 둔 채인지
    fn held_back(&self, vm: Uuid) -> bool;
    /// 이미 맡고 있는지
    fn knows(&self, vm: Uuid) -> bool;
}
