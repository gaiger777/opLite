// 설정 › 보안 › 키 공급자(계획 103 §9): 공급자 목록(종류·기본·KEK·노드마다 준비), 더하기 서랍(내장·KMIP), 내장 공급자를
// 만들거나 키를 바꾸면 복구 키를 한 번 보여 주기(복사·인쇄·.txt 내려받기·"보관했습니다"), 기본으로·키 바꾸기·복구 키로
// 되살리기·지우기. 읽기는 루트 `cluster.read`, 쓰기는 `cluster.admin`(서버 `authz_routes`). 늦게 읽는 조각이다.
import { useQueryClient } from "@tanstack/react-query";
import { KeyRound, Plus, Upload } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { RecoveryKeyView } from "@/backupStores/RecoveryKey";
import { TEXTAREA } from "@/backupStores/StoreWizard";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { RowActions } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  encryptionReady,
  type KeyProvider,
  kmipConfig,
  providerKind,
  providerOf,
  readiness,
  refreshKeyProviders,
  shortKek,
  useKeyProviders,
} from "@/encryption/model";
import { errorMessage } from "@/i18n/errors";
import { validName } from "@/lib/validName";
import { SettingsDraftProvider } from "@/settings/draft";
import { ChoiceCards, Pill, SettingRow, SettingsCard } from "@/settings/parts";
import { stateHint } from "@/stateHints/stateHint";

/** 한 번 보여 줄 복구 키(만들기·키 바꾸기의 답) */
interface Shown {
  name: string;
  kek: string;
  key: string;
}

type Pending =
  | { kind: "rotate"; provider: KeyProvider }
  | { kind: "delete"; provider: KeyProvider }
  | { kind: "restore"; provider: KeyProvider };

/** PEM 블록처럼 보이는지 */
const isPem = (text: string) => /-----BEGIN [A-Z0-9 ]+-----/.test(text);

/** 주소 칸(한 줄에 하나)의 주소들 */
export const addressList = (text: string) =>
  text
    .split(/[\n,]/)
    .map((a) => a.trim())
    .filter(Boolean);

