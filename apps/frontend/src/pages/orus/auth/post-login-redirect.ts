export function consumePostLoginRedirect(): string {
  const returnTo = sessionStorage.getItem("orus.returnTo");
  sessionStorage.removeItem("orus.returnTo");
  return returnTo ?? "/dashboard";
}
