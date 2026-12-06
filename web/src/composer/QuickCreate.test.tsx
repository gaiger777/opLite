import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";
import { ApiError } from "@/api/client";
import { expectNoAxeViolations } from "@/test/axe";

interface Values {
  name: string;
  size: string;
  pool: string;
  poolAuto: boolean;
}

function Card({
  taken,
  onCreate,
  onMore,
  defaultOpen,
}: {
  taken: string[];
  onCreate(v: Values): Promise<boolean | string | void>;
  onMore?(v: Values): void;
  defaultOpen?: boolean;
}) {
  return (
    <QuickCreate<Values>
      title="New volume"
      openLabel="Create volume"
      defaultOpen={defaultOpen}
      initial={() => ({
        name: uniqueName("data", taken),
        size: "32",
        pool: "local",
        poolAuto: true,
      })}
      fields={(v, set) => (
        <>
          <label>
            Name
            <input value={v.name} onChange={(e) => set({ name: e.target.value })} />
          </label>
          <label>
            Size (GiB)
            <input value={v.size} onChange={(e) => set({ size: e.target.value })} />
          </label>
        </>
      )}
      chips={(v, set) => [
        {
          id: "pool",
          label: "Pool",
          value: v.pool,
          why: v.poolAuto ? "The pool with the most free space" : undefined,
          field: (
            <label>
              Pool
              <select
                value={v.pool}
                onChange={(e) => set({ pool: e.target.value, poolAuto: false })}
              >
                <option>local</option>
                <option>nfs</option>
              </select>
            </label>
          ),
        },
      ]}
      problem={(v) => (v.name ? null : "Enter a name.")}
      onCreate={onCreate}
      onMore={onMore}
    />
  );
}

it("unfolds from the button into a form with the first field focused and creates with Enter", async () => {
  const user = userEvent.setup();
  const taken = ["data"];
  const onCreate = vi.fn(async (v: Values) => {
    taken.push(v.name);
  });
  const { container } = render(<Card taken={taken} onCreate={onCreate} />);
  await user.click(screen.getByRole("button", { name: "Create volume" }));
  const form = screen.getByRole("form", { name: "New volume" });
  await waitFor(() => expect(within(form).getByLabelText("Name")).toHaveFocus());
  expect(within(form).getByLabelText("Name")).toHaveValue("data-2");
  await expectNoAxeViolations(container);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(onCreate).toHaveBeenCalledTimes(1));
  expect(onCreate).toHaveBeenCalledWith({
    name: "data-2",
    size: "32",
    pool: "local",
    poolAuto: true,
  });
  // 하나 더: 새 기본값으로 비워지고 첫 칸으로, 만든 것을 알린다
  await waitFor(() => expect(within(form).getByLabelText("Name")).toHaveValue("data-3"));
  expect(within(form).getByLabelText("Name")).toHaveFocus();
  expect(screen.getByRole("status")).toHaveTextContent("Created.");
});

it("shows auto chips with the reason and opens the field behind a chip", async () => {
  const user = userEvent.setup();
  const onCreate = vi.fn(async () => "Volume data was created.");
  render(<Card taken={[]} onCreate={onCreate} defaultOpen />);
  const chip = screen.getByRole("button", {
    name: "Pool: local (auto: The pool with the most free space)",
  });
  expect(chip).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByLabelText("Pool")).toBeNull();
  await user.click(chip);
  expect(chip).toHaveAttribute("aria-expanded", "true");
  await user.selectOptions(screen.getByLabelText("Pool"), "nfs");
  // 고친 칸은 더는 자동이 아니다
  expect(screen.getByRole("button", { name: "Pool: nfs" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() =>
    expect(onCreate).toHaveBeenCalledWith(expect.objectContaining({ pool: "nfs" })),
  );
  expect(await screen.findByRole("status")).toHaveTextContent("Volume data was created.");
});

it("collapses on Esc keeping the values and gives focus back to the button", async () => {
  const user = userEvent.setup();
  render(<Card taken={[]} onCreate={vi.fn()} />);
  const button = screen.getByRole("button", { name: "Create volume" });
  await user.click(button);
  const name = await screen.findByLabelText("Name");
  await waitFor(() => expect(name).toHaveFocus());
  await user.clear(name);
  await user.type(name, "scratch");
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("form")).toBeNull();
  await waitFor(() => expect(screen.getByRole("button", { name: "Create volume" })).toHaveFocus());
  await user.keyboard("{Enter}");
  expect(await screen.findByLabelText("Name")).toHaveValue("scratch");
});

