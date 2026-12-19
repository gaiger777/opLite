import { act, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Principal } from "@/api/types";
import { NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { FOLLOW_MS, type VmLogKind, type VmLogResponse } from "@/vms/VmLogs";

const web = vm("web", "running");

/** 로그 응답. 종류마다 몇 번 물었는지 센다. */
function logs(answer: (kind: VmLogKind) => Partial<VmLogResponse>) {
  const asked: VmLogKind[] = [];
  server.use(
    http.get(apiUrl(`/vms/${web.id}/logs`), ({ request }) => {
      const kind = (new URL(request.url).searchParams.get("kind") ?? "qemu") as VmLogKind;
      asked.push(kind);
      return HttpResponse.json({
        kind,
        exists: true,
        text: "",
        size: 0,
        truncated: false,
        serial_port: true,
        ...answer(kind),
      } satisfies VmLogResponse);
    }),
  );
  return asked;
}

it("shows the QEMU log first and switches kinds", async () => {
  mockLists({ vm: [web], node: [NODE] });
  const asked = logs((kind) => ({ text: `${kind} line\n`, size: 10 }));
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=logs" });
  expect(await screen.findByText("qemu line")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Serial console (last run)" }));
  expect(await screen.findByText("serial_previous line")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Serial console (last run)" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(asked).toEqual(["qemu", "serial_previous"]);
});

it("says when the VM has no serial port or no log yet", async () => {
  mockLists({ vm: [web], node: [NODE] });
  logs((kind) => (kind === "serial" ? { exists: false, serial_port: false } : { exists: false }));
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=logs" });
  expect(await screen.findByText("No log yet.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Download" })).toBeDisabled();
  await userEvent.click(screen.getByRole("button", { name: "Serial console (this run)" }));
  expect(
    await screen.findByText(
      "This VM does not record its serial console: it has no serial port, or it is an encrypted or confidential VM.",
    ),
  ).toBeInTheDocument();
});

it("follows a running VM every two seconds", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    mockLists({ vm: [web], node: [NODE] });
    let n = 0;
    const asked = logs(() => ({ text: `line ${++n}\n` }));
    renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=logs" });
    expect(await screen.findByText("line 1")).toBeInTheDocument();
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await user.click(screen.getByRole("checkbox", { name: "Follow" }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(FOLLOW_MS + 100);
    });
    await waitFor(() => expect(asked.length).toBeGreaterThanOrEqual(2));
    expect(await screen.findByText(/line [2-9]/)).toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

it("has no follow switch for a stopped VM", async () => {
  const off = vm("off", "stopped");
  mockLists({ vm: [off], node: [NODE] });
  server.use(
    http.get(apiUrl(`/vms/${off.id}/logs`), () =>
      HttpResponse.json({
        kind: "qemu",
        exists: true,
        text: "qemu-system-aarch64: failed\n",
        size: 28,
        truncated: false,
        serial_port: true,
      } satisfies VmLogResponse),
    ),
  );
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/off?tab=logs" });
  expect(await screen.findByText("qemu-system-aarch64: failed")).toBeInTheDocument();
  expect(screen.queryByRole("checkbox", { name: "Follow" })).not.toBeInTheDocument();
});

it("downloads the text it received", async () => {
  mockLists({ vm: [web], node: [NODE] });
  logs(() => ({ text: "boot ok\n" }));
  const created = vi.fn<(blob: Blob) => string>(() => "blob:x");
  const revoked = vi.fn();
  Object.assign(URL, { createObjectURL: created, revokeObjectURL: revoked });
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=logs" });
  expect(await screen.findByText("boot ok")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Download" }));
  expect(click).toHaveBeenCalled();
  expect(await created.mock.calls[0]![0].text()).toBe("boot ok\n");
  expect(revoked).toHaveBeenCalledWith("blob:x");
  click.mockRestore();
});

it("shows serial text without terminal control codes but downloads it as received", async () => {
  mockLists({ vm: [web], node: [NODE] });
  const raw =
    "\x1b[2J\x1b[01;01H\x1b[=3hGNU GRUB  version 2.14\r\n\x1b[0m\x1b[30m\x1b[47mLinux virt\x1b]0;title\x07\x1bc ok\n";
  logs(() => ({ text: raw }));
  const created = vi.fn<(blob: Blob) => string>(() => "blob:x");
  Object.assign(URL, { createObjectURL: created, revokeObjectURL: vi.fn() });
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=logs" });
  const pre = await screen.findByText(/GNU GRUB/);
  expect(pre.textContent).toBe("GNU GRUB  version 2.14\nLinux virt ok\n");
  await userEvent.click(screen.getByRole("button", { name: "Download" }));
  expect(await created.mock.calls[0]![0].text()).toBe(raw);
  click.mockRestore();
});

it("hides the logs tab without the console privilege", async () => {
  const viewer: Principal = {
    user: "00000000-0000-0000-0000-000000000003",
    name: "viewer",
    role: "viewer",
  };
  mockLists({ vm: [web], node: [NODE] });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web", as: viewer });
  expect(await screen.findByRole("tab", { name: "Overview" })).toBeInTheDocument();
  expect(screen.queryByRole("tab", { name: "Logs" })).not.toBeInTheDocument();
});
