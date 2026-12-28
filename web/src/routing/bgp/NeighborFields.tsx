// BGP 이웃 입력(주소·AS·비밀번호, 1~4개): 라우터 BGP(계획 184)와 EVPN 영역(계획 185)이 함께 쓴다. 오류 키는 `<순번>.<칸>`이다.
import { Plus, X } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { emptyNeighbor, MAX_NEIGHBORS, type NeighborForm } from "@/routing/bgp/form";

export function NeighborFields({
  id,
  neighbors,
  errors,
  busy = false,
  hint,
  bfd = false,
  onChange,
}: {
  id: string;
  neighbors: readonly NeighborForm[];
  errors: Record<string, string>;
  busy?: boolean;
  /** 주소 칸의 도움말 */
  hint: string;
  /** BFD를 고를 수 있는지(EVPN은 쓰지 않는다) */
  bfd?: boolean;
  onChange(neighbors: NeighborForm[]): void;
}) {
  const { t } = useTranslation();
  const setNeighbor = (i: number, change: Partial<NeighborForm>) =>
    onChange(neighbors.map((n, j) => (j === i ? { ...n, ...change } : n)));
  return (
    <>
      {neighbors.map((n, i) => (
        <fieldset key={i} className="flex flex-col gap-3 rounded-md border p-3">
          <legend className="px-1 text-sm">{t("routerBgp.neighborN", { n: i + 1 })}</legend>
          <div className="grid gap-3 sm:grid-cols-2">
            <Field
              id={`${id}-${i}-address`}
              label={t("routerBgp.neighbor")}
              help={hint}
              error={errors[`${i}.address`]}
            >
              {(a11y) => (
                <Input
                  id={`${id}-${i}-address`}
                  placeholder="203.0.113.1"
                  disabled={busy}
                  value={n.address}
                  onChange={(e) => setNeighbor(i, { address: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field id={`${id}-${i}-asn`} label={t("routerBgp.asn")} error={errors[`${i}.asn`]}>
              {(a11y) => (
                <Input
                  id={`${id}-${i}-asn`}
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
              id={`${id}-${i}-password`}
              label={t("routerBgp.password")}
              error={errors[`${i}.password`]}
            >
              {(a11y) => (
                <Input
                  id={`${id}-${i}-password`}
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
            {bfd && (
              <div className="flex items-center gap-2">
                <Checkbox
                  id={`${id}-${i}-bfd`}
                  checked={n.bfd}
                  disabled={busy}
                  onCheckedChange={(v) => setNeighbor(i, { bfd: v === true })}
                />
                <Label htmlFor={`${id}-${i}-bfd`} className="font-normal">
                  {t("routerBgp.bfd")}
                </Label>
              </div>
            )}
            {neighbors.length > 1 && (
              <Button
                variant="ghost"
                size="icon-sm"
                disabled={busy}
                aria-label={t("routerBgp.removeNeighbor", { n: i + 1 })}
                onClick={() => onChange(neighbors.filter((_, j) => j !== i))}
              >
                <X />
              </Button>
            )}
          </div>
        </fieldset>
      ))}
      {neighbors.length < MAX_NEIGHBORS && (
        <Button
          variant="outline"
          size="sm"
          className="self-start"
          disabled={busy}
          onClick={() => onChange([...neighbors, emptyNeighbor()])}
        >
          <Plus />
          {t("routerBgp.addNeighbor")}
        </Button>
      )}
    </>
  );
}
