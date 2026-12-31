// 버킷 생성과 설정 수정(계획 195). 객체 잠금은 생성할 때만 켤 수 있고, 켜면 버전 관리도 함께 켜진다.
import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import {
  type Bucket,
  bucketErrors,
  BUCKETS_KEY,
  bucketSettings,
  type BucketValues,
  NEW_BUCKET,
  validBucketName,
  valuesOf,
} from "@/buckets/buckets";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Section } from "@/components/Section";
import { Input } from "@/components/ui/input";
import { FolderSelect, useNewFolder } from "@/folders/FolderSelect";
import { trackTask } from "@/tasks/tasks";

export function BucketSheet({
  bucket,
  returnFocus,
  onClose,
}: {
  /** 있으면 수정 */
  bucket?: Bucket;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const queryClient = useQueryClient();
  const folder = useNewFolder("storage", "storage.allocate");
  const [name, setName] = useState("");
  const [tried, setTried] = useState(false);
  const [v, setV] = useState<BucketValues>(() => (bucket ? valuesOf(bucket) : NEW_BUCKET));
  const set = (patch: Partial<BucketValues>) => setV((o) => ({ ...o, ...patch }));
  const errors: Record<string, string | undefined> = {
    name: !bucket && !validBucketName(name) ? "buckets.errors.name" : undefined,
    ...bucketErrors(v),
  };
  const error = (key: string) => (tried ? errors[key] : undefined);

  const input = (
    key: "limit" | "objects" | "lockDays" | "expire" | "oldVersions",
    label: string,
    help?: string,
  ) => (
    <Field id={`${id}-${key}`} label={label} help={help} error={error(key)}>
      {(a11y) => (
        <Input
          id={`${id}-${key}`}
          autoComplete="off"
          inputMode="decimal"
          value={v[key]}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const check = (
    checked: boolean,
    onChange: (on: boolean) => void,
    label: string,
    hint: string,
    disabled = false,
  ) => (
    <label className="flex items-start gap-2 text-sm">
      <input
        type="checkbox"
        className="mt-0.5"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span className="flex flex-col">
        {label}
        <span className="text-xs text-muted-foreground">{hint}</span>
      </span>
    </label>
  );

  return (
    <CreateSheet
      title={bucket ? t("buckets.editTitle", { name: bucket.name }) : t("buckets.create")}
      submitLabel={bucket ? t("common.save") : t("buckets.create")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (Object.values(errors).some(Boolean)) {
          return false;
        }
        const { lock_days, ...rest } = bucketSettings(v);
        if (bucket) {
          const task = await call(
            api.PATCH("/buckets/{key}", {
              params: { path: { key: bucket.id }, header: { "If-Match": bucket.revision } },
              body: { ...rest, ...(lock_days !== null && { lock_days }) },
            }),
          );
          trackTask(task, t("tasks.op.bucket-apply", { target: bucket.name }));
        } else {
          const { quota_bytes, quota_objects, versioning, lifecycle } = rest;
          const task = await call(
            api.POST("/buckets", {
              body: {
                name,
                spec: {
                  ...(folder.value && { folder: folder.value }),
                  ...(quota_bytes !== null && { quota_bytes }),
                  ...(quota_objects !== null && { quota_objects }),
                  versioning,
                  ...(lock_days !== null && { lock_days }),
                  lifecycle,
                },
              },
            }),
          );
          trackTask(task, t("tasks.op.bucket-create", { target: name }));
        }
        await queryClient.invalidateQueries({ queryKey: BUCKETS_KEY });
      }}
    >
      {!bucket && (
        <>
          <Field
            id={`${id}-name`}
            label={t("common.name")}
            help={t("buckets.nameHint")}
            error={error("name")}
          >
            {(a11y) => (
              <Input
                id={`${id}-name`}
                autoComplete="off"
                value={name}
                onChange={(e) => setName(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          <FolderSelect id={`${id}-folder`} state={folder} />
        </>
      )}
      <Section level={3} title={t("buckets.limits")} description={t("buckets.limitsHint")}>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          {input("limit", t("buckets.limit"))}
          {input("objects", t("buckets.maxObjects"))}
        </div>
      </Section>
      <Section level={3} title={t("buckets.protection")}>
        <div className="flex flex-col gap-3">
          {check(
            v.versioning || v.locked,
            (versioning) => set({ versioning }),
            t("buckets.versioning"),
            t(v.locked ? "buckets.versioningLocked" : "buckets.versioningHint"),
            v.locked,
          )}
          {(!bucket || v.locked) &&
            check(
              v.locked,
              (locked) => set({ locked }),
              t("buckets.lock"),
              t(bucket ? "buckets.lockFixed" : "buckets.lockHint"),
              !!bucket,
            )}
          {v.locked && input("lockDays", t("buckets.lockDays"), t("buckets.lockDaysHint"))}
        </div>
      </Section>
      <Section
        level={3}
        title={t("buckets.lifecycle")}
        description={t("buckets.lifecycleHint")}
      >
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          {input("expire", t("buckets.expireDays"))}
          {input("oldVersions", t("buckets.oldVersionsDays"))}
        </div>
      </Section>
    </CreateSheet>
  );
}
