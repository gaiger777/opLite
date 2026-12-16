import { fireEvent, render, screen } from "@testing-library/react";

import { applyGuides, readGuides, useGuides } from "@/lib/guides";

afterEach(() => {
  localStorage.clear();
  delete document.documentElement.dataset.guides;
});

function Probe() {
  const { guides, setGuides } = useGuides();
  return <button onClick={() => setGuides(guides === "on" ? "off" : "on")}>{guides}</button>;
}

it("shows explanations unless turned off", () => {
  expect(readGuides()).toBe("on");
  localStorage.setItem("opl.guides", "off");
  expect(readGuides()).toBe("off");
  localStorage.setItem("opl.guides", "junk");
  expect(readGuides()).toBe("on");
});

it("marks the document so css hides intro bands and empty-state pictures", () => {
  applyGuides("off");
  expect(document.documentElement.dataset.guides).toBe("off");
  applyGuides("on");
  expect(document.documentElement.dataset.guides).toBeUndefined();
});

it("saves the choice and applies it at once", () => {
  render(<Probe />);
  fireEvent.click(screen.getByRole("button", { name: "on" }));
  expect(screen.getByRole("button", { name: "off" })).toBeInTheDocument();
  expect(localStorage.getItem("opl.guides")).toBe("off");
  expect(document.documentElement.dataset.guides).toBe("off");
});
