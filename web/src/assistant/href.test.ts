import { safeHref } from "@/assistant/href";

it.each([
  ["/vms/web-1?tab=metrics&from=1&until=2", "/vms/web-1?tab=metrics&from=1&until=2"],
  ["/alerts?tab=history", "/alerts?tab=history"],
  ["/tasks/0198c0de", "/tasks/0198c0de"],
  ["/history/vm/web-1#r7", "/history/vm/web-1#r7"],
])("keeps the same-origin path %s", (href, want) => {
  expect(safeHref(href)).toBe(want);
});

it.each([
  "javascript:alert(1)",
  "JaVaScRiPt:alert(1)",
  "https://evil.example/vms",
  "//evil.example/vms",
  "/\\evil.example",
  "\\\\evil.example",
  "/vms/web 1",
  "/vms/\tweb",
  "/vms\n//evil.example",
  // 풀면 `//host`가 되는 경로(리뷰 2 I6)
  "/.//evil.example/x",
  "/a/..//evil.example",
  "/%2e//evil.example",
  "/vms//evil.example",
  "/%5cevil.example",
  "vms/web-1",
  "data:text/html,<script>1</script>",
  "/api/v1/vms",
  "/api",
  "",
  " /vms",
  `/${"a".repeat(3000)}`,
  null,
  undefined,
  42,
  { href: "/vms" },
])("rejects %j", (href) => {
  expect(safeHref(href)).toBeNull();
});
