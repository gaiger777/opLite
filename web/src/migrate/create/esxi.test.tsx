// ESXi 데이터스토어 원본 작성기(만들기 개편 CX-10 — 옛 `EsxiImportDialog` 대신): [연결] 창(지문 믿기·다시 연결) → [VM] → [이름] →
// 가져오기 만들기, 그리고 비밀번호는 요청 본문과 이 화면의 메모리에만.
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { MIGRATION_DRAFT, NewMigrationPage } from "@/migrate/NewMigrationPage";
import { choose } from "@/test/composer";
import { esxiImport, FINGERPRINT, NODE, vmImport } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => sessionStorage.clear());

const PASSWORD = "s3cret-Pa55";

const BROWSE = {
  datastores: [
    {
      name: "datastore1",
      vms: [
        {
          vmx: "web01/web01.vmx",
          name: "Web Server 01",
          guest_os: "ubuntu-64",
          vcpus: 2,
          memory_mib: 2048,
          disks: 1,
          locked: true,
          error: null,
        },
        {
          vmx: "broken/broken.vmx",
          name: "",
          guest_os: "",
          vcpus: 0,
          memory_mib: 0,
          disks: 0,
          locked: false,
          error: "ethernet0 has no networkName",
        },
      ],
    },
    {
      name: "datastore2",
      vms: [
        {
          vmx: "db/db.vmx",
          name: "db",
          guest_os: "windows2019srv-64",
          vcpus: 4,
          memory_mib: 8192,
          disks: 2,
          locked: false,
          error: null,
        },
      ],
    },
  ],
};

/**
 * 요청을 모두 기록하는 가짜 서버. 실제 서버처럼 browse는 지문이 없으면 409 `untrusted_certificate`, 비밀번호가
 * 틀리면 400 `esxi_auth`다. `create`는 만들기 응답을 바꾼다.
 */
function mockEsxi(create?: () => Response) {
  const requests: { url: string; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        leader: "n1",
        node: "n1",
        members: [],
      }),
    ),
    http.post(apiUrl("/vm-imports/esxi/browse"), async ({ request }) => {
      const body = (await request.json()) as { fingerprint?: string; password: string };
      requests.push({ url: request.url, body });
      if (!body.fingerprint) {
        return HttpResponse.json(
          {
            code: "untrusted_certificate",
            message: "verify the ESXi certificate fingerprint",
            details: { fingerprint: FINGERPRINT },
          },
          { status: 409 },
        );
      }
      if (body.password !== PASSWORD) {
        return HttpResponse.json(
          { code: "esxi_auth", message: "ESXi rejected the user name or password" },
          { status: 400 },
        );
      }
      return HttpResponse.json(BROWSE);
    }),
    http.post(apiUrl("/vm-imports/esxi"), async ({ request }) => {
      requests.push({ url: request.url, body: await request.json() });
      return create?.() ?? HttpResponse.json(esxiImport("web-server-01", 9), { status: 201 });
    }),
  );
  return requests;
}

type User = ReturnType<typeof userEvent.setup>;

function open() {
  return renderPage(<NewMigrationPage />, {
    path: "/migrations/-new",
    url: "/migrations/-new?source=esxi",
  });
}

async function panel(user: User, title: string) {
  await user.click(
    await screen.findByRole("button", { name: new RegExp(`^${title}:`) }, { timeout: 3000 }),
  );
  return screen.findByRole("dialog", { name: new RegExp(`^${title}`) });
}

async function connect(user: User, dialog: HTMLElement, password = PASSWORD) {
  await user.type(within(dialog).getByLabelText("Host"), "esxi1.lab");
  await user.type(within(dialog).getByLabelText("User"), "root");
  await user.type(within(dialog).getByLabelText("Password"), password);
  await user.click(within(dialog).getByRole("button", { name: "Connect" }));
}

/** 연결 → 지문 믿기 → VM 창 */
async function connectAndTrust(user: User) {
  const dialog = await panel(user, "Connection");
  await connect(user, dialog);
  await user.click(await within(dialog).findByRole("button", { name: "Trust and connect" }));
  await screen.findByRole("button", { name: /^Connection: root@esxi1\.lab/ });
  return panel(user, "VM");
}

