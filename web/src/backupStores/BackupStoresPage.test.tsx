import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Node } from "@/api/types";
import { BackupStoresPage } from "@/backupStores/BackupStoresPage";
import type { BackupStore } from "@/backupStores/stores";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { backupStore, NODE, pool, task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const FP = "ab:cd:ef:01:23:45:67:89:ab:cd:ef:01:23:45:67:89";
const KEY = "OPK1-ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567-ABCD-EFGH-IJKL-MNOP-QRST-UVW";

const LOCAL = backupStore("local", 1, {
  status: {
    phase: "ready",
    usage: {
      snapshots: 12,
      chunks: 900,
      stored_bytes: 4 * 1024 ** 3,
      logical_bytes: 13 * 1024 ** 3,
      measured_at: 1_793_761_200,
    },
    last_gc: {
      started_at: 1_793_761_200,
      finished_at: 1_793_761_260,
      removed_chunks: 3,
      removed_bytes: 12 * 1024 ** 2,
      kept_young: 0,
    },
    last_verify: { started_at: 1, finished_at: 1_793_761_200, snapshots: 12, chunks: 900, bad: 0 },
    next_gc: 1_793_840_400,
  },
});
const DR = backupStore("s3-dr", 2, {
  spec: {
    backend: {
      s3: {
        endpoint: "https://s3.example.com",
        region: "us-east-1",
        bucket: "bk",
        prefix: "orbi",
        access_key_id: "AK",
      },
    },
    encryption: { fingerprint: FP },
    read_only: true,
  },
  status: {
    phase: "failed",
    error: "store.json is unreadable",
    owner: { cluster: "prod", ca_fingerprint: "sha256:00" },
    gc: { task: "t9", started_at: 1, marker_at: 1, phase: "sweep" },
    last_verify: { started_at: 1, finished_at: 1_793_761_200, snapshots: 2, chunks: 10, bad: 2 },
  },
});

function stores(items: BackupStore[]) {
  server.use(http.get(apiUrl("/backup-stores"), () => HttpResponse.json({ revision: 1, items })));
}

it("shows the empty state", async () => {
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  const { container } = renderPage(<BackupStoresPage />);
  expect(await screen.findByText("No backup stores")).toBeVisible();
  expect(screen.getByRole("button", { name: "Create a backup store" })).toBeEnabled();
  expect(screen.getByRole("button", { name: "Learn more" })).toBeVisible();
  await expectNoAxeViolations(container);
});

it("lists stores with backend, encryption, usage, GC and verify state", async () => {
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  stores([LOCAL, DR]);
  const { container } = renderPage(<BackupStoresPage />);
  const table = await screen.findByRole("table", { name: "Backup stores" });
  const local = (await within(table).findByRole("button", { name: "Open local" })).closest("tr")!;
  expect(local).toHaveTextContent("Backup pool");
  expect(local).toHaveTextContent("Not encrypted");
  expect(local).toHaveTextContent("12");
  expect(local).toHaveTextContent("4 GiB");
  expect(local).toHaveTextContent("3.3×");
  expect(local).toHaveTextContent("Removed 3 pieces (12 MiB)");
  expect(local).toHaveTextContent("Verified");
  expect(local).toHaveTextContent("Ready");
  const dr = within(table).getByRole("button", { name: "Open s3-dr" }).closest("tr")!;
  expect(dr).toHaveTextContent("Read-only");
  expect(dr).toHaveTextContent("https://s3.example.com/bk/orbi");
  expect(dr).toHaveTextContent("Encrypted");
  expect(dr).toHaveTextContent("ab:cd:ef:01…");
  expect(dr).toHaveTextContent("Cleanup: removing unused pieces");
  expect(dr).toHaveTextContent("2 bad pieces");
  expect(dr).toHaveTextContent("Failed");
  expect(dr).toHaveTextContent("store.json is unreadable");
  await expectNoAxeViolations(container);
});

it("opens a store's drawer from its address and from the old ?open= links", async () => {
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  stores([LOCAL, DR]);
  const { unmount } = renderPage(<BackupStoresPage />, { url: "/?store=s3-dr" });
  expect(await screen.findByRole("dialog", { name: "Backup store s3-dr" })).toBeVisible();
  unmount();
  // 작업·경보의 옛 링크(id)는 이름 주소로 바뀐다
  renderPage(<BackupStoresPage />, { url: `/?open=${DR.id}` });
  expect(await screen.findByRole("dialog", { name: "Backup store s3-dr" })).toBeVisible();
});

it("says so and closes the address of a store that does not exist", async () => {
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  stores([LOCAL]);
  renderPage(<BackupStoresPage />, { url: "/?store=gone" });
  expect(
    await screen.findByText(
      "Backup store gone does not exist. It was deleted or the address is wrong.",
    ),
  ).toBeInTheDocument();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("creates an encrypted store and does not close until the recovery key is stored", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-stores"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(
        {
          store: backupStore("st", 3, {
            spec: { encryption: { fingerprint: FP } },
            status: { phase: "initializing" },
          }),
          recovery_key: KEY,
          task: task("t1", "backup-store-init", "st"),
        },
        { status: 201 },
      );
    }),
  );
  const { container } = renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Create a backup store" }));
  const wizard = await screen.findByRole("dialog", { name: "Create a backup store" });
  // 만들기 개편 CX-3: 작성기 서랍 — 백엔드 → 위치, 이름·새로/붙이기, 암호화, 정리·검증 패널
  for (const name of ["Backend", "Location", "Name", "Encryption", "Cleanup", "Verification"]) {
    expect(within(wizard).getByRole("group", { name })).toBeVisible();
  }
  // 첫 값: 하나뿐인 백업 풀, 겹치지 않는 이름, GC 매일 05:00, 검증 일요일 06:00
  expect(screen.getByRole("button", { name: /^Location/ })).toHaveAccessibleName("Location: bk");
  expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: store");
  expect(screen.getByRole("button", { name: /^Cleanup/ })).toHaveAccessibleName(
    "Cleanup: Every day 05:00",
  );
  expect(screen.getByRole("button", { name: /^Verification/ })).toHaveAccessibleName(
    "Verification: Sun 06:00",
  );
  await expectNoAxeViolations(container, { disable: ["region"] });
  // 이름이 틀리면 넣지 않는다.
  let dialog = await openPanel(user, "Name");
  await fillIn(user, "Name", "St", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  expect(within(dialog).getByText(/^Use 1–63 lowercase letters/)).toBeVisible();
  await fillIn(user, "Name", "st", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  // 새 키
  dialog = await openPanel(user, "Encryption");
  await user.click(within(dialog).getByRole("radio", { name: /Encrypt with a new key/ }));
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await create(user);
  // 복구 키
  const keySheet = await screen.findByRole("dialog", { name: "Create a backup store" });
  expect(await within(keySheet).findByLabelText("Recovery key")).toHaveTextContent(KEY);
  expect(within(keySheet).getByText(`Key fingerprint: ${FP}`)).toBeVisible();
  expect(
    within(keySheet).getByRole("img", { name: "Recovery key of st as a QR code" }),
  ).toBeVisible();
  // 리뷰 1(M11): 키 글은 이름 붙은 묶음이다(`<p aria-label>`은 axe `aria-prohibited-attr`).
  expect(within(keySheet).getByRole("group", { name: "Recovery key" })).toHaveTextContent(KEY);
  await expectNoAxeViolations(container, { disable: ["region"] });
  expect(body).toEqual({
    name: "st",
    spec: {
      backend: { pool: "bk" },
      gc: { at: "05:00", days: [] },
      verify: { schedule: { at: "06:00", days: ["sun"] }, reverify_days: 30, mode: "full" },
    },
    encryption: { generate: true },
  });
  const done = within(keySheet).getByRole("button", { name: "Done" });
  expect(done).toBeDisabled();
  // 확인 없이는 닫히지 않는다(Esc).
  await user.keyboard("{Escape}");
  expect(screen.getByRole("dialog", { name: "Create a backup store" })).toBeVisible();
  expect(within(keySheet).getByRole("alert")).toHaveTextContent(
    "Confirm that you have stored the recovery key before closing.",
  );
  await user.click(within(keySheet).getByLabelText("I have stored the recovery key"));
  await user.click(done);
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Create a backup store" })).not.toBeInTheDocument(),
  );
}, 20_000);

