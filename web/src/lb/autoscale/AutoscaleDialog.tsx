import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { FormDialog } from "@/components/FormDialog";
import {
  type AutoscaleForm,
  autoscaleForm,
  checkAutoscale,
  sourceChoices,
} from "@/lb/autoscale/autoscale";
import { AutoscaleFields } from "@/lb/autoscale/AutoscaleFields";
import { type LoadBalancer, refreshLbs } from "@/lb/lb";

/** 자동 확장 설정(계획 156): 복제할 VM·최대 수, 바쁠 때 늘리기, 한가할 때 줄이기 */
export function AutoscaleDialog({
  lb,
  returnFocus,
  onClose,
}: {
  lb: LoadBalancer;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const id = useId();
  const choices = sourceChoices(lb);
  const old = lb.spec.autoscale;
  const locked = (lb.status.autoscale?.clones ?? []).length > 0;
  const [form, setForm] = useState(() =>
    autoscaleForm(old, choices.length === 1 ? choices[0]?.[0] : undefined),
  );
  const [tried, setTried] = useState(false);
  const { errors, value } = checkAutoscale(form);
  const set = (change: Partial<AutoscaleForm>) => setForm((f) => ({ ...f, ...change }));

  async function submit() {
    setTried(true);
    if (Object.keys(errors).length > 0) {
      return false;
    }
    await call(
      api.PATCH("/load-balancers/{key}", {
        params: { path: { key: lb.id } },
        body: { autoscale: value },
      }),
    );
    await refreshLbs(queryClient);
    toast.success(t("lbAutoscale.saved", { name: lb.name }));
  }

  return (
    <FormDialog
      title={t("lbAutoscale.dialogTitle", { name: lb.name })}
      description={t("lbAutoscale.intro")}
      submitLabel={t("lbAutoscale.save")}
      submitDisabled={choices.length === 0 && !old}
      size="lg"
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <AutoscaleFields
        id={id}
        form={form}
        set={set}
        errors={tried ? errors : {}}
        choices={choices}
        locked={locked}
        pausable={old !== undefined}
      />
    </FormDialog>
  );
}
