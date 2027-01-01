import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { useRows } from "@/components/Pager";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { PHONE_NAME } from "@/sdn/chips";
import { stateHint } from "@/stateHints/stateHint";

type Blocked = components["schemas"]["WireBlocked"];

/** 서버 `node::WIRE_ENCRYPTION` */
export const WIRE_ENCRYPTION_FEATURE = "wire-encryption";
const QUERY_KEY = ["wire-encryption"];

/**
 * 노드 간 암호화 카드(계획 182): 단계, 노드마다의 상태와 막는 까닭, 경고, 켜기·끄기. SDN이 없어도(VXLAN만) 쓰므로 SDN 상태와
 * 따로 그린다. 단계는 리더가 옮기므로 자주 다시 읽는다.
 */
export function WireCard({ admin }: { admin: boolean }) {
  const api = useApi();
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  const w = (key: string, values?: Record<string, unknown>) => t(`wire.${key}`, values);
  const [asking, setAsking] = useState<"on" | "off" | null>(null);
  const wire = useQuery({
    queryKey: QUERY_KEY,
    queryFn: () => call(api.GET("/cluster/wire-encryption")),
    refetchInterval: 5000,
  });
  const view = wire.data;
  const { rows, pager } = useRows("wire-nodes", view?.nodes ?? []);
  if (!view) return null;

  const off = !view.enabled && view.stage === "off";
  const on = view.enabled && view.stage === "enforced";
  const names = (ids: readonly string[]) =>
    ids.map((id) => view.nodes.find((n) => n.id === id)?.name ?? id).join(", ");
  const problem = ({ reason }: Blocked) => {
    switch (reason.kind) {
      case "unsupported":
        return w(`problem.${reason.cause}`);
      case "behind":
        return reason.error ? w("problem.error", { error: reason.error }) : w("problem.behind");
      case "missing_peers":
      case "unreachable":
        return w(`problem.${reason.kind}`, { nodes: names(reason.peers) });
      default:
        return w(`problem.${reason.kind}`);
    }
  };
  const state = on ? "on" : off ? "off" : view.enabled ? "turningOn" : "turningOff";
  const warnings = view.warnings.map((x) =>
    x.kind === "small_mtu"
      ? w("warning.small_mtu", { nodes: names(x.nodes), mtu: x.recommended })
      : w("warning.ca_key_not_locked"),
  );

  return (
    <Section
      card
      title={w("title")}
      description={w("hint")}
      actions={
        <StatusChip
          tone={off ? "neutral" : view.blocked.length > 0 ? "warning" : "success"}
          busy={!on && !off}
          hint={
            off ? stateHint("sdn.wireOff") : view.blocked.length > 0 && stateHint("sdn.wireBlocked")
          }
        >
          {w(`state.${state}`)}
        </StatusChip>
      }
    >
      <div className="flex flex-col gap-3">
        {view.enabled && !on && <p className="text-sm">{w(`stage.${view.stage}`)}</p>}
        {view.nodes.length > 0 && (
          <Table aria-label={w("title")}>
            <TableHeader>
              <TableRow>
                <TableHead>{w("node")}</TableHead>
                <TableHead>{w("status")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((n) => {
                const blocked = view.blocked.find((b) => b.node === n.id);
                return (
                  <TableRow key={n.id}>
                    <TableCell className={PHONE_NAME}>{n.name}</TableCell>
                    <TableCell className="whitespace-normal">
                      {blocked ? (
                        <span className="break-words text-warning-fg">{problem(blocked)}</span>
                      ) : (
                        w(off ? "ready" : `nodeStage.${n.report?.stage ?? "off"}`)
                      )}
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        )}
        {pager}
        {warnings.map((line) => (
          <p key={line} className="text-sm text-warning-fg">
            {line}
          </p>
        ))}
        {admin && (
          <div>
            <Button
              variant="outline"
              disabled={off && view.blocked.length > 0}
              onClick={() => setAsking(view.enabled ? "off" : "on")}
            >
              {w(view.enabled ? "turnOff" : "turnOn")}
            </Button>
          </div>
        )}
      </div>
      {asking && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setAsking(null)}
          title={w(`${asking}Title`)}
          description={w(`${asking}Text`)}
          confirmLabel={w(asking === "on" ? "turnOn" : "turnOff")}
          onConfirm={async () => {
            await call(
              api.POST("/cluster/wire-encryption", {
                body: asking === "on" ? { enabled: true } : { enabled: false, confirm: "disable" },
              }),
            );
            await queryClient.invalidateQueries({ queryKey: QUERY_KEY });
          }}
        />
      )}
    </Section>
  );
}
