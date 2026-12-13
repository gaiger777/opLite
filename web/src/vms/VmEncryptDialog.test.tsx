import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { DISK_ENCRYPTION, type KeyProvider } from "@/encryption/model";
import { resetTasks } from "@/tasks/tasks";
import { NODE, snapshot, task, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmEncryptDialog } from "@/vms/VmEncryptDialog";
import { VmMenu } from "@/vms/VmMenu";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const READY = { ...NODE, status: { ...NODE.status, features: [DISK_ENCRYPTION] } };

function provider(name: string, isDefault = false): KeyProvider {
  return {
    id: `019a0f3c-0000-7000-8009-${name.padStart(12, "0").slice(-12)}`,
    name,
    revision: 1,
    labels: {},
    spec: { kind: { builtin: {} }, kek_id: `kek-${name}`, default: isDefault },
    status: {},
  };
}

function mockProviders(items = [provider("local", true), provider("kms")]) {
  server.use(http.get(apiUrl("/key-providers"), () => HttpResponse.json({ revision: 1, items })));
}

it("encrypts a stopped VM with the chosen key provider and tracks the task", async () => {
  const user = userEvent.setup();
  const web = vm("web", "stopped");
  mockLists({ vm: [web], node: [READY] });
  mockProviders();
  let body: unknown;
  server.use(
    http.post(apiUrl("/vms/:key/encrypt"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(task("t1", "vm-encrypt", web.id), { status: 202 });
    }),
  );
  const onClose = vi.fn();
  renderPage(<VmEncryptDialog vm={web} mode="encrypt" onClose={onClose} />);
  const dialog = await screen.findByRole("alertdialog", { name: "Encrypt web?" });
  expect(dialog).toHaveTextContent("new encrypted volume in the same pool");
  const select = await within(dialog).findByLabelText("Key provider");
  // 기본 공급자를 미리 고른다
  expect(select).toHaveValue("local");
  await user.selectOptions(select, "kms");
  await user.click(within(dialog).getByRole("button", { name: "Encrypt" }));
  await waitFor(() => expect(body).toEqual({ provider: "kms" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
});

it("blocks a running VM and a VM with snapshots", async () => {
  const running = vm("web", "running");
  const stopped = vm("db", "stopped");
  mockLists({ vm: [running, stopped], snapshot: [snapshot("s1", stopped, 1)], node: [READY] });
  mockProviders();
  const { unmount } = renderPage(
    <VmEncryptDialog vm={running} mode="encrypt" onClose={() => {}} />,
  );
  let dialog = await screen.findByRole("alertdialog", { name: "Encrypt web?" });
  expect(dialog).toHaveTextContent("Stop the VM first.");
  expect(within(dialog).getByRole("button", { name: "Encrypt" })).toBeDisabled();
  unmount();
  renderPage(<VmEncryptDialog vm={stopped} mode="decrypt" onClose={() => {}} />);
  dialog = await screen.findByRole("alertdialog", { name: "Remove encryption from db?" });
  expect(
    await within(dialog).findByText("Delete the VM's snapshot first (1)."),
  ).toBeInTheDocument();
  expect(within(dialog).getByRole("button", { name: "Remove encryption" })).toBeDisabled();
});

it("shows the server's refusal in the dialog", async () => {
  const user = userEvent.setup();
  const sealed = { ...vm("win", "stopped") };
  sealed.spec = { ...sealed.spec, encryption: { provider: "local" } };
  mockLists({ vm: [sealed], node: [READY] });
  server.use(
    http.post(apiUrl("/vms/:key/decrypt"), () =>
      HttpResponse.json(
        { code: "vtpm_encrypted", message: 'VM "win" has encrypted TPM state' },
        { status: 409 },
      ),
    ),
  );
  renderPage(<VmEncryptDialog vm={sealed} mode="decrypt" onClose={() => {}} />);
  const dialog = await screen.findByRole("alertdialog", { name: "Remove encryption from win?" });
  await user.click(within(dialog).getByRole("button", { name: "Remove encryption" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    'VM "win" has encrypted TPM state',
  );
});

it("offers Encrypt in a stopped VM's menu and Remove encryption for an encrypted one", async () => {
  const user = userEvent.setup();
  const web = vm("web", "stopped");
  const sealed = { ...vm("db", "running") };
  sealed.spec = { ...sealed.spec, encryption: { provider: "local" } };
  mockLists({ vm: [web, sealed], node: [READY] });
  mockProviders();
  renderPage(
    <>
      <VmMenu vm={web} />
      <VmMenu vm={sealed} />
    </>,
  );
  await user.click(await screen.findByRole("button", { name: "Actions for web" }));
  await user.click(await screen.findByRole("menuitem", { name: "Encrypt" }));
  expect(await screen.findByRole("alertdialog", { name: "Encrypt web?" })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  await user.click(screen.getByRole("button", { name: "Actions for db" }));
  // 켜진 VM은 막고 까닭을 보인다
  const item = await screen.findByRole("menuitem", { name: /Remove encryption/ });
  expect(item).toHaveAttribute("aria-disabled", "true");
  expect(item).toHaveTextContent("Stop the VM first.");
});
