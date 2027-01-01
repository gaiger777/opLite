import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node, Principal, Vm, Volume } from "@/api/types";
import {
  impact,
  isPatchFile,
  nextStep,
  osLabel,
  osSlugs,
  type Report,
  reportState,
  vmBlock,
  vmState,
} from "@/patches/model";
import { PatchesPage } from "@/patches/PatchesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { isoVolume, NODE as NODE_FIXTURE, task, vm as makeVm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const NONE = { critical: 0, high: 0, medium: 0, low: 0, unrated: 0 };

function report(extra: Partial<Report> = {}, counts: Partial<Report["counts"]> = {}): Report {
  return {
    os: "rocky-10-x86_64",
    checked_at: 1_780_000_000,
    counts: { ...NONE, ...counts },
    advisories: [],
    reboot_required: false,
    ...extra,
  } as Report;
}

function node(name: string, os_patches?: Report): Node {
  return {
    ...NODE_FIXTURE,
    id: `node-${name}`,
    name,
    status: { ...NODE_FIXTURE.status, features: ["os-patching"], os_patches },
  } as Node;
}

function vm(name: string, os_patches?: Report, spec: object = { guest_agent: {} }): Vm {
  const v = makeVm(name, "running");
  return { ...v, spec: { ...v.spec, ...spec }, status: { ...v.status, os_patches } } as Vm;
}

const KERNEL = {
  id: "RLSA-2026:1001",
  severity: "critical",
  title: "kernel security update",
  issued: "2026-12-29",
  cves: ["CVE-2025-68192", "CVE-2025-21737"],
  cves_total: 3,
  flaws: [
    { cve: "CVE-2025-68192" },
    {
      cve: "CVE-2025-21737",
      summary: "kernel: ceph: fix memory leak in ceph_mds_auth_match()",
    },
    {
      cve: "CVE-2026-2222",
      summary: "kernel: kernel: Privilege escalation via use-after-free in SMC subsystem",
    },
  ],
  packages: [{ name: "kernel-core", fixed: "6.12.0-200" }],
  packages_total: 3,
};
const PATCH_ISO = isoVolume("orbivisor-patch-rocky-10-x86-64-20261230", "isos");
const DVD = isoVolume("rocky-10-dvd", "isos");

const PLAN = {
  can_start: true,
  eta_secs: 600,
  limits: { send: 2, receive: 2, cluster: 3, pct: 80 },
  checks: [],
  nodes: [
    {
      node: "node-a",
      name: "node-a",
      role: "node",
      packages: 12,
      reboot: true,
      eta_secs: 300,
      vms: [
        { vm: "v1", name: "web", action: "live", choices: ["live", "cold"], memory_mib: 1024 },
        { vm: "v2", name: "gpu", action: "cold", choices: ["cold", "stay"], memory_mib: 1024 },
      ],
    },
    { node: "node-b", name: "node-b", role: "leader", skip: "current", eta_secs: 0, vms: [] },
  ],
};

interface Site {
  nodes?: Node[];
  vms?: Vm[];
  isos?: Volume[];
  source?: string;
  upgrades?: object[];
}

/** 자료를 주고, 보낸 요청(경로·본문)을 모은다 */
function serve({ nodes = [], vms = [], isos = [], source, upgrades = [] }: Site) {
  mockLists({ node: nodes, vm: vms, volume: isos });
  const sent: { call: string; body: unknown }[] = [];
  const record = async (request: Request, answer: object, status = 202) => {
    const text = await request.text();
    sent.push({
      call: `${request.method} ${new URL(request.url).pathname.replace(/^.*\/api\/v\d+/, "")}`,
      body: text === "" ? null : JSON.parse(text),
    });
    return HttpResponse.json(answer, { status });
  };
  const run = ({ request }: { request: Request }) =>
    record(request, task("t1", "vm-os-patch-check", "x"));
  server.use(
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({
        id: "0",
        name: "cluster",
        revision: 1,
        labels: {},
        spec: source ? { os_patches: { source } } : {},
        status: {},
      }),
    ),
    http.get(apiUrl("/cluster-upgrades"), () =>
      HttpResponse.json({ revision: 1, items: upgrades }),
    ),
    http.post(apiUrl("/cluster-upgrades/preview"), ({ request }) => record(request, PLAN, 200)),
    http.post(apiUrl("/cluster-upgrades"), ({ request }) => record(request, {})),
    http.patch(apiUrl("/settings"), ({ request }) => record(request, {}, 200)),
    http.post(apiUrl("/os-patches/vms"), run),
    http.get(apiUrl("/nodes/:key/os-patches"), ({ params }) =>
      HttpResponse.json(nodes.find((n) => n.name === params.key)!.status.os_patches!),
    ),
    http.post(apiUrl("/nodes/:key/os-patches/check"), run),
    http.post(apiUrl("/vms/:key/os-patches/check"), run),
  );
  return sent;
}

