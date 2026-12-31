// YAML을 화면에서 적용하기(사용자 2026-12-31): 현재 설정을 불러오거나 파일을 열거나 직접 쓰고, 변경 내용을 확인한 뒤 적용한다
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { useState } from "react";
import { toast } from "sonner";

import * as declarativeApi from "@/declarative/api";
import { ApplySetPage } from "@/declarative/ApplySetPage";
import { ApplySetsPage } from "@/declarative/ApplySetsPage";
import { ApplyYamlDialog } from "@/declarative/ApplyYamlDialog";
import { ExportLiveDialog } from "@/declarative/ExportLiveDialog";
import { expectNoAxeViolations } from "@/test/axe";
import { applySet, DRIFTED, LIVE_MANIFESTS, plan, SET_ID } from "@/test/declarative";
import { task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => toast.dismiss());

type Body = Record<string, unknown> & { documents?: Record<string, unknown>[] };

function mockApply(view = plan()) {
  const planned: Body[] = [];
  const applied: Body[] = [];
  mockLists({});
  server.use(
    http.get(apiUrl("/manifests"), () =>
      HttpResponse.json({ revision: 9, documents: LIVE_MANIFESTS }),
    ),
    http.get(apiUrl("/apply-sets"), () => HttpResponse.json({ revision: 1, items: [DRIFTED] })),
    http.get(apiUrl("/apply-sets/:key"), () => HttpResponse.json(DRIFTED)),
    http.post(apiUrl("/apply"), async ({ request }) => {
      const body = (await request.json()) as Body;
      if (new URL(request.url).searchParams.get("dry_run") === "true") {
        planned.push(body);
        return HttpResponse.json(view);
      }
      applied.push(body);
      return HttpResponse.json({ task: task("t-apply", "apply", "tier") }, { status: 202 });
    }),
  );
  return { planned, applied };
}

const editor = (dialog: HTMLElement) => within(dialog).getByRole("textbox", { name: "YAML" });
const button = (dialog: HTMLElement, name: string | RegExp) =>
  within(dialog).getByRole("button", { name });

async function openNew() {
  const user = userEvent.setup();
  renderPage(<ApplySetsPage />, { path: "/apply-sets" });
  await user.click(await screen.findByRole("button", { name: "Apply YAML" }));
  return { user, dialog: await screen.findByRole("dialog", { name: "Apply YAML" }) };
}

it("loads current settings, shows what changes and applies exactly that plan", async () => {
  const { planned, applied } = mockApply();
  const { user, dialog } = await openNew();
  await expectNoAxeViolations(dialog);
  // 빈 채로는 넘어가지 않고 무엇이 빠졌는지 알린다.
  await user.click(button(dialog, "Next: review changes"));
  expect(within(dialog).getByText("This is required.")).toBeVisible();
  expect(within(dialog).getByText("There is no resource to apply.")).toBeVisible();
  await user.type(within(dialog).getByLabelText("Set name"), "tier");

  await user.click(button(dialog, "Load current settings"));
  await user.type(await within(dialog).findByLabelText("Search by name or folder"), "web");
  const list = within(dialog).getByRole("list", { name: "Resources in the current settings" });
  await user.click(within(list).getAllByRole("checkbox")[0]!);
  await expectNoAxeViolations(dialog);
  await user.click(button(dialog, "Add 1"));
  const text = (editor(dialog) as HTMLTextAreaElement).value;
  expect(text).toMatch(/^---\napiVersion: orbivisor.io\/v1\nkind: Vm\n/);
  // 다른 세트의 표시는 옮겨 적지 않는다.
  expect(text).not.toContain("orbivisor.io/apply-set");
  expect(within(dialog).getByText("1 resource")).toBeVisible();

  await user.click(button(dialog, "Next: review changes"));
  await waitFor(() => expect(planned).toHaveLength(1));
  expect(planned[0]).toMatchObject({ apply_set: "tier" });
  expect(planned[0]).not.toHaveProperty("prune");
  expect(planned[0]!.documents).toMatchObject([{ kind: "Vm", metadata: { name: "web" } }]);
  expect(await within(dialog).findByText(/memory_mib/)).toBeVisible();
  expect(applied).toEqual([]);
  await expectNoAxeViolations(dialog);
  await user.click(button(dialog, "Apply"));
  await waitFor(() => expect(applied).toEqual([{ plan: plan().plan }]));
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
});

