// 경보 규칙 요청 고정물(만들기 개편 CX-7 — 작성기로 옮겨도 요청은 바이트까지 그대로): 조건 종류마다 기본값으로 지은 규칙의 JSON 글자,
// 하드웨어 조건은 빌더의 카드 하나(기능 `hardware-health`가 있을 때만 고를 수 있음 — `RuleHardware.test.tsx`), 거르기·대상·
// 다시 알리기 빈칸, 묶음 규칙.
import { CONDITION_KINDS, emptyRuleForm, type RuleForm } from "@/alerts/rules";
import {
  applyRoot,
  initialState,
  previewSpecOf,
  specOf,
  startBuilder,
  startHw,
} from "@/alerts/RuleForm";
import { HW_KINDS } from "@/rules/tree";

const FIXTURES: Record<string, string> = {
  node_metric:
    '{"enabled":true,"condition":{"kind":"node_metric","metric":"cpu","op":"gt","value":90},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  vm_metric:
    '{"enabled":true,"condition":{"kind":"vm_metric","metric":"cpu","op":"gt","value":90},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  pool_usage:
    '{"enabled":true,"condition":{"kind":"pool_usage","percent":85},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  node_offline:
    '{"enabled":true,"condition":{"kind":"node_offline"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  vm_failed:
    '{"enabled":true,"condition":{"kind":"vm_failed"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  flow_denied:
    '{"enabled":true,"condition":{"kind":"flow_denied","verdict":"deny","min":1,"within_secs":300},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  task_failed:
    '{"enabled":true,"condition":{"kind":"task_failed"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  ha_recovery:
    '{"enabled":true,"condition":{"kind":"ha_recovery"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  ha_check_observed:
    '{"enabled":true,"condition":{"kind":"ha_check_observed"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  backup_job_failed:
    '{"enabled":true,"condition":{"kind":"backup_job_failed"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  node_joined:
    '{"enabled":true,"condition":{"kind":"node_joined"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  node_unstable:
    '{"enabled":true,"condition":{"kind":"node_unstable"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_quorum_lost:
    '{"enabled":true,"condition":{"kind":"sdn_quorum_lost"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_central_down:
    '{"enabled":true,"condition":{"kind":"sdn_central_down"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_chassis_down:
    '{"enabled":true,"condition":{"kind":"sdn_chassis_down"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_gateway_unavailable:
    '{"enabled":true,"condition":{"kind":"sdn_gateway_unavailable"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_gateway_failover:
    '{"enabled":true,"condition":{"kind":"sdn_gateway_failover"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_sync_failed:
    '{"enabled":true,"condition":{"kind":"sdn_sync_failed"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_physnet_not_ready:
    '{"enabled":true,"condition":{"kind":"sdn_physnet_not_ready"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_lb_member_down:
    '{"enabled":true,"condition":{"kind":"sdn_lb_member_down"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_lb_no_members:
    '{"enabled":true,"condition":{"kind":"sdn_lb_no_members"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  sdn_lb_autoscale_max:
    '{"enabled":true,"condition":{"kind":"sdn_lb_autoscale_max"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  backup_verify_failed:
    '{"enabled":true,"condition":{"kind":"backup_verify_failed"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  backup_store_unavailable:
    '{"enabled":true,"condition":{"kind":"backup_store_unavailable"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  backup_suspicious:
    '{"enabled":true,"condition":{"kind":"backup_suspicious"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  ransomware_suspected:
    '{"enabled":true,"condition":{"kind":"ransomware_suspected"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  remediation_waiting:
    '{"enabled":true,"condition":{"kind":"remediation_waiting"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  vm_trust_violated:
    '{"enabled":true,"condition":{"kind":"vm_trust_violated"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  recovery_check_failed:
    '{"enabled":true,"condition":{"kind":"recovery_check_failed"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  recovery_proof_failed:
    '{"enabled":true,"condition":{"kind":"recovery_proof_failed"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  recovery_proof_overdue:
    '{"enabled":true,"condition":{"kind":"recovery_proof_overdue"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  node_link_down:
    '{"enabled":true,"condition":{"kind":"node_link_down","role":"uplink"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  bond_degraded:
    '{"enabled":true,"condition":{"kind":"bond_degraded"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  dr_rpo_exceeded:
    '{"enabled":true,"condition":{"kind":"dr_rpo_exceeded"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  dr_run_failed:
    '{"enabled":true,"condition":{"kind":"dr_run_failed"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  dr_source_returned:
    '{"enabled":true,"condition":{"kind":"dr_source_returned"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  dr_replica_failed:
    '{"enabled":true,"condition":{"kind":"dr_replica_failed"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  ha_capacity_insufficient:
    '{"enabled":true,"condition":{"kind":"ha_capacity_insufficient","level":"insufficient"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  capacity_runway:
    '{"enabled":true,"condition":{"kind":"capacity_runway","days":30},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  overcommit_exceeded:
    '{"enabled":true,"condition":{"kind":"overcommit_exceeded","resource":"any"},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_psu_redundancy_lost:
    '{"enabled":true,"condition":{"kind":"hw_psu_redundancy_lost"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_psu_failed:
    '{"enabled":true,"condition":{"kind":"hw_psu_failed"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_fan_failed:
    '{"enabled":true,"condition":{"kind":"hw_fan_failed"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_temperature:
    '{"enabled":true,"condition":{"kind":"hw_temperature","level":"critical"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_disk_failing:
    '{"enabled":true,"condition":{"kind":"hw_disk_failing","level":"warning","wear_percent":90},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_memory_errors:
    '{"enabled":true,"condition":{"kind":"hw_memory_errors","corrected_per_hour":10},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_raid_degraded:
    '{"enabled":true,"condition":{"kind":"hw_raid_degraded"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_bmc_unreachable:
    '{"enabled":true,"condition":{"kind":"hw_bmc_unreachable"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_sensor:
    '{"enabled":true,"condition":{"kind":"hw_sensor","kinds":["voltage"],"level":"critical"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  hw_event:
    '{"enabled":true,"condition":{"kind":"hw_event","level":"critical"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  node_power_off:
    '{"enabled":true,"condition":{"kind":"node_power_off"},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
};

