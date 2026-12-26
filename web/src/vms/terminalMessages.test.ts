import { keyMessages, sizeMessage } from "@/vms/terminalMessages";

it("frames keys as UTF-8 with their length", () => {
  expect(keyMessages("ls\r")).toEqual([new Uint8Array([0, 0, 3, 0x6c, 0x73, 0x0d])]);
  expect(keyMessages("가")).toEqual([new Uint8Array([0, 0, 3, 0xea, 0xb0, 0x80])]);
  const long = keyMessages("a".repeat(65_536));
  expect(long.map((m) => m.length)).toEqual([3 + 65_535, 3 + 1]);
});

it("keeps the size within what the node accepts", () => {
  expect(sizeMessage(132, 43)).toEqual(new Uint8Array([1, 0, 132, 0, 43]));
  expect(sizeMessage(5000, 0)).toEqual(new Uint8Array([1, 3, 232, 0, 1]));
});
