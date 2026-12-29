import { cn } from "cn";
import { Search } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLocation, useNavigate } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { GROUPS, pageVisible, type NavPage } from "@/layout/nav";

/**
 * 설정 찾기의 항목: 이 화면의 줄(`data-setting`) 또는 다른 설정 화면. `keywords`는 옛 이름·영어 이름(번역하지 않음)이다
 * — 계획 77 카드 이름(HA 용량·텔레메트리·일반·업데이트)으로도 찾는다.
 */
interface Entry {
  id: string;
  name: string;
  description?: string;
  keywords: string;
  /** 다른 화면이면 그 주소 */
  to?: string;
  /** 설정 줄이 있는 장(계획 110-9 — 다른 장이면 그리로 가서 연다) */
  chapter?: string;
}

/** 설정 줄 id → 그 줄이 있는 장(`SettingsPage`의 `CHAPTERS`와 같게 — 시험이 맞춘다) */
export const ROW_CHAPTER: Record<string, string> = {
  clusterName: "/settings",
  telemetry: "/settings",
  telemetryEndpoint: "/settings",
  channel: "/settings/updates",
  prometheus: "/settings",
  haReserve: "/settings/ha",
  shutdown: "/settings/ha",
  haConcurrency: "/settings/ha",
  haFlap: "/settings/ha",
  voters: "/settings/ha",
  overcommit: "/settings/resources",
  ocCpu: "/settings/resources",
  ocMemory: "/settings/resources",
  "memory-reclaim": "/settings/resources",
  cpuMode: "/settings/resources",
  cpuMask: "/settings/resources",
};

