import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { HaCheck, Node } from "@/api/types";
import { HaCheckEditorPage } from "@/ha-checks/HaCheckEditor";
import { expectNoAxeViolations } from "@/test/axe";
import { haCheck, NET_NODE, NODE, pool } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

// 계획 82-7: HA 검사 편집기(다중 조건 — 트리, 역할·대응, 관찰 모드, 지금 평가, 안전 검사, 저장)

const READY = (n: Node): Node => ({
  ...n,
  status: { ...n.status, features: ["ha-checks", "rule-builder"] },
});
const NODES: Node[] = [READY(NET_NODE), READY({ ...NODE, id: "n2", name: "node-b" })];
const POOLS = [
  pool("local"),
  pool("nas", { backend: { kind: "nfs", server: "nas", export: "/x" } }),
];

const RACK = haCheck("rack", 1, {
  role: "node",
  on_fail: "fence",
  grace_secs: 30,
  observe: true,
  target: undefined,
  when: {
    kind: "any",
    of: [
      { kind: "power_off" },
      {
        kind: "all",
        of: [
          { kind: "link", iface: "bond0" },
          { kind: "pool", name: "nas" },
        ],
      },
    ],
  },
});
delete (RACK.spec as { target?: unknown }).target;

const PREVIEW = {
  expression: "power_off or (link(bond0) and pool(nas))",
  nodes: [
    {
      node: "node-a",
      truth: "true",
      outcome: "respond",
      branches: ["link(bond0) and pool(nas)"],
      leaves: [
        { truth: "false", text: "power_off: no (the lease is alive)" },
        { truth: "true", text: "link(bond0): failing" },
        { truth: "true", text: "pool(nas): failing" },
      ],
    },
    {
      node: "node-b",
      truth: "unknown",
      outcome: "nothing",
      leaves: [
        { truth: "false", text: "power_off: no (the lease is alive)" },
        { truth: "unknown", text: "link(bond0): unknown" },
        { truth: "false", text: "pool(nas): ok" },
      ],
    },
  ],
  notes: [
    "nodes measure a condition only after the check is saved; new conditions use what other checks and the node's interfaces already show, or stay unknown",
  ],
};

function setup(
  checks: HaCheck[] = [],
  {
    nodes = NODES,
    preview = () => HttpResponse.json(PREVIEW),
  }: { nodes?: Node[]; preview?: (body: unknown) => Response } = {},
) {
  mockLists({ node: nodes, "storage-pool": POOLS });
  const sent: {
    previews: unknown[];
    saves: { method: string; body: unknown; ifMatch?: string }[];
  } = { previews: [], saves: [] };
  server.use(
    http.get(apiUrl("/ha-checks"), () => HttpResponse.json({ revision: 1, items: checks })),
    http.post(apiUrl("/ha-checks/-preview"), async ({ request }) => {
      const body = await request.json();
      sent.previews.push(body);
      return preview(body);
    }),
    http.post(apiUrl("/ha-checks"), async ({ request }) => {
      sent.saves.push({ method: "POST", body: await request.json() });
      return HttpResponse.json(RACK, { status: 201 });
    }),
    http.put(apiUrl("/ha-checks/:key"), async ({ request }) => {
      sent.saves.push({
        method: "PUT",
        body: await request.json(),
        ifMatch: request.headers.get("If-Match") ?? undefined,
      });
      return HttpResponse.json(RACK);
    }),
  );
  return sent;
}

function open(url = "/ha-checks/-new") {
  return renderPage(<HaCheckEditorPage />, { path: "/ha-checks/:name", url });
}

