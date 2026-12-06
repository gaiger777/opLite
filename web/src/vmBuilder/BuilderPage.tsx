// VM 만들기 한 화면(계획 77-5 — 계획 71 빌더와 폼을 합침, 진단 §4.3): `/vms/-new`. 첫 단계는 용도 카드(`?purpose=` 없음),
// 고르면 VM 구성도 화면이다 — 가운데 구성도에 VM 전체(CPU·메모리, 본체의 디스크·CD, 배치·NIC·첫 부팅·보호·펌웨어)가
// 칸으로 있고 칸을 누르면 그 자리에 고르기 창이 열린다(`Chassis`·`Picker`), 오른쪽 고정 요약·검사(이름·폴더·놓일 노드의 여유
// 막대·서버 미리 확인·만들기), 고급은 오른쪽 서랍. 값은 폼과 같은 `VmFormValues`이고 요청도 같은 함수(`requests`)다. 1280px
// 이상은 한 화면(구성도와 검사 결과만 안에서 스크롤), 그 밑은 차례대로 쌓고(이름·폴더 → 구성도 → 요약) 만들기는 페이지 아래
// 고정 띠다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Undo2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router";

import { ApiError, api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions, usePermissionsReady } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { Button } from "@/components/ui/button";
import { archOf, useCpuModels } from "@/cpu/cpu";
import { folderTree } from "@/folders/folders";
import { isTemplate } from "@/templates/templates";
import { sameSpaceFirst } from "@/inventory/model";
import { useFolderUsage } from "@/folders/UsageBars";
import { errorMessage } from "@/i18n/errors";
import { trackTask } from "@/tasks/tasks";
import { Chassis } from "@/vmBuilder/Chassis";
import { BuilderContext, type BuilderApi } from "@/vmBuilder/context";
import { Advanced } from "@/vmBuilder/Advanced";
import { defaultFolder } from "@/vmBuilder/draft";
import { partLabel, slotLabel } from "@/vmBuilder/labels";
import { drop } from "@/vmBuilder/model/drop";
import { blocking, browserProblems, type Problem, problems } from "@/vmBuilder/model/problems";
import { checkBody, requests, type RuleRequest, zoneRule } from "@/vmBuilder/model/requests";
import {
  applyPurpose,
  insertIso,
  picksOs,
  type Purpose,
  purposeBlocked,
  PURPOSES,
  withImage,
} from "@/vmBuilder/model/purposes";
import { listOf, slotOf } from "@/vmBuilder/model/slots";
import {
  type BuilderCtx,
  type BuilderState,
  type History,
  initialState,
  record,
  setName,
  undo,
} from "@/vmBuilder/model/state";
import { Purposes } from "@/vmBuilder/Purposes";
import { CodeSheet, CreateBar, focusProblem, NameFields, Summary } from "@/vmBuilder/Summary";
import { useServerCheck } from "@/vmBuilder/useServerCheck";
import { defaultMachine, type VmFormValues } from "@/vms/form";
import { postVolume } from "@/vms/form/submit";

/** 서버 미리 확인 기능(`orbivisor_types::node::VM_CHECK`) */
const VM_CHECK = "vm-check";

