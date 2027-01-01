import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { FlowSuggestion } from "@/flows/model";
import { SuggestionPage } from "@/flows/SuggestionPage";
import { SuggestionsPage } from "@/flows/SuggestionsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { folder, vm } from "@/test/fixtures";
import { FLOW_NODE, simulatedFlow, simulation, suggestion } from "@/test/flows";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => toast.dismiss());

const web1 = vm("web1", "running");
const web2 = vm("web2", "running");
const db1 = vm("db1", "running");
const prod = folder("prod");

const READY: Partial<FlowSuggestion["status"]> = {
  state: "ready",
  group_by: "label:tier",
  stats: { nics: 3, nics_observed: 3, nics_grouped: 3, flows: 40, connections: 1234 },
  groups: [
    {
      name: "web",
      security_group: "sg-web",
      basis: "label tier=web",
      sdn_only: true,
      members: [
        { vm: web1.id, name: "web1", nics: [0] },
        { vm: web2.id, name: "web2", nics: [0] },
      ],
    },
    {
      name: "db",
      security_group: "sg-db",
      basis: "label tier=db",
      sdn_only: true,
      members: [{ vm: db1.id, name: "db1", nics: [0] }],
    },
  ],
  rules: [
    {
      key: "web.0",
      group: "web",
      rule: { direction: "in", action: "accept", protocol: "tcp", ports: "443" },
      confidence: "high",
      score: 92,
      days: 14,
      members: 2,
      members_seen: 2,
      connections: 1200,
      flows: 30,
      flags: [],
      evidence: [
        {
          vm: web1.id,
          nic: 0,
          dir: "in",
          peer: "203.0.113.5/32",
          peer_ref: { kind: "external" },
          proto: 6,
          port: 443,
          count: 900,
          last_ms: Date.now(),
        },
      ],
    },
    {
      key: "db.0",
      group: "db",
      rule: {
        direction: "in",
        action: "accept",
        protocol: "tcp",
        ports: "5432",
        remote_group: "sg-web",
      },
      confidence: "low",
      score: 30,
      days: 2,
      members: 1,
      members_seen: 1,
      connections: 34,
      flows: 2,
      flags: ["sampled"],
      evidence: [],
    },
  ],
  fixes: [],
  warnings: [{ code: "short_window", message: "the window is 5.0 days" }],
} as unknown as Partial<FlowSuggestion["status"]>;

function setup(list: FlowSuggestion[]) {
  mockLists({ node: [FLOW_NODE], vm: [web1, web2, db1], folder: [prod] });
  server.use(
    http.get(apiUrl("/flow-suggestions"), () => HttpResponse.json({ revision: 1, items: list })),
    ...list.map((s) => http.get(apiUrl(`/flow-suggestions/${s.name}`), () => HttpResponse.json(s))),
  );
}

function detail(s: FlowSuggestion) {
  setup([s]);
  return renderPage(<SuggestionPage />, {
    path: "/flow-suggestions/:name",
    url: `/flow-suggestions/${s.name}`,
  });
}

