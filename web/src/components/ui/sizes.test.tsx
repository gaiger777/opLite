// 팝업 크기 단계(계획 85): 단계 → 폭, 그리고 어느 화면도 대화상자·서랍에 폭을 따로 쓰지 않는다
import { render, screen } from "@testing-library/react";

import { FormDialog } from "@/components/FormDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { DIALOG_SIZE, SHEET_SIZE } from "@/components/ui/sizes";

/** `sm:max-w-[clamp(min, vw, max)]`(서랍은 `sm:[--sheet-w:clamp(…)]`)의 세 값(rem·vw·rem) */
function clampOf(cls: string) {
  const m = /^sm:(?:max-w-\[|\[--sheet-w:)clamp\(([\d.]+)rem,([\d.]+)vw,([\d.]+)rem\)\]$/.exec(cls);
  if (!m) throw new Error(`not a clamp tier: ${cls}`);
  return { min: +m[1]!, vw: +m[2]!, max: +m[3]! };
}
/** 그 창 폭에서의 폭(px, 1rem = 16px) */
const at = (cls: string, viewport: number) => {
  const { min, vw, max } = clampOf(cls);
  return Math.min(max * 16, Math.max(min * 16, (viewport * vw) / 100));
};

it("scales every tier with the viewport between a minimum and a maximum", () => {
  for (const sizes of [
    [DIALOG_SIZE.sm, DIALOG_SIZE.md, DIALOG_SIZE.lg, DIALOG_SIZE.xl],
    [SHEET_SIZE.sm, SHEET_SIZE.md, SHEET_SIZE.lg, SHEET_SIZE.xl],
  ]) {
    for (const viewport of [1024, 1440, 1920, 2560]) {
      const widths = sizes.map((cls) => at(cls, viewport));
      // 단계가 오를수록 넓다
      expect(widths).toEqual([...widths].sort((a, b) => a - b));
      expect(new Set(widths).size).toBe(widths.length);
    }
    for (const cls of sizes) {
      // 큰 화면에서 커지고(1440 → 2560), 최대를 넘지 않는다
      expect(at(cls, 2560)).toBeGreaterThan(at(cls, 1024));
      expect(at(cls, 5120)).toBe(clampOf(cls).max * 16);
    }
  }
  // 예전 고정 폭(384px)보다 넓다 — 1920에서 짧은 폼 576px, 긴 폼 896px, 자료가 많은 것 1190px
  expect(at(DIALOG_SIZE.md, 1920)).toBe(576);
  expect(at(DIALOG_SIZE.lg, 1920)).toBe(896);
  expect(at(DIALOG_SIZE.xl, 1920)).toBeCloseTo(1190.4);
  expect(at(DIALOG_SIZE.xl, 2560)).toBe(1344);
  expect(at(SHEET_SIZE.lg, 1920)).toBe(768);
  // 휴대폰(sm 미만)에는 걸리지 않는다 — 화면 폭을 채운다
  for (const cls of [...Object.values(DIALOG_SIZE), ...Object.values(SHEET_SIZE)]) {
    expect(cls.split(" ").every((c) => c.startsWith("sm:"))).toBe(true);
  }
});

it("applies the tier of the size prop (dialogs default to md, form sheets to lg)", () => {
  const { unmount } = render(
    <Dialog open>
      <DialogContent aria-describedby={undefined}>
        <DialogTitle>Plain</DialogTitle>
      </DialogContent>
    </Dialog>,
  );
  expect(screen.getByRole("dialog", { name: "Plain" })).toHaveClass(DIALOG_SIZE.md);
  expect(screen.getByRole("dialog", { name: "Plain" })).toHaveAttribute("data-size", "md");
  unmount();

  const form = (Box: typeof FormDialog, size?: "lg" | "xl") => (
    <Box title="Form" submitLabel="Save" size={size} onClose={() => {}} onSubmit={async () => {}}>
      <Field id="a" label="A">
        <input id="a" />
      </Field>
      <p>note</p>
    </Box>
  );
  const first = render(form(FormDialog));
  expect(screen.getByRole("dialog", { name: "Form" })).toHaveClass(DIALOG_SIZE.md);
  first.unmount();
  const wide = render(form(FormDialog, "lg"));
  const dialog = screen.getByRole("dialog", { name: "Form" });
  expect(dialog).toHaveClass(DIALOG_SIZE.lg);
  // 넓어지면 단순한 칸만 두 줄로, 그 밖의 것은 줄 전체(그릇 폭을 보는 container query)
  const body = dialog.querySelector("[data-slot=form-dialog-body]")!;
  expect(body).toHaveClass("@container");
  const grid = body.querySelector("fieldset")!;
  expect(grid).toHaveClass("@[44rem]:grid-cols-2", "@[44rem]:[&>:not([data-slot=field])]:col-span-full");
  expect(screen.getByLabelText("A").closest("[data-slot=field]")).toBeInTheDocument();
  wide.unmount();

  const sheet = render(form(CreateSheet));
  expect(screen.getByRole("dialog", { name: "Form" })).toHaveClass(SHEET_SIZE.lg, "w-full");
  sheet.unmount();
  render(form(CreateSheet, "xl"));
  expect(screen.getByRole("dialog", { name: "Form" })).toHaveClass(SHEET_SIZE.xl);
});

it("sizes side sheets only (a bottom sheet spans the screen)", () => {
  const { unmount } = render(
    <Sheet open>
      <SheetContent size="xl" aria-describedby={undefined}>
        <SheetTitle>Side</SheetTitle>
      </SheetContent>
    </Sheet>,
  );
  expect(screen.getByRole("dialog", { name: "Side" })).toHaveClass(SHEET_SIZE.xl);
  unmount();
  render(
    <Sheet open>
      <SheetContent side="bottom" aria-describedby={undefined}>
        <SheetTitle>Bottom</SheetTitle>
      </SheetContent>
    </Sheet>,
  );
  expect(screen.getByRole("dialog", { name: "Bottom" }).className).not.toContain("clamp(");
});

// 원본을 훑는 규칙 시험: 대화상자·서랍을 쓰는 곳은 폭을 따로 쓰지 않고 `size`를 고른다.
it("has no call site with an ad-hoc width on a dialog or a sheet", () => {
  const sources = import.meta.glob<string>("/src/**/*.tsx", {
    query: "?raw",
    import: "default",
    eager: true,
  });
  /** 까닭이 있는 예외(파일 → 그 폭) */
  const ALLOWED: Record<string, string> = {
    // 휴대폰의 주 메뉴 서랍: 사이드바와 같은 고정 폭
    "/src/layout/AppLayout.tsx": "w-72",
  };
  const tag =
    /<(DialogContent|SheetContent|AlertDialogContent|FormDialog|CreateSheet|ConfirmDialog)\b([^>]*)>/g;
  const width = /(?:^|[\s"'`])(?:[a-z-]+:)*(?:max-w-|min-w-|w-\[|w-\d)[^\s"'`]*/g;
  const found: string[] = [];
  let sites = 0;
  for (const [file, text] of Object.entries(sources)) {
    if (file.includes(".test.") || file.startsWith("/src/components/ui/")) {
      continue;
    }
    for (const m of text.matchAll(tag)) {
      sites += 1;
      for (const w of m[2]!.match(width) ?? []) {
        const cls = w.replace(/^[\s"'`]/, "");
        if (ALLOWED[file] !== cls) {
          found.push(`${file}: <${m[1]}> ${cls}`);
        }
      }
    }
  }
  expect(sites).toBeGreaterThan(150);
  expect(found).toEqual([]);
});
