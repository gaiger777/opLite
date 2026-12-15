// SDN 켜기·자동 관리(계획 92-4): 작성기의 자동 관리(미리 보기·켜기 본문)와 직접 고르기, 준비 전 띠·SDN 끄기, 자동 관리 구획
// (기록·지금 다시·바꾸기·끄기), 손으로 세운 SDN의 켜기 카드, 처음 설정 도우미의 SDN 줄, 노드 목록 칩·중앙 넘기고 지우기,
// 처음 설정 네트워크 단계의 SDN 기본값. 옛 노드가 남은 클러스터(기능 `sdn-builtin` 없음)는 기존 시험(`SdnPage.test`)이 본다.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Node } from "@/api/types";
import { SetupModeProvider } from "@/components/setupMode";
import { NetworksPage } from "@/networks/NetworksPage";
import { NodeDetailPage } from "@/nodes/NodeDetailPage";
import { NodesPage } from "@/nodes/NodesPage";
import { SdnPage } from "@/sdn/SdnPage";
import { SetupGuide } from "@/settings/SetupGuide";
import { SdnLine } from "@/settings/SetupSdnLine";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, openPanel } from "@/test/composer";
import { readyChassis, sdnNode, sdnTask, sdnView, zoneView } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
  localStorage.clear();
});

/** `sdn-builtin`을 아는 노드(계획 92) */
function node(n: number, sdn?: Node["status"]["sdn"], extra: Partial<Node["status"]> = {}): Node {
  const x = sdnNode(n, sdn, extra);
  return { ...x, status: { ...x.status, features: ["sdn-builtin"] } };
}

function cluster(nodes: Node[]) {
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "ab:cd",
        leader: nodes[0]!.id,
        node: nodes[0]!.id,
        members: nodes.map((n) => ({
          id: n.id,
          name: n.name,
          address: n.spec.address,
          cluster_address: n.spec.address,
          cluster_addresses: [n.spec.address],
          voter: true,
          role: "voter",
          online: n.status.online,
          witness: false,
          fencing: null,
          version: "0.92.0",
        })),
      }),
    ),
  );
}

const AUTO_SPEC = { centrals: 3, replace_after_secs: 1800 };

it("turns SDN on with automatic management after a preview", async () => {
  const nodes = [node(1), node(2), node(3), node(4, undefined, { hypervisor: "qemu-hvf" })];
  mockLists({ node: nodes });
  cluster(nodes);
  const previews: unknown[] = [];
  const puts: unknown[] = [];
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json({ centrals: [], chassis: [], tasks: [] })),
    http.put(apiUrl("/sdn/auto"), async ({ request }) => {
      const body = await request.json();
      if (new URL(request.url).searchParams.get("dry_run") === "true") {
        previews.push(body);
        return HttpResponse.json({
          init_node: "n1",
          centrals_to_add: ["n2", "n3"],
          chassis_to_install: ["n2", "n3"],
          skipped: [{ node: "n4", reason: "macOS node" }],
        });
      }
      puts.push(body);
      return HttpResponse.json({ ...sdnView([], nodes), phase: "bootstrapping" });
    }),
  );
  renderPage(<SdnPage />);
  const user = userEvent.setup();
  expect(await screen.findByText(/Turn SDN on and Orbivisor sets it up by itself/)).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Turn on SDN" }));
  await screen.findByRole("button", { name: /^Management: Orbivisor manages it/ });
  // 직접 고르기 패널은 숨어 있다.
  expect(screen.queryByRole("button", { name: /^Central nodes: node-a/ })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^Central nodes: 3 central nodes/ })).toBeVisible();
  // 미리 보기(기본값)가 요약에
  await screen.findByRole(
    "button",
    { name: /^What happens: Connector on 2 · centrals 3 · left out 1/ },
    { timeout: 3000 },
  );
  expect(previews[0]).toEqual({ centrals: 3 });
  const what = await openPanel(user, "What happens");
  expect(within(what).getByText("node-a: the first central node and connector")).toBeVisible();
  expect(within(what).getByText("Left out: node-d — macOS node")).toBeVisible();
  await user.keyboard("{Escape}");
  // 목표 5, 첫 노드 node-b, node-c는 중앙으로 넣지 않음
  await choose(user, await openPanel(user, "Central nodes"), "5 central nodes");
  await choose(user, await openPanel(user, "First node"), "node-b");
  const out = await openPanel(user, "Nodes left out");
  await user.click(
    within(
      within(out).getByRole("listbox", { name: "Never a central node automatically" }),
    ).getByRole("option", { name: /node-c/ }),
  );
  await user.keyboard("{Escape}");
  await waitFor(() =>
    expect(previews.at(-1)).toEqual({ centrals: 5, node: "n2", no_central: ["n3"] }),
  );
  await expectNoAxeViolations(document.body, { disable: ["region"] });
  await user.click(screen.getByRole("button", { name: "Turn on" }));
  await waitFor(() => expect(puts).toEqual([{ centrals: 5, node: "n2", no_central: ["n3"] }]));
  expect(await screen.findByText(/SDN is being set up in the background/)).toBeInTheDocument();
});