it("tells a state from a report, and why a VM cannot be checked or patched", () => {
  expect(reportState(undefined)).toBe("never");
  expect(reportState(report({ checked_at: undefined }))).toBe("never");
  expect(reportState(report({ problem: "unreachable" }, { high: 1 }))).toBe("failed");
  expect(reportState(report({}, { unrated: 1 }))).toBe("patches");
  expect(reportState(report({ reboot_required: true }))).toBe("reboot");
  expect(reportState(report({ advisories_missing: true }))).toBe("noAdvisories");
  expect(reportState(report())).toBe("current");

  expect(vmState(vm("a"))).toBe("never");
  expect(vmState(vm("a", undefined, {}))).toBe("noAgent");
  expect(vmState(vm("a", undefined, { ha: { guest_watch: { timeout_secs: 60 } } }))).toBe("never");
  const off = { ...vm("a"), status: { ...vm("a").status, phase: "stopped" } } as Vm;
  expect([vmState(off), vmBlock(off)]).toEqual(["off", "off"]);
  expect(vmBlock(vm("a", report({}, { high: 1 })))).toBeNull();
  expect(vmBlock(vm("a", report({ problem: "agent_old" })))).toBe("agent_old");
  // 저장소에 연결하지 못한 VM은 패치 파일로 설치할 수 있다
  expect(vmBlock(vm("a", report({ problem: "unreachable" })))).toBeNull();
});

it("names the OS and picks the most urgent step", () => {
  expect(osLabel("rocky-10-x86_64")).toBe("Rocky Linux 10 (x86_64)");
  expect(osLabel("ubuntu-24.04-aarch64")).toBe("Ubuntu 24.04 (aarch64)");
  expect(osLabel("other")).toBe("other");
  expect(osSlugs([report(), undefined, report(), report({ os: "debian-13-x86_64" })])).toEqual([
    "debian-13-x86_64",
    "rocky-10-x86_64",
  ]);
  expect([isPatchFile(PATCH_ISO), isPatchFile(DVD)]).toEqual([true, false]);

  const need = node("a", report({}, { high: 1 }));
  expect(nextStep([need, node("b", report({ problem: "unreachable" }))], [])).toBe("offline");
  expect(nextStep([need, node("b", report({ problem: "source" }))], [])).toBe("source");
  expect(nextStep([need, node("b", report({ problem: "failed" }))], [])).toBe("nodes");
  expect(nextStep([node("a", report({ reboot_required: true }))], [])).toBe("rebootNodes");
  expect(nextStep([node("a", report())], [vm("x", report({}, { low: 1 }))])).toBe("vms");
  expect(nextStep([node("a")], [])).toBe("waiting");
  expect(nextStep([node("a", report({ advisories_missing: true }))], [])).toBe("noAdvisories");
  expect(nextStep([node("a", report())], [vm("x", report())])).toBe("done");
  // 오래된 패치 파일로 "최신"이라고 하지 않는다.
  const made = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();
  expect(nextStep([node("a", report({ source_made: made(29) }))], [])).toBe("done");
  expect(nextStep([node("a", report({ source_made: made(31) }))], [])).toBe("oldFile");
});

