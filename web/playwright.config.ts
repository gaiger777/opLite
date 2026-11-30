import { defineConfig, devices } from "@playwright/test";

// 실제 opld(QEMU)에 붙는 E2E. opld와 준비는 Rust 테스트가 한다:
// `pnpm -C web build && cargo test -p orbivisord --features web-it --test web`
if (!process.env.ORBIVISOR_URL) {
  throw new Error(
    "Set ORBIVISOR_URL to a running opld (run through `cargo test -p orbivisord --features web-it --test web`).",
  );
}

export default defineConfig({
  testDir: "e2e",
  // VM 시작과 강제 정지가 각각 1분까지 걸릴 수 있다.
  timeout: 600_000,
  expect: { timeout: 30_000 },
  retries: 0,
  workers: 1,
  reporter: [["list"]],
  use: {
    baseURL: process.env.ORBIVISOR_URL,
    // opld는 클러스터 CA가 서명한 인증서를 쓴다.
    ignoreHTTPSErrors: true,
    trace: "retain-on-failure",
    // 한 동작·이동이 못 끝나면 빨리 실패한다(테스트 한도 10분까지 매달리지 않게). VM 시작 같은 긴 기다림은 expect에
    // 따로 한도를 준다.
    actionTimeout: 30_000,
    navigationTimeout: 60_000,
    screenshot: "only-on-failure",
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"] } }],
});
