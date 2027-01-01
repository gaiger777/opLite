import { act, render, renderHook, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { ApiError } from "@/api/client";
import { Canvas, neighbour } from "@/composer/Canvas";
import { ChoiceCards, MultiPick } from "@/composer/Choices";
import { useCreateKey } from "@/composer/CreateBar";
import { record, undo, UNDO_LIMIT, useUndoKey } from "@/composer/history";
import { panelState } from "@/composer/Panel";
import { blocking, worst, type Problem } from "@/composer/problems";
import { CHECK_DELAY_MS, useServerCheck } from "@/composer/useServerCheck";

const problem = (level: Problem["level"], at = "a"): Problem => ({
  at,
  key: "k",
  level,
  source: "browser",
});

describe("problems and panel states", () => {
  it("finds the worst level and the first blocking problem", () => {
    expect(worst([])).toBeUndefined();
    expect(worst([problem("warn")])).toBe("warn");
    expect(worst([problem("warn"), problem("error")])).toBe("error");
    expect(blocking([problem("warn"), problem("error", "b")])?.at).toBe("b");
    expect(blocking([problem("warn")])).toBeNull();
  });

  it("puts problems first, then empty required, auto and set", () => {
    expect(panelState([problem("error")], { required: true, filled: false })).toBe("blocked");
    expect(panelState([problem("warn")], { auto: true })).toBe("warn");
    expect(panelState([], { required: true, filled: false, auto: true })).toBe("empty");
    expect(panelState([], { auto: true })).toBe("auto");
    expect(panelState([])).toBe("chosen");
  });
});

describe("history", () => {
  it("keeps the last changes and undoes one at a time", () => {
    let h = { past: [] as number[], present: 0 };
    for (let i = 1; i <= UNDO_LIMIT + 3; i++) {
      h = record(h, i);
    }
    expect(h.past).toHaveLength(UNDO_LIMIT);
    expect(record(h, h.present)).toBe(h);
    h = undo(h);
    expect(h.present).toBe(UNDO_LIMIT + 2);
    expect(undo({ past: [], present: 1 })).toEqual({ past: [], present: 1 });
  });

  it("undoes with ⌘Z / Ctrl+Z outside fields and creates with ⌘Enter even inside them", async () => {
    const back = vi.fn();
    const create = vi.fn();
    function Keys() {
      useUndoKey(back);
      useCreateKey(create);
      return <input aria-label="field" />;
    }
    const user = userEvent.setup();
    render(<Keys />);
    await user.keyboard("{Control>}z{/Control}");
    expect(back).toHaveBeenCalledTimes(1);
    await user.click(screen.getByLabelText("field"));
    await user.keyboard("{Meta>}z{/Meta}");
    expect(back).toHaveBeenCalledTimes(1);
    await user.keyboard("{Meta>}{Shift>}z{/Shift}{/Meta}");
    expect(back).toHaveBeenCalledTimes(1);
    await user.keyboard("{Control>}{Enter}{/Control}");
    expect(create).toHaveBeenCalledTimes(1);
  });
});

describe("useServerCheck", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  function check(run: (b: { n: number }, s: AbortSignal) => Promise<string>, initial = 1) {
    return renderHook(
      ({ body, enabled, supported, held }) =>
        useServerCheck({ body, run, enabled, supported, held }),
      {
        initialProps: {
          body: { n: initial } as { n: number } | null,
          enabled: true,
          supported: true,
          held: false,
        },
      },
    );
  }

  it("asks once after the last change and aborts the earlier one", async () => {
    const signals: AbortSignal[] = [];
    const run = vi.fn(async (b: { n: number }, s: AbortSignal) => {
      signals.push(s);
      return `ok ${b.n}`;
    });
    const { result, rerender } = check(run);
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS / 2));
    rerender({ body: { n: 2 }, enabled: true, supported: true, held: false });
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS / 2));
    expect(run).not.toHaveBeenCalled();
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS));
    expect(run).toHaveBeenCalledTimes(1);
    expect(run).toHaveBeenCalledWith({ n: 2 }, expect.any(AbortSignal));
    expect(result.current.status).toBe("done");
    expect(result.current.check).toBe("ok 2");
    expect(result.current.stale).toBe(false);
    // 값이 바뀌면 받은 답은 낡음(다시 묻기 전까지)
    rerender({ body: { n: 3 }, enabled: true, supported: true, held: false });
    expect(result.current.stale).toBe(true);
    expect(result.current.check).toBe("ok 2");
    // 날고 있던 것은 다음 바뀜에 끊김
    let release!: () => void;
    run.mockImplementationOnce(
      (_b, s) =>
        new Promise((resolve) => {
          signals.push(s);
          release = () => resolve("late");
        }),
    );
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS));
    expect(result.current.status).toBe("checking");
    rerender({ body: { n: 4 }, enabled: true, supported: true, held: false });
    expect(signals.at(-1)!.aborted).toBe(true);
    release();
  });

  it("is off without a body, waits when held, and does not ask an old cluster", async () => {
    const run = vi.fn(async () => "x");
    const { result, rerender } = check(run);
    rerender({ body: null, enabled: true, supported: true, held: false });
    expect(result.current.status).toBe("off");
    rerender({ body: { n: 1 }, enabled: false, supported: true, held: false });
    expect(result.current.status).toBe("off");
    rerender({ body: { n: 1 }, enabled: true, supported: true, held: true });
    expect(result.current.status).toBe("held");
    rerender({ body: { n: 1 }, enabled: true, supported: false, held: false });
    expect(result.current.status).toBe("upgrading");
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS * 3));
    expect(run).not.toHaveBeenCalled();
  });

  it.each([
    [new ApiError(403, "forbidden", "no"), "forbidden"],
    [new ApiError(404, "not_found", "no API at /x"), "upgrading"],
    [new ApiError(409, "cluster_upgrading", "wait"), "upgrading"],
    [new ApiError(500, "internal", "boom"), "failed"],
  ])("reports %s as %s and can retry", async (err, status) => {
    const run = vi.fn().mockRejectedValueOnce(err).mockResolvedValueOnce("fine");
    const { result } = check(run);
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS));
    expect(result.current.status).toBe(status);
    expect(result.current.error).toBe(err);
    act(() => result.current.retry());
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS));
    expect(result.current.status).toBe("done");
    expect(run).toHaveBeenCalledTimes(2);
  });
});

