// 스토리지 › 버킷(계획 195): 프로그램이 HTTP로 파일을 넣고 꺼내는 S3 버킷 목록. 쓰기는 `storage.allocate`, 접근 키는 상세 화면에서
// 다룬다. S3는 관리자가 Ceph 화면에서 활성화한다.
import { Container, Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { BucketSheet } from "@/buckets/BucketForm";
import { type Bucket, BUCKETS_FEATURE, bucketState, useBuckets } from "@/buckets/buckets";
import { BucketStateChip } from "@/buckets/BucketStateChip";
import { DeleteBucketDialog } from "@/buckets/DeleteBucket";
import { useS3 } from "@/buckets/s3";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { useClusterFeature } from "@/flows/feature";
import { formatBytes } from "@/lib/format";

export function BucketsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const old = useClusterFeature(BUCKETS_FEATURE) === "no";
  const buckets = useBuckets(!old);
  // S3를 켰는지는 Ceph를 볼 수 있는 사람만 안다. 볼 수 없으면 서버가 만들 때 답한다.
  const off = useS3(!old && perms.can("read", "ceph")).data === null;
  const state = useTableState("buckets");
  const opener = useOpener();
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Bucket | null>(null);
  const [deleting, setDeleting] = useState<Bucket | null>(null);
  const can = (b: Bucket) => perms.has("storage.allocate", objectTarget("s3-bucket", b));
  const none = buckets.data?.length === 0;

  const columns: Column<Bucket>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (b) => b.name,
      className: "font-medium",
      cell: (b) => (
        <Link
          to={`/buckets/${encodeURIComponent(b.name)}`}
          className="underline-offset-4 hover:underline"
        >
          {b.name}
        </Link>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: bucketState,
      cell: (b) => <BucketStateChip bucket={b} />,
    },
    {
      id: "used",
      header: t("buckets.used"),
      numeric: true,
      value: (b) => b.status.used_bytes ?? -1,
      cell: (b) => {
        const used = b.status.used_bytes;
        const text = used === undefined ? "—" : formatBytes(used);
        return b.spec.quota_bytes ? `${text} / ${formatBytes(b.spec.quota_bytes)}` : text;
      },
    },
    {
      id: "objects",
      header: t("buckets.objects"),
      numeric: true,
      priority: 2,
      value: (b) => b.status.objects ?? -1,
      cell: (b) => b.status.objects?.toLocaleString() ?? "—",
    },
    {
      id: "protection",
      header: t("buckets.protection"),
      priority: 2,
      value: (b) => (b.spec.lock_days ? 2 : b.spec.versioning ? 1 : 0),
      cell: (b) =>
        b.spec.lock_days
          ? t("buckets.lockedFor", { count: b.spec.lock_days })
          : b.spec.versioning
            ? t("buckets.versioning")
            : "—",
    },
    {
      id: "keys",
      header: t("buckets.keys"),
      numeric: true,
      value: (b) => b.spec.keys?.length ?? 0,
      cell: (b) => b.spec.keys?.length ?? 0,
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (b) => (
        <ConfigRowActions
          target={{ kind: "s3-bucket", id: b.id, name: b.name }}
          primary={
            can(b) &&
            !b.status.deleting && {
              id: "edit",
              label: t("table.edit"),
              onSelect: (el) => opener.from(el, () => setEditing(b)),
            }
          }
          items={[
            can(b) &&
              bucketState(b) !== "deleting" && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                onSelect: (el) => opener.from(el, () => setDeleting(b)),
              },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="buckets-title"
        nav="/buckets"
        intro={t("buckets.intro")}
        actions={
          perms.anywhere("storage.allocate") &&
          !old &&
          !off && (
            <Button onClick={() => setCreating(true)}>
              <Plus />
              {t("buckets.create")}
            </Button>
          )
        }
      />
      {old ? (
        <EmptyState icon={Container} title={t("buckets.old")} description={t("buckets.oldHint")} />
      ) : off && none ? (
        <EmptyState
          icon={Container}
          help="buckets.page"
          title={t("buckets.off")}
          description={
            <>
              {t(perms.can("write", "ceph") ? "buckets.offAdmin" : "buckets.offUser")}{" "}
              <Link to="/ceph" className="font-medium underline underline-offset-4">
                {t("buckets.openCeph")}
              </Link>
            </>
          }
        />
      ) : (
        <DataTable
          id="buckets"
          labelledBy="buckets-title"
          rows={buckets.data ?? []}
          columns={columns}
          rowId={(b) => b.id}
          rowName={(b) => b.name}
          query={buckets}
          state={state}
          search={(b) => b.name}
          pageSize="fit"
          empty={t("buckets.empty")}
          emptyState={
            <EmptyState
              icon={Container}
              help="buckets.page"
              title={t("buckets.empty")}
              description={t(
                perms.anywhere("storage.allocate") ? "buckets.emptyHint" : "buckets.emptyView",
              )}
            />
          }
        />
      )}
      {creating && <BucketSheet onClose={() => setCreating(false)} />}
      {editing && (
        <BucketSheet bucket={editing} returnFocus={opener.ref} onClose={() => setEditing(null)} />
      )}
      <DeleteBucketDialog
        bucket={deleting}
        returnFocus={opener.ref}
        onClose={() => setDeleting(null)}
      />
    </div>
  );
}
