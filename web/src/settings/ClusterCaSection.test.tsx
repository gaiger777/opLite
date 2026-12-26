import { screen } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import fixture from "@/lib/clusterCa.fixture.json";
import { ClusterCaSection } from "@/settings/ClusterCaSection";
import { SettingsDraftProvider } from "@/settings/draft";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const { cluster, ca_pem, locked } = fixture.lock;

function show(rotation: object, requests: object[] = []) {
  server.use(
    http.get(apiUrl("/cluster/ca/rotation"), () =>
      HttpResponse.json({ cluster, name: "lab", ca_pem, nodes: [], waiting: [], ...rotation }),
    ),
    http.get(apiUrl("/cluster/ca/requests"), () =>
      HttpResponse.json({ cluster, ca_pem, requests, nodes: [] }),
    ),
  );
  return renderPage(
    <SettingsDraftProvider>
      <ClusterCaSection />
    </SettingsDraftProvider>,
  );
}

const state = (step: string) => ({ step, new_ca_pem: ca_pem, started_at: 1 });

it("tells how to lock the key of an old cluster", async () => {
  const { container } = show({});
  expect(await screen.findByText("Not locked")).toBeInTheDocument();
  expect(screen.getByText("orbivisorctl cluster ca rotate")).toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("lists the certificates waiting to be signed", async () => {
  const request = { purpose: "node", names: ["10.0.0.7"] };
  const item = { id: "r1", node_name: "node-b", created_at: 1, request };
  show({ locked }, [
    { ...item, signed: false },
    { ...item, id: "r2", node_name: "node-c", signed: true },
  ]);
  expect(await screen.findByText("Locked")).toBeInTheDocument();
  expect(await screen.findByText("node-b · node certificate · 10.0.0.7")).toBeInTheDocument();
  expect(screen.queryByText(/node-c/)).not.toBeInTheDocument();
  expect(screen.getByText("orbivisorctl cluster ca sign")).toBeInTheDocument();
});

it("shows what a rotation waits for and the next command", async () => {
  const { unmount } = show({ rotation: state("trust"), waiting: ["node-b is offline"] });
  expect(await screen.findByText("node-b is offline")).toBeInTheDocument();
  expect(screen.getByText("orbivisorctl cluster ca rotate")).toBeInTheDocument();
  unmount();
  show({ rotation: state("reissue") });
  expect(await screen.findByText("orbivisorctl cluster ca rotate --finish")).toBeInTheDocument();
});