it("builds a check from several conditions, defaults to observe mode for fence and saves it", async () => {
  const sent = setup();
  const user = userEvent.setup();
  const { router } = open();
  await screen.findByLabelText("What it checks");
  // 처음 조건: 노드가 알린 첫 인터페이스의 링크
  const first = screen.getByRole("group", { name: "Condition 1: Link down" });
  expect(within(first).getByLabelText("Condition 1: Link down Interface")).toHaveValue("bond0");
  expect(screen.getByLabelText("What it checks")).toHaveValue("node");
  // 노드 전체: 경고·옮기기·전원 끄기(다른 노드에서 켜기는 없다)
  expect(
    within(screen.getByLabelText("On failure"))
      .getAllByRole("option")
      .map((o) => o.getAttribute("value")),
  ).toEqual(["warn", "migrate", "fence"]);
  expect(screen.getByRole("switch", { name: "Observe mode" })).not.toBeChecked();
  // 조건 더하기 → 둘째를 전원 꺼짐으로, 첫째를 "또는"이 아닌 "그리고" 묶음으로 감싸 풀 조건과 함께
  await user.click(screen.getByRole("button", { name: "Add a condition to the And group" }));
  await user.selectOptions(
    screen.getByLabelText("Condition 2: Link down Condition type"),
    "power_off",
  );
  await user.click(screen.getByRole("button", { name: "Any of these" }));
  await user.click(screen.getByRole("button", { name: "More for Condition 1: Link down" }));
  await user.click(await screen.findByRole("menuitem", { name: "Wrap in a group" }));
  const inner = screen.getByRole("region", { name: "And group" });
  const added = within(inner).getByRole("group", { name: "Condition 2: Link down" });
  await user.selectOptions(
    within(added).getByLabelText("Condition 2: Link down Condition type"),
    "pool",
  );
  await user.selectOptions(
    within(inner).getByLabelText("Condition 2: Storage pool unreachable Storage pool"),
    "nas",
  );
  // 공유 풀만 고른다
  expect(
    within(within(inner).getByLabelText("Condition 2: Storage pool unreachable Storage pool"))
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["Choose a shared pool", "nas"]);
  // 전원 끄기(위험 대응) → 새 검사는 관찰 모드로
  await user.selectOptions(screen.getByLabelText("On failure"), "fence");
  expect(screen.getByRole("switch", { name: "Observe mode" })).toBeChecked();
  await user.type(screen.getByLabelText("Wait time (seconds)"), "30");
  // 문장
  const sentence = screen.getByRole("region", { name: "In words" });
  expect(sentence).toHaveTextContent(
    "If this lasts more than 30 s, only record that it would power off the node and restart its HA VMs (observe mode):",
  );
  expect(sentence).toHaveTextContent("link bond0 is down, and");
  // 지금 평가(늦춰 한 번)
  const preview = screen.getByRole("region", { name: "Evaluate now" });
  await within(preview).findByText("node-a", {}, { timeout: 3000 });
  expect(sent.previews.at(-1)).toEqual({
    spec: {
      role: "node",
      on_fail: "fence",
      grace_secs: 30,
      observe: true,
      enabled: true,
      when: {
        kind: "any",
        of: [
          {
            kind: "all",
            of: [
              { kind: "link", iface: "bond0" },
              { kind: "pool", name: "nas" },
            ],
          },
          { kind: "power_off" },
        ],
      },
    },
  });
  expect(within(preview).getByText("would act")).toBeInTheDocument();
  expect(
    within(preview).getByText("Matching combination: link(bond0) and pool(nas)"),
  ).toBeInTheDocument();
  // 아는 덧말은 번역
  expect(within(preview).getByText(/Nodes measure new conditions only after/)).toBeInTheDocument();
  expect(screen.getByRole("region", { name: "Safety check" })).toHaveTextContent(
    "Passed. Every combination has direct evidence.",
  );
  // CLI로 보기
  await user.click(screen.getByText("Show as CLI"));
  expect(
    screen.getByText(
      "orbivisorctl ha-check create NAME --role node --on-fail fence --grace 30 --observe --when 'power_off or (link(bond0) and pool(nas))'",
    ),
  ).toBeInTheDocument();
  await expectNoAxeViolations(document.body, { disable: ["region"] });
  await user.type(screen.getByLabelText("Name"), "rack");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(sent.saves).toHaveLength(1));
  expect(sent.saves[0]).toMatchObject({
    method: "POST",
    body: { name: "rack", spec: { on_fail: "fence", observe: true } },
  });
  await waitFor(() => expect(router.state.location.pathname).toBe("/ha-checks"));
}, 15_000);

