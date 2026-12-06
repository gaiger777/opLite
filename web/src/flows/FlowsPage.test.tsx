import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node, Principal } from "@/api/types";
import { FlowsPage } from "@/flows/FlowsPage";
import type { FlowRow, FlowsResponse, FlowWatch } from "@/flows/model";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, securityGroup, vm } from "@/test/fixtures";
import { FLOW_NODE, flows, watch } from "@/test/flows";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const web1 = { ...vm("web1", "running"), labels: { tier: "web" } };
const app1 = { ...vm("app1", "running"), labels: { tier: "app" } };
const ssh = securityGroup("ssh");

const ROWS: FlowRow[] = [
  {
    vm: web1.id,
    dir: "in",
    peer: "203.0.113.5/32",
    peer_ref: { kind: "external" },
    proto: 6,
    port: 443,
    verdict: "allow",
    rule: `${ssh.id.replace(/-/g, "").slice(-12)}.0`,
    count: 1200,
    first_ms: Date.now() - 3_600_000,
    last_ms: Date.now() - 60_000,
  },
  {
    vm: app1.id,
    dir: "in",
    peer: "10.0.0.9/32",
    peer_ref: { kind: "vm_hidden" },
    proto: 6,
    port: 22,
    verdict: "deny",
    rule: "default-in",
    count: 3,
    first_ms: Date.now() - 3_600_000,
    last_ms: Date.now() - 60_000,
    sampled: true,
  },
];

function setup({
  rows = ROWS,
  res = {},
  watches = [watch("prod", 7)],
  node = FLOW_NODE,
}: {
  rows?: FlowRow[];
  res?: Partial<FlowsResponse>;
  watches?: FlowWatch[];
  node?: Node;
} = {}) {
  mockLists({ node: [node], vm: [web1, app1], "security-group": [ssh] });
  const seen: URL[] = [];
  server.use(
    http.get(apiUrl("/flow-watches"), () => HttpResponse.json({ revision: 1, items: watches })),
    http.get(apiUrl("/flows"), ({ request }) => {
      seen.push(new URL(request.url));
      return HttpResponse.json(flows(rows, res));
    }),
    http.get(apiUrl("/flows/live"), ({ request }) => {
      seen.push(new URL(request.url));
      return HttpResponse.json(flows(rows, { ...res, live: true }));
    }),
  );
  return seen;
}

function open(url = "/flows", as: Principal = ADMIN) {
  return renderPage(<FlowsPage />, { path: "/flows", url, as });
}

it("shows the flows with names, rule labels, hidden peers and badges", async () => {
  setup({ res: { incomplete_nodes: ["node-b"], truncated: true } });
  const { container } = open();
  const table = await screen.findByRole("table", { name: "Flows" });
  const web = await within(table).findByRole("row", { name: /web1/ });
  expect(within(web).getByText("203.0.113.5")).toBeInTheDocument();
  expect(within(web).getByText("External")).toBeInTheDocument();
  expect(within(web).getByText("TCP 443")).toBeInTheDocument();
  expect(within(web).getByText("ssh #1")).toBeInTheDocument();
  expect(within(web).getByText("Allowed")).toBeInTheDocument();
  const app = within(table).getByRole("row", { name: /app1/ });
  // 볼 수 없는 VM은 주소만
  expect(within(app).getByText("10.0.0.9")).toBeInTheDocument();
  expect(within(app).getByText("VM you cannot see")).toBeInTheDocument();
  expect(within(app).getByText("Default inbound drop")).toBeInTheDocument();
  expect(within(app).getByText("≈")).toBeInTheDocument();
  expect(screen.getByText(/Some nodes did not answer.*node-b/)).toBeInTheDocument();
  expect(screen.getByText(/Too many rows/)).toBeInTheDocument();
  expect(screen.getByText(/Some rows include connections the rate limit/)).toBeInTheDocument();
  expect(screen.getByText("Watching: 1 — prod ends in 7 days")).toBeInTheDocument();
  // 방화벽 탭 셋
  const tabs = screen.getByRole("navigation", { name: /Firewall/ });
  expect(
    within(tabs)
      .getAllByRole("link")
      .map((a) => a.textContent),
  ).toEqual(["Security groups", "Flows", "Suggestions"]);
  expect(within(tabs).getByRole("link", { name: "Flows" })).toHaveAttribute("aria-current", "page");
  await expectNoAxeViolations(container);
});

