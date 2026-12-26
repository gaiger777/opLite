import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import fixture from "@/lib/clusterCa.fixture.json";
import { endpoint, joinCommand } from "@/nodes/JoinDialogs";
import { NodesPage } from "@/nodes/NodesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const member = (id: string, name: string | null, extra = {}) => ({
  id,
  name,
  address: `${name}:8006`,
  cluster_address: `${name}:8007`,
  cluster_addresses: [`${name}:8007`],
  voter: true,
  role: "voter",
  online: true,
  witness: false,
  ...extra,
});

// 아직 CA 키를 잠그지 않은 클러스터
const LOCK = { ...fixture.lock, name: "lab", address: "node-b:8006", locked: undefined };

beforeEach(() =>
  server.use(
    http.get(apiUrl("/cluster/ca/lock"), () => HttpResponse.json(LOCK)),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "sha256:00ff",
        leader: "n1",
        node: "n2",
        members: [
          member("n1", "node-a", {
            fencing: "watchdog",
            cluster_addresses: ["node-a:8007", "10.1.0.11:8007"],
          }),
          member("n2", "node-b", { fencing: null }),
          member("n3", null, { voter: false, role: "learner", online: false, address: null }),
          member("n4", "witness-w", { witness: true }),
          member("n5", "node-o", { voter: false, role: "observer" }),
        ],
      }),
    ),
  ),
);

it("quotes the join URL in the command", () => {
  expect(joinCommand("opl-join://h:8006?token=a&ca=sha256:00")).toBe(
    "orbivisorctl cluster join 'opl-join://h:8006?token=a&ca=sha256:00'",
  );
  // 작은따옴표는 닫고 이스케이프한 뒤 다시 연다.
  expect(joinCommand("opl-join://h:8006?token=a'b")).toBe(
    "orbivisorctl cluster join 'opl-join://h:8006?token=a'\\''b'",
  );
});

// 계획 85-4: 옛 클러스터 화면의 멤버 표는 노드 목록의 열(역할·클러스터 주소·펜싱)과 머리의 과반 줄이 되었다
const nodeOf = (id: string, name: string, extra = {}) => ({ ...NODE, id, name, ...extra });
const MEMBER_NODES = [
  nodeOf("n1", "node-a"),
  nodeOf("n2", "node-b"),
  nodeOf("n4", "witness-w", { spec: { ...NODE.spec, witness: true } }),
  nodeOf("n5", "node-o"),
];

