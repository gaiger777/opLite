import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { ImagesPage } from "@/images/ImagesPage";
import { resetUploads } from "@/storage/upload";
import { resetTasks } from "@/tasks/tasks";
import { FakeXhr } from "@/test/fakeXhr";
import { installVm, isoVolume, NODE, pool, poolState, task, volume } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  resetTasks();
  vi.unstubAllGlobals();
  resetUploads();
});

const nas = pool("nas", { backend: { kind: "nfs", server: "nas.lan", export: "/srv/iso" } });
const here = { ...NODE, status: { ...NODE.status, pools: { nas: poolState("nas") } } };

it("lists ISO images with their pool, node and VMs", async () => {
  const downloading = isoVolume("ubuntu", "nas", { phase: "pending", allocated_bytes: null });
  mockLists({
    volume: [volume("root", "local"), isoVolume("alpine", "local"), downloading],
    vm: [installVm("web", "stopped")],
    node: [here],
    "storage-pool": [pool("local"), nas],
    task: [
      {
        ...task("t-dl", "volume-download", downloading.id),
        status: {
          state: "running",
          error: null,
          progress: { stage: "downloading", done_bytes: 1024 ** 3, total_bytes: 2 * 1024 ** 3 },
        },
      },
    ],
  });
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=iso" });
  const table = await screen.findByRole("table", { name: "Images" });
  // 디스크 볼륨은 보이지 않는다.
  await within(table).findByText("alpine");
  expect(within(table).queryByText("root")).not.toBeInTheDocument();
  const alpine = within(table).getByText("alpine").closest("tr")!;
  expect(alpine).toHaveTextContent("600 MiB");
  // 노드 로컬 풀의 ISO는 그 노드를 보인다.
  expect(alpine).toHaveTextContent("node-a");
  expect(within(alpine).getByRole("link", { name: "web" })).toHaveAttribute("href", "/vms/web");
  expect(await rowMenuItem("alpine", "Delete")).toHaveAccessibleDescription(
    "Eject it from the VMs first.",
  );
  await userEvent.keyboard("{Escape}");
  const ubuntu = within(table).getByText("ubuntu").closest("tr")!;
  expect(await within(ubuntu).findByText("Downloading 50% (1.0/2.0 GiB)")).toBeInTheDocument();
  expect(within(ubuntu).getByRole("progressbar", { name: "Download of ubuntu" })).toHaveAttribute(
    "value",
    String(1024 ** 3),
  );
});

it("downloads an ISO into a directory or NFS pool", async () => {
  const fast = pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } });
  mockLists({
    volume: [isoVolume("alpine", "local")],
    node: [
      {
        ...here,
        status: { ...here.status, pools: { ...here.status.pools, fast: poolState("fast") } },
      },
    ],
    "storage-pool": [pool("local"), nas, fast],
  });
  let body: unknown;
  server.use(
    http.post(apiUrl("/volumes/download"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "volume-download", "v9"), { status: 202 });
    }),
  );
  const { container } = renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=iso" });
  const user = userEvent.setup();
  // 주 단추는 "ISO 올리기", URL에서 받기는 붙은 화살표 메뉴에 있다 — 둘 다 한 카드
  await user.click(await screen.findByRole("button", { name: "Other ways besides Upload ISO" }));
  await user.click(await screen.findByRole("menuitem", { name: "Download from URL" }));
  const card = await screen.findByRole("form", { name: "Add an ISO image" });
  await expectNoAxeViolations(container);
  // 블록 풀에는 ISO를 두지 않는다.
  await user.click(within(card).getByRole("button", { name: /^Storage pool/ }));
  const pools = within(within(card).getByLabelText("Storage pool")).getAllByRole("option");
  expect(pools.map((o) => o.textContent)).toEqual(["local", "nas"]);
  expect(within(card).queryByRole("button", { name: /^File format/ })).not.toBeInTheDocument();

  await user.type(within(card).getByLabelText("Or download from URL"), "ftp://mirror/alpine.iso");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Enter an http or https URL.");
  await user.clear(within(card).getByLabelText("Or download from URL"));
  await user.type(within(card).getByLabelText("Or download from URL"), "https://mirror/alpine.iso");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "A volume with this name already exists.",
  );
  await user.click(within(card).getByRole("button", { name: /^SHA-256/ }));
  await user.type(within(card).getByLabelText("SHA-256 (optional)"), "abc");
  await user.clear(within(card).getByLabelText("Or download from URL"));
  await user.type(
    within(card).getByLabelText("Or download from URL"),
    "https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/x86_64/alpine-virt-3.20.3-x86_64.iso",
  );
  // URL 끝에서 이름을 제안한다.
  expect(within(card).getByLabelText("Name")).toHaveValue("alpine-virt-3-20-3-x86-64");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Use 64 hex digits.");
  await user.clear(within(card).getByLabelText("SHA-256 (optional)"));
  await user.type(within(card).getByLabelText("SHA-256 (optional)"), "AB".repeat(32));
  await user.click(within(card).getByRole("button", { name: /^Storage pool/ }));
  await user.selectOptions(within(card).getByLabelText("Storage pool"), "nas");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByText("Download volume alpine-virt-3-20-3-x86-64")).toBeInTheDocument();
  expect(body).toEqual({
    name: "alpine-virt-3-20-3-x86-64",
    pool: "nas",
    url: "https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/x86_64/alpine-virt-3.20.3-x86_64.iso",
    sha256: "ab".repeat(32),
    content: "iso",
  });
}, 20_000);

it("uploads an ISO as raw with the iso content", async () => {
  vi.stubGlobal("XMLHttpRequest", FakeXhr);
  mockLists({ node: [here], "storage-pool": [pool("local"), nas] });
  let checked: URLSearchParams | undefined;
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
    http.post(apiUrl("/volumes/import/check"), ({ request }) => {
      checked = new URL(request.url).searchParams;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=iso&create=1" });
  const user = userEvent.setup();
  // ?create=1이 같은 카드를 연다
  const card = await screen.findByRole("form", { name: "Add an ISO image" });
  const file = within(card).getByLabelText("Image file");
  expect(file).toHaveAttribute("accept", ".iso");
  await user.upload(file, new File(["iso"], "Alpine Virt.iso"));
  expect(within(card).getByLabelText("Name")).toHaveValue("alpine-virt");
  // 접속한 노드에서 쓸 수 있는 ISO 풀은 nas 하나 — 자동
  expect(
    within(card).getByRole("button", {
      name: "Storage pool: nas (auto: The pool with the most free space)",
    }),
  ).toBeInTheDocument();
  expect(within(card).queryByRole("button", { name: /^Format/ })).not.toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await vi.waitFor(() => expect(FakeXhr.last).toBeDefined());
  expect(FakeXhr.last!.url).toContain(
    "/volumes/import?name=alpine-virt&pool=nas&format=raw&source_format=raw&content=iso",
  );
  await waitFor(() => expect(checked?.get("content")).toBe("iso"));
});

it("explains an empty ISO library with upload and download buttons and more help", async () => {
  mockLists({ node: [NODE], volume: [volume("disk0", "local")] });
  renderPage(<ImagesPage />, { path: "/images", url: "/images?tab=iso" });
  expect(await screen.findByText("No ISO images.")).toBeVisible();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Learn more" })).toBeInTheDocument();
  // 올리기 단추는 비었어도 화면 머리에 하나만 있다(빈 상태 판에는 없다)
  await userEvent.click(screen.getByRole("button", { name: "Upload ISO" }));
  expect(await screen.findByRole("form", { name: "Add an ISO image" })).toBeInTheDocument();
});
