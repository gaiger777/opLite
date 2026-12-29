// 노드 하드웨어 탭의 FC 포트(계획 189): 스위치·배열에 넣을 WWPN, 링크 상태와 속도, 보이는 배열 포트 수. FC HBA가 없으면 없다.
import { useTranslation } from "react-i18next";

import type { Node } from "@/api/types";
import { CopyButton } from "@/components/CopyButton";
import { Section } from "@/components/Section";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";

export default function NodeFcSection({ node }: { node: Node }) {
  const { t } = useTranslation();
  const ports = node.status.san?.fc ?? [];
  if (ports.length === 0) {
    return null;
  }
  return (
    <Section title={t("san.fc.title")} description={t("san.fc.hint")}>
      <Table aria-label={t("san.fc.title")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("san.fc.port")}</TableHead>
            <TableHead>{t("san.fc.status")}</TableHead>
            <TableHead>{t("san.fc.speed")}</TableHead>
            <TableHead>{t("san.fc.targets")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {ports.map((p) => {
            const targets = p.targets ?? [];
            const online = targets.filter((x) => x.state === "online").length;
            return (
              <TableRow key={p.wwpn}>
                <TableCell>
                  <span className="inline-flex items-center gap-1">
                    <span className="font-mono text-xs">{p.wwpn}</span>
                    <CopyButton
                      text={p.wwpn}
                      label={t("san.fc.copy", { node: node.name, wwpn: p.wwpn })}
                    />
                  </span>
                </TableCell>
                <TableCell className={p.state === "online" ? undefined : "text-warning-fg"}>
                  {t(`san.fc.state.${p.state}`)}
                </TableCell>
                <TableCell>{p.speed ?? "—"}</TableCell>
                <TableCell className={online < targets.length ? "text-warning-fg" : undefined}>
                  {targets.length === 0
                    ? "—"
                    : t(p.truncated ? "san.fc.onlineCut" : "san.fc.online", {
                        count: online,
                        total: targets.length,
                      })}
                </TableCell>
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
    </Section>
  );
}