// 만들기 화면만의 모양: 첫 화면 CSS(Tailwind)에 넣지 않고 이 조각 안에 둔다(계획 71 설계 §4). 1280px 이상은 머리줄(3.5rem)과
// 본문 여백(위아래 1.5rem)을 뺀 높이에 두 칸(구성도·요약)이 들어가고 구성도와 검사 결과만 안에서 스크롤한다. 고르기 창은
// 몸(portal)에 붙으므로 `.vb` 밖에서도 맞는 이름(`vb-pop` 등)이다. 움직임(고른 칸 반짝임)은 줄이기를 고르지 않았을 때만.
const STYLE = `
.vb-grid{display:grid;gap:1rem;grid-template-columns:minmax(0,1fr)}
@media(min-width:1280px){.vb-page{height:calc(100dvh - 6.5rem);min-height:36rem}
.vb-grid{flex:1;min-height:0;grid-template-columns:minmax(0,1fr) 19rem;align-items:stretch}
.vb-col{min-height:0;display:flex;flex-direction:column;overflow-y:auto;overscroll-behavior:contain}
.vb-center{padding:.25rem}
.vb-checks{flex:1 1 auto;min-height:4.5rem;overflow-y:auto;overscroll-behavior:contain}}
@media(max-width:1279px){.vb input,.vb select,.vb textarea,.vb button{scroll-margin-bottom:6rem}}
.vb-bar{position:sticky;bottom:0;padding-bottom:max(.5rem,env(safe-area-inset-bottom))}
.vb-bar-page{z-index:20;margin-inline:-.25rem;border-width:1px 0 0;box-shadow:0 -4px 12px -8px rgb(0 0 0/.25)}
@media(max-width:767px){.vb-bar-page{bottom:4.5rem;margin-inline:0;border-width:1px;border-radius:.75rem;padding-bottom:.75rem}}
.vb-clamp{display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
.vb-range{height:44px;width:100%;accent-color:var(--brand)}
.vb [data-level=error]{border-color:var(--danger)}
.vb [data-level=warn]{border-color:var(--warning)}
.vb p[data-level=error],.vb button[data-level=error],.vb span[data-level=error]{color:var(--danger-fg)}
.vb p[data-level=warn],.vb button[data-level=warn],.vb span[data-level=warn]{color:var(--warning-fg)}
.vb-hint{font-size:.8125rem;color:var(--muted-foreground)}
.vb-pic{display:grid;gap:.75rem;grid-template-columns:minmax(0,1fr);align-items:start}
@media(min-width:768px){.vb-pic{grid-template-columns:minmax(0,1.25fr) minmax(0,1fr)}}
.vb-span{grid-column:1/-1}
.vb-stack{display:flex;flex-direction:column;gap:.75rem;min-width:0}
.vb-panel{display:flex;flex-direction:column;gap:.5rem;min-width:0;border:1px solid var(--border);border-radius:.75rem;background:var(--card);padding:.75rem;box-shadow:0 1px 2px rgb(0 0 0/.04);transition:border-color .15s,box-shadow .15s}
.vb-panel[data-open],.vb-row[data-open]{border-color:var(--brand);box-shadow:0 0 0 3px color-mix(in oklab,var(--brand) 18%,transparent)}
.vb-panel[data-flash],.vb-row[data-flash]{border-color:var(--brand);background:color-mix(in oklab,var(--brand) 7%,var(--card))}
.vb-box{border-width:2px;border-color:color-mix(in oklab,var(--foreground) 22%,transparent);border-radius:1rem;gap:.625rem;background:color-mix(in oklab,var(--muted) 45%,var(--card))}
.vb-box>.vb-panel{box-shadow:none}
.vb-head{display:flex;flex-wrap:wrap;align-items:center;gap:.625rem;min-width:0;border-radius:.625rem;background:var(--card);border:1px solid var(--border);padding:.5rem .625rem}
.vb-led{width:.5rem;height:.5rem;border-radius:9999px;background:var(--border)}
.vb-compute{display:grid;gap:.75rem;grid-template-columns:minmax(0,1fr)}
@media(min-width:480px){.vb-compute{grid-template-columns:minmax(0,1fr) minmax(0,1fr)}}
.vb-big{font-size:1.125rem;line-height:1.5rem;font-weight:600;color:var(--foreground)}
.vb-chip{min-width:2.25rem;min-height:2rem;border:1px solid var(--border);border-radius:.5rem;padding:0 .5rem;font-size:.8125rem;background:var(--background);transition:background-color .15s,border-color .15s}
.vb-chip:hover:not(:disabled){border-color:var(--brand);background:var(--brand-soft)}
.vb-chip[aria-pressed=true]{border-color:var(--brand);background:var(--brand);color:var(--brand-foreground);font-weight:600}
.vb-chip:focus-visible,.vb-hit:focus-visible,.vb-add:focus-visible,.vb-opt:focus-visible{outline:2px solid var(--ring);outline-offset:2px}
.vb-hit{display:flex;align-items:center;gap:.5rem;width:100%;min-height:2.75rem;text-align:left;border:1px solid var(--border);border-radius:.625rem;background:var(--background);padding:.5rem .625rem;transition:background-color .15s,border-color .15s}
.vb-hit:hover:not(:disabled){border-color:color-mix(in oklab,var(--brand) 55%,var(--border));background:var(--brand-soft)}
.vb-hit[data-empty]{border-style:dashed}
.vb-hit[aria-expanded=true]{border-color:var(--brand);background:var(--brand-soft)}
.vb-chev{color:var(--muted-foreground);transition:transform .15s}
.vb-hit:hover .vb-chev,.vb-hit[aria-expanded=true] .vb-chev{color:var(--brand);transform:translateX(2px)}
.vb-row{display:flex;flex-direction:column;gap:.25rem;border:1px solid transparent;border-radius:.75rem;padding:1px;min-width:0}
.vb-hit-row{flex:1;min-width:0}
.vb-boot{display:inline-flex;align-items:center;justify-content:center;flex-shrink:0;width:1.25rem;height:1.25rem;border-radius:9999px;background:var(--brand-soft);color:var(--brand-fg);font-size:.6875rem;font-weight:700}
.vb-tag{border:1px solid var(--border);border-radius:9999px;padding:0 .5rem;background:var(--card)}
.vb-add{display:flex;align-items:center;gap:.5rem;width:100%;min-height:2.5rem;border:1.5px dashed color-mix(in oklab,var(--brand) 45%,var(--border));border-radius:.625rem;padding:.375rem .75rem;color:var(--brand-fg);font-size:.875rem;transition:background-color .15s,border-color .15s}
.vb-add-big{min-height:3.75rem;padding:.625rem .875rem}
.vb-add:hover:not(:disabled),.vb-add[aria-expanded=true]{border-color:var(--brand);background:var(--brand-soft)}
.vb-add:disabled,.vb-hit:disabled{opacity:.6}
.vb-problem{display:flex;align-items:flex-start;gap:.25rem;font-size:.75rem}
.vb-pop{z-index:50;display:flex;flex-direction:column;width:min(22rem,calc(100vw - 1.5rem));max-height:min(32rem,var(--radix-popover-content-available-height));overflow-y:auto;overscroll-behavior:contain;gap:.75rem;padding:.875rem;border-radius:.75rem;background:var(--popover);color:var(--popover-foreground);font-size:.875rem;box-shadow:0 12px 32px -8px rgb(0 0 0/.22),0 0 0 1px color-mix(in oklab,var(--foreground) 10%,transparent);outline:none;transform-origin:var(--radix-popover-content-transform-origin)}
.vb-pop-wide{width:min(30rem,calc(100vw - 1.5rem))}
.vb-sheet{max-height:88dvh;overflow-y:auto;padding:1rem 1rem max(1rem,env(safe-area-inset-bottom));gap:.75rem}
.vb-list{display:flex;flex-direction:column;gap:2px;max-height:16rem;overflow-y:auto;overscroll-behavior:contain;margin:0 -.25rem;padding:0 .25rem}
.vb-opt{display:flex;align-items:center;gap:.5rem;min-height:2.5rem;border-radius:.5rem;padding:.375rem .5rem;cursor:pointer;font-size:.875rem}
.vb-opt:hover,.vb-opt:focus{background:var(--muted)}
.vb-opt[aria-selected=true]{background:var(--brand-soft)}
.vb-opt[aria-disabled=true]{cursor:not-allowed;opacity:.65}
.vb-opt-detail{font-size:.75rem;color:var(--muted-foreground);overflow-wrap:anywhere}
.vb-opt-detail[data-level=warn]{color:var(--warning-fg)}
.vb-opt-group{padding:.5rem .5rem .25rem;font-size:.6875rem;font-weight:600;letter-spacing:.04em;text-transform:uppercase;color:var(--muted-foreground)}
.vb-fields{display:flex;flex-direction:column;gap:.75rem;border-top:1px solid var(--border);padding-top:.75rem;min-width:0}
.vb-bars{height:.5rem;border-radius:9999px;background:var(--muted);overflow:hidden;display:flex}
.vb-bars>span{display:block;height:100%}
@media(prefers-reduced-motion:no-preference){.vb-panel[data-flash],.vb-row[data-flash]{animation:vb-flash 1.2s ease-out}
@keyframes vb-pop{from{opacity:0;transform:scale(.97) translateY(-2px)}}
.vb-pop{animation:vb-pop .12s ease-out}
@keyframes vb-flash{0%{box-shadow:0 0 0 0 color-mix(in oklab,var(--brand) 55%,transparent)}100%{box-shadow:0 0 0 10px transparent}}}
@media(prefers-reduced-motion:reduce){.vb-panel,.vb-hit,.vb-chip,.vb-add,.vb-chev{transition:none}}
`;

