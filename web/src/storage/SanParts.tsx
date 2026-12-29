// 계획 91-5 SAN 화면 조각: 풀 만들기의 CHAP 칸·추가 포털 칩, 풀 서랍의 노드 iSCSI·공유 VG 줄과 host_id 겹침 띠, 설정 탭의 CHAP·추가 포털,
// 볼륨의 "qcow2로 복사". 문구는 늦게 받는 `san` 묶음(`sanStrings.ts`) — 그리는 쪽이 `useSanStrings()`가 참일 때만 그린다.
import { TriangleAlert, X } from "lucide-react";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { StoragePool, Volume } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { cn } from "@/lib/utils";
import { FC_SAN } from "@/storage/fc";
import { poolNodes, type PoolState } from "@/storage/pools";
import {
  type ChapInput,
  chapBody,
  chapErrors,
  clusterHas,
  EMPTY_CHAP,
  extraPortalError,
  ISCSI_CHAP,
  lockHostClashes,
  nvmeAuthBody,
  nvmeKeyErrors,
  nvmePortalError,
  SAN_CONNECT,
} from "@/storage/san";
import { SanGrowDialog } from "@/storage/SanGrowDialog";
import { volumeNameError } from "@/storage/volumes";
import { trackTask } from "@/tasks/tasks";

/** 비밀 입력 — 보이지 않고, 브라우저가 채우거나 기억하지 않는다 */
const SECRET = { type: "password", autoComplete: "off", spellCheck: false } as const;

/**
 * 풀 만들기의 CHAP 칸(사용자·비밀, "상호 CHAP" 체크 → 타깃 사용자·비밀). 값은 부르는 쪽의 상태에만 있다(초안·저장소에 두지 않음).
 */
