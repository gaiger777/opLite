// 백업 보관 미리보기(계획 120): 본문은 일정·보존만으로 성립하고, 달력·문장은 서버 답을 칠하기만 한다.
import { render, screen } from "@testing-library/react";

import { previewBody, type Preview, RetentionPreview } from "@/backups/create/RetentionPreview";
import type { JobValues } from "@/backups/create/job";
import { emptyForm } from "@/backups/jobs";
import i18n from "@/i18n";

const values = (patch: Partial<JobValues> = {}): JobValues =>
  ({
    ...emptyForm(""),
    at: "03:00",
    keep: { last: "7", daily: "", weekly: "4", monthly: "" },
    nameAuto: true,
    ...patch,
  }) as JobValues;

it("asks with schedule and retention even without a name or pool", () => {
  expect(previewBody(values(), 0)).toEqual({
    schedule: { at: "03:00", days: [] },
    keep: { last: 7, daily: 0, weekly: 4, monthly: 0 },
    vms: { all: true },
  });
  // UTC로 옮긴 시각(서울 +9시간)
  expect(previewBody(values(), 9 * 60)?.schedule.at).toBe("18:00");
  // 고른 VM이 없으면 VM 수는 묻지 않는다
  expect(previewBody(values({ target: "names", names: "" }), 0)).not.toHaveProperty("vms");
  expect(previewBody(values({ fullEvery: "6" }), 0)?.full_every).toBe(6);
});

it("does not ask while the time or retention is not a value", () => {
  expect(previewBody(values({ at: "" }), 0)).toBeNull();
  expect(
    previewBody(values({ keep: { last: "x", daily: "", weekly: "", monthly: "" } }), 0),
  ).toBeNull();
  expect(previewBody(values({ fullEvery: "-1" }), 0)).toBeNull();
});

it("draws kept and deleted days and says what remains", () => {
  const day = 86_400;
  const from = Math.floor(new Date(2026, 11, 17, 12).getTime() / 1000);
  const preview: Preview = {
    from,
    to: from + 10 * day,
    kept: 2,
    vms: 3,
    estimate: { bytes: 6 * 1024 ** 3, sized_vms: 2 },
    runs: Array.from({ length: 10 }, (_, i) => ({
      at: from + i * day + 3600,
      full: true,
      ...(i < 8 && { deleted_at: from + (i + 2) * day + 3600 }),
    })),
  };
  const { container } = render(<RetentionPreview t={i18n.t} preview={preview} language="en" />);
  expect(
    screen.getByText(
      "Over the next 10 days each VM gets 10 backups and 2 remain at the end (the oldest from about 2 days earlier).",
    ),
  ).toBeInTheDocument();
  expect(
    screen.getByText(/3 VMs → 6 backups kept, about 6(\.0)? GiB of storage/),
  ).toBeInTheDocument();
  expect(container.querySelectorAll('[data-cell="kept"]')).toHaveLength(2);
  expect(container.querySelectorAll('[data-cell="dropped"]')).toHaveLength(8);
  // 늘 전체 백업이면 전체 표시는 없다
  expect(screen.queryByText("full backup")).toBeNull();
});
