export function isPublicEntry(pathname: string) {
  return (
    pathname === "/-/ssh-help" ||
    pathname === "/password/reset" ||
    pathname === "/login" ||
    pathname === "/login/2fa" ||
    pathname.startsWith("/invite/")
  );
}
