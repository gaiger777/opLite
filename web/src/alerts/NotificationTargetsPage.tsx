import { useQueryClient } from "@tanstack/react-query";
import { Mail, Plus } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useNotificationTargets, type NotificationTargetView } from "@/alerts/alerts";
import { destinationText } from "@/alerts/targets";
import { api, call } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { ListPending } from "@/components/ListPending";
import { RowActions } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import { SettingsDraftProvider } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { stateHint } from "@/stateHints/stateHint";

/** 대상 작성기(만들기 개편 CX-7) — 처음 열 때 조각과 문구를 받는다 */
const TargetComposer = lazy(() => import("@/alerts/create/load").then((m) => m.targetComposer()));

/**
 * 알림 대상(SMTP·webhook): 목록, 만들기·고치기·지우기, 시험 보내기. 비밀이 있어 admin만 다루고 watch로 받지 않는다.
 */
export function NotificationTargetsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.can("read", "notification-target");
  const queryClient = useQueryClient();
  const targets = useNotificationTargets(admin);
  const [dialog, setDialog] = useState<{
    target: NotificationTargetView | null;
    seed?: NotificationTargetView;
  } | null>(null);
  const [deleting, setDeleting] = useState<NotificationTargetView | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [testing, setTesting] = useState<string | null>(null);
  const opener = useRef<HTMLElement | null>(null);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["notification-targets"] });
  // "+ 만들기"·처음 설정 도우미(`?create=1`, 계획 80-8)가 만들기 작성기를 연다(`&from=<이름>`이면 비슷하게).
  useCreateParam(
    ({ from }) =>
      setDialog({
        target: null,
        seed: targets.data?.find((x) => x.name === from || x.id === from),
      }),
    admin,
    targets.isSuccess,
  );

  if (!admin) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader
          nav="/settings/notifications"
          help="notificationTargets"
          intro={t("help.notificationTargets.intro")}
        />
        <p className="text-sm text-muted-foreground">{t("alerts.targets.adminOnly")}</p>
      </div>
    );
  }

  async function test(target: NotificationTargetView) {
    setTesting(target.id);
    try {
      const result = await call(
        api.POST("/notification-targets/{key}/test", { params: { path: { key: target.id } } }),
      );
      if (result.ok) {
        toast.success(t("alerts.targets.testSent", { name: target.name }));
      } else {
        toast.error(
          t("alerts.targets.testFailed", { name: target.name, error: result.error ?? "" }),
        );
      }
    } catch (err) {
      toast.error(
        t("alerts.targets.testFailed", { name: target.name, error: errorMessage(t, err) }),
      );
    } finally {
      setTesting(null);
    }
  }

  const list = targets.data ?? [];
  const create = (
    <Button
      disabled={!targets.isSuccess}
      onClick={(e) => {
        opener.current = e.currentTarget;
        setDialog({ target: null });
      }}
    >
      <Plus />
      {t("alerts.targets.createTitle")}
    </Button>
  );
  return (
    // 설정 틀(계획 85-7): 카드 안 줄 — 이름 · 종류와 보내는 곳 · 상태 · 주 동작 "시험 보내기" + ⋯
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader
          id="targets-title"
          nav="/settings/notifications"
          help="notificationTargets"
          intro={t("help.notificationTargets.intro")}
          actions={create}
        />
        {targets.isSuccess && list.length === 0 ? (
          <EmptyState
            icon={Mail}
            title={t("alerts.targets.empty")}
            description={t("help.notificationTargets.empty")}
            help="notificationTargets.page"
          />
        ) : (
          <SettingsCard id="targets" title={t("nav.notificationTargets")}>
            {!targets.isSuccess ? (
              <div className="px-4 py-3.5 sm:px-[18px]">
                <ListPending error={targets.error} />
              </div>
            ) : (
              list.map((target) => (
                <SettingRow
                  key={target.id}
                  id={`target-${target.id}`}
                  name={target.name}
                  description={`${
                    target.target.kind === "smtp"
                      ? t("alerts.targets.kinds.smtp")
                      : t(`alerts.targets.formats.${target.target.format}`)
                  } · ${destinationText(target)}`}
                  value={
                    <StatusChip
                      tone={target.enabled ? "success" : "neutral"}
                      hint={!target.enabled && stateHint("alerts.targetOff")}
                    >
                      {t(target.enabled ? "alerts.targets.on" : "alerts.targets.off")}
                    </StatusChip>
                  }
                  control={
                    <RowActions
                      name={target.name}
                      primary={{
                        id: "test",
                        label: t("alerts.targets.test"),
                        reason: testing === target.id ? t("alerts.targets.testing") : null,
                        onSelect: () => void test(target),
                      }}
                      similar={(el) => {
                        opener.current = el;
                        setDialog({ target: null, seed: target });
                      }}
                      items={[
                        {
                          id: "edit",
                          label: t("table.edit"),
                          onSelect: (el) => {
                            opener.current = el;
                            setDialog({ target });
                          },
                        },
                        {
                          id: "delete",
                          label: t("common.delete"),
                          destructive: true,
                          onSelect: (el) => {
                            opener.current = el;
                            setDeleting(target);
                            setDeleteOpen(true);
                          },
                        },
                      ]}
                    />
                  }
                />
              ))
            )}
          </SettingsCard>
        )}
        {dialog && (
          <Suspense fallback={null}>
            <TargetComposer
              target={dialog.target}
              seed={dialog.seed}
              taken={list.map((x) => x.name)}
              onClose={() => {
                setDialog(null);
                // 작성기 서랍은 연 단추를 모른다 — 단추가 아직 있으면 그리로
                setTimeout(() => {
                  if (opener.current?.isConnected) {
                    opener.current.focus();
                  }
                });
              }}
              onDone={changed}
            />
          </Suspense>
        )}
        <ConfirmDialog
          open={deleteOpen}
          onOpenChange={setDeleteOpen}
          returnFocus={opener}
          title={t("alerts.targets.deleteTitle", { name: deleting?.name })}
          description={t("alerts.targets.deleteDescription")}
          confirmLabel={t("common.delete")}
          onConfirm={async () => {
            const target = deleting!;
            await call(
              api.DELETE("/notification-targets/{key}", {
                params: { path: { key: target.id }, header: { "If-Match": target.revision } },
              }),
            );
            toast.success(t("alerts.targets.deleted", { name: target.name }));
            await changed();
          }}
        />
      </div>
    </SettingsDraftProvider>
  );
}
