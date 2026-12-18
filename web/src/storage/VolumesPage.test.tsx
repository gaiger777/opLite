import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { List } from "@/api/live";
import type { Volume } from "@/api/types";
import { volumeNameError } from "@/storage/volumes";
import { VolumesPage } from "@/storage/VolumesPage";
import { resetUploads } from "@/storage/upload";
import { resetTasks } from "@/tasks/tasks";
import { FakeXhr } from "@/test/fakeXhr";
import { installVm, isoVolume, NODE, pool, poolState, task, vm, volume } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  resetTasks();
  resetUploads();
  vi.unstubAllGlobals();
});

it("checks new volume names like the server", () => {
  expect(volumeNameError("data", [])).toBeUndefined();
  expect(volumeNameError("Data", [])).toBe("forms.name");
  expect(volumeNameError("import", [])).toBe("volumes.errors.reserved");
  expect(volumeNameError("download", [])).toBe("volumes.errors.reserved");
  expect(volumeNameError("data", ["data"])).toBe("volumes.errors.exists");
});

it("lists volumes with their size, state and VM", async () => {
  const web = vm("web", "stopped", {
    spec: { ...vm("web", "stopped").spec, disks: [{ volume: "root", bus: "virtio-blk" }] },
  });
  const importing = {
    ...volume("img", "local", { phase: "pending", allocated_bytes: null }),
    spec: { pool: "local", size_bytes: 0, format: "qcow2" as const },
  };
  mockLists({ volume: [volume("root", "local"), importing], vm: [web], node: [NODE] });
  renderPage(<VolumesPage />);
  const table = await screen.findByRole("table", { name: "Disks (volumes)" });
  const root = (await within(table).findByText("root")).closest("tr")!;
  expect(root).toHaveTextContent("16 GiB");
  expect(root).toHaveTextContent("1 GiB");
  expect(root).toHaveTextContent("Ready");
  expect(within(root).getByRole("link", { name: "web" })).toHaveAttribute("href", "/vms/web");
  expect(await rowMenuItem("root", "Delete")).toHaveAccessibleDescription(
    "Remove it from the VM first.",
  );
  await userEvent.keyboard("{Escape}");
  const img = within(table).getByText("img").closest("tr")!;
  expect(img).toHaveTextContent("Creating");
  const sizeColumn = within(table)
    .getAllByRole("columnheader")
    .findIndex((h) => h.textContent === "Size");
  expect(within(img).getAllByRole("cell")[sizeColumn]).toHaveTextContent("—");
  expect(await rowMenuItem("img", "Delete")).toHaveAttribute("aria-disabled", "true");
  await userEvent.keyboard("{Escape}");
  expect(within(img).getByRole("button", { name: "Resize img" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(within(img).getByRole("button", { name: "Resize img" })).toHaveAccessibleDescription(
    "Available once ready.",
  );
  expect(within(root).getByRole("button", { name: "Resize root" })).not.toHaveAttribute(
    "aria-disabled",
  );
});

it("creates an empty volume and follows its task", async () => {
  // 어느 노드에서도 쓸 수 없는 풀(상태를 알린 노드가 없는 NFS 풀)은 고를 수 없다.
  const nas = pool("nas", { backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm" } });
  mockLists({
    "storage-pool": [pool("local"), nas],
    volume: [volume("root", "local")],
    node: [NODE],
  });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-create", "v9"), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<VolumesPage />);
  await user.click(await screen.findByRole("button", { name: "Create an empty volume" }));
  // 목록 위 제자리 카드: 이름 `data-N`에 초점, 풀은 쓸 수 있는 하나(자동), 형식은 풀의 기본
  const card = await screen.findByRole("form", { name: "Create an empty volume" });
  const name = within(card).getByLabelText("Name");
  await waitFor(() => expect(name).toHaveFocus());
  expect(name).toHaveValue("data-1");
  expect(
    within(card).getByRole("button", {
      name: "Storage pool: local (auto: The only one you can use)",
    }),
  ).toBeInTheDocument();
  await expectNoAxeViolations(container);
  await user.clear(name);
  await user.type(name, "root");
  await user.keyboard("{Enter}");
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "A volume with this name already exists.",
  );
  await user.click(within(card).getByRole("button", { name: /^Storage pool/ }));
  const pools = within(within(card).getByLabelText("Storage pool")).getAllByRole("option");
  expect(pools.map((o) => o.textContent)).toEqual(["local"]);

  await user.clear(name);
  await user.type(name, "data");
  await user.clear(within(card).getByLabelText("Size (GiB)"));
  await user.type(within(card).getByLabelText("Size (GiB)"), "0.5");
  await user.click(within(card).getByRole("button", { name: /^Format/ }));
  await user.selectOptions(within(card).getByLabelText("Format"), "raw");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Create volume data")).toBeInTheDocument();
  expect(body).toEqual({
    name: "data",
    spec: { pool: "local", size_bytes: 512 * 1024 ** 2, format: "raw" },
  });
  // 하나 더: 다음 이름으로 비워진다
  await waitFor(() => expect(within(card).getByLabelText("Name")).toHaveValue("data-1"));
  expect(screen.getByRole("status")).toHaveTextContent("Creating volume data.");
});

it("copies an existing volume from the source chip into the same pool", async () => {
  // 계획 97 B: 원본을 고르면 풀은 원본의 풀(바꿀 수 없음), 크기·형식은 원본의 것, 더 작으면 막는다
  const node = {
    ...NODE,
    status: {
      ...NODE.status,
      features: [...(NODE.status.features ?? []), "volume-snapshots"],
      pools: { local: poolState("local"), big: poolState("big") },
    },
  };
  const image = {
    ...volume("noble", "big"),
    spec: { pool: "big", size_bytes: 3.5 * 1024 ** 3, format: "raw" as const },
  };
  mockLists({
    "storage-pool": [pool("local"), pool("big")],
    volume: [image, isoVolume("alpine", "local"), volume("half", "local", { phase: "pending" })],
    node: [node],
  });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-create", "v9"), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<VolumesPage />);
  await user.click(await screen.findByRole("button", { name: "Create an empty volume" }));
  const card = await screen.findByRole("form", { name: "Create an empty volume" });
  await user.click(within(card).getByRole("button", { name: /^Source/ }));
  const source = within(card).getByLabelText("Source");
  // 준비된 디스크 볼륨만(ISO·만드는 중 빼고)
  expect(
    within(source)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["Empty volume", "noble · big · 3.5 GiB"]);
  await user.selectOptions(source, "noble · big · 3.5 GiB");
  expect(within(card).getByLabelText("Size (GiB)")).toHaveValue("4");
  expect(within(card).getByRole("button", { name: /^Storage pool/ })).toHaveAccessibleName(
    "Storage pool: big (auto: The source's pool (copies stay in the same pool))",
  );
  await user.clear(within(card).getByLabelText("Size (GiB)"));
  await user.type(within(card).getByLabelText("Size (GiB)"), "2");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(body).toBeUndefined();
  expect(await within(card).findByRole("alert")).toHaveTextContent(
    "It cannot be smaller than the source (3.5 GiB).",
  );
  await user.clear(within(card).getByLabelText("Size (GiB)"));
  await user.type(within(card).getByLabelText("Size (GiB)"), "8");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() =>
    expect(body).toEqual({
      name: "data-1",
      spec: { pool: "big", size_bytes: 8 * 1024 ** 3, format: "raw" },
      source: { volume: image.id },
    }),
  );
});

// 계획 103: 모든 노드가 디스크 암호화를 알고 키 공급자가 있으면 "암호화" 칩(기본 공급자 — `{}`), 목록에는 자물쇠 칩
it("creates an encrypted volume from the encryption chip and marks encrypted volumes", async () => {
  const node = {
    ...NODE,
    status: {
      ...NODE.status,
      features: [...(NODE.status.features ?? []), "disk-encryption"],
      pools: { local: poolState("local") },
    },
  };
  const sealed = volume("secret", "local");
  sealed.spec = { ...sealed.spec, encryption: { provider: "local" } };
  mockLists({ "storage-pool": [pool("local")], volume: [sealed], node: [node] });
  let body: unknown;
  server.use(
    http.get(apiUrl("/key-providers"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            id: "kp1",
            name: "local",
            revision: 1,
            labels: {},
            spec: { kind: { builtin: {} }, kek_id: "kek-1", default: true },
            status: {},
          },
        ],
      }),
    ),
    http.post(apiUrl("/volumes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-create", "v9"), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<VolumesPage />);
  const row = (await screen.findByText("secret")).closest("tr")!;
  expect(within(row).getByText("Encrypted")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Create an empty volume" }));
  const card = await screen.findByRole("form", { name: "Create an empty volume" });
  await user.click(await within(card).findByRole("button", { name: /^Encryption/ }));
  await user.selectOptions(within(card).getByLabelText("Encryption"), "local (default)");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(body).toMatchObject({ spec: { pool: "local", encryption: {} } }));
});

it("creates with one Enter in the roomiest pool and opens from ?create=1", async () => {
  const big = poolState("big", { available_bytes: 900 * 1024 ** 3, total_bytes: 1000 * 1024 ** 3 });
  mockLists({
    "storage-pool": [pool("local"), pool("big")],
    volume: [],
    node: [{ ...NODE, status: { ...NODE.status, pools: { local: poolState("local"), big } } }],
  });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-create", "v9"), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  const { router } = renderPage(<VolumesPage />, { path: "/volumes", url: "/volumes?create=1" });
  const card = await screen.findByRole("form", { name: "Create an empty volume" });
  await waitFor(() => expect(router.state.location.search).toBe(""));
  expect(
    within(card).getByRole("button", {
      name: "Storage pool: big (auto: The pool with the most free space)",
    }),
  ).toBeInTheDocument();
  await waitFor(() => expect(within(card).getByLabelText("Name")).toHaveFocus());
  await user.keyboard("{Enter}");
  await vi.waitFor(() =>
    expect(body).toEqual({
      name: "data-1",
      spec: { pool: "big", size_bytes: 16 * 1024 ** 3, format: "qcow2" },
    }),
  );
  // Esc는 접고 초점은 머리의 단추로
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("form")).toBeNull());
  await waitFor(() =>
    expect(screen.getAllByRole("button", { name: "Create an empty volume" })[0]).toHaveFocus(),
  );
});