it("still offers choosing the centrals manually and runs them in order", async () => {
  const nodes = [node(1)];
  mockLists({ node: nodes, task: [sdnTask("t-init", "sdn-init", "n1")] });
  cluster(nodes);
  const posts: unknown[] = [];
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json({ centrals: [], chassis: [], tasks: [] })),
    http.put(apiUrl("/sdn/auto"), () =>
      HttpResponse.json({ centrals_to_add: [], chassis_to_install: [], skipped: [] }),
    ),
    http.post(apiUrl("/sdn"), async ({ request }) => {
      posts.push(await request.json());
      return HttpResponse.json(sdnTask("t-init", "sdn-init", "n1"), { status: 202 });
    }),
  );
  renderPage(<SdnPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Turn on SDN" }));
  await choose(user, await openPanel(user, "Management"), "Choose manually");
  expect(await screen.findByRole("button", { name: /^Central nodes: node-a/ })).toBeVisible();
  expect(screen.queryByRole("button", { name: /^What happens/ })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Install" }));
  await waitFor(() => expect(posts).toEqual([{ node: "n1" }]));
});

it("shows the automatic setup before SDN is ready and turns SDN off", async () => {
  const nodes = [node(1), node(2)];
  mockLists({ node: nodes });
  cluster(nodes);
  let deleted = 0;
  server.use(
    http.get(apiUrl("/sdn"), () =>
      HttpResponse.json(
        deleted
          ? { centrals: [], chassis: [], tasks: [] }
          : {
              ...sdnView([], nodes),
              phase: "bootstrapping",
              init_node: "n1",
              last_error: "apt-get install failed: could not resolve deb.debian.org",
              auto: {
                spec: AUTO_SPEC,
                created_with_cluster: true,
                waiting:
                  "setting up OVN on node-a failed (attempt 2); next try in 9m: apt-get install failed",
                nodes: [
                  {
                    node: "n1",
                    name: "node-a",
                    state: {
                      role: "init",
                      attempts: 2,
                      next_at: 1795107585,
                      last_error: "apt-get install failed",
                    },
                  },
                ],
              },
            },
      ),
    ),
    http.delete(apiUrl("/sdn"), () => {
      deleted += 1;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<SdnPage />);
  const user = userEvent.setup();
  const band = await screen.findByRole("region", { name: "SDN is being set up automatically" });
  expect(band).toHaveTextContent("setting up OVN on node-a failed (attempt 2)");
  expect(screen.getByText(/apt-get install failed: could not resolve/)).toBeVisible();
  // 자동 관리 구획: 클러스터를 만들 때 켬, 첫 세우기 기록과 "지금 다시"
  const section = screen.getByRole("region", { name: "Automatic management" });
  expect(section).toHaveTextContent("Turned on when the cluster was created.");
  expect(section).toHaveTextContent(/Automatic install failed \(attempt 2\)/);
  expect(within(section).getByRole("button", { name: "Retry node-a now" })).toBeVisible();
  // 멈춘 세우기의 옛 "다시" 단추는 없다(구획의 "지금 다시"가 한다).
  expect(screen.queryByRole("button", { name: /^Retry on/ })).not.toBeInTheDocument();
  await expectNoAxeViolations(document.body, { disable: ["region"] });
  await user.click(within(band).getByRole("button", { name: "Turn SDN off" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Turn SDN off?" });
  await user.click(within(dialog).getByRole("button", { name: "Turn off" }));
  await waitFor(() => expect(deleted).toBe(1));
  expect(await screen.findByRole("button", { name: "Turn on SDN" })).toBeVisible();
});

it("shows the automatic work, retries a node, changes the settings and turns it off", async () => {
  const a = node(1, readyChassis(1, "leader"));
  const b = node(2, readyChassis(2, "follower"));
  const c = node(3, { chassis: "missing" });
  const nodes = [a, b, c];
  mockLists({ node: nodes });
  cluster(nodes);
  const calls: unknown[] = [];
  server.use(
    http.get(apiUrl("/sdn"), () =>
      HttpResponse.json(
        sdnView([a, b], nodes, {
          auto: {
            spec: { ...AUTO_SPEC, no_central: ["n2"] },
            waiting: "2 centrals: 1 more ready chassis needed for 3",
            last_action: "added central node-b",
            nodes: [
              {
                node: "n3",
                name: "node-c",
                state: {
                  role: "chassis",
                  attempts: 2,
                  next_at: 1795107585,
                  last_error: "could not resolve mirror",
                },
              },
            ],
          },
        }),
      ),
    ),
    http.post(apiUrl("/sdn/chassis"), async ({ request }) => {
      calls.push(["chassis", await request.json()]);
      return HttpResponse.json([sdnTask("t-c", "sdn-chassis-install", "n3")], { status: 202 });
    }),
    http.put(apiUrl("/sdn/auto"), async ({ request }) => {
      calls.push(["put", await request.json()]);
      return HttpResponse.json(sdnView([a, b], nodes));
    }),
    http.delete(apiUrl("/sdn/auto"), () => {
      calls.push(["off"]);
      return HttpResponse.json(sdnView([a, b], nodes));
    }),
  );
  renderPage(<SdnPage />);
  const user = userEvent.setup();
  const section = await screen.findByRole("region", { name: "Automatic management" });
  expect(section).toHaveTextContent("3 central nodes");
  expect(section).toHaveTextContent("30 minutes");
  expect(section).toHaveTextContent("Never a central node" + "node-b");
  expect(section).toHaveTextContent("2 centrals: 1 more ready chassis needed for 3");
  expect(section).toHaveTextContent("added central node-b");
  const chassis = screen.getByRole("table", { name: "Node connectors (chassis)" });
  const row = within(chassis).getByText("node-c").closest("tr")!;
  expect(row).toHaveTextContent(
    /Automatic install failed \(attempt 2\); next try .*could not resolve mirror/,
  );
  await user.click(within(row).getByRole("button", { name: "Retry node-c now" }));
  await waitFor(() => expect(calls).toEqual([["chassis", { nodes: ["n3"] }]]));
  await expectNoAxeViolations(document.body, { disable: ["region"] });

  await user.click(within(section).getByRole("button", { name: "Change" }));
  const dialog = await screen.findByRole("dialog", { name: "Change automatic management" });
  await user.selectOptions(within(dialog).getByLabelText("Target central nodes"), "5");
  await user.selectOptions(
    within(dialog).getByLabelText("Replace an offline central node after"),
    "3600",
  );
  await user.click(
    within(within(dialog).getByRole("group", { name: "No automatic connector" })).getByLabelText(
      "node-c",
    ),
  );
  await expectNoAxeViolations(dialog);
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(calls.at(-1)).toEqual([
      "put",
      { centrals: 5, replace_after_secs: 3600, no_chassis: ["n3"], no_central: ["n2"] },
    ]),
  );

  await user.click(within(section).getByRole("button", { name: "Turn off" }));
  const off = await screen.findByRole("alertdialog", { name: "Turn off automatic management?" });
  await user.click(within(off).getByRole("button", { name: "Turn off" }));
  await waitFor(() => expect(calls.at(-1)).toEqual(["off"]));
});

it("offers automatic management on a hand-managed SDN with a preview", async () => {
  const a = node(1, readyChassis(1, "leader"));
  const b = node(2);
  mockLists({ node: [a, b] });
  cluster([a, b]);
  const puts: [string | null, unknown][] = [];
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([a], [a, b]))),
    http.put(apiUrl("/sdn/auto"), async ({ request }) => {
      const dry = new URL(request.url).searchParams.get("dry_run");
      puts.push([dry, await request.json()]);
      return HttpResponse.json(
        dry
          ? { centrals_to_add: [], chassis_to_install: ["n2"], skipped: [] }
          : sdnView([a], [a, b], { auto: { spec: AUTO_SPEC, nodes: [] } }),
      );
    }),
  );
  renderPage(<SdnPage />);
  const user = userEvent.setup();
  const section = await screen.findByRole("region", { name: "Automatic management" });
  expect(section).toHaveTextContent("This SDN is managed by hand.");
  await user.click(within(section).getByRole("button", { name: "Turn on automatic management" }));
  const dialog = await screen.findByRole("dialog", { name: "Turn on automatic management?" });
  expect(await within(dialog).findByText("Connector (chassis): node-b")).toBeVisible();
  await expectNoAxeViolations(dialog);
  await user.click(within(dialog).getByRole("button", { name: "Turn on" }));
  await waitFor(() =>
    expect(puts).toEqual([
      ["true", {}],
      [null, {}],
    ]),
  );
});

it("hides automatic management while old nodes are left", async () => {
  const a = sdnNode(1, readyChassis(1, "leader"));
  mockLists({ node: [a, node(2)] });
  cluster([a]);
  server.use(http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([a], [a]))));
  renderPage(<SdnPage />);
  await screen.findByRole("table", { name: "Central nodes" });
  expect(screen.queryByRole("region", { name: "Automatic management" })).not.toBeInTheDocument();
});

