// 노드 상세의 "로그" 탭(계획 138-1, 늦게 읽는 조각): 노드의 journald를 정해 둔 출처로만 읽는다(`GET /nodes/{key}/logs`). 위 줄에
// 출처·수준·시간·찾기·따라 보기·새로 읽기, 본문은 고정폭 줄 목록(시간 · 수준 글자 · 유닛 · 글 — 누르면 글 전체·복사), 맨 아래
// "더 앞 보기". 따라 보기는 2초마다 가장 새 줄의 커서 뒤를 묻는다(문서가 숨으면 쉰다). 비밀 같은 값은 서버가 가려 보낸다.
import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { RefreshCw } from "lucide-react";
import { ToggleGroup } from "radix-ui";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { CopyButton } from "@/components/CopyButton";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { errorMessage } from "@/i18n/errors";
import { formatStamp } from "@/lib/format";

type Line = components["schemas"]["NodeLogLine"];
type Logs = components["schemas"]["NodeLogs"];
type Source = components["schemas"]["NodeLogSource"];
type Level = components["schemas"]["LogLevel"];

export const SOURCES: readonly Source[] = [
  "orbivisord",
  "kernel",
  "network",
  "storage",
  "ceph",
  "system",
];
const LEVELS: readonly Level[] = ["error", "warning", "info", "debug"];
const RANGE_MINUTES = { "15m": 15, "1h": 60, "6h": 360, "24h": 1440 } as const;
type RangeId = keyof typeof RANGE_MINUTES;
const RANGE_IDS = Object.keys(RANGE_MINUTES) as RangeId[];

/** 따라 보기 주기 */
export const FOLLOW_MS = 2000;
/** 본 줄이 아직 없을 때 따라 보기가 처음 읽기를 다시 하는 주기(처음 읽기는 감사에 적힌다 — 2초마다 적지 않게) */
export const EMPTY_FOLLOW_MS = 30_000;
/** 원인 찾기에서 온 시각(`?until=`) 뒤로 더 읽는 폭 */
const AROUND_AFTER_MS = 60_000;

/** 수준 글자의 색(색만으로 알리지 않는다 — 글자가 함께) */
const TONE: Record<Level, string> = {
  error: "bg-destructive/15 text-destructive",
  warning: "bg-amber-500/15 text-amber-700 dark:text-amber-400",
  info: "bg-muted text-muted-foreground",
  debug: "bg-muted text-muted-foreground",
};

/** 처음 읽기(조건마다 한 번) 뒤에 더한 줄: 따라 보기로 받은 새 줄과 더 앞 보기로 받은 옛 줄 */
interface Extra {
  /** 어느 처음 읽기에 붙는지(`dataUpdatedAt`) — 다시 읽으면 버린다 */
  base: number;
  newer: Line[];
  older: Line[];
  /** 따라 보기의 커서(가장 새로 본 줄) */
  newest?: string;
  /** 더 앞 보기의 커서와 더 있는지(한 번 눌렀으면) */
  olderCursor?: string;
  olderMore?: boolean;
}

const toggleItem =
  "rounded-sm px-2 py-1 text-xs whitespace-nowrap text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring data-[state=on]:bg-muted data-[state=on]:font-medium data-[state=on]:text-foreground";

