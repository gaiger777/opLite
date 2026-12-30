// 노드 OS 패치(계획 199): 범위와 시작 시각을 고르고, 멈추는 VM이 있는지 계획으로 먼저 본 뒤 시작한다(롤링 업그레이드의 패키지 단계 `os`).
import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { CircleCheck, TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, ApiError, call } from "@/api/client";
import type { components } from "@/api/schema";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { impact } from "@/patches/model";
import { ScopeField } from "@/patches/ScopeField";
import { PlanView, UPGRADES_KEY } from "@/settings/ClusterUpgradeSection";

type Schemas = components["schemas"];

const MAX_AHEAD_MS = 90 * 86_400_000;

export function NodePatchDialog({ onClose }: { onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [scope, setScope] = useState<Schemas["OsPatchScope"]>("security");
  const [later, setLater] = useState(false);
  const [at, setAt] = useState("");
  const [badTime, setBadTime] = useState(false);
  const [moveBack, setMoveBack] = useState(true);
  const [noMargin, setNoMargin] = useState(false);
  const [vmActions, setVmActions] = useState<Record<string, Schemas["VmAction"]>>({});
  const body: Schemas["UpgradeOptions"] = {
    packages: "os",
    os_scope: scope,
    restart: "auto",
    move_back: moveBack,
    allow_no_quorum_margin: noMargin,
    vm_actions: vmActions,
  };
  const plan = useQuery({
    queryKey: [...UPGRADES_KEY, "os-plan", body],
    queryFn: () => call(api.POST("/cluster-upgrades/preview", { body })),
    placeholderData: keepPreviousData,
  });
  const p = plan.data;
  const { live, stops } = p ? impact(p) : { live: 0, stops: [] };
  const margin = noMargin || p?.checks.some((c) => c.code === "quorum_margin");

  async function start() {
    const time = later ? new Date(at).getTime() : undefined;
    if (time !== undefined && !(time > Date.now() && time < Date.now() + MAX_AHEAD_MS)) {
      setBadTime(true);
      return false;
    }
    try {
      await call(
        api.POST("/cluster-upgrades", {
          body: { ...body, ...(time !== undefined && { start_at: time }) },
        }),
      );
    } catch (err) {
      // 점검이 그 사이 바뀌었으면 새 계획을 보인다.
      if (err instanceof ApiError && err.code === "upgrade_precheck_failed") void plan.refetch();
      throw err;
    }
    toast.success(t(later ? "patches.node.scheduled" : "patches.node.started"));
    await queryClient.invalidateQueries({ queryKey: UPGRADES_KEY, exact: true });
  }

  return (
    <CreateSheet
      title={t("patches.node.title")}
      description={t("patches.node.text")}
      submitLabel={t(later ? "patches.node.schedule" : "patches.node.start")}
      submitDisabled={!p?.can_start || plan.isFetching}
      size="xl"
      onClose={onClose}
      onSubmit={start}
    >
      <ScopeField scope={scope} onChange={setScope} />
      <Field id="patch-when" label={t("patches.node.when")}>
        <NativeSelect
          id="patch-when"
          value={later ? "later" : "now"}
          onChange={(e) => setLater(e.target.value === "later")}
        >
          <NativeSelectOption value="now">{t("patches.node.now")}</NativeSelectOption>
          <NativeSelectOption value="later">{t("patches.node.later")}</NativeSelectOption>
        </NativeSelect>
      </Field>
      {later && (
        <Field
          id="patch-at"
          label={t("patches.node.at")}
          help={t("patches.node.atHelp")}
          error={badTime ? "patches.node.badTime" : undefined}
        >
          {(a11y) => (
            <Input
              id="patch-at"
              type="datetime-local"
              value={at}
              onChange={(e) => {
                setAt(e.target.value);
                setBadTime(false);
              }}
              {...a11y}
            />
          )}
        </Field>
      )}
      <div className="flex flex-col gap-2">
        <Label className="flex items-center gap-2 font-normal">
          <Checkbox checked={moveBack} onCheckedChange={(on) => setMoveBack(on === true)} />
          {t("patches.node.moveBack")}
        </Label>
        {margin && (
          <Label className="flex items-center gap-2 font-normal">
            <Checkbox checked={noMargin} onCheckedChange={(on) => setNoMargin(on === true)} />
            {t("settingsUi.upgrade.allowNoMargin")}
          </Label>
        )}
      </div>
      {plan.isError && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, plan.error)}
        </p>
      )}
      {plan.isPending && (
        <p className="text-sm text-muted-foreground">{t("patches.node.planning")}</p>
      )}
      {p && p.nodes.some((n) => !n.skip) && (
        <div
          data-testid="patch-impact"
          className="flex items-start gap-2 rounded-lg border bg-muted/50 px-3 py-2 text-sm"
        >
          {stops.length === 0 ? (
            <CircleCheck aria-hidden className="mt-0.5 size-4 shrink-0 text-success-fg" />
          ) : (
            <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-warning-fg" />
          )}
          <div className="flex min-w-0 flex-col gap-0.5">
            <p className="font-medium">
              {stops.length === 0
                ? t("patches.node.noStops")
                : t("patches.node.stops", { count: stops.length, names: stops.join(", ") })}
            </p>
            {live > 0 && <p>{t("patches.node.live", { count: live })}</p>}
            {stops.length > 0 && (
              <p className="text-muted-foreground">{t("patches.node.stopsHelp")}</p>
            )}
          </div>
        </div>
      )}
      {p && (
        <PlanView
          os
          plan={p}
          write
          onChoose={(vm, action) => setVmActions((v) => ({ ...v, [vm]: action }))}
        />
      )}
    </CreateSheet>
  );
}
