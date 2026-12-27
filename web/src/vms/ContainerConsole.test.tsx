import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { vm } from "@/test/fixtures";
import ContainerConsole from "@/vms/ContainerConsole";
import { keyMessages, sizeMessage } from "@/vms/terminalMessages";

// vi.mock은 파일 맨 위로 올라가므로 가짜 클래스도 함께 올린다.
const { FakeTerminal, terminals } = vi.hoisted(() => {
  const terminals: InstanceType<typeof FakeTerminal>[] = [];
  class FakeTerminal {
    cols = 80;
    rows = 24;
    written: Uint8Array[] = [];
    disposed = false;
    data: (data: string) => void = () => {};
    resized: (size: { cols: number; rows: number }) => void = () => {};
    constructor(readonly options: { disableStdin?: boolean }) {
      terminals.push(this);
    }
    loadAddon() {}
    open() {}
    focus() {}
    onData(f: (data: string) => void) {
      this.data = f;
    }
    onResize(f: (size: { cols: number; rows: number }) => void) {
      this.resized = f;
    }
    write(data: Uint8Array) {
      this.written.push(data);
    }
    paste(text: string) {
      this.data(text);
    }
    dispose() {
      this.disposed = true;
    }
  }
  return { FakeTerminal, terminals };
});
vi.mock("@xterm/xterm", () => ({ Terminal: FakeTerminal }));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
  },
}));

class FakeSocket extends EventTarget {
  static OPEN = 1;
  static all: FakeSocket[] = [];
  readyState = 0;
  binaryType = "";
  sent: Uint8Array[] = [];
  constructor(readonly url: string) {
    super();
    FakeSocket.all.push(this);
  }
  open() {
    this.readyState = 1;
    this.dispatchEvent(new Event("open"));
  }
  send(data: Uint8Array) {
    this.sent.push(data);
  }
  close() {
    this.readyState = 3;
  }
}

beforeEach(() => {
  terminals.length = 0;
  FakeSocket.all = [];
  vi.stubGlobal("WebSocket", FakeSocket);
});
afterEach(() => vi.unstubAllGlobals());

const ct = () => {
  const it = vm("ct", "running");
  it.spec.container = {};
  return it;
};

it("shows the output, tells the size and sends the keys", async () => {
  const it = ct();
  render(<ContainerConsole vm={it} />);
  const [socket, terminal] = [FakeSocket.all[0]!, terminals[0]!];
  expect(socket.url).toBe(`ws://${window.location.host}/api/v1/vms/${it.id}/console`);
  expect(socket.binaryType).toBe("arraybuffer");
  act(() => socket.open());
  expect(screen.getByRole("status")).toHaveTextContent("Connected");
  expect(socket.sent).toEqual([sizeMessage(80, 24)]);
  const output = new Uint8Array([0x68, 0x69]);
  socket.dispatchEvent(new MessageEvent("message", { data: output.buffer }));
  expect(terminal.written).toEqual([output]);

  fireEvent.keyDown(screen.getByRole("region", { name: "Container terminal" }), { key: "l" });
  terminal.data("l");
  terminal.resized({ cols: 100, rows: 30 });
  expect(socket.sent.slice(1)).toEqual([...keyMessages("l"), sizeMessage(100, 30)]);
});

// 지난 출력에 든 물음(커서 자리 등)에 터미널이 스스로 답한 것이 로그인 화면에 글자로 들어가지 않게 한다.
it("does not send what the terminal says by itself before the user types", () => {
  render(<ContainerConsole vm={ct()} />);
  act(() => FakeSocket.all[0]!.open());
  terminals[0]!.data("\x1b[1;1R");
  expect(FakeSocket.all[0]!.sent).toHaveLength(1);
});

it("types the clipboard", async () => {
  const user = userEvent.setup();
  vi.spyOn(navigator.clipboard, "readText").mockResolvedValue("uptime\r");
  render(<ContainerConsole vm={ct()} />);
  act(() => FakeSocket.all[0]!.open());
  await user.click(screen.getByRole("button", { name: "Type clipboard" }));
  await vi.waitFor(() => expect(FakeSocket.all[0]!.sent.slice(1)).toEqual(keyMessages("uptime\r")));
});

it("reconnects after a disconnect", async () => {
  const { unmount } = render(<ContainerConsole vm={ct()} />);
  act(() => {
    FakeSocket.all[0]!.dispatchEvent(new Event("close"));
  });
  await userEvent.click(screen.getByRole("button", { name: "Reconnect" }));
  expect(FakeSocket.all).toHaveLength(2);
  expect(terminals[0]!.disposed).toBe(true);
  // 앞 연결이 뒤늦게 알려도 새 연결의 상태를 바꾸지 않는다.
  act(() => FakeSocket.all[1]!.open());
  act(() => {
    FakeSocket.all[0]!.dispatchEvent(new Event("close"));
  });
  expect(screen.getByRole("status")).toHaveTextContent("Connected");
  unmount();
  expect(FakeSocket.all[1]!.readyState).toBe(3);
});

it("only watches in the preview", () => {
  render(<ContainerConsole vm={ct()} preview />);
  act(() => FakeSocket.all[0]!.open());
  expect(terminals[0]!.options.disableStdin).toBe(true);
  terminals[0]!.resized({ cols: 40, rows: 10 });
  expect(FakeSocket.all[0]!.sent).toEqual([]);
});

// 직렬 포트에는 크기를 알릴 길이 없다.
it("keeps the size of a strongly isolated container fixed", () => {
  const it = ct();
  it.spec.container = { isolation: "vm" };
  render(<ContainerConsole vm={it} />);
  act(() => FakeSocket.all[0]!.open());
  terminals[0]!.resized({ cols: 100, rows: 30 });
  expect(FakeSocket.all[0]!.sent).toEqual([]);
  expect(screen.getByText(/fixed at 80×24/)).toBeInTheDocument();
});