export function BuilderPage() {
  const perms = usePermissions();
  const ready = usePermissionsReady();
  const nodes = useList("node");
  const folders = useList("folder");
  const [params] = useSearchParams();
  const readsNodes = perms.reads("node");
  if (!ready || (readsNodes && !nodes.data) || !folders.data) {
    return <ListPending error={nodes.error ?? folders.error} />;
  }
  const folder = defaultFolder(perms, folderTree(folders.data, "vm"), params.get("folder"));
  return <Builder machine={readsNodes ? defaultMachine(nodes.data ?? []) : ""} folder={folder} />;
}

/** 주소의 용도(`?purpose=`) — 모르는 값은 없음(카드부터) */
function purposeOf(params: URLSearchParams): Purpose | null {
  const p = params.get("purpose");
  return PURPOSES.find((x) => x === p) ?? null;
}

/** 규칙 요청의 비교 열쇠(이름과 내용) */
const ruleKey = (r: RuleRequest) => JSON.stringify(r);

/** 이 화면이 만든 규칙: 서버 id, 요청 열쇠, 걸린 VM 이름 */
interface MadeRule {
  id: string;
  key: string;
  vm: string;
}

/** 새로 만든 볼륨을 있는 볼륨으로(다시 보낼 때 또 만들지 않음 — 폼 규칙) */
function markExisting(s: BuilderState, volume: string): BuilderState {
  return {
    ...s,
    values: {
      ...s.values,
      disks: s.values.disks.map((d) =>
        d.kind === "new" && d.volume === volume ? { ...d, kind: "existing" } : d,
      ),
    },
  };
}

