// 계획 187: VM 하드웨어 탭의 USB 장치(연결 상태·추가·삭제·권한)와 노드의 USB 장치 목록.
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { useState } from "react";

import type { Node, Vm } from "@/api/types";
import { builtinPrivileges } from "@/auth/permissions";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import NodeUsbSection from "@/usb/NodeUsbSection";
import { findDevice, refTo, type UsbDevice } from "@/usb/usb";
import VmUsbSection from "@/usb/VmUsbSection";

const device = (port: string, extra: Partial<UsbDevice> = {}): UsbDevice => ({
  port,
  vendor_id: "0529",
  product_id: "0001",
  product: "HASP",
  speed: "12",
  class: "other",
  ...extra,
});
const KEY = device("1-1", { serial: "A1" });
const PLAIN = device("1-2", { manufacturer: "Aladdin", vendor_id: "0530" });
const KEYBOARD = device("1-3", { product: "Keyboard", blocked: "console" });
const node = (id: string, name: string, usb: UsbDevice[]): Node => ({
  ...NODE,
  id,
  name,
  status: { ...NODE.status, features: ["usb-redirect"], usb },
});
const A = node("n1", "node-a", [PLAIN]);
const B = node("n2", "node-b", [KEY, KEYBOARD]);
const REF = { node: "n2", vendor_id: "0529", product_id: "0001", serial: "A1" };

function web(usb: Vm["spec"]["usb"], status: Vm["status"]["usb"] = []) {
  const base = vm("web", "running");
  return vm("web", "running", {
    spec: { ...base.spec, usb },
    status: { ...base.status, node: "n1", usb: status },
  });
}

function open(v: Vm, principal = ADMIN) {
  mockLists({ node: [A, B], vm: [v] });
  const sent: { spec: Vm["spec"] }[] = [];
  server.use(
    http.put(apiUrl("/vms/:key"), async ({ request }) => {
      sent.push((await request.json()) as { spec: Vm["spec"] });
      return HttpResponse.json(v);
    }),
  );
  const page = renderPage(<VmUsbSection vm={v} />, { as: principal });
  return { sent, ...page };
}

it("points at a device by its serial number only when that is unique", () => {
  expect(refTo(B, KEY)).toEqual(REF);
  expect(refTo(A, PLAIN)).toEqual({
    node: "n1",
    vendor_id: "0530",
    product_id: "0001",
    port: "1-2",
  });
  const twin = device("1-7", { serial: "A1" });
  expect(findDevice(REF, [KEY, twin])).toBeUndefined();
  expect(refTo(node("n3", "c", [KEY, twin]), KEY).port).toBe("1-1");
});

it("adds a device of any node to the VM", async () => {
  const { sent, container } = open(web([]));
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Add a USB device" }));
  const list = await screen.findByRole("radiogroup", { name: "Device to add" });
  const radios = within(list).getAllByRole("radio");
  expect(radios).toHaveLength(3);
  expect(within(list).getByRole("radio", { name: /Keyboard or mouse of the node/ })).toBeDisabled();
  await expectNoAxeViolations(container);
  await user.click(within(list).getByRole("radio", { name: /HASP.*node-b.*A1/ }));
  await user.click(screen.getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.spec.usb).toEqual([REF]);
  expect(sent[0]!.spec.memory_mib).toBe(2048);
});

it("shows why a device is not connected and removes it", async () => {
  const { sent } = open(web([REF], [{ state: "missing", reason: "the device is not plugged in" }]));
  const user = userEvent.setup();
  expect(await screen.findByText("Not plugged in")).toBeInTheDocument();
  expect(screen.getByText("Not connected to the node")).toBeInTheDocument();
  expect(screen.getByText("Over the network")).toBeInTheDocument();
  await user.click(await screen.findByRole("button", { name: "Remove HASP" }));
  await user.click(await screen.findByRole("button", { name: "Remove" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.spec.usb).toEqual([]);
});

it("hides the add button without usb.use but still lets the device be removed", async () => {
  open(web([REF]), { ...ADMIN, role: "operator" });
  expect(await screen.findByRole("button", { name: /^Remove/ })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add a USB device" })).not.toBeInTheDocument();
});

it("lists the devices of a node with their VM or why they cannot be used", async () => {
  const v = web([REF]);
  mockLists({ node: [A, B], vm: [v] });
  renderPage(<NodeUsbSection node={B} />, { as: ADMIN });
  expect(await screen.findByRole("link", { name: "web" })).toHaveAttribute("href", "/vms/web");
  expect(screen.getByText("Keyboard or mouse of the node")).toBeInTheDocument();
});

it("removes the chosen device even when the list changed meanwhile (Q-1997)", async () => {
  const second = refTo(A, PLAIN);
  const initial = web([REF, second]);
  mockLists({ node: [A, B], vm: [initial] });
  const sent: { spec: Vm["spec"] }[] = [];
  server.use(
    http.put(apiUrl("/vms/:key"), async ({ request }) => {
      sent.push((await request.json()) as { spec: Vm["spec"] });
      return HttpResponse.json(initial);
    }),
  );
  let refresh!: (v: Vm) => void;
  function Show() {
    const [v, set] = useState(initial);
    refresh = set;
    return <VmUsbSection vm={v} />;
  }
  renderPage(<Show />, { as: ADMIN });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Remove HASP" }));
  const usb = [{ ...second }, { ...REF }];
  act(() => refresh({ ...initial, revision: 9, spec: { ...initial.spec, usb } }));
  await user.click(await screen.findByRole("button", { name: "Remove" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.spec.usb).toEqual([second]);
});

it("counts the USB media of Windows on Arm in the room for devices (Q-1995)", async () => {
  const arm = (cdroms: Vm["spec"]["cdroms"]) => {
    const v = web([]);
    return { ...v, spec: { ...v.spec, machine: "virt", guest_os: "windows", cdroms } } as Vm;
  };
  open(arm([{ iso: "win11.iso" }, { iso: "virtio.iso" }]));
  expect(await screen.findByRole("button", { name: "Add a USB device" })).toBeDisabled();
  expect(
    screen.getByText(
      "The CDs, cloud-init and guest tools of this VM use its USB ports, so it can have no USB devices.",
    ),
  ).toBeInTheDocument();
});

it("needs usb.use on the folder of the VM to add, like the server (Q-1998)", async () => {
  const v = web([REF]);
  const operator = builtinPrivileges("operator");
  const mine = (contents: readonly string[]) =>
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: operator,
        root_contents: contents,
        folders: {},
        contents: {},
        objects: [{ kind: "vm", id: v.id, privileges: [...operator, "usb.use"] }],
      }),
    );
  server.use(mine(operator));
  const first = open(v, { ...ADMIN, role: "viewer" });
  expect(await screen.findByRole("button", { name: /^Remove/ })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add a USB device" })).not.toBeInTheDocument();
  first.unmount();
  server.use(mine([...operator, "usb.use"]));
  open(v, { ...ADMIN, role: "viewer" });
  expect(await screen.findByRole("button", { name: "Add a USB device" })).toBeInTheDocument();
});
