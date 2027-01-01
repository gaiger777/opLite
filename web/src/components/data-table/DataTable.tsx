import {
  type ColumnDef,
  getCoreRowModel,
  getSortedRowModel,
  type SortingState,
  type Updater,
  useReactTable,
} from "@tanstack/react-table";
import { cn } from "cn";
import { ArrowDown, ArrowUp, ArrowUpDown, ChevronDown, Clock3, Search } from "lucide-react";
import {
  Fragment,
  type HTMLAttributes,
  type ReactNode,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useSearchParams } from "react-router";

import { usePrincipal } from "@/auth/AuthProvider";
import { useCalmRows, useStableColumns } from "@/components/data-table/calm";
import { FilterChips } from "@/components/data-table/FilterChips";
import { PendingRows } from "@/components/data-table/PendingRows";
import { DockPanel, useWide } from "@/components/data-table/DockPanel";
import { ColumnMenu, ViewMenu } from "@/components/data-table/Toolbar";
import {
  readCols,
  ROWS_PER_PAGE,
  type Sort,
  type TableState,
  type View,
  writeCols,
} from "@/components/data-table/state";
import { ViewTabs } from "@/components/data-table/ViewTabs";
import { ACTION_ICONS } from "@/components/icons";
import { Pager, usePage } from "@/components/Pager";
import { useSideColumn } from "@/components/resize";
import { tableMessage, TableMessage } from "@/components/TableMessage";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent } from "@/components/ui/sheet";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Table,
  TableBody,
  TableCell,
  TableFooter,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { isTyping, letterKey } from "@/lib/shortcuts";

/** 표의 열 하나 */
/** 열이 보이는 폭의 단계(`Column.priority`) */
export type Priority = 1 | 2 | 3 | 3.25 | 3.5 | 4 | 5;

export interface Column<T> {
  id: string;
  /** 머리 글. 열 고르기·휴대폰 카드의 이름도 된다. */
  header: string;
  cell(row: T): ReactNode;
  /** 주면 이 값으로 정렬할 수 있다. */
  value?(row: T): string | number;
  /** 칸의 클래스(행에 따라 다르면 함수) */
  className?: string | ((row: T) => string | undefined);
  /**
   * 1(늘), 2(1024px 미만에서 숨김), 3(1280px 미만에서 숨김), 3.25(1440px 미만에서 숨김), 3.5(1600px 미만에서 숨김 — 넓은 화면에서만 자리가 나는 열, 계획
   * 85-2: VM 목록의 디스크 I/O·네트워크), 5(1920px 미만에서 숨김 — 아주 넓은 화면에서만), 4(열로는 안 보이고 펼침 행에만).
   * 숨은 열은 행의 펼침 단추(▸)로 행 아래에 보인다(계획 77-6 — 넓은 화면에서도 가로 스크롤 없이, 펼침을 끈 표 `expand={false}`는
   * 접기만 한다). 휴대폰 카드는 1만 보이고 나머지는 "자세히"로 편다.
   */
  priority?: Priority;
  /** 행 동작(머리 글은 화면 읽기에만, 카드에서는 오른쪽 위). 숨기거나 정렬하지 않는다. */
  actions?: boolean;
  /** 묶음 띠(`groups`의 id) — 열 머리 위에 "할당 · 고정"처럼 이름과 밑줄을 둔다(계획 80-6). */
  group?: string;
  /** 숫자 열: 머리·칸 오른쪽 맞춤, 고정폭 숫자 */
  numeric?: boolean;
  /** 펼친 줄에서 한 줄을 다 쓴다(변경 기록의 전·후 표처럼 넓은 내용) */
  wide?: boolean;
}

/** 열 머리 위 묶음 띠. `tone`은 밑줄 색(할당 = 중립 회색, 사용 = CPU 남색) */
export interface ColumnGroup {
  id: string;
  label: string;
  tone: "alloc" | "use";
}

const GROUP_TONE = { alloc: "border-alloc", use: "border-chart-cpu" } as const;

/** 목록 거름(주소 쿼리 키 = `id`). `options`가 비면 고르는 칸 없이 화면이 값을 정한다. */
export interface Filter<T> {
  id: string;
  label: string;
  options: { value: string; label: string }[];
  test(row: T, value: string): boolean;
}

const PRIORITY_CLASS: Record<Priority, string> = {
  1: "",
  2: "max-lg:hidden",
  3: "max-xl:hidden",
  3.25: "max-[1440px]:hidden",
  3.5: "max-[1600px]:hidden",
  4: "hidden",
  5: "max-[1920px]:hidden",
};
/**
 * 옆 상세 판이 열린 표(계획 110-5)의 열 클래스: 판(19–23rem)과 사이드바가 폭을 가져가므로 한 단계씩 일찍 감춘다 — 주 동작 열이
 * 표 안 가로 스크롤로 밀려나지 않게. 3순위 아래는 늘 감추고 2순위는 아주 넓은 창에서만.
 */
const DOCKED_CLASS: Record<Priority, string> = {
  1: "",
  2: "max-[1600px]:hidden",
  3: "hidden",
  3.25: "hidden",
  3.5: "hidden",
  4: "hidden",
  5: "hidden",
};
/** 펼침 행 안에서 그 열이 보일 폭(표에 열로 보이는 폭에서는 감춘다) */
const DETAIL_CLASS: Record<Priority, string> = {
  1: "hidden",
  2: "lg:hidden",
  3: "xl:hidden",
  3.25: "min-[1440px]:hidden",
  3.5: "min-[1600px]:hidden",
  4: "",
  5: "min-[1920px]:hidden",
};
const PHONE = "(max-width: 767px)";
/** 찾기 칸은 줄이 이보다 많을 때만 보인다(계획 85 틀 T1 규칙 5 — 줄 몇 개인 목록에 빈 도구 줄을 두지 않는다). */
export const SEARCH_MIN_ROWS = 8;
/** 표 위(화면 머리·탭·도구 줄·표 머리)와 아래(쪽 넘기기·여백)가 쓰는 높이의 어림 */
const FIT_CHROME_PX = 330;
const FIT_ROW_PX = 40;
const FIT_MIN_ROWS = 5;

/** `pageSize="fit"`의 어림값: 줄 높이(여러 줄 칸이 있는 표)와 표 밖이 쓰는 높이(탭·동작 줄이 더 있는 화면) */
export interface FitHint {
  /** 한 줄의 어림 높이(px). 기본 40 */
  rowHeight?: number;
  /** 표 위아래가 쓰는 높이(px). 기본 330 */
  chrome?: number;
}

/** 창 높이에 맞는 한 쪽 줄 수(`pageSize="fit"`): 스크롤 없이 한 화면에 드는 만큼, 적어도 5줄 */
export function fitRows(viewportHeight: number, hint: FitHint = {}): number {
  const row = hint.rowHeight ?? FIT_ROW_PX;
  return Math.max(
    FIT_MIN_ROWS,
    Math.floor((viewportHeight - (hint.chrome ?? FIT_CHROME_PX)) / row),
  );
}

function useFitRows(enabled: boolean, hint: FitHint | undefined): number {
  const rowHeight = hint?.rowHeight;
  const chrome = hint?.chrome;
  // 줄 수를 둔다(창 높이가 아니라) — 창을 끄는 동안 줄 수가 바뀔 때만 다시 그린다
  const count = () => fitRows(window.innerHeight, { rowHeight, chrome });
  const [rows, setRows] = useState(count);
  useEffect(() => {
    if (!enabled) {
      return;
    }
    const resize = () => setRows(count());
    resize();
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, rowHeight, chrome]);
  return rows;
}
/** 목록 쿼리를 주지 않은 표 */
const NO_QUERY = { isPending: false, isError: false, error: null };
/** 한 글자 키가 이 안에서 눌렸으면 그 요소의 기본 동작에 맡긴다. */
const INTERACTIVE = "a, button, select, [role=checkbox], [role=switch], [role=menuitem]";

