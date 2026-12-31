import { Download, Printer } from "lucide-react";
import type { RefObject } from "react";
import { useTranslation } from "react-i18next";

import { useZoned } from "@/backups/BackupGuard";
import { focusBack } from "@/components/focusBack";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { saveText } from "@/declarative/api";
import { formatDuration } from "@/dr/model";
import { bodyOf, RESULT_TONE, type SignedReport, useReport } from "@/recoveryProofs/proofs";

/** 받는 파일. `orbivisorctl recovery-proof verify`가 읽는 꼴이다. */
export function saveReport(name: string, number: number, signed: SignedReport) {
  saveText(`${name}-${number}.json`, JSON.stringify(signed), "application/json");
}

/** 인쇄하면 이 창의 내용만 여러 장에 걸쳐 찍는다. */
const PRINT = `@media print {
  body > :not([data-recovery-report]) { display: none !important; }
  [data-recovery-report] { position: static !important; translate: none !important; animation: none !important; max-width: none !important; max-height: none !important; overflow: visible !important; box-shadow: none !important; }
  [data-recovery-report] button { display: none !important; }
}`;

/** 서명한 보고서 하나를 사람이 읽는 표로(계획 202 설계 §3.4). 파일로 받거나 인쇄한다. */
export function ReportDialog({
  proof,
  number,
  returnFocus,
  onClose,
}: {
  proof: { id: string; name: string };
  number: number;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const time = useZoned();
  const report = useReport(proof.id, number);
  const body = report.data && bodyOf(report.data);
  const facts: [string, string][] = body
    ? [
        [t("recoveryProofs.report.cluster"), `${body.cluster} (${body.cluster_id})`],
        [t("recoveryProofs.report.period"), `${time(body.started_at)} – ${time(body.finished_at)}`],
        [t("recoveryProofs.form.level"), t(`recoveryProofs.form.levels.${body.level}`)],
        [
          t("recoveryProofs.report.scope"),
          t("recoveryProofs.report.scopeText", { tested: body.items.length, all: body.covered }),
        ],
        [
          t("recoveryProofs.report.overdue", { days: body.max_age_days }),
          body.overdue.join(", ") || t("recoveryProofs.report.none"),
        ],
        [t("recoveryProofs.report.previous"), body.previous ?? t("recoveryProofs.report.first")],
      ]
    : [];
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        size="xl"
        data-recovery-report
        onCloseAutoFocus={(e) => focusBack(e, returnFocus)}
      >
        <style>{PRINT}</style>
        <DialogHeader>
          <DialogTitle>
            {t("recoveryProofs.report.title", { name: proof.name, number })}
          </DialogTitle>
          <DialogDescription>{t("recoveryProofs.report.description")}</DialogDescription>
        </DialogHeader>
        {!body && <ListPending error={report.error} />}
        {body && (
          <>
            <div className="flex flex-wrap gap-2">
              <Button
                variant="outline"
                size="sm"
                onClick={() => saveReport(proof.name, number, report.data)}
              >
                <Download />
                {t("recoveryProofs.report.download")}
              </Button>
              <Button variant="outline" size="sm" onClick={() => window.print()}>
                <Printer />
                {t("recoveryProofs.report.print")}
              </Button>
            </div>
            <dl className="grid gap-x-4 gap-y-1.5 text-sm sm:grid-cols-[max-content_1fr]">
              {facts.map(([name, value]) => (
                <div key={name} className="contents">
                  <dt className="text-muted-foreground">{name}</dt>
                  <dd className="min-w-0 break-words">{value}</dd>
                </div>
              ))}
            </dl>
            <div className="overflow-x-auto">
              <table className="w-full text-sm" aria-label={t("recoveryProofs.report.items")}>
                <thead>
                  <tr className="border-b text-left text-muted-foreground">
                    {(["vm", "result", "level", "secs", "point", "detail"] as const).map((k) => (
                      <th key={k} scope="col" className="px-2 py-1.5 font-medium whitespace-nowrap">
                        {t(`recoveryProofs.col.${k}`)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {body.items.map(({ vm, name, point, outcome }) => (
                    <tr key={vm} className="border-b align-top last:border-0">
                      <th scope="row" className="px-2 py-1.5 text-left font-medium">
                        {name}
                      </th>
                      <td className="px-2 py-1.5">
                        {outcome && (
                          <StatusChip tone={RESULT_TONE[outcome.result]}>
                            {t(`recoveryProofs.result.${outcome.result}`)}
                          </StatusChip>
                        )}
                      </td>
                      <td className="px-2 py-1.5">
                        {outcome?.level ? t(`recoveryProofs.level.${outcome.level}`) : "—"}
                      </td>
                      <td className="px-2 py-1.5 tabular-nums">
                        {outcome?.secs !== undefined ? formatDuration(outcome.secs) : "—"}
                        {outcome?.slow && ` (${t("recoveryProofs.slow")})`}
                      </td>
                      <td className="px-2 py-1.5">
                        {point ? `${time(point.created_at)} · ${point.target}` : "—"}
                      </td>
                      <td className="max-w-80 px-2 py-1.5 break-words text-muted-foreground">
                        {outcome?.detail}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
