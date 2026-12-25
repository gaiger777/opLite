import { http, HttpResponse } from "msw";
import { setupServer } from "msw/node";

import { emptyForecast } from "@/test/capacity";

/** 테스트에서 API 경로의 전체 URL */
export function apiUrl(path: string) {
  return `${window.location.origin}/api/v1${path}`;
}

/**
 * 테스트마다 `server.use(...)`로 API 응답을 정한다. 정하지 않은 요청은 실패한다. 다만 Task 목록은
 * 모든 화면 바깥의 Task 색인(`renderPage`)이 읽으므로 기본으로 빈 목록이다(`server.use`가 앞선다).
 * 구독 상태도 대시보드 배너가 읽으므로 기본으로 배너가 없는 상태(오래 남은 active)다. 관리 Ceph도 노드·풀
 * 화면이 읽으므로 기본으로 없다. 게스트 정보도 VM 요약이 읽으므로 기본으로 에이전트가 없다. 대시보드 위젯이 읽는
 * 클러스터 지표 모으기와 활성 경보도 기본으로 비어 있다. 내 권한(`/permissions/mine`)은 기본으로 없어(404)
 * 화면이 전역 역할로 본다. 폴더 목록도 기본으로 비어 있다. CPU 질의(계획 63)는 VM 폼·상세·노드·클러스터·설정 화면이
 * 읽으므로 기본으로 `host`·`max`만 있고 기준·카탈로그가 없는 클러스터다. NUMA 질의(계획 64)도 노드 화면이 읽으므로 기본으로
 * 토폴로지를 알린 노드가 없다. 라우터·유동 IP(계획 66)도 기본으로 없다. 부하 분산기·네트워크 옮기기(계획 67)와 경보 규칙도
 * 기본으로 없다(네트워크 목록·폴더·SDN 화면이 읽는다). 백업 저장소(계획 68)도 기본으로 없다(백업 표·VM 백업 탭·작업 폼이 읽는다).
 */
