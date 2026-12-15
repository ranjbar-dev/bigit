import type { MetadataRoute } from "next";

import { headers } from "next/headers";

export default async function manifest(): Promise<MetadataRoute.Manifest> {
  const scheme = (await headers()).get("Sec-CH-Prefers-Color-Scheme");
  const canvas = scheme === "dark" ? "#09090b" : "#fafafa";
  return {
    name: "BiGit",
    short_name: "BiGit",
    start_url: "/",
    display: "standalone",
    theme_color: canvas,
    background_color: canvas,
    icons: [
      { src: "/icons/bigit-192.png", sizes: "192x192", type: "image/png" },
      { src: "/icons/bigit-512.png", sizes: "512x512", type: "image/png" },
      {
        src: "/icons/bigit-maskable.png",
        sizes: "512x512",
        type: "image/png",
        purpose: "maskable",
      },
    ],
  };
}
