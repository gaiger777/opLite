// 고른 항목의 칸(그림 아래 — 고를 때 그림이 움직이지 않는다): 상태, 외부부터의 통신 경로(단계), 상세 화면으로 가는 단추
import { X } from "lucide-react";
import { useTranslation } from "react-i18next";

import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { isDown, keyOf, powerGroup, type Selection, type SelKind } from "@/topology/model";
import { gatewayText, healthText, networkText, vipText, vmText } from "@/topology/parts";
import type { Topology } from "@/topology/topology";

/** 한 단계에 이름으로 보이는 수 */
const SHOWN = 6;
const VM_CHIP = {
  running: "success",
  stopped: "neutral",
  failed: "danger",
  busy: "info",
} as const satisfies Record<string, StatusTone>;

interface Step {
  kind: SelKind;
  id: string;
  name: string;
  text: string;
}

export function SelectionPanel({
  graph,
  selection,
  related,
  onSelect,
  onOpen,
  onClose,
}: {
  graph: Topology;
  selection: Selection;
  related: Set<string>;
  onSelect(kind: SelKind, id: string): void;
  onOpen(): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const on = (kind: SelKind) => (x: { id: string }) => related.has(keyOf(kind, x.id));
  const nets = new Map(graph.networks.map((n) => [n.id, n]));
  const steps: Step[][] = [
    graph.networks
      .filter((n) => n.kind === "provider")
      .filter(on("external"))
      .map((n) => ({ kind: "external", id: n.id, name: n.name, text: networkText(t, n) })),
    graph.routers.filter(on("router")).map((r) => ({
      kind: "router",
      id: r.id,
      name: r.name,
      text: r.external ? gatewayText(t, r.gateway) : t("topology.path.none"),
    })),
    graph.networks
      .filter((n) => n.kind !== "provider")
      .filter(on("network"))
      .map((n) => ({ kind: "network", id: n.id, name: n.name, text: networkText(t, n) })),
    graph.load_balancers.filter(on("lb")).map((l) => ({
      kind: "lb",
      id: l.id,
      name: l.name,
      text: vipText(l),
    })),
    graph.vms.filter(on("vm")).map((v) => ({
      kind: "vm",
      id: v.id,
      name: v.name,
      text: [vmText(t, v), v.node].filter(Boolean).join(" · "),
    })),
  ];
  const self = steps.flat().find((s) => s.kind === selection.kind && s.id === selection.id);
  // 물리 네트워크를 네트워크로 고르면 외부 단계에 있다
  const name =
    self?.name ??
    nets.get(selection.id)?.name ??
    (selection.kind === "outside"
      ? t(`topology.path.${selection.id as "none" | "hidden" | "bridge" | "isolated"}`)
      : "");
  const status = ((): { tone: StatusTone; text: string } | null => {
    switch (selection.kind) {
      case "vm": {
        const vm = graph.vms.find((v) => v.id === selection.id)!;
        return { tone: VM_CHIP[powerGroup(vm.power)], text: t(`vms.phase.${vm.power}`) };
      }
      case "lb": {
        const lb = graph.load_balancers.find((l) => l.id === selection.id)!;
        const healthy = lb.members.length > 0 && lb.members.every((m) => m.health === "online");
        return {
          tone: lb.members.some(isDown) ? "danger" : healthy ? "success" : "neutral",
          text: healthText(t, lb),
        };
      }
      case "router": {
        const r = graph.routers.find((x) => x.id === selection.id)!;
        return {
          tone:
            r.gateway.state === "active"
              ? "success"
              : r.gateway.state === "no-candidate"
                ? "danger"
                : "neutral",
          text: gatewayText(t, r.gateway),
        };
      }
      default:
        return null;
    }
  })();
  return (
    <aside
      aria-label={t("topology.panel.label")}
      className="flex flex-col gap-3 rounded-xl border bg-card p-4"
    >
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <p className="text-xs text-muted-foreground">{t(`topology.panel.${selection.kind}`)}</p>
          <h2 className="text-lg font-semibold break-words">{name}</h2>
        </div>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("topology.panel.close")}
          onClick={onClose}
        >
          <X aria-hidden />
        </Button>
      </div>
      {status && (
        <span>
          <StatusChip tone={status.tone}>{status.text}</StatusChip>
        </span>
      )}
      <h3 className="text-xs font-medium text-muted-foreground">{t("topology.path.title")}</h3>
      <ol className="flex flex-col gap-x-10 gap-y-3 sm:flex-row sm:flex-wrap">
        {steps
          .filter((s) => s.length > 0)
          .map((level, i) => (
            <li key={level[0]!.kind} className="flex min-w-0 gap-2.5 sm:max-w-64">
              <span
                aria-hidden
                className="flex size-5 shrink-0 items-center justify-center rounded-full bg-brand/10 text-xs font-medium text-brand"
              >
                {i + 1}
              </span>
              <ul className="flex min-w-0 flex-1 flex-col gap-1.5">
                {level.slice(0, SHOWN).map((s) => (
                  <li key={s.id} className="min-w-0">
                    {s === self ? (
                      <span aria-current="true" className="block text-sm font-semibold break-words">
                        {s.name}
                      </span>
                    ) : (
                      <button
                        type="button"
                        onClick={() => onSelect(s.kind, s.id)}
                        className="block max-w-full rounded text-left text-sm break-words outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        {s.name}
                      </button>
                    )}
                    <span className="block text-xs break-words text-muted-foreground tabular-nums">
                      {t(`topology.panel.${s.kind}`)} · {s.text}
                    </span>
                  </li>
                ))}
                {level.length > SHOWN && (
                  <li className="text-xs text-muted-foreground">
                    {t("topology.nodes.rest", { count: level.length - SHOWN })}
                  </li>
                )}
              </ul>
            </li>
          ))}
      </ol>
      {selection.kind !== "outside" && (
        <Button variant="outline" className="self-start" onClick={onOpen}>
          {t("topology.panel.open")}
        </Button>
      )}
    </aside>
  );
}
