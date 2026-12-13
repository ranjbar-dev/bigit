import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import openapiTS, { astToString } from "openapi-typescript";
const schema = JSON.parse(
  execFileSync(
    "cargo",
    ["run", "--locked", "--quiet", "-p", "bigit-server", "--", "openapi"],
    { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
  ),
);
writeFileSync("openapi.json", JSON.stringify(schema, null, 2) + "\n");
writeFileSync("src/lib/api/schema.ts", astToString(await openapiTS(schema)));
