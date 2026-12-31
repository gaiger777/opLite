import type { AlertCondition, AlertRule, AlertRuleSpec } from "@/alerts/alerts";
import type { Severity } from "@/alerts/severity";
import type { components } from "@/api/schema";
import { fromTerm, isGroup, isHwKind, leaves, treeShape, type Leaf } from "@/rules/tree";

type Schemas = components["schemas"];
export type ConditionKind = AlertCondition["kind"];
export type NodeMetric = Schemas["NodeAlertMetric"];
export type VmMetric = Schemas["VmAlertMetric"];
type Op = Schemas["AlertOp"];
export type LinkRole = Schemas["LinkRole"];
export type HaAlertLevel = Schemas["HaAlertLevel"];
export type RunwayResource = Schemas["RunwayResource"];
export type OvercommitResource = Schemas["OvercommitResource"];
export type FlowDeniedVerdict = Schemas["FlowDeniedVerdict"];

export const CONDITION_KINDS: readonly ConditionKind[] = [
  "node_metric",
  "vm_metric",
  "pool_usage",
  "node_offline",
  "vm_failed",
  // 막힌(막힐 뻔한) 연결(계획 89-5) — VM이 도는 노드가 평가한다. 트리에 넣지 않는다. 기능 `flow-observe`.
  "flow_denied",
  "task_failed",
  "ha_recovery",
  // 관찰 모드 HA 검사가 대응했을 일(계획 82-7 §8.4) — 리더가 한 번 보내는 이벤트, 트리에 넣지 않는다.
  "ha_check_observed",
  "backup_job_failed",
  // 노드 합류(계획 79) — 리더가 합류 라벨로 평가하고 1시간 뒤 풀린다.
  "node_joined",
  // 노드 불안정(계획 117 — 리스 끊김 반복) — 리더가 평가한다. 기능 `ha-flap`.
  "node_unstable",
  // SDN(OVN, 계획 67 §11) — 리더가 평가한다.
  "sdn_quorum_lost",
  "sdn_central_down",
  "sdn_chassis_down",
  "sdn_gateway_unavailable",
  "sdn_gateway_failover",
  "sdn_sync_failed",
  "sdn_physnet_not_ready",
  "sdn_lb_member_down",
  "sdn_lb_no_members",
  "sdn_lb_autoscale_max",
  // 백업 저장소(계획 68 §10.5·§6) — 리더가 평가한다.
  "backup_verify_failed",
  "backup_store_unavailable",
  // 의심 백업(계획 78 §5.2) — 리더가 백업의 의심 판정으로 평가한다.
  "backup_suspicious",
  // 랜섬웨어 인시던트(계획 203) — 리더가 VM마다 열린 인시던트로 평가하고, 종료하면 풀린다.
  "ransomware_suspected",
  // 승인을 기다리는 AI 조치 제안(계획 204) — 리더가 제안마다 평가하고, 승인하거나 거부하면 풀린다.
  "remediation_waiting",
  "vm_trust_violated",
  // 복구 시험 실패(계획 108) — 리더가 끝난 복구 시험마다 평가하고, 시험을 지우면 풀린다.
  "recovery_check_failed",
  // 정기 복구 테스트(계획 202) — 리더가 일정마다 VM의 마지막 결과와 기한으로 평가한다.
  "recovery_proof_failed",
  "recovery_proof_overdue",
  // 링크(계획 75 §3.4) — 리더가 노드 상태의 포트·본딩으로 평가한다.
  "node_link_down",
  "bond_degraded",
  // DR(계획 76 §3.4) — 리더가 복구 계획의 보호 상태와 실행으로 평가한다.
  "dr_rpo_exceeded",
  "dr_run_failed",
  "dr_source_returned",
  "dr_replica_failed",
  // 용량(계획 81 §3.7) — 리더가 HA 대비 판정과 용량 예측으로 평가한다.
  "ha_capacity_insufficient",
  "capacity_runway",
  // 오버커밋(계획 86) — 리더가 노드의 켜기로 된 VM 몫을 설정 비율과 견준다. 트리에 넣지 않는다.
  "overcommit_exceeded",
];
/** `overcommit_exceeded`가 보는 자원(기본 둘 다) */
export const OVERCOMMIT_RESOURCES: readonly OvercommitResource[] = ["any", "cpu", "memory"];
export const HA_ALERT_LEVELS: readonly HaAlertLevel[] = ["insufficient", "degraded"];
/** `capacity_runway`가 볼 수 있는 자원(비면 서버가 실제 셋 cpu·memory·pool_used를 본다) */
export const RUNWAY_RESOURCES: readonly RunwayResource[] = [
  "cpu",
  "memory",
  "vcpus_alloc",
  "memory_alloc",
  "pool_used",
  "pool_provisioned",
];
export const LINK_ROLES: readonly LinkRole[] = ["uplink", "any"];
export const NODE_METRICS: readonly NodeMetric[] = [
  "cpu",
  "mem_percent",
  "fs_percent",
  "disk_read",
  "disk_write",
  "net_rx",
  "net_tx",
];
export const VM_METRICS: readonly VmMetric[] = [
  "cpu",
  "mem_rss",
  "disk_read",
  "disk_write",
  "disk_read_iops",
  "disk_write_iops",
  "net_rx",
  "net_tx",
  "mem_refault",
];