function Builder({ machine, folder }: { machine: VmFormValues["machine"]; folder: string }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const perms = usePermissions();
  const readsNodes = perms.reads("node");
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const volumes = useList("volume");
  const networks = useList("network");
  const securityGroups = useList("security-group");
  const haGroups = useList("ha-group");
  const folders = useList("folder");
  const vms = useList("vm");
  const rules = useList("placement-rule");
  const [params, setParams] = useSearchParams();
  // 주소의 용도를 쓸 수 없었으면(막힌 카드·없는 템플릿) 그 용도 대신 카드 화면과 까닭을 보인다(리뷰 S2).
  const [refused, setRefused] = useState<{ purpose: Purpose; why: string } | null>(null);
  const asked = purposeOf(params);
  const purpose = asked && refused?.purpose === asked ? null : asked;
  const [hist, setHist] = useState<History>(() => ({
    past: [],
    present: initialState(machine, folder),
  }));
  const apply = (next: BuilderState) => setHist((h) => record(h, next));
  // 열린 고르기 창(칸 id — 칸·줄이나 OS 고르기 `os`)
  const [selected, select] = useState<string | null>(null);
  // 방금 바뀐 칸(고른 효과 — 잠깐 밝힘)
  const [flashing, setFlashing] = useState<string | null>(null);
  useEffect(() => {
    if (flashing === null) {
      return;
    }
    const timer = setTimeout(() => setFlashing(null), 1400);
    return () => clearTimeout(timer);
  }, [flashing]);
  // 주소로 바로 연 용도(`?purpose=linux`)는 세상을 읽은 뒤 한 번 얹는다(카드에서 고르면 그때 얹음).
  const [applied, setApplied] = useState<Purpose | null>(null);
  const s = hist.present;
  const cpu = useCpuModels(archOf(s.values.machine), readsNodes);
  // 클러스터 CPU 기준이 있으면 새 VM의 기본 모델은 `cluster`다(계획 63 §13 — 폼과 같음). 새 틀은 모두 `fresh()`에서
  // 시작하므로(용도 카드·주소의 용도·빈 VM으로) 거기서 정한다. `autoModel`은 이 화면이 스스로 고른 모델이다 — 모델이 아직
  // 그것이면(사용자가 고르지 않음) CPU 목록이 늦게 오거나 머신(아키텍처)이 바뀔 때 그 아키텍처의 기준을 따라 다시 고른다.
  const clusterNow = cpu.data?.models.find((m) => m.kind === "cluster")?.current;
  const defaultModel = clusterNow ? "cluster" : "host";
  const fresh = () => initialState(machine, folder, defaultModel);
  const [autoModel, setAutoModel] = useState("host");
  if (
    cpu.data &&
    s.base.kind === "blank" &&
    s.values.model === autoModel &&
    autoModel !== defaultModel
  ) {
    setAutoModel(defaultModel);
    setHist((h) => ({
      ...h,
      present: { ...h.present, values: { ...h.present.values, model: defaultModel } },
    }));
  }
  // 노드 부하(메모리 여유) — 지도와 같은 질의 열쇠(`placement/balance.ts` `PLACEMENT_KEY`)
  const placement = useQuery({
    queryKey: ["placement"],
    queryFn: () => call(api.GET("/placement")),
    retry: false,
    enabled: readsNodes,
  });
  const usage = useFolderUsage(s.values.folder, s.values.folder !== "");
  const ctx = useMemo<BuilderCtx>(
    () => ({
      nodes: readsNodes ? (nodes.data ?? []) : null,
      // 고른 폴더가 공간 안이면 그 공간의 풀·네트워크를 먼저(계획 83 §5)
      pools: sameSpaceFirst(pools.data ?? [], folders.data ?? [], s.values.folder),
      volumes: volumes.data ?? [],
      networks: sameSpaceFirst(networks.data ?? [], folders.data ?? [], s.values.folder),
      securityGroups: securityGroups.data ?? [],
      haGroups: haGroups.data ?? [],
      folders: folders.data ?? [],
      vms: vms.data ?? [],
      rules: rules.data ?? [],
      cpuModels: cpu.data?.models,
      loads: placement.data?.nodes,
      usage: usage.data,
      perms,
    }),
    [
      readsNodes,
      nodes.data,
      s.values.folder,
      pools.data,
      volumes.data,
      networks.data,
      securityGroups.data,
      haGroups.data,
      folders.data,
      vms.data,
      rules.data,
      cpu.data,
      placement.data,
      usage.data,
      perms,
    ],
  );

  // 세상(풀·네트워크·템플릿)을 다 읽었는지 — 용도를 얹을 때 기본 풀·네트워크를 고르려면 필요하다(그 전에는 카드도 못 누름).
  const loaded = [pools, volumes, networks, vms].every((q) => q.data !== undefined);
  const templateId = params.get("template") ?? undefined;
  const [said, setSaid] = useState("");
  // 고른 뒤 초점을 줄 곳(블록 `data-block` 또는 칸 제목 id — 그린 뒤에 준다)
  const focusTo = useRef<{ block: string } | { heading: string } | null>(null);
  /**
   * 용도 `p`로 새 틀을 만든다: 처음 틀(`fresh`)에 얹고, 쳐 둔 이름·폴더는 이어 받는다("바꾸기"로 다른 카드를 골라도). 되돌리기
   * 쌓기의 바닥이다(되돌리기로 빈 틀이 되지 않게 — 리뷰 S4). OS를 고르는 용도면 OS 고르기 카드를 연다. 돌려준 값은 초점을
   * 줄 칸 제목이다.
   */
  const start = (p: Purpose, template?: string): string => {
    const base = fresh();
    const kept = { ...base, values: { ...base.values, folder: s.values.folder } };
    // 올린 이미지·ISO로(계획 77-8 — 업로드 끝의 "이 이미지로 VM 만들기": `?disk=`·`?iso=`)
    const disk = params.get("disk");
    const iso = params.get("iso");
    const shaped =
      p === "image" && disk
        ? withImage(kept, ctx, disk)
        : p === "iso" && iso
          ? insertIso(applyPurpose(kept, p, ctx), ctx, iso)
          : applyPurpose(kept, p, ctx, template);
    const next = setName(shaped, s.values.name);
    setApplied(p);
    setAutoModel(base.values.model);
    setHist({ past: [], present: next });
    const os = picksOs(p) && next.missed?.includes("os") !== true;
    select(os ? "os" : null);
    setSaid(t("vmBuilder.purpose.started", { name: t(`vmBuilder.purpose.${p}.title`) }));
    return os ? "os" : "compute";
  };
  if (asked && asked !== applied && loaded) {
    // 주소의 용도를 쓸 수 없으면(막힌 카드·없는 템플릿) 카드 화면으로 돌아가 까닭을 알린다(리뷰 S2).
    const why =
      asked === "template"
        ? !templateId || !ctx.vms.some((x) => x.id === templateId && isTemplate(x))
          ? t("vmBuilder.purpose.templateGone")
          : undefined
        : purposeBlocked(asked, fresh(), ctx);
    setApplied(asked);
    if (why) {
      setRefused({
        purpose: asked,
        why:
          typeof why === "string"
            ? why
            : t("vmBuilder.purpose.blocked", {
                name: t(`vmBuilder.purpose.${asked}.title`),
                reason: t(why.key, why.values),
              }),
      });
    } else {
      start(asked, templateId);
    }
  }
  /** 카드를 골랐다: 새 틀에 그 용도를 얹고 주소에 적는다(뒤로 가면 카드). */
  const choose = (p: Purpose, template?: string) => {
    setRefused(null);
    // 그림의 첫 칸에 초점 — 그린 뒤에(OS 고르기 창은 열 때 스스로 제목에 초점을 준다)
    const heading = start(p, template);
    if (heading !== "os") {
      focusTo.current = { heading };
    }
    const next = new URLSearchParams(params);
    next.set("purpose", p);
    // 카드를 다시 고르면 업로드에서 온 이미지·ISO는 놓는다
    next.delete("disk");
    next.delete("iso");
    if (template) {
      next.set("template", template);
    } else {
      next.delete("template");
    }
    setParams(next);
  };
  // 만들기를 누른 뒤에만, 또는 이름 칸을 떠난 뒤에만 이름 오류를 빨갛게 한다(설계 77-5 — 치기 전에는 조용히).
  const [attempted, setAttempted] = useState(false);
  const [touched, setTouched] = useState(false);
  // 보낼 요청 보기(JSON·CLI) 서랍
  const [code, setCode] = useState(false);
  // 고급 서랍: 닫힘, 열림, 문제를 눌러 열림(첫 틀린 칸으로)
  const [advanced, setAdvanced] = useState<false | "open" | "invalid">(false);
  const openAdvanced = useCallback(
    (focusInvalid?: boolean) => setAdvanced(focusInvalid ? "invalid" : "open"),
    [],
  );

  // 이번 화면에서 만든 배치 규칙(이름 → id·열쇠·VM 이름). VM을 만들지 못한 채 남았다: 다시 만들 때 지금 영역 규칙과
  // 같으면 다시 쓰고, 영역·hard/soft·VM 이름이 바뀌었거나 영역을 뺐으면 곧 지운다(이 화면이 방금 만든, 아직 VM 없는 규칙).
  const madeRules = useRef(new Map<string, MadeRule>());
  const dropping = useRef(new Map<string, Promise<void>>());
  // 만든 규칙(그리기용 — `madeRules`를 바꿀 때마다 맞춤)
  const [made, setMade] = useState<ReadonlyMap<string, MadeRule>>(new Map());
  const syncMade = () => setMade(new Map(madeRules.current));
  // 이번 화면에서 만든 볼륨(다시 실패해도 알림에 남김)
  const madeVolumes = useRef<string[]>([]);
  const want = zoneRule(s);
  const wantKey = want && ruleKey(want);

  const browser = useMemo(() => browserProblems(s, ctx), [s, ctx]);
  // 같은 것(이름·내용)을 만든 규칙은 이미 있다 — 확인 본문의 "만들 규칙"에서 뺀다(넣으면 서버가 name_taken).
  const body = useMemo(
    () => checkBody(s, ctx, (r) => made.get(r.name)?.key === ruleKey(r)),
    [s, ctx, made],
  );
  // 지울 만든 규칙이 아직 이 VM에 걸려 있으면(지우는 중·지우지 못함) 서버는 지난 규칙으로 확인한다 — 지운 뒤에 묻는다.
  const held = [...made.values()].some((r) => r.key !== wantKey && r.vm === s.values.name);
  // 기능 `vm-check`가 없는 노드(위트니스 제외)가 있으면 묻지 않는다. 노드를 읽지 못하면 묻고 409를 받는다.
  const supported = !(ctx.nodes ?? []).some(
    (n) => !n.spec.witness && !(n.status.features ?? []).includes(VM_CHECK),
  );
  const server = useServerCheck(body, !blocking(browser), supported, held);
  const all = useMemo(
    () => problems(s, ctx, server.stale ? null : server.check),
    [s, ctx, server.stale, server.check],
  );
  // 보이는 문제: 이름을 아직 건드리지 않았으면 이름 문제와 이름을 따라갈 새 디스크의 빈 볼륨 이름은 숨긴다(만들기는
  // 그래도 막힌다 — 누르면 보인다).
  const quiet = !attempted && !touched;
  const list = useMemo(
    () => (quiet ? all.filter((p) => !waitsForName(p, s)) : all),
    [all, quiet, s],
  );

  const [busy, setBusy] = useState(false);
  // 알림: 만들기가 실패했으면(`volumes`는 그때까지 만든 볼륨) "이미 만든 것"에 지금 남은 만든 규칙을 더해 그린다.
  const [failure, setFailure] = useState<{ message: string; volumes?: string[] } | null>(null);
  const leftAlert = useCallback(
    (name: string, err: unknown) =>
      setFailure({ message: t("vmBuilder.page.ruleLeft", { name, error: errorMessage(t, err) }) }),
    [t],
  );
  const abort = useRef<AbortController | null>(null);
  useEffect(() => () => abort.current?.abort(), []);

  // 끝난 뒤 초점(설계 §6.1): 옮긴 블록이나 뺀 목록의 제목, 용도를 고른 뒤 첫 칸 제목
  useEffect(() => {
    const to = focusTo.current;
    if (to) {
      const el =
        "block" in to
          ? document.querySelector<HTMLElement>(`[data-block="${to.block}"]`)
          : document.getElementById(`vb-${to.heading}`);
      // 아직 그리지 않았으면(주소가 바뀐 뒤 그림이 그려짐) 다음 그리기에서 다시
      if (el) {
        el.focus();
        focusTo.current = null;
      }
    }
  });

  /** 만든 규칙을 지운다(같은 이름을 지우는 중이면 그것을 기다림). 이미 없으면(404) 지운 셈이다. */
  const dropRule = useCallback((name: string): Promise<void> => {
    const had = madeRules.current.get(name);
    if (!had) {
      return Promise.resolve();
    }
    let p = dropping.current.get(name);
    if (!p) {
      p = call(api.DELETE("/placement-rules/{key}", { params: { path: { key: had.id } } }))
        .catch((err: unknown) => {
          if (!(err instanceof ApiError && err.status === 404)) {
            throw err;
          }
        })
        .then(() => {
          madeRules.current.delete(name);
          setMade(new Map(madeRules.current));
        })
        .finally(() => dropping.current.delete(name));
      dropping.current.set(name, p);
    }
    return p;
  }, []);
  useEffect(() => {
    // 만드는 중에는 두지 않는다(VM 요청이 날고 있는 동안 그 규칙을 지우지 않게).
    if (busy) {
      return;
    }
    for (const [name, r] of madeRules.current) {
      if (r.key !== wantKey) {
        dropRule(name).catch((err: unknown) => leftAlert(name, err));
      }
    }
  }, [wantKey, made, busy, dropRule, leftAlert]);

  const builder: BuilderApi = {
    s,
    ctx,
    list,
    busy,
    selected,
    select,
    touch: () => setTouched(true),
    showName: !quiet,
    check: server.stale ? null : server.check,
    openAdvanced,
    put(thing, slot) {
      const next = drop(s, thing, slot, ctx);
      if (next === s) {
        return undefined;
      }
      apply(next);
      const target = slotOf(slot);
      const list = target && listOf(target);
      if (thing.kind === "block") {
        // 옮긴 블록으로, 뺐으면 그 목록 제목으로 초점
        focusTo.current = list
          ? { block: `${list.list}.${list.index ?? next.values[list.list].length - 1}` }
          : { heading: thing.list };
        if (list) {
          setFlashing(`${list.list}.${list.index ?? next.values[list.list].length - 1}`);
        }
        if (slot === "trash") {
          select(null);
        }
      }
      return undefined;
    },
    choose(part, slot, keepOpen = false) {
      const next = drop(s, part, slot, ctx);
      if (next === s) {
        return false;
      }
      apply(next);
      const target = slotOf(slot);
      const list = target && listOf(target);
      // 목록에 더했으면 새 줄, 아니면 그 칸(줄)을 밝히고 알린다(목록이면 개수도).
      const added = list && list.index === null ? next.values[list.list].length : 0;
      setFlashing(added && list ? `${list.list}.${added - 1}` : slot);
      if (!keepOpen) {
        select(null);
      }
      const said = t("vmBuilder.pick.applied", {
        item: partLabel(t, part) || t("vmBuilder.pick.emptyDrive"),
        slot: slotLabel(t, slot, s),
      });
      setSaid(
        added && list
          ? `${said} ${t(`vmBuilder.page.count.${list.list}`, { count: added })}`
          : said,
      );
      return true;
    },
    flash: setFlashing,
    flashing,
    announce: setSaid,
    edit: (patch) =>
      setHist((h) => ({
        ...h,
        present: { ...h.present, values: { ...h.present.values, ...patch } },
      })),
    set: (next) => setHist((h) => ({ ...h, present: next })),
    record: apply,
    blank() {
      const before = [...hist.past].reverse().find((p) => p.base.kind === "blank");
      apply(before ?? fresh());
    },
  };

  function back() {
    // 만드는 중에는 되돌리지 않는다(보내는 값이 바뀜).
    if (hist.past.length > 0 && !busy) {
      setHist(undo);
      setSaid(t("vmBuilder.page.undone"));
    }
  }
  // ⌘Z·Ctrl+Z(입력 칸 밖)
  const backRef = useRef(back);
  useEffect(() => {
    backRef.current = back;
  });
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (
        (e.metaKey || e.ctrlKey) &&
        !e.shiftKey &&
        e.key.toLowerCase() === "z" &&
        !(e.target as Element | null)?.closest?.("input, textarea, select, [contenteditable]")
      ) {
        e.preventDefault();
        backRef.current();
      }
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, []);

  /** 만들기: 막는 문제가 있으면 모두 보이고 첫 문제로 초점, 없으면 만든다. */
  function tryCreate() {
    setAttempted(true);
    const first = blocking(all);
    if (first) {
      focusProblem(first, openAdvanced);
      return;
    }
    void create();
  }

  async function create() {
    setBusy(true);
    setFailure(null);
    const controller = new AbortController();
    abort.current = controller;
    const { signal } = controller;
    try {
      // 지우는 중인 지난 규칙을 기다린다(같은 이름을 다시 만들 수 있게).
      await Promise.allSettled([...dropping.current.values()]);
      // 지금 영역 규칙과 다른 만든 규칙(지우지 못했던 것 — 이름이 다른 것도)을 다시 지운다. 못 지우면 멈추고 알린다.
      for (const [name, r] of [...madeRules.current]) {
        if (r.key !== wantKey) {
          try {
            await dropRule(name);
          } catch (err) {
            leftAlert(name, err);
            return;
          }
        }
      }
      // 폼과 같은 차례: 새 볼륨(Task 기다림) → 영역 규칙 → VM(또는 템플릿 배포 Task)
      for (const r of requests(s, ctx)) {
        if (signal.aborted) {
          return;
        }
        if (r.path === "/volumes") {
          const name = r.body.name;
          await postVolume(
            queryClient,
            r.body,
            t("tasks.op.volume-create", { target: name }),
            signal,
          );
          madeVolumes.current.push(name);
          // 되돌리기 쌓기에서도(되돌린 뒤 다시 만들 때 또 보내지 않게)
          setHist((h) => ({
            past: h.past.map((p) => markExisting(p, name)),
            present: markExisting(h.present, name),
          }));
        } else if (r.path === "/placement-rules") {
          const key = ruleKey(r.body);
          const had = madeRules.current.get(r.body.name);
          if (had?.key !== key) {
            // 지난 것과 다르면(지우기가 실패했었음) 먼저 지운다.
            await dropRule(r.body.name);
            const rule = await call(api.POST("/placement-rules", { body: r.body }));
            madeRules.current.set(r.body.name, { id: rule.id, key, vm: s.values.name });
            syncMade();
          }
        } else if (r.path === "/vms") {
          await call(api.POST("/vms", { body: r.body }));
          if (!signal.aborted) {
            void navigate(`/vms/${encodeURIComponent(r.body.name)}`);
          }
        } else {
          const task = await call(
            api.POST("/vms/{key}/clone", { params: { path: { key: r.key } }, body: r.body }),
          );
          const template = ctx.vms.find((v) => v.id === r.key)?.name ?? r.key;
          trackTask(task, t("templates.deployOp", { template, name: r.body.name }));
          if (!signal.aborted) {
            void navigate("/vms");
          }
        }
      }
    } catch (err) {
      if (signal.aborted) {
        return;
      }
      setFailure({ message: errorMessage(t, err), volumes: [...madeVolumes.current] });
    } finally {
      if (!signal.aborted) {
        setBusy(false);
      }
    }
  }

  // 자동으로 지운 규칙은 "이미 만든 것"에서 빠진다.
  const createdNames = failure?.volumes && [...failure.volumes, ...made.keys()];
  const alert =
    failure &&
    (createdNames && createdNames.length > 0
      ? t("vmBuilder.page.created", { names: createdNames.join(", "), error: failure.message })
      : failure.message);
  const narrow = useNarrow();
  const blocked = blocking(all);
  return (
    <BuilderContext.Provider value={builder}>
      <style>{STYLE}</style>
      <div className="vb vb-page flex flex-col gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <h1 className="text-xl font-semibold">{t("vmForm.createTitle")}</h1>
          {purpose && (
            <p className="flex items-center gap-1 text-sm text-muted-foreground">
              <span>
                {t("vmBuilder.purpose.chosen", { name: t(`vmBuilder.purpose.${purpose}.title`) })}
              </span>
              <Button variant="link" size="sm" className="h-auto px-1" asChild>
                <Link to={{ search: withoutPurpose(params) }}>{t("vmBuilder.purpose.change")}</Link>
              </Button>
            </p>
          )}
          <div className="ml-auto flex flex-wrap items-center gap-2">
            {purpose && (
              <>
                <Button type="button" variant="outline" size="sm" onClick={() => openAdvanced()}>
                  {t("vmBuilder.page.advanced")}
                </Button>
                <Button type="button" variant="outline" size="sm" onClick={() => setCode(true)}>
                  {t("vmBuilder.page.code")}
                </Button>
                <UndoButton disabled={hist.past.length === 0 || busy} onClick={back} />
              </>
            )}
            <Button variant="ghost" size="sm" asChild>
              <Link to="/vms">{t("common.cancel")}</Link>
            </Button>
          </div>
        </div>
        <div role="status" className="sr-only">
          {said}
        </div>
        {!purpose ? (
          <>
            {refused && (
              <p role="alert" className="text-sm" data-level="warn">
                {refused.why}
              </p>
            )}
            <Purposes state={fresh()} loading={!loaded} last={applied} onChoose={choose} />
          </>
        ) : (
          <>
            <div className="vb-grid">
              {narrow && (
                <div className="rounded-lg border bg-card p-3">
                  <NameFields />
                </div>
              )}
              <Chassis />
              <Summary
                server={server}
                failure={alert}
                blocked={attempted ? blocked : null}
                onCreate={tryCreate}
                narrow={narrow}
              />
            </div>
            {narrow && (
              <CreateBar
                fixed
                failure={alert}
                blocked={attempted ? blocked : null}
                onCreate={tryCreate}
              />
            )}
          </>
        )}
        {code && <CodeSheet onClose={() => setCode(false)} />}
        {advanced && (
          <Advanced
            onClose={() => setAdvanced(false)}
            attempted={attempted}
            focusInvalid={advanced === "invalid"}
          />
        )}
      </div>
    </BuilderContext.Provider>
  );
}

