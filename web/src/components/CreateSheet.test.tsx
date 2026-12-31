import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useRef, useState } from "react";

import { ApiError } from "@/api/client";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { Section } from "@/components/Section";
import { SHEET_SIZE } from "@/components/ui/sizes";
import { expectNoAxeViolations } from "@/test/axe";

function Harness({ onSubmit }: { onSubmit: () => Promise<boolean | void> }) {
  const [open, setOpen] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button ref={opener} type="button" onClick={() => setOpen(true)}>
        Create rule
      </button>
      {open && (
        <CreateSheet
          title="Create alert rule"
          description="Fires when the condition holds."
          submitLabel="Create"
          returnFocus={opener}
          onClose={() => setOpen(false)}
          onSubmit={onSubmit}
        >
          <Section title="Condition" level={3}>
            <Field id="rule-name" label="Name" info="alerts.name" help="Letters and digits.">
              {(a11y) => <input id="rule-name" {...a11y} />}
            </Field>
          </Section>
          <Section title="Notify" level={3}>
            <Field id="rule-target" label="Notification targets">
              <input id="rule-target" />
            </Field>
          </Section>
        </CreateSheet>
      )}
    </>
  );
}

async function open(onSubmit: () => Promise<boolean | void> = async () => {}) {
  const user = userEvent.setup();
  render(<Harness onSubmit={onSubmit} />);
  await user.click(screen.getByRole("button", { name: "Create rule" }));
  const sheet = await screen.findByRole("dialog", { name: "Create alert rule" });
  return { user, sheet };
}

