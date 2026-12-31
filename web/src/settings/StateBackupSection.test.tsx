// 계획 143-2c: 클러스터 상태 백업 카드 — 저장소(클러스터 안 풀이면 밖 저장소 권장)·일정·보관 개수, 키 만들기와 복구 키(복사·
// 보관 확인 뒤에만 닫힘), 파일 목록·내려받기, 제목 줄 오른쪽 "지금 백업", 마지막 실패
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { CEPH_KEY } from "@/ceph/ceph";
import i18n from "@/i18n";
import { SettingsPage } from "@/settings/SettingsPage";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { backupStore, CEPH, pool, task } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 1,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

const KEY = "OPK1-ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567-ABCD-EFGH-IJKL-MNOP-QRST-UVW";
const FP = "ab:cd:ef:01:23:45:67:89";

const EMPTY = { schedule: { at: "02:30", days: [] }, keep: 14, status: {} };

const STORES = [
  backupStore("local", 1, { spec: { backend: { pool: "bk" } } }),
  backupStore("nas", 2, { spec: { backend: { pool: "nfs1" } } }),
  backupStore("ours", 3, { spec: { backend: { pool: "files" } } }),
  backupStore("theirs", 4, { spec: { backend: { pool: "remote-fs" } } }),
];
const POOLS = [
  pool("bk"),
  pool("nfs1", { backend: { kind: "nfs", server: "10.0.0.5", export: "/export/bk" } }),
  pool("files", { backend: { kind: "cephfs", fs: "files", conf: CEPH.managed_conf } }),
  pool("remote-fs", { backend: { kind: "cephfs", fs: "files", conf: "/etc/ceph/other.conf" } }),
];

function mock(view: object, files: object[] = []) {
  mockLists({ "storage-pool": POOLS });
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(SETTINGS)),
    http.get(apiUrl("/backup-stores"), () => HttpResponse.json({ revision: 1, items: STORES })),
    http.get(apiUrl("/ceph"), () => HttpResponse.json(CEPH)),
    http.get(apiUrl("/cluster/state-backup"), () => HttpResponse.json(view)),
    http.get(apiUrl("/cluster/state-backup/files"), () => HttpResponse.json(files)),
  );
}

const open = () => renderPage(<SettingsPage />, { path: "/settings/state-backup" });
const card = () => screen.findByRole("region", { name: "Cluster state backup" });

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