it("sends the scope, period, verdict and grouping as the query", async () => {
  const seen = setup();
  open(`/flows?vm=${web1.id}`);
  await screen.findByRole("table", { name: "Flows" });
  expect(seen.at(-1)!.searchParams.get("vm")).toBe(web1.id);
  expect(seen.at(-1)!.searchParams.get("group_by")).toBe("flow");
  // 기본 24시간은 시간 칸으로 자른 범위
  expect(Number(seen.at(-1)!.searchParams.get("to")) % 3_600_000).toBe(3_599_999);
  const user = userEvent.setup();
  await user.selectOptions(screen.getByLabelText("Verdict"), "deny,would_deny");
  await waitFor(() => expect(seen.at(-1)!.searchParams.get("verdict")).toBe("deny,would_deny"));
  await user.selectOptions(screen.getByLabelText("Group by"), "peer");
  await waitFor(() => expect(seen.at(-1)!.searchParams.get("group_by")).toBe("peer"));
  // 묶기가 남긴 열만
  expect(await screen.findByRole("columnheader", { name: "Peer" })).toBeInTheDocument();
  expect(screen.queryByRole("columnheader", { name: "Service" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("radio", { name: "1 hour" }));
  await waitFor(() => expect(seen.at(-1)!.pathname).toMatch(/\/flows\/live$/));
  expect(seen.at(-1)!.searchParams.get("minutes")).toBe("60");
});

it("draws the group graph from VM pairs", async () => {
  const seen = setup({
    rows: [
      { ...ROWS[0]!, rule: undefined },
      {
        vm: app1.id,
        dir: "in",
        peer_ref: { kind: "vm", id: web1.id },
        proto: 6,
        port: 8080,
        verdict: "would_deny",
        count: 5,
        first_ms: 0,
        last_ms: 0,
      },
    ],
  });
  open("/flows?view=graph");
  const graph = await screen.findByRole("img", { name: "Flow graph: 3 boxes, 2 connections" });
  expect(graph).toBeInTheDocument();
  expect(seen.at(-1)!.searchParams.get("group_by")).toBe("vm_pair");
  expect(seen.at(-1)!.searchParams.get("limit")).toBe("10000");
  // 레이블 tier가 있으면 그것으로 묶는다
  expect(screen.getByLabelText("Boxes by")).toHaveValue("label:tier");
  expect(screen.getByText("Outside → web: TCP 443 (1200 connections)")).toBeInTheDocument();
  expect(screen.getByText("web → app: TCP 8080 (5 connections)")).toBeInTheDocument();
});

it("asks to start a watch when none is on and starts one from the quick card", async () => {
  setup({ rows: [], watches: [] });
  open();
  expect(await screen.findByText("No flow watch is on")).toBeInTheDocument();
  expect(screen.getByText(/No flow watch is on — flows are recorded/)).toBeInTheDocument();
  let body: unknown;
  server.use(
    http.post(apiUrl("/flow-watches"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(watch("new", 7), { status: 201 });
    }),
  );
  const now = vi.spyOn(Date, "now").mockReturnValue(1_765_000_000_000);
  const user = userEvent.setup();
  await user.click(screen.getAllByRole("button", { name: "Watch flows" })[0]!);
  const card = await screen.findByRole("form", { name: "Watch flows" });
  // 첫 칸(범위 종류)에 초점, 기간·기록은 "자동" 칩
  await waitFor(() => expect(within(card).getByLabelText("Scope kind")).toHaveFocus());
  expect(
    within(card).getByRole("button", {
      name: "Days: 7 days (auto: A week catches weekly jobs (weekend work, backups))",
    }),
  ).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: "Create" }));
  expect(await within(card).findByText("Pick the scope's target.")).toBeInTheDocument();
  await user.selectOptions(within(card).getByLabelText("Scope kind"), "vm");
  // 대상은 쳐서 찾는다(이름으로 고르고 id로 보냄)
  await user.type(within(card).getByLabelText("VM"), "web1{Enter}");
  expect((await screen.findAllByText("Watching for 7 days."))[0]).toBeInTheDocument();
  expect(body).toEqual({
    scope: { vms: [web1.id], recursive: true },
    until: 1_765_000_000 + 7 * 86_400,
    log: { allowed: true, denied: true },
  });
  now.mockRestore();
  await expectNoAxeViolations(card);
  // Esc는 접기 — 초점은 머리의 단추로
  await user.keyboard("{Escape}");
  await waitFor(() => expect(card).not.toBeInTheDocument());
});

