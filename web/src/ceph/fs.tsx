// Ceph 화면의 파일 시스템 칸(계획 194): CephFS의 상태·사용량과 메타데이터 서버(MDS) 표. MDS 하나가 active이고 나머지는 standby다 —
// standby가 없으면 active 노드가 꺼질 때 파일 시스템이 멈추므로 알린다.
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { CephReport, CephView } from "@/api/types";
import { mdsName } from "@/ceph/ceph";
import { DaemonActions } from "@/ceph/lifecycle";
import { Badge } from "@/components/ui/badge";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatBytes } from "@/lib/format";

type MdsState = "active" | "standby" | "noReply" | "unknown";

const MDS_BADGE = {
  active: "default",
  standby: "outline",
  noReply: "destructive",
  unknown: "secondary",
} as const satisfies Record<MdsState, string>;

export function FsSection({
  ceph,
  fs,
  pool,
  admin,
  nodeName,
}: {
  ceph: CephView;
  /** 지금 읽은 상태. 만들기 전이거나 읽지 못했으면 없다. */
  fs: CephReport["fs"];
  /** 파일 시스템을 등록한 스토리지 풀 */
  pool: string | undefined;
  admin: boolean;
  nodeName(id: string): string;
}) {
  const { t } = useTranslation();
  const mds = ceph.mds ?? [];
  const wide = ceph.wide_vms ?? [];
  if (!ceph.fs && mds.length === 0) {
    return null;
  }
  const stateOf = (name: string): MdsState => {
    const daemon = mdsName(name);
    if (!fs) {
      return "unknown";
    }
    return fs.active === daemon ? "active" : fs.standby.includes(daemon) ? "standby" : "noReply";
  };
  // MDS가 모두 죽으면 Ceph는 마지막 것을 `active(laggy)`로 남긴다.
  const down = !fs?.state || fs.state.includes("laggy");
  return (
    <section className="flex flex-col gap-2">
      <h2 id="ceph-fs" className="flex items-center gap-2 font-medium">
        {ceph.fs ? t("ceph.fs.named", { name: ceph.fs }) : t("ceph.fs.title")}
        {fs && (
          <Badge variant={fs.state === "active" ? "default" : "destructive"}>
            {fs.state === "active"
              ? t("ceph.fs.active")
              : down
                ? t("ceph.fs.down")
                : t("ceph.fs.recovering", { state: fs.state })}
          </Badge>
        )}
      </h2>
      {ceph.fs && !fs && (
        <p role="status" className="text-sm text-warning-fg">
          {t(pool ? "ceph.fs.unread" : "ceph.fs.unfinished")}
        </p>
      )}
      {fs && (
        <p className="text-sm">
          {[
            t("ceph.fs.usage", {
              used: formatBytes(fs.used_bytes),
              available: formatBytes(fs.available_bytes),
            }),
            t("ceph.fs.clients", { count: fs.clients }),
          ].join(" · ")}
          {pool && (
            <>
              {" · "}
              <Link
                to={`/storage-pools?pool=${encodeURIComponent(pool)}`}
                className="underline-offset-4 hover:underline"
              >
                {t("pools.sharedNamed", { name: pool })}
              </Link>
            </>
          )}
        </p>
      )}
      {fs && fs.standby.length === 0 && (
        <p role="status" className="text-sm text-warning-fg">
          {t("ceph.fs.noStandby")}
        </p>
      )}
      {wide.length > 0 && <WideVms ids={wide} />}
      {mds.length > 0 && (
        <Table
          aria-labelledby="ceph-mds"
          containerProps={{ tabIndex: 0, role: "region", "aria-labelledby": "ceph-mds" }}
        >
          <caption id="ceph-mds" className="caption-top pb-1 text-left text-sm font-medium">
            {t("ceph.mds.title")}
          </caption>
          <TableHeader>
            <TableRow>
              <TableHead>{t("common.node")}</TableHead>
              <TableHead>{t("common.state")}</TableHead>
              {admin && (
                <TableHead>
                  <span className="sr-only">{t("vms.actions")}</span>
                </TableHead>
              )}
            </TableRow>
          </TableHeader>
          <TableBody>
            {mds.map((id) => {
              const name = nodeName(id);
              const state = stateOf(name);
              return (
                <TableRow key={id}>
                  <TableCell className="font-medium">{name}</TableCell>
                  <TableCell>
                    <Badge variant={MDS_BADGE[state]}>{t(`ceph.mds.state.${state}`)}</Badge>
                  </TableCell>
                  {admin && (
                    <TableCell className="text-right">
                      {/* 파일 시스템이 없거나 만들다 멈췄으면 마지막 MDS도 뺄 수 있다. */}
                      <DaemonActions
                        kind="mds"
                        node={name}
                        count={ceph.fs_made ? mds.length : Infinity}
                      />
                    </TableCell>
                  )}
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      )}
    </section>
  );
}

/** 파일 시스템을 만들기 전부터 켜져 있어 스토리지 연결이 옛 권한을 쥔 VM */
function WideVms({ ids }: { ids: string[] }) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const names = ids.map((id) => vms.data?.find((vm) => vm.id === id)?.name ?? id).sort();
  return (
    <p role="status" className="text-sm text-warning-fg">
      {t("ceph.fs.wideVms", { count: names.length, names: names.join(", ") })}
    </p>
  );
}
