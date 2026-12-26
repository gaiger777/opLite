import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Network, Principal } from "@/api/types";
import { type CatalogEntry, defaultVolumeName, digestError, validCatalogId } from "@/images/images";
import { ImagesPage } from "@/images/ImagesPage";
import { resetTasks } from "@/tasks/tasks";
import { openPanel } from "@/test/composer";
import { NODE, pool, task, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const OPERATOR: Principal = {
  user: "00000000-0000-0000-0000-000000000002",
  name: "ops",
  role: "operator",
};

const lan = { id: "019a0f3c-0000-7000-8004-000000000001", name: "lan" } as Network;

const UBUNTU_URL =
  "https://cloud-images.ubuntu.com/releases/24.04/release/ubuntu-24.04-server-cloudimg-amd64.img";

function entry(extra: Partial<CatalogEntry> = {}): CatalogEntry {
  return {
    id: "ubuntu-24.04",
    title: "Ubuntu 24.04 LTS",
    os: "ubuntu",
    version: "24.04",
    arch: "x86_64",
    url: UBUNTU_URL,
    checksum: {
      kind: "sums",
      url: "https://cloud-images.ubuntu.com/releases/24.04/release/SHA256SUMS",
    },
    source_format: "qcow2",
    firmware: "uefi",
    default_user: "ubuntu",
    min_size_bytes: 3758096384,
    source: "builtin",
    volumes: [],
    ...extra,
  };
}

const custom = entry({
  id: "myos-1.0",
  title: "My OS 1.0",
  os: "myos",
  version: "1.0",
  arch: "aarch64",
  url: "https://mirror.lan/myos-1.0.qcow2",
  checksum: { kind: "sha256", value: "a".repeat(64) },
  source: "custom",
  volumes: ["myos-1-0-arm64"],
});

/** 카탈로그 응답. 받은 질의의 `arch`를 모은다. */
function mockCatalog(items: CatalogEntry[]) {
  const arches: (string | null)[] = [];
  server.use(
    http.get(apiUrl("/image-catalog"), ({ request }) => {
      const arch = new URL(request.url).searchParams.get("arch");
      arches.push(arch);
      return HttpResponse.json({
        revision: 1,
        items: items.filter((i) => arch === null || i.arch === arch),
      });
    }),
  );
  return arches;
}

it("checks catalog input like the server", () => {
  expect(defaultVolumeName({ id: "ubuntu-24.04", arch: "x86_64" })).toBe("ubuntu-24-04");
  expect(defaultVolumeName({ id: "ubuntu-24.04", arch: "aarch64" })).toBe("ubuntu-24-04-arm64");
  expect(validCatalogId("myos-1.0")).toBe(true);
  expect(validCatalogId("-x")).toBe(false);
  expect(validCatalogId("MyOS")).toBe(false);
  // 기본 볼륨 이름이 리소스 이름이 되어야 한다(서버와 같다).
  for (const id of [
    "my_os",
    "myos.",
    "myos-",
    "x".repeat(58),
    "01234567-89ab-cdef-0123-456789abcdef",
  ]) {
    expect(validCatalogId(id)).toBe(false);
  }
  expect(validCatalogId("x".repeat(57))).toBe(true);
  expect(digestError("sha256", "a".repeat(64))).toBeUndefined();
  expect(digestError("sha512", "a".repeat(64))).toBe("images.errors.sha512");
});

it("lists catalog images by architecture with downloads in progress", async () => {
  mockLists({
    node: [NODE],
    task: [
      {
        ...task("t-dl", "volume-download", "v1"),
        spec: {
          op: { kind: "volume-download", url: UBUNTU_URL } as never,
          target: "v1",
          node: "n1",
        },
        status: {
          state: "running",
          error: null,
          progress: { stage: "checksum", done_bytes: 0, total_bytes: 0 },
        },
      },
    ],
  });
  const arches = mockCatalog([entry(), custom]);
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=catalog", as: OPERATOR });
  const table = await screen.findByRole("table", { name: "Images" });
  const ubuntu = (await within(table).findByText("Ubuntu 24.04 LTS")).closest("tr")!;
  expect(ubuntu).toHaveTextContent("Built in");
  expect(ubuntu).toHaveTextContent("Publisher's checksum file");
  expect(await within(ubuntu).findByText("Fetching the checksum file")).toBeInTheDocument();
  const mine = within(table).getByText("My OS 1.0").closest("tr")!;
  expect(mine).toHaveTextContent("myos-1-0-arm64");
  // 관리자 항목은 admin만 지운다(운영자에게는 받기만 — ⋯ 메뉴가 없다).
  expect(within(mine).queryByRole("button", { name: /^Actions for/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add entry" })).not.toBeInTheDocument();

  const user = userEvent.setup();
  // 아키텍처는 거르기 칩(`?arch=`)이고 서버도 그 아키텍처만 준다
  await user.click(screen.getByRole("button", { name: "Filter by Architecture" }));
  await user.click(await screen.findByRole("button", { name: "aarch64" }));
  await waitFor(() =>
    expect(within(table).queryByText("Ubuntu 24.04 LTS")).not.toBeInTheDocument(),
  );
  expect(arches).toContain("aarch64");
  expect(screen.getByText("Architecture: aarch64")).toBeVisible();
});

/** 받기 응답. 받은 본문을 모은다. */
function captureDownload() {
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/image-catalog/ubuntu-24.04/download"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(task("t1", "volume-download", "v9"), { status: 202 });
    }),
  );
  return bodies;
}

it("downloads an image with one Enter to the roomiest pool", async () => {
  mockLists({ node: [NODE], network: [lan], vm: [], "storage-pool": [pool("local")] });
  mockCatalog([entry()]);
  const bodies = captureDownload();
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=catalog" });
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: "Download Ubuntu 24.04 LTS (x86_64)" }),
  );
  // 목록 위에 빠른 카드(만들기 개편 CX-9): 풀은 자동, 볼륨 이름은 비우면 서버의 제안 이름
  const card = await screen.findByRole("form", { name: "Download Ubuntu 24.04 LTS (x86_64)" });
  expect(within(card).getByLabelText("Volume name")).toHaveAttribute("placeholder", "ubuntu-24-04");
  expect(
    await within(card).findByRole("button", {
      name: "Storage pool: local (auto: The only one you can use)",
    }),
  ).toBeInTheDocument();
  await waitFor(() => expect(within(card).getByLabelText("Volume name")).toHaveFocus());
  await user.keyboard("{Enter}");
  await waitFor(() => expect(card).not.toBeInTheDocument());
  expect(JSON.stringify(bodies)).toBe('[{"pool":"local","arch":"x86_64"}]');
  expect(await screen.findByText("Download volume ubuntu-24-04")).toBeInTheDocument();
});

