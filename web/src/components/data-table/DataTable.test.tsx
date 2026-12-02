import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { type Column, DataTable, fitRows } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";

interface Row {
  id: string;
  name: string;
  size: number;
  kind: string;
}

const ROWS: Row[] = [
  { id: "1", name: "alpha", size: 3, kind: "a" },
  { id: "2", name: "beta", size: 1, kind: "b" },
  { id: "3", name: "gamma", size: 4, kind: "a" },
  { id: "4", name: "delta", size: 2, kind: "b" },
];

const COLUMNS: Column<Row>[] = [
  { id: "name", header: "Name", value: (r) => r.name, cell: (r) => r.name },
  { id: "size", header: "Size", value: (r) => r.size, cell: (r) => `${r.size} GiB`, priority: 2 },
  { id: "kind", header: "Kind", cell: (r) => r.kind, priority: 3 },
];

function Harness({
  rows = ROWS,
  pending = false,
  error,
  emptyState,
}: {
  rows?: Row[];
  pending?: boolean;
  error?: Error;
  emptyState?: React.ReactNode;
}) {
  const state = useTableState("demo", ["kind"]);
  return (
    <>
      <h1 id="demo-title">Demo</h1>
      <DataTable
        id="demo"
        rows={rows}
        columns={COLUMNS}
        rowId={(r) => r.id}
        rowName={(r) => r.name}
        query={{ isPending: pending, isError: error !== undefined, error }}
        empty="Nothing."
        emptyState={emptyState}
        labelledBy="demo-title"
        state={state}
        search={(r) => r.name}
        filters={[
          {
            id: "kind",
            label: "Kind",
            options: [
              { value: "a", label: "A" },
              { value: "b", label: "B" },
            ],
            test: (r, value) => r.kind === value,
          },
        ]}
        views={[{ name: "Only A", query: "kind=a" }]}
        bulk={(chosen) => <span>bulk:{chosen.map((r) => r.name).join(",")}</span>}
        rowHref={(r) => `/demo/${r.name}`}
        peek={(r) => (
          <SheetHeader>
            <SheetTitle>{r.name}</SheetTitle>
            <SheetDescription>{r.size} GiB</SheetDescription>
          </SheetHeader>
        )}
        keys
      />
    </>
  );
}

const names = () =>
  within(screen.getByRole("table", { name: "Demo" }))
    .getAllByRole("row")
    .slice(1)
    .map((row) => within(row).getAllByRole("cell")[1]!.textContent);

beforeEach(() => mockLists({}));
afterEach(() => window.localStorage.clear());

