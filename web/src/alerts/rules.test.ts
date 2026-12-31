import type { AlertRule } from "@/alerts/alerts";
import { conditionText } from "@/alerts/AlertRulesTab";
import {
  checkRuleForm,
  CONDITION_KINDS,
  emptyRuleForm,
  isCapacity,
  isDr,
  isEvent,
  isLink,
  isSdn,
  LINK_DEFAULTS,
  ruleFormOf,
  ruleSpecOf,
  SDN_DEFAULTS,
  SUGGESTED_SEVERITY,
  takenDefaults,
  takesNodes,
} from "@/alerts/rules";
import i18n from "@/i18n";

const rule = (spec: Partial<AlertRule["spec"]>): AlertRule => ({
  id: "r1",
  name: "cpu-hot",
  revision: 3,
  labels: {},
  spec: {
    enabled: true,
    condition: { kind: "node_metric", metric: "cpu", op: "gt", value: 90 },
    for_secs: 300,
    severity: "critical",
    targets: ["ops-mail"],
    repeat_secs: 14_400,
    send_resolved: true,
    ...spec,
  },
  status: {},
});

it("round-trips a rule through the form", () => {
  const r = rule({ nodes: ["node-a"] });
  expect(ruleSpecOf(ruleFormOf(r))).toEqual(r.spec);
  const vm = rule({
    condition: { kind: "vm_metric", metric: "mem_rss", op: "lt", value: 512.5 },
    vms: ["web", "db"],
    repeat_secs: 0,
    send_resolved: false,
    enabled: false,
  });
  expect(ruleSpecOf(ruleFormOf(vm))).toEqual(vm.spec);
  const tasks = rule({
    condition: { kind: "task_failed", ops: ["vm-start", "vm-migrate"] },
    for_secs: 0,
  });
  expect(ruleSpecOf(ruleFormOf(tasks))).toEqual(tasks.spec);
});

it("sends events without a duration and filters only where the server takes them", () => {
  const form = {
    ...emptyRuleForm(),
    name: "backups",
    kind: "backup_job_failed" as const,
    forSecs: "600",
    nodes: "node-a",
    vms: "web",
    targets: ["ops"],
  };
  expect(ruleSpecOf(form)).toEqual({
    enabled: true,
    condition: { kind: "backup_job_failed" },
    for_secs: 0,
    severity: "warning",
    targets: ["ops"],
    repeat_secs: 14_400,
    send_resolved: true,
  });
  // 노드 조건에는 VM 거르기를 보내지 않는다.
  const node = ruleSpecOf({ ...form, kind: "node_offline", forSecs: "60" });
  expect(node.nodes).toEqual(["node-a"]);
  expect(node.vms).toBeUndefined();
  expect(node.for_secs).toBe(60);
  // 모든 Task는 ops 없이
  expect(ruleSpecOf({ ...form, kind: "task_failed", ops: " , " }).condition).toEqual({
    kind: "task_failed",
  });
});

it("checks the form like the server", () => {
  const ok = { ...emptyRuleForm(), name: "cpu-hot", targets: ["ops"] };
  expect(checkRuleForm(ok, [])).toEqual({});
  expect(checkRuleForm(ok, ["cpu-hot"])).toEqual({ name: "alertCreate.rule.errors.taken" });
  // 고칠 때는 이름을 보지 않는다.
  expect(checkRuleForm({ ...ok, name: "Bad Name" }, null)).toEqual({});
  expect(
    checkRuleForm(
      { ...ok, name: "-x", value: "high", forSecs: "1.5", repeatSecs: "30", targets: [] },
      [],
    ),
  ).toEqual({
    name: "alertCreate.rule.errors.name",
    value: "alertCreate.rule.errors.value",
    forSecs: "alertCreate.rule.errors.forSecs",
    repeatSecs: "alertCreate.rule.errors.repeatSecs",
  });
  // 대상 없는 규칙은 화면에만 울린다(계획 79). 16개를 넘으면 안 된다.
  expect(checkRuleForm({ ...ok, targets: [] }, [])).toEqual({});
  expect(
    checkRuleForm({ ...ok, targets: Array.from({ length: 17 }, (_, i) => `t${i}`) }, []),
  ).toEqual({ targets: "alerts.rules.errors.targets" });
  expect(checkRuleForm({ ...ok, kind: "pool_usage", percent: "101" }, [])).toEqual({
    percent: "alertCreate.rule.errors.percent",
  });
  // 이벤트는 지속 시간·반복을 보지 않는다.
  expect(checkRuleForm({ ...ok, kind: "ha_recovery", forSecs: "x", repeatSecs: "x" }, [])).toEqual(
    {},
  );
});

