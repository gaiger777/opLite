import { History, RefreshCw, RotateCcw } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable, useIsPhone } from "@/components/data-table/DataTable";
import { LogFilters } from "@/components/data-table/LogFilters";
import { type TableState, useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { folderPath, folderTree } from "@/folders/folders";
import {
  actorName,
  canRestoreAnything,
  HISTORY_KINDS,
  type HistoryEntry,
  type HistoryFilter,
  PERIODS,
  type Period,
  SOURCES,
  useHistoryDetail,
  useTimeline,
} from "@/history/api";
import { ChangeDrawer } from "@/history/ChangeDrawer";
import { ChangeTable } from "@/history/ChangeTable";
import { changeSummary, kindName } from "@/history/describe";
import { OP_TONE, SourceChip, useEntryName } from "@/history/EntryLine";
import { PointInTimeDialog } from "@/history/PointInTimeDialog";
import { errorMessage } from "@/i18n/errors";

const PERIOD_KEYS = [...(Object.keys(PERIODS) as Period[]), "all"] as const;
/** 기간을 고르지 않았을 때 */
const DEFAULT_PERIOD: Period = "7d";
/** 거르기 막대가 주소에 두는 키(`q`·`sort`는 표가 더한다) */
const FILTER_KEYS = ["kind", "source", "user", "folder", "period"] as const;
/** 한 줄(1줄 + 펼침)의 어림 높이와 표 밖(머리·거르기·더 보기) */
const HISTORY_FIT = { rowHeight: 40, chrome: 470 };

/** 주소의 거르기(`?kind=&key=&folder=&apply_set=&user=&source=&period=` — 선언 묶음 화면·경보가 링크로 연다) */
function filterOf(params: URLSearchParams): HistoryFilter {
  const period = params.get("period") as Period | null;
  return {
    kind: params.get("kind") ?? "",
    key: params.get("key") ?? "",
    user: params.get("user") ?? "",
    source: params.get("source") ?? "",
    folder: params.get("folder") ?? "",
    applySet: params.get("apply_set") ?? "",
    period: period && (PERIOD_KEYS as readonly string[]).includes(period) ? period : DEFAULT_PERIOD,
  };
}

const entryKey = (entry: HistoryEntry) => `${entry.kind}/${entry.id}/${entry.revision}`;

/** 대상 칸: 종류(작게)와 이름 — 누르면 그 줄의 서랍(전·후 표·되돌리기) */
function EntryTarget({ entry, onOpen }: { entry: HistoryEntry; onOpen(): void }) {
  const { t } = useTranslation();
  const name = useEntryName(entry);
  return (
    <button
      type="button"
      onClick={onOpen}
      className="max-w-full truncate rounded-sm text-left underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
    >
      <span className="text-muted-foreground">{kindName(entry.kind, t)}</span>{" "}
      <span className="font-medium">{name}</span>
    </button>
  );
}

/** 펼친 줄: 바뀐 칸 전부(사람 말), 사유, 바로 앞 바뀜과 견준 전·후 표 — 펼칠 때만 읽는다 */
function EntryDetails({ entry, onOpen }: { entry: HistoryEntry; onOpen(): void }) {
  const { t } = useTranslation();
  // 표는 펼침에만 있는 열도 줄 안에 숨겨 그린다 — 펼친 줄(`data-detail-row`) 안에 있을 때만 읽는다(줄마다 묻지 않게)
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const shown = box?.closest("[data-detail-row]") != null;
  const detail = useHistoryDetail(entry, "prev", shown);
  const diff = detail.data?.diff ?? [];
  if (!shown) {
    return <div ref={setBox} />;
  }
  return (
    <div ref={setBox} className="flex min-w-0 flex-col gap-2">
      {entry.reason && <p className="text-sm break-words">“{entry.reason}”</p>}
      {entry.restored_from !== undefined && (
        <p className="text-xs text-muted-foreground">
          {t("history.restoredFromN", { revision: entry.restored_from })}
        </p>
      )}
      {detail.data === undefined ? (
        <ListPending error={detail.error} />
      ) : diff.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("history.noDiff")}</p>
      ) : (
        <ChangeTable changes={diff} label={t("history.changesOf", { name: entry.name })} />
      )}
      <div>
        <Button variant="outline" size="sm" onClick={onOpen}>
          {t("history.openEntry")}
        </Button>
      </div>
    </div>
  );
}