export function KeyProvidersPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const readable = perms.reads("key-provider");
  const write = perms.has("cluster.admin");
  const providers = useKeyProviders(readable);
  const nodes = useList("node");
  const ready = encryptionReady(nodes.data);
  const [creating, setCreating] = useState(false);
  const [shown, setShown] = useState<Shown | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);

  if (!readable) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/key-providers" />
        <p className="text-sm text-muted-foreground">{t("nav.noAccess")}</p>
      </div>
    );
  }

  const list = providers.data ?? [];
  const canCreate = write && ready;

  async function makeDefault(p: KeyProvider) {
    try {
      await call(
        api.PUT("/key-providers/{key}", {
          params: { path: { key: p.id } },
          body: { default: true },
        }),
      );
      toast.success(t("keyProviders.madeDefault", { name: p.name }));
      await refreshKeyProviders(queryClient);
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  return (
    // 설정 틀의 카드(저장 막대는 없다 — 동작마다 바로 보낸다)
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader
          nav="/settings/key-providers"
          intro={t("keyProviders.intro")}
          actions={
            write && (
              <Button disabled={!canCreate} onClick={() => setCreating(true)}>
                <Plus />
                {t("keyProviders.create")}
              </Button>
            )
          }
        />
        <SettingsCard
          id="key-providers"
          title={t("keyProviders.list")}
          alert={
            nodes.data &&
            !ready && <p className="text-sm text-warning-fg">{t("keyProviders.featureOff")}</p>
          }
        >
          {providers.data === undefined ? (
            <div className="px-4 py-3.5 sm:px-[18px]">
              <ListPending error={providers.error} />
            </div>
          ) : list.length === 0 ? (
            <div className="p-2">
              <EmptyState
                icon={KeyRound}
                title={t("keyProviders.empty")}
                description={t("keyProviders.emptyHint")}
              />
            </div>
          ) : (
            list.map((p) => (
              <ProviderRow
                key={p.id}
                provider={p}
                nodes={nodes.data ?? []}
                write={write}
                onDefault={() => void makeDefault(p)}
                onPending={(kind) => setPending({ kind, provider: p })}
              />
            ))
          )}
        </SettingsCard>
        {creating && (
          <CreateDialog
            first={list.length === 0}
            taken={list.map((p) => p.name)}
            onClose={() => setCreating(false)}
            onCreated={(name, kek, key) => {
              void refreshKeyProviders(queryClient);
              if (key) {
                setShown({ name, kek, key });
              } else {
                toast.success(t("keyProviders.created", { name }));
              }
            }}
          />
        )}
        {shown && <RecoveryDialog shown={shown} onClose={() => setShown(null)} />}
        <ConfirmDialog
          open={pending?.kind === "rotate"}
          onOpenChange={(open) => !open && setPending(null)}
          title={t("keyProviders.rotateTitle", { name: pending?.provider.name })}
          description={t(
            pending && providerKind(pending.provider) === "kmip"
              ? "keyProviders.rotateKmip"
              : "keyProviders.rotateBuiltin",
          )}
          confirmLabel={t("keyProviders.rotate")}
          onConfirm={async () => {
            const p = pending!.provider;
            const out = await call(
              api.POST("/key-providers/{key}/rotate", { params: { path: { key: p.id } } }),
            );
            await refreshKeyProviders(queryClient);
            toast.success(t("keyProviders.rotated", { name: p.name, count: out.rewrapped }));
            if (out.recovery_key) {
              setShown({ name: p.name, kek: providerOf(out).spec.kek_id, key: out.recovery_key });
            }
          }}
        />
        <ConfirmDialog
          open={pending?.kind === "delete"}
          onOpenChange={(open) => !open && setPending(null)}
          title={t("keyProviders.deleteTitle", { name: pending?.provider.name })}
          description={t("keyProviders.deleteDescription")}
          confirmLabel={t("common.delete")}
          onConfirm={async () => {
            await call(
              api.DELETE("/key-providers/{key}", {
                params: { path: { key: pending!.provider.id } },
              }),
            );
            await refreshKeyProviders(queryClient);
          }}
        />
        {pending?.kind === "restore" && (
          <RestoreDialog provider={pending.provider} onClose={() => setPending(null)} />
        )}
      </div>
    </SettingsDraftProvider>
  );
}

/** 공급자 한 줄: 이름·종류·KEK·주소, 기본 배지·노드 준비 칩, 받지 못한 노드의 까닭, 동작 */
function ProviderRow({
  provider: p,
  nodes,
  write,
  onDefault,
  onPending,
}: {
  provider: KeyProvider;
  nodes: readonly Node[];
  write: boolean;
  onDefault(): void;
  onPending(kind: Pending["kind"]): void;
}) {
  const { t } = useTranslation();
  const kind = providerKind(p);
  const kmip = kmipConfig(p);
  const { ready, missing } = readiness(p, nodes);
  const total = ready.length + missing.length;
  return (
    <SettingRow
      id={`key-provider-${p.id}`}
      name={p.name}
      description={[
        t(`keyProviders.kind.${kind}`),
        t("keyProviders.kek", { id: shortKek(p.spec.kek_id) }),
        ...(kmip ? [kmip.addresses.join(", ")] : []),
      ].join(" · ")}
      value={
        <span className="inline-flex flex-wrap items-center justify-end gap-1.5">
          {p.spec.default && <Pill tone="neutral">{t("keyProviders.default")}</Pill>}
          <StatusChip
            tone={total === 0 ? "neutral" : missing.length === 0 ? "success" : "warning"}
            hint={
              total === 0
                ? stateHint("keys.noNodes")
                : missing.length > 0 &&
                  stateHint("keys.missing", {
                    nodes: missing
                      .map(({ node, error }) => (error ? `${node.name} (${error})` : node.name))
                      .join(", "),
                  })
            }
          >
            {total === 0
              ? t("keyProviders.noNodes")
              : t("keyProviders.ready", { ready: ready.length, total })}
          </StatusChip>
        </span>
      }
      control={
        write && (
          <RowActions
            name={p.name}
            items={[
              !p.spec.default && {
                id: "default",
                label: t("keyProviders.makeDefault"),
                onSelect: onDefault,
              },
              {
                id: "rotate",
                label: t("keyProviders.rotate"),
                onSelect: () => onPending("rotate"),
              },
              kind === "builtin" && {
                id: "restore",
                label: t("keyProviders.restore"),
                onSelect: () => onPending("restore"),
              },
              {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                onSelect: () => onPending("delete"),
              },
            ]}
          />
        )
      }
    >
      {missing.length > 0 ? (
        <ul className="flex flex-col gap-0.5 text-xs">
          {missing.map(({ node, error }) => (
            <li key={node.id} className={error ? "text-danger-fg" : "text-muted-foreground"}>
              {error
                ? t("keyProviders.missing", { node: node.name, error })
                : t("keyProviders.missingNoError", { node: node.name })}
            </li>
          ))}
        </ul>
      ) : undefined}
    </SettingRow>
  );
}

interface Draft {
  kind: "builtin" | "kmip";
  name: string;
  makeDefault: boolean;
  addresses: string;
  ca: string;
  cert: string;
  key: string;
  username: string;
}

/** 입력 오류(칸 → 번역 키) */
export function draftErrors(d: Draft, taken: readonly string[]): Record<string, string> {
  const errors: Record<string, string> = {};
  if (!validName(d.name)) {
    errors.name = "vmForm.errors.name";
  } else if (taken.includes(d.name)) {
    errors.name = "errors.name_taken";
  }
  if (d.kind === "kmip") {
    if (addressList(d.addresses).length === 0) {
      errors.addresses = "keyProviders.errors.addresses";
    }
    for (const field of ["ca", "cert", "key"] as const) {
      if (!isPem(d[field])) {
        errors[field] = "keyProviders.errors.pem";
      }
    }
  }
  return errors;
}

/** `POST /key-providers` 본문 */
export function createBody(d: Draft, first: boolean) {
  const username = d.username.trim();
  return {
    name: d.name,
    ...(!first && d.makeDefault && { default: true }),
    kind:
      d.kind === "builtin"
        ? { builtin: {} }
        : {
            kmip: {
              addresses: addressList(d.addresses),
              ca_pem: d.ca.trim(),
              client_cert_pem: d.cert.trim(),
              client_key: d.key.trim(),
              ...(username && { username }),
            },
          },
  };
}

/** 더하기 서랍: 종류(내장·KMIP) → 이름(·기본으로) → KMIP 연결 칸 */
function CreateDialog({
  first,
  taken,
  onClose,
  onCreated,
}: {
  first: boolean;
  taken: readonly string[];
  onClose(): void;
  onCreated(name: string, kek: string, recoveryKey: string | undefined): void;
}) {
  const { t } = useTranslation();
  const kindId = useId();
  const [d, setD] = useState<Draft>({
    kind: "builtin",
    name: "",
    makeDefault: false,
    addresses: "",
    ca: "",
    cert: "",
    key: "",
    username: "",
  });
  const [tried, setTried] = useState(false);
  const errors = draftErrors(d, taken);
  const shownError = (field: string) => (tried ? errors[field] : undefined);
  const set = (patch: Partial<Draft>) => setD((x) => ({ ...x, ...patch }));
  const pem = (field: "ca" | "cert" | "key", rows: number) => (
    <Field
      id={`kp-${field}`}
      label={t(`keyProviders.${field}`)}
      help={t(`keyProviders.${field}Hint`)}
      error={shownError(field)}
    >
      {(a11y) => (
        <textarea
          id={`kp-${field}`}
          rows={rows}
          spellCheck={false}
          autoComplete="off"
          value={d[field]}
          onChange={(e) => set({ [field]: e.target.value })}
          className={TEXTAREA}
          {...a11y}
        />
      )}
    </Field>
  );
  return (
    <CreateSheet
      title={t("keyProviders.create")}
      description={t("keyProviders.createDescription")}
      submitLabel={t("keyProviders.create")}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (Object.keys(errors).length > 0) {
          return false;
        }
        const out = await call(api.POST("/key-providers", { body: createBody(d, first) }));
        onCreated(d.name, providerOf(out).spec.kek_id, out.recovery_key);
      }}
    >
      <div className="flex flex-col gap-4">
        <div className="flex flex-col gap-1.5">
          <span id={kindId} className="text-sm font-medium">
            {t("keyProviders.kindLabel")}
          </span>
          <ChoiceCards
            name="kp-kind"
            labelledBy={kindId}
            value={d.kind}
            onChange={(kind) => set({ kind })}
            choices={(["builtin", "kmip"] as const).map((k) => ({
              value: k,
              label: t(`keyProviders.kind.${k}`),
              description: t(`keyProviders.kindHint.${k}`),
            }))}
          />
        </div>
        <Field id="kp-name" label={t("keyProviders.name")} error={shownError("name")}>
          {(a11y) => (
            <Input
              id="kp-name"
              value={d.name}
              autoComplete="off"
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
        {!first && (
          <div className="flex items-center gap-2">
            <Checkbox
              id="kp-default"
              checked={d.makeDefault}
              onCheckedChange={(on) => set({ makeDefault: on === true })}
            />
            <Label htmlFor="kp-default" className="font-normal">
              {t("keyProviders.makeDefaultCheck")}
            </Label>
          </div>
        )}
        {d.kind === "kmip" && (
          <>
            <Field
              id="kp-addresses"
              label={t("keyProviders.addresses")}
              help={t("keyProviders.addressesHint")}
              error={shownError("addresses")}
            >
              {(a11y) => (
                <textarea
                  id="kp-addresses"
                  rows={2}
                  spellCheck={false}
                  autoComplete="off"
                  placeholder="kms.example.com:5696"
                  value={d.addresses}
                  onChange={(e) => set({ addresses: e.target.value })}
                  className={TEXTAREA}
                  {...a11y}
                />
              )}
            </Field>
            {pem("ca", 4)}
            {pem("cert", 4)}
            {pem("key", 4)}
            <Field
              id="kp-username"
              label={t("keyProviders.username")}
              help={t("keyProviders.usernameHint")}
            >
              {(a11y) => (
                <Input
                  id="kp-username"
                  value={d.username}
                  autoComplete="off"
                  onChange={(e) => set({ username: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </>
        )}
      </div>
    </CreateSheet>
  );
}

/** 복구 키를 한 번 보여 준다. "보관했습니다"를 고르기 전에는 닫히지 않는다(Esc·바깥 누름도). */
function RecoveryDialog({ shown, onClose }: { shown: Shown; onClose(): void }) {
  const { t } = useTranslation();
  const [saved, setSaved] = useState(false);
  const [nag, setNag] = useState(false);
  return (
    <Dialog open onOpenChange={(open) => !open && (saved ? onClose() : setNag(true))}>
      <DialogContent size="lg" showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{shown.name}</DialogTitle>
          <DialogDescription>{t("keyProviders.kek", { id: shown.kek })}</DialogDescription>
        </DialogHeader>
        <RecoveryKeyView
          store={shown.name}
          fingerprint={shown.kek}
          recoveryKey={shown.key}
          warning={t("keyProviders.recovery.warning")}
          printTitle={t("keyProviders.recovery.printTitle", { name: shown.name })}
          downloadName={`orbivisor-key-provider-${shown.name}-recovery-key.txt`}
          saved={saved}
          onSavedChange={(on) => {
            setSaved(on);
            setNag(false);
          }}
        />
        {nag && (
          <p role="alert" className="text-sm text-destructive">
            {t("keyProviders.recovery.confirmFirst")}
          </p>
        )}
        <DialogFooter>
          <Button type="button" disabled={!saved} onClick={onClose}>
            {t("keyProviders.recovery.done")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** 복구 키로 KEK 되살리기(`POST /key-providers/restore`): 글로 붙이거나 내려받은 `.txt`를 불러온다 */
function RestoreDialog({ provider, onClose }: { provider: KeyProvider; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [text, setText] = useState("");
  const [tried, setTried] = useState(false);
  const file = useRef<HTMLInputElement>(null);
  // 내려받은 파일에는 이름·지문·경고 줄이 함께 있다 — `OPK1-`로 시작하는 줄을 쓴다
  const key = (text.split("\n").find((l) => l.trim().startsWith("OPK1-")) ?? text).trim();
  return (
    <FormDialog
      title={t("keyProviders.restoreTitle", { name: provider.name })}
      description={t("keyProviders.restoreDescription")}
      submitLabel={t("keyProviders.restore")}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (key === "") {
          return false;
        }
        await call(
          api.POST("/key-providers/restore", { body: { name: provider.name, recovery_key: key } }),
        );
        await refreshKeyProviders(queryClient);
        toast.success(t("keyProviders.restored", { name: provider.name }));
      }}
    >
      <Field
        id="kp-recovery"
        label={t("keyProviders.recoveryKey")}
        help={t("keyProviders.recoveryKeyHint")}
        error={tried && key === "" ? "keyProviders.errors.recoveryKey" : undefined}
      >
        {(a11y) => (
          <textarea
            id="kp-recovery"
            rows={3}
            spellCheck={false}
            autoComplete="off"
            value={text}
            onChange={(e) => setText(e.target.value)}
            className={TEXTAREA}
            {...a11y}
          />
        )}
      </Field>
      <div>
        <input
          ref={file}
          type="file"
          accept=".txt,text/plain"
          className="sr-only"
          tabIndex={-1}
          aria-hidden
          onChange={(e) => void e.target.files?.[0]?.text().then(setText)}
        />
        <Button type="button" variant="outline" size="sm" onClick={() => file.current?.click()}>
          <Upload />
          {t("keyProviders.loadFile")}
        </Button>
      </div>
    </FormDialog>
  );
}
