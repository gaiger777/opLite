import { screen } from "@testing-library/react";

import { useCanOpen } from "@/layout/useCanOpen";
import { ADMIN, renderPage } from "@/test/render";

const LINKS = [
  "/settings#card-energy-carbon",
  "/settings/certificates",
  "/fleet/moves",
  "/patches",
  "/vms/web?tab=disks",
  "/remotes",
  "/not-in-the-menu",
];

function Links() {
  const canOpen = useCanOpen();
  return <p>{`open: ${LINKS.filter(canOpen).join(" ")}`}</p>;
}

it("keeps links to administrator pages from other roles", async () => {
  renderPage(<Links />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByText(/^open:/)).toHaveTextContent(
    "open: /vms/web?tab=disks /remotes /not-in-the-menu",
  );
});

it("lets administrators open them all", async () => {
  renderPage(<Links />, { as: ADMIN });
  expect(await screen.findByText(/^open:/)).toHaveTextContent(`open: ${LINKS.join(" ")}`);
});
