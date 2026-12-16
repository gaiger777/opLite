// 시뮬레이션의 상황 카드(계획 116 — 설정이 어렵다는 사용자 말): 쉬운 질문 넷("노드 하나가 죽으면?" …)을 지금 클러스터 값으로
// 채우고(가장 바쁜 노드, 지금 VM의 흔한 크기), 결과를 문장으로 풀고, "바꿔 보기" 고침을 낸다. 그리기와 떨어져 있어 시험이 바로
// 부른다. 서버 API(`POST /simulate`의 단계 넷)는 그대로다.
import type { TFunction } from "i18next";

import type { Node, Vm } from "@/api/types";
import type { HaReadiness, SimStepResult } from "@/capacity/api";
import type { StepForm, StepKind } from "@/capacity/model";
import { formatCapacity } from "@/lib/format";

export const SCENARIOS: readonly StepKind[] = ["fail", "add_vms", "add_nodes", "drain"];

/** 상황을 채우는 데 쓰는 지금 클러스터의 값 */
export interface ClusterFacts {
  /** 노드(위트니스 빼고) — VM 많은 차례, 같으면 이름 차례 */
  hosts: { name: string; vms: number }[];
  /** 지금 VM의 흔한 크기(가운데 값) — VM이 없으면 2 vCPU · 4 GiB */
  vcpus: number;
  memoryGib: number;
  /** 지금 VM의 절반 넘게 HA인지 */
  ha: boolean;
}

const median = (xs: number[]) => {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.floor((s.length - 1) / 2)]!;
};

export function clusterFacts(nodes: readonly Node[], vms: readonly Vm[]): ClusterFacts {
  const real = vms.filter((v) => !v.spec.template);
  const count = (n: Node) =>
    real.filter((v) => {
      const at = v.status.node ?? v.spec.node;
      return at === n.id || at === n.name;
    }).length;
  const hosts = nodes
    .filter((n) => !n.spec.witness)
    .map((n) => ({ name: n.name, vms: count(n) }))
    .sort((a, b) => b.vms - a.vms || a.name.localeCompare(b.name));
  if (real.length === 0) {
    return { hosts, vcpus: 2, memoryGib: 4, ha: true };
  }
  const vcpus = median(real.map((v) => (v.spec.cpu.sockets ?? 1) * v.spec.cpu.cores));
  // 0.5 GiB 단위로
  const memoryGib = Math.max(0.5, Math.round(median(real.map((v) => v.spec.memory_mib)) / 512) / 2);
  const ha = real.filter((v) => v.spec.ha).length * 2 > real.length;
  return { hosts, vcpus, memoryGib, ha };
}

/** 가장 바쁜 노드(VM이 가장 많은) — 노드가 없으면 "" */
export const busiest = (f: ClusterFacts) => f.hosts[0]?.name ?? "";

/** 상황의 처음 값 — 한 번 눌러 바로 뜻 있는 시뮬레이션이 되게 */
export function scenarioDefaults(kind: StepKind, f: ClusterFacts): StepForm {
  const node = busiest(f);
  switch (kind) {
    case "fail":
      return { kind, nodes: node ? [node] : [], tag: "" };
    case "add_vms":
      return {
        kind,
        count: "5",
        vcpus: String(f.vcpus),
        memoryGib: String(f.memoryGib),
        pool: "",
        diskGib: "",
        ha: f.ha ? "*" : "",
      };
    case "add_nodes":
      return { kind, like: node, count: "1" };
    case "drain":
      return { kind, node };
  }
}

/** "바꿔 보기" 고침 하나: 단추 글(번역 키·값)과 바뀐 단계 */
export interface Tweak {
  id: string;
  key: string;
  values: Record<string, string | number>;
  form: StepForm;
}

/** 결과 아래의 "바꿔 보기": 다른 노드로, 두 배로, 더 큰 VM으로, 한 대 더 */
export function tweaks(form: StepForm, f: ClusterFacts): Tweak[] {
  const others = (now: string) =>
    f.hosts
      .map((h) => h.name)
      .filter((n) => n !== now)
      .slice(0, 3);
  switch (form.kind) {
    case "fail": {
      const now = form.nodes[0] ?? "";
      const out: Tweak[] = others(now).map((node) => ({
        id: `fail-${node}`,
        key: "capacityPlan.scn.tweak.otherNode",
        values: { node },
        form: { ...form, nodes: [node], tag: "" },
      }));
      // 노드가 셋 이상이면 둘이 함께 죽는 경우
      const second = others(now)[0];
      if (form.nodes.length === 1 && f.hosts.length >= 3 && second) {
        out.push({
          id: "fail-two",
          key: "capacityPlan.scn.tweak.twoNodes",
          values: { nodes: `${now}, ${second}` },
          form: { ...form, nodes: [now, second].sort(), tag: "" },
        });
      }
      return out;
    }
    case "add_vms": {
      const count = Number(form.count) || 1;
      const out: Tweak[] = [
        {
          id: "vms-double",
          key: "capacityPlan.scn.tweak.moreVms",
          values: { count: count * 2 },
          form: { ...form, count: String(Math.min(500, count * 2)) },
        },
        {
          id: "vms-bigger",
          key: "capacityPlan.scn.tweak.biggerVms",
          values: {
            vcpus: (Number(form.vcpus) || 1) * 2,
            memory: (Number(form.memoryGib) || 1) * 2,
          },
          form: {
            ...form,
            vcpus: String((Number(form.vcpus) || 1) * 2),
            memoryGib: String((Number(form.memoryGib) || 1) * 2),
          },
        },
      ];
      if (count > 1) {
        out.push({
          id: "vms-half",
          key: "capacityPlan.scn.tweak.fewerVms",
          values: { count: Math.ceil(count / 2) },
          form: { ...form, count: String(Math.ceil(count / 2)) },
        });
      }
      return out;
    }
    case "add_nodes": {
      const count = Number(form.count) || 1;
      return [
        {
          id: "nodes-more",
          key: "capacityPlan.scn.tweak.moreNodes",
          values: { count: count + 1 },
          form: { ...form, count: String(Math.min(32, count + 1)) },
        },
      ];
    }
    case "drain":
      return others(form.node).map((node) => ({
        id: `drain-${node}`,
        key: "capacityPlan.scn.tweak.otherNode",
        values: { node },
        form: { ...form, node },
      }));
  }
}

