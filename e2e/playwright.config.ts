import { defineConfig } from "@playwright/test";
export default defineConfig({
  globalSetup: "./global-setup.ts",
  use: {
    baseURL: process.env.WEB_URL ?? "http://localhost:3000",
    channel: process.env.BROWSER_CHANNEL,
    // WEB_PROXY=http://127.0.0.1:<port> sends the browser through a local proxy
    // (for testing a locally built web app behind the dev stack's origin).
    launchOptions: process.env.WEB_PROXY
      ? {
          args: [
            "--proxy-server=" + process.env.WEB_PROXY,
            "--proxy-bypass-list=<-loopback>",
          ],
        }
      : {},
  },
  // Automatic page snapshots on failures can include one-time setup credentials.
  preserveOutput: "never",
  retries: 0,
});