it("makes volumes in LVM-thin pools raw", async () => {
  const fast = pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } });
  mockLists({
    "storage-pool": [pool("local"), fast],
    volume: [],
    node: [
      {
        ...NODE,
        status: { ...NODE.status, pools: { fast: poolState("fast"), local: poolState("local") } },
      },
    ],
  });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-create", "v9"), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<VolumesPage />);
  await user.click(await screen.findByRole("button", { name: "Create an empty volume" }));
  const card = await screen.findByRole("form", { name: "Create an empty volume" });
  // 칩은 한 번에 하나만 펼친다
  const pick = async (name: string) => {
    await user.click(within(card).getByRole("button", { name: /^Storage pool/ }));
    await user.selectOptions(within(card).getByLabelText("Storage pool"), name);
    await user.click(within(card).getByRole("button", { name: /^Format/ }));
    return within(card).getByLabelText("Format");
  };
  const formats = (format: HTMLElement) =>
    within(format)
      .getAllByRole("option")
      .map((o) => o.textContent);
  let format = await pick("local");
  expect(format).toHaveValue("qcow2");
  // LVM-thin 풀은 raw 볼륨만 둔다.
  format = await pick("fast");
  expect(format).toHaveValue("raw");
  expect(formats(format)).toEqual(["raw"]);
  // 디렉터리 풀로 바꾸면 그 풀의 기본 형식(qcow2)으로 돌아간다.
  format = await pick("local");
  expect(format).toHaveValue("qcow2");
  expect(formats(format)).toEqual(["qcow2", "raw"]);
  await pick("fast");
  await user.clear(within(card).getByLabelText("Name"));
  await user.type(within(card).getByLabelText("Name"), "data");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Create volume data")).toBeInTheDocument();
  expect(body).toEqual({
    name: "data",
    spec: { pool: "fast", size_bytes: 16 * 1024 ** 3, format: "raw" },
  });
});

