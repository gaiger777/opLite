// 사용량 계량(계획 87) 화면의 질의: `/usage/{vms, vms/{key}, folders, volumes}`와 내보내기 주소. 서버는 모든 노드가 기능
// `metering`을 알 때만 답한다 — 옛 서버(끝점 없음)·섞인 판은 404(`metering_unavailable`), 장부를 읽을 수 없으면 503.
import { keepPreviousData, useQuery } from "@tanstack/react-query";

import { ApiError, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type UsageAmounts = Schemas["UsageAmounts"];
export type UsageVmList = Schemas["UsageVmList"];
export type UsageVmRow = Schemas["UsageVmRow"];
export type UsageVmDetail = Schemas["UsageVmDetail"];
export type UsageSegment = Schemas["UsageSegment"];
export type UsageDisk = Schemas["UsageDisk"];
export type UsageBar = Schemas["UsageBar"];
export type UsageFolderList = Schemas["UsageFolderList"];
export type UsageFolderRow = Schemas["UsageFolderRow"];
export type UsageVolumeList = Schemas["UsageVolumeList"];
export type UsageVolumeRow = Schemas["UsageVolumeRow"];
export type UsagePeriodHead = Schemas["UsagePeriod"];
export type Step = Schemas["Step"];

/** 서버가 계량하기 시작할 때 모든 노드가 적는 기능(서버 `node::METERING`) */
export const METERING_FEATURE = "metering";

/** 롤링 기간(지금 끝) — 지표 차트의 범위(`hour`…`year`)와 같은 차례 */
export const ROLLING = ["1h", "1d", "1w", "1mo", "1y"] as const;
/** 달력 기간(요청 시간대로 자름) */
export const CALENDAR = [
  "today",
  "yesterday",
  "this_week",
  "prev_week",
  "this_month",
  "prev_month",
  "this_year",
  "prev_year",
] as const;
export type FixedPeriod = (typeof ROLLING)[number] | (typeof CALENDAR)[number];
export type PeriodId = FixedPeriod | "custom";

/** 고른 기간: 고정 이름이거나 사용자 지정 `[from, until)`(유닉스 ms) */
export type Period = { id: FixedPeriod } | { id: "custom"; from: number; until: number };

export const DEFAULT_PERIOD: Period = { id: "this_month" };

/** 주소 쿼리(`period`·`from`·`until`)의 기간. 모르는 값·빈 사용자 지정은 기본(이번 달) */
export function periodOf(params: URLSearchParams): Period {
  const id = params.get("period");
  if (id === "custom") {
    const from = Number(params.get("from"));
    const until = Number(params.get("until"));
    if (Number.isFinite(from) && Number.isFinite(until) && from > 0 && until > from) {
      return { id, from, until };
    }
    return DEFAULT_PERIOD;
  }
  return ([...ROLLING, ...CALENDAR] as string[]).includes(id ?? "")
    ? { id: id as FixedPeriod }
    : DEFAULT_PERIOD;
}

/** 기간을 주소 쿼리에 쓴다(기본은 지운다) */
export function writePeriod(params: URLSearchParams, period: Period) {
  params.delete("from");
  params.delete("until");
  if (period.id === DEFAULT_PERIOD.id) {
    params.delete("period");
    return;
  }
  params.set("period", period.id);
  if (period.id === "custom") {
    params.set("from", String(period.from));
    params.set("until", String(period.until));
  }
}

/** 지표 차트의 범위(`?range=`) — VM 모니터 탭의 사용량 보기가 지표와 나눠 쓴다(설계 §10.4) */
export type MetricRange = "hour" | "day" | "week" | "month" | "year";

const ROLLING_OF: Record<MetricRange, (typeof ROLLING)[number]> = {
  hour: "1h",
  day: "1d",
  week: "1w",
  month: "1mo",
  year: "1y",
};

/** 지표 범위 → 같은 길이의 롤링 기간 */
export function periodOfRange(range: MetricRange): Period {
  return { id: ROLLING_OF[range] };
}

/** 기간을 덮는 가장 짧은 지표 범위(사용량 표의 줄 → VM 모니터 › 사용량으로 갈 때) */
export function rangeFor(period: Period): MetricRange {
  const span =
    period.id === "custom"
      ? period.until - period.from
      : ({
          "1h": 1,
          "1d": 24,
          today: 24,
          yesterday: 24,
          "1w": 168,
          this_week: 168,
          prev_week: 168,
          "1mo": 720,
          this_month: 744,
          prev_month: 744,
          "1y": 8760,
          this_year: 8784,
          prev_year: 8784,
        }[period.id] ?? 720) * 3_600_000;
  const hours = span / 3_600_000;
  return hours <= 1
    ? "hour"
    : hours <= 24
      ? "day"
      : hours <= 168
        ? "week"
        : hours <= 744
          ? "month"
          : "year";
}

/** 이 브라우저의 IANA 시간대(달력 경계를 서버가 이 시간대로 자른다 — 설계 §5.7) */
export function browserZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/** 질의의 기간 칸: `period`(+ 사용자 지정이면 `from`·`until`)와 `tz` */
export function periodQuery(period: Period, tz: string = browserZone()): Record<string, string> {
  return period.id === "custom"
    ? { period: "custom", from: String(period.from), until: String(period.until), tz }
    : { period: period.id, tz };
}

/** VM별·내보내기의 거름 */
export interface VmFilter {
  q?: string;
  folder?: string;
  deleted?: boolean;
  templates?: boolean;
}

function filterQuery(filter: VmFilter): Record<string, string> {
  const include = [filter.deleted && "deleted", filter.templates && "templates"].filter(Boolean);
  return {
    ...(filter.q && { q: filter.q }),
    ...(filter.folder && { folder: filter.folder }),
    ...(include.length > 0 && { include: include.join(",") }),
  };
}

/** VM별 표가 한 번에 받는 줄 수(서버 한도) — 더 있으면 내보내기로 모두 */
export const PAGE_ROWS = 1000;

/** 내보내기 주소(화면 질의 그대로 — `/usage/export?kind=…&format=csv|json`). 세션 쿠키로 받는다. */
export function exportHref(
  kind: "vms" | "vm" | "folders" | "volumes",
  format: "csv" | "json",
  query: Record<string, string>,
): string {
  const params = new URLSearchParams({ kind, format, ...query });
  return `/api/v1/usage/export?${params.toString()}`;
}

/**
 * 계량이 없는 서버인지: 섞인 판(404 `metering_unavailable`)이거나 끝점이 없는 옛 서버(404 "no API at …"). 장부에 없는
 * VM(404 `not_found` "vm … not found" — 막 만든 VM 등)은 아니다.
 */
export function isUnavailable(error: unknown): boolean {
  return (
    error instanceof ApiError &&
    error.status === 404 &&
    (error.code !== "not_found" || error.message.startsWith("no API at "))
  );
}

/** 이 기간에 장부에 없는(또는 볼 수 없는) VM — 404 `not_found` */
export function isMissing(error: unknown): boolean {
  return error instanceof ApiError && error.status === 404 && !isUnavailable(error);
}

/** 404는 다시 묻지 않는다(옛 서버·장부에 없는 VM) */
function retry(count: number, error: unknown) {
  return !(error instanceof ApiError && error.status === 404) && count < 2;
}

export function vmsQuery(period: Period, filter: VmFilter, tz = browserZone()) {
  return { ...periodQuery(period, tz), ...filterQuery(filter) };
}

export function useUsageVms(period: Period, filter: VmFilter, enabled = true) {
  const api = useApi();
  const query = vmsQuery(period, filter);
  return useQuery({
    queryKey: ["usage", "vms", query],
    queryFn: () =>
      call(
        api.GET("/usage/vms", {
          params: { query: { ...query, per_page: PAGE_ROWS, sort: "name" } },
        }),
      ),
    placeholderData: keepPreviousData,
    retry,
    enabled,
  });
}

export function useUsageFolders(period: Period, enabled = true) {
  const api = useApi();
  const query = periodQuery(period);
  return useQuery({
    queryKey: ["usage", "folders", query],
    queryFn: () => call(api.GET("/usage/folders", { params: { query } })),
    placeholderData: keepPreviousData,
    retry,
    enabled,
  });
}

export function useUsageVolumes(period: Period, enabled = true) {
  const api = useApi();
  const query = periodQuery(period);
  return useQuery({
    queryKey: ["usage", "volumes", query],
    queryFn: () =>
      call(api.GET("/usage/volumes", { params: { query: { ...query, attached: false } } })),
    placeholderData: keepPreviousData,
    retry,
    enabled,
  });
}

/** VM 하나(지운 VM도 id로). `step`이 없으면 서버가 기간에 맞춰 고른다. */
export function useUsageVm(key: string, period: Period, step?: Step, enabled = true) {
  const api = useApi();
  const query = { ...periodQuery(period), ...(step && { step }) };
  return useQuery({
    queryKey: ["usage", "vm", key, query],
    queryFn: () => call(api.GET("/usage/vms/{key}", { params: { path: { key }, query } })),
    placeholderData: keepPreviousData,
    retry,
    enabled,
  });
}
