import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { ClusterNameSection } from "@/settings/ClusterNameSection";
import { SaveBar, SettingsDraftProvider } from "@/settings/draft";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

it("renames the cluster from the save bar and shows why it could not", async () => {
  let name = "lab";
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/cluster"), () => HttpResponse.json({ name, members: [] })),
    http.put(apiUrl("/cluster/name"), async ({ request }) => {
      const body = (await request.json()) as { name: string };
      sent.push(body);
      if (body.name === "Bad") {
        return HttpResponse.json(
          { error: { code: "bad_request", message: "invalid name" } },
          { status: 400 },
        );
      }
      name = body.name;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(
    <SettingsDraftProvider>
      <ClusterNameSection order={0} />
      <SaveBar />
    </SettingsDraftProvider>,
  );
  const card = await screen.findByRole("region", { name: "Cluster name" });
  await userEvent.click(within(card).getByRole("button", { name: /Cluster name/ }));
  const input = within(card).getByRole("textbox", { name: "Cluster name" });
  const save = async (text: string) => {
    await userEvent.clear(input);
    await userEvent.type(input, text);
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
  };
  await save("Bad");
  expect(await within(card).findByRole("alert")).toBeInTheDocument();
  await save("seoul");
  await waitFor(() => expect(within(card).queryByRole("textbox")).not.toBeInTheDocument());
  expect(within(card).getByText("seoul")).toBeInTheDocument();
  expect(sent).toEqual([{ name: "Bad" }, { name: "seoul" }]);
});