it("says when the pools cannot be read", async () => {
  mockLists({});
  server.use(
    http.get(apiUrl("/storage-pools"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  renderPage(<VolumesPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Create an empty volume" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "You do not have permission to do this.",
  );
});

it("does not offer a delete without the VMs", async () => {
  mockLists({
    volume: [volume("data", "local", { node: "019a0f3c-0000-7000-8000-00000000abcd" })],
  });
  server.use(
    http.get(apiUrl("/vms"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  renderPage(<VolumesPage />);
  const data = (await screen.findByText("data")).closest("tr")!;
  expect(await rowMenuItem("data", "Delete")).toHaveAccessibleDescription(
    "Cannot tell which VMs use it.",
  );
  expect(data).toHaveTextContent("0000abcd");
});

it("keeps the confirmation open when a VM uses the volume", async () => {
  const data = volume("data", "local");
  mockLists({ volume: [data] });
  server.use(
    http.delete(apiUrl(`/volumes/${data.id}`), () =>
      HttpResponse.json({ code: "volume_in_use", message: "in use" }, { status: 409 }),
    ),
  );
  renderPage(<VolumesPage />);
  await screen.findByText("data");
  await userEvent.click((await rowMenuItem("data", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.type(within(dialog).getByLabelText("Type data to confirm"), "data");
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "A volume is attached to another VM.",
  );
  expect(dialog).toBeVisible();
});

it("deletes a volume after typing its name", async () => {
  const data = volume("data", "local");
  mockLists({ volume: [data] });
  server.use(
    http.delete(apiUrl(`/volumes/${data.id}`), () =>
      HttpResponse.json(task("t2", "volume-delete", data.id), { status: 202 }),
    ),
  );
  renderPage(<VolumesPage />);
  await screen.findByText("data");
  await userEvent.click((await rowMenuItem("data", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.type(within(dialog).getByLabelText("Type data to confirm"), "data");
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Delete volume data")).toBeInTheDocument();
});

it("lets viewers only read", async () => {
  mockLists({ volume: [volume("data", "local")] });
  renderPage(<VolumesPage />, { as: { ...ADMIN, role: "viewer" } });
  expect(await screen.findByText("data")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create an empty volume" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Delete data" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Resize data" })).not.toBeInTheDocument();
});

it("grows a volume and follows its task", async () => {
  const data = volume("data", "local");
  mockLists({ volume: [data] });
  let body: unknown;
  server.use(
    http.post(apiUrl(`/volumes/${data.id}/resize`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t3", "volume-resize", data.id), { status: 202 });
    }),
  );
  renderPage(<VolumesPage />);
  const trigger = await screen.findByRole("button", { name: "Resize data" });
  await userEvent.click(trigger);
  const dialog = await screen.findByRole("dialog", { name: "Resize volume data" });
  expect(dialog).toHaveTextContent("Current size: 16 GiB");
  // 지금 크기와 같거나 작으면 보내지 않는다.
  await userEvent.type(within(dialog).getByLabelText("New size (GiB)"), "16");
  await userEvent.click(within(dialog).getByRole("button", { name: "Resize" }));
  expect(within(dialog).getByLabelText("New size (GiB)")).toHaveAccessibleDescription(
    expect.stringContaining("Enter a size larger than the current size."),
  );
  expect(body).toBeUndefined();

  await userEvent.clear(within(dialog).getByLabelText("New size (GiB)"));
  await userEvent.type(within(dialog).getByLabelText("New size (GiB)"), "20.5");
  await userEvent.click(within(dialog).getByRole("button", { name: "Resize" }));
  expect(await screen.findByText("Resize volume data")).toBeInTheDocument();
  expect(body).toEqual({ size_bytes: 20.5 * 1024 ** 3 });
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  await waitFor(() => expect(trigger).toHaveFocus());
});

it("grows to the latest size rounded up to a whole MiB", async () => {
  const GIB = 1024 ** 3;
  const data = volume("data", "local");
  mockLists({ volume: [data] });
  let body: unknown;
  server.use(
    http.post(apiUrl(`/volumes/${data.id}/resize`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t3", "volume-resize", data.id), { status: 202 });
    }),
  );
  const { queryClient } = renderPage(<VolumesPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Resize data" }));
  const dialog = await screen.findByRole("dialog", { name: "Resize volume data" });
  expect(dialog).toHaveTextContent("Current size: 16 GiB");
  // 열어 둔 사이 크기가 바뀌면 지금 크기를 새로 보이고 그것과 비교한다.
  const grown = { ...data, spec: { ...data.spec, size_bytes: 20 * GIB + 512 } };
  queryClient.setQueryData<List<Volume>>(["list", "volume"], { revision: 2, items: [grown] });
  expect(await within(dialog).findByText("Current size: 20 GiB")).toBeVisible();
  // 20 GiB + 107 바이트는 지금보다 작지만 1 MiB 단위로 올리면 크다(qcow2는 512 배수만 받는다).
  await userEvent.type(within(dialog).getByLabelText("New size (GiB)"), "20.0000001");
  await userEvent.click(within(dialog).getByRole("button", { name: "Resize" }));
  expect(await screen.findByText("Resize volume data")).toBeInTheDocument();
  expect(body).toEqual({ size_bytes: 20 * GIB + 1024 ** 2 });
});

it("keeps the resize dialog open when the server refuses", async () => {
  const data = volume("data", "local");
  mockLists({ volume: [data] });
  server.use(
    http.post(apiUrl(`/volumes/${data.id}/resize`), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  renderPage(<VolumesPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Resize data" }));
  const dialog = await screen.findByRole("dialog", { name: "Resize volume data" });
  await userEvent.type(within(dialog).getByLabelText("New size (GiB)"), "32");
  await userEvent.click(within(dialog).getByRole("button", { name: "Resize" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "You do not have permission to do this.",
  );
});

it("leaves ISO images out unless asked", async () => {
  mockLists({
    volume: [volume("root", "local"), isoVolume("alpine", "local")],
    vm: [installVm("web", "stopped")],
    node: [NODE],
  });
  renderPage(<VolumesPage />);
  const table = await screen.findByRole("table", { name: "Disks (volumes)" });
  await within(table).findByText("root");
  expect(within(table).queryByText("alpine")).not.toBeInTheDocument();
  const user = userEvent.setup();
  // "ISO 이미지" 거르기 칩으로 함께 본다(주소 `?iso=1`)
  await user.click(screen.getByRole("button", { name: "Filter by ISO images" }));
  await user.click(await screen.findByRole("button", { name: "Show too" }));
  const alpine = within(table).getByText("alpine").closest("tr")!;
  expect(alpine).toHaveTextContent("ISO");
  // CD-ROM에 넣은 VM이 쓰는 VM이다. ISO는 크기를 바꾸지 않는다.
  expect(within(alpine).getByRole("link", { name: "web" })).toBeInTheDocument();
  expect(
    await within(alpine).findByRole("button", { name: "Resize alpine" }),
  ).toHaveAccessibleDescription("ISO images cannot be resized.");
});

it("downloads a disk image from a URL", async () => {
  mockLists({ "storage-pool": [pool("local")], volume: [], node: [NODE] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes/download"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-download", "v9"), { status: 202 });
    }),
  );
  renderPage(<VolumesPage />);
  const user = userEvent.setup();
  // 머리의 주 단추는 "빈 볼륨 만들기", 받기·올리기는 붙은 화살표 메뉴 — 둘 다 한 카드(파일 끌어 놓기 + URL)
  await user.click(
    await screen.findByRole("button", { name: "Other ways besides Create an empty volume" }),
  );
  await user.click(await screen.findByRole("menuitem", { name: "Download from URL" }));
  const card = await screen.findByRole("form", { name: "Upload a data disk" });
  await user.type(
    within(card).getByLabelText("Or download from URL"),
    "https://cloud-images.ubuntu.com/releases/24.04/release/ubuntu-24.04-server-cloudimg-amd64.img",
  );
  await user.clear(within(card).getByLabelText("Name"));
  await user.type(within(card).getByLabelText("Name"), "noble");
  expect(within(card).getByRole("button", { name: /^File format/ })).toHaveAccessibleName(
    "File format: qcow2 (auto: From the file name)",
  );
  await user.click(within(card).getByRole("button", { name: /^Format/ }));
  await user.selectOptions(within(card).getByLabelText("Format"), "raw");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Download volume noble")).toBeInTheDocument();
  expect(body).toEqual({
    name: "noble",
    pool: "local",
    url: "https://cloud-images.ubuntu.com/releases/24.04/release/ubuntu-24.04-server-cloudimg-amd64.img",
    source_format: "qcow2",
    format: "raw",
  });
});

it("imports a file from a pool import folder, keeping it in its pool by default", async () => {
  // 계획 97: 노드가 알린 local의 import/ 파일 — 같은 풀이 자동, 형식은 파일 머리에서, 모르는 형식은 고르게 한다
  const here = {
    ...NODE,
    status: {
      ...NODE.status,
      features: [...(NODE.status.features ?? []), "pool-import-files"],
      pools: {
        local: poolState("local", {
          import_files: [
            { name: "Noble Server.qcow2", size_bytes: 1024 ** 3, modified_ms: 1, format: "qcow2" },
            { name: "mystery.bin", size_bytes: 10, modified_ms: 1, format: "unknown" },
            { name: "alpine.iso", size_bytes: 10, modified_ms: 1, format: "iso" },
          ],
        }),
        fast: poolState("fast"),
      },
    },
  };
  mockLists({ "storage-pool": [pool("local"), pool("fast")], volume: [], node: [here] });
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/volumes/import/pool-file"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(task("t1", "volume-import-pool-file", "v9"), { status: 202 });
    }),
  );
  renderPage(<VolumesPage />);
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: "Other ways besides Create an empty volume" }),
  );
  await user.click(await screen.findByRole("menuitem", { name: "Upload a data disk" }));
  const card = await screen.findByRole("form", { name: "Upload a data disk" });
  const folder = within(card).getByLabelText("Or from a pool import folder");
  // 디스크 카드에는 ISO가 없다
  expect(
    within(folder)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["—", "local/Noble Server.qcow2 · 1 GiB", "local/mystery.bin · 10 B"]);
  await user.selectOptions(folder, "local/Noble Server.qcow2");
  expect(within(card).getByLabelText("Name")).toHaveValue("noble-server");
  expect(within(card).getByRole("button", { name: /^Storage pool/ })).toHaveAccessibleName(
    "Storage pool: local (auto: the file's pool (moved only))",
  );
  expect(within(card).getByRole("button", { name: /^File format/ })).toHaveAccessibleName(
    "File format: qcow2 (auto: from the file header)",
  );
  expect(within(card).getByLabelText("Or download from URL")).toBeDisabled();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(
    await screen.findByText("Import volume noble-server from the import folder"),
  ).toBeInTheDocument();
  expect(bodies[0]).toEqual({
    name: "noble-server",
    pool: "local",
    source_pool: "local",
    file: "Noble Server.qcow2",
    source_format: "qcow2",
    format: "qcow2",
  });
});

it("asks for the format of an unrecognised import folder file", async () => {
  const here = {
    ...NODE,
    status: {
      ...NODE.status,
      features: [...(NODE.status.features ?? []), "pool-import-files"],
      pools: {
        local: poolState("local", {
          import_files: [
            { name: "mystery.bin", size_bytes: 10, modified_ms: 1, format: "unknown" },
          ],
        }),
      },
    },
  };
  mockLists({ "storage-pool": [pool("local")], volume: [], node: [here] });
  renderPage(<VolumesPage />);
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: "Other ways besides Create an empty volume" }),
  );
  await user.click(await screen.findByRole("menuitem", { name: "Upload a data disk" }));
  const card = await screen.findByRole("form", { name: "Upload a data disk" });
  await user.selectOptions(
    within(card).getByLabelText("Or from a pool import folder"),
    "local/mystery.bin",
  );
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(
    await within(card).findByText("The format of this file is unknown. Choose its source format."),
  ).toBeInTheDocument();
});

it("uploads a disk image from the same card into a pool on the connected node", async () => {
  vi.stubGlobal("XMLHttpRequest", FakeXhr);
  // 접속한 노드(n1)에서 쓸 수 없는 풀(다른 노드의 풀, 준비되지 않은 NFS 풀)은 고를 수 없다.
  const nas = pool("nas", { backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm" } });
  const here = {
    ...NODE,
    status: { ...NODE.status, pools: { nas: poolState("nas", { ready: false, error: "down" }) } },
  };
  mockLists({
    "storage-pool": [pool("local"), pool("far", { nodes: ["n2"] }), nas],
    node: [here],
    volume: [],
  });
  server.use(
    http.post(apiUrl("/volumes/import/check"), () => new HttpResponse(null, { status: 204 })),
  );
  renderPage(<VolumesPage />);
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: "Other ways besides Create an empty volume" }),
  );
  await user.click(await screen.findByRole("menuitem", { name: "Upload a data disk" }));
  const card = await screen.findByRole("form", { name: "Upload a data disk" });
  expect(within(card).getByText(/uploaded through node-a/)).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "Choose a file to upload or enter a URL to download from.",
  );
  await user.upload(
    within(card).getByLabelText("Image file"),
    new File(["disk"], "Ubuntu 24.04.qcow2"),
  );
  expect(within(card).getByLabelText("Name")).toHaveValue("ubuntu-24-04");
  // 파일을 고르면 URL 칸은 쓰지 않는다
  expect(within(card).getByLabelText("Or download from URL")).toBeDisabled();
  expect(within(card).getByRole("button", { name: /^File format/ })).toHaveAccessibleName(
    "File format: qcow2 (auto: From the file name)",
  );
  await user.click(within(card).getByRole("button", { name: /^Storage pool/ }));
  const pools = within(within(card).getByLabelText("Storage pool")).getAllByRole("option");
  expect(pools.map((o) => o.textContent)).toEqual(["local"]);
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  // 확인을 통과한 뒤에 보낸다.
  await vi.waitFor(() => expect(FakeXhr.last).toBeDefined());
  expect(FakeXhr.last!.url).toContain(
    "/volumes/import?name=ubuntu-24-04&pool=local&format=qcow2&source_format=qcow2",
  );
  expect(await screen.findByText(/^Uploading ubuntu-24-04: 0%/)).toBeInTheDocument();
});

it("says when it cannot tell the node it is connected to before uploading", async () => {
  mockLists({ "storage-pool": [pool("local")], node: [NODE], volume: [] });
  // whoami가 노드를 알리지 않았다(노드를 읽지 못한다).
  renderPage(<VolumesPage />, { as: { user: ADMIN.user, name: ADMIN.name, role: ADMIN.role } });
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: "Other ways besides Create an empty volume" }),
  );
  await user.click(await screen.findByRole("menuitem", { name: "Upload a data disk" }));
  const card = await screen.findByRole("form", { name: "Upload a data disk" });
  await user.upload(within(card).getByLabelText("Image file"), new File(["disk"], "a.raw"));
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "Cannot tell which node you are connected to.",
  );
});

