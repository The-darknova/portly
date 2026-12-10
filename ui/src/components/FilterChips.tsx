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
}

const CHIPS: ChipDef[] = [
  {
    id: "all",
    label: "All",
    countKey: "all",
    icon: <Layers className="w-3.5 h-3.5" />,
    activeClass: "bg-slate-700 text-white border-slate-500 shadow-sm",
  },
  {
    id: "web",
    label: "Web Only",
    countKey: "web",
    icon: <Globe className="w-3.5 h-3.5" />,
    activeClass: "bg-emerald-950/80 text-emerald-300 border-emerald-600/70 shadow-sm",
  },
  {
    id: "tcp",
    label: "TCP Only",
    countKey: "tcp",
    icon: <Network className="w-3.5 h-3.5" />,
    activeClass: "bg-blue-950/80 text-blue-300 border-blue-600/70 shadow-sm",
  },
  {
    id: "udp",
    label: "UDP Only",
    countKey: "udp",
    icon: <Radio className="w-3.5 h-3.5" />,
    activeClass: "bg-purple-950/80 text-purple-300 border-purple-600/70 shadow-sm",
  },
  {
    id: "conflicts",
    label: "Conflicts Only",
    countKey: "conflicts",
    icon: <AlertTriangle className="w-3.5 h-3.5" />,
    activeClass: "bg-amber-950/80 text-amber-300 border-amber-600/70 shadow-sm",
  },
];

export const FilterChips: React.FC<FilterChipsProps> = ({
  activeFilter,
  onFilterChange,
  counts,
}) => {
  return (
    <div
      className="flex flex-wrap items-center gap-2 px-4 py-2.5 bg-slate-900/50 border-b border-slate-800/80"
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
                : "bg-slate-950/70 text-slate-400 border-slate-800 hover:text-slate-200 hover:border-slate-700"
            }`}
          >
            {chip.icon}
            <span>{chip.label}</span>
            <span
              className={`px-1.5 py-0.2 rounded-full text-[10px] font-mono ${
                isActive ? "bg-black/30 text-current" : "bg-slate-900 text-slate-500"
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
