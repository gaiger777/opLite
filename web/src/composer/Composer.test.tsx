import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { SetupModeProvider } from "@/components/setupMode";
import { ChoiceCards, ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { readCreated } from "@/composer/recent";
import { COMPOSER_STYLE } from "@/composer/style";
import type { ComposerSpec, CreateCtx, Created, PickerProps } from "@/composer/types";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { ADMIN, renderPage } from "@/test/render";

// 시험용 흐름: 풀 꼴(종류 카드·이름 작은 폼·노드 여럿 고르기·크기 목록) — 종류 → 이름 선
interface Pool {
  kind: string;
  name: string;
  nodes: string[];
  size: string;
}
interface World {
  nodes: string[];
}
type Req = { kind: string; name: string; nodes: string[]; size_gib: number; secret: string };

const SIZES = ["8", "16", "32", "64", "128", "256", "512", "1024"];

function NameForm({ v, choose: done }: PickerProps<Pool, World>) {
  const [name, setName] = useState(v.name);
  return (
    <PickerForm onApply={() => done({ ...v, name })}>
      <label>
        Pool name
        <input id="cx-f-name" value={name} onChange={(e) => setName(e.target.value)} />
      </label>
    </PickerForm>
  );
}

function spec(
  submit = vi.fn(async (r: Req): Promise<Created> => ({ name: r.name, href: `/pools/${r.name}` })),
) {
  const s: ComposerSpec<Pool, Req, World> = {
    id: "pool",
    opens: true,
    title: () => "New pool",
    initial: (ctx) => ({ kind: "", name: "", nodes: ctx.world.nodes, size: "32" }),
    links: [{ from: "kind", to: "name" }],
    panels: [
      {
        id: "kind",
        title: "Kind",
        required: true,
        at: { col: 1, row: 1 },
        summary: (v) => (v.kind ? v.kind.toUpperCase() : ""),
        wide: true,
        picker: ({ v, choose: done }) => (
          <ChoiceCards
            label="Kind"
            choices={["nfs", "lvm", "zfs"].map((k) => ({
              id: k,
              label: k.toUpperCase(),
              description: `${k} pool`,
              current: v.kind === k,
              onChoose: () => done({ ...v, kind: k }),
            }))}
          />
        ),
      },
      {
        id: "name",
        title: "Name",
        required: true,
        at: { col: 2, row: 1 },
        summary: (v) => v.name,
        picker: (p) => <NameForm {...p} />,
      },
      {
        id: "nodes",
        title: "Nodes",
        at: { col: 1, row: 2, span: 2 },
        summary: (v) => v.nodes.join(", "),
        auto: (v, ctx) => (v.nodes.length === ctx.world.nodes.length ? "every node" : null),
        picker: ({ v, ctx, set }) => (
          <MultiPick
            label="Nodes"
            items={ctx.world.nodes.map((n) => ({ id: n, label: n }))}
            value={v.nodes}
            onChange={(nodes) => set({ ...v, nodes })}
          />
        ),
      },
      {
        id: "size",
        title: "Size",
        at: { col: 1, row: 3 },
        summary: (v) => `${v.size} GiB`,
        picker: ({ v, choose: done }) => (
          <ChoiceList
            label="Sizes"
            choices={SIZES.map((x) => ({
              id: x,
              label: `${x} GiB`,
              current: v.size === x,
              onChoose: () => done({ ...v, size: x }),
            }))}
          />
        ),
      },
    ],
    problems: (v) => [
      ...(v.name === ""
        ? [
            {
              at: "name",
              key: "composer.panel.state.empty",
              level: "error" as const,
              source: "browser" as const,
              field: "cx-f-name",
            },
          ]
        : []),
      ...(v.nodes.length === 0
        ? [
            {
              at: "nodes",
              key: "composer.panel.state.warn",
              level: "warn" as const,
              source: "browser" as const,
            },
          ]
        : []),
    ],
    request: (v) => ({ ...v, size_gib: Number(v.size), secret: "hunter2" }),
    mask: (r) => ({ ...r, secret: "***" }),
    submit: (r) => submit(r),
    sentence: (v) => `${v.kind || "?"} pool ${v.name || "?"} on ${v.nodes.length} nodes`,
  };
  return { spec: s, submit };
}

const ctx: CreateCtx<World> = {
  world: { nodes: ["node-a", "node-b"] },
  perms: { has: () => true },
  folder: "",
  ready: true,
};

function open(as: "page" | "sheet" = "page", s = spec()) {
  const view = renderPage(<Composer spec={s.spec} ctx={ctx} as={as} listHref="/pools" />, {
    path: "/pools/-new",
  });
  return { ...view, submit: s.submit };
}

const panel = (name: string) => screen.getByRole("group", { name: new RegExp(`^${name}`) });
const user = () => userEvent.setup();

beforeEach(() => localStorage.clear());

describe("panels", () => {
  it("shows required, auto and set states, and glows the changed panel", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    expect(within(panel("Kind")).getByText("Required")).toBeInTheDocument();
    expect(within(panel("Name")).getByText("Required")).toBeInTheDocument();
    // 자동: 이유는 말풍선·화면 읽기에
    const auto = within(panel("Nodes")).getByText("Auto");
    expect(auto).toHaveAttribute("title", "every node");
    expect(auto).toHaveTextContent("(every node)");
    // 손대지 않은 기본값은 칩 없이(중립) — "고름"은 사람이 고친 뒤
    expect(within(panel("Size")).queryByText("Set")).toBeNull();
    expect(panel("Size").querySelector(".cx-state")).toBeNull();
    expect(screen.getByText("Required left: 2")).toBeInTheDocument();

    const dialog = await openPanel(u, "Kind");
    expect(panel("Kind")).toHaveAttribute("data-open");
    await choose(u, dialog, "NFS");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(within(panel("Kind")).getByText("Set")).toBeInTheDocument();
    expect(panel("Kind")).toHaveAttribute("data-flash");
    // 알림 줄
    expect(screen.getByRole("status")).toHaveTextContent("Kind: NFS");
    expect(screen.getByText("Required left: 1")).toBeInTheDocument();
    // 빛남은 잠깐
    await waitFor(() => expect(panel("Kind")).not.toHaveAttribute("data-flash"), {
      timeout: 2500,
    });
  });

  it("animates only without reduced motion (the glow falls back to the border)", () => {
    const [, motion] = COMPOSER_STYLE.split("@media(prefers-reduced-motion:no-preference)");
    expect(motion).toContain(".cx-panel[data-flash]{animation:cx-flash");
    expect(COMPOSER_STYLE.split("@media(prefers-reduced-motion")[0]).not.toContain("animation");
    expect(COMPOSER_STYLE).toContain(
      "@media(prefers-reduced-motion:reduce){.cx-panel,.cx-hit,.cx-add,.cx-chev{transition:none}}",
    );
    // 빛남의 테두리·바탕은 움직임과 따로
    expect(COMPOSER_STYLE).toMatch(/\n\.cx-panel\[data-flash\]\{border-color:var\(--brand\)/);
  });

  it("shows a panel's problems on it and marks the worst level", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    const dialog = await openPanel(u, "Nodes");
    await u.click(within(dialog).getByRole("option", { name: "node-a" }));
    await u.click(within(dialog).getByRole("option", { name: "node-b" }));
    await u.keyboard("{Escape}");
    expect(panel("Nodes")).toHaveAttribute("data-level", "warn");
    expect(
      within(panel("Nodes")).getByText("Warning", { selector: ".cx-state" }),
    ).toBeInTheDocument();
  });
});

