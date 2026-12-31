// 버킷 상세(계획 195): 사용량, 접근 키, 클라이언트 연결 설정. 접근 키의 비밀은 생성하거나 교체한 직후 한 번만 보인다.
import { Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useParams } from "react-router";

import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { BucketSheet } from "@/buckets/BucketForm";
import { type Bucket, bucketState, MAX_KEYS, useBuckets } from "@/buckets/buckets";
import { BucketStateChip } from "@/buckets/BucketStateChip";
import { ConnectionGuide } from "@/buckets/ConnectionGuide";
import { DeleteBucketDialog } from "@/buckets/DeleteBucket";
import { KeySheet, KeysTable } from "@/buckets/keys";
import { type Handed, SecretDialog } from "@/buckets/SecretDialog";
import { ListPending } from "@/components/ListPending";
import { ResourceHeader } from "@/components/ResourceHeader";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { Button } from "@/components/ui/button";
import { UsageMeter } from "@/components/UsageMeter";
import { formatBytes } from "@/lib/format";

export function BucketPage() {
  const { t } = useTranslation();
  const { name = "" } = useParams();
  const buckets = useBuckets(true);
  const bucket = buckets.data?.find((b) => b.name === name);
  if (buckets.data === undefined) {
    return <ListPending error={buckets.error} />;
  }
  if (!bucket) {
    return <h1 className="text-xl font-semibold">{t("buckets.notFound", { name })}</h1>;
  }
  return <BucketView key={bucket.id} bucket={bucket} />;
}

function BucketView({ bucket }: { bucket: Bucket }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const opener = useOpener();
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [adding, setAdding] = useState(false);
  const [handed, setHanded] = useState<Handed | null>(null);
  const target = objectTarget("s3-bucket", bucket);
  const allocate = perms.has("storage.allocate", target);
  const write = allocate && !bucket.status.deleting;
  const keys = perms.has("bucket.keys", target) && !bucket.status.deleting;
  const { spec, status } = bucket;
  const full = (spec.keys?.length ?? 0) >= MAX_KEYS;
  const used = status.used_bytes;

  return (
    <div className="flex flex-col gap-6">
      <ResourceHeader
        name={bucket.name}
        status={<BucketStateChip bucket={bucket} />}
        actions={
          <>
            {keys && (
              <Button
                disabled={!status.ready || full}
                title={
                  full
                    ? t("buckets.keysFull", { count: MAX_KEYS })
                    : status.ready
                      ? undefined
                      : t("buckets.keysNotReady")
                }
                onClick={(e) => opener.from(e.currentTarget, () => setAdding(true))}
              >
                <Plus />
                {t("buckets.addKey")}
              </Button>
            )}
            {write && (
              <Button
                variant="outline"
                onClick={(e) => opener.from(e.currentTarget, () => setEditing(true))}
              >
                <Pencil />
                {t("table.edit")}
              </Button>
            )}
            {allocate && bucketState(bucket) !== "deleting" && (
              <Button
                variant="outline"
                onClick={(e) => opener.from(e.currentTarget, () => setDeleting(true))}
              >
                <Trash2 />
                {t("common.delete")}
              </Button>
            )}
          </>
        }
        facts={[
          {
            label: t("buckets.objects"),
            showLabel: true,
            value: status.objects?.toLocaleString() ?? "—",
          },
          {
            label: t("buckets.versioning"),
            showLabel: true,
            value: t(spec.versioning ? "buckets.on" : "buckets.off_"),
          },
          {
            label: t("buckets.lock"),
            showLabel: true,
            value: spec.lock_days && t("buckets.lockedFor", { count: spec.lock_days }),
          },
          {
            label: t("buckets.expireDays"),
            showLabel: true,
            value:
              spec.lifecycle?.expire_days &&
              t("buckets.afterDays", { count: spec.lifecycle.expire_days }),
          },
          {
            label: t("buckets.oldVersionsDays"),
            showLabel: true,
            value:
              spec.lifecycle?.old_versions_days &&
              t("buckets.afterDays", { count: spec.lifecycle.old_versions_days }),
          },
          {
            label: t("buckets.appliedAt"),
            showLabel: true,
            value: status.applied_at !== undefined && <Stamp time={new Date(status.applied_at)} />,
          },
        ]}
      />
      <Section title={t("buckets.used")} description={t("buckets.usedHint")} card>
        {used === undefined ? (
          <p className="text-sm text-muted-foreground">{t("buckets.usedUnknown")}</p>
        ) : spec.quota_bytes || spec.quota_objects ? (
          <UsageMeter
            label={t("buckets.used")}
            hideLabel
            rows={[
              {
                name: t("buckets.size"),
                value: used,
                total: spec.quota_bytes ?? 0,
                text: spec.quota_bytes
                  ? `${formatBytes(used)} / ${formatBytes(spec.quota_bytes)}`
                  : `${formatBytes(used)} ${t("buckets.noLimit")}`,
                overText: "",
              },
              ...(spec.quota_objects
                ? [
                    {
                      name: t("buckets.objects"),
                      value: status.objects ?? 0,
                      total: spec.quota_objects,
                      text: `${(status.objects ?? 0).toLocaleString()} / ${spec.quota_objects.toLocaleString()}`,
                      overText: "",
                    },
                  ]
                : []),
            ]}
          />
        ) : (
          <p className="text-sm">
            {formatBytes(used)}{" "}
            <span className="text-muted-foreground">{t("buckets.noLimit")}</span>
          </p>
        )}
      </Section>
      <Section title={t("buckets.keys")} description={t("buckets.keysHint")}>
        <KeysTable bucket={bucket} write={keys} onRotated={setHanded} />
      </Section>
      <ConnectionGuide bucket={bucket.name} />
      {adding && (
        <KeySheet
          bucket={bucket}
          returnFocus={opener.ref}
          onClose={() => setAdding(false)}
          onMade={setHanded}
        />
      )}
      {handed && (
        <SecretDialog
          bucket={bucket.name}
          handed={handed}
          returnFocus={opener.ref}
          onClose={() => setHanded(null)}
        />
      )}
      {editing && (
        <BucketSheet bucket={bucket} returnFocus={opener.ref} onClose={() => setEditing(false)} />
      )}
      <DeleteBucketDialog
        bucket={deleting ? bucket : null}
        returnFocus={opener.ref}
        onClose={() => setDeleting(false)}
        onStarted={() => void navigate("/buckets")}
      />
    </div>
  );
}
