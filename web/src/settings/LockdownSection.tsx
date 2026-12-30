// 설정 › 잠금 모드(계획 104 §2·§4.3): 모드(끔·보통·엄격)와 예외 사용자, 엄격 확인 대화상자, 비상 해제·엄격 복구 경고, 노드마다
// 맞춘 결과(`NodeStatus.lockdown` — SSH·Cockpit·콘솔·없는 사용자·비상 해제·오류). 저장은 아래 저장 막대(`PATCH /settings`
// `lockdown` — 값 전체, 엄격이면 보낼 때마다 `confirm: "strict"`). 모든 노드가 기능 `lockdown`을 알 때만 그린다(부르는 쪽이 거른다).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useList, useSettings } from "@/api/live";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { HintText } from "@/components/Hint";
import { StatusChip } from "@/components/StatusChip";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { ChoiceCards, SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";
import { stateHint } from "@/stateHints/stateHint";

type Mode = components["schemas"]["LockdownMode"];

/** 서버 `node::LOCKDOWN` — 모든 노드가 알 때만 잠금 모드를 받는다(409 `feature_unavailable`) */
export const LOCKDOWN_FEATURE = "lockdown";

const MODES: Mode[] = ["off", "normal", "strict"];

/** 쉼표·빈칸으로 나눈 사용자 이름(겹친 것은 하나로 — 서버는 겹침을 400으로 거절한다) */
export function splitUsers(text: string): string[] {
  return [...new Set(text.split(/[\s,]+/).filter((u) => u !== ""))];
}

/** 예외 사용자 검사(서버 `check_exception_users`와 같은 규칙): 오류 번역 키와 값, 맞으면 null */
export function usersError(users: readonly string[]): { key: string; name?: string } | null {
  if (users.length > 16) {
    return { key: "settingsUi.lockdown.errors.tooMany" };
  }
  for (const name of users) {
    if (name === "root") {
      return { key: "settingsUi.lockdown.errors.root" };
    }
    if (!/^[a-z_][a-z0-9_-]{0,31}$/.test(name)) {
      return { key: "settingsUi.lockdown.errors.name", name };
    }
  }
  return null;
}

/** 노드 하나가 맞춘 결과의 칩들 */
function NodeState({ node }: { node: Node }) {
  const { t } = useTranslation();
  const l = node.status.lockdown;
  const n = (key: string, values?: Record<string, unknown>) =>
    t(`settingsUi.lockdown.node.${key}`, values);
  if (!l) {
    return <HintText hint={stateHint("settings.lockdownUnknown")}>{n("unknown")}</HintText>;
  }
  return (
    <span className="flex flex-wrap justify-end gap-1">
      {l.error && <StatusChip tone="danger">{n("error", { error: l.error })}</StatusChip>}
      {l.overridden && (
        <StatusChip tone="warning" hint={stateHint("settings.lockdownOverridden")}>
          {n("overridden")}
        </StatusChip>
      )}
      <StatusChip tone={l.ssh === "on" ? "neutral" : "success"}>{n(`ssh.${l.ssh}`)}</StatusChip>
      <StatusChip tone={l.cockpit === "on" ? "neutral" : "success"}>
        {n(`cockpit.${l.cockpit}`)}
      </StatusChip>
      <StatusChip tone="neutral">{n(`console.${l.console}`)}</StatusChip>
      {(l.missing_users?.length ?? 0) > 0 && (
        <StatusChip tone="warning" hint={stateHint("settings.lockdownMissing")}>
          {n("missing", { users: (l.missing_users ?? []).join(", ") })}
        </StatusChip>
      )}
    </span>
  );
}

export function LockdownSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const nodes = useList("node");
  const busy = useSettingsBusy();
  const saved = settings.data?.spec.lockdown;
  const savedMode: Mode = saved?.mode ?? "off";
  const savedUsers = (saved?.exception_users ?? []).join(", ");
  const [mode, setMode] = useState<Mode | null>(null);
  const [usersText, setUsersText] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [usersOpen, setUsersOpen] = useState(false);
  const [checked, setChecked] = useState(false);
  const m = mode ?? savedMode;
  const text = usersText ?? savedUsers;
  const users = splitUsers(text);
  const invalid = usersError(users);
  const title = t("settingsUi.lockdown.title");
  const l = (key: string, values?: Record<string, unknown>) =>
    t(`settingsUi.lockdown.${key}`, values);
  const dirty = m !== savedMode || users.join(",") !== (saved?.exception_users ?? []).join(",");

  useSaveUnit({
    id: "lockdown",
    order,
    title,
    changes: dirty ? [l("change")] : [],
    validate() {
      setChecked(true);
      if (invalid) setUsersOpen(true);
      return invalid === null;
    },
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          lockdown: {
            mode: m,
            exception_users: users,
            // 엄격은 보낼 때마다 확인한다(서버 400 `confirmation_required`)
            ...(m === "strict" && { confirm: "strict" }),
          },
        });
        setMode(null);
        setUsersText(null);
        setChecked(false);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setMode(null);
      setUsersText(null);
      setError(null);
      setChecked(false);
    },
  });

  if (!settings.data) {
    return null;
  }
  const off = !write || busy;
  const shownError = checked || usersText !== null ? invalid : null;
  return (
    <SettingsCard
      id="lockdown"
      title={title}
      sub={l("sub")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="lockdown-mode"
        name={l("mode")}
        description={l("modeShort")}
        value={l(`modes.${m}`)}
        badge={m === "off" ? "default" : "changed"}
      >
        <ChoiceCards
          name="lockdown-mode"
          labelledBy="setting-lockdown-mode-name"
          value={m}
          disabled={off}
          choices={MODES.map((value) => ({
            value,
            label: l(`modes.${value}`),
            description: l(`modeHint.${value}`),
          }))}
          onChange={(next) => {
            // 엄격으로 바꾸기는 먼저 묻는다(이미 엄격이면 묻지 않는다)
            if (next === "strict" && savedMode !== "strict") {
              setAsking(true);
              return;
            }
            setMode(next === savedMode ? null : next);
          }}
        />
        {m !== "off" && (
          <p className="text-[12.5px] text-muted-foreground" data-lockdown-release>
            {l("release")}
          </p>
        )}
        {m === "strict" && (
          <p role="note" className="text-[12.5px] text-warning-fg">
            {l("strictWarning")}
          </p>
        )}
      </SettingRow>
      <SettingRow
        id="lockdown-exceptions"
        name={l("exceptions")}
        description={l("exceptionsShort")}
        value={users.length > 0 ? users.join(", ") : l("exceptionsNone")}
        canChange={write}
        open={usersOpen || shownError !== null}
        onOpenChange={setUsersOpen}
      >
        <div className="flex flex-col gap-1">
          <Label htmlFor="lockdown-users" className="text-xs font-normal text-muted-foreground">
            {l("exceptionsLabel")}
          </Label>
          <Input
            id="lockdown-users"
            autoComplete="off"
            spellCheck={false}
            placeholder="admin, ops"
            value={text}
            disabled={off}
            aria-invalid={shownError !== null}
            aria-describedby="lockdown-users-help"
            onChange={(e) => setUsersText(e.target.value === savedUsers ? null : e.target.value)}
          />
          <p id="lockdown-users-help" className="text-xs text-muted-foreground">
            {l("exceptionsHelp")}
          </p>
          {shownError && (
            <p role="alert" className="text-xs text-destructive">
              {t(shownError.key, { name: shownError.name })}
            </p>
          )}
        </div>
      </SettingRow>
      {(nodes.data ?? []).length > 0 && (
        <SettingRow id="lockdown-nodes" name={l("nodes")} description={l("nodesShort")}>
          <ul className="flex flex-col gap-1.5">
            {(nodes.data ?? []).map((node) => (
              <li
                key={node.id}
                data-lockdown-node={node.name}
                className="flex flex-wrap items-center justify-between gap-2"
              >
                <span className="font-medium">{node.name}</span>
                <NodeState node={node} />
              </li>
            ))}
          </ul>
        </SettingRow>
      )}
      <ConfirmDialog
        open={asking}
        onOpenChange={setAsking}
        title={l("confirmTitle")}
        description={l("confirmDescription")}
        confirmLabel={l("confirm")}
        onConfirm={async () => setMode("strict")}
      >
        <p className="text-sm text-muted-foreground">{l("strictWarning")}</p>
      </ConfirmDialog>
    </SettingsCard>
  );
}