describe("pickers", () => {
  it("moves with ↑↓ Home End and letters, goes back to search with /, picks with Enter and returns focus", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    const button = screen.getByRole("button", { name: /^Size/ });
    const dialog = await openPanel(u, "Size");
    const search = within(dialog).getByRole("searchbox", { name: "Search Sizes" });
    await waitFor(() => expect(search).toHaveFocus());
    const options = within(dialog).getAllByRole("option");
    await u.keyboard("{ArrowDown}");
    expect(options[0]).toHaveFocus();
    await u.keyboard("{ArrowDown}{ArrowDown}");
    expect(options[2]).toHaveFocus();
    await u.keyboard("{ArrowUp}");
    expect(options[1]).toHaveFocus();
    await u.keyboard("{End}");
    expect(options[7]).toHaveFocus();
    await u.keyboard("{Home}");
    expect(options[0]).toHaveFocus();
    // 글자 먼저 치기: "1" → 16, 거듭 "1" → 128, 이어 친 "25" → 256
    await u.keyboard("1");
    expect(options[1]).toHaveFocus();
    await u.keyboard("1");
    expect(options[4]).toHaveFocus();
    await u.keyboard("{Home}25");
    expect(options[5]).toHaveFocus();
    await u.keyboard("/");
    expect(search).toHaveFocus();
    await u.keyboard("{ArrowDown}{ArrowDown}{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(button).toHaveAccessibleName("Size: 16 GiB");
    await waitFor(() => expect(button).toHaveFocus());
  });

  it("closes with Esc and returns focus to the panel", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    const button = screen.getByRole("button", { name: /^Kind/ });
    const dialog = await openPanel(u, "Kind");
    // 카드: ←→도
    const cards = within(dialog).getAllByRole("option");
    await waitFor(() => expect(cards[0]).toHaveFocus());
    await u.keyboard("{ArrowRight}");
    expect(cards[1]).toHaveFocus();
    await u.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(button).toHaveFocus();
    expect(within(panel("Kind")).getByText("Required")).toBeInTheDocument();
  });

  it("applies a small form with Enter", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    const dialog = await openPanel(u, "Name");
    await fillIn(u, "Pool name", "fast", dialog);
    await u.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: fast");
  });

  it("keeps one picker open at a time (Next moves to the next empty panel)", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    const dialog = await openPanel(u, "Size");
    await u.click(within(dialog).getByRole("button", { name: "Next ▸" }));
    await screen.findByRole("dialog", { name: "Kind" });
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    // 다른 패널을 누르면 앞 창은 닫힘
    await u.click(screen.getByRole("button", { name: /^Name/ }));
    await screen.findByRole("dialog", { name: "Name" });
    await waitFor(() => expect(screen.getAllByRole("dialog")).toHaveLength(1));
  });

  it("opens as a bottom sheet on a phone", async () => {
    vi.spyOn(window, "matchMedia").mockImplementation(
      (query: string) =>
        ({
          matches: query.includes("max-width"),
          media: query,
          addEventListener: () => {},
          removeEventListener: () => {},
        }) as unknown as MediaQueryList,
    );
    const u = user();
    open();
    await screen.findByText("New pool");
    const dialog = await openPanel(u, "Kind");
    expect(dialog).toHaveClass("cx-sheet");
    expect(dialog).toHaveAttribute("data-side", "bottom");
    await choose(u, dialog, "LVM");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Kind" })).toBeNull());
    vi.restoreAllMocks();
  });

  it("keeps the popover inside the composer drawer's focus trap", async () => {
    const u = user();
    open("sheet");
    const drawer = await screen.findByRole("dialog", { name: "New pool" });
    const dialog = await openPanel(u, "Size");
    expect(drawer).toContainElement(dialog);
    await waitFor(() => expect(within(dialog).getByRole("searchbox")).toHaveFocus());
    await u.keyboard("{ArrowDown}");
    expect(dialog).toContainElement(document.activeElement as HTMLElement);
    await u.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Size" })).toBeNull());
    // 서랍은 그대로
    expect(screen.getByRole("dialog", { name: "New pool" })).toBeInTheDocument();
  });
});