it("shows linked clones' bases and flattens a stopped VM's disk", async () => {
  const base = volume("tmpl-root", "local");
  const linked = (name: string) => {
    const v = volume(name, "local");
    return { ...v, spec: { ...v.spec, base: base.id } };
  };
  const withDisk = (v: ReturnType<typeof vm>, disk: string, template = false) => ({
    ...v,
    spec: { ...v.spec, template, disks: [{ volume: disk, bus: "virtio-blk" as const }] },
  });
  mockLists({
    volume: [base, linked("web-1-root"), linked("web-2-root")],
    vm: [
      withDisk(vm("tmpl", "stopped"), "tmpl-root", true),
      withDisk(vm("web-1", "stopped"), "web-1-root"),
      withDisk(vm("web-2", "running"), "web-2-root"),
    ],
    node: [NODE],
  });
  let flattened = false;
  server.use(
    http.post(apiUrl(`/volumes/${linked("web-1-root").id}/flatten`), () => {
      flattened = true;
      return HttpResponse.json(task("t-f", "volume-flatten", "x"), { status: 202 });
    }),
  );
  renderPage(<VolumesPage />);
  const table = await screen.findByRole("table", { name: "Disks (volumes)" });
  const baseColumn = within(table)
    .getAllByRole("columnheader")
    .findIndex((h) => h.textContent === "Clone source (template)");
  const tmplRow = (await within(table).findByRole("button", { name: "Resize tmpl-root" })).closest(
    "tr",
  )!;
  // 템플릿의 디스크는 크기를 바꾸거나 지울 수 없고, 평탄화할 것도 없다.
  expect(
    within(tmplRow).getByRole("button", { name: "Resize tmpl-root" }),
  ).toHaveAccessibleDescription("It is a disk of a template.");
  expect(await rowMenuItem("tmpl-root", "Flatten")).toBeNull();
  const web2 = within(table).getByText("web-2-root").closest("tr")!;
  expect(within(web2).getAllByRole("cell")[baseColumn]).toHaveTextContent("tmpl-root");
  expect(await rowMenuItem("web-2-root", "Flatten")).toHaveAccessibleDescription(
    "Stop the VM using it first.",
  );
  const user = userEvent.setup();
  await user.click((await rowMenuItem("web-1-root", "Flatten"))!);
  const dialog = await screen.findByRole("alertdialog", { name: "Flatten volume web-1-root?" });
  await user.click(within(dialog).getByRole("button", { name: "Flatten" }));
  await waitFor(() => expect(flattened).toBe(true));
  expect(await screen.findByText("Flatten volume web-1-root")).toBeInTheDocument();
});

