import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import i18n from "@/i18n";
import { detailText } from "@/security/details";
import { type BaselineItem, byTarget, countResults, SecurityPage } from "@/security/SecurityPage";
import { expectNoAxeViolations } from "@/test/axe";
import { vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

function item(
  check: string,
  kind: BaselineItem["target"]["kind"],
  name: string,
  result: BaselineItem["result"],
  detail?: string,
): BaselineItem {
  return { check, target: { kind, name }, result, weight: 1, ...(detail && { detail }) };
}

const ITEMS: BaselineItem[] = [
  item("lockdown", "cluster", "cluster", "fail", "lockdown mode is off"),
  item("two-factor", "cluster", "cluster", "pass"),
  item("node-lockdown", "node", "node-a", "pass"),
  item("ssh-root-login", "node", "node-a", "fail", "sshd permits root login"),
  item("host-secure-boot", "node", "node-a", "warn"),
  item("time-sync", "node", "node-b", "unknown"),
  item("vm-secure-boot", "vm", "web", "pass"),
  item("vm-encryption", "vm", "web", "fail"),
];

function open(items = ITEMS, score = 40) {
  mockLists({ vm: [vm("web", "stopped")] });
  server.use(
    http.get(apiUrl("/security-baseline"), () => HttpResponse.json({ score, items })),
    http.get(apiUrl("/key-providers"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  return renderPage(<SecurityPage />, { path: "/security" });
}

it("groups items by target and counts results", () => {
  expect(byTarget(ITEMS, "node").map((r) => [r.name, r.items.length])).toEqual([
    ["node-a", 3],
    ["node-b", 1],
  ]);
  expect(countResults(ITEMS)).toEqual({ pass: 3, fail: 3, warn: 1, unknown: 1 });
});

it("shows the score, counts and a chip per check for every node", async () => {
  const { container } = open();
  expect(await screen.findByRole("img", { name: "Security score 40 of 100" })).toBeInTheDocument();
  expect(screen.getByText("Failed 3")).toBeInTheDocument();
  expect(screen.getByText("Warnings 1")).toBeInTheDocument();
  // 탭마다 문제 있는 대상 수
  expect(screen.getByRole("tab", { name: "Nodes (1)" })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("tab", { name: "VMs (1)" })).toBeInTheDocument();
  const row = screen.getByRole("rowheader", { name: "node-a" }).closest("tr")!;
  expect(within(row).getByLabelText("Node follows lockdown: Passed")).toBeInTheDocument();
  expect(
    within(row).getByRole("button", { name: "SSH root login off: Failed" }),
  ).toBeInTheDocument();
  expect(
    within(row).getByRole("button", { name: "Node Secure Boot: Warning" }),
  ).toBeInTheDocument();
  expect(screen.getByLabelText("Time synchronised: Unknown")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("opens the fix text and a link to the lockdown settings from a failing chip", async () => {
  open();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "SSH root login off: Failed" }));
  expect(await screen.findByText("Found: sshd permits root login")).toBeInTheDocument();
  expect(
    screen.getByText(/it turns SSH off, or keeps it only for the exception users/),
  ).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Open lockdown settings" })).toHaveAttribute(
    "href",
    "/settings#card-lockdown",
  );
});

it("leads from missing security patches to the patches page, where known vulnerabilities are", async () => {
  open([item("updates", "node", "node-a", "warn", "35 security advisories are not installed")]);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Updates installed: Warning" }));
  expect(await screen.findByRole("link", { name: "Open security patches" })).toHaveAttribute(
    "href",
    "/patches",
  );
  expect(screen.queryByText("Known vulnerabilities")).toBeNull();
});

// 상태값이 조건을 채우지 못하면 까닭과 할 일이 보여야 한다(사용자 2026-12-30). 폐쇄망의 첫 모습이 바로 이것이다
it("says why a check is unknown and what to do", async () => {
  open([item("updates", "node", "node-a", "unknown", "the last check did not finish")]);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Updates installed: Unknown" }));
  expect(await screen.findByText("Found: the last check did not finish")).toBeInTheDocument();
  expect(screen.getByText(/upload an OS patch file and check with it/)).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Open security patches" })).toBeInTheDocument();
});

it("hides passing checks with only problems and opens the encrypt dialog for a VM", async () => {
  open();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("tab", { name: "Cluster (1)" }));
  expect(screen.getByLabelText("Two-step sign-in: Passed")).toBeInTheDocument();
  await user.click(screen.getByRole("switch", { name: "Only problems" }));
  expect(screen.queryByLabelText("Two-step sign-in: Passed")).not.toBeInTheDocument();
  await user.click(screen.getByRole("tab", { name: "VMs (1)" }));
  expect(screen.queryByLabelText("VM Secure Boot: Passed")).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "VM disk encryption: Failed" }));
  await user.click(await screen.findByRole("button", { name: "Encrypt VM…" }));
  expect(await screen.findByRole("alertdialog", { name: /web/ })).toBeInTheDocument();
});