describe("setup guide SDN line", () => {
  const steps = [{ id: "pool" as const, done: false, to: "/storage-pools", allowed: true }];
  function guide() {
    renderPage(
      <SetupGuide steps={steps} onHide={() => {}}>
        <SdnLine />
      </SetupGuide>,
    );
    return screen.findByRole("region", { name: "Setup guide" });
  }

  it("offers turning SDN on and remembers Later", async () => {
    mockLists({ node: [node(1)] });
    server.use(
      http.get(apiUrl("/sdn"), () => HttpResponse.json({ centrals: [], chassis: [], tasks: [] })),
    );
    const region = await guide();
    const line = await within(region).findByText("SDN (virtual networks)");
    expect(within(region).getByRole("link", { name: "Turn on SDN →" })).toHaveAttribute(
      "href",
      "/sdn?create=1",
    );
    await expectNoAxeViolations(region);
    await userEvent.click(within(region).getByRole("button", { name: "Later" }));
    expect(line).not.toBeInTheDocument();
    expect(localStorage.getItem(`opl.${ADMIN.user}.settings.setupGuide.sdn`)).toBe("later");
  });

  it("shows the setup in progress with its last error", async () => {
    const nodes = [node(1)];
    mockLists({ node: nodes });
    server.use(
      http.get(apiUrl("/sdn"), () =>
        HttpResponse.json({
          ...sdnView([], nodes),
          phase: "bootstrapping",
          last_error: "no OVN packages",
        }),
      ),
    );
    const region = await guide();
    expect(await within(region).findByText("Last error: no OVN packages")).toBeVisible();
    expect(within(region).getByRole("link", { name: "Open SDN status →" })).toHaveAttribute(
      "href",
      "/sdn",
    );
  });

  it("checks SDN off once it is ready", async () => {
    const a = node(1, readyChassis(1, "leader"));
    mockLists({ node: [a] });
    server.use(http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([a], [a]))));
    const region = await guide();
    expect(await within(region).findByText("Ready")).toBeVisible();
  });

  it("says nothing while old nodes are left", async () => {
    let asked = 0;
    mockLists({ node: [sdnNode(1)] });
    server.use(
      http.get(apiUrl("/sdn"), () => {
        asked += 1;
        return HttpResponse.json({ centrals: [], chassis: [], tasks: [] });
      }),
    );
    const region = await guide();
    await within(region).findByText("Storage pool");
    expect(within(region).queryByText("SDN (virtual networks)")).not.toBeInTheDocument();
    expect(asked).toBe(0);
  });
});

