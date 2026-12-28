// 라우터 서랍의 BGP 구획(계획 184): 이웃과 세션, 광고 중인 접두사, 설정 폼. 바꾸기는 루트 `cluster.admin`만 한다(서버도 같다).
import { Plus, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { Field } from "@/components/Field";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatTime } from "@/lib/format";
import {
  type BgpForm,
  bgpErrors,
  bgpForm,
  emptyNeighbor,
  MAX_NEIGHBORS,
  type NeighborForm,
  peerExample,
  toBgp,
} from "@/routing/bgp/form";
import type { Router, RouterPatch } from "@/routing/routing";

interface Props {
  router: Router;
  busy: boolean;
  patch(body: RouterPatch): Promise<boolean>;
}

export function BgpSection({ router, busy, patch }: Props) {
  const { t } = useTranslation();
  const writes = usePermissions().has("cluster.admin");
  const bgp = router.spec.bgp;
  const [form, setForm] = useState<BgpForm | null>(null);
  const [disabling, setDisabling] = useState(false);
  return (
    <section aria-labelledby="router-bgp" className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <h2 id="router-bgp" className="font-medium">
          {t("routerBgp.title")}
        </h2>
        {writes && !form && (
          <div className="flex gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => setForm(bgpForm(bgp))}
            >
              {t(bgp ? "routerBgp.edit" : "routerBgp.enable")}
            </Button>
            {bgp && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => setDisabling(true)}
              >
                {t("routerBgp.disable")}
              </Button>
            )}
          </div>
        )}
      </div>
      {form ? (
        <BgpEditor
          router={router}
          form={form}
          setForm={setForm}
          busy={busy}
          onSave={async (ready) => {
            if (await patch({ bgp: toBgp(ready) })) {
              setForm(null);
            }
          }}
        />
      ) : bgp ? (
        <BgpState router={router} bgp={bgp} />
      ) : (
        <p className="text-sm text-muted-foreground">{t("routerBgp.off")}</p>
      )}
      <ConfirmDialog
        open={disabling}
        onOpenChange={setDisabling}
        title={t("routerBgp.disableTitle", { name: router.name })}
        description={t("routerBgp.disableDescription")}
        confirmLabel={t("routerBgp.disable")}
        onConfirm={async () => void (await patch({ bgp: null }))}
      />
    </section>
  );
}

