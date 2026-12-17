import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { BackupJobsPage } from "@/backups/BackupJobsPage";
import { RemoteTargetFields } from "@/backups/RemoteTargetFields";
import { formatStamp } from "@/lib/format";
import { backupJob, pool, remote } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

// 일정은 이 브라우저의 시간대로 보이고 넣는다 — 시험은 UTC 브라우저로(시간대를 옮기는 시험만 서울로 바꾼다)
beforeEach(() => {
  vi.spyOn(Date.prototype, "getTimezoneOffset").mockReturnValue(0);
});
const SCHEDULE = "Schedule (UTC)";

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

/** 작성기 서랍을 연다 */
async function openCreate() {
  await create();
  return screen.findByRole("dialog", { name: "Create backup schedule" });
}

/** 이름이 `title`로 시작하는 패널 값 단추 */
const panel = (title: string) => screen.getByRole("button", { name: new RegExp(`^${title}`) });

const apply = (dialog: HTMLElement) =>
  userEvent.click(within(dialog).getByRole("button", { name: "Apply" }));

/** 창이 닫힐 때까지 */
const closed = (name: string) =>
  waitFor(() => expect(screen.queryByRole("dialog", { name })).toBeNull());

it("creates a job with the recommended defaults in one click", async () => {
  // 다른 일정이 01:00에 돈다 — 조용한 시각은 30분 떨어진 01:30. 여유가 가장 큰 백업 풀 자동.
  mockLists({
    "backup-job": [backupJob("early", 8, { spec: { schedule: { at: "01:00", days: [] } } })],
    "storage-pool": [pool("local"), pool("bk", { backups: true })],
  });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(backupJob("daily-all", 9), { status: 201 });
    }),
  );
  const { container } = renderPage(<BackupJobsPage />);
  await openCreate();
  expect(panel("What")).toHaveAccessibleName("What: All VMs");
  expect(panel("Where to")).toHaveAccessibleName(/^Where to: bk/);
  expect(panel("When")).toHaveAccessibleName(/^When: Every day 01:30 \(UTC\)/);
  expect(panel("How long")).toHaveAccessibleName(/^How long: 7 daily, 4 weekly/);
  expect(panel("Name")).toHaveAccessibleName(/^Name: daily-all/);
  // 시각표 칸 이름에 다른 일정
  const when = await openPanelOf("When");
  expect(within(when).getByRole("gridcell", { name: /^Mon 01:30/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(
    within(when).getByRole("gridcell", { name: "Mon 01:30 · also runs: early" }),
  ).toBeVisible();
  // 시각을 적는 글 칸은 없다
  expect(within(when).queryByRole("textbox")).toBeNull();
  await userEvent.keyboard("{Escape}");
  await closed("When");
  await expectNoAxeViolations(container, { disable: ["region"] });
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  expect(await screen.findByText("Backup schedule daily-all created.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "daily-all",
    spec: {
      vms: { all: true },
      pool: "bk",
      schedule: { at: "01:30", days: [] },
      keep: { last: 0, daily: 7, weekly: 4, monthly: 0 },
      enabled: true,
    },
  });
});

/** 패널을 눌러 그 고르기 창 */
async function openPanelOf(title: string) {
  await userEvent.click(panel(title));
  return screen.findByRole("dialog", { name: new RegExp(`^${title}`) });
}

it("paints days on the weekly grid with arrows and Space", async () => {
  mockLists({ "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(backupJob("prod", 9), { status: 201 });
    }),
  );
  renderPage(<BackupJobsPage />);
  await openCreate();
  const when = await openPanelOf("When");
  const grid = within(when).getByRole("grid", { name: "Weekly schedule (UTC)" });
  // 칸은 7요일 × 24시, 첫 칸은 일정의 시각(월 01:00)
  expect(within(grid).getAllByRole("gridcell")).toHaveLength(7 * 24);
  const mon1 = within(grid).getByRole("gridcell", { name: "Mon 01:00" });
  expect(mon1).toHaveAttribute("tabindex", "0");
  mon1.focus();
  // 매일에서 월을 지우고, 아래로(화)·Space로 화도 지운다 — 남은 수~일
  await userEvent.keyboard(" ");
  expect(mon1).toHaveAttribute("aria-selected", "false");
  await userEvent.keyboard("{ArrowDown} ");
  expect(within(grid).getByRole("gridcell", { name: "Tue 01:00" })).toHaveAttribute(
    "aria-selected",
    "false",
  );
  // 오른쪽 둘(03시)에서 Space — 일정이 03:00으로 옮기고 그 요일(화)을 켠다
  await userEvent.keyboard("{ArrowRight}{ArrowRight} ");
  expect(within(grid).getByRole("gridcell", { name: "Tue 03:00" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(within(grid).getByRole("gridcell", { name: "Wed 03:00" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(within(grid).getByRole("gridcell", { name: "Mon 03:00" })).toHaveAttribute(
    "aria-selected",
    "false",
  );
  await userEvent.selectOptions(within(when).getByLabelText("Minute"), ":15");
  await userEvent.keyboard("{Escape}");
  await closed("When");
  expect(panel("When")).toHaveAccessibleName(/^When: Tue, Wed, Thu, Fri, Sat, Sun 03:15 \(UTC\)/);
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toMatchObject({
    spec: { schedule: { at: "03:15", days: ["tue", "wed", "thu", "fri", "sat", "sun"] } },
  });
});

// 휴대폰 폭(640px 밑): 시각표를 돌려 그린다(요일이 열) — 화살표는 보이는 방향을 따르고 끄는 방향 글도 "가로로"다.
it("turns the weekly grid on a phone so the arrows follow what is seen", async () => {
  const phone = vi.spyOn(window, "matchMedia").mockImplementation(
    (query: string) =>
      ({
        matches: query === "(max-width: 639px)",
        media: query,
        onchange: null,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => false,
      }) as MediaQueryList,
  );
  try {
    mockLists({ "storage-pool": [pool("bk", { backups: true })] });
    mockRemotes();
    renderPage(<BackupJobsPage />);
    await openCreate();
    const when = await openPanelOf("When");
    const grid = within(when).getByRole("grid", { name: "Weekly schedule (UTC)" });
    expect(grid).toHaveClass("cx-week-turned");
    expect(within(when).getByText(/drag across its row/)).toBeInTheDocument();
    within(grid).getByRole("gridcell", { name: "Mon 01:00" }).focus();
    // 아래는 다음 시, 오른쪽은 다음 요일
    await userEvent.keyboard("{ArrowDown}");
    expect(within(grid).getByRole("gridcell", { name: "Mon 02:00" })).toHaveFocus();
    await userEvent.keyboard("{ArrowRight}");
    expect(within(grid).getByRole("gridcell", { name: "Tue 02:00" })).toHaveFocus();
  } finally {
    phone.mockRestore();
  }
});

let posts = 0;
it("creates a job that copies its backups to a remote cluster", async () => {
  mockLists({ "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      posts++;
      return HttpResponse.json(copying, { status: 201 });
    }),
  );
  renderPage(<BackupJobsPage />);
  await openCreate();
  let dialog = await openPanelOf("Copies and replication");
  await within(dialog).findByRole("option", { name: "dr" });
  await userEvent.selectOptions(within(dialog).getByLabelText("Copy to a remote cluster"), "dr");
  await within(dialog).findByRole("option", { name: "dr-bk2" });
  await apply(dialog);
  await closed("Copies and replication");
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  // 원격 풀이 비었다 — 그 창이 열리고 까닭을 보인다
  dialog = await screen.findByRole("dialog", { name: /^Copies and replication/ });
  expect(within(dialog).getByText("Choose a storage pool.")).toBeVisible();
  await userEvent.selectOptions(
    within(dialog).getByLabelText("Backup pool on the remote cluster"),
    "dr-bk2",
  );
  await apply(dialog);
  await closed("Copies and replication");
  expect(panel("Copies and replication")).toHaveAccessibleName(
    /^Copies and replication: dr \/ dr-bk2/,
  );
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  expect((await screen.findAllByText("Backup schedule daily-all created."))[0]).toBeInTheDocument();
  expect(posts).toBe(1);
  expect(body).toEqual({
    name: "daily-all",
    spec: {
      vms: { all: true },
      pool: "bk",
      schedule: { at: "01:00", days: [] },
      keep: { last: 0, daily: 7, weekly: 4, monthly: 0 },
      enabled: true,
      replicate: { remote: "dr", pool: "dr-bk2" },
    },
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
  await screen.findByRole("dialog", { name: "Edit offsite" });
  const dialog = await openPanelOf("Copies and replication");
  await within(dialog).findByRole("option", { name: "dr-bk" });
  expect(within(dialog).getByLabelText("Copy to a remote cluster")).toHaveValue("dr");
  expect(within(dialog).getByLabelText("Backup pool on the remote cluster")).toHaveValue("dr-bk");
  await userEvent.selectOptions(
    within(dialog).getByLabelText("Copy to a remote cluster"),
    "Do not copy",
  );
  expect(
    within(dialog).queryByLabelText("Backup pool on the remote cluster"),
  ).not.toBeInTheDocument();
  await apply(dialog);
  await closed("Copies and replication");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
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
  await openCreate();
  // 백업 풀만 고를 수 있다.
  let dialog = await openPanelOf("Where to");
  expect(
    within(dialog)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual([expect.stringMatching(/^bk/), expect.stringMatching(/^bk2/)]);
  await userEvent.click(within(dialog).getByRole("option", { name: /^bk2/ }));
  await closed("Where to");
  // 레이블로 — 비운 채 만들면 그 칸으로
  dialog = await openPanelOf("What");
  await userEvent.click(within(dialog).getByRole("option", { name: /^VMs with labels/ }));
  await userEvent.keyboard("{Escape}");
  await closed("What");
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  dialog = await screen.findByRole("dialog", { name: /^What/ });
  expect(within(dialog).getByLabelText("Labels")).toHaveAccessibleDescription(
    expect.stringContaining("Enter at least one KEY=VALUE label."),
  );
  await userEvent.type(within(dialog).getByLabelText("Labels"), "tier=prod");
  await apply(dialog);
  await closed("What");
  // 이름은 대상에서 — 이미 있는 이름이면 까닭
  dialog = await openPanelOf("Name");
  expect(within(dialog).getByLabelText("Name")).toHaveValue("daily-prod");
  await userEvent.clear(within(dialog).getByLabelText("Name"));
  await userEvent.type(within(dialog).getByLabelText("Name"), "nightly");
  expect(within(dialog).getByLabelText("Name")).toHaveAccessibleDescription(
    expect.stringContaining("A backup schedule with this name already exists."),
  );
  await userEvent.clear(within(dialog).getByLabelText("Name"));
  await userEvent.type(within(dialog).getByLabelText("Name"), "prod");
  await apply(dialog);
  await closed("Name");
  // 보존: 직접
  dialog = await openPanelOf("How long");
  await userEvent.clear(within(dialog).getByLabelText("Daily"));
  await userEvent.clear(within(dialog).getByLabelText("Weekly"));
  await userEvent.type(within(dialog).getByLabelText("Last"), "2");
  await userEvent.type(within(dialog).getByLabelText("Monthly"), "6");
  await apply(dialog);
  await closed("How long");
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  expect(await screen.findByText("Backup schedule prod created.")).toBeInTheDocument();
  expect(body).toEqual({
    name: "prod",
    spec: {
      vms: { labels: { tier: "prod" } },
      pool: "bk2",
      // nightly(03:00)과 30분 넘게 떨어진 첫 밤 시각
      schedule: { at: "01:00", days: [] },
      keep: { last: 2, daily: 0, weekly: 0, monthly: 6 },
      enabled: true,
    },
  });
});

it("offers retention presets and the weekly preset", async () => {
  mockLists({ "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(backupJob("x", 9), { status: 201 });
    }),
  );
  renderPage(<BackupJobsPage />);
  await openCreate();
  await userEvent.selectOptions(screen.getByLabelText("Preset"), "Weekly");
  expect(panel("When")).toHaveAccessibleName(/^When: Sun 01:00/);
  const dialog = await openPanelOf("How long");
  await userEvent.click(within(dialog).getByRole("option", { name: /^Last 7/ }));
  await closed("How long");
  expect(panel("How long")).toHaveAccessibleName(/^How long: last 7/);
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toMatchObject({
    spec: {
      schedule: { at: "01:00", days: ["sun"] },
      keep: { last: 7, daily: 0, weekly: 0, monthly: 0 },
    },
  });
});

it("creates a similar job from a row", async () => {
  mockLists({ "backup-job": [nightly], "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-jobs"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(backupJob("nightly-2", 9), { status: 201 });
    }),
  );
  renderPage(<BackupJobsPage />);
  await userEvent.click((await rowMenuItem("nightly", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Create backup schedule" });
  expect(panel("Name")).toHaveAccessibleName(/^Name: nightly-2/);
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({
    name: "nightly-2",
    spec: {
      vms: { labels: { tier: "prod" } },
      pool: "bk",
      schedule: { at: "03:00", days: ["mon", "wed"] },
      keep: { last: 2, daily: 0, weekly: 4, monthly: 0 },
      enabled: true,
    },
  });
});

it("edits a job and sends only what changed", async () => {
  mockLists({ "backup-job": [nightly], "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  const bodies: unknown[] = [];
  server.use(
    http.patch(apiUrl(`/backup-jobs/${nightly.id}`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(nightly);
    }),
  );
  renderPage(<BackupJobsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Edit nightly" }));
  await screen.findByRole("dialog", { name: "Edit nightly" });
  expect(panel("What")).toHaveAccessibleName("What: tier=prod");
  expect(panel("When")).toHaveAccessibleName(/^When: Mon, Wed 03:00/);
  // 이름은 고치지 않는다
  expect(screen.queryByRole("button", { name: /^Name/ })).toBeNull();
  const when = await openPanelOf("When");
  await userEvent.click(within(when).getByRole("gridcell", { name: "Mon 03:00" }));
  await userEvent.keyboard("{Escape}");
  await closed("When");
  const mode = await openPanelOf("Mode");
  await userEvent.click(within(mode).getByLabelText("Run on schedule"));
  await apply(mode);
  await closed("Mode");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Backup schedule nightly saved.")).toBeInTheDocument();
  expect(bodies).toEqual([{ schedule: { at: "03:00", days: ["wed"] }, enabled: false }]);
});

it("saves nothing when an edit changes nothing", async () => {
  mockLists({ "backup-job": [nightly], "storage-pool": [pool("bk", { backups: true })] });
  mockRemotes();
  const patch = vi.fn();
  server.use(http.patch(apiUrl(`/backup-jobs/${nightly.id}`), patch));
  renderPage(<BackupJobsPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Edit nightly" }));
  await screen.findByRole("dialog", { name: "Edit nightly" });
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(patch).not.toHaveBeenCalled();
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
  await screen.findByRole("dialog", { name: "Edit weekly" });
  let dialog = await openPanelOf("Mode");
  const every = within(dialog).getByLabelText("Incremental backups between full backups");
  expect(every).toHaveValue("0");
  await userEvent.clear(every);
  await userEvent.type(every, "x");
  await apply(dialog);
  await closed("Mode");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  dialog = await screen.findByRole("dialog", { name: /^Mode/ });
  expect(
    within(dialog).getByLabelText("Incremental backups between full backups"),
  ).toHaveAccessibleDescription(expect.stringContaining("Enter a whole number of 0 or more."));
  await userEvent.clear(within(dialog).getByLabelText("Incremental backups between full backups"));
  await userEvent.type(
    within(dialog).getByLabelText("Incremental backups between full backups"),
    "6",
  );
  await apply(dialog);
  await closed("Mode");
  // 증분 백업도 원격으로 복제한다.
  dialog = await openPanelOf("Copies and replication");
  await within(dialog).findByRole("option", { name: "dr" });
  await userEvent.selectOptions(within(dialog).getByLabelText("Copy to a remote cluster"), "dr");
  await within(dialog).findByRole("option", { name: "dr-bk" });
  await userEvent.selectOptions(
    within(dialog).getByLabelText("Backup pool on the remote cluster"),
    "dr-bk",
  );
  await apply(dialog);
  await closed("Copies and replication");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Backup schedule weekly saved.")).toBeInTheDocument();
  expect(body).toEqual({ full_every: 6, replicate: { remote: "dr", pool: "dr-bk" } });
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

  await openCreate();
  // 매주(일) 프리셋에서 월 03시를 누르면 그 시로 옮기며 월을 켜고, 일 03시를 눌러 일을 끈다
  await userEvent.selectOptions(screen.getByLabelText("Preset"), "Weekly");
  const when = await openPanelOf("When");
  const grid = within(when).getByRole("grid", { name: "Weekly schedule (UTC+9)" });
  // 다른 일정(seoul)은 이 시간대의 월 03시에 돈다
  await userEvent.click(
    within(grid).getByRole("gridcell", { name: "Mon 03:00 · also runs: seoul" }),
  );
  await userEvent.click(within(grid).getByRole("gridcell", { name: /^Sun 03:00/ }));
  expect(
    within(when).getByText("Saved on the server as Sun 18:00 UTC. Pick a quiet time."),
  ).toBeVisible();
  await userEvent.keyboard("{Escape}");
  await closed("When");
  await userEvent.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toMatchObject({ spec: { schedule: { at: "18:00", days: ["sun"] } } });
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
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 머리의 단추(첫째)와 빈 상태 판의 단추(둘째)가 같은 이름이다 — 빈 상태 판의 것을 누른다
  await userEvent.click(screen.getAllByRole("button", { name: "Create backup schedule" })[1]!);
  expect(await screen.findByRole("dialog", { name: "Create backup schedule" })).toBeVisible();
});