it("picks the overlay zone in the setup guide once SDN is ready", async () => {
  const a = node(1, readyChassis(1, "leader"));
  mockLists({ node: [a], network: [] });
  // 계획 107: 종류 대신 영역 — 쓸 수 있는 오버레이 영역이 있으면 그것
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([a], [a]))),
    http.get(apiUrl("/network-zones"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          zoneView("bridge-vmbr0", { kind: "bridge", bridge: "vmbr0" }),
          zoneView("overlay", { kind: "overlay" }),
        ],
      }),
    ),
  );
  renderPage(
    <SetupModeProvider>
      <NetworksPage />
    </SetupModeProvider>,
    { path: "/networks", url: "/networks?create=1&setup=network" },
  );
  await screen.findByRole("dialog", { name: "Create a network" });
  expect(screen.getByRole("button", { name: "Zone: overlay · Overlay (OVN)" })).toBeInTheDocument();
});

it("marks the automatic connector install in the node list", async () => {
  const a = node(1, readyChassis(1, "leader"));
  const b = node(2);
  const c = node(3, { chassis: "configuring" });
  mockLists({ node: [a, b, c] });
  cluster([a, b, c]);
  server.use(
    http.get(apiUrl("/sdn"), () =>
      HttpResponse.json(
        sdnView([a], [a, b, c], {
          auto: {
            spec: AUTO_SPEC,
            nodes: [
              { node: "n2", name: "node-b", state: { role: "chassis", attempts: 3 } },
              { node: "n3", name: "node-c", state: { role: "chassis", task: "t-c" } },
            ],
          },
        }),
      ),
    ),
  );
  renderPage(<NodesPage />);
  const table = await screen.findByRole("table", { name: "Nodes" });
  const row = (name: string) => within(table).getByText(name).closest("tr")!;
  await waitFor(() =>
    expect(row("node-b")).toHaveTextContent("Automatic install failed (attempt 3)"),
  );
  expect(row("node-c")).toHaveTextContent("Installing automatically");
  expect(row("node-a")).not.toHaveTextContent("Automatic");
});