it("says how old the patch file is", async () => {
  serve({ nodes: [node("node-a", report({ source: "i1", source_made: "2026-12-01T00:00:00Z" }))] });
  renderPage(<PatchesPage />, { path: "/patches" });
  expect(await screen.findByText("Based on a patch file made on 2026-12-01")).toBeInTheDocument();
});

// 모르는 것을 빼고 세면 모두 최신인 것처럼 보인다.
it("counts what was not checked and what has no advisory data", async () => {
  serve({
    nodes: [node("a"), node("b", report({ advisories_missing: true })), node("c", report())],
  });
  renderPage(<PatchesPage />, { path: "/patches" });
  expect(
    await screen.findByText("0 of 3 need patches · 1 not checked yet · 1 without advisory data"),
  ).toBeInTheDocument();
});

// 확인에 실패해도 공지 수는 이전 확인의 것으로 보인다. "패치 필요"를 0으로 세면 그 수와 어긋난다.
it("counts the patches found before a failed check", async () => {
  serve({
    nodes: [
      node("a", report({ problem: "unreachable" }, { critical: 2 })),
      node("b", report({}, { high: 1 })),
      node("c", report({ problem: "unreachable", checked_at: undefined })),
    ],
  });
  renderPage(<PatchesPage />, { path: "/patches" });
  expect(
    await screen.findByText(
      "2 of 3 need patches · 2 checks failed (using the results of the previous check)",
    ),
  ).toBeInTheDocument();
});

it("counts a VM that stops on any node as stopping", () => {
  const nodes = [
    {
      vms: [
        { name: "a", action: "live" },
        { name: "b", action: "live" },
      ],
    },
    {
      vms: [
        { name: "a", action: "live" },
        { name: "b", action: "cold" },
      ],
    },
    { skip: "current", vms: [{ name: "c", action: "stay" }] },
  ];
  expect(impact({ nodes } as never)).toEqual({ live: 1, stops: ["b"] });
});

it("shows what is missing on each node, the reasons, and the advisories", async () => {
  serve({
    nodes: [
      node("node-a", report({ advisories: [KERNEL] } as never, { critical: 1, high: 2 })),
      node("node-b", report({ problem: "unreachable", error: "curl: (6)" })),
    ],
  });
  const { container } = renderPage(<PatchesPage />, { path: "/patches" });
  const table = await screen.findByRole("table", { name: "Host OS" });
  await within(table).findByText("node-a");
  const rows = within(table).getAllByRole("row");
  expect(rows[1]).toHaveTextContent("Patches available");
  expect(rows[1]).toHaveTextContent("Critical 1");
  expect(rows[1]).toHaveTextContent("Rocky Linux 10 (x86_64)");
  // 확인하지 못한 까닭과 할 일이 늘 보인다
  expect(rows[2]).toHaveTextContent("Check failed");
  expect(rows[2]).toHaveTextContent('follow the steps in the "Patch files" tab');
  expect(screen.getByRole("region", { name: "Recommended actions" })).toHaveTextContent(
    "Nodes cannot reach their package repositories",
  );
  await expectNoAxeViolations(container);
  const user = userEvent.setup();
  await user.click(within(rows[1]!).getByRole("button", { name: /Show advisories/ }));
  const list = await screen.findByRole("dialog");
  await within(list).findByText("CVE-2025-21737");
  expect(list).toHaveTextContent("RLSA-2026:1001");
  expect(list).toHaveTextContent("kernel-core → 6.12.0-200");
  expect(list).toHaveTextContent("and 2 more");
  await expectNoAxeViolations(list);
});

