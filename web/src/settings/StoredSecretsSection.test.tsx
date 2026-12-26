import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SettingsDraftProvider } from "@/settings/draft";
import { StoredSecretsSection } from "@/settings/StoredSecretsSection";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const off = {
  sealed: false,
  next_lost: false,
  retired: [],
  plain_records: 3,
  old_key_records: 0,
  nodes_without_key: [],
  nodes_without_tpm: [],
};

function show(first: object) {
  let view = first;
  const posted: string[] = [];
  server.use(
    http.get(apiUrl("/cluster/secrets"), () => HttpResponse.json(view)),
    http.get(apiUrl("/cluster/state-backup"), () => HttpResponse.json({ status: {} })),
    http.post(apiUrl("/cluster/secrets/:action"), ({ params }) => {
      posted.push(String(params.action));
      view = { ...off, next: "kek-b", nodes_without_key: ["node-b"] };
      return HttpResponse.json(view);
    }),
  );
  const page = renderPage(
    <SettingsDraftProvider>
      <StoredSecretsSection />
    </SettingsDraftProvider>,
  );
  return { ...page, posted };
}

it("turns sealing on after a warning about the missing state backup", async () => {
  const { container, posted } = show(off);
  await userEvent.click(await screen.findByRole("button", { name: "Turn on sealing" }));
  expect(await screen.findByText(/There is no state backup/)).toBeInTheDocument();
  expect(posted).toEqual([]);
  await userEvent.click(screen.getByRole("button", { name: "Turn on sealing" }));
  expect(await screen.findByText("Nodes waiting for the key: node-b")).toBeInTheDocument();
  expect(posted).toEqual(["seal"]);
  expect(screen.getByText("In progress")).toBeInTheDocument();
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  expect(screen.queryByRole("button", { name: /sealing|Replace/ })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("shows a sealed cluster and offers a new key", async () => {
  show({ ...off, sealed: true, current: "kek-a", plain_records: 0, nodes_without_tpm: ["node-a"] });
  expect(await screen.findByText("On")).toBeInTheDocument();
  expect(
    screen.getByText("Nodes whose key file is not sealed by a TPM: node-a"),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Replace key" })).toBeInTheDocument();
});

it("offers another key when the node that made the new one is lost", async () => {
  const { posted } = show({
    ...off,
    next: "kek-a",
    next_lost: true,
    nodes_without_key: ["node-a"],
  });
  expect(await screen.findByText(/No online node has the new key/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Turn on sealing" }));
  await userEvent.click(await screen.findByRole("button", { name: "Turn on sealing" }));
  await waitFor(() => expect(posted).toEqual(["seal"]));
});
