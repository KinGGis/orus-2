import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const hosts = [
  "orus.dualforcecapital.com",
  "orus-2.vercel.app",
  "orus-2-rgisweb3-gmailcoms-projects.vercel.app",
  "orus-2-git-main-rgisweb3-gmailcoms-projects.vercel.app",
];

for (const path of ["vercel.json", "apps/frontend/vercel.json"]) {
  const { rewrites } = JSON.parse(readFileSync(path, "utf8"));
  for (const prefix of ["api", "docs"]) {
    test(`${path} routes ${prefix} by domain`, () => {
      const routes = rewrites.filter((rule) => rule.source === `/${prefix}/:path*`);
      assert.equal(routes.length, hosts.length + 1);
      for (const [index, host] of hosts.entries()) {
        assert.deepEqual(routes[index].has, [{ type: "host", value: host }]);
        assert.equal(routes[index].destination, `https://orus-2.onrender.com/${prefix}/:path*`);
      }
      assert.equal(routes.at(-1).has, undefined);
      assert.equal(routes.at(-1).destination, `https://orus-2-1.onrender.com/${prefix}/:path*`);
    });
  }
}