it("opens files, points at the line with an error and asks for secrets without writing them", async () => {
  const { planned } = mockApply();
  const { user, dialog } = await openNew();
  await user.type(within(dialog).getByLabelText("Set name"), "tier");
  const file = (name: string, text: string) => new File([text], name, { type: "text/plain" });
  await user.upload(within(dialog).getByLabelText("Open files", { selector: "input" }), [
    file("b.json", '{"kind": "Network", "metadata": {"name": "lan"}, "spec": {"bridge": "br0"}}'),
    file(
      "a.yaml",
      "kind: Vm\nmetadata: {name: db}\nspec:\n  memory_mib: 4Gi\n  cloud_init: {password: {secretFrom: {env: DB_PW}}}\n",
    ),
  ]);
  expect(await within(dialog).findByText("2 resources")).toBeVisible();
  const secret = within(dialog).getByLabelText("VM db · spec.cloud_init.password");
  expect(secret).toHaveAttribute("type", "password");
  expect(within(dialog).getByText("Name in the file: DB_PW")).toBeVisible();
  await user.click(button(dialog, "Next: review changes"));
  expect(planned).toEqual([]);
  await user.type(secret, "pw-1");
  await user.type(editor(dialog), "\nbroken: [[");
  expect(await within(dialog).findByText(/^Line \d+: YAML syntax error/)).toBeVisible();
  await user.type(editor(dialog), "{Backspace>10/}");
  await user.click(button(dialog, "Next: review changes"));
  await waitFor(() => expect(planned).toHaveLength(1));
  expect(planned[0]!.documents).toMatchObject([
    { kind: "Vm", spec: { memory_mib: 4096, cloud_init: { password: "pw-1" } } },
    { kind: "Network", spec: { bridge: "br0" } },
  ]);
  await user.click(button(dialog, "Back"));
  expect((editor(dialog) as HTMLTextAreaElement).value).not.toContain("pw-1");
});

it("edits a set, and deletes what was taken out only when asked", async () => {
  const { planned } = mockApply(
    plan({ summary: { create: 0, update: 0, delete: 1, unchanged: 1, blocked: 0 } }),
  );
  const user = userEvent.setup();
  renderPage(<ApplySetPage />, { path: "/apply-sets/:name", url: "/apply-sets/web-prod" });
  await user.click(await screen.findByRole("button", { name: "Edit YAML" }));
  const dialog = await screen.findByRole("dialog", { name: "web-prod: edit YAML" });
  const text = (editor(dialog) as HTMLTextAreaElement).value;
  // 저장한 비밀은 값이 아니라 "저장된 값 유지"로
  expect(text).toContain("secretRef: Vm/web/cloud_init/password");
  await user.clear(editor(dialog));
  await user.click(editor(dialog));
  await user.paste(text.slice(0, text.indexOf("---", 4)));
  await user.click(button(dialog, "Next: review changes"));
  const prune = await within(dialog).findByRole("checkbox", {
    name: "Delete 1 resource that is not in the YAML",
  });
  expect(prune).not.toBeChecked();
  expect(within(dialog).getByText(/They stay as they are unless you select this/)).toBeVisible();
  await user.click(prune);
  await waitFor(() => expect(planned.at(-1)).toMatchObject({ prune: true }));
  expect(planned.at(-1)).not.toHaveProperty("prune_data");
  expect(planned.at(-1)!.documents).toHaveLength(1);
  await user.click(within(dialog).getByRole("checkbox", { name: /^Also delete VMs, volumes/ }));
  await waitFor(() => expect(planned.at(-1)).toMatchObject({ prune: true, prune_data: true }));
  expect(await within(dialog).findByRole("button", { name: "Apply with deletions" })).toBeEnabled();
});

it("restores the saved file values after a review", async () => {
  const { planned, applied } = mockApply();
  const user = userEvent.setup();
  renderPage(<ApplySetPage />, { path: "/apply-sets/:name", url: "/apply-sets/web-prod" });
  await user.click(await screen.findByRole("button", { name: "Restore file values" }));
  const dialog = await screen.findByRole("dialog", { name: "web-prod: restore the file values" });
  await waitFor(() => expect(planned).toHaveLength(1));
  expect(planned[0]).toMatchObject({
    apply_set: "web-prod",
    documents: [
      {
        kind: "Vm",
        spec: { cloud_init: { password: { secretRef: "Vm/web/cloud_init/password" } } },
      },
      { kind: "Network", metadata: { name: "lan" } },
    ],
  });
  await waitFor(() => expect(button(dialog, "Apply")).toBeEnabled());
  await user.click(button(dialog, "Apply"));
  await waitFor(() => expect(applied).toHaveLength(1));
});

it("tells which document has no name instead of failing, and clears an old file error", async () => {
  mockApply();
  const user = userEvent.setup();
  renderPage(<ApplySetPage />, { path: "/apply-sets/:name", url: "/apply-sets/web-prod" });
  await user.click(await screen.findByRole("button", { name: "Edit YAML" }));
  const dialog = await screen.findByRole("dialog", { name: "web-prod: edit YAML" });
  await user.upload(
    within(dialog).getByLabelText("Open files", { selector: "input" }),
    new File(["{"], "bad.json", { type: "application/json" }),
  );
  expect(await within(dialog).findByText(/bad|JSON/)).toBeVisible();
  await user.clear(editor(dialog));
  await user.click(editor(dialog));
  await user.paste("kind: Vm\nmetadata:\nname: web\n");
  const problem = "Document 1 (Vm) has no name. Indent name under metadata.";
  expect(await within(dialog).findByText(problem)).toBeVisible();
  await user.click(button(dialog, "Next: review changes"));
  expect(within(dialog).getByText(problem)).toBeVisible();
  // 고치던 글이 있으면 묻고 닫는다.
  await user.keyboard("{Escape}");
  expect(await screen.findByRole("alertdialog")).toBeVisible();
});