const text = (form: Partial<RuleForm>) =>
  JSON.stringify(specOf({ form: { ...emptyRuleForm(), ...form }, builder: null }));

it("sends the same rule for every condition kind with its defaults", () => {
  expect(Object.keys(FIXTURES)).toEqual([...CONDITION_KINDS, ...HW_KINDS]);
  for (const kind of CONDITION_KINDS) {
    expect(text({ kind }), kind).toBe(FIXTURES[kind]);
  }
});

it("sends one hardware card unwrapped and without a duration", () => {
  for (const kind of HW_KINDS) {
    expect(JSON.stringify(specOf(startHw(emptyRuleForm(), kind))), kind).toBe(FIXTURES[kind]);
  }
});

it("sends the filters only where the condition takes them", () => {
  const scope = { nodes: "node-a, node-b", vms: "web-1", plans: "web-tier" };
  expect(text({ kind: "node_metric", ...scope })).toBe(
    '{"enabled":true,"condition":{"kind":"node_metric","metric":"cpu","op":"gt","value":90},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true,"nodes":["node-a","node-b"]}',
  );
  expect(text({ kind: "vm_metric", vmMetric: "mem_rss", op: "lt", value: "5.5", ...scope })).toBe(
    '{"enabled":true,"condition":{"kind":"vm_metric","metric":"mem_rss","op":"lt","value":5.5},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true,"nodes":["node-a","node-b"],"vms":["web-1"]}',
  );
  expect(text({ kind: "dr_rpo_exceeded", ...scope })).toBe(
    '{"enabled":true,"condition":{"kind":"dr_rpo_exceeded","plans":["web-tier"]},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  );
  // 비운 다시 알리기는 서버 기본값, 대상·끔·풀림 알림 없음
  expect(
    text({
      kind: "pool_usage",
      percent: "92.5",
      repeatSecs: "",
      targets: ["ops-mail", "chat"],
      enabled: false,
      sendResolved: false,
      severity: "critical",
      forSecs: "60",
    }),
  ).toBe(
    '{"enabled":false,"condition":{"kind":"pool_usage","percent":92.5},"for_secs":60,"severity":"critical","targets":["ops-mail","chat"],"repeat_secs":14400,"send_resolved":false}',
  );
  expect(text({ kind: "task_failed", ops: "vm-start, vm-stop" })).toBe(
    '{"enabled":true,"condition":{"kind":"task_failed","ops":["vm-start","vm-stop"]},"for_secs":0,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  );
  expect(
    text({ kind: "capacity_runway", runwayDays: "14", runwayResources: ["pool_used", "cpu"] }),
  ).toBe(
    '{"enabled":true,"condition":{"kind":"capacity_runway","days":14,"resources":["cpu","pool_used"]},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  );
});

it("builds a tree from the simple condition and folds it back when one is left", () => {
  const tree = startBuilder({ ...emptyRuleForm(), name: "busy" }, "all");
  expect(JSON.stringify(specOf(tree))).toBe(
    '{"enabled":true,"condition":{"kind":"all","of":[{"kind":"node_metric","metric":"cpu","op":"gt","value":90},{"kind":"node_metric","metric":"mem_percent","op":"gt","value":90}]},"for_secs":300,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true}',
  );
  const root = tree.builder!.root;
  if (root.cond.kind !== "all" && root.cond.kind !== "any") {
    throw new Error("not a group");
  }
  const folded = applyRoot(tree, { ...root, cond: { ...root.cond, of: [root.cond.of[1]!] } });
  expect(folded.builder).toBeNull();
  expect(folded.form).toMatchObject({ kind: "node_metric", nodeMetric: "mem_percent" });
});

it("prefills from the address and previews only a rule it can send", () => {
  const v = initialState(null, { when: "node.cpu > 80 for 2m", nodes: "node-a", name: "hot" });
  expect(v.error).toBeNull();
  expect(JSON.stringify(specOf(v))).toBe(
    '{"enabled":true,"condition":{"kind":"node_metric","metric":"cpu","op":"gt","value":80},"for_secs":120,"severity":"warning","targets":[],"repeat_secs":14400,"send_resolved":true,"nodes":["node-a"]}',
  );
  expect(previewSpecOf(v)).toEqual(specOf(v));
  expect(previewSpecOf({ ...v, form: { ...v.form, value: "lots" } })).toBeNull();
  expect(initialState(null, { when: "hw.psu" }).error).toMatch(/unknown condition/);
});