it("keeps search, filter and sort in the address", async () => {
  const { router } = renderPage(<Harness />, { url: "/?q=a&sort=-size" });
  await screen.findByRole("table", { name: "Demo" });
  expect(names()).toEqual(["gamma", "alpha", "delta", "beta"]);
  expect(screen.getByRole("columnheader", { name: /Size/ })).toHaveAttribute(
    "aria-sort",
    "descending",
  );

  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "b");
  expect(names()).toEqual(["delta", "beta"]);
  expect(router.state.location.search).toBe("?q=a&sort=-size&kind=b");

  await userEvent.clear(screen.getByRole("textbox", { name: "Search" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Search" }), "del");
  expect(names()).toEqual(["delta"]);

  // 정렬을 바꾸면 주소와 마지막 정렬(`cols.demo`)에 남긴다.
  await userEvent.click(screen.getByRole("button", { name: /Name/ }));
  expect(router.state.location.search).toContain("sort=name");
  expect(JSON.parse(window.localStorage.getItem(`opl.${ADMIN.user}.cols.demo`)!)).toEqual({
    hidden: [],
    sort: "name",
  });
});

it("selects a range with Shift and drops rows a filter hides", async () => {
  renderPage(<Harness />);
  await screen.findByRole("table", { name: "Demo" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select alpha" }));
  const user = userEvent.setup();
  await user.keyboard("{Shift>}");
  await user.click(screen.getByRole("checkbox", { name: "Select gamma" }));
  await user.keyboard("{/Shift}");
  const bar = screen.getByRole("region", { name: "Bulk actions" });
  expect(bar).toHaveTextContent("3 selected");
  expect(bar).toHaveTextContent("bulk:alpha,beta,gamma");
  expect(screen.getByRole("checkbox", { name: "Select all" })).toBePartiallyChecked();

  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "a");
  expect(screen.getByRole("region", { name: "Bulk actions" })).toHaveTextContent(
    "bulk:alpha,gamma",
  );
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "");
  // 가려졌던 beta는 다시 보여도 고른 채가 아니다.
  expect(screen.getByRole("checkbox", { name: "Select beta" })).not.toBeChecked();

  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  expect(screen.getByRole("region", { name: "Bulk actions" })).toHaveTextContent("4 selected");
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  expect(screen.queryByRole("region", { name: "Bulk actions" })).not.toBeInTheDocument();
});

it("keeps the Shift anchor on the same row after the order changes", async () => {
  const { router } = renderPage(<Harness />);
  await screen.findByRole("table", { name: "Demo" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select alpha" }));
  // 다시 정렬하면 alpha는 둘째 행이다(gamma, alpha, delta, beta).
  await act(() => router.navigate("/?sort=-size"));
  expect(names()).toEqual(["gamma", "alpha", "delta", "beta"]);
  const user = userEvent.setup();
  await user.keyboard("{Shift>}");
  await user.click(screen.getByRole("checkbox", { name: "Select delta" }));
  await user.keyboard("{/Shift}");
  // 첫 행(gamma)이 아니라 alpha부터 delta까지다.
  expect(screen.getByRole("region", { name: "Bulk actions" })).toHaveTextContent(
    "bulk:alpha,delta",
  );

  // 기준 행이 거름으로 사라지면 Shift도 그 행 하나만 바꾼다.
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "b");
  await user.keyboard("{Shift>}");
  await user.click(screen.getByRole("checkbox", { name: "Select beta" }));
  await user.keyboard("{/Shift}");
  expect(screen.getByRole("region", { name: "Bulk actions" })).toHaveTextContent("bulk:delta,beta");
});

it("moves, selects, peeks and opens rows from the keyboard", async () => {
  const { router } = renderPage(<Harness />);
  await screen.findByRole("table", { name: "Demo" });
  await userEvent.keyboard("j");
  expect(document.activeElement).toHaveTextContent("alpha");
  await userEvent.keyboard("jj");
  await userEvent.keyboard("k");
  expect(document.activeElement).toHaveTextContent("beta");
  await userEvent.keyboard("x");
  expect(screen.getByRole("checkbox", { name: "Select beta" })).toBeChecked();

  // Space는 미리 보기를 열고, 열린 채 j/k로 행을 옮기면 내용이 바뀐다.
  await userEvent.keyboard(" ");
  const peek = await screen.findByRole("dialog", { name: "beta" });
  expect(peek).toHaveTextContent("1 GiB");
  await userEvent.keyboard("j");
  expect(await screen.findByRole("dialog", { name: "gamma" })).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

  await userEvent.keyboard("{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/demo/gamma"));
});

it("reads j and x by the physical key in Korean input mode", async () => {
  renderPage(<Harness />);
  await screen.findByRole("table", { name: "Demo" });
  fireEvent.keyDown(document.body, { key: "ㅓ", code: "KeyJ" });
  expect(document.activeElement).toHaveTextContent("alpha");
  fireEvent.keyDown(document.activeElement!, { key: "ㅌ", code: "KeyX" });
  expect(screen.getByRole("checkbox", { name: "Select alpha" })).toBeChecked();
});

it("opens the peek from the eye button", async () => {
  renderPage(<Harness />);
  await screen.findByRole("table", { name: "Demo" });
  await userEvent.click(screen.getByRole("button", { name: "Preview delta" }));
  const peek = await screen.findByRole("dialog", { name: "delta" });
  await expectNoAxeViolations(peek, { disable: ["region"] });
});

it("saves, applies and deletes views", async () => {
  const { router } = renderPage(<Harness />, { url: "/?q=al" });
  await screen.findByRole("table", { name: "Demo" });
  await userEvent.click(screen.getByRole("button", { name: "Views" }));
  await userEvent.type(screen.getByLabelText("View name"), "Mine");
  await userEvent.click(screen.getByRole("button", { name: "Save view" }));
  expect(JSON.parse(window.localStorage.getItem(`opl.${ADMIN.user}.views.demo`)!)).toEqual([
    { name: "Mine", query: "q=al" },
  ]);
  expect(screen.getByRole("button", { name: "Mine" })).toHaveAttribute("aria-pressed", "true");

  await userEvent.click(screen.getByRole("button", { name: "Only A" }));
  expect(router.state.location.search).toBe("?kind=a");
  expect(names()).toEqual(["alpha", "gamma"]);
  await userEvent.click(screen.getByRole("button", { name: "All" }));
  expect(names()).toHaveLength(4);

  await userEvent.click(screen.getByRole("button", { name: "Delete view Mine" }));
  expect(screen.queryByRole("button", { name: "Mine" })).not.toBeInTheDocument();
  expect(JSON.parse(window.localStorage.getItem(`opl.${ADMIN.user}.views.demo`)!)).toEqual([]);
  // 10초 동안 되돌린다.
  expect(await screen.findByText("View Mine deleted.")).toBeInTheDocument();
  // sonner 단추는 pointer capture를 쓰므로(jsdom에 없음) 클릭만 보낸다.
  fireEvent.click(screen.getByRole("button", { name: "Undo" }));
  expect(JSON.parse(window.localStorage.getItem(`opl.${ADMIN.user}.views.demo`)!)).toEqual([
    { name: "Mine", query: "q=al" },
  ]);
});

it("hides chosen columns and narrow-screen columns by priority", async () => {
  renderPage(<Harness />);
  await screen.findByRole("table", { name: "Demo" });
  expect(screen.getByRole("columnheader", { name: /Size/ })).toHaveClass("max-lg:hidden");
  expect(screen.getByRole("columnheader", { name: "Kind" })).toHaveClass("max-xl:hidden");
  await userEvent.click(screen.getByRole("button", { name: "Columns" }));
  await userEvent.click(screen.getByRole("checkbox", { name: "Size" }));
  expect(screen.queryByRole("columnheader", { name: /Size/ })).not.toBeInTheDocument();
  expect(JSON.parse(window.localStorage.getItem(`opl.${ADMIN.user}.cols.demo`)!)).toEqual({
    hidden: ["size"],
  });
});

it("shows skeleton rows while the first read is pending", async () => {
  renderPage(<Harness rows={[]} pending />);
  const table = await screen.findByRole("table", { name: "Demo" });
  expect(within(table).getByText("Loading…")).toBeInTheDocument();
  expect(table.querySelectorAll("[data-slot=skeleton]").length).toBeGreaterThan(0);
});

it("draws cards on a phone", async () => {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(max-width: 767px)",
  })) as typeof window.matchMedia;
  try {
    const { container } = renderPage(<Harness />);
    const list = await screen.findByRole("list", { name: "Demo" });
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    const cards = within(list).getAllByRole("listitem");
    expect(cards).toHaveLength(4);
    // 우선순위 1이 아닌 열(크기·종류)은 카드에 넣지 않는다.
    expect(cards[0]).toHaveTextContent("alpha");
    expect(cards[0]).not.toHaveTextContent("3 GiB");
    expect(within(cards[0]!).getByRole("button", { name: "Preview alpha" })).toBeInTheDocument();
    await expectNoAxeViolations(container, { disable: ["region"] });
  } finally {
    window.matchMedia = original;
  }
});

