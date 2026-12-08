// 대시보드 GPU 카드(계획 94-8b, 설계 §10.5): 클러스터 GPU 평균 사용률(최신 5초 표본)·풀마다 프로필 쓰임 막대·GPU 경보 수.
// GPU를 알린 노드가 있는 클러스터의 배치에만 들고(`withGpu`), 그릴 때만 이 조각과 `GET /gpus`·`GET /gpu-pools`를 받는다. 경보는
// 경보 위젯과 같은 질의(`useAlerts`)를 나눠 쓴다.
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useAlerts } from "@/alerts/alerts";
import { UsageMeter } from "@/components/UsageMeter";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { useGpuPools, useGpuRows } from "@/gpu/use/api";
import { profilesOf } from "@/gpu/use/model";
import { errorMessage } from "@/i18n/errors";

/** GPU 경보 조건(`gpu_xid`·`gpu_ecc_uncorrectable`·`gpu_temperature`·`gpu_missing`·`gpu_pool_exhausted`) */
const isGpuAlert = (condition: string) => condition.startsWith("gpu_");

export function GpuWidget() {
  const { t } = useTranslation();
  const rows = useGpuRows(true);
  const pools = useGpuPools(true);
  const alerts = useAlerts();
  const title = t("home.widget.gpu");
  if (!rows.data || !pools.data) {
    const error = rows.error ?? pools.error;
    return (
      <WidgetCard title={title}>
        <p className="text-sm text-muted-foreground">
          {error ? errorMessage(t, error) : t("common.loading")}
        </p>
      </WidgetCard>
    );
  }
  const devices = rows.data.filter((r) => !r.device.vf_of);
  const utils = rows.data.flatMap((r) => (r.sample?.util === undefined ? [] : [r.sample.util]));
  const avg = utils.length ? Math.round(utils.reduce((a, b) => a + b, 0) / utils.length) : null;
  const vms = new Set(rows.data.flatMap((r) => (r.uses ?? []).map((u) => u.vm))).size;
  const firing = (alerts.data?.alerts ?? []).filter((a) => isGpuAlert(a.condition)).length;
  return (
    <WidgetCard
      title={title}
      action={
        <Link to="/gpu" className="text-sm underline-offset-4 hover:underline">
          {t("gpuUse.widget.open")}
        </Link>
      }
    >
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <span data-gpu-util className="text-[22px] leading-7 font-[650] tabular-nums">
          {avg === null ? "—" : `${avg} %`}
        </span>
        <span className="text-sm text-muted-foreground">
          {t("gpuUse.widget.summary", { count: devices.length, vms })}
        </span>
      </div>
      <p className="sr-only">{t("gpuUse.widget.util")}</p>
      {pools.data.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("gpuUse.widget.noPools")}</p>
      ) : (
        <ul className="flex flex-col gap-3">
          {pools.data.map((p) => {
            const caps = profilesOf(p).filter((c) => c.total !== undefined);
            return (
              <li key={p.id}>
                {caps.length === 0 ? (
                  <p className="text-sm">
                    <span className="font-medium">{p.name}</span>{" "}
                    <span className="text-muted-foreground">{t("gpuUse.widget.noRoom")}</span>
                  </p>
                ) : (
                  <UsageMeter
                    label={p.name}
                    size="sm"
                    rows={caps.map((c) => ({
                      name: c.profile || t(`gpuUse.mode.${p.spec.mode}`),
                      value: c.used ?? 0,
                      total: c.total ?? 0,
                      text: t("gpuUse.widget.used", { used: c.used ?? 0, total: c.total ?? 0 }),
                    }))}
                  />
                )}
              </li>
            );
          })}
        </ul>
      )}
      <p className={firing > 0 ? "text-sm text-warning-fg" : "text-sm text-muted-foreground"}>
        {firing > 0 ? t("gpuUse.widget.alerts", { count: firing }) : t("gpuUse.widget.noAlerts")}
      </p>
    </WidgetCard>
  );
}
