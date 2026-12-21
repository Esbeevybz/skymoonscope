import type { AppProps } from "next/app";
import { useEffect, useState } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import "../styles/globals.css";
import { ThemeProvider } from "../components/themeToggle";
import { NetworkProvider } from "../context/NetworkContext";
import { WalletProvider } from "../context/WalletContext";
import { ErrorBoundary } from "../components/ErrorBoundary";
import { GlobalSearchModal } from "../components/GlobalSearchModal";
import { OfflineBanner } from "../components/OfflineBanner";
import { Toast } from "../components/Toast";
import { simulationQueueManager } from "../lib/requestQueue";
import { useNetwork } from "../context/NetworkContext";

function QueueRestoreNotice() {
  const [message, setMessage] = useState<string | null>(null);

  useEffect(() => {
    const restoredCount = simulationQueueManager.restorePending();
    if (restoredCount > 0) {
      setMessage(
        `Restored ${restoredCount} pending simulation${restoredCount === 1 ? '' : 's'} after reload.`,
      );
    }
  }, []);

  if (!message) return null;
  return <Toast message={message} type="info" onClose={() => setMessage(null)} />;
}

export default function App({ Component, pageProps }: AppProps) {
  const [queryClient] = useState(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: {
            staleTime: 60_000,
            refetchOnWindowFocus: false,
          },
        },
      })
  );

  return (
    <ErrorBoundary>
      <QueryClientProvider client={queryClient}>
        <ThemeProvider defaultTheme="dark">
          <NetworkProvider>
            <WalletProvider>
              <OfflineBanner onReconnect={() => queryClient.invalidateQueries()} />
              <QueueRestoreNotice />
              <Component {...pageProps} />
              {/* Mounted app-wide so the search shortcut (Ctrl+K / Cmd+K) works on every page. */}
              <GlobalSearchModal />
            </WalletProvider>
          </NetworkProvider>
        </ThemeProvider>
      </QueryClientProvider>
    </ErrorBoundary>
  );
}