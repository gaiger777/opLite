import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import {
  type FlowGroupBy,
  type FlowRow,
  groupPrefix,
  type PeerNames,
  peerLabel,
  ruleLabel,
  serviceName,
  type Verdict,
} from "@/flows/model";
import { useLoadBalancers } from "@/lb/lb";

const VERDICT_TONE: Record<Verdict, StatusTone> = {
  allow: "success",
  deny: "danger",
  would_deny: "warning",
  observe: "neutral",
};

export function VerdictChip({ verdict }: { verdict: Verdict }) {
  const { t } = useTranslation();
  return <StatusChip tone={VERDICT_TONE[verdict]}>{t(`flows.verdict.${verdict}`)}</StatusChip>;
}

/** 흐름 줄의 이름 풀이: VM·LB·노드 이름(이미 받은 목록)과 규칙 꼬리표의 그룹 이름 */
export function useFlowNames() {
  const perms = usePermissions();
  const vms = useList("vm");
  const nodes = useList("node");
  const groups = useList("security-group");
  const lbs = useLoadBalancers(perms.reads("load-balancer"), false);
  return useMemo(() => {
    const vm = new Map(vms.data?.map((v) => [v.id, v.name]));
    const node = new Map(nodes.data?.map((n) => [n.id, n.name]));
    const lb = new Map(lbs.data?.map((l) => [l.id, l.name]));
    const names: PeerNames = {
      vm: (id) => vm.get(id),
      node: (id) => node.get(id),
      lb: (id) => lb.get(id),
    };
    const tags = new Map(groups.data?.map((g) => [groupPrefix(g.id), g.name]));
    return { names, tags, vm };
  }, [vms.data, nodes.data, groups.data, lbs.data]);
}

/** 묶기마다 남는 열(서버 `FlowGroupBy` 표와 같다) */
const KEYS: Record<FlowGroupBy, readonly string[]> = {
  flow: ["vm", "dir", "peer", "service", "verdict", "rule"],
  peer: ["vm", "dir", "peer"],
  port: ["vm", "dir", "service", "verdict"],
  vm_pair: ["vm", "dir", "peer", "service", "verdict"],
  rule: ["dir", "verdict", "rule"],
};

function rowKey(row: FlowRow): string {
  return [row.vm, row.nic, row.dir, row.peer, row.proto, row.port, row.verdict, row.rule].join("|");
}

/**
 * 흐름 표: 묶기가 남긴 열(기록한 VM·방향·상대·서비스·판정·규칙)과 연결 수·마지막. 볼 수 없는 VM 상대는 주소와 "볼 수 없는 VM",
 * 상한으로 놓친 기록·접힌 상대가 섞인 줄은 표시. `hideVm`이면 VM 열이 없다(VM 모니터 — 한 VM).
 */
export function FlowTable({
  id,
  rows,
  groupBy,
  label,
  query,
  empty,
  emptyState,
  hideVm = false,
}: {
  id: string;
  rows: readonly FlowRow[];
  groupBy: FlowGroupBy;
  label: string;
  query: { isPending: boolean; isError: boolean; error: unknown };
  empty: string;
  emptyState?: React.ReactNode;
  hideVm?: boolean;
}) {
  const { t } = useTranslation();
  const { names, tags, vm } = useFlowNames();
  const keys = KEYS[groupBy].filter((k) => !(hideVm && k === "vm"));
  const all: Column<FlowRow>[] = [
    {
      id: "vm",
      header: t("flows.columns.vm"),
      value: (r) => (r.vm ? (vm.get(r.vm) ?? r.vm) : ""),
      className: "font-medium",
      cell: (r) => {
        const name = r.vm ? vm.get(r.vm) : undefined;
        return name ? (
          <Link
            to={`/vms/${encodeURIComponent(name)}`}
            title={name}
            className="block max-w-48 truncate underline-offset-4 hover:underline"
          >
            {name}
          </Link>
        ) : (
          "—"
        );
      },
    },
    {
      id: "dir",
      header: t("flows.columns.dir"),
      value: (r) => r.dir ?? "",
      cell: (r) => (r.dir ? t(`flows.dir.${r.dir}`) : "—"),
    },
    {
      id: "peer",
      header: t("flows.columns.peer"),
      value: (r) => r.peer ?? "",
      cell: (r) => {
        const p = peerLabel(r.peer, r.peer_ref, names, t);
        return (
          <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
            <span title={p.name} className="max-w-48 truncate">
              {p.name}
            </span>
            {p.address && p.address !== p.name && (
              <span className="font-mono text-xs text-muted-foreground">{p.address}</span>
            )}
            {p.hidden && (
              <span className="text-xs text-muted-foreground">{t("flows.peer.hidden")}</span>
            )}
            {r.peer_ref && r.peer_ref.kind !== "vm" && r.peer_ref.kind !== "vm_hidden" && (
              <span className="text-xs text-muted-foreground">
                {t(`flows.peerKind.${r.peer_ref.kind}`)}
              </span>
            )}
          </span>
        );
      },
    },
    {
      id: "service",
      header: t("flows.columns.service"),
      value: (r) => serviceName(r.proto, r.port),
      cell: (r) => <span className="whitespace-nowrap">{serviceName(r.proto, r.port)}</span>,
    },
    {
      id: "verdict",
      header: t("flows.columns.verdict"),
      value: (r) => r.verdict ?? "",
      cell: (r) => (r.verdict ? <VerdictChip verdict={r.verdict} /> : "—"),
    },
    {
      id: "rule",
      header: t("flows.columns.rule"),
      priority: 2,
      value: (r) => r.rule ?? "",
      cell: (r) => <span className="whitespace-nowrap">{ruleLabel(r.rule, tags, t)}</span>,
    },
  ];
  const columns: Column<FlowRow>[] = [
    ...all.filter((c) => keys.includes(c.id)),
    {
      id: "count",
      header: t("flows.columns.count"),
      numeric: true,
      value: (r) => r.count,
      cell: (r) => (
        <span className="inline-flex items-center gap-1">
          {r.count.toLocaleString()}
          {(r.sampled || r.folded) && (
            <span
              className="text-xs text-warning-fg"
              title={[r.sampled && t("flows.badge.sampled"), r.folded && t("flows.badge.folded")]
                .filter(Boolean)
                .join(" · ")}
            >
              {r.sampled ? t("flows.badge.sampledShort") : t("flows.badge.foldedShort")}
            </span>
          )}
        </span>
      ),
    },
    {
      id: "last",
      header: t("flows.columns.last"),
      priority: 2,
      value: (r) => r.last_ms,
      cell: (r) => <Stamp time={new Date(r.last_ms)} />,
    },
  ];
  return (
    <DataTable
      id={id}
      label={label}
      rows={rows}
      columns={columns}
      rowId={rowKey}
      query={query}
      empty={empty}
      emptyState={emptyState}
      columnMenu={false}
      defaultSort={{ id: "count", desc: true }}
      pageSize={50}
    />
  );
}
