// 영역 서랍의 EVPN 구획(계획 185): 노드의 AS와 VTEP, 노드 × 이웃의 BGP 세션.
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatTime } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

export function EvpnSection({ evpn }: { evpn: components["schemas"]["EvpnFabric"] }) {
  const { t, i18n } = useTranslation();
  const nodes = (useList("node").data ?? []).filter((n) => !n.spec.witness);
  const failed = nodes.filter((n) => n.status.evpn?.error);
  return (
    <Section level={3} title={t("routerBgp.evpn.title")}>
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
        <dt className="text-muted-foreground">{t("routerBgp.asn")}</dt>
        <dd>{evpn.asn}</dd>
        <dt className="text-muted-foreground">{t("routerBgp.evpn.vteps")}</dt>
        <dd className="font-mono text-xs leading-5">{evpn.vteps.join(", ")}</dd>
      </dl>
      {failed.map((n) => (
        <p key={n.id} role="alert" className="text-sm text-destructive">
          {t("routerBgp.evpn.error", { node: n.name, error: n.status.evpn?.error })}
        </p>
      ))}
      <Table aria-label={t("routerBgp.evpn.sessions")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("routerBgp.evpn.node")}</TableHead>
            <TableHead>{t("routerBgp.neighbors")}</TableHead>
            <TableHead>{t("routerBgp.state")}</TableHead>
            <TableHead>{t("routerBgp.since")}</TableHead>
            <TableHead>{t("routerBgp.received")}</TableHead>
            <TableHead>{t("routerBgp.sent")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {nodes.flatMap((node) =>
            evpn.neighbors.map((n) => {
              const s = node.status.online
                ? node.status.evpn?.sessions.find((x) => x.neighbor === n.address)
                : undefined;
              return (
                <TableRow key={`${node.id}-${n.address}`}>
                  <TableCell>{node.name}</TableCell>
                  <TableCell className="font-mono text-xs">
                    {n.address} (AS {n.asn})
                  </TableCell>
                  <TableCell>
                    {s ? (
                      <StatusChip
                        tone={s.established ? "success" : "danger"}
                        hint={!s.established && stateHint("bgp.down")}
                      >
                        {t(s.established ? "routerBgp.established" : "routerBgp.down")}
                      </StatusChip>
                    ) : (
                      <StatusChip tone="neutral" hint={stateHint("bgp.waiting")}>
                        {t("routerBgp.waiting")}
                      </StatusChip>
                    )}
                  </TableCell>
                  <TableCell className="text-xs">
                    {s ? formatTime(new Date(s.since * 1000), i18n.language) : "—"}
                  </TableCell>
                  <TableCell>{s ? s.received : "—"}</TableCell>
                  <TableCell>{s ? s.sent : "—"}</TableCell>
                </TableRow>
              );
            }),
          )}
        </TableBody>
      </Table>
    </Section>
  );
}