it("shows each member's role and cluster address and the quorum line", async () => {
  mockLists({ node: MEMBER_NODES });
  const { container } = renderPage(<NodesPage />, { as: { ...ADMIN, role: "viewer" } });
  const table = await screen.findByRole("table", { name: "Nodes" });
  const row = (name: string) => within(table).getByText(name).closest("tr")!;
  const column = (header: string) =>
    within(table)
      .getAllByRole("columnheader")
      .findIndex((h) => h.textContent === header);
  const cell = (name: string, header: string) =>
    within(row(name)).getAllByRole("cell")[column(header)]!;
  await vi.waitFor(() => expect(cell("node-a", "Role")).toHaveTextContent("Leader"));
  expect(cell("node-b", "Role")).toHaveTextContent("Voter");
  // 관찰 노드(Raft 밖에서 투표 멤버를 따름)는 learner와 따로 보인다
  expect(cell("node-o", "Role")).toHaveTextContent("Observer");
  // 위트니스는 역할 대신 "투표 전용 노드"
  expect(cell("witness-w", "Role")).toHaveTextContent(/^Vote-only node$/);
  // 접속한 노드
  expect(within(row("node-b")).getByText("(connected)")).toHaveAttribute(
    "title",
    "The node serving this screen — your browser is connected to this node's address.",
  );
  // 클러스터 주소는 우선 링크이고 둘째 링크부터 그 아래 보인다
  expect(cell("node-a", "Cluster address")).toHaveTextContent("node-a:800710.1.0.11:8007");
  expect(cell("node-b", "Cluster address")).toHaveTextContent(/^node-b:8007$/);
  // 머리: 클러스터 이름과 살아 있는 투표 멤버(합류 중 n3·관찰 노드는 투표 멤버가 아니다). 누르면 과반 도움말
  const quorum = screen.getByRole("button", { name: "lab · 3 of 3 voters up" });
  expect(quorum).toBeInTheDocument();
  // 바꿀 수 없는 사람에게는 "노드 추가"가 없다
  expect(screen.queryByRole("button", { name: "Add a node" })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("lists members that are still joining (no node yet) under the header", async () => {
  mockLists({ node: MEMBER_NODES });
  renderPage(<NodesPage />);
  // n3(이름 없음 — 합류 중)은 Node가 아직 없어 표의 줄이 될 수 없다
  expect(
    await screen.findByText("1 member joining (not registered as a node yet): n3"),
  ).toBeInTheDocument();
});

it("shows CPU and memory use from the live node metrics", async () => {
  mockLists({ node: MEMBER_NODES });
  const t = Date.now();
  server.use(
    http.get(apiUrl("/metrics/nodes"), () =>
      HttpResponse.json({
        nodes: [
          { node: "n1", samples: [{ t, cpu: 37, mem_used_mib: 4096, mem_total_mib: 16384 }] },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  renderPage(<NodesPage />);
  const table = await screen.findByRole("table", { name: "Nodes" });
  const cpu = await within(table).findByRole("meter", { name: "node-a CPU use Used" });
  expect(cpu).toHaveAttribute("aria-valuenow", "37");
  const memory = within(table).getByRole("meter", { name: "node-a Memory use Used" });
  expect(memory).toHaveTextContent("4 / 16 GiB · 25 %");
  // 답하지 않은 노드는 지금 값을 모른다
  expect(within(table).queryByRole("meter", { name: /^node-b/ })).not.toBeInTheDocument();
});

it("issues a join token and shows the command once", async () => {
  const user = userEvent.setup();
  let body: unknown;
  server.use(
    http.post(apiUrl("/cluster/join-tokens"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(
        { url: "opl-join://node-b:8006?token=oplj_x&ca=sha256:00ff", expires_at: 1_900_000_000 },
        { status: 201 },
      );
    }),
  );
  mockLists({ node: [NODE] });
  const { queryClient } = renderPage(<NodesPage />);
  await user.click(await screen.findByRole("button", { name: "Add a node" }));
  const form = await screen.findByRole("dialog", { name: "Issue a join token" });
  // 합류 마법사: 토큰 → 명령 → 기다리기
  const steps = (el: HTMLElement) => within(el).getByRole("list", { name: "Join steps" });
  expect(within(steps(form)).getByText("1. Issue a token")).toHaveAttribute("aria-current", "step");
  await user.selectOptions(within(form).getByLabelText("Valid for"), "1 day");
  await user.click(within(form).getByRole("button", { name: "Issue a join token" }));

  const dialog = await screen.findByRole("dialog", { name: "Join a new node" });
  expect(body).toEqual({ ttl_secs: 86400 });
  const command = "orbivisorctl cluster join 'opl-join://node-b:8006?token=oplj_x&ca=sha256:00ff'";
  expect(within(dialog).getByLabelText("Command")).toHaveValue(command);
  expect(within(dialog).getByText(/2030/)).toBeInTheDocument();
  expect(within(steps(dialog)).getByText("2. Run the command on the new node")).toHaveAttribute(
    "aria-current",
    "step",
  );
  await user.click(within(dialog).getByRole("button", { name: "Copy the command" }));
  expect(await navigator.clipboard.readText()).toBe(command);
  expect(within(steps(dialog)).getByText("3. Wait for the node")).toHaveAttribute(
    "aria-current",
    "step",
  );
  expect(within(dialog).getByText("Waiting for the new node to join…")).toBeInTheDocument();
  // watch로 새 노드가 나타나면 합류했다고 알린다.
  act(() =>
    queryClient.setQueryData(["list", "node"], {
      revision: 2,
      items: [NODE, { ...NODE, id: "n9", name: "node-new" }],
    }),
  );
  // 어느 토큰으로 들어왔는지는 모르므로 이 토큰의 노드라고 하지 않고 새 노드를 알린다.
  expect(
    await within(dialog).findByText("A node joined the cluster: node-new."),
  ).toBeInTheDocument();
  expect(within(steps(dialog)).queryByText(/./, { selector: "[aria-current]" })).toBeNull();
  // 명령을 놓치지 않게 Esc나 바깥 클릭으로는 닫히지 않는다.
  expect(within(dialog).queryByRole("button", { name: "Close" })).not.toBeInTheDocument();
  await user.keyboard("{Escape}");
  expect(dialog).toBeInTheDocument();
  await user.click(document.querySelector<HTMLElement>("[data-slot=dialog-overlay]")!);
  expect(dialog).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Done" }));
  await vi.waitFor(() => expect(dialog).not.toBeInTheDocument());
  // 명령 대화상자를 닫으면 연 버튼으로 돌아간다.
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Add a node" })).toHaveFocus());
});

it("returns focus to the issue button after cancelling", async () => {
  const user = userEvent.setup();
  renderPage(<NodesPage />);
  await user.click(await screen.findByRole("button", { name: "Add a node" }));
  const form = await screen.findByRole("dialog", { name: "Issue a join token" });
  await user.click(within(form).getByRole("button", { name: "Cancel" }));
  await vi.waitFor(() => expect(form).not.toBeInTheDocument());
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Add a node" })).toHaveFocus());
});

it("shows no leader while there is none", async () => {
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "sha256:00ff",
        leader: null,
        node: "n1",
        members: [member("n1", "node-a")],
      }),
    ),
  );
  mockLists({ node: [NODE] });
  renderPage(<NodesPage />);
  const table = await screen.findByRole("table", { name: "Nodes" });
  await vi.waitFor(() =>
    expect(within(table).getByText("node-a").closest("tr")).toHaveTextContent("Voter"),
  );
  expect(within(table).queryByText("Leader")).not.toBeInTheDocument();
});

it("keeps the form open when issuing fails", async () => {
  const user = userEvent.setup();
  server.use(
    http.post(apiUrl("/cluster/join-tokens"), () =>
      HttpResponse.json({ code: "forbidden", message: "forbidden" }, { status: 403 }),
    ),
  );
  renderPage(<NodesPage />);
  await user.click(await screen.findByRole("button", { name: "Add a node" }));
  const form = await screen.findByRole("dialog", { name: "Issue a join token" });
  await user.click(within(form).getByRole("button", { name: "Issue a join token" }));
  expect(await within(form).findByRole("alert")).toHaveTextContent(
    "You do not have permission to do this.",
  );
  expect(screen.queryByRole("dialog", { name: "Join a new node" })).not.toBeInTheDocument();
});

it("reads host and port like the CLI", () => {
  expect(endpoint("10.0.0.7", 8006)).toEqual({ host: "10.0.0.7", full: "10.0.0.7:8006" });
  expect(endpoint("n2:9000", 8006)).toEqual({ host: "n2", full: "n2:9000" });
  expect(endpoint("fd00::7", 8007)).toEqual({ host: "fd00::7", full: "[fd00::7]:8007" });
  expect(endpoint("[fd00::7]:9", 8007)).toEqual({ host: "fd00::7", full: "[fd00::7]:9" });
  for (const bad of [
    "a';reboot;'",
    "$(id):1",
    "",
    "a b",
    "n2:",
    "n2:0",
    "n2:70000",
    "https://n2",
    "[fd00::7",
  ]) {
    expect(endpoint(bad, 8006)).toBeNull();
  }
});

it("signs the new node's certificates in the browser when the CA key is locked", async () => {
  const user = userEvent.setup();
  const node = "0198f0a0-0000-7000-8000-000000000009";
  let sent = "";
  server.use(
    http.get(apiUrl("/cluster/ca/lock"), () =>
      HttpResponse.json({ ...LOCK, locked: fixture.lock.locked }),
    ),
    http.get(apiUrl("/cluster/join-tokens/node-id"), ({ request }) => {
      expect(new URL(request.url).searchParams.get("name")).toBe("node-new");
      return HttpResponse.json({ node });
    }),
    http.post(apiUrl("/cluster/join-tokens/signed"), async ({ request }) => {
      sent = await request.text();
      return HttpResponse.json({ expires_at: 1_900_000_000 }, { status: 201 });
    }),
  );
  mockLists({ node: [NODE] });
  renderPage(<NodesPage />);
  await user.click(await screen.findByRole("button", { name: "Add a node" }));
  const form = await screen.findByRole("dialog", { name: "Issue a join token" });
  const code = await within(form).findByLabelText("CA recovery code");
  const submit = within(form).getByRole("button", { name: "Issue a join token" });
  await user.click(submit);
  expect(within(form).getByText("Enter a name.")).toBeInTheDocument();

  await user.type(within(form).getByLabelText("New node name"), "node-new");
  await user.type(within(form).getByLabelText("New node address"), "10.0.0.9");
  await user.type(code, "OCA1-nope");
  await user.click(submit);
  expect(await within(form).findByText(/This is not a recovery code/)).toBeInTheDocument();
  expect(sent).toBe("");

  await user.clear(code);
  await user.type(code, fixture.code);
  await user.click(submit);
  const dialog = await screen.findByRole("dialog", { name: "Join a new node" });
  const command = within(dialog).getByLabelText<HTMLInputElement>("Command").value;
  const url =
    /^orbivisorctl cluster join 'opl-join:\/\/node-b:8006\?token=(oplk_\w+)&ca=sha256:\w{64}&v=2'$/;
  const token = url.exec(command)?.[1] ?? "";
  expect(JSON.parse(sent)).toMatchObject({
    ttl_secs: 3600,
    join: {
      node,
      name: "node-new",
      address: "10.0.0.9:8006",
      cluster_addresses: ["10.0.0.9:8007"],
      witness: false,
    },
  });
  // 코드와 토큰의 비밀은 서버로 가지 않는다.
  expect(sent).not.toContain(fixture.code);
  expect(token.split("_")[2]).toHaveLength(64);
  expect(sent).not.toContain(token.split("_")[2]);
});
