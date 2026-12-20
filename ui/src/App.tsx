import React, { useState, useEffect, useCallback, useMemo, useRef } from "react";
import { Activity, AlertCircle, Moon, Settings, Sun } from "lucide-react";
import {
  ContainerInfo,
  isWebPort,
  ListeningSocket,
  PortConflict,
  PortlyConfig,
  QuickFilter,
  Theme,
} from "./types";
import { SearchBar } from "./components/SearchBar";
import { FilterChips, FilterChipCounts } from "./components/FilterChips";
import { PortTable } from "./components/PortTable";
import { ConflictBanner } from "./components/ConflictBanner";
import { SettingsModal } from "./components/SettingsModal";

// Check if running inside Tauri
const isTauri =
  typeof window !== "undefined" &&
  ("__TAURI_INTERNALS__" in window || "__TAURI__" in window);
const THEME_STORAGE_KEY = "portly-theme";

function normalizeTheme(value: unknown): Theme {
  return value === "light" ? "light" : "dark";
}

function getInitialTheme(): Theme {
  if (typeof window === "undefined") return "dark";
  try {
    return normalizeTheme(window.localStorage.getItem(THEME_STORAGE_KEY));
  } catch {
    return "dark";
  }
}

function applyDocumentTheme(theme: Theme): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.classList.toggle("dark", theme === "dark");
  root.style.colorScheme = theme;
  try {
    window.localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Ignore storage errors in restricted contexts
  }
}

function areConfigsEqual(a: PortlyConfig, b: PortlyConfig): boolean {
  return (
    a.preferred_editor === b.preferred_editor &&
    a.preferred_terminal === b.preferred_terminal &&
    a.auto_refresh_secs === b.auto_refresh_secs &&
    a.use_https === b.use_https &&
    a.theme === b.theme &&
    a.pinned_ports.length === b.pinned_ports.length &&
    a.pinned_ports.every((port, idx) => port === b.pinned_ports[idx])
  );
}

function computeConflicts(sockets: ListeningSocket[]): PortConflict[] {
  const groups = new Map<string, ListeningSocket[]>();
  for (const s of sockets) {
    const key = `${s.protocol}:${s.local_port}`;
    const list = groups.get(key) ?? [];
    list.push(s);
    groups.set(key, list);
  }

  const conflicts: PortConflict[] = [];
  for (const list of groups.values()) {
    if (list.length <= 1) continue;
    const pids = Array.from(
      new Set(list.map((s) => s.pid).filter((p): p is number => p !== null))
    ).sort((a, b) => a - b);
    const addrs = new Set(list.map((s) => s.local_address));
    const hasWildcard = addrs.has("0.0.0.0") || addrs.has("::");
    const hasSpecific = Array.from(addrs).some((a) => a !== "0.0.0.0" && a !== "::");

    if (pids.length > 1 || (hasWildcard && hasSpecific)) {
      conflicts.push({
        port: list[0].local_port,
        protocol: list[0].protocol,
        sockets: list,
        distinct_pids: pids,
        has_address_collision: hasWildcard && hasSpecific,
      });
    }
  }

  return conflicts.sort((a, b) => a.port - b.port);
}

