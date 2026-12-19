import React from "react";
import { AlertTriangle, Globe, Layers, Network, Radio } from "lucide-react";
import { QuickFilter } from "../types";

export interface FilterChipCounts {
  all: number;
  web: number;
  tcp: number;
  udp: number;
  conflicts: number;
}

interface FilterChipsProps {
  activeFilter: QuickFilter;
  onFilterChange: (filter: QuickFilter) => void;
  counts: FilterChipCounts;
}

interface ChipDef {
  id: QuickFilter;
  label: string;
  countKey: keyof FilterChipCounts;
  icon: React.ReactNode;
  activeClass: string;
  activeBadgeClass: string;
}

const CHIPS: ChipDef[] = [
  {
    id: "all",
    label: "All",
    countKey: "all",
    icon: <Layers className="w-3.5 h-3.5" />,
    activeClass:
      "bg-slate-800 dark:bg-slate-700 text-white border-slate-700 dark:border-slate-500 shadow-sm",
    activeBadgeClass: "bg-white/20 dark:bg-black/30 text-current",
  },
  {
    id: "web",
    label: "Web Only",
    countKey: "web",
    icon: <Globe className="w-3.5 h-3.5" />,
    activeClass:
      "bg-emerald-50 dark:bg-emerald-950/80 text-emerald-800 dark:text-emerald-300 border-emerald-300 dark:border-emerald-600/70 shadow-sm",
    activeBadgeClass: "bg-emerald-900/10 dark:bg-black/30 text-current",
  },
  {
    id: "tcp",
    label: "TCP Only",
    countKey: "tcp",
    icon: <Network className="w-3.5 h-3.5" />,
    activeClass:
      "bg-blue-50 dark:bg-blue-950/80 text-blue-800 dark:text-blue-300 border-blue-300 dark:border-blue-600/70 shadow-sm",
    activeBadgeClass: "bg-blue-900/10 dark:bg-black/30 text-current",
  },
  {
    id: "udp",
    label: "UDP Only",
    countKey: "udp",
    icon: <Radio className="w-3.5 h-3.5" />,
    activeClass:
      "bg-purple-50 dark:bg-purple-950/80 text-purple-800 dark:text-purple-300 border-purple-300 dark:border-purple-600/70 shadow-sm",
    activeBadgeClass: "bg-purple-900/10 dark:bg-black/30 text-current",
  },
  {
    id: "conflicts",
    label: "Conflicts Only",
    countKey: "conflicts",
    icon: <AlertTriangle className="w-3.5 h-3.5" />,
    activeClass:
      "bg-amber-50 dark:bg-amber-950/80 text-amber-800 dark:text-amber-300 border-amber-300 dark:border-amber-600/70 shadow-sm",
    activeBadgeClass: "bg-amber-900/10 dark:bg-black/30 text-current",
  },
];

export const FilterChips: React.FC<FilterChipsProps> = ({
  activeFilter,
  onFilterChange,
  counts,
}) => {
  return (
    <div
      className="flex flex-wrap items-center gap-2 px-4 py-2.5 bg-slate-50/70 dark:bg-slate-900/50 border-b border-slate-200 dark:border-slate-800/80"
      role="toolbar"
      aria-label="Quick Filters"
    >
      <span className="text-[11px] font-semibold uppercase tracking-wider text-slate-500 mr-1">
        Quick Filters
      </span>
      {CHIPS.map((chip) => {
        const isActive = activeFilter === chip.id;
        const count = counts[chip.countKey];
        return (
          <button
            key={chip.id}
            type="button"
            aria-pressed={isActive}
            onClick={() => onFilterChange(chip.id)}
            className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full border text-xs font-medium transition-all ${
              isActive
                ? chip.activeClass
                : "bg-white dark:bg-slate-950/70 text-slate-600 dark:text-slate-400 border-slate-200 dark:border-slate-800 hover:text-slate-900 dark:hover:text-slate-200 hover:border-slate-300 dark:hover:border-slate-700"
            }`}
          >
            {chip.icon}
            <span>{chip.label}</span>
            <span
              className={`px-1.5 py-0.2 rounded-full text-[10px] font-mono ${
                isActive
                  ? chip.activeBadgeClass
                  : "bg-slate-100 dark:bg-slate-900 text-slate-600 dark:text-slate-500"
              }`}
            >
              {count}
            </span>
          </button>
        );
      })}
    </div>
  );
};
