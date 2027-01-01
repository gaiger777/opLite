// 흐름 그림(계획 198): 칸 → 화살표 → 칸으로 그리는 도움말 그림의 자료. 새 메뉴의 그림은 여기에 몇 줄 더하고, 글은
// `help/i18n`의 `helpInfo.diagram.<그림>`에 칸 이름으로 적는다(`<칸>`, 있으면 `<칸>Sub`, `alt`, `note`).
import {
  Activity,
  AppWindow,
  Archive,
  BadgeCheck,
  Bell,
  Blocks,
  Box,
  Boxes,
  Building2,
  CalendarClock,
  Camera,
  ChartLine,
  CircleCheck,
  CircleX,
  ClipboardCheck,
  Cloud,
  Container,
  Copy,
  Cpu,
  Database,
  Disc,
  Eye,
  FileArchive,
  FileSpreadsheet,
  FileText,
  Fingerprint,
  FlaskConical,
  Folder,
  FolderOpen,
  Gauge,
  GitCompare,
  Globe,
  Grid2x2,
  HardDrive,
  History,
  KeyRound,
  LayoutDashboard,
  LifeBuoy,
  Lightbulb,
  ListChecks,
  Loader,
  Lock,
  LogIn,
  type LucideIcon,
  Mail,
  MessageSquare,
  Monitor,
  MousePointerClick,
  Move,
  Network,
  NotebookText,
  Orbit,
  Package,
  Pencil,
  Play,
  Power,
  RefreshCw,
  RotateCcw,
  ScrollText,
  Search,
  Send,
  Server,
  ServerCrash,
  Settings,
  Share2,
  Shield,
  ShieldCheck,
  SlidersHorizontal,
  Smartphone,
  Sparkles,
  Split,
  Square,
  SquareTerminal,
  Table,
  TrendingUp,
  Undo2,
  Upload,
  User,
  Users,
  Vault,
  Webhook,
  Wrench,
} from "lucide-react";

export type FlowTone = "plain" | "brand" | "ok" | "warn" | "bad";

/** 칸 하나: 문구 키, 아이콘, 색(없으면 보통) */
export type FlowBox = readonly [id: string, icon: LucideIcon, tone?: FlowTone];

/** 왼쪽부터 차례로: 배열은 세로로 쌓은 칸들, 글자는 그 자리 화살표에 적을 문구 키(없으면 화살표만) */
export type Flow = readonly (readonly FlowBox[] | string)[];

