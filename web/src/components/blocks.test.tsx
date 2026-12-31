// 계획 85-1의 작은 공용 부품: 사실 한 줄·상세 배치·구획·사용 막대·파일 고르기
import { createEvent, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { DetailLayout, DetailSlot } from "@/components/DetailLayout";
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
  it("interleaves slots by their stack number when it collapses to one column", () => {
    const { container } = render(
      <DetailLayout
        stack
        aside={
          <>
            <DetailSlot>preview</DetailSlot>
            <DetailSlot stack={2}>recent tasks</DetailSlot>
          </>
        }
      >
        <DetailSlot stack={1}>usage</DetailSlot>
        <DetailSlot stack={3}>hardware</DetailSlot>
      </DetailLayout>,
    );
    // 한 칸일 때 두 칸의 구획이 한 줄로 풀리고 번호가 작은 것부터 온다(번호 없는 구획은 맨 뒤)
    const layout = container.querySelector("[data-slot=detail-layout]")!;
    const columns = [...layout.children].filter((c) => c.getAttribute("role") !== "separator");
    expect(columns.map((c) => c.className.includes("max-xl:contents"))).toEqual([true, true]);
    const order = (text: string) =>
      [...layout.querySelectorAll("[data-slot=detail-slot]")]
        .find((el) => el.textContent === text)!
        .className.match(/max-xl:order-\d/)![0];
    expect(["usage", "recent tasks", "hardware", "preview"].map(order)).toEqual([
      "max-xl:order-1",
      "max-xl:order-2",
      "max-xl:order-3",
      "max-xl:order-4",
    ]);
  });

  it("puts the main column at two thirds beside a named side column, capped at 1440px", async () => {
    const { container } = render(
      <DetailLayout aside={<p>recent tasks</p>} asideLabel="At a glance">
        <p>usage</p>
      </DetailLayout>,
    );
    const root = container.firstElementChild!;
    // 1280px 아래는 한 칸(옆 칸이 아래로), 그 위는 주 칸 2 : 옆 칸 1이고 그 사이를 끌어 폭을 바꾼다
    expect(root).toHaveClass("grid-cols-1", "max-w-[1440px]");
    expect(root).toHaveClass("xl:grid-cols-[minmax(0,1fr)_var(--side-w,var(--side))]");
    expect(root).toHaveClass("[--side:calc((100%-2*var(--gap))/3)]");
    expect(screen.getByRole("separator", { name: "Resize" })).toHaveClass("hidden", "xl:flex");
    expect(screen.getByRole("group", { name: "At a glance" })).toHaveTextContent("recent tasks");
    await expectNoAxeViolations(container);
  });

  it("keeps the width cap without a side column", () => {
    const { container } = render(<DetailLayout>only</DetailLayout>);
    expect(container.firstElementChild).toHaveClass("max-w-[1440px]");
    expect(screen.queryByRole("separator")).toBeNull();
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
  it("is one line: a bar, then the amount and the percentage — the row name only for screen readers", async () => {
    const { container } = render(
      <UsageBar label="Pool local on svc01" value={6} total={38.6} text="6.0 / 38.6 GiB" />,
    );
    const meter = screen.getByRole("meter", { name: "Pool local on svc01 Used" });
    expect(meter).toHaveAttribute("aria-valuenow", "16");
    expect(meter).toHaveAttribute("aria-valuetext", "Used 16 %, 6.0 / 38.6 GiB");
    // 보이는 글은 이것 하나다: "Used"도, 같은 값의 둘째 줄도 없다
    expect(meter.textContent).toBe("6.0 / 38.6 GiB · 16 %");
    expect(meter).toHaveClass("flex", "items-center", "whitespace-nowrap");
    expect(meter.children).toHaveLength(2);
    expect(meter.querySelectorAll("[data-part=fill]")).toHaveLength(1);
    await expectNoAxeViolations(container);
  });

  it("shows only the percentage without an amount, and a dash when the total is unknown", () => {
    const { rerender } = render(<UsageBar label="CPU" value={1} total={4} />);
    expect(screen.getByRole("meter", { name: "CPU Used" }).textContent).toBe("25 %");
    rerender(<UsageBar label="CPU" value={0} total={0} />);
    expect(screen.getByRole("meter", { name: "CPU Used" }).textContent).toBe("—");
  });

  it("warns in words past 80 % and draws allocation in the neutral colour", () => {
    const { rerender } = render(<UsageBar label="Memory" value={90} total={100} />);
    const used = screen.getByRole("meter", { name: "Memory Used" });
    expect(used).toHaveAttribute("data-level", "warn");
    expect(used.textContent).toBe("90 %Warning");
    rerender(<UsageBar label="Memory" kind="alloc" value={2} total={8} text="2 / 8 GiB" />);
    const alloc = screen.getByRole("meter", { name: "Memory Allocated" });
    expect(alloc.textContent).toBe("2 / 8 GiB · 25 %");
    expect(alloc.querySelector<HTMLElement>("[data-part=fill]")!.style.background).toBe(
      "var(--alloc)",
    );
    // 넘친 할당은 빗금 막대와 짧은 배수 글
    rerender(<UsageBar label="vCPU" kind="alloc" value={6} total={4} />);
    expect(screen.getByRole("meter", { name: "vCPU Allocated" }).textContent).toBe("150 %×1.5");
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
    // 이름은 이름표 하나다 — 칸의 글이나 고른 파일 이름이 섞이지 않는다
    expect(input).toHaveAccessibleName("File");
    // 칸 어디를 눌러도 파일 고르기가 열린다(입력을 대신 누른다)
    const opened = vi.spyOn(HTMLInputElement.prototype, "click");
    await user.click(screen.getByText("Drop a file here, or"));
    expect(opened).toHaveBeenCalledTimes(1);
    opened.mockRestore();
    expect(screen.getByText("Drop a file here, or")).toBeVisible();
    expect(screen.getByText("Choose a file")).toBeVisible();
    await user.tab();
    expect(input).toHaveFocus();
    await user.upload(input, iso);
    // 고른 뒤에는 이름과 크기
    expect(screen.getByText("alpine.iso")).toBeVisible();
    expect(container).toHaveTextContent("2 KiB");
    expect(screen.getByText("Choose another file")).toBeVisible();
    expect(input).toHaveAccessibleName("File");
    await expectNoAxeViolations(container);
  });

  it("takes a dropped file and refuses one of the wrong type with a reason", () => {
    render(<Harness accept=".iso" />);
    const zone = screen.getByLabelText("File").closest("[data-slot=file-picker]")!;
    fireEvent.dragOver(zone);
    expect(zone).toHaveAttribute("data-over");
    // 칸 안의 글 위로 옮겨 갈 때의 dragleave에는 꺼지지 않는다(깜박임)
    const leaveTo = (to: Element) => {
      const event = createEvent.dragLeave(zone);
      Object.defineProperty(event, "relatedTarget", { value: to });
      fireEvent(zone, event);
    };
    leaveTo(screen.getByText("Choose a file"));
    expect(zone).toHaveAttribute("data-over");
    leaveTo(document.body);
    expect(zone).not.toHaveAttribute("data-over");
    fireEvent.dragOver(zone);
    fireEvent.drop(zone, { dataTransfer: { files: [new File(["x"], "disk.qcow2")] } });
    expect(zone).not.toHaveAttribute("data-over");
    expect(screen.getByRole("status")).toHaveTextContent("Only .iso files can go here.");
    expect(screen.queryByText("disk.qcow2")).not.toBeInTheDocument();
    fireEvent.drop(zone, { dataTransfer: { files: [iso] } });
    expect(screen.getByText("alpine.iso")).toBeVisible();
    expect(screen.getByRole("status")).toBeEmptyDOMElement();
  });

  it("checks the type of a chosen file too and lets the same file be chosen again", async () => {
    const seen: string[] = [];
    function Counting() {
      const [file, setFile] = useState<File | null>(null);
      return (
        <Field id="f" label="File">
          <FilePicker
            id="f"
            file={file}
            accept=".iso"
            onChange={(f) => {
              seen.push(f?.name ?? "none");
              setFile(f);
            }}
          />
        </Field>
      );
    }
    // `accept`를 무시하고 고른 파일(파일 고르기 창의 "모든 파일")
    const user = userEvent.setup({ applyAccept: false });
    render(<Counting />);
    const input = screen.getByLabelText<HTMLInputElement>("File");
    await user.upload(input, new File(["x"], "disk.qcow2"));
    expect(seen).toEqual([]);
    expect(screen.getByRole("status")).toHaveTextContent("Only .iso files can go here.");
    await user.upload(input, iso);
    expect(input.value).toBe("");
    // 같은 파일을 다시 골라도 받는다(입력 값을 비워 둔다)
    await user.upload(input, iso);
    expect(seen).toEqual(["alpine.iso", "alpine.iso"]);
    expect(screen.getByRole("status")).toBeEmptyDOMElement();
  });

  it("accepts MIME patterns as well as extensions", () => {
    function Mime() {
      const [file, setFile] = useState<File | null>(null);
      return (
        <Field id="f" label="File">
          <FilePicker
            id="f"
            file={file}
            onChange={setFile}
            accept="image/*, application/x-tar,.iso"
          />
        </Field>
      );
    }
    render(<Mime />);
    const zone = screen.getByLabelText("File").closest("[data-slot=file-picker]")!;
    const drop = (file: File) => fireEvent.drop(zone, { dataTransfer: { files: [file] } });
    drop(new File(["x"], "logo.png", { type: "image/png" }));
    expect(screen.getByText("logo.png")).toBeVisible();
    drop(new File(["x"], "backup.tar", { type: "application/x-tar" }));
    expect(screen.getByText("backup.tar")).toBeVisible();
    drop(new File(["x"], "alpine.iso"));
    expect(screen.getByText("alpine.iso")).toBeVisible();
    drop(new File(["x"], "notes.txt", { type: "text/plain" }));
    expect(screen.queryByText("notes.txt")).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent(
      "Only image/*, application/x-tar,.iso files",
    );
  });

  it("marks the zone when the field has an error", () => {
    render(<Harness error="uploads.errors.file" />);
    expect(screen.getByLabelText("File")).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByLabelText("File").closest("[data-slot=file-picker]")).toHaveClass(
      "border-destructive",
    );
  });
});