/** 기본 안전 규칙(계획 79 — 리더가 깐 `default-*`)의 라벨 */
export const DEFAULT_RULE_LABEL = "orbivisor.io/default";

/** 기본 안전 규칙인지(라벨) */
export function isDefaultRule(rule: AlertRule): boolean {
  return rule.labels?.[DEFAULT_RULE_LABEL] !== undefined;
}

/** 한 번 일어나는 일(지속 시간이 없고 해제도 없다) */
export function isEvent(kind: ConditionKind): boolean {
  return (
    kind === "task_failed" ||
    kind === "ha_recovery" ||
    kind === "backup_job_failed" ||
    kind === "sdn_gateway_failover" ||
    kind === "dr_run_failed" ||
    kind === "ha_check_observed"
  );
}

/** DR 조건(서버 `AlertCondition::is_dr`) — 노드·VM이 아니라 복구 계획(`plans`, 비면 모두)으로 거른다. */
export function isDr(
  kind: ConditionKind,
): kind is "dr_rpo_exceeded" | "dr_run_failed" | "dr_source_returned" | "dr_replica_failed" {
  return (
    kind === "dr_rpo_exceeded" ||
    kind === "dr_run_failed" ||
    kind === "dr_source_returned" ||
    kind === "dr_replica_failed"
  );
}

/**
 * 고르면 심각도를 이것으로 바꿔 권하는 조건(서버 경보 묶음과 같은 값): 재해 뒤 운영 쪽이 돌아와 같은 VM이 두 벌 돌 수 있음은
 * critical이다. 의심 백업(랜섬웨어 징후, 계획 78)도 critical이다.
 */
export const SUGGESTED_SEVERITY: Partial<Record<ConditionKind, Severity>> = {
  dr_source_returned: "critical",
  backup_suspicious: "critical",
  ransomware_suspected: "critical",
  vm_trust_violated: "critical",
};

/**
 * 백업 조건(서버 `AlertCondition::is_backup_store`·`is_backup_suspicion`·`is_recovery_check`·`is_recovery_proof`) — 노드·VM으로 거르지 않고 백업
 * 묶음에 보인다.
 */
export function isBackupStore(kind: ConditionKind): boolean {
  return (
    kind === "backup_verify_failed" ||
    kind === "backup_store_unavailable" ||
    kind === "backup_suspicious" ||
    kind === "recovery_check_failed" ||
    kind === "recovery_proof_failed" ||
    kind === "recovery_proof_overdue"
  );
}

/**
 * 용량 조건(서버 `AlertCondition::is_capacity`, 계획 81)과 오버커밋 넘침(`is_overcommit`, 계획 86): 폼의 "용량" 묶음에 들고 트리에
 * 넣지 못한다.
 */
export function isCapacity(kind: ConditionKind): boolean {
  return (
    kind === "ha_capacity_insufficient" ||
    kind === "capacity_runway" ||
    kind === "overcommit_exceeded"
  );
}

