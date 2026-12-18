import { Check, Minus } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { cn } from "@/lib/utils";

export type AgentColumn = "none" | "qemu_ga" | "orbivisor";

const COLUMNS: AgentColumn[] = ["none", "qemu_ga", "orbivisor"];

/** 되면 true, 안 되면 false, 조건이 붙으면 그 설명의 i18n 키(`vms.guest.caps.note.*`). */
type Cell = boolean | string;

/** 에이전트 종류별로 Orbivisor가 하는 일(docs/guide/vms.md 게스트 에이전트, guest-tools.md). */
const ROWS: [string, Cell, Cell, Cell][] = [
  ["info", false, true, true],
  ["shutdown", "acpi", true, true],
  ["freeze", "crash", true, true],
  ["password", false, true, true],
  ["fileRestore", false, "rhel", true],
  ["hooks", false, false, true],
  ["metrics", false, false, true],
  ["health", false, false, true],
  ["update", false, false, true],
  ["hotplug", false, false, "linux"],
  ["netApply", false, "exec", true],
];

/**
 * 에이전트 없음·QEMU 게스트 에이전트·Orbivisor 에이전트가 각각 무엇을 할 수 있는지 한눈에 보이는 표.
 * `current`(이 VM이 지금 쓰는 종류)의 열을 칠한다 — 모르면 칠하지 않는다.
 */
export function AgentCapabilities({ current }: { current?: AgentColumn }) {
  const { t } = useTranslation();
  const name = (c: AgentColumn) =>
    c === "none" ? t("vms.guest.caps.none") : t(`vms.guest.kind.${c}`);
  return (
    <section className="flex flex-col gap-2" aria-labelledby="vm-guest-caps">
      <h3 id="vm-guest-caps" className="font-medium">
        {t("vms.guest.caps.title")}
      </h3>
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead>{t("vms.guest.caps.feature")}</TableHead>
            {COLUMNS.map((c) => (
              <TableHead
                key={c}
                aria-current={c === current ? "true" : undefined}
                className={cn("text-center", c === current && "bg-muted text-foreground")}
              >
                {name(c)}
                {c === current && (
                  <span className="ml-1 text-xs text-muted-foreground">
                    {t("vms.guest.caps.thisVm")}
                  </span>
                )}
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {ROWS.map(([key, ...cells]) => (
            <TableRow key={key}>
              <TableCell>{t(`vms.guest.caps.row.${key}`)}</TableCell>
              {cells.map((cell, i) => (
                <TableCell
                  key={COLUMNS[i]}
                  className={cn("text-center", COLUMNS[i] === current && "bg-muted")}
                >
                  {cell === true ? (
                    <Check
                      className="mx-auto size-4"
                      role="img"
                      aria-label={t("vms.guest.caps.yes")}
                    />
                  ) : cell === false ? (
                    <Minus
                      className="mx-auto size-4 text-muted-foreground"
                      role="img"
                      aria-label={t("vms.guest.caps.no")}
                    />
                  ) : (
                    <span className="text-xs text-muted-foreground">
                      {t(`vms.guest.caps.note.${cell}`)}
                    </span>
                  )}
                </TableCell>
              ))}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </section>
  );
}
