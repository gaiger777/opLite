import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import i18n from "@/i18n";
import type { AlertView } from "@/alerts/alerts";
import type { Task } from "@/api/types";
import { AppLayout } from "@/layout/AppLayout";
import { markAlertsSeen, markFailuresSeen } from "@/layout/badges";
import { expectNoAxeViolations } from "@/test/axe";
import { task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const original = window.matchMedia;

beforeEach(() =>
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
  ),
);
afterEach(() => {
  localStorage.clear();
  vi.restoreAllMocks();
});

/** 셸을 `url`에서 그린다(본문은 비어 있다). */
function shell(url = "/", as = ADMIN) {
  return renderPage(<AppLayout />, { path: "*", url, as });
}

const links = (nav: HTMLElement) =>
  within(nav)
    .getAllByRole("link")
    .map((a) => [a.textContent, a.getAttribute("href")]);

/** 1280px 이상(펼친 2단 사이드바) */
const wideScreen = () =>
  vi
    .spyOn(window, "matchMedia")
    .mockImplementation((query) => ({ ...original(query), matches: query.includes("min-width") }));

/** 묶음 이름표가 이름인 항목 목록 */
const group = (nav: HTMLElement, name: string) => within(nav).getByRole("list", { name });

const groupNames = (nav: HTMLElement) =>
  within(nav)
    .getAllByRole("list")
    .map((list) => list.getAttribute("aria-labelledby"))
    .map((id) => document.getElementById(id!)!.textContent);

