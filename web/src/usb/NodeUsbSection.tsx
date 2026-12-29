// 노드 하드웨어 탭의 USB 장치(계획 187): 꽂힌 장치와 쓰는 VM, VM에 줄 수 없는 까닭. 보기만 한다 — 붙이기는 VM에서.
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Node } from "@/api/types";
import { Section } from "@/components/Section";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { deviceName, USB_FEATURE, userOf } from "@/usb/usb";

export default function NodeUsbSection({ node }: { node: Node }) {
  const { t } = useTranslation();
  const vms = useList("vm");
  if (!(node.status.features ?? []).includes(USB_FEATURE)) {
    return null;
  }
  const devices = node.status.usb ?? [];
  return (
    <Section title={t("usb.title")} description={t("usb.nodeHint")}>
      {devices.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("usb.none")}</p>
      ) : (
        <Table aria-label={t("usb.title")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("usb.device")}</TableHead>
              <TableHead>{t("usb.port")}</TableHead>
              <TableHead>{t("usb.id")}</TableHead>
              <TableHead>{t("usb.serial")}</TableHead>
              <TableHead>{t("usb.speed")}</TableHead>
              <TableHead>{t("usb.usedBy")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {devices.map((d) => {
              const user = userOf(node, d, vms.data ?? []);
              return (
                <TableRow key={d.port}>
                  <TableCell>{deviceName(d) ?? t("usb.unknown")}</TableCell>
                  <TableCell className="font-mono text-xs">{d.port}</TableCell>
                  <TableCell className="font-mono text-xs">
                    {d.vendor_id}:{d.product_id}
                  </TableCell>
                  <TableCell className="font-mono text-xs">{d.serial ?? "—"}</TableCell>
                  <TableCell className="tabular-nums">
                    {t("usb.speedValue", { mbps: d.speed })}
                  </TableCell>
                  <TableCell>
                    {user ? (
                      <Link to={`/vms/${encodeURIComponent(user.name)}`} className="underline">
                        {user.name}
                      </Link>
                    ) : d.blocked ? (
                      <span className="text-muted-foreground">{t(`usb.blocked.${d.blocked}`)}</span>
                    ) : (
                      "—"
                    )}
                  </TableCell>
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      )}
    </Section>
  );
}
