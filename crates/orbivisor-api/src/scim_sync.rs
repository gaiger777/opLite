//! SCIM으로 프로비저닝한 사용자의 권한(계획 193 설계 §3·§5). 멤버십은 사용자 기록에 있고, 외부 그룹 이름과 역할은 거기서 끌어낸
//! 값이다. 멤버십·그룹 이름·역할 매핑이 바뀌면 그 요청에서 다시 끌어내고, 중간에 끊긴 것은 리더의 정리 작업이 맞춘다.

use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::auth::{Role, ScimGroup, ScimGroupSpec, User, UserSpec};
use orbivisor_types::realm::{Realm, RealmSpec};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// SCIM을 켠 영역에 들어올 수 없는 사용자(403 `not_provisioned`)
pub(crate) fn not_provisioned(name: &str, why: &str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "not_provisioned",
        format!("{name} {why}"),
    )
}

/// 영역의 그룹(만든 순서)
pub(crate) fn groups_of(cluster: &Cluster, realm: Uuid) -> Result<Vec<ScimGroup>, ClusterError> {
    let mut groups: Vec<ScimGroup> = cluster
        .list::<ScimGroupSpec>()?
        .1
        .into_iter()
        .filter(|g| g.spec.realm == realm)
        .collect();
    groups.sort_by_key(|g| g.id);
    Ok(groups)
}

/// 역할 매핑과 로컬 그룹이 이 그룹을 부르는 이름: 표시 이름과 IdP의 id(Entra ID면 개체 ID)
pub(crate) fn aliases(group: &ScimGroupSpec) -> impl Iterator<Item = &str> {
    std::iter::once(group.display_name.as_str()).chain(group.external_id.as_deref())
}

/// 그룹마다 쓰는 이름들. 두 그룹이 같은 이름을 쓰면 먼저 만든 쪽만 그 이름을 쓴다: 매핑된 그룹과 이름이 같은 그룹을 새로 만들어 그
/// 역할을 얻지 못하게 한다(만들 때도 막지만 두 노드가 함께 만들 수 있다). 비교는 역할 매핑과 같다(`same_group`: 앞뒤 공백과 ASCII
/// 대소문자를 무시한다).
pub(crate) struct GroupNames(HashMap<Uuid, Vec<String>>);

impl GroupNames {
    /// `groups`는 [`groups_of`]다(만든 순서).
    pub(crate) fn new(groups: &[ScimGroup]) -> Self {
        let mut taken = HashSet::new();
        Self(
            groups
                .iter()
                .map(|g| {
                    let names = aliases(&g.spec)
                        .map(str::trim)
                        .filter(|a| taken.insert(a.to_ascii_lowercase()));
                    (g.id, names.map(str::to_string).collect())
                })
                .collect(),
        )
    }

    /// 이 그룹들에 든 사용자의 외부 그룹 이름들과 역할
    fn derive(&self, realm: &RealmSpec, member_of: &[Uuid]) -> (Vec<String>, Role) {
        let mut names: Vec<String> = member_of
            .iter()
            .filter_map(|id| self.0.get(id))
            .flatten()
            .cloned()
            .collect();
        names.sort();
        let role = realm.roles.role_for(&names).unwrap_or(Role::None);
        (names, role)
    }
}

/// 사용자 기록의 끌어낸 칸을 맞춘다. 역할이 바뀌면 옛 세션을 끊는다(로그인·관리자의 역할 바꾸기와 같다).
pub(crate) fn settle(realm: &RealmSpec, groups: &GroupNames, user: &mut UserSpec) {
    let Some(scim) = &mut user.scim else { return };
    scim.groups.retain(|id| groups.0.contains_key(id));
    scim.groups.sort();
    scim.groups.dedup();
    let (names, role) = groups.derive(realm, &scim.groups);
    user.external_groups = names;
    if user.role != role {
        user.role = role;
        user.session_epoch += 1;
    }
}

/// SCIM이 이 사용자의 역할을 정하는가(영역의 SCIM이 켜져 있고 IdP가 넣은 사용자)
pub(crate) fn manages(cluster: &Cluster, user: &UserSpec) -> Result<bool, ClusterError> {
    let (Some(realm), Some(_)) = (&user.realm, &user.scim) else {
        return Ok(false);
    };
    let realm = cluster.get_by_name::<RealmSpec>(realm)?;
    Ok(realm.is_some_and(|r| r.spec.scim.is_some()))
}

