import { defineConfig } from "@playwright/test";
export default defineConfig({
  use: {
    baseURL: process.env.WEB_URL ?? "http://localhost:3000",
    channel: process.env.BROWSER_CHANNEL,
  },
  // Automatic page snapshots on failures can include one-time setup credentials.
  preserveOutput: "never",
  retries: 0,
});