it("picks a store, recommends one outside the cluster and saves through the save bar", async () => {
  mock(EMPTY);
  let sent: unknown;
  server.use(
    http.put(apiUrl("/cluster/state-backup"), async ({ request }) => {
      sent = await request.json();
      return HttpResponse.json({ ...EMPTY, ...(sent as object) });
    }),
  );
  const user = userEvent.setup();
  const { container } = open();
  const c = await card();
  // "지금 백업"은 카드 제목 줄 오른쪽에 늘 있다
  const header = within(c).getByRole("heading", { name: "Cluster state backup" }).parentElement!;
  expect(within(header).getByRole("button", { name: "Back up now" })).toBeVisible();
  // 저장소가 없으면 파일 목록 대신 한 줄(단추 없음)
  expect(c).toHaveTextContent("Choose a backup store to see its files.");
  await user.click(within(c).getByRole("button", { name: "Change Backup store" }));
  const select = within(c).getByRole("combobox", { name: "Backup store" });
  await user.selectOptions(select, "local");
  expect(within(c).getByRole("note")).toHaveTextContent(
    "A store outside the cluster (NFS·S3) is recommended.",
  );
  // 이 클러스터가 관리하는 Ceph는 안이고, 다른 곳의 Ceph는 밖이다.
  await user.selectOptions(select, "theirs");
  expect(within(c).queryByRole("note")).toBeNull();
  await user.selectOptions(select, "ours");
  expect(await within(c).findByRole("note")).toBeVisible();
  await user.selectOptions(select, "nas");
  expect(within(c).queryByRole("note")).toBeNull();
  await user.click(within(c).getByRole("button", { name: "Change Files to keep" }));
  const keep = within(c).getByRole("spinbutton", { name: "Files to keep" });
  await user.clear(keep);
  await user.type(keep, "400");
  const bar = screen.getByRole("region", { name: "Save changes" });
  await user.click(within(bar).getByRole("button", { name: "Save" }));
  expect(c).toHaveTextContent("Enter a number from 1 to 365.");
  expect(sent).toBeUndefined();
  await user.clear(keep);
  await user.type(keep, "7");
  await user.click(within(bar).getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(sent).toEqual({ store: "nas", schedule: { at: "02:30", days: [] }, keep: 7 }),
  );
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("keeps the advice for a CephFS store when the Ceph state cannot be read", async () => {
  mock({ ...EMPTY, store: "ours" });
  server.use(http.get(apiUrl("/ceph"), () => new HttpResponse(null, { status: 500 })));
  open();
  expect(await within(await card()).findByRole("note", {}, { timeout: 5000 })).toHaveTextContent(
    "A store outside the cluster (NFS·S3) is recommended.",
  );
});

it("still knows a CephFS of another cluster when a later read of the Ceph state fails", async () => {
  mock({ ...EMPTY, store: "theirs" });
  const { queryClient } = open();
  const c = await card();
  await waitFor(() => expect(queryClient.getQueryData(CEPH_KEY)).toBeDefined());
  server.use(http.get(apiUrl("/ceph"), () => new HttpResponse(null, { status: 500 })));
  await act(async () => {
    await queryClient.refetchQueries({ queryKey: CEPH_KEY, exact: true });
    // 화면은 조회 결과를 다음 차례에 받는다.
    await new Promise((done) => setTimeout(done, 50));
  });
  expect(queryClient.getQueryState(CEPH_KEY)?.status).toBe("error");
  expect(within(c).queryByRole("note")).not.toBeInTheDocument();
});

it("closes the recovery key dialog only after copying and confirming", async () => {
  mock(EMPTY);
  let created = 0;
  server.use(
    http.post(apiUrl("/cluster/state-backup/key"), () => {
      created += 1;
      return HttpResponse.json({ recovery_key: KEY, key_fingerprint: FP });
    }),
  );
  const user = userEvent.setup();
  open();
  const c = await card();
  expect(within(c).getByText("No key")).toBeVisible();
  await user.click(within(c).getByRole("button", { name: "Create key" }));
  const dialog = await screen.findByRole("dialog", { name: "Recovery key of the state backup" });
  expect(created).toBe(1);
  expect(within(dialog).getByLabelText("Recovery key")).toHaveTextContent(KEY);
  const done = within(dialog).getByRole("button", { name: "Done" });
  expect(done).toBeDisabled();
  await user.keyboard("{Escape}");
  expect(within(dialog).getByRole("alert")).toHaveTextContent(
    "Copy the recovery key and confirm that you stored it before closing.",
  );
  await user.click(
    within(dialog).getByRole("checkbox", { name: "I have stored the recovery key" }),
  );
  // 확인만으로는 닫히지 않는다 — 복사도 해야
  expect(done).toBeDisabled();
  await user.click(within(dialog).getByRole("button", { name: "Copy the recovery key" }));
  await waitFor(() => expect(done).toBeEnabled());
  await user.click(done);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  // 닫은 뒤에는 화면 어디에도 복구 키가 없다
  expect(document.body).not.toHaveTextContent(KEY);
});

it("asks before changing the key", async () => {
  mock({ ...EMPTY, key_fingerprint: FP });
  let created = 0;
  server.use(
    http.post(apiUrl("/cluster/state-backup/key"), () => {
      created += 1;
      return HttpResponse.json({ recovery_key: KEY, key_fingerprint: "11:22" });
    }),
  );
  const user = userEvent.setup();
  open();
  const c = await card();
  expect(c).toHaveTextContent(FP);
  await user.click(within(c).getByRole("button", { name: "Change key" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Change the encryption key?" });
  expect(confirm).toHaveTextContent("only with the old recovery key");
  expect(created).toBe(0);
  await user.click(within(confirm).getByRole("button", { name: "Change key" }));
  expect(
    await screen.findByRole("dialog", { name: "Recovery key of the state backup" }),
  ).toBeVisible();
  expect(created).toBe(1);
});

it("lists files with download links, shows the last failure and backs up now", async () => {
  mock(
    {
      store: "nas",
      schedule: { at: "02:30", days: [] },
      keep: 14,
      key_fingerprint: FP,
      status: { last_ok: 1_798_000_000, last_error: "store is full", next_run: 1_798_100_000 },
    },
    [
      {
        name: "20261222T023000Z.osb",
        size: 2048,
        created_at: 1_798_000_000,
        last_log_index: 42,
        orbivisord_version: "0.12.0",
      },
    ],
  );
  let ran = 0;
  server.use(
    http.post(apiUrl("/cluster/state-backup/run"), () => {
      ran += 1;
      return ran === 1
        ? HttpResponse.json({ code: "state_backup_running", message: "x" }, { status: 409 })
        : HttpResponse.json(task("t1", "state-backup", "sb"), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  const { container } = open();
  const c = await card();
  expect(c).toHaveTextContent("Every day 02:30 UTC");
  expect(c).toHaveTextContent("14 files");
  expect(within(c).getByText("store is full")).toBeVisible();
  const files = await within(c).findByRole("table", { name: "Backup files" });
  expect(files).toHaveTextContent("20261222T023000Z.osb");
  expect(files).toHaveTextContent("2 KiB");
  expect(files).toHaveTextContent("0.12.0");
  expect(
    within(files).getByRole("link", { name: "Download 20261222T023000Z.osb" }),
  ).toHaveAttribute("href", "/api/v1/cluster/state-backup/files/20261222T023000Z.osb");
  await user.click(within(c).getByRole("button", { name: "Back up now" }));
  expect(await within(c).findByRole("alert")).toHaveTextContent(
    "A state backup is already running. Wait for it to finish.",
  );
  await user.click(within(c).getByRole("button", { name: "Back up now" }));
  await waitFor(() => expect(ran).toBe(2));
  await waitFor(() => expect(within(c).queryByRole("alert")).toBeNull());
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("shows why when the settings cannot be read", async () => {
  mock(EMPTY);
  server.use(
    http.get(apiUrl("/cluster/state-backup"), () =>
      HttpResponse.json({ code: "forbidden", message: "store is down" }, { status: 403 }),
    ),
  );
  open();
  const c = await card();
  expect(await within(c).findByRole("alert")).toHaveTextContent(
    /Could not read the settings: .*store is down/,
  );
});

it("has the task label, upgrade check and error texts in both languages", () => {
  for (const key of [
    "tasks.op.state-backup",
    "tasks.kind.state-backup",
    "settingsUi.upgrade.check.state_backup",
    "errors.state_backup_no_key",
    "errors.state_backup_no_store",
    "errors.state_backup_running",
  ]) {
    for (const lng of ["ko", "en"]) {
      expect(i18n.exists(key, { lng }), `${lng} ${key}`).toBe(true);
    }
  }
});