function BgpState({ router, bgp }: { router: Router; bgp: NonNullable<Router["spec"]["bgp"]> }) {
  const { t, i18n } = useTranslation();
  // 다른 폴더의 주소가 들 수 있어 서버가 루트 `cluster.read`에만 준다.
  const seesNodes = usePermissions().has("cluster.read");
  const state = router.bgp_state;
  const examples = bgp.neighbors
    .map((n) => peerExample(bgp, n, router.spec.external?.ips ?? []))
    .filter(Boolean)
    .join("\n\n");
  return (
    <>
      {state?.error && (
        <p role="alert" className="text-sm text-destructive">
          {t("routerBgp.error", { error: state.error })}
        </p>
      )}
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
        <dt className="text-muted-foreground">{t("routerBgp.asn")}</dt>
        <dd>{bgp.asn}</dd>
        <dt className="text-muted-foreground">{t("routerBgp.gateway")}</dt>
        <dd>{state ? state.node || t("router.nodeHidden") : t("routerBgp.waiting")}</dd>
        {seesNodes && (
          <>
            <dt className="text-muted-foreground">{t("routerBgp.advertised")}</dt>
            <dd className="font-mono text-xs leading-5">
              {(router.advertised ?? []).join(", ") || t("routerBgp.advertisedNone")}
            </dd>
          </>
        )}
        <dt className="text-muted-foreground">{t("routerBgp.accept")}</dt>
        <dd className="font-mono text-xs leading-5">
          {(bgp.accept ?? []).join(", ") || t("routerBgp.acceptNone")}
        </dd>
      </dl>
      <Table aria-label={t("routerBgp.neighbors")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("routerBgp.neighbors")}</TableHead>
            <TableHead>{t("routerBgp.asn")}</TableHead>
            <TableHead>{t("routerBgp.state")}</TableHead>
            <TableHead>{t("routerBgp.since")}</TableHead>
            <TableHead>{t("routerBgp.received")}</TableHead>
            <TableHead>{t("routerBgp.sent")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {bgp.neighbors.map((n) => {
            const s = state?.sessions.find((x) => x.neighbor === n.address);
            return (
              <TableRow key={n.address}>
                <TableCell className="font-mono text-xs">{n.address}</TableCell>
                <TableCell>{n.asn}</TableCell>
                <TableCell>
                  {s ? (
                    <StatusChip tone={s.established ? "success" : "danger"}>
                      {t(s.established ? "routerBgp.established" : "routerBgp.down")}
                    </StatusChip>
                  ) : (
                    <StatusChip tone="neutral">{t("routerBgp.waiting")}</StatusChip>
                  )}
                </TableCell>
                <TableCell className="text-xs">
                  {s ? formatTime(new Date(s.since * 1000), i18n.language) : "—"}
                </TableCell>
                <TableCell>{s ? s.received : "—"}</TableCell>
                <TableCell>{s ? s.sent : "—"}</TableCell>
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
      {examples && (
        <details className="text-sm">
          <summary className="cursor-pointer">{t("routerBgp.example")}</summary>
          <div className="mt-2 flex items-start gap-2">
            <pre className="flex-1 overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs">
              {examples}
            </pre>
            <CopyButton text={examples} label={t("routerBgp.copyExample")} />
          </div>
        </details>
      )}
    </>
  );
}

function BgpEditor({
  router,
  form,
  setForm,
  busy,
  onSave,
}: {
  router: Router;
  form: BgpForm;
  setForm(form: BgpForm | null): void;
  busy: boolean;
  onSave(form: BgpForm): Promise<void>;
}) {
  const { t } = useTranslation();
  const [checked, setChecked] = useState(false);
  const errors = checked ? bgpErrors(form) : {};
  const set = (change: Partial<BgpForm>) => setForm({ ...form, ...change });
  const setNeighbor = (i: number, change: Partial<NeighborForm>) =>
    set({ neighbors: form.neighbors.map((n, j) => (j === i ? { ...n, ...change } : n)) });
  const snatOff = router.spec.external?.snat === false;
  const networks = useList("network").data ?? [];
  const inside = networks.filter((n) => router.spec.interfaces?.some((i) => i.network === n.name));
  const subnets = inside.flatMap((n) =>
    (n.spec.subnets ?? []).map((s) => [s.cidr, n.name] as const),
  );
  // 네트워크에서 없어진 서브넷은 보내지 않는다(서버가 거절한다).
  const current = form.subnets.filter((c) => subnets.some(([cidr]) => cidr === c));

  const check = (id: string, label: string, on: boolean, change: (on: boolean) => void) => (
    <div key={id} className="flex items-center gap-2">
      <Checkbox id={id} checked={on} disabled={busy} onCheckedChange={(v) => change(v === true)} />
      <Label htmlFor={id} className="font-normal">
        {label}
      </Label>
    </div>
  );

  return (
    <div className="flex flex-col gap-4 rounded-md border p-3">
      <Field
        id="router-bgp-asn"
        label={t("routerBgp.asn")}
        help={t("routerBgp.asnHint")}
        error={errors.asn}
      >
        {(a11y) => (
          <Input
            id="router-bgp-asn"
            inputMode="numeric"
            placeholder="65010"
            className="max-w-48"
            disabled={busy}
            value={form.asn}
            onChange={(e) => set({ asn: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      {form.neighbors.map((n, i) => (
        <fieldset key={i} className="flex flex-col gap-3 rounded-md border p-3">
          <legend className="px-1 text-sm">{t("routerBgp.neighborN", { n: i + 1 })}</legend>
          <div className="grid gap-3 sm:grid-cols-2">
            <Field
              id={`router-bgp-${i}-address`}
              label={t("routerBgp.neighbor")}
              help={t("routerBgp.neighborHint")}
              error={errors[`${i}.address`]}
            >
              {(a11y) => (
                <Input
                  id={`router-bgp-${i}-address`}
                  placeholder="203.0.113.1"
                  disabled={busy}
                  value={n.address}
                  onChange={(e) => setNeighbor(i, { address: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field id={`router-bgp-${i}-asn`} label={t("routerBgp.asn")} error={errors[`${i}.asn`]}>
              {(a11y) => (
                <Input
                  id={`router-bgp-${i}-asn`}
                  inputMode="numeric"
                  placeholder="65000"
                  disabled={busy}
                  value={n.asn}
                  onChange={(e) => setNeighbor(i, { asn: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id={`router-bgp-${i}-password`}
              label={t("routerBgp.password")}
              error={errors[`${i}.password`]}
            >
              {(a11y) => (
                <Input
                  id={`router-bgp-${i}-password`}
                  type="password"
                  autoComplete="new-password"
                  disabled={busy}
                  value={n.password}
                  onChange={(e) => setNeighbor(i, { password: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </div>
          <div className="flex items-center justify-between gap-2">
            {check(`router-bgp-${i}-bfd`, t("routerBgp.bfd"), n.bfd, (bfd) =>
              setNeighbor(i, { bfd }),
            )}
            {form.neighbors.length > 1 && (
              <Button
                variant="ghost"
                size="icon-sm"
                disabled={busy}
                aria-label={t("routerBgp.removeNeighbor", { n: i + 1 })}
                onClick={() => set({ neighbors: form.neighbors.filter((_, j) => j !== i) })}
              >
                <X />
              </Button>
            )}
          </div>
        </fieldset>
      ))}
      {form.neighbors.length < MAX_NEIGHBORS && (
        <Button
          variant="outline"
          size="sm"
          className="self-start"
          disabled={busy}
          onClick={() => set({ neighbors: [...form.neighbors, emptyNeighbor()] })}
        >
          <Plus />
          {t("routerBgp.addNeighbor")}
        </Button>
      )}
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-2 text-sm font-medium">{t("routerBgp.advertise")}</legend>
        {check("router-bgp-fips", t("routerBgp.floatingIps"), form.floatingIps, (floatingIps) =>
          set({ floatingIps }),
        )}
        {check("router-bgp-lbs", t("routerBgp.loadBalancers"), form.loadBalancers, (on) =>
          set({ loadBalancers: on }),
        )}
        {snatOff
          ? subnets.map(([cidr, name]) =>
              check(`router-bgp-net-${cidr}`, `${cidr} (${name})`, current.includes(cidr), (on) =>
                set({ subnets: on ? [...current, cidr] : current.filter((x) => x !== cidr) }),
              ),
            )
          : subnets.length > 0 && (
              <p className="text-xs text-muted-foreground">{t("routerBgp.subnetsNeedNoSnat")}</p>
            )}
      </fieldset>
      <Field
        id="router-bgp-accept"
        label={t("routerBgp.accept")}
        help={t("routerBgp.acceptHint")}
        error={errors.accept}
      >
        {(a11y) => (
          <Input
            id="router-bgp-accept"
            placeholder="0.0.0.0/0"
            disabled={busy}
            value={form.accept}
            onChange={(e) => set({ accept: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <p className="text-xs text-muted-foreground">{t("routerBgp.fipHint")}</p>
      <div className="flex gap-2">
        <Button
          disabled={busy}
          onClick={() => {
            setChecked(true);
            if (Object.keys(bgpErrors(form)).length === 0) {
              void onSave({ ...form, subnets: snatOff ? current : [] });
            }
          }}
        >
          {t("common.save")}
        </Button>
        <Button variant="outline" disabled={busy} onClick={() => setForm(null)}>
          {t("common.cancel")}
        </Button>
      </div>
    </div>
  );
}