it("says why the list failed on a phone, like the table does", async () => {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(max-width: 767px)",
  })) as typeof window.matchMedia;
  try {
    renderPage(<Harness rows={[]} error={new Error("watch failed")} />);
    const list = await screen.findByRole("list", { name: "Demo" });
    expect(list).toHaveTextContent("watch failed");
    expect(list).not.toHaveTextContent("Nothing.");
  } finally {
    window.matchMedia = original;
  }
});

it("has no accessibility violations with rows selected", async () => {
  const { container } = renderPage(<Harness />);
  await screen.findByRole("table", { name: "Demo" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select alpha" }));
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("shows the empty state for an empty list and a no-match line for a filtered one (plan 77-4)", async () => {
  const { unmount } = renderPage(<Harness rows={[]} emptyState={<p>No demos yet.</p>} />);
  expect(await screen.findByText("No demos yet.")).toBeInTheDocument();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  unmount();
  renderPage(<Harness emptyState={<p>No demos yet.</p>} />, { url: "/?q=zzz" });
  expect(await screen.findByText("Nothing matches the search or filter.")).toBeInTheDocument();
  expect(screen.queryByText("No demos yet.")).not.toBeInTheDocument();
});

it("shows the columns a narrow screen hides in an expanded row (plan 77-6)", async () => {
  const { container } = renderPage(<Harness />);
  const table = await screen.findByRole("table", { name: "Demo" });
  const toggle = within(table).getByRole("button", { name: "Show details for alpha" });
  // 가장 늦게 숨는 열(종류, 1280px 밑)에 맞춰 단추도 그 폭에서만 보인다.
  expect(toggle.closest("td")).toHaveClass("xl:hidden");
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  await userEvent.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  const detail = document.getElementById(toggle.getAttribute("aria-controls")!)!;
  expect(within(detail).getByText("Size").closest("div")).toHaveClass("lg:hidden");
  expect(within(detail).getByText("Kind").closest("div")).toHaveClass("xl:hidden");
  expect(detail).toHaveTextContent("3 GiB");
  await expectNoAxeViolations(container, { disable: ["region"] });
  await userEvent.click(toggle);
  expect(document.getElementById(toggle.getAttribute("aria-controls")!)).toBeNull();
});

it("keeps detail-only columns out of the table and in the expanded row", async () => {
  const columns: Column<Row>[] = [
    { id: "name", header: "Name", cell: (r) => r.name },
    { id: "kind", header: "Kind", cell: (r) => `kind ${r.kind}`, priority: 4 },
  ];
  renderPage(
    <DataTable
      id="d4"
      rows={ROWS}
      columns={columns}
      rowId={(r) => r.id}
      rowName={(r) => r.name}
      empty="-"
    />,
  );
  expect(await screen.findByRole("columnheader", { name: "Kind" })).toHaveClass("hidden");
  const toggle = screen.getByRole("button", { name: "Show details for beta" });
  expect(toggle.closest("td")).not.toHaveClass("xl:hidden");
  await userEvent.click(toggle);
  const detail = document.getElementById(toggle.getAttribute("aria-controls")!)!;
  expect(within(detail).getByText("kind b").closest("div")).not.toHaveClass("hidden");
  // 열 메뉴는 이 열이 펼침에만 보인다고 알린다.
  await userEvent.click(screen.getByRole("button", { name: "Columns" }));
  expect(await screen.findByLabelText("Kind (only under Details)")).toBeChecked();
});

it("splits a long list into pages and keeps selections from other pages", async () => {
  const many: Row[] = Array.from({ length: 7 }, (_, i) => ({
    id: String(i),
    name: `vm-${i}`,
    size: i,
    kind: "a",
  }));
  const columns: Column<Row>[] = [{ id: "name", header: "Name", cell: (r) => r.name }];
  renderPage(
    <DataTable
      id="paged"
      rows={many}
      columns={columns}
      rowId={(r) => r.id}
      rowName={(r) => r.name}
      empty="-"
      pageSize={3}
      bulk={(chosen) => <span>bulk:{chosen.map((r) => r.name).join(",")}</span>}
    />,
  );
  const table = await screen.findByRole("table");
  expect(within(table).getAllByRole("row")).toHaveLength(4);
  expect(screen.getByRole("navigation", { name: "Pages" })).toHaveTextContent("1–3 of 7");
  await userEvent.click(screen.getByRole("checkbox", { name: "Select vm-0" }));
  await userEvent.click(screen.getByRole("button", { name: "Next" }));
  expect(within(table).getByText("vm-3")).toBeInTheDocument();
  expect(within(table).queryByText("vm-0")).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  expect(screen.getByText("bulk:vm-0,vm-3,vm-4,vm-5")).toBeInTheDocument();
});

describe("plan 85 list rules", () => {
  const many = (n: number): Row[] =>
    Array.from({ length: n }, (_, i) => ({
      id: String(i),
      name: `row-${String(i).padStart(2, "0")}`,
      size: i,
      kind: "a",
    }));

  function Fit({
    rows,
    pinned,
    bulk = false,
    onPageRows,
  }: {
    rows: Row[];
    pinned?: Row[];
    bulk?: boolean;
    onPageRows?(rows: readonly Row[]): void;
  }) {
    const state = useTableState("fit");
    return (
      <DataTable
        id="fit"
        label="Fit"
        pinned={pinned}
        bulk={
          bulk ? (chosen) => <span>bulk:{chosen.map((r) => r.name).join(",")}</span> : undefined
        }
        onPageRows={onPageRows}
        rows={rows}
        columns={COLUMNS}
        rowId={(r) => r.id}
        empty="Nothing."
        state={state}
        search={(r) => r.name}
        pageSize="fit"
      />
    );
  }

  it("shows the search box only for lists longer than eight rows", async () => {
    const { unmount } = renderPage(<Fit rows={many(8)} />);
    await screen.findByRole("table", { name: "Fit" });
    expect(screen.queryByRole("textbox", { name: "Search" })).not.toBeInTheDocument();
    unmount();
    renderPage(<Fit rows={many(9)} />);
    await screen.findByRole("table", { name: "Fit" });
    expect(screen.getByRole("textbox", { name: "Search" })).toBeInTheDocument();
  });

  it("keeps the search box of a short list that is being searched, also while the text is cleared", async () => {
    renderPage(<Fit rows={many(4)} />, { url: "/?q=row-01" });
    await screen.findByRole("table", { name: "Fit" });
    const search = screen.getByRole("textbox", { name: "Search" });
    expect(search).toHaveValue("row-01");
    await userEvent.clear(search);
    await userEvent.type(screen.getByRole("textbox", { name: "Search" }), "row-03");
    expect(within(screen.getByRole("table", { name: "Fit" })).getAllByRole("row")).toHaveLength(2);
  });

  it("fits the page size to the window height, at least five rows", () => {
    // 1080px 창: 편안 18줄, 촘촘 23줄 — 스크롤 없이 한 화면
    expect(fitRows(1080, "comfortable")).toBe(18);
    expect(fitRows(1080, "compact")).toBe(23);
    expect(fitRows(900, "comfortable")).toBe(14);
    expect(fitRows(400, "comfortable")).toBe(5);
    // 여러 줄 칸이 있는 표는 어림 줄 높이를, 탭·동작 줄이 더 있는 화면은 표 밖 높이를 준다
    expect(fitRows(900, "comfortable", { rowHeight: 58, chrome: 420 })).toBe(8);
    expect(fitRows(900, "compact", { rowHeight: 58 })).toBe(9);
  });

  it("pages by the window height and offers paging above and below the table", async () => {
    const height = window.innerHeight;
    Object.defineProperty(window, "innerHeight", { value: 900, configurable: true });
    try {
      const { container } = renderPage(<Fit rows={many(30)} />);
      const table = await screen.findByRole("table", { name: "Fit" });
      // 머리 줄 + 14행
      expect(within(table).getAllByRole("row")).toHaveLength(15);
      const top = screen.getByRole("navigation", { name: "Pages, above the table" });
      const bottom = screen.getByRole("navigation", { name: "Pages" });
      expect(top).toHaveTextContent("1–14 of 30");
      expect(bottom).toHaveTextContent("1–14 of 30");
      expect(within(top).getByRole("button", { name: "Previous page" })).toHaveAttribute(
        "aria-disabled",
        "true",
      );
      await userEvent.click(within(top).getByRole("button", { name: "Next page" }));
      expect(bottom).toHaveTextContent("15–28 of 30");
      expect(within(table).getAllByRole("row")[1]).toHaveTextContent("row-14");
      await expectNoAxeViolations(container, { disable: ["region"] });

      // 창이 커지면 한 쪽에 더 든다
      Object.defineProperty(window, "innerHeight", { value: 1600, configurable: true });
      act(() => {
        window.dispatchEvent(new Event("resize"));
      });
      await waitFor(() =>
        expect(screen.queryByRole("navigation", { name: "Pages" })).not.toBeInTheDocument(),
      );
      expect(within(table).getAllByRole("row")).toHaveLength(31);
    } finally {
      Object.defineProperty(window, "innerHeight", { value: height, configurable: true });
    }
  });

  it("keeps the first visible row on its page when the page size changes", async () => {
    vi.stubGlobal("innerHeight", 900);
    try {
      renderPage(<Fit rows={many(60)} />);
      const table = await screen.findByRole("table", { name: "Fit" });
      const first = () => within(table).getAllByRole("row")[1]!.textContent;
      // 14줄씩: 3쪽은 row-28부터
      await userEvent.click(screen.getAllByRole("button", { name: "Next page" })[0]!);
      await userEvent.click(screen.getAllByRole("button", { name: "Next page" })[0]!);
      expect(first()).toContain("row-28");
      // 창이 작아져 한 쪽이 10줄이 되면 row-28이 든 쪽(row-20~29)으로 간다 — 1쪽이나 다른 줄로 튀지 않는다
      vi.stubGlobal("innerHeight", 740);
      act(() => {
        window.dispatchEvent(new Event("resize"));
      });
      await waitFor(() => expect(within(table).getAllByRole("row")).toHaveLength(11));
      expect(first()).toContain("row-20");
      expect(screen.getByRole("navigation", { name: "Pages" })).toHaveTextContent("21–30 of 60");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("does not render again while a resize leaves the row count unchanged", async () => {
    vi.stubGlobal("innerHeight", 900);
    try {
      const renders = vi.fn();
      function Counting() {
        renders();
        return <Fit rows={many(30)} />;
      }
      // 줄 수는 표 안의 상태다 — 바깥(화면)은 다시 그리지 않고, 표도 줄 수가 같으면 그대로다
      const cell = vi.fn((r: Row) => r.name);
      function Probe() {
        const state = useTableState("probe");
        return (
          <DataTable
            id="probe"
            label="Probe"
            rows={ROWS}
            columns={[{ id: "name", header: "Name", cell }]}
            rowId={(r) => r.id}
            empty="Nothing."
            state={state}
            pageSize="fit"
          />
        );
      }
      renderPage(
        <>
          <Counting />
          <Probe />
        </>,
      );
      await screen.findByRole("table", { name: "Probe" });
      const before = cell.mock.calls.length;
      for (const height of [901, 905, 910, 915]) {
        vi.stubGlobal("innerHeight", height);
        act(() => {
          window.dispatchEvent(new Event("resize"));
        });
      }
      expect(cell.mock.calls.length).toBe(before);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  describe("pinned rows", () => {
    const PIN: Row[] = [{ id: "pin", name: "zz-builtin", size: 99, kind: "a" }];
    const order = () =>
      within(screen.getByRole("table", { name: "Fit" }))
        .getAllByRole("row")
        .slice(1)
        .map(
          (row) =>
            within(row)
              .getAllByRole("cell")
              .find((c) => c.textContent)!.textContent,
        );

    it("stay on top through sorting, searching and paging", async () => {
      vi.stubGlobal("innerHeight", 900);
      try {
        const { router } = renderPage(<Fit rows={many(20)} pinned={PIN} />);
        await screen.findByRole("table", { name: "Fit" });
        // 고정 줄 + 한 쪽 14줄(고정 줄은 쪽 크기에 들지 않는다)
        expect(order()).toHaveLength(15);
        expect(order()[0]).toBe("zz-builtin");
        expect(screen.getByRole("navigation", { name: "Pages" })).toHaveTextContent("1–14 of 20");
        // 이름 내림차순이어도("zz-…"가 맨 앞일 정렬이든 아니든) 고정 줄은 제자리, 그 아래만 정렬된다
        await userEvent.click(screen.getByRole("button", { name: /^Name/ }));
        expect(order().slice(0, 2)).toEqual(["zz-builtin", "row-00"]);
        await userEvent.click(screen.getByRole("button", { name: /^Name/ }));
        expect(router.state.location.search).toBe("?sort=-name");
        expect(order().slice(0, 2)).toEqual(["zz-builtin", "row-19"]);
        // 다음 쪽에도 있다
        await userEvent.click(screen.getByRole("button", { name: "Next" }));
        expect(order()[0]).toBe("zz-builtin");
        expect(order()).toHaveLength(7);
        // 찾기에 맞지 않아도 남는다
        await userEvent.type(screen.getByRole("textbox", { name: "Search" }), "row-07");
        expect(order()).toEqual(["zz-builtin", "row-07"]);
        await userEvent.clear(screen.getByRole("textbox", { name: "Search" }));
        await userEvent.type(screen.getByRole("textbox", { name: "Search" }), "nothing-like-this");
        expect(order()[0]).toBe("zz-builtin");
        expect(screen.getByText("Nothing matches the search or filter.")).toBeInTheDocument();
      } finally {
        vi.unstubAllGlobals();
      }
    });

    it("are left out of selection, the page callback and the search threshold", async () => {
      const onPageRows = vi.fn();
      renderPage(<Fit rows={many(8)} pinned={PIN} bulk onPageRows={onPageRows} />);
      const table = await screen.findByRole("table", { name: "Fit" });
      // 줄 8개 + 고정 줄 하나: 찾기 칸은 아직 없다(고정 줄은 세지 않는다)
      expect(screen.queryByRole("textbox", { name: "Search" })).not.toBeInTheDocument();
      const pinned = within(table).getAllByRole("row")[1]!;
      expect(pinned).toHaveAttribute("data-pinned");
      expect(within(pinned).queryByRole("checkbox")).not.toBeInTheDocument();
      await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
      expect(screen.getByText("8 selected")).toBeInTheDocument();
      expect(screen.getByText(/^bulk:/)).not.toHaveTextContent("zz-builtin");
      expect(onPageRows.mock.calls.at(-1)![0].map((r: Row) => r.name)).not.toContain("zz-builtin");
      // 줄이 하나도 없으면 고정 줄이 있어도 빈 목록이다
    });

    it("show as the first card on a phone, without a checkbox", async () => {
      const matchMedia = window.matchMedia;
      window.matchMedia = ((query: string) => ({
        ...matchMedia(query),
        matches: query.includes("max-width: 767px"),
      })) as typeof window.matchMedia;
      try {
        renderPage(<Fit rows={many(3)} pinned={PIN} bulk />);
        const list = await screen.findByRole("list", { name: "Fit" });
        const cards = within(list).getAllByRole("listitem");
        expect(cards).toHaveLength(4);
        expect(cards[0]).toHaveTextContent("zz-builtin");
        expect(within(cards[0]!).queryByRole("checkbox")).not.toBeInTheDocument();
        expect(within(cards[1]!).getByRole("checkbox")).toBeInTheDocument();
      } finally {
        window.matchMedia = matchMedia;
      }
    });
  });

  it("has no paging row when everything fits on one page", async () => {
    renderPage(<Fit rows={many(9)} />);
    await screen.findByRole("table", { name: "Fit" });
    expect(screen.queryByRole("navigation", { name: /Pages/ })).not.toBeInTheDocument();
  });
});