export function ChapFields({
  value,
  onChange,
  errors,
}: {
  value: ChapInput;
  onChange(value: ChapInput): void;
  errors: Partial<Record<keyof ChapInput, string>>;
}) {
  const { t } = useTranslation();
  const set = (patch: Partial<ChapInput>) => onChange({ ...value, ...patch });
  return (
    <>
      <Field
        id="pool-chap-user"
        label={t("san.chap.user")}
        error={errors.user}
        help={t("san.chap.userHint")}
        info="pools.chap"
      >
        {(a11y) => (
          <Input
            id="pool-chap-user"
            autoComplete="off"
            value={value.user}
            onChange={(e) => set({ user: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="pool-chap-secret"
        label={t("san.chap.secret")}
        error={errors.secret}
        help={t("san.chap.secretHint")}
      >
        {(a11y) => (
          <Input
            id="pool-chap-secret"
            {...SECRET}
            value={value.secret}
            onChange={(e) => set({ secret: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <Checkbox
            id="pool-chap-mutual"
            checked={value.mutual}
            onCheckedChange={(v) => set({ mutual: v === true })}
            aria-describedby="pool-chap-mutual-hint"
          />
          <Label htmlFor="pool-chap-mutual">{t("san.chap.mutual")}</Label>
        </div>
        <p id="pool-chap-mutual-hint" className="text-xs text-muted-foreground">
          {t("san.chap.mutualHint")}
        </p>
      </div>
      {value.mutual && (
        <>
          <Field
            id="pool-chap-mutual-user"
            label={t("san.chap.mutualUser")}
            error={errors.mutualUser}
          >
            {(a11y) => (
              <Input
                id="pool-chap-mutual-user"
                autoComplete="off"
                value={value.mutualUser}
                onChange={(e) => set({ mutualUser: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id="pool-chap-mutual-secret"
            label={t("san.chap.mutualSecret")}
            error={errors.mutualSecret}
            help={t("san.chap.mutualSecretHint")}
          >
            {(a11y) => (
              <Input
                id="pool-chap-mutual-secret"
                {...SECRET}
                value={value.mutualSecret}
                onChange={(e) => set({ mutualSecret: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        </>
      )}
    </>
  );
}

/**
 * 추가 포털 칩 목록: 칸에 쓰고 "더하기"(또는 Enter) → 칩, 칩의 ×로 뺀다. 더할 때 서버처럼 검사한다(꼴·주 포털·겹침·7개).
 */
export function PortalList({
  id,
  portals,
  primary,
  onChange,
  nvme = false,
  missing,
}: {
  id: string;
  portals: string[];
  primary: string;
  onChange(portals: string[]): void;
  /** NVMe/TCP의 포털 목록(주 포털 없이 이것이 모두다 — 계획 181) */
  nvme?: boolean;
  /** 목록이 비었다는 오류(번역 키) */
  missing?: string;
}) {
  const { t } = useTranslation();
  const [text, setText] = useState("");
  const [error, setError] = useState<string>();
  const add = () => {
    const portal = text.trim();
    const found = nvme
      ? nvmePortalError(portal, portals)
      : extraPortalError(portal, portals, primary);
    setError(found);
    if (!found) {
      onChange([...portals, portal]);
      setText("");
    }
  };
  const label = t(nvme ? "san.nvme.portals" : "san.portals.label");
  return (
    <div className="flex flex-col gap-2">
      <Field
        id={id}
        label={label}
        error={error ?? missing}
        help={t(nvme ? "san.nvme.portalsHint" : "san.portals.hint")}
      >
        {(a11y) => (
          <div className="flex gap-2">
            <Input
              id={id}
              placeholder={nvme ? "10.0.0.5" : "10.0.2.9:3260"}
              value={text}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => {
                // 폼을 보내지 않고 칩으로 더한다
                if (e.key === "Enter") {
                  e.preventDefault();
                  add();
                }
              }}
              {...a11y}
            />
            <Button type="button" variant="outline" onClick={add}>
              {t("san.portals.add")}
            </Button>
          </div>
        )}
      </Field>
      {portals.length > 0 && (
        <ul aria-label={label} className="flex flex-wrap gap-1.5">
          {portals.map((p) => (
            <li
              key={p}
              className="inline-flex items-center gap-1 rounded-md border bg-muted px-2 py-0.5 font-mono text-xs"
            >
              {p}
              <button
                type="button"
                aria-label={t("san.portals.remove", { portal: p })}
                className="rounded-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
                onClick={() => onChange(portals.filter((x) => x !== p))}
              >
                <X aria-hidden className="size-3" />
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/**
 * 풀 서랍 노드 줄의 SAN 사실(노드가 알린 것만): 이니시에이터 이름 + 복사, 세션 수, VG UUID·잠금·host_id. 알린 것이 없으면 그리지 않는다.
 * 포털이 둘 이상(`portals` — 주 포털 + 추가 포털)이면 세션 수를 포털 수와 함께 보이고, 모자라면 빠진 경로를 경고 색으로 알린다
 * (노드는 포털 하나라도 붙으면 준비됨이라 다중 경로가 깨진 것을 이것만 보인다).
 */
export function SanNodeFacts({
  pool,
  node: { id, name: node },
  state,
  portals = 1,
}: {
  pool: string;
  node: { id: string; name: string };
  state: PoolState | undefined;
  portals?: number;
}) {
  const { t } = useTranslation();
  const iscsi = state?.iscsi;
  const nvme = state?.nvme;
  const vg = state?.shared_vg;
  const fc = state?.fc ?? [];
  const broken = fc.filter((p) => p.state !== "live");
  const missing = broken.filter((p) => !p.accepted);
  const total = fc.length - broken.length + missing.length;
  if (!iscsi && !nvme && !vg && fc.length === 0) {
    return null;
  }
  return (
    <div
      data-san-node={node}
      className="flex min-w-0 flex-col gap-0.5 text-xs text-muted-foreground sm:col-span-2"
    >
      {iscsi && (
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
          {iscsi.initiator && (
            <span className="inline-flex min-w-0 items-center gap-1">
              <span>{t("san.node.initiator")}</span>
              <span className="min-w-0 font-mono break-all text-foreground">{iscsi.initiator}</span>
              <CopyButton text={iscsi.initiator} label={t("san.node.copyInitiator", { node })} />
            </span>
          )}
          {portals < 2 ? (
            <span>{t("san.node.sessions", { count: iscsi.sessions })}</span>
          ) : iscsi.sessions < portals ? (
            <span data-san-path-missing className="text-warning-fg">
              {t("san.node.sessionsMissing", { count: iscsi.sessions, total: portals })}
            </span>
          ) : (
            <span>{t("san.node.sessionsOf", { count: iscsi.sessions, total: portals })}</span>
          )}
        </div>
      )}
      {nvme && (
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
          {nvme.host_nqn && (
            <span className="inline-flex min-w-0 items-center gap-1">
              <span>{t("san.node.hostNqn")}</span>
              <span className="min-w-0 font-mono break-all text-foreground">{nvme.host_nqn}</span>
              <CopyButton text={nvme.host_nqn} label={t("san.node.copyHostNqn", { node })} />
            </span>
          )}
          {nvme.paths.map((p) => (
            <span
              key={p.portal}
              data-san-path={p.state}
              className={p.state === "live" ? undefined : "text-warning-fg"}
            >
              {p.portal} {t(`san.node.path.${p.state}`)}
            </span>
          ))}
        </div>
      )}
      {fc.length > 0 && (
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
          <span>{t("san.fc.paths", { count: fc.length - broken.length, total })}</span>
          {broken.map((p) => (
            <span
              key={`${p.port} ${p.target}`}
              data-san-path={p.state}
              className={cn("break-all", !p.accepted && "text-warning-fg")}
            >
              {p.port} → {p.target} {t(p.accepted ? "san.fc.accepted" : `san.node.path.${p.state}`)}
            </span>
          ))}
          {missing.length > 0 && <AcceptPaths pool={pool} id={id} node={node} paths={missing} />}
        </div>
      )}
      {vg && (
        <p className="min-w-0 break-all">
          {[
            t("san.node.vg", { uuid: vg.uuid }),
            t("san.node.lock", { type: vg.lock_type }),
            vg.host_id !== undefined && t("san.node.hostId", { id: vg.host_id }),
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
      )}
    </div>
  );
}

/** 끊긴 FC 경로를 정상으로 받아들이는 단추. 클러스터 관리자에게만 보인다. */
function AcceptPaths({
  pool,
  id,
  node,
  paths,
}: {
  pool: string;
  id: string;
  node: string;
  paths: components["schemas"]["FcPath"][];
}) {
  const { t } = useTranslation();
  const api = useApi();
  const admin = usePermissions().has("cluster.admin");
  // 확인 창을 연 때의 경로: 그 사이에 더 끊긴 경로는 받아들이지 않는다.
  const [asked, setAsked] = useState<typeof paths>();
  if (!admin) {
    return null;
  }
  return (
    <>
      <Button
        variant="outline"
        size="sm"
        aria-label={t("san.fc.acceptNamed", { node })}
        onClick={() => setAsked(paths)}
      >
        {t("san.fc.accept")}
      </Button>
      {asked && (
        <FormDialog
          title={t("san.fc.acceptTitle", { node })}
          description={t("san.fc.acceptDescription")}
          submitLabel={t("san.fc.accept")}
          onClose={() => setAsked(undefined)}
          onSubmit={async () => {
            const { nodes } = await call(
              api.POST("/san/volume-groups/{pool}/accept-paths", {
                params: { path: { pool } },
                body: {
                  nodes: [id],
                  paths: asked.map(({ port, target }) => ({ port, target })),
                },
              }),
            );
            const error = nodes[0]?.error;
            if (error) {
              throw new Error(error);
            }
            toast.success(t("san.fc.acceptDone", { count: nodes[0]?.paths.length ?? 0 }));
          }}
        >
          <ul className="flex flex-col gap-1 font-mono text-xs break-all">
            {asked.map((p) => (
              <li key={`${p.port} ${p.target}`}>
                {p.port} → {p.target}
              </li>
            ))}
          </ul>
        </FormDialog>
      )}
    </>
  );
}

/** 같은 VG에서 host_id가 겹친 노드 띠(서버 경보 `pool_lock_host_conflict`와 같은 판단) */
export function LockHostClash({ nodes }: { nodes: ReturnType<typeof poolNodes> }) {
  const { t } = useTranslation();
  const clashes = lockHostClashes(nodes);
  if (clashes.length === 0) {
    return null;
  }
  return (
    <div
      role="alert"
      data-lock-clash
      className="flex flex-col gap-1 rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-xs text-warning-fg"
    >
      {clashes.map((c) => (
        <p key={c.hostId} className="flex items-start gap-1.5">
          <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          {t("san.node.clash", { id: c.hostId, nodes: c.nodes.join(", ") })}
        </p>
      ))}
    </div>
  );
}

/** 설정 한 줄(풀 서랍 설정 탭의 줄과 같은 모양) */
function Row({
  id,
  title,
  description,
  value,
  children,
}: {
  id: string;
  title: string;
  description: string;
  value: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="flex flex-col gap-1 py-3 last:pb-0">
      <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
        <div className="flex min-w-0 flex-col gap-0.5">
          <span id={id} className="text-sm font-medium">
            {title}
          </span>
          <p className="text-[13px] text-muted-foreground">{description}</p>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2 text-sm">{value}</div>
      </div>
      {children}
    </div>
  );
}

/** 공유 LVM 풀의 용량 줄(계획 189): 배열에서 키운 LUN만큼 늘리거나 LUN을 더한다. 할 수 없으면 줄이 없다. */
function CapacityRow({ pool }: { pool: StoragePool }) {
  const { t } = useTranslation();
  const nodes = useList("node");
  const admin = usePermissions().has("cluster.admin");
  const [growing, setGrowing] = useState(false);
  if (!admin || !clusterHas(nodes.data, FC_SAN)) {
    return null;
  }
  return (
    <>
      <Row
        id="pool-san-capacity"
        title={t("san.grow.title")}
        description={t("san.grow.description")}
        value={
          <Button
            variant="outline"
            size="sm"
            aria-label={t("san.grow.named", { name: pool.name })}
            onClick={() => setGrowing(true)}
          >
            {t("san.grow.button")}
          </Button>
        }
      />
      {growing && <SanGrowDialog pool={pool} onClose={() => setGrowing(false)} />}
    </>
  );
}

/**
 * iSCSI 공유 LVM 풀의 설정 줄: CHAP(켜짐·사용자·상호 / 꺼짐, 바꾸기·끄기)과 추가 포털(목록, 고치기). 바꾸기는 루트 `cluster.admin`이고
 * 모든 노드가 `iscsi-chap`을 알 때만(옛 서버면 보이기만). 비밀은 보기에 없으므로 바꿀 때 다시 받는다.
 */
export function SanSettings({ pool }: { pool: StoragePool }) {
  const backend = pool.spec.backend;
  if (backend.kind !== "lvm-shared") {
    return null;
  }
  return (
    <>
      <CapacityRow pool={pool} />
      {backend.nvme ? (
        <NvmeSettings pool={pool} nvme={backend.nvme} />
      ) : (
        <IscsiSettings pool={pool} />
      )}
    </>
  );
}

/** NVMe/TCP 풀의 설정 줄(계획 181): 인증 키와 포털 목록 */
function NvmeSettings({
  pool,
  nvme,
}: {
  pool: StoragePool;
  nvme: components["schemas"]["NvmeTarget"];
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const [editing, setEditing] = useState<"key" | "portals" | null>(null);
  const [disabling, setDisabling] = useState(false);
  const edits = perms.has("cluster.admin") && clusterHas(nodes.data, SAN_CONNECT);
  const { auth } = nvme;
  return (
    <>
      <Row
        id="pool-nvme-auth"
        title={t("san.nvme.title")}
        description={t("san.nvme.description")}
        value={
          <>
            <span>
              {t(!auth ? "san.nvme.off" : auth.mutual ? "san.nvme.onMutual" : "san.nvme.on")}
            </span>
            {edits && (
              <Button
                variant="outline"
                size="sm"
                aria-label={t("san.nvme.changeNamed", { name: pool.name })}
                onClick={() => setEditing("key")}
              >
                {t(auth ? "san.nvme.change" : "san.nvme.set")}
              </Button>
            )}
            {edits && auth && (
              <Button
                variant="ghost"
                size="sm"
                aria-label={t("san.nvme.offNamed", { name: pool.name })}
                onClick={() => setDisabling(true)}
              >
                {t("san.nvme.offButton")}
              </Button>
            )}
          </>
        }
      />
      <Row
        id="pool-portals"
        title={t("san.nvme.portals")}
        description={t("san.nvme.portalsDescription")}
        value={
          <>
            <span className="font-mono text-xs break-all">{nvme.portals.join(", ")}</span>
            {edits && (
              <Button
                variant="outline"
                size="sm"
                aria-label={t("san.nvme.portalsEditNamed", { name: pool.name })}
                onClick={() => setEditing("portals")}
              >
                {t("san.settings.portalsEdit")}
              </Button>
            )}
          </>
        }
      />
      {editing === "key" && <NvmeKeyDialog pool={pool} onClose={() => setEditing(null)} />}
      {editing === "portals" && (
        <PortalsDialog
          pool={pool}
          primary=""
          nvme
          current={nvme.portals}
          onClose={() => setEditing(null)}
        />
      )}
      <ConfirmDialog
        open={disabling}
        onOpenChange={setDisabling}
        title={t("san.nvme.offTitle", { name: pool.name })}
        description={t("san.nvme.offDescription")}
        confirmLabel={t("san.nvme.offButton")}
        onConfirm={async () => {
          await call(
            api.PATCH("/storage-pools/{key}", {
              params: { path: { key: pool.id } },
              body: { nvme_auth: null },
            }),
          );
          toast.success(t("san.nvme.offDone", { name: pool.name }));
        }}
      />
    </>
  );
}

/** NVMe 키 두 칸(풀 만들기와 키 바꾸기) */
export function NvmeKeyFields({
  id,
  value,
  mutual,
  onChange,
  errors,
}: {
  id: string;
  value: string;
  mutual: string;
  onChange(patch: { key?: string; mutual?: string }): void;
  errors: { key?: string; mutual?: string };
}) {
  const { t } = useTranslation();
  return (
    <>
      <Field
        id={`${id}-key`}
        label={t("san.nvme.key")}
        error={errors.key}
        help={t("san.nvme.keyHint")}
      >
        {(a11y) => (
          <Input
            id={`${id}-key`}
            {...SECRET}
            value={value}
            onChange={(e) => onChange({ key: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id={`${id}-mutual-key`}
        label={t("san.nvme.mutualKey")}
        error={errors.mutual}
        help={t("san.nvme.mutualKeyHint")}
      >
        {(a11y) => (
          <Input
            id={`${id}-mutual-key`}
            {...SECRET}
            value={mutual}
            onChange={(e) => onChange({ mutual: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
    </>
  );
}

/** NVMe 키 통째 바꾸기(PATCH `nvme_auth`). 키는 보기에 없으므로 늘 빈 칸에서 다시 받는다. */
function NvmeKeyDialog({ pool, onClose }: { pool: StoragePool; onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const [keys, setKeys] = useState({ key: "", mutual: "" });
  const [errors, setErrors] = useState<{ key?: string; mutual?: string }>({});

  async function submit() {
    const found = nvmeKeyErrors(keys.key, keys.mutual);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    await call(
      api.PATCH("/storage-pools/{key}", {
        params: { path: { key: pool.id } },
        body: { nvme_auth: nvmeAuthBody(keys.key, keys.mutual) },
      }),
    );
    toast.success(t("san.nvme.saved", { name: pool.name }));
  }

  return (
    <FormDialog
      title={t("san.nvme.dialogTitle", { name: pool.name })}
      description={t("san.nvme.dialogDescription")}
      submitLabel={t("common.save")}
      onClose={onClose}
      onSubmit={submit}
    >
      <NvmeKeyFields
        id="nvme"
        value={keys.key}
        mutual={keys.mutual}
        errors={errors}
        onChange={(patch) => setKeys((k) => ({ ...k, ...patch }))}
      />
    </FormDialog>
  );
}

function IscsiSettings({ pool }: { pool: StoragePool }) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const [editing, setEditing] = useState<"chap" | "portals" | null>(null);
  const [disabling, setDisabling] = useState(false);
  const backend = pool.spec.backend;
  if (backend.kind !== "lvm-shared" || !backend.iscsi) {
    return null;
  }
  const iscsi = backend.iscsi;
  const chap = iscsi.chap;
  const portals = iscsi.portals ?? [];
  const edits = perms.has("cluster.admin") && clusterHas(nodes.data, ISCSI_CHAP);
  return (
    <>
      <Row
        id="pool-chap"
        title={t("san.chap.title")}
        description={t("san.settings.chapDescription")}
        value={
          <>
            <span>
              {!chap
                ? t("san.settings.chapOff")
                : chap.mutual
                  ? t("san.settings.chapOnMutual", { user: chap.user, mutual: chap.mutual.user })
                  : t("san.settings.chapOn", { user: chap.user })}
            </span>
            {edits && (
              <Button
                variant="outline"
                size="sm"
                aria-label={t("san.settings.chapChangeNamed", { name: pool.name })}
                onClick={() => setEditing("chap")}
              >
                {t(chap ? "san.settings.chapChange" : "san.settings.chapSet")}
              </Button>
            )}
            {edits && chap && (
              <Button
                variant="ghost"
                size="sm"
                aria-label={t("san.settings.chapOffNamed", { name: pool.name })}
                onClick={() => setDisabling(true)}
              >
                {t("san.settings.chapOffButton")}
              </Button>
            )}
          </>
        }
      />
      <Row
        id="pool-portals"
        title={t("san.settings.portalsTitle")}
        description={t("san.settings.portalsDescription", { portal: iscsi.portal })}
        value={
          <>
            <span className="font-mono text-xs break-all">
              {portals.length > 0 ? portals.join(", ") : t("san.portals.none")}
            </span>
            {edits && (
              <Button
                variant="outline"
                size="sm"
                aria-label={t("san.settings.portalsEditNamed", { name: pool.name })}
                onClick={() => setEditing("portals")}
              >
                {t("san.settings.portalsEdit")}
              </Button>
            )}
          </>
        }
      />
      {editing === "chap" && <ChapDialog pool={pool} onClose={() => setEditing(null)} />}
      {editing === "portals" && (
        <PortalsDialog
          pool={pool}
          primary={iscsi.portal}
          current={portals}
          onClose={() => setEditing(null)}
        />
      )}
      <ConfirmDialog
        open={disabling}
        onOpenChange={setDisabling}
        title={t("san.settings.offTitle", { name: pool.name })}
        description={t("san.settings.offDescription")}
        confirmLabel={t("san.settings.chapOffButton")}
        onConfirm={async () => {
          await call(
            api.PATCH("/storage-pools/{key}", {
              params: { path: { key: pool.id } },
              body: { iscsi_chap: null },
            }),
          );
          toast.success(t("san.settings.offDone", { name: pool.name }));
        }}
      />
    </>
  );
}

/**
 * CHAP 통째 바꾸기(PATCH `iscsi_chap`) — 칸 넷: 사용자·비밀, 타깃 사용자(비우면 단방향)·타깃 비밀. 사용자 이름은 지금 값으로 채우고
 * 비밀은 늘 빈 칸에서 다시 받는다(보기에 없다). 닫으면 입력은 사라진다.
 */
function ChapDialog({ pool, onClose }: { pool: StoragePool; onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const current =
    pool.spec.backend.kind === "lvm-shared" ? pool.spec.backend.iscsi?.chap : undefined;
  const [value, setValue] = useState<ChapInput>({
    ...EMPTY_CHAP,
    user: current?.user ?? "",
    mutualUser: current?.mutual?.user ?? "",
  });
  const [errors, setErrors] = useState<Partial<Record<keyof ChapInput, string>>>({});
  const set = (patch: Partial<ChapInput>) => setValue((v) => ({ ...v, ...patch }));

  async function submit() {
    const chap = { ...value, mutual: value.mutualUser !== "" };
    const found = chapErrors(chap);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    await call(
      api.PATCH("/storage-pools/{key}", {
        params: { path: { key: pool.id } },
        body: { iscsi_chap: chapBody(chap) },
      }),
    );
    toast.success(t("san.settings.chapSaved", { name: pool.name }));
  }

  return (
    <FormDialog
      title={t("san.settings.chapTitle", { name: pool.name })}
      description={t("san.settings.chapDialogDescription")}
      submitLabel={t("common.save")}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="chap-user" label={t("san.chap.user")} error={errors.user}>
        {(a11y) => (
          <Input
            id="chap-user"
            autoComplete="off"
            value={value.user}
            onChange={(e) => set({ user: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="chap-secret"
        label={t("san.chap.secret")}
        error={errors.secret}
        help={t("san.chap.secretHint")}
      >
        {(a11y) => (
          <Input
            id="chap-secret"
            {...SECRET}
            value={value.secret}
            onChange={(e) => set({ secret: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="chap-mutual-user"
        label={t("san.chap.mutualUserOptional")}
        error={errors.mutualUser}
        help={t("san.chap.mutualUserHint")}
      >
        {(a11y) => (
          <Input
            id="chap-mutual-user"
            autoComplete="off"
            value={value.mutualUser}
            onChange={(e) => set({ mutualUser: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      {value.mutualUser !== "" && (
        <Field
          id="chap-mutual-secret"
          label={t("san.chap.mutualSecret")}
          error={errors.mutualSecret}
          help={t("san.chap.mutualSecretHint")}
        >
          {(a11y) => (
            <Input
              id="chap-mutual-secret"
              {...SECRET}
              value={value.mutualSecret}
              onChange={(e) => set({ mutualSecret: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
    </FormDialog>
  );
}

/** 추가 포털 목록 통째 바꾸기(PATCH `iscsi_portals`, NVMe면 `nvme_portals`) */
function PortalsDialog({
  pool,
  primary,
  nvme = false,
  current,
  onClose,
}: {
  pool: StoragePool;
  primary: string;
  nvme?: boolean;
  current: string[];
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const [portals, setPortals] = useState(current);
  const dirty = portals.join("\n") !== current.join("\n");

  async function submit() {
    await call(
      api.PATCH("/storage-pools/{key}", {
        params: { path: { key: pool.id } },
        body: nvme ? { nvme_portals: portals } : { iscsi_portals: portals },
      }),
    );
    toast.success(t("san.settings.portalsSaved", { name: pool.name }));
  }

  return (
    <FormDialog
      title={t(nvme ? "san.nvme.portalsDialogTitle" : "san.settings.portalsDialogTitle", {
        name: pool.name,
      })}
      description={
        nvme
          ? t("san.nvme.portalsDescription")
          : t("san.settings.portalsDescription", { portal: primary })
      }
      submitLabel={t("common.save")}
      submitDisabled={!dirty || (nvme && portals.length === 0)}
      dirty={dirty}
      onClose={onClose}
      onSubmit={submit}
    >
      <PortalList
        id="portals-edit"
        portals={portals}
        primary={primary}
        nvme={nvme}
        onChange={setPortals}
      />
    </FormDialog>
  );
}

/**
 * 공유 LVM raw 볼륨을 같은 풀에 qcow2로 통째 복사(계획 91 §11 — `volume create --from-volume … --format qcow2`와 같은 요청). 그다음
 * 디스크 바꿔 끼우기·옛 볼륨 지우기는 사람이 한다(설명에 적음).
 */
export function CopyToQcow2Dialog({
  volume,
  returnFocus,
  onClose,
}: {
  volume: Volume;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const volumes = useList("volume");
  const [name, setName] = useState(`${volume.name}-q`);
  const [error, setError] = useState<string>();

  async function submit() {
    const found = volumeNameError(name, volumes.data?.map((v) => v.name) ?? []);
    setError(found);
    if (found) {
      return false;
    }
    const task = await call(
      api.POST("/volumes", {
        body: {
          name,
          spec: { pool: volume.spec.pool, size_bytes: volume.spec.size_bytes, format: "qcow2" },
          source: { volume: volume.name },
        },
      }),
    );
    trackTask(task, t("tasks.op.volume-create", { target: name }));
  }

  return (
    <FormDialog
      title={t("san.volumes.copyTitle", { name: volume.name })}
      description={t("san.volumes.copyDescription", { name: volume.name })}
      submitLabel={t("san.volumes.copy")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="volume-copy-name" label={t("san.volumes.copyName")} error={error}>
        {(a11y) => (
          <Input
            id="volume-copy-name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </FormDialog>
  );
}