/** 이름을 넣기 전이라 생긴 문제(이름 칸, 이름을 따라가는 새 디스크의 빈 볼륨 이름) */
function waitsForName(p: Problem, s: BuilderState): boolean {
  if (p.at === "name") {
    return true;
  }
  const disk = /^disks\.(\d+)$/.exec(p.at);
  const i = disk ? Number(disk[1]) : -1;
  return (
    p.key === "vmForm.errors.volume" && s.autoNames[i] === true && s.values.disks[i]?.volume === ""
  );
}

/** 용도 없는 주소(카드로 돌아가기 — 폴더 등 다른 쿼리는 지킴) */
function withoutPurpose(params: URLSearchParams): string {
  const next = new URLSearchParams(params);
  next.delete("purpose");
  next.delete("template");
  const q = next.toString();
  return q ? `?${q}` : "";
}

/** 되돌리기 단추 */
function UndoButton({ disabled, onClick }: { disabled: boolean; onClick(): void }) {
  const { t } = useTranslation();
  return (
    <Button
      type="button"
      variant="outline"
      size="sm"
      className="ml-auto"
      disabled={disabled}
      onClick={onClick}
    >
      <Undo2 aria-hidden />
      {t("vmBuilder.page.undo")}
    </Button>
  );
}

/** 1280px 밑(한 칸으로 쌓음 — 계획 77-5) */
export function useNarrow(): boolean {
  const query = "(max-width: 1279px)";
  const [narrow, setNarrow] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const media = window.matchMedia(query);
    const change = () => setNarrow(media.matches);
    media.addEventListener("change", change);
    return () => media.removeEventListener("change", change);
  }, []);
  return narrow;
}