it("evaluates again only after a change and puts a node's values on the cards", async () => {
  const sent = setup([RACK]);
  const user = userEvent.setup();
  open("/ha-checks/rack");
  const preview = await screen.findByRole("region", { name: "Evaluate now" });
  await within(preview).findByText("node-a", {}, { timeout: 3000 });
  expect(sent.previews).toEqual([{ name: "rack", spec: { ...RACK.spec, enabled: true } }]);
  // 고른 노드의 잎 값이 카드에 붙는다
  await user.click(within(preview).getByRole("button", { name: /^node-a: True/ }));
  const link = screen.getByRole("group", { name: "Condition 2: Link down" });
  expect(within(link).getByText("True · link(bond0): failing")).toBeInTheDocument();
  // 바꾸고 되돌리면 같은 몸이라 다시 묻지 않는다
  const grace = screen.getByLabelText("Wait time (seconds)");
  await user.type(grace, "5");
  await user.type(grace, "{Backspace}");
  await new Promise((r) => setTimeout(r, 1000));
  expect(sent.previews).toHaveLength(1);
  await user.type(grace, "5");
  await waitFor(() => expect(sent.previews).toHaveLength(2), { timeout: 3000 });
  expect(sent.previews[1]).toMatchObject({ spec: { grace_secs: 305 } });
});

it("does not stay busy when an unanswered evaluation is dropped", async () => {
  let release: (() => void) | null = null;
  let first = true;
  const sent = setup([RACK], {
    preview: () => {
      if (first) {
        first = false;
        // 첫 묻기는 답하지 않은 채 둔다(아래에서 몸이 바뀐 뒤 버린다).
        return new Promise<Response>(
          (r) => (release = () => r(HttpResponse.json(PREVIEW))),
        ) as never;
      }
      return HttpResponse.json(PREVIEW);
    },
  });
  const user = userEvent.setup();
  open("/ha-checks/rack");
  const preview = await screen.findByRole("region", { name: "Evaluate now" });
  await waitFor(() => expect(sent.previews).toHaveLength(1), { timeout: 3000 });
  expect(within(preview).getByText("Evaluating…")).toBeInTheDocument();
  // 답을 기다리는 동안 바꿨다 되돌린다 — 버린 묻기 뒤에 같은 몸을 다시 묻는다.
  const grace = screen.getByLabelText("Wait time (seconds)");
  await user.type(grace, "5");
  await user.type(grace, "{Backspace}");
  await waitFor(() => expect(sent.previews).toHaveLength(2), { timeout: 3000 });
  await within(preview).findByText("node-a", {}, { timeout: 3000 });
  expect(within(preview).queryByText("Evaluating…")).toBeNull();
  release!();
});

it("marks the cards of a branch without direct evidence", async () => {
  setup([], {
    preview: () =>
      HttpResponse.json(
        {
          code: "bad_request",
          message:
            "the branch 'hardware(psu_redundancy) and hardware(fan)' has no direct evidence (a failed link, ping, pool or cluster link, or power off): hardware warnings or 'not' alone never trigger fence, use on_fail migrate or warn",
        },
        { status: 400 },
      ),
  });
  const user = userEvent.setup();
  open();
  await screen.findByLabelText("What it checks");
  await user.selectOptions(
    screen.getByLabelText("Condition 1: Link down Condition type"),
    "hardware",
  );
  await user.click(screen.getByRole("button", { name: "Add a condition to the And group" }));
  await user.selectOptions(
    screen.getByLabelText("Condition 2: Link down Condition type"),
    "hardware",
  );
  await user.selectOptions(screen.getByLabelText("Condition 2: Hardware problem Part"), "fan");
  await user.click(screen.getByRole("button", { name: "Add a condition to the And group" }));
  await user.selectOptions(screen.getByLabelText("On failure"), "fence");
  const safety = screen.getByRole("region", { name: "Safety check" });
  expect(
    await within(safety).findByText(
      /This combination has no direct evidence: hardware\(psu_redundancy\) and hardware\(fan\)/,
      {},
      { timeout: 3000 },
    ),
  ).toBeInTheDocument();
  const card = (n: number, kind: string) =>
    screen.getByRole("group", { name: `Condition ${n}: ${kind}` });
  expect(card(1, "Hardware problem")).toHaveAttribute("data-marked");
  expect(card(2, "Hardware problem")).toHaveAttribute("data-marked");
  expect(card(3, "Link down")).not.toHaveAttribute("data-marked");
});

