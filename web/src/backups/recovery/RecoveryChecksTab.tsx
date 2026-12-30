import { useState } from "react";
import { useTranslation } from "react-i18next";

import { nowSecs, useZoned } from "@/backups/BackupGuard";
import { RecoveryCheckSheet } from "@/backups/recovery/RecoveryCheckSheet";
import { checkHint } from "@/backups/recovery/checkHint";
import {
  CHECK_TONE,
  elapsedSecs,
  isActive,
  type RecoveryCheck,
  useRecoveryChecks,
} from "@/backups/recovery/points";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { EmptyState } from "@/components/EmptyState";
import { StatusChip } from "@/components/StatusChip";
import { formatDuration } from "@/dr/model";
import { useOpenParam } from "@/lib/createParam";

/** 이 시험에서 통과한 백업의 이름(없으면 "—") */
function passedName(check: RecoveryCheck): string {
  const id = check.status.passed;
  return (id && check.status.attempts?.find((a) => a.backup === id)?.backup_name) || "—";
}

/**
 * 보호 › 백업 › 복구 시험 탭(계획 108 §7, `?tab=checks`): 시험 목록(상태·후보 수·통과한 백업·시작·걸린 시간). 이름을 누르면
 * 서랍, `?open=<id>`(만든 직후·경보 링크)도 그 서랍을 연다.
 */
export function RecoveryChecksTab() {
  const { t } = useTranslation();
  const checks = useRecoveryChecks();
  const time = useZoned();
  const [openId, setOpenId] = useState<string | null>(null);
  useOpenParam(setOpenId);
  const rows = checks.data ?? [];
  const opened = rows.find((c) => c.id === openId);
  const now = nowSecs();

  const columns: Column<RecoveryCheck>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (c) => c.name,
      className: "font-medium",
      cell: (c) => (
        <button
          type="button"
          className="text-left underline-offset-4 hover:underline"
          aria-label={t("recoveryChecks.list.openNamed", { name: c.name })}
          onClick={() => setOpenId(c.id)}
        >
          {c.name}
        </button>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (c) => c.status.state,
      cell: (c) => (
        <StatusChip
          tone={CHECK_TONE[c.status.state]}
          busy={isActive(c.status.state)}
          hint={checkHint(c.status.state)}
        >
          {t(`recoveryChecks.state.${c.status.state}`)}
        </StatusChip>
      ),
    },
    {
      id: "candidates",
      header: t("recoveryChecks.list.candidates"),
      numeric: true,
      value: (c) => c.spec.backups.length,
      cell: (c) => c.spec.backups.length,
    },
    {
      id: "passed",
      header: t("recoveryChecks.list.passed"),
      cell: (c) => passedName(c),
    },
    {
      id: "started",
      header: t("recoveryChecks.list.started"),
      priority: 2,
      value: (c) => c.status.started_at ?? 0,
      cell: (c) => (c.status.started_at !== undefined ? time(c.status.started_at) : "—"),
    },
    {
      id: "took",
      header: t("recoveryChecks.list.took"),
      priority: 2,
      value: (c) => elapsedSecs(c, now) ?? -1,
      cell: (c) => {
        const secs = elapsedSecs(c, now);
        return secs !== undefined ? formatDuration(secs) : "—";
      },
    },
  ];

  return (
    <section className="flex flex-col gap-4">
      <DataTable
        id="recovery-checks"
        rows={rows}
        columns={columns}
        rowId={(c) => c.id}
        rowName={(c) => c.name}
        query={checks}
        label={t("recoveryChecks.list.title")}
        empty={t("recoveryChecks.list.empty")}
        emptyState={
          <EmptyState
            title={t("recoveryChecks.list.empty")}
            description={t("recoveryChecks.list.emptyHint")}
          />
        }
      />
      {opened && <RecoveryCheckSheet check={opened} onClose={() => setOpenId(null)} />}
    </section>
  );
}