/** 링크 조건(서버 `AlertCondition::is_link`) */
export function isLink(kind: ConditionKind): boolean {
  return kind === "node_link_down" || kind === "bond_degraded";
}

/** `NodeLinkDown.ports` 글롭(서버 `valid_port_glob`): 1~64자, 공백·`/`·`:` 없음, `*`·`?` */
export function validPortGlob(text: string): boolean {
  return /^[!-~]{1,64}$/.test(text) && !/[/:]/.test(text);
}

/** 무중단 이중화 조건(서버 `AlertCondition::is_ft`) */
function isFt(kind: ConditionKind): boolean {
  return kind === "ft_unprotected" || kind === "ft_failover" || kind === "ft_seed_failed";
}

/** SDN 조건(서버 `AlertCondition::is_sdn`) */
export function isSdn(kind: ConditionKind): boolean {
  return kind.startsWith("sdn_");
}

/**
 * `nodes`로 거를 수 있는 조건(서버 `AlertCondition::forbids_nodes`가 아닌 것): SDN 조건이면 대상이 노드인 것만(중앙
 * 꺼짐·chassis 꺼짐·physnet 준비 안 됨 — 나머지는 서버가 400 `NodesFilter`)
 */
export function takesNodes(kind: ConditionKind): boolean {
  if (
    kind === "backup_job_failed" ||
    isBackupStore(kind) ||
    isDr(kind) ||
    isFt(kind) ||
    kind === "ransomware_suspected" ||
    kind === "remediation_waiting" ||
    kind === "pool_lock_host_conflict" ||
    kind === "pool_path_down" ||
    kind === "ceph_fs_down" ||
    kind === "ceph_fs_no_standby" ||
    kind === "share_nearly_full" ||
    kind === "bucket_nearly_full" ||
    kind === "bucket_key_expiring" ||
    kind === "s3_down" ||
    kind === "certificate_renew_failed" ||
    kind === "apply_set_drift" ||
    kind === "remote_token_expiring" ||
    kind === "realm_credential_expiring" ||
    kind === "token_reuse_detected"
  ) {
    return false;
  }
  return (
    !isSdn(kind) ||
    kind === "sdn_central_down" ||
    kind === "sdn_chassis_down" ||
    kind === "sdn_physnet_not_ready"
  );
}

/** "SDN 경보 켜기"가 만드는 권하는 규칙(§11 — 이름·조건·심각도·지속 시간 초) */
export const SDN_DEFAULTS: readonly {
  name: string;
  kind: ConditionKind;
  severity: Severity;
  forSecs: number;
  /** 같은 조건을 맡는 기본 안전 규칙 — 있으면 서버가 만들지 않는다(`COVERED_BY_DEFAULT`) */
  coveredBy?: string;
  /** 이 기능을 모르는 노드가 있으면 서버가 만들지 않는다 */
  feature?: string;
}[] = [
  {
    name: "sdn-quorum-lost",
    kind: "sdn_quorum_lost",
    severity: "critical",
    forSecs: 0,
    coveredBy: "default-sdn-quorum-lost",
  },
  { name: "sdn-central-down", kind: "sdn_central_down", severity: "warning", forSecs: 60 },
  { name: "sdn-chassis-down", kind: "sdn_chassis_down", severity: "warning", forSecs: 60 },
  {
    name: "sdn-gateway-unavailable",
    kind: "sdn_gateway_unavailable",
    severity: "critical",
    forSecs: 30,
  },
  { name: "sdn-gateway-failover", kind: "sdn_gateway_failover", severity: "info", forSecs: 0 },
  { name: "sdn-sync-failed", kind: "sdn_sync_failed", severity: "warning", forSecs: 120 },
  {
    name: "sdn-physnet-not-ready",
    kind: "sdn_physnet_not_ready",
    severity: "warning",
    forSecs: 60,
  },
  { name: "sdn-lb-member-down", kind: "sdn_lb_member_down", severity: "warning", forSecs: 30 },
  {
    name: "sdn-lb-no-members",
    kind: "sdn_lb_no_members",
    severity: "critical",
    forSecs: 30,
    feature: "lb-metrics",
  },
  {
    name: "sdn-lb-autoscale-max",
    kind: "sdn_lb_autoscale_max",
    severity: "warning",
    forSecs: 0,
    feature: "lb-metrics",
  },
  {
    name: "sdn-lb-certificate-expiring",
    kind: "sdn_lb_certificate_expiring",
    severity: "warning",
    forSecs: 0,
    feature: "lb-tls",
  },
  {
    name: "sdn-lb-server-errors",
    kind: "sdn_lb_server_errors",
    severity: "warning",
    forSecs: 60,
    feature: "lb-proxy",
  },
];

