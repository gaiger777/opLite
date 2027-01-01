import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useRows } from "@/components/Pager";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import type { LbMemberView } from "@/lb/lb";
import { serverText } from "@/routing/routing";
import { stateHint } from "@/stateHints/stateHint";

const HEALTH_TONE: Record<string, StatusTone> = {
  online: "success",
  offline: "danger",
  error: "danger",
  unchecked: "neutral",
  missing: "warning",
};

/** 리스너나 HTTP 규칙 하나의 대상 표 */
export function MemberTable({
  labelledBy,
  members,
  empty,
  byProxy,
}: {
  labelledBy: string;
  members: readonly LbMemberView[];
  /** 대상이 없을 때의 글 */
  empty: string;
  /** 건강을 프록시가 검사한다 */
  byProxy: boolean;
}) {
  const { t } = useTranslation();
  const { rows, pager } = useRows("lb-members", members);
  return (
    <div className="flex flex-col gap-2">
      <Table aria-labelledby={labelledBy}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("lb.member")}</TableHead>
            <TableHead>{t("lb.address")}</TableHead>
            <TableHead>{t("lb.port")}</TableHead>
            <TableHead>{t("lb.health")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {members.length === 0 && (
            <TableRow>
              <TableCell colSpan={4} className="text-muted-foreground">
                {empty}
              </TableCell>
            </TableRow>
          )}
          {rows.map((m, i) => (
            <TableRow key={i}>
              <TableCell>
                {m.vm_name ? (
                  <span className="flex flex-col">
                    <Link to={`/vms/${encodeURIComponent(m.vm_name)}`} className="underline">
                      {m.vm_name}
                    </Link>
                    <span className="font-mono text-xs text-muted-foreground">{m.mac}</span>
                  </span>
                ) : m.vm || !m.ip ? (
                  // 읽을 수 없는 VM의 NIC 멤버는 서버가 `vm`·`mac`·`ip`를 비워 보낸다(리뷰 2 서버 m1).
                  <span className="text-muted-foreground">{t("lb.hiddenVm")}</span>
                ) : (
                  t("lb.addressMember")
                )}
                {m.warning && (
                  <p className="mt-1 text-xs text-warning-fg">
                    {/* 서버는 한 멤버의 경고 여럿을 "; "로 잇는다(리뷰 1 M7) */}
                    {m.warning
                      .split("; ")
                      .map((w) => serverText(t, w))
                      .join("; ")}
                  </p>
                )}
              </TableCell>
              <TableCell className="font-mono text-xs">{m.ip ?? "—"}</TableCell>
              <TableCell>{m.port}</TableCell>
              <TableCell>
                <span className="flex flex-col items-start gap-0.5">
                  <StatusChip
                    tone={HEALTH_TONE[m.health] ?? "neutral"}
                    hint={
                      m.health !== "online" &&
                      stateHint(`lb.${byProxy && m.health === "unchecked" ? "proxy" : m.health}`)
                    }
                  >
                    {t(
                      `lb.healthState.${byProxy && m.health === "unchecked" ? "proxy" : m.health}`,
                    )}
                  </StatusChip>
                  {m.reason && (
                    <span className="text-xs text-muted-foreground">{serverText(t, m.reason)}</span>
                  )}
                </span>
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      {pager}
    </div>
  );
}
