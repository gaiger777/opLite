// 계획 116: 이미지 화면의 디스크 이미지 보기 — 이미지 볼륨만, 저장 위치, 만든 VM, [VM 만들기], 이미지 저장소, 카탈로그 감추기
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { ImagesPage } from "@/images/ImagesPage";
import { isoVolume, NODE, pool, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const nas = pool("nas", { backend: { kind: "nfs", server: "nas.lan", export: "/srv" } });
const image = (name: string, p: string) => ({
  ...volume(name, p),
  labels: { "orbivisor.io/role": "image" },
});
const copy = { ...volume("web-root", "nas"), labels: { "orbivisor.io/image": "ubuntu" } };

function mock() {
  mockLists({
    volume: [
      image("ubuntu", "nas"),
      image("debian", "local"),
      volume("data", "local"),
      copy,
      isoVolume("alpine", "local"),
    ],
    vm: [
      vm("web", "stopped", {
        spec: { ...vm("web", "stopped").spec, disks: [{ volume: "web-root", bus: "virtio-blk" }] },
      }),
    ],
    node: [NODE],
    "storage-pool": [pool("local"), nas],
  });
}

it("lists only image volumes with where they live and the VMs made from them", async () => {
  mock();
  const { router } = renderPage(<ImagesPage />, { path: "/images", url: "/images" });
  const table = await screen.findByRole("table", { name: "Images" });
  await within(table).findByText("ubuntu");
  expect(within(table).queryByText("data")).not.toBeInTheDocument();
  expect(within(table).queryByText("alpine")).not.toBeInTheDocument();
  const ubuntu = within(table).getByText("ubuntu").closest("tr")!;
  expect(ubuntu).toHaveTextContent("Shared — every node");
  expect(within(ubuntu).getByRole("link", { name: "web" })).toHaveAttribute("href", "/vms/web");
  const debian = within(table).getByText("debian").closest("tr")!;
  expect(debian).toHaveTextContent("Only on");
  // 이미지 저장소: 정하지 않았으면 공유 파일 풀을 추천한다
  const store = document.querySelector<HTMLElement>("[data-image-store]")!;
  expect(store).toHaveTextContent("Image store: nas · recommended (not set)");
  // 보기 셋
  const views = screen.getByRole("navigation", { name: "Views of this page" });
  expect(
    within(views)
      .getAllByRole("link")
      .map((l) => l.textContent),
  ).toEqual(["Disk images", "ISO", "Catalog"]);
  await userEvent.click(within(ubuntu).getByRole("button", { name: /Create VM/ }));
  expect(router.state.location.pathname).toBe("/vms/-new");
  expect(router.state.location.search).toBe("?purpose=image&image=ubuntu");
});

it("hides the catalog view when the catalog is unreachable", async () => {
  mock();
  server.use(
    http.get(apiUrl("/image-catalog/reachability"), () =>
      HttpResponse.json({ reachable: false, offline: false }),
    ),
  );
  renderPage(<ImagesPage />, { path: "/images", url: "/images" });
  expect(await screen.findByText(/does not reach the internet catalog/)).toBeInTheDocument();
  const views = screen.getByRole("navigation", { name: "Views of this page" });
  expect(
    within(views)
      .getAllByRole("link")
      .map((l) => l.textContent),
  ).toEqual(["Disk images", "ISO"]);
});
