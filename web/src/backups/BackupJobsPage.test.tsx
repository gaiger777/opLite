import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { BackupJobsPage } from "@/backups/BackupJobsPage";
import { RemoteTargetFields } from "@/backups/RemoteTargetFields";
import { formatStamp } from "@/lib/format";
import { backupJob, pool, remote } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

// 일정은 이 브라우저의 시간대로 보이고 넣는다 — 시험은 UTC 브라우저로(시간대를 옮기는 시험만 서울로 바꾼다)
beforeEach(() => {
  vi.spyOn(Date.prototype, "getTimezoneOffset").mockReturnValue(0);
});
const SCHEDULE = "Schedule (UTC)";
const TIME = "Time (UTC)";

const nightly = backupJob("nightly", 1, {
  spec: {
    vms: { labels: { tier: "prod" } },
    schedule: { at: "03:00", days: ["mon", "wed"] },
    keep: { last: 2, daily: 0, weekly: 4, monthly: 0 },
  },
  status: {
    last_run: { started_at: 1_793_674_800, finished_at: 1_793_675_100, ok: 3, failed: 1 },
    errors: [{ vm: "db", error: "a backup of this VM is already running" }],
  },
});
const running = backupJob("hourly", 2, {
  spec: { vms: { names: ["web", "db"] }, keep: { last: 0, daily: 0, weekly: 0, monthly: 0 } },
  status: { run: { started_at: 1, queue: ["x", "y"], backups: [] } },
});
const off = backupJob("weekly", 3, { spec: { enabled: false } });
const copying = backupJob("offsite", 4, { spec: { replicate: { remote: "dr", pool: "dr-bk" } } });

/** 원격 dr과 그 백업 풀 dr-bk·dr-bk2(중계) */
function mockRemotes() {
  server.use(
    http.get(apiUrl("/remotes"), () => HttpResponse.json({ revision: 1, items: [remote("dr")] })),
    http.get(apiUrl("/remotes/dr/api/storage-pools"), () =>
      HttpResponse.json({
        revision: 1,
        items: [pool("dr-bk", { backups: true }), pool("dr-bk2", { backups: true })],
      }),
    ),
  );
}

/** 머리의 "백업 일정 만들기"(풀 목록을 읽은 뒤에 눌린다) */
async function create() {
  await waitFor(() =>
    expect(screen.getAllByRole("button", { name: "Create backup schedule" })[0]).toBeEnabled(),
  );
  await userEvent.click(screen.getAllByRole("button", { name: "Create backup schedule" })[0]!);
}

function cells(table: HTMLElement, name: string) {
  const headers = within(table).getAllByRole("columnheader");
  const row = within(table).getByText(name).closest("tr")!;
  return (header: string) =>
    within(row).getAllByRole("cell")[headers.findIndex((h) => h.textContent === header)];
}

