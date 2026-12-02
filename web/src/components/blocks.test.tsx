// 계획 85-1의 작은 공용 부품: 사실 한 줄·상세 배치·구획·사용 막대·파일 고르기
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { DetailLayout } from "@/components/DetailLayout";
import { FactsLine } from "@/components/FactsLine";
import { Field } from "@/components/Field";
import { FilePicker } from "@/components/FilePicker";
import { ResourceHeader } from "@/components/ResourceHeader";
import { Section } from "@/components/Section";
import { UsageBar } from "@/components/UsageBar";
import { expectNoAxeViolations } from "@/test/axe";

describe("FactsLine", () => {
  it("lists facts on one line, naming each for screen readers and skipping unknown ones", async () => {
    const { container } = render(
      <FactsLine
        facts={[
          { label: "Node", value: "svc01" },
          { label: "vCPUs", value: "1 vCPU" },
          { label: "Address", value: null },
          { label: "Folder", value: "/prod", showLabel: true },
          { label: "HA", value: false },
        ]}
      />,
    );
    const terms = screen.getAllByRole("term").map((el) => el.textContent);
    const values = screen.getAllByRole("definition").map((el) => el.textContent);
    expect(terms).toEqual(["Node", "vCPUs", "Folder"]);
    expect(values).toEqual(["svc01", "1 vCPU", "/prod"]);
    // 이름은 읽어 주기에만(값이 스스로 말한다), `showLabel`이면 보인다
    expect(screen.getByText("Node")).toHaveClass("sr-only");
    expect(screen.getByText("Folder")).not.toHaveClass("sr-only");
    // 나눔 점은 사이에만(앞·끝에 없다), 읽어 주지 않는다
    const dots = [...container.querySelectorAll("[aria-hidden]")];
    expect(dots).toHaveLength(2);
    expect(container.querySelector("dl")!.firstElementChild!.firstElementChild!.tagName).toBe("DT");
    // 좁으면 줄을 바꾼다(가로로 넘치지 않는다)
    expect(container.querySelector("dl")).toHaveClass("flex-wrap", "min-w-0");
    await expectNoAxeViolations(container);
  });

  it("draws nothing when no fact is known", () => {
    const { container } = render(<FactsLine facts={[{ label: "Address", value: "" }]} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("replaces the summary cards under a resource header", () => {
    render(<ResourceHeader name="web" facts={[{ label: "Node", value: "svc01" }]} />);
    expect(screen.getByRole("heading", { level: 1, name: "web" })).toBeInTheDocument();
    expect(screen.getByRole("definition")).toHaveTextContent("svc01");
  });
});

describe("DetailLayout", () => {
  it("puts the main column at two thirds beside a named side column, capped at 1440px", async () => {
    const { container } = render(
      <DetailLayout aside={<p>recent tasks</p>} asideLabel="At a glance">
        <p>usage</p>
      </DetailLayout>,
    );
    const root = container.firstElementChild!;
    // 1280px 아래는 한 칸(옆 칸이 아래로), 그 위는 3칸 격자의 2 + 1
    expect(root).toHaveClass("grid-cols-1", "xl:grid-cols-3", "max-w-[1440px]");
    expect(screen.getByText("usage").parentElement).toHaveClass("xl:col-span-2", "min-w-0");
    expect(screen.getByRole("group", { name: "At a glance" })).toHaveTextContent("recent tasks");
    await expectNoAxeViolations(container);
  });

  it("keeps the width cap without a side column", () => {
    const { container } = render(<DetailLayout>only</DetailLayout>);
    expect(container.firstElementChild).toHaveClass("max-w-[1440px]");
    expect(container.firstElementChild).not.toHaveClass("xl:grid-cols-3");
    expect(container.querySelector("[data-slot=detail-aside]")).toBeNull();
  });
});

describe("Section", () => {
  it("names a region by its heading and puts actions on the title row", async () => {
    const { container } = render(
      <>
        <Section
          title="Central nodes"
          description="OVN databases run here."
          actions={<button type="button">Add a central</button>}
        >
          <p>body</p>
        </Section>
        <Section title="Advanced" level={3} card>
          <p>inner</p>
        </Section>
      </>,
    );
    const region = screen.getByRole("region", { name: "Central nodes" });
    expect(within(region).getByRole("heading", { level: 2, name: "Central nodes" })).toBeVisible();
    expect(within(region).getByText("OVN databases run here.")).toBeVisible();
    expect(within(region).getByRole("button", { name: "Add a central" })).toBeVisible();
    const inner = screen.getByRole("region", { name: "Advanced" });
    expect(within(inner).getByRole("heading", { level: 3 })).toBeInTheDocument();
    // `card`면 내용이 테두리 상자 안
    expect(within(inner).getByText("inner").parentElement).toHaveClass("border", "rounded-lg");
    await expectNoAxeViolations(container);
  });
});

describe("UsageBar", () => {
  it("draws use as a bar with the percentage and the amount", async () => {
    const { container } = render(
      <UsageBar label="Pool local on svc01" value={6} total={38.6} text="6.0 / 38.6 GiB" />,
    );
    const meter = screen.getByRole("meter", { name: "Pool local on svc01 Used" });
    expect(meter).toHaveAttribute("aria-valuenow", "16");
    expect(meter).toHaveAttribute("aria-valuetext", "Used 16 %, 6.0 / 38.6 GiB");
    expect(meter).toHaveTextContent("16 %");
    expect(container).toHaveTextContent("6.0 / 38.6 GiB");
    await expectNoAxeViolations(container);
  });

  it("warns in words past 80 % and draws allocation in the neutral colour", () => {
    const { rerender } = render(<UsageBar label="Memory" value={90} total={100} />);
    const used = screen.getByRole("meter", { name: "Memory Used" });
    expect(used).toHaveAttribute("data-level", "warn");
    expect(used).toHaveTextContent("Warning");
    rerender(<UsageBar label="Memory" kind="alloc" value={2} total={8} text="2 / 8 GiB" />);
    const alloc = screen.getByRole("meter", { name: "Memory Allocated" });
    expect(alloc).toHaveTextContent("2 / 8 GiB");
    expect(alloc.querySelector<HTMLElement>("[data-part=fill]")!.style.background).toBe(
      "var(--alloc)",
    );
    // 전체를 모르면 "—"
    rerender(<UsageBar label="Memory" value={0} total={0} />);
    expect(screen.getByRole("meter", { name: "Memory Used" })).toHaveTextContent("—");
  });
});

describe("FilePicker", () => {
  function Harness({ accept, error }: { accept?: string; error?: string }) {
    const [file, setFile] = useState<File | null>(null);
    return (
      <Field id="f" label="File" help="Pick an image." error={error}>
        {(a11y) => <FilePicker id="f" file={file} onChange={setFile} accept={accept} {...a11y} />}
      </Field>
    );
  }
  const iso = new File([new Uint8Array(2048)], "alpine.iso");

  it("is a labelled file input with a drop zone, reachable by keyboard", async () => {
    const user = userEvent.setup();
    const { container } = render(<Harness />);
    const input = screen.getByLabelText("File");
    expect(input).toHaveAttribute("type", "file");
    expect(input).toHaveAccessibleDescription("Pick an image.");
    expect(screen.getByText("Drop a file here, or")).toBeVisible();
    expect(screen.getByText("Choose a file")).toBeVisible();
    await user.tab();
    expect(input).toHaveFocus();
    await user.upload(input, iso);
    // 고른 뒤에는 이름과 크기
    expect(screen.getByText("alpine.iso")).toBeVisible();
    expect(container).toHaveTextContent("2 KiB");
    expect(screen.getByText("Choose another file")).toBeVisible();
    await expectNoAxeViolations(container);
  });

  it("takes a dropped file and refuses one of the wrong type with a reason", () => {
    render(<Harness accept=".iso" />);
    const zone = screen.getByLabelText("File").closest("[data-slot=file-picker]")!;
    fireEvent.dragOver(zone);
    expect(zone).toHaveAttribute("data-over");
    fireEvent.drop(zone, { dataTransfer: { files: [new File(["x"], "disk.qcow2")] } });
    expect(zone).not.toHaveAttribute("data-over");
    expect(screen.getByRole("status")).toHaveTextContent("Only .iso files can go here.");
    expect(screen.queryByText("disk.qcow2")).not.toBeInTheDocument();
    fireEvent.drop(zone, { dataTransfer: { files: [iso] } });
    expect(screen.getByText("alpine.iso")).toBeVisible();
    expect(screen.getByRole("status")).toBeEmptyDOMElement();
  });

  it("marks the zone when the field has an error", () => {
    render(<Harness error="uploads.errors.file" />);
    expect(screen.getByLabelText("File")).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByLabelText("File").closest("[data-slot=file-picker]")).toHaveClass(
      "border-destructive",
    );
  });
});
