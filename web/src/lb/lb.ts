// 부하 분산기(계획 67 §7)의 질의와 순수 도움 함수. 목록·보기는 watch(`load-balancer`)가 오면 다시 읽고(`LiveProvider`),
// 멤버 건강(SB `Service_Monitor`)만 따로 30초마다 다시 읽어 얹는다.
import { type QueryClient, useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { Network, Vm } from "@/api/types";
import { isOverlay, type RoutedNetwork, type Router, routedOf } from "@/routing/routing";
import { ipFamily } from "@/sdn/ips";

type Schemas = components["schemas"];
export type LoadBalancer = Schemas["LoadBalancerView"];
export type LbSpec = Schemas["LoadBalancerSpec"];
export type LbListener = Schemas["LbListener"];
export type LbMember = Schemas["LbMember"];
export type LbHealth = Schemas["LbHealth"];
export type LbMemberView = Schemas["LbMemberView"];
export type LbState = Schemas["LbState"];
export type MemberHealth = Schemas["MemberHealth"];
export type LbHttpRule = Schemas["LbHttpRule"];
export type LbProtocol = Schemas["LbProtocol"];
export type LbCertRef = Schemas["LbCertRef"];

export const LBS_KEY = ["load-balancers"] as const;
/** 멤버 건강(SB)을 다시 읽는 주기 */
export const LB_LIVE_MS = 30_000;
/** 서버 `LbHealth` 기본값 */
export const DEFAULT_HEALTH: LbHealth = { interval_secs: 5, timeout_secs: 3, rise: 2, fall: 3 };
/** 서버의 한도: 리스너 1~16, 리스너마다 멤버 0~64 */
export const MAX_LISTENERS = 16;
export const MAX_MEMBERS = 64;
/** 리스너마다 규칙, 규칙마다 호스트(계획 178-2) */
export const MAX_RULES = 32;
const MAX_HOSTS = 16;
/** 리스너마다 인증서(계획 178-3) */
export const MAX_CERTIFICATES = 16;

/** 멤버 건강(SB)을 함께 읽은 목록의 키 — watch 사건이 버리지 않는다(`REFRESH_ON`의 `load-balancers`와 다른 앞부분) */
export const LBS_LIVE_KEY = ["load-balancers-live"] as const;

/** 멤버 하나를 가리키는 열쇠(리스너·주소 또는 MAC·포트) */
function memberKey(
  m: Pick<LbMemberView, "listener" | "rule" | "ip" | "mac" | "vm" | "port">,
): string {
  return `${m.listener}|${m.rule ?? ""}|${m.vm ?? ""}|${m.ip ?? m.mac ?? ""}|${m.port}`;
}

/**
 * 스펙 목록(`live=false`)에 살아 있는 목록의 멤버 건강을 얹는다(같은 LB·같은 멤버만). 살아 있는 목록이 아직 없거나 그
 * 뒤에 생긴 멤버는 스펙 목록의 값(검사 안 함) 그대로다.
 */
export function withHealth(
  spec: readonly LoadBalancer[],
  live: readonly LoadBalancer[] | undefined,
): LoadBalancer[] {
  if (!live) {
    return [...spec];
  }
  const byId = new Map(live.map((l) => [l.id, l]));
  return spec.map((lb) => {
    const fresh = byId.get(lb.id);
    if (!fresh) {
      return lb;
    }
    const health = new Map(fresh.members.map((m) => [memberKey(m), m]));
    return {
      ...lb,
      ...(fresh.live_error !== undefined && { live_error: fresh.live_error }),
      members: lb.members.map((m) => {
        const h = health.get(memberKey(m));
        return h ? { ...m, health: h.health, reason: h.reason } : m;
      }),
    };
  });
}

/**
 * 부하 분산기 목록. 목록 자체는 OVN을 읽지 않고(`live=false`) watch 사건으로만 다시 읽는다(리뷰 1 I3 — 사건마다 SB를 읽지
 * 않게). `live`면 멤버 건강(SB)을 따로 30초마다 읽어 얹는다. 폴더 보기의 객체 목록은 `live` 없이 부른다.
 */
export function useLoadBalancers(enabled = true, live = true) {
  const api = useApi();
  const spec = useQuery({
    queryKey: [...LBS_KEY, "spec"],
    queryFn: () => call(api.GET("/load-balancers", { params: { query: { live: false } } })),
    select: (list) => [...list.items].sort((a, b) => a.name.localeCompare(b.name)),
    enabled,
  });
  const health = useQuery({
    queryKey: LBS_LIVE_KEY,
    queryFn: () => call(api.GET("/load-balancers")),
    select: (list) => list.items,
    refetchInterval: LB_LIVE_MS,
    enabled: enabled && live,
  });
  const data = useMemo(
    () => (spec.data ? withHealth(spec.data, live ? health.data : undefined) : undefined),
    [spec.data, health.data, live],
  );
  return { data, error: spec.error };
}

export async function refreshLbs(queryClient: QueryClient) {
  await Promise.all([
    queryClient.invalidateQueries({ queryKey: LBS_KEY }),
    queryClient.invalidateQueries({ queryKey: LBS_LIVE_KEY }),
    queryClient.invalidateQueries({ queryKey: ["network-ips"] }),
  ]);
}

/** 리스너 이름 `tcp/80` */
export function listenerName(l: Pick<LbListener, "protocol" | "port">): string {
  return `${l.protocol}/${l.port}`;
}

/** 건강 막대의 몫: 살아 있음·죽음(offline·error)·검사 없음·닿지 않음 */
export function healthCounts(members: readonly Pick<LbMemberView, "health">[]) {
  const out = { online: 0, offline: 0, unchecked: 0, missing: 0 };
  for (const m of members) {
    if (m.health === "online") {
      out.online += 1;
    } else if (m.health === "offline" || m.health === "error") {
      out.offline += 1;
    } else if (m.health === "missing") {
      out.missing += 1;
    } else {
      out.unchecked += 1;
    }
  }
  return out;
}

/**
 * VIP 네트워크가 될 수 있는 네트워크(서버 `vip_router`): IPv4 서브넷이 있는 오버레이 SDN 네트워크이고 어떤 라우터의
 * 인터페이스(`routed` — 읽을 수 없는 라우터도 서버가 알린다).
 */
export function vipNetworks(
  networks: readonly Network[],
  routed: readonly RoutedNetwork[],
): Network[] {
  return networks
    .filter(
      (n) =>
        isOverlay(n) &&
        (n.spec.subnets ?? []).some((s) => ipFamily(s.cidr.split("/")[0] ?? "") === 4) &&
        routedOf(routed, n.name) !== undefined,
    )
    .sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * 멤버가 닿을 수 있는 네트워크: VIP 네트워크와 같은 라우터의 다른 인터페이스. 라우터를 읽을 수 없으면 어느 것이 같은
 * 라우터인지 모르므로 라우터에 붙은 오버레이 네트워크(`routed`) 모두를 VIP 네트워크 다음에 내놓고, 닿지 않는 NIC는 서버의
 * 400 `lb_member_unreachable`이 가린다(리뷰 2 웹 m4).
 */
export function memberNetworks(
  vipNetwork: string,
  routers: readonly Router[] | undefined,
  routed: readonly RoutedNetwork[] = [],
): string[] {
  const router = routers?.find((r) => r.spec.interfaces?.some((i) => i.network === vipNetwork));
  if (router) {
    return (router.spec.interfaces ?? []).map((i) => i.network);
  }
  return [vipNetwork, ...routed.map((r) => r.network).filter((n) => n !== vipNetwork)];
}

/** NIC 멤버 후보 하나. `reason`이 있으면 막힌 까닭(번역 키와 값). */
export interface MemberChoice {
  vm: Vm;
  index: number;
  mac: string;
  network: string;
  ip?: string;
  reason?: { key: string; values?: Record<string, string> };
}

/**
 * NIC 멤버로 고를 수 있는 NIC(서버 `member_target`과 같은 차례): 템플릿, MAC 없음, NIC가 닿는 네트워크가 아님, IPv4 없음.
 * 닿는 네트워크의 NIC만 든다(다른 NIC는 목록을 길게 할 뿐). `vm.config`가 없으면 쓰는 쪽이 막는다.
 */
export function memberChoices(reachable: readonly string[], vms: readonly Vm[]): MemberChoice[] {
  const out: MemberChoice[] = [];
  const nets = new Set(reachable);
  for (const vm of [...vms].sort((a, b) => a.name.localeCompare(b.name))) {
    (vm.spec.nics ?? []).forEach((nic, index) => {
      if (!nets.has(nic.network)) {
        return;
      }
      const ip = (nic.ips ?? []).find((a) => ipFamily(a) === 4);
      const choice: MemberChoice = {
        vm,
        index,
        mac: (nic.mac ?? "").toLowerCase(),
        network: nic.network,
        ...(ip && { ip }),
      };
      if (vm.spec.template) {
        choice.reason = { key: "lb.why.template" };
      } else if (!nic.mac) {
        choice.reason = { key: "lb.why.noMac" };
      } else if (!ip) {
        choice.reason = { key: "lb.why.noIpv4", values: { network: nic.network } };
      }
      out.push(choice);
    });
  }
  return out;
}

/** 폼의 리스너 한 줄(글 입력 그대로) */
export interface ListenerRow {
  protocol: LbProtocol;
  port: string;
  health: boolean;
  interval: string;
  timeout: string;
  rise: string;
  fall: string;
  members: MemberRow[];
  /** 건강 검사가 GET할 경로(비면 연결만, 프록시만) */
  httpPath: string;
  /** HTTP로 읽기(프록시만)와 그 규칙 */
  http: boolean;
  rules: RuleRow[];
  /** 모든 요청을 https로 보내기(HTTP로 읽을 때만) */
  redirect: boolean;
  /** TLS로 받기(프록시만), 인증서(`certKey` — 첫째가 기본), TLS 1.3만 */
  tls: boolean;
  certificates: string[];
  tls13: boolean;
}

/** 인증서 참조 ↔ 글 하나(`uploaded:<id>`·`acme:<id>`) */
export function certKey(ref: LbCertRef): string {
  return "uploaded" in ref ? `uploaded:${ref.uploaded}` : `acme:${ref.acme}`;
}

export function certRef(key: string): LbCertRef {
  const id = key.slice(key.indexOf(":") + 1);
  return key.startsWith("acme:") ? { acme: id } : { uploaded: id };
}

/** HTTP 규칙 한 줄. 호스트는 쉼표로 나눈 글 */
export interface RuleRow {
  hosts: string;
  path: string;
  members: MemberRow[];
}

/** 리스너와 그 규칙의 모든 멤버 */
export function allMembers(row: ListenerRow): MemberRow[] {
  return [...row.members, ...(row.http ? row.rules.flatMap((r) => r.members) : [])];
}

/** 멤버 한 줄: NIC(`vm`·`mac`) 또는 주소(`ip`), 포트 */
export interface MemberRow {
  vm?: string;
  mac?: string;
  ip?: string;
  port: string;
}

function memberRows(members: readonly LbMember[] | undefined): MemberRow[] {
  return (members ?? []).map((m) => ({
    ...(m.vm && { vm: m.vm }),
    ...(m.mac && { mac: m.mac }),
    ...(m.ip && { ip: m.ip }),
    port: String(m.port),
  }));
}

export function listenerRows(listeners: readonly LbListener[]): ListenerRow[] {
  return listeners.map((l) => ({
    protocol: l.protocol,
    port: String(l.port),
    health: l.health !== undefined,
    interval: String(l.health?.interval_secs ?? DEFAULT_HEALTH.interval_secs),
    timeout: String(l.health?.timeout_secs ?? DEFAULT_HEALTH.timeout_secs),
    rise: String(l.health?.rise ?? DEFAULT_HEALTH.rise),
    fall: String(l.health?.fall ?? DEFAULT_HEALTH.fall),
    members: memberRows(l.members),
    httpPath: l.health?.http_path ?? "",
    http: l.http !== undefined,
    rules: (l.http?.rules ?? []).map((r) => ({
      hosts: (r.hosts ?? []).join(", "),
      path: r.path_prefix ?? "",
      members: memberRows(r.members),
    })),
    redirect: l.http?.redirect_https === true,
    tls: l.tls !== undefined,
    certificates: (l.tls?.certificates ?? []).map(certKey),
    tls13: l.tls?.min_version === "1.3",
  }));
}

export function newListener(): ListenerRow {
  return {
    protocol: "tcp",
    port: "80",
    health: true,
    interval: String(DEFAULT_HEALTH.interval_secs),
    timeout: String(DEFAULT_HEALTH.timeout_secs),
    rise: String(DEFAULT_HEALTH.rise),
    fall: String(DEFAULT_HEALTH.fall),
    members: [],
    httpPath: "",
    http: false,
    rules: [],
    redirect: false,
    tls: false,
    certificates: [],
    tls13: false,
  };
}

function int(text: string, min: number, max: number): number | null {
  const v = text.trim();
  if (!/^\d+$/.test(v)) {
    return null;
  }
  const n = Number(v);
  return n >= min && n <= max ? n : null;
}

/** 멤버 줄들의 오류(`<at>.m<j>.…`·`<at>.members`)와 보낼 멤버 */
function checkMembers(
  rows: readonly MemberRow[],
  at: string,
  errors: Record<string, string>,
): LbMember[] {
  if (rows.length > MAX_MEMBERS) {
    errors[`${at}.members`] = "lb.errors.members";
  }
  const seen = new Set<string>();
  return rows.map((m, j) => {
    const port = int(m.port, 1, 65535);
    if (port === null) {
      errors[`${at}.m${j}.port`] = "lb.errors.port";
    }
    if (!m.vm && (!m.ip || ipFamily(m.ip) !== 4)) {
      errors[`${at}.m${j}.ip`] = "lb.errors.memberIp";
    }
    const id = `${m.vm ?? ""}/${m.mac ?? ""}/${m.ip ?? ""}/${port}`;
    if (seen.has(id)) {
      errors[`${at}.m${j}.port`] = "lb.errors.memberTaken";
    }
    seen.add(id);
    return {
      ...(m.vm && { vm: m.vm, mac: m.mac }),
      ...(!m.vm && m.ip && { ip: m.ip.trim() }),
      port: port ?? 0,
    };
  });
}

/** 서버의 `valid_host`: 호스트 이름이거나 `*.` 뒤의 호스트 이름 */
function validHost(host: string): boolean {
  const name = host.replace(/^\*\./, "");
  return (
    name.length <= 253 &&
    name.split(".").every((l) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/i.test(l))
  );
}

/** 서버의 `valid_path` */
const validPath = (path: string) => /^\/[\w.~%/@:+=-]{0,255}$/.test(path);
/** 서버의 `decoded_path` — 규칙은 푼 경로와 견준다 */
const decodedPath = (path: string) => !/%|\/\/|\/\.\.?(\/|$)/.test(path);

function checkRule(r: RuleRow, at: string, errors: Record<string, string>): LbHttpRule {
  const hosts = r.hosts.split(/[\s,]+/).filter((h) => h !== "");
  const path = r.path.trim();
  if (hosts.length === 0 && path === "") {
    errors[`${at}.hosts`] = "lbProxy.errors.ruleMatch";
  } else if (hosts.length > MAX_HOSTS) {
    errors[`${at}.hosts`] = "lbProxy.errors.tooManyHosts";
  } else if (!hosts.every(validHost)) {
    errors[`${at}.hosts`] = "lbProxy.errors.host";
  }
  if (path !== "" && !(validPath(path) && decodedPath(path))) {
    errors[`${at}.path`] = validPath(path) ? "lbProxy.errors.pathForm" : "lbProxy.errors.path";
  }
  const members = checkMembers(r.members, at, errors);
  return {
    ...(hosts.length > 0 && { hosts }),
    ...(path !== "" && { path_prefix: path }),
    ...(members.length > 0 && { members }),
  };
}

/**
 * 리스너 줄의 오류(칸 열쇠 → 번역 키)와 보낼 리스너(서버 `LoadBalancerSpec::validate`와 같은 검사: 1~16개, 포트 1~65535,
 * 같은 프로토콜·포트 두 번, 멤버 0~64·같은 멤버 두 번, 건강 검사 범위). `proxy`는 프록시로 나누는지: UDP는 프록시에서 안 되고
 * HTTP와 TLS는 프록시에서만 된다(규칙을 몰래 버리지 않고 `proxy.rules`로 알린다).
 */
export function checkListeners(
  rows: readonly ListenerRow[],
  proxy: boolean,
): {
  errors: Record<string, string>;
  listeners: LbListener[];
} {
  const errors: Record<string, string> = {};
  if (rows.length === 0 || rows.length > MAX_LISTENERS) {
    errors.listeners = "lb.errors.listeners";
  }
  const seen = new Set<string>();
  const listeners: LbListener[] = rows.map((row, i) => {
    const port = int(row.port, 1, 65535);
    if (port === null) {
      errors[`l${i}.port`] = "lb.errors.port";
    } else if (seen.has(`${row.protocol}/${port}`)) {
      errors[`l${i}.port`] = "lb.errors.listenerTaken";
    }
    seen.add(`${row.protocol}/${port}`);
    if (proxy && row.protocol !== "tcp") {
      errors[`l${i}.protocol`] = "lbProxy.errors.udp";
    }
    let health: LbHealth | undefined;
    if (row.health) {
      const interval = int(row.interval, 1, 300);
      const timeout = interval === null ? null : int(row.timeout, 1, interval);
      const rise = int(row.rise, 1, 10);
      const fall = int(row.fall, 1, 10);
      const path = row.httpPath.trim();
      if (interval === null || timeout === null || rise === null || fall === null) {
        errors[`l${i}.health`] = "lb.errors.health";
      } else {
        health = {
          interval_secs: interval,
          timeout_secs: timeout,
          rise,
          fall,
          ...(path !== "" && { http_path: path }),
        };
      }
      if (path !== "" && !validPath(path)) {
        errors[`l${i}.httpPath`] = "lbProxy.errors.path";
      }
    }
    if (!proxy && (row.http || row.tls || health?.http_path)) {
      errors["proxy.rules"] = "lbProxy.errors.needsProxy";
    }
    if (row.http && row.rules.length > MAX_RULES) {
      errors[`l${i}.rules`] = "lbProxy.errors.rules";
    }
    if (row.tls && row.certificates.length === 0) {
      errors[`l${i}.certificates`] = "lbProxy.errors.noCertificate";
    } else if (row.tls && row.certificates.length > MAX_CERTIFICATES) {
      errors[`l${i}.certificates`] = "lbProxy.errors.certificates";
    }
    const redirect = row.http && row.redirect;
    if (redirect && (row.tls || row.rules.length > 0 || row.members.length > 0)) {
      errors[`l${i}.redirect`] = "lbProxy.errors.redirectAlone";
    } else if (redirect && !rows.some((o) => o.tls && o.port.trim() === "443")) {
      errors[`l${i}.redirect`] = "lbProxy.errors.redirectNeedsTls";
    }
    const out = checkMembers(row.members, `l${i}`, errors);
    return {
      protocol: row.protocol,
      port: port ?? 0,
      ...(out.length > 0 && { members: out }),
      ...(health && { health }),
      ...(row.http && {
        http: {
          rules: row.rules.map((r, k) => checkRule(r, `l${i}.r${k}`, errors)),
          ...(redirect && { redirect_https: true }),
        },
      }),
      ...(row.tls && {
        tls: {
          certificates: row.certificates.map(certRef),
          min_version: row.tls13 ? "1.3" : "1.2",
        },
      }),
    };
  });
  return { errors, listeners };
}
