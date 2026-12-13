import "@fontsource-variable/inter";
import "@fontsource-variable/jetbrains-mono";
import "./globals.css";
import { headers } from "next/headers";
import { ThemeProvider } from "next-themes";
import { Shell } from "@/features/shell/shell";
export const metadata = {
  title: "BiGit · Sign in",
  robots: { index: false, follow: false },
};
export default async function Layout({
  children,
}: {
  children: React.ReactNode;
}) {
  const nonce = (await headers()).get("x-nonce") ?? undefined;
  return (
    <html lang="en" suppressHydrationWarning>
      <body className="bg-zinc-50 font-sans text-sm text-zinc-950 antialiased dark:bg-zinc-950 dark:text-zinc-50">
        <ThemeProvider attribute="class" defaultTheme="system" nonce={nonce}>
          <Shell>{children}</Shell>
        </ThemeProvider>
      </body>
    </html>
  );
}
