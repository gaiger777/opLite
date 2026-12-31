// 정기 복구 테스트(계획 202): 일정의 추가·수정, VM마다의 결과와 까닭, 서명한 보고서
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import {
  bodyOf,
  checkForm,
  type Coverage,
  cycleDays,
  formOf,
  newForm,
  type RecoveryProof,
  type ReportBody,
  runProgress,
  specOf,
} from "@/recoveryProofs/proofs";
import { RecoveryProofsPage } from "@/recoveryProofs/RecoveryProofsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE as NODE_FIXTURE, pool, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const node = (features: string[]) => ({
  ...NODE_FIXTURE,
  status: { ...NODE_FIXTURE.status, features },
});
const DB = vm("db", "running");
const WEB = vm("web", "running");
const MAIL = vm("mail", "stopped");
const DAY = 86_400;
const NOW = 1_798_700_000;

const PROOF: RecoveryProof = {
  id: "019a0f3c-0000-7000-8202-000000000001",
  name: "weekly",
  revision: 5,
  labels: {},
  spec: {
    vms: { all: true },
    schedule: { at: "18:00", days: ["sat"] },
    enabled: true,
    pool: "local",
    networks: { lan: "isolated" },
    level: "auto",
    per_run: 10,
    max_age_days: 30,
    timeout_secs: 900,
    settle_secs: 45,
  },
  status: { runs: 2, next_run: NOW + DAY },
};
const COVERAGE: Coverage = {
  proven: 1,
  overdue: 1,
  missing: ["gone"],
  vms: [
    {
      vm: DB.id,
      name: "db",
      proven: { at: NOW - DAY, point_at: NOW - 2 * DAY, level: "app", secs: 95 },
      last: { result: "proven", at: NOW - DAY, level: "app", secs: 95, slow: true, detail: "ok" },
      overdue: false,
    },
    {
      vm: MAIL.id,
      name: "mail",
      last: { result: "failed", at: NOW - DAY, slow: false, detail: "no answer in 900 s" },
      overdue: true,
    },
    { vm: WEB.id, name: "web", overdue: false },
  ],
};
const BODY: ReportBody = {
  schema: 1,
  cluster_id: "ab12",
  cluster: "서울",
  version: "0.1.65",
  proof: PROOF.id,
  proof_name: "weekly",
  number: 2,
  previous: "f".repeat(64),
  started_at: NOW - DAY - 600,
  finished_at: NOW - DAY,
  level: "auto",
  max_age_days: 30,
  covered: 3,
  items: [
    {
      vm: MAIL.id,
      name: "mail",
      point: { backup: MAIL.id, name: "mail-1", created_at: NOW - 2 * DAY, target: "store:main" },
      outcome: { result: "failed", at: NOW - DAY, slow: false, detail: "no answer in 900 s" },
    },
  ],
  overdue: ["mail"],
};
const SIGNED = {
  payload: btoa(String.fromCharCode(...new TextEncoder().encode(JSON.stringify(BODY)))),
  signature: "sig",
  certificate: "cert",
  ca_certificate: "ca",
};

function serve(items: RecoveryProof[], features = ["recovery-proof"]) {
  mockLists({
    node: [node(features)],
    vm: [DB, WEB, MAIL],
    "storage-pool": [pool("local")],
  });
  const sent: { call: string; match: string | null; body: unknown }[] = [];
  const record = async ({ request }: { request: Request }) => {
    const text = await request.text();
    sent.push({
      call: `${request.method} ${new URL(request.url).pathname.replace(/^.*\/api\/v\d+/, "")}`,
      match: request.headers.get("If-Match"),
      body: text === "" ? null : JSON.parse(text),
    });
    return HttpResponse.json(PROOF);
  };
  server.use(
    http.get(apiUrl("/recovery-proofs"), () => HttpResponse.json({ revision: 9, items })),
    http.get(apiUrl("/recovery-proofs/:key/coverage"), () => HttpResponse.json(COVERAGE)),
    http.get(apiUrl("/recovery-proofs/:key/reports"), () =>
      HttpResponse.json([
        { number: 2, finished_at: NOW - DAY, proven: 0, failed: 1, no_point: 0, skipped: 0 },
      ]),
    ),
    http.get(apiUrl("/recovery-proofs/:key/reports/:number"), () => HttpResponse.json(SIGNED)),
    http.post(apiUrl("/recovery-proofs"), record),
    http.put(apiUrl("/recovery-proofs/:key"), record),
    http.post(apiUrl("/recovery-proofs/:key/actions/run"), record),
  );
  return sent;
}

const page = () =>
  renderPage(<RecoveryProofsPage />, { path: "/recovery-proofs", url: "/recovery-proofs" });

it("moves the schedule between the browser's time zone and UTC and keeps what the form lacks", () => {
  const form = formOf(PROOF, 540);
  expect(form).toMatchObject({ target: "all", at: "03:00", days: ["sun"], timeoutMin: "15" });
  expect(specOf(form, 540, PROOF.spec)).toEqual(PROOF.spec);
  const target = { ...PROOF.spec, target_rto_secs: 600 };
  expect(specOf({ ...form, targetMin: "" }, 540, target)).toEqual(PROOF.spec);
  expect(specOf({ ...form, targetMin: "10" }, 540, PROOF.spec)).toEqual(target);
  expect(specOf({ ...form, target: "labels", labels: "tier=prod" }, 540).vms).toEqual({
    labels: { tier: "prod" },
  });
});

