// 컨테이너 만들기(계획 175): 이미지의 루트 묶음을 풀어 루트 볼륨을 만든다(`POST /containers`). VM의 부품(펌웨어·디스크·CD·TPM…)이
// 없어 구성도 대신 짧은 폼이다. 고르지 않은 것(HA·배치·보안 그룹)은 만든 뒤 고치기에서 정한다.
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { FolderSelect, useNewFolder } from "@/folders/FolderSelect";
import { errorMessage } from "@/i18n/errors";
import { validName } from "@/lib/validName";
import { choosablePools } from "@/storage/pools";
import { trackTask } from "@/tasks/tasks";
import { clusterHas } from "@/storage/san";
import { CONTAINER_VM, KindSwitch } from "@/vmBuilder/KindSwitch";
import { LeaveGuard } from "@/vmBuilder/LeaveGuard";
import { keyLines, validateKeys } from "@/vms/cloudInit";
import { containerReason } from "@/vms/container";

type Isolation = components["schemas"]["ContainerIsolation"];
type Request = components["schemas"]["ContainerCreateRequest"];

const GIB = 1024 ** 3;
const count = (text: string) => (/^\d+$/.test(text) ? Number(text) : 0);

export function ContainerCreate() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const perms = usePermissions();
  const readable = perms.has("system.read");
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const networks = useList("network");
  const folder = useNewFolder("vm", "vm.create");
  const catalog = useQuery({
    queryKey: ["image-catalog", null],
    queryFn: () => call(api.GET("/image-catalog", { params: { query: {} } })),
    enabled: readable,
  });
  const [v, setV] = useState({
    name: "",
    image: "",
    pool: "",
    size: "8",
    cores: "1",
    memory: "1024",
    network: null as string | null,
    password: "",
    keys: "",
    /** 고르지 않았으면 null(기본값을 따른다) */
    isolation: null as Isolation | null,
    nesting: false,
    start: true,
  });
  const [dirty, setDirty] = useState(false);
  const set = (patch: Partial<typeof v>) => {
    setDirty(true);
    setV((old) => ({ ...old, ...patch }));
  };
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  const hosts = (nodes.data ?? []).filter((n) => !n.spec.witness);
  const archs = new Set(hosts.map((n) => n.status.arch));
  const images = (catalog.data?.items ?? []).filter(
    (i) => i.kind === "rootfs" && (hosts.length === 0 || archs.has(i.arch)),
  );
  const image = images.find((i) => `${i.id}/${i.arch}` === v.image) ?? images[0];
  // 루트는 노드의 커널이 마운트한다. RBD 볼륨은 QEMU만 연다.
  const usable = choosablePools(pools.data ?? [], perms.reads("node") ? (nodes.data ?? []) : null);
  const roots = usable.filter((p) => p.spec.backend.kind !== "rbd" && !p.spec.backups);
  const pool = roots.find((p) => p.name === v.pool) ?? roots[0];
  const nets = networks.data ?? [];
  const network = v.network ?? nets[0]?.name ?? "";
  const minimum = Math.ceil((image?.min_size_bytes ?? 0) / GIB) || 1;
  // 켤 수 있는 노드가 있으면 강한 격리가 기본이다. 노드를 읽지 못하면 모르므로 안전한 쪽을 고르고 서버가 알린다.
  const hasStrong = !nodes.data || clusterHas(nodes.data, CONTAINER_VM);
  const strongReady =
    hasStrong && (!nodes.data || hosts.some((n) => n.status.containers?.isolation?.ready === true));
  const mayShare = perms.anywhere("vm.container");
  const isolation = v.isolation ?? (strongReady || !mayShare ? "vm" : "shared");
  // 고른 격리로 켤 수 있는 노드가 하나도 없으면 노드마다의 까닭
  const readiness = (n: (typeof hosts)[number]) =>
    isolation === "vm" ? n.status.containers?.isolation : n.status.containers;
  const blocked = hosts.every((n) => readiness(n)?.ready !== true)
    ? hosts.map((n) => {
        const reason = readiness(n)?.reason;
        return `${n.name}: ${reason ? containerReason(t, reason) : t("vmBuilder.container.old")}`;
      })
    : [];

  const c = (key: string, values?: Record<string, unknown>) =>
    t(`vmBuilder.container.${key}`, values);
  const keyError = validateKeys(v.keys);
  const errors: Partial<Record<"name" | "size" | "cores" | "memory" | "keys", string>> = {
    name: validName(v.name) ? undefined : "vmForm.errors.name",
    size: count(v.size) >= minimum ? undefined : "vmBuilder.container.tooSmall",
    cores: count(v.cores) > 0 ? undefined : "vmForm.errors.cores",
    memory: count(v.memory) >= 64 ? undefined : "vmForm.errors.memory",
    keys: keyError?.key,
  };
  const shown: typeof errors = tried ? errors : { keys: errors.keys };

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setTried(true);
    if (Object.values(errors).some(Boolean) || !image || !pool) {
      return;
    }
    const keys = keyLines(v.keys);
    const body = {
      name: v.name,
      image: image.id,
      pool: pool.name,
      size_bytes: count(v.size) * GIB,
      cloud_init: {
        ...(v.password !== "" && { password: v.password }),
        ...(keys.length > 0 && { ssh_keys: keys }),
      },
      spec: {
        container: isolation === "vm" ? { isolation } : v.nesting ? { nesting: true } : {},
        cpu: { sockets: 1, cores: count(v.cores) },
        memory_mib: count(v.memory),
        firmware: "uefi",
        machine: image.arch === "aarch64" ? "virt" : "q35",
        ...(folder.value !== "" && { folder: folder.value }),
        disks: [],
        nics: network === "" ? [] : [{ network, model: "virtio" }],
        power: v.start ? "running" : "stopped",
        restart: "never",
      },
    } as Request;
    setBusy(true);
    setFailure(null);
    try {
      const task = await call(api.POST("/containers", { body }));
      trackTask(task, t("tasks.op.container-create", { target: v.name }));
      void navigate("/vms");
    } catch (err) {
      setFailure(errorMessage(t, err));
      setBusy(false);
    }
  }

  const number = (id: "size" | "cores" | "memory", label: string, min: number, help?: string) => (
    <Field
      id={`ct-${id}`}
      label={label}
      error={shown[id]}
      errorValues={{ min: String(minimum) }}
      help={help}
    >
      {(a11y) => (
        <Input
          id={`ct-${id}`}
          {...a11y}
          type="number"
          min={min}
          value={v[id]}
          onChange={(e) => set({ [id]: e.target.value })}
        />
      )}
    </Field>
  );
  const select = (
    id: string,
    label: string,
    value: string,
    options: { value: string; label: string }[],
    onChange: (value: string) => void,
    empty?: string,
  ) => (
    <Field id={id} label={label} help={options.length === 0 ? empty : undefined}>
      {(a11y) => (
        <NativeSelect
          {...a11y}
          id={id}
          className="w-full"
          value={value}
          onChange={(e) => onChange(e.target.value)}
        >
          {options.map((o) => (
            <NativeSelectOption key={o.value} value={o.value}>
              {o.label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
  return (
    <form onSubmit={submit} className="flex w-full max-w-3xl flex-col gap-4" noValidate>
      <div className="flex min-h-(--control-h) flex-wrap items-center gap-3">
        <h1 className="text-xl font-semibold">{c("title")}</h1>
        <KindSwitch kind="container" />
        <LeaveGuard when={dirty && !busy} />
        <div className="ml-auto flex items-center gap-2">
          <Button variant="ghost" size="sm" asChild>
            <Link to="/vms">{t("common.cancel")}</Link>
          </Button>
          <Button type="submit" size="sm" disabled={busy || !image || !pool}>
            {t("common.create")}
          </Button>
        </div>
      </div>
      <section
        aria-labelledby="ct-about"
        className="flex flex-col gap-3 rounded-lg border bg-surface-1 p-4 text-sm break-keep"
      >
        <div className="flex flex-col gap-1">
          <h2 id="ct-about" className="font-medium">
            {c("about.title")}
          </h2>
          <p>{c("about.what")}</p>
          <p className="text-muted-foreground">{c("about.manage")}</p>
        </div>
        <table className="w-full text-left">
          <caption className="mb-1 text-left font-medium">{c("versus.title")}</caption>
          <thead>
            <tr className="border-b text-muted-foreground">
              <td />
              <th scope="col" className="py-1 pr-4 font-medium">
                {c("vm")}
              </th>
              <th scope="col" className="py-1 font-medium">
                {c("versus.container")}
              </th>
            </tr>
          </thead>
          <tbody>
            {(["memory", "devices", "kernel", "start", "image", "isolation", "move"] as const).map(
              (k) => (
                <tr key={k} className="border-b align-top last:border-0">
                  <th scope="row" className="py-1 pr-4 font-normal whitespace-nowrap">
                    {c(`versus.${k}.name`)}
                  </th>
                  <td className="py-1 pr-4 text-muted-foreground">{c(`versus.${k}.vm`)}</td>
                  <td className="py-1">{c(`versus.${k}.container`)}</td>
                </tr>
              ),
            )}
          </tbody>
        </table>
        <dl className="grid gap-x-6 gap-y-3 sm:grid-cols-3">
          {(["use", "vm", "app"] as const).map((k) => (
            <div key={k} className="flex flex-col gap-1">
              <dt className="font-medium">{c(`about.${k}Title`)}</dt>
              <dd className="text-muted-foreground">{c(`about.${k}`)}</dd>
            </div>
          ))}
        </dl>
      </section>
      <fieldset className="flex flex-col gap-1">
        <legend className="mb-1 text-sm font-medium">{c("isolation")}</legend>
        {(["vm", "shared"] as const).map((k) => {
          const why = k === "vm" ? !hasStrong && "upgradingStrong" : !mayShare && "sharedPrivilege";
          return (
            <label
              key={k}
              className="flex items-baseline gap-2 text-sm has-[:disabled]:opacity-60"
              title={why ? c(why) : undefined}
            >
              <input
                type="radio"
                name="ct-isolation"
                checked={isolation === k}
                disabled={why !== false || busy}
                onChange={() => set({ isolation: k })}
              />
              <span>
                {t(k === "vm" ? "vms.isolationStrong" : "vms.isolationShared")}
                <span
                  className={
                    k === "shared" && isolation === k
                      ? "ml-2 text-warning-fg"
                      : "ml-2 text-muted-foreground"
                  }
                >
                  {c(k === "vm" ? "strong" : "shared")}
                </span>
              </span>
            </label>
          );
        })}
      </fieldset>
      {blocked.length > 0 && (
        <div role="alert" className="text-sm text-danger-fg">
          <p>{c("noNode")}</p>
          <ul className="list-disc pl-5">
            {blocked.map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        </div>
      )}
      {failure && (
        <p role="alert" className="text-sm text-destructive">
          {failure}
        </p>
      )}
      <Card>
        <CardContent>
          <fieldset disabled={busy} className="grid min-w-0 grid-cols-1 gap-4 sm:grid-cols-2">
            <Field id="ct-name" label={t("common.name")} error={shown.name} help={c("nameHelp")}>
              {(a11y) => (
                <Input
                  id="ct-name"
                  {...a11y}
                  autoComplete="off"
                  value={v.name}
                  onChange={(e) => set({ name: e.target.value })}
                />
              )}
            </Field>
            <FolderSelect id="ct-folder" state={folder} />
            {select(
              "ct-image",
              c("image"),
              image ? `${image.id}/${image.arch}` : "",
              images.map((i) => ({
                value: `${i.id}/${i.arch}`,
                label: archs.size > 1 ? `${i.title} (${i.arch})` : i.title,
              })),
              (value) => set({ image: value }),
              readable ? c("noImages") : t("images.needsRead"),
            )}
            {select(
              "ct-pool",
              c("pool"),
              pool?.name ?? "",
              roots.map((p) => ({ value: p.name, label: p.name })),
              (value) => set({ pool: value }),
              c("noPools"),
            )}
            {number("size", c("size"), minimum)}
            {select(
              "ct-network",
              t("vms.network"),
              network,
              [
                ...nets.map((n) => ({ value: n.name, label: n.name })),
                { value: "", label: c("noNetwork") },
              ],
              (value) => set({ network: value }),
            )}
            {number("cores", t("vmForm.cores"), 1)}
            {number("memory", t("vmForm.memory"), 64)}
            <Field id="ct-password" label={c("password")}>
              {(a11y) => (
                <Input
                  id="ct-password"
                  {...a11y}
                  type="password"
                  autoComplete="new-password"
                  value={v.password}
                  onChange={(e) => set({ password: e.target.value })}
                />
              )}
            </Field>
            <Field
              id="ct-keys"
              label={c("keys")}
              error={shown.keys}
              errorValues={keyError?.values}
              help={t("vmForm.ciKeysHint")}
            >
              {(a11y) => (
                <textarea
                  id="ct-keys"
                  {...a11y}
                  className="min-h-20 w-full rounded-md border bg-transparent px-3 py-2 font-mono text-xs"
                  value={v.keys}
                  onChange={(e) => set({ keys: e.target.value })}
                />
              )}
            </Field>
            {v.password === "" && v.keys.trim() === "" && (
              <p className="text-sm text-warning-fg sm:col-span-2">{c("noLogin")}</p>
            )}
            {(isolation === "vm" ? (["start"] as const) : (["start", "nesting"] as const)).map(
              (id) => (
                <div key={id} className="flex flex-col gap-1 sm:col-span-2">
                  <div className="flex items-center gap-2">
                    <Checkbox
                      id={`ct-${id}`}
                      aria-describedby={id === "nesting" ? "ct-nesting-hint" : undefined}
                      checked={v[id]}
                      onCheckedChange={(on) => set({ [id]: on === true })}
                    />
                    <Label htmlFor={`ct-${id}`}>{c(id)}</Label>
                  </div>
                  {id === "nesting" && (
                    <p id="ct-nesting-hint" className="text-xs text-muted-foreground">
                      {c("nestingHint")}
                    </p>
                  )}
                </div>
              ),
            )}
          </fieldset>
        </CardContent>
      </Card>
    </form>
  );
}
