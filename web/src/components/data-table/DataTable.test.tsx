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

  function Fit({ rows }: { rows: Row[] }) {
    const state = useTableState("fit");
    return (
      <DataTable
        id="fit"
        label="Fit"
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

  it("fits the page size to the window height, at least ten rows", () => {
    // 1080px 창: 편안 18줄, 촘촘 23줄 — 스크롤 없이 한 화면
    expect(fitRows(1080, "comfortable")).toBe(18);
    expect(fitRows(1080, "compact")).toBe(23);
    expect(fitRows(900, "comfortable")).toBe(14);
    expect(fitRows(400, "comfortable")).toBe(10);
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

  it("has no paging row when everything fits on one page", async () => {
    renderPage(<Fit rows={many(9)} />);
    await screen.findByRole("table", { name: "Fit" });
    expect(screen.queryByRole("navigation", { name: /Pages/ })).not.toBeInTheDocument();
  });
});
