import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { CEPH, LOCAL, network, NODE_A } from "@/test/builder";
import { task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { BuilderPage } from "@/vmBuilder/BuilderPage";

const NODE: Node = {
  ...NODE_A,
  status: { ...NODE_A.status, features: ["containers"], containers: { ready: true } },
};
const IMAGE = {
  id: "ubuntu-24.04-rootfs",
  title: "Ubuntu 24.04 container",
  arch: "x86_64",
  kind: "rootfs",
  min_size_bytes: 4 * 1024 ** 3,
  source: "builtin",
  volumes: [],
};

function world(node = NODE, images: object[] = [IMAGE, { ...IMAGE, id: "disk", kind: "disk" }]) {
  const rbd = {
    ...CEPH,
    id: "rbd",
    name: "rbd",
    spec: { ...CEPH.spec, backend: { kind: "rbd" as const, pool: "p", namespace: "n" } },
  };
  mockLists({
    node: [node],
    "storage-pool": [LOCAL, rbd as typeof CEPH],
    network: [network("lan")],
  });
  server.use(
    http.get(apiUrl("/image-catalog"), () => HttpResponse.json({ revision: 1, items: images })),
  );
}

const page = (query = "?kind=container") => ({ path: "/vms/-new", url: `/vms/-new${query}` });

it("creates a container from an image", async () => {
  const user = userEvent.setup();
  world();
  const bodies: Record<string, unknown>[] = [];
  server.use(
    http.post(apiUrl("/containers"), async ({ request }) => {
      bodies.push((await request.json()) as Record<string, unknown>);
      return HttpResponse.json(task("t1", "container-create", "ct"), { status: 202 });
    }),
  );
  renderPage(<BuilderPage />, page());
  expect(await screen.findByText(/shares the kernel of its node/)).toBeInTheDocument();
  // 컨테이너가 무엇이고 언제 쓰는지 먼저 알린다
  const about = screen.getByRole("region", { name: "A container is a lightweight Linux server" });
  expect(about).toHaveTextContent(/not a Kubernetes pod or a Docker container/);
  expect(
    within(about)
      .getAllByRole("term")
      .map((x) => x.textContent),
  ).toEqual(["Choose a container", "Choose a VM", "To run Docker or Kubernetes apps"]);
  // 같은 Ubuntu VM과 무엇이 다른지 표로 보인다
  const versus = within(about).getByRole("table", {
    name: "Compared with the same Ubuntu as a VM",
  });
  expect(within(versus).getByRole("row", { name: /^Memory/ })).toHaveTextContent(/About 60 MB/);
  expect(within(versus).getByRole("row", { name: /^Kernel/ })).toHaveTextContent(
    /Shares the node's kernel/,
  );
  expect(screen.getByRole("button", { name: "Help: VM or container" })).toBeInTheDocument();
  await screen.findByRole("option", { name: "Ubuntu 24.04 container" });
  // VM 디스크 이미지와, 노드가 마운트할 수 없는 RBD 풀은 고를 수 없다.
  expect(screen.getAllByRole("option", { name: /Ubuntu/ })).toHaveLength(1);
  expect(screen.queryByRole("option", { name: "rbd" })).toBeNull();

  await user.type(screen.getByLabelText("Name"), "ct");
  expect(screen.getByText(/nobody can log in/)).toBeInTheDocument();
  await user.type(screen.getByLabelText("root password"), "secret");
  expect(screen.queryByText(/nobody can log in/)).toBeNull();
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0]).toEqual({
    name: "ct",
    image: IMAGE.id,
    pool: "local",
    size_bytes: 8 * 1024 ** 3,
    cloud_init: { password: "secret" },
    spec: {
      container: {},
      cpu: { sockets: 1, cores: 1 },
      memory_mib: 1024,
      firmware: "uefi",
      machine: "q35",
      disks: [],
      nics: [{ network: "lan", model: "virtio" }],
      power: "running",
      restart: "never",
    },
  });
});

it("shows what is wrong before it sends anything", async () => {
  const user = userEvent.setup();
  world();
  renderPage(<BuilderPage />, page());
  await screen.findByRole("option", { name: "Ubuntu 24.04 container" });
  await user.clear(screen.getByLabelText("Root volume (GiB)"));
  await user.type(screen.getByLabelText("Root volume (GiB)"), "3");
  await user.click(screen.getByRole("button", { name: "Create" }));
  expect(screen.getByLabelText("Name")).toHaveAccessibleDescription(/lowercase/);
  expect(screen.getByLabelText("Root volume (GiB)")).toHaveAccessibleDescription(/at least 4 GiB/);
});