it("downloads an image and creates a template from it", async () => {
  mockLists({
    node: [NODE],
    network: [lan],
    vm: [vm("ubuntu-tmpl", "stopped")],
    "storage-pool": [pool("local")],
  });
  mockCatalog([entry()]);
  const bodies = captureDownload();
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=catalog" });
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: "Download Ubuntu 24.04 LTS (x86_64)" }),
  );
  const card = await screen.findByRole("form", { name: "Download Ubuntu 24.04 LTS (x86_64)" });
  // "템플릿도": 이름과 네트워크 두 칸이 더 보인다.
  await user.click(within(card).getByLabelText("Create a template after downloading"));
  const name = within(card).getByLabelText("Template name");
  expect(name).toHaveValue("ubuntu-24-04-tmpl");
  await user.clear(name);
  await user.type(name, "ubuntu-tmpl");
  await user.click(within(card).getByRole("button", { name: "Download" }));
  expect(within(card).getByRole("alert")).toHaveTextContent("A VM with this name already exists.");
  await user.clear(name);
  await user.type(name, "noble");
  await user.click(within(card).getByRole("button", { name: "Download" }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Choose a network.");
  await user.selectOptions(within(card).getByLabelText("Network"), "lan");

  // "자세히…": 같은 값을 들고 작성기 서랍으로 — VM 패널 묶음(템플릿 배포와 같은 패널)
  await user.click(within(card).getByRole("button", { name: "More options…" }));
  await screen.findByRole("dialog", { name: "Download Ubuntu 24.04 LTS (x86_64)" });
  let picker = await openPanel(user, "Disks");
  await user.type(within(picker).getByLabelText("Disk size (GiB)"), "2");
  await user.click(within(picker).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(picker).not.toBeInTheDocument());
  await user.click(screen.getByRole("button", { name: "Create" }));
  expect(
    (await screen.findAllByText("Smaller than the image's disk size."))[0],
  ).toBeInTheDocument();
  expect(bodies).toEqual([]);

  picker = await screen.findByRole("dialog", { name: /^Disks/ });
  await user.clear(within(picker).getByLabelText("Disk size (GiB)"));
  await user.type(within(picker).getByLabelText("Disk size (GiB)"), "20");
  await user.click(within(picker).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(picker).not.toBeInTheDocument());
  picker = await openPanel(user, "First-boot setup");
  await user.type(within(picker).getByLabelText("SSH public keys"), "ssh-ed25519 AAAA me");
  await user.click(within(picker).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(picker).not.toBeInTheDocument());
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  // 옛 서랍과 같은 본문(키 차례까지)
  expect(JSON.stringify(bodies)).toBe(
    `[{"pool":"local","arch":"x86_64","template":{"name":"noble","network":"lan","vcpus":2,"memory_mib":2048,"size_bytes":${20 * 1024 ** 3},"cloud_init":{"ssh_keys":["ssh-ed25519 AAAA me"]}}}]`,
  );
  expect(
    await screen.findByText("Download volume ubuntu-24-04 and create template noble"),
  ).toBeInTheDocument();
});

