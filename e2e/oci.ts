import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { expect } from "@playwright/test";
import { confidential } from "./account";

/**
 * A minimal OCI distribution client for the dev registry listener on
 * 127.0.0.1:5000 (plain HTTP on loopback), with Docker token auth.
 */
export const REGISTRY = "http://127.0.0.1:5000";

export const sha256 = (data: Buffer) =>
  "sha256:" + createHash("sha256").update(data).digest("hex");

/** A bearer token for `repository` from the registry's token realm. */
export async function registryToken(
  repository: string,
  username: string,
  secret: string,
  actions = "pull,push",
) {
  const challenge = await fetch(REGISTRY + "/v2/");
  expect(challenge.status).toBe(401);
  const header = challenge.headers.get("www-authenticate") ?? "";
  const realm = /realm="([^"]+)"/.exec(header)?.[1];
  const service = /service="([^"]+)"/.exec(header)?.[1];
  expect(realm && service, "Bearer challenge").toBeTruthy();
  const url = new URL(realm ?? "");
  url.searchParams.set("service", service ?? "");
  url.searchParams.set("scope", "repository:" + repository + ":" + actions);
  return confidential("Registry token", async () => {
    const response = await fetch(url, {
      headers: {
        Authorization:
          "Basic " + Buffer.from(username + ":" + secret).toString("base64"),
      },
    });
    expect(response.status).toBe(200);
    const body = (await response.json()) as { token: string };
    return "Bearer " + body.token;
  });
}

export async function pushBlob(repository: string, auth: string, data: Buffer) {
  const digest = sha256(data);
  const start = await fetch(REGISTRY + "/v2/" + repository + "/blobs/uploads/", {
    method: "POST",
    headers: { Authorization: auth },
  });
  expect(start.status, "start blob upload").toBe(202);
  const location = new URL(start.headers.get("location") ?? "", REGISTRY);
  location.searchParams.set("digest", digest);
  const put = await fetch(location, {
    method: "PUT",
    headers: { Authorization: auth, "Content-Type": "application/octet-stream" },
    body: new Uint8Array(data),
  });
  expect(put.status, "finish blob upload").toBe(201);
  return { digest, size: data.length };
}

export async function putManifest(
  repository: string,
  auth: string,
  reference: string,
  manifest: object,
) {
  const body = Buffer.from(JSON.stringify(manifest));
  const put = await fetch(REGISTRY + "/v2/" + repository + "/manifests/" + reference, {
    method: "PUT",
    headers: {
      Authorization: auth,
      "Content-Type": "application/vnd.oci.image.manifest.v1+json",
    },
    body: new Uint8Array(body),
  });
  expect(put.status, "manifest upload").toBe(201);
  return sha256(body);
}

/** An ECDSA P-256 key pair, like `cosign generate-key-pair` makes. */
export function cosignKeys() {
  const { publicKey, privateKey } = generateKeyPairSync("ec", {
    namedCurve: "P-256",
  });
  return {
    publicPem: publicKey.export({ type: "spki", format: "pem" }).toString(),
    privateKey,
  };
}

/**
 * Pushes what `cosign sign --key` stores for `digest` with the legacy tag
 * scheme (`sha256-<hex>.sig`): a simple-signing payload layer whose
 * annotation carries the DER ECDSA signature.
 */
export async function cosignSign(
  repository: string,
  auth: string,
  reference: string,
  digest: string,
  privateKey: ReturnType<typeof cosignKeys>["privateKey"],
) {
  const payload = Buffer.from(
    JSON.stringify({
      critical: {
        identity: { "docker-reference": reference },
        image: { "docker-manifest-digest": digest },
        type: "cosign container image signature",
      },
      optional: null,
    }),
  );
  const signature = sign("sha256", payload, privateKey).toString("base64");
  const layer = await pushBlob(repository, auth, payload);
  const config = await pushBlob(
    repository,
    auth,
    Buffer.from(
      JSON.stringify({
        architecture: "",
        os: "",
        config: {},
        rootfs: { type: "layers", diff_ids: [layer.digest] },
      }),
    ),
  );
  return putManifest(repository, auth, digest.replace(":", "-") + ".sig", {
    schemaVersion: 2,
    mediaType: "application/vnd.oci.image.manifest.v1+json",
    config: {
      mediaType: "application/vnd.oci.image.config.v1+json",
      digest: config.digest,
      size: config.size,
    },
    layers: [
      {
        mediaType: "application/vnd.dev.cosign.simplesigning.v1+json",
        digest: layer.digest,
        size: layer.size,
        annotations: { "dev.cosignproject.cosign/signature": signature },
      },
    ],
  });
}