it("does not create with a problem, shows server errors and hands the values to More", async () => {
  const user = userEvent.setup();
  const onMore = vi.fn();
  const onCreate = vi
    .fn()
    .mockRejectedValueOnce(new ApiError(409, "conflict", "volume data already exists"));
  render(<Card taken={[]} onCreate={onCreate} onMore={onMore} defaultOpen />);
  const name = screen.getByLabelText("Name");
  await user.clear(name);
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  expect(screen.getByRole("alert")).toHaveTextContent("Enter a name.");
  expect(onCreate).not.toHaveBeenCalled();
  await user.type(name, "data");
  expect(screen.queryByRole("alert")).toBeNull();
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent(/already exists/);
  // 실패하면 값은 그대로
  expect(name).toHaveValue("data");
  await user.click(screen.getByRole("button", { name: "More options…" }));
  expect(onMore).toHaveBeenCalledWith({ name: "data", size: "32", pool: "local", poolAuto: true });
});

it("keeps the card when the flow reports an input error", async () => {
  const user = userEvent.setup();
  const onCreate = vi.fn(async () => false as const);
  render(<Card taken={[]} onCreate={onCreate} defaultOpen />);
  await user.click(screen.getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(onCreate).toHaveBeenCalled());
  expect(screen.getByLabelText("Name")).toHaveValue("data");
  expect(screen.getByRole("status")).toHaveTextContent("");
});

it("lets the page hold the open state, keeping values while folded", async () => {
  const user = userEvent.setup();
  function Held() {
    const [open, setOpen] = useState(false);
    return (
      <>
        <button type="button" onClick={() => setOpen(true)}>
          Add
        </button>
        <QuickCreate<{ name: string }>
          title="New thing"
          openLabel="unused"
          open={open}
          onOpenChange={setOpen}
          initial={() => ({ name: "" })}
          fields={(v, set) => (
            <label>
              Name
              <input value={v.name} onChange={(e) => set({ name: e.target.value })} />
            </label>
          )}
          onCreate={vi.fn()}
        />
      </>
    );
  }
  render(<Held />);
  expect(screen.queryByRole("button", { name: "unused" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Add" }));
  const name = await screen.findByLabelText("Name");
  await waitFor(() => expect(name).toHaveFocus());
  await user.type(name, "kept");
  await user.keyboard("{Escape}");
  expect(screen.queryByLabelText("Name")).toBeNull();
  await user.click(screen.getByRole("button", { name: "Add" }));
  expect(await screen.findByLabelText("Name")).toHaveValue("kept");
});

it("names the create button with the flow's verb", async () => {
  const user = userEvent.setup();
  const made: string[] = [];
  render(
    <QuickCreate<{ name: string }>
      title="Clone web"
      openLabel="Clone"
      defaultOpen
      submitLabel="Clone"
      initial={() => ({ name: "web-clone" })}
      fields={(v, set) => (
        <label>
          Name
          <input value={v.name} onChange={(e) => set({ name: e.target.value })} />
        </label>
      )}
      onCreate={async (v) => void made.push(v.name)}
    />,
  );
  expect(screen.queryByRole("button", { name: /^Create/ })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /^Clone/ }));
  expect(made).toEqual(["web-clone"]);
});