it("explains the catalog to users without root system.read", async () => {
  // `GET /image-catalog`는 루트 system.read다. 묻지 않고 한 줄로 알린다(리뷰 2).
  let asked = false;
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: ["storage.allocate"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
    http.get(apiUrl("/image-catalog"), () => {
      asked = true;
      return HttpResponse.json({ items: [] });
    }),
  );
  renderPage(<ImagesPage />, {
    path: "/images",
    url: "/images?tab=catalog",
    as: { ...OPERATOR, role: "none" },
  });
  expect(await screen.findByText(/needs permission to read the system/)).toBeInTheDocument();
  expect(screen.queryByRole("table", { name: "Images" })).not.toBeInTheDocument();
  expect(asked).toBe(false);
});

it("offers the template step only with root vm.create, and every pool without node read", async () => {
  // 템플릿 VM은 루트에 만든다(폴더의 vm.create로는 서버가 막는다). 노드를 읽지 못하면 풀을 거르지 않는다(리뷰 2).
  const A = "019a0f3c-0000-7000-8009-00000000000a";
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "storage.allocate"],
        root_contents: ["system.read", "storage.allocate"],
        folders: { [A]: ["vm.create"] },
        contents: { [A]: ["vm.create"] },
        objects: [],
      }),
    ),
  );
  mockLists({ node: [], "storage-pool": [pool("local"), pool("far", { nodes: ["n2"] })] });
  mockCatalog([entry()]);
  renderPage(<ImagesPage />, {
    path: "/images",
    url: "/images?tab=catalog",
    as: { ...OPERATOR, role: "none" },
  });
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: "Download Ubuntu 24.04 LTS (x86_64)" }),
  );
  const card = await screen.findByRole("form", { name: "Download Ubuntu 24.04 LTS (x86_64)" });
  await user.click(await within(card).findByRole("button", { name: /^Storage pool: / }));
  const pools = within(card).getByLabelText("Storage pool");
  await waitFor(() =>
    expect(
      within(pools)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(expect.arrayContaining(["local", "far"])),
  );
  expect(
    within(card).queryByLabelText("Create a template after downloading"),
  ).not.toBeInTheDocument();
});

