// 부하 분산 프록시(계획 178-2)의 폼과 검사(서버 `LbProxy::validate`와 같은 범위)
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";

export type LbProxy = components["schemas"]["LbProxy"];

/** 모든 노드가 알려야 쓸 수 있는 기능 */
const LB_PROXY_FEATURE = "lb-proxy";

/** 글 입력 그대로 */
export interface ProxyForm {
  count: string;
  vcpus: string;
  memory: string;
  /** 프록시 VM을 둘 VM 폴더(빈 글은 루트) */
  folder: string;
}

export type ProxyErrors = Partial<Record<keyof ProxyForm, string>>;

export function proxyForm(p?: LbProxy, folder = ""): ProxyForm {
  return {
    count: String(p?.count ?? 2),
    vcpus: String(p?.vcpus ?? 1),
    memory: String(p?.memory_mib ?? 256),
    folder: p ? (p.folder ?? "") : folder,
  };
}

export function checkProxy(form: ProxyForm): { errors: ProxyErrors; value: LbProxy } {
  const errors: ProxyErrors = {};
  const number = (key: "count" | "vcpus" | "memory", min: number, max: number) => {
    const n = /^\d+$/.test(form[key].trim()) ? Number(form[key]) : NaN;
    if (!(n >= min && n <= max)) {
      errors[key] = `lbProxy.errors.${key}`;
    }
    return n;
  };
  const value: LbProxy = {
    count: number("count", 2, 4),
    vcpus: number("vcpus", 1, 8),
    memory_mib: number("memory", 256, 8192),
    ...(form.folder && { folder: form.folder }),
  };
  return { errors, value };
}

export function sameProxy(a: LbProxy | undefined, b: LbProxy | undefined): boolean {
  return (
    (a === undefined) === (b === undefined) &&
    a?.count === b?.count &&
    a?.vcpus === b?.vcpus &&
    a?.memory_mib === b?.memory_mib &&
    a?.folder === b?.folder
  );
}

/** 프록시를 고를 수 있는지. 노드를 읽을 수 없으면 모르므로 고르게 두고 서버가 알린다. */
export type ProxySupport = "yes" | "old-nodes" | "no-host";

export function proxySupport(nodes: readonly Node[] | undefined): ProxySupport {
  if (!nodes) {
    return "yes";
  }
  if (!nodes.every((n) => (n.status.features ?? []).includes(LB_PROXY_FEATURE))) {
    return "old-nodes";
  }
  return nodes.some((n) => n.status.containers?.isolation?.ready === true) ? "yes" : "no-host";
}

type Translate = (key: string, values?: Record<string, unknown>) => string;

/** 서버가 `status.proxy.last_error`에 적는 영어 문제(`orbivisor-api` `lb_proxy.rs`). 모르는 꼴은 그대로다. */
export function proxyProblem(t: Translate, text: string): string {
  const late = /^(\S+) was not ready in (\d+) seconds: (.+)$/s.exec(text);
  if (late) {
    const [, vm, secs, why] = late;
    return why === "it did not answer"
      ? t("lbProxy.problems.noAnswer", { vm, secs })
      : t("lbProxy.problems.notReady", { vm, secs, reason: why });
  }
  const create = /^cannot create a proxy: (.+)$/s.exec(text);
  if (create) {
    return t("lbProxy.problems.create", { reason: create[1] });
  }
  return text.startsWith("too many old proxies are waiting to be deleted")
    ? t("lbProxy.problems.tooManyOld")
    : text;
}
