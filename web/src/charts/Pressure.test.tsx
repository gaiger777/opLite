import { screen } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import { NodePressure, VmPressure } from "@/charts/Pressure";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

it("shows the latest wait metrics and hides unknown ones", async () => {
  server.use(
    http.get(apiUrl("/nodes/:key/metrics"), () =>
      HttpResponse.json({
        node: "n1",
        samples: [{ t: 1, cpu: 10, cpu_steal: 3.25, disk_latency_ms: 12.4 }],
        unreachable: [],
        unsupported: [],
      }),
    ),
    http.get(apiUrl("/vms/:key/metrics"), () =>
      HttpResponse.json({
        vm: "v1",
        samples: [{ t: 1, cpu: 10, cpu_wait: 25, disk_latency_ms: 0.5 }],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  renderPage(
    <>
      <NodePressure node="node-a" />
      <VmPressure vm="v1" />
    </>,
  );
  expect(await screen.findByText("3.3 %")).toBeInTheDocument();
  expect(screen.getByText("12 ms")).toBeInTheDocument();
  // iowait를 모르면 그 칸이 없다
  expect(screen.queryByText(/I\/O wait/)).not.toBeInTheDocument();
  expect(await screen.findByText("25.0 %")).toBeInTheDocument();
  expect(screen.getByText("0.50 ms")).toBeInTheDocument();
});

it("shows nothing when no wait metric is known", async () => {
  server.use(
    http.get(apiUrl("/vms/:key/metrics"), () =>
      HttpResponse.json({
        vm: "v1",
        samples: [{ t: 1, cpu: 1 }],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  const { container } = renderPage(<VmPressure vm="v1" />);
  await new Promise((r) => setTimeout(r, 100));
  expect(container.querySelector("[data-pressure]")).toBeNull();
});

it("shows reclaimed memory only when there is some", async () => {
  server.use(
    http.get(apiUrl("/vms/:key/metrics"), () =>
      HttpResponse.json({
        vm: "v1",
        samples: [
          {
            t: 1,
            memory: { compressed_mib: 512, swapped_mib: 0, balloon_mib: 256, refault_bps: 0 },
          },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  renderPage(<VmPressure vm="v1" />);
  expect(await screen.findByText("512 MiB")).toBeInTheDocument();
  expect(screen.getByText("256 MiB")).toBeInTheDocument();
  expect(screen.queryByText(/Swapped/)).not.toBeInTheDocument();
  expect(screen.queryByText(/Read back/)).not.toBeInTheDocument();
});
