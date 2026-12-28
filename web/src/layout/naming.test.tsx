// 이름 규칙(계획 85 진단 C6): 사이드바·탭이 여는 모든 화면에서 **화면 안 탭(또는 설정 목차) 이름 = 제목(h1) = 이동 경로 끝**.
// 셋 다 메뉴 표(`nav.ts`)의 한 키(`pageTitleKey`)에서 나온다 — 화면이 제 제목을 따로 쓰면 이 시험이 잡는다.
import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, within } from "@testing-library/react";
import { http, HttpResponse, ws } from "msw";
import { createMemoryRouter, RouterProvider } from "react-router";

import { appRoutes } from "@/App";
import { createQueryClient } from "@/api/queryClient";
import { AuthProvider } from "@/auth/AuthProvider";
import { navTitleKey } from "@/components/PageHeader";
import { TooltipProvider } from "@/components/ui/tooltip";
import i18n from "@/i18n";
import { GROUPS, navOf, pageTitleKey } from "@/layout/nav";
import { DensityProvider } from "@/lib/density";
import { ThemeProvider } from "@/lib/theme";
import { ADMIN, mockLists } from "@/test/render";
import { apiUrl, server } from "@/test/server";

/**
 * 규칙 밖의 화면(까닭과 함께). 홈은 제목이 클러스터 이름이고("lab 클러스터" — 홈 대시보드의 결정), VM 만들기는 목록이 아니라
 * 만들기 화면이다(제 제목 — 틀 T3-C).
 */
const EXEMPT: Record<string, string> = {
  "/": "the home page is titled with the cluster name",
  "/vms/-new": "a create page, not a list",
};

const PAGES = GROUPS.flatMap((group) =>
  group.items.flatMap((item) =>
    item.pages
      .filter((page) => !(page.to in EXEMPT))
      .map((page) => ({ to: page.to, tabbed: item.pages.length > 1, toc: item.toc === true })),
  ),
);

const LISTS = [
  "/users",
  "/realms",
  "/tokens",
  "/remotes",
  "/ha-checks",
  "/templates",
  "/alert-rules",
  "/vmware-migrations",
  "/vmware-sources",
  "/notification-targets",
  "/join-tokens",
  "/key-providers",
];

function open(url: string) {
  mockLists({});
  const empty = () => HttpResponse.json({ revision: 1, items: [] });
  server.use(
    http.get(apiUrl("/auth/whoami"), () => HttpResponse.json(ADMIN)),
    ws.link(`ws://${window.location.host}/api/v1/watch`).addEventListener("connection", () => {}),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({
        id: "00000000-0000-0000-0000-000000000000",
        name: "cluster",
        revision: 1,
        labels: {},
        spec: { updates: { channel: "stable" } },
        status: {},
      }),
    ),
    http.get(apiUrl("/audit"), () => HttpResponse.json({ items: [], next: null })),
    http.get(apiUrl("/placement"), () => HttpResponse.json({ moves: [], nodes: [] })),
    http.get(apiUrl("/auth/2fa"), () =>
      HttpResponse.json({
        totp: false,
        totp_pending: false,
        recovery_codes: 0,
        passkeys: [],
        required: false,
        enrolling: false,
        available: true,
      }),
    ),
    // 그 밖에 화면들이 읽는 목록은 비워 둔다(화면 머리만 본다)
    ...LISTS.map((path) => http.get(apiUrl(path), empty)),
  );
  const router = createMemoryRouter(appRoutes, { initialEntries: [url] });
  render(
    <ThemeProvider>
      <DensityProvider>
        <TooltipProvider>
          <QueryClientProvider client={createQueryClient()}>
            <AuthProvider>
              <RouterProvider router={router} />
            </AuthProvider>
          </QueryClientProvider>
        </TooltipProvider>
      </DensityProvider>
    </ThemeProvider>,
  );
}

afterEach(() => localStorage.clear());

it("covers every page of the menu table", () => {
  // 화면이 60개 안팎이다 — 표가 줄면(화면이 빠지면) 이 시험이 알린다
  expect(PAGES.length).toBeGreaterThan(45);
  expect(new Set(PAGES.map((p) => p.to)).size).toBe(PAGES.length);
});

it.each(PAGES)(
  "names $to the same in its tab, title and breadcrumb",
  async ({ to, tabbed, toc }) => {
    const hit = navOf(to)!;
    const name = i18n.t(pageTitleKey(hit));
    open(to);
    // 제목(h1)
    const heading = await screen.findByRole("heading", { level: 1 }, { timeout: 5000 });
    expect(heading).toHaveTextContent(name, { normalizeWhitespace: true });
    expect(heading.textContent).toBe(name);
    // 이동 경로 끝
    const crumbs = screen.getByRole("navigation", { name: "Breadcrumb" });
    const last = within(crumbs).getAllByRole("listitem").at(-1)!;
    expect(last).toHaveTextContent(name);
    expect(within(last).getByText(name)).toHaveAttribute("aria-current", "page");
    // 화면 안 탭(화면이 여럿인 항목) 또는 설정 목차
    if (toc) {
      const contents = await screen.findByRole("navigation", { name: "Settings contents" });
      if (hit.page !== hit.item.pages[0]) {
        expect(within(contents).getByRole("link", { current: "page" })).toHaveTextContent(name);
      }
    } else if (tabbed) {
      const tabs = screen.getByRole("navigation", { name: `${i18n.t(hit.item.key)} pages` });
      expect(within(tabs).getByRole("link", { current: "page" })).toHaveTextContent(name);
    }
  },
);

it("writes the notification target term one way in Korean", async () => {
  const ko = (await import("@/i18n/ko.json")).default;
  const text = JSON.stringify(ko);
  for (const old of ["알림 대상", "알림 받을 곳", "알릴 곳", "알림 곳"]) {
    expect(text).not.toContain(old);
  }
  expect(ko.nav.notificationTargets).toBe("알림 수신처");
  expect(ko.alerts.rules.targets).toBe("알림 수신처");
});

// 계획 85 리뷰 1: `nav`가 메뉴 표의 화면이 아니면(오타·상세 주소) 빈 제목 대신 개발·시험에서 던진다
it("rejects a PageHeader nav that is not a page of the menu table", () => {
  expect(navTitleKey("/networks")).toBe("nav.networks");
  expect(navTitleKey("/tasks")).toBe("nav.item.tasks");
  expect(() => navTitleKey("/netwroks")).toThrow(/not a page in layout\/nav\.ts/);
  // 상세 주소는 목록 화면이 아니다
  expect(() => navTitleKey("/vms/web")).toThrow();
});
