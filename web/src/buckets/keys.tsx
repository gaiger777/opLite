// 접근 키(계획 195): 목록, 생성, 수정, 비활성화, 교체, 삭제. 권한은 `bucket.keys`다 — 키를 만들 수 있으면 버킷의 내용을 읽을 수 있다.
import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import {
  ACCESS,
  type Bucket,
  type BucketKey,
  BUCKETS_KEY,
  type Expiry,
  expiresAt,
  keyErrors,
  keyState,
  type KeyState,
  type KeyValues,
  sourceList,
} from "@/buckets/buckets";
import type { Handed } from "@/buckets/SecretDialog";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Field } from "@/components/Field";
import { RowActions, useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { stateHint } from "@/stateHints/stateHint";
import { trackTask } from "@/tasks/tasks";
import { useNow } from "@/lib/useNow";

const TONE = {
  active: "success",
  expiring: "warning",
  expired: "danger",
  disabled: "neutral",
  replaced: "info",
  creating: "info",
} as const satisfies Record<KeyState, string>;

const NEW_KEY: KeyValues = { name: "", access: "read_write", expiry: "never", sources: "" };
const OVERLAPS = [0, 1, 24, 72, 168] as const;

export function KeysTable({
  bucket,
  write,
  onRotated,
}: {
  bucket: Bucket;
  write: boolean;
  onRotated(handed: Handed): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const state = useTableState("bucket-keys");
  const opener = useOpener();
  const [editing, setEditing] = useState<BucketKey | null>(null);
  const [rotating, setRotating] = useState<BucketKey | null>(null);
  const [overlap, setOverlap] = useState(24);
  const [disabling, setDisabling] = useState<BucketKey | null>(null);
  const [deleting, setDeleting] = useState<BucketKey | null>(null);
  const now = useNow(60_000);
  const path = (k: BucketKey) => ({ key: bucket.id, name: k.name });
  const refresh = () => queryClient.invalidateQueries({ queryKey: BUCKETS_KEY });
  const patch = async (k: BucketKey, disabled: boolean) => {
    const task = await call(
      api.PATCH("/buckets/{key}/keys/{name}", { params: { path: path(k) }, body: { disabled } }),
    );
    trackTask(task, t("tasks.op.bucket-apply", { target: bucket.name }));
    await refresh();
  };

  const columns: Column<BucketKey>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (k) => k.name,
      className: "font-medium",
      cell: (k) => k.name,
    },
    {
      id: "state",
      header: t("common.state"),
      value: (k) => keyState(k, now),
      cell: (k) => {
        const s = keyState(k, now);
        return (
          <StatusChip tone={TONE[s]} hint={s !== "active" && stateHint(`bucketKey.${s}`)}>
            {t(`buckets.keyState.${s}`)}
          </StatusChip>
        );
      },
    },
    {
      id: "access",
      header: t("buckets.access"),
      value: (k) => k.access ?? "read_write",
      cell: (k) => t(`buckets.accessOf.${k.access ?? "read_write"}`),
    },
    {
      id: "id",
      header: t("buckets.accessKey"),
      priority: 2,
      value: (k) => k.access_key ?? "",
      cell: (k) => <span className="font-mono text-xs">{k.access_key ?? "—"}</span>,
    },
    {
      id: "expires",
      header: t("buckets.expires"),
      value: (k) => k.expires_at ?? Infinity,
      cell: (k) =>
        k.expires_at === undefined ? t("buckets.never") : <Stamp time={new Date(k.expires_at)} />,
    },
    {
      id: "sources",
      header: t("buckets.sources"),
      priority: 2,
      value: (k) => k.sources?.join(", ") ?? "",
      cell: (k) => k.sources?.join(", ") || t("buckets.anywhere"),
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (k) =>
        write &&
        k.access_key && (
          <RowActions
            name={k.name}
            primary={{
              id: "rotate",
              label: t("buckets.rotate"),
              reason: k.replaced ? t("buckets.alreadyRotated") : undefined,
              onSelect: (el) =>
                opener.from(el, () => {
                  setOverlap(24);
                  setRotating(k);
                }),
            }}
            items={[
              {
                id: "edit",
                label: t("table.edit"),
                onSelect: (el) => opener.from(el, () => setEditing(k)),
              },
              k.disabled
                ? { id: "enable", label: t("buckets.enable"), onSelect: () => void patch(k, false) }
                : {
                    id: "disable",
                    label: t("buckets.disable"),
                    onSelect: (el) => opener.from(el, () => setDisabling(k)),
                  },
              {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                onSelect: (el) => opener.from(el, () => setDeleting(k)),
              },
            ]}
          />
        ),
    },
  ];

  return (
    <>
      <DataTable
        id="bucket-keys"
        pageSize={10}
        label={t("buckets.keys")}
        rows={bucket.spec.keys ?? []}
        columns={columns}
        rowId={(k) => k.uid}
        rowName={(k) => k.name}
        state={state}
        empty={t(write ? "buckets.noKeys" : "buckets.noKeysView")}
      />
      {editing && (
        <KeySheet
          bucket={bucket}
          edit={editing}
          returnFocus={opener.ref}
          onClose={() => setEditing(null)}
        />
      )}
      <ConfirmDialog
        open={rotating !== null}
        onOpenChange={(o) => !o && setRotating(null)}
        returnFocus={opener.ref}
        title={t("buckets.rotateTitle", { name: rotating?.name })}
        description={t("buckets.rotateHint")}
        confirmLabel={t("buckets.rotate")}
        onConfirm={async () => {
          const key = await call(
            api.POST("/buckets/{key}/keys/{name}/rotate", {
              params: { path: path(rotating!) },
              body: { overlap_hours: overlap },
            }),
          );
          onRotated({ key, overlap, access: rotating!.access ?? "read_write" });
          await refresh();
        }}
      >
        <label className="flex flex-col gap-1 text-sm font-medium">
          {t("buckets.overlap")}
          <NativeSelect value={overlap} onChange={(e) => setOverlap(Number(e.target.value))}>
            {OVERLAPS.map((h) => (
              <NativeSelectOption key={h} value={h}>
                {h === 0 ? t("buckets.overlapNone") : t("buckets.overlapHours", { count: h })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </label>
      </ConfirmDialog>
      <ConfirmDialog
        open={disabling !== null}
        onOpenChange={(o) => !o && setDisabling(null)}
        returnFocus={opener.ref}
        title={t("buckets.disableTitle", { name: disabling?.name })}
        description={t("buckets.disableHint")}
        confirmLabel={t("buckets.disable")}
        onConfirm={() => patch(disabling!, true)}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("buckets.deleteKeyTitle", { name: deleting?.name })}
        description={t("buckets.deleteKeyHint")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const task = await call(
            api.DELETE("/buckets/{key}/keys/{name}", { params: { path: path(deleting!) } }),
          );
          trackTask(task, t("tasks.op.bucket-apply", { target: bucket.name }));
          await refresh();
        }}
      />
    </>
  );
}

/** 접근 키 생성, 또는 `edit`의 권한·만료·허용 주소 수정 */
export function KeySheet({
  bucket,
  edit,
  returnFocus,
  onClose,
  onMade,
}: {
  bucket: Bucket;
  edit?: BucketKey;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
  onMade?(handed: Handed): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const queryClient = useQueryClient();
  const [tried, setTried] = useState(false);
  const [v, setV] = useState<KeyValues>(() =>
    edit
      ? {
          name: edit.name,
          access: edit.access ?? "read_write",
          expiry: edit.expires_at === undefined ? "never" : "keep",
          sources: edit.sources?.join(", ") ?? "",
        }
      : NEW_KEY,
  );
  const set = (patch: Partial<KeyValues>) => setV((o) => ({ ...o, ...patch }));
  const all = keyErrors(v);
  const taken = !edit && bucket.spec.keys?.some((k) => k.name === v.name);
  const errors = {
    // 교체로 물러난 키의 이름은 더 길 수 있다. 수정은 이름을 바꾸지 않는다.
    name: edit ? undefined : taken ? "buckets.errors.keyTaken" : all.name,
    sources: all.sources,
  };
  const expiries: Expiry[] = [
    ...(edit?.expires_at === undefined ? [] : (["keep"] as const)),
    // 교체된 키는 정해진 때에 삭제되므로 만료를 늘릴 수 없다(서버 `bucket_key_replaced`).
    ...(edit?.replaced ? [] : (["never", "30", "90", "365"] as const)),
  ];

  return (
    <CreateSheet
      title={edit ? t("buckets.editKeyTitle", { name: edit.name }) : t("buckets.addKey")}
      description={edit ? undefined : t("buckets.addKeyHint")}
      submitLabel={edit ? t("common.save") : t("buckets.addKey")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (errors.name || errors.sources) {
          return false;
        }
        const expires_at = expiresAt(v.expiry, Date.now());
        const sources = sourceList(v.sources);
        if (edit) {
          const task = await call(
            api.PATCH("/buckets/{key}/keys/{name}", {
              params: { path: { key: bucket.id, name: edit.name } },
              body: { access: v.access, sources, ...(v.expiry !== "keep" && { expires_at }) },
            }),
          );
          trackTask(task, t("tasks.op.bucket-apply", { target: bucket.name }));
        } else {
          const key = await call(
            api.POST("/buckets/{key}/keys", {
              params: { path: { key: bucket.id } },
              body: {
                name: v.name,
                access: v.access,
                sources,
                ...(expires_at !== null && { expires_at }),
              },
            }),
          );
          onMade?.({ key, access: v.access });
        }
        await queryClient.invalidateQueries({ queryKey: BUCKETS_KEY });
      }}
    >
      {!edit && (
        <Field
          id={`${id}-name`}
          label={t("common.name")}
          help={t("buckets.keyNameHint")}
          error={tried ? errors.name : undefined}
        >
          {(a11y) => (
            <Input
              id={`${id}-name`}
              autoComplete="off"
              value={v.name}
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("buckets.access")}</legend>
        {ACCESS.map((access) => (
          <label key={access} className="flex items-start gap-2 text-sm">
            <input
              type="radio"
              name={`${id}-access`}
              className="mt-0.5"
              checked={v.access === access}
              onChange={() => set({ access })}
            />
            <span className="flex flex-col">
              {t(`buckets.accessOf.${access}`)}
              <span className="text-xs text-muted-foreground">
                {t(`buckets.accessHint.${access}`)}
              </span>
            </span>
          </label>
        ))}
      </fieldset>
      <Field id={`${id}-expiry`} label={t("buckets.expires")} help={t("buckets.expiresHint")}>
        {(a11y) => (
          <NativeSelect
            id={`${id}-expiry`}
            className="w-full"
            value={v.expiry}
            onChange={(e) => set({ expiry: e.target.value as Expiry })}
            {...a11y}
          >
            {expiries.map((x) => (
              <NativeSelectOption key={x} value={x}>
                {x === "keep"
                  ? t("buckets.keepExpiry", {
                      date: new Date(edit!.expires_at!).toLocaleDateString(),
                    })
                  : x === "never"
                    ? t("buckets.never")
                    : t("buckets.inDays", { count: Number(x) })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id={`${id}-sources`}
        label={t("buckets.sources")}
        help={t("buckets.sourcesHint")}
        error={tried ? errors.sources : undefined}
      >
        {(a11y) => (
          <Input
            id={`${id}-sources`}
            autoComplete="off"
            placeholder="10.0.0.0/24, 192.168.0.15"
            value={v.sources}
            onChange={(e) => set({ sources: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
    </CreateSheet>
  );
}