export const FLOWS = {
  snapshotSchedule: [
    [["vm", Monitor]],
    "schedule",
    [["snapshots", Camera, "brand"]],
    [
      ["keep", History, "ok"],
      ["old", CircleX],
    ],
    [["revert", RotateCcw]],
  ],
  recoveryProof: [
    [["backup", Vault]],
    "schedule",
    [["isolated", FlaskConical, "brand"]],
    [
      ["passed", CircleCheck, "ok"],
      ["failed", Bell, "warn"],
    ],
    [["report", ClipboardCheck]],
  ],
  ransomwareResponse: [
    [
      ["writes", HardDrive],
      ["decoys", FileText],
    ],
    "suspected",
    [["incident", Bell, "warn"]],
    [
      ["lock", Lock, "ok"],
      ["isolate", Shield, "bad"],
    ],
    [["restore", RotateCcw, "brand"]],
  ],
  drReplication: [
    [["vm", Monitor]],
    "changed",
    [["points", History, "brand"]],
    [
      ["test", FlaskConical],
      ["failover", Power, "ok"],
    ],
  ],
  migrateIn: [
    [
      ["vmware", Cloud],
      ["ova", FileArchive],
      ["disk", HardDrive],
      ["cluster", Orbit],
    ],
    [["convert", RefreshCw, "brand"]],
    [["vm", Monitor, "ok"]],
  ],
  migrationSource: [
    [["vcenter", Cloud]],
    [["source", KeyRound, "brand"]],
    [["wizard", ListChecks]],
  ],
  vmExport: [
    [["vm", Monitor]],
    "convert",
    [["ova", FileArchive, "brand"]],
    "download",
    [
      ["vmware", Cloud],
      ["vbox", Box],
    ],
  ],
  alertFlow: [
    [["rule", SlidersHorizontal]],
    "holds",
    [["alert", Bell, "bad"]],
    "send",
    [
      ["mail", Mail],
      ["chat", MessageSquare],
    ],
  ],
  remediation: [
    [["alert", Bell, "bad"]],
    [["investigate", Sparkles, "brand"]],
    "proposes",
    [["approve", ShieldCheck, "warn"]],
    [["run", Play]],
    [["check", ClipboardCheck, "ok"]],
  ],
  notifyTarget: [
    [["alert", Bell]],
    [["target", Send, "brand"]],
    [
      ["mail", Mail],
      ["slack", MessageSquare],
      ["hook", Webhook],
    ],
  ],
  imageLibrary: [
    [
      ["distro", Globe],
      ["upload", Upload],
    ],
    [["image", Disc, "brand"]],
    [
      ["vm", Monitor],
      ["template", Copy],
    ],
  ],
  templateClone: [
    [["template", Copy, "brand"]],
    "deploy",
    [
      ["vm1", Monitor],
      ["vm2", Monitor],
      ["vm3", Monitor],
    ],
  ],
  folderTree: [
    [["team", Users]],
    "grant",
    [["space", Folder, "brand"]],
    "inherit",
    [
      ["vm", Monitor],
      ["net", Network],
      ["pool", Database],
    ],
  ],
  vmBasics: [
    [
      ["image", Disc],
      ["pool", Database],
      ["net", Network],
    ],
    [["vm", Monitor, "brand"]],
    [
      ["console", SquareTerminal],
      ["snapshot", Camera],
      ["backup", Archive],
    ],
  ],
  sharedFolder: [
    [["pool", Database]],
    [["folder", FolderOpen, "brand"]],
    "attach",
    [
      ["vm1", Monitor],
      ["vm2", Monitor],
    ],
  ],
  s3Bucket: [
    [
      ["app", AppWindow],
      ["backup", Archive],
    ],
    "key",
    [["gateway", Globe]],
    [["bucket", Container, "brand"]],
    [["ceph", Database]],
  ],
  auditTrail: [
    [
      ["user", User],
      ["token", KeyRound],
    ],
    "request",
    [["cluster", Server]],
    "record",
    [["log", ScrollText, "brand"]],
  ],
  taskLife: [
    [["request", MousePointerClick]],
    [["run", Loader, "brand"]],
    [
      ["done", CircleCheck, "ok"],
      ["failed", CircleX, "bad"],
    ],
  ],
  historyRestore: [
    [["change", Pencil]],
    [["record", History, "brand"]],
    [
      ["compare", GitCompare],
      ["restore", Undo2],
    ],
  ],
  capacityForecast: [
    [["usage", ChartLine]],
    [["forecast", TrendingUp, "brand"]],
    [
      ["when", CalendarClock],
      ["ha", ShieldCheck],
      ["sim", FlaskConical],
    ],
  ],
  failurePreview: [
    [["fault", ServerCrash, "bad"]],
    [["rules", ListChecks, "brand"]],
    [["timeline", CalendarClock]],
  ],
  usageMeter: [
    [["vm", Monitor]],
    "hourly",
    [["ledger", NotebookText, "brand"]],
    [
      ["folder", Folder],
      ["csv", FileSpreadsheet],
    ],
  ],
  k8sMap: [
    [
      ["node", Boxes],
      ["pv", Package],
      ["svc", Share2],
    ],
    "runs",
    [
      ["vm", Monitor, "brand"],
      ["volume", HardDrive, "brand"],
      ["lb", Split, "brand"],
    ],
  ],
  twoFactor: [
    [["password", KeyRound]],
    [
      ["app", Smartphone, "brand"],
      ["passkey", Fingerprint, "brand"],
    ],
    [["login", LogIn, "ok"]],
  ],
  twoFactorPolicy: [
    [["policy", ShieldCheck, "brand"]],
    "applies",
    [
      ["role", Shield],
      ["realm", Building2],
    ],
    [["setup", Smartphone]],
  ],
  realmLogin: [
    [["user", User]],
    "login",
    [["realm", Building2, "brand"]],
    "groups",
    [["role", Shield]],
  ],
  userRole: [
    [["user", User, "brand"]],
    "role",
    [
      ["admin", ShieldCheck],
      ["operator", Wrench],
      ["viewer", Eye],
    ],
  ],
  groupMembers: [
    [
      ["local", User],
      ["directory", Building2],
    ],
    [["group", Users, "brand"]],
    [["grant", Shield]],
  ],
  roleSet: [
    [
      ["power", Power],
      ["snapshot", Camera],
      ["console", SquareTerminal],
    ],
    [["role", Shield, "brand"]],
    [["who", Users]],
  ],
  tokenUse: [
    [
      ["script", SquareTerminal],
      ["terraform", Blocks],
      ["prometheus", ChartLine],
    ],
    [["token", KeyRound, "brand"]],
    [["api", Server]],
  ],
  certIssue: [[["ca", Building2]], "issue", [["cert", BadgeCheck, "brand"]], [["nodes", Server]]],
  licenseKey: [
    [["key", KeyRound]],
    "register",
    [["cluster", Server, "brand"]],
    [
      ["updates", Package],
      ["support", LifeBuoy],
    ],
  ],
  settingsApply: [
    [["change", SlidersHorizontal]],
    "save",
    [["cluster", Database, "brand"]],
    [
      ["n1", Server],
      ["n2", Server],
      ["n3", Server],
    ],
  ],
  flowWatch: [
    [["vm", Monitor]],
    "connect",
    [["record", Activity, "brand"]],
    [
      ["view", Table],
      ["suggest", Lightbulb],
    ],
  ],
  flowSuggest: [
    [["flows", Activity]],
    [["suggest", Lightbulb, "brand"]],
    [["log", Eye, "warn"]],
    [["enforce", ShieldCheck, "ok"]],
  ],
  activityFlow: [
    [
      ["task", ListChecks],
      ["change", History],
      ["request", ScrollText],
    ],
    [["timeline", Activity, "brand"]],
    [["detail", Search]],
  ],
  fleetHub: [
    [
      ["a", Server],
      ["b", Server],
      ["c", Server],
    ],
    "collect",
    [["hub", Globe, "brand"]],
    [["open", LayoutDashboard]],
  ],
  fleetSearch: [
    [["word", Search]],
    [["inventory", Database, "brand"]],
    [
      ["vm", Monitor],
      ["node", Server],
      ["net", Network],
    ],
  ],
  fleetMove: [
    [["from", Monitor]],
    [["check", ListChecks, "brand"]],
    "copy",
    [["to", Monitor, "ok"]],
  ],
  gpuShare: [
    [["gpu", Cpu]],
    "pool",
    [
      ["whole", Square, "brand"],
      ["split", Grid2x2, "brand"],
    ],
    [["vm", Monitor]],
  ],
  nodeGroup: [
    [
      ["n1", Server],
      ["n2", Server],
    ],
    [["group", Boxes, "brand"]],
    [
      ["rule", Move],
      ["ha", ShieldCheck],
      ["pool", Cpu],
    ],
  ],
  baselineCheck: [
    [
      ["setting", SlidersHorizontal],
      ["node", Server],
      ["vm", Monitor],
    ],
    "compare",
    [["baseline", ClipboardCheck, "brand"]],
    [
      ["met", CircleCheck, "ok"],
      ["fix", Wrench, "warn"],
    ],
  ],
  aiFlow: [
    [["question", MessageSquare]],
    [["model", Sparkles, "brand"]],
    [
      ["answer", FileText],
      ["change", ListChecks],
    ],
  ],
  diskKey: [
    [["provider", KeyRound]],
    "wrap",
    [["key", Lock, "brand"]],
    "encrypt",
    [["disk", HardDrive]],
  ],
  dashboard: [
    [
      ["node", Server],
      ["vm", Monitor],
      ["alert", Bell],
    ],
    "live",
    [["board", LayoutDashboard, "brand"]],
    [["open", MousePointerClick]],
  ],
  rollingUpgrade: [
    [["drain", Move]],
    [["upgrade", Package, "brand"]],
    [["check", CircleCheck, "ok"]],
    [["next", Server]],
  ],
  osPatch: [
    [
      ["repo", Globe],
      ["file", Disc],
    ],
    [["check", ListChecks]],
    [["prepare", Move, "brand"]],
    [["install", Package, "brand"]],
    [["reboot", RefreshCw, "ok"]],
  ],
  stateBackup: [
    [["state", Settings]],
    "encrypt",
    [["store", Archive, "brand"]],
    "key",
    [["restore", RotateCcw, "ok"]],
  ],
  overcommit: [
    [["physical", Cpu]],
    "ratio",
    [["limit", Gauge, "brand"]],
    [
      ["vm1", Monitor],
      ["vm2", Monitor],
    ],
  ],
  hardening: [
    [
      ["login", SquareTerminal],
      ["tamper", ServerCrash],
      ["leak", KeyRound],
    ],
    "stop",
    [
      ["lockdown", Lock, "brand"],
      ["trust", ShieldCheck, "brand"],
      ["secrets", Vault, "brand"],
    ],
  ],
} as const satisfies Record<string, Flow>;

export type FlowId = keyof typeof FLOWS;