it("keeps roles, actions and conditions compatible", async () => {
  setup([RACK]);
  const user = userEvent.setup();
  open("/ha-checks/rack");
  const role = await screen.findByLabelText("What it checks");
  // 풀 조건이 있으면 VM·관리 네트워크 역할은 고를 수 없다
  const option = (select: HTMLElement, value: string) =>
    within(select)
      .getAllByRole("option")
      .find((o) => o.getAttribute("value") === value) as HTMLOptionElement;
  expect(option(role, "vm").disabled).toBe(true);
  expect(option(role, "management").disabled).toBe(true);
  expect(option(role, "storage").disabled).toBe(false);
  // 스토리지 역할: 옮기기 없음, 전원 끄기는 그대로
  await user.selectOptions(role, "storage");
  const action = screen.getByLabelText("On failure");
  expect(within(action).queryByRole("option", { name: "Move (live migration)" })).toBeNull();
  expect(action).toHaveValue("fence");
  // 풀 조건을 빼면 VM 역할을 고를 수 있고, 그때 풀 종류는 흐리게
  await user.click(
    screen.getByRole("button", { name: "Remove Condition 3: Storage pool unreachable" }),
  );
  await user.selectOptions(role, "vm");
  const kind = screen.getByLabelText("Condition 1: Powered off (BMC) Condition type");
  expect(option(kind, "pool").disabled).toBe(true);
  // 관리 네트워크: 경고·전원 끄기만
  await user.selectOptions(role, "management");
  expect(
    within(action)
      .getAllByRole("option")
      .map((o) => o.getAttribute("value")),
  ).toEqual(["warn", "fence"]);
});

it("saves an edited check with its revision and shows a 409 while the cluster upgrades", async () => {
  const sent = setup([RACK]);
  server.use(
    http.put(apiUrl("/ha-checks/:key"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: "node node-b does not know rule-builder yet" },
        { status: 409 },
      ),
    ),
  );
  const user = userEvent.setup();
  open("/ha-checks/rack");
  await screen.findByLabelText("What it checks");
  expect(screen.getByRole("switch", { name: "Observe mode" })).toBeChecked();
  await user.click(screen.getByRole("switch", { name: "Observe mode" }));
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(
    await screen.findByText(
      "The cluster is being upgraded: node node-b does not know rule-builder yet",
    ),
  ).toBeInTheDocument();
  expect(sent.saves).toHaveLength(0);
});

it("puts the edited check with If-Match", async () => {
  const sent = setup([RACK]);
  const user = userEvent.setup();
  open("/ha-checks/rack");
  await screen.findByLabelText("What it checks");
  await user.click(screen.getByRole("switch", { name: "Observe mode" }));
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent.saves).toHaveLength(1));
  expect(sent.saves[0]!.ifMatch).toBe("1");
  const spec = (sent.saves[0]!.body as { spec: Record<string, unknown> }).spec;
  expect(spec.observe).toBeUndefined();
  expect(spec.when).toEqual(RACK.spec.when);
});

it("says which nodes must be upgraded first", async () => {
  setup([], { nodes: [READY(NODE), { ...NODE, id: "n2", name: "node-b" }] });
  open();
  expect(
    await screen.findByText(
      "Checks with several conditions need every node on the new version. Upgrade these nodes first: node-b",
    ),
  ).toBeInTheDocument();
});
