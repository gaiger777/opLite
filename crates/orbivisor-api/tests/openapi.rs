//! API 문서(OpenAPI)

mod common;

use common::Env;
use reqwest::StatusCode;

#[tokio::test]
async fn openapi_document_is_served_without_login() {
    let env = Env::start().await;
    let (status, doc) = env.anonymous().get("/openapi.json").await;
    assert_eq!(status, StatusCode::OK);
    let paths = doc["paths"].as_object().unwrap();
    for path in [
        "/auth/login",
        "/auth/realms",
        "/realms",
        "/realms/{key}",
        "/realms/{key}/actions/test",
        "/remotes",
        "/remotes/probe",
        "/remotes/{key}",
        "/remotes/{key}/actions/refresh",
        "/version",
        "/health",
        "/cluster/api-endpoints",
        "/settings",
        "/subscription",
        "/telemetry/preview",
        "/telemetry/reset-id",
        "/nodes/{key}/updates/refresh",
        "/nodes/{key}/upgrade",
        "/nodes/{key}/os-patches",
        "/nodes/{key}/os-patches/check",
        "/nodes/{key}/drain",
        "/nodes/{key}/fence",
        "/nodes/{key}/fence-test",
        "/nodes/{key}/hardware",
        "/nodes/{key}/power",
        "/nodes/{key}/hardware-settings",
        "/nodes/{key}/hardware-settings/test",
        "/ai/settings",
        "/ai/settings/test",
        "/ai/disclosure",
        "/ai/conversations",
        "/ai/conversations/{id}",
        "/ai/conversations/{id}/sent",
        "/ai/conversations/{id}/messages",
        "/ai/conversations/{id}/stream",
        "/ai/conversations/{id}/cancel",
        "/ai/usage",
        "/nodes/{key}/metrics",
        "/nodes/{key}/disks",
        "/ceph",
        "/ceph/status",
        "/ceph/mons",
        "/ceph/mgrs",
        "/ceph/osds",
        "/ceph/pools",
        "/ceph/clients",
        "/san/prepare",
        "/san/scan",
        "/san/volume-groups",
        "/san/volume-groups/{pool}/grow",
        "/san/volume-groups/{pool}/luns",
        "/san/volume-groups/{pool}/accept-paths",
        "/metrics/nodes",
        "/metrics/cluster",
        "/metrics",
        "/nodes/{key}/metrics/history",
        "/vms/{key}/metrics/history",
        "/storage-pools/{key}/metrics/history",
        "/alert-rules",
        "/alert-rules/{key}",
        "/alerts",
        "/alerts/history",
        "/notification-targets",
        "/notification-targets/{key}",
        "/notification-targets/{key}/test",
        "/vms/{key}/metrics",
        "/vms",
        "/vms/{key}",
        "/vms/{key}/actions/{action}",
        "/vms/{key}/console",
        "/volumes/import",
        "/volumes/import/check",
        "/volumes/download",
        "/volumes/{key}/resize",
        "/volumes/{key}/flatten",
        "/volumes/{key}/reclaim",
        "/vms/{key}/template",
        "/image-catalog",
        "/image-catalog/{id}",
        "/image-catalog/{id}/download",
        "/snapshots",
        "/vms/{key}/snapshots",
        "/vms/{key}/snapshots/{name}",
        "/vms/{key}/snapshots/{name}/revert",
        "/vms/{key}/clone",
        "/vms/{key}/migrate",
        "/vms/{key}/cdrom",
        "/vms/{key}/ha",
        "/vms/{key}/ft",
        "/vms/{key}/ft/pause",
        "/vms/{key}/ft/resume",
        "/vms/{key}/ft/take-over",
        "/vms/{key}/ft/test-failover",
        "/vms/{key}/backups",
        "/backups",
        "/backups/{key}",
        "/backups/{key}/restore",
        "/backups/receive",
        "/backups/{key}/files/{file}",
        "/backups/{key}/actions/complete",
        "/backups/{key}/actions/replicate",
        "/backup-jobs",
        "/backup-jobs/{key}",
        "/backup-jobs/{key}/run",
        "/ha-groups",
        "/ha-groups/{key}",
        "/placement-rules",
        "/placement-rules/{key}",
        "/gpu-pools",
        "/gpu-pools/{key}",
        "/gpus",
        "/nodes/{key}/gpu-check",
        "/node-groups",
        "/node-groups/{key}",
        "/metrics/gpu/{key}/{address}",
        "/metrics/vm-gpu/{key}",
        "/load-balancers/{key}/metrics",
        "/metrics/load-balancers",
        "/vms/{key}/move",
        "/placement",
        "/topology/physical",
        "/capacity",
        "/fleet/summary",
        "/fleet/inventory",
        "/fleet",
        "/fleet/clusters/{cluster}",
        "/fleet/search",
        "/placement/recommendations",
        "/placement/recommendations/{id}/apply",
        "/vm-imports",
        "/vm-imports/{key}",
        "/vm-imports/{key}/run",
        "/vm-imports/ova",
        "/vm-imports/ova/check",
        "/vm-imports/esxi",
        "/vm-imports/esxi/browse",
        "/watch",
    ] {
        assert!(paths.contains_key(path), "{path} is not documented");
    }
    // 풀은 `shared`만 바꾼다.
    assert_eq!(
        doc["paths"]["/storage-pools/{key}"]["patch"]["requestBody"]["content"]["application/json"]
            ["schema"]["$ref"],
        "#/components/schemas/PoolPatch"
    );
    // 리소스 종류마다 따로 스키마가 생긴다.
    assert_eq!(
        doc["paths"]["/vms"]["post"]["responses"]["201"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Resource_VmSpec_VmStatus"
    );
    // 계획 94-7: GPU 풀·노드 그룹·GPU 표·점검·미리 보기 스키마
    for schema in [
        "Resource_GpuPoolSpec_GpuPoolStatus",
        "Resource_NodeGroupSpec_NodeGroupStatus",
        "GpuList",
        "GpuCheckReply",
        "GpuPoolPreview",
        "GpuBind",
        // 같은 이름의 저장소·HA 검사 스키마와 겹치지 않게(계획 94-7)
        "GpuPoolCapacity",
        "GpuCheckState",
    ] {
        assert!(doc["components"]["schemas"][schema].is_object(), "{schema}");
    }
    // 계획 108: 복구 시험의 상태·신뢰도는 노드 검사의 `CheckState`·흐름 제안의 `Confidence`를 덮지 않는다.
    for schema in ["RecoveryCheckState", "PointConfidence"] {
        assert!(doc["components"]["schemas"][schema].is_object(), "{schema}");
    }
    for (schema, value) in [("CheckState", "degraded"), ("Confidence", "high")] {
        let values = doc["components"]["schemas"][schema]["enum"].to_string();
        assert!(values.contains(value), "{schema}: {values}");
    }
    assert!(doc["components"]["schemas"]["Resource_TaskSpec_TaskStatus"].is_object());
    assert!(doc["components"]["schemas"]["Resource_SnapshotSpec_SnapshotStatus"].is_object());
    assert!(doc["components"]["schemas"]["Resource_BackupSpec_BackupStatus"].is_object());
    assert!(doc["components"]["schemas"]["Resource_BackupJobSpec_BackupJobStatus"].is_object());
    assert!(doc["components"]["schemas"]["Resource_VmImportSpec_VmImportStatus"].is_object());
    assert!(doc["components"]["schemas"]["Resource_SettingsSpec_SettingsStatus"].is_object());
    assert_eq!(
        doc["paths"]["/settings"]["patch"]["requestBody"]["content"]["application/json"]["schema"]
            ["$ref"],
        "#/components/schemas/SettingsPatch"
    );
    // 영역 응답에는 서비스 계정 비밀번호가 없고 있는지만 보인다. 영역 목록은 로그인 전에 읽는다.
    let ldap_view = &doc["components"]["schemas"]["LdapRealmView"]["properties"];
    assert!(ldap_view["bind_password"].is_null(), "{ldap_view}");
    assert!(ldap_view["has_bind_password"].is_object(), "{ldap_view}");
    let oidc_view = &doc["components"]["schemas"]["OidcRealmView"]["properties"];
    assert!(oidc_view["client_secret"].is_null(), "{oidc_view}");
    assert!(oidc_view["has_client_secret"].is_object(), "{oidc_view}");
    // 펜싱 응답에도 BMC 비밀번호가 없다.
    for view in ["IpmiFenceView", "RedfishFenceView"] {
        let props = &doc["components"]["schemas"][view]["properties"];
        assert!(props["password"].is_null(), "{props}");
        assert!(props["has_password"].is_object(), "{props}");
    }
    assert_eq!(
        doc["paths"]["/auth/realms"]["get"]["security"],
        serde_json::json!([{}])
    );
    // 구독 키 문자열은 설정 스키마에 없고, 상태만 따로 보인다.
    assert!(
        doc["components"]["schemas"]["SettingsSpec"]["properties"]["subscription"].is_null(),
        "{}",
        doc["components"]["schemas"]["SettingsSpec"]
    );
    assert_eq!(
        doc["paths"]["/subscription"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]
            ["$ref"],
        "#/components/schemas/SubscriptionInfo"
    );
    let info = &doc["components"]["schemas"]["SubscriptionInfo"];
    assert_eq!(
        info["required"],
        serde_json::json!(["state", "used_nodes"]),
        "{info}"
    );
    // 텔레메트리 설정·상태와 미리 보기 보고
    assert_eq!(
        doc["components"]["schemas"]["SettingsSpec"]["properties"]["telemetry"]["$ref"],
        "#/components/schemas/TelemetrySettings"
    );
    assert_eq!(
        doc["components"]["schemas"]["SettingsStatus"]["properties"]["telemetry"]["$ref"],
        "#/components/schemas/TelemetryStatus"
    );
    assert_eq!(
        doc["paths"]["/telemetry/preview"]["get"]["responses"]["200"]["content"]["application/json"]
            ["schema"]["$ref"],
        "#/components/schemas/TelemetryReport"
    );
    assert!(
        doc["components"]["schemas"]["SettingsPatch"]["properties"]["telemetry"].is_object(),
        "{}",
        doc["components"]["schemas"]["SettingsPatch"]
    );
    // 원격 상태의 노드·VM 수는 텔레메트리 보고의 것과 이름이 겹치지 않는다.
    let schemas = &doc["components"]["schemas"];
    let remote_status = &schemas["RemoteStatus"]["properties"];
    assert!(
        remote_status["nodes"]
            .to_string()
            .contains("RemoteNodeCounts"),
        "{remote_status}"
    );
    assert!(
        remote_status["vms"].to_string().contains("RemoteVmCounts"),
        "{remote_status}"
    );
    assert!(schemas["RemoteNodeCounts"]["properties"]["online"].is_object());
    assert!(schemas["RemoteVmCounts"]["properties"]["ha"].is_null());
    assert!(schemas["NodeCounts"]["properties"]["witness"].is_object());
    // 백업 작업의 VM 고르기는 세 객체 중 하나다.
    let selector = &doc["components"]["schemas"]["VmSelector"]["oneOf"];
    assert_eq!(selector.as_array().map(Vec::len), Some(3), "{selector}");
    // 마이그레이션 상태는 없으면 빼고 쓰므로 선택 필드다(null도 기본값도 아니다).
    let vm_status = &doc["components"]["schemas"]["VmStatus"];
    assert_eq!(
        vm_status["properties"]["migration"],
        serde_json::json!({
            "$ref": "#/components/schemas/MigrationStatus",
            "description": "진행 중인 라이브 마이그레이션. 원본 노드의 마이그레이션 Task가 쓰고 지운다."
        })
    );
    assert!(
        !vm_status["required"]
            .as_array()
            .is_some_and(|r| r.contains(&"migration".into())),
        "{vm_status}"
    );
    // 변수 파일을 가진 노드도 없으면 빼고 쓰는 선택 필드다.
    assert_eq!(
        vm_status["properties"]["firmware_node"]["format"], "uuid",
        "{vm_status}"
    );
    assert!(
        !vm_status["required"]
            .as_array()
            .is_some_and(|r| r.contains(&"firmware_node".into())),
        "{vm_status}"
    );
    let schemes = &doc["components"]["securitySchemes"];
    assert_eq!(schemes["token"]["scheme"], "bearer");
    assert_eq!(schemes["session"]["name"], "orbivisor_session");
    // 경로는 /api/v1 아래에 있다.
    assert_eq!(doc["servers"][0]["url"], "/api/v1");
    // 업로드 본문은 바이트 배열이 아니라 바이너리 파일이다.
    let body = &doc["paths"]["/volumes/import"]["post"]["requestBody"]["content"]["application/octet-stream"]
        ["schema"];
    let schema = match body["$ref"].as_str() {
        Some(r) => &doc["components"]["schemas"][r.trim_start_matches("#/components/schemas/")],
        None => body,
    };
    assert_eq!(schema["format"], "binary", "{body}");
    // 헬스 체크는 인증 없이 부르고 503도 같은 모양이다.
    let health = &doc["paths"]["/health"]["get"];
    assert_eq!(health["security"], serde_json::json!([{}]));
    assert_eq!(
        health["responses"]["503"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Health"
    );
    // 로그인하지 않으면 `status`·`failed`만 오므로 나머지는 선택 필드다.
    assert_eq!(
        doc["components"]["schemas"]["Health"]["required"],
        serde_json::json!(["status", "failed"])
    );
    // 로그인은 인증 없이 부른다.
    assert_eq!(
        doc["paths"]["/auth/login"]["post"]["security"],
        serde_json::json!([{}])
    );
    // 로그아웃도 인증 없이 부를 수 있고, 쿠키를 지우는 헤더를 알린다.
    let logout = &doc["paths"]["/auth/logout"]["post"];
    assert_eq!(logout["security"], serde_json::json!([{}]));
    assert!(logout["responses"]["204"]["headers"]["set-cookie"].is_object());
    // 모든 참조(`$ref`)가 문서 안에 있다(웹 UI의 타입 생성이 실패하지 않게).
    let mut refs = Vec::new();
    collect_refs(&doc, &mut refs);
    assert!(!refs.is_empty());
    for r in refs {
        let target = r
            .strip_prefix('#')
            .unwrap_or_else(|| panic!("external ref {r}"));
        assert!(doc.pointer(target).is_some(), "dangling ref {r}");
    }
    // 웹 UI가 타입을 만드는 문서(`orbivisor-api-openapi`)와 서버가 주는 문서가 같다.
    assert_eq!(doc, serde_json::to_value(orbivisor_api::openapi()).unwrap());
}

fn collect_refs<'a>(value: &'a serde_json::Value, out: &mut Vec<&'a str>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, v) in map {
                match (key.as_str(), v.as_str()) {
                    ("$ref", Some(r)) => out.push(r),
                    _ => collect_refs(v, out),
                }
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

/// utoipa는 이름이 같은 자료형을 말없이 덮어써 다른 API의 문서를 틀리게 한다. 겹치면 `schema(as = …)`로 나눈다.
#[test]
fn schema_names_are_unique() {
    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in ["orbivisor-types", "orbivisor-api"] {
        sources(&crates.join(name).join("src"), &mut files);
    }
    let mut seen = std::collections::BTreeMap::<String, Vec<String>>::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        // 자료형 앞의 속성은 빈 줄이나 앞 항목의 끝에서 시작한다.
        let mut attributes = String::new();
        for line in text.lines() {
            let mut words = line.split_whitespace().skip_while(|w| w.starts_with("pub"));
            let kind = words.next().unwrap_or("");
            if matches!(kind, "struct" | "enum") && attributes.contains("ToSchema") {
                let own = words.next().unwrap_or("");
                let given = attributes.split_once("schema(as = ").map(|(_, rest)| rest);
                let name = given.unwrap_or(own);
                let end = name.find(|c: char| !c.is_alphanumeric() && c != '_');
                let name = &name[..end.unwrap_or(name.len())];
                let at = file.strip_prefix(&crates).unwrap().display().to_string();
                seen.entry(name.to_string()).or_default().push(at);
            }
            let ends = line.trim().is_empty() || line.starts_with('}') || kind == "struct";
            match ends || kind == "enum" {
                true => attributes.clear(),
                false => attributes.push_str(line),
            }
        }
    }
    assert!(seen.len() > 1000, "the scan misses types: {}", seen.len());
    seen.retain(|_, at| at.len() > 1);
    assert!(seen.is_empty(), "same schema name twice: {seen:#?}");
}