it("offers SDN conditions and filters nodes only on node subjects (plan 67)", () => {
  const form = { ...emptyRuleForm(), name: "q", targets: ["ops"], nodes: "node-a" };
  // 정족수(대상 SDN)는 노드로 거르지 않고, chassis 꺼짐(대상 노드)은 거른다.
  expect(ruleSpecOf({ ...form, kind: "sdn_quorum_lost" })).not.toHaveProperty("nodes");
  expect(ruleSpecOf({ ...form, kind: "sdn_chassis_down" }).nodes).toEqual(["node-a"]);
  expect(takesNodes("sdn_lb_member_down")).toBe(false);
  expect(takesNodes("node_metric")).toBe(true);
  // 게이트웨이 넘김은 이벤트(지속 시간 0)
  expect(isEvent("sdn_gateway_failover")).toBe(true);
  // 관찰 모드 HA 검사의 기록(계획 82-7)은 리더가 한 번 보내는 이벤트
  expect(CONDITION_KINDS).toContain("ha_check_observed");
  expect(isEvent("ha_check_observed")).toBe(true);
  expect(ruleSpecOf({ ...form, kind: "sdn_gateway_failover", forSecs: "60" }).for_secs).toBe(0);
  expect(CONDITION_KINDS.filter(isSdn)).toHaveLength(10);
  // 인증서 만료(날 수)와 5xx(비율)는 빌더로 고친다
  expect(SDN_DEFAULTS.map((r) => r.kind).sort()).toEqual(
    [
      ...CONDITION_KINDS.filter(isSdn),
      "sdn_lb_certificate_expiring",
      "sdn_lb_server_errors",
    ].sort(),
  );
});

it("counts an SDN default as taken when the default safety rule covers it", () => {
  // 서버 `COVERED_BY_DEFAULT`: `default-sdn-quorum-lost`가 있으면 `sdn-quorum-lost`는 만들지 않는다.
  expect(takenDefaults(SDN_DEFAULTS, ["default-sdn-quorum-lost", "sdn-sync-failed"])).toEqual([
    "default-sdn-quorum-lost",
    "sdn-sync-failed",
    "sdn-quorum-lost",
  ]);
  expect(takenDefaults(SDN_DEFAULTS, ["cpu-hot"])).toEqual(["cpu-hot"]);
});

it("edits the link conditions with a port pattern and a role (plan 75)", () => {
  const form = { ...emptyRuleForm(), name: "links", targets: ["ops"], nodes: "svc01" };
  expect(CONDITION_KINDS.filter(isLink)).toEqual(["node_link_down", "bond_degraded"]);
  // "링크 경보 켜기" 묶음은 SDN 묶음과 따로다.
  expect(LINK_DEFAULTS.map((r) => r.kind)).toEqual(CONDITION_KINDS.filter(isLink));
  expect(takesNodes("node_link_down")).toBe(true);
  expect(isEvent("bond_degraded")).toBe(false);
  const down = { ...form, kind: "node_link_down" as const };
  expect(ruleSpecOf(down).condition).toEqual({ kind: "node_link_down", role: "uplink" });
  expect(ruleSpecOf(down).nodes).toEqual(["svc01"]);
  const spec = ruleSpecOf({ ...down, ports: " eno* ", role: "any" });
  expect(spec.condition).toEqual({ kind: "node_link_down", role: "any", ports: "eno*" });
  const back = ruleFormOf(rule({ condition: spec.condition }));
  expect([back.kind, back.ports, back.role]).toEqual(["node_link_down", "eno*", "any"]);
  expect(ruleSpecOf({ ...form, kind: "bond_degraded" }).condition).toEqual({
    kind: "bond_degraded",
  });
  for (const bad of ["eno 1", "a/b", "x".repeat(65)]) {
    expect(checkRuleForm({ ...down, ports: bad }, [])).toEqual({
      ports: "alertCreate.rule.errors.ports",
    });
  }
  expect(checkRuleForm({ ...down, ports: "eno?" }, [])).toEqual({});
});

