import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { useLocation } from "react-router";

import { FormDialog } from "@/components/FormDialog";
import { SetupModeProvider } from "@/components/setupMode";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";

/** 처음 설정 도우미가 연 만들기 대화상자처럼: 화면이 대화상자를 열고, 주소를 보인다. */
function Page() {
  const [open, setOpen] = useState(true);
  const { search } = useLocation();
  return (
    <SetupModeProvider>
      <p data-testid="search">{search}</p>
      {open && (
        <FormDialog
          title="Create a storage pool"
          submitLabel="Create"
          onClose={() => setOpen(false)}
          onSubmit={async () => {}}
        >
          <input aria-label="Name" />
        </FormDialog>
      )}
    </SetupModeProvider>
  );
}

it("shows the setup step in the dialog and returns to the guide after creating", async () => {
  renderPage(<Page />, { path: "/storage-pools", url: "/storage-pools?setup=pool" });
  const dialog = await screen.findByRole("dialog", { name: /Create a storage pool/ });
  expect(dialog).toHaveTextContent("Setup guide · step 1 of 4 — Storage pool");
  expect(dialog).toHaveTextContent("Defaults are filled in.");
  await expectNoAxeViolations(dialog);
  await userEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  // 도우미(설정 화면)로 돌아간다 — 이 시험의 라우터에서는 다른 경로다.
  expect(await screen.findByText("moved")).toBeInTheDocument();
});

it("stays on the screen and drops the setup mode when the dialog is cancelled", async () => {
  renderPage(<Page />, { path: "/storage-pools", url: "/storage-pools?setup=pool" });
  const dialog = await screen.findByRole("dialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await vi.waitFor(() => expect(screen.getByTestId("search")).toHaveTextContent(/^$/));
  expect(screen.queryByText("moved")).not.toBeInTheDocument();
});

it("leaves dialogs alone outside the setup guide", async () => {
  renderPage(<Page />, { path: "/storage-pools", url: "/storage-pools?setup=nope" });
  const dialog = await screen.findByRole("dialog");
  expect(dialog.querySelector("[data-setup-mode]")).toBeNull();
});
