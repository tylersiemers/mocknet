import type { NextConfig } from "next";
import { PHASE_DEVELOPMENT_SERVER } from "next/constants";

const shared: NextConfig = {
  // The repository has its own instructions.
  agentRules: false,
  experimental: { agentUpgrade: false },
  trailingSlash: true,
  turbopack: {
    root: __dirname,
    rules: {
      "*.css": { loaders: ["@tailwindcss/turbopack"], as: "*.css" },
    },
  },
};

export default function config(phase: string): NextConfig {
  if (phase === PHASE_DEVELOPMENT_SERVER) {
    const server = process.env.MOCKNET_API ?? "http://127.0.0.1:8080";
    return {
      ...shared,
      // Live events must not wait in a compression buffer.
      compress: false,
      skipTrailingSlashRedirect: true,
      rewrites: async () => [
        { source: "/api/:path*", destination: `${server}/api/:path*` },
      ],
    };
  }
  // Plain files, which the MockNet server serves next to its API.
  return { ...shared, output: "export" };
}