/** 이미 있는 규칙 이름에 기본 안전 규칙이 맡아 만들지 않을 권하는 규칙 이름을 더한다(묶음 대화상자의 "이미 있음") */
export function takenDefaults(defaults: typeof SDN_DEFAULTS, names: readonly string[]): string[] {
  const covered = defaults
    .filter((r) => r.coveredBy && names.includes(r.coveredBy))
    .map((r) => r.name);
  return [...names, ...covered];
}

/** "링크 경보 켜기"(계획 75 §3.4, 서버 `link_default_rules`)가 만드는 권하는 규칙 */
export const LINK_DEFAULTS: typeof SDN_DEFAULTS = [
  { name: "node-link-down", kind: "node_link_down", severity: "critical", forSecs: 30 },
  { name: "bond-degraded", kind: "bond_degraded", severity: "warning", forSecs: 60 },
];

/** `vms`로 거를 수 있는 조건(서버의 `about_vms`) */
export function aboutVms(kind: ConditionKind): boolean {
  return (
    kind === "vm_metric" ||
    kind === "vm_failed" ||
    kind === "ha_recovery" ||
    kind === "flow_denied" ||
    kind === "ransomware_suspected" ||
    kind === "vm_trust_violated" ||
    isFt(kind)
  );
}

/** 규칙 폼. 숫자는 입력 그대로(글)이고 보낼 때 바꾼다. */
export interface RuleForm {
  name: string;
  enabled: boolean;
  kind: ConditionKind;
  nodeMetric: NodeMetric;
  vmMetric: VmMetric;
  op: Op;
  value: string;
  percent: string;
  /** `task_failed`의 Task 종류(쉼표로 나눔, 비면 모두) */
  ops: string;
  /** `node_link_down`의 포트 글롭(비면 모두)과 역할 */
  ports: string;
  role: LinkRole;
  forSecs: string;
  severity: Severity;
  targets: string[];
  repeatSecs: string;
  sendResolved: boolean;
  /** 노드·VM 이름(쉼표로 나눔, 비면 모두) */
  nodes: string;
  vms: string;
  /** DR 조건의 복구 계획 이름(쉼표로 나눔, 비면 모두) */
  plans: string;
  /** `ha_capacity_insufficient`의 문턱 */
  haLevel: HaAlertLevel;
  /** `capacity_runway`의 날 수(글)와 자원(비면 실제 셋) */
  runwayDays: string;
  runwayResources: RunwayResource[];
  /** `overcommit_exceeded`의 자원 */
  ocResource: OvercommitResource;
  /** `flow_denied`의 판정·문턱(연결 수)·창(초, 글) */
  flowVerdict: FlowDeniedVerdict;
  flowMin: string;
  flowWithin: string;
  /** 폼이 고치지 않는 조건(인증서 조건 — `CONDITION_KINDS` 밖)의 받은 값. 고치면 그대로 돌려보낸다(문턱값을 지키려고). */
  rawCondition?: AlertCondition;
}

export function emptyRuleForm(): RuleForm {
  return {
    name: "",
    enabled: true,
    kind: "node_metric",
    nodeMetric: "cpu",
    vmMetric: "cpu",
    op: "gt",
    value: "90",
    percent: "85",
    ops: "",
    ports: "",
    role: "uplink",
    forSecs: "300",
    severity: "warning",
    targets: [],
    repeatSecs: "14400",
    sendResolved: true,
    nodes: "",
    vms: "",
    plans: "",
    haLevel: "insufficient",
    runwayDays: "30",
    runwayResources: [],
    ocResource: "any",
    flowVerdict: "deny",
    flowMin: "1",
    flowWithin: "300",
  };
}

