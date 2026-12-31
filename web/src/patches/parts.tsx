// 보안 패치 화면의 조각: 상태 칩과 까닭, 공지 수, 공지 목록 서랍
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { ListPending } from "@/components/ListPending";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { type Advisory, others, type PatchState, type Report, urgent } from "@/patches/model";

const TONE: Record<PatchState, StatusTone> = {
  patches: "warning",
  reboot: "warning",
  current: "success",
  noAdvisories: "neutral",
  oldFile: "warning",
  failed: "danger",
  never: "neutral",
  off: "neutral",
  noAgent: "neutral",
};

/** 상태 칩. 확인하지 못했거나 확인할 수 없는 상태는 까닭과 할 일을 칩 아래에 늘 보인다. */
export function StateCell({ state, report }: { state: PatchState; report?: Report | null }) {
  const { t } = useTranslation();
  const tone = state === "patches" && report && urgent(report) > 0 ? "danger" : TONE[state];
  const shown = state === "patches" || state === "reboot" || state === "current";
  return (
    <div className="flex max-w-96 min-w-0 flex-col items-start gap-1 whitespace-normal">
      <StatusChip tone={tone} hint={shown && t(`patches.hint.${state}`)}>
        {t(`patches.state.${state}`)}
      </StatusChip>
      {!shown && (
        <p className="text-xs break-keep text-muted-foreground">
          {t(`patches.why.${state === "failed" ? (report?.problem ?? "failed") : state}`)}
        </p>
      )}
      {state === "failed" && report?.problem === "failed" && report.error && (
        <p className="line-clamp-3 text-xs break-all text-destructive">{report.error}</p>
      )}
    </div>
  );
}

const DOT = "inline-flex h-5 items-center rounded-full px-2 text-xs font-medium whitespace-nowrap";

/** 심각·중요·기타 공지 수 */
export function Counts({ report }: { report: Report | null | undefined }) {
  const { t } = useTranslation();
  if (!report || report.checked_at == null) return "—";
  const { critical, high, unrated } = report.counts;
  const rest = others(report);
  if (critical + high + rest === 0) {
    // 확인하지 못했거나 공지가 없는 원본이면 "없음"이 아니라 모르는 것이다.
    const unknown = report.problem || report.error || report.advisories_missing;
    return unknown ? "—" : t("patches.none");
  }
  return (
    <span className="flex flex-wrap gap-1">
      {critical > 0 && (
        <span className={`${DOT} bg-danger-soft text-danger-fg`}>
          {t("patches.critical", { count: critical })}
        </span>
      )}
      {high > 0 && (
        <span className={`${DOT} bg-warning-soft text-warning-fg`}>
          {t("patches.important", { count: high })}
        </span>
      )}
      {rest > 0 && (
        <span className={`${DOT} bg-muted text-muted-foreground`}>
          {t(rest === unrated ? "patches.unrated" : "patches.other", { count: rest })}
        </span>
      )}
    </span>
  );
}

/** 재부팅 칸: 지금 필요한지, 설치하면 필요한지 */
export function RebootCell({ report }: { report: Report | null | undefined }) {
  const { t } = useTranslation();
  if (report?.reboot_required) {
    return <span className="text-warning-fg">{t("patches.rebootNeeded")}</span>;
  }
  return report?.expect_reboot === "security" ? t("patches.rebootExpected") : "—";
}

const SEVERITY = {
  critical: "danger",
  high: "warning",
  medium: "neutral",
  low: "neutral",
  unknown: "neutral",
} as const;

function More({ shown, total }: { shown: number; total: number }) {
  const { t } = useTranslation();
  return total > shown ? (
    <span className="text-muted-foreground">
      {" "}
      {t("patches.drawer.more", { count: total - shown })}
    </span>
  ) : null;
}

function AdvisoryRow({ advisory: a }: { advisory: Advisory }) {
  const { t } = useTranslation();
  const severity = a.severity ?? "unknown";
  const cves = a.cves ?? [];
  const packages = a.packages ?? [];
  return (
    <TableRow className="[&>td]:align-top">
      <TableCell>
        <StatusChip tone={SEVERITY[severity]}>{t(`patches.severity.${severity}`)}</StatusChip>
      </TableCell>
      <TableCell className="min-w-44 whitespace-normal">
        <span className="font-medium">{a.id}</span>
        {a.title && <p className="text-xs text-muted-foreground">{a.title}</p>}
      </TableCell>
      <TableCell className="min-w-36 whitespace-normal">
        {cves.length === 0
          ? "—"
          : cves.map((cve) => (
              <span key={cve} className="block whitespace-nowrap">
                {cve}
              </span>
            ))}
        <More shown={cves.length} total={a.cves_total ?? 0} />
      </TableCell>
      <TableCell className="min-w-52 whitespace-normal">
        <ul>
          {packages.map((p) => (
            <li key={p.name}>
              <span className="inline-block break-all">{p.name} →</span>{" "}
              <span className="inline-block break-all">{p.fixed}</span>
            </li>
          ))}
        </ul>
        <More shown={packages.length} total={a.packages_total ?? 0} />
      </TableCell>
      <TableCell className="whitespace-nowrap tabular-nums">{a.issued ?? "—"}</TableCell>
    </TableRow>
  );
}

/** 노드나 VM의 공지 목록. VM의 목록은 그 VM이 실행 중인 노드에 있어 따로 읽는다. */
export function AdvisoriesSheet({
  name,
  report,
  vm,
  onClose,
}: {
  name: string;
  report?: Report | null;
  vm?: string;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const list = useQuery({
    queryKey: ["os-patches", vm, report?.checked_at],
    queryFn: () => call(api.GET("/vms/{key}/os-patches", { params: { path: { key: vm! } } })),
    enabled: vm !== undefined,
  });
  const shown = vm === undefined ? report : list.data;
  const advisories = shown?.advisories ?? [];
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="gap-3 overflow-y-auto p-5">
        <SheetTitle>{t("patches.drawer.title", { name })}</SheetTitle>
        <SheetDescription>{t("patches.drawer.text")}</SheetDescription>
        {vm !== undefined && !list.isSuccess ? (
          <ListPending error={list.error} />
        ) : (
          <>
            {advisories.length === 0 && !shown?.truncated ? (
              <p className="text-sm text-muted-foreground">{t("patches.drawer.none")}</p>
            ) : (
              <Table aria-label={t("patches.drawer.title", { name })}>
                <TableHeader>
                  <TableRow>
                    {(["severity", "advisory", "cves", "packages", "issued"] as const).map((k) => (
                      <TableHead key={k}>{t(`patches.drawer.${k}`)}</TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {advisories.map((a) => (
                    <AdvisoryRow key={a.id} advisory={a} />
                  ))}
                </TableBody>
              </Table>
            )}
            {shown?.truncated && (
              <p className="text-xs text-muted-foreground">{t("patches.drawer.truncated")}</p>
            )}
          </>
        )}
      </SheetContent>
    </Sheet>
  );
}
