import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useRef, useState } from "react";

import { MapDrawer } from "@/clusterMap/MapDrawer";
import { MapSheet, type SheetTarget } from "@/clusterMap/MapSheet";

// 그림 대신: 누르면 그림처럼 미리 보기 서랍(`MapSheet`)을 큰 맵 서랍 위에 겹쳐 연다
vi.mock("@/clusterMap/InfraMap", () => ({
  default: function Picture() {
    const [target, setTarget] = useState<SheetTarget | null>(null);
    const back = useRef<HTMLElement | null>(null);
    return (
      <>
        <button onClick={() => setTarget({ kind: "info", key: "k", title: "web" })}>tile</button>
        <MapSheet
          target={target}
          phone={false}
          nodes={[]}
          vms={[]}
          links={[]}
          moves={[]}
          actions={{} as never}
          returnFocus={back}
          onTarget={setTarget}
          onClose={() => setTarget(null)}
          info={() => "body"}
        />
      </>
    );
  },
}));

const env = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };

/** 겹친 서랍을 열자마자(같은 작업 안, Radix가 맨 위 층을 다시 세기 전) 초점 자리에 Esc */
async function openThenEscape() {
  env.IS_REACT_ACT_ENVIRONMENT = false;
  try {
    screen
      .getByRole("button", { name: "tile" })
      .dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await Promise.resolve();
    expect(screen.getByRole("dialog", { name: "web" })).toContainElement(
      document.activeElement as HTMLElement,
    );
    document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
    );
    await new Promise((r) => setTimeout(r, 50));
  } finally {
    env.IS_REACT_ACT_ENVIRONMENT = true;
  }
}

it("Esc right after an inner sheet opens closes only that sheet, not the map drawer", async () => {
  const onClose = vi.fn();
  render(<MapDrawer onClose={onClose} />);
  await screen.findByRole("dialog", { name: "Infrastructure map" });
  // CI(느린 브라우저)에서 마우스로 VM 서랍을 열고 바로 누른 Esc가 큰 맵 서랍까지 닫았다
  await openThenEscape();
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "web" })).toBeNull());
  expect(onClose).not.toHaveBeenCalled();
  expect(screen.getByRole("dialog", { name: "Infrastructure map" })).toBeInTheDocument();
  // 층이 자리 잡은 뒤의 Esc도 안쪽 서랍만, 그다음 Esc는 큰 맵 서랍을 닫는다
  fireEvent.click(screen.getByRole("button", { name: "tile" }));
  fireEvent.keyDown(await screen.findByRole("dialog", { name: "web" }), { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "web" })).toBeNull());
  expect(onClose).not.toHaveBeenCalled();
  fireEvent.keyDown(screen.getByRole("button", { name: "tile" }), { key: "Escape" });
  expect(onClose).toHaveBeenCalledTimes(1);
});
