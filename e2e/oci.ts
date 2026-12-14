import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { gzipSync } from "node:zlib";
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

/** A ustar archive with one file. */
export function tarFile(name: string, data: Buffer) {
  const header = Buffer.alloc(512);
  header.write(name, 0, 100, "utf8");
  header.write("0000644\0", 100, "ascii");
  header.write("0000000\0", 108, "ascii");
  header.write("0000000\0", 116, "ascii");
  header.write(data.length.toString(8).padStart(11, "0") + "\0", 124, "ascii");
  header.write("00000000000\0", 136, "ascii");
  header.write("        ", 148, "ascii");
  header.write("0", 156, "ascii");
  header.write("ustar\0" + "00", 257, "ascii");
  let sum = 0;
  for (const byte of header) sum += byte;
  header.write(sum.toString(8).padStart(6, "0") + "\0 ", 148, "ascii");
  const padded = Buffer.alloc(Math.ceil(data.length / 512) * 512);
  data.copy(padded);
  return Buffer.concat([header, padded, Buffer.alloc(1024)]);
}

/** Pushes a one-layer linux/amd64 image holding `file`; returns the manifest digest. */
export async function pushImage(
  repository: string,
  auth: string,
  tag: string,
  file: { name: string; data: Buffer },
) {
  const tar = tarFile(file.name, file.data);
  const layer = await pushBlob(repository, auth, gzipSync(tar));
  const config = await pushBlob(
    repository,
    auth,
    Buffer.from(
      JSON.stringify({
        architecture: "amd64",
        os: "linux",
        created: new Date().toISOString(),
        config: {},
        rootfs: { type: "layers", diff_ids: [sha256(tar)] },
        history: [{ created_by: "e2e" }],
      }),
    ),
  );
  return putManifest(repository, auth, tag, {
    schemaVersion: 2,
    mediaType: "application/vnd.oci.image.manifest.v1+json",
    config: {
      mediaType: "application/vnd.oci.image.config.v1+json",
      digest: config.digest,
      size: config.size,
    },
    layers: [
      {
        mediaType: "application/vnd.oci.image.layer.v1.tar+gzip",
        digest: layer.digest,
        size: layer.size,
      },
    ],
  });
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
