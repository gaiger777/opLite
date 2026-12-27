import { useTranslation } from "react-i18next";

import { drainBlockedReason } from "@/capacity/parts";
import { ReadinessChip } from "@/capacity/ReadinessChip";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { serviceName, shortAddress } from "@/flows/model";
import { codeMessage } from "@/i18n/errors";
import { formatTime } from "@/lib/format";
import type { FlowEnd, FlowLine, Rehearsal } from "@/rehearsal/api";

/** 모르는 것이 남은 결론은 초록으로 보이지 않는다. */
const TONE: Record<Rehearsal["verdict"], StatusTone> = {
  clear: "success",
  partial: "warning",
  impact: "danger",
};

/** 표에 보이는 줄 수(나머지는 수만) — 창이 수백 줄로 길어지지 않게 */
const SHOWN = 20;

/** 결론 → 거절 → 끊길 통신 → 다시 연결할 통신 → VM → 노드가 하나 더 죽을 때 → 모르는 것 */
export function RehearsalResult({ result }: { result: Rehearsal }) {
  const { t } = useTranslation();
  const { unknown, readiness } = result;
  // 끊기는 것이 없어도 노드가 하나 더 죽을 때 버티지 못하면 초록이 아니다.
  const tone =
    result.verdict === "clear" && readiness && readiness.level !== "ok"
      ? "warning"
      : TONE[result.verdict];
  const unknowns = [
    unknown.unobserved_nics > 0 &&
      t("rehearsal.unknown.unobserved", { count: unknown.unobserved_nics }),
    unknown.partly_observed_nics > 0 &&
      t("rehearsal.unknown.partly", { count: unknown.partly_observed_nics }),
    unknown.unrecorded_lbs > 0 && t("rehearsal.unknown.lbs", { count: unknown.unrecorded_lbs }),
    unknown.hidden_nics > 0 && t("rehearsal.unknown.hidden", { count: unknown.hidden_nics }),
    unknown.flows > 0 && t("rehearsal.unknown.flows", { count: unknown.flows }),
    result.hidden_vms > 0 && t("rehearsal.unknown.vms", { count: result.hidden_vms }),
    result.hidden_harmed > 0 && t("rehearsal.unknown.harmed", { count: result.hidden_harmed }),
    unknown.incomplete_nodes.length > 0 &&
      t("rehearsal.unknown.nodes", { nodes: unknown.incomplete_nodes.join(", ") }),
    unknown.truncated && t("rehearsal.unknown.truncated"),
  ].filter((x) => typeof x === "string");
  return (
    <div
      role="status"
      data-verdict={result.verdict}
      className="flex min-w-0 flex-col gap-3 rounded-md border px-3 py-2 text-sm"
    >
      <StatusChip tone={tone}>{t(`rehearsal.verdict.${result.verdict}`)}</StatusChip>
      {result.refused.map((r) => (
        <p key={`${r.change} ${r.code}`} className="text-danger-fg">
          {t("rehearsal.refused", { message: codeMessage(t, r.code, r.message) })}
        </p>
      ))}
      <Lines title="rehearsal.cut" lines={result.cut} />
      <Lines title="rehearsal.changed" lines={result.changed} />
      {result.more > 0 && (
        <p className="text-muted-foreground">{t("rehearsal.more", { count: result.more })}</p>
      )}
      {result.opened > 0 && <p>{t("rehearsal.opened", { count: result.opened })}</p>}
      {result.vms.length > 0 && (
        <div className="flex flex-col gap-1">
          <p className="font-medium">{t("rehearsal.vms")}</p>
          <ul className="list-disc pl-5">
            {result.vms.slice(0, SHOWN).map((v) => (
              <li key={v.vm} className={v.effect === "moves" ? undefined : "text-danger-fg"}>
                <span className="font-medium">{v.vm_name}</span>
                {" — "}
                {v.effect === "moves" && !v.to
                  ? t("rehearsal.effect.movesHidden")
                  : t(`rehearsal.effect.${v.effect}`, { node: v.to })}
                {v.reason && ` (${drainBlockedReason(t, v.reason)})`}
              </li>
            ))}
            {result.vms.length > SHOWN && (
              <li>{t("rehearsal.more", { count: result.vms.length - SHOWN })}</li>
            )}
          </ul>
        </div>
      )}
      {readiness && <ReadinessChip readiness={readiness} />}
      {unknowns.length > 0 && (
        <div className="flex flex-col gap-1 text-warning-fg">
          <p className="font-medium">{t("rehearsal.unknown.title")}</p>
          <ul className="list-disc pl-5">
            {unknowns.map((u) => (
              <li key={u}>{u}</li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

function End({ end }: { end: FlowEnd }) {
  const { t } = useTranslation();
  const address = shortAddress(end.address) ?? t("rehearsal.anywhere");
  const name = end.name ?? (end.peer?.kind === "vm_hidden" ? t("rehearsal.hiddenVm") : null);
  return (
    <span className="flex flex-col">
      {name && <span>{name}</span>}
      <span className="font-mono text-xs text-muted-foreground">{address}</span>
    </span>
  );
}

function Lines({ title, lines }: { title: string; lines: FlowLine[] }) {
  const { t, i18n } = useTranslation();
  if (lines.length === 0) {
    return null;
  }
  const reasons = lines.some((l) => l.reason);
  const caption = t(title, { count: lines.length });
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <p className="font-medium">{caption}</p>
      <div className="max-h-72 overflow-auto">
        <Table aria-label={caption}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("rehearsal.from")}</TableHead>
              <TableHead>{t("rehearsal.to")}</TableHead>
              <TableHead>{t("rehearsal.service")}</TableHead>
              <TableHead>{t("rehearsal.last")}</TableHead>
              {reasons && <TableHead>{t("rehearsal.reasonColumn")}</TableHead>}
            </TableRow>
          </TableHeader>
          <TableBody>
            {lines.slice(0, SHOWN).map((l, i) => (
              <TableRow key={i}>
                <TableCell>
                  <End end={l.from} />
                </TableCell>
                <TableCell>
                  <End end={l.to} />
                </TableCell>
                <TableCell>{serviceName(l.proto, l.port)}</TableCell>
                <TableCell>{formatTime(new Date(l.last_ms), i18n.language)}</TableCell>
                {reasons && <TableCell>{l.reason && t(`rehearsal.reason.${l.reason}`)}</TableCell>}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
      {lines.length > SHOWN && (
        <p className="text-muted-foreground">
          {t("rehearsal.more", { count: lines.length - SHOWN })}
        </p>
      )}
    </div>
  );
}
