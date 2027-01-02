import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { test } from "node:test";

for (const configFile of ["./vercel.mjs", "./apps/frontend/vercel.mjs"]) {
  for (const [environment, backend] of [
    ["production", "https://orus-2.onrender.com"],
    ["preview", "https://orus-2-1.onrender.com"],
    ["development", "https://orus-2-1.onrender.com"],
  ]) {
    test(`${configFile} routes ${environment} to the correct backend`, () => {
      const output = execFileSync(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          `import { config } from '${configFile}'; console.log(JSON.stringify(config.rewrites))`,
        ],
        { env: { ...process.env, VERCEL_ENV: environment }, encoding: "utf8" },
      );
      assert.deepEqual(JSON.parse(output), [
        { source: "/api/:path*", destination: `${backend}/api/:path*` },
        { source: "/docs/:path*", destination: `${backend}/docs/:path*` },
        { source: "/((?!api/|docs/).*)", destination: "/index.html" },
      ]);
    });
  }

  test(`${configFile} rejects an unknown deployment environment`, () => {
    const result = spawnSync(
      process.execPath,
      ["--input-type=module", "-e", `import '${configFile}'`],
      {
        env: { ...process.env, VERCEL_ENV: "unknown" },
        encoding: "utf8",
      },
    );
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /VERCEL_ENV must identify the deployment environment/);
  });
}
