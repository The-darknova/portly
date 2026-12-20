import React, { useState } from "react";
import {
  Copy,
  Check,
  ShieldAlert,
  Cpu,
  Star,
  ChevronRight,
  ChevronDown,
  GitBranch,
  ArrowRight,
  Box,
} from "lucide-react";
import { ContainerInfo, ListeningSocket, ProcessAncestor } from "../types";
import { QuickActions } from "./QuickActions";

interface PortTableProps {
  sockets: ListeningSocket[];
  pinnedPorts: number[];
  onTogglePin: (port: number) => void;
  onOpenBrowser: (port: number) => void;
  onOpenTerminal: (path: string) => void;
  onOpenFolder: (path: string) => void;
  onOpenEditor: (path: string) => void;
  onKill: (pid: number, force: boolean, escalate: boolean, pids?: number[]) => Promise<void>;
  onStopContainer: (container: ContainerInfo, force: boolean) => Promise<void>;
}

function formatMemoryMb(bytes: number | null | undefined): string | null {
  if (bytes === null || bytes === undefined) return null;
  const mb = bytes / (1024 * 1024);
  return `${mb.toFixed(1)} MB`;
}

function formatCpuPercent(cpu: number | null | undefined): string | null {
  if (cpu === null || cpu === undefined || Number.isNaN(cpu)) return null;
  return `${cpu.toFixed(1)}%`;
}