function useEntries(): Entry[] {
  const { t } = useTranslation();
  const perms = usePermissions();
  const page = (to: string) =>
    GROUPS.flatMap((g) => g.items.flatMap((i) => i.pages)).find((p: NavPage) => p.to === to);
  const visible = (to: string) => {
    const found = page(to);
    return !found || pageVisible(found, perms);
  };
  const here: Entry[] = [
    {
      id: "clusterName",
      name: t("settingsUi.clusterName.title"),
      description: t("settingsUi.clusterName.description"),
      keywords: "cluster name rename",
    },
    {
      id: "telemetry",
      name: t("settingsUi.general.telemetry"),
      description: t("settingsUi.general.telemetryShort"),
      keywords: `${t("settings.telemetry.title")} telemetry usage report`,
    },
    {
      id: "telemetryEndpoint",
      name: t("settings.telemetry.endpoint"),
      description: t("settingsUi.general.endpointShort"),
      keywords: "telemetry endpoint url",
    },
    {
      id: "channel",
      name: t("settings.channel"),
      description: t("settingsUi.updates.channelShort"),
      keywords: `${t("settings.updates")} stable testing enterprise update channel`,
    },
    {
      id: "haReserve",
      name: t("settings.ha.reserve"),
      description: t("settingsUi.ha.reserveShort"),
      keywords: `${t("settings.ha.title")} HA reserve capacity`,
    },
    {
      id: "shutdown",
      name: t("settings.shutdown.title"),
      description: t("settingsUi.ha.shutdownShort"),
      keywords: "HA shutdown policy reboot",
    },
    {
      id: "haConcurrency",
      name: t("settingsUi.ha.concurrency"),
      description: t("settingsUi.ha.concurrencyShort"),
      keywords: `${t("settings.ha.title")} HA concurrency`,
    },
    {
      id: "haFlap",
      name: t("settingsUi.ha.flap"),
      description: t("settingsUi.ha.flapShort"),
      keywords: "HA flap unstable lease",
    },
    {
      id: "voters",
      name: t("settingsUi.voters.name"),
      description: t("settingsUi.voters.short"),
      keywords: `${t("settingsUi.voters.title")} 과반 voters quorum raft witness`,
    },
    {
      id: "overcommit",
      name: t("settingsUi.overcommit.limit"),
      description: t("settingsUi.overcommit.limitShort"),
      keywords: `${t("settingsUi.overcommit.title")} overcommit allocation limit ratio`,
    },
    {
      id: "ocCpu",
      name: t("settingsUi.overcommit.cpu"),
      description: t("settingsUi.overcommit.cpuShort"),
      keywords: `${t("settingsUi.overcommit.title")} overcommit vCPU CPU ratio`,
    },
    {
      id: "ocMemory",
      name: t("settingsUi.overcommit.memory"),
      description: t("settingsUi.overcommit.memoryShort"),
      keywords: `${t("settingsUi.overcommit.title")} overcommit memory ratio`,
    },
    {
      id: "memory-reclaim",
      name: t("settingsUi.reclaim.title"),
      description: t("settingsUi.reclaim.short"),
      keywords: "memory reclaim balloon swap zswap ballooning",
    },
    {
      id: "cpuMode",
      name: t("cpu.settings.mode"),
      description: t("settingsUi.cpu.modeShort"),
      keywords: "CPU baseline model migration",
    },
    {
      id: "cpuMask",
      name: t("cpu.settings.mask"),
      description: t("settingsUi.cpu.maskShort"),
      keywords: "CPU flags mask",
    },
    {
      id: "prometheus",
      name: t("settings.prometheus.title"),
      description: t("settingsUi.monitoring.prometheusShort"),
      keywords: `${t("settingsUi.monitoring.title")} metrics scrape`,
    },
  ]
    .map((entry) => ({ ...entry, chapter: ROW_CHAPTER[entry.id] }))
    .filter(() => perms.reads("settings"));
  const pages: Entry[] = [
    {
      id: "notifications",
      to: "/settings/notifications",
      name: t("settingsUi.toc.notifications"),
      description: t("settingsUi.pages.notificationsShort"),
      keywords: `${t("nav.notificationTargets")} SMTP webhook mail`,
    },
    {
      id: "security",
      to: "/settings/security",
      name: t("settingsUi.toc.login"),
      description: t("settingsUi.pages.securityShort"),
      keywords: `${t("nav.security")} 2FA TOTP passkey`,
    },
    {
      id: "certificates",
      to: "/settings/certificates",
      name: t("settingsUi.toc.certificates"),
      description: t("settingsUi.pages.certificatesShort"),
      keywords: `${t("nav.certificates")} ACME TLS`,
    },
    {
      id: "keyProviders",
      to: "/settings/key-providers",
      name: t("nav.keyProviders"),
      description: t("settingsUi.pages.keyProvidersShort"),
      keywords: t("nav.keyProvidersKeywords"),
    },
    {
      id: "baseline",
      to: "/security",
      name: t("nav.securityBaseline"),
      description: t("settingsUi.pages.baselineShort"),
      keywords: t("nav.securityBaselineKeywords"),
    },
    {
      id: "subscription",
      to: "/settings/license",
      name: t("nav.subscription"),
      description: t("settingsUi.pages.subscriptionShort"),
      keywords: "license subscription key core node 라이선스 구독 키 코어",
    },
  ].filter((e) => visible(e.to));
  return [...here, ...pages];
}

/**
 * 낱말마다 맞는지: 한글 낱말은 어디든(낱말 중간), 영어 낱말은 낱말 앞부터 — "HA"가 "channel"에 걸리지 않게. 낱말
 * 목록(영어·옛 이름)도 함께 본다.
 */
function matches(entry: Entry, words: string[]) {
  const text = `${entry.name} ${entry.description ?? ""} ${entry.keywords}`.toLowerCase();
  const tokens = text.split(/[\s·,()/:.]+/);
  return words.every((w) =>
    /^[\x20-\x7e]+$/.test(w) ? tokens.some((k) => k.startsWith(w)) : text.includes(w),
  );
}

