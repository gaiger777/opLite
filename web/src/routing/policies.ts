// 라우터 정책(계획 139-3)의 폼 줄과 순수 도움 함수. 서버 `RouterSpec::validate`의 흔한 검사만 먼저 본다(나머지는 서버가).
import type { components } from "@/api/schema";
import { cidrFamily, validPorts } from "@/security-groups/rules";
import { ipFamily } from "@/sdn/ips";

export type RouterPolicy = components["schemas"]["RouterPolicy"];
export type PolicyProtocol = components["schemas"]["PolicyProtocol"];

/** 서버의 `MAX_POLICIES`·`MAX_POLICY_PRIORITY` */
export const MAX_POLICIES = 64;
export const MAX_POLICY_PRIORITY = 32767;

export interface PolicyForm {
  priority: string;
  /** 빈 글이면 어디서 들어왔든 */
  fromNetwork: string;
  source: string;
  destination: string;
  /** 빈 글이면 모든 프로토콜 */
  protocol: "" | PolicyProtocol;
  ports: string;
  action: "reroute" | "drop" | "allow";
  nexthop: string;
  description: string;
}

export function emptyPolicy(): PolicyForm {
  return {
    priority: "",
    fromNetwork: "",
    source: "",
    destination: "",
    protocol: "",
    ports: "",
    action: "reroute",
    nexthop: "",
    description: "",
  };
}

export type PolicyField = "priority" | "condition" | "source" | "destination" | "ports" | "nexthop";

/** 폼의 첫 오류(칸, 번역 키). 없으면 null. */
export function policyError(
  form: PolicyForm,
  taken: number[],
): { field: PolicyField; key: string } | null {
  const priority = Number(form.priority);
  if (!/^\d+$/.test(form.priority.trim()) || priority < 1 || priority > MAX_POLICY_PRIORITY) {
    return { field: "priority", key: "router.policy.errors.priority" };
  }
  if (taken.includes(priority)) {
    return { field: "priority", key: "router.policy.errors.priorityTaken" };
  }
  const source = form.source.trim();
  const destination = form.destination.trim();
  if (form.fromNetwork === "" && source === "" && destination === "" && form.protocol === "") {
    return { field: "condition", key: "router.policy.errors.condition" };
  }
  const families: (4 | 6 | undefined)[] = [];
  for (const [field, text] of [
    ["source", source],
    ["destination", destination],
  ] as const) {
    if (text !== "") {
      const family = cidrFamily(text);
      if (family === undefined) {
        return { field, key: "router.policy.errors.cidr" };
      }
      families.push(family);
    }
  }
  if (form.ports.trim() !== "") {
    if (form.protocol !== "tcp" && form.protocol !== "udp") {
      return { field: "ports", key: "router.policy.errors.portsProtocol" };
    }
    if (!validPorts(form.ports.trim())) {
      return { field: "ports", key: "router.policy.errors.ports" };
    }
  }
  if (form.action === "reroute") {
    const family = ipFamily(form.nexthop.trim());
    if (family === undefined) {
      return { field: "nexthop", key: "router.policy.errors.nexthop" };
    }
    families.push(family);
  }
  if (families.some((f) => f !== families[0])) {
    return { field: "nexthop", key: "router.policy.errors.family" };
  }
  return null;
}

/** 검사를 넘은 폼의 `RouterPolicy`(빈 칸은 보내지 않는다) */
export function toPolicy(form: PolicyForm): RouterPolicy {
  const action: RouterPolicy["action"] =
    form.action === "reroute"
      ? { type: "reroute", nexthop: form.nexthop.trim() }
      : { type: form.action };
  const text = (s: string) => (s.trim() === "" ? undefined : s.trim());
  return {
    priority: Number(form.priority),
    action,
    ...(form.fromNetwork !== "" && { from_network: form.fromNetwork }),
    ...(text(form.source) && { source: text(form.source) }),
    ...(text(form.destination) && { destination: text(form.destination) }),
    ...(form.protocol !== "" && { protocol: form.protocol }),
    ...(text(form.ports) && { ports: text(form.ports) }),
    ...(text(form.description) && { description: text(form.description) }),
  };
}

/** 정책을 우선순위가 큰 것부터(OVN이 보는 차례) */
export function byPriority(policies: RouterPolicy[]): RouterPolicy[] {
  return [...policies].sort((a, b) => b.priority - a.priority);
}
