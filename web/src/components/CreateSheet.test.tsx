import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useRef, useState } from "react";

import { ApiError } from "@/api/client";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Section } from "@/components/Section";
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

it("is a 560px side sheet with sections and a footer that stays below the fields", async () => {
  const { sheet } = await open();
  expect(sheet).toHaveAttribute("data-slot", "create-sheet");
  expect(sheet).toHaveAttribute("data-side", "right");
  // 휴대폰은 전체 폭, 넓으면 560px
  expect(sheet).toHaveClass("w-full", "sm:max-w-[560px]");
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
