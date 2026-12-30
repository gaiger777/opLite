// 노드 개요의 "기밀 컴퓨팅" 카드(계획 106 §7): SEV-SNP·TDX마다 상태 칩(ready·disabled·unsupported), 자리(동시에 켤 수 있는
// 수), 펌웨어 경로와 해시(앞뒤 8자), disabled 까닭, TDX quote 서비스(QGS)가 없으면 경고. 능력을 알린 노드(x86_64 KVM)만 그린다.
import { useTranslation } from "react-i18next";

import type { Node } from "@/api/types";
import { Section } from "@/components/Section";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";
import { CVM_TECHS, shortHex, techLabel, techSupport } from "@/vms/confidential";

const TONE: Record<string, StatusTone> = {
  ready: "success",
  disabled: "warning",
  unsupported: "neutral",
};

export function NodeConfidentialCard({ node }: { node: Node }) {
  const { t } = useTranslation();
  if (!node.status.confidential) {
    return null;
  }
  return (
    <Section title={t("nodes.cvm.title")} card>
      <ul className="flex flex-col gap-2 text-[13px]">
        {CVM_TECHS.map((tech) => {
          const s = techSupport(node, tech)!;
          return (
            <li key={tech} className="flex min-w-0 flex-col gap-0.5">
              <span className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{techLabel(tech)}</span>
                <StatusChip
                  tone={TONE[s.state] ?? "neutral"}
                  hint={s.state !== "ready" && stateHint(`cvm.${s.state}`)}
                >
                  {t(`nodes.cvm.state.${s.state}`)}
                </StatusChip>
                {s.slots != null && (
                  <span className="text-muted-foreground">
                    {t("nodes.cvm.slots", { count: s.slots })}
                  </span>
                )}
              </span>
              {s.state === "disabled" && s.reason && (
                <span className="text-muted-foreground">{s.reason}</span>
              )}
              {s.firmware && (
                <span className="min-w-0 truncate text-muted-foreground" title={s.firmware}>
                  {t("nodes.cvm.firmware", { path: s.firmware })}
                  {s.firmware_sha256 && (
                    <span className="font-mono text-xs" title={s.firmware_sha256}>
                      {` · ${shortHex(s.firmware_sha256)}`}
                    </span>
                  )}
                </span>
              )}
              {tech === "tdx" && s.state === "ready" && !s.qgs && (
                <span className="text-warning-fg">{t("nodes.cvm.noQgs")}</span>
              )}
            </li>
          );
        })}
      </ul>
    </Section>
  );
}
