import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse, ws } from "msw";
import { createMemoryRouter, RouterProvider } from "react-router";

import { appRoutes } from "@/App";
import { createQueryClient } from "@/api/queryClient";
import type { Principal, Resources, WatchKind } from "@/api/types";
import { AuthProvider } from "@/auth/AuthProvider";
import { TooltipProvider } from "@/components/ui/tooltip";
import { DensityProvider } from "@/lib/density";
import { ThemeProvider } from "@/lib/theme";
import { fleetCluster } from "@/test/fleet";
import { NODE, remote, vm } from "@/test/fixtures";
import { ADMIN, mockLists } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { consoleUrl } from "@/vms/consoleUrl";

const LISTS: Record<WatchKind, string> = {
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

/** 원격 `b`의 중계 주소 */
const relay = (path: string) => apiUrl(`/remotes/b/api${path}`);

interface Seen {
  relayed: string[];
  watch: string[];
}

/**
 * 허브(이 클러스터)와 원격 `b`(중계)의 API를 정한다. 허브의 VM은 `local-vm`, 원격의 VM은 `remote-vm`이다. 중계로 간 요청과
 * 연 watch 주소를 모은다.
 */
function mockHubAndRemote(as: Principal): Seen {
  const seen: Seen = { relayed: [], watch: [] };
  mockLists({ vm: [vm("local-vm", "running")], node: [NODE] });
  const settings = { id: "s", name: "cluster", revision: 1, labels: {}, spec: {}, status: {} };
  server.use(
    http.get(apiUrl("/auth/whoami"), () => HttpResponse.json(as)),
    ws.link(`ws://${window.location.host}/api/v1/watch`).addEventListener("connection", () => {}),
    ws
      .link(new RegExp(`^ws://${window.location.host}/api/v1/remotes/b/api/watch`))
      .addEventListener("connection", ({ client }) => {
        seen.watch.push(client.url.toString());
      }),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "hub", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings)),
    http.get(apiUrl("/remotes"), () => HttpResponse.json({ revision: 1, items: [remote("b")] })),
    http.get(apiUrl("/fleet"), () =>
      HttpResponse.json({
        clusters: [fleetCluster("hub"), fleetCluster("Site B", { remote: "b", version: "0.91.0" })],
        generated_at: Date.now(),
      }),
    ),
    // 중계: 기록하고, 목록은 원격의 것(모르는 경로는 빈 답)
    http.all(new RegExp(`^${relay("")}/`), ({ request }) => {
      const url = new URL(request.url);
      const path = url.pathname.replace("/api/v1/remotes/b/api", "");
      seen.relayed.push(`${request.method} ${path}`);
      const kind = (Object.keys(LISTS) as WatchKind[]).find((k) => LISTS[k] === path);
      if (kind) {
        const items: { [K in WatchKind]?: Partial<Resources[K]>[] } = {
          vm: [vm("remote-vm", "running", { spec: { ...vm("x", "running").spec, node: "b1" } })],
          node: [{ ...NODE, name: "b1" }],
        };
        return HttpResponse.json({ revision: 7, items: items[kind] ?? [] });
      }
      if (path === "/permissions/mine") {
        return HttpResponse.json({ code: "not_found", message: "no" }, { status: 404 });
      }
      if (path === "/settings") return HttpResponse.json(settings);
      if (path === "/cluster") {
        return HttpResponse.json({ name: "Site B", ca_fingerprint: "y", node: "b1", members: [] });
      }
      return HttpResponse.json({ revision: 7, items: [] });
    }),
  );
  return seen;
}

function renderApp(url: string, as: Principal = ADMIN) {
  const seen = mockHubAndRemote(as);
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
  return { router, seen };
}

afterEach(() => localStorage.clear());