/** 조건 하나의 폼 칸(규칙 칸은 빼고) */
export function conditionFields(c: AlertCondition): Partial<RuleForm> {
  return {
    kind: c.kind,
    ...(c.kind === "node_metric" && { nodeMetric: c.metric, op: c.op, value: String(c.value) }),
    ...(c.kind === "vm_metric" && { vmMetric: c.metric, op: c.op, value: String(c.value) }),
    ...(c.kind === "pool_usage" && { percent: String(c.percent) }),
    ...(c.kind === "task_failed" && { ops: (c.ops ?? []).join(", ") }),
    ...(c.kind === "node_link_down" && { ports: c.ports ?? "", role: c.role ?? "uplink" }),
    ...((c.kind === "dr_rpo_exceeded" ||
      c.kind === "dr_run_failed" ||
      c.kind === "dr_source_returned" ||
      c.kind === "dr_replica_failed") && {
      plans: (c.plans ?? []).join(", "),
    }),
    ...(c.kind === "ha_capacity_insufficient" && { haLevel: c.level ?? "insufficient" }),
    ...(c.kind === "capacity_runway" && {
      runwayDays: String(c.days ?? 30),
      runwayResources: [...(c.resources ?? [])],
    }),
    ...(c.kind === "overcommit_exceeded" && { ocResource: c.resource ?? "any" }),
    ...(c.kind === "flow_denied" && {
      flowVerdict: c.verdict ?? "deny",
      flowMin: String(c.min),
      flowWithin: String(c.within_secs),
    }),
    ...(!CONDITION_KINDS.includes(c.kind) && { rawCondition: c }),
  };
}

/** 서버의 `repeat_secs` 기본값(4시간) */
export const DEFAULT_REPEAT_SECS = 14_400;

/** 다시 알리기(초): 비워 두면 기본값이다 */
function repeatSecsOf(form: Pick<RuleForm, "repeatSecs">): number | null {
  return form.repeatSecs.trim() === "" ? DEFAULT_REPEAT_SECS : integer(form.repeatSecs);
}

export function ruleFormOf(rule: AlertRule): RuleForm {
  const spec = rule.spec;
  return {
    ...emptyRuleForm(),
    name: rule.name,
    enabled: spec.enabled,
    ...conditionFields(spec.condition),
    forSecs: String(spec.for_secs),
    severity: spec.severity,
    targets: [...spec.targets],
    // 옛 서버·기본 규칙은 이 값을 보내지 않는다 — 비워 두고 칸의 자리 글이 기본값을 보인다("undefined"가 아니라)
    repeatSecs:
      (spec.repeat_secs as number | undefined) === undefined ? "" : String(spec.repeat_secs),
    sendResolved: spec.send_resolved,
    nodes: (spec.nodes ?? []).join(", "),
    vms: (spec.vms ?? []).join(", "),
  };
}

/** 쉼표·공백으로 나눈 이름 목록 */
export function splitNames(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter((s) => s !== "");
}

export function integer(text: string): number | null {
  return /^\d+$/.test(text.trim()) ? Number(text.trim()) : null;
}

function decimal(text: string): number | null {
  const trimmed = text.trim();
  const n = Number(trimmed);
  return trimmed !== "" && Number.isFinite(n) ? n : null;
}