it("hands the central role off before removing a node", async () => {
  const a = node(1, readyChassis(1, "leader"));
  const b = node(2, readyChassis(2, "follower"), { online: false });
  mockLists({
    node: [a, b],
    vm: [],
    task: [sdnTask("t-kick", "sdn-central-remove", "n1", { state: "succeeded" })],
  });
  cluster([a, b]);
  const calls: string[] = [];
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([a, b], [a, b]))),
    http.delete(apiUrl("/nodes/n2"), () => {
      calls.push("node");
      return calls.includes("central")
        ? HttpResponse.json({ warnings: [] })
        : HttpResponse.json(
            {
              code: "sdn_central_on_node",
              message: 'node "node-b" is an OVN central (10.0.0.2)',
            },
            { status: 409 },
          );
    }),
    http.delete(apiUrl("/sdn/centrals/:node"), () => {
      calls.push("central");
      return HttpResponse.json(sdnTask("t-kick", "sdn-central-remove", "n1"), { status: 202 });
    }),
  );
  renderPage(<NodeDetailPage />, { path: "/nodes/:name", url: "/nodes/node-b" });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove from cluster" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.type(within(dialog).getByLabelText("Type node-b to confirm"), "node-b");
  await user.click(within(dialog).getByRole("button", { name: "Remove from cluster" }));
  await user.click(
    await within(dialog).findByRole("button", { name: "Hand off the central role, then remove" }),
  );
  await waitFor(() => expect(calls).toEqual(["node", "central", "node"]));
  expect(await screen.findByText("moved")).toBeInTheDocument();
});
