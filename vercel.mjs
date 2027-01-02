const environment = process.env.VERCEL_ENV;
if (!["production", "preview", "development"].includes(environment)) {
  throw new Error("VERCEL_ENV must identify the deployment environment");
}

const backend =
  environment === "production" ? "https://orus-2.onrender.com" : "https://orus-2-1.onrender.com";

export const config = {
  installCommand: "pnpm install --frozen-lockfile",
  buildCommand: "BUILD_TARGET=web pnpm --filter frontend exec vite build",
  outputDirectory: "dist",
  rewrites: [
    { source: "/api/:path*", destination: `${backend}/api/:path*` },
    { source: "/docs/:path*", destination: `${backend}/docs/:path*` },
    { source: "/((?!api/|docs/).*)", destination: "/index.html" },
  ],
};