it("keeps the VM filter of the fault tolerance conditions", () => {
  for (const kind of ["ft_unprotected", "ft_failover", "ft_seed_failed"] as const) {
    const r = rule({ condition: { kind }, vms: ["db*"], for_secs: 0 });
    expect(ruleSpecOf(ruleFormOf(r)).vms).toEqual(["db*"]);
    // 서버는 이 조건을 노드로 거르지 않는다(400).
    expect(takesNodes(kind)).toBe(false);
  }
  expect(takesNodes("pool_lock_host_conflict") || takesNodes("pool_path_down")).toBe(false);
  expect(takesNodes("ceph_fs_down") || takesNodes("ceph_fs_no_standby")).toBe(false);
});

it("does not filter the backup store conditions by node or VM", () => {
  expect(CONDITION_KINDS).toContain("backup_verify_failed");
  expect(CONDITION_KINDS).toContain("backup_store_unavailable");
  expect(takesNodes("backup_verify_failed")).toBe(false);
  expect(takesNodes("backup_store_unavailable")).toBe(false);
  expect(isEvent("backup_verify_failed")).toBe(false);
  // 의심 백업(계획 78)도 백업 묶음이고 critical을 권한다.
  expect(CONDITION_KINDS).toContain("backup_suspicious");
  expect(takesNodes("backup_suspicious")).toBe(false);
  expect(isEvent("backup_suspicious")).toBe(false);
  expect(SUGGESTED_SEVERITY.backup_suspicious).toBe("critical");
  const spec = ruleSpecOf({
    ...emptyRuleForm(),
    name: "verify",
    kind: "backup_verify_failed",
    nodes: "node-a",
    targets: ["mail"],
  });
  expect(spec.condition).toEqual({ kind: "backup_verify_failed" });
  expect(spec).not.toHaveProperty("nodes");
});

it("keeps a certificate rule's threshold when another field is edited", () => {
  const expiring = rule({ condition: { kind: "certificate_expiring", days: 30 } });
  const form = { ...ruleFormOf(expiring), severity: "warning" as const };
  expect(ruleSpecOf(form).condition).toEqual({ kind: "certificate_expiring", days: 30 });
  const failing = rule({ condition: { kind: "certificate_renew_failed", failures: 5 } });
  expect(ruleSpecOf(ruleFormOf(failing)).condition).toEqual({
    kind: "certificate_renew_failed",
    failures: 5,
  });
  // 다른 조건으로 바꾸면 받은 조건을 쓰지 않는다
  expect(ruleSpecOf({ ...ruleFormOf(expiring), kind: "node_offline" }).condition).toEqual({
    kind: "node_offline",
  });
});

