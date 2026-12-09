// 폴더 할당량 창의 GPU 칸(계획 94): GPU 노드가 있는 클러스터의 VM 폴더만, 풀마다 한 칸(지금 상한이 있는 풀 포함), 빈 칸은 상한 없음.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { QuotaDialog } from "@/folders/FolderDialogs";
import { gpuNode, gpuPool } from "@/gpu/use/fixtures";
import { folder, NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

it("sets a GPU limit per pool on a VM folder", async () => {
  const user = userEvent.setup();
  mockLists({ node: [gpuNode(NODE.id, NODE.name, 2)] });
  let body: unknown;
  server.use(
    http.get(apiUrl("/gpu-pools"), () =>
      HttpResponse.json({
        revision: 1,
        items: [gpuPool("a100"), gpuPool("l40s", { mode: "vgpu" })],
      }),
    ),
    http.patch(apiUrl("/folders/:id"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json({});
    }),
  );
  const ml = folder("ml", "vm", undefined, { quota: { vms: 3, gpus: { old: 2 } } });
  renderPage(<QuotaDialog folder={ml} onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog", { name: "Quota of ml" });
  // 지운 풀의 상한도 보인다
  expect(await within(dialog).findByLabelText("GPUs in pool old")).toHaveValue("2");
  await user.type(await within(dialog).findByLabelText("GPUs in pool a100"), "4");
  await user.type(within(dialog).getByLabelText("GPUs in pool l40s"), "x");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await within(dialog).findByText("Enter a whole number of 0 or more.")).toBeInTheDocument();
  await user.clear(within(dialog).getByLabelText("GPUs in pool l40s"));
  await user.clear(within(dialog).getByLabelText("GPUs in pool old"));
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(body).toEqual({ quota: { vms: 3, gpus: { a100: 4 } } }));
});

it("shows no GPU fields without GPU nodes", async () => {
  mockLists({ node: [NODE] });
  renderPage(<QuotaDialog folder={folder("ml")} onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog", { name: "Quota of ml" });
  expect(within(dialog).getByLabelText("vCPUs")).toBeInTheDocument();
  expect(within(dialog).queryByLabelText(/^GPUs in pool/)).not.toBeInTheDocument();
});