/** 찾은 줄로 스크롤하고 잠깐 강조한 뒤 그 줄의 첫 입력(바꾸기·스위치)에 포커스를 준다. */
export function revealSetting(id: string) {
  const row = document.querySelector<HTMLElement>(`[data-setting="${id}"]`);
  if (!row) {
    return;
  }
  row.scrollIntoView?.({ block: "center", behavior: "smooth" });
  row.setAttribute("data-found", "");
  window.setTimeout(() => row.removeAttribute("data-found"), 2000);
  row
    .querySelector<HTMLElement>("button:not(:disabled), input:not(:disabled), [role=switch]")
    ?.focus({ preventScroll: true });
}

/**
 * 설정 찾기(설계 §6): 줄 이름·설명·옛 이름으로 찾아 그 줄로 가거나 다른 설정 화면을 연다. `/` 단축키는 앱의 목록 찾기
 * 단축키(`data-list-search`)가 이 칸에 포커스를 준다. 콤보 상자 — 위·아래로 고르고 Enter로 간다.
 */
export function SettingsSearch() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const entries = useEntries();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const id = useId();
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const found = words.length === 0 ? [] : entries.filter((e) => matches(e, words));
  const open = words.length > 0;
  const choose = (entry: Entry) => {
    setQuery("");
    if (entry.to) {
      void navigate(entry.to);
    } else if (entry.chapter && entry.chapter !== pathname.replace(/\/+$/, "")) {
      // 다른 장의 줄: 그 장을 연 뒤 연다(`SettingsPage`가 `state.reveal`을 본다)
      void navigate(entry.chapter, { state: { reveal: entry.id } });
    } else {
      revealSetting(entry.id);
    }
  };
  return (
    <div className="relative w-full sm:w-60">
      <Search
        aria-hidden
        className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
      />
      <input
        type="search"
        role="combobox"
        data-list-search=""
        aria-label={t("settingsUi.search.label")}
        aria-expanded={open}
        aria-controls={`${id}-list`}
        aria-autocomplete="list"
        aria-activedescendant={open && found[active] ? `${id}-${found[active].id}` : undefined}
        placeholder={t("settingsUi.search.placeholder")}
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          setActive(0);
        }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            if (found.length > 0) {
              const step = e.key === "ArrowDown" ? 1 : -1;
              setActive((a) => (a + step + found.length) % found.length);
            }
          } else if (e.key === "Enter" && found[active]) {
            e.preventDefault();
            choose(found[active]);
          } else if (e.key === "Escape" && query !== "") {
            e.preventDefault();
            setQuery("");
          }
        }}
        className="h-9 w-full rounded-md border border-input bg-card pr-8 pl-8 text-sm shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50"
      />
      <kbd
        aria-hidden
        className="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 rounded border px-1.5 font-mono text-[11px] text-muted-foreground"
      >
        /
      </kbd>
      <ul
        id={`${id}-list`}
        role="listbox"
        aria-label={t("settingsUi.search.results")}
        hidden={!open}
        className="absolute right-0 z-30 mt-1 max-h-80 w-full min-w-72 overflow-y-auto rounded-lg bg-popover p-1 text-sm text-popover-foreground shadow-md ring-1 ring-border"
      >
        {found.length === 0 ? (
          <li role="presentation" className="px-2 py-2 text-muted-foreground">
            {t("settingsUi.search.none")}
          </li>
        ) : (
          found.map((entry, i) => (
            <li
              key={entry.id}
              id={`${id}-${entry.id}`}
              role="option"
              aria-selected={i === active}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => choose(entry)}
              onMouseEnter={() => setActive(i)}
              className={cn(
                "flex cursor-pointer flex-col gap-0.5 rounded-md px-2 py-1.5",
                i === active && "bg-muted",
              )}
            >
              <span className="font-medium">
                {entry.name}
                {entry.to && (
                  <span className="ml-2 text-xs font-normal text-muted-foreground">
                    {t("settingsUi.search.otherPage")}
                  </span>
                )}
              </span>
              {entry.description && (
                <span className="text-xs text-muted-foreground">{entry.description}</span>
              )}
            </li>
          ))
        )}
      </ul>
    </div>
  );
}