it("edits the DR conditions with a plan filter (plan 76)", () => {
  expect(CONDITION_KINDS.filter(isDr)).toEqual([
    "dr_rpo_exceeded",
    "dr_run_failed",
    "dr_source_returned",
    "dr_replica_failed",
  ]);
  expect(takesNodes("dr_rpo_exceeded")).toBe(false);
  // 실행 실패는 한 번 울리는 이벤트, RPO 넘음은 이어지는 상태
  expect(isEvent("dr_run_failed")).toBe(true);
  expect(isEvent("dr_rpo_exceeded")).toBe(false);
  const form = {
    ...emptyRuleForm(),
    name: "dr",
    targets: ["ops"],
    nodes: "node-a",
    vms: "web",
    kind: "dr_rpo_exceeded" as const,
  };
  const all = ruleSpecOf(form);
  expect(all.condition).toEqual({ kind: "dr_rpo_exceeded" });
  expect(all).not.toHaveProperty("nodes");
  expect(all).not.toHaveProperty("vms");
  const some = ruleSpecOf({ ...form, kind: "dr_run_failed", plans: "web-tier, db-tier" });
  expect(some.condition).toEqual({ kind: "dr_run_failed", plans: ["web-tier", "db-tier"] });
  expect(some.for_secs).toBe(0);
  const back = ruleFormOf(rule({ condition: some.condition, for_secs: 0 }));
  expect([back.kind, back.plans]).toEqual(["dr_run_failed", "web-tier, db-tier"]);
  expect(checkRuleForm({ ...form, plans: "Web Tier" }, [])).toEqual({
    plans: "alertCreate.rule.errors.plans",
  });
  expect(checkRuleForm({ ...form, plans: "web-tier" }, [])).toEqual({});
});

it("edits the DR source-returned condition and suggests critical (plan 76 review 1)", () => {
  expect(SUGGESTED_SEVERITY.dr_source_returned).toBe("critical");
  // 운영 쪽이 돌아온 동안 이어지는 상태(이벤트가 아니다)
  expect(isEvent("dr_source_returned")).toBe(false);
  expect(takesNodes("dr_source_returned")).toBe(false);
  const form = {
    ...emptyRuleForm(),
    name: "back",
    targets: ["ops"],
    kind: "dr_source_returned" as const,
    plans: "web-tier",
  };
  const spec = ruleSpecOf(form);
  expect(spec.condition).toEqual({ kind: "dr_source_returned", plans: ["web-tier"] });
  const back = ruleFormOf(rule({ condition: spec.condition }));
  expect([back.kind, back.plans]).toEqual(["dr_source_returned", "web-tier"]);
});

it("edits the capacity conditions with a level, days and resources (plan 81)", () => {
  expect(CONDITION_KINDS.filter(isCapacity)).toEqual([
    "ha_capacity_insufficient",
    "capacity_runway",
    "overcommit_exceeded",
  ]);
  const ha = rule({
    condition: { kind: "ha_capacity_insufficient", level: "degraded" },
    nodes: ["svc02"],
  });
  expect(ruleSpecOf(ruleFormOf(ha))).toEqual(ha.spec);
  const runway = rule({
    condition: { kind: "capacity_runway", days: 14, resources: ["memory", "pool_provisioned"] },
  });
  expect(ruleSpecOf(ruleFormOf(runway))).toEqual(runway.spec);
  expect(takesNodes("capacity_runway") && takesNodes("ha_capacity_insufficient")).toBe(true);
  expect(isEvent("capacity_runway")).toBe(false);

  // 새로 고르면 기본값(문턱 insufficient, 30일, 자원 비움 → 서버의 실제 셋)
  const form = { ...emptyRuleForm(), name: "runway", kind: "capacity_runway" as const };
  expect(ruleSpecOf(form).condition).toEqual({ kind: "capacity_runway", days: 30 });
  // 자원은 고른 차례와 상관없이 서버 차례로
  const picked = { ...form, runwayResources: ["pool_used" as const, "cpu" as const] };
  expect(ruleSpecOf(picked).condition).toEqual({
    kind: "capacity_runway",
    days: 30,
    resources: ["cpu", "pool_used"],
  });
  for (const bad of ["0", "366", "x", ""]) {
    expect(checkRuleForm({ ...form, runwayDays: bad }, []).runwayDays).toBe(
      "alertCreate.rule.errors.runwayDays",
    );
  }
  expect(checkRuleForm(form, []).runwayDays).toBeUndefined();
  expect(
    ruleSpecOf({ ...emptyRuleForm(), name: "ha", kind: "ha_capacity_insufficient" }).condition,
  ).toEqual({ kind: "ha_capacity_insufficient", level: "insufficient" });
});