it("lists jobs with their schedule, retention and runs in the browser time zone", async () => {
  mockLists({ "backup-job": [off, running, nightly] });
  renderPage(<BackupJobsPage />);
  const table = await screen.findByRole("table", { name: "Backup schedules" });
  await within(table).findByText("nightly");
  const job = cells(table, "nightly");
  expect(job("VMs")).toHaveTextContent("tier=prod");
  expect(job(SCHEDULE)).toHaveTextContent("Mon, Wed 03:00");
  expect(job("Keep")).toHaveTextContent("last 2, 4 weekly");
  expect(job("State")).toHaveTextContent("On");
  // 정확한 시각(해까지), 풍선에 지금에서 잰 말과 UTC
  expect(job("Next run")).toHaveTextContent(formatStamp(new Date(1_793_761_200_000)));
  expect(
    within(job("Next run")!)
      .getByText(/^\d{4}-/)
      .closest("time"),
  ).toHaveAttribute("title", expect.stringContaining("2026-11-04 03:00 UTC"));
  expect(job("Last run")).toHaveTextContent(
    `${formatStamp(new Date(1_793_675_100_000))}3 ok, 1 failed`,
  );
  expect(job("Last run")).toHaveTextContent("db: a backup of this VM is already running");

  const hourly = cells(table, "hourly");
  expect(hourly("VMs")).toHaveTextContent("web, db");
  expect(hourly(SCHEDULE)).toHaveTextContent("Every day 03:00");
  expect(hourly("Keep")).toHaveTextContent("All backups");
  // 도는 동안 스위치는 그 자리에 막힌 채 남고(열 폭이 같다) 까닭을 말한다
  expect(hourly("State")).toHaveTextContent("Running");
  const runningSwitch = screen.getByRole("switch", { name: "Turn on hourly" });
  expect(runningSwitch).toBeDisabled();
  expect(runningSwitch).toHaveAccessibleDescription(
    "It is running now (2 VMs waiting). Turn it on or off when it finishes.",
  );
  expect(hourly("Last run")).toHaveTextContent("—");
  // 진행 중이거나 꺼 둔 작업은 지금 실행할 수 없다(막힌 주 동작 + 까닭).
  expect(screen.getByRole("button", { name: "Run now hourly" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(screen.getByRole("button", { name: "Run now hourly" })).toHaveAccessibleDescription(
    "It is running now.",
  );

  const weekly = cells(table, "weekly");
  expect(weekly("VMs")).toHaveTextContent("All VMs");
  expect(weekly("State")).toHaveTextContent("Off");
  expect(weekly("Next run")).toHaveTextContent("—");
  // 원격 복사를 하는 일정이 없으면 그 열은 없다
  expect(within(table).queryByRole("columnheader", { name: "Remote copy" })).toBeNull();
  expect(screen.getByRole("button", { name: "Run now weekly" })).toHaveAccessibleDescription(
    "The schedule is off. Turn it on first.",
  );
  // 켬/끔은 줄의 스위치
  expect(screen.getByRole("switch", { name: "Turn on weekly" })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: "Turn on nightly" })).toBeChecked();
  // 이름 순
  expect(
    within(table)
      .getAllByRole("row")
      .map((r) => r.firstChild?.textContent),
  ).toEqual(["Name", "hourly", "nightly", "weekly"]);
});

it("shows where a job copies its backups", async () => {
  mockLists({ "backup-job": [copying] });
  renderPage(<BackupJobsPage />);
  const table = await screen.findByRole("table", { name: "Backup schedules" });
  await within(table).findByText("offsite");
  expect(cells(table, "offsite")("Remote copy")).toHaveTextContent("dr / dr-bk");
});

it("creates a job that copies its backups to a remote cluster", async () => {
  mockLists({ "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(copying, { status: 201 });
    }),
  );
  renderPage(<BackupJobsPage />);
  await create();
  const dialog = await screen.findByRole("dialog", { name: "Create backup schedule" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "offsite");
  await userEvent.type(within(dialog).getByLabelText(TIME), "03:00");
  await within(dialog).findByRole("option", { name: "dr" });
  await userEvent.selectOptions(within(dialog).getByLabelText("Copy to a remote cluster"), "dr");
  await within(dialog).findByRole("option", { name: "dr-bk2" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByText("Choose a storage pool.")).toBeVisible();
  await userEvent.selectOptions(
    within(dialog).getByLabelText("Backup pool on the remote cluster"),
    "dr-bk2",
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(await screen.findByText("Backup schedule offsite created.")).toBeInTheDocument();
  expect(body).toMatchObject({
    name: "offsite",
    spec: { pool: "bk", replicate: { remote: "dr", pool: "dr-bk2" } },
  });
});

it("turns off copying to a remote cluster", async () => {
  mockLists({ "backup-job": [copying], "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/backup-jobs/${copying.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(copying);
    }),
  );
  renderPage(<BackupJobsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Edit offsite" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit offsite" });
  expect(within(dialog).getByLabelText("Copy to a remote cluster")).toHaveValue("dr");
  expect(within(dialog).getByLabelText("Backup pool on the remote cluster")).toHaveValue("dr-bk");
  await userEvent.selectOptions(
    within(dialog).getByLabelText("Copy to a remote cluster"),
    "Do not copy",
  );
  expect(
    within(dialog).queryByLabelText("Backup pool on the remote cluster"),
  ).not.toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Backup schedule offsite saved.")).toBeInTheDocument();
  expect(body).toEqual({ replicate: null });
});

it("creates a job after checking the form", async () => {
  mockLists({
    "backup-job": [nightly],
    "storage-pool": [pool("local"), pool("bk", { backups: true }), pool("bk2", { backups: true })],
  });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(backupJob("prod", 9), { status: 201 });
    }),
  );
  renderPage(<BackupJobsPage />);
  await create();
  const dialog = await screen.findByRole("dialog", { name: "Create backup schedule" });
  // 백업 풀만 고를 수 있다.
  expect(
    within(within(dialog).getByLabelText("Backup pool"))
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["bk", "bk2"]);
  await userEvent.type(within(dialog).getByLabelText("Name"), "nightly");
  await userEvent.selectOptions(within(dialog).getByLabelText("VMs to back up"), "labels");
  await userEvent.type(within(dialog).getByLabelText(TIME), "25:00");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(
    within(dialog).getByText("A backup schedule with this name already exists."),
  ).toBeVisible();
  expect(within(dialog).getByText("Enter at least one KEY=VALUE label.")).toBeVisible();
  expect(within(dialog).getByText("Enter a time from 00:00 to 23:59.")).toBeVisible();

  await userEvent.clear(within(dialog).getByLabelText("Name"));
  await userEvent.type(within(dialog).getByLabelText("Name"), "prod");
  await userEvent.selectOptions(within(dialog).getByLabelText("Backup pool"), "bk2");
  await userEvent.type(within(dialog).getByLabelText("Labels"), "tier=prod");
  await userEvent.clear(within(dialog).getByLabelText(TIME));
  await userEvent.type(within(dialog).getByLabelText(TIME), "01:30");
  await userEvent.click(within(dialog).getByLabelText("Sat"));
  await userEvent.type(within(dialog).getByLabelText("Last"), "2");
  await userEvent.type(within(dialog).getByLabelText("Monthly"), "6");
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(await screen.findByText("Backup schedule prod created.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "prod",
    spec: {
      vms: { labels: { tier: "prod" } },
      pool: "bk2",
      schedule: { at: "01:30", days: ["sat"] },
      keep: { last: 2, daily: 0, weekly: 0, monthly: 6 },
      enabled: true,
    },
  });
});

