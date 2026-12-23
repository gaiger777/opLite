// 근거 표(계획 146): 서버가 지은 표를 답 아래에 그린다 — 칸 이름·값 낱말은 이 화면의 언어로, 이름 칸은 같은 출처 경로일 때만
// 링크, 값은 글자로만.
import { screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { AiEvidence } from "@/assistant/api";
import { ConversationView } from "@/assistant/Conversation";
import { seq } from "@/assistant/fixtures";
import { reduceAll } from "@/assistant/reducer";
import i18n from "@/i18n";
import { renderPage } from "@/test/render";

const SEARCH: AiEvidence = {
  id: "e1",
  tool: "find_objects",
  label: "Inventory search",
  code: "inventory_search",
  api: "GET /inventory/search",
  href: "/inventory",
  table: {
    columns: [
      { code: "kind", label: "Kind", kind: "object_kind" },
      { code: "name", label: "Name", kind: "text" },
      { code: "phase", label: "State", kind: "vm_phase" },
      { code: "node", label: "Node", kind: "text" },
      { code: "memory_mib", label: "Memory (MiB)", kind: "number" },
      { code: "brand_new", label: "Brand new", kind: "text" },
    ],
    rows: [
      {
        cells: ["vm", "web-1", "running", "svc01", "512", "x"],
        href: "/vms/web-1",
      },
      {
        cells: ["vm", "evil‮", "weird_state", null, null, null],
        href: "javascript:alert(1)",
      },
    ],
    more: 3,
  },
};

function show(...evidence: AiEvidence[]) {
  const state = reduceAll(
    seq([
      { type: "turn_start", turn: 1 },
      { type: "user", text: "vm 목록 알려줘" },
      ...evidence.map((e) => ({ type: "evidence" as const, evidence: e })),
      { type: "text", text: "VM 2대가 있습니다 [e1]." },
      { type: "turn_end", stop_reason: "end_turn" },
    ]),
  );
  const out = renderPage(<ConversationView state={state} owner onCard={() => {}} />, {
    path: "*",
    url: "/",
  });
  return out;
}

/** 답이 그려질 때까지 기다린 뒤 표(없으면 null) */
async function figure(container: HTMLElement) {
  await screen.findByText(/VM 2대가 있습니다/);
  return container.querySelector<HTMLElement>("[data-evidence-table]");
}

describe("근거 표", () => {
  beforeEach(() => i18n.changeLanguage("ko"));
  afterEach(() => i18n.changeLanguage("en"));

  it("칸 이름과 값 낱말을 한국어로, 이름은 링크로 그린다", async () => {
    const { container } = show(SEARCH);
    const table = await figure(container);
    expect(table).not.toBeNull();
    const t = within(table!);
    for (const head of ["종류", "이름", "상태", "노드", "메모리(MiB)", "Brand new"]) {
      expect(t.getByRole("columnheader", { name: head })).toBeInTheDocument();
    }
    expect(t.getByText("실행 중")).toBeInTheDocument();
    expect(t.getAllByText("VM")).toHaveLength(2);
    expect(t.getByRole("link", { name: "web-1" })).toHaveAttribute("href", "/vms/web-1");
    // 모르는 낱말은 그대로, 위험한 href는 링크가 아니고, 보이지 않는 문자는 빠진다
    expect(t.getByText("weird_state")).toBeInTheDocument();
    expect(t.queryByRole("link", { name: /evil/ })).toBeNull();
    expect(t.getByText("evil")).toBeInTheDocument();
    // 줄 수와 전체 보기
    expect(t.getByText(/외 3개/)).toBeInTheDocument();
    expect(t.getByRole("link", { name: "전체 보기" })).toHaveAttribute("href", "/inventory");
  });

  it("표가 없거나 빈 근거는 그리지 않는다", async () => {
    const plain: AiEvidence = { ...SEARCH, id: "e1", table: undefined };
    const { container } = show(plain);
    expect(await figure(container)).toBeNull();
    // 근거 목록은 그대로
    expect(screen.getByText("근거")).toBeInTheDocument();
  });

  it("시각 칸은 정확한 시각으로", async () => {
    const at = new Date(2026, 11, 23, 9, 5, 7).getTime();
    const tasks: AiEvidence = {
      ...SEARCH,
      table: {
        columns: [
          { code: "state", label: "State", kind: "task_state" },
          { code: "started_at", label: "Started", kind: "time" },
        ],
        rows: [{ cells: ["succeeded", String(at)], href: "/tasks?task=t1" }],
        more: 0,
      },
    };
    const { container } = show(tasks);
    const t = within((await figure(container))!);
    // 이름 칸이 없으면 첫 칸이 줄 링크다
    expect(t.getByRole("link", { name: "성공" })).toHaveAttribute("href", "/tasks?task=t1");
    expect(t.getByText("2026-12-23 09:05:07")).toBeInTheDocument();
    expect(t.queryByText(/외/)).toBeNull();
  });
});