/**
 * 기록 › 변경 기록(계획 73 §12·§13, 계획 85-3 — 틀 T5): 설정 리소스 spec 바뀜의 표(새것부터, 한 줄: 바뀜·대상·바뀐 칸·누가·
 * 출처·시각). 줄을 펼치면 전·후 표, 대상을 누르면 서랍(비교·되돌리기). 거르기는 다른 기록 화면과 같은 막대(`LogFilters` —
 * 찾기·종류·출처·사용자·폴더·기간, "적용" 없이 바로). 누구나 읽고 서버가 읽을 수 있는 리소스의 줄만 준다. "한 시점으로
 * 되돌리기…"는 선언 종류의 쓰기 권한이 어딘가에 있는 사용자에게만 보인다. 늦게 읽는 조각이다.
 */
export function HistoryPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const phone = useIsPhone();
  const [params, setParams] = useSearchParams();
  const filter = filterOf(params);
  const table = useTableState("history", FILTER_KEYS);
  // 종류를 바꾸면 그 종류의 리소스 하나(`key`)만 보던 것도 지운다
  const state: TableState = {
    ...table,
    set: (key, value) =>
      setParams(
        (p) => {
          if (value) {
            p.set(key, value);
          } else {
            p.delete(key);
          }
          if (key === "kind") {
            p.delete("key");
          }
          return p;
        },
        { replace: true },
      ),
  };
  const [opened, setOpened] = useState<HistoryEntry | null>(null);
  const [point, setPoint] = useState(false);
  const timeline = useTimeline(filter);
  const rows = useMemo(() => timeline.data?.pages.flatMap((p) => p.items) ?? [], [timeline.data]);
  const folders = useList("folder");
  // 찾기는 읽은 줄 안에서(이름·종류·누가·바뀐 칸·사유)
  const q = table.q.trim().toLowerCase();
  const shown = useMemo(
    () =>
      q === ""
        ? rows
        : rows.filter((entry) =>
            [
              entry.name,
              kindName(entry.kind, t),
              actorName(entry.actor),
              changeSummary(entry, t).join(" "),
              entry.reason ?? "",
            ]
              .join("\n")
              .toLowerCase()
              .includes(q),
          ),
    [rows, q, t],
  );
  // 마지막 쪽(읽은 줄의 끝)에 닿으면 다음 100줄을 읽는다 — 넘기기 단추가 그대로 이어진다
  const [pageEnd, setPageEnd] = useState<string | null>(null);
  const last = shown.at(-1);
  const lastKey = last ? entryKey(last) : null;
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = timeline;
  useEffect(() => {
    if (pageEnd !== null && pageEnd === lastKey && hasNextPage && !isFetchingNextPage) {
      void fetchNextPage();
    }
  }, [pageEnd, lastKey, hasNextPage, isFetchingNextPage, fetchNextPage]);
  // 사용자 칩의 값: 읽은 줄의 사용자(고른 값은 늘 남는다 — 목록에 없는 사용자는 칩에 쳐 넣는다). 사람이 아닌 바뀜(사용자
  // 없음)은 사용자로 거를 수 없다 — 서버는 사용자 이름이 같은 줄만 준다.
  const users = [
    ...new Set([
      ...rows.flatMap((e) => (e.actor.user ? [e.actor.user] : [])),
      ...(filter.user ? [filter.user] : []),
    ]),
  ].sort();
  // 폴더 칩의 값: 모든 트리의 폴더 경로(서버는 경로로 거른다 — 같은 경로의 모든 트리)
  const folderPaths = useMemo(() => {
    const paths = new Set<string>();
    for (const kind of ["vm", "network", "storage"] as const) {
      const tree = folderTree(folders.data, kind);
      for (const f of tree.folders) {
        paths.add(folderPath(tree, f.id));
      }
    }
    if (filter.folder) {
      paths.add(filter.folder);
    }
    return [...paths].sort();
  }, [folders.data, filter.folder]);

  const open = (entry: HistoryEntry) => () => setOpened(entry);
  const opCell = (entry: HistoryEntry) => (
    <StatusChip tone={OP_TONE[entry.op]}>{t(`history.ops.${entry.op}`)}</StatusChip>
  );
  const target: Column<HistoryEntry> = {
    id: "target",
    header: t("history.target"),
    className: "w-px max-w-72 whitespace-nowrap",
    cell: (entry) => <EntryTarget entry={entry} onOpen={open(entry)} />,
  };
  const op: Column<HistoryEntry> = {
    id: "op",
    header: t("history.change"),
    className: "w-px whitespace-nowrap",
    cell: opCell,
  };
  const columns: Column<HistoryEntry>[] = [
    // 휴대폰 카드는 대상이 첫 줄, 바뀜·누가·시각이 둘째 줄이다
    ...(phone ? [target, op] : [op, target]),
    {
      // 바뀐 칸은 한 줄(넘치면 말줄임, 올리면 전부) — 다 보려면 줄을 펼친다
      id: "changes",
      header: t("history.changes"),
      className: "whitespace-nowrap",
      cell: (entry) => {
        const text = [
          ...changeSummary(entry, t),
          ...(entry.reason ? [`“${entry.reason}”`] : []),
        ].join(" · ");
        return (
          <span
            title={text}
            className="block max-w-[26vw] truncate 2xl:max-w-[40vw] text-muted-foreground"
          >
            {text || "—"}
          </span>
        );
      },
    },
    {
      id: "who",
      header: t("history.who"),
      priority: 2,
      className: "w-px whitespace-nowrap",
      cell: (entry) => actorName(entry.actor),
    },
    {
      id: "source",
      header: t("history.source"),
      priority: 3,
      className: "w-px whitespace-nowrap",
      cell: (entry) => <SourceChip source={entry.source} />,
    },
    {
      id: "when",
      header: t("history.when"),
      className: "w-px whitespace-nowrap",
      cell: (entry) => <Stamp time={new Date(entry.at_ms)} />,
    },
    {
      id: "details",
      header: t("history.details"),
      priority: 4,
      wide: true,
      cell: (entry) => <EntryDetails entry={entry} onOpen={open(entry)} />,
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="history-title"
        nav="/history"
        help="history"
        intro={t("history.intro")}
        actions={
          <>
            <Button
              variant="outline"
              disabled={timeline.isFetching}
              onClick={() => void timeline.refetch()}
            >
              <RefreshCw />
              {t("history.refresh")}
            </Button>
            {canRestoreAnything(perms) && (
              <Button variant="outline" onClick={() => setPoint(true)}>
                <RotateCcw />
                {t("history.point.open")}
              </Button>
            )}
          </>
        }
      />
      <LogFilters
        label={t("history.filters")}
        state={state}
        searchLabel={t("history.search")}
        searchPlaceholder={t("history.searchPlaceholder")}
        filters={[
          {
            id: "kind",
            label: t("history.kind"),
            options: HISTORY_KINDS.map((k) => ({ value: k, label: kindName(k, t) })),
          },
          {
            id: "source",
            label: t("history.source"),
            options: SOURCES.map((s) => ({ value: s, label: t(`history.sources.${s}`) })),
          },
          {
            id: "user",
            label: t("history.user"),
            custom: t("history.userCustom"),
            options: users.map((u) => ({ value: u, label: u })),
          },
          {
            id: "folder",
            label: t("history.folder"),
            options: folderPaths.map((path) => ({ value: path, label: path })),
          },
          {
            id: "period",
            label: t("history.period"),
            fallback: DEFAULT_PERIOD,
            options: PERIOD_KEYS.map((p) => ({ value: p, label: t(`history.periods.${p}`) })),
          },
        ]}
      />
      {(filter.key || filter.applySet) && (
        <p role="status" className="text-sm text-muted-foreground">
          {filter.applySet
            ? t("history.onlySet", { name: filter.applySet })
            : t("history.onlyKey", { kind: kindName(filter.kind ?? "", t), key: filter.key })}{" "}
          <Button
            variant="link"
            className="h-auto p-0"
            onClick={() =>
              setParams(
                (p) => {
                  p.delete("key");
                  p.delete("apply_set");
                  return p;
                },
                { replace: true },
              )
            }
          >
            {t("history.showAll")}
          </Button>
        </p>
      )}
      {timeline.data === undefined ? (
        <ListPending error={timeline.error} />
      ) : rows.length === 0 ? (
        <EmptyState
          icon={History}
          title={t("history.empty")}
          description={t("history.emptyHint")}
          help="history.page"
        />
      ) : (
        <div className="flex min-w-0 flex-col gap-2">
          {timeline.isError && (
            <p role="alert" className="text-sm text-destructive">
              {errorMessage(t, timeline.error)}
            </p>
          )}
          <DataTable
            id="history"
            rows={shown}
            columns={columns}
            rowId={entryKey}
            onPageRows={(page) => setPageEnd(page.length > 0 ? entryKey(page.at(-1)!) : null)}
            rowName={(entry) => entry.name}
            // 읽은 줄은 있는데 찾기로 모두 빠졌으면 "맞는 것 없음"(빈 기록과 구분)
            empty={rows.length > 0 ? t("table.noMatch") : t("history.empty")}
            labelledBy="history-title"
            keys
            pageSize="fit"
            fit={HISTORY_FIT}
            phoneCard={(entry) => (
              <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
                {opCell(entry)}
                <span className="text-muted-foreground">{actorName(entry.actor)}</span>
                <Stamp time={new Date(entry.at_ms)} className="ml-auto text-muted-foreground" />
              </div>
            )}
          />
        </div>
      )}
      {opened && <ChangeDrawer entry={opened} onClose={() => setOpened(null)} />}
      {point && (
        <PointInTimeDialog
          folder={filter.folder}
          applySet={filter.applySet}
          onClose={() => setPoint(false)}
        />
      )}
    </div>
  );
}
