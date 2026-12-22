// 계획 143-5b: 보안 점검의 "알려진 취약점" 칸 — 노드별 줄, 올리기 방법(안내서 경로), 파일·서명 올리기, 키 없음 경고, 서명 파일 읽기.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { AdvisoriesCard, signatureHex } from "@/security/AdvisoriesCard";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const FINDINGS = {
  imported_at: 1_766_000_000,
  items: [
    {
      node: "node-a",
      component: "qemu",
      current: "9.2.0",
      fixed: "9.2.3",
      id: "CVE-2026-0001",
      severity: "high",
      summary: "virtio",
    },
  ],
};

function open(summary: object = { key: true, imported_at: 1_766_000_000, count: 3 }) {
  server.use(
    http.get(apiUrl("/advisories"), () => HttpResponse.json(summary)),
    http.get(apiUrl("/advisories/findings"), () =>
      HttpResponse.json("imported_at" in summary ? FINDINGS : { items: [] }),
    ),
  );
  return renderPage(<AdvisoriesCard />);
}

it("lists affected components per node and explains how to upload", async () => {
  open();
  expect(await screen.findByRole("heading", { name: "Known vulnerabilities" })).toBeInTheDocument();
  const row = (await screen.findByRole("link", { name: "node-a" })).closest("tr")!;
  expect(within(row).getByText("9.2.0")).toBeInTheDocument();
  expect(within(row).getByText("9.2.3")).toBeInTheDocument();
  expect(within(row).getByText("CVE-2026-0001")).toBeInTheDocument();
  expect(within(row).getByText("High")).toBeInTheDocument();
  expect(screen.getByText(/3 advisories imported at/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "How to upload" }));
  expect(await screen.findByText(/docs\/guide\/patching\.md/)).toBeInTheDocument();
});

it("says when nothing is imported and warns without a key", async () => {
  open({ key: false, count: 0 });
  expect(await screen.findByText("No advisory file has been imported.")).toBeInTheDocument();
  expect(screen.getByText(/This node has no advisory key/)).toBeInTheDocument();
  expect(screen.queryByRole("table")).toBeNull();
});

it("uploads the file with its signature in hex", async () => {
  open();
  let sent: unknown = null;
  server.use(
    http.post(apiUrl("/advisories"), async ({ request }) => {
      sent = await request.json();
      return HttpResponse.json({ key: true, imported_at: 1_766_000_100, count: 1 });
    }),
  );
  await userEvent.click(await screen.findByRole("button", { name: "Upload advisory file" }));
  const dialog = await screen.findByRole("dialog");
  await userEvent.upload(
    within(dialog).getByLabelText("Advisory file"),
    new File(['[{"id":"C"}]'], "advisories.json", { type: "application/json" }),
  );
  await userEvent.upload(
    within(dialog).getByLabelText("Signature file"),
    new File([new Uint8Array(64).fill(0xab)], "advisories.json.sig"),
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Upload" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(sent).toEqual({ json: '[{"id":"C"}]', signature: "ab".repeat(64) });
});

it("reads raw or hex signature files", () => {
  expect(signatureHex(new Uint8Array(64).fill(1))).toBe("01".repeat(64));
  expect(signatureHex(new TextEncoder().encode(`${"AB".repeat(64)}\n`))).toBe("ab".repeat(64));
  expect(signatureHex(new TextEncoder().encode("short"))).toBeNull();
});
