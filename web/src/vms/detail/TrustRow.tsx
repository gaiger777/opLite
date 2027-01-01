// VM 상세 설정 표의 "신뢰된 호스트" 줄(계획 205): VM이나 상위 폴더가 신뢰된 호스트를 요구할 때만 보인다. 요구가 온 곳, 지금 상태와
// 그 까닭, 옮기지 못하는 까닭을 함께 보인다.
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { TRUST_PLACEMENT } from "@/nodes/trust";
import { clusterHas } from "@/storage/san";
import { Row } from "@/vms/detail/facts";

const TONE: Record<string, StatusTone> = { met: "success", waiting: "warning", violated: "danger" };

export function TrustRow({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const known = clusterHas(useList("node").data, TRUST_PLACEMENT);
  const trust = useQuery({
    queryKey: ["vm-trust", vm.id, vm.revision],
    queryFn: () => call(api.GET("/vms/{key}/trust", { params: { path: { key: vm.id } } })),
    refetchInterval: 30_000,
    enabled: known,
    placeholderData: (previous) => previous,
  }).data;
  if (!trust?.requirement) {
    return null;
  }
  const { state, requirement, node, verdict, reason, blocked, blocked_code } = trust;
  // 판정은 번역하고, 바뀐 PCR처럼 판정이 말하지 않는 것만 서버의 글을 덧붙인다. 판정이 없으면(호스트 신뢰가 꺼짐, 옛 서버) 서버의 글이다.
  const detail = verdict !== "unapproved" && reason?.match(/^\w+ \((.*)\)$/)?.[1];
  const why = !verdict
    ? reason
    : verdict === "trusted"
      ? t("vms.trustBooting")
      : t("vms.trustVerdict", { verdict: t(`nodes.trust.verdict.${verdict}`) }) +
        (detail ? ` · ${detail}` : "");
  return (
    <Row label={t("vms.trustedHost")} help={t("help.vms.trustedHost")} info="vms.trustedHost">
      <StatusChip tone={TONE[state] ?? "neutral"}>{t(`vms.trustState.${state}`)}</StatusChip>
      <span className="mt-1 block text-xs break-keep text-muted-foreground">
        {requirement.from === "folder"
          ? t("vms.trustFromFolder", { name: requirement.name })
          : t(requirement.from === "vm" ? "vms.trustFromVm" : "vms.trustFromParent")}
      </span>
      {(state === "waiting" || state === "violated") && (
        <span className="mt-1 block text-xs break-keep">
          {t(`vms.trustWhy.${state}`, { node: node ?? "—" })}
          {why && <span className="block text-muted-foreground">{why}</span>}
          {blocked && (
            <span className="block text-muted-foreground">
              {blocked_code === "node_untrusted"
                ? t("vms.trustNoHost")
                : t("vms.trustBlocked", { reason: blocked })}
            </span>
          )}
        </span>
      )}
    </Row>
  );
}