/** 휴대폰 폭이면 카드 목록으로 그린다(설계 §5.9). */
export function useIsPhone(): boolean {
  const [phone, setPhone] = useState(() => window.matchMedia(PHONE).matches);
  useEffect(() => {
    const media = window.matchMedia(PHONE);
    const change = () => setPhone(media.matches);
    media.addEventListener("change", change);
    return () => media.removeEventListener("change", change);
  }, []);
  return phone;
}

interface Props<T> {
  /** 저장 보기·열 설정의 이름(`views.{id}`·`cols.{id}`) */
  id: string;
  rows: readonly T[];
  columns: Column<T>[];
  rowId(row: T): string;
  /** 체크박스·미리 보기 단추의 이름에 넣을 행 이름(기본은 id) */
  rowName?(row: T): string;
  /** 처음 읽는 중이면 스켈레톤 행, 읽지 못했으면 그 이유 */
  query?: { isPending: boolean; isError: boolean; error: unknown };
  empty: string;
  /** 목록이 정말 비었을 때(읽었고 행이 0) 표 대신 보일 것 — 보통 `EmptyState`(그림·만들기·자세히, 계획 77-4) */
  emptyState?: ReactNode;
  labelledBy?: string;
  /** 표의 이름(화면 제목이 표 이름이 아닐 때 — 탭 안의 표). `labelledBy`가 있으면 그것이 먼저다. */
  label?: string;
  /** 주면 검색·정렬·거름·저장 보기를 쓴다(`useTableState`). */
  state?: TableState;
  /** 검색이 볼 글(소문자로 비교). 주면 줄이 `SEARCH_MIN_ROWS`개를 넘을 때(또는 검색 글이 있을 때) 검색 상자가 있다. */
  search?(row: T): string;
  searchLabel?: string;
  filters?: Filter<T>[];
  /** 코드에 둔 기본 보기 */
  views?: View[];
  /** 고르기 체크박스(Shift 범위)와 일괄 막대 */
  bulk?(rows: T[], clear: () => void): ReactNode;
  /** `Enter`·행 열기로 갈 상세 경로 */
  rowHref?(row: T): string;
  /** 미리 보기 서랍의 내용(`Space`·눈 단추). 서랍이 열린 채 `j`/`k`로 행을 옮긴다. */
  peek?(row: T): ReactNode;
  /**
   * 넓은 창(1280px~)에서 미리 보기를 서랍 대신 표 오른쪽 상세 판으로(계획 110-5, 설계 D2): 줄을 누르면 열리고 목록은 그대로,
   * 주소는 `?sel=<행 이름>`(새로 고침·공유), `j`/`k`로 옮기면 판도 따라가고 `Esc`로 닫는다. 좁은 창·휴대폰은 서랍 그대로.
   */
  dock?: boolean;
  /**
   * 줄(단추·링크 밖)을 누르면 부를 것 — 이름 칸이 여는 상세 서랍·화면을 줄 어디서나(계획 110-6). 줄마다 "열기" 단추를 두지 않는다.
   * `el`은 닫힐 때 포커스를 돌려줄 곳(그 줄)이다.
   */
  onRowOpen?(row: T, el: HTMLElement): void;
  /** `j`/`k`/`x`/`Space`/`Enter`를 받는다(화면의 주 목록 하나에만). */
  keys?: boolean;
  /** 행의 속성. `selected`는 지금 고른 행이다(고른 행을 함께 끌기). */
  rowProps?(row: T, selected: readonly T[]): HTMLAttributes<HTMLTableRowElement> & { id?: string };
  /** 도구 줄 끝에 더할 것 */
  toolbar?: ReactNode;
  /** 도구 줄 오른쪽 묶음(열 앞)에 더할 것 — 표의 보기를 바꾸는 스위치 */
  toolbarEnd?: ReactNode;
  /**
   * 주면 이만큼씩 페이지를 나눈다(계획 77-6 — 긴 목록을 한 쪽에 다 그리지 않게). 단축키·고르기는 지금 페이지 안에서다.
   * `"fit"`은 창 높이에 맞는 줄 수다(계획 85 — 스크롤 최소). 쪽이 둘 이상이면 넘기기가 표 위(작게)와 아래에 보인다. 사용자가 표 위에서
   * 행 수를 고르면 그것이 먼저다.
   */
  pageSize?: number | "fit";
  /**
   * 거짓이면 줄의 드나듦·차례를 차분하게 만들지 않는다 — 바깥에서 이미 그렇게 만든 줄을 받는 표(쪽을 바깥에서 나누는 작업 목록:
   * 쪽에서 밀려난 줄을 "지워진 줄"로 보지 않게). 열 폭 고정은 그대로다.
   */
  live?: boolean;
  /** `pageSize="fit"`의 어림값(여러 줄 칸이 있는 표의 줄 높이 …) */
  fit?: FitHint;
  /**
   * 바깥에서 차분하게 만든 줄(`live={false}`) 가운데 자료에서 사라졌지만 잠깐 남긴 줄의 id — 흐리게, 누를 수 없게(inert) 그리고
   * 고르기·단축키에서 뺀다(표 스스로 차분하게 만들 때의 남긴 줄과 같게).
   */
  departed?: ReadonlySet<string>;
  /**
   * 늘 맨 위에 있는 줄(네트워크 목록의 내장 NAT `user`처럼 리소스가 아닌 고정 줄). 찾기·거름·정렬·쪽 나누기·고르기·단축키·
   * `onPageRows`·찾기 칸 기준 줄 수에 들지 않는다 — 어느 쪽에서나, 무엇을 찾든 그 자리에 있다.
   */
  pinned?: readonly T[];
  /** 거짓이면 "열" 메뉴를 두지 않는다(행 몇 개의 작은 표). */
  columnMenu?: boolean;
  /** 열 머리 위 묶음 띠(열의 `group`) */
  groups?: ColumnGroup[];
  /** 저장 보기를 메뉴 대신 표 위 탭으로(수와 함께, 계획 80-6) */
  viewTabs?: boolean;
  /** 거름을 고르는 칸 대신 칩으로(계획 80-6) */
  chips?: boolean;
  /** 지금 쪽에 그려진 행이 바뀔 때(보이는 줄만 실시간 값을 묻게) */
  onPageRows?(rows: readonly T[]): void;
  /**
   * 줄 바로 아래에 붙는 딸린 줄의 칸(열 id → 내용, 없는 열은 빈 칸). 리소스가 아니므로 고르기·정렬·쪽·줄 수·단축키에 들지 않고 늘 그
   * 줄을 따라간다(무중단 이중화 VM의 Secondary). 휴대폰 카드에는 없다.
   */
  companion?(row: T): Partial<Record<string, ReactNode>> | null;
  /** 휴대폰 카드의 몸통(이름 줄 아래). 주면 열 목록·"자세히" 대신 이것을 그린다. */
  phoneCard?(row: T): ReactNode;
  /** 열 `value`가 행 밖의 자료(실시간 순위 따위)를 읽으면 그 자료 — 바뀌면 다시 정렬한다. */
  sortVersion?: unknown;
  /**
   * 거짓이면 줄 펼침(▾ 단추와 숨은 열을 보이는 아래 줄)을 두지 않는다 — 좁은 폭에서 접힌 열은 접힌 채다(상세는 이름 링크·미리
   * 보기 서랍). 휴대폰 카드의 "자세히"도 없다.
   */
  expand?: boolean;
  /** 사용자가 정렬을 고르지 않았을 때(지운 뒤 포함)의 정렬. 머리의 화살표도 이 정렬을 보인다. */
  defaultSort?: Sort;
  /**
   * 줄 묶음(계획 85-7 — 경보 규칙의 노드·VM·백업 …): 묶음마다 머리 줄(이름·수 — 누르면 접고 편다)과 그 아래 줄. 묶음 차례는
   * `order`, 묶음 안은 지금 정렬 그대로다. 쪽을 나누지 않는다(`pageSize`를 쓰지 않는다). 찾기·거름에 맞는 줄이 없는 묶음은 없다.
   */
  rowGroups?: RowGroups<T>;
  /**
   * 표 아래 합계 줄(`<tfoot>` — 사용량 화면의 합계, 계획 87-5): 첫 보이는 열에 `label`, 다른 열은 `cells[열 id]`(없으면 빈 칸). 찾기·
   * 정렬·쪽과 상관없이 늘 같은 자리다. 휴대폰 카드에서는 목록 아래 `phone`을 그린다.
   */
  footer?: { label: ReactNode; cells: Partial<Record<string, ReactNode>>; phone?: ReactNode };
}