describe("list", () => {
  it("lists suggestions with their state", async () => {
    setup([
      suggestion("tiers", { ...READY, state: "ready" }),
      suggestion("aging", { state: "stale" }),
      suggestion("broken", { state: "failed", error: "boom" }),
      suggestion("gone", { state: "dismissed" }),
    ]);
    const { container } = renderPage(<SuggestionsPage />, { path: "/flow-suggestions" });
    const table = await screen.findByRole("table", { name: "Firewall" });
    const tiers = await within(table).findByRole("row", { name: /tiers/ });
    expect(within(tiers).getByText("Ready")).toBeInTheDocument();
    expect(within(tiers).getByText("Folder /prod")).toBeInTheDocument();
    expect(within(table).getByRole("row", { name: /aging/ })).toHaveTextContent("Stale");
    expect(within(table).getByRole("row", { name: /broken/ })).toHaveTextContent("Failed");
    expect(within(table).getByRole("row", { name: /gone/ })).toHaveTextContent("Dismissed");
    await expectNoAxeViolations(container);
  });

  it("shows the empty state and creates a suggestion from one quick card", async () => {
    setup([]);
    let body: unknown;
    server.use(
      http.post(apiUrl("/flow-suggestions"), async ({ request }) => {
        body = await request.json();
        return HttpResponse.json({ id: "t1" }, { status: 202 });
      }),
    );
    const { router } = renderPage(<SuggestionsPage />, { path: "/flow-suggestions" });
    expect(await screen.findByText("No suggestions")).toBeInTheDocument();
    const user = userEvent.setup();
    await user.click(screen.getAllByRole("button", { name: "New suggestion" })[0]!);
    const card = await screen.findByRole("form", { name: "New suggestion" });
    await user.click(within(card).getByRole("button", { name: "Create" }));
    expect(await within(card).findByText("Pick the scope's target.")).toBeInTheDocument();
    await user.type(within(card).getByLabelText("Folder"), "/prod");
    // 묶기는 "자동", 나가기 규칙·이름은 칩 안
    await user.click(
      within(card).getByRole("button", { name: /^Group VMs by: Automatic \(auto:/ }),
    );
    await user.selectOptions(within(card).getByLabelText("Group VMs by"), "behavior");
    await user.click(within(card).getByRole("button", { name: /^Options:/ }));
    await user.click(within(card).getByLabelText(/Outbound rules too/));
    await user.click(within(card).getByRole("button", { name: /^Name:/ }));
    await user.type(within(card).getByLabelText("Name (optional)"), "tiers");
    await expectNoAxeViolations(card);
    const now = vi.spyOn(Date, "now").mockReturnValue(1_765_000_000_000);
    await user.click(within(card).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/flow-suggestions/tiers"));
    now.mockRestore();
    expect(body).toEqual({
      scope: { folder: prod.id, recursive: true },
      window: { from: 1_765_000_000 - 7 * 86_400, to: 1_765_000_000 },
      group_by: "behavior",
      egress: true,
      name: "tiers",
    });
  });

  it("sends only the scope, window and grouping when nothing else is chosen", async () => {
    setup([]);
    let body: unknown;
    server.use(
      http.post(apiUrl("/flow-suggestions"), async ({ request }) => {
        body = await request.json();
        return HttpResponse.json({ id: "t1" }, { status: 202 });
      }),
    );
    const { router } = renderPage(<SuggestionsPage />, { path: "/flow-suggestions" });
    const user = userEvent.setup();
    await user.click((await screen.findAllByRole("button", { name: "New suggestion" }))[0]!);
    const card = await screen.findByRole("form", { name: "New suggestion" });
    await user.type(within(card).getByLabelText("Folder"), "/prod");
    await user.clear(within(card).getByLabelText("Past days"));
    await user.type(within(card).getByLabelText("Past days"), "31");
    await user.keyboard("{Enter}");
    expect(await within(card).findByText("Use 1–30 days.")).toBeInTheDocument();
    await user.clear(within(card).getByLabelText("Past days"));
    await user.type(within(card).getByLabelText("Past days"), "14");
    const now = vi.spyOn(Date, "now").mockReturnValue(1_765_000_000_000);
    await user.keyboard("{Enter}");
    expect(
      (await screen.findAllByText("Started computing the suggestion."))[0],
    ).toBeInTheDocument();
    now.mockRestore();
    expect(body).toEqual({
      scope: { folder: prod.id, recursive: true },
      window: { from: 1_765_000_000 - 14 * 86_400, to: 1_765_000_000 },
      group_by: "auto",
    });
    // 이름이 없으면 목록에 남는다(카드는 다음 것을 기다린다)
    expect(router.state.location.pathname).toBe("/flow-suggestions");
  });

  it("says when the cluster does not know suggestions", async () => {
    setup([]);
    server.use(
      http.get(apiUrl("/nodes"), () =>
        HttpResponse.json({ code: "forbidden", message: "x" }, { status: 403 }),
      ),
      http.get(apiUrl("/flow-suggestions"), () =>
        HttpResponse.json(
          { code: "cluster_upgrading", message: "some nodes are older" },
          { status: 409 },
        ),
      ),
    );
    renderPage(<SuggestionsPage />, { path: "/flow-suggestions" });
    expect(await screen.findByText(/Some nodes do not know flow suggestions/)).toBeInTheDocument();
  });
});

describe("detail", () => {
  it("shows groups, rules, warnings and the evidence drawer", async () => {
    const { container } = detail(suggestion("tiers", READY));
    expect(await screen.findByRole("heading", { name: "tiers" })).toBeInTheDocument();
    expect(screen.getByText("NICs 3/3 · 1,234 connections")).toBeInTheDocument();
    expect(screen.getByText(/shorter than a week|the window is 5.0 days/)).toBeInTheDocument();
    const members = screen.getByRole("table", { name: /Groups/ });
    expect(within(members).getByRole("row", { name: /web1/ })).toHaveTextContent("sg-web");
    const rules = screen.getByRole("table", { name: /New group rules/ });
    const high = within(rules).getByRole("row", { name: /TCP 443/ });
    expect(within(high).getByText("High")).toBeInTheDocument();
    const low = within(rules).getByRole("row", { name: /TCP 5432/ });
    expect(within(low).getByText("Low")).toBeInTheDocument();
    expect(within(low).getByText("@sg-web")).toBeInTheDocument();
    expect(within(low).getByText("Sampled")).toBeInTheDocument();
    await expectNoAxeViolations(container);

    const user = userEvent.setup();
    await user.click(within(high).getByRole("button", { name: /Evidence/ }));
    const drawer = await screen.findByRole("dialog", { name: /Evidence/ });
    expect(within(drawer).getByText("203.0.113.5")).toBeInTheDocument();
    expect(within(drawer).getByText("900")).toBeInTheDocument();
  });

  it("drops a rule and moves a VM through PATCH with the revision", async () => {
    const s = suggestion("tiers", READY);
    const bodies: unknown[] = [];
    const ifMatch: (string | null)[] = [];
    server.use(
      http.patch(apiUrl(`/flow-suggestions/${s.id}`), async ({ request }) => {
        ifMatch.push(request.headers.get("if-match"));
        bodies.push(await request.json());
        return HttpResponse.json({ id: "t2" }, { status: 202 });
      }),
    );
    detail(s);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Drop rule db.0" }));
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect(bodies[0]).toEqual({ edits: { drop: ["db.0"], renames: {}, moves: {} } });
    expect(ifMatch[0]).toBe("3");
    await user.click(screen.getByRole("button", { name: "Move web2" }));
    await user.click(await screen.findByRole("menuitem", { name: "db" }));
    await waitFor(() => expect(bodies).toHaveLength(2));
    expect(bodies[1]).toEqual({ edits: { drop: [], renames: {}, moves: { [web2.id]: "db" } } });
  });

  it("recomputes a stale suggestion and shows a failed one", async () => {
    const s = suggestion("old", { ...READY, state: "stale" });
    let body: unknown;
    server.use(
      http.patch(apiUrl(`/flow-suggestions/${s.id}`), async ({ request }) => {
        body = await request.json();
        return HttpResponse.json({ id: "t3" }, { status: 202 });
      }),
    );
    detail(s);
    expect(await screen.findByText(/recompute before applying/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Apply" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Drop rule db.0" })).not.toBeInTheDocument();
    await userEvent.setup().click(screen.getByRole("button", { name: "Recompute" }));
    await waitFor(() => expect(body).toEqual({ recompute: true }));
  });

  it("shows why a suggestion failed", async () => {
    detail(suggestion("broken", { state: "failed", error: "scope has no VMs" }));
    expect(await screen.findByText(/The computation failed/)).toBeInTheDocument();
    expect(screen.getByText(/scope has no VMs/)).toBeInTheDocument();
  });

  it("shows a dismissed suggestion without actions", async () => {
    detail(suggestion("gone", { ...READY, state: "dismissed" }));
    expect(await screen.findByText(/Dismissed \(deleted after 30 days\)/)).toBeInTheDocument();
    for (const name of ["Simulate", "Apply", "Dismiss", "Recompute"]) {
      expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
    }
  });

  it("simulates with the real result shape and shows the blocked flows", async () => {
    const s = suggestion("tiers", READY);
    let body: unknown;
    server.use(
      http.post(apiUrl(`/flow-suggestions/${s.id}/simulate`), async ({ request }) => {
        body = await request.json();
        return HttpResponse.json(
          simulation(
            [
              {
                group: "sg-db",
                would_block: [
                  simulatedFlow({
                    vm: db1.id,
                    peer: "10.0.0.7/32",
                    peer_ref: { kind: "vm_hidden" },
                    count: 4,
                    last_ms: Date.now(),
                  }),
                ],
              },
              { group: "sg-web", would_block: [], newly_allowed: 2 },
            ],
            { unobserved_nics: 1, partly_observed_nics: 2, truncated: true },
          ),
        );
      }),
    );
    detail(s);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Simulate" }));
    const band = await screen.findByText(/4 connections in the window would be blocked/);
    expect(band).toHaveTextContent("2 newly allowed.");
    expect(band).toHaveTextContent("1 unobserved NIC is unknown.");
    expect(band).toHaveTextContent("2 NICs were observed for only part of this period.");
    expect(band).toHaveTextContent("Some nodes did not answer or records were cut");
    expect(body).toEqual({});
    await user.click(screen.getByRole("button", { name: "Show them" }));
    const drawer = await screen.findByRole("dialog", { name: /Evidence/ });
    expect(drawer).toHaveAccessibleDescription("Flows the new rules would block");
    expect(within(drawer).getByText("VM you cannot see")).toBeInTheDocument();
  });

  it("shows a simulate error from the server", async () => {
    const s = suggestion("tiers", READY);
    server.use(
      http.post(apiUrl(`/flow-suggestions/${s.id}/simulate`), () =>
        HttpResponse.json(
          { code: "suggestion_stale", message: "the security group sg-ssh changed" },
          { status: 409 },
        ),
      ),
    );
    detail(s);
    await userEvent.setup().click(await screen.findByRole("button", { name: "Simulate" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("the security group sg-ssh changed");
  });

  it("applies in audit mode, follows applying → applied and promotes to enforce", async () => {
    const now = Math.floor(Date.now() / 1000);
    const ready = suggestion("tiers", READY);
    const applied: Partial<FlowSuggestion["status"]> = {
      ...READY,
      state: "applied",
      applied: {
        at: now,
        task: "019a0f3c-0000-7000-800b-000000000004",
        mode: "audit",
        groups: [
          { id: "019a0f3c-0000-7000-8007-000000000001", name: "sg-web" },
          { id: "019a0f3c-0000-7000-8007-000000000002", name: "sg-db" },
        ],
        nics: [{ vm: web1.id, nic: 0 }],
        watch: "019a0f3c-0000-7000-8009-000000000001",
        monitor_until: now + 14 * 86_400,
        warnings: ["could not create the watch: 8 flow watches at most"],
      },
    };
    let current = ready;
    const calls: { path: string; body: unknown; ifMatch: string | null }[] = [];
    mockLists({ node: [FLOW_NODE], vm: [web1, web2, db1], folder: [prod] });
    server.use(
      http.get(apiUrl("/flow-suggestions"), () =>
        HttpResponse.json({ revision: 1, items: [current] }),
      ),
      http.get(apiUrl("/flow-suggestions/tiers"), () => HttpResponse.json(current)),
      http.get(apiUrl("/security-groups/:key/hits"), () =>
        HttpResponse.json({
          rules: [],
          default_in: { rule: 0, allowed: 0, denied: 0, would_deny: 0 },
          counted_nics: 1,
          total_nics: 1,
          incomplete_nodes: [],
          mode: "audit",
        }),
      ),
      http.post(apiUrl(`/flow-suggestions/${ready.id}/apply`), async ({ request }) => {
        calls.push({
          path: "apply",
          body: await request.json(),
          ifMatch: request.headers.get("if-match"),
        });
        current = suggestion("tiers", {
          ...READY,
          state: "applying",
          task: "019a0f3c-0000-7000-800b-000000000004",
        });
        return HttpResponse.json(
          {
            id: "019a0f3c-0000-7000-800b-000000000004",
            revision: 9,
            labels: {},
            spec: { op: { kind: "flow-suggestion-apply" }, target: ready.id },
            status: { state: "pending" },
          },
          { status: 202 },
        );
      }),
      http.post(apiUrl(`/flow-suggestions/${ready.id}/enforce`), () => {
        calls.push({ path: "enforce", body: null, ifMatch: null });
        current = suggestion("tiers", {
          ...applied,
          state: "enforced",
          applied: { ...applied.applied!, enforced_at: now + 60 },
        });
        return HttpResponse.json(current);
      }),
    );
    const { container } = renderPage(<SuggestionPage />, {
      path: "/flow-suggestions/:name",
      url: "/flow-suggestions/tiers",
    });
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Apply" }));
    const dialog = await screen.findByRole("dialog", { name: "Apply suggestion tiers" });
    expect(within(dialog).getByLabelText("Watch (days)")).toHaveValue(14);
    await user.click(within(dialog).getByLabelText("sg-db"));
    await user.click(within(dialog).getByRole("button", { name: "Apply in audit mode" }));
    expect(await screen.findByText("Apply flow suggestion tiers")).toBeInTheDocument();
    expect(calls[0]).toEqual({
      path: "apply",
      body: { mode: "audit", monitor_days: 14, groups: ["web"] },
      ifMatch: "3",
    });

    // 적용 중: 상태 띠 + Task 링크, 동작 단추 없음
    expect(await screen.findByText(/Applying… creating the groups/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "View task" })).toHaveAttribute(
      "href",
      expect.stringContaining("task=019a0f3c-0000-7000-800b-000000000004"),
    );
    for (const name of ["Simulate", "Apply", "Dismiss"]) {
      expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
    }

    // Task가 끝나 기록만 적용: 지켜보기 끝·경고·막힐 뻔한 것 띠(셈 중이라 2초마다 다시 읽음)
    current = suggestion("tiers", applied);
    expect(
      await screen.findByText(/Applied in audit mode/, {}, { timeout: 5_000 }),
    ).toBeInTheDocument();
    expect(screen.getByText(/Watching denied connections until/)).toBeInTheDocument();
    expect(
      screen.getByText("could not create the watch: 8 flow watches at most"),
    ).toBeInTheDocument();
    expect(await screen.findAllByText(/0 would deny · observed NICs 1\/1/)).toHaveLength(2);
    await expectNoAxeViolations(container);

    // 막힐 뻔한 것이 없으면 확인만으로 집행
    await user.click(screen.getByRole("button", { name: "Promote to enforce" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Enforce suggestion tiers?" });
    expect(within(confirm).queryByRole("textbox")).not.toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Enforce" }));
    expect(await screen.findByText("Suggestion tiers is enforced.")).toBeInTheDocument();
    expect(calls.map((c) => c.path)).toEqual(["apply", "enforce"]);
    expect(await screen.findByText(/Enforced .*\./)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Promote to enforce" })).not.toBeInTheDocument();
  }, 10_000);

  it("asks for the name before enforcing when something would have been blocked", async () => {
    const s = suggestion("tiers", {
      ...READY,
      state: "applied",
      applied: {
        at: Math.floor(Date.now() / 1000) - 3_600,
        task: "019a0f3c-0000-7000-800b-000000000004",
        mode: "audit",
        groups: [
          { id: "019a0f3c-0000-7000-8007-000000000001", name: "sg-web" },
          { id: "019a0f3c-0000-7000-8007-000000000002", name: "sg-db" },
        ],
        nics: [],
      },
    });
    setup([s]);
    server.use(
      http.get(apiUrl("/security-groups/:key/hits"), ({ params }) =>
        HttpResponse.json({
          rules: [],
          default_in: {
            rule: 0,
            allowed: 0,
            denied: 0,
            would_deny: params.key === "019a0f3c-0000-7000-8007-000000000002" ? 3 : 0,
          },
          counted_nics: 1,
          total_nics: 1,
          incomplete_nodes: [],
          mode: "audit",
        }),
      ),
      // 그 사이 다른 사람이 상태를 바꿨다 — 서버가 409로 알린다
      http.post(apiUrl(`/flow-suggestions/${s.id}/enforce`), () =>
        HttpResponse.json(
          { code: "suggestion_not_applied", message: "the suggestion is ready, not applied" },
          { status: 409 },
        ),
      ),
    );
    renderPage(<SuggestionPage />, {
      path: "/flow-suggestions/:name",
      url: "/flow-suggestions/tiers",
    });
    expect(await screen.findByText(/3 would deny · observed NICs 1\/1/)).toBeInTheDocument();
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Promote to enforce" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Enforce suggestion tiers?" });
    expect(within(dialog).getByText(/3 connections would have been blocked/)).toBeInTheDocument();
    const submit = within(dialog).getByRole("button", { name: "Enforce" });
    expect(submit).toBeDisabled();
    await user.type(within(dialog).getByRole("textbox"), "tiers");
    await user.click(submit);
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "the suggestion is ready, not applied",
    );
  });

  it("shows why the last apply was undone", async () => {
    detail(
      suggestion("tiers", {
        ...READY,
        error: "vm db1 changed; everything this apply changed was undone",
      }),
    );
    expect(
      await screen.findByText(/The last apply failed: vm db1 changed; everything/),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Apply" })).toBeInTheDocument();
  });
});
