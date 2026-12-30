// 노드의 내장 DHCP(계획 107-3): 답하고 있는 tap 수와 열지 못한 tap의 오류(`status.dhcp`). 기능 `kernel-dhcp`를 알린 노드(Linux)나
// 상태를 쓴 노드만 보인다.
import { useTranslation } from "react-i18next";

import type { Node } from "@/api/types";
import { StatusChip } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";

export const KERNEL_DHCP_FEATURE = "kernel-dhcp";

export function NodeDhcpSection({ node }: { node: Node }) {
  const { t } = useTranslation();
  const dhcp = node.status.dhcp;
  if (!dhcp && !(node.status.features ?? []).includes(KERNEL_DHCP_FEATURE)) {
    return null;
  }
  const errors = dhcp?.errors ?? [];
  return (
    <section aria-labelledby="node-dhcp" className="flex flex-col gap-2">
      <h2 id="node-dhcp" className="font-medium">
        {t("nodes.dhcp.title")}
      </h2>
      <p className="flex flex-wrap items-center gap-2 text-sm">
        <StatusChip
          tone={errors.length > 0 ? "danger" : "success"}
          hint={errors.length > 0 && stateHint("dhcp.failing")}
        >
          {t(errors.length > 0 ? "nodes.dhcp.failing" : "nodes.dhcp.ok")}
        </StatusChip>
        {t("nodes.dhcp.serving", { count: dhcp?.serving ?? 0 })}
      </p>
      {errors.length > 0 && (
        <ul className="flex flex-col gap-1 font-mono text-xs text-destructive">
          {errors.map((e) => (
            <li key={e}>{e}</li>
          ))}
        </ul>
      )}
      <p className="text-xs text-muted-foreground">{t("nodes.dhcp.hint")}</p>
    </section>
  );
}
