import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SettingsPage } from "@/settings/SettingsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 3,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

const VIEWER = { ...ADMIN, role: "viewer" } as const;

/** `GET /cluster`의 멤버 하나 */
function member(id: string, name: string, role: "voter" | "learner" | "observer", witness = false) {
  return {
    id,
    name,
    role,
    voter: role === "voter",
    witness,
    online: true,
    cluster_address: `${id}:7001`,
    cluster_addresses: [`${id}:7001`],
  };
}

/** 노드 6대: 투표 멤버 셋(리더 n1, 위트니스 w1), learner 둘, 관찰 노드 하나 */
const SIX = [
  member("n1", "node-a", "voter"),
  member("n2", "node-b", "voter"),
  member("w1", "witness-1", "voter", true),
  member("n3", "node-c", "learner"),
  member("n4", "node-d", "learner"),
  member("n5", "node-e", "observer"),
];

function setup({
  settings = SETTINGS as object,
  members = SIX,
  patch,
}: {
  settings?: object;
  members?: object[];
  patch?: () => Response;
} = {}) {
  const patches: unknown[] = [];
  mockLists({
    node: [
      { ...NODE, labels: { zone: "rack-a" } },
      { ...NODE, id: "n2", name: "node-b", labels: { zone: "rack-b" } },
    ],
  });
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings)),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", leader: "n1", members }),
    ),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      patches.push(await request.json());
      return patch?.() ?? HttpResponse.json({ ...settings, revision: 4 });
    }),
  );
  return patches;
}

const card = () => screen.findByRole("region", { name: "Cluster quorum" });
const bar = () => screen.getByRole("region", { name: "Save changes" });
const saveAll = () => userEvent.click(within(bar()).getByRole("button", { name: "Save" }));

it("shows the limit with live membership and saves a new limit", async () => {
  const patches = setup();
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  // 저장한 적 없으면 기본 3(사용자 2026-12-23)
  expect(within(quorum).getByText("Up to 3")).toBeInTheDocument();
  expect(within(quorum).getByText("Default")).toBeInTheDocument();
  expect(within(quorum).getByRole("radio", { name: "3" })).toBeChecked();
  expect(
    within(quorum).getByText("3 voters — cluster management keeps working with up to 1 down."),
  ).toBeInTheDocument();
  // 과반을 잃으면 생기는 일, 역할 넷과 권장 구성(사용자 2026-12-21)
  expect(within(quorum).getByText(/If a majority goes down \(e\.g\. 2 of 3\)/)).toBeInTheDocument();
  expect(within(quorum).getByText(/^Standby member \(learner\)/)).toBeInTheDocument();
  expect(within(quorum).getByText(/^Observer —/)).toBeInTheDocument();
  expect(within(quorum).getByText("3–6 nodes: 3")).toBeInTheDocument();
  // 지금 멤버십: 역할별 수와 투표 멤버(zone·리더·위트니스)
  const live = await within(quorum).findByRole("group", { name: "Current membership" });
  expect(live).toHaveTextContent("Voters 3 · standby members (learners) 2 · observers 1");
  expect(live).toHaveTextContent("node-a· rack-a· leader");
  expect(live).toHaveTextContent("node-b· rack-b");
  expect(live).toHaveTextContent("witness-1· witness");
  expect(live).not.toHaveTextContent("node-c");
  // 상한 3, 투표 멤버 3 — 알림 없음
  expect(within(quorum).queryByText(/always odd/)).not.toBeInTheDocument();
  await expectNoAxeViolations(quorum);

  await userEvent.click(within(quorum).getByRole("radio", { name: "5" }));
  expect(
    within(quorum).getByText("5 voters — cluster management keeps working with up to 2 down."),
  ).toBeInTheDocument();
  expect(bar()).toHaveTextContent("1 change — Voting members");
  await saveAll();
  expect(await screen.findByText("Settings saved.")).toBeInTheDocument();
  expect(patches).toEqual([{ voters: 5 }]);
});

it("tells how many voters there really are — always odd", async () => {
  setup({
    settings: { ...SETTINGS, spec: { ...SETTINGS.spec, voters: 5 } },
    members: [
      member("n1", "node-a", "voter"),
      member("n2", "node-b", "voter"),
      member("n3", "node-c", "voter"),
      member("n4", "node-d", "learner"),
    ],
  });
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  expect(within(quorum).getByRole("radio", { name: "5" })).toBeChecked();
  expect(
    await within(quorum).findByText(
      "With 4 nodes there are 3 voters (always odd, limit 5). Voters grow as nodes join.",
    ),
  ).toBeInTheDocument();
  await userEvent.click(within(quorum).getByRole("radio", { name: "3" }));
  expect(within(quorum).queryByText(/always odd/)).not.toBeInTheDocument();
});

