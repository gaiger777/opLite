// USB 장치(계획 187)의 셈: 이름, VM이 가리키는 장치 찾기(서버 `VmUsb::find`·`VmUsb::of`와 같다).
import type { components } from "@/api/schema";
import type { Node, Vm } from "@/api/types";

export type UsbDevice = components["schemas"]["UsbDevice"];
export type VmUsb = components["schemas"]["VmUsb"];

/** 서버 `node::USB_REDIRECT` */
export const USB_FEATURE = "usb-redirect";
/** 서버 `usb::MAX_PER_VM` */
export const MAX_PER_VM = 2;

/** `a`가 가리키는 장치. 같은 번호·일련번호가 둘이면 어느 것인지 알 수 없어 없다고 본다. */
export function findDevice(want: VmUsb, devices: readonly UsbDevice[]): UsbDevice | undefined {
  const found = devices.filter(
    (d) =>
      d.vendor_id === want.vendor_id &&
      d.product_id === want.product_id &&
      (want.serial !== undefined ? d.serial === want.serial : d.port === want.port),
  );
  return found.length === 1 ? found[0] : undefined;
}

/** `device`를 가리키는 값: 그 노드에서 하나뿐인 일련번호면 일련번호, 아니면 포트 */
export function refTo(node: Node, device: UsbDevice): VmUsb {
  const id = { node: node.id, vendor_id: device.vendor_id, product_id: device.product_id };
  const bySerial = { ...id, serial: device.serial };
  return device.serial !== undefined && findDevice(bySerial, node.status.usb ?? []) === device
    ? bySerial
    : { ...id, port: device.port };
}

/** 장치를 쓰는 VM(템플릿은 쓰지 않는다) */
export function userOf(node: Node, device: UsbDevice, vms: readonly Vm[]): Vm | undefined {
  return vms.find(
    (v) =>
      !v.spec.template &&
      (v.spec.usb ?? []).some(
        (u) => u.node === node.id && findDevice(u, node.status.usb ?? []) === device,
      ),
  );
}

/** 제조사와 이름. 장치가 알리지 않았으면 undefined */
export function deviceName(d: UsbDevice | undefined): string | undefined {
  return [d?.manufacturer, d?.product].filter(Boolean).join(" ") || undefined;
}

/** 서버가 적는 연결 까닭(`VmUsbStatus.reason`) → `usb.reasons`의 키. 여기 없는 것은 그대로 보인다. */
export const REASONS: Partial<
  Record<string, "unplugged" | "offline" | "removed" | "unreachable" | "taken" | "held" | "module">
> = {
  "the device is not plugged in": "unplugged",
  "the node is offline": "offline",
  "the node was removed": "removed",
  "the node of the device does not answer": "unreachable",
  "another VM uses this device": "taken",
  "the guest has not released the device": "held",
  "the QEMU of the node cannot connect USB devices": "module",
};