const PREVIEW_SOCKETS: ListeningSocket[] = [
  {
    protocol: "tcp",
    local_address: "127.0.0.1",
    local_port: 3000,
    pid: 14201,
    process_name: "node",
    process_path: "/usr/bin/node",
    cwd: "/home/danny/projects/my-web-app",
    user: "danny",
    state: "LISTEN",
    is_elevated: false,
    parent_pid: 14120,
    process_tree: [
      { pid: 1, name: "systemd" },
      { pid: 12010, name: "zsh" },
      { pid: 14120, name: "npm" },
    ],
    memory_bytes: 94 * 1024 * 1024,
    cpu_usage: 1.8,
  },
  {
    protocol: "tcp",
    local_address: "127.0.0.1",
    local_port: 5173,
    pid: 18452,
    process_name: "esbuild",
    process_path: "/usr/bin/esbuild",
    cwd: "/home/danny/allprojects/portly/ui",
    user: "danny",
    state: "LISTEN",
    is_elevated: false,
    parent_pid: 18400,
    process_tree: [
      { pid: 1012, name: "zsh" },
      { pid: 4100, name: "npm" },
      { pid: 18400, name: "vite" },
    ],
    memory_bytes: 62 * 1024 * 1024,
    cpu_usage: 2.4,
  },
  {
    protocol: "tcp",
    local_address: "127.0.0.1",
    local_port: 5432,
    pid: 21040,
    process_name: "postgres",
    process_path: "/usr/bin/postgres",
    cwd: "/var/lib/postgres/data",
    user: "postgres",
    state: "LISTEN",
    is_elevated: false,
    parent_pid: 1,
    process_tree: [{ pid: 1, name: "systemd" }],
    memory_bytes: 128 * 1024 * 1024,
    cpu_usage: 0.4,
  },
  {
    protocol: "tcp",
    local_address: "0.0.0.0",
    local_port: 8080,
    pid: 24510,
    process_name: "caddy",
    process_path: "/usr/bin/caddy",
    cwd: "/etc/caddy",
    user: "root",
    state: "LISTEN",
    is_elevated: true,
    parent_pid: 1,
    process_tree: [{ pid: 1, name: "systemd" }],
    memory_bytes: 41 * 1024 * 1024,
    cpu_usage: 0.7,
  },
  {
    protocol: "tcp",
    local_address: "127.0.0.1",
    local_port: 8080,
    pid: 24988,
    process_name: "uvicorn",
    process_path: "/usr/bin/python3",
    cwd: "/home/danny/projects/api-gateway",
    user: "danny",
    state: "LISTEN",
    is_elevated: false,
    parent_pid: 24900,
    process_tree: [
      { pid: 12010, name: "zsh" },
      { pid: 24900, name: "uv" },
    ],
    memory_bytes: 76 * 1024 * 1024,
    cpu_usage: 1.1,
  },
  {
    protocol: "udp",
    local_address: "0.0.0.0",
    local_port: 5353,
    pid: 942,
    process_name: "avahi-daemon",
    process_path: "/usr/bin/avahi-daemon",
    cwd: "/",
    user: "avahi",
    state: "LISTEN",
    is_elevated: false,
    parent_pid: 1,
    process_tree: [{ pid: 1, name: "systemd" }],
    memory_bytes: 6 * 1024 * 1024,
    cpu_usage: 0.1,
  },
];

