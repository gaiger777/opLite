// 노드 상세의 보안: 개요 옆 칸의 상태 카드와 보안 탭(호스트 신뢰 — 계획 105, 실행 파일 감시 — 계획 170). 파일 목록이 길어 옆 칸에는 두지 않는다.
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { Node } from "@/api/types";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { ExecWatchCard, ExecWatchChip } from "@/nodes/ExecWatchCard";
import { NodeTrustCard } from "@/nodes/NodeTrustCard";
import { HOST_TRUST_FEATURE, useExecWatch, useNodeTrust, VERDICT_TONE } from "@/nodes/trust";
import { stateHint } from "@/stateHints/stateHint";

/** 기능 `host-trust`를 아는 노드만(위트니스는 VM을 돌리지 않아 없다) */
export const hasSecurityTab = (node: Node): boolean =>
  !node.spec.witness && (node.status.features ?? []).includes(HOST_TRUST_FEATURE);

export function NodeSecurityCard({ node }: { node: Node }) {
  const { t } = useTranslation();
  const trust = useNodeTrust(node, true);
  const watch = useExecWatch(node);
  const view = trust.data;
  return (
    <Section
      title={t("nodes.tab.security")}
      card
      actions={
        <Link to="?tab=security" className="text-[13px] underline-offset-2 hover:underline">
          {t("nodes.overview.toHardware")}
        </Link>
      }
    >
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-2 text-[13px]">
        <dt className="text-muted-foreground">{t("nodes.trust.title")}</dt>
        <dd>
          {!view ? (
            <span className="text-muted-foreground">
              {trust.isError ? t("nodes.trust.loadFailed") : t("common.loading")}
            </span>
          ) : view.mode === "off" ? (
            <StatusChip tone="neutral" hint={t("nodes.trust.off")}>
              {t("nodes.trust.disabled")}
            </StatusChip>
          ) : (
            <StatusChip
              tone={VERDICT_TONE[view.verdict]}
              hint={view.verdict !== "trusted" && stateHint(`trust.${view.verdict}`)}
            >
              {t(`nodes.trust.verdict.${view.verdict}`)}
            </StatusChip>
          )}
        </dd>
        {watch && (
          <>
            <dt className="text-muted-foreground">{t("nodes.exec.title")}</dt>
            <dd>
              <ExecWatchChip watch={watch} total={watch.unknown_total} />
            </dd>
          </>
        )}
      </dl>
    </Section>
  );
}

export function NodeSecurityTab({ node }: { node: Node }) {
  const watch = useExecWatch(node);
  return (
    <div className="flex max-w-[1440px] flex-col gap-6 pt-2">
      {watch && <ExecWatchCard node={node} watch={watch} />}
      <NodeTrustCard node={node} />
    </div>
  );
}
