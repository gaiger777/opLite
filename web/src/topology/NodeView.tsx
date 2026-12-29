// 노드 배치 보기: 네트워크(줄) × 노드(열)에 놓인 VM. 노드를 고르면 그 노드가 멈출 때 받는 영향이 아래에 나온다.
import { cn } from "cn";
import { Server } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { impactOf, keyOf, type Selection, type SelKind, vmsByNetwork } from "@/topology/model";
import { KIND_ICON, networkText, VmCard } from "@/topology/parts";
import type { Topology } from "@/topology/topology";

/** 한 칸에 이름으로 보이는 VM 수. 나머지는 수로 */
const SHOWN = 4;
/** 영향 글에 이름으로 적는 수 */
const NAMED = 8;

export function NodeView({
  graph,
  all,
  nodes,
  selection,
  related,
  onSelect,
}: {
  graph: Topology;
  /** 거르지 않은 구성도(노드 장애의 영향은 검색과 상관없이 전체로 센다) */
  all: Topology;
  /** 열(모든 노드 이름 — 거르기와 상관없이) */
  nodes: string[];
  selection: Selection | null;
  related: Set<string> | null;
  onSelect(kind: SelKind, id: string): void;
}) {
  const { t } = useTranslation();
  const [chosen, setChosen] = useState<string | null>(null);
  const node = chosen && nodes.includes(chosen) ? chosen : null;
  const vms = useMemo(() => vmsByNetwork(graph), [graph]);
  const rows = [...graph.networks].sort((a, b) => a.name.localeCompare(b.name));
  // 놓이지 않은(꺼진) VM이 있을 때만 마지막 열
  const columns: (string | null)[] = [...nodes, ...(graph.vms.some((v) => !v.node) ? [null] : [])];
  return (
    <div className="flex flex-col gap-4">
      <div className="overflow-x-auto rounded-xl border bg-card">
        <Table aria-label={t("topology.nodes.table")}>
          <TableHeader>
            <TableRow>
              <TableHead className="min-w-44">{t("topology.networkFilter")}</TableHead>
              {columns.map((name) => (
                <TableHead key={name ?? ""} className="min-w-48 py-2">
                  {name === null ? (
                    t("topology.nodes.unplaced")
                  ) : (
                    <button
                      type="button"
                      aria-pressed={node === name}
                      title={t("topology.nodes.pick")}
                      onClick={() => setChosen(node === name ? null : name)}
                      className={cn(
                        "flex items-center gap-2 rounded-lg border bg-card px-3 py-1.5 text-foreground outline-none hover:border-foreground/40 focus-visible:ring-2 focus-visible:ring-ring",
                        node === name && "border-brand ring-2 ring-brand",
                      )}
                    >
                      <Server aria-hidden className="size-4" />
                      <span className="font-medium">{name}</span>
                      <span className="text-xs text-muted-foreground">
                        {t("topology.v.vms", {
                          count: graph.vms.filter((v) => v.node === name).length,
                        })}
                      </span>
                    </button>
                  )}
                </TableHead>
              ))}
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((net) => {
              const lbs = graph.load_balancers.filter((l) => l.network === net.id).length;
              return (
                <TableRow
                  key={net.id}
                  className={cn(!node && related?.has(keyOf("network", net.id)) && "bg-brand/5")}
                >
                  <TableHead scope="row" className="h-auto py-3 align-top font-normal">
                    <button
                      type="button"
                      aria-pressed={selection?.kind === "network" && selection.id === net.id}
                      onClick={() => onSelect("network", net.id)}
                      className="flex items-start gap-2 rounded text-left outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <KIND_ICON.network
                        aria-hidden
                        className="mt-0.5 size-4 shrink-0 text-brand"
                      />
                      <span>
                        <span className="block text-sm font-medium text-foreground">
                          {net.name}
                        </span>
                        <span className="block text-xs text-muted-foreground">
                          {networkText(t, net)}
                        </span>
                        {lbs > 0 && (
                          <span className="block text-xs text-muted-foreground">
                            {t("topology.v.lbs", { count: lbs })}
                          </span>
                        )}
                      </span>
                    </button>
                  </TableHead>
                  {columns.map((name) => {
                    const here = (vms.get(net.id) ?? []).filter((v) => (v.node ?? null) === name);
                    return (
                      <TableCell key={name ?? ""} className="py-3 align-top">
                        {here.length === 0 ? (
                          <span className="text-xs text-muted-foreground">
                            {t("topology.path.noVms")}
                          </span>
                        ) : (
                          <ul className="flex flex-col gap-2">
                            {here.slice(0, SHOWN).map((vm) => (
                              <li key={vm.id}>
                                <VmCard
                                  vm={vm}
                                  network={net.id}
                                  showNode={false}
                                  selected={selection?.kind === "vm" && selection.id === vm.id}
                                  lit={
                                    node !== null
                                      ? vm.node === node
                                      : !!related?.has(keyOf("vm", vm.id))
                                  }
                                  onSelect={() => onSelect("vm", vm.id)}
                                />
                              </li>
                            ))}
                            {here.length > SHOWN && (
                              <li
                                className="px-1 text-xs text-muted-foreground"
                                title={here
                                  .slice(SHOWN)
                                  .map((v) => v.name)
                                  .join(", ")}
                              >
                                {t("topology.nodes.rest", { count: here.length - SHOWN })}
                              </li>
                            )}
                          </ul>
                        )}
                      </TableCell>
                    );
                  })}
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      </div>
      {node === null ? (
        <p className="text-sm text-muted-foreground">{t("topology.nodes.hint")}</p>
      ) : (
        <ImpactPanel graph={all} node={node} />
      )}
    </div>
  );
}

function ImpactPanel({ graph, node }: { graph: Topology; node: string }) {
  const { t } = useTranslation();
  const { vms, lbs, routers } = useMemo(() => impactOf(graph, node), [graph, node]);
  const names = (list: string[]) =>
    list.length > NAMED
      ? t("topology.nodes.namesMore", {
          names: list.slice(0, NAMED).join(", "),
          count: list.length - NAMED,
        })
      : list.join(", ");
  const stopped = lbs.filter((l) => l.after === 0);
  const kept = lbs.filter((l) => l.after > 0);
  const change = (list: typeof lbs) =>
    names(list.map((l) => `${l.lb.name} (${l.before} → ${l.after})`));
  const facts: { title: string; text: string; bad?: boolean }[] = [
    { title: t("topology.nodes.vms", { count: vms.length }), text: names(vms.map((v) => v.name)) },
  ];
  if (stopped.length > 0)
    facts.push({
      title: t("topology.nodes.lbsDown", { count: stopped.length }),
      text: change(stopped),
      bad: true,
    });
  if (kept.length > 0)
    facts.push({
      title: t("topology.nodes.lbsKept", { count: kept.length }),
      text: change(kept),
    });
  if (routers.length > 0)
    facts.push({
      title: t("topology.nodes.gateways", { count: routers.length }),
      text: names(routers.map((r) => r.name)),
    });
  return (
    <section
      aria-label={t("topology.nodes.impact", { node })}
      className="flex flex-wrap gap-x-10 gap-y-4 rounded-xl border bg-card px-5 py-4"
    >
      <h2 className="text-base font-semibold">{t("topology.nodes.impact", { node })}</h2>
      {facts.map((f) => (
        <div key={f.title} className="max-w-md min-w-0">
          <p className={cn("text-sm font-medium", f.bad && "text-danger-fg")}>{f.title}</p>
          {f.text && <p className="text-sm text-muted-foreground">{f.text}</p>}
        </div>
      ))}
    </section>
  );
}