it("opens the watch card from the address with a note and only denied flows", async () => {
  setup({ rows: [], watches: [] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/flow-watches"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(watch("new", 3), { status: 201 });
    }),
  );
  renderPage(<FlowsPage />, { path: "/flows", url: `/flows?vm=${web1.id}&create=1` });
  const card = await screen.findByRole("form", { name: "Watch flows" });
  const user = userEvent.setup();
  // 흐름 화면의 범위로 채움
  await waitFor(() => expect(within(card).getByLabelText("VM")).toHaveValue("web1"));
  await user.click(within(card).getByRole("button", { name: /^Days:/ }));
  await user.clear(within(card).getByLabelText("Days"));
  await user.type(within(card).getByLabelText("Days"), "3");
  await user.click(within(card).getByRole("button", { name: /^Record:/ }));
  await user.click(within(card).getByLabelText("Allowed connections"));
  await user.click(within(card).getByRole("button", { name: /^Note \(optional\):/ }));
  await user.type(within(card).getByLabelText("Note (optional)"), "  before cutover ");
  const now = vi.spyOn(Date, "now").mockReturnValue(1_765_000_000_000);
  await user.click(within(card).getByRole("button", { name: "Create" }));
  expect((await screen.findAllByText("Watching for 3 days."))[0]).toBeInTheDocument();
  now.mockRestore();
  expect(body).toEqual({
    scope: { vms: [web1.id], recursive: true },
    until: 1_765_000_000 + 3 * 86_400,
    log: { allowed: false, denied: true },
    note: "before cutover",
  });
});

it("says when the cluster does not know flows yet", async () => {
  setup({ node: NODE });
  open();
  expect(
    await screen.findByText("This cluster does not know flow observation yet"),
  ).toBeInTheDocument();
  // 흐름 탭은 감춘다 — 보안 그룹 탭 하나뿐이면 탭 줄이 없다
  expect(screen.queryByRole("navigation", { name: /Firewall/ })).not.toBeInTheDocument();
});

it("says when an old server has no flow API", async () => {
  setup();
  server.use(
    http.get(apiUrl("/nodes"), () =>
      HttpResponse.json({ code: "forbidden", message: "x" }, { status: 403 }),
    ),
    http.get(apiUrl("/flow-watches"), () =>
      HttpResponse.json({ code: "not_found", message: "no API at /flow-watches" }, { status: 404 }),
    ),
  );
  open();
  expect(
    await screen.findByText("This cluster does not know flow observation yet"),
  ).toBeInTheDocument();
});

it("says when the user cannot see flows", async () => {
  setup();
  open("/flows", { ...ADMIN, role: "viewer" });
  expect(await screen.findByText("You cannot see flows")).toBeInTheDocument();
});