it("never shows the plan of the set that was open before", async () => {
  const { planned } = mockApply();
  let answer = () => {};
  const wait = new Promise<void>((done) => (answer = done));
  server.use(
    http.post(apiUrl("/apply"), async ({ request }) => {
      planned.push((await request.json()) as Body);
      await wait;
      return HttpResponse.json(plan());
    }),
  );
  function Two() {
    const [name, setName] = useState("a");
    return (
      <>
        <button onClick={() => setName("b")}>switch</button>
        <ApplyYamlDialog key={name} set={applySet(name)} restore onClose={() => {}} />
      </>
    );
  }
  renderPage(<Two />, { path: "/apply-sets" });
  await waitFor(() => expect(planned.map((b) => b.apply_set)).toEqual(["a"]));
  fireEvent.click(screen.getByText("switch"));
  await waitFor(() => expect(planned.map((b) => b.apply_set)).toEqual(["a", "b"]));
  answer();
});

it("deletes a set without its resources, and tells viewers why they cannot change it", async () => {
  mockApply();
  let gone = "";
  server.use(
    http.delete(apiUrl("/apply-sets/:key"), ({ params }) => {
      gone = String(params.key);
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  const { unmount } = renderPage(<ApplySetPage />, {
    path: "/apply-sets/:name",
    url: "/apply-sets/web-prod",
  });
  await user.click(await screen.findByRole("button", { name: /^Actions|^More/ }));
  await user.click(await screen.findByRole("menuitem", { name: "Delete set" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Delete the set web-prod?" });
  expect(confirm).toHaveTextContent("The resources are not deleted");
  await user.click(within(confirm).getByRole("button", { name: /^Delete/ }));
  await waitFor(() => expect(gone).toBe(SET_ID));
  unmount();

  server.use(
    http.get(apiUrl("/apply-sets"), () =>
      HttpResponse.json({ revision: 1, items: [applySet("infra")] }),
    ),
  );
  renderPage(<ApplySetsPage />, { path: "/apply-sets", as: { ...ADMIN, role: "viewer" } });
  expect(await screen.findByRole("button", { name: "Apply YAML" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
});

it("tells folders apart by tree and path when something is taken out", async () => {
  mockApply();
  const folder = (id: string, name: string, kind: string, parent?: string) => ({
    kind: "folder" as const,
    id: `019a0f3c-0000-7000-8073-0000000001${id}`,
    name,
    revision: 1,
    declared: { metadata: parent ? { folder: parent } : {}, spec: { kind } },
  });
  const set = applySet("folders", {
    objects: [
      folder("01", "web", "vm", "/a"),
      folder("02", "web", "vm", "/b"),
      folder("03", "web", "network", "/a"),
    ],
  });
  server.use(http.get(apiUrl("/apply-sets/:key"), () => HttpResponse.json(set)));
  const user = userEvent.setup();
  renderPage(<ApplySetPage />, { path: "/apply-sets/:name", url: "/apply-sets/folders" });
  await user.click(await screen.findByRole("button", { name: "Edit YAML" }));
  const dialog = await screen.findByRole("dialog", { name: "folders: edit YAML" });
  const text = (editor(dialog) as HTMLTextAreaElement).value;
  await user.clear(editor(dialog));
  await user.click(editor(dialog));
  await user.paste(text.slice(0, text.indexOf("---", 4)));
  await user.click(button(dialog, "Next: review changes"));
  expect(
    await within(dialog).findByRole("checkbox", {
      name: "Delete 2 resources that are not in the YAML",
    }),
  ).toBeVisible();
});

it("exports only the folder that was picked, says who manages what, and leaves that out of the file", async () => {
  mockApply();
  const folder = (kind: string) => ({
    apiVersion: "orbivisor.io/v1",
    kind: "Folder",
    metadata: { name: "prod" },
    spec: { kind },
  });
  const pool = {
    apiVersion: "orbivisor.io/v1",
    kind: "StoragePool",
    metadata: { name: "fast" },
    spec: {},
  };
  server.use(
    http.get(apiUrl("/manifests"), () =>
      HttpResponse.json({
        revision: 9,
        documents: [folder("vm"), folder("network"), pool],
        ids: ["f1", "f2", "p1"],
        owners: { p1: { "orbivisor.io/managed-by": "terraform" } },
      }),
    ),
  );
  const save = vi.spyOn(declarativeApi, "saveText").mockImplementation(() => undefined);
  const user = userEvent.setup();
  renderPage(<ExportLiveDialog onClose={() => undefined} />);
  const list = await screen.findByRole("list");
  expect(within(list).getAllByRole("listitem")[2]).toHaveTextContent("Managed by Terraform");
  await user.click(within(list).getAllByRole("checkbox")[0]!);
  await user.click(within(list).getAllByRole("checkbox")[2]!);
  await user.click(screen.getByRole("button", { name: /^Download 2/ }));
  await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
  const file = save.mock.calls[0]![1];
  expect(file.match(/^kind: /gm)).toHaveLength(2);
  expect(file).toContain("kind: vm");
  expect(file).not.toContain("terraform");
  save.mockRestore();
});
