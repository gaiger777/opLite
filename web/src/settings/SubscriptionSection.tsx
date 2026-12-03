import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { SETTINGS_KEY, SUBSCRIPTION_KEY, useSubscription } from "@/api/live";
import type { SubscriptionInfo, SubscriptionState } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ListPending } from "@/components/ListPending";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { formatDate } from "@/lib/format";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { settingsError, withSettingsError } from "@/settings/save";

const TONE: Record<SubscriptionState, StatusTone> = {
  active: "success",
  expired: "danger",
  over_limit: "danger",
  none: "neutral",
  invalid: "warning",
};

/**
 * 구독 카드(계획 85-7 — 설정 틀의 줄 + 저장 막대): 상태·고객·등급·노드·만료일 줄, admin은 "구독 키" 줄의 "바꾸기"로 키를 넣고
 * 저장 막대로 보낸다(`PUT /subscription` — 클러스터 설정이 아닌 제 리소스). 키를 지우기는 확인 뒤 바로. 키 문자열은 서버가 돌려주지
 * 않는다.
 */
export function SubscriptionSection({ write }: { write: boolean }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const subscription = useSubscription();
  const busy = useSettingsBusy();
  const [key, setKey] = useState("");
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  // 대화상자를 닫으면 포커스를 돌려줄 곳: 지우기 버튼, 지워서 버튼이 사라지면 카드 제목
  const returnFocus = useRef<HTMLElement | null>(null);
  const title = t("settings.subscription.title");

  const info = subscription.data;
  const store = (updated: SubscriptionInfo) => {
    queryClient.setQueryData(SUBSCRIPTION_KEY, updated);
    // 구독 키는 설정에 있다(watch 이벤트를 기다리지 않고 다시 읽는다).
    void queryClient.invalidateQueries({ queryKey: SETTINGS_KEY });
  };

  useSaveUnit({
    id: "subscription",
    order: 1,
    title,
    own: true,
    changes: key.trim() !== "" ? [t("settings.subscription.key")] : [],
    async save() {
      setError(null);
      try {
        store(await call(api.PUT("/subscription", { body: { key: key.trim() } })));
        setKey("");
        setOpen(false);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setKey("");
      setError(null);
    },
  });

  return (
    <>
      <SettingsCard
        id="subscription"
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
        {!info ? (
          <div className="px-4 py-3.5 sm:px-[18px]">
            <ListPending error={subscription.error} />
          </div>
        ) : (
          <>
            <SettingRow
              id="subscription-state"
              name={t("common.state")}
              value={
                <span className="inline-flex flex-wrap items-center justify-end gap-1.5">
                  <StatusChip tone={TONE[info.state]}>
                    {t(`settings.subscription.states.${info.state}`)}
                  </StatusChip>
                  {info.development && (
                    <StatusChip tone="neutral">{t("settings.subscription.development")}</StatusChip>
                  )}
                </span>
              }
            />
            {info.customer && (
              <SettingRow
                id="subscription-customer"
                name={t("settings.subscription.customer")}
                value={info.customer}
              />
            )}
            {info.level && (
              <SettingRow
                id="subscription-level"
                name={t("settings.subscription.level")}
                value={t(`settings.subscription.levels.${info.level}`)}
              />
            )}
            <SettingRow
              id="subscription-nodes"
              name={t("settings.subscription.nodes")}
              description={t("settingsUi.subscription.nodesShort")}
              value={
                info.nodes === undefined ? info.used_nodes : `${info.used_nodes} / ${info.nodes}`
              }
            />
            {info.expires_at !== undefined && (
              <SettingRow
                id="subscription-expires"
                name={t("settings.subscription.expires")}
                value={formatDate(new Date(info.expires_at * 1000), i18n.language)}
              />
            )}
          </>
        )}
        {write && (
          <SettingRow
            id="subscription-key"
            name={t("settings.subscription.key")}
            description={t("settingsUi.subscription.keyShort")}
            canChange
            open={open}
            onOpenChange={setOpen}
            control={
              info &&
              info.state !== "none" && (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  onClick={(e) => {
                    returnFocus.current = e.currentTarget;
                    setRemoving(true);
                  }}
                >
                  {t("settings.subscription.remove")}
                </Button>
              )
            }
          >
            <label htmlFor="settings-subscription-key" className="sr-only">
              {t("settings.subscription.key")}
            </label>
            <textarea
              id="settings-subscription-key"
              rows={3}
              spellCheck={false}
              autoComplete="off"
              value={key}
              disabled={busy}
              aria-describedby="settings-subscription-key-hint"
              onChange={(e) => setKey(e.target.value)}
              className="w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
            />
            <p id="settings-subscription-key-hint" className="text-xs text-muted-foreground">
              {t("settings.subscription.keyHint")}
            </p>
          </SettingRow>
        )}
      </SettingsCard>
      <ConfirmDialog
        open={removing}
        onOpenChange={setRemoving}
        title={t("settings.subscription.removeTitle")}
        description={t("settings.subscription.removeDescription")}
        confirmLabel={t("settings.subscription.remove")}
        returnFocus={returnFocus}
        onConfirm={() =>
          withSettingsError(t, async () => {
            store(await call(api.DELETE("/subscription")));
            // 지우기 단추가 사라진다 — 카드 제목으로
            const heading = document.getElementById("card-subscription-title");
            if (heading) {
              heading.tabIndex = -1;
              returnFocus.current = heading;
            }
            toast.success(t("settings.subscription.removed"));
          })
        }
      />
    </>
  );
}