it("explains an empty volume list with a create button and more help", async () => {
  mockLists({ node: [NODE], volume: [] });
  renderPage(<VolumesPage />);
  expect(await screen.findByText("No volumes.")).toBeVisible();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 만들기 단추는 비었어도 화면 머리에 하나만 있다(빈 상태 판에는 없다)
  await userEvent.click(screen.getByRole("button", { name: "Create an empty volume" }));
  expect(await screen.findByRole("form", { name: "Create an empty volume" })).toBeInTheDocument();
});

it("keeps the table when only ISO images are hidden", async () => {
  mockLists({ node: [NODE], volume: [isoVolume("alpine.iso", "local")] });
  renderPage(<VolumesPage />);
  expect(await screen.findByRole("button", { name: "Filter by ISO images" })).toBeVisible();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
});

it("moves a volume to another pool after the server's preview (plan 121)", async () => {
  const data = volume("data", "local");
  const node = { ...NODE, status: { ...NODE.status, features: ["disk-move"] } };
  mockLists({
    volume: [data],
    "storage-pool": [pool("local"), pool("fast"), pool("full")],
    node: [node],
  });
  let moved: unknown;
  server.use(
    http.post(apiUrl(`/volumes/${data.id}/move/-preview`), async ({ request }) => {
      const { pool: to } = (await request.json()) as { pool: string };
      return HttpResponse.json({
        volume: "data",
        mode: "offline",
        node: "n1",
        node_name: "node-a",
        from_pool: "local",
        to_pool: to,
        from_format: "qcow2",
        to_format: to === "fast" ? "raw" : "qcow2",
        size_bytes: 16 * 1024 ** 3,
        need_bytes: 16 * 1024 ** 3,
        flattens: false,
        problems:
          to === "full" ? [{ code: "no_capacity", message: "pool full has 1 GiB free" }] : [],
      });
    }),
    http.post(apiUrl(`/volumes/${data.id}/move`), async ({ request }) => {
      moved = await request.json();
      return HttpResponse.json(task("t-m", "volume-move", data.id), { status: 202 });
    }),
  );
  renderPage(<VolumesPage />);
  const user = userEvent.setup();
  await user.click((await rowMenuItem("data", "Move to another pool"))!);
  const dialog = await screen.findByRole("dialog", { name: "Move volume data" });
  const submit = within(dialog).getByRole("button", { name: "Move" });
  expect(submit).toBeDisabled();
  await user.selectOptions(within(dialog).getByLabelText("Target pool"), "full");
  expect(await within(dialog).findByText("pool full has 1 GiB free")).toBeInTheDocument();
  expect(submit).toBeDisabled();
  await user.selectOptions(within(dialog).getByLabelText("Target pool"), "fast");
  expect(await within(dialog).findByText("Format qcow2 → raw")).toBeInTheDocument();
  expect(dialog).toHaveTextContent("Copy on node-a while nothing uses it");
  await waitFor(() => expect(submit).toBeEnabled());
  await user.click(submit);
  await waitFor(() => expect(moved).toEqual({ pool: "fast" }));
});

