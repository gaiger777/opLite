use super::*;

fn bytes(v: Value) -> Bytes {
    v.to_string().into()
}

fn user() -> ScimUser {
    ScimUser {
        active: true,
        external_id: Some("x1".into()),
        display_name: Some("Alice".into()),
        given_name: None,
        family_name: None,
        email: None,
        groups: Vec::new(),
    }
}

fn patched(ops: Value) -> Result<ScimUser, ScimError> {
    let mut u = user();
    let ops = operations(&bytes(json!({ "schemas": ["x"], "Operations": ops })))?;
    patch_user(&mut u, "alice@corp.example", &ops)?;
    Ok(u)
}

/// Entra ID와 Okta가 보내는 꼴 그대로
#[test]
fn patches_users_the_way_identity_providers_send_them() {
    // Entra: 대문자 op, 글로 적은 거짓
    let u = patched(json!([{ "op": "Replace", "path": "active", "value": "False" }])).unwrap();
    assert!(!u.active);
    // Okta: path 없는 값 묶음
    let u = patched(json!([{ "op": "replace", "value": { "active": false } }])).unwrap();
    assert!(!u.active);
    // Entra: 값 묶음 안의 점 경로와 스키마 이름, 두지 않는 속성
    let u = patched(json!([
        { "op": "Add", "path": "name.givenName", "value": "A" },
        { "op": "Replace", "value": {
            "urn:ietf:params:scim:schemas:core:2.0:User:displayName": "B",
            "name.familyName": "C",
            "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:department": "D",
        } },
        { "op": "Replace", "path": "emails[type eq \"work\"].value", "value": "a@b.example" },
        { "op": "Replace", "path": "emails[type eq \"home\"].value", "value": "h@b.example" },
        { "op": "Remove", "path": "externalId" },
        { "op": "Remove", "path": "active" },
        { "op": "replace", "path": "userName", "value": "ALICE@corp.example" },
    ]))
    .unwrap();
    assert_eq!(
        u,
        ScimUser {
            external_id: None,
            display_name: Some("B".into()),
            given_name: Some("A".into()),
            family_name: Some("C".into()),
            email: Some("a@b.example".into()),
            ..user()
        }
    );
}

#[test]
fn refuses_bad_patches() {
    let kind = |ops: Value| patched(ops).unwrap_err().kind;
    assert_eq!(
        kind(json!([{ "op": "replace", "path": "userName", "value": "bob" }])),
        Some("mutability")
    );
    assert_eq!(
        kind(json!([{ "op": "replace", "path": "active", "value": "no" }])),
        Some("invalidValue")
    );
    assert_eq!(
        kind(json!([{ "op": "replace", "path": "displayName", "value": "a\nb" }])),
        Some("invalidValue")
    );
    assert_eq!(
        kind(json!([{ "op": "replace", "path": "displayName", "value": "x".repeat(257) }])),
        Some("invalidValue")
    );
    assert_eq!(
        kind(json!([{ "op": "move", "path": "active" }])),
        Some("invalidSyntax")
    );
    assert_eq!(kind(json!([{ "op": "remove" }])), Some("noTarget"));
    assert_eq!(
        kind(json!([{ "op": "add", "value": true }])),
        Some("invalidValue")
    );
    assert_eq!(kind(json!({})), Some("invalidSyntax"));
    assert!(operations(&Bytes::from_static(b"[]")).is_err());
}

#[test]
fn chooses_one_email() {
    let one = |v: Value| email(&v).unwrap();
    assert_eq!(
        one(json!([{ "value": "h", "type": "home" }, { "value": "w", "type": "work" }])).as_deref(),
        Some("w")
    );
    assert_eq!(
        one(json!([{ "value": "w", "type": "work" }, { "value": "p", "primary": true }]))
            .as_deref(),
        Some("p")
    );
    assert_eq!(one(json!([{ "value": "h" }])).as_deref(), Some("h"));
    assert_eq!(one(json!([])), None);
    assert!(email(&json!("a@b")).is_err());
}

