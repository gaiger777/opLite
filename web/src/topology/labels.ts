import { gatewayText } from "@/topology/TopologyList";
import type { Topology } from "@/topology/topology";
import { networkDetail, type VItem, type VScene } from "@/topology/vertical";

type Translate = (key: string, values?: Record<string, unknown>) => string;

/** 원소 열쇠 → 화면 읽기 이름("라우터 r1, 인터페이스 2개, 활성 게이트웨이 n2"). 장면마다 한 번 센다 — 이름마다 VM을 훑지
 * 않게 네트워크마다 VM 수를 먼저 만든다(리뷰 1 I5). */
export function itemLabels(t: Translate, graph: Topology, scene: VScene): Map<string, string> {
  const nets = new Map(graph.networks.map((n) => [n.id, n]));
  const perNet = new Map<string, number>();
  for (const vm of graph.vms) {
    for (const id of new Set(vm.nics.map((nic) => nic.network))) {
      perNet.set(id, (perNet.get(id) ?? 0) + 1);
    }
  }
  const label = (item: VItem): string => {
    switch (item.kind) {
      case "network":
      case "simple":
      case "provider": {
        const text = t(`topology.aria.${item.kind}`, {
          name: item.label,
          detail:
            (item.net && networkDetail(item.net)) ?? t(`topology.kind.${item.net?.kind ?? "sdn"}`),
          count: perNet.get(item.id) ?? 0,
        });
        return item.shared
          ? `${text}, ${t("topology.aria.shared", {
              count: item.shared.count,
              names: item.shared.others.join(", "),
            })}`
          : text;
      }
      case "router": {
        const gateway = item.router ? gatewayText(t, item.router.gateway) : "";
        const folded = item.router?.folded;
        return folded
          ? t("topology.aria.routerFolded", {
              name: item.label,
              detail: `${t("topology.v.nets", { count: folded.networks })}, ${t("topology.v.vms", { count: folded.vms })}`,
              gateway,
            })
          : t("topology.aria.router", {
              name: item.label,
              count: item.router?.interfaces ?? 0,
              gateway,
            });
      }
      case "group":
        return t(item.folded ? "topology.aria.groupOpen" : "topology.aria.groupClose", {
          name: item.label,
        });
      case "vm":
        return t("topology.aria.vm", {
          name: item.label,
          power: item.vm ? t(`vms.phase.${item.vm.power}`) : "",
          ips: item.vm?.ips.join(", ") || "—",
        });
      case "lb":
        return t("topology.aria.lb", {
          name: item.label,
          vip: item.lb?.vip ?? "—",
          online: item.lb?.online ?? 0,
          total: item.lb?.total ?? 0,
        });
      case "more":
        return t("topology.aria.more", {
          count: item.count ?? 0,
          network: nets.get(item.id)?.name ?? "",
        });
      case "fold":
        return t("topology.aria.fold", { network: nets.get(item.id)?.name ?? "" });
    }
  };
  return new Map(scene.items.map((it) => [it.key, label(it)]));
}