it("says when a tab has nothing to show", async () => {
  open([item("vm-tpm", "vm", "web", "pass")], 100);
  expect(await screen.findByRole("tab", { name: "VMs (0)" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const user = userEvent.setup();
  await user.click(screen.getByRole("tab", { name: "Nodes (0)" }));
  await waitFor(() => expect(screen.getByText("No nodes to check.")).toBeInTheDocument());
});

// 계획 105: 호스트 신뢰 항목 문구와 클러스터 모드의 설정 링크
it("names the host trust checks and links the cluster mode to its settings", async () => {
  open(
    [
      item("host-trust", "cluster", "cluster", "warn", "host trust is audit"),
      item("host-tpm", "node", "node-a", "pass"),
      item("measured-boot", "node", "node-a", "pass"),
      item("ima", "node", "node-a", "warn"),
      item("kernel-lockdown", "node", "node-a", "fail"),
      item("module-sig", "node", "node-a", "fail"),
      item("node-trust", "node", "node-a", "fail", "untrusted (PCR changed: 4)"),
    ],
    60,
  );
  const user = userEvent.setup();
  const row = (await screen.findByRole("rowheader", { name: "node-a" })).closest("tr")!;
  expect(within(row).getByLabelText("Node TPM 2.0: Passed")).toBeInTheDocument();
  expect(within(row).getByLabelText("Measured boot: Passed")).toBeInTheDocument();
  expect(within(row).getByRole("button", { name: "IMA appraisal: Warning" })).toBeInTheDocument();
  expect(within(row).getByRole("button", { name: "Kernel lockdown: Failed" })).toBeInTheDocument();
  expect(
    within(row).getByRole("button", { name: "Kernel module signatures enforced: Failed" }),
  ).toBeInTheDocument();
  await user.click(
    within(row).getByRole("button", { name: "Host trust (TPM attestation): Failed" }),
  );
  expect(await screen.findByText("Found: untrusted (PCR changed: 4)")).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Open node" })).toHaveAttribute("href", "/nodes/node-a");
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("tab", { name: /Cluster/ }));
  await user.click(await screen.findByRole("button", { name: "Host trust mode: Warning" }));
  expect(await screen.findByRole("link", { name: "Open host trust settings" })).toHaveAttribute(
    "href",
    "/settings#card-host-trust",
  );
});

// 계획 106: 기밀 컴퓨팅 항목 문구와 기밀 VM 항목의 고치기 링크
it("names the confidential computing checks and links a VM to its security settings", async () => {
  open(
    [
      item("cvm-firmware-same", "cluster", "cluster", "warn", "SEV-SNP firmware differs: a, b"),
      item("cvm-support", "node", "node-a", "warn", "SEV-SNP: no /dev/sev"),
      item("vm-confidential", "vm", "web", "warn", "could run as a confidential VM"),
    ],
    90,
  );
  const user = userEvent.setup();
  const row = (await screen.findByRole("rowheader", { name: "node-a" })).closest("tr")!;
  expect(
    within(row).getByRole("button", { name: "Confidential computing (SEV-SNP or TDX): Warning" }),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("tab", { name: /VMs/ }));
  await user.click(await screen.findByRole("button", { name: "Confidential VM: Warning" }));
  expect(await screen.findByRole("link", { name: "Edit VM security" })).toHaveAttribute(
    "href",
    "/vms/web/edit?section=security",
  );
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("tab", { name: /Cluster/ }));
  expect(
    await screen.findByRole("button", { name: "Same confidential VM firmware: Warning" }),
  ).toBeInTheDocument();
});

it("shows what was found in the language of the screen", () => {
  const ko = i18n.getFixedT("ko");
  expect(detailText(ko, "host trust is off")).toBe("호스트 신뢰가 비활성화됨");
  expect(detailText(ko, "34 security advisories are not installed")).toBe(
    "설치하지 않은 보안 공지 34건",
  );
  expect(detailText(ko, "50+ packages can be upgraded")).toBe("업그레이드할 수 있는 패키지 50+개");
  // 까닭 여럿은 "; "로 이어 온다
  expect(
    detailText(ko, "the policy allows tokens without expiry; 2 API token(s) never expire"),
  ).toBe("정책이 만료 기한 없는 토큰을 허용함 · 만료 기한이 없는 API 토큰 2개");
  // 프로그램의 오류와 커널이 쓰는 이름은 그대로 둔다
  expect(detailText(ko, "lockdown failed: sshd: exit 1; retry")).toBe(
    "잠금 모드 적용 실패: sshd: exit 1; retry",
  );
  expect(detailText(ko, "spectre_v2, mds")).toBe("spectre_v2, mds");
});

// 서버의 글은 `baseline.rs`에서 온다. 새 글을 더하고 번역을 빠뜨리면 한국어 화면에 영어가 나온다.
it("knows every text of the server", () => {
  const source = readFileSync(resolve("../crates/orbivisor-types/src/baseline.rs"), "utf8");
  const code = source
    .slice(0, source.indexOf("#[cfg(test)]"))
    .split("\n")
    .filter((line) => !line.trim().startsWith("//"))
    .join("\n");
  const texts = [...code.matchAll(/"([^"]*)"/g)]
    .map((m) => m[1]!)
    .filter((text) => /[a-z] [a-zA-Z]/.test(text) && !/^unknown \w+ check/.test(text));
  expect(texts.length).toBeGreaterThan(50);
  const ko = i18n.getFixedT("ko");
  const missing = texts.filter((text) => {
    const sample = text.replace("{}{}", "50+").replace(/\{\w*\}/g, "7");
    return !/[가-힣]/.test(detailText(ko, sample));
  });
  expect(missing).toEqual([]);
});