// 계획 142: 노드 2대 이하는 고를 것 없이 투표 멤버 1, 대기 노드가 넘겨받는다. 이 노드의 넘겨받기 자리를 보인다.
it("has nothing to choose with two nodes and shows the takeover state", async () => {
  setup({
    settings: { ...SETTINGS, spec: { ...SETTINGS.spec, voters: 1 } },
    members: [member("n1", "node-a", "voter"), member("n2", "node-b", "learner")],
  });
  let promoted: unknown = null;
  server.use(
    http.get(apiUrl("/cluster/failover"), () =>
      HttpResponse.json({
        role: "standby",
        peer: "node-a",
        peer_reachable: false,
        unreachable_secs: 75,
        takeover_after_secs: 60,
        problem: "no_fencing",
        can_promote: true,
      }),
    ),
    http.post(apiUrl("/cluster/promote"), async ({ request }) => {
      promoted = await request.json();
      return new HttpResponse(null, { status: 202 });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  expect(
    await within(quorum).findByText("1 now, automatic · up to 3 from 3 nodes"),
  ).toBeInTheDocument();
  // 노드 2대 이하도 3대 이상이 될 때의 상한(3·5)을 고를 수 있다.
  expect(within(quorum).getAllByRole("radio")).toHaveLength(2);
  expect(within(quorum).getByRole("radio", { name: "3" })).toBeChecked();
  expect(
    within(quorum).getByText(/^With 2 nodes or fewer there is always 1 voter/),
  ).toBeInTheDocument();
  expect(within(quorum).queryByText(/always odd/)).not.toBeInTheDocument();
  const takeover = await within(quorum).findByRole("group", { name: "Two-node takeover" });
  expect(takeover).toHaveTextContent(
    "This node is the standby and takes over if the primary node-a goes down.",
  );
  expect(takeover).toHaveTextContent("node-a has not answered for 75s.");
  expect(takeover).toHaveTextContent("Takes over when the primary has not answered for 60s.");
  expect(takeover).toHaveTextContent(/node-a has no fencing/);
  await expectNoAxeViolations(quorum);

  // 손으로 올리기: 상대 이름을 써야 한다
  await userEvent.click(within(takeover).getByRole("button", { name: "Take over on this node" }));
  const dialog = await screen.findByRole("alertdialog");
  const confirm = within(dialog).getByRole("button", { name: "Take over on this node" });
  expect(confirm).toBeDisabled();
  await userEvent.type(within(dialog).getByRole("textbox"), "node-a");
  await userEvent.click(confirm);
  await vi.waitFor(() => expect(promoted).toEqual({ confirm: "node-a" }));
});

it("shows an old stored 7 as 5, the limit the server uses", async () => {
  setup({ settings: { ...SETTINGS, spec: { ...SETTINGS.spec, voters: 7 } } });
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  expect(within(quorum).getByRole("radio", { name: "5" })).toBeChecked();
  expect(within(quorum).queryByRole("radio", { name: "7" })).not.toBeInTheDocument();
});

it("shows an old stored 1 as 3 when there are more than two nodes", async () => {
  setup({ settings: { ...SETTINGS, spec: { ...SETTINGS.spec, voters: 1 } } });
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  expect(within(quorum).getByRole("radio", { name: "3" })).toBeChecked();
  expect(within(quorum).queryByRole("radio", { name: "1" })).not.toBeInTheDocument();
});

it("is read-only for users who cannot change settings", async () => {
  setup();
  renderPage(<SettingsPage />, { path: "/settings/ha", as: VIEWER });
  const quorum = await card();
  for (const n of ["3", "5"]) {
    expect(within(quorum).getByRole("radio", { name: n })).toBeDisabled();
  }
});

it("shows the server's validation error on the card", async () => {
  const patches = setup({
    patch: () =>
      HttpResponse.json(
        { code: "bad_request", message: "voters must be 3 or 5 (got 4)" },
        { status: 400 },
      ),
  });
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  await userEvent.click(within(quorum).getByRole("radio", { name: "5" }));
  await saveAll();
  expect(await within(quorum).findByRole("alert")).toHaveTextContent(
    "voters must be 3 or 5 (got 4)",
  );
  expect(patches).toEqual([{ voters: 5 }]);
  // 고른 값은 남는다(다시 저장할 수 있게)
  expect(within(quorum).getByRole("radio", { name: "5" })).toBeChecked();
});

it("finds the row from the settings search", async () => {
  setup();
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  await card();
  await userEvent.type(screen.getByRole("combobox", { name: "Find a setting" }), "quorum");
  expect(screen.getByRole("option", { name: /Voting members/ })).toBeInTheDocument();
});

// 계획 142-5: 정족수 미리보기 — 지금 클러스터로 시작해 바꿔 보면 경우마다의 결과가 바뀐다(저장하지 않는다)
it("previews what happens when nodes go down", async () => {
  const patches = setup({
    members: [member("n1", "node-a", "voter"), member("n2", "node-b", "learner")],
  });
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  await userEvent.click(await within(quorum).findByRole("button", { name: "Quorum preview" }));
  const preview = within(quorum).getByRole("group", { name: "Quorum preview" });
  expect(within(preview).getByRole("img")).toHaveAccessibleName(
    "Voters 1, standby members 1, observers 0",
  );
  const cases = within(preview).getByRole("list", { name: "Cases" });
  expect(cases).toHaveTextContent("Leader (primary) downManual");
  await userEvent.click(within(preview).getByRole("checkbox", { name: "Fencing method" }));
  expect(cases).toHaveTextContent("Leader (primary) downTakes over");
  // 위트니스를 더하면 넘겨받기 모드가 아니고 1대 장애를 견딘다
  await userEvent.click(within(preview).getByRole("checkbox", { name: "Witness" }));
  expect(within(preview).getByRole("img")).toHaveAccessibleName(
    "Voters 3, standby members 0, observers 0",
  );
  expect(cases).toHaveTextContent("1 node downKeeps running");
  expect(cases).toHaveTextContent("2 nodes down at onceManagement stops");
  await userEvent.selectOptions(within(preview).getByLabelText("Nodes"), "6");
  await userEvent.selectOptions(within(preview).getByLabelText("Voting members"), "5");
  expect(cases).toHaveTextContent("2 nodes down at onceKeeps running");
  await expectNoAxeViolations(preview);
  expect(patches).toEqual([]);
});