export const server = setupServer(
  // 계획 127: 로그인 경고문은 기본으로 없고(로그인 화면이 읽는다), 비밀번호 정책은 기본값(비밀번호 칸이 읽는다)
  http.get(apiUrl("/auth/login-notice"), () => HttpResponse.json({ text: "", require_ack: false })),
  http.get(apiUrl("/auth/password-policy"), () =>
    HttpResponse.json({
      min_length: 10,
      min_classes: 2,
      history: 5,
      max_age_days: 90,
      lockout_threshold: 5,
      lockout_minutes: 30,
    }),
  ),
  // 계획 161: 사용자의 화면 설정은 기본으로 비어 있다(로그인할 때 읽는다)
  http.get(apiUrl("/auth/preferences"), () => HttpResponse.json({ user: "", values: {} })),
  http.patch(apiUrl("/auth/preferences"), () => HttpResponse.json({ user: "", values: {} })),
  http.get(apiUrl("/permissions/mine"), () =>
    HttpResponse.json({ code: "not_found", message: "not found" }, { status: 404 }),
  ),
  http.get(apiUrl("/folders"), () => HttpResponse.json({ revision: 1, items: [] })),
  http.get(apiUrl("/tasks"), () => HttpResponse.json({ revision: 1, items: [] })),
  // 노드 2대 넘겨받기(계획 142)는 기본으로 꺼짐(노드 2대가 아님) — 설정의 정족수 카드가 읽는다
  http.get(apiUrl("/cluster/failover"), () => HttpResponse.json({ role: "off" })),
  // 설정은 기본으로 비어 있다(이미지 화면 등 — 계획 116)
  http.get(apiUrl("/settings"), () =>
    HttpResponse.json({
      id: "00000000-0000-0000-0000-000000000000",
      name: "cluster",
      revision: 1,
      labels: {},
      spec: { updates: { channel: "stable" } },
      status: {},
    }),
  ),
  // 이미지 화면(계획 116)이 읽는 카탈로그 닿음 — 기본으로 닿는다
  http.get(apiUrl("/image-catalog/reachability"), () =>
    HttpResponse.json({ reachable: true, offline: false }),
  ),
  http.get(apiUrl("/ceph"), () =>
    HttpResponse.json({ code: "not_found", message: "no Ceph cluster is set up" }, { status: 404 }),
  ),
  // 랙 배치(계획 131-2)는 기본으로 레이블을 쓰지 않는다(Ceph 상태 화면이 읽는다).
  http.get(apiUrl("/ceph/crush"), () => HttpResponse.json({ hosts: [], problems: [] })),
  // SDN(계획 65): 설정 전 클러스터의 `GET /sdn`(서버 `SdnView::new(None, …)` — `phase` 등 빈 칸은 빠지고 노드마다
  // chassis 행이 있지만 노드 이름은 테스트마다 다르므로 비운다). 네트워크 만들기 대화상자가 읽는다.
  http.get(apiUrl("/sdn"), () => HttpResponse.json({ centrals: [], chassis: [], tasks: [] })),
  // 라우터·유동 IP(계획 66): 없는 클러스터의 목록(서버 `RouterList`·`FloatingIpList` — `{revision, items}`). VM 상세
  // (SDN NIC의 유동 IP)와 보기들이 읽는다.
  http.get(apiUrl("/routers"), () => HttpResponse.json({ revision: 1, items: [] })),
  http.get(apiUrl("/floating-ips"), () => HttpResponse.json({ revision: 1, items: [] })),
  // 계획 67: 서버 `LoadBalancerList`·`NetworkMigrationList`·`AlertRuleList`(`{revision, items}`)
  http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 1, items: [] })),
  http.get(apiUrl("/network-migrations"), () => HttpResponse.json({ revision: 1, items: [] })),
  http.get(apiUrl("/alert-rules"), () => HttpResponse.json({ revision: 1, items: [] })),
  http.get(apiUrl("/backup-stores"), () => HttpResponse.json({ revision: 1, items: [] })),
  // 계획 107: 네트워크 영역(네트워크 목록·만들기가 읽는다) — 기본은 없음
  http.get(apiUrl("/network-zones"), () => HttpResponse.json({ revision: 1, items: [] })),
  // 계획 108: 복구 시험(백업 화면의 복구 시험 탭이 읽는다) — 기본은 없음
  http.get(apiUrl("/recovery-checks"), () => HttpResponse.json({ revision: 1, items: [] })),
  // 계획 118: 클러스터 업그레이드 목록·이동 입장 제어 보기
  http.get(apiUrl("/cluster-upgrades"), () => HttpResponse.json({ revision: 1, items: [] })),
  // 계획 152: 업데이트 묶음 — 기본은 없음
  http.get(apiUrl("/update-bundles"), () => HttpResponse.json({ key: true, items: [] })),
  http.get(apiUrl("/migrations"), () =>
    HttpResponse.json({
      settings: { send: 2, receive: 2, bandwidth_pct: 80 },
      limits: { send: 2, receive: 2, cluster: 1, pct: 80 },
      links: [],
      migrations: [],
    }),
  ),
  // 계획 90-9: 클러스터 사이 옮기기 목록(전체 클러스터 개요의 `in_doubt` 띠가 읽는다)
  http.get(apiUrl("/fleet/moves"), () => HttpResponse.json([])),
  http.get(apiUrl("/vms/:key/guest"), () => HttpResponse.json({ state: "no_agent" })),
  // CPU(계획 63): x86_64 노드 하나(카탈로그를 아직 알리지 않음), 기준 끔인 클러스터의 관리자 응답 모양이다. 기준이
  // 없으면 `cluster`에 `current`가 없다(리뷰 1 웹 #1 — 있으면 새 VM이 `cluster`로 시작한다). 다만 노드마다의 목록
  // (`/cpu/models`·`/vms/{key}/cpu`의 `nodes`)은 비워 두었다 — 노드 이름은 테스트마다 다르므로 "켤 수 없는 노드"를
  // 보는 테스트는 제 응답을 둔다(리뷰 2 웹 #6). `/nodes/{key}/cpu`의 `node`는 서버와 달리 경로 키를 그대로 돌려준다.
  http.get(apiUrl("/cpu/models"), () =>
    HttpResponse.json({
      arch: "x86_64",
      nodes: 1,
      models: [
        { name: "host", kind: "basic", usable: 1 },
        { name: "max", kind: "basic", usable: 1 },
        { name: "cluster", kind: "cluster", usable: 1 },
        { name: "x86-64-v2", kind: "level", usable: 0 },
        { name: "x86-64-v2-aes", kind: "level", usable: 0 },
        { name: "x86-64-v3", kind: "level", usable: 0 },
        { name: "x86-64-v4", kind: "level", usable: 0 },
      ],
    }),
  ),
  http.get(apiUrl("/cpu/flags"), () =>
    HttpResponse.json({ arch: "x86_64", nodes: 0, turn_on_restricted: true, flags: [] }),
  ),
  http.get(apiUrl("/cpu/baseline"), () =>
    HttpResponse.json({
      mode: "off",
      auto_flags: true,
      arches: [{ arch: "x86_64", pinned: false, cluster_vms: 0 }],
    }),
  ),
  http.get(apiUrl("/nodes/:key/cpu"), ({ params }) =>
    HttpResponse.json({ node: String(params.key), arch: "x86_64", models: [], flags: [] }),
  ),
  http.get(apiUrl("/vms/:key/cpu"), () =>
    HttpResponse.json({
      spec: { sockets: 1, cores: 1, model: "host" },
      resolved: { model: "host", source: "spec" },
      nodes: [],
    }),
  ),
  // NUMA(계획 64): 토폴로지를 알린 노드가 없는 클러스터(macOS·옛 노드와 같은 모양). 노드 화면·VM 폼이 읽는다.
  http.get(apiUrl("/topology/usage"), () => HttpResponse.json({ nodes: [] })),
  http.get(apiUrl("/nodes/:key/topology"), ({ params }) =>
    HttpResponse.json({ node: String(params.key), host_nodes: [], vms: [], warnings: [] }),
  ),
  http.get(apiUrl("/vms/:key/numa"), () =>
    HttpResponse.json({ spec: { policy: "shared" }, wanted: "none", nodes: [] }),
  ),
  http.get(apiUrl("/metrics/cluster"), () =>
    HttpResponse.json({
      tier: "raw5s",
      step_ms: 5000,
      start: 0,
      columns: {},
      nodes: [],
      node_count: 0,
      top: [],
      pools: [],
      unreachable: [],
      unsupported: [],
    }),
  ),
  // 홈의 노드·VM 사용(계획 80-5): 점이 없는 클러스터. 노드별 현황·VM별 사용량이 읽는다.
  http.get(apiUrl("/metrics/nodes"), () =>
    HttpResponse.json({ nodes: [], unreachable: [], unsupported: [] }),
  ),
  http.get(apiUrl("/metrics/vms"), () =>
    HttpResponse.json({ vms: [], total: 0, unreachable: [], unsupported: [] }),
  ),
  http.get(apiUrl("/alerts"), () =>
    HttpResponse.json({ alerts: [], unreachable: [], unsupported: [] }),
  ),
  // 보낸 알림 기록: 홈 "지난 24시간"(계획 115)과 경보 화면이 읽는다
  http.get(apiUrl("/alerts/history"), () =>
    HttpResponse.json({ records: [], truncated: false, unreachable: [], unsupported: [] }),
  ),
  // 운영자 대시보드(계획 75): 노드가 없는 클러스터의 물리 관계·용량. 홈과 지도가 읽는다.
  http.get(apiUrl("/topology/physical"), () => HttpResponse.json({ nodes: [], networks: [] })),
  http.get(apiUrl("/capacity"), () => {
    const cpu = {
      threads: 0,
      reserved: 0,
      dedicated_total: 0,
      dedicated_used: 0,
      vcpus_allocated: 0,
      vcpus_running: 0,
      vcpus_shared: 0,
    };
    const memory = { total_mib: 0, reserved_mib: 0, allocated_mib: 0 };
    const storage = { total_bytes: 0, used_bytes: 0, provisioned_bytes: 0, volumes: 0 };
    return HttpResponse.json({
      nodes: [],
      shared_pools: [],
      totals: { nodes: 0, cpu, memory, storage },
    });
  }),
  // 용량 예측·HA 대비(계획 81): 기록이 아직 없는 클러스터(모두 `insufficient_data`)와 리더가 아직 계산하지 않은 판정.
  // 홈의 용량 여유 위젯·노드 상세가 읽는다.
  http.get(apiUrl("/forecast"), () => HttpResponse.json(emptyForecast())),
  http.get(apiUrl("/ha/readiness"), () => HttpResponse.json({ stale: false })),
  http.get(apiUrl("/subscription"), () =>
    HttpResponse.json({
      state: "active",
      id: "sub-1",
      customer: "Example",
      level: "standard",
      nodes: 10,
      used_nodes: 1,
      expires_at: 4102444800,
    }),
  ),
  // 라이선스(계획 119): 노드 기준 키 하나(위 구독과 같은 것)
  http.get(apiUrl("/license"), () => HttpResponse.json(activeLicense())),
  // 사용량(계획 87): 기본은 계량이 없는 서버(옛 서버·섞인 판 — 404 `metering_unavailable`). VM 모니터 탭의 네트워크 차트 머리가 읽는다.
  http.get(apiUrl("/usage/*"), () =>
    HttpResponse.json(
      {
        code: "metering_unavailable",
        message: "usage metering starts once every node runs a version that meters usage",
      },
      { status: 404 },
    ),
  ),
  // 경보 규칙 작성기(만들기 개편 CX-7)는 rail에서 늘 "지금 평가"를 묻는다 — 기본은 대상이 없는 답.
  http.post(apiUrl("/alert-rules/-preview"), () =>
    HttpResponse.json({
      evaluator: "node",
      notes: [],
      truncated: false,
      unreachable: [],
      unsupported: [],
      subjects: [],
    }),
  ),
);

/** 노드 기준 키 하나가 유효한 라이선스 상태(계획 119) */
export function activeLicense() {
  return {
    state: "active",
    metric: "node",
    used: 1,
    entitled: 10,
    used_nodes: 1,
    used_cores: 16,
    customer: "Example",
    level: "standard",
    ends_at: 4102444800,
    join_blocked: false,
    updates_until: 4102444800,
    updates_blocked: false,
    keys: [
      {
        fingerprint: "0123456789ab",
        state: "active",
        id: "sub-1",
        customer: "Example",
        level: "standard",
        metric: "node",
        quantity: 10,
        term: "subscription",
        starts_at: 1767225600,
        expires_at: 4102444800,
        format: 2,
      },
    ],
    nodes: [{ name: "node1", sockets: 1, cores: 4, counted_cores: 16 }],
    cluster_id: "ab".repeat(32),
  };
}
