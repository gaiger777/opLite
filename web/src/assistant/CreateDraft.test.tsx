// 도우미 만들기 초안(만들기 개편 CX-12): 카드 "작성기에서 열기" → 초안 → 그 흐름의 작성기가 채워지고 바뀐 패널에 "도우미가
// 채움" 칩, 사람이 만든다. 기능 `ai-create-draft`이 없으면 카드 단추·작성기 머리 "도우미로 채우기"가 없다.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { useState } from "react";
import { Route, Routes } from "react-router";

import type { AiProposal } from "@/assistant/api";
import { proposal } from "@/assistant/fixtures";
import { ProposalCard } from "@/assistant/ProposalCard";
import { assistantState, openAssistant, resetAssistantEntry } from "@/layout/assistantEntry";
import { initialNetwork, networkFromRequest } from "@/networks/create/network";
import { NetworksPage } from "@/networks/NetworksPage";
import { create, fillIn, openPanel } from "@/test/composer";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, zoneView } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const BODY = { name: "web", spec: { bridge: "vmbr0", vlan: 30 } };

/** 패널(이름이 `name`으로 시작하는 묶음) */
const panelOf = (name: string) => screen.getByRole("group", { name: new RegExp(`^${name}(,|$)`) });

const DRAFT = proposal({
  kind: "create_draft",
  resource: "network",
  target: "web",
  action: undefined,
  request: { method: "POST", path: "/networks", body: BODY },
  preview: {},
  preview_hash: "hash-d",
  warnings: [],
});

/** 다리 브리지가 있는 노드(기능 `ai-create-draft`이 있거나 없거나) */
function node(drafts: boolean) {
  return {
    ...NODE,
    status: {
      ...NODE.status,
      bridges: [{ name: "vmbr0", vlan_filtering: true }],
      features: drafts ? ["ai-assistant", "ai-create-draft"] : ["ai-assistant"],
    },
  };
}

function Card({ first }: { first: AiProposal }) {
  const [card, setCard] = useState(first);
  return <ProposalCard proposal={card} owner onChange={setCard} />;
}

/** 카드는 "/"에, 네트워크 목록은 "/networks"에 */
function show(first: AiProposal) {
  return renderPage(
    <Routes>
      <Route path="/" element={<Card first={first} />} />
      <Route path="/networks" element={<NetworksPage />} />
    </Routes>,
    { path: "*", url: "/" },
  );
}

beforeEach(() => {
  sessionStorage.clear();
  resetAssistantEntry();
});

it("opens a draft card in the composer, marks what the assistant filled and creates only on the person's click", async () => {
  mockLists({ node: [node(true)], network: [] });
  let body: unknown;
  server.use(
    // 옛 꼴 초안(뒷받침 칸)도 그 뒷받침의 영역으로 읽는다(계획 107)
    http.get(apiUrl("/network-zones"), () =>
      HttpResponse.json({
        revision: 1,
        items: [zoneView("bridge-vmbr0", { kind: "bridge", bridge: "vmbr0" })],
      }),
    ),
    http.post(apiUrl("/networks"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json({ id: "n-web", name: "web", spec: BODY.spec }, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  openAssistant();
  const { router } = show(DRAFT);
  const card = await screen.findByRole("article", { name: /Draft: create network web/ });
  expect(within(card).getByText("Draft")).toBeInTheDocument();
  // 승인·CLI는 없다 — 초안은 작성기에서 사람이 만든다
  expect(within(card).queryByRole("button", { name: "Approve…" })).toBeNull();
  expect(within(card).queryByText(/orbivisorctl/)).toBeNull();
  expect(within(card).getByText(/"vlan": 30/)).toBeInTheDocument();
  await expectNoAxeViolations(card);

  await user.click(await within(card).findByRole("button", { name: "Open in composer" }));
  // 서랍을 닫고 그 흐름으로(쿼리는 작성기가 받으며 지운다)
  expect(assistantState().open).toBe(false);
  const dialog = await screen.findByRole("dialog", { name: "Create a network" });
  await waitFor(() => expect(router.state.location.search).toBe(""));
  expect(within(dialog).getByRole("button", { name: "Name: web" })).toBeInTheDocument();
  expect(within(panelOf("Name")).getByText("Filled by assistant")).toBeInTheDocument();
  expect(within(panelOf("Tag \\(VLAN\\)")).getByText("Filled by assistant")).toBeInTheDocument();
  // 초안은 한 번만 받는다
  expect(Object.keys(sessionStorage).filter((k) => k.startsWith("composer:draft:"))).toEqual([]);
  // 사람이 고친 패널은 칩이 빠진다
  const panel = await openPanel(user, "Name");
  await fillIn(user, "Name", "web2", panel);
  await user.click(within(panel).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(panel).not.toBeInTheDocument());
  expect(within(panelOf("Name")).queryByText("Filled by assistant")).toBeNull();
  expect(within(panelOf("Tag \\(VLAN\\)")).getByText("Filled by assistant")).toBeInTheDocument();
  expect(body).toBeUndefined();
  await create(user);
  await screen.findByText("Created network web2.");
  expect(body).toEqual({ name: "web2", zone: "bridge-vmbr0", tag: 30 });
});

it("hides the composer button and the fill button without the cluster feature", async () => {
  mockLists({ node: [node(false)], network: [] });
  show(DRAFT);
  const card = await screen.findByRole("article", { name: /Draft: create network web/ });
  // 치우기는 남는다
  expect(within(card).getByRole("button", { name: "Dismiss" })).toBeInTheDocument();
  await waitFor(() =>
    expect(within(card).queryByRole("button", { name: "Open in composer" })).toBeNull(),
  );
});

it("asks the assistant from the composer head only when drafts are supported", async () => {
  mockLists({ node: [node(true)], network: [] });
  const user = userEvent.setup();
  const { unmount } = renderPage(<NetworksPage />, {
    path: "/networks",
    url: "/networks?create=1",
  });
  const dialog = await screen.findByRole("dialog", { name: "Create a network" });
  await user.click(await within(dialog).findByRole("button", { name: "Fill with assistant" }));
  expect(assistantState().ask).toEqual({ context: { kind: "create", name: "network" } });
  unmount();

  mockLists({ node: [node(false)], network: [] });
  renderPage(<NetworksPage />, { path: "/networks", url: "/networks?create=1" });
  const again = await screen.findByRole("dialog", { name: "Create a network" });
  expect(within(again).getByRole("button", { name: "Undo" })).toBeInTheDocument();
  expect(within(again).queryByRole("button", { name: "Fill with assistant" })).toBeNull();
});

it("keeps the values the assistant asked for instead of the next free ones", () => {
  const world = {
    networks: [],
    nodes: [node(true)],
    zones: [zoneView("overlay", { kind: "overlay" }), zoneView("vxlan", { kind: "vxlan" })],
    bridges: true,
  };
  const v = networkFromRequest(
    {
      name: "tenant",
      spec: {
        sdn: {},
        subnets: [{ cidr: "10.30.0.0/24", gateway: "10.30.0.1", dhcp: true }],
      },
    },
    initialNetwork(world, ""),
    world,
  );
  expect(v).toMatchObject({ name: "tenant", zone: "overlay", addressing: "dhcp", folder: "" });
  expect(v.subnets).toEqual([
    expect.objectContaining({
      cidr: "10.30.0.0/24",
      gateway: "10.30.0.1",
      dhcp: true,
      saved: false,
    }),
  ]);
});
