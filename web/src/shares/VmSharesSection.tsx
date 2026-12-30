// VM 하드웨어 탭의 공유 폴더(계획 194): 붙인 폴더와 상태, 추가 서랍(이미 붙은 VM을 보인다), 게스트에서 칠 명령, 제거. 붙이기는 그 공유
// 폴더의 `share.use`와 VM의 `vm.config`, 떼기는 `vm.config`면 된다. 바꾼 것은 껐다 켜야 적용된다.
import { Plus, Terminal, Trash2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions, useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { useClusterFeature } from "@/flows/feature";
import {
  attachErrors,
  type AttachValues,
  fstabLine,
  MAX_PER_VM,
  mountCommand,
  type SharedFolder,
  SHARES_FEATURE,
  tagFor,
  usersOf,
  useShares,
  type VmShare,
  vmShareRows,
  type VmShareState,
} from "@/shares/shares";

const TONES: Record<VmShareState, StatusTone> = {
  attached: "success",
  pending: "warning",
  detaching: "warning",
  failed: "danger",
  off: "neutral",
};

export default function VmSharesSection({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const api = useApi();
  const can = useVmCan(vm);
  const perms = usePermissions();
  const known = useClusterFeature(SHARES_FEATURE);
  const opener = useOpener();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<VmShare | null>(null);
  const [showing, setShowing] = useState<VmShare | null>(null);
  const list = vm.spec.shares ?? [];
  const rows = vmShareRows(vm);
  // 옛 노드가 섞인 클러스터에서는 붙일 수 없다. 있던 폴더는 보인다.
  if (known !== "yes" && rows.length === 0) {
    return null;
  }
  const windows = vm.spec.guest_os === "windows";
  const save = (shares: VmShare[]) =>
    call(
      api.PUT("/vms/{key}", {
        params: { path: { key: vm.id }, header: { "If-Match": vm.revision } },
        body: { labels: vm.labels, spec: { ...vm.spec, shares } },
      }),
    );
  const full = list.length >= MAX_PER_VM;
  return (
    <Section
      title={t("shares.vmTitle")}
      description={t(full ? "shares.full" : "shares.vmHint", { count: MAX_PER_VM })}
      actions={
        can("vm.config") &&
        perms.anywhere("share.use") &&
        known === "yes" && (
          <Button
            variant="outline"
            size="sm"
            aria-label={t("shares.attachLabel")}
            disabled={full}
            onClick={(e) => opener.from(e.currentTarget, () => setAdding(true))}
          >
            <Plus />
            {t("shares.attach")}
          </Button>
        )
      }
    >
      {rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("shares.vmNone")}</p>
      ) : (
        <Table aria-label={t("shares.vmTitle")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("common.name")}</TableHead>
              <TableHead>{t("shares.tag")}</TableHead>
              <TableHead>{t("shares.access")}</TableHead>
              <TableHead>{t("shares.owner")}</TableHead>
              <TableHead>{t("common.state")}</TableHead>
              <TableHead>
                <span className="sr-only">{t("vms.actions")}</span>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map(({ share, state }) => (
              <TableRow key={`${share.share}/${state}`}>
                <TableCell>{share.share}</TableCell>
                <TableCell className="font-mono text-xs">{share.tag}</TableCell>
                <TableCell>{t(share.read_only ? "shares.readOnly" : "shares.readWrite")}</TableCell>
                <TableCell className="tabular-nums">
                  {share.owner ? `${share.owner.uid}:${share.owner.gid}` : t("shares.ownerKept")}
                </TableCell>
                <TableCell>
                  <StatusChip tone={TONES[state]}>{t(`shares.vmState.${state}`)}</StatusChip>
                  {(state === "pending" || state === "detaching" || state === "failed") && (
                    <span className="block text-xs text-muted-foreground">
                      {t(`shares.vmStateHint.${state}`)}
                    </span>
                  )}
                </TableCell>
                <TableCell className="text-right whitespace-nowrap">
                  {state !== "detaching" && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t("shares.commandNamed", { name: share.share })}
                      onClick={(e) => opener.from(e.currentTarget, () => setShowing(share))}
                    >
                      <Terminal />
                    </Button>
                  )}
                  {can("vm.config") && state !== "detaching" && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t("shares.detachNamed", { name: share.share })}
                      onClick={(e) => opener.from(e.currentTarget, () => setRemoving(share))}
                    >
                      <Trash2 />
                    </Button>
                  )}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      {adding && (
        <AttachSheet
          vm={vm}
          returnFocus={opener.ref}
          onClose={() => setAdding(false)}
          onAttach={async (share) => {
            await save([...list, share]);
            toast.success(
              t(vm.status.phase === "stopped" ? "shares.attached" : "shares.attachedLater"),
            );
          }}
        />
      )}
      {showing && (
        <Dialog open onOpenChange={(o) => !o && setShowing(null)}>
          <DialogContent onCloseAutoFocus={() => opener.back()}>
            <DialogTitle>{t("shares.commandTitle", { name: showing.share })}</DialogTitle>
            <DialogDescription>
              {t(windows ? "shares.commandWindows" : "shares.commandLinux")}
            </DialogDescription>
            <Command text={mountCommand(windows, showing)} label={t("shares.command")} />
            {!windows && <Command text={fstabLine(showing)} label={t("shares.fstab")} />}
          </DialogContent>
        </Dialog>
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={t("shares.detachTitle", { name: removing?.share })}
        description={t("shares.detachHint")}
        confirmLabel={t("shares.detach")}
        returnFocus={opener.ref}
        onConfirm={async () => {
          await save(list.filter((s) => s.share !== removing!.share));
          toast.success(t("shares.detached"));
        }}
      />
    </Section>
  );
}

function Command({ text, label }: { text: string; label: string }) {
  return (
    <div className="flex flex-col gap-1">
      <span className="text-sm font-medium">{label}</span>
      <div className="flex items-center gap-2">
        <code className="min-w-0 flex-1 rounded-md border bg-muted px-3 py-2 text-xs break-all">
          {text}
        </code>
        <CopyButton text={text} label={label} />
      </div>
    </div>
  );
}

function AttachSheet({
  vm,
  returnFocus,
  onClose,
  onAttach,
}: {
  vm: Vm;
  returnFocus: React.RefObject<HTMLElement | null>;
  onClose(): void;
  onAttach(share: VmShare): Promise<void>;
}) {
  const { t } = useTranslation();
  const id = useId();
  const perms = usePermissions();
  const pools = useList("storage-pool").data ?? [];
  const vms = useList("vm").data ?? [];
  const shares = useShares(true);
  const attached = vm.spec.shares ?? [];
  const nfs = (s: SharedFolder | undefined) =>
    pools.find((p) => p.name === s?.spec.pool)?.spec.backend.kind === "nfs";
  const options = (shares.data ?? []).filter(
    (s) =>
      s.status.ready &&
      !s.status.deleting &&
      !attached.some((a) => a.share === s.name) &&
      perms.has("share.use", objectTarget("shared-folder", s)),
  );
  const [tried, setTried] = useState(false);
  const [v, setV] = useState<AttachValues>({
    share: "",
    tag: "",
    readOnly: false,
    mapped: false,
    uid: "0",
    gid: "0",
  });
  const set = (patch: Partial<AttachValues>) => setV((o) => ({ ...o, ...patch }));
  const picked = options.find((s) => s.name === v.share);
  // NFS는 늘 주인 하나로 보인다(서버). CephFS는 고를 때만.
  const mapped = nfs(picked) || v.mapped;
  const errors = attachErrors({ ...v, mapped }, attached);
  const others = picked ? usersOf(picked.name, vms).filter((o) => o.id !== vm.id) : [];
  const error = (key: keyof typeof errors) => (tried ? errors[key] : undefined);
  const check = (key: "readOnly" | "mapped", label: string, hint: string) => (
    <label className="flex items-start gap-2 text-sm">
      <input
        type="checkbox"
        className="mt-0.5"
        checked={v[key]}
        onChange={(e) => set({ [key]: e.target.checked })}
      />
      <span className="flex flex-col">
        {label}
        <span className="text-xs text-muted-foreground">{hint}</span>
      </span>
    </label>
  );
  return (
    <CreateSheet
      title={t("shares.attachTitle", { name: vm.name })}
      description={t("shares.attachDescription")}
      submitLabel={t("shares.attach")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (Object.values(errors).some(Boolean)) {
          return false;
        }
        await onAttach({
          share: v.share,
          tag: v.tag,
          ...(v.readOnly && { read_only: true }),
          ...(mapped && { owner: { uid: Number(v.uid), gid: Number(v.gid) } }),
        });
      }}
    >
      <Field
        id={`${id}-share`}
        label={t("shares.vmTitle")}
        help={shares.isSuccess && options.length === 0 ? t("shares.nothing") : undefined}
        error={error("share")}
      >
        {(a11y) => (
          <NativeSelect
            id={`${id}-share`}
            className="w-full"
            value={v.share}
            onChange={(e) =>
              set({
                share: e.target.value,
                tag: tagFor(
                  e.target.value,
                  attached.map((a) => a.tag),
                ),
              })
            }
            {...a11y}
          >
            <NativeSelectOption value="">{t("shares.pick")}</NativeSelectOption>
            {options.map((s) => (
              <NativeSelectOption key={s.id} value={s.name}>
                {`${s.name} · ${s.spec.pool}`}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {picked && (
        <p role="note" className="text-sm text-muted-foreground">
          {others.length > 0
            ? t("shares.sharedWith", { names: others.map((o) => o.name).join(", ") })
            : t("shares.sharedWithNone")}
        </p>
      )}
      <Field
        id={`${id}-tag`}
        label={t("shares.tag")}
        help={t("shares.tagHint")}
        error={error("tag")}
      >
        {(a11y) => (
          <Input
            id={`${id}-tag`}
            autoComplete="off"
            value={v.tag}
            onChange={(e) => set({ tag: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      {check("readOnly", t("shares.readOnly"), t("shares.readOnlyHint"))}
      {!nfs(picked) && check("mapped", t("shares.mapped"), t("shares.mappedHint"))}
      {mapped && (
        <Field
          id={`${id}-uid`}
          label={t("shares.ownerIds")}
          help={nfs(picked) ? t("shares.ownerNfs") : undefined}
          error={error("owner")}
        >
          {(a11y) => (
            <div className="flex items-center gap-2">
              <Input
                id={`${id}-uid`}
                inputMode="numeric"
                autoComplete="off"
                value={v.uid}
                onChange={(e) => set({ uid: e.target.value })}
                {...a11y}
              />
              <span aria-hidden>:</span>
              <Input
                aria-label={t("shares.gid")}
                inputMode="numeric"
                autoComplete="off"
                value={v.gid}
                onChange={(e) => set({ gid: e.target.value })}
              />
            </div>
          )}
        </Field>
      )}
      <p className="text-sm text-muted-foreground">{t("shares.attachNote")}</p>
    </CreateSheet>
  );
}
