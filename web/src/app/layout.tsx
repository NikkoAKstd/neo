import { locale, tr } from "@/lib/i18n";
import type { Metadata, Viewport } from "next";
import type { ReactNode } from "react";
import { Shell } from "@/components/Shell";
import "./globals.css";

export const metadata: Metadata = {
  title: tr("Neo"),
  description: tr("Interface web de l'assistant Neo"),
  robots: { index: false, follow: false },
  icons: {
    icon: [{ url: "/icon.svg", type: "image/svg+xml" }],
    apple: [{ url: "/apple-touch-icon.png", sizes: "180x180", type: "image/png" }],
  },
  // « Ajouter à l'écran d'accueil » : sans manifeste, iOS ouvre le raccourci dans une vue Safari (barre d'adresse en
  // haut, boutons en bas). Avec lui, la page s'ouvre en application plein écran (display: standalone).
  manifest: "/manifest.webmanifest",
  appleWebApp: { capable: true, title: tr("Neo"), statusBarStyle: "black-translucent" },
  other: { "apple-mobile-web-app-capable": "yes" },
};

// viewportFit « cover » : sans lui, `env(safe-area-inset-*)` vaut 0 (encoche, barre d'accueil). Le clavier
// virtuel redimensionne la page (le champ de saisie reste visible au-dessus).
export const viewport: Viewport = { width: "device-width", initialScale: 1, colorScheme: "dark light", viewportFit: "cover", interactiveWidget: "resizes-content", themeColor: "#0c110e" };

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang={locale()} data-theme="dark" suppressHydrationWarning>
      <head>
        {/* Thème et densité posés avant le premier affichage (pas d'éclair clair). Sombre et normale par défaut. */}
        <script
          dangerouslySetInnerHTML={{
            __html:
              // D'abord les réglages d'avant le changement de nom (`hermes.*`), repris une fois sous `neo.*`.
              '["localStorage","sessionStorage"].forEach(function(n){try{var s=window[n];Object.keys(s).forEach(function(k){if(k.indexOf("hermes.")===0){var j="neo."+k.slice(7);if(s.getItem(j)===null)s.setItem(j,s.getItem(k));s.removeItem(k)}})}catch(e){}});' +
              'try{var t=localStorage.getItem("neo.theme");if(t==="light"||t==="auto"||t==="dark")document.documentElement.dataset.theme=t;var d=localStorage.getItem("neo.density");if(d==="compact"||d==="comfort")document.documentElement.dataset.density=d;var c=localStorage.getItem("neo.column");if(c==="narrow"||c==="wide")document.documentElement.dataset.col=c;if(sessionStorage.getItem("neo.reading")==="1")document.documentElement.dataset.reading="1";var k=localStorage.getItem("neo.colors.css");if(k){var e=document.createElement("style");e.id="neo-colors";e.textContent=k;document.head.appendChild(e)}}catch(e){}',
          }}
        />
      </head>
      <body>
        <Shell>{children}</Shell>
      </body>
    </html>
  );
}
