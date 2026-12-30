// 원인 찾기(계획 138-3, 늦게 읽는 조각): `GET /diagnose?kind=&id=`의 점검 순서(왼쪽)와 사건 시각 앞뒤 15분 시간표(오른쪽, 위가 이른
// 것)를 한 화면에. 휴대폰은 위아래. 첫 문제를 펼쳐 두고, 전부 정상이면 "자동 점검에서 문제를 찾지 못했습니다"를 보인다. 규칙과
// 읽기는 모두 서버다(이 화면은 보이기만 한다).
import { useQuery } from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { formatStamp } from "@/lib/format";
import { AiSummary } from "@/diagnose/AiSummary";
import type { DiagnoseKind } from "@/diagnose/link";
import { useTaskHref } from "@/tasks/taskLink";

type Check = components["schemas"]["DiagnoseCheck"];
type Entry = components["schemas"]["TimelineEntry"];
type Target = components["schemas"]["DiagnoseTarget"];
type CheckState = components["schemas"]["DiagnoseCheckState"];
type Source = components["schemas"]["TimelineSource"];

const KINDS: readonly DiagnoseKind[] = ["vm", "node", "task", "alert"];

const STATE_TONE: Record<CheckState, StatusTone> = {
  problem: "danger",
  ok: "success",
  unknown: "warning",
  skipped: "neutral",
};

/** 시간표 고르기: 감사와 설정 기록은 "변경" 하나 */
const FILTERS = ["all", "alert", "task", "change", "node", "log"] as const;
type Filter = (typeof FILTERS)[number];
const FILTER_OF: Record<Source, Filter> = {
  alert: "alert",
  task: "task",
  audit: "change",
  config: "change",
  node_state: "node",
  log: "log",
};

const LEVEL_TONE: Record<Entry["level"], StatusTone> = {
  error: "danger",
  warning: "warning",
  info: "neutral",
};

/** 문구 값: 빈 자리는 "?"(서버가 값을 덜 보냈을 때). 자원 코드(`pool_used` …)는 경보 규칙의 자원 이름으로 보인다. */
function useFill() {
  const { t } = useTranslation();
  return (key: string, params?: Record<string, string>) => {
    const resource = params?.resource;
    const named = resource
      ? { resource: t(`alerts.rules.resources.${resource}`, { defaultValue: resource }) }
      : {};
    return t(key, { ...params, ...named, interpolation: { escapeValue: false } }).replace(
      /\{\{\w+\}\}/g,
      "?",
    );
  };
}

function CheckRow({ check, index, open }: { check: Check; index: number; open: boolean }) {
  const { t } = useTranslation();
  const fill = useFill();
  const [expanded, setExpanded] = useState(open);
  const detail = fill(`diagnoseUi.detail.${check.detail_code}`, check.params);
  return (
    <li className="py-2">
      <details
        open={expanded}
        onToggle={(e) => setExpanded((e.target as HTMLDetailsElement).open)}
        className="text-sm"
      >
        <summary className="flex cursor-pointer flex-wrap items-center gap-x-2 gap-y-1">
          <span className="w-5 text-right text-muted-foreground tabular-nums">{index + 1}</span>
          <StatusChip tone={STATE_TONE[check.state]}>
            {t(`diagnoseUi.state.${check.state}`)}
          </StatusChip>
          <span className="font-medium break-keep">
            {t(`diagnoseUi.check.${check.title_code}`)}
          </span>
        </summary>
        <div className="mt-1 ml-7 flex flex-col gap-1">
          <p className="break-keep">{detail}</p>
          {check.text && (
            <p className="font-mono text-xs break-words whitespace-pre-wrap text-muted-foreground">
              {check.text}
            </p>
          )}
          {check.href && (
            <Link to={check.href} className="text-xs underline-offset-4 hover:underline">
              {t("diagnoseUi.view")}
            </Link>
          )}
        </div>
      </details>
    </li>
  );
}

