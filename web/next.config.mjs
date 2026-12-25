// Export statique : `npm run build` produit `out/`, que neo-server sert lui-même
// (même origine que l'API et le WebSocket, rien d'autre à exposer sur le tailnet).
//
// Développement (`npm run dev`) : NEO_DEV_TARGET=https://<vps>.<tailnet>.ts.net fait relayer
// /api et /auth vers le serveur ; le WebSocket ne passe pas par les rewrites de Next, donc
// NEXT_PUBLIC_NEO_WS_ORIGIN=wss://<vps>.<tailnet>.ts.net le joint directement.
const dev = process.env.NODE_ENV !== "production";
const target = process.env.NEO_DEV_TARGET;

/** @type {import('next').NextConfig} */
const config = {
  ...(dev ? {} : { output: "export", trailingSlash: true }),
  // scripts/build.mjs construit la page deux fois (français, anglais) : même identifiant de build, pour que les
  // scripts (identiques) servent les deux ; l'anglais s'écrit à part puis rejoint out/_en/.
  ...(process.env.NEO_DIST_DIR ? { distDir: process.env.NEO_DIST_DIR } : {}),
  ...(process.env.NEO_BUILD_ID ? { generateBuildId: async () => process.env.NEO_BUILD_ID } : {}),
  reactStrictMode: true,
  poweredByHeader: false,
  images: { unoptimized: true },
  ...(dev && target
    ? {
        async rewrites() {
          return [
            { source: "/api/:path*", destination: `${target}/api/:path*` },
            { source: "/auth/:path*", destination: `${target}/auth/:path*` },
          ];
        },
      }
    : {}),
};

export default config;