#[test]
fn reads_group_changes() {
    let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let change = |ops: Value| {
        operations(&bytes(json!({ "Operations": ops })))
            .and_then(|ops| GroupChange::from_patch(&ops))
    };
    let members = |ops: Value| change(ops).unwrap().members;
    let list = json!([{ "value": a }, { "$ref": null, "value": b.to_string() }]);
    assert_eq!(
        members(json!([{ "op": "Add", "path": "members", "value": list }])),
        [Members::Add(vec![a, b])]
    );
    assert_eq!(
        members(json!([{ "op": "add", "value": { "members": [{ "value": a }] } }])),
        [Members::Add(vec![a])]
    );
    assert_eq!(
        members(json!([{ "op": "replace", "path": "members", "value": [] }])),
        [Members::Set(vec![])]
    );
    assert_eq!(
        members(json!([{ "op": "remove", "path": format!("members[value eq \"{a}\"]") }])),
        [Members::Remove(vec![a])]
    );
    // Entra의 옛 꼴: 뺄 멤버를 값으로. 값이 없으면 모두다.
    assert_eq!(
        members(json!([{ "op": "Remove", "path": "members", "value": [{ "value": a }] }])),
        [Members::Remove(vec![a])]
    );
    assert_eq!(
        members(json!([{ "op": "remove", "path": "members" }])),
        [Members::Set(vec![])]
    );
    // Okta의 이름 바꾸기
    let c =
        change(json!([{ "op": "replace", "value": { "id": a, "displayName": "Ops" } }])).unwrap();
    assert_eq!(
        (c.display_name.as_deref(), c.members.len()),
        (Some("Ops"), 0)
    );

    // 값이 비었다고 모두 빼지 않는다: 잘못 적은 고르기와 멤버는 거절한다.
    for bad in [
        json!([{ "op": "remove", "path": "members[display eq \"x\"]" }]),
        json!([{ "op": "remove", "path": "members[value eq \"x\"]" }]),
        json!([{ "op": "add", "path": "members", "value": [{ "value": "bob" }] }]),
        json!([{ "op": "add", "path": "members", "value": ["bob"] }]),
        json!([{ "op": "replace", "path": "displayName", "value": " " }]),
        json!([{ "op": "remove", "path": "displayName" }]),
    ] {
        assert!(change(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn reads_filters() {
    let ok = |f: &str| conditions(f).unwrap();
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        ok("userName eq \"Al \\\"x\\\" and\""),
        [pair("username", "Al \"x\" and")]
    );
    assert_eq!(
        ok("id eq \"1\"  AND members eq \"2\" and active eq True"),
        [
            pair("id", "1"),
            pair("members", "2"),
            pair("active", "true")
        ]
    );
    assert_eq!(
        ok("urn:ietf:params:scim:schemas:core:2.0:User:externalId Eq \"é\""),
        [pair("externalid", "é")]
    );
    for bad in [
        "",
        "userName",
        "userName eq",
        "userName sw \"a\"",
        "userName eq a",
        "userName pr",
        "a eq \"1\" or b eq \"2\"",
        "a eq \"1\" and",
        "a eq \"1\" and ",
        "(a eq \"1\")",
        "a eq \"1",
        "not (a eq \"1\")",
    ] {
        assert_eq!(
            conditions(bad).unwrap_err().kind,
            Some("invalidFilter"),
            "{bad:?}"
        );
    }
}

/// 두 그룹이 같은 이름(표시 이름이든 IdP id든)을 쓰지 못한다.
#[test]
fn group_names_are_unique_across_names_and_ids() {
    let group = |name: &str, id: Option<&str>| -> ScimGroup {
        Resource::new(
            "g",
            ScimGroupSpec {
                realm: Uuid::nil(),
                display_name: name.into(),
                external_id: id.map(str::to_string),
            },
        )
    };
    let groups = [group("Admins", Some("id-1")), group("Ops", None)];
    let check = |name, id, this| check_names(&groups, this, &group(name, id).spec);
    assert!(check("Dev", Some("id-2"), None).is_ok());
    for (name, id) in [
        (" admins", None),
        ("ID-1", None),
        ("x", Some("ops")),
        ("x", Some("id-1")),
    ] {
        assert_eq!(
            check(name, id, None).unwrap_err().kind,
            Some("uniqueness"),
            "{name} {id:?}"
        );
    }
    // 자기 자신과는 부딪치지 않는다.
    assert!(check("ADMINS", Some("id-1"), Some(groups[0].id)).is_ok());
}