it("explains where each vulnerability is, what is wrong, and what it can do", async () => {
  serve({
    nodes: [node("node-a", report({ advisories: [KERNEL] } as never, { critical: 1 }))],
  });
  renderPage(<PatchesPage />, { path: "/patches" });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /Show advisories/ }));
  const list = await screen.findByRole("dialog");
  const ceph = (await within(list).findByText("CVE-2025-21737")).closest("li")!;
  expect(ceph).toHaveTextContent("Ceph storage client");
  expect(ceph).toHaveTextContent("Memory leak");
  expect(ceph).toHaveTextContent("Each repetition leaves less memory available");
  // 공지에 적히지 않은 피해는 어림한 것임을 알린다
  expect(ceph).toHaveTextContent("typical for this kind of vulnerability");
  expect(ceph).toHaveTextContent("ceph: fix memory leak in ceph_mds_auth_match()");
  expect(within(ceph).getByRole("link", { name: /CVE-2025-21737 at NVD/ })).toHaveAttribute(
    "href",
    "https://nvd.nist.gov/vuln/detail/CVE-2025-21737",
  );
  // 피해가 큰 것이 먼저, 설명이 없는 것이 맨 뒤다
  const cves = within(list)
    .getAllByText(/^CVE-\d+-\d+$/)
    .map((e) => e.textContent);
  expect(cves).toEqual(["CVE-2026-2222", "CVE-2025-21737", "CVE-2025-68192"]);
  expect(list).toHaveTextContent("Privilege escalation — An ordinary user may gain");
  expect(list).toHaveTextContent("The advisory does not describe this vulnerability");
  expect(list).toHaveTextContent("a reboot is needed after installing");

  await user.type(within(list).getByRole("searchbox"), "21737");
  expect(within(list).queryByText("CVE-2026-2222")).toBeNull();
  within(list).getByText("CVE-2025-21737");
  await user.type(within(list).getByRole("searchbox"), "x");
  expect(within(list).getByRole("status")).toHaveTextContent("No vulnerabilities match");
});

it("says how to get the descriptions when only the CVE numbers are known", async () => {
  const bare = { ...KERNEL, flaws: undefined };
  serve({ nodes: [node("node-a", report({ advisories: [bare] } as never, { critical: 1 }))] });
  renderPage(<PatchesPage />, { path: "/patches" });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /Show advisories/ }));
  const list = await screen.findByRole("dialog");
  await within(list).findByText("CVE-2025-21737");
  expect(list).toHaveTextContent('Select "Check now" in the menu to show them');
});

it("shows which VMs stop before patching the nodes, and schedules it", async () => {
  const sent = serve({
    nodes: [node("node-a", report({}, { high: 1 })), node("node-b", report())],
  });
  renderPage(<PatchesPage />, { path: "/patches" });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Patch nodes" }));
  const sheet = await screen.findByRole("dialog");
  const effect = await within(sheet).findByTestId("patch-impact");
  expect(effect).toHaveTextContent("1 VM stops: gpu");
  expect(effect).toHaveTextContent("1 VM moves without stopping");
  expect(within(sheet).getByTestId("upgrade-plan")).toHaveTextContent("12 packages");
  expect(sent[0]).toEqual({
    call: "POST /cluster-upgrades/preview",
    body: {
      packages: "os",
      os_scope: "security",
      restart: "auto",
      move_back: true,
      allow_no_quorum_margin: false,
      vm_actions: {},
    },
  });
  await user.selectOptions(within(sheet).getByLabelText("Start"), "later");
  await user.click(within(sheet).getByRole("button", { name: "Schedule" }));
  expect(await within(sheet).findByText(/Enter a time in the future/)).toBeInTheDocument();
  const at = new Date(Date.now() + 86_400_000);
  const pad = (n: number) => String(n).padStart(2, "0");
  fireEvent.change(within(sheet).getByLabelText("Scheduled time"), {
    target: {
      value: `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}T02:00`,
    },
  });
  await user.click(within(sheet).getByRole("button", { name: "Schedule" }));
  await waitFor(() => expect(sent.at(-1)!.call).toBe("POST /cluster-upgrades"));
  at.setHours(2, 0, 0, 0);
  expect(sent.at(-1)!.body).toMatchObject({ packages: "os", start_at: at.getTime() });
});