it("checks the form like the server", () => {
  const ok = { ...newForm("local"), name: "weekly" };
  expect(checkForm(ok, [])).toEqual({});
  expect(Object.keys(checkForm({ ...newForm(""), perRun: "0", maxAgeDays: "366" }, []))).toEqual([
    "name",
    "pool",
    "perRun",
    "maxAgeDays",
  ]);
  const bad = { ...ok, target: "names" as const, timeoutMin: "61", targetMin: "x" };
  expect(Object.keys(checkForm(bad, ["weekly"]))).toEqual([
    "name",
    "vms",
    "timeoutMin",
    "targetMin",
  ]);
  expect(checkForm({ ...ok, target: "labels", labels: "x" }, null)).toHaveProperty("vms");
});

it("knows how long it takes to check every VM once, and where a run is", () => {
  expect(cycleDays(40, 10, 1)).toBe(28);
  expect(cycleDays(41, 10, 1)).toBe(35);
  expect(cycleDays(5, 10, 0)).toBe(1);
  const items = [BODY.items[0]!, { vm: DB.id, name: "db" }];
  expect(runProgress({ number: 3, started_at: NOW, items })).toEqual({
    done: 1,
    total: 2,
    current: "db",
  });
  expect(bodyOf(SIGNED).cluster).toBe("서울");
});

it("lists the schedules, shows why a VM is not confirmed, and checks one VM now", async () => {
  const sent = serve([PROOF]);
  const user = userEvent.setup();
  const { container } = page();
  const table = await screen.findByRole("table", { name: "Scheduled recovery checks" });
  expect(await within(table).findByText("1 / 3")).toBeVisible();
  expect(within(table).getByText("1 overdue")).toBeVisible();
  await expectNoAxeViolations(container);
  await user.click(screen.getByRole("button", { name: "Open weekly" }));
  const sheet = await screen.findByRole("dialog", { name: "weekly" });
  expect(await within(sheet).findByText(/1 of 3 VMs were confirmed/)).toBeVisible();
  expect(within(sheet).getByText(/do not exist: gone/)).toBeVisible();
  const mail = within(sheet).getByRole("row", { name: /mail/ });
  expect(mail).toHaveTextContent(/Failed.*Overdue/);
  expect(mail).toHaveTextContent("no answer in 900 s");
  expect(within(sheet).getByRole("row", { name: /web/ })).toHaveTextContent("Not checked yet");
  await user.click(within(mail).getByRole("button", { name: /Check now/ }));
  await waitFor(() =>
    expect(sent).toEqual([
      {
        call: `POST /recovery-proofs/${PROOF.id}/actions/run`,
        match: null,
        body: { vms: [MAIL.id] },
      },
    ]),
  );
});

it("shows a signed report with every result", async () => {
  serve([PROOF]);
  const user = userEvent.setup();
  page();
  await user.click(await screen.findByRole("button", { name: "Open weekly" }));
  const sheet = await screen.findByRole("dialog", { name: "weekly" });
  await user.click(within(sheet).getByRole("tab", { name: "Reports" }));
  await user.click(await within(sheet).findByRole("button", { name: "Open the report of run 2" }));
  const report = await screen.findByRole("dialog", { name: /report of weekly, run 2/ });
  expect(await within(report).findByText("서울 (ab12)")).toBeVisible();
  expect(within(report).getByText("1 of 3 covered")).toBeVisible();
  expect(within(report).getByRole("row", { name: /mail/ })).toHaveTextContent(/Failed.*store:main/);
  await expectNoAxeViolations(report);
});

it("adds a schedule, and warns when the VMs cannot all be checked in time", async () => {
  const sent = serve([PROOF]);
  const user = userEvent.setup();
  page();
  await user.click(await screen.findByRole("button", { name: "Add schedule" }));
  const form = await screen.findByRole("dialog", { name: "Add schedule" });
  await user.type(within(form).getByLabelText("Name"), "weekly");
  await user.click(within(form).getByRole("button", { name: "Add" }));
  expect(await within(form).findByText("This name is already in use.")).toBeVisible();
  await user.type(within(form).getByLabelText("Name"), "-db");
  expect(within(form).getByText("Checking all 3 VMs once takes about 7 days.")).toBeVisible();
  const perRun = within(form).getByLabelText("VMs per run");
  await user.clear(perRun);
  await user.type(perRun, "1");
  const age = within(form).getByLabelText("Confirm within (days)");
  await user.clear(age);
  await user.type(age, "14");
  expect(within(form).getByText(/about 21 days, longer than the 14 days/)).toBeVisible();
  await user.click(within(form).getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({
    call: "POST /recovery-proofs",
    body: {
      name: "weekly-db",
      spec: { enabled: true, vms: { all: true }, pool: "local", per_run: 1, max_age_days: 14 },
    },
  });
});

it("turns a schedule off with everything else kept", async () => {
  const sent = serve([PROOF]);
  const user = userEvent.setup();
  page();
  const row = await screen.findByRole("row", { name: /weekly/ });
  await user.click(within(row).getByRole("button", { name: /More actions|Actions/ }));
  await user.click(await screen.findByRole("menuitem", { name: "Turn off" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    call: `PUT /recovery-proofs/${PROOF.id}`,
    match: "5",
    body: { spec: { ...PROOF.spec, enabled: false }, labels: {} },
  });
});

it("says why nothing can be added while a node is older", async () => {
  serve([], []);
  page();
  expect(await screen.findByText(/Some nodes run an older version/)).toBeVisible();
  expect(screen.queryByRole("button", { name: "Add schedule" })).toBeNull();
});