/** "node-a 2대, node-c 1대" — 이름마다 센 것 */
function spread(t: TFunction, names: readonly string[]): string {
  const by = new Map<string, number>();
  for (const n of names) by.set(n, (by.get(n) ?? 0) + 1);
  return [...by].map(([node, count]) => t("capacityPlan.scn.onNode", { node, count })).join(", ");
}

/**
 * 단계 결과를 쉬운 문장으로: "svc02 노드가 죽으면 HA VM 3대 중 2대는 svc01에서 켜지고 1대는 자리가 없어 못 켭니다." + 모자란
 * 메모리(못 켠 VM의 메모리 합 — `vms`에서 찾은 것만) + 꺼진 채 남는 VM + 넘치는 노드. `form`은 돌린 단계(노드 더하기의 본뜬 노드).
 */
export function resultSentences(
  t: TFunction,
  result: SimStepResult,
  form: StepForm,
  vms: readonly Vm[],
): string[] {
  const out: string[] = [];
  if ("fail" in result) {
    const r = result.fail;
    const nodes = r.failed.join(", ");
    const stranded = r.stranded.filter((s) => !s.stays_stopped);
    const kept = r.stranded.length - stranded.length;
    const total = r.moves.length + stranded.length;
    const targets = spread(
      t,
      r.moves.map((m) => m.to_name),
    );
    if (total === 0) {
      out.push(t("capacityPlan.scn.say.failNothing", { nodes }));
    } else if (stranded.length === 0) {
      out.push(t("capacityPlan.scn.say.failAll", { nodes, count: total, targets }));
    } else if (r.moves.length === 0) {
      out.push(t("capacityPlan.scn.say.failNone", { nodes, count: total }));
    } else {
      out.push(
        t("capacityPlan.scn.say.failSome", {
          nodes,
          count: total,
          moved: r.moves.length,
          targets,
          stranded: stranded.length,
        }),
      );
    }
    const need = stranded.reduce(
      (sum, s) => sum + (vms.find((v) => v.id === s.vm)?.spec.memory_mib ?? 0),
      0,
    );
    if (need > 0) {
      out.push(t("capacityPlan.scn.say.need", { memory: formatCapacity(need) }));
    }
    if (r.not_ha.length + kept > 0) {
      out.push(t("capacityPlan.scn.say.notHa", { count: r.not_ha.length + kept }));
    }
    const over = r.nodes_after.filter((n) => n.overcommitted || n.oom_risk).map((n) => n.name);
    if (over.length > 0) {
      out.push(t("capacityPlan.scn.say.over", { nodes: over.join(", ") }));
    }
    return out;
  }
  if ("add_vms" in result) {
    const r = result.add_vms;
    const refused = r.refused ?? [];
    const total = r.placed.length + refused.length;
    const where = spread(
      t,
      r.placed.map((p) => p.node_name),
    );
    if (refused.length === 0) {
      out.push(t("capacityPlan.scn.say.vmsAll", { count: total, where }));
    } else if (r.placed.length === 0) {
      out.push(t("capacityPlan.scn.say.vmsNone", { count: total }));
    } else {
      out.push(
        t("capacityPlan.scn.say.vmsSome", {
          count: total,
          placed: r.placed.length,
          where,
          refused: refused.length,
        }),
      );
    }
    for (const p of (r.pools ?? []).filter((p) => p.overflows)) {
      out.push(t("capacityPlan.scn.say.poolOver", { pool: p.pool }));
    }
    return out;
  }
  if ("add_nodes" in result) {
    const r = result.add_nodes;
    out.push(
      t("capacityPlan.scn.say.nodes", {
        like: form.kind === "add_nodes" ? form.like : "",
        count: r.nodes.length,
        cpus: r.cpus,
        memory: formatCapacity(r.memory_mib),
      }),
    );
    if (r.shared_pools.length === 0) {
      out.push(t("capacityPlan.scn.say.noShared"));
    }
    return out;
  }
  const r = result.drain;
  const blocked = r.blocked ?? [];
  const total = r.moved.length + blocked.length;
  const where = spread(
    t,
    r.moved.map((m) => m.to_name),
  );
  if (total === 0) {
    out.push(t("capacityPlan.scn.say.drainEmpty", { node: r.node }));
  } else if (blocked.length === 0) {
    out.push(t("capacityPlan.scn.say.drainAll", { node: r.node, count: total, where }));
  } else {
    out.push(
      t("capacityPlan.scn.say.drainSome", {
        node: r.node,
        count: total,
        moved: r.moved.length,
        where: where || "—",
        blocked: blocked.length,
      }),
    );
  }
  return out;
}

/** 끝 상태의 N+1 한 문장 */
export function readinessSentence(t: TFunction, readiness: HaReadiness | null | undefined) {
  if (!readiness) return null;
  return t(`capacityPlan.scn.say.after.${readiness.level}`);
}
