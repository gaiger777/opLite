// 랜섬웨어 대응(계획 203): 인시던트의 상태와 사람이 할 일, VM마다의 감시 상태와 까닭, 정책의 추가·수정
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import i18n from "@/i18n";
import {
  checkForm,
  formOf,
  type Incident,
  newForm,
  type Policy,
  reasonText,
  specOf,
  stateOf,
  type WatchedVm,
} from "@/ransomware/ransomware";
import { RansomwarePage } from "@/ransomware/RansomwarePage";
import { VmRansomwareNotice } from "@/ransomware/VmNotice";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE as NODE_FIXTURE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const node = (features: string[]) => ({
  ...NODE_FIXTURE,
  status: { ...NODE_FIXTURE.status, features },
});
const FILES = vm("files", "running");
const WEB = vm("web", "running");
const NOW = 1_798_700_000;
const WRITES =
  "2048 MiB rewritten per minute (usually up to 64 MiB) and 97% of it does not compress, usually 20%";
const DECOY = "decoy file changed: /home/kim/.!accounts.docx and 2 more";

const POLICY: Policy = {
  id: "019a0f3c-0000-7000-8203-000000000001",
  name: "all-vms",
  revision: 3,
  labels: {},
  spec: {
    vms: { all: true },
    enabled: true,
    snapshot: true,
    canary: true,
    isolate: true,
    limit_writes: false,
    contain_at: "attack",
    max_contained: 3,
  },
  status: {},
};

function incident(patch: Partial<Incident["status"]> = {}, of = FILES): Incident {
  return {
    id: `019a0f3c-0000-7000-8203-${of.id.slice(-12)}`,
    name: `${of.name}-${NOW}`,
    revision: 7,
    labels: {},
    spec: {
      vm: of.id,
      vm_name: of.name,
      policy: POLICY.id,
      policy_name: "all-vms",
      opened_at: NOW,
      since: NOW - 120,
    },
    status: {
      level: "attack",
      evidence: {},
      reason: `${DECOY}; ${WRITES}`,
      lock: { at: NOW + 3, result: "done", detail: "files-daily-9" },
      snapshot: { at: NOW + 6, result: "skipped", detail: "the VM was deleted" },
      events: [
        { at: NOW, kind: "opened", detail: WRITES },
        { at: NOW + 60, kind: "raised", detail: `${DECOY}; ${WRITES}` },
      ],
      ...patch,
    },
  };
}
const containment = (state: "held" | "on" | "released", more = {}) => ({
  state,
  at: NOW,
  isolate: true,
  limit_writes: false,
  ...more,
});

const WATCHED: WatchedVm[] = [
  {
    vm: FILES.id,
    name: "files",
    policy: "all-vms",
    writes: { state: "watching" },
    decoys: { state: "placed", files: 4 },
    seen_at: NOW,
  },
  {
    vm: WEB.id,
    name: "web",
    policy: "all-vms",
    writes: { state: "learning", minutes: 12 },
    decoys: {
      state: "unavailable",
      reason: "the guest agent does not know decoy files; update the guest tools",
    },
    seen_at: NOW,
  },
  { vm: "019a0f3c-0000-7000-8203-0000000000aa", name: "lxc", gap: "container" },
];

function serve({
  incidents = [incident()],
  policies = [POLICY],
  features = ["ransomware-guard"],
}: { incidents?: Incident[]; policies?: Policy[]; features?: string[] } = {}) {
  mockLists({ node: [node(features)], vm: [FILES, WEB], backup: [] });
  const sent: { call: string; match: string | null; body: unknown }[] = [];
  const record = async ({ request }: { request: Request }) => {
    const text = await request.text();
    sent.push({
      call: `${request.method} ${new URL(request.url).pathname.replace(/^.*\/api\/v\d+/, "")}`,
      match: request.headers.get("If-Match"),
      body: text === "" ? null : JSON.parse(text),
    });
    return HttpResponse.json(POLICY);
  };
  server.use(
    http.get(apiUrl("/ransomware-incidents"), () =>
      HttpResponse.json({ revision: 9, items: incidents }),
    ),
    http.get(apiUrl("/ransomware-policies"), () =>
      HttpResponse.json({ revision: 9, items: policies }),
    ),
    http.get(apiUrl("/ransomware-watch"), () => HttpResponse.json(WATCHED)),
    http.post(apiUrl("/ransomware-policies"), record),
    http.put(apiUrl("/ransomware-policies/:key"), record),
    http.delete(apiUrl("/ransomware-policies/:key"), record),
    http.post(apiUrl("/ransomware-incidents/:key/actions/:what"), record),
  );
  return sent;
}
const show = (tab = "") =>
  renderPage(<RansomwarePage />, { path: "/ransomware", url: `/ransomware${tab}` });

