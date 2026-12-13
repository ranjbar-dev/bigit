import {defineConfig} from "@playwright/test";
export default defineConfig({
 use:{baseURL:process.env.WEB_URL??"http://127.0.0.1:3000",channel:process.env.BROWSER_CHANNEL},
 retries:0
});