export const App: React.FC = () => {
  const [sockets, setSockets] = useState<ListeningSocket[]>([]);
  const [conflicts, setConflicts] = useState<PortConflict[]>([]);
  const [query, setQuery] = useState("");
  const [activeFilter, setActiveFilter] = useState<QuickFilter>("all");
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [isSettingsOpen, setIsSettingsOpen] = useState(false);
  const [config, setConfig] = useState<PortlyConfig>(() => ({
    preferred_editor: null,
    preferred_terminal: null,
    auto_refresh_secs: 2,
    use_https: false,
    pinned_ports: [],
    theme: getInitialTheme(),
  }));
  const configGenerationRef = useRef(0);
  const pendingConfigMutationsRef = useRef(0);

  useEffect(() => {
    applyDocumentTheme(config.theme);
  }, [config.theme]);

  const fetchSockets = useCallback(async () => {
    setIsRefreshing(true);
    setErrorMessage(null);
    const fetchGeneration = configGenerationRef.current;
    try {
      if (isTauri) {
        const { invoke } = await import("@tauri-apps/api/core");
        const [data, conflictData] = await Promise.all([
          invoke<ListeningSocket[]>("scan_ports"),
          invoke<PortConflict[]>("detect_conflicts"),
        ]);
        setSockets(data);
        setConflicts(conflictData);

        try {
          const cfg = await invoke<PortlyConfig>("get_config");
          // Ignore stale get_config responses issued before a newer user config mutation
          // or while a config save is still in flight.
          if (
            fetchGeneration === configGenerationRef.current &&
            pendingConfigMutationsRef.current === 0
          ) {
            const normalizedCfg: PortlyConfig = {
              ...cfg,
              theme: normalizeTheme(cfg.theme),
            };
            setConfig((prev) => (areConfigsEqual(prev, normalizedCfg) ? prev : normalizedCfg));
          }
        } catch (cfgErr: unknown) {
          const msg = cfgErr instanceof Error ? cfgErr.message : String(cfgErr);
          setErrorMessage(msg);
        }
      } else {
        setSockets(PREVIEW_SOCKETS);
        setConflicts(computeConflicts(PREVIEW_SOCKETS));
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      setErrorMessage(`Failed to scan ports: ${msg}`);
    } finally {
      setIsRefreshing(false);
    }
  }, []);

  useEffect(() => {
    fetchSockets();
  }, [fetchSockets]);

  // Periodic background refresh
  useEffect(() => {
    if (!autoRefresh) return;
    const intervalMs = Math.max(1, config.auto_refresh_secs) * 1000;
    const timer = setInterval(() => {
      fetchSockets();
    }, intervalMs);
    return () => clearInterval(timer);
  }, [autoRefresh, config.auto_refresh_secs, fetchSockets]);

  // Global keyboard shortcuts
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r") {
        e.preventDefault();
        fetchSockets();
      } else if (e.key === "Escape") {
        if (isSettingsOpen) {
          setIsSettingsOpen(false);
        } else if (query) {
          setQuery("");
        }
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [fetchSockets, isSettingsOpen, query]);

  const handleSaveConfig = async (newConfig: PortlyConfig): Promise<boolean> => {
    const normalized: PortlyConfig = {
      ...newConfig,
      theme: normalizeTheme(newConfig.theme),
    };
    const mutationGen = ++configGenerationRef.current;
    pendingConfigMutationsRef.current += 1;
    try {
      let persisted = normalized;
      if (isTauri) {
        const { invoke } = await import("@tauri-apps/api/core");
        const updated = await invoke<PortlyConfig>("save_config", { config: normalized });
        persisted = {
          ...updated,
          theme: normalizeTheme(updated.theme),
        };
      }
      if (mutationGen === configGenerationRef.current) {
        setConfig((prev) => (areConfigsEqual(prev, persisted) ? prev : persisted));
      }
      setErrorMessage(null);
      return true;
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      setErrorMessage(`Failed to save preferences: ${msg}`);
      return false;
    } finally {
      pendingConfigMutationsRef.current = Math.max(0, pendingConfigMutationsRef.current - 1);
    }
  };

  const handleToggleTheme = async () => {
    const nextTheme: Theme = config.theme === "dark" ? "light" : "dark";
    if (!isTauri) {
      setConfig((prev) => ({
        ...prev,
        theme: prev.theme === "dark" ? "light" : "dark",
      }));
      return;
    }

    const mutationGen = ++configGenerationRef.current;
    pendingConfigMutationsRef.current += 1;
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      const updated = await invoke<PortlyConfig>("set_theme", { theme: nextTheme });
      if (mutationGen === configGenerationRef.current) {
        const normalizedCfg: PortlyConfig = {
          ...updated,
          theme: normalizeTheme(updated.theme),
        };
        setConfig((prev) => (areConfigsEqual(prev, normalizedCfg) ? prev : normalizedCfg));
        setErrorMessage(null);
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      setErrorMessage(`Failed to save theme preference: ${msg}`);
    } finally {
      pendingConfigMutationsRef.current = Math.max(0, pendingConfigMutationsRef.current - 1);
    }
  };

  const handleTogglePin = async (port: number) => {
    if (isTauri) {
      configGenerationRef.current += 1;
      pendingConfigMutationsRef.current += 1;
      try {
        const { invoke } = await import("@tauri-apps/api/core");
        const updated = await invoke<number[]>("toggle_pin_port", { port });
        setConfig((prev) => ({ ...prev, pinned_ports: updated }));
      } catch (err: unknown) {
        const msg = err instanceof Error ? err.message : String(err);
        setErrorMessage(`Failed to update pinned port: ${msg}`);
      } finally {
        pendingConfigMutationsRef.current = Math.max(0, pendingConfigMutationsRef.current - 1);
      }
    } else {
      setConfig((prev) => {
        const exists = prev.pinned_ports.includes(port);
        const updated = exists
          ? prev.pinned_ports.filter((p) => p !== port)
          : [...prev.pinned_ports, port];
        return { ...prev, pinned_ports: updated };
      });
    }
  };

  const handleOpenBrowser = async (port: number) => {
    const protocol = config.use_https ? "https" : "http";
    if (isTauri) {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("execute_action", {
        req: { port, protocol, action: "browser" },
      });
    } else {
      window.open(`${protocol}://localhost:${port}`, "_blank");
    }
  };

  const handleOpenTerminal = async (path: string) => {
    if (isTauri) {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("execute_action", {
        req: { port: 0, action: "terminal", target_path: path },
      });
    } else {
      alert(`Terminal command: cd ${path}`);
    }
  };

  const handleOpenFolder = async (path: string) => {
    if (isTauri) {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("execute_action", {
        req: { port: 0, action: "file_manager", target_path: path },
      });
    } else {
      alert(`File manager reveal: ${path}`);
    }
  };

  const handleOpenEditor = async (path: string) => {
    if (isTauri) {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("execute_action", {
        req: { port: 0, action: "editor", target_path: path },
      });
    } else {
      alert(`Open editor in: ${path}`);
    }
  };

  const handleKill = async (
    pid: number,
    force: boolean,
    escalate: boolean,
    pids?: number[]
  ) => {
    try {
      if (isTauri) {
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("kill_process", {
          req: { pid, pids: pids && pids.length > 0 ? pids : [pid], force, escalate },
        });
      }
      // Re-scan after short delay
      setTimeout(fetchSockets, 500);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      alert(`Failed to kill process: ${msg}`);
    }
  };

  const handleStopContainer = async (container: ContainerInfo, force: boolean) => {
    try {
      if (isTauri) {
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("stop_container", {
          req: {
            runtime: container.runtime,
            container_id: container.id,
            force,
          },
        });
      }
      setTimeout(fetchSockets, 500);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      alert(`Failed to stop container: ${msg}`);
    }
  };

  const conflictSocketKeys = useMemo(() => {
    const set = new Set<string>();
    for (const c of conflicts) {
      set.add(`${c.protocol.toLowerCase()}:${c.port}`);
    }
    return set;
  }, [conflicts]);

  const chipCounts: FilterChipCounts = useMemo(() => {
    let web = 0;
    let tcp = 0;
    let udp = 0;
    let conflictCount = 0;

    for (const s of sockets) {
      const proto = s.protocol.toLowerCase();
      if (proto === "tcp") {
        tcp += 1;
        if (isWebPort(s.local_port)) {
          web += 1;
        }
      } else if (proto === "udp") {
        udp += 1;
      }
      if (conflictSocketKeys.has(`${proto}:${s.local_port}`)) {
        conflictCount += 1;
      }
    }

    return {
      all: sockets.length,
      web,
      tcp,
      udp,
      conflicts: conflictCount,
    };
  }, [sockets, conflictSocketKeys]);

  // Filter sockets
  const filteredSockets = useMemo(() => {
    return sockets.filter((s) => {
      const proto = s.protocol.toLowerCase();
      if (activeFilter === "tcp" && proto !== "tcp") {
        return false;
      }
      if (activeFilter === "udp" && proto !== "udp") {
        return false;
      }
      if (activeFilter === "web" && (proto !== "tcp" || !isWebPort(s.local_port))) {
        return false;
      }
      if (
        activeFilter === "conflicts" &&
        !conflictSocketKeys.has(`${proto}:${s.local_port}`)
      ) {
        return false;
      }

      if (!query.trim()) return true;
      const q = query.toLowerCase();
      const portMatch = s.local_port.toString().includes(q);
      const nameMatch = s.process_name?.toLowerCase().includes(q) ?? false;
      const pidMatch =
        (s.pid?.toString().includes(q) ?? false) ||
        (s.pids?.some((p) => p.toString().includes(q)) ?? false);
      const cwdMatch = s.cwd?.toLowerCase().includes(q) ?? false;
      const containerMatch = s.container
        ? s.container.name.toLowerCase().includes(q) ||
          s.container.id.toLowerCase().includes(q) ||
          s.container.runtime.toLowerCase().includes(q) ||
          (s.container.image?.toLowerCase().includes(q) ?? false)
        : false;
      return portMatch || nameMatch || pidMatch || cwdMatch || containerMatch;
    });
  }, [sockets, activeFilter, conflictSocketKeys, query]);

  // Sort sockets: pinned ports first, then ascending port number
  const sortedSockets = useMemo(() => {
    return [...filteredSockets].sort((a, b) => {
      const aPinned = config.pinned_ports.includes(a.local_port);
      const bPinned = config.pinned_ports.includes(b.local_port);
      if (aPinned && !bPinned) return -1;
      if (!aPinned && bPinned) return 1;
      return a.local_port - b.local_port;
    });
  }, [filteredSockets, config.pinned_ports]);

  return (
    <div className="flex flex-col h-screen bg-slate-50 dark:bg-slate-950 text-slate-900 dark:text-slate-100 select-none overflow-hidden font-sans transition-colors">
      {/* Top Header */}
      <header className="flex items-center justify-between px-5 py-3 bg-white dark:bg-slate-900 border-b border-slate-200 dark:border-slate-800">
        <div className="flex items-center gap-2.5">
          <div className="w-8 h-8 rounded-lg bg-blue-600 flex items-center justify-center shadow-lg shadow-blue-500/20">
            <Activity className="w-5 h-5 text-white" />
          </div>
          <div>
            <h1 className="text-base font-bold tracking-tight text-slate-900 dark:text-white flex items-center gap-2">
              Portly
              <span className="text-[10px] font-semibold uppercase px-1.5 py-0.2 bg-blue-50 dark:bg-blue-950 text-blue-700 dark:text-blue-400 border border-blue-200 dark:border-blue-800/60 rounded">
                v0.1.0
              </span>
            </h1>
            <p className="text-[11px] text-slate-500 dark:text-slate-400">
              Cross-Platform Port &amp; Process Manager
            </p>
          </div>
        </div>

        <div className="flex items-center gap-3 text-xs font-mono">
          <div className="flex items-center gap-1.5 text-slate-600 dark:text-slate-400">
            <span className="w-2 h-2 rounded-full bg-blue-500" />
            TCP: <span className="text-slate-900 dark:text-slate-200 font-semibold">{chipCounts.tcp}</span>
          </div>
          <div className="flex items-center gap-1.5 text-slate-600 dark:text-slate-400">
            <span className="w-2 h-2 rounded-full bg-purple-500" />
            UDP: <span className="text-slate-900 dark:text-slate-200 font-semibold">{chipCounts.udp}</span>
          </div>
          {!isTauri && (
            <div className="px-2.5 py-1 bg-amber-50 dark:bg-amber-950/60 border border-amber-300 dark:border-amber-800/60 text-amber-800 dark:text-amber-300 rounded text-[11px] flex items-center gap-1">
              <AlertCircle className="w-3.5 h-3.5" />
              Web Preview
            </div>
          )}
          <button
            type="button"
            onClick={handleToggleTheme}
            title={config.theme === "dark" ? "Switch to White (Light) theme" : "Switch to Dark theme"}
            aria-label={config.theme === "dark" ? "Switch to White (Light) theme" : "Switch to Dark theme"}
            className="p-1.5 rounded-lg text-slate-600 dark:text-slate-400 hover:text-slate-900 dark:hover:text-slate-100 hover:bg-slate-100 dark:hover:bg-slate-800 border border-slate-200 dark:border-slate-700/60 transition"
          >
            {config.theme === "dark" ? (
              <Sun className="w-4 h-4" />
            ) : (
              <Moon className="w-4 h-4" />
            )}
          </button>
          <button
            type="button"
            onClick={() => setIsSettingsOpen(true)}
            title="Preferences & Settings"
            aria-label="Preferences & Settings"
            className="p-1.5 rounded-lg text-slate-600 dark:text-slate-400 hover:text-slate-900 dark:hover:text-slate-100 hover:bg-slate-100 dark:hover:bg-slate-800 border border-slate-200 dark:border-slate-700/60 transition"
          >
            <Settings className="w-4 h-4" />
          </button>
        </div>
      </header>

      {/* Search & Filter Toolbar */}
      <SearchBar
        query={query}
        onQueryChange={setQuery}
        activeFilter={activeFilter}
        onFilterChange={setActiveFilter}
        onRefresh={fetchSockets}
        isRefreshing={isRefreshing}
        autoRefresh={autoRefresh}
        onToggleAutoRefresh={() => setAutoRefresh(!autoRefresh)}
      />

      {/* Quick Filter Chips */}
      <FilterChips
        activeFilter={activeFilter}
        onFilterChange={setActiveFilter}
        counts={chipCounts}
      />

      {/* Error Alert */}
      {errorMessage && (
        <div className="px-4 py-2 bg-rose-50 dark:bg-rose-950/80 border-b border-rose-200 dark:border-rose-800/80 text-rose-800 dark:text-rose-300 text-xs flex items-center gap-2">
          <AlertCircle className="w-4 h-4 shrink-0" />
          {errorMessage}
        </div>
      )}

      {/* Port Conflict Alert Banner */}
      <ConflictBanner conflicts={conflicts} />

      {/* Main Port Table */}
      <main className="flex-1 overflow-y-auto bg-white dark:bg-slate-950">
        <PortTable
          sockets={sortedSockets}
          pinnedPorts={config.pinned_ports}
          onTogglePin={handleTogglePin}
          onOpenBrowser={handleOpenBrowser}
          onOpenTerminal={handleOpenTerminal}
          onOpenFolder={handleOpenFolder}
          onOpenEditor={handleOpenEditor}
          onKill={handleKill}
          onStopContainer={handleStopContainer}
        />
      </main>

      {/* Status Bar */}
      <footer className="flex items-center justify-between px-4 py-2 bg-slate-50 dark:bg-slate-900/90 border-t border-slate-200 dark:border-slate-800 text-[11px] text-slate-600 dark:text-slate-400 font-mono">
        <div className="flex items-center gap-3">
          <span>
            Total Listeners: <strong className="text-slate-900 dark:text-slate-200">{sockets.length}</strong>
          </span>
          <span>
            Showing: <strong className="text-slate-900 dark:text-slate-200">{sortedSockets.length}</strong>
          </span>
          {config.pinned_ports.length > 0 && (
            <span className="text-amber-600 dark:text-amber-400">
              Pinned: <strong>{config.pinned_ports.length}</strong>
            </span>
          )}
        </div>
        <div className="flex items-center gap-2">
          <span>
            CLI: <code className="text-blue-600 dark:text-blue-400">portly list</code>
          </span>
        </div>
      </footer>

      {/* Settings Modal */}
      <SettingsModal
        isOpen={isSettingsOpen}
        onClose={() => setIsSettingsOpen(false)}
        config={config}
        onSave={handleSaveConfig}
      />
    </div>
  );
};
