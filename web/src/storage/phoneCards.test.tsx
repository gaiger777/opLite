// 계획 85-5: 스토리지·네트워크 목록은 휴대폰(768px 미만)에서 카드다 — 카드마다 이름과 주 동작(이름 있는 단추) + ⋯.
import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import { ImagesPage } from "@/images/ImagesPage";
import { LoadBalancersPage } from "@/lb/LoadBalancersPage";
import { NetworksPage } from "@/networks/NetworksPage";
import { FloatingIpsPage } from "@/routing/FloatingIpsPage";
import { RoutersPage } from "@/routing/RoutersPage";
import { SecurityGroupsPage } from "@/security-groups/SecurityGroupsPage";
import { PoolsPage } from "@/storage/PoolsPage";
import { VolumesPage } from "@/storage/VolumesPage";
import { TemplatesPage } from "@/templates/TemplatesPage";
import {
  floatingIpView,
  isoVolume,
  lbView,
  NODE,
  pool,
  poolState,
  routerView,
  securityGroup,
  vm,
  volume,
} from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

let original: typeof window.matchMedia;
beforeEach(() => {
  original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(max-width: 767px)",
  })) as typeof window.matchMedia;
});
afterEach(() => {
  window.matchMedia = original;
});

/** 목록 `list`의 카드 가운데 `name`이 든 것 */
async function card(list: string, name: string) {
  const cards = await screen.findByRole("list", { name: list });
  await within(cards).findAllByText(name);
  return within(cards)
    .getAllByRole("listitem")
    .find((c) => within(c).queryAllByText(name).length > 0)!;
}

const tmpl = {
  ...vm("tmpl", "stopped"),
  spec: {
    ...vm("tmpl", "stopped").spec,
    template: true,
    disks: [{ volume: "tmpl-root", bus: "virtio-blk" as const }],
  },
};

it.each([
  ["Storage pools", "local", null, () => <PoolsPage />],
  ["Disks (volumes)", "data", "Resize data", () => <VolumesPage />],
  ["Networks", "lan", null, () => <NetworksPage />],
  ["Firewall", "ssh", null, () => <SecurityGroupsPage />],
  ["Images", "alpine", null, () => <ImagesPage />, "/images?tab=iso"],
  ["Templates", "tmpl", "Deploy tmpl", () => <TemplatesPage />],
  ["Routers", "r1", null, () => <RoutersPage />],
  ["Floating IPs", "203.0.113.120", "Attach 203-0-113-120", () => <FloatingIpsPage />],
  ["Load balancers", "web-lb", "Edit web-lb", () => <LoadBalancersPage />],
  [
    "Images",
    "Ubuntu 24.04 LTS",
    "Download Ubuntu 24.04 LTS (x86_64)",
    () => <ImagesPage />,
    "/images?tab=catalog",
  ],
] as const)(
  "shows %s as phone cards with the main action",
  async (list, name, primary, page, url?: string) => {
    mockLists({
      "storage-pool": [pool("local")],
      node: [{ ...NODE, status: { ...NODE.status, pools: { local: poolState("local") } } }],
      volume: [volume("data", "local"), isoVolume("alpine", "local"), volume("tmpl-root", "local")],
      network: [
        {
          id: "019a0f3c-0000-7000-8003-000000000001",
          name: "lan",
          revision: 1,
          labels: {},
          spec: { bridge: "vmbr0" },
          status: {},
        },
      ],
      "security-group": [securityGroup("ssh")],
      vm: [tmpl],
    });
    server.use(
      http.get(apiUrl("/routers"), () =>
        HttpResponse.json({ revision: 1, items: [routerView("r1")], routed: [] }),
      ),
      http.get(apiUrl("/floating-ips"), () =>
        HttpResponse.json({ revision: 1, items: [floatingIpView("203.0.113.120", "ext")] }),
      ),
      http.get(apiUrl("/load-balancers"), () =>
        HttpResponse.json({
          revision: 1,
          items: [lbView("web-lb", { network: "t1", vip: "10.10.0.50", listeners: [] })],
        }),
      ),
      http.get(apiUrl("/image-catalog"), () =>
        HttpResponse.json({
          revision: 1,
          items: [
            {
              id: "ubuntu-24.04",
              title: "Ubuntu 24.04 LTS",
              os: "ubuntu",
              version: "24.04",
              arch: "x86_64",
              url: "https://x/y.img",
              checksum: { kind: "sha256", value: "a".repeat(64) },
              source_format: "qcow2",
              firmware: "uefi",
              min_size_bytes: 1,
              source: "builtin",
              volumes: [],
            },
          ],
        }),
      ),
    );
    renderPage(page(), url ? { path: "/images", url } : undefined);
    const item = await card(list, name);
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    if (primary) {
      expect(await within(item).findByRole("button", { name: primary })).toBeInTheDocument();
    } else {
      expect(within(item).getByRole("button", { name: `Actions for ${name}` })).toBeInTheDocument();
    }
  },
);
