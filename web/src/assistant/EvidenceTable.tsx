// 근거 표(계획 146): 서버가 목록 도구의 결과로 지은 표를 답 아래에 그린다. 값은 모델의 글이 아니라 그 사용자가 REST로 받은 값의
// 부분이지만, 남이 쓴 글(Task 오류 등)이 들 수 있으므로 답과 같이 **글자로만** 그린다(`cleanText`). 링크는 서버가 지은 줄
// `href`가 같은 출처 경로일 때(`safeHref`)뿐이다.
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { AiEvidence } from "@/assistant/api";
import { safeHref } from "@/assistant/href";
import { cleanText, evidenceLabel } from "@/assistant/text";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatStamp } from "@/lib/format";

type AiTable = NonNullable<AiEvidence["table"]>;
type CellKind = AiTable["columns"][number]["kind"];

/** 값 낱말을 번역할 묶음(모르는 값은 글자 그대로) */
const WORDS: Partial<Record<CellKind, string>> = {
  vm_phase: "vms.phase",
  task_state: "tasks.state",
  alert_severity: "alerts.severity",
  alert_state: "assistant.table.alertState",
  node_state: "assistant.table.nodeState",
};

/** 칸 값 하나를 화면 글로 */
export function cellText(t: TFunction, kind: CellKind, raw: string): string {
  const value = cleanText(raw);
  if (kind === "time") {
    const ms = Number(value);
    return Number.isFinite(ms) ? formatStamp(new Date(ms)) : value;
  }
  if (kind === "object_kind") {
    return t(`assistant.evidence.kind.${value.toLowerCase().replace(/[-_]/g, "")}`, {
      defaultValue: value,
    });
  }
  const group = WORDS[kind];
  if (group && /^[a-z_]+$/.test(value)) {
    return t(`${group}.${value}`, { defaultValue: value });
  }
  return value;
}

function EvidenceTableView({
  evidence,
  onNavigate,
}: {
  evidence: AiEvidence;
  onNavigate?(): void;
}) {
  const { t } = useTranslation();
  const table = evidence.table!;
  const label = evidenceLabel(t, evidence);
  // 줄 링크는 이름 칸에, 이름 칸이 없으면(작업 목록) 첫 칸에
  const nameAt = Math.max(
    0,
    table.columns.findIndex((c) => c.code === "name"),
  );
  const all = safeHref(evidence.href);
  return (
    <figure data-evidence-table={evidence.id} className="flex flex-col gap-1">
      <figcaption className="text-xs text-muted-foreground">
        <span className="font-mono">[{evidence.id}]</span> {label}
      </figcaption>
      <div className="overflow-x-auto rounded-md border">
        <Table className="text-xs">
          <TableHeader>
            <TableRow>
              {table.columns.map((c) => (
                <TableHead key={c.code} className="h-8 whitespace-nowrap">
                  {t(`assistant.table.column.${c.code}`, { defaultValue: cleanText(c.label) })}
                </TableHead>
              ))}
            </TableRow>
          </TableHeader>
          <TableBody>
            {table.rows.map((row, i) => {
              const href = row.href ? safeHref(row.href) : null;
              return (
                <TableRow key={i}>
                  {row.cells.map((raw, j) => {
                    const column = table.columns[j];
                    const text = raw == null || !column ? "" : cellText(t, column.kind, raw);
                    const numeric = column?.kind === "number";
                    return (
                      <TableCell
                        key={j}
                        className={
                          numeric ? "py-1.5 text-right tabular-nums" : "py-1.5 whitespace-nowrap"
                        }
                      >
                        {j === nameAt && href ? (
                          <Link
                            to={href}
                            onClick={onNavigate}
                            className="text-brand underline-offset-4 hover:underline"
                          >
                            {text}
                          </Link>
                        ) : (
                          text
                        )}
                      </TableCell>
                    );
                  })}
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      </div>
      {(table.more ?? 0) > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("assistant.table.more", { n: table.more })}
          {all && (
            <>
              {" "}
              <Link
                to={all}
                onClick={onNavigate}
                className="text-brand underline-offset-4 hover:underline"
              >
                {t("assistant.table.all")}
              </Link>
            </>
          )}
        </p>
      )}
    </figure>
  );
}

/** 차례의 근거 가운데 표가 있는 것들 */
export function EvidenceTables({
  items,
  onNavigate,
}: {
  items: AiEvidence[];
  onNavigate?(): void;
}) {
  const tables = items.filter((e) => e.table && e.table.rows.length > 0);
  if (tables.length === 0) {
    return null;
  }
  return (
    <div className="flex flex-col gap-3">
      {tables.map((e) => (
        <EvidenceTableView key={e.id} evidence={e} onNavigate={onNavigate} />
      ))}
    </div>
  );
}