// 계획 86: 오버커밋 넘침은 자원 하나(기본 둘 다)를 고르는 노드 조건 — 용량 묶음, 트리에 넣지 않는다
it("edits the overcommit condition with its resource (plan 86)", () => {
  const cpu = rule({
    condition: { kind: "overcommit_exceeded", resource: "cpu" },
    nodes: ["svc02"],
  });
  expect(ruleFormOf(cpu).ocResource).toBe("cpu");
  expect(ruleSpecOf(ruleFormOf(cpu))).toEqual(cpu.spec);
  const form = { ...emptyRuleForm(), name: "oc", kind: "overcommit_exceeded" as const };
  expect(ruleSpecOf(form).condition).toEqual({ kind: "overcommit_exceeded", resource: "any" });
  expect(takesNodes("overcommit_exceeded")).toBe(true);
  expect(isEvent("overcommit_exceeded")).toBe(false);
  const t = i18n.getFixedT("ko");
  expect(conditionText(t, { kind: "overcommit_exceeded", resource: "memory" })).toBe(
    "오버커밋 한도 초과(메모리)",
  );
  expect(conditionText(i18n.getFixedT("en"), { kind: "overcommit_exceeded" })).toBe(
    "Over the overcommit limit (vCPU or memory)",
  );
});

// 계획 85 리뷰 1: 기본 규칙·옛 서버는 `repeat_secs`를 보내지 않는다 — 칸에 "undefined"가 보였다
it("leaves the repeat interval empty when the server did not send one and saves the default", () => {
  const spec = { ...rule({}).spec, repeat_secs: undefined } as unknown as AlertRule["spec"];
  const form = ruleFormOf({ ...rule({}), spec });
  expect(form.repeatSecs).toBe("");
  // 비워 두면 틀린 입력이 아니고 서버 기본값(4시간)으로 보낸다
  expect(checkRuleForm(form, null).repeatSecs).toBeUndefined();
  expect(ruleSpecOf(form).repeat_secs).toBe(14_400);
  // 0(한 번만)은 그대로 0이다
  expect(ruleFormOf(rule({ repeat_secs: 0 })).repeatSecs).toBe("0");
  expect(checkRuleForm({ ...form, repeatSecs: "30" }, null).repeatSecs).toBeDefined();
});

it("edits the denied-connections condition like the server checks it (plan 89-8)", () => {
  const flow = rule({
    condition: { kind: "flow_denied", verdict: "would_deny", min: 5, within_secs: 600 },
    vms: ["web"],
    for_secs: 0,
  });
  const form = ruleFormOf(flow);
  expect(form).toMatchObject({ flowVerdict: "would_deny", flowMin: "5", flowWithin: "600" });
  expect(ruleSpecOf(form)).toEqual(flow.spec);
  expect(CONDITION_KINDS).toContain("flow_denied");
  const fresh = { ...emptyRuleForm(), name: "denied", kind: "flow_denied" as const };
  expect(ruleSpecOf(fresh).condition).toEqual({
    kind: "flow_denied",
    verdict: "deny",
    min: 1,
    within_secs: 300,
  });
  expect(checkRuleForm({ ...fresh, flowMin: "0", flowWithin: "30" }, null)).toMatchObject({
    flowMin: "flows.alert.errors.min",
    flowWithin: "flows.alert.errors.within",
  });
  expect(checkRuleForm({ ...fresh, flowMin: "1000000", flowWithin: "3600" }, null)).toEqual({});
  expect(
    conditionText(i18n.getFixedT("en"), {
      kind: "flow_denied",
      verdict: "deny",
      min: 3,
      within_secs: 300,
    }),
  ).toBe("Denied connections ≥ 3 in 300 s");
});