it("has four task groups in a scrolling menu and administration fixed below it", async () => {
  const wide = wideScreen();
  const { container } = shell();
  const nav = await screen.findByRole("navigation", { name: "Main" });
  // 묶음 머리는 접기 단추가 아니라 이름표다(계획 80 §1).
  expect(within(nav).queryAllByRole("button")).toEqual([]);
  expect(groupNames(nav)).toEqual([
    "Overview",
    "Virtual machines",
    "Infrastructure",
    "Protection",
    "Administration",
  ]);
  // 위 메뉴만 스크롤 칸이고, 관리는 그 밖(아래 고정)이다.
  const scroll = container.querySelector("[data-sidebar-scroll]")!;
  const admin = container.querySelector("[data-sidebar-admin]")!;
  expect(scroll).toHaveClass("overflow-y-auto");
  // 관리는 스크롤하지 않는다 — 아주 낮거나 확대한 창에서만 잘리지 않게 높이 한도가 있다(WCAG 2.4.11).
  expect(admin).toHaveClass("max-h-[45svh]");
  expect(scroll.contains(group(nav, "Administration"))).toBe(false);
  expect(admin.contains(group(nav, "Administration"))).toBe(true);
  // 개요는 대시보드·경보·활동(계획 110-8)과 학습 경로(계획 198)
  expect(links(group(nav, "Overview"))).toEqual([
    ["Dashboard", "/"],
    ["Alerts", "/alerts"],
    ["Activity", "/activity"],
    ["Learn the cloud", "/learn"],
  ]);
  expect(within(nav).getByRole("link", { name: "Dashboard" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  // 키 낮은 창의 26px 줄은 데스크톱 사이드바에서만(휴대폰 서랍은 손가락 크기 30px 그대로 — 계획 88-10 쿠버네티스 항목으로 28 → 26)
  expect(within(nav).getByRole("link", { name: "Workspaces" }).className).toContain(
    "[@media(min-width:768px)_and_(max-height:960px)]:h-[26px]",
  );
  // 영역 탭·보기 전환이 없다.
  expect(container.querySelector("nav[aria-label$=' menu'], nav[aria-label$=' views']")).toBeNull();
  // 찾기·명령은 사이드바 맨 위에 있다.
  expect(screen.getAllByRole("button", { name: "Search or run a command" })[0]).toHaveTextContent(
    "Find or run a command",
  );
  // 사용자 메뉴는 사이드바 아래 사용자 줄이다(머리줄에 둘이 아니다).
  expect(screen.getAllByRole("button", { name: "Account (admin)" })).toHaveLength(1);
  expect(
    container.querySelector("[data-sidebar-user] button[aria-label='Account (admin)']"),
  ).not.toBeNull();
  wide.mockRestore();
});

it("lists every group's items for admins", async () => {
  const wide = wideScreen();
  shell();
  const nav = await screen.findByRole("navigation", { name: "Main" });
  const names = (name: string) => links(group(nav, name)).map(([label]) => label);
  // VM 만들기는 메뉴 항목이 아니다(위 "+ 만들기"·VM 목록·⌘K).
  // 이전·가져오기는 가상 머신 묶음에 있다(2차 고도화 2일차 — 예전 "이전" 묶음은 항목 하나뿐)
  expect(names("Virtual machines")).toEqual([
    "Workspaces",
    "Virtual machines",
    "Templates",
    "Images",
    "Migrate & import",
  ]);
  expect(names("Infrastructure")).toEqual([
    "Nodes & cluster",
    "Storage",
    "Networking",
    "Firewall",
    "Availability & placement",
  ]);
  expect(names("Protection")).toEqual(["Backups", "Replication & DR", "Security patches"]);
  // 기록은 개요의 "활동"(탭: 시간줄 · 작업 · 변경 기록 · 코드로 관리 · 감사 로그 — 계획 110-8)
  expect(names("Overview")).toEqual(["Dashboard", "Alerts", "Activity", "Learn the cloud"]);
  expect(names("Administration")).toEqual(["Fleet", "Settings", "Users & permissions"]);
  // 내 토큰·2단계 인증은 사이드바에 없다(사용자 메뉴).
  expect(within(nav).queryByRole("link", { name: /API tokens|two-step/i })).toBeNull();
  wide.mockRestore();
});

it("scrolls the current item into view in the menu", async () => {
  const wide = wideScreen();
  const scrolled: Element[] = [];
  Element.prototype.scrollIntoView = vi.fn(function (this: Element) {
    scrolled.push(this);
  });
  shell("/vm-exports");
  const nav = await screen.findByRole("navigation", { name: "Main" });
  const item = within(nav).getByRole("link", { name: "Migrate & import" });
  await vi.waitFor(() => expect(scrolled).toContain(item));
  expect(Element.prototype.scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });
  delete (Element.prototype as Partial<Element>).scrollIntoView;
  wide.mockRestore();
});

it("tells a user of the old sidebar once that the menu changed", async () => {
  const info = vi.spyOn(toast, "info");
  localStorage.setItem(`opl.${ADMIN.user}.nav.open`, "overview,vms");
  const first = shell();
  await screen.findByRole("navigation", { name: "Main" });
  await vi.waitFor(() => expect(info).toHaveBeenCalledTimes(1));
  expect(info.mock.calls[0]![0]).toBe("The menu has changed");
  expect(localStorage.getItem(`opl.${ADMIN.user}.nav.open`)).toBeNull();
  first.unmount();
  shell();
  await screen.findByRole("navigation", { name: "Main" });
  expect(info).toHaveBeenCalledTimes(1);
});

it("does not tell a new user that the menu changed", async () => {
  const info = vi.spyOn(toast, "info");
  shell();
  await screen.findByRole("navigation", { name: "Main" });
  expect(info).not.toHaveBeenCalled();
});

it("marks the item of a tab page and shows its page tabs", async () => {
  const wide = wideScreen();
  shell("/floating-ips");
  const nav = await screen.findByRole("navigation", { name: "Main" });
  const item = within(group(nav, "Infrastructure")).getByRole("link", { name: "Networking" });
  expect(item).toHaveAttribute("aria-current", "page");
  expect(item).toHaveAttribute("href", "/networks");
  // 화면 안 탭(네트워크 | 구성도 | 라우터 | 유동 IP | 부하 분산 | TLS 인증서 | SDN 상태 — 계획 85-5: 구성도 둘째)
  const tabs = screen.getByRole("navigation", { name: "Networking pages" });
  await waitFor(() =>
    expect(links(tabs)).toEqual([
      ["Networks", "/networks"],
      ["Network diagram", "/networks/topology"],
      ["Routers", "/routers"],
      ["Floating IPs", "/floating-ips"],
      ["Load balancers", "/load-balancers"],
      ["TLS certificates", "/tls-certificates"],
      ["Port mirroring", "/port-mirrors"],
      ["SDN status", "/sdn"],
    ]),
  );
  expect(within(tabs).getByRole("link", { name: "Floating IPs" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  // 이동 경로: 묶음(링크 아님) › 항목 › 탭
  const crumbs = screen.getByRole("navigation", { name: "Breadcrumb" });
  expect(within(crumbs).queryByRole("link", { name: "Infrastructure" })).toBeNull();
  expect(within(crumbs).getByText("Infrastructure")).toBeInTheDocument();
  expect(within(crumbs).getByRole("link", { name: "Networking" })).toHaveAttribute(
    "href",
    "/networks",
  );
  expect(within(crumbs).getByText("Floating IPs")).toHaveAttribute("aria-current", "page");
  wide.mockRestore();
});

it("shows the router, floating IP and load balancer tabs without an SDN network", async () => {
  mockLists({ network: [] });
  shell("/networks");
  const tabs = await screen.findByRole("navigation", { name: "Networking pages" });
  // SDN 네트워크가 없어도 라우터·유동 IP·부하 분산 탭은 늘 있다(빈 화면이 SDN을 켜는 길을 알린다)
  await waitFor(() =>
    expect(links(tabs)).toEqual([
      ["Networks", "/networks"],
      ["Network diagram", "/networks/topology"],
      ["Routers", "/routers"],
      ["Floating IPs", "/floating-ips"],
      ["Load balancers", "/load-balancers"],
      ["TLS certificates", "/tls-certificates"],
      ["Port mirroring", "/port-mirrors"],
      ["SDN status", "/sdn"],
    ]),
  );
});

it("takes the logo back home", async () => {
  const wide = wideScreen();
  shell("/vms/web");
  await screen.findByRole("navigation", { name: "Main" });
  expect(screen.getByRole("link", { name: "Orbivisor" })).toHaveAttribute("href", "/");
  wide.mockRestore();
});

it("keeps the item of a detail page and names the resource", async () => {
  shell("/vms/web");
  const crumbs = await screen.findByRole("navigation", { name: "Breadcrumb" });
  expect(within(crumbs).getByRole("link", { name: "Virtual machines" })).toHaveAttribute(
    "href",
    "/vms",
  );
  expect(within(crumbs).getByText("web")).toHaveAttribute("aria-current", "page");
  expect(screen.queryByRole("navigation", { name: / pages$/ })).not.toBeInTheDocument();
  // 휴대폰은 지금 화면 이름 하나만 보이므로 위 단계(목록)로 가는 단추를 둔다(넓은 화면에서는 숨김).
  const back = within(crumbs).getByRole("link", { name: "Back to Virtual machines" });
  expect(back).toHaveAttribute("href", "/vms");
  expect(back).toHaveClass("md:hidden");
});

it("marks Virtual machines on the create page, which has no menu item of its own", async () => {
  const wide = wideScreen();
  shell("/vms/-new/builder");
  const nav = await screen.findByRole("navigation", { name: "Main" });
  expect(within(nav).queryByRole("link", { name: "Create VM" })).toBeNull();
  expect(within(nav).getByRole("link", { name: "Virtual machines" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  wide.mockRestore();
});

it("shows the console without page tabs", async () => {
  shell("/vms/web/console");
  await screen.findByRole("navigation", { name: "Breadcrumb" });
  expect(screen.queryByRole("navigation", { name: / pages$/ })).not.toBeInTheDocument();
});

it("shows operators only the administration items they can read", async () => {
  const wide = wideScreen();
  shell("/settings", { ...ADMIN, role: "operator" });
  const nav = await screen.findByRole("navigation", { name: "Main" });
  expect(links(group(nav, "Administration"))).toEqual([
    ["Fleet", "/fleet"],
    ["Settings", "/settings"],
  ]);
  // 설정은 화면 안 탭 대신 왼쪽 목차(`SettingsLayout`)가 화면들을 잇는다(계획 80-8) — 권한은 그 시험이 본다.
  expect(screen.queryByRole("navigation", { name: "Settings pages" })).toBeNull();
  wide.mockRestore();
});

it("hides the audit log from operators but keeps the records", async () => {
  const wide = wideScreen();
  shell("/tasks", { ...ADMIN, role: "operator" });
  const nav = await screen.findByRole("navigation", { name: "Main" });
  expect(within(nav).queryByRole("link", { name: "Audit log" })).toBeNull();
  expect(links(group(nav, "Overview"))[2]).toEqual(["Activity", "/activity"]);
  // 활동의 화면 탭에도 감사 로그가 없다
  const tabs = screen.getByRole("navigation", { name: "Activity pages" });
  expect(within(tabs).queryByRole("link", { name: "Audit log" })).toBeNull();
  expect(within(tabs).getByRole("link", { name: "Change history" })).toBeInTheDocument();
  wide.mockRestore();
});

it("folds the groups on a short window but keeps every group name in view (review 1)", async () => {
  const user = userEvent.setup();
  // 넓고 낮은 창(1280×720): 묶음 이름이 접기 단추, 개요와 지금 화면의 묶음만 펼침
  const short = vi.spyOn(window, "matchMedia").mockImplementation((query) => ({
    ...original(query),
    matches: query.includes("min-width") || query.includes("max-height"),
  }));
  const { router } = shell("/nodes");
  const nav = await screen.findByRole("navigation", { name: "Main" });
  const header = (name: string) => within(nav).getByRole("button", { name });
  expect(header("Overview")).toHaveAttribute("aria-expanded", "true");
  // 지금 화면의 묶음은 늘 펼쳐 있고 접기 단추가 아니다
  expect(within(nav).queryByRole("button", { name: "Infrastructure" })).toBeNull();
  expect(within(nav).getByRole("link", { name: "Nodes & cluster" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  expect(header("Protection")).toHaveAttribute("aria-expanded", "false");
  expect(header("Virtual machines")).toHaveAttribute("aria-expanded", "false");
  expect(within(nav).queryByRole("link", { name: "Backups" })).toBeNull();
  await user.click(header("Protection"));
  expect(header("Protection")).toHaveAttribute("aria-expanded", "true");
  // 펼친 묶음의 항목을 누르면 그 묶음은 펼친 채, 항목이 지금 화면이다(리뷰 2 심각 1)
  await user.click(within(nav).getByRole("link", { name: "Backups" }));
  await vi.waitFor(() => expect(router.state.location.pathname).toBe("/backups"));
  expect(within(nav).getByRole("link", { name: "Backups" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  // 떠난 묶음은 접기 단추로 돌아오고 접히지 않는다(누른 적 없으면 지금 화면이었던 동안만 펼침)
  expect(header("Infrastructure")).toHaveAttribute("aria-expanded", "false");
  // 보호를 열 때 개요는 닫혔다(하나만 펼침). 사용자가 연 묶음은 화면을 옮겨도 그대로
  expect(header("Overview")).toHaveAttribute("aria-expanded", "false");
  await user.click(header("Overview"));
  expect(header("Overview")).toHaveAttribute("aria-expanded", "true");
  await user.click(within(nav).getByRole("link", { name: "Backups" }));
  expect(header("Overview")).toHaveAttribute("aria-expanded", "true");
  // 관리는 접지 않는다
  expect(within(nav).getByRole("link", { name: "Settings" })).toBeInTheDocument();
  short.mockRestore();
});

it("keeps only one folded group open on a short window", async () => {
  const user = userEvent.setup();
  const short = vi.spyOn(window, "matchMedia").mockImplementation((query) => ({
    ...original(query),
    matches: query.includes("min-width") || query.includes("max-height"),
  }));
  shell("/nodes");
  const nav = await screen.findByRole("navigation", { name: "Main" });
  const header = (name: string) => within(nav).getByRole("button", { name });
  // 다른 묶음을 열면 먼저 열린 묶음(처음엔 개요)이 닫힌다
  await user.click(header("Protection"));
  expect(header("Protection")).toHaveAttribute("aria-expanded", "true");
  expect(header("Overview")).toHaveAttribute("aria-expanded", "false");
  await user.click(header("Virtual machines"));
  expect(header("Virtual machines")).toHaveAttribute("aria-expanded", "true");
  expect(header("Protection")).toHaveAttribute("aria-expanded", "false");
  expect(within(nav).queryByRole("link", { name: "Backups" })).toBeNull();
  // 지금 화면의 묶음은 그대로 펼침
  expect(within(nav).getByRole("link", { name: "Nodes & cluster" })).toBeInTheDocument();
  // 연 묶음을 다시 누르면 모두 접힌다
  await user.click(header("Virtual machines"));
  expect(header("Virtual machines")).toHaveAttribute("aria-expanded", "false");
  expect(header("Overview")).toHaveAttribute("aria-expanded", "false");
  short.mockRestore();
});

it("does not carry the task drawer query into menu links (77-1 review)", async () => {
  const wide = wideScreen();
  shell("/tasks?task=abc");
  // 서랍(모달)이 열려 있어 사이드바는 접근성 트리에서 숨는다 — 숨은 것까지 본다.
  const nav = await screen.findByRole("navigation", { name: "Main", hidden: true });
  const hrefs = within(nav)
    .getAllByRole("link", { hidden: true })
    .map((a) => a.getAttribute("href"));
  expect(hrefs).toContain("/activity");
  for (const href of hrefs) {
    expect(href).not.toContain("task=");
  }
  // 주소·쿼리를 기억하지 않는다.
  expect(Object.keys(localStorage).filter((key) => key.includes("nav.last"))).toEqual([]);
  wide.mockRestore();
});

it("counts ringing alerts and recent failed tasks beside their items", async () => {
  const wide = wideScreen();
  const ringing: AlertView = {
    rule: "r",
    rule_name: "cpu",
    condition: "c",
    severity: "critical",
    since: 0,
    state: "firing",
    subject: { kind: "node", id: "n", name: "n1" },
  };
  const failed = (id: string, ago: number): Task => {
    const t = task(id, "vm-start", "x");
    return { ...t, status: { state: "failed", error: "boom", finished_at: Date.now() - ago } };
  };
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [ringing], unreachable: [], unsupported: [] }),
    ),
  );
  mockLists({ task: [failed("a", 60_000), failed("b", 2 * 86_400_000)] });
  shell();
  const nav = await screen.findByRole("navigation", { name: "Main" });
  const alerts = await within(nav).findByRole("link", { name: /^Alerts\W+1 alerts not yet seen/ });
  // 경보도 숫자 대신 점(사용자 2026-12-21 — 활동과 같게). 경보 화면을 열면 본 것으로 꺼지고, 새로 울리면 다시 켜진다.
  expect(within(alerts).getByTitle("1 alerts not yet seen")).toHaveTextContent("");
  act(() => markAlertsSeen([ringing]));
  expect(await within(nav).findByRole("link", { name: /^Alerts$/ })).toBeInTheDocument();
  act(() => markAlertsSeen([]));
  expect(
    await within(nav).findByRole("link", { name: /^Alerts\W+1 alerts not yet seen/ }),
  ).toBeInTheDocument();
  // 하루가 지난 실패는 세지 않는다. 숫자는 무엇인지 가리키면 보이고(글자로만 읽어 주던 것), 누르면 실패한 작업만
  // 걸러 연다(사용자 2026-12-21 — 전체 1202줄에서 그 하나를 찾을 수 없었다).
  const activity = await within(nav).findByRole("link", {
    name: /^Activity\W+1 failed tasks not yet seen/,
  });
  expect(activity).toHaveAttribute("href", "/activity?kind=task&result=failed");
  // 숫자 대신 점(사용자 2026-12-21 — 숫자는 해결할 일처럼 보였다). 활동 화면을 열면 본 것으로 꺼진다.
  expect(within(activity).getByTitle("1 failed tasks not yet seen")).toHaveTextContent("");
  act(() => markFailuresSeen([failed("a", 60_000)]));
  expect(await within(nav).findByRole("link", { name: /^Activity$/ })).toHaveAttribute(
    "href",
    "/activity",
  );
  wide.mockRestore();
});

it("opens a group's items from the rail with the keyboard and returns focus", async () => {
  const user = userEvent.setup();
  shell("/volumes");
  const trigger = await screen.findByRole("button", { name: "Infrastructure menu" });
  expect(trigger).toHaveAttribute("data-current");
  trigger.focus();
  await user.keyboard("{Enter}");
  const menu = await screen.findByRole("menu");
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((a) => [a.textContent, a.getAttribute("href")]),
  ).toEqual([
    ["Nodes & cluster", "/nodes"],
    ["Storage", "/storage-pools"],
    ["Networking", "/networks"],
    ["Firewall", "/security-groups"],
    ["Availability & placement", "/ha-groups"],
  ]);
  expect(within(menu).getByRole("menuitem", { name: "Storage" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  await user.keyboard("{Escape}");
  await vi.waitFor(() => expect(screen.queryByRole("menu")).not.toBeInTheDocument());
  expect(trigger).toHaveFocus();
});

it("names each rail icon in a tooltip on hover and keyboard focus (77-3 review)", async () => {
  const user = userEvent.setup();
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [
          {
            rule: "r",
            rule_name: "cpu",
            condition: "c",
            severity: "critical",
            since: 0,
            state: "firing",
            subject: { kind: "node", id: "n", name: "n1" },
          },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  shell("/volumes");
  const storage = await screen.findByRole("button", { name: "Infrastructure menu" });
  // 지금 화면의 묶음과 경보 수는 설명으로 읽어 준다(이름은 그대로).
  expect(storage).toHaveAccessibleDescription("current page");
  const overview = screen.getByRole("button", { name: "Overview menu" });
  await vi.waitFor(() => expect(overview).toHaveAccessibleDescription("1 alerts not yet seen"));
  await user.hover(overview);
  expect(await screen.findByRole("tooltip")).toHaveTextContent("Overview");
  await user.keyboard("{Escape}");
  await vi.waitFor(() => expect(screen.queryByRole("tooltip")).not.toBeInTheDocument());
  // 키보드로 와도 보이고, 메뉴가 열린 동안은 숨는다.
  storage.focus();
  expect(await screen.findByRole("tooltip")).toHaveTextContent("Infrastructure");
  await user.keyboard("{Enter}");
  await screen.findByRole("menu");
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
});

it("keeps the administration items as icons fixed below the rail", async () => {
  const { container } = shell("/settings/license");
  const admin = await vi.waitFor(() => {
    const el = container.querySelector<HTMLElement>("[data-sidebar-admin]");
    expect(el).not.toBeNull();
    return el!;
  });
  expect(links(admin)).toEqual([
    ["", "/fleet"],
    ["", "/settings"],
    ["", "/settings/users"],
  ]);
  // 라이선스는 설정 안의 장이다 — 설정 항목이 지금 화면이다.
  expect(within(admin).getByRole("link", { name: "Settings" })).toHaveAttribute(
    "aria-current",
    "page",
  );
});

it("collapses the sidebar to an icon rail and remembers it", async () => {
  const user = userEvent.setup();
  const wide = wideScreen();
  shell();
  // 넓은 화면은 펼친 채 시작한다.
  await user.click(await screen.findByRole("button", { name: "Collapse sidebar" }));
  expect(localStorage.getItem(`opl.${ADMIN.user}.nav.rail`)).toBe("1");
  expect(screen.getByRole("button", { name: "Overview menu" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Expand sidebar" }));
  expect(localStorage.getItem(`opl.${ADMIN.user}.nav.rail`)).toBe("0");
  expect(screen.getByRole("list", { name: "Overview" })).toBeInTheDocument();
  wide.mockRestore();
});

it("starts as a rail on narrow screens", async () => {
  shell();
  expect(await screen.findByRole("button", { name: "Expand sidebar" })).toBeInTheDocument();
});

it.each(["Open menu", "Menu"])("opens the menu in a sheet from the %s button", async (name) => {
  const user = userEvent.setup();
  shell("/vms");
  await user.click(await screen.findByRole("button", { name }));
  const sheet = await screen.findByRole("dialog", { name: "Orbivisor" });
  const nav = within(sheet).getByRole("navigation", { name: "Main" });
  expect(within(nav).getByRole("list", { name: "Administration" })).toBeInTheDocument();
  await user.click(within(nav).getByRole("link", { name: "Templates" }));
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("takes the menu sheet title back home and closes the sheet", async () => {
  const user = userEvent.setup();
  shell("/vms");
  await user.click(await screen.findByRole("button", { name: "Open menu" }));
  const sheet = await screen.findByRole("dialog", { name: "Orbivisor" });
  const home = within(sheet).getByRole("link", { name: "Orbivisor" });
  expect(home).toHaveAttribute("href", "/");
  await user.click(home);
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("has a tab bar for phones with home, VMs, alerts, activity and the menu", async () => {
  shell("/vms/web");
  const bar = await screen.findByRole("navigation", { name: "Quick navigation" });
  expect(bar).toHaveClass("md:hidden");
  expect(links(bar)).toEqual([
    ["Home", "/"],
    ["VMs", "/vms"],
    ["Alerts", "/alerts"],
    ["Activity", "/activity"],
  ]);
  expect(within(bar).getByRole("link", { name: "VMs" })).toHaveAttribute("aria-current", "page");
  expect(within(bar).getByRole("button", { name: "Menu" })).toBeInTheDocument();
});

it("opens my API tokens and two-step verification from the account menu", async () => {
  const user = userEvent.setup();
  shell("/");
  await user.click(await screen.findByRole("button", { name: "Account (admin)" }));
  expect(screen.getByRole("menuitem", { name: "My two-step verification" })).toBeInTheDocument();
  await user.click(screen.getByRole("menuitem", { name: "My API tokens" }));
  const crumbs = await screen.findByRole("navigation", { name: "Breadcrumb" });
  await vi.waitFor(() =>
    expect(within(crumbs).getByText("My API tokens")).toHaveAttribute("aria-current", "page"),
  );
  expect(within(crumbs).getByText("My account")).toBeInTheDocument();
});

it("hides every intro band and empty-state picture at once from the account menu (plan 110-1)", async () => {
  const user = userEvent.setup();
  shell();
  await user.click(await screen.findByRole("button", { name: "Account (admin)" }));
  const group = screen.getByRole("group", { name: "Explanations" });
  expect(within(group).getByRole("menuitemradio", { name: "Show" })).toBeChecked();
  await user.click(within(group).getByRole("menuitemradio", { name: "Hide (I know my way)" }));
  expect(document.documentElement.dataset.guides).toBe("off");
  expect(localStorage.getItem("opl.guides")).toBe("off");
  delete document.documentElement.dataset.guides;
});

it("switches density, language and theme from the account menu", async () => {
  const user = userEvent.setup();
  const wide = vi
    .spyOn(window, "matchMedia")
    .mockImplementation((query) => ({ ...original(query), matches: query.includes("min-width") }));
  shell();
  await user.click(await screen.findByRole("button", { name: "Account (admin)" }));
  const group = screen.getByRole("group", { name: "Density" });
  expect(within(group).getByRole("menuitemradio", { name: "Comfortable" })).toBeChecked();
  await user.click(within(group).getByRole("menuitemradio", { name: "Compact" }));
  expect(document.documentElement.dataset.density).toBe("compact");
  expect(localStorage.getItem("opl.density")).toBe("compact");
  wide.mockRestore();

  await user.click(screen.getByRole("button", { name: "Account (admin)" }));
  await user.click(await screen.findByRole("menuitem", { name: "Theme" }));
  // 포인터를 옮기면 하위 메뉴가 닫히므로 항목만 누른다.
  fireEvent.click(await screen.findByRole("menuitemradio", { name: "Dark" }));
  await vi.waitFor(() => expect(document.documentElement).toHaveClass("dark"));
  expect(localStorage.getItem("opl.theme")).toBe("dark");

  await user.click(screen.getByRole("button", { name: "Account (admin)" }));
  await user.click(await screen.findByRole("menuitem", { name: "Language" }));
  fireEvent.click(await screen.findByRole("menuitemradio", { name: "한국어" }));
  // 다른 언어의 문구는 바꿀 때 받으므로 바뀌기까지 기다린다.
  await vi.waitFor(() => expect(i18n.language).toBe("ko"));
  // 머리줄에는 언어·테마 단추가 따로 없다.
  expect(screen.queryByRole("button", { name: /^(언어|테마|Language|Theme)$/ })).toBeNull();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-density");
});

it("has a skip link to the content", async () => {
  shell();
  const skip = await screen.findByRole("link", { name: "Skip to content" });
  expect(skip).toHaveAttribute("href", "#main");
  expect(screen.getByRole("main")).toHaveAttribute("id", "main");
});

it("has no accessibility violations in the shell, wide and as a rail", async () => {
  const wide = wideScreen();
  const first = shell("/routers");
  await screen.findByRole("navigation", { name: "Networking pages" });
  await expectNoAxeViolations(first.container);
  first.unmount();
  wide.mockRestore();
  const { container } = shell("/routers");
  await screen.findByRole("button", { name: "Infrastructure menu" });
  await expectNoAxeViolations(container);
});

it("says a hidden tab is not permitted instead of loading forever", async () => {
  // 폴더 사용자가 숨긴 탭의 주소(/nodes)를 바로 연다(계획 62 리뷰 1).
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  renderPage(<AppLayout />, {
    path: "*",
    url: "/nodes",
    as: { ...ADMIN, name: "alice", role: "none" },
  });
  expect(
    await screen.findByText("You do not have permission to view this page."),
  ).toBeInTheDocument();
  expect(screen.getByRole("heading", { level: 1, name: "Nodes" })).toBeInTheDocument();
  // 클러스터 전환(이름은 cluster.read가 있어야 읽는다)도 없다.
  expect(screen.queryByRole("button", { name: /^Switch cluster/ })).not.toBeInTheDocument();
});

// 진단은 메뉴에 없다 — 들어온 대상의 목록이 지금 항목이고, 이동 경로로 그리 돌아간다.
it.each([
  ["task", "Activity", "/activity"],
  ["alert", "Alerts", "/alerts"],
  ["vm", "Virtual machines", "/vms"],
  ["node", "Nodes & cluster", "/nodes"],
])("places the diagnosis of a %s under %s", async (kind, name, to) => {
  const wide = wideScreen();
  shell(`/diagnose?kind=${kind}&id=x`);
  const crumbs = await screen.findByRole("navigation", { name: "Breadcrumb" });
  expect(within(crumbs).getByText("Diagnose")).toHaveAttribute("aria-current", "page");
  const up = within(crumbs).getAllByRole("link").at(-1)!;
  expect(up).toHaveAttribute("href", to);
  const nav = screen.getByRole("navigation", { name: "Main" });
  expect(within(nav).getByRole("link", { current: "page" })).toHaveTextContent(name);
  wide.mockRestore();
});
