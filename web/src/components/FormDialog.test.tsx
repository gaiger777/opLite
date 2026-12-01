import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { ApiError } from "@/api/client";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";

function setup(onSubmit: () => Promise<boolean | void>) {
  const onClose = vi.fn();
  render(
    <FormDialog title="Create" submitLabel="Save" onClose={onClose} onSubmit={onSubmit}>
      <input aria-label="Name" />
    </FormDialog>,
  );
  return onClose;
}

it("closes after a successful submit", async () => {
  const onClose = setup(async () => {});
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(onClose).toHaveBeenCalledOnce();
});

it("stays open on input errors and shows server errors", async () => {
  let fail = false;
  const onClose = setup(async () => {
    if (fail) {
      throw new ApiError(409, "name_taken", "exists");
    }
    return false;
  });
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(onClose).not.toHaveBeenCalled();

  fail = true;
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("That name is already in use.");
  expect(onClose).not.toHaveBeenCalled();
  expect(screen.getByLabelText("Name")).toBeEnabled();
});

it("locks inputs and closing while submitting", async () => {
  const onClose = setup(() => new Promise(() => {}));
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(screen.getByLabelText("Name")).toBeDisabled();
  expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
  await userEvent.keyboard("{Escape}");
  expect(onClose).not.toHaveBeenCalled();
});

it("submits once when submitted twice in the same tick", () => {
  const onSubmit = vi.fn(() => new Promise<void>(() => {}));
  setup(onSubmit);
  const form = screen.getByRole("button", { name: "Save" }).closest("form")!;
  fireEvent.submit(form);
  fireEvent.submit(form);
  expect(onSubmit).toHaveBeenCalledOnce();
});

it("focuses the first input, not the ⓘ next to its label", async () => {
  render(
    <FormDialog title="Create" submitLabel="Save" onClose={() => {}} onSubmit={async () => {}}>
      <Field id="kind" label="Kind" info="pools.kind">
        <select id="kind">
          <option>dir</option>
        </select>
      </Field>
    </FormDialog>,
  );
  expect(screen.getByRole("button", { name: "Help: Kind" })).toBeInTheDocument();
  await vi.waitFor(() => expect(screen.getByLabelText("Kind")).toHaveFocus());
});

it("scrolls only the body, not the dialog box (one scrollbar)", () => {
  setup(async () => {});
  const dialog = screen.getByRole("dialog");
  // 상자는 넘치지 않고(머리·바닥 고정), 입력이 든 본문만 스크롤한다 — 둘 다 스크롤하면 막대가 둘이 된다.
  expect(dialog).toHaveClass("overflow-hidden");
  expect(dialog).not.toHaveClass("overflow-y-auto");
  const body = dialog.querySelector("[data-slot=form-dialog-body]");
  expect(body).toHaveClass("overflow-y-auto");
  expect(body).toContainElement(screen.getByRole("textbox", { name: "Name" }));
  expect(body).not.toContainElement(screen.getByRole("button", { name: "Save" }));
});
