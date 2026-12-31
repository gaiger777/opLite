import {
  folderLabel,
  folderPath,
  folderTree,
  membersOf,
  ROOT_ID,
  subtree,
} from "@/folders/folders";
import { folder, folderId, vm } from "@/test/fixtures";

const folders = [
  folder("teamA"),
  folder("prod", "vm", "teamA"),
  folder("dev", "vm", "teamA"),
  folder("teamB"),
  folder("lan", "network"),
];

it("builds one tree per kind, sorted, with paths", () => {
  const tree = folderTree(folders, "vm");
  expect(tree.folders.map((f) => f.spec.name)).toEqual(["dev", "prod", "teamA", "teamB"]);
  expect(tree.children.get(ROOT_ID)?.map((f) => f.spec.name)).toEqual(["teamA", "teamB"]);
  expect(tree.children.get(folderId("teamA"))?.map((f) => f.spec.name)).toEqual(["dev", "prod"]);
  expect(folderPath(tree, folderId("prod"))).toBe("/teamA/prod");
  expect(folderPath(tree, null)).toBe("/");
  // 화면에서는 어디서나 같은 이름으로 부른다
  expect(folderLabel((key) => key, tree, null)).toBe("folders.root");
  expect([...subtree(tree, folderId("teamA"))].sort()).toEqual(
    [folderId("teamA"), folderId("prod"), folderId("dev")].sort(),
  );
});

it("puts a folder whose parent cannot be seen at the top", () => {
  // 부모(teamA)를 볼 수 없는 사용자
  const tree = folderTree([folder("prod", "vm", "teamA")], "vm");
  expect(tree.children.get(ROOT_ID)?.map((f) => f.spec.name)).toEqual(["prod"]);
  expect(folderPath(tree, folderId("prod"))).toBe("/prod");
});

it("lists the members of a folder, with or without subfolders", () => {
  const tree = folderTree(folders, "vm");
  const at = (name: string, where?: string) =>
    vm(
      name,
      "stopped",
      where ? { spec: { ...vm(name, "stopped").spec, folder: folderId(where) } } : {},
    );
  const items = [at("web", "prod"), at("db", "teamA"), at("top"), at("hidden", "unknown")];
  const names = (list: typeof items) => list.map((v) => v.name);
  expect(names(membersOf(tree, items, folderId("teamA"), false))).toEqual(["db"]);
  expect(names(membersOf(tree, items, folderId("teamA"), true))).toEqual(["web", "db"]);
  // 볼 수 없는 폴더의 객체는 맨 위에 있는 것으로 보인다.
  expect(names(membersOf(tree, items, ROOT_ID, false))).toEqual(["top", "hidden"]);
  expect(names(membersOf(tree, items, ROOT_ID, true))).toHaveLength(4);
});

it("puts workspaces in every kind tree and only workspaces in the workspace tree", () => {
  // 계획 83: 공간은 모든 종류를 담는다 — VM 트리에서 공간 아래 VM 폴더의 경로가 이어진다.
  const all = [
    folder("team-a", "workspace"),
    folder("legacy", "vm", "team-a"),
    folder("lans", "network", "team-a"),
    folder("teamB"),
  ];
  const vms = folderTree(all, "vm");
  expect(vms.folders.map((f) => f.spec.name)).toEqual(["legacy", "team-a", "teamB"]);
  expect(folderPath(vms, folderId("legacy"))).toBe("/team-a/legacy");
  const nets = folderTree(all, "network");
  expect(nets.folders.map((f) => f.spec.name)).toEqual(["lans", "team-a"]);
  expect(folderTree(all, "workspace").folders.map((f) => f.spec.name)).toEqual(["team-a"]);
});