it("edits a job and sends only what changed", async () => {
  mockLists({ "backup-job": [nightly], "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/backup-jobs/${nightly.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(nightly);
    }),
  );
  renderPage(<BackupJobsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Edit nightly" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit nightly" });
  expect(within(dialog).getByLabelText("Labels")).toHaveValue("tier=prod");
  expect(within(dialog).getByLabelText("Mon")).toBeChecked();
  expect(within(dialog).getByLabelText("Weekly")).toHaveValue("4");
  // 바꾼 것이 없으면 저장하지 않는다.
  expect(within(dialog).getByRole("button", { name: "Save" })).toBeDisabled();
  await userEvent.click(within(dialog).getByLabelText("Mon"));
  await userEvent.click(within(dialog).getByLabelText("Run on schedule"));
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Backup schedule nightly saved.")).toBeInTheDocument();
  expect(body).toEqual({ schedule: { at: "03:00", days: ["wed"] }, enabled: false });
});

it("runs a job now and explains a refusal", async () => {
  mockLists({ "backup-job": [nightly] });
  let calls = 0;
  server.use(
    http.post(apiUrl(`/backup-jobs/${nightly.id}/run`), () => {
      calls += 1;
      return calls === 1
        ? HttpResponse.json(nightly)
        : HttpResponse.json(
            { code: "job_running", message: 'backup job "nightly" is already running' },
            { status: 409 },
          );
    }),
  );
  renderPage(<BackupJobsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Run now nightly" }));
  expect(
    await screen.findByText("nightly starts at the scheduler's next check."),
  ).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Run now nightly" }));
  expect(
    await screen.findByText(
      /^The backup schedule is already running\. Wait for the run to finish\. Details: /,
    ),
  ).toBeInTheDocument();
});

it("deletes a job after confirming and keeps its backups", async () => {
  mockLists({ "backup-job": [nightly] });
  let deleted = false;
  server.use(
    http.delete(apiUrl(`/backup-jobs/${nightly.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<BackupJobsPage />);
  await screen.findByText("nightly");
  await userEvent.click((await rowMenuItem("nightly", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog", {
    name: "Delete backup schedule nightly?",
  });
  expect(dialog).toHaveTextContent("The backups it made are kept.");
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Backup schedule nightly deleted.")).toBeInTheDocument();
  expect(deleted).toBe(true);
});

it("lets operators change jobs and viewers only read them", async () => {
  mockLists({ "backup-job": [nightly] });
  const { unmount } = renderPage(<BackupJobsPage />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByRole("button", { name: "Run now nightly" })).toBeEnabled();
  expect(screen.getByRole("button", { name: "Create backup schedule" })).toBeInTheDocument();
  unmount();
  renderPage(<BackupJobsPage />, { as: { ...ADMIN, role: "viewer" } });
  expect(await screen.findByText("nightly")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Run now nightly" })).not.toBeInTheDocument();
  // 읽기만 하는 사람에게는 스위치 대신 상태 칩
  expect(screen.queryByRole("switch")).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create backup schedule" })).not.toBeInTheDocument();
});

it("makes incremental backups between full ones", async () => {
  const incremental = backupJob("daily", 5, { spec: { full_every: 6 } });
  mockLists({ "backup-job": [incremental, off], "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/backup-jobs/${off.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(off);
    }),
  );
  renderPage(<BackupJobsPage />);
  const table = await screen.findByRole("table", { name: "Backup schedules" });
  await within(table).findByText("daily");
  expect(cells(table, "daily")(SCHEDULE)).toHaveTextContent(
    "Incremental, full after 6 incremental backups",
  );
  expect(cells(table, "weekly")(SCHEDULE)).not.toHaveTextContent("Incremental");

  await userEvent.click(screen.getByRole("button", { name: "Edit weekly" }));
  const dialog = await screen.findByRole("dialog", { name: "Edit weekly" });
  const every = within(dialog).getByLabelText("Incremental backups between full backups");
  expect(every).toHaveValue("0");
  await userEvent.clear(every);
  await userEvent.type(every, "x");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(within(dialog).getByText("Enter a whole number of 0 or more.")).toBeVisible();
  // 증분 백업도 원격으로 복제한다.
  await userEvent.clear(every);
  await userEvent.type(every, "6");
  await within(dialog).findByRole("option", { name: "dr" });
  await userEvent.selectOptions(within(dialog).getByLabelText("Copy to a remote cluster"), "dr");
  await within(dialog).findByRole("option", { name: "dr-bk" });
  await userEvent.selectOptions(
    within(dialog).getByLabelText("Backup pool on the remote cluster"),
    "dr-bk",
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Backup schedule weekly saved.")).toBeInTheDocument();
  expect(body).toEqual({ full_every: 6, replicate: { remote: "dr", pool: "dr-bk" } });
});

it("turns a job off from its row switch and undoes it from the toast", async () => {
  mockLists({ "backup-job": [nightly] });
  const bodies: unknown[] = [];
  server.use(
    http.patch(apiUrl(`/backup-jobs/${nightly.id}`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(nightly);
    }),
  );
  renderPage(<BackupJobsPage />);
  await userEvent.click(await screen.findByRole("switch", { name: "Turn on nightly" }));
  expect(await screen.findByText("Turned off backup schedule nightly.")).toBeInTheDocument();
  // 켬/끔 필드만 보낸다
  expect(bodies).toEqual([{ enabled: false }]);
  fireEvent.click(screen.getByRole("button", { name: "Undo" }));
  expect(await screen.findByText("Undone.")).toBeInTheDocument();
  expect(bodies).toEqual([{ enabled: false }, { enabled: true }]);
});

it("keeps each row busy on its own when two switches are flipped one after another", async () => {
  const weekly = backupJob("weekly", 3);
  mockLists({ "backup-job": [nightly, weekly] });
  const gates = new Map<string, () => void>();
  server.use(
    http.patch(apiUrl("/backup-jobs/:key"), async ({ params }) => {
      await new Promise<void>((done) => gates.set(String(params.key), done));
      return HttpResponse.json(nightly);
    }),
  );
  renderPage(<BackupJobsPage />);
  await userEvent.click(await screen.findByRole("switch", { name: "Turn on nightly" }));
  await userEvent.click(screen.getByRole("switch", { name: "Turn on weekly" }));
  await waitFor(() => expect(gates.size).toBe(2));
  // 앞의 것이 끝나도 뒤의 것은 아직 보내는 중이다
  gates.get(nightly.id)!();
  await waitFor(() =>
    expect(screen.getByRole("switch", { name: "Turn on nightly" })).not.toHaveAttribute(
      "aria-busy",
    ),
  );
  expect(screen.getByRole("switch", { name: "Turn on weekly" })).toHaveAttribute(
    "aria-busy",
    "true",
  );
  gates.get(weekly.id)!();
  await waitFor(() =>
    expect(screen.getByRole("switch", { name: "Turn on weekly" })).not.toHaveAttribute("aria-busy"),
  );
});

it("takes the time in the browser time zone and sends UTC (03:00 KST is 18:00 UTC the day before)", async () => {
  vi.spyOn(Date.prototype, "getTimezoneOffset").mockReturnValue(-540);
  mockLists({
    "backup-job": [backupJob("seoul", 7, { spec: { schedule: { at: "18:00", days: ["sun"] } } })],
    "storage-pool": [pool("bk", { backups: true })],
  });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(backupJob("prod", 9), { status: 201 });
    }),
  );
  renderPage(<BackupJobsPage />);
  const table = await screen.findByRole("table", { name: "Backup schedules" });
  await within(table).findByText("seoul");
  // 서버의 일 18:00 UTC는 서울의 월 03:00 — 풍선은 UTC
  expect(cells(table, "seoul")("Schedule (UTC+9)")).toHaveTextContent("Mon 03:00");
  expect(
    within(cells(table, "seoul")("Schedule (UTC+9)")!).getByTitle("Sun 18:00 UTC"),
  ).toBeInTheDocument();

  await create();
  const dialog = await screen.findByRole("dialog", { name: "Create backup schedule" });
  await userEvent.type(within(dialog).getByLabelText("Name"), "prod");
  await userEvent.type(within(dialog).getByLabelText("Time (UTC+9)"), "03:00");
  await userEvent.click(within(dialog).getByLabelText("Mon"));
  expect(
    within(dialog).getByText("Saved on the server as Sun 18:00 UTC. Pick a quiet time."),
  ).toBeVisible();
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toMatchObject({ spec: { schedule: { at: "18:00", days: ["sun"] } } });
});

it("explains the remote picker to users who cannot read remotes", async () => {
  // `GET /remotes`는 루트 cluster.read다. 빈 목록이나 오류 대신 한 줄로 알린다(리뷰 2).
  let asked = false;
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "backup.job"],
        root_contents: ["system.read", "backup.job"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
    http.get(apiUrl("/remotes"), () => {
      asked = true;
      return HttpResponse.json({ revision: 1, items: [] });
    }),
  );
  renderPage(
    <RemoteTargetFields
      id="t"
      label="Copy to a remote cluster"
      none="Do not copy"
      value={{ remote: "", pool: "" }}
      errors={{}}
      onChange={() => {}}
    />,
    { as: { ...ADMIN, role: "none" } },
  );
  expect(await screen.findByText(/choosing a remote cluster needs permission/)).toBeInTheDocument();
  expect(screen.queryByLabelText("Copy to a remote cluster")).not.toBeInTheDocument();
  expect(asked).toBe(false);
});

it("explains backup schedules and offers to create one when there are none", async () => {
  mockLists({ "backup-job": [], "storage-pool": [pool("bk", { backups: true })] });
  renderPage(<BackupJobsPage />);
  expect(await screen.findByText("No backup schedules.")).toBeVisible();
  expect(screen.queryByRole("table")).toBeNull();
  expect(screen.getByRole("heading", { name: "Backup schedules" })).toBeVisible();
  expect(screen.getByRole("button", { name: "Learn more" })).toBeVisible();
  // 머리의 단추(첫째)와 빈 상태 판의 단추(둘째)가 같은 이름이다 — 빈 상태 판의 것을 누른다
  await userEvent.click(screen.getAllByRole("button", { name: "Create backup schedule" })[1]!);
  expect(await screen.findByRole("dialog", { name: "Create backup schedule" })).toBeVisible();
});