/// 영역의 SCIM 사용자
pub(crate) fn users_of(cluster: &Cluster, realm: &str) -> Result<Vec<User>, ClusterError> {
    let mut users = cluster.list::<UserSpec>()?.1;
    users.retain(|u| u.spec.scim.is_some() && u.spec.realm.as_deref() == Some(realm));
    Ok(users)
}

/// 사용자 하나를 읽고 고쳐 쓴다. `change`가 None을 돌려주면 그만둔다(없는 사용자도 None). 바뀐 것이 없으면 쓰지 않는다. 쓰기 앞에
/// 끌어낸 칸을 맞춘다.
pub(crate) async fn change_user<E: From<ClusterError>>(
    cluster: &Cluster,
    realm: &Realm,
    id: Uuid,
    mut change: impl FnMut(&mut UserSpec) -> Result<(), E>,
) -> Result<Option<User>, E> {
    let mut tries = 0;
    loop {
        let Some(user) = cluster.get::<UserSpec>(id)? else {
            return Ok(None);
        };
        // 다시 읽는다: 그사이 그룹 이름이나 역할 매핑이 바뀌었을 수 있다.
        let stored = cluster.get::<RealmSpec>(realm.id)?;
        let spec = stored.as_ref().map_or(&realm.spec, |r| &r.spec);
        let groups = GroupNames::new(&groups_of(cluster, realm.id)?);
        let mut new = user.spec.clone();
        change(&mut new)?;
        settle(spec, &groups, &mut new);
        if new == user.spec {
            return Ok(Some(user));
        }
        match cluster
            .update_spec(user.id, Some(user.revision), user.labels.clone(), &new)
            .await
        {
            Ok(revision) => {
                return Ok(Some(User {
                    revision,
                    spec: new,
                    ..user
                }));
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) if tries < 10 => {
                tries += 1;
            }
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
}

/// 영역의 모든 SCIM 사용자의 끌어낸 칸을 맞춘다. 역할 매핑이나 그룹 이름이 바뀌었을 때 부른다.
pub(crate) async fn settle_all(cluster: &Cluster, realm: Uuid) -> Result<(), ClusterError> {
    let Some(realm) = cluster.get::<RealmSpec>(realm)? else {
        return Ok(());
    };
    if realm.spec.scim.is_none() {
        return Ok(());
    }
    let groups = GroupNames::new(&groups_of(cluster, realm.id)?);
    for (i, user) in users_of(cluster, &realm.name)?.into_iter().enumerate() {
        // 사용자가 많아도 실행기를 오래 쥐지 않는다.
        if i % 100 == 99 {
            tokio::task::yield_now().await;
        }
        let mut spec = user.spec.clone();
        settle(&realm.spec, &groups, &mut spec);
        if spec != user.spec {
            change_user::<ClusterError>(cluster, &realm, user.id, |_| Ok(())).await?;
        }
    }
    Ok(())
}

/// SCIM을 켠 영역의 로그인: IdP가 넣은 사용자만 들어온다. 그룹과 역할은 SCIM이 정한 그대로다. 처음 로그인하면 IdP의 사용자
/// (`subject`)에 묶는다.
pub(crate) async fn login(
    state: &AppState,
    realm: &Realm,
    name: &str,
    subject: &str,
) -> Result<User, ApiError> {
    let missing = || not_provisioned(name, "is not provisioned by the identity provider");
    let user = state
        .cluster
        .get_by_name::<UserSpec>(name)?
        .ok_or_else(missing)?;
    change_user::<ApiError>(&state.cluster, realm, user.id, |spec| match &spec.scim {
        None => Err(missing()),
        Some(scim) if !scim.active => Err(not_provisioned(
            name,
            "is turned off at the identity provider",
        )),
        Some(_) => match &spec.subject {
            Some(s) if s != subject => Err(crate::users::subject_mismatch(name)),
            _ => {
                spec.subject = Some(subject.into());
                Ok(())
            }
        },
    })
    .await?
    .ok_or_else(missing)
}

/// 리더의 정리 작업: 끌어낸 칸을 맞추고(요청이 중간에 끊긴 것), 지운 영역의 그룹을 지운다.
pub(crate) async fn upkeep(cluster: &Cluster) {
    let swept = async {
        // 그룹을 먼저 읽는다: 영역이 있을 때만 만들어지므로 뒤에 읽은 영역 목록에 없으면 그사이 지운 것이다.
        let groups = cluster.list::<ScimGroupSpec>()?.1;
        let realms = cluster.list::<RealmSpec>()?.1;
        for realm in &realms {
            settle_all(cluster, realm.id).await?;
        }
        for group in groups {
            if realms.iter().all(|r| r.id != group.spec.realm) {
                cluster.delete::<ScimGroupSpec>(group.id, None).await?;
            }
        }
        Ok::<_, ClusterError>(())
    };
    if let Err(e) = swept.await {
        tracing::warn!(error = %e, "provisioned users not checked; trying again later");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::auth::ScimUser;
    use orbivisor_types::realm::{GroupRole, RoleMapping};
    use orbivisor_types::resource::Resource;

    fn realm() -> RealmSpec {
        serde_json::from_value(serde_json::json!({
            "backend": { "kind": "saml", "idp_entity_id": "idp", "sso_url": "https://idp/sso" },
        }))
        .map(|mut r: RealmSpec| {
            r.roles = RoleMapping {
                groups: vec![
                    GroupRole {
                        group: "Admins".into(),
                        role: Role::Admin,
                    },
                    GroupRole {
                        group: "id-ops".into(),
                        role: Role::Operator,
                    },
                ],
                default: None,
            };
            r
        })
        .unwrap()
    }

    fn group(name: &str, external: Option<&str>) -> ScimGroup {
        Resource::new(
            Uuid::now_v7().to_string(),
            ScimGroupSpec {
                realm: Uuid::nil(),
                display_name: name.into(),
                external_id: external.map(str::to_string),
            },
        )
    }

    fn user(groups: Vec<Uuid>) -> UserSpec {
        UserSpec {
            password_hash: String::new(),
            role: Role::None,
            session_epoch: 3,
            realm: Some("corp".into()),
            subject: None,
            external_groups: Vec::new(),
            password: Default::default(),
            scim: Some(ScimUser {
                active: true,
                external_id: None,
                display_name: None,
                given_name: None,
                family_name: None,
                email: None,
                groups,
            }),
        }
    }

    #[test]
    fn role_and_groups_follow_the_membership() {
        let mut groups = [group("admins ", None), group("Ops", Some("ID-OPS"))];
        groups.sort_by_key(|g| g.id);
        let id = |n: &str| groups.iter().find(|g| g.spec.display_name == n).unwrap().id;
        let (admins, ops) = (id("admins "), id("Ops"));

        let mut u = user(vec![ops]);
        settle(&realm(), &GroupNames::new(&groups), &mut u);
        assert_eq!((u.role, u.session_epoch), (Role::Operator, 4));
        assert_eq!(u.external_groups, ["ID-OPS", "Ops"]);
        // 다시 해도 그대로다.
        let same = u.clone();
        settle(&realm(), &GroupNames::new(&groups), &mut u);
        assert_eq!(u, same);

        u.scim.as_mut().unwrap().groups = vec![ops, admins, ops, Uuid::now_v7()];
        settle(&realm(), &GroupNames::new(&groups), &mut u);
        assert_eq!((u.role, u.session_epoch), (Role::Admin, 5));
        assert_eq!(
            u.scim.as_ref().unwrap().groups.len(),
            2,
            "없는 그룹과 겹침은 뺀다"
        );

        // 맞는 매핑이 없으면 역할이 없다(기본 역할이 있으면 그것).
        u.scim.as_mut().unwrap().groups.clear();
        settle(&realm(), &GroupNames::new(&groups), &mut u);
        assert_eq!((u.role, u.session_epoch), (Role::None, 6));
        assert!(u.external_groups.is_empty());
    }

    /// 매핑된 그룹의 이름이나 IdP id를 이름으로 쓴 다른 그룹은 그 역할을 얻지 못한다.
    #[test]
    fn a_later_group_cannot_take_a_name() {
        let groups = [
            group("Admins", None),
            group("Ops", Some("id-ops")),
            group(" ADMINS", Some("x")),
            group("ID-ops", None),
        ];
        assert!(groups.is_sorted_by_key(|g| g.id));
        let mut u = user(vec![groups[2].id, groups[3].id]);
        settle(&realm(), &GroupNames::new(&groups), &mut u);
        assert_eq!(u.role, Role::None);
        assert_eq!(u.external_groups, ["x"]);
    }
}