describe("create", () => {
  it("goes to the first problem instead of creating", async () => {
    const u = user();
    const { submit } = open();
    await screen.findByText("New pool");
    await create(u);
    const dialog = await screen.findByRole("dialog", { name: "Name" });
    await waitFor(() => expect(within(dialog).getByLabelText("Pool name")).toHaveFocus());
    expect(submit).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: /^Cannot create yet/ })).toBeInTheDocument();
  });

  it("keeps an empty required panel's problems for after Create is pressed", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    // 처음에는 "필수"일 뿐 — 빨갛지 않다
    expect(panel("Name")).not.toHaveAttribute("data-level");
    expect(within(panel("Name")).queryByText("Blocked")).toBeNull();
    await create(u);
    await screen.findByRole("dialog", { name: "Name" });
    expect(panel("Name")).toHaveAttribute("data-level", "error");
    expect(
      within(panel("Name")).getByText("Blocked", { selector: ".cx-state" }),
    ).toBeInTheDocument();
  });

  it("creates with ⌘Enter, sends the request as is, and opens what it made", async () => {
    const u = user();
    const { submit, router } = open();
    await screen.findByText("New pool");
    await choose(u, await openPanel(u, "Kind"), "ZFS");
    const dialog = await openPanel(u, "Name");
    await fillIn(u, "Pool name", "tank", dialog);
    await u.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await u.keyboard("{Meta>}{Enter}{/Meta}");
    await waitFor(() =>
      expect(submit).toHaveBeenCalledWith({
        kind: "zfs",
        name: "tank",
        nodes: ["node-a", "node-b"],
        size: "32",
        size_gib: 32,
        secret: "hunter2",
      }),
    );
    await waitFor(() => expect(router.state.location.pathname).toBe("/pools/tank"));
    // 만들기 판의 최근 만든 것에 남는다
    expect(readCreated(ADMIN.user)).toEqual([{ kind: "pool", key: "tank", name: "tank" }]);
  });

  it("starts again after creating when asked for another", async () => {
    const u = user();
    const { submit } = open();
    await screen.findByText("New pool");
    await choose(u, await openPanel(u, "Kind"), "LVM");
    await fillIn(u, "Pool name", "a", await openPanel(u, "Name"));
    await u.keyboard("{Enter}");
    await u.selectOptions(screen.getByLabelText("After creating"), "another");
    await create(u);
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Created a."));
    expect(within(panel("Kind")).getByText("Required")).toBeInTheDocument();
  });

  it("offers no open choice and goes back to the list when there is nothing to open", async () => {
    const u = user();
    const s = spec(vi.fn(async (r: Req): Promise<Created> => ({ name: r.name })));
    const { router } = open("page", { ...s, spec: { ...s.spec, opens: undefined } });
    await screen.findByText("New pool");
    const after = screen.getByLabelText("After creating");
    expect(after).toHaveValue("list");
    expect(within(after).queryByRole("option", { name: "Open it" })).toBeNull();
    expect(
      within(after)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["Create another", "Back to the list"]);
    await choose(u, await openPanel(u, "Kind"), "LVM");
    await fillIn(u, "Pool name", "a", await openPanel(u, "Name"));
    await u.keyboard("{Enter}");
    await create(u);
    await waitFor(() => expect(router.state.location.pathname).toBe("/pools"));
  });

  it("undoes with ⌘Z outside fields", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    await choose(u, await openPanel(u, "Kind"), "NFS");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: /^Kind/ })).toHaveAccessibleName("Kind: NFS");
    await u.keyboard("{Meta>}z{/Meta}");
    expect(screen.getByRole("button", { name: /^Kind/ })).toHaveAccessibleName("Kind: Choose…");
    expect(screen.getByRole("status")).toHaveTextContent("Undone.");
  });

  it("shows the masked request", async () => {
    const u = user();
    open();
    await screen.findByText("New pool");
    await u.click(screen.getByRole("button", { name: "View the request" }));
    const sheet = await screen.findByRole("dialog", { name: "View the request" });
    expect(within(sheet).getByText(/"secret": "\*\*\*"/)).toBeInTheDocument();
    expect(within(sheet).queryByRole("tablist")).toBeNull();
  });
});

