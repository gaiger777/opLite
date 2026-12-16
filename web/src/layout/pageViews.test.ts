import { viewHref } from "@/layout/pageViews";

const views = {
  views: [
    { id: "vms", label: "By VM" },
    { id: "folders", label: "By folder" },
  ],
  current: "vms",
  keep: ["period", "basis"],
};

it("puts the first view at the bare path and keeps only the listed keys (plan 110-7)", () => {
  expect(viewHref("/usage", "?tab=folders&period=month&q=web&sort=name", views, "vms")).toBe(
    "/usage?period=month",
  );
  expect(viewHref("/usage", "?basis=allocated&q=web", views, "folders")).toBe(
    "/usage?tab=folders&basis=allocated",
  );
  expect(
    viewHref("/alerts", "?tab=rules&q=x", { views: views.views, current: "vms" }, "folders"),
  ).toBe("/alerts?tab=folders");
});
