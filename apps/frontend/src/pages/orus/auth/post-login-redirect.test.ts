import { afterEach, describe, expect, it } from "vitest";
import { consumePostLoginRedirect } from "./post-login-redirect";

afterEach(() => sessionStorage.clear());

describe("post-login redirect", () => {
  it("defaults to the dashboard", () => {
    expect(consumePostLoginRedirect()).toBe("/dashboard");
  });

  it("resumes a pending consent once", () => {
    sessionStorage.setItem("orus.returnTo", "/oauth/authorize?client_id=client");
    expect(consumePostLoginRedirect()).toBe("/oauth/authorize?client_id=client");
    expect(consumePostLoginRedirect()).toBe("/dashboard");
  });
});