const STRONG: Node = {
  ...NODE,
  status: {
    ...NODE.status,
    features: ["containers", "container-vm"],
    containers: { ready: true, isolation: { ready: true } },
  },
};

it("prefers strong isolation when a node can run it", async () => {
  const user = userEvent.setup();
  world(STRONG);
  const specs: { container?: object }[] = [];
  server.use(
    http.post(apiUrl("/containers"), async ({ request }) => {
      specs.push(((await request.json()) as { spec: object }).spec);
      return HttpResponse.json({ code: "x", message: "no" }, { status: 409 });
    }),
  );
  renderPage(<BuilderPage />, page());
  await screen.findByRole("option", { name: "Ubuntu 24.04 container" });
  const strong = screen.getByRole("radio", { name: /Strong isolation/ });
  await waitFor(() => expect(strong).toBeChecked());
  expect(screen.queryByLabelText("Allow containers inside")).toBeNull();
  await user.type(screen.getByLabelText("Name"), "ct");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(specs).toHaveLength(1));
  expect(specs[0]?.container).toEqual({ isolation: "vm" });

  await user.click(screen.getByRole("radio", { name: /Standard/ }));
  await user.click(screen.getByLabelText("Allow containers inside"));
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(specs).toHaveLength(2));
  expect(specs[1]?.container).toEqual({ nesting: true });
});

it("falls back to standard isolation and says why strong isolation cannot run", async () => {
  const user = userEvent.setup();
  world({
    ...STRONG,
    status: {
      ...STRONG.status,
      containers: {
        ready: true,
        isolation: { ready: false, reason: "this node has no hardware virtualization (KVM)" },
      },
    },
  });
  const { unmount } = renderPage(<BuilderPage />, page());
  await screen.findByRole("option", { name: "Ubuntu 24.04 container" });
  await waitFor(() => expect(screen.getByRole("radio", { name: /Standard/ })).toBeChecked());
  expect(screen.queryByText(/no hardware virtualization/)).toBeNull();
  await user.click(screen.getByRole("radio", { name: /Strong isolation/ }));
  expect(screen.getByText(/^node-a: .*turn on nested virtualization/)).toBeInTheDocument();
  unmount();

  // 옛 노드가 남은 클러스터
  world();
  renderPage(<BuilderPage />, page());
  await screen.findByRole("option", { name: "Ubuntu 24.04 container" });
  await waitFor(() =>
    expect(screen.getByRole("radio", { name: /Strong isolation/ })).toBeDisabled(),
  );
});

it("lets users without vm.container create strongly isolated containers only", async () => {
  world(STRONG);
  renderPage(<BuilderPage />, { ...page(), as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByRole("radio", { name: /Strong isolation/ })).toBeChecked();
  expect(screen.getByRole("radio", { name: /Standard/ })).toBeDisabled();
  expect(screen.getByRole("radio", { name: "Container" })).toBeEnabled();
});

it("says why no node can run a container", async () => {
  world({
    ...NODE,
    status: { ...NODE.status, containers: { ready: false, reason: "crun is not installed" } },
  });
  renderPage(<BuilderPage />, page());
  expect(await screen.findByText(/node-a: crun 1[.]8/)).toBeInTheDocument();
});

it("offers the kind first and only to those who may create containers", async () => {
  const user = userEvent.setup();
  world();
  const { router, unmount } = renderPage(<BuilderPage />, page(""));
  await user.click(await screen.findByRole("radio", { name: "Container" }));
  expect(router.state.location.search).toBe("?kind=container");
  await user.click(await screen.findByRole("radio", { name: "VM" }));
  expect(await screen.findByText("Use: Linux server")).toBeInTheDocument();
  unmount();

  renderPage(<BuilderPage />, { ...page(""), as: { ...ADMIN, role: "operator" } });
  const container = await screen.findByRole("radio", { name: "Container" });
  expect(container).toBeDisabled();
  expect(container.closest("[title]")).toHaveAttribute(
    "title",
    "Creating a container needs the privilege vm.container.",
  );
});
