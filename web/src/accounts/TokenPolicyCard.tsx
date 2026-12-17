// API 토큰 정책 카드(계획 122): 관리 › 보안의 설정 줄 셋 — 최대 기한(기본 1년), 기한 없는 토큰 허용(기본 끔), 자동 교체 최대
// 기간(기본 365일, 0 = 제한 없음). 저장 막대가 `PATCH /settings {api_tokens}`로 통째 보낸다. 서버가 만들 때·교체할 때 지킨다.
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { TokenPolicy } from "@/accounts/expiry";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

const DEFAULTS: TokenPolicy = { max_days: 365, allow_no_expiry: false, rotation_max_days: 365 };

/** 1~3650일(서버 `ApiTokenPolicy::check`와 같다) */
function validDays(text: string, zero: boolean): boolean {
  const n = Number(text);
  return /^\d+$/.test(text) && n <= 3650 && (zero || n >= 1);
}

export function TokenPolicyCard({ saved }: { saved: TokenPolicy | null }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const busy = useSettingsBusy();
  const base = saved ?? DEFAULTS;
  const [maxDays, setMaxDays] = useState(String(base.max_days));
  const [noExpiry, setNoExpiry] = useState(base.allow_no_expiry);
  const [rotationDays, setRotationDays] = useState(String(base.rotation_max_days));
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const title = t("tokenPolicy.title");
  const okMax = validDays(maxDays, false);
  const okRotation = validDays(rotationDays, true);
  const changes = [
    maxDays !== String(base.max_days) && t("tokenPolicy.maxDays"),
    noExpiry !== base.allow_no_expiry && t("tokenPolicy.allowNoExpiry"),
    rotationDays !== String(base.rotation_max_days) && t("tokenPolicy.rotationDays"),
  ].filter((c): c is string => !!c);

  useSaveUnit({
    id: "api-tokens",
    order: 2,
    title,
    changes,
    validate: () => okMax && okRotation,
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          api_tokens: {
            max_days: Number(maxDays),
            allow_no_expiry: noExpiry,
            rotation_max_days: Number(rotationDays),
          },
        });
        setOpen(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setMaxDays(String(base.max_days));
      setNoExpiry(base.allow_no_expiry);
      setRotationDays(String(base.rotation_max_days));
      setError(null);
    },
  });

  const toggle = (id: string) => (next: boolean) => setOpen(next ? id : null);
  const days = (text: string) => t("tokenPolicy.days", { count: Number(text) });
  return (
    <SettingsCard
      id="api-tokens"
      title={title}
      sub={t("settingsUi.allNodes")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="token-max-days"
        name={t("tokenPolicy.maxDays")}
        description={t("tokenPolicy.maxDaysShort")}
        value={days(maxDays)}
        badge={maxDays === String(DEFAULTS.max_days) ? "default" : undefined}
        canChange
        open={open === "max"}
        onOpenChange={toggle("max")}
      >
        <Field
          id="token-max-days-input"
          label={t("tokenPolicy.maxDays")}
          help={t("tokenPolicy.maxDaysHelp")}
          error={okMax ? undefined : "tokenPolicy.badDays"}
        >
          {(a11y) => (
            <Input
              id="token-max-days-input"
              inputMode="numeric"
              className="w-28"
              value={maxDays}
              disabled={busy}
              onChange={(e) => setMaxDays(e.target.value.trim())}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
      <SettingRow
        id="token-no-expiry"
        name={t("tokenPolicy.allowNoExpiry")}
        description={t("tokenPolicy.allowNoExpiryShort")}
        value={noExpiry ? t("tokenPolicy.allowed") : t("tokenPolicy.notAllowed")}
        badge={noExpiry ? undefined : "default"}
        canChange
        open={open === "never"}
        onOpenChange={toggle("never")}
      >
        <div className="flex items-center gap-2">
          <Checkbox
            id="token-no-expiry-check"
            checked={noExpiry}
            disabled={busy}
            onCheckedChange={(v) => setNoExpiry(v === true)}
          />
          <Label htmlFor="token-no-expiry-check">{t("tokenPolicy.allowNoExpiryCheck")}</Label>
        </div>
      </SettingRow>
      <SettingRow
        id="token-rotation-days"
        name={t("tokenPolicy.rotationDays")}
        description={t("tokenPolicy.rotationDaysShort")}
        value={rotationDays === "0" ? t("tokenPolicy.noLimit") : days(rotationDays)}
        badge={rotationDays === String(DEFAULTS.rotation_max_days) ? "default" : undefined}
        canChange
        open={open === "rotation"}
        onOpenChange={toggle("rotation")}
      >
        <Field
          id="token-rotation-days-input"
          label={t("tokenPolicy.rotationDays")}
          help={t("tokenPolicy.rotationDaysHelp")}
          error={okRotation ? undefined : "tokenPolicy.badDays"}
        >
          {(a11y) => (
            <Input
              id="token-rotation-days-input"
              inputMode="numeric"
              className="w-28"
              value={rotationDays}
              disabled={busy}
              onChange={(e) => setRotationDays(e.target.value.trim())}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
    </SettingsCard>
  );
}
