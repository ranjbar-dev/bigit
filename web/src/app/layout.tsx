import "@fontsource-variable/inter";
import "@fontsource-variable/jetbrains-mono";
import "./globals.css";
import { headers } from "next/headers";
import { ThemeProvider } from "next-themes";
import { Shell } from "@/features/shell/shell";
import { serverTheme } from "@/lib/api/server";
export const viewport = {
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#fafafa" },
    { media: "(prefers-color-scheme: dark)", color: "#09090b" },
  ],
};
export const metadata = {
  metadataBase: new URL(
    process.env.BIGIT__EXTERNAL_URL || "http://localhost:3000",
  ),
  title: "BiGit",
  robots: { index: false, follow: false },
};
export default async function Layout({
  children,
}: {
  children: React.ReactNode;
}) {
  const nonce = (await headers()).get("x-nonce") ?? undefined;
  // The stored profile theme is the default for devices without a local
  // choice, so the first paint matches the account on any device.
  const theme = await serverTheme();
  return (
    <html lang="en" suppressHydrationWarning>
      <body className="bg-zinc-50 font-sans text-sm text-zinc-950 antialiased dark:bg-zinc-950 dark:text-zinc-50">
        <ThemeProvider attribute="class" defaultTheme={theme} nonce={nonce}>
          <Shell>{children}</Shell>
        </ThemeProvider>
      </body>
    </html>
  );
}