it("lets admins add and remove custom entries", async () => {
  mockLists({ node: [NODE] });
  mockCatalog([entry(), custom]);
  let added: unknown;
  let removed: string | null = null;
  server.use(
    http.post(apiUrl("/image-catalog"), async ({ request }) => {
      const image = (await request.json()) as CatalogEntry;
      added = image;
      return HttpResponse.json(image, { status: 201 });
    }),
    http.delete(apiUrl("/image-catalog/myos-1.0"), ({ request }) => {
      removed = new URL(request.url).searchParams.get("arch");
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=catalog" });
  const user = userEvent.setup();
  const table = await screen.findByRole("table", { name: "Images" });
  const ubuntu = (await within(table).findByText("Ubuntu 24.04 LTS")).closest("tr")!;
  // 내장 항목은 지울 수 없다.
  expect(
    within(ubuntu).queryByRole("button", { name: "Actions for Ubuntu 24.04 LTS (x86_64)" }),
  ).toBeNull();
  await user.click((await rowMenuItem("My OS 1.0 (aarch64)", "Delete"))!);
  const confirm = await screen.findByRole("alertdialog");
  await user.click(within(confirm).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(removed).toBe("aarch64"));

  await user.click(screen.getByRole("button", { name: "Add entry" }));
  // URL 먼저(만들기 개편 CX-9 — 빠른 카드): 파일 이름에서 나머지를 짐작한다.
  const card = await screen.findByRole("form", { name: "Add a catalog entry" });
  await waitFor(() => expect(within(card).getByLabelText("URL")).toHaveFocus());
  await user.type(within(card).getByLabelText("URL"), "https://mirror.lan/myos-2.0.qcow2");
  await user.selectOptions(within(card).getByLabelText("File check"), "sha512");
  await user.type(within(card).getByLabelText("Hash (hex)"), "abc");
  await user.click(within(card).getByRole("button", { name: "Add entry" }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Use 128 hex digits.");
  await user.clear(within(card).getByLabelText("Hash (hex)"));
  await user.type(within(card).getByLabelText("Hash (hex)"), "B".repeat(128));
  // 짐작한 id는 칩으로 보인다. 모르는 배포판은 적어야 한다.
  expect(
    within(card).getByRole("button", { name: "id: myos-2.0 (auto: From the URL)" }),
  ).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: "Add entry" }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Distribution: Enter a value.");
  expect(added).toBeUndefined();

  // "자세히…"는 열한 칸을 모두 펼친다.
  await user.click(within(card).getByRole("button", { name: "More options…" }));
  expect(within(card).getByLabelText("id")).toHaveValue("myos-2.0");
  await user.clear(within(card).getByLabelText("Title"));
  await user.type(within(card).getByLabelText("Title"), "My OS 2.0");
  await user.type(within(card).getByLabelText("Distribution"), "myos");
  await user.clear(within(card).getByLabelText("Version"));
  await user.type(within(card).getByLabelText("Version"), "2.0");
  await user.click(within(card).getByRole("button", { name: "Add entry" }));
  await waitFor(() => expect(added).toBeDefined());
  // 옛 대화상자와 같은 본문(키 차례까지)
  expect(JSON.stringify(added)).toBe(
    JSON.stringify({
      id: "myos-2.0",
      title: "My OS 2.0",
      os: "myos",
      version: "2.0",
      arch: "x86_64",
      url: "https://mirror.lan/myos-2.0.qcow2",
      checksum: { kind: "sha512", value: "b".repeat(128) },
      source_format: "qcow2",
      firmware: "uefi",
    }),
  );
});

it("guesses a catalog entry from a well-known image URL", async () => {
  mockLists({ node: [NODE] });
  mockCatalog([]);
  let added: unknown;
  server.use(
    http.post(apiUrl("/image-catalog"), async ({ request }) => {
      const image = (await request.json()) as CatalogEntry;
      added = image;
      return HttpResponse.json(image, { status: 201 });
    }),
  );
  // 만들기 판·첫 걸음의 `?create=1`은 카드를 편다.
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=catalog&create=1" });
  const user = userEvent.setup();
  const card = await screen.findByRole("form", { name: "Add a catalog entry" });
  await user.type(
    within(card).getByLabelText("URL"),
    "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-generic-arm64.qcow2",
  );
  await user.type(
    within(card).getByLabelText("Checksum file URL"),
    "https://cloud.debian.org/images/cloud/bookworm/latest/SHA512SUMS",
  );
  expect(
    within(card).getByRole("button", { name: /^Architecture: aarch64 \(auto: / }),
  ).toBeInTheDocument();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(added).toBeDefined());
  expect(added).toMatchObject({ id: "debian-12", os: "debian", version: "12", arch: "aarch64" });
});

it("explains an empty catalog with an add button and more help", async () => {
  mockLists({ node: [NODE] });
  mockCatalog([]);
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=catalog" });
  expect(await screen.findByText("No catalog entries.")).toBeVisible();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 추가 단추는 비었어도 화면 머리에 하나만 있다(빈 상태 판에는 없다)
  await userEvent.click(screen.getByRole("button", { name: "Add entry" }));
  expect(await screen.findByRole("form", { name: "Add a catalog entry" })).toBeInTheDocument();
});

it("does not download a container image as a volume", async () => {
  server.use(
    http.get(apiUrl("/image-catalog"), () =>
      HttpResponse.json({
        revision: 1,
        items: [entry({ id: "ubuntu-rootfs", title: "Ubuntu root", kind: "rootfs" })],
      }),
    ),
  );
  mockLists({ node: [NODE] });
  const { router } = renderPage(<ImagesPage />, {
    path: "/images",
    url: "/images?tab=catalog",
  });
  await userEvent.click(
    await screen.findByRole("button", { name: "Create container Ubuntu root (x86_64)" }),
  );
  expect(router.state.location.pathname + router.state.location.search).toBe(
    "/vms/-new?kind=container",
  );
});
