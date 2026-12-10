import React, { useState } from "react";
import { Copy, Check, ShieldAlert, Cpu, Star } from "lucide-react";
import { ListeningSocket } from "../types";
import { QuickActions } from "./QuickActions";

interface PortTableProps {
  sockets: ListeningSocket[];
  pinnedPorts: number[];
  onTogglePin: (port: number) => void;
  onOpenBrowser: (port: number) => void;
  onOpenTerminal: (path: string) => void;
  onOpenFolder: (path: string) => void;
  onOpenEditor: (path: string) => void;
  onKill: (pid: number, force: boolean, escalate: boolean) => Promise<void>;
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
}) => {
  const [copiedText, setCopiedText] = useState<string | null>(null);

  const copyToClipboard = (text: string, e: React.MouseEvent) => {
    e.stopPropagation();
    navigator.clipboard.writeText(text);
    setCopiedText(text);
    setTimeout(() => setCopiedText(null), 1500);
  };

  if (sockets.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center py-20 text-slate-500 dark:text-slate-500">
        <Cpu className="w-12 h-12 stroke-[1.2] mb-3 text-slate-400 dark:text-slate-600" />
        <p className="text-base font-medium text-slate-700 dark:text-slate-400">No matching sockets found</p>
        <p className="text-xs text-slate-500 mt-1">Try adjusting your search query or protocol filter</p>
      </div>
    );
  }

  return (
    <div className="overflow-x-auto">
      <table className="w-full text-left text-sm border-collapse">
        <thead>
          <tr className="border-b border-slate-200 dark:border-slate-800/80 bg-slate-50 dark:bg-slate-900/40 text-xs font-semibold text-slate-600 dark:text-slate-400 uppercase tracking-wider">
            <th className="py-3 px-4 w-20">Proto</th>
            <th className="py-3 px-4 w-24">Port</th>
            <th className="py-3 px-4 w-44">Process</th>
            <th className="py-3 px-4 w-20">PID</th>
            <th className="py-3 px-4 w-24">User</th>
            <th className="py-3 px-4">Working Directory (CWD)</th>
            <th className="py-3 px-4 w-32">Address</th>
            <th className="py-3 px-4 w-40 text-right">Actions</th>
          </tr>
        </thead>
        <tbody className="divide-y divide-slate-200/80 dark:divide-slate-800/50 bg-white dark:bg-transparent">
          {sockets.map((socket, idx) => {
            const isTcp = socket.protocol.toLowerCase() === "tcp";
            const isRoot = socket.user === "root" || socket.is_elevated;
            const rowKey = `${socket.protocol}-${socket.local_port}-${socket.pid || idx}`;

            return (
              <tr
                key={rowKey}
                className="hover:bg-slate-50 dark:hover:bg-slate-800/30 transition-colors group"
              >
                {/* Protocol */}
                <td className="py-3 px-4">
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
                <td className="py-3 px-4 font-mono font-bold text-emerald-700 dark:text-emerald-400 text-sm">
                  <div className="flex items-center gap-1.5">
                    <button
                      onClick={() => onTogglePin(socket.local_port)}
                      title={pinnedPorts.includes(socket.local_port) ? "Unpin port" : "Pin port to top"}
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

                {/* Process Name */}
                <td className="py-3 px-4 font-medium text-slate-900 dark:text-slate-200">
                  {socket.process_name ? (
                    <span className="truncate block max-w-[160px]" title={socket.process_path || socket.process_name}>
                      {socket.process_name}
                    </span>
                  ) : (
                    <span className="inline-flex items-center gap-1 text-xs text-amber-700 dark:text-amber-500 font-normal">
                      <ShieldAlert className="w-3.5 h-3.5" /> System / Root
                    </span>
                  )}
                </td>

                {/* PID */}
                <td className="py-3 px-4 font-mono text-xs text-slate-600 dark:text-slate-400">
                  {socket.pid ?? "-"}
                </td>

                {/* User / Owner */}
                <td className="py-3 px-4 text-xs">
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
                <td className="py-3 px-4 font-mono text-xs text-slate-600 dark:text-slate-400 max-w-md">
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
                <td className="py-3 px-4 font-mono text-xs text-slate-600 dark:text-slate-400 truncate max-w-[120px]">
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
                  />
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
};