describe("confirm and closing", () => {
  it("asks before sending and sends nothing when the answer is no", async () => {
    const u = user();
    const s = spec();
    const confirm = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    s.spec.confirm = confirm;
    open("page", s);
    await screen.findByText("New pool");
    await choose(u, await openPanel(u, "Kind"), "ZFS");
    await fillIn(u, "Pool name", "tank", await openPanel(u, "Name"));
    await u.keyboard("{Enter}");
    await create(u);
    await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
    expect(s.submit).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Create" })).toBeEnabled();
    await create(u);
    await waitFor(() => expect(s.submit).toHaveBeenCalledTimes(1));
    expect(confirm).toHaveBeenLastCalledWith(expect.objectContaining({ name: "tank" }), ctx);
  });

  it("asks before discarding a changed sheet and closes an unchanged one at once", async () => {
    const u = user();
    const onClose = vi.fn();
    const s = spec();
    renderPage(<Composer spec={s.spec} ctx={ctx} as="sheet" onClose={onClose} />, {
      path: "/pools",
    });
    await screen.findByRole("dialog", { name: "New pool" });
    await u.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
    await choose(u, await openPanel(u, "Kind"), "NFS");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Kind" })).toBeNull());
    await u.keyboard("{Escape}");
    const ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
    expect(onClose).toHaveBeenCalledTimes(1);
    await u.click(within(ask).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(2));
  });
});