export function NodeLogsTab({ node }: { node: Node }) {
  const { t } = useTranslation();
  const api = useApi();
  const searchId = useId();
  // 원인 찾기 시간표의 로그 줄은 `?tab=logs&source=&until=`로 연다 — 그 출처의 그 시각 무렵을 먼저 보인다.
  const [params, setParams] = useSearchParams();
  const linked = params.get("source");
  const [source, setSource] = useState<Source>(SOURCES.find((s) => s === linked) ?? "orbivisord");
  const linkedAt = Number(params.get("until"));
  const [around, setAround] = useState<number | null>(
    Number.isSafeInteger(linkedAt) && linkedAt > 0 ? linkedAt : null,
  );
  const [level, setLevel] = useState<Level>("warning");
  const [range, setRange] = useState<RangeId>("1h");
  const [draft, setDraft] = useState("");
  const [search, setSearch] = useState("");
  const [follow, setFollow] = useState(false);
  const [extra, setExtra] = useState<Extra | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState<string | null>(null);

  const sources = useQuery({
    queryKey: ["node-log-sources", node.name],
    queryFn: () =>
      call(api.GET("/nodes/{key}/logs/sources", { params: { path: { key: node.name } } })),
    retry: false,
    staleTime: 60_000,
  });
  const available = new Map(sources.data?.sources.map((s) => [s.id, s.available]));

  const ask = useCallback(
    (more: { since?: string; until?: string; before_cursor?: string; after_cursor?: string }) =>
      call(
        api.GET("/nodes/{key}/logs", {
          params: {
            path: { key: node.name },
            query: { source, level, ...(search ? { search } : {}), ...more },
          },
        }),
      ) as Promise<Logs>,
    [api, node.name, source, level, search],
  );

  // 처음 읽기: 조건마다(새로 읽기는 다시 묻기). 감사에 적히는 읽기라 저절로 다시 묻지 않는다.
  const first = useQuery({
    queryKey: ["node-logs", node.name, source, level, range, search, around],
    queryFn: async () => {
      const span = RANGE_MINUTES[range] * 60_000;
      if (around !== null) {
        const since = around - span;
        const until = String(around + AROUND_AFTER_MS);
        return { logs: await ask({ since: String(since), until }), since };
      }
      const since = Date.now() - span;
      return { logs: await ask({ since: String(since) }), since };
    },
    retry: false,
    staleTime: Infinity,
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
  const base = first.data;
  const ext = extra && extra.base === first.dataUpdatedAt ? extra : null;
  const lines = base ? [...(ext?.newer ?? []), ...base.logs.lines, ...(ext?.older ?? [])] : [];
  const olderCursor = ext?.olderCursor ?? base?.logs.cursor;
  const olderMore = ext?.olderMore ?? base?.logs.more ?? false;
  const newest = ext?.newest ?? base?.logs.lines[0]?.cursor;
  const shownError = error ?? first.error;

  // 따라 보기: 2초마다 가장 새 줄 뒤를 묻는다(앞 물음이 끝나지 않았거나 문서가 숨었으면 건너뛴다). 아직 본 줄이 없으면
  // 30초마다 처음 읽기를 다시 한다.
  const latest = useRef({ newest, base: first.dataUpdatedAt, refetch: first.refetch });
  useEffect(() => {
    latest.current = { newest, base: first.dataUpdatedAt, refetch: first.refetch };
  });
  useEffect(() => {
    if (!follow) {
      return;
    }
    let live = true;
    let inFlight = false;
    let lastFirst = Date.now();
    const tick = async () => {
      const now = latest.current;
      if (inFlight || document.hidden) {
        return;
      }
      inFlight = true;
      try {
        if (!now.newest) {
          if (Date.now() - lastFirst >= EMPTY_FOLLOW_MS) {
            lastFirst = Date.now();
            await now.refetch();
          }
          return;
        }
        const r = await ask({ after_cursor: now.newest });
        if (!live) {
          return;
        }
        setExtra((cur) => {
          const kept =
            cur && cur.base === now.base ? cur : { base: now.base, newer: [], older: [] };
          return { ...kept, newer: [...r.lines, ...kept.newer], newest: r.cursor ?? now.newest };
        });
      } catch (e: unknown) {
        if (live) {
          setError(e);
          setFollow(false);
        }
      } finally {
        inFlight = false;
      }
    };
    const id = setInterval(() => void tick(), FOLLOW_MS);
    return () => {
      live = false;
      clearInterval(id);
    };
  }, [follow, ask]);

  async function showOlder() {
    if (!base || !olderCursor) {
      return;
    }
    const at = first.dataUpdatedAt;
    setBusy(true);
    setError(null);
    try {
      const r = await ask({ before_cursor: olderCursor, since: String(base.since) });
      setExtra((cur) => {
        const kept = cur && cur.base === at ? cur : { base: at, newer: [], older: [] };
        return {
          ...kept,
          older: [...kept.older, ...r.lines],
          olderCursor: r.cursor ?? olderCursor,
          olderMore: r.more ?? false,
        };
      });
    } catch (e: unknown) {
      setError(e);
    } finally {
      setBusy(false);
    }
  }

  /** 조건 바꾸기(앞 오류는 지운다) */
  function pick(change: () => void) {
    setError(null);
    change();
  }

  /** 원인 찾기에서 온 시각을 놓고 지금 로그로 */
  function toNow() {
    setAround(null);
    setParams(
      (p) => {
        p.delete("until");
        p.delete("source");
        return p;
      },
      { replace: true },
    );
  }

  function refresh() {
    setError(null);
    void first.refetch();
  }

  return (
    <section aria-labelledby="node-logs" className="flex flex-col gap-3">
      <h2 id="node-logs" className="sr-only">
        {t("nodeLogsUi.title")}
      </h2>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <ToggleGroup.Root
          type="single"
          value={source}
          onValueChange={(v) => v && pick(() => setSource(v as Source))}
          aria-label={t("nodeLogsUi.source")}
          className="inline-flex flex-wrap rounded-md border p-0.5"
        >
          {SOURCES.map((s) => {
            const missing = available.get(s) === false;
            return (
              <ToggleGroup.Item
                key={s}
                value={s}
                title={
                  missing
                    ? `${t(`nodeLogsUi.sourceHint.${s}`)} — ${t("nodeLogsUi.notHere")}`
                    : t(`nodeLogsUi.sourceHint.${s}`)
                }
                className={cn(toggleItem, missing && "opacity-60")}
              >
                {t(`nodeLogsUi.sources.${s}`)}
              </ToggleGroup.Item>
            );
          })}
        </ToggleGroup.Root>
        <ToggleGroup.Root
          type="single"
          value={level}
          onValueChange={(v) => v && pick(() => setLevel(v as Level))}
          aria-label={t("nodeLogsUi.level")}
          className="inline-flex rounded-md border p-0.5"
        >
          {LEVELS.map((l) => (
            <ToggleGroup.Item key={l} value={l} className={toggleItem}>
              {t(`nodeLogsUi.levels.${l}`)}
            </ToggleGroup.Item>
          ))}
        </ToggleGroup.Root>
        <ToggleGroup.Root
          type="single"
          value={range}
          onValueChange={(v) => v && pick(() => setRange(v as RangeId))}
          aria-label={t("nodeLogsUi.range")}
          className="inline-flex rounded-md border p-0.5"
        >
          {RANGE_IDS.map((r) => (
            <ToggleGroup.Item key={r} value={r} className={toggleItem}>
              {t(`nodeLogsUi.ranges.${r}`)}
            </ToggleGroup.Item>
          ))}
        </ToggleGroup.Root>
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <form
          role="search"
          className="flex items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            pick(() => setSearch(draft.trim()));
          }}
        >
          <label htmlFor={searchId} className="sr-only">
            {t("nodeLogsUi.search")}
          </label>
          <Input
            id={searchId}
            type="search"
            value={draft}
            maxLength={200}
            placeholder={t("nodeLogsUi.search")}
            title={t("nodeLogsUi.searchHint")}
            onChange={(e) => {
              setDraft(e.target.value);
              // 칸을 비우면 바로 거르기를 푼다.
              if (e.target.value === "") setSearch("");
            }}
            className="w-56"
          />
        </form>
        <label className="flex items-center gap-2 text-sm whitespace-nowrap">
          <Switch
            checked={follow}
            onCheckedChange={(on) => {
              // 따라 보기는 지금 로그 뒤를 잇는다.
              if (on && around !== null) toNow();
              setFollow(on);
            }}
          />
          {t("nodeLogsUi.follow")}
        </label>
        <Button variant="outline" size="sm" disabled={busy || first.isFetching} onClick={refresh}>
          <RefreshCw />
          {t("nodeLogsUi.refresh")}
        </Button>
        <p className="text-xs text-muted-foreground">{t("nodeLogsUi.masked")}</p>
      </div>
      {around !== null && (
        <p className="flex flex-wrap items-center gap-2 text-sm">
          {t("nodeLogsUi.around", { at: formatStamp(new Date(around)) })}
          <Button variant="link" size="sm" className="h-auto p-0" onClick={toNow}>
            {t("nodeLogsUi.toNow")}
          </Button>
        </p>
      )}
      {shownError !== null && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, shownError)}
        </p>
      )}
      {base && lines.length === 0 && (
        <p className="py-6 text-center text-sm text-muted-foreground">{t("nodeLogsUi.empty")}</p>
      )}
      {lines.length > 0 && (
        <ol aria-label={t("nodeLogsUi.lines")} className="rounded-md border font-mono text-xs">
          {lines.map((line) => (
            <LogLine
              key={line.cursor}
              line={line}
              open={open === line.cursor}
              onToggle={() => setOpen((c) => (c === line.cursor ? null : line.cursor))}
            />
          ))}
        </ol>
      )}
      {olderMore && olderCursor && (
        <Button
          variant="outline"
          size="sm"
          className="self-start"
          disabled={busy}
          onClick={() => void showOlder()}
        >
          {t("nodeLogsUi.older")}
        </Button>
      )}
    </section>
  );
}