it("is a form-sized side sheet with sections and a footer that stays below the fields", async () => {
  const { sheet } = await open();
  expect(sheet).toHaveAttribute("data-slot", "create-sheet");
  expect(sheet).toHaveAttribute("data-side", "right");
  // 휴대폰은 전체 폭, 넓으면 폼 서랍 단계(화면을 따라 560~768px — `ui/sizes.ts`)
  expect(sheet).toHaveClass("w-full", SHEET_SIZE.lg);
  expect(SHEET_SIZE.lg).toBe("sm:[--sheet-w:clamp(35rem,40vw,48rem)]");
  expect(sheet).toHaveAccessibleDescription("Fires when the condition holds.");
  expect(within(sheet).getByRole("region", { name: "Condition" })).toBeInTheDocument();
  expect(within(sheet).getByRole("region", { name: "Notify" })).toBeInTheDocument();
  // 본문만 스크롤하고 단추 줄은 그 밖(아래)에 있다 — 저장 단추가 칸을 덮지 않는다
  const body = sheet.querySelector("[data-slot=create-sheet-body]")!;
  const footer = sheet.querySelector("[data-slot=create-sheet-footer]")!;
  expect(body).toHaveClass("overflow-y-auto", "min-h-0", "flex-1");
  expect(footer).toHaveClass("shrink-0");
  expect(body.contains(footer)).toBe(false);
  expect(body.compareDocumentPosition(footer) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(within(footer as HTMLElement).getByRole("button", { name: "Create" })).toBeVisible();
  expect(within(footer as HTMLElement).getByRole("button", { name: "Cancel" })).toBeVisible();
  await expectNoAxeViolations(document.body, { disable: ["region"] });
});

it("focuses the first input (not the ⓘ) and returns focus to the opener on Escape", async () => {
  const { user } = await open();
  await waitFor(() => expect(screen.getByLabelText("Name")).toHaveFocus());
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(screen.getByRole("button", { name: "Create rule" })).toHaveFocus();
});

it("takes the same submit contract as FormDialog: stays open on input errors, shows server errors, closes on success", async () => {
  let mode: "invalid" | "fail" | "ok" = "invalid";
  const { user, sheet } = await open(async () => {
    if (mode === "fail") {
      throw new ApiError(409, "name_taken", "exists");
    }
    return mode === "invalid" ? false : undefined;
  });
  await user.click(within(sheet).getByRole("button", { name: "Create" }));
  expect(sheet).toBeInTheDocument();
  mode = "fail";
  await user.click(within(sheet).getByRole("button", { name: "Create" }));
  expect(await within(sheet).findByRole("alert")).toHaveTextContent("That name is already in use.");
  expect(screen.getByLabelText("Name")).toBeEnabled();
  mode = "ok";
  await user.click(within(sheet).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(screen.getByRole("button", { name: "Create rule" })).toHaveFocus();
});

it("locks the inputs and closing while it sends", async () => {
  const { user, sheet } = await open(() => new Promise(() => {}));
  await user.click(within(sheet).getByRole("button", { name: "Create" }));
  expect(screen.getByLabelText("Name")).toBeDisabled();
  expect(within(sheet).getByRole("button", { name: "Cancel" })).toBeDisabled();
  await user.keyboard("{Escape}");
  expect(screen.getByRole("dialog", { name: "Create alert rule" })).toBeInTheDocument();
});

// 계획 85 리뷰 1
it("shows the submit error outside the scrolling body, just above the buttons", async () => {
  const { user, sheet } = await open(async () => {
    throw new ApiError(409, "name_taken", "exists");
  });
  await user.click(within(sheet).getByRole("button", { name: "Create" }));
  const alert = await within(sheet).findByRole("alert");
  const body = sheet.querySelector("[data-slot=create-sheet-body]")!;
  const footer = sheet.querySelector("[data-slot=create-sheet-footer]")!;
  // 본문을 맨 아래까지 내려 둔 채 저장해도 보인다
  expect(body.contains(alert)).toBe(false);
  expect(alert).toHaveClass("shrink-0");
  expect(alert.nextElementSibling).toBe(footer);
  expect(body.nextElementSibling).toBe(alert);
});

function Validating({ container }: { container: "sheet" | "dialog" }) {
  const [name, setName] = useState("");
  const [zone, setZone] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [open, setOpen] = useState(true);
  const Box = container === "sheet" ? CreateSheet : FormDialog;
  if (!open) {
    return <p>closed</p>;
  }
  return (
    <Box
      title="Create pool"
      submitLabel="Create"
      onClose={() => setOpen(false)}
      onSubmit={async () => {
        const found: Record<string, string> = zone ? {} : { zone: "forms.name" };
        setErrors(found);
        return Object.keys(found).length === 0;
      }}
    >
      <Field id="pool-name" label="Name">
        <input id="pool-name" value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      <Field id="pool-zone" label="Zone" error={errors.zone}>
        {(a11y) => (
          <input id="pool-zone" value={zone} onChange={(e) => setZone(e.target.value)} {...a11y} />
        )}
      </Field>
    </Box>
  );
}

describe.each(["sheet", "dialog"] as const)("in a %s", (container) => {
  it("moves to the first invalid field when the form is not sent", async () => {
    const user = userEvent.setup();
    render(<Validating container={container} />);
    const box = await screen.findByRole("dialog", { name: "Create pool" });
    await waitFor(() => expect(screen.getByLabelText("Name")).toHaveFocus());
    await user.click(within(box).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(screen.getByLabelText("Zone")).toHaveFocus());
    expect(screen.getByLabelText("Zone")).toHaveAttribute("aria-invalid", "true");
  });

  it("asks before Escape discards a changed form, but not an untouched one or Cancel", async () => {
    const user = userEvent.setup();
    const { unmount } = render(<Validating container={container} />);
    await screen.findByRole("dialog", { name: "Create pool" });
    // 바꾸지 않았으면 그냥 닫힌다
    await user.keyboard("{Escape}");
    expect(await screen.findByText("closed")).toBeInTheDocument();
    unmount();

    render(<Validating container={container} />);
    await screen.findByRole("dialog", { name: "Create pool" });
    await user.type(screen.getByLabelText("Name"), "fast");
    await user.keyboard("{Escape}");
    const ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
    expect(screen.getByLabelText("Name")).toHaveValue("fast");
    // 계속 쓴다
    await user.click(within(ask).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(screen.getByLabelText("Name")).toHaveValue("fast");
    // 버린다
    await user.keyboard("{Escape}");
    await user.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Discard" }),
    );
    expect(await screen.findByText("closed")).toBeInTheDocument();
  });

  it("asks on the × button and on a click outside too", async () => {
    const user = userEvent.setup();
    render(<Validating container={container} />);
    const box = await screen.findByRole("dialog", { name: "Create pool" });
    await user.type(screen.getByLabelText("Name"), "fast");
    await user.click(within(box).getByRole("button", { name: "Close" }));
    let ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
    await user.click(within(ask).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    // 바깥(어둡게 덮인 곳)을 누름
    const overlay = document.querySelector<HTMLElement>(
      "[data-slot=dialog-overlay], [data-slot=sheet-overlay]",
    )!;
    await user.click(overlay);
    ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
    expect(screen.getByLabelText("Name")).toHaveValue("fast");
    await user.click(within(ask).getByRole("button", { name: "Discard" }));
    expect(await screen.findByText("closed")).toBeInTheDocument();
  });

  it("closes a changed form from Cancel without asking", async () => {
    const user = userEvent.setup();
    render(<Validating container={container} />);
    const box = await screen.findByRole("dialog", { name: "Create pool" });
    await user.type(screen.getByLabelText("Name"), "fast");
    await user.click(within(box).getByRole("button", { name: "Cancel" }));
    expect(await screen.findByText("closed")).toBeInTheDocument();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });
});

// 계획 85-6 리뷰 1: 바깥 폼(단계 화면·서랍) 안에서 연 대화상자·서랍의 제출은 포털이어도 React 나무로 올라간다 — 바깥 폼을
// 제출하지 않는다(DR 새 계획의 VM 고르기가 단계 검사를 돌렸다).
it.each([
  ["dialog", FormDialog],
  ["side sheet", CreateSheet],
] as const)("does not submit an outer form from a %s opened inside it", async (_, Box) => {
  const user = userEvent.setup();
  const outer = vi.fn((e: React.FormEvent) => e.preventDefault());
  const inner = vi.fn(async () => {});
  render(
    <form aria-label="Outer" onSubmit={outer}>
      <Box title="Pick" submitLabel="Add" onClose={() => {}} onSubmit={inner}>
        <Field id="pick" label="Pick">
          <input id="pick" />
        </Field>
      </Box>
    </form>,
  );
  await user.click(
    within(screen.getByRole("dialog", { name: "Pick" })).getByRole("button", { name: "Add" }),
  );
  await waitFor(() => expect(inner).toHaveBeenCalledOnce());
  expect(outer).not.toHaveBeenCalled();
});
