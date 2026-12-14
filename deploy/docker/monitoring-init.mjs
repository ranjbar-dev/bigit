// Development only (Compose profile `monitoring`): creates the Grafana administrator
// password in the `monitoring` volume once, readable only by Grafana's user (UID 10001).
import { randomBytes } from "node:crypto";
import { chownSync, existsSync, writeFileSync } from "node:fs";

const path = "/monitoring/grafana_admin_password";
if (!existsSync(path)) {
  writeFileSync(path, randomBytes(24).toString("base64url"), { flag: "wx", mode: 0o400 });
}
chownSync(path, 10001, 10001);