test("the server's reasons are shown in the language of the screen", () => {
  const ko = i18n.getFixedT("ko");
  expect(reasonText(ko, `${DECOY}; ${WRITES}`)).toBe(
    "미끼 파일이 변경됨: /home/kim/.!accounts.docx 외 2개 · 1분에 2048 MiB를 다시 썼고(평소 최대 64 MiB), 그중 97%가 압축되지 않음(평소 20%)",
  );
  for (const text of [
    "decoy file missing: /srv/.~records.xlsx",
    "5 MiB rewritten per minute (usually up to 1 MiB) and 90% of it does not compress",
    "the guest agent was stopped during these writes",
    "network links down, disk writes limited",
    "network links down",
    "disk writes limited",
    "3 VMs in this folder were already contained in the last hour; waiting for confirmation",
    "there is no clean backup from before the suspicious activity",
    "the storage pool has too little free space to keep a snapshot while the data is rewritten",
    "the guest agent does not know decoy files; update the guest tools",
  ]) {
    expect(reasonText(ko, text)).not.toMatch(/[a-z]{4,} [a-z]{2,} [a-z]{2,}/);
  }
  expect(reasonText(ko, "something new")).toBe("something new");
});

test("an incident's state comes from its containment until it is closed", () => {
  expect(stateOf(incident())).toBe("open");
  expect(stateOf(incident({ containment: containment("held") }))).toBe("held");
  expect(stateOf(incident({ containment: containment("on") }))).toBe("containing");
  expect(stateOf(incident({ containment: containment("on", { applied_at: NOW }) }))).toBe(
    "contained",
  );
  expect(stateOf(incident({ containment: containment("on", { error: "x" }) }))).toBe(
    "contain-failed",
  );
  expect(stateOf(incident({ containment: containment("released") }))).toBe("open");
  const closed = { at: NOW, by: "admin", false_alarm: true, note: "" };
  expect(stateOf(incident({ closed, containment: containment("on") }))).toBe("false-alarm");
});

test("the form keeps the policy and refuses what the server refuses", () => {
  expect(specOf(formOf(POLICY), true)).toEqual(POLICY.spec);
  const errors = checkForm({ ...newForm(), name: "all-vms", target: "labels", maxContained: "0" }, [
    "all-vms",
  ]);
  expect(Object.keys(errors).sort()).toEqual(["maxContained", "name", "vms"]);
  expect(checkForm({ ...newForm(), name: "x" }, [])).toEqual({});
  // 새 정책은 스스로 막지 않는다
  expect(specOf(newForm(), true)).toMatchObject({ isolate: false, limit_writes: false });
});