it("asks for the S3 endpoint, bucket and credentials and imports a recovery key", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-stores"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(
        { store: backupStore("dr", 4), task: task("t2", "backup-store-init", "dr") },
        { status: 201 },
      );
    }),
  );
  renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Create a backup store" }));
  await screen.findByRole("dialog", { name: "Create a backup store" });
  let dialog = await openPanel(user, "Name");
  await fillIn(user, "Name", "dr", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await choose(user, await openPanel(user, "Backend"), "S3-compatible");
  dialog = await openPanel(user, "Location");
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  expect(
    within(dialog).getByText("Enter an https:// URL with only a host and an optional port."),
  ).toBeVisible();
  expect(within(dialog).getByText(/^Enter a bucket of 3-63/)).toBeVisible();
  await fillIn(user, "Endpoint", "https://s3.example.com", dialog);
  await fillIn(user, "Bucket", "backups", dialog);
  // 리뷰 1(M7): 암호 관리자가 로그인 암호를 S3 자격 증명 칸에 채우지 않게
  expect(within(dialog).getByLabelText("Access key ID")).toHaveAttribute("data-lpignore", "true");
  expect(within(dialog).getByLabelText("Secret access key")).toHaveAttribute(
    "autocomplete",
    "new-password",
  );
  await fillIn(user, "Access key ID", "AK", dialog);
  await fillIn(user, "Secret access key", "SK", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  dialog = await openPanel(user, "New or existing");
  await user.click(within(dialog).getByLabelText("Attach read-only"));
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  // 읽기 전용이면 새 키를 고를 수 없다.
  dialog = await openPanel(user, "Encryption");
  expect(within(dialog).queryByRole("radio", { name: /Encrypt with a new key/ })).toBeNull();
  await user.click(within(dialog).getByRole("radio", { name: /Use a recovery key/ }));
  await fillIn(user, "Recovery key", "nope", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  expect(within(dialog).getByText("Enter a recovery key that starts with OPK1-.")).toBeVisible();
  await fillIn(user, "Recovery key", KEY, dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  dialog = await openPanel(user, "Verification");
  await user.click(within(dialog).getByLabelText("Verify on a schedule"));
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  // 요청 보기는 비밀을 가린다
  await user.click(screen.getByRole("button", { name: "View the request" }));
  const code = await screen.findByRole("dialog", { name: "View the request" });
  expect(code).toHaveTextContent('"secret_access_key": "***"');
  expect(code).not.toHaveTextContent(KEY);
  await user.keyboard("{Escape}");
  await create(user);
  // 새 키가 아니면 복구 키 화면 없이 닫는다.
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Create a backup store" })).not.toBeInTheDocument(),
  );
  expect(body).toEqual({
    name: "dr",
    spec: {
      backend: {
        s3: {
          endpoint: "https://s3.example.com",
          region: "us-east-1",
          bucket: "backups",
          access_key_id: "AK",
          secret_access_key: "SK",
        },
      },
      read_only: true,
      gc: { at: "05:00", days: [] },
    },
    encryption: { recovery_key: KEY },
  });
}, 20_000);

it("creates like an S3 store without its secret and in its own prefix", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  stores([LOCAL, DR]);
  let body: unknown;
  server.use(
    http.post(apiUrl("/backup-stores"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(
        { store: backupStore("s3-dr-2", 4), task: task("t2", "backup-store-init", "s3-dr-2") },
        { status: 201 },
      );
    }),
  );
  renderPage(<BackupStoresPage />);
  await user.click((await rowMenuItem("s3-dr", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Create a backup store" });
  expect(screen.getByRole("button", { name: /^Name/ })).toHaveAccessibleName("Name: s3-dr-2");
  // 원본의 버킷 이름(`bk`)은 지금 규칙에 짧다 — 만들기가 그 칸으로, 비밀 키는 비었다
  await create(user);
  const dialog = await screen.findByRole("dialog", { name: "Location" });
  await waitFor(() => expect(within(dialog).getByLabelText("Bucket")).toHaveFocus());
  expect(within(dialog).getByLabelText("Endpoint")).toHaveValue("https://s3.example.com");
  expect(within(dialog).getByLabelText("Secret access key")).toHaveValue("");
  await fillIn(user, "Bucket", "bk-dr", dialog);
  await fillIn(user, "Secret access key", "SK2", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  // 암호화된 원본이면 새 키
  expect(screen.getByRole("button", { name: /^Encryption/ })).toHaveAccessibleName(
    "Encryption: Encrypt with a new key",
  );
  const enc = await openPanel(user, "Encryption");
  await user.click(within(enc).getByRole("radio", { name: /No encryption/ }));
  await user.click(within(enc).getByRole("button", { name: "Apply" }));
  await create(user);
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "s3-dr-2",
      spec: {
        backend: {
          s3: {
            endpoint: "https://s3.example.com",
            region: "us-east-1",
            bucket: "bk-dr",
            prefix: "s3-dr-2/",
            access_key_id: "AK",
            secret_access_key: "SK2",
          },
        },
        gc: { at: "05:00", days: [] },
        verify: { schedule: { at: "06:00", days: ["sun"] }, reverify_days: 30, mode: "full" },
      },
    }),
  );
}, 20_000);

it("opens the drawer with schedules, node reachability and the key card", async () => {
  const user = userEvent.setup();
  const node: Node = {
    ...NODE,
    status: {
      ...NODE.status,
      backup_stores: [{ store: DR.id, ok: false, error: "connection refused", checked_at: 1 }],
    },
  };
  mockLists({ node: [node], "storage-pool": [pool("bk", { backups: true })] });
  stores([LOCAL, DR]);
  let exported = false;
  server.use(
    http.post(apiUrl(`/backup-stores/${DR.id}/key/export`), () => {
      exported = true;
      return HttpResponse.json({ recovery_key: KEY });
    }),
  );
  const { container } = renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Open s3-dr" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup store s3-dr" });
  expect(sheet).toHaveTextContent("Owner clusterprod");
  expect(sheet).toHaveTextContent("Sun 06:00 UTC");
  expect(sheet).toHaveTextContent(
    "Verify again after 30 days, Full (read all of the backup's pieces)",
  );
  const reach = within(sheet).getByRole("table", { name: "Reachable from nodes" });
  expect(reach).toHaveTextContent("node-a");
  expect(reach).toHaveTextContent("Unreachable");
  expect(reach).toHaveTextContent("connection refused");
  // 읽기 전용: GC는 없고 스캔·넘겨받기가 있다. escrow는 쓰지 않는다.
  expect(within(sheet).queryByRole("button", { name: "Clean up now" })).toBeNull();
  expect(within(sheet).getByRole("button", { name: "Take over" })).toBeVisible();
  expect(within(sheet).queryByRole("button", { name: "Escrow in the store" })).toBeNull();
  expect(within(sheet).getByText(FP)).toBeVisible();
  // 복구 키 다시 보기는 확인 뒤에(감사에 남음)
  await user.click(within(sheet).getByRole("button", { name: "Show the recovery key" }));
  const confirm = await screen.findByRole("alertdialog");
  expect(confirm).toHaveTextContent("recorded in the audit log");
  expect(exported).toBe(false);
  await user.click(within(confirm).getByRole("button", { name: "Show" }));
  const shown = await screen.findByRole("dialog", { name: "Recovery key of s3-dr" });
  expect(within(shown).getByLabelText("Recovery key")).toHaveTextContent(KEY);
  expect(exported).toBe(true);
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("runs GC and verification now and takes over a read-only store", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  const dr = { ...DR, status: { ...DR.status, phase: "ready" as const, gc: undefined } };
  stores([LOCAL, dr]);
  const calls: string[] = [];
  let takeOver: unknown;
  server.use(
    http.post(apiUrl(`/backup-stores/${LOCAL.id}/actions/gc`), () => {
      calls.push("gc");
      return HttpResponse.json(task("t3", "backup-store-gc", LOCAL.id), { status: 202 });
    }),
    http.post(apiUrl(`/backup-stores/${LOCAL.id}/actions/verify`), () => {
      calls.push("verify");
      return HttpResponse.json(task("t4", "backup-store-verify", LOCAL.id), { status: 202 });
    }),
    http.post(apiUrl(`/backup-stores/${dr.id}/actions/take-over`), async ({ request }) => {
      takeOver = await request.json();
      return HttpResponse.json(dr);
    }),
  );
  renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Open local" }));
  let sheet = await screen.findByRole("dialog", { name: "Backup store local" });
  expect(within(sheet).getByText("This store is not encrypted.")).toBeVisible();
  await user.click(within(sheet).getByRole("button", { name: "Clean up now" }));
  await user.click(within(sheet).getByRole("button", { name: "Verify now" }));
  await waitFor(() => expect(calls).toEqual(["gc", "verify"]));
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

  await user.click(screen.getByRole("button", { name: "Open s3-dr" }));
  sheet = await screen.findByRole("dialog", { name: "Backup store s3-dr" });
  await user.click(within(sheet).getByRole("button", { name: "Take over" }));
  const confirm = await screen.findByRole("alertdialog");
  expect(confirm).toHaveTextContent("Cluster prod must not use it any more");
  await user.click(within(confirm).getByLabelText(/Take over even if/));
  await user.type(within(confirm).getByLabelText("Type s3-dr to confirm"), "s3-dr");
  await user.click(within(confirm).getByRole("button", { name: "Take over" }));
  await waitFor(() => expect(takeOver).toEqual({ force: true }));
});