export const PortTable: React.FC<PortTableProps> = ({
  sockets,
  pinnedPorts,
  onTogglePin,
  onOpenBrowser,
  onOpenTerminal,
  onOpenFolder,
  onOpenEditor,
  onKill,
  onStopContainer,
}) => {
  const [copiedText, setCopiedText] = useState<string | null>(null);
  const [expandedRows, setExpandedRows] = useState<Set<string>>(new Set());

  const copyToClipboard = (text: string, e: React.MouseEvent) => {
    e.stopPropagation();
    navigator.clipboard.writeText(text);
    setCopiedText(text);
    setTimeout(() => setCopiedText(null), 1500);
  };

  const toggleRowExpanded = (rowKey: string) => {
    setExpandedRows((prev) => {
      const next = new Set(prev);
      if (next.has(rowKey)) {
        next.delete(rowKey);
      } else {
        next.add(rowKey);
      }
      return next;
    });
  };

  if (sockets.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center py-20 text-slate-500 dark:text-slate-500">
        <Cpu className="w-12 h-12 stroke-[1.2] mb-3 text-slate-400 dark:text-slate-600" />
        <p className="text-base font-medium text-slate-700 dark:text-slate-400">No matching sockets found</p>
        <p className="text-xs text-slate-500 mt-1">
          Try adjusting your search query or quick filter
        </p>
      </div>
    );
  }

  return (
    <div className="overflow-x-auto">
      <table className="w-full text-left text-sm border-collapse">
        <thead>
          <tr className="border-b border-slate-200 dark:border-slate-800/80 bg-slate-50 dark:bg-slate-900/40 text-xs font-semibold text-slate-600 dark:text-slate-400 uppercase tracking-wider">
            <th className="py-3 pl-3 pr-1 w-9" aria-label="Expand hierarchy" />
            <th className="py-3 px-3 w-20">Proto</th>
            <th className="py-3 px-3 w-24">Port</th>
            <th className="py-3 px-3 min-w-[230px]">Process &amp; Metrics</th>
            <th className="py-3 px-3 w-20">PID</th>
            <th className="py-3 px-3 w-24">User</th>
            <th className="py-3 px-3">Working Directory (CWD)</th>
            <th className="py-3 px-3 w-32">Address</th>
            <th className="py-3 px-4 w-40 text-right">Actions</th>
          </tr>
        </thead>
        <tbody className="divide-y divide-slate-200/80 dark:divide-slate-800/50 bg-white dark:bg-transparent">
          {sockets.map((socket, idx) => {
            const isTcp = socket.protocol.toLowerCase() === "tcp";
            const isRoot = socket.user === "root" || socket.is_elevated;
            const pidKey =
              socket.pids && socket.pids.length > 0
                ? socket.pids.join(",")
                : String(socket.pid ?? "none");
            const rowKey = `${socket.protocol}-${socket.local_address}-${socket.local_port}-${pidKey}-${idx}`;
            const isExpanded = expandedRows.has(rowKey);
            const memLabel = formatMemoryMb(socket.memory_bytes);
            const cpuLabel = formatCpuPercent(socket.cpu_usage);

            const hierarchyChain: ProcessAncestor[] = [
              ...(socket.process_tree ?? []),
              ...(socket.pid !== null
                ? [
                    {
                      pid: socket.pid,
                      name: socket.process_name ?? "unknown",
                    },
                  ]
                : []),
            ];

            return (
              <React.Fragment key={rowKey}>
                <tr className="hover:bg-slate-50 dark:hover:bg-slate-800/30 transition-colors group">
                  {/* Expand Process Tree Toggle */}
                  <td className="py-3 pl-3 pr-1">
                    <button
                      type="button"
                      onClick={() => toggleRowExpanded(rowKey)}
                      aria-expanded={isExpanded}
                      aria-label={`Toggle process hierarchy for port ${socket.local_port}`}
                      title="Show parent process hierarchy"
                      className="p-1 rounded text-slate-500 hover:text-slate-900 dark:hover:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800 transition"
                    >
                      {isExpanded ? (
                        <ChevronDown className="w-3.5 h-3.5 text-blue-600 dark:text-blue-400" />
                      ) : (
                        <ChevronRight className="w-3.5 h-3.5" />
                      )}
                    </button>
                  </td>

                  {/* Protocol */}
                  <td className="py-3 px-3">
                    <span
                      className={`inline-flex items-center px-2 py-0.5 rounded text-[11px] font-bold ${
                        isTcp
                          ? "bg-blue-50 dark:bg-blue-950/60 text-blue-700 dark:text-blue-400 border border-blue-200 dark:border-blue-800/50"
                          : "bg-purple-50 dark:bg-purple-950/60 text-purple-700 dark:text-purple-400 border border-purple-200 dark:border-purple-800/50"
                      }`}
                    >
                      {socket.protocol.toUpperCase()}
                    </span>
                  </td>

                  {/* Port */}
                  <td className="py-3 px-3 font-mono font-bold text-emerald-700 dark:text-emerald-400 text-sm">
                    <div className="flex items-center gap-1.5">
                      <button
                        onClick={() => onTogglePin(socket.local_port)}
                        title={
                          pinnedPorts.includes(socket.local_port)
                            ? "Unpin port"
                            : "Pin port to top"
                        }
                        className="p-0.5 rounded transition"
                      >
                        <Star
                          className={`w-3.5 h-3.5 ${
                            pinnedPorts.includes(socket.local_port)
                              ? "text-amber-500 dark:text-amber-400 fill-amber-500 dark:fill-amber-400"
                              : "text-slate-400 dark:text-slate-600 opacity-0 group-hover:opacity-100 hover:text-amber-500 dark:hover:text-amber-400"
                          }`}
                        />
                      </button>
                      <span>{socket.local_port}</span>
                    </div>
                  </td>

                  {/* Process Name + Memory RSS (MB) & CPU% */}
                  <td className="py-3 px-3 font-medium text-slate-900 dark:text-slate-200">
                    <div className="flex flex-wrap items-center gap-1.5">
                      {socket.container ? (
                        <span
                          className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-sky-50 dark:bg-sky-950/60 border border-sky-200 dark:border-sky-800/60 text-sky-800 dark:text-sky-300 text-xs font-mono"
                          title={`${socket.container.runtime} container ${socket.container.id}${
                            socket.container.image ? ` (${socket.container.image})` : ""
                          }`}
                        >
                          <Box className="w-3 h-3 shrink-0" />
                          <span className="uppercase text-[10px] font-bold">
                            {socket.container.runtime}
                          </span>
                          <span className="truncate max-w-[140px]">
                            {socket.container.name}
                          </span>
                        </span>
                      ) : socket.process_name ? (
                        <span
                          className="truncate max-w-[140px]"
                          title={socket.process_path || socket.process_name}
                        >
                          {socket.process_name}
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1 text-xs text-amber-700 dark:text-amber-500 font-normal">
                          <ShieldAlert className="w-3.5 h-3.5" /> System / Root
                        </span>
                      )}

                      {(memLabel || cpuLabel) && (
                        <span className="inline-flex items-center gap-1 text-[10px] font-mono">
                          {memLabel && (
                            <span
                              className="px-1.5 py-0.5 rounded bg-cyan-50 dark:bg-slate-900 border border-cyan-200 dark:border-slate-700/70 text-cyan-800 dark:text-cyan-300"
                              title="Resident Set Size (RSS)"
                            >
                              {memLabel}
                            </span>
                          )}
                          {cpuLabel && (
                            <span
                              className="px-1.5 py-0.5 rounded bg-emerald-50 dark:bg-slate-900 border border-emerald-200 dark:border-slate-700/70 text-emerald-800 dark:text-emerald-300"
                              title="CPU Usage"
                            >
                              {cpuLabel}
                            </span>
                          )}
                        </span>
                      )}
                    </div>
                  </td>

                  {/* PID */}
                  <td className="py-3 px-3 font-mono text-xs text-slate-600 dark:text-slate-400">
                    {socket.pids && socket.pids.length > 1 ? (
                      <div
                        className="inline-flex items-center gap-1"
                        title={`Shared listening socket PIDs: ${socket.pids.join(", ")}`}
                      >
                        <span>{socket.pid ?? socket.pids[0]}</span>
                        <span className="px-1 py-0.5 rounded text-[10px] bg-indigo-50 dark:bg-indigo-950/60 text-indigo-700 dark:text-indigo-300 border border-indigo-200 dark:border-indigo-800/50">
                          +{socket.pids.length - 1}
                        </span>
                      </div>
                    ) : (
                      socket.pid ?? "-"
                    )}
                  </td>

                  {/* User / Owner */}
                  <td className="py-3 px-3 text-xs">
                    {socket.user ? (
                      <span
                        className={`inline-flex items-center px-1.5 py-0.5 rounded text-[10px] font-mono ${
                          isRoot
                            ? "bg-rose-50 dark:bg-rose-950/60 text-rose-700 dark:text-rose-300 border border-rose-200 dark:border-rose-800/50"
                            : "bg-slate-100 dark:bg-slate-800 text-slate-700 dark:text-slate-300 border border-slate-200 dark:border-slate-700/50"
                        }`}
                      >
                        {socket.user}
                      </span>
                    ) : (
                      <span className="text-slate-400 dark:text-slate-600">-</span>
                    )}
                  </td>

                  {/* Working Directory */}
                  <td className="py-3 px-3 font-mono text-xs text-slate-600 dark:text-slate-400 max-w-md">
                    {socket.cwd ? (
                      <div className="flex items-center gap-2 group/cwd">
                        <span className="truncate text-slate-700 dark:text-slate-300" title={socket.cwd}>
                          {socket.cwd}
                        </span>
                        <button
                          onClick={(e) => copyToClipboard(socket.cwd!, e)}
                          title="Copy working directory"
                          className="opacity-0 group-hover/cwd:opacity-100 text-slate-400 dark:text-slate-500 hover:text-slate-700 dark:hover:text-slate-300 transition-opacity p-0.5 rounded"
                        >
                          {copiedText === socket.cwd ? (
                            <Check className="w-3.5 h-3.5 text-emerald-600 dark:text-emerald-400" />
                          ) : (
                            <Copy className="w-3.5 h-3.5" />
                          )}
                        </button>
                      </div>
                    ) : (
                      <span className="text-slate-400 dark:text-slate-600">-</span>
                    )}
                  </td>

                  {/* Address */}
                  <td className="py-3 px-3 font-mono text-xs text-slate-600 dark:text-slate-400 truncate max-w-[120px]">
                    {socket.local_address}
                  </td>

                  {/* Actions */}
                  <td className="py-3 px-4 text-right">
                    <QuickActions
                      socket={socket}
                      onOpenBrowser={onOpenBrowser}
                      onOpenTerminal={onOpenTerminal}
                      onOpenFolder={onOpenFolder}
                      onOpenEditor={onOpenEditor}
                      onKill={onKill}
                      onStopContainer={onStopContainer}
                    />
                  </td>
                </tr>

                {isExpanded && (
                  <tr className="bg-slate-50/90 dark:bg-slate-900/70 border-b border-slate-200 dark:border-slate-800/80">
                    <td colSpan={9} className="px-6 py-3">
                      <div className="flex flex-col gap-2 text-xs">
                        <div className="flex items-center gap-2 text-slate-600 dark:text-slate-400 font-semibold uppercase tracking-wider text-[10px]">
                          <GitBranch className="w-3.5 h-3.5 text-blue-600 dark:text-blue-400" />
                          <span>Process Hierarchy</span>
                          {socket.parent_pid !== null && (
                            <span className="font-mono text-slate-500 normal-case">
                              (PPID: {socket.parent_pid})
                            </span>
                          )}
                        </div>

                        {hierarchyChain.length > 0 ? (
                          <div className="flex flex-wrap items-center gap-1.5 font-mono">
                            {hierarchyChain.map((node, nodeIdx) => {
                              const isLeaf = nodeIdx === hierarchyChain.length - 1;
                              return (
                                <React.Fragment key={`${node.pid}-${nodeIdx}`}>
                                  {nodeIdx > 0 && (
                                    <ArrowRight className="w-3 h-3 text-slate-400 dark:text-slate-600 shrink-0" />
                                  )}
                                  <span
                                    className={`inline-flex items-center gap-1 px-2 py-0.5 rounded border ${
                                      isLeaf
                                        ? "bg-blue-50 dark:bg-blue-950/60 border-blue-300 dark:border-blue-700/60 text-blue-800 dark:text-blue-200 font-semibold"
                                        : "bg-white dark:bg-slate-950/80 border-slate-200 dark:border-slate-800 text-slate-700 dark:text-slate-300"
                                    }`}
                                  >
                                    <span>{node.name}</span>
                                    <span className="text-[10px] text-slate-500 dark:text-slate-400">
                                      ({node.pid})
                                    </span>
                                  </span>
                                </React.Fragment>
                              );
                            })}
                          </div>
                        ) : (
                          <p className="text-slate-500 italic">
                            Parent process hierarchy unavailable (elevated or kernel-owned socket).
                          </p>
                        )}
                      </div>
                    </td>
                  </tr>
                )}
              </React.Fragment>
            );
          })}
        </tbody>
      </table>
    </div>
  );
};