/** `DataTable`의 줄 묶음 */
export interface RowGroups<T> {
  of(row: T): string;
  order: readonly string[];
  /** 묶음 머리 글(보이는 줄 — 찾기·거름 뒤 — 과 함께) */
  label(key: string, rows: readonly T[]): ReactNode;
  /** 처음(줄을 처음 받았을 때) 접어 둘 묶음인지. 사용자가 한 번 접거나 펴면 그 뒤로는 사용자의 것이다. */
  collapsed?(key: string, rows: readonly T[]): boolean;
}

/**
 * 공통 데이터 표(설계 §5.3): 주소에 둔 검색·정렬·거름, 저장 보기, 열 고르기, 스켈레톤, 좁은 화면의 열 숨기기와
 * 휴대폰 카드, 체크박스·Shift 범위 고르기와 일괄 막대, 미리 보기 서랍, 목록 단축키.
 */
export function DataTable<T>(props: Props<T>) {
  const { t, i18n } = useTranslation();
  const navigate = useNavigate();
  const phone = useIsPhone();
  const { state, filters = [], rowId, peek, rowHref, keys } = props;
  const wide = useWide();
  const docked = !!props.dock && !!peek && wide && !phone;
  const [params, setParams] = useSearchParams();
  const sel = docked ? params.get("sel") : null;
  // 판이 열렸으면 열을 일찍 감춘다(판이 없는 행 이름이면 판도 없다 — 아래 `docRow`; 그 짧은 사이는 좁게 그려도 된다)
  const prio = sel !== null ? DOCKED_CLASS : PRIORITY_CLASS;
  const rowName = props.rowName ?? rowId;
  const selectable = props.bulk !== undefined;
  const { user } = usePrincipal();
  const [hidden, setHidden] = useState(() => readCols(user, props.id).hidden);
  const [chosenSize, setChosenSize] = useState(() => readCols(user, props.id).rows);
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  // 고른 행의 id(행이 바뀌거나 다시 정렬돼도 같은 행을 가리킨다)
  const [active, setActive] = useState<string | null>(null);
  const [peekOpen, setPeekOpen] = useState(false);
  // 펼친 행의 id(숨은 열을 행 아래에 보인다)
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const [searchSeen, setSearchSeen] = useState(false);
  const detailId = useId();
  // Shift 범위의 기준 행 id(색인을 두면 정렬·거름·상태가 바뀐 뒤 다른 행을 가리킨다)
  const anchor = useRef<string | null>(null);
  const rowEls = useRef(new Map<number, HTMLElement>());
  const areaRef = useRef<HTMLElement | null>(null);

  const q = state?.q.trim().toLowerCase() ?? "";
  const filterValues = filters.map((f) => state?.get(f.id) ?? "");
  const matches = (row: T, text: string, values: readonly string[]) =>
    (!text || !props.search || props.search(row).toLowerCase().includes(text)) &&
    filters.every((f, i) => !values[i] || f.test(row, values[i]));
  const filtered = useMemo(
    () => props.rows.filter((row) => matches(row, q, filterValues)),
    // 거름 정의는 화면이 그릴 때마다 새로 만든다. 값이 같으면 다시 거르지 않는다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [props.rows, q, filterValues.join("\n"), props.sortVersion],
  );

  // 줄 누르기로 여는 목록(`dock`)은 눈 단추가 없다 — 휴대폰 카드만 남긴다(계획 110-5)
  const rowOpens = !!props.dock && !!props.peek && !phone;
  const onRowOpen = props.onRowOpen;
  const peekColumn: Column<T> | null =
    props.peek && !rowOpens
      ? {
          id: "peek",
          header: t("table.peek"),
          actions: true,
          cell: (row) => {
            const Icon = ACTION_ICONS.peek;
            return (
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t("table.peekNamed", { name: rowName(row) })}
                onClick={() => openPeek(row)}
              >
                <Icon />
              </Button>
            );
          },
        }
      : null;
  const allColumns = [
    ...props.columns.filter((c) => !c.actions),
    ...(peekColumn ? [peekColumn] : []),
    ...props.columns.filter((c) => c.actions),
  ];
  const defs: ColumnDef<T>[] = allColumns.map((c) => ({
    id: c.id,
    header: c.header,
    accessorFn: c.value,
    enableSorting: state !== undefined && c.value !== undefined,
  }));
  const sortable = (sort: Sort | null | undefined): sort is Sort =>
    !!sort && allColumns.some((c) => c.id === sort.id && c.value);
  const userSort = state?.sort;
  const sorting: SortingState = sortable(userSort)
    ? [userSort]
    : state && sortable(props.defaultSort)
      ? [props.defaultSort]
      : [];
  const table = useReactTable({
    data: filtered as T[],
    columns: defs,
    state: {
      sorting,
      columnVisibility: Object.fromEntries(hidden.map((id) => [id, false])),
    },
    getRowId: rowId,
    onSortingChange: (updater: Updater<SortingState>) => {
      const next = typeof updater === "function" ? updater(sorting) : updater;
      state?.setSort(next[0] ?? null);
    },
    getCoreRowModel: getCoreRowModel(),
    getSortedRowModel: getSortedRowModel(),
    // 페이지 나누기를 쓰지 않으므로 행 모델이 바뀔 때의 페이지 되돌리기를 끈다. 켜 두면 react-table이 그릴 때마다
    // 상태 바꾸기를 예약해, 경로 이동(startTransition)이 새 표를 그리다 처음부터 다시 시작하기를 끝없이
    // 되풀이하고 화면이 바뀌지 않는다(브라우저에서 사이드바를 눌러도 주소만 바뀜).
    autoResetAll: false,
  });
  // 실시간 자료로 줄이 드나들고 차례가 바뀌어도 표가 흔들리지 않게(계획 85 — `calm.ts`): 사용자가 바꾼 보기(찾기·거름·정렬)는
  // 곧바로 따르고, 그 밖의 차례 바뀜·새 줄은 차분한 간격으로만 따른다. 값은 늘 새 자료다.
  // 요소는 상태로 둔다(휴대폰 카드 ↔ 표가 바뀌면 듣는 곳·재는 곳을 다시 건다).
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const [tableEl, setTableEl] = useState<HTMLTableElement | null>(null);
  // 줄 영역(tbody·카드 목록): 이 안을 만지는 동안이 "읽는 중"이다
  const [area, setArea] = useState<HTMLElement | null>(null);
  const setAreaEl = (el: HTMLElement | null) => {
    areaRef.current = el;
    setArea(el);
  };
  const calm = useCalmRows(
    table.getRowModel().rows.map((r) => r.original),
    rowId,
    JSON.stringify([q, filterValues, sorting]),
    area,
    { root, off: props.live === false },
  );
  // 그릴 줄(자료에서 사라졌지만 잠깐 남긴 줄 포함)과 살아 있는 줄. 고르기·단축키·일괄 동작·`onPageRows`는 살아 있는 줄만 본다.
  // 묶음이 있으면 묶음 차례로(묶음 안은 정렬 그대로 — 안정 정렬), 접은 묶음의 줄은 그리지 않는다
  const groupOf = props.rowGroups?.of;
  const groupOrder = props.rowGroups?.order ?? [];
  const groupIndex = (row: T) => {
    const at = groupOf ? groupOrder.indexOf(groupOf(row)) : 0;
    return at < 0 ? groupOrder.length : at;
  };
  // 접은 묶음: 사용자가 바꾸기 전에는 `rowGroups.collapsed`가 정한 처음 모양(줄을 처음 받은 때의 것). 찾거나 거르는 동안은 모두 편다
  // (맞는 줄이 접힌 묶음에 숨지 않게).
  const [userCollapsed, setCollapsed] = useState<ReadonlySet<string> | null>(null);
  const [firstCollapsed, setFirstCollapsed] = useState<ReadonlySet<string> | null>(null);
  const initially = props.rowGroups?.collapsed;
  if (groupOf && initially && firstCollapsed === null && props.rows.length > 0) {
    const keys = new Set(props.rows.map(groupOf));
    setFirstCollapsed(
      new Set(
        [...keys].filter((key) =>
          initially(
            key,
            props.rows.filter((row) => groupOf(row) === key),
          ),
        ),
      ),
    );
  }
  // 찾는 동안의 접기는 따로 둔다(그 찾기가 바뀌면 모두 편 채로 다시 시작)
  const searching = q !== "" || filterValues.some((v) => v !== "");
  const searchKey = JSON.stringify([q, filterValues]);
  const [searchCollapsed, setSearchCollapsed] = useState<{
    key: string;
    set: ReadonlySet<string>;
  } | null>(null);
  const collapsed: ReadonlySet<string> = searching
    ? searchCollapsed?.key === searchKey
      ? searchCollapsed.set
      : new Set()
    : (userCollapsed ?? firstCollapsed ?? new Set());
  const sortedRows = groupOf
    ? calm.rows
        .map((row, i) => ({ row, i, g: groupIndex(row) }))
        .sort((a, b) => a.g - b.g || a.i - b.i)
        .map((e) => e.row)
    : calm.rows;
  const openRows = groupOf ? sortedRows.filter((row) => !collapsed.has(groupOf(row))) : sortedRows;
  const departedIds = props.departed ?? calm.departed;
  const isLive = (row: T) => !departedIds.has(rowId(row));
  const liveSorted = departedIds.size > 0 ? sortedRows.filter(isLive) : sortedRows;
  // 고정 줄은 한 쪽의 줄 수에서 뺀다(창 높이에 맞춘 쪽이 고정 줄만큼 넘치지 않게)
  const fit = Math.max(
    FIT_MIN_ROWS,
    useFitRows(props.pageSize === "fit", props.fit) - (props.pinned?.length ?? 0),
  );
  const ownSize = props.pageSize === "fit" ? fit : props.pageSize;
  const pageSize = props.rowGroups || ownSize === undefined ? undefined : (chosenSize ?? ownSize);
  const paged = usePage(
    openRows,
    pageSize ?? Math.max(openRows.length, 1),
    JSON.stringify([q, filterValues, sorting]),
  );
  const pageRows = paged.pageItems;
  const rows = departedIds.size > 0 ? pageRows.filter(isLive) : pageRows;
  // 휴대폰 카드는 "열" 메뉴가 없으므로 넓은 화면에서 숨긴 열도 카드에는 보인다(숨긴 채 되살릴 길이 없지 않게)
  const visible = phone ? allColumns : allColumns.filter((c) => !hidden.includes(c.id));
  // 보이는 쪽의 행이 바뀌면 알린다(같은 행이면 다시 부르지 않는다).
  const pageKey = rows.map(rowId).join("\n");
  const onPageRows = useRef(props.onPageRows);
  useEffect(() => {
    onPageRows.current = props.onPageRows;
  });
  useEffect(() => {
    onPageRows.current?.(rows);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pageKey]);
  const byId = new Map(allColumns.map((c) => [c.id, c]));

  // 거름·검색으로 보이지 않게 된 행은 고르기에서 뺀다(보이지 않는 VM에 일괄 동작이 가지 않게).
  // 자료에서 사라진 행(남긴 줄)도 뺀다 — 지워진 VM이 일괄 동작에 들지 않게.
  const visibleKey = liveSorted.map(rowId).join("\n");
  useEffect(() => {
    const shown = new Set(visibleKey.split("\n"));
    setSelected((prev) => {
      const next = new Set([...prev].filter((id) => shown.has(id)));
      return next.size === prev.size ? prev : next;
    });
  }, [visibleKey]);
  // 다른 페이지에서 고른 행도 일괄 동작에 든다.
  const chosen = liveSorted.filter((row) => selected.has(rowId(row)));
  const found = active === null ? -1 : rows.findIndex((row) => rowId(row) === active);
  const current = found >= 0 ? found : null;
  const activeRow = current !== null ? rows[current] : undefined;
  // 옆 상세 판(`dock`)은 주소가 연다 — 거름으로 빠진 행이어도 판은 남는다
  const docRow = sel === null ? undefined : props.rows.find((row) => rowName(row) === sel);
  const isOpen = docked ? docRow !== undefined : peekOpen;
  const setSel = (name: string | null) =>
    setParams(
      (p) => {
        if (name === null) p.delete("sel");
        else p.set("sel", name);
        return p;
      },
      { replace: true },
    );
  function closePeek() {
    if (docked) setSel(null);
    else setPeekOpen(false);
  }
  // 주소로 연 판의 행을 지금 행으로(단축키가 거기서 이어지게)
  const docId = docRow === undefined ? null : rowId(docRow);
  useEffect(() => {
    if (docId !== null) setActive(docId);
  }, [docId]);

  function toggle(index: number, range: boolean) {
    const target = rows[index]!;
    const on = !selected.has(rowId(target));
    // 기준 행이 지금 보이지 않으면 범위 없이 이 행만 바꾼다.
    const start =
      range && anchor.current !== null ? rows.findIndex((r) => rowId(r) === anchor.current) : -1;
    const from = start >= 0 ? Math.min(start, index) : index;
    const to = start >= 0 ? Math.max(start, index) : index;
    const next = new Set(selected);
    for (const row of rows.slice(from, to + 1)) {
      if (on) {
        next.add(rowId(row));
      } else {
        next.delete(rowId(row));
      }
    }
    anchor.current = rowId(target);
    setSelected(next);
  }

  function openPeek(row: T) {
    setActive(rowId(row));
    if (docked) setSel(rowName(row));
    else setPeekOpen(true);
  }

  // 목록 단축키(설계 §5.7). 입력 칸·다른 대화상자·메뉴에서는 받지 않고, 미리 보기 서랍 안에서는 받는다.
  const handlers = {
    rows,
    current,
    peekOpen: isOpen,
    toggle,
    openPeek,
    closePeek,
    peek,
    rowHref,
    navigate,
    rowId,
    docked,
    onRowOpen,
  };
  const latest = useRef(handlers);
  useEffect(() => {
    latest.current = handlers;
  });
  useEffect(() => {
    if (!keys) {
      return;
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.metaKey || e.ctrlKey || e.altKey) {
        return;
      }
      if (
        isTyping(e.target) ||
        document.querySelector("[role=dialog]:not([data-peek]), [role=alertdialog], [role=menu]")
      ) {
        return;
      }
      const {
        rows,
        current,
        peekOpen,
        toggle,
        openPeek,
        closePeek,
        peek,
        rowHref,
        navigate,
        rowId,
        docked,
        onRowOpen,
      } = latest.current;
      if (rows.length === 0) {
        return;
      }
      const target = e.target instanceof Element ? e.target : null;
      const onControl = target?.closest(INTERACTIVE) != null && !target.matches("tr");
      const move = (index: number) => {
        e.preventDefault();
        setActive(rowId(rows[index]!));
        // 옆 판이 열려 있으면 판도 그 행으로(서랍은 이미 지금 행을 그린다)
        if (docked && peekOpen) {
          openPeek(rows[index]!);
        }
        if (!peekOpen || docked) {
          rowEls.current.get(index)?.focus();
        }
      };
      const at = current ?? -1;
      const key = letterKey(e);
      if (key === "j") {
        move(Math.min(at + 1, rows.length - 1));
      } else if (key === "k") {
        move(Math.max(at - 1, 0));
      } else if (onControl || current === null) {
        return;
      } else if (key === "x" && selectable) {
        e.preventDefault();
        toggle(current, false);
      } else if (e.key === " " && peek) {
        e.preventDefault();
        if (peekOpen) {
          closePeek();
        } else {
          openPeek(rows[current]!);
        }
      } else if (e.key === "Enter" && rowHref) {
        e.preventDefault();
        void navigate(rowHref(rows[current]!));
      } else if (e.key === "Enter" && onRowOpen && rowEls.current.get(current)) {
        e.preventDefault();
        onRowOpen(rows[current]!, rowEls.current.get(current)!);
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [keys, selectable]);

  const selectBox = (row: T, index: number) => (
    <Checkbox
      aria-label={t("table.select", { name: rowName(row) })}
      checked={selected.has(rowId(row))}
      onClick={(e) => {
        // 체크박스 스스로 바꾸지 않게 하고 여기서 바꾼다(Shift 범위).
        e.preventDefault();
        toggle(index, e.shiftKey);
      }}
    />
  );
  const onPage = rows.filter((row) => selected.has(rowId(row))).length;
  const all = rows.length > 0 && onPage === rows.length;
  const selectAll = (
    <Checkbox
      aria-label={t("table.selectAll")}
      checked={all || (onPage > 0 && "indeterminate")}
      onCheckedChange={(v) => {
        const next = new Set(selected);
        for (const row of rows) {
          if (v === true) {
            next.add(rowId(row));
          } else {
            next.delete(rowId(row));
          }
        }
        setSelected(next);
      }}
    />
  );
  // 이 폭에서 열로 안 보이는 것(펼침 행에 보일 것). 가장 늦게 숨는 열이 펼침 단추를 보일 폭을 정한다.
  const detailCols = visible.filter((c) => !c.actions && (c.priority ?? 1) > 1);
  // 4(늘 숨김)가 가장 깊다 — 5(1920px)보다도
  const deepest: Priority = detailCols.some((c) => c.priority === 4)
    ? 4
    : (Math.max(1, ...detailCols.map((c) => c.priority ?? 1)) as Priority);
  // 줄이 상세를 여는 목록은 숨은 열을 상세에서 본다 — ⌄ 펼침을 두지 않는다(계획 110-6)
  const expandable = props.expand !== false && !rowOpens && !onRowOpen && detailCols.length > 0;
  const expandClass = DETAIL_CLASS[deepest];
  const toggleExpanded = (row: T) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (!next.delete(rowId(row))) {
        next.add(rowId(row));
      }
      return next;
    });
  const expandButton = (row: T, open: boolean, controls: string) => (
    <Button
      variant="ghost"
      size="icon-sm"
      aria-expanded={open}
      aria-controls={controls}
      aria-label={t("table.details", { name: rowName(row) })}
      onClick={() => toggleExpanded(row)}
    >
      {/* 아래 화살표: 행 끝의 ">"는 "이 행으로 이동"처럼 보인다(77-6 리뷰). */}
      <ChevronDown aria-hidden className={cn("transition-transform", open && "rotate-180")} />
    </Button>
  );
  /** 숨은 열을 이름·값으로(넓은 화면에서 열로 보이는 것은 그 폭에서 감춘다) */
  const detailList = (row: T, phoneCard: boolean) => (
    <dl className="grid grid-cols-[repeat(auto-fill,minmax(12rem,1fr))] gap-x-6 gap-y-2 text-sm">
      {detailCols.map((c) => (
        <div
          key={c.id}
          className={cn(
            "flex min-w-0 flex-col",
            !phoneCard && DETAIL_CLASS[c.priority ?? 1],
            c.wide && "col-span-full",
          )}
        >
          <dt className="text-xs text-muted-foreground">{c.header}</dt>
          <dd className="min-w-0 break-words whitespace-normal">{c.cell(row)}</dd>
        </div>
      ))}
    </dl>
  );
  // 그릴 줄: 고정 줄 먼저, 그 아래 지금 쪽의 줄. `index`는 살아 있는 줄 가운데의 차례다(남긴 줄은 -1).
  let liveIndex = 0;
  const shown = [
    ...(props.pinned ?? []).map((row, index) => ({ row, index, pinned: true, departed: false })),
    ...pageRows.map((row) => {
      const departed = departedIds.has(rowId(row));
      return { row, index: departed ? -1 : liveIndex++, pinned: false, departed };
    }),
  ];
  // "새 줄 n개"는 기다리기 시작할 때(0 → n)만 알린다
  const [announced, setAnnounced] = useState("");
  const waiting = calm.pending.length > 0;
  const [wasWaiting, setWasWaiting] = useState(false);
  if (waiting !== wasWaiting) {
    setWasWaiting(waiting);
    setAnnounced(waiting ? t("table.pendingRows", { count: calm.pending.length }) : "");
  }
  // "새 줄 보기"로 끼운 뒤: 포커스를 첫 새 줄로(단추가 사라져 <body>로 가지 않게), 그 줄이 이 쪽에 없으면 표로
  const flushedN = calm.flushed.n;
  useEffect(() => {
    if (flushedN === 0) {
      return;
    }
    const { rows: now, rowId: idOf } = latest.current;
    const at = now.findIndex((row) => calm.flushed.ids.includes(idOf(row)));
    (rowEls.current.get(at) ?? areaRef.current)?.focus();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [flushedN]);
  const colSpan = visible.length + (selectable ? 1 : 0) + (expandable ? 1 : 0);
  const loading = props.query?.isPending === true && props.rows.length === 0;
  // 열 구성이 바뀌거나 스켈레톤이 내용으로 바뀌면 폭을 새로 잰다
  useStableColumns(
    tableEl,
    // 쪽을 넘기면 새로 잰다(앞 쪽의 넓은 값이 다음 쪽의 최소 폭으로 쌓이지 않게). 언어가 바뀌면 글 폭이 다르다.
    JSON.stringify([
      // 열의 폭 단계도 — 같은 열이 접혔다 펴지면(주소 열) 새로 잰다
      visible.map((c) => [c.id, c.priority ?? 1]),
      loading,
      selectable,
      expandable,
      i18n.language,
      paged.page,
    ]),
  );
  // 펼침이 없는 표에서 4순위 열은 어디에도 보이지 않으므로 열 메뉴에도 두지 않는다. 휴대폰 카드는 열이 아니라 카드 몸통을
  // 그리므로 "열" 메뉴가 없다(계획 85-8 — 눌러도 카드가 거의 바뀌지 않았다)
  const hideable =
    props.columnMenu === false || phone
      ? []
      : props.columns.filter(
          (c, i) => i > 0 && !c.actions && !(props.expand === false && c.priority === 4),
        );
  const rowState = (row: T, index: number) => ({
    "data-state": selected.has(rowId(row)) ? "selected" : undefined,
    "data-active": index === current ? "" : undefined,
    // 옆 상세 판: 줄(단추·링크 밖)을 누르면 판이 그 행을 보인다(계획 110-5)
    ...(!rowOpens &&
      onRowOpen && {
        "data-dock-row": "",
        onClick: (e: React.MouseEvent<HTMLElement>) => {
          if (!(e.target instanceof Element) || !e.target.closest(INTERACTIVE)) {
            onRowOpen(row, e.currentTarget);
          }
        },
      }),
    ...(rowOpens && {
      "data-dock-row": "",
      "data-dock-current": docRow !== undefined && rowId(docRow) === rowId(row) ? "" : undefined,
      "aria-current":
        docRow !== undefined && rowId(docRow) === rowId(row) ? ("true" as const) : undefined,
      onClick: (e: React.MouseEvent) => {
        if (!(e.target instanceof Element) || !e.target.closest(INTERACTIVE)) openPeek(row);
      },
    }),
    tabIndex: -1,
    ref: (el: HTMLElement | null) => {
      if (el) {
        rowEls.current.set(index, el);
      } else {
        rowEls.current.delete(index);
      }
    },
  });

  // 찾기는 줄이 많을 때만(찾는 중이면 줄이 줄어도 남는다)
  const wantsSearch =
    props.search !== undefined &&
    state !== undefined &&
    (props.rows.length > SEARCH_MIN_ROWS || state.q !== "");
  // 한 번 보인 찾기 칸은 남긴다 — 글을 지우는 사이나 줄이 8개로 줄어든 순간에 칸이 사라지지 않게
  if (wantsSearch && !searchSeen) {
    setSearchSeen(true);
  }
  const searchable = wantsSearch || (searchSeen && props.search !== undefined);
  const paging = pageSize !== undefined && paged.pageCount > 1;
  // 가장 작은 선택보다 긴 목록에 보인다. 크게 골라 한 페이지에 다 보여도, 다시 고를 수 있게 남긴다.
  const sizing =
    paging ||
    (pageSize !== undefined && (chosenSize !== undefined || sortedRows.length > ROWS_PER_PAGE[0]!));
  const toolbar = (searchable ||
    filters.length > 0 ||
    props.toolbar ||
    props.toolbarEnd ||
    (state && props.views) ||
    sizing ||
    hideable.length > 0) && (
    <div className="flex flex-wrap items-center gap-2">
      {searchable && state && (
        <div className={cn("relative", props.chips ? "w-full sm:w-64" : "w-48")}>
          <Search
            aria-hidden
            className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            data-list-search=""
            className="w-full pl-8"
            placeholder={props.searchLabel ?? t("table.search")}
            aria-label={props.searchLabel ?? t("table.search")}
            value={state.q}
            onChange={(e) => state.set("q", e.target.value)}
          />
        </div>
      )}
      {state && props.chips && <FilterChips filters={filters} state={state} />}
      {state &&
        !props.chips &&
        filters
          .filter((f) => f.options.length > 0)
          .map((f) => (
            <NativeSelect
              key={f.id}
              aria-label={f.label}
              value={state.get(f.id)}
              onChange={(e) => state.set(f.id, e.target.value)}
            >
              {/* 이름만 두면 조건 하나로 읽힌다("잠금·의심" = 둘 다인 것 — 사용자 2026-12-31) */}
              <NativeSelectOption value="">
                {t("table.filterAll", { name: f.label })}
              </NativeSelectOption>
              {f.options.map((o) => (
                <NativeSelectOption key={o.value} value={o.value}>
                  {o.label}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          ))}
      {props.toolbar}
      <div className="ml-auto flex items-center gap-2">
        {props.toolbarEnd}
        {paging && (
          <Pager
            compact
            page={paged.page}
            pageCount={paged.pageCount}
            setPage={paged.setPage}
            pageSize={pageSize}
            total={sortedRows.length}
          />
        )}
        {sizing && (
          <NativeSelect
            size="sm"
            aria-label={t("pager.size")}
            value={chosenSize ?? (props.pageSize === "fit" ? "" : pageSize)}
            onChange={(e) => {
              const next = Number(e.target.value) || undefined;
              setChosenSize(next);
              writeCols(user, props.id, { ...readCols(user, props.id), rows: next });
            }}
          >
            {props.pageSize === "fit" && (
              <NativeSelectOption value="">{t("pager.sizeFit")}</NativeSelectOption>
            )}
            {ROWS_PER_PAGE.map((n) => (
              <NativeSelectOption key={n} value={n}>
                {t("pager.sizeOf", { n })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
        {state && props.views && !props.viewTabs && (
          <ViewMenu table={props.id} state={state} defaults={props.views} />
        )}
        {hideable.length > 0 && (
          <ColumnMenu
            columns={hideable}
            hidden={hidden}
            onChange={(next) => {
              setHidden(next);
              writeCols(user, props.id, { ...readCols(user, props.id), hidden: next });
            }}
          />
        )}
      </div>
    </div>
  );
  const tabs = state && props.views && props.viewTabs && (
    <ViewTabs
      table={props.id}
      state={state}
      defaults={props.views}
      count={(query) => {
        const params = new URLSearchParams(query);
        const text = (params.get("q") ?? "").trim().toLowerCase();
        const values = filters.map((f) => params.get(f.id) ?? "");
        // 지금 보기의 수는 표에 보이는 줄 수다(쪽 넘기기의 전체·보이는 줄과 같게 — 기다리는 새 줄은 "새 줄 n개 보기"가 센다)
        if (text === q && values.join("\n") === filterValues.join("\n")) {
          return sortedRows.length;
        }
        return props.rows.filter((row) => matches(row, text, values)).length;
      }}
    />
  );

  // 읽었는데 하나도 없으면 빈 상태 판(검색·거름으로 0이면 표 안에서 "맞는 것 없음")
  if (props.emptyState && props.rows.length === 0 && !loading && !props.query?.isError) {
    return props.emptyState;
  }
  // 행은 있는데 검색·거름으로 모두 빠졌을 때의 문장(빈 목록 문장과 구분 — Cloudscape 빈 상태)
  const empty =
    props.rows.length > 0 ? t("table.noMatchOf", { count: props.rows.length }) : props.empty;

  const tableRow = ({ row, index, pinned, departed }: (typeof shown)[number]) => {
    const extra = pinned || departed ? undefined : props.rowProps?.(row, chosen);
    const open = expandable && expanded.has(rowId(row));
    const controls = `${detailId}-${pinned ? "p" : ""}${index}`;
    const companion = pinned || departed ? null : props.companion?.(row);
    return (
      <Fragment key={rowId(row)}>
        <TableRow
          {...extra}
          {...(pinned ? { "data-pinned": "" } : departed ? {} : rowState(row, index))}
          // 자료에서 사라졌지만(지워졌다) 줄 수가 흔들리지 않게 잠깐 남긴 줄: 흐리게, 누르거나 포커스할 수 없게(inert)
          data-leaving={departed ? "" : undefined}
          inert={departed}
          className={cn(
            "outline-none focus-visible:bg-muted/50 data-active:bg-muted/50 data-leaving:opacity-50",
            // 옆 판이 보이는 행(계획 110-5)
            "data-dock-row:cursor-pointer data-dock-current:bg-brand-soft/60 data-dock-current:hover:bg-brand-soft/60",
            extra?.className,
          )}
        >
          {/* 고정 줄·남긴 줄은 고르지 않는다(빈 칸으로 열만 맞춘다) */}
          {selectable && (
            <TableCell>
              {!pinned && !departed && selectBox(row, index)}
              {departed && <span className="sr-only">{t("table.removed")}</span>}
            </TableCell>
          )}
          {visible.map((c) => (
            <TableCell
              key={c.id}
              className={cn(
                prio[c.priority ?? 1],
                c.actions && "text-right whitespace-nowrap",
                c.numeric && "text-right tabular-nums",
                typeof c.className === "function" ? c.className(row) : c.className,
              )}
            >
              {c.cell(row)}
            </TableCell>
          ))}
          {expandable && (
            <TableCell className={expandClass}>{expandButton(row, open, controls)}</TableCell>
          )}
        </TableRow>
        {companion && (
          <TableRow data-companion="" className="text-muted-foreground hover:bg-transparent">
            {selectable && <TableCell />}
            {visible.map((c) => (
              <TableCell
                key={c.id}
                className={cn(prio[c.priority ?? 1], c.numeric && "text-right tabular-nums")}
              >
                {companion[c.id]}
              </TableCell>
            ))}
            {expandable && <TableCell className={expandClass} />}
          </TableRow>
        )}
        {open && (
          <TableRow
            id={controls}
            data-detail-row=""
            className={cn("h-auto bg-surface-1 hover:bg-surface-1", expandClass)}
          >
            <TableCell colSpan={colSpan} className="px-4 py-3 whitespace-normal">
              {detailList(row, false)}
            </TableCell>
          </TableRow>
        )}
      </Fragment>
    );
  };

  const phoneCard = ({ row, index, pinned, departed }: (typeof shown)[number]) => {
    const [first, ...rest] = visible.filter((c) => !c.actions);
    const open = expanded.has(rowId(row));
    const controls = `${detailId}-${pinned ? "p" : ""}${index}`;
    return (
      <li
        key={rowId(row)}
        {...(pinned ? { "data-pinned": "" } : departed ? {} : rowState(row, index))}
        data-leaving={departed ? "" : undefined}
        inert={departed}
        className="flex flex-col gap-2 rounded-lg border p-3 data-leaving:opacity-50 data-[state=selected]:bg-muted"
      >
        <div className="flex min-h-10 items-center gap-2">
          {selectable && !pinned && !departed && selectBox(row, index)}
          {departed && <span className="sr-only">{t("table.removed")}</span>}
          <div className="min-w-0 flex-1 font-medium">{first?.cell(row)}</div>
          {visible
            .filter((c) => c.actions)
            .map((c) => (
              <div key={c.id}>{c.cell(row)}</div>
            ))}
        </div>
        {props.phoneCard ? (
          props.phoneCard(row)
        ) : (
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm">
            {rest
              .filter((c) => (c.priority ?? 1) === 1)
              .map((c) => (
                <div key={c.id} className="contents">
                  <dt className="text-muted-foreground">{c.header}</dt>
                  <dd className="min-w-0">{c.cell(row)}</dd>
                </div>
              ))}
          </dl>
        )}
        {!props.phoneCard && expandable && (
          <>
            <Button
              variant="ghost"
              size="sm"
              className="self-start"
              aria-expanded={open}
              aria-controls={controls}
              aria-label={t("table.details", { name: rowName(row) })}
              onClick={() => toggleExpanded(row)}
            >
              <ChevronDown
                aria-hidden
                className={cn("transition-transform", open && "rotate-180")}
              />
              {t("table.more")}
            </Button>
            {open && <div id={controls}>{detailList(row, true)}</div>}
          </>
        )}
      </li>
    );
  };

  // 묶음 머리(이름·수, 누르면 접고 편다)와 그 묶음의 줄 — 묶음이 없으면 줄만
  const groupKeys = groupOf
    ? [...new Set(sortedRows.map(groupOf))].sort(
        (a, b) =>
          (groupOrder.indexOf(a) + 1 || groupOrder.length + 1) -
          (groupOrder.indexOf(b) + 1 || groupOrder.length + 1),
      )
    : [];
  const toggleGroup = (key: string) => {
    const next = new Set(collapsed);
    if (!next.delete(key)) {
      next.add(key);
    }
    if (searching) {
      setSearchCollapsed({ key: searchKey, set: next });
    } else {
      setCollapsed(next);
    }
  };
  const groupButton = (key: string) => {
    const closed = collapsed.has(key);
    return (
      <button
        type="button"
        aria-expanded={!closed}
        data-group-toggle={key}
        onClick={() => toggleGroup(key)}
        className="inline-flex min-h-7 items-center gap-1.5 rounded-sm text-[13px] font-semibold outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <ChevronDown
          aria-hidden
          className={cn("size-4 shrink-0 transition-transform", closed && "-rotate-90")}
        />
        {props.rowGroups!.label(
          key,
          sortedRows.filter((row) => groupOf!(row) === key),
        )}
      </button>
    );
  };
  const grouped = <E,>(
    entries: (typeof shown)[number][],
    draw: (entry: (typeof shown)[number]) => E,
    head: (key: string) => E,
  ): E[] =>
    groupOf
      ? groupKeys.flatMap((key) => [
          head(key),
          ...entries.filter((e) => groupOf(e.row) === key).map(draw),
        ])
      : entries.map(draw);

  const body = (
    <div ref={setRoot} className="flex min-w-0 flex-col gap-2">
      <PendingRows
        label={
          calm.pending.length > 0
            ? t(paging ? "table.pendingRowsPaged" : "table.pendingRows", {
                count: calm.pending.length,
              })
            : null
        }
        onShow={calm.flush}
      />
      {/* 새 줄이 기다리기 시작할 때 한 번만 읽어 준다(수가 늘 때마다 읽지 않는다) */}
      <span aria-live="polite" data-slot="pending-status" className="sr-only">
        {announced}
      </span>
      {tabs}
      {toolbar}
      {selectable && (
        // 고른 수를 읽어 주는 곳은 늘 있어야 한다(고르기 전에는 화면에서 숨긴다).
        <div
          role={chosen.length > 0 ? "region" : undefined}
          aria-label={chosen.length > 0 ? t("table.bulk") : undefined}
          className={
            chosen.length > 0
              ? "flex flex-wrap items-center gap-2 rounded-[10px] border border-brand/25 bg-brand-soft px-3 py-2 text-sm text-brand-fg"
              : "sr-only"
          }
        >
          <span aria-live="polite" className="font-medium">
            {chosen.length > 0 ? t("table.selected", { count: chosen.length }) : ""}
          </span>
          {chosen.length > 0 && props.bulk?.(chosen, () => setSelected(new Set()))}
        </div>
      )}
      {phone ? (
        <ul
          ref={setAreaEl}
          tabIndex={-1}
          aria-labelledby={props.labelledBy}
          aria-label={props.label}
          className="flex flex-col gap-2 outline-none"
        >
          {!loading && shown.filter((e) => e.pinned).map(phoneCard)}
          {(loading ||
            (rows.length === 0 && sortedRows.length === 0) ||
            (rows.length === 0 && !groupOf)) && (
            <li className="text-center text-sm text-muted-foreground">
              {tableMessage(t, props.query ?? NO_QUERY, empty)}
            </li>
          )}
          {grouped(
            shown.filter((e) => !e.pinned),
            phoneCard,
            (key) => (
              <li key={`group-${key}`} data-group-row="" className="pt-2">
                {groupButton(key)}
              </li>
            ),
          )}
        </ul>
      ) : (
        // 숫자는 모두 고정폭(값이 바뀌어도 글 폭이 같다), 열 폭은 `useStableColumns`가 고정한다
        <Table
          ref={setTableEl}
          aria-labelledby={props.labelledBy}
          aria-label={props.label}
          className="tabular-nums"
        >
          <TableHeader>
            {props.groups && (
              <TableRow className="h-6 border-b-0 hover:bg-transparent">
                {selectable && <td className="bg-surface-1" />}
                {table.getHeaderGroups()[0]!.headers.map((header, i, all) => {
                  const col = byId.get(header.column.id)!;
                  const group = props.groups!.find((g) => g.id === col.group);
                  const first = group && byId.get(all[i - 1]?.column.id ?? "")?.group !== group.id;
                  const band = group && [
                    "h-6 border-b-2 bg-surface-1 px-2 pb-0.5 align-bottom",
                    GROUP_TONE[group.tone],
                  ];
                  // 띠 이름은 묶음의 첫 칸에만(빈 머리 칸은 화면 읽기에 이름 없는 머리가 된다 — 나머지는 td)
                  return first ? (
                    <TableHead
                      key={header.id}
                      scope="colgroup"
                      className={cn(band, "text-[11px] font-medium", prio[col.priority ?? 1])}
                    >
                      {group.label}
                    </TableHead>
                  ) : (
                    <td
                      key={header.id}
                      className={cn(band ?? "bg-surface-1", prio[col.priority ?? 1])}
                    />
                  );
                })}
                {expandable && <td className={cn("bg-surface-1", expandClass)} />}
              </TableRow>
            )}
            <TableRow>
              {selectable && <TableHead className="w-8">{selectAll}</TableHead>}
              {table.getHeaderGroups()[0]!.headers.map((header) => {
                const col = byId.get(header.column.id)!;
                const sorted = header.column.getIsSorted();
                // 보이는 차례가 정렬보다 뒤처졌으면(읽는 중이거나 간격을 기다린다) 화살표 대신 같은 크기의 시계 —
                // 정렬됐다고 거짓말하지 않는다. 글은 읽어 주기에("곧 다시 정렬").
                const late = sorted !== false && calm.behind;
                const SortIcon = late
                  ? Clock3
                  : sorted === "asc"
                    ? ArrowUp
                    : sorted === "desc"
                      ? ArrowDown
                      : ArrowUpDown;
                return (
                  <TableHead
                    key={header.id}
                    className={cn(prio[col.priority ?? 1], col.numeric && "text-right")}
                    aria-sort={
                      !header.column.getCanSort()
                        ? undefined
                        : sorted === "asc"
                          ? "ascending"
                          : sorted === "desc"
                            ? "descending"
                            : "none"
                    }
                  >
                    {col.actions ? (
                      <span className="sr-only">{col.header}</span>
                    ) : header.column.getCanSort() ? (
                      <button
                        type="button"
                        className="inline-flex items-center gap-1"
                        onClick={header.column.getToggleSortingHandler()}
                      >
                        {col.header}
                        <SortIcon aria-hidden className={sorted ? "size-3" : "size-3 opacity-50"} />
                        {late && <span className="sr-only">{t("table.sortSoon")}</span>}
                      </button>
                    ) : (
                      col.header
                    )}
                  </TableHead>
                );
              })}
              {expandable && (
                <TableHead className={cn("w-8", expandClass)}>
                  <span className="sr-only">{t("table.more")}</span>
                </TableHead>
              )}
            </TableRow>
          </TableHeader>
          <TableBody ref={setAreaEl} tabIndex={-1} className="outline-none">
            {/* 고정 줄은 맨 위(맞는 줄이 없다는 문장보다도 위) */}
            {!loading && shown.filter((e) => e.pinned).map(tableRow)}
            {loading ? (
              <>
                <TableRow>
                  <TableCell colSpan={colSpan} className="p-0">
                    <span className="sr-only">{t("common.loading")}</span>
                  </TableCell>
                </TableRow>
                {[0, 1, 2, 3, 4].map((i) => (
                  <TableRow key={i} aria-hidden>
                    {Array.from({ length: colSpan }, (_, j) => (
                      <TableCell key={j}>
                        <Skeleton className="h-4 w-full max-w-32" />
                      </TableCell>
                    ))}
                  </TableRow>
                ))}
              </>
            ) : (
              rows.length === 0 &&
              // 묶음을 모두 접어 빈 것은 "없음"이 아니다
              (!groupOf || sortedRows.length === 0) && (
                <TableMessage colSpan={colSpan} query={props.query ?? NO_QUERY} empty={empty} />
              )
            )}
            {grouped(
              shown.filter((e) => !e.pinned),
              tableRow,
              (key) => (
                <TableRow
                  key={`group-${key}`}
                  data-group-row=""
                  className="bg-surface-1 hover:bg-surface-1"
                >
                  <TableCell colSpan={colSpan} className="py-1">
                    {groupButton(key)}
                  </TableCell>
                </TableRow>
              ),
            )}
          </TableBody>
          {props.footer && !loading && (
            <TableFooter data-slot="table-footer">
              <TableRow className="hover:bg-transparent">
                {selectable && <TableCell />}
                {visible.map((c, i) => (
                  <TableCell
                    key={c.id}
                    className={cn(
                      "font-medium",
                      prio[c.priority ?? 1],
                      c.numeric && "text-right tabular-nums",
                    )}
                  >
                    {i === 0 ? props.footer!.label : props.footer!.cells[c.id]}
                  </TableCell>
                ))}
                {expandable && <TableCell className={expandClass} />}
              </TableRow>
            </TableFooter>
          )}
        </Table>
      )}
      {phone && props.footer?.phone && !loading && props.footer.phone}
      {paging && (
        <Pager
          page={paged.page}
          pageCount={paged.pageCount}
          setPage={paged.setPage}
          pageSize={pageSize}
          total={sortedRows.length}
        />
      )}
      {props.peek && !docked && (
        <Sheet open={peekOpen && activeRow !== undefined} onOpenChange={setPeekOpen}>
          <SheetContent data-peek="" className="overflow-y-auto">
            {activeRow !== undefined && props.peek(activeRow)}
          </SheetContent>
        </Sheet>
      )}
    </div>
  );
  // 옆 상세 판(계획 110-5): 목록 오른쪽에 붙는다(목록은 남은 폭)
  return docked && docRow !== undefined ? (
    <DockedTable
      table={body}
      panel={<DockPanel onClose={closePeek}>{props.peek!(docRow)}</DockPanel>}
    />
  ) : (
    body
  );
}

/** 목록과 그 오른쪽의 상세 판(폭은 끌어 바꾼다) */
function DockedTable({ table, panel }: { table: ReactNode; panel: ReactNode }) {
  const side = useSideColumn("peek", { gap: 16, className: "flex" });
  return (
    <div
      className="relative grid grid-cols-[minmax(0,1fr)_var(--side-w,var(--side))] items-start gap-4 [--side:23rem]"
      style={side.style}
    >
      {table}
      {side.edge}
      {panel}
    </div>
  );
}