it("hides store changes and the key actions from operators", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  stores([LOCAL, DR]);
  renderPage(<BackupStoresPage />, { as: { ...ADMIN, role: "operator" } });
  await user.click(await screen.findByRole("button", { name: "Open s3-dr" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup store s3-dr" });
  expect(within(sheet).queryByRole("button", { name: "Verify now" })).toBeNull();
  expect(within(sheet).queryByRole("button", { name: "Show the recovery key" })).toBeNull();
  expect(sheet).toHaveTextContent("Only cluster administrators can show the recovery key");
  expect(screen.queryByRole("button", { name: "Create a backup store" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Delete local" })).toBeNull();
});

// 리뷰 1(M3): 백업 풀이 없으면 만들기가 막힌 까닭을 보인다.
it("makes a backup pool from the location picker when no pool stores backups", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("vmdisks")] });
  let made: unknown;
  server.use(
    http.post(apiUrl("/storage-pools"), async ({ request }) => {
      made = await request.json();
      return HttpResponse.json(pool("backups", { backups: true }), { status: 201 });
    }),
  );
  renderPage(<BackupStoresPage />, { as: ADMIN });
  await user.click(await screen.findByRole("button", { name: "Create a backup store" }));
  await screen.findByRole("dialog", { name: "Create a backup store" });
  await create(user);
  // 고를 풀이 없다 — 위치 창이 열려 까닭과 백업 풀 빠른 카드를 보인다
  const dialog = await screen.findByRole("dialog", { name: "Location" });
  expect(within(dialog).getByRole("alert")).toHaveTextContent(/^No storage pool stores backups/);
  const card = within(dialog).getByRole("form", { name: "Create a backup pool" });
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await vi.waitFor(() =>
    expect(made).toEqual({
      name: "backups",
      spec: {
        backend: { kind: "dir", path: "/var/lib/orbivisor/backups" },
        nodes: [],
        backups: true,
      },
    }),
  );
  expect(screen.getByRole("button", { name: /^Location/ })).toHaveAccessibleName(
    "Location: backups",
  );
});

// 리뷰 1(M2): 넘겨받기는 `cluster.admin`만으로 보이고, escrow·넘겨받기는 준비된 저장소에서만 된다.
it("offers take-over to cluster admins without storage.config and only for a ready store", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "cluster.admin"],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  const starting = backupStore("starting", 7, {
    spec: { encryption: { fingerprint: FP } },
    status: { phase: "initializing" },
  });
  stores([DR, starting]);
  renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Open s3-dr" }));
  let sheet = await screen.findByRole("dialog", { name: "Backup store s3-dr" });
  await waitFor(() =>
    expect(within(sheet).queryByRole("button", { name: "Verify now" })).toBeNull(),
  );
  // DR은 실패한 저장소다(서버 409 `store_not_ready`).
  expect(within(sheet).getByRole("button", { name: "Take over" })).toBeDisabled();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  await user.click(screen.getByRole("button", { name: "Open starting" }));
  sheet = await screen.findByRole("dialog", { name: "Backup store starting" });
  expect(within(sheet).getByRole("button", { name: "Escrow in the store" })).toBeDisabled();
  expect(within(sheet).getByRole("button", { name: "Show the recovery key" })).toBeEnabled();
});

// 85-6 리뷰 1: 바뀐 만들기 서랍을 Esc로 닫으면 버릴지 묻고, 만들기는 첫 틀린 입력 칸으로 간다
it("asks before discarding a changed store form and focuses the first invalid field", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Create a backup store" }));
  await screen.findByRole("dialog", { name: "Create a backup store" });
  await choose(user, await openPanel(user, "Backend"), "S3-compatible");
  await create(user);
  const dialog = await screen.findByRole("dialog", { name: "Location" });
  await waitFor(() => expect(within(dialog).getByLabelText("Endpoint")).toHaveFocus());
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Location" })).toBeNull());
  await user.keyboard("{Escape}");
  const ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
  await user.click(within(ask).getByRole("button", { name: "Discard" }));
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Create a backup store" })).not.toBeInTheDocument(),
  );
  // 고치지 않았으면 묻지 않는다
  await user.click(screen.getByRole("button", { name: "Create a backup store" }));
  await screen.findByRole("dialog", { name: "Create a backup store" });
  await user.keyboard("{Escape}");
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Create a backup store" })).not.toBeInTheDocument(),
  );
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
});
