import { NextResponse, type NextRequest } from "next/server";
import { isPublicEntry } from "./lib/public-entry";
const brandAssets = new Set([
  "/icon.svg",
  "/apple-icon.png",
  "/manifest.webmanifest",
  "/opengraph-image.png",
  "/icons/bigit-192.png",
  "/icons/bigit-512.png",
  "/icons/bigit-maskable.png",
]);

export function middleware(request: NextRequest) {
  const { pathname } = request.nextUrl;
  const needsLogin =
    !brandAssets.has(pathname) &&
    !isPublicEntry(pathname) &&
    !request.cookies.has("__Host-bigit_session");
  const nonce = btoa(
    String.fromCharCode(...crypto.getRandomValues(new Uint8Array(18))),
  );
  // The projects' sites, each on its own host below the preview host (AI chat).
  const preview = process.env.BIGIT__PREVIEW__HOST;
  const scheme = process.env.BIGIT__EXTERNAL_URL?.startsWith("http://")
    ? "http://"
    : "https://";
  const frames = preview
    ? " frame-src 'self' " + scheme + "*." + preview + ";"
    : "";
  const policy =
    "default-src 'self'; script-src 'self' 'nonce-" +
    nonce +
    "' 'strict-dynamic'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self';" +
    frames +
    " frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'";
  const headers = new Headers(request.headers);
  headers.set("x-nonce", nonce);
  headers.set("Content-Security-Policy", policy);
  const login = new URL(
    "/login",
    process.env.BIGIT__EXTERNAL_URL || request.url,
  );
  login.searchParams.set("next", pathname);
  const response = needsLogin
    ? NextResponse.redirect(login)
    : NextResponse.next({ request: { headers } });
  response.headers.set("Content-Security-Policy", policy);
  response.headers.set(
    "Strict-Transport-Security",
    "max-age=63072000; includeSubDomains; preload",
  );
  response.headers.set(
    "Permissions-Policy",
    "camera=(), microphone=(), geolocation=()",
  );
  response.headers.set("X-Content-Type-Options", "nosniff");
  response.headers.set("Cross-Origin-Opener-Policy", "same-origin");
  response.headers.set(
    "Referrer-Policy",
    pathname.startsWith("/invite/")
      ? "no-referrer"
      : "strict-origin-when-cross-origin",
  );
  response.headers.set("Cache-Control", "private, no-store");
  response.headers.set("Accept-CH", "Sec-CH-Prefers-Color-Scheme");
  if (pathname === "/manifest.webmanifest") {
    response.headers.append("Vary", "Sec-CH-Prefers-Color-Scheme");
  }
  return response;
}
export const config = {
  matcher: ["/((?!api/|_next/static|_next/image|favicon.ico).*)"],
};
