import { render, screen } from "@testing-library/react";
import { Suspense } from "react";

import { vm } from "@/test/fixtures";
import { VmConsole } from "@/vms/lazyConsole";

vi.mock("@/vms/VmConsole", () => ({ default: () => <p>screen</p> }));
vi.mock("@/vms/ContainerConsole", () => ({ default: () => <p>terminal</p> }));

it.each([
  [undefined, "screen"],
  [{}, "terminal"],
])("opens the console that fits (container: %o)", async (container, shown) => {
  const it = vm("web", "running");
  it.spec.container = container;
  render(
    <Suspense>
      <VmConsole vm={it} />
    </Suspense>,
  );
  expect(await screen.findByText(shown)).toBeInTheDocument();
});