it("connects, confirms the fingerprint, picks a VM and creates the import", async () => {
  const user = userEvent.setup();
  mockLists({ "vm-import": [vmImport("db", 1)], node: [NODE] });
  const requests = mockEsxi();
  const { router } = open();
  const dialog = await panel(user, "Connection");
  expect(await within(dialog).findByText(/connected to \(node-a\)/)).toBeInTheDocument();
  // 기본값이 채워져 있고, 브라우저가 저장된 비밀번호를 채우지 않는다
  expect(within(dialog).getByLabelText("Port")).toHaveValue("443");
  expect(within(dialog).getByLabelText("Datacenter")).toHaveValue("ha-datacenter");
  expect(within(dialog).getByLabelText("Password")).toHaveAttribute("autocomplete", "new-password");
  // 빈 칸은 보내지 않는다
  await user.click(within(dialog).getByRole("button", { name: "Connect" }));
  expect(within(dialog).getByText("Enter the ESXi or vCenter host.")).toBeVisible();
  expect(within(dialog).getByText("Enter the user name.")).toBeVisible();
  expect(requests).toEqual([]);

  // 지문 없이 연결하면 서버가 알려 준 지문을 보이고 믿을지 묻는다
  await connect(user, dialog);
  expect(await within(dialog).findByText(FINGERPRINT)).toBeInTheDocument();
  expect(JSON.stringify(requests[0]!.body)).toBe(
    `{"host":"esxi1.lab","port":443,"user":"root","password":"${PASSWORD}","datacenter":"ha-datacenter"}`,
  );
  await user.click(within(dialog).getByRole("button", { name: "Trust and connect" }));
  await screen.findByRole("button", { name: /^Connection: root@esxi1\.lab · 3 VMs/ });
  expect(JSON.stringify(requests[1]!.body)).toBe(
    `{"host":"esxi1.lab","port":443,"user":"root","password":"${PASSWORD}","datacenter":"ha-datacenter","fingerprint":"${FINGERPRINT}"}`,
  );

  // VM 창: 데이터스토어로 묶고, 잠금 경고, 읽지 못한 VM은 고를 수 없다
  const vms = await panel(user, "VM");
  expect(within(vms).getByRole("group", { name: "datastore1" })).toBeInTheDocument();
  const web = within(vms).getByRole("option", { name: /^Web Server 01/ });
  expect(web).toHaveTextContent(/looks powered on/i);
  const broken = within(vms).getByRole("option", { name: /^broken\/broken\.vmx/ });
  expect(broken).toHaveAttribute("aria-disabled", "true");
  expect(broken).toHaveTextContent("ethernet0 has no networkName");
  await user.click(web);
  // 이름은 VM 이름에서 이름 규칙으로
  expect(screen.getByRole("button", { name: /^Name: web-server-01/ })).toBeVisible();
  const name = await panel(user, "Name");
  await user.clear(within(name).getByLabelText("Name"));
  await user.type(within(name).getByLabelText("Name"), "esxi");
  expect(within(name).getByText("The names ova and esxi are reserved.")).toBeVisible();
  await user.clear(within(name).getByLabelText("Name"));
  await user.type(within(name).getByLabelText("Name"), "web-server-01");
  await user.click(within(name).getByRole("button", { name: "Apply" }));
  await user.click(screen.getByRole("button", { name: "Create import" }));

  // 같은 자리에서 대상 맞추기로 잇는다
  await vi.waitFor(() =>
    expect(router.state.location.search).toBe("?source=esxi&import=web-server-01"),
  );
  expect(requests).toHaveLength(3);
  expect(new URL(requests[2]!.url).pathname).toBe("/api/v1/vm-imports/esxi");
  expect(JSON.stringify(requests[2]!.body)).toBe(
    `{"name":"web-server-01","connection":{"host":"esxi1.lab","port":443,"user":"root","password":"${PASSWORD}","datacenter":"ha-datacenter","fingerprint":"${FINGERPRINT}"},"datastore":"datastore1","vmx":"web01/web01.vmx"}`,
  );
  // 비밀번호는 요청 본문에만 있다(주소·브라우저 저장소에 남기지 않는다)
  for (const r of requests) {
    expect(r.url).not.toContain(PASSWORD);
  }
  expect(sessionStorage.getItem(MIGRATION_DRAFT)).toContain("esxi1.lab");
  for (const storage of [localStorage, sessionStorage]) {
    expect(JSON.stringify({ ...storage })).not.toContain(PASSWORD);
  }
});

it("keeps an edited name when the same VM is chosen again", async () => {
  const user = userEvent.setup();
  mockLists({ "vm-import": [], node: [NODE] });
  mockEsxi();
  open();
  await choose(user, await connectAndTrust(user), "db");
  const name = await panel(user, "Name");
  expect(within(name).getByLabelText("Name")).toHaveValue("db");
  await user.type(within(name).getByLabelText("Name"), "-prod");
  await user.click(within(name).getByRole("button", { name: "Apply" }));
  // 같은 VM이든 다른 VM이든 고친 이름은 남는다
  await choose(user, await panel(user, "VM"), "Web Server 01");
  expect(screen.getByRole("button", { name: /^Name: db-prod/ })).toBeVisible();
});

it("suggests the name again for another VM while the name is the suggestion", async () => {
  const user = userEvent.setup();
  mockLists({ "vm-import": [], node: [NODE] });
  mockEsxi();
  open();
  await choose(user, await connectAndTrust(user), "db");
  expect(screen.getByRole("button", { name: /^Name: db/ })).toBeVisible();
  await choose(user, await panel(user, "VM"), "Web Server 01");
  expect(screen.getByRole("button", { name: /^Name: web-server-01/ })).toBeVisible();
});

