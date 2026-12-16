import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { useState } from "react";
import { createMemoryRouter, RouterProvider } from "react-router";

import { createQueryClient } from "@/api/queryClient";
import { TaskIndexProvider } from "@/api/taskIndex";
import type { Principal, Resources, WatchKind } from "@/api/types";
import { AuthProvider } from "@/auth/AuthProvider";
import { RequireAuth } from "@/auth/RequireAuth";
import { Toaster } from "@/components/ui/sonner";
import { PageTabs } from "@/layout/PageTabs";
import { type PageViews, PageViewsContext } from "@/layout/pageViews";
import { TooltipProvider } from "@/components/ui/tooltip";
import { DensityProvider } from "@/lib/density";
import { ThemeProvider } from "@/lib/theme";
import { apiUrl, server } from "@/test/server";
import { VmActionHost } from "@/vms/VmActionHost";

const PATHS: Record<WatchKind, string> = {
  vm: "/vms",
  volume: "/volumes",
  "storage-pool": "/storage-pools",
  node: "/nodes",
  task: "/tasks",
  network: "/networks",
  snapshot: "/snapshots",
  "security-group": "/security-groups",
  backup: "/backups",
  "backup-job": "/backup-jobs",
  "vm-import": "/vm-imports",
  "ha-group": "/ha-groups",
  "placement-rule": "/placement-rules",
  folder: "/folders",
};

/** 목록 API의 응답을 정한다. 주지 않은 종류는 빈 목록이다. */
export function mockLists(lists: { [K in WatchKind]?: Partial<Resources[K]>[] }) {
  server.use(
    ...(Object.keys(PATHS) as WatchKind[]).map((kind) =>
      http.get(apiUrl(PATHS[kind]), () =>
        HttpResponse.json({ revision: 1, items: lists[kind] ?? [] }),
      ),
    ),
  );
}

export const ADMIN: Principal = {
  user: "00000000-0000-0000-0000-000000000001",
  name: "admin",
  role: "admin",
  node: { id: "n1", name: "node-a" },
};

/** 화면 하나를 라우터와 함께 그린다. `as`로 로그인한 사용자를 정한다. */
export function renderPage(
  element: React.ReactElement,
  { path = "/", url = path, as = ADMIN }: { path?: string; url?: string; as?: Principal } = {},
) {
  server.use(http.get(apiUrl("/auth/whoami"), () => HttpResponse.json(as)));
  const router = createMemoryRouter(
    [
      {
        element: <RequireAuth />,
        // 앱처럼 화면들 바깥에 Task 색인과 VM 대화상자 자리를 둔다.
        children: [
          {
            path,
            element: (
              <TaskIndexProvider>
                <WithViews>
                  <VmActionHost>{element}</VmActionHost>
                </WithViews>
              </TaskIndexProvider>
            ),
          },
        ],
      },
      { path: "*", element: <p>moved</p> },
    ],
    { initialEntries: [url] },
  );
  const queryClient = createQueryClient();
  const result = render(
    <ThemeProvider>
      <DensityProvider>
        <TooltipProvider>
          <QueryClientProvider client={queryClient}>
            <AuthProvider>
              <RouterProvider router={router} />
            </AuthProvider>
            <Toaster />
          </QueryClientProvider>
        </TooltipProvider>
      </DensityProvider>
    </ThemeProvider>,
  );
  return { ...result, router, queryClient };
}

/** 화면이 화면 탭 줄에 올린 보기(계획 110-7)를 셸처럼 화면 위에 그린다 — 보기가 있을 때만 */
function WithViews({ children }: { children: React.ReactNode }) {
  const [views, setViews] = useState<PageViews | null>(null);
  return (
    <PageViewsContext.Provider value={setViews}>
      {views && <PageTabs views={views} />}
      {children}
    </PageViewsContext.Provider>
  );
}

/**
 * 그 이름의 단추가 누를 수 있게 될 때까지 기다려 돌려준다. 화면의 주 단추는 목록을 읽는 동안 막힌 채 자리를 지키고(계획 85),
 * 목록이 비면 빈 상태 판의 단추로 바뀐다 — 읽는 중의 막힌 단추를 누르지 않게 한다.
 */
export async function findEnabledButton(name: string): Promise<HTMLElement> {
  return waitFor(() => {
    const button = screen.getByRole("button", { name });
    expect(button).toBeEnabled();
    return button;
  });
}
