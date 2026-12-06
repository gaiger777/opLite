// 백업 저장소 만들기 작성기(만들기 개편 설계 §10 #8 — C서): [백엔드 카드] → [위치(백업 풀 / S3 — 고급 접힘)], [이름]·[새로·붙이기],
// [암호화]·[백업 잠금], [정리]·[검증]. 값 꼴·검사·본문은 `backupStores/stores.ts`(옛 서랍의 것 그대로 — 바이트 같음). 잠금 정책은
// 보내기 전 이름 치기 확인, 새 키면 같은 자리에 복구 키를 한 번만 보이고 "저장했습니다" 전에는 닫히지 않는다(그대로).
// 백업 풀이 없으면 위치 창 안 빠른 카드로 백업 풀을 만들고 바로 고른다(막다른 길 — 설계 §6).
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, StoragePool } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { PolicyConfirmDialog } from "@/backups/BackupGuard";
import { backupPools } from "@/backups/backups";
import { RecoveryKeyView } from "@/backupStores/RecoveryKey";
import {
  type BackupStore,
  checkStoreStep,
  createBodyOf,
  type CreateStoreRequest,
  emptyStoreForm,
  refreshStores,
  type StoreForm,
} from "@/backupStores/stores";
import {
  DaysField,
  EncryptionStep,
  ImmutableField,
  TEXTAREA,
  VerifyFields,
} from "@/backupStores/StoreWizard";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { ChoiceCards, ChoiceList } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import { QuickCreate } from "@/composer/QuickCreate";
import { roomiestPool, uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { formatBytes } from "@/lib/format";
import { LocalForm, only } from "@/storage/create/parts";
import { poolCapacity } from "@/storage/pools";
import { trackTask } from "@/tasks/tasks";

export interface StoreValues extends StoreForm {
  /** 이름을 사람이 고치기 전 */
  nameAuto: boolean;
  /** 풀을 사람이 고르기 전(여유 가장 큰 백업 풀) */
  poolAuto: boolean;
}

interface World {
  pools: StoragePool[];
  nodes: Node[];
  taken: string[];
}

/** 칸 → 패널·요소 id */
const FIELDS: Record<string, [panel: string, id: string]> = {
  name: ["name", "store-name"],
  pool: ["location", "store-pool"],
  endpoint: ["location", "store-endpoint"],
  bucket: ["location", "store-bucket"],
  region: ["location", "store-region"],
  prefix: ["location", "store-prefix"],
  caPem: ["location", "store-ca"],
  accessKeyId: ["location", "store-access-key"],
  secretKey: ["location", "store-secret-key"],
  storeId: ["access", "store-id"],
  recoveryKey: ["encryption", "store-recovery-key"],
  unlockPassphrase: ["encryption", "store-unlock"],
  escrowPassphrase: ["encryption", "store-escrow"],
  immutableDays: ["lock", "store-immutable"],
  gcAt: ["gc", "store-gc-at"],
  verifyAt: ["verify", "store-verify-at"],
  reverifyDays: ["verify", "store-verify-reverify"],
};
const fieldsOf = (panel: string) => Object.keys(FIELDS).filter((k) => FIELDS[k]![0] === panel);

/** 모든 칸의 오류(옛 서랍이 만들 때 본 세 구획 그대로) */
export function storeErrors(v: StoreForm, taken: readonly string[]): Record<string, string> {
  return Object.assign(
    {},
    ...(["backend", "encryption", "schedule"] as const).map((step) =>
      checkStoreStep(v, step, taken),
    ),
  ) as Record<string, string>;
}

/** 첫 값: 이름 `store`(겹치지 않게), 풀은 여유 가장 큰 백업 풀 */
export function initialStore(w: World): StoreValues {
  const best = roomiestPool(backupPools(w.pools), w.nodes);
  return {
    ...emptyStoreForm(best?.value.name ?? ""),
    name: uniqueName("store", w.taken),
    nameAuto: true,
    poolAuto: best !== null,
  };
}

/**
 * 비슷하게 만들기(설계 §7): 백엔드·일정·암호화 쓰임을 베끼고 이름은 겹치지 않게. S3 비밀 키·복구 키·암호 문구는 비운다(다시 입력).
 * 같은 버킷 자리를 두 저장소가 쓰지 않게 S3 접두사는 새 이름으로. 읽기 전용 붙이기는 베끼지 않는다(새 저장소).
 */
export function storeFrom(store: BackupStore, w: World): StoreValues {
  const name = uniqueName(store.name, w.taken);
  const b = store.spec.backend;
  const base = emptyStoreForm("pool" in b ? b.pool : "");
  const v = store.spec.verify;
  return {
    ...base,
    name,
    nameAuto: false,
    poolAuto: false,
    ...("s3" in b && {
      backend: "s3" as const,
      endpoint: b.s3.endpoint,
      region: b.s3.region,
      bucket: b.s3.bucket,
      prefix: `${name}/`,
      pathStyle: b.s3.path_style === true,
      caPem: b.s3.ca_pem ?? "",
      accessKeyId: b.s3.access_key_id,
    }),
    encryption: store.spec.encryption ? "generate" : "none",
    gcAt: store.spec.gc.at,
    gcDays: [...(store.spec.gc.days ?? [])],
    verify: v !== undefined,
    ...(v && {
      verifyAt: v.schedule.at,
      verifyDays: [...(v.schedule.days ?? [])],
      reverifyDays: String(v.reverify_days),
      verifyMode: v.mode,
      verifyNew: v.verify_new === true,
    }),
  };
}

type Ask = { name: string; days: number; answer(ok: boolean): void };

export function StoreCreate({
  taken,
  from,
  onClose,
}: {
  /** 있는 저장소 이름 */
  taken: string[];
  from?: BackupStore;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const perms = usePermissions();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const world: World = {
    pools: pools.data ?? [],
    nodes: nodes.data ?? [],
    taken,
  };
  const ctx: CreateCtx<World> = { world, perms, folder: "", ready: pools.isSuccess };
  // 새 키면 한 번만 오는 복구 키(설계 §9.4) — 작성기 대신 같은 자리에 보인다
  const [created, setCreated] = useState<{
    name: string;
    fingerprint?: string;
    key: string;
  } | null>(null);
  // 작성기가 닫자고 함(만든 뒤 포함) — 복구 키를 받았으면 닫지 않고 키를 보인다
  const [closing, setClosing] = useState(false);
  useEffect(() => {
    if (closing && !created) {
      onClose();
    }
  }, [closing, created, onClose]);
  const [ask, setAsk] = useState<Ask | null>(null);
  const spec = useMemo(
    () =>
      storeSpec(t, from, {
        confirm: (name, days) =>
          new Promise<boolean>((resolve) =>
            setAsk({
              name,
              days,
              answer: (ok) => {
                setAsk(null);
                resolve(ok);
              },
            }),
          ),
        created: (result, name) => {
          if (result.recovery_key) {
            setCreated({
              name,
              fingerprint: result.store.spec.encryption?.fingerprint,
              key: result.recovery_key,
            });
          } else {
            toast.success(t("storageCreate.backupStores.created", { name }));
          }
          trackTask(result.task, t("tasks.op.backup-store-init", { target: name }));
          void refreshStores(queryClient);
        },
      }),
    [t, from, queryClient],
  );
  if (created) {
    return <KeySheet created={created} onClose={onClose} />;
  }
  return (
    <>
      <Composer spec={spec} ctx={ctx} as="sheet" onClose={() => setClosing(true)} />
      {ask && (
        <PolicyConfirmDialog
          open
          target={{ kind: "store", name: ask.name }}
          days={ask.days}
          onOpenChange={(open) => !open && ask.answer(false)}
          onConfirm={async () => ask.answer(true)}
        />
      )}
    </>
  );
}

type T = ReturnType<typeof useTranslation>["t"];
type Result = Awaited<ReturnType<typeof postStore>>;

const postStore = (body: CreateStoreRequest) => call(api.POST("/backup-stores", { body }));

function storeSpec(
  t: T,
  from: BackupStore | undefined,
  host: {
    confirm(name: string, days: number): Promise<boolean>;
    created(result: Result, name: string): void;
  },
): ComposerSpec<StoreValues, CreateStoreRequest, World> {
  const panel = (
    id: string,
    title: string,
    at: { col: number; row: number },
    summary: PanelSpec<StoreValues, World>["summary"],
    fields: (
      v: StoreValues,
      set: (patch: Partial<StoreValues>) => void,
      errors: Record<string, string>,
      ctx: CreateCtx<World>,
    ) => React.ReactNode,
    extra: Partial<PanelSpec<StoreValues, World>> = {},
  ): PanelSpec<StoreValues, World> => ({
    id,
    title,
    at,
    summary,
    picker: ({ v, ctx, choose }) => (
      <LocalForm
        v={v}
        choose={choose}
        check={(next) => only(storeErrors(next, ctx.world.taken), fieldsOf(id))}
      >
        {(l, set, errors) => fields(l, set, errors, ctx)}
      </LocalForm>
    ),
    ...extra,
  });
  const panels: PanelSpec<StoreValues, World>[] = [
    {
      id: "backend",
      title: t("backupStores.backend"),
      required: true,
      at: { col: 1, row: 1 },
      wide: true,
      summary: (v) => t(`backupStores.backendKind.${v.backend}`),
      picker: ({ v, choose }) => (
        <ChoiceCards
          label={t("backupStores.backend")}
          choices={(["pool", "s3"] as const).map((backend) => ({
            id: backend,
            label: t(`backupStores.backendKind.${backend}`),
            description: t(`storageCreate.store.backend.${backend}`),
            current: v.backend === backend,
            onChoose: () => choose({ ...v, backend }),
          }))}
        />
      ),
    },
    {
      id: "location",
      title: t("storageCreate.backupStores.section.backend"),
      required: true,
      at: { col: 2, row: 1 },
      wide: true,
      summary: (v) =>
        v.backend === "pool"
          ? v.pool
          : v.endpoint && v.bucket
            ? `${v.endpoint.replace(/^https:\/\//, "")} · ${v.bucket}`
            : "",
      auto: (v) => (v.backend === "pool" && v.poolAuto ? t("composer.why.roomiestPool") : null),
      picker: (p) => (p.v.backend === "pool" ? <PoolPicker {...p} /> : <S3Picker {...p} />),
    },
    panel(
      "name",
      t("common.name"),
      { col: 1, row: 2 },
      (v) => v.name,
      (l, set, errors) => (
        <Field
          id="store-name"
          label={t("common.name")}
          error={errors.name}
          help={t("storageCreate.help.backupStores.name")}
        >
          {(a11y) => (
            <Input
              id="store-name"
              autoComplete="off"
              data-1p-ignore=""
              data-lpignore="true"
              value={l.name}
              onChange={(e) => set({ name: e.target.value, nameAuto: false })}
              {...a11y}
            />
          )}
        </Field>
      ),
      { required: true, auto: (v) => (v.nameAuto ? t("storageCreate.store.why.name") : null) },
    ),
    panel(
      "access",
      t("storageCreate.store.access"),
      { col: 2, row: 2 },
      (v) =>
        v.readOnly
          ? t("storageCreate.store.attach", { id: v.storeId || "…" })
          : t("storageCreate.store.fresh"),
      (l, set, errors) => (
        <>
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center gap-2">
              <Checkbox
                id="store-read-only"
                checked={l.readOnly}
                aria-describedby="store-read-only-hint"
                onCheckedChange={(on) =>
                  set({
                    readOnly: on === true,
                    // 읽기 전용은 있는 저장소를 연다 — 새 키를 만들지 않는다.
                    ...(on === true && l.encryption === "generate" && { encryption: "none" }),
                  })
                }
              />
              <Label htmlFor="store-read-only">{t("backupStores.readOnly")}</Label>
            </div>
            <p id="store-read-only-hint" className="text-xs text-muted-foreground">
              {t("storageCreate.backupStores.readOnlyHint")}
            </p>
          </div>
          {l.readOnly && l.backend === "pool" && (
            <Field
              id="store-id"
              label={t("storageCreate.backupStores.storeId")}
              error={errors.storeId}
              help={t("storageCreate.backupStores.storeIdHint")}
            >
              {(a11y) => (
                <Input
                  id="store-id"
                  autoComplete="off"
                  value={l.storeId}
                  onChange={(e) => set({ storeId: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          )}
        </>
      ),
    ),
    panel(
      "encryption",
      t("backupStores.encryption"),
      { col: 1, row: 3 },
      (v) => t(`backupStores.encrypt.${v.encryption}`),
      (l, set, errors) => <EncryptionStep form={l} errors={errors} onChange={set} />,
      { wide: true },
    ),
    panel(
      "lock",
      t("storageCreate.backupStores.section.lock"),
      { col: 2, row: 3 },
      (v) =>
        v.immutableDays.trim() === ""
          ? t("storageCreate.store.lockOff")
          : t("storageCreate.store.lockDays", { count: Number(v.immutableDays.trim()) }),
      (l, set, errors) => (
        <ImmutableField
          id="store-immutable"
          value={l.immutableDays}
          error={errors.immutableDays}
          onChange={(immutableDays) => set({ immutableDays })}
        />
      ),
      // 읽기 전용으로 붙인 저장소는 백업을 지우지 않는다 — 정책은 주인 클러스터가 정한다. 정책은 루트 `backup.lock`이다.
      { visible: (v, ctx) => !v.readOnly && ctx.perms.has("backup.lock") },
    ),
    panel(
      "gc",
      t("storageCreate.store.gc"),
      { col: 1, row: 4 },
      (v) => schedule(t, v.gcAt, v.gcDays),
      (l, set, errors) => (
        <>
          <Field
            id="store-gc-at"
            label={t("backupStores.gcAt")}
            error={errors.gcAt}
            help={t("help.backupStores.gcAt")}
            info="backupStores.gc"
          >
            {(a11y) => (
              <Input
                id="store-gc-at"
                placeholder="05:00"
                value={l.gcAt}
                onChange={(e) => set({ gcAt: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <DaysField
            id="store-gc-day"
            legend={t("backupStores.gcDays")}
            days={l.gcDays}
            onChange={(gcDays) => set({ gcDays })}
          />
        </>
      ),
      { wide: true },
    ),
    panel(
      "verify",
      t("storageCreate.store.verify"),
      { col: 2, row: 4 },
      (v) =>
        v.verify ? schedule(t, v.verifyAt, v.verifyDays) : t("storageCreate.store.verifyOff"),
      (l, set, errors) => (
        <VerifyFields id="store-verify" form={l} errors={errors} onChange={set} />
      ),
      { wide: true },
    ),
  ];

  return {
    id: "backup-store",
    title: () => t("backupStores.createTitle"),
    initial: (ctx) => (from ? storeFrom(from, ctx.world) : initialStore(ctx.world)),
    panels,
    links: [{ from: "backend", to: "location" }],
    problems: (v, ctx) =>
      Object.entries(storeErrors(v, ctx.world.taken)).flatMap(([field, key]): Problem[] =>
        FIELDS[field]
          ? [
              {
                at: FIELDS[field][0],
                field: FIELDS[field][1],
                key,
                level: "error",
                source: "browser",
              },
            ]
          : [],
      ),
    request: (v) => createBodyOf(v),
    // 요청 보기에서 비밀은 가린다
    mask: (req) => ({
      ...req,
      ...("s3" in req.spec.backend && {
        spec: {
          ...req.spec,
          backend: { s3: { ...req.spec.backend.s3, secret_access_key: "***" } },
        },
      }),
      ...(req.encryption &&
        "recovery_key" in req.encryption && { encryption: { recovery_key: "***" } }),
      ...(req.encryption &&
        "escrow_passphrase" in req.encryption && { encryption: { escrow_passphrase: "***" } }),
      ...(req.escrow_passphrase !== undefined && { escrow_passphrase: "***" }),
    }),
    // 되돌릴 수 없는 잠금 정책이면 저장소 이름을 한 번 더 친다(리뷰 1 웹 중요 1)
    confirm: (v) =>
      !v.readOnly && v.immutableDays.trim() !== ""
        ? host.confirm(v.name, Number(v.immutableDays.trim()))
        : Promise.resolve(true),
    submit: async (req) => {
      const result = await postStore(req);
      host.created(result, req.name);
      return { name: req.name };
    },
    sentence: (v) =>
      t("storageCreate.store.sentence", {
        name: v.name || "…",
        where:
          v.backend === "pool"
            ? v.pool || "…"
            : v.bucket
              ? `s3://${v.bucket}${v.prefix ? `/${v.prefix}` : ""}`
              : "S3",
        encryption: t(`backupStores.encrypt.${v.encryption}`),
      }),
  };
}

/** "매일 05:00" / "일·수 06:00" */
function schedule(t: T, at: string, days: readonly string[]) {
  return days.length === 0
    ? t("storageCreate.store.daily", { at })
    : `${days.map((d) => t(`backupJobs.day.${d}`)).join("·")} ${at}`;
}

/** 백업 풀 고르기(여유 막대 글). 백업 풀이 없으면 까닭과 함께 그 자리에서 백업 풀을 만드는 빠른 카드(루트 관리자만) */
function PoolPicker({ v, ctx, choose }: PickerProps<StoreValues, World>) {
  const { t } = useTranslation();
  const pools = backupPools(ctx.world.pools);
  const free = (p: StoragePool) => {
    const caps = poolCapacity(p, ctx.world.nodes);
    const best = caps.reduce<number | null>(
      (m, c) => (m === null || c.free > m ? c.free : m),
      null,
    );
    return best === null ? undefined : t("storageCreate.free", { size: formatBytes(best) });
  };
  return (
    <div id="store-pool" tabIndex={-1} className="flex flex-col gap-3 outline-none">
      {pools.length > 0 ? (
        <ChoiceList
          label={t("backups.pool")}
          choices={pools.map((p) => ({
            id: p.name,
            label: p.name,
            detail: free(p),
            current: v.pool === p.name,
            onChoose: () => choose({ ...v, pool: p.name, poolAuto: false }),
          }))}
        />
      ) : (
        <p role="alert" className="text-sm text-muted-foreground">
          {t("backups.noPools")}
        </p>
      )}
      {pools.length === 0 && ctx.perms.has("cluster.admin") && (
        <BackupPoolCard
          taken={ctx.world.pools.map((p) => p.name)}
          onMade={(pool) => choose({ ...v, pool, poolAuto: false })}
        />
      )}
      <p className="text-xs text-muted-foreground">{t("storageCreate.backupStores.poolHint")}</p>
    </div>
  );
}

/** 패널 안 빠른 카드: 디렉터리 백업 풀 하나(한 겹만 — 이 안에서 또 만들기는 없음) */
function BackupPoolCard({ taken, onMade }: { taken: string[]; onMade(pool: string): void }) {
  const { t } = useTranslation();
  return (
    <QuickCreate<{ name: string; path: string }>
      title={t("storageCreate.store.newPool")}
      openLabel={t("storageCreate.store.newPool")}
      defaultOpen
      initial={() => ({ name: uniqueName("backups", taken), path: "/var/lib/orbivisor/backups" })}
      fields={(f, set) => (
        <>
          <label className="flex flex-col gap-1 text-sm">
            {t("common.name")}
            <Input value={f.name} onChange={(e) => set({ name: e.target.value })} />
          </label>
          <label className="flex flex-col gap-1 text-sm">
            {t("storageCreate.pools.path")}
            <Input value={f.path} onChange={(e) => set({ path: e.target.value })} />
          </label>
        </>
      )}
      problem={(f) => (f.path.startsWith("/") ? null : t("storageCreate.pools.errors.path"))}
      onCreate={async (f) => {
        await call(
          api.POST("/storage-pools", {
            body: {
              name: f.name,
              spec: { backend: { kind: "dir", path: f.path }, nodes: [], backups: true },
            },
          }),
        );
        toast.success(t("storageCreate.pools.created", { name: f.name }));
        onMade(f.name);
      }}
    />
  );
}

/** S3 끝점·버킷·자격 증명(자주 바꾸지 않는 리전·접두사·경로 방식·CA는 접힘 — 틀린 칸이 있으면 펴짐) */
function S3Picker({ v, ctx, choose }: PickerProps<StoreValues, World>) {
  const { t } = useTranslation();
  const [advanced, setAdvanced] = useState(false);
  return (
    <LocalForm
      v={v}
      choose={choose}
      check={(next) => only(storeErrors(next, ctx.world.taken), fieldsOf("location"))}
    >
      {(l, set, errors) => {
        const text = (
          id: string,
          key: keyof StoreForm,
          label: string,
          extra: { hint?: string; placeholder?: string; type?: string } = {},
        ) => (
          <Field id={id} label={label} error={errors[key]} help={extra.hint}>
            {(a11y) => (
              <Input
                id={id}
                type={extra.type}
                // 비밀번호 칸의 `off`는 Chromium이 무시하고 로그인 암호를 채운다 — 새 비밀로 두고, 나머지 칸은 암호 관리자가 보지 않게.
                autoComplete={extra.type === "password" ? "new-password" : "off"}
                {...(extra.type !== "password" && {
                  "data-1p-ignore": "",
                  "data-lpignore": "true",
                })}
                placeholder={extra.placeholder}
                value={l[key] as string}
                onChange={(e) => set({ [key]: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        );
        const advancedError = ["region", "prefix", "caPem"].some((key) => errors[key]);
        return (
          <>
            {text("store-endpoint", "endpoint", t("storageCreate.backupStores.endpoint"), {
              placeholder: "https://s3.example.com",
              hint: t("storageCreate.backupStores.endpointHint"),
            })}
            {text("store-bucket", "bucket", t("storageCreate.backupStores.bucket"), {
              hint: t("storageCreate.help.backupStores.bucket"),
            })}
            {text("store-access-key", "accessKeyId", t("storageCreate.backupStores.accessKeyId"), {
              hint: t("storageCreate.help.backupStores.accessKeyId"),
            })}
            {text("store-secret-key", "secretKey", t("storageCreate.backupStores.secretKey"), {
              type: "password",
              hint: t("storageCreate.backupStores.secretHint"),
            })}
            <details
              open={advanced || advancedError}
              onToggle={(e) => setAdvanced(e.currentTarget.open)}
              className="rounded-md border px-3 py-1.5"
            >
              <summary className="cursor-pointer text-sm font-medium">
                {t("storageCreate.backupStores.s3Advanced")}
              </summary>
              <div className="mt-3 flex flex-col gap-4">
                {text("store-region", "region", t("storageCreate.backupStores.region"), {
                  hint: t("storageCreate.help.backupStores.region"),
                })}
                {text("store-prefix", "prefix", t("storageCreate.backupStores.prefix"), {
                  hint: t("storageCreate.backupStores.prefixHint"),
                })}
                <div className="flex items-center gap-2">
                  <Checkbox
                    id="store-path-style"
                    checked={l.pathStyle}
                    onCheckedChange={(on) => set({ pathStyle: on === true })}
                  />
                  <Label htmlFor="store-path-style">
                    {t("storageCreate.backupStores.pathStyle")}
                  </Label>
                </div>
                <Field
                  id="store-ca"
                  label={t("storageCreate.backupStores.caPem")}
                  error={errors.caPem}
                  help={t("storageCreate.backupStores.caHint")}
                >
                  {(a11y) => (
                    <textarea
                      id="store-ca"
                      rows={3}
                      spellCheck={false}
                      autoComplete="off"
                      value={l.caPem}
                      onChange={(e) => set({ caPem: e.target.value })}
                      className={TEXTAREA}
                      {...a11y}
                    />
                  )}
                </Field>
              </div>
            </details>
          </>
        );
      }}
    </LocalForm>
  );
}

/** 새 키의 복구 키(한 번만 — 인쇄·복사, "저장했습니다" 전에는 Esc·바깥 누름으로도 닫히지 않는다) */
function KeySheet({
  created,
  onClose,
}: {
  created: { name: string; fingerprint?: string; key: string };
  onClose(): void;
}) {
  const { t } = useTranslation();
  const [saved, setSaved] = useState(false);
  const [nag, setNag] = useState(false);
  return (
    <Sheet open onOpenChange={(open) => !open && (saved ? onClose() : setNag(true))}>
      <SheetContent data-slot="create-sheet" size="lg" className="gap-0">
        <div className="flex shrink-0 flex-col gap-1 border-b px-5 py-4 pr-12">
          <SheetTitle className="text-base font-semibold">
            {t("backupStores.createTitle")}
          </SheetTitle>
          <SheetDescription className="text-[13px]">
            {t("storageCreate.backupStores.createDescription")}
          </SheetDescription>
        </div>
        <div data-slot="create-sheet-body" className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          <div className="flex flex-col gap-4">
            <RecoveryKeyView
              store={created.name}
              fingerprint={created.fingerprint}
              recoveryKey={created.key}
              saved={saved}
              onSavedChange={(on) => {
                setSaved(on);
                setNag(false);
              }}
            />
            {nag && (
              <p role="alert" className="text-sm text-destructive">
                {t("storageCreate.backupStores.key.confirmFirst")}
              </p>
            )}
          </div>
        </div>
        <div
          data-slot="create-sheet-footer"
          className="flex shrink-0 items-center justify-end gap-2 border-t bg-popover px-5 py-3"
        >
          <Button
            type="button"
            disabled={!saved}
            onClick={() => {
              toast.success(t("storageCreate.backupStores.created", { name: created.name }));
              onClose();
            }}
          >
            {t("backupStores.done")}
          </Button>
        </div>
      </SheetContent>
    </Sheet>
  );
}