it("patches the chosen VMs with a snapshot, from the newest patch file when offline", async () => {
  const web = vm("web", report({ problem: "unreachable" }));
  const db = vm("db", report({}, { high: 3 }));
  const sent = serve({
    nodes: [node("node-a", report())],
    vms: [web, db, vm("win", report({ problem: "unsupported", error: "no dnf" }))],
    isos: [PATCH_ISO, DVD],
  });
  renderPage(<PatchesPage />, { path: "/patches", url: "/patches?tab=guests" });
  const user = userEvent.setup();
  const table = await screen.findByRole("table", { name: "Guest OS" });
  expect(await within(table).findByText(/Patch Windows with Windows Update/)).toBeInTheDocument();
  await user.click(await screen.findByRole("button", { name: "Patch VMs" }));
  const sheet = await screen.findByRole("dialog");
  // 패치가 남은 VM만 골라 둔다. 패치할 수 없는 VM은 나오지 않는다
  expect(within(sheet).getByRole("checkbox", { name: /^db/ })).toBeChecked();
  expect(within(sheet).getByRole("checkbox", { name: /^web/ })).not.toBeChecked();
  expect(within(sheet).queryByRole("checkbox", { name: /^win/ })).toBeNull();
  expect(sheet).toHaveTextContent("1 VM that cannot be patched is left out");
  await user.click(within(sheet).getByRole("checkbox", { name: /^web/ }));
  await user.selectOptions(within(sheet).getByLabelText("Patch source"), PATCH_ISO.name);
  await user.selectOptions(within(sheet).getByLabelText("VMs patched at the same time"), "2");
  await user.click(within(sheet).getByRole("button", { name: "Start patching" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    call: "POST /os-patches/vms",
    body: {
      vms: [web.id, db.id],
      scope: "security",
      reboot: false,
      snapshot_days: 7,
      parallel: 2,
      source: PATCH_ISO.name,
    },
  });
});

it("checks a guest again with the patch file of its last check, or with a chosen source", async () => {
  const web = vm("web", report({ source: PATCH_ISO.id }));
  const sent = serve({ nodes: [node("node-a", report())], vms: [web], isos: [PATCH_ISO] });
  renderPage(<PatchesPage />, { path: "/patches", url: "/patches?tab=guests" });
  const user = userEvent.setup();
  const act = async (name: string) => {
    await user.click(await screen.findByRole("button", { name: "Actions for web" }));
    await user.click(await screen.findByRole("menuitem", { name }));
  };
  await act("Check now");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.body).toEqual({ source: PATCH_ISO.name });
  await act("Check with another source");
  const dialog = await screen.findByRole("dialog");
  await user.selectOptions(within(dialog).getByLabelText("Patch source"), "");
  await user.click(within(dialog).getByRole("button", { name: "Check now" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]!.body).toEqual({});
});

it("explains the offline steps and chooses the source of the nodes", async () => {
  const sent = serve({
    nodes: [node("node-a", report())],
    isos: [PATCH_ISO, DVD],
    source: DVD.id,
  });
  const { container } = renderPage(<PatchesPage />, {
    path: "/patches",
    url: "/patches?tab=files",
  });
  const link = await screen.findByRole("link", { name: "Rocky Linux 10 (x86_64)" });
  expect(link).toHaveAttribute("href", "/api/v1/os-patches/script?os=rocky-10-x86_64");
  expect(screen.getByText("sudo sh orbivisor-patch-rocky-10-x86_64.sh")).toBeInTheDocument();
  const table = screen.getByRole("table", { name: "Patch source for nodes" });
  // 원본인 DVD는 이름이 달라도 보인다
  expect(within(table).getByText(DVD.name).closest("tr")).toHaveTextContent("In use");
  await expectNoAxeViolations(container);
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: `Use ${PATCH_ISO.name} as source` }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    call: "PATCH /settings",
    body: { os_patches: { source: PATCH_ISO.name } },
  });
});