it("draws this cluster's VM list over the relay with scoped links and the remote banner", async () => {
  const { router, seen } = renderApp("/fleet/c/b/vms");
  const link = await screen.findByRole("link", { name: "remote-vm" }, { timeout: 3000 });
  expect(screen.queryByRole("link", { name: "local-vm" })).not.toBeInTheDocument();
  // 범위 안의 절대 링크는 범위 주소
  expect(link).toHaveAttribute("href", "/fleet/c/b/vms/remote-vm");
  const banner = screen.getByRole("region", { name: "Remote cluster: b" });
  // 판은 허브가 모은 요약의 것(없으면 원격 상태의 판)
  await waitFor(() => expect(banner).toHaveTextContent("Version 0.91.0"));
  expect(within(banner).getByRole("link", { name: "Open in b's web" })).toHaveAttribute(
    "href",
    "https://b.example:8006/vms",
  );
  expect(within(banner).getByRole("link", { name: "Fleet" })).toHaveAttribute("href", "/fleet");
  expect(seen.relayed).toContain("GET /vms");
  // 중계 watch: 허용 종류만(보기 목록 종류 없음), 원격 목록의 revision부터
  await waitFor(() => expect(seen.watch).toHaveLength(1));
  const watch = new URL(seen.watch[0]!);
  expect(watch.pathname).toBe("/api/v1/remotes/b/api/watch");
  expect(watch.searchParams.get("since")).toBe("7");
  const kinds = watch.searchParams.get("kinds")!.split(",");
  expect(kinds).toEqual(expect.arrayContaining(["vm", "node", "task", "settings"]));
  expect(kinds).not.toContain("router");
  // 링크를 누르면 범위 안의 VM 상세(권한 탭 없음)
  await userEvent.click(link);
  await waitFor(() => expect(router.state.location.pathname).toBe("/fleet/c/b/vms/remote-vm"), {
    timeout: 3000,
  });
  const tabs = await screen.findByRole("tablist", {}, { timeout: 3000 });
  expect(within(tabs).getByRole("tab", { name: "Overview" })).toBeInTheDocument();
  expect(within(tabs).queryByRole("tab", { name: "Permissions" })).not.toBeInTheDocument();
  // 원격 웹 링크는 같은 화면
  expect(screen.getByRole("link", { name: "Open in b's web" })).toHaveAttribute(
    "href",
    "https://b.example:8006/vms/remote-vm",
  );
});

it("hides write buttons from users who are not hub admins and does not ask remote permissions", async () => {
  const { seen } = renderApp("/fleet/c/b/vms", { ...ADMIN, role: "operator" });
  expect(await screen.findByRole("link", { name: "remote-vm" }, { timeout: 3000 })).toBeVisible();
  expect(
    screen.getByText("Read only: only administrators of this cluster make changes on remotes."),
  ).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "Create VM" })).not.toBeInTheDocument();
  expect(seen.relayed).not.toContain("GET /permissions/mine");
});

it("lets hub admins act as the remote token allows", async () => {
  const { seen } = renderApp("/fleet/c/b/vms");
  expect(await screen.findByRole("link", { name: "remote-vm" }, { timeout: 3000 })).toBeVisible();
  // 원격 권한(토큰 주인)을 묻고, 받지 못하면 읽기만
  await waitFor(() => expect(seen.relayed).toContain("GET /permissions/mine"));
  expect(
    screen.queryByText("Read only: only administrators of this cluster make changes on remotes."),
  ).not.toBeInTheDocument();
});

it("sends screens outside the drill-down table to the remote web", async () => {
  renderApp("/fleet/c/b/settings/users");
  expect(
    await screen.findByRole(
      "heading",
      { name: "This screen doesn't open over the relay" },
      { timeout: 3000 },
    ),
  ).toBeInTheDocument();
  expect(screen.getByText("Path /settings/users")).toBeInTheDocument();
});

it("says so when the remote does not exist", async () => {
  renderApp("/fleet/c/nope/vms");
  expect(
    await screen.findByRole(
      "heading",
      { name: "There is no remote cluster nope." },
      { timeout: 3000 },
    ),
  ).toBeInTheDocument();
});

it("relays the console WebSocket in a remote scope", () => {
  const target = vm("web", "running");
  expect(consoleUrl(target)).toBe(`ws://${window.location.host}/api/v1/vms/${target.id}/console`);
  expect(consoleUrl(target, "dr site")).toBe(
    `ws://${window.location.host}/api/v1/remotes/dr%20site/api/vms/${target.id}/console`,
  );
});