/** 폼의 오류(칸 → 번역 키). `taken`은 만들 때 이미 있는 규칙 이름이다. */
export function checkRuleForm(form: RuleForm, taken: string[] | null): Record<string, string> {
  const errors: Record<string, string> = {};
  if (taken) {
    if (!/^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(form.name)) {
      errors.name = "alertCreate.rule.errors.name";
    } else if (taken.includes(form.name)) {
      errors.name = "alertCreate.rule.errors.taken";
    }
  }
  if ((form.kind === "node_metric" || form.kind === "vm_metric") && decimal(form.value) === null) {
    errors.value = "alertCreate.rule.errors.value";
  }
  if (form.kind === "pool_usage") {
    const p = decimal(form.percent);
    if (p === null || p < 0 || p > 100) {
      errors.percent = "alertCreate.rule.errors.percent";
    }
  }
  if (
    form.kind === "node_link_down" &&
    form.ports.trim() !== "" &&
    !validPortGlob(form.ports.trim())
  ) {
    errors.ports = "alertCreate.rule.errors.ports";
  }
  if (
    isDr(form.kind) &&
    splitNames(form.plans).some((p) => !/^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(p))
  ) {
    errors.plans = "alertCreate.rule.errors.plans";
  }
  if (form.kind === "capacity_runway") {
    const d = integer(form.runwayDays);
    if (d === null || d < 1 || d > 365) {
      errors.runwayDays = "alertCreate.rule.errors.runwayDays";
    }
  }
  if (form.kind === "flow_denied") {
    const min = integer(form.flowMin);
    if (min === null || min < 1 || min > 1_000_000) {
      errors.flowMin = "flows.alert.errors.min";
    }
    const within = integer(form.flowWithin);
    if (within === null || within < 60 || within > 3600) {
      errors.flowWithin = "flows.alert.errors.within";
    }
  }
  if (!isEvent(form.kind)) {
    const f = integer(form.forSecs);
    if (f === null || f > 86_400) {
      errors.forSecs = "alertCreate.rule.errors.forSecs";
    }
    const r = repeatSecsOf(form);
    if (r === null || (r !== 0 && (r < 60 || r > 604_800))) {
      errors.repeatSecs = "alertCreate.rule.errors.repeatSecs";
    }
  }
  // 대상이 없으면 화면에만 울린다(계획 79).
  if (form.targets.length > 16) {
    errors.targets = "alerts.rules.errors.targets";
  }
  return errors;
}

export function conditionOf(form: RuleForm): AlertCondition {
  switch (form.kind) {
    case "node_metric":
      return {
        kind: "node_metric",
        metric: form.nodeMetric,
        op: form.op,
        value: decimal(form.value)!,
      };
    case "vm_metric":
      return { kind: "vm_metric", metric: form.vmMetric, op: form.op, value: decimal(form.value)! };
    case "pool_usage":
      return { kind: "pool_usage", percent: decimal(form.percent)! };
    case "task_failed": {
      const ops = splitNames(form.ops);
      return ops.length > 0 ? { kind: "task_failed", ops } : { kind: "task_failed" };
    }
    case "node_link_down": {
      const ports = form.ports.trim();
      return { kind: "node_link_down", role: form.role, ...(ports !== "" && { ports }) };
    }
    case "dr_rpo_exceeded":
    case "dr_run_failed":
    case "dr_source_returned":
    case "dr_replica_failed": {
      const plans = splitNames(form.plans);
      return plans.length > 0 ? { kind: form.kind, plans } : { kind: form.kind };
    }
    case "ha_capacity_insufficient":
      return { kind: form.kind, level: form.haLevel };
    case "overcommit_exceeded":
      return { kind: form.kind, resource: form.ocResource };
    case "flow_denied":
      return {
        kind: form.kind,
        verdict: form.flowVerdict,
        min: integer(form.flowMin)!,
        within_secs: integer(form.flowWithin)!,
      };
    case "capacity_runway":
      return {
        kind: form.kind,
        days: integer(form.runwayDays)!,
        ...(form.runwayResources.length > 0 && {
          // 서버와 같은 차례로 보낸다(고친 차례와 상관없이 같은 규칙).
          resources: RUNWAY_RESOURCES.filter((r) => form.runwayResources.includes(r)),
        }),
      };
    // 인증서 조건(계획 73)은 아직 폼에 없다(CONDITION_KINDS 밖). 받은 조건을 그대로, 없으면 서버 기본값으로 보낸다.
    case "certificate_expiring":
      return form.rawCondition?.kind === form.kind
        ? form.rawCondition
        : { kind: "certificate_expiring", days: 14 };
    case "certificate_renew_failed":
      return form.rawCondition?.kind === form.kind
        ? form.rawCondition
        : { kind: "certificate_renew_failed", failures: 3 };
    // 조건 트리(계획 82)는 편집기가 82-3에 생긴다 — 그때까지는 받은 트리를 그대로 보낸다.
    case "all":
    case "any":
    case "not":
      return form.rawCondition?.kind === form.kind
        ? form.rawCondition
        : { kind: form.kind, of: [] };
    default:
      // 하드웨어 조건(계획 82-6)은 빌더가 고친다 — 받은 조건이 있으면 그대로 보낸다.
      return form.rawCondition?.kind === form.kind
        ? form.rawCondition
        : ({ kind: form.kind } as AlertCondition);
  }
}

