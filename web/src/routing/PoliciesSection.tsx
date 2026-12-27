// 라우터 서랍의 정책 표와 더하기 폼(계획 139-3). 바꾸기는 정적 경로처럼 `PATCH`의 `policies`(목록 통째로)다.
import { Plus, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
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
import {
  byPriority,
  emptyPolicy,
  MAX_POLICIES,
  type PolicyField,
  type PolicyForm,
  policyError,
  type RouterPolicy,
  toPolicy,
} from "@/routing/policies";
import type { Router, RouterPatch } from "@/routing/routing";
import { Rehearse } from "@/rehearsal/lazy";

export function PoliciesSection({
  router,
  writes,
  busy,
  patch,
}: {
  router: Router;
  writes: boolean;
  busy: boolean;
  patch(body: RouterPatch): Promise<boolean>;
}) {
  const { t } = useTranslation();
  const policies = router.spec.policies ?? [];
  const interfaces = router.spec.interfaces ?? [];
  const [form, setForm] = useState<PolicyForm | null>(null);
  const [error, setError] = useState<{ field: PolicyField; key: string } | null>(null);
  const set = (change: Partial<PolicyForm>) => form && setForm({ ...form, ...change });
  const fieldError = (field: PolicyField) => (error?.field === field ? error.key : undefined);

  async function add() {
    if (!form) {
      return;
    }
    const found = policyError(
      form,
      policies.map((p) => p.priority),
    );
    setError(found);
    if (found) {
      return;
    }
    if (await patch({ policies: [...policies, toPolicy(form)] })) {
      setForm(null);
    }
  }

  const condition = (p: RouterPolicy) => {
    const parts = [
      p.from_network && t("router.policy.fromNetwork", { network: p.from_network }),
      p.source && t("router.policy.fromSource", { cidr: p.source }),
      p.destination && t("router.policy.toDestination", { cidr: p.destination }),
      p.protocol && (p.ports ? `${p.protocol} ${p.ports}` : p.protocol),
    ];
    return parts.filter(Boolean).join(", ");
  };
  const action = (p: RouterPolicy) =>
    p.action.type === "reroute"
      ? t("router.policy.rerouteTo", { nexthop: p.action.nexthop })
      : t(`router.policy.actions.${p.action.type}`);

  return (
    <section aria-labelledby="router-policies" className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <h2 id="router-policies" className="font-medium">
          {t("router.policy.title")}
        </h2>
        {writes && !form && policies.length < MAX_POLICIES && (
          <Button
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => {
              setError(null);
              setForm(emptyPolicy());
            }}
          >
            <Plus />
            {t("router.policy.add")}
          </Button>
        )}
      </div>
      <Table aria-labelledby="router-policies">
        <TableHeader>
          <TableRow>
            <TableHead>{t("router.policy.priority")}</TableHead>
            <TableHead>{t("router.policy.condition")}</TableHead>
            <TableHead>{t("router.policy.action")}</TableHead>
            <TableHead>{t("router.policy.description")}</TableHead>
            {writes && (
              <TableHead>
                <span className="sr-only">{t("vms.actions")}</span>
              </TableHead>
            )}
          </TableRow>
        </TableHeader>
        <TableBody>
          {policies.length === 0 && (
            <TableRow>
              <TableCell colSpan={writes ? 5 : 4} className="text-muted-foreground">
                {t("router.policy.empty")}
              </TableCell>
            </TableRow>
          )}
          {byPriority(policies).map((p) => (
            <TableRow key={p.priority}>
              <TableCell>{p.priority}</TableCell>
              <TableCell className="font-mono text-xs">{condition(p)}</TableCell>
              <TableCell className="font-mono text-xs">{action(p)}</TableCell>
              <TableCell className="text-xs">{p.description ?? "—"}</TableCell>
              {writes && (
                <TableCell className="text-right">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={busy}
                    aria-label={t("router.policy.remove", { priority: p.priority })}
                    onClick={() =>
                      void patch({ policies: policies.filter((x) => x.priority !== p.priority) })
                    }
                  >
                    <X />
                  </Button>
                </TableCell>
              )}
            </TableRow>
          ))}
        </TableBody>
      </Table>
      {form && (
        <div className="flex flex-col gap-3 rounded-md border p-3">
          {error?.field === "condition" && (
            <p role="alert" className="text-sm text-destructive">
              {t(error.key)}
            </p>
          )}
          <div className="grid gap-3 sm:grid-cols-2">
            <Field
              id="router-policy-priority"
              label={t("router.policy.priority")}
              error={fieldError("priority")}
              help={t("router.policy.priorityHint")}
            >
              {(a11y) => (
                <Input
                  id="router-policy-priority"
                  inputMode="numeric"
                  placeholder="100"
                  disabled={busy}
                  value={form.priority}
                  onChange={(e) => set({ priority: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field id="router-policy-from" label={t("router.policy.from")}>
              {(a11y) => (
                <NativeSelect
                  id="router-policy-from"
                  value={form.fromNetwork}
                  disabled={busy}
                  onChange={(e) => set({ fromNetwork: e.target.value })}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("router.policy.anyNetwork")}</NativeSelectOption>
                  {interfaces.map((i) => (
                    <NativeSelectOption key={i.network} value={i.network}>
                      {i.network}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
            <Field
              id="router-policy-source"
              label={t("router.policy.source")}
              error={fieldError("source")}
            >
              {(a11y) => (
                <Input
                  id="router-policy-source"
                  placeholder="10.10.0.0/24"
                  disabled={busy}
                  value={form.source}
                  onChange={(e) => set({ source: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="router-policy-destination"
              label={t("router.policy.destination")}
              error={fieldError("destination")}
            >
              {(a11y) => (
                <Input
                  id="router-policy-destination"
                  placeholder="0.0.0.0/0"
                  disabled={busy}
                  value={form.destination}
                  onChange={(e) => set({ destination: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field id="router-policy-protocol" label={t("router.policy.protocol")}>
              {(a11y) => (
                <NativeSelect
                  id="router-policy-protocol"
                  value={form.protocol}
                  disabled={busy}
                  onChange={(e) => set({ protocol: e.target.value as PolicyForm["protocol"] })}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("router.policy.anyProtocol")}</NativeSelectOption>
                  <NativeSelectOption value="tcp">TCP</NativeSelectOption>
                  <NativeSelectOption value="udp">UDP</NativeSelectOption>
                  <NativeSelectOption value="icmp">ICMP</NativeSelectOption>
                </NativeSelect>
              )}
            </Field>
            <Field
              id="router-policy-ports"
              label={t("router.policy.ports")}
              error={fieldError("ports")}
            >
              {(a11y) => (
                <Input
                  id="router-policy-ports"
                  placeholder="80-443"
                  disabled={busy || (form.protocol !== "tcp" && form.protocol !== "udp")}
                  value={form.ports}
                  onChange={(e) => set({ ports: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field id="router-policy-action" label={t("router.policy.action")}>
              {(a11y) => (
                <NativeSelect
                  id="router-policy-action"
                  value={form.action}
                  disabled={busy}
                  onChange={(e) => set({ action: e.target.value as PolicyForm["action"] })}
                  {...a11y}
                >
                  {(["reroute", "drop", "allow"] as const).map((a) => (
                    <NativeSelectOption key={a} value={a}>
                      {t(`router.policy.actions.${a}`)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
            {form.action === "reroute" && (
              <Field
                id="router-policy-nexthop"
                label={t("router.policy.nexthop")}
                error={fieldError("nexthop")}
                help={t("router.policy.nexthopHint")}
              >
                {(a11y) => (
                  <Input
                    id="router-policy-nexthop"
                    placeholder="10.30.0.5"
                    disabled={busy}
                    value={form.nexthop}
                    onChange={(e) => set({ nexthop: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            )}
            <Field id="router-policy-description" label={t("router.policy.description")}>
              {(a11y) => (
                <Input
                  id="router-policy-description"
                  maxLength={200}
                  disabled={busy}
                  value={form.description}
                  onChange={(e) => set({ description: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </div>
          <Rehearse
            changes={
              policyError(
                form,
                policies.map((p) => p.priority),
              )
                ? null
                : [
                    {
                      router: {
                        name: router.name,
                        spec: { ...router.spec, policies: [...policies, toPolicy(form)] },
                      },
                    },
                  ]
            }
          />
          <div className="flex gap-2">
            <Button disabled={busy} onClick={() => void add()}>
              {t("router.add")}
            </Button>
            <Button variant="outline" disabled={busy} onClick={() => setForm(null)}>
              {t("common.cancel")}
            </Button>
          </div>
        </div>
      )}
      <p className="text-xs text-muted-foreground">{t("router.policy.hint")}</p>
    </section>
  );
}