it("shares a raw volume on a shared pool and marks shared volumes (plan 121)", async () => {
  const raw = (name: string) => {
    const v = volume(name, "nas");
    return { ...v, spec: { ...v.spec, format: "raw" as const } };
  };
  const quorum = { ...raw("quorum"), spec: { ...raw("quorum").spec, shared: true } };
  const withDisk = (v: ReturnType<typeof vm>, disk: string) => ({
    ...v,
    spec: { ...v.spec, disks: [{ volume: disk, bus: "virtio-blk" as const }] },
  });
  const node = { ...NODE, status: { ...NODE.status, features: ["shared-disks"] } };
  mockLists({
    volume: [raw("data"), quorum, volume("local-disk", "local")],
    "storage-pool": [
      pool("local"),
      pool("nas", { backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm" } }),
    ],
    vm: [withDisk(vm("a", "running"), "quorum"), withDisk(vm("b", "running"), "quorum")],
    node: [node],
  });
  let body: unknown;
  server.use(
    http.put(apiUrl(`/volumes/${raw("data").id}/shared`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(raw("data"));
    }),
  );
  renderPage(<VolumesPage />);
  const table = await screen.findByRole("table", { name: "Disks (volumes)" });
  const row = (await within(table).findByText("quorum")).closest("tr")!;
  expect(row).toHaveTextContent("Shared");
  expect(row).toHaveTextContent("+1");
  expect(await rowMenuItem("quorum", "Stop sharing")).toHaveAccessibleDescription(
    "Stop every VM that uses it first.",
  );
  await userEvent.keyboard("{Escape}");
  expect(await rowMenuItem("local-disk", "Share between VMs")).toHaveAccessibleDescription(
    "Only raw volumes in a shared pool can be shared.",
  );
  await userEvent.keyboard("{Escape}");
  const user = userEvent.setup();
  await user.click((await rowMenuItem("data", "Share between VMs"))!);
  const dialog = await screen.findByRole("alertdialog", {
    name: "Share volume data between VMs?",
  });
  await user.click(within(dialog).getByRole("button", { name: "Share between VMs" }));
  await waitFor(() => expect(body).toEqual({ shared: true }));
});

it("tells in the delete confirmation that the pool wipes leftover data", async () => {
  // 계획 127-5: 풀이 지울 때 데이터를 지우면 그 방법, 아니면 말하지 않는다
  mockLists({
    volume: [volume("data", "local"), volume("other", "plain")],
    "storage-pool": [pool("local", { wipe_on_delete: "zero" }), pool("plain")],
  });
  renderPage(<VolumesPage />);
  await screen.findByText("data");
  await userEvent.click((await rowMenuItem("data", "Delete"))!);
  let dialog = await screen.findByRole("alertdialog");
  expect(dialog).toHaveTextContent(
    "Pool local wipes leftover data before deleting it (Overwrite with zeros). Backups are kept.",
  );
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  await userEvent.click((await rowMenuItem("other", "Delete"))!);
  dialog = await screen.findByRole("alertdialog");
  expect(dialog.querySelector("[data-delete-wipe]")).toBeNull();
});
