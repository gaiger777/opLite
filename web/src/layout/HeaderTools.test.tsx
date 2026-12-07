import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Principal } from "@/api/types";
import { AppLayout } from "@/layout/AppLayout";
import { expectNoAxeViolations } from "@/test/axe";
import { assistantState } from "@/layout/assistantEntry";
import { NODE, remote } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const OPERATOR: Principal = {
  user: "00000000-0000-0000-0000-000000000002",
  name: "ops",
  role: "operator",
};
const VIEWER: Principal = { ...OPERATOR, name: "viewer", role: "viewer" };

beforeEach(() => {
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
  );
});
afterEach(() => localStorage.clear());

function shell(url = "/", as = ADMIN) {
  return renderPage(<AppLayout />, { path: "*", url, as });
}

const where = (router: ReturnType<typeof shell>["router"]) =>
  `${router.state.location.pathname}${router.state.location.search}`;

describe("create launcher", () => {
  beforeEach(() => mockLists({}));
  const launcher = () => screen.findByRole("dialog", { name: "Create" });
  const options = (root: HTMLElement) =>
    within(root)
      .getAllByRole("option")
      .map((o) => o.textContent);

  it("opens a lazy launcher with every kind the role may create, grouped", async () => {
    const user = userEvent.setup();
    const { router } = shell();
    // 중립 아이콘 단추다(계획 85 진단 C8 — 브랜드 파랑은 화면의 주 동작 하나에만). 이름은 읽어 주기·풍선에 있다.
    const create = await screen.findByRole("button", { name: "Create new" });
    expect(create).toHaveAttribute("data-variant", "outline");
    expect(create).toHaveAttribute("title", "Create");
    expect(create).toHaveAttribute("aria-expanded", "false");
    expect(create).toHaveTextContent("");
    await user.click(create);
    const panel = await launcher();
    expect(create).toHaveAttribute("aria-expanded", "true");
    expect(within(panel).getByRole("combobox", { name: "What to create" })).toHaveFocus();
    expect(
      within(panel)
        .getAllByRole("group")
        .map((g) => g.getAttribute("aria-labelledby") && g.firstElementChild?.textContent),
    ).toEqual([
      "Virtual machines & images",
      "Storage",
      "Network",
      "Protection & placement",
      "Alerts & flows",
      "Access & connections",
    ]);
    expect(options(panel)).toHaveLength(28);
    await user.click(within(panel).getByRole("option", { name: "Storage pool" }));
    await waitFor(() => expect(where(router)).toBe("/storage-pools?create=1"));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await expectNoAxeViolations(document.body);
  });

  it("finds a kind by its English words and opens it with Enter", async () => {
    const user = userEvent.setup();
    const { router } = shell();
    await screen.findByRole("navigation", { name: "Main" });
    // c → 판 → "net" Enter → 네트워크 만들기(CX-2 완료 기준)
    await user.keyboard("c");
    const panel = await launcher();
    await user.keyboard("net");
    expect(options(panel)[0]).toBe("Network");
    expect(within(panel).getAllByRole("option")[0]).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{Enter}");
    await waitFor(() => expect(where(router)).toBe("/networks?create=1"));
  });

  it("moves with the arrow keys, says when nothing matches and gives focus back on Esc", async () => {
    const user = userEvent.setup();
    shell();
    const create = await screen.findByRole("button", { name: "Create new" });
    await user.click(create);
    const panel = await launcher();
    const box = within(panel).getByRole("combobox");
    await user.keyboard("{ArrowDown}{ArrowDown}");
    expect(box).toHaveAttribute(
      "aria-activedescendant",
      within(panel).getAllByRole("option")[2]!.id,
    );
    await user.keyboard("{ArrowUp}{ArrowUp}{ArrowUp}");
    expect(within(panel).getAllByRole("option").at(-1)).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{Home}");
    expect(within(panel).getAllByRole("option")[0]).toHaveAttribute("aria-selected", "true");
    await user.keyboard("zzzz");
    expect(within(panel).getByText("Nothing to create matches “zzzz”.")).toBeInTheDocument();
    await expectNoAxeViolations(panel);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() => expect(create).toHaveFocus());
    // 다시 누르면 다시 열리고, 열린 채 "+"를 누르면(판 바깥 누름) 닫힌다 — 다시 열리지 않는다
    await user.click(create);
    await launcher();
    await userEvent.setup({ pointerEventsCheck: 0 }).click(create);
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(create).toHaveAttribute("aria-expanded", "false");
  });

  it("gives operators only their kinds and viewers no button", async () => {
    const user = userEvent.setup();
    const { unmount } = shell("/", OPERATOR);
    await user.click(await screen.findByRole("button", { name: "Create new" }));
    const kinds = options(await launcher());
    expect(kinds).toContain("Virtual machine");
    expect(kinds).toContain("Backup schedule");
    expect(kinds).not.toContain("Storage pool");
    expect(kinds).not.toContain("User");
    unmount();
    shell("/", VIEWER);
    await screen.findByRole("button", { name: "Account (viewer)" });
    expect(screen.queryByRole("button", { name: "Create new" })).not.toBeInTheDocument();
  });

  it("has no button and no c launcher inside a remote cluster scope", async () => {
    const user = userEvent.setup();
    const { router } = shell("/fleet/c/west/networks");
    await screen.findByRole("navigation", { name: "Main" });
    expect(screen.queryByRole("button", { name: "Create new" })).not.toBeInTheDocument();
    await user.keyboard("c");
    expect(screen.queryByRole("dialog", { name: "Create" })).not.toBeInTheDocument();
    // 범위를 떠나도 범위 안에서 누른 c로 판이 열리지 않는다
    await router.navigate("/networks");
    expect(await screen.findByRole("button", { name: "Create new" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(screen.queryByRole("dialog", { name: "Create" })).not.toBeInTheDocument();
  });

  it("offers create similar for recent creations of flows that take it", async () => {
    localStorage.setItem(
      "opl.00000000-0000-0000-0000-000000000001.created",
      JSON.stringify([
        { kind: "network", key: "web", name: "web" },
        { kind: "nope", key: "x", name: "x" },
      ]),
    );
    const catalog = await import("@/composer/catalog");
    const network = catalog.CATALOG.find((e) => e.id === "network")!;
    // 흐름이 아직 비슷하게를 받지 않으면 없다
    const spy = vi.spyOn(catalog, "similarHref").mockReturnValue(null);
    const user = userEvent.setup();
    const first = shell();
    await user.click(await screen.findByRole("button", { name: "Create new" }));
    expect(within(await launcher()).queryByRole("group", { name: "Recently created" })).toBeNull();
    first.unmount();
    spy.mockImplementation((entry, key) =>
      entry === network ? `/networks?create=1&from=${key}` : null,
    );
    const { router } = shell();
    await user.click(await screen.findByRole("button", { name: "Create new" }));
    const recent = within(await launcher()).getByRole("group", { name: "Recently created" });
    expect(options(recent)).toEqual(["Like webNetwork"]);
    await user.click(within(recent).getByRole("option"));
    await waitFor(() => expect(where(router)).toBe("/networks?create=1&from=web"));
    spy.mockRestore();
  });
});

describe("create launcher extras", () => {
  it("offers describing it to the assistant only when the cluster can draft", async () => {
    const user = userEvent.setup();
    mockLists({});
    const first = shell();
    await user.click(await screen.findByRole("button", { name: "Create new" }));
    const panel = await screen.findByRole("dialog", { name: "Create" });
    await within(panel).findByRole("option", { name: "Virtual machine" });
    expect(within(panel).queryByRole("option", { name: /assistant/ })).toBeNull();
    first.unmount();
    mockLists({ node: [{ ...NODE, status: { ...NODE.status, features: ["ai-create-draft"] } }] });
    shell();
    await user.click(await screen.findByRole("button", { name: "Create new" }));
    const again = await screen.findByRole("dialog", { name: "Create" });
    await user.keyboard("web network 10.30.0.0/24");
    const describe = await within(again).findByRole("option", {
      name: "Describe it to the assistant…",
    });
    expect(within(again).getAllByRole("option")).toEqual([describe]);
    await user.keyboard("{Enter}");
    await waitFor(() =>
      expect(assistantState()).toEqual({
        open: true,
        ask: { question: "web network 10.30.0.0/24" },
      }),
    );
  });

  it("is a full bottom sheet on a phone", async () => {
    const wide = window.matchMedia;
    window.matchMedia = (query: string) =>
      ({ ...wide(query), matches: query === "(max-width: 639px)" }) as MediaQueryList;
    try {
      const user = userEvent.setup();
      mockLists({});
      shell();
      const create = await screen.findByRole("button", { name: "Create new" });
      await user.click(create);
      const sheet = await screen.findByRole("dialog", { name: "Create" });
      expect(sheet).toHaveAttribute("data-side", "bottom");
      expect(within(sheet).getByRole("combobox")).toHaveFocus();
      await expectNoAxeViolations(sheet);
      await user.keyboard("{Escape}");
      await waitFor(() => expect(create).toHaveFocus());
    } finally {
      window.matchMedia = wide;
    }
  });
});

describe("cluster switch", () => {
  it("lists remote clusters only when opened and goes to one", async () => {
    let asked = 0;
    server.use(
      http.get(apiUrl("/remotes"), () => {
        asked += 1;
        return HttpResponse.json({ items: [remote("west"), remote("east")] });
      }),
    );
    const user = userEvent.setup();
    const { router } = shell("/vms");
    const button = await screen.findByRole("button", { name: "Switch cluster (now lab)" });
    expect(asked).toBe(0);
    await user.click(button);
    const menu = await screen.findByRole("menu");
    await within(menu).findByRole("menuitem", { name: "east" });
    expect(
      within(menu)
        .getAllByRole("menuitem")
        .map((i) => i.textContent),
    ).toEqual(["lab", "east", "west"]);
    await user.click(within(menu).getByRole("menuitem", { name: "west" }));
    await waitFor(() => expect(where(router)).toBe("/remotes/west"));
  });
});

describe("shortcuts", () => {
  it("goes to a group with g and a letter, but not while typing", async () => {
    const user = userEvent.setup();
    const { router } = shell();
    await screen.findByRole("navigation", { name: "Main" });
    await user.keyboard("gv");
    await waitFor(() => expect(where(router)).toBe("/vms"));
    await user.keyboard("gn");
    await waitFor(() => expect(where(router)).toBe("/networks"));

    // 입력 칸 안의 글자는 단축키가 아니다.
    const input = document.createElement("input");
    document.body.append(input);
    input.focus();
    await user.keyboard("gh");
    expect(where(router)).toBe("/networks");
    input.remove();
  });

  it("forgets g after a second", async () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1_000);
    const { router } = shell("/vms");
    await screen.findByRole("navigation", { name: "Main" });
    fireEvent.keyDown(document.body, { key: "g" });
    now.mockReturnValue(2_500);
    fireEvent.keyDown(document.body, { key: "h" });
    expect(where(router)).toBe("/vms");
    now.mockRestore();
  });

  it("opens the help with ? and from the user menu", async () => {
    const user = userEvent.setup();
    const { router } = shell();
    await screen.findByRole("navigation", { name: "Main" });
    await user.keyboard("?");
    const help = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
    expect(within(help).getByText("Command palette")).toBeInTheDocument();
    await expectNoAxeViolations(document.body);
    expect(within(help).getByText("Virtual machines").nextElementSibling).toHaveTextContent(
      "gthenv",
    );
    // 만들기 작성기 키(만들기 개편 CX-13)
    expect(within(help).getByRole("heading", { name: "Create forms" })).toBeInTheDocument();
    expect(within(help).getByText("Undo the last change").nextElementSibling).toHaveTextContent(
      /^(⌘Z|Ctrl Z)$/,
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await user.click(screen.getByRole("button", { name: "Account (admin)" }));
    await user.click(await screen.findByRole("menuitem", { name: "Keyboard shortcuts" }));
    expect(await screen.findByRole("dialog", { name: "Keyboard shortcuts" })).toBeInTheDocument();
    // 대화상자가 열려 있으면 한 글자 키를 받지 않는다.
    await user.keyboard("gv");
    expect(where(router)).toBe("/");
  });

  it("folds the rail with [ and opens the create launcher with c", async () => {
    const user = userEvent.setup();
    const { router } = shell();
    await screen.findByRole("navigation", { name: "Main" });
    const before = screen.getByRole("button", { name: /sidebar$/ }).getAttribute("aria-label");
    await user.keyboard("[[");
    expect(screen.getByRole("button", { name: /sidebar$/ })).not.toHaveAttribute(
      "aria-label",
      before,
    );
    await user.keyboard("c");
    expect(await screen.findByRole("dialog", { name: "Create" })).toBeInTheDocument();
    // 판이 열려 있으면 g v는 검색 글자다(이동하지 않는다).
    await user.keyboard("gv");
    expect(where(router)).toBe("/");
  });

  it("takes no keys on the console", async () => {
    const user = userEvent.setup();
    const { router } = shell("/vms/web/console");
    await screen.findByRole("navigation", { name: "Breadcrumb" });
    await user.keyboard("gh?");
    await user.keyboard("{Control>}k{/Control}");
    expect(where(router)).toBe("/vms/web/console");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("focuses the list search with / and presses the favorite star with f", async () => {
    const user = userEvent.setup();
    shell("/vms");
    await screen.findByRole("navigation", { name: "Main" });
    // 목록 화면과 상세 머리가 다는 표시(본문 안에서만 찾는다)
    const main = document.getElementById("main")!;
    const box = document.createElement("input");
    box.setAttribute("data-list-search", "");
    const star = document.createElement("button");
    star.setAttribute("data-pin-toggle", "");
    const pressed = vi.fn();
    star.addEventListener("click", pressed);
    main.append(box, star);
    await user.keyboard("f");
    expect(pressed).toHaveBeenCalledTimes(1);
    await user.keyboard("/");
    expect(box).toHaveFocus();
    // 검색 칸 안의 f는 글자다.
    await user.keyboard("f");
    expect(pressed).toHaveBeenCalledTimes(1);
    expect(box).toHaveValue("f");
  });
});

// AI 도우미 입구(계획 84): 머리줄의 중립 아이콘 단추("+" 옆), ⌘J, 그리고 `assistant.use`가 없으면 아무것도 없다.
describe("assistant", () => {
  const disclosure = () =>
    server.use(
      http.get(apiUrl("/ai/disclosure"), () =>
        HttpResponse.json({ code: "ai_disabled", message: "off" }, { status: 404 }),
      ),
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [] })),
    );

  it("opens the drawer from a neutral header button next to the create menu", async () => {
    disclosure();
    const user = userEvent.setup();
    shell();
    const button = await screen.findByRole("button", { name: "AI assistant" });
    expect(button).toHaveAttribute("data-variant", "outline");
    expect(button).toHaveAttribute("aria-keyshortcuts", "Meta+J Control+J");
    expect(button).toHaveTextContent("");
    // "+" 바로 다음이다
    expect(screen.getByRole("button", { name: "Create new" }).nextElementSibling).toBe(button);
    // 누르기 전에는 도우미에 아무것도 묻지 않는다(늦게 받는 조각)
    expect(screen.queryByRole("dialog", { name: "AI assistant" })).not.toBeInTheDocument();
    await user.click(button);
    const drawer = await screen.findByRole("dialog", { name: "AI assistant" });
    expect(await within(drawer).findByText("The AI assistant is turned off")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "AI assistant" })).not.toBeInTheDocument(),
    );
    await waitFor(() => expect(button).toHaveFocus());
  });

  it("toggles with ⌘J or Ctrl+J, also while typing, but not over another dialog", async () => {
    disclosure();
    const user = userEvent.setup();
    shell();
    await screen.findByRole("button", { name: "AI assistant" });
    await user.keyboard("{Control>}j{/Control}");
    expect(await screen.findByRole("dialog", { name: "AI assistant" })).toBeInTheDocument();
    await user.keyboard("{Meta>}j{/Meta}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "AI assistant" })).not.toBeInTheDocument(),
    );
    // 다른 대화상자(단축키 도움말)가 열려 있으면 받지 않는다
    await user.keyboard("?");
    await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
    await user.keyboard("{Meta>}j{/Meta}");
    expect(screen.queryByRole("dialog", { name: "AI assistant" })).not.toBeInTheDocument();
  });

  it("gives a user without assistant.use no button and no shortcut", async () => {
    const user = userEvent.setup();
    shell("/", VIEWER);
    await screen.findByRole("button", { name: "Account (viewer)" });
    expect(screen.queryByRole("button", { name: "AI assistant" })).not.toBeInTheDocument();
    await user.keyboard("{Meta>}j{/Meta}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
