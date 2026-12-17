import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { expect, it, vi } from "vitest";

import { IpMapButton, IpMapPicker } from "@/sdn/IpMapPicker";
import { apiUrl, server } from "@/test/server";

function serve(seen: string[]) {
  server.use(
    http.get(apiUrl("/networks/lan/ip-map"), ({ request }) => {
      seen.push(new URL(request.url).searchParams.get("cidr") ?? "");
      return HttpResponse.json({
        cidr: "192.168.10.0/28",
        gateway: null,
        managed: false,
        used: [{ ip: "192.168.10.5", kind: "vm", vm: "db" }],
      });
    }),
  );
}

function show(props: Partial<Parameters<typeof IpMapPicker>[0]> = {}) {
  const onPick = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <IpMapPicker
        network="lan"
        cidr="192.168.10.0/28"
        gateway="192.168.10.1"
        onPick={onPick}
        onClose={() => {}}
        {...props}
      />
    </QueryClientProvider>,
  );
  return onPick;
}

it("fills the field with a free address and shows its number", async () => {
  const seen: string[] = [];
  serve(seen);
  const onPick = show();
  const free = await screen.findByRole("gridcell", { name: ".7 / 192.168.10.7" });
  expect(seen).toEqual(["192.168.10.0/28"]);
  await userEvent.hover(free);
  expect(screen.getByTestId("ip-map-info")).toHaveTextContent(".7 / 192.168.10.7");
  await userEvent.click(free);
  await userEvent.click(screen.getByRole("button", { name: "Use this address" }));
  expect(onPick).toHaveBeenCalledWith("192.168.10.7");
});

it("does not let used addresses or the gateway be picked", async () => {
  serve([]);
  show();
  const used = await screen.findByRole("gridcell", { name: /192\.168\.10\.5 ·/ });
  expect(used.tagName).toBe("SPAN");
  expect(used).toHaveAttribute("aria-disabled");
  expect(used).toHaveAttribute("title", ".5 / 192.168.10.5 · db");
  const gateway = screen.getByRole("gridcell", { name: /192\.168\.10\.1 ·/ });
  expect(gateway.tagName).toBe("SPAN");
  await userEvent.hover(used);
  expect(screen.getByTestId("ip-map-info")).toHaveTextContent("db");
});

it("highlights the addresses several VMs would take and warns when short", async () => {
  serve([]);
  show({ value: "192.168.10.12", count: 4 });
  await screen.findByRole("grid");
  await waitFor(() =>
    expect(screen.getByText(/1 of the 4 addresses are missing/)).toBeInTheDocument(),
  );
  expect(screen.getByRole("button", { name: "Use this address" })).toBeDisabled();
  await userEvent.click(screen.getByRole("gridcell", { name: ".3 / 192.168.10.3" }));
  expect(
    screen
      .getAllByRole("gridcell")
      .filter((c) => c.getAttribute("aria-selected") === "true")
      .map((c) => c.textContent),
  ).toEqual(["3", "4", "6", "7"]);
});

it("the button needs a range on a LAN and opens the map with one", async () => {
  serve([]);
  const { rerender } = render(
    <QueryClientProvider client={new QueryClient()}>
      <IpMapButton needsRange network="lan" cidr={null} onPick={() => {}} />
    </QueryClientProvider>,
  );
  expect(screen.getByRole("button", { name: "IP map" })).toBeDisabled();
  rerender(
    <QueryClientProvider client={new QueryClient()}>
      <IpMapButton needsRange network="lan" cidr="192.168.10.0/28" onPick={() => {}} />
    </QueryClientProvider>,
  );
  await userEvent.click(screen.getByRole("button", { name: "IP map" }));
  expect(await screen.findByRole("grid")).toBeInTheDocument();
});