function LogLine({ line, open, onToggle }: { line: Line; open: boolean; onToggle(): void }) {
  const { t } = useTranslation();
  return (
    <li data-level={line.level} className="border-b last:border-b-0">
      <button
        type="button"
        aria-expanded={open}
        onClick={onToggle}
        className="flex w-full items-baseline gap-2 px-2 py-1 text-left hover:bg-muted/50 focus-visible:bg-muted focus-visible:outline-none"
      >
        <span className="shrink-0 text-muted-foreground tabular-nums">
          {formatStamp(new Date(line.at))}
        </span>
        <span
          className={cn(
            "w-14 shrink-0 rounded px-1 text-center font-sans whitespace-nowrap",
            TONE[line.level],
          )}
        >
          {t(`nodeLogsUi.badge.${line.level}`)}
        </span>
        <span className="max-w-48 shrink-0 truncate text-muted-foreground">{line.unit}</span>
        <span className={cn("min-w-0", open ? "break-all whitespace-pre-wrap" : "truncate")}>
          {line.message}
        </span>
      </button>
      {open && (
        <div className="flex items-center gap-2 px-2 pb-2 font-sans">
          <CopyButton text={line.message} label={t("nodeLogsUi.copy")} />
          {line.pid !== undefined && (
            <span className="text-xs text-muted-foreground">PID {line.pid}</span>
          )}
          {line.truncated && (
            <span className="text-xs text-muted-foreground">{t("nodeLogsUi.truncated")}</span>
          )}
        </div>
      )}
    </li>
  );
}