it("asks for the fingerprint again when the user edits the connection before trusting it", async () => {
  const user = userEvent.setup();
  mockLists({ "vm-import": [], node: [NODE] });
  const requests = mockEsxi();
  open();
  const dialog = await panel(user, "Connection");
  await connect(user, dialog);
  expect(await within(dialog).findByText(FINGERPRINT)).toBeInTheDocument();
  // 칸을 고치면 지문 확인을 거두고, 믿지 않았으므로 다시 연결하면 다시 묻는다
  await user.type(within(dialog).getByLabelText("Port"), "{Backspace}3");
  expect(within(dialog).queryByText(FINGERPRINT)).not.toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Connect" }));
  expect(await within(dialog).findByText(FINGERPRINT)).toBeInTheDocument();
  expect(requests.map((r) => (r.body as { fingerprint?: string }).fingerprint)).toEqual([
    undefined,
    undefined,
  ]);
});

it("stays on the connection on an auth error and reuses the trusted fingerprint", async () => {
  const user = userEvent.setup();
  mockLists({ "vm-import": [], node: [NODE] });
  const requests = mockEsxi();
  open();
  const dialog = await panel(user, "Connection");
  // 처음엔 지문이 없어 untrusted → 믿으면 비밀번호가 틀려 esxi_auth → 창에 이유를 보인다
  await connect(user, dialog, "wrong");
  await user.click(await within(dialog).findByRole("button", { name: "Trust and connect" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "ESXi rejected the user name or password. Check them and try again.",
  );
  const password = within(dialog).getByLabelText("Password");
  // 비밀번호를 고쳐 다시 연결하면 믿은 지문을 함께 보낸다(다시 묻지 않는다)
  await user.clear(password);
  await user.type(password, PASSWORD);
  await user.click(within(dialog).getByRole("button", { name: "Connect" }));
  expect(await screen.findByRole("button", { name: /^Connection: root@esxi1\.lab/ })).toBeVisible();
  expect(requests.map((r) => (r.body as { fingerprint?: string }).fingerprint)).toEqual([
    undefined,
    FINGERPRINT,
    FINGERPRINT,
  ]);

  // 호스트를 바꾸면 믿은 지문을 버린다
  const again = await panel(user, "Connection");
  const host = within(again).getByLabelText("Host");
  await user.clear(host);
  await user.type(host, "esxi2.lab");
  await user.click(within(again).getByRole("button", { name: "Connect" }));
  expect(await within(again).findByText(FINGERPRINT)).toBeInTheDocument();
  expect(JSON.stringify(requests[3]!.body)).toBe(
    `{"host":"esxi2.lab","port":443,"user":"root","password":"${PASSWORD}","datacenter":"ha-datacenter"}`,
  );
});

it("says why the import was refused when the name is taken or the certificate changed", async () => {
  const user = userEvent.setup();
  mockLists({ "vm-import": [], node: [NODE] });
  let answer = 0;
  mockEsxi(() =>
    answer++ === 0
      ? HttpResponse.json(
          { code: "name_taken", message: 'vm-import "db" already exists' },
          { status: 409 },
        )
      : HttpResponse.json(
          {
            code: "fingerprint_mismatch",
            message: "certificate fingerprint mismatch",
            details: { fingerprint: "AA:BB" },
          },
          { status: 409 },
        ),
  );
  open();
  await choose(user, await connectAndTrust(user), "db");
  await user.click(screen.getByRole("button", { name: "Create import" }));
  expect((await screen.findAllByText("An import with this name already exists."))[0]).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Create import" }));
  expect(
    (
      await screen.findAllByText(
        /^The ESXi certificate changed since you trusted it\. Connect again and check the new fingerprint\./,
      )
    )[0],
  ).toBeVisible();
});

it("says why the connection failed", async () => {
  const user = userEvent.setup();
  mockLists({ "vm-import": [], node: [NODE] });
  const failures = [
    {
      status: 400,
      code: "esxi_auth",
      message: "ESXi rejected the user name or password",
      text: "ESXi rejected the user name or password. Check them and try again.",
    },
    {
      status: 502,
      code: "esxi_unreachable",
      message: "cannot connect to esxi1.lab:443: connection refused",
      text: "Cannot reach the ESXi host (cannot connect to esxi1.lab:443: connection refused).",
    },
    {
      status: 409,
      code: "fingerprint_mismatch",
      message: "certificate fingerprint mismatch",
      text: "The ESXi certificate changed since you trusted it. Connect again and check the new fingerprint.",
    },
  ];
  let next = 0;
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        leader: "n1",
        node: "n1",
        members: [],
      }),
    ),
    http.post(apiUrl("/vm-imports/esxi/browse"), () => {
      const f = failures[next++]!;
      return HttpResponse.json(
        { code: f.code, message: f.message, details: { fingerprint: FINGERPRINT } },
        { status: f.status },
      );
    }),
  );
  open();
  const dialog = await panel(user, "Connection");
  await connect(user, dialog);
  for (const f of failures) {
    if (f !== failures[0]) {
      await user.click(within(dialog).getByRole("button", { name: "Connect" }));
    }
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(f.text);
    // 연결 칸은 그대로 남아 고쳐서 다시 연결할 수 있다
    expect(within(dialog).getByLabelText("Password")).toHaveValue(PASSWORD);
  }
});
