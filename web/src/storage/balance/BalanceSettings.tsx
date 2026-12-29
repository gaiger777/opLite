// 스토리지 균형 설정 서랍(admin): 모드·사용률 기준·예측 기간·풀 그룹. 연 때의 서버 값에서 고치고 바뀐 것만 보낸다.
import { useQueryClient } from "@tanstack/react-query";
import { Plus, Trash2 } from "lucide-react";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useList, useSettings } from "@/api/live";
import type { PlacementMode } from "@/api/types";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { MODES } from "@/placement/balance";
import { patchSettings, withSettingsError } from "@/settings/save";
import {
  balanceErrors,
  type BalanceForm,
  balanceForm,
  balancePatch,
} from "@/storage/balance/balance";

export function BalanceSettings({
  returnFocus,
  onClose,
  onSaved,
}: {
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onSaved(): Promise<void>;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const pools = useList("storage-pool");
  const [edited, setEdited] = useState<BalanceForm | null>(null);
  const [checked, setChecked] = useState(false);
  const current = balanceForm(settings.data?.spec.storage_balance);
  const form = edited ?? current;
  const change = (part: Partial<BalanceForm>) => setEdited({ ...form, ...part });
  const setGroup = (i: number, part: Partial<BalanceForm["groups"][number]>) =>
    change({ groups: form.groups.map((g, n) => (n === i ? { ...g, ...part } : g)) });
  const patch = balancePatch(form, current);
  const unchanged = Object.keys(patch).length === 0;
  const errors = balanceErrors(form);
  const error = (key: string | undefined) =>
    checked && key ? t(`storageBalance.errors.${key}`) : undefined;
  // 백업 풀에는 VM 디스크를 두지 않는다.
  const choices = (pools.data ?? []).filter((p) => !p.spec.backups).map((p) => p.name);

  async function save() {
    setChecked(true);
    if (errors.threshold || errors.days || errors.groups || !settings.data) {
      return false;
    }
    const revision = settings.data.revision;
    await withSettingsError(t, () =>
      patchSettings(queryClient, revision, { storage_balance: patch }),
    );
    toast.success(t("storageBalance.saved"));
    await onSaved();
  }

  return (
    <CreateSheet
      title={t("storageBalance.settingsTitle")}
      description={t("storageBalance.settingsDescription")}
      submitLabel={t("storageBalance.save")}
      submitDisabled={!settings.data || unchanged}
      dirty={!unchanged}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={save}
    >
      <Field
        id="storage-balance-mode"
        label={t("storageBalance.mode")}
        help={t(`storageBalance.modeHint.${form.mode}`)}
      >
        {(a11y) => (
          <NativeSelect
            id="storage-balance-mode"
            value={form.mode}
            onChange={(e) => change({ mode: e.target.value as PlacementMode })}
            {...a11y}
          >
            {MODES.map((m) => (
              <NativeSelectOption key={m} value={m}>
                {t(`storageBalance.modes.${m}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id="storage-balance-threshold"
        label={t("storageBalance.threshold")}
        error={error(errors.threshold)}
        help={t("storageBalance.thresholdHint")}
      >
        {(a11y) => (
          <Input
            id="storage-balance-threshold"
            type="number"
            min={50}
            max={95}
            value={form.threshold}
            onChange={(e) => change({ threshold: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="storage-balance-days"
        label={t("storageBalance.daysField")}
        error={error(errors.days)}
        help={t("storageBalance.daysHint")}
      >
        {(a11y) => (
          <Input
            id="storage-balance-days"
            type="number"
            min={0}
            max={90}
            value={form.days}
            onChange={(e) => change({ days: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <div className="flex flex-col gap-3">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-sm font-medium">{t("storageBalance.groups")}</h3>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => change({ groups: [...form.groups, { name: "", pools: [] }] })}
          >
            <Plus />
            {t("storageBalance.addGroup")}
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">{t("storageBalance.groupsHint")}</p>
        {error(errors.groups) && (
          <p role="alert" className="text-sm text-danger-fg">
            {error(errors.groups)}
          </p>
        )}
        {form.groups.map((g, i) => {
          const others = form.groups.filter((_, n) => n !== i).flatMap((o) => o.pools);
          // 묶은 뒤 지운 풀도 보여 뺄 수 있게 한다.
          const gone = pools.isSuccess ? g.pools.filter((p) => !choices.includes(p)) : [];
          return (
            <div key={i} className="flex flex-col gap-3 rounded-lg border p-3">
              <div className="flex items-end gap-2">
                <div className="min-w-0 flex-1">
                  <Field id={`storage-balance-group-${i}`} label={t("storageBalance.groupName")}>
                    {(a11y) => (
                      <Input
                        id={`storage-balance-group-${i}`}
                        value={g.name}
                        onChange={(e) => setGroup(i, { name: e.target.value })}
                        {...a11y}
                      />
                    )}
                  </Field>
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  aria-label={t("storageBalance.removeGroup", { name: g.name })}
                  onClick={() => change({ groups: form.groups.filter((_, n) => n !== i) })}
                >
                  <Trash2 />
                </Button>
              </div>
              <ul
                aria-label={t("storageBalance.groupPools", { name: g.name })}
                className="flex flex-col gap-1.5"
              >
                {[...choices, ...gone].map((name) => (
                  <li key={name}>
                    <label className="flex items-center gap-2 text-sm">
                      <Checkbox
                        checked={g.pools.includes(name)}
                        disabled={others.includes(name)}
                        onCheckedChange={(on) =>
                          setGroup(i, {
                            pools:
                              on === true ? [...g.pools, name] : g.pools.filter((p) => p !== name),
                          })
                        }
                      />
                      <span>{name}</span>
                      {(others.includes(name) || gone.includes(name)) && (
                        <span className="text-xs text-muted-foreground">
                          {t(
                            gone.includes(name)
                              ? "storageBalance.deletedPool"
                              : "storageBalance.inOther",
                          )}
                        </span>
                      )}
                    </label>
                  </li>
                ))}
              </ul>
            </div>
          );
        })}
      </div>
    </CreateSheet>
  );
}