test("an incident waiting for approval can be approved or declined", async () => {
  const sent = serve({ incidents: [incident({ containment: containment("held") })] });
  const { container } = show();
  await userEvent.click(await screen.findByRole("button", { name: "Open the incident of files" }));
  const sheet = await screen.findByRole("dialog", { name: "Ransomware incident of files" });
  expect(sheet).toHaveTextContent("Decoy file changed: /home/kim/.!accounts.docx and 2 more");
  expect(sheet).toHaveTextContent("files-daily-9");
  expect(sheet).toHaveTextContent("Threat level raised to attack");
  await expectNoAxeViolations(container);

  await userEvent.click(within(sheet).getByRole("button", { name: "Approve containment" }));
  const contain = await screen.findByRole("dialog", { name: "Contain files" });
  await userEvent.click(within(contain).getByRole("checkbox", { name: "Slow down disk writes" }));
  await userEvent.click(within(contain).getByRole("button", { name: "Contain VM" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({
    call: `POST /ransomware-incidents/${incident().id}/actions/contain`,
    body: { isolate: true, limit_writes: true },
  });

  await userEvent.click(await within(sheet).findByRole("button", { name: "Do not contain" }));
  const decline = await screen.findByRole("alertdialog");
  await userEvent.click(within(decline).getByRole("button", { name: "Do not contain" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]!.call).toMatch(/actions\/release$/);
});

test("closing says that the VM is released and can mark a false alarm", async () => {
  const contained = containment("on", { applied_at: NOW + 5 });
  const sent = serve({ incidents: [incident({ containment: contained })] });
  show();
  await userEvent.click(await screen.findByRole("button", { name: "Open the incident of files" }));
  await userEvent.click(await screen.findByRole("button", { name: "Close incident" }));
  const close = await screen.findByRole("dialog", { name: "Close this incident?" });
  expect(close).toHaveTextContent("The VM is released");
  await userEvent.click(within(close).getByRole("checkbox", { name: /False alarm/ }));
  await userEvent.type(within(close).getByLabelText("Note (optional)"), "nightly re-encode");
  await userEvent.click(within(close).getByRole("button", { name: "Close incident" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.body).toEqual({ false_alarm: true, note: "nightly re-encode" });
});

test("a closed incident offers no actions", async () => {
  const closed = { at: NOW + 9, by: "admin", false_alarm: false, note: "" };
  serve({ incidents: [incident({ closed })] });
  show();
  await userEvent.click(await screen.findByRole("button", { name: "Open the incident of files" }));
  const sheet = await screen.findByRole("dialog", { name: "Ransomware incident of files" });
  expect(within(sheet).queryByRole("button", { name: "Contain VM" })).toBeNull();
  expect(within(sheet).queryByText("Recovery steps")).toBeNull();
});

test("every VM shows how it is watched and why not", async () => {
  serve();
  const { container } = show("?tab=vms");
  const row = async (name: string) =>
    (await screen.findByRole("link", { name })).closest("tr") as HTMLElement;
  expect(await row("files")).toHaveTextContent("Watching4 in place");
  expect(await row("web")).toHaveTextContent(/Learning 12\/60 min.*Not in place.*too old/);
  expect(await row("lxc")).toHaveTextContent("Container");
  await expectNoAxeViolations(container);
});

test("a policy is added, and turned off without losing its settings", async () => {
  const sent = serve();
  show("?tab=policies");
  await screen.findByText("all-vms");
  await userEvent.click(screen.getByRole("button", { name: "Add policy" }));
  const form = await screen.findByRole("dialog", { name: "Add policy" });
  await userEvent.type(within(form).getByLabelText("Name"), "servers");
  expect(within(form).queryByLabelText("VMs contained per hour in each folder")).toBeNull();
  await userEvent.click(within(form).getByRole("checkbox", { name: "Disconnect the network" }));
  const max = within(form).getByLabelText("VMs contained per hour in each folder");
  await userEvent.clear(max);
  await userEvent.type(max, "5");
  await userEvent.click(within(form).getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({
    call: "POST /ransomware-policies",
    body: { name: "servers", spec: { isolate: true, max_contained: 5, vms: { all: true } } },
  });

  await userEvent.click(
    await screen.findByRole("button", { name: /Actions.*all-vms|all-vms.*ctions/ }),
  );
  await userEvent.click(await screen.findByRole("menuitem", { name: "Disable" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toMatchObject({
    call: `PUT /ransomware-policies/${POLICY.id}`,
    match: "3",
    body: { spec: { ...POLICY.spec, enabled: false } },
  });
});

test("without a policy the page says what a policy does", async () => {
  serve({ incidents: [], policies: [] });
  show();
  expect(await screen.findByText("No ransomware response policies.")).toBeInTheDocument();
});

test("older nodes keep policies from being added", async () => {
  serve({ features: [] });
  show();
  expect(await screen.findByText(/Upgrade every node and try again/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add policy" })).toBeNull();
});

test("a VM with an open incident says so on its page", async () => {
  serve({
    incidents: [incident({ containment: containment("on", { applied_at: NOW }) })],
  });
  renderPage(<VmRansomwareNotice vm={FILES} />);
  expect(await screen.findByRole("status")).toHaveTextContent("This VM was contained");
  expect(screen.getByRole("link", { name: "Open incident" })).toHaveAttribute(
    "href",
    `/ransomware?open=${incident().id}`,
  );
});
