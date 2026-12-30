import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import { api, call } from "@/api/client";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip } from "@/components/StatusChip";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useFleet } from "@/fleet/FleetPage";
import { duplicateVms, FRESH_TONE, type FleetSearchHit, hitHref } from "@/fleet/model";
import { useDebounced } from "@/lib/useDebounced";
import { stateHint } from "@/stateHints/stateHint";

const KINDS = ["vm", "node", "network", "pool"] as const;
/** 질의를 보내기 전에 기다리는 시간(ms) */
const DEBOUNCE_MS = 250;

/**
 * 전체 클러스터 › 찾기(설계 §6): 허브가 모은 인벤토리에서 모든 클러스터의 VM·노드·네트워크·풀을 찾는다. 질의·종류·클러스터는
 * 주소(`?q=&kind=&cluster=`)에 남는다. 옮기는 중인 VM은 한 줄("A → B 옮기는 중"), 결과가 온전하지 않은 클러스터는 위 띠로 알린다.
 * 휴대폰은 표 대신 카드다.
 */
export function FleetSearchPage() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const kind = params.get("kind") ?? "";
  const cluster = params.get("cluster") ?? "";
  const query = useDebounced(q.trim(), DEBOUNCE_MS);
  const fleet = useFleet();
  const result = useQuery({
    queryKey: ["fleet-search", query, kind, cluster],
    queryFn: () =>
      call(
        api.GET("/fleet/search", {
          params: {
            query: { q: query, ...(kind && { kind }), ...(cluster && { cluster }) },
          },
        }),
      ),
    enabled: query !== "",
    placeholderData: keepPreviousData,
  });
  const set = (key: string, value: string) =>
    setParams(
      (p) => {
        if (value) p.set(key, value);
        else p.delete(key);
        return p;
      },
      { replace: true },
    );
  const data = query !== "" ? result.data : undefined;
  return (
    <div className="flex flex-col gap-4">
      <PageHeader nav="/fleet/search" description={t("fleet.search.intro")} />
      <div className="flex flex-col gap-3 md:flex-row md:items-end">
        <div className="flex min-w-0 flex-1 flex-col gap-1.5">
          <Label htmlFor="fleet-q">{t("fleet.search.label")}</Label>
          <Input
            id="fleet-q"
            type="search"
            data-list-search
            autoFocus
            value={q}
            placeholder={t("fleet.search.placeholder")}
            onChange={(e) => set("q", e.target.value)}
          />
        </div>
        <div className="grid grid-cols-2 gap-3 md:flex">
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="fleet-kind">{t("fleet.search.kind")}</Label>
            <NativeSelect
              id="fleet-kind"
              value={kind}
              onChange={(e) => set("kind", e.target.value)}
            >
              <NativeSelectOption value="">{t("fleet.search.all")}</NativeSelectOption>
              {KINDS.map((k) => (
                <NativeSelectOption key={k} value={k}>
                  {t(`fleet.search.kinds.${k}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </div>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="fleet-cluster">{t("fleet.search.cluster")}</Label>
            <NativeSelect
              id="fleet-cluster"
              value={cluster}
              onChange={(e) => set("cluster", e.target.value)}
            >
              <NativeSelectOption value="">{t("fleet.search.all")}</NativeSelectOption>
              {(fleet.data?.clusters ?? []).map((c) => (
                <NativeSelectOption key={c.remote ?? c.name} value={c.remote ?? c.name}>
                  {c.remote ? c.name : `${c.name} (${t("fleet.self")})`}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </div>
        </div>
      </div>
      {query === "" ? (
        <p className="text-sm text-muted-foreground">{t("fleet.search.prompt")}</p>
      ) : !data ? (
        <ListPending error={result.error} />
      ) : (
        <>
          {data.incomplete && data.incomplete.length > 0 && (
            <p
              role="status"
              className="rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg"
            >
              {t("fleet.search.incomplete", {
                list: data.incomplete
                  .map((i) => `${i.cluster} (${t(`fleet.search.reason.${i.reason}`)})`)
                  .join(", "),
              })}
            </p>
          )}
          {duplicateVms(data.items).map((d) => (
            // 두 클러스터에서 같은 VM id가 돈다(설계 §8.9 — `in_doubt`를 원본 지키기로 풀었는데 대상도 확정했을 때)
            <p
              key={d.id}
              role="alert"
              className="rounded-md border border-danger bg-danger-soft text-danger-fg px-3 py-2 text-sm font-medium"
            >
              {t("fleet.search.duplicate", { name: d.name, list: d.clusters.join(", ") })}
            </p>
          ))}
          <p role="status" className="text-sm text-muted-foreground">
            {data.items.length === 0
              ? t("fleet.search.none")
              : t("fleet.search.count", { count: data.items.length })}
          </p>
          {data.items.length > 0 && <Results hits={data.items} />}
          {data.truncated && (
            <p className="text-sm text-muted-foreground">
              {t("fleet.search.truncated", { count: data.items.length })}
            </p>
          )}
        </>
      )}
    </div>
  );
}

function hitKey(hit: FleetSearchHit) {
  return `${hit.cluster.remote ?? hit.cluster.name}/${hit.row.k}/${hit.row.id}`;
}

function Results({ hits }: { hits: readonly FleetSearchHit[] }) {
  const { t } = useTranslation();
  // GPU 열은 GPU가 있는 줄이 있을 때만(노드 목록 GPU 칩과 같은 규칙)
  const gpu = hits.some((h) => h.row.gpu);
  const cols = [
    "name",
    "kind",
    "cluster",
    "state",
    "node",
    "ips",
    ...(gpu ? (["gpu"] as const) : []),
    "folder",
  ] as const;
  return (
    <>
      <div className="overflow-hidden rounded-lg border max-md:hidden">
        <table className="w-full text-sm">
          <thead className="bg-muted/50 text-left text-xs text-muted-foreground">
            <tr>
              {cols.map((c) => (
                <th key={c} scope="col" className="px-3 py-2 font-medium">
                  {t(`fleet.search.col.${c}`)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {hits.map((hit) => (
              <tr key={hitKey(hit)} className="border-t">
                <td className="px-3 py-2">
                  <HitName hit={hit} />
                </td>
                <td className="px-3 py-2">{t(`fleet.search.kinds.${hit.row.k}`)}</td>
                <td className="px-3 py-2">
                  <HitCluster hit={hit} />
                </td>
                <td className="px-3 py-2">{hit.row.state}</td>
                <td className="px-3 py-2">{hit.row.node ?? "—"}</td>
                <td className="px-3 py-2 font-mono text-xs">{hit.row.ips?.join(", ") || "—"}</td>
                {gpu && <td className="px-3 py-2">{hit.row.gpu ?? "—"}</td>}
                <td className="px-3 py-2 text-muted-foreground">{hit.row.folder_path ?? "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <ul className="flex flex-col gap-2 md:hidden">
        {hits.map((hit) => (
          <li key={hitKey(hit)} className="flex flex-col gap-1 rounded-lg border p-3 text-sm">
            <div className="flex items-center justify-between gap-2">
              <HitName hit={hit} />
              <span className="text-xs text-muted-foreground">
                {t(`fleet.search.kinds.${hit.row.k}`)}
              </span>
            </div>
            <HitCluster hit={hit} />
            <p className="text-xs text-muted-foreground">
              {[hit.row.state, hit.row.node, hit.row.ips?.join(", "), hit.row.gpu]
                .filter(Boolean)
                .join(" · ")}
            </p>
          </li>
        ))}
      </ul>
    </>
  );
}

function HitName({ hit }: { hit: FleetSearchHit }) {
  const { t } = useTranslation();
  return (
    <span className="flex min-w-0 flex-wrap items-center gap-2">
      <Link to={hitHref(hit)} className="min-w-0 truncate font-medium hover:underline">
        {hit.row.name}
      </Link>
      {hit.moving_between && (
        <StatusChip tone="info" busy>
          {t("fleet.search.moving", hit.moving_between)}
        </StatusChip>
      )}
    </span>
  );
}

function HitCluster({ hit }: { hit: FleetSearchHit }) {
  const { t } = useTranslation();
  return (
    <span className="flex min-w-0 flex-wrap items-center gap-2">
      <span className="truncate">{hit.cluster.name}</span>
      {hit.cluster.state !== "fresh" && (
        <StatusChip
          tone={FRESH_TONE[hit.cluster.state]}
          hint={stateHint(`fleet.${hit.cluster.state}`)}
        >
          {t(`fleet.fresh.${hit.cluster.state}`)}
        </StatusChip>
      )}
    </span>
  );
}
