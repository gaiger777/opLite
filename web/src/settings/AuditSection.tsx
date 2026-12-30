// 설정 › 감사 기록(계획 151): 보존 기간(90~3650일)과 기록하지 못할 때(계속·막기), 노드마다 저장 상태(`NodeStatus.audit` — 쓰지
// 못함·보관량·디스크 예상). 저장은 아래 저장 막대(`PATCH /settings` `audit`). 막힌 노드는 `{"audit":{"on_failure":"continue"}}`만
// 담은 요청만 받으므로 바꾼 칸만 보낸다. 모든 노드가 기능 `audit-hardening`을 알 때만 그린다(부르는 쪽이 거른다).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useList, useSettings } from "@/api/live";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { StatusChip } from "@/components/StatusChip";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { formatBytes } from "@/lib/format";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { ChoiceCards, SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";
import { stateHint } from "@/stateHints/stateHint";

type OnFailure = components["schemas"]["AuditOnFailure"];

/** 서버 `node::AUDIT_HARDENING` */
export const AUDIT_HARDENING_FEATURE = "audit-hardening";

const MODES: OnFailure[] = ["continue", "block"];

/** 서버와 같은 범위(90~3650일)의 정수만 */
export function parseDays(text: string): number | null {
  const days = /^\d{1,4}$/.test(text.trim()) ? Number(text) : 0;
  return days >= 90 && days <= 3650 ? days : null;
}

function NodeState({ node }: { node: Node }) {
  const { t } = useTranslation();
  const a = (key: string, values?: Record<string, unknown>) => t(`settingsUi.audit.${key}`, values);
  const failing = node.status.audit?.failing;
  const kept = node.status.audit?.retention;
  return (
    <span className="flex flex-wrap items-center justify-end gap-1.5">
      {kept && (
        <span className="text-xs text-muted-foreground">
          {a("kept", { size: formatBytes(kept.bytes) })}
          {kept.short &&
            kept.days_left !== undefined &&
            ` · ${a("daysLeft", { count: kept.days_left })}`}
        </span>
      )}
      {kept?.short && (
        <StatusChip tone="warning" hint={stateHint("audit.short")}>
          {a("short")}
        </StatusChip>
      )}
      {failing ? (
        <StatusChip tone="danger" hint={stateHint("audit.failing")}>
          {a("failing", { reason: t(`audit.verify.failReason.${failing.reason}`) })}
        </StatusChip>
      ) : (
        <StatusChip tone="success">{a("working")}</StatusChip>
      )}
    </span>
  );
}

export function AuditSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const nodes = useList("node");
  const busy = useSettingsBusy();
  const saved = settings.data?.spec.audit;
  const savedMode: OnFailure = saved?.on_failure ?? "continue";
  const savedDays = saved?.retention_days?.toString() ?? "";
  const [mode, setMode] = useState<OnFailure | null>(null);
  const [daysText, setDaysText] = useState<string | null>(null);
  const [daysOpen, setDaysOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const m = mode ?? savedMode;
  const text = daysText ?? savedDays;
  const days = parseDays(text);
  const daysChanged = text.trim() !== savedDays;
  const invalid = daysChanged && days === null;
  const a = (key: string, values?: Record<string, unknown>) => t(`settingsUi.audit.${key}`, values);
  const title = a("title");

  const reset = () => {
    setMode(null);
    setDaysText(null);
  };
  useSaveUnit({
    id: "audit",
    order,
    title,
    changes: m !== savedMode || daysChanged ? [a("change")] : [],
    validate() {
      if (invalid) setDaysOpen(true);
      return !invalid;
    },
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          audit: {
            ...(m !== savedMode && { on_failure: m }),
            ...(daysChanged && days !== null && { retention_days: days }),
          },
        });
        reset();
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      reset();
      setError(null);
    },
  });

  if (!settings.data) {
    return null;
  }
  const off = !write || busy;
  return (
    <SettingsCard
      id="audit"
      title={title}
      sub={a("sub")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="audit-retention"
        name={a("retention")}
        description={a("retentionShort")}
        value={days === null ? a("retentionNone") : a("days", { count: days })}
        badge={text === "" ? "default" : "changed"}
        canChange={write}
        open={daysOpen || invalid}
        onOpenChange={setDaysOpen}
      >
        <div className="flex flex-col gap-1">
          <Label htmlFor="audit-days" className="text-xs font-normal text-muted-foreground">
            {a("daysLabel")}
          </Label>
          <Input
            id="audit-days"
            autoComplete="off"
            inputMode="numeric"
            placeholder="365"
            className="w-32"
            value={text}
            disabled={off}
            aria-invalid={invalid}
            aria-describedby="audit-days-help"
            onChange={(e) => setDaysText(e.target.value === savedDays ? null : e.target.value)}
          />
          <p id="audit-days-help" className="text-xs text-muted-foreground">
            {a("retentionHelp")}
          </p>
          {invalid && (
            <p role="alert" className="text-xs text-destructive">
              {a("badDays")}
            </p>
          )}
        </div>
      </SettingRow>
      <SettingRow
        id="audit-on-failure"
        name={a("onFailure")}
        description={a("onFailureShort")}
        value={a(`modes.${m}`)}
        badge={m === "continue" ? "default" : "changed"}
      >
        <ChoiceCards
          name="audit-on-failure"
          labelledBy="setting-audit-on-failure-name"
          value={m}
          disabled={off}
          choices={MODES.map((value) => ({
            value,
            label: a(`modes.${value}`),
            description: a(`modeHint.${value}`),
          }))}
          onChange={(next) => setMode(next === savedMode ? null : next)}
        />
        {m === "block" && (
          <p role="note" className="text-[12.5px] text-warning-fg">
            {a("blockWarning")}
          </p>
        )}
      </SettingRow>
      {(nodes.data ?? []).length > 0 && (
        <SettingRow id="audit-nodes" name={a("nodes")}>
          <ul className="flex flex-col gap-1.5">
            {(nodes.data ?? []).map((node) => (
              <li
                key={node.id}
                data-audit-state={node.name}
                className="flex flex-wrap items-center justify-between gap-2"
              >
                <span className="font-medium">{node.name}</span>
                <NodeState node={node} />
              </li>
            ))}
          </ul>
        </SettingRow>
      )}
    </SettingsCard>
  );
}