/**
 * 조건이 받는 거르기: 하나짜리는 `takesNodes`·`aboutVms`, 묶음(계획 82)은 잎 가운데 하나라도 노드 거르기를 못 받으면
 * `nodes` 없음, 대상이 VM인 트리만 `vms`(서버 `AlertRuleSpec::validate`)
 */
export function filtersOf(c: AlertCondition): { nodes: boolean; vms: boolean } {
  if (c.kind !== "all" && c.kind !== "any" && c.kind !== "not") {
    return { nodes: takesNodes(c.kind), vms: aboutVms(c.kind) };
  }
  const root = fromTerm(c);
  return {
    nodes: leaves(root).every((b) => isGroup(b.cond) || takesNodes((b.cond as Leaf).kind)),
    vms: (treeShape(root).subject ?? "node") === "vm",
  };
}

/**
 * 보낼 규칙. 이벤트 조건은 지속 시간이 0이고 반복이 없다(서버 기본값). `vms`는 VM 조건에만,
 * `nodes`는 노드로 거를 수 있는 조건에만(`filtersOf`) 보낸다(서버가 다른 조합을 거절한다). 조건 트리(계획 82)는
 * 빌더가 만든 조건과 규칙 지속 시간(`tree`)을 준다.
 */
export function ruleSpecOf(
  form: RuleForm,
  tree?: { condition: AlertCondition; forSecs: number },
): AlertRuleSpec {
  const condition = tree?.condition ?? conditionOf(form);
  const event = !tree && isEvent(form.kind);
  const filters = filtersOf(condition);
  const nodes = filters.nodes ? splitNames(form.nodes) : [];
  const vms = filters.vms ? splitNames(form.vms) : [];
  return {
    enabled: form.enabled,
    condition,
    for_secs: event ? 0 : tree ? tree.forSecs : integer(form.forSecs)!,
    severity: form.severity,
    targets: form.targets,
    repeat_secs: event ? DEFAULT_REPEAT_SECS : repeatSecsOf(form)!,
    send_resolved: form.sendResolved,
    ...(nodes.length > 0 && { nodes }),
    ...(vms.length > 0 && { vms }),
  };
}

/** 규칙 표의 묶음(계획 85-7 — 무엇을 지켜보는가). 차례가 표의 차례다. */
export const RULE_GROUPS = [
  "node",
  "vm",
  "storage",
  "ha",
  "dr",
  "sdn",
  "hardware",
  "other",
] as const;
export type RuleGroup = (typeof RULE_GROUPS)[number];

/** 조건 하나의 묶음. 조건 트리는 첫 잎의 것이다. */
export function conditionGroup(c: AlertCondition): RuleGroup {
  if (c.kind === "all" || c.kind === "any" || c.kind === "not") {
    const first = c.of[0];
    return first ? conditionGroup(first) : "other";
  }
  const kind = c.kind;
  if (isHwKind(kind)) return "hardware";
  if (isSdn(kind)) return "sdn";
  if (isDr(kind)) return "dr";
  if (isCapacity(kind) || kind === "ha_recovery" || kind === "ha_check_observed") return "ha";
  if (kind.startsWith("ft_")) return "ha";
  if (isBackupStore(kind) || kind === "backup_job_failed" || kind === "pool_usage") {
    return "storage";
  }
  if (kind === "vm_metric" || kind === "vm_failed" || kind === "flow_denied") return "vm";
  if (kind.startsWith("node_") || isLink(kind)) return "node";
  return "other";
}