function Timeline({ entries }: { entries: Entry[] }) {
  const { t } = useTranslation();
  const fill = useFill();
  const [filter, setFilter] = useState<Filter>("all");
  const shown = entries.filter((e) => filter === "all" || FILTER_OF[e.source] === filter);
  return (
    <div className="flex flex-col gap-2">
      <ToggleGroup
        type="single"
        variant="outline"
        size="sm"
        spacing={0}
        value={filter}
        aria-label={t("diagnoseUi.filter.label")}
        onValueChange={(v) => v && setFilter(v as Filter)}
        className="flex-wrap"
      >
        {FILTERS.map((f) => (
          <ToggleGroupItem key={f} value={f} className="px-2.5 text-xs whitespace-nowrap">
            {t(`diagnoseUi.filter.${f}`)}
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
      {shown.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("diagnoseUi.timelineEmpty")}</p>
      ) : (
        <ol aria-label={t("diagnoseUi.timeline")} className="flex flex-col divide-y text-sm">
          {shown.map((e, i) => {
            const title = fill(`diagnoseUi.entry.${e.title_code}`, e.params);
            return (
              <li
                key={`${e.at}-${i}`}
                className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 py-1.5"
              >
                <span className="text-xs text-muted-foreground tabular-nums">
                  {formatStamp(new Date(e.at))}
                </span>
                <StatusChip tone={LEVEL_TONE[e.level]}>
                  {t(`diagnoseUi.filter.${FILTER_OF[e.source]}`)}
                </StatusChip>
                {e.href ? (
                  <Link to={e.href} className="break-keep underline-offset-4 hover:underline">
                    {title}
                  </Link>
                ) : (
                  <span className="break-keep">{title}</span>
                )}
                {e.params?.op && (
                  <code className="text-xs text-muted-foreground">{e.params.op}</code>
                )}
                {e.text && (
                  <p className="basis-full font-mono text-xs break-words text-muted-foreground">
                    {e.text}
                  </p>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </div>
  );
}

/** `/diagnose?kind=vm|node|task|alert&id=…[&at=…]` */
export function DiagnosePage() {
  const { t, i18n } = useTranslation();
  const api = useApi();
  const [params] = useSearchParams();
  const kindParam = params.get("kind");
  const kind = KINDS.find((k) => k === kindParam);
  const id = params.get("id") ?? "";
  const at = params.get("at") ?? undefined;
  const ready = !!kind && id !== "";
  const query = useQuery({
    queryKey: ["diagnose", kind, id, at],
    queryFn: () => call(api.GET("/diagnose", { params: { query: { kind: kind!, id, at } } })),
    enabled: ready,
    retry: false,
    staleTime: Infinity,
    refetchOnWindowFocus: false,
  });
  const data = query.data;
  const firstProblem = data?.checks.findIndex((c) => c.state === "problem") ?? -1;
  const taskHref = useTaskHref();
  const targetHref = (target: Target) => {
    switch (target.kind) {
      case "vm":
        return `/vms/${encodeURIComponent(target.name)}`;
      case "node":
        return `/nodes/${encodeURIComponent(target.name)}`;
      case "task":
        return taskHref(target.id);
      case "alert":
        return "/alerts";
    }
  };
  const description = data && (
    <>
      {t(`diagnoseUi.kind.${data.target.kind}`)}{" "}
      <Link to={targetHref(data.target)} className="underline underline-offset-4">
        {data.target.name}
      </Link>
      {` · ${t(`diagnoseUi.symptom.${data.symptom}`)} · ${new Date(data.at).toLocaleString(i18n.language)}`}
    </>
  );
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="diagnose-title"
        title={t("diagnoseUi.title")}
        description={description}
        actions={
          ready && (
            <>
              {data && <AiSummary target={data.target} at={data.at} />}
              <Button
                variant="outline"
                size="sm"
                disabled={query.isFetching}
                onClick={() => void query.refetch()}
              >
                <RefreshCw />
                {t("diagnoseUi.refresh")}
              </Button>
            </>
          )
        }
      />
      {!ready ? (
        <p className="text-sm text-muted-foreground">{t("diagnoseUi.missing")}</p>
      ) : !data ? (
        <ListPending error={query.error} />
      ) : (
        <div className="grid gap-6 lg:grid-cols-2">
          <section aria-labelledby="diagnose-checks" className="flex flex-col gap-2">
            <h2 id="diagnose-checks" className="text-base font-semibold">
              {t("diagnoseUi.checks")}
            </h2>
            {firstProblem < 0 && (
              <p className="rounded-md border bg-muted/40 p-3 text-sm break-keep">
                {t("diagnoseUi.allOk")}
              </p>
            )}
            <ol className="flex flex-col divide-y">
              {data.checks.map((c, i) => (
                <CheckRow key={c.id} check={c} index={i} open={i === firstProblem} />
              ))}
            </ol>
          </section>
          <section aria-labelledby="diagnose-timeline" className="flex flex-col gap-2">
            <h2 id="diagnose-timeline" className="text-base font-semibold">
              {t("diagnoseUi.timeline")}
            </h2>
            <Timeline entries={data.timeline} />
            {(data.notes ?? []).map((n) => (
              <p key={n} className="text-xs text-muted-foreground">
                {t(`diagnoseUi.notes.${n}`, { defaultValue: n })}
              </p>
            ))}
          </section>
        </div>
      )}
    </div>
  );
}