describe("Canvas", () => {
  const items = [
    { id: "kind", at: { col: 1, row: 1 } },
    { id: "conn", at: { col: 2, row: 1 } },
    { id: "nodes", at: { col: 1, row: 2, span: 2 } },
    { id: "folder", at: { col: 2, row: 3 } },
  ];

  it("finds grid neighbours", () => {
    expect(neighbour(items, "kind", "right")).toBe("conn");
    expect(neighbour(items, "conn", "left")).toBe("kind");
    expect(neighbour(items, "kind", "left")).toBeNull();
    expect(neighbour(items, "conn", "down")).toBe("nodes");
    expect(neighbour(items, "nodes", "down")).toBe("folder");
    expect(neighbour(items, "folder", "up")).toBe("nodes");
    expect(neighbour(items, "kind", "up")).toBeNull();
  });

  it("moves between panels with the arrows, not inside fields", async () => {
    const user = userEvent.setup();
    render(
      <Canvas
        label="New pool"
        links={[{ from: "kind", to: "conn" }]}
        items={items.map((x) => ({
          ...x,
          node: (
            <div>
              <button type="button">{`${x.id} info`}</button>
              <button type="button" data-panel-button="">
                {x.id}
              </button>
              {x.id === "conn" && <input aria-label="host" />}
            </div>
          ),
        }))}
      />,
    );
    const canvas = screen.getByRole("group", { name: "New pool" });
    expect(canvas.querySelector('[data-cell="nodes"]')).toHaveStyle({ gridColumn: "1 / span 2" });
    within(canvas).getByRole("button", { name: "kind" }).focus();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("button", { name: "conn" })).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("button", { name: "nodes" })).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("button", { name: "folder" })).toHaveFocus();
    await user.keyboard("{ArrowUp}{ArrowUp}");
    expect(screen.getByRole("button", { name: "kind" })).toHaveFocus();
    screen.getByLabelText("host").focus();
    await user.keyboard("{ArrowLeft}");
    expect(screen.getByLabelText("host")).toHaveFocus();
    // 선은 그림을 재서 그린다(jsdom은 크기가 0이라 자리만)
    expect(canvas.querySelector('line[data-link="kind>conn"]')).not.toBeNull();
  });
});

describe("MultiPick", () => {
  it("adds and removes with the keyboard and chips, and switches to all", async () => {
    function Pick() {
      const [value, setValue] = useState<string[]>(["a"]);
      const [all, setAll] = useState(false);
      return (
        <MultiPick
          label="Nodes"
          items={["a", "b", "c"].map((id) => ({ id, label: `node-${id}` }))}
          value={value}
          onChange={setValue}
          all={all}
          onAll={setAll}
        />
      );
    }
    const user = userEvent.setup();
    render(<Pick />);
    const list = screen.getByRole("listbox", { name: "Nodes" });
    expect(list).toHaveAttribute("aria-multiselectable", "true");
    expect(within(list).getByRole("option", { name: "node-a" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    within(list).getByRole("option", { name: "node-a" }).focus();
    await user.keyboard("{ArrowDown}{Enter}");
    expect(within(list).getByRole("option", { name: "node-b" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByRole("list", { name: "Chosen: 2" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Remove node-a" }));
    expect(screen.getByRole("list", { name: "Chosen: 1" })).toBeInTheDocument();
    await user.click(screen.getByRole("switch", { name: "All" }));
    expect(screen.queryByRole("listbox")).toBeNull();
  });
});

// 작성기 밖(서랍·설정)에서도 고르기 조각이 제 모양을 가진다. 여러 개여도 한 번만 넣는다.
it("brings the style of the choices along, once", () => {
  render(
    <>
      <MultiPick label="VMs" items={[{ id: "a", label: "a" }]} value={["a"]} onChange={() => {}} />
      <ChoiceCards label="Mode" choices={[{ id: "x", label: "x", onChoose: () => {} }]} />
    </>,
  );
  const styles = [...document.querySelectorAll("style")].filter((s) =>
    s.textContent.includes(".cx-tag{"),
  );
  expect(styles).toHaveLength(1);
});