it("tells which file to upload without internet access, and what each one checks and installs", async () => {
  serve({
    nodes: [node("node-a", report())],
    vms: [vm("old", report({ os: "rhel-9-x86_64" }))],
  });
  const { container } = renderPage(<PatchesPage />, {
    path: "/patches",
    url: "/patches?tab=files",
  });
  const files = await screen.findByRole("list", {
    name: "Files to upload without internet access",
  });
  const cards = within(files).getAllByRole("listitem");
  expect(cards.map((c) => within(c).getByRole("heading").textContent)).toEqual([
    "OS patch file",
    "Orbivisor update file",
    "Advisory file",
  ]);
  for (const card of cards) {
    expect(
      within(card)
        .getAllByRole("term")
        .map((x) => x.textContent),
    ).toEqual(["Checks", "Installs", "How to get it", "Where to upload"]);
  }
  expect(within(cards[1]!).getByRole("link")).toHaveAttribute("href", "/settings/updates");
  expect(within(cards[2]!).getByRole("link")).toHaveAttribute("href", "/patches?tab=components");
  // 같은 OS의 PC가 없으면 컨테이너로 만든다. 구독이 있어야 하는 RHEL은 명령이 없다
  expect(
    await screen.findByText(
      'podman run --rm -v "$PWD":/out:z -w /out docker.io/rockylinux/rockylinux:10 sh orbivisor-patch-rocky-10-x86_64.sh',
    ),
  ).toBeInTheDocument();
  expect(screen.getByText("sudo sh orbivisor-patch-rhel-9-x86_64.sh")).toBeInTheDocument();
  expect(screen.queryByText(/podman run .*rhel/)).toBeNull();
  // 올린 뒤의 점검과 패치까지 이어진다
  expect(screen.getByRole("heading", { name: /Check with the file$/ })).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: /See the result and patch$/ })).toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("keeps the known vulnerabilities of components in a tab", async () => {
  serve({ nodes: [node("node-a", report())] });
  server.use(
    http.get(apiUrl("/advisories"), () => HttpResponse.json({ key: true, count: 0 })),
    http.get(apiUrl("/advisories/findings"), () => HttpResponse.json({ items: [] })),
  );
  renderPage(<PatchesPage />, { path: "/patches" });
  const tabs = await screen.findAllByRole("tab");
  expect(tabs.map((x) => x.textContent)).toEqual([
    "Host OS",
    "Guest OS",
    "Components",
    "Patch files",
  ]);
  await userEvent.setup().click(tabs[2]!);
  expect(await screen.findByRole("heading", { name: "Known vulnerabilities" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Upload advisory file" })).toBeInTheDocument();
});

it("says why the buttons are off, and hides them from viewers", async () => {
  serve({
    nodes: [node("node-a", report({ problem: "unreachable", error: "curl: (6)" }))],
    vms: [vm("win", report({ problem: "unsupported" }))],
  });
  const { unmount } = renderPage(<PatchesPage />, { path: "/patches" });
  const patch = await screen.findByRole("button", { name: "Patch nodes" });
  await waitFor(() =>
    expect(patch).toHaveAccessibleDescription(
      "The nodes have not been checked for security updates",
    ),
  );
  expect(patch).toHaveAttribute("aria-disabled", "true");
  unmount();
  const viewer = { ...ADMIN, role: "viewer" } as Principal;
  renderPage(<PatchesPage />, { path: "/patches", as: viewer });
  await screen.findByRole("table", { name: "Host OS" });
  expect(screen.queryByRole("button", { name: "Patch nodes" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Patch VMs" })).toBeNull();
});

it("follows a scheduled run and says so when an older node is in the cluster", async () => {
  const upgrade = {
    id: "u1",
    name: "os-20261231",
    revision: 1,
    labels: {},
    spec: { packages: "os", restart: "auto", nodes: [], start_at: 1_790_000_000_000 },
    status: { state: "scheduled", nodes: [], pause_requested: false, abort_requested: false },
  };
  serve({ nodes: [node("node-a", report({}, { high: 1 }))], upgrades: [upgrade] });
  const { unmount } = renderPage(<PatchesPage />, { path: "/patches" });
  expect(await screen.findByText("Scheduled")).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: "Patch nodes" })).toHaveAccessibleDescription(
    "An upgrade is scheduled. Cancel the schedule first",
  );
  unmount();
  serve({
    nodes: [{ ...node("node-a"), status: { ...NODE_FIXTURE.status, features: [] } } as Node],
  });
  renderPage(<PatchesPage />, { path: "/patches" });
  expect(await screen.findByText("Available after every node is upgraded")).toBeInTheDocument();
});
