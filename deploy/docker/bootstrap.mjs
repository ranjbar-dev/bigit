import { createPrivateKey, generateKeyPairSync, randomBytes } from "node:crypto";
import { chownSync, existsSync, readFileSync, writeFileSync } from "node:fs";

// Root owns these volumes. Only the designated service group can read each file.
function provision(path, value, group) {
  if (!existsSync(path)) {
    writeFileSync(path, value, { flag: "wx", mode: 0o440 });
  }
  chownSync(path, 0, group);
}

provision("/keys/master", randomBytes(32), 10001);
if (readFileSync("/keys/master").length !== 32) throw new Error("invalid master key");

// Registry token signing key (ES256, PKCS#8), as `bigit admin init` makes for production.
if (!existsSync("/keys/jwt_signing_key.pem")) {
  const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  provision("/keys/jwt_signing_key.pem", privateKey.export({ type: "pkcs8", format: "pem" }), 10001);
}
chownSync("/keys/jwt_signing_key.pem", 0, 10001);
const jwt = createPrivateKey(readFileSync("/keys/jwt_signing_key.pem"));
if (jwt.asymmetricKeyDetails?.namedCurve !== "prime256v1") throw new Error("invalid registry key");

for (const role of ["owner", "app"]) {
  const dir = "/" + role + "-secret/";
  const password = dir + "password";
  provision(password, randomBytes(32).toString("hex"), 70); // postgres:16-alpine
  const key = readFileSync(password, "utf8");
  if (!/^[0-9a-f]{64}$/.test(key)) throw new Error("invalid database secret");
  const url = "postgres://bigit_" + role + ":" + key + "@postgres/bigit";
  provision(dir + "url", url, 10001);
  if (readFileSync(dir + "url", "utf8") !== url) {
    throw new Error("inconsistent database credentials");
  }
}