describe("list view", () => {
  it("flattens every panel's picker into one form and remembers the choice", async () => {
    const u = user();
    const first = open();
    await screen.findByText("New pool");
    const toggle = screen.getByRole("button", { name: "View as a list" });
    expect(toggle).toHaveAttribute("aria-pressed", "false");
    await u.click(toggle);
    expect(toggle).toHaveAttribute("aria-pressed", "true");
    // 창 없이 펼쳐짐
    expect(screen.getByRole("listbox", { name: "Sizes" })).toBeInTheDocument();
    expect(screen.getByLabelText("Pool name")).toBeInTheDocument();
    await u.click(screen.getByRole("option", { name: /^LVM/ }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(panel("Kind")).getByText("Set")).toBeInTheDocument();
    expect(localStorage.getItem(`opl.${ADMIN.user}.composer.view`)).toBe("list");
    first.unmount();
    open();
    await screen.findByText("New pool");
    expect(screen.getByRole("button", { name: "View as a list" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    // 만들기 → 첫 문제 칸으로(창 없이)
    await create(u);
    await waitFor(() => expect(screen.getByLabelText("Pool name")).toHaveFocus());
  });
});

describe("server check", () => {
  it("waits, marks stale answers and reports failures without blocking", async () => {
    const run = vi.fn(async (body: { name: string }) => {
      if (body.name === "boom") {
        throw new Error("down");
      }
      return { problems: body.name === "taken" ? ["name"] : [] };
    });
    const s = spec();
    s.spec.serverCheck = {
      body: (v) => (v.name ? { name: v.name } : null),
      run: (b) => run(b as { name: string }),
      problems: (r) =>
        (r as { problems: string[] }).problems.map((at) => ({
          at,
          key: "composer.check.problems",
          values: { count: 1 },
          level: "warn" as const,
          source: "server" as const,
          message: "Name is taken",
        })),
    };
    const u = user();
    open("page", s as never);
    await screen.findByText("New pool");
    expect(screen.getByText(/runs when the browser finds no errors/)).toBeInTheDocument();
    await fillIn(u, "Pool name", "taken", await openPanel(u, "Name"));
    await u.keyboard("{Enter}");
    await waitFor(() => expect(run).toHaveBeenCalledTimes(1), { timeout: 2000 });
    await screen.findByText("Server check: 1 problem.");
    expect(within(panel("Name")).getByText("Name is taken")).toBeInTheDocument();
    // 값이 바뀌면 지난 답은 낡음(문제는 내려감)
    await fillIn(u, "Pool name", "boom", await openPanel(u, "Name"));
    await u.keyboard("{Enter}");
    expect(screen.getByText("Values changed; checking again.")).toBeInTheDocument();
    expect(within(panel("Name")).queryByText("Name is taken")).toBeNull();
    await screen.findByText(/Could not check with the server/, undefined, { timeout: 2000 });
    expect(screen.getByRole("button", { name: "Check again" })).toBeInTheDocument();
    // 막지 않음
    expect(screen.getByRole("button", { name: "Create" })).toBeEnabled();
  });
});

describe("accessibility", () => {
  it("has no axe violations, also with a picker open", async () => {
    const u = user();
    const { container } = open();
    await screen.findByText("New pool");
    await expectNoAxeViolations(container, { disable: ["region"] });
    await openPanel(u, "Size");
    await expectNoAxeViolations(document.body, { disable: ["region"] });
    await u.keyboard("{Escape}");
    await act(async () => {});
    await openPanel(u, "Nodes");
    await expectNoAxeViolations(document.body, { disable: ["region"] });
  });
});

describe("presets and add tiles", () => {
  it("fills values from a head preset (undoable) and never creates by itself", async () => {
    const u = user();
    const s = spec();
    s.spec.presets = [
      { id: "nfs", label: "NFS share", apply: (v) => ({ ...v, kind: "nfs", name: "share" }) },
    ];
    open("page", s);
    await screen.findByText("New pool");
    await u.selectOptions(screen.getByRole("combobox", { name: "Preset" }), "nfs");
    expect(screen.getByRole("button", { name: "Kind: NFS" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Name: share" })).toBeInTheDocument();
    // 프리셋이 바꾼 패널은 "고름", 바꾸지 않은 패널은 칩 없이
    expect(within(panel("Kind")).getByText("Set")).toBeInTheDocument();
    expect(panel("Size").querySelector(".cx-state")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("Filled in from the preset NFS share.");
    // 고르기 칸은 다시 비어 같은 프리셋을 또 고를 수 있다
    expect(screen.getByRole("combobox", { name: "Preset" })).toHaveValue("");
    expect(s.submit).not.toHaveBeenCalled();
    await u.click(screen.getByRole("button", { name: "Undo" }));
    expect(screen.getByRole("button", { name: "Name: Choose…" })).toBeInTheDocument();
  });

  it("draws an add panel as a dashed tile that opens its picker", async () => {
    const u = user();
    const s = spec();
    s.spec.panels = [
      ...s.spec.panels,
      {
        id: "more",
        title: "Add a size",
        add: true,
        at: { col: 2, row: 3 },
        summary: () => "Up to 4",
        picker: ({ close }) => (
          <button type="button" onClick={close}>
            Done
          </button>
        ),
      },
    ];
    open("page", s);
    await screen.findByText("New pool");
    const tile = screen.getByRole("button", { name: /^Add a size/ });
    expect(tile).toHaveClass("cx-add");
    expect(tile).toHaveTextContent("Up to 4");
    await u.click(tile);
    const dialog = await screen.findByRole("dialog", { name: "Add a size" });
    await u.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});

describe("edit", () => {
  it("saves with the same request and closes, without the after-create choice", async () => {
    const u = user();
    const s = spec();
    const onClose = vi.fn();
    renderPage(
      <Composer
        spec={{ ...s.spec, initial: () => ({ kind: "nfs", name: "p1", nodes: [], size: "8" }) }}
        ctx={ctx}
        as="sheet"
        edit
        onClose={onClose}
      />,
      { path: "/pools" },
    );
    await screen.findByText("New pool");
    expect(screen.queryByRole("combobox", { name: /After creating/ })).toBeNull();
    expect(screen.queryByRole("button", { name: "Create" })).toBeNull();
    await u.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(s.submit).toHaveBeenCalledWith(
      expect.objectContaining({ kind: "nfs", name: "p1", size_gib: 8 }),
    );
  });
});

describe("address and changes", () => {
  it("opens the panel named in the address and reports every change", async () => {
    const u = user();
    const s = spec();
    const seen: Pool[] = [];
    renderPage(<Composer spec={s.spec} ctx={ctx} panel="size" onChange={(v) => seen.push(v)} />, {
      path: "/pools/-new",
    });
    const dialog = await screen.findByRole("dialog", { name: /^Size/ });
    expect(seen.at(-1)).toMatchObject({ size: "32" });
    await choose(u, dialog, "64 GiB");
    await waitFor(() => expect(seen.at(-1)).toMatchObject({ size: "64" }));
  });
});

describe("action", () => {
  it("names the create button after the action and drops the after-create choice", async () => {
    const s = spec();
    renderPage(<Composer spec={s.spec} ctx={ctx} action="Set up" />, { path: "/pools/-new" });
    expect(await screen.findByRole("button", { name: "Set up" })).toBeInTheDocument();
    expect(screen.queryByRole("combobox", { name: /After creating/ })).toBeNull();
  });
});

describe("setup guide", () => {
  /** 처음 설정 도우미가 연 만들기 서랍처럼(`?create=1&setup=pool`) — 앱 틀의 `SetupModeProvider` 안 */
  function guided(onClose: () => void) {
    const s = spec();
    const view = renderPage(
      <SetupModeProvider>
        <Composer spec={s.spec} ctx={ctx} as="sheet" onClose={onClose} />
      </SetupModeProvider>,
      { path: "/pools", url: "/pools?create=1&setup=pool" },
    );
    return { ...view, submit: s.submit };
  }

  it("shows the guide step and goes back to the guide after creating", async () => {
    const u = user();
    const onClose = vi.fn();
    const { submit } = guided(onClose);
    const sheet = await screen.findByRole("dialog", { name: "New pool" });
    expect(sheet).toHaveTextContent("Setup guide · step 1 of 4 — Storage pool");
    // 만든 뒤 고르기는 없다(도우미로 돌아간다)
    expect(within(sheet).queryByRole("combobox", { name: /After creating/ })).toBeNull();
    await choose(u, await openPanel(u, "Kind"), "ZFS");
    await fillIn(u, "Pool name", "tank", await openPanel(u, "Name"));
    await u.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Name" })).toBeNull());
    await create(u);
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
    expect(await screen.findByText("moved")).toBeInTheDocument();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("drops the guide step when closed without creating", async () => {
    const u = user();
    const onClose = vi.fn();
    const { router } = guided(onClose);
    await screen.findByRole("dialog", { name: "New pool" });
    await u.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(router.state.location.search).not.toContain("setup="));
    expect(screen.queryByText("moved")).toBeNull();
  });
});
