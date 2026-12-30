//! 공유 폴더(계획 194)를 지우는 일과 VM에 붙이는 일을 가른다. 상태 머신이 커밋 순서대로 보므로 여러 노드에서 동시에 와도 하나만
//! 성공한다: 지우기는 상태에 `deleting`을 적을 때 붙인 VM이 없어야 하고, 붙이기는 그 표시가 없는 공유 폴더에만 된다.

use orbivisor_types::resource::Kind;
use redb::{ReadableTable, Table};
use serde_json::Value;
use uuid::Uuid;

use crate::store::StoreError;
use crate::types::{RawResource, Rejection};

type Objects<'t> = Table<'t, (&'static str, u128), &'static [u8]>;
type Names<'t> = Table<'t, (&'static str, &'static str), u128>;

/// VM 스펙이 붙인 공유 폴더의 이름
fn attached(spec: &Value) -> impl Iterator<Item = &str> {
    spec["shares"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["share"].as_str())
}

/// 도는 QEMU가 쓰는 공유 폴더의 이름. 스펙에서 떼어도 꺼질 때까지 남는다.
fn running(status: &Value) -> impl Iterator<Item = &str> {
    attached(&status["hardware"])
}

/// VM 쓰기가 새로 붙이는 공유 폴더(`old`에 없던 것)가 있고 지우는 중이 아닌지
pub(crate) fn check_attach(
    objects: &Objects,
    names: &Names,
    spec: &Value,
    old: Option<&Value>,
) -> Result<Result<(), Rejection>, StoreError> {
    let kind = Kind::SharedFolder.as_str();
    for name in attached(spec) {
        if old.is_some_and(|o| attached(o).any(|n| n == name)) {
            continue;
        }
        let id = names.get((kind, name))?.map(|v| v.value());
        let share = match id {
            Some(id) => objects.get((kind, id))?,
            None => None,
        };
        let live = match share {
            Some(v) => {
                let raw: RawResource = serde_json::from_slice(v.value())?;
                raw.status["deleting"].as_bool() != Some(true)
            }
            None => false,
        };
        if !live {
            return Ok(Err(Rejection::ShareGone { name: name.into() }));
        }
    }
    Ok(Ok(()))
}

/// 공유 폴더의 상태 쓰기: `deleting`을 새로 적으려면 붙인 VM이 없어야 한다.
pub(crate) fn check_status(
    objects: &Objects,
    share: &RawResource,
    status: &Value,
) -> Result<Result<(), Rejection>, StoreError> {
    let deleting = |s: &Value| s["deleting"].as_bool() == Some(true);
    if !deleting(status) || deleting(&share.status) {
        return Ok(Ok(()));
    }
    let kind = Kind::Vm.as_str();
    for item in objects.range((kind, 0u128)..=(kind, u128::MAX))? {
        let (key, v) = item?;
        let vm: RawResource = serde_json::from_slice(v.value())?;
        let mut used = attached(&vm.spec).chain(running(&vm.status));
        if used.any(|n| n == share.name) {
            return Ok(Err(Rejection::InUse {
                kind: Kind::Vm,
                field: "share".into(),
                value: share.name.clone(),
                holder: Uuid::from_u128(key.value().1),
            }));
        }
    }
    Ok(Ok(()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbivisor_types::resource::Resource;
    use redb::Database;
    use redb::backends::InMemoryBackend;
    use serde_json::json;

    use super::*;
    use crate::state_machine::apply_command;
    use crate::store::{NAMES, OBJECTS};
    use crate::types::Command;

    fn apply(db: &Database, cmd: Command) -> Result<(), Rejection> {
        let txn = db.begin_write().unwrap();
        let r = {
            let mut objects = txn.open_table(OBJECTS).unwrap();
            let mut names = txn.open_table(NAMES).unwrap();
            apply_command(&mut objects, &mut names, cmd, 1)
                .unwrap()
                .map(|_| ())
        };
        txn.commit().unwrap();
        r
    }

    fn create(kind: Kind, id: u128, name: &str, spec: Value) -> Command {
        let mut resource: RawResource = Resource::new(name, spec);
        resource.id = Uuid::from_u128(id);
        Command::Create { kind, resource }
    }

    fn update(id: u128, spec: Value) -> Command {
        Command::UpdateSpec {
            kind: Kind::Vm,
            id: Uuid::from_u128(id),
            expected_revision: None,
            labels: BTreeMap::new(),
            spec,
        }
    }

    fn status(id: u128, status: Value) -> Command {
        Command::UpdateStatus {
            kind: Kind::SharedFolder,
            id: Uuid::from_u128(id),
            status,
        }
    }

    fn vm(shares: &[&str]) -> Value {
        let shares: Vec<_> = shares
            .iter()
            .map(|s| json!({ "share": s, "tag": s }))
            .collect();
        json!({ "memory_mib": 256, "shares": shares })
    }

    #[test]
    fn deleting_and_attaching_never_both_succeed() {
        let db = Database::builder()
            .create_with_backend(InMemoryBackend::new())
            .unwrap();
        let share = |id, name| create(Kind::SharedFolder, id, name, json!({ "pool": "files" }));
        let gone = |name: &str| Err(Rejection::ShareGone { name: name.into() });
        assert_eq!(apply(&db, share(1, "docs")), Ok(()));
        assert_eq!(apply(&db, share(2, "media")), Ok(()));

        // 없는 공유 폴더는 붙이지 못한다.
        assert_eq!(
            apply(&db, create(Kind::Vm, 10, "a", vm(&["nope"]))),
            gone("nope")
        );
        assert_eq!(apply(&db, create(Kind::Vm, 10, "a", vm(&["docs"]))), Ok(()));
        // 붙인 VM이 있으면 지우기를 시작하지 못한다. 다른 상태 쓰기는 된다.
        let begin = json!({ "ready": true, "deleting": true });
        assert_eq!(
            apply(&db, status(1, begin.clone())),
            Err(Rejection::InUse {
                kind: Kind::Vm,
                field: "share".into(),
                value: "docs".into(),
                holder: Uuid::from_u128(10),
            })
        );
        assert_eq!(apply(&db, status(1, json!({ "ready": true }))), Ok(()));
        // 지우기를 시작한 공유 폴더는 새로 붙이지 못한다.
        assert_eq!(apply(&db, status(2, begin.clone())), Ok(()));
        assert_eq!(
            apply(&db, update(10, vm(&["docs", "media"]))),
            gone("media")
        );
        assert_eq!(
            apply(&db, create(Kind::Vm, 11, "b", vm(&["media"]))),
            gone("media")
        );
        // 이미 붙인 것은 다른 칸을 바꿀 때 다시 보지 않는다. 떼면 지울 수 있다.
        assert_eq!(apply(&db, update(10, vm(&["docs"]))), Ok(()));
        assert_eq!(apply(&db, update(10, vm(&[]))), Ok(()));
        // 스펙에서 떼어도 도는 QEMU가 쓰는 동안은 지우지 못한다.
        let hardware = |hardware| Command::UpdateStatus {
            kind: Kind::Vm,
            id: Uuid::from_u128(10),
            status: json!({ "hardware": hardware }),
        };
        assert_eq!(apply(&db, hardware(vm(&["docs"]))), Ok(()));
        assert!(apply(&db, status(1, begin.clone())).is_err());
        assert_eq!(apply(&db, hardware(Value::Null)), Ok(()));
        assert_eq!(apply(&db, status(1, begin.clone())), Ok(()));
        assert_eq!(apply(&db, status(1, begin)), Ok(()));
    }
}
