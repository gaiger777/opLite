// 계획 121: 볼륨을 다른 풀로 옮기기. 풀을 고르면 서버 미리 보기(`POST /volumes/{key}/move/-preview` — 옮기기와 같은 판단)를
// 그대로 보인다: 라이브/꺼서 복사, 노드, 형식, 필요한 공간, 막는 까닭.
import { useQuery } from "@tanstack/react-query";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { Volume } from "@/api/types";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { trackTask } from "@/tasks/tasks";

type MovePlan = components["schemas"]["MovePlan"];

/** 볼륨 옮기기 대화상자 */
export function MoveVolumeDialog({
  volume,
  returnFocus,
  onClose,
}: {
  volume: Volume;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const pools = useList("storage-pool");
  const [pool, setPool] = useState("");
  const choices = (pools.data ?? []).filter((p) => p.name !== volume.spec.pool);
  const preview = useQuery({
    queryKey: ["move-preview", volume.id, pool],
    queryFn: () =>
      call(
        api.POST("/volumes/{key}/move/-preview", {
          params: { path: { key: volume.id } },
          body: { pool },
        }),
      ) as Promise<MovePlan>,
    enabled: pool !== "",
    retry: false,
    refetchOnWindowFocus: false,
  });
  const plan = preview.data;

  async function submit() {
    const task = await call(
      api.POST("/volumes/{key}/move", {
        params: { path: { key: volume.id } },
        body: { pool },
      }),
    );
    trackTask(task, t("tasks.op.volume-move", { target: volume.name, pool }));
  }

  return (
    <FormDialog
      title={t("volumes.moveTitle", { name: volume.name })}
      description={t("volumes.moveDescription")}
      submitLabel={t("volumes.moveSubmit")}
      submitDisabled={!plan || plan.problems.length > 0}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="move-pool" label={t("volumes.movePool")}>
        {(a11y) => (
          <NativeSelect
            id="move-pool"
            className="w-full"
            value={pool}
            onChange={(e) => setPool(e.target.value)}
            {...a11y}
          >
            <NativeSelectOption value="" disabled>
              {t("volumes.moveChoose")}
            </NativeSelectOption>
            {choices.map((p) => (
              <NativeSelectOption key={p.id} value={p.name}>
                {p.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {pool !== "" && preview.isPending && (
        <p className="text-sm text-muted-foreground">{t("volumes.moveChecking")}</p>
      )}
      {preview.error && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, preview.error)}
        </p>
      )}
      {plan && <MovePlanView plan={plan} />}
    </FormDialog>
  );
}

/** 미리 보기 결과 */
export function MovePlanView({ plan }: { plan: MovePlan }) {
  const { t } = useTranslation();
  const node = plan.node_name ?? plan.node?.slice(-8) ?? "—";
  return (
    <div data-move-plan className="flex flex-col gap-1.5 text-sm">
      <ul className="list-disc pl-5">
        <li>{t(`volumes.moveMode.${plan.mode}`, { node })}</li>
        {plan.from_format !== plan.to_format && (
          <li>{t("volumes.moveFormat", { from: plan.from_format, to: plan.to_format })}</li>
        )}
        <li>
          {plan.available_bytes != null
            ? t("volumes.moveSpaceFree", {
                need: formatBytes(plan.need_bytes),
                free: formatBytes(plan.available_bytes),
              })
            : t("volumes.moveSpace", { need: formatBytes(plan.need_bytes) })}
        </li>
        {plan.flattens && <li>{t("volumes.moveFlattens")}</li>}
      </ul>
      {plan.problems.length > 0 && (
        <div
          role="alert"
          className="rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm"
        >
          <p className="font-medium">{t("volumes.moveProblems")}</p>
          <ul className="list-disc pl-5">
            {plan.problems.map((p) => (
              <li key={p.code}>{p.message}</li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
